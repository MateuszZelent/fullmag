"""Run interpreted control checks in the selected DEV service or offline helper."""
import argparse
import ast
import hashlib
import stat
import json
import re
import shlex
import uuid
from pathlib import Path, PurePosixPath
import sys

import fullmag_storage as storage
from docker_build_control import (
    BuildControl, BuildControlError, ControlOutcomeUnknown, bounded_capture, canonical, docker_capture, mirror_console, require_host,
)
from docker_compose_identity import compose_project_identity, validate_source_labels
from docker_engine_inventory import managed_engine
from docker_storage_writers import (
    FRONTEND_ACTIVE, FRONTEND_HISTORY_SCOPES, FRONTEND_HISTORY_WRITERS, MAX_LOG_BYTES, MAX_VERIFICATION_ATTEMPTS,
)


# Keep the fast, isolated contract checks independent of application oracles.
# The separate Podman qualification driver owns multi-group and failure probes.
STORAGE_CHECKS = {
    'storage-p0': (
        'test_docker_engine_inventory', 'test_docker_storage_inventory',
        'test_docker_group_close', 'test_docker_group_preservation',
        'test_docker_worktree_finish', 'test_docker_retirement_crash_boundary',
        'test_docker_volume_verification_interrupted', 'test_docker_preaccepted_clock',
    ),
    'storage-p1': (
        'test_backend_package_metrics', 'test_backend_package_profile',
        'test_backend_package_aliases', 'test_backend_package_trial',
    ),
    'storage-p2': (
        'test_docker_toolchain_catalog', 'test_docker_toolchain_extension', 'test_backend_dev_inputs',
        'test_backend_shared_store', 'test_backend_shared_integration',
        'test_backend_shared_recovery', 'test_docker_shared_build_storage',
    ),
    'storage-p3': (
        'test_docker_disk_budget', 'test_podman_admission', 'test_podman_storage_watch',
        'test_podman_verification_settlement', 'test_docker_dev_group_budget',
        'test_backend_auto_maintenance', 'test_backend_package_backup_retirement',
        'test_docker_worktree_images', 'test_docker_volume_cache_maintenance',
    ),
    'storage-p4': (
        'test_docker_storage_writers', 'test_podman_storage_readback', 'test_podman_storage_performance',
        'test_backend_compiler_cache',
        'test_docker_frontend_cache_named_volume',
        'test_docker_nf_common_volume', 'test_docker_boris_host_admission',
        'test_docker_script_output_permissions', 'test_docker_script_output_mounts', 'test_linux_native_host',
        'test_docker_volume_checks',
    ),
}
STORAGE_CHECKS['storage-lifecycle'] = tuple(name for group in STORAGE_CHECKS.values() for name in group)


BASE_IMPLEMENTATIONS = ('docker_build_control', 'docker_volume_dev', 'docker_volume_activate',
                        'docker_volume_stop_failed', 'docker_volume_checks',
                        'docker_shared_build_storage', 'docker_backend_volume_cache',
                        'docker_volume_cache_maintenance', 'docker_cache_retirement', 'docker_worktree_finish')
OPTIONAL_IMPLEMENTATIONS = ('docker_diagnostic_source_checks', 'docker_volume_preowner_probe_stop',
                            'docker_group_storage', 'docker_helper_source', 'docker_volume_activation_reconcile', 'docker_volume_accepted_reattach',
                            'docker_activation_history_policy', 'docker_activation_history_reader', 'docker_activation_history_storage',
                            'docker_activation_history', 'docker_activation_history_inventory',
                            'docker_activation_history_admission', 'docker_activation_history_output',
                            'docker_volume_pre_admission_recreate', 'docker_volume_pre_admission_selector',
                            'docker_volume_pending_continuation', 'docker_volume_native_init_successor',
                            'docker_volume_drained_successor', 'docker_volume_reconcile',
                            'docker_volume_prestart_recovery', 'docker_volume_terminal_prestart_recovery',
                            'docker_volume_network_failure_reconcile')


_ORACLE_WHEEL_ROOT = Path('/opt/fullmag/control/verification')
_ORACLE_WHEEL_NAME = 'mpmath-1.3.0-py3-none-any.whl'


def _oracle_wheel_binding(source, reference):
    if reference is None:
        return None
    if not isinstance(reference, str) or any(char in reference for char in '\0\r\n:'):
        raise BuildControlError('Oracle wheel reference is invalid')
    path = PurePosixPath(reference)
    if (str(path) != reference or '..' in path.parts
            or not path.is_relative_to(_ORACLE_WHEEL_ROOT)
            or path.name != _ORACLE_WHEEL_NAME):
        raise BuildControlError('Oracle wheel must be a canonical group verification reference')
    pin_source = Path(source) / 'scripts/antenna_triangle_surface_oracle.py'
    try:
        raw = pin_source.read_bytes()
        pins = [ast.literal_eval(node.value) for node in ast.parse(raw).body
                if isinstance(node, ast.Assign)
                and any(isinstance(target, ast.Name) and target.id == 'WHEEL_SHA'
                        for target in node.targets)]
    except (OSError, SyntaxError, ValueError, TypeError) as error:
        raise BuildControlError('Oracle wheel source pin is unavailable') from error
    if len(pins) != 1 or not isinstance(pins[0], str) or re.fullmatch(r'[0-9a-f]{64}', pins[0]) is None:
        raise BuildControlError('Oracle wheel source pin is invalid')
    return {'path': reference, 'sha256': pins[0], 'source_sha256': hashlib.sha256(raw).hexdigest()}


def _verify_oracle_wheel(binding, source=Path('/opt/fullmag/source')):
    if not isinstance(binding, dict) or _oracle_wheel_binding(source, binding.get('path')) != binding:
        raise BuildControlError('Oracle wheel binding differs from the selected source')
    path = Path(binding['path'])
    try:
        if path.resolve(strict=True) != path:
            raise BuildControlError('Oracle wheel path is not canonical')
        before = path.stat()
        if not stat.S_ISREG(before.st_mode) or not 0 < before.st_size <= 2 * 1024 * 1024:
            raise BuildControlError('Oracle wheel must be a bounded regular file')
        data = path.read_bytes()
        after = path.stat()
    except OSError as error:
        raise BuildControlError('Oracle wheel is unavailable') from error
    identity = lambda value: (value.st_dev, value.st_ino, value.st_size, value.st_mtime_ns, value.st_ctime_ns)
    if identity(before) != identity(after) or hashlib.sha256(data).hexdigest() != binding['sha256']:
        raise BuildControlError('Oracle wheel digest or identity differs')
    return {**binding, 'file_identity': identity(after)}


def _validate_offline_result(value, modules, *, implementations=BASE_IMPLEMENTATIONS):
    expected = {'exit_code', 'source_inputs_stable', 'source_files',
                'source_mount_readonly', 'control_mount_writable', 'tmpdir', 'stdout', 'stderr'}
    if not isinstance(value, dict) or set(value) != expected:
        raise BuildControlError('Offline check result fields differ')
    code = value['exit_code']
    if type(code) is not int or not -255 <= code <= 255:
        raise BuildControlError('Offline check exit code is invalid')
    for flag in ('source_inputs_stable', 'source_mount_readonly', 'control_mount_writable'):
        if value[flag] is not True:
            raise BuildControlError('Offline check did not confirm ' + flag)
    if value['tmpdir'] != '/control/verification/offline-check-tmp':
        raise BuildControlError('Offline check temporary path differs')
    if not isinstance(value['stdout'], str) or not isinstance(value['stderr'], str):
        raise BuildControlError('Offline check diagnostics are invalid')
    files = value['source_files']
    if not isinstance(files, dict) or not 1 <= len(files) <= 64:
        raise BuildControlError('Offline check source hashes are missing or unbounded')
    for name, digest in files.items():
        if not isinstance(name, str):
            raise BuildControlError('Offline check source path is invalid')
        path = PurePosixPath(name)
        if (not name.startswith('/opt/fullmag/source/scripts/') or str(path) != name
                or '..' in path.parts or path.suffix != '.py'
                or not isinstance(digest, str) or re.fullmatch(r'[0-9a-f]{64}', digest) is None):
            raise BuildControlError('Offline check source hash is invalid')
    required = set(modules) | set(implementations)
    if any('/opt/fullmag/source/scripts/' + name + '.py' not in files for name in required):
        raise BuildControlError('Offline check source hashes omit required modules')
    return value


def _initial_offline_image(receipt, document, identity, attempt):
    inputs = receipt.get('inputs', {})
    image = inputs.get('image_id')
    if (receipt.get('phase') != 'development'
            or receipt.get('attempt') != attempt
            or receipt.get('compose_project') != identity['project_name']
            or inputs.get('source_root') != identity['source_root']
            or inputs.get('source_worktree_id') != identity['worktree_id']
            or inputs.get('source_project_id') != identity['project_id']
            or document.get('name') != identity['project_name']
            or document.get('services', {}).get('backend', {}).get('image') != image
            or not isinstance(image, str)
            or re.fullmatch(r'sha256:[0-9a-f]{64}', image) is None):
        raise BuildControlError('Initial offline checks require the selected attempt and immutable Compose image')
    return image


def _confirm_checks_exit(operation, nonce, result):
    marker = f"\nFULLMAG_QA_EXIT={nonce}:{result.returncode}\n".encode()
    if not result.stderr.endswith(marker):
        raise ControlOutcomeUnknown("Interpreted checks lost their guest exit record")
    result.stderr = result.stderr[:-len(marker)]
    operation['daemon_pending'] = False
    operation['receipt']['confirmed_guest_exits'] = [result.returncode]


def _offline_checks(control, selected, observed, modules, operation, *, initial_attempt=None):
    """Verify source contracts without starting a stopped application service.

    The short helper is part of the selected Compose group. It has no network,
    daemon socket, GPU, or user-data mount. Only its control volume is writable.
    """
    initial_binding = None
    if initial_attempt is not None:
        if observed is not None or re.fullmatch(r'[0-9a-f]{32}', initial_attempt) is None:
            raise BuildControlError('Initial offline checks require an explicit attempt without a backend')
        for service in ('backend', 'frontend'):
            consumers = docker_capture('ps', '--all', '--quiet', '--filter',
                'label=com.docker.compose.project=' + control.project, '--filter',
                'label=com.docker.compose.service=' + service).stdout.strip()
            if consumers:
                raise BuildControlError('Initial offline checks require absent application services')
        root = 'development/attempts/' + initial_attempt
        receipt_raw = control.read_bytes(root + '/receipt.json')
        compose_raw = control.read_bytes(root + '/compose.json')
        image = _initial_offline_image(json.loads(receipt_raw), json.loads(compose_raw),
                                       control.identity, initial_attempt)
        initial_binding = {'attempt': initial_attempt,
            'receipt_sha256': hashlib.sha256(receipt_raw).hexdigest(),
            'compose_sha256': hashlib.sha256(compose_raw).hexdigest()}
    else:
        if observed.get('State', {}).get('Running') is not False:
            raise BuildControlError('Offline checks require a stopped selected backend')
        validate_source_labels(observed, control.identity)
        image = observed.get('Image')
    if not isinstance(image, str) or re.fullmatch(r'sha256:[0-9a-f]{64}', image) is None:
        raise BuildControlError('Offline checks require the immutable retained backend image')
    images = json.loads(docker_capture('image', 'inspect', image).stdout)
    if len(images) != 1 or images[0].get('Id') != image:
        raise BuildControlError('Offline check image identity differs')
    probe = BuildControl(control.identity, image)
    # The volume was validated/prepared above. The probe changes only its
    # executable image, not the project, source identity, or control volume.
    if probe.volume != control.volume or probe.namespace != control.namespace:
        raise BuildControlError('Offline checks changed the control volume')
    implementations = list(BASE_IMPLEMENTATIONS)
    implementations += [name for name in OPTIONAL_IMPLEMENTATIONS
                        if (selected / 'scripts' / (name + '.py')).is_file()]
    code = r'''import hashlib,json,os,pathlib,subprocess,sys
root=pathlib.Path('/control/verification/offline-check-tmp')
root.mkdir(parents=True,exist_ok=True)
mounts=[line.split() for line in pathlib.Path('/proc/self/mountinfo').read_text().splitlines()]
source_ro=any(parts[4]=='/opt/fullmag/source' and 'ro' in parts[5].split(',') for parts in mounts)
control_rw=any(parts[4]=='/control' and 'rw' in parts[5].split(',') for parts in mounts)
if not source_ro or not control_rw:
    raise RuntimeError('Offline check source/control mount boundaries differ')
environment={key:value for key,value in os.environ.items() if not key.startswith('FULLMAG_')}
environment.update(TMPDIR=str(root),PYTHONDONTWRITEBYTECODE='1',HOME=str(root/'home'),USER='fullmag-checks',LOGNAME='fullmag-checks')
pathlib.Path(environment['HOME']).mkdir(exist_ok=True)
modules=json.loads(sys.argv[1])
paths=[pathlib.Path('/opt/fullmag/source/scripts')/(name+'.py') for name in modules]
paths += [pathlib.Path('/opt/fullmag/source/scripts')/(name+'.py') for name in json.loads(sys.argv[2])]
def hashes():
    return {str(path):hashlib.sha256(path.read_bytes()).hexdigest() for path in paths}
before=hashes()
result=subprocess.run([sys.executable,'-B','-m','unittest',*modules],cwd='/opt/fullmag/source/scripts',env=environment,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=150)
after=hashes()
print(json.dumps({'exit_code':result.returncode if before==after else 2,'source_inputs_stable':before==after,'source_files':before,'source_mount_readonly':source_ro,'control_mount_writable':control_rw,'tmpdir':str(root),'stdout':result.stdout.decode('utf8','replace'),'stderr':result.stderr.decode('utf8','replace')}))
'''
    command = ('/usr/local/bin/python3 -B -c ' + shlex.quote(code) + ' ' + shlex.quote(json.dumps(modules))
               + ' ' + shlex.quote(json.dumps(implementations)))
    helper_name = 'fullmag-checks-' + uuid.uuid4().hex
    from docker_qa_target import EXIT_WITNESS
    nonce = uuid.uuid4().hex
    prefix = shlex.join(['/bin/sh', '-c', EXIT_WITNESS, 'qa', nonce])
    arguments = probe.helper_args(prefix + ' ' + command, name=helper_name)
    # Windows Docker accepts the native drive path as a single argv value.
    # --volume avoids CSV interpolation of source paths containing commas.
    anchor = arguments.index('--entrypoint')
    arguments[anchor:anchor] = ['--volume', str(selected) + ':/opt/fullmag/source:ro']
    # Interpreted Python contracts need more headroom than a shell-only probe.
    arguments[arguments.index('--memory') + 1] = '256m'
    receipt = {'schema': 'fullmag.volume-dev-offline-interpreted-checks.v1',
               'container_id': observed['Id'] if observed is not None else None, 'image_id': image,
               'initial_attempt_binding': initial_binding,
               'compose_project': control.project, 'modules': modules,
               'helper_container': helper_name, 'state': 'starting',
               'runtime_qualification': 'NOT VERIFIED'}
    control.write('verification/offline-interpreted-checks.json', receipt)
    operation['receipt'].update(image_id=image, offline_helper=helper_name,
                                initial_attempt_binding=initial_binding)
    control.write(operation['root'] + '/receipt.json', operation['receipt'])
    operation['daemon_pending'] = True
    try:
        result = bounded_capture(arguments, data=b'', timeout=180, maximum=1024*1024)
        _confirm_checks_exit(operation, nonce, result)
    except ControlOutcomeUnknown as error:
        receipt.update(state='outcome-unknown-resources-retained', error=str(error))
        control.write('verification/offline-interpreted-checks.json', receipt)
        raise
    receipt['probe_exit_code'] = result.returncode
    if result.returncode:
        receipt.update(exit_code=result.returncode, stdout=result.stdout.decode('utf8','replace')[-4096:],
                       stderr=result.stderr.decode('utf8','replace')[-4096:])
    else:
        try:
            receipt.update(_validate_offline_result(json.loads(result.stdout), modules, implementations=implementations))
        except (ValueError, UnicodeError, BuildControlError) as error:
            receipt.update(exit_code=2, error=str(error),
                           helper_stdout=result.stdout.decode('utf8','replace')[-4096:],
                           helper_stderr=result.stderr.decode('utf8','replace')[-4096:])
    receipt['state'] = 'succeeded' if receipt['exit_code'] == 0 else 'failed-confirmed'
    control.write('verification/offline-interpreted-checks.json', receipt)
    mirror_console(json.dumps(receipt, ensure_ascii=True) + '\n')
    return receipt['exit_code']


