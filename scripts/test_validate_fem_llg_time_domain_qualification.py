from __future__ import annotations

import math

import unittest

from validate_fem_llg_time_domain_qualification import (
    QualificationError, validate_exchange, validate_fast_mode,
)


def exchange_evidence():
    alpha, gamma, kappa = 0.1, 2.211e5, 2.0e5
    omega = gamma * kappa / (1 + alpha * alpha)
    shape = [0.5, -0.5, 0.5, -0.5]
    rows = []
    for i in range(3):
        dt, time = 2e-12 / 2**i, 4e-11
        magnitude = math.exp(-alpha * omega * time)
        exact = complex(magnitude * math.cos(omega * time), magnitude * math.sin(omega * time))
        mode = exact + 1e-5 / 32**i
        rows.append({"dt_s": dt, "steps": 20 * 2**i, "time_s": time,
                     "mode": [mode.real, mode.imag], "complex_error": abs(mode - exact)})
    mode = complex(*rows[-1]["mode"])
    frequency_error = abs(math.remainder(math.atan2(mode.imag, mode.real) - omega * time, math.tau)) / (omega * time)
    decay_error = abs(math.log(abs(mode)) + alpha * omega * time) / (alpha * omega * time)
    return {
        "integrator": "rk45", "alpha": alpha, "gamma_mu0": gamma,
        "operator_eigenvalue_am": kappa, "operator_residual_relative": 0.0,
        "operator_shape": shape, "operator_field_per_amplitude_am": [-kappa * x for x in shape],
        "observed_order": min(math.log2(a["complex_error"] / b["complex_error"]) for a, b in zip(rows, rows[1:])),
        "frequency_relative_error": frequency_error, "decay_relative_error": decay_error,
        "dt_study": rows,
    }


def fast_evidence():
    return {
        "decision": "accepted_after_rejection", "rejected_attempts": 1,
        "first_decision": "retry", "accepted_decision": "accepted",
        "first_dt_s": 1e-9, "accepted_dt_s": 1e-13,
        "first_eta": 2.0, "eta": 0.5,
        "initial_mode_amplitude": 1e-3, "accepted_mode_amplitude": 0.999e-3,
        "amplitude_ratio": 0.999,
    }


class QualificationEvidenceTests(unittest.TestCase):
    def test_exchange_recomputes_operator_and_mode_errors(self):
        evidence = exchange_evidence()
        validate_exchange(evidence)
        for row in evidence["dt_study"]:
            row["mode"] = [0.0, 0.0]
        with self.assertRaises(QualificationError):
            validate_exchange(evidence)
        evidence = exchange_evidence()
        evidence["operator_field_per_amplitude_am"][0] *= -1
        with self.assertRaises(QualificationError):
            validate_exchange(evidence)

    def test_exchange_rejects_mismatched_times_and_metrics(self):
        for field in ("frequency_relative_error", "decay_relative_error", "operator_residual_relative"):
            evidence = exchange_evidence()
            evidence[field] = 0.1
            with self.assertRaises(QualificationError):
                validate_exchange(evidence)
        evidence = exchange_evidence()
        evidence["dt_study"][0]["steps"] += 1
        with self.assertRaises(QualificationError):
            validate_exchange(evidence)

    def test_fast_mode_recomputes_amplitude_and_checks_attempts(self):
        validate_fast_mode(fast_evidence())
        for field, value in (("accepted_mode_amplitude", 2e-3), ("first_eta", 0.5),
                             ("accepted_dt_s", 2e-9), ("accepted_decision", "retry"),
                             ("amplitude_ratio", 0.5)):
            evidence = fast_evidence()
            evidence[field] = value
            with self.assertRaises(QualificationError):
                validate_fast_mode(evidence)


if __name__ == "__main__":
    unittest.main()
