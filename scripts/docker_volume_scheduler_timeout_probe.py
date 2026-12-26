"""Read-only evidence for a fresh native scheduler which never reached Ready."""
from __future__ import annotations

from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import sys
import urllib.error
import urllib.request

if __name__ == "__main__":  # The identical module is supplied to the guest on stdin.
    BuildControlError = ValueError
else:
    from docker_build_control import BuildControlError


STORE = "/state/runs/docker-all/session-store"
LIVE_ROOT = "/opt/fullmag/control"
SERVICE_ROOT = "/opt/fullmag/runtime-control/runtime-service"
SHUTDOWN = "no pinned runtime service owner was available for authenticated drain"
SCHEMA = "fullmag.scheduler-timeout-probe.v1"
WRITER_SCHEMA = "fullmag.initial-sample-writer-probe.v1"
MAX_BYTES = 1024 * 1024
UUID = r"[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}"
SHA = r"[0-9a-f]{64}"
FAILURE = re.compile(
    r"runtime service ownership was not confirmed: runtime CLI failed: \[fullmag\] version: "
    r"[A-Za-z0-9._+\-]{1,128} \| build: [0-9TZ:.\-]{16,40} \| commit: (?P<commit>[0-9a-f]{40})"
    r" \| clean \| source snapshot: (?P<snapshot>" + SHA + r")\nError: native service (?:exited during "
    r"startup \(exit status: 1\); inspect launcher logs (?P<launcher>" + UUID + r")|"
    r"PID (?P<pid>[1-9][0-9]{0,9}) startup unknown; retained without kill or restart"
    r"\n\nCaused by:\n    native service discovery timed out; outcome unknown, restart refused)"
)
STORE_DIRS = {"runtime-services", "temp", "runs", "scheduler_pools", "live_command_journals",
              "objects", "recovery", "manifests", "objects/sha256", "objects/pins"}
ROLE_CONTRACT = {
    "compute": ("scheduler_resource_pool.v1", "resources.json"),
    "preparation": ("preparation_resource_pool.v1", "preparation-resources.json"),
}


def require(condition, message):
    if not condition:
        raise BuildControlError("Fresh scheduler timeout: " + message)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def json_object(raw):
    def unique(pairs):
        result = {}
        for key, value in pairs:
            require(key not in result, "duplicate JSON field")
            result[key] = value
        return result
    try:
        result = json.loads(raw, object_pairs_hook=unique,
                            parse_constant=lambda value: require(False, "nonfinite JSON value"))
    except (ValueError, UnicodeDecodeError) as error:
        raise BuildControlError("Fresh scheduler timeout: invalid JSON evidence") from error
    require(isinstance(result, dict), "expected a JSON object")
    return result


def _read(path):
    require(path.is_absolute() and path.resolve(strict=True) == path, "linked evidence at " + str(path))
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as stream:
        before = os.fstat(stream.fileno())
        require(stat.S_ISREG(before.st_mode) and before.st_nlink == 1 and before.st_size <= MAX_BYTES,
                "expected bounded single-link regular file at " + str(path))
        raw = stream.read(MAX_BYTES + 1)
        def identity(st):
            return st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns, st.st_nlink
        require(len(raw) == before.st_size and identity(before) == identity(os.fstat(stream.fileno()))
                == identity(path.lstat()), "evidence changed during read")
        return raw


def _record(path):
    raw = _read(path)
    return json_object(raw), sha(raw)


def _exclusive_locks(stack, paths):
    import fcntl
    for path in paths:
        _read(path)
        stream = stack.enter_context(os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW), "rb"))
        fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
        opened, current = os.fstat(stream.fileno()), path.lstat()
        require(opened.st_nlink == current.st_nlink == 1 and os.path.samestat(opened, current),
                "lock inode changed")