FRONTEND_APP = '/state/development/workspace/apps/control-room'
IMPORT_FILES = (
    'src/modules/inspector/inspectors/mesh/meshShared.ts',
    'src/modules/inspector/inspectors/mesh/MeshPartSpec.tsx',
    'src/modules/inspector/inspectors/mesh/MeshRegionsSpec.tsx',
    'src/modules/inspector/inspectors/mesh/MeshRootSpec.tsx',
    'src/modules/inspector/inspectors/mesh/SharedDomainMeshSpec.tsx',
    'src/modules/inspector/inspectors/mesh/MeshBuildHistorySpec.tsx',
    'src/modules/inspector/panels/mesh-details/MeshQualityAndHistorySpecViews.tsx',
    'src/modules/inspector/panels/mesh-details/MeshDomainSpecs.dom.test.tsx',
    'src/kernel/persistence/ScriptProjectActivation.ts',
    'src/kernel/persistence/ScriptProjectActivation.test.ts',
    'src/kernel/persistence/ProjectDocumentController.ts',
    'src/kernel/persistence/ProjectDocumentController.test.ts',
    'src/modules/start/StartScreen.tsx',
    'src/modules/start/model/scriptProject.ts',
    'src/modules/start/model/desktopReturn.ts',
    'src/modules/start/model/useWorkspaceScripts.ts',
    'src/modules/start/model/useWorkspaceScripts.test.tsx',
    'src/modules/start/model/pythonImport.ts',
    'src/modules/start/model/pythonImport.test.ts',
    'src/modules/start/model/importFormats.ts',
    'src/modules/start/model/importFormats.test.ts',
    'src/modules/start/sections/ImportSection.tsx',
    'src/modules/start/sections/ImportSection.test.tsx',
    'src/modules/start/ui/CreateProjectAction.tsx',
    'src/modules/start/ui/CreateProjectAction.test.tsx',
    'src/kernel/layout/shellCommands.ts',
    'src/kernel/layout/shellCommands.test.ts',
    'src/modules/explorer/session-files/SessionFilesPanel.tsx',
    'src/modules/explorer/session-files/useSessionFilesResource.ts',
    'src/modules/script-editor/scriptAuthoringBridgeActions.ts',
    'src/modules/script-editor/scriptEditorHostActions.ts',
    'src/modules/script-editor/ScriptAuthoringSessionBridge.tsx',
    'src/modules/script-editor/ScriptAuthoringSessionBridge.test.tsx',
    'src/modules/script-editor/public.ts',
    'src/modules/explorer/session-files/SessionFilesPanel.test.tsx',
    'src/shared/domain/mesh/meshBuildHistory.test.ts',
    'next.config.ts',
    'next.config.test.ts',
)
IMPORT_TESTS = (
    'src/modules/start/model/useWorkspaceScripts.test.tsx',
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
)
FRONTEND_COMMANDS = (
    ('prepare', ('/bin/mkdir', '-p', '/state/development/cache/tsbuildinfo', '/state/development/tmp')),
    ('typecheck', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'typecheck')),
    ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                *IMPORT_TESTS, '--pool=threads', '--maxWorkers=1')),
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint', *IMPORT_FILES, '--max-warnings=0')),
)

BDMM_FILES = (
    'src/shared/domain/analysis/femBdmm.ts',
    'src/modules/inspector/panels/StudyStageDraftEditor.tsx',
    'src/modules/analysis-eigensolve/bdmmDispersion.ts',
    'src/modules/analysis-eigensolve/bdmmDispersion.test.ts',
    'src/modules/analysis-eigensolve/eigensolveModel.ts',
    'src/modules/analysis-eigensolve/components/EigenmodeSpectrumCard.tsx',
    'src/modules/inspector/inspectors/study/stages/EigenmodesStageSpec.tsx',
    'src/modules/inspector/inspectors/study/stages/spectralStageModels.ts',
    'src/modules/inspector/inspectors/study/stages/spectralStageShared.tsx',
    'src/modules/inspector/panels/StudyStageAuthoringModel.ts',
    'src/modules/inspector/panels/StudyStageAuthoringModel.test.ts',
    'src/shared/domain/analysis/frequencyDomainChartModels.ts',
    'src/shared/domain/analysis/frequencyDomainChartModels.test.ts',
    'src/modules/inspector/panels/frequency-domain/EigenModeInspectorPanel.tsx',
)
BDMM_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('lint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint', '--max-warnings=0', *BDMM_FILES)),
    ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                'src/modules/analysis-eigensolve/bdmmDispersion.test.ts',
                'src/modules/inspector/panels/StudyStageAuthoringModel.test.ts',
                'src/shared/domain/analysis/frequencyDomainChartModels.test.ts',
                '--pool=threads', '--maxWorkers=1')),
)


STL_FILES = (*IMPORT_FILES,
    'src/kernel/api/transportLimits.ts',
    'src/kernel/api/ControlRoomApi.ts', 'src/kernel/api/ControlRoomApi.test.ts',
    'src/kernel/api/apiPaths.ts', 'src/kernel/api/apiTypes.ts',
    'src/kernel/authoring/geometryLifecycleCommandContributions.ts',
    'src/kernel/authoring/importedStlImport.ts', 'src/kernel/authoring/importedStlImport.test.ts',
    'src/modules/viewport-3d/viewport3dResources.ts',
    'src/modules/viewport-3d/viewport3dImportedSurfaceModel.ts',
    'src/modules/viewport-3d/viewport3dImportedSurfaceModel.test.ts',
    'src/modules/viewport-3d/viewport3dPrimitiveModel.ts',
    'src/modules/viewport-3d/layers/PrimitiveObjectLayerModel.ts',
    'src/modules/viewport-3d/hooks/useViewport3DSceneModel.ts',
)
STL_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('api-hygiene', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:api-hygiene')),
    ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                '--pool=threads', '--maxWorkers=2')),
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'lint')),
)


ANTENNA_FILES = (
    'src/modules/inspector/panels/antenna/MicrostripGeometryEditorModel.ts',
    'src/modules/inspector/panels/antenna/MicrostripGeometryEditor.tsx',
    'src/modules/inspector/panels/antenna/MicrostripGeometryEditorModel.test.ts',
    'src/kernel/authoring/geometryLifecycleCommandContributions.test.ts',
)
ANTENNA_TESTS = (ANTENNA_FILES[2], ANTENNA_FILES[3])
ANTENNA_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                *ANTENNA_TESTS, '--pool=threads', '--maxWorkers=1')),
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint', *ANTENNA_FILES, '--max-warnings=0')),
)


