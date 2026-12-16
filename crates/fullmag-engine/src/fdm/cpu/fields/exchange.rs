//! Exchange-field realization for the FDM CPU reference lane.

use super::{
    scale, sub, ExchangeLlgProblem, Vector3, VectorFieldSoA, MU0,
};
use crate::fdm::cpu::soa_par::soa_for_each_row_mut;
use crate::fdm::shared::types::{neighbor_index, AxisBoundary};

#[cfg(feature = "parallel")]
use rayon::prelude::*;

impl ExchangeLlgProblem {
    // ===================================================================
    // Individual field terms (allocating)
    // ===================================================================

    pub(crate) fn cell_exchange_field(
        &self,
        flat_index: usize,
        magnetization: &[Vector3],
        px: bool,
        py: bool,
        pz: bool,
        dx2: f64,
        dy2: f64,
        dz2: f64,
    ) -> Vector3 {
        if !self.is_active(flat_index) {
            return [0.0, 0.0, 0.0];
        }
        let ms_i = self.ms_at(flat_index);
        if ms_i <= 0.0 {
            return [0.0, 0.0, 0.0];
        }
        if self.vdw_exchange.is_some() {
            return self.cell_vdw_exchange_field(flat_index, magnetization, [px, py, pz], ms_i);
        }
        let grid = self.grid;
        let x = flat_index % grid.nx;
        let y = (flat_index / grid.nx) % grid.ny;
        let z = flat_index / (grid.nx * grid.ny);
        let center = magnetization[flat_index];
        if let Some(faces) = self.exchange_faces.as_deref() {
            return self.cell_exchange_field_from_faces(
                faces,
                flat_index,
                magnetization,
                [x, y, z],
                [px, py, pz],
                [dx2, dy2, dz2],
                ms_i,
            );
        }
        let ai = self.a_at(flat_index);

        let sample_neighbor_contrib = |nx: usize, ny: usize, nz: usize, dist2: f64| -> Vector3 {
            let neighbor_index = grid.index(nx, ny, nz);
            if self.is_active(neighbor_index) {
                let aj = self.a_at(neighbor_index);
                let aij = if ai == 0.0 || aj == 0.0 {
                    0.0
                } else {
                    2.0 * ai * aj / (ai + aj)
                };
                let coeff = 2.0 * aij / (MU0 * ms_i * dist2);
                scale(sub(magnetization[neighbor_index], center), coeff)
            } else {
                [0.0, 0.0, 0.0]
            }
        };

        let x_minus_idx = neighbor_index(x, grid.nx, -1, px);
        let x_plus_idx = neighbor_index(x, grid.nx, 1, px);
        let y_minus_idx = neighbor_index(y, grid.ny, -1, py);
        let y_plus_idx = neighbor_index(y, grid.ny, 1, py);
        let z_minus_idx = neighbor_index(z, grid.nz, -1, pz);
        let z_plus_idx = neighbor_index(z, grid.nz, 1, pz);

        let h_x_minus = sample_neighbor_contrib(x_minus_idx, y, z, dx2);
        let h_x_plus = sample_neighbor_contrib(x_plus_idx, y, z, dx2);
        let h_y_minus = sample_neighbor_contrib(x, y_minus_idx, z, dy2);
        let h_y_plus = sample_neighbor_contrib(x, y_plus_idx, z, dy2);
        let h_z_minus = sample_neighbor_contrib(x, y, z_minus_idx, dz2);
        let h_z_plus = sample_neighbor_contrib(x, y, z_plus_idx, dz2);

        [
            h_x_minus[0] + h_x_plus[0] + h_y_minus[0] + h_y_plus[0] + h_z_minus[0] + h_z_plus[0],
            h_x_minus[1] + h_x_plus[1] + h_y_minus[1] + h_y_plus[1] + h_z_minus[1] + h_z_plus[1],
            h_x_minus[2] + h_x_plus[2] + h_y_minus[2] + h_y_plus[2] + h_z_minus[2] + h_z_plus[2],
        ]
    }

    /// `H_i = 2/(mu0 Ms_i) sum_f A_f (m_j - m_i)/h_f^2` with the `-axis`
    /// coefficient read from the lower neighbour's `+axis` entry.
    #[allow(clippy::too_many_arguments)]
    fn cell_exchange_field_from_faces(
        &self,
        faces: &crate::ExchangeFaces,
        flat_index: usize,
        magnetization: &[Vector3],
        coords: [usize; 3],
        periodic: [bool; 3],
        dist2: [f64; 3],
        ms_i: f64,
    ) -> Vector3 {
        let grid = self.grid;
        let dims = [grid.nx, grid.ny, grid.nz];
        let center = magnetization[flat_index];
        let mut sum = [0.0, 0.0, 0.0];
        for (axis, plus_faces) in [&faces.x_plus, &faces.y_plus, &faces.z_plus]
            .into_iter()
            .enumerate()
        {
            for delta in [-1, 1] {
                let mut neighbor = coords;
                neighbor[axis] = neighbor_index(coords[axis], dims[axis], delta, periodic[axis]);
                let neighbor_flat = grid.index(neighbor[0], neighbor[1], neighbor[2]);
                if neighbor_flat == flat_index {
                    continue;
                }
                let a_f = if delta > 0 {
                    plus_faces[flat_index]
                } else {
                    plus_faces[neighbor_flat]
                };
                if a_f == 0.0 {
                    continue;
                }
                let weight = a_f / dist2[axis];
                let diff = sub(magnetization[neighbor_flat], center);
                sum[0] += weight * diff[0];
                sum[1] += weight * diff[1];
                sum[2] += weight * diff[2];
            }
        }
        scale(sum, 2.0 / (MU0 * ms_i))
    }

