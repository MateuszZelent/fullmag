//! Stage-coupled lumped external circuit, bias tee, RF impedance matching, and series rectenna
//! index-1 DAE solver (`docs/physics/1030`, `docs/specs/mtj-dynamics-runtime-contract-v1.md` §5.1).

use crate::{EngineError, EngineErrorCode, Result};
use rustfft::num_complex::Complex;
use std::f64::consts::PI;

/// External circuit measurement & field-line coupling topology (`1030` §1, §5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MtjCircuitTopology {
    /// 4-terminal Kelvin measurement (`V_sense = V_junc`, `I_FL = 0`).
    FourTerminal,
    /// 2-terminal MTJ with independent external elevated field-line current `I_FL_ext(t)`.
    TwoTerminalWithFieldLine,
    /// Series rectenna (`I_FL(t) == I_tot(t)` passes sequentially through MTJ and field line).
    SeriesRectenna,
}

/// DC port source configuration (`1030` Eq. 78-81).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MtjDcSourceKind {
    None,
    Current,
    Voltage,
}

/// Complete lumped external circuit parameters (`1030` §5.1, mirrors `fullmag_mtj_circuit_desc_v1`).
#[derive(Debug, Clone)]
pub struct MtjCircuitConfig {
    pub id: String,
    pub topology: MtjCircuitTopology,
    pub dc_source_kind: MtjDcSourceKind,
    /// Signed DC bias [A] when `Current`, [V] when `Voltage`, ignored when `None`.
    pub dc_bias_si: f64,
    pub rf_enabled: bool,
    pub z0_ohm: f64,
    pub r_series_ohm: f64,
    /// Parallel pad/Si-substrate shunt resistance `R_p` [Ohm]; `None` = open circuit.
    pub r_shunt_ohm: Option<f64>,
    pub c_pad_f: f64,
    pub l_field_line_h: f64,
    /// Bias-tee RF blocking capacitance `C_tee` [F]; must match `bias_tee_l_h` nullability.
    pub bias_tee_c_f: Option<f64>,
    /// Bias-tee DC choke inductance `L_tee` [H]; `None` + `None` enables ideal bias-tee mode.
    pub bias_tee_l_h: Option<f64>,
    /// DC port voltmeter / harvesting load resistance `R_load` [Ohm]; `None` = open voltmeter
    /// (current bias) or zero-impedance source (voltage bias).
    pub r_load_ohm: Option<f64>,
    pub rf_power_dbm: Option<f64>,
    pub rf_frequency_hz: f64,
    pub rf_phase_rad: f64,
    pub newton_tol_v: f64,
    pub newton_max_iters: usize,
    pub lockin_enabled: bool,
    pub lockin_window_start_s: f64,
    pub lockin_window_end_s: Option<f64>,
    pub v_dc_baseline_v: f64,
}

impl MtjCircuitConfig {
    /// Validate circuit parameter invariants (`1030` §5.1).
    pub fn validate(&self) -> Result<()> {
        if !self.z0_ohm.is_finite() || self.z0_ohm <= 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "ExternalCircuit z0_ohm must be finite and > 0",
            ));
        }
        if !self.r_series_ohm.is_finite() || self.r_series_ohm < 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "ExternalCircuit r_series_ohm must be finite and >= 0",
            ));
        }
        if self.topology == MtjCircuitTopology::FourTerminal && self.r_series_ohm != 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "mtj_circuit_topology_mismatch: four_terminal forbids nonzero r_series_ohm",
            ));
        }
        if self
            .r_shunt_ohm
            .is_some_and(|v| !v.is_finite() || v <= 0.0)
        {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "ExternalCircuit r_shunt_ohm must be finite and > 0",
            ));
        }
        if !self.c_pad_f.is_finite() || self.c_pad_f < 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "ExternalCircuit c_pad_f must be finite and >= 0",
            ));
        }
        if !self.l_field_line_h.is_finite() || self.l_field_line_h < 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "ExternalCircuit l_field_line_h must be finite and >= 0",
            ));
        }
        if self.topology != MtjCircuitTopology::SeriesRectenna && self.l_field_line_h != 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "mtj_circuit_topology_mismatch: l_field_line_h must be 0 unless topology == series_rectenna",
            ));
        }
        if self.bias_tee_c_f.is_some() != self.bias_tee_l_h.is_some() {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "ExternalCircuit bias_tee_c_f and bias_tee_l_h must match nullability",
            ));
        }
        if self
            .bias_tee_c_f
            .is_some_and(|v| !v.is_finite() || v <= 0.0)
            || self
                .bias_tee_l_h
                .is_some_and(|v| !v.is_finite() || v <= 0.0)
        {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "ExternalCircuit bias_tee_c_f and bias_tee_l_h must be finite and > 0",
            ));
        }
        if self.r_load_ohm.is_some_and(|v| !v.is_finite() || v <= 0.0) {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "ExternalCircuit r_load_ohm must be finite and > 0",
            ));
        }
        if !self.dc_bias_si.is_finite()
            || !self.rf_frequency_hz.is_finite()
            || !self.rf_phase_rad.is_finite()
            || !self.newton_tol_v.is_finite()
            || self.newton_tol_v <= 0.0
            || self.newton_max_iters == 0
        {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "ExternalCircuit drive or Newton solver parameters are invalid",
            ));
        }
        if self.rf_enabled {
            if !self.rf_power_dbm.is_some_and(f64::is_finite) {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    "ExternalCircuit rf_enabled requires finite rf_power_dbm",
                ));
            }
            if self.rf_frequency_hz <= 0.0 {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    "ExternalCircuit rf_enabled requires rf_frequency_hz > 0",
                ));
            }
        }
        Ok(())
    }

    /// Incident RF available power `P_inc = 10^((P_dBm - 30)/10)` [W] (`1030` Eq. 38).
    #[inline]
    pub fn rf_p_inc_w(&self) -> f64 {
        if self.rf_enabled {
            if let Some(p_dbm) = self.rf_power_dbm {
                return 10.0_f64.powf((p_dbm - 30.0) / 10.0);
            }
        }
        0.0
    }

    /// Open-circuit Thévenin peak RF voltage `V_{Th,peak} = sqrt(8 * Z_0 * P_inc)` [V] (`1030` Eq. 39).
    #[inline]
    pub fn rf_v_th_peak_v(&self) -> f64 {
        (8.0 * self.z0_ohm * self.rf_p_inc_w()).sqrt()
    }

    /// Instantaneous Thévenin RF voltage `v_s(t)` [V] (`1030` Eq. 40).
    #[inline]
    pub fn v_s_at(&self, t_s: f64) -> f64 {
        if self.rf_enabled {
            self.rf_v_th_peak_v() * (2.0 * PI * self.rf_frequency_hz * t_s + self.rf_phase_rad).cos()
        } else {
            0.0
        }
    }

    /// Whether the ideal quasi-steady bias-tee reduction (`1030` §2.4) is active.
    #[inline]
    pub fn is_ideal_bias_tee(&self) -> bool {
        self.bias_tee_c_f.is_none() && self.bias_tee_l_h.is_none()
    }

    /// Small-signal microwave effective load impedance `Z_{MTJ,eff}(omega)`, reflection
    /// coefficient `Gamma(omega)`, absorbed RF power `P_abs` [W], load current peak phasor
    /// `I_L`, and intrinsic barrier current peak phasor `I_MTJ` (`1030` Eq. 108-118).
    pub fn small_signal_microwave_metrics(
        &self,
        g_mtj_s: f64,
    ) -> (Complex<f64>, Complex<f64>, f64, Complex<f64>, Complex<f64>) {
        let omega = 2.0 * PI * self.rf_frequency_hz;
        let g_p = self.r_shunt_ohm.map_or(0.0, |rp| 1.0 / rp);
        let y_junc = Complex::new(g_mtj_s + g_p, omega * self.c_pad_f);
        let z_junc = Complex::new(1.0, 0.0) / y_junc;
        let z_eff = Complex::new(self.r_series_ohm, omega * self.l_field_line_h) + z_junc;
        let z0 = Complex::new(self.z0_ohm, 0.0);
        let gamma = (z_eff - z0) / (z_eff + z0);
        let p_inc = self.rf_p_inc_w();
        let p_abs = (1.0 - gamma.norm_sqr()) * p_inc;
        let v_th = Complex::new(self.rf_v_th_peak_v(), 0.0);
        let i_l = v_th / (z_eff + z0);
        let r_mtj = 1.0 / g_mtj_s;
        let divider = Complex::new(1.0 + r_mtj * g_p, r_mtj * omega * self.c_pad_f);
        let i_mtj = i_l / divider;
        (z_eff, gamma, p_abs, i_l, i_mtj)
    }
}

