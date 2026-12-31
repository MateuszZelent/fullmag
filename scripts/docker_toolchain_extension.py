"""Opt-in final FFTW layer for an attested, same-group Podman DEV base."""
import copy
import hashlib
import json
from pathlib import Path
import re

from bootstrap_docker_toolchain import read_input
from docker_build_control import BuildControlError, build_input_digest, canonical, docker_capture

FULL = "docker/fem-gpu/Dockerfile"
EXTENSION = "docker/all-in-one/Dockerfile.toolchain-fftw"
HEADER = b'ARG FULLMAG_DEPENDENCY_PARENT\nFROM ${FULLMAG_DEPENDENCY_PARENT} AS fem-gpu-dev\n\n'
CMD = b'CMD ["sleep", "infinity"]\n'
PACKAGES = ("libfftw3-dev", "libfftw3-mpi-dev", "libfftw3-double3", "libfftw3-mpi3")


def _sha(data):
    return hashlib.sha256(data).hexdigest()


def _require(condition, reason):
    if not condition:
        raise BuildControlError("Private toolchain extension refused: " + reason)


def _image(reference, *, missing_ok=False):
    result = docker_capture("image", "inspect", reference, allow_failure=missing_ok)
    if result.returncode:
        diagnostic = result.stderr.decode("utf-8", "replace")
        if (missing_ok and reference in diagnostic
                and re.search(r"no such (?:image|object)|image not known", diagnostic, re.IGNORECASE)):
            return None
        raise BuildControlError("Private toolchain extension cannot inspect image: " + diagnostic)
    rows = json.loads(result.stdout)
    _require(len(rows) == 1, "ambiguous parent image")
    return rows[0]


def prepare(repo, control, source, previous, attempt, configured, *, create_alias=True):
    """Prove the old inputs by subtracting exactly one terminal RUN."""
    _require(re.fullmatch("[0-9a-f]{32}", attempt) and isinstance(previous, dict)
             and previous == control.read("toolchain/verified.json")
             and previous == control.read(f"toolchain/attempts/{attempt}/terminal.json")
             and previous.get("attempt") == attempt and previous.get("state") == "succeeded"
             and previous.get("schema") == "fullmag.docker-build-operation.v1"
             and previous.get("phase") == "toolchain" and previous.get("control_volume") == control.volume
             and previous.get("compose_project") == control.project and "toolchain_pin" not in previous
             and re.fullmatch("sha256:[a-f0-9]{64}", str(previous.get("image_id")))
             and re.fullmatch("[a-f0-9]{64}", str(previous.get("installed_manifest_sha256"))),
             "expected the pinned private terminal and verified receipt")
    raw = read_input(repo, Path(FULL))
    delta = read_input(repo, Path(EXTENSION))
    tail = delta.removeprefix(HEADER)
    _require(delta.startswith(HEADER) and tail.startswith(b"# The CPU MPI contract ")
             and tail.endswith(b"\n\n" + CMD) and raw.endswith(b"\n\n" + tail)
             and _sha(tail) == "8d553486be6e67ce452d8848576ec7831ba8301a242ec44ddcb087aa3e3a4692",
             "unsupported final layer or changed canonical Dockerfile")
    expected = copy.deepcopy(source)
    matched = [item for item in expected["source_inputs"] if item["path"] == FULL]
    _require(len(matched) == 1 and matched[0]["sha256"] == _sha(raw), "canonical input digest differs")
    matched[0]["sha256"] = _sha(raw.removesuffix(tail) + CMD)
    _require(expected == previous.get("inputs") and previous.get("source_digest") == build_input_digest(expected),
             "parent file set, build arguments or CUDA target differs")
    parent = previous["image_id"]
    alias = f"fullmag/{control.project}-base:sha-{parent[7:]}"
    image = _image(parent)
    layers = image["RootFS"]["Layers"]
    _require(image["Id"] == parent and (image["Os"], image["Architecture"]) == ("linux", "amd64")
             and image["Config"]["Labels"].get("com.docker.compose.project") == control.project
             and layers and all(re.fullmatch("sha256:[a-f0-9]{64}", item) for item in layers),
             "local parent identity or ownership differs")
    proof = dict(schema="fullmag.private-toolchain-fftw.v1", project=control.project, image_id=parent,
                 attempt=attempt, receipt_sha256=_sha(canonical(previous)), source_digest=previous["source_digest"],
                 installed_manifest_sha256=previous["installed_manifest_sha256"], layers=layers,
                 extension_sha256=_sha(delta), target_digest=build_input_digest(source))
    document = copy.deepcopy(configured)
    service = document["services"]["fem-gpu-toolchain"]
    build = service["build"]
    _require(document["name"] == control.project and service.get("platform") == "linux/amd64"
             and build.get("dockerfile") == FULL and build["args"] == source["build_args"]
             and build["target"] == source["target"] == "fem-gpu-dev", "unexpected Compose recipe")
    build.update(dockerfile=EXTENSION, args={"FULLMAG_DEPENDENCY_PARENT": alias})
    build.setdefault("labels", {}).update({"org.fullmag.extension": _sha(canonical(proof)),
                                           "com.docker.compose.project": control.project})
    # FROM needs a local name. A successful toolchain-only run may not have
    # created the runtime alias yet. Never overwrite an existing foreign tag.
    named = _image(alias, missing_ok=True)
    if named is None:
        _require(create_alias, "parent alias disappeared during build")
        docker_capture("image", "tag", parent, alias)
        named = _image(alias)
    _require(named["Id"] == parent, "parent alias changed")
    return document, proof


def verify(proof, child, installed):
    labels = child["Config"]["Labels"]
    layers = child["RootFS"]["Layers"]
    packages = installed["actual"].get("system_packages", {})
    _require(labels.get("org.fullmag.extension") == _sha(canonical(proof))
             and labels.get("com.docker.compose.project") == proof["project"]
             and (child["Os"], child["Architecture"]) == ("linux", "amd64")
             and child["Id"] != proof["image_id"] and layers[:-1] == proof["layers"]
             and re.fullmatch("sha256:[0-9a-f]{64}", layers[-1])
             and all(isinstance(packages.get(k), str) and packages[k] for k in PACKAGES),
             "child failed layer, label or installed package verification")
