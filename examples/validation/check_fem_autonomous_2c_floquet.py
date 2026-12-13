"""Audit 2C stability from the complete saved orbits, independently of Hill.

Run with a completed 2C example and one BLAS thread. Axial solutions use a
rotating-frame Cartesian Jacobian with complex-step differentiation. The tilted
cycle uses direct time propagation. Uniform axial cases cross-check both paths.
"""

import argparse
import hashlib
import json
import math
from pathlib import Path

import numpy as np
from scipy.integrate import solve_ivp
from scipy.optimize import linear_sum_assignment

if __package__:
    from ._fem_autonomous_2c_phase import phase_directions
    from ._fem_autonomous_2c_gpu import (
        require_2c_floquet_engine,
        require_2c_gpu_autonomous_execution,
        require_2c_gpu_hill_execution,
    )
    from ._fem_spectral_certificates import bounded, check_hill_certificates
    from . import check_fem_autonomous_2c as llgs
    from ._fem_execution_attestation import (
        require_fem_execution,
        require_hill_device,
        require_source_manifest_pin,
    )
else:
    from _fem_autonomous_2c_phase import phase_directions
    from _fem_autonomous_2c_gpu import (
        require_2c_floquet_engine,
        require_2c_gpu_autonomous_execution,
        require_2c_gpu_hill_execution,
    )
    from _fem_spectral_certificates import bounded, check_hill_certificates
    import check_fem_autonomous_2c as llgs
    from _fem_execution_attestation import (
        require_fem_execution,
        require_hill_device,
        require_source_manifest_pin,
    )

require = llgs.require


def rotating_multipliers(m, omega, j, sot, hk, exchange):
    """Use a time-independent rotating basis for the axisymmetric examples."""
    n = len(m)
    basis = np.zeros((3 * n, 2 * n))
    z = np.array([0.0, 0.0, 1.0])
    azimuth = np.cross(z, m)
    azimuth /= np.linalg.norm(azimuth, axis=1)[:, None]
    polar = np.cross(azimuth, m)
    for i in range(n):
        basis[3 * i : 3 * i + 3, 2 * i] = polar[i]
        basis[3 * i : 3 * i + 3, 2 * i + 1] = azimuth[i]

    def rotating_velocity(u):
        velocity, _ = llgs.gilbert(u, llgs.field(u, exchange, hk), j, sot)
        return velocity - omega * np.cross(z, u)

    # This extension only uses products and rational functions; all
    # bilinear products (including the cross products) are unconjugated.
    a = 1e-24
    matrix = np.stack(
        [
            basis.T @ rotating_velocity(m + (1j * a) * v.reshape(n, 3)).imag.ravel() / a
            for v in basis.T
        ],
        axis=1,
    )
    rates = np.linalg.eigvals(matrix)
    values = np.exp((math.tau / omega) * rates)
    require(min(abs(values - 1)) < 5e-8, "time-translation mode absent")
    if np.ptp(hk) == 0.0:
        u = m[0, 2]
        slope = hk[0] if sot else hk[0] - 3 * (llgs.BIAS + hk[0] * u) / (5.0 - 3.0 * u)
        exponent = (1 - u * u) * llgs.ALPHA * llgs.GAMMA * slope / (1.0 + llgs.ALPHA**2)
        require(
            np.min(abs(rates - exponent)) < 1e-8 * omega,
            "axial rate differs from exact expression",
        )
    order = np.argsort(-rates.real)
    return rates[order], values[order]


def skew3(v):
    x, y, z = v
    return np.array([[0.0, -z, y], [z, 0.0, -x], [-y, x, 0.0]])


