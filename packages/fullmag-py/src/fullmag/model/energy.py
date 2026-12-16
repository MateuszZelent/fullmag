from __future__ import annotations

from dataclasses import dataclass
import math
from typing import Any, Mapping, Sequence

from fullmag._validation import as_vector3, require_finite, require_non_empty, require_positive


_AIR_BOX_ROBIN_BETA_MODES = frozenset({"legacy", "dipole", "local_dipole", "user"})
_AIR_BOX_SHAPES = frozenset({"bbox", "sphere"})


@dataclass(frozen=True, slots=True)
class AirBoxPolicy:
    """User-configurable FEM airbox and Robin boundary policy.

    Mirrors Rust ``AirBoxPolicyIR``:

    - ``robin_beta_mode``: ``"legacy"``, ``"dipole"``, ``"local_dipole"``, or ``"user"``.
      ``"local_dipole"`` selects spatially varying local dipole Robin damping
      ``beta(x) = (2 * (x - x_0) . n) / |x - x_0|^2`` on Gamma_out.
    - ``robin_beta_factor``: user-specified positive factor ``c`` in ``beta = c / R*``.
    - ``grading``: optional geometric airbox mesh grading factor (``> 1.0``).
    - ``boundary_marker``: optional explicit positive Gamma_out boundary marker.
    - ``shape``: optional airbox shape override (``"bbox"`` or ``"sphere"``).
    """

    grading: float | None = None
    boundary_marker: int | None = None
    robin_beta_mode: str | None = None
    robin_beta_factor: float | None = None
    shape: str | None = None

    def __post_init__(self) -> None:
        if self.grading is not None:
            grading = require_finite(self.grading, "grading")
            if grading <= 1.0:
                raise ValueError("AirBoxPolicy.grading must be > 1.0")
            object.__setattr__(self, "grading", grading)
        if self.boundary_marker is not None:
            if isinstance(self.boundary_marker, bool) or not isinstance(
                self.boundary_marker, int
            ):
                raise TypeError("AirBoxPolicy.boundary_marker must be an integer")
            if self.boundary_marker <= 0:
                raise ValueError("AirBoxPolicy.boundary_marker must be positive")
        if self.robin_beta_mode is not None:
            mode = require_non_empty(self.robin_beta_mode, "robin_beta_mode")
            if mode not in _AIR_BOX_ROBIN_BETA_MODES:
                supported = ", ".join(sorted(_AIR_BOX_ROBIN_BETA_MODES))
                raise ValueError(
                    f"AirBoxPolicy.robin_beta_mode must be one of {supported}, got {mode!r}"
                )
            object.__setattr__(self, "robin_beta_mode", mode)
        if self.robin_beta_factor is not None:
            object.__setattr__(
                self,
                "robin_beta_factor",
                require_positive(self.robin_beta_factor, "robin_beta_factor"),
            )
        if self.shape is not None:
            shape = require_non_empty(self.shape, "shape")
            if shape not in _AIR_BOX_SHAPES:
                supported = ", ".join(sorted(_AIR_BOX_SHAPES))
                raise ValueError(
                    f"AirBoxPolicy.shape must be one of {supported}, got {shape!r}"
                )
            object.__setattr__(self, "shape", shape)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {}
        if self.grading is not None:
            payload["grading"] = self.grading
        if self.boundary_marker is not None:
            payload["boundary_marker"] = self.boundary_marker
        if self.robin_beta_mode is not None:
            payload["robin_beta_mode"] = self.robin_beta_mode
        if self.robin_beta_factor is not None:
            payload["robin_beta_factor"] = self.robin_beta_factor
        if self.shape is not None:
            payload["shape"] = self.shape
        return payload

    @classmethod
    def from_ir(cls, payload: Mapping[str, object]) -> "AirBoxPolicy":
        if not isinstance(payload, Mapping):
            raise TypeError("AirBoxPolicy.from_ir requires a mapping")
        return cls(
            grading=float(payload["grading"]) if payload.get("grading") is not None else None,
            boundary_marker=(
                int(payload["boundary_marker"])
                if payload.get("boundary_marker") is not None
                else None
            ),
            robin_beta_mode=(
                str(payload["robin_beta_mode"])
                if payload.get("robin_beta_mode") is not None
                else None
            ),
            robin_beta_factor=(
                float(payload["robin_beta_factor"])
                if payload.get("robin_beta_factor") is not None
                else None
            ),
            shape=str(payload["shape"]) if payload.get("shape") is not None else None,
        )


