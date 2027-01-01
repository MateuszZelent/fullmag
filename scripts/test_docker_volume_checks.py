"""Fail-closed certificates for interpreted checks in an offline group helper."""
import sys
from pathlib import Path
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import docker_volume_checks as checks


def _completed_guest(result, command):
    import subprocess
    nonce = command[command.index("qa") + 1]
    marker = f"\nFULLMAG_QA_EXIT={nonce}:{result.returncode}\n".encode()
    return subprocess.CompletedProcess(command, result.returncode, result.stdout, result.stderr + marker)


class FmrOperatorScopeTests(unittest.TestCase):
    def test_operator_contracts_reject_portable_only_gpu_success(self):
        import docker_authoring_contract_checks as authoring

        cpu = 'PASS: FEM CPU driven response\n'
        portable = 'fem_driven_response_cudss_contract: ALL PASSED\n'
        gpu = 'PASS: FEM GPU driven response and Floquet Krylov\n'
        self.assertFalse(authoring._fmr_operators_passed(cpu + portable))
        self.assertFalse(authoring._fmr_operators_passed(gpu))
        self.assertTrue(authoring._fmr_operators_passed(cpu + gpu + portable))


class FemLagrangeCpuScopeTests(unittest.TestCase):
    def test_scope_requires_native_feature_and_both_exact_passing_tests(self):
        import docker_authoring_contract_checks as authoring

        self.assert_native_scope(authoring.FEM_LAGRANGE_CPU_SCOPE, authoring.FEM_LAGRANGE_CPU_TESTS)

    def test_native_fmr_requires_exact_two_field_test_and_fem_package(self):
        import docker_authoring_contract_checks as authoring

        self.assert_native_scope(authoring.FMR_NATIVE_SCOPE, (authoring.FMR_NATIVE_CASE,))

    def assert_native_scope(self, scope, cases):
        import subprocess
        from unittest import mock
        import docker_authoring_contract_checks as authoring

        backend = {'Id': 'c' * 64, 'Image': 'test', 'State': {'Health': {'Status': 'healthy'}, 'StartedAt': 'same'},
                   'Mounts': [{'Destination': path, 'Type': 'volume', 'Name': 'control', 'RW': True,
                               'SubPath': 'private/backend' if path == '/build' else ''}
                              for path in ('/build', '/opt/fullmag/control')]}
        for missing in (None, *cases):
            with self.subTest(missing=missing):
                output = ''.join(f'test {case} ... ok\n' for case in cases if case != missing)
                count = len(cases) - (missing is not None)
                output += f'test result: ok. {count} passed; 0 failed; 0 ignored;\n'
                result = subprocess.CompletedProcess([], 0, stdout=output.encode(), stderr=b'')
                control = mock.MagicMock(project='selected', volume='control', namespace='')
                control.subpath.side_effect = lambda name: name
                receipt = {}
                control.operation.return_value.__enter__.return_value = {'root': 'trial', 'receipt': receipt}
                with mock.patch.object(authoring.codegen, '_running_service', return_value=('c' * 12, backend)), \
                        mock.patch.object(authoring, '_source_hashes', return_value={}), \
                        mock.patch.object(authoring, '_fdm_cuda_build', return_value={
                            'commit': 'c' * 40, 'snapshot': 'a' * 64,
                        }) as package, \
                        mock.patch.object(authoring, 'docker_capture',
                                          side_effect=lambda *a, **k: _completed_guest(result, a)) as execute, \
                        mock.patch('builtins.print'):
                    self.assertEqual(authoring.run(control, Path('.'), {}, scope=scope), int(missing is not None))
                self.assertEqual(receipt['confirmed_guest_exits'], [0])
                self.assertEqual(execute.call_args.kwargs['timeout'], 7200)
                command = execute.call_args.args
                self.assertEqual(command[command.index('-u') + 1], 'FULLMAG_SESSION_STORAGE_PROFILE')
                self.assertIn('fem-native', command)
                self.assertNotIn('fem-gpu', command)
                self.assertNotIn('cuda', command)
                if scope == authoring.FMR_NATIVE_SCOPE:
                    env = command[command.index('-u') + 2:command.index('/root/.cargo/bin/cargo')]
                    self.assertIn('FULLMAG_SOURCE_GIT_COMMIT=' + 'c' * 40, env)
                    self.assertIn('FULLMAG_SOURCE_WORKTREE_STATE=clean', env)
                    self.assertIn('FULLMAG_SOURCE_SNAPSHOT_SHA256=' + 'a' * 64, env)
                    self.assertEqual(receipt['commands'][0], list(command[command.index('/usr/bin/env'):]))
                self.assertEqual(command[-len(cases):], cases)
                self.assertIn('--exact', command)
                self.assertIn(backend['Id'], command)
                self.assertEqual(package.call_args_list, [mock.call(backend['Id'], Path('.'), include_fem=True)] * 2)
                self.assertEqual(receipt['exit_code'], int(missing is not None))
                self.assertEqual(receipt['runtime_qualification'] == 'NOT VERIFIED', missing is not None)


class FdmCudaRelaxStopChecks(unittest.TestCase):
    gpu = b'0, NVIDIA GeForce RTX 4080 SUPER, GPU-12345678-1234-1234-1234-123456789abc, 8.9\n'

    def test_device_requires_one_gpu_and_matching_architecture(self):
        import docker_authoring_contract_checks as authoring

        self.assertEqual(authoring._relax_stop_gpu(self.gpu, '89-real')['name'],
                         'NVIDIA GeForce RTX 4080 SUPER')
        for data, target in ((self.gpu * 2, '89-real'), (self.gpu, '86-real'),
                             (b'', '89-real'), (self.gpu.replace(b'GPU-', b'unknown-'), '89-real')):
            with self.subTest(data=data, target=target), self.assertRaises(authoring.BuildControlError):
                authoring._relax_stop_gpu(data, target)

    def test_report_requires_all_lanes_controls_and_real_stop_reasons(self):
        import docker_authoring_contract_checks as authoring

        lanes = ('single layer projected_gradient_bb double', 'single layer projected_gradient_bb single',
                 'single layer nonlinear_cg double', 'single layer nonlinear_cg single',
                 'multilayer projected_gradient_bb double')
        cases = [dict(lane=lane, kind='satisfied', energy_j=energy, converged=True, reason='torque',
                      execution_engine='fdm_cuda') for lane in lanes for energy in (None, 1e-20, 1e-28)]
        for lane in lanes:
            if lane.endswith(' single'):
                continue
            for kind in ('resolvable', 'near_roundoff'):
                case = dict(lane=lane, kind=kind, converged=False, reason='max_steps',
                            initial_probe=dict(initial_step=0, initial_torque_apm=1e-6, execution_engine='fdm_cuda'),
                            execution=dict(execution_engine='fdm_cuda'))
                if kind == 'near_roundoff':
                    case.update(reason='line_search_error', diagnostic=dict(kind='max_torque', value_apm=1e-6))
                cases.append(case)

        def report(rows, failures=0):
            value = {'schema': 'fdm.relax-stop.cuda.v1', 'cases': rows}
            return (f'FDM_RELAX_STOP_REPORT {json.dumps(value)}\nfailures: {failures}\n').encode()

        self.assertEqual(authoring._relax_stop_report(report(cases)),
                         dict(satisfied_cases=15, resolvable_controls=3, near_roundoff_controls=3, line_search_errors=3))
        for index, field, value in ((0, 'execution_engine', 'cpu'), (0, 'reason', 'energy'),
                                    (15, 'reason', 'line_search_error'),
                                    (16, 'diagnostic', dict(kind='max_torque', value_apm=0)),
                                    (16, 'initial_probe', dict(initial_step=0, initial_torque_apm=0,
                                                               execution_engine='fdm_cuda'))):
            altered = [dict(case) for case in cases]
            altered[index][field] = value
            with self.assertRaises(authoring.BuildControlError):
                authoring._relax_stop_report(report(altered))
        for invalid in (report(cases[:-1]), report(cases + cases[:1]), report(cases, 1)):
            with self.assertRaises(authoring.BuildControlError):
                authoring._relax_stop_report(invalid)

    def test_source_diagnostic_rejects_non_cuda_and_zero_residual(self):
        import importlib.util
        source = Path(__file__).resolve().parents[1] / 'examples/validation/fdm_gpu_relax_stop_independence.py'
        spec = importlib.util.spec_from_file_location('relax_stop_validation', source)
        module = importlib.util.module_from_spec(spec)
        with mock.patch.dict(sys.modules, {'fullmag': mock.Mock()}):
            spec.loader.exec_module(module)
        single = 'FDM CUDA projected-gradient failed Armijo line search; active_gradient_max=2.0e-6 A/m;'
        multi = 'multilayer PG-BB Armijo line search exhausted; max_torque=3.0e-6 A/m;'
        self.assertEqual(module.cuda_line_search_diagnostic(single, 1e-9)['kind'], 'active_tangent_gradient')
        self.assertEqual(module.cuda_line_search_diagnostic(multi, 1e-9)['kind'], 'max_torque')
        for invalid in ('CPU line search failed', single.replace('2.0e-6', '0'), multi.replace('3.0e-6', 'nan')):
            with self.assertRaises(RuntimeError):
                module.cuda_line_search_diagnostic(invalid, 1e-9)


    def test_probe_can_confirm_three_samples_without_extending_controls(self):
        import importlib.util
        source = Path(__file__).resolve().parents[1] / 'examples/validation/fdm_gpu_relax_stop_independence.py'
        spec = importlib.util.spec_from_file_location('relax_stop_budget', source)
        module = importlib.util.module_from_spec(spec)
        with mock.patch.dict(sys.modules, {'fullmag': mock.Mock()}):
            spec.loader.exec_module(module)
        budgets = []

        def build(tilt, tolerance, energy, steps=200):
            return tilt, tolerance, steps

        def execute(case, **kwargs):
            tilt, tolerance, steps = case
            if tilt:
                budgets.append((tolerance, steps))
            # A tilted, moving state requires three distinct fresh samples.
            converged = tolerance > 1.0 and steps >= 3
            return dict(converged=converged, reason='torque' if converged else 'max_steps',
                        evidence=dict(initial_torque_apm=1.0, initial_step=0, execution_engine='fdm_cuda'))

        with mock.patch.object(module, 'multilayer_ir', build), \
                mock.patch.object(module, 'single_layer_ir', lambda alg, prec, *args: build(*args)), \
                mock.patch.object(module, 'run', execute), mock.patch('builtins.print'):
            self.assertEqual(module.main(), 0)
        self.assertEqual(budgets, [(module.PROBE_TORQUE_APM, 3), (module.UNREACHABLE_TORQUE_APM, 1)] * 6)

    def test_source_probe_requires_cuda_and_initial_step(self):
        import importlib.util
        source = Path(__file__).resolve().parents[1] / 'examples/validation/fdm_gpu_relax_stop_independence.py'
        spec = importlib.util.spec_from_file_location('relax_stop_probe', source)
        module = importlib.util.module_from_spec(spec)
        with mock.patch.dict(sys.modules, {'fullmag': mock.Mock()}):
            spec.loader.exec_module(module)
        for engine, step, torque, valid in (('fdm_cuda', 0, 2e-6, True), ('fdm_cpu', 0, 2e-6, False),
                                            ('fdm_cuda', 1, 2e-6, False), ('fdm_cuda', 0, 0, False)):
            def execute(command, **kwargs):
                output = Path(command[-1])
                output.mkdir()
                (output / 'metadata.json').write_text(json.dumps({
                    'execution_provenance': {'execution_engine': engine},
                    'completion': {'converged': True, 'reason': 'torque'}}))
                (output / 'scalars.csv').write_text(f'step,max_torque_Apm\n{step},{torque}\n')
                return subprocess.CompletedProcess(command, 0, '', '')
            with self.subTest(engine=engine, step=step, torque=torque), \
                    mock.patch.object(module, 'find_cli_binary', return_value='/package/bin/fullmag-bin'), \
                    mock.patch.object(module.subprocess, 'run', side_effect=execute):
                if valid:
                    result = module.run({}, minimum_initial_torque_apm=1e-9)
                    self.assertEqual(result['evidence']['initial_torque_apm'], torque)
                else:
                    with self.assertRaises(RuntimeError):
                        module.run({}, minimum_initial_torque_apm=1e-9)

    def test_cli_must_match_published_artifact_and_provenance(self):
        import docker_authoring_contract_checks as authoring

        digest = 'a' * 64
        receipt = {'artifacts': [{'path': 'bin/fullmag-bin', 'sha256': digest}]}
        provenance = {'binary_hashes': {'fullmag-bin': digest}}
        result = subprocess.CompletedProcess([], 0, stdout=(digest + '  /opt/fullmag/package/bin/fullmag-bin\n').encode())
        with mock.patch.object(authoring.codegen, '_backend_documents', return_value=(receipt, provenance, '', '')), \
                mock.patch.object(authoring, 'docker_capture', return_value=result) as capture:
            self.assertEqual(authoring._published_cli_binding('backend'), digest)
            result.stdout = b'wrong  /opt/fullmag/package/bin/fullmag-bin\n'
            with self.assertRaises(authoring.BuildControlError):
                authoring._published_cli_binding('backend')
            capture.reset_mock()
            provenance['binary_hashes']['fullmag-bin'] = 'b' * 64
            with self.assertRaises(authoring.BuildControlError):
                authoring._published_cli_binding('backend')
            capture.assert_not_called()

    def test_scope_qualifies_only_after_gpu_and_complete_report(self):
        import docker_authoring_contract_checks as authoring

        backend = {'Id': 'c' * 64, 'Image': 'image', 'State': {'Health': {'Status': 'healthy'}, 'StartedAt': 'same'},
                   'Mounts': [{'Destination': path, 'Type': 'volume', 'Name': 'control'}
                              for path in ('/build', '/opt/fullmag/control')]}
        for report_ok in (True, False):
            with self.subTest(report_ok=report_ok):
                control = mock.MagicMock(project='selected', volume='control')
                receipt = {}
                control.operation.return_value.__enter__.return_value = {'root': 'trial', 'receipt': receipt}
                results = [subprocess.CompletedProcess([], 0, stdout=self.gpu, stderr=b''),
                           subprocess.CompletedProcess([], 0, stdout=b'report', stderr=b'')]
                with mock.patch.object(authoring.codegen, '_running_service', return_value=('c' * 12, backend)), \
                        mock.patch.object(authoring, 'admit_backend_mounts'), \
                        mock.patch.object(authoring, 'admit_cargo_home', return_value='/build/cargo'), \
                        mock.patch.object(authoring, '_source_hashes', return_value={}), \
                        mock.patch.object(authoring, '_fdm_cuda_build', return_value={'package_receipt_sha256': 'd' * 64}), \
                        mock.patch.object(authoring.codegen, '_backend_documents', return_value=(
                            {'build': {'cuda_architectures': '89-real'}}, {}, 'd' * 64, '')), \
                        mock.patch.object(authoring, '_published_cli_binding', return_value='a' * 64), \
                        mock.patch.object(authoring, '_relax_stop_report', side_effect=(
                            None if report_ok else authoring.BuildControlError('incomplete')),
                            return_value={'satisfied_cases': 15, 'control_cases': 3}), \
                        mock.patch.object(authoring, 'docker_capture',
                                          side_effect=lambda *args, **kwargs: _completed_guest(results.pop(0), args)) as capture, \
                        mock.patch('builtins.print'):
                    self.assertEqual(authoring.run(control, Path('.'), {}, scope='fdm-cuda-relax-stop'),
                                     0 if report_ok else 1)
                    commands = [call.args for call in capture.call_args_list]
                    self.assertIn('nvidia-smi', commands[0])
                    self.assertIn('/opt/fullmag/source/examples/validation/fdm_gpu_relax_stop_independence.py', commands[1])
                    self.assertEqual(receipt['runtime_qualification'] == 'NOT VERIFIED', not report_ok)
                    self.assertEqual(receipt['gpu']['compute_capability'], '8.9')