def process_contract(process, *, stopped=False):
    """Return public identity pins only for the precise pre-Ready startup failure."""
    keys = {"schema", "state", "accepted_store", "api_pid", "api_instance_id", "api_diagnostic_only",
            "api_failure_fence", "qualification", "bootstrap", "error"}
    if stopped:
        keys.update(("api_exit_code", "shutdown_error"))
    require(isinstance(process, dict) and set(process) == keys, "unexpected process receipt shape")
    require(process["schema"] == "fullmag.docker-process-tree.v1"
            and process["state"] == ("shutdown_unknown" if stopped else "failed_outcome_retained")
            and process["api_diagnostic_only"] is True and process["qualification"] == "NOT VERIFIED"
            and type(process["api_pid"]) is int and process["api_pid"] > 1
            and isinstance(process["api_instance_id"], str) and re.fullmatch(UUID, process["api_instance_id"])
            and process["accepted_store"] == STORE and isinstance(process["api_failure_fence"], str)
            and re.fullmatch(SERVICE_ROOT + r"/api-failure-[0-9a-f]{32}\.json", process["api_failure_fence"]),
            "process is not the original fenced diagnostic API")
    bootstrap = process["bootstrap"]
    require(isinstance(bootstrap, dict) and set(bootstrap) == {"schema", "binding", "created", "store_root"}
            and bootstrap.get("schema") == "fullmag.docker-accepted-store-bootstrap.v1"
            and bootstrap.get("created") is True and bootstrap.get("store_root") == STORE
            and bootstrap.get("binding") == sha(b"fullmag.accepted-store-binding.v1\0" + STORE.encode() + b"/"),
            "accepted store is not a freshly bootstrapped store")
    if stopped:
        require(type(process["api_exit_code"]) is int and process["api_exit_code"] in (0, -15, 143)
                and process["shutdown_error"] == SHUTDOWN, "unexpected shutdown observation")
    match = FAILURE.fullmatch(process["error"]) if isinstance(process["error"], str) else None
    require(match is not None, "native CLI error does not identify a clean build and failed launcher")
    pins = {"build_commit": match["commit"], "source_snapshot_sha256": match["snapshot"],
            "api_pid": process["api_pid"], "api_instance_id": process["api_instance_id"]}
    if match["pid"] is not None:
        pins["discovery_pid"] = int(match["pid"])
    else:
        pins["launcher_id"] = match["launcher"]
    return pins


def _failed_launch_id(identity, launcher, owner):
    # Discovery may expire while the service is shutting down after its own
    # failed startup. The CLI then retains Spawned. Require the exact PID in
    # all three records, plus the same failed owner and phase log as usual.
    discovery = "discovery_pid" in identity
    launch_id = launcher.get("launch_id") if discovery else identity["launcher_id"]
    require(isinstance(launch_id, str) and re.fullmatch(UUID, launch_id)
            and (not discovery or identity["discovery_pid"] == owner["pid"])
            and launcher == {"schema_version": "runtime_service_launch.v1", "launch_id": launch_id,
                             "state": "spawned" if discovery else "failed", "pid": owner["pid"]},
            "historical launch is not this failed owner")
    return launch_id


def _validate_launcher(raw, timeout):
    require(type(timeout) is int and timeout > 0, "missing scheduler startup deadline")
    lines = raw.decode("utf-8").splitlines()
    require(lines and lines[-1] == "native runtime service failed: global scheduler startup deadline exceeded before ready",
            "launcher did not terminate for the pre-Ready global scheduler deadline")
    phases = []
    fresh_sample = False
    for line in lines[:-1]:
        record = json_object(line)
        if record.get("component") != "runtime_service":
            # The native initial sample emits its own structured telemetry in this stream.
            # The service repeats sampling when publication took longer than
            # the freshness window. Every such record must attest a fresh sample.
            require(phases and phases[-1].get("phase") == "initial_sample"
                    and phases[-1].get("status") == "start" and record.get("event") == "compute_node_sample_timing"
                    and record.get("outcome") == "fresh"
                    and not ({"phase", "status"} & set(record)),
                    "unexpected non-service launcher event")
            fresh_sample = True
            continue
        require(record.get("schema_version") == "runtime_startup_phase.v1" and record.get("event") == "startup_phase",
                "unexpected launcher phase record")
        phases.append(record)
    expected = [(phase, flag) for phase in ("publish_pools", "boot", "initial_sample", "release", "ready")
                for flag in ("start", "failed" if phase == "ready" else "complete")]
    require(fresh_sample and [(r.get("phase"), r.get("status")) for r in phases] == expected
            and all(type(r.get("elapsed_ms")) is int and r["elapsed_ms"] >= 0 for r in phases)
            and [r["elapsed_ms"] for r in phases] == sorted(r["elapsed_ms"] for r in phases)
            and phases[-1]["elapsed_ms"] >= timeout * 1000 and phases[-1].get("remaining_ms") == 0,
            "launcher did not complete boot and release followed by an expired first Ready wait")


