//! Smallest-eigenvalue stability test of the micromagnetic energy Hessian.
//!
//! Physics and decision rule: `docs/physics/0935-hysteresis-supervisor-and-nucleation-control.md`
//! (`supervisor-hessian-contract`, `supervisor-stability-verdict-contract`,
//! `supervisor-mode-descent-contract`).
//!
//! The Hessian is applied matrix-free through the effective field of the executing
//! lane, so this module has no field operator of its own. It works on tangent fields
//! `v(r) _|_ m(r)` stored as two scaled tangent components per free cell,
//! `x = sqrt(W) (v . e1, v . e2)`, in which the operator is symmetric in the plain
//! Euclidean inner product.

use std::sync::Arc;

use fullmag_ir::{BackendPlanIR, ExecutionPrecision, FdmPlanIR, TimeDependenceIR};
use nalgebra::{DMatrix, SymmetricEigen};
use num_complex::Complex64;
use rayon::prelude::*;
use rustfft::{Fft, FftPlanner};

use crate::hysteresis_supervisor::philox4x32_10;
use crate::types::RunError;
use crate::MU0;

type Vector3 = [f64; 3];

/// Evaluates `H_eff` [A/m] of a trial magnetization on the executing lane.
pub(crate) type FieldEvaluator<'a> = dyn FnMut(&[Vector3]) -> Result<Vec<Vector3>, RunError> + 'a;

/// Largest cell rotation of the finite-difference Hessian application [rad].
const FINITE_DIFFERENCE_ANGLE: f64 = 1.0e-4;
/// Number of lowest eigenpairs iterated together.
const BLOCK_PAIRS: usize = 3;
const RANDOM_VECTORS: usize = 3;
/// Rounds of fresh random vectors that must leave the converged minimum unchanged.
const VERIFICATION_ROUNDS: u32 = 1;
const MAX_BASIS: usize = 60;
const RESTART_BASIS: usize = 12;
const MAX_APPLICATIONS: u32 = 400;
/// First and last trial rotation of the unstable-mode line search [rad].
const DESCENT_FIRST_ANGLE: f64 = 1.0e-3;
const DESCENT_ANGLE_CAP: f64 = 0.5;
const PHILOX_TAG_STABILITY: u32 = 0x5354_4142; // "STAB"

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StabilityVerdict {
    Minimum,
    Saddle,
    Marginal,
    Undetermined,
}

impl StabilityVerdict {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Minimum => "minimum",
            Self::Saddle => "saddle",
            Self::Marginal => "marginal",
            Self::Undetermined => "undetermined",
        }
    }
}

/// Combine the measured quantities into the verdict of equation
/// `supervisor-stability-verdict`. A saddle needs no convergence: a trial field with
/// negative Rayleigh quotient already is a direction of decreasing energy.
fn stability_verdict(
    lambda_apm: f64,
    residual_apm: f64,
    asymmetry_apm: f64,
    tolerance_apm: f64,
    converged: bool,
) -> StabilityVerdict {
    if ![lambda_apm, residual_apm, asymmetry_apm, tolerance_apm]
        .iter()
        .all(|value| value.is_finite())
    {
        StabilityVerdict::Undetermined
    } else if lambda_apm + asymmetry_apm < -tolerance_apm {
        StabilityVerdict::Saddle
    } else if !converged || asymmetry_apm > tolerance_apm {
        StabilityVerdict::Undetermined
    } else if lambda_apm - residual_apm - asymmetry_apm > tolerance_apm {
        StabilityVerdict::Minimum
    } else {
        StabilityVerdict::Marginal
    }
}

#[derive(Debug, Clone)]
pub(crate) struct StabilityReport {
    pub verdict: StabilityVerdict,
    pub lambda_min_apm: f64,
    pub residual_apm: f64,
    pub asymmetry_apm: f64,
    pub tolerance_apm: f64,
    pub hessian_applications: u32,
    /// Lowest eigenvector as a tangent field with largest cell norm 1.
    pub mode: Vec<Vector3>,
}

