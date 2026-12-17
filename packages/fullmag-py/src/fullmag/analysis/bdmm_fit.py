"""Fit signed BDMM dispersion frequencies and evaluate parameter scans.

All frequencies are in Hz, wavevectors in rad/m, and lengths in m. The
assignment uses each original (sample_index, raw_mode_index) at most once,
even when that mode has several visible spatial harmonics.
"""

from __future__ import annotations

from dataclasses import dataclass
import math
from pathlib import Path
from typing import Any, Callable, Iterable, Literal, Mapping, Sequence

import numpy as np
from numpy.typing import ArrayLike

from .bdmm import BdmmSpectrum, UnfoldedMode, _number, load_bdmm_spectrum, unfold_spectrum


@dataclass(frozen=True)
class FrequencyObservation:
    k_rad_per_m: float
    frequency_hz: float
    sigma_hz: float
    k_tolerance_rad_per_m: float
    component: Literal["x", "y", "z"] | None = None

    def __post_init__(self) -> None:
        _number(self.k_rad_per_m, "k_rad_per_m")
        _number(self.frequency_hz, "frequency_hz", nonnegative=True)
        if _number(self.sigma_hz, "sigma_hz") <= 0:
            raise ValueError("sigma_hz must be positive")
        if _number(self.k_tolerance_rad_per_m, "k_tolerance_rad_per_m") < 0:
            raise ValueError("k_tolerance_rad_per_m must be nonnegative")
        if self.component not in (None, "x", "y", "z"):
            raise ValueError("component must be x, y or z")


@dataclass(frozen=True)
class FrequencyMatch:
    observation_index: int
    mode: UnfoldedMode | None
    residual_sigma: float | None


@dataclass(frozen=True)
class FrequencyFit:
    matches: tuple[FrequencyMatch, ...]
    chi2: float
    degrees_of_freedom: int
    unmatched_count: int

    @property
    def reduced_chi2(self) -> float | None:
        if self.degrees_of_freedom <= 0:
            return None
        return self.chi2 / self.degrees_of_freedom


def _minimum_assignment(cost: np.ndarray) -> list[int]:
    """Rectangular Hungarian assignment, with rows <= columns."""
    n, m = cost.shape
    if n > m or not np.all(np.isfinite(cost)):
        raise ValueError("assignment requires a finite matrix with rows <= columns")
    u = np.zeros(n + 1)
    v = np.zeros(m + 1)
    p = np.zeros(m + 1, dtype=int)
    way = np.zeros(m + 1, dtype=int)
    for row in range(1, n + 1):
        p[0] = row
        j0 = 0
        minv = np.full(m + 1, np.inf)
        used = np.zeros(m + 1, dtype=bool)
        while True:
            used[j0] = True
            i0 = p[j0]
            delta, j1 = math.inf, 0
            for j in range(1, m + 1):
                if used[j]:
                    continue
                current = cost[i0 - 1, j - 1] - u[i0] - v[j]
                if current < minv[j]:
                    minv[j], way[j] = current, j0
                if minv[j] < delta:
                    delta, j1 = minv[j], j
            for j in range(m + 1):
                if used[j]:
                    u[p[j]] += delta
                    v[j] -= delta
                else:
                    minv[j] -= delta
            j0 = j1
            if p[j0] == 0:
                break
        while True:
            j1 = way[j0]
            p[j0] = p[j1]
            j0 = j1
            if j0 == 0:
                break
    result = [-1] * n
    for j in range(1, m + 1):
        if p[j]:
            result[p[j] - 1] = j - 1
    return result


