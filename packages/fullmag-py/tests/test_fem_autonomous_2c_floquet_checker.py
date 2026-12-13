"""Independent LLGS tangent dynamics and acceptance gates for FEM Tier 3."""

import math

import numpy as np
import pytest

from examples.validation.check_fem_autonomous_2c import (
    BIAS,
    current_cpp,
    gilbert,
    sot_solution,
)
from examples.validation.check_fem_autonomous_2c_floquet import (
    check_2c_hill_certificate,
    compare_spectrum,
    reference_spectrum,
    uniform_generator,
)


@pytest.mark.parametrize("sot", [False, True])
def test_cartesian_jacobian_includes_spin_efficiency_and_damping(sot):
    # A probe with three nonzero components moves through both the polar
    # dependence of the Slonczewski efficiency and the Gilbert conversion.
    m = np.array([0.3, -0.5, math.sqrt(0.66)])
    h_k = -4e4 if sot else 4e4
    j = sot_solution()[1] if sot else current_cpp(m[2])
    h = np.array([8e3, 0.0, BIAS + h_k * m[2]])
    rates = np.array([0.0, -7.3e5, -4.7e7])
    trial = np.cross(m, [0.2, 0.3, 0.5])
    observed = uniform_generator(m, h, h_k, j, sot, rates) @ trial
    for value, slope in zip(observed, rates, strict=True):
        dh = slope * trial + np.array([0.0, 0.0, h_k * trial[2]])
        step = 1e-24
        velocity, _ = gilbert(m + 1j * step * trial, h + 1j * step * dh, j, sot)
        np.testing.assert_allclose(
            value, velocity.imag / step, rtol=5.0e-14, atol=5.0e-5
        )


@pytest.mark.parametrize("u,sign", [(0.25, -1), (0.03, 1)])
def test_direct_time_map_and_rotating_frame_agree_on_both_sides_of_the_fold(u, sign):
    # Four distinct exchange modes, each with a two-dimensional tangent space.
    exchange = 1.7e5 * np.array(
        [
            [-1.0, 1.0, 0.0, 0.0],
            [1.0, -2.0, 1.0, 0.0],
            [0.0, 1.0, -2.0, 1.0],
            [0.0, 0.0, 1.0, -1.0],
        ]
    )
    omega, exact, error, leak = reference_spectrum(
        current_cpp(u), False, np.full(4, 4.0e4), exchange, 0.0, u, True
    )
    assert error < 1.0e-8 and leak < 1.0e-8

    def spectrum(values):
        exponents = np.log(values.astype(complex)) * omega / math.tau

        def pairs(x):
            return np.stack((x.real, x.imag), axis=-1).tolist()

        return {
            "analysis": {
                "multipliers": pairs(values),
                "exponents_per_s": pairs(exponents),
                "goldstone_multiplier_distance": float(min(abs(values - 1.0))),
                "max_growth_per_s": max(exponents.real),
                "growth_sign_resolution_per_s": 1.0,
            }
        }

    result = compare_spectrum(spectrum(exact[::-1]), exact, omega)
    assert sign * result["transverse_growth_per_s"] > 1.0e6
    wrong = exact.copy()
    wrong[3] = wrong[2]
    with pytest.raises(ValueError, match="independent spectral solve"):
        compare_spectrum(spectrum(wrong), exact, omega)
    wrong = exact.copy()
    wrong[int(np.argmin(abs(exact - 1.0)))] = 0.99
    with pytest.raises(ValueError, match="neutral phase"):
        compare_spectrum(spectrum(wrong), exact, omega)


