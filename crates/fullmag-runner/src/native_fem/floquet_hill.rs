//! Safe binding for the bounded native FEM Fourier–Hill solver.
use super::{ffi, NativeFemBackend, RunError};
use serde::Serialize;
use std::{
    ffi::{c_void, CStr},
    mem::size_of,
    sync::atomic::AtomicBool,
};

const HILL_RTOL: f64 = 1.0e-8;
const REFINEMENT_RTOL: f64 = 1.0e-5;
const REPLICA_RTOL: f64 = 1.0e-5;
const OUTER_FRACTION: f64 = 1.0e-3;
// Keep this equal to the growth-cluster relative width in solve_dense_spectrum.
const GROWTH_CLUSTER_RTOL: f64 = 1.0e-8;

fn waveguide_floquet_error(message: impl Into<String>) -> RunError {
    RunError {
        message: message.into(),
    }
}

pub(crate) struct FloquetOrbitOptions {
    pub phase_count: usize,
    pub angular_frequency_rad_s: f64,
    pub autonomous: bool,
    pub source_residual_tolerance: f64,
    pub rf_cos_a_per_m: [f64; 3],
    pub rf_sin_a_per_m: [f64; 3],
    pub hill_harmonics: u32,
    pub num_exponents: u32,
    pub goldstone_multiplier_tol: f64,
}

#[derive(Serialize)]
pub(crate) struct FloquetSpectrum {
    exponents_per_s: Vec<[f64; 2]>,
    multipliers: Vec<[f64; 2]>,
    max_growth_per_s: f64,
    growth_sign_resolution_per_s: f64,
    leading_exponent_sign: &'static str,
    pub max_backward_error: f64,
    orbit_relative_gilbert_residual: f64,
    spectrum_refinement_relative_error: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    replica_shift_relative_error: Option<f64>,
    maximum_outer_harmonic_fraction: f64,
    goldstone_multiplier_distance: Option<f64>,
    hill_harmonics: u32,
    refinement_hill_harmonics: u32,
    operator_phase_count: u32,
    active_node_count: u64,
    complex_matrix_dimension: u64,
    field_evaluations: u64,
}

fn classify_growth_sign(
    growth_per_s: f64,
    omega: f64,
    relative_spectral_error: f64,
) -> (&'static str, f64) {
    // When the requested count cuts a near-tied cluster, ordering by frequency
    // can omit its greatest real part. Include the full tie width in the sign resolution.
    let resolution_per_s = omega * relative_spectral_error + omega.max(1.0) * GROWTH_CLUSTER_RTOL;
    let sign = if growth_per_s > resolution_per_s {
        "positive"
    } else if growth_per_s < -resolution_per_s {
        "negative"
    } else {
        "near_neutral"
    };
    (sign, resolution_per_s)
}

#[cfg(test)]
mod tests {
    use super::classify_growth_sign;

    #[test]
    fn growth_sign_resolves_near_tied_cutoff() {
        let omega = 1.0e9;
        let relative_spectral_error = 1.0e-10;
        assert_eq!(
            classify_growth_sign(-5.0, omega, relative_spectral_error).0,
            "near_neutral"
        );
        assert_eq!(
            classify_growth_sign(-11.0, omega, relative_spectral_error).0,
            "negative"
        );
        assert_eq!(
            classify_growth_sign(11.0, omega, relative_spectral_error).0,
            "positive"
        );
    }
}

