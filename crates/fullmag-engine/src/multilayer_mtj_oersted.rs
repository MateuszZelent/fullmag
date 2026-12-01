//! Multilayer variable-`dz` open-boundary FFT Biot-Savart pillar Oersted solver with exact
//! semi-infinite vertical terminal lead closure and `0950` elevated field-line superposition
//! (`docs/physics/0980`, `1020` §2.8, `1030` §2.6).
//!
//! All fields produced by this module are strictly **non-variational**
//! (`coupled_diagnostic_nonvariational`) and MUST NEVER enter conservative energy totals `E_total`.

use crate::{EngineError, EngineErrorCode, Result};
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use std::f64::consts::PI;
use std::sync::Arc;

const INV_FOUR_PI: f64 = 1.0 / (4.0 * PI);

/// Vertical terminal lead closure policy for open-contact MTJ nanopillars (`0980` §2.2, `1020` §2.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MtjOerstedLeadClosure {
    /// Integrate Biot-Savart strictly over the finite meshed conducting stack only.
    None,
    /// Extend top (`z > z_top`) and bottom (`z < z_bot`) terminal `J_z` currents semi-infinitely
    /// along `±z` so `div J_ext = 0` identically in `R^3` and thin pillars obey Ampère's law.
    SemiInfiniteVerticalLeads,
}

/// Geometry descriptor for one magnetic target layer or conducting source layer.
#[derive(Debug, Clone)]
pub struct MtjOerstedLayerSpec {
    pub grid: [usize; 3],
    pub cell_size: [f64; 3],
    pub origin: [f64; 3],
    pub active_mask: Option<Vec<bool>>,
}

impl MtjOerstedLayerSpec {
    #[inline]
    pub fn cell_count(&self) -> usize {
        self.grid[0] * self.grid[1] * self.grid[2]
    }

    #[inline]
    pub fn is_active(&self, cell: usize) -> bool {
        self.active_mask
            .as_deref()
            .is_none_or(|mask| mask.get(cell).copied().unwrap_or(false))
    }
}

/// Precomputed 2D-XY FFT Biot-Savart kernel spectra for one `(dst_mag_plane, src_cond_plane)` pair.
#[derive(Debug, Clone)]
pub struct OerstedPlaneKernelSpectra {
    pub dst_mag_layer: usize,
    pub dst_iz: usize,
    pub src_cond_layer: usize,
    pub src_iz: usize,
    pub fft_xy: [usize; 2],
    pub gx: Vec<Complex<f64>>,
    pub gy: Vec<Complex<f64>>,
    pub gz: Vec<Complex<f64>>,
}

/// Precomputed 2D-XY FFT semi-infinite vertical lead closure spectra for one target plane.
#[derive(Debug, Clone)]
pub struct OerstedLeadClosureSpectra {
    pub dst_mag_layer: usize,
    pub dst_iz: usize,
    pub fft_xy: [usize; 2],
    pub top_gx: Vec<Complex<f64>>,
    pub top_gy: Vec<Complex<f64>>,
    pub bot_gx: Vec<Complex<f64>>,
    pub bot_gy: Vec<Complex<f64>>,
}

/// Analytical `y`-component unit-current transfer factor `h_{FL,y} = H_{FL,y} / I_{FL}` [m^-1]
/// for a flat elevated field-line strip of width `strip_width_m` along `x_hat` at height
/// `elevation_m` above the free layer (`docs/physics/1030` Eq. 147).
pub fn analytic_flat_strip_field_line_transfer_y(
    strip_width_m: f64,
    elevation_m: f64,
) -> Result<f64> {
    if !strip_width_m.is_finite()
        || strip_width_m <= 0.0
        || !elevation_m.is_finite()
        || elevation_m <= 0.0
    {
        return Err(EngineError::with_code(
            EngineErrorCode::InvalidInput,
            "field-line strip width and elevation must be finite and positive",
        ));
    }
    Ok((strip_width_m / (2.0 * elevation_m)).atan() / (PI * strip_width_m))
}

