use fullmag_ir::VoronoiAxisDistributionIR;

#[test]
fn accepts_python_and_legacy_uniform_distributions() {
    for value in ["uniform_3d", "uniform3d"] {
        let distribution: VoronoiAxisDistributionIR =
            serde_json::from_value(serde_json::json!(value)).unwrap();
        assert_eq!(distribution, VoronoiAxisDistributionIR::Uniform3d);
        assert_eq!(serde_json::to_value(distribution).unwrap(), "uniform_3d");
    }
}