/// Reason why the resolved plan has no stability test, or `None` when it has one.
pub(crate) fn stability_lane_unsupported_reason(backend_plan: &BackendPlanIR) -> Option<String> {
    let fdm =
        match backend_plan {
            BackendPlanIR::Fdm(fdm) => fdm,
            BackendPlanIR::FdmMultilayer(_) => {
                return Some("multilayer FDM has no tangent-Hessian stability test".to_string())
            }
            BackendPlanIR::Fem(_) => return Some(
                "FEM nodal effective field is not established as the lumped-mass energy gradient"
                    .to_string(),
            ),
            _ => return Some("backend has no tangent-Hessian stability test".to_string()),
        };
    let time_dependent_drive = fdm
        .field_drives
        .iter()
        .any(|drive| !matches!(drive.waveform, TimeDependenceIR::Constant));
    let blocked = [
        (
            fdm.precision != ExecutionPrecision::Double,
            "tangent-Hessian finite differences require double precision (FP64)",
        ),
        (
            fdm.llb.is_some(),
            "LLB states are not restricted to unit magnetization",
        ),
        (
            fdm.elastodynamics.is_some(),
            "coupled elastodynamics is not part of the magnetic energy Hessian",
        ),
        (
            fdm.current_density
                .is_some_and(|j| j.iter().any(|c| *c != 0.0))
                || fdm.sot_current_density.is_some_and(|j| j != 0.0)
                || !fdm.spin_transport_plans.is_empty()
                || !fdm.fdm_gpu_charge_transports.is_empty(),
            "spin-transfer, spin-orbit or transport-coupled torques are not energy gradients",
        ),
        (
            time_dependent_drive
                || !fdm.antenna_zeeman_masks.is_empty()
                || !fdm.solved_antenna_drive_bases.is_empty()
                || !fdm.mask_field_term_bases.is_empty()
                || fdm.oersted_time_dep_kind != 0,
            "time-dependent field terms have no static energy Hessian",
        ),
    ];
    blocked
        .iter()
        .find(|(applies, _)| *applies)
        .map(|(_, reason)| (*reason).to_string())
}

/// Free cells, their tangent bases and moments, and the exchange preconditioner of one state.
pub(crate) struct TangentSystem {
    magnetization: Vec<Vector3>,
    free: Vec<usize>,
    basis: Vec<[Vector3; 2]>,
    /// `sqrt(W_j / max W)` of every free cell.
    sqrt_weight: Vec<f64>,
    ms_apm: f64,
    exchange: ExchangePreconditioner,
}

impl TangentSystem {
    /// `moments` are the cell moments up to a common factor; `None` means equal moments.
    pub(crate) fn from_fdm_plan(
        plan: &FdmPlanIR,
        magnetization: &[Vector3],
        moments: Option<&[f64]>,
    ) -> Result<Self, RunError> {
        let n = magnetization.len();
        let cells: usize = plan.grid.cells.iter().map(|c| *c as usize).product();
        if n != cells || moments.is_some_and(|w| w.len() != n) {
            return Err(RunError {
                message: format!(
                    "stability test: {n} magnetization vectors do not match the {cells}-cell grid or its moments"
                ),
            });
        }
        let frozen = plan.frozen_spins.as_ref().map(|f| f.frozen_mask.as_slice());
        let is_free = |idx: usize| {
            let moment = moments.map_or(1.0, |w| w[idx]);
            moment.is_finite()
                && moment > 0.0
                && plan.active_mask.as_ref().is_none_or(|mask| mask[idx])
                && !frozen.is_some_and(|mask| mask.get(idx).copied().unwrap_or(false))
                && norm(magnetization[idx]) > 0.0
        };
        let free: Vec<usize> = (0..n).filter(|idx| is_free(*idx)).collect();
        let ms_apm = plan.material.saturation_magnetisation;
        let stiffness = if plan.enable_exchange {
            plan.material.exchange_stiffness
        } else {
            0.0
        };
        Self::new(
            magnetization,
            free,
            moments,
            ms_apm,
            ExchangePreconditioner::new(plan.grid.cells, plan.cell_size, stiffness, ms_apm),
        )
    }

