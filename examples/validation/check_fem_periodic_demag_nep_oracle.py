"""Independent finite-cap Poisson and damped-NEP oracle for the slab example.

The analytic Nx/Nz factors are cross-checked by direct quadrature of the
Dirichlet Green function. The checker only uses the Python standard library.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
from typing import Any

if __package__:
    from ._fem_spectral_certificates import check_nep_certificates, check_slab_fields, read_nep_plan
else:
    from _fem_spectral_certificates import check_nep_certificates, check_slab_fields, read_nep_plan

MU0 = 4.0e-7 * math.pi
GAMMA0 = 2.211e5
MS = 140.0e3
AEX = 3.7e-12
B1 = 0.348e6
C11 = 200.0e9
RHO = 5170.0
ALPHA = 1.0e-3
ETA = 2.0e7
WIDTH = 45.0e-9
THICKNESS = 16.0e-9
AIR_CAP = 16.0e-9
D = 0.5 * THICKNESS
L = D + AIR_CAP
REPEAT_COUNT = 18
K = 2.0 * math.pi / (REPEAT_COUNT * WIDTH)
FREQUENCY_REL_TOL = 2.0e-2
DAMPING_REL_TOL = 4.0e-1


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def check_hybrid_gap(actual: list[complex], expected: tuple[complex, complex]) -> None:
    """Resolve both branches of this slab's avoided crossing."""
    gap = expected[1].real - expected[0].real
    require(len(actual) == 2 and gap > 0.0, "the reference requires two resolved branches")
    # A tolerance based on the carrier alone can exceed the entire gap.
    # Disjoint windows prevent two copies of one branch from qualifying.
    for root, target in zip(actual, expected):
        require(abs(root.real - target.real) < 0.25 * gap,
                f"hybrid branch is outside its frequency window: {root} vs {target}")
    require(math.isclose(actual[1].real - actual[0].real, gap, rel_tol=0.05),
            "hybrid splitting differs from the independent quartic by more than 5%")


def read_json(path: Path) -> Any:
    return json.loads(path.read_text(encoding="utf-8"))


def green_dirichlet(z: float, zp: float, p: float, outer: float) -> float:
    if p == 0.0:
        zlo, zhi = min(z, zp), max(z, zp)
        return -((zlo + outer) * (outer - zhi)) / (2.0 * outer)
    zlo, zhi = min(z, zp), max(z, zp)
    return -(
        math.sinh(p * (zlo + outer))
        * math.sinh(p * (outer - zhi))
        / (p * math.sinh(2.0 * p * outer))
    )


def analytic_demag_factors(p: float) -> tuple[float, float]:
    if p == 0.0:
        return 0.0, (L - D) / L
    pd = p * D
    sinh_ratio = math.sinh(pd) / pd
    nx = 1.0 - sinh_ratio / (math.cosh(pd) + math.sinh(pd) * math.tanh(p * (L - D)))
    nz = sinh_ratio / (math.cosh(pd) + math.sinh(pd) / math.tanh(p * (L - D)))
    return nx, nz


def simpson_weights(count: int) -> list[int]:
    require(count > 0 and count % 2 == 0, "Simpson grid must have a positive even interval count")
    return [1 if i in (0, count) else (4 if i % 2 else 2) for i in range(count + 1)]


def quadrature_demag_factors(p: float, intervals: int = 500) -> tuple[float, float]:
    h = 2.0 * D / intervals
    points = [-D + i * h for i in range(intervals + 1)]
    weights = simpson_weights(intervals)
    integral = 0.0
    for i, z in enumerate(points):
        for j, zp in enumerate(points):
            integral += weights[i] * weights[j] * green_dirichlet(z, zp, p, L)
    integral *= (h / 3.0) ** 2
    nx = -p * p * integral / (2.0 * D)
    off_diagonal = green_dirichlet(+D, -D, p, L)
    diagonal = green_dirichlet(+D, +D, p, L)
    nz = (off_diagonal - diagonal) / D
    return nx, nz


def expected_parameters() -> dict[str, float]:
    nx, nz = analytic_demag_factors(K)
    hexchange = 2.0 * AEX * K * K / (MU0 * MS)
    omega_p = math.sqrt(C11 / RHO) * K
    target_h = omega_p / GAMMA0
    a = 0.5 * MS * nx
    b = MS * nz
    hsum = 0.5 * (-(a + b) + math.sqrt((a - b) ** 2 + 4.0 * target_h**2))
    h0 = hsum - hexchange
    return {
        "nx": nx,
        "nz": nz,
        "nz_gamma": (L - D) / L,
        "hexchange": hexchange,
        "omega_p": omega_p,
        "h0": h0,
        "bias_t": MU0 * h0,
    }


