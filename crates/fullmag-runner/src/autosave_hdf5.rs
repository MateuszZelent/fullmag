use crate::autosave_storage::{
    update_artifact_manifest, AutosaveTargetWriter, ContinuousIndexEntry, FieldSampleLayout,
    StageManifest, StageSampleCoordinate,
};
use fullmag_ir::AutosaveLayoutIR;
use hdf5::{Dataset, Extents, File, Group};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Maximum elements along axis 1 per HDF5 chunk (128 MiB of `f64`), keeping
/// each sample slab in one chunk for typical grids while staying far below
/// libhdf5's 4 GiB per-chunk limit on very large meshes.
const MAX_HDF5_CHUNK_WIDTH: usize = 16 * 1024 * 1024;
/// Short rows share one chunk. It stays below libhdf5's default 1 MiB chunk
/// cache, so appending a row does not rewrite the chunk on disk.
const HDF5_CHUNK_TARGET_BYTES: usize = 512 * 1024;
const HDF5_CHUNK_MAX_ROWS: usize = 1024;
/// A crash loses at most the samples of this interval.
const HDF5_FLUSH_INTERVAL: Duration = Duration::from_secs(30);

pub struct Hdf5AutosaveWriter {
    root: PathBuf,
    current: Option<StreamingStage>,
}

struct StreamingDataset {
    dataset: Dataset,
    rows: usize,
    width: usize,
}

impl StreamingDataset {
    fn create(group: &Group, name: &str, width: usize) -> Result<Self, String> {
        let chunk_width = width.clamp(1, MAX_HDF5_CHUNK_WIDTH);
        let chunk_rows = (HDF5_CHUNK_TARGET_BYTES / (chunk_width * std::mem::size_of::<f64>()))
            .clamp(1, HDF5_CHUNK_MAX_ROWS);
        let dataset = group
            .new_dataset::<f64>()
            .shape(Extents::simple((0, width)).resizable())
            .chunk((chunk_rows, chunk_width))
            .create(name)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            dataset,
            rows: 0,
            width,
        })
    }

    fn append_row(
        &mut self,
        values: &[f64],
        mismatch_error: impl FnOnce() -> String,
    ) -> Result<(), String> {
        if values.len() != self.width {
            return Err(mismatch_error());
        }
        let row_index = self.rows;
        let new_rows = row_index
            .checked_add(1)
            .ok_or_else(|| "HDF5 dataset row count overflow".to_string())?;
        self.dataset
            .resize((new_rows, self.width))
            .map_err(|error| error.to_string())?;
        if self.width > 0 {
            self.dataset
                .write_slice(values, (row_index, ..))
                .map_err(|error| error.to_string())?;
        }
        self.rows = new_rows;
        Ok(())
    }
}

struct StreamingStage {
    manifest: StageManifest,
    file: File,
    stage_group: Group,
    fields_group: Option<Group>,
    table: Option<StreamingDataset>,
    fields: BTreeMap<String, StreamingDataset>,
    /// Physical time of every field sample, in `field_times/<quantity>`.
    field_times: BTreeMap<String, StreamingDataset>,
    layouts: BTreeMap<String, FieldSampleLayout>,
    index: Vec<ContinuousIndexEntry>,
    unflushed_field_samples: usize,
    unflushed_since: Option<Instant>,
}

impl StreamingStage {
    fn note_append(&mut self) {
        self.unflushed_since.get_or_insert_with(Instant::now);
    }

    /// Returns whether field samples were written since the previous flush.
    fn flush(&mut self) -> Result<bool, String> {
        if self.unflushed_since.take().is_none() {
            return Ok(false);
        }
        self.file.flush().map_err(|error| error.to_string())?;
        Ok(std::mem::take(&mut self.unflushed_field_samples) > 0)
    }
}

impl Hdf5AutosaveWriter {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            current: None,
        }
    }

    pub fn file_path(&self, target: &str) -> PathBuf {
        self.root.join(format!("{target}.h5"))
    }
}

