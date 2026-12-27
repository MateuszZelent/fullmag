//! Native RF output for the one-point, CPU Lagrange P2 solve. Keep the two
//! sweep headers small: the field lives only in the binary payloads.
use crate::autosave_zarr::write_json_atomic;
use crate::eigen::FrequencyDomainArtifactIdentity;
use crate::mtj_sweeps::{write_zarr_f64_nd, write_zarr_group};
use crate::native_fem::lagrange_p2::Solution;
use crate::types::RunError;
use fullmag_ir::FemFrequencyResponsePlanIR;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

const STORE: &str = "response/field_payloads.zarr";
const GROUP: &str = "response/field_payloads.zarr/frequency_0000";
const XYZ: &str = "response/field_payloads.zarr/frequency_0000/vector_xyz_complex";
const TANGENT: &str = "response/field_payloads.zarr/frequency_0000/vector_tangent_complex";
const COMPAT: &str = "response/field_payloads/frequency_0000";
const POINT: &str = "response/frequency_points/frequency_0000.json";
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

fn fields(
    dir: &Path,
    solution: &Solution,
    indices: &[u64],
    hz: f64,
) -> Result<(f64, f64), RunError> {
    let n = indices.len();
    let mut xyz = Vec::with_capacity(n * 6);
    let mut tangent = Vec::with_capacity(n * 4);
    let (mut amplitude, mut phase) = (0.0, 0.0);
    for &index in indices {
        let i = usize::try_from(index).map_err(error)?;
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
    write_zarr_group(&dir.join(STORE), Some(&json!({
        "fullmag_kind": "frequency_domain_response_field_store", "schema_version": 1,
        "quantity_ids": ["dynamic_response"], "complex_order": ["real", "imag"],
        "axes": ["frequency", "spatial_sample", "component", "complex"],
        "component_order": ["x", "y", "z"], "storage_layout": "aos_xyz_complex_pairs",
        "compatibility_binary_exports": true
    })))?;
    write_zarr_group(&dir.join(GROUP), Some(&json!({"frequency_index": 0, "frequency_hz": hz})))?;
    fs::create_dir_all(dir.join(COMPAT)).map_err(error)?;
    for (name, data, basis, kind, components, binary) in [
        (XYZ, xyz, "global_xyz", "complex_spatial_vector", &["x", "y", "z"][..], "vector_xyz.bin"),
        (TANGENT, tangent, "local_tangent_frame", "complex_tangent_vector", &["tangent_e1", "tangent_e2"][..], "vector.bin"),
    ] {
        let path = dir.join(name);
        write_zarr_f64_nd(&path, &[n, components.len(), 2], &data, Some(&json!({
            "quantity_id": "delta_m", "unit": "1", "value_kind": kind,
            "component_basis": basis, "axes": ["spatial_sample", "component", "complex"],
            "component_order": components, "complex_order": ["real", "imag"],
            "storage_layout": "aos_component_complex_pairs", "p2_formulation": "lagrange_consistent",
            "node_indexing": "magnetic_node_indices"
        })))?;
        fs::copy(path.join("0.0.0"), dir.join(COMPAT).join(binary)).map_err(error)?;
    }
    Ok((amplitude, phase))
}

pub(super) fn write(
    plan: &FemFrequencyResponsePlanIR,
    identity: Option<&FrequencyDomainArtifactIdentity>,
    dir: &Path,
    solution: &Solution,
) -> Result<(), RunError> {
    if let Some(id) = identity {
        id.validate().map_err(error)?;
    }
    let &[hz] = plan.frequencies_hz.values_hz.as_slice() else {
        return Err(error("expected a single frequency"));
    };
    let drive = plan.excitation.field_au_per_m;
    let norm2 = super::dot3(drive, drive);
    let ms = plan.material.saturation_magnetisation;
    if !plan.is_lagrange_consistent() || !super::frequency_response_equilibrium_verified(plan)
        || !hz.is_finite() || hz <= 0.0 || plan.excitation.spatial_profile.is_some()
        || plan.excitation.phase_rad != 0.0 || !norm2.is_finite() || norm2 <= 0.0
        || !ms.is_finite() || ms <= 0.0
    {
        return Err(error("expected a verified Lagrange equilibrium and uniform real drive"));
    }
    let descriptor = super::frequency_response_input_descriptor(plan)?;
    let n = descriptor.magnetic_node_indices.len();
    let d = &solution.stats;
    let rtol = solution.report["rf_rtol"].as_f64().ok_or_else(|| error("missing RF tolerance"))?;
    let absolute = d.rf_residual * d.rf_rhs_norm;
    if d.active_nodes != descriptor.native_node_count || n == 0
        || solution.dm.len() as u64 != descriptor.full_node_count || solution.m.len() != solution.dm.len()
        || !rtol.is_finite() || rtol <= 0.0 || !absolute.is_finite() || d.rf_rhs_norm <= 0.0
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
    let (amplitude, phase) = fields(dir, solution, &descriptor.magnetic_node_indices, hz)?;
    let xyz = format!("{XYZ}/0.0.0");
    let tangent = format!("{TANGENT}/0.0.0");
    let mut point = json!({
        "schema_version": "frequency_response_point.v1", "frequency_index": 0,
        "frequency_hz": hz, "angular_frequency_rad_per_s": omega,
        "frequency_point_artifact_path": POINT, "response_field_payload_path": xyz,
        "response_tangent_field_payload_path": tangent, "field_payload_path": xyz,
        "tangent_field_payload_path": tangent, "storage_format": "zarr", "zarr_store_path": STORE,
        "zarr_array_path": XYZ, "zarr_chunk_path": xyz, "zarr_dtype": "<f8",
        "zarr_shape": [n, 3, 2], "zarr_chunk_shape": [n, 3, 2],
        "compatibility_binary_payload_path": format!("{COMPAT}/vector_xyz.bin"),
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
    save(dir, POINT, &point)?;
    save(dir, SWEEP1, &json!({
        "schema_version": "magnetic_response_sweep.v1", "backend_engine_id": "native_fem_mfem",
        "solver_model": METHOD, "damping_policy": "linearized_llg_tangent",
        "lane_classification": "fem_cpu_production", "matrix_layout": "complex_sparse_csr",
        "excitation_kind": "uniform_field", "si_units": {"angular_frequency": "rad/s", "frequency": "Hz"},
        "point_count": 1, "points": [point]
    }))?;
    save(dir, SWEEP2, &json!({
        "schema_version": "magnetic_response_sweep.v2", "solve_kind": "direct_harmonic_response",
        "complete": true, "completed_frequency_point_count": 1, "point_count": 1,
        "frequency_point_artifact_path": POINT, "response_field_payload_path": xyz,
        "frequency_point_artifact_paths": [POINT], "response_field_payload_paths": [xyz], "points": [point]
    }))?;

    let mut diagnostics = solution.report.clone();
    diagnostics["resolved_solver_method"] = json!(METHOD);
    diagnostics["direct_solver_package"] = json!("onemkl_pardiso");
    diagnostics["solver_relative_tolerance"] = json!(rtol);
    diagnostics["relative_residual_l2_norm"] = json!(d.rf_residual);
    diagnostics["residual_l2_norm"] = json!(absolute);
    diagnostics["residual_source"] = json!("mixed_fp64_l2");
    diagnostics["phase_convention"] = json!("exp_i_omega_t");
    diagnostics["validation_fallback_used"] = json!(false);
    save(dir, DIAG, &diagnostics)?;
    save(dir, PROGRESS, &json!({
        "schema_version": "frequency_domain_sweep_progress.v1", "status": "ready", "state": "completed",
        "complete": true, "total_frequency_points": 1, "completed_frequency_points": 1,
        "current_frequency_hz": hz, "native_frequency_index": 0, "native_iteration_count": d.refinements,
        "native_relative_residual_l2_norm": d.rf_residual, "native_residual_l2_norm": absolute,
        "native_converged": true, "written_frequency_point_artifacts": 1, "solver_method": METHOD
    }))?;
    let mut artifacts = json!({
        "response_sweep_v1_path": SWEEP1, "response_sweep_v2_path": SWEEP2,
        "response_progress_v1_path": PROGRESS, "response_diagnostics_v1_path": DIAG,
        "frequency_point_paths": [POINT]
    });
    let preflight = "response/diagnostics/input_preflight.v1.json";
    if cfg!(feature = "fem-gpu") && dir.join(preflight).is_file() {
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
        "requested_execution": {"frequency_count": 1, "write_response_fields": true,
            "study_kind": "frequency_response", "solve_kind": "direct_harmonic_response", "solver_method": METHOD},
        "resolved_execution": resolved, "diagnostics": diagnostics, "artifacts": artifacts,
        "resources": {"response_field_resources": [{"frequency_index": 0, "payload_path": xyz}]},
        "excitation": {"kind": "uniform_field", "field_au_per_m": drive, "phase_rad": plan.excitation.phase_rad}
    });
    save(dir, "frequency_domain/manifest.v1.json", &manifest)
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
}
