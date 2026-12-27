use serde::{de::Error as DeError, Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

mod absorbing_boundary;
pub use absorbing_boundary::{
    validate_absorbing_boundary, validate_absorbing_boundary_config,
    validate_elastic_absorbing_boundary_layer, AbsorbingBoundaryCoordinate,
    ResolvedAbsorbingBoundaryProfile,
};
mod time_expression;
pub use time_expression::TimeExpressionIR;

pub mod antenna;
pub mod bb_pipeline;
pub mod antenna_current_source;
pub mod antenna_source_preparation;
pub mod constraint;
pub mod compute_resources;
pub mod eigen_contract;
pub mod execution;
pub mod parallel_execution;
pub mod execution_profile;

pub mod execution_profile_materialization;
pub mod field_drive_validation;
pub mod frequency_response_contract;
pub mod hysteresis_supervisor;
pub mod mask_field_drive;
pub mod mechanics;
pub mod mesh_assets;
pub mod mesh_hints;
pub mod mesh_policy;
mod quadratic_geometry;
pub use quadratic_geometry::QuadraticGeometryIR;
pub mod mixed_certificate;
pub mod mixed_certificate_v2;
pub mod mixed_certificate_v3;
pub mod native_indexed_geometry;
pub mod model;
mod cad_selection;
pub use cad_selection::validate_cad_local_rule;
mod woodpile;
pub use woodpile::{WoodpileModeIR, WoodpileSpecIR};
mod iec_map;
pub use iec_map::{validate_iec_samples, IecSampleIR, IecThicknessMapIR, ResolvedIecMapIR};
mod iec_table;
pub use iec_table::{IecTableIR, IecTablePointIR, ResolvedIecTableIR};
pub mod mtj;
pub use mtj::{
    AxialCapSelectorIR, BoxFaceSelectorIR, ExchangeBiasAfModelIR, ExchangeBiasInterfaceIR,
    ExternalCircuitIR, ExternalCircuitTopologyIR, InterfacialAnisotropyIR,
    InterlayerExchangeCouplingIR, MultilayerAxisIR, ResolvedFdmExchangeBiasIR,
    ResolvedFdmInterfacialAnisotropyIR, ResolvedFdmInterlayerCouplingIR,
    ResolvedFemExchangeBiasIR, ResolvedFemInterfacialAnisotropyIR, ResolvedFemInterlayerCouplingIR,
    ResolvedFemMtjInterfacesIR, ResolvedFemMtjTransportIR, ResolvedFemTunnelBarrierIR,
    SurfaceSelectorIR, TunnelBarrierFormulationIR,
    TunnelBarrierInterfaceIR, TunnelBreakdownPolicyIR, TunnelRefreshModeIR,
    VoronoiAxisDistributionIR, VoronoiParameterFieldIR, VoronoiRealizationProvenanceIR,
    MTJ_SCHEMA_VERSION,
};
pub mod output_storage;
pub mod object_binding;
pub mod parametric_tracking;
pub mod physics_object;
pub mod plan;
mod fdm_plane_stress;
pub use fdm_plane_stress::{fdm_surface_face_code, FdmThomsenProfile};
pub mod planar_monitor;
pub mod texture_monitor;
pub mod project_output_policy;
pub mod quantities;
pub mod selection;
pub mod spectral_stability;
pub mod spectral_validation;
pub mod spin_transport;
pub mod transport_identity;
pub mod antenna_lead_preparation;
pub mod study;
mod static_field_probe;
pub use static_field_probe::{StaticFieldProbeIR, StaticFieldQuantityIR, STATIC_FIELD_PROBE_KEY};
pub mod study_v04;
mod v04_material_wire;
mod v04_spectral_wire;
pub mod waveguide_frame;
pub mod waveguide_mesh;
pub mod waveguide_mesh_contours;
pub mod waveguide_mesh_elements;
pub mod waveguide_mesh_embedding;
pub mod waveguide_mesh_incidence;
pub(crate) mod waveguide_mesh_bindings;
pub(crate) mod waveguide_mesh_dirichlet;
pub(crate) mod waveguide_mesh_world;
#[cfg(test)]
pub(crate) mod waveguide_mesh_identity;
mod floating_point_guard;
mod validation;
pub use antenna::*;
pub use antenna_current_source::*;
pub use antenna_source_preparation::*;
pub use constraint::*;
pub use compute_resources::*;
pub use eigen_contract::*;
pub use execution::*;
pub use parallel_execution::*;
pub use execution_profile::*;

pub use execution_profile_materialization::{
    materialize_execution_request, materialize_referenced_execution,
    validate_execution_materialization,
};
pub use field_drive_validation::*;
pub use frequency_response_contract::*;
pub use hysteresis_supervisor::*;
pub use mask_field_drive::*;
pub use mechanics::*;
pub use mesh_assets::*;
pub use mesh_hints::*;
pub use mesh_policy::*;
pub use mixed_certificate::*;
pub use mixed_certificate_v2::{
    mixed_v2_body_material_field_digest, mixed_v2_node_order_digest,
};
pub use mixed_certificate_v3::{
    cell_volume, mixed_v3_body_material_field_digest, mixed_v3_body_material_values_are_valid,
    mixed_v3_certificate_digest, mixed_v3_deterministic_inputs, mixed_v3_element_order_digest,
    mixed_v3_interface_marker_digest, mixed_v3_node_order_digest,
    mixed_v3_scalar_tie_pairs_digest, validate_mixed_layer_topology_certificate_v3_against_mesh,
    BodyMaterialFieldV3IR, BodyPairContactV3IR, ExactSweepEvidenceV3IR, InterfaceFacetPairV3IR,
    InterfaceMarkerV3IR, InterfaceSingleFacetV3IR, MagneticRegionV3IR,
    MixedLayerTopologyCertificateV3IR, SpacerRegionV3IR, MIXED_CERTIFICATE_V3_SCHEMA_VERSION,
    MIXED_V3_GMSH_VERSION, MIXED_V3_QUALITY_METRIC, MIXED_V3_SCALED_JACOBIAN_P05_MIN,
    MIXED_V3_STRATEGY_BODY_ONLY, MIXED_V3_STRATEGY_SHARED_AIRBOX,
};
pub use model::*;
pub use output_storage::*;
pub use object_binding::*;
pub use parametric_tracking::{
    AdaptiveBisectionPolicyIR, ModalFieldRetentionKind, ModalFieldRetentionPolicy,
    ParametricModeTrackingIR, ParametricModeTrackingMethodIR, PlaquetteHolonomyWarningIR,
    PortCarryRule, SweepInitialStateSeed, SweepInvalidationScope, SweepStatePolicy,
    SwitchingBoundaryMarkerIR, TrackedParametricPointIR, TrackedParametricSheets2DIR,
    TrackedParametricSummary1DIR,
};
pub use physics_object::*;
pub use plan::*;
pub use planar_monitor::*;
pub use texture_monitor::*;
pub use project_output_policy::configure_project_autosave_policy;
pub use quantities::{
    field_to_quantity_output, scalar_to_quantity_output, OutputSinkIR, QuantityOutputIR,
};
pub use selection::*;
pub use spectral_validation::BlochWavevectorIR;
pub use spin_transport::*;
pub use antenna_lead_preparation::*;
pub use spectral_stability::*;
pub use study::*;
pub use study_v04::*;
pub use waveguide_frame::{
    validate_waveguide_frame, CanonicalWaveguideFrameIR, ValidatedWaveguideFrameIR,
    WaveguideFrameIR, WaveguideFrameValidationError, WaveguideSignedKIR,
    WAVEGUIDE_GEOMETRY_TOLERANCE,
};
use validation::*;
pub use validation::{
    validate_v22_mechanics_extensions, validate_v2_mechanics_components,
    validate_v2_piezoelectric_components,
};

pub const IR_VERSION: &str = "0.3.0";
pub const CURRENT_IR_VERSION: &str = IR_VERSION;
pub const PREVIOUS_PUBLIC_IR_VERSION: &str = "0.2.0";
pub const LEGACY_PUBLIC_IR_VERSION: &str = "0.1.0";
pub const SUPPORTED_READ_IR_VERSIONS: &[&str] = &[CURRENT_IR_VERSION, PREVIOUS_PUBLIC_IR_VERSION];

/// Canonical quantity produced by the eigen spectrum output.
pub const CANONICAL_EIGEN_SPECTRUM_QUANTITY: &str = "eigenfrequency";

/// Whether an eigen spectrum quantity uses the supported canonical name.
pub fn is_supported_eigen_spectrum_quantity(quantity: &str) -> bool {
    quantity.trim() == CANONICAL_EIGEN_SPECTRUM_QUANTITY
}
/// Canonical scalar spin-susceptibility adapter for the non-magnetic transient
/// reduction.  Other strings are not enough to establish the DOS convention
/// and therefore remain unsupported until a tensor/charge-spin contract exists.
pub const DOS_ISOTROPIC_NONMAGNETIC_CAPACITANCE_FORMULA: &str =
    "dos_isotropic_nonmagnetic.fullmag.v1";
/// Elementary charge used by the canonical DOS-to-spin-capacitance adapter.
pub const ELEMENTARY_CHARGE_C: f64 = 1.602_176_634e-19;

/// Convert a per-spin density of states `N_0 [J^-1 m^-3]` into the scalar
/// spin capacitance `C_s=e^2 N_0 [A s V^-1 m^-3]` used by the non-magnetic
/// transient reduction.
pub fn spin_capacitance_from_density_of_states(density_of_states_per_spin_j_inv_m3: f64) -> f64 {
    ELEMENTARY_CHARGE_C * ELEMENTARY_CHARGE_C * density_of_states_per_spin_j_inv_m3
}
const MU0_H_PER_M: f64 = 4.0 * std::f64::consts::PI * 1.0e-7;

fn validate_sampling_period_policy(
    path: &str,
    policy: &SamplingPeriodPolicyIR,
    errors: &mut Vec<String>,
) {
    match policy {
        SamplingPeriodPolicyIR::AutoSincCutoff {
            nyquist_guard_factor,
        } => {
            if *nyquist_guard_factor != AUTO_SINC_NYQUIST_GUARD_FACTOR {
                errors.push(format!(
                    "{path}.nyquist_guard_factor must be exactly {AUTO_SINC_NYQUIST_GUARD_FACTOR}"
                ));
            }
        }
    }
}

pub fn is_supported_ir_version_for_read(version: &str) -> bool {
    let normalized = version.trim();
    !normalized.is_empty() && SUPPORTED_READ_IR_VERSIONS.contains(&normalized)
}

pub fn requires_ir_migration(version: &str) -> bool {
    let normalized = version.trim();
    is_supported_ir_version_for_read(normalized) && normalized != CURRENT_IR_VERSION
}

fn migrate_legacy_cylinder_axes(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if object.get("kind").and_then(Value::as_str) == Some("cylinder")
                && !object.contains_key("axis")
            {
                object.insert("axis".to_string(), serde_json::json!([0.0, 0.0, 1.0]));
            }
            for child in object.values_mut() {
                migrate_legacy_cylinder_axes(child);
            }
        }
        Value::Array(values) => {
            for child in values {
                migrate_legacy_cylinder_axes(child);
            }
        }
        _ => {}
    }
}

fn problem_ir_version(value: &Value) -> Result<&str, String> {
    value
        .as_object()
        .ok_or_else(|| "ProblemIR payload must be a JSON object".to_string())?
        .get("ir_version")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| "ProblemIR.ir_version must be a string".to_string())
}

fn rewrite_problem_ir_version(value: &mut Value, from: &str, to: &str) {
    let object = value
        .as_object_mut()
        .expect("version rewrite requires a ProblemIR object");
    object.insert("ir_version".to_string(), Value::String(to.to_string()));
    if let Some(meta) = object
        .get_mut("problem_meta")
        .and_then(Value::as_object_mut)
    {
        for key in ["script_api_version", "serializer_version"] {
            if meta
                .get(key)
                .and_then(Value::as_str)
                .is_some_and(|version| version.trim() == from)
            {
                meta.insert(key.to_string(), Value::String(to.to_string()));
            }
        }
    }
}

fn validate_public_metadata_versions(value: &Value, expected: &str) -> Result<(), String> {
    let Some(meta) = value
        .as_object()
        .and_then(|object| object.get("problem_meta"))
        .and_then(Value::as_object)
    else {
        return Ok(());
    };
    for key in ["script_api_version", "serializer_version"] {
        if let Some(version) = meta.get(key).and_then(Value::as_str) {
            if version.trim() != expected {
                return Err(format!(
                    "problem_meta.{key} version '{version}' conflicts with ir_version '{expected}'"
                ));
            }
        }
    }
    Ok(())
}

fn migrate_v0_2_adaptive_tolerance_mode(value: &mut Value) {
    let Some(adaptive) = value
        .as_object_mut()
        .and_then(|object| object.get_mut("study"))
        .and_then(Value::as_object_mut)
        .and_then(|study| study.get_mut("dynamics"))
        .and_then(Value::as_object_mut)
        .and_then(|dynamics| dynamics.get_mut("adaptive_timestep"))
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    adaptive
        .entry("tolerance_mode")
        .or_insert_with(|| Value::String("advanced".to_string()));
}

fn take_required(object: &mut serde_json::Map<String, Value>, key: &str) -> Result<Value, String> {
    object
        .remove(key)
        .ok_or_else(|| format!("legacy spin_orbit_torque is missing required field '{key}'"))
}

fn migrate_v0_2_prescribed_sot(value: &mut Value) -> Result<(), String> {
    let Some(modules) = value
        .as_object_mut()
        .and_then(|object| object.get_mut("spin_torque_modules"))
        .and_then(Value::as_array_mut)
    else {
        return Ok(());
    };

    for (index, module) in modules.iter_mut().enumerate() {
        let Some(object) = module.as_object_mut() else {
            return Err(format!("spin_torque_modules[{index}] must be an object"));
        };
        if object.get("kind").and_then(Value::as_str) != Some("spin_orbit_torque") {
            continue;
        }

        const LEGACY_FIELDS: &[&str] = &[
            "kind",
            "charge_current_density_a_per_m2",
            "current_source",
            "damping_like_efficiency",
            "field_like_efficiency",
            "spin_polarization",
            "ferromagnet_thickness_m",
        ];
        if let Some(unknown) = object
            .keys()
            .find(|key| !LEGACY_FIELDS.contains(&key.as_str()))
        {
            return Err(format!(
                "spin_torque_modules[{index}] legacy spin_orbit_torque contains unknown field '{unknown}'"
            ));
        }

        let scalar = object.remove("charge_current_density_a_per_m2");
        let source = object.remove("current_source");
        let drive = match (scalar, source) {
            (Some(raw), None) => serde_json::json!({
                "kind": "legacy_scalar_magnitude",
                "raw_charge_current_density_Apm2": raw,
            }),
            (None, Some(source)) => serde_json::json!({
                "kind": "legacy_current_source_norm",
                "current_source_id": source,
            }),
            (Some(_), Some(_)) => {
                return Err(format!(
                    "spin_torque_modules[{index}] legacy spin_orbit_torque has conflicting scalar and current_source drives"
                ));
            }
            (None, None) => {
                return Err(format!(
                    "spin_torque_modules[{index}] legacy spin_orbit_torque has no drive"
                ));
            }
        };
        let xi_dl = take_required(object, "damping_like_efficiency")?;
        let xi_fl = object
            .remove("field_like_efficiency")
            .unwrap_or_else(|| serde_json::json!(0.0));
        let raw_spin_polarization = take_required(object, "spin_polarization")?;
        let thickness = take_required(object, "ferromagnet_thickness_m")?;

        *module = serde_json::json!({
            "kind": "prescribed_sot",
            "schema_version": "prescribed_sot.v1",
            "id": format!("legacy_prescribed_sot_{index}"),
            "target": null,
            "formula_version": "prescribed_sot.legacy_fullmag.v0",
            "drive": drive,
            "raw_spin_polarization": raw_spin_polarization,
            "xi_dl": xi_dl,
            "xi_fl": xi_fl,
            "free_layer_thickness_m": thickness,
            "compatibility_origin": {
                "source_ir_version": "0.2.0",
                "authored_kind": "spin_orbit_torque"
            }
        });
    }
    Ok(())
}

fn migrate_v0_2_to_v0_3(value: &mut Value) -> Result<(), String> {
    validate_public_metadata_versions(value, "0.2.0")?;
    migrate_v0_2_prescribed_sot(value)?;
    migrate_v0_2_adaptive_tolerance_mode(value);
    rewrite_problem_ir_version(value, "0.2.0", "0.3.0");
    Ok(())
}

/// Reject future spatial intent before the legacy typed study can discard it.
/// Missing fields retain historical 3D semantics; null is explicit presence.
fn reject_unversioned_spatial_representation(value: &Value) -> Result<(), String> {
    if value
        .get("study")
        .and_then(Value::as_object)
        .is_some_and(|study| study.contains_key("spatial_representation"))
    {
        return Err(
            concat!(
                "/study/spatial_representation requires the typed ProblemIRV04 study contract; ",
                "the legacy StudyIR wire cannot represent this intent"
            )
            .to_string(),
        );
    }
    Ok(())
}

fn migrate_problem_ir_json_value_for_direct_read(value: &mut Value) -> Result<bool, String> {
    match problem_ir_version(value)? {
        CURRENT_IR_VERSION => {
            reject_unversioned_spatial_representation(value)?;
            validate_public_metadata_versions(value, CURRENT_IR_VERSION)?;
            Ok(false)
        }
        PREVIOUS_PUBLIC_IR_VERSION => {
            reject_unversioned_spatial_representation(value)?;
            migrate_v0_2_to_v0_3(value)?;
            Ok(true)
        }
        version => Err(format!(
            "ir_version '{version}' is not supported for direct read"
        )),
    }
}

/// Explicit audited migration chain. Unlike ordinary deserialization, this
/// function accepts the historical `0.1.0` payload and applies both public
/// migrations in order.
pub fn migrate_problem_ir_json_value(value: &mut Value) -> Result<bool, String> {
    let version = problem_ir_version(value)?.to_string();
    if matches!(
        version.as_str(),
        CURRENT_IR_VERSION | PREVIOUS_PUBLIC_IR_VERSION | LEGACY_PUBLIC_IR_VERSION
    ) {
        // Reject before the explicit chain can mutate historical data.
        reject_unversioned_spatial_representation(value)?;
    }
    if version == CURRENT_IR_VERSION {
        return Ok(false);
    }
    if version == "0.1.0" {
        validate_public_metadata_versions(value, "0.1.0")?;
        for child in value
            .as_object_mut()
            .expect("version lookup already verified the root object")
            .values_mut()
        {
            migrate_legacy_cylinder_axes(child);
        }
        rewrite_problem_ir_version(value, "0.1.0", "0.2.0");
    } else if version != PREVIOUS_PUBLIC_IR_VERSION {
        return Err(format!(
            "ir_version '{version}' is not supported for migration"
        ));
    }
    migrate_v0_2_to_v0_3(value)?;
    Ok(true)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProblemIR {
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
    pub magnets: Vec<MagnetIR>,
    #[serde(default)]
    pub selections: Vec<SelectionDefinitionIR>,
    #[serde(default)]
    pub magnetization_constraints: Vec<MagnetizationConstraintIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub couplings: Vec<CouplingIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub planar_monitors: Vec<PlanarMonitorIR>,
    pub energy_terms: Vec<EnergyTermIR>,
    pub study: StudyIR,
    pub backend_policy: BackendPolicyIR,
    pub validation_profile: ValidationProfileIR,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub current_modules: Vec<CurrentModuleIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_drives: Vec<RegionalFieldDriveIR>,
    /// Hand-written mask antennas (`mask_field_drive.v1`, ADR 0081).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mask_field_drives: Vec<MaskFieldDriveIR>,
    /// Typed composition-first microwave antenna resources.  These fields
    /// are additive to the 0.3 wire contract so existing scenes remain
    /// readable while antenna authoring can already use the canonical
    /// PhysicsObject/CurrentTransport lineage.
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

    /// Global current density for Zhang-Li STT [A/m^2]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_density: Option<[f64; 3]>,
    /// Spin polarization degree for Zhang-Li STT (P)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_degree: Option<f64>,
    /// Non-adiabaticity parameter for Zhang-Li STT (beta)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_beta: Option<f64>,

    /// Fixed spin polarization vector for Slonczewski STT (p)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_spin_polarization: Option<[f64; 3]>,
    /// Slonczewski asymmetry parameter (Lambda)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_lambda: Option<f64>,
    /// Slonczewski secondary spin-transfer term (epsilon')
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_epsilon_prime: Option<f64>,
    /// Slonczewski free-layer thickness [m]. When None, engine defaults to cell_dz.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_thickness: Option<f64>,
    /// Slonczewski fixed-layer position: "top" or "bottom". Controls current sign.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_fixed_layer_position: Option<String>,

    /// Temperature in Kelvin for Brown thermal field (sLLG). None or 0 = no thermal noise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// Thermodynamic Callen-Callen/Kuz'min scaling law and paramagnetic masking policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermodynamics: Option<ThermodynamicsIR>,

    // ── Magnetoelastic extensions ──────────────────────────
    /// Elastic material definitions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elastic_materials: Vec<ElasticMaterialIR>,
    /// Elastic body definitions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elastic_bodies: Vec<ElasticBodyIR>,
    /// Magnetostriction coupling law definitions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub magnetostriction_laws: Vec<MagnetostrictionLawIR>,
    /// Mechanical boundary conditions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mechanical_bcs: Vec<MechanicalBoundaryConditionIR>,
    /// Compliant internal mechanical interfaces (e.g. Schoenberg linear-slip).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mechanical_interfaces: Vec<MechanicalInterfaceIR>,
    /// External mechanical loads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mechanical_loads: Vec<MechanicalLoadIR>,
    /// Multi-domain object elasticity modules (Ω_FM and Ω_NM solids).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elasticity_modules: Vec<ObjectElasticityModuleIR>,
    /// Ferromagnet magnetoelastic coupling modules (Ω_FM).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub magnetoelastic_modules: Vec<ObjectMagnetoelasticModuleIR>,
    /// Coupled piezoelectric modules (Ω_NM substrates or Ω_FM heterostructures).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub piezoelectric_modules: Vec<ObjectPiezoelectricModuleIR>,
    /// Electrostatic / piezoelectric boundary conditions and IDT voltage drives.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub electric_bcs: Vec<ElectricBoundaryConditionIR>,
    /// Acoustic / optoacoustic surface and harmonic drives.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acoustic_drives: Vec<AcousticDriveIR>,
    /// Certified equilibrium mechanical state handoff from quasistatic relaxation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equilibrium_mechanical_state: Option<EquilibriumMechanicalStateIR>,

    /// User-configurable policy for air-box construction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_box_policy: Option<AirBoxPolicyIR>,

    /// Periodic boundary conditions for FDM (per-axis).
    /// `None` means fully open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pbc: Option<FdmPeriodicityIR>,

    /// Canonical three-level mesh semantics:
    /// universe policy, per-object policies, and derived solver mesh provenance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_semantics: Option<MeshSemanticsIR>,

    /// Backend-neutral authored physics presence/scope graph.  Family arrays
    /// above remain the owners of constitutive parameters; this optional graph
    /// carries normalized identity, scope, activation and dependency state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics_graph: Option<serde_json::Value>,
    /// Canonical physics object inventory emitted by `fm.study(...)` (including
    /// non-magnetic `Solid` objects with explicit `object_id != name`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub physics_objects: Vec<PhysicsObjectIR>,

    /// Normative MTJ schema extension version ("1.0.0") when MTJ extensions are present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtj_schema_version: Option<String>,
    /// Authored exchange-bias interfaces (§3.2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exchange_bias_interfaces: Vec<ExchangeBiasInterfaceIR>,
    /// Authored interfacial PMA / VCMA entries (§3.2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interfacial_anisotropies: Vec<InterfacialAnisotropyIR>,
    /// Authored MTJ tunnel-barrier interfaces (§3.3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tunnel_barriers: Vec<TunnelBarrierInterfaceIR>,
    /// Authored MTJ external electrical circuits (§3.4).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_circuits: Vec<ExternalCircuitIR>,
    /// Deterministic 2D columnar Voronoi granular parameter generators per object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voronoi_fields: Vec<VoronoiParameterFieldIR>,
    /// Authored inline sampled material field assets referenced by `MaterialParameterFieldIR::Sampled`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_field_assets: Vec<crate::plan::MaterialFieldAssetIR>,
}

impl<'de> Deserialize<'de> for ProblemIR {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let mut value = Value::deserialize(deserializer)?;
        migrate_problem_ir_json_value_for_direct_read(&mut value).map_err(D::Error::custom)?;
        normalize_frozen_membership_defaults_in_problem_value(&mut value)
            .map_err(D::Error::custom)?;

        #[derive(Deserialize)]
        struct ProblemIRWire {
            ir_version: String,
            problem_meta: ProblemMeta,
            geometry: GeometryIR,
            #[serde(default)]
            geometry_assets: Option<GeometryAssetsIR>,
            regions: Vec<RegionIR>,
            #[serde(default)]
            object_regions: Vec<ObjectRegionIR>,
            materials: Vec<MaterialIR>,
            #[serde(default)]
            material_parameter_fields: Vec<MaterialParameterAssignmentIR>,
            magnets: Vec<MagnetIR>,
            #[serde(default)]
            selections: Vec<SelectionDefinitionIR>,
            #[serde(default)]
            magnetization_constraints: Vec<MagnetizationConstraintIR>,
            #[serde(default)]
            couplings: Vec<CouplingIR>,
            #[serde(default)]
            planar_monitors: Vec<PlanarMonitorIR>,
            energy_terms: Vec<EnergyTermIR>,
            study: StudyIR,
            backend_policy: BackendPolicyIR,
            validation_profile: ValidationProfileIR,
            #[serde(default)]
            current_modules: Vec<CurrentModuleIR>,
            #[serde(default)]
            field_drives: Vec<RegionalFieldDriveIR>,
            #[serde(default)]
            mask_field_drives: Vec<MaskFieldDriveIR>,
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
            physics_graph: Option<serde_json::Value>,
            #[serde(default)]
            physics_objects: Vec<PhysicsObjectIR>,
            #[serde(default)]
            mtj_schema_version: Option<String>,
            #[serde(default)]
            exchange_bias_interfaces: Vec<ExchangeBiasInterfaceIR>,
            #[serde(default)]
            interfacial_anisotropies: Vec<InterfacialAnisotropyIR>,
            #[serde(default)]
            tunnel_barriers: Vec<TunnelBarrierInterfaceIR>,
            #[serde(default)]
            external_circuits: Vec<ExternalCircuitIR>,
            #[serde(default)]
            voronoi_fields: Vec<VoronoiParameterFieldIR>,
            #[serde(default)]
            material_field_assets: Vec<crate::plan::MaterialFieldAssetIR>,
        }

        let wire = ProblemIRWire::deserialize(value).map_err(D::Error::custom)?;
        Ok(Self {
            ir_version: wire.ir_version,
            problem_meta: wire.problem_meta,
            geometry: wire.geometry,
            geometry_assets: wire.geometry_assets,
            regions: wire.regions,
            object_regions: wire.object_regions,
            materials: wire.materials,
            material_parameter_fields: wire.material_parameter_fields,
            magnets: wire.magnets,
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
            mask_field_drives: wire.mask_field_drives,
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
            physics_objects: wire.physics_objects,
            mtj_schema_version: wire.mtj_schema_version,
            exchange_bias_interfaces: wire.exchange_bias_interfaces,
            interfacial_anisotropies: wire.interfacial_anisotropies,
            tunnel_barriers: wire.tunnel_barriers,
            external_circuits: wire.external_circuits,
            voronoi_fields: wire.voronoi_fields,
            material_field_assets: wire.material_field_assets,
        })
    }
}
impl ProblemIR {
    pub fn bootstrap_example() -> Self {
        Self {
            ir_version: IR_VERSION.to_string(),
            problem_meta: ProblemMeta {
                name: "exchange_relax".to_string(),
                description: Some("Exchange-only relaxation bootstrap example.".to_string()),
                script_language: "python".to_string(),
                script_source: Some(
                    include_str!("../../../examples/exchange_relax.py").to_string(),
                ),
                script_api_version: IR_VERSION.to_string(),
                serializer_version: IR_VERSION.to_string(),
                entrypoint_kind: "build".to_string(),
                source_hash: None,
                runtime_metadata: BTreeMap::new(),
                backend_revision: None,
                seeds: Vec::new(),
            },
            geometry: GeometryIR {
                entries: vec![GeometryEntryIR::Box {
                    name: "strip".to_string(),
                    size: [200e-9, 20e-9, 6e-9],
                }],
            },
            geometry_assets: None,
            regions: vec![RegionIR {
                name: "strip".to_string(),
                geometry: "strip".to_string(),
            }],
            object_regions: Vec::new(),
            materials: vec![MaterialIR {
                name: "Py".to_string(),
                saturation_magnetisation: 800e3,
                exchange_stiffness: 13e-12,
                exchange_stiffness_perp: None,
                damping: 0.02,
                uniaxial_anisotropy: None,
                anisotropy_axis: None,
                uniaxial_anisotropy_k2: None,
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
            }],
            material_parameter_fields: Vec::new(),
            magnets: vec![MagnetIR {
                object_id: None,
                name: "strip".to_string(),
                region: "strip".to_string(),
                material: "Py".to_string(),
                initial_magnetization: Some(InitialMagnetizationIR::RandomSeeded { seed: 42 }),
                absorbing_boundary: None,
            }],
            selections: Vec::new(),
            magnetization_constraints: Vec::new(),
            couplings: Vec::new(),
            planar_monitors: Vec::new(),
            energy_terms: vec![EnergyTermIR::Exchange],
            study: StudyIR::TimeEvolution {
                dynamics: DynamicsIR::Llg {
                    gyromagnetic_ratio: 2.211e5,
                    integrator: "heun".to_string(),
                    fixed_timestep: Some(1e-13),
                    adaptive_timestep: None,
                    field_refresh: None,
                    mechanics: None,
                },
                sampling: SamplingIR {
                    table_autosave: None,
                    stage_autosave: None,
                    outputs: vec![
                        OutputIR::Field {
                            name: "m".to_string(),
                            every_seconds: 1e-12,
                        },
                        OutputIR::Field {
                            name: "H_ex".to_string(),
                            every_seconds: 1e-12,
                        },
                        OutputIR::Scalar {
                            name: "E_ex".to_string(),
                            every_seconds: 1e-12,
                        },
                    ],
                },
                mechanics: None,
            },
            backend_policy: BackendPolicyIR {
                requested_backend: BackendTarget::Fdm,
                execution_precision: ExecutionPrecision::Double,
                fdm_precision_policy: None,
                discretization_hints: Some(DiscretizationHintsIR {
                    fdm: Some(FdmHintsIR {
                        cell: [2e-9, 2e-9, 2e-9],
                        default_cell: None,
                        per_magnet: None,
                        demag: None,
                        boundary_correction: None,
                        boundary_phi_floor: None,
                        boundary_delta_min: None,
                        projection_policy: None,
                    }),
                    fem: Some(FemHintsIR {
                        p2_formulation: None,
                        geometry_order: None,
                        gpu_bb_preconditioner: None,
                        order: 1,
                        hmax: 2e-9,
                        mesh: None,
                        demag_solver_policy: None,
                    }),
                    hybrid: None,
                }),
            },
            validation_profile: ValidationProfileIR {
                execution_mode: ExecutionMode::Strict,
            },
            current_modules: Vec::new(),
            field_drives: Vec::new(),
            mask_field_drives: Vec::new(),
            antenna_port_modes: Vec::new(),
            antenna_field_solve_stages: Vec::new(),
            antenna_target_projections: Vec::new(),
            solved_antenna_drives: Vec::new(),
            antenna_spectrum_requests: Vec::new(),
            excitation_analysis: None,
            spin_torque_modules: Vec::new(),
            spin_transport_modules: Vec::new(),
            current_density: None,
            stt_degree: None,
            stt_beta: None,
            stt_spin_polarization: None,
            stt_lambda: None,
            stt_epsilon_prime: None,
            stt_thickness: None,
            stt_fixed_layer_position: None,
            temperature: None,
            thermodynamics: None,
            elastic_materials: vec![],
            elastic_bodies: vec![],
            magnetostriction_laws: vec![],
            mechanical_bcs: vec![],
            mechanical_interfaces: vec![],
            mechanical_loads: vec![],
            elasticity_modules: vec![],
            magnetoelastic_modules: vec![],
            piezoelectric_modules: vec![],
            electric_bcs: vec![],
            acoustic_drives: vec![],
            equilibrium_mechanical_state: None,
            air_box_policy: None,
            pbc: None,
            mesh_semantics: None,
            physics_graph: None,
            physics_objects: Vec::new(),
            mtj_schema_version: None,
            exchange_bias_interfaces: vec![],
            interfacial_anisotropies: vec![],
            tunnel_barriers: vec![],
            external_circuits: vec![],
            voronoi_fields: vec![],
            material_field_assets: vec![],
        }
    }

