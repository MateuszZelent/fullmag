"""Verify native relaxation and magnetic spaces under the managed verification lock."""
import hashlib
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def build_jobs(environment):
    """Scale native compilation to the container budget, at about 3 GiB per CUDA job."""
    cpus = int(environment.get("FULLMAG_DOCKER_CPU_MILLIS", "0")) // 1000
    memory_gib = int(environment.get("FULLMAG_DOCKER_MEMORY_BYTES", "0")) // 1024 ** 3
    return max(2, min(cpus, memory_gib // 3))


def main(snapshot, arch, suite="relaxation"):
    if suite not in ("relaxation", "fmr"):
        raise SystemExit("Unknown FEM contract suite")
    source = Path("/opt/fullmag/source")
    temporary = Path("/build/verification/authoring-contracts/tmp")
    if (Path.cwd() != source or Path(os.environ["TMPDIR"]) != temporary
            or not re.fullmatch(r"[a-f0-9]{64}", snapshot)
            or not re.fullmatch(r"[1-9][0-9]{1,2}-real", arch)
            or arch != os.environ["FULLMAG_DEV_CUDA_ARCHITECTURES"]):
        raise SystemExit("Native contracts require the selected backend, source and CUDA target")
    targets = ("fem_relaxation_source_contract", "fem_relaxation_energy_derivative_contract",
               "fem_mesh_space_preparation_contract", "fem_plan_fields_contract",
               "fem_contract_validation", "fem_relaxation_operator_contract",
               "fem_bernstein_tangent_transfer_contract", "fem_bernstein_two_level_contract",
               "fem_bernstein_mixed_cycle_contract",
               "fem_stage_completion_contract", "fem_rk_explicit_contract",
               "fem_pgbb_sphere_chord_contract", "fem_ni_prism_pgbb_contract")
    if suite == "fmr":
        targets = ("fem_driven_response_contract", "fem_driven_response_cudss_contract")
    with tempfile.TemporaryDirectory(dir=temporary, prefix=suite + "-") as name:
        build = Path(name)
        directory = build / "backends/fem"
        # Configure from the same read-only sources. Keep the published runtime untouched.
        subprocess.run([
            "cmake", "-S", str(source / "native"), "-B", name,
            "-DCMAKE_BUILD_TYPE=Release", "-DFULLMAG_DIRECT_COMPOSE=1",
            "-DFULLMAG_FEM_SOURCE_SNAPSHOT_SHA256=" + snapshot,
            "-DFULLMAG_ENABLE_CUDA=ON", "-DFULLMAG_ENABLE_FEM_GPU=ON",
            "-DFULLMAG_FEM_REQUIRE_GPU=ON", "-DFULLMAG_USE_MFEM_STACK=ON",
            "-DCMAKE_CUDA_ARCHITECTURES=" + arch, "-DFULLMAG_FEM_WITH_SLEPC=ON",
            "-DFULLMAG_EXTERNAL_FDM_LIB_DIR=/opt/fullmag/package/lib",
            "-DFULLMAG_CUDSS_ROOT=" + os.environ.get("FULLMAG_CUDSS_ROOT", ""),
            "-DMKLROOT=" + os.environ.get("MKLROOT", ""),
        ], check=True)
        subprocess.run(["cmake", "--build", name, "--parallel", str(build_jobs(os.environ)),
                        "--target", *targets], check=True)
        environment = dict(os.environ, LD_LIBRARY_PATH=str(directory) + ":" + os.environ["LD_LIBRARY_PATH"])
        for artifact in ("libfullmag_fem.so", *targets):
            with (directory / artifact).open("rb") as stream:
                digest = hashlib.sha256()
                for block in iter(lambda: stream.read(1024 * 1024), b""):
                    digest.update(block)
                print(artifact, digest.hexdigest(), flush=True)
        # Each executable emits its own PASS marker after its last assertion.
        for target in targets:
            subprocess.run([directory / target], env=environment, check=True)
        if suite == "fmr":
            return
        # Reuse the same verified executable as the separate CPU CTest.
        subprocess.run([
            directory / "fem_ni_prism_pgbb_contract",
            source / "backends/fem/tests/ni_prism_r47.txt", "--poisson-probe",
        ], env=environment, check=True)


if __name__ == "__main__":
    main(*sys.argv[1:])
