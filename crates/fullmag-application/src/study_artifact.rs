//! Versioned codecs for typed study outputs consumed by worker boundaries.
//!
//! The field-state codec reads the runner's explicit `m_final.json` document;
//! it never discovers files by scanning an output directory. Scalar values
//! use a small SI-valued envelope with their quantity and unit named.

use crate::antenna_inspection_bundle::{
    decode_antenna_inspection_bundle, AntennaInspectionBundle, ANTENNA_INSPECTION_BUNDLE_CODEC_ID,
    ANTENNA_INSPECTION_BUNDLE_CODEC_VERSION, ANTENNA_INSPECTION_BUNDLE_MAX_BYTES,
};
use crate::execution::{ExecutionError, ResolvedStudyArtifact};
use crate::fem_equilibrium_handoff::{
    decode_fem_relax_stage_handoff, FemRelaxStageHandoff,
    FEM_RELAX_STAGE_HANDOFF_CODEC_ID, FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION,
    FEM_RELAX_STAGE_HANDOFF_MAX_BYTES,
};
use crate::modal_eigen_bundle::{
    decode_modal_eigen_bundle, ModalEigenBundle, MODAL_EIGEN_BUNDLE_CODEC_ID,
    MODAL_EIGEN_BUNDLE_CODEC_VERSION, MODAL_EIGEN_BUNDLE_MAX_BYTES,
};
use crate::modal_eigen_manifest::{
    decode_modal_eigen_manifest_v2, ModalEigenManifestV2, MODAL_EIGEN_MANIFEST_CODEC_ID,
    MODAL_EIGEN_MANIFEST_CODEC_VERSION,
};
use crate::study_frequency_response_artifact::{
    decode_frequency_response_index_bundle, decode_frequency_response_point_bundle,
    FrequencyResponseBundle, FREQUENCY_RESPONSE_BUNDLE_MAX_BYTES,
    FREQUENCY_RESPONSE_CODEC_VERSION, FREQUENCY_RESPONSE_INDEX_CODEC_ID,
    FREQUENCY_RESPONSE_POINT_CODEC_ID,
};
use fullmag_quantities::fem_state_field::FemP1MagnetizationFieldSemantics;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use fullmag_antenna_artifacts::retained_current::{
    decode_retained_current_field_bundle, RetainedCurrentFieldBundle,
    RETAINED_CURRENT_FIELD_CODEC_ID, RETAINED_CURRENT_FIELD_CODEC_VERSION,
};

pub use fullmag_antenna_artifacts::solution::AntennaExternalLeadSolutionArtifact as AntennaInspectionArtifact;

pub const STUDY_MAGNETIZATION_CODEC_ID: &str = "fullmag.runner.field_json";
pub const STUDY_MAGNETIZATION_CODEC_VERSION: &str = "v1";
pub const STUDY_SCALAR_CODEC_ID: &str = "fullmag.study.scalar_json";
pub const STUDY_SCALAR_CODEC_VERSION: &str = "v1";
pub const STUDY_ANTENNA_INSPECTION_CODEC_ID: &str = "fullmag.antenna.inspection_package";
pub const STUDY_ANTENNA_INSPECTION_CODEC_VERSION: &str = "v1";
pub const STUDY_SCALAR_ARTIFACT_SCHEMA: &str = "study_scalar.v1";
pub const MAGNETIZATION_STATE_IDENTITY_SCHEMA: &str = "magnetization_state.v1";


pub const STUDY_FROZEN_STATE_CODEC_ID: &str = "fullmag.runner.frozen_state_json";
pub const STUDY_FROZEN_STATE_CODEC_VERSION: &str = "v1";
pub const STUDY_FROZEN_STATE_SCHEMA: &str = "fullmag.frozen_state_output.v1";

/// The application decodes state bytes; the runner owns lifecycle/plan validation.
/// Legacy state consumers reject this distinct variant until they supply that gate.
#[derive(Clone, Debug)]
pub struct FrozenMagnetizationStateArtifact {
    pub state: MagnetizationStateArtifact,
    pub frozen_spins: Option<Box<serde_json::value::RawValue>>,
    pub frozen_activation_set: Box<serde_json::value::RawValue>,
}

