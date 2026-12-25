//! Independent tests on the physical FDM stack with no magnetic spacer voxels.
use super::*;
const MU0: f64 = 4e-7 * std::f64::consts::PI;

fn pair(t: f64, gap: f64, j1: f64, j2: f64) -> ProblemIR {
    let mut p = rkky_fixture(gap, t, t, true);
    for m in &mut p.materials {
        m.saturation_magnetisation = 1e6;
        m.exchange_stiffness = 1e-11;
        m.damping = 0.0;
    }
    let CouplingParametersIR::InterlayerExchange { j1: a, j2: b, .. } =
        &mut p.couplings[0].parameters
    else {
        unreachable!()
    };
    *a = j1;
    *b = Some(j2);
    p
}

fn state(p: &mut ProblemIR, a: [f64; 3], b: [f64; 3]) {
    for (m, value) in p.magnets.iter_mut().zip([a, b]) {
        m.initial_magnetization = Some(InitialMagnetizationIR::Uniform { value });
    }
}
fn evolve(dt: f64) -> StudyIR {
    StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: 28.0e9 * std::f64::consts::TAU * MU0,
            integrator: "rk4".into(),
            fixed_timestep: Some(dt),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![],
        },
        mechanics: None,
    }
}
fn run(p: ProblemIR, time: f64, device: &str) -> RunResult {
    let dir = TempDirGuard::new("iec-fdm-physics");
    let r = run_problem(&with_runtime_device(p, device), time, dir.path()).unwrap();
    assert_eq!(r.status, RunStatus::Completed);
    let meta: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.path().join("metadata.json")).unwrap()).unwrap();
    let prov = &meta["execution_provenance"];
    assert_eq!(
        prov["execution_engine"],
        if device == "cpu" {
            "cpu_reference_multilayer"
        } else {
            "cuda_native_multilayer_convolution"
        }
    );
    assert_eq!(prov["precision"], "double");
    r
}
fn minimum(
    j1: f64,
    j2: f64,
    field: f64,
    theta: f64,
    tol: f64,
    device: &str,
) -> ([f64; 3], [f64; 3]) {
    let mut p = pair(2e-9, 1e-9, j1, j2);
    let (s, c) = (theta * 0.5).sin_cos();
    state(&mut p, [c, s, 0.], [c, -s, 0.]);
    if field != 0. {
        p.energy_terms
            .push(EnergyTermIR::Zeeman { b: [field, 0., 0.] });
    }
    p.study = StudyIR::Relaxation {
        algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: RelaxStopIR {
            torque_tolerance_apm: Some(tol),
            energy_tolerance_j: None,
            max_steps: Some(800),
            max_relaxation_time_s: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![],
        },
        mechanics: None,
    };
    let r = run(p, 1e-9, device);
    for w in r.steps.windows(2) {
        assert!(
            w[1].e_total <= w[0].e_total + 1e-29,
            "energy went up: {} -> {}",
            w[0].e_total,
            w[1].e_total
        );
    }
    assert_eq!(r.final_magnetization.len(), 2);
    (r.final_magnetization[0], r.final_magnetization[1])
}

fn equilibria(device: &str) {
    for (j1, expected) in [(0.2e-3, 60.), (0., 90.)] {
        for start in [0.6, 2.1] {
            let (a, b) = minimum(j1, -0.2e-3, 0., start, 0.1, device);
            let deg = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2])
                .clamp(-1., 1.)
                .acos()
                .to_degrees();
            println!("A08 {device}: start={start} rad final={deg:.9} deg");
            assert!(
                (deg - expected).abs() < 0.1,
                "A08 {device} expected {expected}, got {deg}"
            );
        }
    }
    for tol in [1.0, 0.05] {
        let mut saturation = None;
        for mt in [
            0, 125, 250, 375, 475, 497, 498, 499, 500, 501, 502, 503, 525, 600,
        ] {
            let (a, b) = minimum(-0.5e-3, 0., mt as f64 * 1e-3, 1.9, tol, device);
            let target = (mt as f64 / 500.).min(1.0);
            for m in [a, b] {
                assert!((m[0] - target).abs() < 0.002, "A09 {device} {mt} mT: {m:?}");
            }
            if saturation.is_none() && a[0].min(b[0]) > 0.999 {
                saturation = Some(mt);
            }
        }
        println!(
            "A09 {device}: tolerance={tol} A/m saturation={} mT",
            saturation.unwrap()
        );
        assert!(
            (498..=502).contains(&saturation.unwrap()),
            "A09 {device} {saturation:?}"
        );
    }
}

