"""Docker cache retirement required before a registered worktree is completed."""
import hashlib
import json
from pathlib import Path
import re
import shlex
import uuid

from docker_build_control import (BuildControl, BuildControlError, ControlOutcomeUnknown,
    MIN_FREE_CONTROL_BYTES, _exact_local_image_id, bounded_capture, docker_capture, toolchain_configuration)
from docker_compose_identity import compose_project_identity
from docker_engine_inventory import current_engine, managed_engine
from docker_named_volume_safety import validate_local_named_volume
import docker_shared_build_storage as shared


def retirement_helper_binding(control, selected):
    """Pin installed guest provenance independently of mutable image tags."""
    receipt = (control.read('image-backend/verified.json', optional=True)
               or control.read('image-backend/current.json', optional=True))
    if (not isinstance(receipt, dict) or receipt.get('state') != 'succeeded'
            or receipt.get('compose_project') != control.project or receipt.get('control_volume') != control.volume
            or re.fullmatch(r'sha256:[a-f0-9]{64}', receipt.get('image_id', '')) is None):
        raise BuildControlError('Retirement requires the retained immutable backend helper image')
    helpers = selected / 'docker/all-in-one'
    hashes = {}
    for name in ('backend_shared_store.py', 'backend_group_retirement.py'):
        path = helpers / name
        if path.is_symlink() or not path.is_file():
            raise BuildControlError('Retirement requires regular helper sources: ' + name)
        hashes[name] = hashlib.sha256(path.read_bytes()).hexdigest()
    return {"image_id": receipt["image_id"], "source_sha256": hashes}


def _retire_groups(control, selected, cache_project_id, unit_keys, operation):
    # Nothing can mutate a namespace until we dispatch the guest below.
    operation['daemon_pending'] = False
    if not unit_keys:
        return {'state': 'succeeded', 'unit_keys': []}
    helper = retirement_helper_binding(control, selected)
    plan_sha256 = operation["receipt"]["inputs"]["plan_sha256"]
    if re.fullmatch(r"[a-f0-9]{64}", plan_sha256) is None:
        raise BuildControlError("Group retirement requires its exact plan digest")
    if current_engine() is not None:
        from docker_cache_retirement import PLAN_PATH, _canonical, _require_plan_binding
        plan = control.read(PLAN_PATH)
        if hashlib.sha256(_canonical(plan)).hexdigest() != plan_sha256:
            raise BuildControlError("Group retirement plan changed before dispatch")
        _require_plan_binding(plan, control)
        if "retirement_helper" in plan and plan["retirement_helper"] != helper:
            raise BuildControlError("Group retirement helper changed before dispatch")
    hashes = helper["source_sha256"]
    image = json.loads(docker_capture('image', 'inspect', helper['image_id']).stdout)
    if len(image) != 1 or image[0]['Id'] != helper['image_id']:
        raise BuildControlError('Retirement helper image differs')
    names = shared.shared_volume_names(cache_project_id)
    volume = names[shared.PACKAGE_ROLE]
    observed = json.loads(docker_capture('volume', 'inspect', volume).stdout)
    if len(observed) != 1:
        raise BuildControlError('Shared package volume is ambiguous')
    validate_local_named_volume(observed[0], volume)
    if any(observed[0].get('Labels', {}).get(k) != v for k, v in shared.shared_volume_labels(cache_project_id, shared.PACKAGE_ROLE).items()):
        raise BuildControlError('Shared package labels differ before retirement')
    # Dockerfile.backend installs these modules read-only for UID 65532, even
    # when the checkout is private. Verify both before importing either one.
    code = '''import hashlib,json,pathlib,sys
source=pathlib.Path('/opt/fullmag')
expected=json.loads(sys.argv[1])
def hashes(): return {name:hashlib.sha256((source/name).read_bytes()).hexdigest() for name in expected}
try:
    if hashes()!=expected: raise ValueError('retirement helper sources differ')
except (OSError,ValueError):
    sys.stdout.buffer.write(b'fullmag.retirement-helper-source-rejected.v1\\n')
    sys.exit(78)
sys.path.insert(0,str(source))
import backend_group_retirement as guest
if guest.SCHEMA!='fullmag.shared-group-retirement.v2':
    sys.stdout.buffer.write(b'fullmag.retirement-helper-source-rejected.v1\\n')
    sys.exit(78)
archive=pathlib.Path('/control/cache-retirement/group-intents')
archive.mkdir(parents=True,exist_ok=True)
try:
    result=guest.retire(pathlib.Path('/opt/fullmag/shared-backend'),json.loads(sys.argv[2]),
                        sys.argv[3],archive,plan_sha256=sys.argv[4])
except guest.GroupPreflightBusy:
    print(json.dumps({'schema':'fullmag.group-retirement-preflight.v1','reason':'store-busy',
                      'plan_sha256':sys.argv[4],'helper_source_sha256':expected}))
    sys.exit(75)
if hashes()!=expected: raise RuntimeError('retirement helper sources changed during execution')
print(json.dumps(result))
'''
    command = shlex.join(['/usr/local/bin/python3', '-I', '-B', '-S', '-c', code,
                          json.dumps(hashes), json.dumps(unit_keys), volume, plan_sha256])
    probe = BuildControl(control.identity, helper['image_id'])
    if (probe.volume != control.volume or probe.namespace != control.namespace
            or probe.namespace_registry_sha256 != control.namespace_registry_sha256):
        raise BuildControlError('Retirement helper no longer targets the leased control namespace')
    name = 'fullmag-group-retirement-' + uuid.uuid4().hex
    args = probe.helper_args(command, name=name)
    args[args.index('--entrypoint'):args.index('--entrypoint')] = [
        '--mount', 'type=volume,src='+volume+',dst=/opt/fullmag/shared-backend,volume-nocopy']
    args[args.index('--memory')+1] = '256m'
    operation['daemon_pending'] = True
    result = bounded_capture(args, data=b'', timeout=600, maximum=1024*1024)
    if result.returncode == 75:
        proof = json.loads(result.stdout)
        if proof == {"schema": "fullmag.group-retirement-preflight.v1", "reason": "store-busy",
                     "plan_sha256": plan_sha256, "helper_source_sha256": hashes}:
            operation["receipt"]["group_preflight"] = {
                **proof, "helper_image_id": helper["image_id"], "helper_name": name,
            }
            operation["daemon_pending"] = False
            raise BuildControlError("Shared package store busy before group retirement; retry this plan")
    if result.returncode == 78 and result.stdout == b'fullmag.retirement-helper-source-rejected.v1\n':
        operation['daemon_pending'] = False
        raise BuildControlError('Retained backend image lacks matching retirement modules; no group intent created')
    if result.returncode:
        raise ControlOutcomeUnknown('Group retirement did not confirm completion; preserve plan and retry after inspecting helper '+name+': '+result.stderr.decode(errors='replace')[-2048:])
    proof = json.loads(result.stdout)
    if proof.get('state') != 'succeeded' or proof.get('unit_keys') != unit_keys:
        raise ControlOutcomeUnknown('Group retirement returned an unbound receipt')
    operation['daemon_pending'] = False
    proof['helper_image_id'] = helper['image_id']
    proof['helper_source_sha256'] = hashes
    return proof