impl AutosaveTargetWriter for Hdf5AutosaveWriter {
    fn begin_stage(&mut self, manifest: &StageManifest) -> Result<(), String> {
        if self.current.is_some() {
            return Err("HDF5 autosave already has an active stage".into());
        }
        std::fs::create_dir_all(&self.root).map_err(|error| error.to_string())?;
        update_artifact_manifest(&self.root, manifest)?;
        let path = self.file_path(&manifest.target);
        let file = if path.exists() {
            File::open_rw(&path).map_err(|error| error.to_string())?
        } else {
            File::create(&path).map_err(|error| error.to_string())?
        };
        let stages = require_group(&file, "stages")?;
        let stage_group = stages
            .create_group(&format!(
                "stage_{:04}_{}",
                manifest.stage_index, manifest.stage_id
            ))
            .map_err(|error| error.to_string())?;
        // An interrupted run keeps a readable, incomplete stage.
        write_json_bytes(&stage_group, "manifest_json", manifest)?;
        if !manifest.table_quantities.is_empty() {
            write_json_bytes(
                &stage_group,
                "table_quantities_json",
                &manifest.table_quantities,
            )?;
        }
        file.flush().map_err(|error| error.to_string())?;
        self.current = Some(StreamingStage {
            manifest: manifest.clone(),
            file,
            stage_group,
            fields_group: None,
            table: None,
            fields: BTreeMap::new(),
            field_times: BTreeMap::new(),
            layouts: BTreeMap::new(),
            index: Vec::new(),
            unflushed_field_samples: 0,
            unflushed_since: None,
        });
        Ok(())
    }

    fn append_table_row(
        &mut self,
        entry: &ContinuousIndexEntry,
        values: &[f64],
    ) -> Result<(), String> {
        let current = self.current_mut()?;
        if values.len() != current.manifest.table_quantities.len() {
            return Err("HDF5 table row does not match declared quantity count".into());
        }
        if current.table.is_none() {
            current.table = Some(StreamingDataset::create(
                &current.stage_group,
                "table",
                values.len(),
            )?);
        }
        current
            .table
            .as_mut()
            .expect("table dataset initialized")
            .append_row(values, || {
                "HDF5 table row does not match declared quantity count".to_string()
            })?;
        current.index.push(entry.clone());
        current.note_append();
        Ok(())
    }

    fn describe_field(&mut self, quantity: &str, layout: &FieldSampleLayout) {
        if let Some(current) = self.current.as_mut() {
            current
                .layouts
                .entry(quantity.to_string())
                .or_insert_with(|| layout.clone());
        }
    }

    fn append_field_sample(
        &mut self,
        entry: &ContinuousIndexEntry,
        quantity: &str,
        values: &[f64],
    ) -> Result<(), String> {
        let current = self.current_mut()?;
        if !current
            .manifest
            .field_quantities
            .iter()
            .any(|value| value == quantity)
        {
            return Err(format!("HDF5 field '{quantity}' was not declared"));
        }
        if let Some(dataset) = current.fields.get_mut(quantity) {
            dataset.append_row(values, || {
                format!("HDF5 field '{quantity}' shape changed within a stage")
            })?;
        } else {
            let fields_group = match current.fields_group.as_ref() {
                Some(group) => group,
                None => {
                    let group = current
                        .stage_group
                        .create_group("fields")
                        .map_err(|error| error.to_string())?;
                    current.fields_group = Some(group);
                    current
                        .fields_group
                        .as_ref()
                        .expect("fields group initialized")
                }
            };
            let mut dataset = StreamingDataset::create(fields_group, quantity, values.len())?;
            write_field_attributes(
                &dataset.dataset,
                quantity,
                current.layouts.get(quantity),
                current.manifest.provenance.as_ref(),
            )?;
            dataset.append_row(values, || {
                format!("HDF5 field '{quantity}' shape changed within a stage")
            })?;
            current.fields.insert(quantity.to_string(), dataset);
        }
        if let StageSampleCoordinate::PhysicalTime { time_s } = entry.coordinate {
            if !current.field_times.contains_key(quantity) {
                let group = require_group(&current.stage_group, "field_times")?;
                current.field_times.insert(
                    quantity.to_string(),
                    StreamingDataset::create(&group, quantity, 1)?,
                );
            }
            current
                .field_times
                .get_mut(quantity)
                .expect("field time dataset initialized")
                .append_row(&[time_s], || "HDF5 field time must be one value".to_string())?;
        }
        current.index.push(entry.clone());
        current.unflushed_field_samples += 1;
        current.note_append();
        Ok(())
    }