class FdmCudaPackageBindingTests(unittest.TestCase):
    def test_unconfirmed_backend_exit_never_releases_the_operation(self):
        import docker_authoring_contract_checks as authoring
        from docker_build_control import ControlOutcomeUnknown

        for code, stderr in ((0, b""), (1, b"client disconnected"), (0, b"\nFULLMAG_QA_EXIT=wrong:0\n")):
            operation = {"daemon_pending":False, "receipt":{}}
            with mock.patch.object(authoring, "docker_capture", return_value=mock.Mock(
                    returncode=code, stderr=stderr, stdout=b"")):
                with self.assertRaises(ControlOutcomeUnknown):
                    authoring._run_guest(operation, "b"*64, "/build/cargo", ("fixture",), 5)
            self.assertTrue(operation["daemon_pending"])

    def test_build_mount_requires_current_namespace_and_unshadowed_qa_directory(self):
        import docker_qa_target as qa

        namespace = "namespaces/" + "a" * 32
        control = mock.Mock(volume="private", namespace=namespace)
        control.subpath.side_effect = lambda name: namespace + "/" + name
        build = {"Type": "volume", "Destination": "/build", "RW": True, "Name": "private",
                 "SubPath": namespace + "/private/backend"}
        ledger = {**build, "Destination": "/opt/fullmag/control", "SubPath": namespace}
        qa.admit_backend_mounts({"Mounts": [build, ledger]}, control)
        for mounts in ([{**build, "SubPath": "private/backend"}, ledger],
                       [build, {**ledger, "SubPath": ""}], [build, ledger, build],
                       [build, ledger, {**build, "Destination": "/build/verification"}],
                       [{**build, "Name": "foreign"}, ledger]):
            with self.subTest(mounts=mounts), self.assertRaises(checks.BuildControlError):
                qa.admit_backend_mounts({"Mounts": mounts}, control)

    def test_shared_cargo_requires_exact_project_home_and_no_nested_mounts(self):
        import docker_qa_target as qa
        import docker_shared_build_storage as shared

        identity = {"project_id": "test-project"}
        dest = shared.SHARED_CARGO_TARGET
        spec = {"Type": "volume", "Destination": dest, "RW": True, "SubPath": "home",
                "Name": shared.shared_volume_names(identity["project_id"])["cargo"]}
        document = {"Config": {"Env": ["FULLMAG_SHARED_CARGO_HOME=" + dest]}, "Mounts": [spec]}
        self.assertEqual(qa.admit_cargo_home(document, identity), dest)
        separate = {"env": {"FULLMAG_PROJECT_ID": "checkout"}, "host_ledger_project_id": identity["project_id"]}
        self.assertEqual(qa.admit_cargo_home(document, separate), dest)
        wrong = {**spec, "Name": shared.shared_volume_names("checkout")["cargo"]}
        with self.assertRaises(checks.BuildControlError):
            qa.admit_cargo_home({**document, "Mounts": [wrong]}, separate)
        for mounts in ([], [{**spec, "Name": "foreign"}], [{**spec, "SubPath": ""}], [{**spec, "RW": False}],
                       [spec, spec], [spec, {**spec, "Destination": dest + "/registry"}]):
            with self.subTest(mounts=mounts), self.assertRaises(checks.BuildControlError):
                qa.admit_cargo_home({**document, "Mounts": mounts}, identity)
        self.assertEqual(qa.admit_cargo_home({"Mounts": []}, identity), "/build/cargo")

    def test_toolchain_drift_blocks_qa_target_reuse_without_deleting_old_outputs(self):
        import tempfile
        import docker_qa_target as qa

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            env = dict(CARGO_HOME="/build/cargo", FULLMAG_TOOLCHAIN_IMAGE_ID="sha256:" + "a" * 64)
            qa.apply_qa_environment(root, env)
            marker = Path(env["CARGO_TARGET_DIR"]) / "retained"
            marker.write_bytes(b"evidence")
            for change in ({"FULLMAG_TOOLCHAIN_IMAGE_ID": "sha256:" + "b" * 64},
                           {"FULLMAG_DEV_CUDA_ARCHITECTURES": "86-real"}):
                with self.subTest(change=change), self.assertRaisesRegex(RuntimeError, "ABI"):
                    qa.apply_qa_environment(root, {**env, **change})
                self.assertEqual(marker.read_bytes(), b"evidence")

    def test_existing_unattributed_cargo_outputs_are_neither_rewritten_nor_reclassified(self):
        import tempfile
        import docker_qa_target as qa

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            target = root / "verification" / "authoring-contracts" / "target"
            target.mkdir(parents=True)
            marker = target / "legacy"
            marker.write_bytes(b"evidence")
            env = dict(CARGO_HOME="/build/cargo", FULLMAG_TOOLCHAIN_IMAGE_ID="sha256:" + "a" * 64)
            with self.assertRaisesRegex(RuntimeError, "ABI pin"):
                qa.apply_qa_environment(root, env)
            self.assertEqual(list(target.iterdir()), [marker])
            self.assertEqual(marker.read_bytes(), b"evidence")

    @unittest.skipUnless(sys.platform == "linux", "the backend uses Linux flock")
    def test_ten_qa_commands_reuse_one_private_target_without_runtime_native_overrides(self):
        import json
        import os
        import subprocess
        import tempfile
        import docker_authoring_contract_checks as authoring

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            script = authoring.CHECK_SCRIPT.replace("pathlib.Path('/build')", f"pathlib.Path({directory!r})")
            script = script.replace("cwd='/opt/fullmag/source'", f"cwd={directory!r}")
            aliases = ("CARGO_TARGET_DIR", "FULLMAG_CARGO_TARGET_DIR", "CARGO_TARGET_ROOT",
                       "FULLMAG_CARGO_TARGET_ROOT", "CARGO_BUILD_TARGET_DIR", "CARGO_BUILD_BUILD_DIR")
            native = [f"FULLMAG_{name}_NATIVE_BUILD_ROOT" for name in ("FEM", "FDM", "POSTPROCESS")]
            env = dict(os.environ, CARGO_HOME="/build/cargo", FULLMAG_TOOLCHAIN_IMAGE_ID="sha256:" + "a" * 64)
            env.update({key: "/workspace/.fullmag-build/should-not-be-touched" for key in (*aliases, *native)})
            inspect = "import json, os; print(json.dumps({k:os.getenv(k) for k in " + repr((*aliases, *native, "TMPDIR")) + "}))"
            for attempt in range(10):
                result = subprocess.run(
                    [sys.executable, "-B", "-c", script, sys.executable, "-B", "-c", inspect],
                    text=True, capture_output=True, timeout=5, env=env,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                actual = json.loads(result.stdout)
                qa = root / "verification" / "authoring-contracts"
                for alias in aliases:
                    self.assertEqual(actual[alias], str(qa if alias.endswith("_ROOT") else qa / "target"), alias)
                self.assertTrue(all(actual[key] is None for key in native))
                self.assertEqual(actual["TMPDIR"], str(qa / "tmp"))
                self.assertTrue((qa / "target").is_dir())
                names = {path.relative_to(root) for path in root.rglob("*")}
                if attempt:
                    self.assertEqual(names, initial)
                else:
                    initial = names

    @unittest.skipUnless(sys.platform == "linux", "the backend uses Linux flock")
    def test_private_qa_never_writes_through_linked_components(self):
        import os
        import subprocess
        import tempfile
        import docker_authoring_contract_checks as authoring

        for component in ("verification", "verification/authoring-contracts",
                          "verification/authoring-contracts/tmp", "verification/authoring-contracts/target"):
            with self.subTest(component=component), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                outside = root / "outside"
                outside.mkdir()
                path = root / component
                path.parent.mkdir(parents=True, exist_ok=True)
                path.symlink_to(outside, target_is_directory=True)
                script = authoring.CHECK_SCRIPT.replace("pathlib.Path('/build')", f"pathlib.Path({directory!r})")
                script = script.replace("cwd='/opt/fullmag/source'", f"cwd={directory!r}")
                result = subprocess.run(
                    [sys.executable, "-B", "-c", script, sys.executable, "-B", "-c",
                     "from pathlib import Path; Path('executed').touch()"],
                    text=True, capture_output=True, timeout=5,
                    env=dict(os.environ, CARGO_HOME="/build/cargo", FULLMAG_TOOLCHAIN_IMAGE_ID="sha256:" + "a" * 64),
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse((root / "executed").exists())
                self.assertEqual(list(outside.iterdir()), [])

    @unittest.skipUnless(sys.platform == "linux", "the backend uses Linux flock")
    def test_authoring_verification_reports_a_busy_backend_without_running_the_command(self):
        import fcntl
        import subprocess
        import tempfile
        import docker_authoring_contract_checks as authoring

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            marker = root / "executed"
            script = authoring.CHECK_SCRIPT.replace("pathlib.Path('/build')", f"pathlib.Path({directory!r})")
            with (root / ".fullmag-backend-runtime.lock").open("xb") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                result = subprocess.run(
                    [sys.executable, "-B", "-c", script, sys.executable, "-B", "-c",
                     f"from pathlib import Path; Path({str(marker)!r}).touch()"],
                    text=True, capture_output=True, timeout=5,
                )
                self.assertEqual(result.returncode, 75, result.stderr)
                self.assertIn("backend build lock is busy", result.stderr)
                self.assertIn("no checks were run", result.stderr)
                self.assertFalse(marker.exists())
                self.assertFalse((root / "verification").exists())
                self.assertNotIn("Traceback", result.stderr)

    def test_woodpile_reports_keep_the_build_lock_failure_but_require_output_after_success(self):
        import subprocess
        import docker_authoring_contract_checks as authoring

        backend = {"Id": "a" * 64, "Image": "test", "State": {"Health": {"Status": "healthy"}, "StartedAt": "same"},
                   "Mounts": [{"Destination": path, "Type": "volume", "Name": "control", "RW": True,
                               "SubPath": "private/backend" if path == "/build" else ""}
                              for path in ("/build", "/opt/fullmag/control")]}
        for scope in ("woodpile-qualify-dense", "woodpile-convergence-cpu", "woodpile-r3-R1-rf"):
            for blocked in (True, False):
                with self.subTest(scope=scope, blocked=blocked):
                    control = mock.MagicMock(project="selected", volume="control", namespace="")
                    control.subpath.side_effect = lambda name: name
                    receipt = {}
                    control.operation.return_value.__enter__.return_value = {"root": "trial", "receipt": receipt}
                    result = subprocess.CompletedProcess([], 75 if blocked else 0, stdout=b"",
                                                         stderr=b"backend build lock is busy" if blocked else b"")
                    with mock.patch.object(authoring.codegen, "_running_service", return_value=("a"*12, backend)), \
                            mock.patch.object(authoring, "_source_hashes", return_value={}), \
                            mock.patch.object(authoring, "_fdm_cuda_build", return_value={}), \
                            mock.patch.object(authoring, "docker_capture", side_effect=lambda *a, **k: _completed_guest(result, a)):
                        code = authoring.run(control, Path("."), {}, scope=scope)
                    self.assertEqual(code, 75 if blocked else 1)
                    self.assertEqual(receipt["exit_code"], code)
                    self.assertEqual(receipt["state"], "failed-confirmed")
                    self.assertEqual(receipt["runtime_qualification"], "NOT VERIFIED")
                    if blocked:
                        self.assertEqual(receipt["blocked_command_index"], 0)
                        self.assertIn("Backend build lock busy", receipt["error"])
                    else:
                        self.assertNotIn("blocked_command_index", receipt)
                        self.assertIn("report", receipt["error"].lower())

    def test_quadratic_geometry_checks_require_real_gmsh_and_no_skips(self):
        import docker_authoring_contract_checks as authoring

        scope = 'woodpile-quadratic-geometry'
        commands = authoring.WOODPILE_COMMANDS[scope]
        self.assertEqual([cmd[-1] for cmd in commands], [
            'test_gmsh_quadratic.py', 'test_quadratic*.py', 'test_fem_geometry_order.py',
            'test_geometry_mesh_build.py',
        ])
        for cmd in commands:
            self.assertIn('FULLMAG_RUN_GMSH_TESTS=1', cmd)
            self.assertIn('unittest', cmd)
            self.assertNotIn('/root/.cargo/bin/cargo', cmd)
        real = b'test_real_occ_sphere_and_surrounding_air_share_curved_interface (fixture) ... ok\n'
        ok = b'Ran 1 test in 0.1s\n\nOK\n'
        skipped = b'Ran 2 tests in 0.1s\n\nOK (skipped=1)\n'
        for first, last, expected in ((real + ok, ok, 0), (ok, ok, 1),
                                      (real + skipped, ok, 1), (real + ok, skipped, 1)):
            with self.subTest(first=first, last=last):
                results = [subprocess.CompletedProcess([], 0, stdout=b'', stderr=err)
                           for err in (first, last, ok, ok)]
                self._check_authoring_scope(scope, results, expected, native=False)

    def test_quadratic_rust_checks_match_the_package_and_require_every_exact_case(self):
        import docker_authoring_contract_checks as authoring

        scope = 'woodpile-quadratic-geometry-rust'
        commands = authoring.WOODPILE_COMMANDS[scope]
        ir, runner, session, scene, plan, api, cli, fem_sys = commands
        self.assertIn('fullmag-fem-sys', fem_sys)
        self.assertIn('tests::frequency_domain_driven_response_solver_option_abi_fields_and_flags_layout', fem_sys)
        self.assertIn('fullmag-cli', cli)
        self.assertIn('fem-gpu', cli)
        self.assertIn('orchestrator::tests::mapped_p1_pg_bb_binds_nonuniform_state_to_driven_rf_without_sampled_initializer', cli)
        self.assertIn('fullmag-session', session)
        self.assertIn('fullmag-authoring', scene)
        self.assertIn('fullmag-plan', plan)
        self.assertIn('fullmag-api', api)
        self.assertIn('FULLMAG_RUNTIME_SERVICE_CONFIG', api)
        self.assertIn('fullmag-ir', ir)
        self.assertIn('fullmag-runner', runner)
        self.assertIn('fem-gpu', runner)
        self.assertIn('FULLMAG_FEM_LIB_DIR=/opt/fullmag/package/lib', runner)
        results = []
        for cmd in commands:
            self.assertIn('--locked', cmd)
            self.assertIn('--exact', cmd)
            cases = cmd[cmd.index('--nocapture') + 1:]
            self.assertTrue(cases)
            lines = ''.join(f'test {case} ... ok\n' for case in cases)
            summary = f'test result: ok. {len(cases)} passed; 0 failed; 0 ignored;\n'
            results.append(subprocess.CompletedProcess([], 0, stdout=(lines + summary).encode(), stderr=b''))
        self._check_authoring_scope(scope, results, 0, native=True)
        results[1].stdout = results[1].stdout.replace(
            b'runner_preparation_tracks_geometry_independently_of_field_order', b'other_test')
        self._check_authoring_scope(scope, results, 1, native=True)

    @unittest.skipUnless(sys.platform == "linux", "the DEV backend uses Linux env")
    def test_microlab_private_fixtures_do_not_inherit_the_live_session_acl_profile(self):
        result = subprocess.CompletedProcess([], 0, b"running 1 test\ntest result: ok. 1 passed\n", b"")
        receipt = self._check_authoring_scope("microlab-runner-contracts", [result], 0, native=False)
        command, = receipt["commands"]
        self.assertIn("microlab::", command)
        prefix = command[:command.index("/root/.cargo/bin/cargo")]
        profile = "FULLMAG_SESSION_STORAGE_PROFILE"
        # Probe only the command environment, without starting Cargo.
        with mock.patch.dict(os.environ, {profile: "linux-native-v1"}):
            observed = subprocess.check_output(
                [*prefix, sys.executable, "-B", "-c", f"import os; print(os.getenv('{profile}', 'private'))"],
                text=True, timeout=5,
            )
            self.assertEqual(observed.strip(), "private")
            self.assertEqual(os.environ[profile], "linux-native-v1")

    def _check_authoring_scope(self, scope, results, expected, *, native):
        import docker_authoring_contract_checks as authoring

        backend = {'Id': 'a' * 64, 'Image': 'test', 'State': {'Health': {'Status': 'healthy'}, 'StartedAt': 'same'},
                   'Mounts': [{'Destination': path, 'Type': 'volume', 'Name': 'control', 'RW': True,
                               'SubPath': 'private/backend' if path == '/build' else ''}
                              for path in ('/build', '/opt/fullmag/control')]}
        control = mock.MagicMock(project='selected', volume='control', namespace='')
        control.subpath.side_effect = lambda name: name
        receipt = {'attempt': 'a' * 32}
        control.operation.return_value.__enter__.return_value = {'root': 'trial', 'receipt': receipt}
        sequence = iter(results)
        with mock.patch.object(authoring.codegen, '_running_service', return_value=('a'*12, backend)), \
                mock.patch.object(authoring, '_source_hashes', return_value={}), \
                mock.patch.object(authoring, '_fdm_cuda_build', return_value={}) as package, \
                mock.patch.object(authoring, 'docker_capture', side_effect=lambda *a, **k: _completed_guest(next(sequence), a)) as capture, mock.patch('builtins.print'):
            self.assertEqual(authoring.run(control, Path('.'), {}, scope=scope), expected)
        if scope == 'microlab-runner-contracts' and sys.platform.startswith('linux'):
            self.assertEqual(receipt['host_observer'], authoring.microlab_observer())
            args = capture.call_args.args
            self.assertEqual(args[args.index(authoring.CHECK_SCRIPT) + 1:],
                             ('--microlab-attempt', receipt['attempt'], *receipt['commands'][0]))
        self.assertIn(backend["Id"], capture.call_args.args)
        self.assertEqual(package.call_args_list, [mock.call(backend["Id"], Path('.'), include_fem=True)] * (2 if native else 0))
        self.assertEqual(receipt['exit_code'], expected)
        self.assertEqual(receipt['runtime_qualification'], 'NOT VERIFIED')
        return receipt

    def test_microlab_cold_api_compile_has_a_longer_observation_budget(self):
        import docker_authoring_contract_checks as authoring

        scope = 'microlab-runner-contracts'
        result = subprocess.CompletedProcess([], 0, b"running 1 test\ntest result: ok. 1 passed\n", b"")
        command, = self._check_authoring_scope(scope, [result], 0, native=False)['commands']
        self.assertEqual(authoring._check_timeout(scope, command), 7200)
        self.assertEqual(authoring._check_timeout(scope, ('/usr/bin/env', 'python3')), 1800)
        self.assertEqual(authoring._check_timeout('authoring-contracts', command), 1800)

    def test_storage_integrity_rejects_filtered_out_or_ignored_required_tests(self):
        python = subprocess.CompletedProcess([], 0, b'', b'Ran 1 test in 1.0s\nOK\n')
        unrelated = subprocess.CompletedProcess([], 0, b'running 1 test\ntest unrelated ... ok\n'
                                               b'test result: ok. 1 passed; 0 failed; 0 ignored;\n', b'')
        receipt = self._check_authoring_scope('storage-integrity', [python, unrelated, unrelated], 1, native=False)
        self.assertIn('storage', receipt['error'])
        self.assertIn('terminal_observation::tests::', ' '.join(receipt['commands'][-1]))

    def test_storage_integrity_exercises_both_gpu_publication_contracts(self):
        import docker_authoring_contract_checks as authoring

        def passed(*names):
            out = ''.join(f'test {name} ... ok\n' for name in names)
            out += f'test result: ok. {len(names)} passed; 0 failed; 0 ignored;\n'
            return subprocess.CompletedProcess([], 0, out.encode(), b'')

        python = subprocess.CompletedProcess([], 0, b'', b'Ran 1 test in 1.0s\nOK\n')
        required = authoring.STORAGE_TESTS
        fem = 'frequency_response::accepted_artifacts::output_publication_tests::publishes_auto_gpu_cudss_with_native_solver_provenance'
        fdm = 'accepted_study_worker::completion_receipt_tests::fdm_gpu_charge_receipt_reopens_without_magnetic_steps'
        drain = 'entry::tests::terminal_pool_fence_requires_durable_host_inventory_release'
        session = 'writer::tests::terminal_observation_requires_released_writer_without_rewriting_owner'
        self.assertIn(drain, required['fullmag-api'])
        self.assertIn(session, required['fullmag-session'])
        self.assertIn(fem, required['fullmag-runner'])
        self.assertIn(fdm, required['fullmag-api'])
        worker = 'worker_startup_gate::tests::runtime_children_reject_mixed_source_capsules'
        fields = 'router_v2::handlers::data::fields::tests::fdm_gpu_charge_zarr_resolves_saved_fields_after_solve'
        cudss = 'frequency_response::accepted_artifacts::output_publication_tests::rejects_cudss_point_and_sweep_provenance_drift'
        self.assertIn(worker, required['fullmag-api'])
        self.assertIn(fields, required['fullmag-api'])
        self.assertIn(cudss, required['fullmag-runner'])
        cpu = ('frequency_response::accepted_artifacts::output_publication_tests::'
               'open_cpu_labels_are_resolved_from_the_drive_without_replacing_phase')
        self.assertIn(cpu, required['fullmag-runner'])
        for missing in (None, fem, fdm, worker, fields, cudss, cpu, drain, session):
            with self.subTest(missing=missing):
                results = [python] + [passed(*(n for n in required[crate] if n != missing))
                                      for crate in ('fullmag-session', 'fullmag-runner', 'fullmag-api')]
                receipt = self._check_authoring_scope('storage-integrity', results, int(missing is not None), native=False)
                for command in receipt['commands'][1:]:
                    self.assertIn('--exact', command)
                    crate = command[command.index('-p') + 1]
                    if crate == 'fullmag-api':
                        self.assertIn('fullmag-runtime-service', command)
                    self.assertEqual(command[command.index('--exact') + 1:], list(required[crate]))
                if missing:
                    self.assertIn('Required storage', receipt['error'])

    def test_storage_integrity_only_extends_the_budget_for_cold_cargo_checks(self):
        import docker_authoring_contract_checks as authoring

        scope = 'storage-integrity'
        cargo = ('/usr/bin/env', '/root/.cargo/bin/cargo', 'test', '--bin', 'fullmag-api')
        self.assertEqual(authoring._check_timeout(scope, cargo), 7200)
        self.assertEqual(authoring._check_timeout(scope, ('/usr/bin/env', 'python3')), 1800)

    def test_static_probe_cold_compile_budget_only_applies_to_its_cargo_commands(self):
        import docker_authoring_contract_checks as authoring

        for command in authoring._static_probe_tests():
            with self.subTest(command=command[-1]):
                cargo = '/root/.cargo/bin/cargo' in command
                self.assertEqual(authoring._check_timeout('static-field-probes', command),
                                 7200 if cargo else 1800)
                self.assertEqual(authoring._check_timeout('authoring-contracts', command), 1800)

    def test_static_probe_runs_both_generated_worker_variants_against_the_admitted_core(self):
        import docker_authoring_contract_checks as authoring

        worker = [command for command in authoring._static_probe_tests() if 'unittest' in command]
        self.assertEqual(len(worker), 2)
        for lane, command in zip(('fdm_cpu', 'fdm_gpu'), worker):
            self.assertIn(f'FULLMAG_TEST_STATIC_PROBE_LANE={lane}', command)
            self.assertIn('PYTHONPATH=/opt/fullmag/package:/opt/fullmag/source/packages/fullmag-py/src', command)
            self.assertIn('testlab.workers.solver.test.verify_studies.NativeStudyTests.test_static_demag_cube',
                          command)

    def test_static_probes_bind_both_solver_libraries_and_reject_a_stale_fem_soname(self):
        from unittest.mock import patch
        import docker_authoring_contract_checks as authoring

        digests = {f'lib/libfullmag_{backend}.so{suffix}': char * 64
                   for backend, char in [('fdm', 'a'), ('fem', 'b')] for suffix in ('', '.0')}
        digests['_fullmag_core.so'] = 'e' * 64
        receipt = {'artifacts': [{'path': name, 'sha256': sha} for name, sha in digests.items()]}
        package = {'commit': 'b' * 40, 'snapshot': 'c' * 64, 'worktree_state': 'clean'}
        with patch.object(authoring.codegen, '_backend_documents', return_value=(receipt, {}, 'd'*64, '')), \
                patch.object(authoring.codegen, '_validate_backend', return_value=(package, '', '')), \
                patch.object(authoring.codegen, '_probe_source', return_value=({}, '')), \
                patch.object(authoring.codegen, '_source_matches', return_value=True), \
                patch.object(authoring, 'git', return_value=package['commit']), \
                patch.object(authoring, 'docker_capture') as capture:
            for stale in (None, 'lib/libfullmag_fem.so.0', '_fullmag_core.so'):
                actual = digests if not stale else {**digests, stale: 'f' * 64}
                capture.return_value.stdout = ''.join(
                    f'{sha}  /opt/fullmag/package/{name}\n' for name, sha in actual.items()
                ).encode()
                if stale:
                    with self.assertRaisesRegex(authoring.BuildControlError, 'SONAME'):
                        authoring._fdm_cuda_build('backend', Path('src'), include_fem=True)
                else:
                    binding = authoring._fdm_cuda_build('backend', Path('src'), include_fem=True)
                    self.assertEqual(binding['fem_library_sha256'], 'b' * 64)
                    self.assertEqual(binding['python_core_sha256'], 'e' * 64)

    def test_requires_matching_link_and_runtime_libraries(self):
        from unittest.mock import patch
        import docker_authoring_contract_checks as authoring

        names = ('lib/libfullmag_fdm.so', 'lib/libfullmag_fdm.so.0')
        expected = 'a' * 64
        receipt = {'artifacts': [{'path': name, 'sha256': expected} for name in names]}
        package = {'commit': 'b' * 40, 'snapshot': 'c' * 64, 'worktree_state': 'clean'}
        with patch.object(authoring.codegen, '_backend_documents', return_value=(receipt, {}, 'd'*64, '')), \
                patch.object(authoring.codegen, '_validate_backend', return_value=(package, '', '')), \
                patch.object(authoring.codegen, '_probe_source', return_value=({}, '')), \
                patch.object(authoring.codegen, '_source_matches', return_value=True), \
                patch.object(authoring, 'git', return_value=package['commit']), \
                patch.object(authoring, 'docker_capture') as capture:
            for runtime_hash in (expected, 'f' * 64):
                capture.return_value.stdout = ''.join(
                    f'{digest}  /opt/fullmag/package/{name}\n'
                    for name, digest in zip(names, (expected, runtime_hash))
                ).encode()
                if runtime_hash == expected:
                    self.assertEqual(authoring._fdm_cuda_build('backend', Path('src'))['fdm_library_sha256'], expected)
                else:
                    with self.assertRaisesRegex(authoring.BuildControlError, 'SONAME'):
                        authoring._fdm_cuda_build('backend', Path('src'))


def valid_result():
    return {
        'exit_code': 0, 'source_inputs_stable': True,
        'source_mount_readonly': True, 'control_mount_writable': True,
        'tmpdir': '/control/verification/offline-check-tmp', 'stdout': '', 'stderr': '',
        'source_files': {'/opt/fullmag/source/scripts/' + name + '.py': 'a' * 64
                         for name in ('test_fixture', 'docker_build_control', 'docker_volume_dev', 'docker_volume_activate',
                                      'docker_volume_stop_failed',
                                      'docker_volume_checks', 'docker_shared_build_storage',
                                      'docker_backend_volume_cache', 'docker_volume_cache_maintenance',
                                      'docker_cache_retirement', 'docker_worktree_finish')},
    }


class OfflineCertificateTests(unittest.TestCase):
    def test_accepts_complete_certificate_and_preserves_failed_test_exit(self):
        result = valid_result()
        self.assertIs(checks._validate_offline_result(result, ['test_fixture']), result)
        result['exit_code'] = 1
        self.assertEqual(checks._validate_offline_result(result, ['test_fixture'])['exit_code'], 1)

    def test_selected_optional_implementation_cannot_be_omitted(self):
        for optional in checks.OPTIONAL_IMPLEMENTATIONS:
            result = valid_result()
            required = (*checks.BASE_IMPLEMENTATIONS, optional)
            with self.subTest(implementation=optional):
                with self.assertRaises(checks.BuildControlError):
                    checks._validate_offline_result(result, ['test_fixture'], implementations=required)
                result['source_files']['/opt/fullmag/source/scripts/' + optional + '.py'] = 'b' * 64
                self.assertIs(checks._validate_offline_result(result, ['test_fixture'], implementations=required), result)

    def test_partial_malformed_or_false_certificate_cannot_pass(self):
        variants = [None, [], {'exit_code': 0}]
        for key in valid_result():
            missing = valid_result()
            missing.pop(key)
            variants.append(missing)
        for flag in ('source_inputs_stable', 'source_mount_readonly', 'control_mount_writable'):
            for value in (False, None, 1, 'true'):
                bad = valid_result()
                bad[flag] = value
                variants.append(bad)
        for code in (False, '0', None, 256):
            bad = valid_result()
            bad['exit_code'] = code
            variants.append(bad)
        for value in variants:
            with self.subTest(value=value):
                with self.assertRaises(checks.BuildControlError):
                    checks._validate_offline_result(value, ['test_fixture'])

    def test_unbound_or_malformed_source_map_cannot_pass(self):
        bad_maps = [{}, {'/tmp/test_fixture.py': 'a' * 64},
                    {'/opt/fullmag/source/scripts/../test_fixture.py': 'a' * 64},
                    {'/opt/fullmag/source/scripts/test_fixture.py': 'not-a-digest'}]
        for files in bad_maps:
            bad = valid_result()
            bad['source_files'] = files
            with self.subTest(files=files), self.assertRaises(checks.BuildControlError):
                checks._validate_offline_result(bad, ['test_fixture'])
        for name in valid_result()['source_files']:
            bad = valid_result()
            bad['source_files'].pop(name)
            with self.subTest(missing_source=name), self.assertRaises(checks.BuildControlError):
                checks._validate_offline_result(bad, ['test_fixture'])
        bad = valid_result()
        bad['compose_project'] = 'foreign'
        with self.assertRaises(checks.BuildControlError):
            checks._validate_offline_result(bad, ['test_fixture'])


import copy
import json
import os
import shutil
import subprocess
import tempfile
from types import SimpleNamespace
from unittest import mock
import docker_dev_codegen as codegen


class InterpretedAdmissionTests(unittest.TestCase):
    def setUp(self):
        from contextlib import ExitStack
        self.stack = ExitStack()
        self.addCleanup(self.stack.close)
        self.control = mock.MagicMock(project='group', volume='private', namespace='')
        self.control.identity = {'worktree_id': 'selected'}
        self.op = {'receipt': {}, 'root': 'verification/attempts/trial', 'daemon_pending': False}
        self.control.operation.return_value.__enter__.return_value = self.op
        self.backend = {'Id': 'c'*64, 'Image': 'sha256:' + 'd'*64,
                        'Config': {'Labels': {'org.fullmag.source.worktree-id': 'selected'}},
                        'State': {'Running': True}}
        self.args = SimpleNamespace(offline=False, modules=None, initial_attempt=None, scope='frontend-tools')
        self.capture = self.stack.enter_context(mock.patch.object(checks, 'docker_capture'))
        self.stack.enter_context(mock.patch.object(codegen, '_inspect', return_value=self.backend))
        self.mounts = self.stack.enter_context(mock.patch('docker_qa_target.admit_backend_mounts'))
        self.stack.enter_context(mock.patch('builtins.print'))
        self.ps = subprocess.CompletedProcess([], 0, self.backend['Id'].encode(), b'')

    def run_checks(self):
        return checks._run_interpreted(self.control, Path('.'), self.control.identity, self.args, None)

    def check_guest_dispatch(self, *args, **kwargs):
        if args[0] == 'ps':
            return self.ps
        script = args.index('/usr/local/bin/python3') + 3
        with mock.patch.object(Path, 'mkdir'), mock.patch.object(
                sys, 'argv', ['-c', *args[script + 1:]]), mock.patch.object(
                subprocess, 'call', return_value=0) as call, self.assertRaises(SystemExit) as exit:
            exec(args[script], {})
        self.assertEqual(exit.exception.code, 0)
        if self.args.scope in checks.STORAGE_CHECKS:
            call.assert_called_once()
            self.assertEqual(tuple(call.call_args.args[0][4:]), checks.STORAGE_CHECKS[self.args.scope])
        else:
            self.assertEqual(call.call_count, 2 if self.args.scope == 'all' else 1)
            if self.args.scope == 'all':
                command = call.call_args_list[0].args[0]
                self.assertEqual(command[2:4], ['-m', 'docker_fixture_tests'])
                for module in checks.STORAGE_CHECKS['storage-lifecycle']:
                    self.assertEqual(command.count(module), 1, module)
            self.assertIn('verify_accepted_source_scene_capture.py', call.call_args.args[0][2])
        return _completed_guest(subprocess.CompletedProcess([], 0, b'', b'ok'), args)

    def test_interpreted_defaults_use_no_host_checkout_or_live_process_receipt(self):
        import docker_fixture_tests
        import docker_dev_host as host
        import docker_startup_script as startup
        old_paths = startup.DEFAULT_BACKEND_RECEIPT_PATHS
        root = host.main_checkout_root
        with mock.patch.dict(os.environ, {}, clear=True), docker_fixture_tests.isolated_defaults():
            checkout = host.main_checkout_root()
            self.assertTrue(checkout.is_dir())
            self.assertIsNone(host.container_settings()["FULLMAG_CONTAINER_ENGINE"])
            self.assertIsNone(startup._expected_api_instance_id())
            self.assertFalse(startup._backend_receipt_candidate_paths())
            os.environ["FULLMAG_CONTAINER_ENGINE"] = "podman"
            os.environ["FULLMAG_BACKEND_RECEIPT_PATH"] = str(checkout / "process-tree.json")
            self.assertEqual(host.container_settings()["FULLMAG_CONTAINER_ENGINE"], "podman")
            self.assertEqual(startup._backend_receipt_candidate_paths(), [checkout / "process-tree.json"])
        self.assertIs(host.main_checkout_root, root)
        self.assertIs(startup.DEFAULT_BACKEND_RECEIPT_PATHS, old_paths)
        self.assertFalse(checkout.exists())

    def test_storage_scopes_match_executed_modules_and_preserve_distinct_receipts(self):
        names = [f'storage-p{i}' for i in range(5)]
        all_names = [name for scope in names for name in checks.STORAGE_CHECKS[scope]]
        self.assertEqual(len(set(all_names)), len(all_names))
        self.assertEqual(tuple(all_names), checks.STORAGE_CHECKS['storage-lifecycle'])
        self.assertIn('test_podman_admission', checks.STORAGE_CHECKS['storage-p3'])
        self.assertIn('test_docker_dev_group_budget', checks.STORAGE_CHECKS['storage-p3'])
        self.assertIn('test_docker_storage_writers', checks.STORAGE_CHECKS['storage-p4'])
        for name in all_names:
            self.assertTrue(Path(__file__).with_name(name + '.py').is_file(), name)

        self.capture.side_effect = self.check_guest_dispatch
        for scope in [*names, 'storage-lifecycle']:
            self.args.scope = scope
            with self.subTest(scope=scope):
                self.assertEqual(self.run_checks(), 0)
                self.assertEqual(self.control.write.call_args.args[0], f'verification/interpreted-{scope}-checks.json')

    def test_all_has_each_contract_once_and_source_capture_stays_separate(self):
        self.capture.side_effect = self.check_guest_dispatch
        for scope in ('all', 'source-capture'):
            self.args.scope = scope
            with self.subTest(scope=scope):
                self.assertEqual(self.run_checks(), 0)

    def test_denial_precedes_service_selection_and_offline_helper(self):
        self.control.operation.side_effect = checks.BuildControlError('no space')
        for offline in (False, True):
            self.args.offline = offline
            with self.assertRaisesRegex(checks.BuildControlError, 'no space'):
                self.run_checks()
            self.assertEqual(self.control.operation.call_args.args[0], 'verification')
            self.capture.assert_not_called()

    def test_live_confirmation_precedes_release_even_for_nonzero_exit(self):
        def dispatch(*args, **kwargs):
            if args[0] == 'ps':
                return self.ps
            self.assertTrue(self.op['daemon_pending'])
            self.mounts.assert_called_once_with(self.backend, self.control)
            return _completed_guest(subprocess.CompletedProcess([], 4, b'', b'failure'), args)
        self.capture.side_effect = dispatch
        self.assertEqual(self.run_checks(), 4)
        self.assertFalse(self.op['daemon_pending'])
        self.assertEqual(self.op['receipt']['state'], 'failed-confirmed')
        self.assertEqual(self.op['receipt']['backend_container_id'], self.backend['Id'])
        self.assertEqual(self.control.write.call_args.args[1]['stderr'], 'failure')

    def test_live_client_exit_is_not_a_witness(self):
        self.capture.side_effect = [self.ps, subprocess.CompletedProcess([], 0, b'', b'')]
        with self.assertRaises(checks.ControlOutcomeUnknown):
            self.run_checks()
        self.assertTrue(self.op['daemon_pending'])

    def offline_helper(self, dispatch):
        self.backend['State']['Running'] = False
        self.args.offline, self.args.modules = True, ['test_fixture']
        self.capture.side_effect = [self.ps, subprocess.CompletedProcess(
            [], 0, json.dumps([{'Id': self.backend['Image']}]).encode(), b'')]
        probe = mock.Mock(volume='private', namespace='')
        probe.helper_args.return_value = ['--memory', '64m', '--entrypoint', 'bash']
        self.stack.enter_context(mock.patch.object(checks, 'validate_source_labels'))
        self.stack.enter_context(mock.patch.object(checks, 'BuildControl', return_value=probe))
        self.stack.enter_context(mock.patch.object(checks, 'bounded_capture', side_effect=dispatch))
        return probe

    def test_offline_confirmed_verdict_releases_the_grant(self):
        def dispatch(*args, **kwargs):
            self.assertTrue(self.op['daemon_pending'])
            command = checks.shlex.split(probe.helper_args.call_args.args[0])
            return _completed_guest(subprocess.CompletedProcess([], 0, json.dumps(valid_result()).encode(), b''), command)
        probe = self.offline_helper(dispatch)
        with mock.patch.object(checks, 'OPTIONAL_IMPLEMENTATIONS', ()), mock.patch.object(checks, 'mirror_console'):
            self.assertEqual(self.run_checks(), 0)
        self.assertFalse(self.op['daemon_pending'])
        self.assertEqual(self.op['receipt']['state'], 'succeeded')

    def test_offline_client_exit_is_not_a_witness(self):
        self.offline_helper([subprocess.CompletedProcess([], 1, b'', b'disconnected')])
        with self.assertRaises(checks.ControlOutcomeUnknown):
            self.run_checks()
        self.assertTrue(self.op['daemon_pending'])
        self.assertEqual(self.control.write.call_args.args[1]['state'], 'outcome-unknown-resources-retained')


class OfflineHostTests(unittest.TestCase):
    def test_offline_linux_uses_the_host_adapter_before_inspecting_the_group(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory).resolve()
            with mock.patch.object(checks.sys, 'platform', 'linux'), \
                 mock.patch.object(checks.sys, 'argv', ['checks', '--source-root', str(source),
                     '--offline', '--modules', 'test_docker_volume_receipts']), \
                 mock.patch.object(checks, 'require_host') as host, \
                 mock.patch.object(checks.storage, 'resolve_layout', side_effect=RuntimeError('selected group')):
                with self.assertRaisesRegex(RuntimeError, 'selected group'):
                    checks.main()
            host.assert_called_once_with()

    def test_unsupported_host_is_rejected_before_storage_or_docker(self):
        with mock.patch.object(checks.sys, 'argv', ['checks', '--source-root', '/selected',
                 '--offline', '--modules', 'test_docker_volume_receipts']), \
             mock.patch.object(checks, 'require_host', side_effect=ValueError('unsupported host')), \
             mock.patch.object(checks.storage, 'resolve_layout') as resolve, \
             mock.patch.object(checks, 'docker_capture') as docker:
            with self.assertRaisesRegex(ValueError, 'unsupported host'):
                checks.main()
        resolve.assert_not_called()
        docker.assert_not_called()


class FrontendImportCheckTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        paths = (*checks.IMPORT_FILES, *checks.WOODPILE_FILES, *checks.MATERIAL_FILES, *checks.STL_FILES, *checks.ANTENNA_FILES, *checks.VISUALIZATION_FILES, *checks.FIELD_MAP_FILES, *checks.AIRBOX_FILES, *checks.CAMERA_FILES, *checks.TELEMETRY_FILES, 'scripts/typecheck-control-room.mjs', 'tsconfig.typecheck.json',
                 'tsconfig.json', 'next.config.ts', 'next.config.test.ts', 'vitest.config.ts', 'eslint.config.mjs', 'package.json',
                 'src/kernel/api/generated/openapi-v2.json', 'src/kernel/api/generated/openapi-v2-types.ts',
                 'src/kernel/api/generated/openapi-v2-client.ts', 'src/kernel/api/generated/openapi-v2-paths.ts')
        for path in paths:
            target = self.root / 'apps/control-room' / path
            target.parent.mkdir(parents=True, exist_ok=True); target.write_text('fixture')
        self.control = mock.Mock(project='fullmag-selected')
        self.control.volume = "group"
        self.control.helper_args.side_effect = lambda script: [script]
        self.admission = mock.patch.object(checks, "bounded_capture",
                                           return_value=subprocess.CompletedProcess([], 0, b"", b"")).start()
        self.host_lock = mock.patch.object(checks.storage, "build_lock").start()
        self.documents = {name: {'Id': name+'-exact-id', 'Image': 'sha256:image',
            'Config': {'Image': 'immutable-image', 'Env':['FULLMAG_FRONTEND_HOST_PORT=3202']}, 'State': {'Running': True, 'StartedAt': 'exact-start',
            'Health': {'Status': 'healthy'}}} for name in ('backend', 'frontend')}
        self.running = mock.patch.object(codegen, '_running_service', side_effect=lambda project,name,*args: (name,self.documents[name])).start()
        self.volumes = mock.patch.object(codegen, '_inspect_technical_volumes', return_value={'volume': 'same'}).start()
        self.execute = mock.patch.object(codegen, '_run_frontend', return_value=(b'pass', b'')).start()
        self.head = mock.patch.object(checks.storage, 'git', return_value='a'*40).start()
        import docker_development_inputs as frontend_inputs
        self.metadata = mock.patch.object(frontend_inputs, 'describe', return_value={'files': []}).start()
        self.view = mock.patch.object(frontend_inputs, 'frontend_view', return_value={'files': []}).start()
        self.addCleanup(mock.patch.stopall)

    def run_checks(self, scope='frontend-import', identity=None):
        result = checks.frontend_import_checks(self.control, self.root,
            identity or {'worktree_id': 'selected'}, scope=scope)
        return result, self.control.write.call_args.args[1]

    def test_podman_frontend_interruption_before_first_service_keeps_the_exact_grant(self):
        import docker_engine_inventory as engine
        import docker_disk_budget as disk
        import podman_admission as admission

        gib = 1024**3
        terminals = {}
        domain = disk.Domain(
            "podman", "store", "device", disk.Policy(*[200 * gib] * 4, 32 * gib, 2 * gib, 1, gib),
            lambda: disk.Capacity(128 * gib, 2000000, disk.PeakBytes(0), "single-domain",
                                  True, True, terminals=terminals),
            journal_root=self.root, journal_identity=admission.identity(self.root))
        binding = mock.Mock(engine="podman", store_sha256="b" * 64)
        durable = {}
        self.control.write.side_effect = lambda path, record: durable.update({path: dict(record)})
        self.control.read.side_effect = lambda path, optional=False: durable.get(path)
        self.running.side_effect = KeyboardInterrupt
        with (mock.patch.object(engine, "current_engine", return_value=binding),
              mock.patch.object(admission, "coordinator", return_value=(domain, terminals))):
            with self.assertRaises(KeyboardInterrupt):
                self.run_checks("frontend-stl")
            self.execute.assert_not_called()
            self.assertIn(checks.FRONTEND_DISK_REF, durable)
            ref = durable[checks.FRONTEND_DISK_REF]
            receipt = durable[ref["receipt_path"]]
            self.assertEqual(receipt["state"], "running")
            self.assertIs(receipt["disk_dispatch_confirmed"], False)
            self.assertEqual(ref["attempt"], receipt["disk_reservation"]["attempt"]["attempt_id"])
            self.assertEqual(receipt["disk_reservation"], disk.pending_for(
                domain, self.control.project, binding.store_sha256)[0][0])
            with self.assertRaisesRegex(checks.BuildControlError, "Frontend disk receipt differs"):
                checks._frontend_accounting(self.control, binding)
            self.assertEqual(disk.inspect_budget(domain)["outstanding_bytes"], 12 * gib)

    def test_podman_frontend_checks_reserve_before_exec_and_keep_unknown_grant(self):
        import docker_engine_inventory as engine
        import docker_disk_budget as disk
        import podman_admission as admission

        gib = 1024**3
        terminal = {}
        free = 38
        domain = disk.Domain(
            "podman", "store", "device", disk.Policy(*[200 * gib] * 4, 32 * gib, 2 * gib, 1, gib),
            lambda: disk.Capacity(free * gib, 2000000, disk.PeakBytes(0), "single-domain",
                                  True, True, terminals=terminal),
            journal_root=self.root, journal_identity=admission.identity(self.root))
        binding = mock.Mock(engine="podman", store_sha256="b" * 64)
        with mock.patch.object(engine, "current_engine", return_value=binding), \
                mock.patch.object(admission, "coordinator", return_value=(domain, terminal)), \
                mock.patch.object(admission.time, "sleep", side_effect=disk.BudgetError("denied")):
            self.assertEqual(self.run_checks()[0], 1)
            self.execute.assert_not_called()
            free = 128
            calls = []
            def execute(*args, **kwargs):
                calls.append(disk.inspect_budget(domain)["outstanding_bytes"])
                return b"ok", b""
            self.execute.side_effect = execute
            self.assertEqual(self.run_checks()[0], 0)
            self.assertTrue(calls and set(calls) == {12 * gib})
            self.assertEqual(disk.inspect_budget(domain)["outstanding_bytes"], 0)
            durable = {}
            self.control.write.side_effect = lambda path, record: durable.update({path: dict(record)})
            self.control.read.side_effect = lambda path, optional=False: durable.get(path)
            with mock.patch.object(admission, "finish", side_effect=OSError("lost after durable close")):
                with self.assertRaisesRegex(OSError, "durable close"):
                    self.run_checks()
            self.assertEqual(disk.inspect_budget(domain)["outstanding_bytes"], 12 * gib)
            with mock.patch.object(admission, "coordinator", side_effect=OSError("temporarily unavailable")):
                self.assertEqual(self.run_checks()[0], 1)
            self.assertEqual(disk.inspect_budget(domain)["outstanding_bytes"], 12 * gib)
            self.assertEqual(self.run_checks()[0], 0)
            self.assertEqual(disk.inspect_budget(domain)["outstanding_bytes"], 0)
            # Pre-upgrade references only pointed to a mutable scope receipt.
            with mock.patch.object(admission, "finish", side_effect=OSError("interrupted settlement")):
                with self.assertRaisesRegex(OSError, "interrupted settlement"):
                    self.run_checks("frontend-antenna")
            legacy = durable[checks.FRONTEND_DISK_REF]["marker"]
            durable[checks.FRONTEND_DISK_REF] = legacy
            old = dict(durable[legacy["receipt_path"]])
            with mock.patch.object(admission, "coordinator", side_effect=OSError("unavailable")):
                code, failed = self.run_checks("frontend-antenna")
                self.assertEqual(code, 1)
                self.assertEqual(durable[legacy["receipt_path"]], old)
                self.assertIn("frontend-admission-failure.json", self.control.write.call_args.args[0])
                self.assertIn("frontend-admission-failure.json", self.control.helper_args.call_args.args[0])
            self.assertEqual(self.run_checks("frontend-antenna")[0], 0)
            self.assertEqual(disk.inspect_budget(domain)["outstanding_bytes"], 0)
            self.execute.side_effect = OSError("pipe")
            status, failed = self.run_checks("frontend-stl")
            self.assertEqual(status, 2)
            self.assertEqual(disk.inspect_budget(domain)["outstanding_bytes"], 12 * gib)
            self.assertEqual(failed["disk_reservation"]["attempt"]["attempt_id"], failed["attempt"])

    def test_all_frontend_histories_share_a_bound_and_a_durable_close_fence(self):
        self.assertEqual(set(checks.FRONTEND_HISTORY_SCOPES), {"frontend-woodpile", "frontend-stl",
            "frontend-bdmm", "frontend-materials", "frontend-materials-full", "frontend-microlab-profile",
            "frontend-fmr", "frontend-magnetic-textures", "frontend-analyze"})
        self.admission.return_value = subprocess.CompletedProcess([], 1, b"", b"verification capacity")
        for scope in checks.FRONTEND_HISTORY_SCOPES:
            with self.subTest(scope=scope), self.assertRaisesRegex(checks.BuildControlError, "capacity"):
                self.run_checks(scope)
        self.running.assert_not_called()
        self.execute.assert_not_called()
        self.control.write.assert_not_called()

    def test_unknown_frontend_execution_never_releases_the_close_fence(self):
        self.execute.side_effect = codegen.CodegenError("lost client", reconciliation_required=True)
        result, receipt = self.run_checks("frontend-woodpile")
        self.assertEqual(result, 2)
        self.assertEqual(receipt["state"], "outcome-unknown")
        self.assertEqual(self.admission.call_count, 1)
        lease = json.loads(self.admission.call_args.kwargs["data"])
        self.assertEqual(lease["receipt_path"], receipt["receipt_path"])
        self.assertEqual(lease["attempt"], receipt["attempt"])

    def test_frontend_receipts_bound_stream_capacity_before_the_next_command(self):
        with mock.patch.object(checks, "MAX_LOG_BYTES", checks.FRONTEND_LOG_RESERVE):
            result, receipt = self.run_checks("frontend-stl")
        self.assertEqual(result, 1)
        self.assertIn("log budget", receipt["error"])
        self.assertEqual(len(receipt["commands"]), 1)
        self.assertEqual(receipt["log_bytes"], 4)
        self.assertEqual(self.execute.call_count, 1)
        self.assertTrue(self.execute.call_args.kwargs["confirm_exit"])

    def test_frontend_exception_during_exec_is_preserved_as_unknown(self):
        self.execute.side_effect = OSError("pipe")
        result, receipt = self.run_checks("frontend-stl")
        self.assertEqual(result, 2)
        self.assertEqual(receipt["state"], "outcome-unknown")
        self.assertEqual(self.admission.call_count, 1)

    @unittest.skipUnless(sys.platform == "linux", "the helper uses Linux flock and coreutils")
    def test_frontend_fence_scripts_allow_backend_compile_but_refuse_stale_proof_links_and_overflow(self):
        self.assertEqual(self.run_checks("frontend-woodpile")[0], 0)
        self.assertEqual(self.admission.call_count, 2)
        acquire, release = self.admission.call_args_list
        marker = self.root / "verification/frontend-active.json"
        path, receipt = self.control.write.call_args.args
        def invoke(call):
            cmd = call.args[0][0].replace("/control", str(self.root))
            return subprocess.run(["bash", "-euo", "pipefail", "-c", cmd],
                                  input=call.kwargs["data"], capture_output=True, timeout=5)
        (self.root / "active").write_text("backend-compile")
        self.assertEqual(invoke(acquire).returncode, 0)
        self.assertEqual(marker.read_bytes(), acquire.kwargs["data"])
        self.assertNotEqual(invoke(acquire).returncode, 0)
        (self.root / path).write_text("{}")
        self.assertNotEqual(invoke(release).returncode, 0)
        self.assertTrue(marker.exists())
        (self.root / path).write_bytes(checks.canonical(receipt) + b"\n")
        self.assertEqual(invoke(release).returncode, 0)
        self.assertFalse(marker.exists())
        parent = self.root / "verification/frontend-stl-checks"
        parent.mkdir()
        (parent / "attempts").symlink_to(self.root, target_is_directory=True)
        self.assertNotEqual(invoke(acquire).returncode, 0)
        (parent / "attempts").unlink()
        for i in range(checks.MAX_VERIFICATION_ATTEMPTS):
            (parent / "attempts" / f"{i:032x}").mkdir(parents=True)
        result = invoke(acquire)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"capacity", result.stderr)
        self.assertFalse(marker.exists())

    def test_woodpile_source_checks_during_compile_are_not_api_evidence(self):
        self.documents["backend"]["State"]["Health"]["Status"] = "starting"
        code, proof = self.run_checks("frontend-woodpile")
        self.assertEqual(code, 0)
        self.assertEqual(proof["runtime_qualification"], "NOT VERIFIED")
        self.assertEqual(proof["services_before"], proof["services_after"])
        self.assertEqual([item["name"] for item in proof["commands"]],
                         ["prepare", "typecheck", "vitest", "eslint", "react-doctor"])
        for role, health in (("backend", "unhealthy"), ("frontend", "starting")):
            self.documents["backend"]["State"]["Health"]["Status"] = "starting"
            self.documents[role]["State"]["Health"]["Status"] = health
            code, proof = self.run_checks("frontend-woodpile")
            self.assertNotEqual(code, 0)
            self.assertEqual(proof["commands"], [])

    def test_material_full_gate_is_fixed_bounded_and_preserves_each_attempt(self):
        result, first = self.run_checks('frontend-materials-full')
        self.assertEqual(result, 0)
        commands = [item['arguments'] for item in first['commands']]
        self.assertEqual([item['name'] for item in first['commands']],
                         ['prepare', 'typecheck', 'lint', 'vitest-full', 'architecture', 'api-hygiene'])
        self.assertIn('typecheck', commands[1])
        self.assertIn('lint', commands[2])
        self.assertEqual(commands[3][-2:], ['--pool=threads', '--maxWorkers=2'])
        self.assertEqual([call.kwargs['timeout'] for call in self.execute.call_args_list],
                         [600, 600, 1800, 1800, 600, 600])
        self.assertTrue(set(checks.MATERIAL_FILES) <= set(first['selected_frontend_input_hashes']))
        result, second = self.run_checks('frontend-materials-full')
        self.assertEqual(result, 0)
        self.assertNotEqual(first['receipt_path'], second['receipt_path'])
        self.assertTrue(first['receipt_path'].startswith('verification/frontend-materials-full-checks/attempts/'))
        self.documents['backend']['State']['Health']['Status'] = 'starting'
        result, blocked = self.run_checks('frontend-materials-full')
        self.assertNotEqual(result, 0)
        self.assertEqual(blocked['commands'], [])

    def test_stl_retry_preserves_failed_attempt_receipt_and_logs(self):
        self.execute.side_effect = [
            (b'pass', b''), (b'pass', b''), (b'pass', b''),
            codegen.CodegenError('failed test', exit_code=1, stdout=b'first failure'),
            (b'pass', b''),
        ]
        failed_code, failed = self.run_checks('frontend-stl')
        first_root = self.control.write.call_args.args[0].removesuffix('/receipt.json')
        self.assertEqual(failed_code, 1)
        self.assertEqual(failed['state'], 'failed')
        first_logs = {call.args[0] for call in self.control.write_bytes.call_args_list}
        self.execute.side_effect = None
        self.control.write_bytes.reset_mock()
        passed_code, passed = self.run_checks('frontend-stl')
        second_root = self.control.write.call_args.args[0].removesuffix('/receipt.json')
        second_logs = {call.args[0] for call in self.control.write_bytes.call_args_list}
        self.assertEqual(passed_code, 0)
        self.assertEqual(passed['state'], 'succeeded')
        self.assertNotEqual(first_root, second_root)
        self.assertTrue(all(path.startswith(first_root + '/') for path in first_logs))
        self.assertTrue(all(path.startswith(second_root + '/') for path in second_logs))
        self.assertTrue(first_logs.isdisjoint(second_logs))

    def enable_field_map_source_services(self):
        namespace = 'namespaces/' + 'a' * 32
        self.source_identity = {
            'project_name': self.control.project,
            'project_id': 'project-id',
            'worktree_id': 'selected',
            'checkout_kind': 'worktree',
            'source_root': str(self.root),
        }
        labels = {
            'com.docker.compose.project': self.control.project,
            'org.fullmag.compose.project': self.control.project,
            'org.fullmag.source.project-id': self.source_identity['project_id'],
            'org.fullmag.source.worktree-id': self.source_identity['worktree_id'],
            'org.fullmag.source.checkout-kind': self.source_identity['checkout_kind'],
        }
        self.documents = {}
        self.service_ids = {}
        backend_mounts = [
            {'Type': 'bind', 'Source': str(self.root), 'Destination': '/opt/fullmag/source', 'RW': False,
             'Mode': 'ro', 'Propagation': 'rprivate'},
            {'Type': 'bind', 'Source': str(self.root / '.git'), 'Destination': '/opt/fullmag/source-git', 'RW': False,
             'Mode': 'ro', 'Propagation': 'rprivate'},
            {'Type': 'volume', 'Name': 'backend-build', 'Source': '/var/lib/docker/volumes/backend-build/_data',
             'Destination': '/build', 'Driver': 'local', 'Mode': 'rw', 'RW': True, 'Propagation': ''},
            {'Type': 'volume', 'Name': 'backend-package', 'Source': '/var/lib/docker/volumes/backend-package/_data',
             'Destination': '/opt/fullmag/package', 'Driver': 'local', 'Mode': 'rw', 'RW': True, 'Propagation': ''},
            {'Type': 'volume', 'Name': 'fullmag-selected-private', 'Source': '/var/lib/docker/volumes/fullmag-selected-private/_data',
             'Destination': '/opt/fullmag/control', 'Driver': 'local', 'Mode': 'rw', 'RW': True, 'Propagation': ''},
        ]
        frontend_mounts = [
            {'Type': 'bind', 'Source': str(self.root), 'Destination': '/opt/fullmag/source', 'RW': False,
             'Mode': 'ro', 'Propagation': 'rprivate'},
            {'Type': 'volume', 'Name': 'fullmag-selected-private', 'Source': '/var/lib/docker/volumes/fullmag-selected-private/_data',
             'Destination': '/state/development', 'Driver': 'local', 'Mode': 'rw', 'RW': True, 'Propagation': ''},
            {'Type': 'volume', 'Name': 'fullmag-selected-private', 'Source': '/var/lib/docker/volumes/fullmag-selected-private/_data',
             'Destination': '/opt/fullmag/control', 'Driver': 'local', 'Mode': 'ro', 'RW': False, 'Propagation': ''},
        ]
        mounts_by_service = {'backend': backend_mounts, 'frontend': frontend_mounts}
        for service in ('backend', 'frontend'):
            identifier = ('e' if service == 'backend' else 'f') * 64
            self.service_ids[service] = identifier
            source_variable = 'FULLMAG_SOURCE_HOST_ROOT' if service == 'backend' else 'FULLMAG_SOURCE_ROOT'
            environment = [source_variable + '=' + str(self.root),
                           'FULLMAG_CONTROL_NAMESPACE=' + namespace]
            if service == 'frontend':
                environment.append('FULLMAG_FRONTEND_HOST_PORT=3202')
            service_labels = {**labels, 'com.docker.compose.service': service}
            config_mounts = []
            for mount in mounts_by_service[service]:
                host_mount = {'Type': mount['Type'], 'Source': mount['Name'] if mount['Type'] == 'volume' else mount['Source'],
                              'Target': mount['Destination']}
                if mount['Type'] == 'volume':
                    host_mount['VolumeOptions'] = {'Subpath': namespace if mount['Destination'] == '/opt/fullmag/control'
                                                   and service == 'backend' else
                                                   namespace + '/frontend' if mount['Destination'] == '/opt/fullmag/control' else
                                                   ''}
                else:
                    host_mount['ReadOnly'] = True
                    host_mount['BindOptions'] = {'Propagation': 'rprivate'}
                config_mounts.append(host_mount)
            state = {'Running': service == 'frontend',
                     'Status': 'running' if service == 'frontend' else 'exited',
                     'Pid': 234 if service == 'frontend' else 0,
                     'ExitCode': 0, 'StartedAt': 'stable-start', 'FinishedAt': 'stable-finish',
                     'Paused': False, 'Restarting': False, 'Dead': False, 'OOMKilled': False,
                     'Health': {'Status': 'healthy'}}
            self.documents[service] = {
                'Id': identifier,
                'Image': 'sha256:' + ('b' if service == 'backend' else 'c') * 64,
                'Config': {'Image': 'fullmag-' + service + ':dev', 'Env': environment,
                           'Labels': service_labels},
                'State': state,
                'Mounts': mounts_by_service[service],
                'HostConfig': {'Mounts': config_mounts},
            }
        def listed_services(*arguments, **_kwargs):
            if arguments[:3] != ('ps', '--all', '--quiet'):
                raise AssertionError('source scope must only inventory existing Compose containers')
            service = next((value.rsplit('=', 1)[1] for value in arguments
                            if value.startswith('label=com.docker.compose.service=')), None)
            if service not in self.service_ids:
                raise AssertionError('source scope queried an unexpected Compose service')
            return SimpleNamespace(stdout=(self.service_ids[service] + '\n').encode())
        self.inventory = mock.patch.object(checks, 'docker_capture', side_effect=listed_services).start()
        self.inspect = mock.patch.object(codegen, '_inspect',
            side_effect=lambda identifier: next(document for document in self.documents.values()
                if document['Id'] == identifier)).start()
        self.running.side_effect = lambda _project, service, *_args: (
            self.service_ids[service][:12], self.documents[service])

    def test_field_map_source_scope_accepts_cleanly_stopped_backend_without_runtime_claim(self):
        self.enable_field_map_source_services()
        result, receipt = self.run_checks('frontend-field-map-source', self.source_identity)
        self.assertEqual(result, 0)
        self.assertEqual(receipt['scope'], 'frontend-field-map-source')
        self.assertEqual(receipt['runtime_qualification'], 'NOT VERIFIED')
        self.assertEqual(receipt['backend_state_before'], {
            'status': 'exited', 'running': False, 'pid': 0, 'exit_code': 0,
            'qualification': 'stopped-clean-maintenance'})
        self.assertEqual(receipt['backend_state_after'], receipt['backend_state_before'])
        self.assertEqual(receipt['source_bindings_before'], receipt['source_bindings_after'])
        self.assertEqual(receipt['technical_volumes_before'], receipt['technical_volumes_after'])
        self.assertEqual(receipt['services_before'], receipt['services_after'])
        self.assertEqual([entry['name'] for entry in receipt['commands']],
                         ['prepare', 'typecheck', 'vitest', 'eslint'])
        for entry, (name, arguments) in zip(receipt['commands'], checks.FIELD_MAP_COMMANDS):
            self.assertEqual(entry['name'], name)
            self.assertEqual(entry['arguments'], list(arguments))
        self.assertEqual(self.execute.call_count, len(checks.FIELD_MAP_COMMANDS))
        self.assertTrue(all(call.args[0] == self.service_ids['frontend']
                            for call in self.execute.call_args_list))
        self.assertNotIn('runtime', [entry['name'] for entry in receipt['commands']])
        self.assertNotIn('api', [entry['name'] for entry in receipt['commands']])

    def test_field_map_source_scope_accepts_backend_only_when_running_healthy(self):
        self.enable_field_map_source_services()
        self.documents['backend']['State'].update(Running=True, Status='running', Pid=345)
        result, receipt = self.run_checks('frontend-field-map-source', self.source_identity)
        self.assertEqual(result, 0)
        self.assertEqual(receipt['backend_state_before']['qualification'], 'running-healthy')

    def test_field_map_source_scope_rejects_wrong_source_or_compose_group_before_commands(self):
        for mutation in ('source', 'group'):
            with self.subTest(mutation=mutation):
                self.enable_field_map_source_services()
                if mutation == 'source':
                    self.documents['backend']['Config']['Env'][0] = 'FULLMAG_SOURCE_HOST_ROOT=/foreign/source'
                else:
                    self.documents['frontend']['Config']['Labels']['com.docker.compose.project'] = 'foreign-group'
                result, receipt = self.run_checks('frontend-field-map-source', self.source_identity)
                self.assertEqual(result, 1)
                self.assertEqual(receipt['state'], 'failed')
                self.assertEqual(self.execute.call_count, 0)

    def test_field_map_source_scope_rejects_unhealthy_running_backend_before_commands(self):
        self.enable_field_map_source_services()
        self.documents['backend']['State'].update(Running=True, Status='running', Pid=345,
                                                   Health={'Status': 'unhealthy'})
        result, receipt = self.run_checks('frontend-field-map-source', self.source_identity)
        self.assertEqual(result, 1)
        self.assertEqual(receipt['state'], 'failed')
        self.assertEqual(self.execute.call_count, 0)

    def test_field_map_source_scope_rejects_changed_service_image_pin(self):
        self.enable_field_map_source_services()
        def change_image(*_args, **_kwargs):
            self.documents['frontend']['Image'] = 'sha256:' + 'd' * 64
            return b'pass', b''
        self.execute.side_effect = change_image
        result, receipt = self.run_checks('frontend-field-map-source', self.source_identity)
        self.assertEqual(result, 1)
        self.assertIn('changed during checks', receipt['error'])

    def test_field_map_source_scope_requires_full_inspect_identity_after_short_docker_id(self):
        self.enable_field_map_source_services()
        wrong_frontend = {**self.documents['frontend'], 'Id': 'a' * 64}
        self.running.side_effect = lambda _project, service, *_args: (
            self.service_ids[service][:12],
            wrong_frontend if service == 'frontend' else self.documents[service])
        result, receipt = self.run_checks('frontend-field-map-source', self.source_identity)
        self.assertEqual(result, 1)
        self.assertIn('inspected container identity changed', receipt['error'])
        self.assertEqual(self.execute.call_count, 0)

    def test_field_map_source_scope_rejects_changed_technical_volume_pin(self):
        self.enable_field_map_source_services()
        self.volumes.side_effect = [{'control_volume_name': 'before'},
                                    {'control_volume_name': 'after'}]
        result, receipt = self.run_checks('frontend-field-map-source', self.source_identity)
        self.assertEqual(result, 1)
        self.assertEqual(receipt['technical_volumes_before'], {'control_volume_name': 'before'})
        self.assertEqual(receipt['technical_volumes_after'], {'control_volume_name': 'after'})
        self.assertIn('changed during checks', receipt['error'])

    def test_field_map_source_scope_rejects_stopped_backend_unless_pid_and_exit_are_clean(self):
        for pid, exit_code in ((1, 0), (0, 1)):
            with self.subTest(pid=pid, exit_code=exit_code):
                self.enable_field_map_source_services()
                self.documents['backend']['State'].update(Pid=pid, ExitCode=exit_code)
                result, receipt = self.run_checks('frontend-field-map-source', self.source_identity)
                self.assertEqual(result, 1)
                self.assertEqual(self.execute.call_count, 0)

    def test_fixed_commands_use_only_existing_frontend_and_volume_paths(self):
        result, receipt = self.run_checks()
        self.assertEqual(result, 0); self.assertEqual(receipt['state'], 'succeeded')
        self.assertEqual(self.execute.call_count, 4)
        for call in self.execute.call_args_list:
            self.assertEqual(call.args[0], 'frontend-exact-id')
            command = call.args[1]
            self.assertEqual(command[:3], ('/usr/bin/flock', '-n', '/state/development/cache/.fullmag-frontend-import-checks.lock'))
            self.assertIn('FULLMAG_FRONTEND_ROOT=/state/development/cache', command)
            self.assertIn('TMPDIR=/state/development/tmp', command)
            self.assertNotIn('install', command)
        self.assertEqual([entry['name'] for entry in receipt['commands']], ['prepare','typecheck','vitest','eslint'])
        self.assertEqual(self.execute.call_args_list[2].args[1][-2:], ('--pool=threads','--maxWorkers=1'))
        vitest = self.execute.call_args_list[2].args[1]
        eslint = self.execute.call_args_list[3].args[1]
        for path in (
            'src/kernel/persistence/ScriptProjectActivation.test.ts',
            'src/kernel/persistence/ProjectDocumentController.test.ts',
            'src/modules/start/model/pythonImport.test.ts',
            'src/modules/start/model/importFormats.test.ts',
            'src/modules/start/sections/ImportSection.test.tsx',
            'src/modules/start/ui/CreateProjectAction.test.tsx',
            'src/kernel/layout/shellCommands.test.ts',
            'src/modules/explorer/session-files/SessionFilesPanel.test.tsx',
            'src/modules/script-editor/ScriptAuthoringSessionBridge.test.tsx',
            'src/modules/inspector/panels/mesh-details/MeshDomainSpecs.dom.test.tsx',
            'src/shared/domain/mesh/meshBuildHistory.test.ts',
            'next.config.test.ts',
        ):
            self.assertIn(path, vitest)
        for path in checks.IMPORT_FILES:
            self.assertIn(path, eslint)
            if path.endswith(('.test.ts', '.test.tsx')):
                self.assertIn(path, vitest)
            else:
                self.assertNotIn(path, vitest)

    def test_known_typecheck_failure_preserves_failure_and_runs_other_independent_gates(self):
        self.execute.side_effect = [(b'',b''),codegen.CodegenError('type mismatch', stdout=b'compiler diagnostic', stderr=b'wrapper failure', exit_code=7),(b'vitest pass',b''),(b'lint pass',b'')]
        result, receipt = self.run_checks()
        self.assertEqual(result, 1); self.assertEqual(receipt['state'], 'failed')
        self.assertEqual(self.execute.call_count, 4)
        self.assertEqual(receipt['commands'][1]['state'], 'failed')
        self.assertEqual(receipt['commands'][1]['exit_code'], 7)
        logs = dict(call.args for call in self.control.write_bytes.call_args_list)
        self.assertEqual(logs['verification/frontend-import-checks/typecheck.stdout.log'], b'compiler diagnostic')
        self.assertEqual(logs['verification/frontend-import-checks/typecheck.stderr.log'], b'wrapper failure')

    def test_analyze_settings_check_pins_the_forms_and_actual_workspace_tests(self):
        for name in checks.ANALYZE_FILES:
            path = self.root / 'apps/control-room' / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text('fixture')
        result, receipt = self.run_checks('frontend-analyze')
        self.assertEqual(result, 0)
        self.assertEqual([x['name'] for x in receipt['commands']],
                         ['prepare', 'typecheck', 'vitest', 'eslint', 'architecture', 'api-hygiene'])
        tests = receipt['commands'][2]['arguments']
        self.assertIn('--maxWorkers=1', tests)
        self.assertIn('src/modules/analysis-fft/fftSpectrum.test.tsx', tests)
        self.assertIn('src/shared/analysis/ModeSetupButton.tsx', receipt['selected_frontend_input_hashes'])
        self.assertIn('/attempts/', receipt['receipt_path'])
        self.assertEqual(receipt['services_before'], receipt['services_after'])
        _, retry = self.run_checks('frontend-analyze')
        self.assertNotEqual(receipt['receipt_path'], retry['receipt_path'])

    def test_telemetry_source_scope_runs_gates_without_unit_builds(self):
        result, receipt = self.run_checks('frontend-telemetry-source')
        self.assertEqual(result, 0)
        self.assertEqual([entry['name'] for entry in receipt['commands']],
                         ['prepare', 'typecheck', 'eslint', 'architecture', 'api-hygiene'])
        self.assertEqual(self.control.write.call_args.args[0],
                         'verification/frontend-telemetry-source-checks/receipt.json')
        for call in self.execute.call_args_list:
            self.assertEqual(call.args[0], 'frontend-exact-id')
            self.assertNotIn('vitest', call.args[1])
            self.assertNotIn('install', call.args[1])
        eslint = self.execute.call_args_list[2].args[1]
        for name in checks.TELEMETRY_FILES:
            self.assertIn(name, eslint)
        self.assertIn('--max-warnings=0', eslint)

    def test_telemetry_source_scope_rejects_changed_inputs(self):
        def change(*args, **kwargs):
            (self.root / 'apps/control-room' / checks.TELEMETRY_FILES[0]).write_text('changed')
            return b'pass', b''
        self.execute.side_effect = change
        result, receipt = self.run_checks('frontend-telemetry-source')
        self.assertEqual(result, 1)
        self.assertIn('changed during checks', receipt['error'])

    def test_unknown_exec_stops_followups_and_is_not_downgraded_by_later_probe_failure(self):
        self.execute.side_effect = [(b'',b''),codegen.CodegenError('observation timeout',reconciliation_required=True)]
        self.volumes.side_effect = [{'volume':'same'},codegen.CodegenError('inspection unavailable')]
        result, receipt = self.run_checks()
        self.assertEqual(result, 2); self.assertEqual(receipt['state'], 'outcome-unknown')
        self.assertTrue(receipt['reconciliation_required']); self.assertEqual(self.execute.call_count, 2)

    def test_service_restart_during_checks_refuses_success(self):
        def change(*args,**kwargs):
            self.documents['frontend']['State']['StartedAt'] = 'restarted'
            return b'pass',b''
        self.execute.side_effect = change
        result, receipt = self.run_checks()
        self.assertEqual(result, 1); self.assertEqual(receipt['state'], 'failed')
        self.assertIn('changed during checks', receipt['error'])

    def test_input_edit_during_checks_refuses_success(self):
        def change(*args,**kwargs):
            (self.root / 'apps/control-room' / checks.IMPORT_FILES[0]).write_text('edited')
            return b'pass',b''
        self.execute.side_effect = change
        result, receipt = self.run_checks()
        self.assertEqual(result, 1); self.assertIn('changed during checks', receipt['error'])



    def test_stale_shadow_refuses_before_any_command(self):
        self.view.side_effect = ValueError('frontend frozen metadata is stale')
        result, receipt = self.run_checks()
        self.assertEqual(result, 1); self.execute.assert_not_called()
        self.assertEqual(receipt['state'], 'failed')

    def test_shadow_changed_after_commands_refuses_qualification(self):
        self.view.side_effect = [{'files': []}, ValueError('shadow changed')]
        result, receipt = self.run_checks()
        self.assertEqual(result, 1); self.assertEqual(self.execute.call_count, 4)
        self.assertEqual(receipt['state'], 'failed')


    def test_visualization_scope_runs_lint_in_separate_bounded_processes_without_vitest(self):
        result, receipt = self.run_checks('frontend-visualization')
        self.assertEqual(result, 0)
        commands = receipt['commands']
        lint = [command for command in commands if command['name'].startswith('eslint-')]
        self.assertEqual(len(lint), len(checks.VISUALIZATION_FILES))
        for command, path in zip(lint, checks.VISUALIZATION_FILES):
            self.assertEqual(command['arguments'][-2:], [path, '--max-warnings=0'])
            self.assertIn('NODE_OPTIONS=--max-old-space-size=4096', command['arguments'])
        self.assertNotIn('vitest', str([command['arguments'] for command in commands]))
        self.assertEqual(commands[-2]['name'], 'architecture')
        self.assertEqual(commands[-1]['name'], 'api-hygiene')

    def test_camera_scope_runs_gesture_regressions_in_existing_frontend(self):
        result, receipt = self.run_checks('frontend-camera')
        self.assertEqual(result, 0)
        self.assertEqual(receipt['scope'], 'frontend-camera')
        self.assertEqual(self.control.write.call_args.args[0],
                         'verification/frontend-camera-checks/receipt.json')
        vitest = next(command for command in receipt['commands'] if command['name'] == 'vitest')
        for test in checks.CAMERA_TESTS:
            self.assertIn(test, vitest['arguments'])
        self.assertTrue(set(checks.CAMERA_FILES) <= set(receipt['selected_frontend_input_hashes']))

    def test_airbox_scope_uses_authoritative_inspector_and_geometry_tests(self):
        result, receipt = self.run_checks('frontend-airbox')
        self.assertEqual(result, 0)
        self.assertEqual(receipt['scope'], 'frontend-airbox')
        self.assertEqual(self.control.write.call_args.args[0],
                         'verification/frontend-airbox-checks/receipt.json')
        vitest = next(command for command in receipt['commands'] if command['name'] == 'vitest')
        for test in checks.AIRBOX_TESTS:
            self.assertIn(test, vitest['arguments'])
        self.assertTrue(set(checks.AIRBOX_FILES) <= set(receipt['selected_frontend_input_hashes']))

    def test_field_map_scope_runs_canonical_planar_tests_in_existing_frontend(self):
        result, receipt = self.run_checks('frontend-field-map')
        self.assertEqual(result, 0)
        self.assertEqual(receipt['scope'], 'frontend-field-map')
        self.assertEqual(self.control.write.call_args.args[0],
                         'verification/frontend-field-map-checks/receipt.json')
        commands = receipt['commands']
        vitest = next(command for command in commands if command['name'] == 'vitest')
        self.assertIn('src/modules/field-map/components/FieldMapToolbar.test.tsx', vitest['arguments'])
        self.assertIn('src/modules/field-map/model/fieldMapDataPlan.test.ts', vitest['arguments'])
        self.assertIn('src/modules/inspector/visualization/VisualizationViewContext.test.ts', vitest['arguments'])
        self.assertTrue(set(checks.FIELD_MAP_FILES) <= set(receipt['selected_frontend_input_hashes']))

    def test_antenna_scope_uses_exact_geometry_tests_lint_and_separate_receipt(self):
        result, receipt = self.run_checks('frontend-antenna')
        self.assertEqual(result, 0)
        self.assertEqual(receipt['scope'], 'frontend-antenna')
        self.assertEqual(receipt['schema'], 'fullmag.volume-dev-frontend-antenna-checks.v1')
        self.assertEqual(self.control.write.call_args.args[0], 'verification/frontend-antenna-checks/receipt.json')
        self.assertTrue(set(checks.ANTENNA_FILES) <= set(receipt['selected_frontend_input_hashes']))
        commands = [call.args[1] for call in self.execute.call_args_list]
        self.assertEqual(commands[1][-len(checks.FRONTEND_COMMANDS[1][1]):], checks.FRONTEND_COMMANDS[1][1])
        self.assertEqual(commands[2][-len(checks.ANTENNA_COMMANDS[2][1]):], checks.ANTENNA_COMMANDS[2][1])
        self.assertEqual(commands[3][-len(checks.ANTENNA_COMMANDS[3][1]):], checks.ANTENNA_COMMANDS[3][1])
        self.assertEqual(checks.ANTENNA_TESTS, (
            'src/modules/inspector/panels/antenna/MicrostripGeometryEditorModel.test.ts',
            'src/kernel/authoring/geometryLifecycleCommandContributions.test.ts'))
        self.assertEqual(self.view.call_count, 2)
        for command in commands:
            self.assertEqual(command[:3], ('/usr/bin/flock', '-n', '/state/development/cache/.fullmag-frontend-import-checks.lock'))
            self.assertNotIn('install', command)
        for entry in receipt['commands']:
            for stream in ('stdout', 'stderr'):
                self.assertTrue(entry[stream]['path'].startswith('verification/frontend-antenna-checks/'))

    def test_each_antenna_source_edit_during_checks_refuses_qualification(self):
        for path in checks.ANTENNA_FILES:
            with self.subTest(path=path):
                target = self.root / 'apps/control-room' / path
                def change(*args, **kwargs):
                    target.write_text('edited')
                    return b'pass', b''
                self.execute.side_effect = change
                try:
                    result, receipt = self.run_checks('frontend-antenna')
                    self.assertEqual(result, 1)
                    self.assertIn('changed during checks', receipt['error'])
                finally:
                    target.write_text('fixture')

    def test_antenna_scope_retains_stale_metadata_and_unknown_exec_guards(self):
        self.view.side_effect = ValueError('stale antenna frozen metadata')
        result, receipt = self.run_checks('frontend-antenna')
        self.assertEqual(result, 1)
        self.execute.assert_not_called()
        self.view.side_effect = None
        self.execute.side_effect = [(b'', b''), codegen.CodegenError('timeout', reconciliation_required=True)]
        result, receipt = self.run_checks('frontend-antenna')
        self.assertEqual(result, 2)
        self.assertEqual(receipt['state'], 'outcome-unknown')
        self.assertEqual(self.execute.call_count, 2)

    def test_frontend_scope_is_closed_before_any_service_or_command(self):
        for scope in ('all', 'frontend-antenna-extra', '--files arbitrary.ts', '../antenna'):
            with self.subTest(scope=scope), self.assertRaises(checks.BuildControlError):
                self.run_checks(scope)
        self.running.assert_not_called()
        self.execute.assert_not_called()

    def test_cli_routes_only_the_closed_antenna_profile_to_existing_frontend(self):
        identity = {'worktree_id': 'selected'}
        configuration = {'services': {'fem-gpu-toolchain': {'build': {'args': {'FULLMAG_CUDA_BASE_IMAGE': 'fixed-helper'}}}}}
        with mock.patch.object(checks.sys, 'argv', ['checks', '--source-root', str(self.root), '--scope', 'frontend-antenna']), \
             mock.patch.object(checks.storage, 'resolve_layout', return_value='layout'), \
             mock.patch.object(checks, 'compose_project_identity', return_value=identity), \
             mock.patch('docker_build_control.toolchain_configuration', return_value=configuration), \
             mock.patch.object(checks, 'BuildControl', return_value=self.control), \
             mock.patch.object(checks, 'frontend_import_checks', return_value=0) as frontend, \
             mock.patch.object(checks, 'docker_capture') as backend:
            self.assertEqual(checks.main(), 0)
        frontend.assert_called_once_with(self.control, self.root.resolve(), identity, scope='frontend-antenna')
        self.host_lock.assert_called_once_with("layout")
        backend.assert_not_called()
        with mock.patch.object(checks.sys, 'argv', ['checks', '--source-root', str(self.root), '--scope', 'frontend-antenna-extra']), \
             mock.patch.object(checks.sys, 'stderr'), mock.patch.object(checks.storage, 'resolve_layout') as resolve:
            with self.assertRaises(SystemExit) as error:
                checks.main()
        self.assertEqual(error.exception.code, 2)
        resolve.assert_not_called()

    def test_cli_routes_source_only_field_map_scope_to_existing_frontend(self):
        identity = {'worktree_id': 'selected'}
        configuration = {'services': {'fem-gpu-toolchain': {'build': {'args': {'FULLMAG_CUDA_BASE_IMAGE': 'fixed-helper'}}}}}
        with mock.patch.object(checks.sys, 'argv', ['checks', '--source-root', str(self.root),
                 '--scope', 'frontend-field-map-source']), \
             mock.patch.object(checks.storage, 'resolve_layout', return_value='layout'), \
             mock.patch.object(checks, 'compose_project_identity', return_value=identity), \
             mock.patch('docker_build_control.toolchain_configuration', return_value=configuration), \
             mock.patch.object(checks, 'BuildControl', return_value=self.control), \
             mock.patch.object(checks, 'frontend_import_checks', return_value=0) as frontend, \
             mock.patch.object(checks, 'docker_capture') as backend:
            self.assertEqual(checks.main(), 0)
        frontend.assert_called_once_with(self.control, self.root.resolve(), identity,
                                         scope='frontend-field-map-source')
        backend.assert_not_called()
        with mock.patch.object(checks.sys, 'argv', ['checks', '--source-root', str(self.root),
                 '--scope', 'frontend-field-map-source-extra']), \
             mock.patch.object(checks.sys, 'stderr'), \
             mock.patch.object(checks.storage, 'resolve_layout') as resolve:
            with self.assertRaises(SystemExit) as error:
                checks.main()
        self.assertEqual(error.exception.code, 2)
        resolve.assert_not_called()


class FrontendAntennaShellBoundaryTests(unittest.TestCase):
    def test_dispatches_only_exact_fem_lagrange_cpu_scope(self):
        scope = 'fem-lagrange-cpu-sweep-contracts'
        recipe = ('python "/ignored/scripts/docker_volume_checks.py" '
                  f"--source-root '/selected' --scope '{scope}'")
        result = self.dispatch(recipe)
        self.assertEqual(result.returncode, 0, result.stderr)
        import json
        self.assertEqual(json.loads(result.stdout), ['--source-root', '/selected', '--scope', scope])
        for invalid in (recipe.replace(scope, scope + '-extra'), recipe + '; echo BAD'):
            self.assertEqual(self.dispatch(invalid).returncode, 2)

    def dispatch(self, recipe):
        source = (Path(__file__).resolve().parent / 'just_storage_shell.sh').read_text(encoding='utf8')
        body = source.split('  *"scripts/docker_volume_checks.py"*)\n', 1)[1].split('\n    ;;', 1)[0]
        with tempfile.TemporaryDirectory(prefix='fullmag-antenna-checks-shell-') as directory:
            script_dir = Path(directory)
            (script_dir / 'docker_volume_checks.py').write_text(
                'import json,sys; print(json.dumps(sys.argv[1:]))\n', encoding='utf8')
            environment = dict(os.environ, RECIPE_LITERAL=recipe, FIXED_PYTHON=sys.executable,
                               FIXED_SCRIPT_DIR=str(script_dir))
            program = ('set -euo pipefail\nrecipe="$RECIPE_LITERAL"\n'
                       'python_cmd="$FIXED_PYTHON"\nscript_dir="$FIXED_SCRIPT_DIR"\n' + body)
            bash = '/bin/bash' if os.name == 'posix' else (shutil.which('bash') or 'bash')
            return subprocess.run([bash, '--noprofile', '--norc', '-c', program],
                                  env=environment, capture_output=True, text=True, timeout=15)

    def test_woodpile_checks_have_explicit_targets_and_private_receipts(self):
        import docker_authoring_contract_checks as authoring

        for scope in ("woodpile-meshing-contracts", "woodpile-ledger-contracts", "woodpile-rust-contracts", "woodpile-relaxation-contracts",
                      "frontend-woodpile", "woodpile-qualify-AB", "woodpile-qualify-R2-both",
                      "woodpile-qualify-F0.5-C0.5", "woodpile-qualify-dense",
                      "woodpile-convergence-cpu", "woodpile-convergence-gpu",
                      "woodpile-r3-R1-static", "woodpile-r3-R2-rf", "woodpile-r3-R2-800mT-45deg"):
            recipe = ('python "/ignored/scripts/docker_volume_checks.py" '
                      f"--source-root '/selected' --scope '{scope}'")
            result = self.dispatch(recipe)
            self.assertEqual(result.returncode, 0, (scope, result.stderr))
            self.assertEqual(json.loads(result.stdout), ['--source-root', '/selected', '--scope', scope])
            self.assertEqual(self.dispatch(recipe + '; echo BAD').returncode, 2)
        inputs = authoring._source_hashes(Path(__file__).resolve().parents[1], woodpile=True)
        self.assertIn("examples/fem_woodpile_mesh_qa.py", inputs)
        self.assertIn("examples/fem_woodpile_ni_28.py", inputs)
        self.assertEqual(inputs.get("backends/fem/tests/ni_prism_r47.txt"),
                         "7b55539ffadba85ddd78f78ddcc5454ae6ac811888e9b3cb3bf7083ed59e22a8")
        self.assertIn("backends/fem/tests/pgbb_sphere_chord_contract.cpp", inputs)
        self.assertIn("backends/fem/tests/ni_prism_pgbb_contract.cpp", inputs)
        commands = dict(checks.WOODPILE_COMMANDS)
        for path in ("src/kernel/api/ControlRoomApi.ts", "src/kernel/resources/geometryLifecycleResources.ts",
                     "src/modules/viewport-3d/layers/localMeshPicking.test.ts",
                     "src/modules/viewport-3d/layers/quadraticMeshSection.ts",
                     "src/modules/viewport-3d/layers/LocalMeshLayer.tsx"):
            self.assertIn(path, commands["eslint"])
        self.assertIn("src/modules/viewport-3d/layers/localMeshPicking.test.ts", commands["vitest"])
        self.assertIn("src/modules/viewport-3d/layers/MeshSections.dom.test.tsx", commands["vitest"])
        for test in ("src/kernel/api/codecs/cadEntitiesCodec.test.ts", "src/shared/domain/mesh/cadSelection.test.ts"):
            self.assertIn(test, commands["vitest"])
            self.assertIn(test.replace(".test.ts", ".ts"), commands["eslint"])
        self.assertIn("src/modules/viewport-3d/viewport3dInvalidation.test.ts", commands["vitest"])
        doctor = commands["react-doctor"]
        self.assertNotIn(".", doctor)
        self.assertTrue(set(checks.WOODPILE_FILES).issubset(doctor))
        self.assertIn("--no-score", doctor)
        self.assertIn("--no-supply-chain", doctor)
        self.assertFalse(any("@latest" in arg for arg in doctor))
        ledger = authoring.WOODPILE_COMMANDS['woodpile-ledger-contracts']
        for target, case in (
            ("fullmag-runner", "gpu_reservations::tests::bounded_registry_read_is_non_mutating_and_excludes_expired_and_pending_leases"),
            ("fullmag-runner", "gpu_reservations::tests::relative_gpu_ledger_observes_the_local_file"),
            ("fullmag-runner", "gpu_reservations::tests::registry_rejects_non_regular_files_without_blocking_its_lock"),
            ("fullmag-api", "busy_gpu_handoff_rollback_is_bounded_and_restores_exact_lease"),
            ("fullmag-api", "busy_gpu_retirement_replay_keeps_the_commitment_for_retry"),
            ("fullmag-api", "router_v2::handlers::sessions::gpu_reservation::observation_tests::"),
            ("fullmag-api", "gpu_reservation_put_and_delete_preserve_old_lease_across_failed_commit_under_concurrent_contention"),
            ("fullmag-api", "gpu_reservation_put_and_delete_reject_stale_scope_and_deleted_context_preserving_reimported_lease"),
            ("fullmag-api", "delete_replace_and_import_preserve_session_when_both_gpu_release_and_durable_marker_fail"),
            ("fullmag-api", "gpu_to_gpu_session_replace_post_handoff_failure_rolls_back_atomically_and_skips_redundant_release"),
            ("fullmag-api", "gpu_reservation_put_same_gpu_cross_instance_commit_failure_restores_prior_lease"),
            ("fullmag-api", "adopted_legacy_gpu_lease_released_by_delete_session_replace_to_cpu_and_fms_reimport"),
            ("fullmag-api", "delete_session_survives_http_future_cancellation_after_gpu_release_closing_ws_and_removing_session"),
            ("fullmag-api", "shared_ledger_old_generation_gpu_operations_never_touch_newer_generation_same_session_id"),
            ("fullmag-runtime-control", "readiness_shares_readers_and_reuses_the_callers_writer_without_heartbeats"),
            ("fullmag-runtime-control", "no_spawn_genesis_recovers_only_exact_immutable_admission_and_replays"),
            ("fullmag-runtime-control", "prepare_and_start_rehydration_"),
            ("fullmag-session", "accepted_stage_"),
            ("fullmag-session", "journal_snapshot_shares_readers_and_pins_the_existing_writer_without_heartbeat"),
            ("fullmag-session", "writer::tests::publication_barriers_for_writer_acquisition_and_release"),
            ("fullmag-session", "writer::tests::nested_writers_pin_one_owner_and_preserve_data_and_release_barriers"),
            ("fullmag-session", "host_resource_ledger::tests::publication_barriers_for_fresh_replayed_and_uncertain_host_proofs"),
            ("fullmag-session", "host_resource_ledger::tests::publication_barriers_for_compute_node_snapshot"),
            ("fullmag-runtime-control", "shared_frontier_rechecks_completion_after_the_producer_finishes"),
            ("fullmag-api-accepted-scheduler", "reaped_worker_waits_past_scheduler_poll_and_settles_without_replay"),
            ("fullmag-api-accepted-supervisor", "settlement_accepts_only_heartbeat_renewal_and_exact_release"),
            ("fullmag-api-accepted-supervisor", "settlement_reuses_locked_store_and_replays_proof_after_local_release"),
            ("fullmag-api-accepted-supervisor", "settlement_requires_four_exact_files_and_a_plain_nonzero_wait"),
            ("fullmag-api-accepted-supervisor", "settlement_has_no_unpinned_or_launch_capable_cli_mode"),
            ("fullmag-api", "live_view_continuity_busy_preparation_publication_keeps_m_but_invalid_proof_clears_it"),
            ("fullmag-api", "live_view_continuity_rejected_final_fence_preserves_the_current_snapshot_and_receipt"),
            ("fullmag-api", "failed_native_preparation_surfaces_and_retries_without_a_catalog_change"),
            ("fullmag-api", "operator_retries_only_the_failed_eigen_stage_and_keeps_relax_output"),
        ):
            self.assertTrue(any(target in cmd and case in cmd for cmd in ledger), case)
        self.assertIn("tests/fixtures/runtime/accepted-fem-preparation-run-v2.json", inputs)
        self.assertIn("src/kernel/layout/stageRecoveryPresentation.test.ts", commands["vitest"])
        for test in ("src/kernel/resources/stageRecoveryResources.test.tsx",
                     "src/modules/inspector/InspectorDirtySelectionGuard.dom.test.tsx"):
            self.assertIn(test, commands["vitest"])
            self.assertIn(test, commands["eslint"])
        for source in ("src/kernel/layout/WorkspaceShellClient.tsx", "src/kernel/resources/useResource.ts",
                       "src/kernel/resources/stageRecoveryResources.ts", "src/modules/inspector/InspectorModule.tsx"):
            self.assertIn(source, commands["eslint"])
        rust = authoring.WOODPILE_COMMANDS['woodpile-rust-contracts']
        self.assertTrue(all('--locked' in cmd and '--profile' in cmd and 'backend-dev' in cmd for cmd in rust))
        for command in rust:
            self.assertNotIn("TMPDIR=/dev/shm", command)
            runner = command[command.index("--config") + 1]
            self.assertIn('runner = ["/usr/bin/env", "TMPDIR=/dev/shm"]', runner)
        self.assertIn("TMPDIR=str(temp)", authoring.CHECK_SCRIPT)
        api = next(cmd for cmd in rust if 'mesh_realized_size_fields' in cmd)
        self.assertIn("cad_entities", api)
        self.assertIn("accepted_worker_claim_retry_tests", api)
        self.assertIn("p2_display_trace", api)
        self.assertIn("response_map_p2", api)
        self.assertIn("fem_order_patch_", api)
        self.assertIn("packages/fullmag-py/src/fullmag/runtime/dsl_schema.v1.json", inputs)
        self.assertIn("src/modules/inspector/panels/study/Wave6ConnectedRoutes.dom.test.tsx",
                      commands["vitest"])
        for package, test in (("fullmag-runner", "p2_rf_exchange"),
                              ("fullmag-cli", "p2_scripted_frequency_response"),
                              ("fullmag-plan", "p2_magnetization"),
                              ("fullmag-application", "p2_state_requires_edge_layout"),
                              ("fullmag-authoring", "magnetic_order_")):
            self.assertTrue(any(package in cmd and test in cmd for cmd in rust))
        self.assertIn("bdmm_cpu_relax_at_step_zero_requires_the_certified_initial_endpoint", api)
        self.assertTrue(any("fullmag-runner" in cmd and "patched_dense_points_and_sweeps_stay_within_the_native_preflight_bound" in cmd for cmd in rust))
        self.assertTrue(any("fullmag-runner" in cmd and "fem-gpu" in cmd and
                            "production_rf_p1_rows_scale_exchange_and_project_the_static_internal_field" in cmd
                            for cmd in rust))
        self.assertIn("src/modules/viewport-3d/layers/Viewport3DScene.tsx", doctor)
        for package, test in (("fullmag-session", "cancelled_preparation"),
                              ("fullmag-session", "consumed_launch_validation_shares_read_transactions_but_fences_host_and_store_writers"),
                              ("fullmag-session", "terminal_evidence_accepts_historical_preparation_retry_with_exact_exit_history"),
                              ("fullmag-api-accepted-fem-preparer", "preparation_launch_"),
                              ("fullmag-runtime-control", "preparation_prelaunch"),
                              ("fullmag-api-accepted-fem-preparation-scheduler", "preparation_prelaunch")):
            self.assertTrue(any(package in cmd and test in cmd for cmd in rust))
        self.assertTrue(any("fullmag-ir" in cmd and "--lib" in cmd and "cad_entities" in cmd for cmd in rust))
        self.assertEqual(api[1:5], ('-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE'))
        python = authoring.WOODPILE_COMMANDS['woodpile-meshing-contracts']
        self.assertTrue(any('test_woodpile_geometry.py' in cmd for cmd in python))
        self.assertTrue(any('test_live_command_preparation.py' in cmd for cmd in python))
        for module in ('test_qualify.py', 'test_convergence.py', 'test_r3.py', 'test_native_comparison.py', 'test_verify_ni_caps.py',
                       'test_fem_cache_writer_lock.py', 'test_gpu_reservation_ledger.py', 'test_mesh_section.py',
                       'test_quadratic_section.py',
                       'test_stl_inspection.py', 'test_cad_entities.py', 'test_cad_measurements.py'):
            self.assertTrue(any(module in cmd for cmd in python))
        for device in ('cpu', 'gpu'):
            measure, = authoring.WOODPILE_COMMANDS['woodpile-convergence-' + device]
            self.assertEqual(measure[-3:], ('tests/fem_woodpile_validation/convergence.py', '--device', device))
            self.assertGreater(authoring._check_timeout('woodpile-convergence-' + device, measure), 3 * 600)
        self.assertIn('typecheck', dict(checks.WOODPILE_COMMANDS))
        self.assertTrue(all(test in dict(checks.WOODPILE_COMMANDS)['vitest']
                            for test in checks.WOODPILE_TESTS))
        command, = authoring.WOODPILE_COMMANDS['woodpile-qualify-AB']
        self.assertEqual(command[-5:], ('--output', '-', '--case', 'A', 'B'))
        self.assertNotIn("woodpile-qualify-unknown", authoring.WOODPILE_COMMANDS)
        batches = ("AB", "resolution", "compact", "selection", "scale", "contact", "penetration", "R1", "stack")
        covered = []
        for batch in batches:
            scope = "woodpile-qualify-" + batch
            cmd, = authoring.WOODPILE_COMMANDS[scope]
            trials = cmd[cmd.index("--case") + 1:]
            self.assertGreater(authoring._check_timeout(scope, cmd), 600 * len(trials))
            covered.extend(trials)
        self.assertCountEqual(covered, authoring.WOODPILE_CASES)

    def test_relaxation_checks_use_one_pinned_architecture_and_both_contracts(self):
        import docker_authoring_contract_checks as authoring

        scope = "woodpile-relaxation-contracts"
        command, = authoring.WOODPILE_COMMANDS[scope]
        self.assertIn("tests/fem_woodpile_validation/relaxation_contracts.py", command)
        self.assertGreater(authoring._check_timeout(scope, command), 1800)
        self.assertEqual(authoring._relaxation_architecture(
            {"build": {"cuda_architectures": "86-real"}}), "86-real")
        for invalid in ("86-real;90-real", "all", "native", "", None):
            with self.subTest(invalid=invalid), self.assertRaises(authoring.BuildControlError):
                authoring._relaxation_architecture({"build": {"cuda_architectures": invalid}})
        with self.assertRaises(authoring.BuildControlError):
            authoring._relaxation_architecture({})
        for output in ("", "PASS: FEM relaxation energy derivative matrix"):
            self.assertFalse(authoring._relaxation_contracts_passed(output))
        pair = "PASS: FEM relaxation source contract\nPASS: FEM relaxation energy derivative matrix\n"
        self.assertFalse(authoring._relaxation_contracts_passed(pair))
        suite = pair + ("PASS: fem_mesh_space_preparation_contract\n"
                        "PASS: fem_plan_fields_contract\nPASS: fem_contract_validation\n")
        self.assertFalse(authoring._relaxation_contracts_passed(suite))
        extra = ("PASS: fem_relaxation_operator_contract\n", "PASS: fem_stage_completion_contract\n",
                 "PASS: fem_rk_explicit_contract\n", "PASS: fem_ni_prism_pgbb_contract\n",
                 "PASS: fem_pgbb_sphere_chord_contract\n",
                 "PASS: fem_bernstein_tangent_transfer_contract\n", "PASS: fem_bernstein_two_level_contract\n",
                 "PASS: fem_bernstein_mixed_cycle_contract\n",
                 "PASS: fem_ni_prism_poisson_probe\n")
        suite += "".join(extra)
        self.assertTrue(authoring._relaxation_contracts_passed(suite))
        for marker in extra:
            with self.subTest(marker=marker):
                self.assertFalse(authoring._relaxation_contracts_passed(suite.replace(marker, "")))
                self.assertFalse(authoring._relaxation_contracts_passed(suite + marker))
        self.assertFalse(authoring._relaxation_contracts_passed(suite + pair))

    def test_woodpile_convergence_report_is_bound_to_the_requested_device(self):
        import docker_authoring_contract_checks as authoring

        report = {"schema": "woodpile.convergence.v1", "device": "gpu",
                  "trials": {key: {"status": "measured", "native": {"device": "gpu"}}
                             for key in ("B", "C1", "C0.5", "E")}, "comparison": {"passed": True},
                  "global_control": {"comparable": False}}
        def output():
            return ("WOODPILE_CONVERGENCE " + json.dumps(report) + "\n").encode()

        gpu = "woodpile-convergence-gpu"
        self.assertEqual(authoring._convergence_report(gpu, output()), report)
        with self.assertRaises(authoring.BuildControlError):
            authoring._convergence_report("woodpile-convergence-cpu", output())
        global_trial = report["trials"].pop("E")
        with self.assertRaises(authoring.BuildControlError):
            authoring._convergence_report(gpu, output())
        report["trials"]["E"] = {"status": "budget_exceeded"}
        report["global_control"]["comparable"] = None
        self.assertEqual(authoring._convergence_report(gpu, output()), report)
        report["trials"]["E"] = global_trial
        report["global_control"]["comparable"] = False
        report["trials"]["C1"]["native"]["device"] = "cpu"
        with self.assertRaises(authoring.BuildControlError):
            authoring._convergence_report(gpu, output())
        report["trials"]["C1"] = {"status": "budget_exceeded"}
        report["comparison"]["passed"] = False
        self.assertEqual(authoring._convergence_report(gpu, output()), report)

    def test_woodpile_r3_report_distinguishes_rf_from_static_and_keeps_failures(self):
        import docker_authoring_contract_checks as authoring

        scope = "woodpile-r3-R1-rf"
        measure, = authoring.WOODPILE_COMMANDS[scope]
        self.assertEqual(measure[-3:], ("tests/fem_woodpile_validation/r3.py", "--scenario", "R1-rf"))
        self.assertNotIn("woodpile-r3-R2-rf-gpu", authoring.WOODPILE_COMMANDS)
        report = dict(schema="woodpile.reconstruction.v1", scenario="R1-rf", device="cpu",
                      case="R1", field_t=.79, angle_deg=45, response_requested=True,
                      reproduction="NOT VERIFIED", seconds=600, memory_bytes=4096 << 20,
                      trial=dict(status="measured", static_run_id="a", response_run_id="b",
                                 static_device=dict(device="cpu", engine="fem_cpu_native"),
                                 response_engine="native_fem.frequency_domain.production_cpu",
                                 response=dict(frequency_hz=14.26e9, physical_validation="NOT VERIFIED"),
                                 elapsed_s=12., peak_rss_bytes=20000000))
        def output():
            return ("WOODPILE_R3 " + json.dumps(report) + "\n").encode()

        self.assertEqual(authoring._r3_report(scope, output()), report)
        with self.assertRaises(authoring.BuildControlError):
            authoring._r3_report("woodpile-r3-R1-static", output())
        report["trial"]["response"]["physical_validation"] = "verified"
        with self.assertRaises(authoring.BuildControlError):
            authoring._r3_report(scope, output())
        report["trial"]["response"]["physical_validation"] = "NOT VERIFIED"
        report["trial"]["response_run_id"] = "a"
        with self.assertRaises(authoring.BuildControlError):
            authoring._r3_report(scope, output())
        report["trial"] = dict(status="budget_exceeded", elapsed_s=601., peak_rss_bytes=4096 << 20)
        self.assertEqual(authoring._r3_report(scope, output()), report)
        report["reproduction"] = "verified"
        with self.assertRaises(authoring.BuildControlError):
            authoring._r3_report(scope, output())

    def test_denser_woodpile_check_requests_larger_budget_without_changing_other_cases(self):
        import docker_authoring_contract_checks as authoring

        scope = "woodpile-qualify-dense"
        new, = authoring.WOODPILE_COMMANDS[scope]
        regular, = authoring.WOODPILE_COMMANDS["woodpile-qualify-AB"]
        self.assertIn("--memory-mib", new)
        self.assertEqual(new[new.index("--memory-mib") + 1], "8192")
        self.assertEqual(new[new.index("--case") + 1:], ("C0.5", "F0.5-C0.5", "F1-C0.5"))
        self.assertNotIn("--memory-mib", regular)
        sample = {"status": "measured", "memory_limit_mib": 6656, "peak_rss_bytes": 5300 << 20,
                  "elapsed_s": 400.0, "exit_code": 0, "violations": []}
        report = {"schema": "woodpile.mesh-qualification.v1", "solver_status": "NOT VERIFIED",
                  "memory_mib": 8192, "seconds": 600,
                  "trials": {key: dict(sample) for key in new[new.index("--case") + 1:]}}

        def output():
            return ("WOODPILE_REPORT " + json.dumps(report) + "\n").encode()

        self.assertEqual(authoring._woodpile_report(scope, output()), report)
        for invalid in (
            {"peak_rss_bytes": 7000 << 20}, {"elapsed_s": 601}, {"exit_code": 137},
            {"violations": ["invalid_tetrahedra"]},
        ):
            with self.subTest(invalid=invalid):
                report["trials"]["C0.5"] = {**sample, **invalid}
                with self.assertRaises(authoring.BuildControlError):
                    authoring._woodpile_report(scope, output())

    def test_woodpile_report_requires_complete_trials_from_this_scope(self):
        import docker_authoring_contract_checks as authoring

        report = {"schema": "woodpile.mesh-qualification.v1", "solver_status": "NOT VERIFIED",
                  "trials": {"A": {"status": "measured"}, "B": {"status": "measured"}},
                  "locality": {"pass": True}}
        output = ("native noise\nWOODPILE_REPORT " + json.dumps(report) + "\n").encode()
        self.assertEqual(authoring._woodpile_report("woodpile-qualify-AB", output), report)
        for scope, data in (("woodpile-qualify-R1", output), ("woodpile-qualify-AB", b""),
                            ("woodpile-qualify-AB", output + output)):
            with self.assertRaises(authoring.BuildControlError):
                authoring._woodpile_report(scope, data)

    def test_dispatches_only_literal_gsg_preparation_scope(self):
        recipe = ('python "/ignored/scripts/docker_volume_checks.py" '
                  "--source-root '/selected/worktree' --scope 'gsg-preparation'")
        result = self.dispatch(recipe)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout),
                         ['--source-root', '/selected/worktree', '--scope', 'gsg-preparation'])
        for suffix in ("; echo MUST_NOT_RUN", " --modules test_other", "-extra"):
            rejected = self.dispatch(recipe + suffix)
            self.assertEqual(rejected.returncode, 2)
            self.assertNotIn("MUST_NOT_RUN", rejected.stdout)

    def test_dispatches_literal_antenna_scope_as_fixed_argv(self):
        source_root = '/selected/$(printf literal);worktree'
        recipe = ('python "/ignored/scripts/docker_volume_checks.py" '
                  f"--source-root '{source_root}' --scope 'frontend-antenna'")
        result = self.dispatch(recipe)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), ['--source-root', source_root, '--scope', 'frontend-antenna'])

    def test_dispatches_only_exact_activation_history_scope(self):
        recipe = ('python "/ignored/scripts/docker_volume_checks.py" '
                  "--source-root '/selected' --scope 'activation-history'")
        result = self.dispatch(recipe)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout),
                         ['--source-root', '/selected', '--scope', 'activation-history'])
        for invalid in (recipe + '; printf injected', recipe.replace('activation-history', 'activation-history-extra')):
            rejected = self.dispatch(invalid)
            self.assertEqual(rejected.returncode, 2)
            self.assertFalse(rejected.stdout.strip())

    def test_dispatches_literal_field_map_scope_as_fixed_argv(self):
        recipe = ('python "/ignored/scripts/docker_volume_checks.py" '
                  "--source-root '/selected' --scope 'frontend-field-map'")
        result = self.dispatch(recipe)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout),
                         ['--source-root', '/selected', '--scope', 'frontend-field-map'])

    def test_dispatches_closed_material_and_authoring_scopes(self):
        for scope in ('storage-integrity', 'storage-lifecycle', 'storage-p0', 'storage-p1', 'storage-p2',
                      'storage-p3', 'storage-p4', 'fdm-cuda-prescribed-mel', 'fdm-cuda-single-layer', 'fdm-cuda-relax-stop',
                      'static-field-probes', 'authoring-contracts', 'magnetoelastic-contracts', 'magnetoelastic-native-contracts',
                      'material-library-contracts',
                      'material-library-python-contracts', 'magnetic-textures-contracts', 'frontend-magnetic-textures',
                      'frontend-materials', 'frontend-materials-full'):
            with self.subTest(scope=scope):
                recipe = ('python "/ignored/scripts/docker_volume_checks.py" '
                          f"--source-root '/selected' --scope '{scope}'")
                result = self.dispatch(recipe)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(result.stdout), ['--source-root', '/selected', '--scope', scope])
                self.assertEqual(self.dispatch(recipe.replace(scope, scope + '-extra')).returncode, 2)

    def test_dispatches_only_exact_field_map_source_scope(self):
        recipe = ('python "/ignored/scripts/docker_volume_checks.py" '
                  "--source-root '/selected' --scope 'frontend-field-map-source'")
        result = self.dispatch(recipe)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout),
                         ['--source-root', '/selected', '--scope', 'frontend-field-map-source'])
        rejected = self.dispatch(recipe.replace('frontend-field-map-source',
                                                'frontend-field-map-source-extra'))
        self.assertEqual(rejected.returncode, 2)
        self.assertFalse(rejected.stdout.strip())

    def test_dispatches_only_the_fixed_analyze_models_suite(self):
        recipe = ('python "/ignored/scripts/docker_volume_checks.py" '
                  "--source-root '/selected' --scope 'analyze-model-contracts'")
        self.assertEqual(self.dispatch(recipe).returncode, 0)
        self.assertEqual(self.dispatch(recipe + " --cargo 'extra'").returncode, 2)
        self.assertEqual(self.dispatch(recipe + "; true").returncode, 2)

    def test_analyze_models_uses_only_the_admitted_cargo_home(self):
        import os
        from unittest import mock
        import check_analyze_models as models
        from docker_qa_target import QA_TARGET

        private, shared = "/build/cargo", "/opt/fullmag/shared-cargo"
        for home, declared, allowed in (
            (private, None, True), (shared, shared, True),
            (shared, None, False), (private, shared, False),
            ("/tmp/wrong", "/tmp/wrong", False),
        ):
            env = {"CARGO_HOME": home, "CARGO_TARGET_DIR": QA_TARGET}
            if declared:
                env["FULLMAG_SHARED_CARGO_HOME"] = declared
            with self.subTest(home=home, declared=declared), mock.patch.dict(os.environ, env, clear=True), \
                    mock.patch.object(Path, "cwd", return_value=Path("/opt/fullmag/source")), \
                    mock.patch.object(models.subprocess, "run", side_effect=InterruptedError) as build:
                with self.assertRaises(InterruptedError if allowed else RuntimeError):
                    models.main()
                self.assertEqual(build.call_count, int(allowed))

    def test_analyze_models_requires_rust_and_real_python_api_parity(self):
        import docker_authoring_contract_checks as authoring

        backend = {'Id': 'a' * 64, 'Image': 'image', 'State': {'Health': {'Status': 'healthy'}, 'StartedAt': 'same'},
                   'Mounts': [{'Destination': path, 'Type': 'volume', 'Name': 'control'}
                              for path in ('/build', '/opt/fullmag/control')]}
        for report, success in ((b'Ran 8 tests in 0.1s\nOK', True),
                                (b'Ran 8 tests in 0.1s\nOK (skipped=1)', False),
                                (b'Ran 0 tests in 0.1s\nOK', False)):
            with self.subTest(report=report):
                control = mock.MagicMock(project='selected', volume='control')
                receipt = {}
                control.operation.return_value.__enter__.return_value = {'root': 'trial', 'receipt': receipt}
                runs = [
                    subprocess.CompletedProcess([], 0, stdout=b'test result: ok. 37 passed; 0 failed; 0 ignored;', stderr=b''),
                    subprocess.CompletedProcess([], 0, stdout=b'', stderr=report),
                ]
                with mock.patch.object(authoring.codegen, '_running_service', return_value=('a' * 12, backend)), \
                        mock.patch.object(authoring, 'admit_backend_mounts'), \
                        mock.patch.object(authoring, 'admit_cargo_home', return_value='/build/cargo'), \
                        mock.patch.object(authoring, '_source_hashes', return_value={}), \
                        mock.patch.object(authoring, '_analyze_package', return_value={'commit': 'a' * 40}) as binding, \
                        mock.patch.object(authoring, 'docker_capture', side_effect=lambda *args, **kwargs: _completed_guest(runs.pop(0), args)) as capture, \
                        mock.patch('builtins.print'):
                    self.assertEqual(authoring.run(control, Path('.'), {}, scope='analyze-model-contracts'),
                                     0 if success else 1)
                    self.assertEqual(binding.call_count, 2)
                    self.assertIn('fullmag-analytical-models', capture.call_args_list[0].args)
                    self.assertIn('/opt/fullmag/source/scripts/check_analyze_models.py',
                                  capture.call_args_list[1].args)
                    self.assertEqual(receipt['state'], 'succeeded' if success else 'failed-confirmed')
                    self.assertEqual(receipt['runtime_qualification'] == 'NOT VERIFIED', not success)

    def test_dispatches_only_fixed_frontend_analyze_suite(self):
        recipe = ('python "/ignored/scripts/docker_volume_checks.py" '
                  "--source-root '/selected' --scope 'frontend-analyze'")
        self.assertEqual(self.dispatch(recipe).returncode, 0)
        for invalid in (recipe + " --files 'extra.ts'", recipe + "; true",
                        recipe.replace('frontend-analyze', 'frontend-analyze-extra')):
            self.assertEqual(self.dispatch(invalid).returncode, 2)

    def test_dispatches_only_exact_telemetry_source_scope(self):
        recipe = ('python "/ignored/scripts/docker_volume_checks.py" '
                  "--source-root '/selected' --scope 'frontend-telemetry-source'")
        result = self.dispatch(recipe)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout),
                         ['--source-root', '/selected', '--scope', 'frontend-telemetry-source'])
        for invalid in (recipe + '; printf injected',
                        recipe.replace('frontend-telemetry-source', 'frontend-telemetry-source-extra')):
            rejected = self.dispatch(invalid)
            self.assertEqual(rejected.returncode, 2)
            self.assertFalse(rejected.stdout.strip())

    def test_rejects_scope_suffix_extra_files_and_composite_commands(self):
        recipe = 'python "/ignored/scripts/docker_volume_checks.py" --source-root \'/selected\' --scope \'frontend-antenna\''
        for candidate in (recipe + '; printf injected', recipe + " --files 'arbitrary.ts'",
                          recipe.replace('frontend-antenna', 'frontend-antenna-extra'),
                          recipe.replace('frontend-antenna', 'frontend-antenna; printf injected')):
            with self.subTest(candidate=candidate):
                result = self.dispatch(candidate)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertFalse(result.stdout.strip())

    def test_dispatches_pinned_oracle_as_one_literal_argument(self):
        source = "/selected/$(printf literal);worktree"
        wheel = "/opt/fullmag/control/verification/task/mpmath-1.3.0-py3-none-any.whl"
        recipe = ('python "/ignored/scripts/docker_volume_checks.py" '
                  f"--source-root '{source}' --scope 'all' --oracle-wheel '{wheel}'")
        result = self.dispatch(recipe)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), [
            '--source-root', source, '--scope', 'all', '--oracle-wheel', wheel,
        ])
        for suffix in ("; printf injected", " --oracle-wheel '/other.whl'"):
            rejected = self.dispatch(recipe + suffix)
            self.assertEqual(rejected.returncode, 2, rejected.stderr)
            self.assertFalse(rejected.stdout.strip())


