from __future__ import annotations

from dataclasses import dataclass, field

from fullmag._validation import require_finite, require_non_empty
from fullmag.model.iec_table import snapshot_iec_table, snapshot_thickness_map
from fullmag.model.structure import ObjectRegion

_COUPLING_KINDS = {"exchange", "rkky", "interlayer_exchange"}
_EXCHANGE_MODES = {"harmonic_mean", "explicit", "disabled"}
_CAPABILITY_POLICIES = {"require_runtime", "authored_only"}


@dataclass(frozen=True, slots=True)
class CouplingEndpoint:
    payload: dict[str, str]

    @staticmethod
    def object(object_name: str) -> "CouplingEndpoint":
        return CouplingEndpoint(
            {"kind": "object", "object": require_non_empty(object_name, "object")}
        )

    @staticmethod
    def region(object_name: str, region_id: str) -> "CouplingEndpoint":
        return CouplingEndpoint(
            {
                "kind": "region",
                "object": require_non_empty(object_name, "object"),
                "region_id": require_non_empty(region_id, "region_id"),
            }
        )

    @staticmethod
    def surface(object_name: str, selector: str) -> "CouplingEndpoint":
        return CouplingEndpoint(
            {
                "kind": "surface",
                "object": require_non_empty(object_name, "object"),
                "selector": _normalize_surface_selector(selector),
            }
        )

    def to_ir(self) -> dict[str, object]:
        return dict(self.payload)


@dataclass(frozen=True, slots=True)
class Coupling:
    coupling_id: str
    kind: str
    source: CouplingEndpoint
    target: CouplingEndpoint
    parameters: dict[str, object]
    enabled: bool = True
    capability_policy: str = "require_runtime"

    def __post_init__(self) -> None:
        _normalize_choice(self.kind, _COUPLING_KINDS, "kind")
        _normalize_choice(
            self.capability_policy,
            _CAPABILITY_POLICIES,
            "capability_policy",
        )

    def to_ir(self) -> dict[str, object]:
        kind = _normalize_choice(self.kind, _COUPLING_KINDS, "kind")
        parameters = dict(self.parameters)
        if kind == "interlayer_exchange" and parameters.get("kind") == "interlayer_exchange_table":
            if set(parameters) != {"kind", "binding", "law"}:
                raise ValueError("table IEC cannot include J1 or J2")
            parameters["law"], parameters["binding"] = snapshot_table_binding(
                parameters["binding"], parameters["law"]
            )
        elif parameters.get("kind") != kind or "law" in parameters:
            raise ValueError("coupling parameters kind must match coupling kind")
        else:
            binding = parameters.get("binding")
            volume = binding.get("spacer") if isinstance(binding, dict) else None
            if isinstance(volume, dict) and "thickness_map" in volume:
                raise ValueError("thickness map requires a tabulated IEC law")
        return {
            "coupling_id": require_non_empty(self.coupling_id, "coupling_id"),
            "kind": kind,
            "source": self.source.to_ir(),
            "target": self.target.to_ir(),
            "enabled": bool(self.enabled),
            "parameters": parameters,
            "capability_policy": _normalize_choice(
                self.capability_policy,
                _CAPABILITY_POLICIES,
                "capability_policy",
            ),
        }


