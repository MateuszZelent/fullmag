"""DEV writer registration. Nothing in this module authorizes deletion.

A BuildControl journal is a bounded writer in its own right. Its grant is the
already locked, pinned operation helper, never an estimate of free space.
Additional payloads, legacy targets and result references are separate from
the journal. An unknown budget is not zero, or permission to write or evict.
"""
from __future__ import annotations

from dataclasses import dataclass
import hashlib
import json
import re
from types import MappingProxyType


MAX_DOCUMENT_BYTES = 8 * 1024 * 1024
MAX_LOG_BYTES = 32 * 1024 * 1024
MAX_ATTEMPTS = 64
MAX_ITERATION_ATTEMPTS = 128
MAX_ACTIVATION_ATTEMPTS = 128
MAX_TOOLCHAIN_ATTEMPTS = 128
MAX_VERIFICATION_ATTEMPTS = 256
FRONTEND_ACTIVE = "verification/frontend-active.json"
FRONTEND_HISTORY_SCOPES = (
    "frontend-woodpile", "frontend-stl", "frontend-bdmm", "frontend-materials",
    "frontend-materials-full", "frontend-microlab-profile", "frontend-fmr", "frontend-magnetic-textures", "frontend-analyze",
)

# Explicit finite set, including preview and recovery branches. The source
# contract expands the launcher's expressions independently from this table.
_PHASES = """
activation api-exit-stop api-exit-stop-preview boris-reference browser-qa
cache-maintenance cache-retirement cancel-failed-no-spawn candidate-history
capture-failure-reconcile claimed-interruption-collect claimed-interruption-complete
claimed-interruption-prepare claimed-interruption-request-collect
claimed-interruption-verify-prepare claimed-runtime-checks cold-stored-budget-stop
cold-stored-budget-stop-preview console-shutdown container-recovery-preparation
development drained-writer-stop drained-writer-stop-preview frontend-recovery
group-ledger-bootstrap group-ledger-finish group-ledger-promote group-ledger-relocation
group-ledger-relocation-inspect gsg-mesh-preparation gsg-reference host-device-reattest
image-backend image-dev isolated-session-snapshot iteration linux-host-readmission
nf-scientific observed-exit-settle observed-exit-verify package-recovery
pending-recovery-candidate pending-recovery-publication pre-ack-retry
pre-api-capture-checkpoint pre-api-finalization preclaim-cancellation preowner-drained-stop
preowner-drained-stop-preview preowner-policy-stop preowner-policy-stop-preview
preowner-probe-stop preowner-probe-stop-preview recovery-build recovery-promotion
recreate-services resume retire-empty-capture snapshot-control-prepare
startup-diagnostic-stop startup-diagnostic-stop-preview startup-recovery-stop
startup-recovery-stop-preview stop-bootstrap stop-bootstrap-frontend stop-diagnostic
stop-diagnostic-preview stop-empty-api-abort stop-failed-runtime stop-fenced-idle
stop-linux-oom-ready stop-scheduler-timeout stop-unadmitted succeeded-namespace-layer-snapshot
succeeded-namespace-native succeeded-namespace-preview succeeded-namespace-recreate
succeeded-namespace-resume succeeded-namespace-retirement succeeded-namespace-snapshot
succeeded-namespace-stop toolchain verification
""".split()


@dataclass(frozen=True)
class WriterSpec:
    writer_id: str
    phase: str
    owner: str
    lock: str
    mount: str
    subpath: str
    data_kind: str
    max_growth_bytes: int
    max_generations: int
    evidence: tuple[str, ...]
    terminal_event: str
    consumer_check: str


def _journal(phase):
    generations = {
        "activation": MAX_ACTIVATION_ATTEMPTS,
        "toolchain": MAX_TOOLCHAIN_ATTEMPTS,
        "iteration": MAX_ITERATION_ATTEMPTS,
        "verification": MAX_VERIFICATION_ATTEMPTS,
    }.get(phase, MAX_ATTEMPTS)
    # At most build.log, receipt and terminal per attempt. current and
    # verified are fixed pointers. Include both updates in the byte envelope.
    return WriterSpec(
        writer_id="build-control." + phase, phase=phase, owner="compose_project",
        lock="operation.lock", mount="/control", subpath=phase + "/attempts/{attempt}",
        data_kind="operation-journal", max_growth_bytes=MAX_LOG_BYTES + 4 * MAX_DOCUMENT_BYTES,
        max_generations=generations, evidence=("receipt.json", "terminal.json", "build.log"),
        terminal_event="logged-and-terminal", consumer_check="active-helper-and-control-references",
    )


