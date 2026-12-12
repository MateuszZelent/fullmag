"""Check the signed-Q and small-Q limits of a managed 2B Bloch demag result."""

from __future__ import annotations

import argparse
import json
from pathlib import Path

import numpy as np
from scipy.optimize import linear_sum_assignment


def _multiset_error(left: list[list[float]], right: list[list[float]]) -> float:
    x = np.asarray(left, dtype=float)
    y = np.asarray(right, dtype=float)
    if x.shape != y.shape or x.ndim != 2 or x.shape[1] != 2 or len(x) == 0:
        raise ValueError("the sectors must have equally sized nonempty complex spectra")
    if not np.isfinite(x).all() or not np.isfinite(y).all():
        raise ValueError("the sectors must contain finite multipliers")
    error = np.linalg.norm(x[:, None] - y[None, :], axis=2)
    rows, columns = linear_sum_assignment(error)
    return float(np.max(error[rows, columns]))


def check_bloch_demag(artifact: Path) -> dict[str, float]:
    manifest = json.loads((artifact / "manifest.json").read_text(encoding="utf-8"))
    if (manifest["schema_version"], manifest["state"], manifest["source_orbit_kind"],
        manifest["resolved_backend"], manifest["resolved_device"], manifest["resolved_precision"]) != (
        "fullmag.floquet_stability.v1", "completed", "periodic_driven_frc_2b", "fem", "cpu", "double"
    ):
        raise ValueError("expected completed periodic driven FEM CPU FP64 Floquet data")

    records = [
        json.loads(line)
        for line in (artifact / "spectra.jsonl").read_text(encoding="utf-8").splitlines()
    ]
    if (
        len(records) != 4 or manifest["sample_count"] != len(records) or
        len({record["source_point_certificate_sha256"] for record in records}) != 1 or
        len({record["source_phase_samples_sha256"] for record in records}) != 1 or
        any(record["source_mesh_topology_fingerprint_v6"] != manifest["source_mesh_topology_fingerprint_v6"]
            for record in records)
    ):
        raise ValueError("all four signed-Q sectors must share one certified source orbit and mesh")
    by_q = {}
    for record in records:
        q, qy, qz = record["modulation_q_rad_per_m"]
        if qy != 0.0 or qz != 0.0 or not np.isfinite(q) or q in by_q:
            raise ValueError("expected distinct signed x sectors")
        expected_operator = None if q == 0.0 else "source_dirichlet_poisson"
        if record.get("spatial_bloch_demag") != expected_operator:
            raise ValueError("native Floquet data did not attest the requested Bloch demag operator")
        analysis = record["analysis"]
        if (
            not 0 <= analysis["max_backward_error"] <= 1e-8 or
            not 0 <= analysis["spectrum_refinement_relative_error"] <= 1e-5 or
            analysis["goldstone_multiplier_distance"] is not None
        ):
            raise ValueError("the driven Hill calculation is not certified")
        by_q[q] = analysis["multipliers"]

    minus_q, gamma, near_q, plus_q = sorted(by_q)
    if not (gamma == 0.0 and near_q == 1e2 and plus_q == -minus_q and plus_q > 1e6):
        raise ValueError("expected Gamma, the small positive Q, and opposite finite Q sectors")
    conjugate_of_minus = [[real, -imag] for real, imag in by_q[minus_q]]
    conjugacy_error = _multiset_error(by_q[plus_q], conjugate_of_minus)
    gamma_limit_error = _multiset_error(by_q[near_q], by_q[gamma])
    if conjugacy_error > 5e-5 or gamma_limit_error > 5e-5:
        raise ValueError(
            f"unexpected multiplier error: conjugacy={conjugacy_error:.3e}, "
            f"small-Q limit={gamma_limit_error:.3e}"
        )
    return {"conjugacy_error": conjugacy_error, "gamma_limit_error": gamma_limit_error}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifact", type=Path, help="directory containing the Floquet manifest and spectra")
    print(json.dumps(check_bloch_demag(parser.parse_args().artifact), indent=2))
