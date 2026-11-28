//! Coupled FEM (k, omega) magnon-polaron solver runtime wiring (Task 13).
//!
//! Connects `FemEigenPlanIR` and `FemFrequencyResponsePlanIR` (with `include_mechanics == true`)
//! to the native congruently-scaled FEM magnon-polaron C ABI
//! (`fullmag_fem_solve_coupled_magnon_polaron_ext_v1`) on both FEM CPU
//! (`SLEPc EPS_GNHEP` / `oneMKL PARDISO mtype=13` / parallel `MUMPS` Sylvester inertia)
//! and FEM GPU (complex `cuDSS` `CUDSS_C_64F` Block-Ritz / driven sweep), while enforcing
//! strict fail-closed `EquilibriumMechanicalStateIR` certification.

use crate::types::{
    AuxiliaryArtifact, ExecutedRun, ExecutionProvenance, RunError, RunResult, RunStatus, StepStats,
};
use fullmag_ir::{
    EigenDampingPolicyIR, EigenTargetIR, EquilibriumMechanicalStateIR, ExecutionPrecision,
    FemEigenPlanIR, FemFrequencyResponsePlanIR, FemPlanIR, KSamplingIR,
    SpinWaveBoundaryKindIR,
};
use std::path::Path;

/// Maximum permitted static elastic equilibrium residual norm for linearization handoff.
pub const MAX_EQUILIBRIUM_ELASTIC_RESIDUAL_NORM: f64 = 1.0e-10;

/// Strictly validate `EquilibriumMechanicalStateIR` metadata before any coupled
/// FEM spectral execution (`Eigenmodes` or `FrequencyResponse`).
///
/// Never silently substitutes zero strain (`u0 = 0`) when the handoff is missing,
/// `"absent"`, an unresolved `"stage_handoff:*"` sentinel, points to a nonexistent
/// file, or reports an unconverged elastic residual norm.
pub fn validate_equilibrium_mechanics_metadata(
    eq: Option<&EquilibriumMechanicalStateIR>,
    context: &str,
) -> Result<String, RunError> {
    let Some(eq) = eq else {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: coupled FEM magnetoelastic {context} requires \
                 certified equilibrium_mechanics (EquilibriumMechanicalStateIR with valid u0_tensor_id); \
                 refusing silent zero-strain fallback"
            ),
        });
    };
    let raw_id = eq.u0_tensor_id.trim();
    let lower = raw_id.to_ascii_lowercase();
    if raw_id.is_empty()
        || matches!(
            lower.as_str(),
            "absent" | "none" | "null" | "zero" | "uninitialized" | "missing"
        )
        || lower.starts_with("stage_handoff:")
    {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: coupled FEM magnetoelastic {context} rejected \
                 uncertified u0_tensor_id='{raw_id}'; a real converged equilibrium displacement file \
                 from a coupled quasistatic relax stage is required"
            ),
        });
    }
    if !eq.elastic_residual_norm.is_finite()
        || eq.elastic_residual_norm < 0.0
        || eq.elastic_residual_norm > MAX_EQUILIBRIUM_ELASTIC_RESIDUAL_NORM
    {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: coupled FEM magnetoelastic {context} rejected \
                 equilibrium elastic_residual_norm={:.3e} (must be finite and <= {:.1e})",
                eq.elastic_residual_norm, MAX_EQUILIBRIUM_ELASTIC_RESIDUAL_NORM
            ),
        });
    }
    if !Path::new(raw_id).is_file() {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: coupled FEM magnetoelastic {context} could not \
                 find equilibrium u0_tensor_id file at '{raw_id}'"
            ),
        });
    }
    Ok(raw_id.to_string())
}

fn parse_u0_json_values(val: &serde_json::Value) -> Result<Vec<f64>, RunError> {
    let arr = if let Some(a) = val.as_array() {
        a
    } else if let Some(obj) = val.as_object() {
        if let Some(a) = obj.get("values").and_then(serde_json::Value::as_array) {
            a
        } else if let Some(a) = obj.get("u0_m").and_then(serde_json::Value::as_array) {
            a
        } else if let Some(a) = obj.get("u0").and_then(serde_json::Value::as_array) {
            a
        } else {
            return Err(RunError {
                message: "InvalidEquilibriumMechanicalState: equilibrium u0 JSON object must contain \
                          'values', 'u0_m', or 'u0' array"
                    .to_string(),
            });
        }
    } else {
        return Err(RunError {
            message: "InvalidEquilibriumMechanicalState: equilibrium u0 JSON must be an array or object"
                .to_string(),
        });
    };

    let mut flat = Vec::new();
    for item in arr {
        if let Some(x) = item.as_f64() {
            flat.push(x);
        } else if let Some(inner) = item.as_array() {
            for elem in inner {
                let Some(x) = elem.as_f64() else {
                    return Err(RunError {
                        message: "InvalidEquilibriumMechanicalState: non-numeric entry in nested u0 array"
                            .to_string(),
                    });
                };
                flat.push(x);
            }
        } else {
            return Err(RunError {
                message: "InvalidEquilibriumMechanicalState: unsupported element type in u0 array"
                    .to_string(),
            });
        }
    }
    Ok(flat)
}