    fn finish_stage(&mut self, manifest: &StageManifest) -> Result<(), String> {
        let current = self
            .current
            .take()
            .ok_or_else(|| "HDF5 autosave has no active stage".to_string())?;
        write_json_bytes(&current.stage_group, "manifest_json", manifest)?;
        if !current.index.is_empty() {
            write_json_bytes(&current.stage_group, "index_json", &current.index)?;
        }
        if manifest.layout == AutosaveLayoutIR::Continuous {
            let continuous = require_group(&current.file, "continuous")?;
            let name = format!("stage_{:04}_index_json", manifest.stage_index);
            write_json_bytes(&continuous, &name, &current.index)?;
        }
        current.file.flush().map_err(|error| error.to_string())?;
        update_artifact_manifest(&self.root, manifest)
    }
}

impl Hdf5AutosaveWriter {
    /// Returns whether buffered field samples became durable.
    pub(crate) fn flush_due(&mut self, now: Instant) -> Result<bool, String> {
        match self.current.as_mut() {
            Some(current)
                if current.unflushed_since.is_some_and(|since| {
                    now.saturating_duration_since(since) >= HDF5_FLUSH_INTERVAL
                }) =>
            {
                current.flush()
            }
            _ => Ok(false),
        }
    }

    pub(crate) fn flush_pending(&mut self) -> Result<(), String> {
        match self.current.as_mut() {
            Some(current) => current.flush().map(|_| ()),
            None => Ok(()),
        }
    }

    pub(crate) fn update_provenance(
        &mut self,
        provenance: &serde_json::Value,
    ) -> Result<(), String> {
        let current = self.current_mut()?;
        current.manifest.provenance = Some(provenance.clone());
        write_json_bytes(&current.stage_group, "manifest_json", &current.manifest)?;
        for dataset in current.fields.values() {
            write_grid_attributes(&dataset.dataset, dataset.width, provenance)?;
        }
        current.note_append();
        Ok(())
    }

    fn current_mut(&mut self) -> Result<&mut StreamingStage, String> {
        self.current
            .as_mut()
            .ok_or_else(|| "HDF5 autosave has no active stage".to_string())
    }
}

fn require_group(parent: &Group, name: &str) -> Result<Group, String> {
    if parent.link_exists(name) {
        parent.group(name).map_err(|error| error.to_string())
    } else {
        parent.create_group(name).map_err(|error| error.to_string())
    }
}