@unittest.skipIf(os.name == 'nt', 'Container wheel filesystem is POSIX')
class OracleWheelBindingTests(unittest.TestCase):
    def setUp(self):
        import hashlib
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        self.source = self.root / 'source'
        self.pin = self.source / 'scripts/antenna_triangle_surface_oracle.py'
        self.pin.parent.mkdir(parents=True)
        self.directory = self.root / 'verification'
        self.wheel = self.directory / 'task/mpmath-1.3.0-py3-none-any.whl'
        self.wheel.parent.mkdir(parents=True)
        self.wheel.write_bytes(b'registered fixture wheel')
        self.digest = hashlib.sha256(self.wheel.read_bytes()).hexdigest()
        self.pin.write_text('WHEEL_SHA = ' + repr(self.digest) + '\n')
        patcher = mock.patch.object(checks, '_ORACLE_WHEEL_ROOT', self.directory)
        patcher.start()
        self.addCleanup(patcher.stop)

    def binding(self):
        return checks._oracle_wheel_binding(self.source, str(self.wheel))

    def test_accepts_pinned_file_and_records_its_identity(self):
        binding = self.binding()
        self.assertEqual(binding['sha256'], self.digest)
        verified = checks._verify_oracle_wheel(binding, self.source)
        self.assertEqual(verified['path'], str(self.wheel))
        self.assertEqual(verified['sha256'], self.digest)
        self.assertEqual(checks._verify_oracle_wheel(binding, self.source), verified)
        self.assertIsNone(checks._oracle_wheel_binding(self.source, None))

    def test_rejects_unbound_or_noncanonical_references(self):
        for reference in (
            str(self.root / self.wheel.name),
            str(self.directory / '../task' / self.wheel.name),
            str(self.directory / 'task' / 'other.whl'),
            str(self.directory / 'task:extra' / self.wheel.name),
            str(self.directory) + '//task/' + self.wheel.name,
        ):
            with self.subTest(reference=reference), self.assertRaises(checks.BuildControlError):
                checks._oracle_wheel_binding(self.source, reference)

    def test_rejects_wrong_bytes_changed_pin_symlink_and_oversize(self):
        binding = self.binding()
        self.wheel.write_bytes(b'changed')
        with self.assertRaisesRegex(checks.BuildControlError, 'digest'):
            checks._verify_oracle_wheel(binding, self.source)
        self.wheel.write_bytes(b'registered fixture wheel')
        self.pin.write_text('WHEEL_SHA = ' + repr('f' * 64) + '\n')
        with self.assertRaisesRegex(checks.BuildControlError, 'binding'):
            checks._verify_oracle_wheel(binding, self.source)
        self.pin.write_text('WHEEL_SHA = ' + repr(self.digest) + '\n')
        target = self.directory / 'wheel-copy'
        self.wheel.rename(target)
        self.wheel.symlink_to(target)
        with self.assertRaisesRegex(checks.BuildControlError, 'canonical'):
            checks._verify_oracle_wheel(binding, self.source)
        self.wheel.unlink()
        self.wheel.write_bytes(b'x' * (2 * 1024 * 1024 + 1))
        with self.assertRaisesRegex(checks.BuildControlError, 'bounded'):
            checks._verify_oracle_wheel(binding, self.source)

    def test_rejects_a_mutated_reference_without_reading_another_file(self):
        binding = self.binding()
        for update in ({'sha256': 'f' * 64}, {'extra': True}, {'source_sha256': 'f' * 64}):
            with self.subTest(update=update), self.assertRaises(checks.BuildControlError):
                checks._verify_oracle_wheel({**binding, **update}, self.source)

    def test_rejects_oracle_for_other_scopes_before_storage(self):
        for suffix in (['--scope', 'frontend-tools'], ['--offline', '--modules', 'test_fixture']):
            with self.subTest(suffix=suffix), \
                 mock.patch.object(checks.sys, 'argv', ['checks', '--source-root', str(self.source),
                     '--oracle-wheel', str(self.wheel), *suffix]), \
                 mock.patch.object(checks.storage, 'resolve_layout') as resolve:
                with self.assertRaisesRegex(checks.BuildControlError, 'only.*all'):
                    checks.main()
            resolve.assert_not_called()





