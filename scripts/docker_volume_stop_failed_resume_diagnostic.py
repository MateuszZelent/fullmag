"""Stop an idle, startup-fenced failed-resume diagnostic DEV container pair."""
from __future__ import annotations

import argparse
from collections.abc import Mapping
import copy
import hashlib
import json
from pathlib import Path
import re
import subprocess
import time
import uuid

from docker_build_control import (
    BuildControl,
    BuildControlError,
    canonical,
    compose_capture,
    docker_capture,
    toolchain_configuration,
)
from docker_compose_identity import validate_source_labels
from docker_dev_host import require_host
from docker_dev_recovery_build import inspect_one, validate_backend
from docker_volume_failed_diagnostic_quarantine import (
    RESUME_DIAGNOSTIC_ERROR_PREFIX,
    _inspect_empty_store,
)
from docker_volume_reconcile import (
    STOP_FAILED_RESUME_COMPLETION_SCHEMA,
    claim_script,
    fingerprint,
    write_immutable,
)
from docker_volume_unclaimed_cancellation import _project_container_ids, _volume_consumer_ids
import fullmag_storage as storage


SCHEMA = "fullmag.docker-failed-resume-diagnostic-stop.v1"
GUEST_PROBE_SCHEMA = "fullmag.docker-failed-resume-diagnostic-guest.v1"
ATTEMPT_RE = re.compile(r"[0-9a-f]{32}\Z")
SHA256_RE = re.compile(r"[0-9a-f]{64}\Z")
# Graceful SIGTERM of a startup-fenced failed-diagnostic backend returns 1 (entrypoint.py).
ALLOWED_STOPPED_EXIT_CODES = frozenset({0, 1, 143})
ALLOWED_STOPPED_EXIT_CODES_BY_SERVICE = {
    "backend": frozenset({0, 1, 143}),
    "frontend": frozenset({0, 143}),
}