def _validate_initial_writer_failure(raw, config, identity, owner, logs):
    """Prove the initial sample lost to this API before either scheduler was released."""
    lines = raw.decode("utf-8").splitlines()
    require(len(lines) == 7, "unexpected initial sample launcher history")
    phases = [json_object(line) for line in lines[:5]]
    expected = [("publish_pools", "start"), ("publish_pools", "complete"),
                ("boot", "start"), ("boot", "complete"), ("initial_sample", "start")]
    require([(r.get("phase"), r.get("status")) for r in phases] == expected
            and all(r.get("schema_version") == "runtime_startup_phase.v1" and r.get("component") == "runtime_service"
                    and r.get("event") == "startup_phase" and type(r.get("elapsed_ms")) is int and r["elapsed_ms"] >= 0
                    and type(r.get("remaining_ms")) is int and r["remaining_ms"] > 0 for r in phases)
            and [r["elapsed_ms"] for r in phases] == sorted(r["elapsed_ms"] for r in phases),
            "initial sample did not follow only pool publication and boot")
    timing = json_object(lines[-2])
    require(timing.get("event") == "compute_node_sample_timing" and timing.get("outcome") == "failed"
            and not {"phase", "status"}.intersection(timing)
            and type(timing.get("writer_wait_and_retry_ms")) is int and timing["writer_wait_and_retry_ms"] > 0
            and type(timing.get("ledger_write_ms")) is int and timing["ledger_write_ms"] == 0,
            "initial sample is not a failed ledger writer wait")
    topology = config.get("host_execution", {}).get("policy", {}).get("topology_sha256")
    require(isinstance(topology, str) and re.fullmatch(SHA, topology), "missing initial ledger topology")
    prefix = ("native runtime service failed: initial compute-node sample is required before releasing host "
              "schedulers: compute-node sample rejected: observed_inventory=" + topology + ", expected_inventory="
              + topology + ", cpu_topology_matches_previous=Some(true), allowed_cpu_ids=")
    suffix = (": session store writer is busy: root=`/host-ledger/ledger`, conflict=native descriptor, "
              "observed_owner_pid=" + str(identity["api_pid"]) + ", observed_owner_acquired_at=")
    require(re.fullmatch(re.escape(prefix) + r"Some\(\{[0-9, ]+\}\), cpu_quota=Some\(Limited \{ capacity_millis: "
                         r"[0-9]+ \}\), gpu_inventory=\[[^\r\n]*\]" + re.escape(suffix) +
                         r"[0-9-]{10} [0-9:.]{8,18} UTC, observed_owner_released=false: session store writer is busy",
                         lines[-1]), "initial ledger conflict does not identify this API and inventory")
    for child in owner["children"]:
        role = child["role"]
        event = json_object(logs[role + ".stdout.jsonl"])
        prefix = "task" if role == "compute" else "FEM preparation"
        require(event == {"event": "boot", "generation": None, "git_commit": identity["build_commit"],
                          "owner_token": owner["owner_token"], "pid": child["pid"], "pool_id": None,
                          "protocol": "stdin-v1", "role": role, "schema_version": "scheduler_owner_event.v1",
                          "source_snapshot_sha256": identity["source_snapshot_sha256"]}
                and logs[role + ".stderr.log"] == (
                    f"accepted {prefix} scheduler failed: wait for runtime service admission release: "
                    "failed to fill whole buffer\n").encode(),
                "scheduler did not exit waiting for the initial admission release")