class CouplingRegistry:
    def __init__(self) -> None:
        self._items: list[Coupling] = []

    def exchange(
        self,
        source: object,
        target: object,
        *,
        mode: str = "harmonic_mean",
        scale: float | None = None,
        inter_exchange: float | None = None,
        coupling_id: str | None = None,
        enabled: bool = True,
        capability_policy: str = "require_runtime",
    ) -> Coupling:
        normalized_mode = _normalize_choice(mode, _EXCHANGE_MODES, "mode")
        if normalized_mode == "harmonic_mean" and inter_exchange is not None:
            raise ValueError("harmonic_mean exchange must not define inter_exchange")
        if normalized_mode == "explicit" and inter_exchange is None:
            raise ValueError("explicit exchange requires inter_exchange")
        if normalized_mode == "disabled" and scale not in (None, 0.0):
            raise ValueError("disabled exchange requires scale=0 or omitted scale")
        if scale is not None:
            scale = require_finite(float(scale), "scale")
            if scale < 0.0:
                raise ValueError("scale must be >= 0")
        if inter_exchange is not None:
            inter_exchange = require_finite(float(inter_exchange), "inter_exchange")
        resolved_source = resolve_coupling_endpoint(source)
        resolved_target = resolve_coupling_endpoint(target)
        coupling = Coupling(
            coupling_id=coupling_id
            or _default_coupling_id("exchange", resolved_source, resolved_target),
            kind="exchange",
            source=resolved_source,
            target=resolved_target,
            enabled=enabled,
            parameters={
                "kind": "exchange",
                "mode": normalized_mode,
                **({"scale": scale} if scale is not None else {}),
                **({"inter_exchange": inter_exchange} if inter_exchange is not None else {}),
            },
            capability_policy=capability_policy,
        )
        self._items.append(coupling)
        return coupling

    def rkky(
        self,
        source: object,
        target: object,
        *,
        J1: float,
        execution: str | None = None,
        spacer: str | None = None,
        spacer_material: str | None = None,
        spacer_thickness_m: float | None = None,
        coupling_id: str | None = None,
        enabled: bool = True,
        capability_policy: str = "require_runtime",
    ) -> Coupling:
        """Opt into constant bilinear IEC explicitly. Legacy declarations stay inert."""
        if execution == "iec_v1":
            parameters = {
                "kind": "interlayer_exchange",
                "j1": require_finite(float(J1), "J1"),
                "j2": 0.0,
                "binding": _iec_binding("rkky", spacer, spacer_material, spacer_thickness_m),
            }
            return self._surface_coupling(
                "interlayer_exchange", source, target, J1=J1, parameters=parameters,
                coupling_id=coupling_id, enabled=enabled, capability_policy=capability_policy,
            )
        if execution is not None or any(
            x is not None for x in (spacer, spacer_material, spacer_thickness_m)
        ):
            raise ValueError("RKKY runtime and spacers require execution='iec_v1'")
        return self._surface_coupling(
            "rkky",
            source,
            target,
            J1=J1,
            coupling_id=coupling_id,
            enabled=enabled,
            capability_policy=capability_policy,
        )

    def interlayer_exchange(
        self,
        source: object,
        target: object,
        *,
        J1: float | None = None,
        J2: float | None = None,
        law: dict[str, object] | None = None,
        surface_selector: object | None = None,
        spacer: str | None = None,
        spacer_material: str | None = None,
        spacer_thickness_m: float | None = None,
        spacer_thickness_map: dict[str, object] | None = None,
        coupling_id: str | None = None,
        enabled: bool = True,
        capability_policy: str = "require_runtime",
    ) -> Coupling:
        """Use either a constant pair or an inline Ru table on a physical spacer."""
        parameters: dict[str, object]
        if law is not None:
            if J1 is not None or J2 is not None:
                raise ValueError("law is mutually exclusive with J1 and J2")
            if spacer is None:
                raise ValueError("a tabulated IEC law requires a physical spacer")
            binding = _iec_binding("interlayer_exchange", spacer, spacer_material, spacer_thickness_m)
            binding["version"] = "table_iec.v1"
            table = snapshot_iec_table(law, spacer_material)
            if spacer_thickness_map is not None:
                volume = binding["spacer"]
                assert isinstance(volume, dict)
                volume["thickness_map"] = snapshot_thickness_map(spacer_thickness_map, table)
            parameters = {
                "kind": "interlayer_exchange_table",
                "law": table,
                "binding": binding,
            }
        else:
            if spacer_thickness_map is not None:
                raise ValueError("thickness map requires a tabulated IEC law")
            if J1 is None:
                raise ValueError("interlayer_exchange requires J1 or law")
            parameters = {
                "kind": "interlayer_exchange",
                "j1": require_finite(float(J1), "J1"),
            }
            if J2 is not None:
                parameters["j2"] = require_finite(float(J2), "J2")
            if any(x is not None for x in (spacer, spacer_material, spacer_thickness_m)):
                parameters["binding"] = _iec_binding(
                    "interlayer_exchange", spacer, spacer_material, spacer_thickness_m
                )
        resolved_source = _resolve_surface_coupling_endpoint(source, surface_selector)
        resolved_target = _resolve_surface_coupling_endpoint(target, surface_selector)
        return self._surface_coupling(
            "interlayer_exchange",
            resolved_source,
            resolved_target,
            J1=J1,
            parameters=parameters,
            coupling_id=coupling_id,
            enabled=enabled,
            capability_policy=capability_policy,
        )

    def _surface_coupling(
        self,
        kind: str,
        source: object,
        target: object,
        *,
        J1: float | None,
        parameters: dict[str, object] | None = None,
        coupling_id: str | None,
        enabled: bool,
        capability_policy: str,
    ) -> Coupling:
        normalized_kind = _normalize_choice(kind, _COUPLING_KINDS, "kind")
        resolved_source = resolve_coupling_endpoint(source)
        resolved_target = resolve_coupling_endpoint(target)
        if resolved_source.payload.get("kind") != "surface" or resolved_target.payload.get("kind") != "surface":
            raise ValueError(f"{normalized_kind} coupling endpoints must be surfaces")
        if parameters is None:
            if J1 is None:
                raise ValueError("a bilinear coupling requires J1")
            parameters = {"kind": normalized_kind, "j1": require_finite(float(J1), "J1")}
        coupling = Coupling(
            coupling_id=coupling_id
            or _default_coupling_id(normalized_kind, resolved_source, resolved_target),
            kind=normalized_kind,
            source=resolved_source,
            target=resolved_target,
            enabled=enabled,
            parameters=parameters,
            capability_policy=capability_policy,
        )
        self._items.append(coupling)
        return coupling

    def to_ir(self) -> list[dict[str, object]]:
        return [item.to_ir() for item in self._items]

    def items(self) -> tuple[Coupling, ...]:
        return tuple(self._items)

    def remove_region_references(self, object_name: str, region_id: str) -> None:
        object_name = require_non_empty(object_name, "object_name")
        region_id = require_non_empty(region_id, "region_id")

        def references_region(coupling: Coupling) -> bool:
            return any(
                endpoint.payload.get("kind") == "region"
                and endpoint.payload.get("object") == object_name
                and endpoint.payload.get("region_id") == region_id
                for endpoint in (coupling.source, coupling.target)
            )

        self._items = [
            coupling for coupling in self._items if not references_region(coupling)
        ]


