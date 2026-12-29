use fullmag_ir::*;
use serde_json::{json, Value};
use std::f64::consts::PI;

const T1: f64 = 2e-9;
const T2: f64 = 4e-9;
const MS1: f64 = 1e6;
const MS2: f64 = 0.8e6;
const MU0: f64 = 4e-7 * PI;
const AREA: f64 = 1e-16;

type Make = fn(f64, f64, f64, bool) -> ProblemIR;

#[derive(Clone, Copy)]
struct Point {
    d: f64,
    j1: f64,
    j2: f64,
}

#[derive(Default)]
struct Errors {
    energy: f64,
    field: f64,
    torque: f64,
    recovered: f64,
    constant: f64,
    runs: Vec<Value>,
}

#[path = "material.rs"]
mod material;
pub use material::suite as material_suite;

#[path = "finite.rs"]
mod finite;
pub use finite::suite as finite_suite;

fn synthetic() -> Value {
    json!({
        "version": "iec_table.v1", "material": "Ru",
        "series_id": "synthetic.c01", "stack": "synthetic FM/Ru/FM",
        "source": "C01 synthetic", "conditions": "numerical fixture",
        "temperature_k": 300.0, "interpolation": "linear",
        "thickness_unit": "m", "energy_unit": "J/m2",
        "points": [
            {"d_m": 0.6e-9, "j1": -0.5e-3, "j2": 0.10e-3},
            {"d_m": 0.8e-9, "j1": -0.25e-3, "j2": -0.15e-3},
            {"d_m": 1.0e-9, "j1": 0.25e-3, "j2": 0.20e-3},
            {"d_m": 1.2e-9, "j1": 0.5e-3, "j2": -0.25e-3}
        ]
    })
}

fn table_problem(make: Make, d: f64, law: &Value) -> ProblemIR {
    let mut p = make(d, T1, T2, true);
    bind_table(&mut p, law);
    p
}

fn bind_table(p: &mut ProblemIR, law: &Value) {
    let old = serde_json::to_value(&p.couplings[0].parameters).unwrap();
    let mut binding = old["binding"].clone();
    assert_eq!(binding["requested_kind"], "interlayer_exchange");
    assert!(binding["spacer"].is_object());
    binding["version"] = json!("table_iec.v1");
    p.couplings[0].parameters = serde_json::from_value(json!({
        "kind": "interlayer_exchange_table", "binding": binding, "law": law
    }))
    .expect("typed table IEC");
}

fn table_sample(
    mut p: ProblemIR,
    fem: bool,
    device: &str,
    theta: f64,
    point: Point,
) -> (fullmag_runner::StepStats, Value) {
    p.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: [1., 0., 0.],
    });
    p.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: [theta.cos(), theta.sin(), 0.],
    });
    super::recorded_sample(p, fem, device, Some((point.j1, point.j2)))
}

fn check_error(label: &str, actual: f64, expected: f64, scale: f64) -> f64 {
    let error = (actual - expected).abs() / scale;
    assert!(
        error <= 1e-8,
        "{label}: actual={actual:e} expected={expected:e} normalized={error:e}"
    );
    error
}