def _store_snapshot(root, config, owner, *, live):
    require(root.resolve(strict=True) == root and root.is_dir(), "invalid accepted store")
    dirs, files = set(), {}
    def failed(error):
        raise error
    for parent, directories, filenames in os.walk(root, topdown=True, onerror=failed, followlinks=False):
        path = Path(parent)
        for name in list(directories):
            sub = path / name
            rel = sub.relative_to(root).as_posix()
            require(rel in STORE_DIRS and sub.resolve(strict=True) == sub, "unknown or linked accepted store directory")
            dirs.add(rel)
            if rel == "runtime-services":
                if live:
                    require(sub.samefile(Path(LIVE_ROOT) / "runtime-control/runtime-services"),
                            "accepted runtime-services does not identify the control subpath")
                else:
                    require(not any(sub.iterdir()), "unexpected cold runtime-services bind contents")
                directories.remove(name)
        for name in filenames:
            file = path / name
            rel = file.relative_to(root).as_posix()
            require(rel in {"WRITER.lock", "WRITER.owner.json",
                            "scheduler_pools/docker-all.compute.resources.json",
                            "scheduler_pools/docker-all.preparation.preparation-resources.json"},
                    "unknown control file or accepted work in the session store")
            files[rel] = _read(file)
    require(dirs == STORE_DIRS and len(files) == 4, "incomplete fresh store writer and scheduler pool records")
    writer = json_object(files["WRITER.owner.json"])
    require(writer.get("schema") == "fullmag.writer.v1" and writer.get("released") is True,
            "accepted store writer has not released ownership")
    for role, (schema, suffix) in ROLE_CONTRACT.items():
        pool = json_object(files[f"scheduler_pools/docker-all.{role}.{suffix}"])
        pool_id = "docker-all." + role
        require(set(pool) == {"schema_version", "pool_id", "generation", "resources"} and pool["schema_version"] == schema
                and pool["pool_id"] == pool_id == owner.get(role + "_pool_id") == config.get(role + "_pool_id")
                and type(pool["generation"]) is int and pool["generation"] == 1 == owner.get(role + "_pool_generation")
                and isinstance(pool["resources"], list) and pool["resources"]
                and pool["resources"] == config.get(role + "_resources"),
                "scheduler pool does not match the first published owner generation and configuration")
    return {"directories": sorted(dirs), "files": {key: sha(raw) for key, raw in sorted(files.items())}}


def _private_mounts(backend, volume):
    for destination, subpath in (("/opt/fullmag/control", ""), ("/host-ledger", "private/ledger")):
        requested = [m for m in backend.get("HostConfig", {}).get("Mounts", []) if m.get("Target") == destination]
        actual = [m for m in backend.get("Mounts", []) if m.get("Destination") == destination]
        require(len(requested) == len(actual) == 1, "private control/ledger mount is missing or ambiguous")
        request, observed = requested[0], actual[0]
        opts = request.get("VolumeOptions") or {}
        require(observed.get("Type") == request.get("Type") == "volume"
                and request.get("Source") == observed.get("Name") == volume
                and observed.get("RW") is True and not request.get("ReadOnly", False)
                and opts.get("NoCopy") is True and opts.get("Subpath", "") == subpath,
                "private control or ledger is not in the exact ADR 0076 volume and subpath")


def _names(path, expected):
    require(path.is_dir() and path.resolve(strict=True) == path, "invalid evidence directory")
    require({item.name for item in path.iterdir()} == set(expected), "unexpected files under " + str(path))


def _ledger_snapshot(root, config):
    host = config.get("host_execution")
    require(isinstance(host, dict) and host.get("ledger_root") == "/host-ledger/ledger"
            and host.get("schema_version") == "runtime_service_host_execution.v1", "runtime uses another ledger")
    ledger, ledger_hash = _record(root / "HOST_RESOURCE_LEDGER.json")
    writer, writer_hash = _record(root / "WRITER.owner.json")
    inventory, inventory_hash = _record(root / "HOST_INVENTORY_OWNER.json")
    require(ledger.get("schema_version") == "host_resource_ledger.v4"
            and ledger.get("policy") == host.get("policy") and ledger.get("reservations") == [],
            "ledger has a different host policy or recorded reservations")
    require(writer.get("schema") == "fullmag.writer.v1" and writer.get("released") is True
            and inventory.get("schema_version") == "host_inventory_owner.v1",
            "ledger writer is active or inventory ownership is unknown")
    # Keep every technical ledger record bound across preview, stop, and cold validation.
    # Resource projections may have different digest names and sizes on each host.
    def scan_error(error):
        raise BuildControlError("Fresh scheduler timeout: cannot inventory ledger directory: " + str(error)) from error

    directories, entries = [], {}
    for parent, subdirs, filenames in os.walk(root, topdown=True, onerror=scan_error, followlinks=False):
        directory = Path(parent)
        require(len(directories) + len(subdirs) <= 128 and len(entries) + len(filenames) <= 128,
                "ledger history exceeds fresh-start directory or file bound")
        for name in sorted(subdirs):
            child = directory / name
            require(child.resolve(strict=True) == child and stat.S_ISDIR(child.lstat().st_mode),
                    "linked or non-directory ledger artifact")
            directories.append(child.relative_to(root).as_posix())
        for name in sorted(filenames):
            path = directory / name
            entries[path.relative_to(root).as_posix()] = sha(_read(path))
    return {"ledger_sha256": ledger_hash, "writer_sha256": writer_hash, "inventory_sha256": inventory_hash,
            "reservation_count": 0, "directories": sorted(directories), "files": dict(sorted(entries.items()))}


