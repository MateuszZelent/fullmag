import copy
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from docker_build_control import BuildControlError, canonical
from docker_volume_preowner_probe_stop import (
    drained_probe,
    WORKER_CGROUP_DEFERRED_REASON,
    require_apply_plan,
    sha,
    validate_drained_diagnostic_evidence,
    validate_origin,
)


GPU_TIMEOUT = ('native Docker host profile initialization failed: native runtime service failed: '
               'nvidia-smi exceeded its bounded sampling timeout')


class PreownerProbeStopTests(unittest.TestCase):
    def setUp(self):
        self.compose = {'name': 'fullmag-test', 'services': {
            'backend': {'environment': {'FULLMAG_STARTUP_ENABLED': '0'}},
            'frontend': {}}}
        self.scope = {'attempt': 'a' * 32, 'resume_attempt': 'b' * 32,
                      'source_root': 'source', 'project': 'fullmag-test',
                      'volume': 'private-test', 'config_sha256': sha(canonical(self.compose))}
        self.development = {'schema': 'fullmag.docker-build-operation.v1',
            'phase': 'development', 'state': 'failed-confirmed', 'attempt': 'a' * 32,
            'compose_project': 'fullmag-test', 'control_volume': 'private-test',
            'inputs': {'source_root': 'source', 'image_id': 'sha256:' + 'c' * 64}}
        self.resume = {**copy.deepcopy(self.development), 'phase': 'resume', 'attempt': 'b' * 32,
            'config_sha256': self.scope['config_sha256'],
            'backend_started_at': '2026-11-18T06:46:32Z',
            'frontend_started_at': '2026-11-18T06:46:36Z',
            'error': 'Runtime startup failed; diagnostic API retained: native Docker host profile initialization failed: native runtime service failed: parse GPU temperature from nvidia-smi: invalid digit found in string'}
        self.resume['inputs']['attempt'] = 'a' * 32
        self.resume['inputs']['config_sha256'] = self.scope['config_sha256']

    def validate(self):
        return validate_origin(self.development, self.resume, self.compose, self.scope)

    def _configure_timed_out_iteration(self):
        self._configure_worker_cgroup_deferral()
        self.compose['services']['backend']['environment'] = {'FULLMAG_DOCKER_DEVICE_ACCESS': 'gpu'}
        self.scope['iteration_attempt'] = self.scope.pop('resume_attempt')
        digest = self.scope['config_sha256'] = sha(canonical(self.compose))
        self.development.update(state='succeeded', config_sha256=digest, frontend_container='2' * 64)
        self.resume.update(phase='iteration', config_sha256=digest, frontend_container='2' * 64,
                           error='Runtime startup failed; diagnostic API retained: ' + GPU_TIMEOUT)
        self.resume['inputs']['config_sha256'] = digest

    def _exited_frontend(self):
        state = dict(Running=False, Status='exited', Paused=False, Restarting=False,
                     OOMKilled=False, Dead=False, Pid=0, ExitCode=0, Error='',
                     StartedAt=self.resume['frontend_started_at'],
                     FinishedAt='2026-11-18T06:47:04.123456789Z')
        return dict(Id=self.resume['frontend_container'], State=state, RestartCount=0, Image='image',
                    NetworkSettings={'Ports': {}, 'Networks': {'net': {'EndpointID': ''}}})

    def test_only_the_original_clean_frontend_exit_can_be_preserved(self):
        from docker_volume_preowner_probe_stop import frontend_exit
        self._configure_timed_out_iteration()
        mode = self.validate()
        row = self._exited_frontend()
        state = row['State']
        self.assertEqual(frontend_exit(row, mode, self.resume), state['FinishedAt'])
        self.assertIsNone(frontend_exit(dict(row, State={'Running': True}), mode, self.resume))
        for field, value in (('Status', 'dead'), ('Running', None), ('Pid', 1), ('ExitCode', 143),
                             ('Restarting', True), ('Paused', True), ('OOMKilled', True), ('Dead', True),
                             ('Error', 'runtime failure'), ('StartedAt', '2026-11-18T06:46:41Z'),
                             ('FinishedAt', None), ('FinishedAt', '0001-01-01T00:00:00Z')):
            with self.subTest(field=field), self.assertRaises(BuildControlError):
                frontend_exit(dict(row, State={**state, field: value}), mode, self.resume)
        for key, value in (('RestartCount', 1), ('Id', '9' * 64), ('NetworkSettings', None),
                           ('NetworkSettings', {'Ports': {'8082/tcp': ['other']}}),
                           ('NetworkSettings', {'Ports': {}, 'Networks': {'net': {'EndpointID': 'live'}}})):
            with self.subTest(field=key), self.assertRaises(BuildControlError):
                frontend_exit(dict(row, **{key: value}), mode, self.resume)
        for wrong in ('drained-worker-cgroup-deferred', 'empty-gpu-probe'):
            with self.assertRaises(BuildControlError):
                frontend_exit(row, wrong, self.resume)
        with self.assertRaises(BuildControlError):
            frontend_exit(row, mode, dict(self.resume, phase='resume'))

    def test_preserved_frontend_never_receives_stop_and_must_match_afterward(self):
        from unittest.mock import patch
        import docker_volume_preowner_probe_stop as probe
        self._configure_timed_out_iteration()
        row = self._exited_frontend()
        state = row['State']
        with patch.object(probe, 'docker_capture') as docker, \
                patch.object(probe, 'fingerprint', return_value='digest'), \
                patch.object(probe, 'inspect_container', return_value=row) as inspect:
            probe.stop_or_verify('frontend', row, state['FinishedAt'])
            inspect.assert_called_once_with(row['Id'])
            for change in ({'Running': True}, {'ExitCode': 1}, {'FinishedAt': '2026-11-18T06:47:05Z'}):
                inspect.return_value = dict(row, State={**state, **change})
                with self.assertRaises(BuildControlError):
                    probe.stop_or_verify('frontend', row, state['FinishedAt'])
            docker.assert_not_called()

    def test_only_exact_failed_gpu_iteration_after_successful_development_is_eligible(self):
        self._configure_timed_out_iteration()
        self.assertEqual(self.validate(), 'drained-gpu-timeout')
        for record, key, wrong in [
                (self.development, 'state', 'failed-confirmed'),
                (self.development, 'config_sha256', '3' * 64),
                (self.development, 'frontend_container', '4' * 64),
                (self.resume, 'backend_container', None),
                (self.resume, 'phase', 'resume'),
                (self.resume, 'state', 'succeeded'),
                (self.resume, 'error', self.resume['error'] + ' with different cause'),
                (self.resume, 'error', 'Runtime startup failed; diagnostic API retained: ' + WORKER_CGROUP_DEFERRED_REASON),
                (self.resume['inputs'], 'attempt', 'f' * 32),
                (self.resume['worker_cgroup'], 'state', 'unknown')]:
            before = record[key]
            record[key] = wrong
            with self.subTest(key=key, wrong=wrong), self.assertRaises(BuildControlError):
                self.validate()
            record[key] = before
        for override in ({'FULLMAG_STARTUP_ENABLED': '1'}, {'FULLMAG_DOCKER_DEVICE_ACCESS': 'cpu'}):
            self._configure_timed_out_iteration_env(override)
            with self.assertRaises(BuildControlError):
                self.validate()

    def _configure_timed_out_iteration_env(self, override):
        self.compose['services']['backend']['environment'] = {'FULLMAG_DOCKER_DEVICE_ACCESS': 'gpu', **override}
        for record in (self.scope, self.development, self.resume, self.resume['inputs']):
            record['config_sha256'] = sha(canonical(self.compose))

    def test_post_stop_probe_retains_the_nested_readonly_store_owner_mount(self):
        from docker_volume_preowner_probe_stop import preservation_mounts
        target = '/state/runs/docker-all/session-store/runtime-services'
        volume = 'private-test'
        mounts = [{'Type': 'bind', 'Source': '/group-state', 'Target': '/state'}]
        for destination, path in (('/host-ledger', 'private/ledger'),
                                  ('/opt/fullmag/runtime-control', 'runtime-control'),
                                  (target, 'runtime-control/runtime-services')):
            mounts.append({'Type': 'volume', 'Source': volume, 'Target': destination,
                           'VolumeOptions': {'Subpath': path}})
        backend = {'HostConfig': {'Mounts': mounts}, 'Mounts': [
            {**row, 'Name': row['Source'], 'Destination': row['Target'], 'RW': True} for row in mounts]}
        actual = preservation_mounts(backend, volume, 'drained-gpu-timeout')
        self.assertIn('type=volume,src=private-test,dst=' + target
                      + ',readonly,volume-nocopy,volume-subpath=runtime-control/runtime-services', actual)
        self.assertEqual(len([s for s in actual if ',readonly' in s]), 4)
        mounts[-1]['VolumeOptions']['Subpath'] = 'another-owner'
        with self.assertRaises(BuildControlError):
            preservation_mounts(backend, volume, 'drained-gpu-timeout')
        self.assertEqual(len(preservation_mounts(backend, volume, 'empty-gpu-probe')), 6)

    def test_iteration_requires_the_same_drained_process_as_the_restart(self):
        from docker_volume_preowner_probe_stop import validate_iteration_drain
        record = {'schema': 'fullmag.docker-idle-restart-drain.v1', 'backend_container_id': 'a' * 64,
                  'process_receipt_sha256': 'b' * 64, 'process_receipt': {'state': 'drained'}}
        validate_iteration_drain(record, 'a' * 64, 'b' * 64)
        for override in ({'schema': None}, {'backend_container_id': 'c' * 64},
                         {'process_receipt_sha256': 'd' * 64}, {'process_receipt': {'state': 'running'}}):
            with self.assertRaises(BuildControlError):
                validate_iteration_drain({**record, **override}, 'a' * 64, 'b' * 64)

    def test_accepts_failed_source_copy_then_failed_preowner_resume(self):
        self.assertEqual(self.validate(), 'empty-gpu-probe')

    def test_inventory_failure_cannot_be_substituted_for_a_different_gpu_failure(self):
        reason = ('native Docker host profile initialization failed: native runtime service failed: '
                  'GPU inventory must be sorted and unique by full UUID')
        self.resume['error'] = 'Runtime startup failed; diagnostic API retained: ' + reason
        self.assertEqual(self.validate(), 'empty-gpu-inventory')
        self.resume['error'] += ' (other failure)'
        with self.assertRaises(BuildControlError):
            self.validate()

    def test_gpu_offer_failure_is_bound_to_resume_and_exact_live_reason(self):
        from docker_diagnostic_source_checks import PROBE, fence_validator
        from docker_volume_preowner_probe_stop import GPU_REASONS, gpu_probe, require_offer_fence
        reason = 'Docker host profile requires CPU, GPU and preparation offers'
        prefix = 'Runtime startup failed; diagnostic API retained: ' + reason
        path = '/opt/fullmag/runtime-control/runtime-service/api-failure-' + 'b' * 32 + '.json'
        self.resume['error'] = prefix + '. Diagnostic: ' + path
        self.assertEqual(self.validate(), 'empty-gpu-offers')
        require_offer_fence(self.resume, path)
        with self.assertRaises(BuildControlError):
            require_offer_fence(self.resume, path.replace('b' * 32, 'c' * 32))
        for suffix in ('', ' (other failure)', '. Diagnostic: /tmp/failure.json',
                       '. Diagnostic: ' + path + ' invalid'):
            self.resume['error'] = prefix + suffix
            with self.subTest(suffix=suffix), self.assertRaises(BuildControlError):
                self.validate()

        def accepted(mode, cause):
            source = gpu_probe(mode, live=True) if mode else PROBE
            compile(source, 'live_probe', 'exec')
            check = fence_validator(GPU_REASONS.get(mode))
            self.assertTrue(source.startswith(check))
            names = {}
            exec(check, names)
            names['validate_fence']({'schema': 'fullmag.api-runtime-failure-fence.v1',
                                     'stage': 'runtime_startup', 'reason': cause})

        mode = 'empty-gpu-offers'
        accepted(mode, reason)
        native_error = 'native Docker host profile initialization failed: out of memory'
        accepted(None, native_error)
        for scenario, cause in ((None, reason), (mode, native_error), (mode, reason + ' invalid'),
                                ('empty-gpu-inventory', reason)):
            with self.assertRaises(RuntimeError):
                accepted(scenario, cause)

    def test_inventory_probe_requires_matching_fence_and_no_native_state(self):
        from docker_volume_preowner_probe_stop import gpu_probe
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            control = root / 'runtime-control'
            store = root / 'store'
            (store / 'runs').mkdir(parents=True)
            (control / 'runtime-service').mkdir(parents=True)
            path = control / 'runtime-service' / ('api-failure-' + 'a' * 32 + '.json')
            reason = ('native Docker host profile initialization failed: native runtime service failed: '
                      'GPU inventory must be sorted and unique by full UUID')
            path.write_text(json.dumps({'schema': 'fullmag.api-runtime-failure-fence.v1',
                                       'stage': 'runtime_startup', 'reason': reason + '\n'}))

            def observe(mode):
                source = gpu_probe(mode, live=False)
                self.assertIn(source, gpu_probe(mode, live=True))
                source = source.replace('/opt/fullmag/runtime-control', str(control))
                source = source.replace('/state/runs/docker-all/session-store', str(store))
                source = source.replace('/host-ledger/ledger', str(root / 'ledger'))
                names = {}
                exec(compile(source, 'gpu_probe', 'exec'), names)
                return names['preserved'](path)

            mode = 'empty-gpu-inventory'
            self.assertEqual(observe(mode)['fence_sha256'], sha(path.read_bytes()))
            with self.assertRaisesRegex(RuntimeError, 'failure fence differs'):
                observe('empty-gpu-probe')
            with self.assertRaises(BuildControlError):
                observe('anything')
            mode = 'empty-gpu-offers'
            with self.assertRaisesRegex(RuntimeError, 'failure fence differs'):
                observe(mode)
            path.write_text(json.dumps({'schema': 'fullmag.api-runtime-failure-fence.v1',
                                       'stage': 'runtime_startup',
                                       'reason': 'Docker host profile requires CPU, GPU and preparation offers'}))
            self.assertEqual(observe(mode)['fence_sha256'], sha(path.read_bytes()))
            ledger = root / 'ledger'
            ledger.mkdir()
            journal = ledger / 'HOST_RESOURCE_LEDGER.json'
            journal.write_text(json.dumps({'schema_version': 'host_resource_ledger.v4', 'reservations': [{}]}))
            with self.assertRaisesRegex(RuntimeError, 'ledger is not empty'):
                observe(mode)
            journal.write_text(json.dumps({'schema_version': 'host_resource_ledger.v4', 'reservations': []}))
            self.assertEqual(observe(mode)['ledger_sha256'], sha(journal.read_bytes()))
            for entry in [store / 'runs' / 'run', control / 'runtime-service' / 'process-tree.json',
                          control / 'runtime-service' / 'docker-all.json']:
                entry.touch()
                with self.subTest(entry=entry), self.assertRaises(RuntimeError):
                    observe(mode)
                entry.unlink()

    def _configure_worker_cgroup_deferral(self):
        backend_id = '1' * 64
        self.development['backend_container'] = backend_id
        self.resume['backend_container'] = backend_id
        self.resume['error'] = 'Runtime startup failed; diagnostic API retained: ' + WORKER_CGROUP_DEFERRED_REASON
        self.resume['worker_cgroup'] = {
            'schema': 'fullmag.worker-cgroup-ready.v1',
            'state': 'ready',
            'compose_project': self.scope['project'],
            'container_id': backend_id,
            'image_id': self.development['inputs']['image_id'],
            'root': '/opt/fullmag/worker-cgroup',
        }

    def test_accepts_worker_cgroup_deferral_with_matching_ready_delegation(self):
        self._configure_worker_cgroup_deferral()
        self.assertEqual(self.validate(), 'drained-worker-cgroup-deferred')

    def test_rejects_worker_cgroup_deferral_with_missing_or_mismatched_delegation(self):
        self._configure_worker_cgroup_deferral()
        for mutate in (
            lambda r: r.pop('worker_cgroup'),
            lambda r: r['worker_cgroup'].update(state='starting'),
            lambda r: r['worker_cgroup'].update(compose_project='foreign'),
            lambda r: r['worker_cgroup'].update(image_id='sha256:' + 'e' * 64),
            lambda r: r['worker_cgroup'].update(container_id='2' * 64),
            lambda r: r['worker_cgroup'].update(root='/tmp/wrong'),
        ):
            saved = copy.deepcopy(self.resume)
            mutate(self.resume)
            with self.assertRaises(BuildControlError):
                self.validate()
            self.resume = saved

    def test_rejects_other_failure_or_session_activation(self):
        for change in ({'error': 'native owner failed'}, {'state': 'succeeded'},
                       {'phase': 'iteration'}, {'backend_started_at': None}):
            original = copy.deepcopy(self.resume)
            self.resume.update(change)
            with self.subTest(change=change), self.assertRaises(BuildControlError): self.validate()
            self.resume = original
        self.development['inputs']['script'] = 'solve.py'
        with self.assertRaises(BuildControlError): self.validate()

    def test_rejects_changed_source_group_image_or_predecessor(self):
        for key, value in [('source_root', 'foreign'), ('image_id', 'sha256:' + 'd' * 64),
                           ('attempt', 'e' * 32), ('config_sha256', 'f' * 64)]:
            original = copy.deepcopy(self.resume)
            self.resume['inputs'][key] = value
            with self.subTest(key=key), self.assertRaises(BuildControlError): self.validate()
            self.resume = original
        self.resume['control_volume'] = 'foreign'
        with self.assertRaises(BuildControlError): self.validate()

    def test_rejects_compose_change_and_startup_script(self):
        self.compose['services']['backend']['environment']['FULLMAG_STARTUP_ENABLED'] = '1'
        self.scope['config_sha256'] = sha(canonical(self.compose))
        self.resume['config_sha256'] = self.resume['inputs']['config_sha256'] = self.scope['config_sha256']
        with self.assertRaises(BuildControlError): self.validate()

    def test_apply_requires_successful_exact_preview(self):
        inputs = {'scope': 'test'}
        preview = {'state': 'succeeded', 'inputs': inputs, 'result': {'plan_sha256': 'a' * 64}}
        require_apply_plan(preview, inputs, 'a' * 64, 'a' * 64)
        require_apply_plan({**preview, 'inputs': {**inputs, 'console_session_id': 'c' * 32}},
                           inputs, 'a' * 64, 'a' * 64)
        with self.assertRaises(BuildControlError):
            require_apply_plan({**preview, 'inputs': {**inputs, 'console_session_id': 'invalid'}},
                               inputs, 'a' * 64, 'a' * 64)
        for record, expected, current in [(None, 'a' * 64, 'a' * 64),
                ({**preview, 'state': 'failed-confirmed'}, 'a' * 64, 'a' * 64),
                ({**preview, 'inputs': {'scope': 'foreign'}}, 'a' * 64, 'a' * 64),
                (preview, 'b' * 64, 'a' * 64), (preview, 'a' * 64, 'b' * 64)]:
            with self.subTest(record=record), self.assertRaises(BuildControlError):
                require_apply_plan(record, inputs, expected, current)


