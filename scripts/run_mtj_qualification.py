#!/usr/bin/env python3
"""Execute clean-tree MTJ v1 physical qualification inside Docker DEV and emit signed receipts."""

from __future__ import annotations

import argparse
from dataclasses import dataclass
from datetime import datetime, timezone
import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from typing import Any

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from capture_mtj_source_identity import MtjSourceIdentityError, capture as capture_source_identity
from validate_mtj_v1_scope import load_scope
from verify_mtj_qualification import (
    RECEIPT_SCHEMA,
    aggregate,
    append_evidence_ledger,
    receipt_payload_sha256,
    sha256_bytes,
)


CONTAINER_REPO_ROOT = "/opt/fullmag/source"
CONTAINER_CARGO_TARGET_DIR = "/workspace/.fullmag-build/cargo-targets/direct"
CONTAINER_NATIVE_LIB_DIR = "/opt/fullmag/package/lib"
CONTAINER_BUILD_RECEIPT = "/opt/fullmag/package/backend-build-receipt.json"
CONTAINER_FRONTEND_APP_DIR = "/state/development/workspace/apps/control-room"

ANSI_ESCAPE_RE = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
CARGO_SUMMARY_RE = re.compile(
    r"test result:\s+ok\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;\s+(\d+)\s+ignored;"
)
VITEST_FILES_RE = re.compile(r"Test Files\s+(\d+)\s+passed\s*\((\d+)\)")
VITEST_TESTS_RE = re.compile(r"Tests\s+(\d+)\s+passed\s*\((\d+)\)")

UI_VITEST_SUITES = (
    "src/kernel/api/ControlRoomApi.mtj.test.ts",
    "src/kernel/resources/mtjAuthoringResources.test.ts",
    "src/modules/field-map/model/spatialFftPlanarRenderModel.test.ts",
    "src/modules/inspector/panels/MtjAuthoringInspectorModel.test.ts",
    "src/modules/viewport-3d/layers/MtjViewportOverlays.test.ts",
    "src/shared/domain/study/MtjElectricalCharts.test.ts",
)


@dataclass(frozen=True)
class RustSuiteSpec:
    evidence_id: str
    test_target: str
    backend: str
    execution: str
    milestone: str
    benchmarks: tuple[str, ...]
    active_physics: tuple[str, ...]
    test_case_ids: tuple[str, ...]


