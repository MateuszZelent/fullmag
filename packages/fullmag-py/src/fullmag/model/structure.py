from __future__ import annotations

from collections.abc import Callable, Sequence
from dataclasses import dataclass, field
import math
from typing import TYPE_CHECKING, Any, Literal
import warnings

if TYPE_CHECKING:
    from fullmag.model.mechanics import ElasticMaterial, MagnetoelasticMaterial, PiezoelectricMaterial

from fullmag._validation import as_vector3, require_non_empty, require_non_negative, require_positive, require_finite
from fullmag.init import InitialMagnetization, SampledMagnetization
from fullmag.init.magnetization import UniformMagnetization
from fullmag.model.discretization import PerObjectMeshRecipe
from fullmag.model.geometry import Geometry
from fullmag.model.absorbing_boundary import AbsorbingBoundaryLayer, AbsorbingBoundaryLayers


@dataclass(frozen=True, slots=True)
class Material:
    """Magnetic material parameters expressed in SI units only.

    Units:
        Ms: saturation magnetization in A/m
        A: exchange stiffness in J/m
        alpha: Gilbert damping, dimensionless
        Ku1, Ku2: uniaxial anisotropy constants in J/m^3
        anisU: easy axis for Ku1 > 0, or easy-plane normal for Ku1 < 0,
            as a dimensionless direction vector
        Kc1, Kc2, Kc3: cubic anisotropy constants in J/m^3
        anisC1, anisC2: cubic anisotropy axes as dimensionless direction vectors
        *_field: per-node overrides in the same SI unit as the corresponding scalar

    Example:
        Material(
            name="Py",
            Ms=8.0e5,
            A=1.3e-11,
            alpha=0.01,
            Ku1=0.0,
            anisU=(0.0, 0.0, 1.0),
        )

    Notes:
        Fullmag does not accept CGS-style authoring here. Pass SI values directly.
    """
    name: str
    Ms: float
    A: float
    alpha: float
    Ku1: float | None = None
    Ku2: float | None = None
    anisU: tuple[float, float, float] | MaterialParameterField | None = None
    Kc1: float | None = None
    Kc2: float | None = None
    Kc3: float | None = None
    anisC1: tuple[float, float, float] | None = None
    anisC2: tuple[float, float, float] | None = None
    Dind: float | None = None
    Dbulk: float | None = None
    A_perp: float | MaterialParameterField | None = None
    Tc: float | None = None
    Tc_field: float | MaterialParameterField | list[float] | None = None
    # Per-node spatially varying fields (override scalar when provided)
    Ms_field: list[float] | None = None
    A_field: list[float] | None = None
    A_perp_field: list[float] | None = None
    alpha_field: list[float] | None = None
    Ku_field: list[float] | None = None
    Ku2_field: list[float] | None = None
    Kc1_field: list[float] | None = None
    Kc2_field: list[float] | None = None
    Kc3_field: list[float] | None = None
    Dind_field: list[float] | None = None
    Dbulk_field: list[float] | None = None

    def __post_init__(self) -> None:
        object.__setattr__(self, "name", require_non_empty(self.name, "name"))
        require_positive(self.Ms, "Ms")
        require_positive(self.A, "A")
        require_non_negative(self.alpha, "alpha")
        if self.Ku1 is not None:
            require_finite(self.Ku1, "Ku1")
        if self.Ku2 is not None:
            require_finite(self.Ku2, "Ku2")
        if self.anisU is not None:
            if isinstance(self.anisU, MaterialParameterField):
                field_kind = str(self.anisU.to_ir().get("kind", ""))
                if field_kind not in {"surface_normal", "vector_function", "sampled", "constant"}:
                    raise ValueError(
                        f"Material.anisU field kind '{field_kind}' is not a valid vector field"
                    )
            else:
                object.__setattr__(self, "anisU", as_vector3(self.anisU, "anisU"))
        if self.anisC1 is not None:
            object.__setattr__(self, "anisC1", as_vector3(self.anisC1, "anisC1"))
        if self.anisC2 is not None:
            object.__setattr__(self, "anisC2", as_vector3(self.anisC2, "anisC2"))
        if self.Dind is not None:
            require_finite(self.Dind, "Dind")
        if self.Dbulk is not None:
            require_finite(self.Dbulk, "Dbulk")
        if self.A_perp is not None and not isinstance(self.A_perp, MaterialParameterField):
            require_non_negative(self.A_perp, "A_perp")
        if self.Tc is not None:
            require_positive(self.Tc, "Tc")
        if self.Tc_field is not None:
            if isinstance(self.Tc_field, MaterialParameterField):
                _validate_material_parameter_field("Tc", self.Tc_field)
            elif isinstance(self.Tc_field, list):
                for val in self.Tc_field:
                    require_positive(val, "Tc_field")
            else:
                require_positive(self.Tc_field, "Tc_field")
        if self.A_perp_field is not None:
            for val in self.A_perp_field:
                require_non_negative(val, "A_perp_field")
        _warn_if_suspicious_si("Ms", self.Ms, lower=1.0e3, upper=1.0e8, unit="A/m")
        _warn_if_suspicious_si("A", self.A, lower=1.0e-14, upper=1.0e-8, unit="J/m")
        _warn_if_suspicious_si("alpha", self.alpha, lower=0.0, upper=10.0, unit="dimensionless")
        if self.Ku1 is not None:
            _warn_if_suspicious_si("Ku1", self.Ku1, lower=-1.0e10, upper=1.0e10, unit="J/m^3")
        if self.Ku2 is not None:
            _warn_if_suspicious_si("Ku2", self.Ku2, lower=-1.0e10, upper=1.0e10, unit="J/m^3")
        if self.Kc1 is not None:
            _warn_if_suspicious_si("Kc1", self.Kc1, lower=0.0, upper=1.0e10, unit="J/m^3")
        if self.Kc2 is not None:
            _warn_if_suspicious_si("Kc2", self.Kc2, lower=0.0, upper=1.0e10, unit="J/m^3")
        if self.Kc3 is not None:
            _warn_if_suspicious_si("Kc3", self.Kc3, lower=0.0, upper=1.0e10, unit="J/m^3")
        if self.Dind is not None:
            _warn_if_suspicious_si("Dind", self.Dind, lower=-1.0e-1, upper=1.0e-1, unit="J/m^2")
        if self.Dbulk is not None:
            _warn_if_suspicious_si("Dbulk", self.Dbulk, lower=-1.0e-1, upper=1.0e-1, unit="J/m^2")

    @property
    def material_class(self) -> Literal["ferromagnet"]:
        return "ferromagnet"

    def to_catalog_properties(self) -> dict[str, Any]:
        props: dict[str, Any] = {
            "Ms": float(self.Ms),
            "Aex": float(self.A),
            "alpha": float(self.alpha),
            "Dind": float(self.Dind) if self.Dind is not None else None,
            "Dbulk": float(self.Dbulk) if self.Dbulk is not None else None,
        }
        if self.A_perp is not None and not isinstance(self.A_perp, MaterialParameterField):
            props["A_perp"] = float(self.A_perp)
        if self.Tc is not None:
            props["Tc"] = float(self.Tc)
        return props

    def to_ir(self) -> dict[str, object]:
        scalar_a_perp = (
            float(self.A_perp)
            if self.A_perp is not None and not isinstance(self.A_perp, MaterialParameterField)
            else None
        )
        scalar_tc = self.Tc
        if (
            scalar_tc is None
            and self.Tc_field is not None
            and not isinstance(self.Tc_field, (MaterialParameterField, list))
        ):
            scalar_tc = float(self.Tc_field)
        list_tc_field = self.Tc_field if isinstance(self.Tc_field, list) else None
        payload: dict[str, object] = {
            "name": self.name,
            "saturation_magnetisation": self.Ms,
            "exchange_stiffness": self.A,
            "damping": self.alpha,
            "uniaxial_anisotropy": self.Ku1,
            "uniaxial_anisotropy_k2": self.Ku2,
            "anisotropy_axis": (
                list(self.anisU)
                if self.anisU is not None
                and not isinstance(self.anisU, MaterialParameterField)
                else None
            ),
            "cubic_anisotropy_kc1": self.Kc1,
            "cubic_anisotropy_kc2": self.Kc2,
            "cubic_anisotropy_kc3": self.Kc3,
            "cubic_anisotropy_axis1": list(self.anisC1) if self.anisC1 else None,
            "cubic_anisotropy_axis2": list(self.anisC2) if self.anisC2 else None,
            "interfacial_dmi": self.Dind,
            "bulk_dmi": self.Dbulk,
            "ms_field": self.Ms_field,
            "a_field": self.A_field,
            "alpha_field": self.alpha_field,
            "ku_field": self.Ku_field,
            "ku2_field": self.Ku2_field,
            "kc1_field": self.Kc1_field,
            "kc2_field": self.Kc2_field,
            "kc3_field": self.Kc3_field,
            "dind_field": self.Dind_field,
            "dbulk_field": self.Dbulk_field,
        }
        if scalar_a_perp is not None:
            payload["exchange_stiffness_perp"] = scalar_a_perp
        if self.A_perp_field is not None:
            payload["a_perp_field"] = self.A_perp_field
        if scalar_tc is not None:
            payload["curie_temperature"] = scalar_tc
        if list_tc_field is not None:
            payload["curie_temperature_field"] = list_tc_field
        return payload


