"""Run a captured Fullmag study through the authenticated MicroLab CPU MPI gateway.

The caller supplies a frozen SceneDocument and pinned input files. This module
never executes source code or writes Remote Engine policy. Checkpoints survive
interruption so a caller can inspect the original request identities.
"""
from __future__ import annotations

from contextlib import ExitStack, contextmanager
from dataclasses import replace
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import re
import sys
from urllib.parse import urlsplit
from uuid import UUID

import numpy as np

from fullmag.client._transport import HttpTransport, is_loopback_host, normalize_base_url
from fullmag.runtime.scene_document_ir import _capture_scene_document
from .microlab_cpu_mpi import _canonical, _MODES
from .microlab_mpi_solve import _lower
from .remote_engine import MicroLabRemoteEngine, StageRoutingPolicy

class BridgeRejected(Exception):
    """A fresh attempt failed before any mutating MicroLab operation."""

    def __init__(self, reason):
        if reason not in ("model_preflight_failed", "policy_preflight_failed", "environment_preflight_failed"):
            raise ValueError("Invalid bridge rejection category.")
        self.reason = reason


class BridgeEnvironmentError(RuntimeError):
    """The authenticated local execution environment is unavailable."""


class BridgeCancelled(Exception):
    """Cancellation observed before submission or after confirmed release."""


class ReleasedFailure(Exception):
    """MicroLab returned a terminal failed solve and released the reservation."""


SCHEMA = "fullmag.microlab.study_bridge.v1"
MAX_INPUT_BYTES = 512 * 1024 * 1024


def _private_directory(path: Path) -> Path:
    if (not path.is_absolute() or path.is_symlink() or not path.is_dir()
            or path.resolve() != path or (os.name == "posix" and
            (path.stat().st_uid != os.getuid() or path.stat().st_mode & 0o077))):
        raise ValueError("A private, absolute directory owned by the current user is required.")
    return path


def verify_inputs(directory, hashes):
    root = _private_directory(Path(directory))
    if not isinstance(hashes, dict) or len(hashes) > 1024:
        raise ValueError("Invalid input manifest.")
    if {p.name for p in root.iterdir()} != set(hashes):
        raise ValueError("Input directory differs from the frozen manifest.")
    total = 0
    for name, digest in hashes.items():
        if (not isinstance(name, str) or Path(name).name != name or name in (".", "..")
                or not re.fullmatch(r"[a-f0-9]{64}", digest or "")):
            raise ValueError("Invalid input file identity.")
        path = root / name
        if path.is_symlink() or not path.is_file() or path.resolve() != path:
            raise ValueError("Input files must be regular files.")
        st = path.stat()
        if os.name == "posix" and (st.st_uid != os.getuid() or st.st_mode & 0o077):
            raise ValueError("Input files must be private.")
        total += st.st_size
        if total > MAX_INPUT_BYTES:
            raise ValueError("Frozen inputs exceed the bridge limit.")
        actual = hashlib.sha256()
        with path.open("rb") as stream:
            for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                actual.update(chunk)
        if actual.hexdigest() != digest:
            raise ValueError("Frozen input digest mismatch.")
    return root


def _check_mesh_references(scene, root, hashes):
    def check(value):
        if value is None or value == "":
            return
        if not isinstance(value, str) or Path(value).name != value or value not in hashes:
            raise ValueError("Mesh sources must be pinned input basenames.")
        if not (root / value).is_file():
            raise ValueError("Missing pinned mesh.")
    study = scene.get("study") or {}
    for key in ("fem_domain_mesh", "shared_domain_mesh_source", "shared_domain_mesh", "mesh_defaults"):
        item = study.get(key)
        if isinstance(item, dict):
            for field in ("source", "domain_mesh_source"):
                check(item.get(field))
    for obj in scene.get("objects") or []:
        for key in ("object_mesh", "mesh_override"):
            item = obj.get(key)
            if isinstance(item, dict):
                check(item.get("source"))
        geometry = obj.get("geometry") or {}
        params = geometry.get("geometry_params") or {}
        if isinstance(params, dict):
            check(params.get("source"))