/// Store a JSON document as bytes, replacing an earlier version.
fn write_json_bytes(
    group: &Group,
    name: &str,
    value: &impl serde::Serialize,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    if group.link_exists(name) {
        group.unlink(name).map_err(|error| error.to_string())?;
    }
    group
        .new_dataset_builder()
        .with_data(&bytes)
        .create(name)
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn write_text_attribute(dataset: &Dataset, name: &str, value: &str) -> Result<(), String> {
    let text: hdf5::types::VarLenUnicode = value
        .parse()
        .map_err(|error| format!("invalid HDF5 attribute '{name}': {error}"))?;
    dataset
        .new_attr::<hdf5::types::VarLenUnicode>()
        .create(name)
        .and_then(|attribute| attribute.write_scalar(&text))
        .map_err(|error| error.to_string())
}

/// The same description that Zarr stage arrays carry in `.zattrs`.
fn write_field_attributes(
    dataset: &Dataset,
    quantity: &str,
    layout: Option<&FieldSampleLayout>,
    provenance: Option<&serde_json::Value>,
) -> Result<(), String> {
    write_text_attribute(dataset, "quantity", quantity)?;
    if let Some(layout) = layout {
        write_text_attribute(dataset, "component_order", &layout.component_order)?;
        write_text_attribute(dataset, "storage_layout", layout.storage_layout())?;
        write_text_attribute(dataset, "location", &layout.location)?;
        write_text_attribute(dataset, "scope", &layout.scope)?;
        dataset
            .new_attr::<u64>()
            .create("component_count")
            .and_then(|attribute| attribute.write_scalar(&(layout.component_count as u64)))
            .map_err(|error| error.to_string())?;
    }
    if let Some(spec) = fullmag_quantities::quantity_spec(quantity) {
        write_text_attribute(dataset, "unit", spec.unit)?;
    }
    if let Some(provenance) = provenance {
        let width = dataset.shape().get(1).copied().unwrap_or(0);
        write_grid_attributes(dataset, width, provenance)?;
    }
    Ok(())
}

/// FDM fields also name their grid, so a reader can restore the cell positions.
fn write_grid_attributes(
    dataset: &Dataset,
    width: usize,
    provenance: &serde_json::Value,
) -> Result<(), String> {
    let layout = &provenance["layout"];
    let triple = |key: &str| -> Option<Vec<f64>> {
        let values: Vec<f64> = layout[key]
            .as_array()?
            .iter()
            .filter_map(serde_json::Value::as_f64)
            .collect();
        (values.len() == 3).then_some(values)
    };
    let Some(grid) = triple("grid_cells") else {
        return Ok(());
    };
    let grid: Vec<u64> = grid.iter().map(|count| *count as u64).collect();
    let cells = grid.iter().product::<u64>() as usize;
    if layout["backend"] != "fdm" || cells == 0 || width % cells != 0 {
        return Ok(());
    }
    if dataset.attr("grid_cells").is_err() {
        dataset
            .new_attr_builder()
            .with_data(&grid)
            .create("grid_cells")
            .map_err(|error| error.to_string())?;
    }
    for (key, name) in [("cell_size", "cell_size_m"), ("origin_m", "origin_m")] {
        if let Some(values) = triple(key).filter(|_| dataset.attr(name).is_err()) {
            dataset
                .new_attr_builder()
                .with_data(&values)
                .create(name)
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autosave_storage::{AutosaveTargetState, StageSampleCoordinate};
    use fullmag_ir::{AutosaveFormatIR, AutosaveLayoutIR};

    #[test]
    fn hdf5_preserves_stage_payload_and_metadata_only_continuous_index() {
        let root =
            std::env::temp_dir().join(format!("fullmag-autosave-h5-{}", uuid::Uuid::new_v4()));
        let mut writer = Hdf5AutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("main");
        state
            .begin_stage(
                &mut writer,
                "run",
                AutosaveLayoutIR::Continuous,
                AutosaveFormatIR::Hdf5,
                vec!["mx".into()],
                vec!["m".into()],
            )
            .unwrap();
        state
            .append_table_row(
                &mut writer,
                StageSampleCoordinate::PhysicalTime { time_s: 1e-12 },
                &[0.5],
            )
            .unwrap();
        state
            .append_field_sample(
                &mut writer,
                StageSampleCoordinate::PhysicalTime { time_s: 1e-12 },
                "m",
                &[1.0, 0.0, 0.0],
            )
            .unwrap();
        state.finish_stage(&mut writer).unwrap();

        let file = File::open(root.join("main.h5")).unwrap();
        assert_eq!(
            file.dataset("stages/stage_0000_run/table").unwrap().shape(),
            [1, 1]
        );
        assert_eq!(
            file.dataset("stages/stage_0000_run/fields/m")
                .unwrap()
                .shape(),
            [1, 3]
        );
        assert!(file.dataset("continuous/stage_0000_index_json").is_ok());
        assert!(file.dataset("continuous/table").is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn hdf5_streams_multi_sample_chunked_extensible_datasets_with_exact_values() {
        let root = std::env::temp_dir().join(format!(
            "fullmag-autosave-h5-stream-{}",
            uuid::Uuid::new_v4()
        ));
        let mut writer = Hdf5AutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("main");

        state
            .begin_stage(
                &mut writer,
                "relax",
                AutosaveLayoutIR::Continuous,
                AutosaveFormatIR::Hdf5,
                vec!["mx".into(), "E_total".into()],
                vec!["m".into(), "H_eff".into()],
            )
            .unwrap();

        let table_samples: &[[f64; 2]] = &[
            [0.1, -1.5e-18],
            [0.2, -1.8e-18],
            [0.3, -2.1e-18],
            [0.4, -2.4e-18],
        ];
        let m_samples: &[[f64; 6]] = &[
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [0.9, 0.1, 0.0, 0.1, 0.9, 0.0],
            [0.8, 0.2, 0.0, 0.2, 0.8, 0.0],
        ];
        let h_samples: &[[f64; 3]] = &[[10.0, 20.0, 30.0], [40.0, 50.0, 60.0]];

        for (step, row) in table_samples.iter().enumerate() {
            state
                .append_table_row(
                    &mut writer,
                    StageSampleCoordinate::AcceptedStep {
                        accepted_step: step as u64,
                    },
                    row,
                )
                .unwrap();
        }
        for (step, sample) in m_samples.iter().enumerate() {
            state
                .append_field_sample(
                    &mut writer,
                    StageSampleCoordinate::AcceptedStep {
                        accepted_step: step as u64,
                    },
                    "m",
                    sample,
                )
                .unwrap();
        }
        // Shape mismatch within an active stage must fail without corrupting prior slabs.
        let shape_err = state
            .append_field_sample(
                &mut writer,
                StageSampleCoordinate::AcceptedStep { accepted_step: 99 },
                "m",
                &[1.0, 2.0],
            )
            .expect_err("ragged field slab must be rejected");
        assert!(shape_err.contains("shape changed"));

        for (step, sample) in h_samples.iter().enumerate() {
            state
                .append_field_sample(
                    &mut writer,
                    StageSampleCoordinate::AcceptedStep {
                        accepted_step: step as u64,
                    },
                    "H_eff",
                    sample,
                )
                .unwrap();
        }
        state.finish_stage(&mut writer).unwrap();

        // Append a second stage with the same continuous schema to verify
        // open_rw reuse and lazy omission of unwritten field groups.
        state
            .begin_stage(
                &mut writer,
                "run",
                AutosaveLayoutIR::Continuous,
                AutosaveFormatIR::Hdf5,
                vec!["mx".into(), "E_total".into()],
                vec!["m".into(), "H_eff".into()],
            )
            .unwrap();
        state
            .append_table_row(
                &mut writer,
                StageSampleCoordinate::PhysicalTime { time_s: 2e-12 },
                &[0.75, -2.5e-18],
            )
            .unwrap();
        state.finish_stage(&mut writer).unwrap();

        let file = File::open(root.join("main.h5")).unwrap();
        let table_ds = file.dataset("stages/stage_0000_relax/table").unwrap();
        assert!(table_ds.is_chunked());
        assert!(table_ds.is_resizable());
        assert_eq!(table_ds.shape(), [4, 2]);
        assert_eq!(
            table_ds.read_raw::<f64>().unwrap(),
            table_samples
                .iter()
                .flatten()
                .copied()
                .collect::<Vec<f64>>()
        );

        let m_ds = file.dataset("stages/stage_0000_relax/fields/m").unwrap();
        assert!(m_ds.is_chunked());
        assert!(m_ds.is_resizable());
        assert_eq!(m_ds.shape(), [3, 6]);
        assert_eq!(
            m_ds.read_raw::<f64>().unwrap(),
            m_samples.iter().flatten().copied().collect::<Vec<f64>>()
        );

        let h_ds = file
            .dataset("stages/stage_0000_relax/fields/H_eff")
            .unwrap();
        assert!(h_ds.is_chunked());
        assert!(h_ds.is_resizable());
        assert_eq!(h_ds.shape(), [2, 3]);
        assert_eq!(
            h_ds.read_raw::<f64>().unwrap(),
            h_samples.iter().flatten().copied().collect::<Vec<f64>>()
        );

        let quantities_bytes: Vec<u8> = file
            .dataset("stages/stage_0000_relax/table_quantities_json")
            .unwrap()
            .read_raw()
            .unwrap();
        let quantities: Vec<String> = serde_json::from_slice(&quantities_bytes).unwrap();
        assert_eq!(quantities, vec!["mx", "E_total"]);

        let manifest_bytes: Vec<u8> = file
            .dataset("stages/stage_0000_relax/manifest_json")
            .unwrap()
            .read_raw()
            .unwrap();
        let manifest: StageManifest = serde_json::from_slice(&manifest_bytes).unwrap();
        assert!(manifest.complete);
        assert_eq!(manifest.table_sample_count, 4);
        assert_eq!(manifest.field_sample_count, 5);

        let index_bytes: Vec<u8> = file
            .dataset("continuous/stage_0000_index_json")
            .unwrap()
            .read_raw()
            .unwrap();
        let index: Vec<ContinuousIndexEntry> = serde_json::from_slice(&index_bytes).unwrap();
        assert_eq!(index.len(), 9);

        let stage1_table = file.dataset("stages/stage_0001_run/table").unwrap();
        assert!(stage1_table.is_chunked());
        assert!(stage1_table.is_resizable());
        assert_eq!(stage1_table.shape(), [1, 2]);
        assert_eq!(stage1_table.read_raw::<f64>().unwrap(), vec![0.75, -2.5e-18]);
        assert!(file.group("stages/stage_0001_run/fields").is_err());
        assert!(file.dataset("continuous/stage_0001_index_json").is_ok());

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn hdf5_flushes_an_open_stage_and_describes_its_fields() {
        let root =
            std::env::temp_dir().join(format!("fullmag-autosave-h5-{}", uuid::Uuid::new_v4()));
        let mut writer = Hdf5AutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("main");
        state
            .begin_stage(
                &mut writer,
                "run",
                AutosaveLayoutIR::Separate,
                AutosaveFormatIR::Hdf5,
                vec![],
                vec!["m".into()],
            )
            .unwrap();
        writer
            .update_provenance(&serde_json::json!({"layout": {
                "backend": "fdm", "grid_cells": [2, 1, 1], "cell_size": [1e-9, 2e-9, 3e-9]
            }}))
            .unwrap();
        writer.describe_field(
            "m",
            &FieldSampleLayout {
                component_count: 3,
                component_order: "xyz".into(),
                component_major: true,
                location: "cell".into(),
                scope: "full".into(),
            },
        );
        for sample in 0..3 {
            state
                .append_field_sample(
                    &mut writer,
                    StageSampleCoordinate::PhysicalTime {
                        time_s: f64::from(sample) * 1e-12,
                    },
                    "m",
                    &[1.0, 1.0, 0.0, 0.0, 0.0, 0.0],
                )
                .unwrap();
        }
        assert!(!writer.flush_due(Instant::now()).unwrap());
        assert!(writer
            .flush_due(Instant::now() + HDF5_FLUSH_INTERVAL)
            .unwrap());
        // Nothing new arrived, so the second flush has nothing to publish.
        assert!(!writer
            .flush_due(Instant::now() + HDF5_FLUSH_INTERVAL)
            .unwrap());

        // A copy of the flushed file is what a crash would leave behind.
        let copy = root.join("crash.h5");
        std::fs::copy(root.join("main.h5"), &copy).unwrap();
        let file = File::open(&copy).unwrap();
        let field = file.dataset("stages/stage_0000_run/fields/m").unwrap();
        assert_eq!(field.shape(), [3, 6]);
        let text = |name: &str| {
            field
                .attr(name)
                .unwrap()
                .read_scalar::<hdf5::types::VarLenUnicode>()
                .unwrap()
                .to_string()
        };
        assert_eq!(text("storage_layout"), "soa_component_major");
        assert_eq!(text("component_order"), "xyz");
        assert_eq!(
            field.attr("grid_cells").unwrap().read_raw::<u64>().unwrap(),
            vec![2, 1, 1]
        );
        assert_eq!(
            file.dataset("stages/stage_0000_run/field_times/m")
                .unwrap()
                .read_raw::<f64>()
                .unwrap(),
            vec![0.0, 1e-12, 2e-12]
        );
        drop(field);
        drop(file);
        state.finish_stage(&mut writer).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn hdf5_handles_empty_stage_and_zero_width_datasets() {
        let root = std::env::temp_dir().join(format!(
            "fullmag-autosave-h5-edge-{}",
            uuid::Uuid::new_v4()
        ));
        let mut writer = Hdf5AutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("edge");

        // Stage 0: empty stage (no table rows, no field samples).
        state
            .begin_stage(
                &mut writer,
                "empty",
                AutosaveLayoutIR::Separate,
                AutosaveFormatIR::Hdf5,
                vec!["mx".into()],
                vec!["m".into()],
            )
            .unwrap();
        state.finish_stage(&mut writer).unwrap();

        // Stage 1: zero-width table and field datasets resized across multiple samples.
        state
            .begin_stage(
                &mut writer,
                "zero_width",
                AutosaveLayoutIR::Separate,
                AutosaveFormatIR::Hdf5,
                vec![],
                vec!["m".into()],
            )
            .unwrap();
        for step in 0..2 {
            state
                .append_table_row(
                    &mut writer,
                    StageSampleCoordinate::AcceptedStep { accepted_step: step },
                    &[],
                )
                .unwrap();
            state
                .append_field_sample(
                    &mut writer,
                    StageSampleCoordinate::AcceptedStep { accepted_step: step },
                    "m",
                    &[],
                )
                .unwrap();
        }
        state.finish_stage(&mut writer).unwrap();

        let file = File::open(root.join("edge.h5")).unwrap();
        let empty_manifest_bytes: Vec<u8> = file
            .dataset("stages/stage_0000_empty/manifest_json")
            .unwrap()
            .read_raw()
            .unwrap();
        let empty_manifest: StageManifest = serde_json::from_slice(&empty_manifest_bytes).unwrap();
        assert!(empty_manifest.complete);
        assert_eq!(empty_manifest.table_sample_count, 0);
        assert_eq!(empty_manifest.field_sample_count, 0);
        assert!(file.dataset("stages/stage_0000_empty/table").is_err());
        assert!(file
            .dataset("stages/stage_0000_empty/table_quantities_json")
            .is_err());
        assert!(file.group("stages/stage_0000_empty/fields").is_err());
        assert!(file.group("continuous").is_err());

        let zero_table = file.dataset("stages/stage_0001_zero_width/table").unwrap();
        assert!(zero_table.is_chunked());
        assert!(zero_table.is_resizable());
        assert_eq!(zero_table.shape(), [2, 0]);
        assert!(zero_table.read_raw::<f64>().unwrap().is_empty());

        let zero_field = file
            .dataset("stages/stage_0001_zero_width/fields/m")
            .unwrap();
        assert!(zero_field.is_chunked());
        assert!(zero_field.is_resizable());
        assert_eq!(zero_field.shape(), [2, 0]);
        assert!(zero_field.read_raw::<f64>().unwrap().is_empty());

        std::fs::remove_dir_all(root).unwrap();
    }
}
