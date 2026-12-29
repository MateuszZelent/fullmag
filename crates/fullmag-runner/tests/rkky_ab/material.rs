//! Blocked C04 measurements. Only the calibration subset and query coordinates
//! are linked into this probe. Experimental responses are scored in Python.
#[path = "material_predictor.rs"]
mod predictor;

use super::super::{prepare, Dir};
use super::{bind_table, measure, Errors, Make, Point, MU0};
use fullmag_ir::*;
use fullmag_runner::{run_problem, RunStatus};
use serde_json::{json, Value};
use std::f64::consts::TAU;

struct Lane<'a> {
    make: Make,
    fem: bool,
    device: &'a str,
    spec: &'a Value,
}

impl Lane<'_> {
    fn py(&self, key: &str) -> f64 {
        self.spec["py"][key].as_f64().unwrap()
    }

    fn emit(&self, mut row: Value) {
        row["solver"] = json!(if self.fem { "fem" } else { "fdm" });
        row["device"] = json!(if self.device == "cpu" { "cpu" } else { "gpu" });
        println!("C04 {}", row);
    }

    fn py_problem(&self, thickness_nm: f64, bias: f64, x: f64, y: f64, sign: f64) -> ProblemIR {
        let d = thickness_nm * 1e-9;
        let t = self.py("t_m");
        let mut p = (self.make)(d, t, t, true);
        let law = &self.spec["cases"]["py30"]["law"];
        bind_table(&mut p, law);
        for m in &mut p.materials {
            m.saturation_magnetisation = self.py("ms_A_m");
            m.exchange_stiffness = self.py("exchange_J_m");
            m.damping = 0.0;
        }
        for (m, v) in p.magnets.iter_mut().zip([y, sign * y]) {
            m.initial_magnetization = Some(InitialMagnetizationIR::Uniform { value: [x, v, 0.] });
        }
        p.energy_terms
            .push(EnergyTermIR::Zeeman { b: [bias, 0., 0.] });
        super::super::super::rkky_refresh(&mut p);
        prepare(p, self.fem, self.device)
    }

    fn run(&self, p: &ProblemIR, duration: f64, nz: u32) -> (Value, Vec<[f64; 3]>) {
        let dir = Dir::new();
        let r = run_problem(p, duration, &dir.0).expect("C04 execution");
        assert_eq!(r.status, RunStatus::Completed);
        let meta: Value =
            serde_json::from_slice(&std::fs::read(dir.0.join("metadata.json")).unwrap()).unwrap();
        let mut row = super::super::execution_record(
            &meta["execution_provenance"],
            &p.couplings[0].coupling_id,
        );
        assert_eq!(
            row["series_id"],
            self.spec["cases"]["py30"]["law"]["series_id"]
        );
        assert_eq!(row["fallback"], false);
        assert_eq!(row["precision"], "double");
        let m = r.final_magnetization;
        let width = if self.fem { 9 } else { 1 };
        assert_eq!(m.len(), width * 2 * (nz as usize + usize::from(self.fem)));
        assert!(m.iter().flatten().all(|v| v.is_finite()));
        row["nz"] = json!(nz);
        row["steps"] = json!(r.steps.len());
        row["last_torque_A_m"] = json!(r.steps.last().map(|s| s.max_torque_Apm));
        row["last_time_s"] = json!(r.steps.last().map(|s| s.time));
        (row, m)
    }

    fn planes(&self, m: &[[f64; 3]]) -> Vec<[f64; 3]> {
        // Triangle incidence on the uniform 2 x 2 P1 cross section.
        let weights = [2., 3., 1., 3., 6., 3., 1., 3., 2.];
        m.chunks_exact(if self.fem { 9 } else { 1 })
            .map(|part| {
                if self.fem {
                    std::array::from_fn(|i| {
                        part.iter().zip(weights).map(|(v, w)| v[i] * w).sum::<f64>() / 24.
                    })
                } else {
                    part[0]
                }
            })
            .collect()
    }

    fn mean(&self, planes: &[[f64; 3]]) -> [f64; 3] {
        let n = planes.len();
        std::array::from_fn(|i| {
            planes
                .iter()
                .enumerate()
                .map(|(j, v)| {
                    if self.fem && (j == 0 || j + 1 == n) {
                        0.5 * v[i]
                    } else {
                        v[i]
                    }
                })
                .sum::<f64>()
                / (n - usize::from(self.fem)) as f64
        })
    }

    fn starts(&self, p: &mut ProblemIR, m: &[[f64; 3]]) {
        for (magnet, part) in p.magnets.iter_mut().zip(m.chunks_exact(m.len() / 2)) {
            magnet.initial_magnetization = Some(InitialMagnetizationIR::SampledField {
                values: part.to_vec(),
            });
        }
    }

    fn relax(&self, nz: u32, branch: &str, h: f64, previous: Option<&[[f64; 3]]>) -> Vec<[f64; 3]> {
        let gap = self.py("loop_d_nm");
        let mut p = self.py_problem(gap, h * 1e-4, 0.8 * h.signum(), 0.6, -1.);
        for mat in &mut p.materials {
            mat.uniaxial_anisotropy =
                Some(0.5 * self.py("ms_A_m") * self.py("mode_anisotropy_Oe") * 1e-4);
            mat.anisotropy_axis = Some([1., 0., 0.]);
        }
        super::super::super::rkky_refine(&mut p, self.py("t_m"), gap * 1e-9, nz);
        let mut coarse = None;
        let mut seed = None;
        if let Some(state) = previous {
            // Rotate the lower layer only. This breaks both the saturated
            // collinear symmetry and the mirror saddle at small applied fields.
            let mut initial = state.to_vec();
            let n = initial.len() / 2;
            let (s, c) = self.py("tilt_rad").sin_cos();
            for v in &mut initial[..n] {
                *v = [c * v[0] - s * v[1], s * v[0] + c * v[1], v[2]];
            }
            coarse = Some(self.predict(&mut initial, h, nz));
            let planes = self.planes(&initial);
            let (a, b) = planes.split_at(planes.len() / 2);
            seed = Some(0.5 * (self.mean(a)[0] + self.mean(b)[0]));
            self.starts(&mut p, &initial);
        }
        let tolerance = self.spec["numerical"]["relaxation_torque_A_m"]
            .as_f64()
            .unwrap();
        p.study = StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            dynamics: None,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(tolerance),
                energy_tolerance_j: None,
                max_steps: Some(12000),
                max_relaxation_time_s: None,
            },
            sampling: sampling(),
            mechanics: None,
        };
        eprintln!("C04 static {branch} H={h} Oe Nz={nz}");
        let (mut row, state) = self.run(&p, 1e-9, nz);
        let planes = self.planes(&state);
        let (a, b) = planes.split_at(planes.len() / 2);
        let (a, b) = (self.mean(a), self.mean(b));
        let m = (a[0] + b[0]) / 2.;
        row["predictor_nz"] = json!(coarse);
        row["predictor_M_over_Ms"] = json!(seed);
        row["planes_xy"] = json!(planes);
        row["equilibrium"] = json!({"branch":branch, "H_Oe":h,"M_over_Ms":m,"mean_a":a,"mean_b":b});
        assert!(
            m.abs() <= 1. + 1e-9
                && row["steps"].as_u64().unwrap() < 12000
                && row["last_torque_A_m"].as_f64().unwrap() <= tolerance,
            "unsettled C04: {row}"
        );
        self.emit(row);
        state
    }

    fn mode(&self, mode: &Value, nz: u32) {
        let parity = match mode["mode"].as_str().unwrap() {
            "acoustic" => 1.,
            "optic" => -1.,
            _ => panic!("unknown symmetry"),
        };
        let gap = self.py("mode_d_nm");
        let bias = (mode["H_Oe"].as_f64().unwrap() + self.py("mode_anisotropy_Oe")) * 1e-4;
        let ms = self.py("ms_A_m");
        let dz = self.py("t_m") / f64::from(nz);
        let gamma = self.py("gamma_GHz_T") * 1e9 * TAU;
        let mut p = self.py_problem(gap, bias, 1., 0., parity);
        for mat in &mut p.materials {
            // Exact demagnetizing field of the laterally infinite, k_xy=0
            // film for any z profile. The longitudinal bias includes H_k.
            mat.uniaxial_anisotropy = Some(-0.5 * MU0 * ms.powi(2));
            mat.anisotropy_axis = Some([0., 0., 1.]);
        }
        super::super::super::rkky_refine(&mut p, self.py("t_m"), gap * 1e-9, nz);
        let law: IecTableIR =
            serde_json::from_value(self.spec["cases"]["py30"]["law"].clone()).unwrap();
        let tab = law.resolve(gap * 1e-9).unwrap();
        let j = tab.j1_j_per_m2 + 2. * tab.j2_j_per_m2;
        let exchange = self.py("exchange_J_m");
        let (profile, u) = depth_mode(nz, self.fem, -(1. - parity) * j * dz / (2. * exchange));
        let k = bias - 2. * exchange * u / (ms * dz * dz);
        assert!(k > 0., "parallel film is unstable for {mode}");
        let eps = 1e-5;
        let mut initial = Vec::new();
        for y in profile
            .iter()
            .copied()
            .chain(profile.iter().rev().map(|v| parity * v))
        {
            let v = [(1. - (eps * y).powi(2)).sqrt(), eps * y, 0.];
            initial.extend(std::iter::repeat_n(v, if self.fem { 9 } else { 1 }));
        }
        self.starts(&mut p, &initial);
        // Two independent time endpoints of the same undamped oscillation.
        // T=16 ps gives an unaliased interval of 0..31.25 GHz.
        let duration = self.py("sample_time_s");
        // Exchange stability scales as dz^2. Keep the same clock on both
        // backends below the conservative FEM limit (14.59 fs for nz=32).
        let count = (2 * nz * nz).max(128);
        let dt = duration / f64::from(count);
        let mut endpoints = sampling();
        if !self.fem {
            endpoints.outputs.push(OutputIR::Field {
                name: "m".into(),
                every_seconds: duration,
            });
        }
        p.study = StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: gamma * MU0,
                integrator: "rk4".into(),
                fixed_timestep: Some(dt),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            sampling: endpoints,
            mechanics: None,
        };
        let projection = |m: &[[f64; 3]]| {
            let planes = self.planes(m);
            let (a, b) = planes.split_at(planes.len() / 2);
            0.5 * (self.mean(a)[1] + parity * self.mean(b)[1])
        };
        let (mut row, first) = self.run(&p, duration, nz);
        let (second_record, second) = self.run(&p, 2. * duration, nz);
        let y = [
            projection(&initial),
            projection(&first),
            projection(&second),
        ];
        let f = (y[1] / y[0]).acos() / (TAU * duration * 1e9);
        let theory = self.py("gamma_GHz_T") * (k * (k + MU0 * ms)).sqrt();
        assert!(
            (f / theory - 1.).abs() < 1e-4
                && (y[2] / y[0] - 2. * (y[1] / y[0]).powi(2) + 1.).abs() < 1e-4,
            "C04 mode {mode} Nz={nz} GHz={f} reference={theory} y={y:?}, {row}"
        );
        row["mode"] = json!({"input":mode,"frequency_GHz":f,"reference_GHz":theory,
            "profile":profile,"dt_s":dt,"eps":eps,"projected_y":y,"sample_time_s":duration});
        row["second_endpoint"] = second_record;
        self.emit(row);
    }

    fn coefficients(&self, name: &str, case: &Value) {
        let law = &case["law"];
        let knots = law["points"].as_array().unwrap();
        for query in case["queries_nm"].as_array().unwrap() {
            let d = query.as_f64().unwrap() * 1e-9;
            assert!(knots
                .iter()
                .all(|k| (k["d_m"].as_f64().unwrap() - d).abs() > 1e-15));
            let (left, right) = knots
                .windows(2)
                .find_map(|w| {
                    (w[0]["d_m"].as_f64().unwrap() < d && d < w[1]["d_m"].as_f64().unwrap())
                        .then_some((&w[0], &w[1]))
                })
                .expect("holdout is strictly internal");
            let u = (d - left["d_m"].as_f64().unwrap())
                / (right["d_m"].as_f64().unwrap() - left["d_m"].as_f64().unwrap());
            let predict =
                |k: &str| (1. - u) * left[k].as_f64().unwrap() + u * right[k].as_f64().unwrap();
            let point = Point {
                d,
                j1: predict("j1"),
                j2: predict("j2"),
            };
            let mut errors = Errors::default();
            let [e0, e90, e180] =
                measure(self.make, self.fem, self.device, law, point, &mut errors);
            assert_eq!(errors.runs.len(), 4);
            let mut row = errors.runs[0].clone();
            row["angle_receipts"] = json!(errors.runs);
            row["series"] = json!(name);
            row["d_nm"] = json!(query);
            row["energy_J_m2"] = json!([e0, e90, e180]);
            row["recovered"] = json!([(e180 - e0) / 2., e90 - (e0 + e180) / 2.]);
            row["normalized"] = json!({"energy":errors.energy,"field":errors.field,"torque":errors.torque,
                              "recovery":errors.recovered,"constant":errors.constant});
            self.emit(row);
        }
    }
}