@contextmanager
def prepare(scene, engine, source_root):
    """Materialize one supported authored Run without executing Python source."""
    if engine not in ("fem", "fdm") or not isinstance(scene, dict):
        raise ValueError("Select FEM or FDM and a SceneDocument.")
    study = scene.get("study")
    if (not isinstance(study, dict) or study.get("requested_backend", "auto") not in ("auto", engine)
            or study.get("requested_device", "auto") not in ("auto", "cpu")
            or study.get("requested_precision", "double") != "double"
            or study.get("requested_mode", "strict") != "strict"):
        raise ValueError("The scene requests an incompatible CPU execution lane.")
    with _capture_scene_document(scene, requested_backend=engine, requested_device="cpu",
                                 requested_precision="double", requested_mode="strict",
                                 source_root=source_root, include_authored_stages=True,
                                 include_legacy_relax_stages=True) as captured:
        stages = captured.loaded.stages
        if len(stages) != 1:
            raise ValueError("Each frozen CPU MPI segment must contain exactly one Run stage.")
        stage = stages[0]
        if (stage.entrypoint_kind != "flat_run" or stage.action is not None
                or stage.output_every_seconds is not None or stage.table_autosave is not None
                or stage.autosave is not None or stage.magnetization_assignments):
            raise ValueError("CPU MPI requires one Run without additional stage actions or outputs.")
        problem = stage.problem
        metadata = dict(problem.runtime_metadata)
        pipeline = metadata.get("study_pipeline")
        if pipeline is not None:
            nodes = pipeline.get("nodes") if isinstance(pipeline, dict) else None
            if (not isinstance(nodes, list) or len(nodes) != 1 or nodes[0].get("enabled") is not True
                    or nodes[0].get("node_kind") != "primitive" or nodes[0].get("stage_kind") != "run"
                    or nodes[0].get("id") != stage.stage_id):
                raise ValueError("CPU MPI requires a single enabled Run study stage.")
        # These fields describe authoring and UI scheduling, already checked above.
        metadata.pop("study_pipeline", None)
        metadata.pop("wait_for_solve", None)
        problem = replace(problem, runtime_metadata=metadata)
        study = problem.to_ir(requested_backend=engine, include_geometry_assets=False)["study"]
        dynamics = study["dynamics"]
        if dynamics.get("integrator") == "rk45":
            dt = (dynamics.get("adaptive_timestep") or {}).get("dt_initial")
        else:
            dt = dynamics.get("fixed_timestep")
        duration = stage.default_until_seconds
        if (type(dt) not in (int, float) or not math.isfinite(dt) or dt <= 0
                or type(duration) not in (int, float) or not math.isfinite(duration) or duration <= 0):
            raise ValueError("Run must declare a finite positive duration and sample interval.")
        steps = round(duration / dt)
        if not 1 <= steps <= 100000 or not math.isclose(steps * dt, duration, rel_tol=1e-12):
            raise ValueError("Run duration must be an integer number of MPI sample intervals.")
        model = _lower(problem, engine, steps, force_spatial=True)
        yield problem, steps, model


def read_only_client(policy, local_api_url, session_handle, workspace_project_id=None):
    """Attach to the exact authenticated policy snapshot without changing it."""
    if not isinstance(policy, dict) or not isinstance(session_handle, str) or not session_handle.strip():
        raise ValueError("An existing authenticated MicroLab policy and session are required.")
    if not isinstance(local_api_url, str) or not local_api_url:
        raise ValueError("An explicit loopback Fullmag API is required.")
    base = normalize_base_url(local_api_url)
    parsed = urlsplit(base)
    if not is_loopback_host(parsed.hostname) or parsed.username is not None or parsed.password is not None:
        raise ValueError("MicroLab requires a loopback Fullmag API.")
    defaults = policy.get("pcss_defaults")
    if not isinstance(defaults, dict) or defaults.get("requested_device") != "cpu":
        raise ValueError("A CPU MPI policy is required.")
    mpi = defaults.get("cpu_mpi")
    if not isinstance(mpi, dict):
        raise ValueError("A CPU MPI allocation is required.")
    routing = StageRoutingPolicy.from_dict(policy)
    if routing.stage_overrides:
        raise ValueError("CPU MPI requires an unambiguous Run route.")
    target = routing.resolve("run")
    mode = mpi.get("mode") or target
    if (mode not in _MODES or target not in (
            ("pcss_per_compute", "pcss_reserved") if mode == "pcss_reserved" else ("pcss_per_compute",))):
        raise ValueError("CPU MPI route and mode disagree.")
    scope = policy.get("stage_override_session_id")
    if workspace_project_id is not None:
        if (not isinstance(workspace_project_id, str) or not workspace_project_id.strip()
                or len(workspace_project_id.encode("utf-8")) > 128
                or any(ord(c) < 32 or ord(c) == 127 for c in workspace_project_id)
                or scope != workspace_project_id):
            raise ValueError("The workspace policy scope does not match.")
    elif scope is not None:
        raise ValueError("The workspace policy scope is required.")
    client = MicroLabRemoteEngine(routing=routing, device="cpu", partition=defaults.get("partition"),
        workspace_project_id=workspace_project_id,
        project_id=defaults.get("project_id"), num_cpus=defaults["num_cpus"],
        memory_gb=defaults["memory_gb"], cpu_mpi=mpi,
        reserved_duration=defaults["reserved_duration_minutes"],
        idle_auto_release_minutes=defaults["idle_auto_release_minutes"],
        pool_max_workers=defaults["pool_max_workers"],
        per_compute_time_limit=defaults["per_compute_time_limit"],
        failure_policy=defaults["failure_policy"],
        share_reservation_across_projects=defaults["share_reservation_across_projects"],
        non_blocking_per_compute=defaults["non_blocking_per_compute"],
        local_api_url=base, session_handle=session_handle)
    client.cpu_mpi_allocation()
    client._transport = HttpTransport(base_url=base, token=os.environ.get("FULLMAG_API_AUTH_TOKEN") or None,
                                      timeout=30, retry_budget_s=5)
    client._resolved_handle = session_handle.strip()
    client._scoped_mpi_bridge = workspace_project_id is not None
    try:
        state = client.state()
        auth = state.get("auth_preflight") or {}
        if auth.get("signed_in") is not True or not auth.get("username"):
            raise BridgeEnvironmentError("MicroLab sign-in is required.")
        from .remote_engine_mpi import _state_policy
        if _canonical(_state_policy(client, state)) != _canonical(policy):
            raise ValueError("The authenticated MicroLab policy changed.")
        client._synced_policy = policy
        return client, mode
    except BaseException:
        client.__exit__(None, None, None)
        raise


