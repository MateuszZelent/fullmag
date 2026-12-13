"""Measure paired FEM CPU/GPU branches after each passes its own physical gates.

Compare the complete accepted history on identical meshes and parameter grids.
Report absolute and relative differences without turning agreement of two
implementations into an independent certificate of the equations.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path

import numpy as np
from scipy.optimize import linear_sum_assignment

if __package__:
    from ._fem_execution_attestation import (
        require_fem_execution, require_hill_device, require_orbit_point_identity,
    )
    from .check_fem_2a_larmor import _read_phase_fields
else:
    from _fem_execution_attestation import (
        require_fem_execution, require_hill_device, require_orbit_point_identity,
    )
    from check_fem_2a_larmor import _read_phase_fields


def _check(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def _sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _spectrum_error(cpu: np.ndarray, gpu: np.ndarray) -> float:
    """One-to-one comparison of complex multipliers, including repeated values."""
    _check(cpu.shape == gpu.shape and cpu.ndim == 1 and cpu.size > 0, "unequal multiplicity")
    distances = np.abs(cpu[:, None] - gpu[None, :])
    _check(np.isfinite(distances).all(), "non-finite multiplier")
    rows, columns = linear_sum_assignment(distances)
    return float(np.max(distances[rows, columns]))


def _orbit_error(cpu: np.ndarray, gpu: np.ndarray, autonomous: bool) -> tuple[float, float, float]:
    """A single global time shift is available only in the autonomous case."""
    _check(cpu.shape == gpu.shape and cpu.ndim == 3 and cpu.shape[-1] == 3, "different phase grids")
    raw = float(np.max(np.linalg.norm(cpu - gpu, axis=2)))
    if not autonomous:
        return raw, raw, 0.0
    ref = np.fft.fft(cpu, axis=0)
    state = np.fft.fft(gpu, axis=0)
    overlap = np.vdot(state[1], ref[1])
    _check(abs(overlap) > 0 and np.isfinite(overlap), "unresolved first harmonic for phase alignment")
    angle = float(np.angle(overlap))
    rotation = np.exp(1j * angle * np.fft.fftfreq(len(cpu), d=1 / len(cpu)))
    aligned = np.fft.ifft(state * rotation[:, None, None], axis=0).real
    return raw, float(np.max(np.linalg.norm(cpu - aligned, axis=2))), angle


@dataclass
class _Branch:
    store: Path
    run_id: str
    autonomous: bool
    plan: dict
    provenance: dict
    points: list[dict]
    sectors: dict
    mesh_fingerprint: str

    def frames(self, index: int) -> np.ndarray:
        row = self.points[index]
        folder = self.store / "stages" / f"stage_{index:04d}_orbit"
        array = folder / "fields" / "m"
        phases = self.provenance["parameters"]["output_phase_count"]
        require_orbit_point_identity(
            self.store, self.provenance, index, target=self.store.stem, phase_count=phases
        )
        _check(row["field_array"] == array.relative_to(self.store).as_posix(),
               f"wrong orbit layout at point {index}")
        data, raw = _read_phase_fields(array, phases, self.provenance["node_count"])
        _check(_sha(raw) == row["phase_samples_sha256"], f"changed phase samples at point {index}")
        return data


def _open(run: Path, device: str) -> _Branch:
    metadata = json.loads((run / "fullmag-run.json").read_bytes())
    resolved = metadata["resolved"]
    _check(metadata["status"] == "completed" and metadata["exit_code"] == 0
           and resolved["backend"] == "fem" and resolved["device"] == device
           and resolved["precision"] == "double" and resolved["mode"] == "strict"
           and resolved["fallback"] is None, f"not a completed strict FEM {device} session")
    stores = list(run.glob("stages/*/nonlinear*.zarr"))
    _check(len(stores) == 1, "expected one nonlinear source branch")
    store = stores[0]
    autonomous = store.name == "nonlinear_auto_oscillator.zarr"
    _check(autonomous or store.name == "nonlinear_frc.zarr", "expected a driven or autonomous branch")
    filename = "auto_oscillator_manifest.json" if autonomous else "frc_manifest.json"
    manifest_bytes = (store / filename).read_bytes()
    branch = json.loads(manifest_bytes)
    prov = branch["provenance"]
    orbit_engine = ("mfem_cuda_autonomous_orbit_hbm_v1" if autonomous
                    else "mfem_cuda_driven_orbit_hbm_v1")
    require_fem_execution(
        prov, expected_device=device, expected_executor=orbit_engine,
        expected_point_count=branch["point_count"],
        expected_linear_solver="cusolverDnDgetrf_getrs",
        expected_linear_solver_execution="cuda", expected_host_solver_fallback=False,
        # A nonstationary 2C seed can already solve the phase and LLGS equations.
        minimum_linear_solve_count=0 if autonomous else 1,
    )
    _check(branch["state"] == "completed" and branch["points"] == "points.jsonl"
           and prov["resolved_plan_descriptor"] == "resolved_fem_orbit_plan.json", "unsealed branch")
    plan_bytes = (store / "resolved_fem_orbit_plan.json").read_bytes()
    _check(_sha(plan_bytes) == prov["resolved_plan_sha256"], "changed resolved FEM descriptor")
    plan = json.loads(plan_bytes)
    _check(plan.pop("mfem_device_string") == ("cuda" if device == "gpu" else "cpu"),
           "descriptor requests a different MFEM device")
    raw = (store / "points.jsonl").read_bytes().splitlines(keepends=True)
    records = [json.loads(row) for row in raw]
    _check(type(branch["point_count"]) is int and len(records) == branch["point_count"] > 0
           and all(type(row.get("index")) is int and "execution" not in row for row in records)
           and all(r.endswith(b"\n") for r in raw)
           and [r["index"] for r in records] == list(range(len(records))), "incomplete point history")
    directory = run / "artifacts" / "floquet_stability"
    hill = json.loads((directory / "manifest.json").read_bytes())
    _check(hill["state"] == "completed" and hill["source_orbit_stage_id"] == prov["active_stage_id"]
           and hill["source_physics_sha256"] == prov["resolved_physics_sha256"], "wrong Hill source")
    if device == "gpu":
        _check(hill["source_orbit_manifest_sha256"] == _sha(manifest_bytes), "wrong branch hash")
        engines = ({"auto_oscillator": "mfem_cuda_dc_fourier_hill_v1"} if autonomous else {
            "driven_frc": "mfem_cuda_fourier_hill_v1",
            "periodic_driven_frc_2b": "mfem_cuda_periodic_fourier_hill_v1",
        })
        _check(hill["source_orbit_kind"] in engines
               and hill["engine"] == engines[hill["source_orbit_kind"]]
               and hill["requested_device"] == hill["resolved_device"] == "gpu"
               and hill["resolved_backend"] == "fem" and hill["resolved_precision"] == "double",
               "GPU Hill manifest disagrees with the source branch")
    else:
        require_fem_execution(hill)
    sectors = {}
    mesh = None
    for line in (directory / "spectra.jsonl").read_bytes().splitlines():
        row = json.loads(line)
        if device == "gpu":
            require_fem_execution(
                row, expected_device="gpu", expected_executor=hill["engine"],
                expected_linear_solver="cusolverDnXgeev",
                expected_linear_solver_execution="cuda_with_host_workspace",
                expected_host_solver_fallback=False, minimum_linear_solve_count=2,
            )
        require_hill_device(prov, [row], expected_device=device)
        i = row["source_point_index"]
        _check(type(i) is int and 0 <= i < len(records) and
               row["source_point_certificate_sha256"] == _sha(raw[i]) and
               row["source_phase_samples_sha256"] == records[i]["phase_samples_sha256"],
               "wrong Hill source point")
        fingerprint = row["source_mesh_topology_fingerprint_v6"]
        _check(fingerprint and mesh in (None, fingerprint), "inconsistent spectrum mesh")
        mesh = fingerprint
        q = tuple(row["modulation_q_rad_per_m"])
        _check(len(q) == 3 and np.isfinite(q).all() and (i, q) not in sectors, "invalid signed sector")
        pairs = np.asarray(row["analysis"]["multipliers"], dtype=float)
        _check(pairs.ndim == 2 and pairs.shape[1] == 2 and len(pairs) > 0
               and np.isfinite(pairs).all(), "invalid complex multiplier table")
        sectors[i, q] = pairs[:, 0] + 1j*pairs[:, 1]
    _check(bool(sectors), "no Hill spectra")
    return _Branch(store, metadata["run_id"], autonomous, plan, prov, records, sectors, mesh)


def compare_branches(cpu_run: Path, gpu_run: Path) -> dict:
    cpu, gpu = _open(cpu_run, "cpu"), _open(gpu_run, "gpu")
    _check(cpu.autonomous == gpu.autonomous and cpu.run_id != gpu.run_id, "wrong branch pair")
    _check(cpu.mesh_fingerprint == gpu.mesh_fingerprint and cpu.plan["mesh"] == gpu.plan["mesh"],
           "mesh differs, solve a reference on the actual GPU mesh")
    different = [k for k in sorted(cpu.plan.keys() | gpu.plan.keys())
                 if k not in cpu.plan or k not in gpu.plan or cpu.plan[k] != gpu.plan[k]]
    _check(not different, f"resolved FEM descriptors differ in {different}")
    _check(cpu.provenance["parameters"] == gpu.provenance["parameters"], "different orbit parameters")
    _check(len(cpu.points) == len(gpu.points), "different numbers of accepted points")
    _check(cpu.sectors.keys() == gpu.sectors.keys(), "different selected points or signed sectors")
    peak = {}
    for i, (a, b) in enumerate(zip(cpu.points, gpu.points, strict=True)):
        _check(a["point_kind"] == b["point_kind"], "continuation histories differ")
        wa, wb = a["angular_frequency_rad_s"], b["angular_frequency_rad_s"]
        _check(wa > 0 and wb > 0 and np.isfinite([wa, wb]).all(), "invalid frequency")
        raw, aligned, shift = _orbit_error(cpu.frames(i), gpu.frames(i), cpu.autonomous)
        differences = {
            "omega_relative": abs(wa - wb) / wa, "m_l2_raw": raw,
            "m_l2_phase_aligned": aligned, "phase_shift_rad": abs(shift),
            "arclength": abs(a["cumulative_arclength"] - b["cumulative_arclength"]),
        }
        if cpu.autonomous:
            differences["current_a_per_m2"] = abs(a["current_density_a_per_m2"] - b["current_density_a_per_m2"])
        for key, value in differences.items():
            _check(np.isfinite(value), "non-finite branch difference")
            if key not in peak or peak[key]["value"] < value:
                peak[key] = {"value": value, "point": i}
    spectra = []
    for (i, q), a in cpu.sectors.items():
        b = gpu.sectors[i, q]
        spectra.append({
            "index": i, "q_rad_per_m": list(q), "count": len(a),
            "maximum_matched_distance": _spectrum_error(a, b),
            "cpu_radius": float(np.max(np.abs(a))), "gpu_radius": float(np.max(np.abs(b))),
        })
    return {
        "cpu_run_id": cpu.run_id, "gpu_run_id": gpu.run_id, "mesh_fingerprint": cpu.mesh_fingerprint,
        "points": len(cpu.points), "maximum_differences": peak, "spectra": spectra,
        "matched_multipliers": sum(row["count"] for row in spectra),
        "maximum_matched_distance": max(row["maximum_matched_distance"] for row in spectra),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cpu_run", type=Path)
    parser.add_argument("gpu_run", type=Path)
    args = parser.parse_args()
    print(json.dumps(compare_branches(args.cpu_run, args.gpu_run), indent=2, allow_nan=False))