// Probe the curvature of the SATURATED state with the antisymmetric surface
// mode. The sampled geometric decay is the semi-infinite discrete eigenvector.
// All energies, including the interface and bulk terms, come from the runner.
fn thick(device: &str) {
    for dz_nm in [4.0_f64, 2.0, 1.0, 0.5, 0.25, 0.125, 0.0625] {
        let dz = dz_nm * 1e-9;
        let decay = 1e-11 / (1e-11 + 2e-3 * dz);
        let mut thresholds = vec![];
        for depth in [400e-9, 800e-9] {
            let n = (depth / dz).round() as usize;
            let mut p = pair(depth, 1e-9, -2e-3, 0.);
            let hints = p
                .backend_policy
                .discretization_hints
                .as_mut()
                .unwrap()
                .fdm
                .as_mut()
                .unwrap();
            let cell = [10e-9, 10e-9, dz];
            hints.cell = cell;
            hints.default_cell = Some(cell);
            hints.per_magnet = None;
            for m in &mut p.materials {
                m.saturation_magnetisation = 1. / MU0;
                m.uniaxial_anisotropy = Some(1e5);
                m.anisotropy_axis = Some([0., 1., 0.]);
            }
            p.study = evolve(1e-16);
            let energy = |amp: f64| {
                let mut model = p.clone();
                for (i, m) in model.magnets.iter_mut().enumerate() {
                    let values = (0..n)
                        .map(|k| {
                            let (j, sign) = if i == 0 { (n - 1 - k, 1.) } else { (k, -1.) };
                            let theta = sign * amp * decay.powi(j as i32);
                            [theta.cos(), theta.sin(), 0.]
                        })
                        .collect();
                    m.initial_magnetization = Some(InitialMagnetizationIR::SampledField { values });
                }
                let r = run(model, 1e-16, device);
                let initial = &r.steps[0];
                assert_eq!(initial.step, 0);
                initial.e_total
            };
            let baseline = energy(0.);
            let norm = (1. - decay.powi(2 * n as i32)) / (1. - decay * decay);
            for amp in [0.002, 0.001] {
                let h = -(energy(amp) - baseline) / (2. * 1e5 * dz * 1e-16 * norm * amp * amp);
                let expected = 1. + 4e-6 / (1e5 * (1e-11 + 2e-3 * dz));
                assert!(
                    (h / expected - 1.).abs() < 0.002,
                    "A10 {device} {dz_nm} nm h={h}, expected {expected}"
                );
                if dz_nm <= 0.125 {
                    assert!((h / 5. - 1.).abs() <= 0.02);
                }
                thresholds.push(h);
            }
        }
        assert!(thresholds
            .iter()
            .all(|h| (h / thresholds[0] - 1.).abs() < 0.002));
        println!("A10 {device}: dz={dz_nm} nm h={thresholds:?}");
    }
}

fn modes(device: &str) {
    for (sign, expected) in [(1., 2.8e9), (-1., 16.8e9)] {
        for (dt, amp) in [(1e-13, 1e-4_f64), (5e-14, 5e-5)] {
            let mut p = pair(2e-9, 1e-9, 0.5e-3, 0.);
            let x = (1. - amp * amp).sqrt();
            state(&mut p, [x, amp, 0.], [x, sign * amp, 0.]);
            p.energy_terms
                .push(EnergyTermIR::Zeeman { b: [0.1, 0., 0.] });
            p.study = evolve(dt);
            let t = 7e-12;
            let r = run(p, t, device);
            let [a, b] = r.final_magnetization.as_slice() else {
                panic!("expected two magnetic cells")
            };
            let f = a[2].atan2(a[1]).abs() / (std::f64::consts::TAU * t);
            println!("A11 {device}: dt={dt:e} s mode={} GHz", f * 1e-9);
            assert!((f / expected - 1.).abs() < 0.005, "A11 {device} f={f}");
            assert!((a[1] - sign * b[1]).abs() + (a[2] - sign * b[2]).abs() < 1e-7);
        }
    }
}

