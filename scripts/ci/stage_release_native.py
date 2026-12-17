"""Connect the hosted native build to Cargo and stage only runtime libraries."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys


MODULES = ("fdm", "fem", "postprocess")
CUDA_LIBS = (
    "libcudart.so.12", "libcublas.so.12", "libcublasLt.so.12", "libcufft.so.11",
    "libcusparse.so.12", "libcusolver.so.11", "libcurand.so.10", "libnvJitLink.so.12",
)
WINDOWS_CUDA = re.compile(
    r"(?:(?:cudart|cublas|cublasLt|cufft|cusparse|cusolver|curand)64_\d+|nvJitLink_\d+_\d+)\.dll", re.I
)


def check_cuda_name(name):
    if name not in CUDA_LIBS and not WINDOWS_CUDA.fullmatch(name):
        raise ValueError(f"Not a permitted CUDA runtime library: {name}")


def product(build, name):
    hits = [p for p in build.rglob(name) if p.is_file() and p.stat().st_size]
    if len(hits) != 1 or not hits[0].resolve().is_relative_to(build):
        raise ValueError(f"Expected one build output named {name}, found {hits}")
    return hits[0]


def desktop_cuda_targets(cache):
    # A bare numeric CMake target emits both real code and forward-compatible PTX.
    text = cache.read_text(encoding="utf-8")
    keys = ("CMAKE_CUDA_ARCHITECTURES", "FULLMAG_FDM_CUDA_ARCHITECTURES")
    fem, fdm = (re.findall(rf"^{key}:[A-Z_]+=(.*)$", text, re.MULTILINE) for key in keys)
    if len(fem) != 1 or fem != fdm or not re.fullmatch(r"[1-9][0-9]+", fem[0]):
        raise ValueError(f"Expected matching numeric desktop CUDA architectures: FEM={fem}, FDM={fdm}")
    return f"{fem[0]}-real;{fem[0]}-virtual"


def link_directories(build, windows):
    return {
        f"FULLMAG_{module.upper()}_LIB_DIR": product(
            build, f"fullmag_{module}.lib" if windows else f"libfullmag_{module}.so"
        ).parent
        for module in MODULES
    }


def verify_fem_exports(library, windows):
    """Check the namespace-scoped C entry points before the Rust link."""
    if windows:
        dumpbin = Path(os.environ["VCToolsInstallDir"]) / "bin/Hostx64/x64/dumpbin.exe"
        command = [dumpbin, "/nologo", "/exports", library]
    else:
        command = ["nm", "-D", "--defined-only", library]
    output = subprocess.check_output(command, text=True, errors="replace")
    names = set(re.findall(r"\bfullmag_fem_\w+\b", output))
    required = {"fullmag_fem_compute_p2_tet4_edge_dofs", "fullmag_fem_process_runtime_finalize_v1"}
    required.update(f"fullmag_fem_p2_volume_average_gradient_workspace_{op}_v1"
                    for op in ("create", "evaluate", "periodic_dof_map", "destroy"))
    if missing := sorted(required - names):
        raise ValueError(f"{library.name} lacks FEM exports: {', '.join(missing)}")
    print(f"Verified {len(required)} FEM exports in {library.name}")


def copy_library(source, directory):
    if not source.is_file() or source.stat().st_size == 0:
        raise ValueError(f"Missing shared library: {source}")
    target = directory / source.name
    if target.exists() or target.is_symlink():
        raise ValueError(f"Duplicate library: {target}")
    print(f"Bundling {source.name} ({source.stat().st_size} bytes)")
    shutil.copyfile(source, target)
    return target


MSMPI_HASH = "47443829114d8d8670f77af98939fe876d33eceb35d0ce4e0e85efeec4d87213"


def stage_msmpi(work, root):
    installer = work / "MSMpiSetup.exe"
    if hashlib.sha256(installer.read_bytes()).hexdigest() != MSMPI_HASH:
        raise ValueError("Unexpected Microsoft MPI installer SHA-256")
    folder = root / "prerequisites"
    folder.mkdir()
    shutil.copyfile(installer, folder / installer.name)


def stage_mpich(prefix, lib, notices):
    # The upstream libmpi.so.12 searches $ORIGIN/mpich for libfabric and UCX.
    copy_library(prefix / "lib/libmpi.so.12", lib)
    shutil.copytree(prefix / "lib/mpich", lib / "mpich")
    # UCX reads ../etc/ucx/ucx.conf relative to lib/mpich/libucs.so.0.
    # Desktop hypre uses MPI_COMM_SELF. Skip unrelated network and shared
    # memory transports at startup, while respecting an explicit UCX_TLS.
    config = lib / "etc/ucx/ucx.conf"
    config.parent.mkdir(parents=True)
    config.write_bytes(b"UCX_TLS=self\n")
    shutil.copytree(prefix / "licenses", notices / "MPICH")


def stage_linux(root, work, notices, *, mpi=False):
    lib = root / "lib"
    lib.mkdir()
    for module in MODULES:
        soname = ".so" if module == "postprocess" else ".so.0"
        path = copy_library(product(work / "build", f"libfullmag_{module}{soname}"), lib)
        # Keep transitive dependencies in the same directory without modifying
        # any NVIDIA redistributable or requiring a global LD_LIBRARY_PATH.
        subprocess.run(["patchelf", "--force-rpath", "--set-rpath", "$ORIGIN", path], check=True)
    if mpi:
        stage_mpich(work / "mpich", lib, notices)
    copy_library(work / "cudss/lib/libcudss.so.0", lib)
    for name in CUDA_LIBS:
        check_cuda_name(name)
        source = work / "cuda/lib" / name
        if source.resolve().parent != source.parent:
            raise ValueError(f"Unexpected CUDA library link: {source}")
        copy_library(source, lib)
    for name, package in (("libgmp.so.10", "libgmp10"), ("libmpfr.so.6", "libmpfr6"), ("libgomp.so.1", "libgomp1")):
        copy_library(Path("/usr/lib/x86_64-linux-gnu") / name, lib)
        shutil.copyfile(Path("/usr/share/doc") / package / "copyright", notices / f"{package}.txt")
    for binary in ("fullmag", "fullmag-api"):
        exe = root / "bin" / binary
        subprocess.run(["patchelf", "--set-rpath", "$ORIGIN/../lib", exe], check=True)
        output = subprocess.check_output(["ldd", exe], text=True, env=dict(os.environ, LD_LIBRARY_PATH=""))
        if "not found" in output:
            raise ValueError(f"Unresolved desktop library for {exe.name}:\n{output}")
        for line in output.splitlines():
            if " => " not in line:
                continue
            soname, resolved = line.strip().split(" => ", 1)
            expected = lib / soname
            if mpi and (lib / "mpich" / soname).is_file():
                expected = lib / "mpich" / soname
            if expected.is_file() and not Path(resolved.rsplit(" (", 1)[0]).samefile(expected):
                raise ValueError(f"Runtime dependency resolved outside the archive: {line}")


def stage_windows_dependencies(root, repo, *, work=None, mpi=False):
    """Resolve the executable directory independently of Python and the runner PATH."""
    sys.path.insert(0, str(repo / "scripts/windows"))
    from plan_pe_dependencies import plan_dependencies
    from verify_pe_dependencies import audit_bin, file_sha256

    out = root / "bin"
    redist = Path(os.environ["VCToolsRedistDir"]) / "x64"
    roots = [p for p in redist.iterdir() if re.fullmatch(r"Microsoft\.VC\d+\.(CRT|OpenMP|CXXAMP)", p.name)]
    dumpbin = Path(os.environ["VCToolsInstallDir"]) / "bin/Hostx64/x64/dumpbin.exe"
    native = work is not None
    if native:
        cuda = work / "cuda/bin"
        roots.extend([repo / "_deps/vcpkg/installed/x64-windows/bin", cuda, work / "cudss/bin"])
        # cuBLAS and cuSPARSE may load these two dynamically on first use.
        for pattern in ("cublasLt64_*.dll", "nvJitLink_*.dll"):
            path = product(cuda, pattern)
            check_cuda_name(path.name)
            copy_library(path, out)
    plan = plan_dependencies(out, dumpbin, roots, allow_cuda_driver=native, allow_msmpi=mpi)
    for item in plan["sources"]:
        source = Path(item["source"])
        if native and source.is_relative_to(cuda):
            check_cuda_name(source.name)
        file = copy_library(source, out)
        if file_sha256(file) != item["sha256"]:
            raise ValueError(f"Windows library digest mismatch: {file}")
    audit_bin(out, dumpbin, allow_cuda_driver=native, allow_msmpi=mpi)


def stage_windows(root, work, repo, notices, *, mpi=False):
    for module in MODULES:
        copy_library(product(work / "build", f"fullmag_{module}.dll"), root / "bin")
    stage_windows_dependencies(root, repo, work=work, mpi=mpi)
    ports = repo / "_deps/vcpkg/installed/x64-windows"
    for package in ("gmp", "mpfr", "boost-math", "boost-multiprecision", "boost-rational"):
        shutil.copyfile(ports / "share" / package / "copyright", notices / f"{package}.txt")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", nargs="?", type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[2]
    if (os.environ.get("GITHUB_ACTIONS") != "true" or os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted"
            or repo != Path(os.environ["GITHUB_WORKSPACE"]).resolve()
            or subprocess.check_output(["git", "-C", repo, "rev-parse", "HEAD"], text=True).strip() != os.environ["GITHUB_SHA"]):
        sys.exit("A pinned GitHub-hosted desktop release checkout is required")
    work = Path(os.environ["RUNNER_TEMP"]).resolve() / "fullmag-native"
    windows = os.name == "nt"
    if args.archive is None:
        links = link_directories(work / "build", windows)
        library = product(work / "build", "fullmag_fem.dll" if windows else "libfullmag_fem.so")
        verify_fem_exports(library, windows)
        targets = desktop_cuda_targets(work / "build/CMakeCache.txt")
        with Path(os.environ["GITHUB_ENV"]).open("a", encoding="utf-8") as env:
            print(f"FULLMAG_DESKTOP_CUDA_TARGETS={targets}", file=env)
            for name, path in links.items():
                print(f"{name}={path}", file=env)
        return
    root = args.archive.resolve(strict=True)
    if root.parent != repo / "dist" or not root.name.startswith("fullmag-"):
        sys.exit("Expected the desktop package under dist/")
    if windows and os.environ.get("DESKTOP_PROFILE") == "reference":
        stage_windows_dependencies(root, repo)
        return
    notices = root / "licenses"
    notices.mkdir(exist_ok=True)
    shutil.copyfile(work / "cuda/LICENSE", notices / "NVIDIA-CUDA.txt")
    shutil.copyfile(work / "cudss/LICENSE", notices / "NVIDIA-cuDSS.txt")
    shutil.copyfile(repo / "_deps/mfem/LICENSE", notices / "MFEM.txt")
    hypre = repo / "_deps/hypre"
    shutil.copyfile(hypre / "COPYRIGHT", notices / "hypre-COPYRIGHT.txt")
    for license_file in hypre.glob("LICENSE*"):
        if license_file.is_file():
            shutil.copyfile(license_file, notices / f"hypre-{license_file.name}.txt")
    mpi = os.environ.get("DESKTOP_MPI") == "1"
    if windows:
        if mpi:
            from release_desktop_native import MSMPI_URL, download

            installer = work / "MSMpiSetup.exe"
            download(MSMPI_URL + "msmpisetup.exe", installer)
            stage_msmpi(work, root)
            # Install on the disposable hosted test runner only. The archive
            # carries Microsoft's unmodified installer for a user to run.
            if not (Path(os.environ["SystemRoot"]) / "System32/msmpi.dll").is_file():
                subprocess.run([installer, "-unattend"], check=True, timeout=180)
        stage_windows(root, work, repo, notices, mpi=mpi)
    else:
        stage_linux(root, work, notices, mpi=mpi)


if __name__ == "__main__":
    main()