def _warn_if_suspicious_si(
    name: str,
    value: float,
    *,
    lower: float,
    upper: float,
    unit: str,
) -> None:
    if not (lower <= value <= upper):
        warnings.warn(
            f"{name}={value!r} looks unusual for SI input ({unit}). "
            "Double-check that the value is already expressed in SI units.",
            stacklevel=3,
        )


@dataclass(frozen=True, slots=True)
class Region:
    name: str
    geometry: Geometry

    def __post_init__(self) -> None:
        object.__setattr__(self, "name", require_non_empty(self.name, "name"))

    def to_ir(self) -> dict[str, object]:
        return {"name": self.name, "geometry": self.geometry.geometry_name}


_MATERIAL_PARAMETER_NAMES = {
    "Ms",
    "Aex",
    "AexPerp",
    "Alpha",
    "Ku1",
    "Ku2",
    "AnisotropyAxis",
    "Kc1",
    "Kc2",
    "Kc3",
    "Dind",
    "Dbulk",
    "DmiInterfaceNormal",
    "Tc",
}
_VECTOR_MATERIAL_PARAMETER_NAMES = {"AnisotropyAxis", "DmiInterfaceNormal"}
_MATERIAL_PARAMETER_UNITS = {
    "Ms": "A/m",
    "Aex": "J/m",
    "AexPerp": "J/m",
    "Alpha": "1",
    "AnisotropyAxis": "1",
    "DmiInterfaceNormal": "1",
    "Ku1": "J/m^3",
    "Ku2": "J/m^3",
    "Kc1": "J/m^3",
    "Kc2": "J/m^3",
    "Kc3": "J/m^3",
    "Dind": "J/m^2",
    "Dbulk": "J/m^2",
    "Tc": "K",
}

_REGION_FRAMES = {"object", "world"}
_REGION_REALIZATION_POLICIES = {"inherit", "conformal", "project"}
_REGION_CONFLICT_POLICIES = {"error", "higher_priority_wins", "min_mesh_size_wins"}
_MATERIAL_TRANSITION_KINDS = {"mesh_relative", "metric", "sharp"}
_MATERIAL_TRANSITION_SCOPES = {"boundary", "inside", "outside"}
_MATERIAL_FIELD_LOCATIONS = {"cell", "node", "element", "quadrature"}
_SURFACE_NORMAL_POLARITIES = {"outward", "inward"}
_SURFACE_NORMAL_SOURCES = {"auto", "analytic_sdf", "cad_brep", "mesh_harmonic"}


