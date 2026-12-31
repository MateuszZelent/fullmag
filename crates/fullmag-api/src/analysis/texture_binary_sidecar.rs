//! Bounded worker sidecars. Paths are supplied by the supervisor, never by a request.
use std::io::Read;
use std::path::Path;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::schemas::magnetic_textures::TextureBinaryBlockDescriptorV2;
use super::texture_jobs::{sha256_hex_bytes, FMTB_CODEC_V1};

const MAX_SIDECAR_BYTES: usize = 16 * 1024 * 1024;
const MAX_BLOCK_BYTES: usize = 8 * 1024 * 1024;
const MAX_BLOCKS: usize = 16;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SidecarBlock {
    block_id: String,
    kind: String,
    units: String,
    shape: Vec<u64>,
    storage: String,
    offset: u64,
    byte_length: u64,
    sha256: String,
}

type WorkerError = (String, String);

fn invalid(message: impl Into<String>) -> WorkerError {
    ("worker_invalid_output".into(), message.into())
}

/// Remove sidecar descriptors from the legacy JSON block list, validate all
/// sizes before allocation, then convert each checked payload to FMTB v1.
pub(super) fn take_sidecar_blocks(
    raw: &mut serde_json::Value,
    path: &Path,
    total_budget: usize,
) -> Result<Vec<(TextureBinaryBlockDescriptorV2, Vec<u8>)>, WorkerError> {
    let list = raw.get_mut("raw_blocks").and_then(|v| v.as_array_mut())
        .ok_or_else(|| invalid("Missing numerical blocks"))?;
    let mut legacy = Vec::new();
    let mut blocks = Vec::new();
    let mut expected = 0u64;
    let mut encoded_total = 0u64;
    let mut ids = std::collections::BTreeSet::new();
    for value in std::mem::take(list) {
        if value.get("storage").is_none() {
            legacy.push(value);
            continue;
        }
        let block: SidecarBlock = serde_json::from_value(value)
            .map_err(|e| invalid(format!("Invalid sidecar descriptor: {e}")))?;
        if blocks.len() >= MAX_BLOCKS || block.storage != "binary_sidecar_v1"
            || block.block_id.is_empty() || block.block_id.len() > 128
            || !block.block_id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
            || block.kind != block.block_id || !ids.insert(block.block_id.clone())
            || !matches!(block.units.as_str(), "s" | "m" | "Hz" | "1")
            || block.shape.is_empty() || block.shape.len() > 3
            || block.shape.iter().any(|&d| d == 0)
            || block.shape.iter().try_fold(8u64, |n, &d| n.checked_mul(d)) != Some(block.byte_length)
            || block.byte_length > MAX_BLOCK_BYTES as u64 || block.offset != expected
            || block.sha256.len() != 64 || !block.sha256.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err(invalid("Invalid sidecar block shape, identity or size"));
        }
        let encoded_size = block.byte_length.checked_add(48 + 8 * block.shape.len() as u64)
            .ok_or_else(|| invalid("Sidecar size overflow"))?;
        encoded_total = encoded_total.checked_add(encoded_size).ok_or_else(|| invalid("Sidecar size overflow"))?;
        expected = expected.checked_add(block.byte_length).ok_or_else(|| invalid("Sidecar size overflow"))?;
        if encoded_size > MAX_BLOCK_BYTES as u64 || encoded_total > MAX_SIDECAR_BYTES as u64
            || expected > total_budget as u64
        {
            return Err(invalid("Sidecar exceeds worker output budget"));
        }
        blocks.push(block);
    }
    *list = legacy;
    if blocks.is_empty() {
        return Ok(Vec::new());
    }
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|e| invalid(format!("Missing sidecar: {e}")))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() != expected {
        return Err(invalid("Sidecar file type or length mismatch"));
    }
    let mut file = std::fs::File::open(path).map_err(|e| invalid(format!("Open sidecar: {e}")))?;
    let mut output = Vec::with_capacity(blocks.len());
    for block in blocks {
        let mut bytes = vec![0u8; block.byte_length as usize];
        file.read_exact(&mut bytes).map_err(|e| invalid(format!("Read sidecar: {e}")))?;
        if !sha256_hex_bytes(&bytes).eq_ignore_ascii_case(&block.sha256)
            || bytes.chunks_exact(8).any(|x| !f64::from_le_bytes(x.try_into().unwrap()).is_finite())
        {
            return Err(invalid("Sidecar checksum or finite-value validation failed"));
        }
        // Assemble FMTB directly from the validated little-endian payload.
        let mut encoded = Vec::with_capacity(48 + 8 * block.shape.len() + bytes.len());
        encoded.extend_from_slice(b"FMTB.v1\0");
        encoded.extend_from_slice(&1u32.to_le_bytes());
        encoded.extend_from_slice(&(block.shape.len() as u32).to_le_bytes());
        for &dim in &block.shape {
            encoded.extend_from_slice(&dim.to_le_bytes());
        }
        encoded.extend_from_slice(&Sha256::digest(&bytes));
        encoded.extend_from_slice(&bytes);
        let descriptor = TextureBinaryBlockDescriptorV2 {
            block_id: block.block_id, kind: block.kind, codec: FMTB_CODEC_V1.into(),
            dtype: "float64_le".into(), shape: block.shape, units: block.units,
            byte_length: encoded.len() as u64, sha256: sha256_hex_bytes(&encoded),
        };
        output.push((descriptor, encoded));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn descriptor(bytes: &[u8]) -> serde_json::Value {
        json!({"block_id":"waveguide_map_values","kind":"waveguide_map_values","units":"1",
            "shape":[1,2],"storage":"binary_sidecar_v1","offset":0,"byte_length":16,
            "sha256":sha256_hex_bytes(bytes)})
    }

    #[test]
    fn sidecar_validates_before_allocation_and_preserves_legacy_blocks() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("blocks.bin");
        let bytes: Vec<u8> = [1.0f64, -2.0].into_iter().flat_map(f64::to_le_bytes).collect();
        std::fs::write(&path, &bytes).unwrap();
        let mut raw = json!({"raw_blocks":[{"block_id":"legacy","values":[1]}, descriptor(&bytes)]});
        let blocks = take_sidecar_blocks(&mut raw, &path, 16).unwrap();
        assert_eq!(raw["raw_blocks"].as_array().unwrap().len(), 1);
        let (_, expected) = super::super::texture_jobs::encode_fmtb_f64_block(
            "waveguide_map_values", "waveguide_map_values", vec![1, 2], "1", &[1.0, -2.0]);
        assert_eq!(blocks[0].1, expected);
        let mut too_large = json!({"raw_blocks":[descriptor(&bytes)]});
        assert!(take_sidecar_blocks(&mut too_large, &path, 15).is_err());
        let mut bad = descriptor(&bytes);
        bad["shape"] = json!([u64::MAX, 2]);
        assert!(take_sidecar_blocks(&mut json!({"raw_blocks":[bad]}), &path, 16).is_err());
        std::fs::write(&path, [0u8; 16]).unwrap();
        assert!(take_sidecar_blocks(&mut json!({"raw_blocks":[descriptor(&bytes)]}), &path, 16).is_err());
    }
}