def fit_frequencies(
    modes: Sequence[UnfoldedMode],
    observations: Sequence[FrequencyObservation],
    *,
    unmatched_chi2: float = 25.0,
    n_parameters: int = 0,
    min_weight: float = 0.0,
) -> FrequencyFit:
    """Globally assign observations to distinct eigenmodes and score with chi².

    An unmatched observation adds `unmatched_chi2` to the objective. Candidate
    harmonics must fall within each observation's signed k tolerance. The
    selected component and threshold use the unfolded weight definition chosen
    when calling unfold_spectrum. Degrees of freedom count matched observations
    minus fitted parameters and are unavailable when nonpositive.
    """
    penalty = _number(unmatched_chi2, "unmatched_chi2")
    min_weight = _number(min_weight, "min_weight", nonnegative=True)
    if penalty <= 0 or isinstance(n_parameters, bool) or not isinstance(n_parameters, int) or n_parameters < 0:
        raise ValueError("unmatched_chi2 must be positive and n_parameters a nonnegative integer")
    if not observations:
        raise ValueError("at least one frequency observation is required")
    mode_ids = sorted({mode.mode_id for mode in modes})
    columns = {mode_id: index for index, mode_id in enumerate(mode_ids)}
    nr, nc = len(observations), len(mode_ids)
    # One dummy column per observation makes an unmatched result possible.
    forbidden = penalty * (nr + 1) + 1.0
    if not math.isfinite(forbidden):
        raise ValueError("unmatched_chi2 is too large")
    costs = np.full((nr, nc + nr), forbidden, dtype=np.float64)
    costs[:, nc:] = penalty
    choices: dict[tuple[int, int], tuple[UnfoldedMode, float]] = {}
    component_index = {"x": 0, "y": 1, "z": 2}
    for row, obs in enumerate(observations):
        for mode in modes:
            if abs(mode.k_rad_per_m[0] - obs.k_rad_per_m) > obs.k_tolerance_rad_per_m:
                continue
            strength = mode.total_weight if obs.component is None else mode.xyz[component_index[obs.component]]
            if strength <= 0 or strength < min_weight:
                continue
            residual = (mode.frequency_hz - obs.frequency_hz) / obs.sigma_hz
            if not math.isfinite(residual) or abs(residual) >= math.sqrt(penalty):
                continue
            col = columns[mode.mode_id]
            chi2 = residual * residual
            previous = choices.get((row, col))
            previous_strength = 0.0 if previous is None else (
                previous[0].total_weight if obs.component is None
                else previous[0].xyz[component_index[obs.component]]
            )
            if chi2 < costs[row, col] or (chi2 == costs[row, col] and strength > previous_strength):
                costs[row, col] = chi2
                choices[row, col] = mode, residual
    matches = []
    chi2 = 0.0
    unmatched = 0
    for row, col in enumerate(_minimum_assignment(costs)):
        choice = choices.get((row, col))
        if choice is None:
            matches.append(FrequencyMatch(row, None, None))
            chi2 += penalty
            unmatched += 1
        else:
            mode, residual = choice
            matches.append(FrequencyMatch(row, mode, residual))
            chi2 += residual * residual
    return FrequencyFit(tuple(matches), chi2, nr - unmatched - n_parameters, unmatched)


@dataclass(frozen=True)
class PeriodEstimate:
    period_m: float
    standard_error_m: float
    reciprocal_rad_per_m: float
    reciprocal_standard_error_rad_per_m: float
    chi2: float
    degrees_of_freedom: int


