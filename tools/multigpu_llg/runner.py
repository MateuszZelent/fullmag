"""Run a fixed-step CUDA LLG benchmark and retain its raw evidence."""

import argparse
import csv
import hashlib
import io
import json
import math
import os
from pathlib import Path
import platform
import re
import statistics
import subprocess
import sys
import time
from datetime import datetime, timezone

ROOT = Path(__file__).resolve().parents[2]
GPU_COUNTS = (1, 2, 4)
DEFAULT_SIZES = "256x256,512x512,1024x1024,2048x2048"
ERROR_LIMITS = {"m_error": 2e-10, "field_error": 2e-10,
                "energy_error": 2e-9, "torque_error": 2e-9}


def utc_now():
    return datetime.now(timezone.utc).isoformat()


def parse_sizes(value):
    sizes = []
    for item in value.split(","):
        match = re.fullmatch(r"(\d+)[xX](\d+)", item.strip())
        if not match:
            raise argparse.ArgumentTypeError("sizes must be comma-separated NxN pairs")
        size = tuple(map(int, match.groups()))
        if any(n < 16 or n > 2048 for n in size):
            raise argparse.ArgumentTypeError("each mesh dimension must be in 16..2048")
        if size in sizes:
            raise argparse.ArgumentTypeError("duplicate mesh size")
        sizes.append(size)
    return sizes


def bounded_int(low, high):
    def parse(value):
        try:
            number = int(value)
        except ValueError as exc:
            raise argparse.ArgumentTypeError("expected an integer") from exc
        if not low <= number <= high:
            raise argparse.ArgumentTypeError(f"expected {low}..{high}")
        return number
    return parse


def positive_int(value):
    try:
        number = int(value)
    except ValueError as exc:
        raise argparse.ArgumentTypeError("expected an integer") from exc
    if number < 1:
        raise argparse.ArgumentTypeError("repeats must be positive")
    return number


def sha256_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2, allow_nan=False) + "\n", encoding="utf-8")


def reject_constant(value):
    raise ValueError(f"non-finite JSON number {value}")


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key {key!r}")
        result[key] = value
    return result


def normalize_pci(value):
    if not isinstance(value, str):
        raise ValueError("PCI bus ID must be a string")
    match = re.fullmatch(r"(?:([0-9a-fA-F]{1,8}):)?([0-9a-fA-F]{2}):([0-9a-fA-F]{2})\.([0-7])", value.strip())
    if not match:
        raise ValueError(f"invalid PCI bus ID {value!r}")
    domain, bus, device, function = match.groups()
    if int(device, 16) > 31:
        raise ValueError(f"invalid PCI device number {value!r}")
    return f"{int(domain or '0', 16):04x}:{bus.lower()}:{device.lower()}.{function}"


def validate_result(stdout, *, gpus, nx, ny, steps, warmup):
    lines = [line[len("LLG_JSON "):] for line in stdout.splitlines()
             if line.startswith("LLG_JSON ")]
    if len(lines) != 1:
        raise ValueError(f"expected exactly one LLG_JSON line, found {len(lines)}")
    try:
        result = json.loads(lines[0], parse_constant=reject_constant, object_pairs_hook=unique_object)
    except (ValueError, TypeError) as exc:
        raise ValueError(f"invalid LLG_JSON: {exc}") from exc
    if not isinstance(result, dict):
        raise ValueError("LLG_JSON must be an object")
    expected = {
        "schema": 1, "gpus": gpus, "parts": gpus, "nx": nx, "ny": ny,
        "steps": steps, "warmup": warmup, "demag_evaluations": 2 * steps,
        "distributed_evaluations": 0 if gpus == 1 else 2 * steps,
        "p2p_pairs": gpus * (gpus - 1),
    }
    for key, value in expected.items():
        if type(result.get(key)) is not int or result[key] != value:
            raise ValueError(f"{key} must equal {value}, got {result.get(key)!r}")
    for key, value in (("backend", "cuda"), ("precision", "fp64"), ("integrator", "heun")):
        if result.get(key) != value:
            raise ValueError(f"{key} must equal {value!r}, got {result.get(key)!r}")
    if result.get("validated") is not True:
        raise ValueError("native validation did not pass")
    for key in ("seconds_per_step", *ERROR_LIMITS):
        value = result.get(key)
        try:
            finite = type(value) in (int, float) and math.isfinite(value)
        except OverflowError:
            finite = False
        if not finite:
            raise ValueError(f"{key} must be a finite number")
        if value < 0 or (key == "seconds_per_step" and value == 0):
            raise ValueError(f"{key} has an invalid value")
    for key, limit in ERROR_LIMITS.items():
        if result[key] > limit:
            raise ValueError(f"{key} exceeds {limit}: {result[key]}")
    ids = result.get("pci_bus_ids")
    if not isinstance(ids, list) or len(ids) != gpus:
        raise ValueError("pci_bus_ids must contain one entry per requested GPU")
    ids = [normalize_pci(value) for value in ids]
    if len(set(ids)) != gpus:
        raise ValueError("pci_bus_ids must be unique")
    result["pci_bus_ids"] = ids
    return result