impl NativeFemBackend {
    pub(crate) fn solve_periodic_bloch_floquet_hill(
        &mut self,
        orbit: &[[f64; 3]],
        options: &FloquetOrbitOptions,
        modulation_q_xyz_rad_per_m: [f64; 3],
        expected_bloch_demag: bool,
        interrupt: Option<&AtomicBool>,
    ) -> Result<FloquetSpectrum, RunError> {
        let invalid = |message: &str| RunError {
            message: message.to_string(),
        };
        let node_count = self.magnetic_node_mask.len();
        let active_node_count = self
            .magnetic_node_mask
            .iter()
            .filter(|&&active| active)
            .count();
        if self.is_gpu_device
            || options.autonomous
            || options.rf_cos_a_per_m == [0.0; 3] && options.rf_sin_a_per_m == [0.0; 3]
            || active_node_count == 0
            || options.phase_count.checked_mul(node_count) != Some(orbit.len())
            || modulation_q_xyz_rad_per_m.iter().any(|q| !q.is_finite())
        {
            return Err(invalid(
                "periodic Bloch Floquet requires a finite signed Q, driven orbit, nonzero RF pump and native CPU context",
            ));
        }
        let size = 2 * options.num_exponents as usize;
        let mut mu = vec![0.0; size];
        let mut rho = vec![0.0; size];
        let mut cert = ffi::fullmag_fem_floquet_hill_certificate_v1::default();
        let (interrupt_poll, interrupt_user_data) =
            interrupt.map_or((None, std::ptr::null_mut()), |flag| {
                (
                    Some(
                        Self::poll_atomic_interrupt_flag
                            as unsafe extern "C" fn(*mut c_void) -> i32,
                    ),
                    flag as *const AtomicBool as *mut c_void,
                )
            });
        let request = ffi::fullmag_fem_floquet_hill_request_v1 {
            abi_version: ffi::FULLMAG_FEM_FLOQUET_HILL_ABI_V1,
            struct_size: size_of::<ffi::fullmag_fem_floquet_hill_request_v1>() as u32,
            orbit_kind: ffi::FULLMAG_FEM_FLOQUET_HILL_ORBIT_DRIVEN_2B,
            hill_harmonics: options.hill_harmonics,
            num_exponents: options.num_exponents,
            reserved: 0,
            phase_count: options.phase_count as u64,
            node_count: node_count as u64,
            active_node_count: active_node_count as u64,
            orbit_m_xyz: orbit.as_ptr().cast(),
            orbit_len: orbit.len() as u64 * 3,
            angular_frequency_rad_s: options.angular_frequency_rad_s,
            drive_cos_a_per_m_xyz: options.rf_cos_a_per_m,
            drive_sin_a_per_m_xyz: options.rf_sin_a_per_m,
            orbit_residual_rtol: options.source_residual_tolerance,
            hill_residual_rtol: HILL_RTOL,
            replica_convergence_rtol: REFINEMENT_RTOL,
            replica_shift_rtol: REPLICA_RTOL,
            max_outer_harmonic_fraction: OUTER_FRACTION,
            goldstone_multiplier_tol: options.goldstone_multiplier_tol,
            interrupt_poll,
            interrupt_user_data,
        };
        let status = unsafe {
            ffi::fullmag_fem_backend_solve_periodic_floquet_hill_v1(
                self.handle,
                &request,
                modulation_q_xyz_rad_per_m.as_ptr(),
                mu.as_mut_ptr(),
                mu.len() as u64,
                rho.as_mut_ptr(),
                rho.len() as u64,
                &mut cert,
            )
        };
        if status != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or(
                "Native FEM periodic-cell Bloch Fourier–Hill stability solve failed",
            ));
        }
        let count = cert.exponent_count as usize;
        let demag_flag = if expected_bloch_demag {
            ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_BLOCH_DEMAG
        } else {
            0
        };
        let required_flags =
            0x0f | ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_CELL_BLOCH | demag_flag;
        if cert.abi_version != ffi::FULLMAG_FEM_FLOQUET_HILL_ABI_V1
            || cert.struct_size as usize
                != size_of::<ffi::fullmag_fem_floquet_hill_certificate_v1>()
            || cert.flags != required_flags
            || !(1..=options.num_exponents as usize).contains(&count)
            || cert.active_node_count != request.active_node_count
            || cert.hill_harmonics != request.hill_harmonics
            || cert.refinement_hill_harmonics <= cert.hill_harmonics
            || !(0.0..=options.source_residual_tolerance)
                .contains(&cert.relative_gilbert_residual)
            || !(0.0..=HILL_RTOL).contains(&cert.maximum_hill_relative_residual)
            || !(0.0..=REFINEMENT_RTOL).contains(&cert.spectrum_refinement_relative_error)
            || !(0.0..=REPLICA_RTOL).contains(&cert.replica_shift_relative_error)
            || !(0.0..=OUTER_FRACTION).contains(&cert.maximum_outer_harmonic_fraction)
            || cert.goldstone_multiplier_distance != -1.0
            || mu[..2 * count]
                .iter()
                .chain(&rho[..2 * count])
                .any(|value| !value.is_finite())
        {
            return Err(invalid(
                "Native FEM returned an invalid periodic Bloch Floquet certificate",
            ));
        }
        let exponents_per_s: Vec<_> = mu[..2 * count]
            .chunks_exact(2)
            .map(|pair| [pair[0], pair[1]])
            .collect();
        let multipliers = rho[..2 * count]
            .chunks_exact(2)
            .map(|pair| [pair[0], pair[1]])
            .collect();
        let max_growth_per_s = exponents_per_s
            .iter()
            .map(|pair| pair[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let relative_spectral_error = cert
            .spectrum_refinement_relative_error
            .max(cert.replica_shift_relative_error)
            .max(cert.maximum_hill_relative_residual)
            .max(cert.relative_gilbert_residual);
        let (leading_exponent_sign, growth_sign_resolution_per_s) = classify_growth_sign(
            max_growth_per_s,
            options.angular_frequency_rad_s,
            relative_spectral_error,
        );
        Ok(FloquetSpectrum {
            exponents_per_s,
            multipliers,
            max_growth_per_s,
            growth_sign_resolution_per_s,
            leading_exponent_sign,
            max_backward_error: cert.maximum_hill_relative_residual,
            orbit_relative_gilbert_residual: cert.relative_gilbert_residual,
            spectrum_refinement_relative_error: cert.spectrum_refinement_relative_error,
            replica_shift_relative_error: Some(cert.replica_shift_relative_error),
            maximum_outer_harmonic_fraction: cert.maximum_outer_harmonic_fraction,
            goldstone_multiplier_distance: None,
            hill_harmonics: cert.hill_harmonics,
            refinement_hill_harmonics: cert.refinement_hill_harmonics,
            operator_phase_count: cert.operator_phase_count,
            active_node_count: cert.active_node_count,
            complex_matrix_dimension: cert.complex_matrix_dimension,
            field_evaluations: cert.field_sample_count,
        })
    }

    pub(crate) fn solve_floquet_hill(
        &mut self,
        orbit: &[[f64; 3]],
        options: &FloquetOrbitOptions,
        interrupt: Option<&AtomicBool>,
    ) -> Result<FloquetSpectrum, RunError> {
        let invalid = |message: &str| RunError {
            message: message.to_string(),
        };
        let node_count = self.magnetic_node_mask.len();
        let active_node_count = self
            .magnetic_node_mask
            .iter()
            .filter(|&&active| active)
            .count();
        if self.is_gpu_device
            || active_node_count == 0
            || options.phase_count.checked_mul(node_count) != Some(orbit.len())
        {
            return Err(invalid(
                "Floquet input must match the dense orbit mesh and native CPU context",
            ));
        }
        let size = 2 * options.num_exponents as usize;
        let mut mu = vec![0.0; size];
        let mut rho = vec![0.0; size];
        let mut cert = ffi::fullmag_fem_floquet_hill_certificate_v1::default();
        let (interrupt_poll, interrupt_user_data) =
            interrupt.map_or((None, std::ptr::null_mut()), |flag| {
                (
                    Some(
                        Self::poll_atomic_interrupt_flag
                            as unsafe extern "C" fn(*mut c_void) -> i32,
                    ),
                    flag as *const AtomicBool as *mut c_void,
                )
            });
        let request = ffi::fullmag_fem_floquet_hill_request_v1 {
            abi_version: ffi::FULLMAG_FEM_FLOQUET_HILL_ABI_V1,
            struct_size: size_of::<ffi::fullmag_fem_floquet_hill_request_v1>() as u32,
            orbit_kind: if options.autonomous {
                ffi::FULLMAG_FEM_FLOQUET_HILL_ORBIT_CONSERVATIVE_2A
            } else {
                ffi::FULLMAG_FEM_FLOQUET_HILL_ORBIT_DRIVEN_2B
            },
            hill_harmonics: options.hill_harmonics,
            num_exponents: options.num_exponents,
            reserved: 0,
            phase_count: options.phase_count as u64,
            node_count: node_count as u64,
            active_node_count: active_node_count as u64,
            orbit_m_xyz: orbit.as_ptr().cast(),
            orbit_len: orbit.len() as u64 * 3,
            angular_frequency_rad_s: options.angular_frequency_rad_s,
            drive_cos_a_per_m_xyz: options.rf_cos_a_per_m,
            drive_sin_a_per_m_xyz: options.rf_sin_a_per_m,
            orbit_residual_rtol: options.source_residual_tolerance,
            hill_residual_rtol: HILL_RTOL,
            replica_convergence_rtol: REFINEMENT_RTOL,
            replica_shift_rtol: REPLICA_RTOL,
            max_outer_harmonic_fraction: OUTER_FRACTION,
            goldstone_multiplier_tol: options.goldstone_multiplier_tol,
            interrupt_poll,
            interrupt_user_data,
        };
        // The backend exclusively owns its field workspace during the call.
        let status = unsafe {
            ffi::fullmag_fem_backend_solve_floquet_hill_v1(
                self.handle,
                &request,
                mu.as_mut_ptr(),
                mu.len() as u64,
                rho.as_mut_ptr(),
                rho.len() as u64,
                &mut cert,
            )
        };
        if status != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("Native FEM Fourier–Hill stability solve failed"));
        }
        let count = cert.exponent_count as usize;
        let required_flags = if options.autonomous { 0x3f } else { 0x0f };
        let goldstone = options
            .autonomous
            .then_some(cert.goldstone_multiplier_distance);
        if cert.abi_version != ffi::FULLMAG_FEM_FLOQUET_HILL_ABI_V1
            || cert.struct_size as usize
                != size_of::<ffi::fullmag_fem_floquet_hill_certificate_v1>()
            || cert.flags != required_flags
            || !(1..=options.num_exponents as usize).contains(&count)
            || cert.active_node_count != request.active_node_count
            || cert.hill_harmonics != request.hill_harmonics
            || cert.refinement_hill_harmonics <= cert.hill_harmonics
            || !(0.0..=options.source_residual_tolerance).contains(&cert.relative_gilbert_residual)
            || !(0.0..=HILL_RTOL).contains(&cert.maximum_hill_relative_residual)
            || !(0.0..=REFINEMENT_RTOL).contains(&cert.spectrum_refinement_relative_error)
            || !(0.0..=REPLICA_RTOL).contains(&cert.replica_shift_relative_error)
            || !(0.0..=OUTER_FRACTION).contains(&cert.maximum_outer_harmonic_fraction)
            || goldstone.is_some_and(|distance| {
                !(0.0..=options.goldstone_multiplier_tol).contains(&distance)
            })
            || mu[..2 * count]
                .iter()
                .chain(&rho[..2 * count])
                .any(|value| !value.is_finite())
        {
            return Err(invalid(
                "Native FEM returned an invalid Floquet certificate",
            ));
        }
        let exponents_per_s: Vec<_> = mu[..2 * count]
            .chunks_exact(2)
            .map(|p| [p[0], p[1]])
            .collect();
        let multipliers = rho[..2 * count]
            .chunks_exact(2)
            .map(|p| [p[0], p[1]])
            .collect();
        let max_growth_per_s = exponents_per_s
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let relative_spectral_error = cert
            .spectrum_refinement_relative_error
            .max(cert.replica_shift_relative_error)
            .max(cert.maximum_hill_relative_residual)
            .max(cert.relative_gilbert_residual);
        let (leading_exponent_sign, growth_sign_resolution_per_s) = classify_growth_sign(
            max_growth_per_s,
            options.angular_frequency_rad_s,
            relative_spectral_error,
        );
        Ok(FloquetSpectrum {
            exponents_per_s,
            multipliers,
            max_growth_per_s,
            growth_sign_resolution_per_s,
            leading_exponent_sign,
            max_backward_error: cert.maximum_hill_relative_residual,
            orbit_relative_gilbert_residual: cert.relative_gilbert_residual,
            spectrum_refinement_relative_error: cert.spectrum_refinement_relative_error,
            replica_shift_relative_error: Some(cert.replica_shift_relative_error),
            maximum_outer_harmonic_fraction: cert.maximum_outer_harmonic_fraction,
            goldstone_multiplier_distance: goldstone,
            hill_harmonics: cert.hill_harmonics,
            refinement_hill_harmonics: cert.refinement_hill_harmonics,
            operator_phase_count: cert.operator_phase_count,
            active_node_count: cert.active_node_count,
            complex_matrix_dimension: cert.complex_matrix_dimension,
            field_evaluations: cert.field_sample_count,
        })
    }

    pub(crate) fn solve_waveguide_floquet_hill(
        plan: &fullmag_ir::FemWaveguideOrbitPlanIR,
        orbit_parameters: &fullmag_ir::NonlinearOrbitParametersIR,
        orbit: &[[f64; 3]],
        options: &FloquetOrbitOptions,
        modulation_q_global_rad_per_m: [f64; 3],
        interrupt: Option<&AtomicBool>,
    ) -> Result<FloquetSpectrum, RunError> {
        if !options.autonomous
            || options.rf_cos_a_per_m != [0.0; 3]
            || options.rf_sin_a_per_m != [0.0; 3]
            || orbit_parameters.method != fullmag_ir::NonlinearOrbitMethodIR::TwBlochS2
            || orbit_parameters.regime != fullmag_ir::NonlinearOrbitRegimeIR::ConservativeNnm
            || options.phase_count != orbit_parameters.output_phase_count as usize
        {
            return Err(waveguide_floquet_error(
                "waveguide Floquet requires a conservative autonomous tw_bloch_s2 source",
            ));
        }
        let node_count = plan.nodes_uv_m.len();
        let triangle_count = plan.triangles.len();
        let phase_count = options.phase_count;
        let expected_values = phase_count
            .checked_mul(node_count)
            .ok_or_else(|| waveguide_floquet_error("waveguide Floquet dimensions overflow"))?;
        if node_count == 0
            || triangle_count == 0
            || plan.reference_m_xyz.len() != node_count
            || plan.magnetic_element_mask.len() != triangle_count
            || plan.ms_a_per_m_by_element.len() != triangle_count
            || plan.exchange_j_per_m_by_element.len() != triangle_count
            || plan.uniaxial_k1_j_per_m3_by_element.len() != triangle_count
            || plan.uniaxial_axis_xyz_by_element.len() != triangle_count
            || orbit.len() != expected_values
            || orbit.iter().flatten().any(|value| !value.is_finite())
        {
            return Err(waveguide_floquet_error(
                "waveguide Floquet orbit and exact carrier plan dimensions disagree",
            ));
        }
        if plan.wave_number_rad_per_m == 0.0 {
            return Err(waveguide_floquet_error(
                "waveguide Floquet requires a nonzero carrier wave number k0",
            ));
        }
        let frame = fullmag_ir::validate_waveguide_frame(plan.frame)
            .map_err(|error| waveguide_floquet_error(format!("invalid TW Floquet frame: {error}")))?;
        let signed_q = frame
            .project_global_k(modulation_q_global_rad_per_m)
            .map_err(|error| waveguide_floquet_error(format!("invalid TW Floquet modulation Q: {error}")))?
            .signed_k_rad_per_m();
        if !options.angular_frequency_rad_s.is_finite()
            || options.angular_frequency_rad_s <= 0.0
            || !(options.source_residual_tolerance > 0.0
                && options.source_residual_tolerance < 1.0)
            || !(1..=31).contains(&options.hill_harmonics)
            || !(1..=256).contains(&options.num_exponents)
        {
            return Err(waveguide_floquet_error("waveguide Floquet numerical controls are invalid"));
        }
        let mut active_nodes = vec![false; node_count];
        for (element, triangle) in plan.triangles.iter().enumerate() {
            if triangle.iter().any(|&node| node as usize >= node_count)
                || plan.magnetic_element_mask[element] > 1
            {
                return Err(waveguide_floquet_error("waveguide Floquet carrier has invalid triangle connectivity or magnetic mask"));
            }
            if plan.magnetic_element_mask[element] == 0 {
                continue;
            }
            for &node in triangle {
                let active = &mut active_nodes[node as usize];
                *active = true;
            }
        }
        let active_node_count = active_nodes.iter().filter(|&&active| active).count();
        if active_node_count == 0 {
            return Err(waveguide_floquet_error("waveguide Floquet carrier has no active magnetic nodes"));
        }
        let hill_size = (options.num_exponents as usize)
            .checked_mul(2)
            .ok_or_else(|| waveguide_floquet_error("waveguide Floquet output size overflow"))?;
        let orbit_len = u64::try_from(orbit.len())
            .ok()
            .and_then(|length| length.checked_mul(3))
            .ok_or_else(|| waveguide_floquet_error("waveguide Floquet orbit buffer size overflow"))?;
        let mut mu = vec![0.0; hill_size];
        let mut rho = vec![0.0; hill_size];
        let (interrupt_poll, interrupt_user_data) =
            interrupt.map_or((None, std::ptr::null_mut()), |flag| {
                (
                    Some(
                        NativeFemBackend::poll_atomic_interrupt_flag
                            as unsafe extern "C" fn(*mut c_void) -> i32,
                    ),
                    flag as *const AtomicBool as *mut c_void,
                )
            });
        // The source seed, reference magnetization and action target are
        // intentionally absent: the accepted dense orbit is the analysis state.
        let carrier = ffi::fullmag_fem_waveguide_orbit_request_v1 {
            abi_version: ffi::FULLMAG_FEM_WAVEGUIDE_ORBIT_ABI_V1,
            struct_size: size_of::<ffi::fullmag_fem_waveguide_orbit_request_v1>() as u32,
            harmonics: orbit_parameters.harmonics,
            phase_samples: orbit_parameters.phase_samples.unwrap_or_default(),
            validation_samples: orbit_parameters.validation_samples.unwrap_or_default(),
            seed_phase_count: orbit_parameters.output_phase_count,
            node_count: node_count as u64,
            triangle_count: triangle_count as u64,
            outer_dirichlet_edge_count: plan.outer_dirichlet_edges.len() as u64,
            nodes_uv_m: plan.nodes_uv_m.as_ptr().cast(),
            triangle_nodes: plan.triangles.as_ptr().cast(),
            magnetic_element_mask: plan.magnetic_element_mask.as_ptr(),
            outer_dirichlet_edges: super::optional_slice_ptr(&plan.outer_dirichlet_edges).cast(),
            saturation_magnetization_a_per_m_by_element: plan.ms_a_per_m_by_element.as_ptr(),
            exchange_a_j_per_m_by_element: plan.exchange_j_per_m_by_element.as_ptr(),
            uniaxial_k1_j_per_m3_by_element: plan.uniaxial_k1_j_per_m3_by_element.as_ptr(),
            uniaxial_axis_xyz_by_element: plan.uniaxial_axis_xyz_by_element.as_ptr().cast(),
            frame_e_u_xyz: plan.frame.e_u,
            frame_e_v_xyz: plan.frame.e_v,
            frame_axis_xyz: plan.frame.axis_unit,
            bias_field_a_per_m_xyz: plan.bias_field_a_per_m,
            wave_number_rad_per_m: plan.wave_number_rad_per_m,
            gamma0_m_per_a_s: plan.gamma0_m_per_a_s,
            demag_enabled: i32::from(plan.demag_enabled),
            reference_m_xyz: std::ptr::null(),
            reference_len: 0,
            seed_m_xyz: std::ptr::null(),
            seed_len: 0,
            frequency_seed_rad_s: 0.0,
            action_target_j_s_per_m: 0.0,
            llg_residual_rtol: options.source_residual_tolerance,
            interrupt_poll,
            interrupt_user_data,
        };
        let request = ffi::fullmag_fem_floquet_hill_request_v1 {
            abi_version: ffi::FULLMAG_FEM_FLOQUET_HILL_ABI_V1,
            struct_size: size_of::<ffi::fullmag_fem_floquet_hill_request_v1>() as u32,
            orbit_kind: ffi::FULLMAG_FEM_FLOQUET_HILL_ORBIT_CONSERVATIVE_2A,
            hill_harmonics: options.hill_harmonics,
            num_exponents: options.num_exponents,
            reserved: 0,
            phase_count: phase_count as u64,
            node_count: node_count as u64,
            active_node_count: active_node_count as u64,
            orbit_m_xyz: orbit.as_ptr().cast(),
            orbit_len,
            angular_frequency_rad_s: options.angular_frequency_rad_s,
            drive_cos_a_per_m_xyz: [0.0; 3],
            drive_sin_a_per_m_xyz: [0.0; 3],
            orbit_residual_rtol: options.source_residual_tolerance,
            hill_residual_rtol: HILL_RTOL,
            replica_convergence_rtol: REFINEMENT_RTOL,
            replica_shift_rtol: REPLICA_RTOL,
            max_outer_harmonic_fraction: OUTER_FRACTION,
            goldstone_multiplier_tol: options.goldstone_multiplier_tol,
            interrupt_poll,
            interrupt_user_data,
        };
        let mut cert = ffi::fullmag_fem_floquet_hill_certificate_v1::default();
        let mut error_message = [0; 1024];
        let status = unsafe {
            ffi::fullmag_fem_solve_waveguide_floquet_hill_v1(
                &carrier,
                &request,
                signed_q,
                mu.as_mut_ptr(),
                mu.len() as u64,
                rho.as_mut_ptr(),
                rho.len() as u64,
                &mut cert,
                error_message.as_mut_ptr(),
                error_message.len() as u64,
            )
        };
        if status == ffi::FULLMAG_FEM_ERR_INTERRUPTED {
            return Err(waveguide_floquet_error("waveguide Floquet solve was interrupted"));
        }
        if status != ffi::FULLMAG_FEM_OK {
            let reason = unsafe { CStr::from_ptr(error_message.as_ptr()) }.to_string_lossy();
            return Err(waveguide_floquet_error(format!(
                "Native FEM waveguide Floquet solve failed ({status}): {reason}"
            )));
        }
        let count = cert.exponent_count as usize;
        let q_zero = signed_q == 0.0;
        let required_flags = ffi::FULLMAG_FEM_FLOQUET_HILL_CERT_WAVEGUIDE_FIXED_Q
            | if q_zero { 0x37 } else { 0x07 };
        let goldstone = q_zero.then_some(cert.goldstone_multiplier_distance);
        if cert.abi_version != ffi::FULLMAG_FEM_FLOQUET_HILL_ABI_V1
            || cert.struct_size as usize
                != size_of::<ffi::fullmag_fem_floquet_hill_certificate_v1>()
            || cert.flags != required_flags
            || !(1..=options.num_exponents as usize).contains(&count)
            || cert.active_node_count != request.active_node_count
            || cert.hill_harmonics != request.hill_harmonics
            || cert.refinement_hill_harmonics <= cert.hill_harmonics
            || !(0.0..=options.source_residual_tolerance).contains(&cert.relative_gilbert_residual)
            || !(0.0..=HILL_RTOL).contains(&cert.maximum_hill_relative_residual)
            || !(0.0..=REFINEMENT_RTOL).contains(&cert.spectrum_refinement_relative_error)
            || !(0.0..=OUTER_FRACTION).contains(&cert.maximum_outer_harmonic_fraction)
            || goldstone.is_some_and(|distance| {
                !(0.0..=options.goldstone_multiplier_tol).contains(&distance)
            })
            || mu[..2 * count]
                .iter()
                .chain(&rho[..2 * count])
                .any(|value| !value.is_finite())
        {
            return Err(waveguide_floquet_error(
                "Native FEM returned an invalid fixed-Q Floquet certificate",
            ));
        }
        let exponents_per_s: Vec<_> = mu[..2 * count]
            .chunks_exact(2)
            .map(|pair| [pair[0], pair[1]])
            .collect();
        let multipliers = rho[..2 * count]
            .chunks_exact(2)
            .map(|pair| [pair[0], pair[1]])
            .collect();
        let max_growth_per_s = exponents_per_s
            .iter()
            .map(|pair| pair[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let relative_spectral_error = cert
            .spectrum_refinement_relative_error
            .max(cert.maximum_hill_relative_residual)
            .max(cert.relative_gilbert_residual);
        let (leading_exponent_sign, growth_sign_resolution_per_s) = classify_growth_sign(
            max_growth_per_s,
            options.angular_frequency_rad_s,
            relative_spectral_error,
        );
        Ok(FloquetSpectrum {
            exponents_per_s,
            multipliers,
            max_growth_per_s,
            growth_sign_resolution_per_s,
            leading_exponent_sign,
            max_backward_error: cert.maximum_hill_relative_residual,
            orbit_relative_gilbert_residual: cert.relative_gilbert_residual,
            spectrum_refinement_relative_error: cert.spectrum_refinement_relative_error,
            replica_shift_relative_error: None,
            maximum_outer_harmonic_fraction: cert.maximum_outer_harmonic_fraction,
            goldstone_multiplier_distance: goldstone,
            hill_harmonics: cert.hill_harmonics,
            refinement_hill_harmonics: cert.refinement_hill_harmonics,
            operator_phase_count: cert.operator_phase_count,
            active_node_count: cert.active_node_count,
            complex_matrix_dimension: cert.complex_matrix_dimension,
            field_evaluations: cert.field_sample_count,
        })
    }
}