def _stdout_text(result):
    raw = result.stdout
    return raw.decode('utf-8', 'replace') if isinstance(raw, (bytes, bytearray)) else str(raw)


def _prune_worktree_images(compose_project):
    """Remove per-worktree derived image tags (fullmag/<compose_project>-*) safely without -f."""
    if not isinstance(compose_project, str) or not compose_project.startswith('fullmag-worktree-'):
        return []
    prefix = f'fullmag/{compose_project}-'
    try:
        listed = _stdout_text(docker_capture(
            'image', 'ls', '--format', '{{.Repository}}:{{.Tag}}',
            '--filter', f'reference={prefix}*',
        ))
    except (BuildControlError, OSError):
        return []
    removed = []
    for raw in listed.splitlines():
        ref = raw.strip()
        if not ref or not ref.startswith(prefix) or ref.endswith(':<none>'):
            continue
        try:
            docker_capture('image', 'rm', ref)
            removed.append(ref)
        except (BuildControlError, OSError):
            # Keep any tag still referenced by an active container or external pin.
            continue
    return sorted(set(removed))


def _has_no_docker_state(identity, layout, *, strict=False):
    """Return True only when read-only Docker probes confirm zero containers, volumes, or images for this worktree."""
    project = identity.get('project_name')
    worktree_id = identity.get('worktree_id') or layout.get('worktree_id')
    if not isinstance(project, str) or not project.startswith('fullmag-worktree-'):
        return False
    try:
        from bootstrap_docker_toolchain import control_volume_name
        from docker_backend_volume_cache import LABEL_WORKTREE
        from docker_frontend_cache import VOLUME_PROJECT_LABEL
        control_vol = control_volume_name(project)
        if _stdout_text(docker_capture(
            'ps', '-a', '--format', '{{.ID}}',
            '--filter', f'label=com.docker.compose.project={project}',
        )).strip():
            return False
        for label_filter in (
            f'label=com.docker.compose.project={project}',
            f'label=org.fullmag.compose.project={project}',
            f'label={VOLUME_PROJECT_LABEL}={project}',
            f'label=com.fullmag.toolchain.control.project={project}',
            *(
                (f'label=org.fullmag.source.worktree-id={worktree_id}', f'label={LABEL_WORKTREE}={worktree_id}')
                if isinstance(worktree_id, str) and worktree_id else ()
            ),
        ):
            if _stdout_text(docker_capture('volume', 'ls', '--format', '{{.Name}}', '--filter', label_filter)).strip():
                return False
        all_volumes = [
            line.strip()
            for line in _stdout_text(docker_capture('volume', 'ls', '--format', '{{.Name}}')).splitlines()
            if line.strip()
        ]
        for vol in all_volumes:
            if vol == control_vol or project in vol or (isinstance(worktree_id, str) and worktree_id and worktree_id in vol):
                return False
        if _stdout_text(docker_capture(
            'image', 'ls', '--format', '{{.Repository}}:{{.Tag}}',
            '--filter', f'reference=fullmag/{project}-*',
        )).strip():
            return False
    except (BuildControlError, OSError, ImportError):
        if strict:
            raise
        return False
    if any(v.startswith(shared.PACKAGE_VOLUME_PREFIX + "-") for v in all_volumes):
        from docker_completed_cache_reconcile import require_namespace_absence
        require_namespace_absence(current_engine(), identity, layout, set(all_volumes))
    return True