def estimate_period(
    k_rad_per_m: ArrayLike,
    harmonic_orders: ArrayLike,
    sigma_k_rad_per_m: ArrayLike,
    *,
    q_rad_per_m: ArrayLike = 0.0,
) -> PeriodEstimate:
    """Weighted fit of k=q+nG, with known independent absolute k uncertainties.

    Orders and q must be supplied from an identified harmonic sequence.
    Uncertainty uses linear propagation through period = 2*pi/G.
    """
    k, n, sigma, q = np.broadcast_arrays(
        np.asarray(k_rad_per_m, dtype=float), np.asarray(harmonic_orders, dtype=float),
        np.asarray(sigma_k_rad_per_m, dtype=float), np.asarray(q_rad_per_m, dtype=float),
    )
    if (k.ndim != 1 or k.size < 2 or not all(np.all(np.isfinite(a)) for a in (k, n, sigma, q))
            or np.any(sigma <= 0) or np.any(n != np.rint(n)) or not np.any(n != 0)):
        raise ValueError("period fit needs finite 1D samples, integer orders and positive uncertainties")
    with np.errstate(over="ignore", invalid="ignore", divide="ignore"):
        scaled_n = n / sigma
        denom = float(np.dot(scaled_n, scaled_n))
    if not math.isfinite(denom) or denom <= 0:
        raise ValueError("period fit has an unresolved reciprocal uncertainty")
    with np.errstate(over="ignore", invalid="ignore", divide="ignore"):
        g = float(np.dot(scaled_n, (k - q) / sigma) / denom)
    if not math.isfinite(g) or g <= 0:
        raise ValueError("fitted reciprocal period must be positive and finite")
    sigma_g = 1.0 / math.sqrt(denom)
    residual = (k - q - n * g) / sigma
    return PeriodEstimate(
        2 * math.pi / g, 2 * math.pi * sigma_g / (g * g), g, sigma_g,
        float(np.dot(residual, residual)), int(k.size - 1),
    )


@dataclass(frozen=True)
class CandidateResult:
    parameters: Mapping[str, float]
    status: Literal["ok", "incomplete", "failed"]
    fit: FrequencyFit | None
    error: str | None


def evaluate_candidates(
    candidates: Iterable[Mapping[str, float]],
    solve: Callable[[Mapping[str, float]], BdmmSpectrum | Mapping[str, Any] | str | Path],
    observations: Sequence[FrequencyObservation],
    *,
    weight: Literal["coherent", "incoherent"] = "incoherent",
    min_weight: float = 0.0,
    unmatched_chi2: float = 25.0,
    n_parameters: int = 0,
) -> tuple[CandidateResult, ...]:
    """Evaluate every candidate once, retaining failure details and incomplete fits.

    The callback can run a solver or return an existing artifact. Results retain
    input order. Rank only `ok` results by `fit.chi2` for model comparison.
    """
    results = []
    for candidate in candidates:
        parameters = dict(candidate)
        try:
            parameters = {key: _number(value, f"parameter {key}") for key, value in parameters.items()}
            if not parameters:
                raise ValueError("candidate parameters must not be empty")
            output = solve(parameters)
            spectrum = load_bdmm_spectrum(output)
            if not observations:
                raise ValueError("at least one frequency observation is required")
            modes = unfold_spectrum(
                spectrum, weight=weight, min_weight=min_weight,
                k_min_rad_per_m=min(o.k_rad_per_m - o.k_tolerance_rad_per_m for o in observations),
                k_max_rad_per_m=max(o.k_rad_per_m + o.k_tolerance_rad_per_m for o in observations),
            )
            fit = fit_frequencies(modes, observations, unmatched_chi2=unmatched_chi2, n_parameters=n_parameters)
            status = "incomplete" if fit.unmatched_count else "ok"
            results.append(CandidateResult(parameters, status, fit, None))
        except (ValueError, RuntimeError, ArithmeticError, np.linalg.LinAlgError, OSError) as error:
            results.append(CandidateResult(parameters, "failed", None, str(error)))
    return tuple(results)


@dataclass(frozen=True)
class ParameterFit:
    best: CandidateResult | None
    parameter_names: tuple[str, ...]
    covariance: np.ndarray | None
    converged: bool
    evaluations: tuple[CandidateResult, ...]


