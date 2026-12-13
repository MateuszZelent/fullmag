"""Verify native nonlinear kernel counts against a headless FEM CUPTI capture.

The device counter sees only the nonlinear backend's own launches. CUPTI also
sees CUDA library kernels, staging and library allocations. The memory peak is
the live set of device allocations originating within each capture, excluding
pre-existing allocations, managed memory, pinned host buffers and other jobs.
"""

from __future__ import annotations

import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import re
from typing import Any

if __package__:
    from ._fem_execution_attestation import require_fem_execution
else:
    from _fem_execution_attestation import require_fem_execution


FILE = "nonlinear-cuda-activity"
MAX_BYTES = 256 << 20
MAX_MS = 120_000
ORBIT = "mfem_cuda_conservative_orbit_hbm_v1"
HILL = "mfem_cuda_fourier_hill_v1"
EXPECTED = {
    ORBIT: ("evaluate_batch_kernel", "conservative_residual", "conservative_certificate"),
    HILL: ("evaluate_jvp_batch_kernel", "tangent_connection_kernel",
           "assemble_generator_chunk_kernel", "build_hill_matrix_kernel", "eigen_metrics_kernel"),
}
STATS = ("dropped_records", "buffer_starvations", "unknown_records", "truncated_names",
         "incomplete_records", "api_errors", "io_errors", "limit_flags")
TIMERS = ("preparation_seconds", "assembly_seconds", "iteration_seconds",
          "linear_solve_seconds", "total_seconds")


def _check(ok: bool, message: str) -> None:
    if not ok:
        raise ValueError(message)


def _uint(value: Any, label: str) -> int:
    _check(type(value) is int and value >= 0, f"invalid {label}")
    return value


def _document(path: Path) -> dict:
    _check(path.is_file() and not path.is_symlink(), f"missing or redirected {path.name}")
    doc = json.loads(path.read_bytes())
    _check(isinstance(doc, dict), f"invalid document {path.name}")
    return doc


def _live_device_bytes(events: list[tuple[int, int, str, int, int]]) -> dict[str, int]:
    live: dict[tuple[int, int], int] = {}
    total = peak = unmatched = 0
    # Activity buffers need not arrive in timestamp order. Stable sort preserves
    # the collector order of tied timestamps for a single address.
    for _, context, action, address, amount in sorted(events, key=lambda x: x[0]):
        key = (context, address)
        if action == "allocation":
            _check(key not in live, "duplicate live CUDA allocation")
            live[key] = amount
            total += amount
            peak = max(peak, total)
        elif action == "release":
            previous = live.pop(key, None)
            if previous is None:
                unmatched += 1  # May have been allocated before this capture.
                continue
            _check(amount in (0, previous), "CUDA release size disagrees with allocation")
            total -= previous
        else:
            raise ValueError("unclassified CUDA memory action")
    return {"peak_new_device_bytes": peak, "live_new_device_bytes_at_end": total,
            "releases_without_observed_allocation": unmatched}


