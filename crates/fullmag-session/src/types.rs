//! Core types for the Fullmag session persistence system.
//!
//! These types define the logical snapshot of a simulation session,
//! used for both the internal `SessionStore` and the portable `.fms` file format.

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, PathBuf};
use utoipa::ToSchema;

// ── Save profiles ──────────────────────────────────────────────────────

/// Which elements to include when saving a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SaveProfile {
    /// Script + scene + UI; no solver data.
    Compact,
    /// Compact + mesh + primary fields + scalar rows + selected artifacts.
    Solved,
    /// Solved + exact checkpoint (integrator, RNG, backend state).
    Resume,
    /// Resume + all artifacts + all checkpoints + full field history.
    Archive,
    /// Internal: minimal fast snapshot for crash recovery.
    Recovery,
}

// ── Restore classes ────────────────────────────────────────────────────

/// What level of session restoration is possible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RestoreClass {
    /// Bitwise-identical continuation from checkpoint.
    ExactResume,
    /// Compatible state but runtime may differ; no bitwise guarantee.
    LogicalResume,
    /// Saved primary fields used as initial condition for a new run.
    InitialConditionImport,
    /// Archived static fields can be inspected without magnetic state or restart.
    SavedFieldsReadOnly,
    /// Project / UI / script only; solver must re-run from scratch.
    ConfigOnly,
    /// The current runtime explicitly refuses continuation from this checkpoint.
    Unsupported,
}

// ── Session manifest ───────────────────────────────────────────────────

pub const FMS_SESSION_FORMAT_V1: &str = "fullmag.session.v1";
pub const FMS_SESSION_FORMAT_V2: &str = "fullmag.session.v2";
pub const FMS_ACCEPTED_PROVENANCE_MANIFEST_REF: &str = "manifest/accepted_provenance.json";

/// Typed pointer to the detached accepted-run evidence closure in a v2 FMS.
///
/// This is provenance only. It carries no lease, claim, process, scheduler,
/// or resume authority and must never be used as a runtime store binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsAcceptedProvenanceReference {
    pub manifest_ref: String,
    pub accepted_run_id: String,
    pub closure_sha256: String,
}

impl FmsAcceptedProvenanceReference {
    pub fn validate(&self) -> Result<()> {
        if self.manifest_ref != FMS_ACCEPTED_PROVENANCE_MANIFEST_REF {
            bail!("accepted provenance manifest reference is not canonical");
        }
        crate::repository_path::validate_store_id(&self.accepted_run_id)
            .context("invalid accepted provenance run id")?;
        validate_prefixed_sha256(&self.closure_sha256, "accepted provenance closure_sha256")
    }
}

/// Top-level manifest written as `manifest/session.json` in the `.fms` archive.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsSessionManifest {
    /// `fullmag.session.v1` for ordinary archives or `fullmag.session.v2`
    /// when an evidence-only accepted-run provenance closure is attached.
    pub format: String,
    /// Unique session identifier.
    pub session_id: String,
    /// Human-readable session name.
    pub name: String,
    /// Which save profile was used.
    pub profile: SaveProfile,
    /// Fullmag version that created this file.
    pub created_by_version: String,
    /// When the session was created.
    pub created_at: DateTime<Utc>,
    /// When this save was made.
    pub saved_at: DateTime<Utc>,
    /// Optional description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// References to run manifests.
    pub run_refs: Vec<String>,
    /// References to durable accepted batch intents.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub batch_refs: Vec<String>,
    /// Reference to workspace manifest.
    pub workspace_ref: String,
    /// Reference to export profile.
    pub export_profile_ref: String,
    /// Present only for `fullmag.session.v2`; points to an evidence-only
    /// accepted-run closure under `manifest/accepted_provenance.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_provenance_ref: Option<FmsAcceptedProvenanceReference>,
}

impl FmsSessionManifest {
    pub fn new(
        session_id: impl Into<String>,
        name: impl Into<String>,
        profile: SaveProfile,
    ) -> Self {
        let now = Utc::now();
        Self {
            format: FMS_SESSION_FORMAT_V1.into(),
            session_id: session_id.into(),
            name: name.into(),
            profile,
            created_by_version: env!("CARGO_PKG_VERSION").into(),
            created_at: now,
            saved_at: now,
            description: None,
            run_refs: Vec::new(),
            batch_refs: Vec::new(),
            workspace_ref: "manifest/workspace.json".into(),
            export_profile_ref: "manifest/export_profile.json".into(),
            accepted_provenance_ref: None,
        }
    }
}

// ── Workspace manifest ─────────────────────────────────────────────────

/// Workspace layout metadata, written as `manifest/workspace.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsWorkspaceManifest {
    pub workspace_id: String,
    pub problem_name: String,
    /// Paths (within the archive) holding project sources.
    pub project_ref: String,
    /// Canonical Python source retained as archive provenance.
    pub script_ref: String,
    /// SHA-256 of the exact raw bytes at `script_ref`.
    pub script_sha256: String,
    /// Reference to UI state.
    pub ui_state_ref: String,
    /// Reference to scene document.
    pub scene_document_ref: String,
    /// Reference to script builder state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_builder_ref: Option<String>,
    /// Reference to model builder graph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_builder_graph_ref: Option<String>,
    /// Reference to the asset index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_index_ref: Option<String>,
}

// ── Export profile ─────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsExportProfile {
    pub profile: SaveProfile,
    pub include_fields: FieldCapturePolicy,
    pub include_artifacts: ArtifactPolicy,
    pub include_meshes: bool,
    pub include_logs: bool,
    pub include_source_files: bool,
    pub compression: CompressionProfile,
}

impl FmsExportProfile {
    pub fn for_profile(profile: SaveProfile) -> Self {
        match profile {
            SaveProfile::Compact => Self {
                profile,
                include_fields: FieldCapturePolicy::None,
                include_artifacts: ArtifactPolicy::None,
                include_meshes: false,
                include_logs: false,
                include_source_files: true,
                compression: CompressionProfile::Balanced,
            },
            SaveProfile::Solved => Self {
                profile,
                include_fields: FieldCapturePolicy::PrimaryOnly,
                include_artifacts: ArtifactPolicy::Selected,
                include_meshes: true,
                include_logs: true,
                include_source_files: true,
                compression: CompressionProfile::Balanced,
            },
            SaveProfile::Resume => Self {
                profile,
                include_fields: FieldCapturePolicy::RequiredForResume,
                include_artifacts: ArtifactPolicy::Selected,
                include_meshes: true,
                include_logs: true,
                include_source_files: true,
                compression: CompressionProfile::Balanced,
            },
            SaveProfile::Archive => Self {
                profile,
                include_fields: FieldCapturePolicy::AllRegistered,
                include_artifacts: ArtifactPolicy::All,
                include_meshes: true,
                include_logs: true,
                include_source_files: true,
                compression: CompressionProfile::Smallest,
            },
            SaveProfile::Recovery => Self {
                profile,
                include_fields: FieldCapturePolicy::RequiredForResume,
                include_artifacts: ArtifactPolicy::None,
                include_meshes: true,
                include_logs: false,
                include_source_files: false,
                compression: CompressionProfile::Speed,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldCapturePolicy {
    None,
    PrimaryOnly,
    RequiredForResume,
    CurrentCached,
    AllRegistered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactPolicy {
    None,
    IndexOnly,
    Selected,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CompressionProfile {
    Speed,
    Balanced,
    Smallest,
}

// ── Run manifest ───────────────────────────────────────────────────────

/// Schema version for the durable accepted-submit journal entry.
pub const FMS_RUN_INTENT_SCHEMA: &str = "run_intent.v1";

/// Immutable accepted run intent, written as
/// `runs/<run_id>/run_intent.json` before Submit acknowledges the request.
///
/// The specification is stored inline so the accepted payload has one atomic
/// publication boundary.  It remains an untyped JSON value at the session
/// layer; the application layer owns the stricter RunSpecification contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsRunIntent {
    pub schema_version: String,
    pub run_id: String,
    pub idempotency_key: String,
    pub payload_sha256: String,
    pub accepted_at: DateTime<Utc>,
    pub specification: Value,
    /// CAS object containing the exact project definition bytes accepted by Submit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition_object_ref: Option<String>,
    /// CAS object containing canonical bytes of the accepted typed StudyPlan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub study_object_ref: Option<String>,
    /// CAS object containing the immutable per-step ProblemIR catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub study_catalog_object_ref: Option<String>,
    /// Exact immutable asset ID to CAS object mapping accepted by Submit.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub asset_object_refs: BTreeMap<String, String>,
}

impl FmsRunIntent {
    pub fn new(
        run_id: impl Into<String>,
        idempotency_key: impl Into<String>,
        specification: Value,
    ) -> Self {
        let payload_sha256 = canonical_json_sha256(&specification);
        Self {
            schema_version: FMS_RUN_INTENT_SCHEMA.into(),
            run_id: run_id.into(),
            idempotency_key: idempotency_key.into(),
            payload_sha256,
            accepted_at: Utc::now(),
            specification,
            definition_object_ref: None,
            study_object_ref: None,
            study_catalog_object_ref: None,
            asset_object_refs: BTreeMap::new(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_RUN_INTENT_SCHEMA {
            bail!("unsupported run intent schema `{}`", self.schema_version);
        }
        crate::repository_path::validate_store_id(&self.run_id)?;
        crate::repository_path::validate_store_id(&self.idempotency_key)?;
        validate_sha256(&self.payload_sha256, "payload_sha256")?;
        if self.specification.is_null() {
            bail!("run intent specification must not be null");
        }
        if let Some(specification_run_id) = self.specification.get("run_id") {
            if specification_run_id.as_str() != Some(self.run_id.as_str()) {
                bail!("run intent specification run_id does not match its envelope");
            }
        }
        if let Some(object_ref) = self.definition_object_ref.as_deref() {
            validate_sha256(object_ref, "definition_object_ref")?;
            if self
                .specification
                .pointer("/snapshot/definition_sha256")
                .and_then(Value::as_str)
                != Some(object_ref)
            {
                bail!("run intent definition object does not match snapshot digest");
            }
        }
        if let Some(object_ref) = self.study_object_ref.as_deref() {
            validate_sha256(object_ref, "study_object_ref")?;
            if self
                .specification
                .pointer("/study/plan_sha256")
                .and_then(Value::as_str)
                != Some(object_ref)
            {
                bail!("run intent study object does not match plan digest");
            }
        }
        if let Some(object_ref) = self.study_catalog_object_ref.as_deref() {
            validate_sha256(object_ref, "study_catalog_object_ref")?;
            if self
                .specification
                .get("study_catalog_sha256")
                .and_then(Value::as_str)
                != Some(object_ref)
            {
                bail!("run intent study catalog object does not match catalog digest");
            }
        }
        if !self.asset_object_refs.is_empty()
            || self.definition_object_ref.is_some()
            || self.study_object_ref.is_some()
            || self.study_catalog_object_ref.is_some()
        {
            let assets = self
                .specification
                .get("immutable_assets")
                .and_then(Value::as_array)
                .context("run intent asset objects require immutable_assets")?;
            if assets.len() != self.asset_object_refs.len() {
                bail!("run intent asset object count differs from immutable_assets");
            }
            let mut seen = BTreeSet::new();
            for asset in assets {
                let asset_id = asset
                    .get("asset_id")
                    .and_then(Value::as_str)
                    .context("run intent asset has no asset_id")?;
                let content_sha256 = asset
                    .get("content_sha256")
                    .and_then(Value::as_str)
                    .context("run intent asset has no content_sha256")?;
                if !seen.insert(asset_id)
                    || self.asset_object_refs.get(asset_id).map(String::as_str)
                        != Some(content_sha256)
                {
                    bail!("run intent asset object does not match immutable asset reference");
                }
                validate_sha256(content_sha256, "asset_object_ref")?;
            }
        }
        let actual = canonical_json_sha256(&self.specification);
        if actual != self.payload_sha256 {
            bail!(
                "run intent payload digest mismatch: expected {}, got {}",
                self.payload_sha256,
                actual
            );
        }
        Ok(())
    }
}

/// Result of publishing a durable accepted intent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunIntentCommitDisposition {
    Accepted,
    Replayed { run_id: String },
}

/// Schema version for the durable parent record of an independent batch.
pub const FMS_BATCH_INTENT_SCHEMA: &str = "batch_intent.v1";
pub const FMS_BATCH_SUBMIT_SNAPSHOT_LEGACY_SCHEMA: &str = "batch_submit_snapshot.v1";
pub const FMS_BATCH_SUBMIT_SNAPSHOT_SCHEMA: &str = "batch_submit_snapshot.v2";
pub const FMS_BATCH_OUTPUT_STORAGE_SNAPSHOT_LEGACY_SCHEMA: &str =
    "batch_output_storage_snapshot.v1";
pub const FMS_BATCH_OUTPUT_STORAGE_SNAPSHOT_SCHEMA: &str = "batch_output_storage_snapshot.v2";
pub const FMS_BATCH_EXPANSION_MANIFEST_SCHEMA: &str = "batch_expansion_manifest.v2";
pub const FMS_BATCH_EXPANSION_PROGRESS_LEGACY_SCHEMA: &str = "batch_expansion_progress.v1";
pub const FMS_BATCH_EXPANSION_PROGRESS_SCHEMA: &str = "batch_expansion_progress.v2";
pub const FMS_BATCH_COMMAND_LEGACY_SCHEMA: &str = "batch_command.v1";
pub const FMS_BATCH_COMMAND_SCHEMA: &str = "batch_command.v2";
const FMS_BATCH_EXPANSION_MAX_CASES: usize = 10_000;
pub(crate) const FMS_BATCH_COMMAND_HISTORY_MAX: usize = 128;

/// Immutable accepted batch intent, published before any child run is
/// acknowledged. The application owns the typed request and expansion
/// manifest; this envelope pins their exact source objects in the session CAS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsBatchIntent {
    pub schema_version: String,
    pub batch_id: String,
    pub idempotency_key: String,
    pub payload_sha256: String,
    pub accepted_at: DateTime<Utc>,
    /// Versioned batch Submit snapshot containing the typed request and
    /// logical expansion-manifest digest. Version 2 pins OutputStorage;
    /// version 1 remains readable for already accepted batches.
    pub specification: Value,
    pub manifest_object_ref: String,
    pub definition_object_ref: String,
    pub study_object_ref: String,
    pub study_catalog_object_ref: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub asset_object_refs: BTreeMap<String, String>,
}

impl FmsBatchIntent {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        batch_id: impl Into<String>,
        idempotency_key: impl Into<String>,
        specification: Value,
        manifest_object_ref: impl Into<String>,
        definition_object_ref: impl Into<String>,
        study_object_ref: impl Into<String>,
        study_catalog_object_ref: impl Into<String>,
        asset_object_refs: BTreeMap<String, String>,
    ) -> Self {
        let payload_sha256 = canonical_json_sha256(&specification);
        Self {
            schema_version: FMS_BATCH_INTENT_SCHEMA.into(),
            batch_id: batch_id.into(),
            idempotency_key: idempotency_key.into(),
            payload_sha256,
            accepted_at: Utc::now(),
            specification,
            manifest_object_ref: manifest_object_ref.into(),
            definition_object_ref: definition_object_ref.into(),
            study_object_ref: study_object_ref.into(),
            study_catalog_object_ref: study_catalog_object_ref.into(),
            asset_object_refs,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_BATCH_INTENT_SCHEMA {
            bail!("unsupported batch intent schema `{}`", self.schema_version);
        }
        crate::repository_path::validate_store_id(&self.batch_id)?;
        crate::repository_path::validate_store_id(&self.idempotency_key)?;
        validate_sha256(&self.payload_sha256, "payload_sha256")?;
        validate_sha256(&self.manifest_object_ref, "manifest_object_ref")?;
        validate_sha256(&self.definition_object_ref, "definition_object_ref")?;
        validate_sha256(&self.study_object_ref, "study_object_ref")?;
        validate_sha256(&self.study_catalog_object_ref, "study_catalog_object_ref")?;

        let snapshot_schema = self
            .specification
            .get("schema_version")
            .and_then(Value::as_str)
            .context("batch intent specification has no schema_version")?;
        let output_storage = self.specification.get("output_storage");
        if snapshot_schema == FMS_BATCH_SUBMIT_SNAPSHOT_SCHEMA {
            validate_batch_output_storage_snapshot(
                output_storage
                    .context("batch_submit_snapshot.v2 requires an output_storage snapshot")?,
            )?;
        } else if snapshot_schema == FMS_BATCH_SUBMIT_SNAPSHOT_LEGACY_SCHEMA {
            if let Some(snapshot) = output_storage {
                validate_batch_output_storage_snapshot(snapshot)?;
            }
        } else {
            bail!("unsupported batch submit snapshot schema `{snapshot_schema}`");
        }
        if self.specification.get("batch_id").and_then(Value::as_str)
            != Some(self.batch_id.as_str())
        {
            bail!("batch intent specification batch_id does not match its envelope");
        }
        let manifest_sha256 = self
            .specification
            .get("manifest_sha256")
            .and_then(Value::as_str)
            .context("batch intent specification has no manifest_sha256")?;
        validate_sha256(manifest_sha256, "manifest_sha256")?;

        let request = self
            .specification
            .get("request")
            .context("batch intent specification has no request")?;
        if request.get("batch_id").and_then(Value::as_str) != Some(self.batch_id.as_str()) {
            bail!("batch request batch_id does not match its envelope");
        }
        let template = request
            .get("template")
            .context("batch request has no template RunSpecification")?;
        if template
            .pointer("/snapshot/definition_sha256")
            .and_then(Value::as_str)
            != Some(self.definition_object_ref.as_str())
        {
            bail!("batch definition object does not match template snapshot digest");
        }
        if template
            .pointer("/study/plan_sha256")
            .and_then(Value::as_str)
            != Some(self.study_object_ref.as_str())
        {
            bail!("batch study object does not match template plan digest");
        }
        if template.get("study_catalog_sha256").and_then(Value::as_str)
            != Some(self.study_catalog_object_ref.as_str())
        {
            bail!("batch study catalog object does not match template catalog digest");
        }

        let assets = template
            .get("immutable_assets")
            .and_then(Value::as_array)
            .context("batch template has no immutable_assets array")?;
        if assets.len() != self.asset_object_refs.len() {
            bail!("batch asset object count differs from immutable_assets");
        }
        let mut seen = BTreeSet::new();
        for asset in assets {
            let asset_id = asset
                .get("asset_id")
                .and_then(Value::as_str)
                .context("batch immutable asset has no asset_id")?;
            let content_sha256 = asset
                .get("content_sha256")
                .and_then(Value::as_str)
                .context("batch immutable asset has no content_sha256")?;
            if !seen.insert(asset_id)
                || self.asset_object_refs.get(asset_id).map(String::as_str) != Some(content_sha256)
            {
                bail!("batch asset object does not match immutable asset reference");
            }
            validate_sha256(content_sha256, "asset_object_ref")?;
        }

        let actual = canonical_json_sha256(&self.specification);
        if actual != self.payload_sha256 {
            bail!(
                "batch intent payload digest mismatch: expected {}, got {}",
                self.payload_sha256,
                actual
            );
        }
        Ok(())
    }

    /// Verify that the pinned CAS bytes are the exact expansion manifest
    /// described by the logical digest in the immutable submit snapshot.
    pub fn validate_manifest_bytes(&self, bytes: &[u8]) -> Result<()> {
        self.validate()?;
        if crate::cas::hex_sha256(bytes) != self.manifest_object_ref {
            bail!("batch expansion manifest object digest mismatch");
        }
        let mut manifest: Value = serde_json::from_slice(bytes)
            .context("batch expansion manifest object is not valid JSON")?;
        if manifest.get("schema_version").and_then(Value::as_str)
            != Some(FMS_BATCH_EXPANSION_MANIFEST_SCHEMA)
        {
            bail!("unsupported batch expansion manifest schema");
        }
        if manifest.get("batch_id").and_then(Value::as_str) != Some(self.batch_id.as_str()) {
            bail!("batch expansion manifest batch_id does not match its intent");
        }
        let case_count = manifest
            .get("cases")
            .and_then(Value::as_array)
            .map(Vec::len)
            .context("batch expansion manifest has no cases array")?;
        if case_count == 0 || case_count > FMS_BATCH_EXPANSION_MAX_CASES {
            bail!(
                "batch expansion manifest case count must be between 1 and {FMS_BATCH_EXPANSION_MAX_CASES}"
            );
        }
        let recorded_digest = manifest
            .get("manifest_sha256")
            .and_then(Value::as_str)
            .context("batch expansion manifest has no manifest_sha256")?
            .to_string();
        validate_sha256(&recorded_digest, "manifest_sha256")?;
        let object = manifest
            .as_object_mut()
            .context("batch expansion manifest must be a JSON object")?;
        object.remove("manifest_sha256");
        let calculated_digest = canonical_json_sha256(&manifest);
        if calculated_digest != recorded_digest
            || self
                .specification
                .get("manifest_sha256")
                .and_then(Value::as_str)
                != Some(calculated_digest.as_str())
        {
            bail!("batch expansion manifest does not match its accepted logical digest");
        }
        Ok(())
    }
}

fn validate_batch_output_storage_snapshot(snapshot: &Value) -> Result<()> {
    let schema = snapshot
        .get("schema_version")
        .and_then(Value::as_str)
        .context("batch output_storage snapshot has no schema_version")?;
    match schema {
        FMS_BATCH_OUTPUT_STORAGE_SNAPSHOT_LEGACY_SCHEMA => {
            validate_legacy_batch_output_storage_snapshot(snapshot)
        }
        FMS_BATCH_OUTPUT_STORAGE_SNAPSHOT_SCHEMA => {
            validate_resolved_batch_output_storage_snapshot(snapshot)
        }
        _ => bail!("unsupported batch output_storage schema `{schema}`"),
    }
}

fn validate_legacy_batch_output_storage_snapshot(snapshot: &Value) -> Result<()> {
    if snapshot.get("source").and_then(Value::as_str) != Some("workspace_defaults") {
        bail!("batch output_storage source must be `workspace_defaults`");
    }
    let settings_value = snapshot
        .get("settings")
        .filter(|value| value.is_object())
        .context("batch output_storage snapshot has no settings object")?;
    let settings: BatchOutputStorageSettings = serde_json::from_value(settings_value.clone())
        .context("batch output_storage settings do not match the defaults contract")?;
    let ir = fullmag_ir::OutputStorageIR {
        output_dir: Some(settings.output_parent.clone()),
        temp_dir: settings.temp_parent.clone(),
        data_format: settings.data_format,
        cleanup: settings.cleanup,
        existing_output: settings.existing_output,
    };
    ir.validate()
        .map_err(|errors| anyhow::anyhow!(errors.join("; ")))
        .context("invalid batch output_storage paths")?;
    if !PathBuf::from(&settings.output_parent).is_absolute() {
        bail!("batch output_storage output_parent must be an absolute path");
    }
    if settings
        .temp_parent
        .as_deref()
        .is_some_and(|path| !PathBuf::from(path).is_absolute())
    {
        bail!("batch output_storage temp_parent must be an absolute path");
    }
    let expected = snapshot
        .get("settings_sha256")
        .and_then(Value::as_str)
        .context("batch output_storage snapshot has no settings_sha256")?;
    validate_sha256(expected, "output_storage.settings_sha256")?;
    if canonical_json_sha256(settings_value) != expected {
        bail!("batch output_storage settings digest does not match its snapshot");
    }
    Ok(())
}

fn validate_resolved_batch_output_storage_snapshot(snapshot: &Value) -> Result<()> {
    let source = snapshot
        .get("source")
        .and_then(Value::as_str)
        .context("batch output_storage snapshot has no source")?;
    if !matches!(source, "workspace_defaults" | "project_authoring") {
        bail!("unsupported batch output_storage source `{source}`");
    }
    let settings_value = snapshot
        .get("settings")
        .filter(|value| value.is_object())
        .context("batch output_storage snapshot has no settings object")?;
    let settings: fullmag_ir::OutputStorageIR = serde_json::from_value(settings_value.clone())
        .context(
            "batch output_storage settings do not match the resolved OutputStorage contract",
        )?;
    settings
        .validate()
        .map_err(|errors| anyhow::anyhow!(errors.join("; ")))
        .context("invalid resolved batch output_storage paths")?;
    let output_dir = settings
        .output_dir
        .as_deref()
        .context("resolved batch output_storage requires output_dir")?;
    if !PathBuf::from(output_dir).is_absolute() {
        bail!("resolved batch output_storage output_dir must be an absolute path");
    }
    if settings
        .temp_dir
        .as_deref()
        .is_some_and(|path| !PathBuf::from(path).is_absolute())
    {
        bail!("resolved batch output_storage temp_dir must be an absolute path");
    }

    for field in ["settings_sha256", "workspace_defaults_sha256"] {
        let digest = snapshot
            .get(field)
            .and_then(Value::as_str)
            .with_context(|| format!("batch output_storage snapshot has no {field}"))?;
        validate_sha256(digest, &format!("output_storage.{field}"))?;
    }
    let expected = snapshot
        .get("settings_sha256")
        .and_then(Value::as_str)
        .context("batch output_storage snapshot has no settings_sha256")?;
    if canonical_json_sha256(settings_value) != expected {
        bail!("batch output_storage settings digest does not match its snapshot");
    }
    match (source, snapshot.get("authoring_policy_sha256")) {
        ("workspace_defaults", None) => {}
        ("project_authoring", Some(Value::String(digest))) => {
            validate_sha256(digest, "output_storage.authoring_policy_sha256")?;
        }
        ("workspace_defaults", Some(_)) => {
            bail!("workspace-default output_storage cannot include an authoring policy digest")
        }
        ("project_authoring", _) => {
            bail!("project-authoring output_storage requires an authoring policy digest")
        }
        _ => bail!("unsupported batch output_storage source `{source}`"),
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchOutputStorageSettings {
    output_parent: String,
    #[serde(default)]
    temp_parent: Option<String>,
    #[serde(default)]
    data_format: fullmag_ir::OutputDataFormatIR,
    #[serde(default)]
    cleanup: fullmag_ir::TempCleanupIR,
    #[serde(default)]
    existing_output: fullmag_ir::ExistingOutputIR,
}

/// Durable expansion cursor for publishing deterministic child run intents.
/// `next_case_index` is a prefix length: cases before it must already have
/// idempotently published child intents, while cases at and after it remain
/// eligible for recovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsBatchExpansionProgress {
    pub schema_version: String,
    pub batch_id: String,
    pub manifest_object_ref: String,
    pub manifest_sha256: String,
    pub total_cases: u64,
    pub next_case_index: u64,
    pub sequence: u64,
    pub state: FmsBatchExpansionState,
    /// Append-only admission command history. Empty is the legacy v1 form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<FmsBatchCommandIntent>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmsBatchExpansionState {
    Pending,
    Expanding,
    Complete,
    Stopped,
    Paused,
    Cancelled,
}

/// Durable admission commands for an accepted batch. CancelAdmission stops
/// publishing future cases and lets already-published cases finish.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmsBatchCommandAction {
    PauseAdmission,
    ResumeAdmission,
    CancelAdmission,
    Retry,
}

impl FmsBatchCommandAction {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::PauseAdmission => "pause_admission",
            Self::ResumeAdmission => "resume_admission",
            Self::CancelAdmission => "cancel_admission",
            Self::Retry => "retry",
        }
    }
}

/// Immutable target for a case-scoped retry command. The run ID is pinned in
/// addition to the case ID so a replay cannot be redirected by a changed or
/// malformed expansion manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsBatchRetryTarget {
    pub case_id: String,
    pub run_id: String,
    pub task_id: String,
    pub retry_id: String,
    pub expected_catalog_revision: u64,
}

impl FmsBatchRetryTarget {
    fn validate(&self) -> Result<()> {
        crate::repository_path::validate_store_id(&self.case_id)?;
        crate::repository_path::validate_store_id(&self.run_id)?;
        crate::repository_path::validate_store_id(&self.task_id)?;
        crate::repository_path::validate_store_id(&self.retry_id)?;
        if self.expected_catalog_revision == 0 {
            bail!("batch retry target requires a positive task catalog revision");
        }
        Ok(())
    }
}

/// Immutable command receipt appended to the batch expansion checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsBatchCommandIntent {
    pub schema_version: String,
    pub batch_id: String,
    pub command_id: String,
    pub expected_revision: u64,
    pub revision: u64,
    pub action: FmsBatchCommandAction,
    pub reason: String,
    /// Present only for the v2 case retry action. Missing on v1 records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_target: Option<FmsBatchRetryTarget>,
    pub created_at: DateTime<Utc>,
    pub payload_sha256: String,
}

impl FmsBatchCommandIntent {
    pub fn new(
        batch_id: impl Into<String>,
        command_id: impl Into<String>,
        expected_revision: u64,
        action: FmsBatchCommandAction,
        reason: impl Into<String>,
    ) -> Self {
        Self::new_with_retry_target(
            batch_id,
            command_id,
            expected_revision,
            action,
            reason,
            None,
        )
    }

