"""Hybrid Local-UI + Remote PCSS Compute ("Remote Engine") Python DSL API.

Provides:
- :data:`COMPUTE_STAGE_CATALOG`: canonical 19 Fullmag compute stage kinds grouped into
  4 families (matching ``/v2/platform/microlab/remote-engine/catalog``).
- :class:`StageRoutingPolicy`: portable, secret-free stage routing policy serializable
  into ``.fms`` projects and canonical Python scripts.
- :class:`MicroLabRemoteEngine` / :func:`remote_engine`: context-managed client for
  allocating persistent PCSS Reserved Engines (``30 min – 7 days``, ``00:30:00`` –
  ``168:00:00``), planning multi-stage hybrid DAG handoffs, and launching hybrid runs
  through the local Fullmag host's trusted ``/v2/platform/microlab/remote-engine/*``
  bridge.

MicroLab integration is strictly opt-in and fails closed: forced GPU execution never
falls back silently to CPU partitions or local CPU/GPU.
"""
from __future__ import annotations

import os
import re
from copy import deepcopy
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Mapping, Optional, Sequence
from urllib.parse import urlsplit
from uuid import UUID, uuid4

from fullmag.client import resolve_url
from fullmag.client._transport import HttpTransport, is_loopback_host, normalize_base_url
from fullmag.client.errors import ApiError, FullmagConnectionError
from fullmag.model.compute_resources import (
    ComputeResources, ComputeTarget, CpuResources, DistributedResources, MemoryReservation,
)

from .microlab_cpu_mpi import _canonical, _valid_topology
from .microlab_pool import (
    CPU_ONLY_PARTITIONS,
    MICROLAB_CLI_TOKEN_ENV,
    MICROLAB_SESSION_ENV,
    SESSION_HEADER,
    VALID_DEVICES,
    VALID_PARTITIONS,
    ExecutionLaneViolationError,
    MicroLabAuthenticationError,
    MicroLabDisabledError,
    MicroLabPoolError,
    _validate_positive_int,
    _validate_time_limit,
)

__all__ = [
    "COMPUTE_STAGE_CATALOG",
    "PIPELINE_INPUT_NODE_KINDS",
    "VALID_ENGINE_TARGETS",
    "VALID_LOCAL_LANES",
    "VALID_TRANSFER_MODES",
    "MicroLabRemoteEngine",
    "StageRoutingPolicy",
    "parse_reserved_duration_minutes",
    "remote_engine",
]

VALID_ENGINE_TARGETS = frozenset({"local", "pcss_reserved", "pcss_per_compute"})
VALID_LOCAL_LANES = frozenset({"auto", "fdm_cpu", "fdm_gpu", "fem_cpu", "fem_gpu"})
VALID_TRANSFER_MODES = frozenset({"smart_sync", "full_mirror"})
MIN_RESERVED_MINUTES = 30
MAX_RESERVED_MINUTES = 7 * 24 * 60  # 10_080 min = 7 days (168:00:00)