def _owner_pids(owner, identity, config, *, initial_writer=False):
    children = owner.get("children")
    require(owner.get("schema_version") == "runtime_service_owner.v1" and owner.get("state") == "failed"
            and owner.get("protocol") == "stdin-v1" and owner.get("target_id") == config.get("target_id") == "docker-all"
            and owner.get("build_commit") == identity["build_commit"]
            and owner.get("build_snapshot") == identity["source_snapshot_sha256"]
            and type(owner.get("pid")) is int and owner["pid"] > 1 and isinstance(owner.get("owner_token"), str)
            and re.fullmatch(UUID, owner["owner_token"]) and isinstance(children, list) and len(children) == 2,
            "historical owner does not identify this failed native build and scheduler pair")
    expected_exit = "exited_failure" if initial_writer else "exited_success"
    require(all(isinstance(c, dict) and c.get("status") == expected_exit and type(c.get("pid")) is int
                and c["pid"] > 1 for c in children) and {c["role"] for c in children} == set(ROLE_CONTRACT),
            "historical scheduler child is missing or has an unexpected exit status")
    pids = sorted([owner["pid"], *(c["pid"] for c in children)])
    require(len(set([*pids, identity["api_pid"]])) == 4, "overlapping service process identities")
    return pids


def _http(path, status, instance):
    headers = {"Host": "localhost", "Accept": "application/json"}
    request = urllib.request.Request("http://127.0.0.1:8081" + path, headers=headers)
    try:
        response = urllib.request.urlopen(request, timeout=5)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        raw = response.read(MAX_BYTES + 1)
        require(len(raw) <= MAX_BYTES and response.status == status
                and response.headers.get_all("x-fullmag-api-instance") == [instance],
                "HTTP observation is not bound to the exact diagnostic API")
        return json_object(raw)


def _live_proof(identity, owner_pids, fence_path):
    instance, api_pid = identity["api_instance_id"], identity["api_pid"]
    def proc(pid):
        root = Path("/proc") / str(pid)
        stat_tail = (root / "stat").read_text().rsplit(")", 1)[1].split()
        return (int(stat_tail[1]), int(stat_tail[19]), (root / "cmdline").read_bytes().split(b"\0")[:-1])
    pids = {int(p.name) for p in Path("/proc").iterdir() if p.name.isdecimal()}
    api_parent, api_ticks, api_cmd = proc(api_pid)
    init_parent, sup_ticks, supervisor = proc(api_parent)
    managed_pids = {1, api_parent, api_pid, os.getpid()}
    healthchecks = []
    for pid in pids - managed_pids:
        try:
            ppid, _, args = proc(pid)
        except FileNotFoundError:
            continue
        require(ppid == 0 and args == [b"/usr/local/bin/python3", b"/opt/fullmag/healthcheck.py"],
                "unexpected live process in the fenced backend")
        healthchecks.append(pid)
    require(len(healthchecks) <= 1 and init_parent == 1 and api_cmd == [b"/opt/fullmag/package/bin/fullmag-api"]
            and Path(f"/proc/{api_pid}/exe").samefile("/opt/fullmag/package/bin/fullmag-api")
            and Path("/proc/1/exe").resolve().name in {"tini", "docker-init"}
            and supervisor == [b"/usr/local/bin/python3", b"/opt/fullmag/entrypoint.py"]
            and not pids.intersection(owner_pids),
            "diagnostic API and supervisor are not the only managed processes")
    env = (Path("/proc") / str(api_pid) / "environ").read_bytes().split(b"\0")
    require([entry for entry in env if entry.startswith(b"FULLMAG_API_RUNTIME_FAILURE_FENCE=")]
            == [("FULLMAG_API_RUNTIME_FAILURE_FENCE=" + str(fence_path)).encode()],
            "API process is not bound to the recorded failure fence")
    health = _http("/v2/platform/health", 200, instance)
    session = _http("/v2/sessions/current/status", 404, instance)
    status = _http("/v2/platform/runtime-service", 200, instance)
    require(health.get("status") == "degraded" and health.get("active_session") is False
            and session.get("code") == "not_found" and session.get("message") == "no active local live workspace"
            and status.get("schema_version") == "application_service_status.v1"
            and status.get("configured") is True and status.get("state") == "failed"
            and isinstance(status.get("reason"), dict) and status["reason"].get("code") == "owner_failed",
            "diagnostic API is active, attached to a session, or has another failure")
    require(proc(api_pid) == (api_parent, api_ticks, api_cmd) and proc(api_parent) == (1, sup_ticks, supervisor),
            "API or supervisor incarnation changed during probe")
    return {"state": "failed", "reason": "owner_failed", "active_session": False,
            "api_start_ticks": api_ticks, "supervisor_pid": api_parent, "supervisor_start_ticks": sup_ticks}