def snapshot_table_binding(binding: object, law: object) -> tuple[dict[str, object], dict[str, object]]:
    """Validate the complete table binding without losing spatial data."""
    if (not isinstance(binding, dict) or set(binding) != {"version", "requested_kind", "spacer"}
            or binding.get("version") != "table_iec.v1"
            or binding.get("requested_kind") != "interlayer_exchange"):
        raise ValueError("table IEC requires a physical spacer")
    volume = binding["spacer"]
    if (not isinstance(volume, dict)
            or set(volume) - {"object_id", "material", "thickness_m", "thickness_map"}
            or not isinstance(volume.get("object_id"), str) or not volume["object_id"].strip()):
        raise ValueError("invalid table IEC spacer")
    table = snapshot_iec_table(law, volume.get("material"))
    copied = dict(volume)
    if "thickness_map" in copied:
        copied["thickness_map"] = snapshot_thickness_map(copied["thickness_map"], table)
    return table, {**binding, "spacer": copied}


def _iec_binding(
    requested_kind: str, spacer: str | None, material: str | None, thickness_m: float | None,
) -> dict[str, object]:
    binding: dict[str, object] = {"version": "constant_iec.v1", "requested_kind": requested_kind}
    if spacer is None and material is None and thickness_m is None:
        return binding
    if not isinstance(spacer, str) or not spacer.strip() or not isinstance(material, str) or not material.strip():
        raise ValueError("a physical IEC spacer requires spacer and spacer_material")
    volume: dict[str, object] = {"object_id": spacer.strip(), "material": material.strip()}
    if thickness_m is not None:
        thickness = require_finite(float(thickness_m), "spacer_thickness_m")
        if thickness <= 0.0:
            raise ValueError("spacer_thickness_m must be positive")
        volume["thickness_m"] = thickness
    binding["spacer"] = volume
    return binding


