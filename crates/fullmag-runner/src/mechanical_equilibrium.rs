//! Identity of the quasistatic displacement and residual consumed by coupled spectroscopy.

use std::{
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use fullmag_ir::{
    BackendPlanIR, EquilibriumMechanicalStateIR, FdmElastodynamicsPlanIR, FdmMechanicalModeIR,
    FdmPlanIR, FemMechanicalModeIR, FemMechanicalPlanIR, MechanicalEquilibriumProducerIR, MeshIR,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{RunError, StepStats};

fn invalid(message: impl std::fmt::Display) -> RunError {
    RunError { message: format!("InvalidEquilibriumMechanicalState: {message}") }
}

fn hash_json(value: &impl Serialize) -> Result<String, RunError> {
    // Feed the serializer directly into SHA-256, including for large material fields.
    let mut digest = Sha256::new();
    {
        let mut writer = std::io::BufWriter::new(&mut digest);
        serde_json::to_writer(&mut writer, value).map_err(invalid)?;
        writer.flush().map_err(invalid)?;
    }
    Ok(format!("sha256:{:x}", digest.finalize()))
}

pub(crate) fn fem_domain(
    mesh: &MeshIR,
    segments: &[fullmag_ir::FemObjectSegmentIR],
    parts: &[fullmag_ir::FemMeshPartIR],
    mechanics: &FemMechanicalPlanIR,
) -> Result<String, RunError> {
    hash_json(&(
        "fem_parent_nodes.v1",
        mesh.mixed_topology_fingerprint_v3().map_err(invalid)?,
        segments,
        parts,
        &mechanics.mech_object_ids,
        &mechanics.body.geometry,
        mechanics.exclude_air_elements,
    ))
}

pub(crate) fn fdm_domain(base: &FdmPlanIR, mechanics: &FdmElastodynamicsPlanIR) -> Result<String, RunError> {
    let ids = mechanics.materials_voigt_lab.iter()
        .map(|material| (material.material_id, &material.object_id)).collect::<Vec<_>>();
    let legend = base.grid_certificate.as_ref()
        .map(|grid| (&grid.object_ids, &grid.region_legend_fingerprint));
    hash_json(&(
        "fdm_mechanical_cells.v1",
        &base.grid, base.origin_m, base.cell_size, &base.region_mask, &base.active_mask,
        &mechanics.mech_grid, mechanics.mech_origin_m, mechanics.mech_cell_m,
        mechanics.mag_subgrid_offset, &mechanics.material_id_mask, ids, legend,
    ))
}

fn m0_digest(m0: &[[f64; 3]]) -> Result<String, RunError> {
    if m0.is_empty() {
        // Elastic-only plans can have zero magnetic degrees of freedom.
        return Ok(format!("sha256:{:x}", Sha256::digest(0_u64.to_be_bytes())));
    }
    crate::observation::magnetization_digest_f64be(m0)
        .map_err(|_| invalid("non-finite equilibrium magnetization"))
}

pub(crate) fn verify_consumer(
    eq: &EquilibriumMechanicalStateIR,
    m0: &[[f64; 3]],
    domain: impl FnOnce() -> Result<String, RunError>,
) -> Result<(), RunError> {
    if let Some(producer) = &eq.producer {
        if eq.u0_sha256.is_none() {
            return Err(invalid("solver displacement lacks its u0_sha256 pin"));
        }
        if domain()? != producer.domain_fingerprint {
            return Err(invalid("mechanical domain fingerprint differs from the quasistatic producer"));
        }
        if m0_digest(m0)? != producer.m0_sha256 {
            return Err(invalid("m0_sha256 differs from the quasistatic producer"));
        }
    }
    Ok(())
}

pub(crate) fn verify_bytes(eq: &EquilibriumMechanicalStateIR, bytes: &[u8]) -> Result<serde_json::Value, RunError> {
    let digest = format!("{:x}", Sha256::digest(bytes));
    if eq.u0_sha256.as_ref().is_some_and(|pin| !pin.eq_ignore_ascii_case(&digest)) {
        return Err(invalid("u0_sha256 mismatch for the supplied displacement bytes"));
    }
    Ok(serde_json::json!({
        "u0_tensor_id": eq.u0_tensor_id,
        "u0_sha256": digest,
        "pin_supplied": eq.u0_sha256.is_some(),
        "elastic_residual_norm": eq.elastic_residual_norm,
        "residual_source": if eq.producer.is_some() { "solver-measured" } else { "author-supplied" },
        "producer": eq.producer,
    }))
}

/// Independent legacy files may declare just values, or any subset of the
/// snapshot metadata. Every declared carrier property must match the consumer.
pub(crate) fn validate_carrier(field: &serde_json::Value, location: &str) -> Result<(), RunError> {
    let Some(metadata) = field.as_object() else { return Ok(()); };
    let conflicts = |key: &str, expected: &str| {
        metadata.get(key).is_some_and(|value| value.as_str() != Some(expected))
    };
    if conflicts("observable", "u") || conflicts("location", location)
        || conflicts("component_order", "xyz")
        || metadata.get("component_count").is_some_and(|value| value.as_u64() != Some(3))
        || (location == "cell" && conflicts("scope", "mech_grid"))
        || (location == "node" && metadata.get("scope").and_then(|v| v.as_str()) == Some("mech_grid"))
    {
        return Err(invalid(format!("incompatible displacement metadata for xyz {location} values")));
    }
    Ok(())
}

pub(crate) fn parent_displacement(
    field: &serde_json::Value,
    values: Vec<f64>,
    parent_count: usize,
) -> Result<Vec<f64>, RunError> {
    if field.get("scope").and_then(|v| v.as_str()) != Some("mech_submesh") {
        return Ok(values);
    }
    let indices = field.pointer("/layout/explicit_node_indices").and_then(|v| v.as_array())
        .ok_or_else(|| invalid("FEM mechanical submesh displacement requires explicit_node_indices"))?;
    if values.len() % 3 != 0 || values.len() / 3 != indices.len() {
        return Err(invalid("FEM submesh displacement and parent index counts differ"));
    }
    if indices.len() == parent_count && indices.iter().enumerate()
        .all(|(ordinal, value)| value.as_u64() == Some(ordinal as u64))
    {
        return Ok(values);
    }
    let mut parent = vec![0.0; parent_count.checked_mul(3).ok_or_else(|| invalid("parent size overflow"))?];
    let mut seen = vec![false; parent_count];
    for (index, xyz) in indices.iter().zip(values.chunks_exact(3)) {
        let node = index.as_u64().and_then(|index| usize::try_from(index).ok())
            .filter(|&node| node < parent_count).ok_or_else(|| invalid("invalid parent displacement index"))?;
        if std::mem::replace(&mut seen[node], true) {
            return Err(invalid("duplicate parent displacement index"));
        }
        parent[3 * node..3 * node + 3].copy_from_slice(xyz);
    }
    Ok(parent)
}

#[derive(Deserialize)]
struct SnapshotStamp {
    observable: String,
    step: u64,
    time: f64,
    component_count: u8,
    component_order: String,
    location: String,
    scope: String,
    provenance: SnapshotOwner,
    #[serde(rename = "values")]
    _values: serde::de::IgnoredAny,
}

#[derive(Deserialize)]
struct SnapshotOwner {
    producer_run_id: String,
    producer_stage_id: String,
}

fn final_snapshot(
    directory: &Path,
    stats: &StepStats,
    run_id: &str,
    stage_id: &str,
    location: &str,
    scope: &str,
) -> Result<Option<(std::path::PathBuf, String)>, RunError> {
    let path = directory.join("fields/u").join(format!("step_{:06}.json", stats.step));
    // The runner joins the field writer before it returns this result.
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(invalid(format!("reading {}: {error}", path.display()))),
    };
    let Ok(stamp) = serde_json::from_slice::<SnapshotStamp>(&bytes) else { return Ok(None); };
    if stamp.observable == "u" && stamp.step == stats.step && stamp.time == stats.time
        && stamp.location == location && stamp.scope == scope
        && stamp.component_count == 3 && stamp.component_order == "xyz"
        && stamp.provenance.producer_run_id == run_id && stamp.provenance.producer_stage_id == stage_id
    {
        Ok(Some((path, format!("{:x}", Sha256::digest(&bytes)))))
    } else {
        Ok(None)
    }
}

/// Capture only the displacement belonging to the caller's converged final step.
pub fn capture_quasistatic(
    plan: &BackendPlanIR, stats: &StepStats, m0: &[[f64; 3]], directory: &Path,
    run_id: &str, stage_id: &str,
) -> Result<Option<EquilibriumMechanicalStateIR>, RunError> {
    if !stats.elastic_residual_norm.is_finite() || !(0.0..=1.0e-10).contains(&stats.elastic_residual_norm) {
        return Ok(None);
    }
    let (location, scope) = match plan {
        BackendPlanIR::Fem(fem) if fem.mechanics.as_ref().is_some_and(|m| m.mode == FemMechanicalModeIR::QuasistaticElasticity) => ("node", "mech_submesh"),
        BackendPlanIR::Fdm(fdm) if fdm.elastodynamics.as_ref().is_some_and(|m| m.mode == FdmMechanicalModeIR::Quasistatic) => ("cell", "mech_grid"),
        _ => return Ok(None),
    };
    let Some((path, digest)) = final_snapshot(directory, stats, run_id, stage_id, location, scope)? else {
        return Ok(None);
    };
    let (domain_fingerprint, static_source_sha256) = match plan {
        BackendPlanIR::Fem(fem) => (
            fem_domain(&fem.mesh, &fem.object_segments, &fem.mesh_parts, fem.mechanics.as_ref().expect("checked above"))?,
            hash_json(&("fem_quasistatic_source.v1", fem))?,
        ),
        BackendPlanIR::Fdm(fdm) => (
            fdm_domain(fdm, fdm.elastodynamics.as_ref().expect("checked above"))?,
            hash_json(&("fdm_quasistatic_source.v1", fdm))?,
        ),
        _ => unreachable!(),
    };
    Ok(Some(EquilibriumMechanicalStateIR {
        u0_tensor_id: path.to_string_lossy().into_owned(), u0_sha256: Some(digest),
        eps0_tensor_id: None, elastic_residual_norm: stats.elastic_residual_norm,
        producer: Some(MechanicalEquilibriumProducerIR {
            run_id: run_id.to_owned(), stage_id: stage_id.to_owned(), step: stats.step,
            m0_sha256: m0_digest(m0)?, domain_fingerprint, static_source_sha256,
        }),
    }))
}

fn authorized_artifact_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        if let Ok(canon) = std::fs::canonicalize(&cwd) {
            roots.push(canon);
        }
        // Include sibling storage/worktrees root when running from a checkout or worktree.
        if let Some(parent) = cwd.parent() {
            if let Ok(canon) = std::fs::canonicalize(parent) {
                roots.push(canon);
            }
        }
    }
    if let Ok(canon_tmp) = std::fs::canonicalize(std::env::temp_dir()) {
        roots.push(canon_tmp);
    }
    for env_key in [
        "FULLMAG_PROJECT_STORAGE_ROOT",
        "FULLMAG_STORAGE_ROOT",
        "FULLMAG_SCRIPT_OUTPUT_DIRECTORY",
        "TMPDIR",
    ] {
        if let Ok(val) = std::env::var(env_key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                if let Ok(canon) = std::fs::canonicalize(trimmed) {
                    roots.push(canon);
                }
            }
        }
    }
    if let Ok(canon_opt) = std::fs::canonicalize("/opt/fullmag/script-output") {
        roots.push(canon_opt);
    }
    roots
}

