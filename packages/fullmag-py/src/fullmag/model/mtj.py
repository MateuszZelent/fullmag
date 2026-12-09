"""Canonical multilayer MTJ interface and tunnel-barrier DSL models.

Implements the physical authoring primitives documented in ``docs/physics/1010``
and ``docs/physics/1020`` and freezes JSON payloads matching
``docs/specs/mtj-dynamics-runtime-contract-v1.md`` §3.1–§3.3.
"""

from __future__ import annotations

from dataclasses import dataclass, field
import math
from typing import Any, Mapping, Sequence

from fullmag._validation import (
    as_vector3,
    require_finite,
    require_non_empty,
    require_non_negative,
    require_positive,
)

_BOX_FACES = frozenset({"top", "bottom", "left", "right", "front", "back"})
_AXIAL_CAPS = frozenset({"top", "bottom"})
_MULTILAYER_AXES = frozenset({"x", "y", "z"})
_AF_MODELS = frozenset({"static_unidirectional", "mauri_domain_wall", "granular_thermal_af"})
_BREAKDOWN_POLICIES = frozenset({"abort_stage", "warn_and_record"})
_REFRESH_MODES = frozenset({"per_rk_stage", "unit_bias_linear_scaling", "magnetization_threshold"})
_BARRIER_FORMULATIONS = frozenset({"broken_h1_robin", "volumetric_effective_sigma"})
_AXIS_NORM_MIN = 1.0e-12


def resolve_mtj_object_id(target: object, field_name: str = "target") -> str:
    """Resolve an object identifier from a handle, magnet, or string."""
    if isinstance(target, str):
        return require_non_empty(target, field_name)
    for attr in ("object_id", "_name", "name"):
        value = getattr(target, attr, None)
        if isinstance(value, str) and value.strip():
            return value.strip()
    raise TypeError(f"{field_name} must be a geometry/magnet handle or non-empty object name")


def _normalize_unit_vector3(value: Sequence[float], field_name: str) -> tuple[float, float, float]:
    vec = as_vector3(value, field_name)
    if not all(math.isfinite(component) for component in vec):
        raise ValueError(f"{field_name} must contain only finite components")
    norm = math.sqrt(vec[0] * vec[0] + vec[1] * vec[1] + vec[2] * vec[2])
    if not math.isfinite(norm) or norm <= _AXIS_NORM_MIN:
        raise ValueError(f"{field_name} norm must be > {_AXIS_NORM_MIN:g}")
    if math.isclose(norm, 1.0, rel_tol=0.0, abs_tol=1.0e-15):
        return vec
    return (vec[0] / norm, vec[1] / norm, vec[2] / norm)