def gpu_identities(stdout):
    rows = list(csv.reader(io.StringIO(stdout), skipinitialspace=True))
    identities = []
    for row in rows:
        if len(row) != 5 or any(not item.strip() for item in row):
            raise ValueError("malformed nvidia-smi GPU identity row")
        index, uuid, name, driver, pci_bus_id = (item.strip() for item in row)
        identities.append(dict(index=index, uuid=uuid, name=name,
                               driver_version=driver, pci_bus_id=normalize_pci(pci_bus_id)))
    if len(identities) < 4 or len({gpu["uuid"].lower() for gpu in identities}) != len(identities):
        raise ValueError("nvidia-smi must report at least four distinct physical GPU UUIDs")
    if len({gpu["pci_bus_id"] for gpu in identities}) != len(identities):
        raise ValueError("nvidia-smi reported duplicate PCI bus IDs")
    return identities


def check_device_order(ids, known, ordered):
    for index, pci in enumerate(ids):
        if pci not in known:
            raise ValueError(f"native PCI bus ID {pci} is absent from nvidia-smi")
        if index < len(ordered):
            if ordered[index] != pci:
                raise ValueError(f"CUDA GPU {index} changed from {ordered[index]} to {pci}")
        else:
            if pci in ordered:
                raise ValueError(f"CUDA GPU {index} duplicates an earlier PCI bus ID")
            ordered.append(pci)


def run_event(events, kind, command, **context):
    event = dict(kind=kind, command=command, started_utc=utc_now(), **context)
    start = time.monotonic()
    try:
        process = subprocess.run(command, capture_output=True, text=True,
                                 encoding="utf-8", errors="replace", check=False)
        event.update(returncode=process.returncode, stdout=process.stdout, stderr=process.stderr)
    except OSError as exc:
        event.update(returncode=None, stdout="", stderr=str(exc))
    event["wall_seconds"] = time.monotonic() - start
    events.write(json.dumps(event, allow_nan=False) + "\n")
    events.flush()
    if event["returncode"] != 0:
        raise RuntimeError(f"{kind} failed ({event['returncode']}): {event['stderr'].strip()}")
    return event["stdout"]


def git_info():
    def git(*args):
        try:
            result = subprocess.run(["git", "-C", str(ROOT), *args], capture_output=True,
                                    text=True, encoding="utf-8", errors="replace", check=False)
        except OSError:
            return None
        return result.stdout.strip() if result.returncode == 0 else None
    status = git("status", "--porcelain")
    return {"head": git("rev-parse", "HEAD"), "dirty": None if status is None else bool(status)}


def summarize(samples, sizes, repeats):
    rows = []
    for nx, ny in sizes:
        medians = {}
        ranges = {}
        for gpus in GPU_COUNTS:
            values = [sample["seconds_per_step"] for sample in samples
                      if (sample["nx"], sample["ny"], sample["gpus"]) == (nx, ny, gpus)]
            if len(values) != repeats:
                raise ValueError("incomplete sample set")
            medians[gpus] = statistics.median(values)
            ranges[gpus] = (min(values), max(values))
        for gpus in GPU_COUNTS:
            speedup = medians[1] / medians[gpus]
            rows.append(dict(nx=nx, ny=ny, gpus=gpus, repeats=repeats,
                             median_seconds_per_step=medians[gpus],
                             min_seconds_per_step=ranges[gpus][0], max_seconds_per_step=ranges[gpus][1],
                             speedup=speedup, efficiency=speedup / gpus))
    return rows


