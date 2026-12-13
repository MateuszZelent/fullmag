"""Independent one-cell Kittel check for the signed FDM slab spectra."""

import argparse
import json
import math
from pathlib import Path


def expected_omega(kx: float) -> float:
    ms = 140.0e3
    mu0 = 4e-7 * math.pi
    exchange = 2 * 3.7e-12 / (mu0 * ms)
    dx, thickness = 6e-9, 12e-9
    field = 0.5 / mu0 - ms + exchange * 4 * (math.sin(kx * dx / 2) / dx) ** 2
    x = abs(kx) * thickness
    dynamic_demag = 0.0 if x == 0 else ms * (1 + math.expm1(-x) / x)
    return 2.211e5 * math.sqrt(field * (field + dynamic_demag))


def check_fdm_bloch_slab(spectra: list[Path]) -> dict[str, float]:
    frequencies = {}
    largest_relative_error = 0.0
    for path in spectra:
        document = json.loads(path.read_text(encoding="utf-8"))
        if document["schema_version"] != "eigen_spectrum.v2" or document["used_gpu"]:
            raise ValueError(f"{path} lacks the requested CPU spectral artifact")
        if (
            document["backend_engine_id"] != "fdm_cpu_reference"
            or document["solver_model"] != "fdm_bloch_slab_hermitian"
        ):
            raise ValueError(f"{path} was produced by a different solver")
        [sample] = document["samples"]
        [mode] = sample["modes"]
        kx, ky, kz = sample["k_rad_per_m"]
        if ky or kz or kx in frequencies or mode["omega_im_rad_s"] != 0:
            raise ValueError("expected distinct conservative x sectors")
        omega = mode["omega_re_rad_s"]
        expected = expected_omega(kx)
        relative_error = abs(omega - expected) / expected
        if not math.isfinite(relative_error) or relative_error > 1e-10:
            raise ValueError(f"{path} differs from the Kittel root by {relative_error:.3e}")
        frequency_hz = mode["frequency_hz"]
        if not math.isclose(2 * math.pi * frequency_hz, omega, rel_tol=1e-12):
            raise ValueError(f"{path} has inconsistent angular and cyclic frequencies")
        for field in ("frequency_error_bound_rad_per_s", "pencil_residual_l2_per_s"):
            if not 0 <= mode[field] <= 1e-9 * omega:
                raise ValueError(f"{path} has an invalid or excessive {field}")
        frequencies[kx] = omega
        largest_relative_error = max(largest_relative_error, relative_error)
    q = math.pi / (8 * 6e-9)
    if set(frequencies) != {0.0, q, -q}:
        raise ValueError("expected Gamma and the two authored signed Bloch sectors")
    return {"largest_analytic_relative_error": largest_relative_error}


def check_cli_run_receipt(receipt: Path) -> None:
    document = json.loads(receipt.read_text(encoding="utf-8"))
    if (
        document["schema"] != "fullmag.script_run_receipt.v1"
        or document["outcome"]["status"] != "completed"
        or document["outcome"]["exit_code"] != 0
    ):
        raise ValueError(f"{receipt} does not attest a completed script session")
    resolved = document["resolved"]
    if (
        resolved is None
        or resolved["requested_effective"]["device"] != "cpu"
        or resolved["backend"] != "fdm"
        or resolved["device"] != "cpu"
        or resolved["precision"] != "double"
        or resolved["engine_id"] != "fdm_cpu_reference"
        or resolved["fallback"] is not None
    ):
        raise ValueError(f"{receipt} does not identify a CPU FP64 reference session")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("spectra", nargs=3, type=Path, help="three eigen/spectrum.v2.json files")
    parser.add_argument("--run-receipt", type=Path, help="managed script run receipt")
    args = parser.parse_args()
    if args.run_receipt is not None:
        check_cli_run_receipt(args.run_receipt)
    print(json.dumps(check_fdm_bloch_slab(args.spectra), indent=2))