CONTROL_WRITERS = MappingProxyType({phase: _journal(phase) for phase in _PHASES})


FRONTEND_HISTORY_WRITERS = MappingProxyType({
    scope: WriterSpec(
        writer_id="frontend." + scope, phase="verification", owner="compose_project",
        lock=FRONTEND_ACTIVE, mount="/control",
        subpath=f"verification/{scope}-checks/attempts/{{attempt}}",
        data_kind="frontend-test-history", max_growth_bytes=MAX_LOG_BYTES + 2 * MAX_DOCUMENT_BYTES,
        max_generations=MAX_VERIFICATION_ATTEMPTS, evidence=("receipt.json", "command-streams"),
        terminal_event="frontend-exit-and-receipt", consumer_check="frontend-marker-and-worktree-lock",
    ) for scope in FRONTEND_HISTORY_SCOPES
})


@dataclass(frozen=True)
class ProtectedPath:
    owner: str
    data_kind: str
    consumer_check: str


# Preserve these independently of operation history, even when an activation
# inventory can safely ignore a tree. They do not inherit journal limits.
PROTECTED_PATHS = MappingProxyType({
    "/build/test-target": ProtectedPath("unknown", "unattributed", "identify-writer-and-agents"),
    "/build/workspace/.fullmag-build": ProtectedPath("backend", "compiler-output", "publication-and-build-lock"),
    "/build/verification/authoring-contracts/target": ProtectedPath("cargo-test", "qa-target", "backend-lock-and-agents"),
    "/build/verification/authoring-contracts/tmp": ProtectedPath("cargo-test", "qa-scratch", "backend-lock-and-attempt"),
    "/build/cargo": ProtectedPath("cargo", "configuration-and-sources", "cargo-locks-and-credentials"),
    "/build/verification-tmp": ProtectedPath("python", "qa-scratch", "verification-attempt"),
    "/control/verification/offline-check-tmp": ProtectedPath("offline-helper", "qa-scratch", "verification-attempt"),
    "/opt/fullmag/control/verification": ProtectedPath("recovery", "evidence", "session-and-namespace-references"),
    "/build/cache/fem-mesh": ProtectedPath("backend", "mesh", "mesh-quality-and-session-references"),
    "local/cache/fem_mesh_assets": ProtectedPath("cli", "mesh", "mesh-quality-and-session-references"),
    "/build/cuda-cache": ProtectedPath("cuda", "runtime-cache", "active-runtime-and-qualification"),
    "/opt/fullmag/shared-cargo": ProtectedPath("cargo", "dependency", "all-sharing-groups"),
    "/opt/fullmag/shared-backend": ProtectedPath("backend", "package", "all-generations-and-hardlinks"),
})


@dataclass(frozen=True)
class WriterLease:
    writer_id: str
    attempt: str
    phase: str
    root: str
    project: str
    volume: str
    helper_id: str


@dataclass(frozen=True)
class WriterReceipt:
    writer_id: str
    attempt: str
    outcome: str
    receipt_path: str
    sha256: str


def begin_write(spec, attempt, grant):
    """Bind the existing durable marker to its exact attempt and helper."""
    if (not isinstance(spec, WriterSpec) or CONTROL_WRITERS.get(spec.phase) != spec
            or not isinstance(attempt, str) or not re.fullmatch("[a-f0-9]{32}", attempt)
            or not isinstance(grant, dict) or grant.get("lease_ready") is not True):
        raise ValueError("Unregistered writer or missing durable grant")
    receipt = grant.get("receipt")
    helper_id = grant.get("helper_container_id")
    root = spec.subpath.format(attempt=attempt)
    if (not isinstance(receipt, dict) or grant.get("root") != root
            or receipt.get("schema") != "fullmag.docker-build-operation.v1"
            or receipt.get("phase") != spec.phase or receipt.get("attempt") != attempt
            or receipt.get("state") != "starting"
            or receipt.get("helper_container") != "fullmag-control-" + attempt
            or not isinstance(helper_id, str) or not re.fullmatch("[a-f0-9]{64}", helper_id)
            or not all(isinstance(receipt.get(key), str) and receipt[key]
                       for key in ("compose_project", "control_volume"))):
        raise ValueError("Writer grant differs from pinned control operation")
    return WriterLease(spec.writer_id, attempt, spec.phase, root, receipt["compose_project"],
                       receipt["control_volume"], helper_id)


