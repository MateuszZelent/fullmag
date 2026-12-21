# FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

"""Declarative parametric study-loop IR classes and symbolic sweep handles.

Matches the normative Rust schemas in:
- ``crates/fullmag-authoring/src/builder.rs`` (``SweepLoopNode``, ``SweepAxisSpec``,
  ``SweepAxisGenerator``, ``SweepComputeRoutingSpec``, ``STUDY_PIPELINE_VERSION_V3``)
- ``crates/fullmag-ir/src/parametric_tracking.rs`` (``ParametricModeTrackingIR``,
  ``SweepStatePolicy``, ``ModalFieldRetentionPolicy``, ``AdaptiveBisectionPolicyIR``,
  ``PortCarryRule``, ``SweepInitialStateSeed``)
- ``docs/specs/parametric-study-loops-v1.md``
- ``docs/physics/0835-parametric-field-mode-transport-and-switching-boundaries.md``
"""

from __future__ import annotations

from collections.abc import Callable, Mapping, Sequence
import copy
from dataclasses import dataclass, field
import math
from numbers import Integral, Real
import re
from typing import Any, Union

from fullmag.model.eigen import SUPPORTED_TRACKING_METHODS

MU_0 = 4.0e-7 * math.pi

STUDY_PIPELINE_VERSION_V3 = "study_pipeline.v3"
MAX_SWEEP_AXIS_SAMPLES = 10_000
MAX_SWEEP_NESTING_DEPTH = 4
MAX_SWEEP_TOTAL_CASES = 10_000

_U32_MAX = 0xFFFF_FFFF
_SWEEP_ID_RE = re.compile(r"^[A-Za-z0-9_-]+$")
_AXIS_NAME_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
_HEX64_RE = re.compile(r"^[0-9a-fA-F]{64}$")

CANONICAL_SWEEP_SI_UNITS: tuple[str, ...] = (
    "A/m",
    "rad/m",
    "Hz",
    "rad",
    "m",
    "A/m^2",
    "J/m^3",
    "J/m^2",
    "K",
    "1",
)
_CANONICAL_SI_SET = frozenset(CANONICAL_SWEEP_SI_UNITS)

_SUPPORTED_COMBINATORS = frozenset({"product", "zip"})
_SUPPORTED_RETENTION_POLICIES = frozenset({"all", "top_modes", "stride", "spectrum_only"})
_SUPPORTED_INVALIDATION_SCOPES = frozenset(
    {"spectral_only", "equilibrium_fixed_mesh", "geometry_and_mesh"}
)
_SUPPORTED_NODE_SOURCES = frozenset({"ui_authored", "script_imported", "macro_generated"})
_SECRET_TOKENS = ("token=", "password=", "secret=", "api_key=", "-----begin")


@dataclass(frozen=True, slots=True)
class _UnitConversion:
    si_unit: str
    display_unit: str | None
    to_si: Callable[[float], float]
    from_si: Callable[[float], float]


def _identity(value: float) -> float:
    return float(value)


_DISPLAY_UNIT_CONVERSIONS: dict[str, _UnitConversion] = {
    # Magnetic flux density / field display units -> canonical SI A/m
    "T": _UnitConversion("A/m", "T", lambda v: v / MU_0, lambda v: v * MU_0),
    "mT": _UnitConversion("A/m", "mT", lambda v: (v * 1e-3) / MU_0, lambda v: (v * MU_0) * 1e3),
    "uT": _UnitConversion("A/m", "uT", lambda v: (v * 1e-6) / MU_0, lambda v: (v * MU_0) * 1e6),
    "Oe": _UnitConversion(
        "A/m",
        "Oe",
        lambda v: v * (1e3 / (4.0 * math.pi)),
        lambda v: v * (4.0 * math.pi * 1e-3),
    ),
    "kOe": _UnitConversion(
        "A/m",
        "kOe",
        lambda v: v * (1e6 / (4.0 * math.pi)),
        lambda v: v * (4.0 * math.pi * 1e-6),
    ),
    "kA/m": _UnitConversion("A/m", "kA/m", lambda v: v * 1e3, lambda v: v * 1e-3),
    "MA/m": _UnitConversion("A/m", "MA/m", lambda v: v * 1e6, lambda v: v * 1e-6),
    # Angle display unit -> canonical SI rad
    "deg": _UnitConversion("rad", "deg", math.radians, math.degrees),
    # Frequency display units -> canonical SI Hz
    "GHz": _UnitConversion("Hz", "GHz", lambda v: v * 1e9, lambda v: v * 1e-9),
    "MHz": _UnitConversion("Hz", "MHz", lambda v: v * 1e6, lambda v: v * 1e-6),
    "kHz": _UnitConversion("Hz", "kHz", lambda v: v * 1e3, lambda v: v * 1e-3),
    # Length display units -> canonical SI m
    "nm": _UnitConversion("m", "nm", lambda v: v * 1e-9, lambda v: v * 1e9),
    "um": _UnitConversion("m", "um", lambda v: v * 1e-6, lambda v: v * 1e6),
    "mm": _UnitConversion("m", "mm", lambda v: v * 1e-3, lambda v: v * 1e3),
    # Wavevector display units -> canonical SI rad/m
    "rad/um": _UnitConversion("rad/m", "rad/um", lambda v: v * 1e6, lambda v: v * 1e-6),
    "rad/nm": _UnitConversion("rad/m", "rad/nm", lambda v: v * 1e9, lambda v: v * 1e-9),
    # Energy density / interfacial energy display units
    "kJ/m^3": _UnitConversion("J/m^3", "kJ/m^3", lambda v: v * 1e3, lambda v: v * 1e-3),
    "MJ/m^3": _UnitConversion("J/m^3", "MJ/m^3", lambda v: v * 1e6, lambda v: v * 1e-6),
    "mJ/m^2": _UnitConversion("J/m^2", "mJ/m^2", lambda v: v * 1e-3, lambda v: v * 1e3),
}

_TESLA_DISPLAY_UNITS = frozenset({"T", "mT", "uT"})


def resolve_sweep_unit(unit: str) -> _UnitConversion:
    """Resolve an authoring unit string into its canonical SI unit and conversion functions."""
    if not isinstance(unit, str) or not unit.strip():
        raise ValueError("unit must be a non-empty string")
    if unit in _CANONICAL_SI_SET:
        return _UnitConversion(unit, None, _identity, _identity)
    conversion = _DISPLAY_UNIT_CONVERSIONS.get(unit)
    if conversion is not None:
        return conversion
    supported = ", ".join((*CANONICAL_SWEEP_SI_UNITS, *sorted(_DISPLAY_UNIT_CONVERSIONS)))
    raise ValueError(f"unsupported sweep unit {unit!r}; supported units: {supported}")


def display_unit_is_tesla_like(display_unit: str | None) -> bool:
    return display_unit in _TESLA_DISPLAY_UNITS


def _validate_display_unit_for_si(display_unit: str, si_unit: str, context: str) -> str:
    """Validate that ``display_unit`` is dimensionally compatible with canonical ``si_unit``."""
    _require_non_empty_str(display_unit, context)
    if display_unit == si_unit:
        return display_unit
    conversion = _DISPLAY_UNIT_CONVERSIONS.get(display_unit)
    if conversion is None or conversion.si_unit != si_unit:
        raise ValueError(
            f"{context} {display_unit!r} is incompatible with canonical SI unit {si_unit!r}"
        )
    return display_unit


def try_si_to_display_roundtrip(
    value_si: float,
    display_unit: str,
    *,
    expected_si_unit: str | None = None,
    clean_only: bool = False,
) -> float | None:
    """Convert an SI float to ``display_unit`` only when converting back is bit-exact."""
    conversion = _DISPLAY_UNIT_CONVERSIONS.get(display_unit)
    if conversion is None:
        return None
    if expected_si_unit is not None and conversion.si_unit != expected_si_unit:
        return None
    raw_disp = conversion.from_si(value_si)
    if not math.isfinite(raw_disp):
        return None
    formats = ("{:.12g}",) if clean_only else ("{:.12g}", "{:.15g}", "{:.17g}")
    for fmt in formats:
        candidate = float(fmt.format(raw_disp))
        if conversion.to_si(candidate) == value_si:
            return candidate
    if not clean_only and conversion.to_si(raw_disp) == value_si:
        return raw_disp
    return None


def _require_finite_float(value: object, name: str) -> float:
    if isinstance(value, bool) or not isinstance(value, Real):
        raise ValueError(f"{name} must be a finite number, got {type(value).__name__}")
    numeric = float(value)
    if not math.isfinite(numeric):
        raise ValueError(f"{name} must be finite, got {value!r}")
    return numeric


def _require_int_in_range(value: object, name: str, minimum: int, maximum: int) -> int:
    if isinstance(value, bool) or not isinstance(value, Integral):
        raise ValueError(f"{name} must be an integer, got {type(value).__name__}")
    integer = int(value)
    if integer < minimum or integer > maximum:
        raise ValueError(f"{name} must be in [{minimum}, {maximum}], got {integer}")
    return integer


