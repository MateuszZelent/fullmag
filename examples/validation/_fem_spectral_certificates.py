"""Numerical acceptance checks for the independent FEM example oracles.

Keep this module free of Fullmag bindings. Values must come from the published
JSON, including redundant frequency, decay, flags and residual certificates.
"""

from __future__ import annotations

import cmath
import hashlib
import json
import math
from pathlib import Path
import re
import struct
from typing import Any

if __package__:
    from ._fem_execution_attestation import require_fem_execution
else:
    from _fem_execution_attestation import require_fem_execution


def bounded(value: Any, label: str, high: float, *, low: float = 0.0) -> float:
    """Check a JSON number without treating a boolean as a zero residual."""
    if type(value) not in (int, float) or not low <= value <= high or not math.isfinite(value):
        raise AssertionError(f"{label} must be finite in [{low}, {high}], got {value!r}")
    return value


def check_nep_certificates(spectrum: dict[str, Any], *, gamma_sector: bool) -> None:
    modes = spectrum["modes"]
    if not isinstance(modes, list) or not modes:
        raise AssertionError("NEP spectrum has no accepted modes")
    found, rejected = spectrum["candidate_count"], spectrum["rejected_candidate_count"]
    if type(found) is not int or type(rejected) is not int or rejected < 0 or found - rejected != len(modes):
        raise AssertionError("inconsistent NEP candidate counts")
    if spectrum["evolution_convention"] != "exp(+i*omega*t)":
        raise AssertionError("unexpected NEP time convention")
    for key in ("equilibrium_max_torque_a_per_m", "equilibrium_rms_torque_a_per_m"):
        bounded(spectrum[key], key, math.inf)
    bounded(spectrum["equilibrium_rms_relative_torque"], "relative torque", 1.0e-6)
    params = spectrum["parameters"]
    tol = bounded(params["backward_error_tol"], "backward error tolerance", 1.0e-3)
    minimum = bounded(params["min_magnetic_participation"], "minimum participation", 1.0)
    if tol == 0.0 or minimum == 0.0:
        raise AssertionError("NEP error tolerance and minimum participation must be positive")
    omega_min = math.tau * bounded(params["frequency_min_hz"], "minimum frequency", math.inf)
    omega_max = math.tau * bounded(params["frequency_max_hz"], "maximum frequency", math.inf)
    if not 0.0 < omega_min < omega_max < math.inf:
        raise AssertionError("invalid NEP angular frequency window")
    # Only Gamma has a real-coefficient symmetry certificate.
    expected_flags = 0x3F if gamma_sector else 0x1F
    for index, mode in enumerate(modes):
        if type(mode["mode_index"]) is not int or mode["mode_index"] != index:
            raise AssertionError(f"NEP mode index mismatch at row {index}")
        if type(mode["certificate_flags"]) is not int or mode["certificate_flags"] != expected_flags:
            raise AssertionError(f"wrong NEP certificate flags at row {index}")
        bounded(mode["schur_backward_error"], "Schur residual", tol)
        bounded(mode["acoustic_backward_error"], "acoustic block residual", tol)
        bounded(mode["acoustic_pole_separation"], "acoustic pole separation", 1.0, low=1.0e-10)
        bounded(mode["max_block_residual"], "coupled block residual", min(tol, 1.0e-8))
        bounded(mode["magnetic_participation"], "magnetic participation", 1.0, low=minimum)
        real, imag = mode["omega_rad_s"]
        bounded(real, "angular frequency", omega_max, low=omega_min)
        bounded(imag, "passive decay", math.inf, low=-1.0e-12 * max(real, 1.0))
        frequency = bounded(mode["frequency_hz"], "frequency", math.inf)
        if not math.isclose(frequency, real / math.tau, rel_tol=2.0e-15):
            raise AssertionError("frequency_hz differs from Re(omega)/(2*pi)")
        bounded(mode["decay_rate_per_s"], "decay rate", imag, low=imag)


def read_nep_plan(directory: Path, spectrum: dict[str, Any]) -> dict[str, Any]:
    """Bind the plan to its sorted-key UTF-8 digest without reformatting FP64."""
    if spectrum["resolved_plan_descriptor"] != "resolved_fem_nep_plan.json":
        raise AssertionError("unexpected NEP plan filename")
    raw = (directory / "resolved_fem_nep_plan.json").read_bytes()
    plan = json.loads(raw)
    if hashlib.sha256(raw).hexdigest() == spectrum["resolved_plan_sha256"]:
        return plan
    # Earlier v1 descriptors are pretty-printed. Preserve quoted strings and
    # numerical tokens exactly when removing insignificant JSON whitespace.
    compact = re.sub(
        rb'"(?:[^"\\]|\\.)*"|[ \t\r\n]+',
        lambda match: match[0] if match[0].startswith(b'"') else b"",
        raw,
    )
    if hashlib.sha256(compact).hexdigest() != spectrum["resolved_plan_sha256"]:
        raise AssertionError("resolved NEP plan differs from its canonical SHA-256")
    return plan