impl PartialEq for FrozenMagnetizationStateArtifact {
    fn eq(&self, other: &Self) -> bool {
        self.state == other.state
            && self.frozen_spins.as_deref().map(serde_json::value::RawValue::get)
                == other.frozen_spins.as_deref().map(serde_json::value::RawValue::get)
            && self.frozen_activation_set.get() == other.frozen_activation_set.get()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FrozenStudyStateWire {
    schema_version: String,
    state: Box<serde_json::value::RawValue>,
    #[serde(deserialize_with = "required_frozen_state_child")]
    frozen_spins: Option<Box<serde_json::value::RawValue>>,
    frozen_activation_set: Box<serde_json::value::RawValue>,
}

fn required_frozen_state_child<'de, D>(deserializer: D)
    -> Result<Option<Box<serde_json::value::RawValue>>, D::Error>
where D: serde::Deserializer<'de> { Option::deserialize(deserializer) }

fn decode_frozen_magnetization_state(bytes: &[u8]) -> Result<FrozenMagnetizationStateArtifact, ExecutionError> {
    let fullmag_antenna_artifacts::artifact_json::UnambiguousJson(_) = serde_json::from_slice(bytes)
        .map_err(|error| invalid(format!("ambiguous frozen state output: {error}")))?;
    let wire: FrozenStudyStateWire = serde_json::from_slice(bytes)
        .map_err(|error| invalid(format!("invalid frozen state output: {error}")))?;
    if wire.schema_version != STUDY_FROZEN_STATE_SCHEMA {
        return Err(invalid("unsupported frozen state output version"));
    }
    let state = decode_magnetization_state(wire.state.get().as_bytes())?;
    Ok(FrozenMagnetizationStateArtifact { state, frozen_spins: wire.frozen_spins,
        frozen_activation_set: wire.frozen_activation_set })
}


/// Materialize only metadata from a verified live terminal clock. The caller
/// must bind dense M to the actual primary package or frozen child and apply
/// the existing sampling alias predicate before invoking this artifact adapter.
pub fn materialize_study_state_at_terminal_clock(state_bytes:&[u8],clock:fullmag_quantities::ObservationClock)
    -> Result<Vec<u8>,ExecutionError> {
    let decoded=decode_magnetization_state(state_bytes)?;
    clock.validate().map_err(|error|invalid(error.to_string()))?;
    if decoded.step>clock.accepted_step {return Err(invalid("terminal artifact cannot move a future sampled step backwards"));}
    let mut fields:std::collections::BTreeMap<String,Box<serde_json::value::RawValue>>=
        serde_json::from_slice(state_bytes).map_err(|error|invalid(error.to_string()))?;
    for (key,value) in [("step",serde_json::to_string(&clock.accepted_step)),
        ("time",serde_json::to_string(&clock.time_seconds)),
        ("solver_dt",serde_json::to_string(&clock.dt_seconds.unwrap_or(0.0)))] {
        fields.insert(key.into(),serde_json::value::RawValue::from_string(value.map_err(|error|invalid(error.to_string()))?)
            .map_err(|error|invalid(error.to_string()))?);
    }
    serde_json::to_vec(&fields).map_err(|error|invalid(error.to_string()))
}

/// Embed the existing state representation without rerendering dense values.
/// A supplied clock is the validated live terminal child clock, never a new
/// solver timestamp. The legacy final-state file remains untouched.
pub fn encode_frozen_study_state(
    state_bytes: &[u8],
    frozen_child: Option<&serde_json::value::RawValue>,
    activation_set: &serde_json::value::RawValue,
    terminal_clock: Option<fullmag_quantities::ObservationClock>,
) -> Result<Vec<u8>, ExecutionError> {
    let state_json = if let Some(clock)=terminal_clock {
        String::from_utf8(materialize_study_state_at_terminal_clock(state_bytes,clock)?)
            .map_err(|error|invalid(error.to_string()))?
    } else {
        decode_magnetization_state(state_bytes)?;
        std::str::from_utf8(state_bytes).map_err(|error|invalid(error.to_string()))?.to_owned()
    };
    let state = serde_json::value::RawValue::from_string(state_json).map_err(|error|invalid(error.to_string()))?;
    #[derive(Serialize)]
    struct Wire<'a> {
        schema_version: &'static str,
        state: &'a serde_json::value::RawValue,
        frozen_spins: Option<&'a serde_json::value::RawValue>,
        frozen_activation_set: &'a serde_json::value::RawValue,
    }
    serde_json::to_vec(&Wire { schema_version: STUDY_FROZEN_STATE_SCHEMA, state: &state,
        frozen_spins: frozen_child, frozen_activation_set: activation_set })
        .map_err(|error| invalid(error.to_string()))
}

/// Validate one real CPU history frame without collecting all historical M.
/// This is separate from the final-state codec and requires no state_identity.
pub fn validate_study_history_field(
    bytes: &[u8], quantity: &str, unit: &str, step: u64, time_s: f64, dt_s: f64,
    expected_layout: &Value, cell_count: usize, component_count: u8, max_bytes: u64,
) -> Result<(), ExecutionError> {
    if cell_count == 0 || bytes.len() as u64 > max_bytes {
        return Err(invalid("history frame exceeds the checked sample budget"));
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Frame<'a> {
        observable: String, unit: String, step: u64, time: f64, solver_dt: f64,
        component_count: u8, component_order: String, location: String, scope: String,
        revision: u64, layout: Value, provenance: Value,
        #[serde(borrow)] values: &'a serde_json::value::RawValue,
    }
    let frame: Frame<'_> = serde_json::from_slice(bytes).map_err(|error| invalid(error.to_string()))?;
    if frame.observable != quantity || frame.unit != unit || frame.step != step
        || frame.time.to_bits() != time_s.to_bits() || frame.solver_dt.to_bits() != dt_s.to_bits()
        || !time_s.is_finite() || !dt_s.is_finite() || dt_s < 0.0
        || frame.revision == 0 || frame.location != "sample" || frame.scope != "full"
        || frame.component_count != component_count || component_count == 0
        || (component_count == 3 && frame.component_order != "xyz")
        || &frame.layout != expected_layout || !frame.provenance.is_object()
    { return Err(invalid("history field metadata differs from the admitted frame")); }
    struct Values { rows: bool, expected: usize }
    impl<'de> serde::de::Visitor<'de> for Values {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("the exact admitted number of finite xyz rows")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            let mut count = 0_usize;
            if self.rows {
                while let Some(row) = seq.next_element::<[f64; 3]>()? {
                    count = count.checked_add(1).ok_or_else(|| serde::de::Error::custom("field count overflow"))?;
                    if count > self.expected || row.iter().any(|value| !value.is_finite()) {
                        return Err(serde::de::Error::custom("field shape or finite validation failed"));
                    }
                }
            } else {
                while let Some(value) = seq.next_element::<f64>()? {
                    count = count.checked_add(1).ok_or_else(|| serde::de::Error::custom("field count overflow"))?;
                    if count > self.expected || !value.is_finite() {
                        return Err(serde::de::Error::custom("field shape or finite validation failed"));
                    }
                }
            }
            if count != self.expected { return Err(serde::de::Error::custom("field sample count differs")); }
            Ok(())
        }
    }
    let mut decoder = serde_json::Deserializer::from_str(frame.values.get());
    let rows = component_count == 3;
    let expected = if rows { cell_count } else { cell_count.checked_mul(usize::from(component_count))
        .ok_or_else(|| invalid("field scalar count overflow"))? };
    serde::Deserializer::deserialize_seq(&mut decoder, Values { rows, expected })
        .map_err(|error| invalid(error.to_string()))?;
    decoder.end().map_err(|error| invalid(error.to_string()))?;
    Ok(())
}

pub const STUDY_HISTORY_SCALAR_COLUMNS: [&str; 19] = ["step", "time", "solver_dt", "mx", "my", "mz",
    "E_ex", "E_demag", "E_ext", "E_drive", "E_ani", "E_rotated_dmi", "E_dmi", "E_total",
    "max_dm_dt", "max_h_eff", "max_h_demag", "max_torque_Apm", "max_torque_T"];

