use super::interlayer_energy_density;
use fullmag_engine::multilayer_mtj::{accumulate_multilayer_mtj_fields_and_energies, MtjLayerView};
use fullmag_ir::ResolvedFdmInterlayerCouplingIR;

#[test]
fn face_energy_integrates_with_biquadratic_term() {
    let a = [[1.0, 0.0, 0.0]];
    let b = [[0.6, 0.8, 0.0]];
    let ms = [8e5];
    let views = [
        MtjLayerView {
            magnetization: &a,
            active_mask: None,
            ms_scalar: 1.0,
            ms_field: Some(&ms),
            cell_volume_m3: 2e-27,
        },
        MtjLayerView {
            magnetization: &b,
            active_mask: None,
            ms_scalar: 7e5,
            ms_field: None,
            cell_volume_m3: 5e-27,
        },
    ];
    let couplings = [ResolvedFdmInterlayerCouplingIR {
        local_samples: Vec::new(),
        spacer: None,
        coupling_id: "iec".into(),
        lower_layer_index: 0,
        upper_layer_index: 1,
        lower_cell_ids: vec![0],
        upper_cell_ids: vec![0],
        face_areas_m2: vec![1e-18],
        j1_j_per_m2: -6e-4,
        j2_j_per_m2: -2e-4,
    }];
    let density = interlayer_energy_density(&views, &couplings);
    let expected = -1e-18 * (-6e-4 * 0.6 - 2e-4 * 0.36);
    for i in 0..2 {
        assert!((density[i][0] * views[i].cell_volume_m3 - 0.5 * expected).abs() < 1e-35);
    }
    let scalar = accumulate_multilayer_mtj_fields_and_energies(&views, &couplings, &[], &[]);
    let total: f64 = scalar.exchange_energy_delta_j.iter().sum();
    let integrated: f64 = density
        .iter()
        .zip(views)
        .map(|(d, v)| d[0] * v.cell_volume_m3)
        .sum();
    assert!((integrated - total).abs() < 1e-35);
}

#[test]
fn zero_ms_suppresses_pair_energy() {
    let m = [[1.0, 0.0, 0.0]];
    let ms = [0.0];
    let views = [
        MtjLayerView {
            magnetization: &m,
            active_mask: None,
            ms_scalar: 1.0,
            ms_field: Some(&ms),
            cell_volume_m3: 1e-27,
        },
        MtjLayerView {
            magnetization: &m,
            active_mask: None,
            ms_scalar: 1.0,
            ms_field: None,
            cell_volume_m3: 1e-27,
        },
    ];
    let couplings = [ResolvedFdmInterlayerCouplingIR {
        local_samples: Vec::new(),
        spacer: None,
        coupling_id: "iec".into(),
        lower_layer_index: 0,
        upper_layer_index: 1,
        lower_cell_ids: vec![0],
        upper_cell_ids: vec![0],
        face_areas_m2: vec![1e-18],
        j1_j_per_m2: -6e-4,
        j2_j_per_m2: -2e-4,
    }];
    assert_eq!(
        interlayer_energy_density(&views, &couplings),
        vec![vec![0.0], vec![0.0]]
    );
}
