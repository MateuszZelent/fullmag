//! Lightweight streaming manifest codec (`fullmag.study.modal_eigen_manifest@v2`).
//! Transports immutable, owner-bound modal generation metadata and CAS member references
//! without monolithic RAM buffering or total-payload size caps.
use crate::execution::ExecutionError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

pub const MODAL_EIGEN_MANIFEST_CODEC_ID: &str = "fullmag.study.modal_eigen_manifest";
pub const MODAL_EIGEN_MANIFEST_CODEC_VERSION: &str = "v2";
pub const MODAL_EIGEN_MANIFEST_SCHEMA_V2: &str = "fullmag.study.modal_eigen_manifest.v2";
pub const MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES: usize = 16 * 1024 * 1024;
pub const MODAL_EIGEN_MANIFEST_MAX_MEMBERS: usize = 65_536;

const GENERATION_COMMIT_SCHEMA_V2: &str = "frequency_domain_artifact_generation.v2";
const MAX_PATH_BYTES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitOwner {
    run_id: String,
    stage_id: String,
    stage_kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitMember {
    byte_length: u64,
    sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitBody {
    schema_version: String,
    producer: Option<CommitOwner>,
    members: BTreeMap<String, CommitMember>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Commit {
    generation_id: String,
    content: CommitBody,
}

/// Execution ownership binding for a published or recovered modal eigen generation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModalEigenManifestOwner {
    pub session_id: String,
    pub run_id: String,
    pub step_id: String,
    pub stage_kind: String,
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub runtime_id: String,
}

/// CAS reference and byte length for one generation member file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModalEigenManifestMember {
    pub object_ref: String,
    pub byte_length: u64,
}

/// Auditable recovery provenance when published from a failed-publication attempt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModalEigenManifestRecovery {
    pub source_attempt_id: String,
    pub source_ownership_epoch: u64,
    pub source_exit_receipt_id: String,
    pub recovered_at: String,
    pub verification_mode: String,
}

/// Streaming modal eigen artifact manifest transported on `modal_artifacts`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModalEigenManifestV2 {
    pub schema_version: String,
    pub generation_id: String,
    pub commit: serde_json::Value,
    pub owner: ModalEigenManifestOwner,
    pub logical_bytes: u64,
    pub unique_cas_bytes: u64,
    pub member_count: usize,
    pub members: BTreeMap<String, ModalEigenManifestMember>,
    pub recovery: Option<ModalEigenManifestRecovery>,
}

