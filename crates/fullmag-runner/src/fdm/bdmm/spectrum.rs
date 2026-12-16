//! Fourier/DCT Galerkin projection of the tangent LLG pencil.

use super::{cross, dot, field::FieldPlan, normalize, Mode, Model, MAX_TANGENT_DIMENSION};
use nalgebra::{Cholesky, DMatrix, DVector, Dyn, SymmetricEigen};
use num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

type C = Complex<f64>;
const ZERO: C = C::new(0.0, 0.0);
type Tangent = [C; 2];
type Frame = [[f64; 3]; 2];

struct Basis {
    nx: usize,
    nz: usize,
    x_indices: Vec<usize>,
    z_profiles: Vec<Vec<f64>>,
    forward: Arc<dyn Fft<f64>>,
    inverse: Arc<dyn Fft<f64>>,
}

impl Basis {
    fn new(
        model: &Model,
        harmonics: Option<usize>,
        thickness_modes: Option<usize>,
    ) -> Result<Self, String> {
        let nx = model.nx;
        let nz = model.nz;
        let x_indices: Vec<usize> = if let Some(m) = harmonics {
            let count = m
                .checked_mul(2)
                .and_then(|v| v.checked_add(1))
                .ok_or("BDMM harmonic count overflow")?;
            if count > nx {
                return Err("BDMM harmonic truncation requires 2*M+1 <= nx".into());
            }
            (-(m as isize)..=(m as isize))
                .map(|n| n.rem_euclid(nx as isize) as usize)
                .collect()
        } else {
            (0..nx).collect()
        };
        let p = thickness_modes.unwrap_or(nz);
        if p == 0 || p > nz {
            return Err("BDMM thickness mode count must lie in 1..=nz".into());
        }
        let dimension = 2 * x_indices.len() * p;
        if dimension > MAX_TANGENT_DIMENSION {
            return Err(format!("BDMM tangent dimension {dimension} exceeds {MAX_TANGENT_DIMENSION}; select a smaller basis"));
        }
        let z_profiles: Vec<Vec<f64>> = if thickness_modes.is_some() {
            (0..p)
                .map(|mode| {
                    let scale = if mode == 0 {
                        (1.0 / nz as f64).sqrt()
                    } else {
                        (2.0 / nz as f64).sqrt()
                    };
                    (0..nz)
                        .map(|z| {
                            scale
                                * (std::f64::consts::PI * mode as f64 * (z as f64 + 0.5)
                                    / nz as f64)
                                    .cos()
                        })
                        .collect()
                })
                .collect()
        } else {
            (0..nz)
                .map(|mode| (0..nz).map(|z| if mode == z { 1.0 } else { 0.0 }).collect())
                .collect()
        };
        let mut planner = FftPlanner::<f64>::new();
        Ok(Self {
            nx,
            nz,
            x_indices,
            z_profiles,
            forward: planner.plan_fft_forward(nx),
            inverse: planner.plan_fft_inverse(nx),
        })
    }

    fn dimension(&self) -> usize {
        2 * self.x_indices.len() * self.z_profiles.len()
    }

    // Coordinates are orthonormal in weighted tangent space. The FFT convention
    // expands exp(-i n G x), with symmetric 1/sqrt(Nx) normalization.
    fn expand(&self, coeff: &DVector<C>) -> Vec<Tangent> {
        let mut values = vec![[ZERO; 2]; self.nx * self.nz];
        let mut work = vec![ZERO; self.nx];
        let mut scratch = vec![ZERO; self.forward.get_inplace_scratch_len()];
        let norm = (self.nx as f64).sqrt();
        let p = self.z_profiles.len();
        for z in 0..self.nz {
            for axis in 0..2 {
                work.fill(ZERO);
                for (n, &index) in self.x_indices.iter().enumerate() {
                    let mut value = ZERO;
                    for mode in 0..p {
                        value += coeff[(n * p + mode) * 2 + axis] * self.z_profiles[mode][z];
                    }
                    work[index] = value;
                }
                self.forward.process_with_scratch(&mut work, &mut scratch);
                for x in 0..self.nx {
                    values[z * self.nx + x][axis] = work[x] / norm;
                }
            }
        }
        values
    }

    fn compress(&self, values: &[Tangent]) -> DVector<C> {
        let p = self.z_profiles.len();
        let mut result = DVector::<C>::zeros(self.dimension());
        let mut work = vec![ZERO; self.nx];
        let mut scratch = vec![ZERO; self.inverse.get_inplace_scratch_len()];
        let norm = (self.nx as f64).sqrt();
        for z in 0..self.nz {
            for axis in 0..2 {
                for x in 0..self.nx {
                    work[x] = values[z * self.nx + x][axis];
                }
                self.inverse.process_with_scratch(&mut work, &mut scratch);
                for (n, &index) in self.x_indices.iter().enumerate() {
                    let value = work[index] / norm;
                    for mode in 0..p {
                        result[(n * p + mode) * 2 + axis] += value * self.z_profiles[mode][z];
                    }
                }
            }
        }
        result
    }
}