    pub fn new_retry(
        batch_id: impl Into<String>,
        command_id: impl Into<String>,
        expected_revision: u64,
        target: FmsBatchRetryTarget,
        reason: impl Into<String>,
    ) -> Self {
        Self::new_with_retry_target(
            batch_id,
            command_id,
            expected_revision,
            FmsBatchCommandAction::Retry,
            reason,
            Some(target),
        )
    }

    fn new_with_retry_target(
        batch_id: impl Into<String>,
        command_id: impl Into<String>,
        expected_revision: u64,
        action: FmsBatchCommandAction,
        reason: impl Into<String>,
        retry_target: Option<FmsBatchRetryTarget>,
    ) -> Self {
        let batch_id = batch_id.into();
        let command_id = command_id.into();
        let reason = reason.into();
        let revision = expected_revision.saturating_add(1);
        let mut payload = serde_json::json!({
            "batch_id": batch_id,
            "command_id": command_id,
            "expected_revision": expected_revision,
            "revision": revision,
            "action": action.as_str(),
            "reason": reason,
        });
        if let Some(target) = retry_target.as_ref() {
            payload["retry_target"] = serde_json::to_value(target)
                .expect("batch retry target is serializable");
        }
        let payload_sha256 = canonical_json_sha256(&payload);
        Self {
            schema_version: FMS_BATCH_COMMAND_SCHEMA.into(),
            batch_id,
            command_id,
            expected_revision,
            revision,
            action,
            reason,
            retry_target,
            created_at: Utc::now(),
            payload_sha256,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_BATCH_COMMAND_SCHEMA
            && self.schema_version != FMS_BATCH_COMMAND_LEGACY_SCHEMA
        {
            bail!("unsupported batch command schema `{}`", self.schema_version);
        }
        crate::repository_path::validate_store_id(&self.batch_id)?;
        crate::repository_path::validate_store_id(&self.command_id)?;
        if self.revision
            != self
                .expected_revision
                .checked_add(1)
                .context("batch command revision overflow")?
        {
            bail!("batch command revision does not follow its expected revision");
        }
        if self.reason.trim().is_empty() || self.reason.len() > 1024 {
            bail!("batch command reason must be nonempty and at most 1024 bytes");
        }
        match (
            self.schema_version.as_str(),
            self.action,
            self.retry_target.as_ref(),
        ) {
            (FMS_BATCH_COMMAND_LEGACY_SCHEMA, FmsBatchCommandAction::Retry, _)
            | (FMS_BATCH_COMMAND_LEGACY_SCHEMA, _, Some(_))
            | (FMS_BATCH_COMMAND_SCHEMA, FmsBatchCommandAction::Retry, None) => {
                bail!("batch command retry target does not match its schema and action");
            }
            (FMS_BATCH_COMMAND_SCHEMA, _, Some(_))
                if self.action != FmsBatchCommandAction::Retry =>
            {
                bail!("batch command retry target does not match its schema and action");
            }
            (FMS_BATCH_COMMAND_SCHEMA, FmsBatchCommandAction::Retry, Some(target)) => {
                target.validate()?;
            }
            (FMS_BATCH_COMMAND_LEGACY_SCHEMA | FMS_BATCH_COMMAND_SCHEMA, _, None) => {}
            _ => bail!("batch command retry target is invalid for its action"),
        }
        validate_sha256(&self.payload_sha256, "payload_sha256")?;
        let mut payload = serde_json::json!({
            "batch_id": self.batch_id,
            "command_id": self.command_id,
            "expected_revision": self.expected_revision,
            "revision": self.revision,
            "action": self.action.as_str(),
            "reason": self.reason,
        });
        if let Some(target) = self.retry_target.as_ref() {
            payload["retry_target"] = serde_json::to_value(target)?;
        }
        let expected = canonical_json_sha256(&payload);
        if self.payload_sha256 != expected {
            bail!("batch command payload digest does not match its contents");
        }
        Ok(())
    }
}

impl FmsBatchExpansionProgress {
    pub fn new(
        intent: &FmsBatchIntent,
        total_cases: u64,
        next_case_index: u64,
        sequence: u64,
    ) -> Result<Self> {
        let manifest_sha256 = intent
            .specification
            .get("manifest_sha256")
            .and_then(Value::as_str)
            .context("batch intent has no manifest digest")?
            .to_string();
        let state = if next_case_index == 0 {
            FmsBatchExpansionState::Pending
        } else if next_case_index == total_cases {
            FmsBatchExpansionState::Complete
        } else {
            FmsBatchExpansionState::Expanding
        };
        let progress = Self {
            schema_version: FMS_BATCH_EXPANSION_PROGRESS_SCHEMA.into(),
            batch_id: intent.batch_id.clone(),
            manifest_object_ref: intent.manifest_object_ref.clone(),
            manifest_sha256,
            total_cases,
            next_case_index,
            sequence,
            state,
            commands: Vec::new(),
            updated_at: Utc::now(),
        };
        progress.validate()?;
        Ok(progress)
    }

    pub fn new_stopped(
        intent: &FmsBatchIntent,
        total_cases: u64,
        next_case_index: u64,
        sequence: u64,
    ) -> Result<Self> {
        if next_case_index == 0 || next_case_index >= total_cases {
            bail!("stopped batch expansion must have a published, incomplete prefix");
        }
        let mut progress = Self::new(intent, total_cases, next_case_index, sequence)?;
        progress.state = FmsBatchExpansionState::Stopped;
        progress.validate()?;
        Ok(progress)
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_BATCH_EXPANSION_PROGRESS_SCHEMA
            && self.schema_version != FMS_BATCH_EXPANSION_PROGRESS_LEGACY_SCHEMA
        {
            bail!(
                "unsupported batch expansion progress schema `{}`",
                self.schema_version
            );
        }
        crate::repository_path::validate_store_id(&self.batch_id)?;
        validate_sha256(&self.manifest_object_ref, "manifest_object_ref")?;
        validate_sha256(&self.manifest_sha256, "manifest_sha256")?;
        if self.total_cases == 0
            || self.total_cases > FMS_BATCH_EXPANSION_MAX_CASES as u64
            || self.next_case_index > self.total_cases
            || self.sequence == 0
        {
            bail!("batch expansion progress counters are outside their valid range");
        }
        if self.commands.len() > FMS_BATCH_COMMAND_HISTORY_MAX {
            bail!("batch command history exceeds its limit");
        }
        if self.schema_version == FMS_BATCH_EXPANSION_PROGRESS_LEGACY_SCHEMA
            && !self.commands.is_empty()
        {
            bail!("legacy batch expansion progress cannot contain command history");
        }
        let mut command_ids = BTreeSet::new();
        for (index, command) in self.commands.iter().enumerate() {
            command.validate()?;
            let expected_revision = u64::try_from(index)?;
            if command.batch_id != self.batch_id
                || command.expected_revision != expected_revision
                || command.revision != expected_revision + 1
                || !command_ids.insert(command.command_id.as_str())
            {
                bail!("batch command history is inconsistent with its batch or revision");
            }
        }
        let expected_state = if self.next_case_index == 0 {
            FmsBatchExpansionState::Pending
        } else if self.next_case_index == self.total_cases {
            FmsBatchExpansionState::Complete
        } else {
            FmsBatchExpansionState::Expanding
        };
        let valid_stopped_state = self.state == FmsBatchExpansionState::Stopped
            && self.next_case_index > 0
            && self.next_case_index < self.total_cases;
        let latest_admission_action = self
            .commands
            .iter()
            .rev()
            .map(|command| command.action)
            .find(|action| *action != FmsBatchCommandAction::Retry);
        let valid_command_state = match self.state {
            FmsBatchExpansionState::Paused => {
                self.next_case_index < self.total_cases
                    && latest_admission_action == Some(FmsBatchCommandAction::PauseAdmission)
            }
            FmsBatchExpansionState::Cancelled => {
                latest_admission_action == Some(FmsBatchCommandAction::CancelAdmission)
            }
            _ => false,
        };
        if self.state != expected_state && !valid_stopped_state && !valid_command_state {
            bail!("batch expansion progress state does not match its cursor");
        }
        Ok(())
    }

    pub fn validate_for_manifest(
        &self,
        intent: &FmsBatchIntent,
        manifest_bytes: &[u8],
    ) -> Result<()> {
        self.validate()?;
        intent.validate_manifest_bytes(manifest_bytes)?;
        let manifest: Value = serde_json::from_slice(manifest_bytes)
            .context("batch expansion manifest object is not valid JSON")?;
        if self.state == FmsBatchExpansionState::Stopped
            && manifest.get("failure_policy").and_then(Value::as_str) != Some("stop_admission")
        {
            bail!("stopped batch expansion requires stop_admission failure policy");
        }
        let total_cases = manifest
            .get("cases")
            .and_then(Value::as_array)
            .map(Vec::len)
            .context("batch expansion manifest has no cases array")?;
        let manifest_sha256 = intent
            .specification
            .get("manifest_sha256")
            .and_then(Value::as_str)
            .context("batch intent has no manifest digest")?;
        if self.batch_id != intent.batch_id
            || self.manifest_object_ref != intent.manifest_object_ref
            || self.manifest_sha256 != manifest_sha256
            || self.total_cases != u64::try_from(total_cases)?
        {
            bail!("batch expansion progress differs from its immutable intent");
        }
        Ok(())
    }

    /// Apply one command to a candidate progress snapshot without writing it.
    /// The session store uses this both to preflight a compound retry request
    /// and to commit the exact same command under the writer lease.
    pub fn with_command(
        &self,
        command: &FmsBatchCommandIntent,
    ) -> Result<(Self, BatchCommandCommitDisposition)> {
        self.validate()?;
        command.validate()?;
        if command.batch_id != self.batch_id {
            bail!("batch command targets a different progress record");
        }
        if let Some(existing) = self
            .commands
            .iter()
            .find(|existing| existing.command_id == command.command_id)
        {
            if existing.payload_sha256 == command.payload_sha256 {
                return Ok((self.clone(), BatchCommandCommitDisposition::Replayed));
            }
            return Err(BatchCommandConflict::Identity.into());
        }
        let actual_revision = u64::try_from(self.commands.len())?;
        if command.expected_revision != actual_revision || command.revision != actual_revision + 1 {
            return Err(BatchCommandConflict::Revision {
                expected: command.expected_revision,
                actual: actual_revision,
            }
            .into());
        }
        if self.commands.len() >= FMS_BATCH_COMMAND_HISTORY_MAX {
            bail!("batch command history is full");
        }
        let next_state = match (self.state, command.action) {
            (
                FmsBatchExpansionState::Pending | FmsBatchExpansionState::Expanding,
                FmsBatchCommandAction::PauseAdmission,
            ) if self.next_case_index < self.total_cases => FmsBatchExpansionState::Paused,
            (FmsBatchExpansionState::Paused, FmsBatchCommandAction::ResumeAdmission) => {
                if self.next_case_index == 0 {
                    FmsBatchExpansionState::Pending
                } else if self.next_case_index == self.total_cases {
                    FmsBatchExpansionState::Complete
                } else {
                    FmsBatchExpansionState::Expanding
                }
            }
            (
                FmsBatchExpansionState::Pending
                | FmsBatchExpansionState::Expanding
                | FmsBatchExpansionState::Paused,
                FmsBatchCommandAction::CancelAdmission,
            ) => FmsBatchExpansionState::Cancelled,
            (state, FmsBatchCommandAction::Retry) if command.retry_target.is_some() => state,
            (state, action) => {
                return Err(BatchCommandConflict::InvalidTransition {
                    action: action.as_str(),
                    state,
                }
                .into())
            }
        };
        let mut next = self.clone();
        next.commands.push(command.clone());
        next.sequence = self
            .sequence
            .checked_add(1)
            .context("batch expansion sequence overflow")?;
        next.schema_version = FMS_BATCH_EXPANSION_PROGRESS_SCHEMA.into();
        next.state = next_state;
        next.updated_at = Utc::now();
        next.validate()?;
        Ok((next, BatchCommandCommitDisposition::Accepted))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchExpansionProgressCommitDisposition {
    Accepted,
    Replayed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchCommandCommitDisposition {
    Accepted,
    Replayed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchCommandConflict {
    Revision {
        expected: u64,
        actual: u64,
    },
    Identity,
    InvalidTransition {
        action: &'static str,
        state: FmsBatchExpansionState,
    },
}

impl std::fmt::Display for BatchCommandConflict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Revision { expected, actual } => write!(
                formatter,
                "batch command revision conflict: expected {expected}, found {actual}"
            ),
            Self::Identity => {
                formatter.write_str("batch command id was reused for another request")
            }
            Self::InvalidTransition { action, state } => write!(
                formatter,
                "batch command `{action}` is invalid while expansion is {state:?}"
            ),
        }
    }
}

impl std::error::Error for BatchCommandConflict {}

/// Result of publishing an immutable batch parent intent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchIntentCommitDisposition {
    Accepted,
    Replayed { batch_id: String },
}

pub const FMS_SCHEDULER_POOL_CHECKPOINT_SCHEMA: &str = "scheduler_pool_checkpoint.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmsSchedulerRunSource {
    Explicit,
    Store,
}

/// Operational cursor for one bounded scheduler pool. This state belongs to
/// the local store and is deliberately not part of a portable project export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsSchedulerPoolCheckpoint {
    pub schema_version: String,
    pub pool_id: String,
    pub sequence: u64,
    pub run_source: FmsSchedulerRunSource,
    pub run_ids: Vec<String>,
    pub next_run_id: Option<String>,
}

impl FmsSchedulerPoolCheckpoint {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_SCHEDULER_POOL_CHECKPOINT_SCHEMA {
            bail!(
                "unsupported scheduler pool checkpoint schema `{}`",
                self.schema_version
            );
        }
        crate::repository_path::validate_store_id(&self.pool_id)?;
        if self.sequence == 0 {
            bail!("scheduler pool checkpoint sequence must be positive");
        }
        let mut seen = BTreeSet::new();
        for run_id in &self.run_ids {
            crate::repository_path::validate_store_id(run_id)?;
            if !seen.insert(run_id) {
                bail!("scheduler pool checkpoint contains a duplicate run id");
            }
        }
        if matches!(self.run_source, FmsSchedulerRunSource::Explicit) && self.run_ids.is_empty() {
            bail!("explicit scheduler pool checkpoint requires run ids");
        }
        if let Some(next_run_id) = self.next_run_id.as_deref() {
            crate::repository_path::validate_store_id(next_run_id)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedulerPoolCheckpointCommitDisposition {
    Accepted,
    Replayed,
}

pub const FMS_SCHEDULER_RESOURCE_POOL_SCHEMA: &str = "scheduler_resource_pool.v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsSchedulerResourceOffer {
    pub resource_id: String,
    pub kind: FmsResourceKind,
    pub budget: FmsResourceBudget,
}

impl FmsSchedulerResourceOffer {
    pub fn validate(&self) -> Result<()> {
        crate::repository_path::validate_store_id(&self.resource_id)?;
        if self.budget.cpu_millis == 0 {
            bail!("scheduler resource offer requires positive cpu_millis");
        }
        if self.budget.memory_bytes == 0 {
            bail!("scheduler resource offer requires positive memory_bytes");
        }
        if self.budget.storage_bytes == 0 {
            bail!("scheduler resource offer requires positive storage_bytes");
        }
        match self.kind {
            FmsResourceKind::Cpu if self.budget.gpu_memory_bytes != 0 => {
                bail!("CPU scheduler resource offer requires zero gpu_memory_bytes")
            }
            FmsResourceKind::Gpu if self.budget.gpu_memory_bytes == 0 => {
                bail!("GPU scheduler resource offer requires positive gpu_memory_bytes")
            }
            FmsResourceKind::Cpu | FmsResourceKind::Gpu => {}
            FmsResourceKind::Storage | FmsResourceKind::Meshing => {
                bail!("scheduler solver resource pool supports only CPU and GPU offers")
            }
        }
        Ok(())
    }
}

/// Monotonic local membership snapshot for one scheduler resource pool.
/// Removal blocks new admission only; an active fenced lease remains the
/// authority until its supervisor publishes an explicit release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsSchedulerResourcePool {
    pub schema_version: String,
    pub pool_id: String,
    pub generation: u64,
    pub resources: Vec<FmsSchedulerResourceOffer>,
}

impl FmsSchedulerResourcePool {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_SCHEDULER_RESOURCE_POOL_SCHEMA {
            bail!(
                "unsupported scheduler resource pool schema `{}`",
                self.schema_version
            );
        }
        crate::repository_path::validate_store_id(&self.pool_id)?;
        if self.generation == 0 {
            bail!("scheduler resource pool generation must be positive");
        }
        let mut seen = BTreeSet::new();
        for resource in &self.resources {
            resource.validate()?;
            if !seen.insert(resource.resource_id.as_str()) {
                bail!("scheduler resource pool contains a duplicate resource id");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedulerResourcePoolCommitDisposition {
    Accepted,
    Replayed,
}

pub const FMS_PREPARATION_RESOURCE_POOL_SCHEMA: &str = "preparation_resource_pool.v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsPreparationResourceOffer {
    pub resource_id: String,
    pub budget: FmsResourceBudget,
}

impl FmsPreparationResourceOffer {
    pub fn validate(&self) -> Result<()> {
        crate::repository_path::validate_store_id(&self.resource_id)?;
        self.budget.validate()?;
        if self.budget.cpu_millis == 0
            || self.budget.memory_bytes == 0
            || self.budget.storage_bytes == 0
            || self.budget.gpu_memory_bytes != 0
        {
            bail!(
                "preparation resource offer requires positive CPU, memory, and storage budgets and zero GPU memory"
            );
        }
        Ok(())
    }
}

/// Monotonic membership snapshot for resources allowed to execute accepted-run
/// preparation. This pool never admits solver workers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsPreparationResourcePool {
    pub schema_version: String,
    pub pool_id: String,
    pub generation: u64,
    pub resources: Vec<FmsPreparationResourceOffer>,
}

impl FmsPreparationResourcePool {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_PREPARATION_RESOURCE_POOL_SCHEMA {
            bail!(
                "unsupported preparation resource pool schema `{}`",
                self.schema_version
            );
        }
        crate::repository_path::validate_store_id(&self.pool_id)?;
        if self.generation == 0 {
            bail!("preparation resource pool generation must be positive");
        }
        let mut seen = BTreeSet::new();
        for resource in &self.resources {
            resource.validate()?;
            if !seen.insert(resource.resource_id.as_str()) {
                bail!("preparation resource pool contains a duplicate resource id");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparationResourcePoolCommitDisposition {
    Accepted,
    Replayed,
}

/// Schema version for the durable preparation receipt bound to one run.
pub const FMS_PREPARATION_RECEIPT_SCHEMA: &str = "preparation_receipt.v1";
/// Schema for an immutable preparation publication scoped to one study task.
pub const FMS_TASK_PREPARATION_RECEIPT_SCHEMA: &str = "task_preparation_receipt.v1";
/// Schema for observation-only fields of a task's prepared initial state.
pub const FMS_TASK_PREPARED_OBSERVATION_SCHEMA: &str = "task_prepared_observation.v1";
const MAX_PREPARED_OBSERVATION_OBJECTS: usize = 4096;
const MAX_PREPARED_OBSERVATION_REASON_BYTES: usize = 2048;

/// Durable, opaque publication of an application preparation receipt.
///
/// The application layer validates the complete `PreparationReceipt` before it
/// crosses this boundary.  The session layer keeps the exact JSON payload and
/// its digest so a restart can verify that the published plan/certificate set
/// was not replaced by another draft.  The run id is part of the path and the
/// record is immutable after the first accepted publication.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsPreparationReceipt {
    pub schema_version: String,
    pub preparation_id: String,
    pub run_id: String,
    /// Canonical `sha256:<hex>` fingerprint of the embedded preparation plan.
    pub plan_fingerprint: String,
    /// Bare lowercase SHA-256 of `payload` canonical JSON bytes.
    pub payload_sha256: String,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
}

impl FmsPreparationReceipt {
    pub fn new(
        preparation_id: impl Into<String>,
        run_id: impl Into<String>,
        plan_fingerprint: impl Into<String>,
        payload: Value,
    ) -> Self {
        Self {
            schema_version: FMS_PREPARATION_RECEIPT_SCHEMA.into(),
            preparation_id: preparation_id.into(),
            run_id: run_id.into(),
            plan_fingerprint: plan_fingerprint.into(),
            payload_sha256: canonical_json_sha256(&payload),
            payload,
            created_at: Utc::now(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_PREPARATION_RECEIPT_SCHEMA {
            bail!(
                "unsupported preparation receipt schema `{}`",
                self.schema_version
            );
        }
        for (value, field) in [
            (self.preparation_id.as_str(), "preparation_id"),
            (self.run_id.as_str(), "run_id"),
        ] {
            crate::repository_path::validate_store_id(value)
                .with_context(|| format!("invalid preparation receipt {field}"))?;
        }
        validate_prefixed_sha256(&self.plan_fingerprint, "plan_fingerprint")?;
        if self.payload.is_null() {
            bail!("preparation receipt payload must not be null");
        }
        validate_sha256(&self.payload_sha256, "payload_sha256")?;
        let actual = canonical_json_sha256(&self.payload);
        if actual != self.payload_sha256 {
            bail!(
                "preparation receipt payload digest mismatch: expected {}, got {}",
                self.payload_sha256,
                actual
            );
        }
        let payload_schema = self
            .payload
            .get("schema_version")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                anyhow::anyhow!("preparation receipt payload must contain schema_version")
            })?;
        if payload_schema == "closed_loop_preparation_receipt.v1" {
            let step_id = self.payload["plan"]["source"]["step_id"].as_str()
                .context("inspection preparation accepted step is missing")?;
            validate_closed_loop_preparation_payload_identity(
                &self.payload, &self.run_id, step_id,
                &self.preparation_id, &self.plan_fingerprint,
            )?;
        } else if payload_schema == "retained_current_preparation_receipt.v1" {
            let step_id = self.payload["plan"]["source"]["step_id"].as_str()
                .context("retained-current preparation accepted step is missing")?;
            validate_retained_current_preparation_payload_identity(
                &self.payload, &self.run_id, step_id,
                &self.preparation_id, &self.plan_fingerprint,
            )?;
        } else if payload_schema == "retained_asset_field_preparation_receipt.v1" {
            let step_id = self.payload["plan"]["source"]["step_id"].as_str()
                .context("retained-asset field preparation accepted step is missing")?;
            validate_retained_asset_field_preparation_payload_identity(
                &self.payload, &self.run_id, step_id, &self.preparation_id, &self.plan_fingerprint,
            )?;
        } else if payload_schema != FMS_PREPARATION_RECEIPT_SCHEMA {
            bail!("preparation receipt payload has unsupported schema `{payload_schema}`");
        }
        let payload_preparation_id = self
            .payload
            .get("preparation_id")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                anyhow::anyhow!("preparation receipt payload must contain preparation_id")
            })?;
        if payload_preparation_id != self.preparation_id {
            bail!("preparation receipt payload preparation_id does not match its envelope");
        }
        let payload_plan_fingerprint = self
            .payload
            .get("plan_fingerprint")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                anyhow::anyhow!("preparation receipt payload must contain plan_fingerprint")
            })?;
        if payload_plan_fingerprint != self.plan_fingerprint {
            bail!("preparation receipt payload plan_fingerprint does not match its envelope");
        }
        Ok(())
    }

    /// Compare the immutable publication identity and payload while ignoring
    /// the publication timestamp assigned by each retry attempt.
    ///
    /// A retried materialization request creates a fresh envelope timestamp,
    /// but it is still the same accepted preparation when every durable
    /// identity and payload field matches. The timestamp is observational
    /// metadata and must not turn an otherwise idempotent replay into an
    /// immutable-replacement conflict.
    pub fn same_immutable_payload(&self, other: &Self) -> bool {
        self.schema_version == other.schema_version
            && self.preparation_id == other.preparation_id
            && self.run_id == other.run_id
            && self.plan_fingerprint == other.plan_fingerprint
            && self.payload_sha256 == other.payload_sha256
            && self.payload == other.payload
    }
}

