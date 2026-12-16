"""Analysis of Bloch dynamic-matrix spectra and magnetization trajectories.

The spatial convention is exp(i*omega*t - i*k*x). Frequencies are in Hz,
wavevectors in rad/m, and lengths in m. Spatial mode weights describe the
eigenvector shape and do not predict the response of a particular detector.
"""

from __future__ import annotations

from dataclasses import dataclass, field, replace
import hashlib
import json
import math
from pathlib import Path
from typing import Any, Literal, Mapping, Sequence

import numpy as np
from numpy.typing import ArrayLike, NDArray

WeightKind = Literal["coherent", "incoherent"]
ThicknessReduction = Literal["coherent", "incoherent"]
Vector3 = tuple[float, float, float]
_COMPONENTS = {"x": 0, "y": 1, "z": 2}


def _number(value: object, name: str, *, nonnegative: bool = False) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float, np.number)):
        raise ValueError(f"{name} must be a finite number")
    result = float(value)
    if not math.isfinite(result) or (nonnegative and result < 0):
        raise ValueError(f"{name} must be finite" + (" and nonnegative" if nonnegative else ""))
    return result


def _integer(value: object, name: str, *, nonnegative: bool = False) -> int:
    if isinstance(value, bool) or not isinstance(value, (int, np.integer)):
        raise ValueError(f"{name} must be an integer")
    result = int(value)
    if nonnegative and result < 0:
        raise ValueError(f"{name} must be nonnegative")
    return result


def _vector(value: object, name: str, *, nonnegative: bool = False) -> Vector3:
    try:
        values = list(value)  # type: ignore[arg-type]
    except TypeError as error:
        raise ValueError(f"{name} must contain three numbers") from error
    if len(values) != 3:
        raise ValueError(f"{name} must contain three numbers")
    return tuple(_number(v, name, nonnegative=nonnegative) for v in values)  # type: ignore[return-value]


@dataclass(frozen=True)
class Harmonic:
    order: int
    k_rad_per_m: Vector3
    coherent_xyz: Vector3
    incoherent_xyz: Vector3


@dataclass(frozen=True)
class Mode:
    raw_mode_index: int
    mode_index: int
    band_index: int | None
    frequency_hz: float
    zero_mode: bool
    harmonics: tuple[Harmonic, ...]
    envelope_offset_bytes: int | None = None


@dataclass(frozen=True)
class Sample:
    sample_index: int
    k_rad_per_m: Vector3
    modes: tuple[Mode, ...]


@dataclass(frozen=True)
class Equilibrium:
    energy_j: float
    torque_max_a_per_m: float
    iterations: int
    magnetization_xyz: tuple[Vector3, ...]


@dataclass(frozen=True)
class BdmmSpectrum:
    period_m: float
    samples: tuple[Sample, ...]
    grid_cells: tuple[int, int, int] | None = None
    cell_size_m: Vector3 | None = None
    equilibrium: Equilibrium | None = None
    envelope_path: str | None = None
    artifact_root: Path | None = field(default=None, compare=False, repr=False)


def _relative_path(value: object, name: str) -> str:
    if (not isinstance(value, str) or not value or "\\" in value or ":" in value or "\0" in value
            or any(part in ("", ".", "..") for part in value.split("/"))):
        raise ValueError(f"{name} must be a canonical relative path")
    return value