@dataclass(frozen=True, slots=True)
class SurfaceSelector:
    """Typed generalized surface selector matching §3.1 ``SurfaceSelectorIR``."""

    kind: str
    object_id: str | None = None
    face: str | None = None
    cap: str | None = None
    marker_name: str | None = None
    minus_object_id: str | None = None
    plus_object_id: str | None = None
    normal: tuple[float, float, float] | None = None
    lower_object_id: str | None = None
    upper_object_id: str | None = None
    axis: str | None = None

    def __post_init__(self) -> None:
        if self.kind == "box_face":
            obj = require_non_empty(self.object_id or "", "object_id")
            face = require_non_empty(self.face or "", "face").lower()
            if face not in _BOX_FACES:
                raise ValueError(f"box_face selector face must be in {sorted(_BOX_FACES)!r}, got {face!r}")
            object.__setattr__(self, "object_id", obj)
            object.__setattr__(self, "face", face)
        elif self.kind == "axial_cap":
            obj = require_non_empty(self.object_id or "", "object_id")
            cap = require_non_empty(self.cap or "", "cap").lower()
            if cap not in _AXIAL_CAPS:
                raise ValueError(f"axial_cap selector cap must be in {sorted(_AXIAL_CAPS)!r}, got {cap!r}")
            object.__setattr__(self, "object_id", obj)
            object.__setattr__(self, "cap", cap)
        elif self.kind == "interface_marker":
            marker = require_non_empty(self.marker_name or "", "marker_name")
            minus_id = require_non_empty(self.minus_object_id or "", "minus_object_id")
            plus_id = require_non_empty(self.plus_object_id or "", "plus_object_id")
            if self.normal is None:
                raise ValueError("interface_marker requires normal")
            normal = _normalize_unit_vector3(self.normal, "normal")
            object.__setattr__(self, "marker_name", marker)
            object.__setattr__(self, "minus_object_id", minus_id)
            object.__setattr__(self, "plus_object_id", plus_id)
            object.__setattr__(self, "normal", normal)
        elif self.kind == "multilayer_face_pair":
            lower = require_non_empty(self.lower_object_id or "", "lower_object_id")
            upper = require_non_empty(self.upper_object_id or "", "upper_object_id")
            axis = require_non_empty(self.axis or "", "axis").lower()
            if axis not in _MULTILAYER_AXES:
                raise ValueError(
                    f"multilayer_face_pair axis must be in {sorted(_MULTILAYER_AXES)!r}, got {axis!r}"
                )
            object.__setattr__(self, "lower_object_id", lower)
            object.__setattr__(self, "upper_object_id", upper)
            object.__setattr__(self, "axis", axis)
        else:
            raise ValueError(f"unsupported SurfaceSelector kind {self.kind!r}")

    @staticmethod
    def box_face(target: object, face: str) -> "SurfaceSelector":
        return SurfaceSelector(
            kind="box_face",
            object_id=resolve_mtj_object_id(target, "target"),
            face=face,
        )

    @staticmethod
    def axial_cap(target: object, cap: str) -> "SurfaceSelector":
        return SurfaceSelector(
            kind="axial_cap",
            object_id=resolve_mtj_object_id(target, "target"),
            cap=cap,
        )

    @staticmethod
    def interface_marker(
        marker_name: str,
        minus_side: object,
        plus_side: object,
        normal: Sequence[float] = (0.0, 0.0, 1.0),
    ) -> "SurfaceSelector":
        return SurfaceSelector(
            kind="interface_marker",
            marker_name=marker_name,
            minus_object_id=resolve_mtj_object_id(minus_side, "minus_side"),
            plus_object_id=resolve_mtj_object_id(plus_side, "plus_side"),
            normal=tuple(float(v) for v in as_vector3(normal, "normal")),
        )

    @staticmethod
    def multilayer_face_pair(
        lower: object,
        upper: object,
        axis: str = "z",
    ) -> "SurfaceSelector":
        return SurfaceSelector(
            kind="multilayer_face_pair",
            lower_object_id=resolve_mtj_object_id(lower, "lower"),
            upper_object_id=resolve_mtj_object_id(upper, "upper"),
            axis=axis,
        )

    def to_ir(self) -> dict[str, object]:
        if self.kind == "box_face":
            return {"kind": "box_face", "object_id": self.object_id, "face": self.face}
        if self.kind == "axial_cap":
            return {"kind": "axial_cap", "object_id": self.object_id, "cap": self.cap}
        if self.kind == "interface_marker":
            return {
                "kind": "interface_marker",
                "marker_name": self.marker_name,
                "minus_object_id": self.minus_object_id,
                "plus_object_id": self.plus_object_id,
                "normal": list(self.normal or (0.0, 0.0, 1.0)),
            }
        return {
            "kind": "multilayer_face_pair",
            "lower_object_id": self.lower_object_id,
            "upper_object_id": self.upper_object_id,
            "axis": self.axis,
        }


def coerce_single_surface_selector(target: object, selector: SurfaceSelector | str) -> SurfaceSelector:
    if isinstance(selector, SurfaceSelector):
        return selector
    text = require_non_empty(str(selector), "surface_selector").strip()
    lowered = text.lower()
    if lowered in _BOX_FACES:
        return SurfaceSelector.box_face(target, lowered)
    if lowered.startswith("axial_cap:"):
        cap = lowered.split(":", 1)[1].strip()
        return SurfaceSelector.axial_cap(target, cap)
    if lowered.startswith("marker:"):
        marker = text.split(":", 1)[1].strip()
        obj = resolve_mtj_object_id(target, "target")
        return SurfaceSelector.interface_marker(marker, obj, obj, normal=(0.0, 0.0, 1.0))
    raise ValueError(
        f"surface_selector must be a SurfaceSelector, a box face in {sorted(_BOX_FACES)!r}, "
        f"'axial_cap:<top|bottom>', or 'marker:<name>'; got {selector!r}"
    )


