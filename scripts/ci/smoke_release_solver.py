"""Exercise the FDM CPU engine from the extracted desktop archive."""
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
import uuid


def check_script_window(cli: Path, script: Path, env: dict, directory: Path) -> None:
    """Check that the desktop child serves its workspace and waits for Compute."""
    directory.mkdir()
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
    instance = str(uuid.uuid4())
    progress = directory / "progress.json"
    receipt = directory / "receipt.json"
    child_env = dict(env, FULLMAG_API_INSTANCE_ID=instance, FULLMAG_API_BIND_IP="127.0.0.1",
                     FULLMAG_LAUNCHED_BY="desktop", FULLMAG_REPO_ROOT=str(cli.parent.parent))
    process = subprocess.Popen([
        cli, "--interactive", "--wait-for-solve", "--ui", "desktop", "--launched-by", "desktop",
        "--api-port", str(port), "--expect-script-sha256", hashlib.sha256(script.read_bytes()).hexdigest(),
        "--receipt", receipt, "--output-dir", directory / "results", "--existing-output", "error", script,
    ], cwd=script.parent, env=child_env, stdin=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline:
            if process.poll() is not None:
                raise RuntimeError(f"Desktop script exited early with code {process.returncode}")
            if progress.is_file():
                state = json.loads(progress.read_text(encoding="utf-8"))
                if state["ui_ready"] and state["state"] == "waiting_for_solve" and state["api_port"] == port:
                    break
            time.sleep(0.25)
        else:
            raise RuntimeError("The desktop script never reached the ready state")
        api = f"http://127.0.0.1:{port}"
        client = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with client.open(api + "/healthz", timeout=5) as response:
            if response.headers.get("x-fullmag-api-instance") != instance:
                raise RuntimeError("Unexpected desktop script API")
        with client.open(api + "/workspace/?fullmag_api_instance=" + instance, timeout=10) as response:
            web = cli.parent.parent / ".fullmag/local/web/workspace/index.html"
            if response.read() != web.read_bytes():
                raise RuntimeError("Desktop script API did not serve the packaged workspace")
    finally:
        if process.poll() is None:
            (directory / "stop-request").touch()
            try:
                process.wait(timeout=30)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
                raise
    outcome = json.loads(receipt.read_text(encoding="utf-8"))["outcome"]
    if process.returncode != 130 or outcome["status"] != "cancelled":
        raise RuntimeError(f"Desktop script did not acknowledge Stop: {outcome}")
    with socket.socket() as check:
        check.settimeout(3)
        if check.connect_ex(("127.0.0.1", port)) == 0:
            raise RuntimeError("The cancelled script left its API running")
    print("Verified the desktop script workspace, wait for Compute, Stop and API exit")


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
        # The Tauri launcher passes --existing-output and other options before
        # the filename. This also exercises the CLI's script-mode detection.
        result = subprocess.check_output([
            cli, "--headless", "--backend", "fdm", "--device", "cpu", "--json",
            "--workspace-root", work / "history", "--receipt", receipt,
            "--expect-script-sha256", hashlib.sha256(script.read_bytes()).hexdigest(),
            "--existing-output", "error", script,
        ], cwd=work, env=env, text=True, timeout=90)
        run = json.loads(result)
        report = json.loads(receipt.read_text(encoding="utf-8"))
        selected = Path(report["interpreter"]["path"])
        if not selected.samefile(python):
            raise ValueError(f"Script used an external Python interpreter: {selected}")
        actual = report["resolved"]
        pack = root / "runtimes" / "cpu-reference"
        manifest = json.loads((pack / "manifest.json").read_text(encoding="utf-8"))
        if actual["worker"] != manifest["worker"] or not (pack / actual["worker"]).samefile(cli):
            raise ValueError(f"Receipt does not identify the packaged worker: {actual['worker']}")
        if (run["status"] != "completed" or run["total_steps"] != 4 or not math.isfinite(run["final_e_total"])
                or actual["engine_id"] != "fdm_cpu_reference" or actual["device"] != "cpu"
                or actual["backend"] != "fdm" or actual["runtime_family"] != "cpu-reference"
                or actual["mode"] != "strict" or actual["precision"] != "double"
                or actual["fallback"] is not None
                or not (script.with_suffix(".zarr") / "fullmag-run.json").is_file()):
            raise ValueError(f"Packaged FDM CPU simulation failed: {actual}")
        print(f"Verified {actual['engine_id']} with {run['total_steps']} steps and a Zarr result")
        check_script_window(cli, script, env, work / "desktop")


if __name__ == "__main__":
    smoke(Path(sys.argv[1]), Path(sys.argv[2]))
