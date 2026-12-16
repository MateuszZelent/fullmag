//! Bounded transport for the exact accepted FEM Relax inputs consumed by a
//! subsequent modal eigen solve. This codec checks byte closure and worker
//! ownership; the runner remains responsible for physical verification.
use crate::execution::ExecutionError;
use fullmag_antenna_artifacts::artifact_json::UnambiguousJson;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const FEM_RELAX_STAGE_HANDOFF_PORT_ID: &str = "relax_handoff";
pub const FEM_RELAX_STAGE_HANDOFF_CODEC_ID: &str = "fullmag.fem.relax_stage_handoff";
pub const FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION: &str = "v1";
pub const FEM_RELAX_STAGE_HANDOFF_MAX_BYTES: usize = 512 * 1024 * 1024;
const SCHEMA_VERSION: &str = "fullmag.fem.relax_stage_handoff.v1";
const MAGIC: &[u8; 8] = b"FMMRHL01";
const MANIFEST_MAX_BYTES: usize = 1024 * 1024;
const MAX_MEMBER_BYTES: usize = FEM_RELAX_STAGE_HANDOFF_MAX_BYTES;

const ACCEPTED_FIELDS: &str = "accepted_fields.json";
const CERTIFIED_FIELDS: &str = "certified_fields.json";
const EQUILIBRIUM_M0: &str = "equilibrium_m0.json";
const LANE_EVIDENCE: &str = "lane_evidence.json";
const LINEARIZATION_CERTIFICATE: &str = "linearization_certificate.json";
const PREPARED_EXECUTION_PLAN: &str = "prepared_execution_plan.json";
const PRODUCER_PROVENANCE: &str = "producer_provenance.json";
const RELAX_COMPLETION: &str = "relax_completion.json";
const REQUIRED_MEMBERS: [&str; 7] = [
    ACCEPTED_FIELDS,
    CERTIFIED_FIELDS,
    EQUILIBRIUM_M0,
    LINEARIZATION_CERTIFICATE,
    PREPARED_EXECUTION_PLAN,
    PRODUCER_PROVENANCE,
    RELAX_COMPLETION,
];

/// Accepted worker identity is deliberately separate from source Run/Stage
/// identity. Only the lease-token digest crosses this artifact boundary.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FemRelaxStageHandoffProducer {
    pub run_id: String,
    pub step_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub resource_id: String,
    pub lease_token_sha256: String,
}

/// Exact JSON member bytes plus their accepted task and source-stage binding.
/// Periodic-lane evidence is optional at the wire layer; the downstream runner
/// requires and verifies it whenever its prepared FEM plan is periodic.
#[derive(Clone, Debug, PartialEq)]
pub struct FemRelaxStageHandoff {
    pub producer: FemRelaxStageHandoffProducer,
    pub source_run_id: String,
    pub source_stage_id: String,
    pub source_stage_kind: String,
    pub prepared_execution_plan_json: Vec<u8>,
    pub relax_completion_json: Vec<u8>,
    pub equilibrium_m0_json: Vec<u8>,
    pub lane_evidence_json: Option<Vec<u8>>,
    pub accepted_fields_json: Vec<u8>,
    pub certified_fields_json: Vec<u8>,
    pub linearization_certificate_json: Vec<u8>,
    pub producer_provenance_json: Vec<u8>,
}

impl FemRelaxStageHandoff {
    /// Validate producer identity, required JSON members, and duplicate-key absence.
    pub fn validate(&self) -> Result<(), ExecutionError> {
        validate_handoff(self)
    }

