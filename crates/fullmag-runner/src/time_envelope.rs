use std::f64::consts::PI;

use fullmag_ir::TimeEnvelopeIR;

use crate::types::RunError;

const OP_RETURN: f64 = 0.0;
const OP_PUSH: f64 = 1.0;
const OP_LOAD_T: f64 = 2.0;
const OP_ADD: f64 = 3.0;
const OP_SUB: f64 = 4.0;
const OP_MUL: f64 = 5.0;
const OP_DIV: f64 = 6.0;
const OP_SIN: f64 = 9.0;
const OP_ABS: f64 = 22.0;
const OP_MIN: f64 = 23.0;
const OP_MAX: f64 = 24.0;
const OP_HEAVISIDE: f64 = 25.0;

#[inline]
fn emit_push(code: &mut Vec<f64>, value: f64) {
    code.push(OP_PUSH);
    code.push(value);
}

#[inline]
fn emit_sinc_clamped_arg(code: &mut Vec<f64>, pi_bw: f64, center_s: f64, eps: f64) {
    emit_push(code, pi_bw);
    code.push(OP_LOAD_T);
    emit_push(code, center_s);
    code.push(OP_SUB);
    code.push(OP_MUL);
    code.push(OP_ABS);
    emit_push(code, eps);
    code.push(OP_MAX);
}

/// Compile a runtime [`TimeEnvelopeIR`] into `fullmag_time_expr.v1` bytecode so native CPU/CUDA
/// C++ evaluators reproduce [`evaluate_time_envelope`] identically.
pub(crate) fn compile_time_envelope_to_program(
    envelope: &TimeEnvelopeIR,
) -> Result<Vec<f64>, RunError> {
    let mut code = Vec::new();
    match envelope {
        TimeEnvelopeIR::Constant { value } => {
            if !value.is_finite() {
                return Err(RunError {
                    message: "MTJ constant time envelope value must be finite".to_string(),
                });
            }
            emit_push(&mut code, *value);
            code.push(OP_RETURN);
        }
        TimeEnvelopeIR::Sinusoidal {
            amplitude,
            frequency_hz,
            phase_rad,
            offset,
        } => {
            if ![*amplitude, *frequency_hz, *phase_rad, *offset]
                .into_iter()
                .all(f64::is_finite)
            {
                return Err(RunError {
                    message: "MTJ sinusoidal time envelope parameters must be finite".to_string(),
                });
            }
            emit_push(&mut code, *offset);
            emit_push(&mut code, *amplitude);
            emit_push(&mut code, 2.0 * PI * frequency_hz);
            code.push(OP_LOAD_T);
            code.push(OP_MUL);
            emit_push(&mut code, *phase_rad);
            code.push(OP_ADD);
            code.push(OP_SIN);
            code.push(OP_MUL);
            code.push(OP_ADD);
            code.push(OP_RETURN);
        }
        TimeEnvelopeIR::Pulse {
            amplitude,
            t_on_s,
            t_off_s,
        } => {
            if ![*amplitude, *t_on_s, *t_off_s]
                .into_iter()
                .all(f64::is_finite)
            {
                return Err(RunError {
                    message: "MTJ pulse time envelope parameters must be finite".to_string(),
                });
            }
            // Exact [t_on_s, t_off_s) indicator using OP_HEAVISIDE (where H(0) = 0.5):
            //   1_{t >= t_on} = min(1.0, 2.0 * H(t - t_on))
            //   1_{t < t_off} = 1.0 - min(1.0, 2.0 * H(t - t_off))
            emit_push(&mut code, *amplitude);
            emit_push(&mut code, 1.0);
            emit_push(&mut code, 2.0);
            code.push(OP_LOAD_T);
            emit_push(&mut code, *t_on_s);
            code.push(OP_SUB);
            code.push(OP_HEAVISIDE);
            code.push(OP_MUL);
            code.push(OP_MIN);
            code.push(OP_MUL);

            emit_push(&mut code, 1.0);
            emit_push(&mut code, 1.0);
            emit_push(&mut code, 2.0);
            code.push(OP_LOAD_T);
            emit_push(&mut code, *t_off_s);
            code.push(OP_SUB);
            code.push(OP_HEAVISIDE);
            code.push(OP_MUL);
            code.push(OP_MIN);
            code.push(OP_SUB);
            code.push(OP_MUL);
            code.push(OP_RETURN);
        }
        TimeEnvelopeIR::PiecewiseLinear { points } => {
            if points.is_empty() {
                emit_push(&mut code, 0.0);
                code.push(OP_RETURN);
            } else {
                if !points[0].time_s.is_finite() || !points[0].value.is_finite() {
                    return Err(RunError {
                        message: "MTJ piecewise-linear envelope contains non-finite knot"
                            .to_string(),
                    });
                }
                emit_push(&mut code, points[0].value);
                for window in points.windows(2) {
                    let p0 = &window[0];
                    let p1 = &window[1];
                    if ![p0.time_s, p0.value, p1.time_s, p1.value]
                        .into_iter()
                        .all(f64::is_finite)
                    {
                        return Err(RunError {
                            message: "MTJ piecewise-linear envelope contains non-finite knot"
                                .to_string(),
                        });
                    }
                    let dt = p1.time_s - p0.time_s;
                    if dt <= 0.0 {
                        return Err(RunError {
                            message: "MTJ piecewise-linear envelope knots must be strictly increasing"
                                .to_string(),
                        });
                    }
                    let slope = (p1.value - p0.value) / dt;
                    emit_push(&mut code, slope);
                    code.push(OP_LOAD_T);
                    emit_push(&mut code, p0.time_s);
                    code.push(OP_MAX);
                    emit_push(&mut code, p1.time_s);
                    code.push(OP_MIN);
                    emit_push(&mut code, p0.time_s);
                    code.push(OP_SUB);
                    code.push(OP_MUL);
                    code.push(OP_ADD);
                }
                code.push(OP_RETURN);
            }
        }
        TimeEnvelopeIR::Sinc {
            amplitude,
            center_s,
            bandwidth_hz,
            offset,
        } => {
            if ![*amplitude, *center_s, *bandwidth_hz, *offset]
                .into_iter()
                .all(f64::is_finite)
            {
                return Err(RunError {
                    message: "MTJ sinc time envelope parameters must be finite".to_string(),
                });
            }
            if *bandwidth_hz == 0.0 {
                emit_push(&mut code, offset + amplitude);
                code.push(OP_RETURN);
            } else {
                let pi_bw = PI * bandwidth_hz;
                let eps = 1.0e-12 * PI;
                emit_push(&mut code, *offset);
                emit_push(&mut code, *amplitude);
                emit_sinc_clamped_arg(&mut code, pi_bw, *center_s, eps);
                code.push(OP_SIN);
                emit_sinc_clamped_arg(&mut code, pi_bw, *center_s, eps);
                code.push(OP_DIV);
                code.push(OP_MUL);
                code.push(OP_ADD);
                code.push(OP_RETURN);
            }
        }
        TimeEnvelopeIR::Tabulated { artifact_ref, .. } => {
            return Err(RunError {
                message: format!(
                    "MTJ compiled time envelope requires materialized artifact '{artifact_ref}'"
                ),
            });
        }
    }

    if code.len() > fullmag_expr::MAX_TIME_PROGRAM_WORDS {
        return Err(RunError {
            message: format!(
                "MTJ compiled time envelope exceeds max {} bytecode words",
                fullmag_expr::MAX_TIME_PROGRAM_WORDS
            ),
        });
    }
    if !fullmag_expr::eval_time_program(&code, 0.0).is_finite() {
        return Err(RunError {
            message: "MTJ compiled time envelope failed self-check at t = 0".to_string(),
        });
    }
    Ok(code)
}

