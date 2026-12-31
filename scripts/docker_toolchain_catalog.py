"""Engine-local dependency exports authenticated by the original producer.

An immutable image ID and a confirmed operation terminal are the authority.
The digest-shaped anchor is only a way to find the image. Every consumer
retains a separate pin in its own existing BuildControl journal.
"""
from __future__ import annotations

from contextlib import contextmanager
from dataclasses import dataclass
import hashlib
import json
import os
import re
import subprocess
import time

import docker_build_control as build
from docker_named_volume_safety import validate_local_named_volume

_SCHEMA = "fullmag.dev-toolchain-catalog.v1"
_KEY = "org.fullmag.toolchain.catalog-key"
_PRODUCER = "org.fullmag.toolchain.producer"
_ATTEMPT = "org.fullmag.toolchain.producer-attempt"
_NAMESPACE = "org.fullmag.toolchain.producer-namespace"
_IMAGE = re.compile("sha256:[a-f0-9]{64}")
_HEX = re.compile("[a-f0-9]{64}")
_PROJECT = re.compile("fullmag-(?:master|worktree-[a-z0-9_-]+)")


def _require(valid, detail):
    if not valid:
        raise build.BuildControlError("Shared DEV toolchain: " + detail)


def _digest(value):
    return hashlib.sha256(build.canonical(value)).hexdigest()


def _match(pattern, value):
    return isinstance(value, str) and pattern.fullmatch(value) is not None


def catalog_inputs(binding, project_id, source, service, base, builder):
    args = source["build_args"]
    request = args["FULLMAG_CUDA_BASE_IMAGE"]
    digest = args.get("FULLMAG_CUDA_BASE_IMAGE_DIGEST")
    spec = service["build"]
    _require(_match(_HEX, digest) and request.endswith("@sha256:" + digest)
             and _match(_IMAGE, base.get("Id")) and base.get("Os") == "linux"
             and base.get("Architecture") == "amd64" and service.get("platform") == "linux/amd64"
             and any(tag.endswith("@sha256:" + digest) for tag in base.get("RepoDigests") or ()),
             "base image or platform is unverified")
    _require(spec["args"] == args and spec["target"] == source["target"] == "fem-gpu-dev"
             and spec["dockerfile"] == "docker/fem-gpu/Dockerfile"
             and not set(spec).difference({"context", "dockerfile", "target", "args", "labels"})
             and all(k == "com.docker.compose.project" for k in spec.get("labels", {})),
             "unexpected builder inputs")
    layers = base.get("RootFS", {}).get("Layers")
    _require(isinstance(layers, list) and layers and all(_match(_IMAGE, layer) for layer in layers),
             "CUDA base layer identity unavailable")
    architecture = build.receipt_dev_cuda_target({"inputs": source}, required=True)
    return {"schema": _SCHEMA, "source_digest": build.build_input_digest(source),
            "project_id": project_id, "engine": binding.engine, "store_sha256": binding.store_sha256,
            "builder_sha256": _digest(builder), "base_id": base["Id"], "base_digest": digest,
            "base_layer_count": len(layers), "base_layers_sha256": _digest(layers),
            "dockerfile": spec["dockerfile"], "platform": service["platform"], "architecture": architecture}


def input_key(inputs):
    return _digest(inputs)


def _lookup(reference):
    result = build.docker_capture("image", "inspect", reference, allow_failure=True)
    if result.returncode:
        # Distinguish an absent catalog from an inspect/daemon error.
        names = build.docker_capture("image", "ls", "--format", "{{.Repository}}:{{.Tag}}")
        listed = {name.removeprefix("localhost/") for name in names.stdout.decode().splitlines()}
        _require(reference not in listed and not _match(_IMAGE, reference),
                 "catalog image is listed but cannot be inspected")
        return None
    rows = json.loads(result.stdout)
    _require(isinstance(rows, list) and len(rows) == 1 and isinstance(rows[0], dict)
             and _match(_IMAGE, rows[0].get("Id")), "ambiguous image identity")
    return rows[0]


