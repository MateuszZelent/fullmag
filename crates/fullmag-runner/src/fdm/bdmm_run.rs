//! Adapter for the magnetic Bloch dynamic-matrix study. Only periodic
//! envelopes enter tracking and the spatial FFT. A Bloch phase is never
//! reapplied when a reduced wavevector is unfolded into laboratory k.

use std::{f64::consts::TAU, fmt::Write, time::Instant};

use fullmag_ir::{BlochBasisIR, EigenTargetIR, EquilibriumSourceIR, FdmEigenPlanIR, OutputIR};
use num_complex::Complex64;
use rayon::prelude::*;
use rustfft::{Fft, FftPlanner};
use serde::Serialize;
use serde_json::json;

use super::bdmm::{Cell, Equilibrium, Interface, Mode, Model};
use crate::eigen::{
    expand_k_sampling, track_branches, EigenSolverModel, KSampleDescriptor,
    ModalParticipationObservable, PathSolveResult, SingleKModeResult, SingleKSolveResult,
};
use crate::types::{
    AuxiliaryArtifact, ExecutedRun, ExecutionProvenance, RunError, RunResult, RunStatus, StepStats,
};

const SOLVER: EigenSolverModel = EigenSolverModel::FdmBdmm;
const ENVELOPES: &str = "eigen/bdmm/envelopes.c128";
// Bound the aggregate path allocation before relaxing or entering the dense solve.
// The unit is a single 3-component complex vector for one mode and one cell.
const MAX_PATH_VECTORS: usize = 1_048_576;

pub(super) fn validate(plan: &FdmEigenPlanIR) -> Result<(), RunError> {
    plan.validate_bdmm()
        .map_err(|message| RunError { message })?;
    let samples = plan
        .k_sampling
        .as_ref()
        .map_or(1, |s| s.sample_count_hint());
    if samples
        .saturating_mul(plan.count as usize)
        .saturating_mul(plan.fdm_base.initial_magnetization.len())
        > MAX_PATH_VECTORS
    {
        return Err(RunError {
            message: format!("BDMM path exceeds {MAX_PATH_VECTORS} cell-mode samples. Reduce count or split the path."),
        });
    }
    Ok(())
}

fn make_model(plan: &FdmEigenPlanIR) -> Model {
    let base = &plan.fdm_base;
    let [nx, _, nz] = base.grid.cells;
    let m = &base.material;
    let cells = (0..base.initial_magnetization.len())
        .map(|i| Cell {
            ms: m
                .ms_field
                .as_ref()
                .map_or(m.saturation_magnetisation, |v| v[i]),
            aex: if base.enable_exchange {
                m.a_field.as_ref().map_or(m.exchange_stiffness, |v| v[i])
            } else {
                0.0
            },
            ku1: m
                .ku1_field
                .as_ref()
                .map_or(m.uniaxial_anisotropy_ku1.unwrap_or(0.0), |v| v[i]),
            axis: m
                .anisotropy_axis_field
                .as_ref()
                .map_or(m.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]), |v| v[i]),
            dmi: m
                .dmi_vector_field
                .as_ref()
                .map_or(base.interfacial_dmi.unwrap_or(0.0), |v| v[i][2]),
        })
        .collect();
    Model {
        nx: nx as usize,
        nz: nz as usize,
        spacing: base.cell_size,
        cells,
        m0: base.initial_magnetization.clone(),
        bias: base.external_field.unwrap_or([0.0; 3]),
        gamma0: base.gyromagnetic_ratio,
        demag: base.enable_demag,
        interfaces: plan
            .bdmm_interfaces
            .iter()
            .map(|link| Interface {
                lower: link.lower as usize,
                upper: link.upper as usize,
                j1: link.j1,
                j2: link.j2,
            })
            .collect(),
    }
}

#[derive(Serialize)]
struct Harmonic {
    order: i32,
    k_rad_per_m: [f64; 3],
    coherent_xyz: [f64; 3],
    incoherent_xyz: [f64; 3],
}

