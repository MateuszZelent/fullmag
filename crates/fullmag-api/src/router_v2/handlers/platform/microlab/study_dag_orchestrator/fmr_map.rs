//! One ordered field axis, one immutable grid, one certified Relax per visit.
//! The pool owns shard files. A separate Zarr generation is published for each
//! attempt, so retrying one interval cannot corrupt the previous partial map.
use super::super::pools::{write_result_atomic, FmrBand, PoolOutputFile};
use super::*;
use serde_json::json;

const MAX_BAND_BYTES: usize = 16 * 1024 * 1024;
const MAX_CELLS: usize = 252 * MAX_POOL_TASKS;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Slot {
    row: usize,
    first: usize,
    count: usize,
    stage: String,
}

#[derive(Clone, Default, Debug)]
struct Row {
    handoff: Option<String>,
    equilibrium: Option<String>,
    bands: BTreeMap<usize, (String, Arc<FmrBand>)>,
}

pub(crate) struct FmrMap {
    pub(super) directory: String,
    fields: Vec<f64>,
    frequencies: Vec<f64>,
    slots: HashMap<String, Slot>,
    rows: Mutex<Vec<Row>>,
    registration: std::sync::OnceLock<fmr_journal::Registration>,
    finalized: std::sync::atomic::AtomicBool,
}

fn persist(dir: &Path, name: &str, data: &[u8]) -> Result<(), String> {
    write_result_atomic(dir, name, data).map_err(|e| format!("FMR map {name}: {e}"))
}

fn metadata(dir: &Path, value: Value) -> Result<(), String> {
    persist(
        dir,
        "zarr.json",
        &serde_json::to_vec(&value).map_err(|e| e.to_string())?,
    )
}