/// Compare the source-clock token using the actual writer format, not parsed
/// CSV bit equality: {:.15e} intentionally does not preserve every f64 bit.
pub fn validate_study_history_scalar_row(bytes: &[u8], step: u64, time_s: f64, dt_s: f64)
    -> Result<(), ExecutionError>
{
    if bytes.is_empty() || bytes.len() > 4096 || !bytes.ends_with(b"\n")
        || bytes[..bytes.len()-1].contains(&b'\n') || bytes.contains(&b'\r')
        || !time_s.is_finite() || !dt_s.is_finite() || dt_s < 0.0
    { return Err(invalid("invalid bounded history CSV row")); }
    let row = std::str::from_utf8(&bytes[..bytes.len()-1]).map_err(|error| invalid(error.to_string()))?;
    let values: Vec<&str> = row.split(',').collect();
    if values.len() != STUDY_HISTORY_SCALAR_COLUMNS.len() || values[0] != step.to_string()
        || values[1] != format!("{time_s:.15e}") || values[2] != format!("{dt_s:.15e}")
        || values.iter().skip(1).any(|value| value.parse::<f64>().map_or(true, |number| !number.is_finite()))
    { return Err(invalid("history CSV row differs from its exact source clock or scalar schema")); }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub enum DecodedStudyArtifact {
    MagnetizationState(MagnetizationStateArtifact),
    FrozenMagnetizationState(FrozenMagnetizationStateArtifact),
    Scalar(StudyScalarArtifact),
    AntennaClosedLoopInspection(AntennaInspectionBundle),
    RetainedCurrentField(RetainedCurrentFieldBundle),
    RetainedDirectField(fullmag_antenna_artifacts::retained_current::RetainedCurrentFieldBundleV2),
    AntennaInspection(AntennaInspectionArtifact),
    FemDrivenResponseIndex(FrequencyResponseBundle),
    FemDrivenResponsePoint(FrequencyResponseBundle),
    FemRelaxStageHandoff(FemRelaxStageHandoff),
    ModalEigenBundle(ModalEigenBundle),
    ModalEigenManifestV2(ModalEigenManifestV2),
}

#[derive(Clone, Debug, PartialEq)]
pub struct MagnetizationStateArtifact {
    pub step: u64,
    pub time_s: f64,
    pub solver_dt_s: f64,
    pub space_fingerprint: String,
    pub layout: Value,
    pub provenance: Value,
    pub values: Vec<[f64; 3]>,
    pub native_state_snapshot:
        Option<fullmag_quantities::fem_state_snapshot_receipt::FemLocalNodeSnapshotReceipt>,
    pub native_node_map: Option<fullmag_quantities::fem_local_node_map::FemLocalNodeIndexMap>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudyScalarArtifact {
    pub schema_version: String,
    pub quantity_id: String,
    pub unit: String,
    pub value_si: f64,
    pub step: u64,
    pub time_s: f64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MagnetizationFieldArtifactV1 {
    observable: String,
    unit: String,
    step: u64,
    time: f64,
    solver_dt: f64,
    layout: Value,
    provenance: Value,
    state_identity: MagnetizationStateIdentityV1,
    values: Vec<[f64; 3]>,
    #[serde(default, deserialize_with = "deserialize_native_snapshot_receipt")]
    native_state_snapshot:
        Option<fullmag_quantities::fem_state_snapshot_receipt::FemLocalNodeSnapshotReceipt>,
    #[serde(default, deserialize_with = "deserialize_native_node_map")]
    native_node_map: Option<fullmag_quantities::fem_local_node_map::FemLocalNodeIndexMap>,
}

fn deserialize_native_node_map<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<fullmag_quantities::fem_local_node_map::FemLocalNodeIndexMap>, D::Error> {
    // Missing is legacy None; present null is not a valid native map.
    let map =
        fullmag_quantities::fem_local_node_map::FemLocalNodeIndexMap::deserialize(deserializer)?;
    map.validate().map_err(serde::de::Error::custom)?;
    Ok(Some(map))
}

fn deserialize_native_snapshot_receipt<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<
    Option<fullmag_quantities::fem_state_snapshot_receipt::FemLocalNodeSnapshotReceipt>,
    D::Error,
> {
    let raw = Value::deserialize(deserializer)?;
    // Missing is legacy None; present null or malformed is an explicit error.
    fullmag_quantities::fem_state_snapshot_receipt::parse_fem_snapshot_receipt_value(&raw)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MagnetizationStateIdentityV1 {
    schema_version: String,
    backend: String,
    layout_sha256: String,
    sample_count: usize,
}

/// Decode one immutable CAS artifact after checking its manifest codec and
/// content identity. The returned layout remains available to the worker so
/// it can enforce exact or explicitly supported cross-space transfer rules.
pub fn decode_study_artifact(
    artifact: &ResolvedStudyArtifact,
    bytes: &[u8],
) -> Result<DecodedStudyArtifact, ExecutionError> {
    artifact.validate()?;
    let actual_digest = study_artifact_content_sha256(bytes);
    if actual_digest != artifact.object_ref {
        return Err(invalid(
            "study artifact bytes differ from the manifest CAS digest",
        ));
    }

    match (
        artifact.data_kind.as_str(),
        artifact.codec_id.as_str(),
        artifact.codec_version.as_str(),
    ) {
        (
            "state" | "initial_state",
            STUDY_MAGNETIZATION_CODEC_ID,
            STUDY_MAGNETIZATION_CODEC_VERSION,
        ) => decode_magnetization_state(bytes).map(DecodedStudyArtifact::MagnetizationState),
        ("state" | "initial_state", STUDY_FROZEN_STATE_CODEC_ID, STUDY_FROZEN_STATE_CODEC_VERSION) =>
            decode_frozen_magnetization_state(bytes).map(DecodedStudyArtifact::FrozenMagnetizationState),
        ("scalar", STUDY_SCALAR_CODEC_ID, STUDY_SCALAR_CODEC_VERSION) => {
            decode_scalar(bytes).map(DecodedStudyArtifact::Scalar)
        }
        ("artifact", FREQUENCY_RESPONSE_INDEX_CODEC_ID, FREQUENCY_RESPONSE_CODEC_VERSION) => {
            decode_frequency_response_index_bundle(bytes, FREQUENCY_RESPONSE_BUNDLE_MAX_BYTES)
                .map(DecodedStudyArtifact::FemDrivenResponseIndex)
        }
        ("artifact", FREQUENCY_RESPONSE_POINT_CODEC_ID, FREQUENCY_RESPONSE_CODEC_VERSION) => {
            decode_frequency_response_point_bundle(bytes, FREQUENCY_RESPONSE_BUNDLE_MAX_BYTES)
                .map(DecodedStudyArtifact::FemDrivenResponsePoint)
        }
        ("artifact", FEM_RELAX_STAGE_HANDOFF_CODEC_ID, FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION) => {
            decode_fem_relax_stage_handoff(bytes, FEM_RELAX_STAGE_HANDOFF_MAX_BYTES)
                .map(DecodedStudyArtifact::FemRelaxStageHandoff)
        }
        ("artifact", MODAL_EIGEN_BUNDLE_CODEC_ID, MODAL_EIGEN_BUNDLE_CODEC_VERSION) => {
            decode_modal_eigen_bundle(bytes, MODAL_EIGEN_BUNDLE_MAX_BYTES)
                .map(DecodedStudyArtifact::ModalEigenBundle)
        }
        ("artifact", MODAL_EIGEN_MANIFEST_CODEC_ID, MODAL_EIGEN_MANIFEST_CODEC_VERSION) => {
            decode_modal_eigen_manifest_v2(bytes).map(DecodedStudyArtifact::ModalEigenManifestV2)
        }
        ("artifact", ANTENNA_INSPECTION_BUNDLE_CODEC_ID, ANTENNA_INSPECTION_BUNDLE_CODEC_VERSION) => {
            decode_antenna_inspection_bundle(bytes, ANTENNA_INSPECTION_BUNDLE_MAX_BYTES)
                .map(DecodedStudyArtifact::AntennaClosedLoopInspection)
        }
        ("artifact", RETAINED_CURRENT_FIELD_CODEC_ID, fullmag_antenna_artifacts::retained_current::RETAINED_CURRENT_FIELD_CODEC_VERSION_V2) => {
            fullmag_antenna_artifacts::retained_current::decode_retained_current_field_bundle_v2(bytes,
                fullmag_antenna_artifacts::retained_current::MAX_PACKAGE_BYTES as usize)
                .map(DecodedStudyArtifact::RetainedDirectField)
                .map_err(|error| invalid(format!("decode retained direct field package: {error}")))
        }
        ("artifact", RETAINED_CURRENT_FIELD_CODEC_ID, RETAINED_CURRENT_FIELD_CODEC_VERSION) => {
            decode_retained_current_field_bundle(bytes,
                fullmag_antenna_artifacts::retained_current::MAX_PACKAGE_BYTES as usize)
                .map(DecodedStudyArtifact::RetainedCurrentField)
                .map_err(|error| invalid(format!("decode retained-current field package: {error}")))
        }
        ("artifact", STUDY_ANTENNA_INSPECTION_CODEC_ID, STUDY_ANTENNA_INSPECTION_CODEC_VERSION) => {
            // CAS verifies the exact package bytes; the neutral decoder checks
            // every retained payload. Request/attempt binding remains separate.
            fullmag_antenna_artifacts::package::decode_self_describing_antenna_inspection_package(
                bytes,
            )
            .map(DecodedStudyArtifact::AntennaInspection)
            .map_err(|error| invalid(format!("decode antenna inspection package: {error}")))
        }
        _ => Err(invalid("unsupported study artifact codec")),
    }
}

/// Validate and decode bytes before publication, while the producer still
/// owns them and before any CAS object is pinned into the artifact catalog.
pub fn decode_study_artifact_bytes(
    data_kind: &str,
    codec_id: &str,
    codec_version: &str,
    bytes: &[u8],
) -> Result<DecodedStudyArtifact, ExecutionError> {
    let artifact = ResolvedStudyArtifact {
        artifact_id: "study-output-validation".into(),
        object_ref: study_artifact_content_sha256(bytes),
        data_kind: data_kind.into(),
        codec_id: codec_id.into(),
        codec_version: codec_version.into(),
    };
    decode_study_artifact(&artifact, bytes)
}

/// Encode one scalar result in SI units for a declared scalar study port.
pub fn encode_study_scalar_artifact(
    quantity_id: impl Into<String>,
    unit: impl Into<String>,
    value_si: f64,
    step: u64,
    time_s: f64,
) -> Result<Vec<u8>, ExecutionError> {
    let artifact = StudyScalarArtifact {
        schema_version: STUDY_SCALAR_ARTIFACT_SCHEMA.into(),
        quantity_id: quantity_id.into(),
        unit: unit.into(),
        value_si,
        step,
        time_s,
    };
    validate_scalar(&artifact)?;
    serde_json::to_vec(&artifact)
        .map_err(|error| invalid(format!("serialize study scalar artifact: {error}")))
}

/// Stable digest for the exact bytes stored in CAS.
pub fn study_artifact_content_sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Stable digest for the runner field-layout JSON embedded in a state artifact.
pub fn study_state_layout_sha256(layout: &Value) -> Result<String, ExecutionError> {
    let bytes = serde_json::to_vec(layout)
        .map_err(|error| invalid(format!("serialize magnetization layout: {error}")))?;
    Ok(study_artifact_content_sha256(&bytes))
}

/// Decode the optional producer-owned FEM P1 magnetization semantics.
///
/// Legacy state artifacts intentionally return `None`.  A non-null envelope
/// is accepted only for the exact FEM P1 scope; all scientific field
/// semantics are then validated by the canonical quantities crate.
pub fn decode_magnetization_field_semantics(
    state: &MagnetizationStateArtifact,
) -> Result<Option<FemP1MagnetizationFieldSemantics>, ExecutionError> {
    let Some(raw_semantics) = state.layout.get("field_semantics") else {
        return Ok(None);
    };
    if raw_semantics.is_null() {
        return Ok(None);
    }

    let backend = state
        .layout
        .get("backend")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("magnetization field semantics require a backend identity"))?;
    if backend != "fem" {
        return Err(invalid(
            "magnetization field semantics are supported only for backend `fem`",
        ));
    }
    if state.layout.get("fe_order").and_then(Value::as_u64) != Some(1) {
        return Err(invalid(
            "magnetization field semantics require FEM finite-element order 1",
        ));
    }
    let topology_fingerprint = state
        .layout
        .get("topology_fingerprint")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("magnetization field semantics require a topology fingerprint"))?;

    let semantics: FemP1MagnetizationFieldSemantics = serde_json::from_value(raw_semantics.clone())
        .map_err(|error| invalid(format!("parse FEM magnetization field semantics: {error}")))?;
    semantics
        .validate(topology_fingerprint, state.values.len())
        .map_err(|error| {
            invalid(format!(
                "validate FEM magnetization field semantics: {error}"
            ))
        })?;
    Ok(Some(semantics))
}

fn decode_magnetization_state(bytes: &[u8]) -> Result<MagnetizationStateArtifact, ExecutionError> {
    let payload: MagnetizationFieldArtifactV1 = serde_json::from_slice(bytes)
        .map_err(|error| invalid(format!("parse runner magnetization field JSON v1: {error}")))?;
    if payload.observable != "m" || payload.unit != "1" {
        return Err(invalid(
            "magnetization state artifact must describe observable m in unit 1",
        ));
    }
    if !payload.time.is_finite()
        || payload.time < 0.0
        || !payload.solver_dt.is_finite()
        || payload.solver_dt < 0.0
    {
        return Err(invalid(
            "magnetization state time and solver_dt must be finite and non-negative",
        ));
    }
    if payload.values.is_empty()
        || payload
            .values
            .iter()
            .flatten()
            .any(|component| !component.is_finite())
    {
        return Err(invalid(
            "magnetization state must contain finite three-component samples",
        ));
    }
    if !payload.provenance.is_object() {
        return Err(invalid("magnetization state provenance must be an object"));
    }

    let layout_backend = payload
        .layout
        .get("backend")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("magnetization state layout has no backend identity"))?;
    if payload.state_identity.schema_version != MAGNETIZATION_STATE_IDENTITY_SCHEMA
        || payload.state_identity.backend != layout_backend
        || payload.state_identity.sample_count != payload.values.len()
        || payload.state_identity.layout_sha256 != study_state_layout_sha256(&payload.layout)?
    {
        return Err(invalid(
            "magnetization state identity does not match its layout and samples",
        ));
    }
    if layout_backend == "fem" && payload.layout.get("fe_order").and_then(Value::as_u64) == Some(2) {
        validate_p2_state(&payload.layout, &payload.values)?;
    } else {
        if payload.layout.get("p2_magnetization").is_some() {
            return Err(invalid("unexpected P2 coefficient layout for a non-P2 state"));
        }
        validate_magnetization_layout(layout_backend, &payload.layout, payload.values.len())?;
    }

    let state = MagnetizationStateArtifact {
        step: payload.step,
        time_s: payload.time,
        solver_dt_s: payload.solver_dt,
        space_fingerprint: payload.state_identity.layout_sha256,
        layout: payload.layout,
        provenance: payload.provenance,
        values: payload.values,
        native_state_snapshot: payload.native_state_snapshot,
        native_node_map: payload.native_node_map,
    };
    let mapped_state_limit = if state.layout.get("p2_magnetization").is_some() {
        fullmag_quantities::fem_local_node_map::MAX_FEM_P2_MAPPED_STATE_JSON_BYTES
    } else {
        fullmag_quantities::fem_local_node_map::MAX_FEM_MAPPED_STATE_JSON_BYTES
    };
    if state.native_node_map.is_some() && bytes.len() > mapped_state_limit {
        return Err(invalid(
            "mapped native FEM state exceeds the shared source JSON budget",
        ));
    }
    decode_magnetization_field_semantics(&state)?;
    validate_native_magnetization_snapshot(&state)?;
    Ok(state)
}

fn validate_native_magnetization_snapshot(
    state: &MagnetizationStateArtifact,
) -> Result<(), ExecutionError> {
    let Some(receipt) = state.native_state_snapshot.as_ref() else {
        if state.native_node_map.is_some() {
            return Err(invalid("native FEM node map requires snapshot receipt"));
        }
        return Ok(());
    };
    if state.layout.get("backend").and_then(Value::as_str) != Some("fem")
        || !matches!(
            state
                .provenance
                .get("execution_engine")
                .and_then(Value::as_str),
            Some("fem_cpu_native" | "fem_native_gpu")
        )
    {
        return Err(invalid(
            "native snapshot receipt requires executed native FEM provenance",
        ));
    }
    receipt
        .validate_snapshot(state.step, state.time_s, state.solver_dt_s, &state.values)
        .map_err(invalid)?;
    receipt
        .validate_node_map(state.native_node_map.as_ref())
        .map_err(invalid)
}

/// The original P2 descriptor predates the formulation field. A Lagrange
/// state must identify all three tags, including in compact live layouts.
pub fn p2_magnetization_formulation(
    schema_version: &str,
    basis: &str,
    formulation: Option<&str>,
) -> Option<fullmag_ir::FemP2FormulationIR> {
    use fullmag_ir::FemP2FormulationIR::{BernsteinLumped, LagrangeConsistent};
    match (schema_version, basis, formulation) {
        ("fullmag.fem.bernstein-magnetization.v1", "bernstein", None) => Some(BernsteinLumped),
        ("fullmag.fem.lagrange-magnetization.v1", "lagrange", Some("lagrange_consistent")) => {
            Some(LagrangeConsistent)
        }
        _ => None,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct P2Layout {
    schema_version: String,
    basis: String,
    p2_formulation: Option<String>,
    order: u32,
    vertex_count: usize,
    edge_count: usize,
    ordering: String,
    map_sha256: String,
    active_node_mask: Vec<bool>,
}

fn validate_p2_state(layout: &Value, values: &[[f64; 3]]) -> Result<(), ExecutionError> {
    let descriptor = layout.get("p2_magnetization")
        .ok_or_else(|| invalid("FEM order two requires a P2 magnetization layout"))?;
    let p2 = P2Layout::deserialize(descriptor)
        .map_err(|e| invalid(format!("invalid P2 magnetization layout: {e}")))?;
    let count = values.len();
    if p2_magnetization_formulation(&p2.schema_version, &p2.basis, p2.p2_formulation.as_deref()).is_none()
        || p2.order != 2 || p2.ordering != "vertices_then_mfem_edges"
        || p2.vertex_count < 4 || p2.edge_count < 6
        || p2.vertex_count.checked_add(p2.edge_count) != Some(count)
        || p2.active_node_mask.len() != count
        || layout.get("geometry_node_count").and_then(Value::as_u64) != Some(p2.vertex_count as u64)
        || layout.get("n_nodes").and_then(Value::as_u64) != Some(count as u64)
        || layout.get("field_semantics").is_some_and(|v| !v.is_null())
        || !valid_digest_identity(layout.get("topology_fingerprint"))
        || !fullmag_quantities::is_canonical_sha256(&p2.map_sha256)
    {
        return Err(invalid("FEM P2 coefficient count, map or basis is invalid"));
    }
    let (vertices, edges) = p2.active_node_mask.split_at(p2.vertex_count);
    if vertices.iter().filter(|&&b| b).count() < 4 || edges.iter().filter(|&&b| b).count() < 6 {
        return Err(invalid("P2 magnetic support omits the vertices or edges of a Tet4"));
    }
    for (m, &active) in values.iter().zip(&p2.active_node_mask) {
        let norm2 = m.iter().map(|x| x*x).sum::<f64>();
        if (active && (norm2 - 1.).abs() > 2.0e-8) || (!active && *m != [0.;3]) {
            return Err(invalid("P2 coefficient differs from declared magnetic support"));
        }
    }
    Ok(())
}

fn validate_magnetization_layout(
    backend: &str,
    layout: &Value,
    sample_count: usize,
) -> Result<(), ExecutionError> {
    match backend {
        "fdm" => {
            let cells = u64_triplet(layout.get("grid_cells"))
                .ok_or_else(|| invalid("FDM state layout has invalid grid_cells"))?;
            let expected = cells
                .into_iter()
                .try_fold(1usize, |product, count| {
                    let count = usize::try_from(count).ok()?;
                    if count == 0 {
                        return None;
                    }
                    product.checked_mul(count)
                })
                .ok_or_else(|| invalid("FDM state layout grid size is invalid or overflows"))?;
            if expected != sample_count
                || !valid_digest_identity(layout.get("grid_fingerprint"))
                || !finite_triplet(layout.get("origin_m"))
                || !positive_finite_triplet(layout.get("cell_size"))
            {
                return Err(invalid(
                    "FDM state samples do not match the identified cell grid",
                ));
            }
        }
        "fdm_multilayer" => {
            if layout.get("layout_error").is_some() {
                return Err(invalid("FDM multilayer state layout reports an error"));
            }
            let layers = layout
                .get("layers")
                .and_then(Value::as_array)
                .filter(|layers| !layers.is_empty())
                .ok_or_else(|| invalid("FDM multilayer state layout has no layers"))?;
            let mut expected_offset = 0usize;
            for layer in layers {
                let offset = layer
                    .get("value_offset")
                    .and_then(Value::as_u64)
                    .and_then(|value| usize::try_from(value).ok())
                    .ok_or_else(|| invalid("FDM multilayer state layer has no value_offset"))?;
                let count = layer
                    .get("value_count")
                    .and_then(Value::as_u64)
                    .and_then(|value| usize::try_from(value).ok())
                    .filter(|value| *value > 0)
                    .ok_or_else(|| invalid("FDM multilayer state layer has invalid value_count"))?;
                if offset != expected_offset
                    || !valid_digest_identity(layer.get("native_grid_fingerprint"))
                {
                    return Err(invalid(
                        "FDM multilayer state layer order or grid identity is invalid",
                    ));
                }
                expected_offset = expected_offset
                    .checked_add(count)
                    .ok_or_else(|| invalid("FDM multilayer state sample count overflows"))?;
            }
            if expected_offset != sample_count {
                return Err(invalid(
                    "FDM multilayer state samples do not match the native layer layout",
                ));
            }
        }
        "fem" | "fem_eigen" | "fem_frequency_response" => {
            let order = layout.get("fe_order").and_then(Value::as_u64);
            let node_count = layout.get("n_nodes").and_then(Value::as_u64);
            if order != Some(1)
                || node_count.and_then(|value| usize::try_from(value).ok()) != Some(sample_count)
                || !valid_digest_identity(layout.get("topology_fingerprint"))
            {
                return Err(invalid(
                    "FEM state codec v1 only supports identified H1 P1 nodal samples",
                ));
            }
        }
        _ => {
            return Err(invalid(format!(
                "unsupported magnetization layout `{backend}`"
            )))
        }
    }
    Ok(())
}

fn decode_scalar(bytes: &[u8]) -> Result<StudyScalarArtifact, ExecutionError> {
    let artifact: StudyScalarArtifact = serde_json::from_slice(bytes)
        .map_err(|error| invalid(format!("parse study scalar artifact v1: {error}")))?;
    validate_scalar(&artifact)?;
    Ok(artifact)
}

fn validate_scalar(artifact: &StudyScalarArtifact) -> Result<(), ExecutionError> {
    if artifact.schema_version != STUDY_SCALAR_ARTIFACT_SCHEMA
        || !portable_token(&artifact.quantity_id)
        || artifact.unit.trim().is_empty()
        || artifact.unit.len() > 128
        || !artifact.unit.is_ascii()
        || artifact.unit.chars().any(char::is_control)
        || !artifact.value_si.is_finite()
        || !artifact.time_s.is_finite()
        || artifact.time_s < 0.0
    {
        return Err(invalid(
            "study scalar artifact has invalid identity, unit, or value",
        ));
    }
    Ok(())
}

fn valid_digest_identity(value: Option<&Value>) -> bool {
    let Some(value) = value.and_then(Value::as_str) else {
        return false;
    };
    let digest = value.strip_prefix("sha256:").unwrap_or(value);
    digest.len() == 64
        && digest
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn u64_triplet(value: Option<&Value>) -> Option<[u64; 3]> {
    let values = value?.as_array()?;
    if values.len() != 3 {
        return None;
    }
    Some([
        values.first()?.as_u64()?,
        values.get(1)?.as_u64()?,
        values.get(2)?.as_u64()?,
    ])
}

fn finite_triplet(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_array)
        .is_some_and(|values| values.len() == 3 && values.iter().all(finite_number))
}

fn positive_finite_triplet(value: Option<&Value>) -> bool {
    value.and_then(Value::as_array).is_some_and(|values| {
        values.len() == 3
            && values.iter().all(|value| {
                value
                    .as_f64()
                    .is_some_and(|number| number.is_finite() && number > 0.0)
            })
    })
}

fn finite_number(value: &Value) -> bool {
    value.as_f64().is_some_and(f64::is_finite)
}

fn portable_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 200
        && value.is_ascii()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && value != "."
        && value != ".."
        && !value.ends_with('.')
}

fn invalid(message: impl Into<String>) -> ExecutionError {
    ExecutionError::Invalid(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fdm_layout() -> Value {
        json!({
            "backend": "fdm",
            "origin_m": [0.0, 0.0, 0.0],
            "grid_cells": [1, 1, 2],
            "cell_size": [1.0e-9, 1.0e-9, 1.0e-9],
            "total_cell_count": 2,
            "grid_fingerprint": "a".repeat(64),
        })
    }

    fn state_bytes(layout: Value) -> Vec<u8> {
        let backend = layout["backend"].as_str().unwrap().to_owned();
        let layout_sha256 = study_state_layout_sha256(&layout).unwrap();
        serde_json::to_vec(&json!({
            "observable": "m",
            "unit": "1",
            "step": 4,
            "time": 4.0e-12,
            "solver_dt": 1.0e-12,
            "layout": layout,
            "provenance": {"execution_resolution": {"requested": backend}},
            "state_identity": {
                "schema_version": MAGNETIZATION_STATE_IDENTITY_SCHEMA,
                "backend": backend,
                "layout_sha256": layout_sha256,
                "sample_count": 2,
            },
            "values": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        }))
        .unwrap()
    }

    fn fem_layout() -> Value {
        json!({
            "backend": "fem",
            "fe_order": 1,
            "n_nodes": 2,
            "n_elements": 1,
            "topology_fingerprint": format!("sha256:{}", "c".repeat(64)),
        })
    }

    fn state_with_layout(layout: Value) -> MagnetizationStateArtifact {
        MagnetizationStateArtifact {
            step: 4,
            time_s: 4.0e-12,
            solver_dt_s: 1.0e-12,
            space_fingerprint: study_state_layout_sha256(&layout).unwrap(),
            layout,
            provenance: json!({"execution_resolution": {"requested": "fem"}}),
            values: vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            native_state_snapshot: None,
            native_node_map: None,
        }
    }

    #[test]
    fn native_snapshot_receipt_survives_json_and_rejects_foreign_values_or_provenance() {
        use fullmag_quantities::fem_state_snapshot_receipt::FemLocalNodeSnapshotReceipt;
        use fullmag_quantities::{
            FemMaterialFieldLocation, FemRepresentationReceipt, FemStateRepresentation,
        };
        let mut state = state_with_layout(fem_layout());
        state.provenance = json!({"execution_engine": "fem_cpu_native"});
        let receipt = FemLocalNodeSnapshotReceipt::capture(
            state.step,
            state.time_s,
            state.solver_dt_s,
            &state.values,
            FemRepresentationReceipt {
                schema_version: 1,
                state_space: FemStateRepresentation::LocalNodeAos,
                ms_location: FemMaterialFieldLocation::Scalar,
                a_location: FemMaterialFieldLocation::Scalar,
                local_node_count: 2,
                true_node_count: 1,
                periodic_map_revision: 123,
                representation_copy_count: 0,
                gather_scatter_bytes: 0,
                invalid_space_assertion_count: 0,
                hot_loop_representation_copy_count: 0,
                hot_loop_gather_scatter_bytes: 0,
            },
        )
        .unwrap();
        state.native_state_snapshot = Some(receipt);
        assert!(validate_native_magnetization_snapshot(&state).is_ok());
        let bytes = serde_json::to_vec(&json!({
            "observable":"m", "unit":"1", "step":state.step, "time":state.time_s,
            "solver_dt":state.solver_dt_s, "layout":state.layout, "provenance":state.provenance,
            "state_identity": {"schema_version":MAGNETIZATION_STATE_IDENTITY_SCHEMA,
                "backend":"fem", "layout_sha256":study_state_layout_sha256(&state.layout).unwrap(),
                "sample_count":state.values.len()}, "values":state.values,
            "native_state_snapshot":state.native_state_snapshot,
        }))
        .unwrap();
        assert!(decode_magnetization_state(&bytes).is_ok());
        let mut changed = state.clone();
        changed.values[0][0] = 0.5;
        assert!(validate_native_magnetization_snapshot(&changed).is_err());
        changed = state.clone();
        changed.step += 1;
        assert!(validate_native_magnetization_snapshot(&changed).is_err());
        changed = state.clone();
        changed.provenance["execution_engine"] = json!("fem_cpu_baseline_internal");
        assert!(validate_native_magnetization_snapshot(&changed).is_err());
        let mut null_proof: Value = serde_json::from_slice(&bytes).unwrap();
        null_proof["native_state_snapshot"] = Value::Null;
        assert!(decode_magnetization_state(&serde_json::to_vec(&null_proof).unwrap()).is_err());
        assert_eq!(
            decode_magnetization_state(&bytes)
                .unwrap()
                .space_fingerprint,
            state.space_fingerprint
        );
        let map = fullmag_quantities::fem_local_node_map::FemLocalNodeIndexMap {
            schema_version: fullmag_quantities::fem_local_node_map::FEM_LOCAL_NODE_MAP_SCHEMA
                .into(),
            local_node_count: 2,
            mfem_local_dof_count: 2,
            mfem_true_dof_count: 2,
            core_periodic_class_count: 1,
            core_periodic_map_revision: 123,
            canonical_node_to_mfem_local_dof: vec![0, 1],
            local_node_to_core_class: vec![0, 0],
            core_class_representatives: vec![0],
        };
        let mut mapped = state.clone();
        mapped
            .native_state_snapshot
            .as_mut()
            .unwrap()
            .native_node_map_sha256 = Some(map.content_sha256().unwrap());
        mapped.native_node_map = Some(map.clone());
        validate_native_magnetization_snapshot(&mapped).unwrap();
        let mut document: Value = serde_json::from_slice(&bytes).unwrap();
        document["native_state_snapshot"] =
            serde_json::to_value(&mapped.native_state_snapshot).unwrap();
        document["native_node_map"] = serde_json::to_value(&map).unwrap();
        let decoded = decode_magnetization_state(&serde_json::to_vec(&document).unwrap()).unwrap();
        assert_eq!(decoded.native_node_map, Some(map));
        assert_eq!(decoded.space_fingerprint, state.space_fingerprint);
        let mut changed_map = document.clone();
        changed_map["native_node_map"]["mfem_true_dof_count"] = json!(1);
        assert!(decode_magnetization_state(&serde_json::to_vec(&changed_map).unwrap()).is_err());
        changed_map = document.clone();
        changed_map
            .as_object_mut()
            .unwrap()
            .remove("native_node_map");
        assert!(decode_magnetization_state(&serde_json::to_vec(&changed_map).unwrap()).is_err());
        document["native_node_map"] = Value::Null;
        assert!(decode_magnetization_state(&serde_json::to_vec(&document).unwrap()).is_err());
    }

    fn decode_bytes(
        data_kind: &str,
        codec_id: &str,
        codec_version: &str,
        bytes: &[u8],
    ) -> Result<DecodedStudyArtifact, ExecutionError> {
        decode_study_artifact_bytes(data_kind, codec_id, codec_version, bytes)
    }

    #[test]
    fn decodes_runner_magnetization_json_with_exact_layout_and_content_identity() {
        let bytes = state_bytes(fdm_layout());
        let decoded = decode_bytes(
            "state",
            STUDY_MAGNETIZATION_CODEC_ID,
            STUDY_MAGNETIZATION_CODEC_VERSION,
            &bytes,
        )
        .unwrap();
        let DecodedStudyArtifact::MagnetizationState(state) = decoded else {
            panic!("expected a magnetization state");
        };
        assert_eq!(state.step, 4);
        assert_eq!(state.values, vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        assert_eq!(
            state.space_fingerprint,
            study_state_layout_sha256(&state.layout).unwrap()
        );
    }

    #[test]
    fn decodes_fdm_multilayer_with_ordered_native_layer_fingerprints() {
        let layout = json!({
            "backend": "fdm_multilayer",
            "layer_count": 2,
            "layers": [
                {
                    "value_offset": 0,
                    "value_count": 1,
                    "native_grid_fingerprint": format!("sha256:{}", "a".repeat(64)),
                },
                {
                    "value_offset": 1,
                    "value_count": 1,
                    "native_grid_fingerprint": "b".repeat(64),
                },
            ],
        });
        let decoded = decode_bytes(
            "state",
            STUDY_MAGNETIZATION_CODEC_ID,
            STUDY_MAGNETIZATION_CODEC_VERSION,
            &state_bytes(layout),
        )
        .unwrap();
        let DecodedStudyArtifact::MagnetizationState(state) = decoded else {
            panic!("expected a magnetization state");
        };
        assert_eq!(state.values.len(), 2);
        assert_eq!(state.layout["backend"], "fdm_multilayer");
    }

    #[test]
    fn p2_state_requires_edge_layout_positive_mask_and_its_own_basis() {
        let mut layout = fem_layout();
        layout["fe_order"] = json!(2);
        layout["geometry_node_count"] = json!(4);
        layout["n_nodes"] = json!(10);
        layout["p2_magnetization"] = json!({
            "schema_version": "fullmag.fem.bernstein-magnetization.v1",
            "basis": "bernstein", "order": 2, "vertex_count": 4, "edge_count": 6,
            "ordering": "vertices_then_mfem_edges",
            "map_sha256": format!("sha256:{}", "a".repeat(64)),
            "active_node_mask": vec![true; 10],
        });
        let mut state: Value = serde_json::from_slice(&state_bytes(layout.clone())).unwrap();
        state["values"] = json!(vec![[1.,0.,0.];10]);
        state["state_identity"]["sample_count"] = json!(10);
        let decode = |mut value: Value| {
            value["state_identity"]["layout_sha256"] =
                json!(study_state_layout_sha256(&value["layout"]).unwrap());
            decode_magnetization_state(&serde_json::to_vec(&value).unwrap())
        };
        let decoded = decode(state.clone()).unwrap();
        assert_eq!(decoded.values.len(), 10);
        assert!(decode_magnetization_field_semantics(&decoded).unwrap().is_none());
        for (key, wrong) in [
            ("basis", json!("lagrange")), ("vertex_count", json!(5)),
            ("edge_count", json!(5)), ("order", json!(1)),
            ("map_sha256", json!("unknown")), ("ordering", json!("lexicographic")),
            ("active_node_mask", json!(vec![true; 4])),
            ("schema_version", json!("v0")),
        ] {
            let mut bad = state.clone();
            bad["layout"]["p2_magnetization"][key] = wrong;
            assert!(decode(bad).is_err(), "{key}");
        }
        let mut nodal = state.clone();
        let space = &mut nodal["layout"]["p2_magnetization"];
        space["schema_version"] = json!("fullmag.fem.lagrange-magnetization.v1");
        space["basis"] = json!("lagrange");
        space["p2_formulation"] = json!("lagrange_consistent");
        let lagrange = decode(nodal.clone()).unwrap();
        assert_ne!(lagrange.space_fingerprint, decoded.space_fingerprint);
        for (key, wrong) in [
            ("basis", json!("bernstein")), ("p2_formulation", json!("bernstein_lumped")),
            ("p2_formulation", Value::Null),
            ("schema_version", json!("fullmag.fem.bernstein-magnetization.v1")),
        ] {
            let mut bad = nodal.clone();
            bad["layout"]["p2_magnetization"][key] = wrong;
            assert!(decode(bad).is_err(), "{key}");
        }
        let mut bad = state.clone();
        bad["values"][6] = json!([0.,0.,0.]);
        assert!(decode(bad).is_err());
        let mut mislabeled = state.clone();
        mislabeled["layout"]["fe_order"] = json!(1);
        assert!(decode(mislabeled).is_err());
        state["layout"]["field_semantics"] = json!({});
        assert!(decode(state).is_err());
    }

    #[test]
    fn decodes_only_identified_fem_h1_p1_nodal_state() {
        let layout = fem_layout();
        let decoded = decode_bytes(
            "state",
            STUDY_MAGNETIZATION_CODEC_ID,
            STUDY_MAGNETIZATION_CODEC_VERSION,
            &state_bytes(layout),
        )
        .unwrap();
        assert!(matches!(
            decoded,
            DecodedStudyArtifact::MagnetizationState(_)
        ));

        let p2_layout = json!({
            "backend": "fem",
            "fe_order": 2,
            "n_nodes": 2,
            "n_elements": 1,
            "topology_fingerprint": "c".repeat(64),
        });
        let error = decode_bytes(
            "state",
            STUDY_MAGNETIZATION_CODEC_ID,
            STUDY_MAGNETIZATION_CODEC_VERSION,
            &state_bytes(p2_layout),
        )
        .unwrap_err();
        assert!(error.to_string().contains("FEM order two requires a P2 magnetization layout"));
    }

    #[test]
    fn decodes_v1_fem_semantics_and_binds_them_to_layout_identity() {
        let topology_fingerprint = format!("sha256:{}", "c".repeat(64));
        let semantics =
            FemP1MagnetizationFieldSemantics::new(&topology_fingerprint, 2, vec![true, false])
                .expect("canonical FEM P1 semantics");
        let mut layout = fem_layout();
        layout["field_semantics"] = serde_json::to_value(&semantics).unwrap();
        let bytes = state_bytes(layout);

        let decoded = decode_study_artifact_bytes(
            "state",
            STUDY_MAGNETIZATION_CODEC_ID,
            STUDY_MAGNETIZATION_CODEC_VERSION,
            &bytes,
        )
        .unwrap();
        let DecodedStudyArtifact::MagnetizationState(state) = decoded else {
            panic!("expected a magnetization state");
        };
        assert_eq!(
            decode_magnetization_field_semantics(&state)
                .unwrap()
                .expect("FEM semantics"),
            semantics
        );
        let layout_digest = study_state_layout_sha256(&state.layout).unwrap();
        assert_eq!(state.space_fingerprint, layout_digest);

        let mut tampered: Value = serde_json::from_slice(&bytes).unwrap();
        tampered["layout"]["field_semantics"]["descriptor"]["axes"][0]["length"] = json!(1);
        let tampered_bytes = serde_json::to_vec(&tampered).unwrap();
        let error = decode_study_artifact_bytes(
            "state",
            STUDY_MAGNETIZATION_CODEC_ID,
            STUDY_MAGNETIZATION_CODEC_VERSION,
            &tampered_bytes,
        )
        .unwrap_err();
        assert!(error.to_string().contains("state identity does not match"));
    }

    #[test]
    fn legacy_magnetization_state_has_no_field_semantics() {
        let state = state_with_layout(fdm_layout());
        assert!(decode_magnetization_field_semantics(&state)
            .unwrap()
            .is_none());
    }

    #[test]
    fn field_semantics_require_exact_fem_p1_scope() {
        let mut non_fem_layout = fdm_layout();
        non_fem_layout["field_semantics"] = json!({});
        assert!(decode_magnetization_field_semantics(&state_with_layout(non_fem_layout)).is_err());

        let mut non_p1_layout = fem_layout();
        non_p1_layout["fe_order"] = json!(2);
        non_p1_layout["field_semantics"] = json!({});
        assert!(decode_magnetization_field_semantics(&state_with_layout(non_p1_layout)).is_err());
    }

    #[test]
    fn malformed_fem_field_semantics_fail_closed() {
        let malformed = [
            ("unknown_scope_field", json!({"scope": "not_fem"})),
            (
                "unknown_topology_field",
                json!({"topology_fingerprint": "not-a-digest"}),
            ),
            ("unknown_mask_field", json!({"mask": "not-a-selection"})),
            ("unknown_quantity_field", json!({"quantity": "not-m"})),
            ("unknown_shape_field", json!({"shape": [2, 2]})),
        ];
        for (label, raw_semantics) in malformed {
            let mut layout = fem_layout();
            layout["field_semantics"] = raw_semantics;
            let result = decode_magnetization_field_semantics(&state_with_layout(layout));
            assert!(
                result.is_err(),
                "{label}: malformed semantics were accepted"
            );
        }
    }

    #[test]
    fn rejects_magnetization_layout_and_sample_count_mismatch() {
        let mut layout = fdm_layout();
        layout["grid_cells"] = json!([2, 2, 2]);
        let error = decode_bytes(
            "state",
            STUDY_MAGNETIZATION_CODEC_ID,
            STUDY_MAGNETIZATION_CODEC_VERSION,
            &state_bytes(layout),
        )
        .unwrap_err();
        assert!(error.to_string().contains("do not match"));
    }

    #[test]
    fn inspection_bundle_registry_requires_exact_artifact_codec_tuple() {
        // Structural framing fixture only; the runner must reject it as physical evidence.
        let path = "antenna/field_solutions/output/a.bin";
        let payload = vec![1u8, 2, 3];
        let manifest = serde_json::to_vec(&json!({
            "schema_version": "antenna_field_solution.v2", "status": "inspection_only",
            "solution_id": "output", "payloads": {"a": {
                "path": path, "byte_length": payload.len(),
                "sha256": study_artifact_content_sha256(&payload),
            }},
        })).unwrap();
        let payloads = std::collections::BTreeMap::from([(path.to_owned(), payload)]);
        let bytes = crate::antenna_inspection_bundle::encode_antenna_inspection_bundle(
            &manifest, &payloads, 4096,
        ).unwrap();
        assert!(matches!(decode_bytes("artifact", ANTENNA_INSPECTION_BUNDLE_CODEC_ID,
            ANTENNA_INSPECTION_BUNDLE_CODEC_VERSION, &bytes).unwrap(),
            DecodedStudyArtifact::AntennaClosedLoopInspection(_)));
        assert!(decode_bytes("state", ANTENNA_INSPECTION_BUNDLE_CODEC_ID, "v1", &bytes).is_err());
        assert!(decode_bytes("artifact", ANTENNA_INSPECTION_BUNDLE_CODEC_ID, "v2", &bytes).is_err());
    }

    #[test]
    fn scalar_codec_round_trips_si_value_and_rejects_unknown_codec() {
        let bytes = encode_study_scalar_artifact("E_total", "J", -2.5e-18, 7, 3.0e-12).unwrap();
        let decoded = decode_bytes(
            "scalar",
            STUDY_SCALAR_CODEC_ID,
            STUDY_SCALAR_CODEC_VERSION,
            &bytes,
        )
        .unwrap();
        assert_eq!(
            decoded,
            DecodedStudyArtifact::Scalar(StudyScalarArtifact {
                schema_version: STUDY_SCALAR_ARTIFACT_SCHEMA.into(),
                quantity_id: "E_total".into(),
                unit: "J".into(),
                value_si: -2.5e-18,
                step: 7,
                time_s: 3.0e-12,
            })
        );
        assert!(decode_bytes("scalar", "opaque", "v1", &bytes).is_err());
    }

    #[test]
    fn antenna_inspection_codec_requires_its_exact_artifact_tuple_and_framing() {
        let bytes = b"not an inspection package";
        let error = decode_bytes(
            "artifact",
            STUDY_ANTENNA_INSPECTION_CODEC_ID,
            STUDY_ANTENNA_INSPECTION_CODEC_VERSION,
            bytes,
        )
        .unwrap_err();
        assert!(error
            .to_string()
            .contains("decode antenna inspection package"));
        for kind in ["state", "initial_state", "field", "scalar"] {
            let error = decode_bytes(
                kind,
                STUDY_ANTENNA_INSPECTION_CODEC_ID,
                STUDY_ANTENNA_INSPECTION_CODEC_VERSION,
                bytes,
            )
            .unwrap_err();
            assert!(error
                .to_string()
                .contains("unsupported study artifact codec"));
        }
        assert!(decode_bytes("artifact", STUDY_ANTENNA_INSPECTION_CODEC_ID, "v2", bytes).is_err());
    }

    #[test]
    fn antenna_inspection_codec_checks_outer_cas_before_package_decode() {
        let descriptor = ResolvedStudyArtifact {
            artifact_id: "inspection-result".into(),
            object_ref: "0".repeat(64),
            data_kind: "artifact".into(),
            codec_id: STUDY_ANTENNA_INSPECTION_CODEC_ID.into(),
            codec_version: STUDY_ANTENNA_INSPECTION_CODEC_VERSION.into(),
        };
        let error = decode_study_artifact(&descriptor, b"not an inspection package").unwrap_err();
        assert!(error.to_string().contains("manifest CAS digest"));
    }
    #[test]
    fn retained_current_codec_is_separate_and_checks_cas_before_framing() {
        let bytes = b"not a retained-current field package";
        let error = decode_bytes("artifact", RETAINED_CURRENT_FIELD_CODEC_ID,
            RETAINED_CURRENT_FIELD_CODEC_VERSION, bytes).unwrap_err();
        assert!(error.to_string().contains("decode retained-current field package"));
        for kind in ["state", "initial_state", "field", "scalar", "mesh"] {
            let error = decode_bytes(kind, RETAINED_CURRENT_FIELD_CODEC_ID,
                RETAINED_CURRENT_FIELD_CODEC_VERSION, bytes).unwrap_err();
            assert!(error.to_string().contains("unsupported study artifact codec"));
        }
        assert!(decode_bytes("artifact", RETAINED_CURRENT_FIELD_CODEC_ID, "v2", bytes).is_err());
        let descriptor = ResolvedStudyArtifact { artifact_id: "retained-field".into(),
            object_ref: "0".repeat(64), data_kind: "artifact".into(),
            codec_id: RETAINED_CURRENT_FIELD_CODEC_ID.into(),
            codec_version: RETAINED_CURRENT_FIELD_CODEC_VERSION.into() };
        let error = decode_study_artifact(&descriptor, bytes).unwrap_err();
        assert!(error.to_string().contains("manifest CAS digest"));
    }

}
