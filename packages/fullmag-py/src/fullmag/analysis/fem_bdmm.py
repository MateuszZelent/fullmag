"""Read and project FEM Bloch modes using the consistent P1 mass metric.

Wavevectors are in rad/m, positions in m, and frequencies in Hz. The spatial
convention is exp(-i k.r). Projection weights are normalized per mode and
per plane wave. On a finite or irregular mesh, different waves need not be
orthogonal and their weights need not sum to one.
"""

from __future__ import annotations

from dataclasses import dataclass
import hashlib
import json
import math
from pathlib import Path
from typing import Any, Literal, Mapping, Sequence

import numpy as np
from numpy.typing import ArrayLike, NDArray

from .bdmm import Vector3, _integer, _number, _vector

Orders = tuple[int, int, int]
Representation = Literal["physical", "periodic_envelope"]


@dataclass(frozen=True)
class FemBlochHarmonic:
    orders: Orders
    k_rad_per_m: Vector3
    weights_xyz: Vector3


@dataclass(frozen=True)
class FemBlochMode:
    raw_mode_index: int
    mode_index: int
    band_index: int | None
    frequency_hz: float
    frequency_imag_hz: float
    zero_mode: bool
    harmonics: tuple[FemBlochHarmonic, ...]


@dataclass(frozen=True)
class FemBlochSample:
    sample_index: int
    k_rad_per_m: Vector3
    path_s: float
    modes: tuple[FemBlochMode, ...]


@dataclass(frozen=True)
class FemBdmmSpectrum:
    solver_id: str
    translations_m: tuple[Vector3, ...]
    reciprocal_rad_per_m: tuple[Vector3, ...]
    samples: tuple[FemBlochSample, ...]


@dataclass(frozen=True)
class FemUnfoldedMode:
    sample_index: int
    raw_mode_index: int
    mode_index: int
    band_index: int | None
    orders: Orders
    k_rad_per_m: Vector3
    frequency_hz: float
    frequency_imag_hz: float
    xyz: Vector3
    zero_mode: bool

    @property
    def mode_id(self) -> tuple[int, int]:
        return self.sample_index, self.raw_mode_index

    @property
    def total_weight(self) -> float:
        return sum(self.xyz)


def _matrix3(value: object, name: str) -> NDArray[np.float64]:
    try:
        result = np.asarray(value, dtype=np.float64)
    except (TypeError, ValueError, OverflowError) as error:
        raise ValueError(f"{name} must be a finite matrix with three columns") from error
    if result.ndim != 2 or result.shape[1] != 3 or not len(result) or not np.all(np.isfinite(result)):
        raise ValueError(f"{name} must be a finite matrix with three columns")
    return result


def _lattice(metadata: Mapping[str, Any]) -> tuple[NDArray[np.float64], NDArray[np.float64]]:
    a = _matrix3(metadata.get("translations_m"), "translations_m")
    b = _matrix3(metadata.get("reciprocal_rad_per_m"), "reciprocal_rad_per_m")
    if a.shape != b.shape or len(a) > 3 or not np.allclose(a @ b.T, 2 * np.pi * np.eye(len(a)), rtol=1e-8, atol=1e-8):
        raise ValueError("translations and reciprocal vectors must be dual bases of rank 1, 2 or 3")
    # Reciprocal vectors are chosen in the translation span for reduced rank.
    basis = np.linalg.qr(a.T, mode="reduced")[0]
    if not np.allclose(b, (b @ basis) @ basis.T, rtol=1e-8, atol=1e-8 * np.max(np.abs(b))):
        raise ValueError("reciprocal vectors must lie in the translation span")
    return a, b


