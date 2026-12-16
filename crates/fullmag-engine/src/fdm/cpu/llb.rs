//! Singularity-free Brillouin-Landau Landau-Lifshitz-Bloch (LLB) dynamics in R^3
//! (`eq-vdw-llb-pde-decomposition`, `eq-vdw-llb-brillouin-field`, `eq-vdw-llb-stochastic-fdt`,
//! physics note 1070).
//!
//! Key guarantees:
//! - State evolves unprojected in R^3 (no unit-sphere normalization).
//! - Exact inverse Brillouin ratio `B_S^{-1}(m) / m` via analytic Taylor expansion for small `m`
//!   and overflow-safe, cancellation-free safeguarded Newton-Raphson for `m in [1e-4, 1 - 1e-9]`.
//! - Exact algebraic cancellation of `1 / m^2` for `T >= T_c(r)` via `alpha_perp == alpha_par`,
//!   yielding `C^infinity` regularity across spatially varying Curie isotherms `T = T_c(r)` even at
//!   exact `m = 0`.
//! - Fluctuation-dissipation-compliant transverse (`H_th_perp`, vanishing for `T >= T_c`) and
//!   longitudinal (`zeta_par`) counter-based thermal noise held constant across Heun stages.

use crate::fdm::shared::types::LlbConfig;
use crate::vector::{add, cross, dot, norm, scale};
use crate::{
    EngineError, EngineErrorCode, EvaluationRequest, ExchangeLlgProblem, ExchangeLlgState,
    FftWorkspace, IntegratorBuffers, Result, StepReport, Vector3, MU0,
};

#[cfg(feature = "parallel")]
use rayon::prelude::*;

/// Boltzmann constant `k_B` [J/K] (SI 2019 exact).
pub const BOLTZMANN_J_PER_K: f64 = 1.380_649e-23;

/// Overflow-safe and cancellation-free evaluation of `(B_S(y), B_S'(y))` for `y >= 0`, `S > 0`.
#[inline]
pub fn brillouin_and_derivative(spin_s: f64, y: f64) -> (f64, f64) {
    let a = (2.0 * spin_s + 1.0) / (2.0 * spin_s);
    let b = 1.0 / (2.0 * spin_s);
    let ay = a * y;
    if ay < 1.0e-2 {
        let a2 = a * a;
        let b2 = b * b;
        let a4 = a2 * a2;
        let b4 = b2 * b2;
        let a6 = a4 * a2;
        let b6 = b4 * b2;
        let y2 = y * y;
        let c1 = (a2 - b2) / 3.0;
        let c3 = (a4 - b4) / 45.0;
        let c5 = 2.0 * (a6 - b6) / 945.0;
        let val = y * (c1 + y2 * (-c3 + y2 * c5));
        let deriv = c1 + y2 * (-3.0 * c3 + y2 * 5.0 * c5);
        return (val, deriv);
    }
    let by = b * y;
    // coth(z) = 1 + 2*e/(1-e), csch^2(z) = 4*e/(1-e)^2 with e = exp(-2z), 1-e = -expm1(-2z).
    // Since a - b = 1, B_S(y) = 1 + 2*(a*e_a/d_a - b*e_b/d_b) avoids both overflow and cancellation.
    let ea = (-2.0 * ay).exp();
    let da = -(-2.0 * ay).exp_m1();
    let eb = (-2.0 * by).exp();
    let db = -(-2.0 * by).exp_m1();
    let val = 1.0 + 2.0 * (a * ea / da - b * eb / db);
    let csch2_a = (4.0 * ea) / (da * da);
    let csch2_b = (4.0 * eb) / (db * db);
    let deriv = b * b * csch2_b - a * a * csch2_a;
    (val, deriv)
}

/// Evaluate the Brillouin function `B_S(y)` cleanly for any finite `y`.
#[inline]
pub fn brillouin_function(spin_s: f64, y: f64) -> f64 {
    if y < 0.0 {
        -brillouin_and_derivative(spin_s, -y).0
    } else {
        brillouin_and_derivative(spin_s, y).0
    }
}