/// Stable task identity derived from an accepted run and its study step.
/// The step id is logical data and is never interpolated into a store path.
pub fn task_id_for_study_step(run_id: &str, step_id: &str) -> Result<String> {
    crate::repository_path::validate_store_id(run_id).context("invalid task run_id")?;
    validate_study_step_id(step_id)?;
    Ok(format!(
        "task-{}",
        crate::hex_sha256(format!("{run_id}\0{step_id}").as_bytes())
    ))
}

/// Observation-only fields of one task's prepared initial state (ADR 0071),
/// evaluated by the preparer under its preparation lease and stored one per
/// task. It never changes the preparation receipt or the task lifecycle; the
/// field payloads are immutable CAS objects listed in the outcome.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsTaskPreparedObservation {
    pub schema_version: String,
    pub run_id: String,
    pub task_id: String,
    pub step_id: String,
    pub preparation_id: String,
    /// Canonical `sha256:<hex>` fingerprint of the evaluated preparation plan.
    pub plan_fingerprint: String,
    /// Bare SHA-256 of the prepared magnetization as little-endian f64 values.
    pub magnetization_values_sha256: String,
    /// Lane the evaluator ran on, e.g. `fem_cpu`.
    pub evaluation_lane: String,
    /// Lane the task requests for solving, e.g. `fem_gpu`.
    pub requested_lane: String,
    pub outcome: FmsTaskPreparedObservationOutcome,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum FmsTaskPreparedObservationOutcome {
    /// `bundle_object_ref` describes the fields; `object_refs` lists every
    /// CAS object the bundle needs, including the bundle itself.
    Published {
        bundle_object_ref: String,
        object_refs: Vec<String>,
    },
    Unavailable {
        reason: String,
    },
}

impl FmsTaskPreparedObservation {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        run_id: impl Into<String>,
        step_id: impl Into<String>,
        preparation_id: impl Into<String>,
        plan_fingerprint: impl Into<String>,
        magnetization_values_sha256: impl Into<String>,
        evaluation_lane: impl Into<String>,
        requested_lane: impl Into<String>,
        outcome: FmsTaskPreparedObservationOutcome,
    ) -> Result<Self> {
        let run_id = run_id.into();
        let step_id = step_id.into();
        let record = Self {
            schema_version: FMS_TASK_PREPARED_OBSERVATION_SCHEMA.into(),
            task_id: task_id_for_study_step(&run_id, &step_id)?,
            run_id,
            step_id,
            preparation_id: preparation_id.into(),
            plan_fingerprint: plan_fingerprint.into(),
            magnetization_values_sha256: magnetization_values_sha256.into(),
            evaluation_lane: evaluation_lane.into(),
            requested_lane: requested_lane.into(),
            outcome,
            created_at: Utc::now(),
        };
        record.validate()?;
        Ok(record)
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_TASK_PREPARED_OBSERVATION_SCHEMA {
            bail!(
                "unsupported task prepared observation schema `{}`",
                self.schema_version
            );
        }
        crate::repository_path::validate_store_id(&self.run_id)
            .context("invalid task prepared observation run_id")?;
        validate_study_step_id(&self.step_id)?;
        if task_id_for_study_step(&self.run_id, &self.step_id)? != self.task_id {
            bail!("task prepared observation identity does not match run_id and step_id");
        }
        if self.preparation_id != format!("prep-{}", self.task_id) {
            bail!("task prepared observation preparation_id is not the task's preparation");
        }
        validate_prefixed_sha256(&self.plan_fingerprint, "plan_fingerprint")?;
        validate_sha256(&self.magnetization_values_sha256, "magnetization_values_sha256")?;
        for (lane, field) in [
            (self.evaluation_lane.as_str(), "evaluation_lane"),
            (self.requested_lane.as_str(), "requested_lane"),
        ] {
            if !matches!(lane, "fdm_cpu" | "fdm_gpu" | "fem_cpu" | "fem_gpu") {
                bail!("task prepared observation {field} `{lane}` is not a known lane");
            }
        }
        match &self.outcome {
            FmsTaskPreparedObservationOutcome::Published {
                bundle_object_ref,
                object_refs,
            } => {
                if object_refs.is_empty() || object_refs.len() > MAX_PREPARED_OBSERVATION_OBJECTS {
                    bail!("task prepared observation must reference a bounded, non-empty object set");
                }
                let mut seen = BTreeSet::new();
                for object_ref in object_refs {
                    validate_sha256(object_ref, "object_refs")?;
                    if !seen.insert(object_ref.as_str()) {
                        bail!("task prepared observation repeats an object reference");
                    }
                }
                if !seen.contains(bundle_object_ref.as_str()) {
                    bail!("task prepared observation bundle is not among its object references");
                }
            }
            FmsTaskPreparedObservationOutcome::Unavailable { reason } => {
                if reason.trim().is_empty() || reason.len() > MAX_PREPARED_OBSERVATION_REASON_BYTES {
                    bail!("task prepared observation reason must be non-empty and bounded");
                }
            }
        }
        Ok(())
    }

    pub fn relative_path(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "runs/{}/task_prepared_observations/{}.json",
            self.run_id, self.task_id
        ))
    }

    /// CAS objects that must stay reachable while this record exists.
    pub fn object_refs(&self) -> &[String] {
        match &self.outcome {
            FmsTaskPreparedObservationOutcome::Published { object_refs, .. } => object_refs,
            FmsTaskPreparedObservationOutcome::Unavailable { .. } => &[],
        }
    }

    /// Records are immutable; only the creation time may differ on replay.
    pub fn same_immutable_payload(&self, other: &Self) -> bool {
        let mut left = self.clone();
        left.created_at = other.created_at;
        &left == other
    }
}

/// Immutable accepted-run preparation receipt, stored one per task.
///
/// `payload` is the complete application receipt. The session layer verifies
/// its digest and the repeated run/step/source identity before publication;
/// application and runtime-control remain responsible for validating the
/// full preparation plan and certificates against the accepted ProblemIR.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsTaskPreparationReceipt {
    pub schema_version: String,
    pub run_id: String,
    pub task_id: String,
    pub step_id: String,
    pub input_fingerprint: String,
    pub preparation_id: String,
    /// Canonical `sha256:<hex>` fingerprint of the embedded preparation plan.
    pub plan_fingerprint: String,
    /// Bare lowercase SHA-256 of `payload` canonical JSON bytes.
    pub payload_sha256: String,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
}

impl FmsTaskPreparationReceipt {
    pub fn new(
        run_id: impl Into<String>,
        step_id: impl Into<String>,
        input_fingerprint: impl Into<String>,
        preparation_id: impl Into<String>,
        plan_fingerprint: impl Into<String>,
        payload: Value,
    ) -> Result<Self> {
        let run_id = run_id.into();
        let step_id = step_id.into();
        let receipt = Self {
            task_id: task_id_for_study_step(&run_id, &step_id)?,
            run_id,
            step_id,
            input_fingerprint: input_fingerprint.into(),
            preparation_id: preparation_id.into(),
            plan_fingerprint: plan_fingerprint.into(),
            payload_sha256: canonical_json_sha256(&payload),
            payload,
            schema_version: FMS_TASK_PREPARATION_RECEIPT_SCHEMA.into(),
            created_at: Utc::now(),
        };
        receipt.validate()?;
        Ok(receipt)
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_TASK_PREPARATION_RECEIPT_SCHEMA {
            bail!(
                "unsupported task preparation receipt schema `{}`",
                self.schema_version
            );
        }
        crate::repository_path::validate_store_id(&self.run_id)
            .context("invalid task preparation receipt run_id")?;
        crate::repository_path::validate_store_id(&self.task_id)
            .context("invalid task preparation receipt task_id")?;
        validate_study_step_id(&self.step_id)?;
        if task_id_for_study_step(&self.run_id, &self.step_id)? != self.task_id {
            bail!("task preparation receipt identity does not match run_id and step_id");
        }
        crate::repository_path::validate_store_id(&self.preparation_id)
            .context("invalid task preparation receipt preparation_id")?;
        if self.preparation_id != format!("prep-{}", self.task_id) {
            bail!("task preparation receipt preparation_id is not deterministic for its task");
        }
        for (value, field) in [(self.input_fingerprint.as_str(), "input_fingerprint")] {
            validate_sha256(value, field)?;
        }
        validate_prefixed_sha256(&self.plan_fingerprint, "plan_fingerprint")?;
        if self.payload.is_null() {
            bail!("task preparation receipt payload must not be null");
        }
        validate_sha256(&self.payload_sha256, "payload_sha256")?;
        let actual = canonical_json_sha256(&self.payload);
        if actual != self.payload_sha256 {
            bail!(
                "task preparation receipt payload digest mismatch: expected {}, got {}",
                self.payload_sha256,
                actual
            );
        }
        self.validate_payload_identity()?;
        Ok(())
    }

    fn validate_payload_identity(&self) -> Result<()> {
        let payload = &self.payload;
        if payload["schema_version"] == "closed_loop_preparation_receipt.v1" {
            return self.validate_closed_loop_payload_identity();
        }
        if payload["schema_version"] == "retained_current_preparation_receipt.v1" {
            return validate_retained_current_preparation_payload_identity(
                payload, &self.run_id, &self.step_id,
                &self.preparation_id, &self.plan_fingerprint,
            );
        }
        if payload["schema_version"] == "retained_asset_field_preparation_receipt.v1" {
            return validate_retained_asset_field_preparation_payload_identity(
                payload, &self.run_id, &self.step_id, &self.preparation_id, &self.plan_fingerprint,
            );
        }
        if payload["schema_version"] != FMS_PREPARATION_RECEIPT_SCHEMA
            || payload["preparation_id"].as_str() != Some(self.preparation_id.as_str())
            || payload["plan_fingerprint"].as_str() != Some(self.plan_fingerprint.as_str())
        {
            bail!("task preparation receipt payload identity does not match its envelope");
        }
        let plan = payload
            .get("plan")
            .and_then(Value::as_object)
            .context("task preparation receipt payload must contain a plan object")?;
        if plan.get("schema_version").and_then(Value::as_str) != Some("preparation_plan.v2")
            || plan.contains_key("scene_revision")
        {
            bail!("task preparation receipt must contain an accepted-run v2 plan");
        }
        let source = plan
            .get("source")
            .and_then(Value::as_object)
            .context("accepted-run preparation plan source is missing")?;
        let accepted_source = payload
            .get("accepted_run_source")
            .and_then(Value::as_object)
            .context("accepted-run preparation receipt source is missing")?;
        let problem_fingerprint = plan
            .get("problem_fingerprint")
            .and_then(Value::as_str)
            .context("accepted-run preparation plan ProblemIR fingerprint is missing")?;
        for value in [
            source
                .get("specification_fingerprint")
                .and_then(Value::as_str)
                .context("accepted-run plan specification fingerprint is missing")?,
            accepted_source
                .get("specification_fingerprint")
                .and_then(Value::as_str)
                .context("accepted-run receipt specification fingerprint is missing")?,
            problem_fingerprint,
            accepted_source
                .get("problem_fingerprint")
                .and_then(Value::as_str)
                .context("accepted-run receipt ProblemIR fingerprint is missing")?,
        ] {
            validate_prefixed_sha256(value, "accepted-run preparation fingerprint")?;
        }
        if source.get("kind").and_then(Value::as_str) != Some("accepted_run_step")
            || source.get("run_id").and_then(Value::as_str) != Some(self.run_id.as_str())
            || source.get("step_id").and_then(Value::as_str) != Some(self.step_id.as_str())
            || accepted_source
                .get("schema_version")
                .and_then(Value::as_str)
                != Some("accepted_run_preparation_source.v1")
            || accepted_source.get("run_id").and_then(Value::as_str) != Some(self.run_id.as_str())
            || accepted_source.get("step_id").and_then(Value::as_str) != Some(self.step_id.as_str())
            || source.get("specification_fingerprint")
                != accepted_source.get("specification_fingerprint")
            || Some(problem_fingerprint)
                != accepted_source
                    .get("problem_fingerprint")
                    .and_then(Value::as_str)
        {
            bail!("task preparation receipt source identity does not match its envelope");
        }
        Ok(())
    }

    fn validate_closed_loop_payload_identity(&self) -> Result<()> {
        validate_closed_loop_preparation_payload_identity(
            &self.payload, &self.run_id, &self.step_id,
            &self.preparation_id, &self.plan_fingerprint,
        )
    }

    pub fn relative_path(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "runs/{}/task_preparation_receipts/{}.json",
            self.run_id, self.task_id
        ))
    }

    pub fn validate_for_catalog(&self, catalog: &FmsRunCatalog) -> Result<()> {
        self.validate()?;
        catalog.validate()?;
        if catalog.run_id != self.run_id {
            bail!("task preparation receipt run_id does not match run catalog");
        }
        let task = catalog
            .tasks
            .iter()
            .find(|task| task.task_id == self.task_id)
            .context("task preparation receipt task is missing from the run catalog")?;
        if task.input_fingerprint != self.input_fingerprint {
            bail!("task preparation receipt input fingerprint does not match run catalog");
        }
        Ok(())
    }

    pub fn validate_for_run_intent(&self, intent: &FmsRunIntent) -> Result<()> {
        self.validate()?;
        intent.validate()?;
        if intent.run_id != self.run_id {
            bail!("task preparation receipt run_id does not match accepted run intent");
        }
        if intent.specification.get("run_id").and_then(Value::as_str) != Some(self.run_id.as_str())
        {
            bail!("accepted RunSpec run_id does not match task preparation receipt");
        }
        let expected = format!("sha256:{}", canonical_json_sha256(&intent.specification));
        let source = if matches!(self.payload["schema_version"].as_str(),
            Some("closed_loop_preparation_receipt.v1" | "retained_current_preparation_receipt.v1" | "retained_asset_field_preparation_receipt.v1")) {
            &self.payload["plan"]["source"]
        } else { &self.payload["accepted_run_source"] };
        let actual = source["specification_fingerprint"]
            .as_str()
            .context("accepted run specification fingerprint is missing")?;
        if actual != expected {
            bail!("task preparation receipt does not match accepted RunSpec fingerprint");
        }
        if matches!(self.payload["schema_version"].as_str(),
            Some("retained_current_preparation_receipt.v1" | "retained_asset_field_preparation_receipt.v1")) {
            let project_id = intent.specification.pointer("/snapshot/project_id")
                .and_then(Value::as_str).context("retained-current accepted project is missing")?;
            if self.payload.pointer("/plan/parent/owner/project_id").and_then(Value::as_str)
                != Some(project_id) {
                bail!("retained-current preparation parent belongs to another accepted project");
            }
        }
        if self.payload["schema_version"] == "retained_asset_field_preparation_receipt.v1" {
            let reference: fullmag_ir::AntennaSourcePreparationAssetRefIR = serde_json::from_value(
                self.payload["plan"]["preparation_asset"].clone())?;
            let assets = intent.specification["immutable_assets"].as_array()
                .context("retained-asset field immutable RunSpec assets absent")?;
            if assets.iter().filter(|asset| asset["asset_id"].as_str() == Some(reference.asset_id.as_str())
                && asset["content_sha256"].as_str() == Some(reference.content_sha256.as_str())).count() != 1
                || intent.asset_object_refs.get(&reference.asset_id) != Some(&reference.content_sha256) {
                bail!("retained-asset field source asset differs from accepted immutable closure");
            }
        }
        Ok(())
    }

    pub fn same_immutable_payload(&self, other: &Self) -> bool {
        self.schema_version == other.schema_version
            && self.run_id == other.run_id
            && self.task_id == other.task_id
            && self.step_id == other.step_id
            && self.input_fingerprint == other.input_fingerprint
            && self.preparation_id == other.preparation_id
            && self.plan_fingerprint == other.plan_fingerprint
            && self.payload_sha256 == other.payload_sha256
            && self.payload == other.payload
    }
}

fn validate_closed_loop_preparation_payload_identity(
    payload: &Value,
    run_id: &str,
    step_id: &str,
    preparation_id: &str,
    plan_fingerprint: &str,
) -> Result<()> {
    validate_study_step_id(step_id)?;
    let task_id = task_id_for_study_step(run_id, step_id)?;
    if preparation_id != format!("prep-{task_id}") {
        bail!("inspection preparation does not belong to the canonical accepted task");
    }
    let payload = payload.as_object().context("inspection preparation is not an object")?;
    let keys: std::collections::BTreeSet<_> = payload.keys().map(String::as_str).collect();
    if keys != ["schema_version", "preparation_id", "plan_fingerprint", "plan", "native"].into_iter().collect()
        || payload["preparation_id"].as_str() != Some(preparation_id)
        || payload["plan_fingerprint"].as_str() != Some(plan_fingerprint) {
        bail!("inspection preparation payload identity differs from envelope");
    }
    let plan = payload["plan"].as_object().context("inspection preparation plan is missing")?;
    let source = plan.get("source").and_then(Value::as_object).context("inspection preparation accepted source is missing")?;
    if plan.get("schema_version").and_then(Value::as_str) != Some("closed_loop_preparation_plan.v1")
        || source.get("schema_version").and_then(Value::as_str) != Some("accepted_run_preparation_source.v1")
        || source.get("run_id").and_then(Value::as_str) != Some(run_id)
        || source.get("step_id").and_then(Value::as_str) != Some(step_id)
        || source.get("problem_fingerprint") != plan.get("problem_fingerprint")
        || format!("sha256:{}", canonical_json_sha256(&payload["plan"])) != plan_fingerprint {
        bail!("inspection preparation source differs from its envelope");
    }
    for field in ["problem_fingerprint", "carrier_fingerprint", "operation_fingerprint", "source_mesh_fingerprint"] {
        validate_prefixed_sha256(plan.get(field).and_then(Value::as_str).context("inspection preparation digest missing")?, "inspection preparation fingerprint")?;
    }
    validate_prefixed_sha256(source.get("specification_fingerprint").and_then(Value::as_str).context("inspection accepted RunSpec digest missing")?, "inspection RunSpec fingerprint")?;
    Ok(())
}

// Envelope identity only. Application validates the complete typed plan against
// ProblemIR and the authenticated historical parent; these pins do not grant authority.
fn validate_retained_current_preparation_payload_identity(
    payload: &Value,
    run_id: &str,
    step_id: &str,
    preparation_id: &str,
    plan_fingerprint: &str,
) -> Result<()> {
    fn object<'a>(value: &'a Value, fields: &[&str]) -> Result<&'a serde_json::Map<String, Value>> {
        let object = value.as_object().context("retained-current preparation object is missing")?;
        if object.len() != fields.len() || fields.iter().any(|field| !object.contains_key(*field)) {
            bail!("retained-current preparation object has unexpected or missing fields");
        }
        Ok(object)
    }
    fn identifier(value: &Value) -> Result<&str> {
        let value = value.as_str().context("retained-current preparation identifier is missing")?;
        if value.is_empty() || value.len() > 4096 || value.trim() != value
            || value.chars().any(char::is_control) {
            bail!("retained-current preparation identifier is invalid");
        }
        Ok(value)
    }
    fn cas_pin(value: &Value) -> Result<()> {
        let pin = object(value, &["object_ref", "byte_count"])?;
        validate_sha256(pin["object_ref"].as_str().context("retained-current CAS digest is missing")?, "retained-current CAS digest")?;
        if pin["byte_count"].as_u64().unwrap_or(0) == 0 {
            bail!("retained-current CAS byte count must be positive");
        }
        Ok(())
    }

    validate_study_step_id(step_id)?;
    if preparation_id != format!("prep-{}", task_id_for_study_step(run_id, step_id)?) {
        bail!("retained-current preparation does not belong to the canonical accepted task");
    }
    let receipt = object(payload, &["schema_version", "preparation_id", "plan_fingerprint", "plan"])?;
    if receipt["schema_version"] != "retained_current_preparation_receipt.v1"
        || receipt["preparation_id"].as_str() != Some(preparation_id)
        || receipt["plan_fingerprint"].as_str() != Some(plan_fingerprint) {
        bail!("retained-current preparation payload identity differs from envelope");
    }
    let plan = object(&receipt["plan"], &["schema_version", "source", "problem_fingerprint",
        "carrier_fingerprint", "operation_fingerprint", "sampling_fingerprint", "stage_id",
        "port_mode_id", "output_id", "parent"])?;
    let source = object(&plan["source"], &["schema_version", "run_id", "step_id",
        "problem_fingerprint", "specification_fingerprint"])?;
    if plan["schema_version"] != "retained_current_preparation_plan.v1"
        || source["schema_version"] != "accepted_run_preparation_source.v1"
        || source["run_id"].as_str() != Some(run_id)
        || source["step_id"].as_str() != Some(step_id)
        || source["problem_fingerprint"] != plan["problem_fingerprint"]
        || format!("sha256:{}", canonical_json_sha256(&receipt["plan"])) != plan_fingerprint {
        bail!("retained-current preparation source differs from its envelope");
    }
    for field in ["problem_fingerprint", "carrier_fingerprint", "operation_fingerprint", "sampling_fingerprint"] {
        validate_prefixed_sha256(plan[field].as_str().context("retained-current preparation digest missing")?, "retained-current preparation fingerprint")?;
    }
    validate_prefixed_sha256(source["specification_fingerprint"].as_str().context("retained-current accepted RunSpec digest missing")?, "retained-current RunSpec fingerprint")?;
    for field in ["stage_id", "port_mode_id", "output_id"] { identifier(&plan[field])?; }
    let parent = object(&plan["parent"], &["owner", "source", "evidence_capsule"])?;
    let owner = object(&parent["owner"], &["project_id", "run_id", "study_step_id", "native_stage_id",
        "task_id", "attempt_id", "ownership_epoch", "artifact_id", "package", "package_codec_id",
        "package_codec_version", "manifest_schema", "output_manifest_artifact_id", "output_manifest"])?;
    for field in ["project_id", "run_id", "study_step_id", "native_stage_id", "task_id", "attempt_id", "artifact_id", "output_manifest_artifact_id"] {
        identifier(&owner[field])?;
    }
    // The parent's run is historical and intentionally independent of the new run.
    let epoch = owner["ownership_epoch"].as_str().context("retained-current parent epoch missing")?;
    if !epoch.parse::<u64>().ok().is_some_and(|value| value > 0 && value.to_string() == epoch)
        || owner["package_codec_id"] != "fullmag.antenna.closed_loop_bundle"
        || owner["package_codec_version"] != "v1"
        || owner["manifest_schema"] != "antenna_field_solution.v2" {
        bail!("retained-current preparation parent identity is invalid");
    }
    for pin in [&owner["package"], &owner["output_manifest"], &parent["evidence_capsule"]] { cas_pin(pin)?; }
    let current = object(&parent["source"], &["prepared_execution_digest", "accepted_charge_field_digest",
        "accepted_source_state_digest", "view_identity_digest", "current_balance_certificate_digest"])?;
    for digest in current.values() {
        validate_prefixed_sha256(digest.as_str().context("retained-current source digest missing")?, "retained-current source digest")?;
    }
    Ok(())
}