#[inline]
fn safe_log_sum(coeff: f64, coord: f64, perp_sq: f64, radius: f64) -> f64 {
    if coeff == 0.0 {
        return 0.0;
    }
    let arg = if coord >= 0.0 {
        coord + radius
    } else {
        let denom = radius - coord;
        if denom > 0.0 {
            perp_sq / denom
        } else {
            0.0
        }
    };
    if arg <= 0.0 {
        return 0.0;
    }
    coeff * arg.ln()
}

/// Indefinite 3D Biot-Savart primitive `F_x(x, y, z)` satisfying
/// `d^3 F_x / (dx dy dz) = -x / r^3` (`cell_integrated_kernel_v1.cpp`).
#[inline]
fn rectangular_field_primitive_x(x: f64, y: f64, z: f64) -> f64 {
    let radius = (x * x + y * y + z * z).sqrt();
    if radius == 0.0 {
        return 0.0;
    }
    safe_log_sum(y, z, x * x + y * y, radius) + safe_log_sum(z, y, x * x + z * z, radius)
        - x * (y * z).atan2(x * radius)
}

fn integrate_prism_x_component(target: [f64; 3], half_width: [f64; 3], scale: f64) -> f64 {
    let xb = [
        (target[0] - half_width[0]) / scale,
        (target[0] + half_width[0]) / scale,
    ];
    let yb = [
        (target[1] - half_width[1]) / scale,
        (target[1] + half_width[1]) / scale,
    ];
    let zb = [
        (target[2] - half_width[2]) / scale,
        (target[2] + half_width[2]) / scale,
    ];
    let mut sum = 0.0_f64;
    for (ix, &x) in xb.iter().enumerate() {
        let sx = if ix == 0 { 1.0 } else { -1.0 };
        for (iy, &y) in yb.iter().enumerate() {
            let sy = if iy == 0 { 1.0 } else { -1.0 };
            for (iz, &z) in zb.iter().enumerate() {
                let sz = if iz == 0 { 1.0 } else { -1.0 };
                sum += sx * sy * sz * rectangular_field_primitive_x(x, y, z);
            }
        }
    }
    INV_FOUR_PI * scale * sum
}

/// Exact cell-integrated 3D prism Biot-Savart vector kernel `G(r_dst - r_src)` [m]:
/// `G(r) = (1 / 4pi) integral_{prism} (r - r') / |r - r'|^3 dV'`,
/// so that `H(r) = J x G(r)` [A/m].
pub fn biot_savart_prism_kernel_m(displacement_m: [f64; 3], src_cell_size_m: [f64; 3]) -> [f64; 3] {
    if displacement_m[0] == 0.0 && displacement_m[1] == 0.0 && displacement_m[2] == 0.0 {
        return [0.0; 3];
    }
    let signs = [
        if displacement_m[0] < 0.0 {
            -1.0
        } else if displacement_m[0] > 0.0 {
            1.0
        } else {
            0.0
        },
        if displacement_m[1] < 0.0 {
            -1.0
        } else if displacement_m[1] > 0.0 {
            1.0
        } else {
            0.0
        },
        if displacement_m[2] < 0.0 {
            -1.0
        } else if displacement_m[2] > 0.0 {
            1.0
        } else {
            0.0
        },
    ];
    let abs_d = [
        displacement_m[0].abs(),
        displacement_m[1].abs(),
        displacement_m[2].abs(),
    ];
    let hw = [
        0.5 * src_cell_size_m[0],
        0.5 * src_cell_size_m[1],
        0.5 * src_cell_size_m[2],
    ];
    let scale = src_cell_size_m[0]
        .max(src_cell_size_m[1])
        .max(src_cell_size_m[2]);

    let mut g = [0.0_f64; 3];
    if signs[0] != 0.0 {
        g[0] = signs[0] * integrate_prism_x_component(abs_d, hw, scale);
    }
    if signs[1] != 0.0 {
        g[1] = signs[1]
            * integrate_prism_x_component(
                [abs_d[1], abs_d[2], abs_d[0]],
                [hw[1], hw[2], hw[0]],
                scale,
            );
    }
    if signs[2] != 0.0 {
        g[2] = signs[2]
            * integrate_prism_x_component(
                [abs_d[2], abs_d[0], abs_d[1]],
                [hw[2], hw[0], hw[1]],
                scale,
            );
    }
    g
}