    /// Return the canonical `sha256:<hex>` digest of every present JSON member.
    pub fn member_sha256_digests(&self) -> BTreeMap<&'static str, String> {
        let mut digests = BTreeMap::new();
        for (name, bytes) in member_refs(self) {
            if let Some(bytes) = bytes {
                digests.insert(name, digest(bytes));
            }
        }
        digests
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MemberDescriptor {
    byte_length: u64,
    sha256: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: String,
    source_run_id: String,
    source_stage_id: String,
    source_stage_kind: String,
    producer: FemRelaxStageHandoffProducer,
    members: BTreeMap<String, MemberDescriptor>,
}

fn invalid(reason: impl Into<String>) -> ExecutionError {
    ExecutionError::Invalid(format!("FEM Relax handoff v1: {}", reason.into()))
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn portable_identifier(value: &str) -> bool {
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

fn valid_sha256(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn validate_producer(producer: &FemRelaxStageHandoffProducer) -> Result<(), ExecutionError> {
    if ![
        producer.run_id.as_str(),
        producer.step_id.as_str(),
        producer.task_id.as_str(),
        producer.attempt_id.as_str(),
        producer.resource_id.as_str(),
    ]
    .into_iter()
    .all(portable_identifier)
        || producer.ownership_epoch == 0
        || !valid_sha256(&producer.lease_token_sha256)
    {
        return Err(invalid("accepted worker identity is invalid"));
    }
    Ok(())
}

fn member_refs(handoff: &FemRelaxStageHandoff) -> [(&'static str, Option<&[u8]>); 8] {
    [
        (ACCEPTED_FIELDS, Some(&handoff.accepted_fields_json)),
        (CERTIFIED_FIELDS, Some(&handoff.certified_fields_json)),
        (EQUILIBRIUM_M0, Some(&handoff.equilibrium_m0_json)),
        (LANE_EVIDENCE, handoff.lane_evidence_json.as_deref()),
        (
            LINEARIZATION_CERTIFICATE,
            Some(&handoff.linearization_certificate_json),
        ),
        (
            PREPARED_EXECUTION_PLAN,
            Some(&handoff.prepared_execution_plan_json),
        ),
        (PRODUCER_PROVENANCE, Some(&handoff.producer_provenance_json)),
        (RELAX_COMPLETION, Some(&handoff.relax_completion_json)),
    ]
}

fn validate_json_member(name: &str, bytes: &[u8]) -> Result<(), ExecutionError> {
    if bytes.is_empty() || bytes.len() > MAX_MEMBER_BYTES {
        return Err(invalid(format!("member `{name}` exceeds its byte bound")));
    }
    serde_json::from_slice::<UnambiguousJson>(bytes)
        .map_err(|error| invalid(format!("member `{name}` is not unambiguous JSON: {error}")))?;
    Ok(())
}

fn validate_handoff(handoff: &FemRelaxStageHandoff) -> Result<(), ExecutionError> {
    validate_producer(&handoff.producer)?;
    if !portable_identifier(&handoff.source_run_id)
        || !portable_identifier(&handoff.source_stage_id)
        || handoff.source_stage_kind != "relaxation"
        || handoff.source_run_id != handoff.producer.run_id
        || handoff.source_stage_id != handoff.producer.step_id
    {
        return Err(invalid("source Relax identity differs from accepted worker identity"));
    }
    for (name, bytes) in member_refs(handoff) {
        if let Some(bytes) = bytes {
            validate_json_member(name, bytes)?;
        }
    }
    Ok(())
}

fn manifest(handoff: &FemRelaxStageHandoff) -> Result<Manifest, ExecutionError> {
    let mut members = BTreeMap::new();
    for (name, bytes) in member_refs(handoff) {
        if let Some(bytes) = bytes {
            members.insert(
                name.to_owned(),
                MemberDescriptor {
                    byte_length: bytes.len() as u64,
                    sha256: digest(bytes),
                },
            );
        }
    }
    Ok(Manifest {
        schema_version: SCHEMA_VERSION.into(),
        source_run_id: handoff.source_run_id.clone(),
        source_stage_id: handoff.source_stage_id.clone(),
        source_stage_kind: handoff.source_stage_kind.clone(),
        producer: handoff.producer.clone(),
        members,
    })
}

fn checked_add(total: usize, amount: usize) -> Result<usize, ExecutionError> {
    total.checked_add(amount).ok_or_else(|| invalid("size overflow"))
}

/// Encode a deterministic single CAS object while preserving every member's
/// original JSON bytes, including whitespace and number spellings.
pub fn encode_fem_relax_stage_handoff(
    handoff: &FemRelaxStageHandoff,
    max_bytes: usize,
) -> Result<Vec<u8>, ExecutionError> {
    validate_handoff(handoff)?;
    let manifest = manifest(handoff)?;
    if manifest.members.len() != REQUIRED_MEMBERS.len()
        && manifest.members.len() != REQUIRED_MEMBERS.len() + 1
    {
        return Err(invalid("member closure is incomplete"));
    }
    if REQUIRED_MEMBERS
        .iter()
        .any(|name| !manifest.members.contains_key(*name))
    {
        return Err(invalid("required member is missing"));
    }
    let manifest_bytes = serde_json::to_vec(&manifest)
        .map_err(|error| invalid(format!("serialize manifest: {error}")))?;
    if manifest_bytes.is_empty() || manifest_bytes.len() > MANIFEST_MAX_BYTES {
        return Err(invalid("manifest exceeds its byte bound"));
    }
    let limit = max_bytes.min(FEM_RELAX_STAGE_HANDOFF_MAX_BYTES);
    let mut total = 14usize
        .checked_add(manifest_bytes.len())
        .ok_or_else(|| invalid("size overflow"))?;
    for (name, descriptor) in &manifest.members {
        let bytes = member_refs(handoff)
            .into_iter()
            .find_map(|(candidate, bytes)| (candidate == name).then_some(bytes).flatten())
            .ok_or_else(|| invalid("manifest refers to an absent member"))?;
        if bytes.len() as u64 != descriptor.byte_length || digest(bytes) != descriptor.sha256 {
            return Err(invalid("member descriptor differs from exact bytes"));
        }
        total = checked_add(total, 10)?;
        total = checked_add(total, name.len())?;
        total = checked_add(total, bytes.len())?;
        if total > limit {
            return Err(invalid("handoff exceeds the checked aggregate budget"));
        }
    }
    if total > limit || manifest_bytes.len() > u32::MAX as usize {
        return Err(invalid("handoff exceeds the checked aggregate budget"));
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(total)
        .map_err(|_| invalid("handoff allocation failed"))?;
    output.extend_from_slice(MAGIC);
    output.extend_from_slice(&(manifest_bytes.len() as u32).to_le_bytes());
    output.extend_from_slice(&(manifest.members.len() as u16).to_le_bytes());
    output.extend_from_slice(&manifest_bytes);
    for (name, _) in &manifest.members {
        let bytes = member_refs(handoff)
            .into_iter()
            .find_map(|(candidate, bytes)| (candidate == name).then_some(bytes).flatten())
            .ok_or_else(|| invalid("manifest refers to an absent member"))?;
        output.extend_from_slice(&(name.len() as u16).to_le_bytes());
        output.extend_from_slice(name.as_bytes());
        output.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        output.extend_from_slice(bytes);
    }
    Ok(output)
}

struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], ExecutionError> {
        let end = self
            .offset
            .checked_add(length)
            .ok_or_else(|| invalid("framing size overflow"))?;
        let bytes = self
            .bytes
            .get(self.offset..end)
            .ok_or_else(|| invalid("truncated handoff"))?;
        self.offset = end;
        Ok(bytes)
    }

    fn u16(&mut self) -> Result<u16, ExecutionError> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().expect("fixed length"),
        ))
    }

    fn u32(&mut self) -> Result<u32, ExecutionError> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("fixed length"),
        ))
    }

    fn u64(&mut self) -> Result<u64, ExecutionError> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().expect("fixed length"),
        ))
    }
}