_GUEST_PROBE = r'''import hashlib,json,os,pathlib,re,sys,urllib.error,urllib.request,uuid
sys.path.insert(0,"/opt/fullmag")
import runtime_service as runtime
paths=runtime.canonical_paths()

def read(path,label,maximum=1024*1024):
    first=runtime._bounded_regular(path,label,maximum)
    if first!=runtime._bounded_regular(path,label,maximum):
        raise RuntimeError(label+" changed during inspection")
    return first

def unique(pairs):
    result={}
    for key,value in pairs:
        if key in result: raise RuntimeError("duplicate JSON key")
        result[key]=value
    return result

def obj(raw):
    value=json.loads(raw,object_pairs_hook=unique)
    if not isinstance(value,dict): raise RuntimeError("expected a JSON object")
    return value

def sha(raw): return hashlib.sha256(raw).hexdigest()

def proc(pid):
    root=pathlib.Path("/proc")/str(pid)
    stat=(root/"stat").read_text().rsplit(")",1)[1].split()
    with (root/"cmdline").open("rb") as stream: raw=stream.read(65537)
    if len(raw)>65536: raise RuntimeError("process command exceeds bound")
    return {"pid":pid,"ppid":int(stat[1]),"start_ticks":int(stat[19]),
            "exe":os.readlink(root/"exe"),
            "argv":[value.decode("utf-8") for value in raw.split(b"\0") if value]}

rows=[]
for path in pathlib.Path("/proc").iterdir():
    if path.name.isdigit():
        try: rows.append(proc(int(path.name)))
        except FileNotFoundError: pass
if len(rows)>256: raise RuntimeError("process inventory exceeds bound")
by_pid={row["pid"]:row for row in rows}
init=by_pid.get(1)
supervisors=[row for row in rows if "/opt/fullmag/entrypoint.py" in row["argv"]]
apis=[row for row in rows if row["exe"].endswith("/fullmag-api")]
if (not init or pathlib.Path(init["exe"]).name not in {"docker-init","tini"}
        or len(supervisors)!=1 or len(apis)!=1):
    raise RuntimeError("startup diagnostic process tree is missing or ambiguous")
supervisor=supervisors[0];api_proc=apis[0];api_pid=api_proc["pid"]
if (supervisor["ppid"]!=1 or not pathlib.Path(supervisor["exe"]).name.startswith("python3")
        or api_proc["ppid"]!=supervisor["pid"]
        or set(by_pid)!={1,supervisor["pid"],api_pid,os.getpid()}):
    raise RuntimeError("unexpected process or parent in startup diagnostic namespace")
with (pathlib.Path("/proc")/str(api_pid)/"environ").open("rb") as stream:
    environment=stream.read(1024*1024+1)
if len(environment)>1024*1024: raise RuntimeError("API environment exceeds bound")
values=[item.split(b"=",1)[1].decode() for item in environment.split(b"\0")
        if item.startswith(b"FULLMAG_API_RUNTIME_FAILURE_FENCE=")]
if len(values)!=1: raise RuntimeError("API does not pin one failure fence")
fence_path=pathlib.Path(values[0]);parent=runtime.process_receipt_path(paths).parent
if (fence_path.parent!=parent or re.fullmatch(r"api-failure-[0-9a-f]{32}\.json",fence_path.name) is None):
    raise RuntimeError("API startup fence is outside its canonical namespace")
fence_raw=read(fence_path,"startup failure fence",256*1024);fence=obj(fence_raw)
if (fence.get("schema")!="fullmag.api-runtime-failure-fence.v1"
        or fence.get("stage")!="runtime_startup"
        or fence.get("api_pid")!=api_pid
        or not isinstance(fence.get("reason"),str) or not 0<len(fence["reason"])<=4096):
    raise RuntimeError("failure fence does not identify this startup-only API")
config_raw=read(paths.config,"runtime configuration",256*1024);config=obj(config_raw)
if (config.get("schema_version")!="runtime_service_config.v2"
        or config.get("target_id")!="docker-all" or pathlib.Path(config["store_root"])!=paths.store):
    raise RuntimeError("unexpected managed runtime configuration")
owner_path=paths.store/"runtime-services/OWNER.json"
owner_raw=read(owner_path,"historical owner",256*1024);owner=obj(owner_raw)
history_path=runtime.process_receipt_path(paths);history_raw=read(history_path,"historical process receipt")
runtime._validate_terminal_owner(owner,state="failed",name="historical Failed owner",allowed_child_statuses=("exited_success","exited_failure"))
owner_pids=[owner["pid"],*(child["pid"] for child in owner["children"])]
if any(type(pid) is not int or pid<=0 or pathlib.Path("/proc",str(pid)).exists() for pid in owner_pids):
    raise RuntimeError("historical owner or scheduler process is still present")
ledger_root=pathlib.Path(config["host_execution"]["ledger_root"])
ledger_path=ledger_root/"HOST_RESOURCE_LEDGER.json";ledger_raw=read(ledger_path,"host ledger",4*1024*1024);ledger=obj(ledger_raw)
if ledger.get("schema_version")!="host_resource_ledger.v4": raise RuntimeError("unsupported ledger schema")
if any(item.get("state")!="released" for item in ledger["reservations"]):
    raise RuntimeError("active or ambiguous host reservation remains")
lease_digests={}
for path in sorted((paths.store/"runs").glob("*/resource_leases/*/*.json")):
    if len(lease_digests)>=10000: raise RuntimeError("lease inventory exceeds bound")
    raw=read(path,"local resource lease",256*1024);lease=obj(raw)
    if lease.get("schema_version")!="resource_lease.v1" or lease.get("state")!="released" or not lease.get("released_at"):
        raise RuntimeError("active or unconfirmed local lease remains")
    lease_digests[str(path.relative_to(paths.store))]=sha(raw)
provenance_raw=read(paths.provenance,"build provenance",256*1024);provenance=obj(provenance_raw)
snapshot=provenance["native_source_identity"]["source_snapshot_sha256"];commit=provenance["commit"]
instance=None
def api(path,expected,maximum=256*1024):
    global instance
    try: response=urllib.request.urlopen("http://127.0.0.1:8081"+path,timeout=10)
    except urllib.error.HTTPError as error: response=error
    with response:
        raw=response.read(maximum+1)
        observed=response.headers.get("x-fullmag-api-instance")
        if instance is None:
            if path!="/v2/platform/health" or not observed or str(uuid.UUID(observed))!=observed:
                raise RuntimeError("initial API incarnation header is missing or malformed")
            instance=observed
        if len(raw)>maximum or response.code!=expected or observed!=instance:
            raise RuntimeError("API identity/status/read bound differs for "+path)
        return obj(raw)
health=api("/v2/platform/health",200)
if "api_instance_id" in fence and fence["api_instance_id"]!=instance:
    raise RuntimeError("API fence instance differs from live headers")
if health.get("status")!="degraded" or health.get("active_session") is not False:
    raise RuntimeError("API is not an empty execution-fenced diagnostic instance")
build=api("/v2/platform/openapi.json",200,4*1024*1024).get("x-fullmag-build-identity",{})
if build.get("git_commit")!=commit or build.get("source_snapshot_sha256")!=snapshot:
    raise RuntimeError("API build identity differs from published package")
rt_status=api("/v2/platform/runtime-service",200)
if (rt_status.get("schema_version")!="application_service_status.v1" or rt_status.get("configured") is not True
        or rt_status.get("state")!="failed" or rt_status.get("reason",{}).get("code")!="owner_failed"):
    raise RuntimeError("runtime-service endpoint does not report failed startup owner")
if api("/v2/sessions/current/status",404).get("code")!="not_found":
    raise RuntimeError("current-session status is unexpectedly active")
if (proc(api_pid)!=api_proc or proc(supervisor["pid"])!=supervisor
        or read(owner_path,"historical owner",256*1024)!=owner_raw
        or read(paths.config,"runtime configuration",256*1024)!=config_raw
        or read(fence_path,"startup failure fence",256*1024)!=fence_raw
        or read(ledger_path,"host ledger",4*1024*1024)!=ledger_raw
        or read(history_path,"historical process receipt")!=history_raw):
    raise RuntimeError("startup diagnostic identity changed during inspection")
print(json.dumps({"schema":''' + repr(GUEST_PROBE_SCHEMA) + r''',
    "api":api_proc,"supervisor":supervisor,"api_instance_id":instance,
    "fence_path":str(fence_path),"fence_sha256":sha(fence_raw),"fence":fence,
    "owner_sha256":sha(owner_raw),"owner":owner,"runtime_config_sha256":sha(config_raw),
    "historical_process_receipt_sha256":sha(history_raw),
    "ledger_sha256":sha(ledger_raw),"local_lease_digests":lease_digests,
    "provenance_sha256":sha(provenance_raw),"build_commit":commit,"build_snapshot":snapshot,
    "active_reservations":0,"active_local_leases":0,"runtime_service_state":rt_status.get("state"),
    "owner_pids_absent":sorted(owner_pids)},sort_keys=True))
'''


def _capture_guest_probe(backend_id: str) -> dict[str, object]:
    result = docker_capture("exec", backend_id, "/usr/local/bin/python3", "-B", "-c", _GUEST_PROBE, timeout=60)
    guest = json.loads(result.stdout)
    _require(
        isinstance(guest, dict)
        and guest.get("schema") == GUEST_PROBE_SCHEMA
        and guest.get("owner", {}).get("state") == "failed",
        "Unexpected failed-resume diagnostic guest probe result",
    )
    return guest


