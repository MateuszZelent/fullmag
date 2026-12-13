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
MAX_BYTES = 512 << 20
LEGACY_MAX_BYTES = 256 << 20
MAX_MS = 120_000
ORBIT = "mfem_cuda_conservative_orbit_hbm_v1"
HILL = "mfem_cuda_fourier_hill_v1"
DRIVEN = "mfem_cuda_driven_orbit_hbm_v1"
PERIODIC = "mfem_cuda_periodic_fourier_hill_v1"
AUTONOMOUS = "mfem_cuda_autonomous_orbit_hbm_v1"
DC_HILL = "mfem_cuda_dc_fourier_hill_v1"
EXPECTED = {
    AUTONOMOUS: ("evaluate_batch_kernel", "autonomous_residual", "autonomous_phase",
                 "autonomous_measure", "autonomous_certificate", "harmonic_power"),
    DC_HILL: ("evaluate_jvp_batch_kernel", "tangent_connection_kernel", "assemble_generator_chunk_kernel",
              "build_hill_matrix_kernel", "eigen_metrics_kernel", "phase_vector_kernel",
              "phase_residual_kernel"),
    DRIVEN: ("evaluate_batch_kernel", "driven_residual", "driven_certificate"),
    PERIODIC: ("periodic_cell_tangent_directions_kernel", "assemble_periodic_cell_generator_chunk_kernel",
               "apply_periodic_cell_tangent_connection_kernel", "add_rf_kernel",
               "build_periodic_cell_hill_matrix_kernel", "eigen_metrics_kernel"),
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
               and header["max_bytes"] == receipt["max_bytes"] == (
                   MAX_BYTES if receipt["limits_apply_to"] == "device_activity" else LEGACY_MAX_BYTES)
               and header["max_duration_ms"] == receipt["max_duration_ms"] == MAX_MS,
               "inconsistent CUPTI header or capture budget")
        kinds = set(header["activity_kinds"])
        _check(receipt["limits_apply_to"] in {"device_activity", "ndjson_sample"}
               and {"kernel", "memory", "memcpy"}.issubset(kinds)
               and (receipt["limits_apply_to"] != "device_activity" or
                    kinds == {"kernel", "memcpy", "memset", "memory"}),
               "invalid CUDA activity coverage")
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


def _kernel_count(names: dict[str, int], symbol: str) -> int:
    """Match the whole CUDA function name, including in an Itanium ABI symbol."""
    # A namespace hash can end with digits immediately before the length.
    # A search for a bare substring would also count form_isolated_phase_residual_kernel
    # as a launch of the independent phase_residual_kernel.
    encoded = re.compile(rf"{len(symbol)}{re.escape(symbol)}[EI]")
    plain = re.compile(rf"::{re.escape(symbol)}(?=$|[<(])")
    return sum(count for key, count in names.items()
               if (encoded.search(key) if key.startswith("_Z") else plain.search(key)))


