//! Large FEM and FDM arrays in live workspace snapshots.
//!
//! Only typed, reference-free array leaves can move to CAS. Preserve their
//! exact JSON bytes (including floating-point spelling) and every enclosing
//! object so the ordinary snapshot scanner still sees all reference edges.
//! Equal arrays in the solver plan, live mesh and preview share an object.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::marker::PhantomData;

use anyhow::{Context, Result, ensure};
use serde::de::{DeserializeOwned, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;

use crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES;
use crate::cas::{CasPinScope, hex_sha256, validate_hash};

const SCHEMA: &str = "fullmag.fem_snapshot_array.v1";
const MIN_ARRAY_BYTES: usize = 64 * 1024;
// Limit all occurrences, including repeated references. Disk admission limits
// the stored bytes; it does not limit in-memory expansion of a shared object.
const MAX_ARRAY_BYTES: usize = 256 * 1024 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 512 * 1024 * 1024;
const MAX_VALUES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Point,
    Edge,
    Index,
    Ordinal,
    Scalar,
    Column,
    Mask,
    Cell,
    Part,
    Facet,
    Role,
    RegionRun,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ArrayRef {
    schema_version: String,
    kind: Kind,
    object_ref: String,
    byte_length: usize,
    rows: usize,
}

impl Kind {
    fn width(self) -> usize {
        match self {
            Self::Point | Self::RegionRun => 3,
            Self::Edge => 2,
            _ => 1,
        }
    }

    fn count(self, bytes: &[u8]) -> Result<usize> {
        // Count and type-check in constant space. In particular a CAS blob
        // cannot inject new JSON fields, nested references or nonfinite data.
        struct Rows<T>(PhantomData<T>);
        impl<'de, T: DeserializeOwned> Visitor<'de> for Rows<T> {
            type Value = usize;

            fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                out.write_str("a typed FEM array")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<usize, A::Error> {
                let mut count = 0;
                while seq.next_element::<T>()?.is_some() {
                    count += 1;
                    if count > MAX_VALUES {
                        return Err(serde::de::Error::custom("FEM array exceeds item budget"));
                    }
                }
                Ok(count)
            }
        }

        fn count<T: DeserializeOwned>(bytes: &[u8]) -> Result<usize> {
            let mut reader = serde_json::Deserializer::from_slice(bytes);
            let rows = reader.deserialize_seq(Rows::<T>(PhantomData))?;
            reader.end()?;
            Ok(rows)
        }

        match self {
            Self::Point => count::<[f64; 3]>(bytes),
            Self::Edge => count::<[u32; 2]>(bytes),
            Self::Index => count::<u32>(bytes),
            Self::Ordinal => count::<u64>(bytes),
            Self::Scalar => count::<f64>(bytes),
            Self::Column => count::<[f64; 1]>(bytes),
            Self::Mask => count::<bool>(bytes),
            Self::Cell => count::<fullmag_ir::FemCellTypeIR>(bytes),
            Self::Part => count::<fullmag_ir::FemCellMeshPartIR>(bytes),
            Self::Facet => count::<fullmag_ir::FemFacetTypeIR>(bytes),
            Self::Role => count::<fullmag_ir::FemFacetRoleIR>(bytes),
            Self::RegionRun => count::<[u64; 3]>(bytes),
        }
    }
}

#[derive(Clone, Copy)]
enum Branch {
    Root,
    Preview,
    Metadata,
    Plan,
    Backend,
    Mesh,
    Cells,
    Facets,
    Geometry,
    MeshPart,
    Fields,
    Field,
    FdmBackend,
    FdmMaterial,
    FdmField,
    FdmLayout,
    FdmBasis,
}

struct Slot<'a> {
    kind: Kind,
    raw: &'a RawValue,
    is_mesh: bool,
}

