#!/usr/bin/env python3
"""Check all ten managed RK45 measurements and compare CPU with GPU endpoints."""
from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path

if __package__:
    from .validate_llg_rk45_lane_evidence import EvidenceError, require, validate_measurement
else:
    from validate_llg_rk45_lane_evidence import EvidenceError, require, validate_measurement

LANES = (("fdm", "cpu", "fp64"), ("fdm", "cuda", "fp64"), ("fdm", "cuda", "fp32"),
         ("fem", "cpu", "fp64"), ("fem", "gpu", "fp64"))


def compare(documents: dict) -> list[dict]:
    expected = {(backend, device, precision, policy) for backend, device, precision in LANES
                for policy in ("fixed", "adaptive")}
    require(set(documents) == expected, "all ten distinct RK45 lanes are required")
    for key, document in documents.items():
        validate_measurement(document)
        actual = tuple(document[field] for field in ("backend", "device", "precision", "timestep_policy"))
        require(actual == key, "measurement identity differs from its lane")
    comparisons = []
    for backend, gpu in (("fdm", "cuda"), ("fem", "gpu")):
        for policy in ("fixed", "adaptive"):
            cpu = documents[backend, "cpu", "fp64", policy]["runs"]
            for precision in (("fp64", "fp32") if backend == "fdm" else ("fp64",)):
                device = documents[backend, gpu, precision, policy]["runs"]
                # Compare equal timesteps where available and always compare the
                # finest endpoint, including the distinct FP32 study grid.
                pairs = [(a, b) for a in cpu for b in device
                         if math.isclose(a["dt_s"], b["dt_s"], rel_tol=1e-12)]
                if not any(a is cpu[-1] and b is device[-1] for a, b in pairs):
                    pairs.append((cpu[-1], device[-1]))
                vector_budget = 1e-4 if precision == "fp32" else 4e-8
                energy_budget = 1e-3 if precision == "fp32" else 1e-7
                for a, b in pairs:
                    distance = math.dist(a["m"], b["m"])
                    require(distance <= vector_budget, f"{backend} {policy} CPU/GPU vector mismatch")
                    require(math.isclose(a["external_energy_j"], b["external_energy_j"],
                                         rel_tol=energy_budget),
                            f"{backend} {policy} CPU/GPU Zeeman energy mismatch")
                    comparisons.append({"backend": backend, "precision": precision, "policy": policy,
                                        "cpu_dt_s": a["dt_s"], "gpu_dt_s": b["dt_s"],
                                        "vector_distance": distance})
    return comparisons


def main() -> int:
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("--evidence-dir", type=Path, required=True)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    try:
        documents, hashes = {}, {}
        for backend, device, precision in LANES:
            for policy in ("fixed", "adaptive"):
                name = f"{backend}-{device}-{precision}-{policy}.json"
                data = (args.evidence_dir / name).read_bytes()
                documents[backend, device, precision, policy] = json.loads(data)
                hashes[name] = hashlib.sha256(data).hexdigest()
        result = {"schema_version": "fullmag.llg_rk45_parity.v1", "status": "pass",
                  "measurement_sha256": hashes, "comparisons": compare(documents)}
        text = json.dumps(result, indent=2, allow_nan=False) + "\n"
        if args.output:
            args.output.write_text(text, encoding="utf-8")
        else:
            print(text, end="")
    except (OSError, ValueError, EvidenceError) as error:
        print(f"FAIL: {error}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
