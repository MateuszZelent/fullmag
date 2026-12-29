from __future__ import annotations

from dataclasses import dataclass
import math
from numbers import Integral
from typing import Literal, Mapping, Sequence

from fullmag._validation import (
    SamplingPeriod,
    auto_sinc_sampling_policy_ir,
    normalize_sampling_period,
    require_non_empty,
    require_positive,
)

_SUPPORTED_RESPONSE_OBSERVABLES = {
    "m_complex",
    "u_complex",
    "strain_complex",
    "stress_complex",
    "susceptibility_tensor",
    "absorbed_power_density",
    "response_amplitude",
    "response_phase",
}

_KNOWN_SCALARS = {
    "E_ex",
    "E_demag",
    "E_ext",
    "E_drive",
    "E_ani",
    "E_dmi",
    "E_rotated_dmi",
    "E_total",
    "time",
    "step",
    "solver_dt",
    "mx",
    "my",
    "mz",
    "max_h_eff",
    "max_dm_dt",
    "max_h_demag",
    # Per-object scalar aliases
    "e_ex",
    "e_demag",
    "e_ext",
    "e_ani",
    "e_dmi",
    "e_rotated_dmi",
    "e_total",
    # Magnetoelastic / mechanical / piezoelectric scalars
    "E_el",
    "E_mel",
    "E_kin_el",
    "E_elec",
    "H_piezo",
    "e_el",
    "e_mel",
    "e_kin_el",
    "e_elec",
    "h_piezo",
    "gauss_residual_norm",
    # MTJ / spin-diode / vortex canonical observables (docs/physics/1040)
    "mtj_resistance",
    "mtj_conductance",
    "mtj_voltage",
    "mtj_current",
    "mtj_tmr",
    "mtj_joule_power",
    "mtj_breakdown_ratio",
    "spin_diode_rectified_voltage",
    "spin_diode_in_phase",
    "spin_diode_quadrature",
    "spin_diode_sensitivity",
    "vortex_core_state",
    "vortex_core_local_energy",
}

_U32_MAX = 0xFFFF_FFFF


def _normalize_nonnegative_indices(
    values: Sequence[int],
    name: str,
) -> tuple[int, ...]:
    if isinstance(values, (str, bytes, bytearray)):
        raise ValueError(f"{name} must contain integers only")
    try:
        raw_values = tuple(values)
    except TypeError as exc:
        raise ValueError(f"{name} must contain integers only") from exc
    if any(isinstance(value, bool) or not isinstance(value, Integral) for value in raw_values):
        raise ValueError(f"{name} must contain integers in the u32 range")
    normalized = tuple(int(value) for value in raw_values)
    if any(value < 0 for value in normalized):
        raise ValueError(f"{name} must be >= 0")
    if any(value > _U32_MAX for value in normalized):
        raise ValueError(f"{name} must contain integers in the u32 range")
    return normalized


@dataclass(frozen=True, slots=True)
class SaveField:
    field: str
    every: SamplingPeriod

    def __post_init__(self) -> None:
        object.__setattr__(self, "field", require_non_empty(self.field, "field"))
        if self.field not in _KNOWN_FIELDS:
            raise ValueError(f"unsupported field quantity '{self.field}'")
        object.__setattr__(self, "every", normalize_sampling_period(self.every, "every"))

    def to_ir(self) -> dict[str, object]:
        if self.every == "auto":
            return {
                "kind": "field_auto",
                "name": self.field,
                "sample_period_policy": auto_sinc_sampling_policy_ir(),
            }
        return {"kind": "field", "name": self.field, "every_seconds": self.every}


@dataclass(frozen=True, slots=True)
class SaveScalar:
    scalar: str
    every: SamplingPeriod

    def __post_init__(self) -> None:
        scalar = require_non_empty(self.scalar, "scalar")
        # Canonical quantity identifiers are case-sensitive in ProblemIR, but
        # the public scalar API historically accepted lower-case aliases.
        # Normalize the new component at the boundary so every transport
        # layer receives the same `E_rotated_dmi` key.
        if scalar == "e_rotated_dmi":
            scalar = "E_rotated_dmi"
        object.__setattr__(self, "scalar", scalar)
        if scalar not in _KNOWN_SCALARS:
            raise ValueError(f"unsupported scalar quantity '{scalar}'")
        object.__setattr__(self, "every", normalize_sampling_period(self.every, "every"))

    def to_ir(self) -> dict[str, object]:
        if self.every == "auto":
            return {
                "kind": "scalar_auto",
                "name": self.scalar,
                "sample_period_policy": auto_sinc_sampling_policy_ir(),
            }
        return {"kind": "scalar", "name": self.scalar, "every_seconds": self.every}