def _sha(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()


def _require(condition: object, message: str) -> None:
    if not condition:
        raise BuildControlError("Failed-resume diagnostic stop: " + message)


def _single_compose_id(document: Mapping[str, object], service: str) -> str:
    rows = [
        line.strip()
        for line in compose_capture(document, "ps", "--all", "--quiet", service)
        .decode("utf-8", "strict")
        .splitlines()
        if line.strip()
    ]
    _require(
        len(rows) == 1 and SHA256_RE.fullmatch(rows[0]) is not None,
        "Compose did not identify one exact " + service + " container",
    )
    return rows[0]


def validate_failed_resume_diagnostic(
    development_terminal: Mapping[str, object],
    resume_terminal: Mapping[str, object],
    compose_doc: Mapping[str, object],
    process_failure: Mapping[str, object],
    process_tree: Mapping[str, object],
    *,
    attempt: str,
    resume_attempt: str,
    config_sha256: str,
    project: str,
    volume: str,
    source: str,
) -> dict[str, object]:
    """Verify failed-resume terminal, parent development receipt, Compose, and process pins."""
    _require(
        isinstance(development_terminal, Mapping)
        and development_terminal.get("schema") == "fullmag.docker-build-operation.v1"
        and development_terminal.get("phase") == "development"
        and development_terminal.get("state") in {"succeeded", "failed-confirmed"}
        and development_terminal.get("attempt") == attempt
        and development_terminal.get("compose_project") == project
        and development_terminal.get("control_volume") == volume
        and development_terminal.get("config_sha256") in (None, config_sha256)
        and isinstance(development_terminal.get("inputs"), Mapping)
        and development_terminal["inputs"].get("source_root") == source,
        "Parent development receipt differs from the failed resume",
    )
    _require(
        isinstance(compose_doc, Mapping)
        and compose_doc.get("name") == project
        and isinstance(compose_doc.get("services"), Mapping)
        and set(compose_doc["services"]) == {"backend", "frontend"}
        and _sha(canonical(compose_doc)) == config_sha256,
        "Retained Compose configuration digest or services differ",
    )
    resume_inputs = resume_terminal.get("inputs") if isinstance(resume_terminal, Mapping) else None
    backend_id = resume_terminal.get("backend_container") if isinstance(resume_terminal, Mapping) else None
    frontend_id = resume_terminal.get("frontend_container") if isinstance(resume_terminal, Mapping) else None
    image_id = resume_inputs.get("image_id") if isinstance(resume_inputs, Mapping) else None
    error_text = resume_terminal.get("error") if isinstance(resume_terminal, Mapping) else None
    _require(
        isinstance(resume_terminal, Mapping)
        and resume_terminal.get("schema") == "fullmag.docker-build-operation.v1"
        and resume_terminal.get("phase") == "resume"
        and resume_terminal.get("state") == "failed-confirmed"
        and resume_terminal.get("attempt") == resume_attempt
        and resume_terminal.get("compose_project") == project
        and resume_terminal.get("control_volume") == volume
        and resume_terminal.get("config_sha256") == config_sha256
        and resume_terminal.get("state_root") == development_terminal.get("state_root")
        and isinstance(resume_inputs, Mapping)
        and resume_inputs.get("attempt") == attempt
        and resume_inputs.get("config_sha256") == config_sha256
        and resume_inputs.get("source_root") == source
        and isinstance(image_id, str)
        and re.fullmatch(r"sha256:[0-9a-f]{64}", image_id) is not None
        and isinstance(error_text, str)
        and error_text.startswith(RESUME_DIAGNOSTIC_ERROR_PREFIX)
        and isinstance(backend_id, str)
        and SHA256_RE.fullmatch(backend_id) is not None
        and isinstance(frontend_id, str)
        and SHA256_RE.fullmatch(frontend_id) is not None
        and backend_id != frontend_id
        and isinstance(resume_terminal.get("backend_started_at"), str)
        and bool(resume_terminal["backend_started_at"])
        and isinstance(resume_terminal.get("frontend_started_at"), str)
        and bool(resume_terminal["frontend_started_at"]),
        "Resume terminal receipt is not a failed-confirmed runtime admission failure",
    )
    for service in ("backend", "frontend"):
        recorded = development_terminal.get(service + "_container")
        expected = backend_id if service == "backend" else frontend_id
        if recorded is not None:
            _require(recorded == expected, "Parent development container differs: " + service)
    _require(
        isinstance(process_failure, Mapping)
        and isinstance(process_tree, Mapping)
        and process_failure == process_tree
        and process_tree.get("schema") == "fullmag.docker-process-tree.v1"
        and process_tree.get("state") == "failed_outcome_retained"
        and process_tree.get("api_diagnostic_only") is True
        and process_tree.get("runtime_pid") is None
        and type(process_tree.get("api_pid")) is int
        and process_tree["api_pid"] > 0
        and isinstance(process_tree.get("api_failure_fence"), str),
        "Process-tree receipt does not prove a diagnostic-only failed API incarnation",
    )
    return {
        "backend_id": backend_id,
        "frontend_id": frontend_id,
        "image_id": image_id,
        "backend_started_at": resume_terminal["backend_started_at"],
        "frontend_started_at": resume_terminal["frontend_started_at"],
        "state_root": resume_terminal["state_root"],
    }


def _collect_live_evidence(
    control: BuildControl,
    layout: Mapping[str, object],
    document: Mapping[str, object],
    pins: Mapping[str, object],
    expected_helpers: set[str],
    identity: Mapping[str, object],
) -> tuple[dict[str, object], dict[str, dict[str, object]], dict[str, str]]:
    import docker_volume_dev as dev

    actual_ids = {
        service: _single_compose_id(document, service)
        for service in ("backend", "frontend")
    }
    _require(
        actual_ids["backend"] == pins["backend_id"]
        and actual_ids["frontend"] == pins["frontend_id"],
        "Live Compose container IDs differ from failed resume terminal",
    )
    backend = inspect_one("container", actual_ids["backend"])
    validate_backend(backend, identity, pins["backend_id"], pins["image_id"])
    frontend = inspect_one("container", actual_ids["frontend"])
    validate_source_labels(frontend, identity)
    actual = {"backend": backend, "frontend": frontend}
    for service, row in actual.items():
        expected_image = document["services"][service]["image"]
        (img_row,) = json.loads(docker_capture("image", "inspect", expected_image).stdout)
        _require(
            row.get("Image") == expected_image
            and row.get("Image") == pins["image_id"]
            and row.get("State", {}).get("Running") is True
            and row.get("State", {}).get("OOMKilled") is not True
            and row.get("State", {}).get("StartedAt") == pins[service + "_started_at"],
            "Retained live service incarnation or image differs: " + service,
        )
        dev._validate_retained_service(
            document,
            row,
            service,
            img_row["Config"],
            expected_started_at=pins[service + "_started_at"],
        )

    expected_containers = {pins["backend_id"], pins["frontend_id"], *expected_helpers}
    _require(
        _project_container_ids(control.project) == expected_containers
        and _volume_consumer_ids(control.volume) == expected_containers,
        "Another group or control container is currently active",
    )

    guest = _capture_guest_probe(pins["backend_id"])
    _require(
        guest.get("fence", {}).get("stage") == "runtime_startup",
        "Diagnostic failure fence is not a runtime_startup failure",
    )

    state = storage.validate_path(
        Path(str(pins["state_root"])), layout["runtime_root"], "retained state root"
    )
    store_root = state / "runs/docker-all/session-store"
    store_snapshot = _inspect_empty_store(store_root, allow_bootstrap_metadata=True)

    runtime_hashes = {
        field: _sha(control.read_bytes(rel))
        for field, rel in (
            ("owner_sha256", "runtime-control/runtime-services/OWNER.json"),
            ("runtime_config_sha256", "runtime-control/runtime-service/docker-all.json"),
            ("process_receipt_sha256", "runtime-control/runtime-service/process-tree.json"),
        )
    }
    _require(
        runtime_hashes["owner_sha256"] == guest["owner_sha256"]
        and runtime_hashes["runtime_config_sha256"] == guest["runtime_config_sha256"]
        and runtime_hashes["process_receipt_sha256"] == guest["historical_process_receipt_sha256"],
        "Control-volume runtime metadata differs from live guest diagnostic probe",
    )

    plan = {
        "schema": SCHEMA,
        "compose_project": control.project,
        "control_volume": control.volume,
        "attempt": pins["attempt"],
        "resume_attempt": pins["resume_attempt"],
        "config_sha256": pins["config_sha256"],
        "backend": {
            "id": pins["backend_id"],
            "image_id": pins["image_id"],
            "started_at": pins["backend_started_at"],
            "fingerprint": fingerprint(backend),
        },
        "frontend": {
            "id": pins["frontend_id"],
            "image_id": pins["image_id"],
            "started_at": pins["frontend_started_at"],
            "fingerprint": fingerprint(frontend),
        },
        "guest": guest,
        "store_snapshot": store_snapshot,
        **runtime_hashes,
    }
    return plan, actual, runtime_hashes


def _verify_stopped_container(
    row: Mapping[str, object], expected_pin: Mapping[str, object], service: str
) -> dict[str, object]:
    state = row.get("State", {})
    allowed = ALLOWED_STOPPED_EXIT_CODES_BY_SERVICE.get(service, ALLOWED_STOPPED_EXIT_CODES)
    _require(
        row.get("Id") == expected_pin["id"]
        and row.get("Image") == expected_pin["image_id"]
        and state.get("StartedAt") == expected_pin["started_at"]
        and state.get("Running") is False
        and state.get("Pid") == 0
        and state.get("OOMKilled") is not True
        and state.get("ExitCode") in allowed
        and isinstance(state.get("FinishedAt"), str)
        and bool(state["FinishedAt"]),
        "Docker did not confirm clean stop of the retained " + service + " container",
    )
    return {
        "id": row["Id"],
        "image_id": row["Image"],
        "started_at": state["StartedAt"],
        "finished_at": state["FinishedAt"],
        "exit_code": state["ExitCode"],
        "fingerprint": fingerprint(row),
    }


def _verify_already_stopped(
    container_id: str, expected_pin: Mapping[str, object], service: str
) -> dict[str, object]:
    rows = json.loads(docker_capture("inspect", container_id).stdout)
    _require(len(rows) == 1, "Stopped container inspection is ambiguous: " + service)
    return _verify_stopped_container(rows[0], expected_pin, service)


def _stop_and_verify(
    container_id: str, expected_pin: Mapping[str, object], service: str
) -> dict[str, object]:
    docker_capture("stop", "--time", "60", container_id, timeout=90)
    return _verify_already_stopped(container_id, expected_pin, service)


def _validate_post_stop_process_tree(
    before_tree: Mapping[str, object], after_tree: Mapping[str, object]
) -> None:
    if after_tree == before_tree:
        return
    preserved_fields = (
        "schema",
        "accepted_store",
        "api_diagnostic_only",
        "api_failure_fence",
        "api_pid",
        "bootstrap",
        "error",
        "qualification",
    )
    _require(
        isinstance(after_tree, Mapping)
        and after_tree.get("state") == "shutdown_unknown"
        and after_tree.get("shutdown_error")
        == "no pinned runtime service owner was available for authenticated drain"
        and type(after_tree.get("api_exit_code")) is int
        and all(after_tree.get(field) == before_tree.get(field) for field in preserved_fields)
        and set(after_tree) <= (set(before_tree) | {"state", "shutdown_error", "api_exit_code"}),
        "Preserved runtime evidence changed during stop: runtime-control/runtime-service/process-tree.json",
    )


def _observe_interrupted_stop(
    control: BuildControl,
    selected: Path,
    layout: Mapping[str, object],
    identity: Mapping[str, object],
    args: argparse.Namespace,
    *,
    observer: str | None = None,
) -> tuple[bytes, dict[str, object], str, dict[str, object], dict[str, object], dict[str, object], bool, dict[str, object]]:
    import docker_volume_dev as dev

    stop_attempt = args.complete_stop_attempt
    stop_root = "stop-failed-resume-diagnostic/attempts/" + stop_attempt
    _require(
        control.read_bytes("active") == (stop_attempt + "\n").encode(),
        "Different operation owns the active marker",
    )
    _require(
        control.read_bytes(stop_root + "/terminal.json", optional=True) is None,
        "Stop attempt already has terminal.json",
    )
    receipt_raw = control.read_bytes(stop_root + "/receipt.json")
    _require(_sha(receipt_raw) == args.receipt_sha256, "Interrupted stop receipt CAS differs")
    receipt = json.loads(receipt_raw)
    receipt_inputs = receipt.get("inputs") if isinstance(receipt, Mapping) else None
    _require(
        isinstance(receipt, Mapping)
        and receipt.get("schema") == "fullmag.docker-build-operation.v1"
        and receipt.get("phase") == "stop-failed-resume-diagnostic"
        and receipt.get("state") == "outcome-unknown-resources-retained"
        and receipt.get("attempt") == stop_attempt
        and receipt.get("compose_project") == control.project
        and receipt.get("control_volume") == control.volume
        and isinstance(receipt_inputs, Mapping)
        and receipt_inputs.get("attempt") == args.attempt
        and receipt_inputs.get("resume_attempt") == args.resume_attempt
        and receipt_inputs.get("config_sha256") == args.config_sha256
        and receipt_inputs.get("source_root") == str(selected)
        and receipt_inputs.get("apply") is True,
        "Stop receipt is not an interrupted failed-resume diagnostic stop apply",
    )
    helper_id = control._inspect_operation_helper({"receipt": receipt})
    log_bytes = docker_capture("logs", "--tail", "3", helper_id, timeout=10).stdout
    _require(
        log_bytes.splitlines() == [b"READY", b"LOGGED"],
        "Original stop helper has not closed the operation log",
    )

    dev_terminal = json.loads(control.read_bytes("development/attempts/" + args.attempt + "/terminal.json"))
    compose_doc = json.loads(control.read_bytes("development/attempts/" + args.attempt + "/compose.json"))
    resume_terminal = json.loads(control.read_bytes("resume/attempts/" + args.resume_attempt + "/terminal.json"))
    process_failure = json.loads(control.read_bytes("resume/attempts/" + args.resume_attempt + "/process-failure.json"))
    pins = validate_failed_resume_diagnostic(
        dev_terminal,
        resume_terminal,
        compose_doc,
        process_failure,
        copy.deepcopy(process_failure),
        attempt=args.attempt,
        resume_attempt=args.resume_attempt,
        config_sha256=args.config_sha256,
        project=control.project,
        volume=control.volume,
        source=str(selected),
    )
    backend_id = pins["backend_id"]
    frontend_id = pins["frontend_id"]
    _require(
        receipt_inputs.get("backend_container_id") == backend_id
        and receipt_inputs.get("frontend_container_id") == frontend_id
        and receipt_inputs.get("image_id") == pins["image_id"],
        "Stop receipt container pins differ from failed resume terminal",
    )

    journal_rel = "verification/stop-failed-resume-diagnostic-" + backend_id + ".json"
    journal = json.loads(control.read_bytes(journal_rel))
    plan = journal.get("plan") if isinstance(journal, Mapping) else None
    _require(
        isinstance(journal, Mapping)
        and journal.get("schema") == SCHEMA
        and journal.get("state") == "stop-planned"
        and journal.get("attempt") == args.attempt
        and journal.get("resume_attempt") == args.resume_attempt
        and journal.get("config_sha256") == args.config_sha256
        and journal.get("compose_project") == control.project
        and journal.get("control_volume") == control.volume
        and journal.get("backend_container_id") == backend_id
        and journal.get("frontend_container_id") == frontend_id
        and journal.get("stopped_backend") is False
        and journal.get("stopped_frontend") is False
        and journal.get("native_owner_drained") is False
        and isinstance(plan, Mapping)
        and _sha(canonical(plan)) == journal.get("plan_sha256")
        and isinstance(plan.get("backend"), Mapping)
        and isinstance(plan.get("frontend"), Mapping)
        and plan["backend"].get("id") == backend_id
        and plan["frontend"].get("id") == frontend_id,
        "Stop journal is not a valid stop-planned failed-resume diagnostic intent",
    )

    expected = {backend_id, frontend_id, helper_id}
    if observer is not None:
        expected.add(observer)
    _require(
        _project_container_ids(control.project) == expected
        and _volume_consumer_ids(control.volume) == expected,
        "Another group or control container is currently active",
    )

    backend_row = inspect_one("container", backend_id)
    validate_source_labels(backend_row, identity)
    backend_img_ref = compose_doc["services"]["backend"]["image"]
    (backend_img,) = json.loads(docker_capture("image", "inspect", backend_img_ref).stdout)
    dev._validate_retained_service(
        compose_doc,
        backend_row,
        "backend",
        backend_img["Config"],
        expected_started_at=pins["backend_started_at"],
    )
    backend_after = _verify_stopped_container(backend_row, plan["backend"], "backend")

    frontend_row = inspect_one("container", frontend_id)
    validate_source_labels(frontend_row, identity)
    frontend_img_ref = compose_doc["services"]["frontend"]["image"]
    (frontend_img,) = json.loads(docker_capture("image", "inspect", frontend_img_ref).stdout)
    dev._validate_retained_service(
        compose_doc,
        frontend_row,
        "frontend",
        frontend_img["Config"],
        expected_started_at=pins["frontend_started_at"],
    )
    if frontend_row.get("State", {}).get("Running") is True:
        _require(
            frontend_row.get("Id") == plan["frontend"]["id"]
            and frontend_row.get("Image") == plan["frontend"]["image_id"]
            and frontend_row.get("State", {}).get("StartedAt") == plan["frontend"]["started_at"]
            and frontend_row.get("State", {}).get("OOMKilled") is not True
            and fingerprint(frontend_row) == plan["frontend"]["fingerprint"],
            "Frontend incarnation differs from stop-planned pin",
        )
        frontend_running = True
        frontend_obs: dict[str, object] = {"running": True, "pin": plan["frontend"]}
    else:
        frontend_running = False
        frontend_obs = {
            "running": False,
            "after": _verify_stopped_container(frontend_row, plan["frontend"], "frontend"),
        }

    owner_sha = _sha(control.read_bytes("runtime-control/runtime-services/OWNER.json"))
    config_sha = _sha(control.read_bytes("runtime-control/runtime-service/docker-all.json"))
    _require(
        owner_sha == plan.get("owner_sha256")
        and config_sha == plan.get("runtime_config_sha256"),
        "Preserved runtime metadata changed during interrupted stop",
    )
    after_proc_raw = control.read_bytes("runtime-control/runtime-service/process-tree.json")
    after_proc = json.loads(after_proc_raw)
    _validate_post_stop_process_tree(process_failure, after_proc)
    proc_after_sha = _sha(after_proc_raw)

    state = storage.validate_path(
        Path(str(pins["state_root"])), layout["runtime_root"], "retained state root"
    )
    store_snapshot = _inspect_empty_store(state / "runs/docker-all/session-store", allow_bootstrap_metadata=True)
    _require(store_snapshot == plan.get("store_snapshot"), "Retained session store changed during interrupted stop")

    proof = {
        "schema": STOP_FAILED_RESUME_COMPLETION_SCHEMA,
        "attempt": args.attempt,
        "resume_attempt": args.resume_attempt,
        "config_sha256": args.config_sha256,
        "stop_attempt": stop_attempt,
        "receipt_sha256": args.receipt_sha256,
        "helper_id": helper_id,
        "journal_rel": journal_rel,
        "journal_plan_sha256": journal["plan_sha256"],
        "backend_after": backend_after,
        "frontend_observation": frontend_obs,
        "owner_sha256": owner_sha,
        "runtime_config_sha256": config_sha,
        "process_receipt_after_sha256": proc_after_sha,
        "store_snapshot": store_snapshot,
    }
    return receipt_raw, receipt, journal_rel, journal, process_failure, backend_after, frontend_running, proof


def complete_interrupted_stop(args: argparse.Namespace) -> dict[str, object]:
    """Preview or safely finish an interrupted stop-failed-resume-diagnostic apply."""
    require_host()
    for value, pattern, label in (
        (args.attempt, ATTEMPT_RE, "attempt"),
        (args.resume_attempt, ATTEMPT_RE, "resume-attempt"),
        (args.config_sha256, SHA256_RE, "config-sha256"),
        (args.complete_stop_attempt, ATTEMPT_RE, "complete-stop-attempt"),
        (args.receipt_sha256, SHA256_RE, "receipt-sha256"),
    ):
        _require(
            isinstance(value, str) and pattern.fullmatch(value) is not None,
            "Invalid lowercase hex pin: " + label,
        )
    if not args.apply and args.expected_plan_sha256 is not None:
        _require(False, "Plan confirmation digest requires --apply")

    repo_root = Path(getattr(args, "repo_root", None) or args.source_root).resolve(strict=True)
    from docker_dev import _compose_identity, _select_source
    selected, layout = _select_source(repo_root, args.source_root)
    identity = _compose_identity(layout)
    configured = toolchain_configuration(selected, identity)
    helper_image = configured["services"]["fem-gpu-toolchain"]["build"]["args"][
        "FULLMAG_CUDA_BASE_IMAGE"
    ]
    control = BuildControl(identity, helper_image)
    control.prepare()

    obs_args = (control, selected, layout, identity, args)
    receipt_raw, receipt, journal_rel, journal, process_failure, backend_after, frontend_running, proof = _observe_interrupted_stop(*obs_args)
    plan_sha = _sha(canonical(proof))
    if not args.apply:
        payload = {
            "state": "completion-preview-passed",
            "stop_applied": False,
            "stop_attempt": args.complete_stop_attempt,
            "plan_sha256": plan_sha,
            **proof,
        }
        print(json.dumps(payload, sort_keys=True))
        return payload

    _require(
        args.expected_plan_sha256 == plan_sha,
        "Interrupted stop completion plan SHA-256 differs",
    )
    stop_root = "stop-failed-resume-diagnostic/attempts/" + args.complete_stop_attempt
    request = {
        "schema": STOP_FAILED_RESUME_COMPLETION_SCHEMA,
        "attempt": args.complete_stop_attempt,
        "unknown_receipt_sha256": args.receipt_sha256,
    }
    script = claim_script(
        control,
        stop_root,
        request,
        args.receipt_sha256,
        phase="stop-failed-resume-diagnostic",
        publish_verified=False,
    )
    name = "fullmag-stop-complete-observer-" + uuid.uuid4().hex
    claim = subprocess.Popen(
        control.helper_args(script, name=name),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
    )
    try:
        _require(
            control._line(claim, timeout=30) == "READY",
            "Interrupted stop completion observer lock was not admitted",
        )
        (observer,) = json.loads(docker_capture("inspect", name, timeout=10).stdout)
        _obs = _observe_interrupted_stop(*obs_args, observer=observer["Id"])
        _require(_obs[7] == proof, "Interrupted stop proof changed under observer lock")

        plan = journal["plan"]
        if frontend_running:
            frontend_after = _stop_and_verify(
                journal["frontend_container_id"], plan["frontend"], "frontend"
            )
        else:
            frontend_after = proof["frontend_observation"]["after"]

        _require(
            _sha(control.read_bytes("runtime-control/runtime-services/OWNER.json")) == plan["owner_sha256"]
            and _sha(control.read_bytes("runtime-control/runtime-service/docker-all.json"))
            == plan["runtime_config_sha256"],
            "Preserved runtime metadata changed during completion stop",
        )
        final_proc_raw = control.read_bytes("runtime-control/runtime-service/process-tree.json")
        _validate_post_stop_process_tree(process_failure, json.loads(final_proc_raw))
        final_proc_sha = _sha(final_proc_raw)
        resume_terminal = json.loads(control.read_bytes("resume/attempts/" + args.resume_attempt + "/terminal.json"))
        state = storage.validate_path(
            Path(str(resume_terminal["state_root"])),
            layout["runtime_root"],
            "retained state root",
        )
        _require(
            _inspect_empty_store(state / "runs/docker-all/session-store", allow_bootstrap_metadata=True)
            == plan["store_snapshot"],
            "Retained session store changed during completion stop",
        )

        completed_journal = dict(journal)
        completed_journal.update(
            state="stopped-confirmed",
            stopped_backend=True,
            stopped_frontend=True,
            native_owner_drained=False,
            backend_after=backend_after,
            frontend_after=frontend_after,
            process_receipt_after_sha256=final_proc_sha,
        )
        control.write(stop_root + "/stop-journal.json", completed_journal)
        control.write(journal_rel, completed_journal)
        write_immutable(control, stop_root + "/unknown-receipt.json", receipt_raw)

        result_payload = {
            "state": "stopped-confirmed",
            "attempt": args.attempt,
            "resume_attempt": args.resume_attempt,
            "backend_container_id": journal["backend_container_id"],
            "frontend_container_id": journal["frontend_container_id"],
            "journal": journal_rel,
            "journal_sha256": _sha(canonical(completed_journal) + b"\n"),
            "plan_sha256": journal["plan_sha256"],
        }
        final = {k: v for k, v in receipt.items() if k != "error"}
        final.update(
            state="succeeded",
            result=result_payload,
            reconciliation={**proof, "plan_sha256": plan_sha},
        )
        result_bytes = canonical(final) + b"\n"
        result_sha = _sha(result_bytes)
        reconcile_dir = stop_root + "/reconciliation/" + result_sha
        write_immutable(control, reconcile_dir + "/result.json", result_bytes)

        claim.stdin.write(b"BEGIN\nCOMMIT " + result_sha.encode() + b"\n")
        claim.stdin.flush()
        _require(
            control._line(claim, timeout=30) == "OBSERVING",
            "Observer BEGIN outcome is unknown",
        )
        _require(
            control._line(claim, timeout=30) == "COMMITTED",
            "Observer terminal publication outcome is unknown",
        )
    finally:
        if claim.stdin and not claim.stdin.closed:
            claim.stdin.close()
    _require(claim.wait(timeout=30) == 0, "Stop completion observer did not terminate cleanly")
    _require(
        control.read_bytes(stop_root + "/terminal.json") == result_bytes,
        "Stop terminal differs from journal",
    )
    for _ in range(30):
        if control.read_bytes("active", optional=True) is None:
            break
        time.sleep(0.5)
    else:
        raise BuildControlError("Terminal published but original helper has not released the active marker")

    summary = {
        **result_payload,
        "stop_attempt": args.complete_stop_attempt,
        "completion_plan_sha256": plan_sha,
        "released": True,
    }
    print(json.dumps(summary, sort_keys=True))
    return summary


def stop_failed_resume_diagnostic(args: argparse.Namespace) -> dict[str, object]:
    """Preview or cleanly stop the failed-resume diagnostic container pair."""
    require_host()
    if (
        getattr(args, "complete_stop_attempt", None) is not None
        or getattr(args, "receipt_sha256", None) is not None
    ):
        _require(
            bool(getattr(args, "complete_stop_attempt", None))
            and bool(getattr(args, "receipt_sha256", None)),
            "Completing an interrupted stop requires both --complete-stop-attempt and --receipt-sha256",
        )
        return complete_interrupted_stop(args)
    for value, pattern, label in (
        (args.attempt, ATTEMPT_RE, "attempt"),
        (args.resume_attempt, ATTEMPT_RE, "resume-attempt"),
        (args.config_sha256, SHA256_RE, "config-sha256"),
    ):
        _require(
            isinstance(value, str) and pattern.fullmatch(value) is not None,
            "Invalid lowercase hex pin: " + label,
        )
    if not args.apply and args.expected_plan_sha256 is not None:
        _require(False, "Plan confirmation digest requires --apply")

    repo_root = Path(getattr(args, "repo_root", None) or args.source_root).resolve(strict=True)
    from docker_dev import _compose_identity, _select_source
    selected, layout = _select_source(repo_root, args.source_root)
    identity = _compose_identity(layout)
    configured = toolchain_configuration(selected, identity)
    helper_image = configured["services"]["fem-gpu-toolchain"]["build"]["args"][
        "FULLMAG_CUDA_BASE_IMAGE"
    ]
    control = BuildControl(identity, helper_image)
    control.prepare()

    dev_root = "development/attempts/" + args.attempt
    resume_root = "resume/attempts/" + args.resume_attempt
    dev_terminal_raw = control.read_bytes(dev_root + "/terminal.json")
    compose_raw = control.read_bytes(dev_root + "/compose.json")
    resume_terminal_raw = control.read_bytes(resume_root + "/terminal.json")
    process_failure_raw = control.read_bytes(resume_root + "/process-failure.json")
    process_tree_raw = control.read_bytes("runtime-control/runtime-service/process-tree.json")

    dev_terminal = json.loads(dev_terminal_raw)
    compose_doc = json.loads(compose_raw)
    resume_terminal = json.loads(resume_terminal_raw)
    process_failure = json.loads(process_failure_raw)
    process_tree = json.loads(process_tree_raw)

    pins = validate_failed_resume_diagnostic(
        dev_terminal,
        resume_terminal,
        compose_doc,
        process_failure,
        process_tree,
        attempt=args.attempt,
        resume_attempt=args.resume_attempt,
        config_sha256=args.config_sha256,
        project=control.project,
        volume=control.volume,
        source=str(selected),
    )
    pins["attempt"] = args.attempt
    pins["resume_attempt"] = args.resume_attempt
    pins["config_sha256"] = args.config_sha256

    inputs = {
        "attempt": args.attempt,
        "resume_attempt": args.resume_attempt,
        "config_sha256": args.config_sha256,
        "source_root": str(selected),
        "backend_container_id": pins["backend_id"],
        "frontend_container_id": pins["frontend_id"],
        "image_id": pins["image_id"],
        "apply": bool(args.apply),
    }
    phase = "stop-failed-resume-diagnostic" if args.apply else "stop-failed-resume-diagnostic-preview"
    with control.operation(phase, inputs) as operation:
        helper_id = operation["helper_container_id"]
        plan, _actual, runtime_hashes = _collect_live_evidence(
            control, layout, compose_doc, pins, {helper_id}, identity
        )
        plan_sha = _sha(canonical(plan))
        control.write(operation["root"] + "/preflight.json", plan)

        if not args.apply:
            operation["receipt"].update(
                state="succeeded",
                result={"state": "preview-passed", "stop_applied": False, "plan_sha256": plan_sha},
            )
            payload = {
                "state": "preview-passed",
                "stop_applied": False,
                "plan_sha256": plan_sha,
                "backend_container_id": pins["backend_id"],
                "frontend_container_id": pins["frontend_id"],
                "owner_state": plan["guest"]["owner"]["state"],
                "operation": operation["root"],
            }
            print(json.dumps(payload, sort_keys=True))
            return payload

        _require(
            args.expected_plan_sha256 == plan_sha,
            "Failed-resume diagnostic stop plan SHA-256 differs",
        )
        fresh_plan, _fresh_actual, _fresh_hashes = _collect_live_evidence(
            control, layout, compose_doc, pins, {helper_id}, identity
        )
        _require(fresh_plan == plan, "Live container, guest, or store evidence changed under lock")

        journal_rel = "verification/stop-failed-resume-diagnostic-" + pins["backend_id"] + ".json"
        _require(
            control.read_bytes(journal_rel, optional=True) is None,
            "Stop journal already exists; do not replay container stop",
        )
        journal = {
            "schema": SCHEMA,
            "state": "stop-planned",
            "attempt": args.attempt,
            "resume_attempt": args.resume_attempt,
            "config_sha256": args.config_sha256,
            "compose_project": control.project,
            "control_volume": control.volume,
            "backend_container_id": pins["backend_id"],
            "frontend_container_id": pins["frontend_id"],
            "plan_sha256": plan_sha,
            "plan": plan,
            "stopped_backend": False,
            "stopped_frontend": False,
            "native_owner_drained": False,
        }
        control.write(journal_rel, journal)
        operation["daemon_pending"] = True
        backend_after = _stop_and_verify(pins["backend_id"], plan["backend"], "backend")
        frontend_after = _stop_and_verify(pins["frontend_id"], plan["frontend"], "frontend")

        for field, rel in (
            ("owner_sha256", "runtime-control/runtime-services/OWNER.json"),
            ("runtime_config_sha256", "runtime-control/runtime-service/docker-all.json"),
        ):
            _require(
                _sha(control.read_bytes(rel)) == runtime_hashes[field],
                "Preserved runtime evidence changed during stop: " + field,
            )
        after_process_raw = control.read_bytes("runtime-control/runtime-service/process-tree.json")
        _validate_post_stop_process_tree(process_tree, json.loads(after_process_raw))
        process_after_sha = _sha(after_process_raw)
        state = storage.validate_path(
            Path(str(pins["state_root"])), layout["runtime_root"], "retained state root"
        )
        _require(
            _inspect_empty_store(state / "runs/docker-all/session-store", allow_bootstrap_metadata=True)
            == plan["store_snapshot"],
            "Retained session store changed during container stop",
        )

        journal.update(
            state="stopped-confirmed",
            stopped_backend=True,
            stopped_frontend=True,
            native_owner_drained=False,
            backend_after=backend_after,
            frontend_after=frontend_after,
            process_receipt_after_sha256=process_after_sha,
        )
        control.write(operation["root"] + "/stop-journal.json", journal)
        control.write(journal_rel, journal)
        operation["daemon_pending"] = False
        result = {
            "state": "stopped-confirmed",
            "attempt": args.attempt,
            "resume_attempt": args.resume_attempt,
            "backend_container_id": pins["backend_id"],
            "frontend_container_id": pins["frontend_id"],
            "journal": journal_rel,
            "journal_sha256": _sha(canonical(journal) + b"\n"),
            "plan_sha256": plan_sha,
        }
        operation["receipt"].update(state="succeeded", result=result)
        print(json.dumps(result, sort_keys=True))
        return result


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", type=Path)
    parser.add_argument("--source-root", type=Path, required=True)
    parser.add_argument("--attempt", required=True)
    parser.add_argument("--resume-attempt", required=True)
    parser.add_argument("--config-sha256", required=True)
    parser.add_argument("--apply", action="store_true")
    parser.add_argument("--expected-plan-sha256")
    parser.add_argument("--complete-stop-attempt")
    parser.add_argument("--receipt-sha256")
    try:
        stop_failed_resume_diagnostic(parser.parse_args())
    except (BuildControlError, ValueError, OSError) as error:
        parser.exit(1, f"stop-failed-resume-diagnostic: {error}\n")


if __name__ == "__main__":
    main()
