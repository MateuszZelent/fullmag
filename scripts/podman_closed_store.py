"""Independent, read-back verified export of a closed rootless Podman group."""
from __future__ import annotations

import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import tarfile

QA = "private/backend/verification/authoring-contracts/target"
LEDGER = "private/ledger/ledger/"
LIMIT = 1024**3
QA_UID = 65532


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def regular(path):
    s = path.lstat()
    require(stat.S_ISREG(s.st_mode) and s.st_nlink == 1 and path.resolve(strict=True) == path,
            "linked or nonregular control record")
    return path


def record(root, name):
    path = regular(root / name)
    require(path.stat().st_size <= 8 * 1024**2, "oversize record")
    return json.loads(path.read_bytes())


def identity(path):
    s = path.lstat()
    return f"{s.st_dev}:{s.st_ino}"


def lock(stack, path):
    import fcntl
    stream = stack.enter_context(regular(path).open("rb"))
    fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
    require(os.path.samestat(path.lstat(), os.fstat(stream.fileno())), "lock changed")


def bind(row, store):
    close = row["group_close"]
    retirement = row["docker_cache_retirement"]
    group = row["worktree_id"]
    project = "fullmag-worktree-" + group
    evidence = retirement["control_preservation"]
    pin = evidence["pin"]
    require(re.fullmatch(r"[a-z0-9_-]+", group) and row["state"] == "completed"
            and close["state"] == retirement["state"] == "succeeded"
            and close["head"] == row["head"] and close["resources_retired"] is True
            and close["compose_project"] == retirement["compose_project"] == project
            and retirement["engine_binding"]["store_sha256"] == store
            and retirement["engine_binding"]["engine"] == "podman"
            and evidence["state"] == "control_preserved" and not pin["namespace"]
            and pin["ledger_sha256"] and close["control_preservation"]["pin"] == pin,
            "not a closed, preserved worktree on this store")
    return project, pin


def validate(root, row, store, *, archive_only=False):
    project, pin = bind(row, store)
    require(root.resolve(strict=True) == root and root.parent.name == pin["control_volume"]
            and not os.path.lexists(root / "active"), "foreign or active control")
    for key, name in (("volume", "."), ("operation_lock", "operation.lock"),
                      ("ledger_writer", LEDGER + "WRITER.lock"),
                      ("ledger_record", LEDGER + "HOST_RESOURCE_LEDGER.json")):
        require(identity(root / name) == pin["device_inode"][key], "changed " + key)
    ledger = record(root, LEDGER + "HOST_RESOURCE_LEDGER.json")
    require(digest(root / LEDGER / "HOST_RESOURCE_LEDGER.json") == pin["ledger_sha256"]
            and ledger["schema_version"] == "host_resource_ledger.v4"
            and isinstance(ledger["reservations"], list)
            and all(r["state"] == "released" for r in ledger["reservations"])
            and record(root, LEDGER + "WRITER.owner.json")["released"] is True
            and record(root, "runtime-control/runtime-services/OWNER.json")["state"] == "drained",
            "active or changed ledger/runtime")
    owner = record(root, "private/.owner.json")
    require(owner["compose_project"] == project and owner["source_worktree_id"] == row["worktree_id"]
            and owner["control_volume"] == pin["control_volume"], "foreign owner marker")
    for phase in ("development", "cache-retirement"):
        current = record(root, phase + "/current.json")
        token = current["attempt"]
        diagnostic = (archive_only and phase == "development" and current["state"] == "failed-confirmed"
                      and current.get("reconciliation", {}).get("schema") == "fullmag.podman-session-release.v1")
        require(re.fullmatch("[0-9a-f]{32}", token) and current["phase"] == phase
                and (current["state"] == "succeeded" or diagnostic) and current["compose_project"] == project
                and current["control_volume"] == pin["control_volume"]
                and current == record(root, f"{phase}/attempts/{token}/terminal.json"),
                "missing or ambiguous terminal")
    result = record(root, "cache-retirement/result.json")
    require(result == current["result"] and result["state"] == "succeeded"
            and result["control_preservation"]["pin"] == pin and result["source_root"] == row["repo_root"]
            and all(result[k] == row[k] for k in ("owner", "task_id", "worktree_id")),
            "retirement receipt mismatch")
    return token


