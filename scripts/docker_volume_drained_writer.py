"""Correlate a post-drain private ledger writer with the same retired session writer."""

from __future__ import annotations

import base64
import hashlib
from datetime import datetime
from pathlib import Path
import re
import shlex

from docker_build_control import BuildControlError, bounded_capture, canonical, docker_capture
import docker_volume_preowner_drained as base

VARIANT = "post-drain-foreign-writer"
SCHEMA = "fullmag.docker-post-drain-writer-stop.v1"
REFUSAL = "foreign-host writer record requires controlled recovery; refusing PID/age based takeover"


def require(condition, message):
    if not condition:
        raise BuildControlError("Post-drain ledger writer: " + message)


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def validate_writer(*, writer_raw, store, owner, old_host, current_host, writer_pin,
                    reservations, requested, policy):
    writer = base._json(writer_raw, "private ledger writer")
    require(digest(writer_raw) == writer_pin, "writer bytes differ from the operator pin")
    require(writer.get("schema") == store.get("schema") == "fullmag.writer.v1"
            and writer.get("released") is False and store.get("released") is True
            and owner.get("state") == "drained" and old_host != current_host
            and writer.get("host") == store.get("host") == owner.get("host") == old_host
            and type(writer.get("pid")) is int and writer["pid"] > 0
            and writer["pid"] == store.get("pid") == owner.get("pid")
            and isinstance(writer.get("process_start_token"), str) and writer["process_start_token"]
            and writer["process_start_token"] == store.get("process_start_token")
            and writer.get("token") != store.get("token"),
            "released session guard and stranded ledger guard do not identify the same retired process")
    def instant(record, field):
        value = record.get(field)
        stamp = re.fullmatch(r"(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(?:\.(\d{1,9}))?Z", value or "")
        require(stamp is not None, "missing UTC timestamp " + field)
        return datetime.strptime(stamp[1], "%Y-%m-%dT%H:%M:%S"), int((stamp[2] or "").ljust(9, "0"))
    require(instant(store, "acquired_at") <= instant(owner, "heartbeat_at")
            <= instant(store, "heartbeat_at") < instant(writer, "acquired_at")
            and writer["acquired_at"] == writer["heartbeat_at"],
            "ledger guard was not acquired after the final session transaction")
    require(reservations == [] and isinstance(policy, dict) and policy and requested == policy,
            "requested policy differs or the ledger has reservations")


# Observe the mounted historical and current stores plus the private ledger under their
# native file-description locks. All three mounts are read-only and no lock file is created.
LOCKED_PROBE = r'''import base64,fcntl,hashlib,json,os,pathlib,stat
from contextlib import ExitStack
from pathlib import Path
ledger=Path("/host-ledger/ledger")
native=Path("/control/runtime-control/runtime-services")
old=Path("/previous-state/runs/docker-all/session-store")
new=Path("/state/runs/docker-all/session-store")
def ident(st): return [st.st_dev,st.st_ino]
def regular(p):
 if p.resolve(strict=True)!=p: raise RuntimeError("linked record "+str(p))
 fd=os.open(p,os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK)
 f=os.fdopen(fd,"rb")
 if not stat.S_ISREG(os.fstat(fd).st_mode) or os.fstat(fd).st_nlink!=1:
  f.close(); raise RuntimeError("not a single regular record "+str(p))
 return f
def read(p):
 with regular(p) as f:
  before=os.fstat(f.fileno()); raw=f.read(8388609); after=os.fstat(f.fileno()); linked=p.stat()
  def stamp(st): return [st.st_dev,st.st_ino,st.st_size,st.st_mtime_ns,st.st_ctime_ns]
  if len(raw)>8388608 or len(raw)!=before.st_size or stamp(before)!=stamp(after) or stamp(after)!=stamp(linked):
   raise RuntimeError("changing or unbounded record "+str(p))
  return raw
with ExitStack() as stack:
 locks={}
 for root,name,rel in [(ledger,"ledger_writer","WRITER.lock"),(ledger,"inventory","HOST_INVENTORY_OWNER.lock"),
                       (old,"previous_session","WRITER.lock"),(new,"current_session","WRITER.lock"),
                       (native,"native_owner","OWNER.lock"),(native,"launch","LAUNCH.lock"),
                       (native,"startup","STARTUP-GATE.lock")]:
  p=root/rel; f=stack.enter_context(regular(p)); fcntl.flock(f,fcntl.LOCK_EX|fcntl.LOCK_NB)
  if ident(os.fstat(f.fileno()))!=ident(p.stat()): raise RuntimeError("lock inode drift")
  locks[name]=ident(p.stat())
 for store in [old,new]:
  runs=store/"runs"
  if runs.resolve(strict=True)!=runs or not runs.is_dir() or any(runs.iterdir()):
   raise RuntimeError("retained store has a run or invalid roots")
 paths={"writer":ledger/"WRITER.owner.json","ledger":ledger/"HOST_RESOURCE_LEDGER.json",
        "inventory":ledger/"HOST_INVENTORY_OWNER.json","previous_store":old/"WRITER.owner.json",
        "current_store":new/"WRITER.owner.json"}
 raw={k:read(p) for k,p in paths.items()}
 if any(read(p)!=raw[k] for k,p in paths.items()): raise RuntimeError("evidence drift under native locks")
 report={"hashes":{k:hashlib.sha256(v).hexdigest() for k,v in raw.items()},"locks":locks,
         "writer_raw":base64.b64encode(raw["writer"]).decode(),"previous_store":json.loads(raw["previous_store"]),
         "current_store":json.loads(raw["current_store"]),"ledger":json.loads(raw["ledger"])}
 print(json.dumps(report,separators=(",",":")))
'''


