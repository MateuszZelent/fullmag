//! Finite 3-D C04 operator experiment. A real geometric step and a constant
//! vertical gap isolate magnetostatic roughness from changes of J1 and J2.
use super::super::super::{rkky_fixture, terrace};
use super::super::{execution_record, prepare, Dir};
use super::{bind_table, MU0};
use fullmag_ir::*;
use fullmag_runner::{run_planned_problem_with_callback, RunStatus, StepAction, StepStats};
use serde_json::{json, Value};

fn summary(m: &[[f64; 3]], weights: &[[f64; 2]]) -> Value {
    assert_eq!(m.len(), weights.len());
    let mut mean = [[0.; 3]; 2];
    let mut volumes = [0.; 2];
    let mut norm_error: f64 = 0.;
    let mut active = 0;
    for (v, w) in m.iter().zip(weights) {
        assert!(w.iter().all(|x| x.is_finite() && *x >= 0.));
        if *w == [0.; 2] {
            continue;
        }
        active += 1;
        assert!(w[0] * w[1] == 0. && v.iter().all(|x| x.is_finite()));
        norm_error = norm_error.max((v.iter().map(|x| x * x).sum::<f64>().sqrt() - 1.).abs());
        for i in 0..2 {
            volumes[i] += w[i];
            for j in 0..3 {
                mean[i][j] += w[i] * v[j];
            }
        }
    }
    for i in 0..2 {
        assert!(
            (volumes[i] / (20e-9 * 20e-9 * 30e-9) - 1.).abs() < 1e-10,
            "magnetic volume {volumes:?}"
        );
        for c in &mut mean[i] {
            *c /= volumes[i];
        }
    }
    assert!(norm_error < 1e-8, "unit constraint {norm_error}");
    json!({"active":active,"volume_m3":volumes,"layers":mean,"max_norm_error":norm_error})
}

fn sample(s: &StepStats) -> Value {
    json!({"step":s.step,"t_s":s.time,"m":[s.mx,s.my,s.mz],
      "E_J":s.e_total,"E_demag_J":s.e_demag,"E_ex_J":s.e_ex,"E_ext_J":s.e_ext,"E_ani_J":s.e_ani,
      "max_torque_A_m":s.max_torque_Apm,"max_h_demag_A_m":s.max_h_demag})
}

// Measure geometry in the native execution plan, independently of the
// requested case label and of any nominal Box in the input ProblemIR.
fn surface(plan: &ExecutionPlanIR, rough: bool) -> Value {
    let mut area = 0.0;
    let mut shifted = 0.0;
    let mut max_error: f64 = 0.0;
    let mut record = |lo: f64, hi: f64, w: f64| {
        assert!(w > 0. && w.is_finite());
        area += w;
        max_error = max_error.max((hi - lo - 1.48e-9).abs());
        if (lo - 31e-9).abs() < 1e-20 {
            shifted += w;
        } else {
            assert!((lo - 30e-9).abs() < 1e-20);
        }
    };
    let layout = match &plan.backend_plan {
        BackendPlanIR::FdmMultilayer(fd) => {
            let c = &fd.interlayer_couplings[0];
            let a = &fd.layers[c.lower_layer_index as usize];
            let b = &fd.layers[c.upper_layer_index as usize];
            let z = |layer: &FdmLayerPlanIR, id: u32, side: u32| {
                layer.native_origin[2]
                    + f64::from(side + id / (layer.native_grid[0] * layer.native_grid[1]))
                        * layer.native_cell_size[2]
            };
            for ((&lo, &hi), &w) in c
                .lower_cell_ids
                .iter()
                .zip(&c.upper_cell_ids)
                .zip(&c.face_areas_m2)
            {
                record(z(a, lo, 1), z(b, hi, 0), w);
            }
            json!({"grid":a.native_grid,"cell_m":a.native_cell_size,"mode":fd.mode})
        }
        BackendPlanIR::Fem(fe) => {
            let c = &fe.mtj_interfaces.as_ref().unwrap().interlayer_couplings[0];
            for ((lo, hi), &w) in c
                .minus_facet_nodes
                .iter()
                .zip(&c.plus_facet_nodes)
                .zip(&c.facet_areas_m2)
            {
                for k in 0..3 {
                    record(
                        fe.mesh.nodes[lo[k] as usize][2],
                        fe.mesh.nodes[hi[k] as usize][2],
                        w / 3.,
                    );
                }
            }
            let cert = fe
                .mesh_build_report
                .as_ref()
                .unwrap()
                .mixed_layer_topology_certificate_v3
                .as_ref()
                .unwrap();
            json!({"nodes":fe.mesh.nodes.len(),"cells":fe.mesh.cells.types.len(),"min_m":cert.airbox_bounds_min_m,
                "max_m":cert.airbox_bounds_max_m,"p05":cert.scaled_jacobian_p05_by_family,
                "topology":cert.topology_fingerprint,"certificate":cert.certificate_digest})
        }
        _ => unreachable!(),
    };
    let fraction = shifted / area;
    assert!(max_error < 1e-20 && (fraction - if rough { 0.25 } else { 0.0 }).abs() < 1e-11);
    json!({"layout":layout,"raised_fraction":fraction,"max_gap_error_m":max_error})
}

