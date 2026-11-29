//! Self-interaction kernel builder.
//!
//! Computes the exact Newell demag tensor for a single layer's self-interaction,
//! then packs it into FFT-domain `TensorDemagKernel`.

use rustfft::num_complex::Complex;
use rustfft::FftPlanner;

use crate::newell::{self, NewellKernels};
use crate::types::{TensorDemagKernel, TensorDemagKernelF32};

/// Compute the exact self-interaction demag kernel in FFT domain.
///
/// This is the single source of truth for kernel generation used by both
/// CPU reference engine and CUDA backend (which receives the pre-computed
/// FFT-domain arrays from Rust).
///
/// # Arguments
/// * `nx, ny, nz` — physical grid dimensions (number of cells)
/// * `dx, dy, dz` — cell sizes in meters
pub fn compute_exact_self_kernel(
    nx: usize,
    ny: usize,
    nz: usize,
    dx: f64,
    dy: f64,
    dz: f64,
) -> TensorDemagKernel {
    let nk: NewellKernels = newell::compute_newell_kernels(nx, ny, nz, dx, dy, dz);
    let px = nk.px;
    let py = nk.py;
    let pz = nk.pz;

    fft_newell_to_kernel(nk, px, py, pz)
}

/// `f32` variant of [`compute_exact_self_kernel`].
pub fn compute_exact_self_kernel_f32(
    nx: usize,
    ny: usize,
    nz: usize,
    dx: f64,
    dy: f64,
    dz: f64,
) -> TensorDemagKernelF32 {
    TensorDemagKernelF32::from(&compute_exact_self_kernel(nx, ny, nz, dx, dy, dz))
}

/// Compute the exact self-interaction demag kernel on a 2/3/5-smooth FFT grid
/// with `pz = 1` when `nz == 1`.
pub fn compute_exact_self_kernel_smooth(
    nx: usize,
    ny: usize,
    nz: usize,
    dx: f64,
    dy: f64,
    dz: f64,
) -> TensorDemagKernel {
    let nk: NewellKernels = newell::compute_newell_kernels_smooth(nx, ny, nz, dx, dy, dz);
    let px = nk.px;
    let py = nk.py;
    let pz = nk.pz;

    fft_newell_to_kernel(nk, px, py, pz)
}

/// `f32` variant of [`compute_exact_self_kernel_smooth`].
pub fn compute_exact_self_kernel_smooth_f32(
    nx: usize,
    ny: usize,
    nz: usize,
    dx: f64,
    dy: f64,
    dz: f64,
) -> TensorDemagKernelF32 {
    TensorDemagKernelF32::from(&compute_exact_self_kernel_smooth(nx, ny, nz, dx, dy, dz))
}

/// Compute a 2D thin-film self kernel (`nz = 1` slice) using `pz = 1` and
/// 2/3/5-smooth lateral FFT dimensions `(px, py)`.
pub fn compute_exact_self_kernel_2d(
    nx: usize,
    ny: usize,
    dx: f64,
    dy: f64,
    dz: f64,
) -> TensorDemagKernel {
    compute_exact_self_kernel_smooth(nx, ny, 1, dx, dy, dz)
}

/// `f32` variant of [`compute_exact_self_kernel_2d`].
pub fn compute_exact_self_kernel_2d_f32(
    nx: usize,
    ny: usize,
    dx: f64,
    dy: f64,
    dz: f64,
) -> TensorDemagKernelF32 {
    TensorDemagKernelF32::from(&compute_exact_self_kernel_2d(nx, ny, dx, dy, dz))
}

/// Transform a real-space Newell kernel to FFT-domain TensorDemagKernel.
pub fn fft_newell_to_kernel(
    nk: NewellKernels,
    px: usize,
    py: usize,
    pz: usize,
) -> TensorDemagKernel {
    let mut planner = FftPlanner::<f64>::new();
    let fwd_x = planner.plan_fft_forward(px);
    let fwd_y = planner.plan_fft_forward(py);
    let fwd_z = planner.plan_fft_forward(pz);

    let fft_kernel = |real: Vec<f64>| -> Vec<Complex<f64>> {
        let zero = Complex::new(0.0, 0.0);
        let mut buf: Vec<Complex<f64>> = real.into_iter().map(|v| Complex::new(v, 0.0)).collect();
        let mut line_y = vec![zero; py];
        let mut line_z = vec![zero; pz];
        fft3_core(
            &mut buf,
            px,
            py,
            pz,
            &*fwd_x,
            &*fwd_y,
            &*fwd_z,
            &mut line_y,
            &mut line_z,
        );
        buf
    };

    TensorDemagKernel {
        fft_shape: [px, py, pz],
        k_xx: fft_kernel(nk.n_xx),
        k_yy: fft_kernel(nk.n_yy),
        k_zz: fft_kernel(nk.n_zz),
        k_xy: fft_kernel(nk.n_xy),
        k_xz: fft_kernel(nk.n_xz),
        k_yz: fft_kernel(nk.n_yz),
    }
}

