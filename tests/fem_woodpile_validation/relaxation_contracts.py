"""Verify native relaxation and magnetic spaces under the managed verification lock."""
import hashlib
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def main(snapshot, arch):
    source = Path("/opt/fullmag/source")
    temporary = Path("/build/verification/authoring-contracts/tmp")
    if (Path.cwd() != source or Path(os.environ["TMPDIR"]) != temporary
            or not re.fullmatch(r"[a-f0-9]{64}", snapshot)
            or not re.fullmatch(r"[1-9][0-9]{1,2}-real", arch)
            or arch != os.environ["FULLMAG_DEV_CUDA_ARCHITECTURES"]):
        raise SystemExit("Native contracts require the selected backend, source and CUDA target")
    targets = ("fem_relaxation_source_contract", "fem_relaxation_energy_derivative_contract",
               "fem_mesh_space_preparation_contract", "fem_plan_fields_contract",
               "fem_contract_validation")
    with tempfile.TemporaryDirectory(dir=temporary, prefix="relaxation-") as name:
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
        subprocess.run(["cmake", "--build", name, "--parallel", "2", "--target", *targets], check=True)
        environment = dict(os.environ, LD_LIBRARY_PATH=str(directory) + ":" + os.environ["LD_LIBRARY_PATH"])
        for artifact in ("libfullmag_fem.so", *targets):
            with (directory / artifact).open("rb") as stream:
                digest = hashlib.sha256()
                for block in iter(lambda: stream.read(1024 * 1024), b""):
                    digest.update(block)
                print(artifact, digest.hexdigest(), flush=True)
        subprocess.run([directory / targets[0]], env=environment, check=True)
        print("PASS: FEM relaxation source contract", flush=True)
        subprocess.run([directory / targets[1]], env=environment, check=True)
        for target in targets[2:]:
            subprocess.run([directory / target], env=environment, check=True)
            print("PASS:", target, flush=True)


if __name__ == "__main__":
    main(*sys.argv[1:])
