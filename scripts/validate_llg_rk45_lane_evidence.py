#!/usr/bin/env python3
"""Independent numerical checks for one native RK45 qualification lane."""
from __future__ import annotations

import argparse
import json
import math
from pathlib import Path
from typing import Any

MEASUREMENT_SCHEMA = "fullmag.llg_rk45_native_measurement.v1"
GAMMA = 2.211e5
FIELD = 8.0e5
ALPHA = 0.1
OMEGA = GAMMA * FIELD / (1 + ALPHA * ALPHA)
END_TIME = 1.6 / OMEGA


class EvidenceError(RuntimeError):
    pass


def require(condition: bool, message: str) -> None:
    if not condition:
        raise EvidenceError(message)


def number(value: Any, label: str) -> float:
    require(type(value) in (float, int), f"{label} must be numeric")
    try:
        value = float(value)
    except OverflowError as error:
        raise EvidenceError(f"{label} overflows") from error
    require(math.isfinite(value), f"{label} must be finite")
    return value


def count(value: Any, label: str, minimum: int = 0) -> int:
    require(type(value) is int and value >= minimum, f"{label} must be an integer >= {minimum}")
    return value


def exact_macrospin(time: float) -> tuple[float, float, float]:
    phase = OMEGA * time
    transverse = 1 / math.cosh(ALPHA * phase)
    return (transverse * math.cos(phase), transverse * math.sin(phase), math.tanh(ALPHA * phase))


def validate_gpu_receipt(receipt: Any, backend: str, precision: str) -> None:
    require(isinstance(receipt, dict), "strict GPU execution receipt is required")
    require(receipt.get("requested") == "strict_device" and receipt.get("resolved") == "device_resident"
            and receipt.get("executed") == "cuda_" + backend, "GPU execution fell back or is not device resident")
    require(receipt.get("precision") == precision and receipt.get("integrator") == "rk45",
            "GPU execution precision or integrator mismatch")
    count(receipt.get("device_ordinal"), "device_ordinal")
    required = count(receipt.get("required_operator_mask"), "required_operator_mask", 1)
    # The fixture enables exchange and a constant external field.
    minimum = 0x1d1 if backend == "fem" else 0x63
    known_mask = 0x1fff if backend == "fem" else (1 << 24) - 1
    require(required & minimum == minimum and required & ~known_mask == 0,
            "GPU receipt omits required fixture operators or has unknown operators")
    for field in ("resolved_device_operator_mask", "executed_device_operator_mask"):
        require(receipt.get(field) == required, f"{field} does not cover required operators")
    for field in ("resolved_host_operator_mask", "resolved_unknown_operator_mask",
                  "executed_host_operator_mask", "executed_unknown_operator_mask", "fallback_count",
                  "hot_loop_full_vector_h2d_bytes", "hot_loop_full_vector_d2h_bytes",
                  "hot_loop_host_compute_count"):
        require(type(receipt.get(field)) is int and receipt[field] == 0, f"GPU receipt {field} must be zero")
    require(receipt.get("accounting_valid") is True, "GPU receipt accounting is invalid")


def validate_measurement(document: Any) -> None:
    require(isinstance(document, dict) and document.get("schema_version") == MEASUREMENT_SCHEMA,
            "unsupported native measurement schema")
    backend, device = document.get("backend"), document.get("device")
    precision, policy = document.get("precision"), document.get("timestep_policy")
    require((backend, device, precision) in {
        ("fdm", "cpu", "fp64"), ("fdm", "cuda", "fp64"), ("fdm", "cuda", "fp32"),
        ("fem", "cpu", "fp64"), ("fem", "gpu", "fp64"),
    }, "unsupported execution lane")
    require(document.get("integrator") == "rk45" and policy in ("fixed", "adaptive")
            and document.get("fixture") == "macrospin_constant_field", "unsupported fixture or policy")
    runs = document.get("runs")
    require(isinstance(runs, list) and len(runs) == (3 if policy == "fixed" else 1),
            "fixed requires three resolutions and adaptive requires one retry study")
    if device == "cpu":
        require(document.get("gpu_receipt") is None, "CPU measurement cannot claim GPU execution")
    else:
        validate_gpu_receipt(document.get("gpu_receipt"), backend, precision)
    errors, dts = [], []
    for row in runs:
        require(isinstance(row, dict), "run must be an object")
        dt, time = number(row.get("dt_s"), "dt_s"), number(row.get("time_s"), "time_s")
        require(dt > 0 and math.isclose(time, END_TIME, rel_tol=2e-12), "run must reach the fixed endpoint")
        steps = count(row.get("accepted_steps"), "accepted_steps", 1)
        rejected = count(row.get("rejected_attempts"), "rejected_attempts")
        if policy == "fixed":
            require(rejected == 0 and math.isclose(dt * steps, time, rel_tol=2e-12),
                    "fixed steps must use exactly dt with no retry")
        else:
            require(rejected > 0, "adaptive study must demonstrate a rejected proposal")
        m = row.get("m")
        require(isinstance(m, list) and len(m) == 3, "m must be a three-vector")
        m = tuple(number(v, "m") for v in m)
        norm_budget = 2e-5 if precision == "fp32" else 5e-12
        require(abs(math.hypot(*m) - 1) <= norm_budget, "magnetization norm exceeds budget")
        error = math.dist(m, exact_macrospin(time))
        # For a positive applied z field the Zeeman energy is proportional to -m_z.
        require(m[2] > 0, "Zeeman energy did not dissipate")
        energy = number(row.get("external_energy_j"), "external_energy_j")
        volume = (12e-9) ** 3 / 6 if backend == "fem" else (2e-9) ** 3
        expected_energy = -4 * math.pi * 1e-7 * 8e5 * FIELD * volume * m[2]
        energy_budget = 5e-4 if precision == "fp32" else 2e-8
        require(math.isclose(energy, expected_energy, rel_tol=energy_budget),
                "measured Zeeman energy disagrees with magnetization and SI parameters")
        dts.append(dt)
        errors.append(error)
    limit = (5e-5 if precision == "fp32" else 2e-8) if policy == "adaptive" else (
        2e-5 if precision == "fp32" else 2e-8)
    require(errors[-1] <= limit, "macrospin endpoint exceeds the precision budget")
    if policy == "fixed":
        require(all(math.isclose(a / b, 2, rel_tol=1e-12) for a, b in zip(dts, dts[1:])),
                "fixed study must halve dt twice")
        floor = 2e-6 if precision == "fp32" else 1e-13
        orders = [math.log2(a / b) for a, b in zip(errors, errors[1:]) if b > floor]
        require(errors[0] > floor and orders and min(orders) >= 4.0,
                "fixed RK45 must show fourth-order or better convergence above roundoff")


def main() -> int:
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("measurement", type=Path)
    args = parser.parse_args()
    try:
        validate_measurement(json.loads(args.measurement.read_text(encoding="utf-8")))
    except (OSError, ValueError, EvidenceError) as error:
        print(f"FAIL: {error}")
        return 1
    print(f"RK45 native measurement PASS: {args.measurement}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