/// Evaluate the canonical dimensionless source multiplier at an exact stage
/// time.  Artifact-backed tabulated envelopes deliberately fail closed until
/// the runtime artifact resolver is available; no implicit interpolation or
/// zero fallback is allowed.
pub(crate) fn evaluate_time_envelope(
    envelope: &TimeEnvelopeIR,
    time_s: f64,
) -> Result<f64, String> {
    if !time_s.is_finite() {
        return Err("time envelope evaluation time is non-finite".into());
    }
    let value = match envelope {
        TimeEnvelopeIR::Constant { value } => *value,
        TimeEnvelopeIR::Sinusoidal {
            amplitude,
            frequency_hz,
            phase_rad,
            offset,
        } => offset + amplitude * (2.0 * PI * frequency_hz * time_s + phase_rad).sin(),
        TimeEnvelopeIR::Pulse {
            amplitude,
            t_on_s,
            t_off_s,
        } => {
            if time_s >= *t_on_s && time_s < *t_off_s {
                *amplitude
            } else {
                0.0
            }
        }
        TimeEnvelopeIR::PiecewiseLinear { points } => {
            let Some(first) = points.first() else {
                return Ok(0.0);
            };
            if time_s <= first.time_s {
                first.value
            } else {
                let last = points.last().expect("non-empty points");
                if time_s >= last.time_s {
                    last.value
                } else {
                    let upper = points
                        .partition_point(|point| point.time_s <= time_s)
                        .min(points.len() - 1);
                    let lower = upper - 1;
                    let fraction = (time_s - points[lower].time_s)
                        / (points[upper].time_s - points[lower].time_s);
                    points[lower].value + fraction * (points[upper].value - points[lower].value)
                }
            }
        }
        TimeEnvelopeIR::Sinc {
            amplitude,
            center_s,
            bandwidth_hz,
            offset,
        } => {
            let x = bandwidth_hz * (time_s - center_s);
            let sinc = if x.abs() <= 1.0e-12 {
                1.0
            } else {
                let pi_x = PI * x;
                pi_x.sin() / pi_x
            };
            offset + amplitude * sinc
        }
        TimeEnvelopeIR::Tabulated { artifact_ref, .. } => {
            return Err(format!(
                "tabulated time envelope requires materialized artifact '{artifact_ref}'"
            ));
        }
    };
    if value.is_finite() {
        Ok(value)
    } else {
        Err("time envelope evaluated to a non-finite value".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::TimeEnvelopePointIR;

    #[test]
    fn evaluates_all_runtime_variants() {
        assert_eq!(
            evaluate_time_envelope(&TimeEnvelopeIR::Constant { value: 2.0 }, 1.0),
            Ok(2.0)
        );
        let sinusoidal = TimeEnvelopeIR::Sinusoidal {
            amplitude: 0.5,
            frequency_hz: 1.0,
            phase_rad: 0.0,
            offset: 1.0,
        };
        assert!((evaluate_time_envelope(&sinusoidal, 0.25).unwrap() - 1.5).abs() < 1.0e-12);
        let pulse = TimeEnvelopeIR::Pulse {
            amplitude: 3.0,
            t_on_s: 1.0,
            t_off_s: 2.0,
        };
        assert_eq!(evaluate_time_envelope(&pulse, 1.0), Ok(3.0));
        assert_eq!(evaluate_time_envelope(&pulse, 2.0), Ok(0.0));
        let piecewise = TimeEnvelopeIR::PiecewiseLinear {
            points: vec![
                TimeEnvelopePointIR {
                    time_s: 0.0,
                    value: 1.0,
                },
                TimeEnvelopePointIR {
                    time_s: 2.0,
                    value: 3.0,
                },
            ],
        };
        assert_eq!(evaluate_time_envelope(&piecewise, 1.0), Ok(2.0));
        let sinc = TimeEnvelopeIR::Sinc {
            amplitude: 2.0,
            center_s: 0.0,
            bandwidth_hz: 1.0,
            offset: 0.5,
        };
        assert_eq!(evaluate_time_envelope(&sinc, 0.0), Ok(2.5));
    }

    #[test]
    fn tabulated_requires_artifact_resolution() {
        let error = evaluate_time_envelope(
            &TimeEnvelopeIR::Tabulated {
                artifact_ref: "artifact://current".into(),
                interpolation: Default::default(),
                extrapolation: Default::default(),
                bandwidth_hz: None,
            },
            0.0,
        )
        .expect_err("tabulated envelope must fail closed");
        assert!(error.contains("artifact://current"));
    }

    #[test]
    fn compiled_time_envelope_bytecode_matches_cpu_evaluator_across_all_variants() {
        let envelopes = vec![
            TimeEnvelopeIR::Constant { value: 2.5 },
            TimeEnvelopeIR::Sinusoidal {
                amplitude: 0.75,
                frequency_hz: 1.5e9,
                phase_rad: 0.4,
                offset: -0.25,
            },
            TimeEnvelopeIR::Pulse {
                amplitude: 3.0,
                t_on_s: 1.0e-9,
                t_off_s: 2.5e-9,
            },
            TimeEnvelopeIR::PiecewiseLinear {
                points: vec![
                    TimeEnvelopePointIR {
                        time_s: 0.0,
                        value: 0.2,
                    },
                    TimeEnvelopePointIR {
                        time_s: 1.0e-9,
                        value: 1.4,
                    },
                    TimeEnvelopePointIR {
                        time_s: 2.0e-9,
                        value: 0.6,
                    },
                    TimeEnvelopePointIR {
                        time_s: 3.0e-9,
                        value: 2.0,
                    },
                ],
            },
            TimeEnvelopeIR::Sinc {
                amplitude: 1.8,
                center_s: 1.5e-9,
                bandwidth_hz: 2.0e9,
                offset: 0.3,
            },
        ];

        let sample_times = [
            -0.5e-9, 0.0, 0.5e-9, 1.0e-9, 1.5e-9, 2.0e-9, 2.5e-9, 3.0e-9, 4.0e-9,
        ];
        for env in &envelopes {
            let prog = compile_time_envelope_to_program(env)
                .expect("runtime envelope must compile to fullmag_time_expr.v1");
            for &t in &sample_times {
                let expected = evaluate_time_envelope(env, t).expect("cpu envelope");
                let actual = fullmag_expr::eval_time_program(&prog, t);
                assert!(
                    (actual - expected).abs() <= 1.0e-12 * (1.0 + expected.abs()),
                    "envelope {env:?} at t={t}: bytecode={actual} cpu={expected}"
                );
            }
        }

        let tab_err = compile_time_envelope_to_program(&TimeEnvelopeIR::Tabulated {
            artifact_ref: "artifact://tabulated".into(),
            interpolation: Default::default(),
            extrapolation: Default::default(),
            bandwidth_hz: None,
        })
        .expect_err("tabulated compiled envelope must fail closed");
        assert!(tab_err.message.contains("artifact://tabulated"));
    }
}