fn harmonics(u: &[Complex64], fft: &dyn Fft<f64>, nz: usize, q: [f64; 3], g: f64) -> Vec<Harmonic> {
    let nx = fft.len();
    let mut weights = (0..nx)
        .map(|i| {
            let n = if i <= (nx - 1) / 2 {
                i as i32
            } else {
                i as i32 - nx as i32
            };
            Harmonic {
                order: n,
                k_rad_per_m: [q[0] + f64::from(n) * g, q[1], 0.0],
                coherent_xyz: [0.0; 3],
                incoherent_xyz: [0.0; 3],
            }
        })
        .collect::<Vec<_>>();
    let mut row = vec![Complex64::default(); nx];
    let mut sum = vec![Complex64::default(); nx];
    let mut scratch = vec![Complex64::default(); fft.get_inplace_scratch_len()];
    for a in 0..3 {
        sum.fill(Complex64::default());
        for z in 0..nz {
            for x in 0..nx {
                row[x] = u[3 * (z * nx + x) + a];
            }
            fft.process_with_scratch(&mut row, &mut scratch);
            for (i, c) in row.iter().enumerate() {
                sum[i] += c;
                weights[i].incoherent_xyz[a] += c.norm_sqr() / nx as f64;
            }
        }
        // The common cell-centre phase cancels for both intensity projections.
        for (i, c) in sum.iter().enumerate() {
            weights[i].coherent_xyz[a] = c.norm_sqr() / (nx * nz) as f64;
        }
    }
    weights
}

fn select_modes(plan: &FdmEigenPlanIR, modes: Vec<Mode>) -> Vec<(usize, Mode)> {
    let mut selected: Vec<_> = modes.into_iter().enumerate().collect();
    match plan.target {
        EigenTargetIR::Lowest => {}
        EigenTargetIR::Nearest { frequency_hz } => {
            selected.sort_by(|(_, a), (_, b)| {
                (a.omega / TAU - frequency_hz)
                    .abs()
                    .total_cmp(&(b.omega / TAU - frequency_hz).abs())
            });
        }
        EigenTargetIR::FrequencyWindow {
            frequency_min_hz,
            frequency_max_hz,
        } => {
            selected
                .retain(|(_, m)| (frequency_min_hz..=frequency_max_hz).contains(&(m.omega / TAU)));
        }
    }
    selected.truncate(plan.count as usize);
    selected
}

fn tracking_mode(raw_mode_index: usize, mode: Mode) -> SingleKModeResult {
    let max_amplitude = mode
        .envelope
        .iter()
        .map(|v| v.iter().map(|c| c.norm_sqr()).sum::<f64>())
        .fold(0.0, f64::max)
        .sqrt();
    SingleKModeResult {
        raw_mode_index,
        branch_id: None,
        frequency_real_hz: mode.omega / TAU,
        frequency_imag_hz: 0.0,
        angular_frequency_rad_per_s: mode.omega,
        eigenvalue_real: 0.0,
        eigenvalue_imag: mode.omega,
        norm: 1.0,
        mass_norm: None,
        max_amplitude,
        residual_relative_l2: Some(mode.residual),
        residual_norm: None,
        residual_linf: None,
        tangent_leakage_mean_abs: None,
        tangent_leakage_max_abs: None,
        tangent_leakage_weighted_relative_l2: None,
        dominant_polarization: String::new(),
        reduced_vector: Some(mode.envelope.into_iter().flatten().collect()),
        lifted_real: None,
        lifted_imag: None,
        amplitude: None,
        phase: None,
        // All active cells have equal volume. Tracking uses the normalized
        // Cartesian overlap, which is invariant to the local tangent frame.
        node_mass_weights: None,
        consistent_p1_metric: None,
        component_participation: ModalParticipationObservable::unavailable_without_context("cpu"),
    }
}

#[derive(Serialize)]
struct PublishedMode<'a> {
    sample_index: usize,
    raw_mode_index: usize,
    mode_index: usize,
    band_index: Option<usize>,
    branch_id: Option<usize>,
    tracking_confidence: Option<f64>,
    overlap_prev: Option<f64>,
    tracking_edge: Option<&'a crate::eigen::types::TrackingEdgeProvenance>,
    k_rad_per_m: [f64; 3],
    frequency_hz: f64,
    frequency_real_hz: f64,
    frequency_imag_hz: f64,
    omega_re_rad_s: f64,
    omega_im_rad_s: f64,
    residual_relative_l2: Option<f64>,
    projected_residual_relative_l2: f64,
    zero_mode: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    envelope_offset_bytes: Option<usize>,
    harmonics: Vec<Harmonic>,
}