def _continue_model(problem, model, envelope):
    """Load only the previous verified stage snapshot, never a scene-supplied path."""
    from .microlab_mpi_handoff import apply_handoff
    from .microlab_mpi_spatial import SpatialModel

    link = envelope["handoff"]
    if (not isinstance(link, dict) or set(link) != {"stage_id", "stage_index", "scene_sha256", "files"}
            or type(link["stage_index"]) is not int or link["stage_index"] < 0
            or not re.fullmatch(r"[a-zA-Z0-9._-]{1,128}", link["stage_id"])
            or not re.fullmatch(r"[a-f0-9]{64}", link["scene_sha256"])
            or set(link["files"]) != {"mpi.json", "model.bin", "m_final.json"}):
        raise ValueError("Invalid MPI continuation identity.")
    folder = verify_inputs(Path(envelope["output_directory"]) / "handoff", link["files"])

    def read(name):
        data = (folder / name).read_bytes()
        if hashlib.sha256(data).hexdigest() != link["files"][name]:
            raise ValueError("MPI handoff changed during preparation.")
        return data

    receipt = json.loads(read("mpi.json"))
    if (receipt["schema"] != SCHEMA or receipt["run_id"] != envelope["run_id"]
            or receipt["scene_sha256"] != link["scene_sha256"]
            or receipt["engine"] != envelope["engine"]
            or receipt["model"]["payload_sha256"] != link["files"]["model.bin"]):
        raise ValueError("MPI continuation belongs to another study.")
    previous = SpatialModel(receipt["model"], read("model.bin"))
    if dict(previous) != receipt["model"]:
        raise ValueError("MPI continuation model changed.")
    previous.grid_origin_m = receipt.get("grid_origin_m")
    model.grid_origin_m = _grid_origin(problem, model)
    field = json.loads(read("m_final.json"))
    if (field["provenance"]["scene_sha256"] != link["scene_sha256"]
            or field["provenance"]["execution"]["solve_id"] != receipt["solve_id"]
            or field["step"] != receipt["steps"]
            or field["time"] != receipt["summary"]["time_s"]):
        raise ValueError("MPI continuation must use the preceding final sample.")
    return apply_handoff(model, previous, field)


@contextmanager
def _prepare_client(scene, envelope, inputs, fresh):
    # Only failures before entering the caller can be known to precede submission.
    with ExitStack() as stack:
        try:
            problem, steps, model = stack.enter_context(prepare(scene, envelope["engine"], inputs))
            if envelope.get("handoff") is not None:
                model = _continue_model(problem, model, envelope)
        except Exception as error:
            if fresh:
                reason = "environment_preflight_failed" if isinstance(error, (ImportError, OSError)) else "model_preflight_failed"
                raise BridgeRejected(reason) from None
            raise
        try:
            client, mode = read_only_client(envelope["policy"], envelope["local_api_url"],
                envelope["session_handle"], envelope.get("workspace_project_id"))
        except Exception as error:
            if fresh:
                reason = ("policy_preflight_failed" if isinstance(error, (ValueError, KeyError, TypeError))
                          else "environment_preflight_failed")
                raise BridgeRejected(reason) from None
            raise
        yield problem, steps, model, client, mode