fn validate_retained_asset_field_preparation_payload_identity(
    payload: &Value,
    run_id: &str,
    step_id: &str,
    preparation_id: &str,
    plan_fingerprint: &str,
) -> Result<()> {
    fn object<'a>(value: &'a Value, fields: &[&str]) -> Result<&'a serde_json::Map<String, Value>> {
        let object = value.as_object().context("retained-asset field preparation object is missing")?;
        if object.len() != fields.len() || fields.iter().any(|field| !object.contains_key(*field)) {
            bail!("retained-asset field preparation object has unexpected or missing fields");
        }
        Ok(object)
    }
    fn identifier(value: &Value) -> Result<&str> {
        let value = value.as_str().context("retained-asset field preparation identifier is missing")?;
        if value.is_empty() || value.len() > 4096 || value.trim() != value
            || value.chars().any(char::is_control) {
            bail!("retained-asset field preparation identifier is invalid");
        }
        Ok(value)
    }
    fn cas_pin(value: &Value) -> Result<()> {
        let pin = object(value, &["object_ref", "byte_count"])?;
        validate_sha256(pin["object_ref"].as_str().context("retained-asset field CAS digest is missing")?, "retained-asset field CAS digest")?;
        if pin["byte_count"].as_u64().unwrap_or(0) == 0 {
            bail!("retained-asset field CAS byte count must be positive");
        }
        Ok(())
    }

    validate_study_step_id(step_id)?;
    if preparation_id != format!("prep-{}", task_id_for_study_step(run_id, step_id)?) {
        bail!("retained-asset field preparation does not belong to the canonical accepted task");
    }
    let receipt = object(payload, &["schema_version", "preparation_id", "plan_fingerprint", "plan"])?;
    if receipt["schema_version"] != "retained_asset_field_preparation_receipt.v1"
        || receipt["preparation_id"].as_str() != Some(preparation_id)
        || receipt["plan_fingerprint"].as_str() != Some(plan_fingerprint) {
        bail!("retained-asset field preparation payload identity differs from envelope");
    }
    let plan = object(&receipt["plan"], &["schema_version", "source", "problem_fingerprint",
        "carrier_fingerprint", "operation_fingerprint", "sampling_fingerprint", "stage_id",
        "port_mode_id", "output_id", "parent", "preparation_asset", "source_preparation"])?;
    let asset: fullmag_ir::AntennaSourcePreparationAssetRefIR = serde_json::from_value(plan["preparation_asset"].clone())?;
    let pins: fullmag_ir::AntennaSourcePreparationReceiptPinsIR = serde_json::from_value(plan["source_preparation"].clone())?;
    let errors = asset.validation_errors("preparation_asset").into_iter()
        .chain(pins.validation_errors("source_preparation")).collect::<Vec<_>>();
    if !errors.is_empty() { bail!("invalid retained-asset field preparation pins: {}", errors.join("; ")); }
    let source = object(&plan["source"], &["schema_version", "run_id", "step_id",
        "problem_fingerprint", "specification_fingerprint"])?;
    if plan["schema_version"] != "retained_asset_field_preparation_plan.v1"
        || source["schema_version"] != "accepted_run_preparation_source.v1"
        || source["run_id"].as_str() != Some(run_id)
        || source["step_id"].as_str() != Some(step_id)
        || source["problem_fingerprint"] != plan["problem_fingerprint"]
        || format!("sha256:{}", canonical_json_sha256(&receipt["plan"])) != plan_fingerprint {
        bail!("retained-asset field preparation source differs from its envelope");
    }
    for field in ["problem_fingerprint", "carrier_fingerprint", "operation_fingerprint", "sampling_fingerprint"] {
        validate_prefixed_sha256(plan[field].as_str().context("retained-asset field preparation digest missing")?, "retained-asset field preparation fingerprint")?;
    }
    validate_prefixed_sha256(source["specification_fingerprint"].as_str().context("retained-asset field accepted RunSpec digest missing")?, "retained-asset field RunSpec fingerprint")?;
    for field in ["stage_id", "port_mode_id", "output_id"] { identifier(&plan[field])?; }
    let parent = object(&plan["parent"], &["owner", "source", "evidence_capsule"])?;
    let owner = object(&parent["owner"], &["project_id", "run_id", "study_step_id", "native_stage_id",
        "task_id", "attempt_id", "ownership_epoch", "artifact_id", "package", "package_codec_id",
        "package_codec_version", "manifest_schema", "output_manifest_artifact_id", "output_manifest"])?;
    for field in ["project_id", "run_id", "study_step_id", "native_stage_id", "task_id", "attempt_id", "artifact_id", "output_manifest_artifact_id"] {
        identifier(&owner[field])?;
    }
    if pins.run_id != identifier(&owner["run_id"])? || pins.task_id != identifier(&owner["task_id"])?
        || pins.step_id != identifier(&owner["study_step_id"])? {
        bail!("retained-asset field receipt projection differs from its historical parent");
    }
    // The parent's run is historical and intentionally independent of the new run.
    let epoch = owner["ownership_epoch"].as_str().context("retained-asset field parent epoch missing")?;
    if !epoch.parse::<u64>().ok().is_some_and(|value| value > 0 && value.to_string() == epoch)
        || owner["package_codec_id"] != "fullmag.antenna.closed_loop_bundle"
        || owner["package_codec_version"] != "v1"
        || owner["manifest_schema"] != "antenna_field_solution.v2" {
        bail!("retained-asset field preparation parent identity is invalid");
    }
    for pin in [&owner["package"], &owner["output_manifest"], &parent["evidence_capsule"]] { cas_pin(pin)?; }
    let current = object(&parent["source"], &["prepared_execution_digest", "accepted_charge_field_digest",
        "accepted_source_state_digest", "view_identity_digest", "current_balance_certificate_digest"])?;
    for digest in current.values() {
        validate_prefixed_sha256(digest.as_str().context("retained-asset field source digest missing")?, "retained-asset field source digest")?;
    }
    Ok(())
}

/// Immutable pointer proving that the live accepted projection selected one
/// study-stage preparation. The task receipt remains the authoritative
/// payload; this record stores the exact task/plan identity needed to recover
/// the selected stage after an API restart without replacing the run-level
/// live preparation anchor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsAcceptedStagePreparationReceipt {
    pub schema_version: String,
    pub run_id: String,
    pub step_id: String,
    pub task_id: String,
    pub input_fingerprint: String,
    pub preparation_id: String,
    pub plan_fingerprint: String,
    pub task_receipt_payload_sha256: String,
}

pub const FMS_ACCEPTED_STAGE_PREPARATION_RECEIPT_SCHEMA: &str =
    "accepted_stage_preparation_receipt.v1";

impl FmsAcceptedStagePreparationReceipt {
    pub fn from_task_receipt(receipt: &FmsTaskPreparationReceipt) -> Result<Self> {
        receipt.validate()?;
        let stage = Self {
            schema_version: FMS_ACCEPTED_STAGE_PREPARATION_RECEIPT_SCHEMA.into(),
            run_id: receipt.run_id.clone(),
            step_id: receipt.step_id.clone(),
            task_id: receipt.task_id.clone(),
            input_fingerprint: receipt.input_fingerprint.clone(),
            preparation_id: receipt.preparation_id.clone(),
            plan_fingerprint: receipt.plan_fingerprint.clone(),
            task_receipt_payload_sha256: receipt.payload_sha256.clone(),
        };
        stage.validate()?;
        Ok(stage)
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_ACCEPTED_STAGE_PREPARATION_RECEIPT_SCHEMA {
            bail!(
                "unsupported accepted stage preparation receipt schema `{}`",
                self.schema_version
            );
        }
        crate::repository_path::validate_store_id(&self.run_id)
            .context("invalid accepted stage receipt run_id")?;
        validate_study_step_id(&self.step_id)?;
        crate::repository_path::validate_store_id(&self.task_id)
            .context("invalid accepted stage receipt task_id")?;
        validate_sha256(
            &self.input_fingerprint,
            "accepted stage receipt input_fingerprint",
        )?;
        crate::repository_path::validate_store_id(&self.preparation_id)
            .context("invalid accepted stage receipt preparation_id")?;
        validate_prefixed_sha256(
            &self.plan_fingerprint,
            "accepted stage receipt plan_fingerprint",
        )?;
        validate_sha256(
            &self.task_receipt_payload_sha256,
            "accepted stage receipt task_receipt_payload_sha256",
        )?;
        let expected_task_id = task_id_for_study_step(&self.run_id, &self.step_id)?;
        if self.task_id != expected_task_id {
            bail!("accepted stage receipt task_id does not match run_id and step_id");
        }
        if self.preparation_id != format!("prep-{}", self.task_id) {
            bail!("accepted stage receipt preparation_id is not deterministic for its task");
        }
        Ok(())
    }

    pub fn relative_path(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "runs/{}/accepted_stage_preparation_receipts/{}.json",
            self.run_id, self.task_id
        ))
    }

    pub fn matches_task_receipt(&self, receipt: &FmsTaskPreparationReceipt) -> bool {
        self.run_id == receipt.run_id
            && self.step_id == receipt.step_id
            && self.task_id == receipt.task_id
            && self.input_fingerprint == receipt.input_fingerprint
            && self.preparation_id == receipt.preparation_id
            && self.plan_fingerprint == receipt.plan_fingerprint
            && self.task_receipt_payload_sha256 == receipt.payload_sha256
    }

    pub fn same_immutable_payload(&self, other: &Self) -> bool {
        self.schema_version == other.schema_version
            && self.run_id == other.run_id
            && self.step_id == other.step_id
            && self.task_id == other.task_id
            && self.input_fingerprint == other.input_fingerprint
            && self.preparation_id == other.preparation_id
            && self.plan_fingerprint == other.plan_fingerprint
            && self.task_receipt_payload_sha256 == other.task_receipt_payload_sha256
    }
}

pub(crate) fn validate_study_step_id(value: &str) -> Result<()> {
    if value.trim().is_empty()
        || value.len() > 256
        || value
            .chars()
            .any(|character| character.is_control() || matches!(character, '/' | '\\'))
    {
        bail!("invalid portable study step identifier");
    }
    Ok(())
}

/// Result of publishing a preparation receipt.  Replays are accepted only
/// when the complete immutable payload is byte-for-byte equivalent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparationReceiptCommitDisposition {
    Accepted,
    Replayed,
}

/// Schema version for the minimal durable task catalog.
pub const FMS_RUN_CATALOG_SCHEMA: &str = "run_catalog.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmsTaskLifecycle {
    Accepted,
    Queued,
    Preparing,
    Running,
    Stopping,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum FmsTaskReadiness {
    Ready,
    Blocked { reason: String },
}

pub const FMS_TASK_AWAITING_PREPARATION_REASON: &str = "accepted_task_awaiting_preparation";
pub const FMS_TASK_AWAITING_DEPENDENCY_RESOLUTION_REASON: &str =
    "awaiting dependency resolution and runtime admission";

impl Default for FmsTaskReadiness {
    fn default() -> Self {
        Self::Ready
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmsObservationState {
    Live,
    Stale,
    Disconnected,
    Reconciling,
}

/// Last journal sequence projected for one task attempt and ownership epoch.
/// The coordinator journal remains authoritative; this watermark detects
/// missing history and permits repair when the catalog is behind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsCoordinatorWatermark {
    pub command_sequence: u64,
    pub event_sequence: u64,
}

/// Durable proof that an empty journal belongs to a newly admitted stream.
/// The initial application checkpoint is content-hashed and must have zero
/// command/event sequences; runtime-control validates its typed claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsCoordinatorGenesis {
    pub run_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub lease_token: String,
    pub lease_heartbeat_sequence: u64,
    pub checkpoint_sha256: String,
    pub checkpoint: Value,
}

impl FmsCoordinatorGenesis {
    pub fn new(
        run_id: impl Into<String>,
        task_id: impl Into<String>,
        attempt_id: impl Into<String>,
        ownership_epoch: u64,
        lease_token: impl Into<String>,
        lease_heartbeat_sequence: u64,
        checkpoint: Value,
    ) -> Result<Self> {
        let genesis = Self {
            run_id: run_id.into(),
            task_id: task_id.into(),
            attempt_id: attempt_id.into(),
            ownership_epoch,
            lease_token: lease_token.into(),
            lease_heartbeat_sequence,
            checkpoint_sha256: canonical_json_sha256(&checkpoint),
            checkpoint,
        };
        genesis.validate_payload()?;
        Ok(genesis)
    }

    fn validate_payload(&self) -> Result<()> {
        crate::repository_path::validate_store_id(&self.run_id)?;
        crate::repository_path::validate_store_id(&self.task_id)?;
        crate::repository_path::validate_store_id(&self.attempt_id)?;
        crate::repository_path::validate_store_id(&self.lease_token)?;
        if self.ownership_epoch == 0 {
            bail!("coordinator genesis ownership_epoch must be greater than zero");
        }
        validate_sha256(
            &self.checkpoint_sha256,
            "coordinator genesis checkpoint_sha256",
        )?;
        if canonical_json_sha256(&self.checkpoint) != self.checkpoint_sha256 {
            bail!("coordinator genesis checkpoint hash mismatch");
        }
        if self
            .checkpoint
            .get("schema_version")
            .and_then(Value::as_str)
            != Some("coordinator_checkpoint.v1")
        {
            bail!("unsupported coordinator genesis checkpoint schema");
        }
        if self
            .checkpoint
            .get("command_sequence")
            .and_then(Value::as_u64)
            != Some(0)
            || self
                .checkpoint
                .get("event_sequence")
                .and_then(Value::as_u64)
                != Some(0)
        {
            bail!("coordinator genesis checkpoint must have zero command/event sequences");
        }
        let claim = self
            .checkpoint
            .get("claim")
            .context("coordinator genesis checkpoint has no claim")?;
        let lease = claim
            .get("lease")
            .context("coordinator genesis claim has no lease")?;
        if claim.get("run_id").and_then(Value::as_str) != Some(self.run_id.as_str())
            || claim.get("task_id").and_then(Value::as_str) != Some(self.task_id.as_str())
            || claim.get("attempt_id").and_then(Value::as_str) != Some(self.attempt_id.as_str())
            || claim.get("ownership_epoch").and_then(Value::as_u64) != Some(self.ownership_epoch)
            || lease.get("lease_token").and_then(Value::as_str) != Some(self.lease_token.as_str())
            || lease.get("heartbeat_sequence").and_then(Value::as_u64)
                != Some(self.lease_heartbeat_sequence)
        {
            bail!("coordinator genesis metadata differs from its checkpoint claim");
        }
        let task = self
            .checkpoint
            .get("task")
            .context("coordinator genesis checkpoint has no task")?;
        if task.get("run_id").and_then(Value::as_str) != Some(self.run_id.as_str())
            || task.get("task_id").and_then(Value::as_str) != Some(self.task_id.as_str())
            || task.get("attempt_id").and_then(Value::as_str) != Some(self.attempt_id.as_str())
            || task.get("ownership_epoch").and_then(Value::as_u64) != Some(self.ownership_epoch)
        {
            bail!("coordinator genesis metadata differs from its checkpoint task");
        }
        Ok(())
    }

    pub(crate) fn validate_for_task(&self, run_id: &str, task: &FmsTaskCatalogEntry) -> Result<()> {
        self.validate_payload()?;
        if self.run_id != run_id
            || self.task_id != task.task_id
            || task.ownership_epoch != Some(self.ownership_epoch)
            || task
                .attempt_id
                .as_deref()
                .is_some_and(|attempt_id| attempt_id != self.attempt_id.as_str())
        {
            bail!("coordinator genesis does not match the task attempt/epoch");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordinatorGenesisCommitDisposition {
    Accepted,
    Replayed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsTaskCatalogEntry {
    pub task_id: String,
    pub input_fingerprint: String,
    pub lifecycle: FmsTaskLifecycle,
    #[serde(default)]
    pub readiness: FmsTaskReadiness,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<FmsObservationState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ownership_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_input_fingerprint: Option<String>,
    #[serde(default)]
    pub artifact_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator_watermark: Option<FmsCoordinatorWatermark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator_genesis: Option<FmsCoordinatorGenesis>,
}

impl FmsTaskCatalogEntry {
    pub(crate) fn validate(&self, run_id: &str) -> Result<()> {
        crate::repository_path::validate_store_id(&self.task_id)?;
        validate_sha256(&self.input_fingerprint, "input_fingerprint")?;
        match (&self.attempt_id, self.ownership_epoch) {
            (Some(attempt_id), Some(epoch)) => {
                crate::repository_path::validate_store_id(attempt_id)?;
                if epoch == 0 {
                    bail!("ownership_epoch must be greater than zero");
                }
            }
            // A retried task keeps its last ownership epoch as a monotonic
            // fence while it waits for a fresh attempt to be claimed.
            (None, Some(epoch)) => {
                if epoch == 0 {
                    bail!("ownership_epoch must be greater than zero");
                }
            }
            (None, None) => {}
            _ => bail!("attempt_id and ownership_epoch must be provided together"),
        }
        if self.coordinator_watermark.is_some() && self.ownership_epoch.is_none() {
            bail!("coordinator watermark requires a durable ownership epoch");
        }
        if let Some(genesis) = &self.coordinator_genesis {
            genesis.validate_for_task(run_id, self)?;
            if self.coordinator_watermark.is_none() {
                bail!("coordinator genesis requires a catalog watermark");
            }
        }
        if let Some(fingerprint) = &self.resolved_input_fingerprint {
            validate_sha256(fingerprint, "resolved_input_fingerprint")?;
        }
        for artifact_id in &self.artifact_ids {
            crate::repository_path::validate_store_id(artifact_id)?;
        }
        if let Some(resource_id) = &self.resource_id {
            crate::repository_path::validate_store_id(resource_id)?;
        }
        if let FmsTaskReadiness::Blocked { reason } = &self.readiness {
            if reason.trim().is_empty() {
                bail!("blocked task requires a reason");
            }
        }
        Ok(())
    }
}

/// Monotonic durable snapshot of task identity and catalog references for one
/// run.  Worker leases and output publication are separate records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsRunCatalog {
    pub schema_version: String,
    pub run_id: String,
    pub revision: u64,
    pub updated_at: DateTime<Utc>,
    pub tasks: Vec<FmsTaskCatalogEntry>,
}

impl FmsRunCatalog {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_RUN_CATALOG_SCHEMA {
            bail!("unsupported run catalog schema `{}`", self.schema_version);
        }
        crate::repository_path::validate_store_id(&self.run_id)?;
        if self.revision == 0 {
            bail!("run catalog revision must be greater than zero");
        }
        let mut task_ids = std::collections::BTreeSet::new();
        for task in &self.tasks {
            task.validate(&self.run_id)?;
            if !task_ids.insert(task.task_id.as_str()) {
                bail!("duplicate task_id `{}` in run catalog", task.task_id);
            }
        }
        Ok(())
    }
}

/// Schema version for a durable coordinator retry decision.
pub const FMS_RETRY_DECISION_SCHEMA: &str = "retry_decision.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmsRetryTrigger {
    CoordinatorRestart,
    WorkerDisconnected,
    LeaseLost,
    ResourceUnavailable,
    InvalidOutput,
    ExplicitOperatorRequest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmsRetryAction {
    Retry,
    DoNotRetry,
    AwaitReconciliation,
}

/// An immutable decision recorded after task reconciliation.
///
/// The decision is fenced to the attempt that was observed.  Recording it is
/// deliberately separate from creating the next attempt: a coordinator may
/// replay the decision after a crash, but a stale worker cannot use it to
/// publish under a later ownership epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsRetryDecision {
    pub schema_version: String,
    pub decision_id: String,
    pub run_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    /// Exact bytes selected by the operator in the immediately preceding attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_checkpoint_sha256: Option<String>,
    pub trigger: FmsRetryTrigger,
    pub action: FmsRetryAction,
    pub reason: String,
    pub created_at: DateTime<Utc>,
}

impl FmsRetryDecision {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_RETRY_DECISION_SCHEMA {
            bail!(
                "unsupported retry decision schema `{}`",
                self.schema_version
            );
        }
        for (value, field) in [
            (self.decision_id.as_str(), "decision_id"),
            (self.run_id.as_str(), "run_id"),
            (self.task_id.as_str(), "task_id"),
            (self.attempt_id.as_str(), "attempt_id"),
        ] {
            crate::repository_path::validate_store_id(value)
                .with_context(|| format!("invalid retry decision {field}"))?;
        }
        if self.ownership_epoch == 0 {
            bail!("retry decision ownership_epoch must be greater than zero");
        }
        if self.reason.trim().is_empty() {
            bail!("retry decision reason must not be empty");
        }
        if let Some(digest) = &self.resume_checkpoint_sha256 {
            if self.action != FmsRetryAction::Retry || self.trigger != FmsRetryTrigger::ExplicitOperatorRequest {
                bail!("only an explicit operator retry can select a solver checkpoint");
            }
            validate_sha256(digest, "solver checkpoint digest")?;
        }
        Ok(())
    }

    pub fn validate_for_task(&self, task: &FmsTaskCatalogEntry) -> Result<()> {
        self.validate()?;
        if task.task_id != self.task_id
            || task.attempt_id.as_deref() != Some(self.attempt_id.as_str())
            || task.ownership_epoch != Some(self.ownership_epoch)
        {
            bail!("retry decision ownership fence does not match the run catalog");
        }
        match self.action {
            FmsRetryAction::Retry => {
                if !matches!(
                    task.lifecycle,
                    FmsTaskLifecycle::Failed | FmsTaskLifecycle::Interrupted
                ) {
                    bail!("retry action requires a failed or interrupted task");
                }
            }
            FmsRetryAction::DoNotRetry => {
                if !matches!(
                    task.lifecycle,
                    FmsTaskLifecycle::Succeeded
                        | FmsTaskLifecycle::Failed
                        | FmsTaskLifecycle::Cancelled
                        | FmsTaskLifecycle::Interrupted
                ) {
                    bail!("do_not_retry requires a terminal task");
                }
            }
            FmsRetryAction::AwaitReconciliation => {}
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDecisionCommitDisposition {
    Accepted,
    Replayed,
}

/// Result of applying a durable retry decision to the run catalog.
///
/// `Replayed` means the decision was already persisted and the requested
/// catalog transition is already visible (or a newer ownership epoch has
/// superseded the observed attempt).  It is safe for a coordinator to return
/// this result after a crash between the journal write and catalog publish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDecisionApplyDisposition {
    Applied,
    Replayed,
}

/// Schema version for immutable proof that a supervised worker process exited.
pub const FMS_WORKER_PROCESS_EXIT_RECEIPT_SCHEMA: &str = "worker_process_exit_receipt.v1";

/// Durable proof that the worker process and owned process tree have ended.
///
/// The receipt is fenced to the exact task claim and lease. A wait-status
/// receipt records an observed child wait; a supervisor-loss receipt records
/// a separately hashed proof that the exact owned cgroup tree was drained.
/// Neither form treats a timeout or missing PID alone as evidence of death.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsWorkerProcessExitReceipt {
    pub schema_version: String,
    pub receipt_id: String,
    pub run_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub resource_id: String,
    pub lease_token: String,
    pub lease_heartbeat_sequence: u64,
    pub process_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_start_token: Option<String>,
    /// Omitted by legacy wait receipts; supervisor-loss recovery must supply
    /// its separately persisted process-tree drain proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub termination_evidence: Option<FmsWorkerProcessTerminationEvidence>,
    pub status_success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub stop_requested: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    pub observed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FmsWorkerProcessTerminationEvidence {
    WaitStatus,
    SupervisorLostTreeDrained { proof_sha256: String },
}

pub const FMS_WORKER_TREE_DRAIN_PROOF_SCHEMA: &str = "worker_tree_drain_proof.v1";

/// Durable identity and cgroup-v2 drain evidence for recovery after the exact
/// worker supervisor disappeared before it could publish a wait status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsWorkerTreeDrainProof {
    pub schema_version: String,
    pub store_id: String,
    pub run_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub resource_id: String,
    pub lease_token: String,
    pub lease_heartbeat_sequence: u64,
    pub owner_sha256: String,
    pub worker_identity_sha256: String,
    pub supervisor_process_id: u32,
    pub supervisor_start_token: String,
    pub worker_process_id: u32,
    pub worker_process_start_token: String,
    pub boot_id: String,
    pub pid_namespace: String,
    pub cgroup_namespace: String,
    pub mount_namespace: String,
    pub slot_device: u64,
    pub slot_inode: u64,
    pub cgroup_root_path: String,
    pub cgroup_root_device: u64,
    pub cgroup_root_inode: u64,
    pub cgroup_path: String,
    pub cgroup_device: u64,
    pub cgroup_inode: u64,
    pub stop_requested: bool,
    pub populated_zero_observed_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_removed_at: Option<DateTime<Utc>>,
}

impl FmsWorkerTreeDrainProof {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_WORKER_TREE_DRAIN_PROOF_SCHEMA {
            bail!("unsupported worker tree-drain proof schema `{}`", self.schema_version);
        }
        crate::host_resource_ledger::validate_store_identity(&self.store_id)
            .context("invalid worker tree-drain proof store_id")?;
        for (value, field) in [
            (self.run_id.as_str(), "run_id"),
            (self.task_id.as_str(), "task_id"),
            (self.attempt_id.as_str(), "attempt_id"),
            (self.resource_id.as_str(), "resource_id"),
            (self.lease_token.as_str(), "lease_token"),
        ] {
            crate::repository_path::validate_store_id(value)
                .with_context(|| format!("invalid worker tree-drain proof {field}"))?;
        }
        // The lease starts at sequence zero. Its exact value is checked against
        // the durable lease and the pre-wait identity during reconciliation.
        if self.ownership_epoch == 0
            || self.supervisor_process_id == 0
            || self.worker_process_id == 0
        {
            bail!("worker tree-drain proof identities and lease epoch must be positive");
        }
        for (value, field) in [
            (self.owner_sha256.as_str(), "owner_sha256"),
            (self.worker_identity_sha256.as_str(), "worker_identity_sha256"),
        ] {
            validate_sha256(value, field)?;
        }
        for (value, field) in [
            (self.supervisor_start_token.as_str(), "supervisor_start_token"),
            (self.worker_process_start_token.as_str(), "worker_process_start_token"),
            (self.boot_id.as_str(), "boot_id"),
            (self.pid_namespace.as_str(), "pid_namespace"),
            (self.cgroup_namespace.as_str(), "cgroup_namespace"),
            (self.mount_namespace.as_str(), "mount_namespace"),
        ] {
            if value.trim().is_empty() || value.len() > 512 {
                bail!("worker tree-drain proof {field} is invalid");
            }
        }
        let root = std::path::Path::new(&self.cgroup_root_path);
        let cgroup = std::path::Path::new(&self.cgroup_path);
        if !root.is_absolute()
            || !cgroup.is_absolute()
            || cgroup.parent() != Some(root)
            || cgroup.file_name().and_then(std::ffi::OsStr::to_str)
                .and_then(|name| name.strip_prefix("fullmag-worker-"))
                .is_none_or(|id| uuid::Uuid::parse_str(id).is_err())
        {
            bail!("worker tree-drain proof cgroup paths are not an exact owned child");
        }
        if self.cgroup_root_device == 0
            || self.cgroup_root_inode == 0
            || self.cgroup_device == 0
            || self.cgroup_inode == 0
            || self.slot_device == 0
            || self.slot_inode == 0
            || self.cgroup_removed_at.as_ref()
                .is_some_and(|removed| removed < &self.populated_zero_observed_at)
        {
            bail!("worker tree-drain proof has invalid filesystem identities or ordering");
        }
        Ok(())
    }
}

