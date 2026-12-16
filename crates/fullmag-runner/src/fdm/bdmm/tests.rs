use super::field::FieldPlan;
use super::{cross, dot, normalize, Cell, Interface, Model, MU0};
use num_complex::Complex as C;

fn model(nx: usize, nz: usize) -> Model {
    let count = nx * nz;
    Model {
        nx,
        nz,
        spacing: [1.0e-9, 1.0e-9, 3.0e-9],
        cells: vec![
            Cell {
                ms: 8.0e5,
                aex: 1.3e-11,
                ku1: 0.0,
                axis: [0.0, 0.0, 1.0],
                dmi: 0.0
            };
            count
        ],
        m0: vec![[1.0, 0.0, 0.0]; count],
        bias: [2.0e4, 0.0, 0.0],
        gamma0: 2.211e5,
        demag: true,
        interfaces: Vec::new(),
    }
}

#[test]
fn uniform_film_matches_discrete_dipole_exchange_kittel() {
    let m = model(1, 1);
    let q = [1.1e8_f64, 0.4e8_f64];
    let modes = m.solve(q, None, None).unwrap();
    assert_eq!(modes.len(), 1);
    let c = &m.cells[0];
    let [dx, dy, dz] = m.spacing;
    let k = q[0].hypot(q[1]);
    let kh = k * dz;
    let p = 1.0 + (-kh).exp_m1() / kh;
    let ex = 2.0 * c.aex / (MU0 * c.ms)
        * 4.0
        * ((0.5 * q[0] * dx).sin().powi(2) / dx.powi(2)
            + (0.5 * q[1] * dy).sin().powi(2) / dy.powi(2));
    let hy = m.bias[0] + ex + c.ms * p * q[1].powi(2) / k.powi(2);
    let hz = m.bias[0] + ex + c.ms * (1.0 - p);
    let expected = m.gamma0 * (hy * hz).sqrt();
    assert!((modes[0].omega / expected - 1.0).abs() < 1.0e-9);
    assert!(modes[0].residual < 1.0e-9);
    assert!(!modes[0].zero);
    let reversed = m.solve([-q[0], -q[1]], None, None).unwrap();
    assert!((reversed[0].omega / expected - 1.0).abs() < 1.0e-9);
    let norm = modes[0]
        .envelope
        .iter()
        .flatten()
        .map(|v| v.norm_sqr())
        .sum::<f64>();
    assert!((norm - 1.0).abs() < 1.0e-12);
}

#[test]
fn goldstone_kernel_is_retained_and_negative_curvature_is_rejected() {
    let mut m = model(1, 1);
    m.bias = [0.0; 3];
    let modes = m.solve([0.0; 2], None, None).unwrap();
    assert!(modes
        .iter()
        .any(|mode| mode.zero && mode.omega == 0.0 && mode.residual < 1.0e-9));
    m.demag = false;
    m.cells[0].aex = 0.0;
    m.bias = [-1.0e4, 0.0, 0.0];
    assert!(m.prepare(false).is_ok());
    let error = m.solve([0.0; 2], None, None).unwrap_err();
    assert!(error.contains("unstable"), "{error}");
}

fn stripe_film(nx: usize) -> Model {
    let mut m = model(nx, 1);
    let dx = 116e-9 / m.nx as f64;
    m.spacing = [dx, dx, 8e-9];
    m.bias = [0.0; 3];
    for i in 0..m.nx {
        let angle = std::f64::consts::TAU * i as f64 / m.nx as f64;
        m.m0[i] = [angle.sin(), 0.0, angle.cos()];
        m.cells[i].aex = 10e-12;
        m.cells[i].ku1 = 650e3;
        m.cells[i].dmi = -1.82387e-3;
    }
    m
}

#[test]
fn stripe_translation_survives_refinement_at_gamma() {
    let mut m = stripe_film(81);
    let equilibrium = m.prepare(true).unwrap();
    let modes = m
        .prepared()
        .unwrap()
        .solve_lowest([0.0; 2], None, None, 2)
        .unwrap();
    assert!(equilibrium.torque < 1e-5, "{equilibrium:?}");
    assert_eq!(modes.len(), 2);
    assert!(modes[0].zero && modes[0].residual < 1e-7);
    // Independent planar stiffness blocks after minimization on this grid.
    let f = modes[1].omega / std::f64::consts::TAU;
    assert!((f - 2.79715149e9).abs() < 1e5, "{f}");
}

