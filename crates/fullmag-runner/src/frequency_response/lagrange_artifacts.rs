//! CPU Lagrange P2 response writer. Stream fields one frequency at a time.
//! Only the compact point metadata and diagnostics survive to publication.
use crate::autosave_zarr::write_json_atomic;
use crate::eigen::FrequencyDomainArtifactIdentity;
use crate::mtj_sweeps::{write_zarr_f64_nd, write_zarr_group};
use crate::native_fem::lagrange_p2::Solution;
use crate::types::RunError;
use fullmag_ir::FemFrequencyResponsePlanIR;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

const STORE: &str = "response/field_payloads.zarr";
const MANIFEST: &str = "frequency_domain/manifest.v1.json";
const SWEEP1: &str = "response/magnetic_response_sweep.v1.json";
const SWEEP2: &str = "response/magnetic_response_sweep.v2.json";
const PROGRESS: &str = "response/progress.v1.json";
const DIAG: &str = "response/diagnostics/solver.v1.json";
const METHOD: &str = "lagrange_direct_fp32";
const REDUCTION: &str = "lagrange_p2_volume_quadrature";
const MU0: f64 = 4.0e-7 * std::f64::consts::PI;

fn error(reason: impl std::fmt::Display) -> RunError {
    RunError { message: format!("Lagrange P2 RF output: {reason}") }
}

fn save(dir: &Path, name: &str, data: &Value) -> Result<(), RunError> {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(error)?;
    }
    write_json_atomic(&path, data).map_err(error)
}

// Match Space::project in backends/fem/cpu/lagrange_p2/operators.cpp,
// including its tie-breaking rule for the least aligned Cartesian axis.
fn frame(m: [f64; 3]) -> Result<[[f64; 3]; 2], RunError> {
    let mut axis = 0;
    for i in 1..3 {
        if m[i].abs() < m[axis].abs() {
            axis = i;
        }
    }
    let mut t = m.map(|v| -m[axis] * v);
    t[axis] += 1.0;
    let e1 = super::normalize3(t).ok_or_else(|| error("invalid magnetic tangent frame"))?;
    Ok([e1, super::cross3(m, e1)])
}

fn projection(dm: [[f64; 2]; 3], direction: [f64; 3]) -> [f64; 2] {
    [0, 1].map(|i| super::dot3(dm.map(|pair| pair[i]), direction))
}

struct PointPaths {
    group: String,
    xyz: String,
    tangent: String,
    compat: String,
    point: String,
}

impl PointPaths {
    fn new(index: usize) -> Self {
        let group = format!("{STORE}/frequency_{index:04}");
        Self {
            xyz: format!("{group}/vector_xyz_complex"),
            tangent: format!("{group}/vector_tangent_complex"),
            compat: format!("response/field_payloads/frequency_{index:04}"),
            point: format!("response/frequency_points/frequency_{index:04}.json"),
            group,
        }
    }
}

fn fields(
    dir: &Path,
    paths: &PointPaths,
    index: usize,
    solution: &Solution,
    indices: &[u64],
    hz: f64,
) -> Result<(f64, f64), RunError> {
    let n = indices.len();
    let mut xyz = Vec::with_capacity(n * 6);
    let mut tangent = Vec::with_capacity(n * 4);
    let (mut amplitude, mut phase) = (0.0, 0.0);
    for &node in indices {
        let i = usize::try_from(node).map_err(error)?;
        let dm = *solution.dm.get(i).ok_or_else(|| error("invalid magnetic node index"))?;
        if !dm.iter().flatten().all(|v| v.is_finite()) {
            return Err(error("non-finite Cartesian response"));
        }
        xyz.extend(dm.into_iter().flatten());
        for axis in frame(solution.m[i])? {
            let pair = projection(dm, axis);
            let norm = pair[0].hypot(pair[1]);
            if !norm.is_finite() {
                return Err(error("non-finite tangent response"));
            }
            if norm > amplitude {
                amplitude = norm;
                phase = pair[1].atan2(pair[0]);
            }
            tangent.extend(pair);
        }
    }
    write_zarr_group(&dir.join(&paths.group), Some(&json!({"frequency_index": index, "frequency_hz": hz})))?;
    fs::create_dir_all(dir.join(&paths.compat)).map_err(error)?;
    for (name, data, basis, kind, components, binary) in [
        (&paths.xyz, xyz, "global_xyz", "complex_spatial_vector", &["x", "y", "z"][..], "vector_xyz.bin"),
        (&paths.tangent, tangent, "local_tangent_frame", "complex_tangent_vector", &["tangent_e1", "tangent_e2"][..], "vector.bin"),
    ] {
        let path = dir.join(name);
        write_zarr_f64_nd(&path, &[n, components.len(), 2], &data, Some(&json!({
            "quantity_id": "delta_m", "unit": "1", "value_kind": kind,
            "component_basis": basis, "axes": ["spatial_sample", "component", "complex"],
            "component_order": components, "complex_order": ["real", "imag"],
            "storage_layout": "aos_component_complex_pairs", "p2_formulation": "lagrange_consistent",
            "node_indexing": "magnetic_node_indices"
        })))?;
        fs::copy(path.join("0.0.0"), dir.join(&paths.compat).join(binary)).map_err(error)?;
    }
    Ok((amplitude, phase))
}