def _package_proof(control, identity, image):
    provenance, provenance_hash = _record(control / "backend/runtime-provenance.json")
    receipt, receipt_hash = _record(Path("/opt/fullmag/package/backend-build-receipt.json"))
    source = receipt.get("source", {})
    native = receipt.get("native_source_identity", {})
    commit = identity["build_commit"]
    snapshot = identity["source_snapshot_sha256"]
    require(provenance.get("schema") == "fullmag.docker-all-image.v1" and provenance.get("state") == "succeeded"
            and provenance.get("image_id") == image and provenance.get("package_root") == "/opt/fullmag/package"
            and provenance.get("backend_build_receipt") == "/opt/fullmag/package/backend-build-receipt.json"
            and provenance.get("build_receipt_sha256") == receipt_hash
            and receipt.get("schema") == "fullmag.direct-compose.backend-build-receipt.v1"
            and receipt.get("state") == "succeeded"
            and provenance.get("source_mode") == source.get("source_mode") == "live-shadow-v1"
            and provenance.get("commit") == source.get("resolved_commit") == native.get("head_commit_full") == commit
            and all(record.get("source_snapshot_sha256") == snapshot for record in (provenance, source, native))
            and native.get("source_snapshot_dirty") is False and provenance.get("native_source_identity") == native
            and provenance.get("toolchain_image_id") == receipt.get("toolchain", {}).get("image_id"),
            "published package receipt or build/image provenance disagrees with the failed native owner")
    return {"build_receipt_sha256": receipt_hash, "runtime_provenance_sha256": provenance_hash}