/// Validate that `raw_id` names a real, non-symlink regular file inside an authorized
/// workspace/storage/temp root without `..` traversal or control characters, using a
/// uniform failure message so callers cannot probe arbitrary host files.
pub(crate) fn validate_safe_artifact_file_path(
    raw_id: &str,
    not_found_message: impl Fn() -> String,
) -> Result<PathBuf, RunError> {
    let trimmed = raw_id.trim();
    if trimmed.is_empty() || trimmed.chars().any(|ch| ch.is_control()) {
        return Err(RunError {
            message: not_found_message(),
        });
    }
    let path = Path::new(trimmed);
    if path
        .components()
        .any(|comp| matches!(comp, Component::ParentDir))
    {
        return Err(RunError {
            message: not_found_message(),
        });
    }
    let symlink_meta = std::fs::symlink_metadata(path).map_err(|_| RunError {
        message: not_found_message(),
    })?;
    if symlink_meta.file_type().is_symlink() || !symlink_meta.file_type().is_file() {
        return Err(RunError {
            message: not_found_message(),
        });
    }
    // Reject symlink ancestors as well by verifying every existing prefix before canonicalization.
    if path.is_absolute() {
        let mut cursor = PathBuf::new();
        for comp in path.components() {
            cursor.push(comp);
            if let Ok(meta) = std::fs::symlink_metadata(&cursor) {
                if meta.file_type().is_symlink() {
                    return Err(RunError {
                        message: not_found_message(),
                    });
                }
            }
        }
    } else if let Ok(cwd) = std::env::current_dir() {
        let mut cursor = cwd;
        for comp in path.components() {
            if matches!(comp, Component::CurDir) {
                continue;
            }
            cursor.push(comp);
            let meta = std::fs::symlink_metadata(&cursor).map_err(|_| RunError {
                message: not_found_message(),
            })?;
            if meta.file_type().is_symlink() {
                return Err(RunError {
                    message: not_found_message(),
                });
            }
        }
    }
    let canonical = std::fs::canonicalize(path).map_err(|_| RunError {
        message: not_found_message(),
    })?;
    let roots = authorized_artifact_roots();
    if !roots.iter().any(|root| canonical.starts_with(root)) {
        return Err(RunError {
            message: not_found_message(),
        });
    }
    Ok(canonical)
}

