"""Independent physical and execution checks for the conservative FEM 2A case."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
from typing import Any

import numpy as np

try:
    from ._fem_execution_attestation import (
        require_fem_execution,
        require_hill_device,
        require_source_manifest_pin,
    )
    from ._fem_spectral_certificates import check_hill_certificates
except ImportError:
    from _fem_execution_attestation import (
        require_fem_execution,
        require_hill_device,
        require_source_manifest_pin,
    )
    from _fem_spectral_certificates import check_hill_certificates


MU0_T_M_PER_A = 4.0e-7 * math.pi
EXPECTED_BIAS_T = 0.018
EXPECTED_ANGLE_RAD = 0.65
EXPECTED_MS_A_PER_M = 8.0e5
EXPECTED_AEX_J_PER_M = 1.3e-11
EXPECTED_BOX_SIDE_M = 8.0e-9
EXPECTED_AIRBOX_SIDE_M = 20.0e-9
EXPECTED_GAMMA_RAD_M_PER_AS = 2.211e5
EXPECTED_OUTPUT_PHASE_COUNT = 24
EXPECTED_HILL_HARMONICS = 3
EXPECTED_MODE_COUNT = 2
PHYSICS_RESIDUAL_LIMIT = 1.0e-8
SPECTRUM_REFERENCE_TOLERANCE = 1.0e-5


def _require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def _read_json(path: Path) -> dict[str, Any]:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        raise ValueError(f"cannot read JSON artifact {path}: {exc}") from exc
    _require(isinstance(value, dict), f"JSON artifact is not an object: {path}")
    return value


def _finite_number(value: Any, label: str) -> float:
    _require(
        type(value) in (int, float) and math.isfinite(value),
        f"{label} is not finite",
    )
    return float(value)


def _close(actual: float, expected: float, *, rtol: float, label: str) -> None:
    error = abs(actual - expected) / max(abs(expected), 1.0e-300)
    _require(
        error <= rtol, f"{label} differs from its independent reference by {error:.3e}"
    )


def _artifact_paths(run_root: Path) -> tuple[Path, Path, Path, dict[str, Any]]:
    root = run_root.resolve()
    run_manifest_path = root / "fullmag-run.json"
    run_manifest = _read_json(run_manifest_path)
    stores = [
        item
        for item in run_manifest.get("outputs", [])
        if isinstance(item, dict)
        and item.get("kind") == "zarr_store"
        and str(item.get("path", "")).endswith("nonlinear_orbit.zarr")
    ]
    _require(
        len(stores) == 1,
        "run manifest must identify exactly one nonlinear_orbit.zarr source",
    )
    store = (root / str(stores[0]["path"])).resolve()
    _require(store.is_relative_to(root), "source orbit path escapes the run directory")
    stage_manifest = store / "stages/stage_0000_orbit/manifest.json"
    plan_path = store / "resolved_fem_orbit_plan.json"
    hill_dir = root / "artifacts/floquet_stability"
    _require(stage_manifest.is_file(), "source orbit stage manifest is missing")
    _require(plan_path.is_file(), "resolved FEM orbit plan is missing")
    _require((hill_dir / "manifest.json").is_file(), "Floquet manifest is missing")
    _require((hill_dir / "spectra.jsonl").is_file(), "Floquet spectra are missing")
    return stage_manifest, plan_path, hill_dir, run_manifest


def _read_spectrum(path: Path) -> list[dict[str, Any]]:
    try:
        lines = [
            line
            for line in path.read_text(encoding="utf-8").splitlines()
            if line.strip()
        ]
        records = [json.loads(line) for line in lines]
    except (OSError, json.JSONDecodeError) as exc:
        raise ValueError(f"cannot read Floquet spectra {path}: {exc}") from exc
    _require(
        all(isinstance(record, dict) for record in records),
        "Floquet spectrum row is not an object",
    )
    return records


def _mesh_operators(
    plan: dict[str, Any],
) -> tuple[np.ndarray, np.ndarray, float, np.ndarray]:
    mesh = plan.get("mesh")
    _require(isinstance(mesh, dict), "resolved FEM plan has no mesh")
    coordinates = np.asarray(mesh.get("nodes"), dtype=float)
    _require(
        coordinates.ndim == 2 and coordinates.shape[1] == 3,
        "resolved mesh nodes must be N by 3",
    )
    _require(
        np.all(np.isfinite(coordinates)),
        "resolved mesh has non-finite node coordinates",
    )
    cells = mesh.get("cells")
    _require(isinstance(cells, dict), "resolved mesh has no cell topology")
    types = cells.get("types")
    offsets = cells.get("offsets")
    indices = cells.get("nodes")
    markers = mesh.get("element_markers")
    _require(
        isinstance(types, list)
        and isinstance(offsets, list)
        and isinstance(indices, list),
        "resolved mesh cell arrays are malformed",
    )
    _require(
        isinstance(markers, list) and len(markers) == len(types),
        "resolved mesh element markers are malformed",
    )
    _require(
        len(offsets) == len(types) + 1
        and offsets[0] == 0
        and offsets[-1] == len(indices),
        "resolved mesh cell offsets are malformed",
    )

    mass_weights = np.zeros(len(coordinates), dtype=float)
    stiffness = np.zeros((len(coordinates), len(coordinates)), dtype=float)
    active_nodes: set[int] = set()
    magnetic_volume = 0.0
    for cell_index, marker in enumerate(markers):
        if marker != 1:
            continue
        start, stop = int(offsets[cell_index]), int(offsets[cell_index + 1])
        cell_nodes = np.asarray(indices[start:stop], dtype=int)
        _require(
            types[cell_index] == "tet4" and len(cell_nodes) == 4,
            "2A source mesh must use magnetic P1 tetrahedra",
        )
        _require(
            np.all((0 <= cell_nodes) & (cell_nodes < len(coordinates))),
            "magnetic tetrahedron references an invalid node",
        )
        p0, p1, p2, p3 = coordinates[cell_nodes]
        volume = abs(float(np.linalg.det(np.stack((p1 - p0, p2 - p0, p3 - p0))))) / 6.0
        _require(
            math.isfinite(volume) and volume > 0.0,
            "magnetic source mesh contains a degenerate tetrahedron",
        )
        affine = np.column_stack((np.ones(4), coordinates[cell_nodes]))
        gradients = np.linalg.inv(affine)[1:]
        stiffness[np.ix_(cell_nodes, cell_nodes)] += volume * (gradients.T @ gradients)
        magnetic_volume += volume
        for node in cell_nodes:
            mass_weights[node] += volume / 4.0
            active_nodes.add(int(node))
    active = np.asarray(sorted(active_nodes), dtype=int)
    _require(
        len(active) > 0 and magnetic_volume > 0.0,
        "resolved mesh has no magnetic volume",
    )
    return active, mass_weights, magnetic_volume, stiffness[np.ix_(active, active)]


def _read_phase_fields(
    field_dir: Path, phase_count: int, node_count: int
) -> tuple[np.ndarray, bytes]:
    metadata = _read_json(field_dir / ".zarray")
    _require(metadata.get("zarr_format") == 2, "magnetization samples must use Zarr v2")
    _require(
        metadata.get("dtype") == "<f8" and metadata.get("order") == "C",
        "magnetization samples must be little-endian FP64",
    )
    _require(
        metadata.get("compressor") is None and metadata.get("filters") in (None, []),
        "unsupported compression in magnetization samples",
    )
    shape, chunks = metadata.get("shape"), metadata.get("chunks")
    _require(
        shape == [phase_count, 3 * node_count],
        "magnetization field shape differs from its stage manifest",
    )
    _require(
        chunks == [1, 3 * node_count],
        "magnetization field must store one full node vector per phase",
    )
    separator = metadata.get("dimension_separator", ".")
    _require(separator in {".", "/"}, "unsupported Zarr dimension separator")
    fields: list[np.ndarray] = []
    raw_chunks: list[bytes] = []
    for phase in range(phase_count):
        chunk_path = field_dir / (f"{phase}.0" if separator == "." else f"{phase}/0")
        try:
            payload = chunk_path.read_bytes()
        except OSError as exc:
            raise ValueError(
                f"missing magnetization phase chunk {chunk_path}: {exc}"
            ) from exc
        _require(
            len(payload) == node_count * 3 * 8,
            f"magnetization phase chunk {phase} has the wrong byte count",
        )
        fields.append(np.frombuffer(payload, dtype="<f8").reshape(node_count, 3).copy())
        raw_chunks.append(payload)
    result = np.stack(fields)
    _require(
        np.all(np.isfinite(result)), "magnetization samples contain non-finite values"
    )
    return result, b"".join(raw_chunks)


def _validate_run_lane(
    run_manifest: dict[str, Any], expected_device: str, *, full_spectrum: bool
) -> None:
    _require(run_manifest.get("status") == "completed", "run is not completed")
    source = run_manifest.get("source")
    if full_spectrum:
        expected_script = "fem_floquet_larmor_full_gpu.py"
    elif expected_device == "gpu":
        expected_script = "fem_floquet_larmor_stability_gpu.py"
    else:
        expected_script = "fem_floquet_larmor_stability.py"
    _require(
        isinstance(source, dict)
        and Path(str(source.get("path", ""))).name == expected_script,
        f"run manifest does not identify the expected {expected_device.upper()} Larmor example",
    )
    resolved = run_manifest.get("resolved")
    _require(isinstance(resolved, dict), "run manifest has no resolved execution")
    _require(resolved.get("backend") == "fem", "run resolved to a non-FEM backend")
    _require(
        resolved.get("device") == expected_device,
        f"run did not execute on expected {expected_device.upper()} device",
    )
    _require(resolved.get("precision") == "double", "run is not double precision")
    _require(
        resolved.get("mode") == "strict", "run did not preserve strict execution mode"
    )
    _require(
        resolved.get("fallback") in (None, "none"), "run manifest reports a fallback"
    )
    requested = resolved.get("requested_effective")
    _require(
        isinstance(requested, dict)
        and requested.get("backend") == "fem"
        and requested.get("device") == expected_device
        and requested.get("precision") == "double"
        and requested.get("mode") == "strict",
        "run manifest does not preserve the requested FEM device, FP64, and strict mode",
    )


def _physical_orbit_check(
    provenance: dict[str, Any], plan: dict[str, Any], field_dir: Path
) -> tuple[dict[str, Any], str]:
    _require(plan.get("fe_order") == 1, "2A reference requires P1 finite elements")
    _require(
        plan.get("enable_exchange") is True, "2A reference requires explicit exchange"
    )
    _require(plan.get("enable_demag") is False, "2A reference disables demagnetization")
    gamma = _finite_number(
        plan.get("gyromagnetic_ratio"), "resolved gyromagnetic ratio"
    )
    _close(gamma, EXPECTED_GAMMA_RAD_M_PER_AS, rtol=1e-12, label="gyromagnetic ratio")
    external = np.asarray(plan.get("external_field"), dtype=float)
    _require(
        external.shape == (3,) and np.all(np.isfinite(external)),
        "resolved external field must be a finite vector",
    )
    _require(
        abs(external[0]) <= 1e-14 and abs(external[1]) <= 1e-14,
        "2A external field must be parallel to z",
    )
    _close(
        external[2] * MU0_T_M_PER_A,
        EXPECTED_BIAS_T,
        rtol=1e-12,
        label="18 mT bias field",
    )
    material = plan.get("material")
    _require(isinstance(material, dict), "resolved FEM plan has no material")
    ms = _finite_number(
        material.get("saturation_magnetisation"), "saturation magnetization"
    )
    aex = _finite_number(material.get("exchange_stiffness"), "exchange stiffness")
    damping = _finite_number(material.get("damping"), "Gilbert damping")
    _close(ms, EXPECTED_MS_A_PER_M, rtol=1e-12, label="saturation magnetization")
    _close(aex, EXPECTED_AEX_J_PER_M, rtol=1e-12, label="exchange stiffness")
    _require(damping == 0.0, "2A reference requires zero Gilbert damping")
    frame = plan.get("domain_frame")
    _require(isinstance(frame, dict), "resolved FEM plan has no domain frame")
    universe = frame.get("declared_universe")
    _require(
        isinstance(universe, dict) and universe.get("mode") == "manual",
        "2A reference requires its manual finite airbox",
    )
    _require(
        np.allclose(
            universe.get("size"), [EXPECTED_AIRBOX_SIDE_M] * 3, rtol=0.0, atol=1e-20
        ),
        "2A airbox geometry differs from the reference",
    )

    active, mass_weights, magnetic_volume, stiffness = _mesh_operators(plan)
    mesh = plan["mesh"]
    coordinates = np.asarray(mesh["nodes"], dtype=float)
    bounds = np.ptp(coordinates[active], axis=0)
    _require(
        np.allclose(bounds, [EXPECTED_BOX_SIDE_M] * 3, rtol=0.0, atol=1e-20),
        "2A magnetic cube is not 8 nm on each side",
    )
    _close(
        magnetic_volume,
        EXPECTED_BOX_SIDE_M**3,
        rtol=1e-10,
        label="source-grid magnetic volume",
    )

    sample_count = int(provenance.get("output_phase_count", 0))
    _require(
        sample_count == EXPECTED_OUTPUT_PHASE_COUNT,
        "2A source orbit must contain 24 phase samples",
    )
    node_count = len(coordinates)
    fields, raw_chunks = _read_phase_fields(field_dir, sample_count, node_count)
    nonmagnetic = np.setdiff1d(np.arange(node_count, dtype=int), active)
    if len(nonmagnetic):
        _require(
            float(np.max(np.abs(fields[:, nonmagnetic]))) <= 1e-14,
            "air nodes carry nonzero magnetization",
        )
    magnetization = fields[:, active, :]
    norms = np.linalg.norm(magnetization, axis=2)
    norm_residual = float(np.max(np.abs(norms - 1.0)))
    _require(
        norm_residual <= 1e-10,
        f"2A source orbit violates unit magnetization length ({norm_residual:.3e})",
    )
    uniform_residual = float(
        np.max(np.linalg.norm(magnetization - magnetization[:, :1, :], axis=2))
    )
    _require(
        uniform_residual <= 1e-10,
        f"2A source orbit is not uniform on its magnetic mesh ({uniform_residual:.3e})",
    )
    cone_cosine = math.cos(EXPECTED_ANGLE_RAD)
    cone_sine = math.sin(EXPECTED_ANGLE_RAD)
    cone_residual = max(
        float(np.max(np.abs(magnetization[:, :, 2] - cone_cosine))),
        float(
            np.max(
                np.abs(
                    np.hypot(magnetization[:, :, 0], magnetization[:, :, 1]) - cone_sine
                )
            )
        ),
    )
    _require(
        cone_residual <= 1e-8,
        f"2A source orbit has the wrong 0.65 rad cone ({cone_residual:.3e})",
    )

    phase = np.unwrap(np.arctan2(magnetization[:, 0, 1], magnetization[:, 0, 0]))
    phase = phase - phase[0]
    reference_phase = 2.0 * math.pi * np.arange(sample_count) / sample_count
    phase_residual = float(np.max(np.abs(phase - reference_phase)))
    _require(
        phase_residual <= 1e-8,
        f"2A source orbit has the wrong Larmor phase direction or sampling ({phase_residual:.3e})",
    )

    omega = gamma * external[2]
    expected_omega = EXPECTED_GAMMA_RAD_M_PER_AS * EXPECTED_BIAS_T / MU0_T_M_PER_A
    _close(omega, expected_omega, rtol=1e-12, label="analytic Larmor angular frequency")
    stored_omega = _finite_number(
        provenance.get("angular_frequency_rad_s"), "stored orbit angular frequency"
    )
    _close(
        stored_omega, expected_omega, rtol=1e-8, label="solved Larmor angular frequency"
    )
    period = _finite_number(provenance.get("period_s"), "stored orbit period")
    _close(period, 2.0 * math.pi / stored_omega, rtol=1e-8, label="orbit period")
    seed = provenance.get("parameters")
    _require(isinstance(seed, dict), "2A source orbit has no HBM parameters")
    _close(
        _finite_number(seed.get("seed_angle_rad"), "seed angle"),
        EXPECTED_ANGLE_RAD,
        rtol=1e-12,
        label="seed angle",
    )
    _close(
        _finite_number(seed.get("frequency_seed_rad_s"), "frequency seed"),
        0.98 * expected_omega,
        rtol=1e-8,
        label="inexact 0.98 omega frequency seed",
    )
    _require(seed.get("harmonics") == 1, "2A source orbit must use one HBM harmonic")

    sample_period = period / sample_count
    frequency = 2.0 * math.pi * np.fft.fftfreq(sample_count, d=sample_period)
    derivative = np.fft.ifft(
        1j * frequency[:, None, None] * np.fft.fft(magnetization, axis=0), axis=0
    ).real
    # Reassemble the full exchange action on the saved magnetic P1 mesh.
    # Subtract a per-phase constant in the Neumann nullspace before the
    # product to avoid cancellation for nearly uniform configurations.
    masses = mass_weights[active]
    exchange_scale = -2.0 * aex / (MU0_T_M_PER_A * ms)

    def exchange(values: np.ndarray) -> np.ndarray:
        return (
            exchange_scale
            * (stiffness @ (values - values[:, :1]))
            / masses[None, :, None]
        )

    field_vector = external + exchange(magnetization)
    llg_rhs = -gamma * np.cross(magnetization, field_vector)
    rhs_scale = float(np.max(np.linalg.norm(llg_rhs, axis=2)))
    llg_residual = float(
        np.max(np.linalg.norm(derivative - llg_rhs, axis=2)) / max(rhs_scale, 1e-300)
    )
    _require(
        llg_residual <= PHYSICS_RESIDUAL_LIMIT,
        f"independent sampled LLG residual is too large ({llg_residual:.3e})",
    )
    # Time translation gives the physical tangent m_theta. Differentiate
    # the saved samples a second time independently of the moving Hill frame.
    tangent = derivative / stored_omega
    tangent_rate = np.fft.ifft(
        1j * frequency[:, None, None] * np.fft.fft(tangent, axis=0),
        axis=0,
    ).real
    tangent_rhs = -gamma * (
        np.cross(tangent, field_vector) + np.cross(magnetization, exchange(tangent))
    )
    tangent_residual = float(
        np.max(np.linalg.norm(tangent_rate - tangent_rhs, axis=2))
        / np.max(np.linalg.norm(tangent_rate, axis=2))
    )
    tangency = float(np.max(np.abs(np.sum(tangent * magnetization, axis=2))))
    _require(
        tangency <= 1e-9 and tangent_residual <= PHYSICS_RESIDUAL_LIMIT,
        f"independent phase tangent failed ({tangent_residual:.3e}, {tangency:.3e})",
    )
    # In the co-rotating frame, the static Zeeman field cancels. Each
    # generalized P1 exchange eigenvalue has two circular polarizations.
    symmetric = stiffness / np.sqrt(np.outer(masses, masses))
    rotation = gamma * exchange_scale * period * np.linalg.eigvalsh(symmetric)
    rotating_multipliers = np.exp(1j * np.concatenate((rotation, -rotation)))
    reported_residual = _finite_number(
        provenance.get("relative_llg_residual"), "reported orbit LLG residual"
    )
    _require(
        0.0 <= reported_residual <= PHYSICS_RESIDUAL_LIMIT,
        "source orbit manifest reports an unconverged LLG residual",
    )

    phase_means = np.mean(magnetization[:, :, 2], axis=0)
    action = (
        MU0_T_M_PER_A
        * ms
        / gamma
        * float(np.dot(mass_weights[active], 1.0 - phase_means))
    )
    stored_action = _finite_number(
        provenance.get("action_j_s"), "stored conservative action"
    )
    _close(stored_action, action, rtol=1e-7, label="P1 mass-integrated orbit action")
    phase_digest = hashlib.sha256(raw_chunks).hexdigest()
    return {
        "orbit_frequency_rad_s": stored_omega,
        "analytic_frequency_rad_s": expected_omega,
        "orbit_action_j_s": stored_action,
        "magnetic_volume_m3": magnetic_volume,
        "magnetic_node_count": int(len(active)),
        "orbit_unit_length_residual": norm_residual,
        "orbit_uniformity_residual": uniform_residual,
        "orbit_cone_residual": cone_residual,
        "orbit_phase_residual": phase_residual,
        "orbit_relative_llg_residual": llg_residual,
        "phase_tangent_relative_residual": tangent_residual,
        "phase_tangency_residual": tangency,
        "rotating_frame_multipliers": rotating_multipliers,
        "source_phase_samples_sha256": phase_digest,
    }, phase_digest


def _validate_hill(
    hill_dir: Path,
    orbit_manifest_path: Path,
    provenance: dict[str, Any],
    phase_digest: str,
    expected_device: str,
    harmonics: int,
    expected_lines: int,
    spins: int,
) -> tuple[dict[str, Any], list[complex]]:
    hill_manifest = _read_json(hill_dir / "manifest.json")
    _require(
        hill_manifest.get("schema_version") == "fullmag.floquet_stability.v1",
        "wrong 2A Floquet artifact schema",
    )
    _require(
        hill_manifest.get("state") == "completed",
        "2A Floquet artifact is not completed",
    )
    _require(
        hill_manifest.get("source_orbit_kind") == "conservative_nnm",
        "2A Floquet artifact has a different source orbit kind",
    )
    _require(
        hill_manifest.get("source_orbit_stage_id") == provenance.get("active_stage_id"),
        "2A Floquet artifact points at a different source stage",
    )
    _require(
        hill_manifest.get("source_physics_sha256")
        == provenance.get("resolved_physics_sha256"),
        "2A Floquet artifact has a different source physics hash",
    )
    _require(
        hill_manifest.get("requested_device") == expected_device,
        "2A Floquet request differs from the expected device",
    )
    records = _read_spectrum(hill_dir / "spectra.jsonl")
    _require(
        len(records) == 1 and hill_manifest.get("sample_count") == 1,
        "2A Floquet result must contain exactly the Gamma sector",
    )
    record = records[0]
    _require(
        record.get("modulation_q_rad_per_m") == [0.0, 0.0, 0.0],
        "2A Floquet result is not at Q=0",
    )
    analysis = record.get("analysis")
    _require(isinstance(analysis, dict), "2A Floquet row has no analysis certificate")
    parameters = hill_manifest.get("parameters")
    _require(isinstance(parameters, dict), "2A Floquet manifest has no parameters")
    _require(
        parameters.get("orbit_stage_id") == provenance.get("active_stage_id"),
        "2A Floquet manifest selects a different orbit stage",
    )
    _require(
        parameters.get("hill_harmonics") == harmonics,
        "unexpected 2A Floquet base truncation",
    )
    _require(
        parameters.get("num_exponents") == expected_lines,
        "2A Floquet requested the wrong number of exponents",
    )
    _require(
        analysis.get("hill_harmonics") == harmonics,
        "2A Floquet row has the wrong base truncation",
    )
    _require(
        analysis.get("refinement_hill_harmonics") == harmonics + 1,
        "2A Floquet row lacks K+1 refinement",
    )
    _require(
        analysis.get("active_node_count") == spins,
        "2A Floquet active node count differs from the magnetic P1 mesh",
    )
    checks = {
        "max_backward_error": PHYSICS_RESIDUAL_LIMIT,
        "spectrum_refinement_relative_error": PHYSICS_RESIDUAL_LIMIT,
        "replica_shift_relative_error": PHYSICS_RESIDUAL_LIMIT,
        "orbit_relative_gilbert_residual": PHYSICS_RESIDUAL_LIMIT,
        "maximum_outer_harmonic_fraction": PHYSICS_RESIDUAL_LIMIT,
    }
    for key, limit in checks.items():
        _require(
            _finite_number(analysis.get(key), key) <= limit,
            f"2A Floquet certificate exceeds {key} tolerance",
        )
    goldstone_distance = _finite_number(
        analysis.get("goldstone_multiplier_distance"), "Goldstone multiplier distance"
    )
    _require(
        goldstone_distance <= 1e-6,
        "2A Floquet spectrum does not certify its neutral phase multiplier",
    )
    growth_resolution = _finite_number(
        analysis.get("growth_sign_resolution_per_s"), "growth sign resolution"
    )
    _require(growth_resolution > 0.0, "2A Floquet growth resolution must be positive")
    raw_multipliers = analysis.get("multipliers")
    _require(
        isinstance(raw_multipliers, list) and len(raw_multipliers) == expected_lines,
        "2A spectrum has the wrong number or multiplicity of stored modes",
    )
    multipliers: list[complex] = []
    for item in raw_multipliers:
        _require(
            isinstance(item, list) and len(item) == 2,
            "2A Floquet multiplier must be a [real, imaginary] pair",
        )
        multiplier = complex(
            _finite_number(item[0], "multiplier real part"),
            _finite_number(item[1], "multiplier imaginary part"),
        )
        _require(abs(multiplier) > 0.0, "2A Floquet multiplier is zero")
        growth = math.log(abs(multiplier)) / (
            _finite_number(provenance.get("period_s"), "orbit period")
        )
        _require(
            abs(growth) <= growth_resolution,
            "2A conservative spectrum has growth outside its reported resolution",
        )
        multipliers.append(multiplier)
    phase_hash = record.get("source_phase_samples_sha256")
    _require(
        phase_hash == phase_digest,
        "Floquet source phase sample hash differs from the saved orbit fields",
    )

    if expected_device == "cpu":
        require_fem_execution(
            hill_manifest, expected_backend="fem", expected_device="cpu"
        )
    else:
        require_source_manifest_pin(hill_manifest, orbit_manifest_path.read_bytes())
    require_hill_device(provenance, [record], expected_device=expected_device)
    try:
        check_hill_certificates(
            analysis,
            temporal_replicas=True,
            goldstone=True,
            omega=provenance["angular_frequency_rad_s"],
            num_exponents=expected_lines,
            saved_phases=EXPECTED_OUTPUT_PHASE_COUNT,
            expected_device=expected_device,
            execution_row=record if expected_device == "gpu" else None,
        )
    except (AssertionError, KeyError) as error:
        raise ValueError(
            f"2A Hill certificate or field evaluation count is inconsistent ({error})"
        ) from error
    return hill_manifest, multipliers


def _spectrum_subset_error(requested, reference) -> float:
    """Smallest bottleneck error for an injective match with the reference."""
    x = np.asarray(requested, dtype=complex)
    y = np.asarray(reference, dtype=complex)
    _require(0 < x.size <= y.size, "insufficient reference multiplier multiplicity")
    cost = np.abs(x[:, None] - y) / np.maximum(1.0, np.abs(y))
    _require(np.all(np.isfinite(cost)), "nonfinite multiplier matching costs")

    def feasible(limit: float) -> bool:
        owners = [-1] * y.size
        allowed = [np.flatnonzero(row <= limit).tolist() for row in cost]

        def extend(i: int, seen: set[int]) -> bool:
            for j in allowed[i]:
                if j in seen:
                    continue
                seen.add(j)
                if owners[j] < 0 or extend(owners[j], seen):
                    owners[j] = i
                    return True
            return False

        return all(extend(i, set()) for i in range(x.size))

    errors = np.unique(cost)
    lo, hi = 0, len(errors) - 1
    while lo < hi:
        mid = (lo + hi) // 2
        if feasible(errors[mid]):
            hi = mid
        else:
            lo = mid + 1
    return float(errors[lo])


def _check_one_run(
    run_root: Path, expected_device: str, *, full_spectrum: bool = False
) -> tuple[
    dict[str, Any], dict[str, Any], dict[str, Any], list[complex], dict[str, Any]
]:
    _require(expected_device in {"cpu", "gpu"}, "expected device must be cpu or gpu")
    orbit_manifest_path, plan_path, hill_dir, run_manifest = _artifact_paths(run_root)
    _validate_run_lane(run_manifest, expected_device, full_spectrum=full_spectrum)
    orbit_manifest = _read_json(orbit_manifest_path)
    _require(
        orbit_manifest.get("schema_version") == "fullmag.stage_autosave.v1",
        "wrong 2A source orbit manifest schema",
    )
    _require(
        orbit_manifest.get("target") == "nonlinear_orbit"
        and orbit_manifest.get("complete") is True,
        "2A source orbit is incomplete",
    )
    provenance = orbit_manifest.get("provenance")
    _require(isinstance(provenance, dict), "2A source orbit has no provenance")
    _require(
        provenance.get("active_stage_id") == "larmor_orbit",
        "2A source orbit stage ID differs from the example",
    )
    _require(provenance.get("method") == "hbm_s2", "2A source orbit must use HBM-S2")
    _require(
        provenance.get("phase_samples") == 64,
        "2A source orbit must use 64 HBM phase samples",
    )
    _require(
        provenance.get("validation_samples") == 129,
        "2A source orbit must use 129 independent validation phases",
    )
    plan = _read_json(plan_path)
    _require(
        hashlib.sha256(plan_path.read_bytes()).hexdigest()
        == provenance.get("resolved_physics_sha256"),
        "resolved 2A plan digest differs from its stage",
    )
    device_string = plan.get("mfem_device_string", "")
    _require(
        (
            expected_device == "cpu"
            and device_string == "cpu"
            and plan.get("gpu_device_index") is None
        )
        or (
            expected_device == "gpu"
            and isinstance(device_string, str)
            and device_string.startswith("cuda")
        ),
        "2A plan is associated with a different device",
    )
    if expected_device == "gpu":
        require_fem_execution(
            provenance,
            expected_backend="fem",
            expected_device="gpu",
            expected_executor="mfem_cuda_conservative_orbit_hbm_v1",
            expected_linear_solver="cusolverDnDgetrf_getrs",
            expected_linear_solver_execution="cuda",
            expected_host_solver_fallback=False,
            minimum_linear_solve_count=1,
        )
    else:
        _require(
            provenance.get("requested_device") == "cpu",
            "CPU source orbit does not preserve the requested CPU device",
        )
        _require(
            provenance.get("resolved_backend") == "fem",
            "CPU source orbit is not a FEM result",
        )
        _require(
            provenance.get("resolved_device") == "cpu",
            "CPU source orbit resolved to a different device",
        )
        _require(
            plan.get("precision") == "double",
            "CPU source orbit plan is not double precision",
        )
    field_dir = orbit_manifest_path.parent / "fields/m"
    physical, phase_digest = _physical_orbit_check(provenance, plan, field_dir)
    exact = physical.pop("rotating_frame_multipliers")
    harmonics = 9 if full_spectrum else EXPECTED_HILL_HARMONICS
    if full_spectrum:
        _require(
            physical["magnetic_node_count"] == 14 and len(exact) == 28,
            "K=9/10 Larmor reference requires 14 active P1 nodes and 28 multipliers",
        )
    expected_lines = 28 if full_spectrum else EXPECTED_MODE_COUNT
    hill_manifest, multipliers = _validate_hill(
        hill_dir,
        orbit_manifest_path,
        provenance,
        phase_digest,
        expected_device,
        harmonics,
        expected_lines,
        physical["magnetic_node_count"],
    )
    physical["multiplier_count"] = len(multipliers)
    physical["refined_dimension"] = len(exact) * (2 * harmonics + 3)
    physical["rotating_frame_spectrum_error"] = _spectrum_subset_error(
        multipliers, exact
    )
    _require(
        physical["rotating_frame_spectrum_error"] <= 1e-6,
        "rotating-frame P1 spectrum or multiplier multiplicity differs",
    )
    return physical, provenance, hill_manifest, multipliers, plan


def _physical_plan(plan: dict[str, Any]) -> dict[str, Any]:
    # The canonical source digest also identifies the execution lane.
    return {
        k: v
        for k, v in plan.items()
        if k not in {"mfem_device_string", "gpu_device_index"}
    }


def _larmor_subspaces(stage, plan, omega, analysis):
    """Compare both Hill sections with all rotating-frame P1 polarizations."""
    if __package__:
        from ._fem_hill_subspaces import compare_hill_bands
    else:
        from _fem_hill_subspaces import compare_hill_bands

    active, mass, _, stiffness = _mesh_operators(plan)
    fields, _ = _read_phase_fields(
        stage.parent / "fields/m", EXPECTED_OUTPUT_PHASE_COUNT, len(mass)
    )
    mass = mass[active]
    material = plan["material"]
    gamma = plan["gyromagnetic_ratio"]
    exchange = (
        -2 * material["exchange_stiffness"]
        / (MU0_T_M_PER_A * material["saturation_magnetisation"])
        * stiffness
        / mass[:, None]
    )

    def rhs(v):
        h = np.asarray(plan["external_field"]) + exchange @ (v - v[..., :1, :])
        return -gamma * np.cross(v, h)

    def analytic_modes(m, adjoint):
        phases, spins, _ = m.shape
        root = np.sqrt(mass)
        op = -exchange * root[:, None] / root[None, :]
        lam, eig = np.linalg.eigh(op)
        rates = 1j * gamma * lam / omega
        vectors = eig / root[:, None]
        vectors /= np.linalg.norm(vectors, axis=0)
        e_phi = np.cross([0.0, 0.0, 1.0], m)
        e_phi /= np.linalg.norm(e_phi, axis=-1, keepdims=True)
        e_perp = np.cross(m, e_phi)
        direction = np.stack((e_phi - 1j * e_perp, e_phi + 1j * e_perp), axis=-1)
        spatial = np.einsum("piak,ij->piakj", direction / math.sqrt(2.0), vectors)
        coefficients = np.fft.fft(
            adjoint @ spatial.reshape(phases, 3 * spins, 2 * spins), axis=0
        ) / phases
        return np.concatenate((rates, -rates)), coefficients

    return compare_hill_bands(
        fields[:, active], omega, analysis, rhs, analytic_modes=analytic_modes
    )


def check_larmor_2a(
    run_dir: str | Path,
    *,
    expected_device: str = "cpu",
    reference_run: str | Path | None = None,
    full_spectrum: bool = False,
    check_eigenspaces: bool = False,
) -> dict[str, Any]:
    """Check analytic Larmor physics and, for GPU, an identical-grid CPU oracle."""
    run_root = Path(run_dir)
    _require(
        not full_spectrum or expected_device == "gpu",
        "full K=9 spectrum requires the GPU case",
    )
    physical, provenance, hill_manifest, multipliers, plan = _check_one_run(
        run_root,
        expected_device,
        full_spectrum=full_spectrum,
    )
    orbit_manifest_path, _, hill_dir, _ = _artifact_paths(run_root)
    report: dict[str, Any] = {
        "run_dir": str(run_root),
        "expected_device": expected_device,
        "source_physics_sha256": provenance.get("resolved_physics_sha256"),
        "source_mesh_sha256": provenance.get("resolved_mesh_sha256"),
        "source_orbit_manifest_sha256": hashlib.sha256(
            orbit_manifest_path.read_bytes()
        ).hexdigest(),
        **physical,
    }
    if expected_device == "gpu":
        _require(
            reference_run is not None,
            "GPU 2A validation requires an explicit CPU source-grid and spectrum oracle",
        )
        (
            reference_physical,
            reference_provenance,
            reference_hill_manifest,
            reference_multipliers,
            reference_plan,
        ) = _check_one_run(Path(reference_run), "cpu")
        _require(
            provenance.get("resolved_mesh_sha256")
            == reference_provenance.get("resolved_mesh_sha256"),
            "GPU and CPU source meshes differ",
        )
        _require(
            _physical_plan(plan) == _physical_plan(reference_plan),
            "GPU and CPU source physics differ",
        )
        _require(
            physical["magnetic_node_count"]
            == reference_physical["magnetic_node_count"],
            "GPU and CPU source meshes have different active-node counts",
        )
        _require(
            plan.get("mesh") == reference_plan.get("mesh"),
            "GPU and CPU source mesh topology or coordinates differ",
        )
        # The archived CPU case requested two lines. Compare them to distinct
        # GPU lines and independently match every GPU line in the rotating frame.
        error = _spectrum_subset_error(reference_multipliers, multipliers)
        _require(
            error <= SPECTRUM_REFERENCE_TOLERANCE,
            f"GPU/CPU Floquet multiplier multiset differs by {error:.3e}",
        )
        report["spectrum_reference_error"] = error
        report["reference_source_mesh_sha256"] = reference_provenance.get(
            "resolved_mesh_sha256"
        )
        reference_manifest_path, _, _, _ = _artifact_paths(Path(reference_run))
        report["reference_orbit_manifest_sha256"] = hashlib.sha256(
            reference_manifest_path.read_bytes()
        ).hexdigest()
        report["reference_source_physics_sha256"] = reference_hill_manifest[
            "source_physics_sha256"
        ]
    if check_eigenspaces:
        record, = _read_spectrum(hill_dir / "spectra.jsonl")
        report["hill_bands"] = _larmor_subspaces(
            orbit_manifest_path, plan, physical["orbit_frequency_rad_s"], record["analysis"]
        )
    return report


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run_dir", type=Path)
    parser.add_argument("--expected-device", choices=("cpu", "gpu"), default="cpu")
    parser.add_argument(
        "--reference-run",
        type=Path,
        help="CPU oracle run required for a GPU comparison",
    )
    parser.add_argument(
        "--full-spectrum",
        action="store_true",
        help="K=9/10 GPU case with both polarizations of every P1 mode",
    )
    parser.add_argument(
        "--check-eigenspaces", action="store_true",
        help="Reconstruct both complete Hill sections and match the P1 polarization spaces",
    )
    args = parser.parse_args()
    print(
        json.dumps(
            check_larmor_2a(
                args.run_dir,
                expected_device=args.expected_device,
                reference_run=args.reference_run,
                full_spectrum=args.full_spectrum,
                check_eigenspaces=args.check_eigenspaces,
            ),
            indent=2,
            allow_nan=False,
        )
    )


if __name__ == "__main__":
    main()