@dataclass(frozen=True, slots=True)
class Exchange:
    def to_ir(self) -> dict[str, object]:
        return {"kind": "exchange"}


_DEMAG_CANONICAL = frozenset({
    "auto",
    "bem",
    "fmm",
    "fredkin_koehler",
    "poisson_dirichlet",
    "poisson_robin",
})

_DEMAG_LEGACY_ALIASES: dict[str, str] = {
    "poisson_airbox": "poisson_robin",
    "airbox_robin": "poisson_robin",
    "airbox_dirichlet": "poisson_dirichlet",
}

_DEMAG_ALLOWED = frozenset({None}) | _DEMAG_CANONICAL | frozenset(_DEMAG_LEGACY_ALIASES)

# Phase-1C: canonical demag model vocabulary.
_DEMAG_MODELS = frozenset({"airbox", "bem", "fredkin_koehler", "fmm"})
_DEMAG_AIRBOX_VARIANTS = frozenset({"auto", "dirichlet", "robin"})

# Map (model, variant) → IR realization string.
# The IR uses the existing "poisson_robin"/"poisson_dirichlet" serde names
# for airbox variants. New models map to their own serde names.
_MODEL_TO_IR: dict[tuple[str, str], str] = {
    ("airbox", "auto"): "poisson_robin",
    ("airbox", "dirichlet"): "poisson_dirichlet",
    ("airbox", "robin"): "poisson_robin",
    ("bem", "auto"): "bem",
    ("fredkin_koehler", "auto"): "fredkin_koehler",
    ("fmm", "auto"): "fmm",
}


@dataclass(frozen=True, slots=True)
class Demag:
    """Demagnetization energy term.

    New canonical API::

        Demag(model="airbox")                       # default airbox + Robin
        Demag(model="airbox", variant="dirichlet")  # explicit Dirichlet
        Demag(model="fredkin_koehler")              # FEM/BEM, body-only mesh
        Demag(model="bem")                          # future: BEM

    Legacy API (still works, deprecated)::

        Demag(realization="poisson_robin")
    """

    model: str | None = None
    variant: str | None = None
    realization: str | None = None
    robin_beta_mode: str | None = None
    robin_beta_factor: float | None = None
    air_box_policy: AirBoxPolicy | None = None

    def __post_init__(self) -> None:
        # Disallow mixing old and new API
        if self.model is not None and self.realization is not None:
            raise ValueError(
                "Cannot specify both 'model' and 'realization'. "
                "Use model= (new) or realization= (legacy), not both."
            )

        if self.model is not None:
            # New model= API
            if self.model not in _DEMAG_MODELS:
                raise ValueError(
                    f"Demag model must be one of {sorted(_DEMAG_MODELS)!r}, "
                    f"got {self.model!r}"
                )
            effective_variant = self.variant or "auto"
            if self.model == "airbox":
                if effective_variant not in _DEMAG_AIRBOX_VARIANTS:
                    raise ValueError(
                        f"Airbox variant must be one of {sorted(_DEMAG_AIRBOX_VARIANTS)!r}, "
                        f"got {effective_variant!r}"
                    )
            elif self.variant is not None:
                raise ValueError(
                    f"Demag model '{self.model}' does not accept a 'variant' parameter."
                )
        elif self.realization is not None:
            # Legacy realization= API
            if self.realization not in _DEMAG_ALLOWED:
                raise ValueError(
                    f"Demag realization must be one of "
                    f"{sorted(r for r in _DEMAG_ALLOWED if r is not None)!r} "
                    f"or None, got {self.realization!r}"
                )
        elif self.variant is not None:
            raise ValueError(
                "'variant' requires 'model' to be specified (e.g. model='airbox')."
            )

        if self.air_box_policy is not None and not isinstance(self.air_box_policy, AirBoxPolicy):
            raise TypeError("Demag.air_box_policy must be an AirBoxPolicy or None")
        if self.air_box_policy is not None and (
            self.robin_beta_mode is not None or self.robin_beta_factor is not None
        ):
            raise ValueError(
                "Cannot specify both 'air_box_policy' and 'robin_beta_mode'/'robin_beta_factor'"
            )
        policy = self.resolved_air_box_policy()
        if policy is not None and (
            policy.robin_beta_mode is not None or policy.robin_beta_factor is not None
        ):
            resolved = self._resolved_realization()
            if resolved not in {"auto", "poisson_robin"}:
                raise ValueError(
                    "robin_beta_mode and robin_beta_factor require a Robin airbox "
                    f"demag realization, got {resolved!r}"
                )

    def resolved_air_box_policy(self) -> AirBoxPolicy | None:
        if self.air_box_policy is not None:
            return self.air_box_policy
        if self.robin_beta_mode is not None or self.robin_beta_factor is not None:
            return AirBoxPolicy(
                robin_beta_mode=self.robin_beta_mode,
                robin_beta_factor=self.robin_beta_factor,
            )
        return None

    def _resolved_realization(self) -> str:
        """Return the canonical IR realization string."""
        if self.model is not None:
            effective_variant = self.variant or "auto"
            return _MODEL_TO_IR.get(
                (self.model, effective_variant), self.model
            )
        if self.realization is None:
            return "auto"
        return _DEMAG_LEGACY_ALIASES.get(self.realization, self.realization)

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "demag",
            "realization": self._resolved_realization(),
        }