_FINITE_STRAIN_FIELDS = {"gl_strain", "pk1_stress", "pk2_stress"}

_KNOWN_FIELDS = {
    *_FINITE_STRAIN_FIELDS,
    "m",
    "H_ex", "H_demag", "H_ext", "H_drive", "B_drive", "H_ant", "H_eff",
    "H_ani", "H_dmi", "H_rotated_dmi", "H_mel", "H_ani_cubic", "H_dmi_bulk",
    "H_oe", "H_therm",
    "demag_phi",
    "V_electric", "J_charge", "spin_potential", "spin_current_tensor",
    # Second wave (QB-17)
    "dm_dt", "torque_stt", "torque_sot",
    "eden_ex", "eden_demag", "eden_ext", "eden_drive", "eden_ani", "eden_dmi", "eden_total",
    # Magnetoelastic / phonon / piezoelectric fields
    "u", "u_dot", "eps", "sigma", "eden_el", "eden_mel", "eden_kin_el",
    "omega_rot", "sigma_rot", "pressure", "omega_lat_dot", "sigma_edh",
    "phi_e", "e_field", "d_field",
}
_COMPONENTS = {"x", "y", "z"}

# Short aliases: "mz" → ("m", "z"), "mx" → ("m", "x"), etc.
_SHORT_ALIASES: dict[str, tuple[str, str]] = {}
for _f in ("m",):
    for _c in _COMPONENTS:
        _SHORT_ALIASES[f"{_f}{_c}"] = (_f, _c)


def parse_snapshot_quantity(raw: str) -> tuple[str, str]:
    """Parse a snapshot quantity string into (field, component).

    Accepted formats:
        "mz"         → ("m", "z")       — short alias
        "m"          → ("m", "3D")      — full vector
        "H_demag_x"  → ("H_demag", "x") — underscore-separated component
        "H_eff"      → ("H_eff", "3D")  — full vector
    """
    # 1. Short aliases
    if raw in _SHORT_ALIASES:
        return _SHORT_ALIASES[raw]

    # 2. Known field + _component  (e.g. "H_demag_x")
    for suffix in _COMPONENTS:
        if raw.endswith(f"_{suffix}"):
            candidate = raw[: -(len(suffix) + 1)]
            if candidate in _KNOWN_FIELDS:
                return (candidate, suffix)

    # 3. Exact known field → full 3D vector
    if raw in _KNOWN_FIELDS:
        return (raw, "3D")

    raise ValueError(f"unsupported snapshot quantity '{raw}'")


@dataclass(frozen=True, slots=True)
class Snapshot:
    """A periodic field-component snapshot request.

    Parameters
    ----------
    field : str
        Base field name (e.g. ``"m"``, ``"H_demag"``).
    component : str
        ``"x"``, ``"y"``, ``"z"``, or ``"3D"`` for the full vector.
    every : float
        Save interval in seconds.
    layer : str | None
        Layer/region name.  ``None`` means all layers.
    """
    field: str
    component: str
    every: float
    layer: str | None = None

    def __post_init__(self) -> None:
        object.__setattr__(self, "field", require_non_empty(self.field, "field"))
        if self.field not in _KNOWN_FIELDS:
            raise ValueError(f"unsupported snapshot field '{self.field}'")
        require_positive(self.every, "every")
        if self.field in _FINITE_STRAIN_FIELDS and (self.component != "3D" or self.layer is not None):
            raise ValueError(f"{self.field} requires a full tensor snapshot (3D, all layers)")
        if self.component not in ("x", "y", "z", "3D"):
            raise ValueError(
                f"snapshot component must be 'x', 'y', 'z', or '3D', got '{self.component}'"
            )

    def to_ir(self) -> dict[str, object]:
        d: dict[str, object] = {
            "kind": "snapshot",
            "field": self.field,
            "component": self.component,
            "every_seconds": self.every,
        }
        if self.layer is not None:
            d["layer"] = self.layer
        return d


@dataclass(frozen=True, slots=True)
class SaveResponse:
    observable: str

    def __post_init__(self) -> None:
        object.__setattr__(self, "observable", require_non_empty(self.observable, "observable"))
        if self.observable not in _SUPPORTED_RESPONSE_OBSERVABLES:
            supported = ", ".join(sorted(_SUPPORTED_RESPONSE_OBSERVABLES))
            raise ValueError(f"observable must be one of: {supported}")

    def to_ir(self) -> dict[str, object]:
        return {"kind": "frequency_response_output", "observable": self.observable}


_SUPPORTED_FOURIER_COMPONENTS = ("x", "y", "z")
_SUPPORTED_FOURIER_WEIGHTINGS = {"fem_volume"}
_SUPPORTED_FOURIER_OBSERVABLES = {"delta_m", "delta_M"}
_SUPPORTED_FOURIER_NORMALIZATIONS = {"v1_fem_volume", "v2_volume_weighted_mean"}
_SUPPORTED_FOURIER_WINDOWS = {"uniform", "hann", "tukey"}


