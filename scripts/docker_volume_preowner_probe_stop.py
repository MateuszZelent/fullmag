"""Stop an empty, execution-fenced DEV API after a pre-owner probe failure.

Preserve all data and failure evidence. This operation never claims a native
owner drain, repairs a ledger, promotes a package, or starts computation.
"""
from __future__ import annotations

import hashlib
import json
from pathlib import Path
import re
import shlex

from docker_build_control import BuildControl, BuildControlError, canonical, docker_capture, semantic_build_inputs
from docker_diagnostic_source_checks import diagnostic_probe, validate_diagnostic_evidence
from docker_volume_reconcile import fingerprint

PHASE = 'preowner-probe-stop'
REASON = ('native Docker host profile initialization failed: native runtime service failed: '
          'parse GPU temperature from nvidia-smi: invalid digit found in string')
GPU_REASONS = {
    'empty-gpu-probe': REASON,
    'empty-gpu-inventory': ('native Docker host profile initialization failed: native runtime service failed: '
                            'GPU inventory must be sorted and unique by full UUID'),
    'empty-gpu-offers': 'Docker host profile requires CPU, GPU and preparation offers',
}
WORKER_CGROUP_DEFERRED_REASON = (
    'native Docker host profile initialization failed: '
    'delegated worker cgroup CPU quota probe failed: '
    'delegated worker root is not on a cgroup v2 filesystem'
)
GPU_TIMEOUT_REASON = (
    'native Docker host profile initialization failed: native runtime service failed: '
    'nvidia-smi exceeded its bounded sampling timeout'
)
DRAINED_REASONS = {
    'drained-worker-cgroup-deferred': WORKER_CGROUP_DEFERRED_REASON,
    'drained-gpu-timeout': GPU_TIMEOUT_REASON,
}
DRAINED_ADMISSION_SCHEMA = 'fullmag.pre-owner-drained-diagnostic-admission.v1'


def require(value, message):
    if not value:
        raise BuildControlError('Pre-owner probe stop: ' + message)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def require_offer_fence(resume, fence_path):
    """The one-line Python failure includes the precise fence path in the resume receipt."""
    prefix = 'Runtime startup failed; diagnostic API retained: ' + GPU_REASONS['empty-gpu-offers']
    require(isinstance(fence_path, str) and re.fullmatch(
        r'/opt/fullmag/runtime-control/runtime-service/api-failure-[0-9a-f]{32}[.]json', fence_path)
        and resume.get('error') == prefix + '. Diagnostic: ' + fence_path,
        'GPU offer diagnostic path differs from the resume receipt')


def operation_origin(pins):
    selected = [(phase, pins.get(phase + '_attempt')) for phase in ('resume', 'iteration')
                if pins.get(phase + '_attempt') is not None]
    require(len(selected) == 1, 'exactly one resume or iteration pin required')
    phase, attempt = selected[0]
    require(isinstance(attempt, str) and re.fullmatch('[0-9a-f]{32}', attempt), 'full operation pin required')
    return phase, attempt


def validate_iteration_drain(record, backend_id, process_sha):
    require(isinstance(record, dict)
            and record.get('schema') == 'fullmag.docker-idle-restart-drain.v1'
            and record.get('backend_container_id') == backend_id
            and record.get('process_receipt_sha256') == process_sha
            and isinstance(record.get('process_receipt'), dict)
            and record['process_receipt'].get('state') == 'drained',
            'GPU timeout requires the same drained process as the pinned restart')