def polynomial_roots(coefficients: list[float]) -> list[complex]:
    require(len(coefficients) == 5 and coefficients[0] != 0.0, "expected a quartic polynomial")
    leading = coefficients[0]
    coeff = [value / leading for value in coefficients]
    radius = 1.0 + max(abs(value) for value in coeff[1:])
    roots = [
        radius * complex(math.cos(math.tau * (i + 0.5) / 4.0), math.sin(math.tau * (i + 0.5) / 4.0))
        for i in range(4)
    ]

    def evaluate(x: complex) -> complex:
        out = coeff[0]
        for value in coeff[1:]:
            out = out * x + value
        return out

    for _ in range(1000):
        previous = roots[:]
        for i, root in enumerate(previous):
            denominator = 1.0 + 0.0j
            for j, other in enumerate(previous):
                if i != j:
                    denominator *= root - other
            require(abs(denominator) > 1.0e-24, "Durand-Kerner roots collided")
            roots[i] = root - evaluate(root) / denominator
        if max(abs(a - b) for a, b in zip(roots, previous)) <= 2.0e-13:
            break
    else:
        raise AssertionError("independent quartic root iteration did not converge")
    for root in roots:
        require(abs(evaluate(root)) <= 1.0e-9 * max(1.0, abs(root) ** 4), f"quartic root residual is too large: {root}")
    return roots


def magnetic_lambda_roots(h1: float, h2: float) -> tuple[complex, complex]:
    a1 = GAMMA0 * h1
    a2 = GAMMA0 * h2
    a = 1.0 + ALPHA**2
    b = ALPHA * (a1 + a2)
    c = a1 * a2
    discriminant = complex(b * b - 4.0 * a * c, 0.0)
    root = complex(discriminant) ** 0.5
    return ((-b + root) / (2.0 * a), (-b - root) / (2.0 * a))


def expected_gamma_omega(params: dict[str, float]) -> complex:
    lambdas = magnetic_lambda_roots(params["h0"], params["h0"] + MS * params["nz_gamma"])
    positive = max(lambdas, key=lambda value: value.imag)
    require(positive.imag > 0.0, "Gamma magnetic root has no positive-frequency branch")
    return -1j * positive


def expected_hybrid_omegas(params: dict[str, float]) -> tuple[complex, complex]:
    nx, nz = params["nx"], params["nz"]
    h1 = params["h0"] + params["hexchange"] + 0.5 * MS * nx
    h2 = params["h0"] + params["hexchange"] + MS * nz
    a1 = GAMMA0 * h1
    a2 = GAMMA0 * h2
    omega_p = params["omega_p"]
    coupling = GAMMA0 * B1**2 * K**2 / (MU0 * MS * RHO)
    scale = max(a1, a2, omega_p)
    aa = 1.0 + ALPHA**2
    bb = ALPHA * (a1 + a2)
    cc = a1 * a2
    eta = ETA
    coeff = [
        aa,
        (aa * eta + bb) / scale,
        (aa * omega_p**2 + bb * eta + cc) / scale**2,
        (bb * omega_p**2 + cc * eta - coupling * ALPHA) / scale**3,
        (cc * omega_p**2 - coupling * a2) / scale**4,
    ]
    lambdas = [root * scale for root in polynomial_roots(coeff)]
    positive = sorted((value for value in lambdas if value.imag > 0.0), key=lambda value: value.imag)
    require(len(positive) == 2, f"expected two positive-frequency damped hybrid roots, found {positive}")
    omegas = sorted((-1j * value for value in positive), key=lambda value: value.real)
    require(all(value.real > 0.0 and value.imag > 0.0 for value in omegas), "hybrid roots are not passive under exp(+i*omega*t)")
    return omegas[0], omegas[1]


def modes(spectrum: dict[str, Any]) -> list[dict[str, Any]]:
    result = spectrum.get("modes")
    require(isinstance(result, list) and result, "NEP spectrum has no modes")
    return result


def omega(mode: dict[str, Any]) -> complex:
    pair = mode["omega_rad_s"]
    return complex(float(pair[0]), float(pair[1]))