@dataclass(frozen=True, slots=True)
class InterfacialDMI:
    D: float
    interface_normal: tuple[float, float, float] | Any | None = None

    def __init__(
        self,
        D: float,
        interface_normal: Sequence[float] | Any | None = None,
    ) -> None:
        from fullmag.model.structure import (
            MaterialParameterField,
            _validate_material_parameter_field,
        )

        object.__setattr__(self, "D", require_finite(D, "D"))
        if interface_normal is None:
            resolved: object = None
        elif isinstance(interface_normal, MaterialParameterField):
            _validate_material_parameter_field("DmiInterfaceNormal", interface_normal)
            resolved = interface_normal
        else:
            resolved = as_vector3(interface_normal, "interface_normal")
        object.__setattr__(self, "interface_normal", resolved)

    def to_ir(self) -> dict[str, object]:
        from fullmag.model.structure import MaterialParameterField

        ir: dict[str, object] = {"kind": "interfacial_dmi", "D": self.D}
        if isinstance(self.interface_normal, MaterialParameterField):
            ir["interface_normal_field"] = self.interface_normal.to_ir()
        elif self.interface_normal is not None:
            ir["interface_normal"] = list(self.interface_normal)
        return ir


@dataclass(frozen=True, slots=True)
class RotatedInterfacialDMI:
    D: float
    object_ids: tuple[str, ...] | None = None

    def __init__(
        self,
        D: float,
        object_ids: Sequence[str] | None = None,
    ) -> None:
        object.__setattr__(self, "D", require_finite(D, "D"))
        if object_ids is None:
            normalized_ids = None
        else:
            if isinstance(object_ids, (str, bytes)) or not isinstance(
                object_ids, Sequence
            ):
                raise TypeError("object_ids must be a sequence of strings or None")
            normalized: list[str] = []
            for index, object_id in enumerate(object_ids):
                if not isinstance(object_id, str):
                    raise TypeError(f"object_ids[{index}] must be a string")
                normalized.append(require_non_empty(object_id, f"object_ids[{index}]"))
            if not normalized:
                raise ValueError("object_ids must contain at least one object ID")
            if len(set(normalized)) != len(normalized):
                raise ValueError("object_ids must contain unique IDs")
            normalized_ids = tuple(normalized)
        object.__setattr__(self, "object_ids", normalized_ids)

    def to_ir(self) -> dict[str, object]:
        ir: dict[str, object] = {"kind": "rotated_interfacial_dmi", "D": self.D}
        if self.object_ids is not None:
            ir["object_ids"] = list(self.object_ids)
        return ir


@dataclass(frozen=True, slots=True)
class BulkDMI:
    D: float

    def __post_init__(self) -> None:
        object.__setattr__(self, "D", require_finite(self.D, "D"))

    def to_ir(self) -> dict[str, object]:
        return {"kind": "bulk_dmi", "D": self.D}