fn sampling() -> SamplingIR {
    SamplingIR {
        table_autosave: None,
        stage_autosave: None,
        outputs: vec![],
    }
}

pub fn suite(make: Make, fem: bool, device: &str) {
    let spec: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/validation/rkky/c04/training.json"
    )))
    .unwrap();
    let lane = Lane {
        make,
        fem,
        device,
        spec: &spec,
    };
    for (name, case) in spec["cases"].as_object().unwrap() {
        lane.coefficients(name, case);
    }
    let nz = spec["py"]["nz"].as_u64().unwrap() as u32;
    let mut previous = None;
    for branch in ["decreasing_H", "increasing_H"] {
        for h in spec["sweep_Oe"][branch].as_array().unwrap() {
            let state = lane.relax(nz, branch, h.as_f64().unwrap(), previous.as_deref());
            previous = Some(state);
        }
    }
    for mode in spec["modes"].as_array().unwrap() {
        lane.mode(mode, nz);
    }
    for n in [4, 8, 16, 32, 64] {
        lane.relax(n, "refinement", 300., None);
        if n != nz && n <= 32 {
            let optic = spec["modes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["mode"] == "optic")
                .unwrap();
            lane.mode(optic, n);
        }
    }
}

// For the acoustic mode the profile is uniform. In the optic mode, shoot
// from the free face using the second-difference equation. The Robin
// residual at the spacer fixes the evanescent depth profile. Both endpoints
// of a lumped P1 slab have half a volume weight.
fn depth_mode(nz: u32, fem: bool, q: f64) -> (Vec<f64>, f64) {
    let n = nz as usize + usize::from(fem);
    if q == 0. {
        return (vec![1.; n], 0.);
    }
    assert!(q > 0. && n >= 2);
    let w = if fem { 0.5 } else { 1. };
    let shoot = |u: f64| {
        let mut v = vec![1., 1. + w * u];
        for i in 2..n {
            v.push((2. + u) * v[i - 1] - v[i - 2]);
        }
        let residual = 1. - v[n - 2] / v[n - 1] + w * u - q;
        (v, residual)
    };
    let (mut lo, mut hi) = (0., q / w);
    for _ in 0..64 {
        let u = (lo + hi) * 0.5;
        if shoot(u).1 > 0. {
            hi = u;
        } else {
            lo = u;
        }
    }
    let (mut v, residual) = shoot(hi);
    assert!(residual.abs() < 1e-12);
    let scale = v[n - 1];
    for x in &mut v {
        *x /= scale;
    }
    (v, hi)
}
