use fullmag_ir::*;
use fullmag_runner::{run_problem, RunStatus};
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);
const AREA: f64 = 1.0e-16;
const MU0: f64 = 4.0e-7 * std::f64::consts::PI;

struct Dir(std::path::PathBuf);
impl Dir {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "fullmag-rkky-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).expect("create isolated IEC run directory");
        Self(p)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rotate(x: f64) -> [f64; 3] {
    [x.cos(), x.sin(), 0.0]
}

// The initial state is sampled before any relaxation or integration.
pub(super) fn sample(
    mut p: ProblemIR,
    fem: bool,
    device: &str,
    a: [f64; 3],
    b: [f64; 3],
    j1: f64,
    j2: f64,
) -> fullmag_runner::StepStats {
    p.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform { value: a });
    p.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::Uniform { value: b });
    if let CouplingParametersIR::InterlayerExchange { j1: x, j2: y, .. } =
        &mut p.couplings[0].parameters
    {
        *x = j1;
        *y = Some(j2);
    } else {
        panic!("expected IEC coupling");
    }
    run_sample(p, fem, device, None)
}

fn prepare(mut p: ProblemIR, fem: bool, device: &str) -> ProblemIR {
    p.problem_meta.runtime_metadata.insert("runtime_selection".into(), serde_json::json!({"device": device, "device_index": if device == "cuda" { Some(0) } else { None }}));
    let sampling = SamplingIR {
        table_autosave: None,
        stage_autosave: None,
        // An explicit FDM observation forces the native transfer counters
        // to attest to an actual full state, including the initial sample.
        outputs: if fem {
            Vec::new()
        } else {
            vec![OutputIR::Field {
                name: "m".into(),
                every_seconds: 1e-14,
            }]
        },
    };
    p.study = if fem {
        StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            dynamics: None,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(1e12),
                energy_tolerance_j: None,
                max_steps: Some(1),
                max_relaxation_time_s: None,
            },
            sampling,
            mechanics: None,
        }
    } else {
        StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: 2.211e5,
                integrator: "heun".into(),
                fixed_timestep: Some(1.0e-14),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            sampling,
            mechanics: None,
        }
    };
    p
}

fn run_sample(
    p: ProblemIR,
    fem: bool,
    device: &str,
    expected: Option<(f64, f64)>,
) -> fullmag_runner::StepStats {
    recorded_sample(p, fem, device, expected).0
}

// Values come from the finished run, never from the requested backend.
// Retain the native counters needed to audit host/device routing offline.
fn execution_record(prov: &serde_json::Value, coupling: &str) -> serde_json::Value {
    use serde_json::json;
    // Keep the entire receipt. Multilayer CUDA supplies transfer telemetry.
    // FEM minimizers nest native counters under "accounting".
    let gpu = [
        &prov["fdm_multilayer_transfer_telemetry"],
        &prov["fem_gpu_execution_receipt"],
        &prov["fem_gpu_minimizer_execution_receipt"],
    ]
    .into_iter()
    .find(|r| r.is_object());
    let table = &prov["iec_tables"][coupling]["table"];
    json!({
        "engine":prov["execution_engine"], "precision":prov["precision"],
        "fallback": !prov["resolved_fallback"].is_null() || prov["lossy_fallback_used"] == true,
        "used_gpu":gpu.is_some(), "gpu_execution_receipt":gpu,
        "law_sha256":table["law_sha256"],"series_id":table["series_id"],
        "j1": table["j1_j_per_m2"], "j2":table["j2_j_per_m2"],
    })
}