def _normalize_finite_vec3_output(
    value: Sequence[float],
    name: str,
) -> tuple[float, float, float]:
    if isinstance(value, (str, bytes, bytearray)):
        raise ValueError(f"{name} must contain exactly three finite numbers")
    try:
        items = tuple(value)
    except TypeError as exc:
        raise ValueError(f"{name} must contain exactly three finite numbers") from exc
    if len(items) != 3:
        raise ValueError(f"{name} must contain exactly three finite numbers")
    result: list[float] = []
    for item in items:
        if isinstance(item, bool):
            raise ValueError(f"{name} must contain finite numeric components")
        numeric = float(item)
        if not math.isfinite(numeric):
            raise ValueError(f"{name} must contain finite numeric components")
        result.append(numeric)
    return (result[0], result[1], result[2])


@dataclass(frozen=True, slots=True)
class FourierProjection:
    """FEM-volume-weighted Fourier dispersion projection I(k, f_n).

    Requests streaming evaluation of
    ``F_n(k) = integral_{Omega_m} delta_m_n(r) exp(-i k.r) dV`` and
    ``I(k, f_n) = ||F_n(k)||^2`` during finite-sample eigenmode runs so full 3D
    mode fields do not need to be persisted to disk or retained in RAM.
    """

    k_grid_kind: str
    direction: tuple[float, float, float] | None = None
    k_min_rad_per_m: float | None = None
    k_max_rad_per_m: float | None = None
    count: int | None = None
    k_vectors_rad_per_m: tuple[tuple[float, float, float], ...] = ()
    components: tuple[str, ...] = ("x", "y", "z")
    weighting: str = "fem_volume"
    include_complex_amplitudes: bool = False
    origin_rad_per_m: tuple[float, float, float] | None = None
    e1: tuple[float, float, float] | None = None
    e2: tuple[float, float, float] | None = None
    k1_min_rad_per_m: float | None = None
    k1_max_rad_per_m: float | None = None
    n1: int | None = None
    k2_min_rad_per_m: float | None = None
    k2_max_rad_per_m: float | None = None
    n2: int | None = None
    observable: str | None = None
    normalization: str | None = None
    window: str | None = None
    region_id: str | None = None
    phase_origin_m: tuple[float, float, float] | None = None

    @classmethod
    def line(
        cls,
        *,
        direction: Sequence[float] = (1.0, 0.0, 0.0),
        k_min: float,
        k_max: float,
        count: int,
        components: Sequence[str] = ("x", "y", "z"),
        weighting: str = "fem_volume",
        include_complex_amplitudes: bool = False,
        observable: str | None = None,
        normalization: str | None = None,
        window: str | None = None,
        region_id: str | None = None,
        phase_origin_m: Sequence[float] | None = None,
    ) -> "FourierProjection":
        """Build a uniform 1D k-grid along ``direction`` (rad/m)."""
        return cls(
            k_grid_kind="line",
            direction=tuple(direction),  # type: ignore[arg-type]
            k_min_rad_per_m=k_min,
            k_max_rad_per_m=k_max,
            count=count,
            components=tuple(components),
            weighting=weighting,
            include_complex_amplitudes=include_complex_amplitudes,
            observable=observable,
            normalization=normalization,
            window=window,
            region_id=region_id,
            phase_origin_m=(
                _normalize_finite_vec3_output(phase_origin_m, "phase_origin_m")
                if phase_origin_m is not None
                else None
            ),
        )

    @classmethod
    def explicit(
        cls,
        k_vectors: Sequence[Sequence[float]],
        *,
        components: Sequence[str] = ("x", "y", "z"),
        weighting: str = "fem_volume",
        include_complex_amplitudes: bool = False,
        observable: str | None = None,
        normalization: str | None = None,
        window: str | None = None,
        region_id: str | None = None,
        phase_origin_m: Sequence[float] | None = None,
    ) -> "FourierProjection":
        """Build a projection over an explicit sequence of 3D k-vectors (rad/m)."""
        if isinstance(k_vectors, (str, bytes, bytearray)):
            raise ValueError("k_vectors must be a sequence of 3D wavevectors")
        return cls(
            k_grid_kind="explicit",
            k_vectors_rad_per_m=tuple(
                _normalize_finite_vec3_output(vec, "k_vectors entry") for vec in k_vectors
            ),
            components=tuple(components),
            weighting=weighting,
            include_complex_amplitudes=include_complex_amplitudes,
            observable=observable,
            normalization=normalization,
            window=window,
            region_id=region_id,
            phase_origin_m=(
                _normalize_finite_vec3_output(phase_origin_m, "phase_origin_m")
                if phase_origin_m is not None
                else None
            ),
        )

    @classmethod
    def plane(
        cls,
        *,
        e1: Sequence[float] = (1.0, 0.0, 0.0),
        e2: Sequence[float] = (0.0, 1.0, 0.0),
        k1_min: float,
        k1_max: float,
        n1: int,
        k2_min: float,
        k2_max: float,
        n2: int,
        origin: Sequence[float] = (0.0, 0.0, 0.0),
        components: Sequence[str] = ("x", "y", "z"),
        weighting: str = "fem_volume",
        include_complex_amplitudes: bool = False,
        observable: str | None = None,
        normalization: str | None = None,
        window: str | None = None,
        region_id: str | None = None,
        phase_origin_m: Sequence[float] | None = None,
    ) -> "FourierProjection":
        """Build a uniform 2D reciprocal plane grid spanned by ``e1`` and ``e2`` (rad/m)."""
        return cls(
            k_grid_kind="plane",
            origin_rad_per_m=_normalize_finite_vec3_output(origin, "origin"),
            e1=_normalize_finite_vec3_output(e1, "e1"),
            e2=_normalize_finite_vec3_output(e2, "e2"),
            k1_min_rad_per_m=k1_min,
            k1_max_rad_per_m=k1_max,
            n1=n1,
            k2_min_rad_per_m=k2_min,
            k2_max_rad_per_m=k2_max,
            n2=n2,
            components=tuple(components),
            weighting=weighting,
            include_complex_amplitudes=include_complex_amplitudes,
            observable=observable,
            normalization=normalization,
            window=window,
            region_id=region_id,
            phase_origin_m=(
                _normalize_finite_vec3_output(phase_origin_m, "phase_origin_m")
                if phase_origin_m is not None
                else None
            ),
        )

    @classmethod
    def from_ir(cls, payload: Mapping[str, object]) -> "FourierProjection":
        if not isinstance(payload, Mapping):
            raise TypeError("fourier_projection must be a FourierProjection or mapping")
        k_grid = payload.get("k_grid")
        if not isinstance(k_grid, Mapping):
            raise ValueError("fourier_projection.k_grid must be an object")
        kind = k_grid.get("kind")
        components = payload.get("components", ("x", "y", "z"))
        weighting = payload.get("weighting", "fem_volume")
        include_complex = payload.get("include_complex_amplitudes", False)
        observable = payload.get("observable")
        normalization = payload.get("normalization")
        window = payload.get("window")
        region_id = payload.get("region_id")
        phase_origin_m = payload.get("phase_origin_m")
        if isinstance(components, (str, bytes, bytearray)):
            raise ValueError("fourier_projection.components must be a sequence of axes")
        common = dict(
            components=tuple(components),  # type: ignore[arg-type]
            weighting=str(weighting),
            include_complex_amplitudes=include_complex,  # type: ignore[arg-type]
            observable=observable if observable is None else str(observable),
            normalization=normalization if normalization is None else str(normalization),
            window=window if window is None else str(window),
            region_id=region_id if region_id is None else str(region_id),
            phase_origin_m=phase_origin_m,  # type: ignore[arg-type]
        )
        if kind == "line":
            return cls.line(
                direction=k_grid.get("direction"),  # type: ignore[arg-type]
                k_min=k_grid.get("k_min_rad_per_m"),  # type: ignore[arg-type]
                k_max=k_grid.get("k_max_rad_per_m"),  # type: ignore[arg-type]
                count=k_grid.get("count"),  # type: ignore[arg-type]
                **common,
            )
        if kind == "explicit":
            return cls.explicit(
                k_vectors=k_grid.get("k_vectors_rad_per_m"),  # type: ignore[arg-type]
                **common,
            )
        if kind == "plane":
            return cls.plane(
                origin=k_grid.get("origin_rad_per_m", (0.0, 0.0, 0.0)),  # type: ignore[arg-type]
                e1=k_grid.get("e1"),  # type: ignore[arg-type]
                e2=k_grid.get("e2"),  # type: ignore[arg-type]
                k1_min=k_grid.get("k1_min_rad_per_m"),  # type: ignore[arg-type]
                k1_max=k_grid.get("k1_max_rad_per_m"),  # type: ignore[arg-type]
                n1=k_grid.get("n1"),  # type: ignore[arg-type]
                k2_min=k_grid.get("k2_min_rad_per_m"),  # type: ignore[arg-type]
                k2_max=k_grid.get("k2_max_rad_per_m"),  # type: ignore[arg-type]
                n2=k_grid.get("n2"),  # type: ignore[arg-type]
                **common,
            )
        raise ValueError(
            f"fourier_projection.k_grid.kind must be 'line', 'explicit', or 'plane', got {kind!r}"
        )

    def __post_init__(self) -> None:
        if type(self.include_complex_amplitudes) is not bool:
            raise ValueError("include_complex_amplitudes must be a boolean")
        weighting = require_non_empty(self.weighting, "weighting")
        if weighting not in _SUPPORTED_FOURIER_WEIGHTINGS:
            supported = ", ".join(sorted(_SUPPORTED_FOURIER_WEIGHTINGS))
            raise ValueError(f"weighting must be one of: {supported}")
        object.__setattr__(self, "weighting", weighting)

        if self.observable is not None:
            if self.observable not in _SUPPORTED_FOURIER_OBSERVABLES:
                supported = ", ".join(sorted(_SUPPORTED_FOURIER_OBSERVABLES))
                raise ValueError(f"observable must be one of: {supported}")
        if self.normalization is not None:
            if self.normalization not in _SUPPORTED_FOURIER_NORMALIZATIONS:
                supported = ", ".join(sorted(_SUPPORTED_FOURIER_NORMALIZATIONS))
                raise ValueError(f"normalization must be one of: {supported}")
        if self.window is not None:
            if self.window not in _SUPPORTED_FOURIER_WINDOWS:
                supported = ", ".join(sorted(_SUPPORTED_FOURIER_WINDOWS))
                raise ValueError(f"window must be one of: {supported}")
        if self.region_id is not None:
            object.__setattr__(self, "region_id", require_non_empty(self.region_id, "region_id"))
        if self.phase_origin_m is not None:
            object.__setattr__(
                self,
                "phase_origin_m",
                _normalize_finite_vec3_output(self.phase_origin_m, "phase_origin_m"),
            )

        if isinstance(self.components, (str, bytes, bytearray)):
            raise ValueError("components must be a non-empty sequence of 'x', 'y', 'z'")
        normalized_components = tuple(str(c).strip().lower() for c in self.components)
        if not normalized_components:
            raise ValueError("components must not be empty")
        if any(c not in _SUPPORTED_FOURIER_COMPONENTS for c in normalized_components):
            raise ValueError("components entries must be chosen from 'x', 'y', 'z'")
        if len(set(normalized_components)) != len(normalized_components):
            raise ValueError("components entries must be unique")
        object.__setattr__(self, "components", normalized_components)

        if self.k_grid_kind == "line":
            if self.direction is None:
                raise ValueError("line FourierProjection requires direction")
            direction = _normalize_finite_vec3_output(self.direction, "direction")
            if math.hypot(*direction) <= 0.0:
                raise ValueError("direction must have non-zero norm")
            object.__setattr__(self, "direction", direction)
            if (
                self.k_min_rad_per_m is None
                or self.k_max_rad_per_m is None
                or isinstance(self.k_min_rad_per_m, bool)
                or isinstance(self.k_max_rad_per_m, bool)
            ):
                raise ValueError("line FourierProjection requires finite k_min and k_max")
            k_min = float(self.k_min_rad_per_m)
            k_max = float(self.k_max_rad_per_m)
            if not math.isfinite(k_min) or not math.isfinite(k_max):
                raise ValueError("k_min and k_max must be finite")
            if isinstance(self.count, bool) or not isinstance(self.count, Integral) or int(self.count) < 1:
                raise ValueError("count must be a positive integer")
            count = int(self.count)
            if count == 1:
                if k_min > k_max:
                    raise ValueError("k_min must be <= k_max")
            elif k_min >= k_max:
                raise ValueError("k_min must be strictly less than k_max when count > 1")
            if self.k_vectors_rad_per_m:
                raise ValueError("line FourierProjection must not set k_vectors_rad_per_m")
            object.__setattr__(self, "k_min_rad_per_m", k_min)
            object.__setattr__(self, "k_max_rad_per_m", k_max)
            object.__setattr__(self, "count", count)
        elif self.k_grid_kind == "explicit":
            if any(
                value is not None
                for value in (self.direction, self.k_min_rad_per_m, self.k_max_rad_per_m, self.count)
            ):
                raise ValueError(
                    "explicit FourierProjection must not set line grid fields"
                )
            normalized_vectors = tuple(
                _normalize_finite_vec3_output(vec, "k_vectors entry")
                for vec in self.k_vectors_rad_per_m
            )
            if not normalized_vectors:
                raise ValueError("explicit FourierProjection requires at least one k_vectors entry")
            object.__setattr__(self, "k_vectors_rad_per_m", normalized_vectors)
        elif self.k_grid_kind == "plane":
            if self.e1 is None or self.e2 is None:
                raise ValueError("plane FourierProjection requires e1 and e2 axes")
            origin = _normalize_finite_vec3_output(
                self.origin_rad_per_m if self.origin_rad_per_m is not None else (0.0, 0.0, 0.0),
                "origin",
            )
            e1 = _normalize_finite_vec3_output(self.e1, "e1")
            e2 = _normalize_finite_vec3_output(self.e2, "e2")
            n1_norm = math.hypot(*e1)
            n2_norm = math.hypot(*e2)
            if n1_norm <= 0.0 or n2_norm <= 0.0:
                raise ValueError("plane axes e1 and e2 must be non-zero")
            cross = (
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            )
            if math.hypot(*cross) <= 1e-9 * n1_norm * n2_norm:
                raise ValueError("plane axes e1 and e2 must be linearly independent (non-collinear)")
            for name, lo, hi, n_val in (
                ("k1", self.k1_min_rad_per_m, self.k1_max_rad_per_m, self.n1),
                ("k2", self.k2_min_rad_per_m, self.k2_max_rad_per_m, self.n2),
            ):
                if lo is None or hi is None or isinstance(lo, bool) or isinstance(hi, bool):
                    raise ValueError(f"plane FourierProjection requires finite {name}_min and {name}_max")
                lo_f = float(lo)
                hi_f = float(hi)
                if not math.isfinite(lo_f) or not math.isfinite(hi_f):
                    raise ValueError(f"{name}_min and {name}_max must be finite")
                if isinstance(n_val, bool) or not isinstance(n_val, Integral) or int(n_val) < 1:
                    raise ValueError(f"{name} sample count must be a positive integer")
                n_int = int(n_val)
                if n_int == 1:
                    if lo_f > hi_f:
                        raise ValueError(f"{name}_min must be <= {name}_max")
                elif lo_f >= hi_f:
                    raise ValueError(f"{name}_min must be strictly less than {name}_max when count > 1")
            n1_int = int(self.n1)  # type: ignore[arg-type]
            n2_int = int(self.n2)  # type: ignore[arg-type]
            if n1_int * n2_int > 1_000_000:
                raise ValueError("plane FourierProjection total samples n1 * n2 must be <= 1000000")
            object.__setattr__(self, "origin_rad_per_m", origin)
            object.__setattr__(self, "e1", e1)
            object.__setattr__(self, "e2", e2)
            object.__setattr__(self, "k1_min_rad_per_m", float(self.k1_min_rad_per_m))  # type: ignore[arg-type]
            object.__setattr__(self, "k1_max_rad_per_m", float(self.k1_max_rad_per_m))  # type: ignore[arg-type]
            object.__setattr__(self, "n1", n1_int)
            object.__setattr__(self, "k2_min_rad_per_m", float(self.k2_min_rad_per_m))  # type: ignore[arg-type]
            object.__setattr__(self, "k2_max_rad_per_m", float(self.k2_max_rad_per_m))  # type: ignore[arg-type]
            object.__setattr__(self, "n2", n2_int)
        else:
            raise ValueError(
                f"k_grid_kind must be 'line', 'explicit', or 'plane', got {self.k_grid_kind!r}"
            )

    def to_ir(self) -> dict[str, object]:
        if self.k_grid_kind == "line":
            assert self.direction is not None
            k_grid: dict[str, object] = {
                "kind": "line",
                "direction": list(self.direction),
                "k_min_rad_per_m": self.k_min_rad_per_m,
                "k_max_rad_per_m": self.k_max_rad_per_m,
                "count": self.count,
            }
        elif self.k_grid_kind == "plane":
            assert self.origin_rad_per_m is not None
            assert self.e1 is not None and self.e2 is not None
            k_grid = {
                "kind": "plane",
                "origin_rad_per_m": list(self.origin_rad_per_m),
                "e1": list(self.e1),
                "e2": list(self.e2),
                "k1_min_rad_per_m": self.k1_min_rad_per_m,
                "k1_max_rad_per_m": self.k1_max_rad_per_m,
                "n1": self.n1,
                "k2_min_rad_per_m": self.k2_min_rad_per_m,
                "k2_max_rad_per_m": self.k2_max_rad_per_m,
                "n2": self.n2,
            }
        else:
            k_grid = {
                "kind": "explicit",
                "k_vectors_rad_per_m": [list(vec) for vec in self.k_vectors_rad_per_m],
            }
        payload: dict[str, object] = {
            "k_grid": k_grid,
            "components": list(self.components),
            "weighting": self.weighting,
            "include_complex_amplitudes": self.include_complex_amplitudes,
        }
        if self.observable is not None:
            payload["observable"] = self.observable
        if self.normalization is not None:
            payload["normalization"] = self.normalization
        if self.window is not None:
            payload["window"] = self.window
        if self.region_id is not None:
            payload["region_id"] = self.region_id
        if self.phase_origin_m is not None:
            payload["phase_origin_m"] = list(self.phase_origin_m)
        return payload