def _slab_average_weights(plan: dict[str, Any]) -> list[float]:
    """Integrals of the P1 shape functions, normalized by the magnetic volume."""
    mesh = plan["mesh"]
    nodes, cells = mesh["nodes"], mesh["cells"]
    segments = [s for s in plan["object_segments"] if s["object_id"] == "elastic-slab"]
    if len(segments) != 1:
        raise AssertionError("expected one elastic-slab segment")
    slab = segments[0]
    start = slab["element_start"]
    weights = [0.0] * len(nodes)
    for cell in range(start, start + slab["element_count"]):
        lo, hi = cells["offsets"][cell:cell + 2]
        ids = cells["nodes"][lo:hi]
        if cells["types"][cell] != "tet4" or len(ids) != 4 or min(ids) < 0:
            raise AssertionError("expected P1 slab tetrahedra")
        origin = nodes[ids[0]]
        a, b, c = [[x - y for x, y in zip(nodes[i], origin)] for i in ids[1:]]
        det = sum(a[i] * (b[i - 2] * c[i - 1] - b[i - 1] * c[i - 2]) for i in range(3))
        if not math.isfinite(det) or det == 0.0:
            raise AssertionError("invalid tetrahedron in slab integral")
        for i in ids:
            weights[i] += abs(det) / 24.0
    volume = math.fsum(weights)
    if not math.isclose(volume, (45.0e-9)**2 * 16.0e-9, rel_tol=1.0e-10):
        raise AssertionError("resolved P1 volume differs from the reference slab")
    return [weight / volume for weight in weights]


def check_slab_fields(
    directory: Path, spectrum: dict[str, Any], plan: dict[str, Any],
    *, rho: float, eta: float, c11: float, b1: float,
) -> None:
    """Check the periodic envelopes and an independent integrated elastic row.

    For m0=(1,1,0)/sqrt(2), e1=(-1,1,0)/sqrt(2) and the B1-only hexagonal
    law, delta sigma_xx = -B1 q1. A constant x test function in the periodic
    envelope gives [C11 k^2 + rho lambda (lambda+eta)] <ux> = i k B1 <q1>.
    This checks the sign and relative phase which eigenvalues alone cannot.
    """
    if spectrum["mode_fields"] != "mode_fields.zarr":
        raise AssertionError("unexpected NEP mode field store")
    store = directory / "mode_fields.zarr"
    attrs = json.loads((store / ".zattrs").read_bytes())
    meta = json.loads((store / ".zarray").read_bytes())
    weights = _slab_average_weights(plan)
    n = len(weights)
    k = spectrum["parameters"]["k_vector"]
    if (attrs["node_count"] != n or attrs["complex_layout"] != "re_im"
            or attrs["spatial_representation"] != "periodic_bloch_envelope"
            or attrs["k_vector_rad_per_m"] != k
            or attrs["tangent_q"] != {"shape": [n, 2, 2], "offset": 0, "unit": "1"}
            or attrs["displacement_u"] != {"shape": [n, 3, 2], "offset": 4 * n, "unit": "m"}
            or meta["shape"] != [len(spectrum["modes"]), 10 * n]
            or meta["chunks"] != [1, 10 * n] or meta["dtype"] != "<f8"
            or meta["order"] != "C" or meta["compressor"] is not None
            or meta["filters"] is not None or meta["dimension_separator"] != "."):
        raise AssertionError("inconsistent NEP mode field layout or signed wave vector")
    if k[1:] != [0.0, 0.0] or not plan["mesh"]["periodic_node_pairs"]:
        raise AssertionError("expected an x-directed periodic slab")
    for mode in spectrum["modes"]:
        index = mode["mode_index"]
        raw = (store / f"{index}.0").read_bytes()
        if len(raw) != 80 * n:
            raise AssertionError(f"invalid field chunk length at mode {index}")
        fields = struct.unpack(f"<{10 * n}d", raw)
        if not all(map(math.isfinite, fields)) or not any(fields[:4 * n]):
            raise AssertionError(f"missing magnetic mode or nonfinite field at mode {index}")
        for pair in plan["mesh"]["periodic_node_pairs"]:
            a, b = pair["node_a"], pair["node_b"]
            if not (0 <= a < n and 0 <= b < n):
                raise AssertionError("invalid periodic node index")
            for offset, width in ((0, 4), (4 * n, 6)):
                i, j = offset + width * a, offset + width * b
                if fields[i:i + width] != fields[j:j + width]:
                    raise AssertionError(f"Bloch envelope discontinuous at mode {index}, nodes {a}, {b}")
        q1 = [complex(*fields[4*i:4*i + 2]) for i in range(n)]
        ux = [complex(*fields[4*n + 6*i:4*n + 6*i + 2]) for i in range(n)]
        mean_q = sum(w * v for w, v in zip(weights, q1))
        mean_u = sum(w * v for w, v in zip(weights, ux))
        lam = 1j * complex(*mode["omega_rad_s"])
        impedance = c11 * k[0]**2 + rho * lam * (lam + eta)
        load = 1j * k[0] * b1 * mean_q
        # The zero-k driving term vanishes. Use the stress scale across
        # one film thickness there to avoid dividing by a zero amplitude.
        scale = abs(b1) * max(map(abs, q1)) * (abs(k[0]) or 1.0 / 16.0e-9)
        residual = abs(impedance * mean_u - load)
        if not 0.0 < scale < math.inf or not residual <= 1.0e-7 * scale:
            raise AssertionError(f"integrated longitudinal Bloch equation failed at mode {index}")