fn recorded_sample(
    p: ProblemIR,
    fem: bool,
    device: &str,
    expected: Option<(f64, f64)>,
) -> (fullmag_runner::StepStats, serde_json::Value) {
    let p = prepare(p, fem, device);
    if let Some((j1, j2)) = expected {
        let plan = fullmag_plan::plan(&p).expect("table IEC planning");
        assert_eq!(
            plan.common.resolved_backend,
            if fem {
                BackendTarget::Fem
            } else {
                BackendTarget::Fdm
            }
        );
        let (actual1, actual2, spacer) = match &plan.backend_plan {
            BackendPlanIR::FdmMultilayer(f) if !fem => {
                assert_eq!(f.interlayer_couplings.len(), 1);
                let c = &f.interlayer_couplings[0];
                (c.j1_j_per_m2, c.j2_j_per_m2, &c.spacer)
            }
            BackendPlanIR::Fem(f) if fem => {
                let couplings = &f.mtj_interfaces.as_ref().unwrap().interlayer_couplings;
                assert_eq!(couplings.len(), 1);
                let c = &couplings[0];
                (c.j1_j_per_m2, c.j2_j_per_m2, &c.spacer)
            }
            other => panic!("unexpected backend plan: {other:?}"),
        };
        let table = spacer
            .as_ref()
            .and_then(|s| s.table.as_ref())
            .expect("resolved table provenance");
        assert!(!table.law_sha256.is_empty());
        assert!(
            (actual1 - j1).abs() <= 1e-15 && (actual2 - j2).abs() <= 1e-15,
            "planned coefficients: {actual1:e}, {actual2:e} vs {j1:e}, {j2:e}"
        );
    }
    let dir = Dir::new();
    let mut initial = None;
    let r = if fem {
        // PG-BB records accepted iterates in RunResult. The initial (unrelaxed)
        // MFEM state is published separately through the scalar callback.
        fullmag_runner::run_problem_with_callback(&p, 1e-14, &dir.0, 0, |update| {
            if update.stats.step == 0 && initial.is_none() {
                initial = Some(update.stats);
            }
            fullmag_runner::StepAction::Continue
        })
    } else {
        run_problem(&p, 1.0e-14, &dir.0)
    }
    .expect("IEC runtime execution");
    assert_eq!(r.status, RunStatus::Completed);
    let meta: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.0.join("metadata.json")).expect("execution metadata"))
            .unwrap();
    let prov = &meta["execution_provenance"];
    if let Some((j1, j2)) = expected {
        let volume = &prov["iec_tables"][&p.couplings[0].coupling_id];
        let t = &volume["table"];
        assert_eq!(volume["material"], "Ru");
        assert_eq!(t["law_sha256"].as_str().unwrap().len(), 64);
        assert!((t["j1_j_per_m2"].as_f64().unwrap() - j1).abs() <= 1e-15);
        assert!((t["j2_j_per_m2"].as_f64().unwrap() - j2).abs() <= 1e-15);
    } else if matches!(&p.couplings[0].parameters,
        CouplingParametersIR::InterlayerExchangeTable { binding, .. }
        if binding.spacer.as_ref().is_some_and(|s| s.thickness_map.is_some()))
    {
        let volume = &prov["iec_tables"][&p.couplings[0].coupling_id];
        assert_eq!(volume["material"], "Ru");
        assert!(volume.get("table").is_none());
        assert_eq!(volume["spatial"]["version"], "ru_thickness_map.v1");
    } else if matches!(&p.couplings[0].parameters,
        CouplingParametersIR::InterlayerExchange {binding: Some(binding), ..}
        if binding.spacer.is_some())
    {
        let volume = &prov["iec_tables"][&p.couplings[0].coupling_id];
        assert_eq!(volume["material"], "Ru");
        assert!(volume["table"].is_null() && volume["spatial"].is_null());
    } else {
        assert!(prov.get("iec_tables").is_none());
    }
    let expected = match (fem, device) {
        (true, "cpu") => "fem_cpu_native",
        (true, _) => "fem_native_gpu",
        (false, "cpu") => "cpu_reference_multilayer",
        (false, _) => "cuda_native_multilayer_convolution",
    };
    assert_eq!(prov["execution_engine"], expected, "{prov}");
    assert_eq!(prov["precision"], "double");
    assert!(
        prov.get("resolved_fallback").is_none_or(|v| v.is_null()),
        "{prov}"
    );
    let stats = initial
        .or_else(|| r.steps.iter().find(|s| s.step == 0).cloned())
        .expect("unrelaxed physical step");
    (stats, execution_record(prov, &p.couplings[0].coupling_id))
}

fn close(label: &str, actual: f64, expected: f64, scale: f64, tol: f64) {
    assert!(
        (actual - expected).abs() <= tol * scale,
        "{label}: actual={actual:.16e}, expected={expected:.16e}, scale={scale:.3e}"
    );
}