def control_helper_image(identity, helper_image=None):
    """Select the immutable control helper without pulling or building it."""
    if helper_image is None:
        configured = toolchain_configuration(Path(identity['source_root']), identity)
        return configured['services']['fem-gpu-toolchain']['build']['args']['FULLMAG_CUDA_BASE_IMAGE']
    # A source-only historical checkout need not contain today's Compose
    # files. This selects only an installed control helper; target identity,
    # leases, inventory and namespace retirement remain unchanged.
    if (not isinstance(helper_image, str)
            or re.fullmatch(r'sha256:[a-f0-9]{64}', helper_image) is None):
        raise BuildControlError('Retirement helper requires a full immutable local image ID')
    if not _exact_local_image_id(helper_image, helper_image):
        raise BuildControlError('Retirement helper image is not installed locally; no pull or build is allowed')
    return helper_image


@managed_engine
def finish(layout, task_id, owner, *, resume=None, helper_image=None, close_stopped=False):
    """Called under storage's worktree lock after exact registry owner validation."""
    from docker_backend_volume_cache import _safe_project_id
    from docker_cache_retirement import retire
    from docker_group_close import cleanup_receipt
    identity = compose_project_identity(layout)
    if identity['checkout_kind'] != 'worktree':
        raise BuildControlError('Automatic worktree completion cannot retire the main checkout')
    if resume is None and helper_image is None and _has_no_docker_state(identity, layout, strict=True):
        result = {
            'state': 'succeeded',
            'mode': 'no-docker-state',
            'compose_project': identity['project_name'],
            'control_helper_image': None,
            'receipt': None,
        }
        if close_stopped:
            result["container_cleanup"] = cleanup_receipt(identity["project_name"])
        if current_engine() is not None:
            current_engine().recheck()
            result["engine_binding"] = current_engine().to_record()
        return result
    selected = Path(identity['source_root'])
    helper_image = control_helper_image(identity, helper_image)
    control = BuildControl(identity, helper_image)
    if current_engine() is not None:
        # Never initialize a different store when retrying a pinned operation.
        from docker_cache_retirement import PLAN_PATH, _require_plan_binding
        from bootstrap_docker_toolchain import control_volume_name
        volumes = _stdout_text(docker_capture("volume", "ls", "--format", "{{.Name}}")).splitlines()
        if control_volume_name(control.project) in volumes:
            plan = control.read(PLAN_PATH, optional=True)
            if plan is not None:
                _require_plan_binding(plan, control)
            elif resume is not None:
                raise BuildControlError("No matching retirement plan for this resume")
        elif resume is not None:
            raise BuildControlError("Missing original control volume for retirement resume")
    control.prepare(minimum_free_bytes=MIN_FREE_CONTROL_BYTES)
    cache_project_id = _safe_project_id(layout)
    result = retire(control, layout, task_id, owner, resume=resume, close_stopped=close_stopped,
        retire_namespaces=lambda keys, operation: _retire_groups(
            control, selected, cache_project_id, keys, operation))
    removed_images = _prune_worktree_images(control.project) if result.get('state') == 'succeeded' else []
    receipt = {
        'state': result['state'],
        'compose_project': control.project,
        'control_helper_image': control.image,
        'receipt': 'docker-volume://' + control.volume + '/' + control.subpath('cache-retirement/result.json'),
    }
    if current_engine() is not None:
        receipt["engine_binding"] = current_engine().to_record()
    if close_stopped:
        receipt["container_cleanup"] = result.get("container_cleanup", cleanup_receipt(control.project))
    if removed_images:
        receipt['removed_worktree_images'] = removed_images
    return receipt