def coerce_pair_surface_selector(
    reference_side: object,
    free_side: object,
    selector: SurfaceSelector | str | None,
) -> SurfaceSelector:
    if isinstance(selector, SurfaceSelector):
        return selector
    ref_id = resolve_mtj_object_id(reference_side, "reference_side")
    free_id = resolve_mtj_object_id(free_side, "free_side")
    if selector is None:
        return SurfaceSelector.multilayer_face_pair(ref_id, free_id, axis="z")
    text = require_non_empty(str(selector), "surface_selector").strip()
    if text.lower().startswith("marker:"):
        marker = text.split(":", 1)[1].strip()
        return SurfaceSelector.interface_marker(marker, ref_id, free_id, normal=(0.0, 0.0, 1.0))
    if text.lower() in {"auto", "auto_facing", "multilayer_face_pair"}:
        return SurfaceSelector.multilayer_face_pair(ref_id, free_id, axis="z")
    raise ValueError(f"unsupported pair surface_selector {selector!r}")


@dataclass(frozen=True, slots=True)
class ExchangeBiasInterface:
    """Interfacial exchange-bias pinning contract matching ``1010`` and §3.2."""

    target: object
    J_eb: float
    direction: Sequence[float]
    K_rot: float = 0.0
    surface_selector: SurfaceSelector | str = "bottom"
    af_model: str = "static_unidirectional"
    af_thickness_m: float | None = None
    af_anisotropy_Jpm3: float | None = None
    af_grain_size_m: float | None = None
    af_seed: int | None = None
    id: str | None = None
    enabled: bool = True
    _selector_ir: SurfaceSelector = field(init=False, repr=False, compare=False)
    _target_object_id: str = field(init=False, repr=False, compare=False)
    _resolved_id: str = field(init=False, repr=False, compare=False)
    _unit_direction: tuple[float, float, float] = field(init=False, repr=False, compare=False)

    def __post_init__(self) -> None:
        target_id = resolve_mtj_object_id(self.target, "target")
        selector_obj = coerce_single_surface_selector(target_id, self.surface_selector)
        j_eb = require_non_negative(float(self.J_eb), "J_eb")
        k_rot = require_non_negative(float(self.K_rot), "K_rot")
        unit_dir = _normalize_unit_vector3(self.direction, "direction")
        af_model = require_non_empty(str(self.af_model), "af_model").strip().lower()
        if af_model not in _AF_MODELS:
            raise ValueError(f"af_model must be one of {sorted(_AF_MODELS)!r}, got {self.af_model!r}")
        if self.af_thickness_m is not None:
            object.__setattr__(self, "af_thickness_m", require_positive(float(self.af_thickness_m), "af_thickness_m"))
        if self.af_anisotropy_Jpm3 is not None:
            object.__setattr__(
                self,
                "af_anisotropy_Jpm3",
                require_non_negative(float(self.af_anisotropy_Jpm3), "af_anisotropy_Jpm3"),
            )
        if self.af_grain_size_m is not None:
            object.__setattr__(
                self,
                "af_grain_size_m",
                require_positive(float(self.af_grain_size_m), "af_grain_size_m"),
            )
        if self.af_seed is not None:
            if isinstance(self.af_seed, bool) or not isinstance(self.af_seed, int) or self.af_seed < 0:
                raise ValueError("af_seed must be a non-negative integer")
        if not isinstance(self.enabled, bool):
            raise TypeError("enabled must be a bool")
        resolved_id = (
            require_non_empty(self.id, "id")
            if self.id is not None
            else f"eb:{target_id}"
        )
        object.__setattr__(self, "J_eb", j_eb)
        object.__setattr__(self, "K_rot", k_rot)
        object.__setattr__(self, "direction", unit_dir)
        object.__setattr__(self, "af_model", af_model)
        object.__setattr__(self, "id", resolved_id)
        object.__setattr__(self, "_selector_ir", selector_obj)
        object.__setattr__(self, "_target_object_id", target_id)
        object.__setattr__(self, "_resolved_id", resolved_id)
        object.__setattr__(self, "_unit_direction", unit_dir)

    @property
    def target_object_id(self) -> str:
        return self._target_object_id

    @property
    def formula_version(self) -> str:
        if self.af_model == "static_unidirectional":
            return "exchange_bias_unidirectional.fullmag.v1"
        return "exchange_bias_rotatable_af.fullmag.v1"

    def to_ir(self) -> dict[str, object]:
        return {
            "id": self._resolved_id,
            "schema_version": "mtj_exchange_bias.v1",
            "formula_version": self.formula_version,
            "surface_selector": self._selector_ir.to_ir(),
            "J_eb": self.J_eb,
            "K_rot": self.K_rot,
            "direction": list(self._unit_direction),
            "af_model": self.af_model,
            "af_thickness_m": self.af_thickness_m,
            "af_anisotropy_Jpm3": self.af_anisotropy_Jpm3,
            "af_grain_size_m": self.af_grain_size_m,
            "af_seed": self.af_seed,
            "enabled": bool(self.enabled),
        }