def _require_non_empty_str(value: object, name: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{name} must be a non-empty string")
    return value


def _reject_unknown_keys(data: Mapping[str, object], allowed: frozenset[str], context: str) -> None:
    unknown = sorted(str(key) for key in data if key not in allowed)
    if unknown:
        raise ValueError(f"{context} contains unknown field(s): {', '.join(unknown)}")


# ---------------------------------------------------------------------------
# Sweep Axis Generators
# ---------------------------------------------------------------------------


@dataclass(frozen=True, slots=True)
class LinspaceGenerator:
    """Evenly spaced inclusive sample generator preserving declared scan order."""

    start: float
    stop: float
    count: int

    def __post_init__(self) -> None:
        start = _require_finite_float(self.start, "linspace.start")
        stop = _require_finite_float(self.stop, "linspace.stop")
        count = _require_int_in_range(self.count, "linspace.count", 1, MAX_SWEEP_AXIS_SAMPLES)
        object.__setattr__(self, "start", start)
        object.__setattr__(self, "stop", stop)
        object.__setattr__(self, "count", count)

    def scaled(self, fn: Callable[[float], float]) -> "LinspaceGenerator":
        return LinspaceGenerator(fn(self.start), fn(self.stop), self.count)

    def expand(self) -> tuple[float, ...]:
        if self.count == 1:
            return (self.start,)
        denom = float(self.count - 1)
        out: list[float] = []
        for idx in range(self.count):
            if idx == 0:
                value = self.start
            elif idx + 1 == self.count:
                value = self.stop
            else:
                value = self.start + (self.stop - self.start) * (float(idx) / denom)
            if not math.isfinite(value):
                raise ValueError(f"linspace produced non-finite value at index {idx}")
            out.append(value)
        return tuple(out)

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "linspace",
            "start_si": self.start,
            "stop_si": self.stop,
            "count": self.count,
        }

    @classmethod
    def from_ir(cls, data: Mapping[str, object]) -> "LinspaceGenerator":
        _reject_unknown_keys(data, frozenset({"kind", "start_si", "stop_si", "count"}), "linspace generator")
        if data.get("kind") != "linspace":
            raise ValueError(f"expected generator kind 'linspace', got {data.get('kind')!r}")
        return cls(
            start=_require_finite_float(data.get("start_si"), "linspace.start_si"),
            stop=_require_finite_float(data.get("stop_si"), "linspace.stop_si"),
            count=_require_int_in_range(data.get("count"), "linspace.count", 1, MAX_SWEEP_AXIS_SAMPLES),
        )


@dataclass(frozen=True, slots=True)
class LogspaceGenerator:
    """Logarithmically spaced strictly-positive sample generator."""

    start: float
    stop: float
    count: int

    def __post_init__(self) -> None:
        start = _require_finite_float(self.start, "logspace.start")
        stop = _require_finite_float(self.stop, "logspace.stop")
        if start <= 0.0 or stop <= 0.0:
            raise ValueError("logspace start and stop must be strictly positive")
        count = _require_int_in_range(self.count, "logspace.count", 1, MAX_SWEEP_AXIS_SAMPLES)
        object.__setattr__(self, "start", start)
        object.__setattr__(self, "stop", stop)
        object.__setattr__(self, "count", count)

    def scaled(self, fn: Callable[[float], float]) -> "LogspaceGenerator":
        return LogspaceGenerator(fn(self.start), fn(self.stop), self.count)

    def expand(self) -> tuple[float, ...]:
        if self.count == 1:
            return (self.start,)
        log_start = math.log(self.start)
        log_stop = math.log(self.stop)
        denom = float(self.count - 1)
        out: list[float] = []
        for idx in range(self.count):
            if idx == 0:
                value = self.start
            elif idx + 1 == self.count:
                value = self.stop
            else:
                value = math.exp(log_start + (log_stop - log_start) * (float(idx) / denom))
            if not math.isfinite(value):
                raise ValueError(f"logspace produced non-finite value at index {idx}")
            out.append(value)
        return tuple(out)

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "logspace",
            "start_si": self.start,
            "stop_si": self.stop,
            "count": self.count,
        }

    @classmethod
    def from_ir(cls, data: Mapping[str, object]) -> "LogspaceGenerator":
        _reject_unknown_keys(data, frozenset({"kind", "start_si", "stop_si", "count"}), "logspace generator")
        if data.get("kind") != "logspace":
            raise ValueError(f"expected generator kind 'logspace', got {data.get('kind')!r}")
        return cls(
            start=_require_finite_float(data.get("start_si"), "logspace.start_si"),
            stop=_require_finite_float(data.get("stop_si"), "logspace.stop_si"),
            count=_require_int_in_range(data.get("count"), "logspace.count", 1, MAX_SWEEP_AXIS_SAMPLES),
        )


@dataclass(frozen=True, slots=True)
class ExplicitListGenerator:
    """Explicit ordered sequence of finite sample values."""

    values: tuple[float, ...]

    def __post_init__(self) -> None:
        if isinstance(self.values, (str, bytes, bytearray)):
            raise ValueError("explicit_list values must be a sequence of finite numbers")
        try:
            raw = tuple(self.values)
        except TypeError as exc:
            raise ValueError("explicit_list values must be a sequence of finite numbers") from exc
        if not raw:
            raise ValueError("explicit_list values must not be empty")
        if len(raw) > MAX_SWEEP_AXIS_SAMPLES:
            raise ValueError(
                f"explicit_list length {len(raw)} exceeds maximum allowed {MAX_SWEEP_AXIS_SAMPLES}"
            )
        normalized = tuple(
            _require_finite_float(item, f"explicit_list.values[{idx}]")
            for idx, item in enumerate(raw)
        )
        object.__setattr__(self, "values", normalized)

    def scaled(self, fn: Callable[[float], float]) -> "ExplicitListGenerator":
        return ExplicitListGenerator(tuple(fn(v) for v in self.values))

    def expand(self) -> tuple[float, ...]:
        return self.values

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "explicit_list",
            "values_si": list(self.values),
        }

    @classmethod
    def from_ir(cls, data: Mapping[str, object]) -> "ExplicitListGenerator":
        _reject_unknown_keys(data, frozenset({"kind", "values_si"}), "explicit_list generator")
        if data.get("kind") != "explicit_list":
            raise ValueError(f"expected generator kind 'explicit_list', got {data.get('kind')!r}")
        raw = data.get("values_si")
        if not isinstance(raw, Sequence) or isinstance(raw, (str, bytes, bytearray)):
            raise ValueError("explicit_list.values_si must be a list of finite numbers")
        return cls(values=tuple(raw))  # type: ignore[arg-type]


@dataclass(frozen=True, slots=True)
class SymmetricLoopGenerator:
    """Symmetric full hysteresis loop generator (+peak -> -peak -> +peak)."""

    peak: float
    points_per_branch: int

    def __post_init__(self) -> None:
        peak = _require_finite_float(self.peak, "symmetric_loop.peak")
        if peak <= 0.0:
            raise ValueError("symmetric_loop peak must be finite and strictly positive")
        ppb = _require_int_in_range(
            self.points_per_branch,
            "symmetric_loop.points_per_branch",
            2,
            (MAX_SWEEP_AXIS_SAMPLES + 1) // 2,
        )
        total = ppb * 2 - 1
        if total > MAX_SWEEP_AXIS_SAMPLES:
            raise ValueError(
                f"symmetric_loop sample count {total} exceeds maximum allowed {MAX_SWEEP_AXIS_SAMPLES}"
            )
        object.__setattr__(self, "peak", peak)
        object.__setattr__(self, "points_per_branch", ppb)

    def scaled(self, fn: Callable[[float], float]) -> "SymmetricLoopGenerator":
        return SymmetricLoopGenerator(fn(self.peak), self.points_per_branch)

    def expand(self) -> tuple[float, ...]:
        denom = float(self.points_per_branch - 1)
        out: list[float] = []
        # Descending branch: +peak -> -peak
        for idx in range(self.points_per_branch):
            if idx == 0:
                value = self.peak
            elif idx + 1 == self.points_per_branch:
                value = -self.peak
            else:
                value = self.peak * (1.0 - 2.0 * (float(idx) / denom))
            if not math.isfinite(value):
                raise ValueError(f"symmetric_loop produced non-finite value at descending index {idx}")
            out.append(value)
        # Ascending branch: -peak -> +peak (skipping duplicate turnaround vertex)
        for idx in range(1, self.points_per_branch):
            if idx + 1 == self.points_per_branch:
                value = self.peak
            else:
                value = self.peak * (2.0 * (float(idx) / denom) - 1.0)
            if not math.isfinite(value):
                raise ValueError(f"symmetric_loop produced non-finite value at ascending index {idx}")
            out.append(value)
        return tuple(out)

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "symmetric_loop",
            "peak_si": self.peak,
            "points_per_branch": self.points_per_branch,
        }

    @classmethod
    def from_ir(cls, data: Mapping[str, object]) -> "SymmetricLoopGenerator":
        _reject_unknown_keys(
            data,
            frozenset({"kind", "peak_si", "points_per_branch"}),
            "symmetric_loop generator",
        )
        if data.get("kind") != "symmetric_loop":
            raise ValueError(f"expected generator kind 'symmetric_loop', got {data.get('kind')!r}")
        return cls(
            peak=_require_finite_float(data.get("peak_si"), "symmetric_loop.peak_si"),
            points_per_branch=_require_int_in_range(
                data.get("points_per_branch"),
                "symmetric_loop.points_per_branch",
                2,
                (MAX_SWEEP_AXIS_SAMPLES + 1) // 2,
            ),
        )


SweepGenerator = Union[
    LinspaceGenerator,
    LogspaceGenerator,
    ExplicitListGenerator,
    SymmetricLoopGenerator,
]


def sweep_generator_from_ir(data: Mapping[str, object]) -> SweepGenerator:
    if not isinstance(data, Mapping):
        raise ValueError("sweep axis generator must be an object")
    kind = data.get("kind")
    if kind == "linspace":
        return LinspaceGenerator.from_ir(data)
    if kind == "logspace":
        return LogspaceGenerator.from_ir(data)
    if kind == "explicit_list":
        return ExplicitListGenerator.from_ir(data)
    if kind == "symmetric_loop":
        return SymmetricLoopGenerator.from_ir(data)
    raise ValueError(f"unsupported sweep axis generator kind {kind!r}")


def linspace(start: float, stop: float, count: int) -> LinspaceGenerator:
    """Create a deterministic inclusive evenly-spaced sweep generator."""
    return LinspaceGenerator(start=start, stop=stop, count=count)


def logspace(start: float, stop: float, count: int) -> LogspaceGenerator:
    """Create a deterministic logarithmically-spaced positive sweep generator."""
    return LogspaceGenerator(start=start, stop=stop, count=count)


