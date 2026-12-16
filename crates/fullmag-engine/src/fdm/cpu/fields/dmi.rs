//! DMI energy and field realizations for the FDM CPU reference lane.

use super::{zero_vectors, ExchangeLlgProblem, Vector3, VectorFieldSoA, MU0};
use crate::fdm::shared::types::{neighbor_index, AxisBoundary};

#[cfg(feature = "parallel")]
use rayon::prelude::*;

impl ExchangeLlgProblem {
    pub(crate) fn dmi_energy_from_vectors(&self, magnetization: &[Vector3]) -> f64 {
        self.dmi_energy_with(|flat| magnetization[flat])
    }

    pub fn rotated_interfacial_dmi_energy_from_vectors(&self, magnetization: &[Vector3]) -> f64 {
        let Some(rotated) = self
            .terms
            .rotated_interfacial_dmi
            .filter(|coefficient| coefficient.abs() > 0.0)
        else {
            return 0.0;
        };
        self.dmi_energy_with_coefficients(
            |flat| magnetization[flat],
            false,
            0.0,
            rotated,
            0.0,
        )
    }

    pub fn dmi_energy_density_from_vectors(&self, magnetization: &[Vector3]) -> Vec<f64> {
        self.dmi_energy_density_with_coefficients(
            magnetization,
            self.has_interfacial_dmi(),
            self.terms.interfacial_dmi.unwrap_or(0.0),
            self.terms.rotated_interfacial_dmi.unwrap_or(0.0),
            self.terms.bulk_dmi.unwrap_or(0.0),
        )
    }

    pub fn rotated_interfacial_dmi_energy_density_from_vectors(
        &self,
        magnetization: &[Vector3],
    ) -> Vec<f64> {
        let Some(rotated) = self
            .terms
            .rotated_interfacial_dmi
            .filter(|coefficient| coefficient.abs() > 0.0)
        else {
            return vec![0.0; self.grid.cell_count()];
        };
        self.dmi_energy_density_with_coefficients(magnetization, false, 0.0, rotated, 0.0)
    }

    fn dmi_energy_density_with_coefficients(
        &self,
        magnetization: &[Vector3],
        include_interfacial: bool,
        interfacial: f64,
        rotated: f64,
        bulk: f64,
    ) -> Vec<f64> {
        let use_curvilinear = include_interfacial && self.uses_curvilinear_interfacial_dmi();
        let legacy_interfacial = if include_interfacial && !use_curvilinear {
            interfacial
        } else {
            0.0
        };
        if !use_curvilinear && legacy_interfacial == 0.0 && rotated == 0.0 && bulk == 0.0 {
            return vec![0.0; self.grid.cell_count()];
        }

        let cell_volume = self.cell_size.volume();
        let compute = |flat: usize| {
            if !self.is_active(flat) {
                return 0.0;
            }
            let mut density = 0.0;
            if use_curvilinear {
                let (_, e_cell) = self
                    .curvilinear_interfacial_dmi_cell_residual_and_energy(
                        &|index| magnetization[index],
                        flat,
                    );
                density += e_cell / cell_volume;
            }
            if legacy_interfacial != 0.0 || rotated != 0.0 || bulk != 0.0 {
                density += self.dmi_cell_face_energy_with_coefficients(
                    &|index| magnetization[index],
                    flat,
                    legacy_interfacial,
                    rotated,
                    bulk,
                ) / cell_volume;
            }
            density
        };

        #[cfg(feature = "parallel")]
        {
            (0..self.grid.cell_count())
                .into_par_iter()
                .map(compute)
                .collect()
        }
        #[cfg(not(feature = "parallel"))]
        {
            (0..self.grid.cell_count()).map(compute).collect()
        }
    }

    pub(crate) fn dmi_energy_from_soa(&self, magnetization: &VectorFieldSoA) -> f64 {
        let has_interfacial = self.has_interfacial_dmi();
        let bulk_dmi = match self.terms.bulk_dmi {
            Some(d) if d.abs() > 0.0 => Some(d),
            _ => None,
        };
        let rotated_interfacial_dmi = match self.terms.rotated_interfacial_dmi {
            Some(d) if d.abs() > 0.0 => Some(d),
            _ => None,
        };
        if !has_interfacial && rotated_interfacial_dmi.is_none() && bulk_dmi.is_none() {
            return 0.0;
        }

        self.dmi_energy_with(|flat| {
            [
                magnetization.x[flat],
                magnetization.y[flat],
                magnetization.z[flat],
            ]
        })
    }

    fn dmi_energy_with<F>(&self, value: F) -> f64
    where
        F: Fn(usize) -> Vector3 + Sync,
    {
        self.dmi_energy_with_coefficients(
            value,
            self.has_interfacial_dmi(),
            self.terms.interfacial_dmi.unwrap_or(0.0),
            self.terms.rotated_interfacial_dmi.unwrap_or(0.0),
            self.terms.bulk_dmi.unwrap_or(0.0),
        )
    }

    fn dmi_energy_with_coefficients<F>(
        &self,
        value: F,
        include_interfacial: bool,
        interfacial: f64,
        rotated: f64,
        bulk: f64,
    ) -> f64
    where
        F: Fn(usize) -> Vector3 + Sync,
    {
        let use_curvilinear = include_interfacial && self.uses_curvilinear_interfacial_dmi();
        let legacy_interfacial = if include_interfacial && !use_curvilinear {
            interfacial
        } else {
            0.0
        };
        if !use_curvilinear && legacy_interfacial == 0.0 && rotated == 0.0 && bulk == 0.0 {
            return 0.0;
        }
        let cell_energy = |flat: usize| {
            let mut e = 0.0;
            if use_curvilinear {
                let (_, e_cell) =
                    self.curvilinear_interfacial_dmi_cell_residual_and_energy(&value, flat);
                e += e_cell;
            }
            if legacy_interfacial != 0.0 || rotated != 0.0 || bulk != 0.0 {
                e += self.dmi_cell_face_energy_with_coefficients(
                    &value,
                    flat,
                    legacy_interfacial,
                    rotated,
                    bulk,
                );
            }
            e
        };
        #[cfg(feature = "parallel")]
        {
            (0..self.grid.cell_count())
                .into_par_iter()
                .filter(|&flat| self.is_active(flat))
                .map(cell_energy)
                .sum()
        }
        #[cfg(not(feature = "parallel"))]
        {
            (0..self.grid.cell_count())
                .filter(|&flat| self.is_active(flat))
                .map(cell_energy)
                .sum()
        }
    }