@dataclass(frozen=True, slots=True)
class SaveSpectrum:
    quantity: str = "eigenfrequency"
    scope: str = "per_sample"
    fourier_projection: FourierProjection | None = None

    def __post_init__(self) -> None:
        object.__setattr__(self, "quantity", require_non_empty(self.quantity, "quantity"))
        if self.quantity != "eigenfrequency":
            raise ValueError(
                "eigen_spectrum quantity must be 'eigenfrequency', "
                f"got {self.quantity!r}"
            )
        _SUPPORTED_SCOPES = {"global", "per_sample"}
        if self.scope not in _SUPPORTED_SCOPES:
            supported = ", ".join(sorted(_SUPPORTED_SCOPES))
            raise ValueError(f"scope must be one of: {supported}")
        if self.fourier_projection is not None:
            if isinstance(self.fourier_projection, Mapping):
                object.__setattr__(
                    self,
                    "fourier_projection",
                    FourierProjection.from_ir(self.fourier_projection),
                )
            elif not isinstance(self.fourier_projection, FourierProjection):
                raise TypeError(
                    "fourier_projection must be a FourierProjection, mapping, or None"
                )

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "eigen_spectrum",
            "quantity": self.quantity,
            "scope": self.scope,
        }
        if self.fourier_projection is not None:
            payload["fourier_projection"] = self.fourier_projection.to_ir()
        return payload


