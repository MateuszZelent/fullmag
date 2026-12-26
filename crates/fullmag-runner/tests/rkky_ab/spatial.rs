//! C03 spatial IEC energy and short-time local response qualification.
use fullmag_ir::*;
use serde_json::{json, Value};

const AREA: f64 = 1e-16;
const DT: f64 = 1e-17;
const THETA: f64 = std::f64::consts::PI / 3.;

fn problem(
    make: fn(f64, f64, f64, bool) -> ProblemIR,
    j1: f64,
    j2: f64,
    mode: &str,
    fem: bool,
) -> ProblemIR {
    let mut p = make(1e-9, 2e-9, 2e-9, true);
    for m in &mut p.materials {
        m.saturation_magnetisation = 1e6;
        m.exchange_stiffness = 1e-11;
        m.damping = 0.;
    }
    // Rebuild the v3 certificate with the synthetic material data.
    super::super::rkky_refresh(&mut p);
    if !fem {
        // Two equal-area cells along X, one along Y and Z in each layer.
        let hints = p
            .backend_policy
            .discretization_hints
            .as_mut()
            .unwrap()
            .fdm
            .as_mut()
            .unwrap();
        hints.cell = [5e-9, 10e-9, 2e-9];
        hints.default_cell = Some(hints.cell);
        let grids = hints.per_magnet.as_mut().unwrap();
        for grid in grids.values_mut() {
            grid.cell = hints.cell;
        }
    }
    let old = serde_json::to_value(&p.couplings[0].parameters).unwrap();
    let mut binding = old["binding"].clone();
    binding["version"] = json!("table_iec.v1");
    let values = match mode {
        "opposite" => json!([[0.6e-9, 1.2e-9]]),
        "positive_half" => json!([[0.6e-9, 0.9e-9]]),
        "negative_half" => json!([[0.9e-9, 1.2e-9]]),
        _ => panic!("unknown map"),
    };
    binding["spacer"]["thickness_map"] = json!({
        "version": "ru_thickness_map.v1", "interpolation": "piecewise_constant",
        "x_m": [-5e-9, 0., 5e-9], "y_m": [-5e-9, 5e-9], "values_m": values
    });
    let law = json!({
        "version": "iec_table.v1", "material": "Ru", "series_id": "synthetic.c03",
        "stack": "synthetic FM/Ru/FM", "source": "C03 synthetic",
        "conditions": "numerical fixture", "interpolation": "linear",
        "thickness_unit": "m", "energy_unit": "J/m2",
        "points": [
            {"d_m": 0.6e-9, "j1": j1, "j2": j2},
            {"d_m": 1.2e-9, "j1": -j1, "j2": -j2}
        ]
    });
    p.couplings[0].parameters = serde_json::from_value(json!({
        "kind": "interlayer_exchange_table", "binding": binding, "law": law
    }))
    .unwrap();
    p.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: [1., 0., 0.],
    });
    p.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: [THETA.cos(), THETA.sin(), 0.],
    });
    p
}

struct Measurement {
    energy: f64,
    m: Vec<[f64; 3]>,
}

fn measure(p: ProblemIR, fem: bool, device: &str) -> Measurement {
    // The existing fixture explicitly captures the unrelaxed FEM state.
    let energy = super::run_sample(p.clone(), fem, device, None).e_total;
    let mut p = super::prepare(p, fem, device);
    p.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "rk4".into(),
            fixed_timestep: Some(DT),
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
    };
    let dir = super::Dir::new();
    let r = fullmag_runner::run_problem(&p, DT, &dir.0).expect("C03 spatial execution");
    assert_eq!(r.status, fullmag_runner::RunStatus::Completed);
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
    let spacer = &prov["iec_tables"][&p.couplings[0].coupling_id];
    assert!(spacer.get("table").is_none_or(|v| v.is_null()));
    let spatial = &spacer["spatial"];
    assert_eq!(spatial["version"], "ru_thickness_map.v1");
    assert_eq!(
        spatial["sampling"],
        if fem {
            "fem_dunavant6"
        } else {
            "fdm_overlap_center"
        }
    );
    assert!(spatial["sample_count"].as_u64().unwrap() > 0);
    assert_eq!(r.final_magnetization.len(), if fem { 36 } else { 4 });
    Measurement {
        energy,
        m: r.final_magnetization,
    }
}

fn subtract(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}

fn norm(v: [f64; 3]) -> f64 {
    v.iter().map(|x| x * x).sum::<f64>().sqrt()
}