    /// Legacy coupled-mechanics studies use the FEM order for displacement.
    /// Their magnetic state remains P1 and keeps the existing sample contract.
    pub fn requests_p2_magnetization(&self) -> bool {
        self.backend_policy.discretization_hints.as_ref()
            .and_then(|hints| hints.fem.as_ref())
            .is_some_and(|fem| fem.order == 2)
            && self.elasticity_modules.is_empty()
            && self.magnetoelastic_modules.is_empty()
            && self.piezoelectric_modules.is_empty()
    }

    pub fn requests_lagrange_consistent(&self) -> bool {
        self.backend_policy.discretization_hints.as_ref()
            .and_then(|hints| hints.fem.as_ref())
            .and_then(|fem| fem.p2_formulation)
            == Some(FemP2FormulationIR::LagrangeConsistent)
    }

    fn validate_fem_p2_formulation(&self, errors: &mut Vec<String>) {
        let hints = self.backend_policy.discretization_hints.as_ref()
            .and_then(|hints| hints.fem.as_ref());
        let explicit = hints.is_some_and(|fem| fem.p2_formulation.is_some());
        let policy = hints.and_then(|fem| fem.demag_solver_policy.as_ref());
        if policy.is_some_and(|p| p.newton_workspace_bytes.is_some()) && !self.requests_lagrange_consistent() {
            errors.push("fem.demag_solver_policy.newton_workspace_bytes requires lagrange_consistent".into());
        }
        if let Err(message) = FemLinearSolverPolicy::resolve_newton_workspace_bytes(policy) {
            errors.push(message.into());
        }
        if explicit && (self.backend_policy.requested_backend != BackendTarget::Fem
            || !self.requests_p2_magnetization())
        {
            errors.push("fem.p2_formulation requires explicit FEM magnetic order 2".into());
        }
        let consistent_method = match &self.study {
            StudyIR::Relaxation { algorithm, .. } => *algorithm == RelaxationAlgorithmIR::TangentNewton,
            StudyIR::FrequencyResponse { equilibrium, solver_policy, .. } => {
                let lagrange = solver_policy.as_ref().and_then(|policy| policy.method)
                    == Some(FrequencyResponseSolverMethodIR::LagrangeDirectFp32);
                if lagrange && !matches!(equilibrium, EquilibriumSourceIR::RelaxedInitialState) {
                    errors.push("lagrange_direct_fp32 requires a typed relaxed_initial_state predecessor".into());
                }
                lagrange
            }
            _ => false,
        };
        // A staged workspace has no active solver before the pipeline expands.
        // Each resulting stage is validated again and P2 time integration
        // is independently rejected by the FEM planner.
        let metadata = &self.problem_meta.runtime_metadata;
        let carrier = matches!(self.study, StudyIR::TimeEvolution { .. })
            && matches!(self.problem_meta.entrypoint_kind.as_str(), "flat_workspace" | "flat_sequence")
            && !metadata.contains_key("active_stage_id")
            && metadata.get("study_pipeline").and_then(|pipeline| pipeline.get("nodes"))
                .and_then(|nodes| nodes.as_array()).is_some_and(|nodes| !nodes.is_empty());
        if self.requests_lagrange_consistent() != consistent_method && !carrier {
            errors.push("fem.p2_formulation=lagrange_consistent and tangent_newton relaxation or lagrange_direct_fp32 RF must be selected together".into());
        }
    }

    /// Returns `true` for first-class pure-phonon / elastic-only studies with zero magnets
    /// and at least one `ObjectElasticityModuleIR` attached to non-magnetic solid geometry.
    pub fn is_elastic_only(&self) -> bool {
        !matches!(
            self.study,
            StudyIR::FieldOnly { .. } | StudyIR::AntennaFieldSolve { .. }
        ) && self.magnets.is_empty()
            && !self.elasticity_modules.is_empty()
    }

    /// Returns `true` when zero saturation magnetization (`Ms == 0.0`) is allowed
    /// on paramagnetic cells/nodes (Callen-Callen paramagnetic mask or LLB).
    pub fn allows_zero_ms(&self) -> bool {
        self.thermodynamics.as_ref().is_some_and(|thermo| {
            thermo.allow_zero_ms
                || thermo
                    .scaling
                    .as_ref()
                    .is_some_and(|scaling| scaling.allow_zero_ms)
        }) || self.study.optional_dynamics().is_some_and(DynamicsIR::is_llb)
    }

    pub fn validate(&self) -> Result<(), Vec<String>> {
        self.validate_with_execution_selection(true)
    }

    /// Validate authored input before binding a pinned execution profile.
    /// An authored `auto` device with single precision can be resolved by the
    /// profile. The bound input must pass [`Self::validate`] before planning.
    pub fn validate_before_execution_profile_binding(&self) -> Result<(), Vec<String>> {
        self.validate_with_execution_selection(false)
    }

    fn validate_with_execution_selection(
        &self,
        require_qualified_execution: bool,
    ) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        self.validate_fem_p2_formulation(&mut errors);
        if let Some(workflow) = self.problem_meta.runtime_metadata.get("mesh_workflow") {
            cad_selection::validate_workflow(workflow, &mut errors);
        }
        if let Err(error) = self.static_field_probe() {
            errors.push(error);
        }

        if self.ir_version.trim().is_empty() {
            errors.push("ir_version must not be empty".to_string());
        } else if !is_supported_ir_version_for_read(self.ir_version.as_str()) {
            errors.push(format!(
                "ir_version '{}' is not supported for read",
                self.ir_version
            ));
        }
        if self.problem_meta.name.trim().is_empty() {
            errors.push("problem_meta.name must not be empty".to_string());
        }
        if self.problem_meta.script_language != "python" {
            errors.push("problem_meta.script_language must be 'python'".to_string());
        }
        if self.problem_meta.script_api_version.trim().is_empty() {
            errors.push("problem_meta.script_api_version must not be empty".to_string());
        }
        if self.problem_meta.serializer_version.trim().is_empty() {
            errors.push("problem_meta.serializer_version must not be empty".to_string());
        }
        if self.problem_meta.entrypoint_kind.trim().is_empty() {
            errors.push("problem_meta.entrypoint_kind must not be empty".to_string());
        }
        if let Some(storage) = self.problem_meta.runtime_metadata.get("output_storage") {
            match serde_json::from_value::<OutputStorageIR>(storage.clone()) {
                Ok(storage) => {
                    if let Err(storage_errors) = storage.validate() {
                        errors.extend(storage_errors);
                    }
                }
                Err(error) => errors.push(format!(
                    "problem_meta.runtime_metadata.output_storage is invalid: {error}"
                )),
            }
        }
        validate_runtime_selection(self, require_qualified_execution, &mut errors);
        match ComputeResourcesIR::from_problem(self) {
            Ok(Some(resources)) => {
                if let Err(resource_errors) = resources.validate() {
                    errors.extend(resource_errors);
                }
                if let Err(conflicts) = resources.validate_legacy_selection(self) {
                    errors.extend(conflicts);
                }
            }
            Ok(None) => {}
            Err(error) => errors.push(error),
        }
        validate_problem_magnetization_constraints(self, &mut errors);
        if self.geometry.entries.is_empty() {
            errors.push("at least one geometry entry is required".to_string());
        }
        if let Some(geometry_assets) = &self.geometry_assets {
            if let Err(asset_errors) = geometry_assets.validate() {
                errors.extend(asset_errors);
            }
        }
        if let Some(mesh_semantics) = &self.mesh_semantics {
            if let Err(mesh_errors) = mesh_semantics.validate() {
                errors.extend(
                    mesh_errors
                        .into_iter()
                        .map(|error| format!("mesh_semantics.{error}")),
                );
            }
        }
        validate_current_modules(self, &mut errors);
        validate_antenna_composition_v03(self, &mut errors);
        validate_field_drives(self, &mut errors);
        crate::mask_field_drive::validate_mask_field_drives(self, &mut errors);
        validate_planar_monitors(self, &mut errors);
        validate_texture_monitors(self, &mut errors);
        validate_spin_wave_response_request(self, &mut errors);
        validate_oersted_energy_terms(self, &mut errors);
        validate_dmi_energy_terms(self, &mut errors);
        validate_static_field_map_energy_terms(self, &mut errors);
        validate_dipolar_tip_field_energy_terms(self, &mut errors);
        validate_thermodynamics(self, &mut errors);
        validate_material_scalar_values(self, &mut errors);
        validate_material_dmi_values(self, &mut errors);
        validate_legacy_spin_torque_fields(self, &mut errors);
        validate_spin_torque_modules(self, &mut errors);
        validate_spin_transport_modules(self, &mut errors);
        validate_magnetoelastic(self, &mut errors);
        validate_region_owned_semantics(self, &mut errors);
        validate_mtj_problem_extensions(self, &mut errors);
        let field_only = matches!(self.study, StudyIR::FieldOnly { .. });
        let antenna_study = matches!(self.study, StudyIR::AntennaFieldSolve { .. });
        let source_only = field_only || antenna_study;
        let elastic_only = self.is_elastic_only();
        let no_magnet_mode = source_only || elastic_only;
        if self.regions.is_empty() && !no_magnet_mode {
            errors.push("at least one region is required".to_string());
        }
        if self.materials.is_empty() && !no_magnet_mode {
            errors.push("at least one material is required".to_string());
        }
        if self.magnets.is_empty() && !no_magnet_mode {
            errors.push("at least one magnet is required".to_string());
        }
        let has_material_anisotropy = self.materials.iter().any(|material| {
            material.uniaxial_anisotropy.is_some()
                || material.uniaxial_anisotropy_k2.is_some()
                || material.cubic_anisotropy_kc1.is_some()
                || material.cubic_anisotropy_kc2.is_some()
                || material.cubic_anisotropy_kc3.is_some()
                || material.ku_field.is_some()
                || material.ku2_field.is_some()
                || material.kc1_field.is_some()
                || material.kc2_field.is_some()
                || material.kc3_field.is_some()
        });
        let has_mtj_interfaces = !self.exchange_bias_interfaces.is_empty()
            || !self.interfacial_anisotropies.is_empty()
            || !self.tunnel_barriers.is_empty()
            || !self.external_circuits.is_empty()
            || self
                .couplings
                .iter()
                .any(|c| c.enabled && c.parameters.is_iec());
        if !no_magnet_mode
            && self.energy_terms.is_empty()
            && !has_material_anisotropy
            && !has_mtj_interfaces
        {
            errors.push("at least one interaction or material anisotropy is required".to_string());
        }
        if field_only {
            if self.geometry.entries.is_empty() {
                errors.push("field_only requires explicitly authored geometry".into());
            }
            if !self.magnets.is_empty() || !self.materials.is_empty() || !self.energy_terms.is_empty()
                || !self.field_drives.is_empty() || !self.mask_field_drives.is_empty()
                || !self.solved_antenna_drives.is_empty()
                || !self.spin_torque_modules.is_empty() || !self.spin_transport_modules.is_empty()
                || !self.magnetization_constraints.is_empty() || self.temperature.is_some()
                || self.current_density.is_some() || !self.couplings.is_empty()
                || !self.exchange_bias_interfaces.is_empty()
                || !self.interfacial_anisotropies.is_empty()
                || !self.tunnel_barriers.is_empty()
                || !self.external_circuits.is_empty()
                || !self.piezoelectric_modules.is_empty()
                || !self.electric_bcs.is_empty()
            {
                errors.push("field_only cannot contain magnetic state, interactions, dynamics or torque".into());
            }
        }
        if elastic_only {
            fn is_elastic_only_field_name(name: &str) -> bool {
                matches!(
                    name,
                    "u" | "u_dot"
                        | "eps"
                        | "sigma"
                        | "eden_el"
                        | "eden_kin_el"
                        | "gl_strain"
                        | "pk1_stress"
                        | "pk2_stress"
                        | "omega_rot"
                        | "pressure"
                        | "omega_lat_dot"
                        | "phi_e"
                        | "e_field"
                        | "d_field"
                )
            }
            fn is_elastic_only_scalar_name(name: &str) -> bool {
                matches!(
                    name,
                    "E_el"
                        | "E_kin_el"
                        | "E_elec"
                        | "H_piezo"
                        | "E_total"
                        | "e_el"
                        | "e_kin_el"
                        | "e_elec"
                        | "h_piezo"
                        | "e_total"
                        | "elastic_residual_norm"
                        | "gauss_residual_norm"
                        | "time"
                        | "t"
                        | "step"
                        | "dt"
                        | "solver_dt"
                )
            }
            fn is_elastic_only_quantity_id(qid: &str) -> bool {
                is_elastic_only_field_name(qid) || is_elastic_only_scalar_name(qid)
            }

            if self.geometry.entries.is_empty() {
                errors.push("elastic_only requires explicitly authored solid geometry".into());
            }
            if !self.materials.is_empty()
                || !self.energy_terms.is_empty()
                || !self.magnetoelastic_modules.is_empty()
                || !self.magnetostriction_laws.is_empty()
                || !self.field_drives.is_empty()
                || !self.mask_field_drives.is_empty()
                || !self.solved_antenna_drives.is_empty()
                || !self.current_modules.is_empty()
                || !self.antenna_port_modes.is_empty()
                || !self.antenna_field_solve_stages.is_empty()
                || !self.antenna_target_projections.is_empty()
                || !self.antenna_spectrum_requests.is_empty()
                || self.excitation_analysis.is_some()
                || !self.spin_torque_modules.is_empty()
                || !self.spin_transport_modules.is_empty()
                || !self.magnetization_constraints.is_empty()
                || !self.couplings.is_empty()
                || self.temperature.is_some()
                || self.current_density.is_some()
            {
                errors.push(
                    "elastic_only cannot contain magnetic materials, energy terms, magnetoelastic couplings, field drives, antennas, excitation analysis, or torques"
                        .into(),
                );
            }
            let mut solid_targets: BTreeSet<&str> = BTreeSet::new();
            for obj in &self.physics_objects {
                if obj.object_type == PhysicsObjectTypeIR::Solid {
                    solid_targets.insert(obj.object_id.as_str());
                    solid_targets.insert(obj.name.as_str());
                    solid_targets.insert(obj.geometry_id.as_str());
                    for region in &self.regions {
                        if region.geometry == obj.geometry_id {
                            solid_targets.insert(region.name.as_str());
                        }
                    }
                }
            }
            if let Some(objects) = self
                .physics_graph
                .as_ref()
                .and_then(|graph| graph.get("objects"))
                .and_then(|value| value.as_array())
            {
                for entry in objects {
                    if entry.get("type").and_then(|v| v.as_str()) == Some("solid") {
                        if let Some(oid) = entry.get("object_id").and_then(|v| v.as_str()) {
                            solid_targets.insert(oid);
                        }
                        if let Some(name) = entry.get("name").and_then(|v| v.as_str()) {
                            solid_targets.insert(name);
                        }
                        if let Some(gid) = entry.get("geometry_id").and_then(|v| v.as_str()) {
                            solid_targets.insert(gid);
                        }
                    }
                }
            }
            for module in &self.elasticity_modules {
                if !solid_targets.contains(module.object_id.as_str()) {
                    errors.push(format!(
                        "elastic_only elasticity module '{}' must target a NonMagneticSolid (type='solid') object; got '{}'",
                        module.id, module.object_id
                    ));
                }
            }
            match &self.study {
                StudyIR::Hysteresis { .. } => {
                    errors.push("elastic_only does not support hysteresis studies".into());
                }
                StudyIR::IvSweep { .. }
                | StudyIR::BiasCurrentSweep { .. }
                | StudyIR::RfFrequencySweep { .. } => {
                    errors.push("elastic_only does not support electrical/MTJ sweep studies".into());
                }
                StudyIR::FieldOnly { .. } | StudyIR::AntennaFieldSolve { .. } => {
                    errors.push("elastic_only does not support field_only or antenna_field_solve studies".into());
                }
                StudyIR::TimeEvolution { .. } | StudyIR::Relaxation { .. } if self.study.disables_mechanics() => {
                    errors.push("elastic_only stage has no active degrees of freedom with mechanics='none'".into());
                }
                StudyIR::TimeEvolution { .. } => match self.study.mechanics() {
                    None | Some(MechanicsIR::Disabled) => {
                        errors.push(
                            "elastic_only time_evolution requires mechanics (elastodynamics or quasistatic_elasticity)"
                                .into(),
                        );
                    }
                    Some(MechanicsIR::PrescribedStrain { .. }) => {
                        errors.push(
                            "elastic_only time_evolution forbids prescribed_strain mechanics"
                                .into(),
                        );
                    }
                    Some(
                        MechanicsIR::QuasistaticElasticity { .. }
                        | MechanicsIR::Elastodynamics { .. },
                    ) => {}
                },
                StudyIR::Relaxation { .. } => {
                    if matches!(self.study.mechanics(), Some(MechanicsIR::PrescribedStrain { .. })) {
                        errors.push(
                            "elastic_only relaxation forbids prescribed_strain mechanics".into(),
                        );
                    }
                }
                StudyIR::NonlinearDispersion { .. } => {
                    errors.push("elastic_only does not support nonlinear_dispersion studies".into());
                }
                StudyIR::FloquetStability { .. } | StudyIR::DispersiveNep { .. } => {
                    errors.push("Floquet stability and dispersive NEP studies require magnetic degrees of freedom".into());
                }
                StudyIR::Eigenmodes {
                    operator,
                    include_mechanics,
                    bias_field_sweep,
                    ..
                } => {
                    if operator.include_demag {
                        errors.push("elastic_only eigenmodes cannot enable include_demag=true".into());
                    }
                    if !include_mechanics {
                        errors.push("elastic_only eigenmodes requires include_mechanics=true".into());
                    }
                    if bias_field_sweep.is_some() {
                        errors.push("elastic_only eigenmodes cannot use bias_field_sweep".into());
                    }
                }
                StudyIR::FrequencyResponse {
                    operator,
                    include_mechanics,
                    excitation,
                    ..
                } => {
                    if operator.include_demag {
                        errors.push(
                            "elastic_only frequency_response cannot enable include_demag=true"
                                .into(),
                        );
                    }
                    if !include_mechanics {
                        errors.push(
                            "elastic_only frequency_response requires include_mechanics=true".into(),
                        );
                    }
                    if excitation
                        .field_au_per_m
                        .iter()
                        .any(|v| v.abs() > 0.0)
                    {
                        errors.push(
                            "elastic_only frequency_response cannot specify non-zero magnetic excitation.field_au_per_m"
                                .into(),
                        );
                    }
                }
            }
            for output in &self.study.sampling().outputs {
                match output {
                    OutputIR::Field { name, .. }
                    | OutputIR::FieldAuto { name, .. }
                    | OutputIR::FieldResolvedAuto { name, .. } => {
                        if !is_elastic_only_field_name(name) {
                            errors.push(format!(
                                "elastic_only forbids magnetic field output '{name}'"
                            ));
                        }
                    }
                    OutputIR::Snapshot { field, .. } => {
                        if !is_elastic_only_field_name(field) {
                            errors.push(format!(
                                "elastic_only forbids magnetic snapshot output '{field}'"
                            ));
                        }
                    }
                    OutputIR::SaveQuantity { quantity_id, .. } => {
                        if !is_elastic_only_quantity_id(quantity_id) {
                            errors.push(format!(
                                "elastic_only forbids magnetic save_quantity output '{quantity_id}'"
                            ));
                        }
                    }
                    OutputIR::TextureMonitor(monitor) => {
                        errors.push(format!(
                            "elastic_only forbids magnetic texture_monitor output '{}'",
                            monitor.monitor_id
                        ));
                    }
                    OutputIR::Scalar { name, .. }
                    | OutputIR::ScalarAuto { name, .. }
                    | OutputIR::ScalarResolvedAuto { name, .. } => {
                        if !is_elastic_only_scalar_name(name) {
                            errors.push(format!(
                                "elastic_only forbids magnetic scalar output '{name}'"
                            ));
                        }
                    }
                    OutputIR::FrequencyResponseOutput { observable } => {
                        if matches!(
                            observable,
                            FrequencyResponseOutputIR::MComplex
                                | FrequencyResponseOutputIR::SusceptibilityTensor
                        ) {
                            errors.push(format!(
                                "elastic_only forbids magnetic frequency_response observable '{observable:?}'"
                            ));
                        }
                    }
                    OutputIR::EigenMode { field, .. } => {
                        if !matches!(
                            field.as_str(),
                            "mode" | "eigenmode" | "u" | "u_dot" | "eps" | "sigma"
                        ) {
                            errors.push(format!(
                                "elastic_only forbids magnetic eigen_mode field '{field}'"
                            ));
                        }
                    }
                    OutputIR::EigenSpectrum { .. }
                    | OutputIR::DispersionCurve { .. }
                    | OutputIR::EigenDiagnostics { .. } => {}
                }
            }
            if let Some(table) = &self.study.sampling().table_autosave {
                for q in &table.quantities {
                    if !is_elastic_only_scalar_name(q) {
                        errors.push(format!(
                            "elastic_only forbids magnetic table_autosave quantity '{q}'"
                        ));
                    }
                }
            }
            if let Some(stage_autosave) = &self.study.sampling().stage_autosave {
                if let Some(table) = &stage_autosave.table {
                    for q in &table.quantities {
                        if !is_elastic_only_scalar_name(q) {
                            errors.push(format!(
                                "elastic_only forbids magnetic stage_autosave.table quantity '{q}'"
                            ));
                        }
                    }
                }
                for field in &stage_autosave.fields {
                    if !is_elastic_only_field_name(&field.quantity) {
                        errors.push(format!(
                            "elastic_only forbids magnetic stage_autosave field '{}'",
                            field.quantity
                        ));
                    }
                }
            }
        }
        errors.extend(validate_study_contracts(
            &self.study,
            Some(&StudyRootValidationContext {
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
            }),
        ));
        if let Err(error) = self.study.validate_antenna_selection(&self.antenna_field_solve_stages) {
            errors.push(error);
        }
        for magnet in &self.magnets {
            if let Some(ref init_mag) = magnet.initial_magnetization {
                match init_mag {
                    InitialMagnetizationIR::Uniform { value } => {
                        let norm =
                            (value[0] * value[0] + value[1] * value[1] + value[2] * value[2])
                                .sqrt();
                        if norm <= 0.0 {
                            errors.push(format!(
                                "magnet '{}': uniform initial magnetization must be non-zero",
                                magnet.name
                            ));
                        }
                    }
                    InitialMagnetizationIR::RandomSeeded { seed } => {
                        if *seed == 0 {
                            errors.push(format!(
                                "magnet '{}': random_seeded seed must be > 0",
                                magnet.name
                            ));
                        }
                    }
                    InitialMagnetizationIR::SampledField { values } => {
                        if self.requests_lagrange_consistent() {
                            errors.push(format!(
                                "magnet '{}': sampled_field lacks a verified P2 Lagrange basis and formulation",
                                magnet.name
                            ));
                        } else if self.requests_p2_magnetization() {
                            errors.push(format!(
                                "magnet '{}': sampled_field has no Bernstein coefficient map for P2 magnetization; use a uniform initializer and a mapped study handoff",
                                magnet.name
                            ));
                        }
                        if values.is_empty() {
                            errors.push(format!(
                                "magnet '{}': sampled_field values must not be empty",
                                magnet.name
                            ));
                        }
                    }
                    InitialMagnetizationIR::PresetTexture {
                        preset_kind,
                        mapping,
                        ..
                    } => {
                        if preset_kind.trim().is_empty() {
                            errors.push(format!(
                                "magnet '{}': preset_texture preset_kind must not be empty",
                                magnet.name
                            ));
                        }
                        validate_texture_mapping_axis_extent(
                            mapping,
                            &format!("magnet '{}': preset_texture mapping", magnet.name),
                            &mut errors,
                        );
                    }
                }
            }
        }