#[derive(Serialize)]
struct PublishedSample<'a> {
    sample_index: usize,
    sample_label: Option<&'a str>,
    path_s: f64,
    k_rad_per_m: [f64; 3],
    modes: Vec<PublishedMode<'a>>,
}

#[derive(Serialize)]
struct Spectrum<'a> {
    #[serde(flatten)]
    metadata: serde_json::Value,
    mode_count: usize,
    modes: &'a [PublishedMode<'a>],
    samples: &'a [PublishedSample<'a>],
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>, RunError> {
    serde_json::to_vec(value).map_err(|error| RunError {
        message: format!("Could not serialize BDMM results: {error}"),
    })
}

fn artifact(path: &str, bytes: Vec<u8>) -> AuxiliaryArtifact {
    AuxiliaryArtifact {
        relative_path: path.into(),
        bytes,
    }
}

struct SolveDiagnostics {
    zero: bool,
    projected_residual: f64,
}

#[derive(Clone, Copy)]
enum Publication {
    Archive,
    Scan { window: Option<[f64; 2]> },
}

fn publish(
    plan: &FdmEigenPlanIR,
    model: &Model,
    equilibrium: &Equilibrium,
    path: &PathSolveResult,
    diagnostics: &[Vec<SolveDiagnostics>],
    elapsed: f64,
    publication: Publication,
) -> Result<Vec<AuxiliaryArtifact>, RunError> {
    let archive = matches!(publication, Publication::Archive);
    let period = model.nx as f64 * model.spacing[0];
    let fft = FftPlanner::new().plan_fft_inverse(model.nx);
    let mut envelopes = Vec::new();
    let mut csv = String::from("sample_index,kx_rad_per_m,ky_rad_per_m,kz_rad_per_m,raw_mode_index,branch_id,frequency_hz,zero_mode,residual_relative_l2,projected_residual_relative_l2\n");
    let mut samples = Vec::with_capacity(path.samples.len());
    let mut branch_csv = String::from(
        "branch_id,sample_index,raw_mode_index,frequency_hz,tracking_confidence,overlap_prev\n",
    );
    let mut points = std::collections::BTreeMap::new();
    for branch in &path.branches {
        for p in &branch.points {
            points.insert((p.sample_index, p.raw_mode_index), p);
            writeln!(
                branch_csv,
                "{},{},{},{:.15e},{:.12e},{}",
                branch.branch_id,
                p.sample_index,
                p.raw_mode_index,
                p.frequency_real_hz,
                p.tracking_confidence,
                p.overlap_prev.map(|v| v.to_string()).unwrap_or_default()
            )
            .unwrap();
        }
    }
    for (sample, diag) in path.samples.iter().zip(diagnostics) {
        let q = sample.sample.k_vector;
        let sample_index = sample.sample.sample_index;
        let mut modes = Vec::with_capacity(sample.modes.len());
        for (i, (m, d)) in sample.modes.iter().zip(diag).enumerate() {
            let u = m.reduced_vector.as_deref().ok_or_else(|| RunError {
                message: "BDMM lost a periodic envelope during branch tracking".into(),
            })?;
            let offset = archive.then_some(envelopes.len());
            if archive {
                for c in u {
                    envelopes.extend_from_slice(&c.re.to_le_bytes());
                    envelopes.extend_from_slice(&c.im.to_le_bytes());
                }
            }
            let mut weights = harmonics(u, fft.as_ref(), model.nz, q, TAU / period);
            if let Publication::Scan {
                window: Some([lo, hi]),
            } = publication
            {
                weights.retain(|h| (lo..=hi).contains(&h.k_rad_per_m[0]));
            }
            let point = points.get(&(sample_index, m.raw_mode_index));
            modes.push(PublishedMode {
                sample_index,
                raw_mode_index: m.raw_mode_index,
                mode_index: i,
                band_index: m.branch_id,
                branch_id: m.branch_id,
                tracking_confidence: point.map(|p| p.tracking_confidence),
                overlap_prev: point.and_then(|p| p.overlap_prev),
                tracking_edge: point.and_then(|p| p.tracking_edge.as_ref()),
                k_rad_per_m: q,
                frequency_hz: m.frequency_real_hz,
                frequency_real_hz: m.frequency_real_hz,
                frequency_imag_hz: 0.0,
                omega_re_rad_s: m.angular_frequency_rad_per_s,
                omega_im_rad_s: 0.0,
                residual_relative_l2: m.residual_relative_l2,
                projected_residual_relative_l2: d.projected_residual,
                zero_mode: d.zero,
                envelope_offset_bytes: offset,
                harmonics: weights,
            });
            writeln!(
                csv,
                "{sample_index},{:.15e},{:.15e},0,{},{},{:.15e},{},{},{:.12e}",
                q[0],
                q[1],
                m.raw_mode_index,
                m.branch_id.map(|n| n.to_string()).unwrap_or_default(),
                m.frequency_real_hz,
                d.zero,
                m.residual_relative_l2
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
                d.projected_residual
            )
            .unwrap();
        }
        samples.push(PublishedSample {
            sample_index,
            sample_label: sample.sample.label.as_deref(),
            path_s: sample.sample.path_s,
            k_rad_per_m: q,
            modes,
        });
    }
    let engine = crate::capabilities::RuntimeEngineId::FdmCpuReference.as_str();
    let first = samples.first().map_or(&[][..], |s| s.modes.as_slice());
    let spectrum = Spectrum {
        metadata: json!({
            "schema_version": "eigen_spectrum.v2",
            "backend_engine_id": engine, "solver_model": SOLVER.as_str(),
            "used_gpu": false, "coupled_mechanics": false, "period_m": period,
            "grid_cells": plan.fdm_base.grid.cells, "cell_size_m": model.spacing,
            "origin_m": plan.fdm_base.origin_m, "gamma0_rad_s_per_a_m": model.gamma0,
            "operator": plan.operator, "interfaces": plan.bdmm_interfaces,
            "equilibrium": {
                "source": plan.equilibrium, "iterations": equilibrium.iterations,
                "energy_j": equilibrium.energy_j,
                "energy_per_area_j_m2": equilibrium.energy_j / (period * model.spacing[1]),
                "torque_max_a_per_m": equilibrium.torque, "magnetization_xyz": model.m0,
            },
            "phase_convention": "exp(i*omega*t-i*q.r)",
            "normalization": "unit_l2", "envelope_path": archive.then_some(ENVELOPES),
            "envelope_dtype": archive.then_some("<c16"), "envelope_shape": archive.then_some([model.nz, model.nx, 3]),
            "diagnostics": {"relax_solve_and_tracking_seconds": elapsed, "tracking_notes": path.notes},
        }),
        mode_count: first.len(),
        modes: first,
        samples: &samples,
    };
    let bytes = encode(&spectrum)?;
    if !archive {
        return Ok(vec![artifact("eigen/spectrum.v2.json", bytes)]);
    }
    let path_index = json!({"samples": samples.iter().map(|sample| json!({
        "sample_index": sample.sample_index,
        "k_vector": sample.k_rad_per_m,
        "modes": sample.modes.iter().map(|mode| json!({
            "raw_mode_index": mode.raw_mode_index, "frequency_hz": mode.frequency_hz,
            "residual_relative_l2": mode.residual_relative_l2,
        })).collect::<Vec<_>>(),
    })).collect::<Vec<_>>()});
    let mut manifest = json!({
        "schema_version": "frequency_domain_manifest.v1", "solve_kind": "fdm_magnetic_bdmm_eigen",
        "study_product": "modal_eigen", "stage_kind": "eigenmodes", "scope_id": "scope:modal-eigen",
        "requested_execution": {"backend": "fdm", "device": "cpu", "precision": "double",
                                "operator": plan.operator.kind},
        "resolved_execution": {"backend": "fdm", "device": "cpu", "precision": "double",
                               "backend_engine_id": engine, "used_gpu": false},
        "backend_engine_id": engine, "solver_model": SOLVER.as_str(),
        "artifacts": {
            "path_path": "eigen/path.json", "solver_diagnostics_path": "eigen/diagnostics/solver.v1.json",
            "spectrum_v2_path": "eigen/spectrum.v2.json",
            "dispersion_csv_path": "eigen/dispersion.csv", "envelope_path": ENVELOPES,
        },
    });
    let mut artifacts = vec![
        artifact("eigen/path.json", encode(&path_index)?),
        artifact(
            "eigen/diagnostics/solver.v1.json",
            encode(&spectrum.metadata["diagnostics"])?,
        ),
        artifact("eigen/spectrum.v2.json", bytes.clone()),
        artifact("eigen/spectrum.json", bytes),
        artifact("eigen/dispersion.csv", csv.into_bytes()),
        artifact(ENVELOPES, envelopes),
    ];
    if path.samples.len() > 1 {
        manifest["artifacts"]["branches_csv_path"] = "eigen/branches.csv".into();
        artifacts.push(artifact("eigen/branches.csv", branch_csv.into_bytes()));
    }
    artifacts.push(artifact(
        "frequency_domain/manifest.v1.json",
        encode(&manifest)?,
    ));
    Ok(artifacts)
}