SUPPORTED_MODAL_STORAGE_PROFILES = ("visualization", "scientific", "qualification")
ModalStorageProfile = Literal["visualization", "scientific", "qualification"]


def validate_modal_storage_profile(profile: object) -> ModalStorageProfile:
    """Validate and return a canonical modal storage profile identifier."""
    if not isinstance(profile, str) or profile not in SUPPORTED_MODAL_STORAGE_PROFILES:
        supported = ", ".join(SUPPORTED_MODAL_STORAGE_PROFILES)
        raise ValueError(f"profile must be one of: {supported}; got {profile!r}")
    return profile  # type: ignore[return-value]


@dataclass(frozen=True, slots=True)
class SaveMode:
    field: str = "mode"
    indices: Sequence[int] = ()
    branches: Sequence[int] = ()
    sample_indices: Sequence[int] = ()
    sample_labels: Sequence[str] = ()
    all_modes: bool = False
    profile: ModalStorageProfile = "scientific"
    legacy_export: bool = False

    def __post_init__(self) -> None:
        object.__setattr__(self, "field", require_non_empty(self.field, "field"))
        if type(self.all_modes) is not bool:
            raise ValueError("all_modes must be a boolean")
        validate_modal_storage_profile(self.profile)
        if type(self.legacy_export) is not bool:
            raise ValueError("legacy_export must be a boolean")
        normalized = _normalize_nonnegative_indices(self.indices, "mode indices")
        if len(set(normalized)) != len(normalized):
            raise ValueError("mode indices must be unique")
        object.__setattr__(self, "indices", normalized)
        normalized_branches = _normalize_nonnegative_indices(
            self.branches,
            "branch indices",
        )
        if len(set(normalized_branches)) != len(normalized_branches):
            raise ValueError("branch indices must be unique")
        object.__setattr__(self, "branches", normalized_branches)
        if self.all_modes and (normalized or normalized_branches):
            raise ValueError("all_modes cannot be combined with indices or branches")
        if not self.all_modes and not normalized and not normalized_branches:
            raise ValueError(
                "SaveMode requires at least one raw mode index or tracked branch index"
            )
        normalized_si = _normalize_nonnegative_indices(
            self.sample_indices,
            "sample_indices",
        )
        if len(set(normalized_si)) != len(normalized_si):
            raise ValueError("sample_indices must be unique")
        object.__setattr__(self, "sample_indices", normalized_si)
        if isinstance(self.sample_labels, (str, bytes, bytearray)):
            raise ValueError("sample_labels must be a sequence of strings")
        try:
            normalized_labels = tuple(
                require_non_empty(label, "sample_labels entry")
                for label in self.sample_labels
            )
        except (AttributeError, TypeError) as exc:
            raise ValueError("sample_labels must be a sequence of strings") from exc
        if len(set(normalized_labels)) != len(normalized_labels):
            raise ValueError("sample_labels must be unique")
        object.__setattr__(
            self,
            "sample_labels",
            normalized_labels,
        )

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "eigen_mode",
            "field": self.field,
            "indices": list(self.indices),
        }
        if self.branches:
            payload["branches"] = list(self.branches)
        if self.all_modes:
            payload["all_modes"] = True
        if self.sample_indices or self.sample_labels:
            payload["sample_selector"] = {
                "sample_indices": list(self.sample_indices),
                "sample_labels": list(self.sample_labels),
            }
        if self.profile != "scientific":
            payload["profile"] = self.profile
        if self.legacy_export:
            payload["legacy_export"] = True
        return payload