fn invalid(reason: impl Into<String>) -> ExecutionError {
    ExecutionError::Invalid(format!("modal eigen manifest v2: {}", reason.into()))
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn valid_non_empty_text(value: &str) -> bool {
    !value.trim().is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

fn valid_non_symbolic_id(value: &str) -> bool {
    valid_non_empty_text(value)
        && !matches!(value, "current" | "run:current")
        && !value.ends_with(":current")
}

fn valid_sha256_prefixed(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_BYTES
        && !path.contains('\\')
        && !path.contains(':')
        && !path.chars().any(char::is_control)
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
        && Path::new(path).to_string_lossy() == path
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn validate_owner(
    owner: &ModalEigenManifestOwner,
    commit_producer: Option<&CommitOwner>,
) -> Result<(), ExecutionError> {
    if ![
        owner.session_id.as_str(),
        owner.run_id.as_str(),
        owner.step_id.as_str(),
        owner.task_id.as_str(),
        owner.attempt_id.as_str(),
        owner.runtime_id.as_str(),
    ]
    .into_iter()
    .all(valid_non_symbolic_id)
        || owner.ownership_epoch == 0
        || !matches!(owner.stage_kind.as_str(), "eigenmodes" | "flat_eigenmodes")
    {
        return Err(invalid("invalid modal generation owner"));
    }
    let producer = commit_producer.ok_or_else(|| invalid("missing generation producer"))?;
    if producer.run_id != owner.run_id
        || producer.stage_id != owner.step_id
        || producer.stage_kind != owner.stage_kind
    {
        return Err(invalid("commit producer differs from manifest owner"));
    }
    Ok(())
}

fn validate_recovery(recovery: &ModalEigenManifestRecovery) -> Result<(), ExecutionError> {
    if !valid_non_symbolic_id(&recovery.source_attempt_id)
        || recovery.source_ownership_epoch == 0
        || !valid_non_symbolic_id(&recovery.source_exit_receipt_id)
        || !valid_non_empty_text(&recovery.recovered_at)
        || !valid_non_empty_text(&recovery.verification_mode)
    {
        return Err(invalid("invalid recovery provenance metadata"));
    }
    Ok(())
}

fn validate_members_and_totals(
    manifest: &ModalEigenManifestV2,
    commit_members: &BTreeMap<String, CommitMember>,
) -> Result<(), ExecutionError> {
    if commit_members.is_empty()
        || commit_members.len() > MODAL_EIGEN_MANIFEST_MAX_MEMBERS
        || manifest.members.len() != commit_members.len()
        || manifest.member_count != manifest.members.len()
    {
        return Err(invalid("invalid or mismatched member count"));
    }
    let mut portable_paths = BTreeSet::new();
    let mut unique_refs: BTreeMap<&str, u64> = BTreeMap::new();
    let mut expected_logical_bytes = 0u64;
    let mut expected_unique_cas_bytes = 0u64;

    for (path, commit_member) in commit_members {
        if !safe_path(path)
            || !portable_paths.insert(path.to_lowercase())
            || !valid_sha256_prefixed(&commit_member.sha256)
        {
            return Err(invalid("invalid generation member path or digest"));
        }
        let manifest_member = manifest
            .members
            .get(path)
            .ok_or_else(|| invalid("member closure mismatch between commit and manifest"))?;
        if manifest_member.object_ref != commit_member.sha256[7..]
            || manifest_member.byte_length != commit_member.byte_length
        {
            return Err(invalid("member object_ref or byte_length differs from commit"));
        }
        expected_logical_bytes = expected_logical_bytes
            .checked_add(manifest_member.byte_length)
            .ok_or_else(|| invalid("logical_bytes overflow"))?;
        match unique_refs.get(manifest_member.object_ref.as_str()) {
            Some(&existing_len) if existing_len != manifest_member.byte_length => {
                return Err(invalid("conflicting byte_length for shared object_ref"));
            }
            Some(_) => {}
            None => {
                unique_refs.insert(
                    manifest_member.object_ref.as_str(),
                    manifest_member.byte_length,
                );
                expected_unique_cas_bytes = expected_unique_cas_bytes
                    .checked_add(manifest_member.byte_length)
                    .ok_or_else(|| invalid("unique_cas_bytes overflow"))?;
            }
        }
    }

    if manifest.logical_bytes != expected_logical_bytes
        || manifest.unique_cas_bytes != expected_unique_cas_bytes
    {
        return Err(invalid("logical_bytes or unique_cas_bytes mismatch"));
    }

    let has_manifest = manifest
        .members
        .contains_key("frequency_domain/manifest.v1.json");
    let has_solver_diag = manifest
        .members
        .contains_key("eigen/diagnostics/solver.v1.json");
    let has_spectrum_or_path = manifest.members.contains_key("eigen/spectrum.v2.json")
        || (manifest.members.contains_key("eigen/path.json")
            && manifest.members.contains_key("eigen/dispersion.csv"));
    if !has_manifest || !has_solver_diag || !has_spectrum_or_path {
        return Err(invalid("missing required modal control members"));
    }
    Ok(())
}

fn validate_manifest_v2(manifest: &ModalEigenManifestV2) -> Result<(), ExecutionError> {
    if manifest.schema_version != MODAL_EIGEN_MANIFEST_SCHEMA_V2 {
        return Err(invalid("unsupported manifest schema_version"));
    }
    let commit: Commit = serde_json::from_value(manifest.commit.clone())
        .map_err(|e| invalid(format!("invalid generation commit: {e}")))?;
    if commit.content.schema_version != GENERATION_COMMIT_SCHEMA_V2 {
        return Err(invalid("unsupported generation commit schema_version"));
    }
    let canonical_body =
        serde_json::to_vec(&commit.content).map_err(|e| invalid(e.to_string()))?;
    let expected_generation_id = digest(&canonical_body);
    if commit.generation_id != expected_generation_id
        || manifest.generation_id != expected_generation_id
    {
        return Err(invalid("generation_id does not match canonical commit content"));
    }
    validate_owner(&manifest.owner, commit.content.producer.as_ref())?;
    validate_members_and_totals(manifest, &commit.content.members)?;
    if let Some(recovery) = manifest.recovery.as_ref() {
        validate_recovery(recovery)?;
    }
    Ok(())
}

/// Validate and serialize a `fullmag.study.modal_eigen_manifest@v2` payload.
pub fn encode_modal_eigen_manifest_v2(
    manifest: &ModalEigenManifestV2,
) -> Result<Vec<u8>, ExecutionError> {
    validate_manifest_v2(manifest)?;
    let bytes = serde_json::to_vec(manifest).map_err(|e| invalid(e.to_string()))?;
    if bytes.is_empty() || bytes.len() > MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES {
        return Err(invalid("manifest metadata budget exceeded"));
    }
    Ok(bytes)
}

/// Validate and deserialize a `fullmag.study.modal_eigen_manifest@v2` payload.
pub fn decode_modal_eigen_manifest_v2(
    bytes: &[u8],
) -> Result<ModalEigenManifestV2, ExecutionError> {
    if bytes.is_empty() || bytes.len() > MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES {
        return Err(invalid("manifest metadata budget exceeded"));
    }
    let manifest: ModalEigenManifestV2 =
        serde_json::from_slice(bytes).map_err(|e| invalid(e.to_string()))?;
    validate_manifest_v2(&manifest)?;
    Ok(manifest)
}

/// Return unique `object_ref -> byte_length` pairs from a validated manifest payload.
pub fn modal_eigen_manifest_v2_member_refs(
    bytes: &[u8],
) -> Result<BTreeMap<String, u64>, ExecutionError> {
    let manifest = decode_modal_eigen_manifest_v2(bytes)?;
    Ok(manifest
        .members
        .into_values()
        .map(|member| (member.object_ref, member.byte_length))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execution::ResolvedStudyArtifact;
    use crate::modal_eigen_bundle::{
        encode_modal_eigen_bundle, MODAL_EIGEN_BUNDLE_CODEC_ID, MODAL_EIGEN_BUNDLE_CODEC_VERSION,
        MODAL_EIGEN_BUNDLE_MAX_BYTES, MODAL_EIGEN_OUTPUT_PORT,
    };
    use crate::study_artifact::{
        decode_study_artifact, study_artifact_content_sha256, DecodedStudyArtifact,
    };
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;

    const THIRTY_GIB: u64 = 30 * (1u64 << 30);

    fn sha256_hex(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn commit_json(
        run_id: &str,
        stage_id: &str,
        stage_kind: &str,
        members: &[(&str, u64, &str)],
    ) -> (String, serde_json::Value) {
        let mut members_map = serde_json::Map::new();
        for (path, byte_length, hex_ref) in members {
            members_map.insert(
                (*path).to_string(),
                serde_json::json!({
                    "byte_length": *byte_length,
                    "sha256": format!("sha256:{hex_ref}"),
                }),
            );
        }
        #[derive(serde::Serialize)]
        struct CanonicalProducer<'a> {
            run_id: &'a str,
            stage_id: &'a str,
            stage_kind: &'a str,
        }
        #[derive(serde::Serialize)]
        struct CanonicalMember {
            byte_length: u64,
            sha256: String,
        }
        #[derive(serde::Serialize)]
        struct CanonicalBody<'a> {
            schema_version: &'a str,
            producer: CanonicalProducer<'a>,
            members: BTreeMap<String, CanonicalMember>,
        }
        let body = CanonicalBody {
            schema_version: "frequency_domain_artifact_generation.v2",
            producer: CanonicalProducer {
                run_id,
                stage_id,
                stage_kind,
            },
            members: members
                .iter()
                .map(|(p, len, hex_ref)| {
                    (
                        (*p).to_string(),
                        CanonicalMember {
                            byte_length: *len,
                            sha256: format!("sha256:{hex_ref}"),
                        },
                    )
                })
                .collect(),
        };
        let generation_id = format!(
            "sha256:{}",
            sha256_hex(&serde_json::to_vec(&body).unwrap())
        );
        let commit_val = serde_json::json!({
            "generation_id": generation_id,
            "content": {
                "schema_version": "frequency_domain_artifact_generation.v2",
                "producer": {
                    "run_id": run_id,
                    "stage_id": stage_id,
                    "stage_kind": stage_kind,
                },
                "members": members_map,
            }
        });
        (generation_id, commit_val)
    }

    fn build_manifest_from_members(
        run_id: &str,
        stage_id: &str,
        stage_kind: &str,
        members_spec: &[(&str, u64, &str)],
        recovery: Option<ModalEigenManifestRecovery>,
    ) -> ModalEigenManifestV2 {
        let (generation_id, commit) = commit_json(run_id, stage_id, stage_kind, members_spec);
        let mut members = BTreeMap::new();
        let mut unique = BTreeMap::new();
        let mut logical_bytes = 0u64;
        let mut unique_cas_bytes = 0u64;
        for (path, len, hex_ref) in members_spec {
            logical_bytes += *len;
            if unique.insert(*hex_ref, *len).is_none() {
                unique_cas_bytes += *len;
            }
            members.insert(
                (*path).to_string(),
                ModalEigenManifestMember {
                    object_ref: (*hex_ref).to_string(),
                    byte_length: *len,
                },
            );
        }
        ModalEigenManifestV2 {
            schema_version: MODAL_EIGEN_MANIFEST_SCHEMA_V2.to_string(),
            generation_id,
            commit,
            owner: ModalEigenManifestOwner {
                session_id: "simulation-2026-12-07-162725".to_string(),
                run_id: run_id.to_string(),
                step_id: stage_id.to_string(),
                stage_kind: stage_kind.to_string(),
                task_id: "task-eigen-1".to_string(),
                attempt_id: "attempt-eigen-1".to_string(),
                ownership_epoch: 1,
                runtime_id: "runtime:modal:attempt-eigen-1:epoch-1".to_string(),
            },
            logical_bytes,
            unique_cas_bytes,
            member_count: members.len(),
            members,
            recovery,
        }
    }

    fn control_bytes() -> u64 {
        128 + 256 + 512
    }

    fn sample_manifest_with_shared_30gib_member() -> ModalEigenManifestV2 {
        let manifest_ref = "1".repeat(64);
        let solver_ref = "2".repeat(64);
        let spectrum_ref = "3".repeat(64);
        let blob_ref = "a".repeat(64);
        build_manifest_from_members(
            "run-exact",
            "eigen",
            "eigenmodes",
            &[
                ("frequency_domain/manifest.v1.json", 128, &manifest_ref),
                ("eigen/diagnostics/solver.v1.json", 256, &solver_ref),
                ("eigen/spectrum.v2.json", 512, &spectrum_ref),
                (
                    "eigen/mode_fields/sample_0000/mode_0000/vector.bin",
                    THIRTY_GIB,
                    &blob_ref,
                ),
                (
                    "eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0",
                    THIRTY_GIB,
                    &blob_ref,
                ),
            ],
            None,
        )
    }

    fn manifest_with_mismatched_digest() -> ModalEigenManifestV2 {
        let mut m = sample_manifest_with_shared_30gib_member();
        m.generation_id = format!("sha256:{}", "f".repeat(64));
        m
    }

    fn manifest_with_missing_spectrum_and_path() -> ModalEigenManifestV2 {
        let manifest_ref = "1".repeat(64);
        let solver_ref = "2".repeat(64);
        build_manifest_from_members(
            "run-exact",
            "eigen",
            "eigenmodes",
            &[
                ("frequency_domain/manifest.v1.json", 128, &manifest_ref),
                ("eigen/diagnostics/solver.v1.json", 256, &solver_ref),
            ],
            None,
        )
    }

    fn manifest_with_symbolic_run_id(run_id: &str) -> ModalEigenManifestV2 {
        let manifest_ref = "1".repeat(64);
        let solver_ref = "2".repeat(64);
        let spectrum_ref = "3".repeat(64);
        build_manifest_from_members(
            run_id,
            "eigen",
            "eigenmodes",
            &[
                ("frequency_domain/manifest.v1.json", 128, &manifest_ref),
                ("eigen/diagnostics/solver.v1.json", 256, &solver_ref),
                ("eigen/spectrum.v2.json", 512, &spectrum_ref),
            ],
            None,
        )
    }

    fn manifest_with_case_colliding_paths() -> ModalEigenManifestV2 {
        let manifest_ref = "1".repeat(64);
        let solver_ref = "2".repeat(64);
        let spectrum_ref = "3".repeat(64);
        let a_ref = "4".repeat(64);
        let b_ref = "5".repeat(64);
        build_manifest_from_members(
            "run-exact",
            "eigen",
            "eigenmodes",
            &[
                ("frequency_domain/manifest.v1.json", 128, &manifest_ref),
                ("eigen/diagnostics/solver.v1.json", 256, &solver_ref),
                ("eigen/spectrum.v2.json", 512, &spectrum_ref),
                ("eigen/Extra.json", 64, &a_ref),
                ("eigen/extra.json", 64, &b_ref),
            ],
            None,
        )
    }

    fn sample_manifest_with_recovery() -> ModalEigenManifestV2 {
        let manifest_ref = "1".repeat(64);
        let solver_ref = "2".repeat(64);
        let spectrum_ref = "3".repeat(64);
        build_manifest_from_members(
            "run-exact",
            "eigen",
            "eigenmodes",
            &[
                ("frequency_domain/manifest.v1.json", 128, &manifest_ref),
                ("eigen/diagnostics/solver.v1.json", 256, &solver_ref),
                ("eigen/spectrum.v2.json", 512, &spectrum_ref),
            ],
            Some(ModalEigenManifestRecovery {
                source_attempt_id: "attempt-failed-1".to_string(),
                source_ownership_epoch: 1,
                source_exit_receipt_id: "exit-receipt-1".to_string(),
                recovered_at: "2026-12-07T20:00:00Z".to_string(),
                verification_mode: "full_member_sha256_and_owner_verified".to_string(),
            }),
        )
    }

    fn resolved_v2_artifact(bytes: &[u8]) -> ResolvedStudyArtifact {
        ResolvedStudyArtifact {
            artifact_id: MODAL_EIGEN_OUTPUT_PORT.to_string(),
            object_ref: study_artifact_content_sha256(bytes),
            data_kind: "artifact".to_string(),
            codec_id: MODAL_EIGEN_MANIFEST_CODEC_ID.to_string(),
            codec_version: MODAL_EIGEN_MANIFEST_CODEC_VERSION.to_string(),
        }
    }

    #[test]
    fn roundtrips_manifest_v2_with_large_logical_bytes_and_deduplicated_cas_refs() {
        let manifest = sample_manifest_with_shared_30gib_member();
        let encoded = encode_modal_eigen_manifest_v2(&manifest).unwrap();
        let decoded = decode_modal_eigen_manifest_v2(&encoded).unwrap();
        assert_eq!(decoded, manifest);
        assert_eq!(decoded.logical_bytes, 60 * (1u64 << 30) + control_bytes());
        assert_eq!(decoded.unique_cas_bytes, 30 * (1u64 << 30) + control_bytes());
        let refs = modal_eigen_manifest_v2_member_refs(&encoded).unwrap();
        assert_eq!(refs.len(), 4);
        assert_eq!(refs.get(&"a".repeat(64)), Some(&THIRTY_GIB));
    }

    #[test]
    fn rejects_manifest_v2_with_mismatched_commit_member_or_oversized_metadata_or_symbolic_owner() {
        assert!(decode_modal_eigen_manifest_v2(&[]).is_err());
        assert!(
            decode_modal_eigen_manifest_v2(&vec![b' '; MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES + 1])
                .is_err()
        );
        assert!(encode_modal_eigen_manifest_v2(&manifest_with_mismatched_digest()).is_err());
        assert!(
            encode_modal_eigen_manifest_v2(&manifest_with_missing_spectrum_and_path()).is_err()
        );
        assert!(
            encode_modal_eigen_manifest_v2(&manifest_with_symbolic_run_id("run:current")).is_err()
        );
        assert!(encode_modal_eigen_manifest_v2(&manifest_with_case_colliding_paths()).is_err());
    }

    #[test]
    fn decode_study_artifact_dispatches_modal_eigen_manifest_v2_and_preserves_v1() {
        let bytes = encode_modal_eigen_manifest_v2(&sample_manifest_with_recovery()).unwrap();
        let artifact = resolved_v2_artifact(&bytes);
        artifact.validate().unwrap();
        let decoded = decode_study_artifact(&artifact, &bytes).unwrap();
        assert!(
            matches!(decoded, DecodedStudyArtifact::ModalEigenManifestV2(m) if m.recovery.is_some())
        );

        let wrong_kind = ResolvedStudyArtifact {
            data_kind: "state".to_string(),
            ..artifact.clone()
        };
        assert!(wrong_kind.validate().is_err());
        assert!(decode_study_artifact(&wrong_kind, &bytes).is_err());

        // Verify v1 codec remains intact and dispatches to ModalEigenBundle
        let payloads: BTreeMap<String, Vec<u8>> = BTreeMap::from([
            (
                "frequency_domain/manifest.v1.json".into(),
                br#"{"schema_version":"frequency_domain_manifest.v1","study_product":"modal_eigen","run_id":"run-exact","stage_id":"eigen"}"#.to_vec(),
            ),
            (
                "eigen/spectrum.v2.json".into(),
                br#"{"schema_version":"eigen_spectrum.v2","modes":[]}"#.to_vec(),
            ),
        ]);
        let body = CommitBody {
            schema_version: "frequency_domain_artifact_generation.v2".into(),
            producer: Some(CommitOwner {
                run_id: "run-exact".into(),
                stage_id: "eigen".into(),
                stage_kind: "eigenmodes".into(),
            }),
            members: payloads
                .iter()
                .map(|(p, b)| {
                    (
                        p.clone(),
                        CommitMember {
                            byte_length: b.len() as u64,
                            sha256: digest(b),
                        },
                    )
                })
                .collect(),
        };
        let v1_commit = Commit {
            generation_id: digest(&serde_json::to_vec(&body).unwrap()),
            content: body,
        };
        let v1_bytes = encode_modal_eigen_bundle(
            &serde_json::to_vec_pretty(&v1_commit).unwrap(),
            &payloads,
            MODAL_EIGEN_BUNDLE_MAX_BYTES,
        )
        .unwrap();
        let v1_artifact = ResolvedStudyArtifact {
            artifact_id: MODAL_EIGEN_OUTPUT_PORT.to_string(),
            object_ref: study_artifact_content_sha256(&v1_bytes),
            data_kind: "artifact".to_string(),
            codec_id: MODAL_EIGEN_BUNDLE_CODEC_ID.to_string(),
            codec_version: MODAL_EIGEN_BUNDLE_CODEC_VERSION.to_string(),
        };
        v1_artifact.validate().unwrap();
        assert!(matches!(
            decode_study_artifact(&v1_artifact, &v1_bytes).unwrap(),
            DecodedStudyArtifact::ModalEigenBundle(_)
        ));
    }

    #[test]
    fn enforces_dispersion_path_pair_and_rejects_unknown_fields_bijection_and_recovery_gaps() {
        // Dispersion path + csv pair satisfies Invariant 5 without eigen/spectrum.v2.json
        let manifest_ref = "1".repeat(64);
        let solver_ref = "2".repeat(64);
        let path_ref = "3".repeat(64);
        let csv_ref = "4".repeat(64);
        let dispersion_manifest = build_manifest_from_members(
            "run-exact",
            "eigen",
            "flat_eigenmodes",
            &[
                ("frequency_domain/manifest.v1.json", 128, &manifest_ref),
                ("eigen/diagnostics/solver.v1.json", 256, &solver_ref),
                ("eigen/path.json", 64, &path_ref),
                ("eigen/dispersion.csv", 128, &csv_ref),
            ],
            None,
        );
        let encoded_disp = encode_modal_eigen_manifest_v2(&dispersion_manifest).unwrap();
        assert_eq!(
            decode_modal_eigen_manifest_v2(&encoded_disp).unwrap(),
            dispersion_manifest
        );

        // Missing dispersion.csv when path.json is present fails
        let incomplete_disp = build_manifest_from_members(
            "run-exact",
            "eigen",
            "eigenmodes",
            &[
                ("frequency_domain/manifest.v1.json", 128, &manifest_ref),
                ("eigen/diagnostics/solver.v1.json", 256, &solver_ref),
                ("eigen/path.json", 64, &path_ref),
            ],
            None,
        );
        assert!(encode_modal_eigen_manifest_v2(&incomplete_disp).is_err());

        // Missing solver diagnostics fails
        let missing_solver = build_manifest_from_members(
            "run-exact",
            "eigen",
            "eigenmodes",
            &[
                ("frequency_domain/manifest.v1.json", 128, &manifest_ref),
                ("eigen/spectrum.v2.json", 512, &csv_ref),
            ],
            None,
        );
        assert!(encode_modal_eigen_manifest_v2(&missing_solver).is_err());

        // Unknown top-level field rejected by #[serde(deny_unknown_fields)]
        let mut raw_val: serde_json::Value = serde_json::from_slice(&encoded_disp).unwrap();
        raw_val
            .as_object_mut()
            .unwrap()
            .insert("extra".into(), serde_json::json!(true));
        assert!(decode_modal_eigen_manifest_v2(&serde_json::to_vec(&raw_val).unwrap()).is_err());

        // Unknown commit field rejected
        let mut bad_commit = dispersion_manifest.clone();
        bad_commit
            .commit
            .as_object_mut()
            .unwrap()
            .insert("extra".into(), serde_json::json!(1));
        assert!(encode_modal_eigen_manifest_v2(&bad_commit).is_err());

        // Member bijection, counts, and byte totals
        let mut bad_count = dispersion_manifest.clone();
        bad_count.member_count += 1;
        assert!(encode_modal_eigen_manifest_v2(&bad_count).is_err());

        let mut bad_logical = dispersion_manifest.clone();
        bad_logical.logical_bytes += 1;
        assert!(encode_modal_eigen_manifest_v2(&bad_logical).is_err());

        let mut bad_cas = dispersion_manifest.clone();
        bad_cas.unique_cas_bytes += 1;
        assert!(encode_modal_eigen_manifest_v2(&bad_cas).is_err());

        let mut bad_ref = dispersion_manifest.clone();
        bad_ref
            .members
            .get_mut("eigen/path.json")
            .unwrap()
            .object_ref = "f".repeat(64);
        assert!(encode_modal_eigen_manifest_v2(&bad_ref).is_err());

        // Traversal path rejected
        let traversal = build_manifest_from_members(
            "run-exact",
            "eigen",
            "eigenmodes",
            &[
                ("frequency_domain/manifest.v1.json", 128, &manifest_ref),
                ("eigen/diagnostics/solver.v1.json", 256, &solver_ref),
                ("eigen/path.json", 64, &path_ref),
                ("eigen/dispersion.csv", 128, &csv_ref),
                ("../escape", 16, &"5".repeat(64)),
            ],
            None,
        );
        assert!(encode_modal_eigen_manifest_v2(&traversal).is_err());

        // Owner mismatches & epoch == 0 rejected
        let mut bad_owner = dispersion_manifest.clone();
        bad_owner.owner.ownership_epoch = 0;
        assert!(encode_modal_eigen_manifest_v2(&bad_owner).is_err());

        let mut mismatch_owner = dispersion_manifest.clone();
        mismatch_owner.owner.step_id = "other-stage".into();
        assert!(encode_modal_eigen_manifest_v2(&mismatch_owner).is_err());

        // Recovery validation when Some
        let mut bad_recovery = sample_manifest_with_recovery();
        bad_recovery
            .recovery
            .as_mut()
            .unwrap()
            .source_ownership_epoch = 0;
        assert!(encode_modal_eigen_manifest_v2(&bad_recovery).is_err());

        let mut symbolic_recovery = sample_manifest_with_recovery();
        symbolic_recovery
            .recovery
            .as_mut()
            .unwrap()
            .source_attempt_id = "attempt:current".into();
        assert!(encode_modal_eigen_manifest_v2(&symbolic_recovery).is_err());
    }
}