def locked_state(control, backend, previous_state, owner, old_host, requested, writer_pin):
    from docker_volume_linux_supervision_stop import readonly_mount
    command = base._python_helper_args(control, "python3 -I -B -c " + shlex.quote(LOCKED_PROBE), backend["Image"])
    index = command.index("--entrypoint")
    require("," not in previous_state, "unsupported previous-state mount path")
    command[index:index] = ["--mount", readonly_mount(backend, "/host-ledger"),
                            "--mount", readonly_mount(backend, "/state"),
                            "--mount", "type=bind,src=" + previous_state + ",dst=/previous-state,readonly"]
    outcome = bounded_capture(command, data=b"", timeout=60, maximum=8 * 1024 * 1024)
    require(outcome.returncode == 0, "native ledger/store observation failed: " +
            outcome.stderr.decode("utf-8", "replace")[-1200:])
    result = base._json(outcome.stdout, "native ledger/store observation")
    require(result["ledger"].get("schema_version") == "host_resource_ledger.v4"
            and result["current_store"].get("schema") == "fullmag.writer.v1"
            and result["current_store"].get("released") is True, "current session writer is not released")
    validate_writer(writer_raw=base64.b64decode(result["writer_raw"], validate=True),
                    store=result["previous_store"], owner=owner, old_host=old_host,
                    current_host=backend["Config"]["Hostname"], writer_pin=writer_pin,
                    requested=requested, policy=result["ledger"]["policy"],
                    reservations=result["ledger"]["reservations"])
    return {"hashes": result["hashes"], "locks": result["locks"]}


def private_mounts(control, compose):
    result = {}
    for target, subpath in {"/opt/fullmag/control": "", "/host-ledger": "private/ledger",
                            "/opt/fullmag/runtime-control": "runtime-control"}.items():
        rows = [m for m in compose["services"]["backend"]["volumes"] if m.get("target") == target]
        require(len(rows) == 1 and rows[0].get("type") == "volume", "missing managed mount " + target)
        mount = rows[0]
        require(compose["volumes"][mount["source"]].get("name") == control.volume
                and mount.get("volume", {}).get("subpath", "") == subpath, "foreign mount " + target)
        result[target] = (control.volume, subpath)
    return result