def symmetric_loop(peak: float, points_per_branch: int) -> SymmetricLoopGenerator:
    """Create a deterministic symmetric loop (+peak -> -peak -> +peak) generator."""
    return SymmetricLoopGenerator(peak=peak, points_per_branch=points_per_branch)


# ---------------------------------------------------------------------------
# Sweep Axis & Symbolic Handles
# ---------------------------------------------------------------------------


class SweepAxis:
    """Declarative parametric sweep axis normalized strictly to canonical SI."""

    __slots__ = (
        "name",
        "target_path",
        "expression",
        "label",
        "si_unit",
        "display_unit",
        "generator",
        "values_si",
    )

    def __init__(
        self,
        name: str,
        values: SweepGenerator | Sequence[float],
        *,
        unit: str = "1",
        target_path: str | None = None,
        expression: str | None = None,
        label: str | None = None,
        display_unit: str | None = None,
    ) -> None:
        if not isinstance(name, str) or not _AXIS_NAME_RE.match(name):
            raise ValueError(f"sweep axis name {name!r} must be a valid ASCII identifier")
        conversion = resolve_sweep_unit(unit)
        resolved_display_unit: str | None = conversion.display_unit
        if display_unit is not None:
            _validate_display_unit_for_si(
                display_unit,
                conversion.si_unit,
                "SweepAxis.display_unit",
            )
            if conversion.display_unit is not None and conversion.display_unit != display_unit:
                raise ValueError(
                    f"SweepAxis display_unit {display_unit!r} conflicts with authoring unit {unit!r}"
                )
            resolved_display_unit = display_unit

        if isinstance(
            values,
            (LinspaceGenerator, LogspaceGenerator, ExplicitListGenerator, SymmetricLoopGenerator),
        ):
            raw_generator: SweepGenerator = values
        else:
            raw_generator = ExplicitListGenerator(values)  # type: ignore[arg-type]

        if target_path is not None:
            if not isinstance(target_path, str) or not target_path.strip():
                raise ValueError(f"sweep axis {name!r} target_path must not be empty")
            if any(ch.isspace() for ch in target_path):
                raise ValueError(f"sweep axis {name!r} target_path must not contain whitespace")

        if expression is not None and (not isinstance(expression, str) or not expression.strip()):
            raise ValueError(f"sweep axis {name!r} expression must be a non-empty string or None")

        if label is not None and (not isinstance(label, str) or not label.strip()):
            raise ValueError(f"sweep axis {name!r} label must be a non-empty string or None")

        si_generator = raw_generator.scaled(conversion.to_si)
        values_si = si_generator.expand()

        self.name: str = name
        self.target_path: str | None = target_path
        self.expression: str | None = expression
        self.label: str | None = label
        self.si_unit: str = conversion.si_unit
        self.display_unit: str | None = resolved_display_unit
        self.generator: SweepGenerator = si_generator
        self.values_si: tuple[float, ...] = values_si

    def with_target_path(self, target_path: str) -> "SweepAxis":
        if not isinstance(target_path, str) or not target_path.strip():
            raise ValueError(f"sweep axis {self.name!r} target_path must not be empty")
        if any(ch.isspace() for ch in target_path):
            raise ValueError(f"sweep axis {self.name!r} target_path must not contain whitespace")
        clone = SweepAxis.__new__(SweepAxis)
        clone.name = self.name
        clone.target_path = target_path
        clone.expression = self.expression
        clone.label = self.label
        clone.si_unit = self.si_unit
        clone.display_unit = self.display_unit
        clone.generator = self.generator
        clone.values_si = self.values_si
        return clone

    def __len__(self) -> int:
        return len(self.values_si)

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, SweepAxis):
            return NotImplemented
        return (
            self.name == other.name
            and self.target_path == other.target_path
            and self.expression == other.expression
            and self.si_unit == other.si_unit
            and self.display_unit == other.display_unit
            and self.generator == other.generator
            and self.values_si == other.values_si
        )

    def __repr__(self) -> str:
        return (
            f"SweepAxis(name={self.name!r}, si_unit={self.si_unit!r}, "
            f"display_unit={self.display_unit!r}, target_path={self.target_path!r}, "
            f"generator={self.generator!r})"
        )

    def to_ir(self) -> dict[str, object]:
        if not self.target_path or not self.target_path.strip():
            raise ValueError(
                f"sweep axis {self.name!r} requires a non-empty target_path "
                f"(pass target_path=... or bind sw.{self.name} inside the sweep block)"
            )
        payload: dict[str, object] = {
            "name": self.name,
            "target_path": self.target_path,
            "generator": self.generator.to_ir(),
            "si_unit": self.si_unit,
            "values_si": list(self.values_si),
        }
        if self.expression is not None:
            payload["expression"] = self.expression
        if self.display_unit is not None:
            payload["display_unit"] = self.display_unit
        return payload

    @classmethod
    def from_ir(cls, data: Mapping[str, object]) -> "SweepAxis":
        if not isinstance(data, Mapping):
            raise ValueError("SweepAxis IR must be an object")
        name = _require_non_empty_str(data.get("name"), "SweepAxis.name")
        if not _AXIS_NAME_RE.match(name):
            raise ValueError(f"sweep axis name {name!r} must be a valid ASCII identifier")
        target_path = _require_non_empty_str(data.get("target_path"), f"SweepAxis({name}).target_path")
        if any(ch.isspace() for ch in target_path):
            raise ValueError(f"sweep axis {name!r} target_path must not contain whitespace")
        si_unit = _require_non_empty_str(data.get("si_unit"), f"SweepAxis({name}).si_unit")
        if si_unit not in _CANONICAL_SI_SET:
            raise ValueError(
                f"sweep axis {name!r} si_unit {si_unit!r} is not a canonical SI unit "
                f"(allowed: {', '.join(CANONICAL_SWEEP_SI_UNITS)})"
            )
        display_unit = data.get("display_unit")
        if display_unit is not None:
            display_unit = _validate_display_unit_for_si(
                display_unit,  # type: ignore[arg-type]
                si_unit,
                f"SweepAxis({name}).display_unit",
            )
        expression = data.get("expression")
        if expression is not None:
            _require_non_empty_str(expression, f"SweepAxis({name}).expression")
        generator = sweep_generator_from_ir(data.get("generator"))  # type: ignore[arg-type]
        expected_values = generator.expand()
        raw_values = data.get("values_si")
        if raw_values is None:
            values_si = expected_values
        else:
            if not isinstance(raw_values, Sequence) or isinstance(raw_values, (str, bytes, bytearray)):
                raise ValueError(f"sweep axis {name!r} values_si must be a list of finite numbers")
            if len(raw_values) != len(expected_values):
                raise ValueError(
                    f"sweep axis {name!r} values_si length {len(raw_values)} does not match "
                    f"generator length {len(expected_values)}"
                )
            parsed: list[float] = []
            for idx, (raw_val, exp_val) in enumerate(zip(raw_values, expected_values)):
                actual = _require_finite_float(raw_val, f"SweepAxis({name}).values_si[{idx}]")
                tol = 1.0e-12 * max(1.0, abs(exp_val))
                if abs(actual - exp_val) > tol:
                    raise ValueError(
                        f"sweep axis {name!r} values_si[{idx}] ({actual}) does not match "
                        f"generator sample ({exp_val}) within tolerance {tol}"
                    )
                parsed.append(actual)
            values_si = tuple(parsed)

        inst = cls.__new__(cls)
        inst.name = name
        inst.target_path = target_path
        inst.expression = expression if isinstance(expression, str) else None
        inst.label = None
        inst.si_unit = si_unit
        inst.display_unit = display_unit if isinstance(display_unit, str) else None
        inst.generator = generator
        inst.values_si = values_si
        return inst


@dataclass(frozen=True, slots=True)
class SweepParamRef:
    """Symbolic reference returned by ``sw.<axis_name>`` inside ``with study.sweep(...) as sw:``."""

    axis_name: str
    si_unit: str
    display_unit: str | None
    pilot_value_si: float
    sweep_id: str | None = None

    @property
    def token(self) -> str:
        return f"$sw.{self.axis_name}"


class SweepScope:
    """Context object yielded by ``with study.sweep(...) as sw:``."""

    __slots__ = ("_sweep_id", "_refs")

    def __init__(self, sweep_id: str, refs: Mapping[str, SweepParamRef]) -> None:
        object.__setattr__(self, "_sweep_id", sweep_id)
        object.__setattr__(self, "_refs", dict(refs))

    def __getattr__(self, name: str) -> SweepParamRef:
        if name.startswith("_"):
            raise AttributeError(name)
        refs: dict[str, SweepParamRef] = object.__getattribute__(self, "_refs")
        if name in refs:
            return refs[name]
        available = ", ".join(sorted(refs))
        raise AttributeError(
            f"SweepScope has no axis {name!r}; available axes: {available or '<none>'}"
        )

    def __dir__(self) -> list[str]:
        refs: dict[str, SweepParamRef] = object.__getattribute__(self, "_refs")
        return sorted(set(super().__dir__()) | set(refs))

    def __repr__(self) -> str:
        sweep_id = object.__getattribute__(self, "_sweep_id")
        refs: dict[str, SweepParamRef] = object.__getattribute__(self, "_refs")
        return f"SweepScope(sweep_id={sweep_id!r}, axes={tuple(refs.keys())!r})"


# ---------------------------------------------------------------------------
# Field Retention Policy
# ---------------------------------------------------------------------------


class _StrideDescriptor:
    """Expose ``FieldRetention.stride(n)`` on the class and ``instance.stride`` on instances."""

    def __get__(
        self,
        instance: "FieldRetention | None",
        owner: type["FieldRetention"],
    ) -> Any:
        if instance is None:
            def _factory(
                stride: int,
                *,
                store_equilibrium_m: bool = True,
            ) -> FieldRetention:
                return owner(
                    policy="stride",
                    stride=stride,
                    store_equilibrium_m=store_equilibrium_m,
                )

            return _factory
        return instance._stride


