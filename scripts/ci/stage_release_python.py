"""Stage the CPython 3.12 runtime used by the desktop release, before installing wheels."""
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


if __name__ == "__main__":
    if sys.implementation.name != "cpython" or sys.version_info[:2] != (3, 12):
        raise SystemExit("Fullmag desktop release packaging requires CPython 3.12")
    destination = Path(sys.argv[1]).resolve(strict=True)
    if sys.platform == "win32":
        stage_windows(destination)
    elif sys.platform == "linux":
        stage_linux(destination)
    else:
        raise SystemExit(f"Unsupported desktop platform: {sys.platform}")