def parse_fem_bdmm_spectrum(payload: Mapping[str, Any]) -> FemBdmmSpectrum:
    """Validate the native FEM spectrum and its `fem_bdmm.v1` extension."""
    if payload.get("schema_version") not in ("eigen_spectrum.v2", "eigen_spectrum.v3"):
        raise ValueError("expected eigen_spectrum.v2 or eigen_spectrum.v3")
    solver_id = payload.get("solver_id")
    if not isinstance(solver_id, str) or not solver_id.strip():
        raise ValueError("solver_id must identify the native FEM solver")
    meta = payload.get("bdmm")
    if (not isinstance(meta, Mapping) or meta.get("schema_version") != "fem_bdmm.v1"
            or meta.get("projection") != "consistent_p1_envelope"):
        raise ValueError("expected fem_bdmm.v1 with consistent_p1_envelope projection")
    a, b = _lattice(meta)
    samples_raw = payload.get("samples")
    if not isinstance(samples_raw, (list, tuple)) or not samples_raw:
        raise ValueError("samples must be a nonempty sequence")
    samples = []
    seen_samples: set[int] = set()
    basis = np.linalg.qr(a.T, mode="reduced")[0]
    for sample in samples_raw:
        if not isinstance(sample, Mapping):
            raise ValueError("sample must be an object")
        index = _integer(sample.get("sample_index"), "sample_index", nonnegative=True)
        if index in seen_samples:
            raise ValueError("duplicate sample_index")
        seen_samples.add(index)
        q = np.asarray(_vector(sample.get("k_vector"), "k_vector"))
        if not np.allclose(q, (q @ basis) @ basis.T, rtol=1e-8, atol=1e-8 * max(1.0, np.linalg.norm(q))):
            raise ValueError("k_vector must lie in the translation span")
        path_s = _number(sample.get("path_s", 0.0), "path_s")
        modes_raw = sample.get("modes")
        if not isinstance(modes_raw, (list, tuple)):
            raise ValueError("modes must be a sequence")
        modes = []
        seen_modes: set[int] = set()
        for mode_index, mode in enumerate(modes_raw):
            if not isinstance(mode, Mapping):
                raise ValueError("mode must be an object")
            raw = _integer(mode.get("raw_mode_index"), "raw_mode_index", nonnegative=True)
            if raw in seen_modes:
                raise ValueError("duplicate raw_mode_index within sample")
            seen_modes.add(raw)
            idx = _integer(mode.get("mode_index", mode_index), "mode_index", nonnegative=True)
            band = mode.get("branch_id")
            if band is not None:
                band = _integer(band, "branch_id", nonnegative=True)
            frequency = _number(mode.get("frequency_real_hz", mode.get("frequency_hz")), "frequency_real_hz", nonnegative=True)
            imag = _number(mode.get("frequency_imag_hz", 0.0), "frequency_imag_hz")
            zero = mode.get("zero_mode", frequency == 0.0)
            if not isinstance(zero, bool) or (zero and frequency != 0.0):
                raise ValueError("invalid zero_mode")
            harmonics_raw = mode.get("bloch_harmonics")
            if not isinstance(harmonics_raw, (list, tuple)) or not harmonics_raw:
                raise ValueError("bloch_harmonics must be a nonempty sequence")
            harmonics = []
            seen_orders: set[Orders] = set()
            for harmonic in harmonics_raw:
                if not isinstance(harmonic, Mapping):
                    raise ValueError("Bloch harmonic must be an object")
                raw_orders = harmonic.get("orders")
                if not isinstance(raw_orders, (list, tuple)) or len(raw_orders) != 3:
                    raise ValueError("orders must contain three integers")
                orders = tuple(_integer(v, "orders") for v in raw_orders)
                if any(orders[len(b):]) or orders in seen_orders:
                    raise ValueError("orders must be unique and zero-padded beyond the lattice rank")
                seen_orders.add(orders)
                k = _vector(harmonic.get("k_rad_per_m"), "k_rad_per_m")
                expected = q + np.asarray(orders[:len(b)]) @ b
                if not np.allclose(k, expected, rtol=1e-9, atol=1e-6):
                    raise ValueError("harmonic k must equal q plus the reciprocal lattice combination")
                weights = _vector(harmonic.get("weights_xyz"), "weights_xyz", nonnegative=True)
                if sum(weights) > 1.0 + 1e-6:
                    raise ValueError("harmonic weight exceeds the normalized P1 overlap bound")
                harmonics.append(FemBlochHarmonic(orders, k, weights))
            required = {(0, 0, 0)}
            for axis in range(len(b)):
                for sign in (-1, 1):
                    order = [0, 0, 0]
                    order[axis] = sign
                    required.add(tuple(order))
            if not required.issubset(seen_orders):
                raise ValueError("bloch_harmonics must include zero and both unit orders for each reciprocal vector")
            modes.append(FemBlochMode(raw, idx, band, frequency, imag, zero, tuple(harmonics)))
        samples.append(FemBlochSample(index, tuple(q), path_s, tuple(modes)))
    return FemBdmmSpectrum(solver_id, tuple(map(tuple, a)), tuple(map(tuple, b)), tuple(samples))


