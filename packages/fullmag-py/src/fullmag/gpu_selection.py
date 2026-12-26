"""Multi-GPU discovery, smart placement recommendations, and reservations (ADR 0090).

Standalone scripts share ``gpu-reservations.v1.json`` using POSIX flock or
Windows byte locks. Live clients use the Control Room server instead.
"""

from __future__ import annotations

import contextlib
import errno
import json
import os
import re
import subprocess
import time
import uuid
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Mapping, Sequence

from fullmag.cuda_device_identity import discover_cuda_device_uuids
from fullmag.model.compute_resources import GpuResources

try:
    import fcntl
except ImportError:  # pragma: no cover - non-POSIX fallback
    fcntl = None  # type: ignore[assignment]

try:
    import msvcrt
except ImportError:  # pragma: no cover - non-Windows
    msvcrt = None  # type: ignore[assignment]

_LEDGER_LOCK_TIMEOUT_S = 5.0
GPU_RESERVATIONS_SCHEMA_V1 = "fullmag.gpu_reservations.v1"
DEFAULT_SESSION_RESERVATION_TTL_MS = 15 * 60 * 1000
MAX_GPU_RESERVATION_TTL_MS = 7 * 24 * 60 * 60 * 1000
_GIB = 1024.0 ** 3
_MIB = 1024 * 1024

_UUID_RE = re.compile(
    r"^gpu-([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$",
    re.IGNORECASE,
)


def normalize_gpu_uuid(raw: str) -> str:
    """Normalize a physical NVIDIA GPU UUID to canonical ``GPU-<lowercase-uuid>``."""
    trimmed = raw.strip()
    match = _UUID_RE.match(trimmed)
    if match is None:
        raise ValueError(
            f"invalid physical GPU UUID {raw!r}; expected canonical 'GPU-<uuid>'"
        )
    return f"GPU-{match.group(1).lower()}"


def _now_unix_ms() -> int:
    return int(time.time() * 1000)


def _local_boot_id() -> str | None:
    try:
        text = Path("/proc/sys/kernel/random/boot_id").read_text(encoding="utf-8").strip()
        return text or None
    except OSError:
        return None


def _local_pid_namespace_id() -> str | None:
    try:
        return os.readlink("/proc/self/ns/pid")
    except OSError:
        return None


def _is_local_pid_alive(pid: int) -> bool:
    if pid <= 0:
        return False
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except OSError:
        # Only ESRCH proves the owner is gone. Otherwise retain it until expiry.
        return True


def _default_reservations_path() -> Path:
    explicit = os.environ.get("FULLMAG_GPU_RESERVATIONS_PATH", "").strip()
    if explicit:
        return Path(explicit)
    state_root = os.environ.get("FULLMAG_STATE_ROOT", "").strip()
    if state_root:
        return Path(state_root) / "runtime" / "gpu-reservations.v1.json"
    storage_root = os.environ.get("FULLMAG_PROJECT_STORAGE_ROOT", "").strip()
    if storage_root:
        return Path(storage_root) / "runtime" / "gpu-reservations.v1.json"
    return Path.home() / ".fullmag" / "runtime" / "gpu-reservations.v1.json"


def _detect_compiled_cuda_architectures() -> tuple[str, ...]:
    for key in (
        "FULLMAG_DEV_CUDA_ARCHITECTURES",
        "FULLMAG_CUDA_ARCHITECTURES",
        "FULLMAG_FDM_CUDA_ARCHITECTURES",
    ):
        raw = os.environ.get(key, "").strip()
        if not raw:
            continue
        targets = [
            token.strip()
            for token in re.split(r"[;,\s]+", raw)
            if token.strip() and token.strip().lower() != "all"
        ]
        if targets:
            return tuple(targets)
    return ()


def check_arch_compatibility(
    major: int, minor: int, compiled_targets: Sequence[str]
) -> tuple[bool, str | None]:
    """Return ``(compatible, reason)`` for a physical GPU against compiled CUDA targets."""
    if not compiled_targets:
        return True, None
    cap = major * 10 + minor
    for raw in compiled_targets:
        token = raw.strip().lower()
        if not token or token == "all":
            return True, None
        if token.endswith("-real"):
            try:
                if int(token[:-5]) == cap:
                    return True, None
            except ValueError:
                continue
        elif token.endswith("-virtual"):
            try:
                if cap >= int(token[:-8]):
                    return True, None
            except ValueError:
                continue
        else:
            try:
                if cap >= int(token):
                    return True, None
            except ValueError:
                continue
    return (
        False,
        f"GPU sm_{major}{minor} is not supported by compiled CUDA targets "
        f"[{', '.join(compiled_targets)}]",
    )


