//! Magnetoelastic field and energy realizations for the FDM CPU reference lane.

use super::{zero_vectors, ExchangeLlgProblem, Vector3, VectorFieldSoA};

impl ExchangeLlgProblem {
    pub fn magnetoelastic_field(&self, magnetization: &[Vector3]) -> Vec<Vector3> {
        let mut out = zero_vectors(self.grid.cell_count());
        self.magnetoelastic_field_add_into(magnetization, &mut out);
        out
    }

    pub fn magnetoelastic_energy_density_from_vectors(
        &self,
        magnetization: &[Vector3],
    ) -> Vec<f64> {
        match &self.terms.magnetoelastic {
            Some(config) => {
                config.strain.check_size(magnetization.len());
                magnetization
                    .iter()
                    .enumerate()
                    .map(|(i, &m)| {
                        if self.is_magnetic_cell(i) {
                            config.strain.energy_at(i, m, &config.params)
                        } else {
                            0.0
                        }
                    })
                    .collect()
            }
            None => vec![0.0; self.grid.cell_count()],
        }
    }

    pub fn magnetoelastic_energy(&self, magnetization: &[Vector3]) -> f64 {
        match &self.terms.magnetoelastic {
            Some(config) => {
                let cell_volume = self.cell_size.dx * self.cell_size.dy * self.cell_size.dz;
                config.strain.check_size(magnetization.len());
                magnetization
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| self.is_magnetic_cell(*i))
                    .map(|(i, &m)| config.strain.energy_at(i, m, &config.params))
                    .sum::<f64>()
                    * cell_volume
            }
            None => 0.0,
        }
    }

    pub(crate) fn magnetoelastic_energy_soa(&self, magnetization: &VectorFieldSoA) -> f64 {
        let config = match &self.terms.magnetoelastic {
            Some(config) => config,
            None => return 0.0,
        };
        let n = magnetization.len();
        let cell_volume = self.cell_size.volume();

        config.strain.check_size(n);
        let sum: f64 = (0..n).filter(|&i| self.is_magnetic_cell(i)).map(|i| {
            let m = [magnetization.x[i], magnetization.y[i], magnetization.z[i]];
            config.strain.energy_at(i, m, &config.params)
        }).sum();
        sum * cell_volume
    }

    pub(crate) fn magnetoelastic_field_add_into_soa(
        &self,
        magnetization: &VectorFieldSoA,
        h_eff: &mut VectorFieldSoA,
    ) {
        let config = match &self.terms.magnetoelastic {
            Some(config) => config,
            None => return,
        };
        let n = magnetization.len();

        config.strain.check_size(n);
        for i in 0..n {
            if !self.is_magnetic_cell(i) { continue; }
            let m = [magnetization.x[i], magnetization.y[i], magnetization.z[i]];
            let h = config.strain.field_at(i, m, &config.params, self.ms_at(i));
            h_eff.x[i] += h[0];
            h_eff.y[i] += h[1];
            h_eff.z[i] += h[2];
        }
    }

    pub(crate) fn magnetoelastic_field_add_into(
        &self,
        magnetization: &[Vector3],
        h_eff: &mut [Vector3],
    ) {
        if let Some(ref config) = self.terms.magnetoelastic {
            config.strain.check_size(magnetization.len());
            for (i, &m) in magnetization.iter().enumerate() {
                if !self.is_magnetic_cell(i) {
                    continue;
                }
                let h = config.strain.field_at(i, m, &config.params, self.ms_at(i));
                h_eff[i][0] += h[0];
                h_eff[i][1] += h[1];
                h_eff[i][2] += h[2];
            }
        }
    }
}
