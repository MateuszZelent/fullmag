from __future__ import annotations

import hashlib
import json

import pytest

from examples.validation.check_fem_nonlinear_cuda_trace import (
    AUTONOMOUS, DC_HILL, DRIVEN, EXPECTED, FILE, HILL, MAX_BYTES, MAX_MS, ORBIT, PERIODIC, STATS,
    _live_device_bytes, check_run,
)


def _write(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value) + "\n")


def _stage(directory, index, executor, *, symbols=None):
    names = list(EXPECTED[executor]) if symbols is None else symbols
    if executor == DC_HILL:
        names = [name for name in names for _ in
                 range(2 if name in {"phase_vector_kernel", "phase_residual_kernel"} else 1)]
    header = dict(type="header", schema="worker_cuda_trace.v1", cupti_api_version=28,
                  max_bytes=MAX_BYTES, max_duration_ms=MAX_MS,
                  activity_kinds=["kernel", "memory", "memcpy", "memset"], timestamp_domain="cupti_activity_ns")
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
                activity_bytes=len(raw), limits_apply_to="device_activity", max_bytes=MAX_BYTES, max_duration_ms=MAX_MS,
                activity_sha256=hashlib.sha256(raw).hexdigest(), end=dict(status_code=0, stats=stats)))
    (directory / f"{FILE}.ndjson").write_bytes(raw)
    lane = dict(device="gpu", precision="double", mode="strict")
    identity = dict(device_ordinal=0, device_uuid="10" * 16)
    hill = executor in {HILL, PERIODIC, DC_HILL}
    return dict(execution=dict(
        requested_execution=lane,
        resolved_execution=dict(**lane, **identity, backend="fem", compute_capability=[7, 5],
                                fallback=None, host_solver_fallback=False, executor=executor,
                                linear_solver="cusolverDnXgeev" if hill else "cusolverDnDgetrf_getrs",
                                linear_solver_execution="cuda_with_host_workspace" if hill else "cuda"),
        receipt=dict(**identity, precision="double", compute_major=7, compute_minor=5, fallback_count=0,
                     kernel_count=len(names), linear_solve_count=0 if executor == ORBIT else 2,
                     h2d_bytes=36, d2h_bytes=16, peak_workspace_bytes=80, preparation_seconds=0.1,
                     assembly_seconds=0.2, linear_solve_seconds=0.1, iteration_seconds=0.2, total_seconds=0.7),
    ))


def _case(tmp_path, *, hill_symbols=None, driven=False, autonomous=False, omit=None):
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
    kind = "flat_nonlinear_frequency_response" if driven else "flat_nonlinear_dispersion"
    if autonomous:
        kind = "flat_nonlinear_auto_oscillator"
    _write(root / "fullmag-run.json",
           dict(status="completed", exit_code=0, run_id="run1", source=dict(path=path, sha256=digest),
                resolved=dict(**lane, requested_effective=lane, fallback=None),
                stages=[dict(id="stage_00", kind=kind), dict(id="final", kind=None)]))
    first = root / "stages" / "stage_00"
    if driven or autonomous:
        if autonomous:
            source_manifest = first / "nonlinear_auto_oscillator.zarr" / "auto_oscillator_manifest.json"
            symbols = [*EXPECTED[AUTONOMOUS], "autonomous_jacobian", "evaluate_jvp_batch_kernel",
                       "anchor_correlations", "rotate_anchor", "anchor_distance"]
        else:
            source_manifest = first / "nonlinear_frc.zarr" / "frc_manifest.json"
            symbols = [*EXPECTED[DRIVEN], "driven_jacobian"]
        symbols.extend(("project_jacobian", "secant_predictor", "arclength_plane"))
        if omit:
            symbols.remove(omit)
        source_manifest.parent.mkdir(parents=True, exist_ok=True)
        source_manifest.with_name("points.jsonl").write_text(
            "".join(json.dumps({"index": i}) + "\n" for i in range(3)))
        result = dict(state="completed", point_count=3, points="points.jsonl",
                      provenance=_stage(first, 0, AUTONOMOUS if autonomous else DRIVEN, symbols=symbols))
        if autonomous:
            result["provenance"]["execution"]["host_point_publication"] = {
                "point_count": 3, "wall_seconds": 0.2,
            }
    else:
        source_manifest = first / "nonlinear_orbit.zarr" / "stages" / "stage_0000_orbit" / "manifest.json"
        result = dict(provenance=_stage(first, 0, ORBIT))
    result["provenance"].update(active_stage_id="orbit", resolved_physics_sha256="b" * 64)
    _write(source_manifest, result)
    final = root / "artifacts"
    _write(final / "floquet_stability" / "manifest.json",
           dict(state="completed", stage_id="stage-001", source_orbit_stage_id="orbit",
                source_orbit_manifest_sha256=hashlib.sha256(source_manifest.read_bytes()).hexdigest(),
                source_physics_sha256="b" * 64))
    if autonomous and hill_symbols is None:
        hill_symbols = [*EXPECTED[DC_HILL], "phase_projection_residual_kernel", "phase_projection_residual_kernel"]
    _write(final / "floquet_stability" / "spectra.jsonl",
           _stage(final, 1, DC_HILL if autonomous else PERIODIC if driven else HILL, symbols=hill_symbols))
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