@dataclass(frozen=True, slots=True)
class Zeeman:
    B: tuple[float, float, float]

    def __init__(self, B: Sequence[float]) -> None:
        object.__setattr__(self, "B", as_vector3(B, "B"))

    def to_ir(self) -> dict[str, object]:
        return {"kind": "zeeman", "B": list(self.B)}


@dataclass(frozen=True, slots=True)
class StaticFieldMap:
    """Cell-wise static external induction map in tesla."""

    id: str
    field_B_T: tuple[tuple[float, float, float], ...]

    def __init__(
        self,
        *,
        id: str,
        field_B_T: Sequence[Sequence[float]],
    ) -> None:
        object.__setattr__(self, "id", require_non_empty(id, "static_field_map.id"))
        if isinstance(field_B_T, (str, bytes)):
            raise TypeError("static_field_map.field_B_T must be a sequence of vectors")
        values: list[tuple[float, float, float]] = []
        for index, vector in enumerate(field_B_T):
            if isinstance(vector, (str, bytes)):
                raise TypeError(f"static_field_map.field_B_T[{index}] must contain three values")
            components = tuple(vector)
            if len(components) != 3:
                raise ValueError(
                    f"static_field_map.field_B_T[{index}] must contain exactly three values"
                )
            values.append(
                tuple(
                    require_finite(value, f"static_field_map.field_B_T[{index}][{axis}]")
                    for axis, value in enumerate(components)
                )
            )
        if not values:
            raise ValueError("static_field_map.field_B_T must not be empty")
        object.__setattr__(self, "field_B_T", tuple(values))

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "static_field_map",
            "id": self.id,
            "field_B_T": [list(vector) for vector in self.field_B_T],
        }


# ── Time dependence envelopes for Oersted field current ──


@dataclass(frozen=True, slots=True)
class Constant:
    """Constant time dependence (default)."""

    def to_ir(self) -> dict[str, object]:
        return {"kind": "constant"}


@dataclass(frozen=True, slots=True)
class Sinusoidal:
    """Sinusoidal time dependence: I(t) = I_dc * (sin(2π·freq·t + phase) + offset)."""

    frequency_hz: float
    phase_rad: float = 0.0
    offset: float = 0.0

    def __post_init__(self) -> None:
        require_positive(self.frequency_hz, "frequency_hz")
        require_finite(self.phase_rad, "phase_rad")
        require_finite(self.offset, "offset")
        object.__setattr__(self, "frequency_hz", float(self.frequency_hz))
        object.__setattr__(self, "phase_rad", float(self.phase_rad))
        object.__setattr__(self, "offset", float(self.offset))

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "sinusoidal",
            "frequency_hz": self.frequency_hz,
            "phase_rad": self.phase_rad,
            "offset": self.offset,
        }


@dataclass(frozen=True, slots=True)
class Pulse:
    """Rectangular pulse: I(t) = I_dc for t_on ≤ t < t_off, else 0."""

    t_on: float
    t_off: float

    def __post_init__(self) -> None:
        require_finite(self.t_on, "t_on")
        require_finite(self.t_off, "t_off")
        if self.t_off <= self.t_on:
            raise ValueError("t_off must be greater than t_on")
        object.__setattr__(self, "t_on", float(self.t_on))
        object.__setattr__(self, "t_off", float(self.t_off))

    def to_ir(self) -> dict[str, object]:
        return {"kind": "pulse", "t_on": self.t_on, "t_off": self.t_off}


@dataclass(frozen=True, slots=True)
class PiecewiseLinear:
    """Piecewise-linear time dependence defined by (time, value) control points.

    The envelope is interpolated linearly between successive points.  Before
    the first point and after the last, the value is held constant at the
    first/last value respectively.

    Parameters
    ----------
    points : sequence of (time, value) pairs
        At least 2 points with strictly increasing times.
    """

    points: tuple[tuple[float, float], ...]

    def __init__(self, points: Sequence[Sequence[float]]) -> None:
        converted = tuple(
            (float(p[0]), float(p[1])) for p in points
        )
        if len(converted) < 2:
            raise ValueError("PiecewiseLinear requires at least 2 points")
        if any(not math.isfinite(t) or not math.isfinite(value) for t, value in converted):
            raise ValueError("PiecewiseLinear points must be finite")
        ts = [p[0] for p in converted]
        if any(t2 <= t1 for t1, t2 in zip(ts, ts[1:])):
            raise ValueError("PiecewiseLinear times must be strictly increasing")
        object.__setattr__(self, "points", converted)

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "piecewise_linear",
            "points": [[t, v] for t, v in self.points],
        }