def uniform_generator(m, h, h_k, j, sot, spectrum):
    """Jacobian of the full Gilbert velocity for each exchange eigenvalue."""
    axis = np.array([0.0, 0.0, 1.0])
    polarization = axis if sot else -axis
    mix = skew3(m)
    first = mix @ polarization
    second = mix @ first
    d_first = -skew3(polarization)
    d_second = -skew3(first) + mix @ d_first
    factor = llgs.SPIN_FACTOR * j
    if sot:
        torque = 0.5 * factor * (-llgs.XI_DL * second + llgs.XI_FL * first)
        derivative = 0.5 * factor * (-llgs.XI_DL * d_second + llgs.XI_FL * d_first)
    else:
        eta = 1.6 * factor / (5.0 - 3.0 * m[2])
        torque = eta * second
        derivative = eta * (d_second + (3.0 / (5.0 - 3.0 * m[2])) * np.outer(second, axis))
    raw = torque - llgs.GAMMA * mix @ h
    common = derivative + llgs.GAMMA * (skew3(h) - np.outer(mix[:, 2], h_k * axis))
    slopes = common - llgs.GAMMA * spectrum[:, None, None] * mix
    return ((np.eye(3) + llgs.ALPHA * mix) @ slopes - llgs.ALPHA * skew3(raw)) / (
        1.0 + llgs.ALPHA**2
    )


def uniform_multipliers(path, omega, j, sot, hk, exchange, hx=0.0):
    """Transport every transverse direction for one period in Cartesian coordinates."""
    spatial = np.linalg.eigvals(exchange)
    require(
        max(abs(spatial.imag)) < 1e-6 and np.max(spatial.real) < 1e-6,
        "nonphysical exchange spectrum",
    )
    spectrum = np.sort(spatial.real)[::-1]
    require(
        np.max(np.ptp(hk)) == 0.0,
        "uniform mode decomposition requires constant anisotropy",
    )
    axis = np.array([0.0, 0.0, 1.0])
    m0 = path(0.0)
    e_phi = np.cross(axis, m0)
    e_phi /= np.linalg.norm(e_phi)
    basis = np.stack([np.cross(e_phi, m0), e_phi], axis=1)
    columns = np.broadcast_to(basis, (len(hk), 3, 2))

    def rhs(phase, v):
        m = path(phase)
        h = np.array([hx, 0.0, llgs.BIAS + hk[0] * m[2]])
        matrix = uniform_generator(m, h, hk[0], j, sot, spectrum)
        return (matrix @ v.reshape(columns.shape)).ravel() / omega

    fastest = llgs.GAMMA * (abs(spectrum[-1]) + llgs.BIAS + abs(hk[0]) + abs(hx)) + abs(
        llgs.SPIN_FACTOR * j
    )
    orbit = solve_ivp(
        rhs,
        (0.0, math.tau),
        columns.ravel(),
        method="DOP853",
        max_step=4.0 * omega / fastest,
        rtol=2e-11,
        atol=2e-13,
    )
    require(orbit.success, orbit.message)
    v = orbit.y[:, -1].reshape(columns.shape)
    leak = float(np.max(np.abs(m0 @ v)))
    require(leak < 1e-8, "perturbations left the tangent plane")
    values = np.linalg.eigvals(basis.T @ v).ravel()
    require(min(abs(values - 1.0)) < 1e-7, "missing unit multiplier in direct propagation")
    return values[np.argsort(-abs(values))], leak


def matched_distance(observed, reference):
    """Match all published modes one-to-one, preserving algebraic multiplicity."""
    require(len(observed) == len(reference) > 0, "inconsistent multiplier count")
    cost = abs(np.asarray(observed)[:, None] - np.asarray(reference))
    require(np.isfinite(cost).all(), "nonfinite multiplier")
    return float(np.max(cost[linear_sum_assignment(cost)]))


def reference_spectrum(j, sot, hk, exchange, hx, mz, propagate):
    direct_error = leak = None
    if exchange.shape == (3 * len(hk), 3 * len(hk)):
        reference, motion, path, ratio, _ = llgs.finite_demag_reference(exchange, hk, j)
        exact, leak = reference.direct(path, motion, ratio)
        w = ratio * llgs.FREQ_SCALE
    elif hx:
        path, w, _ = llgs.tilted_cone(hx, j)
        exact, leak = uniform_multipliers(path, w, j, sot, hk, exchange, hx)
    else:
        m, w, _ = llgs.rotating_reference(j, sot, hk, exchange, mz)
        _, exact = rotating_multipliers(m, w, j, sot, hk, exchange)
        if propagate and np.ptp(hk) == 0.0:

            def path(t):
                return llgs.rotate(m, t)[0]

            direct, leak = uniform_multipliers(path, w, j, sot, hk, exchange)
            direct_error = matched_distance(direct, exact)
            require(direct_error < 2.0e-7, "time and rotating spectra disagree")
    return w, exact, direct_error, leak