def _builder(binding):
    _require(not any(os.environ.get(k) for k in ("BUILDX_BUILDER", "BUILDKIT_HOST", "DOCKER_DEFAULT_PLATFORM")),
             "external builders and platform overrides cannot be shared")
    version = json.loads(build.docker_capture("version", "--format", "{{json .Server}}").stdout)
    compose = build.docker_capture("compose", "version", "--short").stdout.decode().strip()
    _require(compose and version.get("Version"), "engine version unavailable")
    result = {"engine": binding.engine, "version": version["Version"], "compose": compose,
              "components": [(item["Name"], item["Version"]) for item in version["Components"]]}
    if binding.engine == "docker":
        _require(os.environ.get("DOCKER_BUILDKIT", "1") == "1"
                 and os.environ.get("COMPOSE_BAKE", "false").lower() == "false",
                 "unqualified Docker builder selection")
        engine_id = build.docker_capture("info", "--format", "{{.ID}}").stdout.decode().strip()
        preferred = "desktop-linux" if binding.endpoint.startswith("npipe://") else "default"
        lines = build.docker_capture("buildx", "ls", "--format", "json").stdout.splitlines()
        builders = [json.loads(line) for line in lines if line]
        selected = [row for row in builders if row.get("Name") == preferred]
        _require(len(selected) == 1, "integrated BuildKit worker is ambiguous")
        nodes = selected[0].get("Nodes")
        _require(engine_id and selected[0].get("Driver") == "docker"
                 and isinstance(nodes, list) and len(nodes) == 1
                 and nodes[0].get("Status") == "running" and nodes[0].get("Version")
                 and nodes[0].get("IDs") == [engine_id]
                 and nodes[0].get("Endpoint") in {binding.endpoint, "default", "desktop-linux"},
                 "BuildKit must be the selected engine's local driver")
        result["buildkit"] = nodes[0]["Version"]
        result["builder"] = preferred
        result["flags"] = nodes[0].get("Flags")
    else:
        _require(binding.engine == "podman" and any(n == "Podman Engine" for n, _ in result["components"]),
                 "native Podman builder unavailable")
    return result


def _tag(image_id, reference):
    build.docker_capture("image", "tag", image_id, reference)


def gate_script(attempt):
    _require(re.fullmatch("[a-f0-9]{32}", attempt), "invalid producer attempt")
    # If the CLI disappears during a build the lease remains. Another worktree
    # must not steal it or launch a second export under the same dependency key.
    return ("test ! -L /control/active; test -f /control/active; "
            f'test "$(cat /control/active)" = {attempt}; '
            "printf 'READY\\n'; cat >/dev/null; "
            f'while test -e /control/active && test "$(cat /control/active)" = {attempt}; '
            'do sleep 1; done')


def _read_only(args):
    for index, value in enumerate(args[:-1]):
        if value == "--mount" and ",readonly" not in args[index + 1]:
            args[index + 1] += ",readonly"
    return args


