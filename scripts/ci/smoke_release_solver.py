"""Verify the solvers in an extracted desktop archive."""
import argparse
import ctypes
import hashlib
import json
import math
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
import uuid


def check_waiting_controls(status, solver, queue):
    # A cached "running" state here can leave Compute disabled until a later command.
    solve = [control for control in queue["runtime_controls"] if control["kind"] == "solve"]
    if (status["lifecycle"]["solver"] != "waiting_for_compute"
            or status["lifecycle"]["commandability"] != "allowed"
            or status["run"]["solver_steps"] != 0
            or solver["run_id"] != status["run"]["run_id"]
            or solver["runtime_state"] != "waiting_for_compute" or solver["is_busy"]
            or len(solve) != 1 or solve[0]["enabled"] is not True):
        raise ValueError(f"Compute blocked before launch: {status['lifecycle']}, "
                         f"solver={solver['runtime_state']}, solve={solve}")


def check_waiting_performance(performance, run_id):
    # A standalone script has no accepted attempt. Reading its diagnostics
    # must work before the first Compute, even on a fresh Windows install.
    if (performance["state"] != "unavailable" or performance["run_id"] != run_id
            or performance["points"] or performance["sample_sequence"] != 0
            or any(performance.get(key) is not None for key in ("task_id", "attempt_id", "ownership_epoch"))):
        raise ValueError(f"Unexpected desktop performance before Compute for {run_id}")


def check_waiting_fem_mesh(build, readiness):
    # The script may be waiting even while the GUI still sees a stale mesh job.
    phases = build["mesh_pipeline_status"]
    if (build["active_build"] is not None or not readiness["ready_to_run"] or readiness["blockers"]
            or not any(p["id"] == "ready" and p["status"] in {"active", "done"} for p in phases)
            or any(p["id"] != "ready" and p["status"] != "done" for p in phases)):
        raise ValueError(f"FEM Compute blocked: active_build={build['active_build']}, "
                         f"phases={phases}, blockers={readiness['blockers']}")


def check_result_close(results: Path, *, solve: bool) -> None:
    if (results / ".fullmag-active.lock").exists():
        raise RuntimeError("The closed desktop script left its output directory locked")
    if solve:
        storage = json.loads((results / "output-storage.json").read_text(encoding="utf-8"))
        if storage["state"] != "succeeded":
            raise RuntimeError(f"Unfinished desktop output storage: {storage['state']}")


