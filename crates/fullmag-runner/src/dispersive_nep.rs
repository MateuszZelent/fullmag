//! Execution of the passive finite-slab frequency-dependent FEM pencil.
use crate::types::{RunError, RunResult};
use fullmag_ir::{ExecutionPlanIR, ProblemIR};
use std::path::Path;
use std::sync::atomic::AtomicBool;

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
const STATIC_RELATIVE_TORQUE_TOL: f64 = 1.0e-6;

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
fn equilibrium_torque_certificate_is_valid(max_apm: f64, rms_apm: f64, relative_rms: f64) -> bool {
    (0.0..=STATIC_RELATIVE_TORQUE_TOL).contains(&relative_rms)
        && max_apm.is_finite()
        && max_apm >= 0.0
        && rms_apm.is_finite()
        && rms_apm >= 0.0
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn nep_mode_certificate_is_valid(
    parameters: &fullmag_ir::DispersiveNepParametersIR,
    mode: &fullmag_fem_sys::fullmag_fem_dispersive_nep_mode_certificate_v1,
    omega: [f64; 2],
    block_residual: f64,
) -> bool {
    use std::f64::consts::TAU;

    // Mirror solve_dispersive_nep's public v1 acceptance gates. Only at Gamma
    // are the coefficients in this single Bloch sector necessarily real.
    let flags = if parameters.k_vector == [0.0; 3] {
        fullmag_fem_sys::FULLMAG_FEM_DISPERSIVE_NEP_CERT_ALL
    } else {
        fullmag_fem_sys::FULLMAG_FEM_DISPERSIVE_NEP_CERT_ALL
            & !fullmag_fem_sys::FULLMAG_FEM_DISPERSIVE_NEP_CERT_REAL_SYMMETRY
    };
    let [re, im] = omega;
    let tol = parameters.backward_error_tol;
    (TAU * parameters.frequency_min_hz..=TAU * parameters.frequency_max_hz).contains(&re)
        && im.is_finite()
        && im >= -1.0e-12 * re.abs().max(1.0)
        && (0.0..=tol).contains(&mode.backward_error)
        && (0.0..=tol).contains(&mode.acoustic_backward_error)
        && (0.0..=tol.min(1.0e-8)).contains(&block_residual)
        && (1.0e-10..=1.0).contains(&mode.pole_separation)
        && (parameters.min_magnetic_participation..=1.0).contains(&mode.magnetic_participation)
        && mode.flags == flags
        && mode.reserved == 0
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native", test))]
fn nep_mode_fields_are_valid(
    fields: &[f64],
    nodes: usize,
    pairs: &[fullmag_ir::MeshPeriodicNodePairIR],
) -> bool {
    if nodes.checked_mul(10) != Some(fields.len()) || fields.iter().any(|v| !v.is_finite()) {
        return false;
    }
    let (q, u) = fields.split_at(4 * nodes);
    // NEP exports the periodic envelopes. The carrier phase is already
    // in the weak derivative and must not be applied again at a seam.
    q.iter().any(|v| *v != 0.0)
        && pairs.iter().all(|pair| {
            let a = pair.node_a as usize;
            let b = pair.node_b as usize;
            a < nodes
                && b < nodes
                && q[4 * a..4 * a + 4] == q[4 * b..4 * b + 4]
                && u[6 * a..6 * a + 6] == u[6 * b..6 * b + 6]
        })
}

/// A NEP stage borrows the coupled FEM assembly, not the linear study's
/// execution lane. Check the same carrier before selection and execution.
pub(crate) fn checked_plan<'a>(
    problem: &'a ProblemIR,
    plan: &'a ExecutionPlanIR,
) -> Result<
    (
        &'a fullmag_ir::DispersiveNepParametersIR,
        &'a fullmag_ir::FemEigenPlanIR,
    ),
    RunError,
> {
    use fullmag_ir::{BackendPlanIR, EigenTargetIR, ExecutionPrecision, KSamplingIR, StudyIR};

    let error = |message: String| RunError { message };
    let StudyIR::DispersiveNep { nep, .. } = &problem.study else {
        return Err(error(
            "Dispersive NEP execution requires a dispersive_nep study".into(),
        ));
    };
    nep.validate().map_err(|errors| error(errors.join("\n")))?;
    let BackendPlanIR::FemEigen(fem) = &plan.backend_plan else {
        return Err(error(
            "Dispersive NEP requires the coupled FEM spectral plan".into(),
        ));
    };
    if plan.common.resolved_backend != fullmag_ir::BackendTarget::Fem
        || plan.provenance.fem_eigen_execution_resolution.is_some()
        || problem.backend_policy.execution_precision != ExecutionPrecision::Double
        || fem.precision != ExecutionPrecision::Double
        || !fem.include_mechanics
        || fem.mechanical_plan.is_none()
        || fem.operator.kind != fullmag_ir::EigenOperatorIR::Full2x2
        || fem.operator.include_demag != fem.enable_demag
        || fem.damping_policy != fullmag_ir::EigenDampingPolicyIR::Include
        || fem.target
            != (EigenTargetIR::FrequencyWindow {
                frequency_min_hz: nep.frequency_min_hz,
                frequency_max_hz: nep.frequency_max_hz,
            })
        || !matches!(
            fem.k_sampling.as_ref(),
            Some(KSamplingIR::Single { k_vector }) if *k_vector == nep.k_vector
        )
        || fem.fe_order != 1
        || fem.count != nep.max_candidates
        || !fullmag_plan::dispersive_nep_binding_matches(problem, plan)?
    {
        return Err(error(
            "Dispersive NEP requires a matching native FEM CPU P1 FP64 plan; fallback=none".into(),
        ));
    }
    Ok((nep, fem))
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub fn run_dispersive_nep(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    output_dir: &Path,
    interrupt: Option<&AtomicBool>,
) -> Result<RunResult, RunError> {
    use crate::autosave_zarr::{write_bytes_atomic, write_json_atomic};
    use crate::fem::magnon_polaron::{
        build_fem_plan_from_eigen, load_and_validate_equilibrium_u0, magnetization_aos_to_soa,
        resolve_periodic_axis_mask, validate_coupled_spectral_feature_support,
    };
    use crate::native_fem::{NativeCoupledMagnonPolaronRequest, NativeFemBackend};
    use crate::types::RunStatus;
    use fullmag_ir::{
        DispersiveNepEquilibriumIR, MagnetostaticBoundaryConditionIR, ResolvedFemDemagIR,
        StageCompletionIR,
    };
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::{f64::consts::TAU, fs, sync::atomic::Ordering};

    let error = |message: String| RunError { message };
    let (nep, fem) = checked_plan(problem, plan)?;
    let requested = crate::solver_runtime::selection::effective_fem_device_request(problem);
    if !matches!(requested.as_str(), "auto" | "cpu") {
        return Err(error(format!(
            "Dispersive NEP requires native FEM CPU, got '{requested}'; fallback=none"
        )));
    }
    let stopped = || interrupt.is_some_and(|flag| flag.load(Ordering::Relaxed));
    let cancelled = || RunResult {
        status: RunStatus::Cancelled,
        steps: Vec::new(),
        final_magnetization: fem.equilibrium_magnetization.clone(),
        completion: None,
    };
    if stopped() {
        return Ok(cancelled());
    }
    let mech = fem
        .mechanical_plan
        .as_ref()
        .ok_or_else(|| error("NEP resolved elastic layer is missing".into()))?;
    let eq = fem
        .equilibrium_mechanics
        .as_ref()
        .ok_or_else(|| error("NEP requires a certified equilibrium displacement".into()))?;
    if eq.u0_sha256.is_none()
        || (nep.equilibrium_source == DispersiveNepEquilibriumIR::Relax && eq.producer.is_none())
    {
        return Err(error("NEP requires pinned equilibrium displacement and a solved quasistatic producer for equilibrium_source='relax'".into()));
    }
    crate::mechanical_equilibrium::verify_consumer(eq, &fem.equilibrium_magnetization, || {
        crate::mechanical_equilibrium::fem_domain(
            &fem.mesh,
            &fem.object_segments,
            &fem.mesh_parts,
            mech,
        )
    })?;
    let n_parent = fem.mesh.nodes.len();
    let (u0, equilibrium) = load_and_validate_equilibrium_u0(eq, n_parent, "dispersive_nep")?;
    validate_coupled_spectral_feature_support(
        "dispersive_nep",
        fem.fe_order,
        fem.enable_demag,
        fem.demag_realization,
        fem.interfacial_dmi,
        fem.bulk_dmi,
        mech,
    )?;
    let periodic_axis_mask = resolve_periodic_axis_mask(
        &fem.spin_wave_bc,
        &fem.mesh,
        fem.magnetostatic_bc,
        mech,
        false,
    )?;
    if nep
        .k_vector
        .iter()
        .enumerate()
        .any(|(axis, component)| *component != 0.0 && periodic_axis_mask & (1 << axis) == 0)
    {
        return Err(error(
            "Dispersive NEP k_vector lies outside the resolved periodic axes".into(),
        ));
    }
    if periodic_axis_mask != 0 && fem.enable_demag {
        let expected_boundary = if nep.k_vector == [0.0; 3] {
            MagnetostaticBoundaryConditionIR::PeriodicAirboxK0
        } else {
            MagnetostaticBoundaryConditionIR::FloquetAirbox
        };
        if periodic_axis_mask == 0x7
            || fem.demag_realization != Some(ResolvedFemDemagIR::PoissonDirichlet)
            || fem.magnetostatic_bc != expected_boundary
            || fem
                .air_box_config
                .as_ref()
                .and_then(|airbox| airbox.bc_kind.as_deref())
                != Some("dirichlet")
        {
            return Err(error(
                "Dispersive NEP periodic magnetostatics requires the resolved Dirichlet airbox and the boundary of the requested Bloch sector; fallback=none".into(),
            ));
        }
    }
    if fem.equilibrium_magnetization.len() != n_parent || u0.len() != 3 * n_parent {
        return Err(error(
            "Dispersive NEP equilibrium does not match the parent mesh".into(),
        ));
    }
    if periodic_axis_mask != 0 {
        // The reused equilibrium is periodic at Gamma. Its perturbations
        // take the Bloch phase only in the spectral solve.
        let u_scale = u0.iter().map(|value| value.abs()).fold(0.0_f64, f64::max);
        for pair in &fem.mesh.periodic_node_pairs {
            let a = pair.node_a as usize;
            let b = pair.node_b as usize;
            if a >= n_parent || b >= n_parent {
                return Err(error(
                    "Invalid periodic node pair in the FEM NEP plan".into(),
                ));
            }
            let m_a = fem.equilibrium_magnetization[a];
            let m_b = fem.equilibrium_magnetization[b];
            let matches_gamma = (0..3).all(|component| {
                (m_a[component] - m_b[component]).abs() <= 1.0e-8
                    && (u0[3 * a + component] - u0[3 * b + component]).abs() <= 1.0e-8 * u_scale
            });
            if !matches_gamma {
                return Err(error(format!(
                    "Dispersive NEP equilibrium violates the Gamma seam '{}' at nodes {a} and {b}",
                    pair.pair_id
                )));
            }
        }
    }
    let fem_plan = build_fem_plan_from_eigen(fem, mech, false);
    let mut backend = NativeFemBackend::create_for_coupled_spectral(&fem_plan)?;
    let m0 = magnetization_aos_to_soa(&fem.equilibrium_magnetization);
    let k = [nep.k_vector];
    let omega_min = TAU * nep.frequency_min_hz;
    let omega_max = TAU * nep.frequency_max_hz;
    let req = NativeCoupledMagnonPolaronRequest {
        mesh: &fem.mesh,
        mesh_parts: &fem.mesh_parts,
        fe_order: fem.fe_order,
        mech,
        m0_nodal_soa: &m0,
        u0_nodal: &u0,
        k_vectors_rad_per_m: &k,
        frequencies_hz: &[],
        target_omega_rad_s: omega_min + 0.5 * (omega_max - omega_min),
        omega_min_rad_s: omega_min,
        omega_max_rad_s: omega_max,
        modal_residual_tol: nep.backward_error_tol,
        requested_mode_count: nep.max_candidates,
        waveguide_2p5d_axis_z: false,
        include_damping: true,
        use_gpu: false,
        use_sylvester_inertia: false,
        periodic_axis_mask,
        susceptibility: false,
        h_rf_re_a_m: [0.0; 3],
        h_rf_im_a_m: [0.0; 3],
    };
    backend.set_interrupt_signal(interrupt)?;
    let solved = backend.solve_dispersive_nep(&req, nep);
    let clear = backend.set_interrupt_signal(None);
    if stopped() {
        return Ok(cancelled());
    }
    clear?;
    let solved = solved?;
    let cert = solved
        .dispersive_nep
        .as_ref()
        .ok_or_else(|| error("Missing original NEP certificate".into()))?;
    if !equilibrium_torque_certificate_is_valid(
        cert.equilibrium_max_torque_apm,
        cert.equilibrium_rms_torque_apm,
        cert.equilibrium_rms_relative_torque,
    ) {
        return Err(error(format!(
            "Invalid NEP equilibrium torque certificate (max={} A/m, RMS={} A/m, relative RMS={}, limit={STATIC_RELATIVE_TORQUE_TOL})",
            cert.equilibrium_max_torque_apm, cert.equilibrium_rms_torque_apm, cert.equilibrium_rms_relative_torque
        )));
    }

    let mut modes = Vec::with_capacity(cert.modes.len());
    let mut max_backward_error = 0.0_f64;
    let stride = solved.stride_doubles;
    if n_parent.checked_mul(10) != Some(stride) || stride == 0 {
        return Err(error(
            "Native FEM returned an invalid NEP mode stride".into(),
        ));
    }
    let envelope_pairs = if periodic_axis_mask != 0 {
        fem.mesh.periodic_node_pairs.as_slice()
    } else {
        &[]
    };
    for (index, mode) in cert.modes.iter().enumerate() {
        let w_re = solved.omega_re_rad_s[index];
        let w_im = solved.omega_im_rad_s[index];
        let block_residual = solved.max_block_residual[index];
        let fields = &solved.modes_q_u_re_im[index * stride..(index + 1) * stride];
        if !nep_mode_certificate_is_valid(nep, mode, [w_re, w_im], block_residual)
            || !nep_mode_fields_are_valid(fields, n_parent, envelope_pairs)
        {
            return Err(error(format!(
                "Native FEM returned an invalid original NEP certificate for mode {index}"
            )));
        }
        max_backward_error = max_backward_error.max(mode.backward_error);
        modes.push(json!({
            "mode_index": index, "frequency_hz": w_re / TAU, "omega_rad_s": [w_re, w_im],
            "decay_rate_per_s": w_im,
            "magnetic_participation": mode.magnetic_participation,
            "schur_backward_error": mode.backward_error, "acoustic_backward_error": mode.acoustic_backward_error,
            "acoustic_pole_separation": mode.pole_separation, "max_block_residual": block_residual,
            "certificate_flags": mode.flags,
        }));
    }
    let result_dir = output_dir.join("dispersive_nep");
    fs::create_dir_all(output_dir).map_err(|e| error(e.to_string()))?;
    fs::create_dir(&result_dir).map_err(|e| error(e.to_string()))?;
    let fields = result_dir.join("mode_fields.zarr");
    let spatial_representation = if periodic_axis_mask == 0 {
        "finite_domain"
    } else {
        "periodic_bloch_envelope"
    };
    fs::create_dir(&fields).map_err(|e| error(e.to_string()))?;
    write_json_atomic(
        &fields.join(".zarray"),
        &json!({
            "zarr_format": 2, "shape": [modes.len(), stride], "chunks": [1, stride],
            "dtype": "<f8", "compressor": null, "fill_value": null, "order": "C",
            "filters": null, "dimension_separator": ".",
        }),
    )
    .map_err(error)?;
    write_json_atomic(
        &fields.join(".zattrs"),
        &json!({
            "_ARRAY_DIMENSIONS": ["mode", "component"],
            "node_count": n_parent, "complex_layout": "re_im",
            "spatial_representation": spatial_representation, "k_vector_rad_per_m": nep.k_vector,
            "tangent_q": {"offset": 0, "shape": [n_parent, 2, 2], "unit": "1"},
            "displacement_u": {"offset": 4 * n_parent, "shape": [n_parent, 3, 2], "unit": "m"},
        }),
    )
    .map_err(error)?;
    for (index, values) in solved
        .modes_q_u_re_im
        .chunks_exact(stride)
        .take(modes.len())
        .enumerate()
    {
        let bytes: Vec<_> = values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        write_bytes_atomic(&fields.join(format!("{index}.0")), &bytes).map_err(error)?;
    }
    // Persist the bytes used for the digest, as the orbit stages do.
    // Previously a second serialization added whitespace to the descriptor.
    let resolved_plan_bytes = fullmag_ir::canonical_ir_json_bytes(
        &serde_json::to_value(fem).map_err(|e| error(e.to_string()))?,
    )
    .map_err(|e| error(e.to_string()))?;
    let resolved_plan_sha256 = format!("{:x}", Sha256::digest(&resolved_plan_bytes));
    write_bytes_atomic(
        &result_dir.join("resolved_fem_nep_plan.json"),
        &resolved_plan_bytes,
    )
    .map_err(error)?;
    write_json_atomic(&result_dir.join("spectrum.json"), &json!({
        "schema_version": "fullmag.dispersive_nep.v1",
        "state": "completed", "requested_device": requested, "resolved_device": "cpu",
        "resolved_backend": "fem", "resolved_precision": "double", "parameters": nep,
        "resolved_engine": "slepc_real_eps_rational", "resolved_plan_sha256": resolved_plan_sha256,
        "resolved_plan_descriptor": "resolved_fem_nep_plan.json",
        "evolution_convention": "exp(+i*omega*t)",
        "spatial_representation": spatial_representation, "periodic_axis_mask": periodic_axis_mask,
        "bloch_phase_convention": fem.spin_wave_bc.phase_convention(),
        "demagnetization": fem.enable_demag.then(|| json!({
            "realization": fem.demag_realization,
            "magnetostatic_bc": fem.magnetostatic_bc,
            "static_k_rad_per_m": [0.0, 0.0, 0.0],
            "dynamic_k_rad_per_m": nep.k_vector,
            "airbox_boundary": fem.air_box_config.as_ref().and_then(|airbox| airbox.bc_kind.as_deref()),
        })),
        "selection": "bounded_eigensolver_candidates_in_frequency_window",
        "equilibrium": equilibrium, "equilibrium_max_torque_a_per_m": cert.equilibrium_max_torque_apm,
        "equilibrium_rms_torque_a_per_m": cert.equilibrium_rms_torque_apm,
        "equilibrium_rms_relative_torque": cert.equilibrium_rms_relative_torque,
        "candidate_count": cert.candidates_found, "rejected_candidate_count": cert.candidates_rejected,
        "mode_fields": "mode_fields.zarr", "modes": modes,
    })).map_err(error)?;
    Ok(RunResult {
        status: RunStatus::Completed,
        steps: Vec::new(),
        final_magnetization: fem.equilibrium_magnetization.clone(),
        completion: Some(StageCompletionIR {
            status: "completed".into(),
            converged: true,
            reason: None,
            metric: None,
            metric_name: Some("maximum_original_nep_backward_error".into()),
            metric_value: (!modes.is_empty()).then_some(max_backward_error),
            threshold: Some(nep.backward_error_tol),
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::equilibrium_torque_certificate_is_valid;

    #[test]
    fn dispersive_nep_uses_periodic_envelopes_for_both_complex_mode_fields() {
        let pairs = [fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "x".into(),
            node_a: 0,
            node_b: 1,
        }];
        let valid = |values: &[f64]| super::nep_mode_fields_are_valid(values, 3, &pairs);
        let mut fields = [0.0; 30];
        assert!(!valid(&fields));
        fields[1] = 2.0;
        fields[5] = 2.0;
        fields[17] = 1.0e-12;
        fields[23] = 1.0e-12;
        assert!(valid(&fields));
        assert!(!valid(&fields[..29]));
        for (index, value) in [(1, -2.0), (23, -1.0e-12), (25, f64::NAN)] {
            let mut corrupted = fields;
            corrupted[index] = value;
            assert!(!valid(&corrupted));
        }
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    #[test]
    fn dispersive_nep_modes_must_meet_the_native_thresholds() {
        use fullmag_fem_sys::fullmag_fem_dispersive_nep_mode_certificate_v1 as Mode;

        let mut params: fullmag_ir::DispersiveNepParametersIR = serde_json::from_value(
            serde_json::json!({"frequency_min_hz": 1.0, "frequency_max_hz": 1.0e9}),
        )
        .unwrap();
        let mode = Mode {
            flags: fullmag_fem_sys::FULLMAG_FEM_DISPERSIVE_NEP_CERT_ALL,
            magnetic_participation: 0.5,
            pole_separation: 1.0e-10,
            ..Mode::default()
        };
        let valid = |params: &_, mode: &_, im, residual| {
            super::nep_mode_certificate_is_valid(params, mode, [1.0e9, im], residual)
        };
        assert!(valid(&params, &mode, -1.0e-3, 1.0e-8));
        assert!(!valid(&params, &mode, -2.0e-3, 0.0));
        for invalid in [
            Mode {
                pole_separation: 1.0e-12,
                ..mode
            },
            Mode {
                pole_separation: f64::INFINITY,
                ..mode
            },
            Mode {
                acoustic_backward_error: -1.0,
                ..mode
            },
            Mode {
                backward_error: f64::NAN,
                ..mode
            },
            Mode {
                magnetic_participation: 1.1,
                ..mode
            },
            Mode {
                reserved: 1,
                ..mode
            },
        ] {
            assert!(!valid(&params, &invalid, 0.0, 0.0));
        }
        params.backward_error_tol = 1.0e-4;
        assert!(!valid(&params, &mode, 0.0, 2.0e-8));
        params.backward_error_tol = 1.0e-10;
        assert!(!valid(&params, &mode, 0.0, 2.0e-10));
        params.k_vector[0] = -1.0e6;
        assert!(!valid(&params, &mode, 0.0, 0.0));
        let bloch = Mode {
            flags: mode.flags & !fullmag_fem_sys::FULLMAG_FEM_DISPERSIVE_NEP_CERT_REAL_SYMMETRY,
            ..mode
        };
        assert!(valid(&params, &bloch, 0.0, 0.0));
    }

    #[test]
    fn nep_equilibrium_torque_certificate_rejects_negative_or_nonfinite_norms() {
        assert!(equilibrium_torque_certificate_is_valid(0.0, 0.0, 1.0e-7));
        assert!(!equilibrium_torque_certificate_is_valid(-1.0, 0.0, 1.0e-7));
        assert!(!equilibrium_torque_certificate_is_valid(1.0, -1.0, 1.0e-7));
        assert!(!equilibrium_torque_certificate_is_valid(
            f64::NAN,
            1.0,
            1.0e-7
        ));
        assert!(!equilibrium_torque_certificate_is_valid(
            1.0,
            1.0,
            f64::INFINITY
        ));
    }
}

#[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
pub fn run_dispersive_nep(
    _: &ProblemIR,
    _: &ExecutionPlanIR,
    _: &Path,
    _: Option<&AtomicBool>,
) -> Result<RunResult, RunError> {
    Err(RunError {
        message: "dispersive_nep requires a native FEM CPU build with SLEPc".into(),
    })
}