@dataclass(frozen=True, slots=True)
class MaterialParameterField:
    """Authored spatial material parameter field for object-owned regions."""

    payload: dict[str, object]
    values: tuple[float, ...] | None = field(default=None, repr=False)

    @staticmethod
    def constant(value: float | tuple[float, float, float], unit: str | None = None) -> "MaterialParameterField":
        if isinstance(value, (list, tuple)):
            resolved_value: object = list(as_vector3(value, "value"))
        else:
            resolved_value = require_finite(float(value), "value")
        payload: dict[str, object] = {"kind": "constant", "value": resolved_value}
        if unit is not None:
            payload["unit"] = require_non_empty(unit, "unit")
        return MaterialParameterField(payload)

    @staticmethod
    def linear(
        *,
        base: float,
        gradient: tuple[float, float, float],
        frame: str = "object",
        unit: str | None = None,
    ) -> "MaterialParameterField":
        normalized_frame = _normalize_choice(frame, _REGION_FRAMES, "frame")
        payload: dict[str, object] = {
            "kind": "linear",
            "base": require_finite(float(base), "base"),
            "gradient": list(as_vector3(gradient, "gradient")),
            "frame": normalized_frame,
        }
        if unit is not None:
            payload["unit"] = require_non_empty(unit, "unit")
        return MaterialParameterField(payload)

    @staticmethod
    def radial(
        *,
        center: tuple[float, float, float],
        radius: float,
        inside: float,
        outside: float,
        frame: str = "object",
        unit: str | None = None,
    ) -> "MaterialParameterField":
        normalized_frame = _normalize_choice(frame, _REGION_FRAMES, "frame")
        payload: dict[str, object] = {
            "kind": "radial",
            "center": list(as_vector3(center, "center")),
            "radius": require_positive(float(radius), "radius"),
            "inside": require_finite(float(inside), "inside"),
            "outside": require_finite(float(outside), "outside"),
            "frame": normalized_frame,
        }
        if unit is not None:
            payload["unit"] = require_non_empty(unit, "unit")
        return MaterialParameterField(payload)

    @staticmethod
    def sampled(
        *,
        asset_id: str,
        component_count: int,
        location: str,
        unit: str,
        values: Sequence[float] | None = None,
    ) -> "MaterialParameterField":
        if isinstance(component_count, bool) or int(component_count) < 1:
            raise ValueError("component_count must be >= 1")
        comp_count = int(component_count)
        normalized_values: tuple[float, ...] | None = None
        if values is not None:
            parsed = tuple(require_finite(float(v), "sampled.values") for v in values)
            if len(parsed) == 0:
                raise ValueError("sampled.values must not be empty when provided")
            if len(parsed) % comp_count != 0:
                raise ValueError(
                    f"sampled.values length {len(parsed)} must be a multiple of component_count {comp_count}"
                )
            normalized_values = parsed
        return MaterialParameterField(
            {
                "kind": "sampled",
                "asset_id": require_non_empty(asset_id, "asset_id"),
                "component_count": comp_count,
                "location": _normalize_choice(location, _MATERIAL_FIELD_LOCATIONS, "location"),
                "unit": require_non_empty(unit, "unit"),
            },
            values=normalized_values,
        )

    @staticmethod
    def surface_normal(
        *,
        polarity: str = "outward",
        source: str = "auto",
        unit: str | None = None,
    ) -> "MaterialParameterField":
        normalized_polarity = _normalize_choice(polarity, _SURFACE_NORMAL_POLARITIES, "polarity")
        normalized_source = _normalize_choice(source, _SURFACE_NORMAL_SOURCES, "source")
        payload: dict[str, object] = {
            "kind": "surface_normal",
            "polarity": normalized_polarity,
            "source": normalized_source,
        }
        if unit is not None:
            payload["unit"] = require_non_empty(unit, "unit")
        return MaterialParameterField(payload)

    def to_ir(self) -> dict[str, object]:
        return dict(self.payload)


@dataclass(frozen=True, slots=True)
class RegionMaterialOverride:
    parameter: str
    value: MaterialParameterField
    priority: int = 0
    conflict_policy: str = "error"

    def __post_init__(self) -> None:
        parameter = _normalize_parameter_name(self.parameter)
        _normalize_choice(self.conflict_policy, _REGION_CONFLICT_POLICIES, "conflict_policy")
        _validate_material_parameter_field(parameter, self.value)

    def to_ir(self) -> dict[str, object]:
        _validate_material_parameter_field(_normalize_parameter_name(self.parameter), self.value)
        return {
            "parameter": _parameter_name_to_ir(self.parameter),
            "value": self.value.to_ir(),
            "priority": int(self.priority),
            "conflict_policy": _normalize_choice(
                self.conflict_policy,
                _REGION_CONFLICT_POLICIES,
                "conflict_policy",
            ),
        }


@dataclass(frozen=True, slots=True)
class RegionTextureOverride:
    initial_magnetization: InitialMagnetization

    def __post_init__(self) -> None:
        if not hasattr(self.initial_magnetization, "to_ir"):
            raise TypeError("region texture override must be an initial magnetization or texture preset")
        if isinstance(self.initial_magnetization, SampledMagnetization):
            raise ValueError(
                "region texture override does not support sampled_field initial magnetization in v1"
            )

    def to_ir(self) -> dict[str, object]:
        return {
            "initial_magnetization": self.initial_magnetization.to_ir(),
        }


@dataclass(frozen=True, slots=True)
class MagnetizationAssignment:
    """An explicit authored texture operation, in script order."""

    object_id: str
    region_id: str | None
    initializer: InitialMagnetization | None


@dataclass(frozen=True, slots=True)
class MaterialTransitionSpec:
    kind: str
    cells: int | None = None
    width: float | None = None
    scope: str = "boundary"

    def __post_init__(self) -> None:
        kind = _normalize_choice(self.kind, _MATERIAL_TRANSITION_KINDS, "kind")
        object.__setattr__(self, "kind", kind)
        scope = _normalize_choice(self.scope, _MATERIAL_TRANSITION_SCOPES, "scope")
        object.__setattr__(self, "scope", scope)
        if kind == "mesh_relative":
            if self.cells is None:
                raise ValueError("cells is required for mesh_relative material transition")
            cells = int(self.cells)
            if cells < 1:
                raise ValueError("cells must be >= 1")
            object.__setattr__(self, "cells", cells)
            object.__setattr__(self, "width", None)
        elif kind == "metric":
            if self.width is None:
                raise ValueError("width is required for metric material transition")
            object.__setattr__(self, "width", require_positive(float(self.width), "width"))
            object.__setattr__(self, "cells", None)
        else:
            object.__setattr__(self, "cells", None)
            object.__setattr__(self, "width", None)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {"kind": self.kind}
        if self.cells is not None:
            payload["cells"] = int(self.cells)
        if self.width is not None:
            payload["width"] = float(self.width)
        if self.kind != "sharp":
            payload["scope"] = self.scope
        return payload


