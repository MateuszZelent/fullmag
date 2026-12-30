"""Lease one selected DEV service pair for the managed MTJ and RKKY gates."""
from __future__ import annotations

from contextlib import contextmanager
from collections.abc import Callable
from dataclasses import dataclass
import hashlib
from pathlib import Path, PurePosixPath
import re
import subprocess
from uuid import uuid4

from capture_mtj_source_identity import capture
import docker_dev_codegen as codegen
from docker_authoring_contract_checks import CHECK_SCRIPT
from docker_build_control import BuildControl, BuildControlError, ControlOutcomeUnknown
from docker_compose_identity import compose_source_identity
from docker_dev_host import docker_argv
from docker_engine_inventory import engine_scope
from docker_group_storage import role_subpath
from docker_qa_target import QA_TARGET, admit_backend_mounts, admit_cargo_home


BACKEND_DIR = "/opt/fullmag/source"
FRONTEND_DIR = "/state/development/workspace/apps/control-room"
_EXIT_WITNESS = r'''
nonce=$1
shift
"$@"
code=$?
printf '\nFULLMAG_QA_EXIT=%s:%s\n' "$nonce" "$code" >&2
exit "$code"
'''


def qualified_binary(value: str) -> str:
    """Reject Cargo output from a runtime target, alias or different qualification."""
    if not isinstance(value, str) or not value.startswith(QA_TARGET + "/"):
        raise BuildControlError("Cargo executable escaped the admitted QA target")
    path = PurePosixPath(value)
    if str(path) != value or ".." in path.parts:
        raise BuildControlError("Cargo executable path is not canonical")
    return value


@dataclass
class Qualification:
    operation: dict
    backend: str
    frontend: str | None
    cargo_home: str
    verify: Callable[[], None] | None = None

    def execute(self, container, command, *, workdir=None, env=None):
        """A missing guest completion record keeps the BuildControl lease active."""
        if self.operation["daemon_pending"] or "exit_code" in self.operation["receipt"]:
            raise ControlOutcomeUnknown("A previous qualification command may still be active or the attempt ended")
        values = dict(env or {})
        if container == self.backend:
            if workdir not in (None, BACKEND_DIR):
                raise BuildControlError("QA backend command must use the selected readonly source")
            workdir = BACKEND_DIR
            values["CARGO_HOME"] = self.cargo_home
            jobs = values.get("CARGO_BUILD_JOBS", "2")
            if not jobs.isdecimal() or not 1 <= int(jobs) <= 64:
                raise BuildControlError("Invalid qualification job budget")
            wrapped = ["/usr/local/bin/python3", "-B", "-c", CHECK_SCRIPT,
                       "/usr/bin/env", "CARGO_BUILD_JOBS=" + jobs, *command]
        elif self.frontend and container == self.frontend:
            if workdir not in (None, FRONTEND_DIR):
                raise BuildControlError("QA frontend command must use the admitted private workspace")
            workdir = FRONTEND_DIR
            wrapped = ["/usr/bin/flock", "-n", "/state/development/cache/.fullmag-frontend-import-checks.lock",
                       *command]
        else:
            raise BuildControlError("Qualification command belongs to another group")
        nonce = uuid4().hex
        args = ["exec", "-w", workdir]
        for key, value in sorted(values.items()):
            args.extend(["-e", f"{key}={value}"])
        argv = docker_argv(*args, container, "/bin/sh", "-c", _EXIT_WITNESS, "qa", nonce, *wrapped)
        self.operation["daemon_pending"] = True
        result = subprocess.run(argv, text=True, capture_output=True, check=False)
        marker = f"\nFULLMAG_QA_EXIT={nonce}:{result.returncode}\n"
        if not result.stderr.endswith(marker):
            raise ControlOutcomeUnknown("Qualification exec outcome unknown, guest completion missing")
        self.operation["daemon_pending"] = False
        result.stderr = result.stderr[:-len(marker)]
        return result

    def finish(self, code: int) -> int:
        if self.operation["daemon_pending"]:
            raise ControlOutcomeUnknown("Qualification ended without a confirmed guest result")
        if self.verify is None or type(code) is not int or "exit_code" in self.operation["receipt"]:
            raise BuildControlError("Qualification requires one terminal result and a verified session")
        self.verify()
        self.operation["receipt"]["exit_code"] = code
        return code