    /// Conservative arithmetic-averaged Bond-Moriya interfacial DMI residual
    /// density `r_i = sum_{j in N_act(i)} (f_ij / dx_b) * (e_{i->j} x d_ij) x m_j`
    /// [J/m³] and cell energy `e_i = 0.5 * V_0 * (m_i . r_i)` [J], where
    /// `d_ij = 0.5 * (d_i + d_j)` and `D_{i->j} = -D_{j->i}`.
    ///
    /// Reduces identically to the canonical `+z` central stencil + Rohart-Thiaville
    /// boundary condition when `d_i = (0, 0, D)` and `f_ij = 1`, while remaining
    /// strictly variational (`H_i = -1/(mu0 * Ms_i * phi_i) * r_i = -(1/(mu0 Ms_i V_i)) dE/dm_i`)
    /// for arbitrary curvilinear normal fields and cut-cell geometries.
    #[inline]
    fn curvilinear_interfacial_dmi_cell_residual_and_energy<F>(
        &self,
        value: &F,
        flat: usize,
    ) -> (Vector3, f64)
    where
        F: Fn(usize) -> Vector3,
    {
        if !self.is_active(flat) {
            return ([0.0, 0.0, 0.0], 0.0);
        }
        let cc = self.dmi_cut_cell.as_deref();
        if let Some(cc) = cc {
            if cc.volume_fraction[flat] <= 0.0 {
                return ([0.0, 0.0, 0.0], 0.0);
            }
        }
        let nx = self.grid.nx;
        let ny = self.grid.ny;
        let nz = self.grid.nz;
        let x = flat % nx;
        let y = (flat / nx) % ny;
        let z = flat / (nx * ny);
        let px = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let py = matches!(self.boundary_policy.y, AxisBoundary::Periodic);
        let pz = matches!(self.boundary_policy.z, AxisBoundary::Periodic);
        let di = self.interfacial_dmi_vector_at(flat);
        let mut r = [0.0, 0.0, 0.0];

        let mut accum_bond =
            |neighbor: usize, axis: usize, sign: f64, face_link: f64, inv_step: f64| {
                if neighbor == flat || face_link <= 0.0 || !self.is_active(neighbor) {
                    return;
                }
                if let Some(cc) = cc {
                    if cc.volume_fraction[neighbor] <= 0.0 {
                        return;
                    }
                }
                let dj = self.interfacial_dmi_vector_at(neighbor);
                let dij_x = 0.5 * (di[0] + dj[0]);
                let dij_y = 0.5 * (di[1] + dj[1]);
                let dij_z = 0.5 * (di[2] + dj[2]);
                let w = face_link * inv_step;
                // D_{i->j} / V_0 = (f_ij / dx_b) * (e_{i->j} x d_ij)
                let (dx_v, dy_v, dz_v) = match axis {
                    0 => (0.0, -sign * w * dij_z, sign * w * dij_y),
                    1 => (sign * w * dij_z, 0.0, -sign * w * dij_x),
                    2 => (-sign * w * dij_y, sign * w * dij_x, 0.0),
                    _ => unreachable!(),
                };
                let mj = value(neighbor);
                r[0] += dy_v * mj[2] - dz_v * mj[1];
                r[1] += dz_v * mj[0] - dx_v * mj[2];
                r[2] += dx_v * mj[1] - dy_v * mj[0];
            };

        let inv_dx = 1.0 / self.cell_size.dx;
        let inv_dy = 1.0 / self.cell_size.dy;
        let inv_dz = 1.0 / self.cell_size.dz;

        if px || x + 1 < nx {
            let nb = self.grid.index(neighbor_index(x, nx, 1, px), y, z);
            let f = cc.map_or(1.0, |c| c.face_link_xp[flat]);
            accum_bond(nb, 0, 1.0, f, inv_dx);
        }
        if px || x > 0 {
            let nb = self.grid.index(neighbor_index(x, nx, -1, px), y, z);
            let f = cc.map_or(1.0, |c| c.face_link_xm[flat]);
            accum_bond(nb, 0, -1.0, f, inv_dx);
        }
        if py || y + 1 < ny {
            let nb = self.grid.index(x, neighbor_index(y, ny, 1, py), z);
            let f = cc.map_or(1.0, |c| c.face_link_yp[flat]);
            accum_bond(nb, 1, 1.0, f, inv_dy);
        }
        if py || y > 0 {
            let nb = self.grid.index(x, neighbor_index(y, ny, -1, py), z);
            let f = cc.map_or(1.0, |c| c.face_link_ym[flat]);
            accum_bond(nb, 1, -1.0, f, inv_dy);
        }
        if pz || z + 1 < nz {
            let nb = self.grid.index(x, y, neighbor_index(z, nz, 1, pz));
            let f = cc.map_or(1.0, |c| c.face_link_zp[flat]);
            accum_bond(nb, 2, 1.0, f, inv_dz);
        }
        if pz || z > 0 {
            let nb = self.grid.index(x, y, neighbor_index(z, nz, -1, pz));
            let f = cc.map_or(1.0, |c| c.face_link_zm[flat]);
            accum_bond(nb, 2, -1.0, f, inv_dz);
        }

        let mi = value(flat);
        let cell_energy = 0.5 * self.cell_size.volume() * (mi[0] * r[0] + mi[1] * r[1] + mi[2] * r[2]);
        (r, cell_energy)
    }

    #[inline]
    fn curvilinear_interfacial_dmi_field_at<F>(&self, value: &F, flat: usize) -> Vector3
    where
        F: Fn(usize) -> Vector3,
    {
        if !self.is_active(flat) {
            return [0.0, 0.0, 0.0];
        }
        let phi = self
            .dmi_cut_cell
            .as_deref()
            .map_or(1.0, |cc| cc.volume_fraction[flat]);
        if phi <= 0.0 {
            return [0.0, 0.0, 0.0];
        }
        let ms = self.ms_at(flat);
        if ms <= 0.0 {
            return [0.0, 0.0, 0.0];
        }
        let (r, _) = self.curvilinear_interfacial_dmi_cell_residual_and_energy(value, flat);
        let inv = -1.0 / (MU0 * ms * phi);
        [r[0] * inv, r[1] * inv, r[2] * inv]
    }

