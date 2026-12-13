"""Independent post-run checks for FEM Bloch examples and strict CPU NEP sessions.

This checker uses only Python's standard library. Point each argument at the
published per-stage artifact path; no Fullmag or native solver module is loaded.
"""

from __future__ import annotations

import argparse
import cmath
import hashlib
import json
import math
from pathlib import Path
import re
from typing import Any

if __package__:
    from ._fem_spectral_certificates import (
        bounded, check_hill_certificates, check_nep_certificates, check_slab_fields, read_nep_plan,
    )
else:
    from _fem_spectral_certificates import (
        bounded, check_hill_certificates, check_nep_certificates, check_slab_fields, read_nep_plan,
    )

MU0 = 4.0e-7 * math.pi
GAMMA0 = 2.211e5


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def relative_error(actual: complex, expected: complex) -> float:
    return abs(actual - expected) / max(abs(expected), 1.0)


def _waveguide_lines(q: float, omega: float, d_omega: float, k0: float, beta: float, k: int) -> list[complex]:
    """Raw exchange exponents of the right P1 triangle with consistent mass."""
    lines = []
    # In the closed parallel frame, a rotating-frame sideband occupies h±1.
    # Both harmonics must fit in the coarser of the two Hill truncations.
    for h in range(1 - k, k):
        p = q + h * k0
        drift = 2.0 * d_omega * math.cos(beta) * k0 * p - h * omega
        for transverse in (0.0, 12.0, 36.0):
            a = p**2 + transverse / (20.0e-9)**2
            split = d_omega * cmath.sqrt(a * ((k0 * math.sin(beta))**2 - a))
            lines.append(1j * drift + split)
            # At Gamma the Jordan block has just one phase eigenvector.
            if split != 0:
                lines.append(1j * drift - split)
    return lines


def _axial_q(vector: Any) -> float:
    require(
        isinstance(vector, list) and len(vector) == 3
        and all(type(x) in (float, int) and math.isfinite(x) for x in vector)
        and vector[:2] == [0.0, 0.0],
        f"invalid axial waveguide vector {vector!r}",
    )
    return vector[2]


def _digest(value: Any) -> str:
    require(isinstance(value, str) and re.fullmatch(r"[a-f0-9]{64}", value) is not None, "invalid SHA-256")
    return value


