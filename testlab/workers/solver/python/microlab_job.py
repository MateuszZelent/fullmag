"""Entry point executed by the MicroLab headless queue in project scratch."""

import base64
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import time


def main():
    root = Path(__file__).resolve().parent
    request = json.loads((root / "request.json").read_text(encoding="utf-8"))
    package = root / "package"
    output = root / "output"
    scratch = root / "scratch"
    output.mkdir()
    scratch.mkdir()
    env = dict(os.environ, **request["env"])
    env.update(
        TESTLAB_PACKAGE_DIR=str(package),
        TESTLAB_OUTPUT_DIR=str(output),
        TESTLAB_FIXTURES_DIR=str(package / "fixtures"),
        TESTLAB_SCRATCH_DIR=str(scratch),
        TESTLAB_ALLOCATED_NODE_ID=socket.gethostname(),
    )
    usage = root / "usage.json"
    started = time.monotonic()
    with (root / "stdout").open("wb") as out, (root / "stderr").open("wb") as err:
        proc = subprocess.run(
            [sys.executable, str(root / "_testlab_supervisor.py"),
             str(package / request["script"]), str(usage)],
            cwd=package, env=env, stdout=out, stderr=err, check=False,
        )
    duration = round((time.monotonic() - started) * 1000)
    files = []
    total = 0
    for item in output.rglob("*"):
        if item.is_symlink() or not item.is_file() or not item.resolve().is_relative_to(output):
            continue
        rel = item.relative_to(output)
        if any(part.endswith(".zarr") for part in rel.parts):
            continue
        total += item.stat().st_size
        if total > 64 * 1024 * 1024 or len(files) >= 500:
            raise ValueError("FullMagValid output exceeds the transfer limit")
        files.append(dict(path=rel.as_posix(), contentBase64=base64.b64encode(item.read_bytes()).decode()))

    def tail(name):
        with (root / name).open("rb") as stream:
            stream.seek(max(0, os.fstat(stream.fileno()).st_size - 65536))
            return stream.read().decode("utf-8", errors="replace")

    result = dict(requestId=request["id"], exitCode=proc.returncode, durationMs=duration,
                  stdout=tail("stdout"), stderr=tail("stderr"), outputFiles=files,
                  usage=json.loads(usage.read_text()) if usage.exists() else None)
    (root / "result.tmp").write_text(json.dumps(result), encoding="utf-8")
    (root / "result.tmp").replace(root / "result.json")
    return proc.returncode


if __name__ == "__main__":
    sys.exit(main())