    fn dmi_cell_face_energy_with_coefficients<F>(
        &self,
        value: &F,
        flat: usize,
        interfacial: f64,
        rotated: f64,
        bulk: f64,
    ) -> f64
    where
        F: Fn(usize) -> Vector3,
    {
        let x = flat % self.grid.nx;
        let y = (flat / self.grid.nx) % self.grid.ny;
        let z = flat / (self.grid.nx * self.grid.ny);
        let px = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let py = matches!(self.boundary_policy.y, AxisBoundary::Periodic);
        let pz = matches!(self.boundary_policy.z, AxisBoundary::Periodic);
        let sx = self.cell_size.dy * self.cell_size.dz;
        let sy = self.cell_size.dx * self.cell_size.dz;
        let sz = self.cell_size.dx * self.cell_size.dy;
        let mut energy = 0.0;

        if px || x + 1 < self.grid.nx {
            let neighbor = self
                .grid
                .index(neighbor_index(x, self.grid.nx, 1, px), y, z);
            if self.is_active(neighbor) {
                energy += 0.5
                    * Self::dmi_face_energy_with_coefficients(
                        value(flat),
                        value(neighbor),
                        0,
                        sx,
                        interfacial,
                        rotated,
                        bulk,
                    );
            }
        }
        if px || x > 0 {
            let neighbor = self
                .grid
                .index(neighbor_index(x, self.grid.nx, -1, px), y, z);
            if self.is_active(neighbor) {
                energy += 0.5
                    * Self::dmi_face_energy_with_coefficients(
                        value(neighbor),
                        value(flat),
                        0,
                        sx,
                        interfacial,
                        rotated,
                        bulk,
                    );
            }
        }
        if py || y + 1 < self.grid.ny {
            let neighbor = self
                .grid
                .index(x, neighbor_index(y, self.grid.ny, 1, py), z);
            if self.is_active(neighbor) {
                energy += 0.5
                    * Self::dmi_face_energy_with_coefficients(
                        value(flat),
                        value(neighbor),
                        1,
                        sy,
                        interfacial,
                        rotated,
                        bulk,
                    );
            }
        }
        if py || y > 0 {
            let neighbor = self
                .grid
                .index(x, neighbor_index(y, self.grid.ny, -1, py), z);
            if self.is_active(neighbor) {
                energy += 0.5
                    * Self::dmi_face_energy_with_coefficients(
                        value(neighbor),
                        value(flat),
                        1,
                        sy,
                        interfacial,
                        rotated,
                        bulk,
                    );
            }
        }
        if pz || z + 1 < self.grid.nz {
            let neighbor = self
                .grid
                .index(x, y, neighbor_index(z, self.grid.nz, 1, pz));
            if self.is_active(neighbor) {
                energy += 0.5
                    * Self::dmi_face_energy_with_coefficients(
                        value(flat),
                        value(neighbor),
                        2,
                        sz,
                        interfacial,
                        rotated,
                        bulk,
                    );
            }
        }
        if pz || z > 0 {
            let neighbor = self
                .grid
                .index(x, y, neighbor_index(z, self.grid.nz, -1, pz));
            if self.is_active(neighbor) {
                energy += 0.5
                    * Self::dmi_face_energy_with_coefficients(
                        value(neighbor),
                        value(flat),
                        2,
                        sz,
                        interfacial,
                        rotated,
                        bulk,
                    );
            }
        }
        energy
    }

    fn dmi_face_energy_with_coefficients(
        left: Vector3,
        right: Vector3,
        axis: usize,
        surface: f64,
        interfacial: f64,
        rotated: f64,
        bulk: f64,
    ) -> f64 {
        let average = [
            0.5 * (left[0] + right[0]),
            0.5 * (left[1] + right[1]),
            0.5 * (left[2] + right[2]),
        ];
        let jump = [right[0] - left[0], right[1] - left[1], right[2] - left[2]];
        let density_integral = match axis {
            0 => {
                interfacial * (average[2] * jump[0] - average[0] * jump[2])
                    + rotated * (average[2] * jump[0] - average[0] * jump[2])
                    + bulk * (average[2] * jump[1] - average[1] * jump[2])
            }
            1 => {
                interfacial * (average[2] * jump[1] - average[1] * jump[2])
                    + rotated * (average[0] * jump[1] - average[1] * jump[0])
                    + bulk * (average[0] * jump[2] - average[2] * jump[0])
            }
            2 => bulk * (average[1] * jump[0] - average[0] * jump[1]),
            _ => unreachable!("DMI face axis must be x, y, or z"),
        };
        surface * density_integral
    }

    fn dmi_boundary_faces(&self, flat: usize) -> [bool; 6] {
        let x = flat % self.grid.nx;
        let y = (flat / self.grid.nx) % self.grid.ny;
        let z = flat / (self.grid.nx * self.grid.ny);
        let px = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let py = matches!(self.boundary_policy.y, AxisBoundary::Periodic);
        let pz = matches!(self.boundary_policy.z, AxisBoundary::Periodic);
        let xp = self
            .grid
            .index(neighbor_index(x, self.grid.nx, 1, px), y, z);
        let xm = self
            .grid
            .index(neighbor_index(x, self.grid.nx, -1, px), y, z);
        let yp = self
            .grid
            .index(x, neighbor_index(y, self.grid.ny, 1, py), z);
        let ym = self
            .grid
            .index(x, neighbor_index(y, self.grid.ny, -1, py), z);
        let zp = self
            .grid
            .index(x, y, neighbor_index(z, self.grid.nz, 1, pz));
        let zm = self
            .grid
            .index(x, y, neighbor_index(z, self.grid.nz, -1, pz));
        [
            (!px && x + 1 == self.grid.nx) || !self.is_active(xp),
            (!px && x == 0) || !self.is_active(xm),
            (!py && y + 1 == self.grid.ny) || !self.is_active(yp),
            (!py && y == 0) || !self.is_active(ym),
            (!pz && z + 1 == self.grid.nz) || !self.is_active(zp),
            (!pz && z == 0) || !self.is_active(zm),
        ]
    }

    fn interfacial_dmi_boundary_correction(
        &self,
        flat: usize,
        magnetization: Vector3,
        d: f64,
        ms: f64,
    ) -> Vector3 {
        let [xp, xm, yp, ym, _, _] = self.dmi_boundary_faces(flat);
        let qx = d / (MU0 * ms.max(1e-30) * self.cell_size.dx);
        let qy = d / (MU0 * ms.max(1e-30) * self.cell_size.dy);
        let mut correction = [0.0, 0.0, 0.0];
        if xp {
            correction[0] -= qx * magnetization[2];
            correction[2] += qx * magnetization[0];
        }
        if xm {
            correction[0] += qx * magnetization[2];
            correction[2] -= qx * magnetization[0];
        }
        if yp {
            correction[1] -= qy * magnetization[2];
            correction[2] += qy * magnetization[1];
        }
        if ym {
            correction[1] += qy * magnetization[2];
            correction[2] -= qy * magnetization[1];
        }
        correction
    }

    fn rotated_interfacial_dmi_boundary_correction(
        &self,
        flat: usize,
        magnetization: Vector3,
        d: f64,
        ms: f64,
    ) -> Vector3 {
        let [xp, xm, yp, ym, _, _] = self.dmi_boundary_faces(flat);
        let qx = d / (MU0 * ms.max(1e-30) * self.cell_size.dx);
        let qy = d / (MU0 * ms.max(1e-30) * self.cell_size.dy);
        let mut correction = [0.0, 0.0, 0.0];
        if xp {
            correction[0] -= qx * magnetization[2];
            correction[2] += qx * magnetization[0];
        }
        if xm {
            correction[0] += qx * magnetization[2];
            correction[2] -= qx * magnetization[0];
        }
        if yp {
            correction[0] += qy * magnetization[1];
            correction[1] -= qy * magnetization[0];
        }
        if ym {
            correction[0] -= qy * magnetization[1];
            correction[1] += qy * magnetization[0];
        }
        correction
    }

