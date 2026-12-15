//! FDM effective-field term configuration.

use crate::magnetoelastic;
use crate::Vector3;
use fullmag_ir::TimeDependenceIR;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimeEvaluationSide {
    Exact,
    LeftLimit,
    RightLimit,
}

/// Keep the physical stage time unchanged when an incoming RHS needs the
/// value just before a pulse switches. Continuous waveforms ignore the side.
#[derive(Clone, Copy)]
pub struct FieldTime {
    pub seconds: f64,
    pub(crate) side: TimeEvaluationSide,
}

impl From<f64> for FieldTime {
    fn from(seconds: f64) -> Self {
        Self { seconds, side: TimeEvaluationSide::Exact }
    }
}

impl FieldTime {
    /// Select the incoming derivative without perturbing the physical time.
    pub fn incoming(seconds: f64) -> Self {
        Self { seconds, side: TimeEvaluationSide::LeftLimit }
    }

    /// Select the first derivative after a declared current event.
    pub fn outgoing(seconds: f64) -> Self {
        Self { seconds, side: TimeEvaluationSide::RightLimit }
    }

    pub(crate) fn pulse(self, on: f64, off: f64) -> f64 {
        let active = match self.side {
            TimeEvaluationSide::LeftLimit => self.seconds > on && self.seconds <= off,
            _ => self.seconds >= on && self.seconds < off,
        };
        if active { 1.0 } else { 0.0 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SlonczewskiTimeExpression {
    program: fullmag_expr::TimeProgram,
    event_times_s: Vec<f64>,
}

impl SlonczewskiTimeExpression {
    pub(crate) fn compile(expression: &fullmag_ir::TimeExpressionIR) -> crate::Result<Self> {
        let program = expression
            .compile()
            .map_err(|message| crate::EngineError::with_code(crate::EngineErrorCode::InvalidInput, message))?;
        Ok(Self {
            program,
            event_times_s: expression.event_times_s.clone(),
        })
    }

    pub(crate) fn evaluate(
        &self,
        time_seconds: f64,
        side: TimeEvaluationSide,
    ) -> crate::Result<f64> {
        if !time_seconds.is_finite() {
            return Err(crate::EngineError::with_code(
                crate::EngineErrorCode::InvalidInput,
                "Slonczewski time expression received a non-finite physical time",
            ));
        }
        // Only a stage at the declared switch needs a one-sided value.
        // A distinct time, even one representable number away, is physical.
        let at_switch = |t: f64| {
            let i = self.event_times_s.partition_point(|&event| event < t);
            self.event_times_s.get(i) == Some(&t)
        };
        let evaluation_time = if side != TimeEvaluationSide::Exact && at_switch(time_seconds) {
            match side {
                TimeEvaluationSide::LeftLimit => time_seconds.next_down(),
                TimeEvaluationSide::RightLimit => time_seconds.next_up(),
                TimeEvaluationSide::Exact => time_seconds,
            }
        } else {
            time_seconds
        };
        let value = if evaluation_time != time_seconds && at_switch(evaluation_time) {
            fullmag_expr::eval_time_program_adjacent(&self.program.code, time_seconds, evaluation_time)
        } else {
            fullmag_expr::eval_time_program(&self.program.code, evaluation_time)
        };
        if !value.is_finite() {
            return Err(crate::EngineError::with_code(
                crate::EngineErrorCode::InvalidInput,
                "Slonczewski time expression produced a non-finite current multiplier at an RK stage",
            ));
        }
        Ok(value)
    }
}

/// Time factor of one regional drive: a built-in waveform, or the
/// `fullmag_time_expr.v1` program of a hand-written mask term (ADR 0081).
#[derive(Debug, Clone, PartialEq)]
pub enum DriveTimeFunction {
    Waveform(TimeDependenceIR),
    Expression(Vec<f64>),
}

/// Immutable cell-wise spatial basis plus a time envelope for one canonical
/// regional magnetic drive. The planner/runner owns target realization;
/// integrators only evaluate this basis at their exact RK stage time.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionalFieldDriveTerm {
    pub basis_field: Vec<Vector3>,
    pub time: DriveTimeFunction,
    /// Absolute time subtracted before waveform evaluation for stage-local drives.
    pub time_offset_s: f64,
    pub enabled: bool,
}

impl RegionalFieldDriveTerm {
    pub fn multiplier_at(&self, absolute_time_s: f64) -> f64 {
        self.multiplier_at_field_time(absolute_time_s.into())
    }

    pub(crate) fn multiplier_at_field_time(&self, at: FieldTime) -> f64 {
        let time = at.seconds - self.time_offset_s;
        let waveform = match &self.time {
            DriveTimeFunction::Expression(program) => {
                return fullmag_expr::eval_time_program(program, time);
            }
            DriveTimeFunction::Waveform(waveform) => waveform,
        };
        match waveform {
            TimeDependenceIR::Constant => 1.0,
            TimeDependenceIR::Sinusoidal {
                frequency_hz,
                phase_rad,
                offset,
            } => (2.0 * std::f64::consts::PI * frequency_hz * time + phase_rad).sin() + offset,
            TimeDependenceIR::Pulse { t_on, t_off } => {
                // Construct each edge on the same absolute clock as the event scheduler.
                at.pulse(t_on + self.time_offset_s, t_off + self.time_offset_s)
            }
            TimeDependenceIR::PiecewiseLinear { points } => {
                let Some(first) = points.first() else {
                    return 0.0;
                };
                if time <= first[0] {
                    return first[1];
                }
                let last = points.last().expect("non-empty points");
                if time >= last[0] {
                    return last[1];
                }
                let upper = points.partition_point(|point| point[0] < time);
                let [t0, v0] = points[upper - 1];
                let [t1, v1] = points[upper];
                v0 + (time - t0) / (t1 - t0) * (v1 - v0)
            }
            TimeDependenceIR::SincPulse {
                cutoff_hz,
                t0,
                amplitude,
            } => {
                let x = std::f64::consts::PI * 2.0 * cutoff_hz * (time - t0);
                let sinc = if x.abs() <= 1e-4 {
                    let x2 = x * x;
                    1.0 - x2 / 6.0 + x2 * x2 / 120.0
                } else {
                    x.sin() / x
                };
                amplitude * sinc
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveFieldTerms {
    pub exchange: bool,
    pub demag: bool,
    pub external_field: Option<Vector3>,
    /// Per-node inhomogeneous external field (e.g. antenna Biot-Savart).
    /// When set, this is added on top of `external_field` for each node.
    pub per_node_field: Option<Vec<Vector3>>,
    /// Optional magnetoelastic prescribed-strain configuration.
    pub magnetoelastic: Option<MagnetoelasticTermConfig>,
    /// Uniaxial magnetocrystalline anisotropy (Ku1 + optionally Ku2).
    pub uniaxial_anisotropy: Option<UniaxialAnisotropyConfig>,
    /// Cubic magnetocrystalline anisotropy (Kc1, Kc2, and optionally Kc3).
    pub cubic_anisotropy: Option<CubicAnisotropyConfig>,
    /// Interfacial (Néel) DMI constant D [J/m²]. None = disabled.
    pub interfacial_dmi: Option<f64>,
    /// Rotated interfacial DMI constant D [J/m²] for D21 = D32. None = disabled.
    pub rotated_interfacial_dmi: Option<f64>,
    /// Bulk (Bloch) DMI constant D [J/m²]. None = disabled.
    pub bulk_dmi: Option<f64>,
    /// Zhang-Li (CIP) spin-transfer torque. None = disabled.
    pub zhang_li_stt: Option<ZhangLiSttConfig>,
    /// Slonczewski (CPP) spin-transfer torque. None = disabled.
    pub slonczewski_stt: Option<SlonczewskiSttConfig>,
    /// Spin-Orbit Torque (SOT, damping-like + field-like). None = disabled.
    pub sot: Option<SotConfig>,
    /// Oersted field from an infinite cylindrical conductor. None = disabled.
    pub oersted_cylinder: Option<OerstedCylinderConfig>,
}

/// Uniaxial magnetocrystalline anisotropy configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct UniaxialAnisotropyConfig {
    /// First-order anisotropy constant Ku1 [J/m³].
    pub ku1: f64,
    /// Second-order anisotropy constant Ku2 [J/m³]. 0.0 = first-order only.
    pub ku2: f64,
    /// Easy-axis unit vector (automatically normalised at runtime).
    pub axis: Vector3,
}

/// Cubic magnetocrystalline anisotropy configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct CubicAnisotropyConfig {
    /// First-order cubic constant Kc1 [J/m³].
    pub kc1: f64,
    /// Second-order cubic constant Kc2 [J/m³].
    pub kc2: f64,
    /// Third-order cubic constant Kc3 [J/m³].
    pub kc3: f64,
    /// First crystal axis (unit vector). Third axis = axis1 × axis2.
    pub axis1: Vector3,
    /// Second crystal axis (unit vector).
    pub axis2: Vector3,
}

/// Zhang-Li (CIP) spin-transfer torque configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct ZhangLiSttConfig {
    /// Versioned formula and spatial realization.
    pub formula: ZhangLiFormula,
    /// Current density vector j [A/m²].
    pub current_density: Vector3,
    /// Spin polarization P (dimensionless, 0 < P ≤ 1).
    pub spin_polarization: f64,
    /// Non-adiabaticity parameter β (dimensionless).
    pub non_adiabaticity: f64,
}

/// Zhang-Li evaluator identities shared by FDM CPU/GPU and the FEM reference
/// lane.  The legacy value is retained byte-for-byte; MuMax3 is an explicit
/// source-compatible central-stencil realization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ZhangLiFormula {
    #[default]
    LegacyFullmagV0,
    FullmagV1,
    FullmagV2,
    Mumax3V1,
}

/// Slonczewski (CPP) spin-transfer torque configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct SlonczewskiSttConfig {
    /// Versioned evaluator contract.
    pub formula: SlonczewskiFormula,
    /// Current density magnitude |j| [A/m²].
    pub current_density_magnitude: f64,
    /// Spin-polarization axis (unit vector p̂).
    pub spin_polarization_axis: Vector3,
    /// Asymmetry parameter Λ (dimensionless, Λ >= 1).
    pub lambda: f64,
    /// Secondary spin-transfer parameter ε' (dimensionless).
    pub epsilon_prime: f64,
    /// Spin polarization degree P (dimensionless).
    pub degree: f64,
    /// Layer thickness d [m] (used in β_STT prefactor).
    pub thickness: f64,
    /// Current sign from fixed-layer position: +1.0 for top, -1.0 for bottom.
    /// Equivalent to amumax `currentSignFromFixedLayerPosition`.
    pub current_sign: f64,
    /// Optional resolved target mask; canonical v1 requires it.
    pub active_mask: Option<Vec<bool>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlonczewskiFormula {
    /// Corrected canonical SI evaluator. With the MuMax efficiency
    /// definition epsilon=P*Lambda^2/denominator, Omega_J uses hbar/e.
    FullmagV2,
    /// Historical canonical evaluator kept only for read-only provenance.
    /// It contains the additional 1/2 and is not accepted for new runs.
    FullmagV1,
    LegacyFullmagV0,
}

/// Spin-Orbit Torque (SOT) configuration.
///
/// Models the Spin Hall Effect torque on the FM layer from an adjacent HM layer.
/// Both damping-like (DL) and field-like (FL) components are supported.
#[derive(Debug, Clone, PartialEq)]
pub struct SotConfig {
    /// Versioned evaluator contract.
    pub formula: SotFormula,
    /// Signed conventional charge-current density J [A/m²] in the HM layer.
    pub current_density: f64,
    /// Damping-like efficiency ξ_DL (≈ spin Hall angle θ_SH, dimensionless).
    pub xi_dl: f64,
    /// Field-like efficiency ξ_FL (Rashba term, dimensionless, often ~0).
    pub xi_fl: f64,
    /// Spin polarisation unit vector σ̂ (normalised at runtime if needed).
    pub sigma: Vector3,
    /// FM layer thickness t_F [m] (used in amplitude prefactor).
    pub thickness: f64,
    /// Optional per-cell torque target mask, already intersected with the magnetic active mask.
    pub active_mask: Option<Vec<bool>>,
    /// Exact authored envelope. The M0 engine admits constant envelopes only.
    pub envelope: Option<fullmag_ir::TimeEnvelopeIR>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SotFormula {
    FullmagV1,
    LegacyFullmagV0,
}

/// Oersted field configuration for infinite cylindrical conductor.
///
/// Analytical field: H_φ(r) = I·r / (2π·R²) for r <= R,
///                   H_φ(r) = I / (2π·r) for r > R.
#[derive(Debug, Clone, PartialEq)]
pub struct OerstedCylinderConfig {
    /// DC current [A].
    pub current: f64,
    /// Cylinder radius [m].
    pub radius: f64,
    /// Cross-section centre [m] (in-plane components).
    pub center: Vector3,
    /// Current-flow axis (unit vector, typically +z).
    pub axis: Vector3,
    /// Time-dependence envelope kind: 0 = constant, 1 = sinusoidal, 2 = pulse.
    pub time_dep_kind: u32,
    /// Sinusoidal frequency [Hz].
    pub time_dep_freq: f64,
    /// Sinusoidal phase [rad].
    pub time_dep_phase: f64,
    /// Sinusoidal offset.
    pub time_dep_offset: f64,
    /// Pulse on-time [s].
    pub time_dep_t_on: f64,
    /// Pulse off-time [s].
    pub time_dep_t_off: f64,
}

/// Configuration for the magnetoelastic effective field term.
#[derive(Debug, Clone, PartialEq)]
pub struct MagnetoelasticTermConfig {
    pub params: magnetoelastic::MagnetoelasticParams,
    pub strain: magnetoelastic::PrescribedStrainField,
}

impl Default for EffectiveFieldTerms {
    fn default() -> Self {
        Self {
            exchange: true,
            demag: true,
            external_field: None,
            per_node_field: None,
            magnetoelastic: None,
            uniaxial_anisotropy: None,
            cubic_anisotropy: None,
            interfacial_dmi: None,
            rotated_interfacial_dmi: None,
            bulk_dmi: None,
            zhang_li_stt: None,
            slonczewski_stt: None,
            sot: None,
            oersted_cylinder: None,
        }
    }
}

#[cfg(test)]
mod time_expression_tests {
    use super::{SlonczewskiTimeExpression, TimeEvaluationSide};

    fn pulse_expression() -> fullmag_ir::TimeExpressionIR {
        fullmag_ir::TimeExpressionIR {
            source: "heaviside(t - t_on) - heaviside(t - t_off)".into(),
            constants: std::collections::BTreeMap::from([
                ("t_off".into(), 270.0e-9),
                ("t_on".into(), 70.0e-9),
            ]),
            event_times_s: vec![70.0e-9, 270.0e-9],
        }
    }

    #[test]
    fn j_of_t_is_zero_outside_pulse_and_uses_consistent_one_sided_rk_values() {
        let expression = SlonczewskiTimeExpression::compile(&pulse_expression()).unwrap();
        assert_eq!(expression.evaluate(0.0, TimeEvaluationSide::Exact).unwrap(), 0.0);
        assert_eq!(expression.evaluate(120.0e-9, TimeEvaluationSide::Exact).unwrap(), 1.0);
        assert_eq!(expression.evaluate(350.0e-9, TimeEvaluationSide::Exact).unwrap(), 0.0);

        assert_eq!(
            expression.evaluate(70.0e-9, TimeEvaluationSide::Exact).unwrap(),
            0.5,
        );
        assert_eq!(
            expression.evaluate(70.0e-9, TimeEvaluationSide::LeftLimit).unwrap(),
            0.0,
        );
        assert_eq!(
            expression.evaluate(70.0e-9, TimeEvaluationSide::RightLimit).unwrap(),
            1.0,
        );
        assert_eq!(
            expression.evaluate(270.0e-9, TimeEvaluationSide::LeftLimit).unwrap(),
            1.0,
        );
        assert_eq!(
            expression.evaluate(270.0e-9, TimeEvaluationSide::RightLimit).unwrap(),
            0.0,
        );
    }

    #[test]
    fn current_limits_do_not_move_a_stage_across_a_nearby_event() {
        let expression = SlonczewskiTimeExpression::compile(&pulse_expression()).unwrap();
        for (edge, before, after) in [(70.0e-9_f64, 0.0, 1.0), (270.0e-9, 1.0, 0.0)] {
            // k1 starts at a distinct instant before the switch. Conversely,
            // k6 and k7 can end a distinct interval just after that switch.
            assert_eq!(
                expression.evaluate(edge.next_down(), TimeEvaluationSide::RightLimit).unwrap(),
                before,
            );
            assert_eq!(
                expression.evaluate(edge.next_up(), TimeEvaluationSide::LeftLimit).unwrap(),
                after,
            );
        }
    }

    #[test]
    fn j_of_t_rejects_non_finite_stage_values() {
        let expression = SlonczewskiTimeExpression::compile(&fullmag_ir::TimeExpressionIR {
            source: "1 / (t - singular_time)".into(),
            constants: std::collections::BTreeMap::from([("singular_time".into(), 1.0e-9)]),
            event_times_s: vec![1.0e-9],
        })
        .unwrap();
        assert!(expression.evaluate(1.0e-9, TimeEvaluationSide::Exact).is_err());
    }

    #[test]
    fn nearby_events_select_the_nearest_declared_boundary() {
        let first = 1.0_f64;
        let second = first.next_up();
        let expression = SlonczewskiTimeExpression::compile(&fullmag_ir::TimeExpressionIR {
            source: "heaviside(t - first) + 2*heaviside(t - second)".into(),
            constants: std::collections::BTreeMap::from([
                ("first".into(), first),
                ("second".into(), second),
            ]),
            event_times_s: vec![first, second],
        })
        .unwrap();

        for (t, side, expected) in [
            (first, TimeEvaluationSide::Exact, 0.5),
            (second, TimeEvaluationSide::Exact, 2.0),
            (first, TimeEvaluationSide::LeftLimit, 0.0),
            (first, TimeEvaluationSide::RightLimit, 1.0),
            (second, TimeEvaluationSide::LeftLimit, 1.0),
        ] {
            assert_eq!(expression.evaluate(t, side).unwrap(), expected, "{side:?} at {t:?}");
        }
        assert_eq!(
            expression
                .evaluate(second, TimeEvaluationSide::RightLimit)
                .unwrap(),
            3.0,
        );

        let with_events = |source: &str| {
            SlonczewskiTimeExpression::compile(&fullmag_ir::TimeExpressionIR {
                source: source.into(),
                constants: [("a".into(), first), ("b".into(), second)].into_iter().collect(),
                event_times_s: vec![first, second],
            })
            .unwrap()
        };
        let pulse = with_events("t * (heaviside(t - a) - heaviside(t - b))");
        assert_eq!(pulse.evaluate(first, TimeEvaluationSide::RightLimit).unwrap(), first);
        assert_eq!(pulse.evaluate(second, TimeEvaluationSide::LeftLimit).unwrap(), second);
        let nested = with_events("heaviside(heaviside(t - b) + a - t)");
        assert_eq!(nested.evaluate(first, TimeEvaluationSide::RightLimit).unwrap(), 0.0);
        let ambiguous = with_events("heaviside((t - a) * (b - t))");
        assert!(ambiguous.evaluate(first, TimeEvaluationSide::RightLimit).is_err());
    }
}
