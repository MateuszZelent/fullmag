"""Build the native C ABI used by the desktop CLI and API on hosted CI."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
import zipfile


REDIST = "https://developer.download.nvidia.com/compute/cuda/redist/"
CUDA = "12.8.1"
CUDSS_URL = "https://developer.download.nvidia.com/compute/cudss/redist/"
CUDSS_HASH = "77ce67314c6b0107bd2112e6ad6de65a955a246190492234f9470fc2a702fa0b"
HYPRE_REF = "9dc9e18aed6a945a95f966e57daacfb1c269f6ec"
MANIFEST_HASH = "249e28a83008d711d5f72880541c8be6253f6d61608461de4fcb715554a6cf17"
COMPONENTS = (
    "cuda_cccl", "cuda_cudart", "cuda_nvcc", "cuda_nvtx", "cuda_profiler_api",
    "libcublas", "libcufft", "libcurand", "libcusolver", "libcusparse", "libnvjitlink",
)
# sm_80 SASS also runs on sm_86 and sm_89. Retain PTX for later devices.
ARCH = "80"
WINDOWS = sys.platform == "win32"
DEVICE_POISSON = os.environ.get("DESKTOP_MPI") == "1"
MFEM_REF = "d964264cdb9a13e94a201b6c236c7721e0c8765f"


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def member_path(name):
    parts = PurePosixPath(name).parts
    if not parts or ".." in parts or parts[0] == "/" or ":" in name or "\\" in name:
        raise ValueError(f"Invalid CUDA member {name!r}")
    # Each official redistributable has one versioned top-level directory.
    if len(parts) == 1:
        return None
    relative = Path(*parts[1:])
    if relative.name.endswith(("_static.lib", "_static.a")) and relative.name not in (
        "cudart_static.lib", "libcudart_static.a",
    ):
        return None
    if relative.suffix == ".a" and relative.name not in ("libcudart_static.a", "libcudadevrt.a", "libculibos.a"):
        return None
    return relative


def unpack_cuda(archive, dest, expected):
    if sha256(archive) != expected:
        raise ValueError(f"CUDA SHA-256 mismatch for {archive.name}")
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as source:
            for entry in source.infolist():
                path = member_path(entry.filename)
                if path is None or entry.is_dir():
                    continue
                if stat.S_ISLNK(entry.external_attr >> 16):
                    raise ValueError("Unexpected Windows SDK link")
                target = dest / path
                target.parent.mkdir(parents=True, exist_ok=True)
                with source.open(entry) as src, target.open("wb") as out:
                    shutil.copyfileobj(src, out, length=1024**2)
    else:
        with tarfile.open(archive, "r|xz") as source:
            for entry in source:
                path = member_path(entry.name)
                if path is None or entry.isdir():
                    continue
                if entry.islnk():
                    raise ValueError(f"Unexpected CUDA archive hardlink {entry.name}")
                entry.name = path.as_posix()
                source.extract(entry, path=dest, filter="data")


def download(url, target):
    for attempt in range(3):
        try:
            with urllib.request.urlopen(url, timeout=100) as response, target.open("wb") as file:
                shutil.copyfileobj(response, file, length=1024**2)
                if "Content-Length" in response.headers and file.tell() != int(response.headers["Content-Length"]):
                    raise OSError(f"Truncated download of {target.name}")
            return
        except OSError:
            if attempt == 2:
                raise
            time.sleep(5 * (1 + attempt))


def install_cuda(work):
    manifest = work / "redistrib.json"
    download(f"{REDIST}redistrib_{CUDA}.json", manifest)
    if sha256(manifest) != MANIFEST_HASH:
        raise ValueError("NVIDIA redistribution manifest SHA-256 mismatch")
    data = json.loads(manifest.read_bytes())
    platform = "windows-x86_64" if WINDOWS else "linux-x86_64"
    cuda = work / "cuda"
    for component in COMPONENTS:
        info = data[component][platform]
        rel = info["relative_path"]
        print("Staging", rel, info["size"], flush=True)
        with tempfile.TemporaryDirectory(dir=work) as tmp:
            archive = Path(tmp) / Path(rel).name
            download(REDIST + rel, archive)
            unpack_cuda(archive, cuda, info["sha256"])
    if not WINDOWS:
        (cuda / "lib64").symlink_to("lib", target_is_directory=True)
    subprocess.run([cuda / "bin" / ("nvcc.exe" if WINDOWS else "nvcc"), "--version"], check=True)


def install_cudss(work):
    manifest = work / "cudss.json"
    download(CUDSS_URL + "redistrib_0.8.0.json", manifest)
    if sha256(manifest) != CUDSS_HASH:
        raise ValueError("cuDSS redistribution manifest SHA-256 mismatch")
    platform = "windows-x86_64" if WINDOWS else "linux-x86_64"
    info = json.loads(manifest.read_bytes())["libcudss"][platform]["cuda12"]
    rel = info["relative_path"]
    print("Staging", rel, info["size"], flush=True)
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        archive = Path(tmp) / Path(rel).name
        download(CUDSS_URL + rel, archive)
        unpack_cuda(archive, work / "cudss", info["sha256"])


MPICH_WHEEL = (
    "https://files.pythonhosted.org/packages/dd/8f/39928760a15e4af007f8d1db3d5241a8b3dad53b0a32ee016acb994b58c3/"
    "mpich-4.3.2-py3-none-manylinux_2_28_x86_64.whl"
)
MPICH_HASH = "afb503104df7e3ba828d86e78f54427ef410e9fc4a2da113de529fc851128ed4"
MSMPI_URL = "https://download.microsoft.com/download/7/2/7/72731ebb-b63c-4170-ade7-836966263a8f/"


def unpack_mpich(archive, dest, expected):
    """Use one MPICH ABI for compilation and delivery, without a system MPI installation."""
    if sha256(archive) != expected:
        raise ValueError("MPICH SHA-256 mismatch")
    with zipfile.ZipFile(archive) as source:
        for path in (
            "include/mpi.h", "include/mpi_proto.h", "include/mpio.h", "lib/libmpi.so.12",
            "lib/mpich/libfabric.so.1", "lib/mpich/libucs.so.0", "lib/mpich/libuct.so.0",
            "lib/mpich/libucs_signal.so.0", "lib/mpich/libucm.so.0", "lib/mpich/libucp.so.0",
        ):
            target = dest / path
            target.parent.mkdir(parents=True, exist_ok=True)
            with source.open("mpich-4.3.2.data/data/" + path) as reader, target.open("xb") as writer:
                shutil.copyfileobj(reader, writer)
        notices = dest / "licenses"
        notices.mkdir()
        for name in source.namelist():
            if name.startswith("mpich-4.3.2.dist-info/licenses/LICENSE"):
                with (notices / PurePosixPath(name).name).open("xb") as out:
                    out.write(source.read(name))
        if not (notices / "LICENSE").is_file():
            raise ValueError("Missing MPICH license")


def prepare_mpi_sdk(work):
    # The pinned MS-MPI SDK is an administrative extraction for this hosted
    # build only. Its import library is not the redistributable runtime.
    if not DEVICE_POISSON:
        return
    if not WINDOWS:
        wheel = work / "mpich.whl"
        download(MPICH_WHEEL, wheel)
        unpack_mpich(wheel, work / "mpich", MPICH_HASH)
        return
    msi = work / "msmpisdk.msi"
    download(MSMPI_URL + "msmpisdk.msi", msi)
    with msi.open("rb") as source:
        digest = hashlib.file_digest(source, "sha512").hexdigest()
    if digest != ("5083f186b463895e804ae73bb36a16f7d5706340a6dc929c0c511b510ad80bd8"
                  "9d97bdde58d2dd836ebab032258c262f0601a9950f9f26f7c05f9b9ea0073cd0"):
        raise ValueError("Unexpected Microsoft MPI SDK digest")
    dest = work / "msmpi"
    subprocess.run(["msiexec.exe", "/a", msi, "/qn", f"TARGETDIR={dest}"], check=True, timeout=120)
    root = dest / "PFiles/Microsoft SDKs/MPI"
    if not (root / "Include/mpi.h").is_file() or not (root / "Lib/x64/msmpi.lib").is_file():
        raise ValueError("Microsoft MPI SDK does not have the expected x64 layout")


def mpi_flags(work):
    if not DEVICE_POISSON:
        return []
    flags = ["-DMPI_CXX_SKIP_MPICXX=ON"]
    if WINDOWS:
        return flags + ["-DMPI_GUESS_LIBRARY_NAME=MSMPI"]
    prefix = work / "mpich"
    for lang in ("C", "CXX"):
        flags += [f"-DMPI_{lang}_COMPILER_INCLUDE_DIRS=" + (prefix / "include").as_posix(),
                  f"-DMPI_{lang}_LIB_NAMES=mpi"]
    return flags + ["-DMPI_mpi_LIBRARY=" + (prefix / "lib/libmpi.so.12").as_posix()]


def cmake_env(work):
    cuda = work / "cuda"
    nvcc = cuda / "bin" / ("nvcc.exe" if WINDOWS else "nvcc")
    env = dict(os.environ, CUDA_PATH=str(cuda), CUDA_HOME=str(cuda), CUDACXX=str(nvcc))
    env["PATH"] = str(cuda / "bin") + os.pathsep + env["PATH"]
    if WINDOWS:
        if DEVICE_POISSON:
            sdk = work / "msmpi/PFiles/Microsoft SDKs/MPI"
            env.update(MSMPI_INC=str(sdk / "Include"), MSMPI_LIB64=str(sdk / "Lib/x64"))
        env["NVCC_PREPEND_FLAGS"] = "--forward-unknown-to-host-compiler --forward-slash-prefix-opts -Xcompiler=/Zc:preprocessor"
    else:
        env["LD_LIBRARY_PATH"] = str(cuda / "lib")
        if DEVICE_POISSON:
            env["LD_LIBRARY_PATH"] += os.pathsep + str(work / "mpich/lib")
    return env


def msvc_compiler_flags():
    # MFEM uses M_PI in __host__ __device__ functions. Both front ends
    # must see _USE_MATH_DEFINES before any math header is included.
    return [
        "-DCMAKE_CXX_FLAGS=/EHsc /bigobj /Zc:preprocessor /utf-8 -D_USE_MATH_DEFINES",
        "-DCMAKE_CUDA_FLAGS=--extended-lambda -Xcompiler=/bigobj,/utf-8 -D_USE_MATH_DEFINES",
    ]


def configure(work, src, dest, flags, env):
    args = [
        "cmake", "-G", "Ninja", "-S", src, "-B", dest, "-DCMAKE_BUILD_TYPE=Release",
        "-DCMAKE_CUDA_ARCHITECTURES=" + ARCH, "-DCMAKE_POSITION_INDEPENDENT_CODE=ON",
        "-DCUDAToolkit_ROOT=" + (work / "cuda").as_posix(), "-DCMAKE_CXX_STANDARD=17",
    ]
    if WINDOWS:
        args.extend(msvc_compiler_flags())
    subprocess.run([*args, *mpi_flags(work), *flags], env=env, check=True)


def select_portable_mfem_reducer(header):
    # v4.10 spells the MSVC bit-count intrinsic __lzclz. Use the existing
    # portable branch for this host-only block-size calculation on Windows.
    original = header.read_bytes()
    newline = b"\r\n" if b"\r\n" in original else b"\n"
    branch = newline.join((
        b"#elif defined(_MSC_VER)",
        b"      return sizeof(unsigned) * 8 - __lzclz(N);",
        b"#else",
    ))
    if original.count(branch) != 1:
        raise ValueError("Unexpected MFEM reducer source")
    header.write_bytes(original.replace(branch, b"#else"))


def patch_header(path, old, new, count=1):
    raw = path.read_bytes()
    if raw.count(old) != count:
        raise ValueError(f"Unexpected MFEM source: {path.name}")
    path.write_bytes(raw.replace(old, new))


def external_cuda_functions(source):
    # NVCC on Windows uses the address of the enclosing host function when
    # lowering extended lambdas. It needs external linkage, even for templates.
    declaration = r"^(?P<template>template<[^\n]+> )?static(?: inline)?(?P<space>[ \n])void "
    functions = re.compile(
        declaration + r"(?P<name>\w+)\s*\([^;{}]*\)\s*\{(?P<body>.*?)^\}", re.M | re.S
    )
    launch = re.compile(r"MFEM_(?:FORALL|LAMBDA|DEVICE|HOST_DEVICE)|\bforall\w*[(<]|ForallWrap|mfem::forall|\breduce\(")
    names = [item["name"] for item in functions.finditer(source) if launch.search(item["body"])]
    for name in set(names):
        source = re.sub(declaration + rf"{name}\b", rf"\g<template>inline\g<space>void {name}", source, flags=re.M)
    return source, len(names)


def patch_mfem_mpi_communicator(path):
    # MPI enables five extra host functions with extended device lambdas.
    # Limit the linkage change to these declarations in the pinned MFEM tree.
    raw = path.read_bytes()
    for name in (b"ExtractSubArray", b"SetSubArray", b"BooleanAddMult", b"BooleanReduceApply"):
        declaration = b"static void " + name + b"("
        if raw.count(declaration) != (2 if name == b"SetSubArray" else 1):
            raise ValueError(f"Unexpected MFEM source: {path.name}")
        raw = raw.replace(declaration, b"inline void " + name + b"(")
    path.write_bytes(raw)


def prepare_windows_mfem(src, *, mpi):
    if mpi:
        patch_mfem_mpi_communicator(src / "general/communication.cpp")
    select_portable_mfem_reducer(src / "general/reducers.hpp")
    patch_header(src / "linalg/kernels.hpp", b"const real_t Epsilon =", b"constexpr real_t Epsilon =")
    # These are host-only lambdas. Retain the abort, avoiding device inline
    # assembly in NVCC's MSVC pass over the host code.
    patch_header(src / "fem/integ/bilininteg_hcurl_kernels.hpp",
                 b'MFEM_ABORT_KERNEL("This kernel should only be used on GPU.");',
                 b'MFEM_ABORT("This kernel should only be used on GPU.");', 3)
    count = 0
    for folder in ("fem", "linalg"):
        for path in sorted((src / folder).rglob("*.cpp")):
            relative = path.relative_to(src).as_posix()
            if relative.startswith(("fem/gslib", "linalg/hypre")):
                continue
            original = path.read_text(encoding="utf-8")
            text, changed = external_cuda_functions(original)
            count += changed
            if relative in ("fem/qspace.cpp", "fem/integ/bilininteg_interp_pa.cpp",
                            "fem/integ/bilininteg_mixedcurl_pa.cpp"):
                if text.count("namespace\n{") != 1:
                    raise ValueError(f"Unexpected anonymous namespace in {relative}")
                ns = f"windows_cuda_{path.stem}"
                text = text.replace("namespace\n{", f"namespace {ns} {{}}\nusing namespace {ns};\nnamespace {ns}\n{{")
            if text != original:
                path.write_text(text, encoding="utf-8")
    if count != 72:
        raise ValueError(f"Unexpected number of MFEM CUDA helpers: {count}")


def mfem_flags(work, *, mpi):
    flags = [
        "-DCMAKE_INSTALL_PREFIX=" + (work / "mfem").as_posix(), "-DBUILD_SHARED_LIBS=OFF",
        "-DMFEM_PRECISION=double", "-DMFEM_USE_MPI=" + ("ON" if mpi else "OFF"), "-DMFEM_USE_METIS=OFF",
        "-DMFEM_USE_CUDA=ON", "-DMFEM_USE_EXCEPTIONS=ON", "-DMFEM_ENABLE_TESTING=OFF",
        "-DMFEM_ENABLE_EXAMPLES=OFF", "-DMFEM_ENABLE_MINIAPPS=OFF",
    ]
    if mpi:
        flags += ["-DHYPRE_DIR=" + (work / "hypre").as_posix(), "-DHYPRE_VERSION=30100"]
    return flags


def build_mfem(work, src):
    if subprocess.check_output(["git", "-C", src, "rev-parse", "HEAD"], text=True).strip() != MFEM_REF:
        raise ValueError("Unexpected MFEM source revision")
    if WINDOWS:
        prepare_windows_mfem(src, mpi=DEVICE_POISSON)
    build = work / "mfem-build"
    env = cmake_env(work)
    configure(work, src, build, mfem_flags(work, mpi=DEVICE_POISSON), env)
    subprocess.run(["cmake", "--build", build, "--target", "mfem", "--parallel", "3", "--", "-k", "8"], env=env, check=True)
    subprocess.run(["cmake", "--install", build], env=env, check=True)


def hypre_flags(work, *, mpi):
    enabled = "ON" if mpi else "OFF"
    return [
        "-DCMAKE_INSTALL_PREFIX=" + (work / "hypre").as_posix(), "-DCMAKE_INSTALL_LIBDIR=lib",
        "-DBUILD_SHARED_LIBS=OFF", "-DHYPRE_ENABLE_MPI=" + enabled, "-DHYPRE_ENABLE_CUDA=" + enabled,
        # Match the container baseline. CUDA hypre auto-selects Umpire unless explicitly disabled.
        "-DHYPRE_ENABLE_UMPIRE=OFF", "-DHYPRE_ENABLE_OPENMP=OFF",
        "-DHYPRE_BUILD_TESTS=OFF", "-DHYPRE_BUILD_EXAMPLES=OFF",
    ]


def build_hypre(work, src):
    if subprocess.check_output(["git", "-C", src, "rev-parse", "HEAD"], text=True).strip() != HYPRE_REF:
        raise ValueError("Unexpected hypre source revision")
    build = work / "hypre-build"
    flags = hypre_flags(work, mpi=DEVICE_POISSON)
    env = cmake_env(work)
    if DEVICE_POISSON:
        configure(work, src / "src", build, flags, env)
    else:
        subprocess.run([
            "cmake", "-G", "Ninja", "-S", src / "src", "-B", build, "-DCMAKE_BUILD_TYPE=Release",
            "-DCMAKE_POSITION_INDEPENDENT_CODE=ON", *flags,
        ], check=True)
    subprocess.run([
        "cmake", "--build", build, "--target", "install", "--parallel", "3", "--", "-k", "10",
    ], check=True, env=env)


def fullmag_flags(work):
    prefix = (work / "mfem").as_posix()
    return [
        "-DFULLMAG_USE_MFEM_STACK=ON", "-DFULLMAG_ENABLE_CUDA=ON", "-DFULLMAG_ENABLE_FEM_GPU=ON",
        "-DCMAKE_CUDA_RUNTIME_LIBRARY=Shared",
        *([] if WINDOWS else ["-DCMAKE_SHARED_LINKER_FLAGS=-Wl,-z,defs"]),
        "-DFULLMAG_FEM_REQUIRE_GPU=ON", "-DFULLMAG_FEM_WITH_SLEPC=OFF", "-DFULLMAG_FEM_BUILD_TESTS=OFF",
        "-DFULLMAG_FEM_CHECK_SNAPSHOT_SLOTS=ON",
        "-DFULLMAG_FEM_WITH_MKL=OFF", "-DFULLMAG_FDM_ENABLE_MKL=OFF", "-DFULLMAG_FDM_ENABLE_MPI=OFF",
        "-DFULLMAG_FEM_HYPRE_ROOT=" + (work / "hypre").as_posix(),
        "-DFULLMAG_CUDSS_ROOT=" + (work / "cudss").as_posix(),
        "-DFULLMAG_FEM_DEPENDENCY_PREFIX=" + prefix, "-DCMAKE_PREFIX_PATH=" + prefix,
        "-DFULLMAG_FDM_CUDA_ARCHITECTURES=" + ARCH, "-DFULLMAG_ENABLE_CUPTI_ACTIVITY_TRACE=OFF",
    ]


def build_fullmag(work, repo):
    env = cmake_env(work)
    build = work / "build"
    flags = fullmag_flags(work)
    if os.environ.get("FULLMAG_SOURCE_SNAPSHOT_SHA256"):
        flags.append("-DFULLMAG_FEM_SOURCE_SNAPSHOT_SHA256=" + os.environ["FULLMAG_SOURCE_SNAPSHOT_SHA256"])
    if WINDOWS:
        prefix = repo / "_deps/vcpkg/installed/x64-windows"
        pkgconf = next((prefix / "tools").rglob("pkgconf.exe"))
        env["PKG_CONFIG_PATH"] = str(prefix / "lib/pkgconfig")
        env["INCLUDE"] = str(prefix / "include") + os.pathsep + env["INCLUDE"]
        env["LIB"] = str(prefix / "lib") + os.pathsep + env["LIB"]
        # MSVC's OpenMP 2.0 front end rejects the unsigned indices used in
        # FDM loops (C3016). Keep the portable loops in this desktop profile.
        flags += ["-DPKG_CONFIG_EXECUTABLE=" + pkgconf.as_posix(), "-DCMAKE_DISABLE_FIND_PACKAGE_OpenMP=ON"]
    configure(work, repo / "native", build, flags, env)
    subprocess.run([
        "cmake", "--build", build, "--parallel", "3", "--target",
        "fullmag_fdm", "fullmag_fem", "fullmag_postprocess",
        "fdm_aligned_buffer_contract", "fem_snapshot_slot_contract", "--", "-k", "35",
    ], env=env, check=True)
    for backend, test in (("fdm", "fdm_aligned_buffer_contract"), ("fem", "fem_snapshot_slot_contract")):
        subprocess.run([
            "ctest", "--test-dir", build / "backends" / backend, "--output-on-failure",
            "--no-tests=error", "-R", f"^{test}$",
        ], env=env, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("step", choices=["toolkit", "mfem", "hypre", "backends"])
    step = parser.parse_args().step
    repo = Path(__file__).resolve().parents[2]
    if os.environ.get("GITHUB_ACTIONS") != "true" or os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
        sys.exit("This recipe requires a GitHub-hosted desktop release job")
    head = subprocess.check_output(["git", "-C", repo, "rev-parse", "HEAD"], text=True).strip()
    if head != os.environ["GITHUB_SHA"] or repo != Path(os.environ["GITHUB_WORKSPACE"]).resolve():
        sys.exit("The checkout does not match the requested release commit")
    workspace = Path(os.environ["RUNNER_TEMP"]).resolve() / "fullmag-native"
    workspace.mkdir(exist_ok=True)
    print("Release native build", head, step, workspace, "free bytes", shutil.disk_usage(workspace).free, flush=True)
    if step == "toolkit":
        install_cuda(workspace)
        install_cudss(workspace)
        prepare_mpi_sdk(workspace)
    elif step == "hypre":
        build_hypre(workspace, repo / "_deps/hypre")
    elif step == "mfem":
        build_mfem(workspace, repo / "_deps/mfem")
    else:
        build_fullmag(workspace, repo)
