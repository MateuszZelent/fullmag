#!/usr/bin/env python3
"""Run the CPU exact-transfer HBAR NEP reference, without native FEM execution."""
from __future__ import annotations

import math

from fullmag.analysis.hbar_nep import (
    ComplexRectangle,
    HBARHybridOscillatorPencil,
    HBARSHLayer,
    solve_beyn_contour,
)


def main() -> None:
    density = 5170.0
    shear_speed = 3500.0
    thickness = 500.0e-6
    layer = HBARSHLayer(
        density_kg_m3=density,
        shear_speed_m_s=shear_speed,
        thickness_m=thickness,
        kelvin_voigt_time_s=0.0,
        bottom_boundary="free",
    )
    first = layer.unloaded_acoustic_frequency_rad_s(1)
    second = layer.unloaded_acoustic_frequency_rad_s(2)
    coupling = 2.0e-3 * first**2
    pencil = HBARHybridOscillatorPencil(
        layer=layer,
        magnetic_frequency_rad_s=first,
        acoustic_mode_index=1,
        coupling_rad2_s2=coupling,
    )
    half_width = 1.0e-2 * first
    result = solve_beyn_contour(
        pencil.matrix,
        ComplexRectangle(
            first - half_width,
            first + half_width,
            -half_width,
            half_width,
        ),
        quadrature_points=128,
    )
    if len(result.roots) != 2:
        raise RuntimeError(f"expected two hybrid roots, found {len(result.roots)}")

    oracle = sorted(
        (
            math.sqrt(first**2 + coupling),
            math.sqrt(first**2 - coupling),
        )
    )
    print(f"unloaded HBAR spacing: {(second - first) / (2.0 * math.pi):.9f} Hz")
    print("hybrid roots (MHz):")
    for index, root in enumerate(result.roots):
        print(
            f"  {index}: {root.value.real / (2.0 * math.pi * 1.0e6):.12g} "
            f"+ i {root.value.imag / (2.0 * math.pi * 1.0e6):.5g}, "
            f"scaled_residual={root.scaled_residual:.3e}"
        )
    print("independent two-oscillator oracle (MHz):")
    for value in oracle:
        print(f"  {value / (2.0 * math.pi * 1.0e6):.12g}")


if __name__ == "__main__":
    main()