def check_2c_hill_certificate(spec, manifest, info, active_nodes, *, expected_device="cpu"):
    """Check the whole-cycle spectrum before removing the neutral phase mode."""
    try:
        analysis = spec["analysis"]
        params = manifest["parameters"]
        source = info["parameters"]
        topology = manifest["source_mesh_topology_fingerprint_v6"]
        phases = info["orbital_phase_rad"]["count"]
        selector = params["arc_step_selector"]
        count = manifest["sample_count"]
        point = spec["source_point_index"]
        require(
            type(count) is int and type(point) is int and 0 <= point < count
            and (
                selector == "all"
                or (selector == "last" and count == 1)
                or (
                    isinstance(selector, list) and len(selector) == count
                    and type(selector[point]) is int and selector[point] == point
                )
            ),
            "2C selection does not cover the recorded branch",
        )
        require(
            params["orbit_stage_id"] == info["active_stage_id"]
            and isinstance(topology, str) and topology
            and spec["source_mesh_topology_fingerprint_v6"] == topology
            and spec["source_relative_llg_residual"] == spec["source_relative_llgs_residual"]
            and spec.get("spatial_bloch_demag") is None
            and manifest["fixed_pump_phase_rad"] is None
            and manifest["source_rf_cos_a_per_m"] == manifest["source_rf_sin_a_per_m"]
            == [0.0, 0.0, 0.0],
            "2C spectrum must describe the same unforced source and mesh",
        )
        require(
            type(phases) is int and phases == source["output_phase_count"]
            and type(source["harmonics"]) is int and source["harmonics"] > 0
            and type(params["hill_harmonics"]) is int
            and params["hill_harmonics"] >= source["harmonics"]
            and params["hill_harmonics"] == analysis["hill_harmonics"]
            and type(params["num_exponents"]) is int
            and analysis["active_node_count"] == active_nodes,
            "2C spectrum disagrees with the source or requested Hill problem",
        )
        check_hill_certificates(
            analysis, temporal_replicas=True, goldstone=True,
            omega=spec["source_angular_frequency_rad_s"],
            num_exponents=params["num_exponents"],
            saved_phases=phases,
            expected_device=expected_device,
            execution_row=spec,
            expected_executor="mfem_cuda_dc_fourier_hill_v1",
        )
        if expected_device == "gpu":
            require_2c_gpu_hill_execution(
                spec, demag=info["active_stage_id"] == "cpp_demag"
            )
        tolerance = bounded(params["goldstone_multiplier_tol"], "phase tolerance", 1.0e-2)
        require(
            tolerance > 0.0 and analysis["goldstone_multiplier_distance"] <= tolerance,
            "2C phase distance exceeds the requested tolerance",
        )
    except (AssertionError, KeyError, TypeError, OverflowError) as exc:
        raise ValueError(f"invalid 2C Hill certificate: {exc}") from exc


