"""Managed, isolated Podman qualification for DEV storage, without an application build."""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import re
import socket
import subprocess
import sys
import time
import uuid

from docker_compose_identity import compose_source_identity
from docker_dev_host import podman_socket
from docker_engine_inventory import engine_scope, inspect_consumers
from fullmag_storage import storage_dotenv
import podman_admission as admission

OWNER = "com.fullmag.qualification"
ROOT = Path(__file__).resolve().parents[1]
GUEST = ["python3", "-B", "/qa/scripts/podman_storage_probes.py"]


def require(condition, detail):
    if not condition:
        raise RuntimeError(detail)


def compiler_overlap(rows):
    """Use only the interval between spawn and the last observed live child."""
    require(len(rows) == 3 and {row["index"] for row in rows} == {"0", "1", "2"}
            and all(row["writer"] is True and row["last_alive"] > row["start"] for row in rows)
            and all(len({row[k] for row in rows}) == 3 for k in ("key", "target", "inode", "sha256")),
            "unverified concurrent compiler outputs")
    duration = min(row["last_alive"] for row in rows) - max(row["start"] for row in rows)
    require(duration > 0, "no verified overlap between compilers")
    return duration


def verify_compiler_pair(old, new, first, previous, again):
    """Different images can ship the same rustc. Check the actual image transition separately."""
    require(old != new and first["image"] == new and previous["image"] == old
            and all(row["hit"] is False and isinstance(row.get("compiler"), str)
                    and row["compiler"].startswith("rustc ") for row in (first, previous))
            and all(first[k] == previous[k] for k in ("commit", "runtime"))
            and all(first[k] != previous[k] for k in ("key", "sha256"))
            and again == dict(first, hit=True, compiler=None),
            "image comparison needs two cold compiles of identical sources and a warm restore")


def verify_reader_pair(old, new, previous, current):
    modules = [row.get("module") for row in (previous, current)]
    require(old != new and all(isinstance(digest, str) and re.fullmatch(r"[a-f0-9]{64}", digest)
                               for digest in modules) and modules[0] != modules[1],
            "cross-version qualification requires two distinct images and package readers")


def testlab_scanner():
    """Use the provisioner's source verbatim, without a second copy of the scanner."""
    path = ROOT / "testlab/adapters/fullmag-provisioner/build-inventory.mjs"
    start, end = "const SCAN_ARTIFACTS_PY = [\n", '\n].join("\\n");'
    raw = path.read_text(encoding="utf-8")
    require(raw.count(start) == 1 and end in raw.split(start)[1], "unknown TestLab scanner format")
    lines = json.loads("[" + raw.split(start)[1].split(end)[0].rstrip().removesuffix(",") + "]")
    require(lines and all(isinstance(line, str) for line in lines), "invalid TestLab scanner")
    return "\n".join(lines)


def verified_store(binding, expected):
    primary = "unix://" + str(podman_socket(storage_dotenv(binding.main_checkout)))
    require(binding.engine == "podman" and binding.endpoint != primary and binding.store_sha256 == expected,
            "refusing qualification outside the explicitly pinned separate Podman socket")
    _, graph, store_id = admission._store(primary)
    _, selected, test_id = admission._store(binding.endpoint)
    require(store_id != test_id and test_id == expected and not graph.samefile(selected)
            and not graph.is_relative_to(selected) and not selected.is_relative_to(graph),
            "qualification needs an independent graph root")


def launch(binding, *args, data=None, native=False, timeout=180):
    if native:
        binding.recheck()
    argv = (binding.native_argv if native else binding.argv)(*args)
    result = subprocess.run(argv, input=data or b"", capture_output=True, timeout=timeout)
    if result.returncode:
        raise RuntimeError(str(args[:2]) + " " + (result.stderr or result.stdout).decode("utf8", "replace")[-1400:])
    return result.stdout.decode()


def fixture_labels(name, nonce, index):
    return {"org.fullmag.compose.project": name, "org.fullmag.source.project-id": nonce,
            "org.fullmag.source.worktree-id": f"qualification-{nonce}-{index}",
            "org.fullmag.source.checkout-kind": "worktree"}