class _Gate:
    """Atomic daemon name arbitration, scoped to one store and full input key."""

    def __init__(self, owner, key, base_id):
        self.owner, self.key, self.base_id = owner, key, base_id
        self.name = "fullmag-toolchain-lock-" + key
        self.process = self.identifier = None

    def _inspect(self):
        result = build.docker_capture("container", "inspect", self.name, allow_failure=True)
        if result.returncode:
            return None
        rows = json.loads(result.stdout)
        _require(isinstance(rows, list) and len(rows) == 1 and _match(_HEX, rows[0].get("Id"))
                 and rows[0].get("Config", {}).get("Labels", {}).get(_KEY) == self.key,
                 "unidentified container occupies the producer lock")
        return rows[0]

    def acquire(self, operation):
        self.operation = operation
        self.attempt = operation["receipt"]["attempt"]
        command = _read_only(self.owner.helper_args(gate_script(self.attempt), name=self.name))
        at = command.index("--entrypoint")
        command[at:at] = ["--label", _KEY + "=" + self.key, "--label", _ATTEMPT + "=" + self.attempt]
        deadline = time.monotonic() + 3 * 3600
        delay = 1
        while time.monotonic() < deadline:
            self.owner._assert_live_operation_helper(operation)
            if self._inspect() is not None:
                time.sleep(delay)
                delay = min(delay * 2, 15)
                continue
            process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                       stderr=subprocess.STDOUT)
            self.process = process
            try:
                status = build.BuildControl._line(process)
            except build.ControlHelperExited:
                status = ""
            if status == "READY":
                row = self._inspect()
                _require(row is not None, "producer lock disappeared before inspection")
                self.identifier = row["Id"]
                self.check()
                return
            process.stdin.close()
            process.wait(timeout=30)
            process.stdout.close()
            self.process = None
            if self._inspect() is None:
                _require("already in use" in status.lower() or "already exists" in status.lower(),
                         "cannot establish producer lock")
            else:
                time.sleep(2)
        raise build.BuildControlError("Timed out waiting for an existing toolchain producer; no lock reset")

    def check(self):
        self.owner._assert_live_operation_helper(self.operation)
        row = self._inspect()
        if (self.process.poll() is not None or not row or row.get("Id") != self.identifier
                or row.get("Image") != self.base_id or row["State"]["Running"] is not True
                or row["Config"]["Labels"].get(_ATTEMPT) != self.attempt
                or row["Config"]["Labels"].get("com.docker.compose.project") != self.owner.project):
            raise build.ControlOutcomeUnknown("Dependency producer gate identity changed; group lease retained")

    def close(self):
        if self.process is None:
            return
        self.process.stdin.close()
        if self.operation["receipt"].get("state") in {"succeeded", "failed-confirmed"}:
            _require(self.process.wait(timeout=30) == 0, "producer lock did not finalize")
        self.process.stdout.close()


def _producer_terminal(owner, producer, attempt, namespace):
    from bootstrap_docker_toolchain import control_volume_name
    from docker_completed_cache_reconcile import _json
    path = "toolchain/attempts/" + attempt + "/terminal.json"
    if producer == owner.project and namespace == owner.namespace:
        return _json(owner.read_bytes(path), path)
    volume = control_volume_name(producer)

    def verify():
        rows = json.loads(build.docker_capture("volume", "inspect", volume).stdout)
        _require(len(rows) == 1, "producer control volume is unavailable")
        row = rows[0]
        validate_local_named_volume(row, volume)
        labels = row.get("Labels") or {}
        _require(labels.get("com.fullmag.toolchain.control.project") == producer
                 and labels.get("com.fullmag.toolchain.control.schema") == "fullmag.docker-toolchain-control.v1"
                 and labels.get("com.fullmag.toolchain.control.mount") == "/opt/fullmag/control",
                 "producer control ownership differs")
        return {key: row.get(key) for key in ("Name", "Mountpoint", "Labels", "CreatedAt")}

    before = verify()
    relative = (namespace + "/" if namespace else "") + path
    script = build.control_read_script("/control/" + relative).replace("/control", "/producer")
    args = _read_only(owner.helper_args(script))
    at = args.index("--entrypoint")
    args[at:at] = ["--mount", "type=volume,src=" + volume + ",dst=/producer,readonly,volume-nocopy"]
    result = build.bounded_capture(args, data=b"", timeout=90)
    _require(result.returncode == 0 and verify() == before, "producer terminal unavailable or owner changed")
    return _json(result.stdout, path)


@dataclass(frozen=True)
class VerifiedImage:
    image_id: str
    producer: str
    attempt: str
    namespace: str
    manifest_sha256: str


@dataclass(frozen=True)
class Miss:
    reason: str


def _anchor(key):
    return "fullmag/toolchain-catalog-v1:sha256-" + key


def _pin(inputs, producer, attempt, namespace, consumer, image_id, manifest):
    key = input_key(inputs)
    return {"schema": _SCHEMA, "key": key, "anchor": _anchor(key), "producer_project": producer,
            "producer_attempt": attempt, "producer_namespace": namespace, "consumer_project": consumer,
            "producer_reference": build._volume_build_tag(producer, "fem-gpu-toolchain", inputs["source_digest"]),
            "image_id": image_id, "installed_manifest_sha256": manifest, "inputs": inputs}