def compare_spectrum(record, exact, omega):
    analysis = record["analysis"]
    values = np.asarray([complex(*x) for x in analysis["multipliers"]])
    rates = np.asarray([complex(*x) for x in analysis["exponents_per_s"]])
    require(len(rates) == len(values) == 8, "expected the eight leading 2C multipliers")
    require(
        np.all((-omega / 2 <= rates.imag) & (rates.imag < omega / 2)),
        "exponent outside principal band",
    )
    require(
        np.max(abs(np.exp(math.tau * rates / omega) - values)) < 1.0e-11,
        "multipliers differ from exponents",
    )
    require(np.max(rates.real) == analysis["max_growth_per_s"], "wrong maximum growth")
    phase = int(np.argmin(abs(values - 1.0)))
    distance = abs(values[phase] - 1.0)
    require(
        distance <= 1.0e-6 and abs(analysis["goldstone_multiplier_distance"] - distance) < 1.0e-12,
        "neutral phase multiplier absent or mislabeled",
    )
    error = matched_distance(values, exact[: len(values)])
    require(
        error < 2.0e-6,
        f"leading 2C multipliers disagree with independent spectral solve: {error:g}",
    )
    reference_phase = np.argmin(abs(exact - 1.0))
    transverse = float(np.max(abs(np.delete(values, phase))))
    expected = float(np.max(abs(np.delete(exact, reference_phase))))
    require(abs(transverse - expected) < 2.0e-6, "the transverse radius is inconsistent")
    growth = float(np.max(np.delete(rates.real, phase)))
    resolution = analysis["growth_sign_resolution_per_s"]
    if abs(expected - 1.0) > 2.0e-6:
        require(
            abs(growth) > resolution and (growth > 0.0) == (expected > 1.0),
            "transverse growth sign disagrees with the independent spectrum",
        )
    return {
        "phase_error": float(distance),
        "multiplier_error": error,
        "transverse_radius": transverse,
        "reference_transverse_radius": expected,
        "transverse_growth_per_s": growth,
    }


