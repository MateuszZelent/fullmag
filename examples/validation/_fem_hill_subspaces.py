"""Independent finite Hill replay for the Larmor and DC P1 benchmark fixtures."""

from __future__ import annotations

import math

import numpy as np
from scipy.optimize import linear_sum_assignment


def require(condition, message):
    if not condition:
        raise ValueError(message)


def _dot(x, y):
    return np.sum(x * y, axis=-1, keepdims=True)


def _unit(v):
    lengths = np.linalg.norm(v, axis=-1, keepdims=True)
    require(np.all(lengths > 1e-14), "singular transported phase frame")
    return v / lengths


def _periodic_frame(m):
    """Transport a tangent basis along the orbit, then remove its holonomy."""
    count = len(m)
    axis = np.eye(3)[np.argmin(np.abs(m[0]), axis=-1)]
    path = [_unit(axis - _dot(axis, m[0]) * m[0])]
    for a, b in zip(m, np.roll(m, -1, axis=0), strict=True):
        denominator = 1.0 + _dot(a, b)
        require(np.all(denominator > 1e-12), "antipodal spins in phase transport")
        path.append(_unit(path[-1] - _dot(path[-1], b) * (a + b) / denominator))
    angle = np.arctan2(
        _dot(m[0], np.cross(path[-1], path[0])), _dot(path[-1], path[0])
    )
    theta = np.arange(count)[:, None, None] * angle[None] / count
    e1 = np.cos(theta) * path[:-1] + np.sin(theta) * np.cross(m, path[:-1])
    e1 = _unit(e1 - _dot(e1, m) * m)
    return np.stack((e1, _unit(np.cross(m, e1))), axis=-1)


def _folded_distance(delta):
    return np.hypot(delta.real, delta.imag - np.rint(delta.imag))


def _assignment(left, right):
    """Match physical exponents in units of omega without reusing a replica."""
    distance = _folded_distance(left[:, None] - right[None, :])
    require(np.all(np.isfinite(distance)), "nonfinite independent Hill spectrum")
    rows, cols = linear_sum_assignment(distance)
    require(
        len(rows) == len(left) > 0 and np.all(distance[rows, cols] <= 1e-8),
        "cannot match all exponents of the independent Hill spectrum",
    )
    return cols, float(np.max(distance[rows, cols]))


def _centered_modes(roots, vectors, axis, dof, omega, analysis, neutral_pair):
    """Select exactly one representative per physical direction in these fixtures."""
    moments = np.repeat(axis, dof) @ np.abs(vectors) ** 2
    keep = np.abs(moments) < 0.5 - 1e-8
    if neutral_pair:
        # Arbitrary rotations inside the Larmor doublet change centroids.
        central = np.abs(roots) <= 1e-8
        require(np.count_nonzero(central) == 2, "missing the neutral Larmor doublet")
        neutral = _folded_distance(roots) <= 1e-8
        keep = (keep & ~neutral) | central
        moments = moments[~neutral]
    require(
        np.count_nonzero(keep) == dof and np.all(abs(abs(moments) - 0.5) > 1e-8),
        "fixture requires one interior representative per physical direction",
    )
    values = roots[keep]
    rates = np.array([complex(*q) for q in analysis["exponents_per_s"]]) / omega
    multipliers = np.array([complex(*q) for q in analysis["multipliers"]])
    require(len(rates) == len(multipliers), "different independent spectrum counts")
    indices, rate_error = _assignment(rates, values)
    error = float(np.max(np.abs(np.exp(math.tau * values[indices]) - multipliers)))
    require(error <= 1e-8, "multipliers differ from the independent Hill spectrum")
    report = {
        "physical_modes": len(values),
        "published_modes": len(rates),
        "max_rate_error_over_omega": rate_error,
        "max_multiplier_error": error,
    }
    return (values, vectors[:, keep].reshape(len(axis), dof, dof)), report


def _windows(data, ids, center):
    # Sparse keys avoid allocating the empty interval between distant lines.
    values, vectors = data
    k = len(vectors) // 2
    result = []
    for index in ids:
        shift = int(np.rint((values[index] - center).imag))
        result.append({shift + h: vectors[h + k, :, index] for h in range(-k, k + 1)})
    return result, set().union(*(row.keys() for row in result))


def _aligned_basis(columns, slots):
    zero = np.zeros_like(next(iter(columns[0].values())))
    vectors = np.stack(
        [np.concatenate([row.get(h, zero) for h in slots]) for row in columns], axis=1
    )
    power = float(np.min(np.sum(np.abs(vectors) ** 2, axis=0)))
    require(power >= 0.5, "insufficient common support of the Hill modes")
    u, singular, _ = np.linalg.svd(vectors, full_matrices=False)
    require(
        len(singular) == len(columns) and singular[-1] > 1e-6 * singular[0],
        "independent Hill multiplet lost rank",
    )
    return u, power