def validate_origin(development, resume, document, scope):
    origin, successor = operation_origin(scope)
    iteration = origin == 'iteration'
    predecessor_state = 'succeeded' if iteration else 'failed-confirmed'
    for record, phase, attempt, state in (
            (development, 'development', scope['attempt'], predecessor_state),
            (resume, origin, successor, 'failed-confirmed')):
        require(record.get('schema') == 'fullmag.docker-build-operation.v1'
                and record.get('phase') == phase and record.get('state') == state
                and record.get('attempt') == attempt
                and record.get('compose_project') == scope['project']
                and record.get('control_volume') == scope['volume']
                and record.get('inputs', {}).get('source_root') == scope['source_root'],
                'failed origin/source identity differs')
    image = development.get('inputs', {}).get('image_id')
    require(isinstance(image, str) and re.fullmatch(r'sha256:[0-9a-f]{64}', image)
            and resume.get('inputs', {}).get('image_id') == image,
            'immutable backend image differs')
    require(resume.get('inputs', {}).get('attempt') == scope['attempt']
            and resume.get('config_sha256') == scope['config_sha256']
            and resume.get('inputs', {}).get('config_sha256') == scope['config_sha256']
            and sha(canonical(document)) == scope['config_sha256']
            and document.get('name') == scope['project'], 'predecessor/Compose digest differs')
    error_text = resume.get('error')
    mode = next((name for name, reason in GPU_REASONS.items()
                 if name != 'empty-gpu-offers'
                 and error_text == 'Runtime startup failed; diagnostic API retained: ' + reason), None)
    if isinstance(error_text, str) and '. Diagnostic: ' in error_text:
        require_offer_fence(resume, error_text.partition('. Diagnostic: ')[2])
        mode = 'empty-gpu-offers'
    if iteration:
        env = document.get('services', {}).get('backend', {}).get('environment', {})
        require(error_text == 'Runtime startup failed; diagnostic API retained: ' + GPU_TIMEOUT_REASON
                and env.get('FULLMAG_DOCKER_DEVICE_ACCESS') == 'gpu'
                and not any(key.startswith('FULLMAG_STARTUP_') for key in env)
                and development.get('config_sha256') == scope['config_sha256'],
                'iteration requires the exact unclaimed GPU probe timeout')
        for role in ('backend', 'frontend'):
            identifier = development.get(role + '_container')
            require(isinstance(identifier, str) and re.fullmatch('[0-9a-f]{64}', identifier)
                    and resume.get(role + '_container') == identifier,
                    'iteration requires both originally registered containers')
    if iteration or error_text == 'Runtime startup failed; diagnostic API retained: ' + WORKER_CGROUP_DEFERRED_REASON:
        cgroup = resume.get('worker_cgroup')
        require(isinstance(cgroup, dict)
                and cgroup.get('schema') == 'fullmag.worker-cgroup-ready.v1'
                and cgroup.get('state') == 'ready'
                and cgroup.get('compose_project') == scope['project']
                and cgroup.get('image_id') == image
                and cgroup.get('root') == '/opt/fullmag/worker-cgroup'
                and isinstance(cgroup.get('container_id'), str)
                and re.fullmatch(r'[0-9a-f]{64}', cgroup['container_id']),
                'worker-cgroup deferral stop requires a matching ready delegation receipt')
        for record in (development, resume):
            recorded_backend = record.get('backend_container')
            if recorded_backend is not None:
                require(recorded_backend == cgroup['container_id'],
                        'worker-cgroup delegation container differs from pinned backend')
        mode = 'drained-gpu-timeout' if iteration else 'drained-worker-cgroup-deferred'
    require(mode is not None, 'not a supported pre-owner startup failure')
    require(set(document.get('services', {})) == {'backend', 'frontend'}
            and document['services']['backend'].get('environment', {}).get('FULLMAG_STARTUP_ENABLED') != '1'
            and development['inputs'].get('script') is None
            and resume['inputs'].get('script') is None
            and development.get('startup') is None and resume.get('startup') is None,
            'startup activation or unexpected service is outside scope')
    require(all(isinstance(resume.get(role + '_started_at'), str)
                and resume[role + '_started_at'] for role in ('backend', 'frontend')),
            'both service incarnations are required')
    return mode


def require_apply_plan(preview, inputs, expected, current):
    require(isinstance(preview, dict) and preview.get('state') == 'succeeded'
            and semantic_build_inputs(preview.get('inputs')) == semantic_build_inputs(inputs)
            and preview.get('result', {}).get('plan_sha256') == expected == current,
            'exact successful preview no longer matches')


PRESERVATION_PROBE = r'''import hashlib,json,os,pathlib,re,stat,sys

def bounded(path):
 p=pathlib.Path(path)
 if any(x.is_symlink() for x in (p,*p.parents)): raise RuntimeError('evidence traverses symlink')
 fd=os.open(p,os.O_RDONLY|os.O_NOFOLLOW)
 try:
  st=os.fstat(fd)
  if not stat.S_ISREG(st.st_mode) or st.st_nlink!=1 or st.st_size>1048576: raise RuntimeError('unbounded evidence')
  raw=os.read(fd,1048577)
  if len(raw)!=st.st_size or raw!=p.read_bytes(): raise RuntimeError('evidence changed')
  return raw
 finally: os.close(fd)

def preserved(fence):
 if re.fullmatch('/opt/fullmag/runtime-control/runtime-service/api-failure-[0-9a-f]{32}[.]json',str(fence)) is None:
  raise RuntimeError('noncanonical fence')
 control=pathlib.Path('/opt/fullmag/runtime-control')
 for relative in ['runtime-services/OWNER.json','runtime-service/process-tree.json','runtime-service/docker-all.json']:
  if os.path.lexists(control/relative): raise RuntimeError('native owner/process/config exists')
 store=pathlib.Path('/state/runs/docker-all/session-store')
 for directory in [control/'runtime-services',store/'runtime-services']:
  if directory.is_symlink(): raise RuntimeError('runtime history traverses symlink')
  if directory.exists():
   entries=list(directory.iterdir())
   if any(p.name!='OWNER.lock' or bounded(p)!=b'' for p in entries): raise RuntimeError('native history exists')
 runs=store/'runs'
 if runs.is_symlink() or not runs.is_dir() or any(runs.iterdir()): raise RuntimeError('accepted run exists or store unknown')
 raw=bounded(fence); value=json.loads(raw)
 if (value.get('schema')!='fullmag.api-runtime-failure-fence.v1' or value.get('stage')!='runtime_startup'
     or str(value.get('reason','')).strip()!=EXPECTED_GPU_REASON):
  raise RuntimeError('failure fence differs')
 ledger=pathlib.Path('/host-ledger/ledger/HOST_RESOURCE_LEDGER.json'); ledger_sha=None
 if os.path.lexists(ledger):
  ledger_raw=bounded(ledger); value=json.loads(ledger_raw)
  if value.get('schema_version')!='host_resource_ledger.v4' or value.get('reservations')!=[]:
   raise RuntimeError('ledger is not empty')
  ledger_sha=hashlib.sha256(ledger_raw).hexdigest()
 return {'fence_path':str(fence),'fence_sha256':hashlib.sha256(raw).hexdigest(),
         'ledger_sha256':ledger_sha,'native_control_absent':True,'runs_empty':True}
'''