def collect(control, args):
    from docker_volume_cold_budget_restore import _history
    from docker_volume_fresh_runtime import _assert_exact_absence
    from docker_volume_resumed_budget_proof import validate_idle_stop_snapshot
    from docker_volume_stop_preowner_policy import container_pin
    ids = (args.attempt, args.drain_attempt, args.recreate_attempt)
    require(all(base.ATTEMPT.fullmatch(v or "") for v in ids)
            and base.SHA.fullmatch(args.writer_owner_sha256 or "") and control.namespace == "",
            "expected complete root-namespace predecessor and writer pins")
    pins = {}
    def record(path, *, canonical_record=True):
        raw, value, sha = base._record(control, path, canonical_record=canonical_record)
        pins[path] = sha
        return raw, value
    def terminal(phase, token):
        root = phase + "/attempts/" + token
        raw, value = record(root + "/terminal.json")
        require(record(root + "/receipt.json")[0] == raw and value.get("phase") == phase
                and value.get("schema") == "fullmag.docker-build-operation.v1" and value.get("attempt") == token
                and value.get("compose_project") == control.project and value.get("control_volume") == control.volume
                and value.get("control_namespace", "") == control.namespace, "terminal scope differs: " + phase)
        return root, value
    root, parent = terminal("development", args.attempt)
    _, document = record(root + "/compose.json")
    require(record("development/current.json")[1] == parent and parent.get("state") == "failed-confirmed"
            and parent["inputs"].get("source_root") == str(args.source_root) == control.identity["source_root"]
            and parent.get("ledger_profile") == "group-ledger-v1"
            and parent["config_sha256"] == digest(canonical(document)) == args.config_sha256
            and parent["backend_container"] == args.backend_container_id and parent["inputs"]["image_id"] == args.image_id
            and document["services"]["backend"]["environment"].get("FULLMAG_STARTUP_ENABLED") != "1",
            "current development is not the selected failed, unactivated group")
    group = parent["worker_cgroup"]
    require(group.get("state") == "ready" and group.get("container_id") == args.backend_container_id
            and group.get("image_id") == args.image_id and group.get("compose_project") == control.project,
            "current worker cgroup differs")
    pair_ids, pair = base._containers(control, control.identity, parent, document,
                                      args.backend_container_id, args.image_id, running=True)
    base._assert_group_inventory(control, pair_ids["backend"], pair_ids["frontend"])
    probe = docker_capture("exec", args.backend_container_id, "python3", "-I", "-B", "-c",
                           base._COLD_PROBE, VARIANT, timeout=35)
    guest = base._json(probe.stdout, "cold diagnostic API")
    require(guest.get("probe_present") is True and guest.get("current_owner_pids_absent") is True
            and guest.get("active_session") is False and guest.get("health_state") == "degraded"
            and guest.get("current_status") == 503
            and guest["failure_reason"].rstrip().endswith(": " + REFUSAL)
            and parent["error"] == "Runtime startup failed; diagnostic API retained: " + guest["failure_reason"].strip(),
            "development failure differs from the exact live diagnostic API")
    ir, iteration = terminal("iteration", args.drain_attempt)
    previous_id = iteration["inputs"].get("attempt")
    require(base.ATTEMPT.fullmatch(previous_id or ""), "invalid previous development identity")
    pr, previous = terminal("development", previous_id)
    _, original_compose = record(pr + "/compose.json")
    rr, removal = terminal("recreate-services", args.recreate_attempt)
    _, retained = record(rr + "/retained-containers.json")
    snap_raw, stopped = record(ir + "/idle-stop-containers.json")
    ordered = [retained[role]["Id"] for role in ("backend", "frontend")]
    require(previous.get("state") == "succeeded" and previous.get("ledger_profile") == "group-ledger-v1"
            and previous["inputs"].get("source_root") == parent["inputs"]["source_root"]
            and private_mounts(control, original_compose) == private_mounts(control, document)
            and previous["config_sha256"] == digest(canonical(original_compose)) == iteration["config_sha256"]
            and previous["config_sha256"] == removal["inputs"].get("config_sha256")
            and removal["inputs"].get("attempt") == previous_id
            and removal.get("state") == "succeeded" and removal.get("fresh_state") is False
            and previous["state_root"] == iteration["state_root"] == removal["previous_state_root"]
            and previous["state_root"] != parent["state_root"]
            and Path(previous["state_root"]).parent == Path(parent["state_root"]).parent
            and iteration["finished_at"] < removal["started_at"] < removal["finished_at"] < parent["started_at"]
            and removal.get("removed_containers") == ordered and len(set(ordered + list(pair_ids.values()))) == 4
            and iteration.get("idle_stop_containers_sha256") == digest(snap_raw),
            "previous drain, retained private volumes or exact service retirement differs")
    for role, old_id in zip(("backend", "frontend"), ordered):
        require(base.CONTAINER.fullmatch(old_id) and previous[role + "_container"] == old_id,
                "previous admitted service identity differs")
        _assert_exact_absence(old_id, role)
    validate_idle_stop_snapshot(iteration, retained, stopped)
    history = _history(control, previous, args.drain_attempt, guest)
    pins.update(history["control_hashes"])
    for key, path in (("process_tree_sha256", "runtime-control/runtime-service/process-tree.json"),
                      ("native_config_sha256", "runtime-control/runtime-service/docker-all.json"),
                      ("owner_sha256", "runtime-control/runtime-services/OWNER.json")):
        require(pins[path] == guest[key], "live diagnostic no longer sees the authenticated native drain")
    _, owner = record("runtime-control/runtime-services/OWNER.json", canonical_record=False)
    old_host = retained["backend"]["Config"]["Hostname"]
    require(guest["requested_policy"] == history["native_policy"], "historical native policy differs")
    state = locked_state(control, pair["backend"], previous["state_root"], owner, old_host,
                         guest["requested_policy"], args.writer_owner_sha256)
    require(state["hashes"]["writer"] == args.writer_owner_sha256, "locked writer digest differs")
    released = base._released(control, pair["backend"])
    run_pins = base._run_pins(control, pair["backend"])
    require(released.get("active_count") == 0 and not released.get("leases") and not run_pins,
            "current store has execution or leases")
    guest["control_hashes"] = pins
    return {"schema": SCHEMA, "source_root": str(args.source_root), "compose_project": control.project,
            "control_volume": control.volume, "development_attempt": args.attempt, "config_sha256": args.config_sha256,
            "old_state": previous["state_root"], "old_host": old_host, "writer_sha256": args.writer_owner_sha256,
            "backend": container_pin(pair["backend"]), "frontend": container_pin(pair["frontend"]),
            "guest": guest, "locked_state": state, "released": released, "run_pins": run_pins,
            "controller_sha256": digest(Path(__file__).read_bytes())}, pair["backend"], pair["frontend"]