impl FmsWorkerProcessExitReceipt {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_WORKER_PROCESS_EXIT_RECEIPT_SCHEMA {
            bail!(
                "unsupported worker process exit receipt schema `{}`",
                self.schema_version
            );
        }
        for (value, field) in [
            (self.receipt_id.as_str(), "receipt_id"),
            (self.run_id.as_str(), "run_id"),
            (self.task_id.as_str(), "task_id"),
            (self.attempt_id.as_str(), "attempt_id"),
            (self.resource_id.as_str(), "resource_id"),
            (self.lease_token.as_str(), "lease_token"),
        ] {
            crate::repository_path::validate_store_id(value)
                .with_context(|| format!("invalid worker process exit receipt {field}"))?;
        }
        if self.ownership_epoch == 0 {
            bail!("worker process exit receipt ownership_epoch must be greater than zero");
        }
        if self.process_id == 0 {
            bail!("worker process exit receipt process_id must be greater than zero");
        }
        if self
            .process_start_token
            .as_deref()
            .is_some_and(|value| value.trim().is_empty() || value.len() > 256)
        {
            bail!("worker process exit receipt process_start_token is invalid");
        }
        if self.timed_out && self.stop_requested {
            bail!("worker process exit receipt cannot be both timed out and operator-stopped");
        }
        if let Some(evidence) = &self.termination_evidence {
            match evidence {
                FmsWorkerProcessTerminationEvidence::WaitStatus => {}
                FmsWorkerProcessTerminationEvidence::SupervisorLostTreeDrained {
                    proof_sha256,
                } => {
                    validate_sha256(proof_sha256, "worker tree-drain proof digest")?;
                    if self.status_success
                        || self.exit_code.is_some()
                        || self.timed_out
                        || self.process_start_token.is_none()
                    {
                        bail!("supervisor-loss tree-drain evidence requires a failed worker with unknown wait status and exact process identity");
                    }
                }
            }
        }
        if self.status_success && self.timed_out {
            bail!("a timed-out worker process exit cannot report success");
        }
        match self.failure_reason.as_deref() {
            Some(reason) if reason.trim().is_empty() || reason.len() > 4096 => {
                bail!("worker process exit receipt failure_reason is invalid")
            }
            Some(_) if self.status_success => {
                bail!("successful process exit must not carry a failure reason")
            }
            None if !self.status_success => {
                bail!("failed worker process exit requires a failure reason")
            }
            _ => {}
        }
        Ok(())
    }

    pub fn relative_path(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "runs/{}/worker_process_exit_receipts/{}.json",
            self.run_id, self.receipt_id
        ))
    }

    pub fn validate_for_task(&self, task: &FmsTaskCatalogEntry) -> Result<()> {
        self.validate()?;
        if task.task_id != self.task_id
            || task.attempt_id.as_deref() != Some(self.attempt_id.as_str())
            || task.ownership_epoch != Some(self.ownership_epoch)
            || task.resource_id.as_deref() != Some(self.resource_id.as_str())
            || !matches!(task.readiness, FmsTaskReadiness::Ready)
        {
            bail!("worker process exit receipt ownership fence does not match the run catalog");
        }
        Ok(())
    }

    pub fn validate_for_lease(&self, lease: &FmsResourceLease) -> Result<()> {
        self.validate()?;
        if lease.state != FmsResourceLeaseState::Active
            || lease.run_id != self.run_id
            || lease.task_id != self.task_id
            || lease.attempt_id != self.attempt_id
            || lease.ownership_epoch != self.ownership_epoch
            || lease.resource_id != self.resource_id
            || lease.lease_token != self.lease_token
            || lease.heartbeat_sequence != self.lease_heartbeat_sequence
        {
            bail!("worker process exit receipt ownership fence does not match the active lease");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerProcessExitReceiptCommitDisposition {
    Accepted,
    Replayed,
}

pub const FMS_PREPARATION_PROCESS_LAUNCH_SCHEMA: &str = "preparation_process_launch.v1";

/// Immutable authorization for exactly one accepted-run preparation process
/// spawn. Only the first accepted commit permits the supervisor to spawn; a
/// replay is deliberately ambiguous and must never authorize another child.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsPreparationProcessLaunch {
    pub schema_version: String,
    pub launch_id: String,
    pub run_id: String,
    pub task_id: String,
    pub preparation_attempt_id: String,
    pub resource_id: String,
    pub lease_token: String,
    pub lease_heartbeat_sequence: u64,
    pub supervisor_process_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor_start_token: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl FmsPreparationProcessLaunch {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_PREPARATION_PROCESS_LAUNCH_SCHEMA {
            bail!(
                "unsupported preparation process launch schema `{}`",
                self.schema_version
            );
        }
        for (value, field) in [
            (self.launch_id.as_str(), "launch_id"),
            (self.run_id.as_str(), "run_id"),
            (self.task_id.as_str(), "task_id"),
            (
                self.preparation_attempt_id.as_str(),
                "preparation_attempt_id",
            ),
            (self.resource_id.as_str(), "resource_id"),
            (self.lease_token.as_str(), "lease_token"),
        ] {
            crate::repository_path::validate_store_id(value)
                .with_context(|| format!("invalid preparation process launch {field}"))?;
        }
        if self.supervisor_process_id == 0 {
            bail!("preparation process launch supervisor_process_id must be greater than zero");
        }
        if self
            .supervisor_start_token
            .as_deref()
            .is_some_and(|value| value.trim().is_empty() || value.len() > 256)
        {
            bail!("preparation process launch supervisor_start_token is invalid");
        }
        Ok(())
    }

    pub fn relative_path(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "runs/{}/preparation_process_launches/{}.json",
            self.run_id, self.launch_id
        ))
    }

    pub fn validate_for_lease(&self, lease: &FmsPreparationResourceLease) -> Result<()> {
        self.validate()?;
        if lease.state != FmsResourceLeaseState::Active
            || lease.run_id != self.run_id
            || lease.task_id != self.task_id
            || lease.preparation_attempt_id != self.preparation_attempt_id
            || lease.resource_id != self.resource_id
            || lease.lease_token != self.lease_token
            || lease.heartbeat_sequence != self.lease_heartbeat_sequence
        {
            bail!("preparation process launch ownership fence does not match the active lease");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparationProcessLaunchCommitDisposition {
    Accepted,
    Replayed,
}

pub const FMS_PREPARATION_PROCESS_EXIT_RECEIPT_SCHEMA: &str = "preparation_process_exit_receipt.v1";

/// Immutable proof that the supervisor reaped one accepted-run preparation
/// process while it still owned the exact durable meshing lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsPreparationProcessExitReceipt {
    pub schema_version: String,
    pub receipt_id: String,
    pub run_id: String,
    pub task_id: String,
    pub preparation_attempt_id: String,
    pub resource_id: String,
    pub lease_token: String,
    pub lease_heartbeat_sequence: u64,
    pub process_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_start_token: Option<String>,
    pub status_success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    pub observed_at: DateTime<Utc>,
}

impl FmsPreparationProcessExitReceipt {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_PREPARATION_PROCESS_EXIT_RECEIPT_SCHEMA {
            bail!(
                "unsupported preparation process exit receipt schema `{}`",
                self.schema_version
            );
        }
        for (value, field) in [
            (self.receipt_id.as_str(), "receipt_id"),
            (self.run_id.as_str(), "run_id"),
            (self.task_id.as_str(), "task_id"),
            (
                self.preparation_attempt_id.as_str(),
                "preparation_attempt_id",
            ),
            (self.resource_id.as_str(), "resource_id"),
            (self.lease_token.as_str(), "lease_token"),
        ] {
            crate::repository_path::validate_store_id(value)
                .with_context(|| format!("invalid preparation process exit receipt {field}"))?;
        }
        if self.process_id == 0 {
            bail!("preparation process exit receipt process_id must be greater than zero");
        }
        if self
            .process_start_token
            .as_deref()
            .is_some_and(|value| value.trim().is_empty() || value.len() > 256)
        {
            bail!("preparation process exit receipt process_start_token is invalid");
        }
        if self.status_success && (self.timed_out || self.exit_code != Some(0)) {
            bail!("successful preparation process exit requires exit code zero without timeout");
        }
        match self.failure_reason.as_deref() {
            Some(reason) if reason.trim().is_empty() || reason.len() > 4096 => {
                bail!("preparation process exit receipt failure_reason is invalid")
            }
            Some(_) if self.status_success => {
                bail!("successful preparation process exit must not carry a failure reason")
            }
            None if !self.status_success => {
                bail!("failed preparation process exit requires a failure reason")
            }
            _ => {}
        }
        Ok(())
    }

    pub fn relative_path(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "runs/{}/preparation_process_exit_receipts/{}.json",
            self.run_id, self.receipt_id
        ))
    }

    pub fn validate_for_lease(&self, lease: &FmsPreparationResourceLease) -> Result<()> {
        self.validate()?;
        if lease.state != FmsResourceLeaseState::Active
            || lease.run_id != self.run_id
            || lease.task_id != self.task_id
            || lease.preparation_attempt_id != self.preparation_attempt_id
            || lease.resource_id != self.resource_id
            || lease.lease_token != self.lease_token
            || lease.heartbeat_sequence != self.lease_heartbeat_sequence
        {
            bail!(
                "preparation process exit receipt ownership fence does not match the active lease"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparationProcessExitReceiptCommitDisposition {
    Accepted,
    Replayed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparationProcessFinalizationDisposition {
    Succeeded,
    Failed,
    Replayed,
}

pub const FMS_PREPARATION_RETRY_DECISION_SCHEMA: &str = "preparation_retry_decision.v1";

/// Immutable operator authorization for one additional preparation attempt.
/// `retry_sequence` counts retries after the initial attempt, while
/// `max_attempts` includes the initial attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsPreparationRetryDecision {
    pub schema_version: String,
    pub decision_id: String,
    pub run_id: String,
    pub task_id: String,
    pub failed_preparation_attempt_id: String,
    pub retry_sequence: u32,
    pub max_attempts: u32,
    pub reason: String,
    pub created_at: DateTime<Utc>,
}

impl FmsPreparationRetryDecision {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_PREPARATION_RETRY_DECISION_SCHEMA {
            bail!(
                "unsupported preparation retry decision schema `{}`",
                self.schema_version
            );
        }
        for (value, field) in [
            (self.decision_id.as_str(), "decision_id"),
            (self.run_id.as_str(), "run_id"),
            (self.task_id.as_str(), "task_id"),
            (
                self.failed_preparation_attempt_id.as_str(),
                "failed_preparation_attempt_id",
            ),
        ] {
            crate::repository_path::validate_store_id(value)
                .with_context(|| format!("invalid preparation retry decision {field}"))?;
        }
        if self.retry_sequence == 0 {
            bail!("preparation retry decision retry_sequence must be positive");
        }
        if self.max_attempts < 2 || self.retry_sequence >= self.max_attempts {
            bail!("preparation retry decision must authorize an attempt within max_attempts");
        }
        if self.reason.trim().is_empty() || self.reason.len() > 4096 {
            bail!("preparation retry decision reason is invalid");
        }
        Ok(())
    }

    pub fn relative_path(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "runs/{}/preparation_retry_decisions/{}.json",
            self.run_id, self.decision_id
        ))
    }

    pub fn same_immutable_payload(&self, other: &Self) -> bool {
        self.schema_version == other.schema_version
            && self.decision_id == other.decision_id
            && self.run_id == other.run_id
            && self.task_id == other.task_id
            && self.failed_preparation_attempt_id == other.failed_preparation_attempt_id
            && self.retry_sequence == other.retry_sequence
            && self.max_attempts == other.max_attempts
            && self.reason == other.reason
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparationRetryDecisionCommitDisposition {
    Accepted,
    Replayed,
}

/// Schema version for the durable coordinator message journal.
pub const FMS_COORDINATOR_JOURNAL_SCHEMA: &str = "coordinator_journal.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmsCoordinatorJournalDirection {
    Command,
    Event,
}

impl FmsCoordinatorJournalDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Event => "event",
        }
    }
}

/// Durable, claim-fenced envelope for a worker command or event.
///
/// The session layer intentionally stores the payload as JSON so it can
/// recover a coordinator stream without owning the worker transport types.
/// The application protocol remains responsible for decoding and semantic
/// validation of that payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsCoordinatorJournalEntry {
    pub schema_version: String,
    pub entry_id: String,
    pub run_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub lease_token: String,
    pub direction: FmsCoordinatorJournalDirection,
    pub sequence: u64,
    pub terminal: bool,
    pub payload_sha256: String,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
}

impl FmsCoordinatorJournalEntry {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_COORDINATOR_JOURNAL_SCHEMA {
            bail!(
                "unsupported coordinator journal schema `{}`",
                self.schema_version
            );
        }
        for (value, field) in [
            (self.entry_id.as_str(), "entry_id"),
            (self.run_id.as_str(), "run_id"),
            (self.task_id.as_str(), "task_id"),
            (self.attempt_id.as_str(), "attempt_id"),
            (self.lease_token.as_str(), "lease_token"),
        ] {
            crate::repository_path::validate_store_id(value)
                .with_context(|| format!("invalid coordinator journal {field}"))?;
        }
        if self.ownership_epoch == 0 {
            bail!("coordinator journal ownership_epoch must be greater than zero");
        }
        if self.sequence == 0 {
            bail!("coordinator journal sequence must be greater than zero");
        }
        if self.direction == FmsCoordinatorJournalDirection::Command && self.terminal {
            bail!("coordinator commands cannot be terminal journal entries");
        }
        if self.payload.is_null() {
            bail!("coordinator journal payload must not be null");
        }
        validate_sha256(&self.payload_sha256, "payload_sha256")?;
        let actual = canonical_json_sha256(&self.payload);
        if actual != self.payload_sha256 {
            bail!(
                "coordinator journal payload digest mismatch: expected {}, got {}",
                self.payload_sha256,
                actual
            );
        }
        Ok(())
    }

    pub fn validate_for_task(&self, task: &FmsTaskCatalogEntry) -> Result<()> {
        self.validate()?;
        if task.task_id != self.task_id
            || task.attempt_id.as_deref() != Some(self.attempt_id.as_str())
            || task.ownership_epoch != Some(self.ownership_epoch)
        {
            bail!("coordinator journal ownership fence does not match the run catalog");
        }
        Ok(())
    }

    pub fn checkpoint_watermarks(&self) -> Result<(u64, u64)> {
        let checkpoint = self
            .payload
            .get("checkpoint")
            .and_then(Value::as_object)
            .context("coordinator journal payload has no checkpoint object")?;
        let command_sequence = checkpoint
            .get("command_sequence")
            .and_then(Value::as_u64)
            .context("coordinator journal checkpoint has no command_sequence")?;
        let event_sequence = checkpoint
            .get("event_sequence")
            .and_then(Value::as_u64)
            .context("coordinator journal checkpoint has no event_sequence")?;
        Ok((command_sequence, event_sequence))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordinatorJournalCommitDisposition {
    Accepted,
    Replayed,
}

pub const FMS_ARTIFACT_CATALOG_SCHEMA: &str = "artifact_catalog.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmsArtifactStatus {
    Published,
    Unavailable,
    Failed,
}

/// Study output identity attached to one artifact produced by a task.
///
/// The containing artifact catalog supplies the run identity; the task id is
/// checked against `step_id` so a producer cannot publish another step's port.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsStudyArtifactOutput {
    pub step_id: String,
    pub port_id: String,
    pub case_id: String,
}

impl FmsStudyArtifactOutput {
    fn validate(&self) -> Result<()> {
        validate_study_step_id(&self.step_id)?;
        crate::repository_path::validate_store_id(&self.port_id)?;
        crate::repository_path::validate_store_id(&self.case_id)?;
        Ok(())
    }
}

pub const FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V1: &str = "study_output_manifest.v1";
pub const FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V2: &str = "study_output_manifest.v2";
pub const FMS_STUDY_OUTPUT_MANIFEST_SCHEMA: &str = "study_output_manifest.v3";
pub const FMS_OBSERVATION_SOURCE_SCHEMA: &str = "observation_source.v1";
pub const FMS_FDM_CPU_OBSERVATION_ADAPTER_ID: &str = "fdm_cpu_observation.v1";
pub const FMS_FDM_CPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA: &str =
    "fullmag.fdm.cpu.accepted-state-snapshot.v1";
pub const FMS_OBSERVATION_STATE_CODEC_ID: &str = "fullmag.runner.field_json";
pub const FMS_OBSERVATION_STATE_CODEC_VERSION: &str = "v1";
pub const FMS_OBSERVATION_SNAPSHOT_ARTIFACT_TYPE: &str = "observation_state_snapshot";
pub const FMS_OBSERVATION_STATE_ARTIFACT_TYPE: &str = "observation_terminal_state";

/// Immutable CAS-backed carriers required to reconstruct one historical
/// observation runtime. These are system artifacts, not declared study ports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsObservationSourceDescriptor {
    pub schema_version: String,
    pub adapter_id: String,
    pub accepted_state_ref: fullmag_quantities::AcceptedStateRef,
    pub snapshot_schema_version: String,
    pub snapshot_artifact_id: String,
    pub snapshot_object_ref: String,
    pub state_codec_id: String,
    pub state_codec_version: String,
    pub state_artifact_id: String,
    pub state_object_ref: String,
    pub grid_cells: [u32; 3],
    pub quantity_ids: Vec<String>,
}

impl FmsObservationSourceDescriptor {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_OBSERVATION_SOURCE_SCHEMA {
            bail!(
                "unsupported observation source schema `{}`",
                self.schema_version
            );
        }
        if self.adapter_id != FMS_FDM_CPU_OBSERVATION_ADAPTER_ID
            || self.snapshot_schema_version != FMS_FDM_CPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA
            || self.state_codec_id != FMS_OBSERVATION_STATE_CODEC_ID
            || self.state_codec_version != FMS_OBSERVATION_STATE_CODEC_VERSION
            || self.quantity_ids != ["m"]
        {
            bail!("observation source v1 has an unsupported adapter or carrier contract");
        }
        for (value, label) in [
            (&self.adapter_id, "observation adapter_id"),
            (
                &self.snapshot_schema_version,
                "observation snapshot_schema_version",
            ),
            (
                &self.snapshot_artifact_id,
                "observation snapshot_artifact_id",
            ),
            (&self.state_codec_id, "observation state_codec_id"),
            (&self.state_codec_version, "observation state_codec_version"),
            (&self.state_artifact_id, "observation state_artifact_id"),
        ] {
            crate::repository_path::validate_store_id(value)
                .with_context(|| format!("invalid {label}"))?;
        }
        validate_sha256(&self.snapshot_object_ref, "observation snapshot_object_ref")?;
        validate_sha256(&self.state_object_ref, "observation state_object_ref")?;
        if self.snapshot_artifact_id == self.state_artifact_id {
            bail!("observation source artifact identities must be distinct");
        }
        let cell_count = self
            .grid_cells
            .into_iter()
            .try_fold(1_u64, |count, extent| {
                (extent > 0)
                    .then_some(extent as u64)
                    .and_then(|extent| count.checked_mul(extent))
            });
        if cell_count.is_none() {
            bail!("observation source grid must contain a positive finite cell count");
        }
        if self.quantity_ids.is_empty() {
            bail!("observation source must expose at least one quantity");
        }
        let mut quantity_ids = std::collections::BTreeSet::new();
        for quantity_id in &self.quantity_ids {
            crate::repository_path::validate_store_id(quantity_id)
                .context("invalid observation quantity id")?;
            if !quantity_ids.insert(quantity_id.as_str()) {
                bail!("observation source contains a duplicate quantity id");
            }
        }
        self.accepted_state_ref
            .validate()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        Ok(())
    }
}

/// Versioned type/codec references for the exact study outputs of one attempt.
/// The manifest is stored as a normal CAS-backed artifact catalog entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsStudyOutputManifest {
    pub schema_version: String,
    pub run_id: String,
    pub task_id: String,
    pub step_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_state_ref: Option<fullmag_quantities::AcceptedStateRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_source: Option<FmsObservationSourceDescriptor>,
    pub outputs: Vec<FmsStudyOutputManifestEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsStudyOutputManifestEntry {
    pub port_id: String,
    pub case_id: String,
    pub data_kind: String,
    pub codec_id: String,
    pub codec_version: String,
    pub artifact_id: String,
    pub object_ref: String,
    pub content_sha256: String,
}