    fn bulk_dmi_boundary_correction(
        &self,
        flat: usize,
        magnetization: Vector3,
        d: f64,
        ms: f64,
    ) -> Vector3 {
        let [xp, xm, yp, ym, zp, zm] = self.dmi_boundary_faces(flat);
        let factor = 1.0 / (MU0 * ms.max(1e-30));
        let qx = d * factor / self.cell_size.dx;
        let qy = d * factor / self.cell_size.dy;
        let qz = d * factor / self.cell_size.dz;
        let mut correction = [0.0, 0.0, 0.0];
        if xp {
            correction[1] -= qx * magnetization[2];
            correction[2] += qx * magnetization[1];
        }
        if xm {
            correction[1] += qx * magnetization[2];
            correction[2] -= qx * magnetization[1];
        }
        if yp {
            correction[0] += qy * magnetization[2];
            correction[2] -= qy * magnetization[0];
        }
        if ym {
            correction[0] -= qy * magnetization[2];
            correction[2] += qy * magnetization[0];
        }
        if zp {
            correction[0] -= qz * magnetization[1];
            correction[1] += qz * magnetization[0];
        }
        if zm {
            correction[0] += qz * magnetization[1];
            correction[1] -= qz * magnetization[0];
        }
        correction
    }

    pub fn interfacial_dmi_field(&self, magnetization: &[Vector3]) -> Vec<Vector3> {
        if !self.has_interfacial_dmi() {
            return zero_vectors(self.grid.cell_count());
        }
        if self.uses_curvilinear_interfacial_dmi() {
            let compute = |flat: usize| {
                self.curvilinear_interfacial_dmi_field_at(&|idx| magnetization[idx], flat)
            };
            #[cfg(feature = "parallel")]
            {
                return (0..self.grid.cell_count())
                    .into_par_iter()
                    .map(compute)
                    .collect();
            }
            #[cfg(not(feature = "parallel"))]
            {
                return (0..self.grid.cell_count()).map(compute).collect();
            }
        }
        let d = match self.terms.interfacial_dmi {
            Some(d) if d.abs() > 0.0 => d,
            _ => return zero_vectors(self.grid.cell_count()),
        };
        let nx = self.grid.nx;
        let ny = self.grid.ny;
        let _nz = self.grid.nz;
        let dx = self.cell_size.dx;
        let dy = self.cell_size.dy;
        let px = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let py = matches!(self.boundary_policy.y, AxisBoundary::Periodic);

        (0..self.grid.cell_count())
            .map(|flat| {
                if !self.is_active(flat) {
                    return [0.0, 0.0, 0.0];
                }
                let ms = self.ms_at(flat);
                if ms <= 0.0 {
                    return [0.0, 0.0, 0.0];
                }
                let pf = 2.0 * d / (MU0 * ms);
                let x = flat % nx;
                let y = (flat / nx) % ny;
                let z = flat / (nx * ny);
                let center = magnetization[flat];
                let sample = |neighbor: usize| {
                    if self.is_active(neighbor) {
                        magnetization[neighbor]
                    } else {
                        center
                    }
                };

                let xp = sample(self.grid.index(neighbor_index(x, nx, 1, px), y, z));
                let xm = sample(self.grid.index(neighbor_index(x, nx, -1, px), y, z));
                let yp = sample(self.grid.index(x, neighbor_index(y, ny, 1, py), z));
                let ym = sample(self.grid.index(x, neighbor_index(y, ny, -1, py), z));

                let dx_mz = (xp[2] - xm[2]) / (2.0 * dx);
                let dy_mz = (yp[2] - ym[2]) / (2.0 * dy);
                let dx_mx = (xp[0] - xm[0]) / (2.0 * dx);
                let dy_my = (yp[1] - ym[1]) / (2.0 * dy);

                let boundary = self.interfacial_dmi_boundary_correction(flat, center, d, ms);
                [
                    pf * dx_mz + boundary[0],
                    pf * dy_mz + boundary[1],
                    -pf * (dx_mx + dy_my) + boundary[2],
                ]
            })
            .collect()
    }

    pub fn rotated_interfacial_dmi_field(&self, magnetization: &[Vector3]) -> Vec<Vector3> {
        let d = match self.terms.rotated_interfacial_dmi {
            Some(d) if d.abs() > 0.0 => d,
            _ => return zero_vectors(self.grid.cell_count()),
        };
        let nx = self.grid.nx;
        let ny = self.grid.ny;
        let dx = self.cell_size.dx;
        let dy = self.cell_size.dy;
        let px = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let py = matches!(self.boundary_policy.y, AxisBoundary::Periodic);

        (0..self.grid.cell_count())
            .map(|flat| {
                if !self.is_active(flat) {
                    return [0.0, 0.0, 0.0];
                }
                let ms = self.ms_at(flat);
                if ms <= 0.0 {
                    return [0.0, 0.0, 0.0];
                }
                let pf = 2.0 * d / (MU0 * ms);
                let x = flat % nx;
                let y = (flat / nx) % ny;
                let z = flat / (nx * ny);
                let center = magnetization[flat];
                let sample = |neighbor: usize| {
                    if self.is_active(neighbor) {
                        magnetization[neighbor]
                    } else {
                        center
                    }
                };

                let xp = sample(self.grid.index(neighbor_index(x, nx, 1, px), y, z));
                let xm = sample(self.grid.index(neighbor_index(x, nx, -1, px), y, z));
                let yp = sample(self.grid.index(x, neighbor_index(y, ny, 1, py), z));
                let ym = sample(self.grid.index(x, neighbor_index(y, ny, -1, py), z));

                let dx_mz = (xp[2] - xm[2]) / (2.0 * dx);
                let dy_my = (yp[1] - ym[1]) / (2.0 * dy);
                let dy_mx = (yp[0] - ym[0]) / (2.0 * dy);
                let dx_mx = (xp[0] - xm[0]) / (2.0 * dx);
                let boundary =
                    self.rotated_interfacial_dmi_boundary_correction(flat, center, d, ms);

                [
                    pf * (dx_mz - dy_my) + boundary[0],
                    pf * dy_mx + boundary[1],
                    -pf * dx_mx + boundary[2],
                ]
            })
            .collect()
    }

    pub fn bulk_dmi_field(&self, magnetization: &[Vector3]) -> Vec<Vector3> {
        let d = match self.terms.bulk_dmi {
            Some(d) if d.abs() > 0.0 => d,
            _ => return zero_vectors(self.grid.cell_count()),
        };
        let nx = self.grid.nx;
        let ny = self.grid.ny;
        let nz = self.grid.nz;
        let dx = self.cell_size.dx;
        let dy = self.cell_size.dy;
        let dz = self.cell_size.dz;
        let px = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let py = matches!(self.boundary_policy.y, AxisBoundary::Periodic);
        let pz = matches!(self.boundary_policy.z, AxisBoundary::Periodic);

        (0..self.grid.cell_count())
            .map(|flat| {
                if !self.is_active(flat) {
                    return [0.0, 0.0, 0.0];
                }
                let ms = self.ms_at(flat);
                if ms <= 0.0 {
                    return [0.0, 0.0, 0.0];
                }
                let pf = -2.0 * d / (MU0 * ms);
                let x = flat % nx;
                let y = (flat / nx) % ny;
                let z = flat / (nx * ny);
                let center = magnetization[flat];
                let sample = |neighbor: usize| {
                    if self.is_active(neighbor) {
                        magnetization[neighbor]
                    } else {
                        center
                    }
                };

                let xp = sample(self.grid.index(neighbor_index(x, nx, 1, px), y, z));
                let xm = sample(self.grid.index(neighbor_index(x, nx, -1, px), y, z));
                let yp = sample(self.grid.index(x, neighbor_index(y, ny, 1, py), z));
                let ym = sample(self.grid.index(x, neighbor_index(y, ny, -1, py), z));
                let zp = sample(self.grid.index(x, y, neighbor_index(z, nz, 1, pz)));
                let zm = sample(self.grid.index(x, y, neighbor_index(z, nz, -1, pz)));

                let curl_x = (yp[2] - ym[2]) / (2.0 * dy) - (zp[1] - zm[1]) / (2.0 * dz);
                let curl_y = (zp[0] - zm[0]) / (2.0 * dz) - (xp[2] - xm[2]) / (2.0 * dx);
                let curl_z = (xp[1] - xm[1]) / (2.0 * dx) - (yp[0] - ym[0]) / (2.0 * dy);

                let boundary = self.bulk_dmi_boundary_correction(flat, center, d, ms);
                [
                    pf * curl_x + boundary[0],
                    pf * curl_y + boundary[1],
                    pf * curl_z + boundary[2],
                ]
            })
            .collect()
    }

