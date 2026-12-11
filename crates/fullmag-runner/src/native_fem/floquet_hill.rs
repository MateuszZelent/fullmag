//! Safe binding for the bounded native FEM Fourier–Hill solver.
use super::{ffi, NativeFemBackend, RunError};
use serde::Serialize;
use std::{ffi::c_void, sync::atomic::AtomicBool};

const HILL_RTOL: f64 = 1.0e-8;
const REFINEMENT_RTOL: f64 = 1.0e-5;
const REPLICA_RTOL: f64 = 1.0e-5;
const OUTER_FRACTION: f64 = 1.0e-3;
// Keep this equal to the growth-cluster relative width in solve_dense_spectrum.
const GROWTH_CLUSTER_RTOL: f64 = 1.0e-8;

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
    replica_shift_relative_error: f64,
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
            replica_shift_relative_error: cert.replica_shift_relative_error,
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