impl FmsStudyOutputManifest {
    pub fn validate(&self) -> Result<()> {
        if !matches!(
            self.schema_version.as_str(),
            FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V1
                | FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V2
                | FMS_STUDY_OUTPUT_MANIFEST_SCHEMA
        ) {
            bail!(
                "unsupported study output manifest schema `{}`",
                self.schema_version
            );
        }
        if self.schema_version == FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V1
            && self.accepted_state_ref.is_some()
        {
            bail!("study output manifest v1 cannot contain accepted_state_ref");
        }
        if self.schema_version != FMS_STUDY_OUTPUT_MANIFEST_SCHEMA
            && self.observation_source.is_some()
        {
            bail!("study output manifest before v3 cannot contain observation_source");
        }
        crate::repository_path::validate_store_id(&self.run_id)?;
        crate::repository_path::validate_store_id(&self.task_id)?;
        validate_study_step_id(&self.step_id)?;
        crate::repository_path::validate_store_id(&self.attempt_id)?;
        if self.ownership_epoch == 0 {
            bail!("study output manifest ownership_epoch must be greater than zero");
        }
        let expected_task_id = task_id_for_study_step(&self.run_id, &self.step_id)?;
        if self.task_id != expected_task_id {
            bail!("study output manifest task does not match its run and step");
        }
        if let Some(accepted_state_ref) = &self.accepted_state_ref {
            accepted_state_ref
                .validate()
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            if accepted_state_ref.id.run_id != self.run_id
                || accepted_state_ref.id.stage_id.as_deref() != Some(self.step_id.as_str())
                || accepted_state_ref.generation.runtime_epoch != self.ownership_epoch
            {
                bail!("study output manifest accepted state identity differs from its attempt");
            }
        }
        if let Some(observation_source) = &self.observation_source {
            observation_source.validate()?;
            if self.accepted_state_ref.as_ref() != Some(&observation_source.accepted_state_ref) {
                bail!("observation source differs from manifest accepted_state_ref");
            }
            if observation_source.accepted_state_ref.id.run_id != self.run_id
                || observation_source.accepted_state_ref.id.stage_id.as_deref()
                    != Some(self.step_id.as_str())
                || observation_source
                    .accepted_state_ref
                    .generation
                    .runtime_epoch
                    != self.ownership_epoch
            {
                bail!("observation source identity differs from its manifest attempt");
            }
        }

        let mut outputs = std::collections::BTreeSet::new();
        let mut artifact_ids = std::collections::BTreeSet::new();
        for output in &self.outputs {
            crate::repository_path::validate_store_id(&output.port_id)?;
            crate::repository_path::validate_store_id(&output.case_id)?;
            crate::repository_path::validate_store_id(&output.data_kind)?;
            crate::repository_path::validate_store_id(&output.codec_id)?;
            crate::repository_path::validate_store_id(&output.codec_version)?;
            crate::repository_path::validate_store_id(&output.artifact_id)?;
            validate_sha256(&output.object_ref, "study output object_ref")?;
            validate_sha256(&output.content_sha256, "study output content_sha256")?;
            if output.object_ref != output.content_sha256 {
                bail!("study output manifest CAS reference and content digest differ");
            }
            if !outputs.insert((output.port_id.as_str(), output.case_id.as_str())) {
                bail!("study output manifest contains a duplicate port/case entry");
            }
            if !artifact_ids.insert(output.artifact_id.as_str()) {
                bail!("study output manifest contains a duplicate artifact id");
            }
        }
        if let Some(observation_source) = &self.observation_source {
            if artifact_ids.contains(observation_source.snapshot_artifact_id.as_str())
                || artifact_ids.contains(observation_source.state_artifact_id.as_str())
            {
                bail!("observation source artifact identity collides with a study output");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsArtifactCatalogEntry {
    pub artifact_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub logical_path: String,
    pub artifact_type: String,
    pub content_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_ref: Option<String>,
    pub status: FmsArtifactStatus,
    pub required: bool,
    /// Optional for legacy artifacts. New study outputs must identify the
    /// exact producing step, output port, and case before StepOutput dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub study_output: Option<FmsStudyArtifactOutput>,
}

impl FmsArtifactCatalogEntry {
    fn validate(&self) -> Result<()> {
        crate::repository_path::validate_store_id(&self.artifact_id)?;
        crate::repository_path::validate_store_id(&self.task_id)?;
        crate::repository_path::validate_store_id(&self.attempt_id)?;
        if self.ownership_epoch == 0 {
            bail!("artifact ownership_epoch must be greater than zero");
        }
        crate::repository_path::validate_relative_path(&self.logical_path)?;
        crate::repository_path::validate_store_id(&self.artifact_type)?;
        validate_sha256(&self.content_sha256, "content_sha256")?;
        if let Some(object_ref) = &self.object_ref {
            validate_sha256(object_ref, "object_ref")?;
        }
        if let Some(output) = &self.study_output {
            output.validate()?;
            if self.status != FmsArtifactStatus::Published {
                bail!("study output lineage requires a published artifact");
            }
        }
        Ok(())
    }
}

/// Immutable publication catalog for outputs owned by task attempts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsArtifactCatalog {
    pub schema_version: String,
    pub run_id: String,
    pub revision: u64,
    pub updated_at: DateTime<Utc>,
    pub entries: Vec<FmsArtifactCatalogEntry>,
}

impl FmsArtifactCatalog {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_ARTIFACT_CATALOG_SCHEMA {
            bail!(
                "unsupported artifact catalog schema `{}`",
                self.schema_version
            );
        }
        crate::repository_path::validate_store_id(&self.run_id)?;
        if self.revision == 0 {
            bail!("artifact catalog revision must be greater than zero");
        }
        let mut artifact_ids = std::collections::BTreeSet::new();
        let mut logical_paths = std::collections::BTreeSet::new();
        let mut study_outputs = std::collections::BTreeSet::new();
        for entry in &self.entries {
            entry.validate()?;
            if let Some(output) = &entry.study_output {
                let expected_task_id = task_id_for_study_step(&self.run_id, &output.step_id)?;
                if entry.task_id != expected_task_id {
                    bail!(
                        "study output `{}/{}/{}` is not owned by its producing step task",
                        output.step_id,
                        output.port_id,
                        output.case_id
                    );
                }
                let output_identity = (
                    entry.task_id.as_str(),
                    entry.attempt_id.as_str(),
                    entry.ownership_epoch,
                    output,
                );
                if !study_outputs.insert(output_identity) {
                    bail!(
                        "duplicate study output identity `{}/{}/{}` for attempt `{}`",
                        output.step_id,
                        output.port_id,
                        output.case_id,
                        entry.attempt_id
                    );
                }
            }
            if !artifact_ids.insert(entry.artifact_id.as_str()) {
                bail!("duplicate artifact_id `{}` in catalog", entry.artifact_id);
            }
            if !logical_paths.insert(entry.logical_path.as_str()) {
                bail!("duplicate logical_path `{}` in catalog", entry.logical_path);
            }
        }
        Ok(())
    }
}

/// Schema version for the durable resource lease record.
pub const FMS_RESOURCE_LEASE_SCHEMA: &str = "resource_lease.v1";
pub const FMS_HOST_LAUNCH_BINDING_SCHEMA: &str = "host_launch_binding.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmsResourceKind {
    Cpu,
    Gpu,
    Storage,
    Meshing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsResourceBudget {
    pub cpu_millis: u64,
    pub memory_bytes: u64,
    pub gpu_memory_bytes: u64,
    pub storage_bytes: u64,
}

impl FmsResourceBudget {
    fn validate(&self) -> Result<()> {
        if self.cpu_millis == 0
            && self.memory_bytes == 0
            && self.gpu_memory_bytes == 0
            && self.storage_bytes == 0
        {
            bail!("resource budget must reserve at least one resource");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmsResourceLeaseState {
    Active,
    Released,
}

/// Immutable host configuration captured when a physical resource lease is admitted.
///
/// Workers can use this durable binding to find the host launch fence without
/// trusting process arguments or performing host discovery themselves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsHostLaunchBinding {
    pub schema_version: String,
    pub ledger_root: PathBuf,
    pub policy: crate::host_resource_ledger::HostResourceLedgerPolicy,
    /// Canonical digest of the immutable host-readiness blob for the strict
    /// runtime generation that admitted this lease. Legacy bindings may omit
    /// it and remain readable, but new v2 launch paths require it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_generation_sha256: Option<String>,
}

impl FmsHostLaunchBinding {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_HOST_LAUNCH_BINDING_SCHEMA {
            bail!(
                "unsupported host launch binding schema `{}`",
                self.schema_version
            );
        }
        if !self.ledger_root.is_absolute() {
            bail!("host launch binding ledger_root must be an explicit absolute path");
        }
        if self
            .ledger_root
            .components()
            .any(|component| component == Component::ParentDir)
        {
            bail!("host launch binding ledger_root must not contain parent-directory components");
        }
        if self.ledger_root.file_name().is_none() {
            bail!("host launch binding ledger_root must name a dedicated directory");
        }
        self.policy.validate()?;
        if let Some(digest) = self.runtime_generation_sha256.as_deref() {
            validate_runtime_generation_sha256(digest)?;
        }
        Ok(())
    }

    /// Return the generation carried by a strict host binding. This separate
    /// accessor preserves readability of legacy bindings while preventing a
    /// v2 worker from treating a missing generation as an admission proof.
    pub fn require_runtime_generation_sha256(&self) -> Result<&str> {
        self.validate()?;
        self.runtime_generation_sha256
            .as_deref()
            .context("host launch binding is missing runtime_generation_sha256")
    }
}

/// Durable ownership record for one physical resource.
///
/// An active record is intentionally not expired by wall-clock age.  Missing
/// heartbeats do not prove that a worker stopped or that device memory was
/// released; a coordinator must reconcile the process and publish an explicit
/// release before another task can acquire the resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsResourceLease {
    pub schema_version: String,
    pub resource_id: String,
    pub kind: FmsResourceKind,
    pub budget: FmsResourceBudget,
    pub run_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub lease_token: String,
    pub state: FmsResourceLeaseState,
    pub acquired_at: DateTime<Utc>,
    pub heartbeat_at: DateTime<Utc>,
    pub heartbeat_sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_launch_binding: Option<FmsHostLaunchBinding>,
}

impl FmsResourceLease {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_RESOURCE_LEASE_SCHEMA {
            bail!(
                "unsupported resource lease schema `{}`",
                self.schema_version
            );
        }
        for (value, field) in [
            (self.resource_id.as_str(), "resource_id"),
            (self.run_id.as_str(), "run_id"),
            (self.task_id.as_str(), "task_id"),
            (self.attempt_id.as_str(), "attempt_id"),
            (self.lease_token.as_str(), "lease_token"),
        ] {
            crate::repository_path::validate_store_id(value)
                .with_context(|| format!("invalid resource lease {field}"))?;
        }
        if self.ownership_epoch == 0 {
            bail!("resource lease ownership_epoch must be greater than zero");
        }
        self.budget.validate()?;
        if let Some(binding) = &self.host_launch_binding {
            binding
                .validate()
                .context("invalid resource lease host launch binding")?;
        }
        match (self.state, self.released_at.is_some()) {
            (FmsResourceLeaseState::Active, true) => {
                bail!("active resource lease must not have released_at")
            }
            (FmsResourceLeaseState::Released, false) => {
                bail!("released resource lease requires released_at")
            }
            _ => {}
        }
        Ok(())
    }

    pub fn identity_matches(&self, other: &Self) -> bool {
        self.resource_id == other.resource_id
            && self.run_id == other.run_id
            && self.task_id == other.task_id
            && self.attempt_id == other.attempt_id
            && self.ownership_epoch == other.ownership_epoch
            && self.lease_token == other.lease_token
            && self.host_launch_binding == other.host_launch_binding
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceLeaseCommitDisposition {
    Acquired,
    Replayed,
}

pub const FMS_PREPARATION_RESOURCE_LEASE_SCHEMA: &str = "preparation_resource_lease.v1";

/// Durable ownership of one meshing resource while an accepted task remains
/// blocked before solver admission. This is deliberately separate from
/// `FmsResourceLease`, whose owner is a claimed solver attempt and epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsPreparationResourceLease {
    pub schema_version: String,
    pub resource_id: String,
    pub budget: FmsResourceBudget,
    pub run_id: String,
    pub task_id: String,
    pub preparation_attempt_id: String,
    pub lease_token: String,
    pub state: FmsResourceLeaseState,
    pub acquired_at: DateTime<Utc>,
    pub heartbeat_at: DateTime<Utc>,
    pub heartbeat_sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_launch_binding: Option<FmsHostLaunchBinding>,
}

impl FmsPreparationResourceLease {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_PREPARATION_RESOURCE_LEASE_SCHEMA {
            bail!(
                "unsupported preparation resource lease schema `{}`",
                self.schema_version
            );
        }
        for (value, field) in [
            (self.resource_id.as_str(), "resource_id"),
            (self.run_id.as_str(), "run_id"),
            (self.task_id.as_str(), "task_id"),
            (
                self.preparation_attempt_id.as_str(),
                "preparation_attempt_id",
            ),
            (self.lease_token.as_str(), "lease_token"),
        ] {
            crate::repository_path::validate_store_id(value)
                .with_context(|| format!("invalid preparation resource lease {field}"))?;
        }
        self.budget.validate()?;
        if let Some(binding) = &self.host_launch_binding {
            binding
                .validate()
                .context("invalid preparation host launch binding")?;
        }
        if self.budget.cpu_millis == 0
            || self.budget.memory_bytes == 0
            || self.budget.storage_bytes == 0
            || self.budget.gpu_memory_bytes != 0
        {
            bail!(
                "preparation meshing resource requires positive CPU, memory, and storage budgets and zero GPU memory"
            );
        }
        match (self.state, self.released_at.is_some()) {
            (FmsResourceLeaseState::Active, true) => {
                bail!("active preparation resource lease must not have released_at")
            }
            (FmsResourceLeaseState::Released, false) => {
                bail!("released preparation resource lease requires released_at")
            }
            _ => {}
        }
        Ok(())
    }

    pub fn validate_for_catalog(&self, catalog: &FmsRunCatalog) -> Result<()> {
        if catalog.run_id != self.run_id {
            bail!("preparation resource lease belongs to another run catalog");
        }
        let task = catalog
            .tasks
            .iter()
            .find(|task| task.task_id == self.task_id)
            .context("preparation resource lease task is missing from the run catalog")?;
        if task.lifecycle != FmsTaskLifecycle::Accepted
            || !matches!(
                &task.readiness,
                FmsTaskReadiness::Blocked { reason }
                    if reason == FMS_TASK_AWAITING_PREPARATION_REASON
            )
            || task.attempt_id.is_some()
            || task.ownership_epoch.is_some()
            || task.resource_id.is_some()
        {
            bail!(
                "preparation resource lease requires an unclaimed accepted task awaiting preparation"
            );
        }
        Ok(())
    }

    pub fn identity_matches(&self, other: &Self) -> bool {
        self.resource_id == other.resource_id
            && self.run_id == other.run_id
            && self.task_id == other.task_id
            && self.preparation_attempt_id == other.preparation_attempt_id
            && self.lease_token == other.lease_token
            && self.host_launch_binding == other.host_launch_binding
    }

    pub fn relative_path(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "runs/{}/preparation_resource_leases/{}/{}.json",
            self.run_id, self.resource_id, self.lease_token
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparationResourceLeaseCommitDisposition {
    Acquired,
    Replayed,
}

/// Durable intent for admitting one queued task to a resource lease.
///
/// The record is published before the run-catalog and lease projections. If
/// the process stops between those writes, recovery can finish this exact
/// admission without inventing a new attempt or lease token.
pub const FMS_TASK_ADMISSION_SCHEMA: &str = "task_admission.v1";

pub const FMS_RESOLVED_INPUTS_SNAPSHOT_SCHEMA: &str = "resolved_inputs_snapshot.v1";
pub const FMS_RESOLVED_INPUTS_SNAPSHOT_SCHEMA_V2: &str = "resolved_inputs_snapshot.v2";
const MAX_RESOLVED_INPUT_SNAPSHOT_ENTRIES: usize = 256;
const MAX_RESOLVED_INPUT_SNAPSHOT_BYTES: usize = 128 * 1024;

/// Bounded, hashed copy of the resolved-input map captured with an admission.
///
/// This persistence layer checks the envelope and hash only. The application
/// layer owns validation of each serialized `ResolvedInput` domain value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsResolvedInputsSnapshot {
    pub schema_version: String,
    pub inputs: Value,
    pub content_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_present_snapshot_frozen_context")]
    pub frozen_stage_context: Option<Value>,
}

fn deserialize_present_snapshot_frozen_context<'de,D:serde::Deserializer<'de>>(decoder:D)
    -> std::result::Result<Option<Value>,D::Error> {
    let value=Value::deserialize(decoder)?;
    if value.is_null() {return Err(serde::de::Error::custom("present frozen stage context cannot be null"));}
    Ok(Some(value))
}

impl FmsResolvedInputsSnapshot {
    pub fn new(inputs: Value) -> Result<Self> {
        let snapshot = Self {
            schema_version: FMS_RESOLVED_INPUTS_SNAPSHOT_SCHEMA.into(),
            content_sha256: canonical_json_sha256(&inputs),
            inputs,
            frozen_stage_context: None,
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    pub fn new_with_frozen_stage_context(inputs: Value, context: Value) -> Result<Self> {
        let content_sha256 = canonical_json_sha256(&serde_json::json!({
            "inputs": &inputs, "frozen_stage_context": &context,
        }));
        let snapshot = Self { schema_version: FMS_RESOLVED_INPUTS_SNAPSHOT_SCHEMA_V2.into(),
            inputs, content_sha256, frozen_stage_context: Some(context) };
        snapshot.validate()?;
        Ok(snapshot)
    }

    pub fn validate(&self) -> Result<()> {
        if !matches!(self.schema_version.as_str(), FMS_RESOLVED_INPUTS_SNAPSHOT_SCHEMA | FMS_RESOLVED_INPUTS_SNAPSHOT_SCHEMA_V2) {
            bail!(
                "unsupported resolved-input snapshot schema `{}`",
                self.schema_version
            );
        }
        let inputs = self
            .inputs
            .as_object()
            .context("resolved-input snapshot inputs must be a JSON object")?;
        if inputs.len() > MAX_RESOLVED_INPUT_SNAPSHOT_ENTRIES {
            bail!(
                "resolved-input snapshot has {} entries, exceeding the limit of {}",
                inputs.len(),
                MAX_RESOLVED_INPUT_SNAPSHOT_ENTRIES
            );
        }
        if (self.schema_version == FMS_RESOLVED_INPUTS_SNAPSHOT_SCHEMA_V2)
            != self.frozen_stage_context.is_some()
        {
            bail!("resolved-input snapshot and lifecycle versions differ");
        }
        let canonical_inputs = if let Some(context) = &self.frozen_stage_context {
            validate_frozen_stage_context_ref(context)?;
            canonical_json_bytes(&serde_json::json!({
                "inputs": &self.inputs, "frozen_stage_context": context,
            }))
        } else { canonical_json_bytes(&self.inputs) };
        if canonical_inputs.len() > MAX_RESOLVED_INPUT_SNAPSHOT_BYTES {
            bail!(
                "resolved-input snapshot metadata exceeds the {}-byte limit",
                MAX_RESOLVED_INPUT_SNAPSHOT_BYTES
            );
        }
        validate_sha256(
            &self.content_sha256,
            "resolved-input snapshot content_sha256",
        )?;
        let actual = format!("{:x}", Sha256::digest(&canonical_inputs));
        if self.content_sha256 != actual {
            bail!("resolved-input snapshot content_sha256 does not match its inputs");
        }
        self.collect_object_refs()?;
        Ok(())
    }

    /// Return only CAS references declared under `study_artifact.object_ref`.
    /// `content_sha256` values identify resolved metadata and are not object roots.
    pub fn object_refs(&self) -> Result<BTreeSet<String>> {
        self.validate()?;
        self.collect_object_refs()
    }

    fn collect_object_refs(&self) -> Result<BTreeSet<String>> {
        let inputs = self
            .inputs
            .as_object()
            .context("resolved-input snapshot inputs must be a JSON object")?;
        let mut object_refs = BTreeSet::new();
        if let Some(context) = &self.frozen_stage_context {
            object_refs.extend(validate_frozen_stage_context_ref(context)?);
        }
        for (port_id, descriptor) in inputs {
            let descriptor = descriptor.as_object().with_context(|| {
                format!("resolved-input snapshot entry `{port_id}` must be an object")
            })?;
            let Some(study_artifact) = descriptor.get("study_artifact") else {
                continue;
            };
            if study_artifact.is_null() {
                continue;
            }
            let study_artifact = study_artifact.as_object().with_context(|| {
                format!(
                    "resolved-input snapshot entry `{port_id}` study_artifact must be an object"
                )
            })?;
            let object_ref = study_artifact
                .get("object_ref")
                .and_then(Value::as_str)
                .with_context(|| {
                    format!(
                        "resolved-input snapshot entry `{port_id}` study_artifact.object_ref must be a SHA-256 string"
                    )
                })?;
            validate_sha256(object_ref, "resolved-input study_artifact.object_ref")?;
            object_refs.insert(object_ref.to_owned());
        }
        Ok(object_refs)
    }
}


/// Validate the storage-only lifecycle DTO without depending on application/runner.
/// Only the context body and the explicit source manifest are declared CAS edges.
pub(crate) fn validate_frozen_stage_context_ref(value: &Value) -> Result<BTreeSet<String>> {
    let object = value.as_object().context("frozen stage context binding must be an object")?;
    let keys = ["schema_version", "run_id", "stage_id", "case_id", "entry_kind",
        "context_object_ref", "context_sha256", "context_byte_count", "source_manifest"];
    if object.len() != keys.len() || keys.iter().any(|key| !object.contains_key(*key)) {
        bail!("frozen stage context binding has missing or unknown fields");
    }
    let string = |key: &str| -> Result<&str> {
        object.get(key).and_then(Value::as_str).with_context(|| format!("frozen context {key} must be text"))
    };
    if string("schema_version")? != "frozen_stage_context_ref.v1"
        || object.get("context_byte_count").and_then(Value::as_u64).is_none_or(|count| count == 0)
    { bail!("invalid frozen stage context schema or byte count"); }
    crate::repository_path::validate_store_id(string("run_id")?)?;
    crate::repository_path::validate_store_id(string("case_id")?)?;
    validate_study_step_id(string("stage_id")?)?;
    let context_ref = string("context_object_ref")?;
    validate_sha256(context_ref, "frozen context object_ref")?;
    if context_ref != string("context_sha256")? { bail!("frozen context raw digest differs"); }
    let mut refs = BTreeSet::from([context_ref.to_owned()]);
    let source = object.get("source_manifest").context("frozen lifecycle source key is missing")?;
    match string("entry_kind")? {
        "fresh_authored_root" if source.is_null() => {},
        "continued_stage" if source.is_object() => {
            let source = source.as_object().context("source manifest must be an object")?;
            let keys = ["catalog_revision", "artifact_id", "object_ref", "content_sha256"];
            if source.len() != keys.len() || keys.iter().any(|key| !source.contains_key(*key))
                || source.get("catalog_revision").and_then(Value::as_u64).is_none_or(|revision| revision == 0)
            { bail!("invalid frozen lifecycle source manifest shape"); }
            let artifact_id = source.get("artifact_id").and_then(Value::as_str).context("missing source artifact id")?;
            crate::repository_path::validate_store_id(artifact_id)?;
            let object_ref = source.get("object_ref").and_then(Value::as_str).context("missing source object ref")?;
            validate_sha256(object_ref, "frozen source manifest object_ref")?;
            if source.get("content_sha256").and_then(Value::as_str) != Some(object_ref) {
                bail!("frozen source manifest raw digest differs");
            }
            refs.insert(object_ref.to_owned());
        }
        _ => bail!("frozen lifecycle entry/source presence differs"),
    }
    Ok(refs)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsTaskAdmissionRecord {
    pub schema_version: String,
    pub expected_catalog_revision: u64,
    pub queued_task: FmsTaskCatalogEntry,
    pub task: FmsTaskCatalogEntry,
    pub lease: FmsResourceLease,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_inputs_snapshot: Option<FmsResolvedInputsSnapshot>,
}

impl FmsTaskAdmissionRecord {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_TASK_ADMISSION_SCHEMA {
            bail!(
                "unsupported task admission schema `{}`",
                self.schema_version
            );
        }
        if self.expected_catalog_revision == 0 {
            bail!("task admission expected catalog revision must be positive");
        }
        self.lease.validate()?;
        if let Some(snapshot) = &self.resolved_inputs_snapshot {
            snapshot
                .validate()
                .context("invalid task admission resolved-input snapshot")?;
        }
        self.queued_task.validate(&self.lease.run_id)?;
        self.task.validate(&self.lease.run_id)?;
        if self.queued_task.task_id != self.task.task_id
            || self.queued_task.input_fingerprint != self.task.input_fingerprint
            || self.queued_task.lifecycle != FmsTaskLifecycle::Queued
            || self.queued_task.readiness != FmsTaskReadiness::Ready
            || self.queued_task.attempt_id.is_some()
            || self.queued_task.resource_id.is_some()
            || self.queued_task.resolved_input_fingerprint.is_some()
        {
            bail!("task admission source is not a ready, unclaimed queued task");
        }
        let expected_epoch = self
            .queued_task
            .ownership_epoch
            .map_or(Some(1), |epoch| epoch.checked_add(1))
            .context("task admission ownership epoch exhausted")?;
        if self.task.lifecycle != FmsTaskLifecycle::Preparing
            || self.task.readiness != FmsTaskReadiness::Ready
            || self.task.ownership_epoch != Some(expected_epoch)
            || self.task.attempt_id.as_deref() != Some(self.lease.attempt_id.as_str())
            || self.task.ownership_epoch != Some(self.lease.ownership_epoch)
            || self.task.resource_id.as_deref() != Some(self.lease.resource_id.as_str())
            || self.task.resolved_input_fingerprint.is_some()
            || self.task.coordinator_watermark.is_some()
            || self.task.coordinator_genesis.is_some()
        {
            bail!("task admission payload does not describe a fresh preparing claim");
        }
        let mut expected_task = self.queued_task.clone();
        expected_task.lifecycle = FmsTaskLifecycle::Preparing;
        expected_task.readiness = FmsTaskReadiness::Ready;
        expected_task.attempt_id = Some(self.lease.attempt_id.clone());
        expected_task.ownership_epoch = Some(self.lease.ownership_epoch);
        expected_task.resource_id = Some(self.lease.resource_id.clone());
        expected_task.resolved_input_fingerprint = None;
        expected_task.coordinator_watermark = None;
        expected_task.coordinator_genesis = None;
        if self.task != expected_task {
            bail!("task admission changed fields outside the claim projection");
        }
        if self.lease.state != FmsResourceLeaseState::Active || self.lease.heartbeat_sequence != 0 {
            bail!("task admission requires a fresh active resource lease");
        }
        Ok(())
    }
}

/// Durable dispatch identity for one externally scheduled solver attempt.
///
/// The record is written before a provider is contacted. Its initial
/// `submission_unknown` state is intentionally conservative: after a process
/// restart the coordinator must look up this idempotency key before it can
/// submit again. A retry is a new Fullmag attempt and never reuses this record.
pub const FMS_PROVIDER_JOB_SUBMISSION_SCHEMA: &str = "provider_job_submission.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmsProviderJobStatus {
    SubmissionUnknown,
    Rejected,
    Submitted,
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl FmsProviderJobStatus {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Rejected | Self::Succeeded | Self::Failed | Self::Cancelled
        )
    }

    pub fn can_transition_to(self, next: Self) -> bool {
        use FmsProviderJobStatus::*;
        match self {
            SubmissionUnknown => matches!(
                next,
                Rejected | Submitted | Queued | Running | Succeeded | Failed | Cancelled
            ),
            Submitted => matches!(next, Queued | Running | Succeeded | Failed | Cancelled),
            Queued => matches!(next, Running | Succeeded | Failed | Cancelled),
            Running => matches!(next, Succeeded | Failed | Cancelled),
            Rejected | Succeeded | Failed | Cancelled => false,
        }
    }
}

/// Durable binding between one Fullmag attempt and one external provider job.
///
/// Provider credentials and arbitrary command text are deliberately absent.
/// The request digest binds the immutable submission payload; the idempotency
/// key is stable for the attempt/provider/target tuple and is safe to use for
/// lookup after an ACK timeout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsProviderJobSubmission {
    pub schema_version: String,
    pub run_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub provider_id: String,
    pub target_id: String,
    pub scheduler_id: String,
    pub resource_id: String,
    pub idempotency_key: String,
    pub request_digest: String,
    pub status: FmsProviderJobStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_job_id: Option<String>,
    pub revision: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl FmsProviderJobSubmission {
    pub fn expected_idempotency_key(&self) -> String {
        let identity = serde_json::json!({
            "run_id": &self.run_id,
            "task_id": &self.task_id,
            "attempt_id": &self.attempt_id,
            "ownership_epoch": self.ownership_epoch,
            "provider_id": &self.provider_id,
            "target_id": &self.target_id,
            "scheduler_id": &self.scheduler_id,
            "resource_id": &self.resource_id,
        });
        format!("fullmag-{}", canonical_json_sha256(&identity))
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_PROVIDER_JOB_SUBMISSION_SCHEMA {
            bail!(
                "unsupported provider job submission schema `{}`",
                self.schema_version
            );
        }
        for (value, field) in [
            (self.run_id.as_str(), "run_id"),
            (self.task_id.as_str(), "task_id"),
            (self.attempt_id.as_str(), "attempt_id"),
            (self.provider_id.as_str(), "provider_id"),
            (self.target_id.as_str(), "target_id"),
            (self.scheduler_id.as_str(), "scheduler_id"),
            (self.resource_id.as_str(), "resource_id"),
        ] {
            crate::repository_path::validate_store_id(value)
                .with_context(|| format!("invalid provider job submission {field}"))?;
        }
        if self.ownership_epoch == 0 || self.revision == 0 {
            bail!("provider job submission epoch and revision must be positive");
        }
        validate_prefixed_sha256(&self.request_digest, "provider job request_digest")?;
        if self.idempotency_key != self.expected_idempotency_key() {
            bail!("provider job submission idempotency key does not match its attempt");
        }
        if self.updated_at < self.created_at {
            bail!("provider job submission updated_at precedes created_at");
        }
        match (self.status, self.provider_job_id.as_deref()) {
            (FmsProviderJobStatus::SubmissionUnknown, None) => {}
            (FmsProviderJobStatus::SubmissionUnknown, Some(_)) => {
                bail!("unknown provider submission must not claim a provider job id")
            }
            (FmsProviderJobStatus::Rejected, None) => {}
            (FmsProviderJobStatus::Rejected, Some(_)) => {
                bail!("rejected provider submission must not claim a provider job id")
            }
            (_, Some(provider_job_id))
                if !provider_job_id.trim().is_empty()
                    && provider_job_id.len() <= 1024
                    && !provider_job_id.chars().any(char::is_control) => {}
            (_, _) => bail!("known provider job status requires a valid provider_job_id"),
        }
        Ok(())
    }

    pub fn matches_dispatch_identity(&self, other: &Self) -> bool {
        self.run_id == other.run_id
            && self.task_id == other.task_id
            && self.attempt_id == other.attempt_id
            && self.ownership_epoch == other.ownership_epoch
            && self.schema_version == other.schema_version
            && self.provider_id == other.provider_id
            && self.target_id == other.target_id
            && self.scheduler_id == other.scheduler_id
            && self.resource_id == other.resource_id
            && self.idempotency_key == other.idempotency_key
            && self.request_digest == other.request_digest
    }

    pub fn validate_transition_from(&self, previous: &Self) -> Result<()> {
        self.validate()?;
        previous.validate()?;
        if !self.matches_dispatch_identity(previous) {
            bail!("provider job update changed its immutable dispatch identity");
        }
        if self.created_at != previous.created_at {
            bail!("provider job update changed its creation timestamp");
        }
        let expected_revision = previous
            .revision
            .checked_add(1)
            .context("provider job submission revision exhausted")?;
        if self.revision != expected_revision {
            bail!("provider job submission revision is stale or skipped");
        }
        if !previous.status.can_transition_to(self.status) {
            bail!(
                "provider job status cannot transition from {:?} to {:?}",
                previous.status,
                self.status
            );
        }
        if previous
            .provider_job_id
            .as_ref()
            .is_some_and(|provider_job_id| self.provider_job_id.as_ref() != Some(provider_job_id))
        {
            bail!("provider job update changed the provider job id");
        }
        if self.updated_at < previous.updated_at {
            bail!("provider job submission update timestamp moved backwards");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderJobSubmissionDisposition {
    Prepared,
    Updated,
    Replayed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskAdmissionCommitDisposition {
    Admitted,
    Replayed,
    Superseded,
}

/// Canonical JSON bytes shared by the durable session journal and the
/// application RunSpecification fingerprint.
pub fn canonical_json_bytes(value: &Value) -> Vec<u8> {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            serde_json::to_vec(value).expect("JSON scalar is serializable")
        }
        Value::Array(values) => {
            let mut output = Vec::from([b'[']);
            for (index, item) in values.iter().enumerate() {
                if index != 0 {
                    output.push(b',');
                }
                output.extend(canonical_json_bytes(item));
            }
            output.push(b']');
            output
        }
        Value::Object(values) => {
            let mut entries = values.iter().collect::<Vec<_>>();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            let mut output = Vec::from([b'{']);
            for (index, (key, item)) in entries.into_iter().enumerate() {
                if index != 0 {
                    output.push(b',');
                }
                output.extend(serde_json::to_vec(key).expect("JSON key is serializable"));
                output.push(b':');
                output.extend(canonical_json_bytes(item));
            }
            output.push(b'}');
            output
        }
    }
}

pub fn canonical_json_sha256(value: &Value) -> String {
    format!("{:x}", Sha256::digest(canonical_json_bytes(value)))
}

pub(crate) fn validate_runtime_generation_sha256(value: &str) -> Result<()> {
    validate_sha256(value, "runtime_generation_sha256")
}

fn validate_sha256(value: &str, field: &str) -> Result<()> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        bail!("{field} must be a lowercase 64-character SHA-256 digest");
    }
    Ok(())
}

fn validate_prefixed_sha256(value: &str, field: &str) -> Result<()> {
    let digest = value
        .strip_prefix("sha256:")
        .ok_or_else(|| anyhow::anyhow!("{field} must use the sha256:<hex> form"))?;
    validate_sha256(digest, field)
}

/// Per-run manifest, written as `runs/<run_id>/run_manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsRunManifest {
    pub run_id: String,
    pub status: RunStatus,
    pub study_kind: String,
    pub backend: String,
    pub precision: String,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    pub total_steps: u64,
    pub total_time_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_state_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_checkpoint_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_index_ref: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    Paused,
    Completed,
    Failed,
    Interrupted,
}

// ── Checkpoint ─────────────────────────────────────────────────────────

/// Checkpoint descriptor, written as `runs/<run>/checkpoints/<cp>/checkpoint.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsCheckpoint {
    pub checkpoint_id: String,
    pub run_id: String,
    pub created_at: DateTime<Utc>,
    pub step: u64,
    pub time_s: f64,
    pub dt: f64,

