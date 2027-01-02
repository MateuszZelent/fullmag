"""Focused interpreted regressions for volume bootstrap admission."""
from contextlib import contextmanager
import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

import docker_build_control as control


LOW_SPACE = {"available_bytes": 8 * 1024**3}
LOW_CONTROL_SPACE = {"available_bytes": control.MIN_FREE_CONTROL_BYTES - 1}
HELPER = "registry.invalid/cuda@sha256:" + "a" * 64
IMAGE = "sha256:" + "b" * 64
OTHER_IMAGE = "sha256:" + "c" * 64
PARENT_IMAGE = "sha256:" + "d" * 64
DEV_IMAGE = "sha256:" + "e" * 64
BACKEND_IMAGE = "sha256:" + "f" * 64
COMMIT = "c" * 40
MANIFEST = {
    "schema": "fullmag.docker.fem-gpu-dependencies.v1",
    "build": {"phase": "runtime"},
    "declared": {
        "cuda": {"architectures": "86-real"},
        "hypre": {"gpu_architectures": "86"},
        "petsc": {"cuda_architectures": "86"},
        "libceed": {"cuda_architecture": "86"},
    },
    "actual": {"source_commits": {"mfem": "m"}},
}


class StopAfterPrepare(RuntimeError):
    pass


class FakeControl:
    project = "fullmag-cache-test"
    volume = "fullmag-cache-test-control"
    image = HELPER

    def __init__(self, *, receipt=None, require_error=True, events=None,
                 stop_after_prepare=False, runtime_receipts=None):
        self.receipt = receipt
        self.require_error = require_error
        self.events = events if events is not None else []
        self.stop_after_prepare = stop_after_prepare
        self.runtime_receipts = dict(runtime_receipts or {})
        self.prepare_calls = []
        self.require_calls = []
        self.build_calls = []
        self.operation_calls = []
        self.writes = []

    def prepare(self, **kwargs):
        self.events.append("prepare")
        self.prepare_calls.append(kwargs)
        if self.stop_after_prepare:
            # Model the real prepare() reaching its image-owned helper. The
            # event must occur only after the cold pull event.
            self.helper_args("initialize")
            raise StopAfterPrepare
        return {"Name": "control"}

    def require_build_space(self, *, operation=None):
        self.require_calls.append(operation)
        if self.require_error:
            raise control.BuildControlError(
                "Docker build filesystem has less than 32 GiB free; test"
            )
        return {"available_bytes": 64 * 1024**3}

    @contextmanager
    def operation(self, phase, inputs, **kwargs):
        self.events.append("operation")
        self.operation_calls.append((phase, inputs, kwargs))
        operation = {
            "root": phase + "/attempts/" + "d" * 32,
            "receipt": {},
            "daemon_pending": False,
        }
        yield operation

    def write(self, path, value):
        self.writes.append((path, value))

    def read(self, path, *, optional=False):
        for phase, receipt in self.runtime_receipts.items():
            if path in {phase + "/verified.json", phase + "/current.json"}:
                return receipt
        if path.endswith("verified.json"):
            return self.receipt
        return None

    def helper_args(self, script, **kwargs):
        self.events.append("helper")
        return [self.image, script]

    def build(self, operation, document, service):
        self.build_calls.append((operation, document, service))


def _toolchain_config(repo, *, cuda_target="86-real"):
    return {
        "name": "fullmag-cache-test",
        "services": {
            "fem-gpu-toolchain": {
                "build": {
                    "context": str(repo),
                    "dockerfile": "docker/fem-gpu/Dockerfile",
                    "target": "fem-gpu-dev",
                    "args": {
                        "FULLMAG_CUDA_BASE_IMAGE": HELPER,
                        **control._dev_cuda_build_args(cuda_target),
                    },
                },
                "image": "fullmag/toolchain:inputs-test",
            }
        },
    }


class ComposeBuilderTests(unittest.TestCase):
    def test_podman_client_failure_never_confirms_daemon_exit(self):
        for code in (-9, 1, 125):
            with self.subTest(code=code):
                process = mock.Mock()
                process.stdout.read1.return_value = b""
                process.wait.return_value = code
                operation = {"receipt": {}}
                with mock.patch.object(control, "current_engine", return_value=mock.Mock(engine="podman")), \
                        mock.patch.object(control, "docker_argv", return_value=["compose"]), \
                        mock.patch.object(control.subprocess, "Popen", return_value=process):
                    with self.assertRaises(control.ControlOutcomeUnknown):
                        control.BuildControl.build(mock.Mock(project="task"), operation, {}, "backend")
                self.assertTrue(operation["daemon_pending"])
                self.assertNotEqual(operation["receipt"].get("state"), "failed-confirmed")


    def test_only_pinned_podman_selects_the_native_build_path(self):
        for engine in ("docker", "podman"):
            process = mock.Mock()
            process.stdout.read1.return_value = b""
            process.wait.return_value = 0
            operation = {"receipt": {}}
            binding = mock.Mock(engine=engine)
            with mock.patch.object(control, "current_engine", return_value=binding), \
                    mock.patch.object(control, "docker_argv", return_value=["docker", "compose"]), \
                    mock.patch.object(control.subprocess, "Popen", return_value=process) as start:
                control.BuildControl.build(mock.Mock(project="task"), operation, {}, "backend")
            self.assertIn("task", start.call_args.args[0])
            if engine == "podman":
                self.assertEqual(start.call_args.kwargs["env"]["COMPOSE_BAKE"], "false")
                self.assertEqual(start.call_args.kwargs["env"]["DOCKER_BUILDKIT"], "0")
                self.assertEqual(operation["receipt"]["image_builder"], "podman")
            else:
                self.assertNotIn("env", start.call_args.kwargs)