// Lumped P1 mass for the 2x2 swept prism fixture. Each plane has the
// triangle-incidence weights below, and each magnetic slab has one z interval.
pub(super) fn average_change(m: &[[f64; 3]], initial: [f64; 3], fem: bool) -> [f64; 3] {
    let xy = [2., 3., 1., 3., 6., 3., 1., 3., 2.];
    let weights: Vec<f64> = if fem {
        xy.into_iter().chain(xy).collect()
    } else {
        vec![1., 1.]
    };
    assert_eq!(m.len(), weights.len());
    let mass: f64 = weights.iter().sum();
    std::array::from_fn(|i| {
        m.iter()
            .zip(&weights)
            .map(|(v, w)| (v[i] - initial[i]) * w)
            .sum::<f64>()
            / mass
    })
}

pub fn suite(make: fn(f64, f64, f64, bool) -> ProblemIR, fem: bool, device: &str) {
    let off = measure(problem(make, 0., 0., "opposite", fem), fem, device);
    let a0 = [1., 0., 0.];
    let b0 = [THETA.cos(), THETA.sin(), 0.];
    let mut peaks = Vec::new();
    for (name, j1, j2) in [("J1", 0.5e-3, 0.), ("J2", 0., 0.25e-3)] {
        let on = measure(problem(make, j1, j2, "opposite", fem), fem, device);
        let pos = measure(problem(make, j1, j2, "positive_half", fem), fem, device);
        let neg = measure(problem(make, j1, j2, "negative_half", fem), fem, device);
        let c = THETA.cos();
        let half_density = -0.5 * (j1 * c + j2 * c * c);
        let density = (on.energy - off.energy) / AREA;
        let pos_density = (pos.energy - off.energy) / AREA;
        let neg_density = (neg.energy - off.energy) / AREA;
        let energy_tol = 1e-13; // 1e-10 of the 1e-3 J/m2 coefficient scale.
        assert!(density.abs() < energy_tol, "C03 {name} energy {density:e}");
        assert!(
            (pos_density - half_density).abs() < energy_tol,
            "C03 positive {pos_density:e}"
        );
        assert!(
            (neg_density + half_density).abs() < energy_tol,
            "C03 negative {neg_density:e}"
        );

        let n = on.m.len() / 2;
        let (left_a, right_a, left_b, right_b) = if fem { (9, 11, 18, 20) } else { (0, 1, 2, 3) };
        let local = [
            on.m[left_a][2] - off.m[left_a][2],
            on.m[right_a][2] - off.m[right_a][2],
            on.m[left_b][2] - off.m[left_b][2],
            on.m[right_b][2] - off.m[right_b][2],
        ];
        let peak = local.iter().map(|x| x.abs()).fold(0., f64::max);
        assert!(
            local.iter().all(|x| x.abs() > 1e-9),
            "C03 {name} local {local:?}"
        );
        assert!(
            local[0] * local[1] < 0. && local[2] * local[3] < 0. && local[0] * local[2] < 0.,
            "C03 {name} opposing local changes {local:?}"
        );
        let da = subtract(
            average_change(&on.m[..n], a0, fem),
            average_change(&off.m[..n], a0, fem),
        );
        let db = subtract(
            average_change(&on.m[n..], b0, fem),
            average_change(&off.m[n..], b0, fem),
        );
        let net = norm(da).max(norm(db));
        // A single tiny RK4 step leaves O(dt^2) rotation and roundoff.
        assert!(
            net < peak * 1e-4,
            "C03 {name} weighted net {net:e} vs local {peak:e}"
        );
        println!(
            "C03 {}",
            json!({"backend": if fem { "fem" } else { "fdm" }, "device": device,
            "case": name, "angle_deg": 60, "dt_s": DT, "energy_density_j_m2": density,
            "positive_half_density_j_m2": pos_density, "negative_half_density_j_m2": neg_density,
            "expected_positive_half_j_m2": half_density, "local_delta_z": local,
            "weighted_change_layer_a": da, "weighted_change_layer_b": db, "net_max": net, "local_peak": peak})
        );
        peaks.push(peak);
    }
    // At 60 degrees the J2-only gradient 2 J2 cos(theta) is half the J1 gradient.
    let ratio = peaks[1] / peaks[0];
    assert!(
        (ratio - 0.5).abs() < 1e-3,
        "C03 J2/J1 local response ratio {ratio:e}"
    );
    println!(
        "C03 {}",
        json!({"backend": if fem { "fem" } else { "fdm" }, "device": device,
        "j2_to_j1_local_response": ratio, "expected": 0.5})
    );
}