#[test]
fn stripe_zone_edge_retains_each_close_frequency_with_its_own_profile() {
    let mut m = stripe_film(61);
    m.prepare(true).unwrap();
    let state = m.prepared().unwrap();
    for sign in [-1.0, 1.0] {
        let q = [sign * std::f64::consts::PI / 116e-9, 0.0];
        let modes = state.solve_lowest(q, None, None, 8).unwrap();
        assert_eq!(modes.len(), 8);
        // The last two bands are about 12 kHz apart at 48 GHz. Frequency
        // comparisons alone would miss assigning their envelopes in reverse.
        let gap_hz = (modes[7].omega - modes[6].omega) / std::f64::consts::TAU;
        assert!((10_000.0..15_000.0).contains(&gap_hz), "{gap_hz}");
        for mode in &modes {
            assert!(mode.residual < 1e-10, "{}", mode.residual);
        }
    }
}

#[test]
fn stiffness_kernel_depends_on_eigenvalues_instead_of_diagonal_pivots() {
    let mut m = model(1, 1);
    m.demag = false;
    m.bias[0] = 1e6;
    let u = std::f64::consts::FRAC_1_SQRT_2;
    m.cells[0].axis = [0.0, u, u];
    // A rotated soft axis has a second squared pivot close to 2 * lambda.
    // Here lambda is 0.75 times the spectral cutoff, below both pivots.
    let cutoff = 256.0 * f64::EPSILON * 2.0 * 5e5;
    let factor = 0.5 * MU0 * m.cells[0].ms;
    m.cells[0].ku1 = factor * (m.bias[0] - 0.75 * cutoff);
    assert!(m.solve([0.0; 2], None, None).unwrap()[0].zero);
    m.cells[0].ku1 = factor * (m.bias[0] - 100.0 * cutoff);
    assert!(!m.solve([0.0; 2], None, None).unwrap()[0].zero);
    m.cells[0].ku1 = factor * (m.bias[0] + 100.0 * cutoff);
    assert!(m
        .solve([0.0; 2], None, None)
        .unwrap_err()
        .contains("unstable"));
}

#[test]
fn supplied_state_must_be_stationary_and_relaxation_decreases_energy() {
    let mut m = model(1, 1);
    m.demag = false;
    m.cells[0].aex = 0.0;
    m.m0[0] = [0.0, 1.0, 0.0];
    assert!(m.prepare(false).unwrap_err().contains("not stationary"));
    let initial = m.prepare(false).err().unwrap();
    assert!(initial.contains("not stationary"));
    let plan = FieldPlan::new(&m, [0.0; 2]).unwrap();
    let (_, energy_before, _) = m.static_field_and_energy(&plan, &m.m0).unwrap();
    let relaxed = m.prepare(true).unwrap();
    assert!(relaxed.iterations > 0);
    assert!(relaxed.torque <= 1.0e-3);
    assert!(relaxed.energy_j < energy_before);
    assert!(m.m0[0][0] > 0.999999);
}

#[test]
fn fourier_truncation_matches_folded_homogeneous_branches() {
    let mut m = model(5, 1);
    m.demag = false;
    let q = [
        0.1 * std::f64::consts::PI / (m.nx as f64 * m.spacing[0]),
        0.0,
    ];
    let full = m.solve(q, None, None).unwrap();
    let truncated = m.solve(q, Some(1), Some(1)).unwrap();
    assert_eq!(full.len(), 5);
    assert_eq!(truncated.len(), 3);
    for (a, b) in full.iter().zip(&truncated) {
        assert!((a.omega / b.omega - 1.0).abs() < 1.0e-8);
        assert!(b.residual < 1.0e-8);
    }
    assert!(m.solve(q, Some(3), None).is_err());
    assert!(m.solve(q, None, Some(0)).is_err());
}

