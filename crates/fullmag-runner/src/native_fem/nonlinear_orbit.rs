//! Native conservative LLG orbit handoff for a dedicated FEM context.

use super::{ffi, NativeFemBackend, RunError};
use fullmag_ir::NonlinearOrbitParametersIR;

pub(crate) struct NativeConservativeOrbit {
    /// Dense mesh states in increasing phase, with no repeated end frame.
    pub samples: Vec<[f64; 3]>,
    pub certificate: ffi::fullmag_fem_conservative_orbit_certificate_v1,
    pub gpu_receipt: Option<ffi::fullmag_fem_nonlinear_gpu_receipt_v1>,
}

/// Physical quantities here are in SI. The action and its target must both
/// be total (3D) or both per unit length (traveling wave).
pub(super) struct ConservativeCertificate {
    pub harmonics: u32,
    pub phase_samples: u32,
    pub validation_samples: u32,
    pub output_phase_count: u32,
    pub angular_frequency_rad_s: f64,
    pub action: f64,
    pub relative_llg_residual: f64,
    pub projected_residual: f64,
    pub unfolding_parameter: f64,
}

impl ConservativeCertificate {
    pub(super) fn matches(&self, orbit: &NonlinearOrbitParametersIR, target: Option<f64>) -> bool {
        let grid = (
            u64::from(self.phase_samples),
            u64::from(self.validation_samples),
        );
        let projected_limit = (0.01 * orbit.llg_residual_rtol).min(1.0e-10);
        self.harmonics == orbit.harmonics
            && grid == orbit.resolved_phase_counts()
            && self.output_phase_count == orbit.output_phase_count
            && self.angular_frequency_rad_s.is_finite()
            && self.angular_frequency_rad_s > 0.0
            && self.action.is_finite()
            && self.action > 0.0
            && target.is_none_or(|value| {
                value.is_finite()
                    && value > 0.0
                    && (self.action / value - 1.0).abs() <= orbit.llg_residual_rtol
            })
            && (0.0..=orbit.llg_residual_rtol).contains(&self.relative_llg_residual)
            && (0.0..=projected_limit).contains(&self.projected_residual)
            && self.unfolding_parameter.is_finite()
    }
}

fn certificate_matches_request(
    certificate: &ffi::fullmag_fem_conservative_orbit_certificate_v1,
    orbit: &NonlinearOrbitParametersIR,
) -> bool {
    ConservativeCertificate {
        harmonics: certificate.harmonics,
        phase_samples: certificate.phase_samples,
        validation_samples: certificate.validation_samples,
        output_phase_count: certificate.output_phase_count,
        angular_frequency_rad_s: certificate.angular_frequency_rad_s,
        action: certificate.action_j_s,
        relative_llg_residual: certificate.relative_llg_residual,
        projected_residual: certificate.projected_residual,
        unfolding_parameter: certificate.unfolding_parameter,
    }
    .matches(orbit, orbit.action_target_j_s)
}

/// Conservative 3D orbits leave inactive entries at their reference
/// values. A waveguide has exactly zero reference on air-only nodes.
pub(super) fn valid_conservative_samples(
    reference: &[[f64; 3]],
    samples: &[[f64; 3]],
    magnetic: impl Fn(usize) -> bool,
) -> bool {
    !reference.is_empty()
        && !samples.is_empty()
        && samples.len() % reference.len() == 0
        && samples.chunks_exact(reference.len()).all(|frame| {
            frame.iter().enumerate().all(|(i, m)| {
                if magnetic(i) {
                    crate::nonlinear_orbit::unit_spin(m)
                } else {
                    m == &reference[i] && m.iter().all(|x| x.is_finite())
                }
            })
        })
}

