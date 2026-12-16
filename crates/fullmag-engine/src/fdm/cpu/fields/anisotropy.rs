//! Uniaxial and cubic anisotropy realization for the FDM CPU reference lane.

use super::{
    add, anisotropy_energy_density_for_magnetization, cross, dot, norm, scale, zero_vectors,
    ExchangeLlgProblem, Vector3, VectorFieldSoA, MU0,
};

#[cfg(feature = "parallel")]
use rayon::prelude::*;

pub(super) struct PreparedUniaxialAnisotropy<'a> {
    pub(super) default_axis: Vector3,
    pub(super) default_ku1: f64,
    pub(super) default_ku2: f64,
    pub(super) ku1_field: Option<&'a [f64]>,
    pub(super) ku2_field: Option<&'a [f64]>,
    pub(super) axis_field: Option<&'a [Vector3]>,
}

impl<'a> PreparedUniaxialAnisotropy<'a> {
    #[inline]
    pub(super) fn params_at(&self, i: usize) -> (Vector3, f64, f64) {
        let axis = self.axis_field.map_or(self.default_axis, |f| f[i]);
        let ku1 = self.ku1_field.map_or(self.default_ku1, |f| f[i]);
        let ku2 = self.ku2_field.map_or(self.default_ku2, |f| f[i]);
        (axis, ku1, ku2)
    }

    #[inline]
    pub(super) fn field_at(&self, i: usize, m: Vector3, ms_safe: f64) -> Vector3 {
        let (u, ku1, ku2) = self.params_at(i);
        let m_dot_u = dot(m, u);
        let coeff = 2.0 * ku1 / (MU0 * ms_safe) * m_dot_u
            + 4.0 * ku2 / (MU0 * ms_safe) * m_dot_u * m_dot_u * m_dot_u;
        scale(u, coeff)
    }
}

