use crate::autosave_storage::{
    update_artifact_manifest, AutosaveTargetWriter, ContinuousIndexEntry, StageManifest,
};
use fullmag_ir::AutosaveLayoutIR;
use hdf5::{Dataset, Extents, File, Group};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Maximum elements along axis 1 per HDF5 chunk (128 MiB of `f64`), keeping
/// each sample slab in one chunk for typical grids while staying far below
/// libhdf5's 4 GiB per-chunk limit on very large meshes.
const MAX_HDF5_CHUNK_WIDTH: usize = 16 * 1024 * 1024;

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
        let dataset = group
            .new_dataset::<f64>()
            .shape(Extents::simple((0, width)).resizable())
            .chunk((1, chunk_width))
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
    index: Vec<ContinuousIndexEntry>,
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
        self.current = Some(StreamingStage {
            manifest: manifest.clone(),
            file,
            stage_group,
            fields_group: None,
            table: None,
            fields: BTreeMap::new(),
            index: Vec::new(),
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
        Ok(())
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
            dataset.append_row(values, || {
                format!("HDF5 field '{quantity}' shape changed within a stage")
            })?;
            current.fields.insert(quantity.to_string(), dataset);
        }
        current.index.push(entry.clone());
        Ok(())
    }

    fn finish_stage(&mut self, manifest: &StageManifest) -> Result<(), String> {
        let current = self
            .current
            .take()
            .ok_or_else(|| "HDF5 autosave has no active stage".to_string())?;
        write_json_bytes(&current.stage_group, "manifest_json", manifest)?;
        if current.table.is_some() {
            write_json_bytes(
                &current.stage_group,
                "table_quantities_json",
                &manifest.table_quantities,
            )?;
        }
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
    fn current_mut(&mut self) -> Result<&mut StreamingStage, String> {
        self.current
            .as_mut()
            .ok_or_else(|| "HDF5 autosave has no active stage".to_string())
    }
}

fn require_group(file: &File, name: &str) -> Result<Group, String> {
    if file.link_exists(name) {
        file.group(name).map_err(|error| error.to_string())
    } else {
        file.create_group(name).map_err(|error| error.to_string())
    }
}

fn write_json_bytes(
    group: &Group,
    name: &str,
    value: &impl serde::Serialize,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    group
        .new_dataset_builder()
        .with_data(&bytes)
        .create(name)
        .map_err(|error| error.to_string())?;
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