class FieldRetention:
    """Modal and equilibrium 3D field chunk retention policy (``ModalFieldRetentionPolicy``)."""

    __slots__ = ("policy", "top_k", "_stride", "store_equilibrium_m")

    stride = _StrideDescriptor()

    def __init__(
        self,
        policy: str = "all",
        *,
        top_k: int | None = None,
        stride: int | None = None,
        store_equilibrium_m: bool = True,
    ) -> None:
        if not isinstance(policy, str) or policy not in _SUPPORTED_RETENTION_POLICIES:
            supported = ", ".join(sorted(_SUPPORTED_RETENTION_POLICIES))
            raise ValueError(f"field_retention.policy must be one of: {supported}")
        if not isinstance(store_equilibrium_m, bool):
            raise TypeError("field_retention.store_equilibrium_m must be a bool")

        resolved_top_k: int | None = None
        resolved_stride: int | None = None
        if policy in ("all", "spectrum_only"):
            if top_k is not None:
                raise ValueError(f"field_retention.top_k must be None when policy is {policy!r}")
            if stride is not None:
                raise ValueError(f"field_retention.stride must be None when policy is {policy!r}")
        elif policy == "top_modes":
            if top_k is None:
                raise ValueError("field_retention.top_k must be >= 1 when policy is 'top_modes'")
            resolved_top_k = _require_int_in_range(top_k, "field_retention.top_k", 1, _U32_MAX)
            if stride is not None:
                raise ValueError("field_retention.stride must be None when policy is 'top_modes'")
        elif policy == "stride":
            if stride is None:
                raise ValueError("field_retention.stride must be >= 1 when policy is 'stride'")
            resolved_stride = _require_int_in_range(stride, "field_retention.stride", 1, _U32_MAX)
            if top_k is not None:
                raise ValueError("field_retention.top_k must be None when policy is 'stride'")

        self.policy: str = policy
        self.top_k: int | None = resolved_top_k
        self._stride: int | None = resolved_stride
        self.store_equilibrium_m: bool = store_equilibrium_m

    @classmethod
    def all(cls, *, store_equilibrium_m: bool = True) -> "FieldRetention":
        return cls(policy="all", store_equilibrium_m=store_equilibrium_m)

    @classmethod
    def top_modes(cls, top_k: int, *, store_equilibrium_m: bool = True) -> "FieldRetention":
        return cls(policy="top_modes", top_k=top_k, store_equilibrium_m=store_equilibrium_m)

    @classmethod
    def spectrum_only(cls, *, store_equilibrium_m: bool = True) -> "FieldRetention":
        return cls(policy="spectrum_only", store_equilibrium_m=store_equilibrium_m)

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, FieldRetention):
            return NotImplemented
        return (
            self.policy == other.policy
            and self.top_k == other.top_k
            and self._stride == other._stride
            and self.store_equilibrium_m == other.store_equilibrium_m
        )

    def __repr__(self) -> str:
        parts = [f"policy={self.policy!r}"]
        if self.top_k is not None:
            parts.append(f"top_k={self.top_k!r}")
        if self._stride is not None:
            parts.append(f"stride={self._stride!r}")
        parts.append(f"store_equilibrium_m={self.store_equilibrium_m!r}")
        return f"FieldRetention({', '.join(parts)})"

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "policy": self.policy,
            "store_equilibrium_m": self.store_equilibrium_m,
        }
        if self.top_k is not None:
            payload["top_k"] = self.top_k
        if self._stride is not None:
            payload["stride"] = self._stride
        return payload

    @classmethod
    def from_ir(cls, data: Mapping[str, object]) -> "FieldRetention":
        if not isinstance(data, Mapping):
            raise ValueError("field_retention must be an object")
        _reject_unknown_keys(
            data,
            frozenset({"policy", "top_k", "stride", "store_equilibrium_m"}),
            "field_retention",
        )
        return cls(
            policy=str(data.get("policy", "all")),
            top_k=data.get("top_k"),  # type: ignore[arg-type]
            stride=data.get("stride"),  # type: ignore[arg-type]
            store_equilibrium_m=data.get("store_equilibrium_m", True),  # type: ignore[arg-type]
        )


# ---------------------------------------------------------------------------
# State Policy, Carry Ports, Adaptive Bisection, Compute Routing, Mode Tracking
# ---------------------------------------------------------------------------


@dataclass(frozen=True, slots=True)
class PortCarryRule:
    """Typed inter-case port handoff rule for continuation sweep policies."""

    from_stage_id: str
    to_stage_id: str
    from_port: str = "final_state"
    to_port: str = "initial_state"

    def __post_init__(self) -> None:
        _require_non_empty_str(self.from_stage_id, "carry_ports[].from_stage_id")
        _require_non_empty_str(self.from_port, "carry_ports[].from_port")
        _require_non_empty_str(self.to_stage_id, "carry_ports[].to_stage_id")
        _require_non_empty_str(self.to_port, "carry_ports[].to_port")

    def to_ir(self) -> dict[str, object]:
        return {
            "from_stage_id": self.from_stage_id,
            "from_port": self.from_port,
            "to_stage_id": self.to_stage_id,
            "to_port": self.to_port,
        }

    @classmethod
    def from_ir(cls, data: Mapping[str, object]) -> "PortCarryRule":
        if not isinstance(data, Mapping):
            raise ValueError("carry_ports entry must be an object")
        _reject_unknown_keys(
            data,
            frozenset({"from_stage_id", "from_port", "to_stage_id", "to_port"}),
            "carry_ports entry",
        )
        return cls(
            from_stage_id=_require_non_empty_str(data.get("from_stage_id"), "carry_ports[].from_stage_id"),
            from_port=_require_non_empty_str(data.get("from_port"), "carry_ports[].from_port"),
            to_stage_id=_require_non_empty_str(data.get("to_stage_id"), "carry_ports[].to_stage_id"),
            to_port=_require_non_empty_str(data.get("to_port"), "carry_ports[].to_port"),
        )


@dataclass(frozen=True, slots=True)
class SweepInitialStateSeed:
    """Deterministic initial-state seed for ``SweepStatePolicy.independent``."""

    kind: str = "authored_initial_state"
    artifact_id: str | None = None
    content_sha256: str | None = None

    def __post_init__(self) -> None:
        if self.kind == "authored_initial_state":
            if self.artifact_id is not None or self.content_sha256 is not None:
                raise ValueError(
                    "authored_initial_state seed does not accept artifact_id or content_sha256"
                )
        elif self.kind == "pinned_artifact":
            _require_non_empty_str(self.artifact_id, "state_policy.seed.artifact_id")
            if not isinstance(self.content_sha256, str) or not _HEX64_RE.match(self.content_sha256):
                raise ValueError(
                    "state_policy.seed.content_sha256 must be a 64-character hex SHA-256 digest"
                )
        else:
            raise ValueError(
                f"state_policy.seed.kind must be 'authored_initial_state' or 'pinned_artifact', "
                f"got {self.kind!r}"
            )

    @classmethod
    def authored_initial_state(cls) -> "SweepInitialStateSeed":
        return cls(kind="authored_initial_state")

    @classmethod
    def pinned_artifact(cls, artifact_id: str, content_sha256: str) -> "SweepInitialStateSeed":
        return cls(
            kind="pinned_artifact",
            artifact_id=artifact_id,
            content_sha256=content_sha256,
        )

    def to_ir(self) -> dict[str, object]:
        if self.kind == "authored_initial_state":
            return {"kind": "authored_initial_state"}
        return {
            "kind": "pinned_artifact",
            "artifact_id": self.artifact_id,
            "content_sha256": self.content_sha256,
        }

    @classmethod
    def from_ir(cls, data: Mapping[str, object]) -> "SweepInitialStateSeed":
        if not isinstance(data, Mapping):
            raise ValueError("state_policy.seed must be an object")
        kind = data.get("kind")
        if kind == "authored_initial_state":
            _reject_unknown_keys(data, frozenset({"kind"}), "state_policy.seed")
            return cls.authored_initial_state()
        if kind == "pinned_artifact":
            _reject_unknown_keys(
                data,
                frozenset({"kind", "artifact_id", "content_sha256"}),
                "state_policy.seed",
            )
            return cls.pinned_artifact(
                artifact_id=_require_non_empty_str(data.get("artifact_id"), "state_policy.seed.artifact_id"),
                content_sha256=_require_non_empty_str(
                    data.get("content_sha256"), "state_policy.seed.content_sha256"
                ),
            )
        raise ValueError(f"unsupported state_policy.seed.kind {kind!r}")


_HYSTERESIS_SUPERVISOR_KEYS = frozenset(
    {
        "mode",
        "adaptive_step",
        "solver_escalation",
        "perturbation_probe",
        "thermal_kick",
        "isothermal",
        "grains_policy",
        "grains_preset",
        "nucleation_spot_policy",
        "nucleation_spot",
        "budget",
    }
)
_HYSTERESIS_SUPERVISOR_MODES = frozenset(
    {"off", "conservative", "auto", "pbc_realistic", "custom"}
)


def _normalize_rollback_supervisor(value: object | None) -> dict[str, object] | None:
    if value is None:
        return None
    if hasattr(value, "to_ir"):
        ir = value.to_ir()
        if not isinstance(ir, Mapping):
            raise ValueError("rollback_supervisor.to_ir() must return an object")
        raw = dict(ir)
    elif isinstance(value, Mapping):
        raw = dict(value)
    else:
        raise TypeError("rollback_supervisor must be a HysteresisSupervisor, mapping, or None")
    _reject_unknown_keys(raw, _HYSTERESIS_SUPERVISOR_KEYS, "state_policy.rollback_supervisor")
    if "mode" in raw:
        mode = raw["mode"]
        if not isinstance(mode, str) or mode not in _HYSTERESIS_SUPERVISOR_MODES:
            supported = ", ".join(sorted(_HYSTERESIS_SUPERVISOR_MODES))
            raise ValueError(
                f"state_policy.rollback_supervisor.mode must be one of: {supported}, got {mode!r}"
            )
    return copy.deepcopy(raw)


