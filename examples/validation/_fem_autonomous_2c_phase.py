"""Independent time-translation check for the five finite DC examples.

The samples in these fixtures have a simple, separated phase eigenline.
The exact fold and disconnected oscillators need a different rank test.
Use the original Hill matrix throughout, even for an almost exact tangent.
"""

from __future__ import annotations

import math

import numpy as np

if __package__:
    from . import check_fem_autonomous_2c as llgs
else:
    import check_fem_autonomous_2c as llgs


def _dot(x, y):
    return np.sum(x * y, axis=-1, keepdims=True)


def _unit(v):
    lengths = np.linalg.norm(v, axis=-1, keepdims=True)
    llgs.require(np.all(lengths > 1e-14), "singular transported phase frame")
    return v / lengths


def _periodic_frame(m):
    """Transport a tangent basis along the orbit, then remove its holonomy."""
    count = len(m)
    axis = np.eye(3)[np.argmin(np.abs(m[0]), axis=-1)]
    path = [_unit(axis - _dot(axis, m[0]) * m[0])]
    for a, b in zip(m, np.roll(m, -1, axis=0), strict=True):
        denominator = 1.0 + _dot(a, b)
        llgs.require(np.all(denominator > 1e-12), "antipodal spins in phase transport")
        path.append(_unit(path[-1] - _dot(path[-1], b) * (a + b) / denominator))
    angle = np.arctan2(
        _dot(m[0], np.cross(path[-1], path[0])), _dot(path[-1], path[0])
    )
    theta = np.arange(count)[:, None, None] * angle[None] / count
    e1 = np.cos(theta) * path[:-1] + np.sin(theta) * np.cross(m, path[:-1])
    e1 = _unit(e1 - _dot(e1, m) * m)
    return np.stack((e1, _unit(np.cross(m, e1))), axis=-1)


def _phase_line(matrix, tangent):
    """Check the direction itself, independently of a near-zero eigenvalue."""
    length = np.linalg.norm(tangent)
    llgs.require(np.isfinite(length) and length > 0.0, "missing phase velocity")
    unit = tangent / length
    defect = np.linalg.norm(matrix @ unit)
    llgs.require(defect <= 1e-8, "physical phase tangent fails the original Hill equation")
    roots, vectors = np.linalg.eig(matrix)
    first, second = np.argsort(abs(roots))[:2]
    llgs.require(
        abs(roots[first]) <= 1e-8 < abs(roots[second]),
        "fixture requires a single resolved phase line",
    )
    mode = vectors[:, first]
    mode /= np.linalg.norm(mode)
    sine = np.linalg.norm(unit - mode * np.vdot(mode, unit))
    llgs.require(sine <= 1e-8, "neutral mode does not span the physical phase direction")
    residual = np.linalg.norm(matrix @ mode - roots[first] * mode)
    llgs.require(residual <= 1e-8, "independent phase eigenpair residual is too large")
    return {
        "relative_tangent_residual": float(defect),
        "projection_error": float(sine),
        "relative_eigenpair_residual": float(residual),
        "phase_rate_over_omega": float(abs(roots[first])),
        "nearest_other_rate_over_omega": float(abs(roots[second])),
        "backward_error": float(defect / np.linalg.norm(matrix)),
    }


def phase_directions(frames, omega, current, sot, hk, exchange, hx, analysis):
    """Build both finite sections from saved Cartesian spins and complex-step LLGS."""
    count, spins, _ = frames.shape
    phases = analysis["operator_phase_count"]
    harmonics = analysis["hill_harmonics"]
    llgs.require(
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
    field = llgs.field(probe, exchange, hk, hx)
    velocity_jvp = llgs.gilbert(probe, field, current, sot)[0].imag / step
    slopes = velocity_jvp.reshape(phases, dof, 3 * spins).transpose(0, 2, 1)
    generator = (adjoint @ slopes) / omega - connection
    blocks = np.fft.fft(generator, axis=0) / phases

    report = []
    for k in (harmonics, harmonics + 1):
        axis = np.arange(-k, k + 1)
        matrix = blocks[np.subtract.outer(axis, axis)].transpose(0, 2, 1, 3)
        matrix = matrix.reshape(len(axis) * dof, -1)
        matrix -= 1j * np.diag(np.repeat(axis, dof))
        vector = transformed[axis].ravel()
        line = _phase_line(matrix, vector)
        loss = abs(np.linalg.norm(vector) ** 2 / np.linalg.norm(transformed) ** 2 - 1.0)
        llgs.require(loss <= 1e-8, "phase velocity lost outside the retained band")
        report.append({"harmonics": k, "band_loss": float(loss), **line})
    return report
