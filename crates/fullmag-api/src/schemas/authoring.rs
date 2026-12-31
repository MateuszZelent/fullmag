use fullmag_authoring::SceneDocument;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum NullableU32PatchValue {
    Value(u32),
    Null,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum NullableF64PatchValue {
    Value(f64),
    Null,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum NullableStringPatchValue {
    Value(String),
    Null,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ParallelExecutionResource {
    pub mode: ParallelExecutionModeResource,
    pub max_cpu_percent: f64,
    pub max_memory_percent: f64,
    pub memory_reserve_bytes: u64,
    pub max_workers: Option<u32>,
    pub threads_per_worker: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NullableParallelExecutionPatchValue {
    Value(ParallelExecutionResource),
    Null,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NullableGpuSelectionPatchValue {
    Value(crate::schemas::gpu::GpuSelectionRequestSchema),
    Null,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ParallelExecutionModeResource {
    Serial,
    Adaptive,
}

impl From<&fullmag_ir::ParallelExecutionPolicyIR> for ParallelExecutionResource {
    fn from(policy: &fullmag_ir::ParallelExecutionPolicyIR) -> Self {
        Self {
            mode: match policy.mode {
                fullmag_ir::ParallelExecutionModeIR::Serial => {
                    ParallelExecutionModeResource::Serial
                }
                fullmag_ir::ParallelExecutionModeIR::Adaptive => {
                    ParallelExecutionModeResource::Adaptive
                }
            },
            max_cpu_percent: policy.max_cpu_percent,
            max_memory_percent: policy.max_memory_percent,
            memory_reserve_bytes: policy.memory_reserve_bytes,
            max_workers: policy.max_workers,
            threads_per_worker: policy.threads_per_worker,
        }
    }
}

impl TryFrom<ParallelExecutionResource> for fullmag_ir::ParallelExecutionPolicyIR {
    type Error = String;

    fn try_from(value: ParallelExecutionResource) -> Result<Self, Self::Error> {
        let mode = match value.mode {
            ParallelExecutionModeResource::Serial => {
                fullmag_ir::ParallelExecutionModeIR::Serial
            }
            ParallelExecutionModeResource::Adaptive => {
                fullmag_ir::ParallelExecutionModeIR::Adaptive
            }
        };
        let policy = Self {
            mode,
            max_cpu_percent: value.max_cpu_percent,
            max_memory_percent: value.max_memory_percent,
            memory_reserve_bytes: value.memory_reserve_bytes,
            max_workers: value.max_workers,
            threads_per_worker: value.threads_per_worker,
        };
        policy.validate()?;
        Ok(policy)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct StudyRuntimeResource {
    pub backend: Option<String>,
    pub requested_backend: String,
    pub requested_device: String,
    pub requested_precision: String,
    pub requested_mode: String,
    pub requested_cpu_threads: Option<u32>,
    pub parallel_execution: ParallelExecutionResource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_selection: Option<crate::schemas::gpu::GpuSelectionRequestSchema>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct StudyRuntimePatchRequest {
    pub requested_backend: Option<String>,
    pub requested_device: Option<String>,
    pub requested_precision: Option<String>,
    pub requested_mode: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable_u32_patch_field")]
    pub requested_cpu_threads: Option<NullableU32PatchValue>,
    #[serde(default, deserialize_with = "deserialize_nullable_parallel_execution_patch_field")]
    #[schema(value_type = Option<ParallelExecutionResource>)]
    pub parallel_execution: Option<NullableParallelExecutionPatchValue>,
    #[serde(default, deserialize_with = "deserialize_nullable_gpu_selection_patch_field")]
    #[schema(value_type = Option<crate::schemas::gpu::GpuSelectionRequestSchema>)]
    pub gpu_selection: Option<NullableGpuSelectionPatchValue>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SamplingPeriodPolicyResource {
    AutoSincCutoff { nyquist_guard_factor: f64 },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AutomaticOutputSamplingResource {
    FieldAuto {
        name: String,
        sample_period_policy: SamplingPeriodPolicyResource,
    },
    ScalarAuto {
        name: String,
        sample_period_policy: SamplingPeriodPolicyResource,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AutomaticTableAutosaveResource {
    pub table_id: String,
    pub quantities: Vec<String>,
    pub sample_period_policy: SamplingPeriodPolicyResource,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StageAutosaveLayoutResource {
    Continuous,
    Separate,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StageAutosaveFormatResource {
    Zarr,
    Hdf5,
    Txt,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StageTableAutosaveResource {
    #[serde(default = "default_table_autosave_resource_kind")]
    pub kind: String,
    #[serde(default = "default_table_autosave_resource_id")]
    pub table_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_period_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_steps: Option<u64>,
    pub quantities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FieldAutosaveResource {
    #[serde(default = "default_field_autosave_resource_kind")]
    pub kind: String,
    pub quantity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_steps: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StageAutosaveResource {
    #[serde(default = "default_stage_autosave_resource_kind")]
    pub kind: String,
    pub target: String,
    pub layout: StageAutosaveLayoutResource,
    pub format: StageAutosaveFormatResource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<StageTableAutosaveResource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldAutosaveResource>,
}

impl StageAutosaveResource {
    #[allow(dead_code)]
    pub fn validate(&self) -> Result<(), String> {
        if self.kind != "stage_autosave" {
            return Err("stage autosave kind must be 'stage_autosave'".into());
        }
        if self.target.is_empty()
            || !self
                .target
                .chars()
                .next()
                .is_some_and(|character| character.is_ascii_alphanumeric())
            || !self.target.chars().all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
            })
        {
            return Err("stage autosave target is unsafe".into());
        }
        if self.table.is_none() && self.fields.is_empty() {
            return Err("stage autosave requires a table or field policy".into());
        }
        if self.format == StageAutosaveFormatResource::Txt && !self.fields.is_empty() {
            return Err("TXT stage autosave supports scalar tables only".into());
        }
        Ok(())
    }
}

fn default_stage_autosave_resource_kind() -> String {
    "stage_autosave".into()
}

fn default_field_autosave_resource_kind() -> String {
    "field_autosave".into()
}

fn default_table_autosave_resource_kind() -> String {
    "table_autosave".into()
}

fn default_table_autosave_resource_id() -> String {
    "default".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SceneMetadataResource {
    pub id: String,
    pub name: String,
    pub source_of_truth: String,
    pub authoring_schema: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SceneObjectResource {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(additional_properties, nullable)]
    pub geometry: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(additional_properties, nullable)]
    pub transform: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetization_ref: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schema(additional_properties)]
    pub region_overrides: BTreeMap<String, BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub physics_stack: Vec<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(additional_properties, nullable)]
    pub object_mesh: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(additional_properties, nullable)]
    pub mesh_override: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<fullmag_authoring::SceneObjectRegion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allocated_region_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_parameter_fields: Vec<fullmag_authoring::SceneMaterialParameterAssignment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voronoi_fields: Vec<fullmag_authoring::SceneVoronoiParameterField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absorbing_boundary: Option<fullmag_ir::AbsorbingBoundaryIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Authored presentation metadata; it does not select physics modules.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schema(additional_properties)]
    pub visualization_hint: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SceneMaterialResource {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "MaterialClass::is_default")]
    pub material_class: MaterialClass,
    #[schema(additional_properties)]
    pub properties: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<MaterialReferenceResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<fullmag_authoring::SceneMaterialSource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AntennaPortBranchResource {
    pub id: String,
    pub inlet_terminal_ref: String,
    pub outlet_terminal_ref: String,
    pub signed_weight: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AntennaPortNormalizationResource {
    SourceCutRt0 {source_cut_ref: String, orientation: AntennaSourceCutOrientationResource},
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AntennaSourceCutOrientationResource {
    MinusOutward,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AntennaPortModeResource {
    pub schema_version: String,
    pub id: String,
    pub source_object_id: String,
    pub current_transport_id: String,
    pub branches: Vec<AntennaPortBranchResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalization: Option<AntennaPortNormalizationResource>,
    #[serde(default = "default_antenna_normalization_current_a")]
    pub normalization_current_a: f64,
}

fn default_antenna_normalization_current_a() -> f64 {
    1.0
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AntennaFieldModelResource {
    QuasistaticConductionBiotSavart3d,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AntennaOerstedRealizationResource {
    DirectTetraQuadrature,
    VectorPotentialSolver,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AntennaNamedOutputResource {
    pub id: String,
    pub quantity: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AntennaFieldSolveStageResource {
    pub id: String,
    pub source_object_id: String,
    pub current_transport_id: String,
    pub port_mode_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conservative_current_view_ref: Option<String>,
    pub model: AntennaFieldModelResource,
    pub oersted_realization: AntennaOerstedRealizationResource,
    pub conductor_mesh_policy: String,
    pub field_sampling_domain: FieldTargetResource,
    pub target_refs: Vec<FieldTargetResource>,
    pub solver_policy: String,
    pub outputs: Vec<AntennaNamedOutputResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AntennaFieldSolutionRefResource {
    pub stage_id: String,
    pub output_id: String,
    pub asset_id: String,
    pub content_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum AntennaStageOutputRefResource {
    StageOutput { stage_id: String, output_id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AntennaResolvedAssetKindResource {
    ResolvedAsset,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AntennaResolvedAssetRefResource {
    pub kind: AntennaResolvedAssetKindResource,
    pub stage_id: String,
    pub output_id: String,
    pub asset_id: String,
    pub content_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum AntennaSolutionRefResource {
    StageOutput(AntennaStageOutputRefResource),
    ResolvedAsset(AntennaResolvedAssetRefResource),
    Published(AntennaFieldSolutionRefResource),
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AntennaTargetProjectionResource {
    pub id: String,
    pub solution: AntennaSolutionRefResource,
    pub target: FieldTargetResource,
    pub output_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AntennaWaveformBandwidthDeclarationResource {
    /// Authored physical upper band for pulse or piecewise-linear waveforms.
    /// It is not inferred from pulse duration, spacing, or Nyquist frequency.
    pub f_max_hz: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SolvedAntennaDriveResource {
    pub id: String,
    pub name: String,
    pub projection_ref: String,
    pub port_mode_id: String,
    pub peak_current_a: f64,
    pub waveform: TimeDependenceResource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bandwidth_declaration: Option<AntennaWaveformBandwidthDeclarationResource>,
    pub time_origin: FieldTimeOriginResource,
    pub activation: DriveActivationResource,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AntennaSpectrumTransformResource {
    SpatialFft,
    NonuniformSpatialFft,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AntennaSpectrumWindowResource {
    Rectangular,
    Hann,
    Hamming,
    Blackman,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AntennaSpectrumNormalizationResource {
    IntegralSi,
    UnitaryDiscrete,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AntennaSpectrumOutsidePolicyResource {
    Error,
    Zero,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AntennaSpectrumSamplingPlaneResource {
    pub origin_m: [f64; 3],
    pub axis_u: [f64; 3],
    pub axis_v: [f64; 3],
    pub extent_u_m: f64,
    pub extent_v_m: f64,
    pub sample_count_u: u32,
    pub sample_count_v: u32,
    pub interpolation: String,
    pub outside_policy: AntennaSpectrumOutsidePolicyResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AntennaSpectrumKGridResource {
    pub k_u_rad_per_m: Vec<f64>,
    pub k_v_rad_per_m: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EquilibriumReferenceResource {
    StageOutput { stage_id: String, output_id: String },
    Artifact { asset_id: String, equilibrium_id: String, content_digest: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum EquilibriumRefResource {
    Reference(EquilibriumReferenceResource),
    LegacyId(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AntennaSpectrumRequestResource {
    pub id: String,
    pub solution_ref: AntennaSolutionRefResource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_mode_id: Option<String>,
    pub target: FieldTargetResource,
    pub transform: AntennaSpectrumTransformResource,
    pub sampling_plane: AntennaSpectrumSamplingPlaneResource,
    pub window: AntennaSpectrumWindowResource,
    pub normalization: AntennaSpectrumNormalizationResource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonuniform_k_grid: Option<AntennaSpectrumKGridResource>,
    pub component: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equilibrium_ref: Option<EquilibriumRefResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_basis_ref: Option<String>,
    pub output_id: String,
}

/// Existing Brown-noise intent; seed is a lossless decimal u64 string on JSON transport.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ThermalNoiseResource {
    /// Positive finite temperature in kelvin.
    pub temperature: f64,
    /// Positive u64 decimal without signs, whitespace or leading zeroes; absent uses entropy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
}

/// Dynamics equation family (`llg` or `llb`) authored on `scene.study.dynamics`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum StudyDynamicsResource {
    Llg {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gyromagnetic_ratio: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        integrator: Option<String>,
    },
    Llb {
        /// Bath temperature T in kelvin (> 0).
        temperature_k: f64,
        /// Effective atomic spin quantum number S (> 0, e.g. 1.5 for CGT Cr3+).
        #[serde(default)]
        spin_s: f64,
        /// Microscopic bath coupling lambda (> 0).
        #[serde(default)]
        lambda_damp: f64,
        /// Optional explicit atomic magnetic moment mu_at in A*m^2 (> 0).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mu_at: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gyromagnetic_ratio: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        integrator: Option<String>,
        #[serde(default)]
        stochastic: bool,
        /// Lossless u64 decimal string when stochastic LLB noise is seeded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thermal_seed: Option<String>,
        /// Transverse regularization floor m_reg (> 0).
        #[serde(default)]
        m_reg: f64,
    },
}

/// Strain-dependent Kuz'min/power-law thermodynamic scaling parameters (`StrainThermodynamicLaw`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StrainThermodynamicLawResource {
    /// Unstrained reference Curie temperature Tc0 in kelvin (> 0).
    pub tc0_k: f64,
    /// Exchange scaling exponent nu_A (> 0).
    pub nu_a: f64,
    /// Anisotropy scaling exponent nu_K (> 0).
    pub nu_k: f64,
    /// DMI scaling exponent nu_D (> 0).
    pub nu_d: f64,
    /// Kuz'min shape parameter s (> 0).
    pub kuzmin_s: f64,
    /// Critical exponent beta in (0, 1).
    pub kuzmin_beta: f64,
    /// Operating temperature T in kelvin (> 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature_k: Option<f64>,
    /// Permit Ms(r, T) = 0 in paramagnetic subdomains where T >= Tc(r).
    pub allow_zero_ms: bool,
    /// Optional paramagnetic Curie constant C_pm in K (>= 0).
    pub chi_pm_curie_constant_k: f64,
}

/// Study-level thermodynamic scaling configuration authored on `scene.study.thermodynamics`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StudyThermodynamicsResource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scaling: Option<StrainThermodynamicLawResource>,
    #[serde(default)]
    pub allow_zero_ms: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SceneResource {
    /// Results definitions are part of the authored scene and must survive
    /// scene projection into project saves and authoring history.
    #[serde(default)]
    #[schema(value_type = BTreeMap<String, Value>)]
    pub analysis: fullmag_authoring::SceneAnalysisState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<SceneMetadataResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(additional_properties, nullable)]
    pub universe: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<SceneObjectResource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<SceneMaterialResource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub magnetization_assets: Vec<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<crate::schemas::frozen_spins::SelectionDefinitionSchema>)]
    pub selections: Vec<fullmag_ir::SelectionDefinitionIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<crate::schemas::frozen_spins::MagnetizationConstraintSchema>)]
    pub magnetization_constraints: Vec<fullmag_ir::MagnetizationConstraintIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub couplings: Vec<fullmag_authoring::SceneCoupling>,
    #[serde(default)]
    pub field_drives: FieldDriveListStateResource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(additional_properties, nullable)]
    pub monitors: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(additional_properties, nullable)]
    pub current_modules: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<AntennaPortModeResource>)]
    pub antenna_port_modes: Vec<fullmag_ir::AntennaPortModeIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<AntennaFieldSolveStageResource>)]
    pub antenna_field_solve_stages: Vec<fullmag_ir::AntennaFieldSolveStageIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<AntennaTargetProjectionResource>)]
    pub antenna_target_projections: Vec<fullmag_ir::AntennaTargetProjectionRefIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<SolvedAntennaDriveResource>)]
    pub solved_antenna_drives: Vec<fullmag_ir::SolvedAntennaDriveIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<AntennaSpectrumRequestResource>)]
    pub antenna_spectrum_requests: Vec<fullmag_ir::AntennaSpectrumRequestIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub current_transports: Vec<fullmag_authoring::SceneCurrentTransport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spin_transports: Vec<fullmag_authoring::SceneSpinTransport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spin_torques: Vec<fullmag_authoring::SceneSpinTorque>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub oersted_fields: Vec<fullmag_authoring::SceneOerstedField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<BTreeMap<String, Value>>)]
    pub elasticity_modules: Vec<fullmag_ir::ObjectElasticityModuleIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<BTreeMap<String, Value>>)]
    pub magnetoelastic_modules: Vec<fullmag_ir::ObjectMagnetoelasticModuleIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<BTreeMap<String, Value>>)]
    pub piezoelectric_modules: Vec<fullmag_ir::ObjectPiezoelectricModuleIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<BTreeMap<String, Value>>)]
    pub electric_bcs: Vec<fullmag_ir::ElectricBoundaryConditionIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<BTreeMap<String, Value>>)]
    pub acoustic_drives: Vec<fullmag_ir::AcousticDriveIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<BTreeMap<String, Value>>)]
    pub mechanical_bcs: Vec<fullmag_ir::MechanicalBoundaryConditionIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<BTreeMap<String, Value>>)]
    pub mechanical_interfaces: Vec<fullmag_ir::MechanicalInterfaceIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<BTreeMap<String, Value>>)]
    pub mechanical_loads: Vec<fullmag_ir::MechanicalLoadIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tunnel_barriers: Vec<fullmag_authoring::SceneTunnelBarrier>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exchange_bias_interfaces: Vec<fullmag_authoring::SceneExchangeBiasInterface>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interfacial_anisotropies: Vec<fullmag_authoring::SceneInterfacialAnisotropy>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_circuits: Vec<fullmag_authoring::SceneExternalCircuit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(additional_properties, nullable)]
    pub study: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(additional_properties, nullable)]
    pub outputs: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(additional_properties, nullable)]
    pub editor: Option<BTreeMap<String, Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct FieldDriveListStateResource {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drives: Vec<RegionalFieldDriveResource>,
    /// Hand-written mask antennas (`mask_field_drive.v1`, ADR 0081).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mask_drives: Vec<MaskFieldDriveResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldDriveKindResource {
    Regional,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FieldTargetResource {
    Global {},
    Object {
        object_id: String,
    },
    Region {
        object_id: String,
        region_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FieldEnvelopeResource {
    Uniform {},
    Sinc {
        axis: [f64; 3],
        period_m: f64,
        #[serde(default)]
        center_m: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width_m: Option<f64>,
        #[serde(default = "default_field_window_none")]
        window: String,
    },
}

fn default_field_window_none() -> String {
    "none".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FieldSpatialProfileResource {
    Uniform {},
    Sinc {
        axis: [f64; 3],
        period_m: f64,
        #[serde(default)]
        center_m: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width_m: Option<f64>,
        #[serde(default = "default_field_window_none")]
        window: String,
    },
    GeometryMask {
        object_id: String,
        envelope: FieldEnvelopeResource,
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

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TimeDependenceResource {
    Constant,
    Sinusoidal {
        frequency_hz: f64,
        #[serde(default)]
        phase_rad: f64,
        #[serde(default)]
        offset: f64,
    },
    Pulse {
        t_on: f64,
        t_off: f64,
    },
    PiecewiseLinear {
        points: Vec<[f64; 2]>,
    },
    SincPulse {
        cutoff_hz: f64,
        #[serde(default)]
        t0: f64,
        #[serde(default = "default_unit_amplitude")]
        amplitude: f64,
    },
}

fn default_unit_amplitude() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldTimeOriginResource {
    StageLocal,
    Absolute,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DriveActivationResource {
    AllTimeEvolution {},
    StageIds { stage_ids: Vec<String> },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldDriveMigrationResource {
    pub migrated_from: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegionalFieldDriveResource {
    pub id: String,
    pub name: String,
    pub kind: FieldDriveKindResource,
    #[serde(default = "default_field_drive_enabled")]
    pub enabled: bool,
    pub target: FieldTargetResource,
    #[serde(rename = "amplitude_B_T")]
    pub amplitude_b_t: f64,
    pub direction: [f64; 3],
    pub spatial_profile: FieldSpatialProfileResource,
    pub waveform: TimeDependenceResource,
    pub time_origin: FieldTimeOriginResource,
    pub activation: DriveActivationResource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migration: Option<FieldDriveMigrationResource>,
}

fn default_field_drive_enabled() -> bool {
    true
}

impl RegionalFieldDriveResource {
    pub fn into_ir(self) -> Result<fullmag_ir::RegionalFieldDriveIR, serde_json::Error> {
        serde_json::from_value(serde_json::to_value(self)?)
    }

    pub fn from_ir(value: fullmag_ir::RegionalFieldDriveIR) -> Result<Self, serde_json::Error> {
        serde_json::from_value(serde_json::to_value(value)?)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FieldDriveListResource {
    pub scene_revision: u64,
    pub drives: Vec<RegionalFieldDriveResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FieldDriveCreateRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    pub drive: RegionalFieldDriveResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FieldDriveReplaceRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    pub drive: RegionalFieldDriveResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FieldDriveDeleteRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
}

/// Frame of a mask antenna's position and of its mask coordinates.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MaskFrameResource {
    World,
    Local,
}

/// Support shape of a mask antenna (`mask_field_drive.v1` has no CSG shapes).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MaskShapeResource {
    Box {
        size: [f64; 3],
        center: [f64; 3],
    },
    Cylinder {
        radius: f64,
        height: f64,
        center: [f64; 3],
        axis: [f64; 3],
    },
    Sphere {
        radius: f64,
        center: [f64; 3],
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MaskFunctionParameterResource {
    pub name: String,
    pub value: f64,
    /// Authored text of the value, for display only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MaskFunctionLocalResource {
    pub name: String,
    /// `field_expr.v1` text.
    pub expression: String,
}

/// A mask function of `x, y, z` (three outputs, tesla) or a time function of
/// `t` (one output), as `field_expr.v1` equations.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MaskFunctionResource {
    pub expression_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<MaskFunctionParameterResource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locals: Vec<MaskFunctionLocalResource>,
    pub outputs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MaskSourceResource {
    Function {
        function: MaskFunctionResource,
    },
    /// An array mask written by a loop: float32 3-vectors in tesla.
    Sampled {
        encoding: String,
        data: String,
        sha256: String,
        size: [u32; 3],
        cell_m: [f64; 3],
        origin_m: [f64; 3],
    },
}

/// The ready-antenna call (`fullmag.antennas`) that produced a term.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MaskLibraryCallResource {
    pub function: String,
    pub arguments: BTreeMap<String, f64>,
    pub call_index: u32,
    pub output_index: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MaskTermResource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub mask: MaskSourceResource,
    /// Absent: a static term.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<MaskFunctionResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<MaskLibraryCallResource>,
}

/// A hand-written mask antenna (`mask_field_drive.v1`, ADR 0081).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MaskFieldDriveResource {
    pub schema_version: String,
    pub id: String,
    pub name: String,
    #[serde(default = "default_field_drive_enabled")]
    pub enabled: bool,
    pub target: FieldTargetResource,
    pub shape: MaskShapeResource,
    pub position_m: [f64; 3],
    pub frame: MaskFrameResource,
    pub terms: Vec<MaskTermResource>,
    pub time_origin: FieldTimeOriginResource,
    pub activation: DriveActivationResource,
}

impl MaskFieldDriveResource {
    pub fn into_ir(self) -> Result<fullmag_ir::MaskFieldDriveIR, serde_json::Error> {
        serde_json::from_value(serde_json::to_value(self)?)
    }

    pub fn from_ir(value: fullmag_ir::MaskFieldDriveIR) -> Result<Self, serde_json::Error> {
        serde_json::from_value(serde_json::to_value(value)?)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaskFieldDriveListResource {
    pub scene_revision: u64,
    pub drives: Vec<MaskFieldDriveResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaskFieldDriveCreateRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    pub drive: MaskFieldDriveResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaskFieldDriveReplaceRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    pub drive: MaskFieldDriveResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadyAntennaArgumentResource {
    pub name: String,
    /// SI unit of the value.
    pub unit: String,
    pub doc: String,
    /// Absent: the argument is required, or its default follows another argument.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<f64>,
}

/// A ready antenna of `fullmag.antennas`: a function that returns mask terms.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadyAntennaResource {
    /// Qualified name, the `function` of a term's origin.
    pub function: String,
    pub summary: String,
    pub arguments: Vec<ReadyAntennaArgumentResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadyAntennaListResource {
    pub antennas: Vec<ReadyAntennaResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadyAntennaTermsRequest {
    pub function: String,
    pub arguments: BTreeMap<String, f64>,
}

/// The terms one ready-antenna call returns, each with its origin.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReadyAntennaTermsResource {
    pub terms: Vec<MaskTermResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CurrentTransportListResource {
    pub scene_revision: u64,
    pub items: Vec<fullmag_authoring::SceneCurrentTransport>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SpinTransportListResource {
    pub scene_revision: u64,
    pub items: Vec<fullmag_authoring::SceneSpinTransport>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SpinInterfaceProjectionItem {
    pub owner_spin_transport_id: String,
    pub interface_id: Option<String>,
    pub known: bool,
    pub interface: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SpinInterfaceListResource {
    pub scene_revision: u64,
    pub items: Vec<SpinInterfaceProjectionItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SpinTorqueListResource {
    pub scene_revision: u64,
    pub items: Vec<fullmag_authoring::SceneSpinTorque>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct OerstedFieldListResource {
    pub scene_revision: u64,
    pub items: Vec<fullmag_authoring::SceneOerstedField>,
}

/// Stable scope reference used by the graph-driven model tree.
///
/// The graph endpoint intentionally exposes scope and dependency metadata,
/// while constitutive family payloads remain on the family resources.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PhysicsGraphScopeResource {
    Global,
    Object {
        object_id: String,
    },
    Region {
        object_id: String,
        region_id: String,
    },
    Interface {
        side_a: fullmag_authoring::SceneRegionRef,
        side_b: fullmag_authoring::SceneRegionRef,
    },
    CrossObject {
        object_ids: Vec<String>,
    },
    Unresolved {
        reason: String,
        source_path: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhysicsGraphActivationResource {
    Configured,
    Active,
    Inactive,
    Blocked,
    Unsupported,
    Unresolved,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PhysicsGraphPresentationResource {
    pub family: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PhysicsGraphModuleResource {
    pub id: String,
    pub kind: String,
    pub applies_to: Vec<PhysicsGraphScopeResource>,
    pub solve_domain: Vec<fullmag_authoring::SceneRegionRef>,
    pub depends_on: Vec<String>,
    pub activation: PhysicsGraphActivationResource,
    pub authored_state: String,
    pub capability: String,
    pub source_path: String,
    pub presentation: PhysicsGraphPresentationResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PhysicsGraphEdgeResource {
    pub kind: String,
    pub source_id: String,
    pub target_id: String,
    pub status: PhysicsGraphActivationResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PhysicsGraphProvenanceResource {
    pub normalizer: String,
}

/// OpenAPI projection only; serialized ownership uses the canonical IR type.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PhysicsGraphObjectResource {
    pub schema_version: String,
    pub object_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(rename = "type")]
    pub object_type: PhysicsGraphObjectTypeResource,
    pub geometry_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_assignment_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhysicsGraphObjectTypeResource {
    Geometry,
    Ferromagnet,
    Conductor,
    Electrode,
    Antenna,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PhysicsGraphResource {
    pub scene_revision: u64,
    pub schema_version: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<PhysicsGraphObjectResource>)]
    pub objects: Vec<fullmag_ir::PhysicsObjectIR>,
    pub modules: Vec<PhysicsGraphModuleResource>,
    pub edges: Vec<PhysicsGraphEdgeResource>,
    pub provenance: PhysicsGraphProvenanceResource,
}

impl PhysicsGraphResource {
    pub fn from_graph(graph: fullmag_authoring::PhysicsGraphIR) -> Self {
        Self {
            scene_revision: graph.scene_revision,
            schema_version: graph.schema_version,
            objects: graph.objects,
            modules: graph
                .modules
                .into_iter()
                .map(PhysicsGraphModuleResource::from)
                .collect(),
            edges: graph
                .edges
                .into_iter()
                .map(PhysicsGraphEdgeResource::from)
                .collect(),
            provenance: PhysicsGraphProvenanceResource {
                normalizer: "physics_graph.v1".to_string(),
            },
        }
    }
}

impl From<fullmag_authoring::PhysicsModuleIR> for PhysicsGraphModuleResource {
    fn from(module: fullmag_authoring::PhysicsModuleIR) -> Self {
        Self {
            id: module.id,
            kind: module.kind,
            applies_to: module
                .applies_to
                .into_iter()
                .map(PhysicsGraphScopeResource::from)
                .collect(),
            solve_domain: module.solve_domain,
            depends_on: module.depends_on,
            activation: module.activation.into(),
            authored_state: module.authored_state,
            capability: module.capability,
            source_path: module.source_path,
            presentation: PhysicsGraphPresentationResource {
                family: module.presentation.family,
                label: module.presentation.label,
            },
        }
    }
}

impl From<fullmag_authoring::PhysicsEdgeIR> for PhysicsGraphEdgeResource {
    fn from(edge: fullmag_authoring::PhysicsEdgeIR) -> Self {
        Self {
            kind: edge.kind,
            source_id: edge.source_id,
            target_id: edge.target_id,
            status: edge.status.into(),
        }
    }
}

impl From<fullmag_authoring::PhysicsScopeRef> for PhysicsGraphScopeResource {
    fn from(scope: fullmag_authoring::PhysicsScopeRef) -> Self {
        match scope {
            fullmag_authoring::PhysicsScopeRef::Global => Self::Global,
            fullmag_authoring::PhysicsScopeRef::Object { object_id } => Self::Object { object_id },
            fullmag_authoring::PhysicsScopeRef::Region {
                object_id,
                region_id,
            } => Self::Region {
                object_id,
                region_id,
            },
            fullmag_authoring::PhysicsScopeRef::Interface { side_a, side_b } => {
                Self::Interface { side_a, side_b }
            }
            fullmag_authoring::PhysicsScopeRef::CrossObject { object_ids } => {
                Self::CrossObject { object_ids }
            }
            fullmag_authoring::PhysicsScopeRef::Unresolved {
                reason,
                source_path,
            } => Self::Unresolved {
                reason,
                source_path,
            },
        }
    }
}

impl From<fullmag_authoring::PhysicsActivation> for PhysicsGraphActivationResource {
    fn from(activation: fullmag_authoring::PhysicsActivation) -> Self {
        match activation {
            fullmag_authoring::PhysicsActivation::Configured => Self::Configured,
            fullmag_authoring::PhysicsActivation::Active => Self::Active,
            fullmag_authoring::PhysicsActivation::Inactive => Self::Inactive,
            fullmag_authoring::PhysicsActivation::Blocked => Self::Blocked,
            fullmag_authoring::PhysicsActivation::Unsupported => Self::Unsupported,
            fullmag_authoring::PhysicsActivation::Unresolved => Self::Unresolved,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CurrentTransportMutationRequest {
    pub base_revision: u64,
    pub resource: fullmag_authoring::SceneCurrentTransport,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SpinTransportMutationRequest {
    pub base_revision: u64,
    pub resource: fullmag_authoring::SceneSpinTransport,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SpinTorqueMutationRequest {
    pub base_revision: u64,
    pub resource: fullmag_authoring::SceneSpinTorque,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct OerstedFieldMutationRequest {
    pub base_revision: u64,
    pub resource: fullmag_authoring::SceneOerstedField,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SpinAuthoringDeleteRequest {
    pub base_revision: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TransportAuthoringOperation {
    Create,
    Replace,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TransportValidationCandidate {
    CurrentTransport {
        operation: TransportAuthoringOperation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path_id: Option<String>,
        resource: fullmag_authoring::SceneCurrentTransport,
    },
    SpinTransport {
        operation: TransportAuthoringOperation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path_id: Option<String>,
        resource: fullmag_authoring::SceneSpinTransport,
    },
    SpinInterface {
        operation: TransportAuthoringOperation,
        owner_spin_transport_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interface_id: Option<String>,
        resource: Value,
    },
    SpinTorque {
        operation: TransportAuthoringOperation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path_id: Option<String>,
        resource: fullmag_authoring::SceneSpinTorque,
    },
    OerstedField {
        operation: TransportAuthoringOperation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path_id: Option<String>,
        resource: fullmag_authoring::SceneOerstedField,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TransportValidationRequest {
    pub validation_version: String,
    pub base_revision: u64,
    pub candidate: TransportValidationCandidate,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TransportValidationIssue {
    pub code: String,
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TransportSemanticValidation {
    pub valid: bool,
    pub issues: Vec<TransportValidationIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TransportExecutionLane {
    pub discretization: String,
    pub device: String,
    pub precision: String,
    pub execution_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TransportExecutionCapability {
    pub status: String,
    pub qualification: String,
    pub authoring_allowed: bool,
    pub reason: Option<String>,
    pub requested_lane: Option<TransportExecutionLane>,
    pub resolved_lane: Option<TransportExecutionLane>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TransportValidationResponse {
    pub validation_version: String,
    pub scene_revision: u64,
    pub semantic: TransportSemanticValidation,
    pub execution: TransportExecutionCapability,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CurrentTransportCommitResource {
    pub scene_revision: u64,
    pub resource: fullmag_authoring::SceneCurrentTransport,
    pub committed_scene: SceneResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SpinTransportCommitResource {
    pub scene_revision: u64,
    pub resource: fullmag_authoring::SceneSpinTransport,
    pub committed_scene: SceneResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SpinTorqueCommitResource {
    pub scene_revision: u64,
    pub resource: fullmag_authoring::SceneSpinTorque,
    pub committed_scene: SceneResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct OerstedFieldCommitResource {
    pub scene_revision: u64,
    pub resource: fullmag_authoring::SceneOerstedField,
    pub committed_scene: SceneResource,
}

impl SceneResource {
    pub fn from_scene_document(scene: SceneDocument) -> Result<Self, serde_json::Error> {
        serde_json::from_value(serde_json::to_value(scene)?)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ObjectRegionCreateRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    pub region: fullmag_authoring::SceneObjectRegion,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SceneObjectRegionPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<fullmag_authoring::SceneRegionShape>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<fullmag_authoring::SceneRegionFrame>,
    #[serde(
        default,
        deserialize_with = "super::common::deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub mesh_policy: Option<Option<fullmag_authoring::SceneRegionMeshPolicy>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_overrides: Option<Vec<fullmag_authoring::SceneRegionMaterialOverride>>,
    #[serde(
        default,
        deserialize_with = "super::common::deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub texture_override: Option<Option<fullmag_authoring::SceneTextureOverride>>,
    #[serde(
        default,
        deserialize_with = "super::common::deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub material_transition: Option<Option<fullmag_authoring::SceneMaterialTransition>>,
    #[serde(
        default,
        deserialize_with = "super::common::deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub realization_policy: Option<Option<fullmag_authoring::SceneRegionRealizationPolicy>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_id: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_object: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ObjectRegionPatchRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    pub patch: SceneObjectRegionPatch,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SceneCouplingPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<fullmag_authoring::SceneCouplingKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<fullmag_authoring::SceneCouplingEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<fullmag_authoring::SceneCouplingEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<fullmag_authoring::SceneCouplingParameters>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_policy: Option<fullmag_authoring::SceneCouplingCapabilityPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(ignore)]
    pub coupling_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CouplingCreateRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    pub coupling: fullmag_authoring::SceneCoupling,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CouplingPatchRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    pub patch: SceneCouplingPatch,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CouplingDeleteRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ObjectRegionDuplicateRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ObjectRegionReorderRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    pub region_ids: Vec<String>,
}

pub use fullmag_workspace::material_catalog::{
    MaterialAnisotropyReference, MaterialClass, MaterialElasticSymmetry,
    MaterialMagnetoelasticKind, MaterialMechanicalDamping, MaterialPropertiesResource,
    MaterialReferenceResource,
};

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaterialResource {
    pub scene_revision: u64,
    pub region_coefficients_revision: Option<u64>,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "MaterialClass::is_default")]
    pub material_class: MaterialClass,
    pub properties: MaterialPropertiesResource,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<MaterialReferenceResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<fullmag_authoring::SceneMaterialSource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MagnetizationAssetResource {
    pub scene_revision: u64,
    pub region_initial_state_revision: Option<u64>,
    #[schema(additional_properties)]
    pub asset: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MagnetizationAssetPatchRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    #[schema(additional_properties)]
    pub asset: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct MaterialPropertiesPatchRequest {
    #[serde(rename = "Ms")]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub ms: Option<NullableF64PatchValue>,
    #[serde(rename = "Aex")]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub aex: Option<NullableF64PatchValue>,
    #[serde(rename = "A_perp", alias = "exchange_stiffness_perp", alias = "aex_perp")]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub a_perp: Option<NullableF64PatchValue>,
    #[serde(rename = "Tc", alias = "curie_temperature", alias = "tc")]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub tc: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub alpha: Option<NullableF64PatchValue>,
    #[serde(rename = "Dind")]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub dind: Option<NullableF64PatchValue>,
    #[serde(rename = "Dbulk")]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub dbulk: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub density_kg_m3: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_option_patch_field"
    )]
    pub elastic_symmetry: Option<Option<MaterialElasticSymmetry>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub youngs_modulus_pa: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub poissons_ratio: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub c11_pa: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub c12_pa: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub c44_pa: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub c13_pa: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub c33_pa: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub c14_pa: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub c22_pa: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub c23_pa: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub c55_pa: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub c66_pa: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_option_patch_field"
    )]
    pub voigt_21_pa: Option<Option<[f64; 21]>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_option_patch_field"
    )]
    pub crystal_rotation_so3: Option<Option<[[f64; 3]; 3]>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub mechanical_damping_eta_m_per_s: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_option_patch_field"
    )]
    pub mechanical_damping: Option<Option<MaterialMechanicalDamping>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_option_patch_field"
    )]
    pub magnetoelastic_kind: Option<Option<MaterialMagnetoelasticKind>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub b1_j_m3: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub b2_j_m3: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub b3_j_m3: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub b4_j_m3: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub lambda_s: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub lambda_100: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_f64_patch_field"
    )]
    pub lambda_111: Option<NullableF64PatchValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_option_patch_field"
    )]
    pub anisotropy_reference: Option<Option<MaterialAnisotropyReference>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_option_patch_field"
    )]
    pub include_lattice_rotation: Option<Option<bool>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaterialPatchRequest {
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_class: Option<MaterialClass>,
    pub properties: Option<MaterialPropertiesPatchRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub references: Option<Vec<MaterialReferenceResource>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ObjectInteractionResource {
    pub scene_revision: u64,
    pub object_id: String,
    pub interaction_kind: String,
    pub present: bool,
    pub enabled: bool,
    #[schema(value_type = Object)]
    pub params: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ObjectInteractionPatchRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    pub present: Option<bool>,
    pub enabled: Option<bool>,
    #[schema(value_type = Object)]
    pub params: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ObjectGeometryPatchRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    #[schema(value_type = Object)]
    pub geometry: Value,
    #[schema(value_type = Object, nullable)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ObjectCreateRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    pub object_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[schema(value_type = Object)]
    pub geometry: Value,
    #[schema(value_type = Object, nullable)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetization_ref: Option<String>,
    #[schema(value_type = Object, nullable)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_asset: Option<Value>,
    #[schema(value_type = Object, nullable)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetization_asset: Option<Value>,
    #[schema(value_type = Object, nullable)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub universe: Option<Value>,
    #[schema(value_type = Object, nullable)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub study_universe_mesh: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ObjectPatchRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetization_ref: Option<String>,
    #[schema(value_type = Object, nullable)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<Value>,
    #[schema(value_type = Object, nullable)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<Value>,
    #[serde(
        default,
        deserialize_with = "super::common::deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(value_type = Option<fullmag_ir::AbsorbingBoundaryIR>, nullable)]
    pub absorbing_boundary: Option<Option<Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UniverseResource {
    pub scene_revision: u64,
    #[schema(value_type = Object, nullable)]
    pub universe: Option<Value>,
    #[schema(value_type = Object, nullable)]
    pub study_universe_mesh: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_bounds_min: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_bounds_max: Option<[f64; 3]>,
    pub mesh_dirty: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UniversePatchRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    #[schema(value_type = Object)]
    pub universe: Value,
    #[serde(default = "default_true")]
    pub sync_study_universe_mesh: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UniverseFitRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_size: Option<[f64; 3]>,
    #[serde(default = "default_true")]
    pub sync_study_universe_mesh: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GeometryRealizationRequest {
    #[serde(default)]
    pub backend_target: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegionResource {
    pub region_id: String,
    pub name: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_object_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_path: Option<String>,
    pub source_object_ids: Vec<String>,
    pub source_body_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<fullmag_authoring::SceneRegionShape>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_policy: Option<fullmag_authoring::SceneRegionMeshPolicy>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_overrides: Vec<fullmag_authoring::SceneRegionMaterialOverride>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_parameter_fields: Vec<fullmag_authoring::SceneMaterialParameterAssignment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture_override: Option<fullmag_authoring::SceneTextureOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realization_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realization_status: Option<String>,
    pub material_ref: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetization_ref: Option<String>,
    pub interaction_refs: Vec<String>,
    pub mesh_part_ids: Vec<String>,
    pub enabled: bool,
    pub bounds_min: [f64; 3],
    pub bounds_max: [f64; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegionListResource {
    pub scene_revision: u64,
    pub geometry_realization_revision: u64,
    pub region_topology_revision: Option<u64>,
    pub region_membership_revision: Option<u64>,
    pub region_coefficients_revision: Option<u64>,
    pub region_initial_state_revision: Option<u64>,
    pub regions: Vec<RegionResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegionDiagnosticResource {
    pub diagnostic_id: String,
    pub severity: String,
    pub code: String,
    pub message: String,
    pub region_id: String,
    pub owner_object_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realization_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_gate: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegionDiagnosticsResource {
    pub scene_revision: u64,
    pub region_topology_revision: Option<u64>,
    pub region_membership_revision: Option<u64>,
    pub region_coefficients_revision: Option<u64>,
    pub region_initial_state_revision: Option<u64>,
    pub diagnostics: Vec<RegionDiagnosticResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaterialParameterFieldResource {
    pub assignment_id: String,
    pub owner_object_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_path: Option<String>,
    pub parameter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_region_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    pub field: fullmag_authoring::SceneMaterialParameterField,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realization_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mean: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warnings: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaterialParameterFieldListResource {
    pub scene_revision: u64,
    pub region_coefficients_revision: Option<u64>,
    pub fields: Vec<MaterialParameterFieldResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaterialParameterFieldDataSummaryResource {
    pub field_id: String,
    pub assignment_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
    pub owner_object_id: String,
    pub parameter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_region_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub realization_status: String,
    pub sample_count: u64,
    pub href: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaterialParameterFieldDataListResource {
    pub scene_revision: u64,
    pub region_coefficients_revision: Option<u64>,
    pub fields: Vec<MaterialParameterFieldDataSummaryResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaterialParameterFieldDataResource {
    pub field_id: String,
    pub assignment_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_path: Option<String>,
    pub scene_revision: u64,
    pub region_coefficients_revision: Option<u64>,
    pub owner_object_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_path: Option<String>,
    pub parameter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_region_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_generation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algorithm: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing_ms: Option<f64>,
    pub realization_status: String,
    pub sample_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mean: Option<f64>,
    pub values: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CouplingEndpointResolutionResource {
    pub status: String,
    pub object_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_face_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_face_indices: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_marker_ids: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CouplingResource {
    pub coupling_id: String,
    pub coupling_kind: String,
    pub enabled: bool,
    pub source: fullmag_authoring::SceneCouplingEndpoint,
    pub target: fullmag_authoring::SceneCouplingEndpoint,
    pub source_resolution: CouplingEndpointResolutionResource,
    pub target_resolution: CouplingEndpointResolutionResource,
    pub params: fullmag_authoring::SceneCouplingParameters,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realization_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CouplingListResource {
    pub scene_revision: u64,
    pub couplings: Vec<CouplingResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegionPatchRequest {
    #[serde(default)]
    pub base_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_nullable_string_patch_field")]
    pub magnetization_ref: Option<NullableStringPatchValue>,
}

fn deserialize_nullable_parallel_execution_patch_field<'de, D>(
    deserializer: D,
) -> Result<Option<NullableParallelExecutionPatchValue>, D::Error>
where
    D: Deserializer<'de>,
{
    NullableParallelExecutionPatchValue::deserialize(deserializer).map(Some)
}

fn deserialize_nullable_gpu_selection_patch_field<'de, D>(
    deserializer: D,
) -> Result<Option<NullableGpuSelectionPatchValue>, D::Error>
where
    D: Deserializer<'de>,
{
    NullableGpuSelectionPatchValue::deserialize(deserializer).map(Some)
}

fn deserialize_nullable_u32_patch_field<'de, D>(
    deserializer: D,
) -> Result<Option<NullableU32PatchValue>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Null => Ok(Some(NullableU32PatchValue::Null)),
        Value::Number(number) => number
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .map(NullableU32PatchValue::Value)
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom("expected nullable u32 patch field")),
        _ => Err(serde::de::Error::custom(
            "expected nullable u32 patch field",
        )),
    }
}

fn deserialize_nullable_f64_patch_field<'de, D>(
    deserializer: D,
) -> Result<Option<NullableF64PatchValue>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Null => Ok(Some(NullableF64PatchValue::Null)),
        Value::Number(number) => number
            .as_f64()
            .map(NullableF64PatchValue::Value)
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom("expected nullable f64 patch field")),
        _ => Err(serde::de::Error::custom(
            "expected nullable f64 patch field",
        )),
    }
}

fn deserialize_nullable_option_patch_field<'de, T, D>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

fn deserialize_nullable_string_patch_field<'de, D>(
    deserializer: D,
) -> Result<Option<NullableStringPatchValue>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Null => Ok(Some(NullableStringPatchValue::Null)),
        Value::String(value) => Ok(Some(NullableStringPatchValue::Value(value))),
        _ => Err(serde::de::Error::custom(
            "expected nullable string patch field",
        )),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScenePatchRequest {
    #[schema(value_type = Object)]
    pub merge_patch: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MagnetizationApplyScope {
    pub object_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MagnetizationApplyRequest {
    pub operation_id: String,
    pub scopes: Vec<MagnetizationApplyScope>,
}

pub use crate::study_execution_contract::PreparedInitialStateResource;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MagnetizationApplyStatus {
    InitialStatePending,
    InitialStateReady,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MagnetizationApplyReceiptResource {
    pub operation_id: String,
    pub scene_revision: u64,
    pub scopes: Vec<MagnetizationApplyScope>,
    pub status: MagnetizationApplyStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepared_initial_state: Option<PreparedInitialStateResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MagnetizationApplyTarget {
    Object {
        object_id: String,
        #[schema(value_type = Object, nullable)]
        asset: Value,
    },
    Region {
        object_id: String,
        region_id: String,
        #[serde(deserialize_with = "Deserialize::deserialize")]
        #[schema(required, nullable)]
        texture_override: Option<fullmag_authoring::SceneTextureOverride>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BooleanOperandToggle {
    pub operand_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BooleanOperandInput {
    pub label: String,
    #[schema(value_type = Object)]
    pub geometry: Value,
    #[schema(value_type = Object, nullable)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthoringTransactionRequest {
    /// Replace an immutable profile snapshot atomically, without merging
    /// sparse defaults from a previously assigned version.
    AssignStudyExecution {
        base_revision: u64,
        #[schema(value_type = crate::schemas::compute_profiles::ExecutionProfileSchema)]
        execution_profile: fullmag_ir::ExecutionProfileIR,
        #[schema(value_type = Vec<crate::schemas::compute_preview::ExecutionLayerSchema>)]
        execution_layers: Vec<fullmag_ir::ExecutionRequestLayerIR>,
    },
    ReplaceScene {
        #[serde(default)]
        base_revision: Option<u64>,
        #[schema(value_type = Object)]
        scene: Value,
        /// A deliberate magnetization reset, including repeated assignments
        /// whose authored texture value is unchanged.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        magnetization_apply: Option<MagnetizationApplyRequest>,
    },
    /// Save and explicitly reinitialize exactly one authored texture target.
    ApplyMagnetization {
        base_revision: u64,
        operation_id: String,
        target: MagnetizationApplyTarget,
    },
    MergePatch {
        #[serde(default)]
        base_revision: Option<u64>,
        #[schema(value_type = Object)]
        merge_patch: Value,
    },
    PatchMagnetization {
        #[serde(default)]
        base_revision: Option<u64>,
        object_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region_id: Option<String>,
        #[schema(value_type = Object, nullable)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asset: Option<Value>,
        #[serde(default, deserialize_with = "deserialize_nullable_string_patch_field")]
        magnetization_ref: Option<NullableStringPatchValue>,
    },
    PatchObjectGeometry {
        object_id: String,
        #[serde(default)]
        base_revision: Option<u64>,
        #[schema(value_type = Object)]
        geometry: Value,
        #[schema(value_type = Object, nullable)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transform: Option<Value>,
    },
    CreateObject {
        #[serde(default)]
        base_revision: Option<u64>,
        object_id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        #[schema(value_type = Object)]
        geometry: Value,
        #[schema(value_type = Object, nullable)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transform: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        material_ref: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        magnetization_ref: Option<String>,
        #[schema(value_type = Object, nullable)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        material_asset: Option<Value>,
        #[schema(value_type = Object, nullable)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        magnetization_asset: Option<Value>,
        #[schema(value_type = Object, nullable)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        universe: Option<Value>,
        #[schema(value_type = Object, nullable)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        study_universe_mesh: Option<Value>,
    },
    CreateMaterial {
        #[serde(default)]
        base_revision: Option<u64>,
        material_id: String,
        name: String,
        #[serde(default)]
        material_class: MaterialClass,
        properties: MaterialPropertiesResource,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        references: Vec<MaterialReferenceResource>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<fullmag_authoring::SceneMaterialSource>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assign_to_object_id: Option<String>,
    },
    PatchMaterial {
        #[serde(default)]
        base_revision: Option<u64>,
        material_id: String,
        patch: MaterialPatchRequest,
    },
    DeleteMaterial {
        #[serde(default)]
        base_revision: Option<u64>,
        material_id: String,
    },
    DeleteObject {
        #[serde(default)]
        base_revision: Option<u64>,
        object_id: String,
    },
    RenameObject {
        #[serde(default)]
        base_revision: Option<u64>,
        object_id: String,
        name: String,
    },
    CommitObjectTransform {
        #[serde(default)]
        base_revision: Option<u64>,
        object_id: String,
        #[schema(value_type = Object)]
        transform: Value,
    },
    PatchUniverse {
        #[serde(default)]
        base_revision: Option<u64>,
        #[schema(value_type = Object)]
        universe: Value,
        #[serde(default = "default_true")]
        sync_study_universe_mesh: bool,
    },
    CreateObjectRegion {
        #[serde(default)]
        base_revision: Option<u64>,
        object_id: String,
        region: fullmag_authoring::SceneObjectRegion,
    },
    PatchObjectRegion {
        #[serde(default)]
        base_revision: Option<u64>,
        object_id: String,
        region_id: String,
        patch: SceneObjectRegionPatch,
    },
    PatchObjectMaterialFields {
        #[serde(default)]
        base_revision: Option<u64>,
        object_id: String,
        fields: Vec<fullmag_authoring::SceneMaterialParameterAssignment>,
    },
    DeleteObjectRegion {
        #[serde(default)]
        base_revision: Option<u64>,
        object_id: String,
        region_id: String,
    },
    ReorderObjectRegions {
        #[serde(default)]
        base_revision: Option<u64>,
        object_id: String,
        region_ids: Vec<String>,
    },
    CreateCoupling {
        #[serde(default)]
        base_revision: Option<u64>,
        coupling: fullmag_authoring::SceneCoupling,
    },
    PatchCoupling {
        #[serde(default)]
        base_revision: Option<u64>,
        coupling_id: String,
        patch: SceneCouplingPatch,
    },
    DeleteCoupling {
        #[serde(default)]
        base_revision: Option<u64>,
        coupling_id: String,
    },
    BooleanCombineObjects {
        #[serde(default)]
        base_revision: Option<u64>,
        op: String,
        target_object_id: String,
        tool_object_ids: Vec<String>,
        #[serde(default)]
        keep_tools: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region_merge_policy: Option<String>,
    },
    UpdateBooleanOperands {
        #[serde(default)]
        base_revision: Option<u64>,
        object_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        op: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reorder_operand_ids: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        toggle_operand: Option<BooleanOperandToggle>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remove_operand_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        add_operand: Option<BooleanOperandInput>,
    },
    SeparateObject {
        #[serde(default)]
        base_revision: Option<u64>,
        object_id: String,
        mode: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operand_id: Option<String>,
        #[serde(default)]
        keep_in_boolean: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plane_origin_m: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plane_normal: Option<[f64; 3]>,
    },
    DuplicateObjects {
        #[serde(default)]
        base_revision: Option<u64>,
        object_ids: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset_m: Option<[f64; 3]>,
        #[serde(default)]
        copy_regions: bool,
    },
    #[serde(rename = "apply_array_3d")]
    ApplyArray3d {
        #[serde(default)]
        base_revision: Option<u64>,
        object_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_operand_id: Option<String>,
        axes: [fullmag_authoring::SceneArrayAxisSpec; 3],
        #[serde(default)]
        merge_overlapping: bool,
        realization: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuthoringTransactionResponse {
    pub transaction_kind: String,
    pub scene_revision: u64,
    pub committed_scene: SceneResource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetization_apply: Option<MagnetizationApplyReceiptResource>,
}

#[cfg(test)]
mod stage_autosave_tests {
    use super::*;

    #[test]
    fn stage_autosave_resource_round_trips_all_storage_choices() {
        for format in ["zarr", "hdf5", "txt"] {
            let resource: StageAutosaveResource = serde_json::from_value(serde_json::json!({
                "kind": "stage_autosave",
                "target": "main",
                "layout": "continuous",
                "format": format,
                "table": {
                    "kind": "table_autosave",
                    "table_id": "default",
                    "sample_period_s": 1e-12,
                    "quantities": ["step", "t", "mx"]
                },
                "fields": []
            }))
            .unwrap();
            resource.validate().unwrap();
            assert_eq!(
                serde_json::to_value(&resource).unwrap()["format"],
                serde_json::json!(format)
            );
        }
    }

    #[test]
    fn txt_stage_autosave_resource_rejects_field_requests() {
        let resource: StageAutosaveResource = serde_json::from_value(serde_json::json!({
            "target": "main",
            "layout": "separate",
            "format": "txt",
            "fields": [{"quantity": "m", "every_seconds": 1e-12}]
        }))
        .unwrap();
        assert!(resource
            .validate()
            .unwrap_err()
            .contains("scalar tables only"));
    }

    #[test]
    fn scene_resource_preserves_texture_postprocessing_registry_and_explicit_clear() {
        let scene: SceneDocument = serde_json::from_value(serde_json::json!({
            "version": "scene.v2",
            "analysis": {"postprocessing_definitions": [{
                "definition_id": "magnetic-textures-workspace-settings-v1",
                "revision": 3,
                "module_id": "analysis.magnetic-textures",
                "module_version": "1.0.0",
                "definition_schema": "analysis.magnetic-textures.workspace-settings.v1",
                "node_kind": "analysis.magnetic-textures.postprocess_recipe",
                "label": "Magnetic Textures workspace settings",
                "data_ref": {"run_id": "run-1", "dataset_id": "magnetic-textures-scene", "dataset_revision": "1"},
                "settings": {"settings": {"activeDomain": "cores"}}
            }]}
        })).unwrap();
        let expected = scene.analysis.clone();
        let resource = SceneResource::from_scene_document(scene).unwrap();
        let wire = serde_json::to_value(resource).unwrap();
        let restored: SceneDocument = serde_json::from_value(wire).unwrap();
        assert_eq!(restored.analysis, expected);
        let cleared: SceneDocument = serde_json::from_value(serde_json::json!({
            "version": "scene.v2", "analysis": {"postprocessing_definitions": []}
        })).unwrap();
        assert!(cleared.analysis.is_empty());
    }

    #[test]
    fn scene_resource_preserves_presentation_hints_without_magnetic_assignments() {
        let scene: SceneDocument = serde_json::from_value(serde_json::json!({
            "version":"scene.v2", "objects":[{
                "id":"conductor", "name":"Renamed source", "role":"antenna", "material_ref":"",
                "geometry":{"geometry_kind":"Box","geometry_params":{"size":[1e-6,1e-6,1e-6]}},
                "visualization_hint":{"display":"shaded_frame","role":"antenna"}
            }]
        })).unwrap();
        let original = scene.objects[0].clone();
        let resource = SceneResource::from_scene_document(scene).unwrap();
        assert_eq!(resource.objects[0].visualization_hint, original.visualization_hint);
        assert_eq!(resource.objects[0].role.as_deref(), Some("antenna"));
        assert!(resource.objects[0].magnetization_ref.is_none());
        assert!(resource.objects[0].physics_stack.is_empty());
        assert!(resource.objects[0].region_overrides.is_empty());
        let serialized = serde_json::to_value(resource).unwrap();
        assert_eq!(serialized["objects"][0]["visualization_hint"],
            serde_json::json!({"display":"shaded_frame","role":"antenna"}));
        let without_hint: SceneObjectResource = serde_json::from_value(serde_json::json!({"id":"body"})).unwrap();
        assert!(!serde_json::to_value(without_hint).unwrap().as_object().unwrap().contains_key("visualization_hint"));
    }

    #[test]
    fn scene_round_trips_antenna_composition_resources_without_field_drive_substitution() {
        let scene: SceneResource = serde_json::from_value(serde_json::json!({
            "antenna_port_modes": [{
                "schema_version": "antenna_port_mode.v2",
                "id": "port_1",
                "source_object_id": "antenna_1",
                "current_transport_id": "transport_1",
                "branches": [{
                    "id": "signal",
                    "inlet_terminal_ref": "signal_in",
                    "outlet_terminal_ref": "signal_out",
                    "signed_weight": 1.0
                }, {
                    "id": "return",
                    "inlet_terminal_ref": "return_in",
                    "outlet_terminal_ref": "return_out",
                    "signed_weight": -1.0
                }]
            }],
            "antenna_field_solve_stages": [{
                "id": "solve_1",
                "source_object_id": "antenna_1",
                "current_transport_id": "transport_1",
                "port_mode_ids": ["port_1"],
                "conservative_current_view_ref": "transport_1:rt0",
                "model": "quasistatic_conduction_biot_savart3d",
                "oersted_realization": "direct_tetra_quadrature",
                "conductor_mesh_policy": "authored_shared_domain",
                "field_sampling_domain": {"kind": "global"},
                "target_refs": [{"kind": "global"}],
                "solver_policy": "production_default",
                "outputs": [{"id": "basis", "quantity": "H_ant_basis"}]
            }],
            "antenna_target_projections": [{
                "id": "projection_1",
                "solution": {
                    "stage_id": "solve_1",
                    "output_id": "basis",
                    "asset_id": "asset_1",
                    "content_digest": "sha256:asset"
                },
                "target": {"kind": "global"},
                "output_id": "projected"
            }],
            "solved_antenna_drives": [{
                "id": "drive_1",
                "name": "Drive 1",
                "projection_ref": "projection_1",
                "port_mode_id": "port_1",
                "peak_current_a": 0.01,
                "waveform": {"kind": "constant"},
                "time_origin": "stage_local",
                "activation": {"kind": "all_time_evolution"}
            }],
            "antenna_spectrum_requests": [{
                "id": "spectrum_1",
                "solution_ref": {
                    "stage_id": "solve_1",
                    "output_id": "basis",
                    "asset_id": "asset_1",
                    "content_digest": "sha256:asset"
                },
                "target": {"kind": "global"},
                "transform": "spatial_fft",
                "sampling_plane": {
                    "origin_m": [0.0, 0.0, 0.0],
                    "axis_u": [1.0, 0.0, 0.0],
                    "axis_v": [0.0, 1.0, 0.0],
                    "extent_u_m": 1.0,
                    "extent_v_m": 1.0,
                    "sample_count_u": 2,
                    "sample_count_v": 2,
                    "interpolation": "fem_element",
                    "outside_policy": "error"
                },
                "window": "rectangular",
                "normalization": "integral_si",
                "component": "x",
                "output_id": "spectrum_out"
            }]
        }))
        .unwrap();
        let value = serde_json::to_value(scene).unwrap();
        assert_eq!(value["antenna_port_modes"][0]["id"], "port_1");
        assert_eq!(value["antenna_field_solve_stages"][0]["id"], "solve_1");
        assert_eq!(value["antenna_target_projections"][0]["id"], "projection_1");
        assert_eq!(value["solved_antenna_drives"][0]["id"], "drive_1");
        assert_eq!(value["antenna_spectrum_requests"][0]["id"], "spectrum_1");
        let mut symbolic = value.clone();
        let stage_output = serde_json::json!({
            "kind": "stage_output",
            "stage_id": "solve_1",
            "output_id": "basis"
        });
        symbolic["antenna_target_projections"][0]["solution"] = stage_output.clone();
        symbolic["antenna_spectrum_requests"][0]["solution_ref"] = stage_output.clone();
        let scene: SceneResource = serde_json::from_value(symbolic).unwrap();
        let round_trip = serde_json::to_value(scene).unwrap();
        assert_eq!(round_trip["antenna_target_projections"][0]["solution"], stage_output);
        assert_eq!(round_trip["antenna_spectrum_requests"][0]["solution_ref"], stage_output);
        assert!(value["field_drives"].get("drives").is_none_or(|drives| {
            drives.as_array().is_some_and(Vec::is_empty)
        }));
    }
}

#[cfg(test)]
mod execution_intent_tests {
    use super::*;

    #[test]
    fn scene_resource_preserves_execution_intent_and_stage_extras() {
        let scene: SceneDocument = serde_json::from_value(serde_json::json!({
            "version": "scene.v2",
            "study": {
                "interactive_session_requested": false,
                "wait_for_solve": true,
                "shared_domain_mesh_source": {"kind": "generated"},
                "stages": [{"kind": "run", "entrypoint_kind": "study", "until_seconds": 1e-9,
                            "interactive_session_requested": true, "wait_for_solve": false}],
                "study_pipeline": {"nodes": [{"node_kind": "group", "id": "group", "label": "Group",
                    "enabled": false, "children": [{"node_kind": "primitive", "id": "run", "label": "Run",
                        "stage_kind": "run", "payload": {"interactive_session_requested": false, "wait_for_solve": true}}]}]}
            }
        })).unwrap();
        let persisted = serde_json::to_vec(&scene).unwrap();
        let reloaded: SceneDocument = serde_json::from_slice(&persisted).unwrap();
        assert_eq!(reloaded, scene);
        let expected = serde_json::to_value(&scene.study).unwrap();
        let resource = SceneResource::from_scene_document(reloaded).unwrap();
        let wire = serde_json::to_value(&resource).unwrap();
        assert_eq!(wire["study"], expected);
        let decoded: SceneResource = serde_json::from_slice(&serde_json::to_vec(&resource).unwrap()).unwrap();
        assert_eq!(decoded.study, resource.study);
        assert_eq!(wire["study"]["interactive_session_requested"], false);
        assert_eq!(wire["study"]["wait_for_solve"], true);
        assert_eq!(wire["study"]["shared_domain_mesh_source"], serde_json::json!({"kind": "generated"}));
        assert_eq!(wire["study"]["stages"][0]["interactive_session_requested"], true);
        assert_eq!(wire["study"]["stages"][0]["wait_for_solve"], false);
    }
}
