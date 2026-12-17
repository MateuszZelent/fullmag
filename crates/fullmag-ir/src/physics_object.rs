use crate::{
    AbsorbingBoundaryIR, AcousticDriveIR, AirBoxPolicyIR, AntennaFieldSolveStageIR,
    AntennaPortModeIR, AntennaSpectrumRequestIR, AntennaTargetProjectionRefIR, BackendPolicyIR,
    CouplingIR, CurrentModuleIR, ElasticBodyIR, ElasticMaterialIR, EnergyTermIR,
    EquilibriumMechanicalStateIR, ExcitationAnalysisIR, FdmPeriodicityIR, GeometryAssetsIR,
    GeometryIR, InitialMagnetizationIR, MagnetostaticBoundaryConditionIR, MagnetostrictionLawIR,
    ElectricBoundaryConditionIR, MaterialIR, MaterialParameterAssignmentIR,
    MechanicalBoundaryConditionIR, MechanicalInterfaceIR, MechanicalLoadIR, MeshSemanticsIR,
    ObjectElasticityModuleIR, ObjectMagnetoelasticModuleIR, ObjectPiezoelectricModuleIR,
    ObjectRegionIR,
    PlanarMonitorIR, ProblemIR, ProblemMeta, RegionIR, RegionRefIR, RegionalFieldDriveIR,
    SolvedAntennaDriveIR, SpinTorqueModuleIR, SpinTransportModuleIR, StudyIRV04, SurfaceRefIR,
    ThermodynamicsIR, ValidationProfileIR,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const PHYSICS_OBJECT_SCHEMA_VERSION: &str = "physics_object.v1";
pub const OBJECT_MATERIAL_ASSIGNMENT_SCHEMA_VERSION: &str = "object_material_assignment.v1";
pub const PHYSICS_INTERFACE_SCHEMA_VERSION: &str = "physics_interface.v1";
pub const MAGNETIZATION_MODULE_SCHEMA_VERSION: &str = "magnetization_module.v1";
pub const PROBLEM_IR_V04_VERSION: &str = "0.4.0";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PhysicsObjectTypeIR {
    Geometry,
    Ferromagnet,
    Solid,
    Conductor,
    Electrode,
    Antenna,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PhysicsObjectIR {
    pub schema_version: String,
    pub object_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(rename = "type")]
    pub object_type: PhysicsObjectTypeIR,
    pub geometry_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_assignment_ids: Vec<String>,
}

impl PhysicsObjectIR {
    pub fn new(
        object_id: impl Into<String>,
        name: impl Into<String>,
        object_type: PhysicsObjectTypeIR,
        geometry_id: impl Into<String>,
    ) -> Self {
        let object_id = object_id.into();
        let name = name.into();
        let geometry_id = geometry_id.into();
        assert!(!object_id.trim().is_empty(), "object_id must not be empty");
        assert!(!name.trim().is_empty(), "name must not be empty");
        assert!(
            !geometry_id.trim().is_empty(),
            "geometry_id must not be empty"
        );
        Self {
            schema_version: PHYSICS_OBJECT_SCHEMA_VERSION.to_string(),
            object_id,
            name,
            label: None,
            object_type,
            geometry_id,
            material_assignment_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ObjectMaterialAssignmentIR {
    pub schema_version: String,
    pub assignment_id: String,
    pub target: RegionRefIR,
    pub material_id: String,
}

impl ObjectMaterialAssignmentIR {
    pub fn new(
        assignment_id: impl Into<String>,
        target: RegionRefIR,
        material_id: impl Into<String>,
    ) -> Self {
        let assignment_id = assignment_id.into();
        let material_id = material_id.into();
        assert!(
            !assignment_id.trim().is_empty(),
            "assignment_id must not be empty"
        );
        assert!(
            !target.object_id.trim().is_empty(),
            "target.object_id must not be empty"
        );
        assert!(
            !material_id.trim().is_empty(),
            "material_id must not be empty"
        );
        Self {
            schema_version: OBJECT_MATERIAL_ASSIGNMENT_SCHEMA_VERSION.to_string(),
            assignment_id,
            target,
            material_id,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PhysicsInterfaceIR {
    pub schema_version: String,
    pub interface_id: String,
    pub name: String,
    pub side_a: SurfaceRefIR,
    pub side_b: SurfaceRefIR,
    pub side_a_to_side_b: [f64; 3],
}

impl PhysicsInterfaceIR {
    pub fn new(
        interface_id: impl Into<String>,
        name: impl Into<String>,
        side_a: SurfaceRefIR,
        side_b: SurfaceRefIR,
        side_a_to_side_b: [f64; 3],
    ) -> Self {
        let interface_id = interface_id.into();
        let name = name.into();
        assert!(
            !interface_id.trim().is_empty(),
            "interface_id must not be empty"
        );
        assert!(!name.trim().is_empty(), "name must not be empty");
        assert!(
            !side_a.object_id.trim().is_empty(),
            "side_a.object_id must not be empty"
        );
        assert!(
            !side_b.object_id.trim().is_empty(),
            "side_b.object_id must not be empty"
        );
        Self {
            schema_version: PHYSICS_INTERFACE_SCHEMA_VERSION.to_string(),
            interface_id,
            name,
            side_a,
            side_b,
            side_a_to_side_b,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MagnetizationModuleIR {
    pub schema_version: String,
    pub module_id: String,
    pub target: RegionRefIR,
    pub material_id: String,
    pub initial_magnetization: InitialMagnetizationIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absorbing_boundary: Option<AbsorbingBoundaryIR>,
}

impl MagnetizationModuleIR {
    pub fn new(
        module_id: impl Into<String>,
        target: RegionRefIR,
        material_id: impl Into<String>,
        initial_magnetization: InitialMagnetizationIR,
    ) -> Self {
        let module_id = module_id.into();
        let material_id = material_id.into();
        assert!(!module_id.trim().is_empty(), "module_id must not be empty");
        assert!(
            !target.object_id.trim().is_empty(),
            "target.object_id must not be empty"
        );
        assert!(
            !material_id.trim().is_empty(),
            "material_id must not be empty"
        );
        Self {
            schema_version: MAGNETIZATION_MODULE_SCHEMA_VERSION.to_string(),
            module_id,
            target,
            material_id,
            initial_magnetization,
            absorbing_boundary: None,
        }
    }
}

/// The explicit 0.4 wire model is intentionally separate from `ProblemIR`.
/// The public writer remains 0.3 until the cross-layer switch is atomic.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProblemIRV04 {
    pub ir_version: String,
    pub problem_meta: ProblemMeta,
    pub geometry: GeometryIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry_assets: Option<GeometryAssetsIR>,
    pub regions: Vec<RegionIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub object_regions: Vec<ObjectRegionIR>,
    pub materials: Vec<MaterialIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_parameter_fields: Vec<MaterialParameterAssignmentIR>,
    pub objects: Vec<PhysicsObjectIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_assignments: Vec<ObjectMaterialAssignmentIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interfaces: Vec<PhysicsInterfaceIR>,
    #[serde(default)]
    pub magnetization_modules: Vec<MagnetizationModuleIR>,
    #[serde(default)]
    pub selections: Vec<crate::SelectionDefinitionIR>,
    #[serde(default)]
    pub magnetization_constraints: Vec<crate::MagnetizationConstraintIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub couplings: Vec<CouplingIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub planar_monitors: Vec<PlanarMonitorIR>,
    pub energy_terms: Vec<EnergyTermIR>,
    pub study: StudyIRV04,
    pub backend_policy: BackendPolicyIR,
    pub validation_profile: ValidationProfileIR,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub current_modules: Vec<CurrentModuleIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_drives: Vec<RegionalFieldDriveIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub antenna_port_modes: Vec<AntennaPortModeIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub antenna_field_solve_stages: Vec<AntennaFieldSolveStageIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub antenna_target_projections: Vec<AntennaTargetProjectionRefIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub solved_antenna_drives: Vec<SolvedAntennaDriveIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub antenna_spectrum_requests: Vec<AntennaSpectrumRequestIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excitation_analysis: Option<ExcitationAnalysisIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spin_torque_modules: Vec<SpinTorqueModuleIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spin_transport_modules: Vec<SpinTransportModuleIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_density: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_degree: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_beta: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_spin_polarization: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_lambda: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_epsilon_prime: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_thickness: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_fixed_layer_position: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermodynamics: Option<ThermodynamicsIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elastic_materials: Vec<ElasticMaterialIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elastic_bodies: Vec<ElasticBodyIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub magnetostriction_laws: Vec<MagnetostrictionLawIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mechanical_bcs: Vec<MechanicalBoundaryConditionIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mechanical_interfaces: Vec<MechanicalInterfaceIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mechanical_loads: Vec<MechanicalLoadIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elasticity_modules: Vec<ObjectElasticityModuleIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub magnetoelastic_modules: Vec<ObjectMagnetoelasticModuleIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub piezoelectric_modules: Vec<ObjectPiezoelectricModuleIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub electric_bcs: Vec<ElectricBoundaryConditionIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acoustic_drives: Vec<AcousticDriveIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equilibrium_mechanical_state: Option<EquilibriumMechanicalStateIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_box_policy: Option<AirBoxPolicyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pbc: Option<FdmPeriodicityIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_semantics: Option<MeshSemanticsIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics_graph: Option<Value>,
    #[serde(flatten)]
    pub legacy_extensions: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
struct ProblemIRV04Wire {
    ir_version: String,
    problem_meta: ProblemMeta,
    geometry: GeometryIR,
    #[serde(default)]
    geometry_assets: Option<GeometryAssetsIR>,
    regions: Vec<RegionIR>,
    #[serde(default)]
    object_regions: Vec<ObjectRegionIR>,
    #[serde(deserialize_with = "crate::v04_material_wire::deserialize_materials")]
    materials: Vec<MaterialIR>,
    #[serde(default)]
    material_parameter_fields: Vec<MaterialParameterAssignmentIR>,
    objects: Vec<PhysicsObjectIR>,
    #[serde(default)]
    material_assignments: Vec<ObjectMaterialAssignmentIR>,
    #[serde(default)]
    interfaces: Vec<PhysicsInterfaceIR>,
    #[serde(default)]
    magnetization_modules: Vec<MagnetizationModuleIR>,
    #[serde(default)]
    selections: Vec<crate::SelectionDefinitionIR>,
    #[serde(default)]
    magnetization_constraints: Vec<crate::MagnetizationConstraintIR>,
    #[serde(default)]
    couplings: Vec<CouplingIR>,
    #[serde(default)]
    planar_monitors: Vec<PlanarMonitorIR>,
    energy_terms: Vec<EnergyTermIR>,
    study: StudyIRV04,
    backend_policy: BackendPolicyIR,
    validation_profile: ValidationProfileIR,
    #[serde(default)]
    current_modules: Vec<CurrentModuleIR>,
    #[serde(default)]
    field_drives: Vec<RegionalFieldDriveIR>,
    #[serde(default)]
    antenna_port_modes: Vec<AntennaPortModeIR>,
    #[serde(default)]
    antenna_field_solve_stages: Vec<AntennaFieldSolveStageIR>,
    #[serde(default)]
    antenna_target_projections: Vec<AntennaTargetProjectionRefIR>,
    #[serde(default)]
    solved_antenna_drives: Vec<SolvedAntennaDriveIR>,
    #[serde(default)]
    antenna_spectrum_requests: Vec<AntennaSpectrumRequestIR>,
    #[serde(default)]
    excitation_analysis: Option<ExcitationAnalysisIR>,
    #[serde(default)]
    spin_torque_modules: Vec<SpinTorqueModuleIR>,
    #[serde(default)]
    spin_transport_modules: Vec<SpinTransportModuleIR>,
    #[serde(default)]
    current_density: Option<[f64; 3]>,
    #[serde(default)]
    stt_degree: Option<f64>,
    #[serde(default)]
    stt_beta: Option<f64>,
    #[serde(default)]
    stt_spin_polarization: Option<[f64; 3]>,
    #[serde(default)]
    stt_lambda: Option<f64>,
    #[serde(default)]
    stt_epsilon_prime: Option<f64>,
    #[serde(default)]
    stt_thickness: Option<f64>,
    #[serde(default)]
    stt_fixed_layer_position: Option<String>,
    #[serde(default)]
    temperature: Option<f64>,
    #[serde(default)]
    thermodynamics: Option<ThermodynamicsIR>,
    #[serde(default)]
    elastic_materials: Vec<ElasticMaterialIR>,
    #[serde(default)]
    elastic_bodies: Vec<ElasticBodyIR>,
    #[serde(default)]
    magnetostriction_laws: Vec<MagnetostrictionLawIR>,
    #[serde(default)]
    mechanical_bcs: Vec<MechanicalBoundaryConditionIR>,
    #[serde(default)]
    mechanical_interfaces: Vec<MechanicalInterfaceIR>,
    #[serde(default)]
    mechanical_loads: Vec<MechanicalLoadIR>,
    #[serde(default)]
    elasticity_modules: Vec<ObjectElasticityModuleIR>,
    #[serde(default)]
    magnetoelastic_modules: Vec<ObjectMagnetoelasticModuleIR>,
    #[serde(default)]
    piezoelectric_modules: Vec<ObjectPiezoelectricModuleIR>,
    #[serde(default)]
    electric_bcs: Vec<ElectricBoundaryConditionIR>,
    #[serde(default)]
    acoustic_drives: Vec<AcousticDriveIR>,
    #[serde(default)]
    equilibrium_mechanical_state: Option<EquilibriumMechanicalStateIR>,
    #[serde(default)]
    air_box_policy: Option<AirBoxPolicyIR>,
    #[serde(default)]
    pbc: Option<FdmPeriodicityIR>,
    #[serde(default)]
    mesh_semantics: Option<MeshSemanticsIR>,
    #[serde(default)]
    physics_graph: Option<Value>,
    #[serde(flatten)]
    legacy_extensions: BTreeMap<String, Value>,
}

impl From<ProblemIRV04Wire> for ProblemIRV04 {
    fn from(wire: ProblemIRV04Wire) -> Self {
        Self {
            ir_version: wire.ir_version,
            problem_meta: wire.problem_meta,
            geometry: wire.geometry,
            geometry_assets: wire.geometry_assets,
            regions: wire.regions,
            object_regions: wire.object_regions,
            materials: wire.materials,
            material_parameter_fields: wire.material_parameter_fields,
            objects: wire.objects,
            material_assignments: wire.material_assignments,
            interfaces: wire.interfaces,
            magnetization_modules: wire.magnetization_modules,
            selections: wire.selections,
            magnetization_constraints: wire.magnetization_constraints,
            couplings: wire.couplings,
            planar_monitors: wire.planar_monitors,
            energy_terms: wire.energy_terms,
            study: wire.study,
            backend_policy: wire.backend_policy,
            validation_profile: wire.validation_profile,
            current_modules: wire.current_modules,
            field_drives: wire.field_drives,
            antenna_port_modes: wire.antenna_port_modes,
            antenna_field_solve_stages: wire.antenna_field_solve_stages,
            antenna_target_projections: wire.antenna_target_projections,
            solved_antenna_drives: wire.solved_antenna_drives,
            antenna_spectrum_requests: wire.antenna_spectrum_requests,
            excitation_analysis: wire.excitation_analysis,
            spin_torque_modules: wire.spin_torque_modules,
            spin_transport_modules: wire.spin_transport_modules,
            current_density: wire.current_density,
            stt_degree: wire.stt_degree,
            stt_beta: wire.stt_beta,
            stt_spin_polarization: wire.stt_spin_polarization,
            stt_lambda: wire.stt_lambda,
            stt_epsilon_prime: wire.stt_epsilon_prime,
            stt_thickness: wire.stt_thickness,
            stt_fixed_layer_position: wire.stt_fixed_layer_position,
            temperature: wire.temperature,
            thermodynamics: wire.thermodynamics,
            elastic_materials: wire.elastic_materials,
            elastic_bodies: wire.elastic_bodies,
            magnetostriction_laws: wire.magnetostriction_laws,
            mechanical_bcs: wire.mechanical_bcs,
            mechanical_interfaces: wire.mechanical_interfaces,
            mechanical_loads: wire.mechanical_loads,
            elasticity_modules: wire.elasticity_modules,
            magnetoelastic_modules: wire.magnetoelastic_modules,
            piezoelectric_modules: wire.piezoelectric_modules,
            electric_bcs: wire.electric_bcs,
            acoustic_drives: wire.acoustic_drives,
            equilibrium_mechanical_state: wire.equilibrium_mechanical_state,
            air_box_policy: wire.air_box_policy,
            pbc: wire.pbc,
            mesh_semantics: wire.mesh_semantics,
            physics_graph: wire.physics_graph,
            legacy_extensions: wire.legacy_extensions,
        }
    }
}

impl<'de> Deserialize<'de> for ProblemIRV04 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let mut value = Value::deserialize(deserializer)?;
        crate::study_v04::validate_v04_study_wire(&value).map_err(serde::de::Error::custom)?;
        crate::normalize_frozen_membership_defaults_in_problem_value(&mut value)
            .map_err(serde::de::Error::custom)?;
        if let Some(policy_value) = value.pointer("/mesh_semantics/requested_policy") {
            let policy =
                crate::FemMeshPolicyIR::from_json_value(policy_value.clone()).map_err(|error| {
                    serde::de::Error::custom(
                        error
                            .with_pointer_prefix("/mesh_semantics/requested_policy")
                            .to_string(),
                    )
                })?;
            policy.validate().map_err(|error| {
                serde::de::Error::custom(
                    error
                        .with_pointer_prefix("/mesh_semantics/requested_policy")
                        .to_string(),
                )
            })?;
        }
        let wire = ProblemIRV04Wire::deserialize(value).map_err(serde::de::Error::custom)?;
        Ok(wire.into())
    }
}

impl ProblemIRV04 {
    pub fn bootstrap_example() -> Self {
        let mut value = serde_json::to_value(ProblemIR::bootstrap_example())
            .expect("ProblemIR bootstrap must serialize");
        migrate_v0_3_problem_ir_to_v0_4(&mut value)
            .expect("ProblemIR bootstrap must migrate to the V04 wire model");
        serde_json::from_value(value).expect("migrated bootstrap must satisfy the V04 wire model")
    }

    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = crate::validate_physics_object_problem(self)
            .err()
            .unwrap_or_default();
        let study = self.study.legacy_validation_view();
        errors.extend(crate::validate_study_root_context_contracts(
            &study,
            &crate::StudyRootValidationContext {
                energy_terms: &self.energy_terms,
                materials: &self.materials,
                backend_policy: &self.backend_policy,
                validation_profile: &self.validation_profile,
                pbc: self.pbc.as_ref(),
                current_modules: &self.current_modules,
                spin_torque_modules: &self.spin_torque_modules,
                spin_transport_modules: &self.spin_transport_modules,
                legacy_current_density: self.current_density,
                physics_graph: self.physics_graph.as_ref(),
            },
        ));
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// The only mesh-policy source used by the typed V04 execution contract.
    /// Legacy runtime metadata is retained for migration provenance only.
    pub fn fem_mesh_policy(&self) -> Option<&crate::FemMeshPolicyIR> {
        self.mesh_semantics
            .as_ref()
            .and_then(|semantics| semantics.requested_policy.as_ref())
    }
}

fn required_string(value: &Value, pointer: &str) -> Result<String, String> {
    value
        .as_str()
        .map(str::to_string)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{pointer}: expected a non-empty string"))
}

fn array_at<'a>(
    root: &'a serde_json::Map<String, Value>,
    key: &str,
) -> Result<&'a Vec<Value>, String> {
    root.get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("/{key}: expected an array"))
}

fn object_at<'a>(
    value: &'a Value,
    pointer: &str,
) -> Result<&'a serde_json::Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("{pointer}: expected an object"))
}

fn object_id_for(legacy_name: &str) -> String {
    format!("obj_{legacy_name}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LegacyOwnerAliasEntry {
    Unique(String),
    Ambiguous(String, String),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct LegacyOwnerAliasTable {
    pub(crate) aliases: BTreeMap<String, LegacyOwnerAliasEntry>,
    pub(crate) canonical_object_ids: BTreeSet<String>,
    pub(crate) ferromagnet_object_ids: BTreeSet<String>,
}

impl LegacyOwnerAliasTable {
    pub(crate) fn insert_strict(
        &mut self,
        alias: &str,
        object_id: &str,
        pointer: &str,
    ) -> Result<(), String> {
        self.canonical_object_ids.insert(object_id.to_string());
        match self.aliases.get(alias) {
            Some(LegacyOwnerAliasEntry::Unique(existing)) if existing == object_id => Ok(()),
            Some(LegacyOwnerAliasEntry::Unique(existing)) => Err(format!(
                "{pointer}: ambiguous legacy object alias '{alias}' resolves to both '{existing}' and '{object_id}'"
            )),
            Some(LegacyOwnerAliasEntry::Ambiguous(first, second)) => Err(format!(
                "{pointer}: ambiguous legacy object alias '{alias}' resolves to both '{first}' and '{second}'"
            )),
            None => {
                self.aliases.insert(
                    alias.to_string(),
                    LegacyOwnerAliasEntry::Unique(object_id.to_string()),
                );
                Ok(())
            }
        }
    }

    pub(crate) fn insert_secondary(&mut self, alias: &str, object_id: &str) {
        self.canonical_object_ids.insert(object_id.to_string());
        match self.aliases.get(alias) {
            Some(LegacyOwnerAliasEntry::Unique(existing)) if existing == object_id => {}
            Some(LegacyOwnerAliasEntry::Unique(existing)) => {
                let first = existing.clone();
                self.aliases.insert(
                    alias.to_string(),
                    LegacyOwnerAliasEntry::Ambiguous(first, object_id.to_string()),
                );
            }
            Some(LegacyOwnerAliasEntry::Ambiguous(_, _)) => {}
            None => {
                self.aliases.insert(
                    alias.to_string(),
                    LegacyOwnerAliasEntry::Unique(object_id.to_string()),
                );
            }
        }
    }

    pub(crate) fn resolve<'a>(
        &'a self,
        legacy_owner: &str,
        pointer: &str,
    ) -> Result<&'a str, String> {
        match self.aliases.get(legacy_owner) {
            Some(LegacyOwnerAliasEntry::Unique(id)) => Ok(id.as_str()),
            Some(LegacyOwnerAliasEntry::Ambiguous(first, second)) => Err(format!(
                "{pointer}: ambiguous legacy object alias '{legacy_owner}' resolves to both '{first}' and '{second}'"
            )),
            None => Err(format!(
                "{pointer}: unresolved legacy object '{legacy_owner}'"
            )),
        }
    }

    pub(crate) fn to_unique_map(&self) -> BTreeMap<String, String> {
        self.aliases
            .iter()
            .filter_map(|(alias, entry)| match entry {
                LegacyOwnerAliasEntry::Unique(id) => Some((alias.clone(), id.clone())),
                LegacyOwnerAliasEntry::Ambiguous(_, _) => None,
            })
            .collect()
    }
}

/// Build the unified V03 legacy owner alias table shared identically by V03
/// validation (`validate-json`) and V03->V04 migration (`validate-json --migrate-v04`).
pub(crate) fn build_v03_owner_alias_table(
    problem: &crate::ProblemIR,
    errors: &mut Vec<String>,
) -> LegacyOwnerAliasTable {
    let mut table = LegacyOwnerAliasTable::default();
    let geometry_names: BTreeSet<&str> = problem
        .geometry
        .entries
        .iter()
        .map(|entry| entry.name())
        .collect();
    let mut region_geometry_map: BTreeMap<&str, &str> = BTreeMap::new();
    let mut regions_by_geometry: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for region in &problem.regions {
        region_geometry_map.insert(region.name.as_str(), region.geometry.as_str());
        regions_by_geometry
            .entry(region.geometry.as_str())
            .or_default()
            .push(region.name.as_str());
    }

    let mut claimed_geometry_ids: BTreeSet<&str> = BTreeSet::new();
    let mut seen_object_ids: BTreeSet<String> = BTreeSet::new();
    let mut seen_names: BTreeSet<String> = BTreeSet::new();

    for (index, magnet) in problem.magnets.iter().enumerate() {
        let object_id = magnet
            .object_id
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| object_id_for(&magnet.name));
        seen_object_ids.insert(object_id.clone());
        seen_names.insert(magnet.name.clone());
        table.ferromagnet_object_ids.insert(object_id.clone());
        if let Err(err) = table.insert_strict(&magnet.name, &object_id, &format!("magnets[{index}].name")) {
            errors.push(err);
        }
        if let Err(err) = table.insert_strict(&object_id, &object_id, &format!("magnets[{index}].object_id")) {
            errors.push(err);
        }
        table.insert_secondary(&magnet.region, &object_id);
        if let Some(&geom) = region_geometry_map.get(magnet.region.as_str()) {
            table.insert_secondary(geom, &object_id);
            claimed_geometry_ids.insert(geom);
        }
    }

    for (index, object) in problem.physics_objects.iter().enumerate() {
        if !geometry_names.contains(object.geometry_id.as_str()) {
            errors.push(format!(
                "physics_objects entry '{}' references unknown geometry '{}'",
                object.object_id, object.geometry_id
            ));
            continue;
        }
        if claimed_geometry_ids.contains(object.geometry_id.as_str()) {
            continue;
        }
        if !seen_object_ids.insert(object.object_id.clone()) {
            errors.push(format!(
                "physics_objects[{index}].object_id: duplicate object_id '{}'",
                object.object_id
            ));
            continue;
        }
        if !seen_names.insert(object.name.clone()) {
            errors.push(format!(
                "physics_objects[{index}].name: duplicate object name '{}'",
                object.name
            ));
            continue;
        }
        if let Err(err) = table.insert_strict(
            &object.object_id,
            &object.object_id,
            &format!("physics_objects[{index}].object_id"),
        ) {
            errors.push(err);
        }
        if let Err(err) = table.insert_strict(
            &object.name,
            &object.object_id,
            &format!("physics_objects[{index}].name"),
        ) {
            errors.push(err);
        }
        table.insert_secondary(&object.geometry_id, &object.object_id);
        if let Some(geom_regions) = regions_by_geometry.get(object.geometry_id.as_str()) {
            for &region_name in geom_regions {
                table.insert_secondary(region_name, &object.object_id);
            }
        }
        if matches!(object.object_type, PhysicsObjectTypeIR::Ferromagnet) {
            table.ferromagnet_object_ids.insert(object.object_id.clone());
        }
        claimed_geometry_ids.insert(object.geometry_id.as_str());
    }

    if let Some(objects) = problem
        .physics_graph
        .as_ref()
        .and_then(|graph| graph.get("objects"))
        .and_then(|value| value.as_array())
    {
        for (index, entry) in objects.iter().enumerate() {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let Some(geometry_id) = obj
                .get("geometry_id")
                .and_then(|value| value.as_str())
                .filter(|v| !v.trim().is_empty())
            else {
                continue;
            };
            if claimed_geometry_ids.contains(geometry_id) || !geometry_names.contains(geometry_id) {
                continue;
            }
            let Some(object_id) = obj
                .get("object_id")
                .and_then(|value| value.as_str())
                .filter(|v| !v.trim().is_empty())
            else {
                continue;
            };
            let name = obj
                .get("name")
                .and_then(|value| value.as_str())
                .filter(|v| !v.trim().is_empty())
                .unwrap_or(object_id);
            if !seen_object_ids.insert(object_id.to_string())
                || !seen_names.insert(name.to_string())
            {
                continue;
            }
            if let Err(err) = table.insert_strict(
                object_id,
                object_id,
                &format!("physics_graph.objects[{index}].object_id"),
            ) {
                errors.push(err);
            }
            if let Err(err) = table.insert_strict(
                name,
                object_id,
                &format!("physics_graph.objects[{index}].name"),
            ) {
                errors.push(err);
            }
            table.insert_secondary(geometry_id, object_id);
            if let Some(geom_regions) = regions_by_geometry.get(geometry_id) {
                for &region_name in geom_regions {
                    table.insert_secondary(region_name, object_id);
                }
            }
            if obj
                .get("type")
                .or_else(|| obj.get("object_type"))
                .or_else(|| obj.get("kind"))
                .and_then(|value| value.as_str())
                == Some("ferromagnet")
            {
                table.ferromagnet_object_ids.insert(object_id.to_string());
            }
            claimed_geometry_ids.insert(geometry_id);
        }
    }

    for entry in &problem.geometry.entries {
        let entry_name = entry.name();
        if claimed_geometry_ids.contains(entry_name) {
            continue;
        }
        let object_id = object_id_for(entry_name);
        if !seen_object_ids.insert(object_id.clone()) || !seen_names.insert(entry_name.to_string())
        {
            continue;
        }
        if let Err(err) = table.insert_strict(
            entry_name,
            &object_id,
            &format!("geometry.entries['{entry_name}']"),
        ) {
            errors.push(err);
        }
        if let Err(err) = table.insert_strict(
            &object_id,
            &object_id,
            &format!("geometry.entries['{entry_name}']"),
        ) {
            errors.push(err);
        }
        if let Some(geom_regions) = regions_by_geometry.get(entry_name) {
            for &region_name in geom_regions {
                table.insert_secondary(region_name, &object_id);
            }
        }
    }

    table
}

fn validate_v03_migration_metadata_versions(
    root: &serde_json::Map<String, Value>,
) -> Result<(), String> {
    let metadata = root
        .get("problem_meta")
        .and_then(Value::as_object)
        .ok_or_else(|| "/problem_meta: expected an object".to_string())?;
    for key in ["script_api_version", "serializer_version"] {
        match metadata.get(key) {
            Some(Value::String(version)) if version == "0.3.0" => {}
            Some(Value::String(version)) => {
                return Err(format!(
                    "/problem_meta/{key}: version '{version}' conflicts with ir_version '0.3.0'"
                ))
            }
            Some(_) => {
                return Err(format!(
                    "/problem_meta/{key}: expected version string '0.3.0'"
                ))
            }
            None => return Err(format!("/problem_meta/{key}: missing version '0.3.0'")),
        }
    }
    Ok(())
}

/// Migrate one 0.3 JSON document to the explicit 0.4 object wire model.
/// It is deliberately opt-in: direct ProblemIR deserialization still reads 0.3.
/// Failed migrations are atomic and leave the caller-owned document unchanged.
pub fn migrate_v0_3_problem_ir_to_v0_4(value: &mut Value) -> Result<(), String> {
    if value.get("ir_version").and_then(Value::as_str) == Some("0.3.0") {
        crate::reject_unversioned_spatial_representation(value)?;
    }
    let mut candidate = value.clone();
    migrate_v0_3_problem_ir_to_v0_4_in_place(&mut candidate)?;
    let _: ProblemIRV04 = serde_json::from_value(candidate.clone()).map_err(|error| {
        format!("/study: migrated document does not satisfy the typed V04 wire: {error}")
    })?;
    *value = candidate;
    Ok(())
}

fn migrate_v0_3_problem_ir_to_v0_4_in_place(value: &mut Value) -> Result<(), String> {
    let root = value
        .as_object_mut()
        .ok_or_else(|| "ProblemIR payload must be a JSON object".to_string())?;
    if root.get("ir_version").and_then(Value::as_str) != Some("0.3.0") {
        return Err("/ir_version: expected '0.3.0' for the 0.3 -> 0.4 migration".to_string());
    }
    validate_v03_migration_metadata_versions(root)?;

    let bootstrap = serde_json::to_value(ProblemIR::bootstrap_example())
        .expect("ProblemIR bootstrap must serialize");
    let study_was_present = root.contains_key("study");
    let bootstrap_study = bootstrap
        .get("study")
        .cloned()
        .ok_or_else(|| "ProblemIR bootstrap study must serialize".to_string())?;
    let mut migrated_study = root.get("study").cloned().unwrap_or(bootstrap_study);
    let study_object = migrated_study
        .as_object_mut()
        .ok_or_else(|| "/study: expected an object".to_string())?;
    let study_kind = required_string(
        study_object.get("kind").unwrap_or(&Value::Null),
        "/study/kind",
    )?;
    if !matches!(
        study_kind.as_str(),
        "time_evolution" | "relaxation" | "eigenmodes" | "frequency_response" | "hysteresis"
    ) {
        return Err(format!(
            "/study/kind: unsupported study kind '{study_kind}'"
        ));
    }
    let spectral_study = matches!(study_kind.as_str(), "eigenmodes" | "frequency_response");
    let magnetostatic_bc_presence =
        if spectral_study {
            match study_object.get("magnetostatic_bc") {
                None => {
                    study_object.insert(
                        "magnetostatic_bc".to_string(),
                        Value::String("open".to_string()),
                    );
                    "missing"
                }
                Some(Value::Null) => return Err(
                    "/study/magnetostatic_bc: explicit null is not a missing historical default"
                        .to_string(),
                ),
                Some(boundary_condition) => {
                    serde_json::from_value::<MagnetostaticBoundaryConditionIR>(
                        boundary_condition.clone(),
                    )
                    .map_err(|error| format!("/study/magnetostatic_bc: {error}"))?;
                    "explicit"
                }
            }
        } else {
            if study_object.contains_key("magnetostatic_bc") {
                return Err(format!(
                    "/study/magnetostatic_bc: field is not valid for {study_kind}"
                ));
            }
            "not_applicable"
        };
    study_object.insert(
        "spatial_representation".to_string(),
        serde_json::json!({ "kind": "full_3d" }),
    );
    let magnetostatic_bc_value = study_object.get("magnetostatic_bc").cloned();
    let spatial_migration_record = serde_json::json!({
        "schema_version": "fullmag.spatial-representation-migration.v1",
        "source_ir_version": "0.3.0",
        "target_ir_version": PROBLEM_IR_V04_VERSION,
        "study_presence": if study_was_present { "present" } else { "missing" },
        "study_source": if study_was_present { "historical_payload" } else { "historical_bootstrap" },
        "study_kind": study_kind,
        "spatial_representation_presence": "missing",
        "spatial_representation": "full_3d",
        "magnetostatic_bc_presence": magnetostatic_bc_presence,
        "magnetostatic_bc_provenance": if magnetostatic_bc_presence == "missing" {
            "defaulted_from_missing"
        } else if magnetostatic_bc_presence == "explicit" {
            "explicit"
        } else {
            "not_applicable"
        },
        "magnetostatic_bc_value": magnetostatic_bc_value,
    });

    let geometry_entries = root
        .get("geometry")
        .and_then(Value::as_object)
        .and_then(|geometry| geometry.get("entries"))
        .and_then(Value::as_array)
        .ok_or_else(|| "/geometry/entries: expected an array".to_string())?;
    let mut geometry_by_name = BTreeMap::new();
    for (index, entry) in geometry_entries.iter().enumerate() {
        let entry = object_at(entry, &format!("/geometry/entries/{index}"))?;
        let name = required_string(
            entry.get("name").unwrap_or(&Value::Null),
            &format!("/geometry/entries/{index}/name"),
        )?;
        if geometry_by_name.insert(name.clone(), index).is_some() {
            return Err(format!(
                "/geometry/entries/{index}/name: duplicate geometry name '{name}'"
            ));
        }
    }

    let regions = array_at(root, "regions")?;
    let mut region_geometry_by_name = BTreeMap::new();
    let mut regions_by_geometry: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (index, region) in regions.iter().enumerate() {
        let region = object_at(region, &format!("/regions/{index}"))?;
        let name = required_string(
            region.get("name").unwrap_or(&Value::Null),
            &format!("/regions/{index}/name"),
        )?;
        let geometry = required_string(
            region.get("geometry").unwrap_or(&Value::Null),
            &format!("/regions/{index}/geometry"),
        )?;
        if !geometry_by_name.contains_key(&geometry) {
            return Err(format!(
                "/regions/{index}/geometry: unresolved geometry '{geometry}'"
            ));
        }
        regions_by_geometry
            .entry(geometry.clone())
            .or_default()
            .push(name.clone());
        if region_geometry_by_name
            .insert(name.clone(), geometry)
            .is_some()
        {
            return Err(format!(
                "/regions/{index}/name: ambiguous legacy region '{name}'"
            ));
        }
    }

    let magnets = array_at(root, "magnets")?.clone();
    let mut objects = Vec::new();
    let mut material_assignments = Vec::new();
    let mut magnetization_modules = Vec::new();
    let mut alias_table = LegacyOwnerAliasTable::default();
    let mut magnetic_geometry_ids = BTreeSet::new();
    let mut seen_object_ids = BTreeSet::new();
    let mut seen_names = BTreeSet::new();

    for (index, magnet) in magnets.iter().enumerate() {
        let magnet = object_at(magnet, &format!("/magnets/{index}"))?;
        let name = required_string(
            magnet.get("name").unwrap_or(&Value::Null),
            &format!("/magnets/{index}/name"),
        )?;
        let region = required_string(
            magnet.get("region").unwrap_or(&Value::Null),
            &format!("/magnets/{index}/region"),
        )?;
        let material = required_string(
            magnet.get("material").unwrap_or(&Value::Null),
            &format!("/magnets/{index}/material"),
        )?;
        let geometry_id = region_geometry_by_name.get(&region).ok_or_else(|| {
            format!("/magnets/{index}/region: unresolved legacy region '{region}'")
        })?;
        if !geometry_by_name.contains_key(geometry_id) {
            return Err(format!(
                "/regions: geometry '{geometry_id}' referenced by /magnets/{index}/region does not exist"
            ));
        }
        let object_id = magnet
            .get("object_id")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| object_id_for(&name));
        if !seen_object_ids.insert(object_id.clone()) {
            return Err(format!(
                "/magnets/{index}/name: duplicate migrated object_id '{object_id}'"
            ));
        }
        if !seen_names.insert(name.clone()) {
            return Err(format!(
                "/magnets/{index}/name: duplicate migrated object name '{name}'"
            ));
        }
        alias_table.insert_strict(&name, &object_id, &format!("/magnets/{index}/name"))?;
        alias_table.insert_strict(
            &object_id,
            &object_id,
            &format!("/magnets/{index}/object_id"),
        )?;
        alias_table.insert_secondary(&region, &object_id);
        alias_table.insert_secondary(geometry_id, &object_id);
        alias_table.ferromagnet_object_ids.insert(object_id.clone());
        magnetic_geometry_ids.insert(geometry_id.clone());

        let assignment_id = format!("assignment_{object_id}");
        let module_id = format!("magnetization_{object_id}");
        let initial_magnetization =
            magnet
                .get("initial_magnetization")
                .cloned()
                .ok_or_else(|| {
                    format!("/magnets/{index}/initial_magnetization: missing required legacy value")
                })?;
        let initial_magnetization = serde_json::from_value(initial_magnetization)
            .map_err(|error| format!("/magnets/{index}/initial_magnetization: {error}"))?;
        let absorbing_boundary = magnet
            .get("absorbing_boundary")
            .filter(|value| !value.is_null())
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| format!("/magnets/{index}/absorbing_boundary: {error}"))?;

        let target = RegionRefIR {
            object_id: object_id.clone(),
            region_id: None,
        };
        let mut object = PhysicsObjectIR::new(
            object_id.clone(),
            name,
            PhysicsObjectTypeIR::Ferromagnet,
            geometry_id.clone(),
        );
        object.material_assignment_ids.push(assignment_id.clone());
        objects.push(object);
        material_assignments.push(ObjectMaterialAssignmentIR::new(
            assignment_id,
            target.clone(),
            material.clone(),
        ));
        let mut module =
            MagnetizationModuleIR::new(module_id, target, material, initial_magnetization);
        module.absorbing_boundary = absorbing_boundary;
        magnetization_modules.push(module);
    }

    let mut claimed_geometry_ids = magnetic_geometry_ids.clone();

    let legacy_physics_objects = root.get("physics_objects").cloned();
    let graph_fallback_objects = root
        .get("physics_graph")
        .and_then(Value::as_object)
        .and_then(|graph| graph.get("objects"))
        .and_then(Value::as_array)
        .cloned();
    let mut explicit_non_magnetic_sources: Vec<(String, Vec<Value>)> = Vec::new();
    if let Some(value) = legacy_physics_objects {
        let entries = value
            .as_array()
            .ok_or_else(|| "/physics_objects: expected an array".to_string())?
            .clone();
        explicit_non_magnetic_sources.push(("/physics_objects".to_string(), entries));
    }
    if let Some(entries) = graph_fallback_objects {
        explicit_non_magnetic_sources.push(("/physics_graph/objects".to_string(), entries));
    }
    for (source_prefix, entries) in explicit_non_magnetic_sources {
        for (index, entry) in entries.iter().enumerate() {
            let entry = object_at(entry, &format!("{source_prefix}/{index}"))?;
            let object_id = required_string(
                entry.get("object_id").unwrap_or(&Value::Null),
                &format!("{source_prefix}/{index}/object_id"),
            )?;
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| object_id.clone());
            let geometry_id = match entry.get("geometry_id") {
                Some(val) if !val.is_null() => {
                    required_string(val, &format!("{source_prefix}/{index}/geometry_id"))?
                }
                _ => {
                    if source_prefix == "/physics_graph/objects" {
                        continue;
                    }
                    return Err(format!(
                        "{source_prefix}/{index}/geometry_id: missing required string"
                    ));
                }
            };
            if claimed_geometry_ids.contains(&geometry_id) {
                continue;
            }
            if !geometry_by_name.contains_key(&geometry_id) {
                return Err(format!(
                    "{source_prefix}/{index}/geometry_id: unresolved geometry '{geometry_id}'"
                ));
            }
            if !seen_object_ids.insert(object_id.clone()) {
                return Err(format!(
                    "{source_prefix}/{index}/object_id: duplicate migrated object_id '{object_id}'"
                ));
            }
            if !seen_names.insert(name.clone()) {
                return Err(format!(
                    "{source_prefix}/{index}/name: duplicate migrated object name '{name}'"
                ));
            }
            let object_type = match entry
                .get("type")
                .or_else(|| entry.get("object_type"))
                .or_else(|| entry.get("kind"))
                .and_then(Value::as_str)
            {
                Some("antenna") => PhysicsObjectTypeIR::Antenna,
                Some("solid") => PhysicsObjectTypeIR::Solid,
                Some("ferromagnet") => PhysicsObjectTypeIR::Ferromagnet,
                Some("conductor") => PhysicsObjectTypeIR::Conductor,
                Some("electrode") => PhysicsObjectTypeIR::Electrode,
                Some("geometry") | None => PhysicsObjectTypeIR::Geometry,
                Some(other) => {
                    serde_json::from_value::<PhysicsObjectTypeIR>(Value::String(other.to_string()))
                        .map_err(|error| {
                            format!("{source_prefix}/{index}/object_type: {error}")
                        })?
                }
            };
            let alias_pointer = format!("{source_prefix}/{index}/object_id");
            alias_table.insert_strict(&object_id, &object_id, &alias_pointer)?;
            alias_table.insert_strict(&name, &object_id, &format!("{source_prefix}/{index}/name"))?;
            alias_table.insert_secondary(&geometry_id, &object_id);
            if let Some(geom_regions) = regions_by_geometry.get(&geometry_id) {
                for region_name in geom_regions {
                    alias_table.insert_secondary(region_name, &object_id);
                }
            }
            if matches!(object_type, PhysicsObjectTypeIR::Ferromagnet) {
                alias_table.ferromagnet_object_ids.insert(object_id.clone());
            }
            claimed_geometry_ids.insert(geometry_id.clone());
            objects.push(PhysicsObjectIR::new(
                object_id,
                name,
                object_type,
                geometry_id,
            ));
        }
    }

    for (name, index) in &geometry_by_name {
        if claimed_geometry_ids.contains(name) {
            continue;
        }
        let object_id = object_id_for(name);
        if !seen_object_ids.insert(object_id.clone()) {
            return Err(format!(
                "/geometry/entries/{index}/name: duplicate migrated object_id '{object_id}'"
            ));
        }
        if !seen_names.insert(name.clone()) {
            return Err(format!(
                "/geometry/entries/{index}/name: duplicate migrated object name '{name}'"
            ));
        }
        let hint = geometry_entries[*index]
            .get("legacy_object_type")
            .or_else(|| geometry_entries[*index].get("role"))
            .and_then(Value::as_str);
        let object_type = match hint {
            Some("antenna") => PhysicsObjectTypeIR::Antenna,
            Some("solid") => PhysicsObjectTypeIR::Solid,
            _ => PhysicsObjectTypeIR::Geometry,
        };
        let alias_pointer = format!("/geometry/entries/{index}/name");
        alias_table.insert_strict(name, &object_id, &alias_pointer)?;
        alias_table.insert_strict(&object_id, &object_id, &alias_pointer)?;
        if let Some(geom_regions) = regions_by_geometry.get(name) {
            for region_name in geom_regions {
                alias_table.insert_secondary(region_name, &object_id);
            }
        }
        objects.push(PhysicsObjectIR::new(
            object_id,
            name.clone(),
            object_type,
            name.clone(),
        ));
    }
    let object_id_by_legacy_name = alias_table.to_unique_map();

    if let Some(object_regions) = root.get_mut("object_regions") {
        let object_regions = object_regions
            .as_array_mut()
            .ok_or_else(|| "/object_regions: expected an array".to_string())?;
        for (index, object_region) in object_regions.iter_mut().enumerate() {
            let object_region = object_region
                .as_object_mut()
                .ok_or_else(|| format!("/object_regions/{index}: expected an object"))?;
            let owner_pointer = format!("/object_regions/{index}/owner_object");
            let legacy_owner = required_string(
                object_region.get("owner_object").unwrap_or(&Value::Null),
                &owner_pointer,
            )?;
            let object_id = alias_table.resolve(&legacy_owner, &owner_pointer)?;
            object_region.insert(
                "owner_object".to_string(),
                Value::String(object_id.to_string()),
            );
        }
    }

    let legacy_interfaces = root
        .remove("interfaces")
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let mut interfaces = Vec::new();
    for (index, interface) in legacy_interfaces
        .as_array()
        .ok_or_else(|| "/interfaces: expected an array".to_string())?
        .iter()
        .enumerate()
    {
        let mut interface = object_at(interface, &format!("/interfaces/{index}"))?.clone();
        for side in ["side_a", "side_b"] {
            let side_value = interface
                .get_mut(side)
                .ok_or_else(|| format!("/interfaces/{index}/{side}: missing surface reference"))?;
            let side_object = side_value
                .as_object_mut()
                .ok_or_else(|| format!("/interfaces/{index}/{side}: expected an object"))?;
            let side_pointer = format!("/interfaces/{index}/{side}/object_id");
            let legacy_owner = required_string(
                side_object.get("object_id").unwrap_or(&Value::Null),
                &side_pointer,
            )?;
            let object_id = alias_table.resolve(&legacy_owner, &side_pointer)?;
            side_object.insert(
                "object_id".to_string(),
                Value::String(object_id.to_string()),
            );
        }
        interfaces.push(
            serde_json::from_value::<PhysicsInterfaceIR>(Value::Object(interface))
                .map_err(|error| format!("/interfaces/{index}: {error}"))?,
        );
    }

    if let Some(assignments) = root
        .get_mut("material_parameter_fields")
        .and_then(Value::as_array_mut)
    {
        for (index, assignment) in assignments.iter_mut().enumerate() {
            let assignment = assignment
                .as_object_mut()
                .ok_or_else(|| format!("/material_parameter_fields/{index}: expected an object"))?;
            let owner_pointer = format!("/material_parameter_fields/{index}/owner_object");
            let legacy_owner = required_string(
                assignment.get("owner_object").unwrap_or(&Value::Null),
                &owner_pointer,
            )?;
            let object_id = alias_table.resolve(&legacy_owner, &owner_pointer)?;
            assignment.insert(
                "owner_object".to_string(),
                Value::String(object_id.to_string()),
            );
        }
    }
    if let Some(boundary_conditions) = root
        .get_mut("surface_boundary_conditions")
        .and_then(Value::as_array_mut)
    {
        for (index, boundary_condition) in boundary_conditions.iter_mut().enumerate() {
            let boundary_condition = boundary_condition.as_object_mut().ok_or_else(|| {
                format!("/surface_boundary_conditions/{index}: expected an object")
            })?;
            let surface = boundary_condition
                .get_mut("surface")
                .and_then(Value::as_object_mut)
                .ok_or_else(|| {
                    format!("/surface_boundary_conditions/{index}/surface: expected an object")
                })?;
            let owner_pointer = format!("/surface_boundary_conditions/{index}/surface/object_id");
            let legacy_owner = required_string(
                surface.get("object_id").unwrap_or(&Value::Null),
                &owner_pointer,
            )?;
            let object_id = alias_table.resolve(&legacy_owner, &owner_pointer)?;
            surface.insert(
                "object_id".to_string(),
                Value::String(object_id.to_string()),
            );
        }
    }
    for key in [
        "elasticity_modules",
        "magnetoelastic_modules",
        "piezoelectric_modules",
        "acoustic_drives",
    ] {
        if let Some(entries_value) = root.get_mut(key) {
            let entries = entries_value
                .as_array_mut()
                .ok_or_else(|| format!("/{key}: expected an array"))?;
            for (index, entry) in entries.iter_mut().enumerate() {
                let entry = entry
                    .as_object_mut()
                    .ok_or_else(|| format!("/{key}/{index}: expected an object"))?;
                let owner_pointer = format!("/{key}/{index}/object_id");
                let legacy_owner = required_string(
                    entry.get("object_id").unwrap_or(&Value::Null),
                    &owner_pointer,
                )?;
                let object_id = match alias_table.aliases.get(&legacy_owner) {
                    Some(LegacyOwnerAliasEntry::Unique(id)) => id.as_str(),
                    Some(LegacyOwnerAliasEntry::Ambiguous(first, second)) => {
                        return Err(format!(
                            "{owner_pointer}: ambiguous legacy object alias '{legacy_owner}' resolves to both '{first}' and '{second}'"
                        ));
                    }
                    None => {
                        return Err(format!(
                            "{owner_pointer}: unresolved legacy object '{legacy_owner}'"
                        ));
                    }
                };
                entry.insert("object_id".to_string(), Value::String(object_id.to_string()));
            }
        }
    }
    if let Some(bcs_value) = root.get_mut("mechanical_bcs") {
        let bcs = bcs_value
            .as_array_mut()
            .ok_or_else(|| "/mechanical_bcs: expected an array".to_string())?;
        for (index, bc_value) in bcs.iter_mut().enumerate() {
            let bc = bc_value
                .as_object_mut()
                .ok_or_else(|| format!("/mechanical_bcs/{index}: expected an object"))?;
            if let Some(surface) = bc.get("surface").and_then(Value::as_str).map(str::to_string) {
                if let Some((owner_prefix, face_suffix)) = surface.split_once(':') {
                    if !owner_prefix.trim().is_empty() && !face_suffix.trim().is_empty() {
                        let canonical = alias_table.resolve(
                            owner_prefix,
                            &format!("/mechanical_bcs/{index}/surface"),
                        )?;
                        bc.insert(
                            "surface".to_string(),
                            Value::String(format!("{canonical}:{face_suffix}")),
                        );
                    }
                }
            }
            if let Some(faces) = bc.get_mut("faces").and_then(Value::as_array_mut) {
                for (face_idx, face_val) in faces.iter_mut().enumerate() {
                    if let Some(face_str) = face_val.as_str().map(str::to_string) {
                        if let Some((owner_prefix, face_suffix)) = face_str.split_once(':') {
                            if !owner_prefix.trim().is_empty() && !face_suffix.trim().is_empty() {
                                let canonical = alias_table.resolve(
                                    owner_prefix,
                                    &format!("/mechanical_bcs/{index}/faces/{face_idx}"),
                                )?;
                                *face_val = Value::String(format!("{canonical}:{face_suffix}"));
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(ebcs_value) = root.get_mut("electric_bcs") {
        let ebcs = ebcs_value
            .as_array_mut()
            .ok_or_else(|| "/electric_bcs: expected an array".to_string())?;
        for (index, bc_value) in ebcs.iter_mut().enumerate() {
            let bc = bc_value
                .as_object_mut()
                .ok_or_else(|| format!("/electric_bcs/{index}: expected an object"))?;
            if let Some(owner) = bc
                .get("object_id")
                .and_then(Value::as_str)
                .map(str::to_string)
            {
                let canonical = alias_table
                    .resolve(&owner, &format!("/electric_bcs/{index}/object_id"))?;
                bc.insert("object_id".to_string(), Value::String(canonical.to_string()));
            }
            if let Some(surface) = bc.get("surface").and_then(Value::as_str).map(str::to_string) {
                if let Some((owner_prefix, face_suffix)) = surface.split_once(':') {
                    if !owner_prefix.trim().is_empty() && !face_suffix.trim().is_empty() {
                        let canonical = alias_table.resolve(
                            owner_prefix,
                            &format!("/electric_bcs/{index}/surface"),
                        )?;
                        bc.insert(
                            "surface".to_string(),
                            Value::String(format!("{canonical}:{face_suffix}")),
                        );
                    }
                }
            }
        }
    }

    if let Some(ifaces_value) = root.get_mut("mechanical_interfaces") {
        let ifaces = ifaces_value
            .as_array_mut()
            .ok_or_else(|| "/mechanical_interfaces: expected an array".to_string())?;
        for (index, iface_value) in ifaces.iter_mut().enumerate() {
            let iface = iface_value
                .as_object_mut()
                .ok_or_else(|| format!("/mechanical_interfaces/{index}: expected an object"))?;
            for field in ["object_a", "object_b"] {
                let owner_pointer = format!("/mechanical_interfaces/{index}/{field}");
                let legacy_owner = required_string(
                    iface.get(field).unwrap_or(&Value::Null),
                    &owner_pointer,
                )?;
                let object_id = alias_table.resolve(&legacy_owner, &owner_pointer)?;
                iface.insert(field.to_string(), Value::String(object_id.to_string()));
            }
        }
    }

    root.remove("magnets");
    root.remove("physics_objects");
    root.insert("study".to_string(), migrated_study);
    root.insert(
        "ir_version".to_string(),
        Value::String(PROBLEM_IR_V04_VERSION.to_string()),
    );
    for key in [
        "energy_terms",
        "study",
        "backend_policy",
        "validation_profile",
    ] {
        if !root.contains_key(key) {
            root.insert(key.to_string(), bootstrap[key].clone());
        }
    }
    if let Some(meta) = root.get_mut("problem_meta").and_then(Value::as_object_mut) {
        meta.entry("description".to_string()).or_insert(Value::Null);
        meta.entry("script_language".to_string())
            .or_insert_with(|| Value::String("python".to_string()));
        meta.entry("script_source".to_string())
            .or_insert(Value::Null);
        meta.entry("entrypoint_kind".to_string())
            .or_insert_with(|| Value::String("build".to_string()));
        meta.entry("source_hash".to_string()).or_insert(Value::Null);
        meta.entry("runtime_metadata".to_string())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        meta.entry("backend_revision".to_string())
            .or_insert(Value::Null);
        meta.entry("seeds".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        for key in ["script_api_version", "serializer_version"] {
            if meta.get(key).and_then(Value::as_str) == Some("0.3.0") {
                meta.insert(
                    key.to_string(),
                    Value::String(PROBLEM_IR_V04_VERSION.to_string()),
                );
            }
        }
    }
    let runtime_metadata = root
        .get_mut("problem_meta")
        .and_then(Value::as_object_mut)
        .and_then(|meta| meta.get_mut("runtime_metadata"))
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "/problem_meta/runtime_metadata: expected an object".to_string())?;
    match runtime_metadata.get("spatial_representation_migration") {
        Some(existing) if existing == &spatial_migration_record => {}
        Some(_) => {
            return Err(
                "/problem_meta/runtime_metadata/spatial_representation_migration: conflicting preexisting record"
                    .to_string(),
            )
        }
        None => {
            runtime_metadata.insert(
                "spatial_representation_migration".to_string(),
                spatial_migration_record,
            );
        }
    }
    root.insert(
        "objects".to_string(),
        serde_json::to_value(objects).expect("object IR serializes"),
    );
    root.insert(
        "material_assignments".to_string(),
        serde_json::to_value(material_assignments).expect("assignment IR serializes"),
    );
    root.insert(
        "interfaces".to_string(),
        serde_json::to_value(interfaces).expect("interface IR serializes"),
    );
    root.insert(
        "magnetization_modules".to_string(),
        serde_json::to_value(magnetization_modules).expect("magnetization module IR serializes"),
    );
    root.entry("selections".to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    root.entry("magnetization_constraints".to_string())
        .or_insert_with(|| Value::Array(Vec::new()));

    if let Some(mesh_semantics) = root.get("mesh_semantics") {
        let mesh_semantics = mesh_semantics
            .as_object()
            .ok_or_else(|| "/mesh_semantics: expected an object".to_string())?;
        if mesh_semantics.contains_key("requested_policy") {
            return Err(
                "/mesh_semantics/requested_policy: V03 input must not contain typed V04 policy"
                    .to_string(),
            );
        }
    }

    let legacy_mesh_workflow = root
        .get("problem_meta")
        .and_then(Value::as_object)
        .and_then(|meta| meta.get("runtime_metadata"))
        .and_then(Value::as_object)
        .and_then(|metadata| metadata.get("mesh_workflow"))
        .cloned();
    let legacy_study_universe = root
        .get("problem_meta")
        .and_then(Value::as_object)
        .and_then(|meta| meta.get("runtime_metadata"))
        .and_then(Value::as_object)
        .and_then(|metadata| metadata.get("study_universe"))
        .cloned();
    if legacy_mesh_workflow.is_some() || legacy_study_universe.is_some() {
        let workflow = legacy_mesh_workflow
            .clone()
            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
        if let Some(requested_policy) = crate::FemMeshPolicyIR::from_legacy_mesh_workflow(
            &workflow,
            legacy_study_universe.as_ref(),
            &object_id_by_legacy_name,
        )? {
            let policy_fingerprint = requested_policy.policy_fingerprint().map_err(|error| {
                error
                    .with_pointer_prefix("/mesh_semantics/requested_policy")
                    .to_string()
            })?;
            let source_payload = serde_json::json!({
                "mesh_workflow": legacy_mesh_workflow.clone(),
                "study_universe": legacy_study_universe.clone(),
            });
            let mut source_hasher = Sha256::new();
            source_hasher.update(b"fullmag.fem_mesh_policy_migration_source.v1\0");
            source_hasher.update(
                serde_json::to_vec(&source_payload)
                    .expect("legacy mesh-policy migration source serializes"),
            );
            let source_fingerprint = format!("sha256:{:x}", source_hasher.finalize());
            let mesh_semantics = root
                .entry("mesh_semantics".to_string())
                .or_insert_with(|| Value::Object(serde_json::Map::new()))
                .as_object_mut()
                .ok_or_else(|| "/mesh_semantics: expected an object".to_string())?;
            mesh_semantics.insert(
                "requested_policy".to_string(),
                serde_json::to_value(requested_policy)
                    .expect("validated FEM mesh policy serializes"),
            );
            let runtime_metadata = root
                .get_mut("problem_meta")
                .and_then(Value::as_object_mut)
                .and_then(|meta| meta.get_mut("runtime_metadata"))
                .and_then(Value::as_object_mut)
                .ok_or_else(|| "/problem_meta/runtime_metadata: expected an object".to_string())?;
            let mut source_paths = Vec::new();
            if legacy_mesh_workflow.is_some() {
                source_paths.push("/problem_meta/runtime_metadata/mesh_workflow");
            }
            if legacy_study_universe.is_some() {
                source_paths.push("/problem_meta/runtime_metadata/study_universe");
            }
            runtime_metadata.insert(
                "mesh_policy_migration".to_string(),
                serde_json::json!({
                    "schema_version": "fem_mesh_policy_migration.v1",
                    "source_ir_version": "0.3.0",
                    "source_path": source_paths[0],
                    "source_paths": source_paths,
                    "source_snapshot": source_payload,
                    "source_fingerprint": source_fingerprint,
                    "resolver_version": "fem_mesh_policy_v03_adapter.v1",
                    "requested_policy_fingerprint": policy_fingerprint,
                }),
            );
        }
    }
    crate::normalize_frozen_membership_defaults_in_problem_value(value)?;
    Ok(())
}