@dataclass(frozen=True, slots=True)
class SweepStatePolicy:
    """Inter-case causal state and legal parallelism policy (``SweepStatePolicy``)."""

    kind: str = "independent"
    seed: SweepInitialStateSeed | None = None
    carry_ports: tuple[PortCarryRule, ...] = ()
    rollback_supervisor: dict[str, object] | None = None
    sequential_prefix_until_stage_id: str | None = None

    def __post_init__(self) -> None:
        if self.kind == "independent":
            seed = self.seed if self.seed is not None else SweepInitialStateSeed.authored_initial_state()
            if not isinstance(seed, SweepInitialStateSeed):
                if isinstance(seed, Mapping):
                    seed = SweepInitialStateSeed.from_ir(seed)
                else:
                    raise TypeError("independent state_policy seed must be SweepInitialStateSeed")
            if self.carry_ports:
                raise ValueError("independent state_policy cannot declare carry_ports")
            if self.rollback_supervisor is not None:
                raise ValueError("independent state_policy cannot declare rollback_supervisor")
            if self.sequential_prefix_until_stage_id is not None:
                raise ValueError(
                    "independent state_policy cannot declare sequential_prefix_until_stage_id"
                )
            object.__setattr__(self, "seed", seed)
            object.__setattr__(self, "carry_ports", ())
        elif self.kind in ("continuation", "pipelined_continuation"):
            if self.seed is not None:
                raise ValueError(f"{self.kind} state_policy does not accept seed")
            ports = tuple(
                rule if isinstance(rule, PortCarryRule) else PortCarryRule.from_ir(rule)
                for rule in self.carry_ports
            )
            object.__setattr__(self, "carry_ports", ports)
            object.__setattr__(
                self,
                "rollback_supervisor",
                _normalize_rollback_supervisor(self.rollback_supervisor),
            )
            if self.kind == "continuation":
                if self.sequential_prefix_until_stage_id is not None:
                    raise ValueError(
                        "continuation state_policy cannot declare sequential_prefix_until_stage_id"
                    )
            else:
                if self.sequential_prefix_until_stage_id is not None:
                    _require_non_empty_str(
                        self.sequential_prefix_until_stage_id,
                        "state_policy.sequential_prefix_until_stage_id",
                    )
        else:
            raise ValueError(
                "state_policy.kind must be 'independent', 'continuation', or 'pipelined_continuation'"
            )

    @classmethod
    def independent(
        cls,
        *,
        seed: SweepInitialStateSeed | Mapping[str, object] | None = None,
    ) -> "SweepStatePolicy":
        resolved_seed = (
            SweepInitialStateSeed.authored_initial_state()
            if seed is None
            else (seed if isinstance(seed, SweepInitialStateSeed) else SweepInitialStateSeed.from_ir(seed))
        )
        return cls(kind="independent", seed=resolved_seed)

    @classmethod
    def continuation(
        cls,
        *,
        carry_ports: Sequence[PortCarryRule | Mapping[str, object]] = (),
        rollback_supervisor: object | None = None,
    ) -> "SweepStatePolicy":
        return cls(
            kind="continuation",
            carry_ports=tuple(carry_ports),  # type: ignore[arg-type]
            rollback_supervisor=rollback_supervisor,  # type: ignore[arg-type]
        )

    @classmethod
    def pipelined_continuation(
        cls,
        *,
        sequential_prefix_until_stage_id: str | None = None,
        carry_ports: Sequence[PortCarryRule | Mapping[str, object]] = (),
        rollback_supervisor: object | None = None,
    ) -> "SweepStatePolicy":
        return cls(
            kind="pipelined_continuation",
            sequential_prefix_until_stage_id=sequential_prefix_until_stage_id,
            carry_ports=tuple(carry_ports),  # type: ignore[arg-type]
            rollback_supervisor=rollback_supervisor,  # type: ignore[arg-type]
        )

    @classmethod
    def coerce(cls, value: "str | SweepStatePolicy | Mapping[str, object]") -> "SweepStatePolicy":
        if isinstance(value, SweepStatePolicy):
            return value
        if isinstance(value, str):
            key = value.strip()
            if key == "independent":
                return cls.independent()
            if key == "continuation":
                return cls.continuation()
            if key == "pipelined_continuation":
                return cls.pipelined_continuation()
            raise ValueError(
                f"unsupported state_policy {value!r}; expected 'independent', "
                "'continuation', or 'pipelined_continuation'"
            )
        if isinstance(value, Mapping):
            return cls.from_ir(value)
        raise TypeError(
            "state_policy must be 'independent', 'continuation', 'pipelined_continuation', "
            f"or SweepStatePolicy, got {type(value).__name__}"
        )

    def to_ir(self) -> dict[str, object]:
        if self.kind == "independent":
            assert self.seed is not None
            return {
                "kind": "independent",
                "seed": self.seed.to_ir(),
            }
        if self.kind == "continuation":
            payload: dict[str, object] = {
                "kind": "continuation",
                "carry_ports": [rule.to_ir() for rule in self.carry_ports],
            }
            if self.rollback_supervisor is not None:
                payload["rollback_supervisor"] = copy.deepcopy(self.rollback_supervisor)
            return payload
        if not self.sequential_prefix_until_stage_id or not self.sequential_prefix_until_stage_id.strip():
            raise ValueError(
                "pipelined_continuation requires non-empty sequential_prefix_until_stage_id"
            )
        payload = {
            "kind": "pipelined_continuation",
            "carry_ports": [rule.to_ir() for rule in self.carry_ports],
            "sequential_prefix_until_stage_id": self.sequential_prefix_until_stage_id,
        }
        if self.rollback_supervisor is not None:
            payload["rollback_supervisor"] = copy.deepcopy(self.rollback_supervisor)
        return payload

    @classmethod
    def from_ir(cls, data: Mapping[str, object]) -> "SweepStatePolicy":
        if not isinstance(data, Mapping):
            raise ValueError("state_policy must be an object")
        kind = data.get("kind")
        if kind == "independent":
            _reject_unknown_keys(data, frozenset({"kind", "seed"}), "state_policy")
            raw_seed = data.get("seed")
            seed = (
                SweepInitialStateSeed.authored_initial_state()
                if raw_seed is None
                else SweepInitialStateSeed.from_ir(raw_seed)  # type: ignore[arg-type]
            )
            return cls.independent(seed=seed)
        if kind == "continuation":
            _reject_unknown_keys(
                data,
                frozenset({"kind", "carry_ports", "rollback_supervisor"}),
                "state_policy",
            )
            raw_ports = data.get("carry_ports", [])
            if not isinstance(raw_ports, Sequence) or isinstance(raw_ports, (str, bytes, bytearray)):
                raise ValueError("state_policy.carry_ports must be a list")
            return cls.continuation(
                carry_ports=[PortCarryRule.from_ir(item) for item in raw_ports],  # type: ignore[arg-type]
                rollback_supervisor=data.get("rollback_supervisor"),
            )
        if kind == "pipelined_continuation":
            _reject_unknown_keys(
                data,
                frozenset(
                    {
                        "kind",
                        "carry_ports",
                        "rollback_supervisor",
                        "sequential_prefix_until_stage_id",
                    }
                ),
                "state_policy",
            )
            raw_ports = data.get("carry_ports", [])
            if not isinstance(raw_ports, Sequence) or isinstance(raw_ports, (str, bytes, bytearray)):
                raise ValueError("state_policy.carry_ports must be a list")
            prefix_id = _require_non_empty_str(
                data.get("sequential_prefix_until_stage_id"),
                "state_policy.sequential_prefix_until_stage_id",
            )
            return cls.pipelined_continuation(
                sequential_prefix_until_stage_id=prefix_id,
                carry_ports=[PortCarryRule.from_ir(item) for item in raw_ports],  # type: ignore[arg-type]
                rollback_supervisor=data.get("rollback_supervisor"),
            )
        raise ValueError(f"unsupported state_policy.kind {kind!r}")