def check_floquet(folder: Path) -> None:
    q_m = 1.0e7
    expected_qs = {0.0, q_m, -q_m, 2 * q_m, -2 * q_m}
    k0 = -5.0e7
    beta = 0.8
    ms = 800.0e3
    aex = 13.0e-12
    bias_t = 0.018
    d_omega = 2.0 * GAMMA0 * aex / (MU0 * ms)
    omega_p = GAMMA0 * bias_t / MU0 + d_omega * k0**2 * math.cos(beta)
    tolerance = 1.0e-8 * omega_p

    manifest = json.loads((folder / "manifest.json").read_text(encoding="utf-8"))
    for name, value in {
        "schema_version": "fullmag.floquet_stability.v1", "state": "completed", "failure": None,
        "resolved_backend": "fem", "requested_device": "cpu", "resolved_device": "cpu",
        "resolved_precision": "double", "engine": "fem_cpu_waveguide_fixed_q_fourier_hill",
        "exponent_representation": "raw_fixed_q", "spectra": "spectra.jsonl",
        "carrier_wave_number_rad_per_m": k0, "carrier_phase_convention": "theta=omega_p*t-k0*x",
        "fourier_convention": "exp(mu*t-i*Q*x) W(theta) sum_h eta_h exp(+i*h*theta)",
        "source_orbit_kind": "tw_bloch_s2_conservative_nnm", "source_orbit_stage_id": "exchange_orbit",
    }.items():
        require(name in manifest and manifest[name] == value, f"unexpected TW manifest {name}")
    _digest(manifest.get("source_physics_sha256"))
    params = manifest["parameters"]
    require(
        params.get("orbit_stage_id") == manifest["source_orbit_stage_id"]
        and params.get("orbit_method") == "tw_bloch_s2" and params.get("arc_step_selector") == "last"
        and params.get("goldstone_multiplier_tol") == 1.0e-6,
        "wrong waveguide orbit or phase tolerance",
    )
    k, count = params.get("hill_harmonics"), params.get("num_exponents")
    require(type(k) is int and k == 3 and type(count) is int and count == 2, "wrong requested Hill band or count")
    grid = params.get("modulation_q_grid")
    require(
        isinstance(grid, list) and len(grid) == len(expected_qs) and {_axial_q(v) for v in grid} == expected_qs,
        "wrong signed Q grid in waveguide request",
    )
    records = [
        json.loads(line)
        for line in (folder / "spectra.jsonl").read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]
    n = manifest.get("sample_count")
    require(type(n) is int and n == len(records) == len(grid), "wrong number of waveguide records")
    growing: dict[float, list[complex]] = {}
    source = None
    for record in records:
        q = _axial_q(record.get("modulation_q_rad_per_m"))
        require(q in expected_qs and q not in growing, f"unexpected or duplicate Q={q}")
        axial = record.get("modulation_q_axial_rad_per_m")
        require(type(axial) in (int, float) and axial == q, f"axial and global Q disagree at Q={q}")
        index = record.get("source_point_index")
        require(type(index) is int and index == 0, "wrong waveguide orbit point")
        omega = bounded(record.get("pump_angular_frequency_rad_s"), "TW frequency", math.inf)
        require(math.isclose(omega, omega_p, rel_tol=1.0e-8), f"wrong TW carrier frequency at Q={q}")
        identity = (
            _digest(record.get("source_point_certificate_sha256")),
            _digest(record.get("source_phase_samples_sha256")),
            bounded(record.get("source_relative_llg_residual"), "TW source residual", 1.0e-8),
            omega,
        )
        if source is None:
            source = identity
        require(source == identity, f"inconsistent source orbit at Q={q}")
        analysis = record["analysis"]
        check_hill_certificates(
            analysis, temporal_replicas=False, goldstone=(q == 0.0),
            omega=omega, num_exponents=count, saved_phases=24,
        )
        require(analysis["active_node_count"] == 3, "expected a single P1 triangle")
        require(analysis["hill_harmonics"] == k, "wrong waveguide Hill band")

        # Each line must be physical and have the correct growth rank. Do not
        # impose an order on tied neutral modes or identify mu modulo i*omega.
        lines = _waveguide_lines(q, omega_p, d_omega, k0, beta, k)
        expected_growth = sorted((z.real for z in lines), reverse=True)[:count]
        actual = sorted((complex(*v) for v in analysis["exponents_per_s"]), key=lambda z: -z.real)
        for mu, growth in zip(actual, expected_growth, strict=True):
            require(abs(mu.real - growth) <= tolerance, f"wrong leading growth at Q={q}: {mu}")
            nearest = min(range(len(lines)), key=lambda i: abs(lines[i] - mu))
            expected = lines.pop(nearest)
            require(
                abs(mu - expected) <= tolerance,
                f"Q={q}: raw exponent {mu} has no distinct exchange mode, nearest is {expected}",
            )
        growing[q] = [z for z in actual if z.real > tolerance]

    for q in (q_m, 2 * q_m):
        require(
            all(abs(a.conjugate() - b) <= 2 * tolerance for a, b in zip(growing[q], growing[-q], strict=True)),
            f"growing lines at opposite Q are not conjugate at |Q|={q}",
        )
    require(abs(growing[2 * q_m][0].imag) > 0.5 * omega_p, "raw exponent was wrapped")
    print("PASS Tier 3: five signed Q sectors, ten raw P1 exchange modes, Gamma Goldstone and Hill residuals")


