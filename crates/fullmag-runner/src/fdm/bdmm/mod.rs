//! CPU reference Bloch dynamic-matrix method for a periodic x, open-z film.
//! Cells have x as the fastest index. Fields use A/m, energy J, frequency rad/s.
//! The spatial Bloch convention is exp(-i k.r).

mod field;
mod spectrum;
#[cfg(test)]
mod tests;

use num_complex::Complex;

const MU0: f64 = 4.0e-7 * std::f64::consts::PI;
const MAX_CELLS: usize = 2048;
const MAX_LAYERS: usize = 128;
const MAX_TANGENT_DIMENSION: usize = 512;
const MAX_RELAX_ITERATIONS: usize = 20_000;

#[derive(Clone, Debug)]
pub(crate) struct Cell {
    pub ms: f64,
    pub aex: f64,
    pub ku1: f64,
    pub axis: [f64; 3],
    pub dmi: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct Interface {
    /// Indices of the two z layers. Direct exchange across this face is replaced by IEC.
    pub lower: usize,
    pub upper: usize,
    pub j1: f64,
    pub j2: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct Model {
    pub nx: usize,
    pub nz: usize,
    pub spacing: [f64; 3],
    pub cells: Vec<Cell>,
    pub m0: Vec<[f64; 3]>,
    pub bias: [f64; 3],
    pub gamma0: f64,
    pub demag: bool,
    pub interfaces: Vec<Interface>,
}

#[derive(Debug)]
pub(crate) struct Equilibrium {
    pub torque: f64,
    pub energy_j: f64,
    pub iterations: usize,
}

#[derive(Debug)]
pub(crate) struct Mode {
    pub omega: f64,
    /// Relative residual of the original tangent evolution equation.
    pub residual: f64,
    /// Relative residual after projection onto the requested basis.
    pub projected_residual: f64,
    pub zero: bool,
    /// Cartesian periodic envelope with sum_i |u_i|^2 = 1.
    pub envelope: Vec<[Complex<f64>; 3]>,
}

/// A checked equilibrium shared across all wavevectors of a dispersion path.
pub(crate) struct Prepared<'a> {
    model: &'a Model,
    h0: Vec<[f64; 3]>,
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(a: [f64; 3]) -> Result<[f64; 3], String> {
    let n = dot(a, a).sqrt();
    if !n.is_finite() || n <= 0.0 {
        return Err("BDMM magnetization must be finite and nonzero".into());
    }
    Ok(a.map(|v| v / n))
}

impl Model {
    fn validate(&self) -> Result<(), String> {
        let n = self
            .nx
            .checked_mul(self.nz)
            .ok_or("BDMM cell count overflow")?;
        if self.nx == 0 || self.nz == 0 || self.nz > MAX_LAYERS || n > MAX_CELLS {
            return Err(format!(
                "BDMM requires 1..={MAX_LAYERS} z layers and 1..={MAX_CELLS} cells"
            ));
        }
        if self.cells.len() != n || self.m0.len() != n {
            return Err("BDMM cells and magnetization must match nx*nz".into());
        }
        if self.spacing.iter().any(|x| !x.is_finite() || *x <= 0.0)
            || self.bias.iter().any(|x| !x.is_finite())
            || !self.gamma0.is_finite()
            || self.gamma0 <= 0.0
        {
            return Err(
                "BDMM requires finite positive cell sizes and gamma0 and finite bias".into(),
            );
        }
        for (i, c) in self.cells.iter().enumerate() {
            if !c.ms.is_finite()
                || c.ms <= 0.0
                || !c.aex.is_finite()
                || c.aex < 0.0
                || !c.ku1.is_finite()
                || !c.dmi.is_finite()
                || c.axis.iter().any(|v| !v.is_finite())
                || (c.ku1 != 0.0 && (dot(c.axis, c.axis) - 1.0).abs() > 1.0e-8)
            {
                return Err(format!("BDMM invalid material at cell {i}"));
            }
            normalize(self.m0[i])?;
        }
        let mut pairs = std::collections::BTreeSet::new();
        for link in &self.interfaces {
            if link.lower >= link.upper
                || link.upper >= self.nz
                || !link.j1.is_finite()
                || !link.j2.is_finite()
                || !pairs.insert((link.lower, link.upper))
            {
                return Err("BDMM invalid or duplicate interlayer interface".into());
            }
        }
        Ok(())
    }

    fn validate_state(&self) -> Result<(), String> {
        for (i, m) in self.m0.iter().enumerate() {
            if (dot(*m, *m) - 1.0).abs() > 1.0e-10 {
                return Err(format!(
                    "BDMM supplied magnetization at cell {i} is not unit length"
                ));
            }
        }
        Ok(())
    }

    fn tolerance(&self) -> f64 {
        // Absolute field tolerance in A/m.
        1.0e-3
    }

    fn field_scale(&self) -> f64 {
        let [dx, dy, dz] = self.spacing;
        let mut scale = dot(self.bias, self.bias).sqrt().max(1.0);
        for c in &self.cells {
            let exchange = 8.0 * c.aex / (MU0 * c.ms)
                * (dx.recip().powi(2) + dy.recip().powi(2) + dz.recip().powi(2));
            let anisotropy = 2.0 * c.ku1.abs() / (MU0 * c.ms);
            let dmi = 4.0 * c.dmi.abs() / (MU0 * c.ms) * (dx.recip() + dy.recip());
            scale = scale.max(exchange + anisotropy + dmi + c.ms);
        }
        for link in &self.interfaces {
            for z in [link.lower, link.upper] {
                for x in 0..self.nx {
                    let ms = self.cells[z * self.nx + x].ms;
                    scale = scale.max((link.j1.abs() + 2.0 * link.j2.abs()) / (MU0 * ms * dz));
                }
            }
        }
        scale
    }

    fn static_field_and_energy(
        &self,
        plan: &field::FieldPlan,
        m: &[[f64; 3]],
    ) -> Result<(Vec<[f64; 3]>, f64, f64), String> {
        let complex = m
            .iter()
            .map(|v| v.map(|x| Complex::new(x, 0.0)))
            .collect::<Vec<_>>();
        let h = plan.apply(self, &complex, None, true)?;
        let mut fields = Vec::with_capacity(m.len());
        let volume = self.spacing.iter().product::<f64>();
        let imaginary_limit = 1.0e-8 * self.field_scale().max(1.0);
        let mut energy = 0.0;
        let mut torque = 0.0_f64;
        for (i, (mi, hi)) in m.iter().zip(h).enumerate() {
            let real = hi.map(|v| v.re);
            if hi
                .iter()
                .any(|v| !v.re.is_finite() || !v.im.is_finite() || v.im.abs() > imaginary_limit)
            {
                return Err("BDMM static field is not finite and real".into());
            }
            let weight = MU0 * self.cells[i].ms * volume;
            // All field terms other than bias are quadratic in m, except J2.
            energy -= weight * (0.5 * (dot(*mi, real) - dot(*mi, self.bias)) + dot(*mi, self.bias));
            let t = cross(*mi, real);
            torque = torque.max(dot(t, t).sqrt());
            fields.push(real);
        }
        // The quadratic field energy counts the biquadratic term twice.
        let area = self.spacing[0] * self.spacing[1];
        for link in &self.interfaces {
            for x in 0..self.nx {
                let c = dot(m[link.lower * self.nx + x], m[link.upper * self.nx + x]);
                energy += area * link.j2 * c * c;
            }
        }
        if !energy.is_finite() || !torque.is_finite() {
            return Err("BDMM static energy or torque is not finite".into());
        }
        Ok((fields, energy, torque))
    }

    pub(crate) fn prepare(&mut self, relax: bool) -> Result<Equilibrium, String> {
        self.validate()?;
        if relax {
            for m in &mut self.m0 {
                *m = normalize(*m)?;
            }
        } else {
            self.validate_state()?;
        }
        let plan = field::FieldPlan::new(self, [0.0, 0.0])?;
        let (mut h, mut energy, mut torque) = self.static_field_and_energy(&plan, &self.m0)?;
        if !relax {
            if torque > self.tolerance() {
                return Err(format!(
                    "BDMM supplied state is not stationary, torque={torque:e} A/m"
                ));
            }
            return Ok(Equilibrium {
                torque,
                energy_j: energy,
                iterations: 0,
            });
        }
        let scale = self.field_scale();
        if !scale.is_finite() {
            return Err("BDMM field scale is not finite".into());
        }
        // A residual torque acceptable for user-supplied states can mask the
        // sign of the curvature of an almost free domain-wall translation.
        // Resolve it more tightly when minimizing, up to the field noise floor.
        let target = (64.0 * f64::EPSILON * scale).clamp(1.0e-6, self.tolerance());
        let volume = self.spacing.iter().product::<f64>();
        let mut step = 1.0 / scale;
        for iteration in 0..=MAX_RELAX_ITERATIONS {
            if torque <= target {
                return Ok(Equilibrium {
                    torque,
                    energy_j: energy,
                    iterations: iteration,
                });
            }
            if iteration == MAX_RELAX_ITERATIONS {
                break;
            }
            let tangent = self
                .m0
                .iter()
                .zip(&h)
                .map(|(m, h)| {
                    let p = dot(*m, *h);
                    [h[0] - p * m[0], h[1] - p * m[1], h[2] - p * m[2]]
                })
                .collect::<Vec<_>>();
            let descent = self
                .cells
                .iter()
                .zip(&tangent)
                .map(|(c, t)| MU0 * c.ms * volume * dot(*t, *t))
                .sum::<f64>();
            let mut accepted = None;
            let mut trial_step = step;
            for _ in 0..40 {
                let candidate = self
                    .m0
                    .iter()
                    .zip(&tangent)
                    .map(|(m, t)| {
                        normalize([
                            m[0] + trial_step * t[0],
                            m[1] + trial_step * t[1],
                            m[2] + trial_step * t[2],
                        ])
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let (next_h, next_energy, next_torque) =
                    self.static_field_and_energy(&plan, &candidate)?;
                // Roundoff near the minimum can exceed the Armijo decrease.
                let roundoff = 32.0 * f64::EPSILON * energy.abs().max(f64::MIN_POSITIVE);
                if next_energy <= energy - 1.0e-4 * trial_step * descent + roundoff {
                    accepted = Some((candidate, next_h, next_energy, next_torque));
                    break;
                }
                trial_step *= 0.5;
            }
            let Some((candidate, next_h, next_energy, next_torque)) = accepted else {
                return Err(format!(
                    "BDMM relaxation line search failed at torque {torque:e} A/m"
                ));
            };
            let mut ss = 0.0;
            let mut sy = 0.0;
            for i in 0..self.m0.len() {
                let m = candidate[i];
                let p = dot(m, next_h[i]);
                let s = [
                    m[0] - self.m0[i][0],
                    m[1] - self.m0[i][1],
                    m[2] - self.m0[i][2],
                ];
                let y = [
                    tangent[i][0] - (next_h[i][0] - p * m[0]),
                    tangent[i][1] - (next_h[i][1] - p * m[1]),
                    tangent[i][2] - (next_h[i][2] - p * m[2]),
                ];
                ss += self.cells[i].ms * dot(s, s);
                sy += self.cells[i].ms * dot(s, y);
            }
            step = if sy > 0.0 && ss > 0.0 {
                (ss / sy).clamp(0.05 / scale, 10.0 / scale)
            } else {
                (2.0 * trial_step).min(10.0 / scale)
            };
            self.m0 = candidate;
            h = next_h;
            energy = next_energy;
            torque = next_torque;
        }
        Err(format!(
            "BDMM relaxation did not converge, torque={torque:e} A/m, target={target:e} A/m"
        ))
    }

    pub(crate) fn prepared(&self) -> Result<Prepared<'_>, String> {
        self.validate()?;
        self.validate_state()?;
        let static_plan = field::FieldPlan::new(self, [0.0, 0.0])?;
        let (h0, _, torque) = self.static_field_and_energy(&static_plan, &self.m0)?;
        if torque > self.tolerance() {
            return Err(format!(
                "BDMM supplied state is not stationary, torque={torque:e} A/m"
            ));
        }
        Ok(Prepared { model: self, h0 })
    }

    #[cfg(test)]
    pub(crate) fn solve(
        &self,
        q: [f64; 2],
        harmonics: Option<usize>,
        thickness_modes: Option<usize>,
    ) -> Result<Vec<Mode>, String> {
        self.prepared()?.solve(q, harmonics, thickness_modes)
    }
}

impl Prepared<'_> {
    pub(crate) fn solve(
        &self,
        q: [f64; 2],
        harmonics: Option<usize>,
        thickness_modes: Option<usize>,
    ) -> Result<Vec<Mode>, String> {
        self.solve_impl(q, harmonics, thickness_modes, None)
    }

    /// Reconstruct only the lowest requested modes, keeping the full
    /// eigenspectrum for the stability check.
    pub(crate) fn solve_lowest(
        &self,
        q: [f64; 2],
        harmonics: Option<usize>,
        thickness_modes: Option<usize>,
        count: usize,
    ) -> Result<Vec<Mode>, String> {
        if count == 0 {
            return Err("BDMM requested mode count must be positive".into());
        }
        self.solve_impl(q, harmonics, thickness_modes, Some(count))
    }

    fn solve_impl(
        &self,
        q: [f64; 2],
        harmonics: Option<usize>,
        thickness_modes: Option<usize>,
        count: Option<usize>,
    ) -> Result<Vec<Mode>, String> {
        let model = self.model;
        let period = model.nx as f64 * model.spacing[0];
        let bounds = [
            std::f64::consts::PI / period,
            std::f64::consts::PI / model.spacing[1],
        ];
        if (0..2).any(|i| !q[i].is_finite() || q[i].abs() > bounds[i] * (1.0 + 8.0 * f64::EPSILON))
        {
            return Err("BDMM wavevector is outside the first Brillouin zone".into());
        }
        let dynamic_plan = field::FieldPlan::new(model, q)?;
        spectrum::solve(
            model,
            &dynamic_plan,
            &self.h0,
            harmonics,
            thickness_modes,
            count,
        )
    }
}