impl ExchangeLlgProblem {
    pub(super) fn prepare_uniaxial_anisotropy(&self) -> Option<PreparedUniaxialAnisotropy<'_>> {
        if !self.has_uniaxial_anisotropy() {
            return None;
        }
        let (default_axis, default_ku1, default_ku2) =
            if let Some(ref uni) = self.terms.uniaxial_anisotropy {
                let n = norm(uni.axis).max(1e-30);
                (scale(uni.axis, 1.0 / n), uni.ku1, uni.ku2)
            } else {
                ([0.0, 0.0, 1.0], 0.0, 0.0)
            };
        Some(PreparedUniaxialAnisotropy {
            default_axis,
            default_ku1,
            default_ku2,
            ku1_field: self.ku1_field.as_deref(),
            ku2_field: self.ku2_field.as_deref(),
            axis_field: self.anisotropy_axis_field.as_deref(),
        })
    }

    /// Return the uniaxial and cubic contributions separately.  The solver
    /// uses their sum, while field materialization needs the canonical
    /// quantity split (`H_ani` versus `H_ani_cubic`).
    pub fn anisotropy_field_components(
        &self,
        magnetization: &[Vector3],
    ) -> (Vec<Vector3>, Vec<Vector3>) {
        let mut uniaxial = zero_vectors(self.grid.cell_count());
        let mut cubic = zero_vectors(self.grid.cell_count());
        let uni_prepared = self.prepare_uniaxial_anisotropy();
        if uni_prepared.is_none() && self.terms.cubic_anisotropy.is_none() {
            return (uniaxial, cubic);
        }
        for (i, m) in magnetization.iter().enumerate() {
            if !self.is_active(i) {
                continue;
            }
            let ms = self.ms_at(i);
            if ms <= 0.0 {
                continue;
            }
            if let Some(ref uni) = uni_prepared {
                uniaxial[i] = uni.field_at(i, *m, ms);
            }
            if let Some(ref cub) = self.terms.cubic_anisotropy {
                let n1 = norm(cub.axis1).max(1e-30);
                let n2 = norm(cub.axis2).max(1e-30);
                let c1 = scale(cub.axis1, 1.0 / n1);
                let c2 = scale(cub.axis2, 1.0 / n2);
                let c3 = cross(c1, c2);
                let m1 = dot(*m, c1);
                let m2 = dot(*m, c2);
                let m3 = dot(*m, c3);
                let sigma = m1 * m1 * m2 * m2 + m2 * m2 * m3 * m3 + m1 * m1 * m3 * m3;
                let pf = 2.0 / (MU0 * ms);
                let g1 = -pf
                    * (cub.kc1 * m1 * (m2 * m2 + m3 * m3)
                        + cub.kc2 * m1 * m2 * m2 * m3 * m3
                        + 2.0 * cub.kc3 * sigma * m1 * (m2 * m2 + m3 * m3));
                let g2 = -pf
                    * (cub.kc1 * m2 * (m1 * m1 + m3 * m3)
                        + cub.kc2 * m2 * m1 * m1 * m3 * m3
                        + 2.0 * cub.kc3 * sigma * m2 * (m1 * m1 + m3 * m3));
                let g3 = -pf
                    * (cub.kc1 * m3 * (m1 * m1 + m2 * m2)
                        + cub.kc2 * m3 * m1 * m1 * m2 * m2
                        + 2.0 * cub.kc3 * sigma * m3 * (m1 * m1 + m2 * m2));
                cubic[i] = add(add(scale(c1, g1), scale(c2, g2)), scale(c3, g3));
            }
        }
        (uniaxial, cubic)
    }

    pub fn anisotropy_field(&self, magnetization: &[Vector3]) -> Vec<Vector3> {
        let (uniaxial, cubic) = self.anisotropy_field_components(magnetization);
        uniaxial
            .into_iter()
            .zip(cubic)
            .map(|(uniaxial, cubic)| add(uniaxial, cubic))
            .collect()
    }

    pub(crate) fn anisotropy_energy(&self, magnetization: &[Vector3]) -> f64 {
        let cell_volume = self.cell_size.volume();
        self.anisotropy_energy_density_from_vectors(magnetization)
            .into_iter()
            .map(|density| density * cell_volume)
            .sum()
    }

    pub(crate) fn anisotropy_energy_from_soa(&self, magnetization: &VectorFieldSoA) -> f64 {
        let uni_prepared = self.prepare_uniaxial_anisotropy();
        let cub_data = self.terms.cubic_anisotropy.as_ref().map(|cub| {
            let n1 = norm(cub.axis1).max(1e-30);
            let n2 = norm(cub.axis2).max(1e-30);
            let c1 = scale(cub.axis1, 1.0 / n1);
            let c2 = scale(cub.axis2, 1.0 / n2);
            (c1, c2, cross(c1, c2), cub.kc1, cub.kc2, cub.kc3)
        });
        let cell_volume = self.cell_size.volume();

        (0..magnetization.len())
            .filter(|&i| self.is_magnetic_cell(i))
            .map(|i| {
                let m = [magnetization.x[i], magnetization.y[i], magnetization.z[i]];
                let uni_data = uni_prepared.as_ref().map(|uni| uni.params_at(i));
                anisotropy_energy_density_for_magnetization(m, uni_data, cub_data) * cell_volume
            })
            .sum()
    }

    pub(crate) fn anisotropy_field_add_into_soa(
        &self,
        magnetization: &VectorFieldSoA,
        h_eff: &mut VectorFieldSoA,
    ) {
        let uni_prepared = self.prepare_uniaxial_anisotropy();
        let has_cub = self.terms.cubic_anisotropy.is_some();
        if uni_prepared.is_none() && !has_cub {
            return;
        }

        let cub_data = self.terms.cubic_anisotropy.as_ref().map(|cub| {
            let n1 = norm(cub.axis1).max(1e-30);
            let n2 = norm(cub.axis2).max(1e-30);
            let c1 = scale(cub.axis1, 1.0 / n1);
            let c2 = scale(cub.axis2, 1.0 / n2);
            let c3 = cross(c1, c2);
            (c1, c2, c3, cub.kc1, cub.kc2, cub.kc3)
        });

        for i in 0..magnetization.len() {
            if !self.is_active(i) {
                continue;
            }
            let ms = self.ms_at(i);
            if ms <= 0.0 {
                continue;
            }
            let mx = magnetization.x[i];
            let my = magnetization.y[i];
            let mz = magnetization.z[i];

            if let Some(ref uni) = uni_prepared {
                let f = uni.field_at(i, [mx, my, mz], ms);
                h_eff.x[i] += f[0];
                h_eff.y[i] += f[1];
                h_eff.z[i] += f[2];
            }
            if let Some((c1, c2, c3, kc1, kc2, kc3)) = &cub_data {
                let m1 = mx * c1[0] + my * c1[1] + mz * c1[2];
                let m2 = mx * c2[0] + my * c2[1] + mz * c2[2];
                let m3 = mx * c3[0] + my * c3[1] + mz * c3[2];
                let sigma = m1 * m1 * m2 * m2 + m2 * m2 * m3 * m3 + m1 * m1 * m3 * m3;
                let pf = 2.0 / (MU0 * ms);
                let g1 = -pf
                    * (kc1 * m1 * (m2 * m2 + m3 * m3)
                        + kc2 * m1 * m2 * m2 * m3 * m3
                        + 2.0 * kc3 * sigma * m1 * (m2 * m2 + m3 * m3));
                let g2 = -pf
                    * (kc1 * m2 * (m1 * m1 + m3 * m3)
                        + kc2 * m2 * m1 * m1 * m3 * m3
                        + 2.0 * kc3 * sigma * m2 * (m1 * m1 + m3 * m3));
                let g3 = -pf
                    * (kc1 * m3 * (m1 * m1 + m2 * m2)
                        + kc2 * m3 * m1 * m1 * m2 * m2
                        + 2.0 * kc3 * sigma * m3 * (m1 * m1 + m2 * m2));
                h_eff.x[i] += c1[0] * g1 + c2[0] * g2 + c3[0] * g3;
                h_eff.y[i] += c1[1] * g1 + c2[1] * g2 + c3[1] * g3;
                h_eff.z[i] += c1[2] * g1 + c2[2] * g2 + c3[2] * g3;
            }
        }
    }

    pub(crate) fn anisotropy_field_add_into(
        &self,
        magnetization: &[Vector3],
        h_eff: &mut [Vector3],
    ) {
        let uni_prepared = self.prepare_uniaxial_anisotropy();
        let has_cub = self.terms.cubic_anisotropy.is_some();
        if uni_prepared.is_none() && !has_cub {
            return;
        }

        let cub_data = self.terms.cubic_anisotropy.as_ref().map(|cub| {
            let n1 = norm(cub.axis1).max(1e-30);
            let n2 = norm(cub.axis2).max(1e-30);
            let c1 = scale(cub.axis1, 1.0 / n1);
            let c2 = scale(cub.axis2, 1.0 / n2);
            let c3 = cross(c1, c2);
            (c1, c2, c3, cub.kc1, cub.kc2, cub.kc3)
        });

        let compute_aniso = |i: usize, m: &Vector3, h: &mut Vector3| {
            if !self.is_active(i) {
                return;
            }
            let ms = self.ms_at(i);
            if ms <= 0.0 {
                return;
            }
            if let Some(ref uni) = uni_prepared {
                *h = add(*h, uni.field_at(i, *m, ms));
            }
            if let Some((c1, c2, c3, kc1, kc2, kc3)) = &cub_data {
                let m1 = dot(*m, *c1);
                let m2 = dot(*m, *c2);
                let m3 = dot(*m, *c3);
                let sigma = m1 * m1 * m2 * m2 + m2 * m2 * m3 * m3 + m1 * m1 * m3 * m3;
                let pf = 2.0 / (MU0 * ms);
                let g1 = -pf
                    * (kc1 * m1 * (m2 * m2 + m3 * m3)
                        + kc2 * m1 * m2 * m2 * m3 * m3
                        + 2.0 * kc3 * sigma * m1 * (m2 * m2 + m3 * m3));
                let g2 = -pf
                    * (kc1 * m2 * (m1 * m1 + m3 * m3)
                        + kc2 * m2 * m1 * m1 * m3 * m3
                        + 2.0 * kc3 * sigma * m2 * (m1 * m1 + m3 * m3));
                let g3 = -pf
                    * (kc1 * m3 * (m1 * m1 + m2 * m2)
                        + kc2 * m3 * m1 * m1 * m2 * m2
                        + 2.0 * kc3 * sigma * m3 * (m1 * m1 + m2 * m2));
                *h = add(*h, add(add(scale(*c1, g1), scale(*c2, g2)), scale(*c3, g3)));
            }
        };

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
                            let i = base + j;
                            compute_aniso(i, &magnetization[i], h);
                        }
                    });
            } else {
                for (i, h) in h_eff.iter_mut().enumerate() {
                    compute_aniso(i, &magnetization[i], h);
                }
            }
        }
        #[cfg(not(feature = "parallel"))]
        {
            for (i, m) in magnetization.iter().enumerate() {
                compute_aniso(i, m, &mut h_eff[i]);
            }
        }
    }
}