WOODPILE_TESTS = (
    'src/kernel/commands/CommandFeedbackController.test.ts',
    'src/kernel/runtime/studyRuntimeCommandContributions.test.ts',
    'src/kernel/runtime/buildStudyCommands.test.ts',
    'src/modules/inspector/inspectors/study/stages/SweepLoopStageSpec.test.tsx',
    'src/shared/domain/mesh/qualityStatistics.test.ts',
    'src/modules/inspector/panels/StudyStageAuthoringModel.test.ts',
    'src/kernel/api/codecs/fieldVectorCodec.test.ts',
    'src/kernel/api/studyResultPlayback.test.ts',
    'src/modules/inspector/panels/stages/stageAnalyzeLinkModel.test.ts',
    'src/modules/viewport-3d/hooks/usePrimitiveDraftOverlay.test.tsx',
    'src/modules/viewport-3d/viewport3dResources.test.ts',
    'src/modules/viewport-3d/layers/viewport3dVolumeCutCap.test.ts',
    'src/modules/viewport-3d/viewport3dQualityMapping.test.ts',
    'src/modules/inspector/panels/mesh-details/MeshQualityGatesSection.model.test.ts',
    'src/shared/export-3d/export3dGltfBuilder.test.ts',
    'src/modules/viewport-3d/export/quadraticFemExport.test.ts',
    'src/modules/analysis-plots/components/spatialModeExport.test.ts',
    'src/kernel/resources/spinAuthoringResources.test.ts',
    'src/modules/inspector/panels/mesh-guide/femMeshReadinessGuide.test.ts',
    'src/kernel/api/codecs/topologyCodec.test.ts',
    'src/modules/viewport-3d/viewport3dTopologyIndexModel.test.ts',
    'src/modules/analysis-plots/components/SpatialModeViewerPane.test.ts',
    'src/modules/analysis-plots/components/SpatialModeViewerPane.phase.dom.test.tsx',
    'src/modules/viewport-3d/model/savedResultsPlaybackModel.test.ts',
    'src/modules/inspector/inspectorArchitectureGuard.test.ts',
    'src/shared/domain/analysis/spectroscopyFitting.test.ts',
    'src/modules/inspector/panels/StudyGlobalAuthoringModel.test.ts',
    'src/modules/inspector/panels/ObjectRegionsPanelModel.test.ts',
    'src/modules/inspector/inspectors/study/StudyExecutionModelAndSolver.test.ts',
    'src/modules/inspector/panels/study/Wave6ConnectedRoutes.dom.test.tsx',
    'src/modules/inspector/panels/stages/StudyAndStagesSpecs.dom.test.tsx',
    'src/modules/inspector/panels/region/RegionInspectorSpecs.dom.test.tsx',
    'src/modules/footer/runProgressModel.test.ts',
    'src/kernel/layout/stageRecoveryPresentation.test.ts',
    'src/kernel/layout/StageRecoveryDialog.test.tsx',
    'src/kernel/resources/stageRecoveryResources.test.tsx',
    'src/modules/inspector/InspectorDirtySelectionGuard.dom.test.tsx',
    'src/kernel/api/codecs/cadEntitiesCodec.test.ts',
    'src/kernel/resources/geometryLifecycleResources.test.ts',
    'src/kernel/authoring/geometryLifecycleCommandContributions.test.ts',
    'src/shared/domain/mesh/cadSelection.test.ts',
    'src/modules/viewport-3d/layers/cadMeshPicking.test.ts',
    'src/shared/domain/mesh/meshQualityRefinement.test.ts',
    'src/modules/overlay/MeshBuildDialog.test.tsx',
    'src/modules/overlay/mesh-build/MeshBuildConfirmDialog.test.tsx',
    'src/modules/inspector/panels/MeshQualityStatisticsView.test.tsx',
    'src/modules/inspector/panels/airbox/FdmAirboxAndSlicesSpecs.dom.test.tsx',
    'src/modules/inspector/panels/mesh-details/useMeshDetailsModel.test.ts',
    'src/kernel/api/ControlRoomApi.test.ts',
    'src/shared/domain/mesh/localRules.test.ts',
    'src/shared/domain/mesh/localMeasurements.test.ts',
    'src/shared/domain/geometry/woodpile.test.ts',
    'src/modules/inspector/panels/ObjectMeshPolicyPanelModel.test.ts',
    'src/modules/inspector/panels/mesh-details/MeshDomainSpecs.dom.test.tsx',
    'src/modules/inspector/panels/mesh-details/automaticMeshPreparationSettings.test.ts',
    'src/modules/inspector/inspectors/objects/geometry/etapBGeometryInspector.test.ts',
    'src/modules/inspector/inspectors/objects/geometry/geometryErgonomicsRedesign.test.tsx',
    'src/modules/inspector/panels/geometry/ObjectGeometrySpec.test.tsx',
    'src/kernel/authoring/geometryBooleanCommands.test.ts',
    'src/kernel/authoring/geometryLifecycleCommandContributions.test.ts',
    'src/modules/explorer/builders/geometryTreeExplorerNodes.test.ts',
    'src/modules/ribbon/ribbonStructure.test.ts',
    'src/modules/viewport-3d/viewport3dInvalidation.test.ts',
    'src/modules/viewport-3d/Viewport3DCanvas.test.ts',
    'src/modules/viewport-3d/layers/woodpilePreview.test.ts',
    'src/modules/viewport-3d/layers/localMeshPicking.test.ts',
    'src/modules/viewport-3d/layers/localMeshSection.test.ts',
    'src/modules/viewport-3d/layers/MeshSections.dom.test.tsx',
    'src/modules/viewport-3d/layers/ruleAtPoint.test.ts',
    'src/modules/viewport-3d/model/localMagnetizationAngle.test.ts',
)
WOODPILE_FILES = (
    'src/kernel/runtime/studyRuntimeCommandContributions.ts',
    'src/kernel/runtime/buildStudyCommands.ts',
    'src/kernel/runtime/runtimeCommandStatus.ts',
    'src/modules/inspector/inspectors/study/stages/SweepLoopStageSpec.tsx',
    'src/modules/inspector/inspectors/study/stages/SweepCasePreviewTable.tsx',
    'src/modules/inspector/inspectors/study/stages/SweepLoopStageEditors.tsx',
    'src/modules/inspector/inspectors/mesh/SharedDomainMeshSpec.tsx',
    'src/modules/inspector/panels/mesh-details/MeshQualityAndHistorySpecViews.tsx',
    'src/shared/domain/mesh/meshBuildHistory.ts',
    'src/modules/inspector/panels/StudyStageAuthoringModel.ts',
    'src/modules/inspector/inspectors/study/stages/spectralStageModels.ts',
    'src/modules/inspector/inspectors/study/stages/FrequencyResponseStageSpec.tsx',
    'src/kernel/analysis/savedStudyStageResultField.ts',
    'src/kernel/api/codecs/fieldVectorCodec.ts',
    'src/kernel/api/studyResultPlayback.ts',
    'src/kernel/resources/studyResultPlaybackResources.ts',
    'src/modules/analysis-plots/components/SpatialModeViewerPane.tsx',
    'src/shared/domain/analysis/trajectoryPostprocessingApi.ts',
    'src/modules/viewport-3d/viewport3dResources.ts',
    'src/modules/viewport-3d/layers/TrimCutawayLayer.tsx',
    'src/modules/viewport-3d/layers/viewport3dVolumeCutCap.ts',
    'src/shared/export-3d/export3dTypes.ts',
    'src/shared/export-3d/export3dVtkSerializer.ts',
    'src/shared/export-3d/export3dGltfBuilder.ts',
    'src/modules/viewport-3d/viewport3dQualityMapping.ts',
    'src/modules/inspector/panels/mesh-details/MeshQualityGatesSection.model.ts',
    'src/modules/viewport-3d/export/quadraticFemExport.ts',
    'src/modules/analysis-plots/components/spatialModeExport.ts',
    'src/modules/viewport-3d/viewport3dQuadraticSelection.ts',
    'src/kernel/resources/spinAuthoringResources.ts',
    'src/modules/inspector/panels/mesh-guide/femMeshReadinessGuide.ts',
    'src/kernel/api/codecs/topologyCodec.ts',
    'src/kernel/api/codecs/types.ts',
    'src/modules/viewport-3d/viewport3dTopologyIndexModel.ts',
    'src/modules/analysis-plots/components/spatialModeViewerModel.ts',
    'src/kernel/resources/savedFieldViewportResources.ts',
    'src/modules/viewport-3d/layers/TopologyMeshLayer.tsx',
    'src/modules/viewport-3d/public.ts',
    'src/modules/viewport-3d/layers/FallbackTopologyMeshLayer.tsx',
    'src/modules/viewport-3d/layers/BoundsLayers.tsx',
    'src/kernel/api/savedGeometryIdentity.ts',
    'src/kernel/api/codecs/quadraticGeometry.ts',
    'src/modules/viewport-3d/viewport3dQuadraticDisplay.ts',
    'src/modules/viewport-3d/model/savedResultsPlaybackModel.ts',
    'src/modules/viewport-3d/SavedResultsPlaybackViewport.tsx',
    'src/modules/viewport-3d/export/extractViewport3DExportSource.ts',
    'src/modules/viewport-3d/export/extractSavedPlaybackExportSource.ts',
    'src/kernel/api/codecs/topologyCodec.testFixtures.ts',
    'src/modules/inspector/panels/StudyGlobalAuthoringModel.ts',
    'src/modules/inspector/panels/study/useConnectedStudyAuthoring.ts',
    'src/modules/inspector/panels/ObjectRegionsPanelModel.ts',
    'src/modules/inspector/inspectors/study/StudyExecutionModelAndSolver.tsx',
    'src/modules/inspector/inspectors/study/StudyExecutionSpec.tsx',
    'src/modules/inspector/inspectors/study/studyShared.ts',
    'src/modules/inspector/inspectors/objects/regions/RegionMeshSpec.tsx',
    'src/modules/footer/runProgressModel.ts',
    'src/kernel/layout/stageRecoveryPresentation.ts',
    'src/kernel/layout/WorkspaceShellClient.tsx',
    'src/kernel/resources/useResource.ts',
    'src/kernel/resources/stageRecoveryResources.ts',
    'src/modules/inspector/InspectorModule.tsx',
    'src/kernel/api/apiPaths.ts',
    'src/kernel/api/binaryDecodePayload.ts',
    'src/kernel/api/codecs/cadEntitiesCodec.ts',
    'src/shared/domain/mesh/cadSelection.ts',
    'src/modules/inspector/panels/mesh-details/CadRuleEditor.tsx',
    'src/modules/viewport-3d/layers/cadMeshPicking.ts',
    'src/modules/viewport-3d/layers/CadMeshLayer.tsx',
    'src/modules/viewport-3d/Viewport3DCanvas.tsx',
    'src/modules/viewport-3d/layers/Viewport3DScene.tsx',
    'src/kernel/api/ControlRoomApi.ts',
    'src/kernel/api/apiTypes.ts',
    'src/kernel/authoring/geometryLifecycleCommandContributions.ts',
    'src/kernel/authoring/geometryLifecycleCommands.ts',
    'src/kernel/authoring/uniqueObjectName.ts',
    'src/kernel/events/eventTypes.ts',
    'src/kernel/resources/geometryLifecycleResources.ts',
    'src/kernel/selection/selectionTypes.ts',
    'src/modules/explorer/builders/modelRootNodes.ts',
    'src/modules/inspector/inspectors/mesh/MeshBuildHistorySpec.tsx',
    'src/modules/inspector/inspectors/mesh/MeshQualitySpec.tsx',
    'src/modules/inspector/inspectors/mesh/MeshSizeFieldSpec.tsx',
    'src/modules/inspector/inspectors/objects/geometry/GeometryShapeSections.tsx',
    'src/modules/inspector/inspectors/objects/geometry/geometryDraftMetrics.ts',
    'src/modules/inspector/inspectors/objects/geometry/geometryMutations.ts',
    'src/modules/inspector/inspectors/objects/geometry/geometrySerialization.ts',
    'src/modules/inspector/inspectors/objects/geometry/geometryShared.ts',
    'src/modules/inspector/inspectors/universe/AirboxMeshQualityGatesSpec.tsx',
    'src/modules/inspector/inspectors/universe/AirboxMeshStatisticsSpec.tsx',
    'src/modules/inspector/panels/mesh-details/useMeshDetailsModel.ts',
    'src/modules/inspector/panels/object/ObjectOverviewSpec.tsx',
    'src/modules/overlay/MeshBuildDialog.tsx',
    'src/modules/overlay/MeshBuildDialog.model.ts',
    'src/shared/domain/mesh/meshPolicyDiff.ts',
    'src/modules/overlay/mesh-build/MeshBuildConfirmDialog.tsx',
    'src/modules/overlay/MeshBuildDialogRuntimeStatus.ts',
    'src/modules/ribbon/ribbonContributions.tsx',
    'src/modules/viewport-3d/Viewport3DModule.tsx',
    'src/modules/viewport-3d/layers/PrimitiveObjectLayerModel.ts',
    'src/modules/viewport-3d/layers/previewGeometryBuilder.ts',
    'src/modules/viewport-3d/viewport3dPrimitiveModel.ts',
    'src/modules/viewport-3d/viewport3dRenderModel.ts',
    'src/shared/domain/geometry/sceneGeometryBounds.ts',
    'src/shared/domain/mesh/qualityStatistics.ts',
    'src/modules/inspector/panels/mesh-details/MaterialPairPicker.tsx',
    'src/shared/domain/mesh/meshQualityRefinement.ts',
    'src/kernel/resources/meshPolicyResourceCache.ts',
    'src/modules/inspector/panels/mesh-details/SpecInspectorHost.tsx',
    'src/modules/inspector/panels/mesh-details/ImportedStlSummary.tsx',
    'src/modules/viewport-3d/layers/LocalGradientSuggestion.tsx',
    'src/shared/domain/mesh/materialPairRules.ts',
    'src/shared/domain/mesh/woodpileSeries.ts',
    'src/shared/domain/mesh/localRules.ts',
    'src/shared/domain/mesh/localMeasurements.ts',
    'src/shared/domain/geometry/woodpile.ts',
    'src/modules/inspector/inspectors/objects/geometry/WoodpileFields.tsx',
    'src/modules/inspector/panels/mesh-details/LocalRuleEditor.tsx',
    'src/modules/inspector/panels/mesh-details/LocalRuleInputs.tsx',
    'src/modules/inspector/panels/mesh-details/WoodpileShellEditor.tsx',
    'src/shared/domain/mesh/woodpileShell.ts',
    'src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx',
    'src/modules/inspector/panels/ObjectMeshPolicyPanelModel.ts',
    'src/modules/viewport-3d/layers/LocalMeshLayer.tsx',
    'src/modules/viewport-3d/layers/woodpilePreview.ts',
    'src/modules/viewport-3d/layers/localMeshPicking.ts',
    'src/modules/viewport-3d/layers/PrimitiveObjectLayer.tsx',
    'src/modules/viewport-3d/layers/MeshPartLayer.tsx',
    'src/modules/viewport-3d/layers/localMeshSection.ts',
    'src/modules/viewport-3d/layers/quadraticMeshSection.ts',
    'src/modules/viewport-3d/layers/MeshSections.tsx',
    'src/modules/viewport-3d/layers/ruleAtPoint.ts',
    'src/shared/domain/mesh/localRulePreview.ts',
    'src/modules/inspector/inspectors/mesh/LocalMeasurementView.tsx',
    'src/modules/viewport-3d/layers/localMeshSectionWorker.ts',
    'src/modules/viewport-3d/model/localMagnetizationAngle.ts',
    *WOODPILE_TESTS,
)
WOODPILE_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                *WOODPILE_TESTS, '--pool=threads', '--maxWorkers=1')),
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint', *WOODPILE_FILES, '--max-warnings=0')),
    # The source mirror has no Git metadata. Pass the pinned file list directly.
    ('react-doctor', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'react-doctor', *WOODPILE_FILES,
                      '--verbose', '--no-cache', '--no-score', '--no-supply-chain', '--no-dead-code',
                      '--no-parallel', '--yes', '--output-dir', '/state/development/tmp/woodpile-doctor')),
)


FIELD_MAP_TESTS = (
    'src/kernel/visualization/planarSectionModel.test.ts',
    'src/kernel/visualization/VisualizationRegistrySyncController.test.ts',
    'src/modules/inspector/visualization/PlanarVisualizationSection.test.tsx',
    'src/modules/field-map/components/PlanarSectionStrip.test.tsx',
    'src/modules/field-map/components/PlanarColorLegend.test.tsx',
    'src/modules/field-map/model/planarFieldComposition.test.ts',
    'src/modules/field-map/model/planarCompositionBuffers.test.ts',
    'src/modules/field-map/components/PlanarCompositionBuffers.test.tsx',
    'src/modules/field-map/renderer/PlanarOverlaySurface.test.tsx',
    'src/modules/field-map/renderer/PlanarSurface.test.tsx',
    'src/modules/field-map/fieldMapCaptureRegistry.test.ts',
    'src/modules/field-map/fieldMapPngCapture.test.ts',
    'src/modules/field-map/fieldMapCommands.test.ts',
    'src/modules/field-map/fieldMapExport.test.ts',
    'src/modules/inspector/visualization/planarTargetFieldProfile.test.ts',
    'src/modules/inspector/visualization/PlanarTargetFieldSection.test.tsx',
    'src/kernel/api/fieldQueryIdentity.test.ts',
    'src/kernel/resources/planarFieldResources.test.ts',
    'src/kernel/visualization/planarPresentationProjection.test.ts',
    'src/modules/field-map/components/FieldMapToolbar.test.tsx',
    'src/modules/field-map/model/fieldMapDataPlan.test.ts',
    'src/modules/field-map/FieldMapModule.test.tsx',
    'src/modules/inspector/visualization/VisualizationViewContext.test.ts',
)
FIELD_MAP_FILES = (
    'src/kernel/visualization/planarSectionModel.ts',
    'src/kernel/visualization/VisualizationRegistrySyncController.ts',
    'src/modules/field-map/components/PlanarSectionStrip.tsx',
    'src/modules/field-map/components/PlanarColorLegend.tsx',
    'src/modules/field-map/model/planarFieldComposition.ts',
    'src/modules/field-map/model/planarCompositionFrame.ts',
    'src/modules/field-map/model/planarCompositionBuffers.ts',
    'src/modules/field-map/components/PlanarCompositionSurface.tsx',
    'src/modules/field-map/components/PlanarCompositionBuffers.tsx',
    'src/modules/field-map/renderer/PlanarOverlaySurface.tsx',
    'src/modules/field-map/renderer/PlanarSurface.tsx',
    'src/modules/field-map/renderer/usePlanarSurfaceRenderer.ts',
    'src/modules/field-map/fieldMapCaptureRegistry.ts',
    'src/modules/field-map/fieldMapPngCapture.ts',
    'src/modules/field-map/fieldMapCommands.ts',
    'src/modules/field-map/fieldMapExport.ts',
    'src/modules/field-map/model/fieldMapEvidence.ts',
    'src/modules/inspector/visualization/PlanarVisualizationSection.tsx',
    'src/modules/inspector/visualization/DefaultPlanarSourceSection.tsx',
    'src/modules/inspector/visualization/PlanarTargetFieldSection.tsx',
    'src/modules/inspector/visualization/planarTargetFieldProfile.ts',
    'src/kernel/api/apiTypes.ts',
    'src/kernel/api/fieldQueryIdentity.ts',
    'src/kernel/resources/planarFieldResources.ts',
    'src/kernel/visualization/planarCapabilities.ts',
    'src/kernel/visualization/planarPresentationProjection.ts',
    'src/modules/field-map/components/FieldMapToolbar.tsx',
    'src/modules/field-map/model/fieldMapDataPlan.ts',
    'src/modules/field-map/FieldMapModule.tsx',
    'src/modules/inspector/visualization/VisualizationViewContext.ts',
    *FIELD_MAP_TESTS,
)
FIELD_MAP_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                *FIELD_MAP_TESTS, '--pool=threads', '--maxWorkers=1')),
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint',
                *FIELD_MAP_FILES, '--max-warnings=0')),
)
FIELD_MAP_SOURCE_SCOPE = 'frontend-field-map-source'
FRONTEND_STDOUT_BYTES = 1024 * 1024
FRONTEND_LOG_RESERVE = FRONTEND_STDOUT_BYTES + 8 * 1024 * 1024 + 65536