@dataclass(frozen=True, slots=True)
class SaveDispersion:
    name: str = "dispersion"
    include_branch_table: bool = True

    def __post_init__(self) -> None:
        object.__setattr__(self, "name", require_non_empty(self.name, "name"))

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "dispersion_curve",
            "name": self.name,
            "include_branch_table": self.include_branch_table,
        }


@dataclass(frozen=True, slots=True)
class SaveEigenDiagnostics:
    include_tracking: bool = True
    include_residuals: bool = True
    include_overlaps: bool = True
    include_tangent_leakage: bool = True
    include_orthogonality: bool = True

    def __post_init__(self) -> None:
        for name in (
            "include_tracking",
            "include_residuals",
            "include_overlaps",
            "include_tangent_leakage",
            "include_orthogonality",
        ):
            if type(getattr(self, name)) is not bool:
                raise ValueError(f"{name} must be a boolean")

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "eigen_diagnostics",
            "include_tracking": self.include_tracking,
            "include_residuals": self.include_residuals,
            "include_overlaps": self.include_overlaps,
            "include_tangent_leakage": self.include_tangent_leakage,
            "include_orthogonality": self.include_orthogonality,
        }


# Canonical quantity IDs — must match fullmag-quantities Rust crate (id.rs).
# Use lowercase "m" to match the backend canonical wire format.
_KNOWN_QUANTITY_IDS = {
    "m", "H_ex", "H_demag", "H_ext", "H_ant", "H_eff",
    "H_ani", "H_dmi", "H_rotated_dmi", "H_mel", "H_ani_cubic", "H_dmi_bulk", "H_oe", "H_therm",
    "demag_phi",
    "V_electric", "J_charge", "spin_potential", "spin_current_tensor",
    "E_ex", "E_demag", "E_ext", "E_ani", "E_dmi", "E_rotated_dmi", "E_total",
    "mode_amplitude", "mode_real", "mode_imag", "mode_phase",
    # Second wave (QB-17)
    "eden_ex", "eden_demag", "eden_ext", "eden_ani", "eden_dmi", "eden_total",
    "dm_dt", "torque_stt", "torque_sot",
    # Piezoelectric fields
    "phi_e", "e_field", "d_field",
}


