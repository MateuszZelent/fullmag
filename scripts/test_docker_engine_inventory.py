"""Engine selection, mount evidence and drift checks without a daemon."""
from copy import deepcopy
import json
import os
import sys
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import docker_dev_host as host
import docker_engine_inventory as engine

ID = "e" * 64
GROUP = "groups/" + "f" * 64
VOLUME = "fullmag-shared-packages-v1-" + "0" * 24
ROOT = "/var/lib/containers/storage/volumes/" + VOLUME + "/_data"


def backend(identifier=ID, *, active=True):
    mounts = [{"Type": "volume", "Name": VOLUME, "Destination": target, "Source": ROOT, "RW": True}
              for target in ("/opt/fullmag/package", "/opt/fullmag/shared-backend")]
    return {"Id": identifier, "Config": {"Labels": {}}, "Mounts": mounts,
            "State": {"Running": active}, "Image": "sha256:" + "3" * 64}


def native(row):
    record = deepcopy(row)
    record["Mounts"][0]["SubPath"] = GROUP
    record["Mounts"].reverse()
    return record


class Fixture:
    def __init__(self):
        self.rows = [backend(f"{i:064x}", active=i != 4) for i in range(5)]
        self.native = list(reversed([native(row) for row in self.rows]))
        self.socket = (123, 456)
        self.store = "podman-v1-" + "c" * 64
        self.version = "6.1.0"
        self.podman = True
        self.calls = []
        self.daemon = "docker-desktop-test-id"
        self.endpoint = ("npipe:////./pipe/dockerDesktopLinuxEngine" if os.name == "nt"
                         else "unix:///var/run/docker.sock")

    def __call__(self, argv):
        self.calls.append(argv)
        def output(obj):
            return json.dumps(obj)
        if "version" in argv:
            name = "Podman Engine" if self.podman else "Engine"
            return output({"Version": self.version, "ApiVersion": "1.48",
                           "Components": [{"Name": name, "Version": self.version}]})
        if "context" in argv:
            return output({"Name": "desktop-linux" if "desktop-linux" in argv else "default", "Endpoints": {"docker": {"Host": self.endpoint}}})
        if "info" in argv:
            if argv[0] == "podman":
                return output({"host": {"security": {"rootless": True}},
                               "store": {"graphRoot": "/home/user/.local/share/containers/storage"}})
            return output({"ID": self.daemon, "DockerRootDir": "/var/lib/docker", "OSType": "linux",
                           "OperatingSystem": getattr(self, "platform", "Linux")})
        if "ps" in argv:
            rows = self.rows if "--all" in argv else [r for r in self.rows if r["State"]["Running"]]
            return "\n".join(row["Id"] for row in rows)
        if "inspect" in argv:
            data = self.native if argv[0] == "podman" else self.rows
            return output([row for row in data if row["Id"] in argv])
        raise AssertionError(f"Unexpected mutation: {argv}")