/// Load and strictly validate equilibrium mechanical displacement `u0` from the certified
/// `EquilibriumMechanicalStateIR` file path (`3 * expected_parent_nodes` finite floats).
pub fn load_and_validate_equilibrium_u0(
    eq: Option<&EquilibriumMechanicalStateIR>,
    expected_parent_nodes: usize,
    context: &str,
) -> Result<Vec<f64>, RunError> {
    let path_str = validate_equilibrium_mechanics_metadata(eq, context)?;
    let raw_bytes = std::fs::read(&path_str).map_err(|err| RunError {
        message: format!(
            "InvalidEquilibriumMechanicalState: failed to read equilibrium u0_tensor_id '{path_str}': {err}"
        ),
    })?;
    let json_val: serde_json::Value = serde_json::from_slice(&raw_bytes).map_err(|err| RunError {
        message: format!(
            "InvalidEquilibriumMechanicalState: failed to parse equilibrium u0_tensor_id '{path_str}' as JSON: {err}"
        ),
    })?;
    let u0 = parse_u0_json_values(&json_val)?;
    let expected_len = expected_parent_nodes * 3;
    if u0.len() != expected_len {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: equilibrium u0_tensor_id '{path_str}' length mismatch: \
                 got {} values ({} nodes), expected {} values ({} mesh nodes)",
                u0.len(),
                u0.len() / 3,
                expected_len,
                expected_parent_nodes
            ),
        });
    }
    if let Some((idx, v)) = u0.iter().enumerate().find(|(_, v)| !v.is_finite()) {
        return Err(RunError {
            message: format!(
                "InvalidEquilibriumMechanicalState: non-finite displacement value {v} at index {idx} in '{path_str}'"
            ),
        });
    }
    Ok(u0)
}

fn magnetization_aos_to_soa(m_aos: &[[f64; 3]]) -> Vec<f64> {
    let n = m_aos.len();
    let mut soa = vec![0.0_f64; 3 * n];
    for (i, v) in m_aos.iter().enumerate() {
        soa[i] = v[0];
        soa[n + i] = v[1];
        soa[2 * n + i] = v[2];
    }
    soa
}

fn periodic_axis_mask_from_spin_wave_bc(bc: &fullmag_ir::SpinWaveBoundaryConditionIR) -> u32 {
    if bc.kind() == SpinWaveBoundaryKindIR::Periodic {
        0x7
    } else {
        0
    }
}