pub(super) struct Sweep {
    dir: PathBuf,
    identity: Option<FrequencyDomainArtifactIdentity>,
    descriptor: super::FrequencyResponseInputDescriptor,
    frequencies: Vec<f64>,
    drive: [f64; 3],
    ms: f64,
    rtol: f64,
    points: Vec<Value>,
    reports: Vec<Value>,
}

impl Sweep {
    pub(super) fn new(
        plan: &FemFrequencyResponsePlanIR,
        identity: Option<&FrequencyDomainArtifactIdentity>,
        dir: &Path,
    ) -> Result<Self, RunError> {
        if let Some(id) = identity {
            id.validate().map_err(error)?;
        }
        let frequencies = &plan.frequencies_hz.values_hz;
        let drive = plan.excitation.field_au_per_m;
        let norm2 = super::dot3(drive, drive);
        let ms = plan.material.saturation_magnetisation;
        let rtol = plan.solver_policy.as_ref().and_then(|p| p.rtol).unwrap_or(1e-9);
        if !plan.is_lagrange_consistent() || !super::frequency_response_equilibrium_verified(plan)
            || frequencies.is_empty() || frequencies.iter().any(|hz| !hz.is_finite() || *hz <= 0.0)
            || plan.excitation.spatial_profile.is_some() || plan.excitation.phase_rad != 0.0
            || !norm2.is_finite() || norm2 <= 0.0 || !ms.is_finite() || ms <= 0.0
            || !rtol.is_finite() || rtol <= 0.0
        {
            return Err(error("expected a verified Lagrange equilibrium, positive frequencies and uniform real drive"));
        }
        let descriptor = super::frequency_response_input_descriptor(plan)?;
        // The input preflight may already exist. Never mix a new partial
        // sweep with an older run's completed metadata or field payloads.
        for path in [MANIFEST, SWEEP1, SWEEP2, PROGRESS, DIAG, "response/frequency_points", "response/field_payloads"] {
            if dir.join(path).try_exists().map_err(error)? {
                return Err(error(format!("response output already exists: {path}")));
            }
        }
        fs::create_dir_all(dir.join("response")).map_err(error)?;
        fs::create_dir(dir.join(STORE)).map_err(error)?;
        write_zarr_group(&dir.join(STORE), Some(&json!({
            "fullmag_kind": "frequency_domain_response_field_store", "schema_version": 1,
            "quantity_ids": ["dynamic_response"], "complex_order": ["real", "imag"],
            "axes": ["frequency", "spatial_sample", "component", "complex"],
            "component_order": ["x", "y", "z"], "storage_layout": "aos_xyz_complex_pairs",
            "compatibility_binary_exports": true
        })))?;
        super::write_initial_frequency_response_progress_artifact(
            dir, frequencies, None,
            super::FrequencyResponseProgressMetadata { solver_method: Some(METHOD), ..Default::default() },
        ).map_err(error)?;
        Ok(Self {
            dir: dir.to_owned(), identity: identity.cloned(), descriptor,
            frequencies: frequencies.clone(), drive, ms, rtol,
            points: Vec::with_capacity(frequencies.len()), reports: Vec::with_capacity(frequencies.len()),
        })
    }