def _write(path, data):
    # A resumed publication may reuse an identical completed file, never replace it.
    if path.exists():
        if path.is_symlink() or not path.is_file() or path.read_bytes() != data:
            raise ValueError("A different publication already occupies the output path.")
    else:
        fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, "wb") as stream:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
    return dict(size=len(data), sha256=hashlib.sha256(data).hexdigest())


def _csv(array, columns):
    import io
    buf = io.StringIO()
    np.savetxt(buf, array, delimiter=",", header=columns, comments="", fmt="%.17g")
    return buf.getvalue().encode("ascii")


def publish(root, run_id, scene_revision, scene_sha256, model, result, spec,
            *, grid_origin_m=None, started_at=None):
    """Write verified, final fields and tables to new files in the private run."""
    root = _private_directory(Path(root))
    target = root / "mpi"
    if not target.exists():
        target.mkdir(mode=0o700)
    _private_directory(target)
    if (result.get("state") != "succeeded" or not hasattr(model, "payload")
            or model.get("schema") != "fullmag.cpu_mpi.model.v2"
            or hashlib.sha256(model.payload).hexdigest() != model["payload_sha256"]
            or result["outputs"]["model"] != dict(model)):
        raise ValueError("Verified spatial outputs and original model are required.")
    outputs = result["outputs"]
    ids, spins = np.asarray(outputs["ids"]), np.asarray(outputs["m"])
    trajectory, resources = np.asarray(outputs["trajectory"]), np.asarray(outputs["resources"])
    if (ids.ndim != 1 or ids.dtype.kind != "u" or len(ids) == 0
            or not np.all(ids[1:] > ids[:-1]) or spins.shape != (len(ids), 3)
            or trajectory.shape != (model["steps"], 9) or resources.shape != (result["ranks"], 3)
            or not all(np.isfinite(a).all() for a in (spins, trajectory, resources))):
        raise ValueError("Invalid verified MPI output dimensions.")
    packed = np.empty(len(ids), dtype=[("id", "<u8"), ("m", "<f8", (3,))])
    packed["id"], packed["m"] = ids, spins
    files = {}
    files["fields.bin"] = _write(target / "fields.bin", packed.tobytes())
    files["trajectory.csv"] = _write(target / "trajectory.csv", _csv(
        trajectory, "time_s,exchange_j,zeeman_j,demag_j,max_torque,max_unit_error,mx,my,mz"))
    files["resources.csv"] = _write(target / "resources.csv", _csv(
        resources, "rank,solve_seconds,peak_rss_kib"))
    files["model.bin"] = _write(target / "model.bin", model.payload)
    receipt = dict(schema=SCHEMA, run_id=run_id, scene_revision=scene_revision, scene_sha256=scene_sha256,
        engine=result["engine"], steps=model["steps"], dt_s=model["dt_s"], summary=result["summary"],
        count=len(ids), ranks=result["ranks"], nodes=result["nodes"], spec=spec, model=dict(model),
        solve_id=result["solve_id"], request_id=result["request_id"], task_id=result["task_id"],
        expected_slurm_job_id=result["expected_slurm_job_id"],
        expected_attempt_id=result["expected_attempt_id"], files=files,
        started_at=started_at or datetime.now(timezone.utc).isoformat())
    if grid_origin_m is not None:
        receipt["grid_origin_m"] = list(map(float, grid_origin_m))
    return receipt


def _grid_origin(problem, model):
    if model["engine"] != "fdm":
        return None
    ir = problem.to_ir(requested_backend="fdm", include_geometry_assets=False)
    frame = ir["problem_meta"]["runtime_metadata"]["domain_frame"]
    if frame["effective_source"] == "object_union_bounds":
        return frame["object_bounds_min"]
    return np.asarray(frame["effective_center"]) - np.asarray(model["cells"]) * np.asarray(model["spacing_m"]) * .5


