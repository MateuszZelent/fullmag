"""An interrupted verification can only become a recorded failure under its own lease."""
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import docker_woodpile_verification_close as close


def enc(v):
    return json.dumps(v, sort_keys=True).encode()+b'\n'


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


class ControllerGuardTests(unittest.TestCase):
    @unittest.skipUnless(os.name == 'posix','Bash dispatcher')
    def test_shell_dispatches_only_the_original_checkout_and_complete_pins(self):
        import subprocess
        import sys
        root = Path(__file__).resolve().parents[1]
        with tempfile.TemporaryDirectory() as name:
            stub = Path(name)/'probe'
            stub.write_text(f'#!{sys.executable}\nimport sys,json\n'
                            'if sys.argv[1:2] != ["-c"]: print(json.dumps(sys.argv[1:]))\n')
            stub.chmod(0o700)
            env = dict(os.environ, FULLMAG_STORAGE_PYTHON=str(stub))
            script = root/'scripts/docker_woodpile_verification_close.py'
            args = ['--source-root',str(root),'--attempt','a'*32,'--receipt-sha256','b'*64,
                    '--stdout-sha256','c'*64,'--helper-id','d'*64]
            def run(words):
                body = f'python3 "{script}" ' + ' '.join(x if x.startswith('--') else repr(x) for x in words)
                return subprocess.run(['bash',str(root/'scripts/just_storage_shell.sh'),body],
                                      env=env,capture_output=True,text=True)
            for pins in (args,args+['--apply-sha256','e'*64]):
                p=run(pins)
                self.assertEqual(p.returncode,0,p.stderr)
                self.assertEqual(json.loads(p.stdout),['-B',str(script),*pins])
            for bad in (args[:-1],args+['--apply-sha256','x'],[args[0],'/other',*args[2:]]):
                self.assertEqual(run(bad).returncode,2)

    def test_one_incident_only_and_exact_backend_mount(self):
        with self.assertRaises(RuntimeError):
            close.check_incident('fullmag-worktree-other', 'f'*32, '0'*64, 'c'*64, 'd'*64)
        with self.assertRaises(RuntimeError):
            close.check_build_mount({'name':'correct','subpath':'wrong'}, 'correct', 'private/backend')
        close.check_build_mount({'name':'correct','subpath':'private/backend'}, 'correct', 'private/backend')

    def test_controller_rejects_an_extra_writer_even_if_stopped(self):
        for ids in (['a','b','c','d'], ['a','b'], ['a','b','b']):
            with self.assertRaises(RuntimeError):
                close.check_consumers(ids,'a','b','c')
        close.check_consumers(['c','a','b'],'a','b','c')

    def test_active_manager_from_same_checkout_blocks_even_with_relative_invocation(self):
        with tempfile.TemporaryDirectory() as name:
            tree = Path(name)
            proc = tree/'proc'
            row = proc/'654321'
            row.mkdir(parents=True)
            (row/'cwd').symlink_to(tree)
            (row/'cmdline').write_bytes(b'python3\0-B\0scripts/docker_volume_checks.py\0--scope\0woodpile-relaxation-contracts')
            with self.assertRaises(RuntimeError):
                close.host_idle(tree, proc)
            (row/'cmdline').write_bytes(b'python3\0-B\0/other/scripts/docker_volume_checks.py\0')
            close.host_idle(tree, proc)


