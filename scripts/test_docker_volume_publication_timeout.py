"""Initial backend observation expired before Linux host admission."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from docker_build_control import BuildControlError, canonical
import docker_volume_publication_timeout as timeout
import docker_volume_network_failure_reconcile as journal
from docker_volume_reconcile import digest


class PublicationTimeoutTests(unittest.TestCase):
    def setUp(self):
        self.attempt = '9' * 32
        self.control = SimpleNamespace(project='project', volume='private')
        self.identity = dict(source_root='/repo', project_id='p', worktree_id='w', checkout_kind='worktree')
        self.receipt = {
            'schema': 'fullmag.docker-build-operation.v1', 'phase': 'development',
            'state': 'outcome-unknown-resources-retained', 'error': timeout.ERROR,
            'attempt': self.attempt, 'compose_project': 'project', 'control_volume': 'private',
            'helper_container': 'fullmag-control-' + self.attempt,
            'private_group_storage': 'group-volume-v1', 'ui_mode': 'gui',
            'backend_container': 'a' * 64, 'frontend_container': 'b' * 64,
            'backend_started_at': 'boot', 'frontend_started_at': 'frontend',
            'inputs': dict(source_root='/repo', source_project_id='p', source_worktree_id='w',
                           source_checkout_kind='worktree', image_id='image'),
        }
        self.document = {'name': 'project', 'services': {
            'frontend': {}, 'backend': {'image': 'image', 'environment': {
                'FULLMAG_SESSION_STORAGE_PROFILE': 'linux-native-v1'}}}}
        self.exit = dict(Status='exited', Running=False, Pid=0, ExitCode=2, OOMKilled=False,
                         Paused=False, Restarting=False, Error='', StartedAt='boot', FinishedAt='end')

    def validate(self, **diff):
        timeout.validate_receipt({**self.receipt, **diff}, self.document, self.control,
                                 self.identity, self.attempt)

    def test_only_initial_publication_timeout_before_admission_is_eligible(self):
        self.validate()
        for key, value in (
            ('state', 'succeeded'), ('phase', 'resume'), ('control_volume', 'another'),
            ('error', 'Docker went away'), ('worker_cgroup', {'state': 'ready'}),
            ('inputs', {**self.receipt['inputs'], 'source_root': '/foreign'}),
            ('backend_container', 'short'), ('frontend_container', 'a' * 64),
            ('backend_started_at', None), ('frontend_started_at', None),
        ):
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                self.validate(**{key: value})
        self.document['services']['backend']['environment']['FULLMAG_STARTUP_ENABLED'] = '1'
        with self.assertRaises(BuildControlError):
            self.validate()

    def test_recreated_controller_requires_the_launcher_image_and_matching_generation(self):
        from unittest.mock import Mock
        token = "b" * 32
        image = {"attempt": self.attempt, "phase": "image-dev", "state": "succeeded",
                 "compose_project": "project", "control_volume": "private", "image_id": "sha256:" + "3" * 64}
        generation = {"generation": token}
        for bad in ({"image_id": "latest"}, {"compose_project": "other"}, {"phase": "development"},
                    {"state": "failed-confirmed"}, {"attempt": "invalid"}):
            self.control.read = Mock(side_effect=[generation, {**image, **bad}, image])
            with patch("docker_volume_fresh_runtime.pinned_group_archive"), self.assertRaises(BuildControlError):
                timeout.select_recreated_helper(self.control, token)
            self.assertFalse(hasattr(self.control, "image"))
        self.control.read = Mock(return_value={"generation": self.attempt})
        with self.assertRaises(BuildControlError):
            timeout.select_recreated_helper(self.control, token)
        self.control.read = Mock(side_effect=[generation, image, image])
        with patch("docker_volume_fresh_runtime.pinned_group_archive") as archive:
            timeout.select_recreated_helper(self.control, token)
            archive.assert_called_once_with(self.control, generation)
        self.assertEqual(self.control.image, image["image_id"])

    def test_write_timeout_requires_the_recreated_path_and_two_started_services(self):
        self.receipt.update(error="Docker observation exceeded its time/output budget during write_bytes "
                                  "(timeout=90s); daemon resources retained",
                            compose_preflight="PASS", ledger_profile="group-ledger-v1")
        with self.assertRaises(BuildControlError):
            self.validate()
        def verify(**changes):
            timeout.validate_receipt({**self.receipt, **changes}, self.document, self.control,
                                     self.identity, self.attempt, recreated=True)
        verify()
        for change in (dict(backend_started_at=timeout.NEVER_STARTED), dict(compose_preflight=None),
                       dict(error=timeout.ERROR), dict(config_sha256="b" * 64), dict(ledger_profile="global")):
            with self.assertRaises(BuildControlError):
                verify(**change)

    def test_recreated_write_timeout_pins_archive_and_all_predecessors(self):
        from test_docker_volume_recreated_network_history import fixture, raw
        from docker_volume_fresh_runtime import _archive_mapping
        data = fixture()
        ctl, rec, old = data["control"], data["recreation"], data["old"]
        token = rec["attempt"]
        records = data["records"]
        old["config_sha256"] = rec["inputs"]["config_sha256"]
        prefix = "recreate-services/attempts/" + token + "/runtime-control-archive-"
        intent = json.loads(records[prefix + "intent.json"])
        intent["mapping"] = _archive_mapping(token, private_ledger=True)
        records[prefix + "intent.json"] = raw(intent)
        archive = rec["runtime_control_archive"]
        archive.update(mapping=intent["mapping"], intent_sha256=digest(raw(intent)))
        records[prefix + "terminal.json"] = raw(archive)
        for row in (old, rec):
            base = row["phase"] + "/"
            for name in ("current", "verified"):
                records[base + name + ".json"] = raw(row)
            for name in ("receipt", "terminal"):
                records[base + "attempts/" + row["attempt"] + "/" + name + ".json"] = raw(row)
        failed = dict(data["original"], backend_container="3"*64, frontend_container="4"*64)
        inventory = "".join(key + "\td\n" for key in (old["attempt"], failed["attempt"])).encode()

        def verify(pin=digest(raw(rec)), entries=inventory, **changes):
            return timeout.recreated_history(ctl, ctl.identity, {**failed, **changes},
                                             records.__getitem__, entries, token, pin)
        proof = verify()
        self.assertIn(prefix + "terminal.json", proof["retained_records"])
        for changes in (dict(pin="0"*64), dict(entries=inventory + b"bad\td\n"),
                        dict(state_root=old["state_root"]), dict(started_at=1),
                        dict(backend_container=old["backend_container"])):
            with self.assertRaises(BuildControlError):
                verify(**changes)
        for key in ("development/verified.json", prefix + "terminal.json", prefix + "intent.json"):
            with patch.dict(records, {key: raw({"changed": True})}), self.assertRaises(BuildControlError):
                verify()

    def test_headless_requires_a_pinned_frontend_that_never_started(self):
        zero = '0001-01-01T00:00:00Z'
        self.validate(ui_mode='headless', frontend_started_at=zero)
        for mode, start in (('headless', 'boot'), ('other', zero), ('gui', zero)):
            with self.subTest(mode=mode, start=start), self.assertRaises(BuildControlError):
                self.validate(ui_mode=mode, frontend_started_at=start)
        state = dict(self.exit, Status='created', ExitCode=0, StartedAt=zero, FinishedAt=zero, Dead=False)
        frontend = dict(State=state, RestartCount=0)
        timeout.validate_frontend(frontend, 'headless')
        for key, value in (
            ('Status', 'exited'), ('Running', True), ('StartedAt', 'later'), ('Pid', 99),
            ('ExitCode', 2), ('OOMKilled', True), ('Paused', True), ('Dead', True),
            ('Restarting', True), ('Error', 'error'), ('FinishedAt', 'end'),
        ):
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                timeout.validate_frontend(dict(frontend, State={**state, key: value}), 'headless')
        with self.assertRaises(BuildControlError):
            timeout.validate_frontend(dict(frontend, RestartCount=1), 'headless')

    def test_initial_nvml_failure_requires_two_unstarted_services_and_matching_error(self):
        zero = timeout.NEVER_STARTED
        message = ("failed to create task for container: failed to create shim task: OCI runtime create failed: "
                   "runc create failed: unable to start container process: error during container init: "
                   "error running prestart hook #0: exit status 1, stdout: , stderr: Auto-detected mode as 'legacy'\n"
                   "nvidia-container-cli: initialization error: nvml error: driver not loaded")
        state = dict(self.exit, Status='created', ExitCode=128, StartedAt=zero, FinishedAt=zero,
                     Dead=False, Error=message)
        inputs = dict(self.receipt['inputs'], gpu_access_requested='required', device_access='gpu')
        receipt = dict(self.receipt, ui_mode='headless', backend_started_at=zero, frontend_started_at=zero,
                       inputs=inputs, ledger_profile='group-ledger-v1',
                       error=f'Container project-backend-1 Starting \n Container project-backend-1 '
                             f'Error response from daemon: {message} \nError response from daemon: {message}')
        def validate(**change):
            timeout.validate_receipt({**receipt, **change}, self.document, self.control,
                                     self.identity, self.attempt, nvml_prestart=True)
        validate()
        with self.assertRaises(BuildControlError):
            self.validate(**receipt)
        for change in (dict(backend_started_at='boot'), dict(frontend_started_at='boot'),
                       dict(ui_mode='gui'), dict(error='driver not loaded'), dict(error=timeout.ERROR),
                       dict(error=receipt['error'].replace('project-backend-1', 'other-backend-1')),
                       dict(inputs=dict(inputs, device_access='cpu')), dict(backend_build_receipt={})):
            with self.subTest(change=change), self.assertRaises(BuildControlError):
                validate(**change)
        timeout.validate_nvml_prestart(dict(State=state, RestartCount=0))
        for key, value in (('Status', 'running'), ('Pid', 42), ('Running', True), ('Paused', True),
                           ('StartedAt', 'boot'), ('FinishedAt', 'end'), ('ExitCode', 0), ('Dead', True),
                           ('Restarting', True), ('OOMKilled', True), ('Error', message + ' other')):
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                timeout.validate_nvml_prestart(dict(State={**state, key: value}, RestartCount=0))
        with self.assertRaises(BuildControlError):
            timeout.validate_nvml_prestart(dict(State=state, RestartCount=1))

    def test_nvml_recovery_requires_live_wsl_alias_identity(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            alias = base / "Ubuntu" / ("a" * 64)
            alias.parent.mkdir()
            source = base / "file"
            source.touch()
            daemon = "/run/desktop/mnt/host/wsl/docker-desktop-bind-mounts/Ubuntu/" + alias.name
            service = {"volumes": [{"source": str(source), "type": "bind", "target": "/source"}]}
            record = {"Mounts": [{"Source": daemon, "Type": "bind", "Destination": "/source"}]}
            for mode in ("missing", "foreign", "symlink"):
                if mode == "foreign":
                    alias.touch()
                if mode == "symlink":
                    alias.unlink()
                    alias.symlink_to(source)
                with self.subTest(mode=mode), self.assertRaises(BuildControlError):
                    timeout.prestart_aliases(service, record, alias_root=base)
            alias.unlink()
            os.link(source, alias)
            self.assertEqual(timeout.prestart_aliases(service, record, alias_root=base), {"/source": daemon})
            self.assertNotIn("x-fullmag-daemon-binds", service)

    def test_gui_health_and_headless_creation_are_not_interchangeable(self):
        healthy = {'State': {'Running': True, 'Health': {'Status': 'healthy'}}}
        timeout.validate_frontend(healthy, 'gui')
        with self.assertRaises(BuildControlError):
            timeout.validate_frontend(healthy, 'headless')
        with self.assertRaises(BuildControlError):
            timeout.validate_frontend({'State': {'Running': False}}, 'gui')

    def test_never_reconcile_a_build_in_flight_or_a_different_incarnation(self):
        timeout.validate_exit(self.exit, 'boot')
        for key, value in (
            ('Status', 'running'), ('Running', True), ('StartedAt', 'later'), ('Pid', 99),
            ('ExitCode', 0), ('ExitCode', 137), ('OOMKilled', True), ('Paused', True),
            ('Restarting', True), ('Error', 'error'), ('FinishedAt', None),
        ):
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                timeout.validate_exit({**self.exit, key: value}, 'boot')

    def test_cannot_substitute_or_release_an_absent_helper(self):
        for opts in ({'recover_absent_helper': True}, {'retained_records': {}},
                     {'recovery': {'recovery_id': 'b' * 32}}):
            with self.subTest(opts=opts), self.assertRaises(BuildControlError):
                journal._cas_script(SimpleNamespace(path=lambda p: '/control/' + p),
                                    self.attempt, *(['a' * 64] * 5), schema=timeout.SCHEMA,
                                    prepared_documents={}, **opts)

    @unittest.skipUnless(os.name == 'posix', 'Linux BuildControl helper')
    def test_linux_failure_only_transaction_requires_the_original_lease(self):
        for recreated in (False, True):
            with self.subTest(recreated=recreated):
                self._verify_failure_transaction(recreated)

    def _verify_failure_transaction(self, recreated):
        import fcntl

        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            root = base / 'development' / 'attempts' / self.attempt
            root.mkdir(parents=True)
            control = SimpleNamespace(path=lambda path: str(base / path))
            marker = (self.attempt + '\n').encode()
            (base / 'active').write_bytes(marker)
            (root / 'receipt.json').write_bytes(b'original')
            (root / 'compose.json').write_bytes(b'compose')
            result = b'{"state":"failed-confirmed"}\n'
            schema = journal.RECREATED_WRITE_SCHEMA if recreated else timeout.SCHEMA
            retained = None
            if recreated:
                retained = {name: digest(b'prior') for name in ('development/current.json', 'development/verified.json')}
                for name in retained:
                    (base / name).write_bytes(b'prior')
            docs = {
                str(root / 'unknown-receipt.json'): b'original',
                str(base / journal._publication_paths(self.attempt, schema=schema)['proof']): b'proof',
                str(root / 'reconciliation/result.json'): result,
                str(root / 'reconciliation/prepared.json'): b'prepared',
            }
            script = journal._cas_script(
                control, self.attempt, digest(b'original'), digest(b'compose'),
                digest(b'proof'), digest(result), digest(b'prepared'),
                schema=schema, prepared_documents=docs, retained_records=retained,
            )

            def publish():
                return subprocess.run(['bash', '-euo', 'pipefail', '-c', script],
                                      input=journal._prepared_input(docs), capture_output=True, timeout=30)

            with (base / 'operation.lock').open('xb') as owner:
                self.assertNotEqual(publish().returncode, 0)
                self.assertFalse((root / 'unknown-receipt.json').exists())
                fcntl.flock(owner, fcntl.LOCK_EX)
                if recreated:
                    pin = base / 'development/verified.json'
                    pin.write_bytes(b'changed')
                    self.assertNotEqual(publish().returncode, 0)
                    self.assertFalse((root / 'unknown-receipt.json').exists())
                    pin.write_bytes(b'prior')
                locked = publish()
                self.assertEqual(locked.returncode, 0, locked.stderr)
                self.assertEqual((base / 'active').read_bytes(), marker)
                self.assertEqual((root / 'unknown-receipt.json').read_bytes(), b'original')
                self.assertEqual((root / 'terminal.json').read_bytes(), result)
                if recreated:
                    for name in retained:
                        self.assertEqual((base / name).read_bytes(), b'prior')
                else:
                    self.assertEqual((base / 'development/current.json').read_bytes(), result)
                    self.assertFalse((base / 'development/verified.json').exists())
                self.assertNotEqual(publish().returncode, 0)

    def test_refuse_noncanonical_checkout_or_missing_engine_before_docker_observation(self):
        args = SimpleNamespace(source_root='/repo', attempt=self.attempt, receipt_sha256='1' * 64,
                               compose_sha256='2' * 64, engine_id='engine', apply=False)
        with patch.object(journal, '_identity_and_control') as resolve, \
                patch.object(timeout, 'observe') as observe:
            for checkout, engine in (('/foreign', 'engine'), ('/repo', ''), ('/repo', 'a' * 257)):
                resolve.return_value = (checkout, self.identity, self.control)
                args.engine_id = engine
                with self.subTest(checkout=checkout, engine=engine), self.assertRaises(BuildControlError):
                    timeout.reconcile(args)
                observe.assert_not_called()

    def test_interrupted_namespace_reads_are_exact_preview_inputs_only(self):
        readers = ['1' * 64, '2' * 64]
        args = SimpleNamespace(source_root='/repo', engine_id='engine', apply=False,
                               pending_namespace_read=readers)
        with patch.object(journal, '_identity_and_control') as resolve, \
                patch.object(timeout, 'docker_capture', return_value=SimpleNamespace(stdout=b'engine\n')):
            resolve.return_value = ('/repo', self.identity, self.control)
            for pending, apply, engine in ((readers, True, 'engine'), (readers * 2, False, 'engine'),
                                           (['short'], False, 'engine'), (readers, False, 'other')):
                args.pending_namespace_read, args.apply, args.engine_id = pending, apply, engine
                with self.subTest(pending=pending, apply=apply, engine=engine), self.assertRaises(BuildControlError):
                    timeout.resolve_controller(args)
                resolve.assert_not_called()
            args.engine_id = 'engine'
            self.assertEqual(timeout.resolve_controller(args), (self.identity, self.control))
            self.assertEqual([call.kwargs['pending_reader'] for call in resolve.call_args_list], readers)

    def test_preview_pins_failure_only_and_apply_rejects_drift(self):
        original = canonical(self.receipt)
        args = SimpleNamespace(
            source_root='/repo', attempt=self.attempt, receipt_sha256=digest(original),
            compose_sha256='5' * 64, engine_id='engine', expected_plan_sha256=None, apply=False)
        plan = dict(schema=timeout.SCHEMA, backend_log_sha256='4' * 64, service_fingerprints={'backend': 'pinned'},
                    config_sha256='3' * 64, package_commit='5' * 40)
        with patch.object(journal, '_identity_and_control', return_value=('/repo', self.identity, self.control)), \
                patch.object(timeout, 'observe', return_value=(original, plan)) as observe, \
                patch.object(journal, 'publish_failure', return_value={'state': 'validated-only'}) as publish:
            preview = timeout.reconcile(args)
            self.assertEqual(preview['plan_sha256'], digest(canonical(plan)))
            saved = json.loads(publish.call_args.args[6])
            self.assertEqual(saved['state'], 'failed-confirmed')
            self.assertEqual(saved['build_data_qualification'], 'NOT VERIFIED')
            self.assertEqual(saved['error'], timeout.ERROR)
            self.assertEqual(saved['reconciliation']['proof_sha256'], digest(publish.call_args.args[5]))
            self.assertFalse(args.apply)
            publish.reset_mock()
            args.apply = True
            with self.assertRaises(BuildControlError):
                timeout.reconcile(args)
            args.expected_plan_sha256 = preview['plan_sha256']
            observe.return_value = (original, {**plan, 'backend_log_sha256': 'c' * 64})
            with self.assertRaises(BuildControlError):
                timeout.reconcile(args)
            observe.side_effect = [(original, plan), (original, {**plan, 'package_commit': 'd' * 40})]
            with self.assertRaises(BuildControlError):
                timeout.reconcile(args)
            publish.assert_not_called()