class BuildSpaceAdmissionTests(unittest.TestCase):
    def test_bootstrap_pins_one_engine_across_dependency_and_runtime_images(self):
        import bootstrap_docker_toolchain as bootstrap
        import docker_engine_inventory as engine

        repo = Path(__file__).resolve().parents[1]
        binding = mock.Mock(engine="podman")
        seen = []

        @engine.managed_engine
        def prepare(*args, **kwargs):
            seen.append(engine.current_engine(for_command=True))
            return {"inputs": {"build_args": {"FULLMAG_CUDA_BASE_IMAGE": HELPER}}}

        def wrappers(*args):
            seen.append(engine.current_engine())

        with mock.patch.object(engine, "resolve_engine", return_value=binding) as resolve, \
                mock.patch("docker_dev_host.require_host"), \
                mock.patch("docker_dev_defaults.resolve_defaults", return_value=mock.Mock(source_root=repo)), \
                mock.patch("docker_compose_identity.compose_source_identity", return_value={}), \
                mock.patch.object(bootstrap, "build", prepare), mock.patch.object(control, "BuildControl"), \
                mock.patch.object(control, "build_volume_runtime_images", side_effect=wrappers):
            self.assertEqual(bootstrap.main(["--direct-development", "--prepare-development-images"]), 0)
        self.assertEqual(seen, [binding, binding])
        resolve.assert_called_once_with()
        self.assertIsNone(engine.current_engine())

    def test_standalone_runtime_resolves_podman_before_fingerprinting(self):
        import docker_engine_inventory as engine

        repo = Path(__file__).resolve().parents[1]
        binding = mock.Mock(engine="podman")
        with mock.patch.object(engine, "resolve_engine", return_value=binding), \
                mock.patch.object(control, "require_host"), \
                mock.patch.object(control, "validate_host_path", return_value=repo), \
                mock.patch.object(control, "validate_linux_mounts"), \
                mock.patch.object(control, "runtime_context_paths", side_effect=StopAfterPrepare) as paths, \
                self.assertRaises(StopAfterPrepare):
            control.build_volume_runtime_images(repo, mock.Mock(), {"image_id": PARENT_IMAGE})
        self.assertIs(paths.call_args.args[2], binding)
        self.assertIsNone(engine.current_engine())

    def _run_toolchain(self, fake, *, base_present=True, inspected_image=IMAGE,
                       pull_events=None, cuda_target="86-real", installed_manifest=None):
        repo = Path(__file__).resolve().parent
        configured = _toolchain_config(repo, cuda_target=cuda_target)
        configured["name"] = fake.project
        tracked = [Path("docker/fem-gpu/Dockerfile")]
        source_bytes = {tracked[0].as_posix(): b"FROM pinned\n"}

        def capture(*args, **kwargs):
            if args[:2] == ("image", "inspect") and args[2] == HELPER:
                return subprocess.CompletedProcess(
                    args, 0 if base_present else 1, b"[]", b"missing"
                )
            if args[:2] == ("image", "inspect"):
                ref = args[2]
                if ref == configured["services"]["fem-gpu-toolchain"]["image"]:
                    ref = IMAGE
                return subprocess.CompletedProcess(
                    args, 0, json.dumps([{"Id": inspected_image if ref == IMAGE else ref}]).encode(), b""
                )
            raise AssertionError(args)

        manifest = [{"path": tracked[0].as_posix(),
                     "sha256": hashlib.sha256(source_bytes[tracked[0].as_posix()]).hexdigest()}]
        identity = {
            "source_inputs": manifest,
            "build_args": configured["services"]["fem-gpu-toolchain"]["build"]["args"],
            "target": "fem-gpu-dev",
        }
        digest = hashlib.sha256(control.canonical(identity)).hexdigest()
        if fake.receipt is not None and fake.receipt.get("source_digest") == "MATCH":
            fake.receipt["source_digest"] = digest
        if fake.receipt is not None and "control_volume" not in fake.receipt:
            fake.receipt["control_volume"] = fake.volume

        bootstrap = __import__("bootstrap_docker_toolchain")
        storage = __import__("fullmag_storage")
        compose_identity = __import__("docker_compose_identity")
        if pull_events is None:
            pull_events = fake.events

        def pull(*args, **kwargs):
            pull_events.append("pull")
            return b""

        def make_control(*args, **kwargs):
            fake.events.append("construct")
            return fake

        class BuildControlFactory:
            def __call__(self, *args, **kwargs):
                return make_control(*args, **kwargs)

            @staticmethod
            def assert_windows_pre_pull_space():
                fake.events.append("windows-pre-pull")

        build_control_factory = BuildControlFactory()
        with mock.patch.object(control, "require_host"), \
             mock.patch.object(control, "validate_host_path", return_value=repo), \
             mock.patch.object(control, "local_volume"), \
             mock.patch.object(control, "toolchain_configuration", return_value=configured), \
             mock.patch.object(control, "docker_capture", side_effect=capture), \
             mock.patch.object(control, "compose_capture", side_effect=pull) as compose, \
             mock.patch.object(control, "bounded_capture", return_value=subprocess.CompletedProcess(
                 [], 0, json.dumps(MANIFEST if installed_manifest is None else installed_manifest).encode(), b"")), \
             mock.patch.object(control, "BuildControl", new=build_control_factory), \
             mock.patch.object(storage, "resolve_layout", side_effect=AssertionError("Image-only build must not resolve host storage")), \
             mock.patch.object(compose_identity, "compose_source_identity", return_value={
                 "project_name": fake.project}), \
             mock.patch.object(storage, "git", return_value=COMMIT), \
             mock.patch.object(bootstrap, "tracked_input_files", return_value=tracked), \
             mock.patch.object(bootstrap, "input_files", return_value=tracked), \
             mock.patch.object(bootstrap, "read_input", side_effect=lambda _repo, path: source_bytes[path.as_posix()]):
            result = control.build_volume_toolchain(repo)
        return result, compose

    def _run_runtime_images(self, fake, *, observed_parents=None,
                            missing_image_ids=frozenset(), label_overrides=None,
                            receipt_overrides=None):
        import docker_dev
        bootstrap = __import__("bootstrap_docker_toolchain")
        repo = Path(__file__).resolve().parents[1]
        parent_ids = {"dev": PARENT_IMAGE, "backend": DEV_IMAGE}
        image_ids = {"dev": DEV_IMAGE, "backend": BACKEND_IMAGE}
        observed_parents = dict(observed_parents or {})
        label_overrides = dict(label_overrides or {})
        receipt_overrides = dict(receipt_overrides or {})
        digests = {}
        for kind in ("dev", "backend"):
            inventory = (docker_dev.BASE_CONTEXT_FILES if kind == "dev"
                         else docker_dev.RUNTIME_IMAGE_CONTEXT_FILES)
            names = sorted({relative for _, relative in inventory}
                           | {f"docker/all-in-one/Dockerfile.{kind}.dockerignore"})
            manifest = [{"path": name,
                         "sha256": hashlib.sha256(b"runtime input\n").hexdigest()}
                        for name in names]
            digest = hashlib.sha256(control.canonical({
                "parent_image_id": parent_ids[kind], "files": manifest,
            })).hexdigest()
            digests[kind] = digest
            receipt = {
                "state": "succeeded",
                "source_digest": digest,
                "compose_project": fake.project,
                "control_volume": fake.volume,
                "image_id": image_ids[kind],
            }
            receipt.update(receipt_overrides.get(kind, {}))
            fake.runtime_receipts["image-" + kind] = receipt

        def capture(*args, **kwargs):
            if args[:2] == ("image", "tag"):
                return subprocess.CompletedProcess(args, 0, b"", b"")
            if args[:2] != ("image", "inspect"):
                raise AssertionError(args)
            reference = args[2]
            prefix = "fullmag/" + fake.project + "-base:sha-"
            if reference.startswith(prefix):
                expected = "sha256:" + reference[len(prefix):]
                observed = observed_parents.get(expected, expected)
                return subprocess.CompletedProcess(
                    args, 0, json.dumps([{"Id": observed}]).encode(), b""
                )
            for kind, image_id in image_ids.items():
                if reference != image_id:
                    continue
                if image_id in missing_image_ids:
                    return subprocess.CompletedProcess(args, 1, b"", b"missing")
                labels = {
                    "org.fullmag.compose.project": fake.project,
                    "org.fullmag.build.input-digest": digests[kind],
                }
                labels.update(label_overrides.get(kind, {}))
                return subprocess.CompletedProcess(
                    args, 0,
                    json.dumps([{"Id": image_id, "Config": {"Labels": labels}}]).encode(),
                    b"",
                )
            raise AssertionError(args)

        with mock.patch.object(control, "require_host"), \
             mock.patch.object(control, "validate_host_path", return_value=repo), \
             mock.patch.object(control, "current_engine", return_value=mock.Mock(engine="docker")), \
             mock.patch.object(control, "docker_capture", side_effect=capture), \
             mock.patch.object(bootstrap, "read_input",
                               side_effect=lambda _repo, _path: b"runtime input\n"):
            result = control.build_volume_runtime_images(
                repo, fake, {"image_id": PARENT_IMAGE}
            )
        return result, digests

    def test_interleaved_runtime_exports_keep_each_projects_labels(self):
        # Both slots start with the same toolchain. Publish the entire second
        # slot between the first dev export and its post-build inspection.
        repo = Path(__file__).resolve().parents[1]
        images = {PARENT_IMAGE: {"Id": PARENT_IMAGE}}
        results = {}

        def capture(*args, **kwargs):
            if args[:2] == ("image", "tag"):
                images[args[3]] = images[args[2]]
                return subprocess.CompletedProcess(args, 0, b"", b"")
            self.assertEqual(args[:2], ("image", "inspect"))
            return subprocess.CompletedProcess(args, 0, json.dumps([images[args[2]]]).encode(), b"")

        def publish(operation, document, service):
            spec = document["services"][service]
            labels = spec["build"]["labels"]
            image_id = "sha256:" + hashlib.sha256(control.canonical(labels)).hexdigest()
            images[image_id] = images[spec["image"]] = {"Id": image_id, "Config": {"Labels": labels}}
            if document["name"] == first.project and service == "image-dev":
                results[second.project] = control.build_volume_runtime_images(
                    repo, second, {"image_id": PARENT_IMAGE}
                )

        first, second = FakeControl(require_error=False), FakeControl(require_error=False)
        for index, slot in enumerate((first, second), 1):
            slot.project = f"fullmag-worktree-valid-slot-{index}"
            slot.volume = slot.project + "-control"
            slot.build = publish
        with mock.patch.object(control, "require_host"), \
             mock.patch.object(control, "validate_host_path", return_value=repo), \
             mock.patch.object(control, "validate_linux_mounts"), \
             mock.patch.object(control, "current_engine", return_value=mock.Mock(engine="docker")), \
             mock.patch.object(control, "docker_capture", side_effect=capture):
            results[first.project] = control.build_volume_runtime_images(
                repo, first, {"image_id": PARENT_IMAGE}
            )
        self.assertEqual(results[first.project]["dev"]["source_digest"],
                         results[second.project]["dev"]["source_digest"])
        for project, receipts in results.items():
            for kind in ("dev", "backend"):
                receipt = receipts[kind]
                self.assertFalse(receipt["cache_hit"])
                self.assertTrue(receipt["image"].startswith(f"fullmag/{project}-"))
                observed = images[receipt["image"]]
                self.assertEqual(observed["Id"], receipt["image_id"])
                self.assertEqual(observed["Config"]["Labels"]["org.fullmag.compose.project"], project)

    def test_toolchain_exports_are_distinct_for_the_same_dependency_inputs(self):
        receipts = []
        for project in ("fullmag-master", "fullmag-worktree-valid-slot-1", "fullmag-worktree-valid-slot-2"):
            fake = FakeControl(require_error=False)
            fake.project = project
            fake.volume = project + "-control"
            result, _ = self._run_toolchain(fake)
            _, document, service = fake.build_calls[0]
            self.assertEqual(result["image"], document["services"][service]["image"])
            receipts.append(result)
        self.assertEqual(len({r["source_digest"] for r in receipts}), 1)
        self.assertEqual(len({r["image"] for r in receipts}), 3)
        self.assertTrue(receipts[0]["image"].startswith("fullmag/fem-gpu-toolchain:inputs-"))

    def test_warm_legacy_receipts_record_the_inspected_id_without_claiming_an_unbuilt_tag(self):
        fake = FakeControl(receipt={
            "state": "succeeded", "source_digest": "MATCH", "compose_project": FakeControl.project,
            "image_id": IMAGE, "image": "fullmag/fem-gpu-toolchain:inputs-legacy",
        })
        toolchain, _ = self._run_toolchain(fake)
        wrappers, _ = self._run_runtime_images(fake, receipt_overrides={
            kind: {"image": f"fullmag/development-{kind}:inputs-legacy"}
            for kind in ("dev", "backend")
        })
        for receipt in (toolchain, *wrappers.values()):
            self.assertTrue(receipt["cache_hit"])
            self.assertEqual(receipt["image"], receipt["image_id"])
        self.assertEqual(fake.build_calls, [])

    def test_toolchain_and_both_image_producers_share_semantic_hash_contract(self):
        digest=control.build_input_digest
        fake=FakeControl(receipt={'state':'succeeded','source_digest':'MATCH',
            'compose_project':'fullmag-cache-test','image_id':IMAGE})
        with mock.patch.object(control,'build_input_digest',wraps=digest) as observed:
            self._run_toolchain(fake)
            self.assertEqual(observed.call_count,1)
        fake=FakeControl()
        with mock.patch.object(control,'build_input_digest',wraps=digest) as observed:
            result,_=self._run_runtime_images(fake)
            self.assertEqual(observed.call_count,2)
            self.assertEqual(set(result),{'dev','backend'})

    def test_warm_cache_uses_bounded_budget_without_build(self):
        fake = FakeControl(receipt={
            "state": "succeeded", "source_digest": "MATCH",
            "compose_project": "fullmag-cache-test", "image_id": IMAGE,
        })
        result, compose = self._run_toolchain(fake)
        self.assertTrue(result["cache_hit"])
        self.assertEqual(fake.prepare_calls, [{"minimum_free_bytes": control.MIN_FREE_CONTROL_BYTES}])
        self.assertEqual(fake.require_calls, [])
        self.assertEqual(fake.build_calls, [])
        self.assertEqual(fake.operation_calls[0][2], {
            "minimum_free_bytes": control.MIN_FREE_CONTROL_BYTES,
        })
        compose.assert_not_called()

    def test_multi_arch_toolchain_manifest_attests_all_dependency_targets(self):
        multi_manifest = {
            "schema": "fullmag.docker.fem-gpu-dependencies.v1",
            "build": {"phase": "runtime"},
            "declared": {
                "cuda": {"architectures": "75-real;86-real"},
                "hypre": {"gpu_architectures": "75 86"},
                "petsc": {"cuda_architectures": "75,86"},
                "libceed": {"cuda_architecture": "75;86"},
            },
            "actual": {"source_commits": {"mfem": "m"}},
        }
        fake = FakeControl(receipt={
            "state": "succeeded", "source_digest": "MATCH",
            "compose_project": "fullmag-cache-test", "image_id": IMAGE,
        })
        result, _ = self._run_toolchain(
            fake, cuda_target="75-real;86-real", installed_manifest=multi_manifest,
        )
        self.assertEqual(result["state"], "succeeded")

        for library, field, wrong_separator, single in (
            ("cuda", "architectures", "75-real,86-real", "86-real"),
            ("hypre", "gpu_architectures", "75;86", "86"),
            ("petsc", "cuda_architectures", "75 86", "86"),
            ("libceed", "cuda_architecture", "75,86", "86"),
        ):
            for wrong in (wrong_separator, single, "75-real;86", ""):
                bad_manifest = json.loads(json.dumps(multi_manifest))
                bad_manifest["declared"][library][field] = wrong
                with self.subTest(library=library, target=wrong), \
                        self.assertRaisesRegex(control.BuildControlError, "attest the selected DEV CUDA target"):
                    self._run_toolchain(
                        FakeControl(receipt={
                            "state": "succeeded", "source_digest": "MATCH",
                            "compose_project": "fullmag-cache-test", "image_id": IMAGE,
                        }),
                        cuda_target="75-real;86-real",
                        installed_manifest=bad_manifest,
                    )

    def test_image_id_drift_requires_full_guard_even_when_inspect_succeeds(self):
        fake = FakeControl(receipt={
            "state": "succeeded", "source_digest": "MATCH",
            "compose_project": "fullmag-cache-test", "image_id": IMAGE,
        })
        with self.assertRaisesRegex(control.BuildControlError, "32 GiB"):
            self._run_toolchain(fake, inspected_image=OTHER_IMAGE)
        self.assertEqual(len(fake.require_calls), 1)
        self.assertEqual(fake.build_calls, [])

    def test_runtime_image_context_rejects_windows_submount_before_buildkit(self):
        repo = Path(__file__).resolve().parents[1]
        mountinfo = (
            "1 0 8:1 / / rw - ext4 /dev/sda rw\n"
            f"2 1 0:42 / {repo}/docker/windows-data rw - 9p E:\\134 rw\n"
        )
        with mock.patch.object(control, "validate_host_path", return_value=repo), \
                mock.patch.object(control.Path, "read_text", return_value=mountinfo), \
                mock.patch.object(control, "docker_capture") as docker:
            with self.assertRaisesRegex(ValueError, "runtime image build context.*9p.*windows-data"):
                control.build_volume_runtime_images(repo, mock.Mock(), {})
        docker.assert_not_called()

    def test_warm_runtime_images_use_bounded_budget_and_exact_parent_labels(self):
        fake = FakeControl()
        result, _digests = self._run_runtime_images(fake)
        self.assertTrue(result["dev"]["cache_hit"])
        self.assertTrue(result["backend"]["cache_hit"])
        self.assertEqual([call[0] for call in fake.operation_calls],
                         ["image-dev", "image-backend"])
        self.assertEqual(
            [call[2] for call in fake.operation_calls],
            [{"minimum_free_bytes": control.MIN_FREE_CONTROL_BYTES},
             {"minimum_free_bytes": control.MIN_FREE_CONTROL_BYTES}],
        )
        self.assertEqual(fake.require_calls, [])
        self.assertEqual(fake.build_calls, [])

    def test_runtime_parent_drift_is_rejected_before_cache_use(self):
        fake = FakeControl()
        with self.assertRaisesRegex(control.BuildControlError, "parent alias"):
            self._run_runtime_images(fake, observed_parents={PARENT_IMAGE: OTHER_IMAGE})
        self.assertEqual(fake.require_calls, [])
        self.assertEqual(fake.build_calls, [])

    def test_runtime_label_drift_is_rejected_before_cache_use(self):
        fake = FakeControl()
        with self.assertRaisesRegex(control.BuildControlError, "source labels"):
            self._run_runtime_images(
                fake, label_overrides={"dev": {"org.fullmag.build.input-digest": "0" * 64}}
            )
        self.assertEqual(fake.require_calls, [])
        self.assertEqual(fake.build_calls, [])

    def test_missing_cached_runtime_image_requires_full_guard_before_build(self):
        fake = FakeControl()
        with self.assertRaisesRegex(control.BuildControlError, "32 GiB"):
            self._run_runtime_images(fake, missing_image_ids={DEV_IMAGE})
        self.assertEqual(len(fake.require_calls), 1)
        self.assertEqual(fake.build_calls, [])

    def test_runtime_control_volume_drift_requires_full_guard(self):
        fake = FakeControl()
        with self.assertRaisesRegex(control.BuildControlError, "32 GiB"):
            self._run_runtime_images(
                fake, receipt_overrides={"dev": {"control_volume": "foreign-control"}}
            )
        self.assertEqual(len(fake.require_calls), 1)
        self.assertEqual(fake.build_calls, [])

    def test_digest_drift_requires_full_guard_before_build(self):
        fake = FakeControl(receipt={
            "state": "succeeded", "source_digest": "wrong",
            "compose_project": "fullmag-cache-test", "image_id": IMAGE,
        })
        with self.assertRaisesRegex(control.BuildControlError, "32 GiB"):
            self._run_toolchain(fake)
        self.assertEqual(len(fake.require_calls), 1)
        self.assertEqual(fake.build_calls, [])

    def test_missing_helper_is_pulled_before_prepare(self):
        events = []
        fake = FakeControl(receipt=None, events=events, stop_after_prepare=True)
        with self.assertRaises(StopAfterPrepare):
            self._run_toolchain(fake, base_present=False)
        expected = ["windows-pre-pull"] if control.os.name == "nt" else []
        expected.extend(("pull", "construct", "prepare", "helper"))
        self.assertEqual(events, expected)

    @unittest.skipIf(control.os.name == "nt", "rootless Podman runs on Linux")
    @mock.patch("podman_admission.pull", side_effect=lambda _, project, helper, spec:
                control.compose_capture(spec, "pull", "build-control", timeout=1800))
    def test_podman_cold_pull_and_image_build_require_graph_space_even_without_a_volume(self, pull):
        binding = mock.Mock(engine="podman")
        floor = control.MIN_FREE_BUILD_BYTES
        for free, nodes, error in ((floor - 1, 1000, "32 GiB"), (floor, 0, "inode"), (floor, 1000, None)):
            events = []
            fake = FakeControl(receipt=None, events=events, stop_after_prepare=True)
            graph = dict(available_bytes=free, available_inodes=nodes)
            operation = {"receipt": {}}
            with self.subTest(free=free, nodes=nodes), \
                    mock.patch.object(control, "current_engine", return_value=binding), \
                    mock.patch("docker_engine_inventory.podman_graph_capacity", return_value=graph) as probe:
                instance = mock.Mock()
                instance.space.return_value = {"available_bytes": floor * 2}
                if error:
                    with self.assertRaisesRegex(control.BuildControlError, error):
                        self._run_toolchain(fake, base_present=False)
                    self.assertEqual(events, [])
                    with self.assertRaisesRegex(control.BuildControlError, error):
                        control.BuildControl.require_build_space(instance, operation=operation)
                else:
                    with self.assertRaises(StopAfterPrepare):
                        self._run_toolchain(fake, base_present=False)
                    self.assertEqual(events[0], "pull")
                    control.BuildControl.require_build_space(instance, operation=operation)
                self.assertEqual(probe.call_args_list, [mock.call(binding), mock.call(binding)])
                self.assertEqual(operation["receipt"]["filesystem_before_build"]["podman_graph_root"], graph)
        with mock.patch.object(control, "current_engine", return_value=binding), \
                mock.patch("docker_engine_inventory.podman_graph_capacity", return_value=graph), \
                mock.patch.dict(control.os.environ, {"FULLMAG_DEV_SHARED_TOOLCHAIN": "0"}):
            result, _ = self._run_toolchain(FakeControl(require_error=False), base_present=False)
            self.assertEqual(result["podman_graph_before_pull"], graph)

    def test_bounded_budget_does_not_start_zero_space_lease(self):
        identity = {"project_name": "fullmag-cache-test", "worktree_id": "test"}
        with mock.patch("docker_control_namespace.resolve_namespace", return_value=None):
            instance = control.BuildControl(identity, HELPER)
        with mock.patch.object(instance, "space", return_value=LOW_CONTROL_SPACE), \
             mock.patch.object(instance, "helper_args", return_value=["helper"]), \
             mock.patch.object(control.subprocess, "Popen") as popen:
            with self.assertRaisesRegex(control.BuildControlError, "MiB"):
                with instance.operation("toolchain", {},
                                        minimum_free_bytes=control.MIN_FREE_CONTROL_BYTES):
                    self.fail("bounded cache admission must fail before lease")
        popen.assert_not_called()

    def test_docker_text_decodes_bounded_capture_and_optional_stderr(self):
        observed = subprocess.CompletedProcess([], 0, b"out", b"err")
        with mock.patch.object(control, "docker_capture", return_value=observed) as capture:
            self.assertEqual(control.docker_text("version"), "out")
            self.assertEqual(control.docker_text("version", combined=True), "outerr")
        self.assertEqual(capture.call_args_list, [
            mock.call("version", timeout=90),
            mock.call("version", timeout=90),
        ])

    def test_desktop_omitted_wsl_flag_requires_live_wsl2_kernel(self):
        import shutil
        shell = shutil.which("powershell.exe") or shutil.which("pwsh")
        if not shell:
            self.skipTest("PowerShell unavailable")
        guard = control._DESKTOP_SPACE_PROBE.split('$settings = ConvertFrom-Json -InputObject $raw', 1)[1].split('$root = $settings.', 1)[0]
        script = r'''
$ErrorActionPreference = 'Stop'
function Check($raw, $kernel) {
    $settings = ConvertFrom-Json -InputObject $raw
    try {
''' + guard + r'''
        return 'accept'
    } catch { return 'refuse' }
}
$wsl = '6.18.58.1-microsoft-standard-WSL2'
Check '{}' $wsl
Check '{}' '6.1-linuxkit'
Check '{}' ''
Check '{"WslEngineEnabled":false}' $wsl
Check '{"WslEngineEnabled":"true"}' $wsl
Check '{"WslEngineEnabled":null}' $wsl
Check '{"DiskImageLocation":"custom"}' $wsl
Check '{"WslEngineEnabled":true}' $wsl
'''
        result = subprocess.run([shell, '-NoProfile', '-NonInteractive', '-Command', script],
                                capture_output=True, check=True, timeout=30, text=True)
        self.assertEqual(result.stdout.split(), ['accept'] + ['refuse'] * 6 + ['accept'])

    def test_desktop_parent_can_refuse_a_pull_even_with_free_vm_space(self):
        binding = mock.Mock(engine="docker", windows_desktop_id="desktop-engine")
        response = dict(daemon_id="desktop-engine", data_disk_root=r"D:\DockerDrive\disk",
                        filesystem="NTFS", volume_serial="volume-d", capacity_bytes=200 * 1024**3,
                        available_bytes=1024**3)
        with mock.patch.object(control, "current_engine", return_value=binding), \
                mock.patch.object(control, "bounded_capture", return_value=subprocess.CompletedProcess(
                    [], 0, json.dumps(response).encode(), b"")) as probe:
            with self.assertRaisesRegex(control.BuildControlError, "32 GiB"):
                control.BuildControl.assert_windows_pre_pull_space()
            backing = control.BuildControl._windows_backing_volume()
            self.assertEqual(backing["data_disk_root"], response["data_disk_root"])
            space = {"available_bytes": 100 * 1024**3, "windows_backing_volume": backing}
            self.assertEqual(control._available_space(space), 1024**3)
            self.assertEqual(probe.call_count, 2)
        events = []
        with mock.patch.object(control, "current_engine", return_value=binding):
            with self.assertRaises(StopAfterPrepare):
                self._run_toolchain(FakeControl(events=events, stop_after_prepare=True), base_present=False)
        self.assertEqual(events[:2], ["windows-pre-pull", "pull"])

    def test_unverified_desktop_parent_never_falls_back_to_vm_space(self):
        binding = mock.Mock(engine="docker", windows_desktop_id="desktop-engine")
        sample = dict(daemon_id="desktop-engine", data_disk_root=r"D:\DockerDrive\disk",
                      filesystem="NTFS", volume_serial="volume-d", capacity_bytes=256, available_bytes=128)
        for override in (dict(daemon_id="wrong"), dict(available_bytes=True), dict(available_bytes=257),
                         dict(available_bytes=-1), dict(volume_serial=""), dict(data_disk_root="")):
            with self.subTest(override=override), mock.patch.object(control, "current_engine", return_value=binding), \
                    mock.patch.object(control, "bounded_capture", return_value=subprocess.CompletedProcess(
                        [], 0, json.dumps({**sample, **override}).encode(), b"")):
                with self.assertRaises(control.BuildControlError):
                    control.BuildControl._windows_backing_volume()

    def test_windows_pre_pull_guard_uses_physical_backing_measurement(self):
        with mock.patch.object(control.BuildControl, "_windows_backing_volume", return_value={
                "available_bytes": control.MIN_FREE_BUILD_BYTES - 1}) as backing_volume:
            with self.assertRaisesRegex(control.BuildControlError, "32 GiB"):
                control.BuildControl.assert_windows_pre_pull_space()
        backing_volume.assert_called_once_with()

    def test_development_keeps_full_32_gib_guard_and_rejects_cache_budget(self):
        identity = {"project_name": "fullmag-cache-test", "worktree_id": "test"}
        with mock.patch("docker_control_namespace.resolve_namespace", return_value=None):
            instance = control.BuildControl(identity, HELPER)
        with mock.patch.object(instance, "space", return_value=LOW_CONTROL_SPACE), \
             mock.patch.object(instance, "helper_args", return_value=["helper"]), \
             mock.patch.object(control.subprocess, "Popen") as popen:
            with self.assertRaisesRegex(control.BuildControlError, "32 GiB"):
                with instance.operation("development", {}):
                    self.fail("development must retain the full reserve")
            with self.assertRaisesRegex(control.BuildControlError, "Invalid build-space"):
                with instance.operation("development", {},
                                        minimum_free_bytes=control.MIN_FREE_CONTROL_BYTES):
                    self.fail("development must not accept cache-only budget")
        popen.assert_not_called()


