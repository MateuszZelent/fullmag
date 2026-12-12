use fullmag_fdm_demag::{
    BlochExchangeLayer, BlochExchangeOperator, BlochLayer, BlochOperatorError, BlochSlabOperator,
};
use rustfft::num_complex::Complex;
use std::f64::consts::PI;

fn c(re: f64, im: f64) -> Complex<f64> {
    Complex::new(re, im)
}

fn close(left: f64, right: f64, relative: f64, absolute: f64) {
    let error = (left - right).abs();
    assert!(
        error <= absolute.max(relative * left.abs().max(right.abs())),
        "left={left:.17e}, right={right:.17e}, error={error:.3e}"
    );
}

fn close_complex(left: Complex<f64>, right: Complex<f64>, tol: f64) {
    assert!(
        (left - right).norm() <= tol,
        "left={left:?}, right={right:?}"
    );
}

fn layer(z: f64, h: f64) -> BlochLayer {
    BlochLayer::new(z, h)
}

#[test]
fn gamma_has_only_exact_local_normal_demagnetization() {
    let operator =
        BlochSlabOperator::try_new(&[layer(0.0, 3.0e-9), layer(7.0e-9, 5.0e-9)], 0.0, 0.0).unwrap();
    let self_tensor = operator.tensor(0, 0).unwrap().components;
    assert_eq!(self_tensor[0][0], c(0.0, 0.0));
    assert_eq!(self_tensor[0][1], c(0.0, 0.0));
    assert_eq!(self_tensor[0][2], c(0.0, 0.0));
    assert_eq!(self_tensor[1][1], c(0.0, 0.0));
    assert_eq!(self_tensor[2][2], c(1.0, 0.0));
    let transfer = operator.tensor(0, 1).unwrap().components;
    assert!(transfer.iter().flatten().all(|value| *value == c(0.0, 0.0)));
}

#[test]
fn apply_demag_field_uses_negative_tensor_sign_for_complex_amplitudes() {
    let operator = BlochSlabOperator::try_new(&[layer(0.0, 3.0e-9)], 0.0, 0.0).unwrap();
    let magnetization = [[c(1.0, 2.0), c(-3.0, 0.5), c(0.7, -1.2)]];
    let field = operator.apply_demag_field(&magnetization).unwrap();
    assert_eq!(field[0][0], c(0.0, 0.0));
    assert_eq!(field[0][1], c(0.0, 0.0));
    assert_eq!(field[0][2], -magnetization[0][2]);
}

#[test]
fn self_tensor_matches_closed_form_thin_film_factor() {
    let thickness = 8.0e-9;
    let (kx, ky) = (2.0e7_f64, -3.0e7);
    let k = kx.hypot(ky);
    let x = k * thickness;
    let p00 = 1.0 + (-x).exp_m1() / x;
    let khat_x = kx / k;
    let khat_y = ky / k;
    let tensor = BlochSlabOperator::try_new(&[layer(0.0, thickness)], kx, ky)
        .unwrap()
        .tensor(0, 0)
        .unwrap()
        .components;
    close(tensor[0][0].re, p00 * khat_x.powi(2), 3.0e-15, 1.0e-16);
    close(tensor[1][1].re, p00 * khat_y.powi(2), 3.0e-15, 1.0e-16);
    close(tensor[0][1].re, p00 * khat_x * khat_y, 3.0e-15, 1.0e-16);
    close(tensor[2][2].re, 1.0 - p00, 3.0e-15, 1.0e-16);
    assert_eq!(tensor[0][2], c(0.0, 0.0));
}

