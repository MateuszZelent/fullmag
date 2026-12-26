#!/usr/bin/env python3
"""Validate managed FEM LLG time-domain scientific qualification evidence."""

from __future__ import annotations

import argparse
import json
import math
from pathlib import Path
from typing import Any


class QualificationError(RuntimeError):
    pass


def require(condition: bool, message: str) -> None:
    if not condition:
        raise QualificationError(message)


def finite_number(value: Any, label: str) -> float:
    require(isinstance(value, (int, float)) and not isinstance(value, bool), f"{label} must be numeric")
    try:
        result = float(value)
    except OverflowError as error:
        raise QualificationError(f"{label} is outside FP64") from error
    require(math.isfinite(result), f"{label} must be finite")
    return result


def validate_energy_balance(case: Any) -> None:
    require(isinstance(case, dict), "energy_balance evidence is required")
    kind = case.get("energy_balance_kind")
    validators = {
        "undriven_dissipative": "undriven_dissipative_energy_balance.v1",
        "externally_driven": "externally_driven_power_balance.v1",
        "spin_torque_driven": "spin_torque_power_balance.v1",
    }
    require(isinstance(kind, str) and kind in validators, "energy_balance_kind is unsupported")
    require(
        case.get("energy_balance_validator") == validators[kind],
        f"{kind} requires {validators[kind]}",
    )
    energy_delta = finite_number(case.get("energy_delta_j"), "energy_balance.energy_delta_j")
    tolerance = finite_number(
        case.get("energy_balance_tolerance_j"),
        "energy_balance.energy_balance_tolerance_j",
    )
    require(tolerance >= 0.0, "energy balance tolerance must be non-negative")
    if kind == "undriven_dissipative":
        require(
            energy_delta <= tolerance,
            "undriven dissipative energy increase exceeds the discretization tolerance",
        )
        return
    work = finite_number(case.get("source_work_j"), "energy_balance.source_work_j")
    dissipation = nonnegative(case, "dissipated_energy_j")
    torque = 0.0
    if kind == "spin_torque_driven":
        torque = finite_number(
            case.get("nonconservative_work_j"), "energy_balance.nonconservative_work_j"
        )
    residual = finite_number(
        case.get("energy_balance_residual_j"), "energy_balance.energy_balance_residual_j"
    )
    terms = (energy_delta, -work, -torque, dissipation)
    try:
        measured = math.fsum(terms)
    except OverflowError as error:
        raise QualificationError("energy balance overflows FP64") from error
    roundoff = 16 * math.ulp(max(map(abs, terms)))
    require(abs(measured) <= tolerance, "driven energy balance residual exceeds tolerance")
    require(abs(residual) <= tolerance and abs(measured - residual) <= roundoff,
            "reported power balance residual is inconsistent with work and dissipation")


def nonnegative(record: dict, key: str) -> float:
    value = finite_number(record.get(key), key)
    require(value >= 0.0, f"{key} must be non-negative")
    return value


def validate_macrospin(rows: Any) -> None:
    require(isinstance(rows, list) and len(rows) == 3, "macrospin must contain exactly three damping cases")
    require(all(isinstance(row, dict) for row in rows), "each macrospin row must be an object")
    alphas = sorted(finite_number(row.get("alpha"), "macrospin.alpha") for row in rows)
    require(alphas == [0.1, 1.0, 10.0], "macrospin must qualify alpha={0.1,1,10}")
    for row in rows:
        t = finite_number(row.get("time_s"), "macrospin.time_s")
        require(abs(t - 2e-12) <= 1e-27, "macrospin time must equal 2 ps")
        m = row.get("m")
        require(isinstance(m, list) and len(m) == 3, "macrospin m must contain three components")
        x, y, z = (finite_number(component, "macrospin.m") for component in m)

        # Fixed SI reference from the v1 FEM fixture, independent of the reported errors.
        alpha = row["alpha"]
        phase = 2.211e5 * 8e5 * t / (1.0 + alpha**2)
        argument = math.atanh(0.8) + alpha * phase
        transverse = 1.0 / math.cosh(argument)
        exact = (transverse * math.cos(phase), transverse * math.sin(phase), math.tanh(argument))
        require(abs(z) < 1.0, "macrospin z is outside the finite damping reference")
        metrics = {
            "norm_defect": (abs(math.hypot(x, y, z) - 1), 5e-12, 1.0),
            "vector_error": (math.dist((x, y, z), exact), 2e-8, 1.0),
            "frequency_relative_error": (
                abs(math.remainder(math.atan2(y, x) - phase, math.tau)) / phase, 2e-8, phase),
            "damping_relative_error": (
                abs(math.atanh(z) - argument) / (alpha * phase), 2e-8, alpha * phase),
        }
        for key, (measured, limit, denominator) in metrics.items():
            reported = nonnegative(row, key)
            require(max(measured, reported) <= limit, f"macrospin {key} exceeds FP64 budget")
            require(abs(measured - reported) <= 32 * math.ulp(1.0) / denominator,
                    f"macrospin {key} disagrees with final magnetization")
        require(type(row.get("accepted_steps")) is int and row["accepted_steps"] > 0,
                "macrospin accepted_steps must be positive")
        require(type(row.get("rejected_attempts")) is int and row["rejected_attempts"] >= 0,
                "macrospin rejected_attempts must be non-negative")


