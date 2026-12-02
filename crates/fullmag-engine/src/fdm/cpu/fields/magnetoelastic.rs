//! Magnetoelastic field and energy realizations for the FDM CPU reference lane.

use super::{zero_vectors, ExchangeLlgProblem, Vector3, VectorFieldSoA};
use crate::magnetoelastic;

impl ExchangeLlgProblem {
    pub(crate) fn magnetoelastic_field(&self, magnetization: &[Vector3]) -> Vec<Vector3> {
        match &self.terms.magnetoelastic {
            Some(config) => magnetoelastic::h_mel_field(
                magnetization,
                &config.strain,
                &config.params,
                self.active_mask.as_deref(),
                self.ms_field.as_deref(),
            ),
            None => zero_vectors(self.grid.cell_count()),
        }
    }

    pub fn magnetoelastic_energy_density_from_vectors(
        &self,
        magnetization: &[Vector3],
    ) -> Vec<f64> {
        match &self.terms.magnetoelastic {
            Some(config) => magnetoelastic::e_mel_density_field(
                magnetization,
                &config.strain,
                &config.params,
                self.active_mask.as_deref(),
            ),
            None => vec![0.0; self.grid.cell_count()],
        }
    }

    pub(crate) fn magnetoelastic_energy(&self, magnetization: &[Vector3]) -> f64 {
        match &self.terms.magnetoelastic {
            Some(config) => {
                let cell_volume = self.cell_size.dx * self.cell_size.dy * self.cell_size.dz;
                magnetoelastic::e_mel_total(
                    magnetization,
                    &config.strain,
                    &config.params,
                    cell_volume,
                    self.active_mask.as_deref(),
                )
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
        let sum: f64 = (0..n).filter(|&i| self.is_active(i)).map(|i| {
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
            if !self.is_active(i) { continue; }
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
            magnetoelastic::h_mel_field_add_into(
                magnetization,
                &config.strain,
                &config.params,
                self.active_mask.as_deref(),
                self.ms_field.as_deref(),
                h_eff,
            );
        }
    }
}