/// Evaluate the smooth inverse Brillouin ratio `q(m) = B_S^{-1}(m) / m` cleanly down to `m = 0`.
///
/// Uses the exact analytic Taylor expansion `a1 + a3 m^2` for `m < 1e-4` and safeguarded
/// Newton-Raphson with overflow-safe hyperbolic algebra for `m in [1e-4, 1 - 1e-9]`.
#[inline]
pub fn inv_brillouin_over_m(spin_s: f64, m_norm: f64) -> f64 {
    let m = m_norm.clamp(0.0, 1.0 - 1.0e-9);
    let sp1 = spin_s + 1.0;
    let a1 = (3.0 * spin_s) / sp1;
    let a3 = 9.0 * spin_s * (2.0 * spin_s * spin_s + 2.0 * spin_s + 1.0)
        / (10.0 * sp1 * sp1 * sp1);
    if m < 1.0e-4 {
        return a1 + a3 * m * m;
    }

    // Strict lower bound: concavity of B_S implies B_S(a1 * m) < m for all m > 0.
    let mut y_lo = a1 * m;
    let mut y_hi = f64::INFINITY;

    // Pade-like initial guess; clamp above y_lo so Newton starts inside the valid region.
    let mut y = (m * (a1 + a3 * m * m) / (1.0 - m * m + 0.1)).max(y_lo);
    for _ in 0..24 {
        let (b_val, db_val) = brillouin_and_derivative(spin_s, y);
        let f = b_val - m;
        if f < 0.0 {
            y_lo = y_lo.max(y);
        } else {
            y_hi = y_hi.min(y);
        }
        if f.abs() <= 1.0e-15 * m {
            break;
        }
        let y_next = if db_val > 1.0e-300 {
            y - f / db_val
        } else if y_hi.is_finite() {
            0.5 * (y_lo + y_hi)
        } else {
            2.0 * y
        };
        if y_next <= y_lo || (y_hi.is_finite() && y_next >= y_hi) || !y_next.is_finite() {
            y = if y_hi.is_finite() {
                0.5 * (y_lo + y_hi)
            } else {
                2.0 * y_lo
            };
        } else {
            y = y_next;
        }
    }
    y / m
}

/// Smooth Brillouin-Landau longitudinal restoring field `H_parallel(m, T, Tc)` [A/m].
///
/// `H_parallel = (k_B / (mu_0 * mu_at)) * [T_c - ((S + 1) / (3 S)) * T * (B_S^{-1}(|m|) / |m|)] * m`.
///
/// For `|m| > m_cap = 1 - 1e-9` (saturated low-T regime such as `T = 4 K`, `Tc = 331 K` where
/// exact `m_e` rounds to `1.0` in FP64), continues the molecular-field term continuously with
/// a restoring saturation wall so `H_parallel` never stays positive past `|m| = 1`.
#[inline]
pub fn llb_longitudinal_field(
    m: Vector3,
    temperature_k: f64,
    tc_k: f64,
    spin_s: f64,
    mu_at: f64,
) -> Vector3 {
    const M_CAP: f64 = 1.0 - 1.0e-9;
    let m_norm = norm(m);
    let pre = (spin_s + 1.0) / (3.0 * spin_s);
    let eff_t_q = if m_norm <= M_CAP {
        pre * temperature_k * inv_brillouin_over_m(spin_s, m_norm)
    } else {
        let eff_t_q_cap = pre * temperature_k * inv_brillouin_over_m(spin_s, M_CAP);
        eff_t_q_cap.max(tc_k) + (tc_k / 0.01) * (m_norm - M_CAP)
    };
    let coeff = (BOLTZMANN_J_PER_K / (MU0 * mu_at)) * (tc_k - eff_t_q);
    scale(m, coeff)
}

/// LLB transverse and longitudinal damping parameters `(alpha_perp, alpha_par, is_below_tc)`.
///
/// For `T >= T_c`, `alpha_perp == alpha_par` identically so `alpha_par - alpha_perp == 0.0`.
#[inline]
pub fn llb_damping_params(temperature_k: f64, tc_k: f64, lambda_damp: f64) -> (f64, f64, bool) {
    let ratio = temperature_k / tc_k;
    let alpha_par = lambda_damp * (2.0 / 3.0) * ratio;
    if ratio < 1.0 {
        let alpha_perp = lambda_damp * (1.0 - ratio / 3.0);
        (alpha_perp, alpha_par, true)
    } else {
        (alpha_par, alpha_par, false)
    }
}