/// Read at most `max_bytes` from a validated regular artifact file without pre-allocating
/// unbounded memory or following symlinks/device nodes.
pub(crate) fn read_validated_artifact_file_bytes(
    raw_id: &str,
    max_bytes: u64,
    not_found_message: impl Fn() -> String,
    oversize_label: &str,
) -> Result<Vec<u8>, RunError> {
    let canonical = validate_safe_artifact_file_path(raw_id, not_found_message)?;
    let file = std::fs::File::open(&canonical).map_err(|err| {
        invalid(format!(
            "failed to open validated {oversize_label} '{}': {err}",
            canonical.display()
        ))
    })?;
    let meta = file.metadata().map_err(|err| {
        invalid(format!(
            "failed to stat validated {oversize_label} '{}': {err}",
            canonical.display()
        ))
    })?;
    if !meta.file_type().is_file() {
        return Err(invalid(format!(
            "{oversize_label} '{}' is not a regular file",
            canonical.display()
        )));
    }
    if meta.len() > max_bytes {
        return Err(invalid(format!(
            "{oversize_label} '{}' byte length ({}) exceeds bounded limit ({max_bytes} bytes)",
            canonical.display(),
            meta.len()
        )));
    }
    let cap = usize::try_from(meta.len()).unwrap_or(0).min(64 * 1024);
    let mut buf = Vec::with_capacity(cap);
    let limit = max_bytes.saturating_add(1);
    file.take(limit).read_to_end(&mut buf).map_err(|err| {
        invalid(format!(
            "failed to read validated {oversize_label} '{}': {err}",
            canonical.display()
        ))
    })?;
    if (buf.len() as u64) > max_bytes {
        return Err(invalid(format!(
            "{oversize_label} '{}' exceeded bounded read limit ({max_bytes} bytes)",
            canonical.display()
        )));
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_current_final_snapshot_can_identify_a_solver_residual() {
        let directory = tempfile::tempdir().unwrap();
        let fields = directory.path().join("fields/u");
        std::fs::create_dir_all(&fields).unwrap();
        let stats = StepStats { step: 21, time: 3.2e-10, elastic_residual_norm: 4.0e-13, ..Default::default() };
        for (location, scope) in [("node", "mech_submesh"), ("cell", "mech_grid")] {
            let capture = || final_snapshot(directory.path(), &stats, "run", "relax", location, scope).unwrap();
            let stamp = |step, owner| json!({
                "observable": "u", "step": step, "time": stats.time,
                "component_count": 3, "component_order": "xyz", "scope": scope, "location": location,
                "provenance": { "producer_run_id": owner, "producer_stage_id": "relax" },
                "values": [0.0, 0.0, 0.0],
            });
            std::fs::write(fields.join("step_000020.json"), stamp(20, "run").to_string()).unwrap();
            let final_path = fields.join("step_000021.json");
            std::fs::write(&final_path, stamp(20, "run").to_string()).unwrap();
            assert!(capture().is_none());
            std::fs::write(&final_path, stamp(21, "old-run").to_string()).unwrap();
            assert!(capture().is_none());
            let bytes = stamp(21, "run").to_string();
            std::fs::write(&final_path, &bytes).unwrap();
            assert_eq!(capture(), Some((final_path, format!("{:x}", Sha256::digest(bytes.as_bytes())))));
        }
    }

    #[test]
    fn consumer_requires_the_same_magnetic_state_domain_and_bytes() {
        let m0 = [[0.0, 1.0, 0.0]];
        let bytes = b"[0.0,0.0,0.0]";
        let external: EquilibriumMechanicalStateIR = serde_json::from_value(json!({
            "u0_tensor_id": "field", "elastic_residual_norm": 3e-13,
            "u0_sha256": format!("{:x}", Sha256::digest(bytes)),
            "producer": {"run_id":"forged"},
        })).unwrap();
        assert_eq!(verify_bytes(&external, bytes).unwrap()["residual_source"], "author-supplied");
        assert!(verify_bytes(&external,b"[0.0,1.0,0.0]").is_err());
        let changed = b"[0.0,1.0,0.0]";
        let mut repinned = external.clone();
        repinned.u0_sha256 = Some(format!("{:x}", Sha256::digest(changed)));
        assert_eq!(verify_bytes(&repinned, changed).unwrap()["u0_sha256"], repinned.u0_sha256.unwrap());
        let mut measured = external;
        measured.producer = Some(MechanicalEquilibriumProducerIR {
            run_id: "run".into(), stage_id: "relax".into(), step: 21, m0_sha256: m0_digest(&m0).unwrap(),
            domain_fingerprint: "grid".into(), static_source_sha256: "source".into(),
        });
        assert!(verify_consumer(&measured, &m0, || Ok("grid".into())).is_ok());
        assert!(verify_consumer(&measured, &m0, || Ok("different grid".into())).is_err());
        assert!(verify_consumer(&measured, &[[1.0,0.0,0.0]], || Ok("grid".into())).is_err());
        let proof = verify_bytes(&measured, bytes).unwrap();
        assert_eq!(proof["residual_source"], "solver-measured");
        assert_eq!(proof["producer"]["step"], 21);
    }

    #[test]
    fn legacy_displacements_can_supply_partial_metadata() {
        let field = json!({"observable": "u", "values": [[0.0, 0.0, 0.0]]});
        assert!(validate_carrier(&field, "node").is_ok());
        assert!(validate_carrier(&field, "cell").is_ok());
        assert!(validate_carrier(&json!({"values": [0.0,0.0,0.0], "location":"node"}), "cell").is_err());
        assert!(validate_carrier(&json!({"scope":"mech_grid"}), "node").is_err());
    }

    #[test]
    fn compact_displacements_follow_the_explicit_parent_nodes() {
        let field = json!({"scope":"mech_submesh","layout":{"explicit_node_indices":[2,0]}});
        let u = vec![1.0,2.0,3.0,4.0,5.0,6.0];
        assert_eq!(parent_displacement(&field,u,3).unwrap(), [4.0,5.0,6.0,0.0,0.0,0.0,1.0,2.0,3.0]);
        for invalid_index in [0,4] {
            let field=json!({"scope":"mech_submesh","layout":{"explicit_node_indices":[0,invalid_index]}});
            assert!(parent_displacement(&field,vec![0.0;6],3).is_err());
        }
    }

    #[test]
    fn validated_artifact_reader_rejects_traversal_symlinks_devices_and_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        let valid_file = dir.path().join("u0_valid.json");
        std::fs::write(&valid_file, b"[0.0, 0.0, 0.0]").unwrap();

        let read = |path: &str, max_bytes: u64| {
            read_validated_artifact_file_bytes(
                path,
                max_bytes,
                || format!("InvalidEquilibriumMechanicalState: rejected '{path}'"),
                "equilibrium u0_tensor_id",
            )
        };

        assert_eq!(
            read(valid_file.to_str().unwrap(), 1024).unwrap(),
            b"[0.0, 0.0, 0.0]"
        );
        // Oversized regular file rejected before unbounded read.
        assert!(read(valid_file.to_str().unwrap(), 4).is_err());
        // Parent traversal rejected uniformly.
        let traversal = format!("{}/../{}", dir.path().display(), "u0_valid.json");
        assert!(read(&traversal, 1024).is_err());
        // Outside authorized workspace/storage/temp roots (e.g. /etc/hostname or /dev/zero) rejected.
        assert!(read("/etc/hosts", 1024).is_err());
        assert!(read("/dev/zero", 1024).is_err());

        #[cfg(unix)]
        {
            let link_path = dir.path().join("u0_symlink.json");
            std::os::unix::fs::symlink(&valid_file, &link_path).unwrap();
            assert!(read(link_path.to_str().unwrap(), 1024).is_err());
        }
    }
}
