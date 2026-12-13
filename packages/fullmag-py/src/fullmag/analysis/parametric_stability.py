"""Envelope growth, resonant-pair thresholds and certified Floquet crossings."""

from __future__ import annotations

import cmath
import json
from dataclasses import dataclass, replace
from math import hypot, inf, isclose, isfinite, log1p, sqrt, tau, ulp
from pathlib import Path
from typing import Literal

Wavevector = tuple[float, float, float]


@dataclass(frozen=True)
class FloquetStabilitySample:
    """Published stability and provenance at one point of a periodic branch."""

    point_index: int
    point_certificate_sha256: str
    phase_samples_sha256: str
    pump_angular_frequency_rad_s: float
    max_growth_per_s: float
    growth_sign_resolution_per_s: float
    leading_exponent_sign: Literal["negative", "near_neutral", "positive"]
    current_density_a_per_m2: float | None = None
    transverse_growth_per_s: float | None = None
    transverse_exponent_sign: Literal["negative", "near_neutral", "positive"] | None = None

    @property
    def crossing_sign(self) -> Literal["negative", "near_neutral", "positive"]:
        """Use the transverse rate for a current-driven autonomous cycle."""
        return self.transverse_exponent_sign or self.leading_exponent_sign


@dataclass(frozen=True)
class FloquetStabilityCrossing:
    """Opposite resolved signs in continuation order in one signed Bloch sector."""

    source_orbit_stage_id: str
    source_physics_sha256: str
    modulation_q_rad_per_m: Wavevector
    before: FloquetStabilitySample
    after: FloquetStabilitySample


def lighthill_sideband_growth(
    *,
    frequency_curvature_rad_m2_per_s: float,
    kerr_coefficient_rad_per_s: float,
    action: float,
    q_rad_per_m: float,
) -> float:
    """Return exponential growth in s^-1 for a lossless narrowband envelope.

    Use the axial or directional curvature at the carrier and the Kerr
    coefficient in the same dimensionless action convention as the orbit.
    The input q is a signed sideband offset from the carrier in rad/m.
    """
    if not isfinite(action) or action < 0.0:
        raise ValueError("action must be finite and nonnegative")
    if not all(map(isfinite, (
        frequency_curvature_rad_m2_per_s, kerr_coefficient_rad_per_s, q_rad_per_m,
    ))):
        raise ValueError("curvature, Kerr coefficient and q must be finite")
    dispersion = (0.5 * frequency_curvature_rad_m2_per_s * q_rad_per_m) * q_rad_per_m
    coupled_dispersion = dispersion + 2.0 * (kerr_coefficient_rad_per_s * action)
    if not isfinite(dispersion) or not isfinite(coupled_dispersion):
        raise ValueError("sideband frequency shifts must be finite")
    if dispersion == 0.0 or coupled_dispersion == 0.0:
        return 0.0
    if (dispersion > 0.0) == (coupled_dispersion > 0.0):
        return 0.0
    return sqrt(abs(dispersion)) * sqrt(abs(coupled_dispersion))