    pub(crate) fn interfacial_dmi_field_add_into_soa(
        &self,
        magnetization: &VectorFieldSoA,
        h_eff: &mut VectorFieldSoA,
    ) {
        if !self.has_interfacial_dmi() {
            return;
        }
        if self.uses_curvilinear_interfacial_dmi() {
            let value = |idx: usize| [magnetization.x[idx], magnetization.y[idx], magnetization.z[idx]];
            for flat in 0..self.grid.cell_count() {
                let h = self.curvilinear_interfacial_dmi_field_at(&value, flat);
                h_eff.x[flat] += h[0];
                h_eff.y[flat] += h[1];
                h_eff.z[flat] += h[2];
            }
            return;
        }
        let d = match self.terms.interfacial_dmi {
            Some(d) if d.abs() > 0.0 => d,
            _ => return,
        };
        let nx = self.grid.nx;
        let ny = self.grid.ny;
        let dx = self.cell_size.dx;
        let dy = self.cell_size.dy;
        let grid = self.grid;
        let bpx = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let bpy = matches!(self.boundary_policy.y, AxisBoundary::Periodic);

        for flat in 0..grid.cell_count() {
            if !self.is_active(flat) {
                continue;
            }
            let ms = self.ms_at(flat);
            if ms <= 0.0 {
                continue;
            }
            let pf = 2.0 * d / (MU0 * ms);
            let x = flat % nx;
            let y = (flat / nx) % ny;
            let z = flat / (nx * ny);
            let sample = |neighbor: usize| {
                if self.is_active(neighbor) {
                    neighbor
                } else {
                    flat
                }
            };

            let xp = sample(grid.index(neighbor_index(x, nx, 1, bpx), y, z));
            let xm = sample(grid.index(neighbor_index(x, nx, -1, bpx), y, z));
            let yp = sample(grid.index(x, neighbor_index(y, ny, 1, bpy), z));
            let ym = sample(grid.index(x, neighbor_index(y, ny, -1, bpy), z));

            let dx_mz = (magnetization.z[xp] - magnetization.z[xm]) / (2.0 * dx);
            let dy_mz = (magnetization.z[yp] - magnetization.z[ym]) / (2.0 * dy);
            let dx_mx = (magnetization.x[xp] - magnetization.x[xm]) / (2.0 * dx);
            let dy_my = (magnetization.y[yp] - magnetization.y[ym]) / (2.0 * dy);

            let boundary = self.interfacial_dmi_boundary_correction(
                flat,
                [
                    magnetization.x[flat],
                    magnetization.y[flat],
                    magnetization.z[flat],
                ],
                d,
                ms,
            );
            h_eff.x[flat] += pf * dx_mz;
            h_eff.y[flat] += pf * dy_mz;
            h_eff.z[flat] += -pf * (dx_mx + dy_my);
            h_eff.x[flat] += boundary[0];
            h_eff.y[flat] += boundary[1];
            h_eff.z[flat] += boundary[2];
        }
    }

    pub(crate) fn bulk_dmi_field_add_into_soa(
        &self,
        magnetization: &VectorFieldSoA,
        h_eff: &mut VectorFieldSoA,
    ) {
        let d = match self.terms.bulk_dmi {
            Some(d) if d.abs() > 0.0 => d,
            _ => return,
        };
        let nx = self.grid.nx;
        let ny = self.grid.ny;
        let nz = self.grid.nz;
        let dx = self.cell_size.dx;
        let dy = self.cell_size.dy;
        let dz = self.cell_size.dz;
        let grid = self.grid;
        let bpx = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let bpy = matches!(self.boundary_policy.y, AxisBoundary::Periodic);
        let bpz = matches!(self.boundary_policy.z, AxisBoundary::Periodic);

        for flat in 0..grid.cell_count() {
            if !self.is_active(flat) {
                continue;
            }
            let ms = self.ms_at(flat);
            if ms <= 0.0 {
                continue;
            }
            let pf = -2.0 * d / (MU0 * ms);
            let x = flat % nx;
            let y = (flat / nx) % ny;
            let z = flat / (nx * ny);
            let sample = |neighbor: usize| {
                if self.is_active(neighbor) {
                    neighbor
                } else {
                    flat
                }
            };

            let xp = sample(grid.index(neighbor_index(x, nx, 1, bpx), y, z));
            let xm = sample(grid.index(neighbor_index(x, nx, -1, bpx), y, z));
            let yp = sample(grid.index(x, neighbor_index(y, ny, 1, bpy), z));
            let ym = sample(grid.index(x, neighbor_index(y, ny, -1, bpy), z));
            let zp = sample(grid.index(x, y, neighbor_index(z, nz, 1, bpz)));
            let zm = sample(grid.index(x, y, neighbor_index(z, nz, -1, bpz)));

            let curl_x = (magnetization.z[yp] - magnetization.z[ym]) / (2.0 * dy)
                - (magnetization.y[zp] - magnetization.y[zm]) / (2.0 * dz);
            let curl_y = (magnetization.x[zp] - magnetization.x[zm]) / (2.0 * dz)
                - (magnetization.z[xp] - magnetization.z[xm]) / (2.0 * dx);
            let curl_z = (magnetization.y[xp] - magnetization.y[xm]) / (2.0 * dx)
                - (magnetization.x[yp] - magnetization.x[ym]) / (2.0 * dy);

            let boundary = self.bulk_dmi_boundary_correction(
                flat,
                [
                    magnetization.x[flat],
                    magnetization.y[flat],
                    magnetization.z[flat],
                ],
                d,
                ms,
            );
            h_eff.x[flat] += pf * curl_x;
            h_eff.y[flat] += pf * curl_y;
            h_eff.z[flat] += pf * curl_z;
            h_eff.x[flat] += boundary[0];
            h_eff.y[flat] += boundary[1];
            h_eff.z[flat] += boundary[2];
        }
    }