// Parallel transport avoids chart jumps for a rotating texture. Distribute
// the holonomy around each x period to obtain a periodic frame.
fn transport(v: [f64; 3], from: [f64; 3], to: [f64; 3]) -> Result<[f64; 3], String> {
    let denominator = 1.0 + dot(from, to);
    let projected = if denominator > 1.0e-8 {
        let factor = dot(v, to) / denominator;
        [
            v[0] - factor * (from[0] + to[0]),
            v[1] - factor * (from[1] + to[1]),
            v[2] - factor * (from[2] + to[2]),
        ]
    } else {
        // Adjacent antipodal spins do not determine a unique transport.
        let axis = (0..3)
            .min_by(|&a, &b| to[a].abs().total_cmp(&to[b].abs()))
            .unwrap();
        let mut e = [0.0; 3];
        e[axis] = 1.0;
        let d = dot(e, to);
        [e[0] - d * to[0], e[1] - d * to[1], e[2] - d * to[2]]
    };
    normalize(projected)
}

pub(super) fn frames(model: &Model) -> Result<Vec<Frame>, String> {
    let mut result = vec![[[0.0; 3]; 2]; model.m0.len()];
    let m = &model.m0;
    for z in 0..model.nz {
        let start = z * model.nx;
        let first = if z == 0 {
            let axis = (0..3)
                .min_by(|&a, &b| m[start][a].abs().total_cmp(&m[start][b].abs()))
                .unwrap();
            let mut e = [0.0; 3];
            e[axis] = 1.0;
            let d = dot(e, m[start]);
            normalize([
                e[0] - d * m[start][0],
                e[1] - d * m[start][1],
                e[2] - d * m[start][2],
            ])?
        } else {
            transport(result[start - model.nx][0], m[start - model.nx], m[start])?
        };
        result[start] = [first, cross(m[start], first)];
        for x in 1..model.nx {
            let i = start + x;
            let e = transport(result[i - 1][0], m[i - 1], m[i])?;
            result[i] = [e, cross(m[i], e)];
        }
        let end = start + model.nx - 1;
        let wrapped = transport(result[end][0], m[end], m[start])?;
        let angle = dot(wrapped, result[start][1]).atan2(dot(wrapped, result[start][0]));
        for x in 1..model.nx {
            let i = start + x;
            let theta = -angle * x as f64 / model.nx as f64;
            let (s, c) = theta.sin_cos();
            let [a, b] = result[i];
            let e = [
                c * a[0] + s * b[0],
                c * a[1] + s * b[1],
                c * a[2] + s * b[2],
            ];
            result[i] = [e, cross(m[i], e)];
        }
    }
    Ok(result)
}

struct Stiffness<'a> {
    model: &'a Model,
    field: &'a FieldPlan,
    frames: Vec<Frame>,
    parallel: Vec<f64>,
    sqrt_ms: Vec<f64>,
}

impl Stiffness<'_> {
    fn apply(&self, tangent: &[Tangent]) -> Result<Vec<Tangent>, String> {
        let mut delta = vec![[ZERO; 3]; tangent.len()];
        for i in 0..tangent.len() {
            for a in 0..3 {
                delta[i][a] = (tangent[i][0] * self.frames[i][0][a]
                    + tangent[i][1] * self.frames[i][1][a])
                    / self.sqrt_ms[i];
            }
        }
        let dh = self
            .field
            .apply(self.model, &delta, Some(&self.model.m0), false)?;
        let mut output = vec![[ZERO; 2]; tangent.len()];
        for i in 0..tangent.len() {
            for axis in 0..2 {
                let projected = (0..3)
                    .map(|a| dh[i][a] * self.frames[i][axis][a])
                    .sum::<C>();
                output[i][axis] = tangent[i][axis] * self.parallel[i] - projected * self.sqrt_ms[i];
            }
        }
        Ok(output)
    }

    fn envelope(&self, tangent: &[Tangent]) -> Result<Vec<[C; 3]>, String> {
        let mut result = vec![[ZERO; 3]; tangent.len()];
        let mut norm = 0.0;
        for i in 0..tangent.len() {
            for a in 0..3 {
                result[i][a] = (tangent[i][0] * self.frames[i][0][a]
                    + tangent[i][1] * self.frames[i][1][a])
                    / self.sqrt_ms[i];
                norm += result[i][a].norm_sqr();
            }
        }
        if !norm.is_finite() || norm <= 0.0 {
            return Err("BDMM mode has invalid norm".into());
        }
        let norm = norm.sqrt();
        for v in result.iter_mut().flatten() {
            *v /= norm;
        }
        Ok(result)
    }
}