#[test]
fn transfer_tensor_matches_exact_signed_layer_pair_formula() {
    let source = layer(-1.0e-9, 4.0e-9);
    let destination = layer(7.0e-9, 6.0e-9);
    let (kx, ky) = (4.0e7_f64, -3.0e7);
    let k = kx.hypot(ky);
    let gap = (destination.center_z_m - source.center_z_m).abs()
        - 0.5 * (destination.thickness_z_m + source.thickness_z_m);
    let hs = source.thickness_z_m;
    let hd = destination.thickness_z_m;
    let factor = -(-k * hs).exp_m1();
    let target_factor = -(-k * hd).exp_m1();
    let coupling = factor * target_factor / (2.0 * k * hd) * (-k * gap).exp();
    let khat_x = kx / k;
    let khat_y = ky / k;
    let tensor = BlochSlabOperator::try_new(&[source, destination], kx, ky)
        .unwrap()
        .tensor(1, 0)
        .unwrap()
        .components;
    close(tensor[0][0].re, coupling * khat_x.powi(2), 2.0e-15, 1.0e-16);
    close(
        tensor[0][1].re,
        coupling * khat_x * khat_y,
        2.0e-15,
        1.0e-16,
    );
    close(tensor[1][1].re, coupling * khat_y.powi(2), 2.0e-15, 1.0e-16);
    close(tensor[2][2].re, -coupling, 2.0e-15, 1.0e-16);
    close(tensor[0][2].im, -coupling * khat_x, 2.0e-15, 1.0e-16);
    close(tensor[1][2].im, -coupling * khat_y, 2.0e-15, 1.0e-16);
}

#[test]
fn signed_k_sectors_are_complex_conjugates() {
    let layers = [layer(-2.0e-9, 4.0e-9), layer(5.0e-9, 3.0e-9)];
    let positive = BlochSlabOperator::try_new(&layers, 3.0e7, -2.0e7).unwrap();
    let negative = BlochSlabOperator::try_new(&layers, -3.0e7, 2.0e7).unwrap();
    for dst in 0..layers.len() {
        for src in 0..layers.len() {
            for row in 0..3 {
                for col in 0..3 {
                    close_complex(
                        negative.tensor(dst, src).unwrap().components[row][col],
                        positive.tensor(dst, src).unwrap().components[row][col].conj(),
                        2.0e-16,
                    );
                }
            }
        }
    }
}

#[test]
fn transfer_blocks_are_thickness_weighted_hermitian() {
    let layers = [layer(-3.0e-9, 2.0e-9), layer(1.5e-9, 7.0e-9)];
    let operator = BlochSlabOperator::try_new(&layers, -5.0e7, 1.0e7).unwrap();
    let forward = operator.tensor(0, 1).unwrap().components;
    let reverse = operator.tensor(1, 0).unwrap().components;
    for row in 0..3 {
        for col in 0..3 {
            close_complex(
                forward[row][col] * layers[0].thickness_z_m,
                (reverse[col][row] * layers[1].thickness_z_m).conj(),
                2.0e-24,
            );
        }
    }
}

#[test]
fn near_zero_and_large_k_limits_remain_finite() {
    let thin = 2.0e-9;
    let k_small = 1.0e-4;
    let small = BlochSlabOperator::try_new(&[layer(0.0, thin)], k_small, 0.0).unwrap();
    let p00 = small.tensor(0, 0).unwrap().components[0][0].re;
    let x = k_small * thin;
    let expected_series = x * (0.5 + x * (-1.0 / 6.0 + x / 24.0));
    close(p00, expected_series, 2.0e-15, 1.0e-30);

    let layers = [layer(0.0, 2.0e-9), layer(20.0e-9, 2.0e-9)];
    let large = BlochSlabOperator::try_new(&layers, 1.0e15, 0.0).unwrap();
    for tensor in [large.tensor(0, 0).unwrap(), large.tensor(1, 0).unwrap()] {
        assert!(tensor
            .components
            .iter()
            .flatten()
            .all(|value| value.re.is_finite() && value.im.is_finite()));
    }
    close(
        large.tensor(0, 0).unwrap().components[0][0].re,
        1.0,
        1.0e-6,
        1.0e-6,
    );
    assert_eq!(large.tensor(1, 0).unwrap().components[0][0], c(0.0, 0.0));
}

fn exchange_layer(z: f64, h: f64, ms: f64, a: f64, active: bool) -> BlochExchangeLayer {
    BlochExchangeLayer::new(layer(z, h), ms, a, active)
}

