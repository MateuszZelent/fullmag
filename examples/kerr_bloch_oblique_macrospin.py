"""Compute an isolated-mode Kerr coefficient for an oblique-Ku1 macrospin."""

import numpy as np

from fullmag.analysis.kerr_bloch import (
    MU0,
    QuadraticMicromagneticModel,
    compute_kerr_bloch,
)


def main() -> None:
    """Run the CPU reference model and print its three Kerr channels."""
    saturation_magnetization_a_per_m = 4.0e5
    volume_m3 = 1.0e-24
    gamma0_m_per_a_s = 2.21e5
    ku1_j_per_m3 = 2.0e5
    easy_axis_angle_rad = 0.52
    bias_z_a_per_m = 9.0e5
    bias_x_a_per_m = (
        -2.0 * ku1_j_per_m3 * np.sin(easy_axis_angle_rad)
        * np.cos(easy_axis_angle_rad)
        / (MU0 * saturation_magnetization_a_per_m)
    )

    model = QuadraticMicromagneticModel(
        saturation_magnetization_a_per_m=saturation_magnetization_a_per_m,
        volume_m3=volume_m3,
        gamma0_m_per_a_s=gamma0_m_per_a_s,
        bias_field_a_per_m=[bias_x_a_per_m, 0.0, bias_z_a_per_m],
        exchange_stiffness_j_per_m=1.2e-11,
        uniaxial_anisotropy_j_per_m3=ku1_j_per_m3,
        easy_axis=[
            np.sin(easy_axis_angle_rad), 0.0, np.cos(easy_axis_angle_rad),
        ],
    )

    k_rad_per_m = 3.0e7
    result = compute_kerr_bloch(
        model, equilibrium_m=[0.0, 0.0, 1.0], k_rad_per_m=k_rad_per_m,
    )
    precession_angle_rad = np.deg2rad(8.0)
    action = result.action_for_cone(precession_angle_rad)

    print(f"k = {result.k_rad_per_m:.6e} rad/m")
    print(f"omega0 = {result.angular_frequency_rad_s:.9e} rad/s")
    print(f"p(8 deg) = {action:.9e}")
    print(f"Delta omega = {result.kerr_coefficient_rad_s * action:.9e} rad/s")
    print(f"N direct = {result.direct_kerr_rad_s:.9e} rad/s")
    print(f"N DC = {result.dc_kerr_rad_s:.9e} rad/s")
    print(f"N 2omega = {result.second_harmonic_kerr_rad_s:.9e} rad/s")
    print(f"DC relative residual = {result.dc_relative_residual:.3e}")
    print(f"2k relative residual = {result.second_harmonic_relative_residual:.3e}")


if __name__ == "__main__":
    main()
