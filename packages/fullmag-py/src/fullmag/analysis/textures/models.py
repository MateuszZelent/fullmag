"""Versioned data models, quality codes, and deterministic identities for Magnetic Textures v1."""

from __future__ import annotations

from dataclasses import dataclass, field, replace
import hashlib
import json
import math
from pathlib import Path
from typing import Any, Iterator, Literal, Mapping, Sequence

import numpy as np
from numpy.typing import NDArray

TEXTURE_SCHEMA_V1 = "fullmag.magnetic_textures.v1"
SKYRMION_SCHEMA_V1 = "fullmag.skyrmion.v1"
WORKER_SCHEMA_V1 = "fullmag.magnetic_textures.worker.v1"
ALGORITHM_VERSION_V1 = "1.0.0"

QualityCode = Literal[
    "ok",
    "under_resolved",
    "ambiguous",
    "edge_clipped",
    "missing_frame",
    "unsupported_geometry",
    "insufficient_sampling",
    "insufficient_reference",
    "not_identifiable",
]

QUALITY_CODES: tuple[QualityCode, ...] = (
    "ok",
    "under_resolved",
    "ambiguous",
    "edge_clipped",
    "missing_frame",
    "unsupported_geometry",
    "insufficient_sampling",
    "insufficient_reference",
    "not_identifiable",
)

TimeKind = Literal["physical_s", "static", "relaxation_iteration", "assumed_1ps"]

TextureClass = Literal[
    "uniform",
    "stripe",
    "vortex",
    "antivortex",
    "neel_skyrmion",
    "bloch_skyrmion",
    "skyrmion",
    "antiskyrmion",
    "skyrmionium",
    "bimeron",
    "meron",
    "unclassified",
]

TEXTURE_CLASSES: tuple[TextureClass, ...] = (
    "uniform",
    "stripe",
    "vortex",
    "antivortex",
    "neel_skyrmion",
    "bloch_skyrmion",
    "skyrmion",
    "antiskyrmion",
    "skyrmionium",
    "bimeron",
    "meron",
    "unclassified",
)

TextureEventKind = Literal[
    "birth",
    "exit_roi",
    "edge_escape",
    "annihilation_candidate",
    "polarity_switch",
    "pair_creation",
    "pair_annihilation",
    "merged_detection",
    "lost",
]

TEXTURE_EVENT_KINDS: tuple[TextureEventKind, ...] = (
    "birth",
    "exit_roi",
    "edge_escape",
    "annihilation_candidate",
    "polarity_switch",
    "pair_creation",
    "pair_annihilation",
    "merged_detection",
    "lost",
)

TextureEventStatus = Literal["confirmed", "candidate", "unresolved"]


def _canonical_json_value(value: Any) -> Any:
    if value is None or isinstance(value, (bool, int, str)):
        return value
    if isinstance(value, float):
        if not math.isfinite(value):
            return str(value)
        # Canonicalize -0.0 to 0.0 and format deterministically
        if value == 0.0:
            return 0.0
        return float(f"{value:.15g}")
    if isinstance(value, Path):
        return str(value)
    if isinstance(value, np.ndarray):
        return {
            "__ndarray_shape__": list(value.shape),
            "__ndarray_dtype__": str(value.dtype),
            "__ndarray_sha256__": hashlib.sha256(np.ascontiguousarray(value).tobytes()).hexdigest(),
        }
    if isinstance(value, Mapping):
        return {str(k): _canonical_json_value(v) for k, v in sorted(value.items(), key=lambda kv: str(kv[0]))}
    if isinstance(value, (list, tuple)):
        return [_canonical_json_value(v) for v in value]
    if hasattr(value, "to_dict"):
        return _canonical_json_value(value.to_dict())
    return str(value)


def canonical_sha256(*parts: Any) -> str:
    """Compute a deterministic SHA-256 hex digest over arbitrary structured inputs."""
    payload = json.dumps(
        [_canonical_json_value(part) for part in parts],
        sort_keys=True,
        separators=(",", ":"),
        ensure_ascii=True,
    )
    return hashlib.sha256(payload.encode("utf-8")).hexdigest()


def deterministic_id(prefix: str, *parts: Any, length: int = 16) -> str:
    """Build a deterministic prefixed identifier from canonical parts."""
    if not prefix or not isinstance(prefix, str):
        raise ValueError("prefix must be a non-empty string")
    if length < 8 or length > 64:
        raise ValueError("length must lie in [8, 64]")
    digest = canonical_sha256(prefix, *parts)
    return f"{prefix}_{digest[:length]}"


def array_sha256(arr: NDArray[Any]) -> str:
    """Compute SHA-256 digest of a contiguous float64/bool array view."""
    contig = np.ascontiguousarray(arr)
    hasher = hashlib.sha256()
    hasher.update(f"{contig.dtype}:{contig.shape}:".encode("ascii"))
    hasher.update(contig.tobytes())
    return hasher.hexdigest()


def resolve_analysis_device(
    requested_device: str = "auto",
) -> tuple[Literal["cpu", "gpu", "auto"], Literal["cpu"]]:
    """Validate requested analysis device and preserve requested vs resolved provenance.

    Forced ``"gpu"`` is rejected fail-closed in v1 (no silent CPU fallback).
    ``"auto"`` resolves to ``"cpu"`` while preserving ``requested_device == "auto"``.
    """
    if requested_device not in ("cpu", "gpu", "auto"):
        raise ValueError(
            f"requested_device must be 'cpu', 'gpu', or 'auto', got {requested_device!r}"
        )
    if requested_device == "gpu":
        raise ValueError(
            "Forced GPU execution ('gpu') is not supported for magnetic texture analysis v1; "
            "request 'cpu' or 'auto' instead."
        )
    return requested_device, "cpu"  # type: ignore[return-value]


def merge_reason_codes(*groups: Sequence[str] | str | None) -> tuple[QualityCode, ...]:
    """Deduplicate reason codes in deterministic order, dropping ``'ok'`` when non-ok exists."""
    seen: list[QualityCode] = []
    for group in groups:
        if group is None:
            continue
        items = [group] if isinstance(group, str) else list(group)
        for item in items:
            if item not in QUALITY_CODES:
                raise ValueError(f"Unknown quality/reason code: {item!r}")
            code: QualityCode = item  # type: ignore[assignment]
            if code != "ok" and code not in seen:
                seen.append(code)
    return tuple(seen)