def suhl_pair_threshold(
    *,
    order: Literal[1, 2],
    damping_1_per_s: float,
    damping_2_per_s: float,
    detuning_rad_s: float,
    coupling_per_s: complex,
    detuning_slope_rad_s: float = 0.0,
) -> float:
    """Return the pump action at onset for a damped three- or four-magnon pair.

    Coupling is the complex coefficient of A (order 1) or A² (order 2) in
    the generator, where p = |A|² is dimensionless. Detuning is omega_1 +
    omega_2 - order * omega_p at zero action. In order 2, the optional
    detuning slope includes the frequency shifts of the pump and daughters.
    Infinity means this pair model has no interval with positive growth.
    """
    if type(order) is not int or order not in (1, 2):
        raise ValueError("order must be 1 (three-magnon) or 2 (four-magnon)")
    rates = (damping_1_per_s, damping_2_per_s)
    if any(not isfinite(damping) or damping <= 0.0 for damping in rates):
        raise ValueError("damping rates must be finite and positive")
    coupling = hypot(coupling_per_s.real, coupling_per_s.imag)
    if not all(map(isfinite, (coupling, detuning_rad_s, detuning_slope_rad_s))):
        raise ValueError("coupling and detuning must be finite")
    if order == 1 and detuning_slope_rad_s != 0.0:
        raise ValueError("a detuning slope is supported for order 2")
    if coupling == 0.0:
        return inf

    damping_scale = max(rates)
    relative_amplitude = sqrt(min(rates)) / sqrt(damping_scale)
    geometric_damping = damping_scale * relative_amplitude
    damping_ratio = relative_amplitude / (1.0 + relative_amplitude * relative_amplitude)
    detuning = damping_ratio * detuning_rad_s
    if detuning_slope_rad_s == 0.0:
        threshold_amplitude = hypot(geometric_damping, detuning) / coupling
        return threshold_amplitude * threshold_amplitude if order == 1 else threshold_amplitude

    slope = damping_ratio * detuning_slope_rad_s
    scale = max(coupling, geometric_damping, abs(detuning), abs(slope))
    w, gamma, delta, slope = (
        coupling / scale, geometric_damping / scale, detuning / scale, slope / scale
    )
    # Growth occurs where a*p² + b*p - c > 0. The stable starting point
    # and positive discriminant select the first root with growing points above it.
    a = (w - abs(slope)) * (w + abs(slope))
    b = -2.0 * delta * slope
    c = gamma * gamma + delta * delta
    discriminant = b * b + 4.0 * a * c
    # Cancellation near a double root cannot establish a growing interval.
    discriminant_resolution = 4.0 * ulp(b * b) if a < 0.0 else 0.0
    if discriminant <= discriminant_resolution or (a <= 0.0 and b <= 0.0):
        return inf
    if b >= 0.0:
        return 2.0 * c / (b + sqrt(discriminant))
    return (sqrt(discriminant) - b) / (2.0 * a)


def _wavevector(value: list[float]) -> Wavevector:
    if (
        not isinstance(value, list) or len(value) != 3
        or any(type(x) not in (int, float) or not isfinite(x) for x in value)
    ):
        raise ValueError("Bloch sectors require finite Cartesian wavevectors")
    x, y, z = value
    return (float(x), float(y), float(z))


def _digest(value: object) -> str:
    if not isinstance(value, str) or len(value) != 64 or set(value) - set("0123456789abcdef"):
        raise ValueError("invalid SHA-256 certificate in Floquet stability artifact")
    return value


def _finite_scalar(value: object, label: str) -> float:
    if (
        isinstance(value, bool)
        or not isinstance(value, (int, float))
        or not isfinite(value)
    ):
        raise ValueError(f"{label} must be a finite scalar")
    return float(value)


def _floquet_pairs(
    spectrum: dict,
    omega: float,
    *,
    temporal_replicas: bool,
) -> tuple[list[tuple[float, float]], list[complex]]:
    raw_exponents = spectrum["exponents_per_s"]
    raw_multipliers = spectrum["multipliers"]
    if (
        not isinstance(raw_exponents, list)
        or not raw_exponents
        or not isinstance(raw_multipliers, list)
        or len(raw_multipliers) != len(raw_exponents)
    ):
        raise ValueError("Floquet exponents and multipliers must be nonempty paired lists")

    exponents = []
    multipliers = []
    for exponent, multiplier in zip(raw_exponents, raw_multipliers, strict=True):
        if not isinstance(exponent, list) or len(exponent) != 2:
            raise ValueError("Floquet exponents must be [real, imaginary] pairs")
        real, imaginary = (
            _finite_scalar(value, "Floquet exponent component") for value in exponent
        )
        if temporal_replicas and not -0.5 * omega <= imaginary < 0.5 * omega:
            raise ValueError("HBM Floquet exponent lies outside the principal strip")
        if not isinstance(multiplier, list) or len(multiplier) != 2:
            raise ValueError("Floquet multipliers must be [real, imaginary] pairs")
        value = complex(
            _finite_scalar(multiplier[0], "Floquet multiplier component"),
            _finite_scalar(multiplier[1], "Floquet multiplier component"),
        )
        try:
            expected = cmath.exp(complex(tau * real / omega, tau * imaginary / omega))
        except (OverflowError, ValueError) as error:
            raise ValueError("Floquet multiplier is not representable") from error
        if (
            not cmath.isfinite(expected)
            or abs(value - expected) > 128.0 * ulp(abs(expected))
        ):
            raise ValueError("Floquet multipliers disagree with their exponents")
        exponents.append((real, imaginary))
        multipliers.append(value)
    return exponents, multipliers