def resolve_coupling_endpoint(value: object) -> CouplingEndpoint:
    if isinstance(value, CouplingEndpoint):
        return value
    if isinstance(value, ObjectRegion):
        return CouplingEndpoint.region(value.owner_object, value.region_id)
    object_name = getattr(value, "_name", None)
    if isinstance(object_name, str):
        return CouplingEndpoint.object(object_name)
    name = getattr(value, "name", None)
    if isinstance(name, str):
        return CouplingEndpoint.object(name)
    if isinstance(value, str):
        return CouplingEndpoint.object(value)
    raise TypeError("coupling endpoint must be an object, object region, surface, or name")


def _normalize_choice(value: str, allowed: set[str], name: str) -> str:
    normalized = require_non_empty(str(value), name).strip().lower()
    if normalized not in allowed:
        raise ValueError(f"{name} must be one of {sorted(allowed)!r}, got {value!r}")
    return normalized


@dataclass(frozen=True, slots=True)
class InterlayerExchangeCoupling:
    """Authoring object for bilinear + biquadratic interlayer exchange (§3.2)."""

    source: object
    target: object
    J1: float | None = None
    J2: float | None = None
    surface_selector: object = "auto_facing"
    id: str | None = None
    enabled: bool = True
    capability_policy: str = "require_runtime"
    law: dict[str, object] | None = field(default=None, kw_only=True)
    spacer: str | None = field(default=None, kw_only=True)
    spacer_material: str | None = field(default=None, kw_only=True)
    spacer_thickness_m: float | None = field(default=None, kw_only=True)
    spacer_thickness_map: dict[str, object] | None = field(default=None, kw_only=True)

    def __post_init__(self) -> None:
        if self.law is None and self.J2 is None:
            object.__setattr__(self, "J2", 0.0)
        if self.law is not None or self.spacer_thickness_map is not None:
            parameters = self.to_coupling().parameters
            if self.law is not None:
                object.__setattr__(self, "law", parameters["law"])
            if self.spacer_thickness_map is not None:
                binding = parameters["binding"]
                assert isinstance(binding, dict)
                volume = binding["spacer"]
                assert isinstance(volume, dict)
                object.__setattr__(self, "spacer_thickness_map", volume["thickness_map"])

    def to_coupling(self) -> Coupling:
        if self.law is not None or self.spacer_thickness_map is not None or any(
            value is not None for value in (self.spacer, self.spacer_material, self.spacer_thickness_m)
        ):
            return CouplingRegistry().interlayer_exchange(
                self.source, self.target, J1=self.J1, J2=self.J2, law=self.law,
                surface_selector=self.surface_selector, spacer=self.spacer,
                spacer_material=self.spacer_material, spacer_thickness_m=self.spacer_thickness_m,
                spacer_thickness_map=self.spacer_thickness_map, coupling_id=self.id,
                enabled=self.enabled, capability_policy=self.capability_policy,
            )
        if self.J1 is None:
            raise ValueError("interlayer_exchange requires J1 or law")
        resolved_source = _resolve_surface_coupling_endpoint(self.source, self.surface_selector)
        resolved_target = _resolve_surface_coupling_endpoint(self.target, self.surface_selector)
        parameters: dict[str, object] = {
            "kind": "interlayer_exchange",
            "j1": require_finite(float(self.J1), "J1"),
            "j2": require_finite(float(self.J2 if self.J2 is not None else 0.0), "J2"),
        }
        return Coupling(
            coupling_id=self.id or _default_coupling_id("interlayer_exchange", resolved_source, resolved_target),
            kind="interlayer_exchange",
            source=resolved_source,
            target=resolved_target,
            enabled=bool(self.enabled),
            parameters=parameters,
            capability_policy=self.capability_policy,
        )

    def to_ir(self) -> dict[str, object]:
        coupling = self.to_coupling()
        if self.law is not None or self.spacer is not None:
            return coupling.to_ir()
        return {
            "id": coupling.coupling_id,
            "schema_version": "mtj_interlayer_exchange.v1",
            "formula_version": "interlayer_exchange_bilinear_biquadratic.fullmag.v1",
            "surface_selector": {
                "kind": "multilayer_face_pair",
                "lower_object_id": coupling.source.payload["object"],
                "upper_object_id": coupling.target.payload["object"],
                "axis": "z",
            },
            "J1": float(self.J1),
            "J2": float(self.J2 if self.J2 is not None else 0.0),
            "enabled": bool(self.enabled),
        }


