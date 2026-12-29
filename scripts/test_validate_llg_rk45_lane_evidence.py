"""Contract tests for RK45 lane evidence. Synthetic values are test fixtures only."""
import copy
import math

import pytest

from validate_llg_rk45_lane_evidence import EvidenceError, validate_measurement


def measurement(policy="fixed", precision="fp64"):
    alpha, gamma, field = 0.1, 2.211e5, 8e5
    omega = gamma * field / (1 + alpha * alpha)
    time = 1.6 / omega
    phase = omega * time
    exact = [math.cos(phase) / math.cosh(alpha * phase),
             math.sin(phase) / math.cosh(alpha * phase), math.tanh(alpha * phase)]
    runs = []
    for n in ([2, 4, 8] if policy == "fixed" else [16]):
        error = 1e-5 * (2 / n) ** 5 if policy == "fixed" else 1e-8
        runs.append({"external_energy_j": -4 * math.pi * 1e-7 * 8e5 * field * (2e-9)**3 * exact[2],
                     "dt_s": time / n, "time_s": time, "accepted_steps": n,
                     "rejected_attempts": 0 if policy == "fixed" else 1,
                     "m": [exact[0] * math.cos(error) - exact[1] * math.sin(error),
                           exact[0] * math.sin(error) + exact[1] * math.cos(error), exact[2]]})
    return {"schema_version": "fullmag.llg_rk45_native_measurement.v1",
            "backend": "fdm", "device": "cpu", "precision": precision,
            "integrator": "rk45", "timestep_policy": policy,
            "fixture": "macrospin_constant_field", "runs": runs, "gpu_receipt": None}


def test_fixed_and_adaptive_are_distinct():
    validate_measurement(measurement())
    validate_measurement(measurement("adaptive"))
    bad = measurement("adaptive")
    bad["runs"][0]["rejected_attempts"] = 0
    with pytest.raises(EvidenceError):
        validate_measurement(bad)


@pytest.mark.parametrize("mutate", [
    lambda d: d["runs"][1]["m"].__setitem__(0, 0.0),
    lambda d: d["runs"][0].__setitem__("accepted_steps", 0),
    lambda d: d["runs"][0].__setitem__("rejected_attempts", 1),
    lambda d: d["runs"][1].__setitem__("dt_s", d["runs"][0]["dt_s"]),
    lambda d: d.__setitem__("device", "cuda"),
    lambda d: d["runs"][0]["m"].__setitem__(0, float("nan")),
    lambda d: d["runs"][0].__setitem__("external_energy_j", 0),
    lambda d: d.__setitem__("integrator", "rk4"),
])
def test_rejects_mismatched_or_invalid_evidence(mutate):
    bad = measurement()
    mutate(bad)
    with pytest.raises(EvidenceError):
        validate_measurement(bad)