def _spectral_error_resolution(
    spectrum: dict,
    omega: float,
    *,
    temporal_replicas: bool,
    orbit_residual_tolerance: float | None,
) -> float:
    hill_error = _finite_scalar(spectrum["max_backward_error"], "Hill residual")
    orbit_error = _finite_scalar(
        spectrum["orbit_relative_gilbert_residual"], "orbit residual"
    )
    refinement_error = _finite_scalar(
        spectrum["spectrum_refinement_relative_error"], "spectrum refinement error"
    )
    outer_fraction = _finite_scalar(
        spectrum["maximum_outer_harmonic_fraction"], "outer harmonic fraction"
    )
    if not (
        0.0 <= hill_error <= 1.0e-8
        and 0.0 <= refinement_error <= 1.0e-5
        and 0.0 <= outer_fraction <= 1.0e-3
    ):
        raise ValueError("Floquet residual or truncation certificate is outside its accepted bound")
    if not 0.0 <= orbit_error < 1.0:
        raise ValueError("Floquet orbit residual is outside its accepted bound")
    if orbit_residual_tolerance is not None and orbit_error > orbit_residual_tolerance:
        raise ValueError("Floquet orbit residual exceeds its source-orbit tolerance")

    replica_value = spectrum.get("replica_shift_relative_error")
    if temporal_replicas:
        if replica_value is None:
            raise ValueError("HBM spectrum is missing its temporal replica certificate")
        replica_error = _finite_scalar(replica_value, "replica shift error")
        if replica_error < 0.0 or replica_error > 1.0e-5:
            raise ValueError("Floquet replica shift certificate is outside its accepted bound")
    else:
        if replica_value is not None:
            raise ValueError("TW spectrum must not carry a temporal replica certificate")
        replica_error = 0.0

    expected = max(omega, 1.0) * (
        max(hill_error, orbit_error, refinement_error, replica_error) + 1.0e-8
    )
    reported = _finite_scalar(
        spectrum["growth_sign_resolution_per_s"], "growth sign resolution"
    )
    if reported <= 0.0 or not isclose(reported, expected, rel_tol=2.0e-14):
        raise ValueError(
            "Floquet growth resolution disagrees with its spectral error certificates"
        )
    return reported