@dataclass(frozen=True, slots=True)
class InterfacialAnisotropy:
    """Interfacial PMA + optional linear VCMA term matching ``1010`` and §3.2."""

    target: object
    K_s: float
    normal: Sequence[float] = (0.0, 0.0, 1.0)
    surface_selector: SurfaceSelector | str = "bottom"
    vcma_xi: float = 0.0
    barrier_thickness: float | None = None
    tunnel_barrier_id: str | None = None
    id: str | None = None
    enabled: bool = True
    _selector_ir: SurfaceSelector = field(init=False, repr=False, compare=False)
    _target_object_id: str = field(init=False, repr=False, compare=False)
    _resolved_id: str = field(init=False, repr=False, compare=False)
    _unit_normal: tuple[float, float, float] = field(init=False, repr=False, compare=False)

    def __post_init__(self) -> None:
        target_id = resolve_mtj_object_id(self.target, "target")
        selector_obj = coerce_single_surface_selector(target_id, self.surface_selector)
        k_s = require_finite(float(self.K_s), "K_s")
        vcma_xi = require_finite(float(self.vcma_xi), "vcma_xi")
        unit_normal = _normalize_unit_vector3(self.normal, "normal")
        barrier_thickness = (
            require_positive(float(self.barrier_thickness), "barrier_thickness")
            if self.barrier_thickness is not None
            else None
        )
        tunnel_barrier_id = (
            require_non_empty(self.tunnel_barrier_id, "tunnel_barrier_id")
            if self.tunnel_barrier_id is not None
            else None
        )
        if vcma_xi != 0.0:
            if barrier_thickness is None:
                raise ValueError("barrier_thickness is required when vcma_xi != 0.0")
        if not isinstance(self.enabled, bool):
            raise TypeError("enabled must be a bool")
        resolved_id = (
            require_non_empty(self.id, "id")
            if self.id is not None
            else f"ipma:{target_id}"
        )
        object.__setattr__(self, "K_s", k_s)
        object.__setattr__(self, "vcma_xi", vcma_xi)
        object.__setattr__(self, "normal", unit_normal)
        object.__setattr__(self, "barrier_thickness", barrier_thickness)
        object.__setattr__(self, "tunnel_barrier_id", tunnel_barrier_id)
        object.__setattr__(self, "id", resolved_id)
        object.__setattr__(self, "_selector_ir", selector_obj)
        object.__setattr__(self, "_target_object_id", target_id)
        object.__setattr__(self, "_resolved_id", resolved_id)
        object.__setattr__(self, "_unit_normal", unit_normal)

    @property
    def target_object_id(self) -> str:
        return self._target_object_id

    def to_ir(self) -> dict[str, object]:
        return {
            "id": self._resolved_id,
            "schema_version": "mtj_interfacial_anisotropy.v1",
            "formula_version": "interfacial_pma_vcma.fullmag.v1",
            "surface_selector": self._selector_ir.to_ir(),
            "K_s": self.K_s,
            "vcma_xi": self.vcma_xi,
            "barrier_thickness": self.barrier_thickness,
            "normal": list(self._unit_normal),
            "tunnel_barrier_id": self.tunnel_barrier_id,
            "enabled": bool(self.enabled),
        }


