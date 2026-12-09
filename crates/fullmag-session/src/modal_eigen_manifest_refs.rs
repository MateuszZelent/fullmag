//! Zero-dependency reader/validator for `fullmag.study.modal_eigen_manifest@v2`
//! inside `fullmag-session`, extracting verified unique `object_ref -> byte_length`
//! pairs without introducing a circular dependency on `fullmag-application`.

use crate::cas::CasStore;
use crate::frequency_domain_artifact_generation::{
    GenerationCommit, IMMUTABLE_SCHEMA, generation_id, validate_member_path,
};
use crate::types::FmsStudyOutputManifest;
use anyhow::{Context, Result, bail};
use fullmag_quantities::{SolutionArtifactRef, SolutionMember, SolutionSet};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

pub(crate) const MODAL_EIGEN_MANIFEST_CODEC_ID: &str = "fullmag.study.modal_eigen_manifest";
pub(crate) const MODAL_EIGEN_MANIFEST_CODEC_VERSION: &str = "v2";
pub(crate) const MODAL_EIGEN_MANIFEST_SCHEMA_ID: &str = "fullmag.study.modal_eigen_manifest@v2";
pub(crate) const MODAL_EIGEN_MANIFEST_SCHEMA_V2: &str = "fullmag.study.modal_eigen_manifest.v2";
pub(crate) const MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MODAL_EIGEN_MANIFEST_MAX_MEMBERS: usize = 65_536;