// Read discriminators without materializing dense arrays into a JSON Value.
fn member<'a>(raw: &'a RawValue, name: &str) -> Result<Option<&'a RawValue>> {
    if !raw.get().starts_with('{') {
        return Ok(None);
    }
    let entries: BTreeMap<String, &'a RawValue> = serde_json::from_str(raw.get())?;
    Ok(entries.get(name).copied())
}

fn tag_is(raw: &RawValue, name: &str, expected: &str) -> Result<bool> {
    Ok(member(raw, name)?
        .and_then(|value| serde_json::from_str::<String>(value.get()).ok())
        .as_deref() == Some(expected))
}

// Only an explicitly tagged FDM backend plan enables FDM carrier paths.
// A layout tag alone is insufficient to reinterpret a FEM or arbitrary document.
fn is_fdm_snapshot(raw: &RawValue) -> Result<bool> {
    let mut found = false;
    for root in ["metadata", "mesh_workspace"] {
        let Some(meta) = member(raw, root)? else { continue };
        let Some(plan) = member(meta, "execution_plan")? else { continue };
        if plan.get() == "null" { continue; }
        let Some(backend) = member(plan, "backend_plan")? else { continue };
        if !tag_is(backend, "kind", "fdm")? {
            return Ok(false);
        }
        found = true;
    }
    Ok(found)
}