/// Exact 2D primitive `Q(u, v; s)` satisfying
/// `d^2 Q / (du dv) = (u / (u^2 + v^2)) * (1 - s / sqrt(u^2 + v^2 + s^2))` for `s >= 0`.
#[inline]
fn semi_infinite_lead_primitive_x(u: f64, v: f64, s: f64) -> f64 {
    let radius = (u * u + v * v + s * s).sqrt();
    if radius == 0.0 {
        return 0.0;
    }
    safe_log_sum(v, s, u * u + v * v, radius) + safe_log_sum(s, v, u * u + s * s, radius)
        - u * (v * s).atan2(u * radius)
        - v
        + u * v.atan2(u)
}

fn integrate_lead_x_component(
    tx: f64,
    ty: f64,
    s_nonneg: f64,
    hx: f64,
    hy: f64,
    scale: f64,
) -> f64 {
    let ub = [(tx - hx) / scale, (tx + hx) / scale];
    let vb = [(ty - hy) / scale, (ty + hy) / scale];
    let s = s_nonneg / scale;
    let sum = semi_infinite_lead_primitive_x(ub[1], vb[1], s)
        - semi_infinite_lead_primitive_x(ub[1], vb[0], s)
        - semi_infinite_lead_primitive_x(ub[0], vb[1], s)
        + semi_infinite_lead_primitive_x(ub[0], vb[0], s);
    INV_FOUR_PI * scale * sum
}

/// Exact 2D cell-integrated Biot-Savart kernel `(G_x, G_y)` [m] for a semi-infinite vertical
/// lead of cross-section `dx x dy` starting at vertical distance `vertical_gap_m >= 0` from the
/// target plane (either `z_top - z_dst >= 0` for the top lead or `z_dst - z_bot >= 0` for the
/// bottom lead).
///
/// The induced field from vertical current `J_z z_hat` is `H_x = -J_z * G_y`, `H_y = +J_z * G_x`.
pub fn biot_savart_semi_infinite_lead_kernel_m(
    dx_m: f64,
    dy_m: f64,
    vertical_gap_m: f64,
    cell_dx_m: f64,
    cell_dy_m: f64,
) -> [f64; 2] {
    let s = vertical_gap_m.max(0.0);
    let hx = 0.5 * cell_dx_m;
    let hy = 0.5 * cell_dy_m;
    let scale = cell_dx_m.max(cell_dy_m);

    let gx = if dx_m == 0.0 {
        0.0
    } else {
        let sign = if dx_m < 0.0 { -1.0 } else { 1.0 };
        sign * integrate_lead_x_component(dx_m.abs(), dy_m.abs(), s, hx, hy, scale)
    };
    let gy = if dy_m == 0.0 {
        0.0
    } else {
        let sign = if dy_m < 0.0 { -1.0 } else { 1.0 };
        sign * integrate_lead_x_component(dy_m.abs(), dx_m.abs(), s, hy, hx, scale)
    };
    [gx, gy]
}

/// CPU reference runtime for multilayer dynamic pillar Oersted + `0950` elevated field-line
/// superposition.
pub struct MultilayerMtjOerstedRuntime {
    mag_layers: Vec<MtjOerstedLayerSpec>,
    cond_layers: Vec<MtjOerstedLayerSpec>,
    lead_closure: MtjOerstedLeadClosure,
    field_line_basis_per_mag_layer: Option<Vec<Vec<[f64; 3]>>>,
    fft_xy: [usize; 2],
    mag_xy_offsets: Vec<[usize; 2]>,
    cond_xy_offsets: Vec<[usize; 2]>,
    bot_cond_layer_idx: usize,
    top_cond_layer_idx: usize,
    plane_kernels: Vec<OerstedPlaneKernelSpectra>,
    lead_kernels: Vec<OerstedLeadClosureSpectra>,
    fft_x_fwd: Arc<dyn Fft<f64>>,
    fft_x_inv: Arc<dyn Fft<f64>>,
    fft_y_fwd: Arc<dyn Fft<f64>>,
    fft_y_inv: Arc<dyn Fft<f64>>,
}