def _check_dirichlet_outer_boundary(plan: dict[str, Any]) -> None:
    config = plan.get("air_box_config")
    require(isinstance(config, dict), "resolved FEM plan has no airbox config")
    require(config.get("bc_kind") == "dirichlet", "periodic NEP did not resolve Dirichlet airbox boundary")
    require(config.get("boundary_marker_source") == "certified_gamma_out", "Gamma_out was not certified by the resolved plan")
    marker = int(config["boundary_marker"])
    mesh = plan["mesh"]
    facets = mesh["facets"]
    markers = mesh["boundary_markers"]
    roles = facets["roles"]
    require(len(markers) == len(roles), "boundary marker/role array lengths differ")
    periodic_markers = {
        int(value)
        for pair in mesh.get("periodic_boundary_pairs", [])
        for value in (pair.get("marker_a"), pair.get("marker_b"))
        if value is not None
    }
    require(marker not in periodic_markers, "Gamma_out marker overlaps a periodic seam marker")
    outer_roles = [roles[index] for index, value in enumerate(markers) if int(value) == marker]
    require(outer_roles, "Gamma_out marker selects no boundary facets")
    require(all(role == "exterior" for role in outer_roles), "Gamma_out includes a non-exterior/seam facet")


def check(gamma_path: Path, plus_path: Path, minus_path: Path, equilibrium_file: Path | None) -> None:
    params = expected_parameters()
    nx_quad, nz_quad = quadrature_demag_factors(K)
    require(abs(nx_quad - params["nx"]) <= 1.0e-6 * max(params["nx"], 1.0e-6), "independent Green-function Nx quadrature disagrees with the finite-cap formula")
    require(abs(nz_quad - params["nz"]) <= 1.0e-9, "independent Green-function Nz quadrature disagrees with the finite-cap formula")
    gamma_nx, gamma_nz = analytic_demag_factors(0.0)
    require(gamma_nx == 0.0, "Gamma in-plane demag factor must vanish")
    require(math.isclose(gamma_nz, (L - D) / L, rel_tol=0.0, abs_tol=1.0e-15), "Gamma finite-cap demag limit changed")
    require(math.isclose(params["bias_t"], 0.21823622907004308, rel_tol=1.0e-12), "independent dynamic-demag crossing bias changed")
    require(params["nx"] > 0.0 and params["nz"] > 0.0, "dynamic dipolar factors are not positive")

    paths = {
        "gamma": (gamma_path, (0.0, 0.0, 0.0)),
        "plus": (plus_path, (+K, 0.0, 0.0)),
        "minus": (minus_path, (-K, 0.0, 0.0)),
    }
    spectra: dict[str, dict[str, Any]] = {}
    equilibrium_pins: set[str] = set()
    resolved_plans: dict[str, dict[str, Any]] = {}
    for name, (path, expected_k) in paths.items():
        spectrum = read_json(path)
        spectra[name] = spectrum
        require(spectrum.get("schema_version") == "fullmag.dispersive_nep.v1", f"bad {name} NEP schema")
        require(spectrum.get("state") == "completed", f"{name} NEP is not completed")
        require(spectrum.get("resolved_backend") == "fem" and spectrum.get("resolved_device") == "cpu", f"{name} result is not FEM CPU")
        require(spectrum.get("resolved_precision") == "double", f"{name} result is not FP64")
        require(spectrum.get("spatial_representation") == "periodic_bloch_envelope", f"{name} result is not a Bloch-envelope solve")
        require(spectrum.get("periodic_axis_mask") == 3, f"{name} periodic axis mask is not x/y")
        require(spectrum["parameters"].get("equilibrium_source") == "provided", f"{name} did not consume the provided Gamma equilibrium")
        k_vector = tuple(float(value) for value in spectrum["parameters"]["k_vector"])
        require(len(k_vector) == 3 and all(math.isclose(value, expected, rel_tol=1.0e-12, abs_tol=1.0e-7) for value, expected in zip(k_vector, expected_k)), f"{name} signed k vector changed: {k_vector}")
        expected_demag = {
            "realization": "poisson_dirichlet",
            "magnetostatic_bc": "periodic_airbox_k0" if name == "gamma" else "floquet_airbox",
            "static_k_rad_per_m": [0.0, 0.0, 0.0],
            "dynamic_k_rad_per_m": list(expected_k),
            "airbox_boundary": "dirichlet",
        }
        demag = spectrum.get("demagnetization")
        require(isinstance(demag, dict), f"{name} result is missing dynamic demagnetization provenance")
        for key, expected in expected_demag.items():
            actual = demag.get(key)
            if key.endswith("_rad_per_m"):
                require(isinstance(actual, list) and len(actual) == 3 and all(math.isclose(float(a), float(b), rel_tol=1.0e-12, abs_tol=1.0e-7) for a, b in zip(actual, expected)), f"{name} demag {key} changed: {actual}")
            else:
                require(actual == expected, f"{name} demag {key} changed: {actual!r}")
        equilibrium = spectrum["equilibrium"]
        require(equilibrium.get("pin_supplied") is True, f"{name} equilibrium was not SHA-pinned")
        require(float(equilibrium["elastic_residual_norm"]) == 0.0, f"{name} provided displacement residual changed")
        equilibrium_pins.add(str(equilibrium["u0_sha256"]))
        check_nep_certificates(spectrum, gamma_sector=(name == "gamma"))
        plan = read_nep_plan(path.parent, spectrum)
        check_slab_fields(path.parent, spectrum, plan, rho=RHO, eta=ETA, c11=C11, b1=B1)
        resolved_plans[name] = plan
        _check_dirichlet_outer_boundary(plan)
        require(plan.get("fe_order") == 1, f"{name} magnetic plan is not P1")
        require(plan.get("demag_realization") == "poisson_dirichlet", f"{name} resolved FEM plan has wrong demag realization")
        require(plan.get("enable_demag") is True, f"{name} resolved FEM plan has demag disabled")
        _mesh = plan["mesh"]
        require(_mesh.get("periodic_node_pairs"), f"{name} mesh is missing periodic node pairs")
        pair_ids = {pair["pair_id"] for pair in _mesh.get("periodic_boundary_pairs", [])}
        require(pair_ids == {"x_faces", "y_faces"}, f"{name} has wrong periodic seam pairs: {pair_ids}")
        eq_spec = plan["equilibrium_mechanics"]
        require(eq_spec.get("u0_sha256") == equilibrium["u0_sha256"], f"{name} plan and spectrum pin different u0")
        u0_bytes = (equilibrium_file or Path(eq_spec["u0_tensor_id"])).read_bytes()
        digest = hashlib.sha256(u0_bytes).hexdigest()
        require(digest == eq_spec["u0_sha256"] == equilibrium["u0_sha256"], f"{name} u0 bytes do not match the SHA pin")
        u0_doc = json.loads(u0_bytes)
        require(u0_doc.get("component_order") == "xyz", "provided displacement component order changed")
        require(len(u0_doc["values"]) == 3 * len(_mesh["nodes"]), f"{name} u0 does not cover all parent nodes")
        require(all(float(value) == 0.0 for value in u0_doc["values"]), f"{name} u0 is not the exact zero equilibrium")
        mechanical = plan["mechanical_plan"]
        law = mechanical["magnetostriction_law"]
        require(law.get("kind") == "hexagonal", f"{name} magnetoelastic law changed")
        require(math.isclose(float(law["b1_pa"]), B1, rel_tol=0.0, abs_tol=1.0e-9), f"{name} nonzero B1hex changed")
        require(all(float(law[key]) == 0.0 for key in ("b2_pa", "b3_pa", "b4_pa")), f"{name} extra magnetoelastic couplings are nonzero")
        material = mechanical["materials_voigt_lab"][0]
        stiffness = material["stiffness_voigt_lab_upper_pa"]
        require(math.isclose(float(stiffness[0]), C11, rel_tol=1.0e-12), f"{name} C11 changed")
        require(math.isclose(float(material["density_kg_m3"]), RHO, rel_tol=1.0e-12), f"{name} density changed")
        bcs = mechanical["boundary_conditions"]
        periodic = {bc.get("pair_id") for bc in bcs if bc.get("kind") == "periodic"}
        free = {bc.get("surface") for bc in bcs if bc.get("kind") == "traction_free"}
        require(periodic == {"x_faces", "y_faces"}, f"{name} mechanical periodic pairs changed")
        require(free == {"elastic-slab:z-", "elastic-slab:z+"}, f"{name} mechanical z surfaces are not traction-free")

    require(len(equilibrium_pins) == 1, "Gamma and signed-k NEP stages did not reuse one provided u0 SHA-256")
    gamma_expected = expected_gamma_omega(params)
    gamma_candidates = modes(spectra["gamma"])
    gamma_mode = min(gamma_candidates, key=lambda mode: abs(omega(mode) - gamma_expected))
    gamma_actual = omega(gamma_mode)
    require(math.isclose(gamma_actual.real, gamma_expected.real, rel_tol=FREQUENCY_REL_TOL), f"Gamma magnetic root mismatch: {gamma_actual} vs {gamma_expected}")
    require(math.isclose(gamma_actual.imag, gamma_expected.imag, rel_tol=DAMPING_REL_TOL), f"Gamma damping mismatch: {gamma_actual} vs {gamma_expected}")
    require(gamma_actual.imag > 0.0, "Gamma magnetic mode is not passive under exp(+i*omega*t)")
    require(float(gamma_mode["magnetic_participation"]) > 0.99, "Gamma mode is not magnetic-dominated")
    no_demag_gamma = GAMMA0 * params["h0"] * complex(1.0, ALPHA) / (1.0 + ALPHA**2)
    require(
        abs(gamma_actual.real / no_demag_gamma.real - 1.0) > 0.1,
        "observed Gamma root does not resolve a dynamic-demag shift from the same-bias no-demag control",
    )

    hybrid_expected = expected_hybrid_omegas(params)
    positive_sets: dict[str, list[complex]] = {}
    for name in ("plus", "minus"):
        available_modes = modes(spectra[name])
        require(len(available_modes) >= 2, f"{name} spectrum is missing a hybrid branch")
        used: set[int] = set()
        picked: list[complex] = []
        for expected in hybrid_expected:
            index = min((i for i in range(len(available_modes)) if i not in used), key=lambda i: abs(omega(available_modes[i]) - expected))
            used.add(index)
            mode = available_modes[index]
            actual = omega(mode)
            require(math.isclose(actual.real, expected.real, rel_tol=FREQUENCY_REL_TOL), f"{name} hybrid frequency mismatch: {actual} vs {expected}")
            require(math.isclose(actual.imag, expected.imag, rel_tol=DAMPING_REL_TOL), f"{name} hybrid damping mismatch: {actual} vs {expected}")
            require(actual.imag > 0.0, f"{name} hybrid mode is not passive under exp(+i*omega*t)")
            participation = float(mode["magnetic_participation"])
            require(0.05 < participation < 0.95, f"{name} expected a mixed magnetoelastic mode, got participation={participation}")
            picked.append(actual)
        check_hybrid_gap(picked, hybrid_expected)
        positive_sets[name] = picked

    for plus, minus in zip(positive_sets["plus"], positive_sets["minus"]):
        # This symmetric slab has reciprocal positive-frequency branches.
        # Both signed sectors have positive decay under exp(+i omega t).
        gap = hybrid_expected[1].real - hybrid_expected[0].real
        require(abs(plus.real - minus.real) <= 0.05 * gap and
                math.isclose(plus.imag, minus.imag, rel_tol=0.05),
                f"reciprocal +/-k branches disagree: {plus} vs {minus}")

    # Same-bias, no-demag analytic control: the finite-cap dynamic Poisson
    # operator must visibly move the Gamma and finite-k magnetic frequencies.
    no_demag_k = GAMMA0 * (params["h0"] + params["hexchange"]) * complex(1.0, ALPHA) / (1.0 + ALPHA**2)
    dynamic_gamma_shift = abs(gamma_expected.real / no_demag_gamma.real - 1.0)
    h1 = params["h0"] + params["hexchange"] + 0.5 * MS * params["nx"]
    h2 = params["h0"] + params["hexchange"] + MS * params["nz"]
    dynamic_k_frequency = GAMMA0 * math.sqrt(h1 * h2)
    dynamic_k_shift = abs(dynamic_k_frequency / no_demag_k.real - 1.0)
    require(dynamic_gamma_shift > 0.1 and dynamic_k_shift > 0.1, "dynamic dipolar shift is not separated from the same-bias exchange-only control")
    observed_k_shift = min(abs(value.real / no_demag_k.real - 1.0) for value in positive_sets["plus"])
    require(observed_k_shift > 0.1, "observed signed-k hybrid roots do not resolve a dynamic-demag shift from the same-bias no-demag control")
    print("PASS periodic demag NEP oracle: Gamma Kittel return, finite-cap Green quadrature, pinned u0, Dirichlet Gamma_out, signed +/-k hybrid roots, passive damping and no-demag shift")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gamma", required=True, type=Path, help="published Gamma dispersive_nep.v1 spectrum JSON")
    parser.add_argument("--plus", required=True, type=Path, help="published +k spectrum JSON")
    parser.add_argument("--minus", required=True, type=Path, help="published -k spectrum JSON")
    parser.add_argument("--equilibrium-u0", type=Path, help="explicit provided u0 byte source; defaults to the path in the resolved plan")
    args = parser.parse_args()
    check(args.gamma, args.plus, args.minus, args.equilibrium_u0)


if __name__ == "__main__":
    main()