fn hermitianize(matrix: &mut DMatrix<C>) -> Result<f64, String> {
    let n = matrix.nrows();
    let scale = matrix.iter().map(|v| v.norm()).fold(0.0_f64, f64::max);
    if !scale.is_finite() {
        return Err("BDMM nonfinite stiffness".into());
    }
    let tolerance = 2048.0 * f64::EPSILON * n as f64 * scale.max(f64::MIN_POSITIVE);
    for i in 0..n {
        for j in i..n {
            if (matrix[(i, j)] - matrix[(j, i)].conj()).norm() > tolerance {
                return Err(format!("BDMM stiffness is not Hermitian at ({i},{j})"));
            }
            let avg = (matrix[(i, j)] + matrix[(j, i)].conj()) * 0.5;
            matrix[(i, j)] = avg;
            matrix[(j, i)] = avg.conj();
        }
    }
    Ok(scale)
}

fn rotate_rows(matrix: &DMatrix<C>) -> DMatrix<C> {
    let mut result = DMatrix::zeros(matrix.nrows(), matrix.ncols());
    for i in (0..matrix.nrows()).step_by(2) {
        for j in 0..matrix.ncols() {
            result[(i, j)] = -matrix[(i + 1, j)];
            result[(i + 1, j)] = matrix[(i, j)];
        }
    }
    result
}

fn rotate_vector(v: &DVector<C>) -> DVector<C> {
    let mut result = DVector::zeros(v.len());
    for i in (0..v.len()).step_by(2) {
        result[i] = -v[i + 1];
        result[i + 1] = v[i];
    }
    result
}

fn norm(v: &DVector<C>) -> f64 {
    v.iter().map(|x| x.norm_sqr()).sum::<f64>().sqrt()
}

fn hermitian_modes(matrix: &DMatrix<C>, name: &str) -> Result<SymmetricEigen<C, Dyn>, String> {
    let dim = matrix.nrows();
    let mut eig = SymmetricEigen::try_new(matrix.clone(), 8.0 * f64::EPSILON, (64 * dim).max(256))
        .ok_or_else(|| format!("BDMM {name} eigensolver did not converge"))?;
    // Close eigenvalues can be returned in the opposite order to their
    // vectors. Pair each column by its Rayleigh quotient before thresholding,
    // sorting or truncating, including when a pair straddles the mode limit.
    let images = matrix * &eig.eigenvectors;
    for j in 0..dim {
        let v = eig.eigenvectors.column(j);
        let value = v.dotc(&images.column(j)).re / v.norm_squared();
        if !value.is_finite() {
            return Err(format!("BDMM nonfinite {name} eigenpair"));
        }
        eig.eigenvalues[j] = value;
    }
    Ok(eig)
}