        validate_unique_names(
            self.geometry.entries.iter().map(GeometryEntryIR::name),
            "geometry entries",
            &mut errors,
        );
        validate_unique_names(
            self.regions.iter().map(|region| region.name.as_str()),
            "regions",
            &mut errors,
        );
        validate_unique_names(
            self.materials.iter().map(|material| material.name.as_str()),
            "materials",
            &mut errors,
        );
        validate_unique_names(
            self.magnets.iter().map(|magnet| magnet.name.as_str()),
            "magnets",
            &mut errors,
        );
        validate_unique_names(
            self.current_modules.iter().map(current_module_name),
            "current modules",
            &mut errors,
        );

        if let Some(analysis) = self.excitation_analysis.as_ref() {
            let source_exists = self.current_modules.iter().any(|module| {
                matches!(
                    module,
                    CurrentModuleIR::AntennaFieldSource { name, .. } if name == &analysis.source
                )
            });
            if !source_exists {
                errors.push(format!(
                    "excitation_analysis.source '{}' must reference an antenna_field_source current module",
                    analysis.source
                ));
            }
            if analysis.method.trim().is_empty() {
                errors.push("excitation_analysis.method must not be empty".to_string());
            }
            if analysis.samples < 2 {
                errors.push("excitation_analysis.samples must be >= 2".to_string());
            }
        }

        for geometry in &self.geometry.entries {
            validate_geometry_for_backend(geometry, self.backend_policy.requested_backend, &mut errors);
        }

        let geometry_names: BTreeSet<&str> = self
            .geometry
            .entries
            .iter()
            .map(GeometryEntryIR::name)
            .collect();
        let region_names: BTreeSet<&str> = self
            .regions
            .iter()
            .map(|region| region.name.as_str())
            .collect();
        let material_names: BTreeSet<&str> = self
            .materials
            .iter()
            .map(|material| material.name.as_str())
            .collect();

        for region in &self.regions {
            if !geometry_names.contains(region.geometry.as_str()) {
                errors.push(format!(
                    "region '{}' references missing geometry '{}'",
                    region.name, region.geometry
                ));
            }
        }

        for magnet in &self.magnets {
            if !region_names.contains(magnet.region.as_str()) {
                errors.push(format!(
                    "magnet '{}' references missing region '{}'",
                    magnet.name, magnet.region
                ));
            }
            if !material_names.contains(magnet.material.as_str()) {
                errors.push(format!(
                    "magnet '{}' references missing material '{}'",
                    magnet.name, magnet.material
                ));
            }
            if let Some(initial_magnetization) = &magnet.initial_magnetization {
                validate_initial_magnetization(
                    &format!("magnet '{}'", magnet.name),
                    initial_magnetization,
                    &mut errors,
                );
            }
            if let Some(layer) = &magnet.absorbing_boundary {
                validate_absorbing_boundary_config(
                    &format!("magnet '{}'.absorbing_boundary", magnet.name),
                    layer,
                    &mut errors,
                );
                let owner = magnet.object_id.as_deref().unwrap_or(&magnet.name);
                for region_id in layer.referenced_regions() {
                    if !self.object_regions.iter().any(|region| {
                        region.region_id == region_id && region.owner_object == owner
                    }) {
                        errors.push(format!("magnet '{owner}'.absorbing_boundary references missing region '{region_id}' on this object"));
                    }
                }
            }
        }

        match (
            self.backend_policy.requested_backend,
            self.validation_profile.execution_mode,
        ) {
            (BackendTarget::Hybrid, mode) if mode != ExecutionMode::Hybrid => errors
                .push("requested_backend='hybrid' requires execution_mode='hybrid'".to_string()),
            (backend, ExecutionMode::Hybrid) if backend != BackendTarget::Hybrid => errors
                .push("execution_mode='hybrid' requires requested_backend='hybrid'".to_string()),
            _ => {}
        }