def document(name, nonce, index, image):
    return {"name": name, "services": {"probe": {
        "container_name": name, "image": image, "pull_policy": "never",
        "entrypoint": [*GUEST, "serve"], "working_dir": "/qa", "user": "0:0",
        "network_mode": "pasta", "healthcheck": {"disable": True},
        "read_only": True, "cap_drop": ["ALL"], "security_opt": ["no-new-privileges:true"],
        "pids_limit": 96, "mem_limit": "1024m", "cpus": 1.0,
        "labels": {OWNER: nonce, **fixture_labels(name, nonce, index)}, "ports": ["127.0.0.1::8111"],
        "environment": {"PROBE_NONCE": nonce, "PROBE_INDEX": str(index), "TMPDIR": "/scratch",
                        "PYTHONDONTWRITEBYTECODE": "1", "PYTHONPATH": "/qa/scripts:/qa/docker/all-in-one",
                        "HOME": "/scratch", "NVIDIA_VISIBLE_DEVICES": "void"},
        "volumes": [f"{ROOT}:/qa:ro", "scratch:/scratch", "pool:/pool"]}},
        "volumes": {"scratch": {"external": True, "name": name + "-scratch"},
                    "pool": {"external": True, "name": "fullmag-qualification-" + nonce + "-pool"}}}