def complex_poly_roots_at_crossing(
    *, omega0: float, alpha: float, eta: float, gamma: float, b1: float,
    mu0: float, ms: float, c11: float, omega_undamped: tuple[float, float],
) -> tuple[complex, complex]:
    """Solve the independent damped 2x2 oscillator determinant by complex Newton."""
    g2 = gamma * b1**2 / (mu0 * ms * c11 * omega0)
    eta_ratio = eta / omega0

    def value(x: complex) -> complex:
        a = 1.0 + 1j * alpha * x
        b = 1.0 + 1j * eta_ratio * x - x * x
        return (a * a - x * x) * b - g2 * a

    def derivative(x: complex) -> complex:
        a = 1.0 + 1j * alpha * x
        da = 1j * alpha
        b = 1.0 + 1j * eta_ratio * x - x * x
        db = 1j * eta_ratio - 2.0 * x
        return (2.0 * a * da - 2.0 * x) * b + (a * a - x * x) * db - g2 * da

    roots: list[complex] = []
    for omega in omega_undamped:
        x = complex(omega / omega0, alpha / 2.0 + eta_ratio / 4.0)
        for _ in range(40):
            step = value(x) / derivative(x)
            x -= step
            if abs(step) < 1.0e-14:
                break
        require(abs(value(x)) < 1.0e-12, f"independent damped determinant did not converge: {x}")
        roots.append(x * omega0)
    return roots[0], roots[1]


def _modes(spectrum: dict[str, Any]) -> list[dict[str, Any]]:
    modes = spectrum.get("modes")
    require(isinstance(modes, list) and modes, "NEP spectrum has no accepted modes")
    return modes


def _omega(mode: dict[str, Any]) -> complex:
    pair = mode["omega_rad_s"]
    return complex(float(pair[0]), float(pair[1]))