def _scan(path: Path, receipt: dict, device: int) -> dict:
    end = receipt["end"]
    stats = end["stats"]
    _check(_uint(end["status_code"], "CUPTI status") == 0 and stats["schema_version"] == 1,
           "native CUDA capture failed")
    for field in STATS:
        _check(_uint(stats[field], field) == 0, f"incomplete CUDA activity capture ({field})")
    _check(0 < _uint(stats["start_timestamp_ns"], "start") < _uint(stats["end_timestamp_ns"], "end"),
           "invalid capture interval")
    _check(path.is_file() and not path.is_symlink(), "missing or redirected CUDA activity stream")
    size = path.stat().st_size
    _check(0 < size == receipt["activity_bytes"] == stats["bytes_written"] <= MAX_BYTES,
           "incorrect CUDA activity size")
    digest = hashlib.sha256()
    kernels: Counter[str] = Counter()
    copies: Counter[str] = Counter()
    duration: Counter[str] = Counter()
    allocations = []
    observed = 0
    with path.open("rb") as stream:
        raw = stream.readline(16385)
        digest.update(raw)
        header = json.loads(raw)
        _check(header["type"] == "header" and header["schema"] == "worker_cuda_trace.v1"
               and header["cupti_api_version"] == stats["cupti_version"]
               and header["timestamp_domain"] == "cupti_activity_ns"
               and header["max_bytes"] == receipt["max_bytes"] == MAX_BYTES
               and header["max_duration_ms"] == receipt["max_duration_ms"] == MAX_MS,
               "inconsistent CUPTI header or capture budget")
        while raw := stream.readline(16385):
            _check(len(raw) <= 16384 and raw.endswith(b"\n"), "broken CUDA activity record")
            digest.update(raw)
            event = json.loads(raw)
            observed += 1
            kind, name = event["kind"], event["name"]
            _check(event["type"] == "activity" and kind in header["activity_kinds"]
                   and event["timestamp_domain"] == header["timestamp_domain"]
                   and event["name_truncated"] is False, "invalid CUDA activity")
            if kind not in {"kernel", "memcpy", "memory"}:
                continue
            if kind == "memory":
                space = event["memory_space"]
                _check(space in ("device", "host", "managed"), "unclassified CUDA allocation")
                if space != "device":
                    continue
            _check(_uint(event["device_id"], "CUDA ordinal") == device, "different device in CUPTI")
            start = _uint(event["start_ns"], "start time")
            stop = _uint(event["end_ns"], "end time")
            _check(event["timestamps_valid"] is True and 0 < start <= stop
                   and stop - start == event["duration_ns"], "invalid CUDA timestamps")
            if kind == "kernel":
                kernels[name] += 1
                duration["kernel"] += stop - start
            elif kind == "memcpy":
                _check(not name.startswith("unknown"), "unclassified CUDA transfer")
                copies[name] += _uint(event["bytes"], "transfer bytes")
                duration[name] += stop - start
            else:
                allocations.append((start, _uint(event["context_id"], "CUDA context"), name,
                                    _uint(event["address"], "allocation address"),
                                    _uint(event["bytes"], "allocation bytes")))
    _check(digest.hexdigest() == receipt["activity_sha256"], "CUDA activity SHA-256 mismatch")
    _check(observed == stats["records_written"], "CUDA activity record count mismatch")
    own = {k: v for k, v in kernels.items()
           if "7fullmag3fem9nonlinear3gpu" in k or "fullmag::fem::nonlinear::gpu::" in k}
    return {
        "activity_sha256": digest.hexdigest(),
        "cupti_version": stats["cupti_version"], "records": observed,
        "transfers_bytes": dict(copies), "summed_duration_ns": dict(duration),
        "kernels": sum(kernels.values()), "native_kernels": sum(own.values()),
        "native_names": own,
        **_live_device_bytes(allocations),
    }


def check_stage(directory: Path, run_id: str, stage_index: int, payloads: list[dict]) -> dict:
    """Compare one CUPTI stage with the ABI receipts for its individual solves."""
    trace = _document(directory / f"{FILE}.json")
    _check(trace["schema"] == "fullmag.headless.nonlinear_cuda_activity.v1"
           and trace["run_id"] == run_id and trace["stage_id"] == f"stage-{stage_index:03d}"
           and trace["activity_filename"] == f"{FILE}.ndjson", "wrong CUDA stage or run identity")
    _check(bool(payloads), "no native receipts in the selected stage")
    for payload in payloads:
        require_fem_execution(payload, expected_device="gpu", expected_host_solver_fallback=False)
    calls = [p["execution"] for p in payloads]
    resolved = calls[0]["resolved_execution"]
    _check(all(c["resolved_execution"] == resolved for c in calls), "inconsistent native call identities")
    executor = resolved["executor"]
    _check(executor in EXPECTED, "unknown nonlinear CUDA executor")
    report = _scan(directory / f"{FILE}.ndjson", trace, resolved["device_ordinal"])
    names = report.pop("native_names")
    receipts = [c["receipt"] for c in calls]
    totals = {key: sum(r[key] for r in receipts)
              for key in ("kernel_count", "h2d_bytes", "d2h_bytes", "linear_solve_count", *TIMERS)}
    _check(totals["kernel_count"] == report["native_kernels"],
           "CUPTI nonlinear kernel count disagrees with the device counter")
    required = list(EXPECTED[executor])
    if executor == ORBIT and totals["linear_solve_count"]:
        required.extend(("evaluate_jvp_batch_kernel", "project_jacobian"))
    for symbol in required:
        _check(any(symbol in key for key in names), f"missing native kernel {symbol}")
    for short, name in (("h2d_bytes", "host_to_device"), ("d2h_bytes", "device_to_host")):
        _check(report["transfers_bytes"].get(name, 0) >= totals[short] > 0,
               f"CUPTI accounts for fewer {short} than the solver")
    peak = max(r["peak_workspace_bytes"] for r in receipts)
    _check(report["peak_new_device_bytes"] >= peak > 0, "CUPTI memory below solver workspace")
    return {**report, "stage_id": trace["stage_id"], "resolved_execution": resolved,
            "solves": len(calls), "native": {**totals, "peak_workspace_bytes": peak}}


