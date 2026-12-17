"""Stage the private CPython 3.12 runtime and locked desktop wheels."""
import hashlib
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
import sysconfig
import tempfile
import urllib.request
import zipfile


# ADR 0047 requires the CPython 3.12 x64 embeddable distribution.
EMBED_URL = "https://www.python.org/ftp/python/3.12.10/python-3.12.10-embed-amd64.zip"
EMBED_SHA256 = "4acbed6dd1c744b0376e3b1cf57ce906f9dc9e95e68824584c8099a63025a3c3"


def stage_windows(root: Path) -> None:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "windows"))
    from stage_python_runtime import inspect_runtime, stage_runtime, verify_runtime

    with urllib.request.urlopen(EMBED_URL, timeout=90) as response:
        payload = response.read(16 * 1024**2)
    if hashlib.sha256(payload).hexdigest() != EMBED_SHA256:
        raise ValueError("Invalid SHA-256 for the Windows CPython embeddable archive")
    with tempfile.TemporaryDirectory() as directory:
        source = Path(directory).resolve()
        with zipfile.ZipFile(io.BytesIO(payload)) as archive:
            archive.extractall(source)
        staged = stage_runtime(inspect_runtime(source), root)
        verify_runtime(staged, root)


def stage_linux(root: Path) -> None:
    # Reuse setup-python's interpreter without copying any runner site packages.
    home = root / ".fullmag/local/python"
    executable = home / "bin/python"
    executable.parent.mkdir(parents=True)
    shutil.copy2(sys.executable, executable)
    stdlib = home / "lib/python3.12"
    shutil.copytree(
        sysconfig.get_path("stdlib"), stdlib,
        ignore=shutil.ignore_patterns("site-packages", "__pycache__", "test", "tests", "ensurepip"),
    )
    library = Path(sys.base_prefix) / "lib" / sysconfig.get_config_var("INSTSONAME")
    shutil.copy2(library, home / "lib")
    subprocess.run(["patchelf", "--set-rpath", "$ORIGIN/../lib", executable], check=True)
    # The interpreter probe runs before the CLI constructs the helper's PYTHONPATH.
    site = stdlib / "site-packages"
    site.mkdir()
    relative = os.path.relpath(root / "python/site-packages", site)
    (site / "fullmag.pth").write_text(relative + "\n", encoding="utf-8")
    if not (stdlib / "LICENSE.txt").is_file():
        raise ValueError("CPython license is missing from the release")


def install_packages(root: Path, wheel: Path, *, native: bool = False) -> None:
    lock = Path(__file__).resolve().parents[2] / "apps/desktop/requirements-cp312.txt"
    pins = lock.read_text(encoding="utf-8")
    project = wheel.as_uri()
    if native:
        pins += "\n" + lock.with_name("requirements-meshing-cp312.txt").read_text(encoding="utf-8")
        project = "fullmag[meshing] @ " + project
    # The first-party wheel is built from this commit. Resolve its declared
    # dependencies and their pins together, so a new dependency fails closed.
    with tempfile.TemporaryDirectory() as directory:
        requirements = Path(directory) / "requirements.txt"
        digest = hashlib.sha256(wheel.read_bytes()).hexdigest()
        requirements.write_text(
            pins + f"\n{project} --hash=sha256:{digest}\n",
            encoding="utf-8",
        )
        site = root / "python/site-packages"
        # --target loses wheel data installed under lib/ when pip relocates
        # site-packages. Gmsh ships its shared library there on both platforms.
        prefix = Path(directory).resolve() / "installed"
        destination = ["--prefix", str(prefix), "--ignore-installed"] if native else ["--target", str(site)]
        subprocess.run([
            sys.executable, "-m", "pip", "install", "--disable-pip-version-check",
            "--require-hashes", "--only-binary=:all:", "--no-compile",
            *destination, "-r", str(requirements),
        ], check=True)
        if native:
            paths = sysconfig.get_paths(vars={"base": str(prefix), "platbase": str(prefix)})
            for source in {Path(paths["purelib"]), Path(paths["platlib"])}:
                source.relative_to(prefix)
                if source.is_dir():
                    shutil.copytree(source, site, dirs_exist_ok=True)
            library = "gmsh-4.15.dll" if sys.platform == "win32" else "libgmsh.so.4.15"
            (root / "python/lib").mkdir(exist_ok=True)
            shutil.copyfile(prefix / "lib" / library, root / "python/lib" / library)
            (root / "licenses").mkdir(exist_ok=True)
            shutil.copyfile(prefix / "share/doc/gmsh/LICENSE.txt", root / "licenses/Gmsh.txt")
    shutil.copyfile(wheel, root / "python" / wheel.name)


if __name__ == "__main__":
    if sys.implementation.name != "cpython" or sys.version_info[:2] != (3, 12):
        raise SystemExit("Fullmag desktop release packaging requires CPython 3.12")
    destination = Path(sys.argv[1]).resolve(strict=True)
    wheels = list((Path(__file__).resolve().parents[2] / "packages/fullmag-py/dist").glob("fullmag-*.whl"))
    if len(wheels) != 1:
        raise SystemExit(f"Expected one locally built Fullmag wheel, found {len(wheels)}")
    if sys.platform == "win32":
        stage_windows(destination)
    elif sys.platform == "linux":
        stage_linux(destination)
    else:
        raise SystemExit(f"Unsupported desktop platform: {sys.platform}")
    install_packages(destination, wheels[0], native=os.environ.get("DESKTOP_PROFILE") == "native")