// The reference uses the interface energy directly and its analytic gradient.
// FEM reports the maximum P1 trace field at a half-mass surface node.
fn measure(
    make: Make,
    fem: bool,
    device: &str,
    law: &Value,
    point: Point,
    errors: &mut Errors,
) -> [f64; 3] {
    let p = table_problem(make, point.d, law);
    let control = make(point.d, T1, T2, true);
    let mut energies = [0.; 3];
    for (i, theta) in [0., PI / 3., PI / 2., PI].into_iter().enumerate() {
        let (s, record) = table_sample(p.clone(), fem, device, theta, point);
        errors.runs.push(record);
        let off = super::sample(
            control.clone(),
            fem,
            device,
            [1., 0., 0.],
            [theta.cos(), theta.sin(), 0.],
            0.,
            0.,
        );
        let c = theta.cos();
        let density = (s.e_total - off.e_total) / AREA;
        let expected = -point.j1 * c - point.j2 * c * c;
        check_error(
            "IEC in exchange energy",
            (s.e_ex - off.e_ex) / AREA,
            expected,
            1e-3,
        );
        errors.energy = errors
            .energy
            .max(check_error("C energy", density, expected, 1e-3));
        if i == 0 {
            energies[0] = density;
        }
        if i == 2 {
            energies[1] = density;
        }
        if i == 3 {
            energies[2] = density;
        }
        if i == 1 {
            let q = (point.j1 + 2. * point.j2 * c).abs();
            let h = (q / (MU0 * MS1 * T1)).max(q / (MU0 * MS2 * T2));
            let trace = if fem { 2. } else { 1. };
            errors.field = errors
                .field
                .max(check_error("C field", s.max_h_eff / trace, h, 1e6));
            errors.torque = errors.torque.max(check_error(
                "C torque",
                s.max_torque_Apm / trace,
                h * theta.sin().abs(),
                1e6,
            ));
            let fixed = super::sample(
                control.clone(),
                fem,
                device,
                [1., 0., 0.],
                [theta.cos(), theta.sin(), 0.],
                point.j1,
                point.j2,
            );
            errors.constant = errors.constant.max(check_error(
                "C versus constant",
                (s.e_total - fixed.e_total) / AREA,
                0.,
                1e-3,
            ));
            errors.constant = errors.constant.max(check_error(
                "C versus constant field",
                s.max_h_eff / trace,
                fixed.max_h_eff / trace,
                1e6,
            ));
            errors.constant = errors.constant.max(check_error(
                "C versus constant torque",
                s.max_torque_Apm / trace,
                fixed.max_torque_Apm / trace,
                1e6,
            ));
        }
    }
    errors.recovered = errors.recovered.max(check_error(
        "C recovered J1",
        (energies[2] - energies[0]) / 2.,
        point.j1,
        1e-3,
    ));
    errors.recovered = errors.recovered.max(check_error(
        "C recovered J2",
        energies[1] - (energies[0] + energies[2]) / 2.,
        point.j2,
        1e-3,
    ));
    energies
}

fn report(label: &str, fem: bool, device: &str, n: usize, e: &Errors) {
    println!("{label} {device} fem={fem}: n={n} max_norm_energy={:e} field={:e} torque={:e} recovered={:e} constant={:e}",
        e.energy, e.field, e.torque, e.recovered, e.constant);
}

pub fn suite(make: fn(f64, f64, f64, bool) -> ProblemIR, fem: bool, device: &str) {
    let law = synthetic();
    // Independent midpoint values include the J1 zero crossing at 0.9 nm.
    let points = [
        Point {
            d: 0.6e-9,
            j1: -0.5e-3,
            j2: 0.10e-3,
        },
        Point {
            d: 0.7e-9,
            j1: -0.375e-3,
            j2: -0.025e-3,
        },
        Point {
            d: 0.8e-9,
            j1: -0.25e-3,
            j2: -0.15e-3,
        },
        Point {
            d: 0.9e-9,
            j1: 0.,
            j2: 0.025e-3,
        },
        Point {
            d: 1.0e-9,
            j1: 0.25e-3,
            j2: 0.20e-3,
        },
        Point {
            d: 1.1e-9,
            j1: 0.375e-3,
            j2: -0.025e-3,
        },
        Point {
            d: 1.2e-9,
            j1: 0.5e-3,
            j2: -0.25e-3,
        },
    ];
    let mut e = Errors::default();
    for point in points {
        measure(make, fem, device, &law, point, &mut e);
    }
    report("C01", fem, device, points.len(), &e);

    // Modify only the calibration, retaining the same physical geometry.
    let mut changed = law.clone();
    for p in changed["points"].as_array_mut().unwrap() {
        p["j1"] = json!(p["j1"].as_f64().unwrap() + 0.125e-3);
        p["j2"] = json!(p["j2"].as_f64().unwrap() - 0.075e-3);
    }
    let original_point = Point {
        d: 0.9e-9,
        j1: 0.,
        j2: 0.025e-3,
    };
    let changed_point = Point {
        d: 0.9e-9,
        j1: 0.125e-3,
        j2: -0.05e-3,
    };
    let original = table_problem(make, original_point.d, &law);
    let mut updated = original.clone();
    updated.couplings[0].parameters = table_problem(make, changed_point.d, &changed).couplings[0]
        .parameters
        .clone();
    let (before, _) = table_sample(original, fem, device, PI / 3., original_point);
    let (after, _) = table_sample(updated, fem, device, PI / 3., changed_point);
    let delta = (after.e_total - before.e_total) / AREA;
    let c = (PI / 3.).cos();
    check_error(
        "C changed table at fixed geometry",
        delta,
        -(changed_point.j1 - original_point.j1) * c
            - (changed_point.j2 - original_point.j2) * c * c,
        1e-3,
    );
    let mut e = Errors::default();
    measure(make, fem, device, &changed, changed_point, &mut e);
    for d in [0.59e-9, 1.21e-9] {
        let p = super::prepare(table_problem(make, d, &law), fem, device);
        let err = fullmag_plan::plan(&p).expect_err("extrapolation must fail closed");
        let reasons = err.reasons.join("; ");
        assert!(
            reasons.contains("outside") && reasons.contains("extrapolation"),
            "{reasons}"
        );
    }
    report("C02", fem, device, 1, &e);

    // Check the transport of digitized coefficients into the native operator.
    let source: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/validation/rkky/ru-py-2007.json"
    )))
    .expect("literature IEC law JSON");
    let typed: IecTableIR = serde_json::from_value(source.clone()).expect("literature IEC law");
    assert!(typed.points.len() >= 3);
    let mut e = Errors::default();
    for p in &typed.points {
        measure(
            make,
            fem,
            device,
            &source,
            Point {
                d: p.d_m,
                j1: p.j1,
                j2: p.j2,
            },
            &mut e,
        );
    }
    let a = &typed.points[0];
    let b = &typed.points[1];
    measure(
        make,
        fem,
        device,
        &source,
        Point {
            d: (a.d_m + b.d_m) / 2.,
            j1: (a.j1 + b.j1) / 2.,
            j2: (a.j2 + b.j2) / 2.,
        },
        &mut e,
    );
    report("C04", fem, device, typed.points.len() + 1, &e);
    remanence(make, fem, device, &source);
}

