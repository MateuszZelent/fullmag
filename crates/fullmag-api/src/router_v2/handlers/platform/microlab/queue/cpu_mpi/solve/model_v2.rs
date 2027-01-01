//! A bounded descriptor for a staged CPU MPI model payload.
use super::{valid_digest, Engine};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Integrator {
    Rk4,
    Rk45,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Model {
    schema: String,
    pub(super) engine: Engine,
    integrator: Integrator,
    cells: [u32; 3],
    spacing_m: [f64; 3],
    steps: u32,
    dt_s: f64,
    alpha: f64,
    gamma0_m_a_s: f64,
    field_a_m: [f64; 3],
    demag: bool,
    atol: f64,
    rtol: f64,
    dt_min: f64,
    dt_max: f64,
    safety: f64,
    growth_limit: f64,
    shrink_limit: f64,
    nvertices: u32,
    ntets: u32,
    payload_sha256: String,
    payload_bytes: u64,
}

impl Model {
    pub(super) fn valid(&self) -> bool {
        let in_range = |x: f64, lo: f64, hi: f64| x.is_finite() && (lo..=hi).contains(&x);
        let shape = match self.engine {
            Engine::Fdm => {
                let count = self.cells.iter().try_fold(1u64, |n, &c| n.checked_mul(u64::from(c)));
                self.cells.iter().all(|c| (1..=512).contains(c))
                    && self.spacing_m.iter().all(|&x| in_range(x, 1e-12, 1e-3))
                    && self.nvertices == 0 && self.ntets == 0
                    && count.is_some_and(|n| n <= 1_048_576 && self.payload_bytes == 40 * n)
            }
            Engine::Fem => {
                self.cells == [0; 3] && self.spacing_m == [0.0; 3]
                    && (4..=100_000).contains(&self.nvertices) && (1..=200_000).contains(&self.ntets)
                    && self.payload_bytes == 48 * (u64::from(self.nvertices) + u64::from(self.ntets))
            }
        };
        let controls = [self.atol, self.rtol, self.dt_min, self.dt_max, self.safety,
            self.growth_limit, self.shrink_limit];
        let integrator = match self.integrator {
            Integrator::Rk4 => controls.iter().all(|&x| x == 0.0),
            Integrator::Rk45 => controls.iter().all(|x| x.is_finite())
                && self.atol >= 0.0 && self.rtol >= 0.0 && (self.atol > 0.0 || self.rtol > 0.0)
                && self.dt_min > 0.0 && self.dt_min <= self.dt_s && self.dt_s <= self.dt_max
                && self.safety > 0.0 && self.safety <= 1.0 && self.growth_limit > 1.0
                && self.shrink_limit > 0.0 && self.shrink_limit < 1.0,
        };
        self.schema == "fullmag.cpu_mpi.model.v2" && shape && integrator
            && (1..=100_000).contains(&self.steps) && in_range(self.dt_s, 1e-21, 1e-9)
            && in_range(self.alpha, 0.0, 10.0) && self.gamma0_m_a_s.is_finite()
            && self.gamma0_m_a_s > 0.0 && self.gamma0_m_a_s <= 1e9
            && self.field_a_m.iter().all(|&x| in_range(x, -1e9, 1e9))
            && valid_digest(&self.payload_sha256)
    }

    pub(super) fn time(&self) -> f64 { self.dt_s * f64::from(self.steps) }
    pub(super) fn steps(&self) -> u32 { self.steps }
}
