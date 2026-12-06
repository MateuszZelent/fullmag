//! CPU reference oracle for MTJ terminal electrical, spin-diode lock-in,
//! online polarity-agnostic vortex core tracking, and moving-aperture
//! core-local energy (`docs/physics/1040` §2.1–2.3).
//!
//! All formulas here match the CUDA device-resident reductions in
//! `backends/fdm/gpu/cuda/observables/mtj_observables.cu`, `circuit_network.hpp`,
//! and `packages/fullmag-py/src/fullmag/analysis/vortex.py` bit-for-bit in FP64.

use crate::circuit::MtjCircuitStageSnapshot;
use crate::{CubicAnisotropyConfig, UniaxialAnisotropyConfig, Vector3, MU0};

/// Default minimum peak `|m_z|` required to classify a vortex core (`docs/physics/1040` §2.3).
pub const DEFAULT_VORTEX_MIN_ABS_MZ: f64 = 0.5;
/// Default centroid localization exponent `q` in `w_i = max(P * m_z, 0)^q` (`1040` Eq. 102).
pub const DEFAULT_VORTEX_WEIGHT_POWER: f64 = 4.0;
/// Default inner core exclusion radius `r_in` [m] for chirality circulation (`1040` Eq. 111).
pub const DEFAULT_VORTEX_CHIRALITY_R_IN_M: f64 = 15.0e-9;
/// Default moving-aperture radius `r_ap` [m] for core-local energy (`1040` Eq. 119).
pub const DEFAULT_VORTEX_LOCAL_ENERGY_APERTURE_M: f64 = 16.0e-9;

/// Pure CPU MTJ electrical & spin-diode lock-in observables matching
/// `fullmag_mtj_electrical_observables_v1` and `docs/physics/1040` §2.1–2.2.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MtjElectricalObservables {
    pub time_s: f64,
    pub mtj_resistance_ohm: f64,
    pub mtj_conductance_s: f64,
    pub mtj_voltage_v: f64,
    pub mtj_current_a: f64,
    pub mtj_tmr_ratio: f64,
    pub mtj_joule_power_w: f64,
    pub mtj_breakdown_ratio: f64,
    pub spin_diode_rectified_voltage_v: f64,
    pub spin_diode_in_phase_v: f64,
    pub spin_diode_quadrature_v: f64,
    pub spin_diode_sensitivity_v_per_w: f64,
}

/// Configuration for the online polarity-agnostic vortex core tracker and
/// moving-aperture core-local energy (`docs/physics/1040` §2.3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VortexTrackerConfig {
    pub min_abs_mz: f64,
    pub weight_power: f64,
    pub chirality_r_in_m: f64,
    pub local_energy_aperture_m: f64,
}

impl Default for VortexTrackerConfig {
    fn default() -> Self {
        Self {
            min_abs_mz: DEFAULT_VORTEX_MIN_ABS_MZ,
            weight_power: DEFAULT_VORTEX_WEIGHT_POWER,
            chirality_r_in_m: DEFAULT_VORTEX_CHIRALITY_R_IN_M,
            local_energy_aperture_m: DEFAULT_VORTEX_LOCAL_ENERGY_APERTURE_M,
        }
    }
}

/// Read-only view of one structured FDM magnetic layer for online vortex core tracking
/// and moving-aperture conservative energy integration (`VortexCoreLocalEnergy`).
///
/// Conservative energy terms match GPU `multilayer_layer_scalars_kernel` and
/// `mtj_observables.cu` term-for-term; non-variational Oersted `H_oe` is intentionally excluded.
#[derive(Debug, Clone)]
pub struct VortexLayerFieldView<'a> {
    pub grid: [usize; 3],
    pub cell_size_m: [f64; 3],
    pub origin_xy_m: [f64; 2],
    pub ms_apm: f64,
    pub m: &'a [[f64; 3]],
    pub active_mask: Option<&'a [bool]>,
    /// Optional precomputed total conservative energy density `e_total(i)` [J/m^3] per cell.
    /// When `Some`, `E_core` integrates `e_total_j_per_m3[i] * dx * dy * dz` directly.
    /// When `None`, `E_core` evaluates each conservative term from the optional field slices
    /// and anisotropy configs below.
    pub e_total_j_per_m3: Option<&'a [f64]>,
    pub h_ex_apm: Option<&'a [[f64; 3]]>,
    pub h_demag_apm: Option<&'a [[f64; 3]]>,
    pub external_field_apm: Option<[f64; 3]>,
    pub uniaxial_anisotropy: Option<UniaxialAnisotropyConfig>,
    pub ms_field: Option<&'a [f64]>,
    pub ku1_field: Option<&'a [f64]>,
    pub ku2_field: Option<&'a [f64]>,
    pub anisotropy_axis_field: Option<&'a [Vector3]>,
    pub cubic_anisotropy: Option<CubicAnisotropyConfig>,
    pub h_dmi_apm: Option<&'a [[f64; 3]]>,
    pub h_rotated_dmi_apm: Option<&'a [[f64; 3]]>,
}