def qa_pin(root):
    # A cache can predate the final recreation. Require a successful QA
    # terminal on the exact container of a successful development attempt.
    current = record(root, "development/current.json")
    observed = regular(root / QA / ".fullmag-qa-abi").read_bytes()
    checks = set()
    for phase in ("verification", "development"):
        attempts = root / phase / "attempts"
        require(attempts.resolve(strict=True) == attempts, "linked attempt history")
        for folder in attempts.iterdir():
            if not re.fullmatch("[a-f0-9]{32}", folder.name):
                continue
            doc = record(folder, "terminal.json")
            require(doc.get("state") in ("succeeded", "failed-confirmed"), "unresolved attempt")
            if doc["state"] != "succeeded":
                continue
            require(doc["attempt"] == folder.name and doc["phase"] == phase
                    and doc["compose_project"] == current["compose_project"]
                    and doc["control_volume"] == current["control_volume"], "foreign QA history")
            if phase == "verification":
                container = doc.get("backend_container_id")
                if isinstance(container, str) and re.fullmatch("[a-f0-9]{64}", container):
                    checks.add(container)
            elif doc["backend_container"] in checks and compose_pin(root, doc) == observed:
                return observed
    raise ValueError("no successful pinned QA producer")


def compose_pin(root, current):
    path = regular(root / "development/attempts" / current["attempt"] / "compose.json")
    document = json.loads(path.read_bytes())
    encoded = json.dumps(document, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()
    require(hashlib.sha256(encoded).hexdigest() == current["config_sha256"], "changed QA configuration")
    env = document["services"]["backend"]["environment"]
    image = env["FULLMAG_TOOLCHAIN_IMAGE_ID"]
    cuda = env.get("FULLMAG_DEV_CUDA_ARCHITECTURES", "")
    require(re.fullmatch("sha256:[0-9a-f]{64}", image), "unknown QA toolchain")
    return hashlib.sha256(f"fullmag.qa-target.v1\n{image}\n{cuda}".encode()).hexdigest().encode()


def qa_tree(path, expected):
    require(path.resolve(strict=True) == path and path.is_dir() and path.stat().st_uid == QA_UID,
            "unsafe QA target")
    require(set(os.listdir(path)) <= {".fullmag-qa-abi", ".rustc_info.json", "backend-dev"}
            and regular(path / ".fullmag-qa-abi").read_bytes() == expected,
            "unrecognized QA layout")
    profile = path / "backend-dev"
    if os.path.lexists(profile):
        require(stat.S_ISDIR(profile.lstat().st_mode) and set(os.listdir(profile)) <= {
            ".cargo-artifact-lock", ".cargo-lock", ".cargo-build-lock", ".fingerprint",
            "build", "deps", "examples", "incremental"}, "unexpected QA profile")
    files = {}
    device = path.stat().st_dev
    for parent, dirs, names in os.walk(path, onerror=raise_error):
        for name in dirs + names:
            item = Path(parent) / name
            s = item.lstat()
            require(s.st_uid == QA_UID and s.st_dev == device and
                    (stat.S_ISDIR(s.st_mode) or stat.S_ISREG(s.st_mode)), "foreign QA entry")
            if stat.S_ISREG(s.st_mode):
                files.setdefault(s.st_ino, []).append(s.st_nlink)
    require(all(len(v) == v[0] for v in files.values()), "external QA hardlink")


def raise_error(error):
    raise error


def snapshot(root, members=None):
    # No symlink traversal. Exclude only the dedicated reproducible Cargo target.
    stamp = hashlib.sha256()
    size = 0
    for parent, dirs, files in os.walk(root, onerror=raise_error):
        dirs.sort()
        if Path(parent) == (root / QA).parent and "target" in dirs:
            dirs.remove("target")
        for name in dirs + sorted(files):
            path = Path(parent) / name
            s = path.lstat()
            require(stat.S_ISDIR(s.st_mode) or stat.S_ISREG(s.st_mode) or stat.S_ISLNK(s.st_mode),
                    "unsupported archive entry")
            if path == (root / QA).parent:
                # The excluded child changes directory timestamps on retirement.
                stamp.update(repr((s.st_ino, s.st_mode, s.st_uid, s.st_gid)).encode())
                continue
            if members is not None:
                members.append(os.fsencode("./" + str(path.relative_to(root))) + b"\0")
            stamp.update(repr((str(path.relative_to(root)), s.st_ino, s.st_size, s.st_mode,
                               s.st_mtime_ns, s.st_ctime_ns)).encode())
            size += s.st_size
            require(size <= LIMIT, "export exceeds bounded archive size")
    return stamp.hexdigest()


def sync(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def compare(root, archive, expected):
    require(digest(regular(archive)) == expected, "archive checksum mismatch")
    subprocess.run(["tar", "--compare", "--gzip", "--file", str(archive), "--numeric-owner"],
                   cwd=root, check=True, timeout=300, stdout=subprocess.DEVNULL)


def export(root, base, token):
    folder = base / token
    archive = folder / "records.tar.gz"
    members = []
    stamp = snapshot(root, members)
    if not os.path.lexists(folder):
        staging = Path(tempfile.mkdtemp(dir=base, prefix=".export-"))
        try:
            target = staging / archive.name
            subprocess.run(["tar", "--create", "--gzip", "--numeric-owner", "--one-file-system",
                            "--file", str(target), "--no-recursion", "--null", "-T", "-"],
                           input=b"".join(members), cwd=root, check=True, timeout=300)
            sync(target)
            sha = digest(target)
            compare(root, target, sha)
            require(snapshot(root) == stamp, "source changed during export")
            receipt = staging / "receipt.json"
            receipt.write_text(json.dumps(dict(sha256=sha, source=stamp, attempt=token,
                                                volume=root.parent.name, excluded=[QA])))
            sync(receipt)
            sync(staging)
            staging.rename(folder)
            sync(base)
        finally:
            if staging.exists():
                shutil.rmtree(staging)
    require(folder.resolve(strict=True) == folder, "archive path replaced")
    proof = record(folder, "receipt.json")
    require(proof["attempt"] == token and proof["volume"] == root.parent.name
            and proof["excluded"] == [QA] and proof["source"] == stamp, "archive identity mismatch")
    # tar --compare only checks supplied members. Also reject omitted records.
    require(digest(regular(archive)) == proof["sha256"], "archive checksum mismatch")
    with tarfile.open(archive, "r|gz") as reader:
        for member in members:
            entry = reader.next()
            require(entry and os.fsencode(entry.name) == member[:-1], "archive member mismatch")
        require(reader.next() is None, "additional archive members")
    compare(root, archive, proof["sha256"])
    require(snapshot(root) == stamp, "changed after archive verification")
    return proof


def retire_qa(root, row, confirm, target_id):
    target = root / QA
    if target_id is None:
        return "absent"
    if confirm != row["worktree_id"]:
        return "retained-confirmation-required"
    require(identity(target) == target_id, "QA directory replaced")
    qa_tree(target, qa_pin(root))
    require(shutil.rmtree.avoids_symlink_attacks, "unsafe recursive removal")
    shutil.rmtree(target)
    sync(target.parent)
    return "retired"


def worker(request):
    root, base = map(Path, (request["root"], request["base"]))
    row, store = request["row"], request["store"]
    require(os.geteuid() == 0 and Path("/proc/self/uid_map").read_text().split()[1] != "0",
            "requires rootless Podman user namespace")
    require(base.resolve(strict=True) == base and base.stat().st_uid == 0 and
            base.parent != root.parent and base.parent.parent == root.parent.parent,
            "unsafe archive destination")
    for line in Path("/proc/self/mountinfo").read_text().splitlines():
        require(str(root) not in line and str(base) not in line, "nested volume mount")
    with ExitStack() as stack:
        for name in ("operation.lock", "private/backend/.fullmag-backend-runtime.lock",
                     "private/frontend/cache/.fullmag-frontend-runtime.lock",
                     LEDGER + "HOST_INVENTORY_OWNER.lock", LEDGER + "WRITER.lock",
                     "runtime-control/runtime-services/OWNER.lock",
                     "runtime-control/runtime-services/LAUNCH.lock",
                     "runtime-control/runtime-services/STARTUP-GATE.lock"):
            lock(stack, root / name)
        archive_only = not request["retire"] and request["confirm"] is None
        token = validate(root, row, store, archive_only=archive_only)
        target = root / QA
        target_id = None
        if os.path.lexists(target):
            qa_tree(target, qa_pin(root))
            target_id = identity(target)
        proof = export(root, base, token)
        print(json.dumps({"archive": proof, "worker_pid": os.getpid()}), flush=True)
        # Parent repeats engine, consumer, registry and mount checks under these locks.
        answer = sys.stdin.readline().strip()
        require(answer == proof["sha256"], "archive not acknowledged")
        require(validate(root, row, store, archive_only=archive_only) == token, "retirement changed")
        state = retire_qa(root, row, request["confirm"], target_id)
        if request["retire"]:
            require(state == "absent" and snapshot(root) == proof["source"], "QA or payload remains")
            require(not os.path.lexists(target), "QA reappeared")
            require(digest(regular(base / token / "records.tar.gz")) == proof["sha256"],
                    "archive changed before retirement")
        print(json.dumps(dict(qa=state, archive=proof, removal_authorized=False)), flush=True)
        if request["retire"]:
            # Keep all native locks until non-forced removal or parent abort.
            sys.stdin.readline()


def observe(binding, root, base, pin, *, retiring=False, worker_pid=None):
    from docker_engine_inventory import inspect_consumers
    from docker_build_control import canonical
    from docker_cache_retirement import _inspect_volume
    name = pin["control_volume"]
    volume = _inspect_volume(name, None)
    fields = ("Name", "Driver", "Scope", "Labels", "Mountpoint", "CreatedAt", "Options")
    require(volume and volume["Mountpoint"] == str(root) and
            hashlib.sha256(canonical({k: volume.get(k) for k in fields})).hexdigest() == pin["volume_sha256"],
            "Podman volume changed since retirement")
    for path in (root, base):
        info, = json.loads(subprocess.check_output(
            binding.native_argv("volume", "inspect", path.parent.name), timeout=30))
        require(info["MountCount"] == 0 and info["Mountpoint"] == str(path)
                and not info["Options"] and info["Driver"] == "local", "mounted or foreign volume")
    for doc in inspect_consumers(binding, include_stopped=True).documents:
        for mount in doc["Mounts"]:
            for path in (root, base):
                source = Path(mount.get("Source") or ".")
                require(mount.get("Name") != path.parent.name and not (
                    source.is_absolute() and (path.is_relative_to(source) or source.is_relative_to(path))),
                    "live or stopped consumer")
    for line in Path("/proc/self/mountinfo").read_text().splitlines():
        require(all(str(p) not in line for p in (root, base)), "unexpected mount")
    for process in Path("/proc").glob("[0-9]*"):
        if process.name == str(worker_pid):
            continue
        for link in (process / "cwd", process / "exe", *(process / "fd").glob("*")):
            try:
                path = Path(os.readlink(link))
            except (FileNotFoundError, PermissionError, ProcessLookupError):
                continue
            require(not path.is_relative_to(root if retiring else root / QA), "retirement path in use")
    binding.recheck()


def release_volume(binding, row, result, approval):
    """Separate operator command after independent archive and WSL verification."""
    from bootstrap_docker_toolchain import control_volume_name
    project, pin = bind(row, binding.store_sha256)
    name = control_volume_name(project)
    prior = row.get("podman_archive", {})
    require(binding.engine == "podman" and prior.get("external_archive_verified") is True
            and prior["archive"] == result["archive"] and result["qa"] == "absent"
            and pin["control_volume"] == name == result["archive"]["volume"]
            and re.fullmatch("[a-f0-9]{64}", approval) and approval == result["archive"]["sha256"],
            "missing independent archive approval")
    binding.recheck()
    # Never force-detach a new consumer or remove a name on an uncertain retry.
    removed = subprocess.check_output(binding.native_argv("volume", "rm", name), text=True, timeout=90)
    require(removed.strip() == name, "removal outcome unconfirmed")
    remaining = subprocess.check_output(binding.native_argv("volume", "ls", "-q"), text=True, timeout=30)
    binding.recheck()
    require(name not in remaining.splitlines(), "volume still present")
    result.update(retired_volume=name, removal_authorized=True)


def primary_endpoint(main_repo, evidence):
    from docker_dev_host import podman_socket
    from fullmag_storage import storage_dotenv
    return evidence["endpoint"] == "unix://" + str(podman_socket(storage_dotenv(main_repo)))


def archive_locked(layout, row, confirm=None, *, retire=None):
    """The caller holds the per-worktree build lock through final acknowledgment."""
    from bootstrap_docker_toolchain import control_volume_name
    from docker_engine_inventory import engine_scope, podman_graph_capacity
    from podman_admission import effective_capacity, metadata_volume
    import fcntl

    key = row["worktree_id"]
    registry = Path(layout["storage_root"]) / "index" / (key + ".json")
    require(key == layout["worktree_id"] and confirm in (None, key), "wrong confirmation")
    if retire is not None:
        require(re.fullmatch("[a-f0-9]{64}", retire) and not confirm and row.get("podman_archive", {}).get("archive", {}).get("sha256") == retire
                and not os.path.lexists(row["repo_root"]), "requires archived and removed checkout")
    with engine_scope() as binding:
        project, pin = bind(row, binding.store_sha256)
        require(primary_endpoint(binding.main_checkout, row["docker_cache_retirement"]["engine_binding"])
                and binding.engine == "podman" and control_volume_name(project) == pin["control_volume"],
                "foreign control identity")
        base, store, _, graph = metadata_volume(binding, "control-archive", create=True)
        require(store == binding.store_sha256, "only the primary Podman store is supported")
        root = graph / "volumes" / pin["control_volume"] / "_data"
        with ExitStack() as stack:
            # One bounded export per physical store. Never hold a shared package lock.
            fd = os.open(base, os.O_DIRECTORY | os.O_NOFOLLOW)
            stack.callback(os.close, fd)
            fcntl.flock(fd, fcntl.LOCK_EX)
            require(effective_capacity(binding, podman_graph_capacity(binding))["available_bytes"]
                    > 22 * LIMIT, "insufficient headroom after reservations")
            observe(binding, root, base, pin, retiring=retire is not None)
            request = dict(root=str(root), base=str(base), row=row, store=store, confirm=confirm, retire=retire is not None)
            command = ["podman", "unshare", sys.executable, "-IB", str(Path(__file__).resolve()), "--worker"]
            with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as child:
                try:
                    child.stdin.write(json.dumps(request) + "\n")
                    child.stdin.flush()
                    first = child.stdout.readline()
                    require(first, "archive worker refused the group before publication")
                    message = json.loads(first)
                    proof = message["archive"]
                    require(re.fullmatch("[a-f0-9]{64}", proof["sha256"]), "invalid archive digest")
                    observe(binding, root, base, pin, retiring=retire is not None, worker_pid=message["worker_pid"])
                    require(json.loads(regular(registry).read_bytes()) == row, "registry changed")
                    prior = row.get("podman_archive", {})
                    if prior.get("external_archive_verified") is True:
                        require(prior["archive"] == proof and prior["archive_volume"] == base.parent.name,
                                "published evidence changed")
                    child.stdin.write(proof["sha256"] + "\n")
                    child.stdin.flush()
                    last = child.stdout.readline()
                    require(last, "archive worker refused the final operation")
                    result = json.loads(last)
                    require(result["archive"] == proof, "unexpected final archive")
                    if retire is not None:
                        require(row["podman_archive"]["archive_volume"] == base.parent.name,
                                "archive volume changed")
                        release_volume(binding, row, result, retire)
                        child.stdin.close()
                    require(child.wait(timeout=60) == 0, "export failed")
                finally:
                    child.stdin.close()
            return dict(result, archive_volume=base.parent.name, external_archive_verified=True)


def main():
    import fullmag_storage as storage
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worktree-id", required=True)
    parser.add_argument("--head", required=True)
    actions = parser.add_mutually_exclusive_group()
    actions.add_argument("--confirm-qa")
    actions.add_argument("--retire-after-wsl-verification", metavar="APPROVED_ARCHIVE_SHA256")
    args = parser.parse_args()
    require(re.fullmatch(r"[a-z0-9_-]+", args.worktree_id), "invalid worktree")
    layout = storage.resolve_layout(Path(__file__).resolve().parents[1])
    layout = dict(layout, worktree_id=args.worktree_id)
    with storage.build_lock(layout):
        row = record(Path(layout["storage_root"]), "index/" + args.worktree_id + ".json")
        require(row["head"] == args.head, "checkout changed")
        proof = archive_locked(layout, row, args.confirm_qa, retire=args.retire_after_wsl_verification)
        row["podman_archive"] = proof
        storage.atomic_json(Path(layout["storage_root"]) / "index" / (args.worktree_id + ".json"), row)
        print(json.dumps(proof, sort_keys=True))


if __name__ == "__main__":
    if sys.argv[1:] == ["--worker"]:
        os.umask(0o077)
        os.nice(15)
        worker(json.loads(sys.stdin.readline()))
    else:
        main()