    pub(crate) fn rotated_interfacial_dmi_field_add_into_soa(
        &self,
        magnetization: &VectorFieldSoA,
        h_eff: &mut VectorFieldSoA,
    ) {
        let d = match self.terms.rotated_interfacial_dmi {
            Some(d) if d.abs() > 0.0 => d,
            _ => return,
        };
        let nx = self.grid.nx;
        let ny = self.grid.ny;
        let dx = self.cell_size.dx;
        let dy = self.cell_size.dy;
        let grid = self.grid;
        let bpx = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let bpy = matches!(self.boundary_policy.y, AxisBoundary::Periodic);

        for flat in 0..grid.cell_count() {
            if !self.is_active(flat) {
                continue;
            }
            let ms = self.ms_at(flat);
            if ms <= 0.0 {
                continue;
            }
            let pf = 2.0 * d / (MU0 * ms);
            let x = flat % nx;
            let y = (flat / nx) % ny;
            let z = flat / (nx * ny);
            let sample = |neighbor: usize| {
                if self.is_active(neighbor) {
                    neighbor
                } else {
                    flat
                }
            };

            let xp = sample(grid.index(neighbor_index(x, nx, 1, bpx), y, z));
            let xm = sample(grid.index(neighbor_index(x, nx, -1, bpx), y, z));
            let yp = sample(grid.index(x, neighbor_index(y, ny, 1, bpy), z));
            let ym = sample(grid.index(x, neighbor_index(y, ny, -1, bpy), z));
            let dx_mz = (magnetization.z[xp] - magnetization.z[xm]) / (2.0 * dx);
            let dy_my = (magnetization.y[yp] - magnetization.y[ym]) / (2.0 * dy);
            let dy_mx = (magnetization.x[yp] - magnetization.x[ym]) / (2.0 * dy);
            let dx_mx = (magnetization.x[xp] - magnetization.x[xm]) / (2.0 * dx);
            let boundary = self.rotated_interfacial_dmi_boundary_correction(
                flat,
                [
                    magnetization.x[flat],
                    magnetization.y[flat],
                    magnetization.z[flat],
                ],
                d,
                ms,
            );

            h_eff.x[flat] += pf * (dx_mz - dy_my) + boundary[0];
            h_eff.y[flat] += pf * dy_mx + boundary[1];
            h_eff.z[flat] += -pf * dx_mx + boundary[2];
        }
    }

    pub(crate) fn interfacial_dmi_field_add_into(
        &self,
        magnetization: &[Vector3],
        h_eff: &mut [Vector3],
    ) {
        if !self.has_interfacial_dmi() {
            return;
        }
        if self.uses_curvilinear_interfacial_dmi() {
            let compute = |flat: usize, h: &mut Vector3| {
                let dh = self.curvilinear_interfacial_dmi_field_at(&|idx| magnetization[idx], flat);
                h[0] += dh[0];
                h[1] += dh[1];
                h[2] += dh[2];
            };
            #[cfg(feature = "parallel")]
            {
                h_eff.par_iter_mut().enumerate().for_each(|(flat, h)| {
                    compute(flat, h);
                });
                return;
            }
            #[cfg(not(feature = "parallel"))]
            {
                for flat in 0..self.grid.cell_count() {
                    compute(flat, &mut h_eff[flat]);
                }
                return;
            }
        }
        let d = match self.terms.interfacial_dmi {
            Some(d) if d.abs() > 0.0 => d,
            _ => return,
        };
        let nx = self.grid.nx;
        let ny = self.grid.ny;
        let dx = self.cell_size.dx;
        let dy = self.cell_size.dy;
        let grid = self.grid;
        let bpx = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let bpy = matches!(self.boundary_policy.y, AxisBoundary::Periodic);

        let compute = |flat: usize, h: &mut Vector3| {
            if !self.is_active(flat) {
                return;
            }
            let ms = self.ms_at(flat);
            if ms <= 0.0 {
                return;
            }
            let pf = 2.0 * d / (MU0 * ms);
            let x = flat % nx;
            let y = (flat / nx) % ny;
            let z = flat / (nx * ny);
            let center = magnetization[flat];
            let sample = |neighbor: usize| {
                if self.is_active(neighbor) {
                    magnetization[neighbor]
                } else {
                    center
                }
            };

            let xp = sample(grid.index(neighbor_index(x, nx, 1, bpx), y, z));
            let xm = sample(grid.index(neighbor_index(x, nx, -1, bpx), y, z));
            let yp = sample(grid.index(x, neighbor_index(y, ny, 1, bpy), z));
            let ym = sample(grid.index(x, neighbor_index(y, ny, -1, bpy), z));

            let dx_mz = (xp[2] - xm[2]) / (2.0 * dx);
            let dy_mz = (yp[2] - ym[2]) / (2.0 * dy);
            let dx_mx = (xp[0] - xm[0]) / (2.0 * dx);
            let dy_my = (yp[1] - ym[1]) / (2.0 * dy);

            let boundary = self.interfacial_dmi_boundary_correction(flat, center, d, ms);
            h[0] += pf * dx_mz;
            h[1] += pf * dy_mz;
            h[2] += -pf * (dx_mx + dy_my);
            h[0] += boundary[0];
            h[1] += boundary[1];
            h[2] += boundary[2];
        };

        #[cfg(feature = "parallel")]
        {
            h_eff.par_iter_mut().enumerate().for_each(|(flat, h)| {
                compute(flat, h);
            });
        }
        #[cfg(not(feature = "parallel"))]
        {
            for flat in 0..grid.cell_count() {
                compute(flat, &mut h_eff[flat]);
            }
        }
    }

    pub(crate) fn bulk_dmi_field_add_into(&self, magnetization: &[Vector3], h_eff: &mut [Vector3]) {
        let d = match self.terms.bulk_dmi {
            Some(d) if d.abs() > 0.0 => d,
            _ => return,
        };
        let nx = self.grid.nx;
        let ny = self.grid.ny;
        let nz = self.grid.nz;
        let dx = self.cell_size.dx;
        let dy = self.cell_size.dy;
        let dz = self.cell_size.dz;
        let grid = self.grid;
        let bpx = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let bpy = matches!(self.boundary_policy.y, AxisBoundary::Periodic);
        let bpz = matches!(self.boundary_policy.z, AxisBoundary::Periodic);

        let compute = |flat: usize, h: &mut Vector3| {
            if !self.is_active(flat) {
                return;
            }
            let ms = self.ms_at(flat);
            if ms <= 0.0 {
                return;
            }
            let pf = -2.0 * d / (MU0 * ms);
            let x = flat % nx;
            let y = (flat / nx) % ny;
            let z = flat / (nx * ny);
            let center = magnetization[flat];
            let sample = |neighbor: usize| {
                if self.is_active(neighbor) {
                    magnetization[neighbor]
                } else {
                    center
                }
            };

            let xp = sample(grid.index(neighbor_index(x, nx, 1, bpx), y, z));
            let xm = sample(grid.index(neighbor_index(x, nx, -1, bpx), y, z));
            let yp = sample(grid.index(x, neighbor_index(y, ny, 1, bpy), z));
            let ym = sample(grid.index(x, neighbor_index(y, ny, -1, bpy), z));
            let zp = sample(grid.index(x, y, neighbor_index(z, nz, 1, bpz)));
            let zm = sample(grid.index(x, y, neighbor_index(z, nz, -1, bpz)));

            let curl_x = (yp[2] - ym[2]) / (2.0 * dy) - (zp[1] - zm[1]) / (2.0 * dz);
            let curl_y = (zp[0] - zm[0]) / (2.0 * dz) - (xp[2] - xm[2]) / (2.0 * dx);
            let curl_z = (xp[1] - xm[1]) / (2.0 * dx) - (yp[0] - ym[0]) / (2.0 * dy);

            let boundary = self.bulk_dmi_boundary_correction(flat, center, d, ms);
            h[0] += pf * curl_x;
            h[1] += pf * curl_y;
            h[2] += pf * curl_z;
            h[0] += boundary[0];
            h[1] += boundary[1];
            h[2] += boundary[2];
        };

        #[cfg(feature = "parallel")]
        {
            h_eff.par_iter_mut().enumerate().for_each(|(flat, h)| {
                compute(flat, h);
            });
        }
        #[cfg(not(feature = "parallel"))]
        {
            for flat in 0..grid.cell_count() {
                compute(flat, &mut h_eff[flat]);
            }
        }
    }