@unittest.skipUnless(os.name == 'posix', 'POSIX executable shell fixture')
class PreownerProbeShellTests(unittest.TestCase):
    def dispatch(self, suffix='', source='/registered/task', phase='resume'):
        shell = (Path(__file__).parent / 'just_storage_shell.sh').read_text(encoding='utf-8')
        body = shell.split('  *"scripts/docker_dev.py"*)\n', 1)[1].split('\n    ;;', 1)[0]
        recipe = ('python "/ignored/scripts/docker_dev.py" --repo-root "/ignored" '
                  f"stop-preowner-probe-volume --attempt '{'a'*32}' --{phase}-attempt '{'b'*32}' "
                  f"--config-sha256 '{'c'*64}' --source-root '{source}' "
                  f"--image-id 'sha256:{'d'*64}' --port '3207'{suffix}")
        with tempfile.TemporaryDirectory() as directory:
            (Path(directory) / 'docker_dev.py').write_text('import json,sys; print(json.dumps(sys.argv[1:]))\n')
            program = ('set -euo pipefail\nrecipe="$RECIPE"\npython_cmd="$PYTHON"\n'
                       'script_dir="$SCRIPTS"\nrepo_root="/registered/main"\n' + body)
            return subprocess.run(['bash', '--noprofile', '--norc', '-c', program],
                env={**os.environ, 'RECIPE': recipe, 'PYTHON': sys.executable, 'SCRIPTS': directory},
                capture_output=True, text=True, timeout=15)

    def test_preview_and_exact_apply_are_forwarded(self):
        for suffix in ('', " --apply --expected-plan-sha256 '" + 'e'*64 + "'"):
            result = self.dispatch(suffix)
            self.assertEqual(result.returncode, 0, result.stderr)
            args = json.loads(result.stdout)
            self.assertIn('stop-preowner-probe-volume', args)
            self.assertEqual('--apply' in args, bool(suffix))

    def test_iteration_preview_and_apply_pin_the_requested_phase(self):
        for suffix in ('', " --apply --expected-plan-sha256 '" + 'e'*64 + "'"):
            result = self.dispatch(suffix, phase='iteration')
            self.assertEqual(result.returncode, 0, result.stderr)
            args = json.loads(result.stdout)
            self.assertNotIn('--resume-attempt', args)
            self.assertEqual(args[args.index('--iteration-attempt') + 1], 'b' * 32)
            self.assertEqual(args[args.index('--port') + 1], '3207')
            self.assertEqual('--apply' in args, bool(suffix))
            if suffix:
                self.assertEqual(args[-1], 'e' * 64)
        self.assertNotEqual(self.dispatch(phase='development').returncode, 0)

    def test_literal_source_cannot_execute_shell_payload(self):
        source = '/task/$(printf injected);literal'
        result = self.dispatch(source=source)
        self.assertEqual(result.returncode, 0, result.stderr)
        args = json.loads(result.stdout)
        self.assertEqual(args[args.index('--source-root')+1], source)

    def test_partial_apply_and_trailing_commands_are_rejected(self):
        for suffix in (' --apply', ' --force', '; printf injected',
                       " --apply --expected-plan-sha256 '" + 'e'*64 + "'; printf injected"):
            result = self.dispatch(suffix)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertEqual(result.stdout, '')