/// Accepted circuit reactive + lock-in state mirroring `fullmag_mtj_circuit_stage_state_v1`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MtjCircuitStageState {
    pub time_s: f64,
    pub v_c_pad_v: f64,
    pub v_c_bias_tee_v: f64,
    pub i_l_bias_tee_a: f64,
    pub i_l_field_line_a: f64,
    pub v_mtj_v: f64,
    pub i_mtj_a: f64,
    pub i_field_line_a: f64,
    pub r_mtj_ohm: f64,
    pub g_mtj_s: f64,
    pub max_barrier_voltage_v: f64,
    pub lockin_v_dc_acc: f64,
    pub lockin_in_phase_acc: f64,
    pub lockin_quad_acc: f64,
    pub lockin_weight_s: f64,
}

/// Read-only CPU snapshot contract consumed by M1.2C `mtj_observables.rs` (`#38` §4.2).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MtjCircuitStageSnapshot {
    pub time_s: f64,
    pub v_mtj_v: f64,
    pub i_mtj_a: f64,
    pub r_mtj_ohm: f64,
    pub g_mtj_s: f64,
    pub r_p_ref_ohm: f64,
    pub r_series_ohm: f64,
    pub joule_power_w: f64,
    pub max_barrier_voltage_v: f64,
    pub v_breakdown_v: f64,
    pub lockin_v_dc_acc: f64,
    pub lockin_in_phase_acc: f64,
    pub lockin_quad_acc: f64,
    pub lockin_weight_s: f64,
    pub rf_power_w: f64,
    pub v_dc_baseline_v: f64,
}

/// Result of one stage or committed-step circuit DAE solve.
#[derive(Debug, Clone, Copy)]
pub struct CircuitDaeStageResult {
    pub state: MtjCircuitStageState,
    pub v_junc_v: f64,
    pub v_node_v: f64,
    pub i_tot_a: f64,
    pub i_mtj_a: f64,
    pub i_field_line_a: f64,
    pub kcl_kvl_residual: f64,
    pub newton_iterations: usize,
}

/// Atomic pre-step rollback snapshot for [`ExternalCircuitDae`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CircuitDaeRollbackSnapshot {
    accepted_state: MtjCircuitStageState,
    accepted_rhs_f: [f64; 4],
    accepted_v_node_v: f64,
    initialized: bool,
    force_bdf1_next: bool,
    cycle_start_time_s: f64,
    cycle_v_node_acc: f64,
    cycle_i_tot_acc: f64,
    cycle_weight_s: f64,
}

/// Stage-coupled index-1 DAE solver for the MTJ external circuit (`1030` §2.3-2.7).
#[derive(Debug, Clone)]
pub struct ExternalCircuitDae {
    config: MtjCircuitConfig,
    accepted_state: MtjCircuitStageState,
    accepted_rhs_f: [f64; 4],
    accepted_v_node_v: f64,
    initialized: bool,
    force_bdf1_next: bool,
    cycle_start_time_s: f64,
    cycle_v_node_acc: f64,
    cycle_i_tot_acc: f64,
    cycle_weight_s: f64,
}

#[derive(Debug, Clone, Copy)]
struct DaeSystemEval {
    /// Diagonal mass entries `M_ii >= 0` (`0.0` indicates a pure algebraic constraint).
    mass: [f64; 4],
    /// Nonlinear RHS vector `F(y, t)` such that `M * dy/dt = F(y, t)`.
    rhs_f: [f64; 4],
    /// Exact Jacobian `dF / dy`.
    jac_f: [[f64; 4]; 4],
    v_node_v: f64,
    i_mtj_a: f64,
    g_mtj_s: f64,
    max_barrier_v: f64,
}