    pub(crate) fn rotated_interfacial_dmi_field_add_into(
        &self,
        magnetization: &[Vector3],
        h_eff: &mut [Vector3],
    ) {
        let d = match self.terms.rotated_interfacial_dmi {
            Some(d) if d.abs() > 0.0 => d,
            _ => return,
        };
        let nx = self.grid.nx;
        let ny = self.grid.ny;
        let dx = self.cell_size.dx;
        let dy = self.cell_size.dy;
        let grid = self.grid;
        let bpx = matches!(self.boundary_policy.x, AxisBoundary::Periodic);
        let bpy = matches!(self.boundary_policy.y, AxisBoundary::Periodic);

        let compute = |flat: usize, h: &mut Vector3| {
            if !self.is_active(flat) {
                return;
            }
            let ms = self.ms_at(flat);
            if ms <= 0.0 {
                return;
            }
            let pf = 2.0 * d / (MU0 * ms);
            let x = flat % nx;
            let y = (flat / nx) % ny;
            let z = flat / (nx * ny);
            let center = magnetization[flat];
            let sample = |neighbor: usize| {
                if self.is_active(neighbor) {
                    magnetization[neighbor]
                } else {
                    center
                }
            };

            let xp = sample(grid.index(neighbor_index(x, nx, 1, bpx), y, z));
            let xm = sample(grid.index(neighbor_index(x, nx, -1, bpx), y, z));
            let yp = sample(grid.index(x, neighbor_index(y, ny, 1, bpy), z));
            let ym = sample(grid.index(x, neighbor_index(y, ny, -1, bpy), z));
            let dx_mz = (xp[2] - xm[2]) / (2.0 * dx);
            let dy_my = (yp[1] - ym[1]) / (2.0 * dy);
            let dy_mx = (yp[0] - ym[0]) / (2.0 * dy);
            let dx_mx = (xp[0] - xm[0]) / (2.0 * dx);
            let boundary = self.rotated_interfacial_dmi_boundary_correction(flat, center, d, ms);

            h[0] += pf * (dx_mz - dy_my) + boundary[0];
            h[1] += pf * dy_mx + boundary[1];
            h[2] += -pf * dx_mx + boundary[2];
        };

        #[cfg(feature = "parallel")]
        {
            h_eff.par_iter_mut().enumerate().for_each(|(flat, h)| {
                compute(flat, h);
            });
        }
        #[cfg(not(feature = "parallel"))]
        {
            for flat in 0..grid.cell_count() {
                compute(flat, &mut h_eff[flat]);
            }
        }
    }
}

#[cfg(test)]
mod curvilinear_dmi_tests {
    use super::*;
    use crate::{
        CellSize, DmiCutCellGeometry, EffectiveFieldTerms, FdmBoundaryPolicy, GridShape, LlgConfig,
        MaterialParameters, TimeIntegrator,
    };

    #[test]
    fn bond_moriya_matches_legacy_z_normal_across_mask_and_boundaries() {
        let grid = GridShape::new(5, 4, 2).expect("valid grid");
        let cell_size = CellSize::new(2.0e-9, 2.5e-9, 3.0e-9).expect("valid cell size");
        let material = MaterialParameters::new(8.0e5, 1.3e-11, 0.02).expect("valid material");
        let dynamics = LlgConfig::new(2.211e5, TimeIntegrator::Heun).expect("valid dynamics");
        let d = 1.8e-3;
        let mut mask = vec![true; grid.cell_count()];
        mask[grid.index(0, 0, 0)] = false;
        mask[grid.index(2, 1, 1)] = false;
        mask[grid.index(4, 3, 0)] = false;

        let terms = EffectiveFieldTerms {
            exchange: false,
            demag: false,
            interfacial_dmi: Some(d),
            ..Default::default()
        };
        let legacy = ExchangeLlgProblem::with_terms_and_mask(
            grid,
            cell_size,
            material,
            dynamics.clone(),
            terms.clone(),
            Some(mask.clone()),
        )
        .expect("legacy problem");
        let bond = ExchangeLlgProblem::with_terms_and_mask(
            grid,
            cell_size,
            material,
            dynamics,
            terms,
            Some(mask),
        )
        .expect("bond problem")
        .with_dmi_fields(None, Some(vec![[0.0, 0.0, d]; grid.cell_count()]))
        .expect("dmi vector field");

        let m: Vec<Vector3> = (0..grid.cell_count())
            .map(|i| {
                let x = (i % 5) as f64;
                let y = ((i / 5) % 4) as f64;
                let z = (i / 20) as f64;
                let v = [
                    (0.4 * x + 0.2 * y + 0.1).sin(),
                    (0.3 * y - 0.5 * z + 0.7).cos(),
                    0.5 + 0.3 * (0.2 * x - 0.3 * y + 0.4 * z).sin(),
                ];
                let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                [v[0] / n, v[1] / n, v[2] / n]
            })
            .collect();

        let h_legacy = legacy.interfacial_dmi_field(&m);
        let h_bond = bond.interfacial_dmi_field(&m);
        let mut max_h = 0.0_f64;
        let mut max_diff = 0.0_f64;
        for (a, b) in h_legacy.iter().zip(&h_bond) {
            for c in 0..3 {
                max_h = max_h.max(a[c].abs());
                max_diff = max_diff.max((a[c] - b[c]).abs());
            }
        }
        assert!(max_h > 0.0);
        assert!(
            max_diff / max_h < 1e-14,
            "Bond-Moriya +z field must match legacy stencil + Rohart-Thiaville BC (rel diff = {})",
            max_diff / max_h
        );

        let e_legacy = legacy.dmi_energy_from_vectors(&m);
        let e_bond = bond.dmi_energy_from_vectors(&m);
        assert!(
            (e_legacy - e_bond).abs() <= 1e-14 * e_legacy.abs().max(1e-30),
            "Bond-Moriya +z energy must match legacy energy ({e_legacy} vs {e_bond})"
        );

        let mut soa_m = VectorFieldSoA::zeros(grid.cell_count());
        for (i, v) in m.iter().enumerate() {
            soa_m.x[i] = v[0];
            soa_m.y[i] = v[1];
            soa_m.z[i] = v[2];
        }
        let mut h_soa = VectorFieldSoA::zeros(grid.cell_count());
        bond.interfacial_dmi_field_add_into_soa(&soa_m, &mut h_soa);
        for (i, hb) in h_bond.iter().enumerate() {
            assert!((h_soa.x[i] - hb[0]).abs() <= 1e-14 * max_h);
            assert!((h_soa.y[i] - hb[1]).abs() <= 1e-14 * max_h);
            assert!((h_soa.z[i] - hb[2]).abs() <= 1e-14 * max_h);
        }
        let e_soa = bond.dmi_energy_from_soa(&soa_m);
        assert!((e_soa - e_bond).abs() <= 1e-14 * e_bond.abs().max(1e-30));
    }

