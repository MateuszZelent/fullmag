"""Envelope growth, resonant-pair thresholds and certified Floquet crossings."""

from __future__ import annotations

import json
from dataclasses import dataclass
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
    if not isinstance(value, list) or len(value) != 3 or not all(map(isfinite, value)):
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
    if not all(map(isfinite, (omega, growth, resolution))) or omega <= 0 or resolution <= 0:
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


def floquet_stability_crossings(
    artifact_folder: str | Path,
) -> tuple[FloquetStabilityCrossing, ...]:
    """Bracket sign changes using a completed floquet_stability artifact directory.

    Use the source point index to follow the branch through frequency folds.
    An unresolved sample can lie within a bracket. The reported intervals
    rely on the returned leading spectrum in each fixed signed Q sector.
    """
    folder = Path(artifact_folder)
    manifest = json.loads((folder / "manifest.json").read_text(encoding="utf-8"))
    try:
        if (manifest["schema_version"], manifest["state"], manifest["spectra"]) != (
            "fullmag.floquet_stability.v1", "completed", "spectra.jsonl"
        ):
            raise ValueError("expected a completed fullmag.floquet_stability.v1 artifact")
        stage_id = manifest["source_orbit_stage_id"]
        if not isinstance(stage_id, str) or not stage_id:
            raise ValueError("Floquet source orbit stage ID must be nonempty")
        source_orbit_kind = manifest["source_orbit_kind"]
        if source_orbit_kind not in {
            "conservative_nnm",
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
            raise ValueError("Floquet Goldstone policy disagrees with the source orbit kind")
        goldstone_allowed = source_orbit_kind in {
            "conservative_nnm", "tw_bloch_s2_conservative_nnm"
        }
        digest = _digest(manifest["source_physics_sha256"])
        sectors = [_wavevector(q) for q in manifest["parameters"]["modulation_q_grid"]]
        samples: dict[Wavevector, dict[int, FloquetStabilitySample]] = {q: {} for q in sectors}
        if not sectors or len(samples) != len(sectors):
            raise ValueError("Floquet artifact must have distinct Bloch sectors")
        identities: dict[int, tuple[str, str, float]] = {}
        with (folder / "spectra.jsonl").open(encoding="utf-8") as spectra:
            for line in spectra:
                record = json.loads(line)
                q = _wavevector(record["modulation_q_rad_per_m"])
                sample = _stability_sample(record, q, goldstone_allowed=goldstone_allowed)
                if q not in samples or sample.point_index in samples[q]:
                    raise ValueError("unexpected or repeated point in the Floquet Bloch sectors")
                identity = (
                    sample.point_certificate_sha256,
                    sample.phase_samples_sha256,
                    sample.pump_angular_frequency_rad_s,
                )
                if identities.setdefault(sample.point_index, identity) != identity:
                    raise ValueError("Floquet sectors do not share the same source point")
                topology = manifest.get("source_mesh_topology_fingerprint_v6")
                if topology is not None and record.get("source_mesh_topology_fingerprint_v6") != topology:
                    raise ValueError("Floquet spectrum has a different source mesh")
                samples[q][sample.point_index] = sample
        if not identities or any(entries.keys() != identities.keys() for entries in samples.values()):
            raise ValueError("Floquet artifact has incomplete Bloch sectors")
        if type(manifest["sample_count"]) is not int or len(identities) * len(sectors) != manifest["sample_count"]:
            raise ValueError("Floquet artifact sample count does not match spectra")
    except (KeyError, TypeError, OverflowError) as error:
        raise ValueError("malformed Floquet stability artifact") from error

    crossings = []
    for q, entries in samples.items():
        previous = None
        for index in sorted(entries):
            current = entries[index]
            if current.leading_exponent_sign == "near_neutral":
                continue
            if previous is not None and current.leading_exponent_sign != previous.leading_exponent_sign:
                crossings.append(FloquetStabilityCrossing(stage_id, digest, q, previous, current))
            previous = current
    return tuple(crossings)