def _guest(mode, image, *, initial_writer=False):
    live, stopped = mode == "live", mode == "stopped"
    control = Path(LIVE_ROOT if live else "/control")
    store = Path(STORE)
    runtime = control / "runtime-control"
    services = runtime / "runtime-services"
    service = runtime / "runtime-service"
    ledger = control / "private/ledger/ledger"
    if live:
        require(runtime.samefile("/opt/fullmag/runtime-control") and ledger.samefile("/host-ledger/ledger"),
                "native runtime paths are not bound to the private control and ledger")
    with ExitStack() as stack:
        _exclusive_locks(stack, [services / "OWNER.lock", services / "LAUNCH.lock", services / "STARTUP-GATE.lock",
                                store / "WRITER.lock", ledger / "WRITER.lock", ledger / "HOST_INVENTORY_OWNER.lock"])
        process, process_hash = _record(service / "process-tree.json")
        identity = process_contract(process, stopped=stopped)
        owner, owner_hash = _record(services / "OWNER.json")
        cfg, cfg_hash = _record(service / "docker-all.json")
        require(cfg.get("schema_version") == "runtime_service_config.v2" and cfg.get("store_root") == STORE,
                "runtime config does not bind the canonical fresh store")
        pids = _owner_pids(owner, identity, cfg, initial_writer=initial_writer)
        fence_path = Path(process["api_failure_fence"])
        fence, fence_hash = _record(service / fence_path.name)
        require(fence.get("schema") == "fullmag.api-runtime-failure-fence.v1" and fence.get("stage") == "runtime_startup"
                and fence.get("reason") == process["error"] and fence.get("api_instance_id") == identity["api_instance_id"]
                and fence.get("api_pid") == identity["api_pid"],
                "API failure fence does not match the process and startup error")
        launcher, launch_hash = _record(services / "LAUNCH.json")
        launch_id = _failed_launch_id(identity, launcher, owner)
        identity["launcher_id"] = launch_id
        owner_dir = owner["owner_token"]
        _names(services, {"LAUNCH.json", "LAUNCH.lock", "OWNER.json", "OWNER.lock",
                          "STARTUP-GATE.lock", owner_dir, "launchers"})
        _names(service, {"process-tree.json", "docker-all.json", fence_path.name})
        launch_root = services / "launchers"
        _names(launch_root, {launch_id + suffix for suffix in (".config.json", ".stdout.log", ".stderr.log")})
        launch_config, launch_cfg_hash = _record(launch_root / (launch_id + ".config.json"))
        require(launch_config == cfg and not _read(launch_root / (launch_id + ".stdout.log")),
                "failed launcher configuration or stdout differs")
        stderr = _read(launch_root / (launch_id + ".stderr.log"))
        role_logs = {role + tag + suffix for role in ROLE_CONTRACT for tag in ("", "-publisher")
                     for suffix in (".stderr.log", ".stdout.jsonl")}
        _names(services / owner_dir, role_logs)
        logs = {name: _read(services / owner_dir / name) for name in sorted(role_logs)}
        if initial_writer:
            _validate_initial_writer_failure(stderr, cfg, identity, owner, logs)
        else:
            _validate_launcher(stderr, cfg.get("startup_timeout_seconds"))
        files = {name: sha(raw) for name, raw in logs.items()}
        observation = {"schema": WRITER_SCHEMA if initial_writer else SCHEMA, "stopped": stopped,
                **identity, "process": process, "process_sha256": process_hash,
                "owner_sha256": owner_hash, "owner_pids": pids, "config_sha256": cfg_hash, "fence_sha256": fence_hash,
                "launch_sha256": launch_hash, "launch_config_sha256": launch_cfg_hash,
                "launcher_stderr_sha256": sha(stderr), "scheduler_log_hashes": files,
                "store": _store_snapshot(store, cfg, owner, live=live), "ledger": _ledger_snapshot(ledger, cfg),
                "package": _package_proof(control, identity, image),
                "runtime_status": _live_proof(identity, pids, fence_path) if live else None}
        require(sha(_read(service / "process-tree.json")) == process_hash
                and sha(_read(service / fence_path.name)) == fence_hash,
                "process receipt or API fence changed during the evidence capture")
        return observation


def _package_mount(control, backend):
    from docker_backend_volume_cache import _safe_project_id, _sha256
    from docker_shared_build_storage import package_mount_descriptor
    from fullmag_storage import resolve_layout
    identity = control.identity
    project_id = _safe_project_id(resolve_layout(identity["source_root"]))
    key = _sha256({"schema": "fullmag.private-group-cache-unit.v1", "project_id": project_id,
                   "worktree_id": identity["worktree_id"], "source_root": str(identity["source_root"])})
    expected = package_mount_descriptor(project_id, key)
    target, name, subpath = expected["target"], expected["source"], expected["volume"]["subpath"]
    mounts = [m for m in backend.get("HostConfig", {}).get("Mounts", []) if m.get("Target") == target]
    actual = [m for m in backend.get("Mounts", []) if m.get("Destination") == target]
    require(len(mounts) == len(actual) == 1 and actual[0].get("Type") == mounts[0].get("Type") == "volume"
            and mounts[0].get("Source") == actual[0].get("Name") == name
            and mounts[0].get("VolumeOptions") == {"NoCopy": True, "Subpath": subpath}
            and actual[0].get("RW") is True and not mounts[0].get("ReadOnly", False),
            "published package mount has another group or subpath")
    return f"type=volume,src={name},dst={target},readonly,volume-nocopy,volume-subpath={subpath}"