    fn new(
        magnetization: &[Vector3],
        free: Vec<usize>,
        moments: Option<&[f64]>,
        ms_apm: f64,
        exchange: ExchangePreconditioner,
    ) -> Result<Self, RunError> {
        if free.is_empty() || !ms_apm.is_finite() || ms_apm <= 0.0 {
            return Err(RunError {
                message: "stability test: the state has no free magnetic cell".to_string(),
            });
        }
        let magnetization: Vec<Vector3> = magnetization
            .iter()
            .map(|m| {
                let length = norm(*m);
                if length > 0.0 {
                    scale(*m, 1.0 / length)
                } else {
                    *m
                }
            })
            .collect();
        let largest = free
            .iter()
            .map(|idx| moments.map_or(1.0, |w| w[*idx]))
            .fold(0.0, f64::max);
        let sqrt_weight = free
            .iter()
            .map(|idx| (moments.map_or(1.0, |w| w[*idx]) / largest).sqrt())
            .collect();
        let basis = free
            .iter()
            .map(|idx| tangent_basis(magnetization[*idx]))
            .collect();
        Ok(Self {
            magnetization,
            free,
            basis,
            sqrt_weight,
            ms_apm,
            exchange,
        })
    }

    fn dimension(&self) -> usize {
        2 * self.free.len()
    }

    /// Decision tolerance `epsilon_lambda` [A/m].
    fn tolerance_apm(&self) -> f64 {
        (1.0e-5 * self.ms_apm).max(1.0e-7 * self.exchange.largest_symbol)
    }

    /// Tangent field of the free cells (in `free` order) from scaled components.
    fn tangent_field(&self, x: &[f64]) -> Vec<Vector3> {
        (0..self.free.len())
            .into_par_iter()
            .map(|i| {
                let inv = 1.0 / self.sqrt_weight[i];
                let [e1, e2] = self.basis[i];
                let (a, b) = (x[2 * i] * inv, x[2 * i + 1] * inv);
                std::array::from_fn(|c| a * e1[c] + b * e2[c])
            })
            .collect()
    }

    /// Scaled tangent components of a Cartesian field given on the free cells.
    fn components(&self, field: impl Fn(usize) -> Vector3 + Sync) -> Vec<f64> {
        let pairs: Vec<[f64; 2]> = (0..self.free.len())
            .into_par_iter()
            .map(|i| {
                let value = field(i);
                let [e1, e2] = self.basis[i];
                [
                    self.sqrt_weight[i] * dot3(value, e1),
                    self.sqrt_weight[i] * dot3(value, e2),
                ]
            })
            .collect();
        pairs.into_iter().flatten().collect()
    }

    /// Rotate every free cell by `angle * |v|` towards `v`; other cells stay unchanged.
    fn rotated(&self, v: &[Vector3], angle: f64) -> Vec<Vector3> {
        let mut state = self.magnetization.clone();
        for (idx, v) in self.free.iter().zip(v) {
            let length = norm(*v);
            if length > 0.0 {
                let (sin, cos) = (angle * length).sin_cos();
                let m = self.magnetization[*idx];
                state[*idx] = std::array::from_fn(|c| cos * m[c] + sin * v[c] / length);
            }
        }
        state
    }

    /// `m . H_eff(m)` on the free cells: the curvature of the unit-length constraint.
    fn constraint_curvature(&self, field: &[Vector3]) -> Vec<f64> {
        self.free
            .iter()
            .map(|idx| dot3(self.magnetization[*idx], field[*idx]))
            .collect()
    }

    /// Smooth a residual with the shifted inverse exchange operator.
    fn precondition(&self, x: &[f64], shift_apm: f64) -> Vec<f64> {
        let tangent = self.tangent_field(x);
        let mut full = vec![[0.0; 3]; self.magnetization.len()];
        for (idx, v) in self.free.iter().zip(&tangent) {
            full[*idx] = *v;
        }
        self.exchange.apply(&mut full, shift_apm);
        self.components(|i| full[self.free[i]])
    }

    fn random_vector(&self, seed: u64, stream: u32) -> Vec<f64> {
        let key = [seed as u32, (seed >> 32) as u32];
        let uniform = |draw: u32| (f64::from(draw) + 0.5) / 2_147_483_648.0 - 1.0;
        (0..self.free.len())
            .flat_map(|i| {
                let i = i as u64;
                let draw = philox4x32_10(
                    [i as u32, (i >> 32) as u32, stream, PHILOX_TAG_STABILITY],
                    key,
                );
                [uniform(draw[0]), uniform(draw[1])]
            })
            .collect()
    }
}

