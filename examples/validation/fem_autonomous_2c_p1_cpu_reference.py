"""Reference 2C on a two-tetrahedron P1 mesh with independent time closure."""

# %% Assemble the magnetic P1 operators and a signed CPP torque
import json

import numpy as np
from scipy.integrate import solve_ivp

from fullmag.analysis.nonlinear_autonomous_oscillators import solve_autonomous_current_orbit

# Match the constants used by the native FEM CPP v2 and prescribed SOT kernels.
MU0 = 1.2566370614359173e-6
HBAR = 1.054571817e-34
ELEMENTARY_CHARGE = 1.602176634e-19
MS = 8.0e5
AEX = 1.3e-11
GAMMA = 2.211e5
ALPHA = 0.018
THICKNESS = 2.0e-9
POLARIZATION = 0.4
LAMBDA_SQUARED = 4.0
H_K = 4.0e4
BIAS = np.array([59_970.0, 60_060.0, 60_010.0, 60_000.0, 59_930.0])
POLARIZER = np.array([0.0, 0.0, -1.0])


def p1_operators() -> tuple[np.ndarray, np.ndarray]:
    """Ordinary P1 gradient form and lumped tetrahedral nodal volumes."""
    xyz = 24e-9 * np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [-1, 0, 0]])
    cells = ((0, 1, 2, 3), (0, 2, 4, 3))
    stiffness = np.zeros((len(xyz), len(xyz)))
    volumes = np.zeros(len(xyz))
    for tetrahedron in cells:
        indexes = np.array(tetrahedron)
        coordinates = xyz[indexes]
        edges = coordinates[1:] - coordinates[0]
        inverse_map = np.linalg.inv(edges)
        gradients = np.vstack((-inverse_map.sum(axis=1), inverse_map.T))
        element_volume = abs(np.linalg.det(edges)) / 6.0
        stiffness[np.ix_(indexes, indexes)] += element_volume * (gradients @ gradients.T)
        volumes[indexes] += element_volume / 4.0
    return -(2.0 * AEX / (MU0 * MS)) * stiffness / volumes[:, None], volumes


def _efficiency(m: np.ndarray) -> np.ndarray:
    return POLARIZATION * LAMBDA_SQUARED / (
        LAMBDA_SQUARED + 1.0 + (LAMBDA_SQUARED - 1.0) * (m @ POLARIZER)
    )


def cpp_torque(m, signed_current, alpha, gamma, _phase):
    coefficient = signed_current * HBAR * gamma / (ELEMENTARY_CHARGE * MU0 * MS * THICKNESS)
    cross_p = np.cross(m, POLARIZER)
    return (coefficient * _efficiency(m) / (1.0 + alpha**2))[..., None] * (
        np.cross(m, cross_p) - alpha[..., None] * cross_p
    )


# %% Solve full LLGS at one signed current and integrate a full period independently
def check_fem_p1_autonomous_orbit() -> dict[str, float]:
    exchange, spin_volumes = p1_operators()
    spins = len(spin_volumes)
    alpha = np.full(spins, ALPHA)
    reference = np.broadcast_to([0.0, 0.0, 1.0], (spins, 3))
    cone = np.pi / 6.0
    phase = np.linspace(0.0, 2.0 * np.pi, 48, endpoint=False)
    initial_cone = np.column_stack((
        np.sin(cone) * np.cos(phase), np.sin(cone) * np.sin(phase),
        np.full_like(phase, np.cos(cone)),
    ))
    seed = np.repeat(initial_cone[:, None, :], spins, axis=1)
    h_z = float(np.average(BIAS, weights=spin_volumes)) + H_K * np.cos(cone)
    nominal_current = (
        -ALPHA * ELEMENTARY_CHARGE * MU0 * MS * THICKNESS * h_z
        / (HBAR * float(_efficiency(initial_cone[0])))
    )

    def effective_field(m, _phase):
        return np.einsum("ij,...jk->...ik", exchange, m) + (
            BIAS + H_K * m[..., 2]
        )[..., None] * reference

    orbit = solve_autonomous_current_orbit(
        effective_field, cpp_torque, seed_m=seed, reference_m=reference,
        gamma0_m_per_a_s=GAMMA, alpha=alpha, current_density_a_per_m2=nominal_current,
        frequency_seed_rad_s=0.98 * GAMMA * h_z,
        saturation_magnetization_a_per_m=MS, spin_volumes_m3=spin_volumes,
        harmonics=3,
    )
    omega = orbit.angular_frequency_rad_s
    time_phases = np.linspace(0.0, 2.0 * np.pi, 129)
    samples = orbit.magnetization(time_phases)

    def explicit_phase_rhs(phase_at_time, flat_m):
        m = flat_m.reshape(spins, 3)
        field = effective_field(m, phase_at_time)
        # Invert the Gilbert operator directly using the precession and CPP
        # torque, independent of the HBM coordinates and torque mixing.
        torque_scale = nominal_current * HBAR * GAMMA / (
            ELEMENTARY_CHARGE * MU0 * MS * THICKNESS
        )
        torque = -GAMMA * np.cross(m, field) + (
            torque_scale * _efficiency(m)
        )[:, None] * (m * (m @ POLARIZER)[:, None] - POLARIZER)
        velocity = (torque + alpha[:, None] * np.cross(m, torque)) / (1 + alpha[:, None]**2)
        return velocity.ravel() / omega

    integration = solve_ivp(
        explicit_phase_rhs, (0.0, 2.0 * np.pi), samples[0].ravel(),
        t_eval=time_phases, method="DOP853", rtol=1e-12, atol=1e-14,
    )
    if not integration.success:
        raise RuntimeError(integration.message)
    independent_samples = integration.y.T.reshape(samples.shape)
    closure_error = float(np.max(np.linalg.norm(independent_samples - samples, axis=-1)))
    spatial_variation = float(np.max(np.ptp(samples, axis=1)))
    if closure_error >= 2.0e-8 or spatial_variation <= 1.0e-6:
        raise RuntimeError(f"P1-orbit validation failed: {closure_error=}, {spatial_variation=}")
    return {
        "angular_frequency_rad_s": omega,
        "current_density_a_per_m2": nominal_current,
        "relative_llgs_residual": orbit.relative_llgs_residual,
        "relative_power_imbalance": orbit.relative_power_imbalance,
        "full_orbit_integration_error": closure_error,
        "magnetization_spatial_variation": spatial_variation,
    }


if __name__ == "__main__":
    print(json.dumps(check_fem_p1_autonomous_orbit(), indent=2))