// Four energy measurements isolate the field of the lower prism at one
// central receiving cell. Self-demag and the receiver's exchange cancel.
fn stray(device: &str) {
    let ms = 1e6;
    for gap_nm in [0.6_f64, 1.2] {
        let face = |z: f64| 100_f64.atan2(z * (200. + z * z).sqrt()) / std::f64::consts::PI;
        let point = face(gap_nm + 1.) - face(gap_nm + 3.);
        for n in [7usize, 15] {
            let mut p = pair(2e-9, gap_nm * 1e-9, 0., 0.);
            for entry in &mut p.geometry.entries {
                let GeometryEntryIR::Translate { base, .. } = entry else {
                    unreachable!()
                };
                let GeometryEntryIR::Box { size, .. } = base.as_mut() else {
                    unreachable!()
                };
                size[0] = 20e-9;
                size[1] = 20e-9;
            }
            let dx = 20e-9 / n as f64;
            let h = p
                .backend_policy
                .discretization_hints
                .as_mut()
                .unwrap()
                .fdm
                .as_mut()
                .unwrap();
            h.cell = [dx, dx, 2e-9];
            h.default_cell = Some(h.cell);
            h.per_magnet = None;
            h.demag = saf_two_layer_base_problem(true, true)
                .backend_policy
                .discretization_hints
                .unwrap()
                .fdm
                .unwrap()
                .demag;
            p.energy_terms.push(EnergyTermIR::Demag {
                realization: Default::default(),
            });
            p.study = evolve(1e-16);
            let energy = |source: f64, receiver: f64| {
                let mut m = p.clone();
                m.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
                    value: [0., 0., source],
                });
                let mut values = vec![[0., 0., 1.]; n * n];
                values[n * n / 2][2] = receiver;
                m.magnets[1].initial_magnetization =
                    Some(InitialMagnetizationIR::SampledField { values });
                let r = run(m, 1e-16, device);
                assert_eq!(r.steps[0].step, 0);
                r.steps[0].e_demag
            };
            let field = (energy(1., -1.) + energy(-1., 1.) - energy(1., 1.) - energy(-1., -1.))
                / (4. * MU0 * ms * ms * dx * dx * 2e-9);
            println!("B05 {device}: gap={gap_nm} nm grid={n} Hz/Ms={field:.10} point={point:.10}");
            if n == 15 {
                assert!(
                    (field / point - 1.).abs() < 0.01,
                    "B05 {device} {gap_nm} nm: {field} vs {point}"
                );
            }
        }
    }
}

#[test]
fn rkky_ab_cpu_minima_and_saturation() {
    equilibria("cpu");
}
#[test]
fn rkky_ab_cpu_thick_limit() {
    thick("cpu");
}
#[test]
fn rkky_ab_cpu_modes() {
    modes("cpu");
}
#[test]
fn rkky_ab_cpu_shifted_demag() {
    stray("cpu");
}
#[cfg(feature = "cuda")]
#[test]
fn rkky_ab_cuda_minima_and_saturation() {
    equilibria("cuda");
}
#[cfg(feature = "cuda")]
#[test]
fn rkky_ab_cuda_thick_limit() {
    thick("cuda");
}
#[cfg(feature = "cuda")]
#[test]
fn rkky_ab_cuda_modes() {
    modes("cuda");
}
#[cfg(feature = "cuda")]
#[test]
fn rkky_ab_cuda_shifted_demag() {
    stray("cuda");
}
