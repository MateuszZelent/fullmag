//! Energy-consistent field and Jacobian actions on a periodic x, open-z grid.

use super::{dot, Model, MU0};
use fullmag_fdm_demag::{BlochLayer, BlochSlabOperator};
use num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

type C = Complex<f64>;
const ZERO: C = C::new(0.0, 0.0);

pub(super) struct FieldPlan {
    q: [f64; 2],
    forward: Arc<dyn Fft<f64>>,
    inverse: Arc<dyn Fft<f64>>,
    // Even-grid Nyquist samples represent both signed harmonics. Their
    // average preserves real static fields and conjugation under q -> -q.
    demag: Vec<(BlochSlabOperator, Option<BlochSlabOperator>)>,
}

fn harmonic_mean(a: f64, b: f64) -> f64 {
    let lo = a.min(b);
    let hi = a.max(b);
    if lo == 0.0 {
        0.0
    } else {
        2.0 * lo / (1.0 + lo / hi)
    }
}

impl FieldPlan {
    pub(super) fn new(model: &Model, q: [f64; 2]) -> Result<Self, String> {
        let mut fft = FftPlanner::<f64>::new();
        let forward = fft.plan_fft_forward(model.nx);
        let inverse = fft.plan_fft_inverse(model.nx);
        let mut demag = Vec::new();
        if model.demag {
            let dx = model.spacing[0];
            let dz = model.spacing[2];
            let period = model.nx as f64 * dx;
            let g = std::f64::consts::TAU / period;
            let layers = (0..model.nz)
                .map(|z| BlochLayer::new((z as f64 + 0.5) * dz, dz))
                .collect::<Vec<_>>();
            for n in 0..model.nx {
                let signed = if n <= model.nx / 2 {
                    n as isize
                } else {
                    n as isize - model.nx as isize
                };
                let kx = q[0] + signed as f64 * g;
                let op =
                    BlochSlabOperator::try_new(&layers, kx, q[1]).map_err(|e| e.to_string())?;
                let other = if model.nx % 2 == 0 && n == model.nx / 2 {
                    Some(
                        BlochSlabOperator::try_new(&layers, q[0] - signed as f64 * g, q[1])
                            .map_err(|e| e.to_string())?,
                    )
                } else {
                    None
                };
                demag.push((op, other));
            }
        }
        Ok(Self {
            q,
            forward,
            inverse,
            demag,
        })
    }

    /// Apply the static field when base is None and the linearized field
    /// at base when it is Some. Bias is constant and omitted in a JVP.
    pub(super) fn apply(
        &self,
        model: &Model,
        m: &[[C; 3]],
        base: Option<&[[f64; 3]]>,
        add_bias: bool,
    ) -> Result<Vec<[C; 3]>, String> {
        let count = model.nx * model.nz;
        if m.len() != count || base.is_some_and(|b| b.len() != count) {
            return Err("BDMM field vector has the wrong length".into());
        }
        let [dx, dy, dz] = model.spacing;
        let mut h = vec![[ZERO; 3]; count];
        if add_bias {
            for field in &mut h {
                for a in 0..3 {
                    field[a] = C::new(model.bias[a], 0.0);
                }
            }
        }

        // Local uniaxial anisotropy and the y-neighbour exchange/DMI seam.
        let py = C::from_polar(1.0, -self.q[1] * dy);
        let dy_symbol = -4.0 * (0.5 * self.q[1] * dy).sin().powi(2) / dy.powi(2);
        let dy_diff = (py - py.conj()) / dy;
        for i in 0..count {
            let c = &model.cells[i];
            let axial = (0..3).map(|a| m[i][a] * c.axis[a]).sum::<C>();
            for a in 0..3 {
                h[i][a] += axial * (2.0 * c.ku1 * c.axis[a] / (MU0 * c.ms));
                h[i][a] += m[i][a] * (2.0 * c.aex * dy_symbol / (MU0 * c.ms));
            }
            let d = c.dmi / (MU0 * c.ms);
            h[i][1] += m[i][2] * dy_diff * d;
            h[i][2] -= m[i][1] * dy_diff * d;
        }

        // Each directed x face is counted once, including the periodic seam.
        // For Nx=1 both ends coincide and contribute both phased neighbours.
        let px = C::from_polar(1.0, -self.q[0] * dx);
        for z in 0..model.nz {
            for x in 0..model.nx {
                let i = z * model.nx + x;
                let j = z * model.nx + (x + 1) % model.nx;
                let a = harmonic_mean(model.cells[i].aex, model.cells[j].aex);
                add_exchange_face(&mut h, m, model, i, j, a / dx.powi(2), px);
                // Face-averaged interfacial DMI, with interface normal +z.
                let d = 0.5 * (model.cells[i].dmi + model.cells[j].dmi) / dx;
                let di = d / (MU0 * model.cells[i].ms);
                let dj = d / (MU0 * model.cells[j].ms);
                h[i][0] += m[j][2] * px * di;
                h[i][2] -= m[j][0] * px * di;
                h[j][0] -= m[i][2] * px.conj() * dj;
                h[j][2] += m[i][0] * px.conj() * dj;
            }
        }

        // Open z boundaries. An explicitly declared IEC face replaces the
        // bulk-exchange face, including when its bilinear coupling is zero.
        for z in 0..model.nz.saturating_sub(1) {
            if model
                .interfaces
                .iter()
                .any(|link| link.lower == z && link.upper == z + 1)
            {
                continue;
            }
            for x in 0..model.nx {
                let i = z * model.nx + x;
                let j = i + model.nx;
                let a = harmonic_mean(model.cells[i].aex, model.cells[j].aex);
                add_exchange_face(&mut h, m, model, i, j, a / dz.powi(2), C::new(1.0, 0.0));
            }
        }

        for link in &model.interfaces {
            for x in 0..model.nx {
                let i = link.lower * model.nx + x;
                let j = link.upper * model.nx + x;
                let (factor, derivative) = if let Some(eq) = base {
                    let c = dot(eq[i], eq[j]);
                    let dc = (0..3)
                        .map(|a| m[i][a] * eq[j][a] + m[j][a] * eq[i][a])
                        .sum::<C>();
                    (
                        C::new(link.j1 + 2.0 * link.j2 * c, 0.0),
                        dc * (2.0 * link.j2),
                    )
                } else {
                    let c = (0..3).map(|a| m[i][a] * m[j][a]).sum::<C>();
                    (C::new(link.j1, 0.0) + c * (2.0 * link.j2), ZERO)
                };
                for a in 0..3 {
                    let mut hi = factor * m[j][a];
                    let mut hj = factor * m[i][a];
                    if let Some(eq) = base {
                        hi += derivative * eq[j][a];
                        hj += derivative * eq[i][a];
                    }
                    h[i][a] += hi / (MU0 * model.cells[i].ms * dz);
                    h[j][a] += hj / (MU0 * model.cells[j].ms * dz);
                }
            }
        }

        if !self.demag.is_empty() {
            self.add_demag(model, m, &mut h)?;
        }
        if h.iter()
            .flatten()
            .any(|v| !v.re.is_finite() || !v.im.is_finite())
        {
            return Err("BDMM field contains a nonfinite value".into());
        }
        Ok(h)
    }

