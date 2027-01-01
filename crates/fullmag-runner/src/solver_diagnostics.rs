//! Write accepted steps in the existing artifact thread. Keep each file private
//! until the runner has drained the queue and validated the artifact producer.

use crate::artifacts::SOLVER_DIAGNOSTIC_TRACE_ARTIFACT;
#[cfg(feature = "fem-native")]
use crate::script_recovery::{TraceDigest, TracePrefix, TRACE};
use crate::types::StepStats;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Private directories for in-progress solver diagnostics.
pub const SOLVER_STAGING_PREFIX: &str = ".fullmag-solver-";
pub(crate) const SOLVER_TRACE_SCHEMA: &str = "LLG-TD-ACCEPTED-TRACE-V1";

#[derive(Debug)]
pub(crate) struct PendingSolverTrace {
    directory: TempDir,
    trace: PathBuf,
    pub step_count: usize,
    pub attempt_count: usize,
    pub rhs_evals: u64,
}

impl PendingSolverTrace {
    pub(crate) fn publish(&self, output_dir: &Path) -> io::Result<()> {
        let staged = self.directory.path();
        let trace = output_dir.join(SOLVER_DIAGNOSTIC_TRACE_ARTIFACT);
        fs::create_dir_all(trace.parent().expect("solver trace has a parent"))?;
        fs::rename(
            staged.join("steps.part"),
            output_dir.join("solver_steps.csv"),
        )?;
        fs::rename(
            staged.join("attempts.part"),
            output_dir.join("solver_attempts.csv"),
        )?;
        fs::rename(&self.trace, trace)
    }
}

struct TraceFile {
    file: File,
    #[cfg(feature = "fem-native")]
    digest: Option<TraceDigest>,
}

impl Write for TraceFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.file.write(bytes)?;
        #[cfg(feature = "fem-native")]
        if let Some(digest) = self.digest.as_mut() {
            digest.update(&bytes[..count]);
        }
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

pub(crate) struct SolverTraceWriter {
    json: BufWriter<TraceFile>,
    csv: SolverCsvWriter,
    pending: PendingSolverTrace,
}

impl SolverTraceWriter {
    pub(crate) fn new(output_dir: &Path) -> io::Result<Self> {
        let directory = Self::directory(output_dir)?;
        let path = directory.path().join("trace.part");
        let file = TraceFile {
            file: File::create_new(&path)?,
            #[cfg(feature = "fem-native")]
            digest: None,
        };
        Self::open(directory, path, file)
    }

    fn directory(output_dir: &Path) -> io::Result<TempDir> {
        tempfile::Builder::new()
            .prefix(SOLVER_STAGING_PREFIX)
            .tempdir_in(output_dir)
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn for_script(output_dir: &Path, control: &Path) -> io::Result<Self> {
        let directory = Self::directory(output_dir)?;
        let path = control.join(TRACE);
        let digest = TraceDigest::new(control, output_dir).map_err(io::Error::other)?;
        // A crash can remove the temporary CSVs. The solver rows must survive it.
        let file = TraceFile {
            file: File::create_new(&path)?,
            digest: Some(digest),
        };
        Self::open(directory, path, file)
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn checkpoint(&mut self) -> io::Result<TracePrefix> {
        self.json.flush()?;
        let file = self.json.get_ref();
        file.file.sync_all()?;
        Ok(file
            .digest
            .as_ref()
            .ok_or_else(|| io::Error::other("no script solver trace"))?
            .prefix())
    }

    fn open(directory: TempDir, trace: PathBuf, file: TraceFile) -> io::Result<Self> {
        let mut json = BufWriter::new(file);
        write!(
            json,
            "{{\"schema_version\":\"{SOLVER_TRACE_SCHEMA}\",\"steps\":["
        )?;
        let csv = SolverCsvWriter::new(
            &directory.path().join("steps.part"),
            &directory.path().join("attempts.part"),
        )?;
        Ok(Self {
            json,
            csv,
            pending: PendingSolverTrace {
                directory,
                trace,
                step_count: 0,
                attempt_count: 0,
                rhs_evals: 0,
            },
        })
    }

    pub(crate) fn append(&mut self, step: &StepStats) -> io::Result<()> {
        if self.pending.step_count != 0 {
            self.json.write_all(b",")?;
        }
        serde_json::to_writer(&mut self.json, step)?;
        self.csv.append(step)?;
        self.pending.step_count += 1;
        self.pending.attempt_count += step.solver_attempts.len();
        self.pending.rhs_evals += u64::from(step.rhs_evals);
        Ok(())
    }

    pub(crate) fn finish(mut self) -> io::Result<Option<PendingSolverTrace>> {
        if self.pending.step_count == 0 {
            return Ok(None);
        }
        self.json.write_all(b"]}")?;
        self.json.flush()?;
        self.csv.flush()?;
        Ok(Some(self.pending))
    }
}

fn fem_state_representation_name(
    value: fullmag_quantities::FemStateRepresentation,
) -> &'static str {
    match value {
        fullmag_quantities::FemStateRepresentation::LocalNodeAos => "local_node_aos",
    }
}

fn fem_material_field_location_name(
    value: fullmag_quantities::FemMaterialFieldLocation,
) -> &'static str {
    match value {
        fullmag_quantities::FemMaterialFieldLocation::Scalar => "scalar",
        fullmag_quantities::FemMaterialFieldLocation::NodalP1 => "nodal_p1",
        fullmag_quantities::FemMaterialFieldLocation::ElementDg0 => "element_dg0",
    }
}