#: Canonical 19 compute stage definitions matching Rust's ComputeStageRoutingCatalog.
COMPUTE_STAGE_CATALOG: tuple[dict[str, Any], ...] = (
    # Group 1: Domain, Mesh & Auxiliary Solvers (4)
    {
        "stage_kind": "mesh",
        "display_name": "Mesh Build (FEM / FDM)",
        "group_id": "domain_mesh_aux",
        "supports_pool": False,
        "recommended_hybrid_target": "local",
    },
    {
        "stage_kind": "antenna_field_solve",
        "display_name": "Antenna Field Solve",
        "group_id": "domain_mesh_aux",
        "supports_pool": False,
        "recommended_hybrid_target": "local",
    },
    {
        "stage_kind": "compute_fields",
        "display_name": "Compute Fields",
        "group_id": "domain_mesh_aux",
        "supports_pool": False,
        "recommended_hybrid_target": "local",
    },
    {
        "stage_kind": "compute_energies",
        "display_name": "Compute Energies",
        "group_id": "domain_mesh_aux",
        "supports_pool": False,
        "recommended_hybrid_target": "local",
    },
    # Group 2: Equilibrium & Time-Domain (3)
    {
        "stage_kind": "relax",
        "display_name": "Relax / Equilibrium",
        "group_id": "equilibrium_time",
        "supports_pool": False,
        "recommended_hybrid_target": "local",
    },
    {
        "stage_kind": "run",
        "display_name": "Time Evolution (Run)",
        "group_id": "equilibrium_time",
        "supports_pool": False,
        "recommended_hybrid_target": "pcss_reserved",
    },
    {
        "stage_kind": "fft_response",
        "display_name": "FFT Response",
        "group_id": "equilibrium_time",
        "supports_pool": False,
        "recommended_hybrid_target": "local",
    },
    # Group 3: Spectral, Modal & Nonlinear (7)
    {
        "stage_kind": "eigenmodes",
        "display_name": "Eigenmodes (Modal)",
        "group_id": "spectral_modal_nonlinear",
        "supports_pool": True,
        "recommended_hybrid_target": "pcss_per_compute",
    },
    {
        "stage_kind": "frequency_response",
        "display_name": "Frequency Response (FMR)",
        "group_id": "spectral_modal_nonlinear",
        "supports_pool": True,
        "recommended_hybrid_target": "pcss_per_compute",
    },
    {
        "stage_kind": "nonlinear_frequency_response",
        "display_name": "Nonlinear Frequency Response (PALC)",
        "group_id": "spectral_modal_nonlinear",
        "supports_pool": True,
        "recommended_hybrid_target": "pcss_per_compute",
    },
    {
        "stage_kind": "nonlinear_dispersion",
        "display_name": "Nonlinear Dispersion",
        "group_id": "spectral_modal_nonlinear",
        "supports_pool": True,
        "recommended_hybrid_target": "pcss_per_compute",
    },
    {
        "stage_kind": "floquet_stability",
        "display_name": "Floquet Stability",
        "group_id": "spectral_modal_nonlinear",
        "supports_pool": True,
        "recommended_hybrid_target": "pcss_per_compute",
    },
    {
        "stage_kind": "dispersive_nep",
        "display_name": "Dispersive NEP",
        "group_id": "spectral_modal_nonlinear",
        "supports_pool": True,
        "recommended_hybrid_target": "pcss_per_compute",
    },
    {
        "stage_kind": "nonlinear_auto_oscillator",
        "display_name": "Nonlinear Auto-Oscillator",
        "group_id": "spectral_modal_nonlinear",
        "supports_pool": True,
        "recommended_hybrid_target": "pcss_per_compute",
    },
    # Group 4: Sweeps & Macro Loops (5)
    {
        "stage_kind": "hysteresis",
        "display_name": "Hysteresis Loop",
        "group_id": "sweeps_macro",
        "supports_pool": False,
        "recommended_hybrid_target": "pcss_reserved",
    },
    {
        "stage_kind": "iv_sweep",
        "display_name": "I-V Sweep",
        "group_id": "sweeps_macro",
        "supports_pool": True,
        "recommended_hybrid_target": "pcss_per_compute",
    },
    {
        "stage_kind": "bias_current_sweep",
        "display_name": "Bias Current Sweep",
        "group_id": "sweeps_macro",
        "supports_pool": True,
        "recommended_hybrid_target": "pcss_per_compute",
    },
    {
        "stage_kind": "rf_frequency_sweep",
        "display_name": "RF Frequency Sweep",
        "group_id": "sweeps_macro",
        "supports_pool": True,
        "recommended_hybrid_target": "pcss_per_compute",
    },
    {
        "stage_kind": "parameter_sweep",
        "display_name": "Parameter Sweep (Batch)",
        "group_id": "sweeps_macro",
        "supports_pool": True,
        "recommended_hybrid_target": "pcss_per_compute",
    },
)

#: Canonical 14 pipeline input / state I/O nodes that travel with their target compute stage.
PIPELINE_INPUT_NODE_KINDS: frozenset[str] = frozenset(
    {
        "set_field",
        "set_current",
        "set_transport_current",
        "set_spin_torque_enabled",
        "add_field_drive",
        "add_mask_field_drive",
        "update_mask_field_drive",
        "remove_field_drive",
        "table_autosave",
        "autosave",
        "change_device",
        "save_state",
        "load_state",
        "export",
    }
)

_CANONICAL_STAGE_KINDS: frozenset[str] = frozenset(
    entry["stage_kind"] for entry in COMPUTE_STAGE_CATALOG
)
_SHORT_DUR_RE = re.compile(r"^\s*(\d+)\s*([mhd])\s*$", re.IGNORECASE)
_HMS_DUR_RE = re.compile(r"^\s*(\d{1,3}):([0-5]\d):([0-5]\d)\s*$")


def parse_reserved_duration_minutes(value: int | str) -> int:
    """Parse a Reserved Engine duration (30 minutes to 7 days / ``168:00:00``).

    Accepts integer minutes, shorthand strings (``"30m"``, ``"4h"``, ``"3d"``, ``"7d"``),
    or Slurm ``"HH:MM:SS"`` strings (e.g. ``"00:30:00"``, ``"168:00:00"``).
    """
    if isinstance(value, bool):
        raise ValueError("reserved_duration cannot be a boolean.")
    if isinstance(value, int):
        minutes = value
    elif isinstance(value, str):
        short = _SHORT_DUR_RE.match(value)
        if short:
            qty = int(short.group(1))
            unit = short.group(2).lower()
            minutes = qty if unit == "m" else qty * 60 if unit == "h" else qty * 24 * 60
        else:
            hms = _HMS_DUR_RE.match(value)
            if not hms:
                raise ValueError(
                    f"reserved_duration must be minutes, '<N>m|h|d', or 'HH:MM:SS'; got {value!r}"
                )
            h, m, s = int(hms.group(1)), int(hms.group(2)), int(hms.group(3))
            if s != 0:
                raise ValueError("reserved_duration seconds must be 00 (minute granularity).")
            minutes = h * 60 + m
    else:
        raise ValueError(f"Unsupported reserved_duration type: {type(value).__name__}")

    if not (MIN_RESERVED_MINUTES <= minutes <= MAX_RESERVED_MINUTES):
        raise ValueError(
            f"reserved_duration must be between {MIN_RESERVED_MINUTES} minutes (30m) "
            f"and {MAX_RESERVED_MINUTES} minutes (7d / 168:00:00); got {minutes} minutes."
        )
    return minutes