def check_nep(
    gamma_path: Path, plus_path: Path, minus_path: Path, equilibrium_file: Path | None = None,
) -> None:
    ms = 140.0e3
    aex = 3.7e-12
    b1 = 0.348e6
    c11 = 200.0e9
    rho = 5170.0
    alpha = 1.0e-3
    eta = 2.0e7
    width = 45.0e-9
    repeat_count = 18
    k = 2.0 * math.pi / (repeat_count * width)
    c_longitudinal = math.sqrt(c11 / rho)
    omega_p = c_longitudinal * k
    d_omega = 2.0 * GAMMA0 * aex / (MU0 * ms)
    omega_exchange = d_omega * k * k
    h0 = (omega_p - omega_exchange) / GAMMA0
    bias_t = MU0 * h0
    omega_m = GAMMA0 * h0 + omega_exchange
    coupling = omega_m * GAMMA0 * b1**2 * k**2 / (MU0 * ms * rho)
    center = 0.5 * (omega_m**2 + omega_p**2)
    split = math.sqrt(0.25 * (omega_m**2 - omega_p**2) ** 2 + coupling)
    undamped = (math.sqrt(center - split), math.sqrt(center + split))
    damped = complex_poly_roots_at_crossing(
        omega0=omega_m,
        alpha=alpha,
        eta=eta,
        gamma=GAMMA0,
        b1=b1,
        mu0=MU0,
        ms=ms,
        c11=c11,
        omega_undamped=undamped,
    )
    omega_gamma = GAMMA0 * h0 * complex(1.0, alpha) / (1.0 + alpha**2)

    paths = {
        "gamma": (gamma_path, (0.0, 0.0, 0.0)),
        "plus": (plus_path, (+k, 0.0, 0.0)),
        "minus": (minus_path, (-k, 0.0, 0.0)),
    }
    spectra: dict[str, dict[str, Any]] = {}
    equilibrium_pins: set[str] = set()
    for name, (path, expected_k) in paths.items():
        spectrum = json.loads(path.read_text(encoding="utf-8"))
        spectra[name] = spectrum
        require(spectrum.get("schema_version") == "fullmag.dispersive_nep.v1", f"bad {name} NEP schema")
        require(spectrum.get("state") == "completed", f"{name} NEP is not completed")
        require(
            spectrum.get("resolved_backend") == "fem" and spectrum.get("resolved_device") == "cpu",
            f"{name} NEP result is not FEM CPU",
        )
        require(spectrum.get("resolved_precision") == "double", f"{name} NEP result is not FP64")
        require(
            spectrum.get("spatial_representation") == "periodic_bloch_envelope",
            f"{name} is not a spatial Bloch-envelope solve",
        )
        require(spectrum.get("periodic_axis_mask") == 3, "expected x/y periodic seams")
        require(
            spectrum["parameters"].get("equilibrium_source") == "provided",
            f"{name} did not use the shared provided Gamma equilibrium",
        )
        k_vector = tuple(float(x) for x in spectrum["parameters"]["k_vector"])
        require(len(k_vector) == 3 and all(math.isclose(x, y, rel_tol=1e-12, abs_tol=1e-7) for x, y in zip(k_vector, expected_k)), f"{name} signed k vector changed: {k_vector}")
        equilibrium = spectrum["equilibrium"]
        require(equilibrium.get("pin_supplied") is True, f"{name} equilibrium bytes were not SHA-pinned")
        equilibrium_pins.add(str(equilibrium["u0_sha256"]))
        require(equilibrium.get("elastic_residual_norm") == 0.0, f"{name} provided displacement residual changed")
        check_nep_certificates(spectrum, gamma_sector=(name == "gamma"))
        plan = read_nep_plan(path.parent, spectrum)
        check_slab_fields(path.parent, spectrum, plan, rho=rho, eta=eta, c11=c11, b1=b1)
        mesh = plan["mesh"]
        mesh_nodes = mesh["nodes"]
        slab_segments = [
            segment for segment in plan["object_segments"]
            if segment["object_id"] == "elastic-slab"
        ]
        require(len(slab_segments) == 1, f"{name} resolved slab segment is missing")
        slab = slab_segments[0]
        cell_start = slab["element_start"]
        cell_end = cell_start + slab["element_count"]
        cells = mesh["cells"]
        connectivity = cells["nodes"][cells["offsets"][cell_start]:cells["offsets"][cell_end]]
        require(bool(connectivity), f"{name} resolved slab has no elements")
        z_positions = [float(mesh_nodes[node][2]) for node in connectivity]
        z_extent = max(z_positions) - min(z_positions)
        require(
            math.isclose(z_extent, 16.0e-9, rel_tol=0.0, abs_tol=1.0e-12),
            f"{name} mesh does not retain the finite 16 nm elastic thickness",
        )
        eq_spec = plan["equilibrium_mechanics"]
        u0_bytes = (equilibrium_file or Path(eq_spec["u0_tensor_id"])).read_bytes()
        u0_digest = hashlib.sha256(u0_bytes).hexdigest()
        require(u0_digest == eq_spec["u0_sha256"], f"{name} provided u0 bytes do not match the IR SHA pin")
        require(u0_digest == equilibrium["u0_sha256"], f"{name} output certificate hashes different u0 bytes")
        u0_values = json.loads(u0_bytes)["values"]
        require(
            len(u0_values) == 3 * len(mesh_nodes) and all(float(value) == 0.0 for value in u0_values),
            f"{name} provided u0 is not 3N parent-node zeros",
        )
        mechanical = plan["mechanical_plan"]
        law = mechanical["magnetostriction_law"]
        require(law.get("kind") == "hexagonal", f"{name} resolved magnetoelastic law is not hexagonal")
        require(float(law["b1_pa"]) == b1 and b1 > 0.0, f"{name} resolved nonzero B1hex changed")
        require(
            all(float(law[key]) == 0.0 for key in ("b2_pa", "b3_pa", "b4_pa")),
            f"{name} resolved extra hexagonal coupling constants are nonzero",
        )
        materials = mechanical["materials_voigt_lab"]
        require(len(materials) == 1, f"{name} did not resolve exactly one slab elastic material")
        material = materials[0]
        require(
            material["crystal_rotation_so3"] == [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            f"{name} material axes are not aligned with the global axes",
        )
        stiffness = material["stiffness_voigt_lab_upper_pa"]
        for index, expected in ((0, c11), (1, 0.0), (2, 0.0), (11, c11), (15, 80.0e9), (18, 80.0e9), (20, 100.0e9)):
            require(
                math.isclose(float(stiffness[index]), expected, rel_tol=1.0e-12, abs_tol=1.0),
                f"{name} resolved hexagonal Voigt stiffness entry {index} changed",
            )
        boundary_conditions = mechanical["boundary_conditions"]
        periodic_pairs = {
            bc.get("pair_id")
            for bc in boundary_conditions
            if bc.get("kind") == "periodic"
        }
        free_surfaces = {
            bc.get("surface")
            for bc in boundary_conditions
            if bc.get("kind") == "traction_free"
        }
        require(
            periodic_pairs == {"x_faces", "y_faces"}
            and free_surfaces == {"elastic-slab:z-", "elastic-slab:z+"},
            f"{name} mechanical periodic/free-surface boundary contract changed",
        )

    require(len(equilibrium_pins) == 1, "Gamma and signed-k NEP stages did not reuse one provided u0 SHA-256")
    require(math.isclose(bias_t, 0.2710310354445035, rel_tol=2e-15), "independent crossing bias changed")
    gamma_modes = _modes(spectra["gamma"])
    gamma_mode = min(gamma_modes, key=lambda mode: abs(_omega(mode) - omega_gamma))
    actual_gamma = _omega(gamma_mode)
    require(
        math.isclose(actual_gamma.real, omega_gamma.real, rel_tol=2.0e-6)
        and math.isclose(actual_gamma.imag, omega_gamma.imag, rel_tol=2.0e-4),
        f"Gamma Kittel root mismatch: {actual_gamma} vs {omega_gamma}",
    )
    require(gamma_mode["magnetic_participation"] > 0.99, "Gamma Kittel mode is not magnetic")

    expected_roots = damped
    paired: dict[str, list[complex]] = {}
    for name in ("plus", "minus"):
        modes = _modes(spectra[name])
        require(len(modes) >= 2, f"{name} spectrum is missing a hybrid branch")
        picked: list[complex] = []
        used: set[int] = set()
        for expected in expected_roots:
            index = min(
                (i for i in range(len(modes)) if i not in used),
                key=lambda i: abs(_omega(modes[i]) - expected),
            )
            used.add(index)
            mode = modes[index]
            actual = _omega(mode)
            require(
                math.isclose(actual.real, expected.real, rel_tol=2.0e-6)
                and math.isclose(actual.imag, expected.imag, rel_tol=2.0e-4),
                f"{name} k: coupled root {actual} differs from independent damped root {expected}",
            )
            require(actual.imag > 0.0, f"{name} hybrid mode is not damped under exp(+i*omega*t)")
            require(0.05 < mode["magnetic_participation"] < 0.95, f"{name} root is not magnetoelastically mixed")
            picked.append(actual)
        paired[name] = picked

    plus_modes = sorted((_omega(mode) for mode in _modes(spectra["plus"])), key=lambda value: (value.real, value.imag))
    minus_modes = sorted((_omega(mode) for mode in _modes(spectra["minus"])), key=lambda value: (value.real, value.imag))
    require(len(plus_modes) == len(minus_modes), "signed Bloch sectors returned different candidate counts")
    for pos, neg in zip(plus_modes, minus_modes):
        require(relative_error(pos, neg) <= 5.0e-5, f"reciprocal +/-k spectra disagree: {pos} vs {neg}")
    print("PASS Tier 4: Gamma Kittel root, coupled finite-slab roots, signed k and Schur/acoustic/pole certificates")


def check_nep_session(root: Path) -> int:
    """Check a strict CPU example, including the terminal runtime after relaxation."""
    run = json.loads((root / "fullmag-run.json").read_bytes())
    require(
        run.get("schema") == "fullmag.run_manifest.v1" and run.get("status") == "completed"
        and type(run.get("exit_code")) is int and run["exit_code"] == 0 and run.get("error") is None,
        "expected a completed NEP script run",
    )
    run_id = run.get("run_id")
    require(isinstance(run_id, str) and bool(run_id.strip()), "missing run identity")
    resolved = run["resolved"]
    for key, expected in {
        "backend": "fem", "device": "cpu", "precision": "double", "mode": "strict",
        "engine_id": "fem_cpu_native", "fallback": None,
    }.items():
        require(key in resolved and resolved[key] == expected, f"wrong NEP session {key}")
    for key in ("worker", "runtime_family"):
        require(isinstance(resolved.get(key), str) and bool(resolved[key].strip()), f"missing {key}")
    stages = run["stages"]
    require(stages and stages[-1]["id"] == "final", "NEP must be the final example stage")
    folders = [root / "artifacts" / "dispersive_nep"]
    for stage in stages[:-1]:
        name = stage["id"]
        require(name not in ("", ".", "..") and Path(name).name == name, "bad stage folder")
        if stage["kind"] == "flat_dispersive_nep":
            folders.append(root / "stages" / name / "dispersive_nep")
    require(len(set(folders)) == len(folders), "duplicate NEP stage")
    for folder in folders:
        result = json.loads((folder / "spectrum.json").read_bytes())
        require(
            result.get("schema_version") == "fullmag.dispersive_nep.v1"
            and result.get("state") == "completed"
            and result.get("resolved_engine") == "slepc_real_eps_rational",
            "wrong NEP stage solver or state",
        )
        for key in ("backend", "device", "precision"):
            require(result.get(f"resolved_{key}") == resolved[key], f"NEP {key} mismatch")
        if result["parameters"]["equilibrium_source"] == "relax":
            producer = result["equilibrium"].get("producer") or {}
            require(producer.get("run_id") == run_id, "stale NEP equilibrium producer")
        k = result["parameters"]["k_vector"]
        require(len(k) == 3 and all(type(x) in (float, int) and math.isfinite(x) for x in k),
                "invalid NEP wave vector")
        read_nep_plan(folder, result)
        check_nep_certificates(result, gamma_sector=not any(k))
    return len(folders)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--floquet-dir", type=Path, help="folder containing Floquet manifest.json and spectra.jsonl")
    parser.add_argument("--nep-gamma", type=Path, help="Gamma-stage dispersive_nep/spectrum.json")
    parser.add_argument("--nep-plus", type=Path, help="+k-stage dispersive_nep/spectrum.json")
    parser.add_argument("--nep-minus", type=Path, help="-k-stage dispersive_nep/spectrum.json")
    parser.add_argument("--equilibrium-u0", type=Path, help="copy of the pinned u0 JSON for an archived NEP run")
    parser.add_argument("--nep-session", type=Path, help="strict FEM CPU example root with fullmag-run.json")
    args = parser.parse_args()
    if args.nep_session is not None:
        count = check_nep_session(args.nep_session)
        print(f"PASS NEP session: fem_cpu_native, slepc_real_eps_rational, {count} spectra")
    if args.floquet_dir is not None:
        check_floquet(args.floquet_dir)
    nep_values = (args.nep_gamma, args.nep_plus, args.nep_minus)
    if any(value is not None for value in nep_values):
        require(all(value is not None for value in nep_values), "provide all three --nep-* paths")
        check_nep(args.nep_gamma, args.nep_plus, args.nep_minus, args.equilibrium_u0)
    require(
        args.floquet_dir is not None or args.nep_session is not None
        or any(value is not None for value in nep_values),
        "provide a Floquet directory, a NEP session or all three NEP spectra",
    )


if __name__ == "__main__":
    main()