/// Apply the tangent-space energy Hessian (equation `supervisor-hessian-operator`) to `x`.
fn apply_hessian(
    system: &TangentSystem,
    curvature: &[f64],
    x: &[f64],
    field: &mut FieldEvaluator<'_>,
) -> Result<Vec<f64>, RunError> {
    let mut v = system.tangent_field(x);
    let largest = v.iter().map(|v| norm(*v)).fold(0.0, f64::max);
    if !(largest > 0.0) {
        return Ok(vec![0.0; x.len()]);
    }
    v.par_iter_mut().for_each(|v| *v = scale(*v, 1.0 / largest));
    let plus = evaluate(system, &system.rotated(&v, FINITE_DIFFERENCE_ANGLE), field)?;
    let minus = evaluate(system, &system.rotated(&v, -FINITE_DIFFERENCE_ANGLE), field)?;
    let slope = largest / (2.0 * FINITE_DIFFERENCE_ANGLE);
    Ok(system.components(|i| {
        let idx = system.free[i];
        std::array::from_fn(|c| {
            -slope * (plus[idx][c] - minus[idx][c]) + curvature[i] * largest * v[i][c]
        })
    }))
}

fn evaluate(
    system: &TangentSystem,
    state: &[Vector3],
    field: &mut FieldEvaluator<'_>,
) -> Result<Vec<Vector3>, RunError> {
    let values = field(state)?;
    if values.len() != system.magnetization.len() {
        return Err(RunError {
            message: format!(
                "stability test: effective field has {} vectors, expected {}",
                values.len(),
                system.magnetization.len()
            ),
        });
    }
    Ok(values)
}

/// Orthonormal Rayleigh-Ritz basis with the images of its vectors.
#[derive(Default)]
struct RitzBasis {
    vectors: Vec<Vec<f64>>,
    images: Vec<Vec<f64>>,
    /// Projected operator before symmetrization, row by row.
    projected: Vec<Vec<f64>>,
}

struct RitzPair {
    value: f64,
    vector: Vec<f64>,
    residual: Vec<f64>,
    residual_norm: f64,
}

impl RitzBasis {
    /// Orthonormalize `candidate` against the basis; `None` if it adds no direction.
    fn orthonormalized(&self, mut candidate: Vec<f64>) -> Option<Vec<f64>> {
        let original = dot(&candidate, &candidate).sqrt();
        if !original.is_finite() || original <= 0.0 {
            return None;
        }
        for _ in 0..2 {
            for vector in &self.vectors {
                let overlap = dot(vector, &candidate);
                axpy(&mut candidate, -overlap, vector);
            }
        }
        let remaining = dot(&candidate, &candidate).sqrt();
        if remaining <= 1.0e-8 * original {
            return None;
        }
        candidate.iter_mut().for_each(|value| *value /= remaining);
        Some(candidate)
    }

    fn push(&mut self, vector: Vec<f64>, image: Vec<f64>) {
        for (row, basis_vector) in self.projected.iter_mut().zip(&self.vectors) {
            row.push(dot(basis_vector, &image));
        }
        self.vectors.push(vector);
        self.images.push(image);
        let last = self.vectors.last().expect("vector was just pushed");
        self.projected
            .push(self.images.iter().map(|image| dot(last, image)).collect());
    }

    fn asymmetry(&self) -> f64 {
        let n = self.projected.len();
        (0..n)
            .flat_map(|row| (0..row).map(move |col| (row, col)))
            .map(|(row, col)| 0.5 * (self.projected[row][col] - self.projected[col][row]).abs())
            .fold(0.0, f64::max)
    }

    fn lowest_pairs(&self, count: usize) -> Vec<RitzPair> {
        let n = self.vectors.len();
        let eigen = SymmetricEigen::new(DMatrix::from_fn(n, n, |row, col| {
            0.5 * (self.projected[row][col] + self.projected[col][row])
        }));
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|a, b| eigen.eigenvalues[*a].total_cmp(&eigen.eigenvalues[*b]));
        order
            .into_iter()
            .take(count)
            .map(|column| {
                let value = eigen.eigenvalues[column];
                let mut vector = vec![0.0; self.vectors[0].len()];
                let mut residual = vec![0.0; vector.len()];
                for k in 0..n {
                    let coefficient = eigen.eigenvectors[(k, column)];
                    axpy(&mut vector, coefficient, &self.vectors[k]);
                    axpy(&mut residual, coefficient, &self.images[k]);
                }
                axpy(&mut residual, -value, &vector);
                let residual_norm = dot(&residual, &residual).sqrt();
                RitzPair {
                    value,
                    vector,
                    residual,
                    residual_norm,
                }
            })
            .collect()
    }

    /// Replace the basis by its lowest Ritz vectors.
    fn restarted(&self) -> Self {
        let mut basis = Self::default();
        for pair in self.lowest_pairs(RESTART_BASIS) {
            let mut image = pair.residual;
            axpy(&mut image, pair.value, &pair.vector);
            basis.push(pair.vector, image);
        }
        basis
    }
}