pub(super) struct SolverCsvWriter {
    attempts: BufWriter<File>,
    accepted: BufWriter<File>,
    previous_step: Option<u64>,
}

impl SolverCsvWriter {
    pub(super) fn new(steps_path: &Path, attempts_path: &Path) -> io::Result<Self> {
        let mut attempts = BufWriter::new(File::create(attempts_path)?);
        let mut accepted = BufWriter::new(File::create(steps_path)?);
        writeln!(attempts, "attempt,target_step,t_s,dt_attempt_s,eta,max_norm_defect,max_spin_rotation_rad,decision,reason,dt_next_s,demag_solves,demag_iterations,demag_residual,rhs_evals,estimator_order,adaptive_controller_policy_version,error_norm_type,active_node_count,active_measure,normalization_denominator,max_scaled_error,weighted_rms_error")?;
        writeln!(accepted, "step,t_s,dt_s,error_estimate,max_error,dt_suggested_s,rejected_attempts,rhs_evals,demag_solves,demag_iterations,demag_residual,e_exchange_j,e_demag_j,e_zeeman_j,e_drive_j,e_anisotropy_j,e_dmi_j,e_total_j,max_rhs_per_s,max_torque_apm,accepted_energy_proof_available,accepted_energy_delta_j,accepted_energy_roundoff_bound_j,accepted_energy_delta_upper_j,armijo_increment_rhs_j,wall_time_ns,accepted,fem_representation_schema_version,fem_state_space,fem_ms_location,fem_a_location,fem_local_node_count,fem_true_node_count,fem_periodic_map_revision,fem_representation_copy_count,fem_gather_scatter_bytes,fem_invalid_space_assertion_count,fem_hot_loop_representation_copy_count,fem_hot_loop_gather_scatter_bytes")?;
        Ok(Self {
            attempts,
            accepted,
            previous_step: None,
        })
    }

