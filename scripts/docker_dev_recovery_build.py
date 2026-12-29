"""Build or promote one pinned repair package in the existing failed backend, without serving."""
from __future__ import annotations

import argparse
import hashlib
import inspect
import json
from pathlib import Path
import re
import subprocess

from docker_build_control import BuildControl, BuildControlError, canonical, docker_capture, mirror_console
from docker_compose_identity import validate_source_labels
from docker_dev_host import docker_argv


def require(condition, message):
    if not condition:
        raise ValueError(message)


def validate_terminal(process, owner):
    require(process.get('schema') == 'fullmag.docker-process-tree.v1'
            and process.get('state') in {'shutdown_unknown', 'failed_outcome_retained'}
            and type(process.get('api_pid')) is int and process['api_pid'] > 0
            and type(process.get('api_exit_code')) is int,
            'An exact terminal API process receipt is required')
    require(owner.get('schema_version') == 'runtime_service_owner.v1' and owner.get('state') == 'failed',
            'An exact Failed native owner is required')
    children = owner.get('children')
    require(isinstance(children, list) and len(children) == 2
            and all(isinstance(child, dict) for child in children)
            and {child.get('role') for child in children} == {'compute', 'preparation'}
            and all(child.get('status') in {'exited_success', 'exited_failure'}
                    and type(child.get('pid')) is int and child['pid'] > 0 for child in children),
            'Both scheduler children must be terminal')


def validate_diagnostic_build(process, owner):
    """Admit build-only work; never reinterpret Unknown as Failed or Drained."""
    require(process.get('schema') == 'fullmag.docker-process-tree.v1'
            and process.get('state') == 'failed_outcome_retained'
            and process.get('api_diagnostic_only') is True
            and type(process.get('api_pid')) is int and process['api_pid'] > 0
            and 'api_exit_code' not in process and 'terminal_service_owner' not in process
            and process.get('runtime_pid') is None,
            'An exact retained diagnostic API receipt is required')
    require(process.get('error') == 'runtime service owner observation failed during supervision: runtime service owner is not ready',
            'Diagnostic build requires the supported runtime supervision failure')
    require(owner.get('schema_version') == 'runtime_service_owner.v1'
            and owner.get('state') in {'unknown','failed'}, 'Build-only recovery requires an unchanged Unknown or terminal Failed owner')
    pin = process.get('service_owner')
    require(isinstance(pin, dict) and pin.get('state') == 'ready', 'The original Ready owner pin is required')
    children = owner.get('children')
    require(isinstance(children, list) and len(children) == 2
            and all(isinstance(child, dict) and set(child) == {'role', 'pid', 'status'} for child in children)
            and {child.get('role') for child in children} == {'compute', 'preparation'}
            and all(type(child.get('pid')) is int and child['pid'] > 0
                    and child.get('status') in {'running', 'unknown', 'exited_success', 'exited_failure'}
                    for child in children), 'Unknown owner child identities are incomplete')
    require({(child['role'], child['pid']) for child in children}
            == {(child['role'], child['pid']) for child in pin.get('children', [])},
            'Unknown owner children differ from the Ready pin')
    if owner['state']=='failed':
        require(all(c['status'] in {'exited_success','exited_failure'} for c in children), 'Failed build owner children must be terminal')
    expected = dict(pin, state=owner['state'], heartbeat_at=owner.get('heartbeat_at'), children=children)
    require(owner == expected, 'Unknown owner differs from its original Ready identity')


def validate_backend(actual, identity, backend_id, image_id):
    require(actual.get('Id') == backend_id and actual.get('Image') == image_id,
            'Backend container or image pin differs')
    state = actual.get('State', {})
    labels = actual.get('Config', {}).get('Labels', {})
    require(state.get('Running') is True and not state.get('Restarting')
            and labels.get('com.docker.compose.project') == identity['project_name']
            and labels.get('com.docker.compose.service') == 'backend',
            'The existing running backend of the selected group is required')
    validate_source_labels(actual, identity)
    mounts = actual.get('Mounts', [])
    source = [mount for mount in mounts if mount.get('Destination') == '/opt/fullmag/source']
    require(len(source) == 1 and source[0].get('Type') == 'bind' and source[0].get('RW') is False,
            'The selected backend source must remain a readonly bind')


def validate_other_cache_consumers(profile, rows, backend_id):
    import docker_backend_volume_cache as cache
    cache._assert_no_active_consumers(profile,
        [row for row in rows if row['Id'] != backend_id])