@dataclass(frozen=True)
class GpuDeviceInfo:
    """Live telemetry, architecture compatibility, and reservation state of one GPU."""

    uuid: str
    host_index: int
    cuda_ordinal: int | None
    name: str
    pci_bus_id: str
    compute_capability: str
    memory_total_bytes: int
    memory_free_bytes: int
    memory_used_bytes: int
    utilization_gpu_percent: float
    utilization_memory_percent: float
    temperature_c: float | None
    arch_compatible: bool
    arch_compatibility_reason: str | None
    policy_allowed: bool
    eligibility: str
    eligibility_reason: str
    score: float
    reserved_by_owner_id: str | None = None
    reserved_by_label: str | None = None
    reserved_by_kind: str | None = None

    @property
    def memory_total_gib(self) -> float:
        return self.memory_total_bytes / _GIB

    @property
    def memory_free_gib(self) -> float:
        return self.memory_free_bytes / _GIB

    @property
    def is_available(self) -> bool:
        return self.eligibility in {"available", "reserved_by_current_owner"}

    @classmethod
    def from_api(cls, payload: Mapping[str, Any]) -> "GpuDeviceInfo":
        reservation = payload.get("reservation") or {}
        return cls(
            uuid=str(payload["uuid"]),
            host_index=int(payload.get("host_index", 0)),
            cuda_ordinal=(
                int(payload["cuda_ordinal"])
                if payload.get("cuda_ordinal") is not None
                else None
            ),
            name=str(payload.get("name", "NVIDIA GPU")),
            pci_bus_id=str(payload.get("pci_bus_id", "")),
            compute_capability=str(payload.get("compute_capability", "")),
            memory_total_bytes=int(payload.get("memory_total_bytes", 0)),
            memory_free_bytes=int(payload.get("memory_free_bytes", 0)),
            memory_used_bytes=int(payload.get("memory_used_bytes", 0)),
            utilization_gpu_percent=float(payload.get("utilization_gpu_percent", 0.0)),
            utilization_memory_percent=float(payload.get("utilization_memory_percent", 0.0)),
            temperature_c=(
                float(payload["temperature_c"])
                if payload.get("temperature_c") is not None
                else None
            ),
            arch_compatible=bool(payload.get("arch_compatible", True)),
            arch_compatibility_reason=payload.get("arch_compatibility_reason"),
            policy_allowed=bool(payload.get("policy_allowed", True)),
            eligibility=str(payload.get("eligibility", "available")),
            eligibility_reason=str(payload.get("eligibility_reason", "")),
            score=float(payload.get("score", 0.0)),
            reserved_by_owner_id=reservation.get("owner_id"),
            reserved_by_label=reservation.get("owner_label"),
            reserved_by_kind=reservation.get("owner_kind"),
        )


@dataclass(frozen=True)
class GpuCandidateInfo:
    uuid: str
    host_index: int
    cuda_ordinal: int | None
    name: str
    compute_capability: str
    eligible: bool
    eligibility: str
    reason: str
    score: float

    @classmethod
    def from_api(cls, payload: Mapping[str, Any]) -> "GpuCandidateInfo":
        return cls(
            uuid=str(payload["uuid"]),
            host_index=int(payload.get("host_index", 0)),
            cuda_ordinal=(
                int(payload["cuda_ordinal"])
                if payload.get("cuda_ordinal") is not None
                else None
            ),
            name=str(payload.get("name", "")),
            compute_capability=str(payload.get("compute_capability", "")),
            eligible=bool(payload.get("eligible", False)),
            eligibility=str(payload.get("eligibility", "unavailable")),
            reason=str(payload.get("reason", "")),
            score=float(payload.get("score", 0.0)),
        )


@dataclass(frozen=True)
class GpuRecommendation:
    eligible: bool
    gpu_uuid: str | None
    gpu_name: str | None
    cuda_ordinal: int | None
    selection_reason: str | None
    error_code: str | None
    error_message: str | None
    candidates: tuple[GpuCandidateInfo, ...]

    @classmethod
    def from_api(cls, payload: Mapping[str, Any]) -> "GpuRecommendation":
        return cls(
            eligible=bool(payload.get("eligible", False)),
            gpu_uuid=payload.get("recommended_gpu_uuid"),
            gpu_name=payload.get("recommended_gpu_name"),
            cuda_ordinal=(
                int(payload["recommended_cuda_ordinal"])
                if payload.get("recommended_cuda_ordinal") is not None
                else None
            ),
            selection_reason=payload.get("selection_reason"),
            error_code=payload.get("error_code"),
            error_message=payload.get("error_message"),
            candidates=tuple(
                GpuCandidateInfo.from_api(item)
                for item in payload.get("candidates", ())
            ),
        )


