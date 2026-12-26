//! Private terminal observations, streamed one complete quantity at a time.
//! The manifest is metadata only; these files are not restart checkpoints.

use std::{fs::OpenOptions, io::{Read, Write}, path::Path};
use anyhow::{bail, Context, Result};
use fullmag_runner::{AcceptedMaterializedField, CapturedSolverObservables, StepUpdate};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(crate) const MANIFEST_FILE: &str = "accepted_observables_stream.v1.json";
pub(crate) const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SpoolField {
    pub metadata: AcceptedMaterializedField,
    pub file_name: String,
    pub value_count: usize,
    pub values_sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TerminalObservationSpool {
    pub schema_version: String,
    /// No field arrays: common clock, M digest, map and scalar energies only.
    pub capture: CapturedSolverObservables,
    pub fields: Vec<SpoolField>,
}

/// The accepted M artifact owns the full P2 mask. Keep the topology, basis,
/// edge-map identity and a digest of the *entire* original layout in each
/// terminal reference. Only one quantity is expanded for runner validation.
pub(crate) struct TerminalLayout<'a> {
    source: &'a Value,
    compact: Option<Value>,
}

impl<'a> TerminalLayout<'a> {
    pub(crate) fn new(source: &'a Value) -> Result<Self> {
        let Some(space) = source.get("p2_magnetization") else {
            return Ok(Self { source, compact: None });
        };
        let mask = space["active_node_mask"].as_array().context("missing P2 terminal support")?;
        if source["backend"] != "fem" || source["fe_order"].as_u64() != Some(2)
            || source["n_nodes"].as_u64() != Some(mask.len() as u64)
            || mask.is_empty() || mask.iter().any(|entry| !entry.is_boolean())
            || space.get("source_layout_sha256").is_some()
        {
            bail!("invalid or ambiguous P2 terminal support");
        }
        // Avoid cloning the large JSON boolean array just to remove it.
        let without = |object: &Value, excluded: &str| -> Result<Value> {
            Ok(Value::Object(object.as_object().context("invalid P2 layout")?.iter()
                .filter(|(key, _)| key.as_str() != excluded)
                .map(|(key, value)| (key.clone(), value.clone())).collect()))
        };
        let mut compact = without(source, "p2_magnetization")?;
        compact["p2_magnetization"] = without(space, "active_node_mask")?;
        compact["p2_magnetization"]["source_layout_sha256"] =
            Value::String(fullmag_application::study_state_layout_sha256(source)?);
        Ok(Self { source, compact: Some(compact) })
    }

    pub(crate) fn compact_field(&self, field: &mut AcceptedMaterializedField) -> Result<()> {
        if let Some(compact) = &self.compact {
            if field.role == "airbox" { return Ok(()); }
            if &field.layout != self.source {
                bail!("P2 terminal field differs from its source layout");
            }
            field.layout = compact.clone();
        }
        Ok(())
    }

    pub(crate) fn verify_field(&self, field: &AcceptedMaterializedField) -> Result<()> {
        let p2 = self.compact.as_ref().filter(|_| field.role != "airbox");
        if field.layout.get("p2_magnetization").is_some() != p2.is_some() {
            bail!("terminal quantity and state have different coefficient spaces");
        }
        let Some(compact) = p2 else { return Ok(()); };
        if field.role != "magnetic" || field.carrier_id != "fem:local_nodes" {
            bail!("invalid P2 terminal quantity carrier");
        }
        let mut layout = field.layout.clone();
        layout.as_object_mut().context("invalid terminal field layout")?.remove("accepted_value_summary");
        // Previously published inline receipts still require exact equality.
        if &layout != compact && &layout != self.source {
            bail!("P2 quantity reference differs from the accepted state layout");
        }
        Ok(())
    }