/// Smallest eigenvalue of the energy Hessian at the state of `system`, with its verdict.
pub(crate) fn test_tangent_stability(
    system: &TangentSystem,
    field: &mut FieldEvaluator<'_>,
    seed: u64,
) -> Result<StabilityReport, RunError> {
    let base_field = evaluate(system, &system.magnetization, field)?;
    let curvature = system.constraint_curvature(&base_field);
    let mean_square = system
        .free
        .iter()
        .map(|idx| dot3(base_field[*idx], base_field[*idx]))
        .sum::<f64>()
        / system.free.len() as f64;
    let shift = mean_square.sqrt().max(0.02 * system.ms_apm);
    let tolerance = system.tolerance_apm();
    let residual_tolerance = 0.1 * tolerance;

    let mut stream = 0_u32;
    let mut random_block = || -> Vec<Vec<f64>> {
        (0..RANDOM_VECTORS)
            .map(|_| {
                stream += 1;
                system.precondition(&system.random_vector(seed, stream), shift)
            })
            .collect()
    };
    let mut candidates: Vec<Vec<f64>> = (0..3)
        .map(|axis| system.components(|_| std::array::from_fn(|c| f64::from(u8::from(c == axis)))))
        .collect();
    candidates.extend(random_block());

    let mut basis = RitzBasis::default();
    let mut applications = 0_u32;
    let mut asymmetry = 0.0_f64;
    let mut verification_left = VERIFICATION_ROUNDS;
    let (lowest, converged) = loop {
        if basis.vectors.len() + candidates.len() > MAX_BASIS {
            basis = basis.restarted();
        }
        let mut extended = false;
        for candidate in candidates.drain(..) {
            if applications >= MAX_APPLICATIONS {
                break;
            }
            let Some(vector) = basis.orthonormalized(candidate) else {
                continue;
            };
            let image = apply_hessian(system, &curvature, &vector, field)?;
            applications += 1;
            if image.iter().any(|value| !value.is_finite()) {
                return Err(RunError {
                    message: "stability test: the effective field returned non-finite values"
                        .to_string(),
                });
            }
            basis.push(vector, image);
            extended = true;
        }
        asymmetry = asymmetry.max(basis.asymmetry());
        let mut pairs = basis.lowest_pairs(BLOCK_PAIRS);
        let lowest_value = pairs[0].value;
        let accepted = |pair: &RitzPair| {
            pair.residual_norm <= residual_tolerance.max(0.01 * (pair.value - lowest_value))
        };
        let proven_saddle = lowest_value + asymmetry < -tolerance
            && pairs[0].residual_norm <= residual_tolerance.max(0.1 * lowest_value.abs());
        let resolved = pairs.iter().all(accepted);
        let exhausted = !extended || basis.vectors.len() == system.dimension();
        if proven_saddle || (resolved && (verification_left == 0 || exhausted)) {
            break (pairs.swap_remove(0), true);
        }
        if exhausted || applications >= MAX_APPLICATIONS {
            break (pairs.swap_remove(0), false);
        }
        if resolved {
            verification_left -= 1;
            candidates = random_block();
        } else {
            candidates = pairs
                .iter()
                .filter(|pair| !accepted(pair))
                .map(|pair| system.precondition(&pair.residual, shift))
                .collect();
        }
    };

    let mut mode = system.tangent_field(&lowest.vector);
    let largest = mode.iter().map(|v| norm(*v)).fold(0.0, f64::max);
    mode.iter_mut().for_each(|v| *v = scale(*v, 1.0 / largest));
    Ok(StabilityReport {
        verdict: stability_verdict(
            lowest.value,
            lowest.residual_norm,
            asymmetry,
            tolerance,
            converged,
        ),
        lambda_min_apm: lowest.value,
        residual_apm: lowest.residual_norm,
        asymmetry_apm: asymmetry,
        tolerance_apm: tolerance,
        hessian_applications: applications,
        mode,
    })
}

