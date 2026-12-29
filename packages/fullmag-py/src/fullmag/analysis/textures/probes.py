"""Multi-plane waveguide spin-wave cross-section probes and branch projection (Task 14).

Preserves full transverse cross-section profiles across FDM cell centers and FEM P1
quadrature nodes so antisymmetric and higher-order transverse waveguide branches are
never erased by premature transverse averaging.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass
import math
from typing import Literal

import numpy as np
from numpy.typing import NDArray


ProbeSide = Literal["left", "right"]
TransverseBoundaryKind = Literal["free", "pinned"]


@dataclass(frozen=True)
class CrossSectionProbeV1:
    """One synchronized planar cross-section probe recording m(t, y) and weights."""

    probe_id: str
    position_s_m: float
    transverse_coords_m: NDArray[np.float64]
    quadrature_weights_m: NDArray[np.float64]
    times_s: NDArray[np.float64]
    magnetization: NDArray[np.float64]
    equilibrium_m: NDArray[np.float64] | None = None
    h_drive: NDArray[np.float64] | None = None
    side: ProbeSide = "left"
    normal_unit: tuple[float, float, float] = (1.0, 0.0, 0.0)

    def __post_init__(self) -> None:
        y = np.asarray(self.transverse_coords_m, dtype=np.float64)
        w = np.asarray(self.quadrature_weights_m, dtype=np.float64)
        t = np.asarray(self.times_s, dtype=np.float64)
        m = np.asarray(self.magnetization, dtype=np.float64)
        if y.ndim != 1 or w.shape != y.shape or y.size == 0:
            raise ValueError("transverse_coords_m and quadrature_weights_m must be matching 1D arrays")
        if np.any(w <= 0.0):
            raise ValueError("quadrature_weights_m must be strictly positive")
        if t.ndim != 1 or t.size < 2 or np.any(np.diff(t) <= 0.0):
            raise ValueError("times_s must be strictly increasing with at least 2 samples")
        if m.shape[0] != t.size or m.shape[1] != y.size:
            raise ValueError("magnetization leading dimensions must match (Nt, N_transverse)")
        if self.h_drive is not None:
            hd = np.asarray(self.h_drive, dtype=np.float64)
            if hd.shape[0] != t.size:
                raise ValueError("h_drive must share the exact times_s clock with magnetization")


@dataclass(frozen=True)
class WaveguideProbeSetV1:
    """Upstream and downstream cross-section arrays sharing a common measurement clock."""

    left_probes: tuple[CrossSectionProbeV1, ...]
    right_probes: tuple[CrossSectionProbeV1, ...]

    def __post_init__(self) -> None:
        all_p = self.left_probes + self.right_probes
        if not all_p:
            raise ValueError("WaveguideProbeSetV1 requires at least one probe")
        ref_t = all_p[0].times_s
        for p in all_p[1:]:
            if p.times_s.shape != ref_t.shape or not np.allclose(p.times_s, ref_t, rtol=0.0, atol=1.0e-18):
                raise ValueError("All waveguide probes must share an identical synchronized clock")


@dataclass(frozen=True)
class ProbeFluctuationResult:
    """Equilibrium-subtracted dynamic spin-wave fluctuation delta_m(t, y) on a cross-section."""

    probe_id: str
    position_s_m: float
    times_s: NDArray[np.float64]
    transverse_coords_m: NDArray[np.float64]
    quadrature_weights_m: NDArray[np.float64]
    delta_m: NDArray[np.float64]
    component: str


@dataclass(frozen=True)
class TransverseModeTimeSeries:
    """Quadrature-projected time series a_b(t) of transverse waveguide branches."""

    probe_id: str
    position_s_m: float
    times_s: NDArray[np.float64]
    branch_ids: tuple[str, ...]
    mode_profiles: NDArray[np.float64]
    branch_signals: NDArray[np.float64]


def subtract_probe_equilibrium(
    probe: CrossSectionProbeV1,
    *,
    equilibrium_m: NDArray[np.floating] | None = None,
    component: Literal["x", "y", "z", "tangent_1", "tangent_2", "vector"] = "x",
) -> ProbeFluctuationResult:
    """Subtract matched static equilibrium profile m_0(y) from dynamic cross-section data."""
    m_dyn = np.asarray(probe.magnetization, dtype=np.float64)
    eq_src = equilibrium_m if equilibrium_m is not None else probe.equilibrium_m
    if eq_src is None:
        raise ValueError(
            f"Probe {probe.probe_id!r} requires an explicit equilibrium_m profile "
            "(from relaxed state or W0 baseline) before directional wave extraction."
        )
    eq = np.asarray(eq_src, dtype=np.float64)
    expected_eq_shape = m_dyn.shape[1:]
    if eq.shape != expected_eq_shape or not np.all(np.isfinite(eq)):
        raise ValueError(
            f"Incompatible equilibrium_m shape {eq.shape}; expected {expected_eq_shape}"
        )

    diff = m_dyn - eq[None, ...]
    if diff.ndim == 2:
        out = diff
        comp_label = "scalar"
    else:
        if component == "x":
            out = diff[:, :, 0]
        elif component == "y":
            out = diff[:, :, 1]
        elif component == "z":
            out = diff[:, :, 2]
        elif component in ("tangent_1", "tangent_2"):
            # Orthonormal basis orthogonal to local unit m_0(y)
            norms = np.linalg.norm(eq, axis=-1, keepdims=True)
            if np.any(norms <= 1.0e-12):
                raise ValueError("equilibrium_m contains zero-norm vectors")
            m0_hat = eq / norms
            ref = np.zeros_like(m0_hat)
            use_x = np.abs(m0_hat[:, 2]) >= 0.9
            ref[use_x, 0] = 1.0
            ref[~use_x, 2] = 1.0
            e1 = np.cross(ref, m0_hat)
            e1 /= np.linalg.norm(e1, axis=-1, keepdims=True)
            e2 = np.cross(m0_hat, e1)
            basis = e1 if component == "tangent_1" else e2
            out = np.einsum("tyc,yc->ty", diff, basis)
        elif component == "vector":
            out = diff
        else:
            raise ValueError(f"Unsupported component {component!r}")
        comp_label = component

    return ProbeFluctuationResult(
        probe_id=probe.probe_id,
        position_s_m=probe.position_s_m,
        times_s=probe.times_s,
        transverse_coords_m=probe.transverse_coords_m,
        quadrature_weights_m=probe.quadrature_weights_m,
        delta_m=out,
        component=comp_label,
    )


def build_analytic_transverse_basis(
    transverse_coords_m: NDArray[np.floating],
    *,
    n_modes: int,
    waveguide_width_m: float | None = None,
    origin_y_m: float | None = None,
    boundary_condition: TransverseBoundaryKind = "free",
) -> NDArray[np.float64]:
    """Construct L2-normalized transverse waveguide width eigenfunctions Phi_b(y)."""
    if n_modes < 1:
        raise ValueError("n_modes must be >= 1")
    y = np.asarray(transverse_coords_m, dtype=np.float64)
    if waveguide_width_m is None:
        dy_est = float(np.median(np.diff(np.sort(y)))) if y.size >= 2 else 1.0
        y0 = float(np.min(y) - 0.5 * dy_est) if origin_y_m is None else float(origin_y_m)
        width = float(np.max(y) - np.min(y) + dy_est)
    else:
        width = float(waveguide_width_m)
        y0 = 0.0 if origin_y_m is None else float(origin_y_m)
    if width <= 0.0:
        raise ValueError("waveguide_width_m must be positive")

    eta = (y - y0) / width
    basis = np.empty((n_modes, y.size), dtype=np.float64)
    for b in range(n_modes):
        if boundary_condition == "free":
            if b == 0:
                basis[b] = np.full(y.size, 1.0 / math.sqrt(width), dtype=np.float64)
            else:
                basis[b] = math.sqrt(2.0 / width) * np.cos(b * math.pi * eta)
        elif boundary_condition == "pinned":
            basis[b] = math.sqrt(2.0 / width) * np.sin((b + 1) * math.pi * eta)
        else:
            raise ValueError(f"Unsupported boundary_condition {boundary_condition!r}")
    return basis


def project_transverse_modes(
    fluctuation: ProbeFluctuationResult,
    *,
    mode_profiles: NDArray[np.floating] | None = None,
    branch_ids: Sequence[str] | None = None,
    n_modes: int = 2,
    waveguide_width_m: float | None = None,
    origin_y_m: float | None = None,
    boundary_condition: TransverseBoundaryKind = "free",
) -> TransverseModeTimeSeries:
    """Project cross-section delta_m(t, y) onto transverse modes using quadrature weights."""
    dm = fluctuation.delta_m
    if dm.ndim != 2:
        raise ValueError("project_transverse_modes expects a scalar component delta_m of shape (Nt, Ny)")

    if mode_profiles is not None:
        profiles = np.asarray(mode_profiles, dtype=np.float64)
        if profiles.ndim != 2 or profiles.shape[1] != dm.shape[1]:
            raise ValueError("mode_profiles must have shape (N_branches, N_transverse)")
    else:
        profiles = build_analytic_transverse_basis(
            fluctuation.transverse_coords_m,
            n_modes=n_modes,
            waveguide_width_m=waveguide_width_m,
            origin_y_m=origin_y_m,
            boundary_condition=boundary_condition,
        )

    nb = len(profiles)
    b_ids = tuple(branch_ids) if branch_ids is not None else tuple(f"n{b}" for b in range(nb))
    if len(b_ids) != nb:
        raise ValueError("branch_ids length must match mode_profiles count")

    w = fluctuation.quadrature_weights_m
    # Solve weighted Gram system G c(t) = <Phi_b, delta_m(t)>_w so discrete quadrature is exact!
    gram = (profiles * w[None, :]) @ profiles.T  # (Nb, Nb)
    rhs = (dm * w[None, :]) @ profiles.T  # (Nt, Nb)
    signals = np.linalg.solve(gram, rhs.T).T

    return TransverseModeTimeSeries(
        probe_id=fluctuation.probe_id,
        position_s_m=fluctuation.position_s_m,
        times_s=fluctuation.times_s,
        branch_ids=b_ids,
        mode_profiles=profiles,
        branch_signals=signals,
    )
