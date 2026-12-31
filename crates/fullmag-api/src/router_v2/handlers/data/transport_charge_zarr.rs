//! Single-sample, component-major Zarr v2 series written by the stationary CUDA charge solver.

use super::TransportArtifactFrame;
use anyhow::{ensure, Context, Result};
use fullmag_runner::frames_index::{FramesIndexDocument, FRAMES_INDEX_FILE, FRAMES_INDEX_SCHEMA};
use fullmag_session::repository_path::{checked_path, read_bounded_regular_file};
use serde_json::{json, Value};
use std::path::Path;

use crate::accepted_study_worker::fdm_gpu_charge::validate_charge_provenance;
use crate::router_v2::handlers::analysis::results::MAX_RESULT_ARTIFACT_BYTES;

fn document(root: &Path, path: &str, limit: usize) -> Result<Value> {
    Ok(serde_json::from_slice(&read_bounded_regular_file(root, path, limit)?)?)
}

pub(super) fn selected(root: &Path) -> Result<bool> {
    const FILE: &str = "field-storage.v1.json";
    if !root.join(FILE).try_exists()? {
        return Ok(false);
    }
    let storage = document(root, FILE, 4096)?;
    if storage["storage"] != "zarr_v2_uncompressed" {
        return Ok(false);
    }
    ensure!(storage["schema_version"] == "fullmag_field_storage.v1"
        && storage["authoritative"] == true, "invalid field storage descriptor");
    Ok(true)
}

/// Probe metadata only. Never read a full array to discover available quantities.
pub(super) fn frame(root: &Path, quantity: &str) -> Result<Option<TransportArtifactFrame>> {
    let dir = format!("fields/{quantity}.zarr");
    let attrs_path = format!("{dir}/.zattrs");
    if !root.join(&attrs_path).try_exists()? {
        return Ok(None);
    }
    let mut attrs = document(root, &attrs_path, MAX_RESULT_ARTIFACT_BYTES as usize)?;
    if attrs["provenance"]["execution_engine"] != "cuda_fdm_charge_only" {
        return Ok(None);
    }
    let module_id = attrs["scope"].as_str().and_then(|scope| scope.strip_prefix("module:"))
        .context("missing charge module scope")?;
    let (revision, _) = validate_charge_provenance(&attrs["provenance"], module_id)?;
    ensure!(attrs["provenance"]["precision"] == "double"
        && attrs["provenance"].get("device").is_none_or(|device| device.as_str() == Some("gpu")),
        "charge series has conflicting GPU provenance");
    let spec = fullmag_quantities::quantity_spec(quantity).context("unknown charge quantity")?;
    let components = usize::from(spec.n_comp);
    let order = if components == 1 { json!(["scalar"]) } else { json!(["x", "y", "z"]) };
    ensure!(attrs["observable"] == quantity && attrs["unit"] == spec.unit
        && attrs["component_count"].as_u64() == Some(components as u64) && attrs["component_order"] == order
        && attrs["axes"] == json!(["sample", "component", "cell"])
        && attrs["storage_layout"] == "soa_component_major" && attrs["location"] == "cell"
        && attrs["sample_index_file"] == "samples.csv" && attrs["layout"]["backend"] == "fdm",
        "charge series has inconsistent field metadata");
    let grid: [u32; 3] = serde_json::from_value(attrs["layout"]["grid_cells"].clone())?;
    let cells = grid.into_iter().try_fold(1_usize, |n, axis| n.checked_mul(axis as usize))
        .context("charge grid size overflow")?;
    let expected = cells.checked_mul(components).and_then(|n| n.checked_mul(8))
        .context("charge chunk size overflow")?;
    ensure!(expected > 0 && expected as u64 <= MAX_RESULT_ARTIFACT_BYTES,
        "charge field exceeds the artifact read budget");
    let array = document(root, &format!("{dir}/.zarray"), 4096)?;
    let shape = json!([1, components, cells]);
    ensure!(array["zarr_format"] == 2 && array["shape"] == shape && array["chunks"] == shape
        && array["dtype"] == "<f8" && array["order"] == "C" && array["dimension_separator"] == "."
        && array.get("compressor") == Some(&Value::Null) && array.get("filters") == Some(&Value::Null),
        "invalid uncompressed CUDA charge array");
    let index: FramesIndexDocument = serde_json::from_slice(
        &read_bounded_regular_file(root, FRAMES_INDEX_FILE, 64 * 1024)?,
    )?;
    let [frame] = index.frames.as_slice() else {
        anyhow::bail!("stationary charge requires one saved frame");
    };
    ensure!(index.schema == FRAMES_INDEX_SCHEMA && !index.truncated && frame.index == 0
        && frame.step == 0 && frame.time_s.is_finite() && frame.time_s >= 0.0
        && frame.quantity_ids.iter().any(|id| id == quantity),
        "charge frame index differs from the requested quantity");
    let csv = read_bounded_regular_file(root, &format!("{dir}/samples.csv"), 4096)?;
    let mut lines = std::str::from_utf8(&csv)?.lines();
    ensure!(lines.next() == Some("sample,step,time,solver_dt,chunk_key,dtype,scalar_bytes,cell_count"),
        "invalid charge sample header");
    let row = lines.next().context("missing charge sample")?.split(',').collect::<Vec<_>>();
    ensure!(lines.next().is_none() && row.len() == 8 && row[0] == "0" && row[1] == "0"
        && row[3].parse::<f64>()? == 0.0 && row[4] == "0.0.0" && row[5] == "<f8"
        && row[6] == "8" && row[7].parse::<usize>()? == cells, "invalid charge sample");
    // The writer prints the clock with 15 decimal places in scientific notation.
    let time = row[2].parse::<f64>()?;
    ensure!(time.is_finite() && (time - frame.time_s).abs() <= 8.0 * f64::EPSILON * frame.time_s,
        "charge sample time differs from the saved frame");

    let relative_path = format!("{dir}/0.0.0");
    let metadata = std::fs::symlink_metadata(checked_path(root, &relative_path)?)?;
    ensure!(metadata.is_file() && metadata.len() == expected as u64, "invalid charge chunk length");
    attrs["step"] = Value::from(frame.step);
    attrs["revision"] = Value::from(revision);
    Ok(Some(TransportArtifactFrame::ChargeZarr { relative_path, attrs, expected }))
}

pub(super) fn read_values(root: &Path, path: &str, expected: usize, vector: bool) -> Result<Vec<f64>> {
    let bytes = read_bounded_regular_file(root, path, expected)?;
    ensure!(bytes.len() == expected, "charge chunk changed length");
    let stored = bytes.chunks_exact(8)
        .map(|chunk| f64::from_le_bytes(chunk.try_into().expect("eight bytes")))
        .collect::<Vec<_>>();
    drop(bytes);
    ensure!(stored.iter().all(|value| value.is_finite()), "non-finite charge field");
    Ok(super::interleaved_vectors(stored, vector))
}