    /// Compatibility fingerprints for determining restore class.
    pub compatibility: CheckpointCompatibility,

    /// Reference to serialized common state (fields, energies).
    pub common_state_ref: String,
    /// Reference to integrator state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrator_ref: Option<String>,
    /// Reference to RNG state (for stochastic LLG / thermal noise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rng_ref: Option<String>,
    /// Reference to backend-specific restart payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend_state_ref: Option<String>,
    /// References to serialized field tensors (CAS object IDs).
    pub field_refs: Vec<FieldRef>,
}

impl FmsCheckpoint {
    pub fn new(run_id: &str, step: u64, time_s: f64, dt: f64) -> Self {
        let cp_id = format!("cp-{:06}-{}", step, uuid::Uuid::new_v4());
        Self {
            checkpoint_id: cp_id.clone(),
            run_id: run_id.into(),
            created_at: Utc::now(),
            step,
            time_s,
            dt,
            compatibility: CheckpointCompatibility::default(),
            common_state_ref: format!("runs/{run_id}/checkpoints/{cp_id}/common_state.json"),
            integrator_ref: None,
            rng_ref: None,
            backend_state_ref: None,
            field_refs: Vec::new(),
        }
    }
}

/// Hashes and signatures for determining the restore class.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointCompatibility {
    /// ABI tag for exact resume matching, e.g. `"fullmag.fdm.cpu.llg.v1"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart_abi: Option<String>,
    /// Hash of the normalized ProblemIR.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem_hash: Option<String>,
    /// Hash of the execution plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_hash: Option<String>,
    /// Version of the state schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_schema_version: Option<String>,
    /// Engine identifier (e.g. `"fullmag-engine-cpu"`, `"fullmag-fem-sys-gpu"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_id: Option<String>,
    /// Runtime family (cpu / cuda / hip / …)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_family: Option<String>,
    /// Numerical precision (`"f32"` or `"f64"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precision: Option<String>,
    /// Study kind tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub study_kind: Option<String>,
    /// Mesh/grid deterministic signature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discretization_signature: Option<String>,
    /// Layout of field vectors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_layout_signature: Option<String>,
}

// ── Common solver state ────────────────────────────────────────────────

/// Snapshot of common solver state saved alongside a checkpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommonSolverState {
    pub step: u64,
    pub time_s: f64,
    pub dt: f64,
    pub energies: SolverEnergies,
    /// Magnetization as flat `[mx, my, mz, …]` or object refs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetization_ref: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SolverEnergies {
    #[serde(default)]
    pub exchange: f64,
    #[serde(default)]
    pub demag: f64,
    #[serde(default)]
    pub zeeman: f64,
    #[serde(default)]
    pub anisotropy: f64,
    #[serde(default)]
    pub dmi: f64,
    #[serde(default)]
    pub rotated_dmi: f64,
    #[serde(default)]
    pub total: f64,
}


pub const FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V4: &str = "study_output_manifest.v4";
pub const FMS_OBSERVATION_SOURCE_SCHEMA_V2: &str = "observation_source.v2";
pub const FMS_OUTPUT_HISTORY_INDEX_SCHEMA: &str = "study_output_history_index.v1";
pub const FMS_OUTPUT_HISTORY_PAGE_SCHEMA: &str = "study_output_history_page.v1";
pub const MAX_OUTPUT_HISTORY_METADATA_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_OUTPUT_HISTORY_PAGE_SAMPLES: usize = 8192;
pub const MAX_OUTPUT_HISTORY_PAGES: usize = 16384;
pub const FMS_ACCEPTED_TERMINAL_LAYOUT_ARTIFACT_TYPE: &str = "accepted_terminal_magnetization_layout";
pub const FMS_ACCEPTED_SCALAR_HISTORY_INDEX_ARTIFACT_TYPE: &str = "accepted_scalar_history_index";
pub const FMS_ACCEPTED_SCALAR_HISTORY_PAGE_ARTIFACT_TYPE: &str = "accepted_scalar_history_page";
pub const FMS_ACCEPTED_PRIMARY_ARTIFACT_TYPE: &str = "accepted_primary_carrier";
pub const FMS_OUTPUT_HISTORY_INDEX_ARTIFACT_TYPE: &str = "output_history_index";
pub const FMS_OUTPUT_HISTORY_PAGE_ARTIFACT_TYPE: &str = "output_history_page";
pub const FMS_OUTPUT_HISTORY_SAMPLE_ARTIFACT_TYPE: &str = "output_history_sample";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsPublishedCarrierV2 {
    pub carrier_id: String,
    pub value_digest: String,
    pub codec_id: String,
    pub codec_version: String,
    pub preimage_sha256: String,
    pub byte_count: u64,
    pub artifact_id: String,
    pub object_ref: String,
    pub content_sha256: String,
}