def _binding(path, run_id, digest, handoff=None):
    identity = dict(schema=SCHEMA, run_id=run_id, scene_sha256=digest)
    if handoff is not None:
        identity["handoff"] = handoff
    if path.exists():
        if path.is_symlink() or not path.is_file():
            raise ValueError("Invalid study checkpoint.")
        saved = json.loads(path.read_bytes())
        if set(saved) != set(identity) | {"started_at"} or any(saved[k] != v for k, v in identity.items()):
            raise ValueError("Checkpoint belongs to another study.")
        datetime.fromisoformat(saved["started_at"])
        return saved["started_at"]
    started = datetime.now(timezone.utc).isoformat()
    _write(path, _canonical(dict(identity, started_at=started)))
    return started


def _duration(mode, defaults):
    if mode in ("pcss_reserved", "pcss_runner"):
        return defaults["reserved_duration_minutes"]
    hours, minutes, seconds = map(int, defaults["per_compute_time_limit"].split(":"))
    if seconds:
        raise ValueError("CPU MPI requires a whole-minute time limit.")
    return max(30, hours * 60 + minutes)


def _release_unsubmitted(client, mode, checkpoint, model, defaults):
    """Cancel without submitting a new Solve or reservation."""
    import time
    from contextlib import closing
    from .microlab_cpu_mpi import _checked_reservation
    from .microlab_pool import MicroLabPool
    from .remote_engine_mpi import _Checkpoint, _owner, _placement, _release

    if mode != "pcss_per_compute":
        lease = checkpoint / "lease"
        if not (lease / "request.json").is_file():
            if (checkpoint / "solve" / "submission.json").exists():
                raise ValueError("Missing original reservation.")
            return
        session = client.mpi_reservation(mode=mode, checkpoint=lease,
                                        duration=_duration(mode, defaults), model_version=2)
        session.open(timeout_s=3600, reconcile=(lease / "release-request.json").is_file())
        session.release(timeout_s=3600, reconcile=False)
        return

    folder = checkpoint / "compute"
    if not (folder / "request.json").is_file():
        if (folder / "submission.json").exists():
            raise ValueError("Missing original request.")
        return
    ledger = _Checkpoint(folder)
    request = ledger.read("request.json")
    if (request["owner"] != _owner(client, check_policy=False)
            or _canonical(request["intent"]["model"]) != _canonical(model)
            or ledger.read("submission.json") is not None):
        raise ValueError("Only the original unsubmitted reservation may be released here.")
    transport, handle = client._require_transport(), client._resolved_handle
    deadline = time.monotonic() + 3600

    def send(body):
        if time.monotonic() > deadline:
            raise TimeoutError("Check the original reservation in MicroLab.")
        if body["operation"] == "release_cpu_mpi":
            with closing(HttpTransport(transport.base_url, timeout=transport.timeout,
                                       token=transport.token, retry_budget_s=0)) as once:
                return MicroLabPool._send_queue_with_transport(once, handle, body, max_attempts=1)
        return MicroLabPool._send_queue_with_transport(transport, handle, body, max_attempts=1)

    def reservation(op, *, saved=None, **extra):
        body = dict(operation=op, request_id=request["request_id"], **extra)
        reply = _checked_reservation(body, send(body) if saved is None else saved)
        if (_canonical(reply["spec"]) != _canonical(request["intent"]["spec"])
                or reply["duration_minutes"] != request["intent"]["duration_minutes"]):
            raise ValueError("Reservation identity changed.")
        return reply

    def pause():
        if time.monotonic() > deadline:
            raise TimeoutError("Check the original reservation in MicroLab.")
        time.sleep(5)

    placement = _placement(ledger, reservation, pause, status_only=True)
    _release(ledger, reservation, pause, placement["reservations"][0], False)


def _study_scope(envelope, *, release=False):
    """Keep a single private, run-bound reservation outside the stage output trees."""
    from .remote_engine_mpi import _Checkpoint

    scope = envelope["study_lease"]
    if not isinstance(scope, dict) or set(scope) != {"stage_index", "stage_count", "directory"}:
        raise ValueError("Invalid MPI study allocation.")
    i, n = scope["stage_index"], scope["stage_count"]
    run_id = envelope["run_id"]
    folder = _private_directory(Path(scope["directory"]))
    if (str(UUID(run_id)) != run_id or UUID(run_id).int == 0
            or type(i) is not int or type(n) is not int or not (2 <= n <= 128 and 0 <= i < n)
            or folder.name != "mpi-lease" or folder.parent.name != "hybrid-" + run_id
            or not envelope.get("workspace_project_id")):
        raise ValueError("Invalid MPI lease owner or stage range.")
    if not release:
        root = Path(envelope["output_directory"])
        if (root.parent.parent != folder.parent or root.name != "mpi-attempt"
                or not root.parent.name.startswith(f"stage_{i:02d}_")):
            raise ValueError("MPI stage is outside its study directory.")
    ledger = _Checkpoint(folder)
    binding = dict(run_id=run_id, stage_count=n, workspace_project_id=envelope["workspace_project_id"],
                   policy_sha256=hashlib.sha256(_canonical(envelope["policy"])).hexdigest())
    if not release and not i and not envelope.get("resume"):
        if (folder / "lease").exists() or not ledger.claim("binding.json", binding):
            raise ValueError("A new study cannot reuse an existing MPI lease.")
    elif ledger.read("binding.json") != binding:
        raise ValueError("MPI allocation belongs to another study.")
    return folder / "lease", i, n