        if let Some(hints) = &self.backend_policy.discretization_hints {
            if let Some(fdm) = &hints.fdm {
                if let Some(demag) = &fdm.demag {
                    if let Err(demag_errors) = demag.validate() {
                        errors.extend(demag_errors);
                    }
                }
                let legacy_cell =
                    (!fdm.cell.iter().all(|component| *component == 0.0)).then_some(fdm.cell);
                let default_cell = fdm.default_cell.or(legacy_cell);
                if let Some(cell) = default_cell {
                    if cell
                        .iter()
                        .any(|component| !component.is_finite() || *component <= 0.0)
                    {
                        errors.push(
                            "fdm.default_cell components must be finite and positive".to_string(),
                        );
                    }
                }
                if let Some(per_magnet) = &fdm.per_magnet {
                    for (magnet_name, grid) in per_magnet {
                        if magnet_name.trim().is_empty() {
                            errors.push("fdm.per_magnet keys must not be empty".to_string());
                        }
                        if grid
                            .cell
                            .iter()
                            .any(|component| !component.is_finite() || *component <= 0.0)
                        {
                            errors.push(format!(
                                "fdm.per_magnet['{}'].cell components must be finite and positive",
                                magnet_name
                            ));
                        }
                    }
                    let magnet_names: std::collections::BTreeSet<&str> = self
                        .magnets
                        .iter()
                        .map(|magnet| magnet.name.as_str())
                        .collect();
                    let transport_object_names: BTreeSet<&str> = self
                        .spin_transport_modules
                        .iter()
                        .flat_map(|m| m.domain.iter().map(|r| r.object_id.as_str()))
                        .collect();
                    for magnet in &self.magnets {
                        if default_cell.is_none() && !per_magnet.contains_key(&magnet.name) {
                            errors.push(format!(
                                "fdm.per_magnet missing cell override for magnet '{}' and no default_cell is set",
                                magnet.name
                            ));
                        }
                    }
                    for override_name in per_magnet.keys() {
                        if !magnet_names.contains(override_name.as_str())
                            && !transport_object_names.contains(override_name.as_str())
                        {
                            errors.push(format!(
                                "fdm.per_magnet contains override for unknown magnet '{}'",
                                override_name
                            ));
                        }
                    }
                } else if default_cell.is_none() {
                    errors.push(
                        "fdm requires default_cell (or legacy cell) when per_magnet is absent"
                            .to_string(),
                    );
                }
            }
            if let Some(fem) = &hints.fem {
                if fem.gpu_bb_preconditioner.is_some() {
                    if self.backend_policy.requested_backend != BackendTarget::Fem {
                        errors.push(
                            "fem.gpu_bb_preconditioner requires explicit FEM backend".to_string(),
                        );
                    }
                    if !self.study.uses_projected_gradient_bb()
                        && !bb_pipeline::is_gpu_bb_pipeline_carrier(self)
                    {
                        errors.push(
                            "fem.gpu_bb_preconditioner requires projected_gradient_bb relaxation"
                                .to_string(),
                        );
                    }
                }
                if fem.order == 0 {
                    errors.push("fem.order must be >= 1".to_string());
                } else if fem.order > 2 {
                    errors.push("fem.order must be 1 or 2".to_string());
                }
                if fem.hmax <= 0.0 {
                    errors.push("fem.hmax must be positive".to_string());
                }
                if fem.mesh.as_ref().is_some_and(|mesh| mesh.trim().is_empty()) {
                    errors.push("fem.mesh must not be empty when provided".to_string());
                }
            }
            if let Some(hybrid) = &hints.hybrid {
                if hybrid.demag.trim().is_empty() {
                    errors.push("hybrid.demag must not be empty".to_string());
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    pub fn plan_for(
        &self,
        backend_override: Option<BackendTarget>,
    ) -> Result<ExecutionPlanSummary, Vec<String>> {
        self.validate()?;

        let requested_backend = backend_override.unwrap_or(self.backend_policy.requested_backend);
        let execution_mode = self.validation_profile.execution_mode;

        let mut errors = Vec::new();
        match (requested_backend, execution_mode) {
            (BackendTarget::Hybrid, mode) if mode != ExecutionMode::Hybrid => errors
                .push("planning backend 'hybrid' requires execution_mode='hybrid'".to_string()),
            (backend, ExecutionMode::Hybrid) if backend != BackendTarget::Hybrid => errors
                .push("execution_mode='hybrid' can only plan the 'hybrid' backend".to_string()),
            _ => {}
        }
        if !errors.is_empty() {
            return Err(errors);
        }

        let resolved_backend = match requested_backend {
            BackendTarget::Auto => match execution_mode {
                ExecutionMode::Hybrid => BackendTarget::Hybrid,
                ExecutionMode::Strict | ExecutionMode::Extended => BackendTarget::Fdm,
            },
            backend => backend,
        };

        let mut notes = vec![format!(
            "{} energy terms mapped into planning-only execution.",
            self.energy_terms.len()
        )];
        if requested_backend == BackendTarget::Auto {
            notes.push(format!(
                "requested_backend='auto' resolves to '{}' during bootstrap planning",
                resolved_backend.as_str()
            ));
        }

        Ok(ExecutionPlanSummary {
            requested_backend,
            resolved_backend,
            execution_mode,
            notes,
        })
    }
}

#[cfg(test)]
mod absorbing_boundary_tests {
    use super::*;

    #[test]
    fn custom_absorbing_boundary_round_trips_and_rejects_invalid_weights() {
        let mut problem = ProblemIR::bootstrap_example();
        let legacy = serde_json::json!({
            "total_width_m": 4.0,
            "ramp_width_m": 2.0,
            "max_damping": 0.8,
            "faces": ["x-"],
            "profile": "linear",
            "frame": "object"
        });
        let mut layer: AbsorbingBoundaryLayerIR = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(serde_json::to_value(&layer).unwrap(), legacy);
        layer.profile = AbsorbingBoundaryProfileIR::Custom;
        layer.expression = Some("u**3".into());
        let serialized = serde_json::to_value(&layer).unwrap();
        assert_eq!(serialized["profile"], "custom");
        assert_eq!(serialized["expression"], "u**3");
        problem.magnets[0].absorbing_boundary = Some(serde_json::from_value(serialized).unwrap());
        problem.validate().expect("custom ramp is valid");

        for expression in [None, Some("u+1"), Some("u/(u-0.5)"), Some("2*u-u**4")] {
            let Some(AbsorbingBoundaryIR::Legacy(layer)) = &mut problem.magnets[0].absorbing_boundary
            else { panic!("expected legacy layer") };
            layer.expression = expression.map(str::to_string);
            let errors = problem.validate().expect_err("invalid custom ramp should fail");
            assert!(errors.iter().any(|error| error.contains("absorbing_boundary")
                && error.contains("expression")), "{expression:?}: {errors:?}");
        }
    }

    #[test]
    fn invalid_absorbing_boundary_is_rejected_by_problem_validation() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.magnets[0].absorbing_boundary = Some(AbsorbingBoundaryLayerIR {
            total_width_m: 2.0,
            ramp_width_m: 3.0,
            max_damping: -0.1,
            faces: vec![
                AbsorbingBoundaryFaceIR::XPlus,
                AbsorbingBoundaryFaceIR::XPlus,
            ],
            profile: AbsorbingBoundaryProfileIR::Smootherstep,
            frame: AbsorbingBoundaryFrameIR::Object,
            expression: None,
        }.into());

        let errors = problem
            .validate()
            .expect_err("invalid absorbing boundary should fail IR validation");
        assert!(errors
            .iter()
            .any(|error| { error.contains("ramp_width_m must be <= total_width_m") }));
        assert!(errors
            .iter()
            .any(|error| error.contains("max_damping must be finite and >= 0")));
        assert!(errors
            .iter()
            .any(|error| error.contains("faces must not contain duplicates")));
    }
}

fn validate_region_owned_semantics(problem: &ProblemIR, errors: &mut Vec<String>) {
    let geometry_names: BTreeSet<&str> = problem
        .geometry
        .entries
        .iter()
        .map(GeometryEntryIR::name)
        .collect();
    let magnet_names: BTreeSet<&str> = problem
        .magnets
        .iter()
        .map(|magnet| magnet.object_id.as_deref().unwrap_or(magnet.name.as_str()))
        .collect();
    let region_ids: BTreeSet<&str> = problem
        .object_regions
        .iter()
        .map(|region| region.region_id.as_str())
        .collect();
    let region_owner_by_id: BTreeMap<&str, &str> = problem
        .object_regions
        .iter()
        .map(|region| (region.region_id.as_str(), region.owner_object.as_str()))
        .collect();
    let region_enabled_by_id: BTreeMap<&str, bool> = problem
        .object_regions
        .iter()
        .map(|region| (region.region_id.as_str(), region.enabled))
        .collect();

    let mut seen_region_ids = BTreeSet::new();
    let mut seen_region_names = BTreeSet::new();
    for (index, region) in problem.object_regions.iter().enumerate() {
        if region.region_id.trim().is_empty() {
            errors.push(format!(
                "object_regions[{index}] region_id must not be empty"
            ));
        } else if !seen_region_ids.insert(region.region_id.as_str()) {
            errors.push(format!(
                "object_regions[{index}] duplicate region_id '{}'",
                region.region_id
            ));
        }
        validate_magnetic_object_ref(
            &format!("object_regions[{index}].owner_object"),
            region.owner_object.as_str(),
            &geometry_names,
            &magnet_names,
            errors,
        );
        if region.name.trim().is_empty() {
            errors.push(format!("object_regions[{index}] name must not be empty"));
        } else if !seen_region_names.insert((region.owner_object.as_str(), region.name.as_str())) {
            errors.push(format!(
                "object_regions[{index}] duplicate name '{}' for owner '{}'",
                region.name, region.owner_object
            ));
        }
        validate_object_region_shape(index, &region.shape, errors);
        if let Some(mesh_policy) = &region.mesh_policy {
            validate_region_mesh_policy(index, mesh_policy, errors);
        }
        validate_material_transition(
            &format!("object_regions[{index}].material_transition"),
            &region.material_transition,
            errors,
        );
        for (override_index, material_override) in region.material_overrides.iter().enumerate() {
            validate_material_parameter_field(
                &format!("object_regions[{index}].material_overrides[{override_index}]"),
                material_override.parameter,
                &material_override.value,
                errors,
            );
        }
        if let Some(texture_override) = &region.texture_override {
            validate_initial_magnetization(
                &format!("object_regions[{index}].texture_override.initial_magnetization"),
                &texture_override.initial_magnetization,
                errors,
            );
        }
    }

    let mut seen_assignment_ids = BTreeSet::new();
    for (index, assignment) in problem.material_parameter_fields.iter().enumerate() {
        if assignment.assignment_id.trim().is_empty() {
            errors.push(format!(
                "material_parameter_fields[{index}] assignment_id must not be empty"
            ));
        } else if !seen_assignment_ids.insert(assignment.assignment_id.as_str()) {
            errors.push(format!(
                "material_parameter_fields[{index}] duplicate assignment_id '{}'",
                assignment.assignment_id
            ));
        }
        validate_magnetic_object_ref(
            &format!("material_parameter_fields[{index}].owner_object"),
            assignment.owner_object.as_str(),
            &geometry_names,
            &magnet_names,
            errors,
        );
        if let Some(region_id) = assignment.region_id.as_deref() {
            if !region_ids.contains(region_id) {
                errors.push(format!(
                    "material_parameter_fields[{index}] region_id '{}' does not reference an object_region",
                    region_id
                ));
            } else if region_owner_by_id
                .get(region_id)
                .is_some_and(|owner| *owner != assignment.owner_object.as_str())
            {
                errors.push(format!(
                    "material_parameter_fields[{index}] region_id '{}' belongs to a different owner than '{}'",
                    region_id, assignment.owner_object
                ));
            }
        }
        validate_material_parameter_field(
            &format!("material_parameter_fields[{index}]"),
            assignment.parameter,
            &assignment.value,
            errors,
        );
    }

    let mut seen_coupling_ids = BTreeSet::new();
    for (index, coupling) in problem.couplings.iter().enumerate() {
        if coupling.coupling_id.trim().is_empty() {
            errors.push(format!("couplings[{index}] coupling_id must not be empty"));
        } else if !seen_coupling_ids.insert(coupling.coupling_id.as_str()) {
            errors.push(format!(
                "couplings[{index}] duplicate coupling_id '{}'",
                coupling.coupling_id
            ));
        }
        validate_coupling_endpoint(
            &format!("couplings[{index}].source"),
            &coupling.source,
            &geometry_names,
            &magnet_names,
            &region_ids,
            &region_owner_by_id,
            &region_enabled_by_id,
            coupling.enabled,
            errors,
        );
        validate_coupling_endpoint(
            &format!("couplings[{index}].target"),
            &coupling.target,
            &geometry_names,
            &magnet_names,
            &region_ids,
            &region_owner_by_id,
            &region_enabled_by_id,
            coupling.enabled,
            errors,
        );
        match (&coupling.kind, &coupling.parameters) {
            (
                CouplingKindIR::Exchange,
                CouplingParametersIR::Exchange {
                    mode,
                    scale,
                    inter_exchange,
                },
            ) => {
                if scale.is_some_and(|value| !value.is_finite() || value < 0.0) {
                    errors.push(format!(
                        "couplings[{index}] exchange scale must be finite and >= 0"
                    ));
                }
                match mode {
                    ExchangeCouplingModeIR::HarmonicMean if inter_exchange.is_some() => {
                        errors.push(format!(
                            "couplings[{index}] harmonic_mean exchange must not define inter_exchange"
                        ));
                    }
                    ExchangeCouplingModeIR::Explicit => {
                        if !inter_exchange.is_some_and(f64::is_finite) {
                            errors.push(format!(
                                "couplings[{index}] explicit exchange requires finite inter_exchange"
                            ));
                        }
                    }
                    _ => {}
                }
            }
            (
                CouplingKindIR::InterlayerExchange,
                CouplingParametersIR::InterlayerExchangeTable { binding, law },
            ) => {
                if let Err(message) = law.validate_binding(binding, |id| {
                    let mut matches = problem.physics_objects.iter().filter(|o| o.object_id == id);
                    matches!(matches.next(), Some(obj) if obj.object_type == PhysicsObjectTypeIR::Conductor)
                        && matches.next().is_none()
                }) {
                    errors.push(format!("couplings[{index}] '{}': {message}", coupling.coupling_id));
                }
                if !matches!(coupling.source, CouplingEndpointIR::Surface { .. })
                    || !matches!(coupling.target, CouplingEndpointIR::Surface { .. })
                {
                    errors.push(format!("couplings[{index}] tabulated IEC endpoints must be surfaces"));
                }
            }
            (CouplingKindIR::Rkky, CouplingParametersIR::Rkky { j1 })
            | (
                CouplingKindIR::InterlayerExchange,
                CouplingParametersIR::InterlayerExchange { j1, .. },
            ) => {
                if !j1.is_finite() {
                    errors.push(format!("couplings[{index}] J1 must be finite"));
                }
                if let CouplingParametersIR::InterlayerExchange { binding: Some(binding), j2, .. } =
                    &coupling.parameters
                {
                    if let Err(message) = binding.validate(*j2, &problem.physics_objects) {
                        errors.push(format!("couplings[{index}] '{}': {message}", coupling.coupling_id));
                    }
                }
                if let CouplingParametersIR::InterlayerExchange { j2: Some(j2), .. } =
                    &coupling.parameters
                {
                    if !j2.is_finite() {
                        errors.push(format!("couplings[{index}] J2 must be finite"));
                    }
                }
                if !matches!(coupling.source, CouplingEndpointIR::Surface { .. })
                    || !matches!(coupling.target, CouplingEndpointIR::Surface { .. })
                {
                    errors.push(format!(
                        "couplings[{index}] rkky/interlayer_exchange endpoints must be surfaces"
                    ));
                }
            }
            _ => errors.push(format!(
                "couplings[{index}] kind and parameters kind must match"
            )),
        }
    }

    validate_region_owned_material_conflicts(problem, errors);
}

fn validate_initial_magnetization(
    path: &str,
    initial_magnetization: &InitialMagnetizationIR,
    errors: &mut Vec<String>,
) {
    match initial_magnetization {
        InitialMagnetizationIR::Uniform { .. } => {}
        InitialMagnetizationIR::RandomSeeded { seed } => {
            if *seed == 0 {
                errors.push(format!("{path} random_seeded seed must be positive"));
            }
        }
        InitialMagnetizationIR::SampledField { values } => {
            if values.is_empty() {
                errors.push(format!("{path} sampled_field values must not be empty"));
            }
        }
        InitialMagnetizationIR::PresetTexture {
            preset_kind,
            mapping,
            ..
        } => {
            if preset_kind.trim().is_empty() {
                errors.push(format!(
                    "{path} preset_texture preset_kind must not be empty"
                ));
            }
            validate_texture_mapping_axis_extent(
                mapping,
                &format!("{path} preset_texture mapping"),
                errors,
            );
        }
    }
}

fn validate_texture_mapping_axis_extent(
    mapping: &TextureMappingIR,
    context: &str,
    errors: &mut Vec<String>,
) {
    let raw_mode = mapping
        .axis_extent_mode
        .as_deref()
        .map(str::trim)
        .unwrap_or("");
    if raw_mode.is_empty() || raw_mode.eq_ignore_ascii_case("uniform") {
        return;
    }
    if raw_mode.eq_ignore_ascii_case("thickness") {
        match mapping.axis_thickness_m {
            Some(thickness) if thickness.is_finite() && thickness > 0.0 => {}
            _ => errors.push(format!(
                "{context}.axis_thickness_m must be finite and positive when axis_extent_mode == 'thickness'"
            )),
        }
    } else {
        errors.push(format!(
            "{context}.axis_extent_mode '{raw_mode}' is unsupported; expected 'uniform' or 'thickness'"
        ));
    }
}

fn validate_region_owned_material_conflicts(problem: &ProblemIR, errors: &mut Vec<String>) {
    #[derive(Clone)]
    struct MaterialSupport {
        source: String,
        owner_object: String,
        region_id: Option<String>,
        parameter: MaterialParameterNameIR,
        priority: i32,
    }

    fn supports_overlap(left: &MaterialSupport, right: &MaterialSupport) -> bool {
        left.owner_object == right.owner_object
            && left.parameter == right.parameter
            && left.priority == right.priority
            && (left.region_id.is_none()
                || right.region_id.is_none()
                || left.region_id == right.region_id)
    }

    let mut supports = Vec::new();
    let enabled_region_ids = problem
        .object_regions
        .iter()
        .filter(|region| region.enabled)
        .map(|region| region.region_id.as_str())
        .collect::<BTreeSet<_>>();
    for (region_index, region) in problem.object_regions.iter().enumerate() {
        if !region.enabled {
            continue;
        }
        for (override_index, material_override) in region.material_overrides.iter().enumerate() {
            supports.push(MaterialSupport {
                source: format!(
                    "object_regions[{region_index}].material_overrides[{override_index}]"
                ),
                owner_object: region.owner_object.clone(),
                region_id: Some(region.region_id.clone()),
                parameter: material_override.parameter,
                priority: material_override.priority,
            });
        }
    }
    for (assignment_index, assignment) in problem.material_parameter_fields.iter().enumerate() {
        if assignment
            .region_id
            .as_deref()
            .is_some_and(|region_id| !enabled_region_ids.contains(region_id))
        {
            continue;
        }
        supports.push(MaterialSupport {
            source: format!("material_parameter_fields[{assignment_index}]"),
            owner_object: assignment.owner_object.clone(),
            region_id: assignment.region_id.clone(),
            parameter: assignment.parameter,
            priority: assignment.priority,
        });
    }

    for left_index in 0..supports.len() {
        for right_index in (left_index + 1)..supports.len() {
            let left = &supports[left_index];
            let right = &supports[right_index];
            if supports_overlap(left, right) {
                errors.push(format!(
                    "region-owned material parameter conflict: {} and {} both assign {:?} on overlapping support at priority {}; use distinct priorities",
                    left.source, right.source, left.parameter, left.priority
                ));
            }
        }
    }
}

fn validate_magnetic_object_ref(
    path: &str,
    object: &str,
    geometry_names: &BTreeSet<&str>,
    magnet_names: &BTreeSet<&str>,
    errors: &mut Vec<String>,
) {
    if object.trim().is_empty() {
        errors.push(format!("{path} must not be empty"));
    } else if is_airbox_name(object) {
        errors.push(format!("{path} must be magnetic, not airbox"));
    } else if !geometry_names.contains(object) && !magnet_names.contains(object) {
        errors.push(format!(
            "{path} '{}' does not reference a known geometry or magnet",
            object
        ));
    }
}

fn validate_object_region_shape(index: usize, shape: &RegionShapeIR, errors: &mut Vec<String>) {
    match shape {
        RegionShapeIR::Box { size, center } => {
            if size.iter().any(|value| !value.is_finite() || *value <= 0.0) {
                errors.push(format!(
                    "object_regions[{index}] box size components must be finite and > 0"
                ));
            }
            if !vector_is_finite(center) {
                errors.push(format!(
                    "object_regions[{index}] box center must contain finite values"
                ));
            }
        }
        RegionShapeIR::Cylinder {
            radius,
            height,
            center,
            axis,
        } => {
            if !radius.is_finite() || *radius <= 0.0 {
                errors.push(format!(
                    "object_regions[{index}] cylinder radius must be finite and > 0"
                ));
            }
            if !height.is_finite() || *height <= 0.0 {
                errors.push(format!(
                    "object_regions[{index}] cylinder height must be finite and > 0"
                ));
            }
            if !vector_is_finite(center) {
                errors.push(format!(
                    "object_regions[{index}] cylinder center must contain finite values"
                ));
            }
            if !vector_is_finite(axis) || vector_norm_sq(axis) <= 1e-30 {
                errors.push(format!(
                    "object_regions[{index}] cylinder axis must be finite and non-zero"
                ));
            }
        }
        RegionShapeIR::Sphere { radius, center } => {
            if !radius.is_finite() || *radius <= 0.0 {
                errors.push(format!(
                    "object_regions[{index}] sphere radius must be finite and > 0"
                ));
            }
            if !vector_is_finite(center) {
                errors.push(format!(
                    "object_regions[{index}] sphere center must contain finite values"
                ));
            }
        }
        RegionShapeIR::Csg { expression } => {
            if expression.name().trim().is_empty() {
                errors.push(format!(
                    "object_regions[{index}] csg expression name must not be empty"
                ));
            }
            validate_geometry_entry(expression, 0, errors);
        }
    }
}

fn validate_geometry_for_backend(
    geometry: &GeometryEntryIR,
    backend: BackendTarget,
    errors: &mut Vec<String>,
) {
    validate_geometry_entry(geometry, 0, errors);
    if matches!(backend, BackendTarget::Fdm | BackendTarget::Hybrid) && geometry.contains_woodpile() {
        errors.push(format!(
            "Woodpile geometry '{}' requires FEM. FDM and hybrid are unsupported.",
            geometry.name()
        ));
    }
}

fn validate_geometry_entry(geometry: &GeometryEntryIR, depth: usize, errors: &mut Vec<String>) {
    if depth > 64 {
        errors.push(format!(
            "geometry '{}' exceeds maximum CSG nesting depth (64)",
            geometry.name()
        ));
        return;
    }
    match geometry {
        GeometryEntryIR::ImportedGeometry {
            name,
            source,
            format,
            scale,
        } => {
            if name.trim().is_empty() {
                errors.push("imported geometry name must not be empty".to_string());
            }
            if source.trim().is_empty() {
                errors.push(format!("geometry '{}' source must not be empty", name));
            }
            if !scale.is_positive() {
                errors.push(format!("geometry '{}' scale must be positive", name));
            }
            if format.trim().is_empty() {
                errors.push(format!("geometry '{}' format must not be empty", name));
            }
        }
        GeometryEntryIR::Box { name, size } => {
            if name.trim().is_empty() {
                errors.push("box geometry name must not be empty".to_string());
            }
            if size
                .iter()
                .any(|component| !component.is_finite() || *component <= 0.0)
            {
                errors.push(format!(
                    "box geometry '{}' size components must be finite and positive",
                    name
                ));
            }
        }
        GeometryEntryIR::Cylinder {
            name,
            radius,
            height,
            axis,
        } => {
            if name.trim().is_empty() {
                errors.push("cylinder geometry name must not be empty".to_string());
            }
            if !radius.is_finite() || *radius <= 0.0 {
                errors.push(format!(
                    "cylinder geometry '{}' radius must be finite and positive",
                    name
                ));
            }
            if !height.is_finite() || *height <= 0.0 {
                errors.push(format!(
                    "cylinder geometry '{}' height must be finite and positive",
                    name
                ));
            }
            if axis.iter().any(|component| !component.is_finite()) {
                errors.push(format!(
                    "cylinder geometry '{}' axis must contain finite values",
                    name
                ));
            } else {
                let norm_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
                if !norm_sq.is_finite() || norm_sq <= 1e-30 {
                    errors.push(format!(
                        "cylinder geometry '{}' axis must be non-zero",
                        name
                    ));
                }
            }
        }
        GeometryEntryIR::SinWaveguide {
            name,
            length,
            width,
            height,
            period,
            amplitude,
            phase,
            z0,
        } => {
            if name.trim().is_empty() {
                errors.push("sin_waveguide geometry name must not be empty".to_string());
            }
            if !length.is_finite() || *length <= 0.0 {
                errors.push(format!(
                    "sin_waveguide geometry '{}' length must be finite and positive",
                    name
                ));
            }
            if !width.is_finite() || *width <= 0.0 {
                errors.push(format!(
                    "sin_waveguide geometry '{}' width must be finite and positive",
                    name
                ));
            }
            if !height.is_finite() || *height <= 0.0 {
                errors.push(format!(
                    "sin_waveguide geometry '{}' height must be finite and positive",
                    name
                ));
            }
            if !period.is_finite() || *period <= 0.0 {
                errors.push(format!(
                    "sin_waveguide geometry '{}' period must be finite and positive",
                    name
                ));
            }
            if !amplitude.is_finite() {
                errors.push(format!(
                    "sin_waveguide geometry '{}' amplitude must be finite",
                    name
                ));
            }
            if !phase.is_finite() {
                errors.push(format!(
                    "sin_waveguide geometry '{}' phase must be finite",
                    name
                ));
            }
            if !z0.is_finite() {
                errors.push(format!(
                    "sin_waveguide geometry '{}' z0 must be finite",
                    name
                ));
            }
        }
        GeometryEntryIR::ArchWaveguide {
            name,
            length,
            width,
            height,
            arch_height,
            z0,
        } => {
            if name.trim().is_empty() {
                errors.push("arch_waveguide geometry name must not be empty".to_string());
            }
            if !length.is_finite() || *length <= 0.0 {
                errors.push(format!(
                    "arch_waveguide geometry '{}' length must be finite and positive",
                    name
                ));
            }
            if !width.is_finite() || *width <= 0.0 {
                errors.push(format!(
                    "arch_waveguide geometry '{}' width must be finite and positive",
                    name
                ));
            }
            if !height.is_finite() || *height <= 0.0 {
                errors.push(format!(
                    "arch_waveguide geometry '{}' height must be finite and positive",
                    name
                ));
            }
            if !arch_height.is_finite() {
                errors.push(format!(
                    "arch_waveguide geometry '{}' arch_height must be finite",
                    name
                ));
            }
            if !z0.is_finite() {
                errors.push(format!(
                    "arch_waveguide geometry '{}' z0 must be finite",
                    name
                ));
            }
        }
        GeometryEntryIR::Woodpile { name, spec } => {
            if name.trim().is_empty() {
                errors.push("Woodpile geometry name must not be empty".into());
            }
            if let Err(message) = spec.validate_topology() {
                errors.push(format!("geometry '{name}': {message}"));
            }
        }
        GeometryEntryIR::WrinkleShell {
            name,
            width,
            period_y,
            thickness,
            profile_expr,
            membrane_strain,
            c13_over_c33,
            z0,
        } => {
            if name.trim().is_empty() {
                errors.push("wrinkle_shell geometry name must not be empty".to_string());
            }
            if !width.is_finite() || *width <= 0.0 {
                errors.push(format!(
                    "wrinkle_shell geometry '{}' width must be finite and positive",
                    name
                ));
            }
            if !period_y.is_finite() || *period_y <= 0.0 {
                errors.push(format!(
                    "wrinkle_shell geometry '{}' period_y must be finite and positive",
                    name
                ));
            }
            if !thickness.is_finite() || *thickness <= 0.0 {
                errors.push(format!(
                    "wrinkle_shell geometry '{}' thickness must be finite and positive",
                    name
                ));
            }
            if profile_expr.trim().is_empty() {
                errors.push(format!(
                    "wrinkle_shell geometry '{}' profile_expr must not be empty",
                    name
                ));
            }
            if !membrane_strain.is_finite() {
                errors.push(format!(
                    "wrinkle_shell geometry '{}' membrane_strain must be finite",
                    name
                ));
            }
            if !c13_over_c33.is_finite() {
                errors.push(format!(
                    "wrinkle_shell geometry '{}' c13_over_c33 must be finite",
                    name
                ));
            }
            if !z0.is_finite() {
                errors.push(format!(
                    "wrinkle_shell geometry '{}' z0 must be finite",
                    name
                ));
            }
        }
        GeometryEntryIR::MicrostripAntenna {
            r#loop,
            name,
            length_m,
            thickness_m,
            conductivity_s_per_m,
            transform,
            stations,
            return_width_m,
            return_offset_m,
            conductors,
            terminal_faces,
        } => {
            if let Some(loop_geometry) = r#loop {
                errors.extend(loop_geometry.validation_errors());
                if !return_offset_m.is_finite() || *return_offset_m <= 0.0 {
                    errors.push("closed microstrip loop requires positive return offset".into());
                }
                if let (Some(inlet), Some(outlet)) = (stations.first(), stations.last()) {
                    for (width, offset, signal_width) in [
                        (
                            loop_geometry.inlet_connection_width_m,
                            loop_geometry.inlet_connection_offset_v_m,
                            inlet.signal_width_m,
                        ),
                        (
                            loop_geometry.outlet_connection_width_m,
                            loop_geometry.outlet_connection_offset_v_m,
                            outlet.signal_width_m,
                        ),
                    ] {
                        if [signal_width, *return_width_m].iter().any(|target| {
                            (offset + width / 2.0).min(*target / 2.0)
                                <= (offset - width / 2.0).max(-*target / 2.0)
                        }) {
                            errors.push(
                                "microstrip bridge must contact signal and return with positive area"
                                    .into(),
                            );
                        }
                    }
                }

                if loop_geometry.inlet_connection_part_id == loop_geometry.outlet_connection_part_id
                    || conductors.iter().any(|part| {
                        part.id == loop_geometry.inlet_connection_part_id
                            || part.id == loop_geometry.outlet_connection_part_id
                    })
                {
                    errors.push(
                        "microstrip bridge IDs must be distinct from signal and return".into(),
                    );
                }
            }
            antenna::validate_microstrip_geometry(
                name,
                *length_m,
                *thickness_m,
                *conductivity_s_per_m,
                transform,
                stations,
                *return_width_m,
                *return_offset_m,
                conductors,
                terminal_faces,
                errors,
            );
        }
        GeometryEntryIR::CpwAntenna {
            name,
            length_m,
            thickness_m,
            conductivity_s_per_m,
            transform,
            stations,
            conductors,
            terminal_faces,
            r#loop,
        } => {
            if let Some(loop_geometry) = r#loop {
                errors.extend(loop_geometry.validation_errors());
                if conductors.iter().any(|part| {
                    part.id == loop_geometry.inlet_connection_part_id
                        || part.id == loop_geometry.outlet_connection_part_id
                }) {
                    errors.push("CPW connection IDs must be distinct from every conductor".into());
                }
            }
            antenna::validate_cpw_geometry(
                name,
                *length_m,
                *thickness_m,
                *conductivity_s_per_m,
                transform,
                stations,
                conductors,
                terminal_faces,
                errors,
            );
        }
        GeometryEntryIR::Ellipsoid { name, radii } => {
            if name.trim().is_empty() {
                errors.push("ellipsoid geometry name must not be empty".to_string());
            }
            if radii
                .iter()
                .any(|component| !component.is_finite() || *component <= 0.0)
            {
                errors.push(format!(
                    "ellipsoid geometry '{}' radii must be finite and positive",
                    name
                ));
            }
        }
        GeometryEntryIR::Sphere { name, radius } => {
            if name.trim().is_empty() {
                errors.push("sphere geometry name must not be empty".to_string());
            }
            if !radius.is_finite() || *radius <= 0.0 {
                errors.push(format!(
                    "sphere geometry '{}' radius must be finite and positive",
                    name
                ));
            }
        }
        GeometryEntryIR::Ellipse {
            name,
            radii,
            height,
        } => {
            if name.trim().is_empty() {
                errors.push("ellipse geometry name must not be empty".to_string());
            }
            if radii
                .iter()
                .any(|component| !component.is_finite() || *component <= 0.0)
            {
                errors.push(format!(
                    "ellipse geometry '{}' radii must be finite and positive",
                    name
                ));
            }
            if !height.is_finite() || *height <= 0.0 {
                errors.push(format!(
                    "ellipse geometry '{}' height must be finite and positive",
                    name
                ));
            }
        }
        GeometryEntryIR::Difference { name, base, tool } => {
            if name.trim().is_empty() {
                errors.push("difference geometry name must not be empty".to_string());
            }
            validate_geometry_entry(base, depth + 1, errors);
            validate_geometry_entry(tool, depth + 1, errors);
        }
        GeometryEntryIR::Union { name, a, b } => {
            if name.trim().is_empty() {
                errors.push("union geometry name must not be empty".to_string());
            }
            validate_geometry_entry(a, depth + 1, errors);
            validate_geometry_entry(b, depth + 1, errors);
        }
        GeometryEntryIR::Intersection { name, a, b } => {
            if name.trim().is_empty() {
                errors.push("intersection geometry name must not be empty".to_string());
            }
            validate_geometry_entry(a, depth + 1, errors);
            validate_geometry_entry(b, depth + 1, errors);
        }
        GeometryEntryIR::Translate { name, base, by } => {
            if name.trim().is_empty() {
                errors.push("translate geometry name must not be empty".to_string());
            }
            if by.iter().any(|component| !component.is_finite()) {
                errors.push(format!(
                    "translate geometry '{}' translation vector must contain finite values",
                    name
                ));
            }
            validate_geometry_entry(base, depth + 1, errors);
        }
        GeometryEntryIR::Transform {
            name,
            child,
            translation,
            rotation_quat,
            scale,
            pivot,
        } => {
            if name.trim().is_empty() {
                errors.push("transform geometry name must not be empty".to_string());
            }
            if translation.iter().any(|component| !component.is_finite()) {
                errors.push(format!(
                    "transform geometry '{}' translation must contain finite values",
                    name
                ));
            }
            if rotation_quat.iter().any(|component| !component.is_finite()) {
                errors.push(format!(
                    "transform geometry '{}' rotation_quat must contain finite values",
                    name
                ));
            } else {
                let q_norm_sq = rotation_quat[0] * rotation_quat[0]
                    + rotation_quat[1] * rotation_quat[1]
                    + rotation_quat[2] * rotation_quat[2]
                    + rotation_quat[3] * rotation_quat[3];
                if !q_norm_sq.is_finite() || q_norm_sq <= 1e-24 {
                    errors.push(format!(
                        "transform geometry '{}' rotation_quat must be non-zero",
                        name
                    ));
                }
            }
            if scale
                .iter()
                .any(|component| !component.is_finite() || *component <= 0.0)
            {
                errors.push(format!(
                    "transform geometry '{}' scale components must be finite and positive",
                    name
                ));
            }
            if pivot.iter().any(|component| !component.is_finite()) {
                errors.push(format!(
                    "transform geometry '{}' pivot must contain finite values",
                    name
                ));
            }
            validate_geometry_entry(child, depth + 1, errors);
        }
        GeometryEntryIR::SlicePlane {
            name,
            child,
            plane_origin,
            plane_normal,
            keep_side,
        } => {
            if name.trim().is_empty() {
                errors.push("slice_plane geometry name must not be empty".to_string());
            }
            if plane_origin.iter().any(|component| !component.is_finite()) {
                errors.push(format!(
                    "slice_plane geometry '{}' plane_origin must contain finite values",
                    name
                ));
            }
            if plane_normal.iter().any(|component| !component.is_finite()) {
                errors.push(format!(
                    "slice_plane geometry '{}' plane_normal must contain finite values",
                    name
                ));
            } else {
                let norm_sq = plane_normal[0] * plane_normal[0]
                    + plane_normal[1] * plane_normal[1]
                    + plane_normal[2] * plane_normal[2];
                if !norm_sq.is_finite() || norm_sq <= 1e-24 {
                    errors.push(format!(
                        "slice_plane geometry '{}' plane_normal must be non-zero",
                        name
                    ));
                }
            }
            if !matches!(keep_side.as_str(), "positive" | "negative") {
                errors.push(format!(
                    "slice_plane geometry '{}' keep_side must be 'positive' or 'negative'",
                    name
                ));
            }
            validate_geometry_entry(child, depth + 1, errors);
        }
        GeometryEntryIR::Cone {
            name,
            radius_bottom,
            radius_top,
            height,
            axis,
        } => {
            if name.trim().is_empty() {
                errors.push("cone geometry name must not be empty".to_string());
            }
            if !radius_bottom.is_finite() || *radius_bottom < 0.0 {
                errors.push(format!(
                    "cone geometry '{}' radius_bottom must be finite and >= 0",
                    name
                ));
            }
            if !radius_top.is_finite() || *radius_top < 0.0 {
                errors.push(format!(
                    "cone geometry '{}' radius_top must be finite and >= 0",
                    name
                ));
            }
            if radius_bottom.is_finite()
                && radius_top.is_finite()
                && *radius_bottom <= 0.0
                && *radius_top <= 0.0
            {
                errors.push(format!(
                    "cone geometry '{}' requires at least one positive radius",
                    name
                ));
            }
            if !height.is_finite() || *height <= 0.0 {
                errors.push(format!(
                    "cone geometry '{}' height must be finite and positive",
                    name
                ));
            }
            if axis.iter().any(|component| !component.is_finite()) {
                errors.push(format!(
                    "cone geometry '{}' axis must contain finite values",
                    name
                ));
            } else {
                let norm_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
                if !norm_sq.is_finite() || norm_sq <= 1e-24 {
                    errors.push(format!("cone geometry '{}' axis must be non-zero", name));
                }
            }
        }
        GeometryEntryIR::Torus {
            name,
            major_radius,
            minor_radius,
            axis,
        } => {
            if name.trim().is_empty() {
                errors.push("torus geometry name must not be empty".to_string());
            }
            if !major_radius.is_finite() || *major_radius <= 0.0 {
                errors.push(format!(
                    "torus geometry '{}' major_radius must be finite and positive",
                    name
                ));
            }
            if !minor_radius.is_finite() || *minor_radius <= 0.0 {
                errors.push(format!(
                    "torus geometry '{}' minor_radius must be finite and positive",
                    name
                ));
            }
            if major_radius.is_finite()
                && minor_radius.is_finite()
                && *minor_radius >= *major_radius
            {
                errors.push(format!(
                    "torus geometry '{}' minor_radius must be strictly less than major_radius",
                    name
                ));
            }
            if axis.iter().any(|component| !component.is_finite()) {
                errors.push(format!(
                    "torus geometry '{}' axis must contain finite values",
                    name
                ));
            } else {
                let norm_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
                if !norm_sq.is_finite() || norm_sq <= 1e-24 {
                    errors.push(format!("torus geometry '{}' axis must be non-zero", name));
                }
            }
        }
        GeometryEntryIR::PolygonPrism {
            name,
            vertices_xy,
            thickness,
        } => {
            if name.trim().is_empty() {
                errors.push("polygon_prism geometry name must not be empty".to_string());
            }
            if vertices_xy.len() < 3 {
                errors.push(format!(
                    "polygon_prism geometry '{}' requires at least 3 vertices",
                    name
                ));
            }
            let all_finite = vertices_xy
                .iter()
                .all(|vertex| vertex[0].is_finite() && vertex[1].is_finite());
            if !all_finite {
                errors.push(format!(
                    "polygon_prism geometry '{}' vertices_xy must contain finite coordinates",
                    name
                ));
            } else if vertices_xy.len() >= 3 {
                let mut doubled_area = 0.0;
                for index in 0..vertices_xy.len() {
                    let a = vertices_xy[index];
                    let b = vertices_xy[(index + 1) % vertices_xy.len()];
                    doubled_area += a[0] * b[1] - b[0] * a[1];
                }
                if !doubled_area.is_finite() || doubled_area.abs() <= 1e-30 {
                    errors.push(format!(
                        "polygon_prism geometry '{}' vertices_xy must enclose non-zero area",
                        name
                    ));
                }
            }
            if !thickness.is_finite() || *thickness <= 0.0 {
                errors.push(format!(
                    "polygon_prism geometry '{}' thickness must be finite and positive",
                    name
                ));
            }
        }
        GeometryEntryIR::Xor { name, left, right } => {
            if name.trim().is_empty() {
                errors.push("xor geometry name must not be empty".to_string());
            }
            validate_geometry_entry(left, depth + 1, errors);
            validate_geometry_entry(right, depth + 1, errors);
        }
        GeometryEntryIR::Array3D {
            name,
            child,
            axes,
            ..
        } => {
            if name.trim().is_empty() {
                errors.push("array_3d geometry name must not be empty".to_string());
            }
            let expected_axes = ["x", "y", "z"];
            let mut seen_axes = BTreeSet::new();
            let mut total_instances: usize = 1;
            let mut overflowed = false;
            for (idx, axis_spec) in axes.iter().enumerate() {
                let axis_lower = axis_spec.axis.trim().to_ascii_lowercase();
                if !matches!(axis_lower.as_str(), "x" | "y" | "z") {
                    errors.push(format!(
                        "array_3d geometry '{}' axes[{}] has invalid axis '{}' (expected x, y, or z)",
                        name, idx, axis_spec.axis
                    ));
                } else if !seen_axes.insert(axis_lower) {
                    errors.push(format!(
                        "array_3d geometry '{}' has duplicate axis '{}'",
                        name, axis_spec.axis
                    ));
                }
                if axis_spec.count == 0 || axis_spec.count > MAX_ARRAY_AXIS_COUNT {
                    errors.push(format!(
                        "array_3d geometry '{}' axis '{}' count ({}) must be in 1..={}",
                        name, axis_spec.axis, axis_spec.count, MAX_ARRAY_AXIS_COUNT
                    ));
                }
                if !axis_spec.pitch_m.is_finite() {
                    errors.push(format!(
                        "array_3d geometry '{}' axis '{}' pitch_m must be finite",
                        name, axis_spec.axis
                    ));
                }
                if !axis_spec.relative_factor.is_finite() {
                    errors.push(format!(
                        "array_3d geometry '{}' axis '{}' relative_factor must be finite",
                        name, axis_spec.axis
                    ));
                }
                if !axis_spec.gap_m.is_finite() {
                    errors.push(format!(
                        "array_3d geometry '{}' axis '{}' gap_m must be finite",
                        name, axis_spec.axis
                    ));
                }
                if axis_spec.step_translation_extra_m.iter().any(|v| !v.is_finite()) {
                    errors.push(format!(
                        "array_3d geometry '{}' axis '{}' step_translation_extra_m must contain finite values",
                        name, axis_spec.axis
                    ));
                }
                if axis_spec.step_rotation_euler_deg.iter().any(|v| !v.is_finite()) {
                    errors.push(format!(
                        "array_3d geometry '{}' axis '{}' step_rotation_euler_deg must contain finite values",
                        name, axis_spec.axis
                    ));
                }
                if axis_spec
                    .step_scale_factor
                    .iter()
                    .any(|v| !v.is_finite() || *v <= 0.0)
                {
                    errors.push(format!(
                        "array_3d geometry '{}' axis '{}' step_scale_factor components must be finite and positive",
                        name, axis_spec.axis
                    ));
                }
                let eff_count = if axis_spec.enabled {
                    axis_spec.count.max(1) as usize
                } else {
                    1
                };
                if !overflowed {
                    match total_instances.checked_mul(eff_count) {
                        Some(next) => total_instances = next,
                        None => {
                            overflowed = true;
                            errors.push(format!(
                                "array_3d geometry '{}' total instance count overflowed",
                                name
                            ));
                        }
                    }
                }
            }
            if seen_axes.len() == 3 {
                for expected in expected_axes {
                    if !seen_axes.contains(expected) {
                        errors.push(format!(
                            "array_3d geometry '{}' is missing axis '{}'",
                            name, expected
                        ));
                    }
                }
            }
            if !overflowed && total_instances > MAX_ARRAY_INSTANCES_FDM {
                errors.push(format!(
                    "array_3d geometry '{}' total instances ({}) exceeds MAX_ARRAY_INSTANCES_FDM ({})",
                    name, total_instances, MAX_ARRAY_INSTANCES_FDM
                ));
            }
            validate_geometry_entry(child, depth + 1, errors);
        }
    }
}