def validate_exchange(case: Any) -> None:
    require(isinstance(case, dict), "exchange_eigenmode evidence is required")
    require(case.get("integrator") == "rk45", "exchange eigenmode must qualify RK45")
    alpha = finite_number(case.get("alpha"), "exchange.alpha")
    gamma = finite_number(case.get("gamma_mu0"), "exchange.gamma_mu0")
    require(alpha == 0.1 and gamma == 2.211e5, "exchange fixture material differs from v1")
    kappa = finite_number(case.get("operator_eigenvalue_am"), "exchange.operator_eigenvalue_am")
    require(kappa > 0.0, "exchange operator eigenvalue must be positive")
    shape, field = case.get("operator_shape"), case.get("operator_field_per_amplitude_am")
    require(isinstance(shape, list) and isinstance(field, list) and len(shape) == len(field) == 4,
            "exchange operator evidence must contain four nodes")
    shape = [finite_number(x, "exchange.operator_shape") for x in shape]
    field = [finite_number(x, "exchange.operator_field_per_amplitude_am") / kappa for x in field]
    require(all(math.isfinite(x) and abs(x) <= 2.0 for x in field),
            "exchange operator field is inconsistent with its eigenvalue")
    require(abs(math.hypot(*shape) - 1.0) <= 1e-12 and abs(math.fsum(shape)) <= 1e-12,
            "exchange operator shape must be normalized and zero mean")
    rayleigh = -math.fsum(x * y for x, y in zip(shape, field))
    require(abs(rayleigh - 1.0) <= 1e-12, "exchange operator eigenvalue disagrees with field")
    residual = math.hypot(*(y + x for x, y in zip(shape, field))) / math.hypot(*shape)
    reported_residual = nonnegative(case, "operator_residual_relative")
    require(max(residual, reported_residual) <= 2e-6 and abs(residual - reported_residual) <= 1e-14,
            "exchange operator residual disagrees with field or exceeds tolerance")

    steps = case.get("dt_study")
    require(isinstance(steps, list) and len(steps) == 3, "exchange eigenmode requires dt, dt/2, dt/4")
    require(all(isinstance(row, dict) for row in steps), "exchange runs must be objects")
    dts = [nonnegative(row, "dt_s") for row in steps]
    require(min(dts) > 0, "exchange steps must be positive")
    times = [nonnegative(row, "time_s") for row in steps]
    require(min(times) > 0 and max(times) - min(times) <= 1e-24, "exchange runs must share an endpoint")
    require(abs(dts[0] / dts[1] - 2.0) <= 1e-12 and abs(dts[1] / dts[2] - 2.0) <= 1e-12,
            "exchange timestep study must halve dt exactly")
    omega = gamma * kappa / (1.0 + alpha * alpha)
    require(math.isfinite(omega) and omega > 0, "exchange frequency must be finite and positive")
    errors = []
    frequency_errors = []
    decay_errors = []
    for row, dt, time in zip(steps, dts, times):
        count = row.get("steps")
        require(type(count) is int and count > 0 and math.isclose(count * dt, time, rel_tol=1e-13, abs_tol=1e-25),
                "exchange step count does not reach the stated time")
        mode = row.get("mode")
        require(isinstance(mode, list) and len(mode) == 2, "exchange mode must contain real and imaginary components")
        real, imag = (finite_number(x, "exchange.mode") for x in mode)
        phase = omega * time
        require(math.isfinite(phase) and phase > 0.0, "exchange phase must be finite and positive")
        amplitude = math.exp(-alpha * phase)
        exact = complex(amplitude * math.cos(phase), amplitude * math.sin(phase))
        measured_error = abs(complex(real, imag) - exact)
        reported_error = nonnegative(row, "complex_error")
        require(math.isclose(measured_error, reported_error, rel_tol=1e-10, abs_tol=8 * math.ulp(1.0)),
                "exchange complex error disagrees with the measured mode")
        require(reported_error > 0, "exchange convergence requires positive errors")
        errors.append(reported_error)
        norm = math.hypot(real, imag)
        require(norm > 0 and math.isfinite(norm), "exchange mode amplitude must be finite and positive")
        frequency_errors.append(abs(math.remainder(math.atan2(imag, real) - phase, math.tau)) / phase)
        decay_errors.append(abs(math.log(norm) + alpha * phase) / (alpha * phase))
    measured_order = min(math.log2(a) - math.log2(b) for a, b in zip(errors, errors[1:]))
    order = finite_number(case.get("observed_order"), "exchange.observed_order")
    require(math.isclose(order, measured_order, abs_tol=1e-12, rel_tol=1e-13),
            "exchange observed order does not match the error series")
    require(order >= 4.5, "RK45 exchange eigenmode observed order must be at least 4.5")
    for key, measured in (("frequency_relative_error", frequency_errors[-1]),
                          ("decay_relative_error", decay_errors[-1])):
        reported = nonnegative(case, key)
        scale = omega * times[-1] * (alpha if key == "decay_relative_error" else 1.0)
        require(max(measured, reported) <= 2e-3 and abs(measured - reported) <= 16 * math.ulp(1.0) / scale,
                f"exchange {key} exceeds budget or disagrees with the measured mode")


