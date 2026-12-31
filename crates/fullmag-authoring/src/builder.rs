use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub use fullmag_ir::{
    AdaptiveBisectionPolicyIR, ModalFieldRetentionKind, ModalFieldRetentionPolicy, PortCarryRule,
    SweepInitialStateSeed, SweepInvalidationScope, SweepStatePolicy,
};

pub const STUDY_PIPELINE_VERSION_V3: &str = "study_pipeline.v3";

/// Hard upper bound on sample points produced by a single sweep axis generator,
/// preventing unbounded heap allocation from untrusted JSON counts.
pub const MAX_SWEEP_AXIS_SAMPLES: usize = 10_000;

/// Canonical SI unit strings permitted on `SweepAxisSpec::si_unit` (spec §2.2).
/// Display-only units (such as `"T"`, `"mT"`, `"GHz"`, `"deg"`) belong strictly
/// in `display_unit`.
pub const CANONICAL_SWEEP_SI_UNITS: &[&str] = &[
    "A/m", "rad/m", "Hz", "rad", "m", "A/m^2", "J/m^3", "J/m^2", "K", "1",
];

use crate::scene::{
    MagnetizationMapping, SceneMaterialParameterAssignment, SceneObjectRegion, TextureTransform3D,
};

/// Brown-noise authoring transport; decimal seeds retain u64 precision in JSON/JS.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ScriptBuilderThermalNoiseState {
    pub temperature: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
}

