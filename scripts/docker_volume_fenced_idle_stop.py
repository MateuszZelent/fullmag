"""Explicit stop-only proof for a diagnostic API with an idle, authenticated native owner."""
import hashlib
import inspect
import json
import re

from docker_build_control import BuildControlError, docker_text
from docker_volume_activate import _validate_linked_runtime_terminal


def options(args, *, stop_only):
    pins = getattr(args, "fenced_idle_pins", None)
    if pins is None:
        if getattr(args, "preview_fenced_idle", False):
            raise BuildControlError("Fenced idle preview requires explicit pins")
        return None
    if (not stop_only or not getattr(args, "stop_only", False) or len(pins) != 6
            or any(not re.fullmatch(r"[a-f0-9]{32}" if i == 1 else r"[a-f0-9]{64}", pin)
                   for i, pin in enumerate(pins))
            or any(getattr(args, flag, None) for flag in (
                "capture_terminal_observation", "capture_native_terminal", "quiesce_api",
                "capture_prelaunch_failure", "allow_prepared_session", "saved_authoring_checkpoint",
                "saved_authoring_checkpoint_sha256", "headless"))):
        raise BuildControlError("Fenced idle-native pins require a plain explicit stop-only operation")
    return pins


def authority(control, args, previous, services):
    dev_sha, iteration_id, iter_sha, *_ = args.fenced_idle_pins
    records = []
    for phase, attempt, digest in (("development", args.attempt, dev_sha), ("iteration", iteration_id, iter_sha)):
        raw = control.read_bytes(f"{phase}/attempts/{attempt}/terminal.json")
        if hashlib.sha256(raw).hexdigest() != digest or control.read_bytes(phase + "/current.json") != raw:
            raise BuildControlError("Fenced stop requires the exact current and terminal " + phase)
        doc = json.loads(raw)
        if (doc.get("schema") != "fullmag.docker-build-operation.v1" or doc.get("phase") != phase
                or doc.get("attempt") != attempt or doc.get("compose_project") != control.project
                or doc.get("control_volume") != control.volume or doc.get("control_namespace", "") != control.namespace):
            raise BuildControlError("Fenced stop receipt is outside the selected control group")
        records.append(doc)
    dev, iteration = records
    if (dev != previous or dev.get("state") != "failed-confirmed" or iteration.get("idle_backend_stopped")
            or dev.get("inputs", {}).get("source_root") != str(args.source_root)
            or type(dev.get("finished_at")) not in (int, float) or type(iteration.get("started_at")) not in (int, float)
            or iteration["started_at"] < dev["finished_at"]):
        raise BuildControlError("Fenced stop requires a failed development followed by a successful runtime iteration")
    image = dev["inputs"]["image_id"]
    _validate_linked_runtime_terminal(iteration, phase="iteration", original_attempt=args.attempt,
        original=dev, source_root=str(args.source_root), image=image, config_sha256=args.config_sha256)
    for name in ("backend", "frontend"):
        svc = services[name]
        state = svc["State"]
        if (svc.get("Id") != dev.get(name + "_container") or svc["Id"] != iteration[name + "_container"]
                or (name == "backend" and svc.get("Image") != image)
                or not iteration.get(name + "_started_at") or state.get("StartedAt") != iteration[name + "_started_at"]
                or state.get("OOMKilled") is not False or state.get("Restarting") is not False
                or state.get("Paused") is not False or state.get("Running") is not True
                or (name == "backend" and state.get("Health", {}).get("Status") != "unhealthy")):
            raise BuildControlError("Fenced stop service identity, incarnation, or liveness changed: " + name)
    return iteration