GPU_PROCESS_PROBE = r'''
if paths.config!=pathlib.Path('/opt/fullmag/runtime-control/runtime-service/docker-all.json'):
 raise RuntimeError('only the canonical empty native control is supported')
def process_pin(pid):
 fields=(pathlib.Path('/proc')/str(pid)/'stat').read_text().rsplit(')',1)[1].split()
 return {'pid':pid,'ppid':int(fields[1]),'start_ticks':int(fields[19])}
print(json.dumps({'preserved':preserved(fence_path),'api':process_pin(api[0]),
                  'supervisor':process_pin(supervisor[0])}))
'''


def gpu_probe(mode, *, live):
    """Bind both observations to the exact GPU failure recorded by resume."""
    require(mode in GPU_REASONS, 'unknown empty GPU diagnostic')
    source = f'EXPECTED_GPU_REASON = {GPU_REASONS[mode]!r}\n' + PRESERVATION_PROBE
    return diagnostic_probe(GPU_REASONS[mode]) + '\n' + source + GPU_PROCESS_PROBE if live else source


DRAINED_PRESERVATION_PROBE = r'''import hashlib,json,os,pathlib,re,stat,sys,uuid

def bounded(path, maximum=1048576):
 p=pathlib.Path(path)
 if any(x.is_symlink() for x in (p,*p.parents)): raise RuntimeError('evidence traverses symlink')
 fd=os.open(p,os.O_RDONLY|os.O_NOFOLLOW)
 try:
  st=os.fstat(fd)
  if not stat.S_ISREG(st.st_mode) or st.st_nlink!=1 or st.st_size>maximum: raise RuntimeError('unbounded evidence')
  raw=os.read(fd,maximum+1)
  if len(raw)!=st.st_size or raw!=p.read_bytes(): raise RuntimeError('evidence changed')
  return raw
 finally: os.close(fd)

def unique_object(raw, label):
 def hook(pairs):
  result={}
  for key,val in pairs:
   if key in result: raise RuntimeError('duplicate JSON key in '+label)
   result[key]=val
  return result
 value=json.loads(raw.decode('utf-8'), object_pairs_hook=hook)
 if not isinstance(value,dict): raise RuntimeError(label+' is not an object')
 return value

def validate_drained_owner(owner):
 if (owner.get('schema_version')!='runtime_service_owner.v1'
     or owner.get('protocol')!='stdin-v1'
     or owner.get('state')!='drained'
     or owner.get('target_id')!='docker-all'):
  raise RuntimeError('historical owner is not a drained docker-all owner')
 for field in ('owner_token','process_start_token'):
  val=owner.get(field)
  if not isinstance(val,str) or str(uuid.UUID(val))!=val or uuid.UUID(val).int==0:
   raise RuntimeError('historical owner has invalid '+field)
 for field in ('host','control_address','acquired_at','heartbeat_at','compute_pool_id','preparation_pool_id'):
  if not isinstance(owner.get(field),str) or not owner[field]:
   raise RuntimeError('historical owner is missing '+field)
 if owner['compute_pool_id']==owner['preparation_pool_id']:
  raise RuntimeError('historical owner reuses one scheduler pool')
 if not isinstance(owner.get('build_commit'),str) or re.fullmatch(r'[0-9a-f]{40}',owner['build_commit']) is None:
  raise RuntimeError('historical owner has invalid build_commit')
 if not isinstance(owner.get('build_snapshot'),str) or re.fullmatch(r'[0-9a-f]{64}',owner['build_snapshot']) is None:
  raise RuntimeError('historical owner has invalid build_snapshot')
 for field in ('pid','compute_pool_generation','preparation_pool_generation'):
  if type(owner.get(field)) is not int or owner[field]<=0:
   raise RuntimeError('historical owner has invalid '+field)
 children=owner.get('children')
 if not isinstance(children,list) or len(children)!=2:
  raise RuntimeError('historical owner does not have exactly two children')
 roles=set(); pids={owner['pid']}
 for child in children:
  if not isinstance(child,dict): raise RuntimeError('historical owner child is invalid')
  role,pid,status=child.get('role'),child.get('pid'),child.get('status')
  if (role not in {'compute','preparation'} or role in roles
      or type(pid) is not int or pid<=0 or pid in pids
      or status!='exited_success'):
   raise RuntimeError('historical owner child is not cleanly exited_success')
  roles.add(role); pids.add(pid)
 if roles!={'compute','preparation'}:
  raise RuntimeError('historical owner child roles are incomplete')
 return sorted(pids)

def preserved_drained(fence, control_root='/opt/fullmag/runtime-control',
                      store_root='/state/runs/docker-all/session-store',
                      ledger_root='/host-ledger/ledger'):
 control=pathlib.Path(control_root)
 store=pathlib.Path(store_root)
 ledger_dir=pathlib.Path(ledger_root)
 fence_path=pathlib.Path(fence)
 expected_parent=control/'runtime-service'
 if (fence_path.parent!=expected_parent
     or re.fullmatch(r'api-failure-[0-9a-f]{32}\.json',fence_path.name) is None):
  raise RuntimeError('noncanonical fence')
 owner_raw=bounded(control/'runtime-services/OWNER.json',256*1024)
 owner=unique_object(owner_raw,'historical owner')
 owner_pids=validate_drained_owner(owner)
 store_owner=store/'runtime-services/OWNER.json'
 if STRICT_TIMEOUT or os.path.lexists(store_owner):
  if bounded(store_owner,256*1024)!=owner_raw:
   raise RuntimeError('store historical owner differs from runtime-control owner')
 process_raw=bounded(control/'runtime-service/process-tree.json',1048576)
 process=unique_object(process_raw,'historical process receipt')
 if (process.get('schema')!='fullmag.docker-process-tree.v1'
     or process.get('state')!='drained'
     or process.get('accepted_store')!=str(store)
     or process.get('terminal_service_owner')!=owner):
  raise RuntimeError('historical process receipt does not match drained owner')
 config_raw=bounded(control/'runtime-service/docker-all.json',256*1024)
 config=unique_object(config_raw,'runtime configuration')
 if (config.get('schema_version')!='runtime_service_config.v2'
     or config.get('target_id')!='docker-all'
     or config.get('store_root')!=str(store)
     or config.get('host_execution',{}).get('ledger_root')!=str(ledger_dir)):
  raise RuntimeError('runtime configuration differs from canonical group paths')
 runs=store/'runs'
 if runs.is_symlink() or not runs.is_dir() or any(runs.iterdir()):
  raise RuntimeError('accepted run exists or store unknown')
 fence_raw=bounded(fence_path,256*1024)
 fence_doc=unique_object(fence_raw,'startup failure fence')
 reason_lines=[line.strip() for line in str(fence_doc.get('reason','')).splitlines() if line.strip()]
 if (fence_doc.get('schema')!='fullmag.api-runtime-failure-fence.v1'
     or fence_doc.get('stage')!='runtime_startup'
     or not reason_lines
     or reason_lines[0]!=EXPECTED_DRAINED_REASON
     or (STRICT_TIMEOUT and fence_doc['reason'] not in (EXPECTED_DRAINED_REASON,EXPECTED_DRAINED_REASON+'\n'))):
  raise RuntimeError('failure fence does not match the pinned startup failure')
 ledger_file=ledger_dir/'HOST_RESOURCE_LEDGER.json'
 ledger_sha=None
 if STRICT_TIMEOUT or os.path.lexists(ledger_file):
  ledger_raw=bounded(ledger_file,4*1024*1024)
  ledger_doc=unique_object(ledger_raw,'group ledger')
  if ledger_doc.get('schema_version')!='host_resource_ledger.v4' or ledger_doc.get('reservations')!=[]:
   raise RuntimeError('ledger is not empty')
  ledger_sha=hashlib.sha256(ledger_raw).hexdigest()
 return {'fence_path':str(fence_path),'fence_sha256':hashlib.sha256(fence_raw).hexdigest(),
         'owner_sha256':hashlib.sha256(owner_raw).hexdigest(),
         'process_receipt_sha256':hashlib.sha256(process_raw).hexdigest(),
         'runtime_config_sha256':hashlib.sha256(config_raw).hexdigest(),
         'ledger_sha256':ledger_sha,'owner_pids':owner_pids,
         'historical_owner_drained':True,'runs_empty':True}
'''