@dataclass(frozen=True, slots=True)
class AdaptiveBisectionPolicy:
    """Optional post-baseline adaptive midpoint refinement policy (spec §7.1)."""

    enabled: bool = False
    max_depth: int = 3
    max_additional_cases: int = 16
    min_step_si: float | None = None
    overlap_trigger_threshold: float = 0.75
    equilibrium_jump_trigger: float = 0.15
    soft_mode_frequency_hz: float | None = None
    holonomy_trigger: bool = True

    def __post_init__(self) -> None:
        if not isinstance(self.enabled, bool):
            raise TypeError("adaptive_bisection.enabled must be a bool")
        if not isinstance(self.holonomy_trigger, bool):
            raise TypeError("adaptive_bisection.holonomy_trigger must be a bool")
        max_depth = _require_int_in_range(self.max_depth, "adaptive_bisection.max_depth", 1, 8)
        max_additional = _require_int_in_range(
            self.max_additional_cases, "adaptive_bisection.max_additional_cases", 1, 512
        )
        min_step: float | None = None
        if self.min_step_si is not None:
            min_step = _require_finite_float(self.min_step_si, "adaptive_bisection.min_step_si")
            if min_step <= 0.0:
                raise ValueError(f"adaptive_bisection.min_step_si must be > 0.0, got {min_step}")
        elif self.enabled:
            raise ValueError(
                "adaptive_bisection.min_step_si is required when adaptive_bisection.enabled=True"
            )
        overlap_trigger = _require_finite_float(
            self.overlap_trigger_threshold, "adaptive_bisection.overlap_trigger_threshold"
        )
        if not (0.0 < overlap_trigger < 1.0):
            raise ValueError(
                f"adaptive_bisection.overlap_trigger_threshold must be in (0.0, 1.0), got {overlap_trigger}"
            )
        jump_trigger = _require_finite_float(
            self.equilibrium_jump_trigger, "adaptive_bisection.equilibrium_jump_trigger"
        )
        if not (0.0 < jump_trigger < 2.0):
            raise ValueError(
                f"adaptive_bisection.equilibrium_jump_trigger must be in (0.0, 2.0), got {jump_trigger}"
            )
        soft_freq: float | None = None
        if self.soft_mode_frequency_hz is not None:
            soft_freq = _require_finite_float(
                self.soft_mode_frequency_hz, "adaptive_bisection.soft_mode_frequency_hz"
            )
            if soft_freq <= 0.0:
                raise ValueError(
                    f"adaptive_bisection.soft_mode_frequency_hz must be > 0.0, got {soft_freq}"
                )
        object.__setattr__(self, "max_depth", max_depth)
        object.__setattr__(self, "max_additional_cases", max_additional)
        object.__setattr__(self, "min_step_si", min_step)
        object.__setattr__(self, "overlap_trigger_threshold", overlap_trigger)
        object.__setattr__(self, "equilibrium_jump_trigger", jump_trigger)
        object.__setattr__(self, "soft_mode_frequency_hz", soft_freq)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "enabled": self.enabled,
            "max_depth": self.max_depth,
            "max_additional_cases": self.max_additional_cases,
            "overlap_trigger_threshold": self.overlap_trigger_threshold,
            "equilibrium_jump_trigger": self.equilibrium_jump_trigger,
            "holonomy_trigger": self.holonomy_trigger,
        }
        if self.min_step_si is not None:
            payload["min_step_si"] = self.min_step_si
        if self.soft_mode_frequency_hz is not None:
            payload["soft_mode_frequency_hz"] = self.soft_mode_frequency_hz
        return payload

    @classmethod
    def from_ir(cls, data: Mapping[str, object]) -> "AdaptiveBisectionPolicy":
        if not isinstance(data, Mapping):
            raise ValueError("adaptive_bisection must be an object")
        _reject_unknown_keys(
            data,
            frozenset(
                {
                    "enabled",
                    "max_depth",
                    "max_additional_cases",
                    "min_step_si",
                    "overlap_trigger_threshold",
                    "equilibrium_jump_trigger",
                    "soft_mode_frequency_hz",
                    "holonomy_trigger",
                }
            ),
            "adaptive_bisection",
        )
        return cls(
            enabled=data.get("enabled", False),  # type: ignore[arg-type]
            max_depth=data.get("max_depth", 3),  # type: ignore[arg-type]
            max_additional_cases=data.get("max_additional_cases", 16),  # type: ignore[arg-type]
            min_step_si=data.get("min_step_si"),  # type: ignore[arg-type]
            overlap_trigger_threshold=data.get("overlap_trigger_threshold", 0.75),  # type: ignore[arg-type]
            equilibrium_jump_trigger=data.get("equilibrium_jump_trigger", 0.15),  # type: ignore[arg-type]
            soft_mode_frequency_hz=data.get("soft_mode_frequency_hz"),  # type: ignore[arg-type]
            holonomy_trigger=data.get("holonomy_trigger", True),  # type: ignore[arg-type]
        )


def _reject_secret_text(value: str, context: str) -> None:
    lowered = value.lower()
    if any(token in lowered for token in _SECRET_TOKENS):
        raise ValueError(f"{context} must not contain secrets or credentials")


@dataclass(frozen=True, slots=True)
class SweepComputeRouting:
    """Non-secret compute target routing policy for sweep stages (``SweepComputeRoutingSpec``)."""

    default: str = "local"
    stage_kind_routes: Mapping[str, str] | None = None
    max_workers: int | None = None

    def __post_init__(self) -> None:
        default = _require_non_empty_str(self.default, "compute_routing.default")
        _reject_secret_text(default, "compute_routing.default")
        normalized_routes: dict[str, str] = {}
        if self.stage_kind_routes is not None:
            if not isinstance(self.stage_kind_routes, Mapping):
                raise TypeError("compute_routing.stage_kind_routes must be a mapping")
            for stage_kind, route in sorted(self.stage_kind_routes.items()):
                k = _require_non_empty_str(stage_kind, "compute_routing.stage_kind_routes key")
                v = _require_non_empty_str(route, f"compute_routing.stage_kind_routes[{k!r}]")
                _reject_secret_text(k, "compute_routing.stage_kind_routes key")
                _reject_secret_text(v, f"compute_routing.stage_kind_routes[{k!r}]")
                normalized_routes[k] = v
        workers: int | None = None
        if self.max_workers is not None:
            workers = _require_int_in_range(
                self.max_workers, "compute_routing.max_workers", 1, 32
            )
        object.__setattr__(self, "default", default)
        object.__setattr__(self, "stage_kind_routes", normalized_routes)
        object.__setattr__(self, "max_workers", workers)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {"default": self.default}
        if self.stage_kind_routes:
            payload["stage_kind_routes"] = dict(sorted(self.stage_kind_routes.items()))
        if self.max_workers is not None:
            payload["max_workers"] = self.max_workers
        return payload

    @classmethod
    def from_ir(cls, data: Mapping[str, object]) -> "SweepComputeRouting":
        if not isinstance(data, Mapping):
            raise ValueError("compute_routing must be an object")
        _reject_unknown_keys(
            data,
            frozenset({"default", "stage_kind_routes", "max_workers"}),
            "compute_routing",
        )
        return cls(
            default=str(data.get("default", "local")),
            stage_kind_routes=data.get("stage_kind_routes"),  # type: ignore[arg-type]
            max_workers=data.get("max_workers"),  # type: ignore[arg-type]
        )


@dataclass(frozen=True, slots=True)
class ParametricModeTracking:
    """Parametric parallel-transport mode tracking configuration (Note 0835 §4).

    Uses the squared normalized overlap metric with canonical default
    ``overlap_floor = 0.55`` (distinct from legacy standalone k-only
    ``ModeTracking.overlap_floor = 0.50``).
    """

    method: str = "overlap_hungarian"
    track_axes: Sequence[str] = ("k",)
    overlap_floor: float = 0.55
    switching_threshold: float = 0.35
    antiparallel_eps: float = 1e-6
    frequency_window_hz: float | None = None
    max_branch_gap: int = 1
    plaquette_holonomy_check: bool = True

    def __post_init__(self) -> None:
        if self.method not in SUPPORTED_TRACKING_METHODS:
            supported = ", ".join(sorted(SUPPORTED_TRACKING_METHODS))
            raise ValueError(f"mode_tracking.method must be one of: {supported}")
        if isinstance(self.track_axes, (str, bytes, bytearray)):
            raise ValueError("mode_tracking.track_axes must be a sequence of axis names")
        try:
            axes = tuple(self.track_axes)
        except TypeError as exc:
            raise ValueError("mode_tracking.track_axes must be a sequence of axis names") from exc
        if not axes:
            raise ValueError("mode_tracking.track_axes must not be empty")
        seen: set[str] = set()
        for idx, axis in enumerate(axes):
            if not isinstance(axis, str) or not axis.strip():
                raise ValueError(f"mode_tracking.track_axes[{idx}] must not be empty")
            if axis != axis.strip():
                raise ValueError(
                    f"mode_tracking.track_axes[{idx}] ({axis!r}) must not contain leading or trailing whitespace"
                )
            if axis in seen:
                raise ValueError(f"mode_tracking.track_axes contains duplicate axis {axis!r}")
            seen.add(axis)
        overlap_floor = _require_finite_float(self.overlap_floor, "mode_tracking.overlap_floor")
        if not (0.0 <= overlap_floor <= 1.0):
            raise ValueError(
                f"mode_tracking.overlap_floor must be in [0.0, 1.0], got {overlap_floor}"
            )
        switching_threshold = _require_finite_float(
            self.switching_threshold, "mode_tracking.switching_threshold"
        )
        if not (0.0 < switching_threshold <= 2.0):
            raise ValueError(
                f"mode_tracking.switching_threshold must be in (0.0, 2.0], got {switching_threshold}"
            )
        antiparallel_eps = _require_finite_float(
            self.antiparallel_eps, "mode_tracking.antiparallel_eps"
        )
        if not (0.0 < antiparallel_eps <= 1.0e-2):
            raise ValueError(
                f"mode_tracking.antiparallel_eps must be in (0.0, 1e-2], got {antiparallel_eps}"
            )
        freq_win: float | None = None
        if self.frequency_window_hz is not None:
            freq_win = _require_finite_float(
                self.frequency_window_hz, "mode_tracking.frequency_window_hz"
            )
            if freq_win <= 0.0:
                raise ValueError(
                    f"mode_tracking.frequency_window_hz must be > 0.0, got {freq_win}"
                )
        max_branch_gap = _require_int_in_range(
            self.max_branch_gap, "mode_tracking.max_branch_gap", 0, _U32_MAX
        )
        if not isinstance(self.plaquette_holonomy_check, bool):
            raise TypeError("mode_tracking.plaquette_holonomy_check must be a bool")

        object.__setattr__(self, "track_axes", axes)
        object.__setattr__(self, "overlap_floor", overlap_floor)
        object.__setattr__(self, "switching_threshold", switching_threshold)
        object.__setattr__(self, "antiparallel_eps", antiparallel_eps)
        object.__setattr__(self, "frequency_window_hz", freq_win)
        object.__setattr__(self, "max_branch_gap", max_branch_gap)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "method": self.method,
            "track_axes": list(self.track_axes),
            "overlap_floor": self.overlap_floor,
            "switching_threshold": self.switching_threshold,
            "antiparallel_eps": self.antiparallel_eps,
            "max_branch_gap": self.max_branch_gap,
            "plaquette_holonomy_check": self.plaquette_holonomy_check,
        }
        if self.frequency_window_hz is not None:
            payload["frequency_window_hz"] = self.frequency_window_hz
        return payload

    @classmethod
    def from_ir(cls, data: Mapping[str, object]) -> "ParametricModeTracking":
        if not isinstance(data, Mapping):
            raise ValueError("mode_tracking must be an object")
        _reject_unknown_keys(
            data,
            frozenset(
                {
                    "method",
                    "track_axes",
                    "overlap_floor",
                    "switching_threshold",
                    "antiparallel_eps",
                    "frequency_window_hz",
                    "max_branch_gap",
                    "plaquette_holonomy_check",
                }
            ),
            "mode_tracking",
        )
        return cls(
            method=str(data.get("method", "overlap_hungarian")),
            track_axes=data.get("track_axes", ("k",)),  # type: ignore[arg-type]
            overlap_floor=data.get("overlap_floor", 0.55),  # type: ignore[arg-type]
            switching_threshold=data.get("switching_threshold", 0.35),  # type: ignore[arg-type]
            antiparallel_eps=data.get("antiparallel_eps", 1e-6),  # type: ignore[arg-type]
            frequency_window_hz=data.get("frequency_window_hz"),  # type: ignore[arg-type]
            max_branch_gap=data.get("max_branch_gap", 1),  # type: ignore[arg-type]
            plaquette_holonomy_check=data.get("plaquette_holonomy_check", True),  # type: ignore[arg-type]
        )


