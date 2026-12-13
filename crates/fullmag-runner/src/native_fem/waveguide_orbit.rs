//! Native full-vector FEM waveguide solve on a triangular P1 cross section.

use super::nonlinear_orbit::{valid_conservative_samples, ConservativeCertificate};
use super::{ffi, RunError};
use fullmag_ir::{FemWaveguideOrbitPlanIR, NonlinearOrbitParametersIR};
use std::ffi::{c_void, CStr};
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct NativeWaveguideOrbit {
    pub samples: Vec<[f64; 3]>,
    pub certificate: ffi::fullmag_fem_waveguide_orbit_certificate_v1,
}

fn certificate_matches_request(
    certificate: &ffi::fullmag_fem_waveguide_orbit_certificate_v1,
    orbit: &NonlinearOrbitParametersIR,
    target_j_s_per_m: Option<f64>,
) -> bool {
    ConservativeCertificate {
        harmonics: certificate.harmonics,
        phase_samples: certificate.phase_samples,
        validation_samples: certificate.validation_samples,
        output_phase_count: certificate.output_phase_count,
        angular_frequency_rad_s: certificate.angular_frequency_rad_s,
        action: certificate.action_j_s_per_m,
        relative_llg_residual: certificate.relative_llg_residual,
        projected_residual: certificate.projected_residual,
        unfolding_parameter: certificate.unfolding_parameter,
    }
    .matches(orbit, target_j_s_per_m)
}

pub(crate) fn solve_waveguide_orbit(
    plan: &FemWaveguideOrbitPlanIR,
    orbit: &NonlinearOrbitParametersIR,
    seed: &[[f64; 3]],
    interrupt: Option<&AtomicBool>,
) -> Result<Option<NativeWaveguideOrbit>, RunError> {
    let node_count = plan.nodes_uv_m.len();
    let triangle_count = plan.triangles.len();
    let phase_count = orbit.output_phase_count as usize;
    let err = |message: String| RunError { message };
    let expected_seed_count = node_count
        .checked_mul(phase_count)
        .ok_or_else(|| err("FEM waveguide seed dimensions overflow".into()))?;
    if node_count == 0
        || triangle_count == 0
        || plan.reference_m_xyz.len() != node_count
        || seed.len() != expected_seed_count
        || plan.magnetic_element_mask.len() != triangle_count
        || plan.ms_a_per_m_by_element.len() != triangle_count
        || plan.exchange_j_per_m_by_element.len() != triangle_count
        || plan.uniaxial_k1_j_per_m3_by_element.len() != triangle_count
        || plan.uniaxial_axis_xyz_by_element.len() != triangle_count
    {
        return Err(err(
            "FEM waveguide plan and native buffer dimensions disagree".into(),
        ));
    }
    let waveguide = orbit
        .waveguide
        .as_deref()
        .ok_or_else(|| err("FEM waveguide orbit is missing its authored cross section".into()))?;
    let seed_len = u64::try_from(seed.len())
        .ok()
        .and_then(|value| value.checked_mul(3))
        .ok_or_else(|| err("FEM waveguide native buffer dimensions overflow".into()))?;
    let mut samples = Vec::<[f64; 3]>::new();
    samples.try_reserve_exact(seed.len()).map_err(|error| {
        err(format!(
            "Cannot allocate FEM waveguide orbit output: {error}"
        ))
    })?;
    samples.resize(seed.len(), [0.0; 3]);

    let request = ffi::fullmag_fem_waveguide_orbit_request_v1 {
        abi_version: ffi::FULLMAG_FEM_WAVEGUIDE_ORBIT_ABI_V1,
        struct_size: size_of::<ffi::fullmag_fem_waveguide_orbit_request_v1>() as u32,
        harmonics: orbit.harmonics,
        phase_samples: orbit.phase_samples.unwrap_or_default(),
        validation_samples: orbit.validation_samples.unwrap_or_default(),
        seed_phase_count: orbit.output_phase_count,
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
        reference_m_xyz: plan.reference_m_xyz.as_ptr().cast(),
        reference_len: 3 * node_count as u64,
        seed_m_xyz: seed.as_ptr().cast(),
        seed_len,
        frequency_seed_rad_s: orbit.frequency_seed_rad_s,
        action_target_j_s_per_m: waveguide.action_target_j_s_per_m.unwrap_or_default(),
        llg_residual_rtol: orbit.llg_residual_rtol,
        interrupt_poll: interrupt.map(|_| poll_interrupt as _),
        interrupt_user_data: interrupt.map_or(std::ptr::null_mut(), |flag| {
            std::ptr::from_ref(flag).cast_mut().cast()
        }),
    };
    let mut certificate = ffi::fullmag_fem_waveguide_orbit_certificate_v1::default();
    let mut error_message = [0; 1024];
    // All buffers and the interrupt flag remain live throughout this call.
    let status = unsafe {
        ffi::fullmag_fem_solve_waveguide_orbit_v1(
            &request,
            samples.as_mut_ptr().cast(),
            seed_len,
            &mut certificate,
            error_message.as_mut_ptr(),
            error_message.len() as u64,
        )
    };
    if status == ffi::FULLMAG_FEM_ERR_INTERRUPTED {
        return Ok(None);
    }
    if status != ffi::FULLMAG_FEM_OK {
        // The zero-initialized buffer and the native bounded formatter
        // guarantee termination within this array.
        let reason = unsafe { CStr::from_ptr(error_message.as_ptr()) }.to_string_lossy();
        return Err(err(format!(
            "Native FEM waveguide orbit failed ({status}): {reason}"
        )));
    }
    if certificate.abi_version != ffi::FULLMAG_FEM_WAVEGUIDE_ORBIT_ABI_V1
        || certificate.struct_size as usize
            != size_of::<ffi::fullmag_fem_waveguide_orbit_certificate_v1>()
        || !certificate_matches_request(&certificate, orbit, waveguide.action_target_j_s_per_m)
        || !valid_conservative_samples(&plan.reference_m_xyz, &samples, |i| {
            plan.reference_m_xyz[i] != [0.0; 3]
        })
    {
        return Err(err(
            "Native FEM returned an invalid waveguide orbit certificate".into(),
        ));
    }

    Ok(Some(NativeWaveguideOrbit {
        samples,
        certificate,
    }))
}