def publish_summary(output, rows):
    fields = ("nx", "ny", "gpus", "repeats", "median_seconds_per_step",
              "min_seconds_per_step", "max_seconds_per_step", "speedup", "efficiency")
    buffer = io.StringIO(newline="")
    writer = csv.DictWriter(buffer, fieldnames=fields)
    writer.writeheader()
    writer.writerows(rows)
    # Both files are prepared only after the entire matrix has passed validation.
    write_json(output / "summary.json", rows)
    (output / "summary.csv").write_text(buffer.getvalue(), encoding="utf-8", newline="")


def run(args):
    binary = args.binary
    if not binary.is_absolute() or not binary.is_file() or not os.access(binary, os.X_OK):
        raise ValueError("--binary must be an absolute path to an executable file")
    output = args.output.resolve()
    manifest = {
        "schema": 1, "status": "running", "started_utc": utc_now(),
        "binary": str(binary), "binary_sha256": sha256_file(binary),
        "git": git_info(), "host": platform.node(), "platform": platform.platform(),
        "python": platform.python_version(),
        "slurm_job_id": os.environ.get("SLURM_JOB_ID"),
        "cuda_visible_devices": os.environ.get("CUDA_VISIBLE_DEVICES"),
        "config": {"sizes": args.sizes, "gpus": GPU_COUNTS, "steps": args.steps,
                   "warmup": args.warmup, "repeats": args.repeats},
    }
    output.mkdir(parents=True, exist_ok=False)
    manifest_path = output / "manifest.json"
    try:
        write_json(manifest_path, manifest)
        samples = []
        with (output / "events.jsonl").open("x", encoding="utf-8") as events:
            topology = run_event(events, "gpu_topology", ["nvidia-smi", "topo", "-m"])
            if not topology.strip():
                raise ValueError("empty nvidia-smi topology")
            identity = run_event(events, "gpu_identity", [
                "nvidia-smi", "--query-gpu=index,uuid,name,driver_version,pci.bus_id",
                "--format=csv,noheader,nounits"])
            manifest["gpu_topology"] = topology
            manifest["gpus"] = gpu_identities(identity)
            known = {gpu["pci_bus_id"] for gpu in manifest["gpus"]}
            ordered = []
            write_json(manifest_path, manifest)
            for nx, ny in args.sizes:
                for repeat in range(args.repeats):
                    order = GPU_COUNTS[repeat % len(GPU_COUNTS):] + GPU_COUNTS[:repeat % len(GPU_COUNTS)]
                    for gpus in order:
                        print(f"{nx}x{ny}, {gpus} GPU, repeat {repeat + 1}/{args.repeats}", file=sys.stderr)
                        command = [str(binary), "--llg", "--gpus", str(gpus), "--nx", str(nx),
                                   "--ny", str(ny), "--steps", str(args.steps),
                                   "--warmup", str(args.warmup)]
                        stdout = run_event(events, "llg", command, nx=nx, ny=ny,
                                           gpus=gpus, repeat=repeat + 1)
                        result = validate_result(stdout, gpus=gpus, nx=nx, ny=ny,
                                                 steps=args.steps, warmup=args.warmup)
                        check_device_order(result["pci_bus_ids"], known, ordered)
                        samples.append(result)
        manifest["visible_pci_bus_ids"] = ordered
        rows = summarize(samples, args.sizes, args.repeats)
        publish_summary(output, rows)
        manifest.update(status="success", finished_utc=utc_now())
        write_json(manifest_path, manifest)
    except (Exception, KeyboardInterrupt) as exc:
        # Never leave a partial summary that could be mistaken for a successful run.
        for name in ("summary.json", "summary.csv"):
            (output / name).unlink(missing_ok=True)
        manifest.update(status="failed", finished_utc=utc_now(), error=str(exc) or type(exc).__name__)
        write_json(manifest_path, manifest)
        raise
    print(f"Results: {output}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path, help="absolute path to the native CUDA benchmark")
    parser.add_argument("--output", required=True, type=Path, help="new directory for results and diagnostics")
    parser.add_argument("--sizes", type=parse_sizes, default=parse_sizes(DEFAULT_SIZES))
    parser.add_argument("--steps", type=bounded_int(1, 10000), default=20)
    parser.add_argument("--warmup", type=bounded_int(0, 10000), default=3)
    parser.add_argument("--repeats", type=positive_int, default=5)
    args = parser.parse_args(argv)
    try:
        run(args)
    except KeyboardInterrupt:
        print("Benchmark interrupted", file=sys.stderr)
        return 130
    except (OSError, ValueError, RuntimeError) as exc:
        print(f"Benchmark failed: {exc}", file=sys.stderr)
        return 1
    return 0