def is_parametric_mode_tracking_ir(data: Mapping[str, object]) -> bool:
    """Distinguish ``ParametricModeTrackingIR`` dicts from legacy k-only ``ModeTrackingIR``."""
    return any(
        key in data
        for key in (
            "track_axes",
            "switching_threshold",
            "antiparallel_eps",
            "plaquette_holonomy_check",
        )
    )


# ---------------------------------------------------------------------------
# SweepLoopSpec (mirrors Rust SweepLoopNode)
# ---------------------------------------------------------------------------

_INPUT_CONFIG_STAGE_KINDS = frozenset(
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
    }
)
_STATELESS_SPECTRAL_CONSUMERS = frozenset({"eigenmodes", "frequency_response"})


def infer_pipelined_continuation_split(
    children: Sequence[Mapping[str, object]],
) -> tuple[str, tuple[PortCarryRule, ...]]:
    """Infer ``sequential_prefix_until_stage_id`` and default carry port for ``pipelined_continuation``.

    Returns the last non-input-configuration stage preceding a non-empty trailing
    suffix of stateless spectral consumer stages (``eigenmodes`` or ``frequency_response``),
    along with the canonical state handoff rule ``prefix_end::final_state -> prefix_start::initial_state``.
    """
    executable: list[tuple[str, str]] = []
    for child in children:
        if not isinstance(child, Mapping) or child.get("enabled", True) is False:
            continue
        node_kind = child.get("node_kind")
        if node_kind == "sweep":
            raise ValueError(
                "pipelined_continuation requires direct child stages without nested sweep containers"
            )
        if node_kind == "primitive":
            stage_kind = str(child.get("stage_kind") or "")
            if stage_kind not in _INPUT_CONFIG_STAGE_KINDS:
                stage_id = str(child.get("id") or "")
                executable.append((stage_id, stage_kind))
    if len(executable) < 2:
        raise ValueError(
            "pipelined_continuation requires at least one pre-spectral stage followed by a "
            "stateless spectral consumer stage (eigenmodes or frequency_response)"
        )
    # Find start of trailing stateless spectral suffix
    spectral_start = len(executable)
    while spectral_start > 0 and executable[spectral_start - 1][1] in _STATELESS_SPECTRAL_CONSUMERS:
        spectral_start -= 1
    if spectral_start == len(executable):
        raise ValueError(
            "pipelined_continuation requires at least one downstream stateless spectral consumer "
            "(eigenmodes or frequency_response)"
        )
    if spectral_start == 0:
        raise ValueError(
            "pipelined_continuation requires at least one sequential prefix stage before "
            "downstream spectral consumers"
        )
    prefix_start_id = executable[0][0]
    prefix_end_id = executable[spectral_start - 1][0]
    default_port = PortCarryRule(
        from_stage_id=prefix_end_id,
        from_port="final_state",
        to_stage_id=prefix_start_id,
        to_port="initial_state",
    )
    return prefix_end_id, (default_port,)


def _validate_sweep_axis_combination(
    sweep_id: str,
    axes: Sequence[SweepAxis],
    combinator: str,
) -> int:
    if not axes:
        raise ValueError(f"sweep {sweep_id!r} must declare at least one axis")
    if combinator not in _SUPPORTED_COMBINATORS:
        raise ValueError(f"sweep {sweep_id!r} combinator must be 'product' or 'zip', got {combinator!r}")
    seen_names: set[str] = set()
    for axis in axes:
        if not isinstance(axis, SweepAxis):
            raise TypeError(f"sweep {sweep_id!r} axes must contain SweepAxis instances")
        if axis.name in seen_names:
            raise ValueError(f"sweep {sweep_id!r} declares duplicate axis name {axis.name!r}")
        seen_names.add(axis.name)
    if combinator == "zip":
        expected = len(axes[0].values_si)
        for axis in axes[1:]:
            if len(axis.values_si) != expected:
                raise ValueError(
                    f"sweep {sweep_id!r} zip combinator requires equal axis lengths: "
                    f"expected {expected}, axis {axis.name!r} has {len(axis.values_si)}"
                )
        total = expected
    else:
        total = 1
        for axis in axes:
            total *= len(axis.values_si)
    if total > MAX_SWEEP_TOTAL_CASES:
        raise ValueError(
            f"sweep {sweep_id!r} expands to {total} cases, exceeding cap of {MAX_SWEEP_TOTAL_CASES}"
        )
    return total