pub(super) fn solve(
    model: &Model,
    field: &FieldPlan,
    h0: &[[f64; 3]],
    harmonics: Option<usize>,
    thickness_modes: Option<usize>,
    count: Option<usize>,
) -> Result<Vec<Mode>, String> {
    let basis = Basis::new(model, harmonics, thickness_modes)?;
    let dim = basis.dimension();
    let stiffness = Stiffness {
        model,
        field,
        frames: frames(model)?,
        parallel: model.m0.iter().zip(h0).map(|(m, h)| dot(*m, *h)).collect(),
        sqrt_ms: model.cells.iter().map(|c| c.ms.sqrt()).collect(),
    };
    let mut k = DMatrix::<C>::zeros(dim, dim);
    for column in 0..dim {
        let mut unit = DVector::zeros(dim);
        unit[column] = C::new(1.0, 0.0);
        let full = basis.expand(&unit);
        let image = stiffness.apply(&full)?;
        let projected = basis.compress(&image);
        k.set_column(column, &projected);
    }
    let scale = hermitianize(&mut k)?;
    // The tolerance tracks floating-point matrix error. Negative curvature
    // below this bound is unstable, while the numerical kernel is retained.
    let tol = 256.0 * f64::EPSILON * dim as f64 * scale.max(f64::MIN_POSITIVE);
    let mut nulls = Vec::<DVector<C>>::new();
    // Pivots of K need not expose a soft eigenvector distributed across
    // several cells. Certify K > tol I, then factor the unshifted operator.
    let positive_factor = |matrix: DMatrix<C>| {
        Cholesky::new(matrix).map(|c| c.l()).filter(|l| {
            (0..dim).all(|i| {
                let pivot = l[(i, i)];
                pivot.re.is_finite()
                    && pivot.re > 0.0
                    && pivot.im.abs() <= 64.0 * f64::EPSILON * pivot.re
            })
        })
    };
    let mut shifted = k.clone();
    for i in 0..dim {
        shifted[(i, i)].re -= tol;
    }
    let lower = positive_factor(shifted).and_then(|_| positive_factor(k.clone()));
    let factor = if let Some(l) = lower {
        l
    } else {
        let eig = hermitian_modes(&k, "stiffness")?;
        if eig.eigenvalues.iter().any(|v| *v < -tol) {
            let min = eig
                .eigenvalues
                .iter()
                .copied()
                .fold(f64::INFINITY, f64::min);
            return Err(format!(
                "BDMM unstable equilibrium, minimum stiffness {min:e} A/m"
            ));
        }
        let mut l = eig.eigenvectors.clone();
        for j in 0..dim {
            let value = eig.eigenvalues[j];
            if value <= tol {
                nulls.push(eig.eigenvectors.column(j).into_owned());
                l.set_column(j, &DVector::zeros(dim));
            } else {
                let root = value.sqrt();
                for i in 0..dim {
                    l[(i, j)] *= root;
                }
            }
        }
        l
    };
    // K = L L^H, including its semidefinite factorization. The reduced
    // frequency operator is Hermitian: S = -i gamma L^H J L.
    let rotated = rotate_rows(&factor);
    let mut s = factor.adjoint() * rotated * C::new(0.0, -model.gamma0);
    hermitianize(&mut s)?;
    let eig = hermitian_modes(&s, "frequency")?;
    let frequency_tol = model.gamma0 * tol;
    let mut modes = Vec::new();
    let limit = count.unwrap_or(usize::MAX);
    for x in nulls.into_iter().take(limit) {
        modes.push(make_mode(
            model, &basis, &stiffness, &k, x, 0.0, scale, true,
        )?);
    }
    let mut indices = (0..dim)
        .filter(|&j| eig.eigenvalues[j] > frequency_tol)
        .collect::<Vec<_>>();
    indices.sort_by(|&a, &b| eig.eigenvalues[a].total_cmp(&eig.eigenvalues[b]));
    indices.truncate(limit.saturating_sub(modes.len()));
    for index in indices {
        let omega = eig.eigenvalues[index];
        // x = J L y is an original-pencil eigenvector for nonzero omega.
        // Its arbitrary complex scale is removed in make_mode.
        let y = eig.eigenvectors.column(index).into_owned();
        let x = rotate_vector(&(&factor * y));
        modes.push(make_mode(
            model, &basis, &stiffness, &k, x, omega, scale, false,
        )?);
    }
    Ok(modes)
}

#[allow(clippy::too_many_arguments)]
fn make_mode(
    model: &Model,
    basis: &Basis,
    stiffness: &Stiffness<'_>,
    k: &DMatrix<C>,
    mut x: DVector<C>,
    omega: f64,
    scale: f64,
    zero: bool,
) -> Result<Mode, String> {
    let length = norm(&x);
    if !length.is_finite() || length <= 0.0 || !omega.is_finite() {
        return Err("BDMM invalid eigenvector or frequency".into());
    }
    x /= C::new(length, 0.0);
    let eigenvalue = C::new(0.0, omega);
    let denom = (model.gamma0 * scale)
        .max(omega.abs())
        .max(f64::MIN_POSITIVE);
    let projected_residual =
        norm(&(rotate_vector(&(k * &x)) * C::new(model.gamma0, 0.0) - &x * eigenvalue)) / denom;
    if !projected_residual.is_finite() || projected_residual > 1.0e-7 {
        return Err(format!(
            "BDMM projected pencil residual {projected_residual:e} is too large"
        ));
    }
    let full = basis.expand(&x);
    let kx = stiffness.apply(&full)?;
    let mut residual_sq = 0.0;
    for (u, ku) in full.iter().zip(&kx) {
        residual_sq += (-ku[1] * model.gamma0 - eigenvalue * u[0]).norm_sqr();
        residual_sq += (ku[0] * model.gamma0 - eigenvalue * u[1]).norm_sqr();
    }
    let residual = residual_sq.sqrt() / denom;
    if !residual.is_finite() {
        return Err("BDMM nonfinite original-pencil residual".into());
    }
    Ok(Mode {
        omega,
        residual,
        projected_residual,
        zero,
        envelope: stiffness.envelope(&full)?,
    })
}