DRAINED_LIVE_PROBE = DRAINED_PRESERVATION_PROBE + r'''
import urllib.request
rows=[]
for path in pathlib.Path('/proc').iterdir():
 if not path.name.isdigit(): continue
 try:
  raw=(path/'cmdline').read_bytes()
  if len(raw)>65536: raise RuntimeError('process command exceeds bound')
  argv=[val.decode() for val in raw.split(b'\0') if val]
  st=(path/'stat').read_text().rsplit(')',1)[1].split()
  rows.append((int(path.name),int(st[1]),os.readlink(path/'exe'),argv))
 except FileNotFoundError: pass
if len(rows)>256: raise RuntimeError('process inventory exceeds bound')
supervisors=[row for row in rows if '/opt/fullmag/entrypoint.py' in row[3]]
apis=[row for row in rows if row[2].endswith('/fullmag-api')]
if len(supervisors)!=1 or len(apis)!=1: raise RuntimeError('diagnostic process identity is ambiguous')
supervisor,api=supervisors[0],apis[0]
if supervisor[1]!=1 or api[1]!=supervisor[0]: raise RuntimeError('diagnostic process parent differs')
allowed={1,supervisor[0],api[0],os.getpid()}
if any(row[0] not in allowed and '/opt/fullmag/healthcheck.py' not in row[3] for row in rows):
 raise RuntimeError('unexpected process in diagnostic backend')
env_raw=(pathlib.Path('/proc')/str(api[0])/'environ').read_bytes()
if len(env_raw)>1024*1024: raise RuntimeError('environment exceeds bound')
fences=[item.split(b'=',1)[1].decode() for item in env_raw.split(b'\0')
        if item.startswith(b'FULLMAG_API_RUNTIME_FAILURE_FENCE=')]
if len(fences)!=1: raise RuntimeError('API must bind exactly one runtime fence')
fence_path=fences[0]
preserved_before=preserved_drained(fence_path)
if any(pathlib.Path('/proc',str(pid)).exists() for pid in preserved_before['owner_pids']):
 raise RuntimeError('historical drained owner or child pid is alive')
with urllib.request.urlopen('http://127.0.0.1:8081/v2/platform/health',timeout=10) as response:
 raw=response.read(256*1024+1)
 if len(raw)>256*1024: raise RuntimeError('health response exceeds bound')
 health=unique_object(raw,'API health')
 instance=response.headers.get('x-fullmag-api-instance')
if not isinstance(instance,str) or str(uuid.UUID(instance))!=instance:
 raise RuntimeError('API incarnation is invalid')
preserved_after=preserved_drained(fence_path)
if preserved_after!=preserved_before:
 raise RuntimeError('preserved drained evidence changed during observation')
def process_pin(pid):
 fields=(pathlib.Path('/proc')/str(pid)/'stat').read_text().rsplit(')',1)[1].split()
 return {'pid':pid,'ppid':int(fields[1]),'start_ticks':int(fields[19])}
admission={'schema':'fullmag.pre-owner-drained-diagnostic-admission.v1',
 'api_instance_id':instance,'fence_sha256':preserved_after['fence_sha256'],
 'owner_sha256':preserved_after['owner_sha256'],
 'process_receipt_sha256':preserved_after['process_receipt_sha256'],
 'historical_owner_drained':True,'native_processes':0,
 'active_reservations':0,'active_local_leases':0,
 'api_health':health.get('status'),'active_session':health.get('active_session')}
print(json.dumps(admission,sort_keys=True))
print(json.dumps({'preserved':preserved_after,'api':process_pin(api[0]),
                  'supervisor':process_pin(supervisor[0])},sort_keys=True))
'''