fn run(fem: bool, device: &str, training: &Value, protocol: &Value, case: &Value) {
    let n = case["n"].as_u64().unwrap() as usize;
    let rough = case["rough"].as_bool().unwrap();
    let wide = case["wide"] == true;
    let mode = case["mode"].as_str().unwrap();
    let py = &training["py"];
    let t = py["t_m"].as_f64().unwrap();
    let d = py["mode_d_nm"].as_f64().unwrap() * 1e-9;
    let mut p = rkky_fixture(d, t, t, true);
    bind_table(&mut p, &training["cases"]["py30"]["law"]);
    // The public spacer binding certifies flat surfaces. In the stepped
    // operator fixture, only the vertical distance is constant. Evaluate
    // the same law here and check every pair's local gap in the builder.
    let CouplingParametersIR::InterlayerExchangeTable { law, .. } = &p.couplings[0].parameters
    else {
        panic!("missing Py/Ru calibration")
    };
    let calibration = law.resolve(d).unwrap();
    if rough {
        let factor = if mode == "no_iec" { 0.0 } else { 1.0 };
        p.couplings[0].parameters = CouplingParametersIR::InterlayerExchange {
            j1: factor * calibration.j1_j_per_m2,
            j2: Some(factor * calibration.j2_j_per_m2),
            binding: None,
        };
    }
    for mat in &mut p.materials {
        mat.saturation_magnetisation = py["ms_A_m"].as_f64().unwrap();
        mat.exchange_stiffness = py["exchange_J_m"].as_f64().unwrap();
        mat.damping = protocol["damping"].as_f64().unwrap();
        mat.uniaxial_anisotropy = Some(
            0.5 * mat.saturation_magnetisation * py["mode_anisotropy_Oe"].as_f64().unwrap() * 1e-4,
        );
        mat.anisotropy_axis = Some([1., 0., 0.]);
    }
    let initial = match mode {
        "parallel" => [[1., 0., 0.]; 2],
        "antiparallel" => [[1., 0., 0.], [-1., 0., 0.]],
        "normal" => [[0., 0., 1.]; 2],
        "acute" | "acute_half_dt" => serde_json::from_value(protocol["acute"].clone()).unwrap(),
        "canted" | "half_dt" | "no_iec" | "no_demag" => {
            serde_json::from_value(protocol["initial"].clone()).unwrap()
        }
        _ => panic!("unknown C04 orientation"),
    };
    for (magnet, value) in p.magnets.iter_mut().zip(initial) {
        magnet.initial_magnetization = Some(InitialMagnetizationIR::Uniform { value });
    }
    p.energy_terms.push(EnergyTermIR::Zeeman {
        b: serde_json::from_value(protocol["field_T"].clone()).unwrap(),
    });
    p = prepare(p, fem, device);
    let steps = protocol[if n == 4 { "coarse_steps" } else { "fine_steps" }]
        .as_u64()
        .unwrap()
        * if matches!(mode, "half_dt" | "acute_half_dt") {
            2
        } else {
            1
        };
    let dt = protocol["duration_s"].as_f64().unwrap() / steps as f64;
    let steps = if matches!(mode, "parallel" | "antiparallel" | "normal") {
        1
    } else {
        steps
    };
    let duration = dt * steps as f64;
    p.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: py["gamma_GHz_T"].as_f64().unwrap()
                * 1e9
                * std::f64::consts::TAU
                * MU0,
            integrator: "rk4".into(),
            fixed_timestep: Some(dt),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Field {
                name: "m".into(),
                every_seconds: duration,
            }],
        },
        mechanics: None,
    };
    let (plan, weights) = terrace::build(&mut p, n, rough, mode != "no_demag", wide);
    let (j1, j2, areas) = match &plan.backend_plan {
        BackendPlanIR::FdmMultilayer(fd) if !fem => {
            let [c] = fd.interlayer_couplings.as_slice() else {
                panic!("expected one IEC coupling")
            };
            assert!(c.local_samples.is_empty());
            (c.j1_j_per_m2, c.j2_j_per_m2, &c.face_areas_m2)
        }
        BackendPlanIR::Fem(fe) if fem => {
            let [c] = fe
                .mtj_interfaces
                .as_ref()
                .unwrap()
                .interlayer_couplings
                .as_slice()
            else {
                panic!("expected one IEC coupling")
            };
            assert!(c.local_samples.is_empty());
            (c.j1_j_per_m2, c.j2_j_per_m2, &c.facet_areas_m2)
        }
        _ => panic!("invalid finite geometry backend"),
    };
    assert_eq!(areas.len(), (1 + usize::from(fem)) * n * n);
    let area = areas.iter().sum::<f64>();
    assert!((area / 4e-16 - 1.).abs() < 1e-10);
    let geometry = surface(&plan, rough);
    let dir = Dir::new();
    let mut start = None;
    let stride = (steps / 8).max(1);
    let mut states = std::collections::BTreeMap::new();
    let r = run_planned_problem_with_callback(&p, &plan, duration, &dir.0, stride, |u| {
        if u.stats.step == 0 && u.stats.kind.is_physical_observation() {
            start = Some(u.stats.clone());
        }
        if u.stats.step > 0 && u.stats.step % stride == 0 {
            if let Some(data) = u.magnetization {
                let v: Vec<[f64; 3]> = data.chunks_exact(3).map(|q| [q[0], q[1], q[2]]).collect();
                assert_eq!(data.len(), 3 * weights.len());
                states.insert(u.stats.step, summary(&v, &weights));
            }
        }
        StepAction::Continue
    })
    .expect("3D C04 LLG");
    assert_eq!(r.status, RunStatus::Completed);
    let meta: Value =
        serde_json::from_slice(&std::fs::read(dir.0.join("metadata.json")).unwrap()).unwrap();
    let prov = &meta["execution_provenance"];
    let mut row = execution_record(prov, &p.couplings[0].coupling_id);
    assert_eq!(row["fallback"], false);
    assert_eq!(row["precision"], "double");
    assert_eq!(row["used_gpu"], device != "cpu");
    row["solver"] = json!(if fem { "fem" } else { "fdm" });
    row["device"] = json!(if device == "cpu" { "cpu" } else { "gpu" });
    row["case"] = case.clone();
    row["geometry"] = geometry;
    row["demag_operator"] = prov["demag_operator_kind"].clone();
    row["poisson"] = prov["fem_poisson_demag"].clone();
    row["dt_s"] = json!(dt);
    row["iec"] = json!({"J_m2":[j1,j2],"pairs":areas.len(),"area_m2":area});
    row["calibration_sha256"] = json!(calibration.law_sha256);
    row["initial"] = json!(initial);
    row["final"] = summary(&r.final_magnetization, &weights);
    assert_eq!(states.len() as u64, steps / stride);
    row["states"] = json!(states);
    let first = start
        .as_ref()
        .or_else(|| r.steps.iter().find(|s| s.step == 0))
        .expect("initial state");
    assert!(first.kind.is_physical_observation() && first.e_total != 0.);
    assert_eq!(first.time, 0.);
    let accepted: Vec<_> = r.steps.iter().filter(|s| s.step > 0).collect();
    assert_eq!(accepted.len() as u64, steps);
    assert!((accepted.last().unwrap().time - duration).abs() < dt * 1e-6);
    let mut series = vec![sample(first)];
    let mut prev = first.e_total;
    let mut rise: f64 = 0.;
    for (i, s) in accepted.iter().enumerate() {
        assert!(s.kind.is_physical_observation() && s.step == i as u64 + 1);
        assert!((s.time - s.step as f64 * dt).abs() < dt * 1e-6);
        assert!(s.e_total.is_finite() && s.e_demag.is_finite());
        rise = rise.max(s.e_total - prev);
        prev = s.e_total;
        if s.step % stride == 0 {
            series.push(sample(s));
        }
    }
    row["rhs_evals"] = json!(accepted.iter().map(|s| u64::from(s.rhs_evals)).sum::<u64>());
    row["demag_solves"] = json!(accepted
        .iter()
        .map(|s| u64::from(s.demag_solves))
        .sum::<u64>());
    row["max_rise_J"] = json!(rise);
    row["series"] = json!(series);
    println!("C04 3D {}", row);
}

pub fn suite(fem: bool, device: &str) {
    let training: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/validation/rkky/c04/training.json"
    )))
    .unwrap();
    let protocol: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/validation/rkky/c04_3d/protocol.json"
    )))
    .unwrap();
    for case in protocol["cases"].as_array().unwrap() {
        if case["wide"] == true && !fem {
            continue;
        }
        eprintln!("Running finite {case}");
        run(fem, device, &training, &protocol, case);
    }
}