def fit_parameters(
    initial: Mapping[str, float],
    bounds: Mapping[str, tuple[float, float]],
    solve: Callable[[Mapping[str, float]], BdmmSpectrum | Mapping[str, Any] | str | Path],
    observations: Sequence[FrequencyObservation],
    *,
    weight: Literal["coherent", "incoherent"] = "incoherent",
    min_weight: float = 0.0,
    unmatched_chi2: float = 25.0,
    tolerance_fraction: float = 1e-4,
    max_evaluations: int = 500,
    estimate_covariance: bool = False,
) -> ParameterFit:
    """Locally minimize chi² with a bounded coordinate search.

    The callback receives physical parameter values. Failed and incomplete
    evaluations are retained and cannot become the best fit. When the initial
    frequencies lie outside the unmatched penalty, the search uses a relaxed
    one-to-one assignment to move toward a complete fit. The search starts
    with a step of 10% of each parameter range and halves it when no coordinate
    improves. The optional covariance is a local quadratic estimate for
    independent Gaussian frequency errors, where assignment is locally stable.
    It is unavailable at bounds, on failed differences, or for nonpositive
    curvature. Multiple initial points can be used to explore multiple minima.
    """
    names = tuple(initial)
    if not names or set(names) != set(bounds):
        raise ValueError("initial and bounds must have the same nonempty parameter names")
    if any(not isinstance(name, str) or not name for name in names):
        raise ValueError("parameter names must be nonempty strings")
    lo = np.asarray([_number(bounds[name][0], f"{name} lower bound") for name in names])
    hi = np.asarray([_number(bounds[name][1], f"{name} upper bound") for name in names])
    start = np.asarray([_number(initial[name], name) for name in names])
    width = hi - lo
    if (not np.all(np.isfinite(width)) or np.any(width <= 0)
            or np.any(start < lo) or np.any(start > hi)):
        raise ValueError("initial values must lie inside finite positive-width bounds")
    tolerance_fraction = _number(tolerance_fraction, "tolerance_fraction")
    if (not 0 < tolerance_fraction < 0.1 or isinstance(max_evaluations, bool)
            or not isinstance(max_evaluations, int) or max_evaluations < 1):
        raise ValueError("invalid fit tolerance or evaluation budget")
    results: dict[tuple[float, ...], CandidateResult] = {}

    def evaluate(point: np.ndarray) -> tuple[float, float]:
        key = tuple(float(v) for v in point)
        if key not in results:
            if len(results) >= max_evaluations:
                return math.inf, math.inf
            parameters = dict(zip(names, (lo + point * width).tolist()))
            spectrum = None

            def capture(values: Mapping[str, float]) -> BdmmSpectrum:
                nonlocal spectrum
                spectrum = load_bdmm_spectrum(solve(values))
                return spectrum

            results[key] = evaluate_candidates(
                [parameters], capture, observations, weight=weight, min_weight=min_weight,
                unmatched_chi2=unmatched_chi2, n_parameters=len(names),
            )[0]
            result = results[key]
            if result.status == "incomplete" and spectrum is not None:
                modes = unfold_spectrum(spectrum, weight=weight, min_weight=min_weight)
                # The reported fit retains the requested penalty. For navigation,
                # lift the frequency cutoff while preserving the 1:1 assignment.
                largest = 0.0
                for obs in observations:
                    for mode in modes:
                        if abs(mode.k_rad_per_m[0] - obs.k_rad_per_m) <= obs.k_tolerance_rad_per_m:
                            residual = (mode.frequency_hz - obs.frequency_hz) / obs.sigma_hz
                            if math.isfinite(residual * residual):
                                largest = max(largest, residual * residual)
                relaxed_penalty = (largest + unmatched_chi2) * (len(observations) + 1)
                if math.isfinite(relaxed_penalty):
                    relaxed = fit_frequencies(modes, observations, unmatched_chi2=relaxed_penalty)
                    search_scores[key] = (
                        float(result.fit.unmatched_count),
                        max(0.0, relaxed.chi2 - relaxed.unmatched_count * relaxed_penalty),
                    )
        result = results[key]
        if result.status == "ok" and result.fit is not None:
            return 0.0, result.fit.chi2
        return search_scores.get(key, (math.inf, math.inf))

    search_scores: dict[tuple[float, ...], tuple[float, float]] = {}
    point = (start - lo) / width
    score = evaluate(point)
    step = 0.1
    while step > tolerance_fraction and len(results) < max_evaluations:
        best_point, best_score = point, score
        for axis in range(len(names)):
            for direction in (-1.0, 1.0):
                trial = point.copy()
                trial[axis] = np.clip(trial[axis] + direction * step, 0.0, 1.0)
                trial_score = evaluate(trial)
                if trial_score < best_score:
                    best_point, best_score = trial, trial_score
        if best_score < score:
            point, score = best_point, best_score
        else:
            step *= 0.5
    converged = step <= tolerance_fraction and score[0] == 0 and math.isfinite(score[1])
    covariance = None
    if estimate_covariance and converged:
        h = max(10 * tolerance_fraction, 1e-3)
        if np.all(point >= h) and np.all(point <= 1.0 - h):
            size = len(names)
            hessian = np.zeros((size, size))
            for i in range(size):
                di = np.zeros(size)
                di[i] = h
                hessian[i, i] = (evaluate(point + di)[1] - 2 * score[1] + evaluate(point - di)[1]) / h**2
                for j in range(i):
                    dj = np.zeros(size)
                    dj[j] = h
                    value = (evaluate(point + di + dj)[1] - evaluate(point + di - dj)[1]
                             - evaluate(point - di + dj)[1] + evaluate(point - di - dj)[1]) / (4 * h**2)
                    hessian[i, j] = hessian[j, i] = value
            if np.all(np.isfinite(hessian)):
                try:
                    np.linalg.cholesky(hessian)
                    covariance = 2 * np.linalg.inv(hessian) * width[:, None] * width[None, :]
                except np.linalg.LinAlgError:
                    pass
    successful = [r for r in results.values() if r.status == "ok" and r.fit is not None]
    best = min(successful, key=lambda r: r.fit.chi2) if successful else None
    return ParameterFit(best, names, covariance, converged, tuple(results.values()))