impl FmsPublishedCarrierV2 {
    pub fn validate(&self) -> Result<()> {
        crate::repository_path::validate_store_id(&self.artifact_id)?;
        if !fullmag_quantities::is_canonical_sha256(&self.value_digest)
            || self.byte_count == 0 || self.codec_version != "v1"
        { bail!("invalid published primary carrier"); }
        validate_sha256(&self.preimage_sha256, "primary preimage SHA")?;
        if self.preimage_sha256 != self.object_ref || self.object_ref != self.content_sha256 {
            bail!("primary carrier raw identity differs");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsObservationSourceDescriptorV2 {
    pub schema_version: String,
    pub adapter_id: String,
    pub accepted_state_ref: fullmag_quantities::AcceptedStateRef,
    pub snapshot_schema_version: String,
    pub snapshot_artifact_id: String,
    pub snapshot_object_ref: String,
    pub state_codec_id: String,
    pub state_codec_version: String,
    pub state_artifact_id: String,
    pub state_object_ref: String,
    pub grid_cells: [u32; 3],
    pub quantity_ids: Vec<String>,
    pub primary_carriers: Vec<FmsPublishedCarrierV2>,
}

impl FmsObservationSourceDescriptorV2 {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_OBSERVATION_SOURCE_SCHEMA_V2
            || self.adapter_id != "fdm_cpu_observation.v2"
            || self.snapshot_schema_version != "fullmag.fdm.cpu.accepted-state-snapshot.v2"
            || self.state_codec_id != FMS_OBSERVATION_STATE_CODEC_ID || self.state_codec_version != "v1"
            || self.quantity_ids != ["m"] || self.primary_carriers.len() != 4
        { bail!("invalid terminal observation descriptor v2"); }
        self.accepted_state_ref.validate().map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let mut artifacts = BTreeSet::new();
        for (id, reference) in [(&self.snapshot_artifact_id, &self.snapshot_object_ref),
            (&self.state_artifact_id, &self.state_object_ref)] {
            crate::repository_path::validate_store_id(id)?;
            validate_sha256(reference, "observation v2 object_ref")?;
            if !artifacts.insert(id) { bail!("duplicate terminal observation artifact id"); }
        }
        self.grid_cells.iter().try_fold(1_u64, |n, &width| {
            if width == 0 { return None; } n.checked_mul(u64::from(width))
        }).context("invalid terminal observation grid")?;
        let expected = [
            ("fdm.cpu.coupled-m3-checkpoint-digest.v1", "fullmag.fdm.coupled_checkpoint"),
            ("fdm.cpu.frozen-activation-set-digest.v1", "fullmag.fdm.frozen_activation_set"),
            ("fdm.cpu.frozen-constraint-state-digest.v1", "fullmag.fdm.frozen_primary_preimage"),
            ("fdm.cpu.transactional-state-digest.v1", "fullmag.fdm.engine_accepted_preimage"),
        ];
        for (carrier, (id, codec)) in self.primary_carriers.iter().zip(expected) {
            carrier.validate()?;
            if carrier.carrier_id != id || carrier.codec_id != codec || !artifacts.insert(&carrier.artifact_id) {
                bail!("terminal carrier roles or identities differ");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FmsHistoryCollection { Scalar, Field, DefaultScalar }

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FmsOutputSampleCause {
    Initial,
    Final,
    DefaultScalar,
    Scheduled { output_index: u64, schedule_index: u64 },
}

/// Shared claim-qualified identity used by the terminal publisher and cold readers.
/// The role must contain no owner fields; raw CAS identity remains independent.
#[doc(hidden)]
pub fn terminal_publication_artifact_id(
    run_id:&str, task_id:&str, attempt_id:&str, ownership_epoch:u64,
    artifact_type:&str, role:&serde_json::Value, object_ref:&str,
) -> Result<String> {
    let mut identity=role.as_object().ok_or_else(||anyhow::anyhow!("terminal publication role must be an object"))?.clone();
    for (key,value) in [("run_id",serde_json::json!(run_id)),("task_id",serde_json::json!(task_id)),
        ("attempt_id",serde_json::json!(attempt_id)),("ownership_epoch",serde_json::json!(ownership_epoch)),
        ("artifact_type",serde_json::json!(artifact_type)),("object_ref",serde_json::json!(object_ref))] {
        if identity.insert(key.into(),value).is_some() {bail!("terminal publication role overrides its owner");}
    }
    Ok(format!("artifact-{}",crate::canonical_json_sha256(&serde_json::Value::Object(identity))))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsOutputHistorySample {
    pub ordinal: u64,
    pub step: u64,
    pub time_s: f64,
    pub solver_dt_s: f64,
    pub causes: Vec<FmsOutputSampleCause>,
    pub payload_codec_id: String,
    pub payload_codec_version: String,
    pub artifact_id: String,
    pub object_ref: String,
    pub content_sha256: String,
    pub byte_count: u64,
}

impl FmsOutputHistorySample {
    pub fn validate(&self) -> Result<()> {
        if !self.time_s.is_finite() || !self.solver_dt_s.is_finite() || self.solver_dt_s < 0.0
            || self.byte_count == 0 || self.causes.is_empty()
            || self.causes.iter().collect::<BTreeSet<_>>().len() != self.causes.len()
            || self.payload_codec_version != "v1"
            || !matches!(self.payload_codec_id.as_str(), "fullmag.runner.field_snapshot_json" | "fullmag.runner.scalar_csv_row")
        { bail!("invalid output history sample metadata"); }
        crate::repository_path::validate_store_id(&self.artifact_id)?;
        validate_sha256(&self.object_ref, "history sample object_ref")?;
        if self.object_ref != self.content_sha256 { bail!("history sample raw identity differs"); }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsOutputHistoryPage {
    pub schema_version: String,
    pub stream_id: String,
    pub first_ordinal: u64,
    pub samples: Vec<FmsOutputHistorySample>,
}

impl FmsOutputHistoryPage {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_OUTPUT_HISTORY_PAGE_SCHEMA
            || self.stream_id.trim().is_empty() || self.samples.is_empty()
            || self.samples.len() > MAX_OUTPUT_HISTORY_PAGE_SAMPLES
        { bail!("invalid output history page"); }
        for (index, sample) in self.samples.iter().enumerate() {
            sample.validate()?;
            if self.first_ordinal.checked_add(index as u64) != Some(sample.ordinal) {
                bail!("output history page ordinal gap");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsOutputHistoryPageBinding {
    pub first_ordinal: u64,
    pub sample_count: u64,
    pub artifact_id: String,
    pub object_ref: String,
    pub content_sha256: String,
    pub byte_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsOutputHistoryIndex {
    pub schema_version: String,
    pub stream_id: String,
    pub collection: FmsHistoryCollection,
    pub quantity_id: String,
    pub unit: String,
    pub sample_count: u64,
    pub pages: Vec<FmsOutputHistoryPageBinding>,
}

impl FmsOutputHistoryIndex {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != FMS_OUTPUT_HISTORY_INDEX_SCHEMA
            || self.stream_id.trim().is_empty() || self.quantity_id.trim().is_empty()
            || self.unit.trim().is_empty() || self.collection == FmsHistoryCollection::DefaultScalar
            || self.pages.len() > MAX_OUTPUT_HISTORY_PAGES
        { bail!("invalid output history index"); }
        let mut ordinal = 0_u64;
        let mut ids = BTreeSet::new();
        for page in &self.pages {
            crate::repository_path::validate_store_id(&page.artifact_id)?;
            validate_sha256(&page.object_ref, "history page object_ref")?;
            if page.first_ordinal != ordinal || page.sample_count == 0
                || page.sample_count > MAX_OUTPUT_HISTORY_PAGE_SAMPLES as u64
                || page.object_ref != page.content_sha256 || page.byte_count == 0
                || page.byte_count > MAX_OUTPUT_HISTORY_METADATA_BYTES || !ids.insert(&page.artifact_id)
            { bail!("invalid output history page binding"); }
            ordinal = ordinal.checked_add(page.sample_count).context("history count overflow")?;
        }
        if ordinal != self.sample_count { bail!("output history count differs from pages"); }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsOutputHistoryIndexBinding {
    pub stream_id: String,
    pub artifact_id: String,
    pub object_ref: String,
    pub content_sha256: String,
    pub byte_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FmsHistoryProjection {
    Field,
    ScalarColumn { column_index: u64, column_name: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsHistoryCoverage {
    pub collection: FmsHistoryCollection,
    #[serde(deserialize_with = "required_history_option")]
    pub output_index: Option<u64>,
    #[serde(deserialize_with = "required_history_option")]
    pub schedule_index: Option<u64>,
    pub name: String,
    pub history_stream_id: String,
    pub projection: FmsHistoryProjection,
    pub sample_count: u64,
    #[serde(deserialize_with = "required_history_option")]
    pub first_sample_time_s: Option<f64>,
    #[serde(deserialize_with = "required_history_option")]
    pub last_sample_time_s: Option<f64>,
}

fn required_history_option<'de, D, T>(deserializer: D) -> std::result::Result<Option<T>, D::Error>
where D: serde::Deserializer<'de>, T: Deserialize<'de> { Option::deserialize(deserializer) }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsOutputHistoryCursor {
    pub output_index: u64,
    pub schedule_index: u64,
    pub name: String,
    pub every_seconds: f64,
    pub next_time: f64,
    #[serde(deserialize_with = "required_history_option")]
    pub last_sampled_time: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsOutputCoverage {
    pub schema_version: String,
    pub origin_s: f64,
    pub configuration_sha256: String,
    pub scalar_schedules: Vec<FmsOutputHistoryCursor>,
    pub field_schedules: Vec<FmsOutputHistoryCursor>,
    #[serde(deserialize_with = "required_history_option")]
    pub default_scalar_last_sampled_time_s: Option<f64>,
    pub initial_sample_committed: bool,
    pub final_sample_committed: bool,
    pub streams: Vec<FmsHistoryCoverage>,
}

/// This first terminal-publication version deliberately accepts only null.
/// A future prefix implementation must add its actual typed source binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FmsRequiredNull;
impl<'de> Deserialize<'de> for FmsRequiredNull {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        <()>::deserialize(deserializer)?;
        Ok(Self)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmsStudyOutputManifestV4 {
    pub schema_version: String,
    pub run_id: String,
    pub task_id: String,
    pub step_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub accepted_state_ref: fullmag_quantities::AcceptedStateRef,
    pub observation_source: FmsObservationSourceDescriptorV2,
    pub outputs: Vec<FmsStudyOutputManifestEntry>,
    pub publication_kind: String,
    pub historical_prefix: FmsRequiredNull,
    pub coverage: FmsOutputCoverage,
    pub histories: Vec<FmsOutputHistoryIndexBinding>,
}

impl FmsStudyOutputManifestV4 {
    /// Legacy projection is for common output identities only, not observation admission.
    pub fn output_projection(&self) -> FmsStudyOutputManifest {
        FmsStudyOutputManifest {
            schema_version: FMS_STUDY_OUTPUT_MANIFEST_SCHEMA.into(),
            run_id: self.run_id.clone(), task_id: self.task_id.clone(), step_id: self.step_id.clone(),
            attempt_id: self.attempt_id.clone(), ownership_epoch: self.ownership_epoch,
            accepted_state_ref: Some(self.accepted_state_ref.clone()), observation_source: None,
            outputs: self.outputs.clone(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        self.output_projection().validate()?;
        self.observation_source.validate()?;
        if self.schema_version != FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V4 || self.publication_kind != "completed"
            || self.accepted_state_ref != self.observation_source.accepted_state_ref
            || self.accepted_state_ref.generation.runtime_epoch != self.ownership_epoch
            || self.coverage.schema_version != "study_output_coverage.v1"
            || !self.coverage.origin_s.is_finite()
        { bail!("invalid terminal manifest v4 identity or publication kind"); }
        validate_sha256(&self.coverage.configuration_sha256, "output configuration hash")?;
        let mut ids: BTreeSet<&str> = self.outputs.iter().map(|entry| entry.artifact_id.as_str()).collect();
        for id in [&self.observation_source.snapshot_artifact_id, &self.observation_source.state_artifact_id] {
            if !ids.insert(id.as_str()) { bail!("duplicate terminal manifest artifact id"); }
        }
        for carrier in &self.observation_source.primary_carriers {
            if !ids.insert(carrier.artifact_id.as_str()) { bail!("duplicate terminal primary artifact id"); }
        }
        let mut streams = BTreeSet::new();
        for index in &self.histories {
            crate::repository_path::validate_store_id(&index.artifact_id)?;
            validate_sha256(&index.object_ref, "history index object_ref")?;
            if index.stream_id.trim().is_empty() || !streams.insert(index.stream_id.as_str())
                || !ids.insert(index.artifact_id.as_str()) || index.object_ref != index.content_sha256
                || index.byte_count == 0 || index.byte_count > MAX_OUTPUT_HISTORY_METADATA_BYTES
            { bail!("invalid terminal history index binding"); }
        }
        let mut keys = BTreeSet::new();
        for coverage in &self.coverage.streams {
            if !streams.contains(coverage.history_stream_id.as_str())
                || !keys.insert((coverage.collection, coverage.output_index, coverage.schedule_index, coverage.name.as_str()))
                || match coverage.collection {
                    FmsHistoryCollection::DefaultScalar => coverage.output_index.is_some() || coverage.schedule_index.is_some(),
                    FmsHistoryCollection::Scalar | FmsHistoryCollection::Field => coverage.output_index.is_none() || coverage.schedule_index.is_none(),
                }
                || if coverage.sample_count == 0 {
                    coverage.first_sample_time_s.is_some() || coverage.last_sample_time_s.is_some()
                } else { coverage.first_sample_time_s.is_none() || coverage.last_sample_time_s.is_none() }
                || coverage.first_sample_time_s.zip(coverage.last_sample_time_s).is_some_and(|(first, last)| first > last)
                || coverage.first_sample_time_s.is_some_and(|time| !time.is_finite())
                || coverage.last_sample_time_s.is_some_and(|time| !time.is_finite())
            { bail!("invalid terminal stream coverage metadata"); }
        }
        if streams.iter().any(|stream| !self.coverage.streams.iter().any(|coverage| coverage.history_stream_id == *stream)) {
            bail!("terminal history root is missing its coverage projection");
        }
        let has_samples = self.coverage.initial_sample_committed || self.coverage.final_sample_committed
            || self.coverage.default_scalar_last_sampled_time_s.is_some()
            || self.coverage.scalar_schedules.iter().chain(&self.coverage.field_schedules)
                .any(|cursor| cursor.last_sampled_time.is_some());
        if has_samples && !self.coverage.streams.iter().any(|coverage| coverage.sample_count > 0) {
            bail!("terminal committed sample flags have empty coverage");
        }
        for cursor in self.coverage.scalar_schedules.iter().chain(&self.coverage.field_schedules) {
            if !cursor.every_seconds.is_finite() || cursor.every_seconds <= 0.0
                || !cursor.next_time.is_finite()
                || cursor.last_sampled_time.is_some_and(|time| !time.is_finite())
            { bail!("invalid terminal output cursor"); }
        }
        if self.coverage.default_scalar_last_sampled_time_s.is_some_and(|time| !time.is_finite()) {
            bail!("invalid terminal default scalar clock");
        }
        Ok(())
    }
}

// ── Tensor descriptor ──────────────────────────────────────────────────

/// Describes a binary tensor stored in the CAS object store.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TensorDescriptor {
    pub format: String,
    pub name: String,
    pub dtype: TensorDtype,
    pub shape: Vec<usize>,
    pub logical_axes: Vec<String>,
    pub endian: String,
    /// CAS object refs for each chunk.
    pub chunks: Vec<TensorChunk>,
    /// Optional producer metadata, immutable under the tensor root CAS identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_binding: Option<crate::solution_tensor_field::TensorFieldBinding>,
}

impl TensorDescriptor {
    pub fn new_f64(name: &str, shape: Vec<usize>, axes: Vec<String>) -> Self {
        Self {
            format: "fullmag.tensor.v1".into(),
            name: name.into(),
            dtype: TensorDtype::F64,
            shape,
            logical_axes: axes,
            endian: "little".into(),
            chunks: Vec::new(),
            field_binding: None,
        }
    }

    pub fn total_elements(&self) -> usize {
        self.shape.iter().product()
    }

    pub fn total_bytes(&self) -> usize {
        self.total_elements() * self.dtype.byte_size()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TensorDtype {
    U8,
    I32,
    U32,
    F32,
    F64,
}

impl TensorDtype {
    pub fn byte_size(self) -> usize {
        match self {
            TensorDtype::U8 => 1,
            TensorDtype::I32 | TensorDtype::U32 | TensorDtype::F32 => 4,
            TensorDtype::F64 => 8,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TensorChunk {
    pub object_ref: String,
    /// Byte offset in the complete decoded tensor (not an element index).
    pub offset: usize,
    /// Exact number of bytes in this CAS object and its tensor range.
    pub length: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

// ── Field reference ────────────────────────────────────────────────────

/// A named reference to a serialized field in the archive.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldRef {
    pub name: String,
    pub role: FieldRole,
    pub tensor_descriptor_ref: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldRole {
    Primary,
    ResumeAux,
    DerivedCached,
    Rebuildable,
    PreviewOnly,
}

// ── Backend-specific payload ───────────────────────────────────────────

/// Envelope for backend restart payloads.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendStatePayload {
    pub format: String,
    pub backend_family: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrator_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrator_state: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rng_state: Option<RngState>,
    /// Arbitrary additional state the backend needs.
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub extra: serde_json::Value,
}

/// Counter-based RNG state for reproducible thermal noise.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RngState {
    pub global_seed: u64,
    pub stream_family: String,
    pub counter_base: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub substream_per_cell: Option<bool>,
    pub last_consumed_nonce: u64,
}

// ── Compatibility inspection ───────────────────────────────────────────

/// Result of inspecting a `.fms` file before committing to open it.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SessionInspection {
    pub format_version: String,
    pub session_id: String,
    pub name: String,
    pub profile: SaveProfile,
    pub created_by_version: String,
    pub created_at: DateTime<Utc>,
    pub saved_at: DateTime<Utc>,
    pub run_count: usize,
    pub latest_checkpoint: Option<CheckpointSummary>,
    pub restore_class: RestoreClass,
    pub warnings: Vec<String>,
    pub total_size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CheckpointSummary {
    pub checkpoint_id: String,
    pub step: u64,
    pub time_s: f64,
    pub study_kind: String,
}

// ── File lock ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionFileLock {
    pub session_id: String,
    pub host: String,
    pub pid: u32,
    pub locked_at: DateTime<Utc>,
    pub user: String,
}

// ── Artifact index ─────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactIndex {
    pub entries: Vec<ArtifactIndexEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactIndexEntry {
    pub logical_path: String,
    pub artifact_type: String,
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_ref: Option<String>,
    pub required: bool,
}

// ── UI / project state placeholders ────────────────────────────────────

/// Serialized UI state snapshot (panel layout, tabs, selections, camera).
/// Stored as an opaque JSON document for forward compatibility.
pub type UiStateSnapshot = serde_json::Value;

/// Serialized scene document. Stored as opaque JSON.
pub type SceneDocumentSnapshot = serde_json::Value;

/// Serialized script builder state. Stored as opaque JSON.
pub type ScriptBuilderSnapshot = serde_json::Value;

/// Serialized model builder graph. Stored as opaque JSON.
pub type ModelBuilderGraphSnapshot = serde_json::Value;

#[cfg(test)]
mod graph_schema_tests {
    use super::*;

    #[test]
    fn graph_control_records_reject_untracked_reference_fields() {
        let mut task = serde_json::json!({"task_id": "task", "input_fingerprint": "a".repeat(64),
            "lifecycle": "queued"});
        assert!(serde_json::from_value::<FmsTaskCatalogEntry>(task.clone()).is_ok());
        task["hidden_object_ref"] = serde_json::json!("a".repeat(64));
        assert!(serde_json::from_value::<FmsTaskCatalogEntry>(task).is_err());
        let mut artifact = serde_json::json!({"artifact_id": "artifact", "task_id": "task",
            "attempt_id": "attempt", "ownership_epoch": 1, "logical_path": "state",
            "artifact_type": "state", "content_sha256": "a".repeat(64),
            "status": "published", "required": false});
        assert!(serde_json::from_value::<FmsArtifactCatalogEntry>(artifact.clone()).is_ok());
        artifact["hidden_object_ref"] = serde_json::json!("b".repeat(64));
        assert!(serde_json::from_value::<FmsArtifactCatalogEntry>(artifact).is_err());
        let state = serde_json::json!({"step": 0, "time_s": 0.0, "dt": 1.0,
            "energies": {}, "hidden_object_ref": "a".repeat(64)});
        assert!(serde_json::from_value::<CommonSolverState>(state).is_err());
        let index = serde_json::json!({"entries": [], "hidden_object_ref": "a".repeat(64)});
        assert!(serde_json::from_value::<ArtifactIndex>(index).is_err());
        let entry = serde_json::json!({"logical_path": "field", "artifact_type": "state",
            "size_bytes": 0, "required": false, "hidden_object_ref": "a".repeat(64)});
        assert!(serde_json::from_value::<ArtifactIndexEntry>(entry).is_err());
        let state = serde_json::json!({"step": 0, "time_s": 0.0, "dt": 1.0,
            "energies": {"hidden_object_ref": "a".repeat(64)}});
        assert!(serde_json::from_value::<CommonSolverState>(state).is_err());
        let backend = serde_json::json!({"format": "fullmag.backend_state.v1",
            "backend_family": "fdm", "extra": {"step": 0},
            "hidden_object_ref": "a".repeat(64)});
        assert!(serde_json::from_value::<BackendStatePayload>(backend).is_err());
    }
}

#[cfg(test)]
mod closed_loop_preparation_identity_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn closed_loop_envelope_requires_session_derived_task_preparation_id() {
        let run_id="run-inspection";
        let step_id=format!("script-execution-{}","b".repeat(64));
        let task_id=task_id_for_study_step(run_id,&step_id).unwrap();
        assert_ne!(task_id,step_id);
        let problem_fingerprint=format!("sha256:{}","c".repeat(64));
        let plan=json!({"schema_version":"closed_loop_preparation_plan.v1", "source":{"schema_version":"accepted_run_preparation_source.v1","run_id":run_id,"step_id":step_id,"problem_fingerprint":problem_fingerprint,"specification_fingerprint":format!("sha256:{}","d".repeat(64))},"problem_fingerprint":problem_fingerprint,"carrier_fingerprint":format!("sha256:{}","e".repeat(64)),"operation_fingerprint":format!("sha256:{}","f".repeat(64)),"source_mesh_fingerprint":format!("sha256:{}","a".repeat(64))});
        let plan_fingerprint=format!("sha256:{}",canonical_json_sha256(&plan));
        // Metadata-only session fixture; application still requires genuine native mesh evidence.
        let payload=|preparation_id:&str|json!({"schema_version":"closed_loop_preparation_receipt.v1","preparation_id":preparation_id,"plan_fingerprint":plan_fingerprint,"plan":plan,"native":{}});
        let wrong=format!("prep-{step_id}");
        assert!(FmsTaskPreparationReceipt::new(run_id,step_id.clone(),"a".repeat(64),wrong.clone(),plan_fingerprint.clone(),payload(&wrong)).is_err());
        let expected=format!("prep-{task_id}");
        let expected_payload=payload(&expected);
        let receipt=FmsTaskPreparationReceipt::new(run_id,step_id,"a".repeat(64),expected.clone(),plan_fingerprint,expected_payload).unwrap();
        assert_eq!(receipt.task_id,task_id);assert_eq!(receipt.preparation_id,expected);receipt.validate().unwrap();
        let anchor = FmsPreparationReceipt::new(
            &receipt.preparation_id, &receipt.run_id,
            &receipt.plan_fingerprint, receipt.payload.clone(),
        );
        anchor.validate().unwrap();
        let cold: FmsPreparationReceipt = serde_json::from_slice(
            &serde_json::to_vec(&anchor).unwrap(),
        ).unwrap();
        cold.validate().unwrap();
        assert!(cold.same_immutable_payload(&anchor));
        let mut wrong_preparation = anchor.payload.clone();
        wrong_preparation["preparation_id"] = json!("prep-foreign");
        assert!(FmsPreparationReceipt::new(
            &anchor.preparation_id, &anchor.run_id, &anchor.plan_fingerprint, wrong_preparation,
        ).validate().is_err());
        let mut wrong_fingerprint = anchor.payload.clone();
        wrong_fingerprint["plan_fingerprint"] = json!(format!("sha256:{}", "1".repeat(64)));
        assert!(FmsPreparationReceipt::new(
            &anchor.preparation_id, &anchor.run_id, &anchor.plan_fingerprint, wrong_fingerprint,
        ).validate().is_err());
        let foreign = FmsPreparationReceipt::new(
            &anchor.preparation_id, "run-foreign", &anchor.plan_fingerprint, anchor.payload.clone(),
        );
        assert!(foreign.validate().is_err());
        let mut forged = anchor.payload.clone();
        forged["plan"]["carrier_fingerprint"] = json!(format!("sha256:{}", "0".repeat(64)));
        assert!(FmsPreparationReceipt::new(
            &anchor.preparation_id, &anchor.run_id, &anchor.plan_fingerprint, forged,
        ).validate().is_err());
        let mut unknown = anchor.payload.clone();
        unknown["schema_version"] = json!("closed_loop_preparation_receipt.v99");
        assert!(FmsPreparationReceipt::new(
            &anchor.preparation_id, &anchor.run_id, &anchor.plan_fingerprint, unknown,
        ).validate().is_err());
    }
}

#[cfg(test)]
mod retained_current_preparation_identity_tests {
    use super::*;
    use serde_json::json;

    fn payload() -> (FmsRunIntent, Value) {
        let intent = FmsRunIntent::new("run-resampled", "retained-identity-test",
            json!({"run_id":"run-resampled", "snapshot":{"project_id":"project-source"}}));
        let hash = |byte: &str| format!("sha256:{}", byte.repeat(64));
        let cas = |byte: &str| json!({"object_ref":byte.repeat(64), "byte_count":64});
        let task_id = task_id_for_study_step(&intent.run_id, "inspection-step").unwrap();
        let plan = json!({
            "schema_version":"retained_current_preparation_plan.v1",
            "source":{"schema_version":"accepted_run_preparation_source.v1",
                "run_id":intent.run_id,"step_id":"inspection-step",
                "specification_fingerprint":format!("sha256:{}",canonical_json_sha256(&intent.specification)),
                "problem_fingerprint":hash("a")},
            "problem_fingerprint":hash("a"), "carrier_fingerprint":hash("b"),
            "operation_fingerprint":hash("c"), "sampling_fingerprint":hash("d"),
            "stage_id":"new-h-stage", "port_mode_id":"port-signal", "output_id":"resampled-h",
            "parent":{"owner":{"project_id":"project-source", "run_id":"run-historical",
                "study_step_id":"source-step", "native_stage_id":"source-stage",
                "task_id":"task-historical", "attempt_id":"attempt-historical", "ownership_epoch":"2",
                "artifact_id":"inspection-parent", "package":cas("e"),
                "package_codec_id":"fullmag.antenna.closed_loop_bundle", "package_codec_version":"v1",
                "manifest_schema":"antenna_field_solution.v2", "output_manifest_artifact_id":"output-manifest",
                "output_manifest":cas("f")},
                "source":{"prepared_execution_digest":hash("1"), "accepted_charge_field_digest":hash("2"),
                    "accepted_source_state_digest":hash("3"), "view_identity_digest":hash("4"),
                    "current_balance_certificate_digest":hash("5")}, "evidence_capsule":cas("6")}
        });
        let payload = json!({"schema_version":"retained_current_preparation_receipt.v1",
            "preparation_id":format!("prep-{task_id}"),
            "plan_fingerprint":format!("sha256:{}",canonical_json_sha256(&plan)), "plan":plan});
        (intent, payload)
    }

    fn envelope(mut payload: Value) -> Result<FmsTaskPreparationReceipt> {
        // Rehash mutations so semantic envelope fences, rather than stale hashes, are exercised.
        payload["plan_fingerprint"] = json!(format!("sha256:{}", canonical_json_sha256(&payload["plan"])));
        FmsTaskPreparationReceipt::new("run-resampled", "inspection-step", "a".repeat(64),
            payload["preparation_id"].as_str().unwrap(),
            payload["plan_fingerprint"].as_str().unwrap(), payload.clone())
    }

    #[test]
    fn retained_current_identity_keeps_historical_parent_and_cold_anchor() {
        let (intent, payload) = payload();
        let receipt = envelope(payload).unwrap();
        receipt.validate_for_run_intent(&intent).unwrap();
        assert_ne!(receipt.run_id, receipt.payload["plan"]["parent"]["owner"]["run_id"].as_str().unwrap());
        let anchor = FmsPreparationReceipt::new(&receipt.preparation_id, &receipt.run_id,
            &receipt.plan_fingerprint, receipt.payload.clone());
        anchor.validate().unwrap();
        let cold: FmsPreparationReceipt = serde_json::from_slice(&serde_json::to_vec(&anchor).unwrap()).unwrap();
        cold.validate().unwrap();
        assert!(anchor.same_immutable_payload(&cold));
        let mut foreign = receipt.payload.clone();
        foreign["plan"]["parent"]["owner"]["project_id"] = json!("project-foreign");
        assert!(envelope(foreign).unwrap().validate_for_run_intent(&intent).is_err());
    }

    #[test]
    fn retained_asset_identity_uses_own_schema_and_actual_immutable_input_closure() {
        let (mut intent, mut payload) = payload();
        let asset_id = format!("script-file-{}", "7".repeat(64));
        let asset_hash = "8".repeat(64);
        intent.specification["immutable_assets"] = json!([{ "asset_id":asset_id, "content_sha256":asset_hash }]);
        intent.asset_object_refs.insert(asset_id.clone(), asset_hash.clone());
        intent.payload_sha256 = canonical_json_sha256(&intent.specification);
        payload["schema_version"] = json!("retained_asset_field_preparation_receipt.v1");
        payload["plan"]["schema_version"] = json!("retained_asset_field_preparation_plan.v1");
        payload["plan"]["source"]["specification_fingerprint"] = json!(format!("sha256:{}", intent.payload_sha256));
        payload["plan"]["preparation_asset"] = json!({"asset_id":asset_id, "content_sha256":asset_hash});
        let historical_task = task_id_for_study_step("run-historical", "source-step").unwrap();
        payload["plan"]["parent"]["owner"]["task_id"] = json!(historical_task);
        payload["plan"]["source_preparation"] = json!({
            "receipt_schema_version":"task_preparation_receipt.v1", "run_id":"run-historical",
            "task_id":historical_task, "step_id":"source-step", "input_fingerprint":"1".repeat(64),
            "preparation_id":format!("prep-{historical_task}"), "plan_fingerprint":format!("sha256:{}","2".repeat(64)),
            "payload_sha256":"3".repeat(64), "receipt_sha256":"4".repeat(64)});
        let receipt = envelope(payload.clone()).unwrap();
        receipt.validate_for_run_intent(&intent).unwrap();
        FmsPreparationReceipt::new(&receipt.preparation_id, &receipt.run_id,
            &receipt.plan_fingerprint, receipt.payload.clone()).validate().unwrap();
        let mut relabeled = payload.clone(); relabeled["schema_version"] = json!("retained_current_preparation_receipt.v1");
        assert!(envelope(relabeled).is_err());
        for field in ["receipt_sha256", "task_id", "receipt_schema_version"] {
            let mut changed = payload.clone(); changed["plan"]["source_preparation"][field] = json!("invalid");
            assert!(envelope(changed).is_err());
        }
        let mut wrong_asset = payload;
        wrong_asset["plan"]["preparation_asset"]["content_sha256"] = json!("9".repeat(64));
        assert!(envelope(wrong_asset).unwrap().validate_for_run_intent(&intent).is_err());
    }

    #[test]
    fn retained_current_identity_rejects_rehashed_shape_and_owner_changes() {
        let (_, payload) = payload();
        for (pointer, value) in [
            ("/native", json!({})),
            ("/plan/source/run_id", json!("run-foreign")),
            ("/plan/source/step_id", json!("foreign-step")),
            ("/plan/source/problem_fingerprint", json!(format!("sha256:{}", "b".repeat(64)))),
            ("/plan/sampling_fingerprint", json!("invalid")),
            ("/plan/stage_id", json!(" ")),
            ("/plan/parent/owner/ownership_epoch", json!("02")),
            ("/plan/parent/owner/package/object_ref", json!("not-a-digest")),
            ("/plan/parent/owner/package/byte_count", json!(0)),
            ("/plan/parent/source/view_identity_digest", json!("invalid")),
        ] {
            let mut changed = payload.clone();
            if pointer == "/native" { changed["native"] = value; }
            else { *changed.pointer_mut(pointer).unwrap() = value; }
            assert!(envelope(changed).is_err(), "accepted malformed envelope at {pointer}");
        }
    }
}

#[cfg(test)]
mod host_launch_binding_tests {
    use super::{
        FMS_HOST_LAUNCH_BINDING_SCHEMA, FMS_RESOURCE_LEASE_SCHEMA, FmsHostLaunchBinding,
        FmsResourceBudget, FmsResourceKind, FmsResourceLease, FmsResourceLeaseState,
    };
    use crate::host_resource_ledger::{
        HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1, HostResourceLedgerPolicy,
    };
    use chrono::Utc;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    fn absolute_test_root() -> PathBuf {
        #[cfg(windows)]
        {
            PathBuf::from(r"C:\fullmag\host-ledger")
        }
        #[cfg(not(windows))]
        {
            PathBuf::from("/tmp/fullmag-host-ledger")
        }
    }

    fn binding(ledger_root: PathBuf) -> FmsHostLaunchBinding {
        FmsHostLaunchBinding {
            schema_version: FMS_HOST_LAUNCH_BINDING_SCHEMA.into(),
            ledger_root,
            policy: HostResourceLedgerPolicy {
                schema_version: HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1.into(),
                host_id: "test-host".into(),
                topology_sha256: "a".repeat(64),
                revision: 1,
                owner_epoch: 1,
                total_budget: FmsResourceBudget {
                    cpu_millis: 1_000,
                    memory_bytes: 1_024,
                    gpu_memory_bytes: 0,
                    storage_bytes: 0,
                },
                gpu_vram_bytes_by_uuid: BTreeMap::new(),
                allowed_cpu_ids: BTreeSet::new(),
            },
            runtime_generation_sha256: None,
        }
    }

    fn lease(host_launch_binding: Option<FmsHostLaunchBinding>) -> FmsResourceLease {
        let now = Utc::now();
        FmsResourceLease {
            schema_version: FMS_RESOURCE_LEASE_SCHEMA.into(),
            resource_id: "cpu-0".into(),
            kind: FmsResourceKind::Cpu,
            budget: FmsResourceBudget {
                cpu_millis: 1_000,
                memory_bytes: 1_024,
                gpu_memory_bytes: 0,
                storage_bytes: 0,
            },
            run_id: "run".into(),
            task_id: "task".into(),
            attempt_id: "attempt".into(),
            ownership_epoch: 1,
            lease_token: "lease-token".into(),
            state: FmsResourceLeaseState::Active,
            acquired_at: now,
            heartbeat_at: now,
            heartbeat_sequence: 0,
            released_at: None,
            host_launch_binding,
        }
    }

    #[test]
    fn binding_validates_absolute_non_traversing_root_and_policy() {
        assert!(binding(absolute_test_root()).validate().is_ok());
        assert!(
            binding(PathBuf::from("relative/ledger"))
                .validate()
                .is_err()
        );
        assert!(
            binding(absolute_test_root().join("..").join("ledger"))
                .validate()
                .is_err()
        );

        let mut invalid_policy = binding(absolute_test_root());
        invalid_policy.policy.revision = 0;
        assert!(invalid_policy.validate().is_err());
    }

    #[test]
    fn absent_binding_stays_absent_and_binding_is_part_of_lease_identity() {
        let legacy = lease(None);
        let legacy_json = serde_json::to_value(&legacy).unwrap();
        assert!(legacy_json.get("host_launch_binding").is_none());
        let decoded: FmsResourceLease = serde_json::from_value(legacy_json).unwrap();
        assert!(decoded.host_launch_binding.is_none());

        let bound = lease(Some(binding(absolute_test_root())));
        assert!(bound.validate().is_ok());
        let bound_json = serde_json::to_value(&bound).unwrap();
        assert!(bound_json.get("host_launch_binding").is_some());
        let decoded_bound: FmsResourceLease = serde_json::from_value(bound_json).unwrap();
        assert_eq!(decoded_bound.host_launch_binding, bound.host_launch_binding);
        assert!(!legacy.identity_matches(&bound));
        assert!(bound.identity_matches(&bound.clone()));
    }
}

#[cfg(test)]
mod resolved_inputs_snapshot_tests {
    use super::{
        FMS_RESOLVED_INPUTS_SNAPSHOT_SCHEMA, FmsResolvedInputsSnapshot, canonical_json_sha256,
    };
    use serde_json::{Map, Value, json};
    use std::collections::BTreeSet;

    #[test]
    fn snapshot_round_trips_canonical_hash_and_rejects_tampering() {
        let inputs = json!({
            "step_output": {"source": "artifact-a", "content_sha256": "a".repeat(64)},
            "pinned": {"source": "artifact-b", "content_sha256": "b".repeat(64)}
        });
        let snapshot = FmsResolvedInputsSnapshot::new(inputs).unwrap();
        assert_eq!(snapshot.schema_version, FMS_RESOLVED_INPUTS_SNAPSHOT_SCHEMA);
        assert_eq!(
            snapshot.content_sha256,
            canonical_json_sha256(&snapshot.inputs)
        );

        let bytes = serde_json::to_vec(&snapshot).unwrap();
        let decoded: FmsResolvedInputsSnapshot = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded, snapshot);
        decoded.validate().unwrap();

        let mut tampered = decoded;
        tampered.inputs["pinned"]["source"] = json!("different-artifact");
        assert!(tampered.validate().is_err());
    }

    #[test]
    fn snapshot_bounds_entry_count_and_metadata_size() {
        let mut too_many = Map::new();
        for index in 0..=256 {
            too_many.insert(format!("port-{index}"), json!({}));
        }
        assert!(FmsResolvedInputsSnapshot::new(Value::Object(too_many)).is_err());

        let too_large = json!({"port": {"value": "x".repeat(128 * 1024)}});
        assert!(FmsResolvedInputsSnapshot::new(too_large).is_err());
    }

    #[test]
    fn snapshot_object_refs_follow_study_artifacts_not_content_hashes() {
        let inline_hash = "a".repeat(64);
        let artifact_hash = "b".repeat(64);
        let snapshot = FmsResolvedInputsSnapshot::new(json!({
            "inline": {
                "source": "input-data",
                "content_sha256": inline_hash,
                "study_artifact": null
            },
            "artifact": {
                "source": "artifact-id",
                "content_sha256": "c".repeat(64),
                "study_artifact": {"object_ref": artifact_hash}
            }
        }))
        .unwrap();

        assert_eq!(
            snapshot.object_refs().unwrap(),
            BTreeSet::from(["b".repeat(64)])
        );
        assert!(
            FmsResolvedInputsSnapshot::new(json!({
                "artifact": {"study_artifact": {"object_ref": "not-a-sha256"}}
            }))
            .is_err()
        );
    }
}

#[cfg(test)]
mod batch_output_storage_snapshot_tests {
    use super::{
        FMS_BATCH_OUTPUT_STORAGE_SNAPSHOT_LEGACY_SCHEMA, FMS_BATCH_OUTPUT_STORAGE_SNAPSHOT_SCHEMA,
        canonical_json_sha256, validate_batch_output_storage_snapshot,
    };
    use serde_json::{Value, json};

    fn legacy_snapshot(settings: Value) -> Value {
        json!({
            "schema_version": FMS_BATCH_OUTPUT_STORAGE_SNAPSHOT_LEGACY_SCHEMA,
            "source": "workspace_defaults",
            "settings_sha256": canonical_json_sha256(&settings),
            "settings": settings
        })
    }

    fn resolved_snapshot(settings: Value, source: &str) -> Value {
        let mut snapshot = json!({
            "schema_version": FMS_BATCH_OUTPUT_STORAGE_SNAPSHOT_SCHEMA,
            "source": source,
            "settings_sha256": canonical_json_sha256(&settings),
            "workspace_defaults_sha256": canonical_json_sha256(&json!({"defaults": true})),
            "settings": settings
        });
        if source == "project_authoring" {
            snapshot["authoring_policy_sha256"] =
                json!(canonical_json_sha256(&json!({"authoring": true})));
        }
        snapshot
    }

    #[test]
    fn validates_settings_shape_paths_and_enum_values() {
        #[cfg(windows)]
        let output_parent = r"C:\fullmag\outputs";
        #[cfg(not(windows))]
        let output_parent = "/tmp/fullmag/outputs";

        let valid = json!({
            "output_parent": output_parent,
            "temp_parent": null,
            "data_format": "zarr",
            "cleanup": "on_success",
            "existing_output": "timestamp"
        });
        assert!(validate_batch_output_storage_snapshot(&legacy_snapshot(valid.clone())).is_ok());

        assert!(validate_batch_output_storage_snapshot(&legacy_snapshot(json!({}))).is_err());

        let mut relative = valid.clone();
        relative["output_parent"] = json!("outputs");
        assert!(validate_batch_output_storage_snapshot(&legacy_snapshot(relative)).is_err());

        let mut traversal = valid.clone();
        traversal["output_parent"] = json!(format!("{output_parent}/../escape"));
        assert!(validate_batch_output_storage_snapshot(&legacy_snapshot(traversal)).is_err());

        let mut unsupported_format = valid;
        unsupported_format["data_format"] = json!("csv");
        assert!(
            validate_batch_output_storage_snapshot(&legacy_snapshot(unsupported_format)).is_err()
        );
    }

    #[test]
    fn validates_resolved_settings_and_provenance_digests() {
        #[cfg(windows)]
        let output_dir = r"C:\fullmag\outputs";
        #[cfg(not(windows))]
        let output_dir = "/tmp/fullmag/outputs";

        let settings = json!({
            "output_dir": output_dir,
            "temp_dir": null,
            "data_format": "zarr",
            "cleanup": "on_success",
            "existing_output": "timestamp"
        });
        assert!(
            validate_batch_output_storage_snapshot(&resolved_snapshot(
                settings.clone(),
                "workspace_defaults"
            ))
            .is_ok()
        );
        assert!(
            validate_batch_output_storage_snapshot(&resolved_snapshot(
                settings.clone(),
                "project_authoring"
            ))
            .is_ok()
        );

        let mut relative = settings.clone();
        relative["output_dir"] = json!("results");
        assert!(
            validate_batch_output_storage_snapshot(&resolved_snapshot(
                relative,
                "workspace_defaults"
            ))
            .is_err()
        );

        let mut traversal = settings.clone();
        traversal["output_dir"] = json!(format!("{output_dir}/../escape"));
        assert!(
            validate_batch_output_storage_snapshot(&resolved_snapshot(
                traversal,
                "workspace_defaults"
            ))
            .is_err()
        );

        let mut missing_policy_digest = resolved_snapshot(settings.clone(), "project_authoring");
        missing_policy_digest
            .as_object_mut()
            .unwrap()
            .remove("authoring_policy_sha256");
        assert!(validate_batch_output_storage_snapshot(&missing_policy_digest).is_err());

        let mut tampered = resolved_snapshot(settings, "workspace_defaults");
        tampered["settings"]["cleanup"] = json!("always");
        assert!(validate_batch_output_storage_snapshot(&tampered).is_err());
    }
}

/// A terminal publication must remain readable by the existing control-document owner.
pub const MAX_TERMINAL_CATALOG_METADATA_BYTES: u64 = crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES;

/// The same typed storage gate is used by publication and both reachability walkers.
/// This proves declared CAS closure, not numerical/ExactResume admission.
pub fn validate_output_history_leaf_storage(codec: &str, bytes: &[u8], max_bytes: u64)
    -> Result<(), String>
{
    crate::typed_documents::inspect_output_history_leaf(codec, bytes, max_bytes)
}


/// Validate the complete new terminal publication graph through the storage
/// owner shared by live-store and archive reachability walkers.
pub fn validate_terminal_publication_storage(
    bytes: &[u8], owner: &FmsArtifactCatalogEntry, catalog: &FmsArtifactCatalog,
    read: impl FnMut(&str,u64) -> Result<Vec<u8>>,
) -> Result<BTreeSet<String>> {
    let mut read = read;
    crate::typed_documents::inspect_published_frozen_outputs(bytes,owner,catalog,|reference,budget|read(reference,budget))?;
    crate::typed_documents::inspect_terminal_publication(bytes,owner,catalog,read)
}
