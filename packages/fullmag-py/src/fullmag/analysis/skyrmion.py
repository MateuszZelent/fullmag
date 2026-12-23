"""Track a single skyrmion in saved, cell-centred FDM fields.

The signed solid-angle moment follows the finite-window contract in
``docs/physics/0940-topological-charge-observable.md`` §4.2.3. The caller must
select a fully magnetic rectangular support containing one core, away from
periodic seams. This array interface cannot detect multiple cores or seams.
"""

from __future__ import annotations

from collections.abc import Iterable
from dataclasses import dataclass
import math
from numbers import Integral
from typing import Literal, TypedDict

import numpy as np
from numpy.typing import NDArray


SkyrmionStatus = Literal["ok", "topology_lost", "under_resolved", "invalid"]


@dataclass(frozen=True)
class SkyrmionFrame:
    """One saved field, its physical time [s], and optional magnetic energy [J].

    ``magnetization`` has shape ``(ny, nx, 3)`` for an already selected
    plane or ``(nz, ny, nx, 3)`` for a stack. For a plane, the caller records
    its original zero-based index with the ``layer`` argument of the tracker.
    """

    time_s: float
    magnetization: NDArray[np.floating]
    energy_J: float | None = None


class SkyrmionSample(TypedDict):
    """One JSON-serializable sample of the offline trajectory."""

    time_s: float
    q: float | None
    x_m: float | None
    y_m: float | None
    vx_m_s: float | None
    vy_m_s: float | None
    energy_J: float | None
    status: SkyrmionStatus


class SkyrmionReport(TypedDict):
    """Versioned JSON payload consumed by the Analysis workspace."""

    schema: Literal["fullmag.skyrmion.v1"]
    source: str
    layer: int
    samples: list[SkyrmionSample]


def _dot(a: NDArray[np.float64], b: NDArray[np.float64]) -> NDArray[np.float64]:
    return np.einsum("...i,...i->...", a, b)


def _unit_vectors(field: NDArray) -> NDArray[np.float64] | None:
    if np.iscomplexobj(field):
        return None
    try:
        field = np.asarray(field, dtype=np.float64)
    except (TypeError, ValueError, OverflowError):
        return None
    if not np.all(np.isfinite(field)):
        return None
    scale = np.max(np.abs(field), axis=-1)
    if np.any(scale == 0.0):
        return None
    scaled = field / scale[..., None]
    norm = np.sqrt(_dot(scaled, scaled))
    if np.any(scale <= 1.0e-12 / norm):
        return None
    return scaled / norm[..., None]


def _solid_angles(
    a: NDArray[np.float64], b: NDArray[np.float64], c: NDArray[np.float64]
) -> tuple[NDArray[np.float64], bool] | None:
    ab = _dot(a, b)
    bc = _dot(b, c)
    ca = _dot(c, a)
    angles = tuple(np.arccos(np.clip(dot, -1.0, 1.0)) for dot in (ab, bc, ca))
    if any(np.any(math.pi - angle <= 1.0e-8) for angle in angles):
        return None
    numerator = _dot(a, np.cross(b, c))
    denominator = 1.0 + ab + bc + ca
    if np.any((np.abs(numerator) <= 1.0e-14) & (np.abs(denominator) <= 1.0e-14)):
        return None
    under_resolved = any(np.any(angle >= math.pi / 2.0) for angle in angles)
    return 2.0 * np.arctan2(numerator, denominator), under_resolved


def _plane_moment(
    field: NDArray, dx: float, dy: float
) -> tuple[float | None, float | None, float | None, SkyrmionStatus]:
    m = _unit_vectors(field)
    if m is None:
        return None, None, None, "invalid"
    p00, p10, p11, p01 = m[:-1, :-1], m[:-1, 1:], m[1:, 1:], m[1:, :-1]
    first = _solid_angles(p00, p10, p11)
    second = _solid_angles(p00, p11, p01)
    if first is None or second is None:
        return None, None, None, "invalid"
    omega1, rough1 = first
    omega2, rough2 = second
    total = math.fsum((math.fsum(omega1.flat), math.fsum(omega2.flat)))
    q = total / (4.0 * math.pi)
    if rough1 or rough2:
        return q, None, None, "under_resolved"
    if abs(q) < 0.5:
        return q, None, None, "topology_lost"

    # Triangle centroids in cell units, relative to the lower grid corner.
    # The factor 1/(4*pi) cancels between the signed moment and its charge.
    iy = np.arange(m.shape[0] - 1, dtype=np.float64)[:, None]
    ix = np.arange(m.shape[1] - 1, dtype=np.float64)[None, :]
    mx = math.fsum((
        math.fsum((omega1 * (ix + 7.0 / 6.0)).flat),
        math.fsum((omega2 * (ix + 5.0 / 6.0)).flat),
    ))
    my = math.fsum((
        math.fsum((omega1 * (iy + 5.0 / 6.0)).flat),
        math.fsum((omega2 * (iy + 7.0 / 6.0)).flat),
    ))
    x, y = (mx / total) * dx, (my / total) * dy
    if not math.isfinite(x) or not math.isfinite(y):
        return q, None, None, "invalid"
    return q, x, y, "ok"