@dataclass(frozen=True)
class ProfileInterval:
    lower: float
    upper: float
    lower_limited: bool
    upper_limited: bool


def profile_intervals(
    values: ArrayLike, chi2: ArrayLike, *, delta_chi2: float = 1.0,
) -> tuple[ProfileInterval, ...]:
    """Linearly interpolate all grid intervals within delta chi² of the minimum.

    Nonfinite scores break the profile and mark the adjacent interval as
    limited. This is a grid estimate and does not establish a confidence level
    without a likelihood model.
    """
    x = np.asarray(values, dtype=float)
    y = np.asarray(chi2, dtype=float)
    delta = _number(delta_chi2, "delta_chi2")
    if (x.ndim != 1 or x.shape != y.shape or x.size < 2 or not np.all(np.isfinite(x))
            or np.any(np.diff(x) <= 0) or not np.any(np.isfinite(y)) or delta <= 0):
        raise ValueError("profile needs increasing values, finite scores and positive delta_chi2")
    threshold = float(np.min(y[np.isfinite(y)]) + delta)
    result = []
    i = 0
    while i < x.size:
        if not np.isfinite(y[i]) or y[i] > threshold:
            i += 1
            continue
        start = i
        while i + 1 < x.size and np.isfinite(y[i + 1]) and y[i + 1] <= threshold:
            i += 1
        end = i
        lower_limited = start == 0 or not np.isfinite(y[start - 1])
        upper_limited = end == x.size - 1 or not np.isfinite(y[end + 1])
        lower = x[start] if lower_limited else np.interp(threshold, [y[start], y[start - 1]], [x[start], x[start - 1]])
        upper = x[end] if upper_limited else np.interp(threshold, [y[end], y[end + 1]], [x[end], x[end + 1]])
        result.append(ProfileInterval(float(lower), float(upper), bool(lower_limited), bool(upper_limited)))
        i += 1
    return tuple(result)


@dataclass(frozen=True)
class EnergyEvaluation:
    energy_j_per_m2: float
    converged: bool = True
    stable: bool = True


@dataclass(frozen=True)
class PeriodTrial:
    period_m: float
    energy_j_per_m2: float | None
    error: str | None


@dataclass(frozen=True)
class PeriodOptimization:
    period_m: float
    energy_j_per_m2: float
    standard_error_m: float | None
    boundary_minimum: bool
    converged: bool
    trials: tuple[PeriodTrial, ...]