#[test]
fn thickness_projection_reports_full_residual() {
    let mut m = model(1, 3);
    m.demag = false;
    m.cells[0].ku1 = 1.0e3;
    m.cells[2].ku1 = -1.0e3;
    let reduced = m.solve([0.0; 2], None, Some(1)).unwrap();
    assert_eq!(reduced.len(), 1);
    assert!(reduced[0].residual > 1.0e-5);
    let full = m.solve([0.0; 2], None, None).unwrap();
    assert!(full.iter().all(|mode| mode.residual < 1.0e-8));
}

#[test]
fn spiral_translation_is_a_static_field_null_direction() {
    let mut m = model(9, 1);
    let g = std::f64::consts::TAU / (m.nx as f64 * m.spacing[0]);
    let kh = g * m.spacing[2];
    let nzz = -(-kh).exp_m1() / kh;
    let ku = 0.5 * MU0 * m.cells[0].ms.powi(2) * nzz;
    for x in 0..m.nx {
        let theta = std::f64::consts::TAU * x as f64 / m.nx as f64;
        let (s, c) = theta.sin_cos();
        m.m0[x] = [0.0, s, c];
        m.cells[x].aex = 0.0;
        m.cells[x].ku1 = ku;
    }
    m.bias = [0.0; 3];
    let equilibrium = m.prepare(false).unwrap();
    assert!(equilibrium.torque < 1.0e-5, "{}", equilibrium.torque);
    let plan = FieldPlan::new(&m, [0.0; 2]).unwrap();
    let derivative = (0..m.nx)
        .map(|x| {
            let theta = std::f64::consts::TAU * x as f64 / m.nx as f64;
            let (s, c) = theta.sin_cos();
            [C::new(0.0, 0.0), C::new(c, 0.0), C::new(-s, 0.0)]
        })
        .collect::<Vec<_>>();
    let dh = plan.apply(&m, &derivative, Some(&m.m0), false).unwrap();
    let max = dh.iter().flatten().map(|v| v.norm()).fold(0.0, f64::max);
    assert!(max < 1.0e-5, "translation field {max:e}");
}

fn textured_model() -> Model {
    let mut m = model(5, 2);
    m.bias = [1.0e4, -2.0e3, 5.0e3];
    m.interfaces.push(Interface {
        lower: 0,
        upper: 1,
        j1: -3.0e-4,
        j2: 1.0e-4,
    });
    for i in 0..m.m0.len() {
        m.m0[i] = normalize([1.0, 0.15 * i as f64, 0.4 * (i as f64).sin()]).unwrap();
        m.cells[i].ms *= 1.0 + 0.02 * i as f64;
        m.cells[i].ku1 = 2.0e4 * (i as f64 - 2.0);
        m.cells[i].dmi = 1.0e-4 * (1.0 + 0.03 * i as f64);
    }
    m
}

#[test]
fn field_jacobian_matches_finite_differences_including_biquadratic_iec() {
    let m = textured_model();
    let plan = FieldPlan::new(&m, [0.0; 2]).unwrap();
    let eps = 1.0e-6;
    let delta = (0..m.m0.len())
        .map(|i| {
            [
                C::new(0.07 * (i as f64 + 0.1).cos(), 0.0),
                C::new(0.09 * (i as f64 + 0.2).sin(), 0.0),
                C::new(-0.05, 0.0),
            ]
        })
        .collect::<Vec<_>>();
    let plus =
        m.m0.iter()
            .zip(&delta)
            .map(|(v, d)| std::array::from_fn(|a| C::new(v[a], 0.0) + d[a] * eps))
            .collect::<Vec<_>>();
    let minus =
        m.m0.iter()
            .zip(&delta)
            .map(|(v, d)| std::array::from_fn(|a| C::new(v[a], 0.0) - d[a] * eps))
            .collect::<Vec<_>>();
    let hp = plan.apply(&m, &plus, None, false).unwrap();
    let hm = plan.apply(&m, &minus, None, false).unwrap();
    let exact = plan.apply(&m, &delta, Some(&m.m0), false).unwrap();
    let mut error = 0.0_f64;
    let mut scale = 0.0_f64;
    for ((p, n), e) in hp.iter().zip(hm).zip(exact) {
        for a in 0..3 {
            error = error.max(((p[a] - n[a]) / (2.0 * eps) - e[a]).norm());
            scale = scale.max(e[a].norm());
        }
    }
    assert!(error / scale < 1.0e-8, "relative error {}", error / scale);
}

