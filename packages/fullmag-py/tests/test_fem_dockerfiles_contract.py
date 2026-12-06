"""TDD contract tests for R-12, O-5, and N-3 in fem-cpu and fem-gpu Dockerfiles."""

from __future__ import annotations

import ast
import json
import os
from pathlib import Path
import re
import subprocess
import sys


REPO_ROOT = Path(__file__).resolve().parents[3]
CPU_DOCKERFILE = REPO_ROOT / "docker" / "fem-cpu" / "Dockerfile"
GPU_DOCKERFILE = REPO_ROOT / "docker" / "fem-gpu" / "Dockerfile"


def _read(path: Path) -> str:
    return path.read_text(encoding="utf-8")


def _extract_run_scripts(dockerfile_text: str) -> list[str]:
    """Extract logical shell bodies of RUN instructions (joining trailing backslashes)."""
    lines = dockerfile_text.splitlines()
    scripts: list[str] = []
    idx = 0
    while idx < len(lines):
        stripped = lines[idx].lstrip()
        if stripped.startswith("RUN "):
            chunk = [stripped[4:]]
            while chunk[-1].rstrip().endswith("\\") and idx + 1 < len(lines):
                idx += 1
                chunk.append(lines[idx])
            body = "\n".join(chunk)
            if not body.lstrip().startswith("["):
                scripts.append(body)
        idx += 1
    return scripts


def test_r12_fem_cpu_dockerfile_uses_openblas_slepc_patch_hypre_pin_and_env() -> None:
    text = _read(CPU_DOCKERFILE)

    # 1. Replace slow reference Netlib BLAS/LAPACK with high-performance OpenBLAS
    assert "-llapack -lblas" not in text
    assert "libblas-dev" not in text
    assert "liblapack-dev" not in text
    assert "libblas3" not in text
    assert "liblapack3" not in text
    assert "libopenblas-openmp-dev" in text
    assert "libopenblas0-openmp" in text
    assert '--with-blaslapack-lib="-lopenblas"' in text

    # 2. ENV FULLMAG_FEM_WITH_SLEPC must respect FULLMAG_FEM_CPU_WITH_SLEPC
    assert "ENV FULLMAG_FEM_WITH_SLEPC=OFF" not in text
    assert "ENV FULLMAG_FEM_WITH_SLEPC=${FULLMAG_FEM_CPU_WITH_SLEPC}" in text

    # 3. Apply slepc-3.24.3-krylov-residual-work.diff patch on CPU SLEPc build
    assert (
        "COPY docker/fem-gpu/patches/slepc-3.24.3-krylov-residual-work.diff "
        "/tmp/build/slepc-3.24.3-krylov-residual-work.diff" in text
    )
    assert "git apply /tmp/build/slepc-3.24.3-krylov-residual-work.diff" in text
    assert (REPO_ROOT / "docker" / "fem-gpu" / "patches" / "slepc-3.24.3-krylov-residual-work.diff").is_file()

    # 4. Pin and verify HYPRE version & SHA commit matching fem-gpu
    gpu_text = _read(GPU_DOCKERFILE)
    gpu_hypre_ref = re.search(r"^ENV HYPRE_REF=(\S+)$", gpu_text, re.M)
    gpu_hypre_sha = re.search(r"^ENV HYPRE_SOURCE_COMMIT=([0-9a-f]{40})$", gpu_text, re.M)
    assert gpu_hypre_ref and gpu_hypre_sha
    assert f"ENV HYPRE_REF={gpu_hypre_ref.group(1)}" in text
    assert f"ENV HYPRE_SOURCE_COMMIT={gpu_hypre_sha.group(1)}" in text
    assert 'test "$(git -C hypre rev-parse HEAD)" = "${HYPRE_SOURCE_COMMIT}"' in text

    # 5. Verify MUMPS/METIS/ParMETIS/ScaLAPACK macros and record flags in build inputs JSON
    for macro in ("PETSC_HAVE_MUMPS", "PETSC_HAVE_METIS", "PETSC_HAVE_PARMETIS", "PETSC_HAVE_SCALAPACK"):
        assert macro in text

    json_line_match = re.search(
        r'python3 -c "(import json,os;.*fem-cpu-slepc-build-inputs\.json.*)"',
        text,
    )
    assert json_line_match is not None
    snippet = json_line_match.group(1).replace("\\\\n", "\\n")
    ast.parse(snippet)
    for expected_flag in (
        "--with-blaslapack-lib=-lopenblas",
        "--download-mumps",
        "--download-scalapack",
        "--with-metis-dir=/opt/fullmag-metis",
        "--with-parmetis-dir=/opt/fullmag-metis",
        "slepc-3.24.3-krylov-residual-work.diff",
    ):
        assert expected_flag in snippet