def _observe(control, backend, mode, *, initial_writer=False):
    from docker_build_control import bounded_capture, docker_capture
    from docker_volume_capture_failure_reconcile import _mount_arg
    from docker_volume_offline_reconcile import _read_only_control_args

    image = backend.get("Image")
    stopped = mode == "stopped"
    state = backend.get("State", {})
    require(not control.namespace and isinstance(image, str) and re.fullmatch("sha256:" + SHA, image)
            and isinstance(backend.get("Id"), str) and re.fullmatch(SHA, backend["Id"])
            and state.get("Running") is (not stopped) and state.get("OOMKilled") is False
            and not state.get("Restarting") and not state.get("Paused")
            and backend.get("Config", {}).get("Labels", {}).get("com.docker.compose.project") == control.project
            and backend["Config"]["Labels"].get("com.docker.compose.service") == "backend",
            "invalid backend incarnation, namespace, or image")
    _private_mounts(backend, control.volume)
    package_mount = _package_mount(control, backend)
    source = Path(__file__).read_bytes()
    variant = " initial-writer" if initial_writer else ""
    if mode == "live":
        result = docker_capture("exec", "-i", backend["Id"], "python3", "-I", "-B", "-", "live",
                                image, *variant.split(),
                                data=source, timeout=60, allow_failure=True)
    else:
        args = _read_only_control_args(control, "python3 -I -B - " + mode + " " + image + variant)
        index = args.index("--entrypoint")
        require(args[index + 2] == control.image, "inspection helper image position differs")
        args[index + 2] = image
        args[index:index] = ["--mount", _mount_arg(backend, "/state"), "--mount", package_mount]
        result = bounded_capture(args, data=source, timeout=60, maximum=MAX_BYTES)
    require(result.returncode == 0, "guest evidence unavailable: " + result.stderr.decode("utf-8", "replace")[-512:])
    observation = json_object(result.stdout)
    require(observation.get("schema") == (WRITER_SCHEMA if initial_writer else SCHEMA)
            and observation.get("stopped") is stopped,
            "unexpected guest evidence")
    observation["image_id"] = image
    observation["backend_id"] = backend["Id"]
    return observation


def probe(control, backend, *, stopped=False, initial_writer=False):
    """Observe the retained backend or its read-only stopped state using its original image."""
    return _observe(control, backend, "stopped" if stopped else "live", initial_writer=initial_writer)


def preflight_offline(control, backend, before):
    """Check cold mounts and historical bytes on the exact image before stopping the live backend."""
    observed = _observe(control, backend, "offline", initial_writer=before.get("schema") == WRITER_SCHEMA)
    require(dict(before, runtime_status=None) == observed, "offline mounts returned different live startup evidence")
    return observed


def validate_transition(before, after, image, *, initial_writer=False):
    """Verify exact evidence continuity following an observed stop without native drain."""
    require(isinstance(before, dict) and isinstance(after, dict) and set(before) == set(after)
            and before.get("schema") == after.get("schema") == (WRITER_SCHEMA if initial_writer else SCHEMA)
            and before.get("stopped") is False
            and after.get("stopped") is True and before.get("image_id") == image == after.get("image_id")
            and isinstance(before.get("runtime_status"), dict) and after.get("runtime_status") is None,
            "unrelated live/cold proof or image")
    prior = process_contract(before["process"])
    require(prior == process_contract(after["process"], stopped=True), "API/build/launcher origin changed")
    expected = dict(before["process"], state="shutdown_unknown", shutdown_error=SHUTDOWN,
                    api_exit_code=after["process"]["api_exit_code"])
    require(expected == after["process"] and before.get("process_sha256") != after.get("process_sha256"),
            "unexpected process receipt mutation across stop")
    allowed = {"stopped", "process", "process_sha256", "runtime_status"}
    require(all(before[key] == after[key] for key in before.keys() - allowed),
            "owner, configuration, ledger, store, or diagnostic history changed across stop")


if __name__ == "__main__":
    try:
        require(len(sys.argv) in (3, 4) and sys.argv[3:] in ([], ["initial-writer"])
                and sys.argv[1] in ("live", "offline", "stopped")
                and re.fullmatch("sha256:" + SHA, sys.argv[2]),
                "invalid inspection mode or image")
        print(json.dumps(_guest(sys.argv[1], sys.argv[2], initial_writer=bool(sys.argv[3:])),
                         sort_keys=True, separators=(",", ":")))
    except (OSError, ValueError, TypeError, KeyError) as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