    pub(crate) fn read_capture(
        &self, root: &Path, spool: &TerminalObservationSpool, field: &SpoolField, budget: u64,
    ) -> Result<CapturedSolverObservables> {
        if let Some(compact) = &self.compact {
            let layout = &spool.capture.carrier.layout;
            if &field.metadata.layout != layout || (layout != compact && layout != self.source) {
                bail!("P2 terminal observation differs from the accepted state layout");
            }
        }
        let mut capture = spool.capture.clone();
        let mut values = read_field(root, field, budget)?;
        if self.compact.is_some() {
            capture.carrier.layout = self.source.clone();
            values.layout = self.source.clone();
        }
        capture.fields = vec![values];
        Ok(capture)
    }
}

pub(crate) fn write_fragment(
    root: &Path, accumulated: &mut Option<TerminalObservationSpool>,
    update: &StepUpdate, storage_budget: u64, field_budget: u64,
) -> Result<()> {
    if update.preview_field.is_some()
        || update.cached_preview_fields.as_ref().map_or(0, Vec::len) != 1 {
        bail!("terminal observation requires exactly one complete quantity per fragment");
    }
    let source_field = &update.cached_preview_fields.as_ref().context("terminal field missing")?[0];
    let source_bytes = u64::try_from(source_field.vector_field_values.len())?
        .checked_mul(8).context("terminal field size overflow")?;
    if source_bytes > field_budget {
        bail!("terminal quantity exceeds its memory budget before capture");
    }
    let Some(mut capture) = fullmag_runner::capture_solver_observables(update)
        .map_err(anyhow::Error::msg)? else { return Ok(()); };
    let mut fields = std::mem::take(&mut capture.fields);
    let layout = TerminalLayout::new(&capture.carrier.layout)?;
    for field in &mut fields {
        layout.compact_field(field)?;
    }
    if let Some(compact) = layout.compact {
        capture.carrier.layout = compact;
    }
    let manifest = accumulated.get_or_insert_with(|| TerminalObservationSpool {
        schema_version: "fullmag.terminal_observation_spool.v1".into(),
        capture: capture.clone(), fields: Vec::new(),
    });
    if manifest.capture.carrier != capture.carrier
        || manifest.capture.magnetization_values_sha256 != capture.magnetization_values_sha256
        || manifest.capture.energies != capture.energies
        || manifest.capture.evaluator_build_identity != capture.evaluator_build_identity {
        bail!("terminal observation fragments have different accepted sources");
    }
    for mut field in fields {
        let count = field.values.len();
        let byte_count = u64::try_from(count)?.checked_mul(8).context("field byte count overflow")?;
        if byte_count > field_budget { bail!("terminal quantity {} exceeds its per-field memory budget", field.quantity_id); }
        let hash = fullmag_runner::live_preview_values_sha256(&field.values);
        if let Some(existing) = manifest.fields.iter().find(|item|
            item.metadata.quantity_id == field.quantity_id && item.metadata.role == field.role) {
            if existing.values_sha256 != hash || existing.value_count != count {
                bail!("terminal quantity {} changed within one generation", field.quantity_id);
            }
            continue;
        }
        let stored_bytes = manifest.fields.iter().try_fold(0_u64, |total, item|
            total.checked_add((item.value_count as u64).checked_mul(8)?))
            .context("terminal observation size overflow")?;
        if stored_bytes.checked_add(byte_count).is_none_or(|bytes| bytes > storage_budget) {
            bail!("terminal observations exceed the reserved storage budget");
        }
        fullmag_session::repository_path::validate_store_id(&field.quantity_id)?;
        let name = format!("accepted-observable-{}-{hash}.f64le", field.quantity_id);
        let path = fullmag_session::repository_path::checked_path(root, &name)?;
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                let mut buffer = [0_u8; 64 * 1024];
                for values in field.values.chunks(buffer.len() / 8) {
                    for (value, bytes) in values.iter().zip(buffer.chunks_exact_mut(8)) {
                        bytes.copy_from_slice(&value.to_le_bytes());
                    }
                    file.write_all(&buffer[..values.len() * 8])?;
                }
                file.sync_all()?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                // A replay may reuse immutable bytes, never a partial write.
                let mut file = std::fs::File::open(&path)?;
                if file.metadata()?.len() != byte_count { bail!("terminal observation file length changed"); }
                let mut digest = Sha256::new();
                let mut buffer = [0_u8; 64 * 1024];
                loop {
                    let count = file.read(&mut buffer)?;
                    if count == 0 { break; }
                    digest.update(&buffer[..count]);
                }
                if format!("{:x}", digest.finalize()) != hash { bail!("terminal observation replay digest differs"); }
            }
            Err(error) => return Err(error).context("create terminal binary quantity"),
        }
        field.values.clear();
        field.values.shrink_to_fit();
        manifest.fields.push(SpoolField { metadata: field, file_name: name,
            value_count: count, values_sha256: hash });
    }
    let bytes = serde_json::to_vec(manifest)?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES { bail!("terminal observation metadata exceeds its budget"); }
    crate::accepted_study_worker::write_live_file_atomically(root, MANIFEST_FILE, &bytes)
}