def test_o5_n3_fem_gpu_dockerfile_removes_system_petsc_slepc_dedups_openmpi_and_verifies_hypre() -> None:
    text = _read(GPU_DOCKERFILE)
    deps_stage, runtime_stage = text.split("FROM cuda-base-normalized AS fem-gpu-dev", 1)

    # O-5: Remove conflicting Ubuntu 20.04 system PETSc/SLEPc 3.12 CPU-only packages
    assert "libpetsc-real-dev" not in runtime_stage
    assert "libslepc-real-dev" not in runtime_stage
    assert "libslepc-real3.12-dev" not in runtime_stage

    # N-3: Deduplicate repeated libopenmpi-dev in fem-gpu-dev apt-get install
    apt_block_match = re.search(
        r"RUN apt-get update &&.*?rm -rf /var/lib/apt/lists/\*",
        runtime_stage,
        flags=re.DOTALL,
    )
    assert apt_block_match is not None
    assert apt_block_match.group(0).count("libopenmpi-dev") == 1

    # O-5: HYPRE cuda_async option hygiene — clean comment & fail-closed macro check
    assert "Ä‚" not in deps_stage
    assert "cuda_async) variant_flags=(--without-umpire --enable-device-malloc-async) ;;" in deps_stage
    assert "HYPRE_USING_DEVICE_MALLOC_ASYNC" in deps_stage
    # Verify fail-closed assertion on selected HYPRE memory variant macro
    assert "hypre memory variant macro mismatch" in deps_stage


def test_fem_dockerfiles_run_scripts_pass_bash_syntax_check() -> None:
    for dockerfile in (CPU_DOCKERFILE, GPU_DOCKERFILE):
        scripts = _extract_run_scripts(_read(dockerfile))
        assert scripts, f"no RUN blocks extracted from {dockerfile}"
        for idx, script in enumerate(scripts):
            res = subprocess.run(
                ["bash", "-n"],
                input=script,
                text=True,
                capture_output=True,
                check=False,
            )
            assert res.returncode == 0, (
                f"{dockerfile} RUN block #{idx} failed bash -n:\n{res.stderr}\n{script}"
            )