def _stability_sample(
    record: dict,
    q: Wavevector,
    *,
    manifest: dict,
    orbit_residual_tolerance: float | None,
) -> FloquetStabilitySample:
    source_orbit_kind = manifest["source_orbit_kind"]
    parameters = manifest["parameters"]
    index = record["source_point_index"]
    if type(index) is not int or index < 0:
        raise ValueError("Floquet source point index must be a nonnegative integer")
    omega = _finite_scalar(record["pump_angular_frequency_rad_s"], "pump frequency")
    if omega <= 0.0:
        raise ValueError("pump angular frequency must be positive")
    spectrum = record["analysis"]
    if not isinstance(spectrum, dict):
        raise ValueError("Floquet analysis must be an object")
    temporal_replicas = source_orbit_kind != "tw_bloch_s2_conservative_nnm"
    exponents, multipliers = _floquet_pairs(
        spectrum, omega, temporal_replicas=temporal_replicas
    )
    requested = parameters.get("num_exponents")
    active_nodes = spectrum.get("active_node_count")
    if (
        type(requested) is not int
        or requested != len(exponents)
        or type(active_nodes) is not int
        or active_nodes <= 0
        or len(exponents) > 2 * active_nodes
    ):
        raise ValueError("Floquet spectrum count disagrees with its requested or active dimensions")

    growth = _finite_scalar(spectrum["max_growth_per_s"], "maximum growth")
    exponent_growth = max(real for real, _ in exponents)
    if growth != exponent_growth:
        raise ValueError("Floquet maximum growth disagrees with emitted exponents")
    resolution = _spectral_error_resolution(
        spectrum,
        omega,
        temporal_replicas=temporal_replicas,
        orbit_residual_tolerance=orbit_residual_tolerance,
    )
    if growth > resolution:
        sign = "positive"
    elif growth < -resolution:
        sign = "negative"
    else:
        sign = "near_neutral"
    if spectrum["leading_exponent_sign"] != sign:
        raise ValueError("Floquet growth sign disagrees with certified resolution")

    goldstone_distance = spectrum.get("goldstone_multiplier_distance")
    is_dc = source_orbit_kind == "auto_oscillator"
    forced = source_orbit_kind in {"driven_frc", "periodic_driven_frc_2b"}
    if goldstone_distance is None:
        if is_dc or (not forced and q == (0.0, 0.0, 0.0)):
            raise ValueError("missing autonomous Goldstone phase certificate at Gamma")
    else:
        if forced:
            raise ValueError("forced source must not carry a Floquet Goldstone certificate")
        distance = _finite_scalar(goldstone_distance, "Goldstone multiplier distance")
        phase_tolerance = _finite_scalar(
            parameters.get("goldstone_multiplier_tol"), "Goldstone multiplier tolerance"
        )
        if (
            q != (0.0, 0.0, 0.0)
            or not 0.0 < phase_tolerance <= 1.0e-2
            or not 0.0 <= distance <= phase_tolerance
        ):
            raise ValueError("invalid Floquet Goldstone certificate or tolerance")

        # TW keeps raw fixed-Q exponents, so a temporal replica outside the
        # principal band must not stand in for the phase line at Gamma.
        phase_candidates = [
            abs(multiplier - 1.0)
            for (_, imaginary), multiplier in zip(exponents, multipliers, strict=True)
            if temporal_replicas or abs(imaginary) < 0.5 * omega
        ]
        roundoff = 128.0 * ulp(1.0)
        nearest = min(phase_candidates, default=inf)
        if nearest + roundoff < distance:
            raise ValueError("Goldstone certificate contradicts the emitted Floquet spectrum")

        lower_growth_bound = log1p(-distance) * (omega / tau) - resolution
        phase_is_required = (
            temporal_replicas and len(exponents) == 2 * active_nodes
        ) or any(real < lower_growth_bound for real, _ in exponents)
        phase_is_present = nearest <= phase_tolerance and abs(nearest - distance) <= roundoff
        if phase_is_required and not phase_is_present:
            raise ValueError(
                "Goldstone phase certificate requires a phase line in the emitted spectrum"
            )

        upper_growth_bound = log1p(distance) * (omega / tau) + resolution
        if growth <= upper_growth_bound:
            sign = "near_neutral"

    sample = FloquetStabilitySample(
        point_index=index,
        point_certificate_sha256=_digest(record["source_point_certificate_sha256"]),
        phase_samples_sha256=_digest(record["source_phase_samples_sha256"]),
        pump_angular_frequency_rad_s=omega,
        max_growth_per_s=growth,
        growth_sign_resolution_per_s=resolution,
        leading_exponent_sign=sign,
    )
    if is_dc and goldstone_distance is not None:
        # All 2C modes use the principal HBM strip, so distances and
        # exponents remain in the same order, including repeated values.
        return _dc_sample(
            manifest, record, sample, phase_candidates, phase_is_present,
            (lower_growth_bound, upper_growth_bound),
        )
    if record.get("dc_torque_linearized") is not None:
        raise ValueError("unexpected DC torque certificate for this source")
    return sample


def _zero_rf(value: object) -> bool:
    return (
        isinstance(value, list)
        and len(value) == 3
        and all(type(x) in (float, int) and x == 0 for x in value)
    )