class BuildAttemptWindowTests(unittest.TestCase):
    def _control(self):
        with mock.patch("docker_control_namespace.resolve_namespace", return_value=None):
            return control.BuildControl(
                {"project_name": "fullmag-cache-test", "worktree_id": "test"}, HELPER)

    def _admission(self, phase, count, blocker=None):
        # Execute the actual shell admission, stopping before it creates a lease.
        instance = self._control()
        token = "a" * 32
        script = instance.operation_script(phase, token)
        boundary = "mkdir '" + instance.path(f"{phase}/attempts/{token}") + "';"
        prefix, suffix = script.split(boundary, 1)
        self.assertTrue(suffix)
        with tempfile.TemporaryDirectory(prefix="fullmag-admission-", dir="/tmp") as directory:
            root = Path(directory)
            attempts = root / phase / "attempts"
            attempts.mkdir(parents=True)
            for number in range(count):
                (attempts / f"{number:032x}").mkdir()
            if blocker == "active":
                (root / "active").write_text("retained owner")
            elif blocker in ("closing", "dangling-closing"):
                closing = root / "cache-retirement" / "closing.json"
                closing.parent.mkdir()
                if blocker == "closing":
                    closing.write_text("{}")
                else:
                    closing.symlink_to(root / "missing")
            lock = None
            if blocker == "lock":
                import fcntl
                lock = (root / "operation.lock").open("w")
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            try:
                result = subprocess.run(
                    ["bash", "-euo", "pipefail", "-c", prefix.replace("/control", directory)],
                    capture_output=True, text=True, timeout=5)
            finally:
                if lock is not None:
                    lock.close()
            self.assertEqual(len(list(attempts.iterdir())), count)
            self.assertFalse((attempts / token).exists())
            if phase == "verification" and count == 256 and blocker is None:
                self.assertIn("Verification attempt limit (256) reached", result.stdout)
            if phase == "activation" and count == 128 and blocker is None:
                self.assertIn("Activation attempt limit (128) reached", result.stdout)
            return result.returncode

    @unittest.skipUnless(control.os.name == "posix", "Linux helper shell admission")
    def test_activation_admits_a_control_sweep_without_retiring_earlier_attempts(self):
        for count in (63, 64, 127, 128):
            with self.subTest(count=count):
                self.assertEqual(self._admission("activation", count) == 0, count < 128)
        for blocker in ("active", "closing", "dangling-closing", "lock"):
            with self.subTest(blocker=blocker):
                self.assertNotEqual(self._admission("activation", 64, blocker), 0)
        self.assertNotIn("activation", control.CACHE_ONLY_PHASES)

    @unittest.skipUnless(control.os.name == "posix", "Linux helper shell admission")
    def test_toolchain_admits_64_and_127_but_refuses_128(self):
        for count, allowed in ((63, True), (64, True), (127, True), (128, False)):
            with self.subTest(count=count):
                self.assertEqual(self._admission("toolchain", count) == 0, allowed)

    @unittest.skipUnless(control.os.name == "posix", "Linux helper shell admission")
    def test_verification_admits_long_sequences_without_releasing_prior_attempts(self):
        for count, allowed in ((63, True), (64, True), (127, True), (128, True),
                               (255, True), (256, False)):
            with self.subTest(count=count):
                self.assertEqual(self._admission("verification", count) == 0, allowed)
        for blocker in ("active", "closing", "dangling-closing", "lock"):
            for count in (64, 128, 255):
                with self.subTest(blocker=blocker, count=count):
                    self.assertNotEqual(self._admission("verification", count, blocker), 0)
        self.assertNotIn("verification", control.CACHE_ONLY_PHASES)

    @unittest.skipUnless(control.os.name == "posix", "Linux helper shell admission")
    def test_other_phase_windows_are_unchanged(self):
        for phase in ("image-dev", "image-backend", "development", "recreate-services"):
            for count, allowed in ((63, True), (64, False)):
                with self.subTest(phase=phase, count=count):
                    self.assertEqual(self._admission(phase, count) == 0, allowed)
        for count, allowed in ((127, True), (128, False)):
            with self.subTest(phase="iteration", count=count):
                self.assertEqual(self._admission("iteration", count) == 0, allowed)

    @unittest.skipUnless(control.os.name == "posix", "Linux helper shell admission")
    def test_toolchain_still_refuses_active_closing_and_locked_group(self):
        for blocker in ("active", "closing", "dangling-closing", "lock"):
            with self.subTest(blocker=blocker):
                self.assertNotEqual(self._admission("toolchain", 0, blocker), 0)

    def test_small_idle_stop_budget_cannot_start_a_build_or_ignore_inode_pressure(self):
        instance = self._control()
        minimum = control.MIN_FREE_CONTROL_BYTES
        request = dict(idle_stop_only=True, attempt="a" * 32, config_sha256="b" * 64,
                       source_root="/worktrees/example", image_id=IMAGE, ui_mode="gui")
        with mock.patch.object(instance, "space", return_value={**LOW_SPACE, "available_inodes": 0}), \
                mock.patch.object(instance, "helper_args", return_value=["helper"]), \
                mock.patch.object(control.subprocess, "Popen") as start:
            for phase, inputs in (("iteration", {}), ("development", request),
                                  ("iteration", dict(request, restart_backend=True)),
                                  ("iteration", dict(request, capture_native_terminal=True)),
                                  ("iteration", dict(request, idle_stop_only=1))):
                with self.subTest(phase=phase, inputs=inputs), self.assertRaisesRegex(control.BuildControlError,
                                                                                   "Invalid build-space"):
                    with instance.operation(phase, inputs, minimum_free_bytes=minimum):
                        self.fail("unsupported operation entered")
            with self.assertRaisesRegex(control.BuildControlError, "inode"):
                with instance.operation("iteration", request, minimum_free_bytes=minimum):
                    self.fail("stop accepted without a durable journal")
            with self.assertRaisesRegex(control.BuildControlError, "32 GiB"):
                with instance.operation("iteration", {}):
                    self.fail("ordinary restart entered")
            start.assert_not_called()

    def test_plain_idle_stop_under_32_gib_rechecks_the_pinned_volume_before_any_stop(self):
        minimum = control.MIN_FREE_CONTROL_BYTES
        inputs = dict(idle_stop_only=True, attempt="a" * 32, config_sha256="b" * 64,
                      source_root="/worktrees/example", image_id=IMAGE, ui_mode="headless")
        for inodes in (0, 2048):
            instance = self._control()
            space = {**LOW_SPACE, "available_inodes": 2048}
            logger = mock.Mock(stdin=io.BytesIO())
            logger.wait.return_value = 0
            with self.subTest(inodes=inodes), mock.patch.dict(control.os.environ, {}, clear=True), \
                 mock.patch.object(instance, "space", side_effect=[space, dict(space, available_inodes=inodes),
                                                                    space]) as measure, \
                 mock.patch.object(instance, "helper_args", return_value=["helper"]), \
                 mock.patch.object(instance, "_line", side_effect=["READY", "LOGGED"]), \
                 mock.patch.object(instance, "_pin_operation_helper", return_value="b" * 64), \
                 mock.patch.object(instance, "write") as write, \
                 mock.patch.object(control.subprocess, "Popen", return_value=logger) as spawn, \
                 mock.patch.object(control, "mirror_console"):
                entered = False
                try:
                    with instance.operation("iteration", inputs, minimum_free_bytes=minimum) as operation:
                        entered = True
                        self.assertEqual(operation["receipt"]["minimum_free_bytes"], minimum)
                        with self.assertRaisesRegex(control.BuildControlError, "stop"):
                            instance.build(operation, {}, "backend")
                        operation["receipt"]["state"] = "succeeded"
                except control.BuildControlError as error:
                    self.assertIn("inode", str(error))
                self.assertEqual(entered, bool(inodes))
                spawn.assert_called_once()
                self.assertEqual(measure.call_args_list[:2], [mock.call(count_inodes=True)] * 2)
                terminal, = [c.args[1] for c in write.call_args_list if c.args[0].endswith("/terminal.json")]
                self.assertEqual(terminal["state"], "succeeded" if inodes else "failed-confirmed")
                self.assertEqual(terminal["filesystem_after"]["minimum_free_bytes"], minimum)

    def test_terminal_retry_admission_failures_preserve_pinned_current_only_before_handoff(self):
        for stage in ("reserve", "recheck", "started", "ordinary"):
            instance = self._control()
            logger = mock.Mock(stdin=io.BytesIO())
            logger.wait.return_value = 0
            inputs = {} if stage == "ordinary" else {
                "completed_recreation": {"failed_start_sha256": "c" * 64}, "terminal_observation": {}}
            error = control.BuildControlError("admission failed")
            with self.subTest(stage=stage), \
                 mock.patch.dict(control.os.environ, {}, clear=True), \
                 mock.patch.object(instance, "space", return_value={"available_bytes": 64 * 1024**3}), \
                 mock.patch.object(instance, "helper_args", return_value=["helper"]), \
                 mock.patch.object(instance, "_line", side_effect=["READY", "LOGGED"]), \
                 mock.patch.object(instance, "_pin_operation_helper", return_value="b" * 64), \
                 mock.patch.object(instance, "write") as write, \
                 mock.patch.object(control.subprocess, "Popen", return_value=logger), \
                 mock.patch.object(control, "current_engine", return_value=mock.Mock(engine="podman")), \
                 mock.patch.object(instance, "_reserve", side_effect=error if stage == "reserve" else None), \
                 mock.patch.object(control, "mirror_console"):
                with self.assertRaisesRegex(control.BuildControlError, "admission failed"):
                    with instance.operation("development", inputs) as operation:
                        if stage == "started":
                            operation.pop("terminal_retry_pending")
                        raise error
                terminal, = [c.args[1] for c in write.call_args_list if c.args[0].endswith("/terminal.json")]
                self.assertEqual(terminal["state"], "failed-confirmed")
                paths = [c.args[0] for c in write.call_args_list]
                self.assertEqual("development/current.json" in paths, stage in ("ordinary", "started"))
                self.assertNotIn("development/verified.json", paths)

    def test_receipt_reports_the_phase_specific_attempt_limit(self):
        for phase, limit in (("toolchain", 128), ("iteration", 128),
                             ("verification", 256), ("activation", 128),
                             ("image-dev", 64), ("image-backend", 64),
                             ("development", 64), ("recreate-services", 64)):
            instance = self._control()
            logger = mock.Mock(stdin=io.BytesIO())
            logger.wait.return_value = 0
            with self.subTest(phase=phase), \
                 mock.patch.dict(control.os.environ, {}, clear=True), \
                 mock.patch.object(instance, "space", return_value={"available_bytes": 64 * 1024**3}), \
                 mock.patch.object(instance, "helper_args", return_value=["helper"]), \
                 mock.patch.object(instance, "_line", side_effect=["READY", "LOGGED"]), \
                 mock.patch.object(instance, "_pin_operation_helper", return_value="b" * 64), \
                 mock.patch.object(instance, "write") as write, \
                 mock.patch.object(control.subprocess, "Popen", return_value=logger), \
                 mock.patch.object(control, "mirror_console"):
                with instance.operation(phase, {}) as operation:
                    operation["receipt"]["state"] = "succeeded"
                    self.assertEqual(operation["receipt"]["attempt_limit"], limit)
                    self.assertEqual(operation["writer_lease"].phase, phase)
                    self.assertNotIn("writer_receipt", operation)
                terminal = [call.args[1] for call in write.call_args_list
                            if call.args[0].endswith("/terminal.json")]
                self.assertEqual(len(terminal), 1)
                self.assertEqual(terminal[0]["attempt_limit"], limit)
                self.assertEqual(operation["writer_receipt"].attempt, terminal[0]["attempt"])
                self.assertNotIn("writer_lease", terminal[0])
                self.assertNotIn("writer_receipt", terminal[0])