def check_2c_floquet(
    folder,
    *,
    check_source=True,
    check_phase_direction=False,
    expected_backend="fem",
    expected_device="cpu",
):
    """Bind the time-independent current and every saved phase to one spectrum."""
    if check_source:
        llgs.check_autonomous_2c(
            folder, expected_backend=expected_backend, expected_device=expected_device
        )
    (store,) = folder.glob("stages/*/nonlinear_auto_oscillator.zarr")
    source_manifest_bytes = (store / "auto_oscillator_manifest.json").read_bytes()
    source_manifest = json.loads(source_manifest_bytes)
    info = source_manifest["provenance"]
    lines = (store / "points.jsonl").read_bytes().splitlines(keepends=True)
    if expected_device == "gpu":
        require(
            type(source_manifest.get("point_count")) is int
            and source_manifest["point_count"] == len(lines),
            "2C GPU source count differs from the point history",
        )
        require_2c_gpu_autonomous_execution(
            info, demag=info["active_stage_id"] == "cpp_demag", point_count=len(lines)
        )
    plan = json.loads((store / "resolved_fem_orbit_plan.json").read_bytes())
    mask, _, ex, hk, sot, _, _, hx = llgs.check_plan(plan, info)
    artifact = folder / "artifacts/floquet_stability"
    manifest = json.loads((artifact / "manifest.json").read_bytes())
    require_2c_floquet_engine(manifest, expected_device=expected_device)
    require(
        manifest["state"] == "completed"
        and manifest["failure"] is None
        and manifest["engine"] == (
            "mfem_cuda_dc_fourier_hill_v1" if expected_device == "gpu" else "fem_cpu_llgs_fourier_hill"
        )
        and (expected_device != "gpu" or manifest.get("requested_device") == "gpu")
        and manifest["source_orbit_kind"] == "auto_oscillator"
        and manifest["resolved_backend"] == expected_backend
        and manifest["resolved_device"] == expected_device
        and manifest["resolved_precision"] == "double"
        and manifest["goldstone_policy"] == "autonomous_source_only"
        and manifest["source_physics_sha256"] == info["resolved_physics_sha256"]
        and manifest["source_orbit_stage_id"] == info["active_stage_id"]
        and manifest["source_orbit_parameters"] == info["parameters"]
        and manifest["parameters"]["modulation_q_grid"] == [[0.0, 0.0, 0.0]],
        f"inconsistent 2C FEM {expected_device.upper()} spectral manifest",
    )
    if expected_device == "gpu":
        require_source_manifest_pin(manifest, source_manifest_bytes)
    data = (artifact / "spectra.jsonl").read_bytes().splitlines(keepends=True)
    require(manifest["sample_count"] == len(lines) == len(data), "missing 2C spectrum")
    results = []
    for i, (line, payload) in enumerate(zip(lines, data, strict=True)):
        rec = json.loads(line)
        spec = json.loads(payload)
        if expected_device == "gpu":
            require_fem_execution(
                spec,
                expected_backend=expected_backend,
                expected_device=expected_device,
                expected_executor="mfem_cuda_dc_fourier_hill_v1",
                expected_linear_solver="cusolverDnXgeev",
                expected_linear_solver_execution="cuda_with_host_workspace",
                expected_host_solver_fallback=False,
                minimum_linear_solve_count=2,
            )
        require_hill_device(info, [spec], expected_device=expected_device)
        omega = rec["angular_frequency_rad_s"]
        j = rec["current_density_a_per_m2"]
        require(
            payload.endswith(b"\n")
            and rec["index"] == spec["source_point_index"] == i
            and spec["source_current_density_a_per_m2"] == j
            and spec["dc_torque_linearized"] is True
            and spec["source_phase_samples_sha256"] == rec["phase_samples_sha256"]
            and spec["source_point_certificate_sha256"] == hashlib.sha256(line).hexdigest()
            and spec["source_angular_frequency_rad_s"]
            == spec["pump_angular_frequency_rad_s"]
            == omega
            and spec["source_relative_llgs_residual"] == rec["relative_llgs_residual"]
            and spec["modulation_q_rad_per_m"] == [0.0, 0.0, 0.0]
            and spec["fixed_pump_phase_rad"] is None
            and spec["pump_rf_cos_a_per_m"] == spec["pump_rf_sin_a_per_m"] == [0.0, 0.0, 0.0],
            "2C spectrum belongs to another point, current, orbit or drive",
        )
        check_2c_hill_certificate(
            spec, manifest, info, int(sum(mask)), expected_device=expected_device
        )
        frames = llgs.read_frames(store, info, i, rec, mask)
        mz = float(frames[..., 2].mean())
        w, exact, direct_error, leak = reference_spectrum(
            j, sot, hk, ex, hx, mz, i in {0, len(data) - 1}
        )
        require(
            abs(w / omega - 1.0) < 2.0e-6,
            "independent period differs from the accepted current",
        )
        compared = compare_spectrum(spec, exact, omega)
        if check_phase_direction:
            compared["phase_bands"] = phase_directions(
                frames, omega, j, sot, hk, ex, hx, spec["analysis"]
            )
        results.append(
            {
                "index": i,
                "current_density_a_per_m2": j,
                "mz": mz,
                "time_vs_rotating_error": direct_error,
                "tangency_leakage": leak,
                **compared,
            }
        )
    crossing = []
    for a, b in zip(results, results[1:]):
        if (a["reference_transverse_radius"] - 1.0) * (
            b["reference_transverse_radius"] - 1.0
        ) < 0.0:
            crossing.append([a["index"], b["index"]])
    if info["active_stage_id"] == "cpp_branch":
        require(
            len(crossing) == 1
            and results[crossing[0][0]]["mz"] > 1 / 12 > results[crossing[0][1]]["mz"],
            "expected one sign change around the analytic CPP fold",
        )
    return {
        "stage": info["active_stage_id"],
        "points": results,
        "crossings": crossing,
        "max_multiplier_error": max(x["multiplier_error"] for x in results),
        "max_phase_error": max(x["phase_error"] for x in results),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--expected-device", choices=("cpu", "gpu"), default="cpu")
    parser.add_argument(
        "--check-phase-direction", action="store_true",
        help="Verify the physical phase direction, reported spectrum and full Hill subspaces",
    )
    args = parser.parse_args()
    print(
        json.dumps(
            check_2c_floquet(
                args.folder, expected_device=args.expected_device,
                check_phase_direction=args.check_phase_direction,
            ),
            allow_nan=False,
            indent=2,
        )
    )