impl ScriptBuilderThermalNoiseState {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !self.temperature.is_finite() || self.temperature <= 0.0 {
            return Err("thermal_noise.temperature must be finite and positive kelvin");
        }
        if let Some(seed) = &self.seed {
            if seed.is_empty() || seed.starts_with('0') || seed.len() > 20
                || !seed.bytes().all(|b| b.is_ascii_digit())
                || !matches!(seed.parse::<u64>(), Ok(value) if value > 0)
            {
                return Err("thermal_noise.seed must be a canonical positive u64 decimal string");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderAdaptiveTimestepState {
    #[serde(default = "default_adaptive_tolerance_mode")]
    pub tolerance_mode: String,
    #[serde(default)]
    pub atol: String,
    #[serde(default)]
    pub rtol: String,
    #[serde(default)]
    pub dt_initial: String,
    #[serde(default)]
    pub dt_min: String,
    #[serde(default)]
    pub dt_max: String,
    #[serde(default)]
    pub safety: String,
    #[serde(default)]
    pub growth_limit: String,
    #[serde(default)]
    pub shrink_limit: String,
    #[serde(default)]
    pub max_spin_rotation: String,
    #[serde(default)]
    pub norm_tolerance: String,
}

fn default_adaptive_tolerance_mode() -> String {
    "advanced".to_string()
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderSolverState {
    #[serde(default = "default_solver_integrator")]
    pub integrator: String,
    /// A payload that omits the field means "no fixed step was authored"; the
    /// `Default` value below only seeds new empty scenes. Filling `1e-13` on
    /// deserialization would combine a fixed step with adaptive controls and
    /// invent a step the original script never had.
    #[serde(default)]
    pub fixed_timestep: String,
    #[serde(default)]
    pub dt_initial: String,
    #[serde(default)]
    pub dt_min: String,
    #[serde(default)]
    pub dt_max: String,
    #[serde(default)]
    pub max_err: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive_timestep: Option<ScriptBuilderAdaptiveTimestepState>,
    #[serde(default)]
    pub demag_interval_s: String,
    /// Gyromagnetic ratio in rad/(s*T) when the authored study sets one that
    /// differs from the canonical default; empty means "use the default".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub gamma: String,
    #[serde(default = "default_solver_relax_algorithm")]
    pub relax_algorithm: String,
    #[serde(default = "default_solver_torque_tol")]
    pub torque_tolerance: String,
    #[serde(default = "default_solver_energy_tol")]
    pub energy_tolerance: String,
    #[serde(default = "default_solver_max_steps")]
    pub max_relax_steps: String,
}

impl Default for ScriptBuilderSolverState {
    fn default() -> Self {
        Self {
            integrator: default_solver_integrator(),
            fixed_timestep: default_solver_timestep(),
            dt_initial: String::new(),
            dt_min: String::new(),
            dt_max: String::new(),
            max_err: String::new(),
            adaptive_timestep: None,
            demag_interval_s: String::new(),
            gamma: String::new(),
            relax_algorithm: default_solver_relax_algorithm(),
            torque_tolerance: default_solver_torque_tol(),
            energy_tolerance: default_solver_energy_tol(),
            max_relax_steps: default_solver_max_steps(),
        }
    }
}

fn deserialize_optional_string_or_number<'de, D>(
    deserializer: D,
) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(Value::Number(n)) => {
            if n.as_f64().is_some_and(f64::is_finite) {
                Ok(Some(n.to_string()))
            } else {
                Err(serde::de::Error::custom(
                    "expected a finite numeric value or string",
                ))
            }
        }
        Some(other) => Err(serde::de::Error::custom(format!(
            "expected a string or finite number, got {other}"
        ))),
    }
}

fn deserialize_string_or_number<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(deserialize_optional_string_or_number(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderMeshState {
    #[serde(default, skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_present_mesh_value")]
    pub algorithm_2d: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_present_mesh_value")]
    pub algorithm_3d: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_mode: Option<String>,
    #[serde(default, deserialize_with = "deserialize_string_or_number")]
    pub hmax: String,
    #[serde(default, deserialize_with = "deserialize_string_or_number")]
    pub hmin: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub maximum_element_size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub minimum_element_size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibrate_for: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_preset: Option<String>,
    #[serde(default = "default_mesh_size_factor")]
    pub size_factor: f64,
    #[serde(default)]
    pub size_from_curvature: i64,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub curvature_factor: Option<String>,
    #[serde(default, deserialize_with = "deserialize_string_or_number")]
    pub growth_rate: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub maximum_element_growth_rate: Option<String>,
    #[serde(default)]
    pub narrow_regions: i64,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub narrow_region_resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_size_from_curvature: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_narrow_regions: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub resolved_growth_rate: Option<String>,
    #[serde(default = "default_mesh_smoothing")]
    pub smoothing_steps: i64,
    #[serde(default)]
    pub optimize: String,
    #[serde(default = "default_mesh_opt_iters")]
    pub optimize_iterations: i64,
    #[serde(default, skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_present_mesh_value")]
    pub compute_quality: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_present_mesh_value")]
    pub per_element_quality: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub interface_hmax: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub interface_thickness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub transition_distance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub transition_growth: Option<String>,
    #[serde(default)]
    pub adaptive_enabled: bool,
    #[serde(default = "default_adaptive_mesh_policy")]
    pub adaptive_policy: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive_indicator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive_target_quantity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive_convergence_metric: Option<String>,
    #[serde(default = "default_adaptive_mesh_theta")]
    pub adaptive_theta: f64,
    #[serde(default, deserialize_with = "deserialize_string_or_number")]
    pub adaptive_h_min: String,
    #[serde(default, deserialize_with = "deserialize_string_or_number")]
    pub adaptive_h_max: String,
    #[serde(default = "default_adaptive_mesh_max_passes")]
    pub adaptive_max_passes: u32,
    #[serde(default, deserialize_with = "deserialize_string_or_number")]
    pub adaptive_error_tolerance: String,
    /// Global FEM element order; missing means "not authored" and preserves
    /// the loaded script value during canonical rewrites.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<i64>,
    /// Retain the script-level Build request independently of per-object flags.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_requested: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub periodic_pair_ids: Vec<String>,
    /// Volume input from Study.objects.mesh.defaults(source=...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_mesh_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_mesh_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_region_markers: Option<Vec<fullmag_ir::FemDomainRegionMarkerIR>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_object_region_markers: Option<Vec<fullmag_ir::FemDomainRegionMarkerIR>>,
}

impl Default for ScriptBuilderMeshState {
    fn default() -> Self {
        Self {
            algorithm_2d: None,
            algorithm_3d: None,
            size_mode: None,
            hmax: String::new(),
            hmin: String::new(),
            maximum_element_size: None,
            minimum_element_size: None,
            calibrate_for: None,
            size_preset: None,
            size_factor: default_mesh_size_factor(),
            size_from_curvature: 0,
            curvature_factor: None,
            growth_rate: String::new(),
            maximum_element_growth_rate: None,
            narrow_regions: 0,
            narrow_region_resolution: None,
            resolved_size_from_curvature: None,
            resolved_narrow_regions: None,
            resolved_growth_rate: None,
            smoothing_steps: default_mesh_smoothing(),
            optimize: String::new(),
            optimize_iterations: default_mesh_opt_iters(),
            compute_quality: None,
            per_element_quality: None,
            interface_hmax: None,
            interface_thickness: None,
            transition_distance: None,
            transition_growth: None,
            adaptive_enabled: false,
            adaptive_policy: default_adaptive_mesh_policy(),
            adaptive_indicator: None,
            adaptive_target_quantity: None,
            adaptive_convergence_metric: None,
            adaptive_theta: default_adaptive_mesh_theta(),
            adaptive_h_min: String::new(),
            adaptive_h_max: String::new(),
            adaptive_max_passes: default_adaptive_mesh_max_passes(),
            adaptive_error_tolerance: String::new(),
            order: None,
            periodic_pair_ids: Vec::new(),
            build_requested: None,
            source: None,
            domain_mesh_mode: None,
            domain_mesh_source: None,
            domain_region_markers: None,
            domain_object_region_markers: None,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderMeshSizeFieldState {
    pub kind: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderMeshOperationState {
    pub kind: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(try_from = "crate::universe_state::UniverseStateWire")]
pub struct ScriptBuilderUniverseState {
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub airbox_hmax: Option<f64>,
    // --- Commit 3: first-class mesh semantics ---
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub airbox_hmin: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub airbox_growth_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub airbox_grading: Option<String>,
    /// Air target `c * R` at curved magnetic surfaces (docs/physics/0107).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub airbox_curvature_factor: Option<f64>,
    /// Element-count control across air gaps (docs/physics/0107).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub airbox_narrow_region_resolution: Option<f64>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct DomainFrameDeclaredUniverseState {
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub airbox_hmax: Option<f64>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct DomainFrameState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_universe: Option<DomainFrameDeclaredUniverseState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_bounds_min: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_bounds_max: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_bounds_min: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_bounds_max: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_extent: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_center: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_source: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderStageState {
    pub kind: String,
    pub entrypoint_kind: String,
    #[serde(default)]
    pub integrator: String,
    #[serde(default)]
    pub fixed_timestep: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive_timestep: Option<ScriptBuilderAdaptiveTimestepState>,
    #[serde(default)]
    pub until_seconds: String,
    #[serde(default, rename = "algorithm", alias = "relax_algorithm")]
    pub relax_algorithm: String,
    #[serde(default)]
    pub torque_tolerance: String,
    #[serde(default)]
    pub energy_tolerance: String,
    #[serde(default)]
    pub max_steps: String,
    /// Eigenmode fields — only meaningful when kind == "eigenmodes"
    #[serde(default)]
    pub eigen_count: String,
    #[serde(default)]
    pub eigen_target: String,
    #[serde(default)]
    pub eigen_include_demag: bool,
    #[serde(default)]
    pub eigen_equilibrium_source: String,
    #[serde(default)]
    pub eigen_normalization: String,
    #[serde(default)]
    pub eigen_target_frequency: String,
    #[serde(default)]
    pub eigen_damping_policy: String,
    #[serde(default)]
    pub eigen_k_vector: String,
    #[serde(default)]
    pub eigen_spin_wave_bc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eigen_spin_wave_bc_config: Option<Value>,
    #[serde(default, flatten, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StudyPrimitiveStageKind {
    Relax,
    Run,
    Eigenmodes,
    NonlinearDispersion,
    FloquetStability,
    DispersiveNep,
    FrequencyResponse,
    Hysteresis,
    IvSweep,
    BiasCurrentSweep,
    RfFrequencySweep,
    AntennaFieldSolve,
    ChangeDevice,
    AddFieldDrive,
    AddMaskFieldDrive,
    UpdateMaskFieldDrive,
    RemoveFieldDrive,
    TableAutosave,
    Autosave,
    FftResponse,
    SetField,
    SetCurrent,
    SetTransportCurrent,
    SetSpinTorqueEnabled,
    SaveState,
    LoadState,
    Export,
}

impl StudyPrimitiveStageKind {
    pub const ALL: &'static [Self] = &[
        Self::Relax,
        Self::Run,
        Self::Eigenmodes,
        Self::NonlinearDispersion,
        Self::FloquetStability,
        Self::DispersiveNep,
        Self::FrequencyResponse,
        Self::Hysteresis,
        Self::IvSweep,
        Self::BiasCurrentSweep,
        Self::RfFrequencySweep,
        Self::AntennaFieldSolve,
        Self::ChangeDevice,
        Self::AddFieldDrive,
        Self::AddMaskFieldDrive,
        Self::UpdateMaskFieldDrive,
        Self::RemoveFieldDrive,
        Self::TableAutosave,
        Self::Autosave,
        Self::FftResponse,
        Self::SetField,
        Self::SetCurrent,
        Self::SetTransportCurrent,
        Self::SetSpinTorqueEnabled,
        Self::SaveState,
        Self::LoadState,
        Self::Export,
    ];

    /// These canonical pipeline nodes configure later physical inputs in the
    /// sequential materializer. They require no independent worker task.
    pub fn is_pipeline_input_configuration(self) -> bool {
        matches!(
            self,
            Self::SetField | Self::SetCurrent | Self::SetTransportCurrent | Self::SetSpinTorqueEnabled
                | Self::AddFieldDrive | Self::AddMaskFieldDrive
                | Self::UpdateMaskFieldDrive | Self::RemoveFieldDrive
                | Self::TableAutosave | Self::Autosave
        )
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StudyMacroStageKind {
    HysteresisLoop,
    FieldSweepRelax,
    FieldSweepRelaxSnapshot,
    RelaxRun,
    RelaxEigenmodes,
    ParameterSweep,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StudyPipelineNodeSource {
    UiAuthored,
    ScriptImported,
    MacroGenerated,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct PrimitiveStageNode {
    pub id: String,
    pub label: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<StudyPipelineNodeSource>,
    pub stage_kind: StudyPrimitiveStageKind,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub payload: BTreeMap<String, Value>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct MacroStageNode {
    pub id: String,
    pub label: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<StudyPipelineNodeSource>,
    pub macro_kind: StudyMacroStageKind,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub config: BTreeMap<String, Value>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct StageGroupNode {
    pub id: String,
    pub label: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<StudyPipelineNodeSource>,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<StudyPipelineNode>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SweepAxisGenerator {
    Linspace {
        start_si: f64,
        stop_si: f64,
        count: usize,
    },
    Logspace {
        start_si: f64,
        stop_si: f64,
        count: usize,
    },
    ExplicitList {
        values_si: Vec<f64>,
    },
    SymmetricLoop {
        peak_si: f64,
        points_per_branch: usize,
    },
}

impl SweepAxisGenerator {
    /// Compute the deterministic sample count produced by this generator and
    /// enforce `1..=MAX_SWEEP_AXIS_SAMPLES` before any allocation occurs.
    pub fn expected_len(&self) -> Result<usize, String> {
        let len = match self {
            Self::Linspace { count, .. } => {
                if *count == 0 {
                    return Err("linspace count must be >= 1".to_string());
                }
                *count
            }
            Self::Logspace { count, .. } => {
                if *count == 0 {
                    return Err("logspace count must be >= 1".to_string());
                }
                *count
            }
            Self::ExplicitList { values_si } => {
                if values_si.is_empty() {
                    return Err("explicit_list values_si must not be empty".to_string());
                }
                values_si.len()
            }
            Self::SymmetricLoop {
                points_per_branch, ..
            } => {
                if *points_per_branch < 2 {
                    return Err("symmetric_loop points_per_branch must be >= 2".to_string());
                }
                points_per_branch
                    .checked_mul(2)
                    .and_then(|v| v.checked_sub(1))
                    .ok_or_else(|| "symmetric_loop length overflow".to_string())?
            }
        };
        if len > MAX_SWEEP_AXIS_SAMPLES {
            return Err(format!(
                "sweep axis generator sample count {len} exceeds maximum allowed {MAX_SWEEP_AXIS_SAMPLES}"
            ));
        }
        Ok(len)
    }

    /// Expand this axis generator deterministically into SI sample coordinates,
    /// preserving declared scan order (including descending scans and single-point scans).
    pub fn expand_values_si(&self) -> Result<Vec<f64>, String> {
        let expected_len = self.expected_len()?;
        match self {
            Self::Linspace {
                start_si,
                stop_si,
                count,
            } => {
                if !start_si.is_finite() || !stop_si.is_finite() {
                    return Err("linspace start_si and stop_si must be finite".to_string());
                }
                if *count == 1 {
                    return Ok(vec![*start_si]);
                }
                let denom = (*count - 1) as f64;
                let mut out = Vec::with_capacity(expected_len);
                for i in 0..*count {
                    let value = if i == 0 {
                        *start_si
                    } else if i + 1 == *count {
                        *stop_si
                    } else {
                        *start_si + (*stop_si - *start_si) * (i as f64 / denom)
                    };
                    if !value.is_finite() {
                        return Err(format!("linspace produced non-finite value at index {i}"));
                    }
                    out.push(value);
                }
                Ok(out)
            }
            Self::Logspace {
                start_si,
                stop_si,
                count,
            } => {
                if !start_si.is_finite() || !stop_si.is_finite() {
                    return Err("logspace start_si and stop_si must be finite".to_string());
                }
                if *start_si <= 0.0 || *stop_si <= 0.0 {
                    return Err(
                        "logspace start_si and stop_si must be strictly positive".to_string()
                    );
                }
                if *count == 1 {
                    return Ok(vec![*start_si]);
                }
                let log_start = start_si.ln();
                let log_stop = stop_si.ln();
                let denom = (*count - 1) as f64;
                let mut out = Vec::with_capacity(expected_len);
                for i in 0..*count {
                    let value = if i == 0 {
                        *start_si
                    } else if i + 1 == *count {
                        *stop_si
                    } else {
                        (log_start + (log_stop - log_start) * (i as f64 / denom)).exp()
                    };
                    if !value.is_finite() {
                        return Err(format!("logspace produced non-finite value at index {i}"));
                    }
                    out.push(value);
                }
                Ok(out)
            }
            Self::ExplicitList { values_si } => {
                for (i, value) in values_si.iter().enumerate() {
                    if !value.is_finite() {
                        return Err(format!(
                            "explicit_list values_si[{i}] must be finite"
                        ));
                    }
                }
                Ok(values_si.clone())
            }
            Self::SymmetricLoop {
                peak_si,
                points_per_branch,
            } => {
                if !peak_si.is_finite() || *peak_si <= 0.0 {
                    return Err(
                        "symmetric_loop peak_si must be finite and strictly positive".to_string(),
                    );
                }
                let denom = (*points_per_branch - 1) as f64;
                let mut out = Vec::with_capacity(expected_len);
                // Descending branch: +peak_si -> -peak_si (factored to avoid 2.0 * peak_si overflow)
                for i in 0..*points_per_branch {
                    let value = if i == 0 {
                        *peak_si
                    } else if i + 1 == *points_per_branch {
                        -*peak_si
                    } else {
                        *peak_si * (1.0 - 2.0 * (i as f64 / denom))
                    };
                    if !value.is_finite() {
                        return Err(format!(
                            "symmetric_loop produced non-finite value at descending index {i}"
                        ));
                    }
                    out.push(value);
                }
                // Ascending branch: -peak_si -> +peak_si (skipping duplicate turnaround vertex)
                for i in 1..*points_per_branch {
                    let value = if i + 1 == *points_per_branch {
                        *peak_si
                    } else {
                        *peak_si * (2.0 * (i as f64 / denom) - 1.0)
                    };
                    if !value.is_finite() {
                        return Err(format!(
                            "symmetric_loop produced non-finite value at ascending index {i}"
                        ));
                    }
                    out.push(value);
                }
                Ok(out)
            }
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct SweepAxisSpec {
    pub name: String,
    pub target_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<String>,
    pub generator: SweepAxisGenerator,
    pub si_unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_unit: Option<String>,
    #[serde(default)]
    pub values_si: Vec<f64>,
}

impl SweepAxisSpec {
    pub fn validate(&self) -> Result<(), String> {
        let mut chars = self.name.chars();
        let valid_name = match chars.next() {
            Some(first) if first.is_ascii_alphabetic() || first == '_' => {
                chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
            }
            _ => false,
        };
        if !valid_name {
            return Err(format!(
                "sweep axis name '{}' must be a valid ASCII identifier",
                self.name
            ));
        }
        if self.target_path.trim().is_empty() {
            return Err(format!(
                "sweep axis '{}' target_path must not be empty",
                self.name
            ));
        }
        if !CANONICAL_SWEEP_SI_UNITS.contains(&self.si_unit.as_str()) {
            return Err(format!(
                "sweep axis '{}' si_unit '{}' is not a canonical SI unit (allowed: {}; display-only units belong in display_unit)",
                self.name,
                self.si_unit,
                CANONICAL_SWEEP_SI_UNITS.join(", ")
            ));
        }
        if self.values_si.is_empty() {
            return Err(format!(
                "sweep axis '{}' values_si must not be empty",
                self.name
            ));
        }
        let expected_len = self
            .generator
            .expected_len()
            .map_err(|err| format!("sweep axis '{}' generator error: {err}", self.name))?;
        if self.values_si.len() != expected_len {
            return Err(format!(
                "sweep axis '{}' values_si length {} does not match generator length {}",
                self.name,
                self.values_si.len(),
                expected_len
            ));
        }
        let expected = self
            .generator
            .expand_values_si()
            .map_err(|err| format!("sweep axis '{}' generator error: {err}", self.name))?;
        for (idx, (actual, exp)) in self.values_si.iter().zip(expected.iter()).enumerate() {
            if !actual.is_finite() {
                return Err(format!(
                    "sweep axis '{}' values_si[{idx}] must be finite",
                    self.name
                ));
            }
            let tol = 1.0e-12 * 1.0_f64.max(exp.abs());
            if (actual - exp).abs() > tol {
                return Err(format!(
                    "sweep axis '{}' values_si[{idx}] ({actual}) does not match generator sample ({exp}) within tolerance {tol}",
                    self.name
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SweepCombinator {
    #[default]
    Product,
    Zip,
}

fn default_sweep_compute_routing_target() -> String {
    "local".to_string()
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SweepComputeRoutingSpec {
    #[serde(default = "default_sweep_compute_routing_target")]
    pub default: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stage_kind_routes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_workers: Option<u32>,
}

impl Default for SweepComputeRoutingSpec {
    fn default() -> Self {
        Self {
            default: default_sweep_compute_routing_target(),
            stage_kind_routes: BTreeMap::new(),
            max_workers: None,
        }
    }
}

impl SweepComputeRoutingSpec {
    pub fn validate(&self) -> Result<(), String> {
        if self.default.trim().is_empty() {
            return Err("compute_routing.default must not be empty".to_string());
        }
        for (stage_kind, route) in &self.stage_kind_routes {
            if stage_kind.trim().is_empty() || route.trim().is_empty() {
                return Err(
                    "compute_routing.stage_kind_routes keys and targets must not be empty"
                        .to_string(),
                );
            }
        }
        if let Some(workers) = self.max_workers {
            if !(1..=32).contains(&workers) {
                return Err(format!(
                    "compute_routing.max_workers must be in 1..=32, got {workers}"
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct SweepLoopNode {
    pub id: String,
    pub label: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<StudyPipelineNodeSource>,
    pub axes: Vec<SweepAxisSpec>,
    #[serde(default)]
    pub combinator: SweepCombinator,
    pub state_policy: SweepStatePolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalidation_scope: Option<SweepInvalidationScope>,
    #[serde(default)]
    pub field_retention: ModalFieldRetentionPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive_bisection: Option<AdaptiveBisectionPolicyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_routing: Option<SweepComputeRoutingSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<StudyPipelineNode>,
}

impl SweepLoopNode {
    /// Count combinations formed by this loop's own axes and combinator.
    pub fn axis_case_count(&self) -> Result<usize, String> {
        if self.axes.is_empty() {
            return Err(format!("sweep '{}' must declare at least one axis", self.id));
        }
        match self.combinator {
            SweepCombinator::Product => {
                let mut total = 1_usize;
                for axis in &self.axes {
                    let len = axis.values_si.len();
                    if len == 0 {
                        return Err(format!(
                            "sweep '{}' axis '{}' must have at least one sample",
                            self.id, axis.name
                        ));
                    }
                    total = total.checked_mul(len).ok_or_else(|| {
                        format!("sweep '{}' case count overflowed usize", self.id)
                    })?;
                }
                Ok(total)
            }
            SweepCombinator::Zip => {
                let expected = self.axes[0].values_si.len();
                if expected == 0 {
                    return Err(format!(
                        "sweep '{}' axis '{}' must have at least one sample",
                        self.id, self.axes[0].name
                    ));
                }
                for axis in &self.axes[1..] {
                    if axis.values_si.len() != expected {
                        return Err(format!(
                            "sweep '{}' zip combinator requires equal axis lengths: expected {expected}, axis '{}' has {}",
                            self.id,
                            axis.name,
                            axis.values_si.len()
                        ));
                    }
                }
                Ok(expected)
            }
        }
    }

    fn enabled_nested_sweeps(&self) -> Vec<&SweepLoopNode> {
        fn collect<'a>(nodes: &'a [StudyPipelineNode], out: &mut Vec<&'a SweepLoopNode>) {
            for node in nodes {
                match node {
                    StudyPipelineNode::Sweep(child) if child.enabled => out.push(child),
                    StudyPipelineNode::Group(group) if group.enabled => {
                        collect(&group.children, out);
                    }
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        collect(&self.children, &mut out);
        out
    }

    /// Count total expanded cases across this loop and any enabled nested sweep child.
    /// Rejects multiple sibling nested sweeps at the same level consistently with the DAG planner.
    pub fn total_case_count(&self) -> Result<usize, String> {
        let local = self.axis_case_count()?;
        let nested = self.enabled_nested_sweeps();
        if nested.len() > 1 {
            return Err(format!(
                "sweep '{}' contains {} enabled sibling nested sweeps; at most 1 nested sweep per level is supported",
                self.id,
                nested.len()
            ));
        }
        let multiplier = match nested.first() {
            Some(child) => child.total_case_count()?,
            None => 1,
        };
        local
            .checked_mul(multiplier)
            .ok_or_else(|| format!("sweep '{}' total case count overflowed usize", self.id))
    }

    /// Structural and parameter-domain validation of a `SweepLoopNode`.
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_empty()
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(format!(
                "sweep id '{}' must be non-empty and match [a-zA-Z0-9_-]+",
                self.id
            ));
        }
        if self.label.trim().is_empty() {
            return Err(format!("sweep '{}' label must not be empty", self.id));
        }
        if self.axes.is_empty() {
            return Err(format!("sweep '{}' must declare at least one axis", self.id));
        }
        let mut seen_axes = BTreeSet::new();
        for axis in &self.axes {
            axis.validate()?;
            if !seen_axes.insert(axis.name.as_str()) {
                return Err(format!(
                    "sweep '{}' declares duplicate axis name '{}'",
                    self.id, axis.name
                ));
            }
        }
        let _ = self.axis_case_count()?;
        match &self.state_policy {
            SweepStatePolicy::Independent { seed } => {
                seed.validate()?;
            }
            SweepStatePolicy::Continuation {
                carry_ports,
                rollback_supervisor,
            } => {
                for rule in carry_ports {
                    rule.validate()?;
                }
                if let Some(supervisor) = rollback_supervisor {
                    let mut errs = Vec::new();
                    supervisor.validate("state_policy.rollback_supervisor", &mut errs);
                    if !errs.is_empty() {
                        return Err(errs.join("; "));
                    }
                }
            }
            SweepStatePolicy::PipelinedContinuation {
                carry_ports,
                rollback_supervisor,
                sequential_prefix_until_stage_id,
            } => {
                if sequential_prefix_until_stage_id.trim().is_empty() {
                    return Err(format!(
                        "sweep '{}' pipelined_continuation requires non-empty sequential_prefix_until_stage_id",
                        self.id
                    ));
                }
                for rule in carry_ports {
                    rule.validate()?;
                }
                if let Some(supervisor) = rollback_supervisor {
                    let mut errs = Vec::new();
                    supervisor.validate("state_policy.rollback_supervisor", &mut errs);
                    if !errs.is_empty() {
                        return Err(errs.join("; "));
                    }
                }
            }
        }
        self.field_retention.validate()?;
        if let Some(bisection) = &self.adaptive_bisection {
            bisection.validate()?;
        }
        if let Some(routing) = &self.compute_routing {
            routing.validate()?;
        }
        if self.children.is_empty() {
            return Err(format!(
                "sweep '{}' must contain at least one child node",
                self.id
            ));
        }
        let nested = self.enabled_nested_sweeps();
        if nested.len() > 1 {
            return Err(format!(
                "sweep '{}' contains {} enabled sibling nested sweeps; at most 1 nested sweep per level is supported",
                self.id,
                nested.len()
            ));
        }
        if let Some(child) = nested.first() {
            child.validate()?;
        }
        let _ = self.total_case_count()?;
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(tag = "node_kind", rename_all = "snake_case")]
pub enum StudyPipelineNode {
    Primitive(PrimitiveStageNode),
    Macro(MacroStageNode),
    Group(StageGroupNode),
    Sweep(SweepLoopNode),
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct StudyPipelineDocument {
    #[serde(default = "default_study_pipeline_version")]
    pub version: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<StudyPipelineNode>,
}

impl Default for StudyPipelineDocument {
    fn default() -> Self {
        Self {
            version: default_study_pipeline_version(),
            nodes: Vec::new(),
        }
    }
}

pub type StudyDocumentV2 = StudyPipelineDocument;

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderInitialState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnet_name: Option<String>,
    pub source_path: String,
    pub format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_index: Option<i64>,
}

#[derive(Debug, Default, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderMaterialState {
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "Ms")]
    pub ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "Aex")]
    pub aex: Option<f64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "A_perp",
        alias = "exchange_stiffness_perp",
        alias = "aex_perp"
    )]
    pub a_perp: Option<f64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "Tc",
        alias = "curie_temperature",
        alias = "tc"
    )]
    pub tc: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "Dind")]
    pub dind: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "Dbulk")]
    pub dbulk: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "Ku1")]
    pub ku1: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "Ku2")]
    pub ku2: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "Kc1")]
    pub kc1: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "Kc2")]
    pub kc2: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "Kc3")]
    pub kc3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density_kg_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elastic_symmetry: Option<crate::MaterialElasticSymmetry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub youngs_modulus_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poissons_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c11_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c12_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c44_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c13_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c33_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c14_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c22_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c23_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c55_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c66_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voigt_21_pa: Option<[f64; 21]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crystal_rotation_so3: Option<[[f64; 3]; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_damping_eta_m_per_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_damping: Option<crate::MaterialMechanicalDamping>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetoelastic_kind: Option<crate::MaterialMagnetoelasticKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b1_j_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b2_j_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b3_j_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b4_j_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lambda_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lambda_100: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lambda_111: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anisotropy_reference: Option<crate::MaterialAnisotropyReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_lattice_rotation: Option<bool>,
}

impl ScriptBuilderMaterialState {
    pub fn has_magnetic_fields(&self) -> bool {
        self.ms.is_some()
            || self.aex.is_some()
            || self.a_perp.is_some()
            || self.tc.is_some()
            || self.alpha.is_some()
            || self.dind.is_some()
            || self.dbulk.is_some()
            || self.ku1.is_some()
            || self.ku2.is_some()
            || self.kc1.is_some()
            || self.kc2.is_some()
            || self.kc3.is_some()
    }

    pub fn has_mechanical_fields(&self) -> bool {
        self.density_kg_m3.is_some()
            || self.elastic_symmetry.is_some()
            || self.youngs_modulus_pa.is_some()
            || self.poissons_ratio.is_some()
            || self.c11_pa.is_some()
            || self.c12_pa.is_some()
            || self.c44_pa.is_some()
            || self.c13_pa.is_some()
            || self.c33_pa.is_some()
            || self.c14_pa.is_some()
            || self.c22_pa.is_some()
            || self.c23_pa.is_some()
            || self.c55_pa.is_some()
            || self.c66_pa.is_some()
            || self.voigt_21_pa.is_some()
            || self.crystal_rotation_so3.is_some()
            || self.mechanical_damping_eta_m_per_s.is_some()
            || self.mechanical_damping.is_some()
    }

    pub fn has_magnetoelastic_fields(&self) -> bool {
        self.magnetoelastic_kind.is_some()
            || self.b1_j_m3.is_some()
            || self.b2_j_m3.is_some()
            || self.b3_j_m3.is_some()
            || self.b4_j_m3.is_some()
            || self.lambda_s.is_some()
            || self.lambda_100.is_some()
            || self.lambda_111.is_some()
            || self.anisotropy_reference.is_some()
            || self.include_lattice_rotation.is_some()
    }

    pub fn to_source_properties(&self) -> crate::SceneMaterialSourceProperties {
        crate::SceneMaterialSourceProperties {
            ms: self.ms,
            aex: self.aex,
            a_perp: self.a_perp,
            tc: self.tc,
            alpha: self.alpha,
            dind: self.dind,
            dbulk: self.dbulk,
            density_kg_m3: self.density_kg_m3,
            elastic_symmetry: self.elastic_symmetry,
            youngs_modulus_pa: self.youngs_modulus_pa,
            poissons_ratio: self.poissons_ratio,
            c11_pa: self.c11_pa,
            c12_pa: self.c12_pa,
            c44_pa: self.c44_pa,
            c13_pa: self.c13_pa,
            c33_pa: self.c33_pa,
            c14_pa: self.c14_pa,
            c22_pa: self.c22_pa,
            c23_pa: self.c23_pa,
            c55_pa: self.c55_pa,
            c66_pa: self.c66_pa,
            voigt_21_pa: self.voigt_21_pa,
            crystal_rotation_so3: self.crystal_rotation_so3,
            mechanical_damping_eta_m_per_s: self.mechanical_damping_eta_m_per_s,
            mechanical_damping: self.mechanical_damping.clone(),
            magnetoelastic_kind: self.magnetoelastic_kind,
            b1_j_m3: self.b1_j_m3,
            b2_j_m3: self.b2_j_m3,
            b3_j_m3: self.b3_j_m3,
            b4_j_m3: self.b4_j_m3,
            lambda_s: self.lambda_s,
            lambda_100: self.lambda_100,
            lambda_111: self.lambda_111,
            anisotropy_reference: self.anisotropy_reference,
            include_lattice_rotation: self.include_lattice_rotation,
        }
    }

    pub fn from_source_properties(props: &crate::SceneMaterialSourceProperties) -> Self {
        Self {
            ms: props.ms,
            aex: props.aex,
            a_perp: props.a_perp,
            tc: props.tc,
            alpha: props.alpha,
            dind: props.dind,
            dbulk: props.dbulk,
            ku1: None,
            ku2: None,
            kc1: None,
            kc2: None,
            kc3: None,
            density_kg_m3: props.density_kg_m3,
            elastic_symmetry: props.elastic_symmetry,
            youngs_modulus_pa: props.youngs_modulus_pa,
            poissons_ratio: props.poissons_ratio,
            c11_pa: props.c11_pa,
            c12_pa: props.c12_pa,
            c44_pa: props.c44_pa,
            c13_pa: props.c13_pa,
            c33_pa: props.c33_pa,
            c14_pa: props.c14_pa,
            c22_pa: props.c22_pa,
            c23_pa: props.c23_pa,
            c55_pa: props.c55_pa,
            c66_pa: props.c66_pa,
            voigt_21_pa: props.voigt_21_pa,
            crystal_rotation_so3: props.crystal_rotation_so3,
            mechanical_damping_eta_m_per_s: props.mechanical_damping_eta_m_per_s,
            mechanical_damping: props.mechanical_damping.clone(),
            magnetoelastic_kind: props.magnetoelastic_kind,
            b1_j_m3: props.b1_j_m3,
            b2_j_m3: props.b2_j_m3,
            b3_j_m3: props.b3_j_m3,
            b4_j_m3: props.b4_j_m3,
            lambda_s: props.lambda_s,
            lambda_100: props.lambda_100,
            lambda_111: props.lambda_111,
            anisotropy_reference: props.anisotropy_reference,
            include_lattice_rotation: props.include_lattice_rotation,
        }
    }

    pub fn to_elasticity_module_ir(
        &self,
        object_id: &str,
    ) -> Result<fullmag_ir::ObjectElasticityModuleIR, String> {
        self.to_source_properties().to_elasticity_module_ir(object_id)
    }

    pub fn to_magnetoelastic_module_ir(
        &self,
        object_id: &str,
    ) -> Result<fullmag_ir::ObjectMagnetoelasticModuleIR, String> {
        self.to_source_properties()
            .to_magnetoelastic_module_ir(object_id)
    }

    pub fn copy_mechanical_fields_from(&mut self, other: &Self) {
        self.density_kg_m3 = other.density_kg_m3;
        self.elastic_symmetry = other.elastic_symmetry;
        self.youngs_modulus_pa = other.youngs_modulus_pa;
        self.poissons_ratio = other.poissons_ratio;
        self.c11_pa = other.c11_pa;
        self.c12_pa = other.c12_pa;
        self.c44_pa = other.c44_pa;
        self.c13_pa = other.c13_pa;
        self.c33_pa = other.c33_pa;
        self.c14_pa = other.c14_pa;
        self.c22_pa = other.c22_pa;
        self.c23_pa = other.c23_pa;
        self.c55_pa = other.c55_pa;
        self.c66_pa = other.c66_pa;
        self.voigt_21_pa = other.voigt_21_pa;
        self.crystal_rotation_so3 = other.crystal_rotation_so3;
        self.mechanical_damping_eta_m_per_s = other.mechanical_damping_eta_m_per_s;
        self.mechanical_damping = other.mechanical_damping.clone();
    }

    pub fn copy_magnetoelastic_fields_from(&mut self, other: &Self) {
        self.magnetoelastic_kind = other.magnetoelastic_kind;
        self.b1_j_m3 = other.b1_j_m3;
        self.b2_j_m3 = other.b2_j_m3;
        self.b3_j_m3 = other.b3_j_m3;
        self.b4_j_m3 = other.b4_j_m3;
        self.lambda_s = other.lambda_s;
        self.lambda_100 = other.lambda_100;
        self.lambda_111 = other.lambda_111;
        self.anisotropy_reference = other.anisotropy_reference;
        self.include_lattice_rotation = other.include_lattice_rotation;
    }

    pub fn apply_elasticity_module_ir(&mut self, module: &fullmag_ir::ObjectElasticityModuleIR) {
        self.density_kg_m3 = Some(module.density_kg_m3);
        self.youngs_modulus_pa = None;
        self.poissons_ratio = None;
        self.c11_pa = None;
        self.c12_pa = None;
        self.c44_pa = None;
        self.c13_pa = None;
        self.c33_pa = None;
        self.c14_pa = None;
        self.c22_pa = None;
        self.c23_pa = None;
        self.c55_pa = None;
        self.c66_pa = None;
        self.voigt_21_pa = None;
        match &module.stiffness {
            fullmag_ir::StiffnessTensorIR::Isotropic { lambda_pa, mu_pa } => {
                self.elastic_symmetry = Some(crate::MaterialElasticSymmetry::Isotropic);
                let denom = lambda_pa + mu_pa;
                if denom.abs() > 0.0 {
                    self.youngs_modulus_pa =
                        Some(mu_pa * (3.0 * lambda_pa + 2.0 * mu_pa) / denom);
                    self.poissons_ratio = Some(lambda_pa / (2.0 * denom));
                }
            }
            fullmag_ir::StiffnessTensorIR::Cubic {
                c11_pa,
                c12_pa,
                c44_pa,
            } => {
                self.elastic_symmetry = Some(crate::MaterialElasticSymmetry::Cubic);
                self.c11_pa = Some(*c11_pa);
                self.c12_pa = Some(*c12_pa);
                self.c44_pa = Some(*c44_pa);
            }
            fullmag_ir::StiffnessTensorIR::Hexagonal {
                c11_pa,
                c12_pa,
                c13_pa,
                c33_pa,
                c44_pa,
            } => {
                self.elastic_symmetry = Some(crate::MaterialElasticSymmetry::Hexagonal);
                self.c11_pa = Some(*c11_pa);
                self.c12_pa = Some(*c12_pa);
                self.c13_pa = Some(*c13_pa);
                self.c33_pa = Some(*c33_pa);
                self.c44_pa = Some(*c44_pa);
            }
            fullmag_ir::StiffnessTensorIR::Trigonal3m {
                c11_pa,
                c12_pa,
                c13_pa,
                c14_pa,
                c33_pa,
                c44_pa,
            } => {
                self.elastic_symmetry = Some(crate::MaterialElasticSymmetry::Trigonal3m);
                self.c11_pa = Some(*c11_pa);
                self.c12_pa = Some(*c12_pa);
                self.c13_pa = Some(*c13_pa);
                self.c14_pa = Some(*c14_pa);
                self.c33_pa = Some(*c33_pa);
                self.c44_pa = Some(*c44_pa);
            }
            fullmag_ir::StiffnessTensorIR::Tetragonal4mmm {
                c11_pa,
                c12_pa,
                c13_pa,
                c33_pa,
                c44_pa,
                c66_pa,
            } => {
                self.elastic_symmetry = Some(crate::MaterialElasticSymmetry::Tetragonal4mmm);
                self.c11_pa = Some(*c11_pa);
                self.c12_pa = Some(*c12_pa);
                self.c13_pa = Some(*c13_pa);
                self.c33_pa = Some(*c33_pa);
                self.c44_pa = Some(*c44_pa);
                self.c66_pa = Some(*c66_pa);
            }
            fullmag_ir::StiffnessTensorIR::Orthorhombic {
                c11_pa,
                c12_pa,
                c13_pa,
                c22_pa,
                c23_pa,
                c33_pa,
                c44_pa,
                c55_pa,
                c66_pa,
            } => {
                self.elastic_symmetry = Some(crate::MaterialElasticSymmetry::Orthorhombic);
                self.c11_pa = Some(*c11_pa);
                self.c12_pa = Some(*c12_pa);
                self.c13_pa = Some(*c13_pa);
                self.c22_pa = Some(*c22_pa);
                self.c23_pa = Some(*c23_pa);
                self.c33_pa = Some(*c33_pa);
                self.c44_pa = Some(*c44_pa);
                self.c55_pa = Some(*c55_pa);
                self.c66_pa = Some(*c66_pa);
            }
            fullmag_ir::StiffnessTensorIR::AnisotropicVoigt21 { upper_triangle_pa } => {
                self.elastic_symmetry = Some(crate::MaterialElasticSymmetry::Anisotropic);
                self.voigt_21_pa = Some(*upper_triangle_pa);
            }
        }
        self.crystal_rotation_so3 = module.crystal_rotation_so3;
        match &module.damping {
            fullmag_ir::MechanicalDampingIR::None => {
                self.mechanical_damping_eta_m_per_s = None;
                self.mechanical_damping = None;
            }
            fullmag_ir::MechanicalDampingIR::MassProportional { eta_m_per_s } => {
                self.mechanical_damping_eta_m_per_s =
                    if *eta_m_per_s > 0.0 { Some(*eta_m_per_s) } else { None };
                self.mechanical_damping = None;
            }
            fullmag_ir::MechanicalDampingIR::KelvinVoigt {
                viscosity_voigt_pa_s,
            } => {
                self.mechanical_damping_eta_m_per_s = None;
                self.mechanical_damping = Some(crate::MaterialMechanicalDamping::KelvinVoigt {
                    viscosity_voigt_pa_s: Some(*viscosity_voigt_pa_s),
                    fq_longitudinal_hz: None,
                    fq_transverse_hz: None,
                });
            }
            fullmag_ir::MechanicalDampingIR::Rayleigh {
                alpha_r_per_s,
                beta_r_s,
            } => {
                self.mechanical_damping_eta_m_per_s = None;
                self.mechanical_damping = Some(crate::MaterialMechanicalDamping::Rayleigh {
                    alpha_r_per_s: *alpha_r_per_s,
                    beta_r_s: *beta_r_s,
                });
            }
            fullmag_ir::MechanicalDampingIR::Combined {
                eta_m_per_s,
                viscosity_voigt_pa_s,
            } => {
                self.mechanical_damping_eta_m_per_s = None;
                self.mechanical_damping = Some(crate::MaterialMechanicalDamping::Combined {
                    eta_m_per_s: *eta_m_per_s,
                    viscosity_voigt_pa_s: *viscosity_voigt_pa_s,
                });
            }
        }
    }

    pub fn apply_magnetoelastic_module_ir(
        &mut self,
        module: &fullmag_ir::ObjectMagnetoelasticModuleIR,
    ) {
        self.b1_j_m3 = None;
        self.b2_j_m3 = None;
        self.b3_j_m3 = None;
        self.b4_j_m3 = None;
        self.lambda_s = None;
        self.lambda_100 = None;
        self.lambda_111 = None;
        match &module.law {
            fullmag_ir::MagnetostrictionLawIR::Isotropic { lambda_s, .. } => {
                self.magnetoelastic_kind = Some(crate::MaterialMagnetoelasticKind::Isotropic);
                self.lambda_s = Some(*lambda_s);
            }
            fullmag_ir::MagnetostrictionLawIR::Cubic { b1, b2, .. } => {
                self.magnetoelastic_kind = Some(crate::MaterialMagnetoelasticKind::Cubic);
                self.b1_j_m3 = Some(*b1);
                self.b2_j_m3 = Some(*b2);
            }
            fullmag_ir::MagnetostrictionLawIR::Hexagonal {
                b1_pa,
                b2_pa,
                b3_pa,
                b4_pa,
                ..
            } => {
                self.magnetoelastic_kind = Some(crate::MaterialMagnetoelasticKind::Hexagonal);
                self.b1_j_m3 = Some(*b1_pa);
                self.b2_j_m3 = Some(*b2_pa);
                self.b3_j_m3 = Some(*b3_pa);
                self.b4_j_m3 = Some(*b4_pa);
            }
        }
        self.anisotropy_reference = Some(match module.anisotropy_reference {
            fullmag_ir::AnisotropyReferenceIR::Clamped => {
                crate::MaterialAnisotropyReference::Clamped
            }
            fullmag_ir::AnisotropyReferenceIR::StressFree => {
                crate::MaterialAnisotropyReference::StressFree
            }
        });
        self.include_lattice_rotation = Some(module.include_lattice_rotation);
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScriptBuilderMagneticInteractionKind {
    Exchange,
    Demag,
    InterfacialDmi,
    RotatedInterfacialDmi,
    BulkDmi,
    UniaxialAnisotropy,
    CubicAnisotropy,
    Elasticity,
    Magnetoelastic,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderMagneticInteractionEntry {
    pub kind: ScriptBuilderMagneticInteractionKind,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderMagnetizationState {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_index: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapping: Option<MagnetizationMapping>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture_transform: Option<TextureTransform3D>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_params: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_label: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderPerGeometryMeshState {
    #[serde(default = "default_inherit_mesh_mode")]
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_mode: Option<String>,
    #[serde(default, deserialize_with = "deserialize_string_or_number")]
    pub hmax: String,
    #[serde(default, deserialize_with = "deserialize_string_or_number")]
    pub hmin: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub maximum_element_size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub minimum_element_size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibrate_for: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_strategy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through_thickness_elements: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through_thickness_distribution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through_thickness_element_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through_thickness_symmetric: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sweep_face_meshing: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sweep_direction: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact_layer_count: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algorithm_2d: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algorithm_3d: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_factor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_from_curvature: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub curvature_factor: Option<String>,
    #[serde(default, deserialize_with = "deserialize_string_or_number")]
    pub growth_rate: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub maximum_element_growth_rate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrow_regions: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub narrow_region_resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_size_from_curvature: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_narrow_regions: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub resolved_growth_rate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smoothing_steps: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optimize: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optimize_iterations: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_quality: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_element_quality: Option<bool>,
    // --- Commit 3: first-class mesh semantics ---
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub bulk_hmax: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub bulk_hmin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub interface_hmax: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub interface_thickness: Option<String>,
    #[serde(
        default,
        rename = "edge_maximum_element_size",
        alias = "edge_hmax",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional_string_or_number"
    )]
    pub edge_hmax: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub edge_thickness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub edge_transition_distance: Option<String>,
    #[serde(
        default,
        rename = "corner_maximum_element_size",
        alias = "corner_hmax",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional_string_or_number"
    )]
    pub corner_hmax: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub corner_extent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub corner_transition_distance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub transition_distance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_growth: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_optional_string_or_number")]
    pub boundary_layer_thickness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_layer_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_layer_stretching: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boundary_layer_target_surface_selectors: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boundary_layer_target_surface_tags: Vec<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boundary_layer_target_curve_selectors: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boundary_layer_target_curve_tags: Vec<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub size_fields: Vec<ScriptBuilderMeshSizeFieldState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operations: Vec<ScriptBuilderMeshOperationState>,
    #[serde(default)]
    pub build_requested: bool,
}

impl Default for ScriptBuilderPerGeometryMeshState {
    fn default() -> Self {
        Self {
            mode: default_inherit_mesh_mode(),
            size_mode: None,
            hmax: String::new(),
            hmin: String::new(),
            maximum_element_size: None,
            minimum_element_size: None,
            calibrate_for: None,
            size_preset: None,
            mesh_strategy: None,
            order: None,
            through_thickness_elements: None,
            through_thickness_distribution: None,
            through_thickness_element_ratio: None,
            through_thickness_symmetric: None,
            sweep_face_meshing: None,
            topology: None,
            sweep_direction: None,
            element_family: None,
            transition_policy: None,
            exact_layer_count: None,
            source: None,
            algorithm_2d: None,
            algorithm_3d: None,
            size_factor: None,
            size_from_curvature: None,
            curvature_factor: None,
            growth_rate: String::new(),
            maximum_element_growth_rate: None,
            narrow_regions: None,
            narrow_region_resolution: None,
            resolved_size_from_curvature: None,
            resolved_narrow_regions: None,
            resolved_growth_rate: None,
            smoothing_steps: None,
            optimize: None,
            optimize_iterations: None,
            compute_quality: None,
            per_element_quality: None,
            bulk_hmax: None,
            bulk_hmin: None,
            interface_hmax: None,
            interface_thickness: None,
            edge_hmax: None,
            edge_thickness: None,
            edge_transition_distance: None,
            corner_hmax: None,
            corner_extent: None,
            corner_transition_distance: None,
            transition_distance: None,
            transition_growth: None,
            boundary_layer_thickness: None,
            boundary_layer_count: None,
            boundary_layer_stretching: None,
            boundary_layer_target_surface_selectors: Vec::new(),
            boundary_layer_target_surface_tags: Vec::new(),
            boundary_layer_target_curve_selectors: Vec::new(),
            boundary_layer_target_curve_tags: Vec::new(),
            size_fields: Vec::new(),
            operations: Vec::new(),
            build_requested: false,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderMeshInterfaceState {
    pub interface_id: String,
    pub owner_a: String,
    pub owner_b: String,
    #[serde(default)]
    pub config: ScriptBuilderPerGeometryMeshState,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderGeometryEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_asset: Option<crate::scene::SceneImportedGeometryAssetRef>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_name: Option<String>,
    pub geometry_kind: String,
    #[serde(default)]
    pub geometry_params: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_min: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_max: Option<[f64; 3]>,
    pub material: ScriptBuilderMaterialState,
    pub magnetization: ScriptBuilderMagnetizationState,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub physics_stack: Vec<ScriptBuilderMagneticInteractionEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<ScriptBuilderPerGeometryMeshState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub object_regions: Vec<SceneObjectRegion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allocated_region_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_parameter_fields: Vec<SceneMaterialParameterAssignment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voronoi_fields: Vec<crate::SceneVoronoiParameterField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absorbing_boundary: Option<fullmag_ir::AbsorbingBoundaryIR>,
    /// Authored presentation only; this map never selects or activates physics.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub visualization_hint: BTreeMap<String, Value>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ScriptBuilderDriveState {
    pub current_a: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency_hz: Option<f64>,
    #[serde(default)]
    pub phase_rad: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waveform: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ScriptBuilderCurrentModuleState {
    pub kind: String,
    pub name: String,
    pub solver: String,
    pub air_box_factor: f64,
    pub antenna_kind: String,
    #[serde(default)]
    pub antenna_params: Value,
    pub drive: ScriptBuilderDriveState,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ScriptBuilderExcitationAnalysisState {
    pub source: String,
    pub method: String,
    pub propagation_axis: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k_max_rad_per_m: Option<f64>,
    pub samples: u32,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderFdmGridState {
    pub cell: [f64; 3],
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderFdmDemagState {
    #[serde(default = "default_fdm_demag_strategy")]
    pub strategy: String,
    #[serde(default = "default_fdm_demag_mode")]
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fft_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub common_cells: Option<[u32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub common_cells_xy: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub common_cell_size: Option<[f64; 3]>,
    #[serde(default = "default_true")]
    pub explain: bool,
}

impl Default for ScriptBuilderFdmDemagState {
    fn default() -> Self {
        Self {
            strategy: default_fdm_demag_strategy(),
            mode: default_fdm_demag_mode(),
            fft_backend: None,
            common_cells: None,
            common_cells_xy: None,
            common_cell_size: None,
            explain: default_true(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Default)]
pub struct ScriptBuilderFdmState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_cell: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub per_magnet: BTreeMap<String, ScriptBuilderFdmGridState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demag: Option<ScriptBuilderFdmDemagState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_correction: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_phi_floor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_delta_min: Option<f64>,
}

fn default_fdm_demag_strategy() -> String {
    "auto".to_string()
}

fn default_fdm_demag_mode() -> String {
    "auto".to_string()
}

pub(crate) fn deserialize_present_execution_bool<'de, D>(
    deserializer: D,
) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    bool::deserialize(deserializer).map(Some)
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ScriptBuilderState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic_mesh: Option<fullmag_ir::FemAutomaticMeshIR>,
    #[serde(default, skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::domain_mesh_source::deserialize_present_source")]
    pub shared_domain_mesh_source: Option<crate::ScriptBuilderSharedDomainMeshSource>,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_present_execution_bool")]
    pub interactive_session_requested: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_present_execution_bool")]
    pub wait_for_solve: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_precision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_threads: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_resources: Option<fullmag_ir::ComputeResourcesIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_execution: Option<fullmag_ir::ParallelExecutionPolicyIR>,
    #[serde(default)]
    pub pbc: Option<fullmag_ir::FdmPeriodicityIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fem_demag_solver_policy: Option<fullmag_ir::FemLinearSolverPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fem_bb_preconditioner: Option<fullmag_ir::FemGpuBbPreconditionerIR>,
    /// Global magnetic field space. Mesh controls keep their geometric order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fem_magnetization_order: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fem_geometry_order: Option<fullmag_ir::FemGeometryOrderIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fem_p2_formulation: Option<fullmag_ir::FemP2FormulationIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fem_demag_accuracy_contract: Option<fullmag_ir::FemDemagAccuracyContractIR>,
    #[serde(default = "default_true")]
    pub exchange_enabled: bool,
    #[serde(default = "default_true")]
    pub demag_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demag_realization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fdm: Option<ScriptBuilderFdmState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_field: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal_noise: Option<ScriptBuilderThermalNoiseState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamics: Option<Box<crate::SceneStudyDynamicsState>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermodynamics: Option<Box<crate::SceneStudyThermodynamicsState>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotated_interfacial_dmi: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotated_interfacial_dmi_object_ids: Option<Vec<String>>,
    pub solver: ScriptBuilderSolverState,
    pub mesh: ScriptBuilderMeshState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fem_domain_mesh: Option<crate::SceneFemDomainMeshReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub universe: Option<ScriptBuilderUniverseState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_frame: Option<DomainFrameState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stages: Vec<ScriptBuilderStageState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub study_pipeline: Option<StudyPipelineDocument>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_autosave: Option<fullmag_ir::TableAutosaveIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_storage: Option<fullmag_ir::OutputStorageIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_profile: Option<fullmag_ir::ExecutionProfileIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub execution_layers: Vec<fullmag_ir::ExecutionRequestLayerIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_state: Option<ScriptBuilderInitialState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub geometries: Vec<ScriptBuilderGeometryEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_assets: Option<crate::SceneMaterialAssetsMetadata>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mesh_interfaces: Vec<ScriptBuilderMeshInterfaceState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_drives: Vec<fullmag_ir::RegionalFieldDriveIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mask_field_drives: Vec<fullmag_ir::MaskFieldDriveIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub planar_monitors: Vec<fullmag_ir::PlanarMonitorIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub texture_monitors: Vec<fullmag_ir::TextureMonitorIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub current_modules: Vec<ScriptBuilderCurrentModuleState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub current_transports: Vec<crate::SceneCurrentTransport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spin_transports: Vec<crate::SceneSpinTransport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spin_torques: Vec<crate::SceneSpinTorque>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub oersted_terms: Vec<crate::SceneOerstedField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tunnel_barriers: Vec<crate::SceneTunnelBarrier>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exchange_bias_interfaces: Vec<crate::SceneExchangeBiasInterface>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interfacial_anisotropies: Vec<crate::SceneInterfacialAnisotropy>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_circuits: Vec<crate::SceneExternalCircuit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub antenna_port_modes: Vec<fullmag_ir::AntennaPortModeIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub antenna_field_solve_stages: Vec<fullmag_ir::AntennaFieldSolveStageIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub antenna_target_projections: Vec<fullmag_ir::AntennaTargetProjectionRefIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub solved_antenna_drives: Vec<fullmag_ir::SolvedAntennaDriveIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub antenna_spectrum_requests: Vec<fullmag_ir::AntennaSpectrumRequestIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elasticity_modules: Vec<fullmag_ir::ObjectElasticityModuleIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub magnetoelastic_modules: Vec<fullmag_ir::ObjectMagnetoelasticModuleIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub piezoelectric_modules: Vec<fullmag_ir::ObjectPiezoelectricModuleIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub electric_bcs: Vec<fullmag_ir::ElectricBoundaryConditionIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acoustic_drives: Vec<fullmag_ir::AcousticDriveIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mechanical_bcs: Vec<fullmag_ir::MechanicalBoundaryConditionIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mechanical_interfaces: Vec<fullmag_ir::MechanicalInterfaceIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mechanical_loads: Vec<fullmag_ir::MechanicalLoadIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excitation_analysis: Option<ScriptBuilderExcitationAnalysisState>,
}

impl Default for ScriptBuilderState {
    /// An empty builder: every field takes its serde default. Master's
    /// `session_persistence` test calls this and no impl existed.
    fn default() -> Self {
        serde_json::from_value(serde_json::json!({
            "revision": 0,
            "solver": {},
            "mesh": {}
        }))
        .expect("an empty script builder state deserializes from serde defaults")
    }
}

fn default_inherit_mesh_mode() -> String {
    "inherit".to_string()
}

const fn default_true() -> bool {
    true
}

fn default_study_pipeline_version() -> String {
    "study_pipeline.v1".to_string()
}

fn default_adaptive_mesh_policy() -> String {
    "manual".to_string()
}

const fn default_adaptive_mesh_theta() -> f64 {
    0.3
}

const fn default_adaptive_mesh_max_passes() -> u32 {
    5
}

// --- ScriptBuilderSolverState defaults ---

fn default_solver_integrator() -> String {
    "rk45".to_string()
}

fn default_solver_timestep() -> String {
    "1e-13".to_string()
}

fn default_solver_relax_algorithm() -> String {
    "llg_overdamped".to_string()
}

fn default_solver_torque_tol() -> String {
    "1e-4".to_string()
}

fn default_solver_energy_tol() -> String {
    "1e-8".to_string()
}

fn default_solver_max_steps() -> String {
    "5000".to_string()
}

#[cfg(test)]
mod tests {
    use super::{
        ScriptBuilderMeshState, ScriptBuilderPerGeometryMeshState, ScriptBuilderSolverState,
        StudyPipelineDocument, StudyPipelineNode, StudyPrimitiveStageKind,
    };

    #[test]
    fn global_build_request_round_trips_even_when_explicitly_disabled() {
        for requested in [true, false] {
            let raw = serde_json::json!({"build_requested": requested});
            let mesh: ScriptBuilderMeshState = serde_json::from_value(raw).unwrap();
            let wire = serde_json::to_value(mesh).unwrap();
            assert_eq!(wire["build_requested"], requested);
        }
        let legacy = serde_json::to_value(ScriptBuilderMeshState::default()).unwrap();
        assert!(legacy.get("build_requested").is_none());
    }

    #[test]
    fn explicit_shared_domain_mesh_fields_survive_builder_serde_round_trip() {
        let authored = serde_json::json!({
            "domain_mesh_mode": "explicit_shared_domain_mesh",
            "domain_mesh_source": "/user-data/fullmag-domain-roundtrip/relax.mesh.json",
            "domain_region_markers": [
                {"geometry_name": "left", "marker": 1},
                {"geometry_name": "right", "marker": 2}
            ],
            "domain_object_region_markers": [
                {"geometry_name": "left:core", "marker": 3}
            ]
        });
        let mesh: ScriptBuilderMeshState = serde_json::from_value(authored.clone())
            .expect("explicit shared-domain mesh state should deserialize");
        let serialized = serde_json::to_value(&mesh).unwrap();

        for key in [
            "domain_mesh_mode",
            "domain_mesh_source",
            "domain_region_markers",
            "domain_object_region_markers",
        ] {
            assert_eq!(serialized.get(key), authored.get(key), "field {key} was lost");
        }

        let legacy: ScriptBuilderMeshState = serde_json::from_value(serde_json::json!({}))
            .expect("legacy mesh state without shared-domain declaration should deserialize");
        let legacy_serialized = serde_json::to_value(legacy).unwrap();
        for key in [
            "domain_mesh_mode",
            "domain_mesh_source",
            "domain_region_markers",
            "domain_object_region_markers",
        ] {
            assert!(legacy_serialized.get(key).is_none(), "unexpected default for {key}");
        }
    }

    #[test]
    fn legacy_swept_ir_defaults_do_not_claim_exact_mixed_topology() {
        let hints: fullmag_ir::SweptMeshHintsIR = serde_json::from_value(serde_json::json!({
            "sweep_direction": "auto",
            "distribution": {"kind": "uniform", "num_layers": 1}
        }))
        .expect("legacy swept hints should remain readable");

        assert_eq!(hints.element_family, "prism");
        assert_eq!(hints.transition_policy, "reject");
        assert!(!hints.exact_layer_count);
    }

    #[test]
    fn legacy_authoring_mesh_defaults_new_layered_fields_to_absent() {
        let mesh: ScriptBuilderPerGeometryMeshState = serde_json::from_value(serde_json::json!({
            "mesh_strategy": "thin_film_tetrahedral",
            "through_thickness_elements": 1,
            "through_thickness_distribution": "fixed",
            "sweep_face_meshing": "triangular"
        }))
        .expect("legacy authored mesh should remain readable");

        assert_eq!(mesh.topology, None);
        assert_eq!(mesh.sweep_direction, None);
        assert_eq!(mesh.element_family, None);
        assert_eq!(mesh.transition_policy, None);
        assert_eq!(mesh.exact_layer_count, None);
    }

    #[test]
    fn solver_defaults_match_canonical_relax_defaults() {
        let defaults = ScriptBuilderSolverState::default();
        assert_eq!(defaults.integrator, "rk45");
        assert_eq!(defaults.relax_algorithm, "llg_overdamped");
        assert_eq!(defaults.torque_tolerance, "1e-4");
        assert_eq!(defaults.max_relax_steps, "5000");
    }

    #[test]
    fn solver_payload_without_fixed_timestep_does_not_gain_one() {
        let adaptive: ScriptBuilderSolverState = serde_json::from_value(serde_json::json!({
            "integrator": "rk45",
            "dt_initial": "1e-15",
            "dt_max": "1e-11",
            "max_err": "1e-5"
        }))
        .unwrap();
        assert_eq!(adaptive.fixed_timestep, "");
        assert_eq!(adaptive.gamma, "");
        let serialized = serde_json::to_value(&adaptive).unwrap();
        assert!(serialized.get("gamma").is_none());
        // A new empty scene still starts from the canonical fixed step.
        assert_eq!(ScriptBuilderSolverState::default().fixed_timestep, "1e-13");
    }

    #[test]
    fn solver_gamma_survives_a_serde_round_trip() {
        let solver: ScriptBuilderSolverState = serde_json::from_value(serde_json::json!({
            "integrator": "heun",
            "fixed_timestep": "1e-15",
            "gamma": "233728.481992"
        }))
        .unwrap();
        let again: ScriptBuilderSolverState =
            serde_json::from_value(serde_json::to_value(&solver).unwrap()).unwrap();
        assert_eq!(again.gamma, "233728.481992");
        assert_eq!(again.fixed_timestep, "1e-15");
    }

    #[test]
    fn study_pipeline_accepts_hysteresis_primitive_stage() {
        let document: StudyPipelineDocument = serde_json::from_value(serde_json::json!({
            "version": "study_pipeline.v1",
            "nodes": [
                {
                    "id": "stage_1_hysteresis",
                    "label": "",
                    "enabled": true,
                    "source": "script_imported",
                    "node_kind": "primitive",
                    "stage_kind": "hysteresis",
                    "payload": {
                        "kind": "hysteresis",
                        "entrypoint_kind": "flat_hysteresis",
                        "field_min_mT": -100.0,
                        "field_max_mT": 100.0,
                        "field_step_mT": 5.0
                    }
                }
            ]
        }))
        .expect("hysteresis primitive stage should deserialize");

        let StudyPipelineNode::Primitive(node) = &document.nodes[0] else {
            panic!("expected primitive hysteresis stage");
        };
        assert_eq!(node.id, "stage_1_hysteresis");
        assert_eq!(
            node.payload.get("kind").and_then(|value| value.as_str()),
            Some("hysteresis")
        );
    }

    #[test]
    fn study_pipeline_accepts_change_device_primitive_stage() {
        let document: StudyPipelineDocument = serde_json::from_value(serde_json::json!({
            "version": "study_pipeline.v1",
            "nodes": [
                {
                    "id": "stage_change_device",
                    "label": "Change device",
                    "enabled": true,
                    "source": "script_imported",
                    "node_kind": "primitive",
                    "stage_kind": "change_device",
                    "payload": {
                        "kind": "change_device",
                        "entrypoint_kind": "flat_change_device",
                        "device": "cpu"
                    }
                }
            ]
        }))
        .expect("change_device primitive stage should deserialize");

        let StudyPipelineNode::Primitive(node) = &document.nodes[0] else {
            panic!("expected primitive change_device stage");
        };
        assert_eq!(node.stage_kind, StudyPrimitiveStageKind::ChangeDevice);
        assert_eq!(
            node.payload.get("device").and_then(|value| value.as_str()),
            Some("cpu")
        );
    }

    #[test]
    fn study_pipeline_accepts_add_field_drive_primitive_stage() {
        let document: StudyPipelineDocument = serde_json::from_value(serde_json::json!({
            "version": "study_pipeline.v1",
            "nodes": [
                {
                    "id": "add-k0-antenna",
                    "label": "Add antenna",
                    "enabled": true,
                    "source": "ui_authored",
                    "node_kind": "primitive",
                    "stage_kind": "add_field_drive",
                    "payload": {
                        "kind": "add_field_drive",
                        "entrypoint_kind": "flat_add_field_drive",
                        "drive": {
                            "id": "k0-sinc",
                            "name": "K0 sinc",
                            "kind": "regional",
                            "enabled": true,
                            "target": {"kind": "global"},
                            "amplitude_B_T": 0.001,
                            "direction": [0.0, 1.0, 0.0],
                            "spatial_profile": {"kind": "uniform"},
                            "waveform": {
                                "kind": "sinc_pulse",
                                "cutoff_hz": 40000000000.0,
                                "t0": 5e-11,
                                "amplitude": 1.0
                            },
                            "time_origin": "stage_local",
                            "activation": {"kind": "all_time_evolution"}
                        }
                    }
                }
            ]
        }))
        .expect("add_field_drive primitive stage should deserialize");

        let StudyPipelineNode::Primitive(node) = &document.nodes[0] else {
            panic!("expected primitive add_field_drive stage");
        };
        assert_eq!(
            node.payload
                .get("drive")
                .and_then(|value| value.get("id"))
                .and_then(|value| value.as_str()),
            Some("k0-sinc")
        );
    }

    #[test]
    fn script_imported_spin_torque_toggle_is_an_input_configuration() {
        let document: StudyPipelineDocument = serde_json::from_value(serde_json::json!({
            "version": "study_pipeline.v1",
            "nodes": [{
                "id": "pulse-on",
                "label": "Pulse on",
                "source": "script_imported",
                "node_kind": "primitive",
                "stage_kind": "set_spin_torque_enabled",
                "payload": {"module_id": "pulse-torque", "enabled": true}
            }]
        }))
        .expect("script-imported STT toggle must deserialize");

        let StudyPipelineNode::Primitive(node) = &document.nodes[0] else {
            panic!("expected primitive spin torque toggle");
        };
        assert_eq!(node.stage_kind, StudyPrimitiveStageKind::SetSpinTorqueEnabled);
        assert!(node.stage_kind.is_pipeline_input_configuration());
    }

    #[test]
    fn script_imported_transport_current_is_an_input_configuration() {
        let document: StudyPipelineDocument = serde_json::from_value(serde_json::json!({
            "version": "study_pipeline.v1",
            "nodes": [{
                "id": "electrodes",
                "label": "Set electrode current",
                "source": "script_imported",
                "node_kind": "primitive",
                "stage_kind": "set_transport_current",
                "payload": {
                    "module_id": "charge",
                    "terminal_outward_current_density_Apm2": {"w_in": -2.6e10, "w_out": 2.6e10}
                }
            }]
        }))
        .unwrap();

        let StudyPipelineNode::Primitive(node) = &document.nodes[0] else {
            panic!("expected a primitive electrode-current stage");
        };
        assert_eq!(node.stage_kind, StudyPrimitiveStageKind::SetTransportCurrent);
        assert!(node.stage_kind.is_pipeline_input_configuration());
    }

    #[test]
    fn study_pipeline_accepts_remove_field_drive_primitive_stage() {
        let document: StudyPipelineDocument = serde_json::from_value(serde_json::json!({
            "version": "study_pipeline.v1",
            "nodes": [{
                "id": "remove-k0-antenna",
                "label": "Remove antenna",
                "enabled": true,
                "source": "script_imported",
                "node_kind": "primitive",
                "stage_kind": "remove_field_drive",
                "payload": {
                    "kind": "remove_field_drive",
                    "entrypoint_kind": "flat_remove_field_drive",
                    "drive_id": "k0-sinc"
                }
            }]
        }))
        .expect("remove_field_drive primitive stage should deserialize");

        let StudyPipelineNode::Primitive(node) = &document.nodes[0] else {
            panic!("expected primitive remove_field_drive stage");
        };
        assert_eq!(node.stage_kind, StudyPrimitiveStageKind::RemoveFieldDrive);
        assert_eq!(
            node.payload
                .get("drive_id")
                .and_then(|value| value.as_str()),
            Some("k0-sinc")
        );
    }

    #[test]
    fn study_pipeline_accepts_visible_autosave_and_fft_configuration_stages() {
        let document: StudyPipelineDocument = serde_json::from_value(serde_json::json!({
            "version": "study_pipeline.v1",
            "nodes": [
                {
                    "id": "table-on",
                    "label": "Table autosave ON",
                    "enabled": true,
                    "source": "ui_authored",
                    "node_kind": "primitive",
                    "stage_kind": "table_autosave",
                    "payload": {
                        "kind": "table_autosave",
                        "enabled": true,
                        "table_autosave": {
                            "kind": "table_autosave",
                            "table_id": "default",
                            "sample_period_s": 5e-13,
                            "quantities": ["t", "mx", "my", "mz"]
                        }
                    }
                },
                {
                    "id": "autosave-m",
                    "label": "Autosave m ON",
                    "enabled": true,
                    "source": "ui_authored",
                    "node_kind": "primitive",
                    "stage_kind": "autosave",
                    "payload": {
                        "kind": "autosave",
                        "enabled": true,
                        "quantity": "m",
                        "output": {"kind": "field", "name": "m", "every_seconds": 2e-12}
                    }
                },
                {
                    "id": "fft-on",
                    "label": "FFT response ON",
                    "enabled": true,
                    "source": "ui_authored",
                    "node_kind": "primitive",
                    "stage_kind": "fft_response",
                    "payload": {
                        "kind": "fft_response",
                        "enabled": true,
                        "request": {
                            "schema_version": "spin_wave_response.request.v1",
                            "analysis": "gamma",
                            "response_component": "my"
                        }
                    }
                }
            ]
        }))
        .expect("configuration primitive stages should deserialize");

        let kinds = document
            .nodes
            .iter()
            .map(|node| match node {
                StudyPipelineNode::Primitive(node) => node.stage_kind,
                StudyPipelineNode::Macro(_)
                | StudyPipelineNode::Group(_)
                | StudyPipelineNode::Sweep(_) => {
                    panic!("expected primitive stage")
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            vec![
                StudyPrimitiveStageKind::TableAutosave,
                StudyPrimitiveStageKind::Autosave,
                StudyPrimitiveStageKind::FftResponse,
            ]
        );
    }
}

// --- ScriptBuilderMeshState defaults ---



const fn default_mesh_size_factor() -> f64 {
    1.0
}

const fn default_mesh_smoothing() -> i64 {
    1
}

const fn default_mesh_opt_iters() -> i64 {
    1
}


fn deserialize_present_mesh_value<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}