/// Line minimum of the energy along the geodesic of `mode` (equation
/// `supervisor-mode-descent`), or `None` when the energy rises both ways.
pub(crate) fn descend_along_mode(
    system: &TangentSystem,
    mode: &[Vector3],
    field: &mut FieldEvaluator<'_>,
    seed: u64,
) -> Result<Option<Vec<Vector3>>, RunError> {
    let normalization: f64 = mode
        .iter()
        .zip(&system.sqrt_weight)
        .map(|(v, w)| w * w * dot3(*v, *v))
        .sum();
    // Derivative of the energy per unit angle, in field units [A/m].
    let mut slope = |angle: f64, sign: f64| -> Result<f64, RunError> {
        let values = evaluate(system, &system.rotated(mode, sign * angle), field)?;
        let work: f64 = system
            .free
            .iter()
            .zip(mode)
            .zip(&system.sqrt_weight)
            .map(|((idx, v), w)| {
                let length = norm(*v);
                if length <= 0.0 {
                    return 0.0;
                }
                let (sin, cos) = (sign * angle * length).sin_cos();
                let m = system.magnetization[*idx];
                let tangent = std::array::from_fn(|c| sign * (cos * v[c] - sin * length * m[c]));
                w * w * dot3(values[*idx], tangent)
            })
            .sum();
        Ok(-work / normalization)
    };

    let noise = 1.0e-12 * system.ms_apm;
    let forward = slope(DESCENT_FIRST_ANGLE, 1.0)?;
    let backward = slope(DESCENT_FIRST_ANGLE, -1.0)?;
    if !(forward.min(backward) < -noise) {
        return Ok(None);
    }
    let tied = (forward - backward).abs() <= 1.0e-6 * forward.abs().max(backward.abs());
    let sign = if tied {
        if seed & 1 == 0 {
            1.0
        } else {
            -1.0
        }
    } else if forward < backward {
        1.0
    } else {
        -1.0
    };

    let mut lower = DESCENT_FIRST_ANGLE;
    let mut upper = lower;
    while upper < DESCENT_ANGLE_CAP {
        upper = (2.0 * upper).min(DESCENT_ANGLE_CAP);
        if slope(upper, sign)? >= 0.0 {
            // Bisection to 2^-10 of the bracket places the start well inside the
            // new basin; the settle that follows finds the actual minimum.
            for _ in 0..10 {
                let middle = 0.5 * (lower + upper);
                if slope(middle, sign)? < 0.0 {
                    lower = middle;
                } else {
                    upper = middle;
                }
            }
            break;
        }
        lower = upper;
    }
    Ok(Some(system.rotated(mode, sign * lower)))
}

/// Shifted inverse of the periodic finite-difference exchange operator.
struct ExchangePreconditioner {
    dims: [usize; 3],
    symbol: Vec<f64>,
    largest_symbol: f64,
    forward: [Arc<dyn Fft<f64>>; 3],
    inverse: [Arc<dyn Fft<f64>>; 3],
}

impl ExchangePreconditioner {
    fn new(cells: [u32; 3], cell_size: Vector3, stiffness: f64, ms_apm: f64) -> Self {
        let dims = cells.map(|n| n.max(1) as usize);
        // H_ex = 2 A / (mu0 Ms) laplacian(m); one axis contributes 2 (1 - cos k) / d^2.
        let axis_scale: Vector3 = std::array::from_fn(|q| {
            if dims[q] > 1 && stiffness.is_finite() && stiffness > 0.0 {
                4.0 * stiffness / (MU0 * ms_apm * cell_size[q] * cell_size[q])
            } else {
                0.0
            }
        });
        let axis: [Vec<f64>; 3] = std::array::from_fn(|q| {
            (0..dims[q])
                .map(|k| {
                    let phase = 2.0 * std::f64::consts::PI * k as f64 / dims[q] as f64;
                    axis_scale[q] * (1.0 - phase.cos())
                })
                .collect()
        });
        let mut symbol = Vec::with_capacity(dims.iter().product());
        for z in &axis[2] {
            for y in &axis[1] {
                symbol.extend(axis[0].iter().map(|x| x + y + z));
            }
        }
        let mut planner = FftPlanner::new();
        Self {
            dims,
            symbol,
            largest_symbol: 2.0 * axis_scale.iter().sum::<f64>(),
            forward: std::array::from_fn(|q| planner.plan_fft_forward(dims[q])),
            inverse: std::array::from_fn(|q| planner.plan_fft_inverse(dims[q])),
        }
    }