/// Compute a transient spectrum through the same planner, resource policy,
/// eigenproblem and publication conventions as a persisted stage.
pub fn solve_bdmm_spectrum_json(
    problem: &fullmag_ir::ProblemIR,
    window: Option<[f64; 2]>,
) -> Result<String, RunError> {
    if window.is_some_and(|[lo, hi]| !lo.is_finite() || !hi.is_finite() || lo > hi) {
        return Err(RunError {
            message: "Invalid BDMM observation window".into(),
        });
    }
    let plan = fullmag_plan::plan(problem)?;
    let fullmag_ir::BackendPlanIR::FdmEigen(eigen) = &plan.backend_plan else {
        return Err(RunError {
            message: "Expected a BDMM eigenmode stage".into(),
        });
    };
    let fullmag_ir::EigenOperatorIR::Bdmm(basis) = eigen.operator.kind else {
        return Err(RunError {
            message: "Expected method='bdmm'".into(),
        });
    };
    crate::validate_execution_plan_mechanics_support_for_device(problem, &plan)?;
    crate::require_resolved_runtime_sampling(problem, &plan)?;
    crate::require_physics_graph_runtime_provenance(problem, &plan)?;
    crate::validate_parallel_execution_workflow(problem, &plan)?;
    crate::dispatch::resolve_fdm_eigen_engine(problem, eigen)?;
    let threads = crate::configured_control_pool_threads(problem, &plan);
    let mut trial = crate::with_cpu_parallelism(threads, || {
        solve_path(
            eigen,
            basis,
            &plan.output_plan.outputs,
            Publication::Scan { window },
        )
    })?;
    let spectrum = trial.auxiliary_artifacts.pop().ok_or_else(|| RunError {
        message: "BDMM scan did not produce a spectrum".into(),
    })?;
    String::from_utf8(spectrum.bytes).map_err(|error| RunError {
        message: error.to_string(),
    })
}