def test_fem_cpu_slepc_metadata_writer_snippet_executes(tmp_path: Path) -> None:
    text = _read(CPU_DOCKERFILE)
    match = re.search(
        r'python3 -c "(import json,os;.*fem-cpu-slepc-build-inputs\.json.*)"',
        text,
    )
    assert match is not None
    snippet = match.group(1).replace("\\\\n", "\\n")
    (tmp_path / "share" / "fullmag").mkdir(parents=True)
    env = {
        **os.environ,
        "INSTALL_PREFIX": str(tmp_path),
        "PETSC_REF": "v3.24.6",
        "PETSC_SOURCE_COMMIT": "1467453aedb62826efc970ceafc4bd6dab8229ab",
        "PETSC_OBSERVED_COMMIT": "1467453aedb62826efc970ceafc4bd6dab8229ab",
        "PETSC_VERSION": "3.24.6",
        "PETSC_CONF_SHA256": "0" * 64,
        "PETSC_PKGCONFIG_DIR": str(tmp_path / "lib/pkgconfig"),
        "OPENBLAS_DEV_PACKAGE_VERSION": "0.3.20+ds-1",
        "SLEPC_REF": "v3.24.3",
        "SLEPC_SOURCE_COMMIT": "4c754d7d3ae067837670828a304512798334fb3a",
        "SLEPC_OBSERVED_COMMIT": "4c754d7d3ae067837670828a304512798334fb3a",
        "SLEPC_VERSION": "3.24.3",
        "SLEPC_RESOLVED_BUILD_ARCH": "installed-arch-linux-cpu",
        "SLEPC_PKGCONFIG_DIR": str(tmp_path / "lib/pkgconfig"),
        "HYPRE_REF": "v3.1.0",
        "HYPRE_SOURCE_COMMIT": "9dc9e18aed6a945a95f966e57daacfb1c269f6ec",
        "HYPRE_OBSERVED_COMMIT": "9dc9e18aed6a945a95f966e57daacfb1c269f6ec",
        "FULLMAG_FEM_CPU_RESOLVED_BUILD_JOBS": "4",
    }
    res = subprocess.run([sys.executable, "-c", snippet], env=env, capture_output=True, text=True)
    assert res.returncode == 0, res.stderr
    written = json.loads((tmp_path / "share/fullmag/fem-cpu-slepc-build-inputs.json").read_text())
    assert "--with-blaslapack-lib=-lopenblas" in written["petsc_configure_flags"]
    assert "--download-mumps" in written["petsc_configure_flags"]
    assert "--download-scalapack" in written["petsc_configure_flags"]
    assert "--with-metis-dir=/opt/fullmag-metis" in written["petsc_configure_flags"]
    assert "--with-parmetis-dir=/opt/fullmag-metis" in written["petsc_configure_flags"]
    assert written["slepc_patches"] == ["slepc-3.24.3-krylov-residual-work.diff"]
    assert written["petsc_have_mumps"] is True


def test_fem_gpu_hypre_variant_macro_check_passes_and_fails_closed(tmp_path: Path) -> None:
    text = _read(GPU_DOCKERFILE)
    match = re.search(
        r"python3 -c '(import hashlib,json,os,re,sys;.*hypre-build-metadata\.json.*)'",
        text,
    )
    assert match is not None
    snippet = match.group(1)
    ast.parse(snippet)

    (tmp_path / "include").mkdir(parents=True)
    (tmp_path / "share/fullmag").mkdir(parents=True)
    header = tmp_path / "include/HYPRE_config.h"

    base_env = {
        **os.environ,
        "INSTALL_PREFIX": str(tmp_path),
        "HYPRE_GPU_ARCHITECTURES": "80 89 90",
        "HYPRE_CONFIGURE_FLAGS": json.dumps(["--without-umpire", "--enable-device-malloc-async"]),
    }

    # Matching cuda_async macro passes and writes metadata JSON
    header.write_text("#define HYPRE_USING_DEVICE_MALLOC_ASYNC 1\n", encoding="utf-8")
    ok = subprocess.run(
        [sys.executable, "-c", snippet],
        env={**base_env, "HYPRE_MEMORY_VARIANT": "cuda_async"},
        capture_output=True,
        text=True,
    )
    assert ok.returncode == 0, ok.stderr
    meta = json.loads((tmp_path / "share/fullmag/hypre-build-metadata.json").read_text())
    assert meta["hypre_memory_variant"] == "cuda_async"
    assert meta["hypre_config_macros"]["HYPRE_USING_DEVICE_MALLOC_ASYNC"] is True

    # Missing cuda_async macro fails closed
    header.write_text("/* HYPRE_USING_DEVICE_MALLOC_ASYNC not enabled */\n", encoding="utf-8")
    bad = subprocess.run(
        [sys.executable, "-c", snippet],
        env={**base_env, "HYPRE_MEMORY_VARIANT": "cuda_async"},
        capture_output=True,
        text=True,
    )
    assert bad.returncode != 0
    assert "hypre memory variant macro mismatch" in bad.stderr
