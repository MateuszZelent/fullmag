use super::{build_native_production_cpu_payload, execute_fem_frequency_response_validation};
use fullmag_ir::{FemFrequencyResponsePlanIR, SpatialRfProfileIR};
use num_complex::Complex64;

fn biased_pair() -> FemFrequencyResponsePlanIR {
    let mut p = super::tests::minimal_frequency_response_plan();
    // Two tetrahedra with volume ratio 1:2. The support weights are
    // proportional to [3,3,3,1,2], including the three shared vertices.
    let a = 1.0e-8;
    p.mesh.nodes = vec![[0.; 3], [a,0.,0.], [0.,a,0.], [0.,0.,a], [0.,0.,-2.*a]];
    p.mesh.set_tet4_cells(vec![[0,1,2,3], [0,2,1,4]]);
    p.mesh.element_markers = vec![1, 1];
    p.enable_exchange = false;
    p.equilibrium_magnetization = vec![[0.,0.,1.]; 5];
    p.material.ms_field = Some(vec![8e5,8e5,8e5,4e5,1.2e6]);
    p.external_field = Some([0.,0.,8.0e4]);
    p.excitation.field_au_per_m = [3.,0.,4.];
    p.excitation.phase_rad = 0.37;
    p.frequencies_hz.values_hz = vec![p.gyromagnetic_ratio * 8.0e4 / std::f64::consts::TAU];
    p
}

#[test]
fn open_p1_native_sweep_uses_physical_drive_lumped_volume_and_passive_phase() {
    let p = biased_pair();
    let dir = tempfile::tempdir().unwrap();
    execute_fem_frequency_response_validation(&p, dir.path(), None, None).unwrap();
    let read = |file: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(dir.path().join(file)).unwrap()).unwrap()
    };
    let point = read("response/frequency_points/frequency_0000.json");
    let sweep = read("response/magnetic_response_sweep.v2.json");
    // Uniform macrospin solution at omega=gamma0*H0. Only hx drives m,
    // while the physical detector normalizes by hx^2 + hz^2.
    let ms = (9.*8e5 + 4e5 + 2.*1.2e6)/12.;
    let z = Complex64::new(1., p.material.damping);
    let chi = z/(z*z - 1.) * (ms/8.0e4) * (9./25.);
    let omega = p.gyromagnetic_ratio * 8.0e4;
    let watts = -0.5 * (4e-7*std::f64::consts::PI) * omega * 25. * chi.im;
    assert!(chi.im < 0. && watts > 0.);
    for record in [&point, &sweep["points"][0]] {
        let data = &record["susceptibility_tensor"][0];
        let got = Complex64::new(data[0].as_f64().unwrap(), data[1].as_f64().unwrap());
        assert!((got - chi).norm() < 1e-6 * chi.norm(), "{got:?} vs {chi:?}");
        assert!((record["absorbed_power_density"].as_f64().unwrap()/watts - 1.).abs() < 1e-6);
        assert_eq!(record["susceptibility_tensor_provenance"]["volume_weighted"], true);
        assert_eq!(record["absorbed_power_density_provenance"]["units"], "W/m^3");
        assert!((record["excitation_provenance"]["phase_rad"].as_f64().unwrap() - 0.37).abs() < 1e-12);
    }
}

#[test]
fn cpu_susceptibility_uses_the_full_field_norm_with_open_and_general_rows() {
    // An explicit D = 0 leaves the physics unchanged but selects the general
    // FEM rows instead of the open P1 rows. Both must report the same numbers.
    compare_susceptibility_with_open_cpu(Some(0.0), fullmag_ir::ExecutionDevice::Cpu);
}

#[cfg(feature = "fem-gpu")]
#[test]
fn gpu_susceptibility_matches_the_open_cpu_field_normalization() {
    compare_susceptibility_with_open_cpu(None, fullmag_ir::ExecutionDevice::Gpu);
}

fn compare_susceptibility_with_open_cpu(
    bulk_dmi: Option<f64>,
    device: fullmag_ir::ExecutionDevice,
) {
    let observe = |bulk_dmi: Option<f64>, device| {
        let mut p = biased_pair();
        p.bulk_dmi = bulk_dmi;
        p.requested_device = device;
        let dir = tempfile::tempdir().unwrap();
        execute_fem_frequency_response_validation(&p, dir.path(), None, None).unwrap();
        let sweep: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dir.path().join("response/magnetic_response_sweep.v2.json")).unwrap(),
        )
        .unwrap();
        let point = &sweep["points"][0];
        assert_eq!(
            point["susceptibility_tensor_provenance"]["basis"],
            "applied_field_a_per_m"
        );
        let chi = &point["susceptibility_tensor"][0];
        (
            Complex64::new(chi[0].as_f64().unwrap(), chi[1].as_f64().unwrap()),
            point["absorbed_power_density"].as_f64().unwrap(),
        )
    };
    let (chi, power) = observe(None, fullmag_ir::ExecutionDevice::Cpu);
    let (other_chi, other_power) = observe(bulk_dmi, device);
    assert!(
        (other_chi - chi).norm() < 1e-4 * chi.norm(),
        "{device:?} D={bulk_dmi:?}: {other_chi:?} vs {chi:?}"
    );
    assert!((other_power / power - 1.).abs() < 1e-4);
}

#[test]
fn field_normalization_integrates_the_actual_profile_including_longitudinal_field() {
    let mut p = biased_pair();
    let profile = SpatialRfProfileIR::GaussianSpot {
        center_m: [0.;3], sigma_m: 1e-8, k_src_rad_per_m: [1e8,0.,0.], region_id: None,
    };
    let expected = [3.,3.,3.,1.,2.].into_iter().zip(&p.mesh.nodes)
        .map(|(w, &x)| w * profile.evaluate_envelope_and_phase(x).0.powi(2))
        .sum::<f64>() * (1e-24/24.) * 25.;
    p.excitation.spatial_profile = Some(profile);
    let payload = build_native_production_cpu_payload(&p).unwrap();
    assert!((payload.field_norm_sq_a2_m.unwrap()/expected - 1.).abs() < 1e-12);
}