def check_hill_certificates(
    analysis: dict[str, Any],
    *,
    temporal_replicas: bool,
    goldstone: bool,
    omega: float,
    num_exponents: int,
    saved_phases: int,
    reduced_nodes: int | None = None,
    expected_device: str = "cpu",
    execution_row: dict[str, Any] | None = None,
    expected_executor: str | None = None,
    uses_periodic_bloch_demag: bool = False,
) -> None:
    if expected_device not in {"cpu", "gpu"}:
        raise AssertionError("expected Hill device must be cpu or gpu")
    if expected_device == "gpu":
        if not temporal_replicas:
            raise AssertionError("GPU Hill execution requires both temporal replica certificates")
        if not isinstance(execution_row, dict) or execution_row.get("analysis") != analysis:
            raise AssertionError("GPU Hill validation requires an execution row with the same analysis")
        executor = expected_executor or (
            "mfem_cuda_periodic_fourier_hill_v1"
            if reduced_nodes is not None
            else "mfem_cuda_fourier_hill_v1"
        )
        periodic = executor == "mfem_cuda_periodic_fourier_hill_v1"
        if periodic != (reduced_nodes is not None) or (periodic and goldstone):
            raise AssertionError("incorrect GPU Hill executor for this orbit and sector")
        try:
            require_fem_execution(
                execution_row,
                expected_backend="fem",
                expected_device="gpu",
                expected_executor=executor,
                expected_linear_solver="cusolverDnXgeev",
                expected_linear_solver_execution="cuda_with_host_workspace",
                expected_host_solver_fallback=False,
                minimum_linear_solve_count=2,
            )
        except ValueError as error:
            raise AssertionError(f"GPU Hill execution attestation failed: {error}") from error
        receipt = execution_row["execution"]["receipt"]
        if (
            type(receipt.get("abi_version")) is not int
            or receipt["abi_version"] != 1
            or type(receipt.get("struct_size")) is not int
            or receipt["struct_size"] != 128
        ):
            raise AssertionError("GPU Hill receipt has an unsupported native ABI")

    bounded(analysis["max_backward_error"], "Hill residual", 1.0e-8)
    bounded(analysis["orbit_relative_gilbert_residual"], "Gilbert residual", 1.0e-8)
    bounded(analysis["spectrum_refinement_relative_error"], "K/K+1 error", 1.0e-5)
    bounded(analysis["maximum_outer_harmonic_fraction"], "outer Hill tail", 1.0e-3)
    k, refined = analysis["hill_harmonics"], analysis["refinement_hill_harmonics"]
    if type(k) is not int or type(refined) is not int or not 1 <= k <= 31 or refined != k + 1:
        raise AssertionError("expected K and K+1 Hill truncations")
    replica = analysis.get("replica_shift_relative_error")
    if temporal_replicas:
        bounded(replica, "temporal replica error", 1.0e-5)
    elif replica is not None:
        raise AssertionError("a fixed-Q traveling wave has no same-Q temporal replica")
    distance = analysis.get("goldstone_multiplier_distance")
    if goldstone:
        bounded(distance, "Gamma Goldstone multiplier distance", 1.0e-6)
    elif distance is not None:
        raise AssertionError("Goldstone certification requires an autonomous orbit at Gamma")

    phases, active = analysis["operator_phase_count"], analysis["active_node_count"]
    dimension, samples = analysis["complex_matrix_dimension"], analysis["field_evaluations"]
    if any(type(x) is not int or x < 1 for x in (phases, active, dimension, samples)):
        raise AssertionError("invalid Hill dimensions or field sample count")
    if not 2 * k + 1 <= saved_phases <= 128 or phases != (max(saved_phases, 4 * refined + 1) | 1):
        raise AssertionError("Hill phase grid differs from the dealiased sampling rule")
    independent = active if reduced_nodes is None else reduced_nodes
    tangent = 2 * independent
    if not (1 <= independent <= active and 1 <= num_exponents <= tangent):
        raise AssertionError("invalid independent node or exponent count")
    if dimension != tangent * (2 * refined + 1):
        raise AssertionError("Hill K+1 dimension differs from the tangent space")
    if expected_device == "cpu" and dimension > 512:
        raise AssertionError("CPU Hill K+1 dimension exceeds the volume limit")
    if expected_device == "gpu":
        # Count one analytic field JVP per tangent direction. A complex
        # direction also counts as one JVP when split across two real solves.
        expected = {phases * (1 + tangent)}
    elif temporal_replicas:
        expected = {phases * (1 + 2 * tangent)}
        if reduced_nodes is None and 2 * tangent * phases > 2048:
            raise AssertionError("centered field work exceeds the volume limit")
    else:
        # Legacy v1 evaluated both bands. Newer v1 reuses the K+1 operator.
        expected = {
            phases * (1 + dimension),
            phases * (1 + dimension + tangent * (2 * k + 1)),
        }
    if samples not in expected or (expected_device == "cpu" and samples > 4096):
        raise AssertionError("Hill field work is inconsistent with its sector and band")
    if expected_device == "gpu" and uses_periodic_bloch_demag:
        if reduced_nodes is None or not executor.startswith("mfem_cuda_periodic_"):
            raise AssertionError("periodic Bloch demag requires a periodic-cell GPU executor and reduced mesh")
        minimum_solves = 2 + phases * (1 + tangent)
        if execution_row["execution"]["receipt"]["linear_solve_count"] < minimum_solves:
            raise AssertionError("periodic Bloch demag receipt omits certified Poisson right-hand sides")

    def pairs(name: str) -> list[complex]:
        values = analysis[name]
        if not isinstance(values, list) or len(values) != num_exponents:
            raise AssertionError(f"{name} must contain every requested exponent")
        result = []
        for pair in values:
            if not isinstance(pair, list) or len(pair) != 2:
                raise AssertionError(f"invalid complex pair in {name}")
            for component in pair:
                bounded(component, name, math.inf, low=-math.inf)
            result.append(complex(*pair))
        return result

    if bounded(omega, "pump angular frequency", math.inf) == 0.0:
        raise AssertionError("zero pump angular frequency")
    exponents = pairs("exponents_per_s")
    multipliers = pairs("multipliers")
    for mu, rho in zip(exponents, multipliers, strict=True):
        if temporal_replicas and not -0.5 * omega <= mu.imag < 0.5 * omega:
            raise AssertionError("exponent lies outside the principal Floquet strip")
        try:
            expected_rho = cmath.exp(math.tau * mu / omega)
        except (OverflowError, ValueError) as exc:
            raise AssertionError("Floquet multiplier is not representable") from exc
        if not cmath.isclose(rho, expected_rho, rel_tol=2.0e-14, abs_tol=8 * math.ulp(0.0)):
            raise AssertionError("Floquet multiplier differs from exp(2*pi*mu/omega)")
    growth = max(mu.real for mu in exponents)
    bounded(analysis["max_growth_per_s"], "maximum growth", growth, low=growth)
    error = max(
        analysis["max_backward_error"], analysis["orbit_relative_gilbert_residual"],
        analysis["spectrum_refinement_relative_error"], replica or 0.0,
    )
    resolution = max(omega, 1.0) * (1.0e-8 + error)
    reported = bounded(analysis["growth_sign_resolution_per_s"], "growth resolution", math.inf)
    if not math.isclose(reported, resolution, rel_tol=2.0e-14):
        raise AssertionError("growth sign resolution disagrees with error certificates")
    sign = "near_neutral" if abs(growth) <= reported else "positive" if growth > 0 else "negative"
    if analysis["leading_exponent_sign"] != sign:
        raise AssertionError("leading growth sign disagrees with the resolved spectrum")
    if goldstone:
        # Fixed-Q traveling waves do not identify modes modulo i*omega.
        # An omitted phase line must not outrank a published decaying mode.
        nearest = min(
            (abs(rho - 1.0) for mu, rho in zip(exponents, multipliers, strict=True)
             if temporal_replicas or abs(mu.imag) < 0.5 * omega),
            default=math.inf,
        )
        lower = math.log1p(-distance) * (omega / math.tau) - resolution
        required = (temporal_replicas and num_exponents == tangent) or min(
            mu.real for mu in exponents
        ) < lower
        tolerance = 128.0 * math.ulp(1.0)
        if nearest + tolerance < distance or (
            required and (nearest > 1.0e-6 or abs(nearest - distance) > tolerance)
        ):
            raise AssertionError("leading spectrum contradicts the Goldstone certificate")