def drained_probe(mode, *, live):
    require(mode in DRAINED_REASONS, 'unknown drained diagnostic')
    source = DRAINED_LIVE_PROBE if live else DRAINED_PRESERVATION_PROBE
    return (f'EXPECTED_DRAINED_REASON = {DRAINED_REASONS[mode]!r}\n'
            f'STRICT_TIMEOUT = {mode == "drained-gpu-timeout"!r}\n' + source)


def validate_drained_diagnostic_evidence(value):
    import uuid
    require(isinstance(value, dict) and value.get('schema') == DRAINED_ADMISSION_SCHEMA,
            'unrecognized drained diagnostic admission evidence')
    require(value.get('historical_owner_drained') is True,
            'drained diagnostic admission requires drained historical owner proof')
    for field in ('native_processes', 'active_reservations', 'active_local_leases'):
        require(type(value.get(field)) is int and value[field] == 0,
                'drained diagnostic admission requires zero ' + field)
    require(value.get('api_health') == 'degraded' and value.get('active_session') is False,
            'drained diagnostic API is not empty and execution-fenced')
    for field in ('fence_sha256', 'owner_sha256', 'process_receipt_sha256'):
        require(isinstance(value.get(field), str) and re.fullmatch(r'[0-9a-f]{64}', value[field]),
                'drained diagnostic admission is missing digest pin: ' + field)
    try:
        parsed = uuid.UUID(str(value.get('api_instance_id', '')))
        require(str(parsed) == value['api_instance_id'] and parsed.int != 0, 'invalid API instance UUID')
    except (ValueError, TypeError) as error:
        raise BuildControlError('Pre-owner probe stop: drained diagnostic API incarnation is not pinned') from error
    return value


