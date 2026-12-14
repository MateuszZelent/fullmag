"""Reintegrate deliberately wrong Bloch operators and require checker rejection.

The reference Gamma orbit and the full, signed phase grid are immutable.
Only temporary copies of the four spectrum rows are modified. Each synthetic
row has consistent principal exponents, growth and multipliers, so a failed
format check cannot stand in for rejection of the wrong physics.
"""

import argparse
import cmath
from copy import deepcopy
import json
import math
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

if __package__:
    from ._fem_forced_2b_monodromy import ALPHA, GAMMA, block, build, cross, monodromy, orbit
    from .check_fem_forced_2b_bloch_demag import check_bloch_demag, _multiset_error
else:
    from _fem_forced_2b_monodromy import ALPHA, GAMMA, block, build, cross, monodromy, orbit
    from check_fem_forced_2b_bloch_demag import check_bloch_demag, _multiset_error


def zero_pump_metrics(operator, bias, omega):
    """Fixed-frequency, zero-RF tangent at the north pole in Cartesian x,y."""
    spins = operator.shape[0] // 3
    axis = np.zeros((spins, 3))
    axis[:, 2] = 1.0
    field = (operator @ axis.ravel()).reshape(axis.shape) + np.asarray(bias)
    xy = np.flatnonzero(np.arange(3 * spins) % 3 != 2)
    torque = GAMMA / omega * np.cross(axis, field)[:, :2].ravel()
    rot = block(cross(axis))
    spatial = GAMMA / omega * (rot @ operator - block(cross(field)))
    dc = spatial[np.ix_(xy, xy)]
    time = np.eye(2 * spins) - ALPHA * rot[np.ix_(xy, xy)]
    derivative = np.zeros((7, 7))
    for k in (1, 2, 3):
        derivative[2 * k - 1, 2 * k] = k
        derivative[2 * k, 2 * k - 1] = -k
    jac = np.kron(np.eye(7), dc) + np.kron(derivative, time)
    residual = np.zeros(len(jac))
    residual[: 2 * spins] = torque
    delta = np.linalg.solve(jac, -residual)
    return {
        "field_component_max_a_per_m": np.max(abs(field), axis=0).tolist(),
        "field_z_min_a_per_m": float(min(field[:, 2])),
        "initial_torque_linf": float(max(abs(torque))),
        "initial_torque_l2": float(np.linalg.norm(torque)),
        "jacobian_frobenius": float(np.linalg.norm(jac)),
        "jacobian_max": float(np.max(abs(jac))),
        "dc_max": float(max(abs(delta[: 2 * spins]))),
        "ac_max": float(max(abs(delta[2 * spins :]))),
        "linear_solve_error": float(max(abs(jac @ delta + residual))),
    }


def _pairs(values):
    return [[float(v.real), float(v.imag)] for v in values]


def _substitute(row, multipliers):
    """Update all derived spectral quantities, including the growth sign."""
    a = row["analysis"]
    omega = row["pump_angular_frequency_rad_s"]
    exponents = [cmath.log(x) * (omega / math.tau) for x in multipliers]
    a["multipliers"] = _pairs(multipliers)
    a["exponents_per_s"] = _pairs(exponents)
    growth = max(v.real for v in exponents)
    a["max_growth_per_s"] = growth
    a["leading_exponent_sign"] = (
        "near_neutral"
        if abs(growth) <= a["growth_sign_resolution_per_s"]
        else "negative"
        if growth < 0
        else "positive"
    )


def check_operator_mutations(run: Path, *, expected_device="cpu"):
    artifact = run / "artifacts/floquet_stability"
    (source,) = run.glob("stages/*/nonlinear_frc.zarr")
    baseline = check_bloch_demag(
        artifact, source.parent, recompute=True, expected_device=expected_device
    )
    plan = json.loads((source / "resolved_fem_orbit_plan.json").read_bytes())
    ops, _, _ = build(plan["mesh"])
    exchange0, poisson0, _ = ops(0.0)
    a0 = (exchange0 + poisson0).real
    trajectory, _ = orbit(a0)
    rows = [json.loads(line) for line in (artifact / "spectra.jsonl").read_text().splitlines()]
    result = {}
    # Rebuild the two signs independently. Conjugate spectra are a check
    # specific to this example, never an input to the other sector.
    qhigh = max(row["modulation_q_rad_per_m"][0] for row in rows)
    signed = {q: ops(q)[:2] for q in (-qhigh, qhigh, -100.0, 100.0)}
    faults = {}
    for factor in (0, -1, 2):
        faults[f"poisson_scale_{factor}"] = {
            q: signed[q][0] + factor * signed[q][1] for q in (-qhigh, qhigh)
        }
    faults["gamma_instead_of_small_q"] = {100.0: a0}
    faults["reversed_small_q"] = {100.0: sum(signed[-100.0])}
    faults["gamma_poisson_only"] = {100.0: signed[100.0][0] + poisson0}

    with TemporaryDirectory(prefix="fem-bloch-mutations-") as directory:
        temporary = Path(directory)
        (temporary / "manifest.json").write_bytes((artifact / "manifest.json").read_bytes())
        for fault, operators in faults.items():
            mutated = deepcopy(rows)
            shifts = []
            for row in mutated:
                q = row["modulation_q_rad_per_m"][0]
                if q not in operators:
                    continue
                wrong, metrics = monodromy(trajectory, a0, operators[q])
                if metrics["leak"] > 1e-9:
                    raise ValueError(f"{fault} failed the independent tangency check")
                shifts.append(
                    {
                        "q_rad_per_m": q,
                        "radius": metrics["radius"],
                        "matched_distance": _multiset_error(
                            row["analysis"]["multipliers"], _pairs(wrong)
                        ),
                    }
                )
                _substitute(row, wrong)
            if len(shifts) != len(operators):
                raise ValueError(f"{fault} did not reach all intended sectors")
            (temporary / "spectra.jsonl").write_text(
                "".join(json.dumps(row, allow_nan=False) + "\n" for row in mutated)
            )
            try:
                check_bloch_demag(temporary, source.parent, expected_device=expected_device)
            except ValueError as exc:
                if not str(exc).startswith(
                    ("absolute demag reference mismatch", "independent monodromy mismatch")
                ):
                    raise
                result[fault] = {"rejection": str(exc), "sectors": shifts}
            else:
                raise ValueError(f"checker accepted {fault}")
    return {
        "baseline": baseline,
        "rejected_operators": result,
        "zero_pump": zero_pump_metrics(
            a0, plan["external_field"], rows[0]["pump_angular_frequency_rad_s"]
        ),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--expected-device", choices=("cpu", "gpu"), default="cpu")
    args = parser.parse_args()
    print(
        json.dumps(
            check_operator_mutations(args.run, expected_device=args.expected_device),
            allow_nan=False,
            indent=2,
        )
    )