#[test]
fn complex_bloch_field_is_moment_weighted_self_adjoint() {
    let m = textured_model();
    let plan = FieldPlan::new(&m, [0.3e8, -0.5e8]).unwrap();
    let u = (0..m.m0.len())
        .map(|i| {
            std::array::from_fn(|a| {
                C::new(
                    (0.2 * (i + a + 1) as f64).sin(),
                    (0.7 * (i + 2 * a + 1) as f64).cos(),
                )
            })
        })
        .collect::<Vec<_>>();
    let v = (0..m.m0.len())
        .map(|i| {
            std::array::from_fn(|a| {
                C::new(
                    (0.4 * (i + 3 * a + 1) as f64).cos(),
                    (0.3 * (i + a + 1) as f64).sin(),
                )
            })
        })
        .collect::<Vec<_>>();
    let hu = plan.apply(&m, &u, Some(&m.m0), false).unwrap();
    let hv = plan.apply(&m, &v, Some(&m.m0), false).unwrap();
    let mut lhs = C::new(0.0, 0.0);
    let mut rhs = C::new(0.0, 0.0);
    for i in 0..u.len() {
        for a in 0..3 {
            lhs += u[i][a].conj() * hv[i][a] * m.cells[i].ms;
            rhs += hu[i][a].conj() * v[i][a] * m.cells[i].ms;
        }
    }
    assert!((lhs - rhs).norm() < 1.0e-12 * lhs.norm().max(rhs.norm()));
}

#[test]
fn interfacial_dmi_splits_signed_wavevectors() {
    let mut m = model(1, 1);
    m.demag = false;
    m.cells[0].aex = 0.0;
    m.cells[0].dmi = 1.0e-4;
    m.m0[0] = [0.0, 1.0, 0.0];
    m.bias = [0.0, 2.0e5, 0.0];
    let q = 1.0e8;
    let positive = m.solve([q, 0.0], None, None).unwrap()[0].omega;
    let negative = m.solve([-q, 0.0], None, None).unwrap()[0].omega;
    let expected_difference = 4.0 * m.gamma0 * m.cells[0].dmi * (q * m.spacing[0]).sin()
        / (MU0 * m.cells[0].ms * m.spacing[0]);
    assert!(((positive - negative).abs() / expected_difference - 1.0).abs() < 1.0e-9);
}

#[test]
fn chiral_spiral_has_a_translation_goldstone_mode() {
    let mut m = model(32, 1);
    m.spacing[0] = 2.0e-9;
    m.spacing[1] = 2.0e-9;
    m.demag = false;
    m.bias = [0.0; 3];
    let angle = std::f64::consts::TAU / m.nx as f64;
    let dmi = -2.0 * m.cells[0].aex / m.spacing[0] * angle.tan();
    for x in 0..m.nx {
        let (s, c) = (angle * x as f64).sin_cos();
        m.m0[x] = [s, 0.0, c];
        m.cells[x].dmi = dmi;
    }
    let equilibrium = m.prepare(false).unwrap();
    assert!(equilibrium.torque < 1.0e-5);
    let modes = m
        .prepared()
        .unwrap()
        .solve_lowest([0.0; 2], None, None, 2)
        .unwrap();
    assert!(modes.iter().any(|mode| mode.zero && mode.residual < 1.0e-7));
}

#[test]
fn local_frames_are_tangent_for_a_rotating_texture() {
    let mut m = model(11, 2);
    for i in 0..m.m0.len() {
        let theta = std::f64::consts::TAU * (i % m.nx) as f64 / m.nx as f64;
        m.m0[i] = [0.0, theta.sin(), theta.cos()];
    }
    let frames = super::spectrum::frames(&m).unwrap();
    for (frame, spin) in frames.iter().zip(&m.m0) {
        assert!(dot(frame[0], *spin).abs() < 1.0e-12);
        assert!(dot(frame[1], *spin).abs() < 1.0e-12);
        assert!(dot(cross(frame[0], frame[1]), *spin) > 1.0 - 1.0e-12);
    }
}