// Symmetric Py(30 nm)/Ru(0.49 nm)/Py(30 nm) in the macrospin limit.
// This tests the measured remanence scale without fitting any new parameter.
// Domain structure, anisotropy and demagnetization are deliberately suppressed.
fn remanence(make: Make, fem: bool, device: &str, law: &Value) {
    let mut p = make(0.49e-9, 30e-9, 30e-9, true);
    p.couplings[0].parameters = table_problem(make, 0.49e-9, law).couplings[0]
        .parameters
        .clone();
    for m in &mut p.materials {
        m.saturation_magnetisation = 8e5;
        m.exchange_stiffness = 1.3e-11;
    }
    // Rebuild the v3 certificate after changing Ms and Aex to the Py values.
    super::super::rkky_refresh(&mut p);
    for (m, y) in p.magnets.iter_mut().zip([0.6, -0.6]) {
        m.initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: [0.8, y, 0.],
        });
    }
    let mut p = super::prepare(p, fem, device);
    p.study = StudyIR::Relaxation {
        algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: RelaxStopIR {
            torque_tolerance_apm: Some(0.1),
            energy_tolerance_j: None,
            max_steps: Some(2000),
            max_relaxation_time_s: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![],
        },
        mechanics: None,
    };
    let dir = super::Dir::new();
    let run = fullmag_runner::run_problem(&p, 1e-9, &dir.0).unwrap();
    assert_eq!(run.status, fullmag_runner::RunStatus::Completed);
    for w in run.steps.windows(2) {
        assert!(w[1].e_total <= w[0].e_total + 1e-29);
    }
    let meta: Value =
        serde_json::from_slice(&std::fs::read(dir.0.join("metadata.json")).unwrap()).unwrap();
    let prov = &meta["execution_provenance"];
    let engine = match (fem, device) {
        (true, "cpu") => "fem_cpu_native",
        (true, _) => "fem_native_gpu",
        (false, "cpu") => "cpu_reference_multilayer",
        (false, _) => "cuda_native_multilayer_convolution",
    };
    assert_eq!(prov["execution_engine"], engine);
    assert_eq!(prov["precision"], "double");
    assert!(prov.get("resolved_fallback").is_none_or(|v| v.is_null()));
    let m = run.final_magnetization;
    assert_eq!(m.len(), if fem { 36 } else { 2 });
    let count = m.len() / 2;
    let average = |part: &[[f64; 3]]| -> [f64; 3] {
        std::array::from_fn(|i| part.iter().map(|v| v[i]).sum::<f64>() / count as f64)
    };
    let (a, b) = (average(&m[..count]), average(&m[count..]));
    let ratio = (0..3).map(|i| (a[i] + b[i]).powi(2)).sum::<f64>().sqrt() / 2.;
    let expected = ((1.0_f64 - 377. / (2. * 513.)) / 2.).sqrt();
    println!("C04 {device} fem={fem}: d_nm=0.49 remanence={ratio:.10} expected={expected:.10}");
    assert!((ratio - expected).abs() < 1e-3);
    assert!((0.55..=0.60).contains(&ratio));
}