impl NativeFemBackend {
    pub(crate) fn solve_conservative_orbit(
        &mut self,
        reference: &[[f64; 3]],
        seed: &[[f64; 3]],
        options: &NonlinearOrbitParametersIR,
    ) -> Result<NativeConservativeOrbit, RunError> {
        let node_count = self.magnetic_node_mask.len();
        if node_count == 0 || reference.len() != node_count || seed.len() % node_count != 0 {
            return Err(RunError {
                message: "Conservative FEM orbit seed and reference must match the dense mesh"
                    .into(),
            });
        }
        let output_phase_count = u32::try_from(seed.len() / node_count).map_err(|_| RunError {
            message: "Conservative FEM orbit phase count exceeds the native ABI".into(),
        })?;
        if output_phase_count != options.output_phase_count {
            return Err(RunError {
                message: "Conservative FEM orbit seed disagrees with the requested output grid"
                    .into(),
            });
        }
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
            phase_samples: options.phase_samples.unwrap_or_default(),
            validation_samples: options.validation_samples.unwrap_or_default(),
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
        let mut gpu_receipt = ffi::fullmag_fem_nonlinear_gpu_receipt_v1::default();
        // Both dense buffers live for the complete synchronous call and the
        // mutable backend borrow excludes concurrent native operations.
        let status = unsafe {
            if self.is_gpu_device {
                ffi::fullmag_fem_backend_solve_conservative_orbit_gpu_v1(
                    self.handle,
                    &request,
                    samples.as_mut_ptr().cast(),
                    seed_len,
                    &mut certificate,
                    &mut gpu_receipt,
                )
            } else {
                ffi::fullmag_fem_backend_solve_conservative_orbit_v1(
                    self.handle,
                    &request,
                    samples.as_mut_ptr().cast(),
                    seed_len,
                    &mut certificate,
                )
            }
        };
        if status != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("Native FEM conservative orbit solve failed"));
        }
        if certificate.abi_version != ffi::FULLMAG_FEM_CONSERVATIVE_ORBIT_ABI_V1
            || certificate.struct_size as usize
                != size_of::<ffi::fullmag_fem_conservative_orbit_certificate_v1>()
            || !certificate_matches_request(&certificate, options)
            || !valid_conservative_samples(reference, &samples, |i| self.magnetic_node_mask[i])
        {
            return Err(RunError {
                message: "Native FEM returned an invalid nonlinear orbit certificate".into(),
            });
        }
        Ok(NativeConservativeOrbit {
            samples,
            certificate,
            gpu_receipt: self.is_gpu_device.then_some(gpu_receipt),
        })
    }
}

#[cfg(test)]
pub(super) fn test_orbit_parameters() -> NonlinearOrbitParametersIR {
    NonlinearOrbitParametersIR {
        method: fullmag_ir::NonlinearOrbitMethodIR::HbmS2,
        regime: fullmag_ir::NonlinearOrbitRegimeIR::ConservativeNnm,
        waveguide: None,
        driven_response: None,
        auto_oscillator: None,
        seed_angle_rad: 0.25,
        frequency_seed_rad_s: 4.0e8,
        action_target_j_s: Some(1.0e-26),
        harmonics: 2,
        phase_samples: None,
        validation_samples: None,
        output_phase_count: 16,
        llg_residual_rtol: 1.0e-8,
    }
}

#[cfg(test)]
mod tests {
    use super::{certificate_matches_request, ffi, test_orbit_parameters};

    #[test]
    fn checks_the_entire_orbit_and_preserves_inactive_reference_values() {
        let reference = [[0.0, 0.0, 1.0], [0.0; 3], [0.0, 0.5, 0.0]];
        let valid = reference.repeat(3);
        let check = |samples: &[[f64; 3]]| {
            super::valid_conservative_samples(&reference, samples, |i| i == 0)
        };
        assert!(check(&valid));
        assert!(!check(&valid[..8]));
        for (index, bad) in [(6, 0.9), (6, f64::NAN), (7, 1.0e-16), (8, 1.0)] {
            let mut corrupted = valid.clone();
            corrupted[index][2] = bad;
            assert!(!check(&corrupted));
        }
    }

    fn valid_certificate() -> ffi::fullmag_fem_conservative_orbit_certificate_v1 {
        ffi::fullmag_fem_conservative_orbit_certificate_v1 {
            abi_version: ffi::FULLMAG_FEM_CONSERVATIVE_ORBIT_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_conservative_orbit_certificate_v1>()
                as u32,
            harmonics: 2,
            phase_samples: 64,
            validation_samples: 129,
            output_phase_count: 16,
            angular_frequency_rad_s: 4.0e8,
            action_j_s: 1.0e-26,
            relative_llg_residual: 1.0e-10,
            projected_residual: 1.0e-12,
            unfolding_parameter: 0.0,
        }
    }

    #[test]
    fn conservative_orbit_certificate_checks_action_residuals_and_the_exact_grid() {
        let mut orbit = test_orbit_parameters();
        assert!(certificate_matches_request(&valid_certificate(), &orbit));
        let mut cert = valid_certificate();
        cert.phase_samples = 9;
        cert.validation_samples = 19;
        assert!(!certificate_matches_request(&cert, &orbit));
        orbit.phase_samples = Some(9);
        assert!(certificate_matches_request(&cert, &orbit));
        orbit.validation_samples = Some(20);
        assert!(!certificate_matches_request(&cert, &orbit));
        cert.validation_samples = 20;
        assert!(certificate_matches_request(&cert, &orbit));

        for bad in [0.0, -1.0, 1.01e-26, f64::NAN] {
            cert.action_j_s = bad;
            assert!(!certificate_matches_request(&cert, &orbit));
        }
        cert.action_j_s = 1.0e-26;
        for bad in [-1.0, 1.0e-9, f64::NAN] {
            cert.projected_residual = bad;
            assert!(!certificate_matches_request(&cert, &orbit));
        }
        cert.projected_residual = 1.0e-12;
        cert.harmonics = 3;
        assert!(!certificate_matches_request(&cert, &orbit));
    }
}
