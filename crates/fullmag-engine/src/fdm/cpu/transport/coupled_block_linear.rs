use crate::fdm::shared::types::{EngineError, Result};

pub(crate) type Vector3 = [f64; 3];
pub(crate) type Matrix3 = [[f64; 3]; 3];
pub(crate) type Block4 = [[f64; 4]; 4];

#[derive(Debug, Clone, PartialEq)]
pub(super) struct LocalInverseBlock {
    pub inverse_charge: f64,
    pub inverse_spin: Matrix3,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct BlockDiagonalPreconditioner {
    pub blocks: Vec<LocalInverseBlock>,
}

impl BlockDiagonalPreconditioner {
    pub fn apply(&self, values: &[f64]) -> Vec<f64> {
        let mut result = vec![0.0; values.len()];
        self.apply_into(values, &mut result);
        result
    }

    pub fn apply_into(&self, values: &[f64], out: &mut [f64]) {
        debug_assert_eq!(values.len(), out.len());
        for (cell, block) in self.blocks.iter().enumerate() {
            out[4 * cell] = block.inverse_charge * values[4 * cell];
            let spin = [
                values[4 * cell + 1],
                values[4 * cell + 2],
                values[4 * cell + 3],
            ];
            let solved = matrix_vector(block.inverse_spin, spin);
            out[4 * cell + 1..4 * cell + 4].copy_from_slice(&solved);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct BlockLineScratch {
    rhs: Vec<[f64; 4]>,
    solution: Vec<[f64; 4]>,
}

impl BlockLineScratch {
    pub fn with_capacity(max_line_len: usize) -> Self {
        Self {
            rhs: vec![[0.0; 4]; max_line_len],
            solution: vec![[0.0; 4]; max_line_len],
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BlockLineSystem {
    pub indices: Vec<usize>,
    pub diagonal: Vec<Block4>,
    pub lower: Vec<Block4>,
    pub upper: Vec<Block4>,
}

#[derive(Debug, Clone, PartialEq)]
struct FactoredBlockLine {
    indices: Vec<usize>,
    diagonal_inverse: Vec<Block4>,
    lower_multiplier: Vec<Block4>,
    upper: Vec<Block4>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BlockLinePreconditioner {
    lines: Vec<FactoredBlockLine>,
}

impl BlockLinePreconditioner {
    pub fn new(systems: Vec<BlockLineSystem>) -> Result<Self> {
        let mut lines = Vec::with_capacity(systems.len());
        for system in systems {
            let length = system.indices.len();
            if length == 0 || system.diagonal.len() != length {
                return Err(EngineError::new(
                    "M2 line preconditioner has an invalid diagonal layout",
                ));
            }
            if system.lower.len() + 1 != length || system.upper.len() + 1 != length {
                return Err(EngineError::new(
                    "M2 line preconditioner has an invalid off-diagonal layout",
                ));
            }
            let mut diagonal_inverse = Vec::with_capacity(length);
            let mut lower_multiplier = Vec::with_capacity(length.saturating_sub(1));
            let first_inverse = inverse4(system.diagonal[0]).ok_or_else(|| {
                EngineError::new("M2 line preconditioner has a singular first block")
            })?;
            diagonal_inverse.push(first_inverse);
            for index in 1..length {
                let multiplier = multiply4(system.lower[index - 1], diagonal_inverse[index - 1]);
                let schur = subtract4(
                    system.diagonal[index],
                    multiply4(multiplier, system.upper[index - 1]),
                );
                let inverse = inverse4(schur).ok_or_else(|| {
                    EngineError::new("M2 line preconditioner has a singular Schur block")
                })?;
                lower_multiplier.push(multiplier);
                diagonal_inverse.push(inverse);
            }
            lines.push(FactoredBlockLine {
                indices: system.indices,
                diagonal_inverse,
                lower_multiplier,
                upper: system.upper,
            });
        }
        Ok(Self { lines })
    }

    pub fn max_line_len(&self) -> usize {
        self.lines
            .iter()
            .map(|line| line.indices.len())
            .max()
            .unwrap_or(0)
    }

    pub fn apply(&self, values: &[f64]) -> Vec<f64> {
        let mut result = vec![0.0; values.len()];
        let mut scratch = BlockLineScratch::with_capacity(self.max_line_len());
        self.apply_into(values, &mut result, &mut scratch);
        result
    }

    pub fn apply_into(&self, values: &[f64], out: &mut [f64], scratch: &mut BlockLineScratch) {
        debug_assert_eq!(values.len(), out.len());
        out.fill(0.0);
        for line in &self.lines {
            let length = line.indices.len();
            if scratch.rhs.len() < length {
                scratch.rhs.resize(length, [0.0; 4]);
            }
            if scratch.solution.len() < length {
                scratch.solution.resize(length, [0.0; 4]);
            }
            let right_hand_side = &mut scratch.rhs[..length];
            let solution = &mut scratch.solution[..length];
            for (index, &cell) in line.indices.iter().enumerate() {
                right_hand_side[index] = read_block4(values, cell);
            }
            for index in 1..length {
                let correction =
                    multiply_vector4(line.lower_multiplier[index - 1], right_hand_side[index - 1]);
                right_hand_side[index] = subtract_vector4(right_hand_side[index], correction);
            }
            solution[length - 1] = multiply_vector4(
                line.diagonal_inverse[length - 1],
                right_hand_side[length - 1],
            );
            for index in (0..length.saturating_sub(1)).rev() {
                let coupling = multiply_vector4(line.upper[index], solution[index + 1]);
                solution[index] = multiply_vector4(
                    line.diagonal_inverse[index],
                    subtract_vector4(right_hand_side[index], coupling),
                );
            }
            for (index, &cell) in line.indices.iter().enumerate() {
                write_block4(out, cell, solution[index]);
            }
        }
    }
}

pub(super) fn identity3() -> Matrix3 {
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
}

pub(super) fn scale_matrix(mut matrix: Matrix3, factor: f64) -> Matrix3 {
    for row in &mut matrix {
        for value in row {
            *value *= factor;
        }
    }
    matrix
}

pub(super) fn add_scaled_matrix(target: &mut Matrix3, source: Matrix3, factor: f64) {
    for row in 0..3 {
        for column in 0..3 {
            target[row][column] += factor * source[row][column];
        }
    }
}

pub(super) fn cross_right_matrix(m: Vector3) -> Matrix3 {
    [[0.0, m[2], -m[1]], [-m[2], 0.0, m[0]], [m[1], -m[0], 0.0]]
}

pub(super) fn transverse_projector(m: Vector3) -> Matrix3 {
    let mut result = identity3();
    for row in 0..3 {
        for column in 0..3 {
            result[row][column] -= m[row] * m[column];
        }
    }
    result
}

pub(super) fn inverse3(matrix: Matrix3) -> Option<Matrix3> {
    let determinant = matrix[0][0] * (matrix[1][1] * matrix[2][2] - matrix[1][2] * matrix[2][1])
        - matrix[0][1] * (matrix[1][0] * matrix[2][2] - matrix[1][2] * matrix[2][0])
        + matrix[0][2] * (matrix[1][0] * matrix[2][1] - matrix[1][1] * matrix[2][0]);
    if !determinant.is_finite() || determinant.abs() <= 1.0e-300 {
        return None;
    }
    let inverse_determinant = 1.0 / determinant;
    Some([
        [
            (matrix[1][1] * matrix[2][2] - matrix[1][2] * matrix[2][1]) * inverse_determinant,
            (matrix[0][2] * matrix[2][1] - matrix[0][1] * matrix[2][2]) * inverse_determinant,
            (matrix[0][1] * matrix[1][2] - matrix[0][2] * matrix[1][1]) * inverse_determinant,
        ],
        [
            (matrix[1][2] * matrix[2][0] - matrix[1][0] * matrix[2][2]) * inverse_determinant,
            (matrix[0][0] * matrix[2][2] - matrix[0][2] * matrix[2][0]) * inverse_determinant,
            (matrix[0][2] * matrix[1][0] - matrix[0][0] * matrix[1][2]) * inverse_determinant,
        ],
        [
            (matrix[1][0] * matrix[2][1] - matrix[1][1] * matrix[2][0]) * inverse_determinant,
            (matrix[0][1] * matrix[2][0] - matrix[0][0] * matrix[2][1]) * inverse_determinant,
            (matrix[0][0] * matrix[1][1] - matrix[0][1] * matrix[1][0]) * inverse_determinant,
        ],
    ])
}

pub(crate) fn inverse4(matrix: Block4) -> Option<Block4> {
    let mut augmented = [[0.0; 8]; 4];
    for row in 0..4 {
        augmented[row][..4].copy_from_slice(&matrix[row]);
        augmented[row][4 + row] = 1.0;
    }
    for column in 0..4 {
        let pivot = (column..4).max_by(|&left, &right| {
            augmented[left][column]
                .abs()
                .total_cmp(&augmented[right][column].abs())
        })?;
        if augmented[pivot][column].abs() <= 1.0e-300 {
            return None;
        }
        augmented.swap(column, pivot);
        let pivot_value = augmented[column][column];
        for value in &mut augmented[column] {
            *value /= pivot_value;
        }
        for row in 0..4 {
            if row == column {
                continue;
            }
            let factor = augmented[row][column];
            for entry in 0..8 {
                augmented[row][entry] -= factor * augmented[column][entry];
            }
        }
    }
    let mut inverse = [[0.0; 4]; 4];
    for row in 0..4 {
        inverse[row].copy_from_slice(&augmented[row][4..]);
    }
    Some(inverse)
}

pub(crate) fn multiply4(left: Block4, right: Block4) -> Block4 {
    let mut result = [[0.0; 4]; 4];
    for row in 0..4 {
        for column in 0..4 {
            result[row][column] = (0..4)
                .map(|index| left[row][index] * right[index][column])
                .sum();
        }
    }
    result
}

fn subtract4(left: Block4, right: Block4) -> Block4 {
    let mut result = [[0.0; 4]; 4];
    for row in 0..4 {
        for column in 0..4 {
            result[row][column] = left[row][column] - right[row][column];
        }
    }
    result
}

fn multiply_vector4(matrix: Block4, vector: [f64; 4]) -> [f64; 4] {
    let mut result = [0.0; 4];
    for row in 0..4 {
        result[row] = (0..4)
            .map(|column| matrix[row][column] * vector[column])
            .sum();
    }
    result
}

fn subtract_vector4(left: [f64; 4], right: [f64; 4]) -> [f64; 4] {
    [
        left[0] - right[0],
        left[1] - right[1],
        left[2] - right[2],
        left[3] - right[3],
    ]
}

fn read_block4(values: &[f64], cell: usize) -> [f64; 4] {
    [
        values[4 * cell],
        values[4 * cell + 1],
        values[4 * cell + 2],
        values[4 * cell + 3],
    ]
}

fn write_block4(values: &mut [f64], cell: usize, block: [f64; 4]) {
    values[4 * cell..4 * cell + 4].copy_from_slice(&block);
}

pub(super) fn relative_vector_update(new: &[Vector3], old: &[Vector3]) -> f64 {
    let delta = new
        .iter()
        .zip(old)
        .flat_map(|(a, b)| (0..3).map(move |component| (a[component] - b[component]).powi(2)))
        .sum::<f64>()
        .sqrt();
    let value = new
        .iter()
        .flatten()
        .map(|entry| entry * entry)
        .sum::<f64>()
        .sqrt();
    delta / value.max(1.0e-30)
}

pub(super) fn relative_spin_state_update(new: &[f64], old: &[f64], count: usize) -> f64 {
    let mut delta = 0.0;
    let mut value = 0.0;
    for cell in 0..count {
        for component in 1..4 {
            delta += (new[4 * cell + component] - old[4 * cell + component]).powi(2);
            value += new[4 * cell + component].powi(2);
        }
    }
    delta.sqrt() / value.sqrt().max(1.0e-30)
}

#[derive(Debug, Clone, Default)]
pub(crate) struct GmresWorkspace {
    residual: Vec<f64>,
    applied: Vec<f64>,
    basis: Vec<f64>,
    hessenberg: Vec<f64>,
    cosine: Vec<f64>,
    sine: Vec<f64>,
    rotated_rhs: Vec<f64>,
    coefficients: Vec<f64>,
}

impl GmresWorkspace {
    pub fn new() -> Self {
        Self::default()
    }

    fn ensure(&mut self, n: usize, dimension: usize) {
        if self.residual.len() != n {
            self.residual.resize(n, 0.0);
        }
        if self.applied.len() != n {
            self.applied.resize(n, 0.0);
        }
        let basis_len = (dimension + 1) * n;
        if self.basis.len() < basis_len {
            self.basis.resize(basis_len, 0.0);
        }
        let hessenberg_len = (dimension + 1) * dimension;
        if self.hessenberg.len() < hessenberg_len {
            self.hessenberg.resize(hessenberg_len, 0.0);
        }
        if self.cosine.len() < dimension {
            self.cosine.resize(dimension, 0.0);
        }
        if self.sine.len() < dimension {
            self.sine.resize(dimension, 0.0);
        }
        if self.rotated_rhs.len() < dimension + 1 {
            self.rotated_rhs.resize(dimension + 1, 0.0);
        }
        if self.coefficients.len() < dimension {
            self.coefficients.resize(dimension, 0.0);
        }
    }
}

pub(crate) fn restarted_gmres_into<F>(
    rhs: &[f64],
    restart: usize,
    max_iterations: usize,
    tolerance: f64,
    solution: &mut [f64],
    workspace: &mut GmresWorkspace,
    mut apply: F,
) -> Result<usize>
where
    F: FnMut(&[f64], &mut [f64]) -> Result<()>,
{
    let n = rhs.len();
    debug_assert_eq!(solution.len(), n);
    let mut iterations = 0;
    let mut effective_restart = restart;
    let mut previous_cycle_residual = None;
    let mut cold_zero = solution.iter().all(|&value| value == 0.0);
    if workspace.residual.len() != n {
        workspace.residual.resize(n, 0.0);
    }
    if workspace.applied.len() != n {
        workspace.applied.resize(n, 0.0);
    }
    loop {
        if cold_zero {
            workspace.residual.copy_from_slice(rhs);
            cold_zero = false;
        } else {
            apply(solution, &mut workspace.applied)?;
            for index in 0..n {
                workspace.residual[index] = rhs[index] - workspace.applied[index];
            }
        }
        let beta = norm(&workspace.residual);
        if beta <= tolerance {
            return Ok(iterations);
        }
        if iterations >= max_iterations {
            return Err(EngineError::new(format!(
                "M2 block GMRES did not converge in {iterations} iterations (residual {beta:.6e}, tolerance {tolerance:.6e})"
            )));
        }
        if previous_cycle_residual.is_some() && beta > 100.0 * tolerance {
            // A short restarted basis can stagnate on the long-wavelength modes
            // of the coupled charge/spin diffusion operator.  Grow the basis
            // while the residual is still materially above the requested
            // tolerance; this preserves the authored restart as the low-memory
            // starting point while remaining robust for refined meshes and
            // strong reciprocal SHE coupling.
            effective_restart = effective_restart
                .saturating_mul(2)
                .min(max_iterations - iterations)
                .max(1);
        }
        previous_cycle_residual = Some(beta);
        let dimension = effective_restart.min(max_iterations - iterations);
        workspace.ensure(n, dimension);
        let stride = dimension + 1;
        workspace.hessenberg[..dimension * stride].fill(0.0);
        workspace.rotated_rhs[..stride].fill(0.0);
        workspace.rotated_rhs[0] = beta;
        let inverse_beta = 1.0 / beta;
        for index in 0..n {
            workspace.basis[index] = workspace.residual[index] * inverse_beta;
        }
        let mut used = 0;
        for column in 0..dimension {
            let col_start = column * n;
            apply(
                &workspace.basis[col_start..col_start + n],
                &mut workspace.applied,
            )?;
            let hess_col = column * stride;
            for row in 0..=column {
                let row_slice = &workspace.basis[row * n..(row + 1) * n];
                let projection = dot_slice(&workspace.applied, row_slice);
                workspace.hessenberg[hess_col + row] = projection;
                for index in 0..n {
                    workspace.applied[index] -= projection * row_slice[index];
                }
            }
            for row in 0..=column {
                let row_slice = &workspace.basis[row * n..(row + 1) * n];
                let correction = dot_slice(&workspace.applied, row_slice);
                workspace.hessenberg[hess_col + row] += correction;
                for index in 0..n {
                    workspace.applied[index] -= correction * row_slice[index];
                }
            }
            let next_norm = norm(&workspace.applied);
            workspace.hessenberg[hess_col + column + 1] = next_norm;
            let next_start = (column + 1) * n;
            if next_norm > 1.0e-30 {
                let inverse_norm = 1.0 / next_norm;
                for index in 0..n {
                    workspace.basis[next_start + index] = workspace.applied[index] * inverse_norm;
                }
            } else {
                workspace.basis[next_start..next_start + n].fill(0.0);
            }
            for row in 0..column {
                let upper = workspace.cosine[row] * workspace.hessenberg[hess_col + row]
                    + workspace.sine[row] * workspace.hessenberg[hess_col + row + 1];
                workspace.hessenberg[hess_col + row + 1] =
                    -workspace.sine[row] * workspace.hessenberg[hess_col + row]
                        + workspace.cosine[row] * workspace.hessenberg[hess_col + row + 1];
                workspace.hessenberg[hess_col + row] = upper;
            }
            let diagonal = workspace.hessenberg[hess_col + column];
            let subdiagonal = workspace.hessenberg[hess_col + column + 1];
            let denominator = diagonal.hypot(subdiagonal);
            if denominator <= 1.0e-300 {
                return Err(EngineError::new("M2 block GMRES Arnoldi breakdown"));
            }
            workspace.cosine[column] = diagonal / denominator;
            workspace.sine[column] = subdiagonal / denominator;
            workspace.hessenberg[hess_col + column] = denominator;
            workspace.hessenberg[hess_col + column + 1] = 0.0;
            workspace.rotated_rhs[column + 1] =
                -workspace.sine[column] * workspace.rotated_rhs[column];
            workspace.rotated_rhs[column] *= workspace.cosine[column];
            used = column + 1;
            iterations += 1;
            if workspace.rotated_rhs[column + 1].abs() <= tolerance
                || iterations >= max_iterations
            {
                break;
            }
        }
        for row in (0..used).rev() {
            let mut tail = 0.0;
            for column in (row + 1)..used {
                tail += workspace.hessenberg[column * stride + row] * workspace.coefficients[column];
            }
            workspace.coefficients[row] =
                (workspace.rotated_rhs[row] - tail) / workspace.hessenberg[row * stride + row];
        }
        for column in 0..used {
            let coeff = workspace.coefficients[column];
            let col_slice = &workspace.basis[column * n..(column + 1) * n];
            for index in 0..n {
                solution[index] += coeff * col_slice[index];
            }
        }
    }
}

#[allow(dead_code)]
pub(super) fn restarted_gmres<F>(
    rhs: &[f64],
    restart: usize,
    max_iterations: usize,
    tolerance: f64,
    apply: F,
) -> Result<(Vec<f64>, usize)>
where
    F: Fn(&[f64]) -> Result<Vec<f64>>,
{
    let mut solution = vec![0.0; rhs.len()];
    let mut workspace = GmresWorkspace::new();
    let iterations = restarted_gmres_into(
        rhs,
        restart,
        max_iterations,
        tolerance,
        &mut solution,
        &mut workspace,
        |input, out| {
            let result = apply(input)?;
            out.copy_from_slice(&result);
            Ok(())
        },
    )?;
    Ok((solution, iterations))
}

pub(crate) fn norm(values: &[f64]) -> f64 {
    values.iter().map(|value| value * value).sum::<f64>().sqrt()
}

fn matrix_vector(matrix: Matrix3, vector: Vector3) -> Vector3 {
    [
        dot3(matrix[0], vector),
        dot3(matrix[1], vector),
        dot3(matrix[2], vector),
    ]
}

fn dot3(left: Vector3, right: Vector3) -> f64 {
    left[0] * right[0] + left[1] * right[1] + left[2] * right[2]
}

fn dot_slice(left: &[f64], right: &[f64]) -> f64 {
    left.iter().zip(right).map(|(a, b)| a * b).sum()
}

#[cfg(test)]
mod tests {
    use super::{
        norm, restarted_gmres, restarted_gmres_into, BlockLinePreconditioner, BlockLineScratch,
        BlockLineSystem, GmresWorkspace,
    };

    #[test]
    fn gmres_grows_restart_after_a_krylov_plateau() {
        let diagonal: Vec<f64> = (0..24).map(|index| 10.0_f64.powi(index / 3)).collect();
        let rhs = vec![1.0; diagonal.len()];
        let (solution, iterations) = restarted_gmres(&rhs, 2, 64, 1.0e-12, |value| {
            Ok(value
                .iter()
                .zip(&diagonal)
                .map(|(entry, diagonal)| entry * diagonal)
                .collect())
        })
        .expect("adaptive restarted GMRES should solve the diagonal system");
        let residual: Vec<f64> = rhs
            .iter()
            .zip(&solution)
            .zip(&diagonal)
            .map(|((right, value), diagonal)| right - value * diagonal)
            .collect();
        assert!(norm(&residual) <= 1.0e-12);
        assert!(iterations <= 64);
    }

    #[test]
    fn block_line_preconditioner_solves_a_nonsymmetric_two_cell_system() {
        let mut diagonal = [[0.0; 4]; 4];
        for index in 0..4 {
            diagonal[index][index] = 4.0;
        }
        let mut coupling = [[0.0; 4]; 4];
        for index in 0..4 {
            coupling[index][index] = -1.0;
        }
        let preconditioner = BlockLinePreconditioner::new(vec![BlockLineSystem {
            indices: vec![0, 1],
            diagonal: vec![diagonal, diagonal],
            lower: vec![coupling],
            upper: vec![coupling],
        }])
        .expect("two-cell block line must factor");
        let result = preconditioner.apply(&[1.0; 8]);
        for value in result {
            assert!((value - 1.0 / 3.0).abs() < 1.0e-12);
        }
    }

    #[test]
    fn block_line_apply_into_and_gmres_workspace_reuse_match_reference() {
        let mut diagonal = [[0.0; 4]; 4];
        for index in 0..4 {
            diagonal[index][index] = 5.0;
        }
        diagonal[0][1] = 0.25;
        diagonal[1][2] = -0.3;
        let mut lower = [[0.0; 4]; 4];
        let mut upper = [[0.0; 4]; 4];
        for index in 0..4 {
            lower[index][index] = -1.0;
            upper[index][index] = -0.8;
        }
        let preconditioner = BlockLinePreconditioner::new(vec![
            BlockLineSystem {
                indices: vec![0, 1],
                diagonal: vec![diagonal, diagonal],
                lower: vec![lower],
                upper: vec![upper],
            },
            BlockLineSystem {
                indices: vec![2, 3],
                diagonal: vec![diagonal, diagonal],
                lower: vec![lower],
                upper: vec![upper],
            },
        ])
        .expect("two-line block preconditioner must factor");
        let rhs: Vec<f64> = (0..16).map(|index| (index as f64 + 1.0) * 0.25).collect();
        let reference = preconditioner.apply(&rhs);
        let mut scratch = BlockLineScratch::with_capacity(preconditioner.max_line_len());
        let rhs_ptr = scratch.rhs.as_ptr();
        let sol_ptr = scratch.solution.as_ptr();
        let mut out = vec![0.0; 16];
        preconditioner.apply_into(&rhs, &mut out, &mut scratch);
        preconditioner.apply_into(&rhs, &mut out, &mut scratch);
        assert_eq!(out, reference);
        assert_eq!(scratch.rhs.as_ptr(), rhs_ptr);
        assert_eq!(scratch.solution.as_ptr(), sol_ptr);

        let mut workspace = GmresWorkspace::new();
        let mut sol1 = vec![0.0; 16];
        let apply = |input: &[f64], output: &mut [f64]| {
            for index in 0..input.len() {
                output[index] = (2.0 + 0.5 * (index % 4) as f64) * input[index]
                    - if index > 0 { 0.2 * input[index - 1] } else { 0.0 }
                    + if index + 1 < input.len() {
                        0.15 * input[index + 1]
                    } else {
                        0.0
                    };
            }
            Ok(())
        };
        let iters1 =
            restarted_gmres_into(&rhs, 8, 64, 1.0e-12, &mut sol1, &mut workspace, apply).unwrap();
        assert!(iters1 > 0);
        let basis_ptr = workspace.basis.as_ptr();
        let basis_cap = workspace.basis.capacity();

        let rhs2: Vec<f64> = rhs.iter().map(|v| 2.0 * v).collect();
        let mut sol2 = vec![0.0; 16];
        let iters2 =
            restarted_gmres_into(&rhs2, 8, 64, 1.0e-12, &mut sol2, &mut workspace, apply).unwrap();
        assert_eq!(iters2, iters1);
        assert_eq!(workspace.basis.as_ptr(), basis_ptr);
        assert_eq!(workspace.basis.capacity(), basis_cap);
        for (a, b) in sol1.iter().zip(&sol2) {
            assert!((2.0 * a - b).abs() <= 1.0e-11);
        }

        let warm_iters =
            restarted_gmres_into(&rhs, 8, 64, 1.0e-12, &mut sol1, &mut workspace, apply).unwrap();
        assert_eq!(warm_iters, 0);
    }
}