    fn add_demag(&self, model: &Model, m: &[[C; 3]], h: &mut [[C; 3]]) -> Result<(), String> {
        let nx = model.nx;
        let nz = model.nz;
        let mut transformed = vec![[ZERO; 3]; nx * nz];
        let mut work = vec![ZERO; nx];
        let mut scratch = vec![
            ZERO;
            self.forward
                .get_inplace_scratch_len()
                .max(self.inverse.get_inplace_scratch_len())
        ];
        // Inverse FFT produces coefficients of exp(-i n G x).
        for z in 0..nz {
            for a in 0..3 {
                for x in 0..nx {
                    let i = z * nx + x;
                    work[x] = m[i][a] * model.cells[i].ms;
                }
                self.inverse.process_with_scratch(&mut work, &mut scratch);
                for n in 0..nx {
                    transformed[n * nz + z][a] = work[n] / nx as f64;
                }
            }
        }
        let mut spectral = vec![[ZERO; 3]; nx * nz];
        for n in 0..nx {
            let input = &transformed[n * nz..(n + 1) * nz];
            let (op, other) = &self.demag[n];
            let values = op.apply_demag_field(input).map_err(|e| e.to_string())?;
            if let Some(second) = other {
                let values2 = second.apply_demag_field(input).map_err(|e| e.to_string())?;
                for z in 0..nz {
                    for a in 0..3 {
                        spectral[n * nz + z][a] = (values[z][a] + values2[z][a]) * 0.5;
                    }
                }
            } else {
                spectral[n * nz..(n + 1) * nz].copy_from_slice(&values);
            }
        }
        for z in 0..nz {
            for a in 0..3 {
                for n in 0..nx {
                    work[n] = spectral[n * nz + z][a];
                }
                self.forward.process_with_scratch(&mut work, &mut scratch);
                for x in 0..nx {
                    h[z * nx + x][a] += work[x];
                }
            }
        }
        Ok(())
    }
}

fn add_exchange_face(
    h: &mut [[C; 3]],
    m: &[[C; 3]],
    model: &Model,
    i: usize,
    j: usize,
    a_over_distance_squared: f64,
    phase: C,
) {
    let ci = 2.0 * a_over_distance_squared / (MU0 * model.cells[i].ms);
    let cj = 2.0 * a_over_distance_squared / (MU0 * model.cells[j].ms);
    for a in 0..3 {
        h[i][a] += (m[j][a] * phase - m[i][a]) * ci;
        h[j][a] += (m[i][a] * phase.conj() - m[j][a]) * cj;
    }
}