class ObjectRegionMaterialProxy:
    def __init__(self, owner: "ObjectRegion") -> None:
        object.__setattr__(self, "_owner", owner)

    def __setattr__(self, name: str, value: object) -> None:
        guard = self._owner._context_guard
        if guard is not None:
            guard()
        self._owner.set_material(name, value)


@dataclass(slots=True)
class ObjectRegion:
    """Authored region owned by one magnetic object."""

    owner_object: str
    name: str
    shape: object
    region_id: str | None = None
    frame: str = "object"
    enabled: bool = True
    priority: int = 0
    realization_policy: str = "inherit"
    mesh_policy: dict[str, object] | None = None
    material_overrides: list[RegionMaterialOverride] | None = None
    material_transition_spec: MaterialTransitionSpec | None = None
    texture_override: RegionTextureOverride | None = None
    _delete_callback: Callable[[], None] | None = field(default=None, repr=False, compare=False)
    _context_guard: Callable[[], None] | None = field(default=None, repr=False, compare=False)
    _texture_assignment_callback: Callable[[ObjectRegion], None] | None = field(
        default=None, repr=False, compare=False
    )
    _simpleantenna_factory: Callable[[], object] | None = field(
        default=None, repr=False, compare=False
    )
    material: ObjectRegionMaterialProxy = field(init=False, repr=False)
    _magnetization_constraints: list[object] = field(
        default_factory=list, repr=False, compare=False
    )

    def __setattr__(self, name: str, value: object) -> None:
        if not name.startswith("_") and name != "material":
            try:
                guard = object.__getattribute__(self, "_context_guard")
            except AttributeError:
                guard = None
            if guard is not None:
                guard()
        object.__setattr__(self, name, value)

    def __post_init__(self) -> None:
        self.owner_object = require_non_empty(self.owner_object, "owner_object")
        self.name = require_non_empty(self.name, "name")
        if self.region_id is None:
            self.region_id = f"{self.owner_object}:{self.name}"
        else:
            self.region_id = require_non_empty(self.region_id, "region_id")
        self.frame = _normalize_choice(self.frame, _REGION_FRAMES, "frame")
        self.realization_policy = _normalize_choice(
            self.realization_policy,
            _REGION_REALIZATION_POLICIES,
            "realization_policy",
        )
        if self.material_overrides is None:
            self.material_overrides = []
        self.material = ObjectRegionMaterialProxy(self)

    @property
    def add_simpleantenna(self) -> object:
        """Antennas that act on this region: ``region.add_simpleantenna.arbitrary_mask(...)``."""
        if self._context_guard is not None:
            self._context_guard()
        factory = self._simpleantenna_factory
        if factory is None:
            raise RuntimeError(
                "region.add_simpleantenna is available for regions created with "
                "magnet.add_region(...) in an active study"
            )
        return factory()

    @property
    def texture(self) -> InitialMagnetization | None:
        if self.texture_override is None:
            return None
        return self.texture_override.initial_magnetization

    @texture.setter
    def texture(self, value: InitialMagnetization | None) -> None:
        if value is None:
            self._assign_texture_override(None)
        else:
            self.set_texture(value)

    def set_texture(self, value: InitialMagnetization) -> "ObjectRegion":
        if self._context_guard is not None:
            self._context_guard()
        self._assign_texture_override(RegionTextureOverride(value))
        return self

    def _assign_texture_override(self, override: RegionTextureOverride | None) -> None:
        callback = self._texture_assignment_callback
        if callback is None:
            self.texture_override = override
            return
        from fullmag.live._hooks import dsl_call

        with dsl_call():
            self.texture_override = override
            callback(self)

    def set_material(
        self,
        parameter: str,
        value: float | tuple[float, float, float] | MaterialParameterField,
        *,
        unit: str | None = None,
        priority: int | None = None,
        conflict_policy: str = "error",
    ) -> "ObjectRegion":
        if self._context_guard is not None:
            self._context_guard()
        field = value if isinstance(value, MaterialParameterField) else MaterialParameterField.constant(value, unit=unit)
        if self.material_transition_spec is None:
            self.material_transition_spec = _default_region_transition_for_parameter(parameter)
        override = RegionMaterialOverride(
            parameter=_normalize_parameter_name(parameter),
            value=field,
            priority=self.priority if priority is None else int(priority),
            conflict_policy=conflict_policy,
        )
        self.material_overrides = [
            existing
            for existing in self.material_overrides or []
            if _normalize_parameter_name(existing.parameter) != override.parameter
        ]
        self.material_overrides.append(override)
        return self

    def set_material_field(
        self,
        parameter: str,
        value: float | tuple[float, float, float] | MaterialParameterField,
        *,
        unit: str | None = None,
        priority: int | None = None,
        conflict_policy: str = "error",
    ) -> "ObjectRegion":
        return self.set_material(
            parameter,
            value,
            unit=unit,
            priority=priority,
            conflict_policy=conflict_policy,
        )

    def material_transition(
        self,
        *,
        cells: int | None = None,
        width: float | None = None,
        kind: str = "mesh_relative",
        scope: str = "boundary",
    ) -> "ObjectRegion":
        if self._context_guard is not None:
            self._context_guard()
        self.material_transition_spec = MaterialTransitionSpec(
            kind=kind,
            cells=cells,
            width=width,
            scope=scope,
        )
        return self

    def mesh(
        self,
        *,
        maximum_element_size: float | None = None,
        minimum_element_size: float | None = None,
        transition_distance: float | None = None,
        order: int | None = None,
    ) -> "ObjectRegion":
        if self._context_guard is not None:
            self._context_guard()
        mesh_policy: dict[str, object] = {}
        if (
            minimum_element_size is not None
            and maximum_element_size is not None
            and float(minimum_element_size) > float(maximum_element_size)
        ):
            raise ValueError(
                f"{self.owner_object}:{self.name}.mesh: minimum_element_size must be <= maximum_element_size"
            )
        if maximum_element_size is not None:
            mesh_policy["maximum_element_size"] = require_positive(
                float(maximum_element_size),
                "maximum_element_size",
            )
        if minimum_element_size is not None:
            mesh_policy["minimum_element_size"] = require_positive(
                float(minimum_element_size),
                "minimum_element_size",
            )
        if transition_distance is not None:
            require_non_negative(float(transition_distance), "transition_distance")
            mesh_policy["transition_distance"] = float(transition_distance)
        if order is not None:
            if int(order) < 1:
                raise ValueError("order must be >= 1")
            mesh_policy["order"] = int(order)
        self.mesh_policy = mesh_policy or None
        return self

    def delete(self) -> None:
        if self._context_guard is not None:
            self._context_guard()
        if self._delete_callback is None:
            raise RuntimeError("region is not attached to an owner registry")
        self._delete_callback()

    def freeze_spins(
        self,
        *,
        id: str | None = None,
        name: str | None = None,
        enabled: bool = True,
        reference: object = "capture_current_at_activation",
        membership: str | None = None,
        activation: object = None,
        stage_ids: Sequence[str] | None = None,
        empty_selection: str = "error",
        inactive_selection: str = "warn_and_intersect",
    ):
        if self._context_guard is not None:
            self._context_guard()
        from .constraints import FrozenSpins
        from .selection import in_region_selection

        constraint = FrozenSpins(
            id=f"{self.region_id}_frozen" if id is None else id,
            name=self.name if name is None else name,
            enabled=enabled,
            selector=in_region_selection(self.owner_object, self.region_id),
            reference=reference,
            membership=membership,
            activation=activation,
            stage_ids=stage_ids,
            empty_selection=empty_selection,
            inactive_selection=inactive_selection,
        )
        self._magnetization_constraints.append(constraint)
        return constraint

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "region_id": self.region_id,
            "owner_object": self.owner_object,
            "name": self.name,
            "shape": _region_shape_to_ir(self.shape),
            "frame": self.frame,
            "enabled": bool(self.enabled),
            "priority": int(self.priority),
            "material_overrides": [
                override.to_ir() for override in (self.material_overrides or [])
            ],
            "realization_policy": self.realization_policy,
        }
        if self.mesh_policy is not None:
            payload["mesh_policy"] = dict(self.mesh_policy)
        if self.material_transition_spec is not None:
            payload["material_transition"] = self.material_transition_spec.to_ir()
        if self.texture_override is not None:
            payload["texture_override"] = self.texture_override.to_ir()
        return payload


