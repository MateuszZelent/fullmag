#!/usr/bin/env python3
"""Run the exact CPU MPI qualification cases in a managed DEV build."""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import xml.etree.ElementTree as ET


RUNTIME_CASES = (
    "cpu_mpi_runtime_1", "cpu_mpi_runtime_2", "cpu_mpi_runtime_consensus", "cpu_mpi_runtime_4",
    "cpu_mpi_external_owner", "cpu_mpi_rejects_singleton_world",
)
FDM_EXCHANGE_CASES = (
    "fdm_mpi_exchange_1", "fdm_mpi_exchange_contract", "fdm_mpi_exchange_3", "fdm_mpi_exchange_4",
    *(name + suffix for suffix in ("", "_3") for name in (
        "fdm_rk4_cut", "fdm_rk4_stale_halo", "fdm_adaptive_reject", "fdm_endpoint_failure",
        "fdm_fft_film", "fdm_fft_3d", "fdm_demag_remote_impulse", "fdm_fft_llg", "fdm_newell_far_field",
        "fdm_llg_operator_binding", "fdm_adaptive_one_rank", "fdm_fft_film_far",
    )),
)
FDM_CASES = FDM_EXCHANGE_CASES + ("fdm_mpi_uneven_halo_collective_reject", "fdm_mpi_wrong_thread_reject")
SOLVE_CASES = tuple(
    f"cpu_mpi_solve_{lane}_{ranks}" for lane in ("fdm", "fem") for ranks in (1, 2, 3, 4, 5, 6, 10, 15)
)
SPATIAL_CASES = tuple(
    f"cpu_mpi_model_{lane}_{method}_{case}"
    for lane in ("fem", "fdm") for method in ("rk4", "rk45")
    for case in ("analytic", "spatial", "demag")
)
FEM_CASES = (
    "fem_mpi_shared_vertex_exchange", "fem_mpi_air_only_rank", "fem_mpi_permuted_element_ids",
    "fem_mpi_poisson_dirichlet", "fem_mpi_poisson_air_only_rank", "fem_mpi_poisson_collective_reject",
    "fem_mpi_rk4", "fem_mpi_rk4_air_only_rank", "fem_mpi_rk4_collective_reject",
    "fem_mpi_rk4_100_steps", "fem_mpi_rk4_uniform_precession",
    "fem_mpi_rk4_demag", "fem_mpi_rk4_demag_air_only_rank", "fem_mpi_rk4_demag_collective_reject",
    "fem_mpi_rk45_accept", "fem_mpi_rk45_air_only_rank", "fem_mpi_rk45_retry",
    "fem_mpi_rk45_endpoint_failure", "fem_mpi_rk45_collective_reject",
)


def verify_junit(report: Path, name: str) -> None:
    try:
        root = ET.parse(report).getroot()
    except (OSError, ET.ParseError) as error:
        raise ValueError(f"missing or invalid CTest report for {name}") from error
    cases = list(root.iter("testcase"))
    if (len(cases) != 1 or cases[0].get("name") != name
            or cases[0].get("status") != "run"
            or any(cases[0].find(tag) is not None for tag in ("failure", "error", "skipped"))):
        raise ValueError(f"CTest did not execute exactly one successful {name}")


def run_case(build_root: Path, name: str, report_root: Path) -> None:
    report = report_root / f"{name}.xml"
    environment = dict(os.environ, OMPI_ALLOW_RUN_AS_ROOT="1", OMPI_ALLOW_RUN_AS_ROOT_CONFIRM="1",
                       OMP_NUM_THREADS="1", OMP_DYNAMIC="FALSE", OPENBLAS_NUM_THREADS="1", MKL_NUM_THREADS="1")
    if name in SOLVE_CASES or name in SPATIAL_CASES:
        # Local correctness checks may exceed the DEV CPU budget. Never set this on PCSS.
        environment["OMPI_MCA_rmaps_base_oversubscribe"] = "1"
    if name in FEM_CASES or name in RUNTIME_CASES or name in SOLVE_CASES or name in SPATIAL_CASES:
        # Keep CPU MFEM, hypre and libCEED together even in the combined DEV image.
        environment["LD_LIBRARY_PATH"] = os.pathsep.join(
            part for part in ("/opt/fullmag-mfem-cpu/lib", "/opt/fullmag-metis/lib",
                             environment.get("LD_LIBRARY_PATH")) if part)
    cmake = environment.get("FULLMAG_CMAKE", "cmake")
    ctest = str(Path(cmake).with_name("ctest")) if Path(cmake).is_absolute() else "ctest"
    timeout = 300 if name in SPATIAL_CASES else 60
    argv = [ctest, "--test-dir", str(build_root), "--output-on-failure", "--no-tests=error",
            "--timeout", str(timeout), "--output-junit", str(report), "-R", f"^{name}$"]
    print("[cpu-mpi]", *argv, flush=True)
    try:
        result = subprocess.run(argv, env=environment, timeout=timeout + 15, check=False)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise RuntimeError(f"{name}: CTest could not finish: {error}") from error
    if result.returncode:
        raise RuntimeError(f"{name}: CTest exited {result.returncode}")
    verify_junit(report, name)
    print(f"[cpu-mpi] PASS {name}", flush=True)


def main(*, early: bool = False) -> None:
    if (os.environ.get("FULLMAG_DIRECT_COMPOSE") != "1"
            or os.environ.get("FULLMAG_BACKEND_CARGO_PROFILE") != "backend-dev"
            or os.environ.get("FULLMAG_INTERNAL_NATIVE_CONTRACTS") != "cpu-mpi"):
        raise SystemExit("Select cpu-mpi through the managed Docker DEV launcher")
    fem = Path(os.environ["FULLMAG_FEM_NATIVE_BUILD_ROOT"]) / "cpu-mpi"
    suites = [(fem, RUNTIME_CASES), (fem, SOLVE_CASES), (fem, SPATIAL_CASES),
              (fem / "backends/fem", FEM_CASES)]
    if early:
        suites.append((fem, FDM_EXCHANGE_CASES))
    roots = [fem]
    if not early:
        fdm = Path(os.environ["FULLMAG_FDM_NATIVE_BUILD_ROOT"])
        roots.append(fdm)
        suites.append((fdm / "backends/fdm", FDM_CASES))
    for root in roots:
        if not root.is_absolute() or not (root / "CMakeCache.txt").is_file():
            raise SystemExit(f"Missing native build directory {root}")
    with tempfile.TemporaryDirectory(prefix="cpu-mpi-", dir=fem) as directory:
        reports = Path(directory)
        for root, cases in suites:
            for name in cases:
                run_case(root, name, reports)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--early", action="store_true", help="Preflight only, without any package attestation")
    main(early=parser.parse_args().early)