#[test]
fn one_cell_seam_uses_the_periodic_discrete_exchange_symbol() {
    let dx = 2.0e-9;
    let dy = 3.0e-9;
    let (kx, ky) = (0.3 / dx, -0.2 / dy);
    let layer = exchange_layer(0.0, 5.0e-9, 8.0e5, 1.2e-11, true);
    let operator = BlochExchangeOperator::try_new(&[layer], kx, ky, dx, dy).unwrap();
    let expected_symbol =
        -4.0 * (0.15_f64).sin().powi(2) / dx.powi(2) - 4.0 * (0.1_f64).sin().powi(2) / dy.powi(2);
    close(
        operator.lateral_laplacian_symbol_per_m2(),
        expected_symbol,
        2.0e-15,
        1.0e-3,
    );
    let field = operator
        .apply_exchange_field(&[[c(1.0, 0.0), c(0.0, 0.0), c(0.0, 0.0)]])
        .unwrap();
    let expected_field = 2.0 * 1.2e-11 / (4.0e-7 * PI * 8.0e5) * expected_symbol;
    close(field[0][0].re, expected_field, 2.0e-15, 1.0e-12);
    assert_eq!(field[0][0].im, 0.0);

    let negative = BlochExchangeOperator::try_new(&[layer], -kx, -ky, dx, dy).unwrap();
    close(
        negative.lateral_laplacian_symbol_per_m2(),
        operator.lateral_laplacian_symbol_per_m2(),
        2.0e-15,
        1.0e-3,
    );
    let shifted = BlochExchangeOperator::try_new(&[layer], kx + 2.0 * PI / dx, ky, dx, dy).unwrap();
    close(
        shifted.lateral_laplacian_symbol_per_m2(),
        operator.lateral_laplacian_symbol_per_m2(),
        2.0e-14,
        1.0e-3,
    );
}

#[test]
fn discrete_exchange_matches_continuum_at_small_k_delta() {
    let dx = 4.0e-9;
    let kx = 1.0e4;
    let layer = exchange_layer(0.0, 5.0e-9, 8.0e5, 1.0e-11, true);
    let operator = BlochExchangeOperator::try_new(&[layer], kx, 0.0, dx, 3.0e-9).unwrap();
    let ratio = operator.lateral_laplacian_symbol_per_m2() / (-kx * kx);
    close(ratio, 1.0, 1.0e-9, 0.0);
}

#[test]
fn open_z_missing_faces_and_inactive_gaps_do_not_couple() {
    let only_layer = exchange_layer(0.0, 2.0e-9, 8.0e5, 1.0e-11, true);
    let single = BlochExchangeOperator::try_new(&[only_layer], 0.0, 0.0, 3.0e-9, 3.0e-9).unwrap();
    let zero = [[c(1.0, 0.0), c(-2.0, 0.0), c(0.5, 0.0)]];
    assert!(single
        .apply_exchange_field(&zero)
        .unwrap()
        .iter()
        .flatten()
        .all(|value| *value == c(0.0, 0.0)));

    let layers = [
        exchange_layer(0.0, 2.0e-9, 8.0e5, 1.0e-11, true),
        exchange_layer(2.0e-9, 2.0e-9, 8.0e5, 1.0e-11, false),
        exchange_layer(4.0e-9, 2.0e-9, 8.0e5, 1.0e-11, true),
    ];
    let operator = BlochExchangeOperator::try_new(&layers, 0.0, 0.0, 3.0e-9, 3.0e-9).unwrap();
    let field = operator
        .apply_exchange_field(&[[c(1.0, 0.0); 3], [c(9.0, 0.0); 3], [c(-1.0, 0.0); 3]])
        .unwrap();
    assert!(field.iter().flatten().all(|value| *value == c(0.0, 0.0)));

    let gap_layers = [
        exchange_layer(1.0e-5, 2.0e-9, 8.0e5, 1.0e-11, true),
        exchange_layer(1.0e-5 + 2.0e-9 + 1.0e-12, 2.0e-9, 8.0e5, 1.0e-11, true),
    ];
    let gap_operator =
        BlochExchangeOperator::try_new(&gap_layers, 0.0, 0.0, 3.0e-9, 3.0e-9).unwrap();
    let gap_field = gap_operator
        .apply_exchange_field(&[[c(1.0, 0.0); 3], [c(-1.0, 0.0); 3]])
        .unwrap();
    assert!(gap_field
        .iter()
        .flatten()
        .all(|value| *value == c(0.0, 0.0)));
    assert!(matches!(
        BlochExchangeOperator::try_new_contiguous(&gap_layers, 0.0, 0.0, 3.0e-9, 3.0e-9),
        Err(BlochOperatorError::NonContiguousLayers {
            first: 0,
            second: 1
        })
    ));
}

