from __future__ import annotations

from dataclasses import dataclass
import inspect
import math
import numbers
from typing import TYPE_CHECKING, Callable, Sequence, TypeAlias

from fullmag._validation import as_vector3

if TYPE_CHECKING:
    from fullmag.init.textures import PresetTexture


@dataclass(frozen=True, slots=True)
class UniformMagnetization:
    value: tuple[float, float, float]

    def __init__(self, value: Sequence[float]) -> None:
        object.__setattr__(self, "value", as_vector3(value, "value"))

    def to_ir(self) -> dict[str, object]:
        return {"kind": "uniform", "value": list(self.value)}


@dataclass(frozen=True, slots=True)
class RandomMagnetization:
    seed: int

    def __post_init__(self) -> None:
        if isinstance(self.seed, bool) or not isinstance(self.seed, numbers.Integral) or self.seed < 0:
            raise ValueError("seed must be a non-negative integer")
        object.__setattr__(self, "seed", int(self.seed))

    def to_ir(self) -> dict[str, object]:
        return {"kind": "random", "seed": self.seed}


@dataclass(frozen=True, slots=True)
class SampledMagnetization:
    values: list[tuple[float, float, float]]
    source_path: str | None
    source_format: str | None
    dataset: str | None
    sample_index: int | None

    def __init__(
        self,
        values: Sequence[Sequence[float]],
        *,
        source_path: str | None = None,
        source_format: str | None = None,
        dataset: str | None = None,
        sample_index: int | None = None,
    ) -> None:
        if not values:
            raise ValueError("values must not be empty")
        object.__setattr__(self, "values", [as_vector3(value, "values") for value in values])
        object.__setattr__(self, "source_path", source_path)
        object.__setattr__(self, "source_format", source_format)
        object.__setattr__(self, "dataset", dataset)
        object.__setattr__(self, "sample_index", sample_index)

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "sampled_field",
            "values": [list(value) for value in self.values],
        }


InitialMagnetization: TypeAlias = "UniformMagnetization | RandomMagnetization | SampledMagnetization | PresetTexture"


def uniform(
    value_or_x: Sequence[float] | float = None,
    y: float | None = None,
    z: float | None = None,
) -> UniformMagnetization:
    """Create a uniform magnetization initializer.

    Accepts either a 3-tuple or three positional floats::

        uniform((1, 0, 0))
        uniform(1, 0, 0)
    """
    if isinstance(value_or_x, (list, tuple)):
        return UniformMagnetization(value_or_x)
    elif value_or_x is not None and y is not None and z is not None:
        return UniformMagnetization((value_or_x, y, z))
    else:
        raise TypeError("uniform() requires 3 components: uniform(x, y, z) or uniform((x, y, z))")


def random(seed: int) -> RandomMagnetization:
    return RandomMagnetization(seed=seed)


def _callable_takes_xyz_components(fn: Callable[..., Sequence[float]]) -> bool:
    try:
        signature = inspect.signature(fn)
    except (TypeError, ValueError):
        return False
    positional = [
        param
        for param in signature.parameters.values()
        if param.kind in (
            inspect.Parameter.POSITIONAL_ONLY,
            inspect.Parameter.POSITIONAL_OR_KEYWORD,
        )
    ]
    required = [param for param in positional if param.default is inspect.Parameter.empty]
    has_varargs = any(
        param.kind is inspect.Parameter.VAR_POSITIONAL
        for param in signature.parameters.values()
    )
    if len(required) == 3:
        return True
    return len(positional) == 3 and not has_varargs and len(required) > 1


def from_function(
    fn: Callable[..., Sequence[float]],
    sample_points: Sequence[Sequence[float]] | None = None,
    *,
    normalize: bool = True,
) -> SampledMagnetization:
    """Evaluate a Python callable over explicit 3D sample points into a SampledMagnetization.

    Supports both ``fn((x, y, z)) -> (mx, my, mz)`` and ``fn(x, y, z) -> (mx, my, mz)``.
    When ``normalize=True`` (default), each returned vector is normalized to unit length.
    """
    if not callable(fn):
        raise TypeError("fn must be callable")
    if sample_points is None:
        raise ValueError(
            "sample_points must be provided as a non-empty sequence of 3D coordinates"
        )
    points = [as_vector3(point, "sample_points") for point in sample_points]
    if not points:
        raise ValueError("sample_points must not be empty")

    unpack_xyz = _callable_takes_xyz_components(fn)
    sampled_values: list[tuple[float, float, float]] = []
    for index, point in enumerate(points):
        raw_vector = fn(*point) if unpack_xyz else fn(point)
        mx, my, mz = as_vector3(raw_vector, "values")
        if normalize:
            norm = math.sqrt(mx * mx + my * my + mz * mz)
            if norm == 0.0:
                raise ValueError(
                    f"from_function returned a zero-length magnetization vector at sample_points[{index}]={point}"
                )
            sampled_values.append((mx / norm, my / norm, mz / norm))
        else:
            sampled_values.append((mx, my, mz))

    return SampledMagnetization(sampled_values, source_format="callable")