@dataclass(frozen=True, slots=True)
class MaterialParameterAssignment:
    assignment_id: str
    owner_object: str
    parameter: str
    value: MaterialParameterField
    region_id: str | None = None
    priority: int = 0
    conflict_policy: str = "error"

    def __post_init__(self) -> None:
        _validate_material_parameter_field(
            _normalize_parameter_name(self.parameter),
            self.value,
        )

    def to_ir(self) -> dict[str, object]:
        _validate_material_parameter_field(_normalize_parameter_name(self.parameter), self.value)
        payload: dict[str, object] = {
            "assignment_id": require_non_empty(self.assignment_id, "assignment_id"),
            "owner_object": require_non_empty(self.owner_object, "owner_object"),
            "parameter": _parameter_name_to_ir(self.parameter),
            "value": self.value.to_ir(),
            "priority": int(self.priority),
            "conflict_policy": _normalize_choice(
                self.conflict_policy,
                _REGION_CONFLICT_POLICIES,
                "conflict_policy",
            ),
        }
        if self.region_id is not None:
            payload["region_id"] = require_non_empty(self.region_id, "region_id")
        return payload


_VORONOI_AXIS_DISTRIBUTIONS = {"uniform_3d", "uniform_in_plane", "cone_around_axis"}


@dataclass(frozen=True, slots=True)
class VoronoiParameterField:
    """Deterministic 2D columnar Voronoi granular parameter generator for polycrystalline stacks."""

    grain_size: float
    seed: int
    ms_std: float = 0.0
    ku1_mean: float = 0.0
    ku1_std: float = 0.0
    axis_distribution: str = "uniform_3d"
    gb_exchange_scale: float = 1.0
    cone_angle_rad: float | None = None
    cone_axis: tuple[float, float, float] | None = None

    def __post_init__(self) -> None:
        if isinstance(self.grain_size, bool):
            raise ValueError("grain_size must be a finite positive float")
        object.__setattr__(self, "grain_size", require_positive(float(self.grain_size), "grain_size"))
        if isinstance(self.seed, bool) or not isinstance(self.seed, int):
            raise ValueError("seed must be a non-negative 64-bit integer")
        if self.seed < 0 or self.seed >= (1 << 64):
            raise ValueError("seed must satisfy 0 <= seed < 2**64")
        ms_std = require_finite(float(self.ms_std), "ms_std")
        if ms_std < 0.0 or ms_std > 0.5:
            raise ValueError(f"ms_std must be in [0.0, 0.5], got {ms_std!r}")
        object.__setattr__(self, "ms_std", ms_std)
        object.__setattr__(self, "ku1_mean", require_finite(float(self.ku1_mean), "ku1_mean"))
        ku1_std = require_finite(float(self.ku1_std), "ku1_std")
        if ku1_std < 0.0:
            raise ValueError(f"ku1_std must be >= 0.0, got {ku1_std!r}")
        object.__setattr__(self, "ku1_std", ku1_std)
        axis_dist = _normalize_choice(
            self.axis_distribution, _VORONOI_AXIS_DISTRIBUTIONS, "axis_distribution"
        )
        object.__setattr__(self, "axis_distribution", axis_dist)
        gb_scale = require_finite(float(self.gb_exchange_scale), "gb_exchange_scale")
        if gb_scale < 0.0 or gb_scale > 1.0:
            raise ValueError(f"gb_exchange_scale must be in [0.0, 1.0], got {gb_scale!r}")
        object.__setattr__(self, "gb_exchange_scale", gb_scale)
        if self.cone_angle_rad is not None:
            cone_angle = require_finite(float(self.cone_angle_rad), "cone_angle_rad")
            if cone_angle <= 0.0 or cone_angle > math.pi:
                raise ValueError(
                    f"cone_angle_rad must be in (0, pi], got {cone_angle!r}"
                )
            object.__setattr__(self, "cone_angle_rad", cone_angle)
        if self.cone_axis is not None:
            vec = as_vector3(self.cone_axis, "cone_axis")
            norm = math.sqrt(vec[0] * vec[0] + vec[1] * vec[1] + vec[2] * vec[2])
            if not math.isfinite(norm) or norm <= 1e-12:
                raise ValueError("cone_axis must have norm > 1e-12")
            object.__setattr__(
                self,
                "cone_axis",
                (vec[0] / norm, vec[1] / norm, vec[2] / norm),
            )

    def to_ir(self, object_id: str) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "voronoi_granular",
            "schema_version": "voronoi_granular_field.v1",
            "object_id": require_non_empty(object_id, "object_id"),
            "grain_size": float(self.grain_size),
            "seed": int(self.seed),
            "ms_std": float(self.ms_std),
            "ku1_mean": float(self.ku1_mean),
            "ku1_std": float(self.ku1_std),
            "axis_distribution": self.axis_distribution,
            "gb_exchange_scale": float(self.gb_exchange_scale),
        }
        if self.cone_angle_rad is not None:
            payload["cone_angle_rad"] = float(self.cone_angle_rad)
        if self.cone_axis is not None:
            payload["cone_axis"] = list(self.cone_axis)
        return payload