RUST_SUITES: tuple[RustSuiteSpec, ...] = (
    RustSuiteSpec(
        evidence_id="MTJ-EV-M1-1-SAF-B1",
        test_target="mtj_m1_1_saf_b1",
        backend="fdm",
        execution="cpu+gpu",
        milestone="M1.1",
        benchmarks=("B1",),
        active_physics=("exchange", "interlayer_exchange", "exchange_bias", "interfacial_anisotropy", "vcma", "demag"),
        test_case_ids=(
            "MTJ-Q-M1-B1-SAF-FDM-CPU",
            "MTJ-Q-M1-B1-SAF-FDM-CUDA",
            "MTJ-Q-M1-INTERFACES-FAIL-CLOSED",
            "MTJ-Q-OOS-GRANULAR-AF-FAIL-CLOSED",
        ),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M1-2-TRANSPORT-CIRCUIT",
        test_target="mtj_m12_transport_circuit_parity",
        backend="fdm",
        execution="cpu+gpu",
        milestone="M1.2",
        benchmarks=("B2", "B4", "B6"),
        active_physics=("tunnel_barrier", "interface_cpp_stt", "external_circuit", "oersted", "vcma", "demag"),
        test_case_ids=(
            "MTJ-Q-M1-TRANSPORT-CIRCUIT-FDM-CPU",
            "MTJ-Q-M1-TRANSPORT-CIRCUIT-FDM-CUDA",
            "MTJ-Q-OOS-FIELD-LINE-ARRAY-FAIL-CLOSED",
        ),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M1-2-B2-RH",
        test_target="mtj_m1_2_b2_rh_hysteresis",
        backend="fdm",
        execution="cpu+gpu",
        milestone="M1.2",
        benchmarks=("B2",),
        active_physics=("tunnel_barrier", "interlayer_exchange", "demag", "hysteresis"),
        test_case_ids=("MTJ-Q-M1-B2-RH-HYSTERESIS-FDM",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M1-2-B3-MODES",
        test_target="mtj_m1_2_b3_modes_fft",
        backend="fdm",
        execution="cpu+gpu",
        milestone="M1.2",
        benchmarks=("B3",),
        active_physics=("exchange", "demag", "vortex_core", "spatial_fft"),
        test_case_ids=("MTJ-Q-M1-B3-MODES-FFT-FDM",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M1-2-B4-CHIRALITY",
        test_target="mtj_m1_2_b4_chirality_oft",
        backend="fdm",
        execution="cpu+gpu",
        milestone="M1.2",
        benchmarks=("B4",),
        active_physics=("tunnel_barrier", "interface_cpp_stt", "oersted", "external_circuit", "spin_diode"),
        test_case_ids=("MTJ-Q-M1-B4-CHIRALITY-OFT-FDM",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M1-2-B6-IV-RECTENNA",
        test_target="mtj_m1_2_b6_iv_rectenna",
        backend="fdm",
        execution="cpu+gpu",
        milestone="M1.2",
        benchmarks=("B6",),
        active_physics=("tunnel_barrier", "bdr_chord", "breakdown_watch", "external_circuit", "series_rectenna"),
        test_case_ids=("MTJ-Q-M1-B6-IV-RECTENNA-FDM",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M2-1-B1-FEM-SAF",
        test_target="mtj_m2_1_b1_fem_saf",
        backend="fem",
        execution="cpu+gpu",
        milestone="M2.1",
        benchmarks=("B1",),
        active_physics=("exchange", "interlayer_exchange", "exchange_bias", "interfacial_anisotropy", "vcma", "demag"),
        test_case_ids=("MTJ-Q-M2-B1-SAF-FEM-CPU-GPU",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M2-1-B3-FEM-EIGEN",
        test_target="mtj_m2_1_b3_fem_eigen",
        backend="fem",
        execution="cpu+gpu",
        milestone="M2.1",
        benchmarks=("B3",),
        active_physics=("eigenmodes_full2x2", "exchange", "demag", "stt", "cudss"),
        test_case_ids=("MTJ-Q-M2-B3-EIGEN-FEM-CPU-GPU",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M2-2A-TUNNEL-ORACLE",
        test_target="mtj_m2_2a_fem_tunnel_oracle",
        backend="fem",
        execution="cpu",
        milestone="M2.2a",
        benchmarks=("B2", "B6"),
        active_physics=("tunnel_barrier", "bdr_chord"),
        test_case_ids=("MTJ-Q-M2-TUNNEL-ORACLE-FEM",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M2-2C-INTERFACE-STT",
        test_target="mtj_m2_2c_fem_interface_stt",
        backend="fem",
        execution="cpu",
        milestone="M2.2c",
        benchmarks=("B2", "B4"),
        active_physics=("tunnel_barrier", "broken_h1_robin", "interface_cpp_stt", "breakdown_watch"),
        test_case_ids=("MTJ-Q-M2-INTERFACE-STT-FEM-CPU",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M2-2D-CIRCUIT-OERSTED",
        test_target="mtj_m2_2d_fem_circuit_oersted",
        backend="fem",
        execution="cpu",
        milestone="M2.2d",
        benchmarks=("B4", "B6"),
        active_physics=("tunnel_barrier", "external_circuit", "oersted", "analytic_strip"),
        test_case_ids=("MTJ-Q-M2-CIRCUIT-OERSTED-FEM-CPU",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M2-2D2-DEMAG-SWEEPS",
        test_target="mtj_m2_2d2_fem_demag_sweeps",
        backend="fem",
        execution="cpu",
        milestone="M2.2d2",
        benchmarks=("B2", "B6"),
        active_physics=(
            "split_interface_airbox_demag",
            "oersted",
            "hysteresis",
            "iv_sweep",
            "bias_current_sweep",
            "rf_frequency_sweep",
        ),
        test_case_ids=("MTJ-Q-M2-DEMAG-SWEEPS-FEM-CPU", "MTJ-Q-M2-OBS-SWEEPS-FEM-CPU"),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M2-2E-FEM-GPU-PARITY",
        test_target="mtj_m2_2e_fem_gpu_parity",
        backend="fem",
        execution="cpu+gpu",
        milestone="M2.2e",
        benchmarks=("B2", "B4", "B6"),
        active_physics=(
            "broken_h1_robin",
            "cudss",
            "split_interface_airbox_demag",
            "external_circuit",
            "hysteresis",
            "iv_sweep",
            "bias_current_sweep",
            "rf_frequency_sweep",
            "cone_frustum",
        ),
        test_case_ids=(
            "MTJ-Q-M2-FEM-GPU-PARITY-B2-B4-B6",
            "MTJ-Q-M2-OBS-SWEEPS-FEM-GPU",
            "MTJ-Q-OOS-FP32-FAIL-CLOSED",
        ),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M3-1A-SOLVED-ANTENNA",
        test_target="mtj_m3_1a_solved_antenna_circuit",
        backend="fdm+fem",
        execution="cpu+gpu",
        milestone="M3.1",
        benchmarks=("B4", "B6"),
        active_physics=("solved_antenna_drive_0950", "external_circuit", "oersted"),
        test_case_ids=("MTJ-Q-M3-1-SOLVED-ANTENNA-CIRCUIT-CPU-GPU",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M3-1B-VOLUMETRIC-2B",
        test_target="mtj_m3_1b_volumetric_2b_parity",
        backend="fem",
        execution="cpu+gpu",
        milestone="M3.1",
        benchmarks=("B2",),
        active_physics=("volumetric_effective_sigma_2b", "broken_h1_robin_2a"),
        test_case_ids=("MTJ-Q-M3-1-VOLUMETRIC-2B-FEM-CPU-GPU",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M3-1C-VALET-FERT-FEM",
        test_target="mtj_m3_1c_tier2_valet_fert_fem",
        backend="fem",
        execution="cpu+gpu",
        milestone="M3.1",
        benchmarks=("B2", "B4"),
        active_physics=("tier2_valet_fert_3d", "mixing_conductance", "spin_memory_loss", "she_ishe", "amr_ahe"),
        test_case_ids=("MTJ-Q-M3-1-TIER2-VALET-FERT-FEM-CPU-GPU",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M3-1D-MULTILAYER-FDM",
        test_target="mtj_m3_1d_tier2_multilayer_fdm",
        backend="fdm+fem",
        execution="cpu+gpu",
        milestone="M3.1",
        benchmarks=("B2", "B4"),
        active_physics=("tier2_valet_fert_multilayer_fdm", "mixing_conductance", "she_ishe", "cross_backend_parity"),
        test_case_ids=("MTJ-Q-M3-1-TIER2-VALET-FERT-FDM-CPU-GPU-CROSS",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M3-2A-VORONOI-FEM",
        test_target="mtj_m3_2a_voronoi_fem_smoke",
        backend="fem",
        execution="cpu+gpu",
        milestone="M3.2",
        benchmarks=("B5",),
        active_physics=("voronoi_granular_field", "sampled_ku1_axis"),
        test_case_ids=("MTJ-Q-M3-2-VORONOI-FEM-CPU-GPU",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M3-2B-VORONOI-FDM",
        test_target="mtj_m3_2b_fdm_voronoi_parity",
        backend="fdm",
        execution="cpu+gpu",
        milestone="M3.2",
        benchmarks=("B5",),
        active_physics=("voronoi_granular_field", "sampled_ku1_axis", "multilayer_fdm"),
        test_case_ids=("MTJ-Q-M3-2-VORONOI-FDM-CPU-GPU",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M3-2C-B5-VORTEX-ENERGY",
        test_target="mtj_m3_2c_b5_voronoi_vortex_energy",
        backend="fdm+fem",
        execution="cpu+gpu",
        milestone="M3.2",
        benchmarks=("B5",),
        active_physics=("voronoi_granular_field", "vortex_core_state", "vortex_core_local_energy"),
        test_case_ids=("MTJ-Q-M3-2-B5-VORONOI-VORTEX-ENERGY-4LANE",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M3-3B-FDM-THERMAL",
        test_target="mtj_m3_3b_multilayer_fdm_thermal",
        backend="fdm",
        execution="cpu+gpu",
        milestone="M3.3",
        benchmarks=("B5",),
        active_physics=("thermal_sllg_heun", "multilayer_fdm", "philox_rng", "fdt_variance"),
        test_case_ids=("MTJ-Q-M3-3-MULTILAYER-FDM-THERMAL-CPU-GPU",),
    ),
    RustSuiteSpec(
        evidence_id="MTJ-EV-M3-3C-FOUR-LANE-THERMAL",
        test_target="mtj_m3_3c_four_lane_thermal_fdt_b5",
        backend="fdm+fem",
        execution="cpu+gpu",
        milestone="M3.3",
        benchmarks=("B5",),
        active_physics=(
            "thermal_sllg_heun",
            "boltzmann_equipartition",
            "system_entropy",
            "voronoi_granular_field",
            "vortex_core_local_energy",
        ),
        test_case_ids=("MTJ-Q-M3-3-FOUR-LANE-THERMAL-FDT-B5-300K",),
    ),
)


def _utc_now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _run_checked(command: list[str], *, cwd: Path | None = None) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(
        command,
        cwd=cwd,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"command failed ({proc.returncode}): {' '.join(command)}\nstdout:\n{proc.stdout[-2000:]}\nstderr:\n{proc.stderr[-2000:]}"
        )
    return proc


def _docker_exec(
    container: str,
    command: list[str],
    *,
    workdir: str | None = None,
    env: dict[str, str] | None = None,
) -> subprocess.CompletedProcess[str]:
    docker_cmd = ["docker", "exec"]
    if workdir:
        docker_cmd.extend(["-w", workdir])
    if env:
        for key, value in sorted(env.items()):
            docker_cmd.extend(["-e", f"{key}={value}"])
    docker_cmd.append(container)
    docker_cmd.extend(command)
    return subprocess.run(
        docker_cmd,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )


def _probe_runtime_and_hardware(
    backend_container: str,
    frontend_container: str,
    cuda_device: int,
) -> tuple[dict[str, str], dict[str, str], dict[str, str], str]:
    image_id = _run_checked(
        ["docker", "inspect", "--format", "{{.Image}}", backend_container]
    ).stdout.strip()
    repo_digests = _run_checked(
        ["docker", "inspect", "--format", "{{json .Config.Image}}", backend_container]
    ).stdout.strip()
    frontend_image_id = _run_checked(
        ["docker", "inspect", "--format", "{{.Image}}", frontend_container]
    ).stdout.strip()

    manifest_hash = _run_checked(
        ["docker", "exec", backend_container, "sha256sum", CONTAINER_BUILD_RECEIPT]
    ).stdout.strip().split()[0]

    gpu_line = _run_checked(
        [
            "docker",
            "exec",
            backend_container,
            "nvidia-smi",
            f"--id={cuda_device}",
            "--query-gpu=name,driver_version,pci.bus_id,uuid",
            "--format=csv,noheader",
        ]
    ).stdout.strip().splitlines()[0]
    gpu_parts = [part.strip() for part in gpu_line.split(",")]
    if len(gpu_parts) < 4:
        raise RuntimeError(f"unexpected nvidia-smi output: {gpu_line!r}")

    cpu_model = _run_checked(
        [
            "docker",
            "exec",
            backend_container,
            "bash",
            "-lc",
            "lscpu | sed -n 's/^Model name:[[:space:]]*//p' | head -n 1",
        ]
    ).stdout.strip()
    rustc_ver = _run_checked(
        ["docker", "exec", backend_container, "rustc", "--version"]
    ).stdout.strip()

    runtime_info = {
        "recipe": "just run-mtj-qualification",
        "image_digest": image_id,
        "frontend_image_digest": frontend_image_id,
        "container_config_image": repo_digests.strip('"'),
        "build_manifest": f"sha256:{manifest_hash}",
    }
    hardware_gpu = {
        "device_type": "cpu+gpu",
        "device_name": gpu_parts[0],
        "driver": gpu_parts[1],
        "pci_bus_id": gpu_parts[2],
        "gpu_uuid": gpu_parts[3],
        "cpu_model": cpu_model or "x86_64",
    }
    hardware_cpu = {
        "device_type": "cpu",
        "device_name": cpu_model or "x86_64",
        "driver": f"linux-docker-dev ({gpu_parts[1]})",
    }
    return runtime_info, hardware_gpu, hardware_cpu, rustc_ver


def _container_sha256(container: str, path: str) -> str:
    proc = _docker_exec(container, ["sha256sum", path])
    if proc.returncode != 0:
        raise RuntimeError(f"sha256sum failed for {path} in {container}: {proc.stderr}")
    return proc.stdout.strip().split()[0]


def _write_receipt(
    *,
    receipt_dir: Path,
    logs_dir: Path,
    evidence_id: str,
    source_identity: dict[str, Any],
    runtime_info: dict[str, Any],
    hardware_info: dict[str, Any],
    qualification_tuple: dict[str, Any],
    require_cuda_enforced: bool,
    tests_passed: int,
    test_case_ids: list[str],
    command_str: str,
    cwd: str,
    started_at: str,
    finished_at: str,
    stdout_text: str,
    stderr_text: str,
    env_record: dict[str, str],
    binary_sha256: str,
    toolchain: str,
    extra_artifacts: list[tuple[str, Path]] | None = None,
) -> tuple[Path, dict[str, Any]]:
    log_path = logs_dir / f"{evidence_id}.log"
    combined_log = stdout_text
    if stderr_text.strip():
        combined_log += "\n--- STDERR ---\n" + stderr_text
    log_bytes = combined_log.encode("utf-8")
    log_path.write_bytes(log_bytes)

    artifacts: list[dict[str, str]] = [
        {
            "path": f"logs/{evidence_id}.log",
            "sha256": sha256_bytes(log_bytes),
        }
    ]
    for rel_path, disk_path in extra_artifacts or []:
        artifacts.append(
            {
                "path": rel_path,
                "sha256": sha256_bytes(disk_path.read_bytes()),
            }
        )

    receipt: dict[str, Any] = {
        "schema": RECEIPT_SCHEMA,
        "status": "PASS",
        "timestamp_utc": finished_at,
        "evidence_id": evidence_id,
        "source_snapshot_id": source_identity["source_snapshot_id"],
        "source": source_identity["source"],
        "runtime": runtime_info,
        "execution_evidence": {
            "cwd": cwd,
            "started_at_utc": started_at,
            "finished_at_utc": finished_at,
            "exit_code": 0,
            "stdout_sha256": sha256_bytes(stdout_text.encode("utf-8")),
            "stderr_sha256": sha256_bytes(stderr_text.encode("utf-8")),
            "environment": env_record,
        },
        "hardware": hardware_info,
        "qualification_tuple": qualification_tuple,
        "contract": {
            "requested_vs_resolved_preserved": True,
            "fallback_used": False,
            "require_cuda_enforced": require_cuda_enforced,
        },
        "results": {
            "tests_passed": tests_passed,
            "tests_failed": 0,
            "tests_ignored": 0,
            "fallback_count": 0,
            "oracle_result": "PASS",
            "test_case_ids": test_case_ids,
        },
        "command": command_str,
        "binary_sha256": binary_sha256,
        "toolchain": toolchain,
        "artifacts": artifacts,
    }
    receipt["receipt_sha256"] = receipt_payload_sha256(receipt)
    receipt_path = receipt_dir / f"{evidence_id}.json"
    receipt_path.write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return receipt_path, receipt


def _compile_test_binaries(
    backend_container: str,
    build_env: dict[str, str],
) -> tuple[dict[str, str], str]:
    runner_cmd = [
        "cargo",
        "test",
        "--locked",
        "-p",
        "fullmag-runner",
        "--release",
        "--features",
        "cuda,fem-gpu",
        "--no-run",
        "--message-format=json",
    ]
    for suite in RUST_SUITES:
        runner_cmd.extend(["--test", suite.test_target])

    print(f"[mtj-qual] Compiling all {len(RUST_SUITES)} MTJ runner test binaries in {backend_container} (--release --features cuda,fem-gpu)...")
    proc = _docker_exec(backend_container, runner_cmd, workdir=CONTAINER_REPO_ROOT, env=build_env)
    if proc.returncode != 0:
        raise RuntimeError(
            f"failed to compile fullmag-runner MTJ tests:\nstdout:\n{proc.stdout[-3000:]}\nstderr:\n{proc.stderr[-3000:]}"
        )
    binaries: dict[str, str] = {}
    for line in proc.stdout.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        msg = json.loads(line)
        if msg.get("reason") != "compiler-artifact":
            continue
        target = msg.get("target") or {}
        exe = msg.get("executable")
        name = target.get("name")
        if exe and name in {suite.test_target for suite in RUST_SUITES}:
            binaries[name] = exe
    missing = [suite.test_target for suite in RUST_SUITES if suite.test_target not in binaries]
    if missing:
        raise RuntimeError(f"missing compiled test executables for targets: {missing}")

    api_cmd = [
        "cargo",
        "test",
        "--locked",
        "-p",
        "fullmag-api",
        "--release",
        "--lib",
        "--no-run",
        "--message-format=json",
    ]
    print(f"[mtj-qual] Compiling fullmag-api --release --lib test binary in {backend_container}...")
    api_proc = _docker_exec(backend_container, api_cmd, workdir=CONTAINER_REPO_ROOT, env=build_env)
    if api_proc.returncode != 0:
        raise RuntimeError(
            f"failed to compile fullmag-api --lib tests:\n{api_proc.stderr[-3000:]}"
        )
    api_bin: str | None = None
    for line in api_proc.stdout.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        msg = json.loads(line)
        if msg.get("reason") == "compiler-artifact" and msg.get("executable"):
            target = msg.get("target") or {}
            if target.get("name") in {"fullmag_api", "fullmag-api"} and msg.get("profile", {}).get("test"):
                api_bin = msg["executable"]
    if not api_bin:
        raise RuntimeError("unable to locate compiled fullmag-api --lib test binary")
    return binaries, api_bin


def _parse_rust_test_summary(text: str) -> tuple[int, int, int]:
    clean = ANSI_ESCAPE_RE.sub("", text)
    matches = CARGO_SUMMARY_RE.findall(clean)
    if not matches:
        raise RuntimeError(f"unable to parse Rust test summary from output:\n{clean[-1500:]}")
    passed = sum(int(m[0]) for m in matches)
    failed = sum(int(m[1]) for m in matches)
    ignored = sum(int(m[2]) for m in matches)
    return passed, failed, ignored


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo-root", type=Path, default=Path.cwd())
    parser.add_argument("--backend-container", required=True)
    parser.add_argument("--frontend-container", required=True)
    parser.add_argument("--output-dir", type=Path, default=None)
    parser.add_argument("--cuda-device", type=int, default=0)
    args = parser.parse_args()

    repo_root = args.repo_root.resolve()
    output_dir = (
        args.output_dir.resolve()
        if args.output_dir is not None
        else (repo_root / "artifacts" / "qualification" / "mtj")
    )
    receipt_dir = output_dir / "receipts"
    logs_dir = receipt_dir / "logs"
    source_identity_path = output_dir / "source-baseline.json"
    evidence_ledger_path = output_dir / "evidence-ledger.jsonl"

    output_dir.mkdir(parents=True, exist_ok=True)
    receipt_dir.mkdir(parents=True, exist_ok=True)
    logs_dir.mkdir(parents=True, exist_ok=True)

    # Remove stale receipts from previous attempts so receipt_dir strictly represents this clean run.
    for old_json in receipt_dir.glob("*.json"):
        old_json.unlink()

    try:
        source_identity = capture_source_identity(repo_root)
    except MtjSourceIdentityError as error:
        print(f"FAIL: source identity capture failed: {error}", file=sys.stderr)
        return 2
    if source_identity["source"]["git_dirty"]:
        print(
            "FAIL: MTJ release qualification requires a clean committed source tree (git_dirty=false).",
            file=sys.stderr,
        )
        return 2
    source_identity_path.write_text(
        json.dumps(source_identity, ensure_ascii=False, sort_keys=True, indent=2) + "\n",
        encoding="utf-8",
    )
    print(
        f"[mtj-qual] Clean source captured: commit={source_identity['source']['git_sha']} snapshot={source_identity['source_snapshot_id']}",
        flush=True,
    )

    runtime_info, hardware_gpu, hardware_cpu, toolchain = _probe_runtime_and_hardware(
        args.backend_container,
        args.frontend_container,
        args.cuda_device,
    )

    container_env = {
        "CARGO_TARGET_DIR": CONTAINER_CARGO_TARGET_DIR,
        "FULLMAG_CARGO_TARGET_DIR": CONTAINER_CARGO_TARGET_DIR,
        "FULLMAG_FEM_LIB_DIR": CONTAINER_NATIVE_LIB_DIR,
        "FULLMAG_FDM_LIB_DIR": CONTAINER_NATIVE_LIB_DIR,
        "FULLMAG_REQUIRE_CUDA_TESTS": "1",
        "CUDA_VISIBLE_DEVICES": str(args.cuda_device),
        "FULLMAG_SOURCE_GIT_COMMIT": source_identity["source"]["git_sha"],
        "FULLMAG_SOURCE_WORKTREE_STATE": "clean",
        "FULLMAG_SOURCE_SNAPSHOT_SHA256": source_identity["canonical_source_snapshot_sha256"],
        "PYTHONPATH": f"{CONTAINER_REPO_ROOT}/packages/fullmag-py/src:/opt/fullmag/package",
        "RUST_BACKTRACE": "1",
    }

    binaries, api_bin = _compile_test_binaries(args.backend_container, container_env)

    generated_receipts: list[tuple[Path, dict[str, Any]]] = []
    for idx, suite in enumerate(RUST_SUITES, start=1):
        exe = binaries[suite.test_target]
        bin_sha = _container_sha256(args.backend_container, exe)
        print(f"[mtj-qual] ({idx}/{len(RUST_SUITES)}) Running {suite.evidence_id} ({suite.test_target})...", flush=True)
        started = _utc_now()
        proc = _docker_exec(
            args.backend_container,
            [exe, "--nocapture"],
            workdir=CONTAINER_REPO_ROOT,
            env=container_env,
        )
        finished = _utc_now()
        if proc.returncode != 0:
            print(
                f"FAIL: {suite.evidence_id} ({suite.test_target}) failed with exit {proc.returncode}:\n{proc.stdout[-2500:]}\n{proc.stderr[-2500:]}",
                file=sys.stderr,
            )
            return 1
        passed, failed, ignored = _parse_rust_test_summary(proc.stdout)
        if passed < 1 or failed != 0 or ignored != 0:
            print(
                f"FAIL: {suite.evidence_id} invalid counts passed={passed} failed={failed} ignored={ignored}",
                file=sys.stderr,
            )
            return 1
        requires_gpu = "gpu" in suite.execution.lower()
        hw = hardware_gpu if requires_gpu else hardware_cpu
        receipt_path, receipt = _write_receipt(
            receipt_dir=receipt_dir,
            logs_dir=logs_dir,
            evidence_id=suite.evidence_id,
            source_identity=source_identity,
            runtime_info=runtime_info,
            hardware_info=hw,
            qualification_tuple={
                "backend": suite.backend,
                "execution": suite.execution,
                "precision": "fp64",
                "milestone": suite.milestone,
                "benchmarks": list(suite.benchmarks),
                "active_physics": list(suite.active_physics),
            },
            require_cuda_enforced=requires_gpu,
            tests_passed=passed,
            test_case_ids=list(suite.test_case_ids),
            command_str=f"cargo test --locked -p fullmag-runner --release --features cuda,fem-gpu --test {suite.test_target} -- --nocapture",
            cwd=CONTAINER_REPO_ROOT,
            started_at=started,
            finished_at=finished,
            stdout_text=proc.stdout,
            stderr_text=proc.stderr,
            env_record={
                "FULLMAG_REQUIRE_CUDA_TESTS": "1",
                "CUDA_VISIBLE_DEVICES": str(args.cuda_device),
                "FULLMAG_FEM_LIB_DIR": CONTAINER_NATIVE_LIB_DIR,
                "FULLMAG_FDM_LIB_DIR": CONTAINER_NATIVE_LIB_DIR,
                "FULLMAG_SOURCE_GIT_COMMIT": source_identity["source"]["git_sha"],
                "FULLMAG_SOURCE_WORKTREE_STATE": "clean",
                "FULLMAG_SOURCE_SNAPSHOT_SHA256": source_identity["canonical_source_snapshot_sha256"],
            },
            binary_sha256=bin_sha,
            toolchain=toolchain,
        )
        generated_receipts.append((receipt_path, receipt))
        print(f"  PASS {suite.evidence_id}: {passed} tests passed (receipt={receipt['receipt_sha256'][:12]})", flush=True)

    # M3.4 API v2 receipt
    print("[mtj-qual] Running MTJ-EV-M3-4-API-V2 (fullmag-api --release --lib)...", flush=True)
    api_bin_sha = _container_sha256(args.backend_container, api_bin)
    started = _utc_now()
    p1 = _docker_exec(
        args.backend_container,
        [api_bin, "mtj_authoring", "--nocapture"],
        workdir=CONTAINER_REPO_ROOT,
        env=container_env,
    )
    p2 = _docker_exec(
        args.backend_container,
        [
            api_bin,
            "router_v2::tests::status_payload_remains_thin_even_with_large_field_buffers",
            "--exact",
            "--nocapture",
        ],
        workdir=CONTAINER_REPO_ROOT,
        env=container_env,
    )
    finished = _utc_now()
    if p1.returncode != 0 or p2.returncode != 0:
        print(
            f"FAIL: MTJ-EV-M3-4-API-V2 failed (rc1={p1.returncode}, rc2={p2.returncode})\n{p1.stdout[-1500:]}\n{p2.stdout[-1500:]}",
            file=sys.stderr,
        )
        return 1
    n1, f1, i1 = _parse_rust_test_summary(p1.stdout)
    n2, f2, i2 = _parse_rust_test_summary(p2.stdout)
    if n1 < 1 or n2 != 1 or f1 + f2 != 0 or i1 + i2 != 0:
        print("FAIL: MTJ-EV-M3-4-API-V2 unexpected test counts", file=sys.stderr)
        return 1
    receipt_path, receipt = _write_receipt(
        receipt_dir=receipt_dir,
        logs_dir=logs_dir,
        evidence_id="MTJ-EV-M3-4-API-V2",
        source_identity=source_identity,
        runtime_info=runtime_info,
        hardware_info=hardware_cpu,
        qualification_tuple={
            "backend": "api_v2",
            "execution": "cpu",
            "precision": "fp64",
            "milestone": "M3.4",
            "benchmarks": ["M3.4-API"],
            "active_physics": ["openapi_v2_mtj_crud", "mtj_validation_clone_only", "thin_status_payload"],
        },
        require_cuda_enforced=False,
        tests_passed=n1 + n2,
        test_case_ids=["MTJ-Q-M3-4-CONTROL-ROOM-API-V2"],
        command_str="cargo test --locked -p fullmag-api --release --lib mtj_authoring && router_v2::tests::status_payload_remains_thin_even_with_large_field_buffers --exact",
        cwd=CONTAINER_REPO_ROOT,
        started_at=started,
        finished_at=finished,
        stdout_text=p1.stdout + "\n" + p2.stdout,
        stderr_text=p1.stderr + "\n" + p2.stderr,
        env_record={"CARGO_TARGET_DIR": CONTAINER_CARGO_TARGET_DIR},
        binary_sha256=api_bin_sha,
        toolchain=toolchain,
    )
    generated_receipts.append((receipt_path, receipt))
    print(f"  PASS MTJ-EV-M3-4-API-V2: {n1 + n2} tests passed", flush=True)

    # M3.4 4-layer authoring parameter parity receipt
    print("[mtj-qual] Running MTJ-EV-M3-4-AUTHORING-PARITY (4-layer gate)...", flush=True)
    parity_report_path = logs_dir / "mtj-authoring-parameter-parity-report.json"
    started = _utc_now()
    parity_proc = subprocess.run(
        [
            sys.executable,
            str(repo_root / "scripts" / "verify_mtj_authoring_parameter_parity.py"),
            "--container-backend",
            args.backend_container,
            "--container-frontend",
            args.frontend_container,
            "--output",
            str(parity_report_path),
        ],
        cwd=repo_root,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )
    finished = _utc_now()
    if parity_proc.returncode != 0 or not parity_report_path.is_file():
        print(
            f"FAIL: MTJ-EV-M3-4-AUTHORING-PARITY failed:\n{parity_proc.stdout}\n{parity_proc.stderr}",
            file=sys.stderr,
        )
        return 1
    parity_doc = json.loads(parity_report_path.read_text(encoding="utf-8"))
    if parity_doc.get("status") != "pass":
        print(f"FAIL: authoring parity report status={parity_doc.get('status')}", file=sys.stderr)
        return 1
    layers = parity_doc.get("layers", {})
    skipped_layers = [name for name, val in layers.items() if isinstance(val, dict) and val.get("skipped")]
    if skipped_layers:
        print(f"FAIL: authoring parity skipped layers: {skipped_layers}", file=sys.stderr)
        return 1
    parity_checks = sum(len(v.get("checks", [])) for v in layers.values() if isinstance(v, dict))
    parity_script_sha = sha256_bytes(
        (repo_root / "scripts" / "verify_mtj_authoring_parameter_parity.py").read_bytes()
    )
    receipt_path, receipt = _write_receipt(
        receipt_dir=receipt_dir,
        logs_dir=logs_dir,
        evidence_id="MTJ-EV-M3-4-AUTHORING-PARITY",
        source_identity=source_identity,
        runtime_info=runtime_info,
        hardware_info=hardware_cpu,
        qualification_tuple={
            "backend": "python+rust+ui",
            "execution": "cpu",
            "precision": "fp64",
            "milestone": "M3.4",
            "benchmarks": ["M3.4-PARITY"],
            "active_physics": ["authoring_parameter_parity_v1"],
        },
        require_cuda_enforced=False,
        tests_passed=parity_checks,
        test_case_ids=["MTJ-Q-M3-4-AUTHORING-PARITY-4LAYER"],
        command_str=f"python3 scripts/verify_mtj_authoring_parameter_parity.py --container-backend {args.backend_container} --container-frontend {args.frontend_container}",
        cwd=str(repo_root),
        started_at=started,
        finished_at=finished,
        stdout_text=parity_proc.stdout,
        stderr_text=parity_proc.stderr,
        env_record={"CONTAINER_BACKEND": args.backend_container, "CONTAINER_FRONTEND": args.frontend_container},
        binary_sha256=parity_script_sha,
        toolchain=f"python {sys.version.split()[0]} + {toolchain}",
        extra_artifacts=[("logs/mtj-authoring-parameter-parity-report.json", parity_report_path)],
    )
    generated_receipts.append((receipt_path, receipt))
    print(f"  PASS MTJ-EV-M3-4-AUTHORING-PARITY: 4 layers ({parity_checks} checks)", flush=True)

    # M3.4 Control Room UI Vitest contract suite receipt
    print("[mtj-qual] Running MTJ-EV-M3-4-CONTROL-ROOM-UI (6 MTJ Vitest suites)...", flush=True)
    node_path = _run_checked(
        ["docker", "exec", args.frontend_container, "bash", "-lc", "command -v node"]
    ).stdout.strip()
    node_sha = _container_sha256(args.frontend_container, node_path)
    started = _utc_now()
    ui_proc = _docker_exec(
        args.frontend_container,
        ["pnpm", "exec", "vitest", "run", *UI_VITEST_SUITES],
        workdir=CONTAINER_FRONTEND_APP_DIR,
        env={"NO_COLOR": "1", "CI": "true"},
    )
    finished = _utc_now()
    if ui_proc.returncode != 0:
        print(
            f"FAIL: MTJ-EV-M3-4-CONTROL-ROOM-UI failed:\n{ui_proc.stdout[-2500:]}\n{ui_proc.stderr[-2500:]}",
            file=sys.stderr,
        )
        return 1
    clean_ui_stdout = ANSI_ESCAPE_RE.sub("", ui_proc.stdout)
    files_match = VITEST_FILES_RE.search(clean_ui_stdout)
    tests_match = VITEST_TESTS_RE.search(clean_ui_stdout)
    if not files_match or not tests_match or files_match.group(1) != str(len(UI_VITEST_SUITES)):
        print(f"FAIL: unexpected Vitest summary:\n{clean_ui_stdout[-1500:]}", file=sys.stderr)
        return 1
    ui_tests_passed = int(tests_match.group(1))
    receipt_path, receipt = _write_receipt(
        receipt_dir=receipt_dir,
        logs_dir=logs_dir,
        evidence_id="MTJ-EV-M3-4-CONTROL-ROOM-UI",
        source_identity=source_identity,
        runtime_info=runtime_info,
        hardware_info=hardware_cpu,
        qualification_tuple={
            "backend": "control_room_ui",
            "execution": "cpu",
            "precision": "fp64",
            "milestone": "M3.4",
            "benchmarks": ["M3.4-UI"],
            "active_physics": [
                "inspector_mtj_authoring",
                "mtj_electrical_charts",
                "vortex_spatial_fft_overlays",
            ],
        },
        require_cuda_enforced=False,
        tests_passed=ui_tests_passed,
        test_case_ids=["MTJ-Q-M3-4-CONTROL-ROOM-UI-CONTRACTS"],
        command_str="pnpm exec vitest run " + " ".join(UI_VITEST_SUITES),
        cwd=CONTAINER_FRONTEND_APP_DIR,
        started_at=started,
        finished_at=finished,
        stdout_text=ui_proc.stdout,
        stderr_text=ui_proc.stderr,
        env_record={"CONTAINER_FRONTEND": args.frontend_container, "NO_COLOR": "1"},
        binary_sha256=node_sha,
        toolchain=f"node ({node_path})",
    )
    generated_receipts.append((receipt_path, receipt))
    print(f"  PASS MTJ-EV-M3-4-CONTROL-ROOM-UI: {ui_tests_passed} Vitest checks across {len(UI_VITEST_SUITES)} files", flush=True)

    # Verify fail-closed aggregator + immutable ledger
    scope = load_scope(repo_root / "docs" / "validation" / "mtj-v1-scope.yaml")
    errors, covered = aggregate(scope, generated_receipts, source_identity)
    if errors:
        for err in errors:
            print(f"FAIL: {err}", file=sys.stderr)
        return 1
    ledger_errors = append_evidence_ledger(evidence_ledger_path, generated_receipts)
    if ledger_errors:
        for err in ledger_errors:
            print(f"FAIL: {err}", file=sys.stderr)
        return 1

    print(
        f"PASS: generated and verified {len(generated_receipts)} MTJ receipts covering {len(covered)} required case IDs on clean commit {source_identity['source']['git_sha']}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