def check_api(process, fence, views):
    # This function also runs in the selected backend's isolated Python interpreter.
    import re
    evidence = process.get("api_liveness", {})
    reason = evidence.get("reason", {})
    cause = process.get("error", "")
    match = re.fullmatch(r"runtime observation stayed degraded for ([1-9][0-9]*)s: "
                         r"API identity probe failed during supervision: API runtime-service liveness is not ready: "
                         r"state=observation_unknown, reason\.code=live_probe_failed, reason\.message=(.+)", cause)
    api_id = fence.get("api_instance_id")
    if (process.get("schema") != "fullmag.docker-process-tree.v1" or process.get("state") != "failed_outcome_retained"
            or process.get("api_diagnostic_only") is not True or "terminal_service_owner" in process
            or "api_exit_code" in process or process.get("runtime_pid") is not None
            or type(process.get("api_pid")) is not int or process["api_pid"] <= 1
            or evidence.get("schema_version") != "application_service_status.v1" or evidence.get("configured") is not True
            or evidence.get("state") != "observation_unknown" or reason.get("code") != "live_probe_failed"
            or not match or match[2] != reason.get("message") or fence.get("schema") != "fullmag.api-runtime-failure-fence.v1"
            or fence.get("stage") != "runtime_supervision" or fence.get("api_pid") != process["api_pid"]
            or fence.get("reason") != cause or not isinstance(api_id, str)
            or any(instance != api_id for _, instance, _ in views.values())):
        raise ValueError("Process, supervision failure, API incarnation or admission fence differs")
    hs, _, health = views["health"]
    ss, _, session = views["session"]
    rs, _, runtime = views["runtime"]
    if (hs != 200 or health.get("status") != "degraded" or health.get("active_session") is not False
            or ss != 404 or session.get("code") != "not_found" or session.get("error") != "no active local live workspace"
            or rs != 200 or runtime.get("schema_version") != "application_service_status.v1"
            or runtime.get("configured") is not True or runtime.get("state") != "not_ready"
            or runtime.get("reason", {}).get("code") != "runtime_unavailable"):
        raise ValueError("Fenced API must report degraded health, no active session and closed runtime admission")


def check_idle_store(store, ledger, group_host_id):
    import os
    if (ledger.get("schema_version") != "host_resource_ledger.v4" or ledger.get("policy", {}).get("host_id") != group_host_id
            or ledger.get("reservations") != [] or ledger.get("pending_transactions", []) != []):
        raise ValueError("Private group ledger identity, pending transactions or reservations differ")
    for name in ("runs", "temp", "recovery"):
        path = store / name
        fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            with os.scandir(fd) as children:
                if next(children, None) is not None:
                    raise ValueError("Accepted store is not empty: " + name)
        finally:
            os.close(fd)


def check_owner(service, expected, durable, native, persisted, source_commit, source_snapshot):
    if (durable != expected or expected.get("build_commit") != source_commit
            or expected.get("build_snapshot") != source_snapshot):
        raise ValueError("Retained native owner differs from its durable pin or qualified package")
    for owner in (expected, native, persisted):
        service._validate_terminal_owner(owner, state="ready", name="fenced stop native owner")
        if service._owner_fingerprint(owner) != service._owner_fingerprint(expected):
            raise ValueError("Native service-status, persisted owner or scheduler identity changed")