def _generation_spectrum(root: Path, preferred: str = "eigen/spectrum.v2.json") -> Path | None:
    """Resolve and verify a committed spectrum, when a generation exists."""
    control = root / "frequency_domain"
    if control.is_symlink():
        raise ValueError("frequency-domain generation control is a symlink")
    for version in (2, 1):
        selector = control / f"generation.v{version}.json"
        if selector.is_symlink():
            raise ValueError("invalid frequency-domain generation selector")
        if not selector.exists():
            continue
        if not selector.is_file() or selector.stat().st_size > 4 * 1024 * 1024:
            raise ValueError("invalid frequency-domain generation selector")
        commit = json.loads(selector.read_text(encoding="utf-8"))
        body = commit.get("content") if isinstance(commit, dict) else None
        if not isinstance(body, dict) or body.get("schema_version") != f"frequency_domain_artifact_generation.v{version}":
            raise ValueError("invalid frequency-domain generation content")
        digest = hashlib.sha256(json.dumps(body, ensure_ascii=False, separators=(",", ":")).encode()).hexdigest()
        if commit.get("generation_id") != "sha256:" + digest:
            raise ValueError("frequency-domain generation digest mismatch")
        members = body.get("members")
        if not isinstance(members, dict):
            raise ValueError("frequency-domain generation has no members")
        names = (preferred, "eigen/spectrum.v2.json", "eigen/spectrum.v3.json")
        name = next((name for name in names if name in members), None)
        if name is None:
            raise ValueError("frequency-domain generation has no spectrum")
        directory = root / "frequency_domain" / "generations" / digest if version == 2 else root
        source = directory / name
        relative = source.relative_to(root)
        current = root
        for part in relative.parts:
            current = current / part
            if current.is_symlink():
                raise ValueError("frequency-domain generation contains a symlink")
        if not source.is_file() or not source.resolve().is_relative_to(root.resolve()):
            raise ValueError("frequency-domain spectrum is missing or outside the run")
        member = members[name]
        checksum = hashlib.sha256()
        with source.open("rb") as stream:
            while chunk := stream.read(1024 * 1024):
                checksum.update(chunk)
        if (not isinstance(member, dict) or member.get("byte_length") != source.stat().st_size
                or member.get("sha256") != "sha256:" + checksum.hexdigest()):
            raise ValueError("frequency-domain spectrum digest mismatch")
        return source
    return None


def load_fem_bdmm_spectrum(source: FemBdmmSpectrum | Mapping[str, Any] | str | Path) -> FemBdmmSpectrum:
    """Load a native FEM spectrum, respecting a committed generation in a run directory."""
    if isinstance(source, FemBdmmSpectrum):
        return source
    if isinstance(source, Mapping):
        return parse_fem_bdmm_spectrum(source)
    path = Path(source)
    if path.is_dir():
        committed = _generation_spectrum(path)
        if committed is not None:
            path = committed
        else:
            candidates = (path / "eigen/spectrum.v2.json", path / "eigen/spectrum.v3.json",
                          path / "spectrum.v2.json", path / "spectrum.v3.json")
            path = next((p for p in candidates if p.is_file()), candidates[0])
    elif path.parent.name == "eigen" and path.name in ("spectrum.v2.json", "spectrum.v3.json"):
        committed = _generation_spectrum(path.parent.parent, "eigen/" + path.name)
        if committed is not None:
            path = committed
    with path.open(encoding="utf-8") as stream:
        payload = json.load(stream)
    if not isinstance(payload, Mapping):
        raise ValueError("spectrum must be an object")
    return parse_fem_bdmm_spectrum(payload)