pub(crate) fn read_manifest(root: &Path) -> Result<Option<TerminalObservationSpool>> {
    let path = fullmag_session::repository_path::checked_path(root, MANIFEST_FILE)?;
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    let bytes = crate::accepted_study_worker::read_explicit_runner_artifact(root, MANIFEST_FILE, MAX_MANIFEST_BYTES)?;
    let manifest: TerminalObservationSpool = serde_json::from_slice(&bytes)?;
    if manifest.schema_version != "fullmag.terminal_observation_spool.v1"
        || !manifest.capture.fields.is_empty() || manifest.fields.is_empty() {
        bail!("terminal binary observation manifest is invalid");
    }
    Ok(Some(manifest))
}

/// Drop the temporary field values once the CAS holds them. The manifest stays
/// as evidence; a file that cannot be removed only wastes space.
pub(crate) fn remove_payloads(root: &Path) {
    let Ok(Some(manifest)) = read_manifest(root) else { return };
    for field in &manifest.fields {
        let removed = fullmag_session::repository_path::checked_path(root, &field.file_name)
            .and_then(|path| Ok(std::fs::remove_file(path)?));
        if let Err(error) = removed {
            tracing::warn!(file = %field.file_name, "temporary observation file was not removed: {error:#}");
        }
    }
}