class GpuReservationLease:
    """Exclusive GPU reservation lease supporting context-manager release."""

    def __init__(
        self,
        *,
        reservation_id: str,
        gpu_uuid: str,
        gpu_name: str,
        gpu_ordinal_hint: int | None,
        owner_kind: str,
        owner_id: str,
        owner_label: str,
        expires_at_unix_ms: int,
        selection_reason: str | None = None,
        _release_fn: Any = None,
        _renew_fn: Any = None,
    ) -> None:
        self.reservation_id = reservation_id
        self.gpu_uuid = gpu_uuid
        self.gpu_name = gpu_name
        self.gpu_ordinal_hint = gpu_ordinal_hint
        self.owner_kind = owner_kind
        self.owner_id = owner_id
        self.owner_label = owner_label
        self.expires_at_unix_ms = expires_at_unix_ms
        self.selection_reason = selection_reason
        self._release_fn = _release_fn
        self._renew_fn = _renew_fn
        self._released = False

    @property
    def active(self) -> bool:
        return not self._released and _now_unix_ms() < self.expires_at_unix_ms

    def to_gpu_resources(self, *, policy: str = "auto") -> GpuResources:
        """Convert this reservation lease into a canonical ``GpuResources`` object."""
        return GpuResources(
            selector="required",
            device_uuids=(self.gpu_uuid,),
            devices_per_task=1,
            selection_policy=policy,  # type: ignore[arg-type]
            allocation_mode="session_reserved",
        )

    def renew(self, *, ttl_s: float = 900.0) -> "GpuReservationLease":
        if self._released:
            raise RuntimeError("cannot renew a released GPU reservation")
        if self._renew_fn is not None:
            new_expiry = self._renew_fn(int(ttl_s * 1000))
            if isinstance(new_expiry, int):
                self.expires_at_unix_ms = new_expiry
        return self

    def release(self) -> None:
        if self._released:
            return
        # Session DELETE is not bound to a reservation ID. Never replay it.
        if self.owner_kind != "python_script":
            self._released = True
        if self._release_fn is not None:
            self._release_fn()
        self._released = True

    def __enter__(self) -> "GpuReservationLease":
        return self

    def __exit__(self, *exc: object) -> None:
        self.release()

    def __repr__(self) -> str:
        state = "released" if self._released else "active"
        return (
            f"GpuReservationLease(gpu_uuid={self.gpu_uuid!r}, gpu_name={self.gpu_name!r}, "
            f"owner_kind={self.owner_kind!r}, state={state!r})"
        )


# ---- Local file-locked reservation ledger (schema parity with Rust) --------


def _acquire_ledger_lock(fd: int, path: Path) -> None:
    deadline = time.monotonic() + _LEDGER_LOCK_TIMEOUT_S
    while True:
        try:
            if fcntl is not None:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            elif msvcrt is not None:
                # The Windows byte-range lock starts at the current file offset.
                os.lseek(fd, 0, os.SEEK_SET)
                msvcrt.locking(fd, msvcrt.LK_NBLCK, 1)
            else:
                raise RuntimeError("no supported local GPU reservation lock on this platform")
            return
        except OSError as exc:
            if exc.errno not in (errno.EACCES, errno.EAGAIN, errno.EWOULDBLOCK):
                raise
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(f"timed out waiting for GPU reservation lock {path}") from exc
            time.sleep(min(0.025, remaining))


@contextlib.contextmanager
def _locked_reservations(path: Path):
    path.parent.mkdir(parents=True, exist_ok=True)
    lock_path = path.with_name(f"{path.name}.lock")
    with open(lock_path, "a+b") as lock_file:
        fd = lock_file.fileno()
        _acquire_ledger_lock(fd, lock_path)
        try:
            doc = _read_reservations_doc(path)
            if _prune_reservations(doc["reservations"]):
                doc["updated_at_unix_ms"] = _now_unix_ms()
                _write_reservations_doc(path, doc)
            yield doc
        finally:
            if fcntl is not None:
                fcntl.flock(fd, fcntl.LOCK_UN)
            elif msvcrt is not None:
                msvcrt.locking(fd, msvcrt.LK_UNLCK, 1)


def _unique_json_object(items: list[tuple[str, Any]]) -> dict[str, Any]:
    obj = dict(items)
    if len(obj) != len(items):
        raise ValueError("duplicate key")
    return obj


def _reject_json_constant(value: str) -> None:
    raise ValueError(f"invalid JSON number {value}")


def _valid_reservations_doc(doc: Any) -> bool:
    """Check Rust v1 types before pruning. Keep recovery data and extensions intact."""

    def uint(value: Any, bits: int = 64) -> bool:
        return type(value) is int and 0 <= value < (1 << bits)

    def rows(value: Any, check: Callable[[Any], bool]) -> bool:
        return isinstance(value, list) and all(check(row) for row in value)

    def optional_strings(obj: dict[str, Any], *keys: str) -> bool:
        return all(obj.get(key) is None or isinstance(obj[key], str) for key in keys)

    def owner(obj: Any) -> bool:
        return isinstance(obj, dict) and obj.get("owner_kind") in ("session", "compute_run", "python_script")

    def target(obj: Any) -> bool:
        return (
            isinstance(obj, dict)
            and isinstance(obj.get("reservation_id"), str)
            and optional_strings(obj, "owner_generation", "api_instance_id")
        )

    def record(obj: Any) -> bool:
        return (
            owner(obj) and target(obj)
            and all(isinstance(obj.get(k), str) for k in ("owner_id", "owner_label", "gpu_uuid", "gpu_name"))
            and optional_strings(obj, "boot_id", "pid_namespace_id")
            and all(obj.get(k) is None or uint(obj[k], 32) for k in ("gpu_ordinal_hint", "host_pid"))
            and all(uint(obj.get(k)) for k in ("created_at_unix_ms", "heartbeat_at_unix_ms", "expires_at_unix_ms"))
        )

    def release(obj: Any) -> bool:
        return (
            owner(obj) and isinstance(obj.get("owner_id"), str) and uint(obj.get("requested_at_unix_ms"))
            and isinstance(obj.get("request_id", ""), str)
            and optional_strings(obj, "keep_reservation_id")
            and rows(obj.get("reservation_ids", []), lambda v: isinstance(v, str))
            and rows(obj.get("targets", []), target)
        )

    def rollback(obj: Any) -> bool:
        return (
            owner(obj) and isinstance(obj.get("new_owner_id"), str) and uint(obj.get("recorded_at_unix_ms"))
            and isinstance(obj.get("recovery_id", ""), str)
            and optional_strings(obj, "conflict_detail")
            and target(obj.get("remove_target"))
            and rows(obj.get("restore_records", []), record)
        )

    return (
        isinstance(doc, dict) and doc.get("schema_version") == GPU_RESERVATIONS_SCHEMA_V1
        and uint(doc.get("updated_at_unix_ms"))
        and rows(doc.get("reservations"), record)
        and rows(doc.get("pending_owner_releases", []), release)
        and rows(doc.get("pending_handoff_rollbacks", []), rollback)
    )