class DrainedWorkerCgroupPreservationTests(unittest.TestCase):
    def _build_fixture(self, root: Path):
        control = root / 'runtime-control'
        store = root / 'session-store'
        ledger = root / 'ledger'
        (control / 'runtime-services').mkdir(parents=True)
        (control / 'runtime-service').mkdir(parents=True)
        (store / 'runs').mkdir(parents=True)
        (store / 'runtime-services').mkdir(parents=True)
        ledger.mkdir(parents=True)
        owner = {
            'schema_version': 'runtime_service_owner.v1',
            'owner_token': '11111111-2222-4333-8444-555555555555',
            'process_start_token': '66666666-7777-4888-8999-aaaaaaaaaaaa',
            'pid': 21015,
            'host': 'fullmag-direct-backend-test',
            'target_id': 'docker-all',
            'protocol': 'stdin-v1',
            'state': 'drained',
            'acquired_at': '2026-11-29T15:26:22Z',
            'heartbeat_at': '2026-11-29T15:37:48Z',
            'compute_pool_generation': 2,
            'preparation_pool_generation': 2,
            'control_address': '127.0.0.1:46077',
            'build_commit': '0' * 40,
            'build_snapshot': '1' * 64,
            'compute_pool_id': 'docker-all.compute',
            'preparation_pool_id': 'docker-all.preparation',
            'children': [
                {'role': 'compute', 'pid': 21030, 'status': 'exited_success'},
                {'role': 'preparation', 'pid': 21031, 'status': 'exited_success'},
            ],
        }
        owner_bytes = json.dumps(owner, indent=2).encode('utf-8')
        (control / 'runtime-services' / 'OWNER.json').write_bytes(owner_bytes)
        (store / 'runtime-services' / 'OWNER.json').write_bytes(owner_bytes)
        process = {
            'schema': 'fullmag.docker-process-tree.v1',
            'state': 'drained',
            'accepted_store': str(store),
            'terminal_service_owner': owner,
        }
        (control / 'runtime-service' / 'process-tree.json').write_text(json.dumps(process), encoding='utf-8')
        config = {
            'schema_version': 'runtime_service_config.v2',
            'target_id': 'docker-all',
            'store_root': str(store),
            'host_execution': {'ledger_root': str(ledger)},
        }
        (control / 'runtime-service' / 'docker-all.json').write_text(json.dumps(config), encoding='utf-8')
        fence = control / 'runtime-service' / ('api-failure-' + 'a' * 32 + '.json')
        fence.write_text(json.dumps({
            'schema': 'fullmag.api-runtime-failure-fence.v1',
            'stage': 'runtime_startup',
            'reason': WORKER_CGROUP_DEFERRED_REASON + '\nnative runtime service failed: current host probe changed',
        }), encoding='utf-8')
        (ledger / 'HOST_RESOURCE_LEDGER.json').write_text(json.dumps({
            'schema_version': 'host_resource_ledger.v4',
            'reservations': [],
        }), encoding='utf-8')
        return control, store, ledger, fence, owner, process

    def _run_probe(self, fence, control, store, ledger):
        namespace = {}
        exec(drained_probe('drained-worker-cgroup-deferred', live=False), namespace)
        return namespace['preserved_drained'](str(fence), str(control), str(store), str(ledger))

    def test_gpu_timeout_rejects_foreign_fence_missing_state_and_active_work(self):
        with tempfile.TemporaryDirectory() as directory:
            control, store, ledger, fence, _, _ = self._build_fixture(Path(directory))
            ns = {}
            exec(drained_probe('drained-gpu-timeout', live=False), ns)
            compile(drained_probe('drained-gpu-timeout', live=True), 'live', 'exec')

            def observe():
                return ns['preserved_drained'](str(fence), str(control), str(store), str(ledger))

            doc = json.loads(fence.read_bytes())
            with self.assertRaises(RuntimeError):
                observe()
            fence.write_text(json.dumps({**doc, 'reason': GPU_TIMEOUT + '\nextra'}))
            with self.assertRaises(RuntimeError):
                observe()
            fence.write_text(json.dumps({**doc, 'reason': GPU_TIMEOUT + '\n'}))
            self.assertTrue(observe()['historical_owner_drained'])
            with self.assertRaises(RuntimeError):
                self._run_probe(fence, control, store, ledger)
            for path in (ledger / 'HOST_RESOURCE_LEDGER.json', store / 'runtime-services' / 'OWNER.json'):
                raw = path.read_bytes()
                path.unlink()
                with self.assertRaises(FileNotFoundError):
                    observe()
                path.write_bytes(raw)
            (store / 'runs' / 'active').mkdir()
            with self.assertRaises(RuntimeError):
                observe()
            (store / 'runs' / 'active').rmdir()
            (ledger / 'HOST_RESOURCE_LEDGER.json').write_text(json.dumps({
                'schema_version': 'host_resource_ledger.v4', 'reservations': [{'active': True}]}))
            with self.assertRaises(RuntimeError):
                observe()

    def test_accepts_exact_drained_state_and_pins_digests(self):
        with tempfile.TemporaryDirectory() as directory:
            control, store, ledger, fence, _, _ = self._build_fixture(Path(directory))
            result = self._run_probe(fence, control, store, ledger)
            self.assertTrue(result['historical_owner_drained'])
            self.assertTrue(result['runs_empty'])
            self.assertEqual(result['owner_pids'], [21015, 21030, 21031])
            self.assertEqual(len(result['owner_sha256']), 64)
            self.assertEqual(len(result['process_receipt_sha256']), 64)
            self.assertEqual(len(result['fence_sha256']), 64)

    def test_fails_closed_on_nondrained_owner_active_runs_or_active_reservations(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            control, store, ledger, fence, owner, process = self._build_fixture(root)
            # 1. Non-empty runs directory
            (store / 'runs' / 'run-1').mkdir()
            with self.assertRaisesRegex(RuntimeError, 'accepted run exists'):
                self._run_probe(fence, control, store, ledger)
            (store / 'runs' / 'run-1').rmdir()
            # 2. Active ledger reservation
            (ledger / 'HOST_RESOURCE_LEDGER.json').write_text(json.dumps({
                'schema_version': 'host_resource_ledger.v4',
                'reservations': [{'state': 'active'}],
            }), encoding='utf-8')
            with self.assertRaisesRegex(RuntimeError, 'ledger is not empty'):
                self._run_probe(fence, control, store, ledger)
            (ledger / 'HOST_RESOURCE_LEDGER.json').write_text(json.dumps({
                'schema_version': 'host_resource_ledger.v4',
                'reservations': [],
            }), encoding='utf-8')
            # 3. Non-drained OWNER.json
            bad_owner = copy.deepcopy(owner)
            bad_owner['state'] = 'ready'
            (control / 'runtime-services' / 'OWNER.json').write_text(json.dumps(bad_owner), encoding='utf-8')
            with self.assertRaisesRegex(RuntimeError, 'not a drained'):
                self._run_probe(fence, control, store, ledger)
            # 4. Mismatched process-tree terminal_service_owner
            (control / 'runtime-services' / 'OWNER.json').write_text(json.dumps(owner), encoding='utf-8')
            (store / 'runtime-services' / 'OWNER.json').write_text(json.dumps(owner), encoding='utf-8')
            bad_process = copy.deepcopy(process)
            bad_process['state'] = 'failed_outcome_retained'
            (control / 'runtime-service' / 'process-tree.json').write_text(json.dumps(bad_process), encoding='utf-8')
            with self.assertRaisesRegex(RuntimeError, 'does not match drained owner'):
                self._run_probe(fence, control, store, ledger)

    def test_validate_drained_diagnostic_evidence_rejects_active_or_unpinned(self):
        good = {
            'schema': 'fullmag.pre-owner-drained-diagnostic-admission.v1',
            'api_instance_id': '11111111-2222-4333-8444-555555555555',
            'fence_sha256': 'a' * 64,
            'owner_sha256': 'b' * 64,
            'process_receipt_sha256': 'c' * 64,
            'historical_owner_drained': True,
            'native_processes': 0,
            'active_reservations': 0,
            'active_local_leases': 0,
            'api_health': 'degraded',
            'active_session': False,
        }
        self.assertEqual(validate_drained_diagnostic_evidence(good), good)
        for bad_patch in (
            {'active_session': True},
            {'api_health': 'ok'},
            {'native_processes': 1},
            {'historical_owner_drained': False},
            {'owner_sha256': 'short'},
        ):
            with self.assertRaises(BuildControlError):
                validate_drained_diagnostic_evidence({**good, **bad_patch})


if __name__ == '__main__':
    unittest.main()