def _image_identity(image, inputs):
    key = input_key(inputs)
    labels = image.get("Config", {}).get("Labels") or {}
    producer, attempt = labels.get(_PRODUCER), labels.get(_ATTEMPT)
    namespace = labels.get(_NAMESPACE)
    if namespace == "root":
        namespace = ""
    layers = image.get("RootFS", {}).get("Layers")
    count = inputs.get("base_layer_count")
    _require(isinstance(layers, list) and type(count) is int and 0 < count < len(layers)
             and _digest(layers[:count]) == inputs.get("base_layers_sha256"),
             "export does not descend from the pinned CUDA base")
    _require(image.get("Os") == "linux" and image.get("Architecture") == "amd64"
             and _match(_IMAGE, image.get("Id")) and labels.get(_KEY) == key
             and _match(_PROJECT, producer) and isinstance(attempt, str)
             and re.fullmatch("[a-f0-9]{32}", attempt) and isinstance(namespace, str)
             and re.fullmatch("(?:namespaces/[a-f0-9]{32})?", namespace)
             and labels.get("com.docker.compose.project", producer) == producer,
             "candidate image lost its producer/architecture identity")
    return producer, attempt, namespace


def resolve_toolchain(binding, inputs, *, control):
    """A missing entry is a cold miss. Any conflicting proof blocks reuse."""
    from bootstrap_docker_toolchain import control_volume_name
    binding.recheck()
    key = input_key(inputs)
    reference = _anchor(key)
    image = _lookup(reference)
    if image is None:
        return Miss("catalog-absent")
    producer, attempt, namespace = _image_identity(image, inputs)
    receipt = _producer_terminal(control, producer, attempt, namespace)
    _require(isinstance(receipt, dict), "producer terminal missing")
    manifest = receipt.get("installed_manifest_sha256")
    _require(receipt.get("schema") == "fullmag.docker-build-operation.v1"
             and receipt.get("phase") == "toolchain" and receipt.get("state") == "succeeded"
             and receipt.get("attempt") == attempt and receipt.get("compose_project") == producer
             and receipt.get("control_volume") == control_volume_name(producer)
             and receipt.get("control_namespace", "") == namespace
             and receipt.get("image_id") == image["Id"] and _match(_HEX, manifest)
             and isinstance(receipt.get("inputs"), dict)
             and receipt.get("source_digest") == inputs["source_digest"] == build.build_input_digest(receipt["inputs"])
             and receipt.get("toolchain_pin") == _pin(inputs, producer, attempt, namespace, producer,
                                                      image["Id"], manifest),
             "producer terminal or manifest differs from the immutable image")
    _require(reference in {name.removeprefix("localhost/") for name in image.get("RepoTags") or []},
             "catalog reference changed")
    return VerifiedImage(image["Id"], producer, attempt, namespace, manifest)


def verify_consumer(binding, owner, receipt):
    """Revalidate the original producer and this group's grant before use."""
    pin = receipt.get("toolchain_pin")
    _require(binding is not None and isinstance(pin, dict) and isinstance(pin.get("inputs"), dict)
             and pin.get("consumer_project") == owner.project and receipt.get("state") == "succeeded"
             and receipt.get("control_volume") == owner.volume
             and receipt.get("compose_project") == owner.project
             and receipt.get("control_namespace", "") == owner.namespace
             and receipt.get("namespace_registry_sha256") == owner.namespace_registry_sha256
             and owner.read("toolchain/verified.json") == receipt, "consumer grant changed")
    inputs = pin["inputs"]
    _require(inputs.get("source_digest") == receipt.get("source_digest")
             and inputs.get("engine") == binding.engine and inputs.get("store_sha256") == binding.store_sha256
             and inputs.get("project_id") == owner.identity["project_id"]
             and inputs.get("builder_sha256") == _digest(_builder(binding)),
             "consumer builder or engine differs from the original grant")
    candidate = resolve_toolchain(binding, inputs, control=owner)
    _require(isinstance(candidate, VerifiedImage)
             and candidate.image_id == receipt.get("image_id")
             and candidate.manifest_sha256 == receipt.get("installed_manifest_sha256")
             and pin == _pin(inputs, candidate.producer, candidate.attempt, candidate.namespace,
                             owner.project, candidate.image_id, candidate.manifest_sha256),
             "consumer grant differs from the original producer")