def _minutes_to_hms(minutes: int) -> str:
    return f"{minutes // 60:02d}:{minutes % 60:02d}:00"


@dataclass
class StageRoutingPolicy:
    """Portable, secret-free multi-stage compute routing policy.

    Safe to store in ``.fms`` project archives and canonical Python exports:
    never holds CLI tokens, JWTs, Slurm job IDs, or PCSS grant identifiers.
    """

    default: str = "local"
    local_lane: str = "auto"
    transfer_mode: str = "smart_sync"
    stage_kind_routes: dict[str, str] = field(default_factory=dict)
    stage_overrides: dict[str, str] = field(default_factory=dict)

    def __post_init__(self) -> None:
        self.default = self.default.strip().lower()
        if self.default not in VALID_ENGINE_TARGETS:
            raise ValueError(
                f"default target must be one of {sorted(VALID_ENGINE_TARGETS)}, got {self.default!r}"
            )
        self.local_lane = self.local_lane.strip().lower()
        if self.local_lane not in VALID_LOCAL_LANES:
            raise ValueError(
                f"local_lane must be one of {sorted(VALID_LOCAL_LANES)}, got {self.local_lane!r}"
            )
        self.transfer_mode = self.transfer_mode.strip().lower()
        if self.transfer_mode not in VALID_TRANSFER_MODES:
            raise ValueError(
                f"transfer_mode must be one of {sorted(VALID_TRANSFER_MODES)}, got {self.transfer_mode!r}"
            )
        normalized_kinds: dict[str, str] = {}
        for kind, target in self.stage_kind_routes.items():
            k = kind.strip().lower()
            t = target.strip().lower()
            if k not in _CANONICAL_STAGE_KINDS:
                raise ValueError(
                    f"Unknown compute stage kind {kind!r}; expected one of {sorted(_CANONICAL_STAGE_KINDS)}"
                )
            if t not in VALID_ENGINE_TARGETS:
                raise ValueError(
                    f"Invalid target {target!r} for stage kind {kind!r}"
                )
            normalized_kinds[k] = t
        self.stage_kind_routes = normalized_kinds

        normalized_overrides: dict[str, str] = {}
        for stage_id, target in self.stage_overrides.items():
            sid = stage_id.strip()
            t = target.strip().lower()
            if not sid:
                raise ValueError("stage_overrides keys must be non-empty stage IDs.")
            if t not in VALID_ENGINE_TARGETS:
                raise ValueError(
                    f"Invalid target {target!r} for stage override {stage_id!r}"
                )
            normalized_overrides[sid] = t
        self.stage_overrides = normalized_overrides

    def resolve(self, stage_kind: str, stage_id: Optional[str] = None) -> str:
        """Resolve effective execution target for a stage instance."""
        if stage_id and stage_id in self.stage_overrides:
            return self.stage_overrides[stage_id]
        key = stage_kind.strip().lower()
        if key in self.stage_kind_routes:
            return self.stage_kind_routes[key]
        return self.default

    @classmethod
    def hybrid_spectral(cls) -> "StageRoutingPolicy":
        """Preset: keep mesh/relax/fields local, route heavy dynamics/spectra/sweeps to PCSS."""
        return cls(
            default="local",
            local_lane="auto",
            transfer_mode="smart_sync",
            stage_kind_routes={
                entry["stage_kind"]: entry["recommended_hybrid_target"]
                for entry in COMPUTE_STAGE_CATALOG
            },
        )

    def complete_stage_kind_routes(self) -> dict[str, str]:
        """Return total map across all 19 canonical stage kinds."""
        return {
            entry["stage_kind"]: self.stage_kind_routes.get(entry["stage_kind"], self.default)
            for entry in COMPUTE_STAGE_CATALOG
        }

    def to_dict(self) -> dict[str, Any]:
        return {
            "default_target": self.default,
            "local_lane": self.local_lane,
            "transfer_mode": self.transfer_mode,
            "stage_kind_routes": self.complete_stage_kind_routes(),
            "stage_overrides": dict(self.stage_overrides),
        }

    @classmethod
    def from_dict(cls, payload: Mapping[str, Any]) -> "StageRoutingPolicy":
        return cls(
            default=str(payload.get("default_target", payload.get("default", "local"))),
            local_lane=str(payload.get("local_lane", "auto")),
            transfer_mode=str(payload.get("transfer_mode", "smart_sync")),
            stage_kind_routes=dict(payload.get("stage_kind_routes", {})),
            stage_overrides=dict(payload.get("stage_overrides", {})),
        )

    def to_python_code(self) -> str:
        """Render a canonical, editable Python DSL declaration for this routing policy."""
        custom_routes = {
            k: v for k, v in sorted(self.stage_kind_routes.items()) if v != self.default
        }
        lines = [
            "routing = fm.StageRoutingPolicy(",
            f'    default="{self.default}",',
            f'    local_lane="{self.local_lane}",',
            f'    transfer_mode="{self.transfer_mode}",',
            f"    stage_kind_routes={custom_routes!r},",
            f"    stage_overrides={dict(sorted(self.stage_overrides.items()))!r},",
            ")",
        ]
        return "\n".join(lines)