def optimize_period(
    energy: Callable[[float], float | EnergyEvaluation],
    bounds_m: tuple[float, float],
    *,
    coarse_samples: int = 9,
    relative_tolerance: float = 1e-4,
    max_iterations: int = 80,
    energy_uncertainty_j_per_m2: float | None = None,
) -> PeriodOptimization:
    """Minimize relaxed energy per area using a coarse grid and bounded search.

    The callback must re-relax the texture at each period. Failed or unstable
    trials are recorded and excluded. An optional energy uncertainty gives a
    local quadratic estimate from delta E = sigma_E. A boundary minimum or
    nonpositive curvature has no symmetric uncertainty estimate.
    """
    lo, hi = (_number(v, "period bound") for v in bounds_m)
    tol = _number(relative_tolerance, "relative_tolerance")
    if (not 0 < lo < hi or not 0 < tol < 1 or isinstance(coarse_samples, bool)
            or not isinstance(coarse_samples, int) or coarse_samples < 3
            or isinstance(max_iterations, bool) or not isinstance(max_iterations, int) or max_iterations < 1):
        raise ValueError("invalid period bounds or search controls")
    if energy_uncertainty_j_per_m2 is not None:
        energy_uncertainty_j_per_m2 = _number(energy_uncertainty_j_per_m2, "energy uncertainty")
        if energy_uncertainty_j_per_m2 <= 0:
            raise ValueError("energy uncertainty must be positive")
    trials: dict[float, PeriodTrial] = {}

    def evaluate(period: float) -> float:
        if period not in trials:
            try:
                value = energy(period)
                if isinstance(value, EnergyEvaluation):
                    if not value.converged or not value.stable:
                        raise ValueError("relaxation is unstable or not converged")
                    value = value.energy_j_per_m2
                value = _number(value, "energy_j_per_m2")
                trials[period] = PeriodTrial(period, value, None)
            except (ValueError, RuntimeError, ArithmeticError, np.linalg.LinAlgError, OSError) as error:
                trials[period] = PeriodTrial(period, None, str(error))
        result = trials[period].energy_j_per_m2
        return math.inf if result is None else result

    grid = np.linspace(lo, hi, coarse_samples).tolist()
    scores = [evaluate(x) for x in grid]
    best = int(np.argmin(scores))
    if not math.isfinite(scores[best]):
        raise ValueError("all coarse period evaluations failed")
    a, b = grid[max(0, best - 1)], grid[min(coarse_samples - 1, best + 1)]
    ratio = (math.sqrt(5.0) - 1.0) / 2.0
    c, d = b - ratio * (b - a), a + ratio * (b - a)
    fc, fd = evaluate(c), evaluate(d)
    for _ in range(max_iterations):
        if b - a <= tol * (a + b) / 2.0:
            break
        if fc <= fd:
            b, d, fd = d, c, fc
            c = b - ratio * (b - a)
            fc = evaluate(c)
        else:
            a, c, fc = c, d, fd
            d = a + ratio * (b - a)
            fd = evaluate(d)
    bracket_converged = b - a <= tol * (a + b) / 2.0
    best_trial = min((t for t in trials.values() if t.energy_j_per_m2 is not None),
                     key=lambda t: t.energy_j_per_m2)
    x = best_trial.period_m
    converged = bracket_converged and a <= x <= b
    boundary = x == lo or x == hi
    error_m = None
    if energy_uncertainty_j_per_m2 is not None and not boundary:
        h = min((hi - lo) / (coarse_samples - 1) / 4.0, x - lo, hi - x)
        if h > 0:
            left, right = evaluate(x - h), evaluate(x + h)
            curvature = (left - 2 * best_trial.energy_j_per_m2 + right) / (h * h)
            if math.isfinite(curvature) and curvature > 0:
                error_m = math.sqrt(2 * energy_uncertainty_j_per_m2 / curvature)
    return PeriodOptimization(
        x, best_trial.energy_j_per_m2, error_m, boundary, converged,
        tuple(sorted(trials.values(), key=lambda t: t.period_m)),
    )
