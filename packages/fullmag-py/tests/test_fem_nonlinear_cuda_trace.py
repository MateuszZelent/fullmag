from __future__ import annotations

import hashlib
import json

import pytest

from examples.validation.check_fem_nonlinear_cuda_trace import (
    EXPECTED, FILE, HILL, MAX_BYTES, MAX_MS, ORBIT, STATS,
    _live_device_bytes, check_run,
)


def _write(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value) + "\n")


def _stage(directory, index, executor, *, symbols=None):
    names = list(EXPECTED[executor]) if symbols is None else symbols
    header = dict(type="header", schema="worker_cuda_trace.v1", cupti_api_version=28,
                  max_bytes=MAX_BYTES, max_duration_ms=MAX_MS,
                  activity_kinds=["kernel", "memory", "memcpy"], timestamp_domain="cupti_activity_ns")
    events = []

    def add(kind, name, **details):
        start = 10 + len(events) * 2
        events.append(dict(type="activity", kind=kind, name=name, name_truncated=False,
                           device_id=0, context_id=1, start_ns=start, end_ns=start + 1,
                           duration_ns=1, timestamps_valid=True, timestamp_domain="cupti_activity_ns",
                           **details))

    add("memory", "allocation", address=123, bytes=100, memory_space="device")
    add("memory", "allocation", address=234, bytes=1080, memory_space="host")
    add("memcpy", "host_to_device", bytes=64)
    for symbol in names:
        add("kernel", f"_ZN7fullmag3fem9nonlinear3gpu{len(symbol)}{symbol}Ev")
    add("kernel", "library_function")
    add("memcpy", "device_to_host", bytes=32)
    add("memory", "release", address=123, bytes=100, memory_space="device")
    raw = b"".join(json.dumps(row).encode() + b"\n" for row in [header, *events])
    stats = dict.fromkeys(STATS, 0)
    stats.update(schema_version=1, cupti_version=28, records_written=len(events),
                 bytes_written=len(raw), start_timestamp_ns=1, end_timestamp_ns=12345)
    _write(directory / f"{FILE}.json",
           dict(schema="fullmag.headless.nonlinear_cuda_activity.v1", run_id="run1",
                stage_id=f"stage-{index:03d}", activity_filename=f"{FILE}.ndjson",
                activity_bytes=len(raw), max_bytes=MAX_BYTES, max_duration_ms=MAX_MS,
                activity_sha256=hashlib.sha256(raw).hexdigest(), end=dict(status_code=0, stats=stats)))
    (directory / f"{FILE}.ndjson").write_bytes(raw)
    lane = dict(device="gpu", precision="double", mode="strict")
    identity = dict(device_ordinal=0, device_uuid="10" * 16)
    return dict(execution=dict(
        requested_execution=lane,
        resolved_execution=dict(**lane, **identity, backend="fem", compute_capability=[7, 5],
                                fallback=None, host_solver_fallback=False, executor=executor,
                                linear_solver="solver", linear_solver_execution="cuda"),
        receipt=dict(**identity, precision="double", compute_major=7, compute_minor=5, fallback_count=0,
                     kernel_count=len(names), linear_solve_count=0 if executor == ORBIT else 2,
                     h2d_bytes=36, d2h_bytes=16, peak_workspace_bytes=80, preparation_seconds=0.1,
                     assembly_seconds=0.2, linear_solve_seconds=0.1, iteration_seconds=0.2, total_seconds=0.7),
    ))


