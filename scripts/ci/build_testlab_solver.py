"""Build the pinned TestLab solver worker in the registered checkout's Compose group.

The candidate tag is local to this group. Deployment is a separate operation.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import re

from run_testlab_browser import ROOT, fingerprint
import fullmag_storage as storage
from docker_build_control import compose_capture, docker_capture
from docker_compose_identity import compose_project_identity, source_labels
from docker_dev_host import validate_host_path, validate_linux_mounts


def build_document(context, project, labels, revision, digest):
    if not re.fullmatch(r"[a-f0-9]{40}", revision):
        raise ValueError("A full checkout commit is required")
    labels = {**labels, "org.opencontainers.image.revision": revision,
              "org.fullmag.testlab.input-sha256": digest}
    return {"name": project, "services": {"backend": {
        "build": {"context": str(context), "dockerfile": "deploy/Dockerfile.solver",
                  "target": "runtime", "labels": labels},
        "image": f"fullmag/{project}-testlab-solver:{revision}",
        "network_mode": "none",
    }}}


def check_build(expected, actual):
    backend = expected["services"]["backend"]
    service = actual["services"]["backend"]
    if (actual["name"] != expected["name"] or list(actual["services"]) != ["backend"]
            or service["image"] != backend["image"] or service["network_mode"] != "none"
            or service.get("volumes") or service.get("ports")
            or any(service["build"].get(k) != v for k, v in backend["build"].items())):
        raise ValueError("Solver image, build inputs or Compose project changed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-root", required=True, type=Path)
    parser.add_argument("--revision", required=True)
    args = parser.parse_args()
    root = validate_host_path(args.source_root)
    if root != ROOT:
        parser.error("Use the checkout's own script and an absolute registered source root")
    layout = storage.resolve_layout(root, profile="ci-testlab")
    identity = compose_project_identity(layout)
    project = identity["project_name"]
    context = validate_host_path(root / "testlab")
    validate_linux_mounts({context: "TestLab solver CI context"})

    def pinned_inputs():
        if (storage.git(root, "rev-parse", "HEAD") != args.revision
                or storage.git(root, "status", "--porcelain")):
            raise ValueError("Solver CI requires the clean pinned checkout")
        tracked = set(storage.git(context, "ls-files", "-z", "--", ".").split("\0"))
        return fingerprint(context, tracked)

    with storage.build_lock(layout):
        digest = pinned_inputs()
        document = build_document(context, project, source_labels(identity), args.revision, digest)
        service = document["services"]["backend"]
        receipt = {"state": "failed", "project": project, "sha": args.revision,
                   "input_sha256": digest, "tag": service["image"]}
        print("TestLab solver", project, args.revision, digest, flush=True)
        try:
            check_build(document, json.loads(compose_capture(document, "config", "--format", "json")))
            compose_capture(document, "build", "backend", timeout=1800)
            image = json.loads(docker_capture("image", "inspect", service["image"]).stdout)[0]
            config = image["Config"]
            if (config["User"] != "node" or config["Cmd"] != ["node", "workers/solver/dist/main.js"]
                    or any(config["Labels"].get(k) != v for k, v in service["build"]["labels"].items())
                    or pinned_inputs() != digest):
                raise ValueError("Unexpected solver runtime or changed inputs")
            receipt.update(state="passed", image=image["Id"])
        finally:
            print(json.dumps(receipt))


if __name__ == "__main__":
    main()