    pub(super) fn append(&mut self, step: &StepStats) -> io::Result<()> {
        let attempts = &mut self.attempts;
        for record in &step.solver_attempts {
            writeln!(
                attempts,
                "{},{},{:.17e},{:.17e},{:.17e},{},{},{},{},{:.17e},{},{},{:.17e},{},{},{},{},{},{},{},{},{}",
                record.attempt,
                record.target_step,
                record.time,
                record.dt_attempt,
                record.eta,
                record
                    .max_norm_defect
                    .map(|value| format!("{value:.17e}"))
                    .unwrap_or_default(),
                record
                    .max_spin_rotation
                    .map(|value| format!("{value:.17e}"))
                    .unwrap_or_default(),
                record.decision,
                record.reason,
                record.dt_next,
                record.demag_solves,
                record.demag_iterations,
                record.demag_residual,
                record.rhs_evals,
                record.estimator_order,
                record
                    .adaptive_controller_policy_version
                    .as_deref()
                    .unwrap_or_default(),
                record.error_norm_type.as_deref().unwrap_or_default(),
                record
                    .active_node_count
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                record
                    .active_measure
                    .map(|value| format!("{value:.17e}"))
                    .unwrap_or_default(),
                record
                    .normalization_denominator
                    .map(|value| format!("{value:.17e}"))
                    .unwrap_or_default(),
                record
                    .max_scaled_error
                    .map(|value| format!("{value:.17e}"))
                    .unwrap_or_default(),
                record
                    .weighted_rms_error
                    .map(|value| format!("{value:.17e}"))
                    .unwrap_or_default(),
            )?;
        }
        let accepted = &mut self.accepted;
        let accepted_step = self
            .previous_step
            .map(|previous| step.step > previous)
            .unwrap_or(step.step > 0);
        self.previous_step = Some(step.step);
        let representation = step.fem_representation_receipt.as_ref();
        writeln!(
            accepted,
            "{},{:.17e},{:.17e},{},{},{},{},{},{},{},{:.17e},{:.17e},{:.17e},{:.17e},{:.17e},{:.17e},{:.17e},{:.17e},{:.17e},{:.17e},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            step.step,
            step.time,
            step.dt,
            step.error_estimate.map(|value| format!("{value:.17e}")).unwrap_or_default(),
            step.max_error.map(|value| format!("{value:.17e}")).unwrap_or_default(),
            step.dt_suggested.map(|value| format!("{value:.17e}")).unwrap_or_default(),
            step.rejected_attempts,
            step.rhs_evals,
            step.demag_solves,
            step.poisson_iterations,
            step.poisson_final_residual,
            step.e_ex,
            step.e_demag,
            step.e_ext,
            step.e_drive,
            step.e_ani,
            step.e_dmi,
            step.e_total,
            step.max_rhs_norm_per_s.max(step.max_dm_dt),
            step.max_torque_Apm,
            step.accepted_energy_proof_available,
            step.accepted_energy_delta_j.map(|value| format!("{value:.17e}")).unwrap_or_default(),
            step.accepted_energy_roundoff_bound_j.map(|value| format!("{value:.17e}")).unwrap_or_default(),
            step.accepted_energy_delta_upper_j.map(|value| format!("{value:.17e}")).unwrap_or_default(),
            step.armijo_increment_rhs_j.map(|value| format!("{value:.17e}")).unwrap_or_default(),
            step.wall_time_ns,
            accepted_step,
            representation.map(|receipt| receipt.schema_version.to_string()).unwrap_or_default(),
            representation.map(|receipt| fem_state_representation_name(receipt.state_space)).unwrap_or_default(),
            representation.map(|receipt| fem_material_field_location_name(receipt.ms_location)).unwrap_or_default(),
            representation.map(|receipt| fem_material_field_location_name(receipt.a_location)).unwrap_or_default(),
            representation.map(|receipt| receipt.local_node_count.to_string()).unwrap_or_default(),
            representation.map(|receipt| receipt.true_node_count.to_string()).unwrap_or_default(),
            representation.map(|receipt| receipt.periodic_map_revision.to_string()).unwrap_or_default(),
            representation.map(|receipt| receipt.representation_copy_count.to_string()).unwrap_or_default(),
            representation.map(|receipt| receipt.gather_scatter_bytes.to_string()).unwrap_or_default(),
            representation.map(|receipt| receipt.invalid_space_assertion_count.to_string()).unwrap_or_default(),
            representation.map(|receipt| receipt.hot_loop_representation_copy_count.to_string()).unwrap_or_default(),
            representation.map(|receipt| receipt.hot_loop_gather_scatter_bytes.to_string()).unwrap_or_default(),
        )?;
        Ok(())
    }

    pub(super) fn flush(&mut self) -> io::Result<()> {
        self.attempts.flush()?;
        self.accepted.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_partial_or_unpublished_traces_keeps_existing_files() {
        let root = tempfile::tempdir().unwrap();
        let trace = root.path().join(SOLVER_DIAGNOSTIC_TRACE_ARTIFACT);
        fs::create_dir_all(trace.parent().unwrap()).unwrap();
        let steps = root.path().join("solver_steps.csv");
        let attempts = root.path().join("solver_attempts.csv");
        for path in [&trace, &steps, &attempts] {
            fs::write(path, b"existing").unwrap();
        }
        for drain in [false, true] {
            let mut writer = SolverTraceWriter::new(root.path()).unwrap();
            writer.append(&StepStats::default()).unwrap();
            if drain {
                drop(writer.finish().unwrap());
            } else {
                drop(writer);
            }
            for path in [&trace, &steps, &attempts] {
                assert_eq!(fs::read(path).unwrap(), b"existing");
            }
            assert_eq!(fs::read_dir(root.path()).unwrap().count(), 3);
        }
    }
}
