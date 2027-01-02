//! Inert in-memory `fm_get_script` metadata projection for `observer.v1` (P05).
//!
//! Reads ONLY borrowed in-memory `AppliedScriptSnapshot` metadata under a single
//! brief read lock. Never opens or stats files on disk, never executes Python,
//! never calls `ensure_script_binding_identity` or bumps `script_revision`, and
//! never exposes script source code, host paths, or dependency maps.

use std::sync::Arc;

use fullmag_application::agent_control::{
    validate_sha256_hex, Availability, DecimalU64, Observation, ObservationData, ObservationSource,
    ReadContext, ReadError, ReadQuery, ScriptDiskState, ScriptDivergenceReason, ScriptMetadata,
    ScriptQuery, ScriptSceneSyncState, ScriptSourceKind, WarningCode,
};

use crate::agent_control::auth::GrantStore;
use crate::agent_control::context::resolve_bound_and_project;
use crate::types::{AppState, SessionStateResponse};

fn normalize_and_validate_sha256(raw: &str, diagnostic_id: &'static str) -> Result<String, ReadError> {
    let normalized = raw.trim().to_ascii_lowercase();
    validate_sha256_hex(&normalized).map_err(|_| ReadError::IntegrityMismatch {
        diagnostic_id: diagnostic_id.to_string(),
    })?;
    Ok(normalized)
}

/// Pure borrowed projection of in-memory applied script metadata without disk I/O
/// or mutations. Always reports `disk_state: ScriptDiskState::Unknown`.
pub(crate) fn script_metadata(
    snapshot: &SessionStateResponse,
) -> Result<Option<ScriptMetadata>, ReadError> {
    let Some(applied) = snapshot.applied_script.as_ref() else {
        return Ok(None);
    };

    let content_sha256 =
        normalize_and_validate_sha256(&applied.source_sha256, "applied_script_sha256_invalid")?;
    let generated_scene_sha256 = match applied.generated_scene_sha256.as_deref() {
        Some(raw) => Some(normalize_and_validate_sha256(
            raw,
            "generated_scene_sha256_invalid",
        )?),
        None => None,
    };

    let source_kind = if applied.generated_canonical {
        ScriptSourceKind::GeneratedCanonical
    } else {
        ScriptSourceKind::UserApplied
    };

    let current_scene_revision = snapshot
        .scene_document
        .as_ref()
        .map(|doc| DecimalU64::new(doc.revision));

    let (scene_sync_state, divergence_reason) = match snapshot.scene_document.as_ref() {
        None => (
            ScriptSceneSyncState::Diverged,
            Some(ScriptDivergenceReason::MissingScene),
        ),
        Some(doc) if doc.revision != applied.scene_revision => (
            ScriptSceneSyncState::Diverged,
            Some(ScriptDivergenceReason::SceneRevisionChanged),
        ),
        Some(_) if applied.unpatched_scene_drift => (
            ScriptSceneSyncState::Diverged,
            Some(ScriptDivergenceReason::UnpatchedSceneDrift),
        ),
        Some(_) if applied.scene_revision == 0 && generated_scene_sha256.is_none() => (
            ScriptSceneSyncState::Unknown,
            Some(ScriptDivergenceReason::Unknown),
        ),
        Some(_) => (ScriptSceneSyncState::Aligned, None),
    };

    Ok(Some(ScriptMetadata {
        source_kind,
        content_sha256,
        script_revision: DecimalU64::new(snapshot.script_revision),
        linked_scene_revision: DecimalU64::new(applied.scene_revision),
        current_scene_revision,
        generated_scene_sha256,
        scene_sync_state,
        divergence_reason,
        disk_state: ScriptDiskState::Unknown,
    }))
}

/// Resolve the pinned session and return `fm_get_script` metadata under a single
/// brief read lock without touching disk or mutating session state.
pub(crate) async fn get_script(
    state: &Arc<AppState>,
    grants: &Arc<GrantStore>,
    ctx: &ReadContext,
    query: &ScriptQuery,
) -> Result<Observation, ReadError> {
    ReadQuery::GetScript(query.clone()).validate()?;

    resolve_bound_and_project(state, grants, ctx, Some(&query.expected), |bound, snapshot| {
        let Some(meta) = script_metadata(snapshot)? else {
            return Ok(Observation::unavailable(
                bound.live_ref.clone(),
                ObservationSource::AppliedScript,
                DecimalU64::ZERO,
                vec![WarningCode::NoAppliedScript],
            ));
        };

        let mut warnings = Vec::new();
        if meta.divergence_reason == Some(ScriptDivergenceReason::MissingScene) {
            warnings.push(WarningCode::SceneNotLoaded);
        }
        if meta.scene_sync_state == ScriptSceneSyncState::Unknown {
            warnings.push(WarningCode::ScriptSceneDriftUnknown);
        }

        let revision = meta.script_revision;
        Ok(Observation {
            ref_pin: bound.live_ref.clone(),
            source: ObservationSource::AppliedScript,
            revision,
            availability: Availability::Available,
            data: Some(ObservationData::Script(meta)),
            warnings,
            truncated: false,
            next_cursor: None,
        })
    })
    .await
}