def primary_quality(reason_codes: Sequence[QualityCode], default: QualityCode = "ok") -> QualityCode:
    """Pick the highest-severity primary quality status from reason codes."""
    if not reason_codes:
        return default
    priority: tuple[QualityCode, ...] = (
        "unsupported_geometry",
        "missing_frame",
        "not_identifiable",
        "ambiguous",
        "under_resolved",
        "insufficient_sampling",
        "insufficient_reference",
        "edge_clipped",
        "ok",
    )
    code_set = set(reason_codes)
    for candidate in priority:
        if candidate in code_set:
            return candidate
    return reason_codes[0]


@dataclass(frozen=True)
class TextureConfigV1:
    """Versioned configuration for magnetic texture detection and tracking."""

    texture_family: Literal["auto", "vortex", "skyrmion", "lattice"] = "auto"
    requested_device: Literal["cpu", "gpu", "auto"] = "auto"
    resolved_device: Literal["cpu"] = "cpu"
    background_mode: Literal["auto", "plus_n", "minus_n", "in_plane"] = "auto"
    core_threshold_mn: float = 0.45
    vortex_min_abs_mn: float = 0.35
    min_core_abs_mn: float = 0.0
    min_local_charge: float = 0.0
    max_cores: int | None = None
    vortex_weight_power: float | None = None
    contour_level_mn: float = 0.0
    min_abs_charge_moment: float = 0.15
    bimeron_pair_max_distance_m: float | None = None
    max_speed_m_s: float = 250.0
    max_jump_m: float | None = None
    ambiguity_margin_min: float = 1.0e-4
    max_gap_frames: int = 2
    edge_margin_cells: float = 1.5
    allow_polarity_switch: bool = True
    require_physical_time_for_velocity: bool = True

    def __post_init__(self) -> None:
        req, res = resolve_analysis_device(self.requested_device)
        object.__setattr__(self, "requested_device", req)
        object.__setattr__(self, "resolved_device", res)
        if self.texture_family not in ("auto", "vortex", "skyrmion", "lattice"):
            raise ValueError(f"Unsupported texture_family: {self.texture_family!r}")
        if self.background_mode not in ("auto", "plus_n", "minus_n", "in_plane"):
            raise ValueError(f"Unsupported background_mode: {self.background_mode!r}")
        if not math.isfinite(self.core_threshold_mn) or not (0.0 < self.core_threshold_mn <= 1.0):
            raise ValueError("core_threshold_mn must lie in (0, 1]")
        if not math.isfinite(self.vortex_min_abs_mn) or not (0.0 < self.vortex_min_abs_mn <= 1.0):
            raise ValueError("vortex_min_abs_mn must lie in (0, 1]")
        if not math.isfinite(self.min_core_abs_mn) or not 0 <= self.min_core_abs_mn <= 1:
            raise ValueError("min_core_abs_mn must lie in [0, 1]")
        if not math.isfinite(self.min_local_charge) or not 0 <= self.min_local_charge <= 2:
            raise ValueError("min_local_charge must lie in [0, 2]")
        if self.max_cores is not None and (isinstance(self.max_cores, bool)
                or not isinstance(self.max_cores, int) or self.max_cores < 1):
            raise ValueError("max_cores must be a positive integer or None")
        if self.vortex_weight_power is not None and (
                not math.isfinite(self.vortex_weight_power) or self.vortex_weight_power <= 0):
            raise ValueError("vortex_weight_power must be finite and positive")
        if not math.isfinite(self.max_speed_m_s) or self.max_speed_m_s <= 0.0:
            raise ValueError("max_speed_m_s must be finite and positive")
        if self.max_jump_m is not None and (not math.isfinite(self.max_jump_m) or self.max_jump_m <= 0.0):
            raise ValueError("max_jump_m must be finite and positive when provided")
        if not math.isfinite(self.ambiguity_margin_min) or self.ambiguity_margin_min < 0.0:
            raise ValueError("ambiguity_margin_min must be finite and non-negative")
        if self.max_gap_frames < 0:
            raise ValueError("max_gap_frames must be non-negative")

    def config_hash(self) -> str:
        return canonical_sha256("TextureConfigV1", self.to_dict())

    def to_dict(self) -> dict[str, Any]:
        return {
            "texture_family": self.texture_family,
            "requested_device": self.requested_device,
            "resolved_device": self.resolved_device,
            "background_mode": self.background_mode,
            "core_threshold_mn": self.core_threshold_mn,
            "vortex_min_abs_mn": self.vortex_min_abs_mn,
            "min_core_abs_mn": self.min_core_abs_mn,
            "min_local_charge": self.min_local_charge,
            "max_cores": self.max_cores,
            "vortex_weight_power": self.vortex_weight_power,
            "contour_level_mn": self.contour_level_mn,
            "min_abs_charge_moment": self.min_abs_charge_moment,
            "bimeron_pair_max_distance_m": self.bimeron_pair_max_distance_m,
            "max_speed_m_s": self.max_speed_m_s,
            "max_jump_m": self.max_jump_m,
            "ambiguity_margin_min": self.ambiguity_margin_min,
            "max_gap_frames": self.max_gap_frames,
            "edge_margin_cells": self.edge_margin_cells,
            "allow_polarity_switch": self.allow_polarity_switch,
            "require_physical_time_for_velocity": self.require_physical_time_for_velocity,
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any] | None) -> "TextureConfigV1":
        if data is None:
            return cls()
        # Accept the public TextureMonitorConfig wire format in replay as well
        # as the native analysis configuration.
        values = dict(data)
        if "min_abs_mz" in values:
            threshold = values.pop("min_abs_mz")
            values.setdefault("min_core_abs_mn", threshold)
            values.setdefault("vortex_min_abs_mn", max(float(threshold), 1e-12))
        if "charge_threshold" in values:
            values.setdefault("min_local_charge", values.pop("charge_threshold"))
        if "power" in values:
            values.setdefault("vortex_weight_power", values.pop("power"))
        allowed = {
            k: v
            for k, v in values.items()
            if k in cls.__dataclass_fields__ and k != "resolved_device"
        }
        return cls(**allowed)