def inspect_container(identifier):
    rows = json.loads(docker_capture('inspect', '--type', 'container', identifier).stdout)
    require(len(rows) == 1 and rows[0].get('Id') == identifier, 'container identity differs')
    return rows[0]


def service_pin(actual):
    return {'id': actual['Id'], 'image': actual['Image'],
            'started_at': actual['State']['StartedAt'], 'fingerprint': fingerprint(actual)}


def clean_exit_time(row):
    from docker_volume_development_interrupted import _docker_timestamp_ns
    state = row['State']
    require(state.get('Status') == 'exited' and state.get('Error') == ''
            and all(state.get(key) is False for key in ('Running', 'Paused', 'Restarting', 'OOMKilled', 'Dead'))
            and all(type(x) is int and x == 0 for x in (state.get('Pid'), state.get('ExitCode'), row.get('RestartCount'))),
            'frontend is not a clean, unrestarted exit')
    net = row.get('NetworkSettings')
    require(isinstance(net, dict) and net.get('Ports') == {} and isinstance(net.get('Networks'), dict)
            and all(isinstance(endpoint, dict) and endpoint.get('EndpointID') == ''
                    for endpoint in net['Networks'].values()),
            'exited frontend retains a network endpoint')
    require(isinstance(state.get('StartedAt'), str) and isinstance(state.get('FinishedAt'), str)
            and _docker_timestamp_ns(state['FinishedAt']) > _docker_timestamp_ns(state['StartedAt']),
            'frontend exit did not follow its pinned start')
    return state['FinishedAt']


def frontend_exit(row, mode, origin):
    if row['State'].get('Running') is True:
        return None
    require(mode == 'drained-gpu-timeout' and origin['phase'] == 'iteration'
            and origin['frontend_container'] == row['Id']
            and origin['frontend_started_at'] == row['State'].get('StartedAt'),
            'expected a running or pinned, cleanly exited frontend')
    return clean_exit_time(row)


def assert_consumers(control, operation, ids):
    from docker_volume_unclaimed_cancellation import _project_container_ids, _volume_consumer_ids
    helper = control._assert_live_operation_helper(operation)
    require(helper == operation.get('helper_container_id')
            and control._inspect_operation_helper(operation) == helper, 'operation helper differs')
    expected = set(ids.values()) | {helper}
    require(_project_container_ids(control.project) == expected
            and _volume_consumer_ids(control.volume) == expected, 'unexpected group/control consumer')