/// Pure CPU online vortex core state + moving-aperture local energy matching
/// `fullmag_vortex_core_state_v1` and `docs/physics/1040` §2.3.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VortexCoreObservables {
    pub time_s: f64,
    pub x_m: f64,
    pub y_m: f64,
    pub polarity: i32,
    pub chirality: i32,
    pub core_radius_m: f64,
    pub core_local_energy_j: f64,
    pub circulation_raw: f64,
    pub peak_abs_mz: f64,
    pub multi_core_detected: bool,
}

/// Evaluate all 11 MTJ electrical & spin-diode lock-in observables directly from the
/// frozen stage snapshot seam without re-evaluating BDR or circuit equations.
pub fn evaluate_mtj_electrical_observables(
    snap: &MtjCircuitStageSnapshot,
) -> MtjElectricalObservables {
    let mtj_tmr_ratio = if snap.r_p_ref_ohm > 0.0 {
        (snap.r_mtj_ohm - snap.r_p_ref_ohm) / snap.r_p_ref_ohm
    } else {
        0.0
    };
    let mtj_breakdown_ratio = if snap.v_breakdown_v > 0.0 {
        snap.max_barrier_voltage_v / snap.v_breakdown_v
    } else {
        0.0
    };

    let (
        spin_diode_rectified_voltage_v,
        spin_diode_in_phase_v,
        spin_diode_quadrature_v,
        spin_diode_sensitivity_v_per_w,
    ) = if snap.lockin_weight_s > 0.0 {
        let inv_w = 1.0 / snap.lockin_weight_s;
        let v_dc_mean = snap.lockin_v_dc_acc * inv_w;
        let v_rec = v_dc_mean - snap.v_dc_baseline_v;
        let v_in_phase = 2.0 * snap.lockin_in_phase_acc * inv_w;
        let v_quad = 2.0 * snap.lockin_quad_acc * inv_w;
        let sensitivity = if snap.rf_power_w > 0.0 {
            v_rec / snap.rf_power_w
        } else {
            0.0
        };
        (v_rec, v_in_phase, v_quad, sensitivity)
    } else {
        (0.0, 0.0, 0.0, 0.0)
    };

    MtjElectricalObservables {
        time_s: snap.time_s,
        mtj_resistance_ohm: snap.r_mtj_ohm,
        mtj_conductance_s: snap.g_mtj_s,
        mtj_voltage_v: snap.v_mtj_v,
        mtj_current_a: snap.i_mtj_a,
        mtj_tmr_ratio,
        mtj_joule_power_w: snap.joule_power_w,
        mtj_breakdown_ratio,
        spin_diode_rectified_voltage_v,
        spin_diode_in_phase_v,
        spin_diode_quadrature_v,
        spin_diode_sensitivity_v_per_w,
    }
}

#[inline]
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn normalize_axis(axis: [f64; 3]) -> [f64; 3] {
    let n = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    if n > 0.0 && n.is_finite() {
        [axis[0] / n, axis[1] / n, axis[2] / n]
    } else {
        [0.0, 0.0, 0.0]
    }
}

fn expelled_vortex_state(time_s: f64, peak_abs_mz: f64) -> VortexCoreObservables {
    VortexCoreObservables {
        time_s,
        x_m: f64::NAN,
        y_m: f64::NAN,
        polarity: 0,
        chirality: 0,
        core_radius_m: f64::NAN,
        core_local_energy_j: f64::NAN,
        circulation_raw: 0.0,
        peak_abs_mz,
        multi_core_detected: false,
    }
}