impl MultilayerMtjOerstedRuntime {
    /// Construct and precompute all 2D-XY FFT Biot-Savart and optional semi-infinite vertical lead
    /// closure spectra once at setup.
    pub fn new(
        mag_layers: Vec<MtjOerstedLayerSpec>,
        cond_layers: Vec<MtjOerstedLayerSpec>,
        lead_closure: MtjOerstedLeadClosure,
        field_line_basis_per_mag_layer: Option<Vec<Vec<[f64; 3]>>>,
    ) -> Result<Self> {
        if mag_layers.is_empty() || cond_layers.is_empty() {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "multilayer MTJ Oersted runtime requires non-empty magnetic and conducting layers",
            ));
        }

        let base_dx = cond_layers[0].cell_size[0];
        let base_dy = cond_layers[0].cell_size[1];
        if !base_dx.is_finite() || base_dx <= 0.0 || !base_dy.is_finite() || base_dy <= 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "multilayer MTJ Oersted cell spacing must be finite and positive",
            ));
        }

        let validate_layer = |layer: &MtjOerstedLayerSpec, label: &str| -> Result<()> {
            if layer.grid.contains(&0) {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!("{label} has zero grid dimension"),
                ));
            }
            if layer.cell_size.iter().any(|&v| !v.is_finite() || v <= 0.0)
                || layer.origin.iter().any(|&v| !v.is_finite())
            {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!("{label} has non-finite or non-positive geometry"),
                ));
            }
            if (layer.cell_size[0] - base_dx).abs() > 1.0e-12 * base_dx
                || (layer.cell_size[1] - base_dy).abs() > 1.0e-12 * base_dy
            {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!("{label} in-plane spacing does not match common (dx, dy)"),
                ));
            }
            if let Some(ref mask) = layer.active_mask {
                if mask.len() != layer.cell_count() {
                    return Err(EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        format!("{label} active_mask length mismatch"),
                    ));
                }
            }
            Ok(())
        };

        for (i, l) in mag_layers.iter().enumerate() {
            validate_layer(l, &format!("magnetic layer {i}"))?;
        }
        for (i, l) in cond_layers.iter().enumerate() {
            validate_layer(l, &format!("conducting layer {i}"))?;
        }

        if let Some(ref basis) = field_line_basis_per_mag_layer {
            if basis.len() != mag_layers.len() {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    "field_line_basis_per_mag_layer length must match mag_layers length",
                ));
            }
            for (i, (b, l)) in basis.iter().zip(mag_layers.iter()).enumerate() {
                if b.len() != l.cell_count() {
                    return Err(EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        format!("field_line_basis[{i}] length mismatch"),
                    ));
                }
                if b.iter().flatten().any(|v| !v.is_finite()) {
                    return Err(EngineError::with_code(
                        EngineErrorCode::NaNValue,
                        format!("field_line_basis[{i}] contains non-finite values"),
                    ));
                }
            }
        }

        // Compute common aligned XY lattice bounding box across all magnetic & conducting layers.
        let x_ref = cond_layers[0].origin[0];
        let y_ref = cond_layers[0].origin[1];
        let mut kx_min = i64::MAX;
        let mut kx_max = i64::MIN;
        let mut ky_min = i64::MAX;
        let mut ky_max = i64::MIN;
        for layer in mag_layers.iter().chain(cond_layers.iter()) {
            let kx0 = ((layer.origin[0] - x_ref) / base_dx).round() as i64;
            let ky0 = ((layer.origin[1] - y_ref) / base_dy).round() as i64;
            kx_min = kx_min.min(kx0);
            kx_max = kx_max.max(kx0 + layer.grid[0] as i64 - 1);
            ky_min = ky_min.min(ky0);
            ky_max = ky_max.max(ky0 + layer.grid[1] as i64 - 1);
        }
        let nx_common = (kx_max - kx_min + 1) as usize;
        let ny_common = (ky_max - ky_min + 1) as usize;
        let px = 2 * nx_common;
        let py = 2 * ny_common;
        let fft_xy = [px, py];

        let mag_xy_offsets: Vec<[usize; 2]> = mag_layers
            .iter()
            .map(|l| {
                let kx0 = ((l.origin[0] - x_ref) / base_dx).round() as i64;
                let ky0 = ((l.origin[1] - y_ref) / base_dy).round() as i64;
                [(kx0 - kx_min) as usize, (ky0 - ky_min) as usize]
            })
            .collect();
        let cond_xy_offsets: Vec<[usize; 2]> = cond_layers
            .iter()
            .map(|l| {
                let kx0 = ((l.origin[0] - x_ref) / base_dx).round() as i64;
                let ky0 = ((l.origin[1] - y_ref) / base_dy).round() as i64;
                [(kx0 - kx_min) as usize, (ky0 - ky_min) as usize]
            })
            .collect();

        let mut planner = FftPlanner::<f64>::new();
        let fft_x_fwd = planner.plan_fft_forward(px);
        let fft_x_inv = planner.plan_fft_inverse(px);
        let fft_y_fwd = planner.plan_fft_forward(py);
        let fft_y_inv = planner.plan_fft_inverse(py);

        // Identify bottom-most and top-most conducting layers for vertical lead closure.
        let mut bot_cond_layer_idx = 0usize;
        let mut top_cond_layer_idx = 0usize;
        let mut z_bot = f64::INFINITY;
        let mut z_top = f64::NEG_INFINITY;
        for (i, l) in cond_layers.iter().enumerate() {
            let lb = l.origin[2];
            let lt = l.origin[2] + (l.grid[2] as f64) * l.cell_size[2];
            if lb < z_bot {
                z_bot = lb;
                bot_cond_layer_idx = i;
            }
            if lt > z_top {
                z_top = lt;
                top_cond_layer_idx = i;
            }
        }

        let nx_i = nx_common as isize;
        let ny_i = ny_common as isize;
        let mut plane_kernels = Vec::new();
        for (dst_idx, dst) in mag_layers.iter().enumerate() {
            for dst_iz in 0..dst.grid[2] {
                let z_dst = dst.origin[2] + (dst_iz as f64 + 0.5) * dst.cell_size[2];
                for (src_idx, src) in cond_layers.iter().enumerate() {
                    let src_cell = [base_dx, base_dy, src.cell_size[2]];
                    for src_iz in 0..src.grid[2] {
                        let z_src = src.origin[2] + (src_iz as f64 + 0.5) * src.cell_size[2];
                        let dz_m = z_dst - z_src;
                        let mut gx = vec![Complex::new(0.0, 0.0); px * py];
                        let mut gy = vec![Complex::new(0.0, 0.0); px * py];
                        let mut gz = vec![Complex::new(0.0, 0.0); px * py];
                        for iy in -(ny_i - 1)..ny_i {
                            let wy = iy.rem_euclid(py as isize) as usize;
                            let dy_m = (iy as f64) * base_dy;
                            for ix in -(nx_i - 1)..nx_i {
                                let wx = ix.rem_euclid(px as isize) as usize;
                                let dx_m = (ix as f64) * base_dx;
                                let k = biot_savart_prism_kernel_m([dx_m, dy_m, dz_m], src_cell);
                                let idx = wx + px * wy;
                                gx[idx].re = k[0];
                                gy[idx].re = k[1];
                                gz[idx].re = k[2];
                            }
                        }
                        fft_2d_in_place(&mut gx, px, py, &fft_x_fwd, &fft_y_fwd);
                        fft_2d_in_place(&mut gy, px, py, &fft_x_fwd, &fft_y_fwd);
                        fft_2d_in_place(&mut gz, px, py, &fft_x_fwd, &fft_y_fwd);
                        plane_kernels.push(OerstedPlaneKernelSpectra {
                            dst_mag_layer: dst_idx,
                            dst_iz,
                            src_cond_layer: src_idx,
                            src_iz,
                            fft_xy,
                            gx,
                            gy,
                            gz,
                        });
                    }
                }
            }
        }

        let mut lead_kernels = Vec::new();
        if lead_closure == MtjOerstedLeadClosure::SemiInfiniteVerticalLeads {
            for (dst_idx, dst) in mag_layers.iter().enumerate() {
                for dst_iz in 0..dst.grid[2] {
                    let z_dst = dst.origin[2] + (dst_iz as f64 + 0.5) * dst.cell_size[2];
                    let s_top = (z_top - z_dst).max(0.0);
                    let s_bot = (z_dst - z_bot).max(0.0);
                    let mut top_gx = vec![Complex::new(0.0, 0.0); px * py];
                    let mut top_gy = vec![Complex::new(0.0, 0.0); px * py];
                    let mut bot_gx = vec![Complex::new(0.0, 0.0); px * py];
                    let mut bot_gy = vec![Complex::new(0.0, 0.0); px * py];
                    for iy in -(ny_i - 1)..ny_i {
                        let wy = iy.rem_euclid(py as isize) as usize;
                        let dy_m = (iy as f64) * base_dy;
                        for ix in -(nx_i - 1)..nx_i {
                            let wx = ix.rem_euclid(px as isize) as usize;
                            let dx_m = (ix as f64) * base_dx;
                            let kt = biot_savart_semi_infinite_lead_kernel_m(
                                dx_m, dy_m, s_top, base_dx, base_dy,
                            );
                            let kb = biot_savart_semi_infinite_lead_kernel_m(
                                dx_m, dy_m, s_bot, base_dx, base_dy,
                            );
                            let idx = wx + px * wy;
                            top_gx[idx].re = kt[0];
                            top_gy[idx].re = kt[1];
                            bot_gx[idx].re = kb[0];
                            bot_gy[idx].re = kb[1];
                        }
                    }
                    fft_2d_in_place(&mut top_gx, px, py, &fft_x_fwd, &fft_y_fwd);
                    fft_2d_in_place(&mut top_gy, px, py, &fft_x_fwd, &fft_y_fwd);
                    fft_2d_in_place(&mut bot_gx, px, py, &fft_x_fwd, &fft_y_fwd);
                    fft_2d_in_place(&mut bot_gy, px, py, &fft_x_fwd, &fft_y_fwd);
                    lead_kernels.push(OerstedLeadClosureSpectra {
                        dst_mag_layer: dst_idx,
                        dst_iz,
                        fft_xy,
                        top_gx,
                        top_gy,
                        bot_gx,
                        bot_gy,
                    });
                }
            }
        }

        Ok(Self {
            mag_layers,
            cond_layers,
            lead_closure,
            field_line_basis_per_mag_layer,
            fft_xy,
            mag_xy_offsets,
            cond_xy_offsets,
            bot_cond_layer_idx,
            top_cond_layer_idx,
            plane_kernels,
            lead_kernels,
            fft_x_fwd,
            fft_x_inv,
            fft_y_fwd,
            fft_y_inv,
        })
    }

    pub fn lead_closure(&self) -> MtjOerstedLeadClosure {
        self.lead_closure
    }

    pub fn plane_kernel_spectra(&self) -> &[OerstedPlaneKernelSpectra] {
        &self.plane_kernels
    }

    pub fn lead_closure_spectra(&self) -> &[OerstedLeadClosureSpectra] {
        &self.lead_kernels
    }

    /// Compute pillar-only self-current Oersted field `H_{oe}^{pillar}[J_c]` [A/m] per magnetic layer.
    pub fn compute_pillar_oersted_only(
        &self,
        j_c_per_cond_layer: &[Vec<[f64; 3]>],
    ) -> Result<Vec<Vec<[f64; 3]>>> {
        self.compute_oersted_fields(j_c_per_cond_layer, 0.0)
    }

    /// Compute total non-variational current-induced magnetic field
    /// `H_{oe,tot}(r, t) = H_{oe}^{pillar}[J_c](r, t) + I_FL(t) * h_FL(r)` [A/m]
    /// per magnetic layer. Inactive magnetic cells are identically zero.
    pub fn compute_oersted_fields(
        &self,
        j_c_per_cond_layer: &[Vec<[f64; 3]>],
        i_field_line_a: f64,
    ) -> Result<Vec<Vec<[f64; 3]>>> {
        if j_c_per_cond_layer.len() != self.cond_layers.len() {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "j_c_per_cond_layer length must match cond_layers length",
            ));
        }
        if !i_field_line_a.is_finite() {
            return Err(EngineError::with_code(
                EngineErrorCode::NaNValue,
                "i_field_line_a must be finite",
            ));
        }
        for (i, (j_layer, spec)) in j_c_per_cond_layer
            .iter()
            .zip(self.cond_layers.iter())
            .enumerate()
        {
            if j_layer.len() != spec.cell_count() {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!("j_c_per_cond_layer[{i}] cell count mismatch"),
                ));
            }
            if j_layer.iter().flatten().any(|v| !v.is_finite()) {
                return Err(EngineError::with_code(
                    EngineErrorCode::NaNValue,
                    format!("j_c_per_cond_layer[{i}] contains non-finite values"),
                ));
            }
        }

        let [px, py] = self.fft_xy;
        let fft_len = px * py;
        let inv_fft_scale = 1.0 / (fft_len as f64);

        // Forward 2D FFT of every conducting source plane once.
        let mut src_plane_offsets = Vec::with_capacity(self.cond_layers.len());
        let mut src_jx_hat: Vec<Vec<Complex<f64>>> = Vec::new();
        let mut src_jy_hat: Vec<Vec<Complex<f64>>> = Vec::new();
        let mut src_jz_hat: Vec<Vec<Complex<f64>>> = Vec::new();
        for (src_idx, (spec, j_layer)) in self
            .cond_layers
            .iter()
            .zip(j_c_per_cond_layer.iter())
            .enumerate()
        {
            src_plane_offsets.push(src_jx_hat.len());
            let [nx, ny, nz] = spec.grid;
            let [ox, oy] = self.cond_xy_offsets[src_idx];
            for iz in 0..nz {
                let mut fx = vec![Complex::new(0.0, 0.0); fft_len];
                let mut fy = vec![Complex::new(0.0, 0.0); fft_len];
                let mut fz = vec![Complex::new(0.0, 0.0); fft_len];
                for iy in 0..ny {
                    for ix in 0..nx {
                        let cell = ix + nx * (iy + ny * iz);
                        if !spec.is_active(cell) {
                            continue;
                        }
                        let j = j_layer[cell];
                        let dst = (ix + ox) + px * (iy + oy);
                        fx[dst].re = j[0];
                        fy[dst].re = j[1];
                        fz[dst].re = j[2];
                    }
                }
                fft_2d_in_place(&mut fx, px, py, &self.fft_x_fwd, &self.fft_y_fwd);
                fft_2d_in_place(&mut fy, px, py, &self.fft_x_fwd, &self.fft_y_fwd);
                fft_2d_in_place(&mut fz, px, py, &self.fft_x_fwd, &self.fft_y_fwd);
                src_jx_hat.push(fx);
                src_jy_hat.push(fy);
                src_jz_hat.push(fz);
            }
        }

        let bot_plane_id = src_plane_offsets[self.bot_cond_layer_idx];
        let top_plane_id = src_plane_offsets[self.top_cond_layer_idx]
            + (self.cond_layers[self.top_cond_layer_idx].grid[2] - 1);
        let total_src_planes = src_jx_hat.len();

        let mut out: Vec<Vec<[f64; 3]>> = self
            .mag_layers
            .iter()
            .map(|l| vec![[0.0; 3]; l.cell_count()])
            .collect();

        let mut hx_hat = vec![Complex::new(0.0, 0.0); fft_len];
        let mut hy_hat = vec![Complex::new(0.0, 0.0); fft_len];
        let mut hz_hat = vec![Complex::new(0.0, 0.0); fft_len];

        let mut kernel_cursor = 0usize;
        let mut lead_cursor = 0usize;
        for (dst_idx, dst) in self.mag_layers.iter().enumerate() {
            let [nx, ny, nz] = dst.grid;
            let [ox, oy] = self.mag_xy_offsets[dst_idx];
            for dst_iz in 0..nz {
                hx_hat.fill(Complex::new(0.0, 0.0));
                hy_hat.fill(Complex::new(0.0, 0.0));
                hz_hat.fill(Complex::new(0.0, 0.0));

                for src_plane in 0..total_src_planes {
                    let k = &self.plane_kernels[kernel_cursor];
                    kernel_cursor += 1;
                    let jx = &src_jx_hat[src_plane];
                    let jy = &src_jy_hat[src_plane];
                    let jz = &src_jz_hat[src_plane];
                    for i in 0..fft_len {
                        // H = J x G
                        hx_hat[i] += jy[i] * k.gz[i] - jz[i] * k.gy[i];
                        hy_hat[i] += jz[i] * k.gx[i] - jx[i] * k.gz[i];
                        hz_hat[i] += jx[i] * k.gy[i] - jy[i] * k.gx[i];
                    }
                }

                if self.lead_closure == MtjOerstedLeadClosure::SemiInfiniteVerticalLeads {
                    let lk = &self.lead_kernels[lead_cursor];
                    lead_cursor += 1;
                    let jz_top = &src_jz_hat[top_plane_id];
                    let jz_bot = &src_jz_hat[bot_plane_id];
                    for i in 0..fft_len {
                        hx_hat[i] -= jz_top[i] * lk.top_gy[i] + jz_bot[i] * lk.bot_gy[i];
                        hy_hat[i] += jz_top[i] * lk.top_gx[i] + jz_bot[i] * lk.bot_gx[i];
                    }
                }

                fft_2d_in_place(&mut hx_hat, px, py, &self.fft_x_inv, &self.fft_y_inv);
                fft_2d_in_place(&mut hy_hat, px, py, &self.fft_x_inv, &self.fft_y_inv);
                fft_2d_in_place(&mut hz_hat, px, py, &self.fft_x_inv, &self.fft_y_inv);

                let layer_out = &mut out[dst_idx];
                for iy in 0..ny {
                    for ix in 0..nx {
                        let cell = ix + nx * (iy + ny * dst_iz);
                        if !dst.is_active(cell) {
                            continue;
                        }
                        let src = (ix + ox) + px * (iy + oy);
                        layer_out[cell] = [
                            hx_hat[src].re * inv_fft_scale,
                            hy_hat[src].re * inv_fft_scale,
                            hz_hat[src].re * inv_fft_scale,
                        ];
                    }
                }
            }

            if i_field_line_a != 0.0 {
                if let Some(ref basis_layers) = self.field_line_basis_per_mag_layer {
                    let basis = &basis_layers[dst_idx];
                    let layer_out = &mut out[dst_idx];
                    for cell in 0..dst.cell_count() {
                        if !dst.is_active(cell) {
                            continue;
                        }
                        layer_out[cell][0] += i_field_line_a * basis[cell][0];
                        layer_out[cell][1] += i_field_line_a * basis[cell][1];
                        layer_out[cell][2] += i_field_line_a * basis[cell][2];
                    }
                }
            }
        }

        Ok(out)
    }
}

fn fft_2d_in_place(
    data: &mut [Complex<f64>],
    px: usize,
    py: usize,
    fft_x: &Arc<dyn Fft<f64>>,
    fft_y: &Arc<dyn Fft<f64>>,
) {
    let mut scratch_x = vec![Complex::new(0.0, 0.0); fft_x.get_inplace_scratch_len()];
    for iy in 0..py {
        let row = &mut data[iy * px..(iy + 1) * px];
        fft_x.process_with_scratch(row, &mut scratch_x);
    }
    let mut col = vec![Complex::new(0.0, 0.0); py];
    let mut scratch_y = vec![Complex::new(0.0, 0.0); fft_y.get_inplace_scratch_len()];
    for ix in 0..px {
        for iy in 0..py {
            col[iy] = data[ix + px * iy];
        }
        fft_y.process_with_scratch(&mut col, &mut scratch_y);
        for iy in 0..py {
            data[ix + px * iy] = col[iy];
        }
    }
}