    /// Resolve a neighbor offset under strict open/periodic bounds (no clamping on open axes,
    /// matching `eq-vdw-fdm-18neighbor-stencil` so diagonal steps never alias axial neighbors).
    #[inline]
    pub(crate) fn vdw_step_neighbor(
        &self,
        coords: [usize; 3],
        step: [i32; 3],
        periodic: [bool; 3],
    ) -> Option<usize> {
        let dims = [self.grid.nx, self.grid.ny, self.grid.nz];
        let mut out = [0usize; 3];
        for axis in 0..3 {
            let next = coords[axis] as i32 + step[axis];
            if periodic[axis] {
                out[axis] = next.rem_euclid(dims[axis] as i32) as usize;
            } else if next < 0 || next >= dims[axis] as i32 {
                return None;
            } else {
                out[axis] = next as usize;
            }
        }
        let flat = self.grid.index(out[0], out[1], out[2]);
        self.is_active(flat).then_some(flat)
    }

    /// Per-cell axial stiffness conductance per unit volume `w_a(i) / V` [J/m^3].
    #[inline]
    pub(crate) fn vdw_axial_weight_per_vol(
        a_ten: &[[f64; 3]; 3],
        deltas: [f64; 3],
        axis: usize,
    ) -> f64 {
        let mut coeff = a_ten[axis][axis];
        for other in 0..3 {
            if other != axis {
                coeff -= a_ten[axis][other].abs() * (deltas[axis] / deltas[other]);
            }
        }
        coeff / (deltas[axis] * deltas[axis])
    }

    /// Conservative 18-neighbor (6 axial + 12 face-diagonal) curvilinear vdW anisotropic
    /// exchange field `H_ex,i = (2 / (mu0 Ms_i)) sum_{j in N_18(i)} g_ij (m_j - m_i)` [A/m].
    pub(crate) fn cell_vdw_exchange_field(
        &self,
        flat_index: usize,
        magnetization: &[Vector3],
        periodic: [bool; 3],
        ms_i: f64,
    ) -> Vector3 {
        if ms_i <= 0.0 || !self.is_active(flat_index) {
            return [0.0, 0.0, 0.0];
        }
        let grid = self.grid;
        let coords = [
            flat_index % grid.nx,
            (flat_index / grid.nx) % grid.ny,
            flat_index / (grid.nx * grid.ny),
        ];
        let deltas = [self.cell_size.dx, self.cell_size.dy, self.cell_size.dz];
        let center = magnetization[flat_index];
        let a_i = self.vdw_exchange_tensor_at(flat_index);
        let mut sum = [0.0, 0.0, 0.0];

        // 6 axial bonds along +/-x, +/-y, +/-z.
        const AXIAL_STEPS: [(usize, [i32; 3]); 6] = [
            (0, [1, 0, 0]),
            (0, [-1, 0, 0]),
            (1, [0, 1, 0]),
            (1, [0, -1, 0]),
            (2, [0, 0, 1]),
            (2, [0, 0, -1]),
        ];
        for (axis, step) in AXIAL_STEPS {
            let Some(nb) = self.vdw_step_neighbor(coords, step, periodic) else {
                continue;
            };
            if nb == flat_index {
                continue;
            }
            let a_j = self.vdw_exchange_tensor_at(nb);
            let w_i = Self::vdw_axial_weight_per_vol(&a_i, deltas, axis);
            let w_j = Self::vdw_axial_weight_per_vol(&a_j, deltas, axis);
            let g_bond = 0.5 * (w_i + w_j);
            if g_bond == 0.0 {
                continue;
            }
            let diff = sub(magnetization[nb], center);
            sum[0] += g_bond * diff[0];
            sum[1] += g_bond * diff[1];
            sum[2] += g_bond * diff[2];
        }

        // 12 face-diagonal bonds across planes (0,1), (0,2), (1,2).
        const DIAG_STEPS: [(usize, usize, [i32; 3], f64); 12] = [
            (0, 1, [1, 1, 0], 1.0),
            (0, 1, [-1, -1, 0], 1.0),
            (0, 1, [1, -1, 0], -1.0),
            (0, 1, [-1, 1, 0], -1.0),
            (0, 2, [1, 0, 1], 1.0),
            (0, 2, [-1, 0, -1], 1.0),
            (0, 2, [1, 0, -1], -1.0),
            (0, 2, [-1, 0, 1], -1.0),
            (1, 2, [0, 1, 1], 1.0),
            (1, 2, [0, -1, -1], 1.0),
            (1, 2, [0, 1, -1], -1.0),
            (1, 2, [0, -1, 1], -1.0),
        ];
        for (a, b, step, sign_want) in DIAG_STEPS {
            let Some(nb) = self.vdw_step_neighbor(coords, step, periodic) else {
                continue;
            };
            if nb == flat_index {
                continue;
            }
            let a_ab_i = a_i[a][b];
            let a_j = self.vdw_exchange_tensor_at(nb);
            let a_ab_j = a_j[a][b];
            let inv_area = 1.0 / (deltas[a] * deltas[b]);
            let w_i = if a_ab_i * sign_want > 0.0 {
                a_ab_i.abs() * inv_area
            } else {
                0.0
            };
            let w_j = if a_ab_j * sign_want > 0.0 {
                a_ab_j.abs() * inv_area
            } else {
                0.0
            };
            let g_diag = 0.5 * (w_i + w_j);
            if g_diag == 0.0 {
                continue;
            }
            let diff = sub(magnetization[nb], center);
            sum[0] += g_diag * diff[0];
            sum[1] += g_diag * diff[1];
            sum[2] += g_diag * diff[2];
        }

        scale(sum, 2.0 / (MU0 * ms_i))
    }