def collect(control, args, selected, operation):
    from docker_compose_identity import validate_source_labels
    from docker_dev_up import _compose_container_id
    from docker_volume_dev import _validate_retained_service
    from docker_volume_stop_diagnostic import _port_matches
    from docker_volume_stop_unadmitted import _validate_network
    dev_root = 'development/attempts/' + args.attempt
    origin, successor = operation_origin(vars(args))
    resume_root = origin + '/attempts/' + successor
    dev_raw, resume_raw = (control.read_bytes(root + '/terminal.json') for root in (dev_root, resume_root))
    development, resume = json.loads(dev_raw), json.loads(resume_raw)
    require(control.read_bytes('development/current.json') == dev_raw
            and control.read_bytes(origin + '/current.json') == resume_raw, 'origin is no longer current')
    document = control.read(dev_root + '/compose.json')
    scope = {'attempt': args.attempt, origin + '_attempt': successor,
             'source_root': str(selected), 'project': control.project,
             'volume': control.volume, 'config_sha256': args.config_sha256}
    mode = validate_origin(development, resume, document, scope)
    require(development['inputs']['image_id'] == control.image, 'control helper/backend image differs')
    _port_matches(document, args.port)
    ids = {role: _compose_container_id(document, role) for role in ('backend', 'frontend')}
    if mode in DRAINED_REASONS:
        require(resume['worker_cgroup']['container_id'] == ids['backend'],
                'worker-cgroup delegation receipt binds a different backend container')
    if origin == 'iteration':
        require(all(resume[role + '_container'] == ids[role] for role in ids),
                'iteration service identity differs from live Compose')
    actual = {role: inspect_container(identifier) for role, identifier in ids.items()}
    exited_at = frontend_exit(actual['frontend'], mode, resume)
    for role, row in actual.items():
        validate_source_labels(row, control.identity)
        state = row['State']
        require(row['Image'] == document['services'][role]['image']
                and (state.get('Running') is True or (role == 'frontend' and exited_at is not None))
                and state.get('OOMKilled') is False
                and state.get('Restarting') is False
                and state.get('StartedAt') == resume[role + '_started_at'], 'service incarnation differs')
        images = json.loads(docker_capture('image', 'inspect', row['Image']).stdout)
        require(len(images) == 1 and images[0].get('Id') == row['Image'], 'image is ambiguous')
        _validate_retained_service(document, row, role, images[0]['Config'],
                                   expected_started_at=resume[role + '_started_at'])
    mounts = {m.get('Destination'): m for m in actual['backend'].get('Mounts', [])}
    require(all(mounts.get(target, {}).get('Type') == 'volume'
                and mounts[target].get('Name') == control.volume
                for target in ('/build', '/opt/fullmag/control', '/opt/fullmag/runtime-control', '/host-ledger')),
            'private native/build/control mounts differ')
    _validate_network(actual, ids, control.project, allow_stopped_frontend=exited_at is not None)
    assert_consumers(control, operation, ids)
    live_probe = (drained_probe if mode in DRAINED_REASONS else gpu_probe)(mode, live=True)
    result = docker_capture('exec', ids['backend'], 'python3', '-I', '-B', '-c', live_probe, timeout=60)
    lines = result.stdout.decode('utf-8').splitlines()
    require(len(lines) == 2, 'diagnostic observation is incomplete')
    admission, guest = (json.loads(line) for line in lines)
    if mode in DRAINED_REASONS:
        validate_drained_diagnostic_evidence(admission)
        if origin == 'iteration':
            validate_iteration_drain(control.read(resume_root + '/backend-drain.json'),
                                     ids['backend'], admission['process_receipt_sha256'])
        require(admission['fence_sha256'] == guest['preserved']['fence_sha256']
                and admission['owner_sha256'] == guest['preserved']['owner_sha256']
                and admission['process_receipt_sha256'] == guest['preserved']['process_receipt_sha256'],
                'drained evidence changed during observation')
    else:
        validate_diagnostic_evidence(admission)
        if mode == 'empty-gpu-offers':
            require_offer_fence(resume, guest['preserved']['fence_path'])
        require(admission['fence_sha256'] == guest['preserved']['fence_sha256'], 'fence changed during observation')
    assert_consumers(control, operation, ids)
    plan = {'schema': 'fullmag.preowner-probe-stop-plan.v1', 'mode': mode, 'scope': scope,
            'development_sha256': sha(dev_raw), origin + '_sha256': sha(resume_raw),
            'services': {role: service_pin(row) for role, row in actual.items()},
            'admission': admission, 'guest': guest,
            'controller_sha256': sha(Path(__file__).read_bytes()),
            'probe_sha256': sha(live_probe.encode()), 'native_drained': False}
    if exited_at is not None:
        plan['frontend_exited_at'] = exited_at
    return plan, actual


def preservation_mounts(backend, volume, mode):
    from docker_volume_linux_supervision_stop import readonly_mount
    targets = ['/state', '/host-ledger', '/opt/fullmag/runtime-control']
    if mode == 'drained-gpu-timeout':
        # The owner in the store is a nested mount, not part of the host state bind.
        target = '/state/runs/docker-all/session-store/runtime-services'
        rows = [m for m in backend['HostConfig']['Mounts'] if m.get('Target') == target]
        require(len(rows) == 1 and rows[0].get('Type') == 'volume' and rows[0].get('Source') == volume
                and rows[0].get('VolumeOptions', {}).get('Subpath') == 'runtime-control/runtime-services',
                'nested store owner is not the selected private runtime-control subpath')
        targets.append(target)
    return [arg for target in targets for arg in ('--mount', readonly_mount(backend, target))]