fn manifest_closure(manifest: &Manifest, member_count: usize) -> Result<(), ExecutionError> {
    if manifest.schema_version != SCHEMA_VERSION
        || !portable_identifier(&manifest.source_run_id)
        || !portable_identifier(&manifest.source_stage_id)
        || manifest.source_stage_kind != "relaxation"
        || manifest.source_run_id != manifest.producer.run_id
        || manifest.source_stage_id != manifest.producer.step_id
        || (member_count != REQUIRED_MEMBERS.len()
            && member_count != REQUIRED_MEMBERS.len() + 1)
        || manifest.members.len() != member_count
        || REQUIRED_MEMBERS
            .iter()
            .any(|name| !manifest.members.contains_key(*name))
        || manifest
            .members
            .keys()
            .any(|name| !REQUIRED_MEMBERS.contains(&name.as_str()) && name != LANE_EVIDENCE)
    {
        return Err(invalid("unsupported or incomplete manifest closure"));
    }
    validate_producer(&manifest.producer)?;
    for (name, descriptor) in &manifest.members {
        if descriptor.byte_length == 0
            || descriptor.byte_length > MAX_MEMBER_BYTES as u64
            || !valid_sha256(&descriptor.sha256)
            || (!REQUIRED_MEMBERS.contains(&name.as_str()) && name != LANE_EVIDENCE)
        {
            return Err(invalid("invalid member descriptor"));
        }
    }
    Ok(())
}

