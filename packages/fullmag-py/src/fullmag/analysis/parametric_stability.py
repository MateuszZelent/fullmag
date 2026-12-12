"""Envelope growth, resonant-pair thresholds and certified Floquet crossings."""

from __future__ import annotations

import cmath
import json
from dataclasses import dataclass, replace
from math import hypot, inf, isfinite, log1p, sqrt, tau, ulp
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


def _exponent_real_parts(spectrum: dict) -> list[float]:
    exponents = spectrum["exponents_per_s"]
    if not isinstance(exponents, list) or not exponents:
        raise ValueError("Floquet spectrum must contain emitted exponents")
    real_parts = []
    for exponent in exponents:
        if not isinstance(exponent, list) or len(exponent) != 2:
            raise ValueError("Floquet exponents must be [real, imaginary] pairs")
        real, imaginary = exponent
        if any(
            isinstance(value, bool) or not isinstance(value, (int, float)) or not isfinite(value)
            for value in (real, imaginary)
        ):
            raise ValueError("Floquet exponents must be finite complex pairs")
        real_parts.append(float(real))
    return real_parts


def _stability_sample(
    record: dict,
    q: Wavevector,
    *,
    goldstone_allowed: bool,
) -> FloquetStabilitySample:
    index = record["source_point_index"]
    if type(index) is not int or index < 0:
        raise ValueError("Floquet source point index must be a nonnegative integer")
    omega = record["pump_angular_frequency_rad_s"]
    spectrum = record["analysis"]
    growth = spectrum["max_growth_per_s"]
    resolution = spectrum["growth_sign_resolution_per_s"]
    if (
        any(isinstance(v, bool) or not isinstance(v, (int, float)) or not isfinite(v)
            for v in (omega, growth, resolution))
        or omega <= 0 or resolution <= 0
    ):
        raise ValueError("invalid Floquet frequency, growth or sign resolution")
    exponent_growth = max(_exponent_real_parts(spectrum))
    if growth != exponent_growth:
        raise ValueError("Floquet maximum growth disagrees with emitted exponents")
    if growth > resolution:
        sign = "positive"
    elif growth < -resolution:
        sign = "negative"
    else:
        sign = "near_neutral"
    if spectrum["leading_exponent_sign"] != sign:
        raise ValueError("Floquet growth sign disagrees with certified resolution")

    goldstone_distance = spectrum.get("goldstone_multiplier_distance")
    if goldstone_distance is not None:
        if not goldstone_allowed:
            raise ValueError("forced source must not carry a Floquet Goldstone certificate")
        if (
            q != (0.0, 0.0, 0.0)
            or isinstance(goldstone_distance, bool)
            or not isinstance(goldstone_distance, (int, float))
            or not isfinite(goldstone_distance)
            or goldstone_distance < 0.0
        ):
            raise ValueError("invalid Floquet Goldstone certificate")
        goldstone_growth_bound = log1p(goldstone_distance) * (omega / tau)
        if growth <= goldstone_growth_bound + resolution:
            sign = "near_neutral"

    return FloquetStabilitySample(
        point_index=index,
        point_certificate_sha256=_digest(record["source_point_certificate_sha256"]),
        phase_samples_sha256=_digest(record["source_phase_samples_sha256"]),
        pump_angular_frequency_rad_s=omega,
        max_growth_per_s=growth,
        growth_sign_resolution_per_s=resolution,
        leading_exponent_sign=sign,
    )


def _zero_rf(value: object) -> bool:
    return (
        isinstance(value, list)
        and len(value) == 3
        and all(type(x) in (float, int) and x == 0 for x in value)
    )