class DevelopmentCachePublicationTests(unittest.TestCase):
    def setUp(self):
        self.control = object.__new__(control.BuildControl)
        self.control.namespace = ""
        self.token, self.helper = "a" * 32, "b" * 64
        self.root = "development/attempts/" + self.token
        logger = mock.Mock()
        logger.poll.return_value = None
        self.operation = {"root": self.root, "receipt": {"phase": "development", "attempt": self.token},
                          "helper_container_id": self.helper, "logger": logger, "lease_ready": True}
        self.control._active_operation = self.operation
        self.control.helper_args = mock.Mock(return_value=["ordinary-helper"])
        self.capture = self.enter_patch(control, "bounded_capture")
        self.capture.return_value = subprocess.CompletedProcess([], 0, stdout=b"", stderr=b"")
        self.enter_patch(control, "docker_argv").side_effect = lambda *args: ["docker", *args]

    def enter_patch(self, owner, name):
        handle = mock.patch.object(owner, name)
        self.addCleanup(handle.stop)
        return handle.start()

    def test_build_space_uses_live_lease_and_preserves_outside_probe(self):
        self.capture.return_value.stdout = b"Filesystem blocks used free capacity path\n/dev/sda 30 10 20 33% /control\n"
        self.control._windows_backing_volume = lambda: None
        self.control.namespace = "retained"
        self.control.namespace_registry_sha256 = "e" * 64
        self.assertEqual(self.control.space()["available_bytes"], 20480)
        cmd = self.capture.call_args.args[0]
        self.assertEqual(cmd[:5], ["docker", "exec", "--user", "65532:65532", self.helper])
        self.assertIn(self.control.namespace_registry_sha256, cmd[-1])
        self.assertIn("df -Pk /control", cmd[-1])
        self.control.helper_args.assert_not_called()
        self.control._active_operation = None
        self.assertEqual(self.control.space()["used_bytes"], 10240)
        self.control.helper_args.assert_called_once_with("df -Pk /control")

    def test_idle_control_space_observes_bytes_and_inodes_on_the_same_mount(self):
        self.control._windows_backing_volume = lambda: None
        sample = b"Filesystem blocks used free capacity path\n/dev/sda 30 10 20 33% /control\n"
        self.capture.return_value.stdout = sample + sample
        observed = self.control.space(count_inodes=True)
        self.assertEqual(observed["available_bytes"], 20480)
        self.assertEqual(observed["available_inodes"], 20)
        self.assertIn("df -Pi /control", self.capture.call_args.args[0][-1])
        for extra in (b"", sample.replace(b"sda", b"sdb"), sample.replace(b" 20 ", b" - ")):
            self.capture.return_value.stdout = sample + extra
            with self.assertRaises(control.BuildControlError):
                self.control.space(count_inodes=True)

    def test_space_rejects_lost_lease_before_or_during_measurement(self):
        self.operation["logger"].poll.return_value = 1
        with self.assertRaises(control.ControlOutcomeUnknown):
            self.control.space()
        self.capture.assert_not_called()
        self.operation["logger"].poll.side_effect = [None, 1]
        with self.assertRaises(control.ControlOutcomeUnknown):
            self.control.space()
        self.capture.assert_called_once()
        self.control.helper_args.assert_not_called()

    def test_failed_space_probe_does_not_spawn_a_fallback(self):
        self.capture.side_effect = control.DockerObservationBudgetExceeded("timeout")
        with self.assertRaises(control.DockerObservationBudgetExceeded):
            self.control.require_build_space(operation=self.operation)
        self.assertNotIn("filesystem_before_build", self.operation["receipt"])
        self.control.helper_args.assert_not_called()

    def test_service_pins_and_compose_use_the_current_helper_only_while_starting(self):
        self.operation["receipt"]["state"] = "starting-services"
        for name in ("compose.json", "receipt.json"):
            self.control.write_bytes(self.root + "/" + name, b"service pins\n")
            cmd = self.capture.call_args.args[0]
            self.assertEqual(cmd[:3], ["docker", "exec", "-i"])
            self.assertIn(self.helper, cmd)
            self.assertIn("terminal.json", cmd[-1])
            self.assertIn("active", cmd[-1])
        self.control.helper_args.assert_not_called()
        self.operation["receipt"]["state"] = "succeeded"
        self.control.write_bytes(self.root + "/receipt.json", b"final\n")
        self.assertEqual(self.capture.call_args.args[0], ["ordinary-helper"])

    def test_only_the_two_early_cache_publications_exec_in_the_existing_lease(self):
        for path in (self.root + "/backend-cache.json", "backend/group-storage.json"):
            self.control.write_bytes(path, b"cache profile\n")
            cmd = self.capture.call_args.args[0]
            self.assertEqual(cmd[:-1], ["docker", "exec", "-i", "--user", "65532:65532", self.helper,
                                        "/bin/bash", "-euo", "pipefail", "-c"])
            self.assertEqual(self.capture.call_args.kwargs["data"], b"cache profile\n")
            self.assertEqual(self.capture.call_args.kwargs["timeout"], 90)
            self.assertIn("sync ", cmd[-1])
        self.control.helper_args.assert_not_called()
        for path in (self.root + "/terminal.json", "development/verified.json", "development/current.json"):
            self.control.write_bytes(path, b"ordinary publication\n")
            self.assertEqual(self.capture.call_args.args[0], ["ordinary-helper"])
        self.control._active_operation = None
        self.control.write_bytes("backend/group-storage.json", b"outside the operation\n")
        self.assertEqual(self.capture.call_args.args[0], ["ordinary-helper"])

    def test_verification_logs_use_the_live_owner_and_never_a_late_writer(self):
        self.operation["receipt"].update(phase="verification", state="running")
        self.operation["root"] = root = "verification/attempts/" + self.token
        for log in ("stdout.log", "stderr.log"):
            self.control.write_bytes(root + "/" + log, b"evidence\n")
            command = self.capture.call_args.args[0]
            self.assertEqual(command[:6], ["docker", "exec", "-i", "--user", "65532:65532", self.helper])
            self.assertIn("flock -n", command[-1])
            self.assertIn(root + "/terminal.json", command[-1])
            self.assertIn("/control/active", command[-1])
            self.assertEqual(self.capture.call_args.kwargs["data"], b"evidence\n")
        self.capture.reset_mock()
        with self.assertRaises(control.ControlOutcomeUnknown):
            self.control.write_bytes("verification/attempts/" + "f"*32 + "/stdout.log", b"wrong")
        self.operation["logger"].poll.return_value = 0
        with self.assertRaises(control.ControlOutcomeUnknown):
            self.control.write_bytes(root + "/stderr.log", b"lost")
        self.control._active_operation = None
        with self.assertRaises(control.ControlOutcomeUnknown):
            self.control.write_bytes(root + "/stdout.log", b"unbound")
        self.capture.assert_not_called()
        self.control.helper_args.assert_not_called()

    def test_lost_or_malformed_lease_cannot_fall_back_to_a_new_writer(self):
        self.operation["logger"].poll.return_value = 0
        with self.assertRaises(control.ControlOutcomeUnknown):
            self.control.write_bytes("backend/group-storage.json", b"cache\n")
        self.operation["logger"].poll.return_value = None
        self.operation["root"] = "development/attempts/" + "0" * 32
        with self.assertRaises(control.ControlOutcomeUnknown):
            self.control.write_bytes("backend/group-storage.json", b"cache\n")
        self.capture.assert_not_called()
        self.control.helper_args.assert_not_called()

    @unittest.skipUnless(sys.platform.startswith("linux"), "uses Linux advisory directory locks")
    def test_late_cache_write_cannot_cross_locked_or_terminal_development(self):
        import fcntl
        import os
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            attempt = base / self.root
            attempt.mkdir(parents=True)
            (base / "active").write_text(self.token + "\n")
            self.control.path = lambda p: str(base / p)
            target = base / "backend/group-storage.json"
            def execute(cmd, *, data, timeout):
                self.assertEqual(cmd[1], "exec")
                return subprocess.run(cmd[-5:], input=data, capture_output=True, timeout=timeout)
            self.capture.side_effect = execute
            self.control.write_bytes("backend/group-storage.json", b"first\n")
            self.assertEqual(target.read_bytes(), b"first\n")
            fd = os.open(attempt, os.O_RDONLY)
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                with self.assertRaises(control.BuildControlError):
                    self.control.write_bytes("backend/group-storage.json", b"late\n")
            finally:
                os.close(fd)
            (attempt / "terminal.json").write_text("{}")
            with self.assertRaises(control.BuildControlError):
                self.control.write_bytes("backend/group-storage.json", b"late\n")
            self.assertEqual(target.read_bytes(), b"first\n")
            self.control.helper_args.assert_not_called()


if __name__ == "__main__":
    unittest.main()