AIRBOX_TESTS = (
    'src/modules/viewport-3d/layers/BoundsLayers.test.tsx',
    'src/kernel/api/ControlRoomApi.test.ts',
    'src/kernel/visualization/visualizationDisplayResolution.test.ts',
    'src/modules/inspector/panels/ObjectVisualizationPanel.accessibility.test.tsx',
    'src/modules/inspector/inspectors/universe/AirboxExtentControl.dom.test.tsx',
    'src/modules/inspector/panels/airbox/FdmAirboxAndSlicesSpecs.dom.test.tsx',
    'src/modules/inspector/panels/airbox/airboxMeshInspectorModel.test.ts',
    'src/modules/inspector/panels/airbox/airboxMeshPolicyDraft.test.ts',
    'src/modules/inspector/panels/mesh-details/MeshDomainSpecs.dom.test.tsx',
    'src/modules/inspector/panels/mesh-details/automaticMeshPreparationSettings.test.ts',
    'src/shared/domain/mesh/fdmMultilayerAirboxTarget.test.ts',
    'src/modules/viewport-3d/viewport3dMultilayerDomainAdapter.test.ts',
)
AIRBOX_FILES = (
    'src/kernel/visualization/visualizationDisplayResolution.ts',
    'src/modules/viewport-3d/layers/BoundsLayers.model.ts',
    'src/modules/inspector/panels/ObjectVisualizationPanel.tsx',
    'src/modules/inspector/panels/ObjectVisualizationTargetSection.tsx',
    'src/kernel/api/ControlRoomApi.ts',
    'src/kernel/api/apiPaths.ts',
    'src/kernel/api/apiTypes.ts',
    'src/kernel/resources/useAirboxEstimate.ts',
    'src/modules/inspector/inspectors/universe/AirboxExtentControl.tsx',
    'src/modules/inspector/inspectors/universe/AirboxMultilayerTargetSpec.tsx',
    'src/modules/inspector/inspectors/universe/UniverseAndAirboxSpec.tsx',
    'src/modules/inspector/inspectors/universe/airboxRootSections.tsx',
    'src/modules/inspector/inspectors/universe/AirboxMeshSizingSpecs.tsx',
    'src/modules/inspector/inspectors/universe/airboxMeshParamsDraft.ts',
    'src/modules/inspector/inspectors/universe/airboxMeshSizingSections.tsx',
    'src/modules/inspector/panels/mesh-details/AutomaticMeshPreparationControl.tsx',
    'src/modules/inspector/panels/mesh-details/AirboxSizingDialog.tsx',
    'src/modules/inspector/panels/mesh-details/automaticMeshPreparationSettings.ts',
    'src/modules/inspector/panels/mesh-details/useFreshAutomaticMeshSettings.ts',
    'src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx',
    'src/shared/domain/mesh/fdmMultilayerAirboxTarget.ts',
    'src/modules/viewport-3d/viewport3dDomainAdapter.ts',
    *AIRBOX_TESTS,
)
AIRBOX_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                *AIRBOX_TESTS, '--pool=threads', '--maxWorkers=1')),
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint',
                *AIRBOX_FILES, '--max-warnings=0')),
)


CAMERA_TESTS = (
    'src/modules/viewport-3d/orientation/cameraOrientation.test.ts',
    'src/modules/viewport-3d/orientation/orientationCameraGesture.test.ts',
    'src/modules/viewport-3d/layers/CameraControls.test.ts',
    'src/modules/viewport-3d/layers/viewport3DCameraGesture.test.ts',
    'src/modules/viewport-3d/layers/Viewport3DScene.test.ts',
)
CAMERA_FILES = (
    'src/modules/viewport-3d/orientation/cameraOrientation.ts',
    'src/modules/viewport-3d/orientation/orientationCameraGesture.ts',
    'src/modules/viewport-3d/orientation/OrientationHudLayer.tsx',
    'src/modules/viewport-3d/orientation/ViewCube3DBox.tsx',
    'src/modules/viewport-3d/layers/CameraControls.tsx',
    'src/modules/viewport-3d/layers/viewport3DCameraGesture.ts',
    'src/modules/viewport-3d/layers/Viewport3DScene.tsx',
    *CAMERA_TESTS,
)
CAMERA_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                *CAMERA_TESTS, '--pool=threads', '--maxWorkers=1')),
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint',
                *CAMERA_FILES, '--max-warnings=0')),
)


VISUALIZATION_FILES = (
    'src/kernel/visualization/ObjectVisualizationController.ts',
    'src/kernel/visualization/ObjectVisualizationController.test.ts',
    'src/shared/domain/physics/objectMagneticModel.ts',
    'src/kernel/visualization/primitiveSurfaceColor.ts',
    'src/modules/field-map/FieldMapModule.tsx',
    'src/modules/inspector/panels/ObjectGeneralPanel.tsx',
    'src/modules/inspector/panels/region/ObjectRegionMagneticParametersPanel.tsx',
    'src/modules/viewport-3d/Viewport3DModule.tsx',
    'src/modules/viewport-3d/viewport3dPrimitiveModel.ts',
    'src/modules/viewport-3d/layers/PrimitiveObjectLayerModel.ts',
    'src/modules/inspector/panels/ObjectVisualizationPanel.tsx',
    'src/modules/inspector/panels/ObjectVisualizationPanelModel.ts',
    'src/modules/inspector/panels/ObjectVisualizationTargetSection.tsx',
    'src/modules/viewport-3d/hooks/useViewport3DSceneModel.ts',
    'src/modules/viewport-3d/hooks/useViewport3DSceneModel.test.ts',
)
# Type checking and source gates do not compile or execute native unit tests.
VISUALIZATION_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    *((f'eslint-{index:02}', ('/usr/bin/env', 'NODE_OPTIONS=--max-old-space-size=4096',
                '/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint',
                source, '--max-warnings=0')) for index, source in enumerate(VISUALIZATION_FILES, 1)),
    ('architecture', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:architecture-hygiene')),
    ('api-hygiene', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:api-hygiene')),
)


ANALYZE_FILES = (
    'src/shared/domain/analysis/threeMagnonChannels.ts',
    'src/modules/analysis-topological-modes/components/TopologicalModesWorkspace.tsx',
    'src/modules/analysis-topological-modes/topologicalModesInstanceModel.ts',
    'src/modules/analysis-topological-modes/topologicalModesInstanceModel.test.ts',
    'src/modules/inspector/inspectorArchitectureGuard.test.ts',
    'src/modules/analysis-report-export/reportExportInstanceModel.ts',
    'src/modules/analysis-report-export/reportExportInstanceModel.test.ts',
    'src/shared/domain/analysis/magneticTextureInstances.ts',
    'src/shared/domain/analysis/magneticTextureInstances.test.ts',
    'src/kernel/api/ControlRoomApi.ts',
    'src/kernel/api/apiTypes.ts',
    'src/kernel/resources/textureResources.test.ts',
    'src/modules/analysis-fft/fftSpectrum.test.tsx',
    'src/modules/analysis-fft/fftSpectrumWorkspace.tsx',
    'src/modules/analysis-plots/components/AnalyzeStudioHost.explorer.test.tsx',
    'src/modules/analysis-plots/components/AnalyzeStudioHost.tsx',
    'src/modules/analysis-plots/components/workspace/AnalyzeCatalogPanel.tsx',
    'src/modules/analysis-plots/components/workspace/AnalyzeCenterFallbackStage.test.tsx',
    'src/modules/analysis-plots/components/workspace/AnalyzeCenterFallbackStage.tsx',
    'src/modules/analysis-plots/components/workspace/AnalyzeTreePanel.tsx',
    'src/modules/analysis-plots/components/workspace/SignalSetupDialog.tsx',
    'src/modules/analysis-plots/components/workspace/SolverResultStageWorkspace.tsx',
    'src/modules/analysis-plots/components/workspace/catalogSpectrumInputs.test.ts',
    'src/modules/analysis-space-time-fft/components/SpaceTimeFftWorkspace.tsx',
    'src/modules/analysis-space-time-fft/components/SpaceTimeSpectrum.test.tsx',
    'src/modules/analysis-space-time-fft/computeSpaceTimeInstance.test.ts',
    'src/modules/analysis-space-time-fft/computeSpaceTimeInstance.ts',
    'src/modules/analysis-space-time-fft/spaceTimeFftModel.test.ts',
    'src/modules/analysis-space-time-fft/spaceTimeFftModel.ts',
    'src/modules/analysis-stft/components/StftWorkspace.tsx',
    'src/modules/analysis-stft/stftModel.test.ts',
    'src/modules/explorer/builders/resultsExplorerNodes.test.ts',
    'src/modules/explorer/builders/resultsExplorerNodes.ts',
    'src/modules/inspector/inspectors/results/analyze-studio/AnalyzeInstanceInspector.copy.test.tsx',
    'src/modules/inspector/inspectors/results/analyze-studio/AnalyzeInstanceInspectorSpec.tsx',
    'src/modules/inspector/inspectors/results/analyze-studio/AnalyzeStudioInspector.test.tsx',
    'src/modules/inspector/inspectors/results/analyze-studio/AnalyzeStudioInspector.tsx',
    'src/modules/inspector/inspectors/results/analyze-studio/analyzeStudioInspectorHelpers.ts',
    'src/shared/analysis/AnalysisTargetScopeSection.test.tsx',
    'src/shared/analysis/AnalysisTargetScopeSection.tsx',
    'src/shared/analysis/ModeSetupButton.tsx',
    'src/shared/analysis/ParentSpectrumWorkspace.test.tsx',
    'src/shared/analysis/SignalRecordingField.tsx',
    'src/shared/analysis/SignalSettingsFields.tsx',
    'src/shared/analysis/SpaceTimeSpectrum.tsx',
    'src/shared/analysis/fftFieldOutput.ts',
    'src/shared/analysis/spaceTimeSpectrumMap.ts',
    'src/shared/domain/analysis/fftSpectrumModel.ts',
    'src/shared/domain/analysis/signalRecording.test.ts',
    'src/shared/domain/analysis/signalRecording.ts',
    'src/shared/domain/analysis/signalSettings.ts',
    'src/shared/domain/analysis/stage2SignalPipeline.test.ts',
    'src/shared/domain/analysis/stage2SignalPipeline.ts',
)
ANALYZE_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                *(file for file in ANALYZE_FILES if '.test.' in file), '--pool=threads', '--maxWorkers=1')),
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint', *ANALYZE_FILES, '--max-warnings=0')),
    ('architecture', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:architecture-hygiene')),
    ('api-hygiene', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:api-hygiene')),
)

TELEMETRY_FILES = (
    'src/modules/footer/FooterTelemetry.tsx',
    'src/modules/footer/FooterTelemetry.test.ts',
    'src/modules/footer/FooterTelemetry.refresh.test.tsx',
    'src/modules/viewport-3d/viewport3dRefreshCountdown.ts',
    'src/modules/viewport-3d/viewport3dRefreshCountdown.test.ts',
)
# Source checks remain available when compiling unit tests is disabled.
TELEMETRY_SOURCE_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint',
                *TELEMETRY_FILES, '--max-warnings=0')),
    ('architecture', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:architecture-hygiene')),
    ('api-hygiene', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:api-hygiene')),
)
TELEMETRY_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('vitest-focused', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                       *TELEMETRY_FILES[1:], '--pool=threads', '--maxWorkers=1')),
    ('lint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'lint')),
    ('vitest-full', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                    '--pool=threads', '--maxWorkers=2')),
    ('architecture', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:architecture-hygiene')),
    ('api-hygiene', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:api-hygiene')),
)



PERFORMANCE_FILES = (
    'src/modules/footer/AutomaticPerformancePanel.tsx',
    'src/modules/footer/automaticPerformanceModel.ts',
    'src/modules/footer/automaticPerformanceModel.test.ts',
    'src/modules/footer/FooterDiagnostics.tsx',
    'src/kernel/api/ControlRoomApi.ts',
    'src/kernel/api/apiPaths.ts',
    'src/kernel/api/apiTypes.ts',
    'src/kernel/resources/studyRuntimeResources.ts',
    'src/shared/domain/analysis/chartSeries.ts',
    'src/shared/domain/analysis/chartCursorPoint.ts',
    'src/shared/analysis-charts/interactiveChartModel.ts',
    'src/kernel/resources/studyRuntimeResources.test.ts',
    'src/kernel/resources/ResourceRuntimeStore.ts',
    'src/kernel/resources/ResourceRuntimeStore.test.ts',
)
# Production source typecheck excludes unit/spec targets; no Vitest build.
PERFORMANCE_SOURCE_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint',
                *PERFORMANCE_FILES, '--max-warnings=0')),
    ('architecture', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:architecture-hygiene')),
    ('api-hygiene', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:api-hygiene')),
)

PERFORMANCE_TEST_FILES = (
    *PERFORMANCE_FILES,
    'src/modules/footer/FooterTelemetry.tsx',
    'src/modules/footer/FooterTelemetry.test.ts',
    'src/modules/footer/FooterTelemetry.performance.test.ts',
    'src/modules/footer/footerPerformanceProgress.ts',
    'src/modules/footer/FooterTelemetry.refresh.test.tsx',
    'src/kernel/realtime/RealtimeInvalidationBridge.ts',
    'src/kernel/realtime/RealtimeInvalidationBridge.test.ts',
)
PERFORMANCE_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                'src/modules/footer/automaticPerformanceModel.test.ts',
                'src/modules/footer/FooterTelemetry.test.ts',
                'src/modules/footer/FooterTelemetry.performance.test.ts',
                'src/modules/footer/FooterTelemetry.refresh.test.tsx',
                'src/kernel/resources/studyRuntimeResources.test.ts',
                'src/kernel/resources/ResourceRuntimeStore.test.ts',
                'src/kernel/realtime/RealtimeInvalidationBridge.test.ts',
                '--pool=threads', '--maxWorkers=1')),
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint',
                *PERFORMANCE_TEST_FILES, '--max-warnings=0')),
    *PERFORMANCE_SOURCE_COMMANDS[-2:],
)