@dataclass
class MicroLabRemoteEngine:
    """Context-managed client for Fullmag Hybrid Local-UI + Remote PCSS Compute."""

    routing: StageRoutingPolicy = field(default_factory=StageRoutingPolicy.hybrid_spectral)
    project_id: Optional[int] = None
    partition: Optional[str] = None
    device: str = "auto"
    num_cpus: int = 10
    memory_gb: int = 32
    cpu_mpi: Optional[Mapping[str, Any]] = None
    reserved_duration: int | str = "04:00:00"
    idle_auto_release_minutes: int = 60
    pool_max_workers: int = 4
    per_compute_time_limit: str = "02:00:00"
    failure_policy: str = "continue_independent"
    share_reservation_across_projects: bool = True
    non_blocking_per_compute: bool = True
    output_directory: Optional[str] = None
    auto_reserve: bool = False
    release_on_exit: bool = False
    reservation_name: str = "fullmag-remote-engine"
    workspace_project_id: Optional[str] = None
    local_api_url: Optional[str] = None
    local_api_token: Optional[str] = None
    session_handle: Optional[str] = field(default=None, repr=False)
    cli_token: Optional[str] = field(default=None, repr=False)
    request_timeout_s: float = 30.0
    # Optional, non-secret metadata for MicroLab activity logs.
    client_context: Optional[Mapping[str, Any]] = field(default=None, repr=False)

    _transport: Optional[HttpTransport] = field(default=None, init=False, repr=False)
    _resolved_handle: Optional[str] = field(default=None, init=False, repr=False)
    _synced_policy: Optional[dict[str, Any]] = field(default=None, init=False, repr=False)
    _active_reservation: Optional[dict[str, Any]] = field(default=None, init=False, repr=False)

    def __post_init__(self) -> None:
        self.device = self.device.strip().lower()
        if self.device not in VALID_DEVICES:
            raise ValueError(
                f"device must be one of {sorted(VALID_DEVICES)}, got {self.device!r}"
            )
        if self.partition is None:
            self.partition = "standard" if self.device == "cpu" else "proxima"
        else:
            self.partition = self.partition.strip().lower()
        if self.partition not in VALID_PARTITIONS:
            raise ValueError(
                f"partition must be one of {sorted(VALID_PARTITIONS)}, got {self.partition!r}"
            )
        if self.device == "gpu" and self.partition in CPU_ONLY_PARTITIONS:
            raise ExecutionLaneViolationError(
                f"Forced device='gpu' cannot run on CPU-only partition {self.partition!r}. "
                "Use partition='proxima' or device='auto'/'cpu'."
            )
        if self.device == "cpu" and self.partition == "proxima":
            raise ExecutionLaneViolationError("CPU only requires 'standard' or 'proxima-cpu'.")
        if self.project_id is not None:
            _validate_positive_int("project_id", self.project_id)
        _validate_positive_int("num_cpus", self.num_cpus)
        _validate_positive_int("memory_gb", self.memory_gb)
        _validate_positive_int("pool_max_workers", self.pool_max_workers)
        if self.cpu_mpi is None and not 10 <= self.num_cpus <= 128:
            raise ValueError("num_cpus must be between 10 and 128 for PCSS reservations.")
        if not 24 <= self.memory_gb <= 1024:
            raise ValueError("memory_gb must be between 24 and 1024 for PCSS reservations.")
        if self.pool_max_workers > 32:
            raise ValueError("pool_max_workers must be between 1 and 32.")
        if self.cpu_mpi is not None:
            if not isinstance(self.cpu_mpi, Mapping):
                raise ValueError("cpu_mpi must be an object.")
            self.cpu_mpi = dict(self.cpu_mpi)
            self.cpu_mpi_allocation()
        self.reserved_duration_minutes = parse_reserved_duration_minutes(self.reserved_duration)
        self.per_compute_time_limit = _validate_time_limit(self.per_compute_time_limit)
        if tuple(map(int, self.per_compute_time_limit.split(":"))) > (168, 0, 0):
            raise ValueError("per_compute_time_limit cannot exceed 168:00:00.")
        if self.idle_auto_release_minutes < 0 or self.idle_auto_release_minutes > MAX_RESERVED_MINUTES:
            raise ValueError("idle_auto_release_minutes must be between 0 and 10080 (7 days).")

    def cpu_mpi_allocation(self) -> Optional[dict[str, Any]]:
        """Derive the MicroLab allocation from CPU solver cores per node."""
        from .microlab_cpu_mpi import _MODES

        mpi = self.cpu_mpi
        if mpi is None:
            return None
        if (not isinstance(mpi, Mapping) or set(mpi) - {"nodes", "ranks_per_node", "fabric", "mode"}
                or not {"nodes", "ranks_per_node", "fabric"} <= set(mpi)
                or ("mode" in mpi and mpi["mode"] not in _MODES)
                or not _valid_topology(mpi["nodes"], mpi["ranks_per_node"])
                or mpi["fabric"] != "infiniband_required"):
            raise ValueError("cpu_mpi requires 1–15 nodes and one rank per node; two ranks are supported only on 2 or 3 nodes.")
        if self.device != "cpu" or self.partition not in CPU_ONLY_PARTITIONS:
            raise ExecutionLaneViolationError("CPU MPI requires device='cpu' and a CPU partition.")
        r = mpi["ranks_per_node"]
        if (type(self.num_cpus) is not int or not 6 <= self.num_cpus <= 124
                or self.num_cpus % r or type(self.memory_gb) is not int
                or not 24 <= self.memory_gb <= 1024):
            raise ValueError("CPU MPI requires 6–124 solver CPUs per node divisible by ranks_per_node, plus 4 service CPUs, and 24–1024 GiB per node.")
        return dict(schema="fullmag.microlab.cpu_mpi.v1", fabric=mpi["fabric"],
                    nodes=mpi["nodes"], ranks_per_node=r, threads_per_rank=self.num_cpus // r,
                    memory_mib_per_node=self.memory_gb * 1024)

    def cpu_mpi_resources(self, *, pool_id: str) -> ComputeResources:
        """Build the portable Study request for this allocation, without submitting work.

        The pool ID is an explicit compute target, never a project or a reservation ID.
        Study RAM is the total across all ranks. Service CPUs are outside the solver budget.
        """
        allocation = self.cpu_mpi_allocation()
        if allocation is None:
            raise ValueError("Configure cpu_mpi before creating distributed study resources.")
        nodes = allocation["nodes"]
        ranks = allocation["ranks_per_node"]
        threads = allocation["threads_per_rank"]
        return ComputeResources(
            target=ComputeTarget(kind="pool", id=pool_id),
            cpu=CpuResources(threads=threads),
            parallelism=DistributedResources(
                ranks=nodes * ranks, ranks_per_node=ranks, threads_per_rank=threads,
            ),
            ram=MemoryReservation(reservation_bytes=nodes * allocation["memory_mib_per_node"] * 1024**2),
        )

    def _require_legacy_worker(self) -> None:
        if self.cpu_mpi_allocation() is not None:
            raise MicroLabPoolError(
                "This Remote Engine worker does not support CPU MPI. Select a single-node policy "
                "or use an explicitly supported CPU MPI workflow.")

    def __enter__(self) -> "MicroLabRemoteEngine":
        if self.auto_reserve:
            self._require_legacy_worker()
        base_url = normalize_base_url(resolve_url(self.local_api_url))
        parsed = urlsplit(base_url)
        if not is_loopback_host(parsed.hostname) or parsed.username is not None or parsed.password is not None:
            raise MicroLabDisabledError(
                "MicroLabRemoteEngine must target a local loopback Fullmag host."
            )
        self._transport = HttpTransport(
            base_url=base_url,
            token=self.local_api_token,
            timeout=self.request_timeout_s,
            retry_budget_s=min(self.request_timeout_s, 5.0),
        )
        try:
            self._resolved_handle = self._authenticate()
            self.sync_policy()
            if self.auto_reserve:
                self.reserve()
            return self
        except BaseException:
            self._transport.close()
            self._transport = None
            self._resolved_handle = None
            self._synced_policy = None
            raise

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        try:
            if self.release_on_exit and self._active_reservation is not None:
                res_id = self._active_reservation.get("reservation_id")
                if isinstance(res_id, str) and res_id:
                    self.release_reservation(res_id)
        finally:
            if self._transport is not None:
                self._transport.close()
                self._transport = None
            self._resolved_handle = None
            self._synced_policy = None

    def _require_transport(self) -> HttpTransport:
        if self._transport is None:
            raise MicroLabPoolError(
                "MicroLabRemoteEngine must be entered (`with fm.remote_engine(...) as engine:`) first."
            )
        return self._transport

    def _headers(self) -> dict[str, str]:
        if not self._resolved_handle:
            raise MicroLabAuthenticationError("No active MicroLab session handle.")
        return {SESSION_HEADER: self._resolved_handle}

    def _authenticate(self) -> str:
        transport = self._require_transport()
        explicit = (self.session_handle or os.environ.get(MICROLAB_SESSION_ENV) or "").strip()
        if explicit:
            return explicit
        cli_tok = (self.cli_token or os.environ.get(MICROLAB_CLI_TOKEN_ENV) or "").strip()
        origin = urlsplit(transport.base_url)
        try:
            response = transport.request(
                "POST", "/v2/platform/microlab/session",
                json_body={"cli_token": cli_tok} if cli_tok else {"device_login": True},
                headers=None if cli_tok else {
                    "Origin": f"{origin.scheme}://{origin.netloc}",
                    "Sec-Fetch-Site": "same-origin",
                },
            )
            payload = response.json()
        except (ApiError, FullmagConnectionError, ValueError) as err:
            raise MicroLabAuthenticationError("MicroLab authentication failed.") from err
        handle = payload.get("session_handle") if isinstance(payload, dict) else None
        if not isinstance(handle, str) or not handle.strip():
            raise MicroLabAuthenticationError(
                "No signed-in MicroLab session on the local Fullmag host. Sign in via Control Room "
                "or pass session_handle / cli_token."
            )
        return handle.strip()

    def _request_json(self, method: str, path: str, **kwargs: Any) -> dict[str, Any]:
        response = self._require_transport().request(method, path, **kwargs)
        payload = response.json()
        if not isinstance(payload, dict):
            raise MicroLabPoolError("Remote Engine expected a JSON object.")
        return payload

    def catalog(self) -> dict[str, Any]:
        """Fetch the server's canonical 19-stage ComputeStageRoutingCatalog."""
        return self._request_json("GET", "/v2/platform/microlab/remote-engine/catalog")

    def state(self) -> dict[str, Any]:
        """Fetch current Remote Engine coordinator state, reservations, runs, and cache stats."""
        return self._request_json(
            "GET",
            "/v2/platform/microlab/remote-engine/state",
            headers=self._headers(),
        )

    def sync_policy(self) -> dict[str, Any]:
        """Persist ``self.routing`` and PCSS defaults to the local HybridEngineCoordinator."""
        self._synced_policy = None
        self.cpu_mpi_allocation()
        payload = {
            **self.routing.to_dict(),
            "pcss_defaults": {
                **({"project_id": self.project_id} if self.project_id is not None else {}),
                "partition": self.partition,
                "requested_device": self.device,
                "num_cpus": self.num_cpus,
                "memory_gb": self.memory_gb,
                **({"cpu_mpi": dict(self.cpu_mpi)} if self.cpu_mpi is not None else {}),
                "reserved_duration_minutes": self.reserved_duration_minutes,
                "idle_auto_release_minutes": self.idle_auto_release_minutes,
                "pool_max_workers": self.pool_max_workers,
                "per_compute_time_limit": self.per_compute_time_limit,
                "failure_policy": self.failure_policy,
                "share_reservation_across_projects": self.share_reservation_across_projects,
                "non_blocking_per_compute": self.non_blocking_per_compute,
                **(
                    {"output_directory": self.output_directory}
                    if self.output_directory
                    else {}
                ),
            },
        }
        if self.workspace_project_id:
            payload["stage_override_session_id"] = self.workspace_project_id
        response = self._request_json(
            "PUT",
            "/v2/platform/microlab/remote-engine/policy",
            json_body=payload,
            headers=self._headers(),
        )

        policy = response.get("policy")
        if self.workspace_project_id:
            scoped = response.get("session_policies")
            policy = scoped.get(self.workspace_project_id) if isinstance(scoped, dict) else None
            if not isinstance(policy, dict) or policy.get("stage_override_session_id") != self.workspace_project_id:
                raise MicroLabPoolError("Missing or incompatible Compute Engine session policy.")
        if not isinstance(policy, dict):
            raise MicroLabPoolError("Missing Compute Engine policy.")
        if self.cpu_mpi_allocation() is not None:
            defaults = policy.get("pcss_defaults")
            expected = payload["pcss_defaults"]
            if not isinstance(defaults, dict) or any(
                _canonical(defaults.get(k)) != _canonical(expected.get(k))
                for k in ("project_id", "cpu_mpi", "partition", "requested_device", "num_cpus", "memory_gb")
            ):
                raise MicroLabPoolError("MicroLab returned an incompatible CPU MPI policy.")
        self._synced_policy = deepcopy(policy)
        return response

    def compute(
        self, problem: Any, *, engine: str, steps: int, result: str, checkpoint: str | Path,
        timeout_s: float = 900, poll_interval_s: float = 5, reconcile: bool = False,
    ) -> dict[str, Any]:
        """Run or resume an on-demand CPU MPI time evolution through MicroLab.

        The worker supports the qualified CPU MPI model contract.
        Select result="summary" for the receipt or result="fields" to include
        verified final magnetization, trajectory and rank data under "outputs"
        on success. A failed transfer can be retried with mpi_outputs using
        the original problem and checkpoint. Neither option creates a Zarr.
        Use a new private checkpoint directory for each independent run. After
        a timeout, call again with the same directory and unchanged problem.
        The wait limit bounds polling, not the Slurm allocation or an in-flight
        HTTP call. Default recovery only queries status. After inspecting the
        queue, reconcile=True permits replaying the same request IDs against
        MicroLab's idempotency checks if delivery could not be confirmed.
        """
        from .remote_engine_mpi import compute

        return compute(self, problem, engine, steps, result, Path(checkpoint), timeout_s, poll_interval_s, reconcile)

    def mpi_outputs(self, problem: Any, *, checkpoint: str | Path) -> dict[str, Any]:
        """Read a completed Solve's final field and tables without reserving or replaying it.

        Pass the original model and its individual compute checkpoint. The returned
        ids array indexes global FDM cells or magnetic FEM vertices, and m has
        shape (len(ids), 3). The trajectory and resources arrays include named
        columns in trajectory_columns and resource_columns. This requires a
        MicroLab worker that signed the output manifest at completion.
        """
        from .remote_engine_mpi_outputs import fetch

        return fetch(self, problem, Path(checkpoint))

    def mpi_reservation(
        self, *, mode: str, checkpoint: str | Path, duration: int | str | None = None, model_version: int | None = None,
    ):
        """Open one reusable CPU MPI worker through the MicroLab queue.

        pcss_reserved and pcss_runner allow a personal allocation. headless,
        remote-controlled, remote and pool require an authorized project.
        Use reserve_microlab_cpu_mpi for a pool with multiple workers.

        Keep the checkpoint on a private local filesystem. Each solve needs its
        own checkpoint. An unconfirmed solve keeps the allocation for recovery.
        """
        from .remote_engine_mpi_session import MpiReservation

        return MpiReservation(self, mode, Path(checkpoint), duration, model_version)

    def reserve(
        self,
        *,
        name: Optional[str] = None,
        duration: Optional[int | str] = None,
        project_id: Optional[int] = None,
        request_id: Optional[str] = None,
    ) -> dict[str, Any]:
        """Allocate a persistent warm PCSS Reserved Engine (`30 min – 7 days`)."""
        self._require_legacy_worker()
        pid = project_id if project_id is not None else self.project_id
        if pid is not None:
            _validate_positive_int("project_id", pid)
        dur_min = (
            parse_reserved_duration_minutes(duration)
            if duration is not None
            else self.reserved_duration_minutes
        )
        body: dict[str, Any] = {
            "request_id": str(uuid4() if request_id is None else UUID(request_id)),
            "name": name or self.reservation_name,
            "project_id": pid,
            "partition": self.partition,
            "requested_device": self.device,
            "num_cpus": self.num_cpus,
            "memory_gb": self.memory_gb,
            "duration_minutes": dur_min,
            "idle_auto_release_minutes": self.idle_auto_release_minutes,
        }
        if self.workspace_project_id:
            body["workspace_project_id"] = self.workspace_project_id
        lease = self._request_json(
            "POST",
            "/v2/platform/microlab/remote-engine/reservations",
            json_body=body,
            headers=self._headers(),
        )
        self._active_reservation = lease
        return lease

    def attach_reservation(
        self, reservation_id: str, *, workspace_project_id: Optional[str] = None
    ) -> dict[str, Any]:
        self._require_legacy_worker()
        body: dict[str, Any] = {"action": "attach"}
        if workspace_project_id:
            body["workspace_project_id"] = workspace_project_id
        lease = self._request_json(
            "POST",
            f"/v2/platform/microlab/remote-engine/reservations/{reservation_id}/control",
            json_body=body,
            headers=self._headers(),
        )
        self._active_reservation = lease
        return lease

    def detach_reservation(self, reservation_id: str) -> dict[str, Any]:
        return self._request_json(
            "POST",
            f"/v2/platform/microlab/remote-engine/reservations/{reservation_id}/control",
            json_body={"action": "detach"},
            headers=self._headers(),
        )

    def release_reservation(self, reservation_id: str) -> dict[str, Any]:
        lease = self._request_json(
            "POST",
            f"/v2/platform/microlab/remote-engine/reservations/{reservation_id}/control",
            json_body={"action": "release"},
            headers=self._headers(),
        )
        if self._active_reservation and self._active_reservation.get("reservation_id") == reservation_id:
            self._active_reservation = None
        return lease

    def plan_stages(
        self,
        stages: Sequence[Mapping[str, Any]],
        *,
        reservation_id: Optional[str] = None,
    ) -> dict[str, Any]:
        """Compute deterministic multi-stage routing, handoffs, transfer estimates, and preflight."""
        allocation = self.cpu_mpi_allocation()
        body: dict[str, Any] = {"stages": [dict(s) for s in stages]}
        if self.workspace_project_id:
            body["workspace_project_id"] = self.workspace_project_id
        rid = reservation_id or (
            self._active_reservation.get("reservation_id") if self._active_reservation else None
        )
        if rid:
            body["reservation_id"] = rid
        response = self._request_json(
            "POST",
            "/v2/platform/microlab/remote-engine/plan",
            json_body=body,
            headers=self._headers(),
        )
        if allocation is not None and _canonical(response.get("cpu_mpi_allocation")) != _canonical(allocation):
            raise MicroLabPoolError("MicroLab returned an incompatible CPU MPI allocation.")
        return response

    def run_current_study(
        self,
        name: str,
        *,
        session_id: str,
        scene_revision: int,
        request_id: Optional[str] = None,
        reservation_id: Optional[str] = None,
    ) -> dict[str, Any]:
        """Run the committed scene with the last acknowledged routing policy.

        Reuse the same request_id when retrying an ambiguous response. Local
        stages are exported by Fullmag from this specific scene revision.
        """
        if not isinstance(session_id, str) or not session_id.strip():
            raise ValueError("A session_id is required.")
        if self.workspace_project_id and self.workspace_project_id != session_id:
            raise ValueError("The study session must match the configured workspace_project_id.")
        if type(scene_revision) is not int or scene_revision < 0:
            raise ValueError("scene_revision must be a non-negative integer.")
        if self._synced_policy is None:
            raise MicroLabPoolError("Call sync_policy() before launching a study.")
        body: dict[str, Any] = {
            "name": name,
            "workspace_project_id": session_id,
            "current_study": {
                "session_id": session_id,
                "scene_revision": scene_revision,
                "request_id": str(uuid4() if request_id is None else UUID(request_id)),
            },
            "expected_policy": deepcopy(self._synced_policy),
        }
        rid = reservation_id or (
            self._active_reservation.get("reservation_id") if self._active_reservation else None
        )
        if rid:
            body["reservation_id"] = rid
        return self._request_json(
            "POST",
            "/v2/platform/microlab/remote-engine/runs",
            json_body=body,
            headers=self._headers(),
        )

    def run_hybrid(
        self,
        name: str,
        stages: Sequence[Mapping[str, Any]],
        *,
        shared_assets: Sequence[Mapping[str, Any]] = (),
        reservation_id: Optional[str] = None,
        transfer_mode: Optional[str] = None,
    ) -> dict[str, Any]:
        """Submit explicit PCSS scripts. For mixed routing use run_current_study()."""
        if self.cpu_mpi_allocation() is not None:
            for stage in stages:
                target = stage.get("target_override") or self.routing.resolve(
                    str(stage.get("stage_kind", "")), str(stage.get("stage_id", "")))
                if target != "local":
                    self._require_legacy_worker()
        if transfer_mode is not None and transfer_mode not in VALID_TRANSFER_MODES:
            raise ValueError("Temporary workers require a complete local result copy.")
        body: dict[str, Any] = {
            "name": name,
            "stages": [dict(s) for s in stages],
            "shared_assets": [dict(a) for a in shared_assets],
            "transfer_mode": transfer_mode or self.routing.transfer_mode,
        }
        if self.project_id is not None:
            body["project_id"] = self.project_id
        if self.workspace_project_id:
            body["workspace_project_id"] = self.workspace_project_id
        if self.output_directory:
            body["output_directory"] = self.output_directory
        rid = reservation_id or (
            self._active_reservation.get("reservation_id") if self._active_reservation else None
        )
        if rid:
            body["reservation_id"] = rid
        return self._request_json(
            "POST",
            "/v2/platform/microlab/remote-engine/runs",
            json_body=body,
            headers=self._headers(),
        )

    def get_run(self, run_id: str) -> dict[str, Any]:
        return self._request_json(
            "GET",
            f"/v2/platform/microlab/remote-engine/runs/{run_id}",
            headers=self._headers(),
        )

    def cancel_run(self, run_id: str) -> dict[str, Any]:
        return self._request_json(
            "POST",
            f"/v2/platform/microlab/remote-engine/runs/{run_id}/control",
            json_body={"action": "cancel"},
            headers=self._headers(),
        )

    def resume_run(self, run_id: str) -> dict[str, Any]:
        return self._request_json(
            "POST",
            f"/v2/platform/microlab/remote-engine/runs/{run_id}/control",
            json_body={"action": "resume_from_failed_stage"},
            headers=self._headers(),
        )


def remote_engine(**kwargs: Any) -> MicroLabRemoteEngine:
    """Create a context-managed :class:`MicroLabRemoteEngine` for hybrid local/PCSS studies."""
    return MicroLabRemoteEngine(**kwargs)