@dataclass(frozen=True)
class TextureSourceV1:
    """Provenance and ownership identity of a live or archived field stream."""

    source_id: str
    source_kind: Literal["memory", "zarr", "zarr_zip", "hdf5", "skyrmion_v1", "live_session", "saved_study"] = "memory"
    run_id: str | None = None
    case_id: str | None = None
    stage_id: str | None = None
    task_id: str | None = None
    attempt_id: str | None = None
    ownership_epoch: int | None = None
    session_generation: int | None = None
    dataset_id: str | None = None
    dataset_revision: int | str | None = None
    path: str | None = None
    content_hash: str | None = None
    manifest_meta: dict[str, Any] = field(default_factory=dict)

    @classmethod
    def create_standalone(
        cls,
        *,
        source_kind: Literal["memory", "zarr", "zarr_zip", "hdf5", "skyrmion_v1", "live_session", "saved_study"],
        label: str,
        content_hash: str,
        stage_id: str | None = None,
        dataset_id: str | None = None,
        run_id: str | None = None,
        path: str | None = None,
        manifest_meta: Mapping[str, Any] | None = None,
    ) -> "TextureSourceV1":
        meta = dict(manifest_meta or {})
        sid = deterministic_id(
            "src",
            source_kind,
            label,
            content_hash,
            run_id,
            stage_id,
            dataset_id,
        )
        return cls(
            source_id=sid,
            source_kind=source_kind,
            run_id=run_id,
            stage_id=stage_id,
            dataset_id=dataset_id,
            path=path,
            content_hash=content_hash,
            manifest_meta=meta,
        )

    def to_dict(self) -> dict[str, Any]:
        return {
            "source_id": self.source_id,
            "source_kind": self.source_kind,
            "run_id": self.run_id,
            "case_id": self.case_id,
            "stage_id": self.stage_id,
            "task_id": self.task_id,
            "attempt_id": self.attempt_id,
            "ownership_epoch": self.ownership_epoch,
            "session_generation": self.session_generation,
            "dataset_id": self.dataset_id,
            "dataset_revision": self.dataset_revision,
            "path": self.path,
            "content_hash": self.content_hash,
            "manifest_meta": dict(self.manifest_meta),
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> "TextureSourceV1":
        return cls(
            source_id=str(data["source_id"]),
            source_kind=data.get("source_kind", "memory"),
            run_id=data.get("run_id"),
            case_id=data.get("case_id"),
            stage_id=data.get("stage_id"),
            task_id=data.get("task_id"),
            attempt_id=data.get("attempt_id"),
            ownership_epoch=data.get("ownership_epoch"),
            session_generation=data.get("session_generation"),
            dataset_id=data.get("dataset_id"),
            dataset_revision=data.get("dataset_revision"),
            path=data.get("path"),
            content_hash=data.get("content_hash"),
            manifest_meta=dict(data.get("manifest_meta") or {}),
        )


@dataclass(frozen=True)
class TextureSupportV1:
    """Oriented planar FDM or FEM P1 geometric support for texture measurement."""

    support_id: str
    object_id: str = "default"
    discretization: Literal["fdm", "fem_p1"] = "fdm"
    plane: Literal["xy", "xz", "yz"] = "xy"
    requested_plane: Literal["xy", "xz", "yz", "auto"] = "xy"
    orientation_sign: Literal[1, -1] = 1
    u_axis: tuple[float, float, float] = (1.0, 0.0, 0.0)
    v_axis: tuple[float, float, float] = (0.0, 1.0, 0.0)
    normal_axis: tuple[float, float, float] = (0.0, 0.0, 1.0)
    origin_m: tuple[float, float, float] = (0.0, 0.0, 0.0)
    grid_shape_uv: tuple[int, int] | None = None
    cell_size_uv_m: tuple[float, float] | None = None
    layer_index: int | None = 0
    slice_coordinate_m: float = 0.0
    thickness_weight_m: float | None = None
    slice_mode: Literal["fdm_layer", "fem_exact_plane", "z_average_legacy"] = "fdm_layer"
    fe_order: int | None = None
    mesh_revision: int | str | None = None
    periodic_axes: tuple[bool, bool] = (False, False)
    period_vectors_uv_m: tuple[tuple[float, float] | None, tuple[float, float] | None] = (None, None)
    roi_bounds_uv_m: tuple[float, float, float, float] | None = None
    active_mask: NDArray[np.bool_] | None = None
    vertices_uv_m: NDArray[np.float64] | None = None
    vertices_xyz_m: NDArray[np.float64] | None = None
    triangles: NDArray[np.int64] | None = None
    method_id: str = "berg_luscher_0940_v1"
    quality: QualityCode = "ok"
    reason_codes: tuple[QualityCode, ...] = ()

    @property
    def characteristic_cell_size_m(self) -> float:
        if self.cell_size_uv_m is not None:
            return float(math.sqrt(self.cell_size_uv_m[0] * self.cell_size_uv_m[1]))
        if (
            self.vertices_uv_m is not None
            and self.triangles is not None
            and len(self.triangles) > 0
        ):
            v0 = self.vertices_uv_m[self.triangles[:, 0]]
            v1 = self.vertices_uv_m[self.triangles[:, 1]]
            v2 = self.vertices_uv_m[self.triangles[:, 2]]
            areas = 0.5 * np.abs(
                (v1[:, 0] - v0[:, 0]) * (v2[:, 1] - v0[:, 1])
                - (v1[:, 1] - v0[:, 1]) * (v2[:, 0] - v0[:, 0])
            )
            mean_area = float(np.mean(areas)) if areas.size > 0 else 0.0
            if mean_area > 0.0:
                return float(math.sqrt(2.0 * mean_area))
        return 1.0e-9

    def space_fingerprint(self) -> str:
        mask_hash = array_sha256(self.active_mask) if self.active_mask is not None else None
        tri_hash = array_sha256(self.triangles) if self.triangles is not None else None
        vert_hash = array_sha256(self.vertices_uv_m) if self.vertices_uv_m is not None else None
        return canonical_sha256(
            self.object_id,
            self.discretization,
            self.plane,
            self.orientation_sign,
            self.origin_m,
            self.grid_shape_uv,
            self.cell_size_uv_m,
            self.layer_index,
            self.slice_coordinate_m,
            self.slice_mode,
            self.mesh_revision,
            self.periodic_axes,
            self.period_vectors_uv_m,
            self.roi_bounds_uv_m,
            mask_hash,
            tri_hash,
            vert_hash,
        )

    def uv_to_xyz(self, u_m: float, v_m: float) -> tuple[float, float, float]:
        s = self.slice_coordinate_m
        x = self.u_axis[0] * u_m + self.v_axis[0] * v_m + self.normal_axis[0] * s
        y = self.u_axis[1] * u_m + self.v_axis[1] * v_m + self.normal_axis[1] * s
        z = self.u_axis[2] * u_m + self.v_axis[2] * v_m + self.normal_axis[2] * s
        return (float(x), float(y), float(z))

    def to_dict(self, *, include_geometry: bool = False) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "support_id": self.support_id,
            "object_id": self.object_id,
            "discretization": self.discretization,
            "plane": self.plane,
            "requested_plane": self.requested_plane,
            "orientation_sign": self.orientation_sign,
            "u_axis": list(self.u_axis),
            "v_axis": list(self.v_axis),
            "normal_axis": list(self.normal_axis),
            "origin_m": list(self.origin_m),
            "grid_shape_uv": list(self.grid_shape_uv) if self.grid_shape_uv is not None else None,
            "cell_size_uv_m": list(self.cell_size_uv_m) if self.cell_size_uv_m is not None else None,
            "layer_index": self.layer_index,
            "slice_coordinate_m": self.slice_coordinate_m,
            "thickness_weight_m": self.thickness_weight_m,
            "slice_mode": self.slice_mode,
            "fe_order": self.fe_order,
            "mesh_revision": self.mesh_revision,
            "periodic_axes": list(self.periodic_axes),
            "period_vectors_uv_m": [
                list(vec) if vec is not None else None for vec in self.period_vectors_uv_m
            ],
            "roi_bounds_uv_m": list(self.roi_bounds_uv_m) if self.roi_bounds_uv_m is not None else None,
            "method_id": self.method_id,
            "quality": self.quality,
            "reason_codes": list(self.reason_codes),
        }
        if include_geometry:
            payload["active_mask"] = (
                self.active_mask.astype(bool).tolist() if self.active_mask is not None else None
            )
            payload["vertices_uv_m"] = (
                self.vertices_uv_m.tolist() if self.vertices_uv_m is not None else None
            )
            payload["vertices_xyz_m"] = (
                self.vertices_xyz_m.tolist() if self.vertices_xyz_m is not None else None
            )
            payload["triangles"] = (
                self.triangles.tolist() if self.triangles is not None else None
            )
        return payload

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> "TextureSupportV1":
        raw_pvecs = data.get("period_vectors_uv_m") or [None, None]
        pvecs = (
            tuple(float(x) for x in raw_pvecs[0]) if raw_pvecs[0] is not None else None,
            tuple(float(x) for x in raw_pvecs[1]) if raw_pvecs[1] is not None else None,
        )
        return cls(
            support_id=str(data["support_id"]),
            object_id=str(data.get("object_id", "default")),
            discretization=data.get("discretization", "fdm"),
            plane=data.get("plane", "xy"),
            requested_plane=data.get("requested_plane", data.get("plane", "xy")),
            orientation_sign=int(data.get("orientation_sign", 1)),  # type: ignore[arg-type]
            u_axis=tuple(float(x) for x in data.get("u_axis", (1.0, 0.0, 0.0))),  # type: ignore[arg-type]
            v_axis=tuple(float(x) for x in data.get("v_axis", (0.0, 1.0, 0.0))),  # type: ignore[arg-type]
            normal_axis=tuple(float(x) for x in data.get("normal_axis", (0.0, 0.0, 1.0))),  # type: ignore[arg-type]
            origin_m=tuple(float(x) for x in data.get("origin_m", (0.0, 0.0, 0.0))),  # type: ignore[arg-type]
            grid_shape_uv=(
                (int(data["grid_shape_uv"][0]), int(data["grid_shape_uv"][1]))
                if data.get("grid_shape_uv") is not None
                else None
            ),
            cell_size_uv_m=(
                (float(data["cell_size_uv_m"][0]), float(data["cell_size_uv_m"][1]))
                if data.get("cell_size_uv_m") is not None
                else None
            ),
            layer_index=int(data["layer_index"]) if data.get("layer_index") is not None else None,
            slice_coordinate_m=float(data.get("slice_coordinate_m", 0.0)),
            thickness_weight_m=(
                float(data["thickness_weight_m"]) if data.get("thickness_weight_m") is not None else None
            ),
            slice_mode=data.get("slice_mode", "fdm_layer"),
            fe_order=int(data["fe_order"]) if data.get("fe_order") is not None else None,
            mesh_revision=data.get("mesh_revision"),
            periodic_axes=(
                bool((data.get("periodic_axes") or (False, False))[0]),
                bool((data.get("periodic_axes") or (False, False))[1]),
            ),
            period_vectors_uv_m=pvecs,  # type: ignore[arg-type]
            roi_bounds_uv_m=(
                tuple(float(x) for x in data["roi_bounds_uv_m"])  # type: ignore[arg-type]
                if data.get("roi_bounds_uv_m") is not None
                else None
            ),
            active_mask=(
                np.asarray(data["active_mask"], dtype=bool)
                if data.get("active_mask") is not None
                else None
            ),
            vertices_uv_m=(
                np.asarray(data["vertices_uv_m"], dtype=np.float64)
                if data.get("vertices_uv_m") is not None
                else None
            ),
            vertices_xyz_m=(
                np.asarray(data["vertices_xyz_m"], dtype=np.float64)
                if data.get("vertices_xyz_m") is not None
                else None
            ),
            triangles=(
                np.asarray(data["triangles"], dtype=np.int64)
                if data.get("triangles") is not None
                else None
            ),
            method_id=str(data.get("method_id", "berg_luscher_0940_v1")),
            quality=data.get("quality", "ok"),
            reason_codes=tuple(data.get("reason_codes") or ()),
        )