@dataclass(frozen=True, slots=True)
class SincPulse:
    """Normalized sinc pulse: f(t) = amplitude * sinc(2 * cutoff_hz * (t - t0))."""

    cutoff_hz: float
    t0: float = 0.0
    amplitude: float = 1.0

    def __post_init__(self) -> None:
        require_positive(self.cutoff_hz, "cutoff_hz")
        require_finite(self.t0, "t0")
        if self.t0 < 0.0:
            raise ValueError("t0 must be non-negative")
        require_finite(self.amplitude, "amplitude")
        object.__setattr__(self, "cutoff_hz", float(self.cutoff_hz))
        object.__setattr__(self, "t0", float(self.t0))
        object.__setattr__(self, "amplitude", float(self.amplitude))

    def value_at(self, time_s: float) -> float:
        """Evaluate the normalized sinc with a stable limit at its centre."""
        require_finite(time_s, "time_s")
        x = 2.0 * self.cutoff_hz * (float(time_s) - self.t0)
        if abs(x) < 1e-8:
            pix = math.pi * x
            return self.amplitude * (1.0 - pix * pix / 6.0 + pix**4 / 120.0)
        return self.amplitude * math.sin(math.pi * x) / (math.pi * x)

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "sinc_pulse",
            "cutoff_hz": self.cutoff_hz,
            "t0": self.t0,
            "amplitude": self.amplitude,
        }


TimeDependence = Constant | Sinusoidal | Pulse | PiecewiseLinear | SincPulse

OERSTED_FIELD_MODELS = frozenset({"from_current_solution"})
OERSTED_FIELD_REALIZATIONS = frozenset({"fem_vector_potential", "direct_tetra_quadrature"})


@dataclass(frozen=True, slots=True)
class OerstedCylinder:
    """Oersted field from a cylindrical conductor (STNO / MTJ pillar).

    The field profile H_oe(x,y,z) is computed analytically using Ampère's
    law for an infinite cylinder and precomputed once on the GPU.  At each
    integration step the field is scaled by ``current * time_dependence(t)``.

    Parameters
    ----------
    current : float
        DC current amplitude in Amperes.  Sign determines chirality.
    radius : float
        Cylinder radius in metres.
    center : sequence of 3 floats, optional
        Cross-section centre [m].  Default: (0, 0, 0).
    axis : sequence of 3 floats, optional
        Current-flow axis (unit vector).  Default: (0, 0, 1) = +z.
    time_dependence : TimeDependence, optional
        Time-varying envelope.  Default: constant.
    """

    current: float
    radius: float
    center: tuple[float, float, float] = (0.0, 0.0, 0.0)
    axis: tuple[float, float, float] = (0.0, 0.0, 1.0)
    time_dependence: TimeDependence | None = None
    id: str = "oersted:cylinder"

    def __init__(
        self,
        current: float,
        radius: float,
        center: Sequence[float] = (0.0, 0.0, 0.0),
        axis: Sequence[float] = (0.0, 0.0, 1.0),
        time_dependence: TimeDependence | None = None,
        id: str = "oersted:cylinder",
    ) -> None:
        require_positive(radius, "radius")
        object.__setattr__(self, "current", float(current))
        object.__setattr__(self, "radius", float(radius))
        object.__setattr__(self, "center", as_vector3(center, "center"))
        object.__setattr__(self, "axis", as_vector3(axis, "axis"))
        object.__setattr__(self, "time_dependence", time_dependence)
        object.__setattr__(self, "id", require_non_empty(id, "id"))

    def to_ir(self) -> dict[str, object]:
        ir: dict[str, object] = {
            "kind": "oersted_cylinder",
            "id": self.id,
            "current": self.current,
            "radius": self.radius,
            "center": list(self.center),
            "axis": list(self.axis),
        }
        if self.time_dependence is not None:
            ir["time_dependence"] = self.time_dependence.to_ir()
        return ir