def _resolve_surface_coupling_selector_str(selector: object) -> str:
    if isinstance(selector, str):
        return _normalize_surface_selector(selector)
    kind = getattr(selector, "kind", None)
    if kind == "box_face":
        return _normalize_surface_selector(str(getattr(selector, "face")))
    if kind == "axial_cap":
        return _normalize_surface_selector(str(getattr(selector, "cap")))
    if kind == "interface_marker":
        return _normalize_surface_selector(f"marker:{getattr(selector, 'marker_name')}")
    if kind == "multilayer_face_pair":
        return "auto_facing"
    raise TypeError(f"unsupported surface_selector {selector!r}")


def _resolve_surface_coupling_endpoint(value: object, surface_selector: object | None) -> CouplingEndpoint:
    if isinstance(value, CouplingEndpoint):
        return value
    if surface_selector is None:
        return resolve_coupling_endpoint(value)
    base = resolve_coupling_endpoint(value)
    if base.payload.get("kind") == "surface":
        return base
    object_name = base.payload.get("object")
    if not isinstance(object_name, str) or not object_name.strip():
        raise ValueError("surface coupling endpoint must reference a magnetic object")
    return CouplingEndpoint.surface(
        object_name,
        _resolve_surface_coupling_selector_str(surface_selector),
    )


def _normalize_surface_selector(value: str) -> str:
    raw = require_non_empty(value, "selector").strip()
    lowered = raw.lower()
    allowed = {"top", "bottom", "left", "right", "front", "back", "auto_facing"}
    if lowered in allowed:
        return lowered
    if lowered.startswith("marker:"):
        marker_name = raw.split(":", 1)[1].strip()
        if not marker_name:
            raise ValueError("marker surface selector must include non-empty marker name")
        return f"marker:{marker_name}"
    raise ValueError(
        f"surface selector must be one of {sorted(allowed)!r} or 'marker:<name>', got {value!r}"
    )


def _default_coupling_id(
    kind: str,
    source: CouplingEndpoint,
    target: CouplingEndpoint,
) -> str:
    return f"{kind}:{_endpoint_label(source)}:{_endpoint_label(target)}"


def _endpoint_label(endpoint: CouplingEndpoint) -> str:
    payload = endpoint.payload
    kind = payload["kind"]
    if kind == "surface":
        return f"{payload['object']}_{payload['selector']}"
    if kind == "region":
        return str(payload["region_id"]).replace(":", "_")
    return str(payload["object"])


__all__ = [
    "Coupling",
    "CouplingEndpoint",
    "CouplingRegistry",
    "InterlayerExchangeCoupling",
    "resolve_coupling_endpoint",
]