unsafe extern "C" fn poll_interrupt(context: *mut c_void) -> i32 {
    // Received only while solve_waveguide_orbit borrows the flag.
    let flag = unsafe { &*context.cast::<AtomicBool>() };
    i32::from(flag.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::super::nonlinear_orbit::test_orbit_parameters;
    use super::{certificate_matches_request, ffi};

    fn valid_certificate() -> ffi::fullmag_fem_waveguide_orbit_certificate_v1 {
        ffi::fullmag_fem_waveguide_orbit_certificate_v1 {
            abi_version: ffi::FULLMAG_FEM_WAVEGUIDE_ORBIT_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_waveguide_orbit_certificate_v1>()
                as u32,
            harmonics: 2,
            phase_samples: 64,
            validation_samples: 129,
            output_phase_count: 16,
            angular_frequency_rad_s: 4.0e8,
            action_j_s_per_m: 1.0e-26,
            relative_llg_residual: 1.0e-10,
            projected_residual: 1.0e-12,
            unfolding_parameter: 0.0,
        }
    }

    #[test]
    fn waveguide_certificate_compares_action_to_the_per_length_target() {
        let mut orbit = test_orbit_parameters();
        orbit.action_target_j_s = None;
        let mut cert = valid_certificate();
        assert!(certificate_matches_request(&cert, &orbit, Some(1.0e-26)));
        assert!(!certificate_matches_request(&cert, &orbit, Some(1.0e-24)));
        cert.phase_samples = 9;
        cert.validation_samples = 19;
        assert!(!certificate_matches_request(&cert, &orbit, None));
        cert = valid_certificate();
        cert.unfolding_parameter = f64::NAN;
        assert!(!certificate_matches_request(&cert, &orbit, None));
        cert = valid_certificate();
        cert.action_j_s_per_m = -1.0;
        assert!(!certificate_matches_request(&cert, &orbit, None));
    }
}