fn expand_k_sampling(k_sampling: Option<&KSamplingIR>) -> Vec<[f64; 3]> {
    match k_sampling {
        None => vec![[0.0, 0.0, 0.0]],
        Some(KSamplingIR::Single { k_vector }) => vec![*k_vector],
        Some(KSamplingIR::Path {
            points,
            samples_per_segment,
            closed,
        }) => {
            if points.is_empty() {
                return vec![[0.0, 0.0, 0.0]];
            }
            if points.len() == 1 {
                return vec![points[0].k_vector];
            }
            let mut out = Vec::new();
            let seg_count = if *closed {
                points.len()
            } else {
                points.len() - 1
            };
            for seg in 0..seg_count {
                let p0 = points[seg].k_vector;
                let p1 = points[(seg + 1) % points.len()].k_vector;
                let n_steps = samples_per_segment
                    .get(seg)
                    .copied()
                    .unwrap_or(4)
                    .max(1) as usize;
                let start_i = if seg == 0 { 0 } else { 1 };
                for i in start_i..=n_steps {
                    let t = (i as f64) / (n_steps as f64);
                    out.push([
                        p0[0] + t * (p1[0] - p0[0]),
                        p0[1] + t * (p1[1] - p0[1]),
                        p0[2] + t * (p1[2] - p0[2]),
                    ]);
                }
            }
            if out.is_empty() {
                out.push([0.0, 0.0, 0.0]);
            }
            out
        }
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn build_fem_plan_from_frequency_response(
    plan: &FemFrequencyResponsePlanIR,
    use_gpu: bool,
) -> FemPlanIR {
    FemPlanIR {
        gpu_bb_preconditioner: None,
        mesh_name: plan.mesh_name.clone(),
        mesh_source: plan.mesh_source.clone(),
        mesh: plan.mesh.clone(),
        object_segments: plan.object_segments.clone(),
        mesh_parts: plan.mesh_parts.clone(),
        mesh_build_report: plan.mesh_build_report.clone(),
        domain_mesh_mode: plan.domain_mesh_mode,
        domain_frame: plan.domain_frame.clone(),
        fe_order: plan.fe_order,
        hmax: plan.hmax,
        initial_magnetization: plan.equilibrium_magnetization.clone(),
        frozen_spins: None,
        material: plan.material.clone(),
        anisotropy_axis_field: None,
        ms_element_field: None,
        a_element_field: None,
        region_materials: Vec::new(),
        enable_exchange: plan.enable_exchange,
        enable_demag: plan.enable_demag,
        external_field: plan.external_field,
        antenna_zeeman_masks: Vec::new(),
        solved_antenna_drive_bases: Vec::new(),
        field_drives: Vec::new(),
        field_drive_geometry_masks: Vec::new(),
        mask_field_term_bases: Vec::new(),
        time_stage: Default::default(),
        current_modules: Vec::new(),
        charge_transport_plans: Vec::new(),
        spin_transport_plans: Vec::new(),
        gyromagnetic_ratio: plan.gyromagnetic_ratio,
        precision: plan.precision,
        exchange_bc: plan.exchange_bc,
        integrator: Some(fullmag_ir::IntegratorChoice::Heun),
        fixed_timestep: Some(1.0e-13),
        adaptive_timestep: None,
        field_refresh: None,
        relaxation: None,
        demag_realization: plan.demag_realization,
        air_box_config: plan.air_box_config.clone(),
        interfacial_dmi: plan.interfacial_dmi,
        rotated_interfacial_dmi: None,
        dmi_interface_normal: plan.dmi_interface_normal,
        bulk_dmi: plan.bulk_dmi,
        dind_field: None,
        dbulk_field: None,
        temperature: None,
        current_density: None,
        stt_degree: None,
        stt_beta: None,
        stt_spin_polarization: None,
        stt_lambda: None,
        stt_epsilon_prime: None,
        stt_thickness: None,
        stt_fixed_layer_position: None,
        spin_torque_contract: None,
        has_oersted_cylinder: false,
        oersted_current: None,
        oersted_radius: None,
        oersted_center: None,
        oersted_axis: None,
        oersted_field_xyz: None,
        oersted_time_dep_kind: 0,
        oersted_time_dep_freq: 0.0,
        oersted_time_dep_phase: 0.0,
        oersted_time_dep_offset: 0.0,
        oersted_time_dep_t_on: 0.0,
        oersted_time_dep_t_off: 0.0,
        magnetoelastic: None,
        mechanics: None,
        demag_solver_policy: plan.demag_solver_policy.clone(),
        thermal_seed_config: None,
        oersted_realization: None,
        gpu_device_index: None,
        mfem_device_string: Some(if use_gpu { "cuda" } else { "cpu" }.to_string()),
        use_consistent_mass: None,
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn build_fem_plan_from_eigen(plan: &FemEigenPlanIR, use_gpu: bool) -> FemPlanIR {
    FemPlanIR {
        gpu_bb_preconditioner: None,
        mesh_name: plan.mesh_name.clone(),
        mesh_source: plan.mesh_source.clone(),
        mesh: plan.mesh.clone(),
        object_segments: plan.object_segments.clone(),
        mesh_parts: plan.mesh_parts.clone(),
        mesh_build_report: plan.mesh_build_report.clone(),
        domain_mesh_mode: plan.domain_mesh_mode,
        domain_frame: plan.domain_frame.clone(),
        fe_order: plan.fe_order,
        hmax: plan.hmax,
        initial_magnetization: plan.equilibrium_magnetization.clone(),
        frozen_spins: None,
        material: plan.material.clone(),
        anisotropy_axis_field: None,
        ms_element_field: None,
        a_element_field: None,
        region_materials: Vec::new(),
        enable_exchange: plan.enable_exchange,
        enable_demag: plan.enable_demag,
        external_field: plan.external_field,
        antenna_zeeman_masks: Vec::new(),
        solved_antenna_drive_bases: Vec::new(),
        field_drives: Vec::new(),
        field_drive_geometry_masks: Vec::new(),
        mask_field_term_bases: Vec::new(),
        time_stage: Default::default(),
        current_modules: Vec::new(),
        charge_transport_plans: Vec::new(),
        spin_transport_plans: Vec::new(),
        gyromagnetic_ratio: plan.gyromagnetic_ratio,
        precision: plan.precision,
        exchange_bc: plan.exchange_bc,
        integrator: Some(fullmag_ir::IntegratorChoice::Heun),
        fixed_timestep: Some(1.0e-13),
        adaptive_timestep: None,
        field_refresh: None,
        relaxation: None,
        demag_realization: plan.demag_realization,
        air_box_config: plan.air_box_config.clone(),
        interfacial_dmi: plan.interfacial_dmi,
        rotated_interfacial_dmi: None,
        dmi_interface_normal: plan.dmi_interface_normal,
        bulk_dmi: plan.bulk_dmi,
        dind_field: None,
        dbulk_field: None,
        temperature: None,
        current_density: None,
        stt_degree: None,
        stt_beta: None,
        stt_spin_polarization: None,
        stt_lambda: None,
        stt_epsilon_prime: None,
        stt_thickness: None,
        stt_fixed_layer_position: None,
        spin_torque_contract: None,
        has_oersted_cylinder: false,
        oersted_current: None,
        oersted_radius: None,
        oersted_center: None,
        oersted_axis: None,
        oersted_field_xyz: None,
        oersted_time_dep_kind: 0,
        oersted_time_dep_freq: 0.0,
        oersted_time_dep_phase: 0.0,
        oersted_time_dep_offset: 0.0,
        oersted_time_dep_t_on: 0.0,
        oersted_time_dep_t_off: 0.0,
        magnetoelastic: None,
        mechanics: None,
        demag_solver_policy: None,
        thermal_seed_config: None,
        oersted_realization: None,
        gpu_device_index: None,
        mfem_device_string: Some(if use_gpu { "cuda" } else { "cpu" }.to_string()),
        use_consistent_mass: None,
    }
}

/// Execute coupled magnetoelastic FEM `FrequencyResponse` on FEM CPU (`oneMKL PARDISO mtype=13`)
/// or FEM GPU (complex `cuDSS` `CUDSS_C_64F`).
pub(crate) fn execute_fem_coupled_magnon_polaron_frequency_response(
    plan: &FemFrequencyResponsePlanIR,
    output_dir: &Path,
) -> Result<ExecutedRun, RunError> {
    if plan.precision != ExecutionPrecision::Double {
        return Err(crate::fem_coupled_spectral_pending_error());
    }
    let Some(mech) = plan.mechanical_plan.as_ref() else {
        return Err(RunError {
            message: "Coupled FEM frequency_response requires resolved mechanical_plan".to_string(),
        });
    };
    let n_parent = plan.mesh.nodes.len();
    let u0_nodal = load_and_validate_equilibrium_u0(
        plan.equilibrium_mechanics.as_ref(),
        n_parent,
        "frequency_response",
    )?;
    if plan.frequencies_hz.values_hz.is_empty() {
        return Err(RunError {
            message: "Coupled FEM frequency_response requires at least one frequency point"
                .to_string(),
        });
    }

    #[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
    {
        let _ = (mech, u0_nodal, output_dir);
        return Err(RunError {
            message: "Coupled FEM frequency_response requires native FEM build".to_string(),
        });
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    {
        let use_gpu = matches!(
            plan.requested_device,
            fullmag_ir::ExecutionDevice::Gpu
        );
        let fem_plan = build_fem_plan_from_frequency_response(plan, use_gpu);
        let backend = crate::native_fem::NativeFemBackend::create(&fem_plan)?;

        let m0_soa = magnetization_aos_to_soa(&plan.equilibrium_magnetization);
        let k_vecs = expand_k_sampling(plan.k_sampling.as_ref());
        let phase_c = plan.excitation.phase_rad.cos();
        let phase_s = plan.excitation.phase_rad.sin();
        let h_rf_re = [
            plan.excitation.field_au_per_m[0] * phase_c,
            plan.excitation.field_au_per_m[1] * phase_c,
            plan.excitation.field_au_per_m[2] * phase_c,
        ];
        let h_rf_im = [
            plan.excitation.field_au_per_m[0] * phase_s,
            plan.excitation.field_au_per_m[1] * phase_s,
            plan.excitation.field_au_per_m[2] * phase_s,
        ];
        let include_damping = !matches!(plan.damping_policy, EigenDampingPolicyIR::Ignore);

        let req = crate::native_fem::NativeCoupledMagnonPolaronRequest {
            mesh: &plan.mesh,
            mesh_parts: &plan.mesh_parts,
            fe_order: plan.fe_order,
            mech,
            m0_nodal_soa: &m0_soa,
            u0_nodal: &u0_nodal,
            k_vectors_rad_per_m: &k_vecs[..1],
            frequencies_hz: &plan.frequencies_hz.values_hz,
            target_omega_rad_s: 0.0,
            omega_min_rad_s: 0.0,
            omega_max_rad_s: 0.0,
            modal_residual_tol: 1.0e-8,
            requested_mode_count: 1,
            waveguide_2p5d_axis_z: false,
            include_damping,
            use_gpu,
            use_sylvester_inertia: false,
            periodic_axis_mask: periodic_axis_mask_from_spin_wave_bc(&plan.spin_wave_bc),
            h_rf_re_a_m: h_rf_re,
            h_rf_im_a_m: h_rf_im,
        };
        let resp = backend.solve_coupled_magnon_polaron_ext(&req)?;

        let engine_id = if use_gpu {
            "fem_native_gpu"
        } else {
            "fem_cpu_native"
        };
        let solver_model = if use_gpu {
            "coupled_magnon_polaron_cudss_c64f"
        } else {
            "coupled_magnon_polaron_mkl_pardiso_mtype13"
        };

        let rank0_write = !crate::artifacts::is_non_zero_mpi_rank();
        let response_dir = output_dir.join("response");
        let points_dir = response_dir.join("frequency_points");
        let fd_dir = output_dir.join("frequency_domain");
        if rank0_write {
            std::fs::create_dir_all(&points_dir).map_err(|err| RunError {
                message: format!("Failed to create response directory: {err}"),
            })?;
            std::fs::create_dir_all(&fd_dir).map_err(|err| RunError {
                message: format!("Failed to create frequency_domain directory: {err}"),
            })?;
        }

        let mut sweep_points = Vec::with_capacity(plan.frequencies_hz.values_hz.len());
        let mut point_paths = Vec::with_capacity(plan.frequencies_hz.values_hz.len());

        for (fi, &freq_hz) in plan.frequencies_hz.values_hz.iter().enumerate() {
            let omega = resp.omega_re_rad_s[fi];
            let max_res = resp.max_block_residual[fi];
            let p_abs = resp.absorbed_power_w[fi];
            let disp_amp = resp.disp_amplitude_m[fi];
            let mean_u_re = [
                resp.mean_delta_u_re_im[6 * fi],
                resp.mean_delta_u_re_im[6 * fi + 2],
                resp.mean_delta_u_re_im[6 * fi + 4],
            ];
            let mean_u_im = [
                resp.mean_delta_u_re_im[6 * fi + 1],
                resp.mean_delta_u_re_im[6 * fi + 3],
                resp.mean_delta_u_re_im[6 * fi + 5],
            ];

            let base = fi * resp.stride_doubles;
            let mut m_complex: Vec<[f64; 2]> = Vec::with_capacity(2 * n_parent);
            let mut max_m_amp = 0.0_f64;
            for k in 0..(2 * n_parent) {
                let re = resp.modes_q_u_re_im[base + 2 * k];
                let im = resp.modes_q_u_re_im[base + 2 * k + 1];
                m_complex.push([re, im]);
                max_m_amp = max_m_amp.max((re * re + im * im).sqrt());
            }

            let rel_point_path = format!("response/frequency_points/frequency_{fi:04}.json");
            point_paths.push(rel_point_path.clone());

            let pt_json = serde_json::json!({
                "schema_version": "frequency_response_point.v1",
                "frequency_index": fi,
                "frequency_hz": freq_hz,
                "angular_frequency_rad_per_s": omega,
                "frequency_point_artifact_path": rel_point_path,
                "m_complex": m_complex,
                "response_amplitude": max_m_amp,
                "absorbed_power_w": p_abs,
                "absorbed_power_density": p_abs,
                "displacement_amplitude_m": disp_amp,
                "mean_delta_u_real_m": mean_u_re,
                "mean_delta_u_imag_m": mean_u_im,
                "max_block_residual": max_res,
                "relative_residual_l2_norm": max_res,
                "residual_l2_norm": max_res,
                "coupled_mechanics": true,
            });
            if rank0_write {
                std::fs::write(
                    output_dir.join(&rel_point_path),
                    serde_json::to_vec_pretty(&pt_json).map_err(|err| RunError {
                        message: format!("Failed to serialize coupled frequency point: {err}"),
                    })?,
                )
                .map_err(|err| RunError {
                    message: format!("Failed to write coupled frequency point: {err}"),
                })?;
            }
            sweep_points.push(pt_json);
        }

        let sweep_v1 = serde_json::json!({
            "schema_version": "magnetic_response_sweep.v1",
            "backend_engine_id": engine_id,
            "solver_model": solver_model,
            "damping_policy": if include_damping { "include" } else { "ignore" },
            "lane_classification": if use_gpu { "fem_gpu_cudss_coupled" } else { "fem_cpu_pardiso_coupled" },
            "matrix_layout": "congruently_scaled_3block_schur",
            "excitation_kind": "coupled_magnetic_and_mechanical",
            "si_units": {
                "frequency": "Hz",
                "angular_frequency": "rad/s",
                "displacement": "m",
                "absorbed_power": "W"
            },
            "coupled_mechanics": true,
            "point_count": sweep_points.len(),
            "points": sweep_points,
        });
        let sweep_v2 = serde_json::json!({
            "schema_version": "magnetic_response_sweep.v2",
            "source_sweep_artifact": "response/magnetic_response_sweep.v1.json",
            "status": "completed",
            "complete": true,
            "interrupted": false,
            "backend_engine_id": engine_id,
            "solver_model": solver_model,
            "coupled_mechanics": true,
            "frequency_point_artifact_paths": point_paths,
            "points": sweep_points,
        });
        let manifest = serde_json::json!({
            "schema_version": "frequency_domain_manifest.v1",
            "solve_kind": "coupled_magnon_polaron_driven_response",
            "backend_engine_id": engine_id,
            "status": "ready",
            "artifacts": {
                "response_sweep_v1_path": "response/magnetic_response_sweep.v1.json",
                "response_sweep_v2_path": "response/magnetic_response_sweep.v2.json",
                "frequency_point_artifact_paths": point_paths,
            }
        });

        let sweep_v1_bytes = serde_json::to_vec_pretty(&sweep_v1).map_err(|err| RunError {
            message: format!("Failed to serialize sweep v1: {err}"),
        })?;
        let sweep_v2_bytes = serde_json::to_vec_pretty(&sweep_v2).map_err(|err| RunError {
            message: format!("Failed to serialize sweep v2: {err}"),
        })?;
        let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|err| RunError {
            message: format!("Failed to serialize frequency_domain manifest: {err}"),
        })?;
        if rank0_write {
            std::fs::write(response_dir.join("magnetic_response_sweep.v1.json"), &sweep_v1_bytes)
                .map_err(|err| RunError {
                    message: format!("Failed to write magnetic_response_sweep.v1.json: {err}"),
                })?;
            std::fs::write(response_dir.join("magnetic_response_sweep.v2.json"), &sweep_v2_bytes)
                .map_err(|err| RunError {
                    message: format!("Failed to write magnetic_response_sweep.v2.json: {err}"),
                })?;
            std::fs::write(fd_dir.join("manifest.v1.json"), &manifest_bytes).map_err(|err| {
                RunError {
                    message: format!("Failed to write frequency_domain/manifest.v1.json: {err}"),
                }
            })?;
        }

        let build_info = if use_gpu {
            Some(crate::native_fem::strict_gpu_runtime_build_info()?)
        } else {
            crate::native_fem::strict_gpu_runtime_build_info().ok()
        };

        Ok(ExecutedRun {
            result: RunResult {
                status: RunStatus::Completed,
                steps: vec![StepStats {
                    step: plan.frequencies_hz.values_hz.len() as u64,
                    time: 0.0,
                    dt: 0.0,
                    ..StepStats::default()
                }],
                final_magnetization: plan.equilibrium_magnetization.clone(),
                completion: Some(crate::relaxation::resolve_stage_completion(
                    RunStatus::Completed,
                    None,
                    crate::relaxation::RelaxationCompletionMetrics::default(),
                )),
            },
            initial_magnetization: plan.equilibrium_magnetization.clone(),
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            auxiliary_artifacts: Vec::new(),
            provenance: ExecutionProvenance {
                execution_engine: engine_id.to_string(),
                precision: "double".to_string(),
                mfem_version: build_info.as_ref().map(|b| b.mfem_version.clone()),
                hypre_version: build_info.as_ref().map(|b| b.hypre_version.clone()),
                uses_cuda_kernels: use_gpu.then_some(true),
                resolved_linear_solver: Some(solver_model.to_string()),
                demag_operator_kind: plan
                    .enable_demag
                    .then(|| "coupled_magnon_polaron_dynamic_poisson".to_string()),
                ..ExecutionProvenance::default()
            },
        })
    }
}

/// Execute coupled magnetoelastic FEM `Eigenmodes` on FEM CPU (`SLEPc EPS_GNHEP` + parallel
/// `MUMPS` Sylvester inertia) or FEM GPU (complex `cuDSS` `CUDSS_C_64F` Block-Ritz).
pub(crate) fn execute_fem_coupled_magnon_polaron_eigen(
    plan: &FemEigenPlanIR,
    use_gpu: bool,
) -> Result<ExecutedRun, RunError> {
    if plan.precision != ExecutionPrecision::Double {
        return Err(crate::fem_coupled_spectral_pending_error());
    }
    let Some(mech) = plan.mechanical_plan.as_ref() else {
        return Err(RunError {
            message: "Coupled FEM eigenmodes requires resolved mechanical_plan".to_string(),
        });
    };
    let n_parent = plan.mesh.nodes.len();
    let u0_nodal = load_and_validate_equilibrium_u0(
        plan.equilibrium_mechanics.as_ref(),
        n_parent,
        "eigenmodes",
    )?;

    #[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
    {
        let _ = (mech, u0_nodal, use_gpu);
        return Err(RunError {
            message: "Coupled FEM eigenmodes requires native FEM build".to_string(),
        });
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    {
        let fem_plan = build_fem_plan_from_eigen(plan, use_gpu);
        let backend = crate::native_fem::NativeFemBackend::create(&fem_plan)?;

        let m0_soa = magnetization_aos_to_soa(&plan.equilibrium_magnetization);
        let k_vecs = expand_k_sampling(plan.k_sampling.as_ref());
        let include_damping = matches!(plan.damping_policy, EigenDampingPolicyIR::Include)
            || matches!(
                plan.mechanical_damping_policy,
                Some(EigenDampingPolicyIR::Include)
            );
        let two_pi = 2.0 * std::f64::consts::PI;
        let (target_omega, omega_min, omega_max, use_sylvester) = match &plan.target {
            EigenTargetIR::Lowest => (0.0, 0.0, 0.0, false),
            EigenTargetIR::Nearest { frequency_hz } => (two_pi * *frequency_hz, 0.0, 0.0, false),
            EigenTargetIR::FrequencyWindow {
                frequency_min_hz,
                frequency_max_hz,
            } => (
                two_pi * 0.5 * (*frequency_min_hz + *frequency_max_hz),
                two_pi * *frequency_min_hz,
                two_pi * *frequency_max_hz,
                !include_damping,
            ),
        };
        let n_req = plan.count.max(1);
        let req = crate::native_fem::NativeCoupledMagnonPolaronRequest {
            mesh: &plan.mesh,
            mesh_parts: &plan.mesh_parts,
            fe_order: plan.fe_order,
            mech,
            m0_nodal_soa: &m0_soa,
            u0_nodal: &u0_nodal,
            k_vectors_rad_per_m: &k_vecs,
            frequencies_hz: &[],
            target_omega_rad_s: target_omega,
            omega_min_rad_s: omega_min,
            omega_max_rad_s: omega_max,
            modal_residual_tol: 1.0e-8,
            requested_mode_count: n_req,
            waveguide_2p5d_axis_z: false,
            include_damping,
            use_gpu,
            use_sylvester_inertia: use_sylvester,
            periodic_axis_mask: periodic_axis_mask_from_spin_wave_bc(&plan.spin_wave_bc),
            h_rf_re_a_m: [0.0; 3],
            h_rf_im_a_m: [0.0; 3],
        };
        let resp = backend.solve_coupled_magnon_polaron_ext(&req)?;

        let engine_id = if use_gpu {
            "fem_eigen_native_gpu"
        } else {
            "fem_eigen_cpu_baseline"
        };

        let mut all_modes = Vec::new();
        let mut samples_json = Vec::with_capacity(k_vecs.len());
        let mut dispersion_csv = String::from(
            "sample_index,kx_rad_per_m,ky_rad_per_m,kz_rad_per_m,mode_index,frequency_hz,omega_re_rad_s,omega_im_rad_s,mode_hybridization_index,max_block_residual\n",
        );
        let mut aux_artifacts = Vec::new();
        let mut mode_metadata_paths = Vec::new();

        for (ki, kvec) in k_vecs.iter().enumerate() {
            let mut sample_modes = Vec::new();
            for mi in 0..(n_req as usize) {
                let flat = ki * (n_req as usize) + mi;
                let w_re = resp.omega_re_rad_s[flat];
                if !(w_re > 0.0) {
                    continue;
                }
                let w_im = resp.omega_im_rad_s[flat];
                let freq_hz = w_re / two_pi;
                let chi_ph = resp.hybridization_chi_ph[flat].clamp(0.0, 1.0);
                let max_res = resp.max_block_residual[flat];

                let mode_obj = serde_json::json!({
                    "sample_index": ki,
                    "mode_index": mi,
                    "k_rad_per_m": kvec,
                    "frequency_hz": freq_hz,
                    "omega_re_rad_s": w_re,
                    "omega_im_rad_s": w_im,
                    "damping_rate_rad_s": w_im,
                    "mode_hybridization_index": chi_ph,
                    "chi_ph": chi_ph,
                    "max_block_residual": max_res,
                    "coupled_mechanics": true,
                });
                dispersion_csv.push_str(&format!(
                    "{ki},{:.15e},{:.15e},{:.15e},{mi},{:.15e},{:.15e},{:.15e},{:.12e},{:.12e}\n",
                    kvec[0], kvec[1], kvec[2], freq_hz, w_re, w_im, chi_ph, max_res
                ));
                let mode_rel_path = format!("eigen/modes/sample_{ki:04}/mode_{mi:04}.json");
                mode_metadata_paths.push(mode_rel_path.clone());
                aux_artifacts.push(AuxiliaryArtifact {
                    relative_path: mode_rel_path,
                    bytes: serde_json::to_vec_pretty(&mode_obj).unwrap_or_default(),
                });
                if ki == 0 {
                    all_modes.push(mode_obj.clone());
                }
                sample_modes.push(mode_obj);
            }
            samples_json.push(serde_json::json!({
                "sample_index": ki,
                "k_rad_per_m": kvec,
                "modes": sample_modes,
            }));
        }

        let spectrum_v2 = serde_json::json!({
            "schema_version": "eigen_spectrum.v2",
            "backend_engine_id": engine_id,
            "coupled_mechanics": true,
            "congruently_scaled": true,
            "mode_count": all_modes.len(),
            "modes": all_modes,
            "samples": samples_json,
        });
        let solver_diag = serde_json::json!({
            "schema_version": "eigen_solver_diagnostics.v1",
            "status": "ready",
            "backend_engine_id": engine_id,
            "coupled_mechanics": true,
            "mode_count_found": resp.mode_count_found,
        });
        let manifest = serde_json::json!({
            "schema_version": "frequency_domain_manifest.v1",
            "solve_kind": "coupled_magnon_polaron_modal_eigen",
            "backend_engine_id": engine_id,
            "artifacts": {
                "spectrum_v2_path": "eigen/spectrum.v2.json",
                "dispersion_csv_path": "eigen/dispersion.csv",
                "solver_diagnostics_path": "eigen/diagnostics/solver.v1.json",
                "mode_metadata_paths": mode_metadata_paths,
            }
        });

        let spectrum_bytes = serde_json::to_vec_pretty(&spectrum_v2).map_err(|err| RunError {
            message: format!("Failed to serialize coupled eigen spectrum: {err}"),
        })?;
        aux_artifacts.push(AuxiliaryArtifact {
            relative_path: "eigen/spectrum.v2.json".to_string(),
            bytes: spectrum_bytes.clone(),
        });
        aux_artifacts.push(AuxiliaryArtifact {
            relative_path: "eigen/spectrum.json".to_string(),
            bytes: spectrum_bytes,
        });
        aux_artifacts.push(AuxiliaryArtifact {
            relative_path: "eigen/dispersion.csv".to_string(),
            bytes: dispersion_csv.into_bytes(),
        });
        aux_artifacts.push(AuxiliaryArtifact {
            relative_path: "eigen/diagnostics/solver.v1.json".to_string(),
            bytes: serde_json::to_vec_pretty(&solver_diag).unwrap_or_default(),
        });
        aux_artifacts.push(AuxiliaryArtifact {
            relative_path: "frequency_domain/manifest.v1.json".to_string(),
            bytes: serde_json::to_vec_pretty(&manifest).unwrap_or_default(),
        });

        let build_info = if use_gpu {
            Some(crate::native_fem::strict_gpu_runtime_build_info()?)
        } else {
            crate::native_fem::strict_gpu_runtime_build_info().ok()
        };
        let solver_model = if use_gpu {
            "coupled_magnon_polaron_gpu_cudss_block_ritz"
        } else {
            "coupled_magnon_polaron_cpu_slepc_gnhep"
        };

        Ok(ExecutedRun {
            result: RunResult {
                status: RunStatus::Completed,
                steps: vec![StepStats {
                    step: resp.mode_count_found as u64,
                    time: 0.0,
                    dt: 0.0,
                    ..StepStats::default()
                }],
                final_magnetization: plan.equilibrium_magnetization.clone(),
                completion: Some(crate::relaxation::resolve_stage_completion(
                    RunStatus::Completed,
                    None,
                    crate::relaxation::RelaxationCompletionMetrics::default(),
                )),
            },
            initial_magnetization: plan.equilibrium_magnetization.clone(),
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            auxiliary_artifacts: aux_artifacts,
            provenance: ExecutionProvenance {
                execution_engine: engine_id.to_string(),
                precision: "double".to_string(),
                mfem_version: build_info.as_ref().map(|b| b.mfem_version.clone()),
                hypre_version: build_info.as_ref().map(|b| b.hypre_version.clone()),
                uses_cuda_kernels: use_gpu.then_some(true),
                resolved_linear_solver: Some(solver_model.to_string()),
                demag_operator_kind: plan
                    .enable_demag
                    .then(|| "coupled_magnon_polaron_dynamic_poisson".to_string()),
                ..ExecutionProvenance::default()
            },
        })
    }
}