// Borrow raw arrays rather than allocating a second DOM for the execution plan.
// Only descend through documented typed FEM and FDM carrier paths.
fn collect<'a>(branch: Branch, raw: &'a RawValue, out: &mut Vec<Slot<'a>>, fdm: bool) -> Result<()> {
    use Branch::*;
    if !raw.get().starts_with('{') {
        return Ok(());
    }
    let entries: BTreeMap<String, &'a RawValue> = serde_json::from_str(raw.get())?;
    for (name, value) in entries {
        if matches!(branch, Fields) && fdm {
            if let Some(layout) = member(value, "layout")? {
                if tag_is(layout, "backend", "fdm")? {
                    collect(FdmField, value, out, fdm)?;
                }
            }
            continue;
        }
        let kind = match (branch, name.as_str()) {
            (Mesh, "nodes") | (Geometry, "points_m") | (Preview, "scalar_field")
            | (Backend, "initial_magnetization" | "equilibrium_magnetization"
                | "anisotropy_axis_field" | "exchange_normal_field") => Kind::Point,
            (FdmBasis, "field_xyz" | "field_xyz_apm_per_a")
            | (FdmBackend, "initial_magnetization" | "oersted_field_xyz" | "static_external_field_xyz")
            | (FdmMaterial, "anisotropy_axis_field" | "exchange_normal_field" | "dmi_vector_field")
                => Kind::Point,
            (FdmBackend, "region_mask" | "region_owner") => Kind::Index,
            (FdmBackend, "active_mask" | "slonczewski_active_mask" | "sot_active_mask")
            | (FdmLayout, "active_mask") => Kind::Mask,
            (FdmLayout, "region_mask_runs") => Kind::RegionRun,
            (FdmBackend, "dind_field" | "dbulk_field" | "curie_temperature_field")
            | (FdmMaterial, "ms_field" | "a_field" | "a_perp_field" | "alpha_field"
                | "ku1_field" | "ku2_field" | "curie_temperature_field"
                | "exchange_face_x_plus" | "exchange_face_y_plus" | "exchange_face_z_plus")
                => Kind::Scalar,
            (Geometry, "edges") => Kind::Edge,
            (Mesh, "element_markers" | "boundary_markers")
            | (MeshPart, "node_indices" | "boundary_face_indices")
            | (Cells | Facets, "offsets" | "nodes") => Kind::Index,
            (Cells | Facets, "global_ordinals") | (MeshPart, "facet_global_ordinals") => Kind::Ordinal,
            (FdmBackend, "antenna_zeeman_masks" | "regional_field_drive_bases"
                | "mask_field_term_bases" | "solved_antenna_drive_bases")
                if value.get().starts_with('[') => {
                    for basis in serde_json::from_str::<Vec<&RawValue>>(value.get())? {
                        collect(FdmBasis, basis, out, fdm)?;
                    }
                    continue;
                }
            (Mesh | Backend, "mesh_parts") if value.get().starts_with('[') => {
                for part in serde_json::from_str::<Vec<&RawValue>>(value.get())? {
                    collect(MeshPart, part, out, fdm)?;
                }
                continue;
            }
            (Cells, "types") => Kind::Cell,
            (Cells, "mesh_parts") => Kind::Part,
            (Facets, "types") => Kind::Facet,
            (Facets, "roles") => Kind::Role,
            (Preview, "active_mask") => Kind::Mask,
            (Preview, "vector_field_values")
            | (Backend, "ms_element_field" | "a_element_field") => Kind::Scalar,
            (Field | FdmField, "values") => {
                if let Some(first) = value.get().strip_prefix('[')
                    .and_then(|rest| rest.trim_start().strip_prefix('['))
                {
                    if first.split(']').next().is_some_and(|row| row.contains(',')) {
                        Kind::Point
                    } else {
                        Kind::Column
                    }
                } else if value.get().starts_with('{') {
                    // Older field carriers may store a separate object here.
                    let Ok(descriptor) = serde_json::from_str::<ArrayRef>(value.get()) else {
                        if value.get().contains("fullmag.fem_snapshot_array.") {
                            anyhow::bail!("invalid FEM field array descriptor");
                        }
                        continue;
                    };
                    ensure!(
                        matches!(descriptor.kind, Kind::Point | Kind::Scalar | Kind::Column),
                        "invalid field shape"
                    );
                    descriptor.kind
                } else {
                    Kind::Scalar
                }
            }
            _ => {
                let next = match (branch, name.as_str()) {
                    (Root | Preview, "fem_mesh") | (Backend, "mesh") => Mesh,
                    (Root, "metadata" | "mesh_workspace") => Metadata,
                    (Root, "preview") => Preview,
                    (Root, "latest_fields") => Fields,
                    (Fields, "m" | "mat_ms" | "mat_alpha" | "mat_aex" | "mat_dind"
                        | "mat_dbulk" | "H_eff" | "H_demag" | "H_exch") => Field,
                    (Metadata, "execution_plan") => Plan,
                    (Plan, "backend_plan") if fdm && tag_is(value, "kind", "fdm")? => FdmBackend,
                    (Plan, "backend_plan") => Backend,
                    (FdmBackend, "material") => FdmMaterial,
                    (Metadata, "artifact_layout") | (FdmField, "layout")
                        if fdm && tag_is(value, "backend", "fdm")? => FdmLayout,
                    (Mesh, "quadratic_geometry") => Geometry,
                    (Mesh, "cells") => Cells,
                    (Mesh, "facets") => Facets,
                    _ => continue,
                };
                collect(next, value, out, fdm)?;
                continue;
            }
        };
        out.push(Slot {
            kind,
            raw: value,
            is_mesh: matches!(branch, Mesh | Geometry),
        });
    }
    Ok(())
}

fn slots(bytes: &[u8]) -> Result<Vec<Slot<'_>>> {
    let mut slots = Vec::new();
    let root = serde_json::from_slice(bytes)?;
    let fdm = is_fdm_snapshot(root)?;
    collect(Branch::Root, root, &mut slots, fdm)?;
    if !fdm && !slots.iter().any(|slot| slot.is_mesh) {
        return Ok(Vec::new());
    }
    slots.sort_unstable_by_key(|s| s.raw.get().as_ptr());
    Ok(slots)
}

// The raw slices borrow the original serde_json input. Replace just these
// ranges; do not normalize unknown fields or hide duplicate keys in a Value.
fn rewrite(
    bytes: &[u8],
    replacements: &[(&RawValue, ArrayRef)],
    capacity: usize,
    mut write: impl FnMut(&mut Vec<u8>, &ArrayRef) -> Result<()>,
) -> Result<Vec<u8>> {
    let mut result = Vec::with_capacity(capacity);
    let mut cursor = 0;
    for (raw, reference) in replacements {
        let start = (raw.get().as_ptr() as usize)
            .checked_sub(bytes.as_ptr() as usize)
            .context("FEM array outside snapshot")?;
        result.extend_from_slice(bytes.get(cursor..start).context("overlapping FEM arrays")?);
        write(&mut result, reference)?;
        cursor = start + raw.get().len();
    }
    result.extend_from_slice(&bytes[cursor..]);
    Ok(result)
}