/// Singularity-free LLB right-hand side `dm/dt` in R^3 [1/s].
///
/// ```text
/// dm/dt = -gamma0 * (m x H_tot)
///         + gamma0 * alpha_perp * H_tot
///         + gamma0 * (alpha_par - alpha_perp) * ((m . H_tot) / (m^2 + m_reg^2)) * m   [only for T < Tc]
///         + zeta_par
/// ```
/// where `H_tot = h_micromag + H_parallel(m, T, Tc) + h_th_perp`.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn llb_rhs_at(
    m: Vector3,
    h_micromag: Vector3,
    h_th_perp: Vector3,
    zeta_par: Vector3,
    temperature_k: f64,
    tc_k: f64,
    gamma0: f64,
    spin_s: f64,
    lambda_damp: f64,
    mu_at: f64,
    m_reg: f64,
    precession_enabled: bool,
) -> Vector3 {
    let h_par = llb_longitudinal_field(m, temperature_k, tc_k, spin_s, mu_at);
    let h_tot = [
        h_micromag[0] + h_par[0] + h_th_perp[0],
        h_micromag[1] + h_par[1] + h_th_perp[1],
        h_micromag[2] + h_par[2] + h_th_perp[2],
    ];
    let (alpha_perp, alpha_par, is_below_tc) = llb_damping_params(temperature_k, tc_k, lambda_damp);

    let m_cross_h = if precession_enabled {
        cross(m, h_tot)
    } else {
        [0.0, 0.0, 0.0]
    };

    let long_coeff = if is_below_tc {
        let m_sq = dot(m, m);
        let m_dot_h = dot(m, h_tot);
        gamma0 * (alpha_par - alpha_perp) * m_dot_h / (m_sq + m_reg * m_reg)
    } else {
        // Exact algebraic cancellation of 1/m^2 for T >= Tc: alpha_par - alpha_perp == 0.
        0.0
    };

    [
        -gamma0 * m_cross_h[0] + gamma0 * alpha_perp * h_tot[0] + long_coeff * m[0] + zeta_par[0],
        -gamma0 * m_cross_h[1] + gamma0 * alpha_perp * h_tot[1] + long_coeff * m[1] + zeta_par[1],
        -gamma0 * m_cross_h[2] + gamma0 * alpha_perp * h_tot[2] + long_coeff * m[2] + zeta_par[2],
    ]
}

#[inline]
fn splitmix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

#[inline]
fn counter_uniform(seed: u64, step: u64, cell: u64, stream: u64) -> f64 {
    let key = seed
        .wrapping_add(step.wrapping_mul(0x9E3779B97F4A7C15))
        .wrapping_add(cell.wrapping_mul(0x517CC1B727220A95))
        .wrapping_add(stream.wrapping_mul(0x6C62272E07BB0142));
    let bits = splitmix64(key);
    ((bits >> 11) as f64 + 1.0) / ((1u64 << 53) as f64 + 1.0)
}

#[inline]
fn counter_normal_vec3(seed: u64, step: u64, cell: u64, stream_base: u64) -> Vector3 {
    let u1 = counter_uniform(seed, step, cell, stream_base).max(1.0e-300);
    let u2 = counter_uniform(seed, step, cell, stream_base + 1);
    let u3 = counter_uniform(seed, step, cell, stream_base + 2).max(1.0e-300);
    let u4 = counter_uniform(seed, step, cell, stream_base + 3);
    let r1 = (-2.0 * u1.ln()).sqrt();
    let r2 = (-2.0 * u3.ln()).sqrt();
    let t1 = 2.0 * std::f64::consts::PI * u2;
    let t2 = 2.0 * std::f64::consts::PI * u4;
    [r1 * t1.cos(), r1 * t1.sin(), r2 * t2.cos()]
}