    pub(super) fn write_point(
        &mut self,
        plan: &FemFrequencyResponsePlanIR,
        dir: &Path,
        index: usize,
        solution: &Solution,
    ) -> Result<(), RunError> {
        let hz = *self.frequencies.get(index).ok_or_else(|| error("unexpected frequency index"))?;
        if self.dir.as_path() != dir || index != self.points.len() || plan.frequencies_hz.values_hz != self.frequencies
            || solution.report["frequency_hz"].as_f64() != Some(hz)
            || plan.excitation.field_au_per_m != self.drive || plan.material.saturation_magnetisation != self.ms
        {
            return Err(error(format!("frequency {index} does not match the ordered sweep or equilibrium")));
        }
        let descriptor = &self.descriptor;
        let n = descriptor.magnetic_node_indices.len();
        let paths = PointPaths::new(index);
        let drive = self.drive;
        let ms = self.ms;
        let norm2 = super::dot3(drive, drive);
        let d = &solution.stats;
        let rtol = solution.report["rf_rtol"].as_f64().ok_or_else(|| error("missing RF tolerance"))?;
        let absolute = d.rf_residual * d.rf_rhs_norm;
        if d.active_nodes != descriptor.native_node_count || n == 0
            || solution.dm.len() as u64 != descriptor.full_node_count || solution.m.len() != solution.dm.len()
            || rtol != self.rtol || !absolute.is_finite() || d.rf_rhs_norm <= 0.0
            || d.rf_residual < 0.0 || d.rf_residual > rtol || !d.volume_m3.is_finite() || d.volume_m3 <= 0.0
            || !d.mean_dm.iter().flatten().all(|v| v.is_finite())
        {
            return Err(error("invalid magnetic supports, residual, or volume average"));
        }

        // The native quadrature integrates the signed Lagrange shape functions.
        // The applied field is uniform and real; q denotes dimensionless delta m.
        let omega = std::f64::consts::TAU * hz;
        let projected = projection(d.mean_dm, drive);
        let chi = projected.map(|v| ms * v / norm2);
        let power = -0.5 * MU0 * omega * ms * projected[1];
        if !chi.iter().all(|v| v.is_finite()) || !power.is_finite() {
            return Err(error("non-finite drive-projected susceptibility or power density"));
        }
        let (amplitude, phase) = fields(dir, &paths, index, solution, &descriptor.magnetic_node_indices, hz)?;
        let xyz = format!("{}/0.0.0", paths.xyz);
        let tangent = format!("{}/0.0.0", paths.tangent);
        let mut point = json!({
            "schema_version": "frequency_response_point.v1", "frequency_index": index,
            "frequency_hz": hz, "angular_frequency_rad_per_s": omega,
            "frequency_point_artifact_path": paths.point, "response_field_payload_path": xyz,
            "response_tangent_field_payload_path": tangent, "field_payload_path": xyz,
            "tangent_field_payload_path": tangent, "storage_format": "zarr", "zarr_store_path": STORE,
            "zarr_array_path": paths.xyz, "zarr_chunk_path": xyz, "zarr_dtype": "<f8",
            "zarr_shape": [n, 3, 2], "zarr_chunk_shape": [n, 3, 2],
            "compatibility_binary_payload_path": format!("{}/vector_xyz.bin", paths.compat),
            "component_basis": "global_xyz", "component_count": 3, "value_kind": "complex_spatial_vector",
            "requested_solver_method": METHOD, "resolved_solver_method": METHOD, "converged": true,
            "relative_residual_l2_norm": d.rf_residual, "residual_l2_norm": absolute,
            "response_amplitude": amplitude, "response_phase": phase, "mean_dm": d.mean_dm,
            "susceptibility_tensor": [chi], "absorbed_power_density": power
        });
        point["susceptibility_tensor_provenance"] = json!({
            "kind": "drive_projected_si_susceptibility", "basis": "applied_field_a_per_m",
            "component_pair_count": 1, "full_tensor": false, "ms_source": "uniform",
            "response_quantity": "delta_M_over_h_drive", "response_units": "dimensionless",
            "dimensionless_si_susceptibility": true, "requires_ms_for_chi_si": false,
            "ms_factor_applied": true, "volume_weighted": true, "spatial_reduction": REDUCTION,
            "normalization": "sum(w*Ms*dot(q,conj(h)))/sum(w*dot(h,conj(h)))"
        });
        point["absorbed_power_density_provenance"] = json!({
            "kind": "volume_averaged_absorbed_power_density", "basis": "applied_field_a_per_m",
            "absolute_value_applied": false, "full_power_density": true, "ms_source": "uniform",
            "mu0_ms_factor_applied": true, "physical_power_density": true, "requires_mu0_ms_factor": false,
            "spatial_reduction": REDUCTION, "units": "W/m^3", "volume_weighted": true,
            "normalization": "-0.5*mu0*omega*imag(sum(w*Ms*dot(q,conj(h))))/sum(w)"
        });
        save(dir, &paths.point, &point)?;
        let mut report = solution.report.clone();
        report["frequency_index"] = json!(index);
        report["relative_residual_l2_norm"] = json!(d.rf_residual);
        report["residual_l2_norm"] = json!(absolute);
        self.points.push(point);
        self.reports.push(report);
        self.save_progress(false)
    }