fn validate_region_mesh_policy(
    index: usize,
    policy: &RegionMeshPolicyIR,
    errors: &mut Vec<String>,
) {
    if policy
        .maximum_element_size
        .is_some_and(|value| !value.is_finite() || value <= 0.0)
    {
        errors.push(format!(
            "object_regions[{index}] mesh_policy.maximum_element_size must be finite and > 0"
        ));
    }
    if policy
        .minimum_element_size
        .is_some_and(|value| !value.is_finite() || value <= 0.0)
    {
        errors.push(format!(
            "object_regions[{index}] mesh_policy.minimum_element_size must be finite and > 0"
        ));
    }
    if policy
        .transition_distance
        .is_some_and(|value| !value.is_finite() || value < 0.0)
    {
        errors.push(format!(
            "object_regions[{index}] mesh_policy.transition_distance must be finite and >= 0"
        ));
    }
    if policy.order.is_some_and(|order| order == 0) {
        errors.push(format!(
            "object_regions[{index}] mesh_policy.order must be >= 1"
        ));
    }
}

fn validate_material_transition(
    path: &str,
    transition: &Option<MaterialTransitionSpecIR>,
    errors: &mut Vec<String>,
) {
    match transition {
        Some(MaterialTransitionSpecIR::MeshRelative { cells, .. }) if *cells == 0 => {
            errors.push(format!("{path}.cells must be >= 1"));
        }
        Some(MaterialTransitionSpecIR::Metric { width, .. })
            if !width.is_finite() || *width <= 0.0 =>
        {
            errors.push(format!("{path}.width must be finite and > 0"));
        }
        _ => {}
    }
}

pub(crate) fn validate_material_parameter_field(
    path: &str,
    parameter: MaterialParameterNameIR,
    field: &MaterialParameterFieldIR,
    errors: &mut Vec<String>,
) {
    if let Err(error) = field.validate_unit(parameter) {
        errors.push(format!("{path}: {error}"));
    }
    match field {
        MaterialParameterFieldIR::Constant { value, .. } => {
            if let Some(number) = value.as_f64() {
                if parameter.is_vector_parameter() {
                    errors.push(format!(
                        "{path} constant value for {parameter:?} must be a 3-vector"
                    ));
                } else {
                    validate_material_parameter_number(path, parameter, number, errors);
                }
            } else if parameter.is_vector_parameter() {
                let Some(arr) = value.as_array().filter(|a| a.len() == 3) else {
                    errors.push(format!(
                        "{path} constant value for {parameter:?} must be a finite non-zero 3-vector"
                    ));
                    return;
                };
                let mut vec = [0.0; 3];
                for (i, v) in arr.iter().enumerate() {
                    let Some(num) = v.as_f64().filter(|x| x.is_finite()) else {
                        errors.push(format!(
                            "{path} constant value[{i}] for {parameter:?} must be finite numeric"
                        ));
                        return;
                    };
                    vec[i] = num;
                }
                let norm_sq = vec[0] * vec[0] + vec[1] * vec[1] + vec[2] * vec[2];
                if norm_sq <= 1e-24 {
                    errors.push(format!(
                        "{path} constant vector for {parameter:?} must have norm > 1e-12"
                    ));
                }
            } else {
                errors.push(format!("{path} constant value must be numeric"));
            }
        }
        MaterialParameterFieldIR::Linear { base, gradient, .. } => {
            if parameter.is_vector_parameter() {
                errors.push(format!(
                    "{path} linear field is scalar and cannot be used for {parameter:?}"
                ));
            } else {
                validate_material_parameter_number(path, parameter, *base, errors);
                if !vector_is_finite(gradient) {
                    errors.push(format!("{path} linear gradient must contain finite values"));
                }
            }
        }
        MaterialParameterFieldIR::Radial {
            center,
            radius,
            inside,
            outside,
            ..
        } => {
            if parameter.is_vector_parameter() {
                errors.push(format!(
                    "{path} radial field is scalar and cannot be used for {parameter:?}"
                ));
            } else {
                if !vector_is_finite(center) {
                    errors.push(format!("{path} radial center must contain finite values"));
                }
                if !radius.is_finite() || *radius <= 0.0 {
                    errors.push(format!("{path} radial radius must be finite and > 0"));
                }
                validate_material_parameter_number(path, parameter, *inside, errors);
                validate_material_parameter_number(path, parameter, *outside, errors);
            }
        }
        MaterialParameterFieldIR::Sampled {
            asset_id,
            component_count,
            unit,
            ..
        } => {
            if asset_id.trim().is_empty() {
                errors.push(format!("{path} sampled asset_id must not be empty"));
            }
            let expected_components = if parameter.is_vector_parameter() { 3 } else { 1 };
            if *component_count != expected_components {
                errors.push(format!(
                    "{path} sampled component_count must be {expected_components} for {parameter:?}, got {component_count}"
                ));
            }
            if unit.trim().is_empty() {
                errors.push(format!("{path} sampled unit must not be empty"));
            }
        }
        MaterialParameterFieldIR::Function { .. } => {
            // The values depend on the sample points: the planner checks them
            // against the parameter's range (`validate_resolved_parameter_value`).
            if let Some(Err(error)) = field.compile_function(parameter) {
                errors.push(format!("{path}: {error}"));
            }
        }
        MaterialParameterFieldIR::SurfaceNormal { .. } => {
            if !parameter.is_vector_parameter() {
                errors.push(format!(
                    "{path}: surface_normal is a 3-vector field and can only be assigned to a vector parameter (AnisotropyAxis or DmiInterfaceNormal), got {parameter:?}"
                ));
            }
        }
        MaterialParameterFieldIR::VectorFunction { .. } => {
            if let Some(Err(error)) = field.compile_function(parameter) {
                errors.push(format!("{path}: {error}"));
            }
        }
    }
}

fn validate_material_parameter_number(
    path: &str,
    parameter: MaterialParameterNameIR,
    value: f64,
    errors: &mut Vec<String>,
) {
    if !value.is_finite() {
        errors.push(format!("{path} value must be finite"));
        return;
    }
    match parameter {
        MaterialParameterNameIR::Ms if value <= 0.0 => {
            errors.push(format!("{path} Ms must be > 0 in active magnetic objects"));
        }
        MaterialParameterNameIR::Aex
        | MaterialParameterNameIR::AexPerp
        | MaterialParameterNameIR::Alpha
            if value < 0.0 =>
        {
            errors.push(format!("{path} {parameter:?} must be >= 0"));
        }
        MaterialParameterNameIR::Tc if value <= 0.0 => {
            errors.push(format!("{path} Tc must be > 0 K"));
        }
        _ => {}
    }
}

fn validate_material_scalar_values(problem: &ProblemIR, errors: &mut Vec<String>) {
    let allow_zero_ms = problem.allows_zero_ms();
    for (index, material) in problem.materials.iter().enumerate() {
        if allow_zero_ms {
            if !material.saturation_magnetisation.is_finite()
                || material.saturation_magnetisation < 0.0
            {
                errors.push(format!(
                    "materials[{index}].saturation_magnetisation Ms must be finite and >= 0 when allow_zero_ms is enabled"
                ));
            }
        } else {
            validate_material_parameter_number(
                &format!("materials[{index}].saturation_magnetisation"),
                MaterialParameterNameIR::Ms,
                material.saturation_magnetisation,
                errors,
            );
        }
        validate_material_parameter_number(
            &format!("materials[{index}].exchange_stiffness"),
            MaterialParameterNameIR::Aex,
            material.exchange_stiffness,
            errors,
        );
        if let Some(value) = material.exchange_stiffness_perp {
            validate_material_parameter_number(
                &format!("materials[{index}].exchange_stiffness_perp"),
                MaterialParameterNameIR::AexPerp,
                value,
                errors,
            );
        }
        validate_material_parameter_number(
            &format!("materials[{index}].damping"),
            MaterialParameterNameIR::Alpha,
            material.damping,
            errors,
        );
        if let Some(value) = material.uniaxial_anisotropy {
            validate_material_parameter_number(
                &format!("materials[{index}].uniaxial_anisotropy"),
                MaterialParameterNameIR::Ku1,
                value,
                errors,
            );
        }
        if let Some(value) = material.uniaxial_anisotropy_k2 {
            validate_material_parameter_number(
                &format!("materials[{index}].uniaxial_anisotropy_k2"),
                MaterialParameterNameIR::Ku2,
                value,
                errors,
            );
        }
        if let Some(value) = material.curie_temperature {
            validate_material_parameter_number(
                &format!("materials[{index}].curie_temperature"),
                MaterialParameterNameIR::Tc,
                value,
                errors,
            );
        }
        if let Some(values) = material.a_perp_field.as_ref() {
            if values.iter().any(|v| !v.is_finite() || *v < 0.0) {
                errors.push(format!(
                    "materials[{index}].a_perp_field must contain finite values >= 0"
                ));
            }
        }
        if let Some(values) = material.curie_temperature_field.as_ref() {
            if values.iter().any(|v| !v.is_finite() || *v <= 0.0) {
                errors.push(format!(
                    "materials[{index}].curie_temperature_field must contain finite values > 0 K"
                ));
            }
        }
    }
}

fn validate_coupling_endpoint(
    path: &str,
    endpoint: &CouplingEndpointIR,
    geometry_names: &BTreeSet<&str>,
    magnet_names: &BTreeSet<&str>,
    region_ids: &BTreeSet<&str>,
    region_owner_by_id: &BTreeMap<&str, &str>,
    region_enabled_by_id: &BTreeMap<&str, bool>,
    coupling_enabled: bool,
    errors: &mut Vec<String>,
) {
    let object = match endpoint {
        CouplingEndpointIR::Object { object }
        | CouplingEndpointIR::Region { object, .. }
        | CouplingEndpointIR::Surface { object, .. } => object,
    };
    validate_magnetic_object_ref(path, object, geometry_names, magnet_names, errors);
    match endpoint {
        CouplingEndpointIR::Region { region_id, .. } => {
            if region_id.trim().is_empty() {
                errors.push(format!("{path}.region_id must not be empty"));
            } else if !region_ids.contains(region_id.as_str()) {
                errors.push(format!(
                    "{path}.region_id '{}' does not reference an object_region",
                    region_id
                ));
            } else if region_owner_by_id
                .get(region_id.as_str())
                .is_some_and(|owner| *owner != object.as_str())
            {
                errors.push(format!(
                    "{path}.region_id '{}' belongs to a different owner than '{}'",
                    region_id, object
                ));
            } else if coupling_enabled
                && region_enabled_by_id
                    .get(region_id.as_str())
                    .is_some_and(|enabled| !enabled)
            {
                errors.push(format!(
                    "{path}.region_id '{}' references disabled object_region",
                    region_id
                ));
            }
        }
        CouplingEndpointIR::Surface { selector, .. } => {
            let trimmed = selector.trim();
            let normalized = trimmed.to_ascii_lowercase();
            let marker_ok = normalized.starts_with("marker:") && trimmed.len() > "marker:".len();
            if normalized.is_empty() {
                errors.push(format!("{path}.selector must not be empty"));
            } else if !matches!(
                normalized.as_str(),
                "top" | "bottom" | "left" | "right" | "front" | "back" | "auto_facing"
            ) && !marker_ok
            {
                errors.push(format!(
                    "{path}.selector '{}' is unsupported; use top/bottom/left/right/front/back/auto_facing or marker:<name>",
                    selector
                ));
            }
        }
        CouplingEndpointIR::Object { .. } => {}
    }
}

fn is_airbox_name(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "airbox" | "__air__"
    )
}

fn vector_is_finite(vector: &[f64; 3]) -> bool {
    vector.iter().all(|value| value.is_finite())
}

fn vector_norm_sq(vector: &[f64; 3]) -> f64 {
    vector[0] * vector[0] + vector[1] * vector[1] + vector[2] * vector[2]
}

fn validate_settle_step(step: &SettleStepIR, idx: usize, errors: &mut Vec<String>) {
    match step {
        SettleStepIR::Relax {
            method,
            alpha,
            torque_tolerance,
            max_steps,
            applies_to,
            stop_criteria,
            timestep_s,
            max_pseudotime_s,
            max_physical_time_s,
            on_non_convergence,
            retry_timestep_scale,
            retry_max_attempts,
            ..
        } => {
            if method.trim().is_empty() {
                errors.push(format!(
                    "study.stages[].hysteresis.settle_pipeline.steps[{}].method must not be empty",
                    idx
                ));
            }
            if *alpha <= 0.0 {
                errors.push(format!(
                    "study.stages[].hysteresis.settle_pipeline.steps[{}].alpha must be positive",
                    idx
                ));
            }
            if *torque_tolerance <= 0.0 {
                errors.push(format!("study.stages[].hysteresis.settle_pipeline.steps[{}].torque_tolerance must be positive", idx));
            }
            if *max_steps == 0 {
                errors.push(format!(
                    "study.stages[].hysteresis.settle_pipeline.steps[{}].max_steps must be > 0",
                    idx
                ));
            }
            validate_settle_time_controls(
                *timestep_s,
                *max_pseudotime_s,
                *max_physical_time_s,
                idx,
                errors,
            );
            validate_settle_direct_minimizer_physical_time(
                method,
                *max_pseudotime_s,
                *max_physical_time_s,
                idx,
                errors,
            );
            validate_settle_applies_to(applies_to.as_ref(), idx, errors);
            validate_settle_stop_criteria(stop_criteria.as_ref(), idx, errors);
            validate_settle_non_convergence_policy(on_non_convergence, idx, errors);
            validate_settle_retry_policy(
                on_non_convergence,
                *retry_timestep_scale,
                *retry_max_attempts,
                idx,
                errors,
            );
        }
        SettleStepIR::Minimize {
            method,
            torque_tolerance,
            energy_tolerance,
            max_steps,
            applies_to,
            stop_criteria,
            timestep_s,
            max_pseudotime_s,
            max_physical_time_s,
            on_non_convergence,
            retry_timestep_scale,
            retry_max_attempts,
            ..
        } => {
            if method.trim().is_empty() {
                errors.push(format!(
                    "study.stages[].hysteresis.settle_pipeline.steps[{}].method must not be empty",
                    idx
                ));
            }
            if *torque_tolerance <= 0.0 {
                errors.push(format!("study.stages[].hysteresis.settle_pipeline.steps[{}].torque_tolerance must be positive", idx));
            }
            if *energy_tolerance <= 0.0 {
                errors.push(format!("study.stages[].hysteresis.settle_pipeline.steps[{}].energy_tolerance must be positive", idx));
            }
            if *max_steps == 0 {
                errors.push(format!(
                    "study.stages[].hysteresis.settle_pipeline.steps[{}].max_steps must be > 0",
                    idx
                ));
            }
            validate_settle_time_controls(
                *timestep_s,
                *max_pseudotime_s,
                *max_physical_time_s,
                idx,
                errors,
            );
            validate_settle_direct_minimizer_physical_time(
                method,
                *max_pseudotime_s,
                *max_physical_time_s,
                idx,
                errors,
            );
            validate_settle_applies_to(applies_to.as_ref(), idx, errors);
            validate_settle_stop_criteria(stop_criteria.as_ref(), idx, errors);
            validate_settle_non_convergence_policy(on_non_convergence, idx, errors);
            validate_settle_retry_policy(
                on_non_convergence,
                *retry_timestep_scale,
                *retry_max_attempts,
                idx,
                errors,
            );
        }
        SettleStepIR::DynamicsSettle {
            method,
            damping,
            max_steps,
            applies_to,
            stop_criteria,
            timestep_s,
            max_pseudotime_s,
            max_physical_time_s,
            on_non_convergence,
            retry_timestep_scale,
            retry_max_attempts,
            ..
        } => {
            if method.trim().is_empty() {
                errors.push(format!(
                    "study.stages[].hysteresis.settle_pipeline.steps[{}].method must not be empty",
                    idx
                ));
            }
            if *damping <= 0.0 {
                errors.push(format!(
                    "study.stages[].hysteresis.settle_pipeline.steps[{}].damping must be positive",
                    idx
                ));
            }
            if *max_steps == 0 {
                errors.push(format!(
                    "study.stages[].hysteresis.settle_pipeline.steps[{}].max_steps must be > 0",
                    idx
                ));
            }
            validate_settle_time_controls(
                *timestep_s,
                *max_pseudotime_s,
                *max_physical_time_s,
                idx,
                errors,
            );
            validate_settle_applies_to(applies_to.as_ref(), idx, errors);
            validate_dynamics_settle_stop_criteria(stop_criteria.as_ref(), idx, errors);
            validate_settle_non_convergence_policy(on_non_convergence, idx, errors);
            validate_settle_retry_policy(
                on_non_convergence,
                *retry_timestep_scale,
                *retry_max_attempts,
                idx,
                errors,
            );
        }
    }
}

fn validate_settle_time_controls(
    timestep_s: Option<f64>,
    max_pseudotime_s: Option<f64>,
    max_physical_time_s: Option<f64>,
    idx: usize,
    errors: &mut Vec<String>,
) {
    if max_pseudotime_s.is_some()
        && max_physical_time_s.is_some()
        && max_pseudotime_s != max_physical_time_s
    {
        errors.push(format!(
            "study.stages[].hysteresis.settle_pipeline.steps[{}].max_pseudotime_s conflicts with max_physical_time_s",
            idx
        ));
    }
    if let Some(value) = timestep_s {
        if !value.is_finite() || value <= 0.0 {
            errors.push(format!(
                "study.stages[].hysteresis.settle_pipeline.steps[{}].timestep_s must be finite and positive",
                idx
            ));
        }
    }
    if let Some(value) = max_pseudotime_s {
        if !value.is_finite() || value <= 0.0 {
            errors.push(format!(
                "study.stages[].hysteresis.settle_pipeline.steps[{}].max_pseudotime_s must be finite and positive",
                idx
            ));
        }
    }
    if let Some(value) = max_physical_time_s {
        if !value.is_finite() || value <= 0.0 {
            errors.push(format!(
                "study.stages[].hysteresis.settle_pipeline.steps[{}].max_physical_time_s must be finite and positive",
                idx
            ));
        }
    }
}

fn validate_settle_direct_minimizer_physical_time(
    method: &str,
    max_pseudotime_s: Option<f64>,
    max_physical_time_s: Option<f64>,
    idx: usize,
    errors: &mut Vec<String>,
) {
    let Some(algorithm) = direct_minimizer_relaxation_method(method) else {
        return;
    };
    if max_pseudotime_s.is_some() {
        errors.push(format!(
            "study.stages[].hysteresis.settle_pipeline.steps[{}].max_pseudotime_s is unsupported for direct minimizer '{}'; direct minimizers accept max_steps, not seconds-valued aliases",
            idx,
            algorithm
        ));
    }
    if max_physical_time_s.is_some() {
        errors.push(format!(
            "study.stages[].hysteresis.settle_pipeline.steps[{}].max_physical_time_s is unsupported for direct minimizer '{}'; direct minimizers accept max_steps, not seconds-valued aliases",
            idx,
            algorithm
        ));
    }
}

fn direct_minimizer_relaxation_method(method: &str) -> Option<&'static str> {
    match method.trim() {
        "projected_gradient_bb" => Some("projected_gradient_bb"),
        "nonlinear_cg" => Some("nonlinear_cg"),
        "tangent_plane_implicit" => Some("tangent_plane_implicit"),
        _ => None,
    }
}

fn validate_dynamics_settle_stop_criteria(
    stop_criteria: Option<&serde_json::Value>,
    idx: usize,
    errors: &mut Vec<String>,
) {
    if stop_criteria.is_some() {
        errors.push(format!(
            "study.stages[].hysteresis.settle_pipeline.steps[{}].stop_criteria is unsupported for DynamicsSettle because dynamics-settle is duration-based; use relax or minimize settle steps for convergence criteria",
            idx
        ));
    }
}

fn validate_hysteresis_orientation(
    orientation: Option<&FieldOrientationIR>,
    errors: &mut Vec<String>,
) {
    let Some(orientation) = orientation else {
        return;
    };
    match orientation {
        FieldOrientationIR::Preset { preset_name } => {
            if !matches!(
                preset_name.as_str(),
                "oop_positive" | "oop_negative" | "in_plane_x" | "in_plane_y"
            ) {
                errors.push(
                    "study.stages[].hysteresis.orientation.preset_name is unsupported".to_string(),
                );
            }
        }
        FieldOrientationIR::Sample { theta, phi } => {
            if !theta.is_finite() || !phi.is_finite() {
                errors.push(
                    "study.stages[].hysteresis.orientation sample theta and phi must be finite"
                        .to_string(),
                );
            }
        }
        FieldOrientationIR::Global { vector } => {
            if !vector_is_finite(vector) {
                errors.push(
                    "study.stages[].hysteresis.orientation global vector must contain finite values"
                        .to_string(),
                );
            } else if vector_norm_sq(vector) <= 1e-30 {
                errors.push(
                    "study.stages[].hysteresis.orientation global vector must not be zero"
                        .to_string(),
                );
            }
        }
    }
}

fn validate_hysteresis_measurement_axis(
    measurement_axis: &MeasurementAxisIR,
    errors: &mut Vec<String>,
) {
    match measurement_axis {
        MeasurementAxisIR::Named(axis) => {
            if !matches!(axis.as_str(), "field_axis" | "sample_normal" | "easy_axis") {
                errors
                    .push("study.stages[].hysteresis.measurement_axis is unsupported".to_string());
            }
        }
        MeasurementAxisIR::Custom { kind, vector } => {
            if kind != "custom" {
                errors
                    .push("study.stages[].hysteresis.measurement_axis is unsupported".to_string());
            }
            if !vector_is_finite(vector) {
                errors.push(
                    "study.stages[].hysteresis.measurement_axis custom vector must contain finite values"
                        .to_string(),
                );
            } else if vector_norm_sq(vector) <= 1e-30 {
                errors.push(
                    "study.stages[].hysteresis.measurement_axis custom vector must not be zero"
                        .to_string(),
                );
            }
        }
    }
}

fn validate_hysteresis_field_unit_provenance(
    provenance: &FieldUnitProvenanceIR,
    errors: &mut Vec<String>,
) {
    if provenance.authored_quantity != "mu0_h" {
        errors.push(
            "study.stages[].hysteresis.field_unit_provenance.authored_quantity is unsupported"
                .to_string(),
        );
    }
    if provenance.authored_unit != "mT" {
        errors.push(
            "study.stages[].hysteresis.field_unit_provenance.authored_unit is unsupported"
                .to_string(),
        );
    }
    if provenance.canonical_quantity != "h_ext" {
        errors.push(
            "study.stages[].hysteresis.field_unit_provenance.canonical_quantity is unsupported"
                .to_string(),
        );
    }
    if provenance.canonical_unit != "A/m" {
        errors.push(
            "study.stages[].hysteresis.field_unit_provenance.canonical_unit is unsupported"
                .to_string(),
        );
    }
    if provenance.display_unit != "mT" {
        errors.push(
            "study.stages[].hysteresis.field_unit_provenance.display_unit is unsupported"
                .to_string(),
        );
    }
    if !provenance.mu0_h_per_m.is_finite() || (provenance.mu0_h_per_m - MU0_H_PER_M).abs() > 1.0e-18
    {
        errors.push(
            "study.stages[].hysteresis.field_unit_provenance.mu0_h_per_m must match vacuum permeability"
                .to_string(),
        );
    }
}

fn validate_hysteresis_angular_family(
    family: &HysteresisAngularFamilyIR,
    errors: &mut Vec<String>,
) {
    if family.kind != "angular_family" {
        errors.push("study.stages[].hysteresis.angular_family.kind is unsupported".to_string());
    }
    if family.family_id.trim().is_empty() {
        errors.push(
            "study.stages[].hysteresis.angular_family.family_id must not be empty".to_string(),
        );
    }
    if family.variants.is_empty() {
        errors.push(
            "study.stages[].hysteresis.angular_family.variants must not be empty".to_string(),
        );
    }

    let mut seen = std::collections::BTreeSet::new();
    for (idx, variant) in family.variants.iter().enumerate() {
        if variant.variant_id.trim().is_empty() {
            errors.push(format!(
                "study.stages[].hysteresis.angular_family.variants[{}].variant_id must not be empty",
                idx
            ));
        } else if !seen.insert(variant.variant_id.as_str()) {
            errors.push(format!(
                "study.stages[].hysteresis.angular_family.variants[{}].variant_id must be unique",
                idx
            ));
        }
        validate_hysteresis_orientation(Some(&variant.orientation), errors);
        if let Some(axis) = variant.measurement_axis.as_ref() {
            validate_hysteresis_measurement_axis(axis, errors);
        }
    }
}