/// Evaluate the polarity-agnostic 5-field `VortexCoreState`, `multi_core_detected`,
/// and moving-aperture `VortexCoreLocalEnergy` on one structured FDM magnetic layer.
///
/// Implements `docs/physics/1040` Eqs. (100)–(119) verbatim in FP64:
/// - `i* = argmax |m_z|` (deterministic lowest flat cell index on tie).
/// - Expelled when `|m_z[i*]| < min_abs_mz` (or `< 1e-30` / non-finite): `P = 0, C = 0`, `NaN` scalars.
/// - `P = sgn(m_z[i*])`, `w_i = max(P * m_z[i], 0)^weight_power` (uniform cell volume cancels).
/// - `X_c = sum(w_i * r_i) / sum(w_i)`, `r_core = sqrt(sum(w_i * |r_i - X_c|^2) / sum(w_i))`.
/// - Normalized circulation over `r >= chirality_r_in_m`: `+1` = CCW viewed from `+z`.
/// - `multi_core_detected` if any active cell with `r > max(3 * r_core, 2 * r_in)` has `|m_z| >= min_abs_mz`.
/// - `E_core` integrates total conservative energy over active cells with `|r_i - X_c| <= r_ap`.
pub fn evaluate_vortex_core_observables(
    layer: &VortexLayerFieldView<'_>,
    config: &VortexTrackerConfig,
    time_s: f64,
) -> VortexCoreObservables {
    let [nx, ny, nz] = layer.grid;
    let [dx, dy, dz] = layer.cell_size_m;
    let cell_count = nx.saturating_mul(ny).saturating_mul(nz);
    if cell_count == 0
        || layer.m.len() < cell_count
        || !config.min_abs_mz.is_finite()
        || config.min_abs_mz < 0.0
        || !config.weight_power.is_finite()
        || config.weight_power <= 0.0
        || !config.chirality_r_in_m.is_finite()
        || config.chirality_r_in_m < 0.0
        || !config.local_energy_aperture_m.is_finite()
        || config.local_energy_aperture_m <= 0.0
    {
        return expelled_vortex_state(time_s, 0.0);
    }

    let is_active = |idx: usize| -> bool {
        layer
            .active_mask
            .is_none_or(|mask| mask.get(idx).copied().unwrap_or(false))
    };

    // Pass 1: Polarity-agnostic peak |m_z| with deterministic lowest-index tie-break,
    // and simultaneous P=+1 / P=-1 centroid sums so Pass 1 mirrors the GPU reduction.
    let mut peak_abs_mz = -1.0_f64;
    let mut peak_mz = 0.0_f64;
    let mut sum_w_pos = 0.0_f64;
    let mut sum_wx_pos = 0.0_f64;
    let mut sum_wy_pos = 0.0_f64;
    let mut sum_w_neg = 0.0_f64;
    let mut sum_wx_neg = 0.0_f64;
    let mut sum_wy_neg = 0.0_f64;

    let q = config.weight_power;
    for iz in 0..nz {
        let z_base = iz * ny;
        for iy in 0..ny {
            let y_m = layer.origin_xy_m[1] + (iy as f64 + 0.5) * dy;
            let row_base = (z_base + iy) * nx;
            for ix in 0..nx {
                let idx = row_base + ix;
                if !is_active(idx) {
                    continue;
                }
                let mz = layer.m[idx][2];
                let abs_mz = mz.abs();
                if abs_mz > peak_abs_mz {
                    peak_abs_mz = abs_mz;
                    peak_mz = mz;
                }
                let x_m = layer.origin_xy_m[0] + (ix as f64 + 0.5) * dx;
                if mz > 0.0 {
                    let w = mz.powf(q);
                    sum_w_pos += w;
                    sum_wx_pos += w * x_m;
                    sum_wy_pos += w * y_m;
                } else if mz < 0.0 {
                    let w = (-mz).powf(q);
                    sum_w_neg += w;
                    sum_wx_neg += w * x_m;
                    sum_wy_neg += w * y_m;
                }
            }
        }
    }

    if !peak_abs_mz.is_finite() || peak_abs_mz < config.min_abs_mz || peak_abs_mz < 1.0e-30 {
        return expelled_vortex_state(time_s, peak_abs_mz.max(0.0));
    }

    let polarity = if peak_mz > 0.0 { 1 } else { -1 };
    let (total_w, sum_wx, sum_wy) = if polarity > 0 {
        (sum_w_pos, sum_wx_pos, sum_wy_pos)
    } else {
        (sum_w_neg, sum_wx_neg, sum_wy_neg)
    };
    if !total_w.is_finite() || total_w < 1.0e-30 {
        return expelled_vortex_state(time_s, peak_abs_mz);
    }

    let x_c = sum_wx / total_w;
    let y_c = sum_wy / total_w;

    // Precompute normalized anisotropy axes matching multilayer_bb.cu.
    let uni_u = layer
        .uniaxial_anisotropy
        .as_ref()
        .map(|u| (normalize_axis(u.axis), u.ku1, u.ku2));
    let has_uniaxial = uni_u.is_some()
        || layer.ku1_field.is_some()
        || layer.ku2_field.is_some();
    let default_uni_u = uni_u.map_or([0.0, 0.0, 1.0], |(u, _, _)| u);
    let default_ku1 = uni_u.map_or(0.0, |(_, ku1, _)| ku1);
    let default_ku2 = uni_u.map_or(0.0, |(_, _, ku2)| ku2);
    let cub_axes = layer.cubic_anisotropy.as_ref().map(|c| {
        let c1 = normalize_axis(c.axis1);
        let c2 = normalize_axis(c.axis2);
        let c3 = cross3(c1, c2);
        (c1, c2, c3, c.kc1, c.kc2, c.kc3)
    });

    let vol = dx * dy * dz;
    let r_in_sq = config.chirality_r_in_m * config.chirality_r_in_m;
    let r_ap_sq = config.local_energy_aperture_m * config.local_energy_aperture_m;
    let pol_f = f64::from(polarity);

    // Pass 2: Second-moment core radius, normalized annulus circulation, and moving-aperture E_core.
    let mut sum_w_r2 = 0.0_f64;
    let mut circ_num = 0.0_f64;
    let mut circ_den = 0.0_f64;
    let mut core_local_energy_j = 0.0_f64;

    for iz in 0..nz {
        let z_base = iz * ny;
        for iy in 0..ny {
            let y_m = layer.origin_xy_m[1] + (iy as f64 + 0.5) * dy;
            let dy_c = y_m - y_c;
            let row_base = (z_base + iy) * nx;
            for ix in 0..nx {
                let idx = row_base + ix;
                if !is_active(idx) {
                    continue;
                }
                let x_m = layer.origin_xy_m[0] + (ix as f64 + 0.5) * dx;
                let dx_c = x_m - x_c;
                let r_sq = dx_c * dx_c + dy_c * dy_c;

                let m = layer.m[idx];
                let pmz = pol_f * m[2];
                if pmz > 0.0 {
                    sum_w_r2 += pmz.powf(q) * r_sq;
                }

                if r_sq >= r_in_sq {
                    let r = r_sq.sqrt();
                    let m_perp = m[0].hypot(m[1]);
                    circ_num += dx_c * m[1] - dy_c * m[0];
                    circ_den += r * m_perp;
                }

                if r_sq <= r_ap_sq {
                    if let Some(e_den) = layer.e_total_j_per_m3.filter(|s| s.len() >= cell_count) {
                        core_local_energy_j += e_den[idx] * vol;
                    } else {
                        let ms_i = layer
                            .ms_field
                            .and_then(|f| f.get(idx).copied())
                            .unwrap_or(layer.ms_apm);
                        let w_mag = MU0 * ms_i * vol;
                        let mut cell_e = 0.0_f64;
                        if let Some(h_ex) = layer.h_ex_apm.filter(|s| s.len() >= cell_count) {
                            cell_e += -0.5 * w_mag * dot3(m, h_ex[idx]);
                        }
                        if let Some(h_demag) = layer.h_demag_apm.filter(|s| s.len() >= cell_count) {
                            cell_e += -0.5 * w_mag * dot3(m, h_demag[idx]);
                        }
                        if let Some(h_ext) = layer.external_field_apm {
                            cell_e += -w_mag * dot3(m, h_ext);
                        }
                        if has_uniaxial {
                            let ku1_i = layer
                                .ku1_field
                                .and_then(|f| f.get(idx).copied())
                                .unwrap_or(default_ku1);
                            let ku2_i = layer
                                .ku2_field
                                .and_then(|f| f.get(idx).copied())
                                .unwrap_or(default_ku2);
                            let u_i = layer
                                .anisotropy_axis_field
                                .and_then(|f| f.get(idx).copied())
                                .map(normalize_axis)
                                .unwrap_or(default_uni_u);
                            let a = dot3(m, u_i);
                            let a2 = a * a;
                            cell_e += -vol * (ku1_i * a2 + ku2_i * a2 * a2);
                        }
                        if let Some((c1, c2, c3, kc1, kc2, kc3)) = cub_axes {
                            let p = dot3(m, c1);
                            let q_c = dot3(m, c2);
                            let r_c = dot3(m, c3);
                            let p2 = p * p;
                            let q2 = q_c * q_c;
                            let r2 = r_c * r_c;
                            let sigma = p2 * q2 + q2 * r2 + p2 * r2;
                            cell_e += vol * (kc1 * sigma + kc2 * p2 * q2 * r2 + kc3 * sigma * sigma);
                        }
                        if let Some(h_dmi) = layer.h_dmi_apm.filter(|s| s.len() >= cell_count) {
                            cell_e += -0.5 * w_mag * dot3(m, h_dmi[idx]);
                        }
                        if let Some(h_rdmi) =
                            layer.h_rotated_dmi_apm.filter(|s| s.len() >= cell_count)
                        {
                            cell_e += -0.5 * w_mag * dot3(m, h_rdmi[idx]);
                        }
                        core_local_energy_j += cell_e;
                    }
                }
            }
        }
    }

    let core_radius_m = (sum_w_r2 / total_w).max(0.0).sqrt();
    let circulation_raw = if circ_den > 1.0e-30 {
        circ_num / circ_den
    } else {
        0.0
    };
    let chirality = if circulation_raw > 0.0 {
        1
    } else if circulation_raw < 0.0 {
        -1
    } else {
        0
    };

    // Pass 3: Far-field secondary core detection beyond max(3 * r_core, 2 * chirality_r_in_m).
    let exclusion_r = (3.0 * core_radius_m).max(2.0 * config.chirality_r_in_m);
    let exclusion_r_sq = exclusion_r * exclusion_r;
    let mut multi_core_detected = false;
    'outer: for iz in 0..nz {
        let z_base = iz * ny;
        for iy in 0..ny {
            let y_m = layer.origin_xy_m[1] + (iy as f64 + 0.5) * dy;
            let dy_c = y_m - y_c;
            let row_base = (z_base + iy) * nx;
            for ix in 0..nx {
                let idx = row_base + ix;
                if !is_active(idx) {
                    continue;
                }
                let x_m = layer.origin_xy_m[0] + (ix as f64 + 0.5) * dx;
                let dx_c = x_m - x_c;
                let r_sq = dx_c * dx_c + dy_c * dy_c;
                if r_sq > exclusion_r_sq && layer.m[idx][2].abs() >= config.min_abs_mz {
                    multi_core_detected = true;
                    break 'outer;
                }
            }
        }
    }

    VortexCoreObservables {
        time_s,
        x_m: x_c,
        y_m: y_c,
        polarity,
        chirality,
        core_radius_m,
        core_local_energy_j,
        circulation_raw,
        peak_abs_mz,
        multi_core_detected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_vortex_disk(
        nx: usize,
        ny: usize,
        nz: usize,
        dx: f64,
        dy: f64,
        disk_radius_m: f64,
        core_xy: [f64; 2],
        core_width_m: f64,
        polarity: i32,
        chirality: i32,
        edge_mz_cant: f64,
    ) -> (Vec<[f64; 3]>, Vec<bool>, [f64; 2]) {
        let origin_xy = [-0.5 * nx as f64 * dx, -0.5 * ny as f64 * dy];
        let mut m = vec![[0.0; 3]; nx * ny * nz];
        let mut mask = vec![false; nx * ny * nz];
        let pol = f64::from(polarity);
        let chir = f64::from(chirality);

        for iz in 0..nz {
            for iy in 0..ny {
                let y = origin_xy[1] + (iy as f64 + 0.5) * dy;
                for ix in 0..nx {
                    let x = origin_xy[0] + (ix as f64 + 0.5) * dx;
                    let idx = ix + nx * (iy + ny * iz);
                    if x * x + y * y > disk_radius_m * disk_radius_m {
                        continue;
                    }
                    mask[idx] = true;
                    let rx = x - core_xy[0];
                    let ry = y - core_xy[1];
                    let r = rx.hypot(ry);
                    let u = r / core_width_m;
                    let core_mz = pol * (-u * u).exp();
                    let mz = (core_mz + edge_mz_cant).clamp(-0.999999999, 0.999999999);
                    let m_perp = (1.0 - mz * mz).max(0.0).sqrt();
                    let (mx, my) = if r > 1.0e-18 {
                        (-chir * ry / r * m_perp, chir * rx / r * m_perp)
                    } else {
                        (0.0, 0.0)
                    };
                    let norm = (mx * mx + my * my + mz * mz).sqrt();
                    m[idx] = [mx / norm, my / norm, mz / norm];
                }
            }
        }
        (m, mask, origin_xy)
    }

    #[test]
    fn electrical_observables_match_4t_2t_and_lockin_formulas() {
        let snap_outside = MtjCircuitStageSnapshot {
            time_s: 1.0e-9,
            v_mtj_v: 0.285,
            i_mtj_a: 1.0e-3,
            r_mtj_ohm: 285.0,
            g_mtj_s: 1.0 / 250.0,
            r_p_ref_ohm: 150.0,
            r_series_ohm: 35.0,
            joule_power_w: 0.25 * 1.0e-3 + 35.0 * 1.0e-6,
            max_barrier_voltage_v: 0.25,
            v_breakdown_v: 1.25,
            lockin_v_dc_acc: 0.0,
            lockin_in_phase_acc: 0.0,
            lockin_quad_acc: 0.0,
            lockin_weight_s: 0.0,
            rf_power_w: 1.0e-5,
            v_dc_baseline_v: 0.285,
        };
        let obs = evaluate_mtj_electrical_observables(&snap_outside);
        assert_eq!(obs.time_s, 1.0e-9);
        assert!((obs.mtj_resistance_ohm - 285.0).abs() < 1.0e-15);
        assert!((obs.mtj_conductance_s - 1.0 / 250.0).abs() < 1.0e-15);
        assert!((obs.mtj_tmr_ratio - 0.9).abs() < 1.0e-15);
        assert!((obs.mtj_breakdown_ratio - 0.2).abs() < 1.0e-15);
        assert_eq!(obs.spin_diode_rectified_voltage_v, 0.0);
        assert_eq!(obs.spin_diode_in_phase_v, 0.0);
        assert_eq!(obs.spin_diode_quadrature_v, 0.0);
        assert_eq!(obs.spin_diode_sensitivity_v_per_w, 0.0);

        let mut snap_lockin = snap_outside;
        let w = 2.0e-8;
        snap_lockin.lockin_weight_s = w;
        snap_lockin.lockin_v_dc_acc = (0.285 + 2.5e-4) * w;
        snap_lockin.lockin_in_phase_acc = 0.5 * 1.2e-2 * w;
        snap_lockin.lockin_quad_acc = -0.5 * 3.0e-3 * w;
        let obs_rf = evaluate_mtj_electrical_observables(&snap_lockin);
        assert!((obs_rf.spin_diode_rectified_voltage_v - 2.5e-4).abs() < 1.0e-15);
        assert!((obs_rf.spin_diode_in_phase_v - 1.2e-2).abs() < 1.0e-15);
        assert!((obs_rf.spin_diode_quadrature_v - (-3.0e-3)).abs() < 1.0e-15);
        assert!((obs_rf.spin_diode_sensitivity_v_per_w - 25.0).abs() < 1.0e-11);
    }

    #[test]
    fn vortex_tracker_recovers_all_four_pc_states_with_positive_edge_canting() {
        let nx = 64;
        let ny = 64;
        let nz = 2;
        let dx = 5.0e-9;
        let dy = 5.0e-9;
        let dz = 10.0e-9;
        let core_target = [32.0e-9, -24.0e-9];
        let cfg = VortexTrackerConfig::default();

        for polarity in [-1, 1] {
            for chirality in [-1, 1] {
                // Positive +0.05 edge canting explicitly tests regression against old +m_z-first bias.
                let (m, mask, origin_xy) = synthetic_vortex_disk(
                    nx,
                    ny,
                    nz,
                    dx,
                    dy,
                    150.0e-9,
                    core_target,
                    14.0e-9,
                    polarity,
                    chirality,
                    0.05,
                );
                let view = VortexLayerFieldView {
                    grid: [nx, ny, nz],
                    cell_size_m: [dx, dy, dz],
                    origin_xy_m: origin_xy,
                    ms_apm: 5.5e5,
                    m: &m,
                    active_mask: Some(&mask),
                    e_total_j_per_m3: None,
                    h_ex_apm: None,
                    h_demag_apm: None,
                    external_field_apm: None,
                    uniaxial_anisotropy: None,
                    ms_field: None,
                    ku1_field: None,
                    ku2_field: None,
                    anisotropy_axis_field: None,
                    cubic_anisotropy: None,
                    h_dmi_apm: None,
                    h_rotated_dmi_apm: None,
                };
                let res = evaluate_vortex_core_observables(&view, &cfg, 5.0e-10);
                assert_eq!(res.polarity, polarity, "polarity mismatch for ({polarity}, {chirality})");
                assert_eq!(res.chirality, chirality, "chirality mismatch for ({polarity}, {chirality})");
                assert!(
                    (res.x_m - core_target[0]).abs() < 1.5e-9,
                    "x_m={} target={} for ({polarity},{chirality})",
                    res.x_m,
                    core_target[0]
                );
                assert!(
                    (res.y_m - core_target[1]).abs() < 1.5e-9,
                    "y_m={} target={} for ({polarity},{chirality})",
                    res.y_m,
                    core_target[1]
                );
                assert!(res.core_radius_m > 3.0e-9 && res.core_radius_m < 25.0e-9);
                assert!(!res.multi_core_detected);
            }
        }
    }

    #[test]
    fn vortex_tracker_detects_expelled_and_multi_core_states() {
        let nx = 48;
        let ny = 48;
        let nz = 1;
        let dx = 5.0e-9;
        let dy = 5.0e-9;
        let dz = 10.0e-9;
        let origin_xy = [-0.5 * nx as f64 * dx, -0.5 * ny as f64 * dy];
        let cfg = VortexTrackerConfig::default();

        // Uniform in-plane state -> expelled (P=0, C=0, NaN coordinates/radius/energy).
        let m_inplane = vec![[1.0, 0.0, 0.05]; nx * ny * nz];
        let view_exp = VortexLayerFieldView {
            grid: [nx, ny, nz],
            cell_size_m: [dx, dy, dz],
            origin_xy_m: origin_xy,
            ms_apm: 5.5e5,
            m: &m_inplane,
            active_mask: None,
            e_total_j_per_m3: None,
            h_ex_apm: None,
            h_demag_apm: None,
            external_field_apm: None,
            uniaxial_anisotropy: None,
            ms_field: None,
            ku1_field: None,
            ku2_field: None,
            anisotropy_axis_field: None,
            cubic_anisotropy: None,
            h_dmi_apm: None,
            h_rotated_dmi_apm: None,
        };
        let expelled = evaluate_vortex_core_observables(&view_exp, &cfg, 0.0);
        assert_eq!(expelled.polarity, 0);
        assert_eq!(expelled.chirality, 0);
        assert!(expelled.x_m.is_nan());
        assert!(expelled.y_m.is_nan());
        assert!(expelled.core_radius_m.is_nan());
        assert!(expelled.core_local_energy_j.is_nan());
        assert!(!expelled.multi_core_detected);

        // Two separated cores -> multi_core_detected == true.
        let (mut m_two, mask, _) = synthetic_vortex_disk(
            nx,
            ny,
            nz,
            dx,
            dy,
            115.0e-9,
            [-50.0e-9, 0.0],
            10.0e-9,
            1,
            1,
            0.0,
        );
        // Inject a unit-norm secondary -m_z core (|m_z| = 0.72 < primary peak ~0.8825,
        // >= min_abs_mz = 0.5) at (+50 nm, 0).
        let ix2 = 34;
        let iy2 = 24;
        m_two[ix2 + nx * iy2] = [(1.0_f64 - 0.72 * 0.72).sqrt(), 0.0, -0.72];
        let view_two = VortexLayerFieldView {
            grid: [nx, ny, nz],
            cell_size_m: [dx, dy, dz],
            origin_xy_m: origin_xy,
            ms_apm: 5.5e5,
            m: &m_two,
            active_mask: Some(&mask),
            e_total_j_per_m3: None,
            h_ex_apm: None,
            h_demag_apm: None,
            external_field_apm: None,
            uniaxial_anisotropy: None,
            ms_field: None,
            ku1_field: None,
            ku2_field: None,
            anisotropy_axis_field: None,
            cubic_anisotropy: None,
            h_dmi_apm: None,
            h_rotated_dmi_apm: None,
        };
        let two_res = evaluate_vortex_core_observables(&view_two, &cfg, 1.0e-9);
        assert_eq!(two_res.polarity, 1);
        assert!(two_res.multi_core_detected);
    }

    #[test]
    fn vortex_core_local_energy_matches_analytic_moving_aperture_integral() {
        let nx = 32;
        let ny = 32;
        let nz = 2;
        let dx = 4.0e-9;
        let dy = 4.0e-9;
        let dz = 5.0e-9;
        let vol = dx * dy * dz;
        let ms = 8.0e5;
        let (m, mask, origin_xy) = synthetic_vortex_disk(
            nx,
            ny,
            nz,
            dx,
            dy,
            60.0e-9,
            [12.0e-9, -8.0e-9],
            8.0e-9,
            -1,
            1,
            0.0,
        );
        let h_ex = vec![[1.0e4, -2.0e4, 3.0e4]; nx * ny * nz];
        let h_demag = vec![[-5.0e3, 4.0e3, -1.5e4]; nx * ny * nz];
        let h_ext = [0.0, 2.0e4, 0.0];
        let uni = UniaxialAnisotropyConfig {
            ku1: 1.5e4,
            ku2: 2.0e3,
            axis: [0.0, 0.0, 1.0],
        };
        let cfg = VortexTrackerConfig::default();

        let view_fields = VortexLayerFieldView {
            grid: [nx, ny, nz],
            cell_size_m: [dx, dy, dz],
            origin_xy_m: origin_xy,
            ms_apm: ms,
            m: &m,
            active_mask: Some(&mask),
            e_total_j_per_m3: None,
            h_ex_apm: Some(&h_ex),
            h_demag_apm: Some(&h_demag),
            external_field_apm: Some(h_ext),
            uniaxial_anisotropy: Some(uni.clone()),
            ms_field: None,
            ku1_field: None,
            ku2_field: None,
            anisotropy_axis_field: None,
            cubic_anisotropy: None,
            h_dmi_apm: None,
            h_rotated_dmi_apm: None,
        };
        let res_fields = evaluate_vortex_core_observables(&view_fields, &cfg, 0.0);

        // Compute the exact per-cell energy density independently and pass via e_total_j_per_m3.
        let e_den: Vec<f64> = (0..nx * ny * nz)
            .map(|i| {
                let mv = m[i];
                let a = mv[2];
                let a2 = a * a;
                -0.5 * MU0 * ms * dot3(mv, h_ex[i])
                    - 0.5 * MU0 * ms * dot3(mv, h_demag[i])
                    - MU0 * ms * dot3(mv, h_ext)
                    - (uni.ku1 * a2 + uni.ku2 * a2 * a2)
            })
            .collect();
        let view_precomputed = VortexLayerFieldView {
            e_total_j_per_m3: Some(&e_den),
            h_ex_apm: None,
            h_demag_apm: None,
            external_field_apm: None,
            uniaxial_anisotropy: None,
            ..view_fields
        };
        let res_pre = evaluate_vortex_core_observables(&view_precomputed, &cfg, 0.0);
        assert!(res_fields.core_local_energy_j.is_finite());
        assert!(res_fields.core_local_energy_j.abs() > 0.0);
        assert!(
            (res_fields.core_local_energy_j - res_pre.core_local_energy_j).abs()
                <= 1.0e-14 * res_fields.core_local_energy_j.abs() + 1.0e-30
        );
        // Verify manual aperture sum matches exactly.
        let mut expected = 0.0;
        for iz in 0..nz {
            for iy in 0..ny {
                let y = origin_xy[1] + (iy as f64 + 0.5) * dy;
                for ix in 0..nx {
                    let x = origin_xy[0] + (ix as f64 + 0.5) * dx;
                    let idx = ix + nx * (iy + ny * iz);
                    if !mask[idx] {
                        continue;
                    }
                    if (x - res_fields.x_m).hypot(y - res_fields.y_m) <= cfg.local_energy_aperture_m
                    {
                        expected += e_den[idx] * vol;
                    }
                }
            }
        }
        assert!(
            (res_fields.core_local_energy_j - expected).abs() <= 1.0e-14 * expected.abs() + 1.0e-30
        );
    }

    #[test]
    fn vortex_core_local_energy_respects_spatial_ms_ku1_ku2_and_axis_fields() {
        let nx = 24;
        let ny = 24;
        let nz = 1;
        let dx = 4.0e-9;
        let dy = 4.0e-9;
        let dz = 7.0e-9;
        let vol = dx * dy * dz;
        let n = nx * ny * nz;
        let (m, mask, origin_xy) = synthetic_vortex_disk(
            nx,
            ny,
            nz,
            dx,
            dy,
            45.0e-9,
            [6.0e-9, -4.0e-9],
            8.0e-9,
            1,
            1,
            0.0,
        );
        let h_ex: Vec<[f64; 3]> = (0..n)
            .map(|i| [1.2e4 + 50.0 * (i as f64), -0.8e4, 0.4e4])
            .collect();
        let h_demag: Vec<[f64; 3]> = (0..n)
            .map(|i| [-3.0e3, 2.5e3 - 15.0 * (i as f64), -1.0e4])
            .collect();
        let h_ext = [1.5e3, -2.5e3, 0.0];
        let ms_field: Vec<f64> = (0..n).map(|i| 7.2e5 + 400.0 * (i as f64)).collect();
        let ku1_field: Vec<f64> = (0..n).map(|i| 1.0e3 + 8.0 * (i as f64)).collect();
        let ku2_field: Vec<f64> = (0..n).map(|i| 2.0e2 + 2.0 * (i as f64)).collect();
        let axis_field: Vec<Vector3> = (0..n)
            .map(|i| {
                let phi = 0.07 * (i as f64);
                [phi.cos(), phi.sin(), 0.25]
            })
            .collect();
        let cfg = VortexTrackerConfig::default();

        let view = VortexLayerFieldView {
            grid: [nx, ny, nz],
            cell_size_m: [dx, dy, dz],
            origin_xy_m: origin_xy,
            ms_apm: 5.5e5, // Intentionally distinct from spatial ms_field to ensure override applies.
            m: &m,
            active_mask: Some(&mask),
            e_total_j_per_m3: None,
            h_ex_apm: Some(&h_ex),
            h_demag_apm: Some(&h_demag),
            external_field_apm: Some(h_ext),
            uniaxial_anisotropy: None,
            ms_field: Some(&ms_field),
            ku1_field: Some(&ku1_field),
            ku2_field: Some(&ku2_field),
            anisotropy_axis_field: Some(&axis_field),
            cubic_anisotropy: None,
            h_dmi_apm: None,
            h_rotated_dmi_apm: None,
        };
        let obs = evaluate_vortex_core_observables(&view, &cfg, 0.0);

        let mut expected = 0.0_f64;
        for iy in 0..ny {
            let y = origin_xy[1] + (iy as f64 + 0.5) * dy;
            for ix in 0..nx {
                let x = origin_xy[0] + (ix as f64 + 0.5) * dx;
                let idx = ix + nx * iy;
                if !mask[idx] {
                    continue;
                }
                if (x - obs.x_m).hypot(y - obs.y_m) <= cfg.local_energy_aperture_m {
                    let mv = m[idx];
                    let w_mag = MU0 * ms_field[idx] * vol;
                    let u = normalize_axis(axis_field[idx]);
                    let a = dot3(mv, u);
                    let a2 = a * a;
                    expected += -0.5 * w_mag * dot3(mv, h_ex[idx])
                        - 0.5 * w_mag * dot3(mv, h_demag[idx])
                        - w_mag * dot3(mv, h_ext)
                        - vol * (ku1_field[idx] * a2 + ku2_field[idx] * a2 * a2);
                }
            }
        }
        assert!(obs.core_local_energy_j.is_finite());
        assert!(obs.core_local_energy_j.abs() > 0.0);
        assert!(
            (obs.core_local_energy_j - expected).abs()
                <= 1.0e-14 * expected.abs() + 1.0e-30,
            "obs={} expected={}",
            obs.core_local_energy_j,
            expected
        );
    }
}