def unfold_fem_spectrum(
    source: FemBdmmSpectrum | Mapping[str, Any] | str | Path,
    *,
    direction: Sequence[float] = (1.0, 0.0, 0.0),
    k_min_rad_per_m: float = -math.inf,
    k_max_rad_per_m: float = math.inf,
    component: Literal["x", "y", "z"] | None = None,
    min_weight: float = 0.0,
    include_zero: bool = True,
) -> tuple[FemUnfoldedMode, ...]:
    """Return harmonics sorted by signed k along `direction`, retaining full k."""
    axis = np.asarray(_vector(direction, "direction"))
    length = float(np.linalg.norm(axis))
    if length == 0 or not math.isfinite(length):
        raise ValueError("direction must be nonzero")
    axis /= length
    if component not in (None, "x", "y", "z"):
        raise ValueError("component must be x, y or z")
    if math.isnan(k_min_rad_per_m) or math.isnan(k_max_rad_per_m) or k_min_rad_per_m > k_max_rad_per_m:
        raise ValueError("invalid signed k range")
    min_weight = _number(min_weight, "min_weight", nonnegative=True)
    ci = {"x": 0, "y": 1, "z": 2}.get(component)
    rows = []
    for sample in load_fem_bdmm_spectrum(source).samples:
        for mode in sample.modes:
            if mode.zero_mode and not include_zero:
                continue
            for harmonic in mode.harmonics:
                k = float(np.dot(harmonic.k_rad_per_m, axis))
                weight = sum(harmonic.weights_xyz) if ci is None else harmonic.weights_xyz[ci]
                if k_min_rad_per_m <= k <= k_max_rad_per_m and weight >= min_weight:
                    rows.append(FemUnfoldedMode(sample.sample_index, mode.raw_mode_index, mode.mode_index,
                                                mode.band_index, harmonic.orders, harmonic.k_rad_per_m,
                                                mode.frequency_hz, mode.frequency_imag_hz,
                                                harmonic.weights_xyz, mode.zero_mode))
    return tuple(sorted(rows, key=lambda row: (float(np.dot(row.k_rad_per_m, axis)), row.frequency_hz, row.mode_id, row.orders)))


@dataclass(frozen=True)
class FemProjection:
    """P1 plane-wave overlaps for one mode at each requested reciprocal vector."""

    k_rad_per_m: NDArray[np.float64]
    amplitudes_xyz: NDArray[np.complex128]
    weights_xyz: NDArray[np.float64]
    mode_norm_squared: float
    volume_m3: float