/// Evaluate per-cell LLB FDT stochastic noise `(h_th_perp [A/m], zeta_par [1/s])` for one step.
///
/// Uses independent RNG streams (`0..3` for transverse, `4..7` for longitudinal) so
/// `h_th_perp` and `zeta_par` are statistically independent. Both are held constant across the
/// predictor and corrector stages of a Heun step (Stratonovich interpretation).
#[inline]
pub(crate) fn llb_fdt_noise_for_cell(
    cfg: &LlbConfig,
    gamma0: f64,
    ms0: f64,
    cell_volume: f64,
    tc_k: f64,
    dt: f64,
    step: u64,
    cell: usize,
) -> (Vector3, Vector3) {
    if !cfg.stochastic || cfg.temperature_k <= 0.0 || ms0 <= 0.0 || dt <= 0.0 || !dt.is_finite() {
        return ([0.0; 3], [0.0; 3]);
    }
    let (alpha_perp, alpha_par, is_below_tc) =
        llb_damping_params(cfg.temperature_k, tc_k, cfg.lambda_damp);
    let kbt = BOLTZMANN_J_PER_K * cfg.temperature_k;
    let denom_mv_dt = MU0 * ms0 * cell_volume * dt;
    if denom_mv_dt <= 0.0 || !denom_mv_dt.is_finite() {
        return ([0.0; 3], [0.0; 3]);
    }

    // Longitudinal noise rate: <zeta_par_a(t) zeta_par_b(t')> = (2 gamma0 alpha_par k_B T / (mu0 Ms0 V)) delta_ab delta(t-t')
    let sigma_zeta = if alpha_par > 0.0 {
        (2.0 * gamma0 * alpha_par * kbt / denom_mv_dt).sqrt()
    } else {
        0.0
    };
    let zeta_par = if sigma_zeta > 0.0 {
        scale(
            counter_normal_vec3(cfg.thermal_seed, step, cell as u64, 4),
            sigma_zeta,
        )
    } else {
        [0.0; 3]
    };

    // Transverse thermal field: strictly zero for T >= Tc (alpha_perp == alpha_par).
    let h_th_perp = if is_below_tc && alpha_perp > alpha_par && alpha_perp > 0.0 {
        let sigma_h_perp = ((2.0 * kbt / (gamma0 * denom_mv_dt))
            * ((alpha_perp - alpha_par) / (alpha_perp * alpha_perp)))
            .sqrt();
        scale(
            counter_normal_vec3(cfg.thermal_seed, step, cell as u64, 0),
            sigma_h_perp,
        )
    } else {
        [0.0; 3]
    };

    (h_th_perp, zeta_par)
}

impl ExchangeLlgProblem {
    /// Deterministic LLB RHS at cell `i` from the micromagnetic field `h_micromag` [A/m].
    #[inline]
    pub(crate) fn llb_deterministic_rhs_from_field_at(
        &self,
        i: usize,
        magnetization: Vector3,
        h_micromag: Vector3,
    ) -> Vector3 {
        if !self.is_magnetic_cell(i) {
            return [0.0, 0.0, 0.0];
        }
        let Some(cfg) = self.llb.as_deref() else {
            return [0.0, 0.0, 0.0];
        };
        let tc_k = self.llb_tc_at(i);
        llb_rhs_at(
            magnetization,
            h_micromag,
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            cfg.temperature_k,
            tc_k,
            self.dynamics.gyromagnetic_ratio,
            cfg.spin_s,
            cfg.lambda_damp,
            cfg.mu_at,
            cfg.m_reg,
            self.dynamics.precession_enabled,
        )
    }

    fn llb_rhs_stage_into(
        &self,
        cfg: &LlbConfig,
        magnetization: &[Vector3],
        h_micromag: &[Vector3],
        dt: f64,
        step: u64,
        out: &mut [Vector3],
    ) {
        let n = magnetization.len();
        let gamma0 = self.dynamics.gyromagnetic_ratio;
        let cell_volume = self.cell_size.volume();
        let precession_enabled = self.dynamics.precession_enabled;

        let eval_cell = |i: usize| -> Vector3 {
            if !self.is_magnetic_cell(i) {
                return [0.0, 0.0, 0.0];
            }
            let tc_k = self.llb_tc_at(i);
            let (h_th_perp, zeta_par) = llb_fdt_noise_for_cell(
                cfg,
                gamma0,
                self.ms_at(i),
                cell_volume,
                tc_k,
                dt,
                step,
                i,
            );
            llb_rhs_at(
                magnetization[i],
                h_micromag[i],
                h_th_perp,
                zeta_par,
                cfg.temperature_k,
                tc_k,
                gamma0,
                cfg.spin_s,
                cfg.lambda_damp,
                cfg.mu_at,
                cfg.m_reg,
                precession_enabled,
            )
        };

        #[cfg(feature = "parallel")]
        {
            const AOS_PAR_CHUNK: usize = 4096;
            if n > AOS_PAR_CHUNK && rayon::current_num_threads() > 1 {
                out[..n]
                    .par_chunks_mut(AOS_PAR_CHUNK)
                    .enumerate()
                    .for_each(|(chunk_idx, chunk)| {
                        let base = chunk_idx * AOS_PAR_CHUNK;
                        for (j, slot) in chunk.iter_mut().enumerate() {
                            *slot = eval_cell(base + j);
                        }
                    });
            } else {
                for i in 0..n {
                    out[i] = eval_cell(i);
                }
            }
        }
        #[cfg(not(feature = "parallel"))]
        {
            for i in 0..n {
                out[i] = eval_cell(i);
            }
        }

        if let Some(frozen) = &self.frozen_spins {
            frozen.mask_final_rhs(&mut out[..n]);
        }
    }