def _parse_grid_and_equilibrium(
    payload: Mapping[str, Any], period: float,
) -> tuple[tuple[int, int, int] | None, Vector3 | None, Equilibrium | None, str | None]:
    grid, size = payload.get("grid_cells"), payload.get("cell_size_m")
    if (grid is None) != (size is None):
        raise ValueError("grid_cells and cell_size_m must be provided together")
    if grid is not None:
        if not isinstance(grid, (list, tuple)) or len(grid) != 3:
            raise ValueError("grid_cells must contain three integers")
        grid = tuple(_integer(v, "grid_cells", nonnegative=True) for v in grid)
        if min(grid) < 1 or grid[1] != 1:
            raise ValueError("grid_cells must be [nx,1,nz] with positive dimensions")
        size = _vector(size, "cell_size_m")
        if min(size) <= 0 or not math.isclose(period, grid[0] * size[0], rel_tol=1e-8):
            raise ValueError("cell_size_m must be positive and nx*dx must equal period_m")
    eq = payload.get("equilibrium")
    if eq is not None:
        if grid is None or not isinstance(eq, Mapping):
            raise ValueError("equilibrium requires a grid and must be an object")
        values = eq.get("magnetization_xyz")
        if not isinstance(values, (list, tuple)) or len(values) != grid[0] * grid[2]:
            raise ValueError("equilibrium magnetization_xyz must contain nx*nz vectors")
        magnetization = tuple(_vector(v, "equilibrium magnetization_xyz") for v in values)
        if any(abs(sum(v * v for v in vec) - 1.0) > 1e-5 for vec in magnetization):
            raise ValueError("equilibrium magnetization vectors must have unit length")
        eq = Equilibrium(
            _number(eq.get("energy_j"), "energy_j"),
            _number(eq.get("torque_max_a_per_m"), "torque_max_a_per_m", nonnegative=True),
            _integer(eq.get("iterations"), "iterations", nonnegative=True), magnetization,
        )
    envelope_path = payload.get("envelope_path")
    if envelope_path is not None:
        envelope_path = _relative_path(envelope_path, "envelope_path")
        if grid is None:
            raise ValueError("envelope_path requires grid_cells and cell_size_m")
    return grid, size, eq, envelope_path


def _validate_spectrum_status(payload: Mapping[str, Any]) -> None:
    """Reject explicit failure or instability in an artifact from any source."""
    for entry in (payload, payload.get("diagnostics", {})):
        if not isinstance(entry, Mapping):
            continue
        status = str(entry.get("status", "")).lower()
        if status in {"failed", "error", "unstable", "nonconverged", "not_converged", "cancelled"}:
            raise ValueError(f"solver reported {status}")
        if entry.get("stable") is False or entry.get("converged") is False or entry.get("unstable") is True:
            raise ValueError("solver reported instability or lack of convergence")


