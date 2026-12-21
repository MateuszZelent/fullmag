"""Preview or close one failed woodpile check whose stdout write timed out.

Only the original control container can drop its lease. This command never
promotes results, runs a solver, changes the live package, or stops a service.
"""
from __future__ import annotations

import argparse
import hashlib
import inspect
import json
import os
from pathlib import Path
import re
import sys


def finalize(control, build, proc, request, apply_sha):
    """Run inside the pinned backend, with its exact build and control mounts."""
    import fcntl
    import hashlib
    import json
    import os
    from pathlib import Path
    import re
    import stat
    import ctypes

    def check(ok, message):
        if not ok:
            raise RuntimeError(message)

    def obj(value):
        return json.dumps(value, sort_keys=True, separators=(',', ':'), allow_nan=False).encode()+b'\n'

    def digest(raw):
        return hashlib.sha256(raw).hexdigest()

    def regular(path):
        st = path.lstat()
        check(stat.S_ISREG(st.st_mode) and st.st_nlink == 1 and st.st_size <= 16*1024*1024,
              'Not a bounded regular file: '+path.name)
        return st

    def read(path):
        before = regular(path)
        with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), 'rb') as stream:
            check(os.path.samestat(before, os.fstat(stream.fileno())), 'Changed file identity')
            raw = stream.read(before.st_size+1)
        after = regular(path)
        check(os.path.samestat(before, after) and len(raw) == before.st_size == after.st_size
              and before.st_mtime_ns == after.st_mtime_ns, 'Concurrent write to '+path.name)
        return raw

    def write(path, raw, expected=None):
        # Each candidate belongs to one pinned attempt. Resume only a byte prefix
        # of the same payload. Never overwrite an unknown or aliased partial file.
        tmp = root/('.woodpile-'+path.name)
        partial = read(tmp) if os.path.lexists(tmp) else b''
        check(raw.startswith(partial), 'Unrecognized staged document')
        flags = os.O_WRONLY | os.O_APPEND | os.O_NOFOLLOW | os.O_NONBLOCK
        if not os.path.lexists(tmp):
            flags |= os.O_CREAT | os.O_EXCL
        with os.fdopen(os.open(tmp, flags, 0o600), 'ab') as out:
            check(os.path.samestat(regular(tmp), os.fstat(out.fileno())), 'Staging file changed')
            out.write(raw[len(partial):])
            out.flush()
            os.fsync(out.fileno())
        check(read(tmp) == raw, 'Staging content differs')
        if expected is None:
            # Linux renameat2(RENAME_NOREPLACE) publishes a single-link file atomically.
            libc = ctypes.CDLL(None, use_errno=True)
            if libc.renameat2(-100, os.fsencode(tmp), -100, os.fsencode(path), 1) != 0:
                code = ctypes.get_errno()
                raise OSError(code, os.strerror(code), str(path))
        else:
            check(read(path) == expected, 'Changed destination: '+path.name)
            os.replace(tmp, path)
        os.fsync(directory)
        fd = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)

    def idle():
        for row in proc.iterdir():
            if not row.name.isdigit() or int(row.name) == os.getpid():
                continue
            try:
                argv = (row/'cmdline').read_bytes()
            except FileNotFoundError:
                check(not row.exists(), 'Inconclusive process observation')
                continue
            binary = os.path.basename(argv.split(b'\0', 1)[0])
            check(binary not in (b'cmake', b'make', b'gmake', b'ninja', b'cc1plus', b'nvcc',
                                 b'ptxas', b'cicc', b'ld', b'cargo', b'rustc') and not any(
                s in argv for s in (b'relaxation_contracts.py', b'fem_relaxation_source_contract',
                                    b'fem_relaxation_energy_derivative_contract',
                                    b'/build/verification/authoring-contracts/', b'.fullmag-backend-runtime.lock')),
                'Live checker or build descendant: '+row.name)

    token = request['attempt']
    check(re.fullmatch('[a-f0-9]{32}', token), 'Invalid attempt')
    phase = control/'verification'
    root = phase/'attempts'/token
    lock = build/'.fullmag-backend-runtime.lock'
    owner = control/'operation.lock'
    check(all(p.resolve(strict=True) == p for p in (control, root, build)), 'Unexpected path alias')
    regular(lock)
    regular(owner)
    directory = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    descriptors = [directory]
    try:
        for path in (lock, owner):
            descriptors.append(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK))
        for fd in descriptors[:2]:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)

        def guard():
            for fd, path in zip(descriptors, (root, lock, owner)):
                check(os.path.samestat(os.fstat(fd), path.lstat()), 'Lock identity changed')
            try:
                fcntl.flock(descriptors[2], fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                pass
            else:
                raise RuntimeError('No live controller owns operation.lock')
            check(read(control/'active') == (token+'\n').encode(), 'Active owner changed')
            check(not os.path.lexists(control/'cache-retirement/closing.json'), 'Retirement in progress')
            names = {p.name for p in root.iterdir()}
            staging = {'.woodpile-'+name for name in ('unknown-receipt.json','receipt.json','current.json','terminal.json')}
            check(base <= names <= base | {'unknown-receipt.json'} | staging, 'Unexpected writer, log or terminal')
            for name in names & staging:
                regular(root/name)
            idle()

        base = {'receipt.json', 'build.log', 'stdout.log'}
        guard()
        receipt = root/'receipt.json'
        archive = root/'unknown-receipt.json'
        current = phase/'current.json'
        verified = phase/'verified.json'
        raw = read(archive) if archive.exists() else read(receipt)
        check(digest(raw) == request['receipt_sha256'], 'Original receipt does not match preview')
        original = json.loads(raw)
        expected = dict(schema='fullmag.docker-build-operation.v1', phase='verification', attempt=token,
                        state='outcome-unknown-resources-retained', helper_container='fullmag-control-'+token,
                        control_volume=request['volume'], compose_project=request['project'],
                        scope='woodpile-relaxation-contracts', runtime_qualification='NOT VERIFIED',
                        qualification='Isolated FEM source and energy derivative tests in the selected backend',
                        build_data_qualification='NOT VERIFIED', image_id=request['image'],
                        container_id=request['backend_id'][:12],
                        error='Docker observation exceeded its time/output budget during write_bytes (timeout=90s); daemon resources retained')
        check(all(original.get(k) == v for k,v in expected.items()) and 'exit_code' not in original
              and original.get('control_namespace','') == request.get('namespace','')
              and original.get('namespace_registry_sha256') == request.get('namespace_registry_sha256'),
              'Not the exact interrupted woodpile verification')
        inputs = original['inputs']
        package = original['fdm_cuda_package']
        arch = original['cuda_architectures']
        check(inputs and all(original.get(k) == v for k,v in inputs.items())
              and {'commands','container_id','image_id','fdm_cuda_package','scope','cuda_architectures'} <= inputs.keys()
              and package.get('package_receipt_sha256') == request['package']
              and re.fullmatch('[a-f0-9]{64}', package['snapshot']) and re.fullmatch('[1-9][0-9]{1,2}-real',arch)
              and original['commands'] == [request['command']+[package['snapshot'],arch]],
              'Verification command, backend or package changed')
        log = read(root/'stdout.log')
        check(read(root/'build.log') == b'' and digest(log) == request['stdout_sha256']
              and log.endswith(b'PASS: FEM relaxation source contract\n')
              and b'PASS: FEM relaxation energy derivative matrix' not in log,
              'Incomplete stdout identity or different result')
        for artifact in (b'libfullmag_fem.so', b'fem_relaxation_source_contract',
                         b'fem_relaxation_energy_derivative_contract'):
            check(len(re.findall(rb'(?m)^'+re.escape(artifact)+rb' [0-9a-f]{64}$',log)) == 1,
                  'Missing or ambiguous compiled artifact')
        prior = read(verified)
        previous = json.loads(prior)
        check(previous['state'] == 'succeeded' and previous['phase'] == 'verification'
              and previous['compose_project'] == request['project'] and previous['control_volume'] == request['volume']
              and previous['attempt'] != token and previous['finished_at'] <= original['started_at'] < original['finished_at'],
              'Prior verification or timeline changed')
        plan = dict(request, verified_sha256=digest(prior), action='record-interrupted-verification-failure')
        plan['plan_sha256'] = digest(obj(plan))
        failed = dict(original, state='failed-confirmed', exit_code=None, verification_outcome='interrupted',
                      error='Verification interrupted while recording stdout. Native result unavailable. Rerun both checks.',
                      reconciliation=plan)
        final = obj(failed)
        observed = read(receipt)
        pointer = read(current)
        check((observed == raw and pointer == prior) or
              (archive.exists() and observed == final and pointer in (prior,final)),
              'Unexpected receipt or newer current record')
        if apply_sha is None:
            return plan
        check(apply_sha == plan['plan_sha256'], 'Reviewed preview changed')
        guard()
        if not archive.exists():
            write(archive, raw)
        check(read(archive) == raw, 'Original evidence missing')
        if observed != final:
            write(receipt, final, raw)
        if pointer != final:
            write(current, final, prior)
        guard()
        check(read(receipt) == read(current) == final and read(verified) == prior and read(archive) == raw
              and read(root/'stdout.log') == log and read(root/'build.log') == b'', 'Evidence changed before commit')
        # Last publication wakes the original helper. Never remove the active marker here.
        write(root/'terminal.json', final)
        return dict(plan, terminal_sha256=digest(final), state='failed-confirmed')
    finally:
        for fd in descriptors:
            os.close(fd)


def check_incident(project, token, receipt, stdout, helper):
    # This one-off permission is bound to the reviewed evidence, not a class of leases.
    if (project, token, receipt, stdout, helper) != (
        'fullmag-worktree-fullmag-4121bd06141fec66', '737f1d03e5ab4fffbf77035d11e22bc7',
        '6a9f7b853e2e783c13fe772f1a62814df69789650c9d5ba9c127c2dbea2f0a0f',
        '08f8366c16445c9f2cdc88075255a5e686f8b9d6e5688a82c505501bd8f8733c',
        '8764d3df8ce5922b970af849bfe15e860b35401b3da041eaf8a46a953c0ea4ea',
    ):
        raise RuntimeError('This procedure is restricted to the approved woodpile incident')


def check_build_mount(mount, volume, subpath):
    if mount != {'name':volume, 'subpath':subpath}:
        raise RuntimeError('The selected backend build lock is outside its private subpath')


def check_consumers(ids, helper, backend, frontend):
    if len(set(ids)) != 3 or len(ids) != 3 or set(ids) != {helper,backend,frontend}:
        raise RuntimeError('Another control-volume consumer or missing pinned service')


def host_idle(source, proc=Path('/proc')):
    for row in proc.iterdir():
        if not row.name.isdigit() or int(row.name) == os.getpid():
            continue
        try:
            for word in (row/'cmdline').read_bytes().split(b'\0'):
                arg = Path(os.fsdecode(word))
                if arg.name not in ('docker_volume_checks.py', 'docker_authoring_contract_checks.py'):
                    continue
                actual = arg if arg.is_absolute() else (row/'cwd').resolve(strict=True)/arg
                if actual.resolve() == source/'scripts'/arg.name:
                    raise RuntimeError('Original verification controller is still running: '+row.name)
        except FileNotFoundError:
            if row.exists():
                raise RuntimeError('Could not establish controller absence')


def run(args):
    import fullmag_storage
    import docker_dev_codegen as codegen
    from docker_authoring_contract_checks import WOODPILE_COMMANDS
    from docker_build_control import BuildControl, docker_capture, toolchain_configuration
    from docker_claimed_checks_reconcile import wait_original_helper
    from docker_compose_identity import compose_project_identity
    from docker_volume_activation_reconcile import _validate_helper_logged
    from docker_volume_reconcile import fingerprint, require

    selected = args.source_root.resolve(strict=True)
    require(sys.platform.startswith('linux') and selected == Path(__file__).resolve().parents[1],
            'Select the original Linux/WSL task checkout')
    require(re.fullmatch('[a-f0-9]{32}', args.attempt) and all(
        re.fullmatch('[a-f0-9]{64}', value)
        for value in (args.receipt_sha256,args.stdout_sha256,args.helper_id)
    ), 'Full attempt, original receipt, stdout and helper pins required')
    if args.apply_sha256 is not None:
        require(re.fullmatch('[a-f0-9]{64}', args.apply_sha256), 'Exact preview SHA required')
    identity = compose_project_identity(fullmag_storage.resolve_layout(selected, 'docker-all-gpu'))
    project = identity['project_name']
    check_incident(project, args.attempt, args.receipt_sha256, args.stdout_sha256, args.helper_id)
    config = toolchain_configuration(selected, identity)
    image = config['services']['fem-gpu-toolchain']['build']['args']['FULLMAG_CUDA_BASE_IMAGE']
    control = BuildControl(identity, image)
    owner = {'receipt':dict(phase='verification',attempt=args.attempt,helper_container='fullmag-control-'+args.attempt)}
    helper = control._inspect_operation_helper(owner, expected_id=args.helper_id)
    _validate_helper_logged(helper)
    pin = codegen._inspect(helper)
    require(pin['Id'] == helper and pin['RestartCount'] == 0 and not pin['State']['Restarting'],
            'Original helper restarted')
    _, backend = codegen._running_service(project,'backend',identity,selected,control.namespace)
    _, frontend = codegen._running_service(project,'frontend',identity,selected,control.namespace)
    volumes = codegen._inspect_technical_volumes(project,backend,frontend,control.namespace)
    check_build_mount(volumes['mounts']['backend']['/build'], control.volume, control.subpath('private/backend'))
    require(backend['Config']['User'] == '65532:65532' and
            backend['State']['Health']['Status'] == 'healthy' and backend['RestartCount'] == 0 and
            all(codegen._mount_for(backend,path)['Name'] == control.volume for path in ('/build','/opt/fullmag/control')),
            'Unhealthy or replaced backend, user or mount')
    b = backend['Id']
    receipt, provenance, receipt_sha, binary = codegen._backend_documents(b)
    codegen._validate_backend(receipt,provenance,receipt_sha,binary)
    request = dict(schema='fullmag.close-interrupted-woodpile-verification.v1',
        attempt=args.attempt,project=project,volume=control.volume,namespace=control.namespace,
        namespace_registry_sha256=control.namespace_registry_sha256,
        helper_id=helper,helper_started=pin['State']['StartedAt'],helper_config=fingerprint(pin),
        backend_id=b,image=backend['Image'],backend_started=backend['State']['StartedAt'],
        backend_config=fingerprint(backend),frontend_id=frontend['Id'],package=receipt_sha,
        command=list(WOODPILE_COMMANDS['woodpile-relaxation-contracts'][0]),
        receipt_sha256=args.receipt_sha256,stdout_sha256=args.stdout_sha256,
        controller_sha256=hashlib.sha256(Path(__file__).read_bytes()).hexdigest())
    # No extra writer may be waiting to publish a timed-out log. Do not start a helper here.
    host_idle(selected)
    consumers = docker_capture('ps','-a','--no-trunc','-q','--filter','volume='+control.volume)
    check_consumers(consumers.stdout.decode().split(),helper,b,frontend['Id'])
    control._inspect_operation_helper(owner, expected_id=helper)
    code = ('import json,sys\nfrom pathlib import Path\n'+inspect.getsource(finalize)+
            "\nprint(json.dumps(finalize(Path('/opt/fullmag/control'),Path('/build'),Path('/proc'),"
            "json.loads(sys.argv[1]),json.loads(sys.argv[2]))))\n")
    response = docker_capture('exec','-i','--user','65532:65532',b,'/usr/local/bin/python3','-B','-',
                              json.dumps(request),json.dumps(args.apply_sha256),data=code.encode(),timeout=180)
    result = json.loads(response.stdout)
    if args.apply_sha256 is not None:
        require(result['plan_sha256'] == args.apply_sha256 and result['state'] == 'failed-confirmed',
                'Failure publication not confirmed')
        wait_original_helper(control, dict(Id=helper,StartedAt=request['helper_started']))
        root = 'verification/attempts/'+args.attempt+'/'
        for name,expected in [(root+'unknown-receipt.json',args.receipt_sha256),
                              (root+'terminal.json',result['terminal_sha256']),
                              (root+'receipt.json',result['terminal_sha256']),
                              ('verification/current.json',result['terminal_sha256']),
                              ('verification/verified.json',result['verified_sha256'])]:
            require(hashlib.sha256(control.read_bytes(name)).hexdigest() == expected, 'Read-back differs: '+name)
        result['original_helper_released'] = True
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--source-root', type=Path, required=True)
    for pin in ('attempt','receipt-sha256','stdout-sha256','helper-id'):
        parser.add_argument('--'+pin,required=True)
    parser.add_argument('--apply-sha256',help='Omit for read-only preview. Requires its exact plan digest.')
    print(json.dumps(run(parser.parse_args()),indent=2,sort_keys=True))


if __name__ == '__main__':
    main()