fn validate_hysteresis_saturation_probe(probe: &SaturationProbeIR, errors: &mut Vec<String>) {
    if probe.mode.trim().is_empty() {
        errors.push("study.stages[].hysteresis.saturation.mode must not be empty".to_string());
    }
    if !probe.max_field_mT.is_finite() || probe.max_field_mT <= 0.0 {
        errors.push(
            "study.stages[].hysteresis.saturation.max_field_mT must be finite and positive"
                .to_string(),
        );
    }
    if !probe.susceptibility_threshold.is_finite() || probe.susceptibility_threshold <= 0.0 {
        errors.push(
            "study.stages[].hysteresis.saturation.susceptibility_threshold must be finite and positive"
                .to_string(),
        );
    }
    if !probe.transverse_threshold.is_finite() || probe.transverse_threshold <= 0.0 {
        errors.push(
            "study.stages[].hysteresis.saturation.transverse_threshold must be finite and positive"
                .to_string(),
        );
    }
    if !matches!(
        probe.on_failure.as_str(),
        "continue_with_warning" | "stop_stage"
    ) {
        errors.push("study.stages[].hysteresis.saturation.on_failure is unsupported".to_string());
    }
}

fn validate_hysteresis_storage(policy: &HysteresisStorageIR, errors: &mut Vec<String>) {
    if !matches!(
        policy.magnetization.as_str(),
        "none" | "selected" | "every_n" | "every_step" | "key_events"
    ) {
        errors.push("study.stages[].hysteresis.storage.magnetization is unsupported".to_string());
    }
    if matches!(policy.magnetization.as_str(), "selected" | "every_n") && policy.every_n == 0 {
        errors.push(
            "study.stages[].hysteresis.storage.every_n must be positive for selected/every_n magnetization storage"
                .to_string(),
        );
    }
    if !policy.key_event_threshold_dm.is_finite() || policy.key_event_threshold_dm <= 0.0 {
        errors.push(
            "study.stages[].hysteresis.storage.key_event_threshold_dm must be finite and positive"
                .to_string(),
        );
    }
}

fn validate_hysteresis_minor_loops(loops: &[MinorLoopIR], errors: &mut Vec<String>) {
    for (idx, minor_loop) in loops.iter().enumerate() {
        if !minor_loop.reversal_mT.is_finite() || !minor_loop.return_mT.is_finite() {
            errors.push(format!(
                "study.stages[].hysteresis.minor_loops[{}] reversal_mT and return_mT must be finite",
                idx
            ));
        } else if minor_loop.reversal_mT == minor_loop.return_mT {
            errors.push(format!(
                "study.stages[].hysteresis.minor_loops[{}] reversal_mT and return_mT must differ",
                idx
            ));
        }
        if minor_loop
            .intermediate_fields_mT
            .iter()
            .any(|field| !field.is_finite())
        {
            errors.push(format!(
                "study.stages[].hysteresis.minor_loops[{}] intermediate_fields_mT values must be finite",
                idx
            ));
        }
        let mut scheduled_fields = Vec::with_capacity(minor_loop.intermediate_fields_mT.len() + 2);
        scheduled_fields.push(minor_loop.reversal_mT);
        scheduled_fields.extend(minor_loop.intermediate_fields_mT.iter().copied());
        scheduled_fields.push(minor_loop.return_mT);
        if scheduled_fields
            .windows(2)
            .any(|fields| fields[0] == fields[1])
        {
            errors.push(format!(
                "study.stages[].hysteresis.minor_loops[{}] intermediate_fields_mT must not repeat adjacent fields",
                idx
            ));
        }
        if !matches!(
            minor_loop.continuation_policy.as_str(),
            "branch_only" | "resume_parent" | "replace_parent"
        ) {
            errors.push(format!(
                "study.stages[].hysteresis.minor_loops[{}] continuation_policy must be one of: branch_only, resume_parent, replace_parent",
                idx
            ));
        }
    }
}

fn validate_settle_applies_to(
    applies_to: Option<&serde_json::Value>,
    idx: usize,
    errors: &mut Vec<String>,
) {
    let Some(value) = applies_to else {
        return;
    };
    if !validate_settle_applies_to_value(value) {
        errors.push(format!(
            "study.stages[].hysteresis.settle_pipeline.steps[{}].applies_to is unsupported",
            idx
        ));
    }
}

fn validate_settle_applies_to_value(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(selector) => matches!(
            selector.as_str(),
            "all_points"
                | "preparation"
                | "saturation_probe"
                | "major"
                | "major_descending"
                | "major_ascending"
                | "minor"
                | "recoil"
                | "key_events"
        ),
        serde_json::Value::Array(selectors) => {
            !selectors.is_empty() && selectors.iter().all(validate_settle_applies_to_value)
        }
        serde_json::Value::Object(object) => validate_settle_applies_to_object(object),
        _ => false,
    }
}

fn validate_settle_applies_to_object(object: &serde_json::Map<String, serde_json::Value>) -> bool {
    let Some(kind) = object.get("kind").and_then(serde_json::Value::as_str) else {
        return false;
    };
    match kind {
        "branch_id" => object
            .get("branch_id")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|branch_id| !branch_id.trim().is_empty()),
        "point_selector" => object
            .get("point_ids")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|point_ids| {
                !point_ids.is_empty()
                    && point_ids.iter().all(|point_id| point_id.as_u64().is_some())
            }),
        _ => validate_settle_applies_to_value(&serde_json::Value::String(kind.to_string())),
    }
}

fn validate_settle_stop_criteria(
    stop_criteria: Option<&serde_json::Value>,
    idx: usize,
    errors: &mut Vec<String>,
) {
    let Some(value) = stop_criteria else {
        return;
    };
    if !validate_settle_stop_criteria_value(value) {
        errors.push(format!(
            "study.stages[].hysteresis.settle_pipeline.steps[{}].stop_criteria is unsupported",
            idx
        ));
    }
}

fn validate_settle_stop_criteria_value(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(criterion) => matches!(
            criterion.as_str(),
            "torque_below"
                | "energy_delta_below"
                | "max_steps"
                | "max_pseudotime_s"
                | "max_physical_time_s"
                | "m_delta_below"
        ),
        serde_json::Value::Array(criteria) => {
            !criteria.is_empty() && criteria.iter().all(validate_settle_stop_criteria_value)
        }
        serde_json::Value::Object(object) => {
            let Some(kind) = object.get("kind").and_then(|value| value.as_str()) else {
                return false;
            };
            if !matches!(kind, "all_of" | "any_of") {
                return false;
            }
            object
                .get("criteria")
                .is_some_and(|criteria| match criteria {
                    serde_json::Value::Array(items) => {
                        !items.is_empty() && items.iter().all(validate_settle_stop_criteria_value)
                    }
                    _ => false,
                })
        }
        _ => false,
    }
}

fn validate_settle_non_convergence_policy(policy: &str, idx: usize, errors: &mut Vec<String>) {
    if !matches!(
        policy,
        "continue_with_warning" | "stop_stage" | "run_next_algorithm" | "retry_with_smaller_dt"
    ) {
        errors.push(format!(
            "study.stages[].hysteresis.settle_pipeline.steps[{}].on_non_convergence is unsupported",
            idx
        ));
    }
}

fn validate_settle_retry_policy(
    policy: &str,
    retry_timestep_scale: Option<f64>,
    retry_max_attempts: Option<u32>,
    idx: usize,
    errors: &mut Vec<String>,
) {
    if let Some(scale) = retry_timestep_scale {
        if !scale.is_finite() || scale <= 0.0 || scale >= 1.0 {
            errors.push(format!("study.stages[].hysteresis.settle_pipeline.steps[{}].retry_timestep_scale must be finite, positive, and smaller than 1", idx));
        }
    }
    if retry_max_attempts == Some(0) {
        errors.push(format!(
            "study.stages[].hysteresis.settle_pipeline.steps[{}].retry_max_attempts must be > 0",
            idx
        ));
    }
    if policy == "retry_with_smaller_dt" && retry_timestep_scale.is_none() {
        errors.push(format!("study.stages[].hysteresis.settle_pipeline.steps[{}].on_non_convergence retry_with_smaller_dt requires retry_timestep_scale", idx));
    }
}

fn settle_non_convergence(step: &SettleStepIR) -> &str {
    match step {
        SettleStepIR::Relax {
            on_non_convergence, ..
        }
        | SettleStepIR::Minimize {
            on_non_convergence, ..
        }
        | SettleStepIR::DynamicsSettle {
            on_non_convergence, ..
        } => on_non_convergence,
    }
}

fn validate_hysteresis_field_windows(windows: &[FieldWindowIR], errors: &mut Vec<String>) {
    for (idx, window) in windows.iter().enumerate() {
        if !window.center_mT.is_finite()
            || !window.half_width_mT.is_finite()
            || !window.step_mT.is_finite()
        {
            errors.push(format!(
                "study.stages[].hysteresis.schedule_refinements[{}] center_mT, half_width_mT, and step_mT must be finite",
                idx
            ));
        }
        if window.half_width_mT <= 0.0 {
            errors.push(format!(
                "study.stages[].hysteresis.schedule_refinements[{}].half_width_mT must be positive",
                idx
            ));
        }
        if window.step_mT <= 0.0 {
            errors.push(format!(
                "study.stages[].hysteresis.schedule_refinements[{}].step_mT must be positive",
                idx
            ));
        }
    }

    let mut ranges: Vec<(f64, f64, Option<u32>, usize)> = windows
        .iter()
        .enumerate()
        .map(|(idx, window)| {
            (
                window.center_mT - window.half_width_mT,
                window.center_mT + window.half_width_mT,
                window.priority,
                idx,
            )
        })
        .collect();
    ranges.sort_by(|left, right| left.0.total_cmp(&right.0).then(left.1.total_cmp(&right.1)));

    let mut previous: Option<(f64, Option<u32>, usize)> = None;
    for (start, end, priority, idx) in ranges {
        if let Some((previous_end, previous_priority, previous_idx)) = previous {
            if start < previous_end {
                match (previous_priority, priority) {
                    (Some(left), Some(right)) if left != right => {}
                    _ => errors.push(format!(
                        "study.stages[].hysteresis.schedule_refinements[{}] overlaps schedule_refinements[{}] without distinct priorities",
                        idx, previous_idx
                    )),
                }
            }
            previous = Some((previous_end.max(end), priority, idx));
        } else {
            previous = Some((end, priority, idx));
        }
    }
}

fn validate_hysteresis_adaptive_refinement(
    policy: &AdaptiveRefinementIR,
    errors: &mut Vec<String>,
) {
    if policy.kind != "adaptive_refinement" {
        errors
            .push("study.stages[].hysteresis.adaptive_refinement.kind is unsupported".to_string());
    }
    if policy.max_passes == 0 {
        errors.push(
            "study.stages[].hysteresis.adaptive_refinement.max_passes must be positive".to_string(),
        );
    }
    if policy.max_insertions_per_pass == 0 {
        errors.push(
            "study.stages[].hysteresis.adaptive_refinement.max_insertions_per_pass must be positive"
                .to_string(),
        );
    }
    if !policy.dm_dh_threshold_per_mT.is_finite() || policy.dm_dh_threshold_per_mT <= 0.0 {
        errors.push(
            "study.stages[].hysteresis.adaptive_refinement.dm_dh_threshold_per_mT must be finite and positive"
                .to_string(),
        );
    }
    if !policy.max_step_mT.is_finite() || policy.max_step_mT <= 0.0 {
        errors.push(
            "study.stages[].hysteresis.adaptive_refinement.max_step_mT must be finite and positive"
                .to_string(),
        );
    }
    if !policy.min_step_mT.is_finite() || policy.min_step_mT <= 0.0 {
        errors.push(
            "study.stages[].hysteresis.adaptive_refinement.min_step_mT must be finite and positive"
                .to_string(),
        );
    }
    if policy.min_step_mT > policy.max_step_mT {
        errors.push(
            "study.stages[].hysteresis.adaptive_refinement.min_step_mT must not exceed max_step_mT"
                .to_string(),
        );
    }
}

#[allow(non_snake_case)]
fn validate_hysteresis_auto_field_schedule(
    policy: &AutoFieldScheduleIR,
    field_min_mT: Option<f64>,
    field_max_mT: Option<f64>,
    field_step_mT: Option<f64>,
    field_values_mT: Option<&Vec<f64>>,
    field_schedule: Option<&FieldScheduleIR>,
    errors: &mut Vec<String>,
) {
    if policy.kind != "auto_field_schedule" {
        errors.push(
            "study.stages[].hysteresis.auto_field_schedule.kind is unsupported".to_string(),
        );
    }
    if !matches!(policy.mode.as_str(), "physics_and_probe" | "physics_only") {
        errors.push(
            "study.stages[].hysteresis.auto_field_schedule.mode must be 'physics_and_probe' or 'physics_only'"
                .to_string(),
        );
    }
    if !(policy.auto_min || policy.auto_max || policy.auto_step) {
        errors.push(
            "study.stages[].hysteresis.auto_field_schedule requires at least one of auto_min, auto_max, or auto_step to be true"
                .to_string(),
        );
    }
    if !policy.margin_factor.is_finite()
        || policy.margin_factor < 1.0
        || policy.margin_factor > 20.0
    {
        errors.push(
            "study.stages[].hysteresis.auto_field_schedule.margin_factor must be finite and in [1.0, 20.0]"
                .to_string(),
        );
    }
    if !(3..=500).contains(&policy.target_points_per_branch) {
        errors.push(
            "study.stages[].hysteresis.auto_field_schedule.target_points_per_branch must be in [3, 500]"
                .to_string(),
        );
    }
    if !policy.adaptive_min_step_ratio.is_finite()
        || policy.adaptive_min_step_ratio <= 0.0
        || policy.adaptive_min_step_ratio >= 1.0
    {
        errors.push(
            "study.stages[].hysteresis.auto_field_schedule.adaptive_min_step_ratio must be finite and in (0.0, 1.0)"
                .to_string(),
        );
    }
    if let Some(cap) = policy.max_probe_field_mT {
        if !cap.is_finite() || cap <= 0.0 {
            errors.push(
                "study.stages[].hysteresis.auto_field_schedule.max_probe_field_mT must be finite and positive"
                    .to_string(),
            );
        }
    }
    if !matches!(
        policy.angular_policy.as_str(),
        "per_variant" | "shared_envelope"
    ) {
        errors.push(
            "study.stages[].hysteresis.auto_field_schedule.angular_policy must be 'per_variant' or 'shared_envelope'"
                .to_string(),
        );
    }
    if field_values_mT.is_some() || field_schedule.is_some() {
        errors.push(
            "study.stages[].hysteresis.auto_field_schedule cannot be combined with explicit field_values_mT or piecewise field_schedule"
                .to_string(),
        );
    }
    if policy.auto_min && field_min_mT.is_some() {
        errors.push(
            "study.stages[].hysteresis cannot specify both numeric field_min_mT and auto_field_schedule.auto_min=true"
                .to_string(),
        );
    }
    if policy.auto_max && field_max_mT.is_some() {
        errors.push(
            "study.stages[].hysteresis cannot specify both numeric field_max_mT and auto_field_schedule.auto_max=true"
                .to_string(),
        );
    }
    if policy.auto_step && field_step_mT.is_some() {
        errors.push(
            "study.stages[].hysteresis cannot specify both numeric field_step_mT and auto_field_schedule.auto_step=true"
                .to_string(),
        );
    }
}


pub(crate) struct StudyRootValidationContext<'a> {
    pub energy_terms: &'a [EnergyTermIR],
    pub materials: &'a [MaterialIR],
    pub backend_policy: &'a BackendPolicyIR,
    pub validation_profile: &'a ValidationProfileIR,
    pub pbc: Option<&'a FdmPeriodicityIR>,
    pub current_modules: &'a [CurrentModuleIR],
    pub spin_torque_modules: &'a [SpinTorqueModuleIR],
    pub spin_transport_modules: &'a [SpinTransportModuleIR],
    pub legacy_current_density: Option<[f64; 3]>,
    pub physics_graph: Option<&'a serde_json::Value>,
}