    /// Variational discrete energy `E = V sum_{half-star bonds (i,j)} g_ij |m_i - m_j|^2` [J]
    /// for the 18-neighbor conservative vdW anisotropic exchange operator.
    pub fn vdw_exchange_energy_from_vectors(&self, magnetization: &[Vector3]) -> f64 {
        let grid = self.grid;
        let periodic = [
            matches!(self.boundary_policy.x, AxisBoundary::Periodic),
            matches!(self.boundary_policy.y, AxisBoundary::Periodic),
            matches!(self.boundary_policy.z, AxisBoundary::Periodic),
        ];
        let deltas = [self.cell_size.dx, self.cell_size.dy, self.cell_size.dz];
        let cell_volume = self.cell_size.volume();

        const HALF_AXIAL: [(usize, [i32; 3]); 3] = [(0, [1, 0, 0]), (1, [0, 1, 0]), (2, [0, 0, 1])];
        const HALF_DIAG: [(usize, usize, [i32; 3], f64); 6] = [
            (0, 1, [1, 1, 0], 1.0),
            (0, 1, [1, -1, 0], -1.0),
            (0, 2, [1, 0, 1], 1.0),
            (0, 2, [1, 0, -1], -1.0),
            (1, 2, [0, 1, 1], 1.0),
            (1, 2, [0, 1, -1], -1.0),
        ];

        let cell_energy = |flat_index: usize| -> f64 {
            if !self.is_active(flat_index) {
                return 0.0;
            }
            let coords = [
                flat_index % grid.nx,
                (flat_index / grid.nx) % grid.ny,
                flat_index / (grid.nx * grid.ny),
            ];
            let center = magnetization[flat_index];
            let a_i = self.vdw_exchange_tensor_at(flat_index);
            let mut e = 0.0;

            for (axis, step) in HALF_AXIAL {
                let Some(nb) = self.vdw_step_neighbor(coords, step, periodic) else {
                    continue;
                };
                if nb == flat_index {
                    continue;
                }
                let a_j = self.vdw_exchange_tensor_at(nb);
                let g_bond = 0.5
                    * (Self::vdw_axial_weight_per_vol(&a_i, deltas, axis)
                        + Self::vdw_axial_weight_per_vol(&a_j, deltas, axis));
                if g_bond == 0.0 {
                    continue;
                }
                let diff = sub(center, magnetization[nb]);
                e += g_bond * (diff[0] * diff[0] + diff[1] * diff[1] + diff[2] * diff[2]);
            }

            for (a, b, step, sign_want) in HALF_DIAG {
                let Some(nb) = self.vdw_step_neighbor(coords, step, periodic) else {
                    continue;
                };
                if nb == flat_index {
                    continue;
                }
                let a_ab_i = a_i[a][b];
                let a_j = self.vdw_exchange_tensor_at(nb);
                let a_ab_j = a_j[a][b];
                let inv_area = 1.0 / (deltas[a] * deltas[b]);
                let w_i = if a_ab_i * sign_want > 0.0 {
                    a_ab_i.abs() * inv_area
                } else {
                    0.0
                };
                let w_j = if a_ab_j * sign_want > 0.0 {
                    a_ab_j.abs() * inv_area
                } else {
                    0.0
                };
                let g_diag = 0.5 * (w_i + w_j);
                if g_diag == 0.0 {
                    continue;
                }
                let diff = sub(center, magnetization[nb]);
                e += g_diag * (diff[0] * diff[0] + diff[1] * diff[1] + diff[2] * diff[2]);
            }

            e * cell_volume
        };

        #[cfg(feature = "parallel")]
        {
            (0..grid.cell_count())
                .into_par_iter()
                .map(cell_energy)
                .sum()
        }
        #[cfg(not(feature = "parallel"))]
        {
            (0..grid.cell_count()).map(cell_energy).sum()
        }
    }

    pub(crate) fn exchange_field_from_vectors(&self, magnetization: &[Vector3]) -> Vec<Vector3> {
        let grid = self.grid;
        let dx2 = self.cell_size.dx * self.cell_size.dx;
        let dy2 = self.cell_size.dy * self.cell_size.dy;
        let dz2 = self.cell_size.dz * self.cell_size.dz;
        let px = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let py = matches!(self.boundary_policy.y, AxisBoundary::Periodic);
        let pz = matches!(self.boundary_policy.z, AxisBoundary::Periodic);

        let compute_cell = |flat_index: usize| -> Vector3 {
            self.cell_exchange_field(flat_index, magnetization, px, py, pz, dx2, dy2, dz2)
        };

        #[cfg(feature = "parallel")]
        {
            (0..grid.cell_count())
                .into_par_iter()
                .map(compute_cell)
                .collect()
        }
        #[cfg(not(feature = "parallel"))]
        {
            (0..grid.cell_count()).map(compute_cell).collect()
        }
    }