def finish_write(lease, outcome, inventory):
    """Project a verified terminal record without changing its v1 schema."""
    if (not isinstance(lease, WriterLease) or not isinstance(inventory, dict)
            or outcome not in ("succeeded", "failed-confirmed")
            or inventory.get("state") != outcome or inventory.get("attempt") != lease.attempt
            or inventory.get("schema") != "fullmag.docker-build-operation.v1"
            or inventory.get("phase") != lease.phase or inventory.get("compose_project") != lease.project
            or inventory.get("control_volume") != lease.volume
            or inventory.get("helper_container") != "fullmag-control-" + lease.attempt):
        raise ValueError("Terminal evidence differs from the writer lease")
    raw = json.dumps(inventory, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode() + b"\n"
    if len(raw) > MAX_DOCUMENT_BYTES:
        raise ValueError("Writer terminal exceeds the control document budget")
    return WriterReceipt(lease.writer_id, lease.attempt, outcome, lease.root + "/terminal.json",
                         hashlib.sha256(raw).hexdigest())


# Known target producers and readers, including profiles outside daily DEV.
# Classification only. The CI test checks target values within these sources too.
TARGET_SOURCES = frozenset("""
docker/all-in-one/backend_dev.py docker/all-in-one/backend_compiler_cache.py
docker/all-in-one/Dockerfile.backend scripts/verify_project_python_runtime.py
scripts/local_runner/build_entrypoint.py scripts/docker_dev.py scripts/hash_llg_rk45_runtime_sources.py
scripts/run_rkky_qualification.py scripts/verify_project_api_runtime.py scripts/rust/cargo_target_guard.rs
scripts/verify_session_persistence.py scripts/verify_project_entrypoint_runtime.py
scripts/verify_spin_transport_authoring_parameter_parity.py scripts/ci/run_fem_positive_mass_contract.py
scripts/ci/run_quadratic_response.py scripts/run_mtj_qualification.py
scripts/fullmag_storage.py
scripts/build_desktop_linux_podman.sh scripts/build_installer_linux_podman.sh
scripts/run_desktop_linux_podman.sh
scripts/test_desktop_linux_podman.sh scripts/podman_desktop_common.sh
scripts/docker_claimed_runtime_checks.py scripts/docker_authoring_contract_checks.py
scripts/docker_qa_target.py scripts/check_analyze_models.py
scripts/export_fem_gpu_runtime.sh scripts/windows/run_fullmag_docker.ps1 scripts/make_storage_shell.sh
scripts/verify_accepted_fem_preparation_runtime.py scripts/just_storage_shell.sh
scripts/verify_project_active_run_runtime.py scripts/windows/run_fullmag.ps1
scripts/windows/run_fullmag_wsl.ps1 scripts/windows/build_windows_msi.ps1
""".split())
_TARGET_NAMES = frozenset("""
direct spin-transport-parity fdm-m2-interface fdm-multilayer-demag-contract
fdm-physics-graph-runtime fdm-prescribed-sot fdm-relaxation-qualification-release
fdm-relaxation-qualification-smoke fdm-slonczewski fdm-zhangli fem-m2-3d fem-mesh-abi
fem-mesh-runner-abi fem-physics-graph-runtime fem-prescribed-sot-runner fem-solved-current-oersted
fem-solver-trace-contract fem-sot-common-limit fem-sot-integrators fem-sot-trajectory
fem-steady-transport fem-steady-transport-stage-cache fem-stt fem-stt-runner $rustc_identity
$TargetKey ${FULLMAG_MANAGED_FEM_BUILD_CACHE_KEY
""".split())
_TARGET_PATHS = frozenset({
    "/build/workspace/.fullmag-build/cargo-targets/direct",
    "/workspace/.fullmag-build/cargo-targets/direct",
    "/workspace/.fullmag-build/cargo-targets/$TargetKey",
    "/workspace/.fullmag-build/cargo-targets/$TargetKey/mesh-tests",
    "/tmp/fullmag-zfn2-build/cargo-targets/spin-transport-parity",
    "/build/verification/authoring-contracts/target",
    "/opt/fullmag-podman/cargo-target",
    "/workspace/target/frozen-spins-fem-gpu",
    ".fullmag/codex-target",
})


def unknown_cargo_targets(source):
    """Find new explicit paths, including shell commands embedded in Python."""
    unknown = set(re.findall(r"cargo-targets/([\w.$\{-]+)", source)) - _TARGET_NAMES
    for target in re.findall(
            r"""(?:(?:CARGO_TARGET_DIR|PODMAN_DESKTOP_CONTAINER_TARGET_DIR)["']?\]?\s*(?:=|:)\s*|--target-dir(?:\s+|=))["']?([./][\w.$/-]*)""",
            source):
        if target not in _TARGET_PATHS:
            unknown.add(target)
    return unknown