@dataclass(frozen=True, slots=True)
class SweepLoopSpec:
    """Validated ``StudyPipelineNode::Sweep(SweepLoopNode)`` container specification."""

    id: str
    label: str
    axes: tuple[SweepAxis, ...]
    combinator: str = "product"
    state_policy: SweepStatePolicy = field(default_factory=SweepStatePolicy)
    field_retention: FieldRetention = field(default_factory=FieldRetention)
    adaptive_bisection: AdaptiveBisectionPolicy | None = None
    compute_routing: SweepComputeRouting | None = None
    invalidation_scope: str | None = None
    enabled: bool = True
    notes: str | None = None
    source: str | None = "script_imported"
    children: tuple[dict[str, object], ...] = ()

    def __post_init__(self) -> None:
        if not isinstance(self.id, str) or not _SWEEP_ID_RE.match(self.id):
            raise ValueError(
                f"sweep id {self.id!r} must be non-empty and match [a-zA-Z0-9_-]+"
            )
        _require_non_empty_str(self.label, f"sweep {self.id!r} label")
        if not isinstance(self.enabled, bool):
            raise TypeError(f"sweep {self.id!r} enabled must be a bool")
        if self.notes is not None and not isinstance(self.notes, str):
            raise TypeError(f"sweep {self.id!r} notes must be a string or None")
        if self.source is not None and self.source not in _SUPPORTED_NODE_SOURCES:
            raise ValueError(
                f"sweep {self.id!r} source must be one of {sorted(_SUPPORTED_NODE_SOURCES)!r}"
            )
        if (
            self.invalidation_scope is not None
            and self.invalidation_scope not in _SUPPORTED_INVALIDATION_SCOPES
        ):
            raise ValueError(
                f"sweep {self.id!r} invalidation_scope must be one of "
                f"{sorted(_SUPPORTED_INVALIDATION_SCOPES)!r}"
            )
        axes = tuple(self.axes)
        local_cases = _validate_sweep_axis_combination(self.id, axes, self.combinator)

        policy = SweepStatePolicy.coerce(self.state_policy)
        retention = (
            self.field_retention
            if isinstance(self.field_retention, FieldRetention)
            else FieldRetention.from_ir(self.field_retention)  # type: ignore[arg-type]
        )
        bisection = (
            None
            if self.adaptive_bisection is None
            else (
                self.adaptive_bisection
                if isinstance(self.adaptive_bisection, AdaptiveBisectionPolicy)
                else AdaptiveBisectionPolicy.from_ir(self.adaptive_bisection)  # type: ignore[arg-type]
            )
        )
        routing = (
            None
            if self.compute_routing is None
            else (
                self.compute_routing
                if isinstance(self.compute_routing, SweepComputeRouting)
                else SweepComputeRouting.from_ir(self.compute_routing)  # type: ignore[arg-type]
            )
        )
        children = tuple(copy.deepcopy(dict(child)) for child in self.children)
        if not children:
            raise ValueError(f"sweep {self.id!r} must contain at least one child node")

        nested_sweeps: list[dict[str, object]] = []
        direct_exec: list[dict[str, object]] = []
        direct_node_ids: set[str] = {self.id}

        def _collect_direct_children(items: Sequence[Mapping[str, object]]) -> None:
            for child in items:
                child_id = child.get("id")
                if isinstance(child_id, str) and child_id:
                    if child_id in direct_node_ids:
                        raise ValueError(
                            f"sweep {self.id!r} contains duplicate identifier {child_id!r}"
                        )
                    direct_node_ids.add(child_id)
                if child.get("enabled", True) is False:
                    continue
                node_kind = child.get("node_kind")
                if node_kind == "sweep":
                    nested_sweeps.append(dict(child))
                elif node_kind == "group":
                    group_children = child.get("children")
                    if isinstance(group_children, Sequence) and not isinstance(
                        group_children, (str, bytes, bytearray)
                    ):
                        _collect_direct_children(
                            [c for c in group_children if isinstance(c, Mapping)]
                        )
                elif node_kind == "primitive":
                    if str(child.get("stage_kind") or "") not in _INPUT_CONFIG_STAGE_KINDS:
                        direct_exec.append(dict(child))

        _collect_direct_children(children)
        if len(nested_sweeps) > 1:
            raise ValueError(
                f"sweep {self.id!r} contains {len(nested_sweeps)} enabled sibling nested sweeps; "
                "at most 1 nested sweep per level is supported"
            )
        if nested_sweeps and direct_exec:
            raise ValueError(
                f"sweep {self.id!r} cannot mix direct executable stages with a nested sweep child"
            )
        if policy.kind == "continuation":
            if nested_sweeps and policy.carry_ports:
                raise ValueError(
                    f"sweep {self.id!r} continuation loop wrapping a nested sweep cannot declare "
                    "explicit carry_ports; declare carry_ports on the inner loop owning direct stages"
                )
            direct_stage_ids = {str(stage.get("id") or "") for stage in direct_exec}
            for rule in policy.carry_ports:
                if (
                    rule.from_stage_id not in direct_stage_ids
                    or rule.to_stage_id not in direct_stage_ids
                ):
                    raise ValueError(
                        f"sweep {self.id!r} carry_port "
                        f"'{rule.from_stage_id}::{rule.from_port} -> "
                        f"{rule.to_stage_id}::{rule.to_port}' references unknown direct child stage"
                    )
        if policy.kind == "pipelined_continuation":
            if nested_sweeps:
                raise ValueError(
                    f"sweep {self.id!r} pipelined_continuation requires direct child stages "
                    "without nested sweep containers"
                )
            prefix_id = policy.sequential_prefix_until_stage_id
            if not prefix_id or not prefix_id.strip():
                raise ValueError(
                    f"sweep {self.id!r} pipelined_continuation requires non-empty "
                    "sequential_prefix_until_stage_id"
                )
            exec_ids = [str(stage.get("id") or "") for stage in direct_exec]
            if prefix_id not in exec_ids:
                raise ValueError(
                    f"sweep {self.id!r} sequential_prefix_until_stage_id {prefix_id!r} "
                    "does not match any enabled executable child stage"
                )
            prefix_idx = exec_ids.index(prefix_id)
            downstream = direct_exec[prefix_idx + 1 :]
            if not downstream:
                raise ValueError(
                    f"sweep {self.id!r} pipelined_continuation requires at least one downstream "
                    "stateless spectral consumer stage"
                )
            for consumer in downstream:
                if str(consumer.get("stage_kind") or "") not in _STATELESS_SPECTRAL_CONSUMERS:
                    raise ValueError(
                        f"sweep {self.id!r} pipelined_continuation downstream stage "
                        f"{consumer.get('id')!r} is not a stateless spectral consumer "
                        "(eigenmodes or frequency_response)"
                    )
            prefix_stage_ids = set(exec_ids[: prefix_idx + 1])
            for rule in policy.carry_ports:
                if (
                    rule.from_stage_id not in prefix_stage_ids
                    or rule.to_stage_id not in prefix_stage_ids
                ):
                    raise ValueError(
                        f"sweep {self.id!r} pipelined_continuation carry_port "
                        f"'{rule.from_stage_id} -> {rule.to_stage_id}' must remain strictly "
                        f"within the sequential prefix up to {prefix_id!r}"
                    )
        if nested_sweeps:
            inner = SweepLoopSpec.from_ir(nested_sweeps[0])
            depth = 1 + inner._nesting_depth()
            if depth > MAX_SWEEP_NESTING_DEPTH:
                raise ValueError(
                    f"sweep {self.id!r} nesting depth {depth} exceeds maximum allowed "
                    f"{MAX_SWEEP_NESTING_DEPTH}"
                )
            own_axis_names = {axis.name for axis in axes}
            dup_axes = sorted(own_axis_names & inner._all_axis_names())
            if dup_axes:
                raise ValueError(
                    f"sweep {self.id!r} declares duplicate axis name(s) across nested levels: "
                    f"{', '.join(dup_axes)}"
                )
            dup_ids = sorted((direct_node_ids - {inner.id}) & inner._all_node_ids())
            if dup_ids:
                raise ValueError(
                    f"sweep {self.id!r} contains duplicate node id(s) across nested levels: "
                    f"{', '.join(dup_ids)}"
                )
            total = local_cases * inner.total_case_count()
            if total > MAX_SWEEP_TOTAL_CASES:
                raise ValueError(
                    f"sweep {self.id!r} expands to {total} cases, exceeding cap of {MAX_SWEEP_TOTAL_CASES}"
                )

        object.__setattr__(self, "axes", axes)
        object.__setattr__(self, "state_policy", policy)
        object.__setattr__(self, "field_retention", retention)
        object.__setattr__(self, "adaptive_bisection", bisection)
        object.__setattr__(self, "compute_routing", routing)
        object.__setattr__(self, "children", children)

    def _enabled_nested_sweep(self) -> "SweepLoopSpec | None":
        def _find(items: Sequence[Mapping[str, object]]) -> dict[str, object] | None:
            for child in items:
                if child.get("enabled", True) is False:
                    continue
                if child.get("node_kind") == "sweep":
                    return dict(child)
                if child.get("node_kind") == "group":
                    nested_items = child.get("children")
                    if isinstance(nested_items, Sequence) and not isinstance(
                        nested_items, (str, bytes, bytearray)
                    ):
                        found = _find([c for c in nested_items if isinstance(c, Mapping)])
                        if found is not None:
                            return found
            return None

        found = _find(self.children)
        return SweepLoopSpec.from_ir(found) if found is not None else None

    def _nesting_depth(self) -> int:
        inner = self._enabled_nested_sweep()
        return 1 if inner is None else 1 + inner._nesting_depth()

    def _all_axis_names(self) -> set[str]:
        names = {axis.name for axis in self.axes}
        inner = self._enabled_nested_sweep()
        if inner is not None:
            names |= inner._all_axis_names()
        return names

    def _all_node_ids(self) -> set[str]:
        ids: set[str] = {self.id}

        def _walk(items: Sequence[Mapping[str, object]]) -> None:
            for child in items:
                cid = child.get("id")
                if isinstance(cid, str) and cid:
                    ids.add(cid)
                sub = child.get("children")
                if isinstance(sub, Sequence) and not isinstance(sub, (str, bytes, bytearray)):
                    _walk([c for c in sub if isinstance(c, Mapping)])

        _walk(self.children)
        return ids

    def axis_case_count(self) -> int:
        return _validate_sweep_axis_combination(self.id, self.axes, self.combinator)

    def total_case_count(self) -> int:
        local = self.axis_case_count()
        inner = self._enabled_nested_sweep()
        if inner is None:
            return local
        return local * inner.total_case_count()

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "node_kind": "sweep",
            "id": self.id,
            "label": self.label,
            "enabled": self.enabled,
            "axes": [axis.to_ir() for axis in self.axes],
            "combinator": self.combinator,
            "state_policy": self.state_policy.to_ir(),
            "field_retention": self.field_retention.to_ir(),
            "children": [copy.deepcopy(child) for child in self.children],
        }
        if self.notes is not None:
            payload["notes"] = self.notes
        if self.source is not None:
            payload["source"] = self.source
        if self.invalidation_scope is not None:
            payload["invalidation_scope"] = self.invalidation_scope
        if self.adaptive_bisection is not None:
            payload["adaptive_bisection"] = self.adaptive_bisection.to_ir()
        if self.compute_routing is not None:
            payload["compute_routing"] = self.compute_routing.to_ir()
        return payload

    @classmethod
    def from_ir(cls, data: Mapping[str, object]) -> "SweepLoopSpec":
        if not isinstance(data, Mapping):
            raise ValueError("SweepLoopNode must be an object")
        if data.get("node_kind") != "sweep":
            raise ValueError(f"expected node_kind 'sweep', got {data.get('node_kind')!r}")
        raw_axes = data.get("axes")
        if not isinstance(raw_axes, Sequence) or isinstance(raw_axes, (str, bytes, bytearray)):
            raise ValueError("SweepLoopNode.axes must be a non-empty list")
        axes = tuple(SweepAxis.from_ir(item) for item in raw_axes)  # type: ignore[arg-type]
        raw_children = data.get("children")
        if not isinstance(raw_children, Sequence) or isinstance(raw_children, (str, bytes, bytearray)):
            raise ValueError("SweepLoopNode.children must be a non-empty list")
        return cls(
            id=_require_non_empty_str(data.get("id"), "SweepLoopNode.id"),
            label=_require_non_empty_str(data.get("label"), "SweepLoopNode.label"),
            enabled=data.get("enabled", True),  # type: ignore[arg-type]
            notes=data.get("notes"),  # type: ignore[arg-type]
            source=data.get("source"),  # type: ignore[arg-type]
            axes=axes,
            combinator=str(data.get("combinator", "product")),
            state_policy=SweepStatePolicy.from_ir(data.get("state_policy")),  # type: ignore[arg-type]
            invalidation_scope=data.get("invalidation_scope"),  # type: ignore[arg-type]
            field_retention=(
                FieldRetention.from_ir(data["field_retention"])  # type: ignore[arg-type]
                if data.get("field_retention") is not None
                else FieldRetention.all()
            ),
            adaptive_bisection=(
                AdaptiveBisectionPolicy.from_ir(data["adaptive_bisection"])  # type: ignore[arg-type]
                if data.get("adaptive_bisection") is not None
                else None
            ),
            compute_routing=(
                SweepComputeRouting.from_ir(data["compute_routing"])  # type: ignore[arg-type]
                if data.get("compute_routing") is not None
                else None
            ),
            children=tuple(copy.deepcopy(dict(c)) for c in raw_children),  # type: ignore[arg-type]
        )


__all__ = [
    "CANONICAL_SWEEP_SI_UNITS",
    "MAX_SWEEP_AXIS_SAMPLES",
    "MAX_SWEEP_NESTING_DEPTH",
    "MAX_SWEEP_TOTAL_CASES",
    "STUDY_PIPELINE_VERSION_V3",
    "AdaptiveBisectionPolicy",
    "ExplicitListGenerator",
    "FieldRetention",
    "LinspaceGenerator",
    "LogspaceGenerator",
    "ParametricModeTracking",
    "PortCarryRule",
    "SweepAxis",
    "SweepComputeRouting",
    "SweepGenerator",
    "SweepInitialStateSeed",
    "SweepLoopSpec",
    "SweepParamRef",
    "SweepScope",
    "SweepStatePolicy",
    "SymmetricLoopGenerator",
    "display_unit_is_tesla_like",
    "infer_pipelined_continuation_split",
    "is_parametric_mode_tracking_ir",
    "linspace",
    "logspace",
    "resolve_sweep_unit",
    "sweep_generator_from_ir",
    "symmetric_loop",
    "try_si_to_display_roundtrip",
]