pub(crate) fn validate_study_contracts(
    study: &StudyIR,
    root_context: Option<&StudyRootValidationContext<'_>>,
) -> Vec<String> {
    let mut errors = Vec::new();
if matches!(
    &study,
    StudyIR::Eigenmodes { .. } | StudyIR::FrequencyResponse { .. }
) && study.sampling().outputs.is_empty()
{
    errors.push("spectral study requires at least one output".to_string());
}
for output in &study.sampling().outputs {
    match output {
        OutputIR::FieldResolvedAuto {
            requested_policy, ..
        } => validate_sampling_period_policy(
            "field_resolved_auto output",
            requested_policy,
            &mut errors,
        ),
        OutputIR::ScalarResolvedAuto {
            requested_policy, ..
        } => validate_sampling_period_policy(
            "scalar_resolved_auto output",
            requested_policy,
            &mut errors,
        ),
        _ => {}
    }
    match output {
        OutputIR::Field {
            name,
            every_seconds,
        }
        | OutputIR::FieldResolvedAuto {
            name,
            every_seconds,
            ..
        } => {
            if name.trim().is_empty() {
                errors.push("field output name must not be empty".to_string());
            }
            if !every_seconds.is_finite() || *every_seconds <= 0.0 {
                errors.push(format!(
                    "field output '{}' must have finite positive every_seconds",
                    name
                ));
            }
        }
        OutputIR::FieldAuto {
            name,
            sample_period_policy,
        } => {
            if name.trim().is_empty() {
                errors.push("field_auto output name must not be empty".to_string());
            }
            validate_sampling_period_policy(
                "field_auto output",
                sample_period_policy,
                &mut errors,
            );
        }
        OutputIR::Scalar {
            name,
            every_seconds,
        }
        | OutputIR::ScalarResolvedAuto {
            name,
            every_seconds,
            ..
        } => {
            if name.trim().is_empty() {
                errors.push("scalar output name must not be empty".to_string());
            }
            if !every_seconds.is_finite() || *every_seconds <= 0.0 {
                errors.push(format!(
                    "scalar output '{}' must have finite positive every_seconds",
                    name
                ));
            }
        }
        OutputIR::ScalarAuto {
            name,
            sample_period_policy,
        } => {
            if name.trim().is_empty() {
                errors.push("scalar_auto output name must not be empty".to_string());
            }
            validate_sampling_period_policy(
                "scalar_auto output",
                sample_period_policy,
                &mut errors,
            );
        }
        OutputIR::Snapshot {
            field,
            component,
            every_seconds,
            ..
        } => {
            if field.trim().is_empty() {
                errors.push("snapshot field name must not be empty".to_string());
            }
            let valid_components = ["x", "y", "z", "3D"];
            if !valid_components.contains(&component.as_str()) {
                errors.push(format!(
                    "snapshot component '{}' must be one of: x, y, z, 3D",
                    component
                ));
            }
            if !every_seconds.is_finite() || *every_seconds <= 0.0 {
                errors.push(format!(
                    "snapshot '{}' must have finite positive every_seconds",
                    field
                ));
            }
        }
        OutputIR::EigenSpectrum {
            quantity,
            fourier_projection,
            ..
        } => {
            if quantity.trim().is_empty() {
                errors.push("eigen_spectrum quantity must not be empty".to_string());
            } else if !is_supported_eigen_spectrum_quantity(quantity) {
                errors.push(format!(
                    "eigen_spectrum quantity '{quantity}' is unsupported; supported quantity is '{CANONICAL_EIGEN_SPECTRUM_QUANTITY}'"
                ));
            }
            if let Some(projection) = fourier_projection {
                errors.extend(projection.validation_errors("eigen_spectrum.fourier_projection"));
            }
        }
        OutputIR::EigenMode {
            field,
            all_modes,
            indices,
            branches,
            sample_selector,
            profile: _,
            legacy_export: _,
        } => {
            if field.trim().is_empty() {
                errors.push("eigen_mode field must not be empty".to_string());
            }
            if !all_modes && indices.is_empty() && branches.is_empty() {
                errors.push(
                    "eigen_mode must contain at least one mode index or branch index"
                        .to_string(),
                );
            }
            if *all_modes && (!indices.is_empty() || !branches.is_empty()) {
                errors.push("eigen_mode all_modes cannot be combined with indices or branches".to_string());
            }
            if indices
                .iter()
                .enumerate()
                .any(|(index, value)| indices[index + 1..].contains(value))
            {
                errors.push("eigen_mode indices must be unique".to_string());
            }
            if branches
                .iter()
                .enumerate()
                .any(|(index, value)| branches[index + 1..].contains(value))
            {
                errors.push("eigen_mode branches must be unique".to_string());
            }
            if let Some(selector) = sample_selector {
                errors.extend(selector.validation_errors("eigen_mode.sample_selector"));
            }
        }
        OutputIR::DispersionCurve {
            name,
            include_branch_table: _,
        } => {
            if name.trim().is_empty() {
                errors.push("dispersion_curve name must not be empty".to_string());
            }
        }
        OutputIR::FrequencyResponseOutput { .. } => {
            // Observable enum constrains response output names.
        }
        OutputIR::EigenDiagnostics { .. } => {
            // No additional validation needed for diagnostics flags
        }
        OutputIR::SaveQuantity {
            quantity_id,
            every_seconds,
            ..
        } => {
            if quantity_id.trim().is_empty() {
                errors.push("save_quantity quantity_id must not be empty".to_string());
            }
            if !every_seconds.is_finite() || *every_seconds <= 0.0 {
                errors.push(format!(
                    "save_quantity '{}' must have finite positive every_seconds",
                    quantity_id
                ));
            }
        }
        OutputIR::TextureMonitor(monitor) => {
            monitor.validate_structural("sampling.outputs.texture_monitor", &mut errors);
        }
    }
}
if let Some(table_autosave) = &study.sampling().table_autosave {
    if table_autosave.kind != "table_autosave" {
        errors.push("sampling.table_autosave.kind must be 'table_autosave'".to_string());
    }
    if table_autosave.table_id.trim().is_empty() {
        errors.push("sampling.table_autosave.table_id must not be empty".to_string());
    }
    match (
        table_autosave.sample_period_s,
        table_autosave.sample_period_policy.as_ref(),
        table_autosave.resolved_sample_period_s,
        table_autosave.every_steps,
    ) {
        (None, None, None, None) => errors.push(
            "sampling.table_autosave requires sample_period_s or sample_period_policy"
                .to_string(),
        ),
        (Some(sample_period_s), None, None, None) => {
            if !sample_period_s.is_finite() || sample_period_s <= 0.0 {
                errors.push(
                    "sampling.table_autosave.sample_period_s must be finite and positive"
                        .to_string(),
                );
            }
        }
        (None, Some(policy), None, None) => validate_sampling_period_policy(
            "sampling.table_autosave.sample_period_policy",
            policy,
            &mut errors,
        ),
        (None, Some(policy), Some(resolved_sample_period_s), None) => {
            if !resolved_sample_period_s.is_finite() || resolved_sample_period_s <= 0.0 {
                errors.push(
                    "sampling.table_autosave.resolved_sample_period_s must be finite and positive"
                        .to_string(),
                );
            }
            validate_sampling_period_policy(
                "sampling.table_autosave.sample_period_policy",
                policy,
                &mut errors,
            );
        }
        (None, None, None, Some(every_steps)) => {
            if every_steps == 0 {
                errors.push(
                    "sampling.table_autosave.every_steps must be a positive accepted-step count"
                        .to_string(),
                );
            }
        }
        _ => errors.push(
            "sampling.table_autosave cadence state is ambiguous; use exactly one of explicit sample_period_s, unresolved sample_period_policy, sample_period_policy with resolved_sample_period_s, or every_steps"
                .to_string(),
        ),
    }
    let is_relaxation = matches!(&study, StudyIR::Relaxation { .. });
    if table_autosave.accepted_step_cadence().is_some() && !is_relaxation {
        errors.push(
            "sampling.table_autosave.every_steps is only valid for relaxation studies"
                .to_string(),
        );
    }
    if table_autosave.accepted_step_cadence().is_none() && is_relaxation {
        errors.push(
            "relaxation table_autosave must use every_steps; simulation-time cadence is not physically meaningful for relaxation"
                .to_string(),
        );
    }
    if table_autosave.quantities.is_empty() {
        errors.push("sampling.table_autosave.quantities must not be empty".to_string());
    }
    for quantity in &table_autosave.quantities {
        if quantity.trim().is_empty() {
            errors.push(
                "sampling.table_autosave.quantities must not contain empty ids".to_string(),
            );
        }
    }
}
if let Some(stage_autosave) = &study.sampling().stage_autosave {
    if let Err(stage_errors) = stage_autosave.validate_for_study(&study) {
        errors.extend(stage_errors);
    }
}
match &study {
    StudyIR::FieldOnly { sampling } => {
        if !sampling.outputs.is_empty()
            || sampling.table_autosave.is_some()
            || sampling.stage_autosave.is_some()
        {
            errors.push("field_only results must be owned by explicit field stages, not LLG sampling".into());
        }
    }
    StudyIR::AntennaFieldSolve { sampling, .. } => {
        if !sampling.outputs.is_empty()
            || sampling.table_autosave.is_some()
            || sampling.stage_autosave.is_some()
        {
            errors.push(
                "antenna_field_solve uses stage output requests, not magnetic time sampling"
                    .to_string(),
            );
        }
    }
    StudyIR::FloquetStability { dynamics, stability, sampling } => {
        validate_frequency_response_dynamics(dynamics, &mut errors);
        if let Err(stability_errors) = stability.validate() {
            errors.extend(stability_errors);
        }
        if !sampling.outputs.is_empty() || sampling.table_autosave.is_some() || sampling.stage_autosave.is_some() {
            errors.push("floquet_stability publishes a spectrum and does not use time-stage sampling".into());
        }
        if matches!(study.mechanics(), Some(mechanics) if !matches!(mechanics, MechanicsIR::Disabled)) {
            errors.push("floquet_stability does not support active mechanics".into());
        }
    }
    StudyIR::DispersiveNep { dynamics, nep, sampling } => {
        validate_frequency_response_dynamics(dynamics, &mut errors);
        if let Err(nep_errors) = nep.validate() {
            errors.extend(nep_errors);
        }
        if !sampling.outputs.is_empty() || sampling.table_autosave.is_some() || sampling.stage_autosave.is_some() {
            errors.push("dispersive_nep publishes its own modal results and does not use time-stage sampling".into());
        }
    }
    StudyIR::NonlinearDispersion { dynamics, orbit, sampling } => {
        validate_frequency_response_dynamics(dynamics, &mut errors);
        if let Err(orbit_errors) = orbit.validate() {
            errors.extend(orbit_errors);
        }
        if !sampling.outputs.is_empty() || sampling.table_autosave.is_some() || sampling.stage_autosave.is_some() {
            errors.push("nonlinear_dispersion uses phase-resolved orbit output, not time-stage sampling".into());
        }
        if matches!(study.mechanics(), Some(mechanics) if !matches!(mechanics, MechanicsIR::Disabled)) {
            errors.push("nonlinear_dispersion does not support active mechanics".into());
        }
    }
    StudyIR::TimeEvolution { dynamics, .. } => {
        validate_study_dynamics(dynamics, &mut errors);
        for output in &study.sampling().outputs {
            if matches!(
                output,
                OutputIR::EigenSpectrum { .. }
                    | OutputIR::EigenMode { .. }
                    | OutputIR::DispersionCurve { .. }
                    | OutputIR::FrequencyResponseOutput { .. }
            ) {
                errors.push(
                    "time_evolution outputs must be field/scalar/snapshot requests"
                        .to_string(),
                );
            }
        }
    }
    StudyIR::Relaxation {
        algorithm,
        dynamics,
        stop,
        ..
    } => {
        match (algorithm, dynamics) {
            (RelaxationAlgorithmIR::LlgOverdamped, Some(dynamics)) => {
                validate_study_dynamics(dynamics, &mut errors);
            }
            (RelaxationAlgorithmIR::LlgOverdamped, None) => errors.push(
                "relaxation algorithm 'llg_overdamped' requires dynamics".to_string(),
            ),
            (_, Some(_)) => errors.push(format!(
                "relaxation algorithm '{}' is a direct minimizer and requires dynamics=None",
                algorithm.as_str()
            )),
            (_, None) => {}
        }
        if stop
            .torque_tolerance_apm
            .is_some_and(|value| !value.is_finite() || value <= 0.0)
        {
            errors.push(
                "relaxation.stop.torque_tolerance_apm must be finite and positive"
                    .to_string(),
            );
        }
        if stop
            .energy_tolerance_j
            .is_some_and(|value| !value.is_finite() || value <= 0.0)
        {
            errors.push(
                "relaxation.stop.energy_tolerance_j must be finite and positive when provided"
                    .to_string(),
            );
        }
        if stop.max_steps.is_some_and(|value| value == 0) {
            errors.push("relaxation.stop.max_steps must be > 0".to_string());
        }
        if stop
            .max_relaxation_time_s
            .is_some_and(|value| !value.is_finite() || value <= 0.0)
        {
            errors.push(
                "relaxation.stop.max_relaxation_time_s must be finite and positive when provided"
                    .to_string(),
            );
        }
        if *algorithm != RelaxationAlgorithmIR::LlgOverdamped
            && stop.max_relaxation_time_s.is_some()
        {
            errors.push(format!(
                "relaxation algorithm '{}' is a direct minimizer and does not accept max_relaxation_time_s",
                algorithm.as_str()
            ));
        }
        if stop.torque_tolerance_apm.is_none()
            && stop.energy_tolerance_j.is_none()
            && stop.max_steps.is_none()
            && stop.max_relaxation_time_s.is_none()
        {
            errors.push("relaxation.stop requires at least one stop criterion".to_string());
        }
        for output in &study.sampling().outputs {
            if matches!(
                output,
                OutputIR::EigenSpectrum { .. }
                    | OutputIR::EigenMode { .. }
                    | OutputIR::DispersionCurve { .. }
                    | OutputIR::FrequencyResponseOutput { .. }
            ) {
                errors.push(
                    "relaxation outputs must be field/scalar/snapshot requests".to_string(),
                );
            }
        }
    }
    StudyIR::Eigenmodes {
        dynamics,
        operator,
        count,
        target,
        equilibrium,
        k_sampling,
        bias_field_sweep,
        normalization,
        damping_policy,
        spin_wave_bc,
        magnetostatic_bc,
        mode_tracking,
        include_mechanics,
        equilibrium_mechanics,
        mechanical_damping_policy,
        ..
    } => {
        validate_frequency_response_dynamics(dynamics, &mut errors);
        if *count == 0 {
            errors.push("eigenmodes.count must be > 0".to_string());
        }
        match operator.kind {
            EigenOperatorIR::LinearizedLlg => {}
            EigenOperatorIR::Full2x2 => {}
            EigenOperatorIR::Bdmm(basis) => {
                if *normalization != EigenNormalizationIR::UnitL2 {
                    errors.push("eigenmodes.bdmm requires unit_l2 normalization".to_string());
                }
                if basis.thickness_modes == Some(0) {
                    errors.push("eigenmodes.bdmm.thickness_modes must be positive".to_string());
                }
                if *damping_policy != EigenDampingPolicyIR::Ignore
                    || spin_wave_bc.kind() != SpinWaveBoundaryKindIR::Floquet
                    || !(magnetostatic_bc.is_open()
                        || *magnetostatic_bc == MagnetostaticBoundaryConditionIR::FloquetAirbox)
                    || ((!spin_wave_bc.boundary_pair_ids().is_empty() || !magnetostatic_bc.is_open())
                        && !operator.kind.is_fem_full_tangent())
                {
                    errors.push("eigenmodes.bdmm requires conservative Floquet dynamics and a full nodal basis for FEM boundary pairs or Floquet magnetostatics".to_string());
                }
                if matches!(equilibrium, EquilibriumSourceIR::Artifact { .. })
                    || bias_field_sweep.is_some()
                    || (mode_tracking.is_some() && !operator.kind.is_fem_full_tangent())
                    || *include_mechanics
                    || equilibrium_mechanics.is_some()
                    || mechanical_damping_policy.is_some()
                {
                    errors.push("eigenmodes.bdmm does not support artifact equilibrium, field sweeps, explicit mode tracking or mechanics".to_string());
                }
            }
        }
        match target {
            EigenTargetIR::Lowest => {}
            EigenTargetIR::Nearest { frequency_hz } => {
                if !frequency_hz.is_finite()
                    || *frequency_hz < 0.0
                    || (*frequency_hz == 0.0 && !matches!(operator.kind, EigenOperatorIR::Bdmm(_)))
                {
                    errors.push(
                        "eigenmodes.target.frequency_hz must be positive".to_string(),
                    );
                }
            }
            EigenTargetIR::FrequencyWindow {
                frequency_min_hz,
                frequency_max_hz,
            } => {
                if !frequency_min_hz.is_finite() || *frequency_min_hz < 0.0 {
                    errors.push(
                        "eigenmodes.target.frequency_min_hz must be finite and non-negative"
                            .to_string(),
                    );
                }
                if !frequency_max_hz.is_finite() || *frequency_max_hz <= 0.0 {
                    errors.push(
                        "eigenmodes.target.frequency_max_hz must be positive".to_string(),
                    );
                }
                if frequency_min_hz >= frequency_max_hz {
                    errors.push(
                        "eigenmodes.target.frequency_min_hz must be less than frequency_max_hz"
                            .to_string(),
                    );
                }
            }
        }
        if let EquilibriumSourceIR::Artifact { path } = equilibrium {
            if path.trim().is_empty() {
                errors.push(
                    "eigenmodes.equilibrium artifact path must not be empty".to_string(),
                );
            }
        }
        if let Some(k_sampling) = k_sampling {
            errors.extend(k_sampling.validation_errors("eigenmodes.k_sampling"));
        }
        if let Some(sweep) = bias_field_sweep {
            if sweep.samples_a_per_m.is_empty() {
                errors.push(
                    "eigenmodes.bias_field_sweep.samples_a_per_m must not be empty"
                        .to_string(),
                );
            }
            for (sample_index, sample) in sweep.samples_a_per_m.iter().enumerate() {
                if !sample.iter().all(|value| value.is_finite()) {
                    errors.push(format!(
                        "eigenmodes.bias_field_sweep.samples_a_per_m[{sample_index}] must contain finite A/m values"
                    ));
                }
            }
            if sweep.ordering != "declared" {
                errors.push(
                    "eigenmodes.bias_field_sweep.ordering must be 'declared'".to_string(),
                );
            }
            if !matches!(
                k_sampling,
                Some(KSamplingIR::Single {
                    k_vector: [0.0, 0.0, 0.0]
                })
            ) {
                errors
                    .push("eigenmodes.bias_field_sweep_requires_single_gamma".to_string());
            }
            if !operator.include_demag {
                errors.push("eigenmodes.bias_field_sweep_requires_demag".to_string());
            } else if let Some(root_context) = root_context {
                errors.extend(validate_eigenmodes_bias_sweep_demag_energy(root_context));
            }
            if *magnetostatic_bc != MagnetostaticBoundaryConditionIR::PeriodicAirboxK0 {
                errors.push(
                    "eigenmodes.bias_field_sweep_requires_periodic_airbox_k0".to_string(),
                );
            }
            if *damping_policy != EigenDampingPolicyIR::Ignore {
                errors.push("eigenmodes.bias_field_sweep_requires_alpha_zero".to_string());
            }
            if let Some(root_context) = root_context {
                errors.extend(validate_eigenmodes_bias_sweep_root_context(root_context));
            }
        }
        if let Some(root_context) = root_context {
            errors.extend(validate_eigenmodes_spin_torque_root_context(root_context));
        }
        if matches!(
            spin_wave_bc.kind(),
            SpinWaveBoundaryKindIR::Free
                | SpinWaveBoundaryKindIR::Pinned
                | SpinWaveBoundaryKindIR::SurfaceAnisotropy
        ) {
            match k_sampling {
                Some(KSamplingIR::Path { .. }) => {
                    errors.push(format!(
                        "eigenmodes.nonperiodic_spin_wave_bc_rejects_k_path: spin_wave_bc={:?} represents a finite non-periodic sample and cannot use k_sampling=Path",
                        spin_wave_bc.kind()
                    ));
                }
                Some(KSamplingIR::Single { k_vector })
                    if k_vector
                        .iter()
                        .any(|component| !component.is_finite() || component.abs() > 1.0e-12) =>
                {
                    errors.push(format!(
                        "eigenmodes.nonperiodic_spin_wave_bc_rejects_nonzero_k: spin_wave_bc={:?} represents a finite non-periodic sample and requires k=[0,0,0]",
                        spin_wave_bc.kind()
                    ));
                }
                _ => {}
            }
        }
        if *magnetostatic_bc == MagnetostaticBoundaryConditionIR::FloquetAirbox {
            if !operator.include_demag {
                errors.push("eigenmodes.floquet_airbox_requires_demag".to_string());
            }
            if spin_wave_bc.kind() != SpinWaveBoundaryKindIR::Floquet {
                errors.push(
                    "eigenmodes.floquet_airbox_requires_floquet_spin_wave_bc".to_string(),
                );
            }
            if let Some(root_context) = root_context {
                errors.extend(validate_eigenmodes_floquet_airbox_root_context(root_context));
            }
        }
        if *magnetostatic_bc == MagnetostaticBoundaryConditionIR::PeriodicAirboxK0 {
            if !operator.include_demag {
                errors.push("eigenmodes.k0_periodic_airbox_requires_demag".to_string());
            }
            if spin_wave_bc.kind() != SpinWaveBoundaryKindIR::Periodic {
                errors.push(
                    "eigenmodes.k0_periodic_airbox_requires_periodic_spin_wave_bc"
                        .to_string(),
                );
            }
            if !matches!(
                k_sampling,
                Some(KSamplingIR::Single {
                    k_vector: [0.0, 0.0, 0.0]
                })
            ) {
                errors.push(
                    "eigenmodes.k0_periodic_airbox_requires_exact_zero_k".to_string(),
                );
            }
            if let Some(root_context) = root_context {
                errors.extend(validate_eigenmodes_k0_root_context(root_context));
            }
        }
        if *magnetostatic_bc == MagnetostaticBoundaryConditionIR::OpenAirboxK0 {
            if !operator.include_demag {
                errors.push("eigenmodes.open_airbox_k0_requires_demag".to_string());
            }
            if !matches!(
                spin_wave_bc.kind(),
                SpinWaveBoundaryKindIR::Free | SpinWaveBoundaryKindIR::SurfaceAnisotropy
            ) {
                errors.push(
                    "eigenmodes.open_airbox_k0_requires_free_spin_wave_bc".to_string(),
                );
            }
            if !matches!(
                k_sampling,
                Some(KSamplingIR::Single {
                    k_vector: [0.0, 0.0, 0.0]
                })
            ) {
                errors.push("eigenmodes.open_airbox_k0_requires_exact_zero_k".to_string());
            }
            if let Some(root_context) = root_context {
                errors.extend(validate_eigenmodes_open_airbox_k0_root_context(root_context));
            }
        }
        let has_mode_output = study
            .sampling()
            .outputs
            .iter()
            .any(|output| matches!(output, OutputIR::EigenMode { .. }));
        let has_spectrum_output = study
            .sampling()
            .outputs
            .iter()
            .any(|output| matches!(output, OutputIR::EigenSpectrum { .. }));
        let has_dispersion_output = study
            .sampling()
            .outputs
            .iter()
            .any(|output| matches!(output, OutputIR::DispersionCurve { .. }));
        let has_diagnostics_output = study
            .sampling()
            .outputs
            .iter()
            .any(|output| matches!(output, OutputIR::EigenDiagnostics { .. }));
        if !has_mode_output
            && !has_spectrum_output
            && !has_dispersion_output
            && !has_diagnostics_output
        {
            errors.push(
                "eigenmodes study requires at least one eigen_spectrum, eigen_mode, dispersion_curve, or eigen_diagnostics output"
                    .to_string(),
            );
        }
        for output in &study.sampling().outputs {
            if matches!(
                output,
                OutputIR::Field { .. }
                    | OutputIR::FieldAuto { .. }
                    | OutputIR::FieldResolvedAuto { .. }
                    | OutputIR::Scalar { .. }
                    | OutputIR::ScalarAuto { .. }
                    | OutputIR::ScalarResolvedAuto { .. }
                    | OutputIR::Snapshot { .. }
            ) {
                errors.push(
                    "eigenmodes outputs must be eigen_spectrum/eigen_mode/dispersion_curve/eigen_diagnostics requests"
                        .to_string(),
                );
            }
        }
    }
    StudyIR::FrequencyResponse {
        dynamics,
        operator,
        equilibrium,
        k_sampling,
        excitation,
        frequencies_hz,
        solver_policy,
        ..
    } => {
        validate_frequency_response_dynamics(dynamics, &mut errors);
        match operator.kind {
            EigenOperatorIR::LinearizedLlg => {}
            EigenOperatorIR::Full2x2 => {}
            EigenOperatorIR::Bdmm(_) => {
                errors.push("frequency_response does not support the BDMM operator".to_string());
            }
        }
        if let EquilibriumSourceIR::Artifact { path } = equilibrium {
            if path.trim().is_empty() {
                errors.push(
                    "frequency_response.equilibrium artifact path must not be empty"
                        .to_string(),
                );
            }
        }
        if let Some(k_sampling) = k_sampling {
            errors.extend(k_sampling.validation_errors("frequency_response.k_sampling"));
        }
        if !excitation
            .field_au_per_m
            .iter()
            .all(|value| value.is_finite())
        {
            errors.push(
                "frequency_response.excitation.field_au_per_m must contain finite values"
                    .to_string(),
            );
        }
        if !excitation.phase_rad.is_finite() {
            errors
                .push("frequency_response.excitation.phase_rad must be finite".to_string());
        }
        if frequencies_hz.values_hz.is_empty() {
            errors.push(
                "frequency_response.frequencies_hz.values_hz must not be empty".to_string(),
            );
        }
        if frequencies_hz
            .values_hz
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
        {
            errors.push(
                "frequency_response.frequencies_hz.values_hz entries must be finite and > 0"
                    .to_string(),
            );
        }
        if let Some(policy) = solver_policy {
            if let Err(message) = policy.validate_preconditioner_workspace() {
                errors.push(message.to_owned());
            }
            if let Some(rtol) = policy.rtol {
                if !rtol.is_finite() || rtol <= 0.0 {
                    errors.push(
                        "frequency_response.solver_policy.rtol must be finite and > 0"
                            .to_string(),
                    );
                }
            }
            if let Some(0) = policy.max_iterations {
                errors.push(
                    "frequency_response.solver_policy.max_iterations must be > 0"
                        .to_string(),
                );
            }
            if let Some(0) = policy.restart_iterations {
                errors.push(
                    "frequency_response.solver_policy.restart_iterations must be > 0"
                        .to_string(),
                );
            }
            if let (Some(restart), Some(max)) =
                (policy.restart_iterations, policy.max_iterations)
            {
                if restart > max {
                    errors.push(
                        "frequency_response.solver_policy.restart_iterations must be <= max_iterations"
                            .to_string(),
                    );
                }
            }
        }
        let has_mode_output = study
            .sampling()
            .outputs
            .iter()
            .any(|output| matches!(output, OutputIR::EigenMode { .. }));
        let has_spectrum_output = study
            .sampling()
            .outputs
            .iter()
            .any(|output| matches!(output, OutputIR::EigenSpectrum { .. }));
        let has_response_output = study
            .sampling()
            .outputs
            .iter()
            .any(|output| matches!(output, OutputIR::FrequencyResponseOutput { .. }));
        if !has_mode_output && !has_spectrum_output && !has_response_output {
            errors.push(
                "frequency_response study requires at least one frequency_response_output, eigen_spectrum, or eigen_mode output"
                    .to_string(),
            );
        }
        for output in &study.sampling().outputs {
            if matches!(
                output,
                OutputIR::Field { .. }
                    | OutputIR::FieldAuto { .. }
                    | OutputIR::FieldResolvedAuto { .. }
                    | OutputIR::Scalar { .. }
                    | OutputIR::ScalarAuto { .. }
                    | OutputIR::ScalarResolvedAuto { .. }
                    | OutputIR::Snapshot { .. }
            ) {
                errors.push(
                    "frequency_response outputs must be frequency_response_output/eigen_spectrum/eigen_mode/dispersion_curve requests"
                        .to_string(),
                );
            }
        }
    }
    StudyIR::Hysteresis {
        direction,
        orientation,
        measurement_axis,
        angular_family,
        initial_protocol,
        initial_state_ref,
        saturation,
        branch_mode,
        storage,
        field_min_mT,
        field_max_mT,
        field_step_mT,
        field_values_mT,
        field_unit_provenance,
        settle_pipeline,
        field_schedule,
        schedule_refinements,
        adaptive_refinement,
        auto_field_schedule,
        minor_loops,
        dc_bias_current,
        circuit_id,
        bias_field_mT,
        dynamics,
        supervisor,
        ..
    } => {
        if let Some(dynamics) = dynamics {
            if dynamics.is_llb() {
                errors.push(
                    "study.stages[].hysteresis does not support LLB dynamics; use LLG dynamics"
                        .to_string(),
                );
            } else {
                validate_study_dynamics(dynamics, &mut errors);
            }
        }
        if !dc_bias_current.is_finite() {
            errors.push("study.stages[].hysteresis.dc_bias_current must be finite".to_string());
        }
        if bias_field_mT.as_ref().is_some_and(|bias| !vector_is_finite(bias)) {
            errors.push(
                "study.stages[].hysteresis.bias_field_mT must contain finite values".to_string(),
            );
        }
        if circuit_id
            .as_deref()
            .is_some_and(|cid| cid.trim().is_empty())
        {
            errors.push("study.stages[].hysteresis.circuit_id must not be empty".to_string());
        }
        if field_min_mT.is_some_and(|value| !value.is_finite()) {
            errors
                .push("study.stages[].hysteresis.field_min_mT must be finite".to_string());
        }
        if field_max_mT.is_some_and(|value| !value.is_finite()) {
            errors
                .push("study.stages[].hysteresis.field_max_mT must be finite".to_string());
        }
        if let Some(d) = direction {
            if !vector_is_finite(d) {
                errors.push(
                    "study.stages[].hysteresis.direction must contain finite values"
                        .to_string(),
                );
            } else if vector_norm_sq(d) <= 1e-30 {
                errors.push(
                    "study.stages[].hysteresis.direction must not be the zero vector"
                        .to_string(),
                );
            }
        }
        validate_hysteresis_orientation(orientation.as_ref(), &mut errors);
        validate_hysteresis_measurement_axis(measurement_axis, &mut errors);
        if let Some(family) = angular_family {
            validate_hysteresis_angular_family(family, &mut errors);
        }
        if !matches!(
            initial_protocol.as_str(),
            "as_authored"
                | "zero_field_relaxed"
                | "positive_saturation"
                | "negative_saturation"
                | "checkpoint"
        ) {
            errors.push(
                "study.stages[].hysteresis.initial_protocol is unsupported".to_string(),
            );
        }
        if initial_protocol == "checkpoint"
            && initial_state_ref.as_deref().is_none_or(str::is_empty)
        {
            errors.push(
                "study.stages[].hysteresis.initial_state_ref is required when initial_protocol is checkpoint"
                    .to_string(),
            );
        }
        if !matches!(
            branch_mode.as_str(),
            "major_loop"
                | "major_with_minor_loops"
                | "virgin_curve"
                | "virgin_then_major_loop"
        ) {
            errors.push("study.stages[].hysteresis.branch_mode is unsupported".to_string());
        }
        if let Some(probe) = saturation {
            validate_hysteresis_saturation_probe(probe, &mut errors);
        }
        if let Some(policy) = storage {
            validate_hysteresis_storage(policy, &mut errors);
        }
        if field_values_mT.as_ref().is_some_and(Vec::is_empty) {
            errors.push(
                "study.stages[].hysteresis.field_values_mT must not be empty".to_string(),
            );
        }
        if let Some(values) = field_values_mT {
            for (idx, value) in values.iter().enumerate() {
                if !value.is_finite() {
                    errors.push(format!(
                        "study.stages[].hysteresis.field_values_mT[{}] must be finite",
                        idx
                    ));
                }
            }
        }
        if let Some(provenance) = field_unit_provenance {
            validate_hysteresis_field_unit_provenance(provenance, &mut errors);
        }
        if let Some(step) = field_step_mT {
            if !step.is_finite() {
                errors.push(
                    "study.stages[].hysteresis.field_step_mT must be finite".to_string(),
                );
            } else if *step == 0.0 {
                errors.push(
                    "study.stages[].hysteresis.field_step_mT must not be zero".to_string(),
                );
            }
        }
        if let Some(sched) = field_schedule {
            if sched.segments.is_empty() {
                errors.push(
                    "study.stages[].hysteresis.field_schedule.segments must not be empty"
                        .to_string(),
                );
            }
            for (idx, seg) in sched.segments.iter().enumerate() {
                if seg.segment_id.trim().is_empty() {
                    errors.push(format!("study.stages[].hysteresis.field_schedule.segments[{}].segment_id must not be empty", idx));
                }
                if seg.step <= 0.0 {
                    errors.push(format!("study.stages[].hysteresis.field_schedule.segments[{}].step must be positive", idx));
                }
                if !seg.start.is_finite() || !seg.stop.is_finite() || !seg.step.is_finite()
                {
                    errors.push(format!("study.stages[].hysteresis.field_schedule.segments[{}] start, stop, and step must be finite", idx));
                }
                if seg.start == seg.stop {
                    errors.push(format!("study.stages[].hysteresis.field_schedule.segments[{}].start and stop must differ", idx));
                }
                if !matches!(
                    seg.endpoint_policy.as_str(),
                    "include_stop" | "skip_start" | "include_both"
                ) {
                    errors.push(format!("study.stages[].hysteresis.field_schedule.segments[{}].endpoint_policy is unsupported", idx));
                }
            }
        }
        if let Some(windows) = schedule_refinements {
            validate_hysteresis_field_windows(windows, &mut errors);
        }
        if let Some(policy) = adaptive_refinement {
            validate_hysteresis_adaptive_refinement(policy, &mut errors);
        }
        if let Some(auto_sched) = auto_field_schedule {
            validate_hysteresis_auto_field_schedule(
                auto_sched,
                *field_min_mT,
                *field_max_mT,
                *field_step_mT,
                field_values_mT.as_ref(),
                field_schedule.as_ref(),
                &mut errors,
            );
        }
        if let Some(loops) = minor_loops {
            validate_hysteresis_minor_loops(loops, &mut errors);
        }
        if let Some(sup) = supervisor {
            sup.validate("study.stages[].hysteresis.supervisor", &mut errors);
        }
        if let Some(pipeline) = settle_pipeline {
            match pipeline {
                SettlePipelineIR::Sequence { steps } => {
                    if steps.is_empty() {
                        errors.push(
                            "study.stages[].hysteresis.settle_pipeline must not be empty"
                                .to_string(),
                        );
                    }
                    for (idx, step) in steps.iter().enumerate() {
                        validate_settle_step(step, idx, &mut errors);
                        if settle_non_convergence(step) == "run_next_algorithm"
                            && idx + 1 == steps.len()
                        {
                            errors.push(format!("study.stages[].hysteresis.settle_pipeline.steps[{}].on_non_convergence run_next_algorithm requires a following step", idx));
                        }
                    }
                }
                SettlePipelineIR::Tree { default, branches } => {
                    validate_settle_step(default, 0, &mut errors);
                    if settle_non_convergence(default) == "run_next_algorithm"
                        && !branches.iter().any(|branch| {
                            matches!(
                                branch.when.as_str(),
                                "non_converged" | "fallback" | "run_next_algorithm"
                            )
                        })
                    {
                        errors.push("study.stages[].hysteresis.settle_pipeline.default.on_non_convergence run_next_algorithm requires a non_converged fallback branch".to_string());
                    }
                    for (idx, branch) in branches.iter().enumerate() {
                        validate_settle_step(&branch.run, idx + 1, &mut errors);
                    }
                }
            }
        }
    }
    StudyIR::IvSweep {
        schema_version,
        schedule,
        circuit_id,
        settle_policy,
        stop_on_breakdown_ratio,
        ..
    } => {
        if schema_version != "mtj_iv_sweep_stage.v1" {
            errors.push(format!(
                "study.iv_sweep.schema_version must be 'mtj_iv_sweep_stage.v1', got '{}'",
                schema_version
            ));
        }
        if schedule.is_empty() || schedule.iter().any(|v| !v.is_finite()) {
            errors.push("study.iv_sweep.schedule must be a non-empty list of finite values".to_string());
        }
        if circuit_id
            .as_deref()
            .is_some_and(|cid| cid.trim().is_empty())
        {
            errors.push("study.iv_sweep.circuit_id must not be empty".to_string());
        }
        if settle_policy != "damped_llg_steady_state" {
            errors.push("study.iv_sweep.settle_policy must be 'damped_llg_steady_state'".to_string());
        }
        if !stop_on_breakdown_ratio.is_finite() || *stop_on_breakdown_ratio <= 0.0 {
            errors.push("study.iv_sweep.stop_on_breakdown_ratio must be finite and > 0".to_string());
        }
    }
    StudyIR::BiasCurrentSweep {
        schema_version,
        currents_a,
        transient_discard_s,
        window_duration_s,
        circuit_id,
        ..
    } => {
        if schema_version != "mtj_bias_current_sweep_stage.v1" {
            errors.push(format!(
                "study.bias_current_sweep.schema_version must be 'mtj_bias_current_sweep_stage.v1', got '{}'",
                schema_version
            ));
        }
        if currents_a.is_empty() || currents_a.iter().any(|v| !v.is_finite()) {
            errors.push("study.bias_current_sweep.currents_a must be non-empty finite values".to_string());
        }
        if !transient_discard_s.is_finite() || *transient_discard_s < 0.0 {
            errors.push("study.bias_current_sweep.transient_discard_s must be finite and >= 0".to_string());
        }
        if !window_duration_s.is_finite() || *window_duration_s <= 0.0 {
            errors.push("study.bias_current_sweep.window_duration_s must be finite and > 0".to_string());
        }
        if circuit_id
            .as_deref()
            .is_some_and(|cid| cid.trim().is_empty())
        {
            errors.push("study.bias_current_sweep.circuit_id must not be empty".to_string());
        }
    }
    StudyIR::RfFrequencySweep {
        schema_version,
        frequencies_hz,
        rf_power_dbm,
        circuit_id,
        field_vector_t,
        field_schedule_t,
        dc_bias_current,
        transient_cycles,
        average_cycles,
        ..
    } => {
        if schema_version != "mtj_rf_frequency_sweep_stage.v1" {
            errors.push(format!(
                "study.rf_frequency_sweep.schema_version must be 'mtj_rf_frequency_sweep_stage.v1', got '{}'",
                schema_version
            ));
        }
        if frequencies_hz.is_empty() || frequencies_hz.iter().any(|f| !f.is_finite() || *f <= 0.0) {
            errors.push("study.rf_frequency_sweep.frequencies_hz must be non-empty finite positive values".to_string());
        }
        match rf_power_dbm {
            RfPowerSpecIR::Scalar(p) => {
                if !p.is_finite() {
                    errors.push("study.rf_frequency_sweep.rf_power_dbm must be finite".to_string());
                }
            }
            RfPowerSpecIR::List(ps) => {
                if ps.is_empty() || ps.iter().any(|p| !p.is_finite()) {
                    errors.push("study.rf_frequency_sweep.rf_power_dbm list must be non-empty finite values".to_string());
                }
            }
        }
        if field_vector_t.is_some() && field_schedule_t.is_some() {
            errors.push("study.rf_frequency_sweep.field_vector_T and field_schedule_t are mutually exclusive".to_string());
        }
        if let Some(v) = field_vector_t {
            if !vector_is_finite(v) {
                errors.push("study.rf_frequency_sweep.field_vector_T must be finite".to_string());
            }
        }
        if let Some(sched) = field_schedule_t {
            if sched.is_empty() || sched.iter().any(|v| !vector_is_finite(v)) {
                errors.push("study.rf_frequency_sweep.field_schedule_t must be non-empty finite vectors".to_string());
            }
        }
        if !dc_bias_current.is_finite() {
            errors.push("study.rf_frequency_sweep.dc_bias_current must be finite".to_string());
        }
        if *transient_cycles < 1 || *average_cycles < 1 {
            errors.push("study.rf_frequency_sweep transient_cycles and average_cycles must be >= 1".to_string());
        }
        if circuit_id
            .as_deref()
            .is_some_and(|cid| cid.trim().is_empty())
        {
            errors.push("study.rf_frequency_sweep.circuit_id must not be empty".to_string());
        }
    }
}
    errors
}