pub(crate) fn read_field(root: &Path, field: &SpoolField, budget: u64) -> Result<AcceptedMaterializedField> {
    if !field.metadata.values.is_empty() { bail!("spool metadata contains inline field values"); }
    let bytes_expected = (field.value_count as u64).checked_mul(8).context("spool field size overflow")?;
    if bytes_expected > budget { bail!("terminal quantity exceeds its admitted per-field read budget"); }
    let bytes = crate::accepted_study_worker::read_explicit_runner_artifact(root, &field.file_name, budget)?;
    if bytes.len() as u64 != bytes_expected || fullmag_session::hex_sha256(&bytes) != field.values_sha256 {
        bail!("terminal binary quantity size or SHA-256 differs");
    }
    let mut output = field.metadata.clone();
    output.values = bytes.chunks_exact(8).map(|bytes| f64::from_le_bytes(bytes.try_into().expect("8 bytes"))).collect();
    if output.values.iter().any(|value| !value.is_finite()) { bail!("terminal binary quantity is nonfinite"); }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_runner::{LiveFemLocalNodeMapIdentity, LiveMagnetizationCarrier, LivePreviewField, StepStats};
    use serde_json::json;

    #[test]
    fn large_p2_terminal_fields_round_trip_via_the_exact_state_layout() -> Result<()> {
        let root = tempfile::tempdir()?;
        let n = 65_537;
        let mask: Vec<bool> = (0..n).map(|i| i % 3 != 0).collect();
        let layout = json!({
            "backend": "fem", "fe_order": 2, "geometry_node_count": 8192, "n_nodes": n,
            "topology_fingerprint": "a".repeat(64),
            "p2_magnetization": {
                "schema_version": "fullmag.fem.bernstein-magnetization.v1",
                "basis": "bernstein", "order": 2, "ordering": "vertices_then_mfem_edges",
                "vertex_count": 8192, "edge_count": n - 8192,
                "map_sha256": format!("sha256:{}", "b".repeat(64)), "active_node_mask": mask,
            }
        });
        let mut update = StepUpdate {
            stats: StepStats::default(), grid: [0; 3], coupled_checkpoint: None,
            fem_mesh_generation_id: None, preview_field: None, cached_preview_fields: None,
            hysteresis_field_m_t: None, hysteresis_point_index: None, hysteresis_settle_step_index: None,
            hysteresis_settle_step_kind: None, hysteresis_settle_step_method: None,
            scalar_row_due: false, terminal_field_snapshot: true, finished: false,
            magnetization: Some(mask.iter().flat_map(|&on| [if on { 1. } else { 0. }, 0., 0.]).collect()),
            magnetization_carrier: Some(LiveMagnetizationCarrier {
                layout: layout.clone(),
                source_clock: fullmag_quantities::ObservationClock {
                    accepted_step: 0, time_seconds: 0., dt_seconds: None,
                },
                fem_local_node_map: Some(LiveFemLocalNodeMapIdentity {
                    mesh_generation_id: "mesh".into(), local_node_index_map_sha256: "c".repeat(64),
                    node_count: n,
                }),
            }),
        };
        let mut pending = None;
        for (quantity, value) in [("H_ex", 2.), ("H_eff", 3.)] {
            update.cached_preview_fields = Some(vec![LivePreviewField {
                config_revision: 0, source_step: 0, source_time_seconds: Some(0.), source_revision: 0,
                materialized_at_unix_ms: 0, materialization_wall_time_ns: 0, quantity: quantity.into(),
                unit: "A/m".into(), spatial_kind: "mesh".into(), quantity_domain: "magnetic".into(),
                preview_grid: [n as u32, 1, 1], original_grid: [0; 3],
                vector_field_values: vec![value; 3 * n], x_chosen_size: 1, y_chosen_size: 1,
                applied_x_chosen_size: 1, applied_y_chosen_size: 1, applied_layer_stride: 1,
                auto_downscaled: false, auto_downscale_message: None, active_mask: None,
            }]);
            write_fragment(root.path(), &mut pending, &update, 8 << 20, 2 << 20)?;
        }
        let bytes = std::fs::read(root.path().join(MANIFEST_FILE))?;
        assert!(bytes.len() < n, "a field manifest must not contain even one inline mask");
        let mut spool = read_manifest(root.path())?.unwrap();
        assert_eq!(spool.fields.len(), 2);
        let source = TerminalLayout::new(&layout)?;
        for (item, expected) in spool.fields.iter().zip([2., 3.]) {
            let capture = source.read_capture(root.path(), &spool, item, 2 << 20)?;
            assert_eq!(capture.carrier, *update.magnetization_carrier.as_ref().unwrap());
            assert_eq!(capture.fields[0].layout, layout);
            assert_eq!(capture.fields[0].values, vec![expected; n * 3]);
            let mut field = capture.fields.into_iter().next().unwrap();
            source.verify_field(&field)?; // Legacy inline P2 metadata.
            source.compact_field(&mut field)?;
            field.layout["accepted_value_summary"] = json!({"sample_count": n * 3});
            source.verify_field(&field)?;
            let p1 = json!({"backend": "fem", "fe_order": 1});
            assert!(TerminalLayout::new(&p1)?.verify_field(&field).is_err());
            field.layout["p2_magnetization"]["map_sha256"] = json!("d".repeat(64));
            assert!(source.verify_field(&field).is_err());
        }
        let mut changed = layout.clone();
        changed["p2_magnetization"]["active_node_mask"][0] = json!(true);
        assert!(TerminalLayout::new(&changed)?.read_capture(root.path(), &spool, &spool.fields[0], 2 << 20).is_err());
        spool.fields[0].metadata.layout["p2_magnetization"]["source_layout_sha256"] = json!("e".repeat(64));
        assert!(source.read_capture(root.path(), &spool, &spool.fields[0], 2 << 20).is_err());
        std::fs::write(root.path().join(&spool.fields[1].file_name), vec![0u8; n * 3 * 8])?;
        assert!(source.read_capture(root.path(), &spool, &spool.fields[1], 2 << 20).is_err());
        Ok(())
    }
}