@dataclass(frozen=True)
class TextureFrameV1:
    """One verified magnetization frame ready for planar/section texture measurement."""

    frame_id: str
    sequence: int
    source_step: int | None
    source_time_s: float | None
    time_kind: TimeKind
    magnetization: NDArray[np.float64] | None
    support: TextureSupportV1
    source_id: str = ""
    field_revision: int | str | None = None
    mesh_revision: int | str | None = None
    space_fingerprint: str = ""
    sample_hash: str = ""
    storage_index: int | None = None
    energy_J: float | None = None
    units: str = "unit_direction"
    quality: QualityCode = "ok"
    reason_codes: tuple[QualityCode, ...] = ()

    @classmethod
    def build(
        cls,
        *,
        sequence: int,
        magnetization: NDArray[Any] | None,
        support: TextureSupportV1,
        source_id: str = "src_memory",
        source_step: int | None = None,
        source_time_s: float | None = None,
        time_kind: TimeKind = "physical_s",
        field_revision: int | str | None = None,
        mesh_revision: int | str | None = None,
        storage_index: int | None = None,
        energy_J: float | None = None,
        units: str = "unit_direction",
        quality: QualityCode = "ok",
        reason_codes: Sequence[QualityCode] = (),
    ) -> "TextureFrameV1":
        arr = None if magnetization is None else np.asarray(magnetization, dtype=np.float64)
        s_hash = "missing" if arr is None else array_sha256(arr)
        sp_fp = support.space_fingerprint()
        fid = deterministic_id(
            "frm",
            source_id,
            sequence,
            source_step,
            source_time_s,
            time_kind,
            sp_fp,
            s_hash,
        )
        codes = merge_reason_codes(reason_codes, support.reason_codes, None if quality == "ok" else quality)
        resolved_quality = primary_quality(codes, default=quality)
        clean_energy = (
            float(energy_J)
            if energy_J is not None and math.isfinite(float(energy_J))
            else None
        )
        return cls(
            frame_id=fid,
            sequence=int(sequence),
            source_step=int(source_step) if source_step is not None else None,
            source_time_s=float(source_time_s) if source_time_s is not None else None,
            time_kind=time_kind,
            magnetization=arr,
            support=support,
            source_id=source_id,
            field_revision=field_revision,
            mesh_revision=mesh_revision if mesh_revision is not None else support.mesh_revision,
            space_fingerprint=sp_fp,
            sample_hash=s_hash,
            storage_index=storage_index,
            energy_J=clean_energy,
            units=units,
            quality=resolved_quality,
            reason_codes=codes,
        )

    def to_metadata_dict(self) -> dict[str, Any]:
        return {
            "frame_id": self.frame_id,
            "sequence": self.sequence,
            "source_id": self.source_id,
            "source_step": self.source_step,
            "source_time_s": self.source_time_s,
            "time_kind": self.time_kind,
            "field_revision": self.field_revision,
            "mesh_revision": self.mesh_revision,
            "space_fingerprint": self.space_fingerprint,
            "sample_hash": self.sample_hash,
            "storage_index": self.storage_index,
            "energy_J": self.energy_J,
            "units": self.units,
            "quality": self.quality,
            "reason_codes": list(self.reason_codes),
        }