pub(super) fn execute(
    plan: &FdmEigenPlanIR,
    basis: BlochBasisIR,
    outputs: &[OutputIR],
) -> Result<ExecutedRun, RunError> {
    solve_path(plan, basis, outputs, Publication::Archive)
}

fn solve_path(
    plan: &FdmEigenPlanIR,
    basis: BlochBasisIR,
    outputs: &[OutputIR],
    publication: Publication,
) -> Result<ExecutedRun, RunError> {
    validate(plan)?;
    if outputs.iter().any(|o| {
        !matches!(
            o,
            OutputIR::EigenSpectrum {
                fourier_projection: None,
                ..
            } | OutputIR::DispersionCurve { .. }
        )
    }) {
        return Err(RunError {
            message: "BDMM requires spectrum or dispersion output".into(),
        });
    }
    let start = Instant::now();
    let samples =
        expand_k_sampling(plan.k_sampling.as_ref()).map_err(|message| RunError { message })?;
    let mut model = make_model(plan);
    let eq = model
        .prepare(matches!(
            plan.equilibrium,
            EquilibriumSourceIR::RelaxedInitialState
        ))
        .map_err(|message| RunError { message })?;
    let prepared = model.prepared().map_err(|message| RunError { message })?;
    let solve = |sample: KSampleDescriptor| {
        let [qx, qy, _] = sample.k_vector;
        let nh = basis.harmonics.map(|n| n as usize);
        let nz = basis.thickness_modes.map(|n| n as usize);
        let modes = if matches!(plan.target, EigenTargetIR::Lowest) {
            prepared.solve_lowest([qx, qy], nh, nz, plan.count as usize)
        } else {
            prepared.solve([qx, qy], nh, nz)
        }
        .map_err(|e| RunError {
            message: format!(
                "BDMM sample {} at ({qx:e}, {qy:e}) rad/m: {e}",
                sample.sample_index
            ),
        })?;
        let (modes, diagnostics): (Vec<_>, Vec<_>) = select_modes(plan, modes)
            .into_iter()
            .map(|(i, m)| {
                let d = SolveDiagnostics {
                    zero: m.zero,
                    projected_residual: m.projected_residual,
                };
                (tracking_mode(i, m), d)
            })
            .unzip();
        Ok::<_, RunError>((
            SingleKSolveResult {
                sample,
                modes,
                relaxation_steps: eq.iterations as u64,
                solver_model: SOLVER,
                solver_notes: vec![],
                solver_diagnostics: None,
            },
            diagnostics,
        ))
    };
    let solved = samples
        .into_par_iter()
        .map(solve)
        .collect::<Result<Vec<_>, _>>()?;
    let (samples, diagnostics): (Vec<_>, Vec<_>) = solved.into_iter().unzip();
    let mut path = PathSolveResult {
        gamma0_rad_s_per_a_m: model.gamma0,
        samples,
        branches: vec![],
        solver_model: SOLVER,
        notes: vec![],
        include_demag: model.demag,
        dispersion_validation: None,
        k0_kittel_validation: None,
        solver_policy: None,
        dispersion_analytic_reference: None,
        k0_kittel_periodic_airbox_demag: None,
    };
    track_branches(&mut path, None);
    let elapsed = start.elapsed().as_secs_f64();
    let auxiliary_artifacts =
        publish(plan, &model, &eq, &path, &diagnostics, elapsed, publication)?;
    Ok(ExecutedRun {
        result: RunResult {
            status: RunStatus::Completed,
            steps: vec![StepStats {
                step: path.samples.iter().map(|s| s.modes.len() as u64).sum(),
                ..StepStats::default()
            }],
            final_magnetization: model.m0,
            completion: Some(crate::relaxation::resolve_stage_completion(
                RunStatus::Completed,
                None,
                crate::relaxation::RelaxationCompletionMetrics::default(),
            )),
        },
        initial_magnetization: plan.fdm_base.initial_magnetization.clone(),
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts,
        provenance: ExecutionProvenance {
            execution_engine: crate::capabilities::RuntimeEngineId::FdmCpuReference
                .as_str()
                .into(),
            precision: "double".into(),
            resolved_linear_solver: Some("fdm_bdmm_fourier_dct_cpu_fp64".into()),
            demag_operator_kind: model.demag.then(|| "fdm_bloch_slab_exact".into()),
            ..ExecutionProvenance::default()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_1_SQRT_2;

    #[test]
    fn periodic_envelope_is_unfolded_once_and_preserves_signed_order() {
        let nx = 9;
        let fft = FftPlanner::new().plan_fft_inverse(nx);
        let mut u = vec![Complex64::default(); 3 * nx];
        for x in 0..nx {
            u[3 * x + 2] = Complex64::from_polar(1.0 / 3.0, 2.0 * TAU * x as f64 / nx as f64);
        }
        let weights = harmonics(&u, fft.as_ref(), 1, [1.25, -5.0, 0.0], 10.0);
        let peak = weights.iter().find(|h| h.order == -2).unwrap();
        assert_eq!(peak.k_rad_per_m, [-18.75, -5.0, 0.0]);
        assert!((peak.coherent_xyz[2] - 1.0).abs() < 1e-12);
        assert!(weights
            .iter()
            .filter(|h| h.order != -2)
            .all(|h| h.incoherent_xyz[2] < 1e-25));
    }

    #[test]
    fn thickness_cancellation_does_not_remove_incoherent_power() {
        let fft = FftPlanner::new().plan_fft_inverse(2);
        let mut u = vec![Complex64::default(); 12];
        for i in 0..4 {
            u[3 * i] = Complex64::new(if i < 2 { 0.5 } else { -0.5 }, 0.0);
        }
        let w = harmonics(&u, fft.as_ref(), 2, [0.0; 3], 10.0);
        assert_eq!(w[0].coherent_xyz, [0.0; 3]);
        assert_eq!(w[0].incoherent_xyz, [1.0, 0.0, 0.0]);
        assert_eq!(w[1].order, -1);
        u.fill(Complex64::default());
        u[0].re = FRAC_1_SQRT_2;
        u[4].im = FRAC_1_SQRT_2;
        let w = harmonics(&u, fft.as_ref(), 2, [0.0; 3], 10.0);
        let power: f64 = w.iter().flat_map(|h| h.incoherent_xyz).sum();
        assert!((power - 1.0).abs() < 1e-12);
    }
}