def _study_session(envelope, client, mode, lease, *, existing, reconcile, solve=None, cancel=None):
    """Only the first fresh stage is permitted to reserve a worker."""
    if existing:
        _private_directory(lease)
        if not (lease / "request.json").is_file():
            raise ValueError("Missing original MPI reservation request.")
    client._status_only_mpi_bridge = existing
    duration = None if mode == "pcss_per_compute" else _duration(mode, envelope["policy"]["pcss_defaults"])
    session = client.mpi_reservation(mode=mode, checkpoint=lease, duration=duration, model_version=2)
    session._study_cancelled = cancel.exists if cancel is not None else lambda: True
    session._study_solve_root = solve
    session.open(timeout_s=604800, reconcile=reconcile)
    if getattr(session, "released", False):
        raise BridgeCancelled()
    return session


def _release_study(envelope):
    """Release a terminal worker even if no subsequent stage could be prepared."""
    lease, _, _ = _study_scope(envelope, release=True)
    client, mode = read_only_client(envelope["policy"], envelope["local_api_url"],
                                    envelope["session_handle"], envelope["workspace_project_id"])
    try:
        client._fullmag_client_context = envelope.get("client_context")
        session = _study_session(envelope, client, mode, lease, existing=True, reconcile=True)
        session.release(timeout_s=3600, reconcile=True)
    finally:
        client.__exit__(None, None, None)
    raise BridgeCancelled()


def _previous_solve(envelope, lease, index):
    from .remote_engine_mpi import _Checkpoint

    link = envelope.get("handoff")
    if not index:
        if link is not None:
            raise ValueError("Unexpected handoff on the first MPI stage.")
        return
    if not link or link["stage_index"] != index - 1:
        raise ValueError("Missing previous MPI stage.")
    _private_directory(lease)
    ledger = _Checkpoint(lease)
    raw = (Path(envelope["output_directory"]) / "handoff" / "mpi.json").read_bytes()
    if hashlib.sha256(raw).hexdigest() != link["files"]["mpi.json"]:
        raise ValueError("MPI predecessor receipt changed.")
    prior = json.loads(raw)
    placement = ledger.read("placement.json")
    request = ledger.read("request.json")
    if (not request or not placement or not ledger.read("reservation.json")
            or ledger.read(f"done-{index-1}.json") != {"solve_id": prior["solve_id"]}
            or request["request_id"] != prior["request_id"]):
        raise ValueError("MPI predecessor does not belong to this reservation.")
    task, = placement["reservations"]
    if (task["task_id"] != prior["task_id"] or task["attempt_id"] != prior["expected_attempt_id"]
            or task["slurm_job_id"] != prior["expected_slurm_job_id"]):
        raise ValueError("MPI task, attempt or job changed between stages.")


