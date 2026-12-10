use fullmag_ir::StudyIR;
use serde_json::json;

#[test]
fn conservative_harmonic_balance_has_its_own_study_identity() {
    let study = json!({
        "kind": "nonlinear_dispersion",
        "dynamics": {
            "kind": "llg",
            "gyromagnetic_ratio": 221100.0,
            "integrator": "rk4",
            "fixed_timestep": null
        },
        "method": "hbm_s2",
        "regime": "conservative_nnm",
        "seed_angle_rad": 0.6,
        "frequency_seed_rad_s": 9e10,
        "harmonics": 8,
        "output_phase_count": 64,
        "llg_residual_rtol": 1e-8,
        "sampling": { "outputs": [] }
    });

    let authored: StudyIR = serde_json::from_value(study.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(authored.kind()).unwrap(),
        "nonlinear_dispersion"
    );
    assert_eq!(serde_json::to_value(&authored).unwrap(), study);
    let StudyIR::NonlinearDispersion { mut orbit, .. } = authored else {
        unreachable!("the fixture declares a nonlinear dispersion study")
    };
    orbit.phase_samples = Some(65);
    orbit.validation_samples = Some(130);
    assert!(orbit.validate().is_err());
    orbit.validation_samples = Some(131);
    assert!(orbit.validate().is_ok());
}