def _gpu_hill_executor(manifest: dict) -> str | None:
    """Bind the engine to the orbit kind before reading per-solve receipts."""
    engine = manifest.get("engine", "")
    if not isinstance(engine, str):
        raise ValueError("malformed Hill engine identifier")
    if manifest.get("resolved_device") != "gpu":
        if manifest.get("requested_device") in {"gpu", "cuda"} or engine.startswith("mfem_cuda_"):
            raise ValueError("GPU Hill request or engine has no matching GPU result")
        return None
    executors = {
        "conservative_nnm": "mfem_cuda_fourier_hill_v1",
        "driven_frc": "mfem_cuda_fourier_hill_v1",
        "periodic_driven_frc_2b": "mfem_cuda_periodic_fourier_hill_v1",
        "auto_oscillator": "mfem_cuda_dc_fourier_hill_v1",
    }
    if (
        manifest["requested_device"] != "gpu"
        or manifest["resolved_backend"] != "fem"
        or manifest["resolved_precision"] != "double"
        or not engine
        or engine != executors.get(manifest["source_orbit_kind"])
    ):
        raise ValueError("inconsistent GPU Hill backend, precision or source engine")
    _digest(manifest["source_orbit_manifest_sha256"])
    return engine


def _gpu_hill_identity(record: dict, engine: str) -> tuple[str, int, int, int]:
    """Require a native FP64 Hill solve on the same board for every sample."""
    execution = record["execution"]
    request = execution["requested_execution"]
    resolved = execution["resolved_execution"]
    receipt = execution["receipt"]
    ordinal = resolved["device_ordinal"]
    uuid = resolved["device_uuid"]
    cc = resolved["compute_capability"]
    if (
        request["device"] != "gpu"
        or request["mode"] != "strict"
        or request["precision"] != "double"
        or resolved["backend"] != "fem"
        or resolved["device"] != "gpu"
        or resolved["precision"] != "double"
        or resolved["executor"] != engine
        or resolved["linear_solver"] != "cusolverDnXgeev"
        or resolved["linear_solver_execution"] != "cuda_with_host_workspace"
        or resolved["host_solver_fallback"] is not False
        or resolved["fallback"] not in (None, "none")
        or type(ordinal) is not int
        or ordinal < 0
        or not isinstance(uuid, str)
        or len(uuid) != 32
        or set(uuid) - set("0123456789abcdef")
        or not isinstance(cc, list)
        or len(cc) != 2
        or any(type(value) is not int or value < 0 for value in cc)
        or cc[0] == 0
    ):
        raise ValueError("invalid GPU Hill execution or device identity")
    fields = {
        "abi_version": 1,
        "struct_size": 128,
        "fallback_count": 0,
        "device_ordinal": ordinal,
        "compute_major": cc[0],
        "compute_minor": cc[1],
    }
    if (
        any(type(receipt[key]) is not int or receipt[key] != value for key, value in fields.items())
        or receipt["device_uuid"] != uuid
        or receipt["precision"] != "double"
        or type(receipt["kernel_count"]) is not int
        or receipt["kernel_count"] <= 0
        or type(receipt["linear_solve_count"]) is not int
        or receipt["linear_solve_count"] < 2
    ):
        raise ValueError("invalid native GPU Hill receipt")
    return uuid, ordinal, cc[0], cc[1]


def _dc_hill_dimensions(manifest: dict, record: dict) -> int | None:
    """Bind the full finite FEM LLGS certificate to the source sampling grid."""
    params = manifest["parameters"]
    source = manifest["source_orbit_parameters"]
    a = record["analysis"]
    gpu = manifest["resolved_device"] == "gpu"
    if (
        record.get("spatial_bloch_demag") is not None
        or manifest.get("bloch_phase_convention") is not None
    ):
        raise ValueError("the finite 2C Hill operator cannot carry a spatial Bloch phase")
    # Compact CPU v1 exports only contained the selected exponents and
    # scalar error certificates. Never interpret a partial full record as one.
    if not gpu and not (
        "hill_harmonics" in params
        or "harmonics" in source
        or "output_phase_count" in source
        or "source_mesh_topology_fingerprint_v6" in manifest
        or any(
            key in a
            for key in (
                "hill_harmonics",
                "refinement_hill_harmonics",
                "operator_phase_count",
                "field_evaluations",
            )
        )
    ):
        return None

    k = params["hill_harmonics"]
    saved = source["output_phase_count"]
    active = a["active_node_count"]
    refined = a["refinement_hill_harmonics"]
    phases = a["operator_phase_count"]
    dimension = a["complex_matrix_dimension"]
    work = a["field_evaluations"]
    if (
        any(
            type(value) is not int
            for value in (
                source["harmonics"],
                k,
                a["hill_harmonics"],
                refined,
                saved,
                active,
                phases,
                dimension,
                work,
            )
        )
        or not 1 <= source["harmonics"] <= k <= 31
        or a["hill_harmonics"] != k
        or refined != k + 1
        or not 2 * k + 1 <= saved <= 128
        or phases != (max(saved, 4 * refined + 1) | 1)
        or active < 1
        or dimension != 2 * active * (2 * refined + 1)
        or dimension > (2**31 - 1 if gpu else 512)
        or not 1 <= params["num_exponents"] <= 256
        or work != phases * (1 + (2 if gpu else 4) * active)
        or (not gpu and (work > 4096 or 4 * active * phases > 2048))
    ):
        raise ValueError("2C Hill band, dimensions or field work disagree with the source")
    return active