def test_driven_branch_and_signed_hill_operator_are_visible(tmp_path):
    result = check_run(_case(tmp_path, driven=True))
    assert [r["resolved_execution"]["executor"] for r in result["stages"]] == [DRIVEN, PERIODIC]


@pytest.mark.parametrize("symbol", ["driven_jacobian", "secant_predictor", "arclength_plane"])
def test_claimed_branch_requires_device_correctors(tmp_path, symbol):
    with pytest.raises(ValueError, match=symbol):
        check_run(_case(tmp_path, driven=True, omit=symbol))


@pytest.mark.parametrize("field", ["source_orbit_stage_id", "source_orbit_manifest_sha256",
                                   "source_physics_sha256"])
def test_hill_must_identify_the_orbit_that_was_traced(tmp_path, field):
    root = _case(tmp_path, driven=True)
    path = root / "artifacts" / "floquet_stability" / "manifest.json"
    manifest = json.loads(path.read_bytes())
    manifest[field] = "c" * 64
    _write(path, manifest)
    with pytest.raises(ValueError, match="source identity"):
        check_run(root)


def test_periodic_hill_requires_the_complex_generator(tmp_path):
    with pytest.raises(ValueError, match="periodic_cell"):
        check_run(_case(tmp_path, driven=True, hill_symbols=EXPECTED[HILL]))


@pytest.mark.parametrize("symbol", [
    "phase_vector_kernel", "phase_residual_kernel", "phase_eigenvector_kernel",
    "isolate_phase_block_kernel", "phase_projection_residual_kernel",
])
def test_driven_pump_must_not_isolate_a_phase_mode(tmp_path, symbol):
    with pytest.raises(ValueError, match="phase isolation"):
        check_run(_case(tmp_path, driven=True, hill_symbols=[*EXPECTED[PERIODIC], symbol]))


@pytest.mark.parametrize("missing", ["real", "complex", "claim", None])
def test_both_poisson_residual_kernels_are_bound_to_the_solver_mask(tmp_path, missing):
    symbols = [*EXPECTED[PERIODIC], *(f"residual_{part}_kernel" for part in ("real", "complex")
                                     if part != missing)]
    root = _case(tmp_path, driven=True, hill_symbols=symbols)
    path = root / "artifacts" / "floquet_stability" / "spectra.jsonl"
    row = json.loads(path.read_bytes())
    if missing != "claim":
        row["execution"]["resolved_execution"]["poisson_solver"] = [
            "cusolverDnDgetrf_getrs", "cusolverDnZgetrf_getrs",
        ]
        _write(path, row)
    if missing is None:
        assert check_run(root)["stages"][1]["poisson"]
    else:
        with pytest.raises(ValueError, match="Poisson solver activity mismatch"):
            check_run(root)


def test_branch_rejects_repeated_index_before_counting_kernel_evidence(tmp_path):
    root = _case(tmp_path, driven=True)
    path = root / "stages" / "stage_00" / "nonlinear_frc.zarr" / "points.jsonl"
    path.write_text('{"index":0}\n{"index":1}\n{"index":1}\n')
    with pytest.raises(ValueError, match="incomplete orbit branch"):
        check_run(root)


@pytest.mark.parametrize("autonomous", [False, True])
def test_publication_count_tracks_the_completed_branch_not_the_spectral_rows(tmp_path, autonomous):
    root = _case(tmp_path, driven=not autonomous, autonomous=autonomous)
    first = root / "stages" / "stage_00"
    name = ("nonlinear_auto_oscillator.zarr/auto_oscillator_manifest.json"
            if autonomous else "nonlinear_frc.zarr/frc_manifest.json")
    path = first / name
    branch = json.loads(path.read_bytes())
    # Historical 2B results had no publication timer, but a present timer is binding.
    execution = branch["provenance"]["execution"]
    if not autonomous:
        assert "host_point_publication" not in execution
        check_run(root)
    execution["host_point_publication"] = {"point_count": 1, "wall_seconds": 0.1}
    _write(path, branch)
    with pytest.raises(ValueError, match="publication"):
        check_run(root)


def test_hill_call_cannot_report_publication_of_source_points(tmp_path):
    root = _case(tmp_path, autonomous=True)
    path = root / "artifacts" / "floquet_stability" / "spectra.jsonl"
    row = json.loads(path.read_bytes())
    row["execution"]["host_point_publication"] = {"point_count": 3, "wall_seconds": 0.1}
    _write(path, row)
    with pytest.raises(ValueError, match="publication"):
        check_run(root)


def test_autonomous_anchor_alignment_and_hill_phase_isolation_are_visible(tmp_path):
    result = check_run(_case(tmp_path, autonomous=True))
    assert [r["resolved_execution"]["executor"] for r in result["stages"]] == [AUTONOMOUS, DC_HILL]