def verify_preserved(control, backend, expected, *, mode='empty-gpu-probe'):
    from docker_build_control import bounded_capture
    from docker_volume_preowner_drained import _python_helper_args
    if mode in DRAINED_REASONS:
        code = drained_probe(mode, live=False) + '\nprint(json.dumps(preserved_drained(sys.argv[1]),sort_keys=True))'
    else:
        code = gpu_probe(mode, live=False) + '\nprint(json.dumps(preserved(sys.argv[1])))'
    command = 'python3 -I -B -c ' + shlex.quote(code) + ' ' + shlex.quote(expected['fence_path'])
    helper = _python_helper_args(control, command, backend['Image'])
    offset = helper.index('--entrypoint')
    helper[offset:offset] = preservation_mounts(backend, control.volume, mode)
    result = bounded_capture(helper, data=b'', timeout=90, maximum=1024 * 1024)
    require(result.returncode == 0, 'read-only preservation probe failed')
    require(json.loads(result.stdout) == expected,
            'preserved native control/fence/ledger differs from the live diagnostic')


def stop_or_verify(role, original, frontend_exited_at):
    if role == 'frontend' and frontend_exited_at is not None:
        after = inspect_container(original['Id'])
        require(service_pin(after) == service_pin(original)
                and clean_exit_time(after) == frontend_exited_at,
                'previously exited frontend changed')
        return
    docker_capture('stop', '--time', '-1', original['Id'], timeout=60)
    after = inspect_container(original['Id'])
    state = after['State']
    require(service_pin(after) == service_pin(original)
            and state.get('Running') is False and state.get('Pid') == 0
            and state.get('ExitCode') in ({0} if role == 'backend' else {0, 143})
            and state.get('OOMKilled') is False, 'graceful stop is not confirmed')


def stop(args):
    from docker_dev import _compose_identity, _select_source
    from docker_dev_host import require_host
    origin, successor = operation_origin(vars(args))
    for value, pattern in ((args.attempt, '[0-9a-f]{32}'),
                           (args.config_sha256, '[0-9a-f]{64}'), (args.image_id, 'sha256:[0-9a-f]{64}')):
        require(isinstance(value, str) and re.fullmatch(pattern, value), 'full immutable pins required')
    require(type(args.apply) is bool and args.apply == (args.expected_plan_sha256 is not None),
            'apply requires the exact preview digest')
    if args.apply:
        require(re.fullmatch('[0-9a-f]{64}', args.expected_plan_sha256), 'invalid preview digest')
    require_host()
    selected, layout = _select_source(Path(args.repo_root).resolve(strict=True), args.source_root)
    identity = _compose_identity(layout)
    control = BuildControl(identity, args.image_id)
    require(not control.namespace, 'namespaced native control is outside this recipe')
    phase = PHASE if args.apply else PHASE + '-preview'
    inputs = {'attempt': args.attempt, origin + '_attempt': successor,
              'source_root': str(selected), 'config_sha256': args.config_sha256,
              'port': args.port, 'image_id': args.image_id,
              'controller_sha256': sha(Path(__file__).read_bytes())}
    journal_path = 'verification/' + PHASE + '-' + successor + '.json'
    require(control.read(journal_path, optional=True) is None,
            'stop intent already exists; observe it without repeating the signal')
    with control.operation(phase, inputs) as operation:
        plan, actual = collect(control, args, selected, operation)
        if origin == 'iteration':
            verify_preserved(control, actual['backend'], plan['guest']['preserved'], mode=plan['mode'])
        digest = sha(canonical(plan))
        control.write(operation['root'] + '/plan.json', plan)
        if not args.apply:
            operation['receipt'].update(state='succeeded', result={'plan_sha256': digest})
            print(json.dumps({'state': 'preview-passed', 'plan_sha256': digest}))
            return
        preview = control.read(PHASE + '-preview/verified.json')
        require_apply_plan(preview, inputs, args.expected_plan_sha256, digest)
        require(control.read(PHASE + '-preview/attempts/' + preview['attempt'] + '/terminal.json') == preview,
                'preview terminal differs')
        fresh, _ = collect(control, args, selected, operation)
        require(fresh == plan, 'evidence changed immediately before stop')
        journal = {'schema': 'fullmag.preowner-probe-stop.v1', 'state': 'stop-intent',
                   'plan_sha256': digest, 'plan': plan, 'operation_root': operation['root'],
                   'native_owner_drained': False}
        control.write(journal_path, journal)
        operation['daemon_pending'] = True
        for role in ('backend', 'frontend'):
            stop_or_verify(role, actual[role], plan.get('frontend_exited_at'))
        verify_preserved(control, actual['backend'], plan['guest']['preserved'], mode=plan['mode'])
        journal.update(state='stopped-confirmed', data_preserved=True)
        control.write(journal_path, journal)
        operation['daemon_pending'] = False
        operation['receipt'].update(state='succeeded', result={'state': 'stopped-confirmed',
            'journal_path': journal_path, 'native_owner_drained': False, 'computation_replayed': False})
        print(json.dumps(operation['receipt']['result']))