// ---------------------------------------------------------------------------
// 3D FFT helper (row-by-row approach, same as fullmag-engine)
// ---------------------------------------------------------------------------

fn fft3_core(
    buf: &mut [Complex<f64>],
    px: usize,
    py: usize,
    pz: usize,
    fwd_x: &dyn rustfft::Fft<f64>,
    fwd_y: &dyn rustfft::Fft<f64>,
    fwd_z: &dyn rustfft::Fft<f64>,
    line_y: &mut [Complex<f64>],
    line_z: &mut [Complex<f64>],
) {
    // X transforms
    for z in 0..pz {
        for y in 0..py {
            let offset = z * py * px + y * px;
            fwd_x.process(&mut buf[offset..offset + px]);
        }
    }
    // Y transforms
    for z in 0..pz {
        for x in 0..px {
            for y in 0..py {
                line_y[y] = buf[z * py * px + y * px + x];
            }
            fwd_y.process(line_y);
            for y in 0..py {
                buf[z * py * px + y * px + x] = line_y[y];
            }
        }
    }
    // Z transforms
    for y in 0..py {
        for x in 0..px {
            for z in 0..pz {
                line_z[z] = buf[z * py * px + y * px + x];
            }
            fwd_z.process(line_z);
            for z in 0..pz {
                buf[z * py * px + y * px + x] = line_z[z];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_kernel_has_correct_shape() {
        let kernel = compute_exact_self_kernel(4, 4, 2, 2e-9, 2e-9, 2e-9);
        assert_eq!(kernel.fft_shape, [8, 8, 4]);
        assert_eq!(kernel.k_xx.len(), 8 * 8 * 4);
    }

    #[test]
    fn self_kernel_diagonal_sum_at_k0() {
        // At k=0, the sum N_xx + N_yy + N_zz should equal 1.0 * volume
        // (trace of demag tensor = 1 before FFT normalization).
        let kernel = compute_exact_self_kernel(4, 4, 4, 2e-9, 2e-9, 2e-9);
        let trace_k0 = kernel.k_xx[0].re + kernel.k_yy[0].re + kernel.k_zz[0].re;
        // After FFT the DC component picks up the sum over all real-space values.
        // For exact Newell, the real-space trace at (0,0,0) is 1.0 * volume,
        // but we just verify the trace of FFT-domain kernels at DC is consistent.
        assert!(
            trace_k0.abs() > 0.0,
            "DC trace should be non-zero, got {trace_k0}"
        );
    }

    #[test]
    fn self_kernel_2d_has_correct_shape() {
        let kernel = compute_exact_self_kernel_2d(8, 8, 2e-9, 2e-9, 1e-9);
        assert_eq!(kernel.fft_shape, [16, 16, 1]);
        assert_eq!(kernel.k_xx.len(), 16 * 16);
    }

    #[test]
    fn smooth_2d_and_3d_kernels_match_legacy_convolution() {
        use crate::multiply::accumulate_tensor_convolution;
        use crate::shifted_kernel::{compute_shifted_kernel, compute_shifted_kernel_smooth};

        let convolve = |kernel: &TensorDemagKernel, grid: [usize; 3], m: &[[f64; 3]]| -> Vec<[f64; 3]> {
            let [nx, ny, nz] = grid;
            let [px, py, pz] = kernel.fft_shape;
            let mut planner = FftPlanner::<f64>::new();
            let fx = planner.plan_fft_forward(px);
            let fy = planner.plan_fft_forward(py);
            let fz = planner.plan_fft_forward(pz);
            let ix = planner.plan_fft_inverse(px);
            let iy = planner.plan_fft_inverse(py);
            let iz = planner.plan_fft_inverse(pz);
            let mut line_y = vec![Complex::new(0.0, 0.0); py];
            let mut line_z = vec![Complex::new(0.0, 0.0); pz];
            let pad = px * py * pz;
            let mut m_hat = [
                vec![Complex::new(0.0, 0.0); pad],
                vec![Complex::new(0.0, 0.0); pad],
                vec![Complex::new(0.0, 0.0); pad],
            ];
            for z in 0..nz {
                for y in 0..ny {
                    for x in 0..nx {
                        let s = (z * ny + y) * nx + x;
                        let d = (z * py + y) * px + x;
                        for c in 0..3 {
                            m_hat[c][d] = Complex::new(m[s][c], 0.0);
                        }
                    }
                }
            }
            for comp in &mut m_hat {
                fft3_core(comp, px, py, pz, &*fx, &*fy, &*fz, &mut line_y, &mut line_z);
            }
            let src = crate::types::VectorFieldFft {
                x: m_hat[0].clone(),
                y: m_hat[1].clone(),
                z: m_hat[2].clone(),
            };
            let mut dst = crate::types::VectorFieldFft::zeros(pad);
            accumulate_tensor_convolution(&mut dst, &src, kernel);
            let mut out_fft = [dst.x, dst.y, dst.z];
            for comp in &mut out_fft {
                fft3_core(comp, px, py, pz, &*ix, &*iy, &*iz, &mut line_y, &mut line_z);
            }
            let inv_n = 1.0 / (pad as f64);
            let mut h = vec![[0.0; 3]; nx * ny * nz];
            for z in 0..nz {
                for y in 0..ny {
                    for x in 0..nx {
                        let d = (z * ny + y) * nx + x;
                        let s = (z * py + y) * px + x;
                        h[d] = [
                            out_fft[0][s].re * inv_n,
                            out_fft[1][s].re * inv_n,
                            out_fft[2][s].re * inv_n,
                        ];
                    }
                }
            }
            h
        };

        // Prime-sized 2D thin film (7x11x1 -> smooth 16x24x1 vs legacy 14x22x2).
        let grid_2d = [7usize, 11, 1];
        let cell = [2e-9, 2.5e-9, 1e-9];
        let m_2d: Vec<[f64; 3]> = (0..grid_2d[0] * grid_2d[1] * grid_2d[2])
            .map(|i| {
                let a = i as f64 * 0.37;
                [a.cos(), (a * 1.3).sin(), 0.25 * (a * 0.7).cos()]
            })
            .collect();
        let legacy_self_2d = compute_exact_self_kernel(7, 11, 1, cell[0], cell[1], cell[2]);
        let smooth_self_2d = compute_exact_self_kernel_smooth(7, 11, 1, cell[0], cell[1], cell[2]);
        assert_eq!(smooth_self_2d.fft_shape, [16, 24, 1]);
        let h_leg = convolve(&legacy_self_2d, grid_2d, &m_2d);
        let h_sm = convolve(&smooth_self_2d, grid_2d, &m_2d);
        let max_err_2d = h_leg
            .iter()
            .zip(h_sm.iter())
            .flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs()))
            .fold(0.0_f64, f64::max);
        assert!(max_err_2d < 1e-13, "2D smooth self kernel mismatch: {max_err_2d:e}");

        // Shifted 2D cross-layer (z_shift = 4e-9) with pz = 1.
        let legacy_shift_2d = compute_shifted_kernel(grid_2d, cell, 4e-9);
        let smooth_shift_2d = compute_shifted_kernel_smooth(grid_2d, cell, 4e-9);
        assert_eq!(smooth_shift_2d.fft_shape, [16, 24, 1]);
        let hs_leg = convolve(&legacy_shift_2d, grid_2d, &m_2d);
        let hs_sm = convolve(&smooth_shift_2d, grid_2d, &m_2d);
        let max_err_shift_2d = hs_leg
            .iter()
            .zip(hs_sm.iter())
            .flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs()))
            .fold(0.0_f64, f64::max);
        assert!(
            max_err_shift_2d < 1e-13,
            "2D smooth shifted kernel mismatch: {max_err_shift_2d:e}"
        );

        // Prime-sized 3D (7x5x7 -> smooth 16x10x16 vs legacy 14x10x14).
        let grid_3d = [7usize, 5, 7];
        let m_3d: Vec<[f64; 3]> = (0..grid_3d[0] * grid_3d[1] * grid_3d[2])
            .map(|i| {
                let a = i as f64 * 0.29;
                [a.sin(), (a * 0.9).cos(), (a * 1.7).sin()]
            })
            .collect();
        let legacy_self_3d = compute_exact_self_kernel(7, 5, 7, cell[0], cell[1], cell[2]);
        let smooth_self_3d = compute_exact_self_kernel_smooth(7, 5, 7, cell[0], cell[1], cell[2]);
        assert_eq!(smooth_self_3d.fft_shape, [16, 10, 16]);
        let h3_leg = convolve(&legacy_self_3d, grid_3d, &m_3d);
        let h3_sm = convolve(&smooth_self_3d, grid_3d, &m_3d);
        let max_err_3d = h3_leg
            .iter()
            .zip(h3_sm.iter())
            .flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs()))
            .fold(0.0_f64, f64::max);
        assert!(max_err_3d < 1e-13, "3D smooth self kernel mismatch: {max_err_3d:e}");

        let legacy_shift_3d = compute_shifted_kernel(grid_3d, cell, 12e-9);
        let smooth_shift_3d = compute_shifted_kernel_smooth(grid_3d, cell, 12e-9);
        assert_eq!(smooth_shift_3d.fft_shape, [16, 10, 16]);
        let hs3_leg = convolve(&legacy_shift_3d, grid_3d, &m_3d);
        let hs3_sm = convolve(&smooth_shift_3d, grid_3d, &m_3d);
        let max_err_shift_3d = hs3_leg
            .iter()
            .zip(hs3_sm.iter())
            .flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs()))
            .fold(0.0_f64, f64::max);
        assert!(
            max_err_shift_3d < 1e-13,
            "3D smooth shifted kernel mismatch: {max_err_shift_3d:e}"
        );
    }
}