@dataclass(frozen=True)
class TextureDetectionV1:
    """Single-frame localized texture measurement and quality breakdown."""

    detection_id: str
    frame_id: str
    object_id: str
    texture_class: TextureClass
    center_m: tuple[float, float] | None
    center_method: Literal[
        "signed_charge_moment",
        "contour_centroid",
        "vortex_subpixel_fit",
        "bimeron_charge_moment",
        "skyrmionium_ring_center",
        "legacy_skyrmion_v1",
        "none",
    ] = "signed_charge_moment"
    center_xyz_m: tuple[float, float, float] | None = None
    contour_center_m: tuple[float, float] | None = None
    subpixel_center_m: tuple[float, float] | None = None
    q_local: float | None = None
    winding: int | None = None
    polarity: int | None = None
    circulation: int | None = None
    helicity_rad: float | None = None
    area_m2: float | None = None
    radius_m: float | None = None
    core_radius_m: float | None = None
    axes_m: tuple[float, float] | None = None
    orientation_rad: float | None = None
    perimeter_m: float | None = None
    circularity: float | None = None
    wall_width_m: float | None = None
    wall_width_method: str | None = None
    contour_uv_m: NDArray[np.float64] | None = None
    inner_contour_uv_m: NDArray[np.float64] | None = None
    component_count: int = 1
    subcomponents: tuple[dict[str, Any], ...] = ()
    center_uncertainty_m: tuple[float, float] | None = None
    center_covariance_m2: tuple[tuple[float, float], tuple[float, float]] | None = None
    confidence: float = 1.0
    topology_quality: QualityCode = "ok"
    fit_quality: QualityCode = "ok"
    quality: QualityCode = "ok"
    reason_codes: tuple[QualityCode, ...] = ()

    @property
    def class_name(self) -> TextureClass:
        return self.texture_class

    @property
    def x_m(self) -> float | None:
        return self.center_m[0] if self.center_m is not None else None

    @property
    def y_m(self) -> float | None:
        return self.center_m[1] if self.center_m is not None else None

    def to_dict(self, *, include_contours: bool = True) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "detection_id": self.detection_id,
            "frame_id": self.frame_id,
            "object_id": self.object_id,
            "class": self.texture_class,
            "texture_class": self.texture_class,
            "center_m": list(self.center_m) if self.center_m is not None else None,
            "center_xyz_m": list(self.center_xyz_m) if self.center_xyz_m is not None else None,
            "center_method": self.center_method,
            "contour_center_m": list(self.contour_center_m) if self.contour_center_m is not None else None,
            "subpixel_center_m": list(self.subpixel_center_m) if self.subpixel_center_m is not None else None,
            "q_local": self.q_local,
            "winding": self.winding,
            "polarity": self.polarity,
            "circulation": self.circulation,
            "helicity_rad": self.helicity_rad,
            "area_m2": self.area_m2,
            "radius_m": self.radius_m,
            "core_radius_m": self.core_radius_m,
            "axes_m": list(self.axes_m) if self.axes_m is not None else None,
            "orientation_rad": self.orientation_rad,
            "perimeter_m": self.perimeter_m,
            "circularity": self.circularity,
            "wall_width_m": self.wall_width_m,
            "wall_width_method": self.wall_width_method,
            "component_count": self.component_count,
            "subcomponents": [dict(c) for c in self.subcomponents],
            "center_uncertainty_m": (
                list(self.center_uncertainty_m) if self.center_uncertainty_m is not None else None
            ),
            "center_covariance_m2": (
                [list(row) for row in self.center_covariance_m2]
                if self.center_covariance_m2 is not None
                else None
            ),
            "confidence": self.confidence,
            "topology_quality": self.topology_quality,
            "fit_quality": self.fit_quality,
            "quality": self.quality,
            "reason_codes": list(self.reason_codes),
        }
        if include_contours:
            payload["contour_uv_m"] = (
                self.contour_uv_m.tolist() if self.contour_uv_m is not None else None
            )
            payload["inner_contour_uv_m"] = (
                self.inner_contour_uv_m.tolist() if self.inner_contour_uv_m is not None else None
            )
        return payload

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> "TextureDetectionV1":
        t_cls = data.get("texture_class") or data.get("class") or "unclassified"
        cov = data.get("center_covariance_m2")
        return cls(
            detection_id=str(data["detection_id"]),
            frame_id=str(data.get("frame_id", "")),
            object_id=str(data.get("object_id", "default")),
            texture_class=t_cls,  # type: ignore[arg-type]
            center_m=(
                (float(data["center_m"][0]), float(data["center_m"][1]))
                if data.get("center_m") is not None
                else None
            ),
            center_xyz_m=(
                (float(data["center_xyz_m"][0]), float(data["center_xyz_m"][1]), float(data["center_xyz_m"][2]))
                if data.get("center_xyz_m") is not None
                else None
            ),
            center_method=data.get("center_method", "signed_charge_moment"),
            contour_center_m=(
                (float(data["contour_center_m"][0]), float(data["contour_center_m"][1]))
                if data.get("contour_center_m") is not None
                else None
            ),
            subpixel_center_m=(
                (float(data["subpixel_center_m"][0]), float(data["subpixel_center_m"][1]))
                if data.get("subpixel_center_m") is not None
                else None
            ),
            q_local=float(data["q_local"]) if data.get("q_local") is not None else None,
            winding=int(data["winding"]) if data.get("winding") is not None else None,
            polarity=int(data["polarity"]) if data.get("polarity") is not None else None,
            circulation=int(data["circulation"]) if data.get("circulation") is not None else None,
            helicity_rad=float(data["helicity_rad"]) if data.get("helicity_rad") is not None else None,
            area_m2=float(data["area_m2"]) if data.get("area_m2") is not None else None,
            radius_m=float(data["radius_m"]) if data.get("radius_m") is not None else None,
            core_radius_m=float(data["core_radius_m"]) if data.get("core_radius_m") is not None else None,
            axes_m=(
                (float(data["axes_m"][0]), float(data["axes_m"][1]))
                if data.get("axes_m") is not None
                else None
            ),
            orientation_rad=float(data["orientation_rad"]) if data.get("orientation_rad") is not None else None,
            perimeter_m=float(data["perimeter_m"]) if data.get("perimeter_m") is not None else None,
            circularity=float(data["circularity"]) if data.get("circularity") is not None else None,
            wall_width_m=float(data["wall_width_m"]) if data.get("wall_width_m") is not None else None,
            wall_width_method=data.get("wall_width_method"),
            contour_uv_m=(
                np.asarray(data["contour_uv_m"], dtype=np.float64)
                if data.get("contour_uv_m") is not None
                else None
            ),
            inner_contour_uv_m=(
                np.asarray(data["inner_contour_uv_m"], dtype=np.float64)
                if data.get("inner_contour_uv_m") is not None
                else None
            ),
            component_count=int(data.get("component_count", 1)),
            subcomponents=tuple(dict(item) for item in (data.get("subcomponents") or ())),
            center_uncertainty_m=(
                (float(data["center_uncertainty_m"][0]), float(data["center_uncertainty_m"][1]))
                if data.get("center_uncertainty_m") is not None
                else None
            ),
            center_covariance_m2=(
                ((float(cov[0][0]), float(cov[0][1])), (float(cov[1][0]), float(cov[1][1])))
                if cov is not None
                else None
            ),
            confidence=float(data.get("confidence", 1.0)),
            topology_quality=data.get("topology_quality", "ok"),
            fit_quality=data.get("fit_quality", "ok"),
            quality=data.get("quality", "ok"),
            reason_codes=tuple(data.get("reason_codes") or ()),
        )