def parse_bdmm_spectrum(payload: Mapping[str, Any]) -> BdmmSpectrum:
    """Validate the published eigen_spectrum.v2 contract and signed harmonics."""
    _validate_spectrum_status(payload)
    if payload.get("schema_version") != "eigen_spectrum.v2" or payload.get("solver_model") != "fdm_bdmm":
        raise ValueError("expected eigen_spectrum.v2 with solver_model=fdm_bdmm")
    period = _number(payload.get("period_m"), "period_m")
    if period <= 0:
        raise ValueError("period_m must be positive")
    g = 2.0 * math.pi / period
    if not math.isfinite(g):
        raise ValueError("reciprocal period is not finite")
    grid, size, equilibrium, envelope_path = _parse_grid_and_equilibrium(payload, period)
    samples_raw = payload.get("samples")
    if not isinstance(samples_raw, (list, tuple)) or not samples_raw:
        raise ValueError("samples must be a nonempty sequence")
    samples: list[Sample] = []
    seen_samples: set[int] = set()
    offsets: list[int] = []
    for sample in samples_raw:
        if not isinstance(sample, Mapping):
            raise ValueError("sample must be an object")
        index = _integer(sample.get("sample_index"), "sample_index", nonnegative=True)
        if index in seen_samples:
            raise ValueError("duplicate sample_index")
        seen_samples.add(index)
        q = _vector(sample.get("k_rad_per_m"), "sample k_rad_per_m")
        if q[2] != 0:
            raise ValueError("sample wavevector must lie in the film plane")
        modes_raw = sample.get("modes")
        if not isinstance(modes_raw, (list, tuple)):
            raise ValueError("modes must be a sequence")
        modes: list[Mode] = []
        seen_modes: set[int] = set()
        for mode in modes_raw:
            if not isinstance(mode, Mapping):
                raise ValueError("mode must be an object")
            raw = _integer(mode.get("raw_mode_index"), "raw_mode_index", nonnegative=True)
            if raw in seen_modes:
                raise ValueError("duplicate raw_mode_index within sample")
            seen_modes.add(raw)
            mode_index = _integer(mode.get("mode_index"), "mode_index", nonnegative=True)
            band = mode.get("band_index")
            if band is not None:
                band = _integer(band, "band_index", nonnegative=True)
            frequency = _number(mode.get("frequency_hz"), "frequency_hz", nonnegative=True)
            zero = mode.get("zero_mode")
            if not isinstance(zero, bool):
                raise ValueError("zero_mode must be boolean")
            if zero and frequency != 0:
                raise ValueError("zero_mode requires zero frequency")
            harmonics_raw = mode.get("harmonics")
            if not isinstance(harmonics_raw, (list, tuple)):
                raise ValueError("harmonics must be a sequence")
            harmonics: list[Harmonic] = []
            seen_orders: set[int] = set()
            for harmonic in harmonics_raw:
                if not isinstance(harmonic, Mapping):
                    raise ValueError("harmonic must be an object")
                order = _integer(harmonic.get("order"), "harmonic order")
                if order in seen_orders:
                    raise ValueError("duplicate harmonic order within mode")
                seen_orders.add(order)
                k = _vector(harmonic.get("k_rad_per_m"), "harmonic k_rad_per_m")
                expected = (q[0] + order * g, q[1], 0.0)
                if not all(math.isclose(a, b, rel_tol=1e-9, abs_tol=1e-6) for a, b in zip(k, expected)):
                    raise ValueError("harmonic wavevector must equal (q_x + order*G, q_y, 0)")
                harmonics.append(Harmonic(
                    order, k,
                    _vector(harmonic.get("coherent_xyz"), "coherent_xyz", nonnegative=True),
                    _vector(harmonic.get("incoherent_xyz"), "incoherent_xyz", nonnegative=True),
                ))
            offset = mode.get("envelope_offset_bytes")
            if offset is not None:
                offset = _integer(offset, "envelope_offset_bytes", nonnegative=True)
                if offset % 16:
                    raise ValueError("envelope_offset_bytes must be aligned to complex128")
                offsets.append(offset)
            elif envelope_path is not None:
                raise ValueError("each mode must declare envelope_offset_bytes")
            modes.append(Mode(raw, mode_index, band, frequency, zero, tuple(harmonics), offset))
        samples.append(Sample(index, q, tuple(modes)))
    if offsets:
        if grid is None or envelope_path is None:
            raise ValueError("mode envelope offsets require a grid and envelope_path")
        block_bytes = grid[0] * grid[2] * 3 * 16
        ordered = sorted(offsets)
        if any(b - a < block_bytes for a, b in zip(ordered, ordered[1:])):
            raise ValueError("mode envelope byte ranges overlap")
    return BdmmSpectrum(period, tuple(samples), grid, size, equilibrium, envelope_path)


def solve_bdmm(
    problem: Any,
    *,
    k_range_rad_per_m: tuple[float, float] | None = None,
) -> BdmmSpectrum:
    """Solve one authored BDMM problem in memory for parameter fitting.

    Pass an eigenmode stage's Problem, for example loaded.stages[0].problem.
    The optional signed laboratory k interval limits returned harmonics only.
    Use a normal study run to persist mode envelopes and the complete archive.
    """
    from fullmag._core import solve_bdmm_json

    if k_range_rad_per_m is not None:
        if len(k_range_rad_per_m) != 2:
            raise ValueError("k_range_rad_per_m requires two bounds")
        lo, hi = (_number(x, "k_range_rad_per_m") for x in k_range_rad_per_m)
        if lo > hi:
            raise ValueError("k_range_rad_per_m must be increasing")
    else:
        lo = hi = None
    ir = problem.to_ir(include_geometry_assets=False)
    return parse_bdmm_spectrum(solve_bdmm_json(ir, lo, hi))