def project_fem_mode(
    nodes_m: ArrayLike,
    tetrahedra: ArrayLike,
    u_xyz: ArrayLike,
    reciprocal_vectors_rad_per_m: ArrayLike,
    *,
    bloch_k_rad_per_m: Sequence[float] = (0.0, 0.0, 0.0),
    representation: Representation = "physical",
    phase_origin_m: Sequence[float] = (0.0, 0.0, 0.0),
    cell_mask: ArrayLike | None = None,
) -> FemProjection:
    """Project a complex nodal vector field onto arbitrary reciprocal vectors.

    `u_xyz` has shape (nodes, 3) in global Cartesian components. A physical
    field with spatial phase exp(-i q.r) is unwound at the nodes with
    exp(+i q.(r-r0)). A periodic envelope is used directly. The test field
    is the P1 interpolant of exp(-i G.(r-r0)), and returned k is q+G.

    Each tetrahedron contributes its consistent P1 mass matrix
    V/20 * (I + 11^T). The amplitude is (f^H M u_a)/(f^H M f) and the
    component weight is |f^H M u_a|² / ((f^H M f) sum_b u_b^H M u_b).
    `cell_mask` selects whole magnetic tetrahedra when the mesh includes air.
    """
    if representation not in ("physical", "periodic_envelope"):
        raise ValueError("representation must be physical or periodic_envelope")
    nodes = _matrix3(nodes_m, "nodes_m")
    g_vectors = _matrix3(reciprocal_vectors_rad_per_m, "reciprocal_vectors_rad_per_m")
    q = np.asarray(_vector(bloch_k_rad_per_m, "bloch_k_rad_per_m"))
    origin = np.asarray(_vector(phase_origin_m, "phase_origin_m"))
    tets = np.asarray(tetrahedra)
    if (tets.ndim != 2 or tets.shape[1] != 4 or len(tets) == 0
            or tets.dtype.kind not in "iu" or np.any(tets < 0) or np.any(tets >= len(nodes))):
        raise ValueError("tetrahedra must contain valid integer node indices of shape (cells,4)")
    tets = tets.astype(np.int64, copy=False)
    if cell_mask is not None:
        mask = np.asarray(cell_mask)
        if mask.shape != (len(tets),) or mask.dtype.kind != "b" or not np.any(mask):
            raise ValueError("cell_mask must select at least one tetrahedron")
        tets = tets[mask]
    if len(np.unique(np.sort(tets, axis=1), axis=0)) != len(tets):
        raise ValueError("tetrahedra contains duplicate cells")
    try:
        u = np.asarray(u_xyz, dtype=np.complex128)
    except (TypeError, ValueError, OverflowError) as error:
        raise ValueError("u_xyz must contain finite complex Cartesian vectors") from error
    if (u.shape != (len(nodes), 3) or np.ma.is_masked(u_xyz) or not np.all(np.isfinite(u))):
        raise ValueError("u_xyz must have finite unmasked shape (nodes,3)")
    vertices = nodes[tets]
    edges = vertices[:, 1:] - vertices[:, :1]
    determinants = np.abs(np.linalg.det(edges))
    edge_scale = np.prod(np.linalg.norm(edges, axis=2), axis=1)
    if (not np.all(np.isfinite(determinants)) or not np.all(np.isfinite(edge_scale))
            or np.any(determinants <= 32 * np.finfo(float).eps * edge_scale)):
        raise ValueError("tetrahedra contains degenerate or nonfinite cells")
    volumes = determinants / 6
    volume = float(np.sum(volumes))
    if not math.isfinite(volume) or volume <= 0:
        raise ValueError("selected tetrahedral volume must be positive and finite")
    # Normalize the mass measure to avoid multiplying very small SI volumes.
    mass_factors = (volumes / volume) / 20.0
    relative = nodes - origin
    if representation == "physical":
        phase = relative @ q
        if not np.all(np.isfinite(phase)):
            raise ValueError("Bloch phase is nonfinite")
        u = u * np.exp(1j * phase[:, None])
    local_u = u[tets]
    summed_u = np.sum(local_u, axis=1)
    norm_components = np.sum(mass_factors[:, None] * (
        np.sum(np.abs(local_u) ** 2, axis=1) + np.abs(summed_u) ** 2
    ), axis=0)
    norm = float(np.sum(norm_components))
    if not math.isfinite(norm) or norm <= 0:
        raise ValueError("mode must have positive finite P1 mass norm")
    amplitudes = np.empty((len(g_vectors), 3), dtype=np.complex128)
    weights = np.empty((len(g_vectors), 3), dtype=np.float64)
    for index, g in enumerate(g_vectors):
        phase = relative @ g
        if not np.all(np.isfinite(phase)):
            raise ValueError("reciprocal phase is nonfinite")
        local_f = np.exp(-1j * phase)[tets]
        f_norm = float(np.sum(mass_factors * (
            np.sum(np.abs(local_f) ** 2, axis=1) + np.abs(np.sum(local_f, axis=1)) ** 2
        )))
        overlap = np.sum(mass_factors[:, None] * (
            np.sum(local_f.conj()[:, :, None] * local_u, axis=1)
            + np.sum(local_f.conj(), axis=1)[:, None] * summed_u
        ), axis=0)
        amplitudes[index] = overlap / f_norm
        weights[index] = np.abs(overlap) ** 2 / (f_norm * norm)
    if not np.all(np.isfinite(amplitudes)) or not np.all(np.isfinite(weights)):
        raise ValueError("projection overflowed")
    # Report the physical mass integral, while the weights use normalized mass.
    physical_norm = norm * volume
    if not math.isfinite(physical_norm) or not np.all(np.isfinite(g_vectors + q)):
        raise ValueError("projection scale overflowed")
    return FemProjection(g_vectors + q, amplitudes, weights, physical_norm, volume)