def _dc_selection(manifest: dict) -> set[int]:
    """Recover the expected source indices without trusting the output row count."""
    controls = manifest["parameters"]
    if (
        manifest["failure"] is not None
        or manifest["resolved_backend"] != "fem"
        or manifest["resolved_device"] not in {"cpu", "gpu"}
        or manifest["resolved_precision"] != "double"
        or controls["orbit_stage_id"] != manifest["source_orbit_stage_id"]
        or controls.get("orbit_method", "hbm_s2") != "hbm_s2"
        or not _zero_rf(manifest["source_rf_cos_a_per_m"])
        or not _zero_rf(manifest["source_rf_sin_a_per_m"])
    ):
        raise ValueError("the 2C source must be a static, completed FEM FP64 LLGS orbit")
    auto = manifest["source_orbit_parameters"]["auto_oscillator"]
    if not isinstance(auto, dict):
        raise ValueError("missing 2C current controls")
    second = auto.get("second_current_density_a_per_m2")
    policy = auto.get("continuation")
    branch = (
        second,
        auto.get("second_seed_angle_rad"),
        auto.get("second_frequency_seed_rad_s"),
        policy,
    )
    if all(value is None for value in branch):
        count = 1
    else:
        first = auto["current_density_a_per_m2"]
        if (
            any(value is None for value in branch)
            or not isinstance(policy, dict)
            or type(second) not in (int, float)
            or not isfinite(second)
            or second == 0.0
            or second == first
            or (second > 0) != (first > 0)
            or type(policy["max_steps"]) is not int
            or not 1 <= policy["max_steps"] <= 10000
        ):
            raise ValueError("inconsistent signed current anchors or PALC length")
        count = 2 + policy["max_steps"]
    selector = controls["arc_step_selector"]
    if selector == "all":
        return set(range(count))
    if selector == "last":
        return {count - 1}
    if (
        not isinstance(selector, list)
        or not selector
        or any(type(i) is not int or not 0 <= i < count for i in selector)
        or selector != sorted(set(selector))
    ):
        raise ValueError("invalid 2C source point selection")
    return set(selector)