def _study_solve(envelope, client, mode, problem, model, checkpoint):
    lease, i, count = _study_scope(envelope)
    _previous_solve(envelope, lease, i)
    resume = envelope.get("resume", False)
    solve = checkpoint / "solve"
    cancel = checkpoint.parent / "cancel"
    releasing = (lease / "release-request.json").is_file()
    if not resume and (releasing or solve.exists()):
        raise ValueError("Cannot submit another Solve from this checkpoint.")
    submitted = (solve / "submission.json").is_file()
    if resume and not submitted and not cancel.exists():
        raise ValueError("Cannot replay a missing MPI submission.")
    session = _study_session(envelope, client, mode, lease, existing=bool(i) or resume, reconcile=resume,
                             solve=solve, cancel=cancel)
    client._status_only_mpi_bridge = resume
    if cancel.exists() and not submitted:
        session.release(timeout_s=3600, reconcile=resume)
        raise BridgeCancelled()
    if releasing:
        # A previous release may have lost its response. Read only the original signed outputs.
        from .remote_engine_mpi_outputs import fetch
        from .remote_engine_mpi import _Checkpoint
        saved = _Checkpoint(solve).read("result.json")
        if not saved or saved["request_id"] != session.request["request_id"]:
            raise ValueError("Missing terminal Solve for this MPI reservation.")
        session.release(timeout_s=3600, reconcile=True)
        if saved["state"] != "succeeded":
            raise ReleasedFailure()
        if cancel.exists():
            raise BridgeCancelled()
        if i + 1 != count:
            raise ReleasedFailure()
        return dict(saved, outputs=fetch(client, None, solve, prepared=model, expected=saved))

    try:
        result = session.compute(problem, engine=model["engine"], steps=model["steps"],
                                 result="summary", checkpoint=solve, timeout_s=604800, reconcile=resume)
    except Exception:
        # An unanswered Solve retains its exact worker and checkpoint. A rejected
        # upload or a terminal failure has no running work to protect.
        if not (solve / "submission.json").exists():
            session.release(timeout_s=3600, reconcile=resume)
        raise
    # A terminal solve is releasable independently of artifact availability.
    # A Stop must not get stuck retrying a failed download.
    if cancel.exists() or result["state"] != "succeeded":
        session.release(timeout_s=3600, reconcile=resume)
        if cancel.exists():
            raise BridgeCancelled()
        return result
    try:
        from .remote_engine_mpi import _with_outputs
        result = _with_outputs(client, "fields", solve, model, result)
    except Exception as exc:
        session.release(timeout_s=3600, reconcile=resume)
        if cancel.exists():
            raise BridgeCancelled() from exc
        if i + 1 != count:
            raise ReleasedFailure() from exc
        raise  # The final stage can still recover signed artifacts after release.
    if i + 1 == count or cancel.exists():
        session.release(timeout_s=3600, reconcile=resume)
    return result