def _case(tmp_path, *, hill_symbols=None):
    root = tmp_path / "example.zarr"
    source = b"# input\n"
    root.with_suffix(".py").write_bytes(source)
    digest = hashlib.sha256(source).hexdigest()
    path = "/opt/fullmag/source/example.py"
    _write(root.with_suffix(".cli.json"),
           dict(backend_container_id="1" * 64, config_sha256="b" * 64, attempt="2" * 32,
                script_sha256=digest, script_sha256_after=digest, container_script=path, cli_seconds=4.0,
                mode="exec", exit_code=0, np=1, nonlinear_cuda_trace=True))
    lane = dict(backend="fem", device="gpu", mode="strict", precision="double")
    _write(root / "fullmag-run.json",
           dict(status="completed", exit_code=0, run_id="run1", source=dict(path=path, sha256=digest),
                resolved=dict(**lane, requested_effective=lane, fallback=None),
                stages=[dict(id="stage_00", kind="flat_nonlinear_dispersion"), dict(id="final", kind=None)]))
    first = root / "stages" / "stage_00"
    _write(first / "nonlinear_orbit.zarr" / "stages" / "stage_0000_orbit" / "manifest.json",
           dict(provenance=_stage(first, 0, ORBIT)))
    final = root / "artifacts"
    _write(final / "floquet_stability" / "spectra.jsonl", _stage(final, 1, HILL, symbols=hill_symbols))
    return root


def test_trace_counts_library_activity_separately_and_excludes_pinned_host_memory(tmp_path):
    result = check_run(_case(tmp_path))
    assert len(result["stages"]) == 2
    for stage in result["stages"]:
        assert stage["kernels"] == stage["native_kernels"] + 1
        assert stage["peak_new_device_bytes"] == 100
        assert stage["live_new_device_bytes_at_end"] == 0
        assert stage["transfers_bytes"] == {"host_to_device": 64, "device_to_host": 32}


def test_memory_high_water_handles_reuse_and_out_of_order_records():
    result = _live_device_bytes([(4, 1, "allocation", 40, 100), (1, 1, "release", 5, 32),
                                 (3, 1, "release", 40, 300), (2, 1, "allocation", 40, 300)])
    assert result == {"peak_new_device_bytes": 300, "live_new_device_bytes_at_end": 100,
                      "releases_without_observed_allocation": 1}


@pytest.mark.parametrize("field", [*STATS, "records_written"])
def test_trace_rejects_loss_or_truncation(tmp_path, field):
    path = _case(tmp_path) / "artifacts" / f"{FILE}.json"
    record = json.loads(path.read_bytes())
    record["end"]["stats"][field] += 1
    _write(path, record)
    with pytest.raises(ValueError, match="capture|count"):
        check_run(tmp_path / "example.zarr")


@pytest.mark.parametrize(("field", "value", "error"), [
    ("activity_sha256", "0" * 64, "SHA-256"), ("stage_id", "stage-000", "identity"),
    ("run_id", "different", "identity"), ("activity_filename", "../escape", "identity"),
])
def test_trace_rejects_unrelated_or_corrupt_stage(tmp_path, field, value, error):
    root = _case(tmp_path)
    path = root / "artifacts" / f"{FILE}.json"
    record = json.loads(path.read_bytes())
    record[field] = value
    _write(path, record)
    with pytest.raises(ValueError, match=error):
        check_run(root)


@pytest.mark.parametrize("field", ["kernel_count", "h2d_bytes", "d2h_bytes", "peak_workspace_bytes"])
def test_receipt_must_be_accounted_for_by_hardware_trace(tmp_path, field):
    root = _case(tmp_path)
    path = root / "artifacts" / "floquet_stability" / "spectra.jsonl"
    record = json.loads(path.read_bytes())
    record["execution"]["receipt"][field] = 1234567
    _write(path, record)
    with pytest.raises(ValueError, match="CUPTI"):
        check_run(root)


def test_trace_needs_the_actual_hill_operator_kernel(tmp_path):
    with pytest.raises(ValueError, match="missing native kernel"):
        check_run(_case(tmp_path, hill_symbols=["evaluate_jvp_batch_kernel", "tangent_connection_kernel"]))


def test_changed_script_rejected(tmp_path):
    root = _case(tmp_path)
    root.with_suffix(".py").write_bytes(b"# other\n")
    with pytest.raises(ValueError, match="snapshot"):
        check_run(root)