@pytest.mark.parametrize("symbol", [
    "autonomous_residual", "autonomous_jacobian", "autonomous_certificate",
    "anchor_correlations", "rotate_anchor", "autonomous_phase", "harmonic_power",
])
def test_autonomous_branch_needs_device_equations_and_phase_alignment(tmp_path, symbol):
    with pytest.raises(ValueError, match=symbol):
        check_run(_case(tmp_path, autonomous=True, omit=symbol))


@pytest.mark.parametrize("symbol", ["phase_vector_kernel", "phase_residual_kernel"])
def test_dc_hill_must_isolate_the_actual_phase_direction(tmp_path, symbol):
    with pytest.raises(ValueError, match=symbol):
        check_run(_case(tmp_path, autonomous=True, hill_symbols=[k for k in EXPECTED[DC_HILL] if k != symbol]))


def test_dc_hill_requires_the_original_matrix_residual_when_isolated(tmp_path):
    with pytest.raises(ValueError, match="incomplete phase isolation"):
        check_run(_case(tmp_path, autonomous=True, hill_symbols=[
            *EXPECTED[DC_HILL], "isolate_phase_block_kernel", "phase_eigenvector_kernel",
        ]))


@pytest.mark.parametrize("isolations", [0, 1, 2])
def test_dc_hill_accounts_for_both_bands_with_a_distinct_phase_check(tmp_path, isolations):
    exact = ["isolate_phase_block_kernel", "phase_eigenvector_kernel", "form_isolated_phase_residual_kernel"]
    projected = ["phase_projection_residual_kernel"]
    assert check_run(_case(tmp_path, autonomous=True, hill_symbols=[
        *EXPECTED[DC_HILL], *(exact * isolations), *(projected * (2 - isolations)),
    ]))


@pytest.mark.parametrize("count", [0, 1, 3])
def test_dc_hill_rejects_lost_or_spurious_phase_projection(tmp_path, count):
    with pytest.raises(ValueError, match="phase projection"):
        check_run(_case(tmp_path, autonomous=True, hill_symbols=[
            *EXPECTED[DC_HILL], *(["phase_projection_residual_kernel"] * count),
        ]))


def test_a_substring_in_a_different_kernel_cannot_attest_for_the_generator(tmp_path):
    wrong = ["apply_tangent_connection_kernel" if name == "tangent_connection_kernel" else name
             for name in EXPECTED[HILL]]
    with pytest.raises(ValueError, match="missing native kernel tangent_connection_kernel"):
        check_run(_case(tmp_path, hill_symbols=wrong))


def test_dc_hill_forbids_an_rf_pump(tmp_path):
    with pytest.raises(ValueError, match="unexpected RF"):
        check_run(_case(tmp_path, autonomous=True, hill_symbols=[*EXPECTED[DC_HILL], "add_rf_kernel"]))


@pytest.mark.parametrize("dirty", [True, False])
def test_cli_keeps_the_retained_attempt_and_binds_the_active_build(tmp_path, dirty):
    root = _case(tmp_path)
    cli_path = root.with_suffix(".cli.json")
    cli = json.loads(cli_path.read_bytes())
    runtime = dict(phase="iteration", attempt="3" * 32, source_commit="4" * 40,
                   source_snapshot_sha256="5" * 64, backend_build_receipt_sha256="6" * 64,
                   cli_sha256="7" * 64, fem_sha256="8" * 64)
    cli.update(runtime=runtime, runtime_verified_after=True)
    metadata_path = root / "fullmag-run.json"
    metadata = json.loads(metadata_path.read_bytes())
    stamp = ".dirty.s" + "5" * 12 if dirty else ""
    metadata["fullmag_version"] = "0.1.0-dev.20261213.g" + "4" * 12 + stamp + "+9843"
    _write(metadata_path, metadata)
    _write(cli_path, cli)
    result = check_run(root)
    assert result["attempt"] == "2" * 32
    assert result["runtime"] == runtime
    for mutation in (
        {"runtime": None}, {"runtime_verified_after": False}, {"runtime_verified_after": 1},
        {"runtime": dict(runtime, phase="development")},
        {"runtime": dict(runtime, attempt=cli["attempt"])},
        {"runtime": dict(runtime, source_commit="a" * 40)},
        {"runtime": dict(runtime, fem_sha256="not-a-digest")},
        {"runtime": dict(runtime, cli_sha256=None)},
        {"runtime": dict(runtime, backend_build_receipt_sha256="b" * 63)},
    ):
        _write(cli_path, {**cli, **mutation})
        with pytest.raises(ValueError, match="runtime"):
            check_run(root)
    if dirty:
        _write(cli_path, {**cli, "runtime": dict(runtime, source_snapshot_sha256="6" * 64)})
        with pytest.raises(ValueError, match="runtime"):
            check_run(root)
    del cli["runtime"], cli["runtime_verified_after"]
    _write(cli_path, {**cli, "runtime_error": "package changed"})
    with pytest.raises(ValueError, match="runtime"):
        check_run(root)