fn encode(values: &[f64]) -> Vec<u8> {
    values.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn digest(value: &str) -> bool {
    let hex = value.strip_prefix("sha256:").unwrap_or(value);
    hex.len() == 64 && hex.bytes().all(|c| c.is_ascii_hexdigit())
}

fn validate_passive_power(band: &FmrBand) -> Result<(), String> {
    if let Some(point) = band
        .points
        .iter()
        .find(|p| p.converged && p.absorbed_power_density < 0.0)
    {
        return Err(format!(
            "Negative absorbed power at passive FMR sample {}. Check the RF phase convention and solver tolerance.",
            point.frequency_index
        ));
    }
    Ok(())
}

impl FmrMap {
    pub(super) fn from_tasks(
        plan: &StudySweepDagPlanPreview,
        tasks: &[PoolTaskSpec],
    ) -> Result<Option<Arc<Self>>, ApiError> {
        if plan.fmr_frequency_bands.is_empty() {
            return Ok(None);
        }
        let count = plan.fmr_frequency_bands[0].total_count;
        let visits = if plan.pilot_only { 1 } else { plan.total_cases };
        if count == 0 || visits == 0 || visits.saturating_mul(count) > MAX_CELLS {
            return Err(sweep_invalid("FMR map exceeds the bounded pool grid."));
        }
        let mut fields = vec![f64::NAN; visits];
        let mut frequencies = vec![f64::NAN; count];
        let mut slots = HashMap::new();
        let mut occupied = vec![false; visits * count];
        let mut producers = vec![false; visits];
        for task in tasks {
            let p = task
                .parameters
                .as_ref()
                .ok_or_else(|| sweep_invalid("FMR parameters missing."))?;
            let row = p["case_index"]
                .as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .filter(|&i| i < visits)
                .ok_or_else(|| sweep_invalid("Invalid FMR visit."))?;
            let field = p["axis_values_si"]
                .as_object()
                .filter(|v| v.len() == 1)
                .and_then(|v| v.values().next())
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .ok_or_else(|| sweep_invalid("Expected a single finite FMR field coordinate."))?;
            if !fields[row].is_nan() && fields[row] != field {
                return Err(sweep_invalid("RF and Relax field coordinates differ."));
            }
            fields[row] = field;
            let (first, length) = match p["fmr_stage"].as_str() {
                Some("relax") if !producers[row] => {
                    producers[row] = true;
                    (0, 0)
                }
                Some("rf") => {
                    let first = p["frequency_band"]["start_index"]
                        .as_u64()
                        .and_then(|v| usize::try_from(v).ok())
                        .ok_or_else(|| sweep_invalid("FMR offset missing."))?;
                    let hz = p["fmr_frequencies_hz"]
                        .as_array()
                        .filter(|v| !v.is_empty())
                        .ok_or_else(|| sweep_invalid("FMR frequencies missing."))?;
                    if first.saturating_add(hz.len()) > count {
                        return Err(sweep_invalid("Invalid FMR extent."));
                    }
                    for (i, value) in hz.iter().enumerate() {
                        let j = first + i;
                        let f = value
                            .as_f64()
                            .filter(|&f| f.is_finite() && f > 0.0)
                            .ok_or_else(|| {
                                sweep_invalid("FMR frequency must be finite and positive.")
                            })?;
                        if occupied[row * count + j]
                            || (!frequencies[j].is_nan() && frequencies[j] != f)
                        {
                            return Err(sweep_invalid(
                                "Overlapping FMR bands or incompatible grids.",
                            ));
                        }
                        occupied[row * count + j] = true;
                        frequencies[j] = f;
                    }
                    (first, hz.len())
                }
                _ => {
                    return Err(sweep_invalid(
                        "Invalid FMR stage or repeated Relax producer.",
                    ))
                }
            };
            let stage = p["stage_id"]
                .as_str()
                .ok_or_else(|| sweep_invalid("Missing FMR stage id."))?;
            slots.insert(
                task.shard_id.clone(),
                Slot {
                    row,
                    first,
                    count: length,
                    stage: stage.into(),
                },
            );
        }
        if !occupied.iter().all(|v| *v) || !producers.iter().all(|v| *v) {
            return Err(sweep_invalid(
                "FMR graph does not cover the planned visits and frequencies.",
            ));
        }
        Ok(Some(Arc::new(Self {
            directory: format!("fmr-{}.zarr", Uuid::new_v4()),
            fields,
            frequencies,
            slots,
            rows: Mutex::new(vec![Row::default(); visits]),
            registration: Default::default(),
            finalized: std::sync::atomic::AtomicBool::new(false),
        })))
    }

    pub(super) fn for_retry(
        &self,
        selected: &HashSet<String>,
        request: &SubmitStudySweepDagRequest,
    ) -> Result<Arc<Self>, ApiError> {
        let limit = fmr_band_limit(request)?;
        let mut rows = self
            .rows
            .lock()
            .map_err(|_| sweep_registry_unavailable())?
            .clone();
        for id in selected {
            let slot = self
                .slots
                .get(id)
                .ok_or_else(|| sweep_invalid("Retry references an unknown FMR band."))?;
            // Splitting a stored band would change its identity and the
            // coverage of the checkpoint. Only bands being replayed need RAM.
            if slot.count > limit {
                return Err(sweep_invalid(format!(
                    "FMR retry needs {} points in one band, but this allocation allows {limit}. Increase memory or start a new sweep with smaller bands.",
                    slot.count
                )));
            }
            if slot.count == 0 {
                // A new seed invalidates the entire remainder of the branch.
                if self
                    .slots
                    .iter()
                    .any(|(key, next)| next.row >= slot.row && !selected.contains(key))
                {
                    return Err(sweep_invalid(
                        "Recomputing a Relax requires all dependent FMR visits.",
                    ));
                }
                rows[slot.row..].fill(Row::default());
            } else {
                rows[slot.row].bands.remove(&slot.first);
            }
        }
        // Only retained bands enter the next generation. A caller may replace
        // a rejected legacy band without losing the other verified visits.
        for row in &rows {
            for (_, band) in row.bands.values() {
                validate_passive_power(band).map_err(sweep_invalid)?;
            }
        }
        Ok(Arc::new(Self {
            directory: format!("fmr-{}.zarr", Uuid::new_v4()),
            fields: self.fields.clone(),
            frequencies: self.frequencies.clone(),
            slots: self.slots.clone(),
            rows: Mutex::new(rows),
            registration: Default::default(),
            finalized: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    pub(crate) fn prepare(&self, output_dir: &Path) -> Result<(), String> {
        let root = output_dir.join(&self.directory);
        fs::create_dir(&root).map_err(|e| format!("Cannot create FMR result: {e}"))?;
        metadata(
            &root,
            json!({"zarr_format":3,"node_type":"group","attributes":{
                "schema":"fullmag.fmr.map.v1","field_order":"visit","frequency_order":"authored",
                "mask":{"0":"missing","1":"verified","2":"unconverged"},
                "publication":"A row is committed by its matching manifest entry."
            }}),
        )?;
        let n = self.fields.len();
        let m = self.frequencies.len();
        for (name, unit, axis) in [
            ("field", "A/m", Some(&self.fields)),
            ("frequency", "Hz", Some(&self.frequencies)),
            ("absorbed_power_density", "W/m^3", None),
            ("susceptibility_re", "1", None),
            ("susceptibility_im", "1", None),
            ("relative_residual_l2_norm", "1", None),
            ("solver_relative_tolerance", "1", None),
            ("mask", "1", None),
        ] {
            let dir = root.join(name);
            let mask = name == "mask";
            let (shape, chunk, dims) = match axis {
                Some(values) => (json!([values.len()]), json!([values.len()]), json!([name])),
                None => (json!([n, m]), json!([1, m]), json!(["field", "frequency"])),
            };
            metadata(
                &dir,
                json!({"zarr_format":3,"node_type":"array","shape":shape,
                    "dimension_names":dims,"attributes":{"units":unit},
                    "data_type":if mask {"uint8"} else {"float64"},
                    "fill_value":if mask {json!(0)} else {json!("NaN")},
                    "chunk_grid":{"name":"regular","configuration":{"chunk_shape":chunk}},
                    "chunk_key_encoding":{"name":"default","configuration":{"separator":"/"}},
                    "codecs":[if mask {json!({"name":"bytes"})} else {json!({"name":"bytes","configuration":{"endian":"little"}})}]
                }),
            )?;
            if let Some(values) = axis {
                persist(&dir.join("c"), "0", &encode(values))?;
            }
        }
        let rows = self.rows.lock().map_err(|_| "FMR snapshot lock failed")?;
        for (index, row) in rows.iter().enumerate() {
            if row.handoff.is_some() {
                for (offset, (_, band)) in &row.bands {
                    Self::persist_band(&root, index, *offset, band)?;
                }
                self.publish_row(&root, index, row)?;
            }
        }
        Ok(())
    }

    fn persist_band(root: &Path, index: usize, first: usize, band: &FmrBand) -> Result<(), String> {
        let bytes = serde_json::to_vec(band).map_err(|e| e.to_string())?;
        persist(
            &root.join("provenance"),
            &format!("{index}-{first}.json"),
            &bytes,
        )
    }

    fn encode_row(
        &self, index: usize, row: &Row,
    ) -> Result<(BTreeMap<&'static str, Vec<u8>>, Vec<u8>), String> {
        let width = self.frequencies.len();
        let mut mask = vec![0_u8; width];
        let mut arrays = vec![vec![f64::NAN; width]; 5];
        let mut sources = Vec::new();
        for (&first, (sha, band)) in &row.bands {
            let stored_sha =
                sha256_hex(&serde_json::to_vec(band.as_ref()).map_err(|e| e.to_string())?);
            sources.push(
                json!({"first":first,"count":band.points.len(),"sha256":stored_sha,
                "shard_sha256":sha,
                "source_content_sha256":band.source_content_sha256,
                "run_id":band.run_id,"command_id":band.command_id,
                "generation_id":band.generation_id,"stage_id":band.stage_id,
                "resolved_execution":band.resolved_execution}),
            );
            for point in &band.points {
                let j = point.frequency_index;
                mask[j] = if point.converged { 1 } else { 2 };
                arrays[0][j] = point.absorbed_power_density;
                arrays[1][j] = point.susceptibility_re;
                arrays[2][j] = point.susceptibility_im;
                arrays[3][j] = point.relative_residual_l2_norm;
                arrays[4][j] = point.solver_relative_tolerance;
            }
        }
        let mut chunks = BTreeMap::new();
        for (&name, values) in [
            "absorbed_power_density",
            "susceptibility_re",
            "susceptibility_im",
            "relative_residual_l2_norm",
            "solver_relative_tolerance",
        ]
        .iter()
        .zip(&arrays)
        {
            chunks.insert(name, encode(values));
        }
        let complete = mask.iter().all(|&m| m == 1);
        chunks.insert("mask", mask);
        let hashes: BTreeMap<_, _> = chunks.iter()
            .map(|(name, data)| (*name, sha256_hex(data))).collect();
        let receipt = json!({"visit":index,"field_a_per_m":self.fields[index],
            "handoff_sha256":row.handoff,"equilibrium_sha256":row.equilibrium,
            "complete":complete,"bands":sources,"chunk_sha256":hashes});
        Ok((chunks, serde_json::to_vec(&receipt).map_err(|e| e.to_string())?))
    }

    fn publish_row(&self, root: &Path, index: usize, row: &Row) -> Result<(), String> {
        let (chunks, receipt) = self.encode_row(index, row)?;
        for (name, data) in chunks {
            persist(&root.join(format!("{name}/c/{index}")), "0", &data)?;
        }
        // The manifest is the commit marker for all six independently stored arrays.
        persist(&root.join("manifest"), &format!("{index}.json"), &receipt)
    }

    fn verify_chunks(&self, root: &Path) -> Result<(), ApiError> {
        let verify = |path: PathBuf, expected: &[u8]| -> Result<(), ApiError> {
            if path.ancestors().any(is_symlink)
                || read_nofollow_bounded(&path, expected.len())? != expected
            {
                return Err(sweep_invalid("FMR Zarr data differs from its committed checkpoint."));
            }
            Ok(())
        };
        verify(root.join("field/c/0"), &encode(&self.fields))?;
        verify(root.join("frequency/c/0"), &encode(&self.frequencies))?;
        let rows = self.rows.lock().map_err(|_| sweep_registry_unavailable())?;
        for (index, row) in rows.iter().enumerate() {
            if row.handoff.is_none() {
                continue;
            }
            let (chunks, receipt) = self.encode_row(index, row).map_err(sweep_invalid)?;
            verify(root.join(format!("manifest/{index}.json")), &receipt)?;
            for (name, data) in chunks {
                verify(root.join(format!("{name}/c/{index}/0")), &data)?;
            }
        }
        Ok(())
    }

    pub(crate) fn commit(
        &self,
        output_dir: &Path,
        shard_id: &str,
        outputs: &[PoolOutputFile],
    ) -> Result<(), String> {
        let slot = self.slots.get(shard_id).ok_or("Unknown FMR shard")?;
        let name = if slot.count == 0 {
            "m_final.json"
        } else {
            "fmr_band.json"
        };
        let file = find_carried_output_file(outputs, name)
            .filter(|f| f.path == name)
            .ok_or("FMR shard output missing")?;
        let path = shard_output_dir(output_dir, shard_id).join(name);
        if path.ancestors().skip(1).any(is_symlink) {
            return Err("Symlink in FMR result directory".into());
        }
        let limit = if slot.count == 0 {
            MAX_INPUT_FILE_BYTES
        } else {
            MAX_BAND_BYTES
        };
        let bytes =
            read_nofollow_bounded(&path, limit).map_err(|_| "Could not verify FMR shard output")?;
        let sha = sha256_hex(&bytes);
        if file.size != bytes.len() as u64 || file.sha256.as_deref() != Some(sha.as_str()) {
            return Err("FMR shard output length or digest mismatch".into());
        }
        let root = output_dir.join(&self.directory);
        let mut rows = self.rows.lock().map_err(|_| "FMR result lock failed")?;
        let row = &mut rows[slot.row];
        let mut next = row.clone();
        if slot.count == 0 {
            let wrapper: Value =
                serde_json::from_slice(&bytes).map_err(|_| "Invalid Relax transport")?;
            let pin = match (
                wrapper.get("content_sha256").and_then(Value::as_str),
                wrapper.get("payload_base64").and_then(Value::as_str),
            ) {
                (Some(pin), None)
                    if digest(pin)
                        && wrapper
                            .get("artifact_id")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.is_empty()) =>
                {
                    pin.trim_start_matches("sha256:").to_owned()
                }
                (None, Some(payload)) => sha256_hex(
                    &BASE64_STANDARD
                        .decode(payload)
                        .map_err(|_| "Invalid Relax envelope")?,
                ),
                _ => return Err("Missing or ambiguous Relax artifact binding".into()),
            };
            if let Some(previous) = &row.handoff {
                return if *previous == pin {
                    Ok(())
                } else {
                    Err("Conflicting Relax publication".into())
                };
            }
            next.handoff = Some(pin);
        } else {
            let band: FmrBand =
                serde_json::from_slice(&bytes).map_err(|e| format!("Invalid FMR band: {e}"))?;
            if band.schema_version != "fullmag.fmr.band.v1"
                || band.case_index != slot.row
                || band.stage_id != slot.stage
                || band.points.len() != slot.count
                || band.run_id.is_empty()
                || band.command_id.is_empty()
                || band.generation_id.is_empty()
                || !digest(&band.source_content_sha256)
                || !digest(&band.equilibrium_sha256)
                || row.bands.values().next().is_some_and(|(_, previous)| {
                    previous.resolved_execution.get("response_parameters")
                        != band.resolved_execution.get("response_parameters")
                })
                || row.handoff.as_deref() != Some(band.handoff_sha256.trim_start_matches("sha256:"))
                || row
                    .equilibrium
                    .as_ref()
                    .is_some_and(|id| id != &band.equilibrium_sha256)
            {
                return Err("FMR band does not match the visit, producer, response parameters or equilibrium".into());
            }
            validate_passive_power(&band)?;
            for (i, p) in band.points.iter().enumerate() {
                let j = slot.first + i;
                if p.frequency_index != j
                    || p.frequency_hz != self.frequencies[j]
                    || !p.physical_power_density
                    || !p.absorbed_power_density.is_finite()
                    || !p.susceptibility_re.is_finite()
                    || !p.susceptibility_im.is_finite()
                    || !p.relative_residual_l2_norm.is_finite()
                    || p.relative_residual_l2_norm < 0.0
                    || !p.solver_relative_tolerance.is_finite()
                    || p.solver_relative_tolerance <= 0.0
                    || (p.converged && p.relative_residual_l2_norm > p.solver_relative_tolerance)
                {
                    return Err(format!("Invalid or misplaced FMR sample {j}"));
                }
            }
            if let Some((old, _)) = row.bands.get(&slot.first) {
                return if *old == sha {
                    Ok(())
                } else {
                    Err("Conflicting FMR publication".into())
                };
            }
            Self::persist_band(&root, slot.row, slot.first, &band)?;
            next.equilibrium = Some(band.equilibrium_sha256.clone());
            next.bands.insert(slot.first, (sha, Arc::new(band)));
        }
        self.publish_row(&root, slot.row, &next)?;
        *row = next;
        Ok(())
    }

    pub(super) fn set_registration(
        &self,
        path: Option<&Path>,
        req: &SubmitStudySweepDagRequest,
        plan: &StudySweepDagPlanPreview,
        pool: &CreatePoolRequest,
    ) -> Result<(), ApiError> {
        if let Some(path) = path {
            let item = fmr_journal::registration(path, req, plan, pool)?;
            self.registration
                .set(item)
                .map_err(|_| sweep_registry_unavailable())?;
        }
        Ok(())
    }

    pub(crate) fn begin_admission(
        &self,
        owner: i64,
        pool_id: &str,
    ) -> Result<Option<fmr_journal::Admission>, ApiError> {
        self.registration
            .get()
            .map(|registration| registration.begin_admission(owner, pool_id))
            .transpose()
    }

    pub(crate) fn finish(&self, detail: &MicroLabPoolDetail) -> Result<(), ApiError> {
        if let Some(registration) = self.registration.get() {
            registration.finish(detail, &self.snapshot()?)?;
        }
        self.finalized.store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    pub(crate) fn is_finalized(&self) -> bool {
        self.finalized.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn sync_confirmed_releases(&self, detail: &MicroLabPoolDetail) -> Result<(), ApiError> {
        if let Some(registration) = self.registration.get() {
            registration.sync_confirmed_releases(detail)?;
        }
        Ok(())
    }

    // Only the compact index goes to the application journal. The data remains
    // in the Zarr generation, with digests bound to the committed index.
    pub(super) fn snapshot(&self) -> Result<Vec<u8>, ApiError> {
        let rows = self.rows.lock().map_err(|_| sweep_registry_unavailable())?;
        let mut saved = Vec::with_capacity(rows.len());
        for row in rows.iter() {
            let mut bands = BTreeMap::new();
            for (&first, (source, band)) in &row.bands {
                let bytes =
                    serde_json::to_vec(band.as_ref()).map_err(|_| sweep_registry_unavailable())?;
                bands.insert(first, (source.clone(), sha256_hex(&bytes)));
            }
            saved.push((row.handoff.clone(), row.equilibrium.clone(), bands));
        }
        serde_json::to_vec(&(
            &self.directory,
            &self.fields,
            &self.frequencies,
            &self.slots,
            saved,
        ))
        .map_err(|_| sweep_registry_unavailable())
    }

    // Older versions could publish a converged point with negative power.
    // Write a consistent checkpoint, including all chunk and manifest hashes.
    #[cfg(test)]
    pub(super) fn seed_legacy_band(&self, band: FmrBand) {
        let first = band.points[0].frequency_index;
        let digest = sha256_hex(&serde_json::to_vec(&band).unwrap());
        let mut rows = self.rows.lock().unwrap();
        let row = &mut rows[band.case_index];
        row.equilibrium = Some(band.equilibrium_sha256.clone());
        row.bands.insert(first, (digest, Arc::new(band)));
    }

    pub(super) fn recover(output: &Path, snapshot: &[u8]) -> Result<Arc<Self>, ApiError> {
        type StoredRow = (
            Option<String>,
            Option<String>,
            BTreeMap<usize, (String, String)>,
        );
        type Index = (
            String,
            Vec<f64>,
            Vec<f64>,
            HashMap<String, Slot>,
            Vec<StoredRow>,
        );
        let (directory, fields, frequencies, slots, saved): Index =
            serde_json::from_slice(snapshot).map_err(|_| sweep_registry_unavailable())?;
        if Path::new(&directory).file_name().and_then(|s| s.to_str()) != Some(directory.as_str())
            || !directory.starts_with("fmr-")
            || !directory.ends_with(".zarr")
            || fields.len() != saved.len()
            || fields.len().saturating_mul(frequencies.len()) > MAX_CELLS
        {
            return Err(sweep_registry_unavailable());
        }
        let root = output.join(&directory).join("provenance");
        if root.ancestors().any(is_symlink) {
            return Err(sweep_registry_unavailable());
        }
        let mut rows = Vec::with_capacity(fields.len());
        for (index, (handoff, equilibrium, saved_bands)) in saved.into_iter().enumerate() {
            let mut bands = BTreeMap::new();
            for (first, (source, stored)) in saved_bands {
                let path = root.join(format!("{index}-{first}.json"));
                let bytes = read_nofollow_bounded(&path, MAX_BAND_BYTES)?;
                if sha256_hex(&bytes) != stored {
                    return Err(sweep_invalid(
                        "The saved FMR band no longer matches its checkpoint.",
                    ));
                }
                let band: FmrBand =
                    serde_json::from_slice(&bytes).map_err(|_| sweep_registry_unavailable())?;
                if band.case_index != index
                    || band.points.iter().enumerate().any(|(i, point)| {
                        point.frequency_index != first.saturating_add(i)
                            || frequencies.get(point.frequency_index) != Some(&point.frequency_hz)
                    })
                {
                    return Err(sweep_registry_unavailable());
                }
                bands.insert(first, (source, Arc::new(band)));
            }
            rows.push(Row {
                handoff,
                equilibrium,
                bands,
            });
        }
        let recovered = Arc::new(Self {
            directory,
            fields,
            frequencies,
            slots,
            rows: Mutex::new(rows),
            registration: Default::default(),
            finalized: std::sync::atomic::AtomicBool::new(true),
        });
        recovered.verify_chunks(&output.join(&recovered.directory))?;
        Ok(recovered)
    }

    pub(super) fn binary(&self) -> Result<Vec<u8>, ApiError> {
        let rows = self.rows.lock().map_err(|_| sweep_registry_unavailable())?;
        let width = self.frequencies.len();
        let mut values = vec![f64::NAN; rows.len() * width];
        let mut mask = vec![0u8; values.len()];
        for (i, row) in rows.iter().enumerate() {
            for (_, band) in row.bands.values() {
                validate_passive_power(band).map_err(sweep_invalid)?;
                for p in &band.points {
                    let j = width * i + p.frequency_index;
                    if p.converged {
                        values[j] = p.absorbed_power_density;
                    }
                    mask[j] = if p.converged { 1 } else { 2 };
                }
            }
        }
        let mut result = b"FMFMR001".to_vec();
        result.extend((rows.len() as u32).to_le_bytes());
        result.extend((width as u32).to_le_bytes());
        result.extend(encode(&self.fields));
        result.extend(encode(&self.frequencies));
        result.extend(encode(&values));
        result.extend(mask);
        Ok(result)
    }
}