def _service(root, identity, role, requested):
    observed, document = codegen._running_service(identity["project_name"], role, identity, root)
    state = document["State"]
    if (not re.fullmatch("[0-9a-f]{64}", observed) or document.get("Id") != observed
            or requested is not None and (not requested or requested not in (observed, document.get("Name", "").lstrip("/")))
            or not state.get("StartedAt") or state.get("Health", {}).get("Status") != "healthy"):
        raise BuildControlError(f"Qualification requires the healthy selected {role} service")
    return document


def _same_service(before, after):
    return (before["Id"] == after["Id"] and before["Image"] == after["Image"]
            and before["State"]["StartedAt"] == after["State"]["StartedAt"])


@contextmanager
def qualification(root: Path, source: dict, scope: str, backend: str | None, frontend: str | None = None):
    """Keep the original group, source and native package pinned through the last test."""
    if scope not in {"mtj", "rkky", "mtj-parity"} or scope == "mtj" and (not backend or not frontend):
        raise BuildControlError("Unknown or incomplete qualification request")
    identity = compose_source_identity(root)
    if identity["source_root"] != str(root) or root != Path(__file__).resolve().parents[1]:
        raise BuildControlError("Qualification launcher and registered checkout differ")
    if scope == "rkky" and identity["checkout_kind"] != "worktree":
        raise BuildControlError("RKKY requires an isolated registered worktree")
    if source != capture(root):
        raise BuildControlError("Qualification source snapshot changed before admission")
    with engine_scope() as binding:
        actual = _service(root, identity, "backend", backend)
        ui = _service(root, identity, "frontend", frontend) if frontend is not None else None
        control = BuildControl(identity, actual["Image"])
        admit_backend_mounts(actual, control)
        home = admit_cargo_home(actual, identity)
        if ui:
            for path, subpath in (("/state/development", role_subpath(control, "frontend")),
                                  ("/opt/fullmag/control", control.subpath("frontend"))):
                mount = codegen._mount_for(ui, path)
                if (mount.get("Name") != control.volume or codegen._mount_subpath(ui, mount, path) != subpath
                        or any(m["Destination"].startswith(path + "/") for m in ui["Mounts"])):
                    raise BuildControlError("Qualification frontend workspace belongs to another namespace")
        pins = {
            "scope": scope, "source_snapshot_id": source["source_snapshot_id"],
            "backend_container_id": actual["Id"], "backend_started_at": actual["State"]["StartedAt"],
            "frontend_container_id": ui["Id"] if ui else None, "qa_target": QA_TARGET,
            "controller_sha256": hashlib.sha256(CHECK_SCRIPT.encode()).hexdigest(),
            "cargo_home": home, "image_id": actual["Image"], "engine": binding.to_record(),
        }
        native = scope in {"mtj", "rkky"}
        if native:
            documents = codegen._backend_documents(actual["Id"])
            package, _, _ = codegen._validate_backend(*documents)
            if package["commit"] != source["source"]["git_sha"]:
                raise BuildControlError("Qualification package belongs to another commit")
            pins["package_receipt_sha256"] = documents[2]
        control.prepare()
        with control.operation("verification", pins) as operation:
            operation["receipt"].update(state="running", scope=scope)
            def verify():
                if (source != capture(root)
                        or not _same_service(actual, _service(root, identity, "backend", actual["Id"]))
                        or ui and not _same_service(ui, _service(root, identity, "frontend", ui["Id"]))
                        or native and codegen._backend_documents(actual["Id"])[2] != pins["package_receipt_sha256"]):
                    raise BuildControlError("Qualification snapshot, service or package changed")
                binding.recheck()

            session = Qualification(operation, actual["Id"], pins["frontend_container_id"], home, verify)
            if native:
                operation["daemon_pending"] = True
                probe, _ = codegen._probe_source(actual["Id"], uuid4().hex)
                operation["daemon_pending"] = False
                if not codegen._source_matches(probe, package):
                    raise BuildControlError("Qualification package differs from the mounted snapshot")
            yield session
            if operation["daemon_pending"]:
                raise ControlOutcomeUnknown("Qualification ended without a confirmed guest result")
            binding.recheck()
            code = operation["receipt"].get("exit_code")
            if type(code) is not int:
                raise BuildControlError("Qualification did not report a terminal result")
            operation["receipt"]["state"] = "succeeded" if code == 0 else "failed-confirmed"