def check_stage(directory: Path, run_id: str, stage_index: int, payloads: list[dict],
                *, palc: bool = False, driven_hill: bool = False,
                point_count: int | None = None) -> dict:
    """Compare one CUPTI stage with the ABI receipts for its individual solves."""
    trace = _document(directory / f"{FILE}.json")
    _check(trace["schema"] == "fullmag.headless.nonlinear_cuda_activity.v1"
           and trace["run_id"] == run_id and trace["stage_id"] == f"stage-{stage_index:03d}"
           and trace["activity_filename"] == f"{FILE}.ndjson", "wrong CUDA stage or run identity")
    _check(bool(payloads), "no native receipts in the selected stage")
    _check(all(isinstance(p.get("execution"), dict) and
               isinstance(p["execution"].get("resolved_execution"), dict) for p in payloads),
           "missing native execution")
    calls = [p["execution"] for p in payloads]
    # The direct Poisson factorization and its maximum residual can
    # differ between Gamma and signed Q. Keep them per call.
    identities = [{k: v for k, v in call["resolved_execution"].items() if not k.startswith("poisson_")}
                  for call in calls]
    resolved = identities[0]
    _check(all(identity == resolved for identity in identities), "inconsistent native call identities")
    poisson = [{k: v for k, v in call["resolved_execution"].items() if k.startswith("poisson_")}
               for call in calls]
    executor = resolved["executor"]
    _check(executor in EXPECTED, "unknown nonlinear CUDA executor")
    is_hill = executor in {HILL, PERIODIC, DC_HILL}
    for payload in payloads:
        require_fem_execution(
            payload, expected_device="gpu", expected_host_solver_fallback=False,
            expected_linear_solver="cusolverDnXgeev" if is_hill else "cusolverDnDgetrf_getrs",
            expected_linear_solver_execution="cuda_with_host_workspace" if is_hill else "cuda",
            minimum_linear_solve_count=2 if is_hill else 0, expected_point_count=point_count,
        )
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
    if executor == DRIVEN:
        _check(totals["linear_solve_count"] > 0, "driven branch has no Newton solves")
        required.extend(("driven_jacobian", "project_jacobian"))
    if executor == AUTONOMOUS:
        poisson_solves = sum(row.get("poisson_rhs_count", 0) for row in poisson)
        _check(totals["linear_solve_count"] >= poisson_solves, "missing Poisson solves")
        if totals["linear_solve_count"] > poisson_solves:
            required.extend(("autonomous_jacobian", "evaluate_jvp_batch_kernel", "project_jacobian"))
        if palc:
            required.extend(("anchor_correlations", "rotate_anchor", "anchor_distance"))
    if executor == DC_HILL:
        _check(not _kernel_count(names, "add_rf_kernel"), "unexpected RF pump in DC Hill")
        # A non-roundoff neutral vector requires an unmodified eigenproblem.
        # Both routes must evaluate the physical tangent at K and K+1.
        for symbol in ("phase_vector_kernel", "phase_residual_kernel"):
            _check(_kernel_count(names, symbol) == 2 * len(calls),
                   f"missing K or K+1 neutral direction kernel {symbol}")
        isolated = _kernel_count(names, "isolate_phase_block_kernel")
        _check(isolated <= 2 * len(calls)
               and isolated == _kernel_count(names, "phase_eigenvector_kernel")
               == _kernel_count(names, "form_isolated_phase_residual_kernel"),
               "incomplete phase isolation or missing original-matrix residual")
        projected = _kernel_count(names, "phase_projection_residual_kernel")
        _check(isolated + projected == 2 * len(calls),
               "missing or extra physical phase projection in K or K+1")
    if palc:
        required.extend(("secant_predictor", "arclength_plane"))
    if driven_hill:
        required.append("add_rf_kernel")
        _check(not any(_kernel_count(names, s) for s in (
            "phase_vector_kernel", "phase_residual_kernel", "isolate_phase_block_kernel",
            "phase_eigenvector_kernel", "phase_projection_residual_kernel",
            "form_isolated_phase_residual_kernel",
        )), "driven Hill execution attempted phase isolation")
    real, complex_ = "cusolverDnDgetrf_getrs", "cusolverDnZgetrf_getrs"
    for row in poisson:
        _check(row.get("poisson_solver") in (None, real, [real, complex_]),
               "invalid Poisson solver mask for this orbit")
    for solver, symbol in ((real, "residual_real_kernel"), (complex_, "residual_complex_kernel")):
        claimed = sum(row.get("poisson_solver") in (solver, [real, complex_]) for row in poisson)
        seen = _kernel_count(names, symbol)
        _check(seen >= claimed and bool(seen) == bool(claimed),
               f"Poisson solver activity mismatch for {symbol}")
    for symbol in required:
        _check(_kernel_count(names, symbol) >= len(calls),
               f"missing native kernel {symbol}")
    for short, name in (("h2d_bytes", "host_to_device"), ("d2h_bytes", "device_to_host")):
        _check(report["transfers_bytes"].get(name, 0) >= totals[short] > 0,
               f"CUPTI accounts for fewer {short} than the solver")
    peak = max(r["peak_workspace_bytes"] for r in receipts)
    _check(report["peak_new_device_bytes"] >= peak > 0, "CUPTI memory below solver workspace")
    return {**report, "stage_id": trace["stage_id"], "resolved_execution": resolved,
            "solves": len(calls), "poisson": poisson if any(poisson) else [],
            "native": {**totals, "peak_workspace_bytes": peak}}