def _read_reservations_doc(path: Path) -> dict[str, Any]:
    # Only a missing directory entry denotes a new ledger, even for broken symlinks.
    try:
        path.lstat()
    except FileNotFoundError:
        return {
            "schema_version": GPU_RESERVATIONS_SCHEMA_V1,
            "updated_at_unix_ms": _now_unix_ms(),
            "reservations": [],
        }
    try:
        raw = json.loads(
            path.read_text(encoding="utf-8"),
            object_pairs_hook=_unique_json_object,
            parse_constant=_reject_json_constant,
        )
    except ValueError as exc:
        raise ValueError(f"corrupt GPU reservations ledger {path}: {exc}") from exc
    # Match the default on GpuReservationLedgerDoc.reservations in Rust.
    # An explicit null or a malformed field must still fail validation.
    if isinstance(raw, dict):
        raw.setdefault("reservations", [])
    if not _valid_reservations_doc(raw):
        raise ValueError(f"invalid or unsupported GPU reservations ledger {path}")
    return raw


def _write_reservations_doc(path: Path, doc: Mapping[str, Any]) -> None:
    tmp = path.with_name(f"{path.name}.tmp-{os.getpid()}-{uuid.uuid4().hex}")
    payload = json.dumps(doc, indent=2, allow_nan=False) + "\n"
    stream = tmp.open("x", encoding="utf-8")
    try:
        with stream:
            stream.write(payload)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(tmp, path)
    except BaseException:
        with contextlib.suppress(OSError):
            tmp.unlink()
        raise


def _prune_reservations(records: list[dict[str, Any]]) -> bool:
    now = _now_unix_ms()
    boot = _local_boot_id()
    pid_ns = _local_pid_namespace_id()
    kept: list[dict[str, Any]] = []
    for rec in records:
        if int(rec.get("expires_at_unix_ms", 0)) <= now:
            continue
        rec_pid = rec.get("host_pid")
        rec_boot = rec.get("boot_id")
        rec_ns = rec.get("pid_namespace_id")
        if (
            isinstance(rec_pid, int)
            and boot is not None
            and pid_ns is not None
            and rec_boot == boot
            and rec_ns == pid_ns
            and not _is_local_pid_alive(rec_pid)
        ):
            continue
        kept.append(rec)
    changed = len(kept) != len(records)
    records[:] = kept
    return changed


def _local_list_active_reservations(path: Path | None = None) -> list[dict[str, Any]]:
    ledger = path or _default_reservations_path()
    try:
        ledger.lstat()
    except FileNotFoundError:
        return []
    with _locked_reservations(ledger) as doc:
        return list(doc["reservations"])