def _field_map_source_services(control, selected, identity, codegen):
    """Admit the exact existing DEV services for source-only field-map checks."""
    if (identity.get('project_name') != control.project
            or identity.get('source_root') != str(selected)):
        raise codegen.CodegenError('Frontend source checks require the exact selected Compose group and checkout')

    expected_labels = {
        'com.docker.compose.project': control.project,
        'org.fullmag.compose.project': control.project,
        'org.fullmag.source.project-id': identity.get('project_id'),
        'org.fullmag.source.worktree-id': identity.get('worktree_id'),
        'org.fullmag.source.checkout-kind': identity.get('checkout_kind'),
    }
    if any(not isinstance(value, str) or not value for value in expected_labels.values()):
        raise codegen.CodegenError('Selected Compose source identity labels are incomplete')

    def require_running_healthy(service, state):
        health = state.get('Health')
        if (state.get('Running') is not True or state.get('Status') != 'running'
                or type(state.get('Pid')) is not int
                or state['Pid'] <= 0 or state.get('Paused') is not False
                or state.get('Restarting') is not False or state.get('Dead') is not False
                or state.get('OOMKilled') is not False or not isinstance(health, dict)
                or health.get('Status') != 'healthy'):
            raise codegen.CodegenError(f'{service} source-check service must be running and healthy')

    services = {}
    for service in ('backend', 'frontend'):
        listed = docker_capture('ps', '--all', '--quiet', '--no-trunc', '--filter',
            'label=com.docker.compose.project=' + control.project, '--filter',
            'label=com.docker.compose.service=' + service).stdout.decode('utf-8', 'strict').split()
        if len(listed) != 1 or re.fullmatch(r'[0-9a-f]{64}', listed[0]) is None:
            raise codegen.CodegenError(
                f'Frontend source checks require exactly one identified {service} container in the selected group')
        identifier = listed[0]
        document = codegen._inspect(identifier)
        if document.get('Id') != identifier:
            raise codegen.CodegenError(f'{service} inspected container identity differs')
        state = document.get('State')
        if not isinstance(state, dict):
            raise codegen.CodegenError(f'{service} has no inspected runtime state')

        running = state.get('Running')
        if service == 'frontend' or running is True:
            require_running_healthy(service, state)
            _verified_id, document = codegen._running_service(
                control.project, service, identity, selected)
            if document.get('Id') != identifier:
                raise codegen.CodegenError(f'{service} inspected container identity changed during selection')
            state = document.get('State')
            if not isinstance(state, dict):
                raise codegen.CodegenError(f'{service} has no inspected runtime state')
            require_running_healthy(service, state)
        elif service == 'backend' and running is False:
            if (state.get('Status') != 'exited' or type(state.get('Pid')) is not int
                    or state['Pid'] != 0 or type(state.get('ExitCode')) is not int
                    or state['ExitCode'] != 0 or state.get('Paused') is not False
                    or state.get('Restarting') is not False or state.get('Dead') is not False
                    or state.get('OOMKilled') is not False):
                raise codegen.CodegenError(
                    'Stopped backend source checks require exited state, PID 0, and exit code 0')
            labels = codegen._labels(document)
            if any(labels.get(key) != value for key, value in expected_labels.items()):
                raise codegen.CodegenError('Stopped backend labels do not match the selected checkout')
            validate_source_labels(document, identity)
            codegen._validate_mounts(document, service)
            source_root = codegen._environment(document).get('FULLMAG_SOURCE_HOST_ROOT')
            source_mount = codegen._mount_for(document, '/opt/fullmag/source')
            if (not source_root
                    or codegen._path_identity(source_root) != codegen._path_identity(str(selected))
                    or not codegen._source_mount_matches_selected(source_mount.get('Source'), selected)):
                raise codegen.CodegenError('Stopped backend source binding differs from the selected checkout')
        else:
            raise codegen.CodegenError(f'{service} source-check service has an invalid running state')

        labels = codegen._labels(document)
        if any(labels.get(key) != value for key, value in expected_labels.items()):
            raise codegen.CodegenError(f'{service} labels do not match the selected checkout')
        services[service] = (identifier, document)
    return services


def _field_map_source_state(document):
    state = document['State']
    health = state.get('Health')
    return {
        'status': state.get('Status'),
        'running': state.get('Running'),
        'pid': state.get('Pid'),
        'exit_code': state.get('ExitCode'),
        'started_at': state.get('StartedAt'),
        'finished_at': state.get('FinishedAt'),
        'oom_killed': state.get('OOMKilled'),
        'paused': state.get('Paused'),
        'restarting': state.get('Restarting'),
        'dead': state.get('Dead'),
        'health_status': health.get('Status') if isinstance(health, dict) else None,
    }


def _field_map_source_mount_identity(document):
    mounts = document.get('Mounts')
    host_config = document.get('HostConfig')
    host_mounts = host_config.get('Mounts') if isinstance(host_config, dict) else None
    if not isinstance(mounts, list) or (host_mounts is not None and not isinstance(host_mounts, list)):
        raise BuildControlError('Source checks require complete inspected service mount identities')
    value = {'mounts': mounts, 'host_config_mounts': host_mounts or []}
    raw = json.dumps(value, sort_keys=True, separators=(',', ':'), ensure_ascii=True).encode('utf-8')
    return {'sha256': hashlib.sha256(raw).hexdigest(), **value}


def _field_map_source_bindings(values, codegen):
    result = {}
    for service, (_identifier, document) in values.items():
        source_env_name = 'FULLMAG_SOURCE_HOST_ROOT' if service == 'backend' else 'FULLMAG_SOURCE_ROOT'
        targets = ['/opt/fullmag/source', '/opt/fullmag/source-git'] if service == 'backend' else ['/opt/fullmag/source']
        bindings = {'environment_root': codegen._environment(document).get(source_env_name)}
        for target in targets:
            mount = codegen._mount_for(document, target)
            bindings[target] = {key: mount.get(key) for key in
                                ('Type', 'Name', 'Source', 'Destination', 'Driver', 'Mode', 'RW', 'Propagation')}
        result[service] = bindings
    return result


MATERIAL_TESTS = (
    'src/shared/domain/material/materialLibrary.test.ts',
    'src/kernel/api/ControlRoomApi.materialLibrary.test.ts',
    'src/kernel/resources/materialLibraryResources.test.tsx',
    'src/kernel/layout/MaterialLibraryDialog.test.tsx',
    'src/kernel/layout/AppMenuBar.test.ts',
    'src/modules/inspector/panels/ObjectMaterialPanelModel.test.ts',
    'src/modules/inspector/panels/ObjectMaterialPanel.dom.test.tsx',
    'src/modules/inspector/panels/ObjectMaterialPanel.catalog.dom.test.tsx',
)
MATERIAL_FILES = (
    'src/shared/domain/material/materialLibrary.ts',
    'src/kernel/api/ControlRoomApi.ts',
    'src/kernel/api/apiTypes.ts',
    'src/kernel/api/apiPaths.ts',
    'src/kernel/resources/materialLibraryResources.ts',
    'src/kernel/layout/MaterialLibraryDialog.tsx',
    'src/kernel/layout/appMenuModel.tsx',
    'src/modules/inspector/panels/ObjectMaterialPanel.tsx',
    'src/modules/inspector/panels/ObjectMaterialPanelModel.ts',
    *MATERIAL_TESTS,
)
MATERIAL_COMMANDS = (
    FRONTEND_COMMANDS[0],
    ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                *MATERIAL_TESTS, '--pool=threads', '--maxWorkers=1')),
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint', *MATERIAL_FILES, '--max-warnings=0')),
)


MATERIAL_FULL_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('lint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'lint')),
    ('vitest-full', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                     '--pool=threads', '--maxWorkers=2')),
    ('architecture', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:architecture-hygiene')),
    ('api-hygiene', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:api-hygiene')),
)


FMR_TESTS = (
    'src/kernel/api/openapiV2GeneratedContract.test.ts',
    'src/kernel/layout/compute-engine/ComputeEngineDialog.test.tsx',
    'src/kernel/layout/compute-engine/ComputeEngineStatusChip.test.tsx',
    'src/kernel/layout/compute-engine/FmrMapView.test.tsx',
    'src/modules/inspector/inspectors/study/stages/sweepLoopFmrSnippet.test.ts',
    'src/kernel/api/codecs/fmrMapCodec.test.ts',
    'src/shared/domain/study/sweepLoopPipelinePatch.test.ts',
    'src/kernel/layout/compute-engine/ComputeEngineDialog.sweepPool.test.tsx',
    'src/kernel/layout/compute-engine/computeEngineModel.test.ts',
    'src/kernel/api/ControlRoomApi.microLab.test.ts',
)
FMR_FILES = (
    'src/kernel/layout/compute-engine/ComputeEngineStatusChip.tsx',
    'src/kernel/layout/AppMenuBar.tsx',
    'src/kernel/layout/compute-engine/computeEngineDialogRequest.ts',
    'src/modules/inspector/inspectors/study/stages/SweepLoopStageSpec.tsx',
    'src/modules/inspector/inspectors/study/stages/sweepLoopStageDraft.ts',
    'src/kernel/api/ControlRoomApi.ts',
    'src/kernel/api/apiPaths.ts',
    'src/kernel/api/apiTypes.ts',
    'src/kernel/api/binaryDecodePayload.ts',
    'src/kernel/api/codecs/fmrMapCodec.ts',
    'src/kernel/layout/compute-engine/ComputeEngineDialog.tsx',
    'src/kernel/layout/compute-engine/FmrMapView.tsx',
    'src/kernel/layout/compute-engine/StudySweepPoolSection.tsx',
    'src/kernel/layout/compute-engine/computeEngineModel.ts',
    'src/kernel/resources/useRemoteEngine.ts',
    'src/kernel/resources/useStudySweepFmrMapResource.ts',
    'src/kernel/runtime/studyRuntimeCommandContributions.ts',
    'src/modules/inspector/inspectors/study/StudyStagesSpec.tsx',
    'src/modules/inspector/inspectors/study/stages/FrequencyResponseStageSpec.tsx',
    'src/modules/inspector/inspectors/study/stages/spectralStageModels.ts',
    'src/modules/inspector/inspectors/study/stages/spectralStageShared.tsx',
    'src/shared/domain/study/sweepLoopPipelinePatch.ts',
    *FMR_TESTS,
)
FMR_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                *FMR_TESTS, '--pool=threads', '--maxWorkers=1')),
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint',
                *FMR_FILES, '--max-warnings=0')),
    ('api-hygiene', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:api-hygiene')),
)

MICROLAB_PROFILE_TESTS = (
    'src/kernel/layout/compute-engine/computeEngineModel.test.ts',
    'src/kernel/runtime/computeEngineRun.test.ts',
    'src/kernel/layout/compute-engine/ComputeEngineDialog.test.tsx',
    'src/kernel/layout/compute-engine/allocationRules.test.ts',
    'src/kernel/resources/microLabQueue.test.ts',
    'src/modules/start/sections/MicroLabCpuMpi.test.tsx',
    'src/kernel/api/ControlRoomApi.microLab.test.ts',
    'src/kernel/remote/microLabModule.test.ts',
    'src/kernel/resources/useMicroLabSession.test.tsx',
    'src/modules/start/sections/MicroLabAccountSettings.test.tsx',
    'src/modules/start/sections/MicroLabSection.test.tsx',
)
MICROLAB_PROFILE_FILES = (
    'src/kernel/layout/compute-engine/computeEngineModel.ts',
    'src/kernel/runtime/computeEngineRun.ts',
    'src/kernel/resources/cpuMpiTopology.ts',
    'src/kernel/layout/compute-engine/ComputeAllocation.tsx',
    'src/kernel/layout/compute-engine/ComputeEngineDialog.tsx',
    'src/kernel/layout/compute-engine/allocationRules.ts',
    'src/kernel/layout/compute-engine/matchIdleRunner.ts',
    'src/kernel/layout/compute-engine/useEngineProjects.ts',
    'src/kernel/resources/microLabCpuMpiSolve.ts',
    'src/modules/start/sections/MicroLabCpuMpiSolve.tsx',
    'src/kernel/resources/microLabQueue.ts',
    'src/modules/start/sections/MicroLabCpuMpi.tsx',
    'src/kernel/api/ControlRoomApi.ts',
    'src/kernel/api/apiTypes.ts',
    'src/kernel/remote/microLabModule.ts',
    'src/kernel/resources/useMicroLabSession.ts',
    'src/modules/start/sections/MicroLabAccountSettings.tsx',
    'src/modules/start/sections/MicroLabAuthCard.tsx',
    'src/modules/start/sections/MicroLabSection.tsx',
    *MICROLAB_PROFILE_TESTS,
)
MICROLAB_PROFILE_COMMANDS = (
    *FRONTEND_COMMANDS[:2],
    ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                *MICROLAB_PROFILE_TESTS, '--pool=threads', '--maxWorkers=1')),
    ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint',
                *MICROLAB_PROFILE_FILES, '--max-warnings=0')),
)


def _frontend_terminal_path(terminal, root):
    if terminal.get("admission_refused") is True:
        if (terminal.get("scope") in FRONTEND_HISTORY_SCOPES or terminal.get("commands") != []
                or terminal.get("state") not in ("failed", "outcome-unknown")):
            raise ControlOutcomeUnknown("Invalid frontend admission failure")
        # A legacy grant may still point to the mutable scope receipt.
        return "verification/frontend-admission-failure.json"
    return root + "/receipt.json"