def _committed_root(root: Path) -> Path:
    """Prefer a committed modal generation over any stale legacy spectrum."""
    selector = root / "frequency_domain" / "generation.v2.json"
    if not selector.is_file():
        return root
    with selector.open(encoding="utf-8") as stream:
        commit = json.load(stream)
    body = commit.get("content") if isinstance(commit, dict) else None
    if not isinstance(body, dict) or body.get("schema_version") != "frequency_domain_artifact_generation.v2":
        raise ValueError("invalid BDMM generation selector")
    encoded = json.dumps(body, ensure_ascii=False, separators=(",", ":")).encode()
    digest = hashlib.sha256(encoded).hexdigest()
    if commit.get("generation_id") != "sha256:" + digest:
        raise ValueError("BDMM generation digest mismatch")
    directory = root / "frequency_domain" / "generations" / digest
    members = body.get("members")
    if not isinstance(members, dict) or not directory.resolve().is_relative_to(root.resolve()):
        raise ValueError("invalid BDMM generation directory")
    for name in ("eigen/spectrum.v2.json", "eigen/bdmm/envelopes.c128"):
        member = members.get(name)
        path = (directory / name).resolve()
        if not isinstance(member, dict) or not path.is_relative_to(directory.resolve()) or not path.is_file():
            raise ValueError(f"missing BDMM generation member {name}")
        checksum = hashlib.sha256()
        with path.open("rb") as stream:
            while chunk := stream.read(1024 * 1024):
                checksum.update(chunk)
        if member.get("sha256") != "sha256:" + checksum.hexdigest() or member.get("byte_length") != path.stat().st_size:
            raise ValueError(f"BDMM generation member digest mismatch for {name}")
    return directory


def load_bdmm_spectrum(path: str | Path | Mapping[str, Any] | BdmmSpectrum) -> BdmmSpectrum:
    """Read JSON, a run directory, or a Zarr group with the JSON payload in its attributes.

    Zarr attributes may contain the spectrum directly or under `eigen_spectrum`.
    A run directory may contain `eigen/spectrum.v2.json`.
    """
    if isinstance(path, BdmmSpectrum):
        return path
    if isinstance(path, Mapping):
        return parse_bdmm_spectrum(path)
    source = Path(path)
    if not source.exists():
        raise FileNotFoundError(source)
    if source.is_dir():
        source = _committed_root(source)
        candidates = [source / "eigen/spectrum.v2.json", source / "spectrum.v2.json"]
        if source.name == "mode_fields.zarr" and source.parent.name == "eigen":
            candidates.append(source.parent / "spectrum.v2.json")
        for candidate in candidates:
            if candidate.is_file():
                source = candidate
                break
    if source.is_file():
        with source.open(encoding="utf-8") as stream:
            payload = json.load(stream)
    else:
        try:
            import zarr
        except ImportError as error:
            raise ImportError("reading a BDMM Zarr group requires zarr") from error
        group = zarr.open_group(str(source), mode="r")
        attrs = dict(group.attrs)
        payload = attrs.get("eigen_spectrum", attrs)
    if not isinstance(payload, Mapping):
        raise ValueError("spectrum payload must be an object")
    spectrum = parse_bdmm_spectrum(payload)
    if source.is_file():
        root = source.parent.parent if source.parent.name == "eigen" else source.parent
    else:
        root = source
    return replace(spectrum, artifact_root=root.resolve())


def equilibrium_magnetization(
    spectrum: BdmmSpectrum | Mapping[str, Any] | str | Path,
) -> NDArray[np.float64]:
    """Return the static magnetization as an array of shape (nz, nx, 3)."""
    data = load_bdmm_spectrum(spectrum)
    if data.grid_cells is None or data.equilibrium is None:
        raise ValueError("spectrum has no equilibrium magnetization")
    nx, _, nz = data.grid_cells
    return np.asarray(data.equilibrium.magnetization_xyz, dtype=np.float64).reshape(nz, nx, 3)


