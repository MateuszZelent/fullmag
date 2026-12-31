"""Docker cache retirement required before a registered worktree is completed."""
import hashlib
import json
import os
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
    binding = {"image_id": receipt["image_id"], "source_sha256": hashes}
    # A refused startup can leave an older helper in the development image.
    # Pin both IDs and still verify the selected checkout's exact modules
    # before the plan, on replay and before importing anything with mounts.
    image = getattr(control, "diagnostic_helper_image", None)
    if image is not None:
        if (image != control.image or not re.fullmatch("sha256:[a-f0-9]{64}", image)
                or not re.fullmatch("[a-f0-9]{64}", os.getenv("FULLMAG_CLOSE_DIAGNOSTIC_TERMINAL_SHA256", ""))):
            raise BuildControlError("Unpinned diagnostic retirement helper")
        binding.update(image_id=image, original_image_id=receipt["image_id"])
    return binding


_GUEST_IMPORT = '''import hashlib,json,pathlib,sys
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
'''


def preflight_retirement_helper(control, helper):
    """Prove the installed pair without exposing the control or package volumes."""
    probe = BuildControl(control.identity, helper['image_id'])
    if (probe.volume != control.volume or probe.namespace != control.namespace
            or probe.namespace_registry_sha256 != control.namespace_registry_sha256):
        raise BuildControlError('Retirement preflight control namespace changed')
    probe.namespace = ""
    command = shlex.join(['/usr/local/bin/python3', '-I', '-B', '-S', '-c',
                          _GUEST_IMPORT + "sys.stdout.buffer.write(b'verified\\n')",
                          json.dumps(helper["source_sha256"])])
    args = probe.helper_args(command, name='fullmag-retirement-check-' + uuid.uuid4().hex)
    while '--mount' in args:
        index = args.index('--mount')
        del args[index:index + 2]
    result = bounded_capture(args, data=b'', timeout=60, maximum=4096)
    if result.returncode or result.stdout != b'verified\n':
        raise BuildControlError("Retirement preflight failed for the pinned backend image, group retained")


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
    code = _GUEST_IMPORT + '''archive=pathlib.Path('/control/cache-retirement/group-intents')
archive.mkdir(parents=True,exist_ok=True)
try:
    result=guest.retire(pathlib.Path('/opt/fullmag/shared-backend'),json.loads(sys.argv[2]),
                        sys.argv[3],archive,plan_sha256=sys.argv[4])
except (guest.GroupPreflightBusy, guest.GroupPreflightRejected) as refusal:
    if hashes()!=expected: raise RuntimeError('retirement helper sources changed during preflight')
    reason='store-busy' if isinstance(refusal,guest.GroupPreflightBusy) else 'inventory-rejected'
    print(json.dumps({'schema':'fullmag.group-retirement-preflight.v1','reason':reason,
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
        reason = proof.get("reason") if isinstance(proof, dict) else None
        if reason in ("store-busy", "inventory-rejected") and proof == {
                "schema": "fullmag.group-retirement-preflight.v1", "reason": reason,
                "plan_sha256": plan_sha256, "helper_source_sha256": hashes}:
            operation["receipt"]["group_preflight"] = {
                **proof, "helper_image_id": helper["image_id"], "helper_name": name,
            }
            operation["daemon_pending"] = False
            if reason == "inventory-rejected":
                raise BuildControlError("Group retirement preflight rejected the inventory; inspect the group before retrying")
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


def _private_image_references(project):
    from docker_worktree_images import tag_family
    if not re.fullmatch("fullmag-worktree-[a-z0-9_-]+", project):
        raise BuildControlError("Image retirement requires one registered worktree project")
    raw = _stdout_text(docker_capture("image", "ls", "--format", "{{.Repository}}:{{.Tag}}"))
    return sorted({ref for ref in raw.splitlines() if tag_family(ref, project)})


def _prune_worktree_images(control, operation):
    """Retire verified secondary aliases only, while this group's lease is live."""
    from docker_engine_inventory import inspect_consumers
    from docker_toolchain_catalog import verify_consumer
    from docker_worktree_images import classify_reference

    project = control.project
    binding = current_engine()
    if binding is None:
        raise BuildControlError("Image retirement needs an active engine binding")
    plan_sha = operation["receipt"]["inputs"]["plan_sha256"]
    path = "cache-retirement/image-plan.json"
    result_path = "cache-retirement/image-result.json"
    origin = {"schema": "fullmag.worktree-image-retirement.v2", "compose_project": project,
              "engine_binding": binding.to_record(), "plan_sha256": plan_sha}

    def fence():
        binding.recheck()
        control._assert_live_operation_helper(operation)
        closing = control.read("cache-retirement/closing.json")
        if closing.get("plan_sha256") != plan_sha or closing.get("compose_project") != project:
            raise BuildControlError("Private image retirement lost the group fence")

    def inspect(reference):
        rows = json.loads(_stdout_text(docker_capture("image", "inspect", reference)))
        if not isinstance(rows, list) or len(rows) != 1 or not isinstance(rows[0], dict):
            raise BuildControlError("Image retirement requires an unambiguous immutable ID")
        return rows[0]

    def classify(references):
        if not references:
            return []
        receipt = control.read("toolchain/verified.json", optional=True)
        pin = receipt.get("toolchain_pin") if isinstance(receipt, dict) else None
        if pin:
            verify_consumer(binding, control, receipt)
        consumers = inspect_consumers(binding).documents
        return [classify_reference(project, ref, inspect(ref), consumers, pin) for ref in references]

    fence()
    plan = control.read(path, optional=True)
    prior = control.read(result_path, optional=True)
    if plan is None:
        if prior is not None:
            raise BuildControlError("Image result exists without its original plan")
        plan = dict(origin, entries=classify(_private_image_references(project)))
        control.write(path, plan)
    if (control.read(path) != plan or not isinstance(plan, dict)
            or any(plan.get(k) != v for k, v in origin.items()) or not isinstance(plan.get("entries"), list)):
        raise BuildControlError("Image plan differs from the original group or engine")
    entries = plan["entries"]
    removed = [item["reference"] for item in entries if item["state"] == "eligible-alias"]
    retained = [item for item in entries if item["state"] == "retained"]
    if len(removed) + len(retained) != len(entries):
        raise BuildControlError("Image retirement plan contains an unknown state")
    result = dict(origin, removed_tags=removed, retained=retained, reclaimed_layer_bytes=None)
    if prior is not None:
        if prior != result or set(removed).intersection(_private_image_references(project)):
            raise BuildControlError("Image alias reappeared or the original receipt differs")
        return prior
    for target in entries:
        if target["state"] != "eligible-alias":
            continue
        reference, identifier = target["reference"], target["image_id"]
        key = hashlib.sha256(reference.encode()).hexdigest()
        intent_path = "cache-retirement/untag-" + key + ".json"
        intent = dict(origin, target=target)
        prepared = dict(intent, phase="prepared")
        dispatched = dict(intent, phase="dispatched")
        previous = control.read(intent_path, optional=True)
        fence()
        if reference in _private_image_references(project):
            # Old unphased intents may already have reached the engine. Only
            # a prepared entry under the current lease is safe to revalidate.
            if (previous not in (None, prepared) or operation.get("daemon_pending")
                    or classify([reference]) != [target]):
                raise BuildControlError("Image tag or its pins changed after admission")
            if previous is None:
                control.write(intent_path, prepared)
            if control.read(intent_path) != prepared or inspect(reference).get("Id") != identifier:
                raise BuildControlError("Image alias changed before retirement")
            fence()
            control.write(intent_path, dispatched)
            if control.read(intent_path) != dispatched:
                raise BuildControlError("Image alias dispatch record changed before retirement")
            operation["daemon_pending"] = True
            if binding.engine == "podman":
                # Native untag binds the exact ID and one local reference.
                result_run = bounded_capture(binding.native_argv("untag", identifier, reference), timeout=90)
                if result_run.returncode:
                    raise ControlOutcomeUnknown("Podman did not confirm the requested image alias removal")
            else:
                docker_capture("image", "rm", "--no-prune", reference)
        elif previous not in (intent, dispatched):
            raise BuildControlError("Image disappeared before its detachment intent")
        receipt = control.read("toolchain/verified.json")
        if (reference in _private_image_references(project)
                or inspect(receipt["toolchain_pin"]["anchor"]).get("Id") != identifier):
            raise ControlOutcomeUnknown("The removed tag or its independent layer anchor could not be verified")
        operation["daemon_pending"] = False
    if set(_private_image_references(project)) != {row["reference"] for row in retained}:
        raise BuildControlError("Private image references changed while closing the group")
    control.write(result_path, result)
    return result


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
        # Match the same service and helper identities as retirement, even
        # when only the Fullmag label survived or a helper has already exited.
        labels = [f'com.docker.compose.project={project}', f'org.fullmag.compose.project={project}']
        if isinstance(worktree_id, str) and worktree_id:
            labels.append(f'org.fullmag.source.worktree-id={worktree_id}')
        for label in labels:
            if _stdout_text(docker_capture(
                'ps', '-a', '--format', '{{.ID}}', '--filter', 'label=' + label,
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
        if _private_image_references(project):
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
            'control_preserved': False, 'retired_control_volume_removed': False,
            'control_reason': 'no-docker-state',
            'control_preservation': {'state': 'absent', 'allocated_bytes': 0},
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
    explicit_helper = helper_image is not None
    helper_image = control_helper_image(identity, helper_image)
    control = BuildControl(identity, helper_image)
    if explicit_helper and close_stopped and "FULLMAG_CLOSE_DIAGNOSTIC_TERMINAL_SHA256" in os.environ:
        control.diagnostic_helper_image = helper_image
    if resume is not None:
        control.prepare(minimum_free_bytes=MIN_FREE_CONTROL_BYTES, existing_only=True)
    if current_engine() is not None:
        # Never initialize a different store when retrying a pinned operation.
        from docker_cache_retirement import PLAN_PATH, _require_plan_binding
        from bootstrap_docker_toolchain import control_volume_name
        volumes = _stdout_text(docker_capture("volume", "ls", "--format", "{{.Name}}")).splitlines()
        if control_volume_name(control.project) in volumes:
            plan = control.read(PLAN_PATH, optional=True)
            if plan is not None:
                _require_plan_binding(plan, control)
            # A failed helper admission can precede the plan. retire() checks
            # the original receipt, lease and absence of every later output.
        elif resume is not None:
            raise BuildControlError("Missing original control volume for retirement resume")
    if resume is None:
        control.prepare(minimum_free_bytes=MIN_FREE_CONTROL_BYTES, retirement=True)
    cache_project_id = _safe_project_id(layout)
    result = retire(control, layout, task_id, owner, resume=resume, close_stopped=close_stopped,
        retire_images=_prune_worktree_images,
        retire_namespaces=lambda keys, operation: _retire_groups(
            control, selected, cache_project_id, keys, operation))
    preservation = result.get("control_preservation")
    if (not isinstance(preservation, dict) or preservation.get("state") != "control_preserved"
            or not isinstance(preservation.get("pin"), dict)
            or preservation["pin"].get("control_volume") != control.volume):
        raise BuildControlError("Missing control preservation receipt after cache retirement")
    receipt = {
        'state': result['state'],
        'control_preserved': True, 'retired_control_volume_removed': False,
        'control_reason': preservation["reason"], 'control_preservation': preservation,
        'compose_project': control.project,
        'control_helper_image': control.image,
        'receipt': 'docker-volume://' + control.volume + '/' + control.subpath('cache-retirement/result.json'),
    }
    if current_engine() is not None:
        receipt["engine_binding"] = current_engine().to_record()
    if close_stopped:
        receipt["container_cleanup"] = result.get("container_cleanup", cleanup_receipt(control.project))
    if "image_cleanup" in result:
        receipt["image_cleanup"] = result["image_cleanup"]
        receipt["removed_worktree_images"] = result["image_cleanup"]["removed_tags"]
    return receipt
