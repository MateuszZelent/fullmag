"""Qualify TestLab's shipped portal in the registered checkout's Compose group.

This is the browser CI target of Dockerfile.portal, separate from the Fullmag
solver's DEV stack. Only optional Playwright screenshots leave Docker.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import json
from pathlib import Path
import re
import sys
import uuid

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import fullmag_storage as storage
from docker_build_control import canonical, compose_capture, docker_capture
from docker_compose_identity import compose_project_identity, source_labels
from docker_dev_host import validate_host_path, validate_linux_mounts


def fingerprint(root, tracked=None):
    """Match the build exclusions in testlab/.dockerignore and reject input links."""
    digest = hashlib.sha256()

    def visit(directory):
        for path in sorted(directory.iterdir()):
            if path.name in {"node_modules", "dist", ".env", "__pycache__"} or path.suffix == ".pyc":
                continue
            if directory == root and (path.name == ".DS_Store" or path.suffix in {
                ".tsbuildinfo", ".sqlite", ".sqlite-wal", ".sqlite-shm",
            }):
                continue
            if storage.is_link(path):
                raise ValueError(f"Unexpected link in CI input: {path}")
            if path.is_dir():
                visit(path)
                continue
            relative = path.relative_to(root).as_posix()
            if not path.is_file() or (tracked is not None and relative not in tracked):
                raise ValueError(f"Unexpected file in CI input: {path}")
            digest.update(relative.encode() + b"\0")
            content = hashlib.sha256()
            with path.open("rb") as stream:
                for block in iter(lambda: stream.read(1024 * 1024), b""):
                    content.update(block)
            digest.update(content.digest())

    visit(root)
    return digest.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-root", required=True, type=Path)
    parser.add_argument("--revision", required=True, help="Full checkout SHA or snapshot")
    parser.add_argument("--capture", action="store_true", help="Save browser evidence in the CI runs directory")
    args = parser.parse_args()
    root = validate_host_path(args.source_root)
    if root != ROOT:
        parser.error("Use the checkout's own script and an absolute registered source root")
    layout = storage.resolve_layout(root, profile="ci-testlab")
    identity = compose_project_identity(layout)
    label = source_labels(identity)
    project = identity["project_name"]
    context = validate_host_path(root / "testlab")
    validate_linux_mounts({context: "TestLab CI context"})
    with storage.build_lock(layout):
        sha = storage.git(root, "rev-parse", "HEAD")
        if args.revision != "snapshot" and (
            sha != args.revision or storage.git(
                root, "status", "--porcelain", "--", "testlab", "scripts/ci/run_testlab_browser.py"
            )
        ):
            parser.error("Pass snapshot for local changes or check out the pinned clean revision")
        tracked = None
        if args.revision != "snapshot":
            tracked = set(storage.git(context, "ls-files", "-z", "--", ".").split("\0"))
        digest = fingerprint(context, tracked)
        image = f"fullmag/{project}-testlab-browser:{digest[:16]}"
        service = {
            "build": {"context": str(context), "dockerfile": "deploy/Dockerfile.portal",
                      "target": "browser", "labels": label},
            "image": image, "labels": label, "network_mode": "none", "init": True,
            "read_only": True, "tmpfs": ["/tmp:size=512m,mode=1777"],
            "environment": {"HOME": "/tmp", "PORTAL_CAPTURE": "1" if args.capture else ""},
        }
        doc = {"name": project, "services": {"frontend": service}}
        receipt = {"project": project, "sha": sha, "revision": args.revision, "input_sha256": digest,
                   "state": "failed"}
        print("TestLab browser", project, sha, digest, flush=True)
        try:
            actual = json.loads(compose_capture(doc, "config", "--format", "json"))
            check = actual["services"]["frontend"]
            if (actual["name"] != project or check["network_mode"] != "none" or check.get("volumes")
                    or check.get("ports") or Path(check["build"]["context"]) != context):
                raise ValueError("Unexpected Compose context or runtime access")
            build = docker_capture("compose", "--project-name", project, "--progress", "plain",
                                   "-f", "-", "build", "frontend", timeout=1800, data=canonical(doc), allow_failure=True)
            progress = (build.stdout + build.stderr).decode("utf-8", "replace")
            if build.returncode:
                raise RuntimeError(progress[-8000:])
            for line in progress.splitlines():
                if "dist/assets/" in line and "gzip:" in line:
                    print(line.strip())
            built = json.loads(docker_capture("image", "inspect", image).stdout)[0]
            if any(built["Config"]["Labels"].get(k) != v for k, v in label.items()):
                raise ValueError("Test image lost source identity")
            receipt["image"] = built["Id"]
            result = docker_capture("compose", "--project-name", project, "-f", "-", "run", "--rm",
                                    "-T", "--no-deps", "--pull", "never", "frontend", timeout=600,
                                    data=canonical(doc), allow_failure=True)
            for raw in result.stdout.decode().splitlines():
                if raw.startswith("CAPTURE "):
                    _, name, content = raw.split(" ", 2)
                    if not args.capture or not re.fullmatch(r"[a-z0-9-]+", name):
                        raise ValueError("Invalid browser capture name")
                    if "screenshots" not in receipt:
                        directory = storage.validate_path(
                            Path(layout["runs_root"]) / ("browser-" + uuid.uuid4().hex),
                            Path(layout["storage_root"]), "TestLab browser output")
                        directory.mkdir(parents=True)
                        receipt["screenshots"] = str(directory)
                    with (directory / (name + ".png")).open("xb") as file:
                        file.write(base64.b64decode(content, validate=True))
                else:
                    print(raw)
            if result.returncode:
                raise RuntimeError(result.stderr.decode("utf-8", "replace")[-6000:])
            if fingerprint(context, tracked) != digest or storage.git(root, "rev-parse", "HEAD") != sha:
                raise RuntimeError("Portal inputs changed while testing")
            receipt["state"] = "passed"
        finally:
            print(json.dumps(receipt))


if __name__ == "__main__":
    main()
