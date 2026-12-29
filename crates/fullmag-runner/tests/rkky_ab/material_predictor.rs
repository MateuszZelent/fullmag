//! Coarse angular predictor for the soft part of a field-continuation step.
//! Restrict the preceding state, relax the coarse energy, lift only the angle
//! increment, and leave the full-grid correction to the production solver.
//! No measured response, held-out coupling or full-grid reference is used.
use super::Lane;
use fullmag_ir::IecTableIR;

struct Ladder {
    moment: Vec<f64>,
    field: f64,
    easy: f64,
    exchange: f64,
    j1: f64,
    j2: f64,
}

impl Ladder {
    fn link(&self, i: usize) -> (f64, f64) {
        if i + 1 == self.moment.len() / 2 {
            (self.j1, self.j2)
        } else {
            (self.exchange, 0.)
        }
    }

    fn energy(&self, t: &[f64]) -> f64 {
        // Use 1-cos(d) = 2 sin²(d/2) for the intralayer contribution.
        let mut e = 0.;
        for (i, &theta) in t.iter().enumerate() {
            e -= self.moment[i] * (self.field + 0.5 * self.easy * theta.cos()) * theta.cos();
        }
        for (i, pair) in t.windows(2).enumerate() {
            let d = pair[0] - pair[1];
            let (j1, j2) = self.link(i);
            e += j1 * 2. * (0.5 * d).sin().powi(2) + j2 * d.sin().powi(2);
        }
        e
    }

    // Shift the tridiagonal Hessian by a positive mass term until it gives a
    // descent direction inside a local trust region, then backtrack in energy.
    fn advance(&self, t: &mut Vec<f64>) {
        let n = t.len();
        for _ in 0..96 {
            let mut g = vec![0.; n];
            let mut diag = vec![0.; n];
            let mut off = vec![0.; n - 1];
            for i in 0..n {
                let (s, c) = t[i].sin_cos();
                g[i] = self.moment[i] * (self.field + self.easy * c) * s;
                diag[i] = self.moment[i] * (self.field * c + self.easy * (c * c - s * s));
            }
            for i in 0..n - 1 {
                let d = t[i] - t[i + 1];
                let (j1, j2) = self.link(i);
                let slope = j1 * d.sin() + j2 * (2. * d).sin();
                g[i] += slope;
                g[i + 1] -= slope;
                off[i] = -j1 * d.cos() - 2. * j2 * (2. * d).cos();
                diag[i] -= off[i];
                diag[i + 1] -= off[i];
            }
            let mut shift = 0.;
            let mut accepted = false;
            for _ in 0..36 {
                let mut a: Vec<_> = diag
                    .iter()
                    .zip(&self.moment)
                    .map(|(d, m)| d + shift * m)
                    .collect();
                let mut delta: Vec<_> = g.iter().map(|x| -*x).collect();
                shift = if shift == 0. { 1e-6 } else { 2. * shift };
                for i in 1..n {
                    if a[i - 1] <= 0. {
                        break;
                    }
                    let f = off[i - 1] / a[i - 1];
                    a[i] -= f * off[i - 1];
                    delta[i] -= f * delta[i - 1];
                }
                if a.iter().any(|d| *d <= 0.) {
                    continue;
                }
                delta[n - 1] /= a[n - 1];
                for i in (0..n - 1).rev() {
                    delta[i] = (delta[i] - off[i] * delta[i + 1]) / a[i];
                }
                let radius = delta.iter().fold(0_f64, |acc, d| acc.max(d.abs()));
                if radius > 0.35 {
                    continue;
                }
                if radius < 1e-10 {
                    return;
                }
                let old = self.energy(t);
                for k in 0..20 {
                    let step = 0.5_f64.powi(k);
                    let trial: Vec<_> = t.iter().zip(&delta).map(|(x, d)| x + step * d).collect();
                    if self.energy(&trial) < old {
                        *t = trial;
                        accepted = true;
                        break;
                    }
                }
                if accepted {
                    break;
                }
            }
            if !accepted {
                return;
            }
        }
    }
}

fn interpolate(t: &[f64], x: f64) -> f64 {
    let z = x.clamp(0., (t.len() - 1) as f64);
    let i = z.floor() as usize;
    let u = z - i as f64;
    (1. - u) * t[i] + u * t[(i + 1).min(t.len() - 1)]
}

impl Lane<'_> {
    pub(super) fn predict(&self, m: &mut [[f64; 3]], h: f64, nz: u32) -> u32 {
        let coarse = (nz / 2).min(16);
        let side = coarse as usize + usize::from(self.fem);
        let width = if self.fem { 9 } else { 1 };
        let stride = f64::from(nz) / f64::from(coarse);
        let half = if self.fem { 0. } else { 0.5 };
        let planes = self.planes(m);
        let mut initial = Vec::new();
        for layer in planes.chunks_exact(planes.len() / 2) {
            let mut angles: Vec<_> = layer.iter().map(|v| v[1].atan2(v[0])).collect();
            for i in 1..angles.len() {
                let d = angles[i] - angles[i - 1];
                angles[i] = angles[i - 1] + d.sin().atan2(d.cos());
            }
            initial
                .extend((0..side).map(|i| interpolate(&angles, (i as f64 + half) * stride - half)));
        }
        let dz = self.py("t_m") / f64::from(coarse);
        let law: IecTableIR =
            serde_json::from_value(self.spec["cases"]["py30"]["law"].clone()).unwrap();
        let tab = law.resolve(self.py("loop_d_nm") * 1e-9).unwrap();
        let ladder = Ladder {
            moment: (0..2 * side)
                .map(|i| {
                    let boundary = self.fem && (i % side == 0 || i % side == side - 1);
                    self.py("ms_A_m") * dz * if boundary { 0.5 } else { 1. }
                })
                .collect(),
            field: h * 1e-4,
            easy: self.py("mode_anisotropy_Oe") * 1e-4,
            exchange: 2. * self.py("exchange_J_m") / dz,
            j1: tab.j1_j_per_m2,
            j2: tab.j2_j_per_m2,
        };
        let mut angles = initial.clone();
        ladder.advance(&mut angles);
        for (t, x) in angles.iter_mut().zip(initial) {
            *t -= x;
        }
        let count = m.len() / 2;
        for (layer, correction) in m.chunks_exact_mut(count).zip(angles.chunks_exact(side)) {
            for (i, v) in layer.iter_mut().enumerate() {
                let angle = interpolate(correction, ((i / width) as f64 + half) / stride - half);
                let (s, c) = angle.sin_cos();
                *v = [c * v[0] - s * v[1], s * v[0] + c * v[1], v[2]];
            }
        }
        coarse
    }
}