def execute(envelope):
    if isinstance(envelope, dict) and envelope.get("release_only") is True:
        if (set(envelope) - {"client_context"} != {"schema", "run_id", "scene_sha256", "policy", "session_handle",
                              "workspace_project_id", "local_api_url", "study_lease", "release_only"}
                or envelope["schema"] != SCHEMA):
            raise ValueError("Invalid MPI release request.")
        _release_study(envelope)
    expected = {"schema", "scene_json", "scene_sha256", "policy", "local_api_url",
                "session_handle", "input_directory", "input_sha256", "output_directory", "run_id", "engine"}
    if not isinstance(envelope, dict) or set(envelope) - expected - {"resume", "workspace_project_id", "handoff", "study_lease", "client_context"} or not expected <= set(envelope):
        raise ValueError("Invalid study bridge request.")
    if envelope["schema"] != SCHEMA or type(envelope.get("resume", False)) is not bool:
        raise ValueError("Unsupported study bridge version.")
    run_id = envelope["run_id"]
    if str(UUID(run_id)) != run_id or UUID(run_id).int == 0:
        raise ValueError("A canonical run UUID is required.")
    scene_json = envelope["scene_json"]
    if not isinstance(scene_json, str) or len(scene_json.encode()) > 32 * 1024 * 1024:
        raise ValueError("Invalid frozen scene.")
    digest = hashlib.sha256(scene_json.encode()).hexdigest()
    if digest != envelope["scene_sha256"]:
        raise ValueError("Scene digest mismatch.")
    scene = json.loads(scene_json)
    revision = scene.get("revision")
    if type(revision) is not int or revision < 0:
        raise ValueError("Invalid scene revision.")
    inputs = verify_inputs(envelope["input_directory"], envelope["input_sha256"])
    _check_mesh_references(scene, inputs, envelope["input_sha256"])
    root = _private_directory(Path(envelope["output_directory"]))
    target = root / "mpi"
    if not target.exists():
        target.mkdir(mode=0o700)
    _private_directory(target)
    checkpoint = target / "checkpoint"
    try:
        checkpoint.mkdir(mode=0o700)
        fresh = True
    except FileExistsError:
        fresh = False
    _private_directory(checkpoint)
    started_at = _binding(checkpoint / "binding.json", run_id, digest, envelope.get("handoff"))
    if (target / "cancel").exists() and not envelope.get("resume", False):
        if any(checkpoint.rglob("request.json")):
            raise ValueError("An existing reservation requires reconciliation before cancellation.")
        raise BridgeCancelled()
    policy = envelope["policy"]
    defaults = policy.get("pcss_defaults") or {}
    with _prepare_client(scene, envelope, inputs, fresh and not envelope.get("resume", False)) as prepared:
        problem, steps, model, client, mode = prepared
        try:
            resume = envelope.get("resume", False)
            client._fullmag_client_context = envelope.get("client_context")
            client._status_only_mpi_bridge = resume
            client._prepared_spatial_mpi = (problem, model["engine"], steps, model)
            if envelope.get("study_lease") is not None:
                result = _study_solve(envelope, client, mode, problem, model, checkpoint)
            else:
                solve = checkpoint / ("compute" if mode == "pcss_per_compute" else "solve")
                request = solve / ("request.json" if mode == "pcss_per_compute" else "solve-request.json")
                if not resume and request.exists():
                    raise ValueError("Existing solve checkpoint requires explicit recovery.")
                submitted = request.is_file() and (solve / "submission.json").is_file()
                if resume and (target / "cancel").exists() and not submitted:
                    _release_unsubmitted(client, mode, checkpoint, model, defaults)
                    raise BridgeCancelled()
                if resume and not submitted:
                    raise ValueError("No submitted solve to reconcile. Inspect the retained reservation checkpoint.")
                if resume and mode != "pcss_per_compute":
                    lease = checkpoint / "lease"
                    if not all((lease / name).is_file() for name in
                               ("request.json", "reservation.json", "placement.json")):
                        raise ValueError("Missing original MPI reservation checkpoint.")
                if mode == "pcss_per_compute":
                    result = client.compute(problem, engine=model["engine"], steps=steps, result="fields",
                                            checkpoint=solve, timeout_s=604800, reconcile=resume)
                else:
                    duration = _duration(mode, defaults)
                    session = client.mpi_reservation(mode=mode, checkpoint=checkpoint / "lease",
                                                     duration=max(30, duration), model_version=2)
                    releasing = (checkpoint / "lease" / "release-request.json").is_file()
                    session.open(timeout_s=604800, reconcile=resume)
                    result = None
                    try:
                        if resume and releasing:
                            # The solve is already terminal. Read the original signed outputs.
                            from .remote_engine_mpi_outputs import fetch
                            saved = json.loads((solve / "result.json").read_bytes())
                            result = dict(saved, outputs=fetch(client, None, solve, prepared=model, expected=saved))
                        else:
                            result = session.compute(problem, engine=model["engine"], steps=steps, result="fields",
                                                     checkpoint=solve, timeout_s=604800, reconcile=resume)
                    finally:
                        if not resume or result is not None:
                            session.release(timeout_s=3600, reconcile=resume)
            if result.get("state") != "succeeded":
                raise ReleasedFailure()
            if (target / "cancel").exists():
                raise BridgeCancelled()
            spec = dict(mode=mode, project_id=defaults.get("project_id"), partition=defaults["partition"],
                        allocation=client.cpu_mpi_allocation(), num_gpus=0, max_workers=1)
            receipt = publish(root, run_id, revision, digest, model, result, spec,
                              grid_origin_m=_grid_origin(problem, model), started_at=started_at)
            if envelope.get("handoff") is not None:
                receipt["handoff"] = envelope["handoff"]
            return receipt
        finally:
            client.__exit__(None, None, None)


def main():
    # One bounded request on stdin. Session credentials never appear in argv or output.
    raw = sys.stdin.buffer.readline(40 * 1024 * 1024 + 1)
    if len(raw) > 40 * 1024 * 1024 or not raw.endswith(b"\n"):
        raise SystemExit("Invalid study bridge input.")
    try:
        envelope = json.loads(raw)
        identity = dict(schema=SCHEMA, run_id=envelope["run_id"], scene_sha256=envelope["scene_sha256"])
    except (ValueError, KeyError, TypeError):
        raise SystemExit("Invalid study bridge identity.") from None
    try:
        # This process owns its environment. Mesh caches must never write to the checkout.
        os.environ["FULLMAG_FEM_MESH_CACHE_DIR"] = ""
        receipt = execute(envelope)
        response = dict(identity, state="completed", receipt=receipt)
    except BridgeRejected as error:
        response = dict(identity, state="rejected", reason=error.reason)
    except BridgeCancelled:
        response = dict(identity, state="cancelled")
    except ReleasedFailure:
        response = dict(identity, state="released_failed")
    except Exception:
        # Retain durable identities for recovery. Never print tokens or server payloads.
        response = dict(identity, state="unconfirmed")
    print(json.dumps(response, separators=(",", ":"), allow_nan=False))


if __name__ == "__main__":
    main()