    #[inline]
    fn validate_unprojected_vector(v: Vector3) -> Result<Vector3> {
        if v[0].is_nan() || v[1].is_nan() || v[2].is_nan() {
            return Err(EngineError::with_code(
                EngineErrorCode::NaNValue,
                "LLB candidate magnetization contains NaN",
            ));
        }
        if v[0].is_infinite() || v[1].is_infinite() || v[2].is_infinite() {
            return Err(EngineError::with_code(
                EngineErrorCode::InfiniteValue,
                "LLB candidate magnetization contains Inf",
            ));
        }
        // Physical Brillouin domain safeguard: |m| <= 1 (leaves all |m| < 1 unprojected in R^3).
        let r = norm(v);
        if r > 1.0 {
            Ok(scale(v, 1.0 / r))
        } else {
            Ok(v)
        }
    }

    /// Unprojected R^3 Heun predictor-corrector step for Brillouin-Landau LLB dynamics.
    ///
    /// Does NOT normalize magnetization to S^2. Transactional: non-finite candidates fail
    /// closed before mutating `state`.
    pub(crate) fn llb_heun_step_buf(
        &self,
        state: &mut ExchangeLlgState,
        dt: f64,
        ws: &mut FftWorkspace,
        bufs: &mut IntegratorBuffers,
        evaluation: EvaluationRequest,
    ) -> Result<StepReport> {
        let cfg = self.llb.as_deref().ok_or_else(|| {
            EngineError::with_code(
                EngineErrorCode::CapabilityUnavailable,
                "llb_heun_step_buf requires LlbConfig",
            )
        })?;
        let n = state.magnetization.len();
        let t0 = state.time_seconds;
        let step = self.thermal_step();
        bufs.m0[..n].copy_from_slice(&state.magnetization);

        // Stage 1: k1 = f_LLB(t0, m0; noise(step))
        self.effective_field_into_ws_at_time(&bufs.m0[..n], ws, &mut bufs.h_eff[..n], t0);
        self.llb_rhs_stage_into(
            cfg,
            &bufs.m0[..n],
            &bufs.h_eff[..n],
            dt,
            step,
            &mut bufs.k[0][..n],
        );

        // Unprojected predictor: m_pred = m0 + dt * k1 (no unit-sphere projection!)
        for i in 0..n {
            if !self.is_magnetic_cell(i) {
                bufs.m_stage[i] = [0.0, 0.0, 0.0];
            } else {
                bufs.m_stage[i] =
                    Self::validate_unprojected_vector(add(bufs.m0[i], scale(bufs.k[0][i], dt)))?;
            }
        }
        self.restore_frozen_reference(&mut bufs.m_stage[..n]);

        // Stage 2: k2 = f_LLB(t0 + dt, m_pred; same noise(step) for Stratonovich Heun)
        self.effective_field_into_ws_at_time(&bufs.m_stage[..n], ws, &mut bufs.h_eff[..n], t0 + dt);
        self.llb_rhs_stage_into(
            cfg,
            &bufs.m_stage[..n],
            &bufs.h_eff[..n],
            dt,
            step,
            &mut bufs.k[1][..n],
        );

        // Unprojected corrector into scratch (validate all cells before committing state!)
        for i in 0..n {
            if !self.is_magnetic_cell(i) {
                bufs.m_stage[i] = [0.0, 0.0, 0.0];
            } else {
                let candidate = add(bufs.m0[i], scale(add(bufs.k[0][i], bufs.k[1][i]), 0.5 * dt));
                bufs.m_stage[i] = Self::validate_unprojected_vector(candidate)?;
            }
        }
        self.restore_frozen_reference(&mut bufs.m_stage[..n]);

        // Commit accepted unprojected R^3 state
        state.magnetization[..n].copy_from_slice(&bufs.m_stage[..n]);
        state.time_seconds += dt;

        let eval = self.compute_step_observables_at_time(
            &state.magnetization,
            ws,
            &mut bufs.h_eff,
            &mut bufs.h_scratch,
            &mut bufs.rhs,
            evaluation,
            state.time_seconds,
        )?;
        Ok(eval.into_step_report(state.time_seconds, dt, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fdm::shared::types::{LlbConfig, VdwExchangeConfig};
    use crate::{
        AxisBoundary, CellSize, EffectiveFieldTerms, EvaluationRequest, GridShape, LlgConfig,
        MaterialParameters, TimeIntegrator,
    };

    #[test]
    fn inv_brillouin_over_m_round_trips_across_entire_domain_without_overflow() {
        for &spin_s in &[0.5, 1.5, 3.5, 10.0] {
            let a1 = (3.0 * spin_s) / (spin_s + 1.0);
            assert!((inv_brillouin_over_m(spin_s, 0.0) - a1).abs() < 1.0e-15);

            // Smooth crossover at m = 1e-4 (exact a3 = 9*S*(2*S^2+2*S+1)/(10*(S+1)^3) matches Newton to <1e-10)
            let q_below = inv_brillouin_over_m(spin_s, 1.0e-4 - 1.0e-10);
            let q_above = inv_brillouin_over_m(spin_s, 1.0e-4 + 1.0e-10);
            assert!(
                (q_above - q_below).abs() < 1.0e-11 * a1,
                "discontinuity across Taylor/Newton boundary for S={spin_s}: {q_below:.15e} vs {q_above:.15e}"
            );

            for &m in &[1.0e-8, 1.0e-5, 1.0e-4, 1.0e-2, 0.25, 0.5, 0.9, 0.999, 1.0 - 1.0e-9] {
                let q = inv_brillouin_over_m(spin_s, m);
                assert!(q.is_finite() && q > 0.0, "S={spin_s} m={m} q={q}");
                let b_val = brillouin_function(spin_s, m * q);
                assert!(
                    (b_val - m).abs() < 1.0e-12,
                    "round-trip failed for S={spin_s} m={m}: B(m*q)={b_val}"
                );
            }
        }
    }

    #[test]
    fn llb_is_singularity_free_across_tc_isotherm_and_matches_curie_weiss_and_ferromagnetic_eq() {
        let grid = GridShape::new(9, 1, 1).unwrap();
        let cell = CellSize::new(5.0e-9, 5.0e-9, 5.0e-9).unwrap();
        let tc_field = vec![60.0, 80.0, 99.0, 100.0, 101.0, 120.0, 160.0, 200.0, 260.0];
        let temp = 100.0;
        let spin_s = 1.5;
        let mu_at = LlbConfig::default_mu_at(spin_s);
        let h_ext = 1.0e3; // 1 kA/m probe field

        let problem = ExchangeLlgProblem::with_terms(
            grid,
            cell,
            MaterialParameters::new(1.8e5, 1.5e-12, 0.02).unwrap(),
            LlgConfig::new(2.211e5, TimeIntegrator::Heun).unwrap(),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                external_field: Some([0.0, 0.0, h_ext]),
                ..Default::default()
            },
        )
        .with_llb(Some(LlbConfig {
            temperature_k: temp,
            spin_s,
            lambda_damp: 0.05,
            mu_at,
            curie_temperature_k: 100.0,
            curie_temperature_field: Some(tc_field.clone()),
            stochastic: false,
            thermal_seed: 7,
            m_reg: 1.0e-12,
        }))
        .unwrap();

        // Start with exact m = 0 at the T = Tc cell (index 3) and tiny seeds elsewhere.
        let mut init = vec![[0.0, 0.0, 0.05]; 9];
        init[3] = [0.0, 0.0, 0.0];
        let mut state = problem.unprojected_state(init).unwrap();
        assert_eq!(state.magnetization()[3], [0.0, 0.0, 0.0]);

        let mut ws = problem.create_workspace();
        let mut bufs = problem.create_integrator_buffers();
        let dt = 2.0e-14;
        for _ in 0..8000 {
            let report = problem
                .step_with_buffers_evaluation(
                    &mut state,
                    dt,
                    &mut ws,
                    &mut bufs,
                    EvaluationRequest::Minimal,
                )
                .expect("LLB step must succeed without NaN/Inf");
            assert!(report.max_rhs_amplitude.is_finite());
        }

        let m_final = state.magnetization();
        for (i, v) in m_final.iter().enumerate() {
            assert!(
                v.iter().all(|c| c.is_finite()),
                "cell {i} non-finite: {v:?}"
            );
        }

        // Paramagnetic cell at Tc = 60 K (T = 100 K): Curie-Weiss chi_par = mu0 * mu_at / (kB * (T - Tc))
        let chi_expected_0 = MU0 * mu_at / (BOLTZMANN_J_PER_K * (temp - tc_field[0]));
        let chi_actual_0 = m_final[0][2] / h_ext;
        let rel_err_cw = (chi_actual_0 - chi_expected_0).abs() / chi_expected_0;
        assert!(
            rel_err_cw < 5.0e-3,
            "Curie-Weiss susceptibility mismatch at T=100K, Tc=60K: actual={chi_actual_0:.6e}, expected={chi_expected_0:.6e}, rel_err={rel_err_cw:.3e}"
        );

        // Deep ferromagnetic cell at Tc = 260 K (T = 100 K): |m| matches Brillouin self-consistency
        let mz_fm = m_final[8][2];
        assert!(mz_fm > 0.7 && mz_fm < 1.0, "FM cell mz={mz_fm}");
        let rhs_fm = llb_longitudinal_field(m_final[8], temp, tc_field[8], spin_s, mu_at)[2] + h_ext;
        assert!(
            rhs_fm.abs() < 1.0e2,
            "FM cell did not relax to Brillouin equilibrium: residual H_tot_z={rhs_fm:.3e}"
        );

        // Cell right at T == Tc (index 3) started from exact m = 0: stayed finite and positive along H_ext!
        assert!(m_final[3][2] > 0.0 && m_final[3][2] < m_final[8][2]);
    }

    #[test]
    fn llb_fdt_noise_respects_tc_gate_and_is_reproducible() {
        let cfg = LlbConfig {
            temperature_k: 100.0,
            spin_s: 1.5,
            lambda_damp: 0.05,
            mu_at: LlbConfig::default_mu_at(1.5),
            curie_temperature_k: 100.0,
            curie_temperature_field: None,
            stochastic: true,
            thermal_seed: 12345,
            m_reg: 1.0e-12,
        };
        let gamma0 = 2.211e5;
        let ms0 = 1.8e5;
        let vol = 1.25e-25;
        let dt = 1.0e-14;

        // Above Tc: transverse thermal field MUST be identically zero, longitudinal non-zero.
        let (h_perp_pm, zeta_pm) = llb_fdt_noise_for_cell(&cfg, gamma0, ms0, vol, 60.0, dt, 0, 0);
        assert_eq!(h_perp_pm, [0.0, 0.0, 0.0]);
        assert!(norm(zeta_pm) > 0.0);

        // Below Tc: both transverse and longitudinal noise are non-zero and deterministic.
        let (h_perp_fm1, zeta_fm1) = llb_fdt_noise_for_cell(&cfg, gamma0, ms0, vol, 200.0, dt, 3, 2);
        let (h_perp_fm2, zeta_fm2) = llb_fdt_noise_for_cell(&cfg, gamma0, ms0, vol, 200.0, dt, 3, 2);
        assert_eq!(h_perp_fm1, h_perp_fm2);
        assert_eq!(zeta_fm1, zeta_fm2);
        assert!(norm(h_perp_fm1) > 0.0 && norm(zeta_fm1) > 0.0);

        // Empirical variance check over 4096 independent cells against FDT analytical variance.
        let tc_below = 200.0;
        let (alpha_perp, alpha_par, _) = llb_damping_params(cfg.temperature_k, tc_below, cfg.lambda_damp);
        let kbt = BOLTZMANN_J_PER_K * cfg.temperature_k;
        let var_zeta_expected = 2.0 * gamma0 * alpha_par * kbt / (MU0 * ms0 * vol * dt);
        let var_h_perp_expected = (2.0 * kbt / (gamma0 * MU0 * ms0 * vol * dt))
            * ((alpha_perp - alpha_par) / (alpha_perp * alpha_perp));

        let samples = 4096usize;
        let mut sum_h2 = 0.0;
        let mut sum_z2 = 0.0;
        for c in 0..samples {
            let (hp, zp) = llb_fdt_noise_for_cell(&cfg, gamma0, ms0, vol, tc_below, dt, 1, c);
            sum_h2 += dot(hp, hp);
            sum_z2 += dot(zp, zp);
        }
        let emp_var_h = sum_h2 / (3.0 * samples as f64);
        let emp_var_z = sum_z2 / (3.0 * samples as f64);
        assert!(
            ((emp_var_h - var_h_perp_expected) / var_h_perp_expected).abs() < 0.06,
            "transverse FDT variance mismatch: emp={emp_var_h:.4e}, exp={var_h_perp_expected:.4e}"
        );
        assert!(
            ((emp_var_z - var_zeta_expected) / var_zeta_expected).abs() < 0.06,
            "longitudinal FDT variance mismatch: emp={emp_var_z:.4e}, exp={var_zeta_expected:.4e}"
        );
    }

    #[test]
    fn llb_works_with_pbc_and_vdw_anisotropic_exchange() {
        let mut problem = ExchangeLlgProblem::with_terms(
            GridShape::new(4, 4, 2).unwrap(),
            CellSize::new(2.0e-9, 2.0e-9, 2.0e-9).unwrap(),
            MaterialParameters::new(1.8e5, 1.5e-12, 0.02).unwrap(),
            LlgConfig::new(2.211e5, TimeIntegrator::Heun).unwrap(),
            EffectiveFieldTerms {
                exchange: true,
                demag: false,
                ..Default::default()
            },
        )
        .with_vdw_exchange(Some(VdwExchangeConfig {
            a_perp_scalar: Some(1.5e-13),
            a_perp_field: None,
            normal_uniform: Some([0.3, 0.0, 0.9539392014169457]),
            normal_field: None,
        }))
        .unwrap()
        .with_llb(Some(LlbConfig {
            temperature_k: 90.0,
            spin_s: 1.5,
            lambda_damp: 0.02,
            mu_at: LlbConfig::default_mu_at(1.5),
            curie_temperature_k: 120.0,
            curie_temperature_field: None,
            stochastic: true,
            thermal_seed: 99,
            m_reg: 1.0e-12,
        }))
        .unwrap();
        problem.boundary_policy.x = AxisBoundary::Periodic;
        problem.boundary_policy.y = AxisBoundary::Periodic;

        let mut state = problem
            .unprojected_state(vec![[0.0, 0.0, 0.5]; problem.grid.cell_count()])
            .unwrap();
        let mut ws = problem.create_workspace();
        let mut bufs = problem.create_integrator_buffers();
        let report = problem
            .step_llb(&mut state, 1.0e-14, &mut ws, &mut bufs, EvaluationRequest::Full)
            .expect("LLB + vdW + PBC step succeeds");
        assert!(report.total_energy_joules.is_finite());
        assert!(state
            .magnetization()
            .iter()
            .all(|m| m.iter().all(|c| c.is_finite())));
    }

    #[test]
    fn llb_stays_stable_at_saturated_low_temperature_4k_high_tc() {
        let grid = GridShape::new(2, 1, 1).unwrap();
        let cell = CellSize::new(5.0e-9, 5.0e-9, 5.0e-9).unwrap();
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            cell,
            MaterialParameters::new(1.8e5, 1.5e-12, 0.02).unwrap(),
            LlgConfig::new(2.211e5, TimeIntegrator::Heun).unwrap(),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                external_field: Some([0.0, 0.0, 1.0e4]),
                ..Default::default()
            },
        )
        .with_llb(Some(LlbConfig {
            temperature_k: 4.0,
            spin_s: 1.5,
            lambda_damp: 0.02,
            mu_at: LlbConfig::default_mu_at(1.5),
            curie_temperature_k: 331.0,
            curie_temperature_field: Some(vec![126.0, 331.0]),
            stochastic: false,
            thermal_seed: 1,
            m_reg: 1.0e-12,
        }))
        .unwrap();

        let mut state = problem
            .unprojected_state(vec![[0.0, 0.0, 1.0], [0.0, 0.0, 0.999]])
            .unwrap();
        let mut ws = problem.create_workspace();
        let mut bufs = problem.create_integrator_buffers();
        for _ in 0..500 {
            problem
                .step_llb(&mut state, 1.0e-14, &mut ws, &mut bufs, EvaluationRequest::Minimal)
                .expect("low-T 4K LLB step must not blow up");
        }
        for (i, m) in state.magnetization().iter().enumerate() {
            let r = norm(*m);
            assert!(
                r.is_finite() && r >= 0.999 && r <= 1.0 + 1.0e-12,
                "cell {i} |m| drifted outside [0.999, 1.0]: |m|={r}"
            );
        }
    }
}
