"""Single-host FDM MPI checks on the GitHub Actions runner, independent of GPU and MFEM."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from run_cpu_mpi_dev_contract import FDM_EXCHANGE_CASES, run_case


def check(build: Path, *, fftw: bool) -> None:
    options = [
        "-DFULLMAG_ENABLE_CUDA=OFF", "-DFULLMAG_ENABLE_FEM_GPU=OFF",
        "-DFULLMAG_FDM_ENABLE_MKL=OFF", "-DFULLMAG_FEM_WITH_MKL=OFF",
        "-DFULLMAG_FDM_ENABLE_MPI=ON", "-DMPIEXEC_PREFLAGS=--oversubscribe",
        "-DCMAKE_BUILD_TYPE=Release",
    ]
    if not fftw:
        # Simulate the missing development header even on runners with FFTW installed.
        options.append("-DFULLMAG_FFTW_MPI_INCLUDE_DIR:PATH=OFF")
    subprocess.run(["cmake", "-S", str(ROOT / "native"), "-B", str(build), *options], check=True)
    subprocess.run(["cmake", "--build", str(build), "--target", "fdm_mpi_exchange_contract",
                    "--parallel", "2"], check=True)
    suite = build / "backends/fdm"
    planned = json.loads(subprocess.check_output(
        ["ctest", "--test-dir", str(suite), "--show-only=json-v1"]
    ))
    names = {test["name"] for test in planned["tests"]} & set(FDM_EXCHANGE_CASES)
    expected = {name for name in FDM_EXCHANGE_CASES if fftw or name.startswith("fdm_mpi_exchange_")}
    if names != expected:
        raise RuntimeError(f"Unexpected MPI cases for fftw={fftw}: {sorted(names ^ expected)}")
    for name in sorted(expected):
        run_case(suite, name, build)


if __name__ == "__main__":
    if os.environ.get("GITHUB_ACTIONS") != "true":
        raise SystemExit("Use the fdm-cpu-mpi CI job or the managed Docker DEV cpu-mpi profile")
    with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"]) as tmp:
        check(Path(tmp) / "exchange", fftw=False)
        check(Path(tmp) / "llg", fftw=True)