class InitialOfflineImageTests(unittest.TestCase):
    def test_image_is_bound_to_selected_attempt_source_and_compose(self):
        identity = {'project_name': 'fullmag-worktree-test', 'source_root': '/source',
                    'worktree_id': 'test', 'project_id': 'project'}
        image = 'sha256:' + 'a' * 64
        receipt = {'phase': 'development', 'attempt': 'b' * 32,
                   'compose_project': identity['project_name'],
                   'inputs': {'source_root': '/source', 'source_worktree_id': 'test',
                              'source_project_id': 'project', 'image_id': image}}
        document = {'name': identity['project_name'], 'services': {'backend': {'image': image}}}
        self.assertEqual(checks._initial_offline_image(receipt, document, identity, 'b' * 32), image)
        for field, value in [('source_root', '/foreign'), ('source_worktree_id', 'foreign'),
                             ('source_project_id', 'foreign'), ('image_id', 'mutable:tag')]:
            bad = copy.deepcopy(receipt)
            bad['inputs'][field] = value
            with self.subTest(field=field), self.assertRaises(checks.BuildControlError):
                checks._initial_offline_image(bad, document, identity, 'b' * 32)
        with self.assertRaises(checks.BuildControlError):
            checks._initial_offline_image(receipt, document, identity, 'c' * 32)
        bad_document = copy.deepcopy(document)
        bad_document['services']['backend']['image'] = 'sha256:' + 'd' * 64
        with self.assertRaises(checks.BuildControlError):
            checks._initial_offline_image(receipt, bad_document, identity, 'b' * 32)


if __name__ == '__main__':
    unittest.main()