def observe_backend(process_sha, fence_sha, config_sha, group_host_id, commit, snapshot):
    import contextlib
    import fcntl
    import hashlib
    import os
    from pathlib import Path
    import re
    import stat
    import sys
    sys.path.insert(0, "/opt/fullmag")
    import runtime_service as service

    def hashed(path, digest, label):
        raw = service._bounded_regular(path, label)
        if hashlib.sha256(raw).hexdigest() != digest:
            raise ValueError("Pinned bytes changed: " + label)
        return service._accepted_reattach_json(raw, label)

    paths = service.canonical_paths()
    process_path = service.process_receipt_path(paths)
    if (str(paths.store) != "/state/runs/docker-all/session-store"
            or str(process_path) != "/opt/fullmag/runtime-control/runtime-service/process-tree.json"
            or os.environ.get("FULLMAG_SESSION_STORAGE_PROFILE") != "linux-native-v1"
            or os.environ.get("FULLMAG_GROUP_LEDGER_HOST_ID") != group_host_id
            or os.environ.get("FULLMAG_HOST_LEDGER_PROFILE") != "group-ledger-v1"
            or os.environ.get("FULLMAG_HOST_LEDGER_ROOT") != "/host-ledger/ledger"):
        raise ValueError("Expected the retained Linux DEV session store and private group ledger")
    process = hashed(process_path, process_sha, "process receipt")
    fence_path = Path(process.get("api_failure_fence", ""))
    if (fence_path.parent != process_path.parent or not re.fullmatch(r"api-failure-[0-9a-f]{32}\.json", fence_path.name)
            or process.get("accepted_store") != str(paths.store)):
        raise ValueError("Retained process has no canonical API fence or accepted store")
    fence = hashed(fence_path, fence_sha, "API fence")
    service._accepted_reattach_api_id(fence.get("api_instance_id"), "fenced idle API")
    config = hashed(paths.config, config_sha, "native config")
    if (config.get("schema_version") != "runtime_service_config.v2" or config.get("store_root") != str(paths.store)
            or config.get("target_id") != "docker-all"):
        raise ValueError("Native config targets another store or runtime")

    views = {}
    for key, route in (("health", "/v2/platform/health"), ("session", "/v2/sessions/current/status"),
                       ("runtime", "/v2/platform/runtime-service")):
        status, headers, body = service._http_json(8081, route, timeout=5)
        views[key] = (status, service._single_header(headers, "x-fullmag-api-instance"), body)
    check_api(process, fence, views)

    expected = process["service_owner"]
    pin_path = service._owner_pin_path(paths, expected)
    durable = service._read_json(pin_path, "durable READY pin")
    native = service._service_status(paths)
    check_owner(service, expected, durable, native, service._read_ready_owner(paths), commit, snapshot)

    # Authenticate the API's actual fence, supervisor, and every live process before drain.
    api_pid = process["api_pid"]
    proc = Path("/proc")
    env_key = b"FULLMAG_API_RUNTIME_FAILURE_FENCE="
    env = [v for v in (proc / str(api_pid) / "environ").read_bytes().split(b"\0") if v.startswith(env_key)]
    if env != [env_key + os.fsencode(fence_path)]:
        raise ValueError("Live API uses a different admission fence")
    def proc_row(pid):
        root = proc / str(pid)
        tail = (root / "stat").read_text().rsplit(") ", 1)[1].split()
        return int(tail[1]), int(tail[19]), os.readlink(root / "exe"), (root / "cmdline").read_bytes().split(b"\0")[:-1]
    api = proc_row(api_pid)
    supervisor = proc_row(api[0])
    if (supervisor[0] != 1 or supervisor[3] != [b"/usr/local/bin/python3", b"/opt/fullmag/entrypoint.py"]
            or not api[2].endswith("/fullmag-api")):
        raise ValueError("API/supervisor ancestry differs")
    allowed = {1, api_pid, api[0], expected["pid"], *(child["pid"] for child in expected["children"])}
    stable = []
    for entry in proc.iterdir():
        if not entry.name.isdecimal() or int(entry.name) == os.getpid():
            continue
        pid = int(entry.name)
        try:
            ppid, start, exe, argv = proc_row(pid)
        except FileNotFoundError:
            continue
        if ppid == 0 and argv == [b"/usr/local/bin/python3", b"/opt/fullmag/healthcheck.py"]:
            continue
        if pid not in allowed:
            raise ValueError("An active worker or an unknown process is present")
        stable.append((pid, ppid, start, exe))
    if {row[0] for row in stable} != allowed or len(allowed) != 6:
        raise ValueError("Native process set changed")

    ledger = Path("/host-ledger/ledger")
    # The Ready service holds the private ledger writer lock for its lifetime.
    # Prove which authenticated process holds that exact inode and check its
    # published ledger while the API fence and empty accepted store are pinned.
    lock_path = ledger / "WRITER.lock"
    service._assert_no_links(lock_path, "group ledger writer lock")
    with contextlib.ExitStack() as locks:
        ledger_fd = os.open(lock_path, os.O_RDONLY | os.O_NOFOLLOW)
        locks.callback(os.close, ledger_fd)
        lock_stat = os.fstat(ledger_fd)
        if not stat.S_ISREG(lock_stat.st_mode) or lock_stat.st_nlink != 1:
            raise ValueError("Invalid group ledger lock inode")

        def ledger_owner():
            # The service can release the writer while idle. Keep a shared lock
            # whenever it is available, otherwise authenticate the current writer.
            try:
                fcntl.flock(ledger_fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
            except BlockingIOError:
                pass
            else:
                return
            owner_proc = proc / str(expected["pid"])
            device_inode = (
                f"{os.major(lock_stat.st_dev):02x}:{os.minor(lock_stat.st_dev):02x}:{lock_stat.st_ino}"
            )
            held = f"FLOCK ADVISORY WRITE {expected['pid']} {device_inode} 0 EOF"
            for fdinfo in (owner_proc / "fdinfo").iterdir():
                try:
                    descriptor = (owner_proc / "fd" / fdinfo.name).stat()
                    if (descriptor.st_dev, descriptor.st_ino) != (lock_stat.st_dev, lock_stat.st_ino):
                        continue
                    if any(line.startswith("lock:") and " ".join(line.split()[2:]) == held
                           for line in fdinfo.read_text().splitlines()):
                        return
                except FileNotFoundError:
                    continue
            raise ValueError("Authenticated native owner does not hold the group ledger writer lock")

        store_lock = paths.store / "WRITER.lock"
        service._assert_no_links(store_lock, "accepted-store writer lock")
        store_fd = os.open(store_lock, os.O_RDONLY | os.O_NOFOLLOW)
        locks.callback(os.close, store_fd)
        store_stat = os.fstat(store_fd)
        if not stat.S_ISREG(store_stat.st_mode) or store_stat.st_nlink != 1:
            raise ValueError("Invalid accepted-store lock inode")
        fcntl.flock(store_fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
        ledger_owner()
        ledger_doc = service._read_json(ledger / "HOST_RESOURCE_LEDGER.json", "group ledger")
        check_idle_store(paths.store, ledger_doc, group_host_id)
        ledger_owner()
        hashed(paths.config, config_sha, "native config")
        hashed(process_path, process_sha, "process receipt")
        hashed(fence_path, fence_sha, "API fence")
        check_owner(service, expected, service._read_json(pin_path, "durable READY pin"),
                    native, service._read_ready_owner(paths), commit, snapshot)
    return {"schema": "fullmag.fenced-idle-native-stop.v1", "process_sha256": process_sha,
            "fence_sha256": fence_sha, "config_sha256": config_sha, "group_host_id": group_host_id,
            "api_instance_id": fence["api_instance_id"], "api_pid": api_pid,
            "owner_sha256": hashlib.sha256(service._owner_fingerprint(native).encode()).hexdigest(),
            "process_inventory_sha256": hashlib.sha256(repr(sorted(stable)).encode()).hexdigest(),
            "health": {"status": "degraded", "active_session": False}}


def probe_script():
    return ("import json,sys\n" + "\n".join(inspect.getsource(fn)
            for fn in (check_api, check_idle_store, check_owner, observe_backend))
            + "\nprint(json.dumps(observe_backend(*sys.argv[1:])))")


def probe(control, args, previous, services, document, *, operation=None):
    import docker_group_ledger as ledger
    from docker_volume_dev import _retained_ledger_profile
    from docker_volume_stop_diagnostic import _port_matches
    from docker_volume_unclaimed_cancellation import _project_container_ids, _volume_consumer_ids

    current = authority(control, args, previous, services)
    _port_matches(document, args.port)
    backend = services["backend"]
    profile = _retained_ledger_profile(control, "development/attempts/" + args.attempt, document, backend["Image"])
    if profile["profile"] != ledger.PROFILE:
        raise BuildControlError("Fenced stop requires the retained private group ledger")
    attestation = ledger.validate_container(backend, profile, docker_text)
    if attestation != control.read("iteration/attempts/" + current["attempt"] + "/group-ledger-attestation.json"):
        raise BuildControlError("Live group ledger differs from the successful iteration")
    if operation is not None:
        allowed = {services["frontend"]["Id"], backend["Id"], operation["helper_container_id"]}
        if _project_container_ids(control.project) != allowed or _volume_consumer_ids(control.volume) != allowed:
            raise BuildControlError("Another group or private volume consumer is present")
    pins = args.fenced_idle_pins
    result = json.loads(docker_text("exec", backend["Id"], "/usr/local/bin/python3", "-I", "-B", "-c",
        probe_script(), *pins[3:], attestation["host_id"], current["source_commit"],
        current["source_snapshot_sha256"], timeout=45))
    if (result.get("schema") != "fullmag.fenced-idle-native-stop.v1"
            or (result.get("process_sha256"), result.get("fence_sha256"), result.get("config_sha256")) != tuple(pins[3:])):
        raise BuildControlError("Live fenced idle-native proof differs from immutable pins")
    return result


def validate_drain(original_raw, drained):
    from docker_volume_stop_failed import _owner_identity_key
    original = json.loads(original_raw)
    terminal = drained.get("terminal_service_owner")
    if (drained.get("state") != "drained" or type(drained.get("api_exit_code")) is not int
            or drained["api_exit_code"] not in (0, -15) or not isinstance(terminal, dict)
            or terminal.get("state") != "drained" or any(c.get("status") != "exited_success"
                for c in terminal.get("children", []))
            or _owner_identity_key(terminal, "drained owner") != _owner_identity_key(original["service_owner"], "pinned owner")
            or original != {**{k: v for k, v in drained.items() if k not in ("api_exit_code", "terminal_service_owner")},
                            "state": original["state"]}):
        raise BuildControlError("Authenticated drain differs from the original fenced API and native owner")


def _service_state(original, current):
    if (any(original.get(key) != current.get(key) for key in ("Id", "Image", "Config", "HostConfig", "Mounts"))
            or original["State"]["StartedAt"] != current["State"]["StartedAt"]
            or current["State"].get("Restarting") is not False
            or current["State"].get("Paused") is not False
            or current["State"].get("OOMKilled") is not False):
        raise BuildControlError("Fenced stop container configuration or incarnation changed")
    return current["State"]


def _signal_and_wait(original, observe, *, expected_exit):
    import time

    state = _service_state(original, observe())
    if state.get("Running") is not True:
        raise BuildControlError("Fenced stop service ceased running before SIGTERM")
    identifier = original["Id"]
    if docker_text("kill", "--signal", "TERM", identifier, timeout=10).strip() != identifier:
        raise BuildControlError("Docker did not acknowledge SIGTERM for the exact container")
    deadline = time.monotonic() + 60
    while True:
        state = _service_state(original, observe())
        if state.get("Running") is False:
            if state.get("Status") != "exited" or state.get("ExitCode") != expected_exit:
                raise BuildControlError("Fenced stop did not observe the expected graceful exit")
            return state
        if time.monotonic() >= deadline:
            raise BuildControlError("Fenced stop timed out waiting for SIGTERM")
        time.sleep(0.25)


def stop_fenced_group(control, args, previous, services, document):
    from docker_volume_dev import _assert_private_restart_network
    from docker_volume_stop_unadmitted import _preflight_terminal_process_receipt, _read_terminal_process_receipt

    ids = {service: info["Id"] for service, info in services.items()}

    def observe(service):
        rows = json.loads(docker_text("inspect", ids[service], timeout=10))
        if not isinstance(rows, list) or len(rows) != 1:
            raise BuildControlError("Cannot observe the exact fenced service container")
        _service_state(services[service], rows[0])
        return rows[0]

    _assert_private_restart_network(services, ids, control.project)
    _preflight_terminal_process_receipt(services["backend"], control)
    before = probe(control, args, previous, services, document)
    if args.preview_fenced_idle:
        return before
    inputs = {
        "attempt": args.attempt, "source_root": str(args.source_root),
        "config_sha256": args.config_sha256, "fenced_idle_pins": args.fenced_idle_pins,
        "backend_container": ids["backend"], "frontend_container": ids["frontend"],
    }
    # Keep the qualified iteration current until a normal managed restart.
    # An unknown stop outcome retains the group operation lease.
    with control.operation("stop-fenced-idle", inputs) as operation:
        fresh = {service: observe(service) for service in ids}
        _assert_private_restart_network(fresh, ids, control.project)
        if probe(control, args, previous, fresh, document, operation=operation) != before:
            raise BuildControlError("Fenced stop proof changed under the group lease")
        original = control.read_bytes("runtime-control/runtime-service/process-tree.json")
        if hashlib.sha256(original).hexdigest() != before["process_sha256"]:
            raise BuildControlError("Fenced process receipt changed before archival")
        control.write(operation["root"] + "/preflight.json", before)
        control.write_bytes(operation["root"] + "/fenced-process.json", original)
        operation["daemon_pending"] = True
        operation["receipt"]["sigterm_planned"] = ids["backend"]
        control.write(operation["root"] + "/receipt.json", operation["receipt"])
        backend_state = _signal_and_wait(fresh["backend"], lambda: observe("backend"), expected_exit=1)
        drained_raw, drained = _read_terminal_process_receipt(observe("backend"), control)
        validate_drain(original, drained)
        control.write_bytes(operation["root"] + "/backend-drain.json", drained_raw)
        operation["receipt"]["native_drain_authenticated"] = True
        operation["receipt"]["sigterm_planned"] = ids["frontend"]
        control.write(operation["root"] + "/receipt.json", operation["receipt"])
        _signal_and_wait(fresh["frontend"], lambda: observe("frontend"), expected_exit=0)
        control.write(operation["root"] + "/stopped-services.json", {service: observe(service) for service in ids})
        operation["receipt"].update(
            state="succeeded", backend_exit_code=backend_state["ExitCode"],
            process_receipt_sha256=hashlib.sha256(drained_raw).hexdigest(),
        )
        operation["daemon_pending"] = False