def check_script_window(cli: Path, script: Path, env: dict, directory: Path, *, solve=False, fem=False) -> None:
    """Close the interactive workspace before Compute or after a completed solve."""
    directory.mkdir()
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
    instance = str(uuid.uuid4())
    progress = directory / "progress.json"
    receipt = directory / "receipt.json"
    child_env = dict(env, FULLMAG_API_INSTANCE_ID=instance, FULLMAG_API_BIND_IP="127.0.0.1",
                     FULLMAG_LAUNCHED_BY="desktop", FULLMAG_REPO_ROOT=str(cli.parent.parent))
    # Catch incorrect first publications even when the next update would repair them.
    child_env["FULLMAG_LIVE_PUBLISH_INTERVAL_MS"] = "1800"
    process = subprocess.Popen([
        cli, "--interactive", *([] if solve else ["--wait-for-solve"]), "--ui", "desktop", "--launched-by", "desktop",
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
                ready = state["state"] == "waiting_for_solve"
                if solve:
                    ready = state.get("awaiting_command_after_solve") is True
                if state["ui_ready"] and ready and state["api_port"] == port:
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
        if solve:
            certificate = directory / "results/artifacts/mesh/fdm_grid_certificate.json"
            expected_grid = json.loads(certificate.read_text(encoding="utf-8"))["certificate"]["grid_fingerprint"]
            with client.open(api + "/v2/sessions/current/status", timeout=10) as response:
                live = json.load(response)["resources"]
            if not expected_grid or live.get("domain_generation_id") != expected_grid:
                raise ValueError(f"Desktop workspace did not accept the solver grid: {live.get('domain_generation_id')}")
        else:
            def read_resource(path):
                with client.open(api + "/v2/sessions/current/" + path, timeout=10) as response:
                    return json.load(response)

            status = read_resource("status")
            check_waiting_controls(status, read_resource("simulation/solver/status"), read_resource("simulation/commands"))
            check_waiting_performance(read_resource("diagnostics/performance"), status["run"]["run_id"])
            print("Verified idle desktop performance diagnostics before Compute")
            if fem:
                # The desktop hydrates the scene before requesting readiness.
                read_resource("model/scene")
                check_waiting_fem_mesh(read_resource("meshing/builds/current"), read_resource("model/readiness"))
                print("Verified FEM mesh readiness before the first desktop Compute")
    finally:
        if process.poll() is None:
            (directory / "stop-request").touch()
            try:
                process.wait(timeout=50 if solve else 30)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
                raise
    outcome = json.loads(receipt.read_text(encoding="utf-8"))["outcome"]
    expected = (0, "completed") if solve else (130, "cancelled")
    if (process.returncode, outcome["status"]) != expected:
        raise RuntimeError(f"Desktop script did not acknowledge Stop: {outcome}")
    check_result_close(directory / "results", solve=solve)
    with socket.socket() as check:
        check.settimeout(3)
        if check.connect_ex(("127.0.0.1", port)) == 0:
            raise RuntimeError("The closed desktop script left its API running")
    print(f"Verified the desktop script workspace, {expected[1]} receipt and API exit")


ENGINES = {
    ("fdm", "cpu"): ("cpu-reference", "fdm_cpu_reference", "cpu_reference"),
    ("fdm", "gpu"): ("fdm-cuda", "fdm_cuda", "cuda_fdm"),
    ("fem", "cpu"): ("fem-cpu-native", "fem_cpu_native", "fem_cpu_native"),
    ("fem", "gpu"): ("fem-gpu", "fem_native_gpu", "fem_native_gpu"),
}


def check_execution(run, actual, backend, device, *, demag=False):
    family, engine, _ = ENGINES[backend, device]
    expected = {"backend": backend, "device": device, "precision": "double", "mode": "strict"}
    requested = run["requested_execution"]
    if (run["status"] != "completed" or run["total_steps"] != (4 if backend == "fdm" or demag else 10)
            or not math.isfinite(run["final_e_total"])
            or any(requested.get(k) != v or actual.get(k) != v for k, v in expected.items())
            or requested.get("fallback_policy") != "forbidden"
            or actual["engine_id"] != engine or actual["runtime_family"] != family
            or actual["fallback"] is not None):
        raise ValueError(f"Incorrect {backend} {device} execution: requested={requested}, resolved={actual}")


def check_demag_samples(run, rows):
    # The desktop CSV includes the initial state before the accepted iterations.
    if [int(row["step"]) for row in rows] != list(range(run["total_steps"] + 1)):
        raise ValueError("Expected the initial state followed by each accepted FEM step")
    initial = rows[0]
    if (float(initial["time"]) != 0 or float(initial["solver_dt"]) != 0
            or not 0 <= float(initial["max_torque_T"]) < math.inf
            or not math.isfinite(float(initial["E_total"]))
            or float(rows[1]["E_total"]) > float(initial["E_total"]) + 1e-24
            or not 0 < float(initial["E_demag"]) < math.inf
            or not 0 < run["final_e_demag"] < math.inf):
        raise ValueError("Invalid initial state or demagnetization energy in the FEM relaxation sample")


def check_worker_exit(process, receipt: Path):
    if process.returncode:
        # MPICH aborts on stderr but UCX writes the underlying cause to stdout.
        for line in process.stdout.splitlines():
            if re.match(r"^\[.+\]\s+\S+:\d+\s+UCX\s+ERROR\b", line):
                print(line, file=sys.stderr, flush=True)
    process.check_returncode()
    report = json.loads(receipt.read_text(encoding="utf-8"))
    outcome = report["outcome"]
    if outcome["status"] != "completed" or outcome["exit_code"] != 0:
        raise RuntimeError(f"Incorrect worker receipt: {outcome}")
    # Some hypre teardown failures only print a diagnostic, even with exit code zero.
    for stream in (process.stdout, process.stderr):
        for line in stream.splitlines():
            if line.lower().startswith("cuda error") or "driver shutting down" in line.lower():
                raise RuntimeError(f"CUDA failure from the solver process: {line}")
    return report


def run_case(root, examples, work, env, backend, device, *, demag=False):
    family, engine, provenance = ENGINES[backend, device]
    name = "fdm_cpu_relax_smoke.py" if backend == "fdm" else "fem_zhang_li_skew_tetra_runtime.py"
    if demag:
        name = "fem_relax_gpu_smoke.py"
        algorithm = "projected_gradient_bb"
        env = dict(env, FULLMAG_RELAX_DEVICE=device, FULLMAG_RELAX_ALGORITHM=algorithm,
                   FULLMAG_RELAX_MAX_STEPS="4", FULLMAG_RELAX_ENABLE_DEMAG="1")
        if device == "gpu":
            env["FULLMAG_FEM_REQUIRE_GPU"] = "1"
    work.mkdir()
    script = work / name
    files = [name]
    if backend == "fem" and not demag:
        files.append("assets/zhang_li_skew_tetra_r0.mesh.json")
        env = dict(env, FULLMAG_ZHANG_LI_DEVICE=device)
    for filename in files:
        bundled = root / "examples" / filename
        if bundled.read_bytes() != (examples / filename).read_bytes():
            raise ValueError(f"Packaged example differs from its release source: {filename}")
        (work / filename).parent.mkdir(exist_ok=True)
        shutil.copyfile(bundled, work / filename)
    windows = os.name == "nt"
    cli = root / "bin" / ("fullmag.exe" if windows else "fullmag")
    receipt = work / "receipt.json"
    # The desktop launcher puts its options before the filename.
    process = subprocess.run([
        cli, "--headless", "--backend", backend, "--device", device, "--json",
        "--workspace-root", work / "history", "--receipt", receipt,
        "--expect-script-sha256", hashlib.sha256(script.read_bytes()).hexdigest(),
        "--existing-output", "error", script,
    ], cwd=work, env=env, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=180)
    (work / "summary.json").write_text(process.stdout, encoding="utf-8")
    (work / "stderr.log").write_text(process.stderr, encoding="utf-8")
    print(process.stderr, file=sys.stderr, end="", flush=True)
    report = check_worker_exit(process, receipt)
    run = json.loads(process.stdout)
    selected = Path(report["interpreter"]["path"])
    python = root / ("python/python.exe" if windows else ".fullmag/local/python/bin/python")
    if not selected.samefile(python):
        raise ValueError(f"Script used an external Python interpreter: {selected}")
    actual = report["resolved"]
    pack = root / "runtimes" / family
    manifest = json.loads((pack / "manifest.json").read_text(encoding="utf-8"))
    if actual["worker"] != manifest["worker"] or not (pack / actual["worker"]).samefile(cli):
        raise ValueError(f"Receipt does not identify the packaged worker: {actual['worker']}")
    check_execution(run, actual, backend, device, demag=demag)
    zarr = script.with_suffix(".zarr")
    if not (zarr / "fullmag-run.json").is_file() or not (zarr / "artifacts").samefile(run["artifact_dir"]):
        raise ValueError(f"Missing desktop Zarr artifacts for {engine}")
    final = json.loads((zarr / "artifacts/m_final.json").read_text(encoding="utf-8"))
    recorded = final["provenance"]
    if (recorded["execution_engine"] != provenance or recorded["lossy_fallback_used"] is not False
            or recorded["precision"] != "double"):
        raise ValueError(f"Incorrect saved field provenance for {engine}")
    if backend == "fem":
        sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    if demag:
        import validate_fem_relaxation_runtime_log as relax
        artifacts = zarr / "artifacts"
        relax.validate_summary(run, algorithm, 4)
        relax.validate_metadata(relax.load_metadata(artifacts), algorithm, device, 4, demag_enabled=True)
        rows = relax.load_scalar_rows(artifacts)
        check_demag_samples(run, rows)
        relax.validate_scalars(rows[1:], run, algorithm, 4, relax.MIN_RELATIVE_ENERGY_DECREASE,
                               relax.MAX_FINAL_TORQUE_GROWTH_FACTOR)
        print(f"Verified FEM {device} demagnetization with {algorithm}", flush=True)
    elif backend == "fem":
        # Reuse the independent checks for the pinned mesh, material and integrator.
        import validate_fem_zhang_li_skew_tetra_runtime as validate
        validate.check_run(engine, run)
        validate.check_runtime_provenance(engine, run, engine, work / files[1], device)
    print(f"Verified {engine} with {run['total_steps']} steps and a Zarr result", flush=True)
    return run


class FemAvailability(ctypes.Structure):
    """Prefix of fullmag_fem_availability_info with storage for the unused tail."""
    _fields_ = [(name, ctypes.c_int) for name in (
        "available", "built_with_mfem_stack", "built_with_cuda_runtime", "built_with_ceed",
        "native_fem_cpu_available", "native_fem_gpu_available", "native_fem_gpu_full_demag_available",
        "mfem_cuda_available", "hypre_gpu_available",
    )] + [("_reserved", ctypes.c_uint64 * 128)]


def check_fem_build(info: FemAvailability, *, mpi: bool, gpu: bool) -> None:
    if not (info.built_with_mfem_stack and info.built_with_cuda_runtime and info.mfem_cuda_available):
        raise ValueError("The packaged FEM build lacks CUDA-enabled MFEM")
    if bool(info.hypre_gpu_available) != mpi:
        raise ValueError(f"GPU hypre does not match the MPI setting ({mpi})")
    if gpu and mpi and not info.native_fem_gpu_full_demag_available:
        raise ValueError("FEM GPU demag unavailable on this device")


def check_mpich_singleton(root: Path, python: Path, work: Path, env: dict) -> None:
    # Broken inter-process transports must not prevent a single-rank desktop solve.
    # Exercise the actual packaged UCX loader in a separate MPI lifetime. The
    # subsequent solver tests keep the caller's original MPI settings.
    probe_env = {key: value for key, value in env.items() if not key.startswith("UCX_")}
    probe_env.update(HOME=str(work), MPIR_CVAR_CH4_NETMOD="ucx", UCX_WARN_UNUSED_ENV_VARS="n",
                     UCX_POSIX_BW="0MBs", UCX_SYSV_BW="0MBs")
    probe = """
import ctypes, sys
mpi = ctypes.CDLL(sys.argv[1])
provided = ctypes.c_int()
if mpi.MPI_Init_thread(None, None, 1, ctypes.byref(provided)) != 0:
    raise RuntimeError("MPICH initialization failed")
if mpi.MPI_Finalize() != 0 or provided.value < 1:
    raise RuntimeError("Expected a clean shutdown with MPI_THREAD_FUNNELED support")
"""
    subprocess.run([python, "-B", "-I", "-c", probe, root / "lib/libmpi.so.12"],
                   check=True, cwd=work, env=probe_env, timeout=30)
    print("Verified single-process MPICH without inter-process transports", flush=True)


def check_native_fem(root: Path, gpu: bool) -> bool:
    """Check built features and report whether this package includes MPI."""
    windows = os.name == "nt"
    mpi = (root / ("prerequisites/MSMpiSetup.exe" if windows else "lib/libmpi.so.12")).is_file()
    if "DESKTOP_MPI" in os.environ and mpi != (os.environ["DESKTOP_MPI"] == "1"):
        raise ValueError("Packaged MPI runtime does not match the requested release")
    path = root / ("bin/fullmag_fem.dll" if windows else "lib/libfullmag_fem.so.0")
    native = ctypes.CDLL(str(path))
    query = native.fullmag_fem_get_availability_info
    query.argtypes = [ctypes.POINTER(FemAvailability)]
    query.restype = ctypes.c_int
    info = FemAvailability()
    if query(ctypes.byref(info)) != 0:
        raise ValueError("The native FEM availability query failed")
    check_fem_build(info, mpi=mpi, gpu=gpu)
    if mpi:
        print("Verified CUDA-enabled MFEM and GPU hypre in the MPI build", flush=True)
    else:
        # Serial MFEM must reject an MPI-only solve before touching a GPU.
        probe = native.fullmag_fem_gpu_mechanics_probe_v1
        probe.argtypes = [ctypes.c_char_p, ctypes.POINTER(ctypes.c_char), ctypes.c_uint64]
        probe.restype = ctypes.c_int
        message = ctypes.create_string_buffer(1024)
        code = probe(b"ceed_pa_and_hypre_dual_path", message, len(message))
        if code == 0 or b"requires MPI-enabled MFEM" not in message.value:
            raise ValueError(f"Unexpected serial FEM capability response: {code} {message.value!r}")
    check_fem_shutdown(native)
    return mpi


def check_fem_shutdown(native) -> None:
    # Only availability was probed here. The solvers run in child processes.
    # An unowned device and a repeated terminal call must both be safe.
    finalize = native.fullmag_fem_process_runtime_finalize_v1
    finalize.argtypes = []
    finalize.restype = ctypes.c_int
    for _ in range(2):
        status = finalize()
        if status != 0:
            raise RuntimeError(f"Native FEM shutdown failed with status {status}")


def smoke(root: Path, examples: Path, work: Path, native: bool, gpu: bool) -> None:
    root = root.resolve(strict=True)
    work = work.resolve(strict=True)
    windows = os.name == "nt"
    cli = root / "bin" / ("fullmag.exe" if windows else "fullmag")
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
    if native:
        imports += """
import gmsh, manifold3d, meshio, scipy, trimesh
assert all(Path(m.__file__).resolve().is_relative_to(base) for m in (gmsh, manifold3d, meshio, scipy, trimesh))
assert Path(gmsh.lib._name).resolve(strict=True).is_relative_to(base)
gmsh.initialize(readConfigFiles=False)
try:
    gmsh.option.setNumber("General.Terminal", 0)
    gmsh.model.add("desktop")
    gmsh.model.occ.addBox(0, 0, 0, 1, 1, 1)
    gmsh.model.occ.synchronize()
    gmsh.model.mesh.generate(3)
    assert len(gmsh.model.mesh.getElementsByType(4)[0]) > 0
    print("Verified 3D meshing in the packaged Python runtime")
finally:
    gmsh.finalize()
"""
    subprocess.run([python, "-B", "-I", "-c", imports, root], check=True, cwd=work, timeout=60,
                   env=dict(env, PATH="", PYTHONPATH="invalid-path", PYTHONHOME="invalid-home"))
    doctor = subprocess.check_output([cli, "runtime", "doctor"], cwd=work, env=env, text=True, timeout=45)
    print(doctor, flush=True)
    (work / "doctor.txt").write_text(doctor, encoding="utf-8")
    mpi = native and check_native_fem(root, gpu)
    if mpi and not windows:
        check_mpich_singleton(root, python, work, env)
    for backend in ("fdm", "fem") if native else ("fdm",):
        for device in ("cpu", "gpu") if gpu else ("cpu",):
            family = ENGINES[backend, device][0]
            if f"OK {family} {backend}/{device}/double (strict)" not in doctor.splitlines():
                raise ValueError(f"Missing engine {family} in runtime doctor")
            run_case(root, examples, work / f"{backend}-{device}", env, backend, device)
            if mpi and backend == "fem":
                run_case(root, examples, work / f"demag-{device}", env, backend, device, demag=True)
    if gpu:
        import validate_fem_zhang_li_skew_tetra_runtime as validate
        results = [json.loads((work / f"fem-{device}/summary.json").read_text(encoding="utf-8"))
                   for device in ("cpu", "gpu")]
        if not validate.close(*(validate.flat_m(result) for result in results)):
            raise ValueError("Packaged FEM CPU/GPU final magnetizations differ")
        print("FEM CPU and CUDA final magnetizations agree within the fixture tolerance")
    script = work / "fdm-cpu/fdm_cpu_relax_smoke.py"
    check_script_window(cli, script, env, work / "desktop")
    check_script_window(cli, script, env, work / "desktop-solved", solve=True)
    if native:
        # Exercise Gmsh and ProblemIR export on both native profiles. Only
        # the MPI archive includes the demag example for users.
        fem_script = work / "demag-cpu/fem_relax_gpu_smoke.py"
        if not mpi:
            fem_script = work / "fem_relax_gpu_smoke.py"
            shutil.copyfile(examples / fem_script.name, fem_script)
        fem_env = dict(env, FULLMAG_RELAX_DEVICE="cpu", FULLMAG_RELAX_MAX_STEPS="4",
                       FULLMAG_RELAX_ALGORITHM="projected_gradient_bb", FULLMAG_RELAX_ENABLE_DEMAG="1" if mpi else "0")
        check_script_window(cli, fem_script, fem_env, work / "desktop-fem", fem=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("example", type=Path)
    parser.add_argument("--gpu", action="store_true", help="Require actual FDM and FEM CUDA execution")
    parser.add_argument("--native", action="store_true", help="Require native FEM CPU execution")
    parser.add_argument("--evidence", type=Path, help="Keep results in this new directory")
    args = parser.parse_args()
    native = args.native or args.gpu or os.environ.get("DESKTOP_PROFILE") == "native"
    if args.evidence:
        args.evidence.mkdir()
        smoke(args.root, args.example.resolve().parent, args.evidence, native, args.gpu)
    else:
        with tempfile.TemporaryDirectory(prefix="fm-solve-") as directory:
            smoke(args.root, args.example.resolve().parent, Path(directory), native, args.gpu)