    // ===================================================================
    // Zero-allocation in-place field accumulation methods
    // ===================================================================

    pub(crate) fn exchange_field_add_into(&self, magnetization: &[Vector3], h_eff: &mut [Vector3]) {
        #[cfg(not(feature = "parallel"))]
        let grid = self.grid;
        let dx2 = self.cell_size.dx * self.cell_size.dx;
        let dy2 = self.cell_size.dy * self.cell_size.dy;
        let dz2 = self.cell_size.dz * self.cell_size.dz;
        let px = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let py = matches!(self.boundary_policy.y, AxisBoundary::Periodic);
        let pz = matches!(self.boundary_policy.z, AxisBoundary::Periodic);

        #[cfg(feature = "parallel")]
        {
            const AOS_PAR_CHUNK: usize = 4096;
            if h_eff.len() > AOS_PAR_CHUNK && rayon::current_num_threads() > 1 {
                h_eff
                    .par_chunks_mut(AOS_PAR_CHUNK)
                    .enumerate()
                    .for_each(|(chunk_idx, chunk)| {
                        let base = chunk_idx * AOS_PAR_CHUNK;
                        for (j, h) in chunk.iter_mut().enumerate() {
                            let h_ex = self.cell_exchange_field(
                                base + j,
                                magnetization,
                                px,
                                py,
                                pz,
                                dx2,
                                dy2,
                                dz2,
                            );
                            h[0] += h_ex[0];
                            h[1] += h_ex[1];
                            h[2] += h_ex[2];
                        }
                    });
            } else {
                for (flat_index, h) in h_eff.iter_mut().enumerate() {
                    let h_ex = self.cell_exchange_field(
                        flat_index,
                        magnetization,
                        px,
                        py,
                        pz,
                        dx2,
                        dy2,
                        dz2,
                    );
                    h[0] += h_ex[0];
                    h[1] += h_ex[1];
                    h[2] += h_ex[2];
                }
            }
        }
        #[cfg(not(feature = "parallel"))]
        {
            for flat_index in 0..grid.cell_count() {
                let h_ex =
                    self.cell_exchange_field(flat_index, magnetization, px, py, pz, dx2, dy2, dz2);
                let h = &mut h_eff[flat_index];
                h[0] += h_ex[0];
                h[1] += h_ex[1];
                h[2] += h_ex[2];
            }
        }
    }

    pub(crate) fn exchange_field_add_into_soa(
        &self,
        magnetization: &VectorFieldSoA,
        h_eff: &mut VectorFieldSoA,
    ) {
        let prefactor =
            2.0 * self.material.exchange_stiffness / (MU0 * self.material.saturation_magnetisation);
        let dx2 = self.cell_size.dx * self.cell_size.dx;
        let dy2 = self.cell_size.dy * self.cell_size.dy;
        let dz2 = self.cell_size.dz * self.cell_size.dz;
        let grid = self.grid;
        let px = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let py = matches!(self.boundary_policy.y, AxisBoundary::Periodic);
        let pz = matches!(self.boundary_policy.z, AxisBoundary::Periodic);

        // Rows run along x, so (y, z) and the neighbouring rows' offsets are
        // derived once per row; the per-cell arithmetic is unchanged.
        soa_for_each_row_mut(h_eff, grid.nx, |row, hx, hy, hz| {
            let y = row % grid.ny;
            let z = row / grid.ny;
            let row_start = row * grid.nx;
            let y_minus_start = grid.index(0, neighbor_index(y, grid.ny, -1, py), z);
            let y_plus_start = grid.index(0, neighbor_index(y, grid.ny, 1, py), z);
            let z_minus_start = grid.index(0, y, neighbor_index(z, grid.nz, -1, pz));
            let z_plus_start = grid.index(0, y, neighbor_index(z, grid.nz, 1, pz));
            for x in 0..grid.nx {
                let flat_index = row_start + x;
                if !self.is_active(flat_index) {
                    continue;
                }
                let center_x = magnetization.x[flat_index];
                let center_y = magnetization.y[flat_index];
                let center_z = magnetization.z[flat_index];
                let sample = |ni: usize| -> Vector3 {
                    if self.is_active(ni) {
                        [
                            magnetization.x[ni],
                            magnetization.y[ni],
                            magnetization.z[ni],
                        ]
                    } else {
                        [center_x, center_y, center_z]
                    }
                };

                let x_minus = sample(row_start + neighbor_index(x, grid.nx, -1, px));
                let x_plus = sample(row_start + neighbor_index(x, grid.nx, 1, px));
                let y_minus = sample(y_minus_start + x);
                let y_plus = sample(y_plus_start + x);
                let z_minus = sample(z_minus_start + x);
                let z_plus = sample(z_plus_start + x);

                hx[x] += prefactor
                    * ((x_plus[0] - 2.0 * center_x + x_minus[0]) / dx2
                        + (y_plus[0] - 2.0 * center_x + y_minus[0]) / dy2
                        + (z_plus[0] - 2.0 * center_x + z_minus[0]) / dz2);
                hy[x] += prefactor
                    * ((x_plus[1] - 2.0 * center_y + x_minus[1]) / dx2
                        + (y_plus[1] - 2.0 * center_y + y_minus[1]) / dy2
                        + (z_plus[1] - 2.0 * center_y + z_minus[1]) / dz2);
                hz[x] += prefactor
                    * ((x_plus[2] - 2.0 * center_z + x_minus[2]) / dx2
                        + (y_plus[2] - 2.0 * center_z + y_minus[2]) / dy2
                        + (z_plus[2] - 2.0 * center_z + z_minus[2]) / dz2);
            }
        });
    }
}