def _normalize_choice(value: str, allowed: set[str], name: str) -> str:
    normalized = require_non_empty(str(value), name).strip().lower()
    if normalized not in allowed:
        raise ValueError(f"{name} must be one of {sorted(allowed)!r}, got {value!r}")
    return normalized


def _normalize_parameter_name(value: str) -> str:
    aliases = {
        "a": "Aex",
        "aex": "Aex",
        "a_perp": "AexPerp",
        "aperp": "AexPerp",
        "aex_perp": "AexPerp",
        "aexperp": "AexPerp",
        "exchange_stiffness_perp": "AexPerp",
        "alpha": "Alpha",
        "anisotropy_axis": "AnisotropyAxis",
        "anisu": "AnisotropyAxis",
        "dbulk": "Dbulk",
        "dind": "Dind",
        "dmi_interface_normal": "DmiInterfaceNormal",
        "dmiinterfacenormal": "DmiInterfaceNormal",
        "kc1": "Kc1",
        "kc2": "Kc2",
        "kc3": "Kc3",
        "ku1": "Ku1",
        "ku2": "Ku2",
        "ms": "Ms",
        "tc": "Tc",
        "tc_field": "Tc",
        "curie_temperature": "Tc",
    }
    stripped = require_non_empty(value, "parameter")
    parameter = aliases.get(stripped.lower(), stripped)
    if parameter not in _MATERIAL_PARAMETER_NAMES:
        raise ValueError(
            f"parameter must be one of {sorted(_MATERIAL_PARAMETER_NAMES)!r}, got {value!r}"
        )
    return parameter


def _default_region_transition_for_parameter(parameter: str) -> MaterialTransitionSpec | None:
    if _normalize_parameter_name(parameter) in {"Ms", "Aex"}:
        return MaterialTransitionSpec(kind="mesh_relative", cells=3, scope="boundary")
    return None


def _parameter_name_to_ir(value: str) -> str:
    return {
        "Ms": "ms",
        "Aex": "aex",
        "AexPerp": "aex_perp",
        "Alpha": "alpha",
        "Ku1": "ku1",
        "Ku2": "ku2",
        "AnisotropyAxis": "anisotropy_axis",
        "Kc1": "kc1",
        "Kc2": "kc2",
        "Kc3": "kc3",
        "Dind": "dind",
        "Dbulk": "dbulk",
        "DmiInterfaceNormal": "dmi_interface_normal",
        "Tc": "tc",
    }[_normalize_parameter_name(value)]


def _validate_material_parameter_field(parameter: str, field_value: MaterialParameterField) -> None:
    payload = field_value.to_ir()
    expected_unit = _MATERIAL_PARAMETER_UNITS[parameter]
    field_kind = payload.get("kind")
    unit = payload.get("unit")
    is_vector = parameter in _VECTOR_MATERIAL_PARAMETER_NAMES
    if field_kind == "sampled":
        if not isinstance(unit, str):
            raise ValueError(f"{parameter} sampled field unit must be {expected_unit!r}")
        comp_count = payload.get("component_count")
        expected_components = 3 if is_vector else 1
        if comp_count != expected_components:
            raise ValueError(
                f"{parameter} sampled field requires component_count={expected_components}, got {comp_count!r}"
            )
    if field_kind == "function" and is_vector:
        raise ValueError(
            f"{parameter} is a vector parameter; fm.fields.function gives a scalar field (use fm.fields.vector_function)"
        )
    if field_kind in {"linear", "radial"} and is_vector:
        raise ValueError(f"{parameter} is a vector parameter and does not accept {field_kind!r} scalar fields")
    if field_kind in {"surface_normal", "vector_function"} and not is_vector:
        raise ValueError(
            f"{parameter} is a scalar parameter; {field_kind!r} requires a 3-vector parameter"
        )
    if parameter in {"Alpha", "AnisotropyAxis", "DmiInterfaceNormal"}:
        allowed_units = {expected_unit, "dimensionless"}
    else:
        allowed_units = {expected_unit}
    if unit is not None and (
        not isinstance(unit, str) or unit.strip() not in allowed_units
    ):
        raise ValueError(
            f"{parameter} unit must be one of {sorted(allowed_units)!r}, got {unit!r}"
        )
    if field_kind == "sampled" and field_value.values is not None:
        if parameter == "Ms" and any(v <= 0.0 for v in field_value.values):
            raise ValueError("Ms sampled values must be > 0")
        if parameter in {"Aex", "AexPerp", "Alpha"} and any(v < 0.0 for v in field_value.values):
            raise ValueError(f"{parameter} sampled values must be >= 0")
        if parameter == "Tc" and any(v <= 0.0 for v in field_value.values):
            raise ValueError("Tc sampled values must be > 0")
        if is_vector:
            vals = field_value.values
            for i in range(0, len(vals), 3):
                n = math.sqrt(vals[i] ** 2 + vals[i + 1] ** 2 + vals[i + 2] ** 2)
                if not math.isfinite(n) or n <= 1e-12:
                    raise ValueError(f"{parameter} sampled vectors must have norm > 1e-12")
    if field_kind != "constant":
        return
    value = payload.get("value")
    if is_vector:
        if not isinstance(value, (list, tuple)) or len(value) != 3:
            raise ValueError(f"{parameter} constant value must be a 3-vector")
        n = math.sqrt(sum(float(c) ** 2 for c in value))
        if not math.isfinite(n) or n <= 1e-12:
            raise ValueError(f"{parameter} constant vector must have norm > 1e-12")
        return
    if not isinstance(value, (int, float)):
        return
    scalar = float(value)
    if parameter == "Ms" and scalar <= 0.0:
        raise ValueError("Ms must be > 0")
    if parameter in {"Aex", "AexPerp", "Alpha"} and scalar < 0.0:
        raise ValueError(f"{parameter} must be >= 0")
    if parameter == "Tc" and scalar <= 0.0:
        raise ValueError("Tc must be > 0")