def _certificate():
    # A one-second cycle with one neutral direction and seven decaying ones.
    # No time steppers or eigenvalue solvers are involved in this check.
    rates = [-5e-14] + [-0.1 * k for k in range(1, 8)]
    analysis = {
        "multipliers": [[math.exp(rate), 0.0] for rate in rates],
        "exponents_per_s": [[rate, 0.0] for rate in rates],
        "goldstone_multiplier_distance": 1.0 - math.exp(rates[0]),
        "max_growth_per_s": rates[0],
        "growth_sign_resolution_per_s": math.tau * 1.0e-8,
        "leading_exponent_sign": "near_neutral",
        "max_backward_error": 0.0,
        "orbit_relative_gilbert_residual": 0.0,
        "spectrum_refinement_relative_error": 0.0,
        "replica_shift_relative_error": 0.0,
        "maximum_outer_harmonic_fraction": 0.0,
        "hill_harmonics": 3,
        "refinement_hill_harmonics": 4,
        "operator_phase_count": 33,
        "active_node_count": 4,
        "complex_matrix_dimension": 72,
        "field_evaluations": 33 * 17,
    }
    topology = "sha256:" + "d" * 64
    spec = {
        "source_point_index": 0,
        "source_angular_frequency_rad_s": math.tau,
        "source_mesh_topology_fingerprint_v6": topology,
        "source_relative_llg_residual": 1.0e-12,
        "source_relative_llgs_residual": 1.0e-12,
        "spatial_bloch_demag": None,
        "analysis": analysis,
    }
    manifest = {
        "parameters": {
            "orbit_stage_id": "sot_anchor",
            "arc_step_selector": "all",
            "num_exponents": 8,
            "hill_harmonics": 3,
            "goldstone_multiplier_tol": 1.0e-6,
        },
        "source_mesh_topology_fingerprint_v6": topology,
        "sample_count": 1,
        "source_rf_cos_a_per_m": [0.0, 0.0, 0.0],
        "source_rf_sin_a_per_m": [0.0, 0.0, 0.0],
        "fixed_pump_phase_rad": None,
    }
    info = {
        "active_stage_id": "sot_anchor",
        "orbital_phase_rad": {"count": 32},
        "parameters": {"harmonics": 1, "output_phase_count": 32},
    }
    return spec, manifest, info


@pytest.mark.parametrize(
    ("target", "field", "bad"),
    [
        ("analysis", "leading_exponent_sign", "positive"),
        ("analysis", "leading_exponent_sign", "negative"),
        ("analysis", "growth_sign_resolution_per_s", 0.0),
        ("analysis", "goldstone_multiplier_distance", -5e-14),
        ("analysis", "max_backward_error", -1.0),
        ("analysis", "orbit_relative_gilbert_residual", False),
        ("analysis", "spectrum_refinement_relative_error", -1.0),
        ("analysis", "replica_shift_relative_error", -1.0),
        ("analysis", "maximum_outer_harmonic_fraction", -1.0),
        ("analysis", "field_evaluations", 33 * 9),
        ("analysis", "complex_matrix_dimension", 70),
        ("parameters", "hill_harmonics", 4),
        ("parameters", "num_exponents", 1),
        ("parameters", "goldstone_multiplier_tol", 1.0e-15),
        ("parameters", "orbit_stage_id", "cpp_branch"),
        ("parameters", "arc_step_selector", [1]),
        ("record", "source_mesh_topology_fingerprint_v6", "sha256:" + "e" * 64),
        ("record", "source_relative_llg_residual", 0.0),
        ("record", "spatial_bloch_demag", "source_dirichlet_poisson"),
    ],
)
def test_rejects_inconsistent_2c_hill_certificate(target, field, bad):
    spec, manifest, info = _certificate()
    check_2c_hill_certificate(spec, manifest, info, 4)
    data = {"analysis": spec["analysis"], "parameters": manifest["parameters"], "record": spec}
    data[target][field] = bad
    with pytest.raises(ValueError):
        check_2c_hill_certificate(spec, manifest, info, 4)


@pytest.mark.parametrize("phases", [0, 17, 35])
def test_2c_rejects_a_consistent_count_on_the_wrong_phase_grid(phases):
    spec, manifest, info = _certificate()
    spec["analysis"].update(operator_phase_count=phases, field_evaluations=phases * 17)
    with pytest.raises(ValueError, match="Hill"):
        check_2c_hill_certificate(spec, manifest, info, 4)


@pytest.mark.parametrize("selector", ["all", "last", [0]])
def test_single_2c_anchor_accepts_equivalent_selections(selector):
    spec, manifest, info = _certificate()
    manifest["parameters"]["arc_step_selector"] = selector
    check_2c_hill_certificate(spec, manifest, info, 4)


@pytest.mark.parametrize("issue", ["missing_topology", "source_band", "saved_phases", "rf", "phase"])
def test_2c_spectrum_must_represent_the_unforced_source(issue):
    spec, manifest, info = _certificate()
    if issue == "missing_topology":
        spec["source_mesh_topology_fingerprint_v6"] = None
        manifest["source_mesh_topology_fingerprint_v6"] = None
    elif issue == "source_band":
        info["parameters"]["harmonics"] = 4
    elif issue == "saved_phases":
        info["parameters"]["output_phase_count"] = 24
    elif issue == "rf":
        manifest["source_rf_cos_a_per_m"] = [0.0, 0.0, 0.01]
    else:
        manifest["fixed_pump_phase_rad"] = 0.0
    with pytest.raises(ValueError):
        check_2c_hill_certificate(spec, manifest, info, 4)