    fn apply(&self, values: &mut [Vector3], shift_apm: f64) {
        let norm = 1.0 / values.len() as f64;
        // The symbol is real and even, so two real components share one transform.
        for (re, im) in [(0, Some(1)), (2, None)] {
            let mut data: Vec<Complex64> = values
                .iter()
                .map(|v| Complex64::new(v[re], im.map_or(0.0, |c| v[c])))
                .collect();
            self.transform(&mut data, &self.forward);
            data.par_iter_mut()
                .zip(&self.symbol)
                .for_each(|(value, symbol)| *value *= norm / (symbol + shift_apm));
            self.transform(&mut data, &self.inverse);
            for (v, value) in values.iter_mut().zip(&data) {
                v[re] = value.re;
                if let Some(c) = im {
                    v[c] = value.im;
                }
            }
        }
    }

    fn transform(&self, data: &mut [Complex64], plans: &[Arc<dyn Fft<f64>>; 3]) {
        let [nx, ny, nz] = self.dims;
        if nx > 1 {
            data.par_chunks_mut(nx)
                .for_each(|row| plans[0].process(row));
        }
        if ny > 1 {
            data.par_chunks_mut(nx * ny).for_each(|plane| {
                let mut line = vec![Complex64::default(); ny];
                for x in 0..nx {
                    (0..ny).for_each(|y| line[y] = plane[x + nx * y]);
                    plans[1].process(&mut line);
                    (0..ny).for_each(|y| plane[x + nx * y] = line[y]);
                }
            });
        }
        if nz > 1 {
            let stride = nx * ny;
            let mut line = vec![Complex64::default(); nz];
            for start in 0..stride {
                (0..nz).for_each(|z| line[z] = data[start + stride * z]);
                plans[2].process(&mut line);
                (0..nz).for_each(|z| data[start + stride * z] = line[z]);
            }
        }
    }
}

fn tangent_basis(m: Vector3) -> [Vector3; 2] {
    // Cross with the axis least aligned with m.
    let axis = (0..3)
        .min_by(|a, b| m[*a].abs().total_cmp(&m[*b].abs()))
        .expect("three axes");
    let unit: Vector3 = std::array::from_fn(|c| f64::from(u8::from(c == axis)));
    let e1 = cross(m, unit);
    let e1 = scale(e1, 1.0 / norm(e1));
    [e1, cross(m, e1)]
}

fn dot3(a: Vector3, b: Vector3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm(a: Vector3) -> f64 {
    dot3(a, a).sqrt()
}

fn scale(a: Vector3, factor: f64) -> Vector3 {
    a.map(|value| value * factor)
}

fn cross(a: Vector3, b: Vector3) -> Vector3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Fixed chunks keep the reduction order, and therefore the result, reproducible.
const REDUCTION_CHUNK: usize = 8192;

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.par_chunks(REDUCTION_CHUNK)
        .zip(b.par_chunks(REDUCTION_CHUNK))
        .map(|(a, b)| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>())
        .collect::<Vec<_>>()
        .into_iter()
        .sum()
}