def verify_preserved(control, plan, backend):
    require(plan.get("schema") == SCHEMA, "unknown stop proof")
    guest = plan["guest"]
    for path, pin in guest["control_hashes"].items():
        require(digest(control.read_bytes(path)) == pin, "preserved control record changed: " + path)
    _, owner = base._read(control, "runtime-control/runtime-services/OWNER.json")
    require(locked_state(control, backend, plan["old_state"], owner, plan["old_host"],
                         guest["requested_policy"], plan["writer_sha256"]) == plan["locked_state"],
            "native lock inodes or source bytes changed before archival")


def verify_retirement(control, args, pair):
    from docker_volume_stop_preowner_policy import container_pin
    pin = getattr(args, "drained_writer_stop_sha256", None)
    if pin is None:
        return None
    require(base.SHA.fullmatch(pin), "invalid stop receipt pin")
    backend, frontend = pair["backend"], pair["frontend"]
    path = "verification/drained-writer-stop-" + backend["Id"] + ".json"
    _, journal, _ = base._record(control, path, expected=pin, canonical_record=True)
    root = journal.get("operation_root", "")
    require(re.fullmatch(r"drained-writer-stop/attempts/[0-9a-f]{32}", root)
            and journal.get("state") == "stopped-confirmed" and journal.get("data_preserved") is True,
            "incomplete diagnostic stop")
    _, op, _ = base._record(control, root + "/terminal.json", canonical_record=True)
    plan = journal["plan"]
    require(op["state"] == "succeeded" and op["phase"] == "drained-writer-stop"
            and op["result"]["journal_path"] == path and op["result"]["journal_sha256"] == pin
            and plan["source_root"] == control.identity["source_root"]
            and plan["compose_project"] == control.project and plan["control_volume"] == control.volume
            and plan["development_attempt"] == args.attempt and plan["config_sha256"] == args.config_sha256
            and journal["plan_sha256"] == digest(canonical(plan))
            and plan["backend"] == container_pin(backend) and plan["frontend"] == container_pin(frontend),
            "stopped service incarnation or archived observation differs")
    base._assert_group_inventory(control, backend["Id"], frontend["Id"])
    verify_preserved(control, plan, backend)
    return {"stop_attempt": op["attempt"], "journal_sha256": pin, "writer_sha256": plan["writer_sha256"],
            "ledger_sha256": plan["locked_state"]["hashes"]["ledger"],
            "inventory_sha256": plan["locked_state"]["hashes"]["inventory"],
            "native_owner_sha256": plan["guest"]["owner_sha256"],
            "native_process_sha256": plan["guest"]["process_tree_sha256"]}


def verify_archive(control, token, proof):
    require(base.ATTEMPT.fullmatch(token or ""), "invalid managed archive token")
    root = "runtime-archives/" + token + "/"
    records = {"group-ledger/WRITER.owner.json": "writer_sha256",
               "group-ledger/HOST_RESOURCE_LEDGER.json": "ledger_sha256",
               "group-ledger/HOST_INVENTORY_OWNER.json": "inventory_sha256",
               "runtime-services/OWNER.json": "native_owner_sha256",
               "runtime-service/process-tree.json": "native_process_sha256"}
    for path, key in records.items():
        require(digest(control.read_bytes(root + path)) == proof[key], "archived bytes differ: " + path)
