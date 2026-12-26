//! Physical model types for `ProblemIR`.
//!
//! Contains: problem metadata, geometry (entries, CSG), region/material/magnet
//! definitions, initial magnetization (texture/uniform/sampled), and the
//! time-dependence envelope used by fields and currents.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

use fullmag_expr::{validate_name, CompiledFunction, FunctionKind, FIELD_EXPR_VERSION};

use crate::{
    AntennaConductorPartIR, AntennaRigidTransformIR, AntennaTerminalFaceSelectorsIR,
    CpwWidthStationIR, FunctionIR, ImportedGeometryScaleIR, MicrostripWidthStationIR,
};

// ── Problem metadata ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProblemMeta {
    pub name: String,
    pub description: Option<String>,
    pub script_language: String,
    pub script_source: Option<String>,
    pub script_api_version: String,
    pub serializer_version: String,
    pub entrypoint_kind: String,
    pub source_hash: Option<String>,
    pub runtime_metadata: BTreeMap<String, Value>,
    pub backend_revision: Option<String>,
    pub seeds: Vec<u64>,
}

// ── Geometry ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GeometryIR {
    pub entries: Vec<GeometryEntryIR>,
}

pub const MAX_ARRAY_AXIS_COUNT: u32 = 10_000;
pub const MAX_EXPANDED_SCENE_OBJECTS: usize = 256;
pub const MAX_ARRAY_INSTANCES_FEM_OCC: usize = 2_500;
pub const MAX_ARRAY_INSTANCES_FDM: usize = 100_000;
pub const MAX_ARRAY_FDM_CANDIDATES_PER_QUERY: usize = 256;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ArrayDirectionIR {
    #[default]
    #[serde(alias = "+")]
    Positive,
    #[serde(alias = "-")]
    Negative,
    #[serde(alias = "+-", alias = "±")]
    Symmetric,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ArraySpacingModeIR {
    #[default]
    LatticeStep,
    BoundingBoxGap,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ArrayAxisIR {
    pub axis: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_array_axis_count")]
    pub count: u32,
    #[serde(default)]
    pub direction: ArrayDirectionIR,
    #[serde(default)]
    pub spacing_mode: ArraySpacingModeIR,
    #[serde(default)]
    pub pitch_m: f64,
    #[serde(default = "default_array_relative_factor")]
    pub relative_factor: f64,
    #[serde(default)]
    pub gap_m: f64,
    #[serde(default)]
    pub step_translation_extra_m: [f64; 3],
    #[serde(default)]
    pub step_rotation_euler_deg: [f64; 3],
    #[serde(default = "default_texture_scale")]
    pub step_scale_factor: [f64; 3],
}

fn default_array_axis_count() -> u32 {
    1
}

fn default_array_relative_factor() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GeometryEntryIR {
    ImportedGeometry {
        name: String,
        source: String,
        format: String,
        #[serde(default)]
        scale: ImportedGeometryScaleIR,
    },
    Box {
        name: String,
        size: [f64; 3],
    },
    Cylinder {
        name: String,
        radius: f64,
        height: f64,
        axis: [f64; 3],
    },
    SinWaveguide {
        name: String,
        length: f64,
        width: f64,
        height: f64,
        period: f64,
        amplitude: f64,
        #[serde(default)]
        phase: f64,
        #[serde(default)]
        z0: f64,
    },
    ArchWaveguide {
        name: String,
        length: f64,
        width: f64,
        height: f64,
        arch_height: f64,
        #[serde(default)]
        z0: f64,
    },
    Woodpile {
        name: String,
        #[serde(flatten)]
        spec: crate::WoodpileSpecIR,
    },
    WrinkleShell {
        name: String,
        width: f64,
        period_y: f64,
        thickness: f64,
        profile_expr: String,
        #[serde(default)]
        membrane_strain: f64,
        #[serde(default = "default_wrinkle_c13_over_c33")]
        c13_over_c33: f64,
        #[serde(default)]
        z0: f64,
    },
    #[serde(rename = "microstrip")]
    MicrostripAntenna {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        r#loop: Option<crate::antenna::MicrostripClosedLoopIR>,
        length_m: f64,
        thickness_m: f64,
        conductivity_s_per_m: f64,
        transform: AntennaRigidTransformIR,
        stations: Vec<MicrostripWidthStationIR>,
        return_width_m: f64,
        return_offset_m: f64,
        conductors: Vec<AntennaConductorPartIR>,
        terminal_faces: BTreeMap<String, AntennaTerminalFaceSelectorsIR>,
    },
    #[serde(rename = "cpw")]
    CpwAntenna {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        r#loop: Option<crate::antenna::CpwClosedLoopIR>,
        length_m: f64,
        thickness_m: f64,
        conductivity_s_per_m: f64,
        transform: AntennaRigidTransformIR,
        stations: Vec<CpwWidthStationIR>,
        conductors: Vec<AntennaConductorPartIR>,
        terminal_faces: BTreeMap<String, AntennaTerminalFaceSelectorsIR>,
    },
    Ellipsoid {
        name: String,
        radii: [f64; 3],
    },
    Sphere {
        name: String,
        radius: f64,
    },
    Ellipse {
        name: String,
        radii: [f64; 2],
        height: f64,
    },
    Difference {
        name: String,
        base: std::boxed::Box<GeometryEntryIR>,
        tool: std::boxed::Box<GeometryEntryIR>,
    },
    Union {
        name: String,
        a: std::boxed::Box<GeometryEntryIR>,
        b: std::boxed::Box<GeometryEntryIR>,
    },
    Intersection {
        name: String,
        a: std::boxed::Box<GeometryEntryIR>,
        b: std::boxed::Box<GeometryEntryIR>,
    },
    Translate {
        name: String,
        base: std::boxed::Box<GeometryEntryIR>,
        by: [f64; 3],
    },
    Transform {
        name: String,
        child: std::boxed::Box<GeometryEntryIR>,
        #[serde(default)]
        translation: [f64; 3],
        #[serde(default = "default_texture_rotation_quat")]
        rotation_quat: [f64; 4],
        #[serde(default = "default_texture_scale")]
        scale: [f64; 3],
        #[serde(default = "default_texture_pivot")]
        pivot: [f64; 3],
    },
    SlicePlane {
        name: String,
        child: std::boxed::Box<GeometryEntryIR>,
        plane_origin: [f64; 3],
        plane_normal: [f64; 3],
        #[serde(default = "default_slice_keep_side")]
        keep_side: String,
    },
    Cone {
        name: String,
        radius_bottom: f64,
        radius_top: f64,
        height: f64,
        #[serde(default = "default_geometry_z_axis")]
        axis: [f64; 3],
    },
    Torus {
        name: String,
        major_radius: f64,
        minor_radius: f64,
        #[serde(default = "default_geometry_z_axis")]
        axis: [f64; 3],
    },
    PolygonPrism {
        name: String,
        vertices_xy: Vec<[f64; 2]>,
        thickness: f64,
    },
    Xor {
        name: String,
        left: std::boxed::Box<GeometryEntryIR>,
        right: std::boxed::Box<GeometryEntryIR>,
    },
    #[serde(rename = "array_3d", alias = "array3d", alias = "array3_d", alias = "Array3D")]
    Array3D {
        name: String,
        child: std::boxed::Box<GeometryEntryIR>,
        axes: [ArrayAxisIR; 3],
        #[serde(default)]
        merge_overlapping: bool,
    },
}

fn default_geometry_z_axis() -> [f64; 3] {
    [0.0, 0.0, 1.0]
}

fn default_slice_keep_side() -> String {
    "positive".to_string()
}

fn default_wrinkle_c13_over_c33() -> f64 {
    0.25
}

impl GeometryEntryIR {
    pub fn contains_woodpile(&self) -> bool {
        match self {
            Self::Woodpile { .. } => true,
            Self::Translate { base: child, .. }
            | Self::Transform { child, .. }
            | Self::SlicePlane { child, .. }
            | Self::Array3D { child, .. } => child.contains_woodpile(),
            Self::Difference { base: a, tool: b, .. }
            | Self::Union { a, b, .. }
            | Self::Intersection { a, b, .. }
            | Self::Xor { left: a, right: b, .. } => a.contains_woodpile() || b.contains_woodpile(),
            _ => false,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::ImportedGeometry { name, .. }
            | Self::Box { name, .. }
            | Self::Cylinder { name, .. }
            | Self::SinWaveguide { name, .. }
            | Self::ArchWaveguide { name, .. }
            | Self::Woodpile { name, .. }
            | Self::WrinkleShell { name, .. }
            | Self::MicrostripAntenna { name, .. }
            | Self::CpwAntenna { name, .. }
            | Self::Ellipsoid { name, .. }
            | Self::Sphere { name, .. }
            | Self::Ellipse { name, .. }
            | Self::Difference { name, .. }
            | Self::Union { name, .. }
            | Self::Intersection { name, .. }
            | Self::Translate { name, .. }
            | Self::Transform { name, .. }
            | Self::SlicePlane { name, .. }
            | Self::Cone { name, .. }
            | Self::Torus { name, .. }
            | Self::PolygonPrism { name, .. }
            | Self::Xor { name, .. }
            | Self::Array3D { name, .. } => name,
        }
    }
}

// ── Region / material / magnet ────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RegionIR {
    pub name: String,
    pub geometry: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObjectRegionIR {
    pub region_id: String,
    pub owner_object: String,
    pub name: String,
    pub shape: RegionShapeIR,
    #[serde(default)]
    pub frame: RegionFrameIR,
    #[serde(default = "default_object_region_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub priority: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_policy: Option<RegionMeshPolicyIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_overrides: Vec<RegionMaterialOverrideIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture_override: Option<RegionTextureOverrideIR>,
    #[serde(default)]
    pub realization_policy: RegionRealizationPolicyIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_transition: Option<MaterialTransitionSpecIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RegionShapeIR {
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
    Csg {
        expression: std::boxed::Box<GeometryEntryIR>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RegionFrameIR {
    #[default]
    Object,
    World,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RegionRealizationPolicyIR {
    #[default]
    Inherit,
    Conformal,
    Project,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MaterialTransitionSpecIR {
    MeshRelative {
        cells: u32,
        #[serde(default = "default_material_transition_scope")]
        scope: MaterialTransitionScopeIR,
    },
    Metric {
        width: f64,
        #[serde(default = "default_material_transition_scope")]
        scope: MaterialTransitionScopeIR,
    },
    Sharp,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MaterialTransitionScopeIR {
    Boundary,
    Inside,
    Outside,
}

fn default_material_transition_scope() -> MaterialTransitionScopeIR {
    MaterialTransitionScopeIR::Boundary
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RegionMeshPolicyIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximum_element_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_element_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_distance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RegionMaterialOverrideIR {
    pub parameter: MaterialParameterNameIR,
    pub value: MaterialParameterFieldIR,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub conflict_policy: RegionConflictPolicyIR,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MaterialParameterNameIR {
    Ms,
    Aex,
    #[serde(alias = "a_perp", alias = "exchange_stiffness_perp")]
    AexPerp,
    Alpha,
    Ku1,
    Ku2,
    AnisotropyAxis,
    Kc1,
    Kc2,
    Kc3,
    Dind,
    Dbulk,
    DmiInterfaceNormal,
    #[serde(alias = "tc_field", alias = "curie_temperature")]
    Tc,
}

impl MaterialParameterNameIR {
    /// SI unit of field values; a unit label never rescales the payload.
    pub fn canonical_unit(self) -> &'static str {
        match self {
            Self::Ms => "A/m",
            Self::Aex | Self::AexPerp => "J/m",
            Self::Alpha | Self::AnisotropyAxis | Self::DmiInterfaceNormal => "1",
            Self::Ku1 | Self::Ku2 | Self::Kc1 | Self::Kc2 | Self::Kc3 => "J/m^3",
            Self::Dind | Self::Dbulk => "J/m^2",
            Self::Tc => "K",
        }
    }

    /// True for 3-component unit direction vector parameters.
    pub fn is_vector_parameter(self) -> bool {
        matches!(self, Self::AnisotropyAxis | Self::DmiInterfaceNormal)
    }
}

/// Polarity of a curvilinear surface-normal vector field (`outward` vs `inward`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceNormalPolarityIR {
    #[default]
    Outward,
    Inward,
}

impl SurfaceNormalPolarityIR {
    pub fn sign(self) -> f64 {
        match self {
            Self::Outward => 1.0,
            Self::Inward => -1.0,
        }
    }
}

/// Requested geometry/mesh source tier for curvilinear surface-normal evaluation.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceNormalSourceIR {
    #[default]
    Auto,
    AnalyticSdf,
    CadBrep,
    MeshHarmonic,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MaterialParameterFieldIR {
    Constant {
        value: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    Linear {
        base: f64,
        gradient: [f64; 3],
        #[serde(default)]
        frame: RegionFrameIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    Radial {
        center: [f64; 3],
        radius: f64,
        inside: f64,
        outside: f64,
        #[serde(default)]
        frame: RegionFrameIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    Sampled {
        asset_id: String,
        component_count: u32,
        location: MaterialFieldLocationIR,
        unit: String,
    },
    /// A scalar equation of `x, y, z` (metres, in `frame`), `FunctionKind::Field`
    /// of `field_expr.v1`, evaluated by the planner once per FDM cell or FEM
    /// node (`docs/specs/mask-function-v1.md`, section 9). `function.name` is
    /// present when the author wrote a `def` and absent for an equation string;
    /// the script exporter writes the field back in that form.
    Function {
        function: FunctionIR,
        #[serde(default)]
        frame: RegionFrameIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    /// Curvilinear local unit surface normal field evaluated by the planner's
    /// 4-tier normal pipeline (`docs/physics/1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.md`).
    SurfaceNormal {
        #[serde(default)]
        polarity: SurfaceNormalPolarityIR,
        #[serde(default)]
        source: SurfaceNormalSourceIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    /// A 3-component vector equation `(nx, ny, nz)` of `x, y, z` (metres, in
    /// `frame`), `FunctionKind::VectorField` of `field_expr.v1`, evaluated and
    /// normalized by the planner once per active FDM cell or FEM node.
    VectorFunction {
        function: FunctionIR,
        #[serde(default)]
        frame: RegionFrameIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
}

impl MaterialParameterFieldIR {
    /// Validate once the field is associated with a physical parameter.
    pub fn validate_unit(&self, parameter: MaterialParameterNameIR) -> Result<(), String> {
        let unit = match self {
            Self::Constant { unit, .. }
            | Self::Linear { unit, .. }
            | Self::Radial { unit, .. }
            | Self::Function { unit, .. }
            | Self::SurfaceNormal { unit, .. }
            | Self::VectorFunction { unit, .. } => unit.as_deref(),
            Self::Sampled { unit, .. } => Some(unit.as_str()),
        };
        let Some(unit) = unit else {
            return Ok(());
        };
        let expected = parameter.canonical_unit();
        if unit.trim() == expected || (expected == "1" && unit.trim() == "dimensionless") {
            Ok(())
        } else {
            Err(format!(
                "{parameter:?} field unit must be '{expected}' (SI), got '{unit}'; values are not converted automatically"
            ))
        }
    }
}

impl MaterialParameterFieldIR {
    /// Checks and compiles the equation of a `function` or `vector_function`
    /// field; `None` for the other kinds.
    pub fn compile_function(
        &self,
        parameter: MaterialParameterNameIR,
    ) -> Option<Result<CompiledFunction, String>> {
        match self {
            Self::Function { function, .. } => Some(compile_field_function(parameter, function)),
            Self::VectorFunction { function, .. } => {
                Some(compile_vector_field_function(parameter, function))
            }
            _ => None,
        }
    }
}

fn validate_field_function_metadata(
    function: &FunctionIR,
    fn_call_name: &str,
) -> Result<(), String> {
    if function.expression_version != FIELD_EXPR_VERSION {
        return Err(format!(
            "material_field_function_invalid: function.expression_version must be '{FIELD_EXPR_VERSION}'"
        ));
    }
    // Python forbids binding __debug__ in a def, an assignment, or a call keyword.
    if function.name.as_deref() == Some("__debug__")
        || function.parameters.iter().any(|p| p.name == "__debug__")
        || function.locals.iter().any(|local| local.name == "__debug__")
    {
        return Err("material_field_function_invalid: function cannot bind '__debug__' in an exported Python script".into());
    }
    if let Some(name) = &function.name {
        validate_name(name).map_err(|error| {
            format!(
                "material_field_function_invalid: function.name: {}",
                error.message
            )
        })?;
    }
    for (index, value) in function.parameters.iter().enumerate() {
        if matches!(value.name.as_str(), "frame" | "unit") {
            return Err(format!(
                "material_field_function_invalid: function.parameters[{index}] '{}' is an option of {fn_call_name}",
                value.name
            ));
        }
        if !value.value.is_finite() {
            return Err(format!(
                "material_field_function_invalid: function.parameters[{index}] '{}' must be finite",
                value.name
            ));
        }
    }
    Ok(())
}

fn compile_field_function(
    parameter: MaterialParameterNameIR,
    function: &FunctionIR,
) -> Result<CompiledFunction, String> {
    if parameter.is_vector_parameter() {
        return Err(format!(
            "material_field_function_invalid: {parameter:?} is a vector parameter; a function field is scalar (use vector_function)"
        ));
    }
    validate_field_function_metadata(function, "fm.fields.function")?;
    function.compile(FunctionKind::Field).map_err(|error| {
        format!(
            "{}: function.{} @{}: {}",
            error.code, error.path, error.position, error.message
        )
    })
}

fn compile_vector_field_function(
    parameter: MaterialParameterNameIR,
    function: &FunctionIR,
) -> Result<CompiledFunction, String> {
    if !parameter.is_vector_parameter() {
        return Err(format!(
            "material_field_function_invalid: {parameter:?} is a scalar parameter; vector_function requires a 3-component vector parameter"
        ));
    }
    validate_field_function_metadata(function, "fm.fields.vector_function")?;
    function
        .compile(FunctionKind::VectorField)
        .map_err(|error| {
            format!(
                "{}: function.{} @{}: {}",
                error.code, error.path, error.position, error.message
            )
        })
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MaterialFieldLocationIR {
    Cell,
    Node,
    Element,
    Quadrature,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RegionConflictPolicyIR {
    #[default]
    Error,
    HigherPriorityWins,
    MinMeshSizeWins,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RegionTextureOverrideIR {
    pub initial_magnetization: InitialMagnetizationIR,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MaterialParameterAssignmentIR {
    pub assignment_id: String,
    pub owner_object: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_id: Option<String>,
    pub parameter: MaterialParameterNameIR,
    pub value: MaterialParameterFieldIR,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub conflict_policy: RegionConflictPolicyIR,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CouplingIR {
    pub coupling_id: String,
    pub kind: CouplingKindIR,
    pub source: CouplingEndpointIR,
    pub target: CouplingEndpointIR,
    #[serde(default = "default_object_region_enabled")]
    pub enabled: bool,
    pub parameters: CouplingParametersIR,
    #[serde(default)]
    pub capability_policy: CouplingCapabilityPolicyIR,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CouplingKindIR {
    Exchange,
    Rkky,
    InterlayerExchange,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CouplingEndpointIR {
    Object { object: String },
    Region { object: String, region_id: String },
    Surface { object: String, selector: String },
}

/// Explicit migration and optional physical conductor for one IEC interface.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct IecBindingIR {
    pub version: String,
    pub requested_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacer: Option<IecSpacerIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct IecSpacerIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_map: Option<crate::IecThicknessMapIR>,
    pub object_id: String,
    pub material: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_m: Option<f64>,
}

impl IecBindingIR {
    pub fn validate(&self, j2: Option<f64>, objects: &[crate::PhysicsObjectIR]) -> Result<(), String> {
        self.validate_conductor(j2, |id| {
            let mut candidates = objects.iter().filter(|o| o.object_id == id);
            matches!(candidates.next(), Some(obj) if obj.object_type == crate::PhysicsObjectTypeIR::Conductor)
                && candidates.next().is_none()
        })
    }

    pub fn validate_conductor(
        &self,
        j2: Option<f64>,
        is_unique_conductor: impl FnOnce(&str) -> bool,
    ) -> Result<(), String> {
        if self.spacer.as_ref().is_some_and(|s| s.thickness_map.is_some()) {
            return Err("a Ru thickness map requires a tabulated IEC law".into());
        }
        if self.version != "constant_iec.v1" {
            return Err("unsupported IEC binding version".into());
        }
        match self.requested_kind.as_str() {
            "rkky" if j2 == Some(0.0) => {}
            "interlayer_exchange" if self.spacer.is_some() => {}
            _ => return Err("expected explicit bilinear rkky (J2=0) or IEC with a spacer".into()),
        }
        if let Some(spacer) = &self.spacer {
            spacer.validate(is_unique_conductor)?;
        }
        Ok(())
    }
}

impl IecSpacerIR {
    pub fn validate(&self, is_unique_conductor: impl FnOnce(&str) -> bool) -> Result<(), String> {
        if self.material.trim().is_empty() || self.object_id.trim().is_empty()
            || self.thickness_m.is_some_and(|d| !d.is_finite() || d <= 0.0)
        {
            return Err("a spacer requires an ID, material and positive finite nominal thickness".into());
        }
        if !is_unique_conductor(&self.object_id) {
            return Err(format!("expected one nonmagnetic conductor '{}'", self.object_id));
        }
        Ok(())
    }
}

/// A nonmagnetic volume. The enclosing operator owns the active face mask and weights.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedIecSpacerIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spatial: Option<crate::ResolvedIecMapIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<crate::ResolvedIecTableIR>,
    pub object_id: String,
    pub geometry_id: String,
    pub material: String,
    pub lower_object_id: String,
    pub upper_object_id: String,
    pub z_bounds_m: [f64; 2],
    pub thickness_m: f64,
    pub active_area_m2: f64,
    pub pair_count: usize,
    /// FDM treats the gap analytically. FEM resolves actual nonmagnetic prisms.
    pub prism_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CouplingParametersIR {
    InterlayerExchangeTable {
        binding: IecBindingIR,
        law: Box<crate::IecTableIR>,
    },
    Exchange {
        mode: ExchangeCouplingModeIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inter_exchange: Option<f64>,
    },
    Rkky {
        j1: f64,
    },
    InterlayerExchange {
        j1: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        binding: Option<IecBindingIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        j2: Option<f64>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExchangeCouplingModeIR {
    HarmonicMean,
    Explicit,
    Disabled,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CouplingCapabilityPolicyIR {
    #[default]
    RequireRuntime,
    AuthoredOnly,
}

fn default_object_region_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MaterialIR {
    pub name: String,
    pub saturation_magnetisation: f64,
    pub exchange_stiffness: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_stiffness_perp: Option<f64>,
    pub damping: f64,
    pub uniaxial_anisotropy: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uniaxial_anisotropy_k2: Option<f64>,
    pub anisotropy_axis: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cubic_anisotropy_kc1: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cubic_anisotropy_kc2: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cubic_anisotropy_kc3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cubic_anisotropy_axis1: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cubic_anisotropy_axis2: Option<[f64; 3]>,
    // Per-node spatially varying fields (when Some, override the scalar)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_perp_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ku_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ku2_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kc1_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kc2_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kc3_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interfacial_dmi: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bulk_dmi: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dind_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dbulk_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curie_temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curie_temperature_field: Option<Vec<f64>>,
}

/// Non-physical zero/default material scaffold for programmatic plan builders.
/// A resolved execution plan must overwrite the scalar material parameters;
/// this implementation only makes `FemPlanIR::default()` ergonomic for tests
/// and runtime probe construction.
impl Default for MaterialIR {
    fn default() -> Self {
        Self {
            name: String::new(),
            saturation_magnetisation: 0.0,
            exchange_stiffness: 0.0,
            exchange_stiffness_perp: None,
            damping: 0.0,
            uniaxial_anisotropy: None,
            uniaxial_anisotropy_k2: None,
            anisotropy_axis: None,
            cubic_anisotropy_kc1: None,
            cubic_anisotropy_kc2: None,
            cubic_anisotropy_kc3: None,
            cubic_anisotropy_axis1: None,
            cubic_anisotropy_axis2: None,
            ms_field: None,
            a_field: None,
            a_perp_field: None,
            alpha_field: None,
            ku_field: None,
            ku2_field: None,
            kc1_field: None,
            kc2_field: None,
            kc3_field: None,
            interfacial_dmi: None,
            bulk_dmi: None,
            dind_field: None,
            dbulk_field: None,
            curie_temperature: None,
            curie_temperature_field: None,
        }
    }
}

fn default_nu_a() -> f64 {
    1.8
}
fn default_nu_k() -> f64 {
    3.0
}
fn default_nu_d() -> f64 {
    1.8
}
fn default_kuzmin_s() -> f64 {
    1.6
}
fn default_kuzmin_beta() -> f64 {
    0.36
}
fn default_true_thermodynamics() -> bool {
    true
}

/// Callen-Callen / Kuz'min temperature rescaling law with paramagnetic subdomain masking.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StrainThermodynamicLawIR {
    pub tc0_k: f64,
    #[serde(default = "default_nu_a")]
    pub nu_a: f64,
    #[serde(default = "default_nu_k")]
    pub nu_k: f64,
    #[serde(default = "default_nu_d")]
    pub nu_d: f64,
    #[serde(default = "default_kuzmin_s")]
    pub kuzmin_s: f64,
    #[serde(default = "default_kuzmin_beta")]
    pub kuzmin_beta: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature_k: Option<f64>,
    #[serde(default = "default_true_thermodynamics")]
    pub allow_zero_ms: bool,
    #[serde(default)]
    pub chi_pm_curie_constant_k: f64,
}

/// Problem-level thermodynamic scaling and paramagnetic subdomain configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ThermodynamicsIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scaling: Option<StrainThermodynamicLawIR>,
    #[serde(default)]
    pub allow_zero_ms: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MagnetIR {
    #[serde(default)]
    pub object_id: Option<String>,
    pub name: String,
    pub region: String,
    pub material: String,
    pub initial_magnetization: Option<InitialMagnetizationIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absorbing_boundary: Option<AbsorbingBoundaryIR>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum AbsorbingBoundaryIR {
    Legacy(AbsorbingBoundaryLayerIR),
    Layers(AbsorbingBoundaryLayersIR),
}

impl From<AbsorbingBoundaryLayerIR> for AbsorbingBoundaryIR {
    fn from(layer: AbsorbingBoundaryLayerIR) -> Self {
        Self::Legacy(layer)
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AbsorbingBoundaryLayersIR {
    pub layers: Vec<SpatialAbsorbingLayerIR>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SpatialAbsorbingLayerIR {
    pub layer_id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_id: Option<String>,
    pub frame: AbsorbingBoundaryFrameIR,
    pub total_width_m: f64,
    pub ramp_width_m: f64,
    pub max_damping: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_reflection: Option<f64>,
    pub profile: AbsorbingBoundaryProfileIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<String>,
    pub geometry: SpatialAbsorbingGeometryIR,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SpatialAbsorbingGeometryIR {
    Faces { faces: Vec<AbsorbingBoundaryFaceIR> },
    Plane { origin: [f64; 3], normal: [f64; 3] },
    Cylinder {
        center: [f64; 3],
        axis: [f64; 3],
        radius_m: f64,
        direction: AbsorbingBoundaryDirectionIR,
    },
    Sphere {
        center: [f64; 3],
        radius_m: f64,
        direction: AbsorbingBoundaryDirectionIR,
    },
    RegionBoundary { region_id: String },
    Expression { expression: String },
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AbsorbingBoundaryDirectionIR {
    Outward,
    Inward,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AbsorbingBoundaryLayerIR {
    pub total_width_m: f64,
    pub ramp_width_m: f64,
    pub max_damping: f64,
    pub faces: Vec<AbsorbingBoundaryFaceIR>,
    pub profile: AbsorbingBoundaryProfileIR,
    pub frame: AbsorbingBoundaryFrameIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum AbsorbingBoundaryFaceIR {
    #[serde(rename = "x+")]
    XPlus,
    #[serde(rename = "x-")]
    XMinus,
    #[serde(rename = "y+")]
    YPlus,
    #[serde(rename = "y-")]
    YMinus,
    #[serde(rename = "z+")]
    ZPlus,
    #[serde(rename = "z-")]
    ZMinus,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AbsorbingBoundaryProfileIR {
    Linear,
    Quadratic,
    Smootherstep,
    Logarithmic,
    Tanh,
    Custom,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AbsorbingBoundaryFrameIR {
    Object,
    Universe,
}

// ── Initial magnetization / texture ──────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InitialMagnetizationIR {
    Uniform {
        value: [f64; 3],
    },
    #[serde(alias = "random")]
    RandomSeeded {
        seed: u64,
    },
    SampledField {
        values: Vec<[f64; 3]>,
    },
    PresetTexture {
        preset_kind: String,
        #[serde(default = "default_preset_version")]
        preset_version: u32,
        #[serde(default, alias = "params")]
        preset_params: BTreeMap<String, Value>,
        #[serde(default)]
        mapping: TextureMappingIR,
        #[serde(default)]
        texture_transform: TextureTransform3DIR,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TextureMappingIR {
    #[serde(default = "default_texture_mapping_space")]
    pub space: String,
    #[serde(default)]
    pub projection: TextureProjectionMode,
    #[serde(default = "default_texture_mapping_clamp_mode")]
    pub clamp_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tile_period: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_vector: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_extent_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_thickness_m: Option<f64>,
}

/// Supported texture projection modes.
///
/// Kept in sync with the frontend `TextureProjectionMode` union
/// and the planner `match mapping.projection { … }`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TextureProjectionMode {
    #[default]
    ObjectLocal,
    PlanarXy,
    PlanarXz,
    PlanarYz,
}

impl std::fmt::Display for TextureProjectionMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ObjectLocal => write!(f, "object_local"),
            Self::PlanarXy => write!(f, "planar_xy"),
            Self::PlanarXz => write!(f, "planar_xz"),
            Self::PlanarYz => write!(f, "planar_yz"),
        }
    }
}

impl Default for TextureMappingIR {
    fn default() -> Self {
        Self {
            space: default_texture_mapping_space(),
            projection: TextureProjectionMode::default(),
            clamp_mode: default_texture_mapping_clamp_mode(),
            tile_period: None,
            background_vector: None,
            axis_extent_mode: None,
            axis_thickness_m: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TextureTransform3DIR {
    #[serde(default = "default_texture_translation")]
    pub translation: [f64; 3],
    #[serde(default = "default_texture_rotation_quat")]
    pub rotation_quat: [f64; 4],
    #[serde(default = "default_texture_scale")]
    pub scale: [f64; 3],
    #[serde(default = "default_texture_pivot")]
    pub pivot: [f64; 3],
    #[serde(default = "default_texture_rotate_vectors")]
    pub rotate_vectors: bool,
}

impl Default for TextureTransform3DIR {
    fn default() -> Self {
        Self {
            translation: default_texture_translation(),
            rotation_quat: default_texture_rotation_quat(),
            scale: default_texture_scale(),
            pivot: default_texture_pivot(),
            rotate_vectors: default_texture_rotate_vectors(),
        }
    }
}

fn default_texture_mapping_space() -> String {
    "object".to_string()
}

fn default_texture_mapping_clamp_mode() -> String {
    "none".to_string()
}

fn default_texture_rotate_vectors() -> bool {
    true
}

fn default_texture_translation() -> [f64; 3] {
    [0.0, 0.0, 0.0]
}

fn default_texture_rotation_quat() -> [f64; 4] {
    [0.0, 0.0, 0.0, 1.0]
}

fn default_texture_scale() -> [f64; 3] {
    [1.0, 1.0, 1.0]
}

fn default_texture_pivot() -> [f64; 3] {
    [0.0, 0.0, 0.0]
}

// ── Time-dependence envelope ──────────────────────────────────────────────────

/// Time-dependence envelope for fields and currents.
///
/// The effective value at time `t` is: `amplitude(t) = base * f(t)`
/// where `f(t)` is defined by the variant.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TimeDependenceIR {
    /// Constant: f(t) = 1
    Constant,
    /// Sinusoidal: f(t) = sin(2π·freq·t + phase) + offset
    Sinusoidal {
        frequency_hz: f64,
        #[serde(default)]
        phase_rad: f64,
        #[serde(default)]
        offset: f64,
    },
    /// Rectangular pulse: f(t) = 1 for t_on ≤ t < t_off, else 0
    Pulse { t_on: f64, t_off: f64 },
    /// Piecewise linear: pairs of (time, value), linearly interpolated
    PiecewiseLinear { points: Vec<[f64; 2]> },
    /// Normalized sinc pulse: f(t) = amplitude * sinc(2 * cutoff_hz * (t - t0))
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

fn default_preset_version() -> u32 {
    1
}