// make(d, t1, t2, explicit) returns a certified geometry with the specified gap and thicknesses.
pub fn suite(make: impl Fn(f64, f64, f64, bool) -> ProblemIR, fem: bool, device: &str) {
    let base = make(0.825e-9, 2e-9, 4e-9, false);
    let cases = [
        (-0.5e-3, 0.0),
        (0.5e-3, 0.0),
        (0.0, -0.2e-3),
        (0.2e-3, -0.2e-3),
        (-0.5e-3, -0.1e-3),
        (0.0, 0.0),
    ];
    let mut max_error = 0.0_f64;
    for (j1, j2) in cases {
        let mut energies = [0.0; 3];
        for deg in [0.0_f64, 30.0, 45.0, 60.0, 90.0, 120.0, 135.0, 150.0, 180.0].into_iter() {
            let theta = deg.to_radians();
            let on = sample(
                base.clone(),
                fem,
                device,
                rotate(0.0),
                rotate(theta),
                j1,
                j2,
            );
            let off = sample(
                base.clone(),
                fem,
                device,
                rotate(0.0),
                rotate(theta),
                0.0,
                0.0,
            );
            let e = (on.e_total - off.e_total) / AREA;
            let c = theta.cos();
            let scale = (j1.abs() + j2.abs()).max(1.0e-3);
            max_error = max_error.max((e + j1 * c + j2 * c * c).abs() / scale);
            close("A04 energy density", e, -j1 * c - j2 * c * c, scale, 1e-10);
            if deg == 0.0 {
                energies[0] = e;
            }
            if deg == 90.0 {
                energies[1] = e;
            }
            if deg == 180.0 {
                energies[2] = e;
            }
        }
        close(
            "recovered J1",
            (energies[2] - energies[0]) * 0.5,
            j1,
            1e-3,
            1e-10,
        );
        close(
            "recovered J2",
            energies[1] - (energies[0] + energies[2]) * 0.5,
            j2,
            1e-3,
            1e-10,
        );
    }
    println!("A04 {device} fem={fem}: n=54 max_normalized_error={max_error:e}");
    let j1 = 0.2e-3;
    let j2 = -0.2e-3;
    let theta = 0.8_f64;
    let q = j1 + 2.0 * j2 * theta.cos();
    let expected = q * theta.sin();
    let mut best = f64::INFINITY;
    let mut errors = Vec::new();
    for eps in [1e-3, 1e-4, 1e-5, 1e-6, 1e-7] {
        let energy = |a: f64, b: f64| {
            sample(base.clone(), fem, device, rotate(a), rotate(b), j1, j2).e_total / AREA
        };
        let d1 = (energy(eps, theta) - energy(-eps, theta)) / (2.0 * eps);
        let d2 = (energy(0.0, theta + eps) - energy(0.0, theta - eps)) / (2.0 * eps);
        // The truncation term is the same on both sides. Use a fixed
        // central difference for reciprocity, before cancellation from
        // dividing the accumulated energy roundoff by a tiny epsilon.
        if eps == 1e-4 {
            close("opposite torques", d1 + d2, 0.0, 1e-3, 1e-10);
            println!(
                "A05 {device} fem={fem}: torque_sum={:e} J/m2 at eps={eps}",
                d1 + d2
            );
        }
        let error = (d2 - expected).abs().max((d1 + expected).abs());
        best = best.min(error);
        errors.push(error);
    }
    assert!(
        errors[1] < errors[0],
        "A05 derivative convergence {errors:?}"
    );
    println!("A05 {device} fem={fem}: derivative_errors={errors:?} J/m2");
    assert!(best <= 1e-6 * 1e-3, "A05 derivative errors {errors:?}");
    // At 90 degrees, B = mu0 H. The initial torque is evaluated by the selected backend.
    let s = sample(
        base.clone(),
        fem,
        device,
        rotate(0.0),
        rotate(std::f64::consts::FRAC_PI_2),
        -0.5e-3,
        -0.1e-3,
    );
    let b1 = -0.5e-3 / (1e6 * 2e-9);
    let b2 = -0.5e-3 / (0.8e6 * 4e-9);
    close("A06 B1y", b1, -0.25, 1.0, 1e-14);
    close("A06 B2x", b2, -0.15625, 1.0, 1e-14);
    println!(
        "A06 {device} fem={fem}: max_H={} A/m torque={} A/m",
        s.max_h_eff, s.max_torque_Apm
    );
    assert!(s.max_h_eff.is_finite() && s.max_h_eff > 0.0);
    // A P1 surface node has half the lumped mass of its through-
    // thickness column. Compare the FM average with the FDM cell field.
    let trace_factor = if fem { 2.0 } else { 1.0 };
    close(
        "A06 max H",
        s.max_h_eff / trace_factor,
        b1.abs() / MU0,
        b1.abs() / MU0,
        1e-10,
    );
    let thick = make(0.825e-9, 4e-9, 4e-9, false);
    let t = sample(
        thick,
        fem,
        device,
        rotate(0.0),
        rotate(std::f64::consts::FRAC_PI_2),
        -0.5e-3,
        -0.1e-3,
    );
    close(
        "A06 doubled first thickness max H",
        t.max_h_eff / trace_factor,
        b2.abs() / MU0,
        b1.abs() / MU0,
        1e-10,
    );
    for gap in [0.6e-9, 0.825e-9, 1.2e-9] {
        let p = make(gap, 2e-9, 4e-9, true);
        let ep = sample(
            p.clone(),
            fem,
            device,
            rotate(0.0),
            rotate(0.0),
            -0.5e-3,
            0.0,
        )
        .e_total;
        let ea = sample(
            p.clone(),
            fem,
            device,
            rotate(0.0),
            rotate(std::f64::consts::PI),
            -0.5e-3,
            0.0,
        )
        .e_total;
        println!(
            "B04 {device} fem={fem}: d={gap:e} m AP-P={:e} J/m2",
            (ea - ep) / AREA
        );
        close("B04 AP-P", (ea - ep) / AREA, -1e-3, 1e-3, 1e-10);
        let mut p = p;
        p.materials[1].exchange_stiffness *= 2.0;
        super::rkky_refresh(&mut p);
        let z = sample(p, fem, device, rotate(0.0), rotate(0.7), 0.0, 0.0);
        close("B06 zero energy", z.e_total, 0.0, AREA * 1e-3, 1e-10);
        close("B06 zero field", z.max_h_eff, 0.0, 1e5, 1e-10);
        close("B06 zero torque", z.max_torque_Apm, 0.0, 1e5, 1e-10);
    }
}

#[path = "table.rs"]
mod table;
pub use table::{finite_suite, material_suite, suite as table_suite};

#[path = "spatial.rs"]
mod spatial;
pub use spatial::suite as spatial_suite;
