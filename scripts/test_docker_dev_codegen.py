"""Lightweight source and provenance checks for the fixed-service codegen route."""
from __future__ import annotations

import json
import hashlib
import stat
import os
import shutil
import subprocess
import sys
from pathlib import Path
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import docker_dev_codegen as codegen  # noqa: E402


class DockerDevCodegenTests(unittest.TestCase):
    @unittest.skipUnless(os.name == "posix", "guest probe uses Linux directory semantics")
    def test_source_probe_refuses_borrowed_paths_and_removes_only_its_manifest(self):
        with tempfile.TemporaryDirectory() as temporary:
            fixture = Path(temporary).resolve()
            parent = fixture / "codegen-source-probe"
            outside = fixture / "outside"
            outside.mkdir()
            token = "d"*32
            sentinel = outside / token / "retained"
            sentinel.parent.mkdir()
            sentinel.write_bytes(b"only copy")
            (fixture / "backend_source.py").write_text("""
def capture_live_source_manifest(source, git, root):
    target = root / '.fullmag-live-source' / 'manifest.json'
    target.parent.mkdir()
    target.write_bytes(b'{}')
    return target
""")
            source = codegen.SOURCE_PROBE_SCRIPT.replace("/build/codegen-source-probe", str(parent))
            source = source.replace('"/opt/fullmag"', repr(str(fixture)))
            def probe():
                return subprocess.run([sys.executable, "-B", "-c", source, token], cwd=fixture,
                                      capture_output=True, timeout=5)
            parent.symlink_to(outside, target_is_directory=True)
            self.assertNotEqual(probe().returncode, 0)
            self.assertEqual(sentinel.read_bytes(), b"only copy")
            parent.unlink()
            (parent / token).mkdir(parents=True)
            borrowed = parent / token / "existing"
            borrowed.write_bytes(b"retained")
            self.assertNotEqual(probe().returncode, 0)
            self.assertEqual(borrowed.read_bytes(), b"retained")
            token = "a"*32 + "-f"
            fresh = probe()
            self.assertEqual(fresh.returncode, 0, fresh.stderr)
            self.assertEqual(fresh.stdout, b"{}\n")
            self.assertFalse((parent / token).exists())

    @unittest.skipUnless(os.name == "posix", "guest staging uses Linux directory semantics")
    def test_frontend_stage_binds_owner_and_does_not_remove_unknown_files(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve() / "stage"
            outside = root.parent / "outside"
            outside.mkdir()
            token, owner = "a"*64, "b"*32
            stage = root / token
            source = codegen.STAGE_SCRIPT.replace("/state/development/codegen", str(root))
            def execute(mode, filename="", key=owner, data=b"payload"):
                return subprocess.run([sys.executable, "-B", "-c", source, token, key, mode, filename],
                                      input=data, capture_output=True, timeout=5)
            root.symlink_to(outside)
            self.assertNotEqual(execute("write", "stdout.raw.json").returncode, 0)
            self.assertFalse(list(outside.iterdir()))
            root.unlink()
            write = execute("write", "stdout.raw.json")
            self.assertEqual(write.returncode, 0, write.stderr)
            self.assertNotEqual(execute("write", "stdout.raw.json", data=b"foreign").returncode, 0)
            self.assertEqual((stage/"stdout.raw.json").read_bytes(), b"payload")
            self.assertEqual(execute("write", "codegen-proof.json").returncode, 0)
            self.assertNotEqual(execute("cleanup", key="c"*32).returncode, 0)
            generated = stage/"openapi-v2.json"
            before = outside/"results"
            before.write_bytes(b"retained")
            generated.symlink_to(before)
            self.assertNotEqual(execute("read", generated.name).returncode, 0)
            self.assertNotEqual(execute("cleanup").returncode, 0)
            generated.unlink()
            generated.write_bytes(b"generated")
            self.assertEqual(execute("read", generated.name).stdout, b"generated")
            unknown = stage/"other"
            unknown.write_bytes(b"foreign")
            self.assertNotEqual(execute("cleanup").returncode, 0)
            self.assertEqual(unknown.read_bytes(), b"foreign")
            self.assertEqual(generated.read_bytes(), b"generated")
            unknown.rename(outside/"other")
            cleanup = execute("cleanup")
            self.assertEqual(cleanup.returncode, 0, cleanup.stderr)
            self.assertFalse(stage.exists())
            self.assertEqual(before.read_bytes(), b"retained")

    @unittest.skipUnless(os.name == "posix", "uses Linux symlinks")
    def test_codegen_refuses_redirected_checkout_or_control_ancestors(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary).resolve()
            outside = source/"other"
            outside.mkdir()
            (source/"apps").symlink_to(outside)
            (outside/"control-room/src/kernel/api/generated").mkdir(parents=True)
            names = ("openapi-v2.json", "openapi-v2-types.ts", "openapi-v2-client.ts", "openapi-v2-paths.ts")
            with self.assertRaises(codegen.CodegenError):
                codegen._output_baseline(source, names)
            with self.assertRaises(codegen.CodegenError):
                codegen._publish_outputs(source, dict.fromkeys(names, b"foreign"), dict.fromkeys(names))
            control = source / "control"
            control.mkdir()
            (control/"backend").symlink_to(outside)
            script = codegen.ATOMIC_CONTROL_WRITE_SCRIPT.replace("/opt/fullmag/control", str(control))
            receipt = control/"backend/codegen/openapi-v2/last-failure.json"
            result = subprocess.run([sys.executable, "-B", "-c", script, str(receipt)],
                                    input=b"{}", capture_output=True, timeout=5)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((outside/"codegen").exists())

    @unittest.skipUnless(os.name == "posix", "guest check uses POSIX shell")
    def test_frontend_checks_preserve_guest_exit_and_detect_lost_transport(self):
        def fixture(_container, argv, **_kwargs):
            result = subprocess.run(argv, capture_output=True, timeout=5)
            if result.returncode:
                raise codegen.CodegenError("failed", exit_code=result.returncode, stdout=result.stdout,
                                           stderr=result.stderr)
            return result.stdout, result.stderr

        with mock.patch.object(codegen, "_exec", side_effect=fixture):
            stdout, stderr = codegen._run_frontend("frontend", ["/bin/echo", "ok"], confirm_exit=True)
            self.assertEqual((stdout, stderr), (b"ok\n", b""))
            with self.assertRaises(codegen.CodegenError) as failed:
                codegen._run_frontend("frontend", ["/bin/sh", "-c", "echo bad >&2; exit 7"], confirm_exit=True)
            self.assertEqual(failed.exception.stderr, b"bad\n")
            self.assertEqual(failed.exception.exit_code, 7)
            self.assertFalse(failed.exception.reconciliation_required)
        with mock.patch.object(codegen, "_exec", side_effect=codegen.CodegenError("lost client", exit_code=1)):
            with self.assertRaises(codegen.CodegenError) as unknown:
                codegen._run_frontend("frontend", ["opaque"], confirm_exit=True)
            self.assertTrue(unknown.exception.reconciliation_required)

    def test_qa_selection_and_exec_use_the_same_engine_and_native_subpaths(self):
        import docker_engine_inventory as inventory

        binding = mock.Mock(engine="podman", prefix=["docker", "--host", "unix:///runtime/podman.sock"])
        binding.argv.side_effect = lambda *args: [*binding.prefix, *args]
        binding.native_argv.side_effect = lambda *args: ["podman", *args]
        selected, identity, services = self._wsl_services()
        document = services["backend"]
        for mount in document["Mounts"]:
            if mount["Type"] == "volume":
                mount["Source"] = "/volumes/" + mount["Name"]
            if mount["Destination"] == "/opt/fullmag/source":
                mount["Source"] = str(selected)
        native = json.loads(json.dumps(document))
        next(m for m in native["Mounts"] if m["Destination"] == "/build")["SubPath"] = "private/backend"
        with mock.patch.object(inventory, "resolve_engine", return_value=binding), inventory.engine_scope(), \
                mock.patch.object(codegen, "_capture", return_value=(document["Id"].encode(), b"")) as capture, \
                mock.patch.object(inventory, "_json", side_effect=[[document], [native]]) as probes:
            self.assertEqual(codegen._docker_argv(["exec", document["Id"], "probe"]),
                             [*binding.prefix, "exec", document["Id"], "probe"])
            identifier, actual = codegen._running_service("project", "backend", identity, selected)
            self.assertEqual(identifier, document["Id"])
            self.assertIn("--no-trunc", capture.call_args.args[0])
            self.assertEqual([call.args[0][0] for call in probes.call_args_list], ["docker", "podman"])
            self.assertEqual(codegen._mount_for(actual, "/build")["SubPath"], "private/backend")

    def test_qa_inspection_refuses_short_ids_and_conflicting_subpaths_without_fallback(self):
        import docker_engine_inventory as inventory

        binding = mock.Mock(engine="podman", prefix=["docker"])
        with mock.patch.object(inventory, "resolve_engine", return_value=binding), inventory.engine_scope(), \
                mock.patch.object(inventory, "_json", side_effect=inventory.EngineError("conflict")) as probes, \
                mock.patch.object(codegen, "_capture", side_effect=AssertionError("unbound inspect")):
            with self.assertRaises(codegen.CodegenError):
                codegen._inspect("a" * 12)
            probes.assert_not_called()
            with self.assertRaisesRegex(codegen.CodegenError, "conflict"):
                codegen._inspect("b" * 64)

    def test_failed_command_retains_both_streams_and_exit_code(self) -> None:
        command = [sys.executable, '-B', '-c',
                   'import sys; print("compiler diagnostic"); print("wrapper failure", file=sys.stderr); sys.exit(7)']
        with mock.patch.object(codegen, '_docker_argv', return_value=command):
            with self.assertRaises(codegen.CodegenError) as raised:
                codegen._capture(('fixture',), timeout=5)
        self.assertEqual(raised.exception.exit_code, 7)
        self.assertEqual(raised.exception.stdout.strip(), b'compiler diagnostic')
        self.assertEqual(raised.exception.stderr.strip(), b'wrapper failure')
        self.assertFalse(raised.exception.reconciliation_required)

    @unittest.skipUnless(os.name == "posix", "requires POSIX hardlinks and O_NOFOLLOW")
    def test_backend_probe_accepts_only_sealed_shared_binaries(self) -> None:
        script = codegen.BACKEND_DOCUMENTS_SCRIPT
        functions = script[script.index("def read(path):"):script.index("\nprint(json.dumps({")]
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "api"
            target.write_bytes(b"sealed test binary")
            alias = Path(directory) / "shared"
            os.link(target, alias)
            target.chmod(0o555)
            proxy = mock.Mock(wraps=os)
            proxy.open.side_effect = lambda _path, flags: os.open(target, flags)
            namespace = {"os": proxy, "stat": stat, "hashlib": hashlib, "json": json,
                         "MAXIMUM": 16 * 1024 * 1024,
                         "FLAGS": os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW}
            exec(compile(functions, "<backend-provenance-probe>", "exec"), namespace)
            digest = namespace["digest_binary"]
            expected = hashlib.sha256(target.read_bytes()).hexdigest()
            self.assertEqual(digest("fullmag-api"), expected)
            # Mutable metadata must never inherit the binary hardlink policy.
            with self.assertRaisesRegex(RuntimeError, "handoff"):
                namespace["read"]("receipt.json")
            target.chmod(0o755)
            with self.assertRaisesRegex(RuntimeError, "sealed shared"):
                digest("fullmag-api")
            target.chmod(0o555)
            original = target
            symlink = Path(directory) / "symlink"
            symlink.symlink_to(original)
            target = symlink
            with self.assertRaises(OSError):
                digest("fullmag-api")
            target = original
            # Legitimate concurrent retention may release another hardlink.
            def read_and_release(fd, size):
                if alias.exists():
                    alias.unlink()
                return os.read(fd, size)
            proxy.read.side_effect = read_and_release
            self.assertEqual(digest("fullmag-api"), expected)
            changed = False
            def read_and_touch(fd, size):
                nonlocal changed
                if not changed:
                    before = target.stat()
                    os.utime(target, ns=(before.st_atime_ns, before.st_mtime_ns + 1_000_000))
                    changed = True
                return os.read(fd, size)
            proxy.read.side_effect = read_and_touch
            with self.assertRaisesRegex(RuntimeError, "changed while hashing"):
                digest("fullmag-api")


    @unittest.skipUnless(os.name == "posix" and shutil.which("bash"), "requires executable POSIX shell fixture")
    def test_just_wrapper_preserves_explicit_codegen_checkout(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            interpreter = Path(directory) / "python-probe"
            interpreter.write_text(
                f"#!{sys.executable}\nimport json, sys\n"
                "if sys.argv[1:2] != ['-c']: print(json.dumps(sys.argv[1:]))\n",
                encoding="utf-8",
            )
            interpreter.chmod(0o700)
            root = Path(__file__).resolve().parents[1]
            source = "/example/worktrees/selected checkout"
            recipe = f'python3 "{root}/scripts/docker_dev.py" --repo-root "{root}" codegen-openapi --source-root \'{source}\''
            result = subprocess.run(
                ["bash", str(root / "scripts/just_storage_shell.sh"), recipe],
                env={**os.environ, "FULLMAG_STORAGE_PYTHON": str(interpreter)},
                text=True, capture_output=True, check=True,
            )
            self.assertEqual(json.loads(result.stdout)[-3:], ["codegen-openapi", "--source-root", source])


    @unittest.skipUnless(os.name == "posix" and shutil.which("bash"), "requires executable POSIX shell fixture")
    def test_just_wrapper_admits_only_pinned_cache_maintenance(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            interpreter = Path(directory) / "python-probe"
            interpreter.write_text(f"#!{sys.executable}\nimport json,sys\n"
                                   "if sys.argv[1:2] != ['-c']: print(json.dumps(sys.argv[1:]))\n")
            interpreter.chmod(0o700)
            root = Path(__file__).resolve().parents[1]
            source = "/example/selected checkout"
            prefix = f'python3 "{root}/scripts/docker_dev.py" --repo-root "{root}" '
            body = f"maintain-cache --attempt '{'a'*32}' --config-sha256 '{'b'*64}' --source-root '{source}'"
            def invoke(value):
                return subprocess.run(["bash",str(root/"scripts/just_storage_shell.sh"),prefix+value],
                                      env={**os.environ,"FULLMAG_STORAGE_PYTHON":str(interpreter)},
                                      text=True,capture_output=True)
            result=invoke(body)
            self.assertEqual(result.returncode,0,result.stderr)
            self.assertEqual(json.loads(result.stdout)[3:],
                             ["maintain-cache","--attempt","a"*32,"--config-sha256","b"*64,"--source-root",source])
            trial = body.replace("maintain-cache", "measure-package")
            for profile in ("baseline-v1", "candidate-zlib-v1"):
                result = invoke(trial + " --profile '" + profile + "'")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(result.stdout)[3:],
                                 ["measure-package","--attempt","a"*32,"--config-sha256","b"*64,
                                  "--source-root",source,"--profile",profile])
            self.assertEqual(invoke(trial + " --profile 'arbitrary'").returncode, 2)
            for rejected in (body+"; true",body+" --max-shared-entries '1'",body.replace("a"*32,"a"*31)):
                with self.subTest(rejected=rejected):
                    result=invoke(rejected)
                    self.assertEqual(result.returncode,2)
                    self.assertEqual(result.stdout,"")

    def test_frontend_requires_readonly_control_but_writable_build_state(self) -> None:
        document = {"Mounts": [
            {"Destination": "/opt/fullmag/source", "Type": "bind", "RW": False},
            {"Destination": "/state/development", "Type": "volume", "RW": True},
            {"Destination": "/opt/fullmag/control", "Type": "volume", "RW": False},
        ]}
        codegen._validate_mounts(document, "frontend")
        document["Mounts"][-1]["RW"] = True
        with self.assertRaisesRegex(codegen.CodegenError, "readonly"):
            codegen._validate_mounts(document, "frontend")

    def test_path_identity_normalizes_windows_and_wsl_forms(self) -> None:
        expected = codegen._path_identity(r"C:\git\fullmag\fullmag")
        for alias in (
            "/mnt/c/git/fullmag/fullmag",
            "/host_mnt/c/git/fullmag/fullmag",
            "/run/desktop/mnt/host/c/git/fullmag/fullmag",
        ):
            self.assertEqual(expected, codegen._path_identity(alias))

    def test_desktop_wsl_source_alias_requires_same_inode(self) -> None:
        alias = "/run/desktop/mnt/host/wsl/docker-desktop-bind-mounts/Ubuntu2/" + "a" * 64
        selected = Path("/selected/checkout")
        with mock.patch.object(Path, "is_dir", return_value=True), mock.patch.object(Path, "samefile", return_value=True):
            self.assertTrue(codegen._source_mount_matches_selected(alias, selected))
            self.assertFalse(codegen._source_mount_matches_selected(alias + "/../other", selected))
        with mock.patch.object(Path, "is_dir", return_value=True), mock.patch.object(Path, "samefile", return_value=False):
            self.assertFalse(codegen._source_mount_matches_selected(alias, selected))
        with mock.patch.object(Path, "is_dir", return_value=True), mock.patch.object(Path, "samefile", side_effect=OSError("missing")):
            self.assertFalse(codegen._source_mount_matches_selected(alias, selected))

    def test_source_match_binds_build_inputs_not_documentation_edits(self) -> None:
        backend = {"commit": "c" * 40, "snapshot": "s" * 64, "source_digest": "d" * 64, "native": {"n": 1}}
        probe = {
            "resolved_commit": "c" * 40,
            "source_snapshot_sha256": "s" * 64,
            "source_digest": "e" * 64,
            "native_source_identity": {"n": 1},
        }
        self.assertTrue(codegen._source_matches(probe, backend))
        self.assertFalse(codegen._source_matches({**probe, "source_snapshot_sha256": "t" * 64}, backend))
        self.assertFalse(codegen._source_matches({**probe, "native_source_identity": {"n": 2}}, backend))

    def test_codegen_can_verify_a_guest_staging_proof_without_relabelling_the_binary(self):
        receipt_sha = "1" * 64
        native = {"source_snapshot_sha256": "a" * 64, "source_snapshot_dirty": True}
        backend = {"commit": "e" * 40, "snapshot": "a" * 64, "source_digest": "b" * 64,
                   "native": native, "worktree_state": "dirty"}
        doc = {"schema": "fullmag.docker-backend-live-source.v1", "resolved_commit": "e" * 40,
               "source_snapshot_sha256": "c" * 64, "source_digest": "d" * 64,
               "native_source_identity": {**native, "source_snapshot_sha256": "c" * 64}}
        binding = {"schema": "fullmag.dev-git-index.v1", "receipt_sha256": receipt_sha,
                   "build_snapshot": backend["snapshot"], "checkout_snapshot": doc["source_snapshot_sha256"],
                   "manifest_sha256": codegen._sha256(codegen._canonical_json(doc))}
        observed = codegen._canonical_json({"manifest": doc, "git_index": binding})
        with mock.patch.object(codegen, "_exec", return_value=(observed, b"")):
            with self.assertRaises(codegen.CodegenError):
                codegen._probe_source("id", "abcd")
            probe, _ = codegen._probe_source("id", "abcd", dev_index=True)
        self.assertFalse(codegen._source_matches(probe, backend))
        self.assertTrue(codegen._dev_source_matches(probe, backend, receipt_sha))
        self.assertFalse(codegen._dev_source_matches(probe, backend, "2" * 64))
        self.assertFalse(codegen._dev_source_matches({**probe, "source_digest": "3" * 64}, backend, receipt_sha))
        self.assertFalse(codegen._dev_source_matches(probe, {**backend, "snapshot": "f" * 64}, receipt_sha))
        proof = codegen._build_proof("project", "b", "f", probe, backend, receipt_sha,
                                     "4" * 64, "5" * 64, b"{}", b"")
        self.assertEqual(proof["source_identity"]["source_snapshot_sha256"], backend["snapshot"])
        self.assertEqual(proof["source_identity"]["source_digest"], backend["source_digest"])
        self.assertEqual(proof["git_index"]["checkout_snapshot"], doc["source_snapshot_sha256"])

    def test_source_probe_uses_backend_module_root(self) -> None:
        self.assertIn('sys.path.insert(0, "/opt/fullmag")', codegen.SOURCE_PROBE_SCRIPT)

    def test_frontend_codegen_runs_from_persistent_workspace_state(self) -> None:
        with mock.patch.object(codegen, "_exec", return_value=(b"ok", b"")) as execute:
            codegen._run_frontend("frontend-id", ("/usr/local/bin/node", "--version"))
        _container, _arguments = execute.call_args.args[:2]
        options = execute.call_args.kwargs
        self.assertEqual(options["workdir"], "/state/development/workspace")
        self.assertEqual(options["environment"]["HOME"], "/state/development")
        self.assertEqual(options["environment"]["npm_config_store_dir"], "/state/development/pnpm-store")

    @unittest.skipUnless(os.name == "posix", "requires POSIX exec semantics")
    def test_openapi_export_configures_image_device_access_before_exact_binary_exec(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            entrypoint = root / "entrypoint.py"
            api_binary = root / "fullmag-api"
            policy_marker = root / "policy-marker"
            child_result = root / "child-result.json"
            entrypoint.write_text(
                "import os\n"
                "from pathlib import Path\n"
                "def _configure_device_access():\n"
                "    if os.environ.get('TEST_DEVICE_POLICY') != 'valid':\n"
                "        raise RuntimeError('image device policy rejected')\n"
                "    Path(os.environ['TEST_POLICY_MARKER']).write_text('configured')\n",
                encoding="utf-8",
            )
            api_binary.write_text(
                f"#!{sys.executable}\n"
                "import json, os, sys\n"
                "from pathlib import Path\n"
                "Path(os.environ['TEST_CHILD_RESULT']).write_text(json.dumps({\n"
                "    'argv': sys.argv,\n"
                "    'policy': Path(os.environ['TEST_POLICY_MARKER']).read_text(),\n"
                "}))\n",
                encoding="utf-8",
            )
            api_binary.chmod(0o700)
            command = codegen._api_openapi_export_arguments(
                python=sys.executable,
                entrypoint_path=str(entrypoint),
                api_binary=str(api_binary),
            )
            self.assertEqual(
                codegen._api_openapi_export_arguments(),
                (
                    codegen.API_EXPORT_PYTHON,
                    "-I",
                    "-B",
                    "-c",
                    codegen.API_OPENAPI_EXPORT_SCRIPT,
                    "/opt/fullmag/entrypoint.py",
                    "/opt/fullmag/package/bin/fullmag-api",
                    "--print-openapi-v2",
                ),
            )

            environment = {
                **os.environ,
                "TEST_DEVICE_POLICY": "valid",
                "TEST_POLICY_MARKER": str(policy_marker),
                "TEST_CHILD_RESULT": str(child_result),
            }
            completed = subprocess.run(command, env=environment, text=True, capture_output=True)
            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertEqual(
                json.loads(child_result.read_text(encoding="utf-8")),
                {"argv": [str(api_binary), "--print-openapi-v2"], "policy": "configured"},
            )

            child_result.unlink()
            policy_marker.unlink()
            rejected = subprocess.run(
                command,
                env={**environment, "TEST_DEVICE_POLICY": "invalid"},
                text=True,
                capture_output=True,
            )
            self.assertNotEqual(rejected.returncode, 0)
            self.assertIn("image device policy rejected", rejected.stderr)
            self.assertFalse(child_result.exists(), "invalid policy must stop before API exec")
            self.assertFalse(policy_marker.exists())

    def test_running_service_requires_actual_host_source_mount_and_env(self) -> None:
        identity = {
            "project_id": "project-id",
            "worktree_id": "worktree-id",
            "checkout_kind": "worktree",
        }
        labels = {
            "com.docker.compose.project": "project",
            "com.docker.compose.service": "backend",
            "org.fullmag.compose.project": "project",
            "org.fullmag.source.project-id": "project-id",
            "org.fullmag.source.worktree-id": "worktree-id",
            "org.fullmag.source.checkout-kind": "worktree",
        }
        document = {
            "State": {"Running": True},
            "Image": "sha256:" + "a" * 64,
            "Config": {
                "Image": "fullmag/backend:dev",
                "Labels": labels,
                "Env": [r"FULLMAG_SOURCE_HOST_ROOT=C:\git\fullmag\fullmag"],
            },
            "Mounts": [
                {
                    "Destination": "/opt/fullmag/source",
                    "Type": "bind",
                    "RW": False,
                    "Source": "/run/desktop/mnt/host/c/git/fullmag/fullmag",
                },
                {
                    "Destination": "/opt/fullmag/source-git",
                    "Type": "bind",
                    "RW": False,
                    "Source": "/run/desktop/mnt/host/c/git/fullmag/fullmag/.git",
                },
                {"Destination": "/build", "Type": "volume", "RW": True},
                {"Destination": "/opt/fullmag/package", "Type": "volume", "RW": True},
                {"Destination": "/opt/fullmag/control", "Type": "volume", "RW": True},
            ],
        }
        with mock.patch.object(codegen, "_capture", return_value=(b"container-id\n", b"")):
            with mock.patch.object(codegen, "_inspect", return_value=document):
                container, observed = codegen._running_service(
                    "project", "backend", identity, Path(r"C:\git\fullmag\fullmag")
                )
        self.assertEqual(container, "container-id")
        self.assertIs(observed, document)

        document["Config"]["Env"] = [r"FULLMAG_SOURCE_ROOT=C:\git\fullmag\fullmag"]
        with mock.patch.object(codegen, "_capture", return_value=(b"container-id\n", b"")):
            with mock.patch.object(codegen, "_inspect", return_value=document):
                with self.assertRaises(codegen.CodegenError):
                    codegen._running_service(
                        "project", "backend", identity, Path(r"C:\git\fullmag\fullmag")
                    )

    def _wsl_services(self):
        from bootstrap_docker_toolchain import control_volume_name
        selected = Path("/home/kking/git/fullmag/worktrees/antenna")
        alias = "/run/desktop/mnt/host/wsl/docker-desktop-bind-mounts/Ubuntu/" + "5d" * 32
        identity = {"project_id":"project-id", "worktree_id":"worktree-id", "checkout_kind":"worktree"}
        image = "sha256:" + "a" * 64
        ids = {"backend":"b" * 64, "frontend":"f" * 64}
        control = control_volume_name("project")
        owner = "/run/fullmag/frontend-owner"
        owner_options = "rw,nosuid,nodev,noexec,size=1m,uid=65532,gid=65532,mode=0700"
        compose = {"name":"project", "services":{}, "volumes":{}}
        actual = {}
        for role in ids:
            labels = {"com.docker.compose.project":"project", "com.docker.compose.service":role,
                "org.fullmag.compose.project":"project", "org.fullmag.source.project-id":"project-id",
                "org.fullmag.source.worktree-id":"worktree-id", "org.fullmag.source.checkout-kind":"worktree"}
            environment = {"FULLMAG_SOURCE_HOST_ROOT" if role == "backend" else "FULLMAG_SOURCE_ROOT":str(selected)}
            volumes = [{"target":"/opt/fullmag/source", "type":"bind", "read_only":True, "source":str(selected)}]
            pins = {"/opt/fullmag/source":alias}
            if role == "backend":
                volumes.append({"target":"/opt/fullmag/source-git", "type":"bind", "read_only":True,
                    "source":"/home/kking/git/fullmag/.git"})
                pins["/opt/fullmag/source-git"] = "/home/kking/git/fullmag/.git"
            for target, name, readonly in (("/build","build",False), ("/opt/fullmag/package","package",False),
                    ("/opt/fullmag/control","control",role == "frontend")) if role == "backend" else (
                    ("/state/development","state",False), ("/opt/fullmag/control","control",True)):
                compose["volumes"][name] = {"name":control if name == "control" else "project-" + name}
                volumes.append({"target":target,"type":"volume","source":name,"read_only":readonly})
            expected = {"image":image, "environment":environment, "labels":labels,
                "volumes":volumes,"x-fullmag-daemon-binds":pins}
            if role == "frontend":
                expected["tmpfs"] = [owner + ":" + owner_options]
            compose["services"][role] = expected
            mounts = [{"Destination":v["target"],"Type":v["type"],"RW":not v["read_only"],
                **({"Source":pins[v["target"]]} if v["type"] == "bind" else
                   {"Name":compose["volumes"][v["source"]]["name"]})} for v in volumes]
            if role == "frontend":
                mounts.append({"Destination":owner,"Type":"tmpfs","RW":True})
            actual[role] = {"Id":ids[role],"Image":image,"State":{"Running":True},
                "Config":{"Image":image,"Labels":labels,"Env":[k + "=" + v for k,v in environment.items()]},
                "HostConfig":{"ReadonlyRootfs":True,"Privileged":False,
                    "Tmpfs":{owner:owner_options} if role == "frontend" else {}},"Mounts":mounts}
        return selected, identity, actual

    def _select_wsl_service(self, role, fixture, *, same_inode=True):
        selected, identity, actual = fixture
        with mock.patch.object(codegen, "_capture", return_value=(actual[role]["Id"].encode() + b"\n", b"")), mock.patch.object(
                codegen, "_inspect", return_value=actual[role]), mock.patch.object(
                Path, "is_dir", return_value=True), mock.patch.object(
                Path, "samefile", return_value=same_inode), mock.patch.object(
                codegen, "_exec", side_effect=AssertionError("source identity must not fetch alternate admission receipts")):
            return codegen._running_service("project", role, identity, selected)

    def test_wsl_alias_selection_requires_source_inode_for_both_services(self):
        for role in ("backend", "frontend"):
            with self.subTest(role=role):
                fixture = self._wsl_services()
                container, actual = self._select_wsl_service(role, fixture)
                self.assertEqual(container, fixture[2][role]["Id"])
                self.assertIs(actual, fixture[2][role])
                with self.assertRaisesRegex(codegen.CodegenError, "source mount differs"):
                    self._select_wsl_service(role, fixture, same_inode=False)

    def test_wsl_alias_selection_refuses_source_and_service_drift(self):
        for role in ("backend", "frontend"):
            for change in ("source-env", "invalid-alias", "writable-source", "foreign-label", "stopped", "control-bind"):
                with self.subTest(role=role, change=change):
                    fixture = self._wsl_services()
                    actual = fixture[2][role]
                    if change == "source-env":
                        key = "FULLMAG_SOURCE_HOST_ROOT" if role == "backend" else "FULLMAG_SOURCE_ROOT"
                        actual["Config"]["Env"] = [key + "=/foreign/checkout"]
                    elif change == "invalid-alias":
                        actual["Mounts"][0]["Source"] += "/../foreign"
                    elif change == "writable-source":
                        actual["Mounts"][0]["RW"] = True
                    elif change == "foreign-label":
                        actual["Config"]["Labels"]["com.docker.compose.project"] = "foreign"
                    elif change == "stopped":
                        actual["State"]["Running"] = False
                    else:
                        next(m for m in actual["Mounts"] if m["Destination"] == "/opt/fullmag/control")["Type"] = "bind"
                    with self.assertRaises(codegen.CodegenError):
                        self._select_wsl_service(role, fixture)

    def test_backend_provenance_requires_receipt_and_binary_binding(self) -> None:
        receipt_sha = "a" * 64
        provenance_sha = "b" * 64
        binary_sha = "c" * 64
        native = {"source_snapshot_sha256": "d" * 64, "source_snapshot_dirty": True}
        receipt = {
            "schema": "fullmag.direct-compose.backend-build-receipt.v1",
            "state": "succeeded",
            "source": {
                "resolved_commit": "e" * 40,
                "source_digest": "f" * 64,
            },
            "native_source_identity": native,
            "artifacts": [{"path": "bin/fullmag-api", "sha256": binary_sha}],
        }
        provenance = {
            "schema": "fullmag.docker-all-image.v1",
            "state": "succeeded",
            "build_receipt_sha256": receipt_sha,
            "binary_hashes": {"fullmag-api": binary_sha},
        }
        identity, observed_provenance_sha, observed_binary_sha = codegen._validate_backend(
            receipt, provenance, receipt_sha, f"{provenance_sha}:{binary_sha}"
        )
        self.assertEqual(identity["commit"], "e" * 40)
        self.assertEqual(observed_provenance_sha, provenance_sha)
        self.assertEqual(observed_binary_sha, binary_sha)
        provenance["build_receipt_sha256"] = "1" * 64
        with self.assertRaises(codegen.CodegenError):
            codegen._validate_backend(
                receipt, provenance, receipt_sha, f"{provenance_sha}:{binary_sha}"
            )

    def test_mount_validation_requires_named_volume_technical_state(self) -> None:
        mounts = [
            {"Destination": "/opt/fullmag/source", "Type": "bind", "RW": False},
            {"Destination": "/opt/fullmag/source-git", "Type": "bind", "RW": False},
            {"Destination": "/build", "Type": "volume", "RW": True},
            {"Destination": "/opt/fullmag/package", "Type": "volume", "RW": True},
            {"Destination": "/opt/fullmag/control", "Type": "volume", "RW": True},
        ]
        codegen._validate_mounts({"Mounts": mounts}, "backend")
        mounts[2]["Type"] = "bind"
        with self.assertRaises(codegen.CodegenError):
            codegen._validate_mounts({"Mounts": mounts}, "backend")

    def test_source_match_rejects_changed_native_snapshot(self) -> None:
        native = {"source_snapshot_sha256": "a" * 64, "source_snapshot_dirty": False}
        backend = {
            "commit": "b" * 40,
            "snapshot": "a" * 64,
            "source_digest": "c" * 64,
            "native": native,
        }
        probe = {
            "resolved_commit": "b" * 40,
            "source_snapshot_sha256": "a" * 64,
            "source_digest": "c" * 64,
            "native_source_identity": dict(native),
        }
        self.assertTrue(codegen._source_matches(probe, backend))
        probe["native_source_identity"]["source_snapshot_dirty"] = True
        self.assertFalse(codegen._source_matches(probe, backend))

    def test_docker_dev_parser_exposes_codegen_without_lifecycle_options(self) -> None:
        import docker_dev

        parsed = docker_dev._parser().parse_args(["--repo-root", ".", "codegen-openapi"])
        self.assertEqual(parsed.action, "codegen-openapi")
        self.assertIsNone(parsed.source_root)

    def test_output_snapshot_hash_is_canonical_and_changes_with_any_output(self) -> None:
        first = {"b": b"two", "a": b"one"}
        second = {"a": b"one", "b": b"two"}
        self.assertEqual(codegen._output_snapshot_sha256(first), codegen._output_snapshot_sha256(second))
        second["b"] = b"changed"
        self.assertNotEqual(codegen._output_snapshot_sha256(first), codegen._output_snapshot_sha256(second))

    def test_receipt_key_is_deterministic_and_excludes_ephemeral_stage(self) -> None:
        source_identity = {"git_commit": "a" * 40, "source_digest": "b" * 64}
        tools = {"node": "v1", "pnpm": "v2"}
        first = codegen._codegen_receipt_key(source_identity, "c" * 64, "d" * 64, tools)
        second = codegen._codegen_receipt_key(
            dict(reversed(tuple(source_identity.items()))), "c" * 64, "d" * 64,
            dict(reversed(tuple(tools.items()))),
        )
        self.assertEqual(first, second)
        self.assertNotEqual(codegen._codegen_receipt_key(source_identity, "c" * 64, "d" * 64, {"node": "v3", "pnpm": "v2"}), first)

    def test_failure_receipt_is_bounded_and_preserves_uncertain_cleanup(self) -> None:
        error = codegen.CodegenError("stdout " + "x" * 10000, reconciliation_required=True)
        receipt = codegen._failure_receipt_document(
            project="project",
            phase="frontend-codegen",
            error=error,
            backend_id="backend-id",
            frontend_id="frontend-id",
            stage="stage-id",
            cleanup_state="unknown",
            started=0.0,
        )
        self.assertEqual(receipt["state"], "failed")
        self.assertEqual(receipt["outcome"], "unknown")
        self.assertFalse(receipt["staging"]["cleanup_confirmed"])
        self.assertTrue(receipt["error"]["reconciliation_required"])
        self.assertLessEqual(len(receipt["error"]["message"]), 1024)
        self.assertEqual(receipt["staging"]["stage_id"], "stage-id")

    def test_technical_volume_inspection_rejects_redirected_local_volume(self) -> None:
        unsafe = {
            "Name": "volume",
            "Driver": "local",
            "Options": {"type": "none", "o": "bind", "device": "/mnt/c/build"},
            "Scope": "local",
            "Mountpoint": "/var/lib/docker/volumes/volume/_data",
        }
        with mock.patch.object(codegen, "_capture", return_value=(json.dumps([unsafe]).encode(), b"")):
            with self.assertRaises(codegen.CodegenError):
                codegen._inspect_named_volume("volume")

    def test_technical_volume_inspection_binds_frontend_control_subpath(self) -> None:
        from bootstrap_docker_toolchain import control_volume_name

        project = "project"
        control = control_volume_name(project)
        names = {
            "build": "project-build",
            "package": "project-package",
            "state": "project-state",
            "control": control,
        }
        documents = {
            name: {
                "Name": name,
                "Driver": "local",
                "Options": {},
                "Scope": "local",
                "Mountpoint": f"/var/lib/docker/volumes/{name}/_data",
            }
            for name in names.values()
        }
        backend = {
            "Mounts": [
                {"Destination": "/build", "Type": "volume", "RW": True, "Name": names["build"],
                 "Source": f"/var/lib/docker/volumes/{names['build']}/_data"},
                {"Destination": "/opt/fullmag/package", "Type": "volume", "RW": True, "Name": names["package"],
                 "Source": f"/var/lib/docker/volumes/{names['package']}/_data"},
                {"Destination": "/opt/fullmag/control", "Type": "volume", "RW": True, "Name": control,
                 "Source": f"/var/lib/docker/volumes/{control}/_data"},
            ],
            "HostConfig": {"Mounts": [
                {"Type": "volume", "Source": names["build"], "Target": "/build",
                 "VolumeOptions": {"NoCopy": True}},
                {"Type": "volume", "Source": names["package"], "Target": "/opt/fullmag/package",
                 "VolumeOptions": {"NoCopy": True}},
                {"Type": "volume", "Source": control, "Target": "/opt/fullmag/control",
                 "VolumeOptions": {"NoCopy": True}},
            ]},
        }
        frontend = {
            "Mounts": [
                {"Destination": "/state/development", "Type": "volume", "RW": True, "Name": names["state"],
                 "Source": f"/var/lib/docker/volumes/{names['state']}/_data"},
                {
                    "Destination": "/opt/fullmag/control",
                    "Type": "volume",
                    "RW": True,
                    "Name": control,
                    "Source": f"/var/lib/docker/volumes/{control}/_data",
                },
            ],
            "HostConfig": {"Mounts": [
                {"Type": "volume", "Source": names["state"], "Target": "/state/development",
                 "VolumeOptions": {"NoCopy": True}},
                {"Type": "volume", "Source": control, "Target": "/opt/fullmag/control",
                 "VolumeOptions": {"NoCopy": True, "Subpath": "frontend"}},
            ]},
        }
        with mock.patch.object(codegen, "_inspect_named_volume", side_effect=lambda name: documents[name]):
            inspected = codegen._inspect_technical_volumes(project, backend, frontend)
        self.assertEqual(inspected["control_volume_name"], control)
        self.assertEqual(inspected["mounts"]["frontend"]["/opt/fullmag/control"]["subpath"], "frontend")

        frontend["HostConfig"]["Mounts"][1]["VolumeOptions"].pop("Subpath")
        with mock.patch.object(codegen, "_inspect_named_volume", side_effect=lambda name: documents[name]):
            with self.assertRaises(codegen.CodegenError):
                codegen._inspect_technical_volumes(project, backend, frontend)

    def test_output_baseline_and_publication_are_four_file_scoped(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary)
            generated = source / "apps/control-room/src/kernel/api/generated"
            generated.mkdir(parents=True)
            names = ("openapi-v2.json", "openapi-v2-types.ts", "openapi-v2-client.ts", "openapi-v2-paths.ts")
            before = codegen._output_baseline(source, names)
            outputs = {name: name.encode() for name in names}
            published = codegen._publish_outputs(source, outputs, before)
            self.assertEqual(set(published), set(names))
            for name in names:
                self.assertTrue((source / "apps/control-room/src/kernel/api/generated" / name).stat().st_mode & 0o040)

            self.assertEqual({name: (generated / name).read_bytes() for name in names}, outputs)


    @unittest.skipUnless(os.name == "posix", "requires POSIX permission bits")
    def test_published_sources_preserve_group_readability_before_atomic_replace(self) -> None:
        for existing_mode in (None, 0o640):
            with self.subTest(existing_mode=existing_mode), tempfile.TemporaryDirectory() as temporary:
                source = Path(temporary)
                generated = source / "apps/control-room/src/kernel/api/generated"
                generated.mkdir(parents=True)
                names = ("openapi-v2.json", "openapi-v2-types.ts", "openapi-v2-client.ts", "openapi-v2-paths.ts")
                if existing_mode is not None:
                    for name in names:
                        (generated / name).write_bytes(b"previous")
                        (generated / name).chmod(existing_mode)
                before = codegen._output_baseline(source, names)
                replace = os.replace
                observed = []
                expected_mode = 0o644 if existing_mode is None else existing_mode | stat.S_IRGRP
                def publish(prepared, destination):
                    self.assertEqual(stat.S_IMODE(prepared.stat().st_mode), expected_mode)
                    observed.append(destination.name)
                    replace(prepared, destination)
                with mock.patch.object(codegen.os, "replace", side_effect=publish):
                    codegen._publish_outputs(source, {name:name.encode() for name in names}, before)
                self.assertEqual(observed, list(names))
                for name in names:
                    self.assertEqual(stat.S_IMODE((generated / name).stat().st_mode), expected_mode)
                    self.assertEqual((generated / name).read_bytes(), name.encode())

    @unittest.skipUnless(os.name == "posix", "requires POSIX permission bits")
    def test_fchmod_failure_and_source_collision_preserve_existing_outputs(self) -> None:
        for failure in ("fchmod", "collision"):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as temporary:
                source = Path(temporary)
                generated = source / "apps/control-room/src/kernel/api/generated"
                generated.mkdir(parents=True)
                names = ("openapi-v2.json", "openapi-v2-types.ts", "openapi-v2-client.ts", "openapi-v2-paths.ts")
                for name in names:
                    (generated / name).write_bytes(b"previous")
                    (generated / name).chmod(0o640)
                before = codegen._output_baseline(source, names)
                if failure == "collision":
                    (generated / names[0]).write_bytes(b"concurrent edit")
                preserved = {name:((generated / name).read_bytes(), (generated / name).stat().st_mode) for name in names}
                outputs = {name:name.encode() for name in names}
                if failure == "fchmod":
                    with mock.patch.object(codegen.os, "fchmod", side_effect=PermissionError("refused")):
                        with self.assertRaises(PermissionError):
                            codegen._publish_outputs(source, outputs, before)
                else:
                    with self.assertRaisesRegex(codegen.CodegenError, "changed while codegen"):
                        codegen._publish_outputs(source, outputs, before)
                self.assertEqual({name:((generated / name).read_bytes(), (generated / name).stat().st_mode) for name in names}, preserved)
                self.assertEqual(sorted(path.name for path in generated.iterdir()), sorted(names))


if __name__ == "__main__":
    unittest.main()