def load_mode_envelope(
    spectrum: BdmmSpectrum | Mapping[str, Any] | str | Path,
    *,
    sample_index: int,
    raw_mode_index: int,
    artifact_root: str | Path | None = None,
) -> NDArray[np.complex128]:
    """Map one read-only periodic Cartesian envelope as (nz, nx, 3).

    The binary contains little-endian complex128 pairs. Offsets are measured
    from the beginning of the file. The returned array keeps the mapping alive.
    """
    data = load_bdmm_spectrum(spectrum)
    sample_index = _integer(sample_index, "sample_index", nonnegative=True)
    raw_mode_index = _integer(raw_mode_index, "raw_mode_index", nonnegative=True)
    if data.grid_cells is None or data.envelope_path is None:
        raise ValueError("spectrum does not declare mode envelopes")
    sample = next((s for s in data.samples if s.sample_index == sample_index), None)
    mode = None if sample is None else next((m for m in sample.modes if m.raw_mode_index == raw_mode_index), None)
    if mode is None or mode.envelope_offset_bytes is None:
        raise ValueError("requested sample or mode envelope is unavailable")
    root = Path(artifact_root).resolve() if artifact_root is not None else data.artifact_root
    if root is None:
        raise ValueError("artifact_root is required for a spectrum supplied as a mapping")
    source = (root / data.envelope_path).resolve()
    if not source.is_relative_to(root.resolve()):
        raise ValueError("envelope_path resolves outside the artifact root")
    nx, _, nz = data.grid_cells
    offset = mode.envelope_offset_bytes
    size = nx * nz * 3 * 16
    if not source.is_file() or source.stat().st_size < offset + size:
        raise ValueError("mode envelope file is missing or truncated")
    values = np.memmap(source, dtype="<c16", mode="r", offset=offset, shape=(nz, nx, 3), order="C")
    if not np.all(np.isfinite(values)):
        raise ValueError("mode envelope contains nonfinite values")
    return values