def _dc_sample(
    manifest: dict,
    record: dict,
    sample: FloquetStabilitySample,
    distances: list[float],
    matches: bool,
    phase_growth_bounds: tuple[float, float],
) -> FloquetStabilitySample:
    """Resolve growth transverse to one isolated time-translation mode."""

    def scalar(value: object) -> float:
        return _finite_scalar(value, "2C orbit certificate")

    params = manifest["source_orbit_parameters"]
    controls = manifest["parameters"]
    j0 = scalar(params["auto_oscillator"]["current_density_a_per_m2"])
    current = scalar(record["source_current_density_a_per_m2"])
    omega = sample.pump_angular_frequency_rad_s
    if (
        (manifest["resolved_device"] == "cpu" and manifest["engine"] != "fem_cpu_llgs_fourier_hill")
        or params["regime"] != "auto_oscillator"
        or params["method"] != "hbm_s2"
        or manifest["goldstone_policy"] != "autonomous_source_only"
        or manifest["fixed_pump_phase_rad"] is not None
        or record["fixed_pump_phase_rad"] is not None
        or record["dc_torque_linearized"] is not True
        or not _zero_rf(record["pump_rf_cos_a_per_m"])
        or not _zero_rf(record["pump_rf_sin_a_per_m"])
        or scalar(record["source_angular_frequency_rad_s"]) != omega
        or j0 == 0.0
        or current == 0.0
        or (current > 0) != (j0 > 0)
        or (sample.point_index == 0 and current != j0)
        or (
            sample.point_index == 1
            and current != scalar(params["auto_oscillator"]["second_current_density_a_per_m2"])
        )
    ):
        raise ValueError(
            "2C stability requires the accepted signed current, exact period and zero RF"
        )
    result = record["analysis"]
    residual = scalar(record["source_relative_llgs_residual"])
    tolerance = scalar(params["llg_residual_rtol"])
    if (
        residual != scalar(record["source_relative_llg_residual"])
        or not 0.0 < tolerance < 1.0
        or not 0.0 <= residual <= tolerance
        or not 0.0 <= scalar(result["orbit_relative_gilbert_residual"]) <= tolerance
    ):
        raise ValueError("the 2C orbit failed independent full LLGS certification")
    phase_tol = scalar(controls["goldstone_multiplier_tol"])
    exponents = result["exponents_per_s"]
    resolution = sample.growth_sign_resolution_per_s
    # The acceptance disk can contain a distinct decaying or growing mode.
    # Bound phase growth on both sides using the measured phase distance.
    lower, upper = phase_growth_bounds
    rates = [
        real for (real, _), d in zip(exponents, distances, strict=True)
        if d > phase_tol or real < lower or real > upper
    ]
    phases = len(exponents) - len(rates)
    transverse = max(rates, default=None)
    if (not matches or phases != 1) and (transverse is None or transverse <= resolution):
        transverse = None
    sign = "near_neutral"
    if transverse is not None:
        if transverse > resolution:
            sign = "positive"
        elif transverse < -resolution:
            sign = "negative"
    return replace(
        sample,
        current_density_a_per_m2=current,
        transverse_growth_per_s=transverse,
        transverse_exponent_sign=sign,
    )