@dataclass(frozen=True, slots=True)
class TunnelBarrierInterface:
    """Tunnel barrier conductance, BDR chord roll-off, and interfacial torkance (§3.3)."""

    reference_side: object
    free_side: object
    ra_p: float | None = None
    tmr_0: float | None = None
    g_p: float | None = None
    g_ap: float | None = None
    v_half: float | None = None
    bdr_c1_p: float = 0.0
    bdr_c2_p: float = 0.0
    bdr_c1_ap: float = 0.0
    bdr_c2_ap: float = 0.0
    torkance_dl_a1: float = 0.0
    torkance_dl_a2: float = 0.0
    torkance_fl_b0: float = 0.0
    torkance_fl_b1: float = 0.0
    torkance_fl_b2: float = 0.0
    v_breakdown: float = 1.5
    breakdown_policy: str = "abort_stage"
    refresh_mode: str = "per_rk_stage"
    refresh_epsilon_m: float | None = None
    barrier_formulation: str = "broken_h1_robin"
    barrier_thickness_m: float | None = None
    reaction_on_reference: bool = True
    surface_selector: SurfaceSelector | str | None = None
    id: str | None = None
    enabled: bool = True
    _selector_ir: SurfaceSelector = field(init=False, repr=False, compare=False)
    _resolved_id: str = field(init=False, repr=False, compare=False)

    def __post_init__(self) -> None:
        selector_obj = coerce_pair_surface_selector(
            self.reference_side, self.free_side, self.surface_selector
        )
        has_ra_pair = self.ra_p is not None or self.tmr_0 is not None
        has_g_pair = self.g_p is not None or self.g_ap is not None
        if has_ra_pair and has_g_pair:
            raise ValueError(
                "mtj_tunnel_conductance_conflict: specify either (ra_p, tmr_0) or (g_p, g_ap), not both"
            )
        if not has_ra_pair and not has_g_pair:
            raise ValueError(
                "mtj_tunnel_conductance_conflict: must specify either (ra_p, tmr_0) or (g_p, g_ap)"
            )
        if has_ra_pair:
            if self.ra_p is None or self.tmr_0 is None:
                raise ValueError("both ra_p and tmr_0 must be provided together")
            ra_p = require_positive(float(self.ra_p), "ra_p")
            tmr_0 = require_non_negative(float(self.tmr_0), "tmr_0")
            g_p_derived = 1.0 / ra_p
            g_ap_derived = g_p_derived / (1.0 + tmr_0)
            object.__setattr__(self, "ra_p", ra_p)
            object.__setattr__(self, "tmr_0", tmr_0)
            object.__setattr__(self, "g_p", None)
            object.__setattr__(self, "g_ap", None)
            _ = g_ap_derived
        else:
            if self.g_p is None or self.g_ap is None:
                raise ValueError("both g_p and g_ap must be provided together")
            g_p = require_positive(float(self.g_p), "g_p")
            g_ap = require_positive(float(self.g_ap), "g_ap")
            if g_ap > g_p:
                raise ValueError("g_ap must be <= g_p")
            object.__setattr__(self, "g_p", g_p)
            object.__setattr__(self, "g_ap", g_ap)
        if self.v_half is not None:
            object.__setattr__(self, "v_half", require_positive(float(self.v_half), "v_half"))
        for attr in (
            "bdr_c1_p",
            "bdr_c1_ap",
            "torkance_dl_a1",
            "torkance_dl_a2",
            "torkance_fl_b0",
            "torkance_fl_b1",
            "torkance_fl_b2",
        ):
            object.__setattr__(self, attr, require_finite(float(getattr(self, attr)), attr))
        for attr in ("bdr_c2_p", "bdr_c2_ap"):
            object.__setattr__(self, attr, require_non_negative(float(getattr(self, attr)), attr))
        v_bd = require_positive(float(self.v_breakdown), "v_breakdown")
        breakdown_policy = require_non_empty(str(self.breakdown_policy), "breakdown_policy").lower()
        if breakdown_policy not in _BREAKDOWN_POLICIES:
            raise ValueError(
                f"breakdown_policy must be in {sorted(_BREAKDOWN_POLICIES)!r}, got {self.breakdown_policy!r}"
            )
        refresh_mode = require_non_empty(str(self.refresh_mode), "refresh_mode").lower()
        if refresh_mode not in _REFRESH_MODES:
            raise ValueError(f"refresh_mode must be in {sorted(_REFRESH_MODES)!r}, got {self.refresh_mode!r}")
        if self.refresh_epsilon_m is not None:
            object.__setattr__(
                self,
                "refresh_epsilon_m",
                require_positive(float(self.refresh_epsilon_m), "refresh_epsilon_m"),
            )
        barrier_formulation = require_non_empty(
            str(self.barrier_formulation), "barrier_formulation"
        ).lower()
        if barrier_formulation not in _BARRIER_FORMULATIONS:
            raise ValueError(
                f"barrier_formulation must be in {sorted(_BARRIER_FORMULATIONS)!r}, got {self.barrier_formulation!r}"
            )
        if self.barrier_thickness_m is not None:
            object.__setattr__(
                self,
                "barrier_thickness_m",
                require_positive(float(self.barrier_thickness_m), "barrier_thickness_m"),
            )
        if barrier_formulation == "volumetric_effective_sigma" and self.barrier_thickness_m is None:
            raise ValueError(
                "mtj_volumetric_sigma_missing_thickness: barrier_thickness_m is required when "
                "barrier_formulation == 'volumetric_effective_sigma'"
            )
        if not isinstance(self.reaction_on_reference, bool):
            raise TypeError("reaction_on_reference must be bool")
        if not isinstance(self.enabled, bool):
            raise TypeError("enabled must be bool")
        ref_id = resolve_mtj_object_id(self.reference_side, "reference_side")
        free_id = resolve_mtj_object_id(self.free_side, "free_side")
        resolved_id = (
            require_non_empty(self.id, "id")
            if self.id is not None
            else f"mgo:{ref_id}->{free_id}"
        )
        object.__setattr__(self, "v_breakdown", v_bd)
        object.__setattr__(self, "breakdown_policy", breakdown_policy)
        object.__setattr__(self, "refresh_mode", refresh_mode)
        object.__setattr__(self, "barrier_formulation", barrier_formulation)
        object.__setattr__(self, "id", resolved_id)
        object.__setattr__(self, "_selector_ir", selector_obj)
        object.__setattr__(self, "_resolved_id", resolved_id)

    def to_ir(self) -> dict[str, object]:
        return {
            "id": self._resolved_id,
            "schema_version": "mtj_tunnel_barrier.v1",
            "formula_version": "tunnel_barrier_bdr_torkance.fullmag.v1",
            "surface_selector": self._selector_ir.to_ir(),
            "ra_p": self.ra_p,
            "tmr_0": self.tmr_0,
            "g_p": self.g_p,
            "g_ap": self.g_ap,
            "v_half": self.v_half,
            "bdr_c1_p": self.bdr_c1_p,
            "bdr_c2_p": self.bdr_c2_p,
            "bdr_c1_ap": self.bdr_c1_ap,
            "bdr_c2_ap": self.bdr_c2_ap,
            "torkance_dl_a1": self.torkance_dl_a1,
            "torkance_dl_a2": self.torkance_dl_a2,
            "torkance_fl_b0": self.torkance_fl_b0,
            "torkance_fl_b1": self.torkance_fl_b1,
            "torkance_fl_b2": self.torkance_fl_b2,
            "v_breakdown": self.v_breakdown,
            "breakdown_policy": self.breakdown_policy,
            "refresh_mode": self.refresh_mode,
            "refresh_epsilon_m": self.refresh_epsilon_m,
            "barrier_formulation": self.barrier_formulation,
            "barrier_thickness_m": self.barrier_thickness_m,
            "reaction_on_reference": bool(self.reaction_on_reference),
            "enabled": bool(self.enabled),
        }