def _refinement(coarse, fine):
    """Compare every centered subspace by its largest principal angle."""
    a, b = coarse[0], fine[0]
    require(len(a) == len(b), "different physical Hill dimensions")
    order, distance = _assignment(a, b)
    remaining = set(range(len(a)))
    ranks = []
    worst, retained = 0.0, 1.0
    while remaining:
        index = min(remaining)
        j = order[index]
        left = np.flatnonzero(_folded_distance(a - a[index]) <= 1e-8)
        right = np.flatnonzero(_folded_distance(b - b[j]) <= 1e-8)
        require(
            set(left) <= remaining and set(order[left]) == set(right),
            "different Hill multiplicities in the two bands",
        )
        for roots, cluster in ((a, left), (b, right)):
            pairwise = _folded_distance(roots[cluster, None] - roots[None, :])
            require(
                np.all((pairwise <= 1e-8) == (pairwise[0] <= 1e-8)),
                "ambiguous spectral cluster in the independent comparison",
            )
        remaining.difference_update(left)
        ranks.append(len(left))
        x, sx = _windows(coarse, left, a[index])
        y, sy = _windows(fine, right, a[index])
        common = sorted(sx & sy)
        require(common, "no common support of the Hill modes")
        u, px = _aligned_basis(x, common)
        v, py = _aligned_basis(y, common)
        sine = float(np.linalg.norm(v - u @ (u.conj().T @ v), ord=2))
        require(sine <= 1e-8, "Hill polarization changed under refinement")
        retained, worst = min(retained, px, py), max(worst, sine)
    return {
        "ranks": ranks,
        "min_common_power": retained,
        "max_sine": worst,
        "max_rate_delta_over_omega": distance,
    }


def _replicas(exact, spectrum, axis):
    """Match both adjacent temporal copies before reducing modulo i omega."""
    values, coefficients = exact
    roots, eigenvectors = spectrum
    dof = len(values)
    checks = []
    for shift in (-1, 1):
        distances = np.abs((values + 1j * shift)[:, None] - roots)
        rows, columns = linear_sum_assignment(distances)
        require(len(columns) == dof, "incomplete Larmor replica")
        error = float(np.max(distances[rows, columns]))
        require(error <= 1e-8, "wrong unfolded Larmor replica")
        vectors = eigenvectors[:, columns].reshape(len(axis), dof, dof)
        metrics = _refinement((values, coefficients[axis]), (roots[columns], vectors))
        checks.append({"shift": shift, "raw_error_over_omega": error, **metrics})
    return checks


def compare_hill_bands(frames, omega, analysis, rhs, *, phase_check=None, analytic_modes=None):
    """Rebuild the unmodified matrix at each cutoff from a complex-step JVP."""
    require((phase_check is None) != (analytic_modes is None), "select one physical reference")
    count, spins, _ = frames.shape
    phases = analysis["operator_phase_count"]
    harmonics = analysis["hill_harmonics"]
    require(
        phases == (max(count, 4 * (harmonics + 1) + 1) | 1),
        "phase check requires the dealiased collocation grid",
    )
    order = np.fft.fftfreq(count, 1.0 / count)
    phase = np.arange(phases) * math.tau / phases
    basis = np.exp(1j * np.outer(phase, order))
    coefficients = np.fft.fft(frames.reshape(count, -1), axis=0) / count
    m = (basis @ coefficients).real.reshape(phases, spins, 3)
    velocity = ((basis * (1j * order)) @ coefficients).real
    local = _periodic_frame(m)
    dof = 2 * spins
    frame = np.einsum("piab,ij->piajb", local, np.eye(spins)).reshape(phases, 3 * spins, dof)
    tangent = np.einsum("pij,pi->pj", frame, velocity)
    transformed = np.fft.fft(tangent, axis=0)

    frequencies = np.fft.fftfreq(phases, 1.0 / phases)
    derivative = np.fft.ifft(
        np.fft.fft(frame, axis=0) * (1j * frequencies)[:, None, None], axis=0
    ).real
    adjoint = frame.transpose(0, 2, 1)
    connection = adjoint @ derivative
    connection = 0.5 * (connection - connection.transpose(0, 2, 1))
    step = 1e-25
    probe = m[:, None] + 1j * step * adjoint.reshape(phases, dof, spins, 3)
    velocity_jvp = rhs(probe).imag / step
    slopes = velocity_jvp.reshape(phases, dof, 3 * spins).transpose(0, 2, 1)
    generator = (adjoint @ slopes) / omega - connection
    blocks = np.fft.fft(generator, axis=0) / phases

    exact = analytic_modes(m, adjoint) if analytic_modes is not None else None
    bands = []
    report = []
    for k in (harmonics, harmonics + 1):
        axis = np.arange(-k, k + 1)
        matrix = blocks[np.subtract.outer(axis, axis)].transpose(0, 2, 1, 3)
        matrix = matrix.reshape(len(axis) * dof, -1)
        matrix -= 1j * np.diag(np.repeat(axis, dof))
        vector = transformed[axis].ravel()
        spectrum = np.linalg.eig(matrix)
        line = {} if exact is not None else phase_check(matrix, vector, spectrum)
        modes, checked = _centered_modes(
            *spectrum, axis, dof, omega, analysis, neutral_pair=exact is not None
        )
        if exact is not None:
            values, coefficients = exact
            checked["p1"] = _refinement((values, coefficients[axis]), modes)
            checked["replicas"] = _replicas(exact, spectrum, axis)
        bands.append(modes)
        loss = abs(np.linalg.norm(vector) ** 2 / np.linalg.norm(transformed) ** 2 - 1.0)
        require(loss <= 1e-8, "phase velocity lost outside the retained band")
        report.append({"harmonics": k, "band_loss": float(loss), **line, **checked})
    report[-1]["refinement"] = _refinement(*bands)
    return report