def floquet_stability_crossings(
    artifact_folder: str | Path,
) -> tuple[FloquetStabilityCrossing, ...]:
    """Bracket sign changes using a completed floquet_stability artifact directory.

    Use the source point index to follow the branch through frequency folds.
    An unresolved sample can lie within a bracket. The reported intervals
    rely on the returned leading spectrum in each fixed signed Q sector.
    For 2C, follow the signed current in continuation order. A unique
    isolated neutral phase mode is excluded only for transverse growth.
    The original maximum and leading sign are retained in each sample.
    FEM GPU results require consistent strict FP64 execution receipts
    for the requested HBM source and every point on the same device.
    """
    folder = Path(artifact_folder)
    manifest = json.loads((folder / "manifest.json").read_text(encoding="utf-8"))
    try:
        if (manifest["schema_version"], manifest["state"], manifest["spectra"]) != (
            "fullmag.floquet_stability.v1",
            "completed",
            "spectra.jsonl",
        ):
            raise ValueError(
                "expected a completed fullmag.floquet_stability.v1 artifact"
            )
        stage_id = manifest["source_orbit_stage_id"]
        if not isinstance(stage_id, str) or not stage_id:
            raise ValueError("Floquet source orbit stage ID must be nonempty")
        source_orbit_kind = manifest["source_orbit_kind"]
        if source_orbit_kind not in {
            "conservative_nnm",
            "auto_oscillator",
            "driven_frc",
            "periodic_driven_frc_2b",
            "tw_bloch_s2_conservative_nnm",
        }:
            raise ValueError("unknown Floquet source orbit kind")
        expected_goldstone_policy = (
            "not_applicable_for_driven_2b"
            if source_orbit_kind == "periodic_driven_frc_2b"
            else "autonomous_source_only"
        )
        if (
            "goldstone_policy" in manifest
            and manifest["goldstone_policy"] != expected_goldstone_policy
        ):
            raise ValueError(
                "Floquet Goldstone policy disagrees with the source orbit kind"
            )
        digest = _digest(manifest["source_physics_sha256"])
        parameters = manifest["parameters"]
        if not isinstance(parameters, dict):
            raise ValueError("Floquet parameters must be an object")
        source_orbit_parameters = manifest.get("source_orbit_parameters")
        if source_orbit_parameters is not None and not isinstance(source_orbit_parameters, dict):
            raise ValueError("Floquet source orbit parameters must be an object")
        orbit_residual_tolerance = None
        if source_orbit_parameters is not None and "llg_residual_rtol" in source_orbit_parameters:
            orbit_residual_tolerance = _finite_scalar(
                source_orbit_parameters["llg_residual_rtol"], "source LLG residual tolerance"
            )
            if not 0.0 < orbit_residual_tolerance < 1.0:
                raise ValueError("source LLG residual tolerance must be in (0, 1)")
        sectors = [_wavevector(q) for q in parameters["modulation_q_grid"]]
        dc = source_orbit_kind == "auto_oscillator"
        if dc and sectors != [(0.0, 0.0, 0.0)]:
            raise ValueError("autonomous 2C has only the finite Q=0 sector")
        dc_indices = _dc_selection(manifest) if dc else None
        gpu_engine = _gpu_hill_executor(manifest)
        gpu_identity = None
        dc_grid = None
        samples: dict[Wavevector, dict[int, FloquetStabilitySample]] = {
            q: {} for q in sectors
        }
        if not sectors or len(samples) != len(sectors):
            raise ValueError("Floquet artifact must have distinct Bloch sectors")
        identities: dict[int, tuple[str, str, float]] = {}
        with (folder / "spectra.jsonl").open(encoding="utf-8") as spectra:
            for line in spectra:
                record = json.loads(line)
                q = _wavevector(record["modulation_q_rad_per_m"])
                if q not in samples:
                    raise ValueError("unexpected Floquet Bloch sector")
                if dc:
                    grid = _dc_hill_dimensions(manifest, record)
                    if identities and grid != dc_grid:
                        raise ValueError("2C spectra use inconsistent dimensions or completeness")
                    dc_grid = grid
                if gpu_engine is not None:
                    device = _gpu_hill_identity(record, gpu_engine)
                    if gpu_identity is not None and device != gpu_identity:
                        raise ValueError("Floquet spectra use different GPU devices")
                    gpu_identity = device
                elif record.get("execution") is not None:
                    raise ValueError("unexpected execution receipt on CPU Hill spectrum")
                sample = _stability_sample(
                    record,
                    q,
                    manifest=manifest,
                    orbit_residual_tolerance=orbit_residual_tolerance,
                )
                if sample.point_index in samples[q]:
                    raise ValueError(
                        "unexpected or repeated point in the Floquet Bloch sectors"
                    )
                identity = (
                    sample.point_certificate_sha256,
                    sample.phase_samples_sha256,
                    sample.pump_angular_frequency_rad_s,
                )
                if identities.setdefault(sample.point_index, identity) != identity:
                    raise ValueError(
                        "Floquet sectors do not share the same source point"
                    )
                topology = manifest.get("source_mesh_topology_fingerprint_v6")
                if (
                    topology is not None
                    and record.get("source_mesh_topology_fingerprint_v6") != topology
                ):
                    raise ValueError("Floquet spectrum has a different source mesh")
                samples[q][sample.point_index] = sample
        if dc_indices is not None and identities.keys() != dc_indices:
            raise ValueError("2C spectra do not cover the selected branch points")
        if not identities or any(
            entries.keys() != identities.keys() for entries in samples.values()
        ):
            raise ValueError("Floquet artifact has incomplete Bloch sectors")
        if (
            type(manifest["sample_count"]) is not int
            or len(identities) * len(sectors) != manifest["sample_count"]
        ):
            raise ValueError("Floquet artifact sample count does not match spectra")
    except (KeyError, TypeError, OverflowError) as error:
        raise ValueError("malformed Floquet stability artifact") from error

    crossings = []
    for q, entries in samples.items():
        previous = None
        for index in sorted(entries):
            current = entries[index]
            if current.crossing_sign == "near_neutral":
                continue
            if previous is not None and current.crossing_sign != previous.crossing_sign:
                crossings.append(
                    FloquetStabilityCrossing(stage_id, digest, q, previous, current)
                )
            previous = current
    return tuple(crossings)