    fn save_progress(&self, complete: bool) -> Result<(), RunError> {
        let last = self.reports.last().ok_or_else(|| error("missing solver diagnostics"))?;
        let count = self.points.len();
        save(&self.dir, PROGRESS, &json!({
            "schema_version": "frequency_domain_sweep_progress.v1",
            "status": if complete { "ready" } else { "running" },
            "state": if complete { "completed" } else { "running" },
            "complete": complete, "total_frequency_points": self.frequencies.len(),
            "completed_frequency_points": count, "current_frequency_hz": last["frequency_hz"],
            "native_frequency_index": last["frequency_index"], "native_iteration_count": last["refinements"],
            "native_relative_residual_l2_norm": last["relative_residual_l2_norm"],
            "native_residual_l2_norm": last["residual_l2_norm"],
            "native_converged": true, "written_frequency_point_artifacts": count, "solver_method": METHOD,
            "partial_artifacts_available": !complete
        }))
    }

    pub(super) fn finish(&self, dir: &Path) -> Result<(), RunError> {
        let count = self.frequencies.len();
        if self.dir.as_path() != dir || count == 0 || count != self.points.len() || count != self.reports.len() {
            return Err(error("cannot publish an incomplete frequency sweep"));
        }
        let paths: Vec<_> = self.points.iter().map(|p| &p["frequency_point_artifact_path"]).collect();
        let payloads: Vec<_> = self.points.iter().map(|p| &p["response_field_payload_path"]).collect();
        let resources: Vec<_> = payloads.iter().enumerate().map(|(index, path)|
            json!({"frequency_index": index, "payload_path": path})).collect();
        save(dir, SWEEP1, &json!({
            "schema_version": "magnetic_response_sweep.v1", "backend_engine_id": "native_fem_mfem",
            "solver_model": METHOD, "damping_policy": "linearized_llg_tangent",
            "lane_classification": "fem_cpu_production", "matrix_layout": "complex_sparse_csr",
            "excitation_kind": "uniform_field", "si_units": {"angular_frequency": "rad/s", "frequency": "Hz"},
            "point_count": count, "points": self.points
        }))?;
        save(dir, SWEEP2, &json!({
            "schema_version": "magnetic_response_sweep.v2", "solve_kind": "direct_harmonic_response",
            "complete": true, "completed_frequency_point_count": count, "point_count": count,
            "frequency_point_artifact_path": paths[0], "response_field_payload_path": payloads[0],
            "frequency_point_artifact_paths": paths, "response_field_payload_paths": payloads, "points": self.points
        }))?;

        // Preserve the scalar report of the last solve and keep every
        // per-frequency residual, memory estimate and factorization count.
        let mut diagnostics = self.reports[count - 1].clone();
        diagnostics["resolved_solver_method"] = json!(METHOD);
        diagnostics["direct_solver_package"] = json!("onemkl_pardiso");
        diagnostics["solver_relative_tolerance"] = json!(self.rtol);
        diagnostics["residual_source"] = json!("mixed_fp64_l2");
        diagnostics["phase_convention"] = json!("exp_i_omega_t");
        diagnostics["validation_fallback_used"] = json!(false);
        if count > 1 {
            let maximum = self.reports.iter().filter_map(|p| p["relative_residual_l2_norm"].as_f64())
                .fold(0.0, f64::max);
            diagnostics["max_relative_residual_l2_norm"] = json!(maximum);
            diagnostics["frequency_points"] = json!(self.reports);
        }
        save(dir, DIAG, &diagnostics)?;
        let identity = self.identity.as_ref();
        let mut artifacts = json!({
            "response_sweep_v1_path": SWEEP1, "response_sweep_v2_path": SWEEP2,
            "response_progress_v1_path": PROGRESS, "response_diagnostics_v1_path": DIAG,
            "frequency_point_paths": paths
        });
        let preflight = "response/diagnostics/input_preflight.v1.json";
        if dir.join(preflight).is_file() {
            artifacts["input_preflight_v1_path"] = json!(preflight);
        }
        let resolved = json!({
            "native_backend": "native_mfem_lagrange_p2", "backend_engine_id": "native_fem_mfem",
            "solver_model": METHOD, "solver_method": METHOD, "resolved_execution_lane": "production_cpu",
            "requested_execution_lane": "production_cpu", "lane_classification": "fem_cpu_production",
            "production_solver": true, "reference_or_production": "production",
            "p2_formulation": "lagrange_consistent"
        });
        let manifest = json!({
            "schema_version": "frequency_domain_manifest.v1", "analysis_family": "magnetic_frequency_domain",
            "study_product": "driven_response", "stage_kind": "frequency_response", "status": "ready", "complete": true,
            "session_id": identity.map(|id| &id.session_id), "stage_id": identity.map(|id| &id.stage_id),
            "run_id": identity.map(|id| &id.run_id), "runtime_id": identity.map(|id| &id.runtime_id),
            "requested_execution": {"frequency_count": count, "write_response_fields": true,
                "study_kind": "frequency_response", "solve_kind": "direct_harmonic_response", "solver_method": METHOD},
            "resolved_execution": resolved, "diagnostics": diagnostics, "artifacts": artifacts,
            "resources": {"response_field_resources": resources},
            "excitation": {"kind": "uniform_field", "field_au_per_m": self.drive, "phase_rad": 0.0}
        });
        self.save_progress(true)?;
        save(dir, MANIFEST, &manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rf_projection_preserves_the_native_frame_and_imaginary_sign() {
        // m = y. The least-aligned axes tie, so the first vector is x.
        let [a, b] = frame([0., 1., 0.]).unwrap();
        assert_eq!(a, [1., 0., 0.]);
        assert_eq!(b, [0., 0., -1.]);
        let dm = [[1., -2.], [0., 0.], [3., -4.]];
        assert_eq!(projection(dm, a), [1., -2.]);
        assert_eq!(projection(dm, b), [-3., 4.]);
        assert_eq!(projection(dm, [0., 0., 2.]), [6., -8.]);
    }

    fn sample(m: &[[f64; 3]], active_nodes: u64, hz: f64, rtol: f64, value: f64) -> Solution {
        let mean_dm = [[0., 0.], [value, -value], [0., 0.]];
        Solution {
            m: m.to_vec(),
            dm: vec![mean_dm; m.len()],
            stats: fullmag_fem_sys::lagrange_p2::Diagnostics {
                active_nodes, volume_m3: 1e-20, mean_dm, rf_rhs_norm: 2.,
                rf_residual: value * rtol, refinements: 2, ..Default::default()
            },
            report: json!({"frequency_hz": hz, "rf_rtol": rtol, "rf_residual": value * rtol, "refinements": 2}),
            snapshot: None,
        }
    }

    fn read(dir: &Path, path: &str) -> Value {
        serde_json::from_slice(&fs::read(dir.join(path)).unwrap()).unwrap()
    }

    #[test]
    fn separate_zarr_groups_preserve_the_signed_xyz_and_tangent_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for (index, hz) in [15e9, 14e9].into_iter().enumerate() {
            let paths = PointPaths::new(index);
            let mut s = sample(&[[1., 0., 0.]; 2], 1, hz, 1e-9, 0.5);
            s.dm[1][1] = [hz, -hz];
            fields(dir, &paths, index, &s, &[1], hz).unwrap();
        }
        for (index, hz) in [15e9_f64, 14e9].into_iter().enumerate() {
            let root = format!("response/field_payloads.zarr/frequency_{index:04}");
            assert_eq!(read(dir, &format!("{root}/.zattrs")), json!({"frequency_index":index, "frequency_hz":hz}));
            for (name, binary, offset, width) in [
                ("xyz", "vector_xyz.bin", 16, 48), ("tangent", "vector.bin", 0, 32),
            ] {
                let bytes = fs::read(dir.join(format!("{root}/vector_{name}_complex/0.0.0"))).unwrap();
                assert_eq!(bytes.len(), width);
                assert_eq!(&bytes[offset..offset+8], &hz.to_le_bytes());
                assert_eq!(&bytes[offset+8..offset+16], &(-hz).to_le_bytes());
                let compat = format!("response/field_payloads/frequency_{index:04}/{binary}");
                assert_eq!(fs::read(dir.join(compat)).unwrap(), bytes);
            }
        }
    }

    #[cfg(feature = "fem-native")]
    #[test]
    fn partial_sweep_cannot_publish_or_overwrite_a_completed_point() {
        use fullmag_ir::BackendPlanIR;
        let (source, target, _) = super::super::p2_tests::lagrange_handoff();
        let layout = crate::study_magnetization_layout_for_plan(&source).unwrap();
        let BackendPlanIR::FemFrequencyResponse(rf) = &target.backend_plan else { unreachable!() };
        let bound = crate::materialize_study_magnetization_input(&target, &layout, &rf.equilibrium_magnetization).unwrap();
        let BackendPlanIR::FemFrequencyResponse(mut plan) = bound.backend_plan else { unreachable!() };
        plan.frequencies_hz.values_hz = vec![14.263e9, 14.5e9];
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut sweep = Sweep::new(&plan, None, dir).unwrap();
        let n = sweep.descriptor.native_node_count;
        let first = sample(&plan.equilibrium_magnetization, n, 14.263e9, sweep.rtol, 0.5);
        let mut second = sample(&plan.equilibrium_magnetization, n, 14.5e9, sweep.rtol, 0.25);
        assert!(sweep.write_point(&plan, dir, 1, &second).is_err());
        assert!(sweep.write_point(&plan, dir, 0, &second).is_err());
        sweep.write_point(&plan, dir, 0, &first).unwrap();
        assert!(sweep.write_point(&plan, dir, 0, &first).is_err());
        second.stats.rf_residual = 2. * sweep.rtol;
        assert!(sweep.write_point(&plan, dir, 1, &second).is_err());
        assert!(sweep.finish(dir).is_err());
        for path in [MANIFEST, SWEEP1, SWEEP2, DIAG, "response/frequency_points/frequency_0001.json"] {
            assert!(!dir.join(path).exists());
        }
        let progress = read(dir, PROGRESS);
        assert_eq!(progress["completed_frequency_points"], 1);
        assert_eq!(progress["complete"], false);
        second.stats.rf_residual = 0.25 * sweep.rtol;
        sweep.write_point(&plan, dir, 1, &second).unwrap();
        assert_eq!(read(dir, PROGRESS)["complete"], false);
        sweep.finish(dir).unwrap();
        assert_eq!(read(dir, PROGRESS)["complete"], true);
        let diagnostics = read(dir, DIAG);
        assert_eq!(diagnostics["max_relative_residual_l2_norm"], first.stats.rf_residual);
        assert_eq!(diagnostics["frequency_points"][1]["rf_residual"], second.stats.rf_residual);
        assert_eq!(read(dir, MANIFEST)["diagnostics"], diagnostics);
        let paths = read(dir, SWEEP2);
        assert_eq!(read(dir, SWEEP1)["points"], paths["points"]);
        assert_eq!(paths["frequency_point_artifact_path"], paths["frequency_point_artifact_paths"][0]);
        assert_eq!(paths["response_field_payload_path"], paths["response_field_payload_paths"][0]);
        assert!(Sweep::new(&plan, None, dir).is_err());
    }
}