#[cfg(test)]
mod exchange_face_tests {
    use crate::{
        build_exchange_operator, CellSize, EffectiveFieldTerms, ExchangeLlgProblem,
        ExchangeOperatorInputs, GridShape, LlgConfig, MaterialParameters, TimeIntegrator, Vector3,
        MU0,
    };

    fn problem(
        grid: GridShape,
        ms_field: Vec<f64>,
        a_field: Vec<f64>,
        use_faces: bool,
    ) -> ExchangeLlgProblem {
        let base = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(2.0e-9, 3.0e-9, 4.0e-9).unwrap(),
            MaterialParameters::new(800.0e3, 13.0e-12, 0.1).unwrap(),
            LlgConfig::default(),
            EffectiveFieldTerms {
                exchange: true,
                demag: false,
                ..Default::default()
            },
        );
        let operator = build_exchange_operator(&ExchangeOperatorInputs {
            grid,
            periodic: [false; 3],
            active: None,
            region_mask: None,
            region_owner: None,
            exchange_stiffness: 13.0e-12,
            a_field: Some(&a_field),
            rules: &[],
        })
        .unwrap();
        let problem = base
            .with_spatial_fields(Some(ms_field), Some(a_field), None)
            .unwrap();
        if use_faces {
            problem.with_exchange_operator(operator).unwrap()
        } else {
            problem
        }
    }

    fn pseudo_random(seed: usize) -> f64 {
        let value = ((seed as f64 + 1.0) * 12.9898).sin() * 43758.5453;
        value - value.floor()
    }

    fn sample(grid: GridShape) -> (Vec<f64>, Vec<f64>, Vec<Vector3>) {
        let cells = grid.cell_count();
        let ms = (0..cells).map(|i| 5.0e5 + 6.0e5 * pseudo_random(i)).collect();
        let a = (0..cells)
            .map(|i| 5.0e-12 + 2.0e-11 * pseudo_random(i + 1000))
            .collect();
        let m = (0..cells)
            .map(|i| {
                let v = [
                    pseudo_random(i + 2000) - 0.5,
                    pseudo_random(i + 3000) - 0.5,
                    pseudo_random(i + 4000) + 0.2,
                ];
                let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                [v[0] / n, v[1] / n, v[2] / n]
            })
            .collect();
        (ms, a, m)
    }

    #[test]
    fn explicit_rule_equal_to_scalar_overrides_variable_a_field() {
        // Two cells, regions [1, 2], a_field = [13, 20] pJ/m, scalar A = 13 pJ/m
        // and explicit A12 = 13 pJ/m: the field must use 13 pJ/m, not H(13, 20).
        let grid = GridShape::new(2, 1, 1).unwrap();
        let a_field = vec![13.0e-12, 20.0e-12];
        let mask = [1u32, 2];
        let rules = [crate::ExchangePairRule {
            region_i: 1,
            region_j: 2,
            mode: crate::ExchangePairMode::Explicit(13.0e-12),
        }];
        let operator = build_exchange_operator(&ExchangeOperatorInputs {
            grid,
            periodic: [false; 3],
            active: None,
            region_mask: Some(&mask),
            region_owner: None,
            exchange_stiffness: 13.0e-12,
            a_field: Some(&a_field),
            rules: &rules,
        })
        .unwrap();
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(2.0e-9, 3.0e-9, 4.0e-9).unwrap(),
            MaterialParameters::new(800.0e3, 13.0e-12, 0.1).unwrap(),
            LlgConfig::default(),
            EffectiveFieldTerms {
                exchange: true,
                demag: false,
                ..Default::default()
            },
        )
        .with_spatial_fields(None, Some(a_field), None)
        .unwrap()
        .with_exchange_operator(operator)
        .unwrap();
        let m: Vec<Vector3> = vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let field = problem.exchange_field_from_vectors(&m);
        let expected = 2.0 * 13.0e-12 / (MU0 * 800.0e3 * 4.0e-18);
        assert!((field[0][1] - expected).abs() <= 1e-12 * expected);
        assert!((field[0][0] + expected).abs() <= 1e-12 * expected);
    }

    #[test]
    fn faces_field_matches_harmonic_aos_without_rules() {
        let grid = GridShape::new(5, 4, 3).unwrap();
        let (ms, a, m) = sample(grid);
        let faces = problem(grid, ms.clone(), a.clone(), true);
        let cells = problem(grid, ms, a, false);
        let actual = faces.exchange_field_from_vectors(&m);
        let expected = cells.exchange_field_from_vectors(&m);
        for (cell, (lhs, rhs)) in actual.iter().zip(&expected).enumerate() {
            for component in 0..3 {
                let tolerance = 1e-12 * rhs[component].abs().max(1.0);
                assert!(
                    (lhs[component] - rhs[component]).abs() <= tolerance,
                    "cell {cell} component {component}: {} vs {}",
                    lhs[component],
                    rhs[component]
                );
            }
        }
        let e_faces = faces.exchange_energy_from_vectors(&m);
        let e_cells = cells.exchange_energy_from_vectors(&m);
        assert!((e_faces - e_cells).abs() <= 1e-12 * e_cells.abs());
    }

    #[test]
    fn faces_energy_is_negative_gradient() {
        let grid = GridShape::new(4, 3, 2).unwrap();
        let (ms, a, m) = sample(grid);
        let problem = problem(grid, ms.clone(), a, true);
        let field = problem.exchange_field_from_vectors(&m);
        let volume = 2.0e-9 * 3.0e-9 * 4.0e-9;
        let step = 1.0e-6;
        for cell in [0usize, 7, 23] {
            for component in 0..3 {
                let mut plus = m.clone();
                let mut minus = m.clone();
                plus[cell][component] += step;
                minus[cell][component] -= step;
                let derivative = (problem.exchange_energy_from_vectors(&plus)
                    - problem.exchange_energy_from_vectors(&minus))
                    / (2.0 * step);
                let field_from_energy = -derivative / (MU0 * ms[cell] * volume);
                let reference = field[cell][component];
                assert!(
                    (field_from_energy - reference).abs() <= 1e-6 * reference.abs().max(1.0),
                    "cell {cell} component {component}: {field_from_energy} vs {reference}"
                );
            }
        }
    }

    #[test]
    fn ms_jump_with_uniform_m_gives_zero_exchange() {
        let grid = GridShape::new(2, 1, 1).unwrap();
        let problem = problem(grid, vec![4.0e5, 1.2e6], vec![13.0e-12, 13.0e-12], true);
        let m = vec![[0.0, 0.6, 0.8]; 2];
        for value in problem.exchange_field_from_vectors(&m) {
            assert_eq!(value, [0.0, 0.0, 0.0]);
        }
        assert_eq!(problem.exchange_energy_from_vectors(&m), 0.0);
    }

    #[test]
    fn vdw_18neighbor_exchange_is_variationally_self_adjoint_and_pbc_aware() {
        use crate::fdm::shared::types::VdwExchangeConfig;
        use crate::AxisBoundary;

        let grid = GridShape::new(4, 3, 3).unwrap();
        let cell = CellSize::new(2.0e-9, 2.5e-9, 2.0e-9).unwrap();
        let n = grid.cell_count();
        let mut ms = Vec::with_capacity(n);
        let mut a_par = Vec::with_capacity(n);
        let mut a_perp = Vec::with_capacity(n);
        let mut normals = Vec::with_capacity(n);
        let mut m = Vec::with_capacity(n);

        for i in 0..n {
            let f = i as f64;
            ms.push(1.5e5 + 1.2e4 * ((i % 4) as f64));
            a_par.push(1.5e-12 + 2.0e-13 * ((i % 3) as f64));
            a_perp.push(1.5e-13 + 3.0e-14 * ((i % 2) as f64));
            let theta = 0.35 + 0.1 * (f * 0.37).sin();
            let phi = 0.25 * f;
            normals.push([theta.sin() * phi.cos(), theta.sin() * phi.sin(), theta.cos()]);
            let vx = (0.7 * f + 0.3).sin();
            let vy = (1.1 * f - 0.5).cos();
            let vz = (0.4 * f + 1.2).sin();
            let len = (vx * vx + vy * vy + vz * vz).sqrt();
            m.push([vx / len, vy / len, vz / len]);
        }

        for periodic in [false, true] {
            let mut prob = ExchangeLlgProblem::with_terms(
                grid,
                cell,
                MaterialParameters::new(1.8e5, 1.5e-12, 0.02).unwrap(),
                LlgConfig::new(2.211e5, TimeIntegrator::Heun).unwrap(),
                EffectiveFieldTerms {
                    exchange: true,
                    demag: false,
                    ..Default::default()
                },
            )
            .with_spatial_fields(Some(ms.clone()), Some(a_par.clone()), None)
            .unwrap()
            .with_vdw_exchange(Some(VdwExchangeConfig {
                a_perp_scalar: None,
                a_perp_field: Some(a_perp.clone()),
                normal_uniform: None,
                normal_field: Some(normals.clone()),
            }))
            .unwrap();
            if periodic {
                prob.boundary_policy.x = AxisBoundary::Periodic;
                prob.boundary_policy.y = AxisBoundary::Periodic;
                prob.boundary_policy.z = AxisBoundary::Periodic;
            }

            let mono = prob.vdw_exchange_monotonicity().expect("monotonicity");
            assert!(mono.min_axial_margin.is_finite());

            // Uniform state must yield zero energy and zero field
            let m_unif = vec![[0.6, -0.8, 0.0]; n];
            assert_eq!(prob.exchange_energy_from_vectors(&m_unif), 0.0);
            for h in prob.exchange_field_from_vectors(&m_unif) {
                assert!(h.iter().all(|c| c.abs() < 1.0e-30));
            }

            // Finite-difference variational gradient check on interior + seam cells.
            // Energy is purely quadratic in m, so central FD has zero truncation error;
            // eps = 1e-4 avoids cancellation roundoff (matching test_strained_vdw_wrinkle_physics_analytics.py).
            let h_ex = prob.exchange_field_from_vectors(&m);
            let vol = cell.volume();
            let eps = 1.0e-4;
            for cell_idx in [0usize, 5, 17, n - 1] {
                for comp in 0..3 {
                    let mut mp = m.clone();
                    let mut mm = m.clone();
                    mp[cell_idx][comp] += eps;
                    mm[cell_idx][comp] -= eps;
                    let de_fd = (prob.exchange_energy_from_vectors(&mp)
                        - prob.exchange_energy_from_vectors(&mm))
                        / (2.0 * eps);
                    let expected = -MU0 * ms[cell_idx] * vol * h_ex[cell_idx][comp];
                    let tol = 1.0e-9 * expected.abs().max(1.0e-28);
                    assert!(
                        (de_fd - expected).abs() <= tol,
                        "periodic={periodic} cell={cell_idx} comp={comp}: fd={de_fd:.12e} vs field={expected:.12e}"
                    );
                }
            }

            // Self-adjoint energy identity: E == -0.5 * mu0 * V * sum_i Ms_i (m_i . H_ex_i)
            let e_direct = prob.exchange_energy_from_vectors(&m);
            let e_from_field = prob.exchange_energy_from_field(&m, &h_ex);
            assert!(
                (e_direct - e_from_field).abs() <= 1.0e-13 * e_direct.abs().max(1.0e-30),
                "periodic={periodic}: e_direct={e_direct:.12e} vs e_from_field={e_from_field:.12e}"
            );
        }
    }

    #[test]
    fn vdw_18neighbor_45deg_tilted_ridge_separates_a_par_and_a_perp() {
        use crate::fdm::shared::types::VdwExchangeConfig;
        use crate::AxisBoundary;

        // Periodic 24x2x24 grid with wavevector periodic in x and z along t = (1,0,-1)/sqrt(2)
        // vs n = (1,0,1)/sqrt(2): checks both continuum A_par/A_perp = 10 (<2% O(h^2)) and exact
        // 18-neighbor discrete dispersion 1 + 0.5*(A_par/A_perp - 1)*(1 + cos(2*pi/N)).
        let grid = GridShape::new(24, 2, 24).unwrap();
        let h = 2.0e-9;
        let cell = CellSize::new(h, h, h).unwrap();
        let inv_s2 = std::f64::consts::FRAC_1_SQRT_2;
        let a_par = 2.0e-12;
        let a_perp = 2.0e-13;
        let mut prob = ExchangeLlgProblem::with_terms(
            grid,
            cell,
            MaterialParameters::new(1.5e5, a_par, 0.02).unwrap(),
            LlgConfig::new(2.211e5, TimeIntegrator::Heun).unwrap(),
            EffectiveFieldTerms {
                exchange: true,
                demag: false,
                ..Default::default()
            },
        )
        .with_vdw_exchange(Some(VdwExchangeConfig {
            a_perp_scalar: Some(a_perp),
            a_perp_field: None,
            normal_uniform: Some([inv_s2, 0.0, inv_s2]),
            normal_field: None,
        }))
        .unwrap();
        prob.boundary_policy.x = AxisBoundary::Periodic;
        prob.boundary_policy.y = AxisBoundary::Periodic;
        prob.boundary_policy.z = AxisBoundary::Periodic;

        let mono = prob.vdw_exchange_monotonicity().unwrap();
        assert!(mono.monotonic_all_nonnegative);
        assert!((mono.min_axial_margin - a_perp).abs() < 1.0e-24);

        let n = grid.cell_count();
        let mut m_tan = vec![[0.0; 3]; n];
        let mut m_nor = vec![[0.0; 3]; n];
        let amp = 0.05;
        let q = 2.0 * std::f64::consts::PI * std::f64::consts::SQRT_2 / (grid.nx as f64 * h);
        for z in 0..grid.nz {
            for y in 0..grid.ny {
                for x in 0..grid.nx {
                    let idx = grid.index(x, y, z);
                    let rx = x as f64 * h;
                    let rz = z as f64 * h;
                    let s_t = (rx - rz) * inv_s2;
                    let s_n = (rx + rz) * inv_s2;
                    let th_t = amp * (q * s_t).sin();
                    let th_n = amp * (q * s_n).sin();
                    m_tan[idx] = [th_t.sin(), 0.0, th_t.cos()];
                    m_nor[idx] = [th_n.sin(), 0.0, th_n.cos()];
                }
            }
        }
        let e_tan = prob.exchange_energy_from_vectors(&m_tan);
        let e_nor = prob.exchange_energy_from_vectors(&m_nor);
        // Continuum interlayer energy E_perp = A_perp * (amp * q)^2 * (1/2) * V_total
        let e_exact_perp = a_perp * (amp * q).powi(2) * 0.5 * (n as f64 * cell.volume());
        assert!(
            ((e_nor - e_exact_perp) / e_exact_perp).abs() < 0.015,
            "45deg interlayer energy mismatch: e_nor={e_nor:.6e} vs e_exact_perp={e_exact_perp:.6e}"
        );
        let ratio = e_tan / e_nor;
        let expected_continuum_ratio = a_par / a_perp;
        let phi = 2.0 * std::f64::consts::PI / grid.nx as f64;
        let expected_discrete_ratio =
            1.0 + 0.5 * (expected_continuum_ratio - 1.0) * (1.0 + phi.cos());
        assert!(
            ((ratio - expected_continuum_ratio) / expected_continuum_ratio).abs() < 0.025,
            "45deg tilted vdW continuum ratio mismatch: actual={ratio:.4} vs expected={expected_continuum_ratio:.4}"
        );
        assert!(
            ((ratio - expected_discrete_ratio) / expected_discrete_ratio).abs() < 1.0e-3,
            "45deg tilted vdW discrete dispersion mismatch: actual={ratio:.6} vs expected={expected_discrete_ratio:.6}"
        );
    }

    #[test]
    fn zero_ms_paramagnetic_masking_yields_exact_zero_field_and_rhs_without_nan() {
        use crate::fdm::shared::types::VdwExchangeConfig;
        use crate::{
            CubicAnisotropyConfig, EvaluationRequest, UniaxialAnisotropyConfig,
        };

        let grid = GridShape::new(4, 2, 1).unwrap();
        let cell = CellSize::new(2.0e-9, 2.0e-9, 2.0e-9).unwrap();
        let n = grid.cell_count();
        let ms_field = vec![0.0, 0.0, 1.8e5, 1.8e5, 0.0, 1.8e5, 1.8e5, 0.0];
        let a_field = vec![0.0, 0.0, 1.5e-12, 1.5e-12, 0.0, 1.5e-12, 1.5e-12, 0.0];

        // Default allow_zero_ms == false must reject Ms == 0 on active cells
        let rejected = ExchangeLlgProblem::new(
            grid,
            cell,
            MaterialParameters::new(1.8e5, 1.5e-12, 0.02).unwrap(),
            LlgConfig::default(),
        )
        .with_spatial_fields(Some(ms_field.clone()), Some(a_field.clone()), None);
        assert!(rejected.is_err());

        // allow_zero_ms == true still rejects negative Ms
        let mut neg_ms = ms_field.clone();
        neg_ms[0] = -1.0;
        let rejected_neg = ExchangeLlgProblem::new(
            grid,
            cell,
            MaterialParameters::new(1.8e5, 1.5e-12, 0.02).unwrap(),
            LlgConfig::default(),
        )
        .with_allow_zero_ms(true)
        .with_spatial_fields(Some(neg_ms), None, None);
        assert!(rejected_neg.is_err());

        let problem = ExchangeLlgProblem::with_terms(
            grid,
            cell,
            MaterialParameters::new(1.8e5, 1.5e-12, 0.02).unwrap(),
            LlgConfig::new(2.211e5, TimeIntegrator::Heun).unwrap(),
            EffectiveFieldTerms {
                exchange: true,
                demag: true,
                external_field: Some([5.0e3, -2.0e3, 1.0e4]),
                uniaxial_anisotropy: Some(UniaxialAnisotropyConfig {
                    ku1: 5.0e4,
                    ku2: 1.0e3,
                    axis: [0.0, 0.0, 1.0],
                }),
                cubic_anisotropy: Some(CubicAnisotropyConfig {
                    kc1: 2.0e3,
                    kc2: 0.0,
                    kc3: 0.0,
                    axis1: [1.0, 0.0, 0.0],
                    axis2: [0.0, 1.0, 0.0],
                }),
                interfacial_dmi: Some(3.0e-4),
                bulk_dmi: Some(1.0e-4),
                ..Default::default()
            },
        )
        .with_allow_zero_ms(true)
        .with_spatial_fields(Some(ms_field.clone()), Some(a_field), None)
        .unwrap()
        .with_vdw_exchange(Some(VdwExchangeConfig {
            a_perp_scalar: Some(1.5e-13),
            a_perp_field: None,
            normal_uniform: Some([0.2, 0.0, 0.9797958971132712]),
            normal_field: None,
        }))
        .unwrap();

        let mut state = problem
            .uniform_state([0.6, 0.0, 0.8])
            .expect("valid initial state");
        let mut ws = problem.create_workspace();
        let mut bufs = problem.create_integrator_buffers();

        let obs = problem.observe_vectors_ws_at_time(state.magnetization(), &mut ws, 0.0);
        for i in 0..n {
            assert!(obs.effective_field[i].iter().all(|c| c.is_finite()));
            if ms_field[i] == 0.0 {
                assert_eq!(obs.effective_field[i], [0.0, 0.0, 0.0], "cell {i} H_eff");
                assert_eq!(obs.exchange_field[i], [0.0, 0.0, 0.0], "cell {i} H_ex");
                assert_eq!(obs.demag_field[i], [0.0, 0.0, 0.0], "cell {i} H_demag");
                assert_eq!(obs.external_field[i], [0.0, 0.0, 0.0], "cell {i} H_ext");
                assert_eq!(obs.dmi_field[i], [0.0, 0.0, 0.0], "cell {i} H_dmi");
                let rhs_i = problem.llg_rhs_from_field_at(
                    i,
                    state.magnetization()[i],
                    obs.effective_field[i],
                );
                assert_eq!(rhs_i, [0.0, 0.0, 0.0], "cell {i} dm/dt");
            }
        }

        let report = problem
            .step_with_buffers_evaluation(
                &mut state,
                1.0e-14,
                &mut ws,
                &mut bufs,
                EvaluationRequest::Full,
            )
            .expect("Heun step with Ms==0 paramagnetic cells must succeed");
        assert!(report.total_energy_joules.is_finite());
        assert!(report.max_rhs_amplitude.is_finite());
        for i in 0..n {
            assert!(state.magnetization()[i].iter().all(|c| c.is_finite()));
            if ms_field[i] == 0.0 {
                // Paramagnetic cell had dm/dt == 0, so magnetization stayed frozen at initial direction
                assert_eq!(state.magnetization()[i], [0.6, 0.0, 0.8]);
            }
        }
    }
}