fn descriptors(bytes: &[u8]) -> Result<Vec<(&RawValue, ArrayRef)>> {
    let text = std::str::from_utf8(bytes)?;
    if !text.contains("object_ref") && !text.contains("\\u") {
        return Ok(Vec::new());
    }
    ensure!(bytes.len() as u64 <= MAX_CONTROL_DOCUMENT_BYTES, "oversized live snapshot");
    let mut expanded = bytes.len();
    let mut values = 0usize;
    let mut refs = Vec::new();
    for slot in slots(bytes)? {
        if !slot.raw.get().starts_with('{') {
            continue;
        }
        let descriptor: ArrayRef = serde_json::from_str(slot.raw.get())?;
        validate_hash(&descriptor.object_ref)?;
        ensure!(
            descriptor.schema_version == SCHEMA && descriptor.kind == slot.kind
                && (MIN_ARRAY_BYTES..=MAX_ARRAY_BYTES).contains(&descriptor.byte_length)
                && (1..=MAX_VALUES).contains(&descriptor.rows),
            "invalid FEM array descriptor"
        );
        expanded = expanded.checked_add(descriptor.byte_length)
            .context("FEM snapshot size overflow")?;
        values = values.checked_add(descriptor.rows * slot.kind.width())
            .context("FEM snapshot count overflow")?;
        ensure!(expanded <= MAX_SNAPSHOT_BYTES && values <= MAX_VALUES,
            "FEM snapshot exceeds expansion budget");
        refs.push((slot.raw, descriptor));
    }
    Ok(refs)
}

pub(crate) fn array_hashes(data: &[u8]) -> Result<HashSet<String>> {
    Ok(descriptors(data)?.into_iter().map(|(_, r)| r.object_ref).collect())
}

/// Encode an oversized live workspace before publishing any archive or
/// rebased store document. Keep old snapshots byte-identical below the cap.
pub fn compact_fem_snapshot(bytes: &mut Vec<u8>, pins: &mut CasPinScope<'_>) -> Result<()> {
    if bytes.len() as u64 <= MAX_CONTROL_DOCUMENT_BYTES {
        return Ok(());
    }
    ensure!(bytes.len() <= MAX_SNAPSHOT_BYTES, "FEM snapshot exceeds expansion budget");
    let mut replacements = Vec::new();
    let mut staged = HashMap::new();
    for slot in slots(bytes)? {
        let data = slot.raw.get().as_bytes();
        if data.len() < MIN_ARRAY_BYTES || !data.starts_with(b"[") {
            continue;
        }
        ensure!(data.len() <= MAX_ARRAY_BYTES, "FEM array exceeds byte budget");
        let object_ref = hex_sha256(data);
        let key = (slot.kind, object_ref.clone());
        let rows = if let Some(&known) = staged.get(&key) {
            known
        } else {
            let count = slot.kind.count(data)?;
            ensure!(pins.put(data)? == object_ref, "FEM array CAS digest mismatch");
            staged.insert(key, count);
            count
        };
        replacements.push((
            slot.raw,
            ArrayRef {
                schema_version: SCHEMA.into(),
                kind: slot.kind,
                object_ref,
                byte_length: data.len(),
                rows,
            },
        ));
    }
    let metadata_bytes = bytes.len() - replacements.iter()
        .map(|(raw, _)| raw.get().len())
        .sum::<usize>();
    ensure!(metadata_bytes as u64 <= MAX_CONTROL_DOCUMENT_BYTES,
        "live snapshot exceeds metadata budget after FEM array extraction");
    let control = rewrite(bytes, &replacements, metadata_bytes, |out, reference| {
        serde_json::to_writer(out, reference)?;
        Ok(())
    })?;
    ensure!(control.len() as u64 <= MAX_CONTROL_DOCUMENT_BYTES,
        "live snapshot still exceeds the 16 MiB metadata budget after FEM array extraction");
    descriptors(&control)?;
    *bytes = control;
    Ok(())
}