@dataclass(frozen=True, slots=True)
class StrainThermodynamicLaw:
    """Level-4A Callen-Callen / Kuz'min thermodynamic scaling law for strained vdW magnets.

    Maps local Curie temperature ``Tc(r)`` and study temperature ``T`` to reduced
    equilibrium magnetization ``m_e(T / Tc(r))`` and scaled macroscopic parameters
    ``Ms = Ms0 * m_e``, ``A = A0 * m_e**nu_a``, ``Ku1 = Ku10 * m_e**nu_k``,
    ``Dind = D0 * m_e**nu_d`` with paramagnetic subdomain masking (``Ms >= 0``).
    """

    tc0_k: float
    nu_a: float = 1.8
    nu_k: float = 3.0
    nu_d: float = 1.8
    kuzmin_s: float = 1.6
    kuzmin_beta: float = 0.36
    temperature_k: float | None = None
    allow_zero_ms: bool = True
    chi_pm_curie_constant_k: float = 0.0

    def __post_init__(self) -> None:
        object.__setattr__(self, "tc0_k", require_positive(self.tc0_k, "tc0_k"))
        for attr in ("nu_a", "nu_k", "nu_d"):
            val = require_finite(getattr(self, attr), attr)
            if val <= 1.0:
                raise ValueError(
                    f"StrainThermodynamicLaw.{attr} must be > 1.0 so H_eff stays regular as m_e -> 0"
                )
            object.__setattr__(self, attr, float(val))
        object.__setattr__(self, "kuzmin_s", require_positive(self.kuzmin_s, "kuzmin_s"))
        object.__setattr__(self, "kuzmin_beta", require_positive(self.kuzmin_beta, "kuzmin_beta"))
        if self.temperature_k is not None:
            object.__setattr__(
                self, "temperature_k", require_non_negative(self.temperature_k, "temperature_k")
            )
        object.__setattr__(
            self,
            "chi_pm_curie_constant_k",
            require_non_negative(self.chi_pm_curie_constant_k, "chi_pm_curie_constant_k"),
        )
        object.__setattr__(self, "allow_zero_ms", bool(self.allow_zero_ms))

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "tc0_k": self.tc0_k,
            "nu_a": self.nu_a,
            "nu_k": self.nu_k,
            "nu_d": self.nu_d,
            "kuzmin_s": self.kuzmin_s,
            "kuzmin_beta": self.kuzmin_beta,
            "allow_zero_ms": self.allow_zero_ms,
            "chi_pm_curie_constant_k": self.chi_pm_curie_constant_k,
        }
        if self.temperature_k is not None:
            payload["temperature_k"] = self.temperature_k
        return payload


@dataclass(frozen=True, slots=True)
class Thermodynamics:
    """Problem-level thermodynamic scaling and paramagnetic subdomain policy."""

    scaling: StrainThermodynamicLaw | None = None
    allow_zero_ms: bool = False

    def __post_init__(self) -> None:
        if self.scaling is not None and not isinstance(self.scaling, StrainThermodynamicLaw):
            raise TypeError("Thermodynamics.scaling must be a StrainThermodynamicLaw or None")
        object.__setattr__(self, "allow_zero_ms", bool(self.allow_zero_ms))

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "allow_zero_ms": bool(
                self.allow_zero_ms or (self.scaling is not None and self.scaling.allow_zero_ms)
            ),
        }
        if self.scaling is not None:
            payload["scaling"] = self.scaling.to_ir()
        return payload


def _region_shape_to_ir(shape: object) -> dict[str, object]:
    if hasattr(shape, "to_ir"):
        shape_ir = shape.to_ir()
    elif isinstance(shape, dict):
        shape_ir = dict(shape)
    else:
        raise TypeError("region shape must be a Fullmag geometry or shape IR dict")

    kind = shape_ir.get("kind")
    if kind in {"difference", "union", "intersection"}:
        return {"kind": "csg", "expression": shape_ir}
    if kind == "translate":
        base = shape_ir.get("base")
        if not isinstance(base, dict):
            raise TypeError("translated region shape base must be a shape IR dict")
        translated = _region_shape_to_ir(base)
        offset = as_vector3(shape_ir.get("by"), "shape.center")
        if translated["kind"] == "csg":
            # A CSG region carries its placement in the geometry expression.
            return {"kind": "csg", "expression": {
                **shape_ir, "base": translated["expression"], "by": list(offset),
            }}
        center = as_vector3(translated.get("center", (0.0, 0.0, 0.0)), "shape.center")
        translated["center"] = [center[index] + offset[index] for index in range(3)]
        return translated
    if kind == "box":
        return {
            "kind": "box",
            "size": list(as_vector3(shape_ir.get("size"), "shape.size")),
            "center": list(as_vector3(shape_ir.get("center", (0.0, 0.0, 0.0)), "shape.center")),
        }
    if kind == "cylinder":
        return {
            "kind": "cylinder",
            "radius": require_positive(float(shape_ir.get("radius")), "shape.radius"),
            "height": require_positive(float(shape_ir.get("height")), "shape.height"),
            "center": list(as_vector3(shape_ir.get("center", (0.0, 0.0, 0.0)), "shape.center")),
            "axis": list(as_vector3(shape_ir.get("axis", (0.0, 0.0, 1.0)), "shape.axis")),
        }
    if kind == "ellipsoid":
        radii = as_vector3(shape_ir.get("radii"), "shape.radii")
        if radii[0] != radii[1] or radii[0] != radii[2]:
            raise ValueError("object region v1 supports spherical ellipsoids only")
        return {
            "kind": "sphere",
            "radius": require_positive(float(radii[0]), "shape.radius"),
            "center": list(as_vector3(shape_ir.get("center", (0.0, 0.0, 0.0)), "shape.center")),
        }
    if kind in {"sphere", "csg"}:
        return shape_ir
    raise ValueError(f"unsupported object region shape kind {kind!r}")