def _frontend_fence(control, marker, *, terminal=None):
    """Reserve a bounded history before any exec, without acquiring the backend lock."""
    scope = marker["scope"]
    token = marker["attempt"]
    if not re.fullmatch("frontend-[a-z-]+", scope) or not re.fullmatch("[0-9a-f]{32}", token):
        raise BuildControlError("Invalid frontend check identity")
    spec = FRONTEND_HISTORY_WRITERS.get(scope)
    relative = spec.subpath.format(attempt=token) if spec else f"verification/{scope}-checks"
    if marker["receipt_path"] != relative + "/receipt.json":
        raise BuildControlError("Invalid frontend receipt binding")
    payload = canonical(marker) + b"\n"
    active = "/control/" + FRONTEND_ACTIVE
    common = f'''
umask 027
active={active}
test ! -L /control/verification
mkdir -p /control/verification
exec 8</control/verification
flock -n 8
test ! -L "$active"
'''
    if terminal is None:
        # Count all six existing histories together, including generations
        # without receipts. Refuse admission instead of deleting evidence.
        script = common + f'''
test ! -L /control/cache-retirement
test ! -L /control/cache-retirement/closing.json
test ! -e /control/cache-retirement/closing.json
test ! -e "$active" || {{ echo "Unconfirmed frontend verification" >&2; exit 1; }}
test ! -L /control/verification/{scope}-checks
'''
        if spec:
            histories = " ".join("/control/verification/" + item + "-checks" for item in FRONTEND_HISTORY_SCOPES)
            script += f'''
count=0
used=0
for base in {histories}; do
  test ! -L "$base" && test ! -L "$base/attempts" || exit 1
  if test -e "$base/attempts"; then
    test -d "$base/attempts"
    entries=$(find "$base/attempts" -mindepth 1 -maxdepth 1 -printf x | wc -c)
    size=$(du -sx --block-size=1 -- "$base/attempts" | cut -f1)
    count=$((count + entries))
    used=$((used + size))
  fi
done
if test "$count" -ge {MAX_VERIFICATION_ATTEMPTS} || test "$used" -gt {MAX_LOG_BYTES * MAX_VERIFICATION_ATTEMPTS - spec.max_growth_bytes}; then
  echo "Frontend verification capacity reached; prior records retained" >&2
  exit 1
fi
mkdir -p /control/verification/{scope}-checks/attempts
mkdir /control/{relative}
'''
        script += '''
set -o noclobber
cat > "$active"
sync "$active" /control/verification
'''
    else:
        if (terminal.get("attempt") != token or terminal.get("scope") != scope
                or terminal.get("state") not in ("failed", "succeeded")):
            raise ControlOutcomeUnknown("No confirmed frontend result for this lease")
        proof = hashlib.sha256(canonical(terminal) + b"\n").hexdigest()
        receipt_path = _frontend_terminal_path(terminal, relative)
        script = common + f'''
receipt=/control/{receipt_path}
for path in "$active" "$receipt"; do
  test "$(readlink -f -- "$path")" = "$path"
  test -f "$path"
  test "$(stat -c %h "$path")" = 1
done
test "$(sha256sum "$active" | cut -d' ' -f1)" = {hashlib.sha256(payload).hexdigest()}
test "$(sha256sum "$receipt" | cut -d' ' -f1)" = {proof}
unlink "$active"
sync /control/verification
'''
    result = bounded_capture(control.helper_args(script), data=payload if terminal is None else b"", timeout=90)
    if result.returncode:
        reason = result.stderr.decode("utf-8", "replace")[-1024:]
        raise BuildControlError("Cannot confirm frontend verification fence: " + reason)


FRONTEND_DISK_REF = "verification/frontend-disk-terminal.json"


def _frontend_accounting(control, binding):
    """The successor has acquired the fence. Reconcile only the last confirmed receipt."""
    if binding is None or binding.engine != "podman":
        return None
    import podman_admission as admission
    import docker_disk_budget as disk

    accounting = domain, terminals = admission.coordinator(binding)
    rows, _ = disk.pending_for(domain, control.project, binding.store_sha256)
    for row in rows:
        grant = disk.parse_record(domain, row)
        if grant.attempt.phase != "frontend-checks":
            continue
        reference = control.read(FRONTEND_DISK_REF, optional=True)
        if not isinstance(reference, dict):
            raise BuildControlError('Missing frontend disk reference')
        marker = reference.get("marker", reference)
        if not isinstance(marker, dict) or marker.get('attempt') != grant.attempt.attempt_id:
            raise BuildControlError('Unconfirmed frontend disk reservation')
        scope = marker.get('scope')
        if not isinstance(scope, str) or not re.fullmatch("frontend-[a-z-]+", scope):
            raise BuildControlError('Invalid frontend disk reference')
        path = f'verification/{scope}-checks'
        if scope in FRONTEND_HISTORY_SCOPES:
            path += '/attempts/' + grant.attempt.attempt_id
        if marker.get('receipt_path') != path + '/receipt.json' or marker.get('control_volume') != control.volume:
            raise BuildControlError('Frontend disk receipt path changed')
        if "marker" in reference:
            receipt = reference.get("terminal")
            if (not isinstance(receipt, dict)
                    or reference.get("sha256") != hashlib.sha256(canonical(receipt) + b"\n").hexdigest()):
                raise BuildControlError('Changed frontend disk terminal')
        else:
            receipt = control.read(marker['receipt_path'])
        helper = hashlib.sha256(canonical(marker)).hexdigest()
        if (receipt.get('state') not in ('failed', 'succeeded') or receipt.get('disk_helper_id') != helper
                or receipt.get('disk_dispatch_confirmed') is not True or receipt.get('disk_reservation') != row
                or receipt.get('attempt') != grant.attempt.attempt_id or receipt.get('phase') != 'frontend-checks'
                or receipt.get('scope') != scope or receipt.get('compose_project') != control.project):
            raise BuildControlError('Frontend disk receipt differs')
        operation = dict(disk_grant=grant, disk_terminals=terminals, helper_container_id=helper,
                         daemon_pending=False, receipt={key: receipt[key] for key in
                         ('phase', 'attempt', 'compose_project', 'disk_helper_id', 'disk_reservation')})
        _settle_frontend(binding, operation, receipt)
    return accounting


def _settle_frontend(binding, operation, receipt):
    import podman_admission as admission
    operation['receipt'].update(state='succeeded' if receipt['state'] == 'succeeded' else 'failed-confirmed',
                                disk_dispatch_confirmed=receipt['disk_dispatch_confirmed'],
                                frontend_proof_sha256=hashlib.sha256(canonical(receipt) + b"\n").hexdigest())
    admission.finish(binding, operation, operation['receipt'])


