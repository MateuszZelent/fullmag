"""Exercise the FDM CPU engine from the extracted desktop archive."""
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def smoke(root: Path, example: Path) -> None:
    root = root.resolve(strict=True)
    bundled = root / "examples" / example.name
    if bundled.read_bytes() != example.read_bytes():
        raise ValueError("The packaged example differs from the release source")
    windows = os.name == "nt"
    cli = root / "bin" / ("fullmag.exe" if windows else "fullmag")
    with tempfile.TemporaryDirectory(prefix="fm-cpu-") as directory:
        work = Path(directory).resolve()
        script = work / example.name
        shutil.copyfile(bundled, script)
        receipt = work / "receipt.json"
        env = {k: v for k, v in os.environ.items() if not k.upper().startswith(("FULLMAG_", "PYTHON"))}
        env.pop("LD_LIBRARY_PATH", None)
        env.update(FULLMAG_STATE_ROOT=str(work / "state"), FULLMAG_WORKSPACE_STATE_DIR=str(work / "workspace"),
                   FULLMAG_STATE_DIR=str(work / "data"), PYTHONNOUSERSITE="1", PYTHONDONTWRITEBYTECODE="1")
        python = root / ("python/python.exe" if windows else ".fullmag/local/python/bin/python")
        # A working runner installation must not mask missing libraries in an archive.
        imports = (
            "from pathlib import Path; import sys, fullmag, h5py, numpy, zarr; "
            "base = Path(sys.argv[1]).resolve(); "
            "assert all(Path(m.__file__).resolve().is_relative_to(base) for m in (fullmag, h5py, numpy, zarr)); "
            "print(sys.executable, sys.version)"
        )
        subprocess.run([python, "-B", "-I", "-c", imports, root], check=True, cwd=work, timeout=60,
                       env=dict(env, PATH="", PYTHONPATH="invalid-path", PYTHONHOME="invalid-home"))
        doctor = subprocess.check_output([cli, "runtime", "doctor"], cwd=work, env=env, text=True, timeout=30)
        if "OK cpu-reference fdm/cpu/double (strict)" not in doctor.splitlines():
            raise ValueError(f"FDM CPU is missing from the desktop runtime registry:\n{doctor}")
        result = subprocess.check_output([
            cli, script, "--headless", "--backend", "fdm", "--device", "cpu", "--json",
            "--workspace-root", work / "history", "--receipt", receipt,
            "--expect-script-sha256", hashlib.sha256(script.read_bytes()).hexdigest(),
        ], cwd=work, env=env, text=True, timeout=90)
        run = json.loads(result)
        report = json.loads(receipt.read_text(encoding="utf-8"))
        selected = Path(report["interpreter"]["path"])
        if not selected.samefile(python):
            raise ValueError(f"Script used an external Python interpreter: {selected}")
        actual = report["resolved"]
        if (run["status"] != "completed" or run["total_steps"] != 4 or not math.isfinite(run["final_e_total"])
                or actual["engine_id"] != "fdm_cpu_reference" or actual["device"] != "cpu"
                or actual["backend"] != "fdm" or actual["runtime_family"] != "cpu-reference"
                or actual["mode"] != "strict" or actual["precision"] != "double"
                or actual["fallback"] is not None
                or not (script.with_suffix(".zarr") / "fullmag-run.json").is_file()):
            raise ValueError(f"Packaged FDM CPU simulation failed: {actual}")
        print(f"Verified {actual['engine_id']} with {run['total_steps']} steps and a Zarr result")


if __name__ == "__main__":
    smoke(Path(sys.argv[1]), Path(sys.argv[2]))