def _check_runtime(cli: dict, metadata: dict) -> None:
    if not {"runtime", "runtime_verified_after", "runtime_error"}.intersection(cli):
        # Legacy traces only store the original DEV activation. They require
        # a separately retained package proof to identify the build.
        return
    runtime = cli.get("runtime")
    _check(isinstance(runtime, dict) and cli.get("runtime_verified_after") is True
           and "runtime_error" not in cli, "unverified CLI runtime")
    phase = runtime.get("phase")
    attempt = runtime.get("attempt")
    _check(phase in ("development", "resume", "iteration")
           and isinstance(attempt, str) and re.fullmatch(r"[a-f0-9]{32}", attempt) is not None
           and (phase == "development") == (attempt == cli["attempt"]),
           "inconsistent CLI runtime attempt")
    for field in ("cli_sha256", "fem_sha256", "backend_build_receipt_sha256", "source_snapshot_sha256"):
        digest = runtime.get(field)
        _check(isinstance(digest, str) and re.fullmatch(r"[a-f0-9]{64}", digest) is not None,
               f"invalid runtime {field}")
    commit = runtime.get("source_commit")
    version = metadata.get("fullmag_version")
    stamp = re.search(r"\.g([a-f0-9]{12})(?:\.dirty\.s([a-f0-9]{12}))?\+\d+$", version) if isinstance(version, str) else None
    _check(isinstance(commit, str) and re.fullmatch(r"[a-f0-9]{40}", commit) is not None
           and stamp is not None and stamp[1] == commit[:12]
           and (stamp[2] is None or stamp[2] == runtime["source_snapshot_sha256"][:12]),
           "CLI runtime does not match the recorded Fullmag version")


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
    _check_runtime(cli, metadata)
    resolved = metadata["resolved"]
    for lane in (resolved, resolved["requested_effective"]):
        _check(all(lane[key] == expected for key, expected in
                   (("backend", "fem"), ("device", "gpu"), ("mode", "strict"), ("precision", "double"))),
               "expected a strict FEM GPU FP64 session")
    _check(resolved["fallback"] is None, "session reports fallback")
    reports = []
    source = None
    manifests = {
        "flat_nonlinear_auto_oscillator": (
            AUTONOMOUS, "nonlinear_auto_oscillator.zarr/auto_oscillator_manifest.json"
        ),
        "flat_nonlinear_dispersion": (ORBIT, "nonlinear_orbit.zarr/stages/stage_0000_orbit/manifest.json"),
        "flat_nonlinear_frequency_response": (DRIVEN, "nonlinear_frc.zarr/frc_manifest.json"),
    }
    for index, stage in enumerate(metadata["stages"]):
        name = stage["id"]
        _check(re.fullmatch(r"[a-z0-9_]+", name) is not None, "invalid CLI stage")
        directory = root / "artifacts" if name == "final" else root / "stages" / name
        spectra = directory / "floquet_stability" / "spectra.jsonl"
        has_palc = False
        point_count = None
        if spectra.exists():
            _check(source is not None and spectra.is_file() and not spectra.is_symlink(),
                   "Hill stage lacks a prior source orbit")
            hill = _document(spectra.with_name("manifest.json"))
            _check(hill["state"] == "completed" and hill["stage_id"] == f"stage-{index:03d}" and
                   hill["source_orbit_manifest_sha256"] == source["hash"] and
                   hill["source_physics_sha256"] == source["physics"] and
                   hill["source_orbit_stage_id"] == source["id"], "wrong Hill source identity")
            with spectra.open("rb") as stream:
                payloads = [json.loads(row) for row in stream]
            allowed = {DRIVEN: {HILL, PERIODIC}, AUTONOMOUS: {DC_HILL}, ORBIT: {HILL}}[source["executor"]]
        elif stage["kind"] in manifests:
            _check(source is None, "ambiguous orbit stage")
            executor, suffix = manifests[stage["kind"]]
            manifest = directory / suffix
            document = _document(manifest)
            provenance = document["provenance"]
            if executor in {DRIVEN, AUTONOMOUS}:
                points = manifest.with_name("points.jsonl")
                _check(document["state"] == "completed" and document["points"] == points.name and
                       points.is_file() and not points.is_symlink(), "invalid orbit branch layout")
                with points.open("rb") as stream:
                    indices = [json.loads(row)["index"] for row in stream]
                valid_count = len(indices) >= 2 if executor == DRIVEN else len(indices) == 1 or len(indices) > 2
                _check(_uint(document["point_count"], "orbit point count") == len(indices)
                       and valid_count and indices == list(range(len(indices))), "incomplete orbit branch")
                point_count = len(indices)
                has_palc = point_count > 2
            source = {"executor": executor, "hash": hashlib.sha256(manifest.read_bytes()).hexdigest(),
                      "physics": provenance["resolved_physics_sha256"], "id": provenance["active_stage_id"]}
            _check(re.fullmatch(r"[0-9a-f]{64}", source["physics"]) is not None and source["id"],
                   "invalid orbit physics identity")
            payloads = [provenance]
            allowed = {executor}
        else:
            _check(not (directory / f"{FILE}.json").exists(), "unexpected CUDA activity stage")
            continue
        report = check_stage(directory, metadata["run_id"], index, payloads, palc=has_palc, point_count=point_count,
                             driven_hill=spectra.exists() and source["executor"] == DRIVEN)
        _check(report["resolved_execution"]["executor"] in allowed, "wrong executor for nonlinear stage")
        reports.append(report)
    _check(len(reports) >= 2 and source is not None, "both nonlinear orbit and Hill coverage are required")
    for field in ("device_ordinal", "device_uuid", "compute_capability"):
        _check(all(r["resolved_execution"][field] == reports[0]["resolved_execution"][field]
                   for r in reports), f"CUDA {field} changed across stages")
    return {"run_id": metadata["run_id"], "script_sha256": script_hash, "attempt": cli["attempt"],
            "config_sha256": cli["config_sha256"], "backend_container_id": cli["backend_container_id"],
            "runtime": cli.get("runtime"), "cli_seconds": cli["cli_seconds"], "stages": reports}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path, help="Single-rank CLI Zarr with sibling .py and .cli.json")
    print(json.dumps(check_run(parser.parse_args().run), indent=2, allow_nan=False))
