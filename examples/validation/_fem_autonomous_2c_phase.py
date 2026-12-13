"""Independent time-translation check for the five finite DC examples.

The samples in these fixtures have a simple, separated phase eigenline.
The exact fold and disconnected oscillators need a different rank test.
Use the original Hill matrix throughout, even for an almost exact tangent.
"""

from __future__ import annotations

import numpy as np

if __package__:
    from . import check_fem_autonomous_2c as llgs
    from ._fem_hill_subspaces import compare_hill_bands
else:
    import check_fem_autonomous_2c as llgs
    from _fem_hill_subspaces import compare_hill_bands


def _phase_line(matrix, tangent, spectrum=None):
    """Check the direction itself, independently of a near-zero eigenvalue."""
    length = np.linalg.norm(tangent)
    llgs.require(np.isfinite(length) and length > 0.0, "missing phase velocity")
    unit = tangent / length
    defect = np.linalg.norm(matrix @ unit)
    llgs.require(defect <= 1e-8, "physical phase tangent fails the original Hill equation")
    roots, vectors = np.linalg.eig(matrix) if spectrum is None else spectrum
    first, second = np.argsort(abs(roots))[:2]
    llgs.require(
        abs(roots[first]) <= 1e-8 < abs(roots[second]),
        "fixture requires a single resolved phase line",
    )
    mode = vectors[:, first] / np.linalg.norm(vectors[:, first])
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
    def rhs(probe):
        field = llgs.field(probe, exchange, hk, hx)
        return llgs.gilbert(probe, field, current, sot)[0]

    return compare_hill_bands(frames, omega, analysis, rhs, phase_check=_phase_line)