@dataclass(frozen=True)
class TextureTrackSampleV1:
    """One linked trajectory sample with periodic unwrapping, causal velocity, and association quality."""

    analysis_id: str
    track_id: str
    segment_id: str
    frame_id: str
    sequence: int
    time_s: float | None
    object_id: str
    detection_id: str | None
    texture_class: TextureClass
    wrapped_m: tuple[float, float] | None
    unwrapped_m: tuple[float, float] | None
    image_shift: tuple[int, int] = (0, 0)
    velocity_m_s: tuple[float, float] | None = None
    q_local: float | None = None
    polarity: int | None = None
    winding: int | None = None
    circulation: int | None = None
    helicity_rad: float | None = None
    radius_m: float | None = None
    energy_J: float | None = None
    association_cost: float | None = None
    alternative_cost: float | None = None
    ambiguity_margin: float | None = None
    predecessor_sample_id: str | None = None
    predecessor_detection_id: str | None = None
    legacy_status: str | None = None
    center_covariance_m2: tuple[tuple[float, float], tuple[float, float]] | None = None
    quality: QualityCode = "ok"
    reason_codes: tuple[QualityCode, ...] = ()

    @property
    def sample_id(self) -> str:
        return deterministic_id("smp", self.analysis_id, self.track_id, self.sequence, self.frame_id)

    @property
    def x_m(self) -> float | None:
        pos = self.unwrapped_m if self.unwrapped_m is not None else self.wrapped_m
        return pos[0] if pos is not None else None

    @property
    def y_m(self) -> float | None:
        pos = self.unwrapped_m if self.unwrapped_m is not None else self.wrapped_m
        return pos[1] if pos is not None else None

    @property
    def vx_m_s(self) -> float | None:
        return self.velocity_m_s[0] if self.velocity_m_s is not None else None

    @property
    def vy_m_s(self) -> float | None:
        return self.velocity_m_s[1] if self.velocity_m_s is not None else None

    def to_dict(self) -> dict[str, Any]:
        return {
            "sample_id": self.sample_id,
            "analysis_id": self.analysis_id,
            "track_id": self.track_id,
            "segment_id": self.segment_id,
            "frame_id": self.frame_id,
            "sequence": self.sequence,
            "time_s": self.time_s,
            "object_id": self.object_id,
            "detection_id": self.detection_id,
            "texture_class": self.texture_class,
            "wrapped_m": list(self.wrapped_m) if self.wrapped_m is not None else None,
            "unwrapped_m": list(self.unwrapped_m) if self.unwrapped_m is not None else None,
            "image_shift": list(self.image_shift),
            "velocity_m_s": list(self.velocity_m_s) if self.velocity_m_s is not None else None,
            "q_local": self.q_local,
            "polarity": self.polarity,
            "winding": self.winding,
            "circulation": self.circulation,
            "helicity_rad": self.helicity_rad,
            "radius_m": self.radius_m,
            "energy_J": self.energy_J,
            "association_cost": self.association_cost,
            "alternative_cost": self.alternative_cost,
            "ambiguity_margin": self.ambiguity_margin,
            "predecessor_sample_id": self.predecessor_sample_id,
            "predecessor_detection_id": self.predecessor_detection_id,
            "legacy_status": self.legacy_status,
            "center_covariance_m2": (
                [list(row) for row in self.center_covariance_m2]
                if self.center_covariance_m2 is not None
                else None
            ),
            "quality": self.quality,
            "reason_codes": list(self.reason_codes),
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> "TextureTrackSampleV1":
        cov = data.get("center_covariance_m2")
        return cls(
            analysis_id=str(data["analysis_id"]),
            track_id=str(data["track_id"]),
            segment_id=str(data["segment_id"]),
            frame_id=str(data["frame_id"]),
            sequence=int(data["sequence"]),
            time_s=float(data["time_s"]) if data.get("time_s") is not None else None,
            object_id=str(data.get("object_id", "default")),
            detection_id=data.get("detection_id"),
            texture_class=data.get("texture_class", "unclassified"),
            wrapped_m=(
                (float(data["wrapped_m"][0]), float(data["wrapped_m"][1]))
                if data.get("wrapped_m") is not None
                else None
            ),
            unwrapped_m=(
                (float(data["unwrapped_m"][0]), float(data["unwrapped_m"][1]))
                if data.get("unwrapped_m") is not None
                else None
            ),
            image_shift=(
                int((data.get("image_shift") or (0, 0))[0]),
                int((data.get("image_shift") or (0, 0))[1]),
            ),
            velocity_m_s=(
                (float(data["velocity_m_s"][0]), float(data["velocity_m_s"][1]))
                if data.get("velocity_m_s") is not None
                else None
            ),
            q_local=float(data["q_local"]) if data.get("q_local") is not None else None,
            polarity=int(data["polarity"]) if data.get("polarity") is not None else None,
            winding=int(data["winding"]) if data.get("winding") is not None else None,
            circulation=int(data["circulation"]) if data.get("circulation") is not None else None,
            helicity_rad=float(data["helicity_rad"]) if data.get("helicity_rad") is not None else None,
            radius_m=float(data["radius_m"]) if data.get("radius_m") is not None else None,
            energy_J=float(data["energy_J"]) if data.get("energy_J") is not None else None,
            association_cost=(
                float(data["association_cost"]) if data.get("association_cost") is not None else None
            ),
            alternative_cost=(
                float(data["alternative_cost"]) if data.get("alternative_cost") is not None else None
            ),
            ambiguity_margin=(
                float(data["ambiguity_margin"]) if data.get("ambiguity_margin") is not None else None
            ),
            predecessor_sample_id=data.get("predecessor_sample_id"),
            predecessor_detection_id=data.get("predecessor_detection_id"),
            legacy_status=data.get("legacy_status"),
            center_covariance_m2=(
                ((float(cov[0][0]), float(cov[0][1])), (float(cov[1][0]), float(cov[1][1])))
                if cov is not None
                else None
            ),
            quality=data.get("quality", "ok"),
            reason_codes=tuple(data.get("reason_codes") or ()),
        )


@dataclass(frozen=True)
class TextureEventV1:
    """Topological or tracking identity event recorded in the trajectory journal."""

    event_id: str
    kind: TextureEventKind
    status: TextureEventStatus
    t_begin_s: float | None
    t_end_s: float | None
    frame_begin_seq: int = 0
    frame_end_seq: int = 0
    object_id: str = "default"
    before_ids: tuple[str, ...] = ()
    after_ids: tuple[str, ...] = ()
    position_uv_m: tuple[float, float] | None = None
    evidence_refs: tuple[str, ...] = ()
    confidence: float = 1.0
    reason_codes: tuple[QualityCode, ...] = ()
    details: dict[str, Any] = field(default_factory=dict)

    def to_dict(self) -> dict[str, Any]:
        return {
            "event_id": self.event_id,
            "kind": self.kind,
            "status": self.status,
            "t_begin_s": self.t_begin_s,
            "t_end_s": self.t_end_s,
            "frame_begin_seq": self.frame_begin_seq,
            "frame_end_seq": self.frame_end_seq,
            "object_id": self.object_id,
            "before_ids": list(self.before_ids),
            "after_ids": list(self.after_ids),
            "position_uv_m": list(self.position_uv_m) if self.position_uv_m is not None else None,
            "evidence_refs": list(self.evidence_refs),
            "confidence": self.confidence,
            "reason_codes": list(self.reason_codes),
            "details": dict(self.details),
        }

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> "TextureEventV1":
        return cls(
            event_id=str(data["event_id"]),
            kind=data["kind"],
            status=data["status"],
            t_begin_s=float(data["t_begin_s"]) if data.get("t_begin_s") is not None else None,
            t_end_s=float(data["t_end_s"]) if data.get("t_end_s") is not None else None,
            frame_begin_seq=int(data.get("frame_begin_seq", 0)),
            frame_end_seq=int(data.get("frame_end_seq", 0)),
            object_id=str(data.get("object_id", "default")),
            before_ids=tuple(str(x) for x in (data.get("before_ids") or ())),
            after_ids=tuple(str(x) for x in (data.get("after_ids") or ())),
            position_uv_m=(
                (float(data["position_uv_m"][0]), float(data["position_uv_m"][1]))
                if data.get("position_uv_m") is not None
                else None
            ),
            evidence_refs=tuple(str(x) for x in (data.get("evidence_refs") or ())),
            confidence=float(data.get("confidence", 1.0)),
            reason_codes=tuple(data.get("reason_codes") or ()),
            details=dict(data.get("details") or {}),
        )


@dataclass(frozen=True)
class TextureFrameResultV1:
    """Single-frame topological summary, partition balance, and detected cores."""

    frame_id: str
    sequence: int
    time_s: float | None
    time_kind: TimeKind
    object_id: str
    scene_class: Literal["uniform", "stripe", "localized_textures", "invalid"]
    q_total: float | None
    q_assigned: float | None
    q_unassigned_residual: float | None
    total_area_m2: float
    assigned_area_m2: float
    unassigned_area_m2: float
    detections: tuple[TextureDetectionV1, ...]
    triangle_charges: NDArray[np.float64] | None = None
    energy_J: float | None = None
    quality: QualityCode = "ok"
    reason_codes: tuple[QualityCode, ...] = ()
    _detection_count_override: int | None = None

    def to_summary_dict(self) -> dict[str, Any]:
        det_cnt = (
            self._detection_count_override
            if self._detection_count_override is not None
            else len(self.detections)
        )
        return {
            "frame_id": self.frame_id,
            "sequence": self.sequence,
            "time_s": self.time_s,
            "time_kind": self.time_kind,
            "object_id": self.object_id,
            "scene_class": self.scene_class,
            "q_total": self.q_total,
            "q_assigned": self.q_assigned,
            "q_unassigned_residual": self.q_unassigned_residual,
            "total_area_m2": self.total_area_m2,
            "assigned_area_m2": self.assigned_area_m2,
            "unassigned_area_m2": self.unassigned_area_m2,
            "detection_count": det_cnt,
            "energy_J": self.energy_J,
            "quality": self.quality,
            "reason_codes": list(self.reason_codes),
        }

    @classmethod
    def summary_from_dict(cls, data: Mapping[str, Any]) -> "TextureFrameResultV1":
        return cls(
            frame_id=str(data["frame_id"]),
            sequence=int(data["sequence"]),
            time_s=float(data["time_s"]) if data.get("time_s") is not None else None,
            time_kind=data.get("time_kind", "physical_s"),
            object_id=str(data.get("object_id", "default")),
            scene_class=data.get("scene_class", "localized_textures"),
            q_total=float(data["q_total"]) if data.get("q_total") is not None else None,
            q_assigned=float(data["q_assigned"]) if data.get("q_assigned") is not None else None,
            q_unassigned_residual=(
                float(data["q_unassigned_residual"])
                if data.get("q_unassigned_residual") is not None
                else None
            ),
            total_area_m2=float(data.get("total_area_m2", 0.0)),
            assigned_area_m2=float(data.get("assigned_area_m2", 0.0)),
            unassigned_area_m2=float(data.get("unassigned_area_m2", 0.0)),
            detections=(),
            triangle_charges=None,
            energy_J=float(data["energy_J"]) if data.get("energy_J") is not None else None,
            quality=data.get("quality", "ok"),
            reason_codes=tuple(data.get("reason_codes") or ()),
            _detection_count_override=(
                int(data["detection_count"]) if data.get("detection_count") is not None else None
            ),
        )


@dataclass(frozen=True)
class TextureResultV1:
    """Versioned handle and manifest for a completed or partial magnetic-texture analysis."""

    schema: Literal["fullmag.magnetic_textures.v1"] = TEXTURE_SCHEMA_V1
    algorithm_version: str = ALGORITHM_VERSION_V1
    analysis_id: str = ""
    source: TextureSourceV1 = field(
        default_factory=lambda: TextureSourceV1(source_id="src_empty")
    )
    support: TextureSupportV1 = field(
        default_factory=lambda: TextureSupportV1(support_id="sup_empty")
    )
    config: TextureConfigV1 = field(default_factory=TextureConfigV1)
    provenance: dict[str, Any] = field(default_factory=dict)
    frame_summaries: tuple[TextureFrameResultV1, ...] = ()
    detections: tuple[TextureDetectionV1, ...] = ()
    tracks: tuple[TextureTrackSampleV1, ...] = ()
    events: tuple[TextureEventV1, ...] = ()
    gaps: tuple[dict[str, Any], ...] = ()
    coverage: dict[str, Any] = field(default_factory=dict)
    axes_units: dict[str, str] = field(
        default_factory=lambda: {
            "time": "s",
            "position": "m",
            "velocity": "m/s",
            "charge": "1",
            "angle": "rad",
            "area": "m^2",
            "energy": "J",
        }
    )
    data_hashes: dict[str, str] = field(default_factory=dict)
    complete: bool = True
    store_path: Path | None = None

    def track_ids(self) -> tuple[str, ...]:
        seen: list[str] = []
        for sample in self.tracks:
            if sample.track_id not in seen:
                seen.append(sample.track_id)
        return tuple(seen)

    def get_track(self, track_id: str) -> tuple[TextureTrackSampleV1, ...]:
        return tuple(s for s in self.tracks if s.track_id == track_id)

    def iter_tracks(
        self,
        *,
        track_id: str | None = None,
        t_min_s: float | None = None,
        t_max_s: float | None = None,
        seq_min: int | None = None,
        seq_max: int | None = None,
    ) -> Iterator[TextureTrackSampleV1]:
        for sample in self.tracks:
            if track_id is not None and sample.track_id != track_id:
                continue
            if seq_min is not None and sample.sequence < seq_min:
                continue
            if seq_max is not None and sample.sequence > seq_max:
                continue
            if t_min_s is not None and (sample.time_s is None or sample.time_s < t_min_s):
                continue
            if t_max_s is not None and (sample.time_s is None or sample.time_s > t_max_s):
                continue
            yield sample

    def detections_for_frame(self, frame_id: str) -> tuple[TextureDetectionV1, ...]:
        return tuple(d for d in self.detections if d.frame_id == frame_id)

    def with_store_path(self, path: Path) -> "TextureResultV1":
        return replace(self, store_path=path)

    def to_dict(self, *, include_records: bool = True, include_contours: bool = True) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "schema": self.schema,
            "algorithm_version": self.algorithm_version,
            "analysis_id": self.analysis_id,
            "complete": self.complete,
            "source": self.source.to_dict(),
            "support": self.support.to_dict(include_geometry=False),
            "config": self.config.to_dict(),
            "provenance": dict(self.provenance),
            "coverage": dict(self.coverage),
            "gaps": [dict(g) for g in self.gaps],
            "axes_units": dict(self.axes_units),
            "data_hashes": dict(self.data_hashes),
        }
        if include_records:
            payload["frame_summaries"] = [f.to_summary_dict() for f in self.frame_summaries]
            payload["detections"] = [
                d.to_dict(include_contours=include_contours) for d in self.detections
            ]
            payload["tracks"] = [t.to_dict() for t in self.tracks]
            payload["events"] = [e.to_dict() for e in self.events]
        return payload

    @classmethod
    def from_dict(cls, data: Mapping[str, Any], *, store_path: Path | None = None) -> "TextureResultV1":
        if data.get("schema") != TEXTURE_SCHEMA_V1:
            raise ValueError(
                f"Expected schema {TEXTURE_SCHEMA_V1!r}, got {data.get('schema')!r}"
            )
        return cls(
            schema=TEXTURE_SCHEMA_V1,
            algorithm_version=str(data.get("algorithm_version", ALGORITHM_VERSION_V1)),
            analysis_id=str(data["analysis_id"]),
            source=TextureSourceV1.from_dict(data["source"]),
            support=TextureSupportV1.from_dict(data["support"]),
            config=TextureConfigV1.from_dict(data.get("config")),
            provenance=dict(data.get("provenance") or {}),
            frame_summaries=tuple(
                TextureFrameResultV1.summary_from_dict(item)
                for item in (data.get("frame_summaries") or ())
            ),
            detections=tuple(
                TextureDetectionV1.from_dict(item)
                for item in (data.get("detections") or ())
            ),
            tracks=tuple(
                TextureTrackSampleV1.from_dict(item)
                for item in (data.get("tracks") or ())
            ),
            events=tuple(
                TextureEventV1.from_dict(item)
                for item in (data.get("events") or ())
            ),
            gaps=tuple(dict(item) for item in (data.get("gaps") or ())),
            coverage=dict(data.get("coverage") or {}),
            axes_units=dict(data.get("axes_units") or {}),
            data_hashes=dict(data.get("data_hashes") or {}),
            complete=bool(data.get("complete", True)),
            store_path=store_path,
        )
