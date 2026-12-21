"""Check the FEM Bloch examples against exchange and dipolar contracts.

Usage
    python examples/validation/check_bdmm_fem.py exchange RUN_DIRECTORY
    python examples/validation/check_bdmm_fem.py bulk RUN_DIRECTORY
    python examples/validation/check_bdmm_fem.py antidot RUN_DIRECTORY
    python examples/validation/check_bdmm_fem.py antidot RUN_DIRECTORY --require-continuation

RUN_DIRECTORY may also be an immutable generation directory. The native
solver diagnostics must accompany the spectrum for the antidot check.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
from typing import Any

from fullmag.analysis.fem_bdmm import FemBdmmSpectrum, load_fem_bdmm_spectrum

MU0 = 4.0e-7 * math.pi
GAMMA0 = 2.211e5
MS = 8.0e5
AEX = 13.0e-12
EXCHANGE_PERIOD_M = 160.0e-9
BULK_PERIOD_M = 32.0e-9
ANTIDOT_PERIOD_M = 80.0e-9


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def exchange_frequency(q: float, order: int) -> float:
    """Uniform free-cross-section exchange eigenfrequency in Hz."""
    k = q + order * math.tau / EXCHANGE_PERIOD_M
    field = 0.05 / MU0 + 2.0 * AEX * k * k / (MU0 * MS)
    return GAMMA0 * field / math.tau


def check_path(spectrum: FemBdmmSpectrum, period: float, expected_q: tuple[float, ...], count: int) -> None:
    require(spectrum.solver_id == "slepc_multi_shift_invert_production_cpu_dense",
            "expected the production FEM CPU modal solver")
    require(len(spectrum.translations_m) == 1, "expected a rank-one lattice")
    for actual, expected in (
        (spectrum.translations_m[0], (period, 0.0, 0.0)),
        (spectrum.reciprocal_rad_per_m[0], (math.tau / period, 0.0, 0.0)),
    ):
        require(all(math.isclose(a, b, rel_tol=1e-9, abs_tol=1e-16) for a, b in zip(actual, expected)),
                "lattice differs from the authored example")
    require(len(spectrum.samples) == len(expected_q), "unexpected number of k samples")
    require({sample.sample_index for sample in spectrum.samples} == set(range(len(expected_q))),
            "sample indices do not cover the authored path")
    for sample, q in zip(sorted(spectrum.samples, key=lambda x: x.sample_index), expected_q):
        require(all(math.isclose(a, b, rel_tol=1e-9, abs_tol=1e-5)
                    for a, b in zip(sample.k_rad_per_m, (q, 0.0, 0.0))), "unexpected signed k path")
        require(len(sample.modes) == count, f"sample {sample.sample_index} has the wrong mode count")
        for mode in sample.modes:
            require(not mode.zero_mode and mode.frequency_hz > 0.0, "expected a positive-frequency mode")
            require(abs(mode.frequency_imag_hz) <= 1e-6 * mode.frequency_hz,
                    "conservative mode has a nonzero imaginary frequency")
            orders = {h.orders for h in mode.harmonics}
            require({(-1, 0, 0), (0, 0, 0), (1, 0, 0)}.issubset(orders),
                    "expected the three rank-one harmonic orders")


def check_exchange(spectrum: FemBdmmSpectrum, relative_tolerance: float = 0.03) -> float:
    qmax = math.pi / (2 * EXCHANGE_PERIOD_M)
    check_path(spectrum, EXCHANGE_PERIOD_M, (-qmax, -qmax / 2, 0.0, qmax / 2, qmax), 3)
    max_error = 0.0
    for sample in spectrum.samples:
        q = sample.k_rad_per_m[0]
        reference = sorted((exchange_frequency(q, n), n) for n in (-1, 0, 1))
        modes = sorted(sample.modes, key=lambda mode: mode.frequency_hz)
        for mode, (frequency, _) in zip(modes, reference):
            error = abs(mode.frequency_hz - frequency) / frequency
            max_error = max(max_error, error)
            require(error <= relative_tolerance,
                    f"sample {sample.sample_index} mode {mode.raw_mode_index} exceeds exchange tolerance")
            # At Gamma, the +/-1 plane waves are degenerate and can form
            # arbitrary standing-wave combinations. Compare their joint weight.
            orders = {n for ref, n in reference if math.isclose(ref, frequency, rel_tol=1e-12)}
            weight = sum(sum(h.weights_xyz) for h in mode.harmonics if h.orders[0] in orders)
            require(weight >= 0.8,
                    f"sample {sample.sample_index} mode {mode.raw_mode_index} has weak reference harmonics")
    return max_error


def check_bulk(spectrum: FemBdmmSpectrum, relative_tolerance: float = 0.03) -> float:
    """Test all three periodic directions against the bulk exchange branch."""
    q = math.pi / (5 * BULK_PERIOD_M)
    points = ((-q, -q, -q), (0., 0., 0.), (0., 0., q), (q, q, q))
    require(spectrum.solver_id == "slepc_multi_shift_invert_production_cpu_dense",
            "expected the production FEM CPU modal solver")
    require(len(spectrum.translations_m) == 3, "bulk example requires three translations")
    for axis, vector in enumerate(spectrum.translations_m):
        require(math.dist(vector, tuple(BULK_PERIOD_M * (i == axis) for i in range(3))) < 1e-16,
                "bulk cell translations do not match the three face pairs")
    require(len(spectrum.samples) == len(points), "unexpected number of bulk samples")
    orders = {(0, 0, 0)} | {
        tuple(sign * (i == axis) for i in range(3)) for axis in range(3) for sign in (-1, 1)
    }
    max_error = 0.
    for index, (sample, point) in enumerate(zip(sorted(spectrum.samples, key=lambda x: x.sample_index), points)):
        require(sample.sample_index == index and math.dist(sample.k_rad_per_m, point) < 1e-5,
                "unexpected signed three-dimensional k path")
        require(len(sample.modes) == 1, "expected only the lowest bulk branch")
        mode = sample.modes[0]
        reference = exchange_frequency(math.hypot(*point), 0)
        error = abs(mode.frequency_hz - reference) / reference
        max_error = max(max_error, error)
        require(not mode.zero_mode and abs(mode.frequency_imag_hz) <= 1e-6 * reference
                and error <= relative_tolerance, f"bulk sample {index} exceeds exchange tolerance")
        require(orders.issubset({h.orders for h in mode.harmonics}), "missing 3D reciprocal harmonics")
        primary = next(h for h in mode.harmonics if h.orders == (0, 0, 0))
        require(sum(primary.weights_xyz) >= 0.9, "bulk mode lost its uniform Bloch envelope")
    return max_error


def _read_json(path: Path) -> dict[str, Any]:
    with path.open(encoding="utf-8") as stream:
        value = json.load(stream)
    require(isinstance(value, dict), f"{path} must contain a JSON object")
    return value


def _diagnostics_path(source: Path) -> Path:
    """Locate diagnostics in the same committed generation as the spectrum."""
    if source.is_file():
        require(source.parent.name == "eigen", "pass a run directory or its eigen/spectrum file")
        root = source.parent.parent
    else:
        root = source.parent if source.name == "eigen" else source
    relative = "eigen/diagnostics/solver.v1.json"
    for version in (2, 1):
        selector = root / "frequency_domain" / f"generation.v{version}.json"
        if not selector.is_file():
            continue
        commit = _read_json(selector)
        body = commit.get("content")
        require(isinstance(body, dict) and body.get("schema_version") == f"frequency_domain_artifact_generation.v{version}",
                "invalid generation selector")
        digest = hashlib.sha256(json.dumps(body, ensure_ascii=False, separators=(",", ":")).encode()).hexdigest()
        require(commit.get("generation_id") == "sha256:" + digest, "generation digest mismatch")
        if version == 2:
            root = root / "frequency_domain" / "generations" / digest
        target = root / relative
        members = body.get("members")
        require(isinstance(members, dict), "generation has no members")
        member = members.get(relative)
        current = root
        for part in Path(relative).parts:
            current = current / part
            require(not current.is_symlink(), "solver diagnostics contain a symlink")
        require(isinstance(member, dict) and target.is_file() and target.resolve().is_relative_to(root.resolve()),
                "solver diagnostics are missing from the committed generation")
        data = target.read_bytes()
        require(member.get("byte_length") == len(data)
                and member.get("sha256") == "sha256:" + hashlib.sha256(data).hexdigest(),
                "solver diagnostics digest mismatch")
        return target
    return root / relative


def check_dipolar_diagnostics(spectrum: FemBdmmSpectrum, diagnostics: dict[str, Any]) -> None:
    require(diagnostics.get("complete") is True and diagnostics.get("status") == "ready",
            "solver diagnostics are incomplete")
    records = diagnostics.get("sample_solver_diagnostics")
    require(isinstance(records, list) and len(records) == len(spectrum.samples),
            "missing per-sample solver diagnostics")
    by_index = {r.get("sample_index"): r for r in records if isinstance(r, dict)}
    require(len(by_index) == len(records), "duplicate or malformed diagnostic samples")
    for sample in spectrum.samples:
        record = by_index.get(sample.sample_index)
        require(isinstance(record, dict), "missing diagnostics for a spectrum sample")
        q = record.get("k_vector")
        require(isinstance(q, list) and len(q) == 3
                and all(math.isclose(a, b, rel_tol=1e-9, abs_tol=1e-5)
                        for a, b in zip(q, sample.k_rad_per_m)), "diagnostics use a different k")
        detail = record.get("diagnostics")
        require(isinstance(detail, dict), "missing native sample diagnostics")
        require(detail.get("magnetization_order") == 1 and detail.get("potential_order") == 2,
                "the antidot reference requires P1 magnetization and P2 potential")
        if any(abs(k) > 0 for k in sample.k_rad_per_m):
            require(detail.get("demag_kind") == "floquet_airbox", "nonzero-k dipolar operator was not reported")
            require(detail.get("solver_adapter") == "floquet_airbox_cpu_schur_slepc",
                    "unexpected nonzero-k dipolar solver adapter")
        else:
            require(detail.get("demag_kind") in ("floquet_airbox", "periodic_airbox_k0"),
                    "Gamma dipolar operator was not reported")
            require(detail.get("solver_adapter") == "k0_poisson_airbox_cpu_schur_slepc",
                    "unexpected Gamma dipolar solver adapter")
        execution = detail.get("resolved_execution")
        require(isinstance(execution, dict) and execution.get("device") == "cpu"
                and execution.get("precision") == "double", "expected native CPU FP64 execution")


def check_antidot(spectrum: FemBdmmSpectrum, diagnostics: dict[str, Any]) -> None:
    qmax = math.pi / (2 * ANTIDOT_PERIOD_M)
    check_path(spectrum, ANTIDOT_PERIOD_M, tuple(qmax * i / 8 for i in range(-8, 9)), 2)
    check_dipolar_diagnostics(spectrum, diagnostics)
    require(any(sum(h.weights_xyz) > 1e-10 for sample in spectrum.samples
                for mode in sample.modes for h in mode.harmonics), "all plane-wave projections are zero")


def check_continuation(diagnostics: dict[str, Any]) -> int:
    """Require actual reuse and certified residuals for the antidot benchmark."""
    used = hits = 0
    for record in diagnostics["sample_solver_diagnostics"]:
        detail = record["diagnostics"]
        info = detail.get("bdmm_continuation", {})
        if not any(record["k_vector"]):
            require(not info.get("used"), "Gamma requires the zero-phase solver")
            continue
        require(isinstance(info.get("used"), bool) and info.get("reason"),
                "missing continuation decision")
        if record["sample_index"] == 0:
            require(info["reason"] == "seed" and not info["used"], "invalid initial subspace")
        hits = max(hits, info["assembly_cache_hits"])
        if not info["used"]:
            require(info["reason"] != "certified", "contradictory continuation decision")
            continue
        used += 1
        require(info["reason"] == "certified" and info["counted_modes"] == 2
                and 2 <= info["basis_size"] <= 64
                and info["shifted_solves"] >= info["basis_size"], "invalid reduced space or mode count")
        modes = detail.get("native_mode_block_residuals", [])
        require(len(modes) == 2, "missing native mode residuals")
        for mode in modes:
            residuals = mode["block_residuals"]
            require(residuals.get("certified") is True
                    and residuals.get("floquet_gauge_policy_satisfied") is True
                    and all(0 <= residuals[key] <= 1e-10 for key in ("eps_q", "eps_phi", "eps_full")),
                    "uncertified continued mode")
    require(used > 0, "no sample used the reduced solver")
    require(hits > 0, "no magnetic assembly cache hit")
    return used


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", choices=("exchange", "bulk", "antidot"))
    parser.add_argument("source", type=Path, help="run directory, generation directory or eigen/spectrum file")
    parser.add_argument("--require-continuation", action="store_true",
                        help="also verify reduced solves and operator reuse in the antidot benchmark")
    args = parser.parse_args()
    if args.require_continuation and args.case != "antidot":
        parser.error("--require-continuation is only available for the antidot benchmark")
    spectrum = load_fem_bdmm_spectrum(args.source)
    if args.case in ("exchange", "bulk"):
        error = check_exchange(spectrum) if args.case == "exchange" else check_bulk(spectrum)
        print(f"Exchange oracle passed, maximum relative frequency error {error:.3%}")
    else:
        diagnostics = _read_json(_diagnostics_path(args.source))
        check_antidot(spectrum, diagnostics)
        if args.require_continuation:
            print(f"Certified subspace continuation at {check_continuation(diagnostics)} samples")
        print("Antidot spectrum and per-sample dynamic dipolar diagnostics passed")


if __name__ == "__main__":
    main()