def frontend_import_checks(control, selected, identity, *, scope='frontend-import'):
    import hashlib
    import time
    import docker_dev_codegen as codegen
    module = selected / 'apps/control-room/src/modules/analysis-magnetic-textures'
    texture_files = tuple(sorted(str(f.relative_to(selected / 'apps/control-room'))
                                 for f in module.rglob('*') if f.suffix in ('.tsx', '.ts', '.json')))
    texture_files += ('src/kernel/resources/textureResources.ts', 'src/kernel/resources/textureResources.test.ts',
                      'src/kernel/resources/ResourceInvalidationController.ts',
                      'src/kernel/resources/ResourceInvalidationController.test.ts',
                      'src/kernel/realtime/RealtimeInvalidationBridge.ts', 'src/kernel/realtime/RealtimeInvalidationBridge.test.ts',
                      'src/kernel/api/ControlRoomApi.ts', 'src/kernel/api/apiTypes.ts',
                      'src/shared/domain/analysis/textureOverlay.ts', 'src/kernel/resources/useSessionStatus.ts',
                      'src/shared/domain/analysis/textureSpatialGeometry.ts',
                      'src/shared/domain/analysis/textureSpatialGeometry.test.ts',
                      'src/kernel/resources/textureInteraction.ts', 'src/kernel/resources/textureInteraction.test.ts',
                      'src/modules/field-map/components/PlanarTextureOverlay.tsx',
                      'src/modules/viewport-3d/layers/TextureTracksLayer.tsx',
                      'src/modules/viewport-3d/layers/TextureTracksLayer.test.ts',
                      'src/modules/start/sections/AnalyzeSection.usePreview.ts',
                      'src/modules/start/sections/AnalyzeSection.usePreview.test.tsx')
    texture_files += ('src/design/styles/texturePlotTokens.ts',
                      'src/modules/analysis-plots/components/SpatialModeViewerPane.tsx')
    texture_overlay_tests = (
        'src/kernel/performance/computePerformanceAuditScript.test.ts',
        'src/modules/field-map/FieldMapModule.test.tsx',
        'src/kernel/analysis/analyzeModuleRegistry.architecture.test.ts',
        'src/modules/analysis-plots/components/SpatialModeViewerPane.phase.dom.test.tsx',
        'src/modules/analysis-plots/components/SpatialModeViewerPane.test.ts',
        'src/modules/field-map/renderer/PlanarOverlaySurface.test.tsx',
        'src/modules/viewport-3d/layers/MtjViewportOverlays.test.ts',
    )
    texture_history_tests = tuple('src/kernel/authoring/' + name + '.test.ts' for name in (
        'sceneDocumentPayload', 'AuthoringHistoryController', 'ScriptSyncGuardsAndHistory',
        'authoringHistoryMutation'))
    texture_files += ('src/kernel/authoring/sceneDocumentPayload.ts',
                      'src/kernel/authoring/AuthoringHistoryController.ts', *texture_history_tests)
    texture_tests = ('scripts/lib/texture-detached-dom-proof.mjs',
                     'scripts/lib/texture-detached-dom-proof.node-test.mjs',
                     'scripts/lib/texture-overlay-presentation.mjs',
                     'scripts/lib/texture-overlay-presentation.node-test.mjs',
                     'scripts/prepare-magnetic-texture-review.mjs',
                     'scripts/prepare-magnetic-texture-review.test.mjs',
                     'scripts/audit-compute-performance.mjs')
    texture_commands = (*FRONTEND_COMMANDS[:2],
        ('architecture', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:architecture-hygiene')),
        ('api-hygiene', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'run', 'check:api-hygiene')),
        ('texture-dom-proof', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec',
                               'node', '--test', texture_tests[1], texture_tests[3], texture_tests[5])),
        ('session-scope-vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                                  'src/kernel/api/ControlRoomApi.test.ts', '-t', 'texture workspace request scope|session scope|session-scope',
                                  '--pool=threads', '--maxWorkers=1')),
        ('vitest', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'vitest', 'run',
                    'src/modules/analysis-magnetic-textures', 'src/kernel/resources/textureResources.test.ts',
                    'src/kernel/resources/ResourceInvalidationController.test.ts',
                    'src/kernel/realtime/RealtimeInvalidationBridge.test.ts',
                    'src/shared/domain/analysis/textureOverlay', 'src/kernel/resources/useSessionStatus',
                    'src/shared/domain/analysis/textureSpatialGeometry.test.ts',
                    'src/kernel/resources/textureInteraction.test.ts',
                    'src/modules/viewport-3d/layers/TextureTracksLayer.test.ts',
                    'src/modules/start/sections/AnalyzeSection.usePreview.test.tsx',
                    *texture_history_tests, *texture_overlay_tests, '--pool=threads', '--maxWorkers=1')),
        ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint',
                    *(name for name in texture_files if not name.endswith('.json')), '--max-warnings=0')))
    if scope not in ('frontend-woodpile', 'frontend-materials', 'frontend-materials-full', 'frontend-microlab-profile', 'frontend-fmr', 'frontend-stl', 'frontend-bdmm', 'frontend-import', 'frontend-magnetic-textures', 'frontend-antenna', 'frontend-field-map', FIELD_MAP_SOURCE_SCOPE, 'frontend-airbox', 'frontend-camera', 'frontend-visualization', 'frontend-telemetry', 'frontend-telemetry-focused', 'frontend-telemetry-source', 'frontend-analyze', 'frontend-performance-source', 'frontend-performance'):
        raise BuildControlError('Unknown frontend verification scope')
    source_files, commands = {
        'frontend-woodpile': (WOODPILE_FILES, WOODPILE_COMMANDS),
        'frontend-bdmm': (BDMM_FILES, BDMM_COMMANDS),
        'frontend-materials': (MATERIAL_FILES, MATERIAL_COMMANDS),
        'frontend-materials-full': (MATERIAL_FILES, MATERIAL_FULL_COMMANDS),
        'frontend-microlab-profile': (MICROLAB_PROFILE_FILES, MICROLAB_PROFILE_COMMANDS),
        'frontend-fmr': (FMR_FILES, FMR_COMMANDS),
        'frontend-stl': (STL_FILES, STL_COMMANDS),
        'frontend-import': (IMPORT_FILES, FRONTEND_COMMANDS),
        'frontend-magnetic-textures': ((*texture_files, *texture_tests, *texture_overlay_tests), texture_commands),
        'frontend-antenna': (ANTENNA_FILES, ANTENNA_COMMANDS),
        'frontend-field-map': (FIELD_MAP_FILES, FIELD_MAP_COMMANDS),
        FIELD_MAP_SOURCE_SCOPE: (FIELD_MAP_FILES, FIELD_MAP_COMMANDS),
        'frontend-airbox': (AIRBOX_FILES, AIRBOX_COMMANDS),
        'frontend-camera': (CAMERA_FILES, CAMERA_COMMANDS),
        'frontend-visualization': (VISUALIZATION_FILES, VISUALIZATION_COMMANDS),
        'frontend-telemetry': (TELEMETRY_FILES, TELEMETRY_COMMANDS),
        'frontend-analyze': (ANALYZE_FILES, ANALYZE_COMMANDS),
        'frontend-telemetry-source': (TELEMETRY_FILES, TELEMETRY_SOURCE_COMMANDS),
        'frontend-performance-source': (PERFORMANCE_FILES, PERFORMANCE_SOURCE_COMMANDS),
        'frontend-performance': (PERFORMANCE_TEST_FILES, PERFORMANCE_COMMANDS),
        'frontend-telemetry-focused': (TELEMETRY_FILES, (*TELEMETRY_COMMANDS[:3],
            ('eslint', ('/usr/local/bin/pnpm', '--dir', FRONTEND_APP, 'exec', 'eslint',
                        *TELEMETRY_FILES, '--max-warnings=0')))),
    }[scope]
    source_only_field_map = scope == FIELD_MAP_SOURCE_SCOPE
    receipt = {'schema': f'fullmag.volume-dev-{scope}-checks.v1', 'scope': scope,
               'compose_project': control.project, 'state': 'running', 'commands': [],
               'source_head': storage.git(selected, 'rev-parse', 'HEAD'),
               'driver_sha256': hashlib.sha256(Path(__file__).read_bytes()).hexdigest()}
    if source_only_field_map or scope in ('frontend-materials', 'frontend-woodpile', 'frontend-magnetic-textures'):
        receipt.update(runtime_qualification='NOT VERIFIED',
                       qualification='source-only; no API or runtime commands or proof')
    token = uuid.uuid4().hex
    receipt['attempt'] = token
    receipt['log_bytes'] = 0
    receipt['log_byte_limit'] = MAX_LOG_BYTES
    root = f'verification/{scope}-checks'
    if scope in FRONTEND_HISTORY_SCOPES:
        # Keep every failed/passed attempt and its logs; retries must not
        # overwrite the evidence they are intended to explain.
        root += '/attempts/' + token
        receipt['receipt_path'] = root + '/receipt.json'
    marker = {'schema': 'fullmag.frontend-verification-lease.v1',
              'scope': scope, 'attempt': token, 'compose_project': control.project,
              'control_volume': control.volume, 'receipt_path': root + '/receipt.json'}
    _frontend_fence(control, marker)
    if scope in FRONTEND_HISTORY_SCOPES:
        control.write(receipt['receipt_path'], receipt)
        control.write(f'verification/{scope}-checks/current.json', {
            'schema': 'fullmag.frontend-check-attempt-ref.v1',
            'receipt_path': receipt['receipt_path'],
        })
    def services():
        if source_only_field_map:
            return _field_map_source_services(control, selected, identity, codegen)
        result = {}
        for name in ('backend', 'frontend'):
            _identifier, document = codegen._running_service(control.project, name, identity, selected)
            # Telemetry source checks need the healthy frontend; the pinned backend
            # may still be compiling in its persistent service. This proves no runtime.
            health = document.get('State', {}).get('Health', {}).get('Status')
            compiling = name == 'backend' and scope in ('frontend-woodpile', 'frontend-magnetic-textures', 'frontend-fmr') and health == 'starting'
            requires_health = name == 'frontend' or scope not in (
                'frontend-telemetry', 'frontend-telemetry-focused', 'frontend-materials')
            if requires_health and not compiling and health != 'healthy':
                raise codegen.CodegenError('Frontend checks require healthy existing services')
            result[name] = (document['Id'], document)
        return result
    def service_pins(values):
        result = {}
        for name, (identifier, document) in values.items():
            pin = {**codegen._service_identity(identifier, document),
                   'started_at': document['State']['StartedAt']}
            if source_only_field_map:
                pin.update(state=_field_map_source_state(document),
                           labels=dict(codegen._labels(document)),
                           mount_identity=_field_map_source_mount_identity(document))
            result[name] = pin
        return result
    def input_hashes():
        files = (*source_files, 'scripts/typecheck-control-room.mjs', 'tsconfig.typecheck.json',
                 'tsconfig.json', 'next.config.ts', 'next.config.test.ts', 'vitest.config.ts', 'eslint.config.mjs', 'package.json',
                 'src/kernel/api/generated/openapi-v2.json', 'src/kernel/api/generated/openapi-v2-types.ts',
                 'src/kernel/api/generated/openapi-v2-client.ts', 'src/kernel/api/generated/openapi-v2-paths.ts')
        return {name: hashlib.sha256((selected / 'apps/control-room' / name).read_bytes()).hexdigest() for name in files}
    import podman_admission as admission
    from docker_engine_inventory import current_engine
    binding = current_engine()
    operation = dict(receipt=dict(phase="frontend-checks", attempt=token, compose_project=control.project),
                     helper_container_id=hashlib.sha256(canonical(marker)).hexdigest(), daemon_pending=False)
    accounting_ready = False
    try:
        accounting = _frontend_accounting(control, binding)
        accounting_ready = True
        if accounting is not None:
            # The prior owner is settled. Pin this attempt before admission, even
            # if the client disappears before it can inspect the first service.
            control.write(FRONTEND_DISK_REF, marker)
        admission.begin(binding, operation, accounting=accounting)
        if 'disk_grant' in operation:
            receipt.update(operation['receipt'], disk_dispatch_confirmed=False)
            control.write(marker['receipt_path'], receipt)
        before = services()
        pins = receipt['services_before'] = service_pins(before)
        volumes = codegen._inspect_technical_volumes(control.project, before['backend'][1], before['frontend'][1])
        receipt['technical_volumes'] = volumes
        if source_only_field_map:
            receipt['technical_volumes_before'] = volumes
            source_bindings_before = _field_map_source_bindings(before, codegen)
            receipt['source_bindings_before'] = source_bindings_before
            backend_state = _field_map_source_state(before['backend'][1])
            receipt['backend_state_before'] = {
                'status': backend_state['status'], 'running': backend_state['running'],
                'pid': backend_state['pid'], 'exit_code': backend_state['exit_code'],
                'qualification': 'running-healthy' if backend_state['running'] else 'stopped-clean-maintenance',
            }
        inputs = receipt['selected_frontend_input_hashes'] = input_hashes()
        import docker_development_inputs as frontend_inputs
        port = int(codegen._environment(before['frontend'][1])['FULLMAG_FRONTEND_HOST_PORT'])
        metadata = frontend_inputs.describe(selected, port)
        receipt['frontend_source_view_before'] = frontend_inputs.frontend_view(
            before['frontend'][0], selected, port, inputs=metadata)
        for name, arguments in commands:
            if receipt['log_bytes'] + FRONTEND_LOG_RESERVE > receipt['log_byte_limit']:
                raise BuildControlError('Frontend verification log budget reached; previous streams retained')
            if 'disk_grant' in operation:
                admission.recheck(operation)
                receipt.update(operation['receipt'])
                control.write(root + '/receipt.json', receipt)
            item = {'name': name, 'arguments': list(arguments), 'state': 'running'}
            receipt['commands'].append(item)
            started = time.monotonic()
            # Reuse codegen's existing fixed frontend executor. All mutable paths stay in its named volume.
            command = ('/usr/bin/flock', '-n', '/state/development/cache/.fullmag-frontend-import-checks.lock',
                '/usr/bin/env', 'FULLMAG_FRONTEND_ROOT=/state/development/cache', 'FULLMAG_NEXT_DIST_DIR=.next',
                'TMPDIR=/state/development/tmp', 'TMP=/state/development/tmp', 'TEMP=/state/development/tmp',
                'CI=1', 'FULLMAG_TEST_SOURCE_ROOT=/opt/fullmag/source', *arguments)
            try:
                timeout = 1800 if scope == 'frontend-materials-full' and name in {'lint', 'vitest-full'} else 600
                operation['daemon_pending'] = True
                stdout, stderr = codegen._run_frontend(before['frontend'][0], command, timeout=timeout,
                                                       stdout_limit=FRONTEND_STDOUT_BYTES, confirm_exit=True)
                operation['daemon_pending'] = False
                for stream, raw in (('stdout', stdout), ('stderr', stderr)):
                    relative = root + '/' + name + '.' + stream + '.log'
                    control.write_bytes(relative, raw)
                    receipt['log_bytes'] += len(raw)
                    item[stream] = {'path': relative, 'bytes': len(raw), 'sha256': hashlib.sha256(raw).hexdigest()}
                item.update(state='succeeded', exit_code=0)
            except codegen.CodegenError as error:
                # A timed-out Docker exec may still own the per-command flock; never continue or retry it.
                unknown = bool(error.reconciliation_required)
                operation['daemon_pending'] = unknown
                item['reconciliation_required'] = unknown
                raw = str(error).encode('utf-8')
                control.write_bytes(root + '/' + name + '.error.log', raw[:65536])
                receipt['log_bytes'] += len(raw[:65536])
                item['error_sha256'] = hashlib.sha256(raw).hexdigest()
                for stream, output in (('stdout', error.stdout), ('stderr', error.stderr)):
                    relative = root + '/' + name + '.' + stream + '.log'
                    control.write_bytes(relative, output)
                    receipt['log_bytes'] += len(output)
                    item[stream] = {'path': relative, 'bytes': len(output), 'sha256': hashlib.sha256(output).hexdigest()}
                item.update(state='outcome-unknown' if unknown else 'failed', exit_code=error.exit_code,
                            error=str(error)[:4096], error_log_truncated=len(raw)>65536,
                            reconciliation_required=unknown)
                if unknown or name == 'prepare':
                    break
            except Exception:
                item['reconciliation_required'] = True
                raise
            finally:
                item['duration_ms'] = round((time.monotonic()-started)*1000)
        after = services()
        after_pins = service_pins(after)
        after_volumes = codegen._inspect_technical_volumes(
            control.project, after['backend'][1], after['frontend'][1])
        if source_only_field_map:
            receipt['services_after'] = after_pins
            receipt['technical_volumes_after'] = after_volumes
            source_bindings_after = _field_map_source_bindings(after, codegen)
            receipt['source_bindings_after'] = source_bindings_after
            after_state = _field_map_source_state(after['backend'][1])
            receipt['backend_state_after'] = {
                'status': after_state['status'], 'running': after_state['running'],
                'pid': after_state['pid'], 'exit_code': after_state['exit_code'],
                'qualification': 'running-healthy' if after_state['running'] else 'stopped-clean-maintenance',
            }
        if (after_pins != pins or after_volumes != volumes or input_hashes() != inputs
                or (source_only_field_map and source_bindings_after != source_bindings_before)):
            raise codegen.CodegenError('Services, technical volumes or selected frontend inputs changed during checks')
        if frontend_inputs.describe(selected, port)['files'] != metadata['files']:
            raise codegen.CodegenError('Selected frontend metadata changed during checks')
        receipt['frontend_source_view_after'] = frontend_inputs.frontend_view(
            after['frontend'][0], selected, port, inputs=metadata)
        if not source_only_field_map:
            receipt['services_after'] = after_pins
        unknown = any(item.get('reconciliation_required') for item in receipt['commands'])
        receipt.update(state='outcome-unknown' if unknown else 'succeeded' if all(
            item['state']=='succeeded' for item in receipt['commands']) and len(receipt['commands'])==len(commands)
            else 'failed', exit_code=2 if unknown else 0 if all(item['state']=='succeeded' for item in receipt['commands']) else 1)
    except Exception as error:
        unknown = bool(getattr(error, 'reconciliation_required', False)) or any(
            item.get('reconciliation_required') for item in receipt['commands'])
        receipt.update(state='outcome-unknown' if unknown else 'failed', exit_code=2 if unknown else 1,
                       error=str(error)[:4096], reconciliation_required=unknown)
    if 'disk_grant' in operation:
        receipt.update(operation['receipt'])
        receipt['disk_dispatch_confirmed'] = receipt['state'] != 'outcome-unknown' and not operation['daemon_pending']
    if not accounting_ready and scope not in FRONTEND_HISTORY_SCOPES:
        receipt['admission_refused'] = True
    control.write(_frontend_terminal_path(receipt, root), receipt)
    if receipt['state'] != 'outcome-unknown':
        if 'disk_grant' in operation:
            # A second failure during reconciliation can overwrite a scope's
            # current.json or receipt.json. Keep one bounded, independent copy
            # until a subsequent confirmed dispatch has superseded this grant.
            control.write(FRONTEND_DISK_REF, dict(marker=marker, terminal=receipt,
                          sha256=hashlib.sha256(canonical(receipt) + b"\n").hexdigest()))
        _frontend_fence(control, marker, terminal=receipt)
        if 'disk_grant' in operation:
            _settle_frontend(binding, operation, receipt)
    print(json.dumps(receipt, indent=2))
    return receipt['exit_code']


@managed_engine
def main():
    from docker_authoring_contract_checks import FEM_LAGRANGE_CPU_SCOPE, FMR_OPERATOR_SCOPE, WOODPILE_COMMANDS as woodpile_backend_checks

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--source-root', type=Path, required=True)
    parser.add_argument('--oracle-wheel', help='Explicit registered mpmath wheel in the group verification volume (all scope only)')
    parser.add_argument('--offline', action='store_true', help='Run interpreted checks in a private group helper when backend is stopped')
    parser.add_argument('--initial-attempt', help='Pinned pre-service development attempt for offline checks')
    parser.add_argument('--modules', nargs='+', help='Explicit unittest modules (offline mode only)')
    parser.add_argument('--scope', choices=(*STORAGE_CHECKS, *woodpile_backend_checks, FEM_LAGRANGE_CPU_SCOPE, FMR_OPERATOR_SCOPE, 'frontend-woodpile', 'fdm-cuda-prescribed-mel', 'fdm-cuda-single-layer', 'fdm-cuda-relax-stop', 'static-field-probes', 'gpu-temperature-contracts', 'material-library-contracts', 'material-library-python-contracts', 'authoring-contracts', 'microlab-runner-contracts', 'fmr-sweep-contracts', 'fmr-native-contracts', 'analyze-model-contracts', 'bdmm-contracts', 'magnetoelastic-contracts', 'magnetoelastic-native-contracts', 'time-expression-contracts', 'stl-api-contracts', 'live-observation-contracts', 'magnetic-textures-contracts', 'storage-integrity', 'accepted-runtime-ownership-contracts', 'fem-live-control-contracts', 'fem-response-codec-contracts', 'fem-response-input-contracts', 'fem-response-preparation-contracts', 'fem-response-preparer-contracts', 'fem-response-descriptor-contracts', 'fem-response-worker-contracts', 'fem-preparation-contracts', 'stl-classification-contracts', 'stl-meshing-contracts', 'all', 'source-capture', 'activation-history', 'gsg-preparation', 'frontend-stl', 'frontend-bdmm', 'frontend-import', 'frontend-magnetic-textures', 'frontend-antenna', 'frontend-field-map', FIELD_MAP_SOURCE_SCOPE, 'frontend-airbox', 'frontend-camera', 'frontend-visualization', 'frontend-tools', 'field-only', 'network-failure', 'empty-authoring', 'frontend-materials', 'frontend-materials-full', 'frontend-microlab-profile', 'frontend-fmr', 'frontend-telemetry', 'frontend-telemetry-focused', 'frontend-telemetry-source', 'frontend-analyze', 'frontend-performance-source', 'frontend-performance'), default='all')
    args = parser.parse_args()
    if args.initial_attempt is not None and not args.offline:
        raise BuildControlError('--initial-attempt requires --offline')
    if args.oracle_wheel is not None and (args.offline or args.scope != 'all'):
        raise BuildControlError('Oracle wheel is supported only for live all checks')
    if args.offline:
        if args.scope != 'all':
            raise BuildControlError('Offline module checks cannot combine with a service-specific scope')
        require_host()
        if not args.modules or len(args.modules) > 32 or any(re.fullmatch(r'test_[A-Za-z0-9_]+', module) is None for module in args.modules):
            raise BuildControlError('Offline checks require 1-32 explicit test modules')
    elif args.modules:
        raise BuildControlError('--modules requires the explicit --offline mode')
    selected = args.source_root.resolve(strict=True)
    oracle_dependency = _oracle_wheel_binding(selected, args.oracle_wheel)
    layout = storage.resolve_layout(selected, 'docker-all-gpu')
    identity = compose_project_identity(layout)
    from docker_build_control import toolchain_configuration
    configured = toolchain_configuration(selected, identity)
    helper = configured["services"]["fem-gpu-toolchain"]["build"]["args"]["FULLMAG_CUDA_BASE_IMAGE"]
    control = BuildControl(identity, helper)
    if args.scope in ('frontend-woodpile', 'frontend-materials', 'frontend-materials-full', 'frontend-microlab-profile', 'frontend-fmr', 'frontend-stl', 'frontend-bdmm', 'frontend-import', 'frontend-magnetic-textures', 'frontend-antenna', 'frontend-field-map', FIELD_MAP_SOURCE_SCOPE, 'frontend-airbox', 'frontend-camera', 'frontend-visualization', 'frontend-telemetry', 'frontend-telemetry-focused', 'frontend-telemetry-source', 'frontend-analyze', 'frontend-performance-source', 'frontend-performance'):
        # This is the operational worktree registry lock held by close. The
        # independent backend operation lease remains available for compilation.
        from docker_build_control import _startup_gate, _worktree_writer
        # Readers share the generation with backend startup. Only close or a
        # registry update requires exclusive access to this file.
        with (_startup_gate(control) if _worktree_writer(control) else storage.build_lock(layout)):
            control.prepare()
            return frontend_import_checks(control, selected, identity, scope=args.scope)
    control.prepare()
    if args.scope in (*woodpile_backend_checks, FEM_LAGRANGE_CPU_SCOPE, FMR_OPERATOR_SCOPE, 'fdm-cuda-prescribed-mel', 'fdm-cuda-single-layer', 'fdm-cuda-relax-stop', 'static-field-probes', 'gpu-temperature-contracts', 'material-library-contracts', 'material-library-python-contracts', 'authoring-contracts', 'microlab-runner-contracts', 'fmr-sweep-contracts', 'fmr-native-contracts', 'analyze-model-contracts', 'bdmm-contracts', 'magnetoelastic-contracts', 'magnetoelastic-native-contracts', 'time-expression-contracts', 'stl-api-contracts', 'live-observation-contracts', 'magnetic-textures-contracts', 'storage-integrity', 'accepted-runtime-ownership-contracts', 'fem-live-control-contracts', 'fem-response-codec-contracts', 'fem-response-input-contracts', 'fem-response-preparation-contracts', 'fem-response-preparer-contracts', 'fem-response-descriptor-contracts', 'fem-response-worker-contracts', 'fem-preparation-contracts', 'stl-classification-contracts', 'stl-meshing-contracts'):
        from docker_authoring_contract_checks import run
        return run(control, selected, identity, scope=args.scope, layout=layout)
    return _run_interpreted(control, selected, identity, args, oracle_dependency)