def _dc_selection(manifest: dict) -> set[int]:
    """Recover the expected source indices without trusting the output row count."""
    controls = manifest["parameters"]
    if (
        manifest["failure"] is not None
        or manifest["resolved_backend"] != "fem"
        or manifest["resolved_device"] != "cpu"
        or manifest["resolved_precision"] != "double"
        or controls["orbit_stage_id"] != manifest["source_orbit_stage_id"]
        or controls.get("orbit_method", "hbm_s2") != "hbm_s2"
        or not _zero_rf(manifest["source_rf_cos_a_per_m"])
        or not _zero_rf(manifest["source_rf_sin_a_per_m"])
    ):
        raise ValueError("the 2C source must be a static, completed FEM CPU LLGS orbit")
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
) -> FloquetStabilitySample:
    """Resolve growth transverse to one isolated time-translation mode."""

    def scalar(value: object) -> float:
        if (
            isinstance(value, bool)
            or not isinstance(value, (int, float))
            or not isfinite(value)
        ):
            raise ValueError("invalid scalar in the 2C orbit certificate")
        return float(value)

    params = manifest["source_orbit_parameters"]
    controls = manifest["parameters"]
    j0 = scalar(params["auto_oscillator"]["current_density_a_per_m2"])
    current = scalar(record["source_current_density_a_per_m2"])
    omega = sample.pump_angular_frequency_rad_s
    if (
        manifest["engine"] != "fem_cpu_llgs_fourier_hill"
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
    goldstone = scalar(result["goldstone_multiplier_distance"])
    phase_tol = scalar(controls["goldstone_multiplier_tol"])
    exponents = result["exponents_per_s"]
    multipliers = result["multipliers"]
    active_nodes = result["active_node_count"]
    if (
        not 0.0 < phase_tol <= 1.0e-2
        or not 0.0 <= goldstone <= phase_tol
        or type(controls["num_exponents"]) is not int
        or type(active_nodes) is not int
        or len(exponents) > 2 * active_nodes
        or len(exponents) != controls["num_exponents"]
        or not isinstance(multipliers, list)
        or len(multipliers) != len(exponents)
    ):
        raise ValueError("missing or inconsistent 2C Goldstone and Floquet spectrum")
    distances = []
    for (real, imag), pair in zip(exponents, multipliers, strict=True):
        if (
            not -0.5 * omega <= imag < 0.5 * omega
            or not isinstance(pair, list)
            or len(pair) != 2
        ):
            raise ValueError("invalid principal 2C exponent or multiplier")
        target = cmath.exp(complex(tau * real / omega, tau * imag / omega))
        value = complex(*(scalar(x) for x in pair))
        if not cmath.isfinite(target) or abs(value - target) > 128 * ulp(abs(target)):
            raise ValueError("2C multipliers disagree with their exponents")
        distances.append(abs(value - 1))
    # The diagnostic covers the full spectrum, whereas the file may carry
    # only its leading modes. A multiplier at distance d from 1 has modulus
    # in [1-d, 1+d]. It must rank ahead of every clearly slower mode.
    resolution = sample.growth_sign_resolution_per_s
    lower = log1p(-goldstone) * (omega / tau) - resolution
    upper = log1p(goldstone) * (omega / tau) + resolution
    nearest = min(distances)
    required = len(exponents) == 2 * active_nodes or min(x for x, _ in exponents) < lower
    matches = nearest <= phase_tol and abs(nearest - goldstone) <= 128 * ulp(1.0)
    if nearest + 128 * ulp(1.0) < goldstone or (required and not matches):
        raise ValueError("the leading spectrum contradicts the 2C phase certificate")
    # The phase tolerance is an acceptance threshold, not a frequency
    # resolution. A distinct unstable mode can also lie inside that disk.
    rates = [
        real for (real, _), d in zip(exponents, distances, strict=True)
        if d > phase_tol or real > upper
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
        goldstone_allowed = source_orbit_kind in {
            "conservative_nnm",
            "tw_bloch_s2_conservative_nnm",
            "auto_oscillator",
        }
        digest = _digest(manifest["source_physics_sha256"])
        sectors = [_wavevector(q) for q in manifest["parameters"]["modulation_q_grid"]]
        dc = source_orbit_kind == "auto_oscillator"
        if dc and sectors != [(0.0, 0.0, 0.0)]:
            raise ValueError("autonomous 2C has only the finite Q=0 sector")
        dc_indices = _dc_selection(manifest) if dc else None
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
                sample = _stability_sample(
                    record, q, goldstone_allowed=goldstone_allowed
                )
                if dc:
                    sample = _dc_sample(manifest, record, sample)
                elif record.get("dc_torque_linearized") is not None:
                    raise ValueError("unexpected DC torque certificate for this source")
                if q not in samples or sample.point_index in samples[q]:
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