const MAX_PATH_BYTES: usize = 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModalEigenManifestOwner {
    session_id: String,
    run_id: String,
    step_id: String,
    stage_kind: String,
    task_id: String,
    attempt_id: String,
    ownership_epoch: u64,
    runtime_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModalEigenManifestMember {
    object_ref: String,
    byte_length: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModalEigenManifestRecovery {
    source_attempt_id: String,
    source_ownership_epoch: u64,
    source_exit_receipt_id: String,
    recovered_at: String,
    verification_mode: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModalEigenManifestV2 {
    schema_version: String,
    generation_id: String,
    commit: GenerationCommit,
    owner: ModalEigenManifestOwner,
    logical_bytes: u64,
    unique_cas_bytes: u64,
    member_count: usize,
    members: BTreeMap<String, ModalEigenManifestMember>,
    recovery: Option<ModalEigenManifestRecovery>,
}

/// Return `true` when `(codec_id, codec_version)` identifies `modal_eigen_manifest@v2`.
/// Fails closed if a known `modal_eigen_manifest` codec carries an unsupported version.
pub(crate) fn is_modal_eigen_manifest_codec(codec_id: &str, codec_version: &str) -> Result<bool> {
    if codec_id != MODAL_EIGEN_MANIFEST_CODEC_ID {
        return Ok(false);
    }
    if codec_version != MODAL_EIGEN_MANIFEST_CODEC_VERSION {
        bail!("unsupported modal eigen manifest codec version `{codec_version}`");
    }
    Ok(true)
}

/// Return `true` when `schema_id` identifies `fullmag.study.modal_eigen_manifest@v2`.
/// Fails closed if the schema names `fullmag.study.modal_eigen_manifest` with any other version.
pub(crate) fn is_modal_eigen_manifest_solution_schema(schema_id: &str) -> Result<bool> {
    if schema_id == MODAL_EIGEN_MANIFEST_SCHEMA_ID {
        return Ok(true);
    }
    if let Some(version) = schema_id.strip_prefix(&format!("{MODAL_EIGEN_MANIFEST_CODEC_ID}@")) {
        return is_modal_eigen_manifest_codec(MODAL_EIGEN_MANIFEST_CODEC_ID, version);
    }
    if schema_id == MODAL_EIGEN_MANIFEST_CODEC_ID {
        bail!("modal eigen manifest schema_id requires explicit `@v2` version");
    }
    Ok(false)
}

#[derive(Deserialize)]
struct ManifestOwnerProjection {
    owner: ModalEigenManifestOwner,
}

/// Validate a `fullmag.study.modal_eigen_manifest@v2` payload (`<= 16 MiB`) and
/// return its unique `object_ref -> byte_length` closure.
pub(crate) fn extract_verified_member_refs(bytes: &[u8]) -> Result<BTreeMap<String, u64>> {
    decode_and_verify(bytes).map(|(_, refs)| refs)
}

/// Validate a `modal_eigen_manifest@v2` payload and verify its output entry and
/// owner match the containing `FmsStudyOutputManifest`.
pub(crate) fn extract_verified_member_refs_for_study_output(
    bytes: &[u8],
    study_manifest: &FmsStudyOutputManifest,
    output: &crate::types::FmsStudyOutputManifestEntry,
) -> Result<BTreeMap<String, u64>> {
    if output.data_kind != "artifact" {
        bail!(
            "modal_eigen_manifest@v2 output `{}` must have data_kind `artifact`",
            output.artifact_id
        );
    }
    if output.object_ref != output.content_sha256 {
        bail!(
            "modal_eigen_manifest@v2 output `{}` CAS reference and digest differ",
            output.artifact_id
        );
    }
    let refs = extract_verified_member_refs(bytes)?;
    let owner = serde_json::from_slice::<ManifestOwnerProjection>(bytes)?.owner;
    if owner.run_id != study_manifest.run_id
        || owner.step_id != study_manifest.step_id
        || owner.task_id != study_manifest.task_id
        || owner.attempt_id != study_manifest.attempt_id
        || owner.ownership_epoch != study_manifest.ownership_epoch
    {
        bail!("modal eigen manifest v2 owner differs from study output manifest");
    }
    Ok(refs)
}

/// Validate a `modal_eigen_manifest@v2` payload and verify its owner matches the
/// containing `SolutionSet` and `SolutionMember`.
pub(crate) fn extract_verified_member_refs_for_solution_member(
    bytes: &[u8],
    solution: &SolutionSet,
    member: &SolutionMember,
) -> Result<BTreeMap<String, u64>> {
    let refs = extract_verified_member_refs(bytes)?;
    let owner = serde_json::from_slice::<ManifestOwnerProjection>(bytes)?.owner;
    if owner.run_id != solution.run_id
        || owner.step_id != member.stage_id
        || owner.task_id != member.task_id
        || owner.attempt_id != member.attempt_id
        || owner.ownership_epoch != member.ownership_epoch
    {
        bail!("modal eigen manifest v2 owner differs from containing SolutionSet member");
    }
    Ok(refs)
}

/// Read, validate, and verify every member CAS object referenced by a
/// `SolutionArtifactRef` with schema `fullmag.study.modal_eigen_manifest@v2`.
pub(crate) fn verify_modal_eigen_manifest_solution_artifact(
    cas: &CasStore,
    solution: &SolutionSet,
    member: &SolutionMember,
    artifact: &SolutionArtifactRef,
) -> Result<BTreeMap<String, u64>> {
    if artifact.byte_length == 0
        || artifact.byte_length > MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES as u64
    {
        bail!("modal eigen manifest v2 byte_length exceeds metadata budget");
    }
    let bytes = cas
        .get_bounded(
            &artifact.object_ref,
            MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES as u64,
        )?
        .with_context(|| {
            format!(
                "modal eigen manifest v2 CAS object `{}` is missing",
                artifact.object_ref
            )
        })?;
    if bytes.len() as u64 != artifact.byte_length {
        bail!(
            "modal eigen manifest v2 CAS object `{}` length mismatch: expected {}, found {}",
            artifact.object_ref,
            artifact.byte_length,
            bytes.len()
        );
    }
    let refs = extract_verified_member_refs_for_solution_member(&bytes, solution, member)?;
    for (member_ref, expected_len) in &refs {
        let actual_len = cas
            .verified_length(member_ref)?
            .with_context(|| format!("modal eigen manifest member CAS object `{member_ref}` is missing"))?;
        if actual_len != *expected_len {
            bail!(
                "modal eigen manifest member CAS object `{member_ref}` length mismatch: expected {expected_len}, found {actual_len}"
            );
        }
    }
    Ok(refs)
}

fn require_unique_json(bytes: &[u8]) -> Result<()> {
    struct Unique;
    impl<'de> serde::Deserialize<'de> for Unique {
        fn deserialize<D: serde::Deserializer<'de>>(
            decoder: D,
        ) -> std::result::Result<Self, D::Error> {
            struct Visitor;
            impl<'de> serde::de::Visitor<'de> for Visitor {
                type Value = Unique;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("unambiguous JSON")
                }
                fn visit_bool<E: serde::de::Error>(
                    self,
                    _: bool,
                ) -> std::result::Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_i64<E: serde::de::Error>(
                    self,
                    _: i64,
                ) -> std::result::Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_u64<E: serde::de::Error>(
                    self,
                    _: u64,
                ) -> std::result::Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_f64<E: serde::de::Error>(
                    self,
                    _: f64,
                ) -> std::result::Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_str<E: serde::de::Error>(
                    self,
                    _: &str,
                ) -> std::result::Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_seq<A: serde::de::SeqAccess<'de>>(
                    self,
                    mut seq: A,
                ) -> std::result::Result<Unique, A::Error> {
                    while seq.next_element::<Unique>()?.is_some() {}
                    Ok(Unique)
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(
                    self,
                    mut map: A,
                ) -> std::result::Result<Unique, A::Error> {
                    let mut keys = BTreeSet::new();
                    while let Some(key) = map.next_key::<String>()? {
                        if !keys.insert(key) {
                            return Err(serde::de::Error::custom("duplicate JSON key"));
                        }
                        map.next_value::<Unique>()?;
                    }
                    Ok(Unique)
                }
            }
            decoder.deserialize_any(Visitor)
        }
    }
    serde_json::from_slice::<Unique>(bytes)
        .map(|_| ())
        .map_err(|error| anyhow::anyhow!("modal eigen manifest v2 is invalid JSON: {error}"))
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
        && validate_member_path(path).is_ok()
}

fn decode_and_verify(bytes: &[u8]) -> Result<(ModalEigenManifestV2, BTreeMap<String, u64>)> {
    if bytes.is_empty() || bytes.len() > MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES {
        bail!("modal eigen manifest v2: manifest metadata budget exceeded");
    }
    require_unique_json(bytes)?;
    let manifest: ModalEigenManifestV2 = serde_json::from_slice(bytes)
        .context("modal eigen manifest v2: failed to deserialize manifest")?;
    if manifest.schema_version != MODAL_EIGEN_MANIFEST_SCHEMA_V2 {
        bail!("modal eigen manifest v2: unsupported manifest schema_version");
    }
    if manifest.commit.content.schema_version != IMMUTABLE_SCHEMA {
        bail!("modal eigen manifest v2: unsupported generation commit schema_version");
    }
    let expected_generation_id = generation_id(&manifest.commit.content)
        .context("modal eigen manifest v2: failed to digest commit content")?;
    if !valid_sha256_prefixed(&expected_generation_id)
        || manifest.commit.generation_id != expected_generation_id
        || manifest.generation_id != expected_generation_id
    {
        bail!("modal eigen manifest v2: generation_id does not match canonical commit content");
    }

    // Verify canonical owner binding against commit.content.producer
    let owner = &manifest.owner;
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
        bail!("modal eigen manifest v2: invalid modal generation owner");
    }
    let producer = manifest
        .commit
        .content
        .producer
        .as_ref()
        .context("modal eigen manifest v2: missing generation producer")?;
    if producer.run_id != owner.run_id
        || producer.stage_id != owner.step_id
        || producer.stage_kind != owner.stage_kind
    {
        bail!("modal eigen manifest v2: commit producer differs from manifest owner");
    }

    // Verify 1:1 bijective commit <-> manifest members, path safety, and byte totals
    let commit_members = &manifest.commit.content.members;
    if commit_members.is_empty()
        || commit_members.len() > MODAL_EIGEN_MANIFEST_MAX_MEMBERS
        || manifest.members.len() != commit_members.len()
        || manifest.member_count != manifest.members.len()
    {
        bail!("modal eigen manifest v2: invalid or mismatched member count");
    }

    let mut portable_paths = BTreeSet::new();
    let mut unique_refs: BTreeMap<String, u64> = BTreeMap::new();
    let mut expected_logical_bytes = 0u64;
    let mut expected_unique_cas_bytes = 0u64;

    for (path, commit_member) in commit_members {
        if !safe_path(path)
            || !portable_paths.insert(path.to_lowercase())
            || !valid_sha256_prefixed(&commit_member.sha256)
        {
            bail!("modal eigen manifest v2: invalid generation member path or digest");
        }
        let manifest_member = manifest
            .members
            .get(path)
            .context("modal eigen manifest v2: member closure mismatch between commit and manifest")?;
        if manifest_member.object_ref != commit_member.sha256[7..]
            || manifest_member.byte_length != commit_member.byte_length
        {
            bail!("modal eigen manifest v2: member object_ref or byte_length differs from commit");
        }
        expected_logical_bytes = expected_logical_bytes
            .checked_add(manifest_member.byte_length)
            .context("modal eigen manifest v2: logical_bytes overflow")?;
        match unique_refs.get(&manifest_member.object_ref) {
            Some(&existing_len) if existing_len != manifest_member.byte_length => {
                bail!("modal eigen manifest v2: conflicting byte_length for shared object_ref");
            }
            Some(_) => {}
            None => {
                unique_refs.insert(
                    manifest_member.object_ref.clone(),
                    manifest_member.byte_length,
                );
                expected_unique_cas_bytes = expected_unique_cas_bytes
                    .checked_add(manifest_member.byte_length)
                    .context("modal eigen manifest v2: unique_cas_bytes overflow")?;
            }
        }
    }

    if manifest.logical_bytes != expected_logical_bytes
        || manifest.unique_cas_bytes != expected_unique_cas_bytes
    {
        bail!("modal eigen manifest v2: logical_bytes or unique_cas_bytes mismatch");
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
        bail!("modal eigen manifest v2: missing required modal control members");
    }

    if let Some(recovery) = manifest.recovery.as_ref() {
        if !valid_non_symbolic_id(&recovery.source_attempt_id)
            || recovery.source_ownership_epoch == 0
            || !valid_non_symbolic_id(&recovery.source_exit_receipt_id)
            || !valid_non_empty_text(&recovery.recovered_at)
            || !valid_non_empty_text(&recovery.verification_mode)
        {
            bail!("modal eigen manifest v2: invalid recovery provenance metadata");
        }
    }

    Ok((manifest, unique_refs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frequency_domain_artifact_generation::{
        GenerationBody, GenerationMember, PublicationOwner,
    };
    use serde_json::json;

    fn sample_v2_json(members_spec: &[(&str, u64, &str)]) -> Vec<u8> {
        let body = GenerationBody {
            schema_version: IMMUTABLE_SCHEMA.to_string(),
            producer: Some(PublicationOwner {
                run_id: "run-1".into(),
                stage_id: "eigen".into(),
                stage_kind: "eigenmodes".into(),
            }),
            members: members_spec
                .iter()
                .map(|(p, l, h)| {
                    (
                        (*p).to_string(),
                        GenerationMember {
                            byte_length: *l,
                            sha256: format!("sha256:{h}"),
                        },
                    )
                })
                .collect(),
        };
        let gen_id = generation_id(&body).unwrap();
        let commit = GenerationCommit {
            generation_id: gen_id.clone(),
            content: body,
        };
        let logical_bytes: u64 = members_spec.iter().map(|(_, l, _)| *l).sum();
        let mut unique = BTreeMap::new();
        let mut unique_cas_bytes = 0u64;
        let mut members = BTreeMap::new();
        for (p, l, h) in members_spec {
            if unique.insert(*h, *l).is_none() {
                unique_cas_bytes += *l;
            }
            members.insert(
                (*p).to_string(),
                json!({ "object_ref": *h, "byte_length": *l }),
            );
        }
        serde_json::to_vec(&json!({
            "schema_version": MODAL_EIGEN_MANIFEST_SCHEMA_V2,
            "generation_id": gen_id,
            "commit": commit,
            "owner": {
                "session_id": "session-1",
                "run_id": "run-1",
                "step_id": "eigen",
                "stage_kind": "eigenmodes",
                "task_id": "task-1",
                "attempt_id": "attempt-1",
                "ownership_epoch": 1,
                "runtime_id": "runtime:modal:attempt-1:epoch-1",
            },
            "logical_bytes": logical_bytes,
            "unique_cas_bytes": unique_cas_bytes,
            "member_count": members_spec.len(),
            "members": members,
            "recovery": null,
        }))
        .unwrap()
    }

    #[test]
    fn extracts_deduped_refs_and_rejects_violations() {
        let m = "1".repeat(64);
        let s = "2".repeat(64);
        let sp = "3".repeat(64);
        let b = "a".repeat(64);
        let valid = sample_v2_json(&[
            ("frequency_domain/manifest.v1.json", 100, &m),
            ("eigen/diagnostics/solver.v1.json", 200, &s),
            ("eigen/spectrum.v2.json", 300, &sp),
            ("eigen/mode_fields/sample_0000/mode_0000/vector.bin", 1024, &b),
            ("eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0", 1024, &b),
        ]);
        let refs = extract_verified_member_refs(&valid).unwrap();
        assert_eq!(refs.len(), 4);
        assert_eq!(refs.get(&b), Some(&1024));

        assert!(extract_verified_member_refs(&[]).is_err());
        assert!(
            extract_verified_member_refs(&vec![b' '; MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES + 1])
                .is_err()
        );

        let mut tampered: serde_json::Value = serde_json::from_slice(&valid).unwrap();
        tampered["members"]["eigen/spectrum.v2.json"]["object_ref"] = json!("f".repeat(64));
        assert!(extract_verified_member_refs(&serde_json::to_vec(&tampered).unwrap()).is_err());

        let mut extra_field: serde_json::Value = serde_json::from_slice(&valid).unwrap();
        extra_field["unexpected"] = json!(1);
        assert!(extract_verified_member_refs(&serde_json::to_vec(&extra_field).unwrap()).is_err());

        let dup_json = br#"{"schema_version":"a","schema_version":"b"}"#;
        assert!(extract_verified_member_refs(dup_json).is_err());

        assert!(is_modal_eigen_manifest_codec(MODAL_EIGEN_MANIFEST_CODEC_ID, "v2").unwrap());
        assert!(!is_modal_eigen_manifest_codec("other", "v1").unwrap());
        assert!(is_modal_eigen_manifest_codec(MODAL_EIGEN_MANIFEST_CODEC_ID, "v99").is_err());
        assert!(is_modal_eigen_manifest_solution_schema(MODAL_EIGEN_MANIFEST_SCHEMA_ID).unwrap());
        assert!(!is_modal_eigen_manifest_solution_schema("fullmag.tensor.v1").unwrap());
        assert!(is_modal_eigen_manifest_solution_schema("fullmag.study.modal_eigen_manifest@v99").is_err());
    }
}