def _run_interpreted(control, selected, identity, args, oracle_dependency):
    inputs = {'scope': args.scope, 'offline': args.offline, 'modules': args.modules,
              'initial_attempt': args.initial_attempt, 'runtime_qualification': 'NOT VERIFIED'}
    # Select and authenticate services only after obtaining the group and disk leases.
    with control.operation('verification', inputs) as operation:
        operation['receipt'].update(state='running', scope=args.scope)
        code = _interpreted_service(control, selected, identity, args, oracle_dependency, operation)
        operation['receipt'].update(state='succeeded' if code == 0 else 'failed-confirmed', exit_code=code)
        return code


def _interpreted_service(control, selected, identity, args, oracle_dependency, operation):
    if args.initial_attempt is not None:
        return _offline_checks(control, selected, None, args.modules, operation, initial_attempt=args.initial_attempt)
    ids = docker_capture('ps', *(['--all'] if args.offline else []), '--quiet', '--no-trunc', '--filter', 'label=com.docker.compose.project='+control.project,
                         '--filter', 'label=com.docker.compose.service=backend').stdout.decode().split()
    if len(ids) != 1:
        raise BuildControlError('Checks require exactly one selected backend')
    import docker_dev_codegen as codegen
    observed = codegen._inspect(ids[0])
    labels = observed.get('Config', {}).get('Labels', {})
    if labels.get('org.fullmag.source.worktree-id') != identity['worktree_id']:
        raise BuildControlError('Backend worktree ownership differs')
    operation['receipt'].update(backend_container_id=ids[0], image_id=observed['Image'])
    if args.offline:
        return _offline_checks(control, selected, observed, args.modules, operation)
    from docker_qa_target import EXIT_WITNESS, admit_backend_mounts
    if observed.get('State', {}).get('Running') is not True:
        raise BuildControlError('Live checks require a running backend')
    admit_backend_mounts(observed, control)
    modules = STORAGE_CHECKS.get('storage-lifecycle' if args.scope == 'all' else args.scope, ())
    if modules:
        operation['receipt']['storage_modules'] = list(modules)
    script = '''import json, os, pathlib, subprocess, sys
pathlib.Path('/build/verification-tmp').mkdir(exist_ok=True)
environment = {key:value for key,value in os.environ.items() if not key.startswith('FULLMAG_')}
environment.update(TMPDIR='/build/verification-tmp', PYTHONDONTWRITEBYTECODE='1', HOME='/build/verification-tmp/home', USER='fullmag-checks', LOGNAME='fullmag-checks')
pathlib.Path(environment['HOME']).mkdir(exist_ok=True)
oracle_binding = json.loads(sys.argv[2])
storage_modules = json.loads(sys.argv[3])
if oracle_binding is not None:
    from docker_volume_checks import _verify_oracle_wheel
    oracle_before = _verify_oracle_wheel(oracle_binding)
    environment['PYTHONPATH'] = oracle_binding['path'] + (os.pathsep + environment['PYTHONPATH'] if environment.get('PYTHONPATH') else '')
command=[sys.executable,'-B','-m','unittest','test_docker_dev_defaults','test_docker_dev_up','test_docker_dev_owned_control','test_docker_dev_codegen','test_docker_volume_activate','test_docker_volume_reconcile','test_docker_volume_network_failure_reconcile','test_docker_activation_preflight','test_antenna_rt0_surface_oracle','test_docker_volume_container_recovery','test_docker_volume_stop_unadmitted','test_docker_volume_dev_runtime_state','test_docker_runtime_control_volume','test_docker_container_runtime_recovery','test_runtime_service_recovery_busy_retry','test_docker_backend_volume_cache','test_bootstrap_docker_toolchain','test_docker_toolchain_host_inputs','test_docker_compose_identity','test_docker_host_ledger','test_docker_group_ledger','test_docker_volume_receipts','test_docker_volume_device_access','test_docker_volume_retained_device_lifecycle','test_docker_volume_native_init_successor','test_docker_dev_host','test_docker_volume_wsl','test_docker_wsl_bind','test_linux_native_host','test_linux_native_probe','test_docker_python_no_test_build','test_mfem_cuda_fast_compile','test_docker_frontend_dev','test_docker_dev_browser_qa','test_docker_development_inputs_linux','test_docker_backend_dev','test_docker_dev_fast_loop','test_docker_backend_live_source','test_docker_candidate_retirement','test_docker_startup_script','test_backend_volume_cache_maintenance','test_docker_cpu_access','test_docker_dev_storage','test_docker_dev_image_context','test_docker_dev_recreate','test_docker_volume_pre_admission_recreate','test_docker_volume_pre_admission_selector','test_docker_volume_pre_admission_integration','test_docker_volume_post_build_generation','test_docker_volume_post_build_integration','test_docker_volume_pending_continuation','test_docker_volume_pending_resume','test_docker_native_failed_recreate','test_docker_prestart_resume','test_docker_frontend_cache','test_docker_frontend_cache_named_volume','test_fullmag_docker_runtime','test_docker_orphan_recovery','test_recover_docker_orphan','test_just_orphan_recovery_shell','test_docker_volume_checks','test_docker_shared_build_storage','test_backend_shared_store','test_backend_shared_integration','test_backend_shared_recovery','test_backend_group_retirement','test_backend_compiler_cache','test_docker_cache_retirement','test_docker_worktree_finish','test_backend_auto_maintenance','test_docker_helper_source','test_backend_package_backup_retirement']
if sys.argv[1] == 'frontend-tools':
    command = [sys.executable, '-B', '-m', 'unittest', 'test_docker_dev_codegen', 'test_docker_volume_checks', 'test_docker_volume_frontend_recovery', 'test_docker_volume_dev_runtime_state', 'test_docker_volume_receipts', 'test_docker_dev_browser_qa']
if sys.argv[1] in ('all', 'activation-history'):
    history_modules = ['test_docker_activation_history_policy', 'test_docker_activation_history_reader',
        'test_docker_activation_history_storage', 'test_docker_activation_history_inventory', 'test_docker_activation_history_cli',
        'test_docker_activation_history_admission', 'test_docker_activation_history_output', 'test_docker_activation_history_references']
    if sys.argv[1] == 'activation-history':
        command = [sys.executable, '-B', '-m', 'unittest', *history_modules,
            'test_docker_volume_activate', 'test_docker_volume_activation_reconcile',
            'test_docker_volume_receipts', 'test_docker_volume_pre_admission_selector',
            'test_docker_build_control_cache_admission', 'test_docker_volume_checks', 'test_docker_helper_source',
            'test_docker_activation_preflight', 'test_docker_isolated_snapshot_namespace',
            'test_docker_dev_reconcile_helper_output_failure', 'test_docker_dev_release_unknown_activation',
            'test_docker_volume_accepted_reattach', 'test_docker_live_retirement', 'test_docker_retirement_refusal',
            'test_docker_volume_cancelled_activation', 'test_docker_volume_cancelled_activation_guard',
            'test_docker_volume_dev_cancelled_activation', 'test_docker_volume_empty_quarantine',
            'test_docker_volume_interrupted_fresh_archive', 'test_docker_volume_linux_supervision_stop',
            'test_docker_volume_preparation_abort_archive']
    else:
        command.extend(history_modules)
if sys.argv[1] == 'network-failure':
    command = [sys.executable, '-B', '-m', 'unittest', 'test_docker_volume_network_failure_reconcile', 'test_docker_volume_checks']
if sys.argv[1] == 'empty-authoring':
    command = [sys.executable, '-B', '-m', 'unittest', 'test_docker_volume_receipts', 'test_docker_saved_authoring_history', 'test_docker_preclaim_cancelled_restart', 'test_docker_volume_prestart_recovery', 'test_docker_volume_checks']
if sys.argv[1] == 'gsg-preparation':
    import hashlib
    tool = pathlib.Path('/opt/fullmag/control/verification/gsg-edges92-20261112/tools/just')
    expected_just_sha256 = 'fd103ebd407b481066bf3fcec1ce443f67f829a6230a1291224ab7aa42b5d1e2'
    if tool.is_symlink() or hashlib.sha256(tool.read_bytes()).hexdigest() != expected_just_sha256:
        raise RuntimeError('Pinned just test tool differs')
    environment['PATH'] = str(tool.parent) + os.pathsep + environment.get('PATH', '')
    command = [sys.executable, '-B', '-m', 'unittest',
        'test_docker_gsg_mesh_preparation', 'test_docker_gsg_mesh_preparation_route',
        'test_docker_gsg_reference', 'test_run_gsg_junction_reference',
        'test_compare_gsg_source_convergence',
        'test_antenna_metal_thickness_diagnostic',
        'test_antenna_saved_flux_admissibility',
        'test_antenna_gsg_current_correction',
        'test_antenna_gsg_convergence_reference.GsgJunctionFineBudgetTests',
        'test_antenna_gsg_convergence_reference.GsgConvergenceBudgetTests.test_corner12p5_cell_limit_profile_is_closed_and_preserves_completeness',
        'test_antenna_gsg_convergence_reference.GsgConvergenceBudgetTests.test_profile_is_exact_immutable_and_default_limits_stay_unchanged',
        'test_docker_volume_checks.FrontendAntennaShellBoundaryTests']
command[3] = 'docker_fixture_tests'
if storage_modules and sys.argv[1] != 'all':
    result = subprocess.call([sys.executable, '-B', '-m', 'docker_fixture_tests', *storage_modules],
                             cwd='/opt/fullmag/source/scripts', env=environment)
elif sys.argv[1] == 'field-only':
    environment.update(PYTHONPATH='/opt/fullmag/source/packages/fullmag-py/src', FULLMAG_TEST_TEMP_ROOT='/build/verification-tmp')
    result = subprocess.call([sys.executable, '-B', '-m', 'unittest', 'discover',
        '-s', '/opt/fullmag/source/packages/fullmag-py/tests', '-p', 'test_antenna_field_only_nonmagnetic.py', '-v'],
        cwd='/opt/fullmag/source', env=environment)
else:
    if sys.argv[1] == 'all':
        command.extend(name for name in storage_modules if name not in command)
    result = subprocess.call(command,cwd='/opt/fullmag/source/scripts',env=environment) if sys.argv[1] in ('all', 'activation-history', 'frontend-tools', 'network-failure', 'empty-authoring', 'gsg-preparation') else 0
if result == 0 and sys.argv[1] in ('all', 'source-capture'):
    result = subprocess.call([sys.executable, '-B', '/opt/fullmag/source/scripts/verify_accepted_source_scene_capture.py',
                              '--fullmag-root', '/opt/fullmag/source/packages/fullmag-py/src/fullmag',
                              '--output-dir', '/build/verification-tmp'], env=environment)
if oracle_binding is not None and _verify_oracle_wheel(oracle_binding) != oracle_before:
    raise RuntimeError('Oracle wheel changed during checks')
sys.exit(result)
'''
    control.write(operation['root'] + '/receipt.json', operation['receipt'])
    nonce = uuid.uuid4().hex
    operation['daemon_pending'] = True
    result = docker_capture('exec', '--workdir', '/opt/fullmag/source/scripts', ids[0],
                           '/bin/sh', '-c', EXIT_WITNESS, 'qa', nonce,
                           '/usr/local/bin/python3', '-B', '-c', script, args.scope,
                           json.dumps(oracle_dependency, sort_keys=True), json.dumps(modules),
                           allow_failure=True, timeout=900)
    _confirm_checks_exit(operation, nonce, result)
    receipt={'schema':'fullmag.volume-dev-interpreted-checks.v1','exit_code':result.returncode,
             'scope':args.scope, 'container_id':ids[0], 'image_id':observed['Image'], 'compose_project':control.project,
             'stdout':result.stdout.decode('utf-8','replace'), 'stderr':result.stderr.decode('utf-8','replace')}
    if oracle_dependency is not None:
        receipt['oracle_dependency'] = oracle_dependency
    if modules:
        receipt['storage_modules'] = list(modules)
    control.write(f'verification/interpreted-{args.scope}-checks.json' if args.scope in STORAGE_CHECKS else
                  'verification/interpreted-gsg-preparation-checks.json' if args.scope == 'gsg-preparation' else
                  'verification/interpreted-activation-history-checks.json' if args.scope == 'activation-history' else
                  'verification/interpreted-empty-authoring-checks.json' if args.scope == 'empty-authoring' else
                  'verification/interpreted-network-failure-checks.json' if args.scope == 'network-failure' else
                  'verification/interpreted-frontend-tools-checks.json' if args.scope == 'frontend-tools' else
                  'verification/interpreted-checks.json' if args.scope == 'all' else
                  'verification/interpreted-field-only-checks.json' if args.scope == 'field-only' else
                  'verification/interpreted-source-capture-checks.json',receipt)
    print(receipt['stderr'] if args.scope == 'frontend-tools' else receipt['stdout']+receipt['stderr'])
    return result.returncode


if __name__=='__main__':
    raise SystemExit(main())