#[test]
fn exchange_resolves_dense_regular_stack_at_any_tested_origin() {
    let dz = 1.0e-9;
    let ms = 1.4e5;
    let a = 3.7e-12;
    let mu0 = 4.0e-7 * PI;
    for (count, origin) in [(100, -50.0e-9), (128, 1.0e-5)] {
        let layers = (0..count)
            .map(|i| exchange_layer(origin + (f64::from(i) + 0.5) * dz, dz, ms, a, true))
            .collect::<Vec<_>>();
        let operators = [
            BlochExchangeOperator::try_new(&layers, 0.0, 0.0, dz, dz).unwrap(),
            BlochExchangeOperator::try_new_contiguous(&layers, 0.0, 0.0, dz, dz).unwrap(),
        ];
        for mode in [1, 2, 3] {
            let angle = PI * f64::from(mode) / f64::from(count);
            let mode_profile = (0..count)
                .map(|i| [c(((f64::from(i) + 0.5) * angle).cos(), 0.0); 3])
                .collect::<Vec<_>>();
            let eigenvalue = -2.0 * a / (mu0 * ms) * 4.0 * (0.5 * angle).sin().powi(2) / dz.powi(2);
            for operator in &operators {
                let field = operator.apply_exchange_field(&mode_profile).unwrap();
                for (value, state) in field.iter().zip(&mode_profile) {
                    close(value[0].re / eigenvalue, state[0].re, 0.0, 2.0e-10);
                }
            }
        }
        let geometry = layers
            .iter()
            .map(|layer| layer.geometry)
            .collect::<Vec<_>>();
        let demag = BlochSlabOperator::try_new(&geometry, 0.0, 0.0).unwrap();
        assert_eq!(demag.tensor(1, 0).unwrap().components[2][2], c(0.0, 0.0));
    }
}

#[test]
fn exchange_face_operator_is_volume_weighted_hermitian() {
    let layers = [
        exchange_layer(-1.0e-9, 2.0e-9, 5.0e5, 2.0e-11, true),
        exchange_layer(2.0e-9, 4.0e-9, 9.0e5, 7.0e-12, true),
    ];
    let operator = BlochExchangeOperator::try_new(&layers, 0.0, 0.0, 4.0e-9, 4.0e-9).unwrap();
    let left = [[c(1.0, 0.2); 3], [c(-0.4, 0.8); 3]];
    let right = [[c(0.7, -0.3); 3], [c(0.1, 0.5); 3]];
    let applied_right = operator.apply_exchange_field(&right).unwrap();
    let applied_left = operator.apply_exchange_field(&left).unwrap();
    let mu0 = 4.0e-7 * PI;
    let half_cell_resistance = 1.0e-9 / 2.0e-11 + 2.0e-9 / 7.0e-12;
    let flux = (right[1][0] - right[0][0]) * (2.0 / (mu0 * half_cell_resistance));
    close_complex(
        applied_right[0][0] / flux,
        c(1.0 / (5.0e5 * 2.0e-9), 0.0),
        2.0e-10,
    );
    close_complex(
        applied_right[1][0] / flux,
        c(-1.0 / (9.0e5 * 4.0e-9), 0.0),
        2.0e-10,
    );
    let lhs: Complex<f64> = (0..layers.len())
        .flat_map(|i| (0..3).map(move |component| (i, component)))
        .map(|(i, component)| {
            left[i][component].conj()
                * applied_right[i][component]
                * (layers[i].saturation_magnetization_a_per_m * layers[i].geometry.thickness_z_m)
        })
        .sum();
    let rhs: Complex<f64> = (0..layers.len())
        .flat_map(|i| (0..3).map(move |component| (i, component)))
        .map(|(i, component)| {
            applied_left[i][component].conj()
                * right[i][component]
                * (layers[i].saturation_magnetization_a_per_m * layers[i].geometry.thickness_z_m)
        })
        .sum();
    close_complex(lhs, rhs, 5.0e-11);
}

#[test]
fn checked_constructor_rejects_overlapping_layers_and_nonfinite_k() {
    assert!(matches!(
        BlochSlabOperator::try_new(&[layer(0.0, 4.0e-9), layer(1.0e-9, 4.0e-9)], 0.0, 0.0),
        Err(BlochOperatorError::OverlappingLayers { .. })
    ));
    assert!(matches!(
        BlochSlabOperator::try_new(&[layer(0.0, 2.0e-9)], f64::NAN, 0.0),
        Err(BlochOperatorError::InvalidWavevector { axis: 0, .. })
    ));
}
