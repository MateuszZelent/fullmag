"""Typed Python DSL models for scheduled live and offline magnetic-texture monitors."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
import copy
from dataclasses import dataclass, field
import json
import math
from numbers import Integral
import re
from types import MappingProxyType
from typing import Literal, TypeAlias
import uuid

from fullmag._validation import require_finite, require_non_empty

TexturePlaneLiteral: TypeAlias = Literal["xy", "xz", "yz", "auto"]
TextureSliceModeLiteral: TypeAlias = Literal[
    "auto",
    "midplane",
    "coordinate",
    "layer_index",
    "layer",
    "slab_average",
    "depth_profile",
]
TextureStoragePolicyLiteral: TypeAlias = Literal["preview", "tracks", "replayable"]
TextureFamilyLiteral: TypeAlias = Literal["auto", "vortex", "skyrmion", "lattice"]
TextureAnalysisDeviceLiteral: TypeAlias = Literal["cpu", "gpu", "auto"]

_ALLOWED_PLANES: frozenset[str] = frozenset({"xy", "xz", "yz", "auto"})
_CANONICAL_SLICE_MODES: frozenset[str] = frozenset(
    {
        "auto",
        "midplane",
        "coordinate",
        "layer_index",
        "slab_average",
        "depth_profile",
    }
)
_SLICE_MODE_ALIASES: dict[str, str] = {
    "auto": "auto",
    "midplane": "midplane",
    "coordinate": "coordinate",
    "position": "coordinate",
    "z_coordinate": "coordinate",
    "plane_sample": "coordinate",
    "layer_index": "layer_index",
    "layer": "layer_index",
    "slab_average": "slab_average",
    "depth_profile": "depth_profile",
    "profile": "depth_profile",
    "layer_profile": "depth_profile",
}
_ALLOWED_STORAGE_POLICIES: frozenset[str] = frozenset(
    {"preview", "tracks", "replayable"}
)
_ALLOWED_TEXTURE_FAMILIES: frozenset[str] = frozenset(
    {"auto", "vortex", "skyrmion", "lattice"}
)
_ALLOWED_ANALYSIS_DEVICES: frozenset[str] = frozenset({"cpu", "gpu", "auto"})


def _texture_monitor_id(name: str) -> str:
    slug = re.sub(r"[^a-z0-9]+", "-", name.strip().lower()).strip("-")
    prefix = slug or "texture-monitor"
    return f"{prefix}-{uuid.uuid4().hex[:12]}"


def _choice_str(value: object, allowed: frozenset[str], label: str) -> str:
    if not isinstance(value, str):
        raise ValueError(f"{label} must be one of {sorted(allowed)}, got {value!r}")
    normalized = require_non_empty(value, label).strip().lower()
    if normalized not in allowed:
        choices = ", ".join(sorted(allowed))
        raise ValueError(f"{label} must be one of: {choices}; got {value!r}")
    return normalized


def _normalize_slice_mode(value: object, label: str = "support.slice_mode") -> str:
    if not isinstance(value, str):
        raise ValueError(
            f"{label} must be one of {sorted(_CANONICAL_SLICE_MODES)}, got {value!r}"
        )
    key = require_non_empty(value, label).strip().lower()
    canonical = _SLICE_MODE_ALIASES.get(key)
    if canonical is None:
        choices = ", ".join(sorted(_CANONICAL_SLICE_MODES))
        raise ValueError(f"{label} must be one of: {choices}; got {value!r}")
    return canonical


def _normalize_roi_bounds(
    value: object,
) -> tuple[float, float, float, float]:
    """Normalize Flat [4], Pairs [[2], [2]], or Named {u_min_m..v_max_m} ROI bounds."""
    if isinstance(value, (str, bytes, bytearray)):
        raise ValueError(
            "support.roi_bounds_m must be (u_min, u_max, v_min, v_max), [[u0, u1], [v0, v1]], or {u_min_m..v_max_m}"
        )
    raw_four: tuple[object, object, object, object]
    if isinstance(value, Mapping):
        required = ("u_min_m", "u_max_m", "v_min_m", "v_max_m")
        if set(value.keys()) != set(required):
            raise ValueError(
                "support.roi_bounds_m mapping must have exact keys {'u_min_m', 'u_max_m', 'v_min_m', 'v_max_m'}"
            )
        raw_four = (
            value["u_min_m"],
            value["u_max_m"],
            value["v_min_m"],
            value["v_max_m"],
        )
    elif isinstance(value, Sequence):
        seq = tuple(value)
        if (
            len(seq) == 2
            and isinstance(seq[0], Sequence)
            and not isinstance(seq[0], (str, bytes, bytearray))
            and isinstance(seq[1], Sequence)
            and not isinstance(seq[1], (str, bytes, bytearray))
        ):
            p0 = tuple(seq[0])
            p1 = tuple(seq[1])
            if len(p0) != 2 or len(p1) != 2:
                raise ValueError(
                    "support.roi_bounds_m nested pairs must have shape [[u_min, u_max], [v_min, v_max]]"
                )
            raw_four = (p0[0], p0[1], p1[0], p1[1])
        elif len(seq) == 4:
            raw_four = (seq[0], seq[1], seq[2], seq[3])
        else:
            raise ValueError(
                "support.roi_bounds_m must contain 4 numbers or 2 [min, max] pairs"
            )
    else:
        raise ValueError(
            "support.roi_bounds_m must be a sequence or mapping of finite bounds"
        )

    if any(
        isinstance(v, bool) or not isinstance(v, (int, float))
        for v in raw_four
    ):
        raise ValueError(
            "support.roi_bounds_m must contain 4 finite numbers (u_min, u_max, v_min, v_max)"
        )
    u_min = require_finite(float(raw_four[0]), "roi_bounds_m[0]")
    u_max = require_finite(float(raw_four[1]), "roi_bounds_m[1]")
    v_min = require_finite(float(raw_four[2]), "roi_bounds_m[2]")
    v_max = require_finite(float(raw_four[3]), "roi_bounds_m[3]")
    if u_min >= u_max or v_min >= v_max:
        raise ValueError(
            "support.roi_bounds_m requires u_min < u_max and v_min < v_max"
        )
    return (u_min, u_max, v_min, v_max)


def _optional_non_empty_str(value: object, label: str) -> str | None:
    if value is None:
        return None
    if not isinstance(value, str):
        raise ValueError(f"{label} must be a non-empty string or None")
    cleaned = value.strip()
    if not cleaned:
        raise ValueError(f"{label} must not be empty or whitespace")
    return cleaned


@dataclass(frozen=True, slots=True)
class TextureSupportSpec:
    """Physical planar/volumetric support specification for a ``TextureMonitor``."""

    plane: TexturePlaneLiteral = "xy"
    slice_mode: TextureSliceModeLiteral = "midplane"
    slice_coordinate_m: float | None = None
    layer_index: int | None = None
    slab_thickness_m: float | None = None
    object_id: str | None = None
    region_id: str | None = None
    mask_id: str | None = None
    roi_bounds_m: tuple[float, float, float, float] | None = None

    def __post_init__(self) -> None:
        plane = _choice_str(self.plane, _ALLOWED_PLANES, "support.plane")
        slice_mode = _normalize_slice_mode(self.slice_mode, "support.slice_mode")
        object_id = _optional_non_empty_str(self.object_id, "support.object_id")
        region_id = _optional_non_empty_str(self.region_id, "support.region_id")
        mask_id = _optional_non_empty_str(self.mask_id, "support.mask_id")

        if region_id is not None and object_id is None:
            raise ValueError(
                "support.region_id requires an explicit support.object_id"
            )

        coord: float | None = None
        if self.slice_coordinate_m is not None:
            if isinstance(self.slice_coordinate_m, bool) or not isinstance(
                self.slice_coordinate_m, (int, float)
            ):
                raise ValueError("support.slice_coordinate_m must be a finite float")
            coord = require_finite(
                float(self.slice_coordinate_m), "support.slice_coordinate_m"
            )
        if slice_mode == "coordinate" and coord is None:
            raise ValueError(
                "support.slice_mode='coordinate' requires finite slice_coordinate_m"
            )

        layer_idx: int | None = None
        if self.layer_index is not None:
            if isinstance(self.layer_index, bool) or not isinstance(
                self.layer_index, Integral
            ):
                raise ValueError("support.layer_index must be a non-negative integer")
            layer_idx = int(self.layer_index)
            if layer_idx < 0:
                raise ValueError("support.layer_index must be >= 0")
        if slice_mode == "layer_index" and layer_idx is None:
            raise ValueError(
                "support.slice_mode='layer_index' requires a non-negative layer_index"
            )

        thickness: float | None = None
        if self.slab_thickness_m is not None:
            if isinstance(self.slab_thickness_m, bool) or not isinstance(
                self.slab_thickness_m, (int, float)
            ):
                raise ValueError("support.slab_thickness_m must be a positive float")
            thickness = require_finite(
                float(self.slab_thickness_m), "support.slab_thickness_m"
            )
            if thickness <= 0.0:
                raise ValueError("support.slab_thickness_m must be > 0")
        if slice_mode == "slab_average" and thickness is None:
            raise ValueError(
                "support.slice_mode='slab_average' requires positive slab_thickness_m"
            )

        roi: tuple[float, float, float, float] | None = None
        if self.roi_bounds_m is not None:
            roi = _normalize_roi_bounds(self.roi_bounds_m)

        object.__setattr__(self, "plane", plane)
        object.__setattr__(self, "slice_mode", slice_mode)
        object.__setattr__(self, "slice_coordinate_m", coord)
        object.__setattr__(self, "layer_index", layer_idx)
        object.__setattr__(self, "slab_thickness_m", thickness)
        object.__setattr__(self, "object_id", object_id)
        object.__setattr__(self, "region_id", region_id)
        object.__setattr__(self, "mask_id", mask_id)
        object.__setattr__(self, "roi_bounds_m", roi)

    @classmethod
    def xy(
        cls,
        *,
        object_id: str | None = None,
        position: float | None = None,
        layer_index: int | None = None,
        roi_bounds_m: Sequence[float] | None = None,
    ) -> "TextureSupportSpec":
        if position is not None:
            mode: TextureSliceModeLiteral = "coordinate"
        elif layer_index is not None:
            mode = "layer_index"
        else:
            mode = "midplane"
        return cls(
            plane="xy",
            slice_mode=mode,
            slice_coordinate_m=position,
            layer_index=layer_index,
            object_id=object_id,
            roi_bounds_m=tuple(roi_bounds_m) if roi_bounds_m is not None else None,  # type: ignore[arg-type]
        )

    @classmethod
    def coerce(
        cls,
        value: "TextureSupportSpec | Mapping[str, object] | None",
        *,
        fallback_object_id: str | None = None,
    ) -> "TextureSupportSpec":
        if value is None:
            return cls(object_id=fallback_object_id)
        if isinstance(value, cls):
            if (
                fallback_object_id is not None
                and value.object_id is not None
                and value.object_id != fallback_object_id
            ):
                raise ValueError(
                    f"conflicting object_id {fallback_object_id!r} vs support.object_id {value.object_id!r}"
                )
            if value.object_id is None and fallback_object_id is not None:
                return cls(
                    plane=value.plane,
                    slice_mode=value.slice_mode,
                    slice_coordinate_m=value.slice_coordinate_m,
                    layer_index=value.layer_index,
                    slab_thickness_m=value.slab_thickness_m,
                    object_id=fallback_object_id,
                    region_id=value.region_id,
                    mask_id=value.mask_id,
                    roi_bounds_m=value.roi_bounds_m,
                )
            return value
        if isinstance(value, Mapping):
            return cls.from_ir(value, fallback_object_id=fallback_object_id)
        raise TypeError(
            "support must be a TextureSupportSpec, mapping, or None"
        )

    @classmethod
    def from_ir(
        cls,
        payload: Mapping[str, object],
        *,
        fallback_object_id: str | None = None,
    ) -> "TextureSupportSpec":
        if not isinstance(payload, Mapping):
            raise TypeError("TextureSupportSpec payload must be a mapping")
        allowed_keys = {
            "plane",
            "slice_mode",
            "slice_coordinate_m",
            "layer_index",
            "slab_thickness_m",
            "object_id",
            "region_id",
            "mask_id",
            "roi_bounds_m",
        }
        unknown = sorted(set(payload.keys()) - allowed_keys)
        if unknown:
            raise ValueError(
                f"unknown TextureSupportSpec field(s): {', '.join(unknown)}"
            )
        raw_obj = payload.get("object_id")
        if (
            fallback_object_id is not None
            and raw_obj is not None
            and str(raw_obj).strip() != fallback_object_id
        ):
            raise ValueError(
                f"conflicting object_id {fallback_object_id!r} vs support.object_id {raw_obj!r}"
            )
        resolved_obj = (
            raw_obj if raw_obj is not None else fallback_object_id
        )
        raw_roi = payload.get("roi_bounds_m")
        return cls(
            plane=payload.get("plane", "xy"),  # type: ignore[arg-type]
            slice_mode=payload.get("slice_mode", "midplane"),  # type: ignore[arg-type]
            slice_coordinate_m=payload.get("slice_coordinate_m"),  # type: ignore[arg-type]
            layer_index=payload.get("layer_index"),  # type: ignore[arg-type]
            slab_thickness_m=payload.get("slab_thickness_m"),  # type: ignore[arg-type]
            object_id=resolved_obj,  # type: ignore[arg-type]
            region_id=payload.get("region_id"),  # type: ignore[arg-type]
            mask_id=payload.get("mask_id"),  # type: ignore[arg-type]
            roi_bounds_m=raw_roi,  # type: ignore[arg-type]
        )

    def to_ir(self) -> dict[str, object]:
        result: dict[str, object] = {
            "plane": self.plane,
            "slice_mode": self.slice_mode,
        }
        if self.slice_coordinate_m is not None:
            result["slice_coordinate_m"] = self.slice_coordinate_m
        if self.layer_index is not None:
            result["layer_index"] = self.layer_index
        if self.slab_thickness_m is not None:
            result["slab_thickness_m"] = self.slab_thickness_m
        if self.object_id is not None:
            result["object_id"] = self.object_id
        if self.region_id is not None:
            result["region_id"] = self.region_id
        if self.mask_id is not None:
            result["mask_id"] = self.mask_id
        if self.roi_bounds_m is not None:
            result["roi_bounds_m"] = list(self.roi_bounds_m)
        return result


@dataclass(frozen=True, slots=True)
class TextureMonitorConfig:
    """Detection and tracking configuration for a ``TextureMonitor``."""

    texture_family: TextureFamilyLiteral = "auto"
    min_abs_mz: float = 0.5
    charge_threshold: float = 0.25
    max_cores: int | None = None
    power: float = 4.0
    extra: Mapping[str, object] = field(default_factory=dict)

    def __post_init__(self) -> None:
        family = _choice_str(
            self.texture_family, _ALLOWED_TEXTURE_FAMILIES, "config.texture_family"
        )
        if isinstance(self.min_abs_mz, bool) or not isinstance(
            self.min_abs_mz, (int, float)
        ):
            raise ValueError("config.min_abs_mz must be a float in [0, 1]")
        min_mz = require_finite(float(self.min_abs_mz), "config.min_abs_mz")
        if min_mz < 0.0 or min_mz > 1.0:
            raise ValueError("config.min_abs_mz must lie in [0.0, 1.0]")

        if isinstance(self.charge_threshold, bool) or not isinstance(
            self.charge_threshold, (int, float)
        ):
            raise ValueError("config.charge_threshold must be a positive float")
        q_thresh = require_finite(
            float(self.charge_threshold), "config.charge_threshold"
        )
        if q_thresh <= 0.0 or q_thresh > 2.0:
            raise ValueError("config.charge_threshold must lie in (0.0, 2.0]")

        max_c: int | None = None
        if self.max_cores is not None:
            if isinstance(self.max_cores, bool) or not isinstance(
                self.max_cores, Integral
            ):
                raise ValueError("config.max_cores must be a positive integer or None")
            max_c = int(self.max_cores)
            if max_c < 1:
                raise ValueError("config.max_cores must be >= 1")

        if isinstance(self.power, bool) or not isinstance(self.power, (int, float)):
            raise ValueError("config.power must be a positive float")
        pwr = require_finite(float(self.power), "config.power")
        if pwr <= 0.0:
            raise ValueError("config.power must be > 0")

        if not isinstance(self.extra, Mapping):
            raise TypeError("config.extra must be a JSON-serializable mapping")
        reserved = {
            "texture_family",
            "min_abs_mz",
            "charge_threshold",
            "max_cores",
            "power",
        }
        cleaned_extra: dict[str, object] = {}
        for k, v in self.extra.items():
            if not isinstance(k, str) or not k.strip():
                raise ValueError("config extra keys must be non-empty strings")
            key_s = k.strip()
            if key_s in reserved:
                raise ValueError(
                    f"config.extra must not duplicate reserved field {key_s!r}"
                )
            cleaned_extra[key_s] = copy.deepcopy(v)
        try:
            json.dumps(cleaned_extra, allow_nan=False)
        except (TypeError, ValueError) as exc:
            raise ValueError(
                f"config extra fields must be finite JSON-serializable values: {exc}"
            ) from exc

        object.__setattr__(self, "texture_family", family)
        object.__setattr__(self, "min_abs_mz", min_mz)
        object.__setattr__(self, "charge_threshold", q_thresh)
        object.__setattr__(self, "max_cores", max_c)
        object.__setattr__(self, "power", pwr)
        object.__setattr__(self, "extra", MappingProxyType(cleaned_extra))

    @classmethod
    def coerce(
        cls,
        value: "TextureMonitorConfig | Mapping[str, object] | None",
        *,
        texture_family_override: str | None = None,
    ) -> "TextureMonitorConfig":
        if value is None:
            return cls(
                texture_family=(
                    texture_family_override or "auto"  # type: ignore[arg-type]
                )
            )
        if isinstance(value, cls):
            if (
                texture_family_override is not None
                and value.texture_family != texture_family_override
            ):
                return cls(
                    texture_family=texture_family_override,  # type: ignore[arg-type]
                    min_abs_mz=value.min_abs_mz,
                    charge_threshold=value.charge_threshold,
                    max_cores=value.max_cores,
                    power=value.power,
                    extra=dict(value.extra),
                )
            return value
        if isinstance(value, Mapping):
            return cls.from_ir(
                value, texture_family_override=texture_family_override
            )
        raise TypeError("config must be a TextureMonitorConfig, mapping, or None")

    @classmethod
    def from_ir(
        cls,
        payload: Mapping[str, object],
        *,
        texture_family_override: str | None = None,
    ) -> "TextureMonitorConfig":
        if not isinstance(payload, Mapping):
            raise TypeError("TextureMonitorConfig payload must be a mapping")
        known = {
            "texture_family",
            "min_abs_mz",
            "charge_threshold",
            "max_cores",
            "power",
        }
        extra_map = {k: v for k, v in payload.items() if k not in known}
        family = (
            texture_family_override
            if texture_family_override is not None
            else payload.get("texture_family", "auto")
        )
        return cls(
            texture_family=family,  # type: ignore[arg-type]
            min_abs_mz=payload.get("min_abs_mz", 0.5),  # type: ignore[arg-type]
            charge_threshold=payload.get("charge_threshold", 0.25),  # type: ignore[arg-type]
            max_cores=payload.get("max_cores"),  # type: ignore[arg-type]
            power=payload.get("power", 4.0),  # type: ignore[arg-type]
            extra=extra_map,
        )

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = dict(self.extra)
        payload["texture_family"] = self.texture_family
        payload["min_abs_mz"] = self.min_abs_mz
        payload["charge_threshold"] = self.charge_threshold
        payload["power"] = self.power
        if self.max_cores is not None:
            payload["max_cores"] = self.max_cores
        return payload


@dataclass(frozen=True, slots=True)
class TextureMonitor:
    """Scheduled magnetic-texture measurement output lowered into ``sampling.outputs``."""

    name: str
    every_s: float
    support: TextureSupportSpec = field(default_factory=TextureSupportSpec)
    stage_id: str | None = None
    object_id: str | None = None
    storage: TextureStoragePolicyLiteral = "replayable"
    config: TextureMonitorConfig = field(default_factory=TextureMonitorConfig)
    analysis_device: TextureAnalysisDeviceLiteral = "cpu"
    monitor_id: str | None = None
    _allow_unsupported_device: bool = field(
        default=False, repr=False, compare=False
    )

    def __post_init__(self) -> None:
        cleaned_name = require_non_empty(self.name, "name")
        resolved_id = (
            _texture_monitor_id(cleaned_name)
            if self.monitor_id is None
            else require_non_empty(self.monitor_id, "monitor_id")
        )
        if isinstance(self.every_s, bool) or not isinstance(
            self.every_s, (int, float)
        ):
            raise ValueError("every_s must be a positive finite float in seconds")
        every_val = require_finite(float(self.every_s), "every_s")
        if every_val <= 0.0:
            raise ValueError("every_s must be strictly positive (> 0)")

        cleaned_stage = _optional_non_empty_str(self.stage_id, "stage_id")
        cleaned_obj = _optional_non_empty_str(self.object_id, "object_id")
        coerced_support = TextureSupportSpec.coerce(
            self.support, fallback_object_id=cleaned_obj
        )
        resolved_obj = coerced_support.object_id or cleaned_obj

        storage_policy = _choice_str(
            self.storage, _ALLOWED_STORAGE_POLICIES, "storage"
        )
        coerced_config = TextureMonitorConfig.coerce(self.config)
        device = _choice_str(
            self.analysis_device, _ALLOWED_ANALYSIS_DEVICES, "analysis_device"
        )
        if device == "gpu" and not self._allow_unsupported_device:
            raise ValueError(
                "analysis_device='gpu' is not supported in magnetic_textures.v1 "
                "(CPU-only analysis); use 'cpu' or 'auto' without silent CPU fallback"
            )

        object.__setattr__(self, "name", cleaned_name)
        object.__setattr__(self, "monitor_id", resolved_id)
        object.__setattr__(self, "every_s", every_val)
        object.__setattr__(self, "stage_id", cleaned_stage)
        object.__setattr__(self, "object_id", resolved_obj)
        object.__setattr__(self, "support", coerced_support)
        object.__setattr__(self, "storage", storage_policy)
        object.__setattr__(self, "config", coerced_config)
        object.__setattr__(self, "analysis_device", device)

    @property
    def id(self) -> str:
        assert self.monitor_id is not None
        return self.monitor_id

    @property
    def plane(self) -> TexturePlaneLiteral:
        return self.support.plane

    @property
    def storage_policy(self) -> TextureStoragePolicyLiteral:
        return self.storage

    @property
    def texture_family(self) -> TextureFamilyLiteral:
        return self.config.texture_family

    @classmethod
    def from_ir(
        cls,
        payload: Mapping[str, object],
        *,
        allow_unsupported_device: bool = False,
    ) -> "TextureMonitor":
        if not isinstance(payload, Mapping):
            raise TypeError("TextureMonitor IR payload must be a mapping")
        kind = payload.get("kind")
        if kind is not None and kind != "texture_monitor":
            raise ValueError(
                f"expected kind='texture_monitor', got {kind!r}"
            )
        raw_obj = payload.get("object_id")
        support = TextureSupportSpec.coerce(
            payload.get("support"),  # type: ignore[arg-type]
            fallback_object_id=str(raw_obj) if raw_obj is not None else None,
        )
        family_top = payload.get("texture_family")
        config = TextureMonitorConfig.coerce(
            payload.get("config"),  # type: ignore[arg-type]
            texture_family_override=(
                str(family_top) if isinstance(family_top, str) else None
            ),
        )
        raw_storage = payload.get("storage_policy", payload.get("storage", "replayable"))
        raw_id = payload.get("monitor_id", payload.get("id"))
        raw_every = (
            payload["every_s"]
            if "every_s" in payload and payload["every_s"] is not None
            else payload.get("every_seconds")
        )
        return cls(
            monitor_id=str(raw_id) if raw_id is not None else None,
            name=str(payload.get("name") or ""),
            stage_id=(
                str(payload["stage_id"])
                if payload.get("stage_id") is not None
                else None
            ),
            object_id=support.object_id,
            support=support,
            every_s=raw_every,  # type: ignore[arg-type]
            storage=str(raw_storage),  # type: ignore[arg-type]
            config=config,
            analysis_device=str(payload.get("analysis_device", "cpu")),  # type: ignore[arg-type]
            _allow_unsupported_device=allow_unsupported_device,
        )

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "texture_monitor",
            "monitor_id": self.id,
            "name": self.name,
        }
        if self.stage_id is not None:
            payload["stage_id"] = self.stage_id
        if self.object_id is not None:
            payload["object_id"] = self.object_id
        payload["support"] = self.support.to_ir()
        payload["every_s"] = self.every_s
        payload["storage_policy"] = self.storage
        payload["texture_family"] = self.config.texture_family
        payload["analysis_device"] = self.analysis_device
        payload["config"] = self.config.to_ir()
        return payload


__all__ = [
    "TextureAnalysisDeviceLiteral",
    "TextureFamilyLiteral",
    "TextureMonitor",
    "TextureMonitorConfig",
    "TexturePlaneLiteral",
    "TextureSliceModeLiteral",
    "TextureStoragePolicyLiteral",
    "TextureSupportSpec",
]