def _query_local_nvidia_smi() -> list[dict[str, Any]]:
    query = (
        "index,uuid,name,pci.bus_id,compute_cap,memory.total,memory.free,"
        "memory.used,utilization.gpu,utilization.memory,temperature.gpu"
    )
    try:
        output = subprocess.check_output(
            ["nvidia-smi", f"--query-gpu={query}", "--format=csv,noheader,nounits"],
            text=True,
            timeout=10,
            stdin=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
    except (OSError, subprocess.SubprocessError):
        return []

    rows: list[dict[str, Any]] = []
    for line in output.splitlines():
        parts = [p.strip() for p in line.split(",")]
        if len(parts) < 11:
            continue
        try:
            host_index = int(parts[0])
            gpu_uuid = normalize_gpu_uuid(parts[1])
            cap_str = parts[4]
            major_s, minor_s = cap_str.split(".", 1)
            major, minor = int(major_s), int(minor_s)
            total_b = int(round(float(parts[5]) * _MIB))
            free_b = int(round(float(parts[6]) * _MIB))
            used_b = int(round(float(parts[7]) * _MIB))
            util_gpu = 0.0 if parts[8].upper() in {"N/A", "[N/A]", ""} else float(parts[8])
            util_mem = 0.0 if parts[9].upper() in {"N/A", "[N/A]", ""} else float(parts[9])
            temp = (
                None
                if parts[10].upper() in {"N/A", "[N/A]", ""}
                else float(parts[10])
            )
        except (ValueError, IndexError):
            continue
        rows.append(
            {
                "host_index": host_index,
                "uuid": gpu_uuid,
                "name": parts[2],
                "pci_bus_id": parts[3],
                "compute_capability": f"{major}.{minor}",
                "major": major,
                "minor": minor,
                "memory_total_bytes": total_b,
                "memory_free_bytes": free_b,
                "memory_used_bytes": used_b,
                "utilization_gpu_percent": util_gpu,
                "utilization_memory_percent": util_mem,
                "temperature_c": temp,
            }
        )
    return rows


def _score_device(dev: Mapping[str, Any], policy: str) -> float:
    free_gib = float(dev["memory_free_bytes"]) / _GIB
    total_gib = max(float(dev["memory_total_bytes"]) / _GIB, 1e-6)
    free_ratio = max(0.0, min(1.0, free_gib / total_gib))
    util_gpu = max(0.0, min(100.0, float(dev["utilization_gpu_percent"])))
    util_mem = max(0.0, min(100.0, float(dev["utilization_memory_percent"])))
    cap = float(int(dev["major"]) * 10 + int(dev["minor"]))
    if policy == "most_free_vram":
        return free_gib * 100.0 - util_gpu * 0.25 + cap * 0.1
    if policy == "least_utilized":
        return (100.0 - util_gpu) * 10.0 + (100.0 - util_mem) * 2.0 + free_gib * 5.0
    if policy == "highest_compute_capability":
        return cap * 100.0 + free_gib * 2.0 - util_gpu * 0.25
    # Default "auto" balanced policy matching Rust gpu_selector.rs
    return free_ratio * 45.0 + free_gib * 4.0 + (100.0 - util_gpu) * 0.35 + cap * 0.5


def _evaluate_local_devices(
    *,
    selector: str = "any_compatible",
    device_uuids: Sequence[str] = (),
    policy: str = "auto",
    min_vram_bytes: int | None = None,
    current_owner_id: str | None = None,
    reservations_path: Path | None = None,
) -> tuple[list[GpuDeviceInfo], GpuRecommendation]:
    raw_devices = _query_local_nvidia_smi()
    compiled_targets = _detect_compiled_cuda_architectures()
    reservations = _local_list_active_reservations(reservations_path)
    res_by_uuid = {
        normalize_gpu_uuid(r["gpu_uuid"]): r
        for r in reservations
        if isinstance(r.get("gpu_uuid"), str)
    }
    try:
        visible_uuids = discover_cuda_device_uuids()
    except Exception:
        visible_uuids = None
    ordinal_by_uuid = (
        {uuid_s: idx for idx, uuid_s in enumerate(visible_uuids)}
        if visible_uuids is not None
        else {}
    )
    mask = os.environ.get("CUDA_VISIBLE_DEVICES", "").strip() or None
    norm_requested = [normalize_gpu_uuid(u) for u in device_uuids]

    devices: list[GpuDeviceInfo] = []
    candidates: list[GpuCandidateInfo] = []
    eligible_pairs: list[tuple[GpuDeviceInfo, float, bool]] = []

    for raw in raw_devices:
        uid = raw["uuid"]
        if visible_uuids is not None:
            cuda_ordinal = ordinal_by_uuid.get(uid)
        else:
            cuda_ordinal = raw["host_index"] if mask is None else None
        arch_ok, arch_reason = check_arch_compatibility(
            raw["major"], raw["minor"], compiled_targets
        )
        res = res_by_uuid.get(uid)

        eligibility = "available"
        reason = (
            f"Available ({raw['memory_free_bytes'] / _GIB:.1f}/"
            f"{raw['memory_total_bytes'] / _GIB:.1f} GiB free, "
            f"{raw['utilization_gpu_percent']:.0f}% load, sm_{raw['major']}{raw['minor']})"
        )
        eligible = True
        promoted = False

        if selector in {"required", "allow_list"} and uid not in norm_requested:
            eligible = False
            eligibility = "excluded_by_policy"
            reason = f"Not in requested {selector} GPU set"
        elif cuda_ordinal is None:
            eligible = False
            eligibility = "masked_by_environment"
            reason = "Hidden from CUDA Driver API by CUDA_VISIBLE_DEVICES"
        elif not arch_ok:
            eligible = False
            eligibility = "incompatible_architecture"
            reason = arch_reason or "Incompatible CUDA architecture"
        elif res is not None:
            if current_owner_id is not None and res.get("owner_id") == current_owner_id:
                eligibility = "reserved_by_current_owner"
                reason = f"Reserved by current owner ({res.get('owner_label', current_owner_id)})"
                promoted = True
            else:
                eligible = False
                eligibility = (
                    "busy_active_compute"
                    if res.get("owner_kind") == "compute_run"
                    else "reserved_by_other"
                )
                reason = (
                    f"Reserved by {res.get('owner_kind', 'other')} "
                    f"'{res.get('owner_label', '')}' ({res.get('owner_id', '')})"
                )
        elif min_vram_bytes is not None and raw["memory_free_bytes"] < min_vram_bytes:
            eligible = False
            eligibility = "insufficient_vram"
            reason = (
                f"Free VRAM {raw['memory_free_bytes'] / _GIB:.1f} GiB is below "
                f"requested {min_vram_bytes / _GIB:.1f} GiB"
            )

        score = _score_device(raw, policy) if eligible else 0.0
        dev_info = GpuDeviceInfo(
            uuid=uid,
            host_index=raw["host_index"],
            cuda_ordinal=cuda_ordinal,
            name=raw["name"],
            pci_bus_id=raw["pci_bus_id"],
            compute_capability=raw["compute_capability"],
            memory_total_bytes=raw["memory_total_bytes"],
            memory_free_bytes=raw["memory_free_bytes"],
            memory_used_bytes=raw["memory_used_bytes"],
            utilization_gpu_percent=raw["utilization_gpu_percent"],
            utilization_memory_percent=raw["utilization_memory_percent"],
            temperature_c=raw["temperature_c"],
            arch_compatible=arch_ok,
            arch_compatibility_reason=arch_reason,
            policy_allowed=True,
            eligibility=eligibility,
            eligibility_reason=reason,
            score=score,
            reserved_by_owner_id=res.get("owner_id") if res else None,
            reserved_by_label=res.get("owner_label") if res else None,
            reserved_by_kind=res.get("owner_kind") if res else None,
        )
        devices.append(dev_info)
        candidates.append(
            GpuCandidateInfo(
                uuid=uid,
                host_index=raw["host_index"],
                cuda_ordinal=cuda_ordinal,
                name=raw["name"],
                compute_capability=raw["compute_capability"],
                eligible=eligible,
                eligibility=eligibility,
                reason=reason,
                score=score,
            )
        )
        if eligible:
            eligible_pairs.append((dev_info, score, promoted))

    if not raw_devices:
        rec = GpuRecommendation(
            eligible=False,
            gpu_uuid=None,
            gpu_name=None,
            cuda_ordinal=None,
            selection_reason=None,
            error_code="no_gpus_available",
            error_message="No NVIDIA GPUs detected by nvidia-smi.",
            candidates=(),
        )
        return devices, rec

    if not eligible_pairs:
        code = "no_eligible_gpu"
        if any(c.eligibility == "reserved_by_other" for c in candidates):
            code = "gpu_reservation_conflict"
        elif any(c.eligibility == "incompatible_architecture" for c in candidates):
            code = "gpu_arch_incompatible"
        elif any(c.eligibility == "insufficient_vram" for c in candidates):
            code = "gpu_insufficient_vram"
        summary = "; ".join(f"[{c.host_index}] {c.name}: {c.reason}" for c in candidates)
        rec = GpuRecommendation(
            eligible=False,
            gpu_uuid=None,
            gpu_name=None,
            cuda_ordinal=None,
            selection_reason=None,
            error_code=code,
            error_message=f"No eligible GPU satisfies the request: {summary}",
            candidates=tuple(candidates),
        )
        return devices, rec

    eligible_pairs.sort(key=lambda item: (not item[2], -item[1], item[0].uuid))
    chosen, _score, promoted = eligible_pairs[0]
    sel_reason = (
        f"Promoted existing reservation on [{chosen.host_index}] {chosen.name}"
        if promoted
        else (
            f"Selected [{chosen.host_index}] {chosen.name} via policy '{policy}' "
            f"({chosen.memory_free_gib:.1f}/{chosen.memory_total_gib:.1f} GiB free, "
            f"{chosen.utilization_gpu_percent:.0f}% load)"
        )
    )
    rec = GpuRecommendation(
        eligible=True,
        gpu_uuid=chosen.uuid,
        gpu_name=chosen.name,
        cuda_ordinal=chosen.cuda_ordinal,
        selection_reason=sel_reason,
        error_code=None,
        error_message=None,
        candidates=tuple(candidates),
    )
    return devices, rec


# ---- Target resolution helper shared by DSL & live connect -----------------


def resolve_gpu_target(
    target: str | int | GpuDeviceInfo | GpuReservationLease | Sequence[str | int] = "auto",
    *,
    url: str | None = None,
) -> tuple[str, tuple[str, ...]]:
    """Convert a user-friendly GPU target into canonical ``(selector, device_uuids)``."""
    if isinstance(target, GpuReservationLease):
        return "required", (normalize_gpu_uuid(target.gpu_uuid),)
    if isinstance(target, GpuDeviceInfo):
        return "required", (normalize_gpu_uuid(target.uuid),)
    if isinstance(target, str):
        stripped = target.strip()
        if stripped.lower() in {"", "auto", "any", "any_compatible"}:
            return "any_compatible", ()
        if "," in stripped:
            items = [item.strip() for item in stripped.split(",") if item.strip()]
            return resolve_gpu_target(items, url=url)
        if stripped.isdigit():
            return resolve_gpu_target(int(stripped), url=url)
        return "required", (normalize_gpu_uuid(stripped),)
    if isinstance(target, int) and not isinstance(target, bool):
        if target < 0:
            raise ValueError(f"GPU ordinal must be non-negative, got {target}")
        gpus = list_gpus(url=url)
        for dev in gpus:
            if dev.cuda_ordinal == target or dev.host_index == target:
                return "required", (dev.uuid,)
        try:
            visible = discover_cuda_device_uuids()
            if target < len(visible):
                return "required", (visible[target],)
        except Exception:
            pass
        raise ValueError(
            f"GPU index {target} could not be resolved to any visible NVIDIA GPU on this host"
        )
    if isinstance(target, Sequence):
        uuids: list[str] = []
        for item in target:
            _, resolved = resolve_gpu_target(item, url=url)
            for uid in resolved:
                if uid not in uuids:
                    uuids.append(uid)
        if not uuids:
            raise ValueError("GPU allow-list cannot be empty")
        if len(uuids) == 1:
            return "required", (uuids[0],)
        return "allow_list", tuple(uuids)
    raise TypeError(
        f"unsupported GPU target {target!r}; expected 'auto', 'GPU-<uuid>', int ordinal, "
        "GpuDeviceInfo, GpuReservationLease, or a sequence of targets"
    )


def build_gpu_resources_from_target(
    target: str | int | GpuDeviceInfo | GpuReservationLease | Sequence[str | int] = "auto",
    *,
    policy: str = "auto",
    allocation: str | None = None,
    min_vram_gib: float | None = None,
    min_vram_bytes: int | None = None,
    url: str | None = None,
) -> GpuResources:
    """Build a canonical ``GpuResources`` object from flexible user arguments."""
    if min_vram_gib is not None and min_vram_bytes is not None:
        raise ValueError("specify either min_vram_gib or min_vram_bytes, not both")
    if min_vram_gib is not None:
        if min_vram_gib <= 0:
            raise ValueError("min_vram_gib must be positive")
        min_vram_bytes = int(round(float(min_vram_gib) * _GIB))

    effective_allocation = allocation
    if effective_allocation is None:
        effective_allocation = (
            "session_reserved" if isinstance(target, GpuReservationLease) else "on_compute"
        )
    selector, uuids = resolve_gpu_target(target, url=url)
    return GpuResources(
        selector=selector,  # type: ignore[arg-type]
        device_uuids=uuids,
        devices_per_task=1,
        vram_per_device_bytes=min_vram_bytes,
        selection_policy=policy,  # type: ignore[arg-type]
        allocation_mode=effective_allocation,  # type: ignore[arg-type]
    )


# ---- Public discovery, recommendation, and reservation API -----------------


def _active_live_client(url: str | None) -> tuple[Any, bool]:
    """Return ``(client, should_close)`` if a remote API should be used."""
    if url is not None:
        from fullmag.client import Client

        return Client(url), True
    try:
        from fullmag.live import active_session

        session = active_session()
        if session is not None:
            return session.client, False
    except Exception:
        pass
    return None, False


def list_gpus(
    *,
    url: str | None = None,
    policy: str = "auto",
    reservations_path: Path | None = None,
) -> list[GpuDeviceInfo]:
    """List physical NVIDIA GPUs with telemetry, architecture compatibility, and reservation status."""
    client, should_close = _active_live_client(url)
    if client is not None:
        try:
            payload = client.platform.gpus()
            return [GpuDeviceInfo.from_api(item) for item in payload.get("devices", ())]
        finally:
            if should_close:
                client.close()
    devices, _ = _evaluate_local_devices(
        policy=policy,
        reservations_path=reservations_path,
    )
    return devices


def recommend_gpu(
    *,
    target: str | int | Sequence[str | int] = "auto",
    policy: str = "auto",
    min_vram_gib: float | None = None,
    min_vram_bytes: int | None = None,
    url: str | None = None,
    reservations_path: Path | None = None,
) -> GpuRecommendation:
    """Evaluate all GPUs and return the deterministic smart recommendation."""
    if min_vram_gib is not None and min_vram_bytes is not None:
        raise ValueError("specify either min_vram_gib or min_vram_bytes, not both")
    if min_vram_gib is not None:
        if min_vram_gib <= 0:
            raise ValueError("min_vram_gib must be positive")
        min_vram_bytes = int(round(float(min_vram_gib) * _GIB))
    selector, uuids = resolve_gpu_target(target, url=url)

    client, should_close = _active_live_client(url)
    if client is not None:
        try:
            payload = client.platform.recommend_gpu(
                selector=selector,
                device_uuids=list(uuids),
                selection_policy=policy,
                min_vram_bytes=min_vram_bytes,
            )
            return GpuRecommendation.from_api(payload)
        finally:
            if should_close:
                client.close()

    _, rec = _evaluate_local_devices(
        selector=selector,
        device_uuids=uuids,
        policy=policy,
        min_vram_bytes=min_vram_bytes,
        reservations_path=reservations_path,
    )
    return rec


def reserve_gpu(
    target: str | int | GpuDeviceInfo | Sequence[str | int] = "auto",
    *,
    policy: str = "auto",
    min_vram_gib: float | None = None,
    min_vram_bytes: int | None = None,
    label: str | None = None,
    ttl_s: float = 900.0,
    url: str | None = None,
    reservations_path: Path | None = None,
) -> GpuReservationLease:
    """Acquire an exclusive GPU reservation (live session or local cross-process ledger).

    Use as a context manager::

        with fm.reserve_gpu(policy="most_free_vram") as lease:
            study.gpu(lease)
            study.relax()
    """
    if min_vram_gib is not None and min_vram_bytes is not None:
        raise ValueError("specify either min_vram_gib or min_vram_bytes, not both")
    if min_vram_gib is not None:
        if min_vram_gib <= 0:
            raise ValueError("min_vram_gib must be positive")
        min_vram_bytes = int(round(float(min_vram_gib) * _GIB))
    ttl_ms = max(1_000, min(int(round(ttl_s * 1000)), MAX_GPU_RESERVATION_TTL_MS))
    selector, uuids = resolve_gpu_target(target, url=url)

    client, should_close = _active_live_client(url)
    if client is not None:
        try:
            resp = client.sessions.reserve_gpu(
                selector=selector,
                device_uuids=list(uuids),
                selection_policy=policy,
                min_vram_bytes=min_vram_bytes,
                ttl_ms=ttl_ms,
                label=label,
            )
            res = resp.get("reservation") or {}

            def _release_remote() -> None:
                try:
                    c, close_after = _active_live_client(url)
                    if c is not None:
                        try:
                            c.sessions.release_gpu()
                        finally:
                            if close_after:
                                c.close()
                except Exception:
                    pass

            return GpuReservationLease(
                reservation_id=str(res["reservation_id"]),
                gpu_uuid=str(res["gpu_uuid"]),
                gpu_name=str(res.get("gpu_name", "NVIDIA GPU")),
                gpu_ordinal_hint=res.get("gpu_ordinal_hint"),
                owner_kind=str(res.get("owner_kind", "session")),
                owner_id=str(res.get("owner_id", resp.get("session_id", ""))),
                owner_label=str(res.get("owner_label", label or "Session")),
                expires_at_unix_ms=int(res["expires_at_unix_ms"]),
                selection_reason=resp.get("selection_reason"),
                _release_fn=_release_remote,
            )
        finally:
            if should_close:
                client.close()

    # Local cross-process ledger acquisition
    ledger_path = reservations_path or _default_reservations_path()
    owner_id = f"python-{os.getpid()}-{uuid.uuid4().hex[:8]}"
    owner_label = (label or f"Python script (pid {os.getpid()})").strip()
    devices, rec = _evaluate_local_devices(
        selector=selector,
        device_uuids=uuids,
        policy=policy,
        min_vram_bytes=min_vram_bytes,
        current_owner_id=owner_id,
        reservations_path=ledger_path,
    )
    if not rec.eligible or rec.gpu_uuid is None:
        raise RuntimeError(
            f"{rec.error_code or 'gpu_unavailable'}: {rec.error_message or 'no eligible GPU'}"
        )
    chosen_dev = next((d for d in devices if d.uuid == rec.gpu_uuid), None)
    now = _now_unix_ms()
    reservation_id = f"res-{uuid.uuid4().hex}"
    record = {
        "reservation_id": reservation_id,
        "gpu_uuid": rec.gpu_uuid,
        "gpu_name": rec.gpu_name or (chosen_dev.name if chosen_dev else "NVIDIA GPU"),
        "gpu_ordinal_hint": rec.cuda_ordinal,
        "owner_kind": "python_script",
        "owner_id": owner_id,
        "owner_label": owner_label,
        "api_instance_id": None,
        "host_pid": os.getpid(),
        "boot_id": _local_boot_id(),
        "pid_namespace_id": _local_pid_namespace_id(),
        "created_at_unix_ms": now,
        "heartbeat_at_unix_ms": now,
        "expires_at_unix_ms": now + ttl_ms,
    }
    with _locked_reservations(ledger_path) as doc:
        for existing in doc["reservations"]:
            if (
                isinstance(existing.get("gpu_uuid"), str)
                and normalize_gpu_uuid(existing["gpu_uuid"]) == rec.gpu_uuid
                and existing.get("owner_id") != owner_id
            ):
                raise RuntimeError(
                    f"gpu_reservation_conflict: GPU {rec.gpu_uuid} is already reserved by "
                    f"{existing.get('owner_kind')} '{existing.get('owner_label')}'"
                )
        doc["reservations"].append(record)
        doc["updated_at_unix_ms"] = now
        _write_reservations_doc(ledger_path, doc)

    def _matches_local(r: Mapping[str, Any]) -> bool:
        return all(r.get(k) == record.get(k) for k in (
            "reservation_id", "gpu_uuid", "owner_kind", "owner_id", "owner_generation", "api_instance_id"
        ))

    def _release_local() -> None:
        with _locked_reservations(ledger_path) as doc:
            before = len(doc["reservations"])
            doc["reservations"] = [
                r for r in doc["reservations"] if not _matches_local(r)
            ]
            if len(doc["reservations"]) != before:
                doc["updated_at_unix_ms"] = _now_unix_ms()
                _write_reservations_doc(ledger_path, doc)

    def _renew_local(new_ttl_ms: int) -> int:
        bounded = max(1_000, min(new_ttl_ms, MAX_GPU_RESERVATION_TTL_MS))
        with _locked_reservations(ledger_path) as doc:
            now_ms = _now_unix_ms()
            new_exp = now_ms + bounded
            for r in doc["reservations"]:
                if _matches_local(r):
                    r["heartbeat_at_unix_ms"] = now_ms
                    r["expires_at_unix_ms"] = new_exp
                    doc["updated_at_unix_ms"] = now_ms
                    _write_reservations_doc(ledger_path, doc)
                    return new_exp
        raise RuntimeError(f"GPU reservation {reservation_id} expired or was removed")

    return GpuReservationLease(
        reservation_id=reservation_id,
        gpu_uuid=record["gpu_uuid"],
        gpu_name=record["gpu_name"],
        gpu_ordinal_hint=record["gpu_ordinal_hint"],
        owner_kind="python_script",
        owner_id=owner_id,
        owner_label=owner_label,
        expires_at_unix_ms=record["expires_at_unix_ms"],
        selection_reason=rec.selection_reason,
        _release_fn=_release_local,
        _renew_fn=_renew_local,
    )