fn axpy(target: &mut [f64], factor: f64, source: &[f64]) {
    target
        .par_chunks_mut(REDUCTION_CHUNK)
        .zip(source.par_chunks(REDUCTION_CHUNK))
        .for_each(|(target, source)| {
            for (t, s) in target.iter_mut().zip(source) {
                *t += factor * s;
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: f64 = 8.0e5;
    const STIFFNESS: f64 = 1.3e-11;
    const H_K: f64 = 0.1 / MU0;
    const CELLS: [u32; 3] = [12, 10, 1];
    const CELL: Vector3 = [4.0e-9, 4.0e-9, 5.0e-9];

    /// Periodic exchange, x easy axis and a uniform applied field.
    fn field(applied: Vector3) -> impl FnMut(&[Vector3]) -> Result<Vec<Vector3>, RunError> {
        move |m| {
            let [nx, ny, _] = CELLS.map(|n| n as usize);
            let exchange = 2.0 * STIFFNESS / (MU0 * MS);
            Ok((0..nx * ny)
                .map(|idx| {
                    let (x, y) = (idx % nx, idx / nx);
                    let neighbours = [
                        ((x + 1) % nx + nx * y, CELL[0]),
                        ((x + nx - 1) % nx + nx * y, CELL[0]),
                        (x + nx * ((y + 1) % ny), CELL[1]),
                        (x + nx * ((y + ny - 1) % ny), CELL[1]),
                    ];
                    let mut h = applied;
                    h[0] += H_K * m[idx][0];
                    for (other, d) in neighbours {
                        for c in 0..3 {
                            h[c] += exchange * (m[other][c] - m[idx][c]) / (d * d);
                        }
                    }
                    h
                })
                .collect())
        }
    }

    fn system(m: Vector3) -> TangentSystem {
        let n = CELLS.iter().map(|c| *c as usize).product();
        TangentSystem::new(
            &vec![m; n],
            (0..n).collect(),
            None,
            MS,
            ExchangePreconditioner::new(CELLS, CELL, STIFFNESS, MS),
        )
        .expect("uniform film")
    }

    #[test]
    fn eigenvalue_matches_stoner_wohlfarth_on_both_axes() {
        for reduced in [0.5, 0.9, 0.999, 1.001, 1.1] {
            let h = reduced * H_K;
            let easy =
                test_tangent_stability(&system([1.0, 0.0, 0.0]), &mut field([-h, 0.0, 0.0]), 7)
                    .unwrap();
            let hard =
                test_tangent_stability(&system([0.0, 1.0, 0.0]), &mut field([0.0, h, 0.0]), 7)
                    .unwrap();
            assert!((easy.lambda_min_apm - (H_K - h)).abs() < easy.tolerance_apm);
            assert!((hard.lambda_min_apm - (h - H_K)).abs() < hard.tolerance_apm);
            let (easy_expected, hard_expected) = if reduced < 1.0 {
                (StabilityVerdict::Minimum, StabilityVerdict::Saddle)
            } else {
                (StabilityVerdict::Saddle, StabilityVerdict::Minimum)
            };
            assert_eq!(easy.verdict, easy_expected);
            assert_eq!(hard.verdict, hard_expected);
        }
    }

    #[test]
    fn descent_leaves_a_saddle_and_not_a_degenerate_minimum() {
        // Hard axis below H_K: the line minimum is the tilted Stoner-Wohlfarth state.
        let hard = system([0.0, 1.0, 0.0]);
        let mut evaluate = field([0.0, 0.99 * H_K, 0.0]);
        let report = test_tangent_stability(&hard, &mut evaluate, 7).unwrap();
        let state = descend_along_mode(&hard, &report.mode, &mut evaluate, 7)
            .unwrap()
            .expect("saddle has a descent direction");
        assert!((state[0][1] - 0.99).abs() < 1.0e-4);

        // Exactly at H_K the hard axis is a degenerate minimum, the easy axis is not.
        let mut evaluate = field([0.0, H_K, 0.0]);
        let report = test_tangent_stability(&hard, &mut evaluate, 7).unwrap();
        assert_eq!(report.verdict, StabilityVerdict::Marginal);
        assert!(descend_along_mode(&hard, &report.mode, &mut evaluate, 7)
            .unwrap()
            .is_none());
        let easy = system([1.0, 0.0, 0.0]);
        let mut evaluate = field([-H_K, 0.0, 0.0]);
        let report = test_tangent_stability(&easy, &mut evaluate, 7).unwrap();
        assert_eq!(report.verdict, StabilityVerdict::Marginal);
        assert!(descend_along_mode(&easy, &report.mode, &mut evaluate, 7)
            .unwrap()
            .is_some());
    }

    #[test]
    fn verdict_never_certifies_without_convergence_or_symmetry() {
        let tolerance = 8.0;
        assert_eq!(
            stability_verdict(1.0e4, 0.1, 0.0, tolerance, true),
            StabilityVerdict::Minimum
        );
        assert_eq!(
            stability_verdict(1.0e4, 0.1, 0.0, tolerance, false),
            StabilityVerdict::Undetermined
        );
        assert_eq!(
            stability_verdict(1.0e4, 0.1, 100.0, tolerance, true),
            StabilityVerdict::Undetermined
        );
        assert_eq!(
            stability_verdict(1.0, 0.1, 0.0, tolerance, true),
            StabilityVerdict::Marginal
        );
        assert_eq!(
            stability_verdict(-1.0e4, 5.0e3, 0.0, tolerance, false),
            StabilityVerdict::Saddle
        );
        assert_eq!(
            stability_verdict(f64::NAN, 0.1, 0.0, tolerance, true),
            StabilityVerdict::Undetermined
        );
    }
}