/// Decode the framed CAS object, rejecting ambiguity, extra bytes and any
/// member not fixed by this codec's schema.
pub fn decode_fem_relax_stage_handoff(
    bytes: &[u8],
    max_bytes: usize,
) -> Result<FemRelaxStageHandoff, ExecutionError> {
    let limit = max_bytes.min(FEM_RELAX_STAGE_HANDOFF_MAX_BYTES);
    if bytes.len() < 14 || bytes.len() > limit || &bytes[..8] != MAGIC {
        return Err(invalid("invalid header or aggregate budget"));
    }
    let mut cursor = Cursor { bytes, offset: 8 };
    let manifest_length = cursor.u32()? as usize;
    let member_count = cursor.u16()? as usize;
    if manifest_length == 0
        || manifest_length > MANIFEST_MAX_BYTES
        || member_count < REQUIRED_MEMBERS.len()
        || member_count > REQUIRED_MEMBERS.len() + 1
    {
        return Err(invalid("manifest or member count exceeds its bound"));
    }
    let manifest_bytes = cursor.take(manifest_length)?;
    let manifest: Manifest = serde_json::from_slice(manifest_bytes)
        .map_err(|error| invalid(format!("invalid manifest: {error}")))?;
    if serde_json::to_vec(&manifest)
        .map_err(|error| invalid(format!("serialize manifest: {error}")))?
        != manifest_bytes
    {
        return Err(invalid("manifest is not canonical"));
    }
    manifest_closure(&manifest, member_count)?;
    let names: Vec<_> = manifest.members.keys().cloned().collect();
    let mut payloads = BTreeMap::new();
    for expected_name in names {
        let name_length = cursor.u16()? as usize;
        if name_length == 0 || name_length > 128 {
            return Err(invalid("invalid framed member name"));
        }
        let name = std::str::from_utf8(cursor.take(name_length)?)
            .map_err(|error| invalid(format!("member name is not UTF-8: {error}")))?;
        if name != expected_name {
            return Err(invalid("member framing order or name differs from manifest"));
        }
        let length = usize::try_from(cursor.u64()?)
            .map_err(|_| invalid("member length does not fit address space"))?;
        let descriptor = manifest
            .members
            .get(name)
            .ok_or_else(|| invalid("framed member is outside manifest"))?;
        if length == 0 || length > MAX_MEMBER_BYTES || length as u64 != descriptor.byte_length {
            return Err(invalid("framed member length differs from manifest"));
        }
        let payload = cursor.take(length)?.to_vec();
        if digest(&payload) != descriptor.sha256 {
            return Err(invalid("member digest differs from exact bytes"));
        }
        validate_json_member(name, &payload)?;
        payloads.insert(name.to_owned(), payload);
    }
    if cursor.offset != bytes.len() {
        return Err(invalid("trailing bytes after exact member closure"));
    }
    let take = |name: &str| {
        payloads
            .get(name)
            .cloned()
            .ok_or_else(|| invalid("required payload disappeared"))
    };
    Ok(FemRelaxStageHandoff {
        producer: manifest.producer,
        source_run_id: manifest.source_run_id,
        source_stage_id: manifest.source_stage_id,
        source_stage_kind: manifest.source_stage_kind,
        prepared_execution_plan_json: take(PREPARED_EXECUTION_PLAN)?,
        relax_completion_json: take(RELAX_COMPLETION)?,
        equilibrium_m0_json: take(EQUILIBRIUM_M0)?,
        lane_evidence_json: payloads.get(LANE_EVIDENCE).cloned(),
        accepted_fields_json: take(ACCEPTED_FIELDS)?,
        certified_fields_json: take(CERTIFIED_FIELDS)?,
        linearization_certificate_json: take(LINEARIZATION_CERTIFICATE)?,
        producer_provenance_json: take(PRODUCER_PROVENANCE)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> FemRelaxStageHandoff {
        let json = |value: &str| value.as_bytes().to_vec();
        FemRelaxStageHandoff {
            producer: FemRelaxStageHandoffProducer {
                run_id: "run-1".into(),
                step_id: "relax-1".into(),
                task_id: "task-1".into(),
                attempt_id: "attempt-1".into(),
                ownership_epoch: 2,
                resource_id: "cpu-fem-1".into(),
                lease_token_sha256: format!("sha256:{}", "a".repeat(64)),
            },
            source_run_id: "run-1".into(),
            source_stage_id: "relax-1".into(),
            source_stage_kind: "relaxation".into(),
            prepared_execution_plan_json: json("{ \"plan\": 1 }"),
            relax_completion_json: json("{\"completed\":true}"),
            equilibrium_m0_json: json("[[1,0,0]]"),
            lane_evidence_json: Some(json("{\"periodic\":true}")),
            accepted_fields_json: json("{\"accepted\":true}"),
            certified_fields_json: json("{\"certified\":true}"),
            linearization_certificate_json: json("{\"linearized\":true}"),
            producer_provenance_json: json("{\"producer\":\"runner\"}"),
        }
    }

    #[test]
    fn round_trip_preserves_exact_member_bytes_and_owner_binding() {
        let source = sample();
        let bytes = encode_fem_relax_stage_handoff(&source, FEM_RELAX_STAGE_HANDOFF_MAX_BYTES)
            .unwrap();
        let decoded = decode_fem_relax_stage_handoff(&bytes, FEM_RELAX_STAGE_HANDOFF_MAX_BYTES)
            .unwrap();
        assert_eq!(decoded, source);
    }

    #[test]
    fn rejects_duplicate_json_keys_and_raw_lease_tokens() {
        let mut malformed = sample();
        malformed.accepted_fields_json = br#"{"accepted":true,"accepted":false}"#.to_vec();
        assert!(encode_fem_relax_stage_handoff(&malformed, FEM_RELAX_STAGE_HANDOFF_MAX_BYTES)
            .is_err());

        let mut invalid_owner = sample();
        invalid_owner.producer.lease_token_sha256 = "lease-secret".into();
        assert!(encode_fem_relax_stage_handoff(&invalid_owner, FEM_RELAX_STAGE_HANDOFF_MAX_BYTES)
            .is_err());
        assert!(invalid_owner.validate().is_err());

        let valid = sample();
        valid.validate().unwrap();
        let digests = valid.member_sha256_digests();
        assert_eq!(digests.len(), 8);
        assert!(digests
            .values()
            .all(|sha| sha.starts_with("sha256:") && sha.len() == 71));
    }
}