impl ArrayRef {
    fn check(&self, bytes: &[u8]) -> Result<()> {
        ensure!(self.byte_length == bytes.len() && hex_sha256(bytes) == self.object_ref,
            "FEM array content differs from its reference");
        ensure!(self.kind.count(bytes)? == self.rows, "FEM array row count mismatch");
        Ok(())
    }
}

/// Validate each unique typed CAS payload once in the same graph traversal
/// used for export, staged import and the in-memory archive reader.
pub(crate) fn verify(
    bytes: &[u8],
    mut read: impl FnMut(&str, u64) -> Result<Option<Vec<u8>>>,
) -> Result<HashSet<String>> {
    let mut seen = HashSet::new();
    let mut hashes = HashSet::new();
    for (_, descriptor) in descriptors(bytes)? {
        let hash = &descriptor.object_ref;
        let key = (hash.clone(), descriptor.kind, descriptor.byte_length, descriptor.rows);
        if seen.insert(key) {
            let data = read(hash, descriptor.byte_length as u64)?
                .context("FEM snapshot array missing from CAS")?;
            descriptor.check(&data)?;
            hashes.insert(hash.clone());
        }
    }
    Ok(hashes)
}

pub(crate) fn restore(
    bytes: Vec<u8>,
    mut read: impl FnMut(&str, u64) -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    let refs = descriptors(&bytes)?;
    if refs.is_empty() {
        return Ok(bytes);
    }
    // Repeated leaves can be copied from already verified output. Avoid
    // reading a second file or retaining an additional cache of large arrays.
    let mut decoded: HashMap<_, std::ops::Range<usize>> = HashMap::new();
    let capacity = bytes.len() + refs.iter().map(|(_, r)| r.byte_length).sum::<usize>();
    rewrite(&bytes, &refs, capacity, |out, descriptor| {
        let key = (
            descriptor.object_ref.clone(),
            descriptor.kind,
            descriptor.byte_length,
            descriptor.rows,
        );
        if let Some(range) = decoded.get(&key) {
            out.extend_from_within(range.clone());
        } else {
            let data = read(&descriptor.object_ref, descriptor.byte_length as u64)?;
            descriptor.check(&data)?;
            let start = out.len();
            out.extend_from_slice(&data);
            decoded.insert(key, start..out.len());
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn point_ref(data: &[u8]) -> ArrayRef {
        ArrayRef {
            schema_version: SCHEMA.into(),
            kind: Kind::Point,
            object_ref: hex_sha256(data),
            byte_length: data.len(),
            rows: 8192,
        }
    }

    fn snapshot(reference: &ArrayRef) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "fem_mesh": {"quadratic_geometry": {"points_m": reference}}
        }))
        .unwrap()
    }

    #[test]
    fn texture_fdm_snapshot_round_trips_dense_arrays_and_rejects_tampering() {
        let directory = tempfile::tempdir().unwrap();
        let cas = crate::cas::CasStore::open(directory.path()).unwrap();
        let mut pins = cas.pin_scope();
        let cells = 512 * 512;
        let points = format!("[{}]", vec!["[0.12345678901234567,-0.0,1.0]"; cells].join(","));
        let mask = format!("[{}]", vec!["true"; cells].join(","));
        let regions = format!("[{}]", vec!["17"; cells].join(","));
        let runs = format!("[{}]", (0..6000).map(|i| format!("[{},40,17]", i * 40))
            .collect::<Vec<_>>().join(","));
        let mut control = format!(
            r#"{{"metadata":{{"artifact_layout":{{"backend":"fdm","active_mask":{mask},"region_mask_runs":{runs}}},"execution_plan":{{"backend_plan":{{"kind":"fdm","active_mask":{mask},"region_mask":{regions},"initial_magnetization":{points},"regional_field_drive_bases":[{{"field_xyz":{points}}}]}}}}}},"latest_fields":{{"m":{{"layout":{{"backend":"fdm","active_mask":{mask}}},"values":{points}}},"H_eff":{{"layout":{{"backend":"fdm","active_mask":{mask}}}}}}}}}"#
        ).into_bytes();
        assert!(control.len() as u64 > MAX_CONTROL_DOCUMENT_BYTES);
        let original = control.clone();
        compact_fem_snapshot(&mut control, &mut pins).unwrap();
        assert!((control.len() as u64) < MAX_CONTROL_DOCUMENT_BYTES);
        let hashes = array_hashes(&control).unwrap();
        assert_eq!(hashes.len(), 4); // Repeated masks and vectors share CAS objects.
        let mut reads = 0;
        verify(&control, |hash, _| {
            reads += 1;
            let data = if hash == hex_sha256(points.as_bytes()) { points.as_bytes() }
                else if hash == hex_sha256(mask.as_bytes()) { mask.as_bytes() }
                else if hash == hex_sha256(regions.as_bytes()) { regions.as_bytes() }
                else if hash == hex_sha256(runs.as_bytes()) { runs.as_bytes() }
                else { panic!("unexpected CAS object") };
            Ok(Some(data.to_vec()))
        }).unwrap();
        assert_eq!(reads, 4);
        let restored = restore(control.clone(), |hash, _| {
            if hash == hex_sha256(points.as_bytes()) { Ok(points.as_bytes().to_vec()) }
            else if hash == hex_sha256(mask.as_bytes()) { Ok(mask.as_bytes().to_vec()) }
            else if hash == hex_sha256(regions.as_bytes()) { Ok(regions.as_bytes().to_vec()) }
            else if hash == hex_sha256(runs.as_bytes()) { Ok(runs.as_bytes().to_vec()) }
            else { anyhow::bail!("unexpected CAS object") }
        }).unwrap();
        assert_eq!(restored, original);
        assert!(restore(control, |_, _| Ok(b"[]".to_vec())).is_err());
    }

    #[test]
    fn texture_fdm_snapshot_requires_explicit_plan_and_layout_tags() {
        let doc = json!({
            "metadata": {"execution_plan": {"backend_plan": {"kind": "fem"}}},
            "latest_fields": {"other": {"layout": {"backend": "fdm"}, "values": [[1, 2, 3]]}}
        });
        let bytes = serde_json::to_vec(&doc).unwrap();
        assert!(slots(&bytes).unwrap().is_empty());
        let doc = json!({
            "metadata": {"execution_plan": {"backend_plan": {"kind": "fdm"}}},
            "latest_fields": {"other": {"layout": {"backend": "fem"}, "values": [[1, 2, 3]]}},
            "unrelated": {"active_mask": [true], "region_mask": [1]}
        });
        let bytes = serde_json::to_vec(&doc).unwrap();
        assert!(slots(&bytes).unwrap().is_empty());
        let bad = ArrayRef {
            schema_version: SCHEMA.into(), kind: Kind::Index,
            object_ref: hex_sha256(b"[1]"), byte_length: MIN_ARRAY_BYTES, rows: 1,
        };
        let bytes = serde_json::to_vec(&json!({
            "metadata": {"execution_plan": {"backend_plan": {"kind": "fdm", "active_mask": bad}}}
        })).unwrap();
        assert!(verify(&bytes, |_, _| panic!("wrong type must not be read")).is_err());
    }

    #[test]
    fn fem_snapshot_maps_only_typed_plan_preview_and_material_leaves() {
        let geometry = json!({
            "edges": [[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
            "points_m": [[0.625,0,0],[0,0.5,0],[0,0,0.5],[0.5,0.5,0],[0.5,0,0.5],[0,0.5,0.5]]
        });
        let plan = json!({
            "backend_plan": {"kind":"fem", "mesh": {
                "quadratic_geometry": geometry, "element_markers": [7]
            }}
        });
        let doc = serde_json::to_vec(&json!({
            "metadata": {"execution_plan": plan, "other": {"points_m": [[5,5,5]]}},
            "mesh_workspace": {"execution_plan": plan},
            "preview": {"fem_mesh": {"quadratic_geometry": geometry, "element_markers": [1]}},
            "latest_fields": {
                "m": {"values": [[1.0,0.0,0.0]], "payload_ref": "untouched"},
                "mat_alpha": {"values": [[0.02]]}
            }
        }))
        .unwrap();
        let arrays = slots(&doc).unwrap();
        assert_eq!(arrays.len(), 11);
        let mut points = HashSet::new();
        let mut markers = HashSet::new();
        for slot in arrays {
            let bytes = slot.raw.get().as_bytes();
            let rows = slot.kind.count(bytes).unwrap();
            match slot.kind {
                Kind::Point if rows == 6 => { points.insert(hex_sha256(bytes)); }
                Kind::Point | Kind::Column => assert_eq!(rows, 1),
                Kind::Edge => assert_eq!(rows, 6),
                Kind::Index => { markers.insert(slot.raw.get()); }
                _ => panic!("unexpected field in FEM snapshot"),
            }
        }
        assert_eq!(points.len(), 1);
        assert_eq!(markers, HashSet::from(["[1]", "[7]"]));
    }

    #[test]
    fn fem_snapshot_rejects_missing_wrong_digest_rows_and_shape() {
        let data = serde_json::to_vec(&vec![[1.5, -0.0, 3.0]; 8192]).unwrap();
        let mut reference = point_ref(&data);
        let control = snapshot(&reference);
        let hashes = verify(&control, |_, _| Ok(Some(data.clone()))).unwrap();
        assert_eq!(hashes, HashSet::from([reference.object_ref.clone()]));
        assert!(verify(&control, |_, _| Ok(None)).is_err());

        let mut changed = data.clone();
        changed[2] = b'9';
        assert!(restore(control.clone(), |_, _| Ok(changed.clone())).is_err());
        reference.rows -= 1;
        assert!(verify(&snapshot(&reference), |_, _| Ok(Some(data.clone()))).is_err());

        let pairs = serde_json::to_vec(&vec![[1.5, -0.0]; 8192]).unwrap();
        let wrong_width = snapshot(&point_ref(&pairs));
        assert!(restore(wrong_width, |_, _| Ok(pairs.clone())).is_err());

        // Even a valid SHA-256 cannot hide a new reference inside an array.
        let objects = serde_json::to_vec(&vec![json!({"object_ref":"untracked"}); 8192]).unwrap();
        assert!(verify(&snapshot(&point_ref(&objects)), |_, _| Ok(Some(objects.clone()))).is_err());
    }

    #[test]
    fn fem_snapshot_validates_schema_kind_and_repeated_expansion_before_io() {
        let mut reference = point_ref(b"unused");
        reference.byte_length = MAX_ARRAY_BYTES;
        let duplicated = serde_json::to_vec(&json!({
            "fem_mesh": {"nodes": reference},
            "preview": {"fem_mesh": {"nodes": reference}}
        }))
        .unwrap();
        assert!(restore(duplicated, |_, _| panic!("unbounded read")).is_err());
        reference.rows = MAX_VALUES / 3 + 1;
        assert!(verify(&snapshot(&reference), |_, _| panic!("too many values")).is_err());
        reference.rows = 8192;
        reference.kind = Kind::Edge;
        assert!(verify(&snapshot(&reference), |_, _| panic!("wrong type")).is_err());
        reference.kind = Kind::Point;
        reference.schema_version = "fullmag.fem_snapshot_array.v2".into();
        assert!(verify(&snapshot(&reference), |_, _| panic!("unknown schema")).is_err());
    }
}