impl ExternalCircuitDae {
    /// Construct and validate a new external circuit DAE instance.
    pub fn new(config: MtjCircuitConfig) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            config,
            accepted_state: MtjCircuitStageState::default(),
            accepted_rhs_f: [0.0; 4],
            accepted_v_node_v: 0.0,
            initialized: false,
            force_bdf1_next: true,
            cycle_start_time_s: 0.0,
            cycle_v_node_acc: 0.0,
            cycle_i_tot_acc: 0.0,
            cycle_weight_s: 0.0,
        })
    }

    pub fn config(&self) -> &MtjCircuitConfig {
        &self.config
    }

    pub fn accepted_state(&self) -> &MtjCircuitStageState {
        &self.accepted_state
    }

    /// Restore an externally saved `MtjCircuitStageState` (checkpoint restart).
    pub fn set_state(&mut self, state: MtjCircuitStageState) {
        self.accepted_state = state;
        self.accepted_v_node_v = state.v_mtj_v;
        self.initialized = true;
        self.force_bdf1_next = true;
        self.cycle_start_time_s = state.time_s;
        self.cycle_v_node_acc = 0.0;
        self.cycle_i_tot_acc = 0.0;
        self.cycle_weight_s = 0.0;
    }

    /// Capture an atomic pre-step rollback snapshot.
    pub fn capture_snapshot(&self) -> CircuitDaeRollbackSnapshot {
        CircuitDaeRollbackSnapshot {
            accepted_state: self.accepted_state,
            accepted_rhs_f: self.accepted_rhs_f,
            accepted_v_node_v: self.accepted_v_node_v,
            initialized: self.initialized,
            force_bdf1_next: self.force_bdf1_next,
            cycle_start_time_s: self.cycle_start_time_s,
            cycle_v_node_acc: self.cycle_v_node_acc,
            cycle_i_tot_acc: self.cycle_i_tot_acc,
            cycle_weight_s: self.cycle_weight_s,
        }
    }

    /// Restore an atomic pre-step rollback snapshot bit-for-bit.
    pub fn restore_snapshot(&mut self, snap: CircuitDaeRollbackSnapshot) {
        self.accepted_state = snap.accepted_state;
        self.accepted_rhs_f = snap.accepted_rhs_f;
        self.accepted_v_node_v = snap.accepted_v_node_v;
        self.initialized = snap.initialized;
        self.force_bdf1_next = snap.force_bdf1_next;
        self.cycle_start_time_s = snap.cycle_start_time_s;
        self.cycle_v_node_acc = snap.cycle_v_node_acc;
        self.cycle_i_tot_acc = snap.cycle_i_tot_acc;
        self.cycle_weight_s = snap.cycle_weight_s;
    }

    /// Reset lock-in demodulator accumulators and configure a new exact window `[start, end]`.
    pub fn reset_lockin(&mut self, window_start_s: f64, window_end_s: Option<f64>) {
        self.config.lockin_window_start_s = window_start_s;
        self.config.lockin_window_end_s = window_end_s;
        self.accepted_state.lockin_v_dc_acc = 0.0;
        self.accepted_state.lockin_in_phase_acc = 0.0;
        self.accepted_state.lockin_quad_acc = 0.0;
        self.accepted_state.lockin_weight_s = 0.0;
    }

    /// Reconfigure circuit drive/topology parameters on a persistent session (for IV/RF/bias sweeps).
    pub fn reconfigure(
        &mut self,
        new_config: MtjCircuitConfig,
        reset_lockin: bool,
        reset_reactive_state: bool,
    ) -> Result<()> {
        new_config.validate()?;
        self.config = new_config;
        self.force_bdf1_next = true;
        if reset_lockin {
            self.accepted_state.lockin_v_dc_acc = 0.0;
            self.accepted_state.lockin_in_phase_acc = 0.0;
            self.accepted_state.lockin_quad_acc = 0.0;
            self.accepted_state.lockin_weight_s = 0.0;
        }
        if reset_reactive_state {
            let t = self.accepted_state.time_s;
            let lockin_v = self.accepted_state.lockin_v_dc_acc;
            let lockin_i = self.accepted_state.lockin_in_phase_acc;
            let lockin_q = self.accepted_state.lockin_quad_acc;
            let lockin_w = self.accepted_state.lockin_weight_s;
            self.accepted_state = MtjCircuitStageState {
                time_s: t,
                lockin_v_dc_acc: lockin_v,
                lockin_in_phase_acc: lockin_i,
                lockin_quad_acc: lockin_q,
                lockin_weight_s: lockin_w,
                ..MtjCircuitStageState::default()
            };
            self.accepted_rhs_f = [0.0; 4];
            self.accepted_v_node_v = 0.0;
            self.initialized = false;
        }
        self.cycle_start_time_s = self.accepted_state.time_s;
        self.cycle_v_node_acc = 0.0;
        self.cycle_i_tot_acc = 0.0;
        self.cycle_weight_s = 0.0;
        Ok(())
    }

    /// Build the read-only [`MtjCircuitStageSnapshot`] seam consumed by M1.2C `mtj_observables`.
    pub fn stage_snapshot(
        &self,
        r_p_ref_ohm: f64,
        joule_power_stack_w: f64,
        v_breakdown_v: f64,
    ) -> MtjCircuitStageSnapshot {
        let s = &self.accepted_state;
        let i_tot = s.i_l_field_line_a;
        let joule_power_w = joule_power_stack_w + self.config.r_series_ohm * i_tot * i_tot;
        MtjCircuitStageSnapshot {
            time_s: s.time_s,
            v_mtj_v: s.v_mtj_v,
            i_mtj_a: s.i_mtj_a,
            r_mtj_ohm: s.r_mtj_ohm,
            g_mtj_s: s.g_mtj_s,
            r_p_ref_ohm,
            r_series_ohm: self.config.r_series_ohm,
            joule_power_w,
            max_barrier_voltage_v: s.max_barrier_voltage_v,
            v_breakdown_v,
            lockin_v_dc_acc: s.lockin_v_dc_acc,
            lockin_in_phase_acc: s.lockin_in_phase_acc,
            lockin_quad_acc: s.lockin_quad_acc,
            lockin_weight_s: s.lockin_weight_s,
            rf_power_w: self.config.rf_p_inc_w(),
            v_dc_baseline_v: self.config.v_dc_baseline_v,
        }
    }

    /// Solve the exact consistent initial operating point at `t0_s` (DC steady state for bias-tee
    /// states, plus consistent algebraic values at `t0_s`).
    ///
    /// `eval_mtj(v_junc)` MUST return `(i_mtj_a, g_tan_s, max_barrier_voltage_v)`.
    pub fn initialize_consistent_state<F>(
        &mut self,
        t0_s: f64,
        dc_multiplier: f64,
        i_fl_ext_a: f64,
        mut eval_mtj: F,
    ) -> Result<CircuitDaeStageResult>
    where
        F: FnMut(f64) -> Result<(f64, f64, f64)>,
    {
        // Step 1: Solve DC operating point (v_s = 0, d/dt = 0) so bias-tee V_C and I_dc start at
        // exact DC equilibrium without artificial startup transients.
        let mut y_dc = [0.0_f64; 4];
        let (dc_res, dc_eval) = self.solve_dc_steady_state(dc_multiplier, &mut y_dc, &mut eval_mtj)?;

        let mut init_state = MtjCircuitStageState {
            time_s: t0_s,
            v_c_pad_v: y_dc[0],
            v_c_bias_tee_v: y_dc[2],
            i_l_bias_tee_a: y_dc[3],
            i_l_field_line_a: y_dc[1],
            v_mtj_v: self.reported_v_mtj(y_dc[0], dc_eval.v_node_v),
            i_mtj_a: dc_eval.i_mtj_a,
            i_field_line_a: self.resolved_i_field_line(y_dc[1], i_fl_ext_a),
            r_mtj_ohm: self.reported_r_mtj(dc_eval.g_mtj_s),
            g_mtj_s: dc_eval.g_mtj_s,
            max_barrier_voltage_v: dc_eval.max_barrier_v,
            lockin_v_dc_acc: self.accepted_state.lockin_v_dc_acc,
            lockin_in_phase_acc: self.accepted_state.lockin_in_phase_acc,
            lockin_quad_acc: self.accepted_state.lockin_quad_acc,
            lockin_weight_s: self.accepted_state.lockin_weight_s,
        };
        let _ = dc_res;

        self.accepted_state = init_state;
        self.accepted_rhs_f = dc_eval.rhs_f;
        self.accepted_v_node_v = dc_eval.v_node_v;
        self.initialized = true;
        self.force_bdf1_next = true;
        self.cycle_start_time_s = t0_s;
        self.cycle_v_node_acc = 0.0;
        self.cycle_i_tot_acc = 0.0;
        self.cycle_weight_s = 0.0;

        // Step 2: Evaluate consistent algebraic variables at t0_s with live RF source v_s(t0_s).
        let (stage_res, eval0) =
            self.solve_stage_internal(t0_s, 0.0, dc_multiplier, i_fl_ext_a, &mut eval_mtj)?;
        init_state = stage_res.state;
        self.accepted_state = init_state;
        self.accepted_rhs_f = eval0.rhs_f;
        self.accepted_v_node_v = eval0.v_node_v;
        Ok(stage_res)
    }

    /// Solve one magnetic RK substage `(t_stage_s, dt_stage_s)` without mutating accepted state.
    pub fn solve_stage<F>(
        &self,
        t_stage_s: f64,
        dt_stage_s: f64,
        dc_multiplier: f64,
        i_fl_ext_a: f64,
        mut eval_mtj: F,
    ) -> Result<CircuitDaeStageResult>
    where
        F: FnMut(f64) -> Result<(f64, f64, f64)>,
    {
        let (res, _) =
            self.solve_stage_internal(t_stage_s, dt_stage_s, dc_multiplier, i_fl_ext_a, &mut eval_mtj)?;
        Ok(res)
    }

    /// Solve and commit an accepted outer step `t_n -> t_next_s = t_n + dt_step_s`, updating
    /// reactive states, ideal bias-tee cycle averages, and exact event-clipped lock-in accumulators.
    pub fn commit_accepted_step<F>(
        &mut self,
        t_next_s: f64,
        dt_step_s: f64,
        dc_multiplier: f64,
        i_fl_ext_a: f64,
        mut eval_mtj: F,
    ) -> Result<CircuitDaeStageResult>
    where
        F: FnMut(f64) -> Result<(f64, f64, f64)>,
    {
        if !self.initialized {
            return self.initialize_consistent_state(
                t_next_s,
                dc_multiplier,
                i_fl_ext_a,
                eval_mtj,
            );
        }
        let prev_time = self.accepted_state.time_s;
        let prev_v_mtj = self.accepted_state.v_mtj_v;
        let prev_v_node = self.accepted_v_node_v;
        let prev_i_tot = self.accepted_state.i_l_field_line_a;

        let (mut res, mut eval_next) =
            self.solve_stage_internal(t_next_s, dt_step_s, dc_multiplier, i_fl_ext_a, &mut eval_mtj)?;

        // Update exact event-clipped FP64 trapezoidal lock-in accumulators on the accepted interval.
        if self.config.lockin_enabled && self.config.rf_frequency_hz > 0.0 && t_next_s > prev_time {
            let w_start = self.config.lockin_window_start_s;
            let w_end = self.config.lockin_window_end_s.unwrap_or(f64::INFINITY);
            let t_lo = prev_time.max(w_start);
            let t_hi = t_next_s.min(w_end);
            if t_hi > t_lo {
                let dt_full = t_next_s - prev_time;
                let frac_lo = (t_lo - prev_time) / dt_full;
                let frac_hi = (t_hi - prev_time) / dt_full;
                let v_lo = prev_v_mtj + frac_lo * (res.state.v_mtj_v - prev_v_mtj);
                let v_hi = prev_v_mtj + frac_hi * (res.state.v_mtj_v - prev_v_mtj);
                let dt_w = t_hi - t_lo;
                let omega = 2.0 * PI * self.config.rf_frequency_hz;
                let phi = self.config.rf_phase_rad;
                res.state.lockin_v_dc_acc += 0.5 * (v_lo + v_hi) * dt_w;
                res.state.lockin_in_phase_acc +=
                    0.5 * (v_lo * (omega * t_lo + phi).cos() + v_hi * (omega * t_hi + phi).cos())
                        * dt_w;
                res.state.lockin_quad_acc +=
                    0.5 * (v_lo * (omega * t_lo + phi).sin() + v_hi * (omega * t_hi + phi).sin())
                        * dt_w;
                res.state.lockin_weight_s += dt_w;
            }
        }

        // Advance ideal bias-tee cycle-synchronous update (`1030` §2.4 Eq. 91-97).
        // Track per-cycle elapsed time (`self.cycle_weight_s`, reset to 0 each cycle) identically
        // to `backends/fdm/core/circuit_network.hpp` so cumulative FP64 time summation drift never
        // delays a cycle boundary update relative to GPU.
        let mut cycle_macro_jump = false;
        if self.config.rf_enabled
            && self.config.is_ideal_bias_tee()
            && self.config.rf_frequency_hz > 0.0
            && dt_step_s > 0.0
        {
            let period = 1.0 / self.config.rf_frequency_hz;
            let mut seg_vn0 = prev_v_node;
            let mut seg_it0 = prev_i_tot;
            let mut rem_dt = dt_step_s;
            let dv_dt = (res.v_node_v - prev_v_node) / dt_step_s;
            let di_dt = (res.i_tot_a - prev_i_tot) / dt_step_s;

            while rem_dt > 0.0 {
                let to_end = period - self.cycle_weight_s;
                // Use a 1e-12 * period snap tolerance so N ~ 100..2000 fixed-dt additions
                // (`sum(dt)` drifting by a few 1e-15 * period in FP64) still trigger the
                // cycle-synchronous bias-tee update on the exact boundary step rather than
                // slipping one step late into the next cycle / lock-in window.
                if rem_dt >= to_end - 1.0e-12 * period {
                    let step_part = if to_end > 0.0 { rem_dt.min(to_end) } else { 0.0 };
                    let seg_vn1 = seg_vn0 + dv_dt * step_part;
                    let seg_it1 = seg_it0 + di_dt * step_part;
                    self.cycle_v_node_acc += 0.5 * (seg_vn0 + seg_vn1) * step_part;
                    self.cycle_i_tot_acc += 0.5 * (seg_it0 + seg_it1) * step_part;
                    let cycle_weight = self.cycle_weight_s + step_part;
                    let denom = if cycle_weight > 0.0 { cycle_weight } else { period };
                    let v_dc = self.cycle_v_node_acc / denom;
                    let i_tot_avg = self.cycle_i_tot_acc / denom;
                    let old_vc = res.state.v_c_bias_tee_v;
                    let old_idc = res.state.i_l_bias_tee_a;
                    // Exact Newton / quasi-linear DC-blocking update driving <I_rf> = <I_tot> - I_dc -> 0:
                    // uses current effective DC conductance G_dc = 1 / (R_s + 1/(G_MTJ + G_p))
                    // so V_C converges in 1-3 cycles even when R_MTJ >> Z_0.
                    let g_p = self.config.r_shunt_ohm.map_or(0.0, |rp| 1.0 / rp);
                    let g_tot = eval_next.g_mtj_s + g_p;
                    let g_dc = if g_tot > 0.0 && g_tot.is_finite() {
                        let r_dc = self.config.r_series_ohm + 1.0 / g_tot;
                        if r_dc > 0.0 && r_dc.is_finite() {
                            Some(1.0 / r_dc)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    let (new_vc, new_idc) = match self.config.dc_source_kind {
                        MtjDcSourceKind::Voltage => {
                            let v_bias = self.config.dc_bias_si * dc_multiplier;
                            if let Some(r_load) = self.config.r_load_ohm {
                                let g_load = 1.0 / r_load;
                                let v_star = if let Some(g_dc) = g_dc {
                                    v_dc + (g_load * (v_bias - v_dc) - i_tot_avg) / (g_dc + g_load)
                                } else {
                                    v_dc
                                };
                                (-v_star, (v_bias - v_star) * g_load)
                            } else {
                                let i_star = if let Some(g_dc) = g_dc {
                                    i_tot_avg + g_dc * (v_bias - v_dc)
                                } else {
                                    i_tot_avg
                                };
                                (-v_bias, i_star)
                            }
                        }
                        MtjDcSourceKind::Current | MtjDcSourceKind::None => {
                            let i_bias = if self.config.dc_source_kind == MtjDcSourceKind::Current {
                                self.config.dc_bias_si * dc_multiplier
                            } else {
                                0.0
                            };
                            let g_load = self.config.r_load_ohm.map_or(0.0, |rl| 1.0 / rl);
                            let v_star = if let Some(g_dc) = g_dc {
                                v_dc + (i_bias - g_load * v_dc - i_tot_avg) / (g_dc + g_load)
                            } else {
                                v_dc
                            };
                            (-v_star, i_bias - v_star * g_load)
                        }
                    };
                    res.state.v_c_bias_tee_v = new_vc;
                    res.state.i_l_bias_tee_a = new_idc;
                    // Keep endpoint RHS consistent with updated (V_C, I_dc) so trapezoidal stepping
                    // stays 2nd-order smooth without introducing BDF1 asymmetry on tiny adjustments.
                    let dv_node_shift =
                        (old_vc - new_vc) + self.config.z0_ohm * (new_idc - old_idc);
                    eval_next.v_node_v += dv_node_shift;
                    eval_next.rhs_f[1] += dv_node_shift;
                    if (new_vc - old_vc).abs() > 1.0e-3 {
                        cycle_macro_jump = true;
                    }
                    self.cycle_start_time_s += period;
                    self.cycle_v_node_acc = 0.0;
                    self.cycle_i_tot_acc = 0.0;
                    self.cycle_weight_s = 0.0;
                    seg_vn0 = seg_vn1;
                    seg_it0 = seg_it1;
                    rem_dt -= step_part;
                    if step_part <= 0.0 {
                        break;
                    }
                } else {
                    let seg_vn1 = seg_vn0 + dv_dt * rem_dt;
                    let seg_it1 = seg_it0 + di_dt * rem_dt;
                    self.cycle_v_node_acc += 0.5 * (seg_vn0 + seg_vn1) * rem_dt;
                    self.cycle_i_tot_acc += 0.5 * (seg_it0 + seg_it1) * rem_dt;
                    self.cycle_weight_s += rem_dt;
                    rem_dt = 0.0;
                }
            }
        }

        self.accepted_state = res.state;
        self.accepted_rhs_f = eval_next.rhs_f;
        self.accepted_v_node_v = eval_next.v_node_v;
        self.force_bdf1_next = cycle_macro_jump;
        Ok(res)
    }

    #[inline]
    fn reported_v_mtj(&self, v_junc_v: f64, v_node_v: f64) -> f64 {
        match self.config.topology {
            MtjCircuitTopology::FourTerminal => v_junc_v,
            MtjCircuitTopology::TwoTerminalWithFieldLine | MtjCircuitTopology::SeriesRectenna => {
                v_node_v
            }
        }
    }

    #[inline]
    fn reported_r_mtj(&self, g_mtj_s: f64) -> f64 {
        let r_intr = if g_mtj_s > 0.0 && g_mtj_s.is_finite() {
            1.0 / g_mtj_s
        } else {
            f64::INFINITY
        };
        match self.config.topology {
            MtjCircuitTopology::FourTerminal => r_intr,
            MtjCircuitTopology::TwoTerminalWithFieldLine | MtjCircuitTopology::SeriesRectenna => {
                r_intr + self.config.r_series_ohm
            }
        }
    }

    #[inline]
    fn resolved_i_field_line(&self, i_tot_a: f64, i_fl_ext_a: f64) -> f64 {
        match self.config.topology {
            MtjCircuitTopology::FourTerminal => 0.0,
            MtjCircuitTopology::TwoTerminalWithFieldLine => i_fl_ext_a,
            MtjCircuitTopology::SeriesRectenna => i_tot_a,
        }
    }

    fn eval_system<F>(
        &self,
        y: [f64; 4],
        v_s: f64,
        dc_multiplier: f64,
        force_dc_steady: bool,
        eval_mtj: &mut F,
    ) -> Result<DaeSystemEval>
    where
        F: FnMut(f64) -> Result<(f64, f64, f64)>,
    {
        let [v_junc, i_tot, v_c, i_dc] = y;
        let (i_mtj, g_tan, max_barrier_v) = eval_mtj(v_junc)?;
        if !i_mtj.is_finite() || !g_tan.is_finite() || g_tan <= 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::SolverFailure,
                format!(
                    "ExternalCircuit '{}' received invalid MTJ response i_mtj={i_mtj:.6e}, g_tan={g_tan:.6e}",
                    self.config.id
                ),
            ));
        }
        let g_mtj = if v_junc.abs() > 1.0e-15 {
            i_mtj / v_junc
        } else {
            g_tan
        };

        let g_p = self.config.r_shunt_ohm.map_or(0.0, |rp| 1.0 / rp);
        let r_s = self.config.r_series_ohm;
        let z0 = self.config.z0_ohm;
        let c_p = self.config.c_pad_f;
        let l_fl = self.config.l_field_line_h;
        let i_bias = match self.config.dc_source_kind {
            MtjDcSourceKind::Current => self.config.dc_bias_si * dc_multiplier,
            _ => 0.0,
        };
        let v_bias = match self.config.dc_source_kind {
            MtjDcSourceKind::Voltage => self.config.dc_bias_si * dc_multiplier,
            _ => 0.0,
        };

        // Row 0 (junction KCL) is identical across all modes.
        let f0 = i_tot - i_mtj - g_p * v_junc;
        let j0 = [-(g_tan + g_p), 1.0, 0.0, 0.0];

        if self.config.rf_enabled && !force_dc_steady {
            let v_node = v_s - z0 * (i_tot - i_dc) - v_c;
            let f1 = v_node - v_junc - r_s * i_tot;
            let j1 = [-1.0, -(r_s + z0), -1.0, z0];

            if self.config.is_ideal_bias_tee() {
                // Held (V_C, I_dc) during sub-stages; rows 2 and 3 enforce exact hold.
                let f2 = self.accepted_state.v_c_bias_tee_v - v_c;
                let j2 = [0.0, 0.0, -1.0, 0.0];
                let f3 = self.accepted_state.i_l_bias_tee_a - i_dc;
                let j3 = [0.0, 0.0, 0.0, -1.0];
                return Ok(DaeSystemEval {
                    mass: [c_p, l_fl, 0.0, 0.0],
                    rhs_f: [f0, f1, f2, f3],
                    jac_f: [j0, j1, j2, j3],
                    v_node_v: v_node,
                    i_mtj_a: i_mtj,
                    g_mtj_s: g_mtj,
                    max_barrier_v,
                });
            }

            // Full 4x4 finite bias-tee DAE (`1030` Eq. 68-81).
            let c_tee = self.config.bias_tee_c_f.unwrap_or(0.0);
            let l_tee = self.config.bias_tee_l_h.unwrap_or(0.0);
            let f2 = i_tot - i_dc;
            let j2 = [0.0, 1.0, 0.0, -1.0];
            let (m3, f3, j3) = match self.config.dc_source_kind {
                MtjDcSourceKind::Current | MtjDcSourceKind::None => {
                    if let Some(r_load) = self.config.r_load_ohm {
                        (
                            l_tee,
                            r_load * (i_bias - i_dc) - v_node,
                            [0.0, z0, 1.0, -(r_load + z0)],
                        )
                    } else {
                        // Ideal open-circuit voltmeter: I_dc == I_bias algebraically.
                        (0.0, i_bias - i_dc, [0.0, 0.0, 0.0, -1.0])
                    }
                }
                MtjDcSourceKind::Voltage => {
                    let r_l = self.config.r_load_ohm.unwrap_or(0.0);
                    (
                        l_tee,
                        v_bias - r_l * i_dc - v_node,
                        [0.0, z0, 1.0, -(r_l + z0)],
                    )
                }
            };
            return Ok(DaeSystemEval {
                mass: [c_p, l_fl, c_tee, m3],
                rhs_f: [f0, f1, f2, f3],
                jac_f: [j0, j1, j2, j3],
                v_node_v: v_node,
                i_mtj_a: i_mtj,
                g_mtj_s: g_mtj,
                max_barrier_v,
            });
        }

        // Pure DC mode (or DC steady-state initialization): I_rf = 0 => I_dc = I_tot, V_C = -V_node.
        let l_tee = self.config.bias_tee_l_h.unwrap_or(0.0);
        let l_tot = l_fl + l_tee;
        let (m1, f1, j1, v_node, dvn_dvj, dvn_dit) = match self.config.dc_source_kind {
            MtjDcSourceKind::Current | MtjDcSourceKind::None => {
                if let Some(r_load) = self.config.r_load_ohm {
                    let f1_val = r_load * (i_bias - i_tot) - v_junc - r_s * i_tot;
                    let frac = if l_tot > 0.0 && !force_dc_steady {
                        l_fl / l_tot
                    } else {
                        0.0
                    };
                    let vn = v_junc + r_s * i_tot + frac * f1_val;
                    (
                        l_tot,
                        f1_val,
                        [-1.0, -(r_s + r_load), 0.0, 0.0],
                        vn,
                        1.0 - frac,
                        r_s - frac * (r_s + r_load),
                    )
                } else {
                    // Exact ideal current source I_tot == I_bias.
                    let vn = v_junc + r_s * i_tot;
                    (0.0, i_bias - i_tot, [0.0, -1.0, 0.0, 0.0], vn, 1.0, r_s)
                }
            }
            MtjDcSourceKind::Voltage => {
                let r_l = self.config.r_load_ohm.unwrap_or(0.0);
                let f1_val = v_bias - (r_s + r_l) * i_tot - v_junc;
                let frac = if l_tot > 0.0 && !force_dc_steady {
                    l_fl / l_tot
                } else {
                    0.0
                };
                let vn = v_junc + r_s * i_tot + frac * f1_val;
                (
                    l_tot,
                    f1_val,
                    [-1.0, -(r_s + r_l), 0.0, 0.0],
                    vn,
                    1.0 - frac,
                    r_s - frac * (r_s + r_l),
                )
            }
        };

        // Algebraic ties: V_C = -V_node and I_dc = I_tot.
        let f2 = -v_node - v_c;
        let j2 = [-dvn_dvj, -dvn_dit, -1.0, 0.0];
        let f3 = i_tot - i_dc;
        let j3 = [0.0, 1.0, 0.0, -1.0];

        Ok(DaeSystemEval {
            mass: [c_p, m1, 0.0, 0.0],
            rhs_f: [f0, f1, f2, f3],
            jac_f: [j0, j1, j2, j3],
            v_node_v: v_node,
            i_mtj_a: i_mtj,
            g_mtj_s: g_mtj,
            max_barrier_v,
        })
    }

    fn solve_dc_steady_state<F>(
        &self,
        dc_multiplier: f64,
        y: &mut [f64; 4],
        eval_mtj: &mut F,
    ) -> Result<(usize, DaeSystemEval)>
    where
        F: FnMut(f64) -> Result<(f64, f64, f64)>,
    {
        for iter in 0..self.config.newton_max_iters {
            let ev = self.eval_system(*y, 0.0, dc_multiplier, true, eval_mtj)?;
            let row1_is_current = ev.mass[1] == 0.0 && ev.jac_f[1][0] == 0.0;
            let res = [-ev.rhs_f[0], -ev.rhs_f[1], -ev.rhs_f[2], -ev.rhs_f[3]];
            let max_res =
                scaled_residual_inf(&res, *y, *y, [0.0; 4], 0.0, 0.0, ev.i_mtj_a, row1_is_current);
            if max_res <= 1.0e-12 {
                return Ok((iter, ev));
            }
            let mut jac = [[0.0; 4]; 4];
            for r in 0..4 {
                for c in 0..4 {
                    jac[r][c] = -ev.jac_f[r][c];
                }
            }
            let rhs = [-res[0], -res[1], -res[2], -res[3]];
            let delta = solve_4x4(jac, rhs)?;
            let mut alpha = 1.0_f64;
            let mut accepted = false;
            let mut last_eval_err: Option<EngineError> = None;
            for _ in 0..12 {
                let cand = [
                    y[0] + alpha * delta[0],
                    y[1] + alpha * delta[1],
                    y[2] + alpha * delta[2],
                    y[3] + alpha * delta[3],
                ];
                match self.eval_system(cand, 0.0, dc_multiplier, true, eval_mtj) {
                    Ok(cand_ev) => {
                        let cand_res = [
                            -cand_ev.rhs_f[0],
                            -cand_ev.rhs_f[1],
                            -cand_ev.rhs_f[2],
                            -cand_ev.rhs_f[3],
                        ];
                        // Compare `res` and `cand_res` in the shared symmetric metric
                        // `max(scale(y), scale(cand))` so neither growing from 0 nor shrinking to 0
                        // can invert Newton descent during backtracking.
                        let (base_in_shared, cand_in_shared) = scaled_residual_inf_pair(
                            &res,
                            &cand_res,
                            *y,
                            cand,
                            *y,
                            [0.0; 4],
                            0.0,
                            0.0,
                            ev.i_mtj_a,
                            cand_ev.i_mtj_a,
                            row1_is_current,
                        );
                        let cand_norm = scaled_residual_inf(
                            &cand_res,
                            cand,
                            cand,
                            [0.0; 4],
                            0.0,
                            0.0,
                            cand_ev.i_mtj_a,
                            row1_is_current,
                        );
                        if cand_in_shared < base_in_shared || cand_norm <= 1.0e-12 {
                            *y = cand;
                            accepted = true;
                            if (alpha * delta[0]).abs() <= self.config.newton_tol_v
                                && cand_norm <= 1.0e-12
                            {
                                return Ok((iter + 1, cand_ev));
                            }
                            break;
                        }
                    }
                    Err(e) => {
                        last_eval_err = Some(e);
                    }
                }
                alpha *= 0.5;
            }
            if !accepted {
                let detail = last_eval_err
                    .map(|e| format!(" (last eval error: {e})"))
                    .unwrap_or_default();
                return Err(EngineError::with_code(
                    EngineErrorCode::NonConvergence,
                    format!(
                        "ExternalCircuit '{}' DC steady-state Newton backtracking failed{detail}",
                        self.config.id
                    ),
                ));
            }
        }
        Err(EngineError::with_code(
            EngineErrorCode::NonConvergence,
            format!(
                "ExternalCircuit '{}' DC steady-state Newton failed to converge in {} iterations",
                self.config.id, self.config.newton_max_iters
            ),
        ))
    }

    fn solve_stage_internal<F>(
        &self,
        t_stage_s: f64,
        dt_stage_s: f64,
        dc_multiplier: f64,
        i_fl_ext_a: f64,
        eval_mtj: &mut F,
    ) -> Result<(CircuitDaeStageResult, DaeSystemEval)>
    where
        F: FnMut(f64) -> Result<(f64, f64, f64)>,
    {
        if !t_stage_s.is_finite()
            || !dt_stage_s.is_finite()
            || dt_stage_s < 0.0
            || !dc_multiplier.is_finite()
            || !i_fl_ext_a.is_finite()
        {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "ExternalCircuit stage evaluation requires finite inputs and dt_stage_s >= 0",
            ));
        }

        let v_s = self.config.v_s_at(t_stage_s);
        let y_n = [
            self.accepted_state.v_c_pad_v,
            self.accepted_state.i_l_field_line_a,
            self.accepted_state.v_c_bias_tee_v,
            self.accepted_state.i_l_bias_tee_a,
        ];
        let f_n = self.accepted_rhs_f;
        let use_bdf1 = self.force_bdf1_next || !self.initialized;

        let mut y = y_n;
        let build_residual_and_jac = |y_cur: [f64; 4], ev: &DaeSystemEval| -> ([f64; 4], [[f64; 4]; 4]) {
            let mut r = [0.0; 4];
            let mut j = [[0.0; 4]; 4];
            for row in 0..4 {
                let m = ev.mass[row];
                let ideal_v_clamp_row0 = row == 0
                    && dt_stage_s == 0.0
                    && ev.mass[1] == 0.0
                    && ev.jac_f[1][1] == 0.0;
                if m > 0.0 && !ideal_v_clamp_row0 {
                    if dt_stage_s == 0.0 {
                        // c_1 = 0 stage: hold differential state at y_n while algebraic rows solve.
                        r[row] = y_cur[row] - y_n[row];
                        j[row][row] = 1.0;
                    } else if use_bdf1 {
                        let inv_dt = m / dt_stage_s;
                        r[row] = inv_dt * (y_cur[row] - y_n[row]) - ev.rhs_f[row];
                        for col in 0..4 {
                            j[row][col] = -ev.jac_f[row][col];
                        }
                        j[row][row] += inv_dt;
                    } else {
                        // A-stable implicit trapezoidal (Crank-Nicolson) on differential rows.
                        let inv_dt = m / dt_stage_s;
                        r[row] = inv_dt * (y_cur[row] - y_n[row])
                            - 0.5 * (ev.rhs_f[row] + f_n[row]);
                        for col in 0..4 {
                            j[row][col] = -0.5 * ev.jac_f[row][col];
                        }
                        j[row][row] += inv_dt;
                    }
                } else {
                    // Algebraic row: ALWAYS enforced strictly at stage time t_stage_s.
                    r[row] = -ev.rhs_f[row];
                    for col in 0..4 {
                        j[row][col] = -ev.jac_f[row][col];
                    }
                }
            }
            (r, j)
        };

        let mut newton_iters = 0usize;
        let mut final_ev: Option<DaeSystemEval> = None;
        let mut final_res = f64::INFINITY;

        for iter in 0..self.config.newton_max_iters {
            let ev = self.eval_system(y, v_s, dc_multiplier, false, eval_mtj)?;
            let row1_is_current = ev.mass[1] == 0.0 && ev.jac_f[1][0] == 0.0;
            let (res, jac) = build_residual_and_jac(y, &ev);
            let res_inf = scaled_residual_inf(
                &res,
                y,
                y_n,
                ev.mass,
                dt_stage_s,
                v_s,
                ev.i_mtj_a,
                row1_is_current,
            );
            if res_inf <= 1.0e-12 {
                final_ev = Some(ev);
                final_res = res_inf;
                break;
            }
            newton_iters = iter + 1;
            let rhs = [-res[0], -res[1], -res[2], -res[3]];
            let delta = solve_4x4(jac, rhs)?;

            let mut alpha = 1.0_f64;
            let mut accepted = false;
            for _ in 0..12 {
                let cand = [
                    y[0] + alpha * delta[0],
                    y[1] + alpha * delta[1],
                    y[2] + alpha * delta[2],
                    y[3] + alpha * delta[3],
                ];
                if let Ok(cand_ev) = self.eval_system(cand, v_s, dc_multiplier, false, eval_mtj) {
                    let (cand_res, _) = build_residual_and_jac(cand, &cand_ev);
                    // Compare `res` and `cand_res` in the shared symmetric metric
                    // `max(scale(y), scale(cand))` so neither growing from 0 nor shrinking to 0
                    // can invert Newton descent during backtracking.
                    let (base_in_shared, cand_in_shared) = scaled_residual_inf_pair(
                        &res,
                        &cand_res,
                        y,
                        cand,
                        y_n,
                        ev.mass,
                        dt_stage_s,
                        v_s,
                        ev.i_mtj_a,
                        cand_ev.i_mtj_a,
                        row1_is_current,
                    );
                    let cand_inf = scaled_residual_inf(
                        &cand_res,
                        cand,
                        y_n,
                        cand_ev.mass,
                        dt_stage_s,
                        v_s,
                        cand_ev.i_mtj_a,
                        row1_is_current,
                    );
                    if cand_in_shared < base_in_shared || cand_inf <= 1.0e-12 {
                        y = cand;
                        accepted = true;
                        if (alpha * delta[0]).abs() <= self.config.newton_tol_v
                            && cand_inf <= 1.0e-12
                        {
                            final_ev = Some(cand_ev);
                            final_res = cand_inf;
                        }
                        break;
                    }
                }
                alpha *= 0.5;
            }
            if final_ev.is_some() {
                break;
            }
            if !accepted {
                return Err(EngineError::with_code(
                    EngineErrorCode::NonConvergence,
                    format!(
                        "ExternalCircuit '{}' stage Newton line search failed at t={t_stage_s:.6e} s (res={res_inf:.3e})",
                        self.config.id
                    ),
                ));
            }
        }

        let ev = match final_ev {
            Some(ev) => ev,
            None => {
                let ev = self.eval_system(y, v_s, dc_multiplier, false, eval_mtj)?;
                let (res, _) = build_residual_and_jac(y, &ev);
                let row1_is_current = ev.mass[1] == 0.0 && ev.jac_f[1][0] == 0.0;
                let res_inf = scaled_residual_inf(
                    &res,
                    y,
                    y_n,
                    ev.mass,
                    dt_stage_s,
                    v_s,
                    ev.i_mtj_a,
                    row1_is_current,
                );
                if res_inf > 1.0e-12 {
                    return Err(EngineError::with_code(
                        EngineErrorCode::NonConvergence,
                        format!(
                            "circuit_kcl_kvl_residual.v1 failed for '{}': res={res_inf:.3e} > 1e-12 after {} iters",
                            self.config.id, self.config.newton_max_iters
                        ),
                    ));
                }
                final_res = res_inf;
                ev
            }
        };

        let i_fl = self.resolved_i_field_line(y[1], i_fl_ext_a);
        let state = MtjCircuitStageState {
            time_s: t_stage_s,
            v_c_pad_v: y[0],
            v_c_bias_tee_v: y[2],
            i_l_bias_tee_a: y[3],
            i_l_field_line_a: y[1],
            v_mtj_v: self.reported_v_mtj(y[0], ev.v_node_v),
            i_mtj_a: ev.i_mtj_a,
            i_field_line_a: i_fl,
            r_mtj_ohm: self.reported_r_mtj(ev.g_mtj_s),
            g_mtj_s: ev.g_mtj_s,
            max_barrier_voltage_v: ev.max_barrier_v,
            lockin_v_dc_acc: self.accepted_state.lockin_v_dc_acc,
            lockin_in_phase_acc: self.accepted_state.lockin_in_phase_acc,
            lockin_quad_acc: self.accepted_state.lockin_quad_acc,
            lockin_weight_s: self.accepted_state.lockin_weight_s,
        };

        Ok((
            CircuitDaeStageResult {
                state,
                v_junc_v: y[0],
                v_node_v: ev.v_node_v,
                i_tot_a: y[1],
                i_mtj_a: ev.i_mtj_a,
                i_field_line_a: i_fl,
                kcl_kvl_residual: final_res,
                newton_iterations: newton_iters,
            },
            ev,
        ))
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn scaled_residual_inf_pair(
    res_a: &[f64; 4],
    res_b: &[f64; 4],
    y_a: [f64; 4],
    y_b: [f64; 4],
    y_n: [f64; 4],
    mass: [f64; 4],
    dt_stage_s: f64,
    v_s: f64,
    i_mtj_a: f64,
    i_mtj_b: f64,
    row1_is_current: bool,
) -> (f64, f64) {
    let scale_i = i_mtj_a
        .abs()
        .max(i_mtj_b.abs())
        .max(y_a[1].abs())
        .max(y_b[1].abs())
        .max(y_a[3].abs())
        .max(y_b[3].abs())
        .max(1.0e-6);
    let scale_v = v_s
        .abs()
        .max(y_a[0].abs())
        .max(y_b[0].abs())
        .max(y_a[2].abs())
        .max(y_b[2].abs())
        .max(1.0e-3);
    let row1_scale = if row1_is_current { scale_i } else { scale_v };
    let base_scales = [scale_i, row1_scale, scale_i.max(scale_v), scale_v.max(scale_i)];
    let state_scales = [
        y_a[0].abs().max(y_b[0].abs()).max(y_n[0].abs()).max(scale_v),
        y_a[1].abs().max(y_b[1].abs()).max(y_n[1].abs()).max(scale_i),
        y_a[2].abs().max(y_b[2].abs()).max(y_n[2].abs()).max(scale_v),
        y_a[3].abs().max(y_b[3].abs()).max(y_n[3].abs()).max(scale_i),
    ];
    let mut max_a = 0.0_f64;
    let mut max_b = 0.0_f64;
    for i in 0..4 {
        let mut scale = base_scales[i];
        if dt_stage_s > 0.0 && mass[i] > 0.0 {
            let inv_dt = mass[i] / dt_stage_s;
            scale = scale.max(inv_dt * state_scales[i]);
        }
        max_a = max_a.max(res_a[i].abs() / scale);
        max_b = max_b.max(res_b[i].abs() / scale);
    }
    (max_a, max_b)
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn scaled_residual_inf(
    res: &[f64; 4],
    y: [f64; 4],
    y_n: [f64; 4],
    mass: [f64; 4],
    dt_stage_s: f64,
    v_s: f64,
    i_mtj: f64,
    row1_is_current: bool,
) -> f64 {
    let scale_i = i_mtj.abs().max(y[1].abs()).max(y[3].abs()).max(1.0e-6);
    let scale_v = v_s.abs().max(y[0].abs()).max(y[2].abs()).max(1.0e-3);
    let row1_scale = if row1_is_current { scale_i } else { scale_v };
    let base_scales = [scale_i, row1_scale, scale_i.max(scale_v), scale_v.max(scale_i)];
    let state_scales = [
        y[0].abs().max(y_n[0].abs()).max(scale_v),
        y[1].abs().max(y_n[1].abs()).max(scale_i),
        y[2].abs().max(y_n[2].abs()).max(scale_v),
        y[3].abs().max(y_n[3].abs()).max(scale_i),
    ];
    let mut max_val = 0.0_f64;
    for i in 0..4 {
        let mut scale = base_scales[i];
        if dt_stage_s > 0.0 && mass[i] > 0.0 {
            let inv_dt = mass[i] / dt_stage_s;
            scale = scale.max(inv_dt * state_scales[i]);
        }
        max_val = max_val.max(res[i].abs() / scale);
    }
    max_val
}

/// Solve a small dense 4x4 linear system `A x = b` via Gaussian elimination with partial pivoting.
fn solve_4x4(mut a: [[f64; 4]; 4], mut b: [f64; 4]) -> Result<[f64; 4]> {
    for k in 0..4 {
        let mut pivot_row = k;
        let mut pivot_abs = a[k][k].abs();
        for r in (k + 1)..4 {
            let v = a[r][k].abs();
            if v > pivot_abs {
                pivot_abs = v;
                pivot_row = r;
            }
        }
        if !pivot_abs.is_finite() || pivot_abs <= 1.0e-30 {
            return Err(EngineError::with_code(
                EngineErrorCode::SolverFailure,
                "ExternalCircuit 4x4 Newton Jacobian is singular",
            ));
        }
        if pivot_row != k {
            a.swap(k, pivot_row);
            b.swap(k, pivot_row);
        }
        let piv = a[k][k];
        for r in (k + 1)..4 {
            let factor = a[r][k] / piv;
            a[r][k] = 0.0;
            for c in (k + 1)..4 {
                a[r][c] -= factor * a[k][c];
            }
            b[r] -= factor * b[k];
        }
    }

    let mut x = [0.0_f64; 4];
    for k in (0..4).rev() {
        let mut sum = b[k];
        for c in (k + 1)..4 {
            sum -= a[k][c] * x[c];
        }
        x[k] = sum / a[k][k];
        if !x[k].is_finite() {
            return Err(EngineError::with_code(
                EngineErrorCode::NaNValue,
                "ExternalCircuit 4x4 Newton solve produced non-finite delta",
            ));
        }
    }
    Ok(x)
}
