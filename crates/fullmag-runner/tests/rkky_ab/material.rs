//! Blocked C04 measurements. Only the calibration subset and query coordinates
//! are linked into this probe. Experimental responses are scored in Python.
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

    fn run(&self, p: &ProblemIR, duration: f64) -> (Value, [f64; 3], [f64; 3]) {
        let dir = Dir::new();
        let r = run_problem(p, duration, &dir.0).expect("C04 execution");
        assert_eq!(r.status, RunStatus::Completed);
        let meta: Value =
            serde_json::from_slice(&std::fs::read(dir.0.join("metadata.json")).unwrap()).unwrap();
        let prov = &meta["execution_provenance"];
        let engine = match (self.fem, self.device) {
            (true, "cpu") => "fem_cpu_native",
            (true, _) => "fem_native_gpu",
            (false, "cpu") => "cpu_reference_multilayer",
            (false, _) => "cuda_native_multilayer_convolution",
        };
        assert_eq!(prov["execution_engine"], engine);
        assert_eq!(prov["precision"], "double");
        assert!(prov["resolved_fallback"].is_null());
        assert_ne!(prov["lossy_fallback_used"], true);
        let table = &prov["iec_tables"][&p.couplings[0].coupling_id]["table"];
        assert_eq!(
            table["series_id"],
            self.spec["cases"]["py30"]["law"]["series_id"]
        );
        assert_eq!(table["law_sha256"].as_str().unwrap().len(), 64);
        let m = &r.final_magnetization;
        assert_eq!(m.len(), if self.fem { 36 } else { 2 });
        assert!(m.iter().flatten().all(|v| v.is_finite()));
        let n = m.len() / 2;
        let mean = |part: &[[f64; 3]]| {
            if self.fem {
                super::super::spatial::average_change(part, [0.; 3], true)
            } else {
                part[0]
            }
        };
        let mut row = json!({
            "last_torque_A_m":r.steps.last().map(|s|s.max_torque_Apm),
            "engine":engine, "precision":prov["precision"],"fallback":false,
            "law_sha256":table["law_sha256"],"steps":r.steps.len(),
            "j1":table["j1_j_per_m2"], "j2":table["j2_j_per_m2"]});
        if matches!(p.study, StudyIR::Relaxation { .. }) {
            // Ordered from bottom to top. P1 planes carry equal depth weight.
            let planes: Vec<[f64; 3]> = m
                .chunks_exact(if self.fem { 9 } else { 1 })
                .map(|part| {
                    if self.fem {
                        let weights = [2., 3., 1., 3., 6., 3., 1., 3., 2.];
                        std::array::from_fn(|i| {
                            part.iter().zip(weights).map(|(v, w)| v[i] * w).sum::<f64>() / 24.
                        })
                    } else {
                        part[0]
                    }
                })
                .collect();
            row["planes_xy"] = json!(planes);
        }
        (row, mean(&m[..n]), mean(&m[n..]))
    }

    fn relax(&self, h: f64) {
        // Independent, oppositely canted starts prevent following the collinear
        // saddle. These points are an equilibrium envelope, not a coercivity model.
        let mut p = self.py_problem(self.py("loop_d_nm"), h * 1e-4, 0.8 * h.signum(), 0.6, -1.);
        for m in &mut p.materials {
            m.uniaxial_anisotropy =
                Some(0.5 * self.py("ms_A_m") * self.py("mode_anisotropy_Oe") * 1e-4);
            m.anisotropy_axis = Some([1., 0., 0.]);
        }
        super::super::super::rkky_refresh(&mut p);
        p.study = StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            dynamics: None,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(
                    self.spec["numerical"]["relaxation_torque_A_m"]
                        .as_f64()
                        .unwrap(),
                ),
                energy_tolerance_j: None,
                max_steps: Some(2000),
                max_relaxation_time_s: None,
            },
            sampling: sampling(),
            mechanics: None,
        };
        let (mut row, a, b) = self.run(&p, 1e-9);
        let m = (a[0] + b[0]) / 2.;
        assert!(m.abs() <= 1. + 1e-9 && m * h >= 0.);
        assert!(row["steps"].as_u64().unwrap() < 2000);
        let tolerance = self.spec["numerical"]["relaxation_torque_A_m"]
            .as_f64()
            .unwrap();
        assert!(row["last_torque_A_m"].as_f64().unwrap() <= tolerance);
        row["equilibrium"] = json!({"H_Oe":h,"M_over_Ms":m,"mean_a":a,"mean_b":b});
        self.emit(row);
    }

    fn mode(&self, mode: &Value) {
        // Project both transverse columns of the undamped LLG Jacobian on the
        // uniform layer averages. +/- starts cancel the background torque.
        let sign = match mode["mode"].as_str().unwrap() {
            "acoustic" => 1.,
            "optic" => -1.,
            _ => panic!("unknown symmetry"),
        };
        let bias = (mode["H_Oe"].as_f64().unwrap() + self.py("mode_anisotropy_Oe")) * 1e-4;
        let eps = 1e-4_f64;
        let dt = 1e-16;
        let gamma = self.py("gamma_GHz_T") * 1e9 * TAU;
        let probe = |axis: usize, dy: f64| {
            let mut p =
                self.py_problem(self.py("mode_d_nm"), bias, (1. - dy * dy).sqrt(), dy, sign);
            // Exact uniform-film shape energy. A finite square demag tensor
            // would conflate the experimental film with the operator fixture.
            for m in &mut p.materials {
                m.uniaxial_anisotropy = Some(-0.5 * MU0 * self.py("ms_A_m").powi(2));
                m.anisotropy_axis = Some([0., 0., 1.]);
            }
            if axis == 2 {
                for (m, z) in p.magnets.iter_mut().zip([dy, sign * dy]) {
                    m.initial_magnetization = Some(InitialMagnetizationIR::Uniform {
                        value: [(1. - dy * dy).sqrt(), 0., z],
                    });
                }
            }
            super::super::super::rkky_refresh(&mut p);
            p.study = StudyIR::TimeEvolution {
                dynamics: DynamicsIR::Llg {
                    gyromagnetic_ratio: gamma * MU0,
                    integrator: "rk4".into(),
                    fixed_timestep: Some(dt),
                    adaptive_timestep: None,
                    field_refresh: None,
                    mechanics: None,
                },
                sampling: sampling(),
                mechanics: None,
            };
            let (row, a, b) = self.run(&p, dt);
            (row, (a[3 - axis] + sign * b[3 - axis]) * 0.5)
        };
        let (mut row, zp) = probe(1, eps);
        let (_, zm) = probe(1, -eps);
        let (_, yp) = probe(2, eps);
        let (_, ym) = probe(2, -eps);
        let in_plane = (zp - zm) / (2. * dt * eps * gamma);
        let normal = -(yp - ym) / (2. * dt * eps * gamma);
        let effective = row["j1"].as_f64().unwrap() + 2. * row["j2"].as_f64().unwrap();
        let k = bias + (1. - sign) * effective / (self.py("ms_A_m") * self.py("t_m"));
        let kz = k + MU0 * self.py("ms_A_m");
        assert!(
            k > 0. && (in_plane / k - 1.).abs() < 1e-5 && (normal / kz - 1.).abs() < 1e-5,
            "mode={mode} observed=({in_plane:e},{normal:e}) expected=({k:e},{kz:e})"
        );
        let frequency = self.py("gamma_GHz_T") * (in_plane * normal).sqrt();
        row["mode"] = json!({"input":mode,"stiffness_T":[in_plane,normal],"analytical_T":[k,kz],
            "frequency_GHz":frequency,"dt_s":dt,"eps":eps,"z_pm":[zp,zm],"y_pm":[yp,ym]});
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
            self.emit(
                json!({"series":name,"d_nm":query,"energy_J_m2":[e0,e90,e180],
                "recovered":[(e180-e0)/2.,e90-(e0+e180)/2.],
                "normalized":{"energy":errors.energy,"field":errors.field,"torque":errors.torque,
                              "recovery":errors.recovered,"constant":errors.constant}}),
            );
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
    for h in spec["py"]["resolved_abs_fields_Oe"].as_array().unwrap() {
        for sign in [-1., 1.] {
            lane.relax(sign * h.as_f64().unwrap());
        }
    }
    lane.relax(0.);
    for mode in spec["modes"].as_array().unwrap() {
        lane.mode(mode);
    }
}