# Backward-compatible aliases (e.g. "M" → "m").
_QUANTITY_ID_ALIASES: dict[str, str] = {"M": "m"}


@dataclass(frozen=True, slots=True)
class SaveQuantity:
    """Generic quantity-ID-driven output.

    Parameters
    ----------
    quantity_id : str
        Canonical quantity ID (e.g. ``"m"``, ``"H_ex"``, ``"E_ex"``).
        Legacy uppercase ``"M"`` is accepted and normalized to ``"m"``.
    every : float
        Save interval in seconds.
    reduction : str | None
        Optional reduction: ``"average"``, ``"sum"``, ``"min"``, ``"max"``, ``"magnitude"``.
    component : str | None
        Optional component: ``"x"``, ``"y"``, ``"z"``, ``"magnitude"``, ``"3D"``.
    """
    quantity_id: str
    every: float
    reduction: str | None = None
    component: str | None = None

    def __post_init__(self) -> None:
        raw = require_non_empty(self.quantity_id, "quantity_id")
        normalized = _QUANTITY_ID_ALIASES.get(raw, raw)
        object.__setattr__(self, "quantity_id", normalized)
        if self.quantity_id not in _KNOWN_QUANTITY_IDS:
            raise ValueError(f"unsupported quantity_id '{self.quantity_id}'")
        require_positive(self.every, "every")
        if self.reduction is not None:
            valid = {"average", "sum", "min", "max", "magnitude"}
            if self.reduction not in valid:
                raise ValueError(
                    f"reduction must be one of {sorted(valid)}, got '{self.reduction}'"
                )
        if self.component is not None:
            valid_comp = {"x", "y", "z", "magnitude", "3D"}
            if self.component not in valid_comp:
                raise ValueError(
                    f"component must be one of {sorted(valid_comp)}, got '{self.component}'"
                )

    def to_ir(self) -> dict[str, object]:
        d: dict[str, object] = {
            "kind": "save_quantity",
            "quantity_id": self.quantity_id,
            "every_seconds": self.every,
        }
        if self.reduction is not None:
            d["reduction"] = self.reduction
        if self.component is not None:
            d["component"] = self.component
        return d


from fullmag.model.texture_monitor import (  # noqa: E402
    TextureMonitor,
    TextureMonitorConfig,
    TextureSupportSpec,
)