def mode_fourier_profile(
    envelope: ArrayLike,
    *,
    harmonic_orders: Sequence[int] | None = None,
    layer_indices: Sequence[int] | None = None,
) -> tuple[tuple[int, ...], NDArray[np.complex128]]:
    """Project a periodic envelope onto signed x harmonics at selected z layers.

    Coefficients have shape (selected_layer, harmonic, component). The scale
    matches the BDMM artifact convention. For a normalized envelope the sum
    of |c_n(z)|² over n, z and components divided by nz equals one.
    The x origin is the first cell sample. An even grid uses -nx/2 for Nyquist.
    """
    values = np.asarray(envelope, dtype=np.complex128)
    if values.ndim != 3 or values.shape[-1] != 3 or min(values.shape) < 1:
        raise ValueError("envelope must have shape (nz,nx,3)")
    if np.ma.is_masked(envelope) or not np.all(np.isfinite(values)):
        raise ValueError("envelope must be finite and unmasked")
    nz, nx, _ = values.shape
    if layer_indices is None:
        layers = tuple(range(nz))
    else:
        layers = tuple(_integer(i, "layer index", nonnegative=True) for i in layer_indices)
    if not layers or len(set(layers)) != len(layers) or max(layers) >= nz:
        raise ValueError("layer_indices must be unique valid z indices")
    if harmonic_orders is None:
        orders = tuple(range(-(nx // 2), (nx - 1) // 2 + 1))
    else:
        orders = tuple(_integer(i, "harmonic order") for i in harmonic_orders)
    if not orders or len(set(orders)) != len(orders) or min(orders) < -(nx // 2) or max(orders) > (nx - 1) // 2:
        raise ValueError("harmonic_orders must be unique canonical FFT orders")
    coefficients = np.fft.ifft(values[list(layers)], axis=1, norm="ortho") * math.sqrt(nz)
    return orders, coefficients[:, [n % nx for n in orders], :]


def project_mode_envelope(
    spectrum: BdmmSpectrum | Mapping[str, Any] | str | Path,
    *,
    sample_index: int,
    raw_mode_index: int,
    harmonic_orders: Sequence[int] | None = None,
    layer_indices: Sequence[int] | None = None,
    layer_weights: ArrayLike | None = None,
    artifact_root: str | Path | None = None,
) -> tuple[Harmonic, ...]:
    """Recompute coherent and incoherent weights for a selected depth range."""
    data = load_bdmm_spectrum(spectrum)
    values = load_mode_envelope(
        data, sample_index=sample_index, raw_mode_index=raw_mode_index, artifact_root=artifact_root,
    )
    orders, coefficients = mode_fourier_profile(values, harmonic_orders=harmonic_orders, layer_indices=layer_indices)
    weights = np.ones(coefficients.shape[0]) if layer_weights is None else np.asarray(layer_weights, dtype=float)
    if (weights.shape != (coefficients.shape[0],) or not np.all(np.isfinite(weights))
            or np.any(weights < 0) or not np.sum(weights) > 0):
        raise ValueError("layer_weights must match selected layers and have positive finite sum")
    weights = weights / np.sum(weights)
    coherent = np.abs(np.sum(coefficients * weights[:, None, None], axis=0)) ** 2
    incoherent = np.sum(np.abs(coefficients) ** 2 * weights[:, None, None], axis=0)
    sample = next(s for s in data.samples if s.sample_index == sample_index)
    q = sample.k_rad_per_m
    g = 2 * math.pi / data.period_m
    return tuple(
        Harmonic(n, (q[0] + n * g, q[1], 0.0), tuple(coherent[i]), tuple(incoherent[i]))
        for i, n in enumerate(orders)
    )


@dataclass(frozen=True)
class UnfoldedMode:
    sample_index: int
    raw_mode_index: int
    mode_index: int
    band_index: int | None
    harmonic_order: int
    k_rad_per_m: Vector3
    frequency_hz: float
    xyz: Vector3
    zero_mode: bool

    @property
    def mode_id(self) -> tuple[int, int]:
        return self.sample_index, self.raw_mode_index

    @property
    def total_weight(self) -> float:
        return sum(self.xyz)


def unfold_spectrum(
    spectrum: BdmmSpectrum | Mapping[str, Any] | str | Path,
    *,
    k_min_rad_per_m: float = -math.inf,
    k_max_rad_per_m: float = math.inf,
    weight: WeightKind = "incoherent",
    component: Literal["x", "y", "z"] | None = None,
    min_weight: float = 0.0,
    include_zero: bool = True,
) -> tuple[UnfoldedMode, ...]:
    """Expand each Bloch mode at k_x=q_x+nG. Bounds are signed k_x in rad/m.

    Each returned row retains its original mode identity. Component filtering
    and the weight threshold use the selected thickness definition.
    """
    if weight not in ("coherent", "incoherent"):
        raise ValueError("weight must be coherent or incoherent")
    if component is not None and component not in _COMPONENTS:
        raise ValueError("component must be x, y or z")
    if math.isnan(k_min_rad_per_m) or math.isnan(k_max_rad_per_m) or k_min_rad_per_m > k_max_rad_per_m:
        raise ValueError("invalid signed k range")
    min_weight = _number(min_weight, "min_weight", nonnegative=True)
    result = []
    for sample in load_bdmm_spectrum(spectrum).samples:
        for mode in sample.modes:
            if mode.zero_mode and not include_zero:
                continue
            for harmonic in mode.harmonics:
                k = harmonic.k_rad_per_m[0]
                xyz = harmonic.coherent_xyz if weight == "coherent" else harmonic.incoherent_xyz
                strength = sum(xyz) if component is None else xyz[_COMPONENTS[component]]
                if k_min_rad_per_m <= k <= k_max_rad_per_m and strength >= min_weight:
                    result.append(UnfoldedMode(
                        sample.sample_index, mode.raw_mode_index, mode.mode_index, mode.band_index,
                        harmonic.order, harmonic.k_rad_per_m, mode.frequency_hz, xyz, mode.zero_mode,
                    ))
    return tuple(sorted(result, key=lambda p: (p.k_rad_per_m[0], p.frequency_hz, p.mode_id)))


@dataclass(frozen=True)
class SpectralMap:
    """One-sided frequency map with signed k_x and component power per FFT bin."""

    k_rad_per_m: NDArray[np.float64]
    frequencies_hz: NDArray[np.float64]
    power_xyz: NDArray[np.float64]

    def __post_init__(self) -> None:
        k = np.asarray(self.k_rad_per_m, dtype=np.float64)
        f = np.asarray(self.frequencies_hz, dtype=np.float64)
        p = np.asarray(self.power_xyz, dtype=np.float64)
        if k.ndim != 1 or f.ndim != 1 or not k.size or not f.size or p.shape != (f.size, k.size, 3):
            raise ValueError("map power must have shape (frequency, k, 3)")
        if (not np.all(np.isfinite(k)) or not np.all(np.isfinite(f)) or not np.all(np.isfinite(p))
                or np.any(p < 0) or np.any(np.diff(k) <= 0) or np.any(np.diff(f) <= 0)
                or np.any(f < 0)):
            raise ValueError("map axes must increase and power must be finite and nonnegative")
        object.__setattr__(self, "k_rad_per_m", k)
        object.__setattr__(self, "frequencies_hz", f)
        object.__setattr__(self, "power_xyz", p)


def spectrum_from_trajectory(
    magnetization: ArrayLike,
    times_s: ArrayLike,
    dx_m: float,
    *,
    thickness: ThicknessReduction = "incoherent",
    layer_weights: ArrayLike | None = None,
    window: Literal["hann", "rectangular"] = "hann",
    detrend: bool = True,
) -> SpectralMap:
    """Compute signed S(k_x,f) from a real array of shape (t,z,y,x,3).

    Thickness `coherent` averages amplitudes before squaring, `incoherent`
    averages powers. The y axis is always averaged in power. Window-energy
    correction makes the sum over bins a window-weighted mean-square.
    """
    if np.ma.is_masked(magnetization) or np.iscomplexobj(magnetization):
        raise ValueError("magnetization must be real and have no masked cells")
    m = np.asarray(magnetization, dtype=np.float64)
    times = np.asarray(times_s, dtype=np.float64)
    dx = _number(dx_m, "dx_m")
    if m.ndim != 5 or m.shape[-1] != 3 or min(m.shape[:-1]) < 1 or m.shape[0] < 4 or m.shape[3] < 2:
        raise ValueError("magnetization must have shape (t>=4,z,y,x>=2,3)")
    if times.shape != (m.shape[0],) or not np.all(np.isfinite(times)) or not np.all(np.isfinite(m)) or dx <= 0:
        raise ValueError("trajectory, times and positive dx_m must be finite")
    dt = float(np.mean(np.diff(times)))
    if dt <= 0 or np.max(np.abs(np.diff(times) - dt)) > 1e-6 * dt:
        raise ValueError("times_s must be uniformly and strictly increasing")
    if thickness not in ("coherent", "incoherent") or window not in ("hann", "rectangular"):
        raise ValueError("invalid thickness reduction or window")
    z_weights = np.ones(m.shape[1]) if layer_weights is None else np.asarray(layer_weights, dtype=np.float64)
    if (z_weights.shape != (m.shape[1],) or not np.all(np.isfinite(z_weights))
            or np.any(z_weights < 0) or not np.sum(z_weights) > 0):
        raise ValueError("layer_weights must be finite nonnegative values with positive sum")
    z_weights = z_weights / np.sum(z_weights)
    nt, nz, ny, nx, _ = m.shape
    if detrend:
        m = m - np.mean(m, axis=0, keepdims=True)
    if thickness == "coherent":
        m = np.sum(m * z_weights[None, :, None, None, None], axis=1, keepdims=True)
        z_weights = np.ones(1)
    wt = np.hanning(nt) if window == "hann" else np.ones(nt)
    wx = np.hanning(nx) if window == "hann" else np.ones(nx)
    if not np.sum(wx * wx) > 0:
        raise ValueError("spatial Hann window has zero energy for this grid")
    windowed = m * wt[:, None, None, None, None] * wx[None, None, None, :, None]
    # Positive spatial exponent and negative temporal exponent match exp(i*omega*t-i*k*x).
    transformed = np.fft.fft(np.fft.ifft(windowed, axis=3) * nx, axis=0)
    transformed = np.fft.fftshift(transformed, axes=3)
    nf = nt // 2 + 1
    power = np.sum(np.abs(transformed[:nf]) ** 2 * z_weights[None, :, None, None, None], axis=1)
    power = np.mean(power, axis=1) / (nt * nx * np.sum(wt * wt) * np.sum(wx * wx))
    if nt % 2 == 0:
        power[1:-1] *= 2
    else:
        power[1:] *= 2
    k = np.fft.fftshift(2 * np.pi * np.fft.fftfreq(nx, d=dx))
    f = np.arange(nf, dtype=np.float64) / (nt * dt)
    return SpectralMap(k, f, power)


def spectrum_from_mumax(
    path: str | Path,
    *,
    dt_s: float | None = None,
    thickness: ThicknessReduction = "incoherent",
    layer_weights: ArrayLike | None = None,
    window: Literal["hann", "rectangular"] = "hann",
) -> SpectralMap:
    """Load a MuMax Zarr trajectory, requiring physical times or an explicit dt."""
    from .magnetization_comparison import load_mumax_magnetization

    trajectory = load_mumax_magnetization(path)
    has_times = "t" in trajectory.metadata or "time" in trajectory.metadata
    if dt_s is None:
        if not has_times:
            raise ValueError("MuMax trajectory has no physical times, provide dt_s")
        times = trajectory.times
    else:
        dt_s = _number(dt_s, "dt_s")
        if dt_s <= 0:
            raise ValueError("dt_s must be positive")
        times = np.arange(len(trajectory.times)) * dt_s
        if has_times and not np.allclose(np.diff(trajectory.times), dt_s, rtol=1e-6, atol=0):
            raise ValueError("dt_s disagrees with MuMax timestamps")
    if np.any(np.ma.getmaskarray(trajectory.values)):
        raise ValueError("masked MuMax cells require an explicit spatial mask before FFT")
    return spectrum_from_trajectory(
        trajectory.values.data, times, trajectory.grid.cell_size_xyz[0],
        thickness=thickness, layer_weights=layer_weights, window=window,
    )


def plot_bdmm_dispersion(
    modes: Sequence[UnfoldedMode],
    *,
    reference: SpectralMap | None = None,
    reference_component: Literal["x", "y", "z"] = "z",
    ax: Any = None,
) -> Any:
    """Plot RGB mode weights over an optional MuMax component map. Returns the axes."""
    if reference_component not in _COMPONENTS:
        raise ValueError("reference_component must be x, y or z")
    import matplotlib.pyplot as plt

    if ax is None:
        _, ax = plt.subplots()
    if reference is not None:
        image = ax.pcolormesh(
            reference.k_rad_per_m / 1e6, reference.frequencies_hz / 1e9,
            reference.power_xyz[:, :, _COMPONENTS[reference_component]], shading="auto", cmap="magma",
        )
        ax.figure.colorbar(image, ax=ax, label=f"MuMax {reference_component} power per bin")
    if modes:
        weights = np.asarray([mode.xyz for mode in modes], dtype=np.float64)
        total = np.sum(weights, axis=1)
        valid = total > 0
        if np.any(valid):
            selected = [mode for mode, keep in zip(modes, valid) if keep]
            rgb = weights[valid] / total[valid, None]
            strength = total[valid] / np.max(total[valid])
            ax.scatter(
                [mode.k_rad_per_m[0] / 1e6 for mode in selected],
                [mode.frequency_hz / 1e9 for mode in selected],
                c=rgb, s=8 + 22 * strength, linewidths=0,
            )
    ax.set_xlabel("Wavevector k (rad/µm)")
    ax.set_ylabel("Frequency (GHz)")
    return ax
