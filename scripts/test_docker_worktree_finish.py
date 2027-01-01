"""Completion cannot silently bypass Docker ownership and retirement failures."""
from contextlib import nullcontext, redirect_stderr, redirect_stdout
import io
import json
import shlex
import subprocess
import sys
from pathlib import Path
from types import SimpleNamespace
import tempfile
import unittest
from unittest.mock import patch

import docker_build_control as control
import docker_worktree_finish as finish
import docker_volume_cache_maintenance as maintenance
import fullmag_storage as storage


class WorktreeFinishTests(unittest.TestCase):
    def _namespace_helper(self, root, operation, *, fault=None, preflight=False):
        image = 'sha256:' + 'd' * 64
        project = 'fullmag-worktree-sample'
        volume = finish.shared.shared_volume_names('project')[finish.shared.PACKAGE_ROLE]
        labels = finish.shared.shared_volume_labels('project', finish.shared.PACKAGE_ROLE)
        inspected = {'Name': volume, 'Labels': labels, 'Driver': 'local',
                     'Mountpoint': '/var/lib/docker/volumes/' + volume + '/_data'}
        receipt = {'state': 'succeeded', 'compose_project': project,
                   'control_volume': 'control', 'image_id': image}
        current = SimpleNamespace(identity={}, project=project, volume='control', namespace='',
                                  namespace_registry_sha256=None, read=lambda *args, **kwargs: receipt)
        checkout = root / 'docker/all-in-one'
        checkout.mkdir(parents=True)
        packaged = root / 'installed'
        packaged.mkdir()
        (checkout / 'backend_shared_store.py').write_text('VALID = True\n')
        (checkout / 'backend_group_retirement.py').write_text(
            'from backend_shared_store import VALID\n'
            'SCHEMA = "fullmag.shared-group-retirement.v2"\n'
            'class GroupPreflightBusy(Exception): pass\n'
            'class GroupPreflightRejected(Exception): pass\n'
            'def retire(root, keys, volume, archive, *, plan_sha256):\n'
            '    assert VALID and plan_sha256 == "9" * 64\n'
            '    (archive / "called").touch()\n'
            '    return {"state":"succeeded","unit_keys":keys}\n'
        )
        for path in checkout.iterdir():
            path.chmod(0o660)
            (packaged / path.name).write_bytes(path.read_bytes())
        if fault == 'mismatch':
            (packaged / 'backend_shared_store.py').write_text('raise AssertionError("imported stale helper")')
        if fault == 'missing':
            (packaged / 'backend_group_retirement.py').unlink()
        operation["receipt"] = {"inputs": {"plan_sha256": "9" * 64}}
        if fault in ('late', 'late-78', 'busy', 'candidate'):
            for directory in (packaged, checkout):
                with (directory / 'backend_group_retirement.py').open('a') as source:
                    error = 'SystemExit(78)' if fault == 'late-78' else 'PermissionError("inside retirement")'
                    if fault == "busy":
                        error = "GroupPreflightBusy()"
                    if fault == "candidate":
                        error = "GroupPreflightRejected()"
                    source.write('def retire(*args, **kwargs): raise ' + error + '\n')

        def launch(args, **kwargs):
            self.assertNotIn('--volume', args)
            self.assertFalse(any(str(checkout) in arg for arg in args))
            self.assertIn('65532:65532', args)
            self.assertIn(image, args)
            command = shlex.split(args[-1])
            self.assertIn('-I', command)
            # Run the guest entrypoint in a disposable file tree. No Docker or host mounts.
            index = command.index('-c') + 1
            command[index] = command[index].replace('/opt/fullmag', packaged.as_posix()).replace(
                '/control/cache-retirement/group-intents', (root / 'intents').as_posix())
            if preflight:
                self.assertNotIn((root / 'intents').as_posix(), command[index])
                self.assertNotIn("--mount", args)
            else:
                self.assertIn((root / 'intents').as_posix(), command[index])
            # Reproduce Windows text translation on every test runner. The helper
            # handshake is a byte protocol, including its single LF terminator.
            if preflight or fault in ('missing', 'mismatch'):
                command[index] = "import sys; sys.stdout.reconfigure(newline='\\r\\n')\n" + command[index]
            return subprocess.run([sys.executable, *command[1:]], capture_output=True, check=False)

        def helper(command, *, name):
            return ['docker', 'run', '--user', '65532:65532', '--memory', '64m',
                    '--entrypoint', '/bin/bash', image, '-c', command]

        observed = [SimpleNamespace(stdout=json.dumps([doc])) for doc in ({'Id': image}, inspected)]
        guest = SimpleNamespace(helper_args=helper, volume='control', namespace='',
                                namespace_registry_sha256='0' * 64 if fault == 'namespace' else None)
        with patch.object(finish, 'docker_capture', side_effect=observed), \
                patch.object(finish, 'BuildControl', return_value=guest) as probe, \
                patch.object(finish, 'bounded_capture', side_effect=launch):
            if preflight:
                import docker_cache_retirement as retirement
                with patch.object(retirement, "current_engine", return_value=SimpleNamespace(
                        recheck=lambda: None, to_record=lambda: {})):
                    retirement._bind_plan(operation, current)
                return operation
            result = finish._retire_groups(current, root, 'project', ['a' * 64], operation)
            probe.assert_called_once_with(current.identity, image)
            return result

    def test_preflight_validates_installed_modules_without_storage_before_binding_plan(self):
        for fault in ("missing", "mismatch", None):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as folder:
                root = Path(folder)
                plan = dict(source_root=folder, namespaces_pending=True)
                if fault:
                    with self.assertRaisesRegex(control.BuildControlError, "preflight"):
                        self._namespace_helper(root, plan, fault=fault, preflight=True)
                    self.assertNotIn("retirement_helper", plan)
                else:
                    self._namespace_helper(root, plan, preflight=True)
                    self.assertEqual(plan["retirement_helper"]["image_id"], "sha256:" + 64 * "d")
                self.assertFalse((root / "intents").exists())

    def test_namespace_uses_matching_image_modules_without_mounting_checkout(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            operation = {'daemon_pending': True}
            proof = self._namespace_helper(root, operation)
            self.assertTrue((root / 'intents/called').is_file())
            self.assertEqual(proof['unit_keys'], ['a' * 64])
            self.assertEqual(len(proof['helper_source_sha256']), 2)
            self.assertEqual(proof['helper_image_id'], 'sha256:' + 'd' * 64)
            self.assertFalse(operation['daemon_pending'])

    def test_namespace_preflight_refuses_stale_image_before_intent_but_retains_late_failure(self):
        for fault in ('missing', 'mismatch', 'namespace', 'late', 'late-78'):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as folder:
                root = Path(folder)
                operation = {'daemon_pending': True}
                with self.assertRaises(control.BuildControlError) as raised:
                    self._namespace_helper(root, operation, fault=fault)
                late = fault in ('late', 'late-78')
                self.assertEqual(isinstance(raised.exception, control.ControlOutcomeUnknown), late)
                self.assertEqual(operation['daemon_pending'], late)
                self.assertEqual((root / 'intents').exists(), late)

    def test_candidate_refusal_ends_the_helper_without_unknown_outcome(self):
        with tempfile.TemporaryDirectory() as folder:
            operation = {"daemon_pending": True}
            with self.assertRaisesRegex(control.BuildControlError, "preflight rejected"):
                self._namespace_helper(Path(folder), operation, fault="candidate")
            self.assertFalse(operation["daemon_pending"])
            result = operation["receipt"]["group_preflight"]
            self.assertEqual(result["reason"], "inventory-rejected")
            self.assertEqual(result["plan_sha256"], "9" * 64)
            self.assertEqual(list((Path(folder) / "intents").iterdir()), [])

    def test_guest_lock_refusal_is_a_structured_confirmed_preflight_result(self):
        with tempfile.TemporaryDirectory() as folder:
            operation = {"daemon_pending": True}
            with self.assertRaisesRegex(control.BuildControlError, "busy"):
                self._namespace_helper(Path(folder), operation, fault="busy")
            self.assertFalse(operation["daemon_pending"])
            result = operation["receipt"]["group_preflight"]
            self.assertEqual(result["reason"], "store-busy")
            self.assertEqual(result["plan_sha256"], "9" * 64)
            self.assertEqual(len(result["helper_source_sha256"]), 2)
            self.assertEqual(list((Path(folder) / "intents").iterdir()), [])

    def registry(self, root):
        index = root / 'index'
        index.mkdir()
        record = {'task_id': 'task', 'owner': 'owner', 'state': 'active'}
        (index / 'worktree.json').write_text(json.dumps(record))
        return {'storage_root': str(root), 'worktree_id': 'worktree', 'repo_root': str(root)}

    def test_foreign_owner_cannot_trigger_retirement(self):
        with tempfile.TemporaryDirectory() as tmp:
            layout = self.registry(Path(tmp))
            with patch.object(storage, 'initialize'), patch.object(storage, 'build_lock', return_value=nullcontext()), \
                    patch.object(storage, 'validate_path', side_effect=lambda path, *args: path), \
                    patch.object(finish, 'finish') as cleanup:
                with self.assertRaises(storage.StorageError):
                    storage.register(layout, 'task', 'foreign', 'finished', 'completed')
            cleanup.assert_not_called()

    def test_failed_retirement_preserves_active_registry(self):
        with tempfile.TemporaryDirectory() as tmp:
            layout = self.registry(Path(tmp))
            record = Path(tmp) / 'index/worktree.json'
            before = record.read_bytes()
            with patch.object(storage, 'initialize'), patch.object(storage, 'build_lock', return_value=nullcontext()), \
                    patch.object(storage, 'validate_path', side_effect=lambda path, *args: path), \
                    patch.object(finish, 'finish', side_effect=control.BuildControlError('active consumer')):
                with self.assertRaisesRegex(storage.StorageError, 'active consumer'):
                    storage.register(layout, 'task', 'owner', 'finished', 'completed')
            self.assertEqual(record.read_bytes(), before)

    def test_completion_saves_retirement_receipt_only_after_success(self):
        with tempfile.TemporaryDirectory() as tmp:
            layout = self.registry(Path(tmp))
            proof = {'state': 'succeeded', 'receipt': 'docker-volume://control/cache-retirement/result.json'}
            with patch.object(storage, 'initialize'), patch.object(storage, 'build_lock', return_value=nullcontext()), \
                    patch.object(storage, 'validate_path', side_effect=lambda path, *args: path), \
                    patch.object(storage, 'git', return_value='commit'), patch.object(finish, 'finish', return_value=proof):
                result = storage.register(layout, 'task', 'owner', 'finished', 'completed')
            self.assertEqual(result['state'], 'completed')
            self.assertEqual(result['docker_cache_retirement'], proof)

    def test_completion_never_retires_main_checkout(self):
        with patch.object(finish, 'compose_project_identity', return_value={'checkout_kind':'main-checkout'}), \
                patch.object(finish, 'BuildControl') as create:
            with self.assertRaisesRegex(control.BuildControlError, 'main checkout'):
                finish.finish({}, 'task', 'owner')
            create.assert_not_called()

    def test_explicit_diagnostic_helper_keeps_original_receipt_and_source_pins(self):
        image = 'sha256:' + 'b' * 64
        old = 'sha256:' + 'a' * 64
        receipt = dict(state='succeeded', image_id=old, compose_project='group', control_volume='control')
        instance = SimpleNamespace(project='group', volume='control', image=image,
                                   read=lambda *a, **k: receipt)
        selected = Path(__file__).resolve().parents[1]
        previous = finish.retirement_helper_binding(instance, selected)
        self.assertEqual(previous['image_id'], old)
        with patch.dict('os.environ', {'FULLMAG_CLOSE_DIAGNOSTIC_TERMINAL_SHA256': 'c' * 64}):
            instance.diagnostic_helper_image = image
            updated = finish.retirement_helper_binding(instance, selected)
            self.assertEqual(updated, dict(previous, image_id=image, original_image_id=old))
            with patch.dict(receipt, state='failed-confirmed'):
                with self.assertRaises(control.BuildControlError):
                    finish.retirement_helper_binding(instance, selected)
            instance.diagnostic_helper_image = 'latest'
            with self.assertRaises(control.BuildControlError):
                finish.retirement_helper_binding(instance, selected)

    def test_explicit_local_helper_retires_source_only_without_compose(self):
        image = 'sha256:' + 'a' * 64
        identity = {'checkout_kind': 'worktree', 'source_root': '/legacy-source'}
        instance = SimpleNamespace(prepare=lambda **kwargs: None, image=image,
                                   project='fullmag-worktree-legacy', volume='control',
                                   subpath=lambda path: path)
        with patch.object(finish, 'compose_project_identity', return_value=identity), \
                patch.object(finish, 'toolchain_configuration', side_effect=AssertionError('legacy has no Compose')), \
                patch.object(finish, '_exact_local_image_id', return_value=True, create=True), \
                patch.object(finish, '_prune_worktree_images', return_value=[]), \
                patch.object(finish, 'BuildControl', return_value=instance) as create, \
                patch('docker_backend_volume_cache._safe_project_id', return_value='project'), \
                patch('docker_cache_retirement.retire', return_value={
                    'state': 'succeeded', 'control_preservation': {
                        'state': 'control_preserved', 'reason': 'control-and-ledger-require-independent-archive',
                        'pin': {'control_volume': 'control'}, 'allocated_bytes': 456}}) as retire:
            result = finish.finish({}, 'task', 'owner', helper_image=image)
        create.assert_called_once_with(identity, image)
        self.assertEqual(retire.call_args.args[:4], (instance, {}, 'task', 'owner'))
        self.assertEqual(result['state'], 'succeeded')
        self.assertEqual(result['control_helper_image'], image)
        self.assertTrue(result['control_preserved'])
        self.assertFalse(result['retired_control_volume_removed'])
        self.assertEqual(result['control_preservation']['allocated_bytes'], 456)

    def test_preplan_resume_reaches_reconciliation_on_the_existing_control_only(self):
        from unittest.mock import Mock
        import docker_cache_retirement as retirement

        identity = {"checkout_kind": "worktree", "source_root": "/existing"}
        instance = Mock(project="fullmag-worktree-task", volume="control")
        instance.read.return_value = None
        resume = "1" * 32 + "@" + "2" * 64
        with patch.object(finish, "compose_project_identity", return_value=identity), \
                patch.object(finish, "control_helper_image", return_value="image"), \
                patch.object(finish, "BuildControl", return_value=instance), \
                patch.object(finish, "current_engine", return_value=Mock()), \
                patch("bootstrap_docker_toolchain.control_volume_name", return_value="control"), \
                patch.object(finish, "docker_capture", return_value=SimpleNamespace(stdout=b"control\n")), \
                patch("docker_backend_volume_cache._safe_project_id", return_value="project"), \
                patch.object(retirement, "retire", side_effect=retirement.CacheRetirementError("proof needed")) as check:
            with self.assertRaisesRegex(retirement.CacheRetirementError, "proof needed"):
                finish.finish({}, "task", "owner", resume=resume)
        instance.prepare.assert_called_once_with(minimum_free_bytes=control.MIN_FREE_CONTROL_BYTES, existing_only=True)
        self.assertEqual(check.call_args.kwargs["resume"], resume)

    def test_recovery_never_creates_or_initializes_a_control_volume(self):
        test = SimpleNamespace(volume="control", shared_labels={},
                               space=lambda: {"available_bytes": control.MIN_FREE_CONTROL_BYTES})
        for present in (False, True):
            with self.subTest(present=present), patch.object(control, "docker_capture") as capture, \
                    patch.object(control, "bounded_capture", side_effect=AssertionError("unexpected chmod")):
                capture.return_value = SimpleNamespace(returncode=0 if present else 1,
                    stdout=json.dumps([{"Name": "control", "Driver": "local"}]).encode())
                with nullcontext() if present else self.assertRaises(control.BuildControlError):
                    control.BuildControl.prepare(test, minimum_free_bytes=control.MIN_FREE_CONTROL_BYTES,
                                                 existing_only=True)
                capture.assert_called_once_with("volume", "inspect", "control", allow_failure=True)

    def test_explicit_helper_must_be_installed_immutable_image_before_prepare(self):
        for image, installed in [('latest', True), ('sha256:' + 'a' * 64, False)]:
            with self.subTest(image=image, installed=installed), \
                    patch.object(finish, 'compose_project_identity', return_value={'checkout_kind': 'worktree', 'source_root': '/legacy'}), \
                    patch.object(finish, '_exact_local_image_id', return_value=installed, create=True), \
                    patch.object(finish, 'toolchain_configuration') as configure, \
                    patch.object(finish, 'BuildControl') as create:
                with self.assertRaises(control.BuildControlError):
                    finish.finish({}, 'task', 'owner', helper_image=image)
                configure.assert_not_called()
                create.assert_not_called()

    def test_completed_registry_forwards_helper_image_after_owner_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            layout = self.registry(Path(tmp))
            image = 'sha256:' + 'a' * 64
            with patch.object(storage, 'initialize'), patch.object(storage, 'build_lock', return_value=nullcontext()), \
                    patch.object(storage, 'validate_path', side_effect=lambda path, *args: path), \
                    patch.object(storage, 'git', return_value='commit'), \
                    patch.object(finish, 'finish', return_value={'state': 'succeeded'}) as cleanup:
                storage.register(layout, 'task', 'owner', 'finished', 'completed', retirement_helper_image=image)
            self.assertEqual(cleanup.call_args.kwargs['helper_image'], image)

    def test_helper_image_cannot_be_passed_for_noncompletion_state(self):
        with patch.object(storage, 'initialize') as initialize:
            with self.assertRaises(storage.StorageError):
                storage.register({}, 'task', 'owner', 'reason', 'blocked', retirement_helper_image='sha256:'+'a'*64)
        initialize.assert_not_called()

    def test_cli_passes_explicit_helper_only_for_completion(self):
        image = 'sha256:' + 'a' * 64
        arguments = ['finish', '--task-id', 'task', '--owner', 'owner', '--purpose', 'finished',
                     '--state', 'completed', '--retirement-helper-image', image]
        with patch.object(storage, 'resolve_layout', return_value={}), \
                patch.object(storage, 'register', return_value={'state': 'completed'}) as register, \
                redirect_stdout(io.StringIO()):
            self.assertEqual(storage.main(arguments), 0)
        self.assertEqual(register.call_args.kwargs['retirement_helper_image'], image)
        for action, state in [('register', 'completed'), ('resolve', 'completed'), ('finish', 'blocked')]:
            with self.subTest(action=action, state=state), \
                    patch.object(storage, 'resolve_layout') as resolve, redirect_stderr(io.StringIO()):
                self.assertEqual(storage.main([action, '--state', state, '--retirement-helper-image', image]), 2)
                resolve.assert_not_called()

    def test_no_docker_state_fast_path_skips_control_volume_when_empty(self):
        identity = {
            'checkout_kind': 'worktree',
            'project_name': 'fullmag-worktree-frontend-only',
            'worktree_id': 'frontend-only',
            'source_root': '/worktrees/frontend-only',
        }
        empty = SimpleNamespace(stdout=b'')
        with patch.object(finish, 'compose_project_identity', return_value=identity), \
                patch.object(finish, 'docker_capture', return_value=empty), \
                patch.object(finish, 'toolchain_configuration', side_effect=AssertionError('should not read toolchain')), \
                patch.object(finish, 'BuildControl', side_effect=AssertionError('should not create control volume')):
            result = finish.finish({'worktree_id': 'frontend-only'}, 'task', 'owner')
        self.assertEqual(result['state'], 'succeeded')
        self.assertEqual(result['mode'], 'no-docker-state')
        self.assertFalse(result['control_preserved'])
        self.assertFalse(result['retired_control_volume_removed'])
        self.assertEqual(result["control_preservation"]["state"], "absent")
        self.assertEqual(result["control_preservation"]["allocated_bytes"], 0)
        self.assertEqual(result['compose_project'], 'fullmag-worktree-frontend-only')
        self.assertIsNone(result['receipt'])

    def test_close_empty_group_also_reports_empty_detachment(self):
        identity = {"checkout_kind": "worktree", "project_name": "fullmag-worktree-new",
                    "worktree_id": "new", "source_root": "/worktrees/new"}
        with patch.object(finish, "compose_project_identity", return_value=identity), \
                patch.object(finish, "docker_capture", return_value=SimpleNamespace(stdout=b"")), \
                patch.object(finish, "BuildControl") as create:
            result = finish.finish({}, "task", "owner", close_stopped=True)
        create.assert_not_called()
        self.assertEqual(result["container_cleanup"], {
            "compose_project": identity["project_name"], "removed_container_ids": [],
            "removed_containers": [], "stopped_containers": [],
        })

    def test_no_docker_state_recognizes_non_compose_helper_labels(self):
        identity = {"checkout_kind": "worktree", "project_name": "fullmag-worktree-new",
                    "worktree_id": "new", "source_root": "/worktrees/new"}
        for label in ("org.fullmag.compose.project=fullmag-worktree-new", "org.fullmag.source.worktree-id=new"):
            def probe(*args):
                found = args[:2] == ("ps", "-a") and "label=" + label in args
                return SimpleNamespace(stdout=b"retained-helper\n" if found else b"")

            with self.subTest(label=label), patch.object(finish, "docker_capture", side_effect=probe):
                self.assertFalse(finish._has_no_docker_state(identity, {}, strict=True))

    def test_no_docker_state_requires_independent_namespace_proof_before_prepare(self):
        identity = {"checkout_kind": "worktree", "project_name": "fullmag-worktree-new",
                    "worktree_id": "new", "source_root": "/worktrees/new"}
        def probe(*args):
            volumes = args[:2] == ("volume", "ls") and "--filter" not in args
            return SimpleNamespace(stdout=b"fullmag-shared-packages-v1-abc\n" if volumes else b"")
        with patch.object(finish, "compose_project_identity", return_value=identity), \
                patch.object(finish, "docker_capture", side_effect=probe), \
                patch.object(finish, "BuildControl") as create:
            with self.assertRaisesRegex(control.BuildControlError, "namespace"):
                finish.finish({}, "task", "owner")
        create.assert_not_called()

    def test_no_docker_state_fails_closed_when_control_volume_or_probe_error_exists(self):
        identity = {
            'checkout_kind': 'worktree',
            'project_name': 'fullmag-worktree-has-vol',
            'worktree_id': 'has-vol',
            'source_root': '/worktrees/has-vol',
        }
        with patch.object(finish, 'docker_capture', side_effect=control.BuildControlError('daemon down')):
            self.assertFalse(finish._has_no_docker_state(identity, {'worktree_id': 'has-vol'}))

        def has_vol_capture(*args, **kwargs):
            if args[:2] == ('volume', 'ls') and '--filter' not in args:
                return SimpleNamespace(stdout=b'fullmag-shared-cargo-v1-abc\nfullmag-build-control-fullmag-worktree-has-vol-123\n')
            return SimpleNamespace(stdout=b'')

        with patch.object(finish, 'docker_capture', side_effect=has_vol_capture):
            self.assertFalse(finish._has_no_docker_state(identity, {'worktree_id': 'has-vol'}))

    def test_prune_worktree_images_refuses_prefix_lookalikes_and_unqualified_tags(self):
        image = "a" * 64
        listing = ("fullmag/fullmag-worktree-demo-base:sha-111\n"
                   "fullmag/fullmag-worktree-demo-dev:latest\n"
                   "fullmag/fullmag-worktree-demo-other-base:sha-" + image + "\n"
                   "fullmag/development-dev:inputs-333\n")
        with patch.object(finish, "docker_capture", return_value=SimpleNamespace(stdout=listing)) as capture:
            self.assertEqual(finish._private_image_references("fullmag-worktree-demo"), [])
        self.assertEqual(capture.call_count, 1)
        self.assertEqual(capture.call_args.args[:2], ("image", "ls"))

    def test_cli_cleanup_ephemera_flag_validation(self):
        arguments = ['finish', '--task-id', 'task', '--owner', 'owner', '--purpose', 'finished',
                     '--state', 'completed', '--cleanup-ephemera']
        with patch.object(storage, 'resolve_layout', return_value={}), \
                patch.object(storage, 'register', return_value={'state': 'completed'}) as register, \
                redirect_stdout(io.StringIO()):
            self.assertEqual(storage.main(arguments), 0)
        self.assertTrue(register.call_args.kwargs['cleanup_ephemera'])
        for bad in (
            ['finish', '--task-id', 't', '--owner', 'o', '--purpose', 'p', '--state', 'blocked', '--cleanup-ephemera'],
            ['register', '--task-id', 't', '--owner', 'o', '--purpose', 'p', '--cleanup-ephemera'],
            ['inventory', '--dry-run'],
        ):
            with self.subTest(bad=bad), patch.object(storage, 'resolve_layout') as resolve, redirect_stderr(io.StringIO()):
                self.assertEqual(storage.main(bad), 2)
                resolve.assert_not_called()

    @patch.object(maintenance, "uuid4", return_value=SimpleNamespace(hex="a"*32))
    def test_guest_partial_results_and_busy_exit_are_never_success(self, nonce):
        for code, partial in ((0, True), (75, False), (75, True)):
            proof = {"schema": "fullmag.package-maintenance.v1", "state": "succeeded",
                     "shared_cache": {"state": "deferred-busy"}}
            process = SimpleNamespace(stdout=io.BytesIO((json.dumps(proof).encode() if partial else b"busy") +
                                                 ("\nFULLMAG_QA_EXIT=" + "a"*32 + f":{code}\n").encode()),
                                      wait=lambda:code)
            operation = {"receipt": {}, "logger": SimpleNamespace(stdin=io.BytesIO())}
            with patch.object(maintenance, "docker_argv", return_value=["docker", "exec"]), \
                    patch.object(maintenance.subprocess, "Popen", return_value=process):
                result = maintenance.run_guest_maintenance(operation, "a"*64)
            self.assertEqual(result["state"], "deferred-busy")
            self.assertEqual(operation["receipt"]["exit_code"], 75)
            self.assertFalse(operation["daemon_pending"])

    @patch.object(maintenance, "uuid4", return_value=SimpleNamespace(hex="a"*32))
    def test_guest_maintenance_propagates_success_and_failure(self, nonce):
        proof = {'schema':'fullmag.package-maintenance.v1', 'state':'succeeded', 'retained':['current','direct-rollback']}
        for code in (0, 1):
            with self.subTest(code=code):
                process = SimpleNamespace(stdout=io.BytesIO(json.dumps(proof).encode() +
                                                     ("\nFULLMAG_QA_EXIT=" + "a"*32 + f":{code}\n").encode()), wait=lambda:code)
                operation = {'receipt':{}, 'logger':SimpleNamespace(stdin=io.BytesIO()), 'daemon_pending':False}
                with patch('docker_dev_host.container_settings', return_value={"FULLMAG_CONTAINER_ENGINE": "docker"}), \
                        patch.object(maintenance.subprocess, 'Popen', return_value=process):
                    if code:
                        with self.assertRaises(control.BuildControlError):
                            maintenance.run_guest_maintenance(operation, 'a'*64)
                    else:
                        self.assertEqual(maintenance.run_guest_maintenance(operation, 'a'*64), proof)
                self.assertFalse(operation['daemon_pending'])


if __name__ == '__main__':
    unittest.main()