class ToolchainSession:
    def __init__(self, binding, owner, inputs, *, gate):
        self.binding, self.owner, self.inputs, self.gate = binding, owner, inputs, gate
        self.reference = build._volume_build_tag(owner.project, "fem-gpu-toolchain", inputs["source_digest"])

    def select(self, operation):
        self.gate.acquire(operation)
        self.gate.check()
        self.candidate = resolve_toolchain(self.binding, self.inputs, control=self.owner)
        if isinstance(self.candidate, VerifiedImage):
            hit = self.candidate
            # Persist the consumer pin before starting a probe in this image.
            operation["receipt"]["toolchain_pin"] = _pin(self.inputs, hit.producer, hit.attempt, hit.namespace,
                                                         self.owner.project, hit.image_id, hit.manifest_sha256)
            self.owner.write(operation["root"] + "/receipt.json", operation["receipt"])
        return self.candidate

    def labels(self, operation):
        return {_KEY: input_key(self.inputs), _PRODUCER: self.owner.project,
                _ATTEMPT: operation["receipt"]["attempt"], _NAMESPACE: self.owner.namespace or "root"}

    def preflight(self, operation, image):
        self.gate.check()
        producer, attempt, namespace = _image_identity(image, self.inputs)
        if isinstance(self.candidate, VerifiedImage):
            _require((producer, attempt, namespace, image["Id"]) == (
                self.candidate.producer, self.candidate.attempt, self.candidate.namespace, self.candidate.image_id),
                "catalog image changed before the isolated probe")
        else:
            _require((producer, attempt, namespace) == (
                self.owner.project, operation["receipt"]["attempt"], self.owner.namespace),
                "producer image differs before the isolated probe")

    def confirm(self, operation, image, installed_manifest_sha256):
        self.gate.check()
        self.binding.recheck()
        producer, attempt, namespace = _image_identity(image, self.inputs)
        expected = _pin(self.inputs, producer, attempt, namespace, self.owner.project,
                        image["Id"], installed_manifest_sha256)
        if isinstance(self.candidate, VerifiedImage):
            _require(expected == operation["receipt"]["toolchain_pin"],
                     "installed dependency manifest or image identity changed")
        else:
            _require((producer, attempt, namespace) == (self.owner.project, operation["receipt"]["attempt"],
                                                        self.owner.namespace)
                     and _lookup(expected["anchor"]) is None,
                     "refusing to overwrite an existing producer's export")
            operation["receipt"]["toolchain_pin"] = expected
            self.owner.write(operation["root"] + "/receipt.json", operation["receipt"])
            operation["daemon_pending"] = True
            _tag(image["Id"], expected["anchor"])
        after = _lookup(expected["anchor"])
        _require(after and after["Id"] == image["Id"]
                 and _image_identity(after, self.inputs) == (producer, attempt, namespace),
                 "published dependency anchor changed")
        self.gate.check()
        operation["daemon_pending"] = False


@contextmanager
def catalog_session(binding, owner, source, service):
    switch = os.environ.get("FULLMAG_DEV_SHARED_TOOLCHAIN", "0")
    _require(switch in ("0", "1"), "FULLMAG_DEV_SHARED_TOOLCHAIN must be 0 or 1")
    if switch == "0":
        yield None
        return
    _require(binding is not None, "engine binding is unavailable")
    base = _lookup(source["build_args"]["FULLMAG_CUDA_BASE_IMAGE"])
    _require(base is not None, "immutable base unavailable")
    inputs = catalog_inputs(binding, owner.identity["project_id"], source, service, base, _builder(binding))
    gate = _Gate(owner, input_key(inputs), inputs["base_id"])
    try:
        yield ToolchainSession(binding, owner, inputs, gate=gate)
    finally:
        gate.close()