def validate_fast_mode(case: Any) -> None:
    require(isinstance(case, dict), "fast_mode evidence is required")
    require(case.get("decision") == "accepted_after_rejection" and
            case.get("first_decision") == "retry" and case.get("accepted_decision") == "accepted",
            "fast mode must reject the first proposal and accept the last")
    require(type(case.get("rejected_attempts")) is int and case["rejected_attempts"] > 0,
            "fast mode must report at least one rejection")
    first_dt = nonnegative(case, "first_dt_s")
    accepted_dt = nonnegative(case, "accepted_dt_s")
    require(0 < accepted_dt < first_dt, "fast mode must reduce its timestep")
    require(nonnegative(case, "first_eta") > 1.0 and nonnegative(case, "eta") <= 1.0,
            "fast-mode attempt errors must cross the acceptance threshold")
    initial = nonnegative(case, "initial_mode_amplitude")
    accepted = nonnegative(case, "accepted_mode_amplitude")
    require(initial > 0 and accepted <= initial, "accepted fast mode must not grow")
    ratio = nonnegative(case, "amplitude_ratio")
    require(ratio <= 1.0 and math.isclose(ratio, accepted / initial, rel_tol=1e-12, abs_tol=1e-15),
            "fast-mode amplitude ratio disagrees with the measured amplitudes")


def validate_relax_to_run(case: Any) -> None:
    require(isinstance(case, dict), "relax_to_run evidence is required")
    for field in (
        "state_handoff_exact",
        "run_clock_zero_before_first_attempt",
        "fresh_endpoint_fields",
        "energy_descent_within_budget",
        "trace_replay_exact",
        "state_replay_within_budget",
    ):
        require(case.get(field) is True, f"relax_to_run.{field} must be true")
    require(case.get("relax_converged") is True, "relax_to_run requires a strict relaxation certificate")
    require(finite_number(case.get("energy_delta_j"), "relax_to_run.energy_delta_j") <= nonnegative(case, "energy_budget_j"), "relax-to-run energy exceeds its numerical budget")
    require(finite_number(case.get("demag_residual"), "relax_to_run.demag_residual") >= 0.0, "relax-to-run demag residual must be non-negative")
    require(nonnegative(case, "state_replay_max_abs_error") <= 1.0e-14, "relax-to-run replay state mismatch exceeds FP64 budget")
    require(nonnegative(case, "demag_residual_replay_abs_error") <= 1.0e-15, "relax-to-run replay demag residual mismatch exceeds FP64 budget")
    require(nonnegative(case, "accepted_dt_s") > 0, "relax-to-run must advance the clock")
    for name in ("handoff_m", "endpoint_m"):
        m = case.get(name)
        require(isinstance(m, list) and len(m) == 12, f"{name} must contain four three-vectors")
        for i in range(0, 12, 3):
            norm = math.hypot(*(finite_number(v, name) for v in m[i:i+3]))
            require(abs(norm - 1.0) <= 1e-10, f"invalid {name} norm at node {i // 3}")


def validate(document: Any, expected_device: str) -> None:
    require(isinstance(document, dict), "qualification root must be an object")
    require(document.get("schema_version") == "fem_llg_time_domain_qualification.v1", "unexpected qualification schema")
    require(document.get("status") == "pass", "qualification status must be pass")
    require(document.get("backend") == "fem", "qualification backend must be fem")
    require(document.get("device") == expected_device, f"qualification device must be {expected_device}")
    require(document.get("precision") == "fp64", "first qualification lane must be FP64")
    validate_energy_balance(document.get("energy_balance"))
    validate_macrospin(document.get("macrospin"))
    validate_exchange(document.get("exchange_eigenmode"))
    validate_fast_mode(document.get("fast_mode"))
    validate_relax_to_run(document.get("relax_to_run"))
    balance = document["energy_balance"]
    if balance["energy_balance_kind"] == "undriven_dissipative":
        # Both sets of values are serialized from the same native measurement.
        relax = document["relax_to_run"]
        require(balance["energy_delta_j"] == relax["energy_delta_j"]
                and balance["energy_balance_tolerance_j"] == relax["energy_budget_j"],
                "energy balance disagrees with the Relax → Run measurement")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("artifact", type=Path)
    parser.add_argument("--device", choices=("cpu", "gpu"), default="cpu")
    args = parser.parse_args()
    try:
        validate(json.loads(args.artifact.read_text(encoding="utf-8")), args.device)
    except (OSError, json.JSONDecodeError, QualificationError) as error:
        print(f"FAIL: {error}")
        return 1
    print(f"FEM LLG time-domain {args.device.upper()} FP64 qualification artifact PASS")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