def check_run(root: Path) -> dict:
    root = root.resolve(strict=True)
    metadata = _document(root / "fullmag-run.json")
    cli = _document(root.with_suffix(".cli.json"))
    script_hash = hashlib.sha256(root.with_suffix(".py").read_bytes()).hexdigest()
    _check(metadata["status"] == "completed" and cli["exit_code"] == metadata["exit_code"] == 0
           and cli["mode"] == "exec" and cli["np"] == 1 and cli["nonlinear_cuda_trace"] is True,
           "expected a completed, profiled single-rank CLI session")
    _check(metadata["source"]["sha256"] == script_hash == cli["script_sha256"] == cli["script_sha256_after"]
           and metadata["source"]["path"] == cli["container_script"], "inconsistent CLI script snapshot")
    _check(re.fullmatch(r"[a-f0-9]{64}", cli["backend_container_id"]) is not None
           and re.fullmatch(r"[a-f0-9]{64}", cli["config_sha256"]) is not None
           and re.fullmatch(r"[a-f0-9]{32}", cli["attempt"]) is not None, "invalid Compose pins")
    resolved = metadata["resolved"]
    for lane in (resolved, resolved["requested_effective"]):
        _check(all(lane[key] == expected for key, expected in
                   (("backend", "fem"), ("device", "gpu"), ("mode", "strict"), ("precision", "double"))),
               "expected a strict FEM GPU FP64 session")
    _check(resolved["fallback"] is None, "session reports fallback")
    reports = []
    for index, stage in enumerate(metadata["stages"]):
        name = stage["id"]
        _check(re.fullmatch(r"[a-z0-9_]+", name) is not None, "invalid CLI stage")
        directory = root / "artifacts" if name == "final" else root / "stages" / name
        spectra = directory / "floquet_stability" / "spectra.jsonl"
        if spectra.exists():
            with spectra.open("rb") as stream:
                payloads = [json.loads(row) for row in stream]
        elif stage["kind"] == "flat_nonlinear_dispersion":
            manifest = directory / "nonlinear_orbit.zarr" / "stages" / "stage_0000_orbit" / "manifest.json"
            payloads = [_document(manifest)["provenance"]]
        else:
            _check(not (directory / f"{FILE}.json").exists(), "unexpected CUDA activity stage")
            continue
        reports.append(check_stage(directory, metadata["run_id"], index, payloads))
    _check(len(reports) >= 2 and reports[0]["resolved_execution"]["executor"] == ORBIT
           and all(r["resolved_execution"]["executor"] == HILL for r in reports[1:]),
           "both nonlinear orbit and Hill coverage are required")
    for field in ("device_ordinal", "device_uuid", "compute_capability"):
        _check(all(r["resolved_execution"][field] == reports[0]["resolved_execution"][field]
                   for r in reports), f"CUDA {field} changed across stages")
    return {"run_id": metadata["run_id"], "script_sha256": script_hash, "attempt": cli["attempt"],
            "config_sha256": cli["config_sha256"], "backend_container_id": cli["backend_container_id"],
            "cli_seconds": cli["cli_seconds"], "stages": reports}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path, help="Single-rank CLI Zarr with sibling .py and .cli.json")
    print(json.dumps(check_run(parser.parse_args().run), indent=2, allow_nan=False))
