"""Finish one never-started namespace read left by an interrupted archive preflight."""

import hashlib
import json
import re
import time

from docker_build_control import BuildControlError, canonical, control_read_script, docker_capture
from docker_compose_identity import source_labels


def require(condition, reason):
    if not condition:
        raise BuildControlError("Pending namespace read: " + reason)


def option(args, *, retire_only):
    identifier = getattr(args, "pending_namespace_read", None)
    if identifier is None:
        return None
    authorities = [value for key in ("held_fem_study_plan_sha256", "drained_writer_stop_sha256")
                   if (value := getattr(args, key, None)) is not None]
    require(retire_only and getattr(args, "fresh_state", False) and isinstance(identifier, str)
            and re.fullmatch(r"[a-f0-9]{64}", identifier)
            and len(authorities) == 1 and isinstance(authorities[0], str) and re.fullmatch(r"[a-f0-9]{64}", authorities[0])
            and re.fullmatch(r"[a-f0-9]{32}", str(getattr(args, "attempt", "")))
            and re.fullmatch(r"[a-f0-9]{64}", str(getattr(args, "config_sha256", ""))),
            "an exact reader and an authorized fresh retirement are required")
    return identifier


def reader_plan(control, identifier, image, row):
    require(isinstance(identifier, str) and re.fullmatch(r"[a-f0-9]{64}", identifier) and not control.namespace,
            "expected one full container ID at the initial volume root")
    config, platform, state = row["Config"], row["HostConfig"], row["State"]
    require(row.get("Id") == identifier and image.get("Id") == row.get("Image")
            and isinstance(image.get("Id"), str) and re.fullmatch(r"sha256:[a-f0-9]{64}", image["Id"])
            and config.get("Image") == control.image and config.get("Hostname") == identifier[:12],
            "reader identity, hostname or pinned image differs")
    zero = "0001-01-01T00:00:00Z"
    require(isinstance(row.get("Created"), str) and re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+Z", row["Created"])
            and row.get("RestartCount") == 0 and row.get("ExecIDs") in (None, [])
            and state == {"Status": "created", "Running": False, "Paused": False, "Restarting": False,
                          "OOMKilled": False, "Dead": False, "Pid": 0, "ExitCode": 0, "Error": "",
                          "StartedAt": zero, "FinishedAt": zero}, "reader has already run or has active work")
    labels = {**(image["Config"].get("Labels") or {}), **control.labels, **source_labels(control.identity),
              "com.docker.compose.project": control.project, "com.docker.compose.service": "build-control"}
    require(all(config.get("Labels", {}).get(k) == v for k, v in labels.items()), "image/source group labels differ")
    wanted_command = ["-euo", "pipefail", "-c", control_read_script(control.path("namespaces/current.json"))]
    require(row.get("Path") == "/bin/bash" and row.get("Args") == wanted_command
            and config.get("Cmd") == wanted_command and config.get("Entrypoint") == ["/bin/bash"]
            and config.get("User") == "65532:65532" and config.get("OpenStdin") is True
            and config.get("Tty") is False and not config.get("Healthcheck") and not config.get("Volumes")
            and not config.get("WorkingDir"), "original bounded namespace read command differs")
    def environment(entries):
        require(isinstance(entries, list) and all(isinstance(item, str) and "=" in item for item in entries),
                "invalid environment")
        mapped = dict(item.split("=", 1) for item in entries)
        require(len(mapped) == len(entries), "duplicate environment variable")
        return mapped
    expected_env = environment(image["Config"].get("Env", []))
    expected_env["NVIDIA_VISIBLE_DEVICES"] = "void"
    require(environment(config.get("Env")) == expected_env, "environment differs from the immutable image")
    expected_mount = {"Type": "volume", "Source": control.volume, "Target": "/control", "VolumeOptions": {"NoCopy": True}}
    mounts = row.get("Mounts", [])
    require(platform.get("Mounts") == [expected_mount] and len(mounts) == 1
            and mounts[0].get("Type") == "volume" and mounts[0].get("Name") == control.volume
            and mounts[0].get("Destination") == "/control" and mounts[0].get("Driver") == "local"
            and mounts[0].get("RW") is True, "control volume or mount scope differs")
    expected_host = {"NetworkMode": "none", "IpcMode": "private", "Privileged": False, "AutoRemove": True,
                     "ReadonlyRootfs": True, "CapDrop": ["ALL"], "SecurityOpt": ["no-new-privileges:true"],
                     "Runtime": "runc", "PidsLimit": 32, "Memory": 64 * 1024**2, "NanoCpus": 250000000,
                     "RestartPolicy": {"Name": "no", "MaximumRetryCount": 0}}
    require(all(platform.get(k) == v for k, v in expected_host.items())
            and not any(platform.get(k) for k in ("Binds", "Tmpfs", "VolumesFrom", "Devices", "DeviceRequests",
                  "CapAdd", "GroupAdd", "Sysctls", "PidMode", "UTSMode", "UsernsMode", "ExtraHosts", "Init")),
            "reader isolation or automatic removal differs")
    return {"container_id": identifier, "created_at": row["Created"], "image_id": image["Id"],
            "volume": control.volume, "project": control.project,
            "command_sha256": hashlib.sha256(canonical(wanted_command)).hexdigest()}


def _confirm_removed(identifier, code):
    from docker_volume_fresh_runtime import _assert_exact_absence
    deadline = time.monotonic() + 10
    while True:
        result = docker_capture("inspect", identifier, allow_failure=True, timeout=30)
        if result.returncode:
            _assert_exact_absence(identifier, "original namespace reader")
            return
        rows = json.loads(result.stdout)
        require(len(rows) == 1 and rows[0].get("Id") == identifier and rows[0].get("HostConfig", {}).get("AutoRemove") is True
                and rows[0]["State"].get("Status") in ("exited", "removing") and rows[0]["State"].get("Running") is False
                and rows[0]["State"].get("ExitCode") == code and time.monotonic() < deadline,
                "original reader exit and automatic removal were not confirmed")
        time.sleep(0.1)


def complete(control, identifier):
    def single(*args):
        rows = json.loads(docker_capture(*args, timeout=30).stdout)
        require(isinstance(rows, list) and len(rows) == 1 and isinstance(rows[0], dict), "Docker inspection is ambiguous")
        return rows[0]
    image = single("image", "inspect", control.image)
    first = reader_plan(control, identifier, image, single("inspect", identifier))
    require(reader_plan(control, identifier, image, single("inspect", identifier)) == first,
            "original reader changed between inspections")
    result = docker_capture("start", "--attach", identifier, allow_failure=True, timeout=120)
    require(result.returncode in (0, 44) and not result.stderr and (result.returncode != 44 or not result.stdout),
            "original read did not return a confirmed file or its absence")
    _confirm_removed(identifier, result.returncode)
    control.completed_namespace_reader = {**first, "exit_code": result.returncode,
                                          "registry_sha256": None if result.returncode == 44
                                          else hashlib.sha256(result.stdout).hexdigest()}
    return None if result.returncode == 44 else result.stdout