@dataclass(frozen=True, slots=True)
class OerstedField:
    """Oersted field driven by a named current-transport solution.

    The current public executable subset is intentionally narrow:

    - ``model="from_current_solution"`` only,
    - ``source`` must reference a ``CurrentTransport``,
    - planner execution is currently limited to uniform prescribed current
      density in a cylindrical ``solve_region``.
    """

    source: str
    model: str = "from_current_solution"
    id: str | None = None
    realization: str | None = None

    def __post_init__(self) -> None:
        if self.model not in OERSTED_FIELD_MODELS:
            raise ValueError(
                f"OerstedField model must be one of {sorted(OERSTED_FIELD_MODELS)!r}, got {self.model!r}"
            )
        source = require_non_empty(self.source, "source")
        object.__setattr__(self, "source", source)
        object.__setattr__(self, "id", require_non_empty(self.id or f"oersted:{source}", "id"))
        if self.realization is not None:
            realization = require_non_empty(self.realization, "realization").lower()
            if realization not in OERSTED_FIELD_REALIZATIONS:
                raise ValueError(
                    f"OerstedField realization must be one of {sorted(OERSTED_FIELD_REALIZATIONS)!r}, got {self.realization!r}"
                )
            object.__setattr__(self, "realization", realization)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "oersted_field",
            "id": self.id,
            "model": self.model,
            "source": self.source,
        }
        if self.realization is not None:
            payload["realization"] = self.realization
        return payload


@dataclass(frozen=True, slots=True)
class Magnetoelastic:
    """Magnetoelastic coupling energy between a magnet and an elastic body.

    Parameters
    ----------
    magnet : str
        Name of the ``Ferromagnet``.
    body : str
        Name of the ``ElasticBody``.
    law : str
        Name of the ``MagnetostrictionLaw``.
    """

    magnet: str
    body: str
    law: str

    def __post_init__(self) -> None:
        from fullmag._validation import require_non_empty

        object.__setattr__(self, "magnet", require_non_empty(self.magnet, "magnet"))
        object.__setattr__(self, "body", require_non_empty(self.body, "body"))
        object.__setattr__(self, "law", require_non_empty(self.law, "law"))

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "magnetoelastic",
            "magnet": self.magnet,
            "body": self.body,
            "law": self.law,
        }


@dataclass(frozen=True, slots=True)
class UniaxialAnisotropy:
    """Uniaxial magnetocrystalline anisotropy energy.

    With q = m · u = cos(θ) the energy density is::

        e = -Ku1 * q² - Ku2 * q⁴

    For coefficients A and B in A sin²(θ) + B sin⁴(θ), pass
    ku1=A+2*B and ku2=-B. The energies then differ only by A+B.
    The input values are stored directly without an angular conversion.

    Parameters
    ----------
    ku1 : float
        First-order uniaxial anisotropy constant [J/m³].
        When ku2 is zero, a positive value favors the axis and a negative
        value favors its perpendicular plane.
    ku2 : float, optional
        Second-order uniaxial anisotropy constant [J/m³].  Default: 0.
    axis : sequence of 3 floats, optional
        Uniaxial symmetry axis (unit vector).  Default: (0, 0, 1).
    """

    ku1: float
    ku2: float = 0.0
    axis: tuple[float, float, float] = (0.0, 0.0, 1.0)

    def __init__(
        self,
        ku1: float,
        ku2: float = 0.0,
        axis: Sequence[float] = (0.0, 0.0, 1.0),
    ) -> None:
        object.__setattr__(self, "ku1", float(ku1))
        object.__setattr__(self, "ku2", float(ku2))
        object.__setattr__(self, "axis", as_vector3(axis, "axis"))

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "uniaxial_anisotropy",
            "ku1": self.ku1,
            "ku2": self.ku2,
            "axis": list(self.axis),
        }