@dataclass(frozen=True, slots=True)
class Ferromagnet:
    name: str
    geometry: Geometry
    material: Material | MagnetoelasticMaterial
    object_id: str | None = None
    region: Region | None = None
    m0: InitialMagnetization | None = None
    mesh: PerObjectMeshRecipe | None = None
    object_regions: tuple[ObjectRegion, ...] = ()
    allocated_region_ids: tuple[str, ...] = ()
    material_parameter_fields: tuple[MaterialParameterAssignment, ...] = ()
    voronoi_fields: tuple[VoronoiParameterField, ...] = ()
    absorbing_boundary: AbsorbingBoundaryLayer | AbsorbingBoundaryLayers | None = None
    _magnetoelastic_material: MagnetoelasticMaterial | None = field(
        default=None, init=False, repr=False, compare=False
    )
    _magnetization_constraints: list[object] = field(
        default_factory=list, repr=False, compare=False
    )

    def __post_init__(self) -> None:
        from fullmag.model.mechanics import ElasticMaterial, MagnetoelasticMaterial

        object.__setattr__(self, "name", require_non_empty(self.name, "name"))
        if isinstance(self.material, ElasticMaterial):
            raise TypeError(
                "Cannot assign an elastic_solid ElasticMaterial to a Ferromagnet; "
                "use NonMagneticSolid or pass a Material / MagnetoelasticMaterial"
            )
        if isinstance(self.material, MagnetoelasticMaterial):
            object.__setattr__(self, "_magnetoelastic_material", self.material)
            object.__setattr__(self, "material", self.material.to_magnetic_material())
        elif not isinstance(self.material, Material):
            raise TypeError(
                "Ferromagnet.material must be a Material or MagnetoelasticMaterial; "
                f"got {type(self.material).__name__}"
            )
        if self.object_id is not None:
            object.__setattr__(self, "object_id", require_non_empty(self.object_id, "object_id"))
        if any(not isinstance(vf, VoronoiParameterField) for vf in self.voronoi_fields):
            raise TypeError("Ferromagnet.voronoi_fields must contain VoronoiParameterField instances")
        if len(self.voronoi_fields) > 1:
            raise ValueError(
                f"Ferromagnet '{self.name}' allows at most one VoronoiParameterField"
            )
        if isinstance(self.absorbing_boundary, AbsorbingBoundaryLayers):
            self.absorbing_boundary.validate_regions({region.region_id for region in self.object_regions})
        if self.region is not None and self.region.geometry.geometry_name != self.geometry.geometry_name:
            raise ValueError("region geometry must match magnet geometry")
        if self.m0 is None:
            object.__setattr__(self, "m0", UniformMagnetization((1.0, 0.0, 0.0)))

    @property
    def region_name(self) -> str:
        if self.region is not None:
            return self.region.name
        return self.name

    @property
    def m(self) -> object:
        """Object-scoped magnetization quantity for ``study.tableadd``."""
        return _TableQuantityReference(f"{self.name}.m")

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "object_id": self.object_id,
            "name": self.name,
            "region": self.region_name,
            "material": self.material.name,
            "initial_magnetization": self.m0.to_ir() if self.m0 else None,
            "mesh_recipe": self.mesh.to_ir() if self.mesh else None,
            "absorbing_boundary": self.absorbing_boundary.to_ir()
            if self.absorbing_boundary is not None
            else None,
        }
        return payload

    def freeze_spins(
        self,
        *,
        id: str,
        name: str | None = None,
        enabled: bool = True,
        reference: object = "capture_current_at_activation",
        membership: str | None = None,
        activation: object = None,
        stage_ids: Sequence[str] | None = None,
        empty_selection: str = "error",
        inactive_selection: str = "warn_and_intersect",
    ):
        from .constraints import FrozenSpins
        from .selection import in_object_selection

        if self.object_id is None:
            raise ValueError("Ferromagnet.freeze_spins requires an explicit object_id")
        constraint = FrozenSpins(
            id=id,
            name=name,
            enabled=enabled,
            selector=in_object_selection(self.object_id),
            reference=reference,
            membership=membership,
            activation=activation,
            stage_ids=stage_ids,
            empty_selection=empty_selection,
            inactive_selection=inactive_selection,
        )
        self._magnetization_constraints.append(constraint)
        return constraint


@dataclass(frozen=True, slots=True)
class NonMagneticSolid:
    """Non-magnetic elastic solid domain (``Omega_NM``) for low-level Problem authoring."""

    name: str
    geometry: Geometry
    material: ElasticMaterial | PiezoelectricMaterial | None = None
    object_id: str | None = None
    mesh: PerObjectMeshRecipe | None = None

    def __post_init__(self) -> None:
        object.__setattr__(self, "name", require_non_empty(self.name, "name"))
        if self.object_id is not None:
            object.__setattr__(self, "object_id", require_non_empty(self.object_id, "object_id"))
        if self.material is not None:
            from fullmag.model.mechanics import ElasticMaterial, PiezoelectricMaterial

            if not isinstance(self.material, (ElasticMaterial, PiezoelectricMaterial)):
                raise TypeError(
                    "NonMagneticSolid.material must be an ElasticMaterial, PiezoelectricMaterial, or None; "
                    f"got {type(self.material).__name__}"
                )

    @property
    def id(self) -> str:
        return self.object_id if self.object_id is not None else self.name


@dataclass(frozen=True, slots=True)
class _TableQuantityReference:
    table_expression: str

    def comp(self, component: str) -> "_TableQuantityReference":
        if component not in {"x", "y", "z"}:
            raise ValueError("magnetization component must be 'x', 'y', or 'z'")
        return _TableQuantityReference(f"{self.table_expression}.{component}")