class Fixture:
    def __init__(self, binding, image, old):
        self.binding, self.image, self.old = binding, image, old
        self.nonce = uuid.uuid4().hex[:16]
        self.base = "fullmag-qualification-" + self.nonce
        self.members = {}
        self.volumes = []
        self.report = {"store": binding.store_sha256, "run": self.nonce,
                       "kind": "storage-fixture", "image": image}

    def call(self, *args, **kw):
        return launch(self.binding, *args, **kw)

    def inspect(self, kind, key):
        if kind == "container" and re.fullmatch(r"[a-f0-9]{64}", key):
            row, = inspect_consumers(self.binding, [key]).documents
            return row
        rows = json.loads(self.call(kind, "inspect", key))
        require(len(rows) == 1, "ambiguous inspection")
        return rows[0]

    def volume(self, name):
        require(name not in self.call("volume", "ls", "--format", "{{.Name}}").splitlines(), "volume collision")
        self.call("volume", "create", "--label", OWNER + "=" + self.nonce, name)
        row = self.inspect("volume", name)
        require(row["Labels"] == {OWNER: self.nonce} and row["Driver"] == "local"
                and not row.get("Options"), "unexpected fixture volume")
        self.volumes.append((name, row))

    def verify(self, i, *, running=True):
        return self.verify_document(i, self.inspect("container", self.members[i]["id"]), running=running)

    def verify_document(self, i, row, *, running, pin=None):
        item = self.members[i] if pin is None else pin
        require(row["Id"] == item["id"] and row["Config"]["Labels"][OWNER] == self.nonce
                and row["Config"]["Labels"]["com.docker.compose.project"] == item["name"]
                and row["Config"]["Labels"].get("com.docker.compose.service") == "probe"
                and row.get("HostConfig", {}).get("ReadonlyRootfs") is True
                and all(row["Config"]["Labels"].get(k) == v
                        for k, v in fixture_labels(item["name"], self.nonce, i).items())
                and row["Image"].removeprefix("sha256:") == item["image"].removeprefix("sha256:")
                and row["State"]["Running"] is running and row["State"]["StartedAt"] == item["start"],
                "probe identity changed")
        mounts = {m["Destination"]: m for m in row["Mounts"]}
        require(len(row["Mounts"]) == 3 and set(mounts) == {"/qa", "/pool", "/scratch"}
                and mounts["/qa"]["Type"] == "bind" and mounts["/qa"]["Source"] == str(ROOT)
                and mounts["/qa"]["RW"] is False, "probe bind or mount inventory changed")
        roots = {name: doc["Mountpoint"] for name, doc in self.volumes}
        for target, name in (("/pool", self.base + "-pool"), ("/scratch", item["name"] + "-scratch")):
            mount = mounts[target]
            require(mount["Type"] == "volume" and mount.get("Name") == name
                    and mount.get("Source") == roots[name] and mount["RW"] is True
                    and mount.get("SubPath") == "", "probe volume drift")
        return row

    def start(self, i, image):
        name = f"{self.base}-{i}"
        self.volume(name + "-scratch")
        spec = document(name, self.nonce, i, image)
        try:
            self.call("compose", "--project-name", name, "-f", "-", "up", "--detach",
                      "--no-build", "--pull", "never", "--no-recreate", data=json.dumps(spec).encode())
        except RuntimeError:
            if name in self.call("ps", "-a", "--format", "{{.Names}}").splitlines():
                original = self.inspect("container", name)
                cid = original["Id"]
                require(re.fullmatch(r"[a-f0-9]{64}", cid), "ambiguous failed probe ID")
                row = self.inspect("container", cid)
                pin = dict(name=name, id=cid, start=original["State"]["StartedAt"], image=image)
                self.verify_document(i, row, running=False, pin=pin)
                if row["State"]["Status"] in {"created", "exited", "configured"}:
                    self.call("rm", cid)
            raise
        row = self.inspect("container", name)
        item = dict(name=name, id=row["Id"], start=row["State"]["StartedAt"], image=image)
        self.members[i] = item
        row = self.verify(i)
        address, = row["NetworkSettings"]["Ports"]["8111/tcp"]
        require(address["HostIp"] == "127.0.0.1", "probe exposed outside loopback")
        item["port"] = int(address["HostPort"])
        self.ping(i)

    def ping(self, i):
        for retry in range(50):
            try:
                with socket.create_connection(("127.0.0.1", self.members[i]["port"]), timeout=2) as sock:
                    require(sock.makefile().readline().strip() == self.nonce, "wrong loopback peer")
                return
            except OSError:
                if retry == 49:
                    raise
                time.sleep(0.1)

    def probe(self, i, action, *arguments):
        result = self.call("exec", self.members[i]["id"], *GUEST, action, *arguments, timeout=300)
        return json.loads(result.splitlines()[-1])

    def stop(self, i):
        row = self.verify(i)
        self.call("stop", "--time", "10", row["Id"])
        self.verify(i, running=False)
        self.members[i]["stopped"] = True

    def clean(self):
        for i in list(self.members):
            if not self.members[i].get("stopped"):
                self.stop(i)
            row = self.verify(i, running=False)
            self.call("rm", row["Id"])
        for name, old in self.volumes:
            self.clean_volume(name, old)
        self.binding.recheck()

    def clean_volume(self, name, old):
        current = self.inspect("volume", name)
        require(all(old[k] == current[k] for k in ("Name", "Labels", "Mountpoint", "CreatedAt"))
                and not self.call("ps", "-aq", "--filter", "volume=" + name).strip(), "volume still in use")
        self.call("volume", "rm", name)

    def tag(self):
        # Only the disposable fixture alias may be removed. The production
        # retirement path continues to block every container-pinned image.
        ref = "localhost/" + self.base + ":alias"
        before = self.inspect("image", self.image)
        require(ref not in (before.get("RepoTags") or []) and before.get("RepoTags"), "alias conflict")
        for _ in range(2):
            self.call("image", "tag", self.image, ref)
            require(self.inspect("image", ref)["Id"] == self.image, "alias moved")
            self.call("untag", self.image, ref, native=True)
            after = self.inspect("image", self.image)
            require(sorted(after["RepoTags"]) == sorted(before["RepoTags"]), "primary tags drifted")
            for i in (0, 1, 2):
                self.verify(i)
                self.ping(i)
        return dict(alias_cycles=2, preserved_consumers=3)

    def standalone(self, index, mode, image):
        name = f"{self.base}-{index}"
        self.volume(name + "-scratch")
        spec = document(name, self.nonce, index, image)
        service = spec["services"]["probe"]
        del service["ports"]
        service.update(network_mode="none", entrypoint=[*GUEST, mode])
        result = self.call("compose", "--project-name", name, "-f", "-", "run", "--rm",
                           "--no-deps", "--pull", "never", "-T", "probe",
                           data=json.dumps(spec).encode(), timeout=480)
        return json.loads(result.splitlines()[-1])

    def contracts(self):
        self.volume(self.base + "-pool")
        rows = self.standalone(0, "contracts", self.image)
        self.report["contracts"] = rows
        return all(item["passed"] and not item["skipped"] for item in rows.values())

    def cycles(self):
        require(self.old and self.old != self.image, "two distinct images required")
        self.volume(self.base + "-pool")
        checkpoints = []
        first = None
        with ThreadPoolExecutor(1) as executor:
            contracts = executor.submit(self.standalone, 0, "contracts", self.image)
            for n in range(1, 51):
                image = self.old if n >= 46 and n % 2 == 0 else self.image
                row = self.standalone(n, "cycle", image)
                if first is None:
                    first = row
                require(row["cycle"] == n and row["project"] == first["project"]
                        and row["pinned_bytes"] == first["pinned_bytes"], "cycle balance drift")
                scratch = next(item for item in self.volumes if item[0] == f"{self.base}-{n}-scratch")
                self.clean_volume(*scratch)
                self.volumes.remove(scratch)
                if n in (1, 10, 25, 50):
                    checkpoints.append(row)
                    print(json.dumps({"checkpoint": row}), flush=True)
            self.report["contracts"] = contracts.result()
        self.report.update(T14=checkpoints, T13=first["project"])
        return all(item["passed"] and not item["skipped"] for item in self.report["contracts"].values())

    def pressure(self):
        rows = {}
        for index, step, expected in ((0, "crash", [1, 0, 55]), (1, "queue", [1, 1, 55]),
                                      (2, "overtake", [1, 2, 55]), (2, "reconcile", [0, 2, 0]),
                                      (1, "admit", [0, 1, 0]), (2, "finish", [0, 0, 0])):
            rows[step] = self.probe(index, "pressure", step)
            require(rows[step] == expected, "cross-group recovery or queue order differs")
        return rows

    def migration(self):
        def read(index, step):
            return self.probe(index, "migration", step)

        old = read(3, "old")
        require(old == read(0, "upgrade"), "upgrade changed payload")
        new = read(0, "new")
        require(new == read(3, "downgrade"), "downgrade changed payload")
        require(not read(3, "gc-old"), "legacy GC evicted active entries below limit")
        require(old == read(3, "rollback") and new == read(0, "reopen"), "version rollback changed bytes")
        evicted = read(0, "gc-new")
        previous = read(3, "retry")
        require(evicted and previous in ("miss", new) and new == read(0, "recovered"),
                "eviction broke reader compatibility")
        require(read(3, "check") == [old] * 3 + [new] * 3, "pinned generations changed")
        return dict(old=old, new=new, evicted=len(evicted), previous=previous)

    def verify_consumers(self, docs):
        import copy
        import docker_cache_retirement as retirement
        from docker_group_close import _compare

        def rejected(call):
            try:
                call()
            except retirement.CacheRetirementError:
                return
            raise RuntimeError("incorrectly admitted a conflicting volume or unverified helper")

        def check(doc, helpers):
            retirement._check_consumers([doc], identity, [], None, set(), helpers,
                                        protected_control_volume=self.base + "-pool")

        by_id = {row["Id"]: row for row in docs}
        identity = dict(worktree_id=f"qualification-{self.nonce}-0", project_id=self.nonce,
                        compose_project=self.members[0]["name"])
        live = compose_source_identity(ROOT)
        actual = dict(live, compose_project=live["project_name"])
        members = [by_id[self.members[i]["id"]] for i in range(3)]
        require(not any(retirement._group_match(r, actual) for r in members), "probe shadows real DEV")
        helper, foreign, stopped = members
        for i, row in enumerate(members):
            self.verify_document(i, row, running=i != 2)
        self.ping(0)
        check(helper, {self.members[0]["id"]})
        for row in members:
            rejected(lambda: check(row, set()))
        mounts = [m for m in stopped["Mounts"] if m["Type"] == "volume"]
        specs = [dict(type="volume", source=m["Name"], target=m["Destination"], read_only=not m["RW"])
                 for m in mounts]
        document = dict(services=dict(backend=dict(volumes=specs)),
                        volumes={m["Name"]: dict(name=m["Name"]) for m in mounts})
        _compare(stopped, stopped, document, "backend")
        wrong = copy.deepcopy(document)
        wrong["volumes"][self.members[2]["name"] + "-scratch"]["name"] = self.members[1]["name"] + "-scratch"
        rejected(lambda: _compare(stopped, stopped, wrong, "backend"))
        return dict(running=2, stopped=1, foreign=foreign["Id"], helper=helper["Id"], drift_rejected=True)

    def helper_roles(self):
        """Exercise the actual initializer and TestLab inventory payloads on fresh volumes."""
        import hashlib
        import docker_backend_volume_cache as cache
        import docker_cache_retirement as retirement
        import docker_shared_build_storage as shared

        key = hashlib.sha256(self.base.encode()).hexdigest()
        descriptors = shared.volume_descriptors(self.nonce)
        names = {role: self.base + "-role-" + role for role in descriptors}
        for name in names.values():
            self.volume(name)
        roots = {name: doc["Mountpoint"] for name, doc in self.volumes}
        package = names[shared.PACKAGE_ROLE]
        target = dict(name=package, mountpoint=roots[package])
        identity = dict(worktree_id=self.base, project_id=self.nonce, compose_project=self.base)
        report = {}
        for role in ("initializer", "inventory-scan"):
            init = role == "initializer"
            labels = {OWNER: self.nonce}
            env = {"NVIDIA_VISIBLE_DEVICES": "void"}
            if init:
                labels.update(shared.initializer_labels(self.nonce, key))
                env.update(shared.initializer_environment(key))
                source = shared.INITIALIZER_SCRIPT
            else:
                labels["com.fullmag.valid-provisioner.helper"] = role
                source = testlab_scanner()
            name = self.base + "-" + role
            volumes = list(names) if init else [shared.PACKAGE_ROLE]
            spec = {"name": name, "services": {"probe": {
                "container_name": name, "image": self.image, "pull_policy": "never",
                "entrypoint": ["/bin/bash", "-euc"] if init else ["/usr/local/bin/python3", "-B", "-c"],
                "command": [source.replace("$", "$$")], "user": "0:0" if init else "65532:65532",
                "network_mode": "none", "healthcheck": {"disable": True}, "read_only": True,
                "cap_drop": ["ALL"], "cap_add": ["CHOWN", "DAC_OVERRIDE", "FOWNER"] if init else [],
                "security_opt": ["no-new-privileges:true"], "pids_limit": 64, "mem_limit": "256m",
                "labels": labels, "environment": env,
                "volumes": [dict(type="volume", source=r, target=descriptors[r]["target"],
                                 read_only=not init, volume={"nocopy": True}) for r in volumes]}},
                    "volumes": {r: {"external": True, "name": names[r]} for r in volumes}}
            self.call("compose", "--project-name", name, "-f", "-", "create", "--no-build",
                      "--pull", "never", data=json.dumps(spec).encode())
            cid = self.inspect("container", name)["Id"]

            def inspect_role():
                row, = inspect_consumers(self.binding, [cid]).documents
                actual = row["Config"]["Labels"]
                require(row["Id"] == cid and row["Image"].removeprefix("sha256:") == self.image[7:]
                        and row["State"]["Running"] is False
                        and actual.get("com.docker.compose.project") == name
                        and actual.get("com.docker.compose.service") == "probe"
                        and all(actual.get(k) == v for k, v in labels.items()), "role helper identity changed")
                expected = {(names[r], roots[names[r]], descriptors[r]["target"], init, "") for r in volumes}
                observed = {(m.get("Name"), m.get("Source"), m["Destination"], m["RW"], m.get("SubPath"))
                            for m in row["Mounts"] if m["Type"] == "volume"}
                require(len(row["Mounts"]) == len(expected) and observed == expected, "role mounts changed")
                return row

            row = inspect_role()
            try:
                require(row["HostConfig"].get("ReadonlyRootfs") is True
                        and row["Config"]["User"] == spec["services"]["probe"]["user"]
                        and row["Config"]["Cmd"] == [source], "role command or user mismatch")
                output = self.call("start", "-a", cid, timeout=60)
                row = inspect_role()
                require(row["State"]["ExitCode"] == 0, "helper failed")
                if init:
                    shared.validate_initializer_receipt(output, key)
                    cache._assert_shared_package_mounts(
                        row, row["Config"], row["Config"]["Labels"], row["Mounts"],
                        dict(project_id=self.nonce, volume_names={cache.PACKAGE_VOLUME_ROLE: package}),
                        roots[package])
                else:
                    require(json.loads(output) == {"packages": []}, "unexpected TestLab scan result")
                # Neither role owns the retirement lease, even with correct labels and exit status.
                try:
                    retirement._check_consumers([row], identity, [], target, {key}, set())
                except retirement.CacheRetirementError as error:
                    require("Unknown shared package consumer" in str(error), "unexpected role rejection")
                else:
                    raise RuntimeError("unleased helper bypassed retirement")
                report[role] = dict(id=cid, blocked_while_attached=True,
                                    payload_sha256=hashlib.sha256(source.encode()).hexdigest())
            finally:
                inspect_role()
                self.call("rm", cid)
            rows = inspect_consumers(self.binding, retry_vanished=True).documents
            require(all(r["Id"] != cid for r in rows), "helper still attached")
            retirement._check_consumers(rows, identity, [], target, {key}, set())
            report[role]["unblocked_after_detach"] = True
        return report

    def compilers(self):
        """Compile small, unrelated test programs on three isolated scratch volumes."""
        require(self.old is not None, "two different pinned image identities are required")
        self.volume(self.base + "-pool")
        for i in range(3):
            self.start(i, self.image)
        ports = [v["port"] for v in self.members.values()]
        require(len(set(ports)) == 3, "ports collided")
        with ThreadPoolExecutor(3) as executor:
            rows = list(executor.map(lambda i: self.probe(i, "compile"), range(3)))
        self.report["T03"] = dict(ports=ports, overlap_ns=compiler_overlap(rows), rows=rows)
        self.stop(0)
        for i in (1, 2):
            self.verify(i)
            self.ping(i)
        self.report["T04"] = self.probe(1, "compile-keys", self.image, self.old)
        # The key matrix above varies fields synthetically. Cross an actual
        # image boundary as well and authenticate the container before and after each exec.
        self.start(3, self.old)
        pair = {}
        for i, leg in ((1, "current"), (3, "previous"), (1, "repeat")):
            self.verify(i)
            pair[leg] = self.probe(i, "image-compiler", self.members[i]["image"], leg)
            self.verify(i)
        verify_compiler_pair(self.old, self.image, pair["current"], pair["previous"], pair["repeat"])
        self.report["T04_images"] = dict(legs=pair, previous=dict(self.members[3]),
                                         rustc_version_changed=pair["current"]["compiler"] != pair["previous"]["compiler"],
                                         cuda_compile=False, fullmag_reuse="NOT VERIFIED")
        self.stop(3)
        for i in (1, 2):
            self.verify(i)
            self.ping(i)
        self.report["T03"]["survivors"] = [dict(self.members[i]) for i in (1, 2)]
        return True

    def exercise(self):
        self.volume(self.base + "-pool")
        for i in range(3):
            self.start(i, self.image)
        ports = [v["port"] for v in self.members.values()]
        require(len(set(ports)) == 3, "ports collided")
        with ThreadPoolExecutor(4) as executor:
            for label, action in [("T02", "same"), ("T03", "different")]:
                results = list(executor.map(lambda i: self.probe(i, action), range(3)))
                count = 1 if action == "same" else 3
                require(sum(item["writer"] for item in results) == count
                        and len({item["target"] for item in results}) == 3
                        and len({item["inode"] for item in results}) == count
                        and len({item["sha256"] for item in results}) == count, "incorrect sharing")
                overlap = min(item["end"] for item in results) - max(item["start"] for item in results)
                if action == "different":
                    require(overlap > 0, "serialized unrelated publications")
                self.report[label] = dict(producers=count, ports=ports, overlap_ns=overlap, rows=results)
            self.report["T04"] = self.probe(0, "input-keys")
            self.report["T05"] = self.probe(0, "rotate")
            original = self.probe(1, "lookup")
            restored = self.probe(2, "restore")
            require(original["rollback"] == restored["restored"], "incorrect reference handoff")
            self.report["T06"] = {**original, **restored}
            exported = self.probe(0, "export-control")
            require(re.fullmatch("[0-9a-f]{64}", exported["sha256"]), "invalid archive digest")
            restored = self.probe(2, "restore-control", exported["sha256"])
            require(restored["sha256"] == exported["sha256"] and restored["removal_authorized"] is False,
                    "invalid control readback")
            project = self.probe(1, "project")
            require(self.probe(2, "project") == project, "independent project readback differs")
            self.report["T13"] = dict(project=project, control=restored)
            neighbor = self.verify(1)
            tests = executor.submit(self.probe, 0, "contracts")
            self.report["T11"] = self.probe(1, "history")
            gc = executor.submit(self.probe, 2, "pulse")
            completed = gc.result()
            require(not tests.done(), "QA did not overlap GC")
            after = self.verify(1)
            self.ping(1)
            self.report["T10"] = dict(gc=completed, qa_pending=True, neighbor_id=neighbor["Id"],
                                      before=neighbor["State"]["StartedAt"], after=after["State"]["StartedAt"])
            self.report["T15"] = self.probe(1, "paired")
            self.report["contracts"] = tests.result()
        self.report["T09"] = self.pressure()
        self.report["T16"] = self.tag()
        self.stop(2)
        docs = inspect_consumers(self.binding).documents
        attached = {d["Id"]: d["State"]["Running"] for d in docs
                    if any(m.get("Name") == self.base + "-pool" for m in d["Mounts"])}
        require(attached == {m["id"]: i != 2 for i, m in self.members.items()}, "lost stopped consumer")
        self.report["T07"] = self.verify_consumers(docs)
        self.report["T07"]["roles"] = self.helper_roles()
        for i in (0, 1):
            self.verify(i)
            self.ping(i)
        if self.old:
            self.start(3, self.old)
            self.report["T12"] = {"old": self.old, "new": self.image,
                                  "previous": self.probe(3, "image-reader"),
                                  "current": self.probe(0, "image-reader")}
            verify_reader_pair(self.old, self.image, self.report["T12"]["previous"], self.report["T12"]["current"])
            require(self.report["T12"]["current"]["outcome"] == "verified-restore", "new reader failed")
            self.ping(0)
            self.ping(3)
            self.report["T12"]["migration"] = self.migration()
            self.verify(0)
            self.verify(3)
        return all(item["passed"] and not item["skipped"] for item in self.report["contracts"].values())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--store", required=True)
    parser.add_argument("--image", required=True)
    parser.add_argument("--old-image")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--compilers", action="store_true")
    modes.add_argument("--cycles", action="store_true")
    modes.add_argument("--contracts-only", action="store_true")
    modes.add_argument("--helper-roles", action="store_true")
    modes.add_argument("--fault-matrix", action="store_true")
    args = parser.parse_args()
    require(args.old_image != args.image, "old and new image IDs must differ")
    with engine_scope() as binding:
        verified_store(binding, args.store)
        fixture = Fixture(binding, args.image, args.old_image)
        for image in filter(None, [args.image, args.old_image]):
            require(re.fullmatch("sha256:[0-9a-f]{64}", image)
                    and fixture.inspect("image", image)["Id"] == image, "invalid image pin")
        project = compose_source_identity(ROOT)["project_name"]
        require(project.startswith("fullmag-worktree-"), "qualification requires a registered worktree")
        op = dict(receipt=dict(phase="verification", attempt=uuid.uuid4().hex, compose_project=project,
                              fixture=fixture.nonce), helper_container_id=args.image, daemon_pending=False)
        print(json.dumps(fixture.report), flush=True)
        admission.begin(binding, op)
        try:
            admission.recheck(op)
            if args.compilers:
                ok = fixture.compilers()
            elif args.cycles:
                ok = fixture.cycles()
            elif args.helper_roles:
                fixture.report["T07"] = fixture.helper_roles()
                ok = True
            elif args.fault_matrix:
                fixture.volume(fixture.base + "-pool")
                rows = fixture.standalone(0, "fault-matrix", fixture.image)
                fixture.report["T08"] = rows
                ok = bool(rows) and all(0 < row["total"] == row["passed"] for row in rows.values())
            elif args.contracts_only:
                ok = fixture.contracts()
            else:
                ok = fixture.exercise()
        finally:
            print(json.dumps(fixture.report), flush=True)
            fixture.clean()
            op["receipt"]["disk_dispatch_confirmed"] = True
            op["receipt"]["state"] = "succeeded" if locals().get("ok") else "failed-confirmed"
            admission.finish(binding, op, op["receipt"])
        return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