@dataclass(frozen=True, slots=True)
class CubicAnisotropy:
    """Cubic magnetocrystalline anisotropy energy.

    The anisotropy energy density is::

        e = Kc1*(α₁²α₂² + α₂²α₃² + α₃²α₁²) + Kc2*(α₁²α₂²α₃²) + Kc3*(…)

    where α₁, α₂, α₃ are the direction cosines with respect to the crystal axes.

    Parameters
    ----------
    kc1 : float
        First cubic anisotropy constant [J/m³].
    kc2 : float, optional
        Second cubic anisotropy constant [J/m³].  Default: 0.
    kc3 : float, optional
        Third cubic anisotropy constant [J/m³].  Default: 0.
    axis1 : sequence of 3 floats, optional
        First crystal axis (unit vector).  Default: (1, 0, 0).
    axis2 : sequence of 3 floats, optional
        Second crystal axis (unit vector, perpendicular to axis1).  Default: (0, 1, 0).
    """

    kc1: float
    kc2: float = 0.0
    kc3: float = 0.0
    axis1: tuple[float, float, float] = (1.0, 0.0, 0.0)
    axis2: tuple[float, float, float] = (0.0, 1.0, 0.0)

    def __init__(
        self,
        kc1: float,
        kc2: float = 0.0,
        kc3: float = 0.0,
        axis1: Sequence[float] = (1.0, 0.0, 0.0),
        axis2: Sequence[float] = (0.0, 1.0, 0.0),
    ) -> None:
        object.__setattr__(self, "kc1", float(kc1))
        object.__setattr__(self, "kc2", float(kc2))
        object.__setattr__(self, "kc3", float(kc3))
        object.__setattr__(self, "axis1", as_vector3(axis1, "axis1"))
        object.__setattr__(self, "axis2", as_vector3(axis2, "axis2"))

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "cubic_anisotropy",
            "kc1": self.kc1,
            "kc2": self.kc2,
            "kc3": self.kc3,
            "axis1": list(self.axis1),
            "axis2": list(self.axis2),
        }


@dataclass(frozen=True, slots=True)
class ThermalNoise:
    """Stochastic thermal fluctuations (Brown noise) in the LLG equation.

    The stochastic field amplitude follows the fluctuation-dissipation theorem::

        σ = sqrt(2 α k_B T / (γ μ₀ M_s V Δt))

    Parameters
    ----------
    temperature : float
        Temperature in Kelvin.  Must be positive.
    seed : int, optional
        Random number generator seed for reproducibility.  If ``None`` a
        time-dependent seed is used.
    """

    temperature: float
    seed: int | None = None

    def __post_init__(self) -> None:
        require_positive(self.temperature, "temperature")
        if self.seed is not None and self.seed <= 0:
            raise ValueError("seed must be a positive integer; use None for system entropy")

    def to_ir(self) -> dict[str, object]:
        ir: dict[str, object] = {
            "kind": "thermal_noise",
            "temperature": self.temperature,
        }
        if self.seed is not None:
            ir["seed"] = self.seed
        return ir


@dataclass(frozen=True, slots=True)
class DipolarTipField:
    """Static stray magnetic field generated by an MFM tip (point dipole + optional monopole).

    Evaluates:

        H_tip(r) = (1 / 4 pi) * [ (3 (m_tip . R) R - |R|^2 m_tip) / |R|^5
                                  + q_tip * R / |R|^3 ],   R = r - r_tip.

    Lowered by the Rust FEM/FDM planners into a periodic-image-consistent static
    spatial Zeeman field term without altering backend C-ABIs.
    """

    position_m: tuple[float, float, float]
    moment_Am2: tuple[float, float, float] = (0.0, 0.0, 0.0)
    monopole_Am: float = 0.0
    id: str | None = None

    def __init__(
        self,
        position_m: Sequence[float],
        moment_Am2: Sequence[float] = (0.0, 0.0, 0.0),
        monopole_Am: float = 0.0,
        *,
        id: str | None = None,
    ) -> None:
        pos = as_vector3(position_m, "position_m")
        mom = as_vector3(moment_Am2, "moment_Am2")
        mono = require_finite(monopole_Am, "monopole_Am")
        if math.hypot(*mom) == 0.0 and mono == 0.0:
            raise ValueError(
                "DipolarTipField requires a non-zero moment_Am2 or non-zero monopole_Am"
            )
        resolved_id = require_non_empty(id, "id") if id is not None else None
        object.__setattr__(self, "position_m", pos)
        object.__setattr__(self, "moment_Am2", mom)
        object.__setattr__(self, "monopole_Am", float(mono))
        object.__setattr__(self, "id", resolved_id)

    def to_ir(self) -> dict[str, object]:
        ir: dict[str, object] = {
            "kind": "dipolar_tip_field",
            "position_m": list(self.position_m),
            "moment_Am2": list(self.moment_Am2),
            "monopole_Am": self.monopole_Am,
        }
        if self.id is not None:
            ir["id"] = self.id
        return ir