@unittest.skipUnless(os.name == 'posix', 'Linux backend filesystem semantics')
class CloseInterruptedVerification(unittest.TestCase):
    def setUp(self):
        import fcntl
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        base = Path(tmp.name)
        self.control, self.build, self.proc = (base / x for x in ('control','build','proc'))
        self.token = 'a'*32
        self.phase = self.control/'verification'
        self.root = self.phase/'attempts'/self.token
        for p in (self.root,self.build,self.proc):
            p.mkdir(parents=True)
        self.owner = (self.control/'operation.lock').open('wb')
        self.addCleanup(self.owner.close)
        fcntl.flock(self.owner, fcntl.LOCK_EX | fcntl.LOCK_NB)
        (self.control/'active').write_text(self.token+'\n')
        (self.build/'.fullmag-backend-runtime.lock').touch()
        self.old = enc(dict(state='succeeded', phase='verification', attempt='9'*32,
                            compose_project='test',control_volume='private',finished_at=1.))
        for name in ('current.json','verified.json'):
            (self.phase/name).write_bytes(self.old)
        self.log = (b'libfullmag_fem.so '+b'b'*64+b'\n'
                    b'fem_relaxation_source_contract '+b'c'*64+b'\n'
                    b'fem_relaxation_energy_derivative_contract '+b'd'*64+b'\n'
                    b'PASS: FEM relaxation source contract\n')
        (self.root/'build.log').touch()
        (self.root/'stdout.log').write_bytes(self.log)
        self.request = dict(attempt=self.token,project='test',volume='private',helper_id='b'*64,
                            backend_id='c'*64,image='sha256:'+'1'*64,package='2'*64,
                            command=['python','tests/fem_woodpile_validation/relaxation_contracts.py'],
                            stdout_sha256=sha(self.log))
        package=dict(package_receipt_sha256=self.request['package'],snapshot='3'*64)
        fields=dict(scope='woodpile-relaxation-contracts',commands=[self.request['command']+['3'*64,'86-real']],
                    container_id='c'*12,image_id=self.request['image'],fdm_cuda_package=package,
                    cuda_architectures='86-real',runtime_qualification='NOT VERIFIED')
        self.record = dict(schema='fullmag.docker-build-operation.v1',attempt=self.token,
                           phase='verification',state='outcome-unknown-resources-retained',
                           started_at=2.,finished_at=3.,compose_project='test',control_volume='private',
                           helper_container='fullmag-control-'+self.token,
                           qualification='Isolated FEM source and energy derivative tests in the selected backend',
                           build_data_qualification='NOT VERIFIED',
                           error='Docker observation exceeded its time/output budget during write_bytes (timeout=90s); daemon resources retained',
                           inputs=fields,**fields)
        self.original = enc(self.record)
        self.set_receipt(self.original)

    def set_receipt(self, raw):
        (self.root/'receipt.json').write_bytes(raw)
        self.request['receipt_sha256']=sha(raw)

    def observe(self, apply=None):
        return close.finalize(self.control,self.build,self.proc,self.request,apply)

    def snapshot(self):
        return {p:p.read_bytes() for p in self.control.rglob('*') if p.is_file()}

    def test_preview_is_read_only_and_only_owner_can_release(self):
        before=self.snapshot()
        plan=self.observe()
        self.assertEqual(self.snapshot(),before)
        self.assertEqual(plan,self.observe())
        with self.assertRaises(RuntimeError):
            self.observe('f'*64)
        self.assertEqual(self.snapshot(),before)
        self.observe(plan['plan_sha256'])
        self.assertEqual((self.root/'unknown-receipt.json').read_bytes(),self.original)
        final=(self.root/'terminal.json').read_bytes()
        self.assertEqual(final,(self.root/'receipt.json').read_bytes())
        self.assertEqual(final,(self.phase/'current.json').read_bytes())
        result=json.loads(final)
        self.assertEqual(result['state'],'failed-confirmed')
        self.assertIsNone(result['exit_code'])
        self.assertEqual(result['runtime_qualification'],'NOT VERIFIED')
        self.assertEqual(result['reconciliation']['plan_sha256'],plan['plan_sha256'])
        self.assertEqual((self.phase/'verified.json').read_bytes(),self.old)
        self.assertEqual((self.control/'active').read_text(),self.token+'\n')
        self.assertEqual((self.root/'stdout.log').read_bytes(),self.log)
        self.assertFalse((self.root/'stderr.log').exists())
        with self.assertRaises(RuntimeError):
            self.observe(plan['plan_sha256'])

    def test_rejects_other_failures_and_unrelated_owners_even_with_fresh_hashes(self):
        for k,v in [('phase','iteration'), ('scope','woodpile-rust-contracts'),('attempt','e'*32),
                    ('helper_container','other'), ('compose_project','other'),('control_volume','other'),
                    ('state','succeeded'), ('state','running'), ('error','during execute'),
                    ('runtime_qualification','PASS'), ('exit_code',0),('container_id','f'*12),
                    ('commands',[['echo','untrusted']]), ('inputs',{}),('started_at',4.)]:
            with self.subTest(key=k,value=v):
                self.set_receipt(enc({**self.record,k:v}))
                with self.assertRaises(RuntimeError):
                    self.observe()
        self.assertFalse((self.root/'terminal.json').exists())

    def test_stale_evidence_foreign_writers_and_aliases_block_publication(self):
        token=self.observe()['plan_sha256']
        for p in [self.root/'stdout.log',self.root/'build.log',self.root/'receipt.json',
                  self.control/'active',self.phase/'current.json',self.phase/'verified.json',
                  self.root/'terminal.json',self.root/'stderr.log',self.root/'.publish.late']:
            with self.subTest(path=p):
                old=p.read_bytes() if p.exists() else None
                p.write_bytes(b'drift')
                before=self.snapshot()
                with self.assertRaises((RuntimeError,ValueError)):
                    self.observe(token)
                self.assertEqual(before,self.snapshot())
                if old is None:
                    p.unlink()
                else:
                    p.write_bytes(old)
        alias=self.root/'stdout.log'
        alias.unlink()
        alias.symlink_to(self.root/'build.log')
        with self.assertRaises((RuntimeError,OSError)):
            self.observe(token)

    def test_unavailable_build_or_directory_lock_and_missing_owner(self):
        import fcntl
        for path in (self.build/'.fullmag-backend-runtime.lock',self.root):
            fd=os.open(path,os.O_RDONLY)
            try:
                fcntl.flock(fd,fcntl.LOCK_EX|fcntl.LOCK_NB)
                with self.assertRaises((RuntimeError,BlockingIOError)):
                    self.observe()
            finally:
                os.close(fd)
        self.owner.close()
        with self.assertRaises(RuntimeError):
            self.observe()

    def test_live_wrapper_compiler_or_test_is_not_an_interrupted_result(self):
        p=self.proc/'7123'
        p.mkdir()
        for argv in (b'python3\0tests/fem_woodpile_validation/relaxation_contracts.py',
                     b'cmake\0--build\0/build/verification/authoring-contracts/tmp/relaxation-test',
                     b'/tmp/fem_relaxation_energy_derivative_contract',b'cc1plus\0foo'):
            with self.subTest(argv=argv):
                (p/'cmdline').write_bytes(argv)
                with self.assertRaises(RuntimeError):
                    self.observe()

    def test_failure_during_fsync_can_resume_without_dropping_the_lease(self):
        plan = self.observe()['plan_sha256']
        with mock.patch('os.fsync', side_effect=OSError('late write error')), self.assertRaises(OSError):
            self.observe(plan)
        self.assertEqual((self.control/'active').read_text(), self.token+'\n')
        self.assertFalse((self.root/'terminal.json').exists())
        self.assertEqual(self.observe()['plan_sha256'], plan)
        self.observe(plan)
        self.assertEqual((self.root/'unknown-receipt.json').read_bytes(), self.original)
        self.assertEqual((self.root/'terminal.json').stat().st_nlink, 1)

    def test_safe_retry_between_receipt_and_terminal(self):
        token=self.observe()['plan_sha256']
        original=os.replace
        def fail(src,dst):
            if Path(dst).name=='current.json':
                raise OSError('simulated interrupted publication')
            original(src,dst)
        with mock.patch('os.replace',side_effect=fail), self.assertRaises(OSError):
            self.observe(token)
        self.assertFalse((self.root/'terminal.json').exists())
        self.assertEqual((self.root/'unknown-receipt.json').read_bytes(),self.original)
        self.assertEqual(self.observe()['plan_sha256'],token)
        self.observe(token)
        self.assertEqual((self.root/'receipt.json').read_bytes(),(self.root/'terminal.json').read_bytes())