def track_skyrmion(
    frames: Iterable[SkyrmionFrame],
    *,
    cell_size_m: tuple[float, float],
    source: str,
    layer: int = 0,
) -> SkyrmionReport:
    """Track a single core using the signed density moment of each saved plane.

    ``cell_size_m`` is ``(dx, dy)`` in metres. Times must be finite and
    strictly increasing. Positions are relative to the lower grid corner.
    The first resolved charge with ``abs(q) < 0.5``, or a sign change from
    the first accepted charge, ends position tracking for the rest of the
    series. Resolved charges remain available after that loss. Invalid and
    under-resolved frames interrupt velocity estimates; later valid frames
    can resume until topology is lost. No velocity spans a gap.

    Frames are consumed once. Only the small JSON report is retained.
    Missing or nonfinite energy is recorded as ``None``. Energy is the
    whole-system magnetic energy at the frame time, excluding Joule heat
    and nonconservative torque work. This report has no calibrated Hall-angle
    uncertainty.
    """
    if not isinstance(source, str) or not source.strip():
        raise ValueError("source must be a nonempty string")
    if isinstance(layer, bool) or not isinstance(layer, Integral) or layer < 0:
        raise ValueError("layer must be a nonnegative integer")
    layer = int(layer)
    try:
        dx, dy = (float(value) for value in cell_size_m)
    except (TypeError, ValueError, OverflowError) as exc:
        raise ValueError("cell_size_m must contain two positive finite values") from exc
    if not all(math.isfinite(value) and value > 0.0 for value in (dx, dy)):
        raise ValueError("cell_size_m must contain two positive finite values")

    samples: list[SkyrmionSample] = []
    shape: tuple[int, ...] | None = None
    previous_time: float | None = None
    previous_position: tuple[float, float] | None = None
    initial_sign: int | None = None
    lost = False
    for frame in frames:
        time = float(frame.time_s)
        if not math.isfinite(time) or (previous_time is not None and time <= previous_time):
            raise ValueError("time_s must be finite and strictly increasing")
        if previous_time is not None and not math.isfinite(time - previous_time):
            raise ValueError("time interval must be finite")
        field = np.asarray(frame.magnetization)
        if field.ndim not in (3, 4) or field.shape[-1] != 3:
            raise ValueError("magnetization shape must be (ny,nx,3) or (nz,ny,nx,3)")
        if field.ndim == 4:
            if layer >= field.shape[0]:
                raise ValueError("layer is outside the magnetization stack")
            plane = field[layer]
        else:
            plane = field
        if min(plane.shape[:2]) < 2:
            raise ValueError("magnetization shape must contain at least 2 by 2 cells")
        if shape is None:
            shape = field.shape
            if not math.isfinite(plane.shape[1] * dx) or not math.isfinite(plane.shape[0] * dy):
                raise ValueError("grid dimensions in metres must be finite")
        elif field.shape != shape:
            raise ValueError("magnetization shape must remain fixed across frames")

        energy = None if frame.energy_J is None else float(frame.energy_J)
        if energy is not None and not math.isfinite(energy):
            energy = None
        q, x, y, status = _plane_moment(plane, dx, dy)
        if status in ("ok", "topology_lost"):
            sign = None if q is None or abs(q) < 0.5 else (1 if q > 0.0 else -1)
            if lost or sign is None or (initial_sign is not None and sign != initial_sign):
                lost = True
                status, x, y = "topology_lost", None, None
            elif initial_sign is None:
                initial_sign = sign

        vx = vy = None
        if status == "ok":
            assert x is not None and y is not None
            if previous_position is not None and previous_time is not None:
                dt = time - previous_time
                vx = (x - previous_position[0]) / dt
                vy = (y - previous_position[1]) / dt
                if not math.isfinite(vx) or not math.isfinite(vy):
                    raise ValueError("velocity must be finite")
            previous_position = (x, y)
        else:
            previous_position = None
        samples.append({
            "time_s": time,
            "q": q,
            "x_m": x,
            "y_m": y,
            "vx_m_s": vx,
            "vy_m_s": vy,
            "energy_J": energy,
            "status": status,
        })
        previous_time = time

    return {"schema": "fullmag.skyrmion.v1", "source": source, "layer": layer, "samples": samples}