@dataclass(frozen=True)
class FemFrequencyObservation:
    k_rad_per_m: Vector3
    frequency_hz: float
    sigma_hz: float
    k_tolerance_rad_per_m: float
    component: Literal["x", "y", "z"] | None = None

    def __post_init__(self) -> None:
        object.__setattr__(self, "k_rad_per_m", _vector(self.k_rad_per_m, "k_rad_per_m"))
        _number(self.frequency_hz, "frequency_hz", nonnegative=True)
        if _number(self.sigma_hz, "sigma_hz") <= 0:
            raise ValueError("sigma_hz must be positive")
        _number(self.k_tolerance_rad_per_m, "k_tolerance_rad_per_m", nonnegative=True)
        if self.component not in (None, "x", "y", "z"):
            raise ValueError("component must be x, y or z")


@dataclass(frozen=True)
class FemFrequencyMatch:
    observation_index: int
    mode: FemUnfoldedMode | None
    residual_sigma: float | None


@dataclass(frozen=True)
class FemFrequencyFit:
    matches: tuple[FemFrequencyMatch, ...]
    chi2: float
    degrees_of_freedom: int
    unmatched_count: int

    @property
    def reduced_chi2(self) -> float | None:
        return self.chi2 / self.degrees_of_freedom if self.degrees_of_freedom > 0 else None


def fit_fem_frequencies(
    modes: Sequence[FemUnfoldedMode],
    observations: Sequence[FemFrequencyObservation],
    *,
    unmatched_chi2: float = 25.0,
    n_parameters: int = 0,
    min_weight: float = 0.0,
) -> FemFrequencyFit:
    """Assign 3D wavevector observations to distinct raw modes and score chi².

    The k tolerance is Euclidean in rad/m. A mode with multiple visible
    harmonics can be assigned only once per sample. Unmatched observations
    contribute `unmatched_chi2` each.
    """
    from .bdmm_fit import _minimum_assignment

    penalty = _number(unmatched_chi2, "unmatched_chi2")
    threshold = _number(min_weight, "min_weight", nonnegative=True)
    if penalty <= 0 or not observations:
        raise ValueError("positive unmatched_chi2 and at least one observation are required")
    n_parameters = _integer(n_parameters, "n_parameters", nonnegative=True)
    mode_ids = sorted({mode.mode_id for mode in modes})
    columns = {key: i for i, key in enumerate(mode_ids)}
    rows, cols = len(observations), len(mode_ids)
    forbidden = penalty * (rows + 1) + 1
    if not math.isfinite(forbidden):
        raise ValueError("unmatched_chi2 is too large")
    costs = np.full((rows, cols + rows), forbidden)
    costs[:, cols:] = penalty
    choices: dict[tuple[int, int], tuple[FemUnfoldedMode, float]] = {}
    component_index = {"x": 0, "y": 1, "z": 2}
    for row, obs in enumerate(observations):
        for mode in modes:
            distance = math.dist(mode.k_rad_per_m, obs.k_rad_per_m)
            strength = mode.total_weight if obs.component is None else mode.xyz[component_index[obs.component]]
            if distance > obs.k_tolerance_rad_per_m or strength <= 0 or strength < threshold:
                continue
            residual = (mode.frequency_hz - obs.frequency_hz) / obs.sigma_hz
            if not math.isfinite(residual) or abs(residual) >= math.sqrt(penalty):
                continue
            col = columns[mode.mode_id]
            cost = residual * residual
            previous = choices.get((row, col))
            previous_strength = 0.0 if previous is None else (
                previous[0].total_weight if obs.component is None else previous[0].xyz[component_index[obs.component]]
            )
            if cost < costs[row, col] or (cost == costs[row, col] and strength > previous_strength):
                costs[row, col] = cost
                choices[row, col] = mode, residual
    matches = []
    chi2 = 0.0
    unmatched = 0
    for row, col in enumerate(_minimum_assignment(costs)):
        choice = choices.get((row, col))
        if choice is None:
            matches.append(FemFrequencyMatch(row, None, None))
            chi2 += penalty
            unmatched += 1
        else:
            mode, residual = choice
            matches.append(FemFrequencyMatch(row, mode, residual))
            chi2 += residual * residual
    return FemFrequencyFit(tuple(matches), chi2, rows - unmatched - n_parameters, unmatched)
