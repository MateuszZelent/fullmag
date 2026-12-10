//! Native conservative LLG orbit handoff for a dedicated FEM context.

use super::{ffi, NativeFemBackend, RunError};

#[derive(Debug, Clone, Copy)]
pub(crate) struct OrbitSolverOptions {
    pub harmonics: u32,
    pub phase_samples: u32,
    pub validation_samples: u32,
    pub frequency_seed_rad_s: f64,
    pub action_target_j_s: Option<f64>,
    pub llg_residual_rtol: f64,
}

pub(crate) struct NativeConservativeOrbit {
    /// Dense mesh states in increasing phase, with no repeated end frame.
    pub samples: Vec<[f64; 3]>,
    pub certificate: ffi::fullmag_fem_conservative_orbit_certificate_v1,
}

impl NativeFemBackend {
    pub(crate) fn solve_conservative_orbit(
        &mut self,
        reference: &[[f64; 3]],
        seed: &[[f64; 3]],
        options: OrbitSolverOptions,
    ) -> Result<NativeConservativeOrbit, RunError> {
        let node_count = self.magnetic_node_mask.len();
        if self.is_gpu_device {
            return Err(RunError {
                message: "Conservative nonlinear orbit is currently admitted on native FEM CPU"
                    .into(),
            });
        }
        if node_count == 0 || reference.len() != node_count || seed.len() % node_count != 0 {
            return Err(RunError {
                message: "Conservative FEM orbit seed and reference must match the dense mesh"
                    .into(),
            });
        }
        let output_phase_count = u32::try_from(seed.len() / node_count).map_err(|_| RunError {
            message: "Conservative FEM orbit phase count exceeds the native ABI".into(),
        })?;
        let seed_len = seed.len() as u64 * 3;
        let mut samples = Vec::<[f64; 3]>::new();
        samples
            .try_reserve_exact(seed.len())
            .map_err(|error| RunError {
                message: format!("Cannot allocate nonlinear orbit output: {error}"),
            })?;
        samples.resize(seed.len(), [0.0; 3]);
        let request = ffi::fullmag_fem_conservative_orbit_request_v1 {
            abi_version: ffi::FULLMAG_FEM_CONSERVATIVE_ORBIT_ABI_V1,
            struct_size: size_of::<ffi::fullmag_fem_conservative_orbit_request_v1>() as u32,
            harmonics: options.harmonics,
            phase_samples: options.phase_samples,
            validation_samples: options.validation_samples,
            seed_phase_count: output_phase_count,
            reference_m_xyz: reference.as_ptr().cast(),
            reference_len: reference.len() as u64 * 3,
            seed_m_xyz: seed.as_ptr().cast(),
            seed_len,
            frequency_seed_rad_s: options.frequency_seed_rad_s,
            action_target_j_s: options.action_target_j_s.unwrap_or_default(),
            llg_residual_rtol: options.llg_residual_rtol,
        };
        let mut certificate = ffi::fullmag_fem_conservative_orbit_certificate_v1::default();
        // Both dense buffers live for the complete synchronous call and the
        // mutable backend borrow excludes concurrent native operations.
        let status = unsafe {
            ffi::fullmag_fem_backend_solve_conservative_orbit_v1(
                self.handle,
                &request,
                samples.as_mut_ptr().cast(),
                seed_len,
                &mut certificate,
            )
        };
        if status != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("Native FEM conservative orbit solve failed"));
        }
        if certificate.abi_version != ffi::FULLMAG_FEM_CONSERVATIVE_ORBIT_ABI_V1
            || certificate.struct_size as usize
                != size_of::<ffi::fullmag_fem_conservative_orbit_certificate_v1>()
            || certificate.output_phase_count != output_phase_count
            || !certificate.angular_frequency_rad_s.is_finite()
            || certificate.angular_frequency_rad_s <= 0.0
            || !certificate.relative_llg_residual.is_finite()
            || certificate.relative_llg_residual < 0.0
            || certificate.relative_llg_residual > options.llg_residual_rtol
            || samples.iter().flatten().any(|value| !value.is_finite())
        {
            return Err(RunError {
                message: "Native FEM returned an invalid nonlinear orbit certificate".into(),
            });
        }
        Ok(NativeConservativeOrbit {
            samples,
            certificate,
        })
    }
}