class EngineFixture(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.repo = Path(temporary.name)
        (self.repo / ".env").write_text("FULLMAG_CONTAINER_ENGINE=podman\n")
        self.fixture = Fixture()
        for context in (
            patch.dict(os.environ, {}, clear=True),
            patch.object(engine.getpass, "getuser", return_value="windows-user"),
            patch.object(engine, "_capture", self.fixture),
            patch.object(engine, "_socket_identity", side_effect=lambda *a, **k: self.fixture.socket),
            patch.object(engine, "_podman_store", side_effect=lambda *a: self.fixture.store),
        ):
            context.start()
            self.addCleanup(context.stop)


@unittest.skipUnless(sys.platform.startswith("linux"), "Rootless Podman and WSL use Linux UID and socket paths")
class EngineInventoryTests(EngineFixture):
    def test_parallel_podman_reads_still_reject_a_socket_replacement(self):
        import threading
        original = engine.resolve_engine(self.repo)
        for replace in (False, True):
            barrier = threading.Barrier(2, timeout=3)

            def observe(argv):
                result = self.fixture(argv)
                if "version" in argv or "info" in argv:
                    barrier.wait()
                    if replace and "version" in argv:
                        self.fixture.socket = (123, 457)
                return result

            with patch.object(engine, "_capture", side_effect=observe):
                if replace:
                    with self.assertRaises(engine.EngineError):
                        original.recheck()
                else:
                    original.recheck()

    def test_probe_create_failure_does_not_remove_a_foreign_stopped_service(self):
        import qualify_podman_storage as qa
        image = "sha256:" + "a" * 64
        with engine.engine_scope(self.repo) as pin:
            probe = qa.Fixture(pin, image, None)
        name = probe.base + "-0"
        labels = {qa.OWNER: probe.nonce, **qa.fixture_labels(name, probe.nonce, 0),
                  "com.docker.compose.project": name, "com.docker.compose.service": "stranger"}
        row = dict(Id=ID, Config=dict(Labels=labels), State=dict(Running=False, StartedAt="", Status="exited"),
                   Image=image, Mounts=[], HostConfig=dict(ReadonlyRootfs=True))
        events = []

        def observed(*args, **kwargs):
            events.append(args[0])
            if args[0] == "compose":
                raise RuntimeError("compose failed")
            return name

        with patch.object(probe, "volume"), patch.object(probe, "inspect", return_value=row), \
                patch.object(probe, "call", observed), self.assertRaises(RuntimeError):
            probe.start(0, image)
        self.assertNotIn("rm", events)

    def test_probe_authority_requires_full_identity_and_exact_mounts(self):
        import qualify_podman_storage as qa
        image = "sha256:" + "a" * 64
        with engine.engine_scope(self.repo) as pin:
            probe = qa.Fixture(pin, image, None)
        name = probe.base + "-0"
        probe.members[0] = dict(id=ID, name=name, start="pinned", image=image)
        mounts = [dict(Type="bind", Destination="/qa", Source=str(qa.ROOT), RW=False)]
        for target, volume in (("/pool", probe.base + "-pool"), ("/scratch", name + "-scratch")):
            probe.volumes.append((volume, {"Mountpoint": ROOT + volume}))
            mounts.append(dict(Type="volume", Name=volume, Destination=target,
                               Source=ROOT + volume, RW=True, SubPath=""))
        labels = {qa.OWNER: probe.nonce, **qa.fixture_labels(name, probe.nonce, 0),
                  "com.docker.compose.project": name, "com.docker.compose.service": "probe"}
        row = dict(Id=ID, Config=dict(Labels=labels), State=dict(Running=True, StartedAt="pinned"),
                   Image=image, Mounts=mounts, HostConfig=dict(ReadonlyRootfs=True))
        with patch.object(probe, "inspect", return_value=row):
            self.assertEqual(probe.verify(0), row)
        for key, value in (("Source", "/elsewhere"), ("RW", False), ("SubPath", "group")):
            wrong = deepcopy(row)
            wrong["Mounts"][1][key] = value
            with self.subTest(key=key), patch.object(probe, "inspect", return_value=wrong):
                with self.assertRaises(RuntimeError):
                    probe.verify(0)
        for mutation in ("extra", "duplicated", "service", "writable", "missing-subpath"):
            wrong = deepcopy(row)
            if mutation in ("extra", "duplicated"):
                wrong["Mounts"].append(dict(wrong["Mounts"][0], Destination=(
                    "/extra" if mutation == "extra" else "/qa")))
            elif mutation == "service":
                wrong["Config"]["Labels"]["com.docker.compose.service"] = "stranger"
            elif mutation == "missing-subpath":
                del wrong["Mounts"][2]["SubPath"]
            else:
                wrong["HostConfig"]["ReadonlyRootfs"] = False
            with self.subTest(mutation=mutation), patch.object(probe, "inspect", return_value=wrong):
                with self.assertRaises(RuntimeError):
                    probe.verify(0)

    def test_image_change_needs_a_cold_compile_on_each_image_then_exact_warm_restore(self):
        from qualify_podman_storage import verify_compiler_pair
        old, new = 'sha256:' + '1' * 64, 'sha256:' + '2' * 64
        first = dict(image=new, commit='a' * 40, runtime='b' * 64, key='c' * 64, compiler='rustc qa',
                     sha256='d' * 64, hit=False)
        previous = dict(first, image=old, key='e' * 64, sha256='f' * 64)
        again = dict(first, hit=True, compiler=None)
        verify_compiler_pair(old, new, first, previous, again)
        for key, value in (("hit", True), ("compiler", None), ("image", new), ("key", first["key"]),
                           ("sha256", first["sha256"]), ("runtime", '0' * 64), ("commit", '0' * 40)):
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                verify_compiler_pair(old, new, first, dict(previous, **{key: value}), again)
        with self.assertRaises(RuntimeError):
            verify_compiler_pair(old, new, first, previous, dict(again, sha256=previous["sha256"]))

    def test_compiler_overlap_requires_concurrent_distinct_published_binaries(self):
        from qualify_podman_storage import compiler_overlap
        rows = [dict(index=str(i), start=100 + i, last_alive=200 + i, writer=True, target=i+5,
                     sha256=str(i)*64, key=str(i+4)*64, inode=20+i) for i in range(3)]
        self.assertEqual(compiler_overlap(rows), 98)
        for key, value in (("last_alive", 102), ("start", 203), ("key", rows[1]["key"]),
                           ("writer", False), ("target", 6), ("inode", 21), ("sha256", rows[1]["sha256"])):
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                compiler_overlap([dict(rows[0], **{key: value}), *rows[1:]])
        with self.assertRaises(RuntimeError):
            compiler_overlap(rows[:-1])

    def test_interoperability_needs_distinct_images_and_reader_hashes(self):
        from qualify_podman_storage import verify_reader_pair
        old, new = "sha256:" + "1" * 64, "sha256:" + "2" * 64
        a, b = {"module": "a" * 64}, {"module": "b" * 64}
        verify_reader_pair(old, new, a, b)
        for args in ((old, old, a, b), (old, new, a, a), (old, new, a, {})):
            with self.subTest(args=args), self.assertRaises(RuntimeError):
                verify_reader_pair(*args)

    def test_activation_proves_subpaths_from_native_inspect(self):
        import docker_volume_activate as activate
        identifier = self.fixture.rows[0]["Id"]
        with engine.engine_scope(self.repo), patch.object(activate, "docker_capture") as capture:
            capture.return_value.stdout = json.dumps(self.fixture.rows[:1]).encode()
            rows = json.loads(activate._docker_text("inspect", identifier))
            self.assertEqual(rows[0]["Mounts"][0]["SubPath"], GROUP)
            self.fixture.native[-1]["Mounts"][-1]["SubPath"] = "../control"
            with self.assertRaises(engine.EngineError):
                activate._docker_text("inspect", identifier)

    def test_podman_joins_five_pairs_by_full_id_including_stopped(self):
        with engine.engine_scope(self.repo) as pin:
            self.assertEqual(pin.engine, "podman")
            snap = engine.inspect_consumers(pin)
            self.assertEqual([r["Id"] for r in snap.documents], [r["Id"] for r in self.fixture.rows])
            self.assertFalse(snap.documents[-1]["State"]["Running"])
            for document in snap.documents:
                package, root = document["Mounts"]
                self.assertEqual(package["SubPath"], GROUP)
                self.assertEqual(package["Source"], ROOT + "/" + GROUP)
                self.assertEqual(root["Source"], ROOT)
            self.assertEqual(len(engine.inspect_consumers(pin, include_stopped=False).documents), 4)
            self.assertEqual(host.docker_argv("ps")[:3], ["docker", "--host", pin.endpoint])
            for argv in self.fixture.calls:
                self.assertIn(pin.endpoint, argv)
            self.assertEqual(json.loads(json.dumps(pin.to_record())), pin.to_record())

    @unittest.skipUnless(hasattr(os, "fstatvfs"), "rootless Podman runs on Linux")
    def test_graph_capacity_uses_owner_available_blocks_and_rejects_replaced_root(self):
        pin = engine.resolve_engine(self.repo)
        sample = os.statvfs(self.repo)
        size = sample.f_blocks * sample.f_frsize
        observed = {"host": {"security": {"rootless": True}},
                    "store": {"graphRoot": str(self.repo), "graphRootAllocated": size,
                              "graphRootUsed": 0}}
        with patch.object(engine, "_json", return_value=observed) as info, \
                patch.object(engine, "_podman_store_evidence",
                             side_effect=lambda path: (self.fixture.store, Path(path).stat())), \
                patch.object(engine.os, "fstatvfs", return_value=sample):
            result = engine.podman_graph_capacity(pin)
            info.assert_called_once_with(pin.native_argv("info", "--format", "json"))
            self.assertEqual(result["available_bytes"], sample.f_bavail * sample.f_frsize)
            self.assertEqual(result["available_inodes"], sample.f_favail)
            self.assertEqual(result["store_sha256"], pin.store_sha256)
            self.assertNotIn(str(self.repo), json.dumps(result))
            observed["store"]["graphRootUsed"] = size - 1
            self.assertEqual(engine.podman_graph_capacity(pin)["available_bytes"], 1)
            for updates in ({"graphRootAllocated": size + 1}, {"graphRootUsed": True},
                            {"graphRootUsed": -1}, {"graphRootUsed": size + 1}):
                with self.subTest(updates=updates), patch.dict(observed["store"], updates), \
                        self.assertRaises(engine.EngineError):
                    engine.podman_graph_capacity(pin)
            with patch.object(engine, "_podman_store_evidence",
                              return_value=("podman-v1-" + "0" * 64, self.repo.stat())), \
                    self.assertRaises(engine.EngineError):
                engine.podman_graph_capacity(pin)
            with patch.object(engine.os.path, "samestat", return_value=False), \
                    self.assertRaises(engine.EngineError):
                engine.podman_graph_capacity(pin)
            # Replace the directory after identity verification but before open.
            root = self.repo / "graph"
            root.mkdir()
            observed["store"]["graphRoot"] = str(root)
            real_open = os.open

            def replaced(path, flags):
                root.rename(self.repo / "prior")
                root.mkdir()
                return real_open(path, flags)

            with patch.object(engine.os, "open", side_effect=replaced), self.assertRaises(engine.EngineError):
                engine.podman_graph_capacity(pin)
            observed["host"]["security"]["rootless"] = False
            with self.assertRaises(engine.EngineError):
                engine.podman_graph_capacity(pin)

    def test_retirement_restarts_whole_snapshot_after_a_consumer_exits(self):
        original, inspected = engine._json, []

        def observe(argv):
            if "inspect" in argv and argv[0] == "podman":
                inspected.append(argv)
                if len(inspected) == 1:
                    self.fixture.rows[0] = backend(ID)
                    self.fixture.native = [native(row) for row in self.fixture.rows]
                    raise engine._InspectionFailed("vanished")
            return original(argv)

        with engine.engine_scope(self.repo) as pin, patch.object(engine, "_json", side_effect=observe):
            snap = engine.inspect_consumers(pin, retry_vanished=True)
        self.assertEqual(len(inspected), 2)
        self.assertNotIn(ID, inspected[0])
        self.assertIn(ID, inspected[1])
        self.assertEqual([row["Id"] for row in snap.documents], [row["Id"] for row in self.fixture.rows])

    def test_retirement_retry_requires_exit_and_cli_failure_and_is_bounded(self):
        original = engine._json
        for reason, attempts in (("churn", 3), ("stable", 1), ("malformed", 1),
                                 ("pinned", 1), ("default", 1)):
            self.fixture = Fixture()
            inspected = []

            def observe(argv):
                if "inspect" in argv:
                    inspected.append(argv)
                    if reason != "stable":
                        self.fixture.rows.pop()
                    if reason == "malformed":
                        return []
                    raise engine._InspectionFailed("inspect failed")
                return original(argv)

            ids = [self.fixture.rows[-1]["Id"]] if reason == "pinned" else None
            with self.subTest(reason=reason), engine.engine_scope(self.repo) as pin, \
                    patch.object(engine, "_json", side_effect=observe), \
                    patch.object(engine, "_capture", self.fixture):
                with self.assertRaises(engine.EngineError):
                    engine.inspect_consumers(pin, ids, retry_vanished=reason != "default")
                self.assertEqual(len(inspected), attempts)

    def test_podman_denies_conflicting_context_wrong_engine_and_unsupported_version(self):
        for key in ("DOCKER_CONTEXT", "DOCKER_HOST"):
            with self.subTest(key=key), patch.dict(os.environ, {key: "another"}), self.assertRaises(engine.EngineError):
                engine.resolve_engine(self.repo)
        for self.fixture.podman, self.fixture.version in [(True, "6.0.4"), (False, "31.1.0")]:
            with self.assertRaises(engine.EngineError):
                engine.resolve_engine(self.repo)

    def test_no_command_issued_after_store_endpoint_or_socket_change(self):
        for what in ("store", "socket", "settings"):
            with self.subTest(what=what), engine.engine_scope(self.repo) as binding:
                if what == "settings":
                    (self.repo / ".env").write_text("FULLMAG_CONTAINER_ENGINE=docker\n")
                elif what == "socket":
                    self.fixture.socket = (123, 999)
                else:
                    self.fixture.store = "podman-v1-" + "f" * 64
                with self.assertRaises(engine.EngineError):
                    host.docker_argv("volume", "rm", "target")
                self.assertFalse(any("rm" in c for c in self.fixture.calls))

    def test_no_fallback_to_empty_store_on_engine_error(self):
        with patch.object(engine, "_capture", side_effect=OSError("no endpoint")), self.assertRaises(engine.EngineError):
            engine.resolve_engine(self.repo)

    def test_desktop_parent_probe_only_applies_to_windows_backed_engines(self):
        self.fixture.podman = False
        os.environ["FULLMAG_CONTAINER_ENGINE"] = "docker"
        self.fixture.platform = "Docker Desktop"
        with patch.object(engine, "_wsl", return_value=True), patch.object(engine, "_windows", return_value=False):
            binding = engine.resolve_engine(self.repo)
            self.assertEqual(binding.windows_desktop_id, self.fixture.daemon)
            self.fixture.platform = "Debian GNU/Linux"
            self.assertIsNone(engine.resolve_engine(self.repo).windows_desktop_id)
            with self.assertRaises(engine.EngineError):
                binding.recheck()
        self.fixture.platform = "Docker Desktop"
        with patch.object(engine, "_wsl", return_value=False), patch.object(engine, "_windows", return_value=False):
            self.assertIsNone(engine.resolve_engine(self.repo).windows_desktop_id)

    def test_missing_native_subpath_duplicate_or_changed_volume_is_not_a_valid_consumer(self):
        binding = engine.resolve_engine(self.repo)
        for field, value in (("SubPath", ""), ("SubPath", "../other"), ("Name", "other"),
                             ("RW", False), ("Source", "/new"), ("Type", "bind"),
                             ("Destination", "/opt/fullmag/shared-backend")):
            with self.subTest(field=field):
                self.fixture.native = [native(self.fixture.rows[0])]
                self.fixture.native[0]["Mounts"][1][field] = value
                with self.assertRaises(engine.EngineError):
                    engine.inspect_consumers(binding, [self.fixture.rows[0]["Id"]])

    def test_retirement_and_dev_observe_the_same_proven_subpaths(self):
        import docker_cache_retirement as retirement
        import docker_volume_dev as dev

        with engine.engine_scope(self.repo), patch.object(retirement, "docker_capture", side_effect=AssertionError), \
                patch.object(dev, "docker_capture", side_effect=AssertionError):
            retained = retirement._container_inventory(None)
            self.assertEqual(len(retained), 5)
            self.assertEqual(dev.consumers(), retained[:4])
            self.fixture.native[0]["Mounts"][1]["SubPath"] = ""
            with self.assertRaises(retirement.CacheRetirementError):
                retirement._container_inventory(None)

    def test_pinned_plan_cannot_be_retried_on_another_store_or_namespace(self):
        import docker_cache_retirement as retirement
        from types import SimpleNamespace
        control = SimpleNamespace(namespace="namespaces/" + "4" * 32,
                                  namespace_registry_sha256="b" * 64)
        with engine.engine_scope(self.repo):
            plan = {}
            retirement._bind_plan(plan, control)
            retirement._require_plan_binding(plan, control)
            control.namespace_registry_sha256 = "f" * 64
            with self.assertRaises(retirement.CacheRetirementError):
                retirement._require_plan_binding(plan, control)
            control.namespace_registry_sha256 = "b" * 64
        self.fixture.store = "podman-v1-" + "0" * 64
        with engine.engine_scope(self.repo), self.assertRaises(retirement.CacheRetirementError):
            retirement._require_plan_binding(plan, control)

    def test_start_rejects_an_ignored_private_role_subpath_before_up(self):
        import docker_volume_dev as dev

        row = self.fixture.rows[0]
        row["Mounts"] = [{"Name": "control", "Source": "/daemon/control", "Type": "volume",
                          "Destination": "/state/development", "RW": True}]
        self.fixture.native = [deepcopy(row)]
        document = {"volumes": {"frontend": {"name": "control"}},
                    "services": {"frontend": {"volumes": [{"type": "volume", "source": "frontend",
                        "target": "/state/development", "volume": {"subpath": "private/frontend"}}]}}}
        with engine.engine_scope(self.repo):
            with self.assertRaises(dev.BuildControlError):
                dev._verify_service_volumes(document, {"frontend": row["Id"]})
            self.fixture.native[0]["Mounts"][0]["SubPath"] = "private/frontend"
            dev._verify_service_volumes(document, {"frontend": row["Id"]})

    def test_ledger_gets_stable_store_identity_despite_volatile_compatibility_ids(self):
        import docker_build_control as control
        from types import SimpleNamespace
        with engine.engine_scope(self.repo) as binding, patch.object(control, "bounded_capture") as capture:
            capture.return_value = SimpleNamespace(returncode=0, stdout=b"volatile\n")
            expected = "podman-v1-" + binding.store_sha256
            self.assertEqual(control.docker_text("info", "--format", "{{.ID}}").strip(), expected)
            capture.return_value = SimpleNamespace(returncode=0, stdout=b'{"ID":"changed","OSType":"linux"}')
            self.assertEqual(json.loads(control.docker_text("info", "--format", "{{json .}}")),
                             {"ID": expected, "OSType": "linux"})

    def test_podman_helper_cannot_substitute_an_image_or_subpath_with_labels(self):
        import docker_build_control as control
        from docker_compose_identity import source_labels

        identity = dict(worktree_id="pod", checkout_kind="worktree", project_id="demo",
                        project_name="fullmag-worktree-pod")
        image = "sha256:" + "a" * 64
        token = "b" * 32
        name = "fullmag-control-" + token
        with patch("docker_control_namespace.resolve_namespace"):
            lease = control.BuildControl(identity, image)
        op = {"receipt": {"attempt": token, "phase": "verification", "helper_container": name}}
        mount = {"Type": "volume", "Name": lease.volume, "Destination": "/control", "RW": True,
                 "Source": "/daemon/control"}
        entry = {"Id": ID, "Name": name, "Image": image[7:], "State": {"Running": True, "Pid": 37},
                 "HostConfig": {"NetworkMode": "none", "Privileged": False, "ReadonlyRootfs": True},
                 "Mounts": [mount], "EffectiveCaps": [], "Config": {
                     "Image": "mutable-tag", "User": "65532:65532", "Entrypoint": ["/bin/bash"],
                     "Labels": {**lease.labels, **source_labels(identity),
                                "com.docker.compose.project": lease.project,
                                "com.docker.compose.service": "build-control"},
                     "Cmd": ["-euo", "pipefail", "-c", lease.operation_script("verification", token)]}}
        with engine.engine_scope(self.repo), patch.object(control, "docker_capture") as capture:
            capture.return_value.stdout = json.dumps([{"Id": image}]).encode()
            self.fixture.native = [entry]
            self.assertEqual(lease._inspect_operation_helper(op, expected_id=ID), ID)
            for record, key, value in [(mount, "SubPath", "another"), (entry, "Image", "f" * 64),
                                       (entry, "EffectiveCaps", ["CAP_CHOWN"])]:
                with self.subTest(key=key), patch.dict(record, {key: value}), \
                        self.assertRaises(control.ControlOutcomeUnknown):
                    lease._inspect_operation_helper(op, expected_id=ID)

    def test_podman_absence_requires_native_exit_one_and_empty_compatibility_view(self):
        from types import SimpleNamespace
        import docker_volume_fresh_runtime as archive
        from docker_build_control import BuildControlError

        with engine.engine_scope(self.repo), patch.object(archive, "docker_capture") as compat, \
                patch.object(archive, "bounded_capture") as native_probe:
            compat.return_value.stdout = b""
            native_probe.return_value = SimpleNamespace(returncode=1)
            archive._assert_exact_absence(ID, "backend")
            for code, observed in [(0, b""), (125, b""), (1, ID.encode())]:
                with self.subTest(code=code), self.assertRaises(BuildControlError):
                    native_probe.return_value = SimpleNamespace(returncode=code)
                    compat.return_value.stdout = observed
                    archive._assert_exact_absence(ID, "backend")

    def test_incomplete_or_duplicate_native_response_is_blocked(self):
        binding = engine.resolve_engine(self.repo)
        one = self.fixture.native[0]
        self.fixture.native = [one] * 5
        with self.assertRaises(engine.EngineError):
            engine.inspect_consumers(binding)
        self.fixture.native.clear()
        with self.assertRaises(engine.EngineError):
            engine.inspect_consumers(binding, [one["Id"]])
        with self.assertRaises(engine.EngineError):
            engine.inspect_consumers(binding, [one["Id"][:12]])


class DockerInventoryTests(EngineFixture):
    def test_environment_overrides_file_and_windows_pins_context(self):
        self.fixture.podman = False
        os.environ["FULLMAG_CONTAINER_ENGINE"] = "docker"
        with engine.engine_scope(self.repo) as binding:
            self.assertEqual(binding.engine, "docker")
            self.assertEqual(binding.endpoint, self.fixture.endpoint)
            self.fixture.daemon += "-changed"
            with self.assertRaises(engine.EngineError):
                binding.recheck()
        with patch.object(engine, "_windows", return_value=True):
            self.fixture.endpoint = "npipe:////./pipe/dockerDesktopLinuxEngine"
            with engine.engine_scope(self.repo) as windows:
                self.assertEqual(windows.windows_desktop_id, self.fixture.daemon)
                self.assertEqual(host.docker_argv("ps"), ["docker", "--context", "desktop-linux", "ps"])

    def test_windows_rejects_non_pipe_endpoint_and_rootless_podman(self):
        with patch.object(host, "sys") as system:
            system.platform = "win32"
            with self.assertRaisesRegex(ValueError, "Linux/WSL"):
                host.container_engine({"FULLMAG_CONTAINER_ENGINE": "podman"})
        self.fixture.podman = False
        os.environ["FULLMAG_CONTAINER_ENGINE"] = "docker"
        self.fixture.endpoint = "unix:///var/run/docker.sock"
        with patch.object(engine, "_windows", return_value=True), self.assertRaisesRegex(engine.EngineError, "named pipe"):
            engine.resolve_engine(self.repo)
        self.assertFalse(any("version" in argv for argv in self.fixture.calls))

    def test_docker_can_attest_subpath_from_host_config(self):
        self.fixture.podman = False
        os.environ["FULLMAG_CONTAINER_ENGINE"] = "docker"
        row = self.fixture.rows[0]
        row["HostConfig"] = {"Mounts": [{"Target": "/opt/fullmag/package", "Source": VOLUME,
                                         "Type": "volume", "VolumeOptions": {"Subpath": GROUP}}]}
        binding = engine.resolve_engine(self.repo)
        snapshot = engine.inspect_consumers(binding, [row["Id"]])
        self.assertEqual(snapshot.documents[0]["Mounts"][0]["SubPath"], GROUP)
        row["Mounts"][0]["SubPath"] = "groups/" + "4" * 64
        with self.assertRaises(engine.EngineError):
            engine.inspect_consumers(binding, [row["Id"]])


if __name__ == "__main__":
    unittest.main()