def validate_claimed_build_snapshot(pin, ledger, observed, *, observed_exit=False):
    """Build-only authority: one dead consumed claim, never a release proof."""
    required = {'schema_version', 'identity', 'consumed_launch_token', 'catalog_revision',
                'expected_task', 'files'}
    require(isinstance(pin, dict) and set(pin) == required
            and pin['schema_version'] == ('fullmag.observed-worker-build-pin.v1' if observed_exit
                                          else 'fullmag.claimed-interruption-build-pin.v1'),
            'Claimed build pin schema differs')
    identity = pin['identity']
    ids = {'store_id', 'host_id', 'run_id', 'task_id', 'attempt_id', 'ownership_epoch',
           'resource_id', 'lease_token', 'reservation_request_sha256',
           'reservation_before_sha256', 'lease_before_sha256', 'runtime_generation_sha256'}
    require(isinstance(identity, dict) and set(identity) == ids, 'Claimed build identity fields differ')
    for key in ('run_id', 'task_id', 'attempt_id', 'resource_id', 'lease_token'):
        require(isinstance(identity[key], str) and re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]{0,199}', identity[key]),
                'Claimed build store identity is invalid: ' + key)
    require(type(identity['ownership_epoch']) is int and identity['ownership_epoch'] > 0,
            'Claimed build epoch must be positive')
    require(isinstance(identity['store_id'], str) and re.fullmatch(r'sha256:[0-9a-f]{64}', identity['store_id'])
            and isinstance(identity['host_id'], str) and bool(identity['host_id'].strip()),
            'Claimed build store/host identity is invalid')
    sha = lambda value: hashlib.sha256(json.dumps(value, sort_keys=True, separators=(',', ':'),
                                                 ensure_ascii=False, allow_nan=False).encode()).hexdigest()
    for key in ('reservation_request_sha256', 'reservation_before_sha256', 'lease_before_sha256', 'runtime_generation_sha256'):
        require(isinstance(identity[key], str) and re.fullmatch(r'[0-9a-f]{64}', identity[key]),
                'Claimed build digest is invalid: ' + key)
    require(isinstance(pin['consumed_launch_token'], str)
            and re.fullmatch(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', pin['consumed_launch_token'])
            and pin['consumed_launch_token'] != '00000000-0000-0000-0000-000000000000',
            'Claimed build requires the exact consumed token')
    roles = {'catalog', 'lease', 'started', 'inbox', 'supervisor_slot', 'launch'}
    if observed_exit:
        roles |= {'worker_identity', 'observation', 'cleanup'}
    require(isinstance(pin['files'], dict) and set(pin['files']) == roles
            and set(observed) == roles, 'Claimed build evidence roles differ')
    values = {}
    for role in sorted(roles):
        binding = pin['files'][role]
        raw = observed[role]
        require(isinstance(binding, dict) and set(binding) == {'path', 'sha256'}
                and isinstance(binding['sha256'], str) and re.fullmatch(r'[0-9a-f]{64}', binding['sha256'])
                and isinstance(raw, bytes) and 0 < len(raw) <= 8*1024*1024
                and hashlib.sha256(raw).hexdigest() == binding['sha256'],
                'Claimed build evidence changed: ' + role)
        values[role] = json.loads(raw)
    rows = ledger.get('reservations')
    require(isinstance(rows, list) and all(isinstance(row, dict) for row in rows),
            'Claimed build ledger reservations are invalid')
    active = [row for row in rows if row.get('state') != 'released']
    require(len(active) == 1, 'Claimed build requires exactly one occupied reservation')
    reservation = active[0]
    reservation_identity = {key: identity[key] for key in ('store_id', 'run_id', 'task_id', 'resource_id', 'lease_token')}
    reservation_identity['owner'] = {'kind': 'solver', 'attempt_id': identity['attempt_id'],
                                     'ownership_epoch': identity['ownership_epoch']}
    require(reservation.get('identity') == reservation_identity and reservation.get('state') == 'committed'
            and reservation.get('host_id') == identity['host_id']
            and reservation.get('request_sha256') == identity['reservation_request_sha256']
            and reservation.get('runtime_generation_sha256') == identity['runtime_generation_sha256']
            and sha(reservation) == identity['reservation_before_sha256']
            and reservation.get('worker_launch_gate') == {'state': 'consumed', 'token': pin['consumed_launch_token']},
            'Claimed build reservation or consumed gate differs')
    lease = values['lease']
    require(lease.get('state') == 'active' and sha(lease) == identity['lease_before_sha256']
            and all(lease.get(key) == identity[key] for key in ('run_id', 'task_id', 'attempt_id', 'ownership_epoch', 'resource_id', 'lease_token')),
            'Claimed build exact active lease differs')
    catalog, task = values['catalog'], pin['expected_task']
    require(type(pin['catalog_revision']) is int and pin['catalog_revision'] > 0
            and catalog.get('run_id') == identity['run_id'] and catalog.get('revision') == pin['catalog_revision']
            and isinstance(catalog.get('tasks'), list)
            and [t for t in catalog['tasks'] if t.get('task_id') == identity['task_id']] == [task]
            and task.get('lifecycle') in ('running', 'stopping')
            and all(task.get(key) == identity[key] for key in ('task_id', 'attempt_id', 'ownership_epoch', 'resource_id')),
            'Claimed build running catalog identity differs')
    claim_id = {key: identity[key] for key in ('run_id', 'task_id', 'attempt_id', 'ownership_epoch', 'lease_token')}
    started = values['started'].get('identity', {})
    inbox = values['inbox'].get('payload', {})
    # ExecutionStarted stores TaskClaim (with the initial LeaseRequest), while
    # the protocol inbox stores ClaimIdentity. Do not equate those DTOs.
    started_claim = started.get('claim', {})
    started_lease = started_claim.get('lease', {})
    require(started.get('schema_version') == 'fullmag.accepted_worker_execution.v1'
            and isinstance(started_claim, dict)
            and set(started_claim) == {'run_id', 'task_id', 'attempt_id', 'ownership_epoch', 'lease'}
            and all(started_claim.get(key) == identity[key]
                    for key in ('run_id', 'task_id', 'attempt_id', 'ownership_epoch'))
            and isinstance(started_lease, dict)
            and set(started_lease) == {'resource_id', 'kind', 'budget', 'lease_token', 'heartbeat_sequence'}
            and all(started_lease.get(key) == identity[key] for key in ('resource_id', 'lease_token'))
            and started_lease.get('kind') == lease.get('kind')
            and started_lease.get('budget') == lease.get('budget')
            and type(started_lease.get('heartbeat_sequence')) is int
            and started_lease['heartbeat_sequence'] == 0
            and type(started.get('start_sequence')) is int
            and started['start_sequence'] > 0
            and inbox.get('claim') == claim_id and inbox.get('pending') is None
            and values['inbox'].get('payload_sha256') == sha(inbox),
            'Claimed build Started/inbox identity differs')
    slot = values['supervisor_slot']
    require(slot.get('schema_version') == ('fullmag.accepted_worker_supervisor_slot.v4' if observed_exit
                                           else 'fullmag.accepted_worker_supervisor_slot.v3')
            and type(slot.get('process_id')) is int and slot['process_id'] > 0
            and isinstance(slot.get('process_start_token'), str) and bool(slot['process_start_token'])
            and type(slot.get('max_concurrency')) is int and slot['max_concurrency'] == 1
            and all(slot.get(key) == identity[key] for key in ('run_id', 'task_id', 'resource_id')),
            'Claimed build exact sole supervisor slot differs')
    require(values['launch'].get('schema_version') == 'runtime_service_launch.v1'
            and values['launch'].get('state') == 'ready'
            and type(values['launch'].get('pid')) is int and values['launch']['pid'] > 0,
            'Claimed build original service launch differs')
    if observed_exit:
        wait, cleanup, worker = values['observation'], values['cleanup'], values['worker_identity']
        owner_sha = pin['files']['supervisor_slot']['sha256']
        require(wait.get('schema_version') == 'fullmag.accepted_worker_exit_observation.v1'
                and cleanup.get('schema_version') == 'fullmag.accepted_worker_tree_cleanup.v1'
                and worker.get('schema_version') == 'fullmag.accepted_worker_process_identity.v1'
                and cleanup.get('raw_sha256') == pin['files']['observation']['sha256']
                and cleanup.get('owner_sha256') == wait.get('owner_sha256') == owner_sha,
                'Worker observation, cleanup or owner digest differs')
        common = {'owner_sha256', 'supervisor_process_id', 'supervisor_start_token', 'boot_id',
                  'pid_namespace', 'cgroup_namespace', 'mount_namespace', 'slot_device', 'slot_inode',
                  'claim', 'lease', 'process_id', 'process_start_token', 'worker_cgroup_path',
                  'worker_cgroup_identity', 'worker_cgroup_root_path', 'worker_cgroup_root_identity'}
        base = common | {'schema_version', 'observed_at'}
        require(set(worker) == base and set(wait) == base | {
                    'unix_wait_status', 'timed_out', 'stop_requested', 'control_failure_reason'}
                and all(worker[key] == wait[key] for key in common)
                and all(type(wait[key]) is int and wait[key] > 0 and wait[key] == cleanup.get(key)
                        for key in ('slot_device', 'slot_inode'))
                and wait['supervisor_process_id'] == slot['process_id']
                and wait['supervisor_start_token'] == slot['process_start_token']
                and type(wait['process_id']) is int and wait['process_id'] > 0
                and wait['process_id'] != slot['process_id']
                and isinstance(wait['process_start_token'], str) and wait['process_start_token']
                and task['lifecycle'] == 'running' and wait['claim'] == started_claim,
                'Observed worker, supervisor, claim or slot identity differs')
        initial = wait['lease']
        require(isinstance(lease.get('host_launch_binding'), dict)
                and lease['host_launch_binding'].get('runtime_generation_sha256') == identity['runtime_generation_sha256']
                and type(lease.get('heartbeat_sequence')) is int and lease['heartbeat_sequence'] >= 0
                and isinstance(initial, dict) and initial.get('heartbeat_sequence') == 0
                and dict(initial, heartbeat_sequence=lease['heartbeat_sequence'],
                         heartbeat_at=lease.get('heartbeat_at')) == lease,
                'Observed lease differs beyond confirmed heartbeats')
        status = wait['unix_wait_status']
        require(type(status) is int and 0 < status <= 0xff00 and status & 0xff == 0
                and wait['timed_out'] is False and wait['stop_requested'] is False
                and wait['control_failure_reason'] is None,
                'Observed worker must have exited normally with a nonzero exit code')
        applied = inbox.get('applied')
        require(isinstance(applied, list) and all(isinstance(item, dict) and item.get('claim') == claim_id
                and item.get('command', {}).get('kind') in ('prepare', 'start', 'heartbeat') for item in applied)
                and [item.get('sequence') for item in applied if item['command']['kind'] == 'start']
                    == [started['start_sequence']],
                'Observed exit needs one matching applied Start without cancellation or retry')
    return values


def validate_pending_build_snapshot(pin, ledger, observed):
    """Build-only authority for one immutable admission with an unused permit."""
    require(set(pin) == {'schema_version','identity','expected_task','reservation_sha256','files'}
            and pin['schema_version'] == 'fullmag.pending-admission-build-pin.v1', 'Pending admission pin schema differs')
    identity=pin['identity']
    require(set(identity)=={'store_id','run_id','task_id','attempt_id','ownership_epoch','resource_id','lease_token'}, 'Pending admission identity differs')
    for key in ('run_id','task_id','attempt_id','resource_id','lease_token'):
        require(isinstance(identity[key],str) and re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]{0,199}',identity[key]), 'Unsafe pending identity')
    require(type(identity['ownership_epoch']) is int and identity['ownership_epoch']>0
            and re.fullmatch(r'sha256:[0-9a-f]{64}',identity['store_id']), 'Invalid pending epoch/store')
    digest=lambda value: hashlib.sha256(json.dumps(value,sort_keys=True,separators=(',',':'),ensure_ascii=False,allow_nan=False).encode()).hexdigest()
    rows=ledger.get('reservations');require(isinstance(rows,list) and all(isinstance(r,dict) for r in rows), 'Invalid pending ledger')
    active=[r for r in rows if r.get('state')!='released'];require(len(active)==1,'Pending build requires one occupied reservation')
    row=active[0];rid={k:identity[k] for k in ('store_id','run_id','task_id','resource_id','lease_token')};rid['owner']={'kind':'solver','attempt_id':identity['attempt_id'],'ownership_epoch':identity['ownership_epoch']}
    require(row.get('identity')==rid and row.get('state') in {'tentative', 'committed'} and row.get('worker_launch_gate')=={'state':'pending'}
            and digest(row)==pin['reservation_sha256'], 'Pending reservation/gate changed')
    require(set(observed)==set(pin['files'])=={'catalog','lease','admission','launch'}, 'Pending build file roles differ')
    values={}
    for role,raw in observed.items():
        require(isinstance(raw,bytes) and 0<len(raw)<=8*1024*1024
                and hashlib.sha256(raw).hexdigest()==pin['files'][role]['sha256'], 'Pending evidence changed: '+role)
        values[role]=json.loads(raw)
    lease=values['lease'];admission=values['admission'];catalog=values['catalog']
    require(lease.get('schema_version')=='resource_lease.v1' and lease.get('state')=='active'
            and all(lease.get(k)==identity[k] for k in ('run_id','task_id','attempt_id','ownership_epoch','resource_id','lease_token'))
            and lease.get('heartbeat_sequence')==0, 'Pending lease identity changed')
    tasks=[t for t in catalog.get('tasks',[]) if t.get('task_id')==identity['task_id']]
    require(catalog.get('run_id')==identity['run_id'] and len(tasks)==1 and tasks[0]==pin['expected_task'], 'Pending catalog changed')
    task=tasks[0]
    require(task.get('lifecycle')=='preparing' and task.get('attempt_id')==identity['attempt_id']
            and task.get('ownership_epoch')==identity['ownership_epoch'] and task.get('resource_id')==identity['resource_id']
            and not task.get('artifact_ids') and task.get('coordinator_genesis') is None
            and task.get('coordinator_watermark') is None and task.get('resolved_input_fingerprint') is None, 'Pending task progressed')
    require(admission.get('schema_version')=='task_admission.v1' and admission.get('task')==task
            and admission.get('lease')==lease and isinstance(admission.get('resolved_inputs_snapshot'),dict), 'Immutable pending admission differs')
    require(values['launch'].get('schema_version')=='runtime_service_launch.v1'
            and values['launch'].get('state')=='ready', 'Pending launch identity differs')
    return values


RUNTIME = r'''
import argparse, contextlib, ctypes, fcntl, os, re, stat, subprocess, sys, tempfile, time
sys.path.insert(0, '/opt/fullmag')
import backend_dev as backend
import runtime_service as runtime


def read(path):
    backend._assert_no_links(path, 'recovery build evidence')
    data, metadata = backend._read_regular(path, 'recovery build evidence', 8*1024*1024)
    require(metadata.st_nlink == 1, 'Evidence must be one regular file')
    return data


def no_runtime(process, owner, diagnostic_api_only=False):
    forbidden = {process['api_pid'], owner['pid'], *(child['pid'] for child in owner['children'])}
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit() or int(entry.name) == os.getpid():
            continue
        try:
            status = (entry/'stat').read_text().rsplit(')', 1)[1].split()[0]
            if status == 'Z':
                continue
            args = (entry/'cmdline').read_bytes().split(b'\0')
            program = Path(os.fsdecode(args[0])).name
        except (FileNotFoundError, ProcessLookupError):
            continue
        if diagnostic_api_only and int(entry.name) == process['api_pid']:
            continue
        require(int(entry.name) not in forbidden and not program.startswith('fullmag')
                and program not in {'cargo', 'rustc', 'make', 'cmake', 'ninja', 'nvcc', 'cc1', 'cc1plus'},
                'An API, owner, scheduler or native Fullmag process is still alive')


@contextlib.contextmanager
def claimed_build_locks(request, paths):
    """A build may borrow no capacity: retain the exact occupied claim locks."""
    if request.get('claimed_interruption_build') is None:
        yield
        return
    require(request.get('diagnostic_api_only') is True,
            'Claimed build permit requires diagnostic-only mode')
    root = Path(os.environ.get('FULLMAG_HOST_LEDGER_ROOT', '/host-ledger/ledger'))
    with contextlib.ExitStack() as locks:
        for path in (root/'WRITER.lock', paths.store/'WRITER.lock'):
            backend._assert_no_links(path, 'claimed build writer lock')
            fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
            locks.callback(os.close, fd)
            before = os.fstat(fd)
            require(stat.S_ISREG(before.st_mode) and before.st_nlink == 1,
                    'Claimed build writer lock is not one regular inode')
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            after = path.stat()
            require((before.st_dev, before.st_ino) == (after.st_dev, after.st_ino),
                    'Claimed build writer lock inode changed')
        yield


def claimed_build_evidence(pin, paths, ledger, owner, observed_exit=False):
    if pin.get('schema_version')=='fullmag.pending-admission-build-pin.v1':
        return pending_build_evidence(pin, paths, ledger, owner)
    require(isinstance(pin, dict) and isinstance(pin.get('identity'), dict),
            'Claimed build pin is missing its identity')
    identity = pin['identity']
    for key in ('run_id', 'task_id', 'attempt_id', 'resource_id', 'lease_token'):
        require(isinstance(identity.get(key), str)
                and re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]{0,199}', identity[key]),
                'Invalid claimed build path identity')
    require(type(identity.get('ownership_epoch')) is int and identity['ownership_epoch'] > 0,
            'Invalid claimed build epoch')
    run = paths.store/'runs'/identity['run_id']
    epoch = run/'worker-attempts'/identity['task_id']/identity['attempt_id']/('epoch-'+str(identity['ownership_epoch']))
    slot = paths.store/'supervisor-slots'/('resource-'+hashlib.sha256(identity['resource_id'].encode()).hexdigest())/'owner.v2.json'
    fixed = {'catalog': run/'run_catalog.json',
             'lease': run/'resource_leases'/identity['resource_id']/(identity['lease_token']+'.json'),
             'started': epoch/'worker_execution_started.v1.json',
             'supervisor_slot': slot,
             'launch': runtime.runtime_services_root(paths)/'LAUNCH.json'}
    if observed_exit:
        # Never reinterpret a missing wait or cleanup as a supervisor interruption.
        fixed.update(observation=slot.parent/'worker-exit-observation.v1.json',
                     worker_identity=slot.parent/'worker-process-identity.v1.json',
                     cleanup=slot.parent/'worker-tree-cleanup.v1.json')
        require(set(slot.parent.iterdir()) == {path for path in fixed.values() if path.parent == slot.parent},
                'Observed exit requires the complete, exclusive v4 slot')
    files = pin.get('files')
    require(isinstance(files, dict) and set(files) == set(fixed) | {'inbox'},
            'Claimed build file roles differ')
    inbox = Path(files['inbox'].get('path', ''))
    require(inbox.parent == run/'worker_inbox'
            and re.fullmatch(r'[0-9a-f]{64}\.json', inbox.name), 'Claimed build inbox path differs')
    fixed['inbox'] = inbox
    observed, hashes = {}, {}
    for role, path in fixed.items():
        require(isinstance(files[role], dict) and files[role].get('path') == str(path),
                'Claimed build evidence path differs: '+role)
        observed[role] = read(path)
        hashes[str(path)] = hashlib.sha256(observed[role]).hexdigest()
    values = validate_claimed_build_snapshot(pin, ledger, observed, observed_exit=observed_exit)
    if observed_exit:
        wait = values['observation']
        metadata = slot.parent.stat()
        root = Path(os.environ['FULLMAG_WORKER_CGROUP_ROOT'])
        backend._assert_no_links(root, 'observed worker cgroup root')
        cgroup = root.stat()
        leaf = Path(wait['worker_cgroup_path'])
        require(wait['boot_id'] == Path('/proc/sys/kernel/random/boot_id').read_text().strip()
                and all(wait[field] == os.readlink('/proc/self/ns/'+name) for field, name in (
                    ('pid_namespace', 'pid'), ('mount_namespace', 'mnt'), ('cgroup_namespace', 'cgroup')))
                and (wait['slot_device'], wait['slot_inode']) == (metadata.st_dev, metadata.st_ino)
                and wait['worker_cgroup_root_path'] == str(root)
                and wait['worker_cgroup_root_identity'] == [cgroup.st_dev, cgroup.st_ino]
                and leaf.parent == root and re.fullmatch(r'fullmag-worker-[0-9a-f-]{36}', leaf.name)
                and not os.path.lexists(leaf) and not Path('/proc', str(wait['process_id'])).exists(),
                'Observed exit must stay in the original namespace with the worker and its cgroup gone')
    require(values['launch']['pid'] == owner['pid'], 'Claimed build launch belongs to another owner')
    require(not Path('/proc', str(values['supervisor_slot']['process_id'])).exists(),
            'Claimed build supervisor is still present')
    require(list((paths.store/'supervisor-slots').glob('*/owner.v2.json')) == [slot],
            'Claimed build requires exactly the pinned sole supervisor slot')
    for family in ('resource_leases', 'preparation_resource_leases'):
        for path in (paths.store/'runs').glob('*/'+family+'/*/*.json'):
            lease = json.loads(read(path))
            if lease.get('state') == 'active':
                require(family == 'resource_leases' and path == fixed['lease'],
                        'Another local lease is active during claimed build')
    # Preserve and CAS every coordinator record, including unacknowledged tails.
    journal = run/'coordinator_journal'
    for path in sorted(journal.glob('*/*.json')):
        hashes[str(path)] = hashlib.sha256(read(path)).hexdigest()
    require(hashes and any(str(journal)+'/' in path for path in hashes),
            'Claimed build requires a durable coordinator journal')
    # No terminal exit artifact may be replaced by the interruption protocol.
    require(not list(epoch.glob('*exit*receipt*.json'))
            and not list(epoch.glob('worker_process_exit*.json')),
            'Claimed build found an existing worker exit receipt')
    for path in (run/'worker_process_exit_receipts').glob('*.json'):
        value = json.loads(read(path))
        require(not all(value.get(key) == identity[key] for key in ('task_id', 'attempt_id', 'ownership_epoch')),
                'Claimed build cannot replace a real worker exit receipt')
        hashes[str(path)] = hashlib.sha256(read(path)).hexdigest()
    return hashes


def pending_build_evidence(pin, paths, ledger, owner):
    require(owner.get('state')=='failed', 'Pending build requires a terminal Failed owner')
    identity=pin['identity']
    for key in ('run_id','task_id','attempt_id','resource_id','lease_token'):
        require(isinstance(identity.get(key),str) and re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]{0,199}',identity[key]), 'Unsafe pending identity')
    require(type(identity.get('ownership_epoch')) is int and identity['ownership_epoch']>0,'Invalid pending epoch')
    run=paths.store/'runs'/identity['run_id']
    fixed={'catalog':run/'run_catalog.json', 'lease':run/'resource_leases'/identity['resource_id']/(identity['lease_token']+'.json'),
           'admission':run/'task_admissions'/identity['task_id']/(identity['attempt_id']+'.json'),
           'launch':runtime.runtime_services_root(paths)/'LAUNCH.json'}
    observed={}
    for role,path in fixed.items():
        require(pin['files'].get(role,{}).get('path')==str(path), 'Pending evidence path differs')
        observed[role]=read(path)
    values=validate_pending_build_snapshot(pin,ledger,observed)
    require(values['launch'].get('pid')==owner['pid'], 'Pending launch belongs to another owner')
    epoch=run/'worker-attempts'/identity['task_id']/identity['attempt_id']/('epoch-'+str(identity['ownership_epoch']))
    require(not os.path.lexists(epoch), 'Pending build found a worker attempt directory')
    require(not list((paths.store/'supervisor-slots').glob('*/owner.v2.json')), 'Pending build found a supervisor')
    hashes={str(fixed[k]):hashlib.sha256(raw).hexdigest() for k,raw in observed.items()}
    for family in ('resource_leases','preparation_resource_leases'):
        for path in (paths.store/'runs').glob('*/'+family+'/*/*.json'):
            raw=read(path);value=json.loads(raw)
            require(value.get('state')!='active' or (family=='resource_leases' and path==fixed['lease']), 'Another local lease is active')
            hashes[str(path)]=hashlib.sha256(raw).hexdigest()
    for family in ('coordinator_journal','worker_inbox','worker_process_exit_receipts'):
        for path in sorted((run/family).rglob('*.json')):
            raw=read(path);value=json.loads(raw);payload=value.get('payload',{});claim=payload.get('claim',payload.get('checkpoint',{}).get('claim',{}))
            require(value.get('task_id')!=identity['task_id'] and claim.get('task_id')!=identity['task_id'], 'Pending admission has execution evidence')
            hashes[str(path)]=hashlib.sha256(raw).hexdigest()
    return hashes


def succeeded_worker_build_evidence(request, paths, reservations):
    """Read-only admission for a candidate, never authority to release or promote."""
    require(request.get('diagnostic_api_only') is True, 'Succeeded proof requires diagnostic build-only mode')
    proof_path = Path(request['succeeded_worker_proof'])
    require(proof_path.is_absolute() and '..' not in proof_path.parts
            and proof_path.is_relative_to(Path('/opt/fullmag/control/verification')),
            'Succeeded proof must be retained in the control verification volume')
    raw = read(proof_path)
    require(hashlib.sha256(raw).hexdigest() == request['succeeded_worker_proof_sha256'], 'Succeeded proof digest differs')
    proof = json.loads(raw)
    require(set(proof) == {'schema','run_id','task_id','attempt_id','ownership_epoch','lease_token',
                           'lease_heartbeat_sequence','store_id','documents'}
            and proof.get('schema') == 'fullmag.succeeded-worker-build-proof.v1', 'Unsupported succeeded build proof')
    claim_keys = ('run_id', 'task_id', 'attempt_id', 'ownership_epoch', 'lease_token')
    claim = {key: proof[key] for key in claim_keys}
    for key in ('run_id', 'task_id', 'attempt_id', 'lease_token'):
        require(isinstance(claim[key], str) and re.fullmatch(r'[A-Za-z0-9_-]+', claim[key]), 'Invalid succeeded identity')
    require(type(claim['ownership_epoch']) is int and claim['ownership_epoch'] > 0
            and type(proof.get('lease_heartbeat_sequence')) is int and proof['lease_heartbeat_sequence'] >= 0,
            'Invalid epoch or heartbeat')
    pins = proof.get('documents')
    require(isinstance(pins, dict) and pins and len(pins) <= 10000, 'Bounded document pins required')
    observed = {str(proof_path): hashlib.sha256(raw).hexdigest()}
    def document(path, binary=False):
        path = Path(path)
        expected = pins.get(str(path))
        require(isinstance(expected, str) and re.fullmatch(r'[0-9a-f]{64}', expected), 'Missing document pin: '+str(path))
        if binary:
            backend._assert_no_links(path, 'succeeded build artifact')
            fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
            with os.fdopen(fd, 'rb') as stream:
                metadata = os.fstat(stream.fileno())
                require(stat.S_ISREG(metadata.st_mode) and metadata.st_nlink == 1, 'Artifact must be a regular unlinked file')
                digest = hashlib.sha256()
                for block in iter(lambda: stream.read(1024*1024), b''):
                    digest.update(block)
                after = os.fstat(stream.fileno())
                require((after.st_ino,after.st_dev,after.st_size,after.st_mtime_ns,after.st_ctime_ns)
                        == (metadata.st_ino,metadata.st_dev,metadata.st_size,metadata.st_mtime_ns,metadata.st_ctime_ns),
                        'Artifact changed while hashing')
            actual = digest.hexdigest()
            result = None
        else:
            content = read(path)
            actual = hashlib.sha256(content).hexdigest()
            result = json.loads(content)
        require(actual == expected, 'Succeeded evidence changed: '+str(path))
        observed[str(path)] = actual
        return result
    def identity(value, keys=claim_keys):
        require(isinstance(value, dict) and all(value.get(k) == claim[k] for k in keys), 'Succeeded evidence identity differs')
    def payload(value):
        body = value['payload']
        digest = hashlib.sha256(json.dumps(body, sort_keys=True, separators=(',', ':'), ensure_ascii=False).encode()).hexdigest()
        require(digest == value.get('payload_sha256'), 'Journal/inbox payload integrity differs')
        return body
    root = paths.store/'runs'/claim['run_id']
    outstanding = [row for row in reservations if row.get('state') != 'released']
    require(len(outstanding) == 1 and outstanding[0].get('state') == 'quarantined', 'Only one quarantined reservation is eligible')
    reservation = outstanding[0]
    host = reservation['identity']
    require(host.get('store_id') == proof.get('store_id') and host['owner'] == {
        'kind': 'solver', 'attempt_id': claim['attempt_id'], 'ownership_epoch': claim['ownership_epoch']}, 'Host reservation owner differs')
    identity(host, ('run_id', 'task_id', 'lease_token'))
    resource = host['resource_id']
    require(isinstance(resource, str) and re.fullmatch(r'[A-Za-z0-9_.-]+', resource), 'Invalid resource identity')
    lease = document(root/'resource_leases'/resource/(claim['lease_token']+'.json'))
    identity(lease)
    require(lease.get('schema_version') == 'resource_lease.v1' and lease.get('state') == 'active'
            and lease.get('resource_id') == resource and lease.get('heartbeat_sequence') == proof['lease_heartbeat_sequence']
            and lease.get('budget') == reservation.get('budget')
            and lease.get('host_launch_binding', {}).get('runtime_generation_sha256') == reservation.get('runtime_generation_sha256')
            and reservation.get('worker_launch_gate', {}).get('state') == 'consumed', 'Lease or consumed launch binding differs')
    catalog = document(root/'run_catalog.json')
    require(catalog.get('schema_version') == 'run_catalog.v1' and catalog.get('run_id') == claim['run_id']
            and len(catalog.get('tasks', [])) == 1, 'Single succeeded task catalog required')
    task = catalog['tasks'][0]
    identity(task, ('task_id', 'attempt_id', 'ownership_epoch'))
    require(task.get('lifecycle') == 'succeeded' and task.get('resource_id') == resource, 'Task is not terminal Succeeded')
    exits = [document(path) for path in (root/'worker_process_exit_receipts').glob('*.json')]
    require(len(exits) == 1, 'Exactly one exit receipt is required')
    exit_receipt = exits[0]
    identity(exit_receipt)
    require(exit_receipt.get('schema_version') == 'worker_process_exit_receipt.v1'
            and exit_receipt.get('status_success') is True and type(exit_receipt.get('exit_code')) is int
            and exit_receipt['exit_code'] == 0 and exit_receipt.get('timed_out') is False
            and exit_receipt.get('stop_requested') is False and exit_receipt.get('resource_id') == resource
            and exit_receipt.get('lease_heartbeat_sequence') == proof['lease_heartbeat_sequence']
            and isinstance(exit_receipt.get('process_start_token'), str)
            and re.fullmatch(r'linux-starttime-[0-9]+', exit_receipt['process_start_token'])
            and type(exit_receipt.get('process_id')) is int and exit_receipt['process_id'] > 0
            and not Path('/proc', str(exit_receipt['process_id'])).exists(), 'Successful reaped worker proof differs')
    inboxes = [payload(document(path)) for path in (root/'worker_inbox').glob('*.json')]
    require(len(inboxes) == 1, 'Exactly one worker inbox is required')
    inbox = inboxes[0]
    identity(inbox['claim'])
    require(inbox.get('schema_version') == 'worker_inbox.v1' and inbox.get('pending') is None, 'Inbox is not settled')
    streams = {}
    for direction in ('command', 'event'):
        rows = [document(path) for path in (root/'coordinator_journal'/direction).glob('*.json')]
        rows.sort(key=lambda row: row['sequence'])
        require(rows and [row['sequence'] for row in rows] == list(range(1,len(rows)+1)), 'Journal sequence gap or duplicate')
        streams[direction] = rows
        for row in rows:
            identity(row)
            require(row.get('schema_version') == 'coordinator_journal.v1' and row.get('direction') == direction, 'Journal direction/schema differs')
            body = payload(row)
            envelope = body['message']['envelope']
            identity(envelope['claim'])
            require(body['message']['direction'] == direction and envelope['sequence'] == row['sequence']
                    and envelope['message_id'] == row['entry_id'], 'Journal envelope differs')
    commands, events = streams['command'], streams['event']
    applied = [row['payload']['message']['envelope'] for row in commands]
    require(inbox.get('applied') == applied and [item['command']['kind'] for item in applied[:2]] == ['prepare','start']
            and all(item['command']['kind'] == 'heartbeat' for item in applied[2:])
            and [item['command']['lease_heartbeat_sequence'] for item in applied[2:]] == list(range(1,proof['lease_heartbeat_sequence']+1)),
            'Applied Start/heartbeat history differs')
    terminal = events[-1]
    checkpoint = terminal['payload']['checkpoint']
    require(terminal.get('terminal') is True and not any(row.get('terminal') for row in events[:-1])
            and terminal['payload']['message']['envelope']['event']['kind'] == 'completed'
            and checkpoint['task']['lifecycle'] == 'succeeded'
            and checkpoint['claim']['lease']['heartbeat_sequence'] == proof['lease_heartbeat_sequence']
            and task['coordinator_watermark'] == {'command_sequence':len(commands),'event_sequence':len(events)}
            and checkpoint['command_sequence'] == len(commands) and checkpoint['event_sequence'] == len(events),
            'Terminal Completed checkpoint differs')
    artifacts = document(root/'artifact_catalog.json')
    require(artifacts.get('schema_version') == 'artifact_catalog.v1' and artifacts.get('run_id') == claim['run_id'], 'Artifact catalog differs')
    entries = artifacts['entries']
    require(len(entries) == 2 and {item['artifact_id'] for item in entries} == set(task['artifact_ids']), 'Complete artifact publication required')
    manifests = [item for item in entries if item['artifact_type'] == 'study_output_manifest']
    require(len(manifests) == 1, 'Exactly one output manifest required')
    for item in entries:
        identity(item, ('task_id', 'attempt_id', 'ownership_epoch'))
        digest = item['content_sha256']
        require(re.fullmatch(r'[0-9a-f]{64}', digest) and item['object_ref'] == digest
                and item['status'] == 'published' and item['required'] is True, 'Published artifact CAS differs')
        obj = paths.store/'objects/sha256'/digest
        if item is manifests[0]:
            manifest = document(obj)
        else:
            document(obj, binary=True)
    identity(manifest, ('run_id','task_id','attempt_id','ownership_epoch'))
    outputs = manifest.get('outputs', [])
    other = next(item for item in entries if item is not manifests[0])
    require(manifest.get('schema_version') == 'study_output_manifest.v3' and len(outputs) == 1
            and all(outputs[0].get(k) == other.get(k) for k in ('artifact_id','object_ref','content_sha256'))
            and outputs[0].get('codec_id') == 'fullmag.antenna.closed_loop_bundle' and outputs[0].get('codec_version') == 'v1',
            'Complete closed-loop output manifest differs')
    require(set(observed)-{str(proof_path)} == set(pins), 'Proof contains unvalidated or missing document pins')
    return observed


def diagnostic_api_evidence(process, owner, paths, claimed_pin=None, request=None):
    request = request or {}
    require(not (claimed_pin is not None and request.get('succeeded_worker_proof')),
            'Claimed and succeeded build authorities cannot be combined')
    import urllib.request
    runtime._validate_terminal_owner(process['service_owner'], state='ready', name='diagnostic build Ready pin')
    runtime._validate_terminal_owner(owner, state=owner['state'], name='diagnostic build retained owner',
        allowed_child_statuses=('running', 'unknown', 'exited_success', 'exited_failure'))
    require(all(not Path('/proc', str(pid)).exists()
                for pid in [owner['pid'], *(child['pid'] for child in owner['children'])]),
            'A native owner or scheduler is still present')
    api = Path('/proc', str(process['api_pid']))
    executable = (api/'exe').resolve(strict=True)
    if executable != backend.PACKAGE_ROOT/'bin'/'fullmag-api':
        require(isinstance(claimed_pin, dict), 'Diagnostic API executable differs')
        control = backend._ensure_package_development_root(backend.PACKAGE_ROOT)
        rotation = backend._read_rotation_journal(backend.PACKAGE_ROOT, control)
        backups = control/backend.PACKAGE_BACKUPS_DIRNAME
        backup = executable.parent.parent
        def rotation_metadata(path):
            require(path.parent == backups
                    and re.fullmatch(r'\.backend-package-backup-[A-Za-z0-9._-]+', path.name),
                    'Diagnostic API executable differs')
            value = json.loads(read(path/'rotation.json'))
            require(isinstance(value, dict) and set(value) == {'schema','state',
                    'old_receipt_sha256','new_receipt_sha256','old_children','new_children'}
                    and value['schema'] == 'fullmag.direct-compose.package-rotation.v1'
                    and value['state'] == 'succeeded', 'Diagnostic API finalized rotation metadata differs')
            return value
        metadata = rotation_metadata(backup)
        require(executable == backup/'bin'/'fullmag-api', 'Diagnostic API executable differs')
        old, old_raw, old_children = backend._validated_package(backup, 'diagnostic API rollback')
        current, current_raw, current_children = backend._validated_package(
            backend.PACKAGE_ROOT, 'diagnostic API successor', exclude_development_control=True)
        current_sha = hashlib.sha256(current_raw).hexdigest()
        require(hashlib.sha256(old_raw).hexdigest() == metadata['old_receipt_sha256']
                and set(old_children) == set(metadata['old_children']) | {'rotation.json'},
                'Diagnostic API rotation package receipts/inventory differ')
        # At most one intermediate verified package is needed while compiling
        # the prepared-request correction. The same fenced API stays alive
        # across both publications; no arbitrary historical package is trusted.
        direct_backup, direct_metadata = backup, metadata
        if metadata['new_receipt_sha256'] != current_sha:
            if rotation is not None:
                require(rotation['state'] == 'committed' and rotation.get('backup') is not None,
                        'Diagnostic API requires a committed rotation')
                direct_backup = Path(rotation['backup'])
                direct_metadata = rotation_metadata(direct_backup)
            else:
                children = list(backups.iterdir())
                require(len(children) <= 64, 'Diagnostic API rollback inventory exceeds bound')
                matches = []
                for path in children:
                    value = rotation_metadata(path)
                    if (value['old_receipt_sha256'] == metadata['new_receipt_sha256']
                            and value['new_receipt_sha256'] == current_sha):
                        matches.append((path, value))
                require(len(matches) == 1, 'Diagnostic API has no unique immediate successor lineage')
                direct_backup, direct_metadata = matches[0]
            intermediate, intermediate_raw, intermediate_children = backend._validated_package(
                direct_backup, 'diagnostic API intermediate rollback')
            require(hashlib.sha256(intermediate_raw).hexdigest() == metadata['new_receipt_sha256']
                    == direct_metadata['old_receipt_sha256']
                    and set(intermediate_children) == set(metadata['new_children']) | {'rotation.json'}
                    and set(intermediate_children) == set(direct_metadata['old_children']) | {'rotation.json'},
                    'Diagnostic API intermediate receipt/inventory differs')
        require(direct_metadata['new_receipt_sha256'] == current_sha
                and set(current_children) == set(direct_metadata['new_children']),
                'Diagnostic API installed successor differs')
        if rotation is not None:
            require(rotation['state'] == 'committed' and rotation.get('backup') == str(direct_backup)
                    and direct_metadata == backend._rotation_metadata_document(rotation),
                    'Diagnostic API pending rotation lineage differs')
            backend._rotation_validate_identity_map(direct_backup, set(rotation['old_children']),
                rotation['old_identity'], 'diagnostic API rollback')
            backend._rotation_validate_identity_map(backend.PACKAGE_ROOT, set(rotation['new_children']),
                rotation['new_identity'], 'diagnostic API successor')
        source = old.get('source', {})
        require(isinstance(process['service_owner'].get('build_commit'), str)
                and re.fullmatch(r'[0-9a-f]{40}', process['service_owner']['build_commit'])
                and isinstance(process['service_owner'].get('build_snapshot'), str)
                and re.fullmatch(r'[0-9a-f]{64}', process['service_owner']['build_snapshot'])
                and source.get('resolved_commit') == process['service_owner']['build_commit']
                and source.get('source_snapshot_sha256') == process['service_owner']['build_snapshot'],
                'Diagnostic API rollback differs from the original Ready build identity')
        artifact = [row for row in old['artifacts'] if row['path'] == 'bin/fullmag-api']
        running, retained = (api/'exe').stat(), executable.stat()
        require(len(artifact) == 1 and (running.st_dev, running.st_ino) == (retained.st_dev, retained.st_ino)
                and hashlib.sha256((api/'exe').read_bytes()).hexdigest() == artifact[0]['sha256'],
                'Diagnostic API rollback executable inode/artifact differs')
    fence = Path(process.get('api_failure_fence', ''))
    require(fence.parent == runtime.process_receipt_path(paths).parent
            and re.fullmatch(r'api-failure-[0-9a-f]{32}\.json', fence.name),
            'Diagnostic API fence path differs')
    raw = read(fence)
    document = json.loads(raw)
    require(document.get('schema') == 'fullmag.api-runtime-failure-fence.v1'
            and document.get('stage') == 'runtime_supervision'
            and document.get('api_pid') == process['api_pid'], 'Diagnostic API fence identity differs')
    require(isinstance(document.get('api_instance_id'), str)
            and re.fullmatch(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', document['api_instance_id']),
            'Diagnostic API incarnation is missing or invalid')
    require(('FULLMAG_API_RUNTIME_FAILURE_FENCE='+str(fence)).encode()
            in (api/'environ').read_bytes().split(b'\0'), 'Diagnostic API environment is not fenced')
    with urllib.request.urlopen('http://127.0.0.1:8081/v2/platform/health', timeout=5) as response:
        health = json.loads(response.read(256*1024))
        require(response.status == 200 and health.get('status') == 'degraded'
                and response.headers.get('x-fullmag-api-instance') == document.get('api_instance_id'),
                'Diagnostic API health or incarnation differs')
    ledger = Path(os.environ.get('FULLMAG_HOST_LEDGER_ROOT', '/host-ledger/ledger'))/'HOST_RESOURCE_LEDGER.json'
    ledger_raw = read(ledger)
    reservations = json.loads(ledger_raw).get('reservations')
    require(isinstance(reservations, list) and all(isinstance(row, dict) for row in reservations), 'Invalid host reservations')
    extra = {}
    observed_exit = request.get('observed_exit') is True
    if observed_exit:
        require(owner['state'] == 'failed' and isinstance(claimed_pin, dict)
                and claimed_pin.get('schema_version') == 'fullmag.observed-worker-build-pin.v1',
                'Observed exit needs its own pin and a terminal Failed owner')
    elif owner['state']=='failed':
        require(isinstance(claimed_pin,dict) and claimed_pin.get('schema_version')=='fullmag.pending-admission-build-pin.v1', 'Failed diagnostic build requires an exact unused admission pin')
    if claimed_pin is not None:
        extra = claimed_build_evidence(claimed_pin, paths, json.loads(ledger_raw), owner, observed_exit)
    elif request.get('succeeded_worker_proof'):
        extra = succeeded_worker_build_evidence(request, paths, reservations)
    else:
        require(all(row.get('state') == 'released' for row in reservations),
                'Diagnostic build requires every retained host reservation to be released')
    return {**extra, str(fence): hashlib.sha256(raw).hexdigest(), str(ledger): hashlib.sha256(ledger_raw).hexdigest()}


def pinned_evidence(request, paths):
    process_raw = read(runtime.process_receipt_path(paths))
    owner_raw = read(runtime.runtime_services_root(paths)/'OWNER.json')
    require(hashlib.sha256(process_raw).hexdigest() == request['process_receipt_sha256']
            and hashlib.sha256(owner_raw).hexdigest() == request['owner_sha256'],
            'Pinned process receipt or Failed owner changed')
    process, owner = json.loads(process_raw), json.loads(owner_raw)
    diagnostic = request.get('diagnostic_api_only', False)
    require(not request.get('succeeded_worker_proof') or diagnostic, 'Succeeded proof requires diagnostic build-only mode')
    extra = {}
    namespace = False
    if request.get('succeeded_worker_proof'):
        namespace = json.loads(read(Path(request['succeeded_worker_proof']))).get('schema') == 'fullmag.succeeded-namespace-build-proof.v1'
    if namespace:
        require(diagnostic, 'Namespace recovery can only build without starting a runtime')
        sys.path.insert(0, '/opt/fullmag/source/scripts')
        import docker_volume_succeeded_namespace_recovery as namespace_recovery
        extra = namespace_recovery.namespace_build_evidence(request, paths, process, owner)
    elif diagnostic:
        validate_diagnostic_build(process, owner)
        extra = diagnostic_api_evidence(process, owner, paths, request.get('claimed_interruption_build'), request)
    else:
        validate_terminal(process, owner)
    if not diagnostic:
        runtime._validate_terminal_owner(owner, state='failed', name='repair build Failed owner',
            allowed_child_statuses=('exited_success', 'exited_failure'))
    require(process.get('accepted_store') == str(paths.store), 'Accepted store binding differs')
    no_runtime(process, owner, diagnostic_api_only=diagnostic)
    records = [runtime.process_receipt_path(paths), runtime.runtime_services_root(paths)/'OWNER.json',
               paths.config, Path('/opt/fullmag/control/backend/runtime-provenance.json'),
               Path(os.environ.get('FULLMAG_HOST_LEDGER_ROOT', '/host-ledger/ledger'))/'HOST_RESOURCE_LEDGER.json']
    return {**extra, **{str(path): hashlib.sha256(read(path)).hexdigest() for path in records}}


def retained_unknown():
    print('recovery-build: outcome unknown; runtime/build guards retained', flush=True)
    while True:
        time.sleep(1)


@contextlib.contextmanager
def runtime_locks(build_lock=True, namespace_request=None):
    paths = runtime.canonical_paths()
    with contextlib.ExitStack() as locks:
        for name in ('STARTUP-GATE.lock', 'LAUNCH.lock', 'OWNER.lock'):
            path = runtime.runtime_services_root(paths)/name
            backend._assert_no_links(path, 'repair build runtime lock')
            fd = os.open(path, os.O_RDWR | os.O_NOFOLLOW)
            locks.callback(os.close, fd)
            metadata = os.fstat(fd)
            require(stat.S_ISREG(metadata.st_mode) and metadata.st_nlink == 1, 'Invalid runtime lock inode')
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            require(path.stat().st_ino == metadata.st_ino and path.stat().st_dev == metadata.st_dev,
                    'Runtime lock inode changed')
        if namespace_request and namespace_request.get('succeeded_worker_proof'):
            proof = json.loads(read(Path(namespace_request['succeeded_worker_proof'])))
            if proof.get('schema') == 'fullmag.succeeded-namespace-build-proof.v1':
                sys.path.insert(0, '/opt/fullmag/source/scripts')
                import docker_volume_succeeded_namespace_recovery as namespace_recovery
                locks.enter_context(namespace_recovery.kernel_lock(
                    Path(os.environ['FULLMAG_HOST_LEDGER_ROOT'])/'WRITER.lock'))
        if build_lock:
            locks.enter_context(backend._runtime_build_lock(Path('/build')))
        yield paths



def archive_superseded(request, paths, before, current):
    pins = request.get('superseded')
    if pins is None:
        return
    source = Path('/opt/fullmag/source/docker/all-in-one')
    source_files = {'FULLMAG_RECOVERY_HELPER_SHA256': source/'backend_candidate_recovery.py',
                    'FULLMAG_RECOVERY_BACKEND_SHA256': source/'backend_dev.py'}
    def verify_sources():
        require({key: hashlib.sha256(read(path)).hexdigest() for key, path in source_files.items()}
                == request['recovery_source_pins'], 'Candidate recovery helper sources changed')
    verify_sources()
    recovery_request = {'schema': 'fullmag.backend-candidate-recovery.v1', **pins}
    request_path = Path(request['result_path']).with_name('superseded-candidate-request.json')
    backend._write_json(request_path, recovery_request, 'superseded candidate request')
    command = [sys.executable, '-B', str(source_files['FULLMAG_RECOVERY_HELPER_SHA256']),
               '--request', str(request_path), '--request-sha256', hashlib.sha256(read(request_path)).hexdigest()]
    environment = {**os.environ, **request['recovery_source_pins']}
    preview = subprocess.run(command, env=environment, capture_output=True)
    require(preview.returncode == 0, 'Superseded candidate pins refused: ' + preview.stderr.decode(errors='replace')[-4096:])
    require(pinned_evidence(request, paths) == before
            and backend._validated_package(backend.PACKAGE_ROOT, 'unchanged pre-archive package',
                exclude_development_control=True) == current, 'Runtime or package changed before archive')
    verify_sources()
    # From apply onward an unknown result must retain the native guards and operation lease.
    try:
        applied = subprocess.run([*command, '--apply'], env=environment, capture_output=True)
        require(applied.returncode == 0, 'Superseded candidate archive incomplete: '
                + applied.stderr.decode(errors='replace')[-4096:])
        result = json.loads(applied.stdout)
        expected_source = backend.PACKAGE_ROOT/'.development'/'candidates'/pins['candidate_basename']
        require(result.get('state') == 'quarantined' and result.get('source') == str(expected_source)
                and result.get('destination') == str(expected_source.parent.parent/'quarantine'/expected_source.name),
                'Superseded candidate archive result differs')
        verify_sources()
        require(pinned_evidence(request, paths) == before
                and backend._validated_package(backend.PACKAGE_ROOT, 'unchanged archived package',
                    exclude_development_control=True) == current, 'Runtime or package changed during archive')
        backend._write_json(Path(request['result_path']).with_name('superseded-candidate-result.json'),
                            result, 'superseded candidate result')
        print('recovery-build: superseded-candidate ' + json.dumps(result, sort_keys=True), flush=True)
    except BaseException:
        retained_unknown()


def failed_make_result(request, candidate, paths, before, current):
    # The image-owned producer commits this receipt only after process.wait().
    # A compiler log string or a generic exception is never exit proof.
    expected = backend.PACKAGE_ROOT/'.development'/'candidates'/candidate.name
    require(candidate == expected, 'Failed Make candidate belongs to another package')
    backend._validate_candidate_marker(candidate, backend.PACKAGE_ROOT, Path('/build'), state='building')
    require(sorted(path.name for path in candidate.iterdir()) == [backend.PACKAGE_CANDIDATE_MARKER],
            'Known failed Make acknowledgement requires an unpublished marker-only candidate')
    attempt = backend._read_failed_make_attempt(Path('/build'), candidate)
    require(attempt is not None and attempt[0]['state'] == 'failed'
            and type(attempt[0]['exit_code']) is int and attempt[0]['exit_code'] != 0,
            'Known failed Make requires its durable nonzero waited exit receipt')
    require(pinned_evidence(request, paths) == before
            and backend._validated_package(backend.PACKAGE_ROOT, 'unchanged failed Make package',
                exclude_development_control=True) == current, 'Protected runtime or package changed after failed Make')
    return {'schema': 'fullmag.docker-recovery-build-failure.v1', 'state': 'failed-confirmed',
        'candidate': str(candidate), 'source_commit': request['source_commit'],
        'make_exit_code': attempt[0]['exit_code'],
        'make_attempt_sha256': hashlib.sha256(read(attempt[1]/backend.FAILED_MAKE_RECEIPT_NAME)).hexdigest(),
        'marker_sha256': hashlib.sha256(read(candidate/backend.PACKAGE_CANDIDATE_MARKER)).hexdigest(),
        'log_sha256': attempt[0]['log_sha256'], 'log_size': attempt[0]['log_size'],
        'package_promoted': False, 'runtime_started': False}


def rename_no_replace(source, destination):
    libc = ctypes.CDLL(None, use_errno=True)
    rename = libc.renameat2
    rename.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
    rename.restype = ctypes.c_int
    if rename(-100, os.fsencode(source), -100, os.fsencode(destination), 1) != 0:
        number = ctypes.get_errno()
        raise OSError(number, os.strerror(number), str(destination))


def archive_failed_make(request, result, paths, before, current):
    candidate = Path(result['candidate'])
    require(failed_make_result(request, candidate, paths, before, current) == result,
            'Failed Make proof changed before archive')
    destination = candidate.parent.parent/'quarantine'/candidate.name
    backend._assert_no_links(destination, 'failed candidate archive')
    backend._ensure_directory(destination.parent, 'failed candidate quarantine')
    backend._fsync_owned_tree(candidate, 'failed candidate before archive')
    rename_no_replace(candidate, destination)
    backend._fsync_directory(candidate.parent, 'failed candidate source')
    backend._fsync_directory(destination.parent, 'failed candidate archive')
    require(hashlib.sha256(read(destination/backend.PACKAGE_CANDIDATE_MARKER)).hexdigest()
            == result['marker_sha256'], 'Archived candidate marker differs')
    require(pinned_evidence(request, paths) == before
            and backend._validated_package(backend.PACKAGE_ROOT, 'unchanged archived failure package',
                exclude_development_control=True) == current, 'Runtime or package changed during failed archive')
    return {**result, 'candidate_archive': str(destination)}


def guard(request, ready_fd, decision_fd):
    locks = (runtime_locks(build_lock=False, namespace_request=request)
             if request.get('succeeded_worker_proof') else runtime_locks(build_lock=False))
    with locks as paths, claimed_build_locks(request, paths):
        before = pinned_evidence(request, paths)
        current = backend._validated_package(backend.PACKAGE_ROOT, 'current repair source package',
                                            exclude_development_control=True)
        archive_superseded(request, paths, before, current)
        with backend._runtime_build_lock(Path('/build')):
            control_root = backend._ensure_package_development_root(backend.PACKAGE_ROOT)
            require(not os.path.lexists(control_root/backend.PACKAGE_ROTATION_JOURNAL_NAME),
                    'Pending package rotation requires its existing recovery')
            require(not any((control_root/backend.PACKAGE_CANDIDATES_DIRNAME).iterdir()),
                    'Earlier candidates require their existing retirement/recovery')
            require(pinned_evidence(request, paths) == before
                    and backend._validated_package(backend.PACKAGE_ROOT, 'unchanged build admission package',
                        exclude_development_control=True) == current, 'Runtime or package changed before build admission')
            with os.fdopen(ready_fd, 'w') as ready, os.fdopen(decision_fd, 'r') as decisions:
                ready.write('READY\n'); ready.flush()
                # EOF after READY is unknown, while an explicit pre-build abort is verifiable.
                try:
                    decision = decisions.readline(64)
                    if decision == 'ABORT\n':
                        require(pinned_evidence(request, paths) == before, 'Runtime changed before abort')
                        require(backend._validated_package(backend.PACKAGE_ROOT, 'unchanged abort package',
                                exclude_development_control=True) == current, 'Current package changed before abort')
                        ready.write('ABORTED\n'); ready.flush()
                        return
                    require(decision == 'BEGIN\n', 'Repair build acknowledgement missing')
                    ready.write('BUILDING\n'); ready.flush()
                    line = decisions.readline(4096)
                    require(line.endswith('\n'), 'Repair build completion missing')
                    result = json.loads(line)
                    if result.get('schema') == 'fullmag.docker-recovery-build-failure.v1':
                        expected = failed_make_result(request, Path(result['candidate']), paths, before, current)
                        require(result == expected, 'Failed Make acknowledgement differs from its durable proof')
                        result = archive_failed_make(request, result, paths, before, current)
                        backend._write_json(Path(request['result_path']), result, 'known failed Make result')
                        ready.write('FAILED_CONFIRMED\n'); ready.flush()
                        return
                    require(set(result) == {'candidate', 'receipt_sha256'}, 'Invalid repair acknowledgement')
                    candidate = Path(result['candidate'])
                    backend._validate_candidate_marker(candidate, backend.PACKAGE_ROOT, Path('/build'), state='ready')
                    receipt, raw, _ = backend._validated_package(candidate, 'repair candidate', exclude_candidate_marker=True)
                    require(hashlib.sha256(raw).hexdigest() == result['receipt_sha256'], 'Repair receipt changed')
                    require(pinned_evidence(request, paths) == before, 'Runtime or ledger evidence changed during build')
                    require(backend._validated_package(backend.PACKAGE_ROOT, 'unchanged current package',
                            exclude_development_control=True) == current, 'Current package was changed')
                except BaseException:
                    retained_unknown()



def inside(request):
    require(os.environ.get('FULLMAG_COMPOSE_PROJECT') == request['compose_project'], 'Compose project differs')
    require(os.environ.get('FULLMAG_SOURCE_HOST_ROOT') == request['source_root'], 'Selected source differs')
    require(os.environ.get('FULLMAG_BACKEND_CARGO_PROFILE', 'backend-dev') == 'backend-dev', 'Wrong build profile')
    ready_r, ready_w = os.pipe()
    decision_r, decision_w = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(ready_r); os.close(decision_w)
        try:
            guard(request, ready_w, decision_r)
        except BaseException as error:
            print('recovery-build: guard admission refused: ' + str(error), flush=True)
            os._exit(2)
        os._exit(0)
    os.close(ready_w); os.close(decision_r)
    ready = os.fdopen(ready_r, 'r')
    decision = os.fdopen(decision_w, 'w')
    if ready.readline(64) != 'READY\n':
        os.waitpid(pid, 0)
        raise SystemExit(42)
    began = False
    print('recovery-build: guard-ready pid=' + str(pid), flush=True)
    try:
        build_root, package = Path('/build'), backend.PACKAGE_ROOT
        control_root = backend._ensure_package_development_root(package)
        require(not os.path.lexists(control_root/backend.PACKAGE_ROTATION_JOURNAL_NAME),
                'Pending package rotation requires its existing recovery')
        require(not any((control_root/backend.PACKAGE_CANDIDATES_DIRNAME).iterdir()),
                'Earlier candidates require their existing retirement/recovery')
        current = backend._validated_package(package, 'current backend package', exclude_development_control=True)
        backend._preflight_candidate_storage(build_root, current[0])
        args = argparse.Namespace(source_root=Path('/opt/fullmag/source'),
            git_common_root=Path(os.environ.get('FULLMAG_SOURCE_GIT_COMMON', '/opt/fullmag/source-git')),
            source_tar=None)
        args.manifest = backend._capture_start_manifest(args, build_root)
        manifest, _ = backend._read_json(args.manifest, 'repair live manifest')
        require(manifest.get('resolved_commit') == request['source_commit'], 'Source HEAD changed')
        _, toolchain = backend._toolchain_identity()
        jobs = int(os.environ.get('CARGO_BUILD_JOBS', '2'))
        require(1 <= jobs <= 64, 'Invalid Cargo build budget')
        candidate = Path(tempfile.mkdtemp(prefix='.backend-package-candidate-',
                         dir=control_root/backend.PACKAGE_CANDIDATES_DIRNAME))
        backend._write_candidate_marker(candidate, package, build_root, state='building')
        before_build = pinned_evidence(request, runtime.canonical_paths())
        began = True
        decision.write('BEGIN\n'); decision.flush()
        require(ready.readline(64) == 'BUILDING\n', 'Runtime guard build handoff unknown')
        require(backend._prepare_with_shared_package(args, build_root, candidate, jobs, toolchain, candidate) == 0,
                'Canonical repair build failed')
        backend._validate_candidate_marker(candidate, package, build_root, state='ready')
        receipt, raw, _ = backend._validated_package(candidate, 'repair candidate', exclude_candidate_marker=True)
        result = {'candidate': str(candidate), 'receipt_sha256': hashlib.sha256(raw).hexdigest()}
        decision.write(json.dumps(result) + '\n'); decision.flush(); decision.close()
        _, status = os.waitpid(pid, 0)
        require(os.waitstatus_to_exitcode(status) == 0, 'Runtime/build guard release is unconfirmed')
        result.update(schema='fullmag.docker-recovery-build.v1', state='ready',
                      source=receipt['source'], runtime_qualification='NOT VERIFIED',
                      package_promoted=False, runtime_started=False)
        backend._write_json(Path(request['result_path']), result, 'repair build result')
        print('recovery-build: ready-candidate ' + json.dumps(result, sort_keys=True), flush=True)
    except BaseException as error:
        if began and isinstance(error, backend.BackendBuildError):
            try:
                result = failed_make_result(request, candidate, runtime.canonical_paths(),
                    before_build, current)
            except BaseException:
                # Missing, successful, malformed or uncertain Make proof retains guards.
                pass
            else:
                decision.write(json.dumps(result) + '\n'); decision.flush(); decision.close()
                require(ready.readline(64) == 'FAILED_CONFIRMED\n', 'Failed Make guard ACK unknown')
                _, status = os.waitpid(pid, 0)
                require(os.waitstatus_to_exitcode(status) == 0, 'Failed Make guard release unknown')
                print('recovery-build: known-failed-Make ' + json.dumps(result, sort_keys=True), flush=True)
                raise SystemExit(43)
        if not began:
            print('recovery-build: refused before Make: ' + str(error), flush=True)
            decision.write('ABORT\n'); decision.flush(); decision.close()
            if ready.readline(64) == 'ABORTED\n':
                _, status = os.waitpid(pid, 0)
                if os.waitstatus_to_exitcode(status) == 0:
                    raise SystemExit(42)
        decision.close()
        retained_unknown()
    finally:
        ready.close()



def publish_candidate(request, paths, before, status):
    package, build_root = backend.PACKAGE_ROOT, Path('/build')
    control_root = backend._ensure_package_development_root(package)
    candidate = control_root/backend.PACKAGE_CANDIDATES_DIRNAME/request['candidate_basename']
    backend._validate_candidate_marker(candidate, package, build_root, state='ready')
    require(not os.path.lexists(control_root/backend.PACKAGE_ROTATION_JOURNAL_NAME),
            'A pending rotation requires its existing recovery')
    require(list((control_root/backend.PACKAGE_CANDIDATES_DIRNAME).iterdir()) == [candidate],
            'Promotion requires exactly the pinned ready candidate')
    previous = backend._validated_package(package, 'current promotion package', exclude_development_control=True)
    receipt, candidate_raw, _ = backend._validated_package(candidate, 'promotion candidate', exclude_candidate_marker=True)
    require(hashlib.sha256(previous[1]).hexdigest() == request['current_receipt_sha256']
            and hashlib.sha256(candidate_raw).hexdigest() == request['candidate_receipt_sha256'],
            'Current or candidate package receipt differs')
    marker = backend._validate_candidate_marker(candidate, package, build_root, state='ready')
    require(marker['artifact_inventory_sha256'] == backend._sha256_bytes(backend._canonical(receipt['artifacts'])),
            'Candidate inventory differs from its owner marker')
    provenance_before = backend._snapshot_bound_provenance()
    require(provenance_before is not None
            and hashlib.sha256(provenance_before).hexdigest() == request['provenance_sha256'],
            'Current provenance differs')
    args = argparse.Namespace(source_root=Path('/opt/fullmag/source'),
        git_common_root=Path(os.environ.get('FULLMAG_SOURCE_GIT_COMMON', '/opt/fullmag/source-git')))
    fresh_manifest = backend._capture_start_manifest(args, build_root)
    _, toolchain = backend._toolchain_identity()
    require(backend._package_matches_fresh_live_manifest(receipt, fresh_manifest, toolchain, 'backend-dev'),
            'Ready candidate differs from the current source/toolchain; rebuild the repair candidate')
    import base64
    backend._write_json(Path(request['result_path']).with_name('previous-provenance.json'),
        {'schema': 'fullmag.recovery-promotion-original.v1', 'sha256': request['provenance_sha256'],
         'base64': base64.b64encode(provenance_before).decode()}, 'previous promotion provenance')
    immutable = {key: value for key, value in before.items() if key != str(backend.PROVENANCE_PATH)}
    rotation = None
    published = False
    try:
        status['mutated'] = True
        rotation = backend._rotate_package(package, candidate, control_root, previous[2], previous[1], candidate_raw)
        backend._publish_runtime_provenance(package)
        published = True
        current, current_raw, _ = backend._validated_package(package, 'promoted package', exclude_development_control=True)
        provenance = json.loads(read(backend.PROVENANCE_PATH))
        require(hashlib.sha256(current_raw).hexdigest() == request['candidate_receipt_sha256']
                and provenance.get('build_receipt_sha256') == request['candidate_receipt_sha256']
                and provenance.get('package_root') == str(package)
                and provenance.get('backend_build_receipt') == str(package/'backend-build-receipt.json')
                and provenance.get('binary_hashes') == {item['path'][4:]: item['sha256']
                    for item in current['artifacts'] if item['path'].startswith('bin/')},
                'Promoted package and canonical provenance are incoherent')
        after = pinned_evidence(request, paths)
        require({key: value for key, value in after.items() if key != str(backend.PROVENANCE_PATH)} == immutable,
                'Owner, process, configuration or ledger changed during promotion')
        backend._finalize_published_candidate(candidate, rotation)
        backend._clear_rotation_journal(rotation)
        result = {'schema': 'fullmag.docker-recovery-promotion.v1', 'state': 'promoted',
            'candidate': str(candidate), 'receipt_sha256': request['candidate_receipt_sha256'],
            'provenance_sha256': hashlib.sha256(read(backend.PROVENANCE_PATH)).hexdigest(),
            'rollback_package': rotation.get('backup'), 'package_promoted': True,
            'runtime_started': False, 'runtime_qualification': 'NOT VERIFIED'}
        backend._write_json(Path(request['result_path']), result, 'repair promotion result')
        return result
    except BaseException:
        if not published:
            backend._restore_bound_provenance(provenance_before)
            if rotation is not None:
                errors = backend._rollback_package_rotation(rotation)
                require(not errors, 'Repair promotion rollback is incomplete: ' + '; '.join(errors))
        if rotation is not None and not os.path.lexists(control_root/backend.PACKAGE_ROTATION_JOURNAL_NAME):
            backend._write_rotation_journal(rotation, 'committed')
        raise


def inside_promote(request):
    require(not request.get('diagnostic_api_only', False)
            or isinstance(request.get('claimed_interruption_build'), dict),
            'Diagnostic promotion requires the exact dead consumed claim authority')
    require(not request.get('succeeded_worker_proof'), 'Succeeded diagnostic build cannot promote a candidate')
    status = {'mutated': False}
    try:
        require(os.environ.get('FULLMAG_COMPOSE_PROJECT') == request['compose_project'], 'Compose project differs')
        require(os.environ.get('FULLMAG_SOURCE_HOST_ROOT') == request['source_root'], 'Selected source differs')
        with runtime_locks() as paths, claimed_build_locks(request, paths):
            before = pinned_evidence(request, paths)
            result = publish_candidate(request, paths, before, status)
        print('recovery-build: promoted ' + json.dumps(result, sort_keys=True), flush=True)
    except BaseException as error:
        print('recovery-build: promotion refused or incomplete: ' + str(error), flush=True)
        if not status['mutated']:
            raise SystemExit(42)
        raise

'''


def backend_control_path(path):
    require(path.startswith('/control/') and '..' not in Path(path).parts,
            'Expected a validated BuildControl path')
    return '/opt/fullmag/control/' + path[len('/control/') :]


def inside_code(promote=False):
    return ('import hashlib, json\nfrom pathlib import Path\n' + inspect.getsource(require)
            + '\n' + inspect.getsource(validate_terminal) + '\n' + inspect.getsource(validate_diagnostic_build)
            + '\n' + inspect.getsource(validate_claimed_build_snapshot) + '\n' + inspect.getsource(validate_pending_build_snapshot) + '\n' + RUNTIME
            + ('\ninside_promote(json.loads(sys.argv[1]))\n' if promote else '\ninside(json.loads(sys.argv[1]))\n'))


def inspect_one(kind, name):
    rows = json.loads(docker_capture(kind, 'inspect', name).stdout)
    require(len(rows) == 1, 'Exactly one Docker identity is required')
    return rows[0]



def recovery_authority(control, args, selected):
    """Select the legacy authority or one explicitly pinned successful resume."""
    from docker_volume_reconcile import read_raw
    attempt = getattr(args, 'resume_attempt', None)
    terminal_sha = getattr(args, 'resume_terminal_sha256', None)
    require(bool(attempt) == bool(terminal_sha), 'Both resume authority pins are required')
    if not attempt:
        previous = control.read('development/verified.json')
        root = 'development/attempts/' + previous['attempt']
        return previous, previous, control.read(root + '/compose.json'), control.read(root + '/backend-cache.json'), {}
    require(re.fullmatch(r'[0-9a-f]{32}', attempt) and re.fullmatch(r'[0-9a-f]{64}', terminal_sha),
            'Exact resume attempt and terminal SHA-256 are required')
    pins = {}
    def read(relative):
        raw = read_raw(control, relative)
        pins[relative] = hashlib.sha256(raw).hexdigest()
        return json.loads(raw)
    resume_root = 'resume/attempts/' + attempt
    resume = read(resume_root + '/terminal.json')
    require(pins[resume_root + '/terminal.json'] == terminal_sha, 'Resume terminal CAS differs')
    require(resume.get('schema') == 'fullmag.docker-build-operation.v1'
            and resume.get('phase') == 'resume' and resume.get('state') == 'succeeded'
            and resume.get('attempt') == attempt and resume.get('compose_project') == control.project
            and resume.get('control_volume') == control.volume, 'Successful resume authority differs')
    parent_attempt = resume.get('inputs', {}).get('attempt')
    require(isinstance(parent_attempt, str) and re.fullmatch(r'[0-9a-f]{32}', parent_attempt)
            and parent_attempt != attempt, 'Resume parent attempt is invalid')
    root = 'development/attempts/' + parent_attempt
    previous = read(root + '/terminal.json')
    document, profile = read(root + '/compose.json'), read(root + '/backend-cache.json')
    require(previous.get('schema') == 'fullmag.docker-build-operation.v1'
            and previous.get('phase') == 'development' and previous.get('attempt') == parent_attempt
            and previous.get('state') in {'succeeded', 'failed-confirmed'}
            and previous.get('compose_project') == control.project
            and previous.get('control_volume') == control.volume
            and previous.get('inputs', {}).get('source_root') == str(selected)
            and previous.get('inputs', {}).get('image_id') == args.image_id,
            'Resume parent source/image authority differs')
    config_sha = hashlib.sha256(canonical(document)).hexdigest()
    require(document.get('name') == control.project and previous.get('config_sha256') == config_sha
            and resume.get('config_sha256') == config_sha
            and resume['inputs'].get('config_sha256') == config_sha, 'Resume configuration chain differs')
    for service in ('backend', 'frontend'):
        identifier = resume.get(service + '_container')
        require(isinstance(identifier, str) and re.fullmatch(r'[0-9a-f]{64}', identifier)
                and previous.get(service + '_container') == identifier,
                'Resume service incarnation differs: ' + service)
    require(resume['backend_container'] == args.backend_container_id
            and isinstance(resume.get('backend_started_at'), str) and bool(resume['backend_started_at']),
            'Resume backend/start identity differs')
    for key in ('state_root', 'backend_volumes', 'frontend_volume'):
        require(previous.get(key) is not None and resume.get(key) == previous[key],
                'Resume retained state differs: ' + key)
    require(profile.get('volume_names') == resume['backend_volumes'], 'Resume cache volume authority differs')
    package = read(resume_root + '/backend-build-receipt.json')
    provenance = read(resume_root + '/provenance.json')
    package_sha = pins[resume_root + '/backend-build-receipt.json']
    require(package.get('state') == 'succeeded' and provenance.get('state') == 'succeeded'
            and provenance.get('build_receipt_sha256') == package_sha
            and resume.get('backend_build_receipt_sha256') == package_sha,
            'Resume package publication authority differs')
    for terminal_key, provenance_key in (('source_commit', 'commit'), ('source_digest', 'source_digest'),
                                        ('source_snapshot_sha256', 'source_snapshot_sha256')):
        value = resume.get(terminal_key)
        width = 40 if terminal_key == 'source_commit' else 64
        require(isinstance(value, str) and re.fullmatch('[0-9a-f]{' + str(width) + '}', value)
                and provenance.get(provenance_key) == value, 'Resume source publication differs: ' + terminal_key)
    return previous, resume, document, profile, {'phase': 'resume', 'attempt': attempt,
        'terminal_sha256': terminal_sha, 'parent_attempt': parent_attempt, 'config_sha256': config_sha,
        'documents': pins}


def validate_repair_cache_consumers(rows, profile, backend_id, frontend_id, project):
    import docker_backend_volume_cache as cache
    protected = {profile['volume_names'][role] for role in ('build', 'package')}
    roots = cache._selected_volume_mountpoints(profile)
    group_name = profile['volume_names']['build']
    group_root = profile['volume_documents']['build']['Mountpoint']
    for row in rows:
        if row['Id'] == backend_id:
            continue
        aliases = [mount for mount in row.get('Mounts', []) if mount.get('Name') in protected]
        if aliases:
            labels = row.get('Config', {}).get('Labels', {})
            expected = {'/state/development': ('private/frontend', True),
                        '/opt/fullmag/control': ('frontend', False)}
            require(profile.get('group_volume') is True and profile.get('build_subpath') == 'private/backend'
                    and group_name == profile['volume_names']['control'] and row['Id'] == frontend_id
                    and labels.get('com.docker.compose.project') == project
                    and labels.get('com.docker.compose.service') == 'frontend'
                    and row.get('State', {}).get('Running') is True
                    and not row.get('HostConfig', {}).get('Binds')
                    and len(aliases) == 2 and {mount.get('Destination') for mount in aliases} == set(expected),
                    'Another running container consumes the backend build/package cache')
            host_aliases = [mount for mount in row.get('HostConfig', {}).get('Mounts', [])
                            if mount.get('Source') == group_name]
            require(len(host_aliases) == 2 and {mount.get('Target') for mount in host_aliases} == set(expected),
                    'Frontend group-volume declaration is incomplete or ambiguous')
            for mount in aliases:
                target = mount['Destination']
                subpath, writable = expected[target]
                require(mount.get('Type') == 'volume' and mount.get('Name') == group_name
                        and mount.get('RW') is writable
                        and cache._observed_volume_subpath(row, mount, target, group_name, group_root) == subpath,
                        'Frontend aliases protected backend, package, control or ledger state')
        for mount in row.get('Mounts', []):
            if mount in aliases:
                continue
            source = mount.get('Source')
            if source is not None:
                source_path = cache._linux_bind_source(source)
                require(source_path is None or not any(cache._daemon_paths_overlap(source_path, root) for root in roots),
                        'Another running container bind aliases the backend build/package cache')


def run(args):
    from docker_dev import _select_source, _compose_identity
    import docker_backend_volume_cache as cache
    from docker_volume_dev import _validate_retained_service
    from docker_volume_reconcile import fingerprint
    for value, pattern in ((args.backend_container_id, r'[0-9a-f]{64}'),
                           (args.image_id, r'sha256:[0-9a-f]{64}'),
                           (args.process_receipt_sha256, r'[0-9a-f]{64}'),
                           (args.owner_sha256, r'[0-9a-f]{64}')):
        require(re.fullmatch(pattern, value), 'Full immutable recovery pins are required')
    promote = bool(getattr(args, 'promote', False))
    diagnostic = bool(getattr(args, 'diagnostic_api_only', False))
    require(not (promote and diagnostic) or bool(getattr(args, 'claimed_build_pin', None)),
            'Diagnostic promotion requires the exact dead consumed claim authority')
    succeeded_path = getattr(args, 'succeeded_worker_proof', None)
    succeeded_sha = getattr(args, 'succeeded_worker_proof_sha256', None)
    require(bool(succeeded_path) == bool(succeeded_sha), 'Both succeeded worker proof pins are required')
    if succeeded_path:
        require(diagnostic and not promote and re.fullmatch(r'[0-9a-f]{64}', succeeded_sha),
                'Succeeded proof requires diagnostic unpublished build mode and exact digest')
    require(not (succeeded_path and getattr(args, 'claimed_build_pin', None)),
            'Claimed and succeeded build authorities cannot be combined')
    promotion_pins = ('candidate_basename', 'candidate_receipt_sha256', 'current_receipt_sha256', 'provenance_sha256')
    if promote:
        require(re.fullmatch(r'\.backend-package-candidate-[A-Za-z0-9._-]+', args.candidate_basename or ''),
                'Exact candidate basename required')
        for name in promotion_pins[1:]:
            require(re.fullmatch(r'[0-9a-f]{64}', getattr(args, name) or ''), 'Exact promotion digest required: ' + name)
    else:
        require(not any(getattr(args, name, None) for name in promotion_pins), 'Promotion pins require --promote')
    superseded_names = ('superseded_candidate_basename', 'superseded_marker_sha256',
                        'superseded_receipt_sha256', 'superseded_make_attempt_sha256')
    superseded_values = [getattr(args, name, None) for name in superseded_names]
    superseded = None
    if any(superseded_values):
        require(not promote and all(superseded_values), 'Complete superseded candidate pins require build-only mode')
        require(re.fullmatch(r'\.backend-package-candidate-[A-Za-z0-9._-]+', superseded_values[0]),
                'Exact superseded candidate basename required')
        require(all(re.fullmatch(r'[0-9a-f]{64}', value) for value in superseded_values[1:]),
                'Exact superseded candidate digests required')
        superseded = dict(zip(('candidate_basename', 'marker_sha256', 'receipt_sha256', 'make_attempt_sha256'),
                              superseded_values))
    selected, layout = _select_source(Path(args.source_root), args.source_root)
    identity = _compose_identity(layout)
    control = BuildControl(identity, args.image_id)
    control.prepare()
    previous, authority, document, profile, authority_pins = recovery_authority(control, args, selected)
    image = inspect_one('image', args.image_id)
    actual = inspect_one('container', args.backend_container_id)
    validate_backend(actual, identity, args.backend_container_id, args.image_id)
    _validate_retained_service(document, actual, 'backend', image['Config'])
    if authority_pins:
        require(actual.get('State', {}).get('StartedAt') == authority['backend_started_at'],
                'Backend incarnation differs from pinned resume')
    require(authority.get('state') == 'succeeded' and previous.get('compose_project') == control.project
            and previous.get('inputs', {}).get('source_root') == str(selected)
            and authority.get('backend_container') == args.backend_container_id
            and document.get('name') == control.project, 'Verified source/backend authority differs')
    expected_cache = cache.cache_key(selected, identity['worktree_id'],
                                    profile['toolchain_image_id'], profile['cargo_profile'])
    require(profile['cache_key'] == expected_cache['key'], 'Build cache belongs to another source/toolchain')
    profile = {**profile, 'volume_documents': {role: inspect_one('volume', name)
               for role, name in profile['volume_names'].items()}}
    cache.validate_container(actual, profile)
    ids = docker_capture('ps', '--quiet', '--no-trunc').stdout.decode().split()
    rows = json.loads(docker_capture('inspect', *ids).stdout) if ids else []
    # ADR 0076 shares one volume with the group's isolated frontend subpath;
    # package storage is also shared between authenticated group namespaces.
    # Use the canonical alias/subpath checks, which still reject root mounts,
    # overlapping backend paths and unknown package consumers.
    validate_other_cache_consumers(profile, rows, args.backend_container_id)
    inputs = {key: getattr(args, key) for key in ('backend_container_id', 'image_id',
              'process_receipt_sha256', 'owner_sha256')}
    import fullmag_storage as storage
    inputs.update(source_root=str(selected), compose_project=control.project,
                  source_commit=storage.git(selected, 'rev-parse', 'HEAD'),
                  backend_started_at=actual['State']['StartedAt'],
                  container_fingerprint=fingerprint(actual), controller_sha256=hashlib.sha256(inside_code(promote).encode()).hexdigest())
    if diagnostic:
        inputs['diagnostic_api_only'] = True
    claimed_relative = getattr(args, 'claimed_build_pin', None)
    claimed_sha = getattr(args, 'claimed_build_pin_sha256', None)
    require(bool(claimed_relative) == bool(claimed_sha), 'Both claimed build pin arguments are required')
    if claimed_relative:
        require(diagnostic, 'Claimed authority requires fenced diagnostic mode')
        require(re.fullmatch(r'verification/claimed-interruption/[0-9a-f]{32}/build-pin\.json', claimed_relative)
                and re.fullmatch(r'[0-9a-f]{64}', claimed_sha), 'Invalid claimed build control pin')
        from docker_volume_reconcile import read_raw
        claimed_raw = read_raw(control, claimed_relative)
        require(len(claimed_raw) <= 256*1024 and hashlib.sha256(claimed_raw).hexdigest() == claimed_sha,
                'Claimed build immutable control pin differs')
        claimed_pin = json.loads(claimed_raw)
        require(isinstance(claimed_pin, dict), 'Claimed build pin must be an object')
        if claimed_pin.get('schema_version') == 'fullmag.observed-worker-build-pin.v1':
            inputs['observed_exit'] = True
        inputs.update(claimed_build_pin=claimed_relative, claimed_build_pin_sha256=claimed_sha,
                      claimed_interruption_build=claimed_pin)
    if succeeded_path:
        inputs.update(succeeded_worker_proof=succeeded_path, succeeded_worker_proof_sha256=succeeded_sha)
        inputs['namespace_controller_sha256'] = hashlib.sha256(
            (selected/'scripts/docker_volume_succeeded_namespace_recovery.py').read_bytes()).hexdigest()
    if authority_pins:
        inputs['retained_authority'] = authority_pins
    if promote:
        inputs.update({name: getattr(args, name) for name in promotion_pins})
    if superseded is not None:
        inputs.update(superseded=superseded, recovery_source_pins={key: hashlib.sha256((selected/path).read_bytes()).hexdigest()
            for key, path in {'FULLMAG_RECOVERY_HELPER_SHA256': 'docker/all-in-one/backend_candidate_recovery.py',
                              'FULLMAG_RECOVERY_BACKEND_SHA256': 'docker/all-in-one/backend_dev.py'}.items()})
    with control.operation('recovery-promotion' if promote else 'recovery-build', inputs) as operation:
        if claimed_relative:
            require(hashlib.sha256(read_raw(control, claimed_relative)).hexdigest() == claimed_sha,
                    'Claimed build control pin changed before execution')
        if authority_pins:
            require(recovery_authority(control, args, selected)[4] == authority_pins,
                    'Resume authority changed before repair operation')
        request = {**inputs, 'result_path': backend_control_path(control.path(operation['root'] + '/result.json'))}
        fresh = inspect_one('container', args.backend_container_id)
        require(fingerprint(fresh) == inputs['container_fingerprint']
                and fresh.get('State', {}).get('StartedAt') == inputs['backend_started_at']
                and fresh.get('State', {}).get('Running') is True,
                'Backend incarnation changed before repair build')
        operation['daemon_pending'] = True
        process = subprocess.Popen(docker_argv('exec', args.backend_container_id, '/usr/local/bin/python3', '-B',
            '-c', inside_code(promote), json.dumps(request)), stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        for chunk in iter(lambda: process.stdout.read1(65536), b''):
            operation['logger'].stdin.write(chunk); operation['logger'].stdin.flush()
            mirror_console(chunk)
        code = process.wait()
        if code == 43:
            result = control.read(operation['root'] + '/result.json')
            require(result.get('schema') == 'fullmag.docker-recovery-build-failure.v1'
                    and result.get('state') == 'failed-confirmed'
                    and type(result.get('make_exit_code')) is int and result['make_exit_code'] != 0
                    and result.get('source_commit') == inputs['source_commit']
                    and result.get('package_promoted') is False and result.get('runtime_started') is False,
                    'Failed Make has no exact acknowledged terminal result')
            operation['daemon_pending'] = False
            operation['receipt'].update(state='failed-confirmed', image_id=args.image_id, failure=result)
            raise BuildControlError('Canonical repair Make failed with known exit '
                                    + str(result['make_exit_code']) + '; candidate and evidence preserved')
        if code == 42:
            operation['daemon_pending'] = False
            operation['receipt']['state'] = 'failed-confirmed'
            raise BuildControlError('Repair operation refused before mutation; runtime guards released')
        require(code == 0, 'Repair outcome unknown; managed operation lease and recovery evidence retained')
        result = control.read(operation['root'] + '/result.json')
        require(result.get('state') == ('promoted' if promote else 'ready')
                and result.get('package_promoted') is promote,
                'No verified repair candidate result')
        operation['daemon_pending'] = False
        operation['receipt'].update(state='succeeded', image_id=args.image_id, candidate=result)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--source-root', type=Path, required=True)
    parser.add_argument('--backend-container-id', required=True)
    parser.add_argument('--image-id', required=True)
    parser.add_argument('--process-receipt-sha256', required=True)
    parser.add_argument('--owner-sha256', required=True)
    parser.add_argument('--resume-attempt')
    parser.add_argument('--resume-terminal-sha256')
    for name in ('candidate-basename', 'marker-sha256', 'receipt-sha256', 'make-attempt-sha256'):
        parser.add_argument('--superseded-' + name)
    parser.add_argument('--diagnostic-api-only', action='store_true')
    parser.add_argument('--claimed-build-pin')
    parser.add_argument('--claimed-build-pin-sha256')
    parser.add_argument('--succeeded-worker-proof')
    parser.add_argument('--succeeded-worker-proof-sha256')
    parser.add_argument('--promote', action='store_true')
    parser.add_argument('--candidate-basename')
    parser.add_argument('--candidate-receipt-sha256')
    parser.add_argument('--current-receipt-sha256')
    parser.add_argument('--provenance-sha256')
    try:
        run(parser.parse_args())
    except (BuildControlError, ValueError, OSError) as error:
        parser.exit(2, str(error) + '\n')


if __name__ == '__main__':
    main()