    #[test]
    fn curvilinear_bond_moriya_with_cut_cell_is_strictly_variational() {
        let grid = GridShape::new(4, 4, 3).expect("valid grid");
        let cell_size = CellSize::new(2.0e-9, 2.0e-9, 2.0e-9).expect("valid cell size");
        let material = MaterialParameters::new(8.0e5, 1.3e-11, 0.02).expect("valid material");
        let dynamics = LlgConfig::new(2.211e5, TimeIntegrator::Heun).expect("valid dynamics");
        let n_cells = grid.cell_count();

        let mut d_vec = Vec::with_capacity(n_cells);
        let mut ms_field = Vec::with_capacity(n_cells);
        let mut vol_frac = vec![1.0; n_cells];
        let mut mask = vec![true; n_cells];
        for i in 0..n_cells {
            let x = (i % 4) as f64 - 1.5;
            let y = ((i / 4) % 4) as f64 - 1.5;
            let z = (i / 16) as f64 - 1.0;
            let r = (x * x + y * y + z * z).sqrt().max(0.5);
            let d_i = 1.5e-3 * (1.0 + 0.1 * x);
            d_vec.push([d_i * x / r, d_i * y / r, d_i * z / r]);
            ms_field.push(7.0e5 + 2.0e4 * (i % 5) as f64);
            if i == 0 {
                mask[i] = false;
                vol_frac[i] = 0.0;
            } else if i % 7 == 0 {
                vol_frac[i] = 0.55;
            }
        }
        let mut f_xp = vec![0.0; n_cells];
        let mut f_xm = vec![0.0; n_cells];
        let mut f_yp = vec![0.0; n_cells];
        let mut f_ym = vec![0.0; n_cells];
        let mut f_zp = vec![0.0; n_cells];
        let mut f_zm = vec![0.0; n_cells];
        for z in 0..3 {
            for y in 0..4 {
                for x in 0..4 {
                    let i = grid.index(x, y, z);
                    if !mask[i] {
                        continue;
                    }
                    if x + 1 < 4 {
                        let j = grid.index(x + 1, y, z);
                        if mask[j] {
                            let a = 0.5 * (vol_frac[i] + vol_frac[j]);
                            f_xp[i] = a;
                            f_xm[j] = a;
                        }
                    }
                    if y + 1 < 4 {
                        let j = grid.index(x, y + 1, z);
                        if mask[j] {
                            let a = 0.5 * (vol_frac[i] + vol_frac[j]);
                            f_yp[i] = a;
                            f_ym[j] = a;
                        }
                    }
                    if z + 1 < 3 {
                        let j = grid.index(x, y, z + 1);
                        if mask[j] {
                            let a = 0.5 * (vol_frac[i] + vol_frac[j]);
                            f_zp[i] = a;
                            f_zm[j] = a;
                        }
                    }
                }
            }
        }
        let cut_cell = DmiCutCellGeometry {
            volume_fraction: vol_frac.clone(),
            face_link_xp: f_xp,
            face_link_xm: f_xm,
            face_link_yp: f_yp,
            face_link_ym: f_ym,
            face_link_zp: f_zp,
            face_link_zm: f_zm,
        };
        let mut problem = ExchangeLlgProblem::with_terms_and_mask(
            grid,
            cell_size,
            material,
            dynamics,
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                ..Default::default()
            },
            Some(mask.clone()),
        )
        .expect("problem")
        .with_spatial_fields(Some(ms_field.clone()), None, None)
        .expect("ms_field")
        .with_dmi_fields(None, Some(d_vec))
        .expect("dmi_vec")
        .with_dmi_cut_cell_geometry(Some(cut_cell))
        .expect("cut_cell");
        problem.boundary_policy = FdmBoundaryPolicy::default();

        let m: Vec<Vector3> = (0..n_cells)
            .map(|i| {
                if !mask[i] {
                    return [0.0, 0.0, 0.0];
                }
                let f = i as f64;
                let v = [(0.37 * f).sin(), (0.53 * f + 0.4).cos(), 0.7 + 0.2 * (0.29 * f).sin()];
                let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                [v[0] / n, v[1] / n, v[2] / n]
            })
            .collect();
        let dm: Vec<Vector3> = (0..n_cells)
            .map(|i| {
                if !mask[i] {
                    return [0.0, 0.0, 0.0];
                }
                let f = i as f64;
                [(0.71 * f + 0.1).cos(), (0.43 * f - 0.3).sin(), (0.61 * f + 0.8).cos()]
            })
            .collect();

        let h = problem.interfacial_dmi_field(&m);
        let eps = 1e-6;
        let m_plus: Vec<Vector3> = m
            .iter()
            .zip(&dm)
            .map(|(a, b)| [a[0] + eps * b[0], a[1] + eps * b[1], a[2] + eps * b[2]])
            .collect();
        let m_minus: Vec<Vector3> = m
            .iter()
            .zip(&dm)
            .map(|(a, b)| [a[0] - eps * b[0], a[1] - eps * b[1], a[2] - eps * b[2]])
            .collect();
        let e_plus = problem.dmi_energy_from_vectors(&m_plus);
        let e_minus = problem.dmi_energy_from_vectors(&m_minus);
        let fd_deriv = (e_plus - e_minus) / (2.0 * eps);

        let v0 = cell_size.volume();
        let field_deriv: f64 = (0..n_cells)
            .filter(|&i| mask[i])
            .map(|i| {
                let h_dot_dm = h[i][0] * dm[i][0] + h[i][1] * dm[i][1] + h[i][2] * dm[i][2];
                -MU0 * ms_field[i] * vol_frac[i] * v0 * h_dot_dm
            })
            .sum();
        let rel_err = (fd_deriv - field_deriv).abs() / fd_deriv.abs().max(1e-30);
        assert!(
            rel_err < 1e-10,
            "curvilinear cut-cell Bond-Moriya H must match -dE/dm (rel_err = {rel_err})"
        );

        // Verify Euler energy density sum == total energy
        let density = problem.dmi_energy_density_from_vectors(&m);
        let sum_density_e: f64 = density.iter().sum::<f64>() * v0;
        let e0 = problem.dmi_energy_from_vectors(&m);
        assert!((sum_density_e - e0).abs() <= 1e-14 * e0.abs().max(1e-30));
    }
}