pub(crate) fn validate_study_root_context_contracts(
    study: &StudyIR,
    root_context: &StudyRootValidationContext<'_>,
) -> Vec<String> {
    let mut errors = Vec::new();
    if let StudyIR::Eigenmodes {
        operator,
        bias_field_sweep,
        magnetostatic_bc,
        ..
    } = study
    {
        errors.extend(validate_eigenmodes_spin_torque_root_context(root_context));
        if bias_field_sweep.is_some() {
            if operator.include_demag {
                errors.extend(validate_eigenmodes_bias_sweep_demag_energy(root_context));
            }
            errors.extend(validate_eigenmodes_bias_sweep_root_context(root_context));
        }
        if *magnetostatic_bc == MagnetostaticBoundaryConditionIR::FloquetAirbox {
            errors.extend(validate_eigenmodes_floquet_airbox_root_context(root_context));
        }
        if *magnetostatic_bc == MagnetostaticBoundaryConditionIR::PeriodicAirboxK0 {
            errors.extend(validate_eigenmodes_k0_root_context(root_context));
        }
        if *magnetostatic_bc == MagnetostaticBoundaryConditionIR::OpenAirboxK0 {
            errors.extend(validate_eigenmodes_open_airbox_k0_root_context(root_context));
        }
    }
    errors
}

fn validate_eigenmodes_floquet_airbox_root_context(
    root_context: &StudyRootValidationContext<'_>,
) -> Vec<String> {
    let mut errors = Vec::new();
    if !root_context
        .energy_terms
        .iter()
        .any(|term| matches!(term, EnergyTermIR::Demag { .. }))
    {
        errors.push("eigenmodes.floquet_airbox_requires_demag_energy".to_string());
    }
    errors
}

fn physics_graph_module_explicitly_disabled(
    physics_graph: Option<&serde_json::Value>,
    kind: &str,
    module_id: Option<&str>,
) -> bool {
    let (Some(graph), Some(id)) = (physics_graph, module_id) else {
        return false;
    };
    let Some(modules) = graph.get("modules").and_then(serde_json::Value::as_array) else {
        return false;
    };
    modules.iter().any(|module| {
        module.get("kind").and_then(serde_json::Value::as_str) == Some(kind)
            && module.get("id").and_then(serde_json::Value::as_str) == Some(id)
            && !matches!(
                module.get("activation").and_then(serde_json::Value::as_str),
                Some("active" | "configured") | None
            )
    })
}

fn vector3_is_nonzero(vector: [f64; 3]) -> bool {
    vector.iter().any(|value| !value.is_finite() || *value != 0.0)
}

fn current_transport_source_is_active_nonzero(
    current_modules: &[CurrentModuleIR],
    physics_graph: Option<&serde_json::Value>,
    source_name: &str,
) -> bool {
    if physics_graph_module_explicitly_disabled(physics_graph, "current_transport", Some(source_name))
    {
        return false;
    }
    let Some(module) = current_modules.iter().find(|candidate| {
        matches!(
            candidate,
            CurrentModuleIR::CurrentTransport { name, .. } if name == source_name
        )
    }) else {
        // Missing/unresolved transport references fail closed.
        return true;
    };
    match module {
        CurrentModuleIR::CurrentTransport {
            model: CurrentTransportModelIR::PrescribedDensity,
            current_density: Some(density),
            ..
        } => vector3_is_nonzero(*density),
        CurrentModuleIR::CurrentTransport { .. } => true,
        CurrentModuleIR::AntennaFieldSource { .. } => false,
    }
}

/// Canonical fail-closed C-7 check for active non-zero STT, SOT, and spin/current
/// transport drives on `StudyIR::Eigenmodes`.
pub fn eigenmodes_spin_torque_errors(problem: &ProblemIR) -> Vec<String> {
    if !matches!(problem.study, StudyIR::Eigenmodes { .. }) {
        return Vec::new();
    }
    validate_eigenmodes_spin_torque_root_context(&StudyRootValidationContext {
        energy_terms: &problem.energy_terms,
        materials: &problem.materials,
        backend_policy: &problem.backend_policy,
        validation_profile: &problem.validation_profile,
        pbc: problem.pbc.as_ref(),
        current_modules: &problem.current_modules,
        spin_torque_modules: &problem.spin_torque_modules,
        spin_transport_modules: &problem.spin_transport_modules,
        legacy_current_density: problem.current_density,
        physics_graph: problem.physics_graph.as_ref(),
    })
}

fn validate_eigenmodes_spin_torque_root_context(
    root_context: &StudyRootValidationContext<'_>,
) -> Vec<String> {
    let mut errors = Vec::new();
    let check_vector_drive = |current_density: Option<[f64; 3]>, current_source: Option<&str>| {
        match (current_density, current_source) {
            (Some(density), None) => vector3_is_nonzero(density),
            (None, Some(source)) => current_transport_source_is_active_nonzero(
                root_context.current_modules,
                root_context.physics_graph,
                source,
            ),
            (Some(density), Some(source)) => {
                vector3_is_nonzero(density)
                    || current_transport_source_is_active_nonzero(
                        root_context.current_modules,
                        root_context.physics_graph,
                        source,
                    )
            }
            (None, None) => true,
        }
    };

    for (index, module) in root_context.spin_torque_modules.iter().enumerate() {
        let module_id = match module {
            SpinTorqueModuleIR::Slonczewski { id, .. } | SpinTorqueModuleIR::ZhangLi { id, .. } => {
                id.as_deref()
            }
            SpinTorqueModuleIR::DriftDiffusionSpinTorque { id, .. }
            | SpinTorqueModuleIR::PrescribedSot { id, .. } => Some(id.as_str()),
            SpinTorqueModuleIR::InterfaceCpp { .. }
            | SpinTorqueModuleIR::DriftDiffusion { .. }
            | SpinTorqueModuleIR::SpinOrbitTorque { .. } => None,
        };
        if physics_graph_module_explicitly_disabled(
            root_context.physics_graph,
            "spin_torque",
            module_id,
        ) {
            continue;
        }
        let (family, active) = match module {
            SpinTorqueModuleIR::ZhangLi {
                current_density,
                current_source,
                ..
            } => (
                "zhang_li",
                check_vector_drive(*current_density, current_source.as_deref()),
            ),
            SpinTorqueModuleIR::Slonczewski {
                current_density,
                current_source,
                ..
            } => (
                "slonczewski",
                check_vector_drive(*current_density, current_source.as_deref()),
            ),
            SpinTorqueModuleIR::InterfaceCpp {
                current_density,
                current_source,
                ..
            } => (
                "interface_cpp",
                check_vector_drive(*current_density, current_source.as_deref()),
            ),
            SpinTorqueModuleIR::DriftDiffusion {
                current_density,
                current_source,
                ..
            } => (
                "drift_diffusion",
                check_vector_drive(*current_density, current_source.as_deref()),
            ),
            SpinTorqueModuleIR::DriftDiffusionSpinTorque { solve_id, .. } => {
                let transport_active = root_context
                    .spin_transport_modules
                    .iter()
                    .find(|transport| transport.id == *solve_id)
                    .map_or(true, |transport| {
                        !physics_graph_module_explicitly_disabled(
                            root_context.physics_graph,
                            "spin_transport",
                            Some(transport.id.as_str()),
                        ) && current_transport_source_is_active_nonzero(
                            root_context.current_modules,
                            root_context.physics_graph,
                            &transport.current_source_id,
                        )
                    });
                ("drift_diffusion_spin_torque", transport_active)
            }
            SpinTorqueModuleIR::SpinOrbitTorque {
                charge_current_density_a_per_m2,
                current_source,
                ..
            } => {
                let active = match (charge_current_density_a_per_m2, current_source.as_deref()) {
                    (Some(j), None) => !j.is_finite() || *j != 0.0,
                    (None, Some(source)) => current_transport_source_is_active_nonzero(
                        root_context.current_modules,
                        root_context.physics_graph,
                        source,
                    ),
                    _ => true,
                };
                ("spin_orbit_torque", active)
            }
            SpinTorqueModuleIR::PrescribedSot { formula, .. } => {
                let active = match formula {
                    PrescribedSotFormulaIR::FullmagV1 { drive, .. } => match drive {
                        PrescribedSotV1DriveIR::SignedScalar {
                            current_density_apm2,
                            ..
                        } => !current_density_apm2.is_finite() || *current_density_apm2 != 0.0,
                        PrescribedSotV1DriveIR::VectorCurrentSource {
                            current_source_id, ..
                        } => current_transport_source_is_active_nonzero(
                            root_context.current_modules,
                            root_context.physics_graph,
                            current_source_id,
                        ),
                    },
                    PrescribedSotFormulaIR::LegacyFullmagV0 { drive, .. } => match drive {
                        PrescribedSotLegacyDriveIR::LegacyScalarMagnitude {
                            raw_charge_current_density_apm2,
                        } => {
                            !raw_charge_current_density_apm2.is_finite()
                                || *raw_charge_current_density_apm2 != 0.0
                        }
                        PrescribedSotLegacyDriveIR::LegacyCurrentSourceNorm {
                            current_source_id,
                        } => current_transport_source_is_active_nonzero(
                            root_context.current_modules,
                            root_context.physics_graph,
                            current_source_id,
                        ),
                    },
                };
                ("prescribed_sot", active)
            }
        };
        if active {
            errors.push(format!(
                "eigenmodes.spin_torque_unsupported: spin_torque_modules[{index}] ({family}) has non-zero current drive; non-Hermitian current-driven STT/SOT eigenmode linearization is not yet implemented (set current density to 0 or disable the torque module)"
            ));
        }
    }

    if let Some(density) = root_context.legacy_current_density {
        if vector3_is_nonzero(density) {
            errors.push(
                "eigenmodes.legacy_stt_unsupported: non-zero legacy current_density / STT is not supported on StudyIR::Eigenmodes; non-Hermitian STT linearization is not yet implemented"
                    .to_string(),
            );
        }
    }

    for (index, module) in root_context.spin_transport_modules.iter().enumerate() {
        if physics_graph_module_explicitly_disabled(
            root_context.physics_graph,
            "spin_transport",
            Some(module.id.as_str()),
        ) {
            continue;
        }
        if current_transport_source_is_active_nonzero(
            root_context.current_modules,
            root_context.physics_graph,
            &module.current_source_id,
        ) {
            errors.push(format!(
                "eigenmodes.spin_transport_unsupported: spin_transport_modules[{index}] ('{}') has an active current drive and is not supported on StudyIR::Eigenmodes",
                module.id
            ));
        }
    }

    for (index, module) in root_context.current_modules.iter().enumerate() {
        let CurrentModuleIR::CurrentTransport { name, .. } = module else {
            continue;
        };
        if current_transport_source_is_active_nonzero(
            root_context.current_modules,
            root_context.physics_graph,
            name,
        ) {
            errors.push(format!(
                "eigenmodes.current_transport_unsupported: current_modules[{index}] ('{name}') has an active current drive and is not supported on StudyIR::Eigenmodes"
            ));
        }
    }

    errors
}

/// Root checks for the isolated open-airbox K0 lane: double precision, a
/// Demag energy term and no periodic axes (the Robin condition covers the
/// whole outer boundary).
fn validate_eigenmodes_open_airbox_k0_root_context(
    root_context: &StudyRootValidationContext<'_>,
) -> Vec<String> {
    let mut errors = Vec::new();
    if root_context.backend_policy.execution_precision != ExecutionPrecision::Double {
        errors.push("eigenmodes.open_airbox_k0_requires_double_precision".to_string());
    }
    if !root_context
        .energy_terms
        .iter()
        .any(|term| matches!(term, EnergyTermIR::Demag { .. }))
    {
        errors.push("eigenmodes.open_airbox_k0_requires_demag_energy".to_string());
    }
    if root_context
        .pbc
        .is_some_and(|periodicity| periodicity.axes.iter().any(|axis| *axis == AxisBoundary::Periodic))
    {
        errors.push("eigenmodes.open_airbox_k0_rejects_periodic_axes".to_string());
    }
    errors
}

fn validate_eigenmodes_bias_sweep_demag_energy(
    root_context: &StudyRootValidationContext<'_>,
) -> Vec<String> {
    let mut errors = Vec::new();
    if !root_context
        .energy_terms
        .iter()
        .any(|term| matches!(term, EnergyTermIR::Demag { .. }))
    {
        errors.push("eigenmodes.bias_field_sweep_requires_demag".to_string());
    }
    errors
}

fn validate_eigenmodes_bias_sweep_root_context(
    root_context: &StudyRootValidationContext<'_>,
) -> Vec<String> {
    let mut errors = Vec::new();
    if root_context
        .materials
        .iter()
        .any(|material| material.damping != 0.0)
    {
        errors.push("eigenmodes.bias_field_sweep_requires_alpha_zero".to_string());
    }
    if root_context.backend_policy.execution_precision != ExecutionPrecision::Double {
        errors.push("eigenmodes.bias_field_sweep_requires_double_precision".to_string());
    }
    if root_context.validation_profile.execution_mode != ExecutionMode::Strict {
        errors.push("eigenmodes.bias_field_sweep_requires_strict_execution_mode".to_string());
    }
    validate_xy_periodic_open_z(
        root_context.pbc,
        "eigenmodes.bias_field_sweep_rejects_fully_periodic_3d",
        "eigenmodes.bias_field_sweep_requires_xy_periodic_open_z",
        &mut errors,
    );
    errors
}

fn validate_eigenmodes_k0_root_context(
    root_context: &StudyRootValidationContext<'_>,
) -> Vec<String> {
    let mut errors = Vec::new();
    if root_context.backend_policy.execution_precision != ExecutionPrecision::Double {
        errors.push("eigenmodes.k0_periodic_airbox_requires_double_precision".to_string());
    }
    if !root_context
        .energy_terms
        .iter()
        .any(|term| matches!(term, EnergyTermIR::Demag { .. }))
    {
        errors.push("eigenmodes.k0_periodic_airbox_requires_demag_energy".to_string());
    }
    validate_xy_periodic_open_z(
        root_context.pbc,
        "eigenmodes.k0_periodic_airbox_rejects_fully_periodic_3d",
        "eigenmodes.k0_periodic_airbox_requires_xy_periodic_open_z",
        &mut errors,
    );
    errors
}

fn validate_xy_periodic_open_z(
    pbc: Option<&FdmPeriodicityIR>,
    fully_periodic_message: &str,
    missing_xy_periodic_message: &str,
    errors: &mut Vec<String>,
) {
    match pbc {
        Some(periodicity)
            if periodicity.axes
                == [
                    AxisBoundary::Periodic,
                    AxisBoundary::Periodic,
                    AxisBoundary::Open,
                ] => {}
        Some(periodicity) if periodicity.axes[2] == AxisBoundary::Periodic => {
            errors.push(fully_periodic_message.to_string());
        }
        _ => errors.push(missing_xy_periodic_message.to_string()),
    }
}

fn validate_mtj_problem_extensions(problem: &ProblemIR, errors: &mut Vec<String>) {
    if let Some(version) = problem.mtj_schema_version.as_deref() {
        if version != mtj::MTJ_SCHEMA_VERSION {
            errors.push(format!(
                "mtj_schema_version must be '{}', got '{}'",
                mtj::MTJ_SCHEMA_VERSION,
                version
            ));
        }
    }
    let mut eb_ids = std::collections::HashSet::new();
    for (idx, eb) in problem.exchange_bias_interfaces.iter().enumerate() {
        eb.validate(&format!("exchange_bias_interfaces[{idx}]"), errors);
        if !eb_ids.insert(eb.id.as_str()) {
            errors.push(format!(
                "duplicate exchange_bias_interfaces id '{}'",
                eb.id
            ));
        }
    }
    let allow_fem_prescribed_vcma = problem.backend_policy.requested_backend == BackendTarget::Fem
        && problem
            .problem_meta
            .runtime_metadata
            .get("mtj_prescribed_barrier_voltage_v")
            .is_some_and(|raw| {
                raw.as_f64().is_some_and(f64::is_finite)
                    || raw.as_object().is_some_and(|map| {
                        map.values().any(|v| v.as_f64().is_some_and(f64::is_finite))
                    })
            });
    let mut ipma_ids = std::collections::HashSet::new();
    for (idx, ipma) in problem.interfacial_anisotropies.iter().enumerate() {
        ipma.validate_with_context(
            &format!("interfacial_anisotropies[{idx}]"),
            allow_fem_prescribed_vcma,
            errors,
        );
        if !ipma_ids.insert(ipma.id.as_str()) {
            errors.push(format!(
                "duplicate interfacial_anisotropies id '{}'",
                ipma.id
            ));
        }
    }
    let mut tb_ids = std::collections::HashSet::new();
    for (idx, tb) in problem.tunnel_barriers.iter().enumerate() {
        tb.validate(&format!("tunnel_barriers[{idx}]"), errors);
        if !tb_ids.insert(tb.id.as_str()) {
            errors.push(format!("duplicate tunnel_barriers id '{}'", tb.id));
        }
    }
    let mut circ_ids = std::collections::HashSet::new();
    for (idx, circ) in problem.external_circuits.iter().enumerate() {
        circ.validate(&format!("external_circuits[{idx}]"), errors);
        if !circ_ids.insert(circ.id.as_str()) {
            errors.push(format!("duplicate external_circuits id '{}'", circ.id));
        }
        if !tb_ids.contains(circ.tunnel_barrier_id.as_str()) {
            errors.push(format!(
                "external_circuits[{idx}] references unknown tunnel_barrier_id '{}'",
                circ.tunnel_barrier_id
            ));
        }
    }

    let mut magnet_owner_index: BTreeMap<&str, usize> = BTreeMap::new();
    for (mag_idx, magnet) in problem.magnets.iter().enumerate() {
        magnet_owner_index.insert(magnet.name.as_str(), mag_idx);
        if let Some(oid) = magnet.object_id.as_deref() {
            magnet_owner_index.insert(oid, mag_idx);
        }
    }
    let mut voronoi_seen_magnets = std::collections::HashSet::new();
    for (idx, vf) in problem.voronoi_fields.iter().enumerate() {
        vf.validate(&format!("voronoi_fields[{idx}]"), errors);
        match magnet_owner_index.get(vf.object_id.as_str()).copied() {
            Some(mag_idx) => {
                if !voronoi_seen_magnets.insert(mag_idx) {
                    errors.push(format!(
                        "voronoi_fields[{idx}] duplicate voronoi_granular field for magnet '{}'",
                        vf.object_id
                    ));
                }
            }
            None => {
                errors.push(format!(
                    "voronoi_fields[{idx}].object_id '{}' does not reference a known magnet",
                    vf.object_id
                ));
            }
        }
    }

    let mut seen_asset_ids = std::collections::HashSet::new();
    for (idx, asset) in problem.material_field_assets.iter().enumerate() {
        if asset.asset_id.trim().is_empty() {
            errors.push(format!("material_field_assets[{idx}].asset_id must not be empty"));
        } else if !seen_asset_ids.insert(asset.asset_id.as_str()) {
            errors.push(format!(
                "duplicate material_field_assets asset_id '{}'",
                asset.asset_id
            ));
        }
        if asset.owner_object_id.trim().is_empty() {
            errors.push(format!(
                "material_field_assets[{idx}].owner_object_id must not be empty"
            ));
        }
        let expected_components = if asset.parameter.is_vector_parameter() {
            3
        } else {
            1
        };
        if asset.component_count != expected_components {
            errors.push(format!(
                "material_field_assets[{idx}].component_count must be {expected_components} for {:?}, got {}",
                asset.parameter, asset.component_count
            ));
        }
        if asset.values.is_empty() {
            errors.push(format!("material_field_assets[{idx}].values must not be empty"));
        } else if asset.values.len() % expected_components as usize != 0 {
            errors.push(format!(
                "material_field_assets[{idx}].values length {} must be a multiple of {}",
                asset.values.len(),
                expected_components
            ));
        } else if asset.values.iter().any(|v| !v.is_finite()) {
            errors.push(format!(
                "material_field_assets[{idx}].values must all be finite"
            ));
        } else {
            match asset.parameter {
                MaterialParameterNameIR::Ms => {
                    let invalid = if problem.allows_zero_ms() {
                        asset.values.iter().any(|v| *v < 0.0)
                    } else {
                        asset.values.iter().any(|v| *v <= 0.0)
                    };
                    if invalid {
                        errors.push(format!(
                            "material_field_assets[{idx}].values for Ms must all be {}",
                            if problem.allows_zero_ms() { ">= 0" } else { "> 0" }
                        ));
                    }
                }
                MaterialParameterNameIR::Aex
                | MaterialParameterNameIR::AexPerp
                | MaterialParameterNameIR::Alpha
                    if asset.values.iter().any(|v| *v < 0.0) =>
                {
                    errors.push(format!(
                        "material_field_assets[{idx}].values for {:?} must all be >= 0",
                        asset.parameter
                    ));
                }
                MaterialParameterNameIR::Tc if asset.values.iter().any(|v| *v <= 0.0) => {
                    errors.push(format!(
                        "material_field_assets[{idx}].values for Tc must all be > 0 K"
                    ));
                }
                MaterialParameterNameIR::AnisotropyAxis
                | MaterialParameterNameIR::DmiInterfaceNormal => {
                    for (vi, chunk) in asset.values.chunks_exact(3).enumerate() {
                        let norm_sq = chunk[0] * chunk[0] + chunk[1] * chunk[1] + chunk[2] * chunk[2];
                        if !norm_sq.is_finite() || norm_sq <= 1e-24 {
                            errors.push(format!(
                                "material_field_assets[{idx}].values[{vi}] vector must have norm > 1e-12"
                            ));
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
    }
}
