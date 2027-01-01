"""Fixed Rust source regressions in the selected healthy Compose backend."""
from __future__ import annotations

import csv
import hashlib
import inspect
import json
import math
import os
import re
import sys
from pathlib import Path
from uuid import uuid4

from fullmag_storage import git

from docker_build_control import BuildControlError, ControlOutcomeUnknown, docker_capture
from docker_qa_target import EXIT_WITNESS, QA_TARGET, admit_backend_mounts, admit_cargo_home, apply_qa_environment
import docker_dev_codegen as codegen

FMR_NATIVE_SCOPE = 'fmr-native-contracts'
FMR_OPERATOR_SCOPE = 'fmr-operator-contracts'
FMR_NATIVE_CASE = 'accepted_relax_equilibrium::native_fmr_map_tests::fmr_map_native_p1_two_fields_two_bands'
FEM_LAGRANGE_CPU_SCOPE = 'fem-lagrange-cpu-sweep-contracts'
FEM_LAGRANGE_CPU_TESTS = (
    'frequency_response::p2_tests::lagrange_cpu_sweep_matches_separate_fields_and_honors_stop',
    'frequency_response::lagrange_artifacts::tests::partial_sweep_cannot_publish_or_overwrite_a_completed_point',
)

COMMAND = ('/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
           '-p', 'fullmag-authoring', '--lib')

# A separate private target prevents unit-test compilation from changing the
# published runtime package. The backend's normal build lock serializes Cargo.
CHECK_SCRIPT = inspect.getsource(apply_qa_environment) + r'''
import fcntl, os, pathlib, stat, subprocess, sys
root = pathlib.Path('/build')
fd = os.open(root / '.fullmag-backend-runtime.lock', os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o660)
try:
    info = os.fstat(fd)
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
        raise RuntimeError('invalid backend build lock')
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        print("backend build lock is busy, no checks were run for this command. "
              "Retry after package build or maintenance finishes.", file=sys.stderr)
        sys.exit(75)
    if sys.argv[1] == '--microlab-attempt':
        # The Docker client may outlive its host observer. Serialize even a late
        # exec with terminal publication under this same backend lock.
        import json
        control = pathlib.Path('/opt/fullmag/control')
        attempt = sys.argv[2]
        folder = control / 'verification' / 'attempts' / attempt
        receipt = json.loads((folder / 'receipt.json').read_bytes())
        if ((control / 'active').read_bytes() != (attempt + '\n').encode()
                or receipt['attempt'] != attempt or receipt['state'] != 'running'
                or receipt['scope'] != 'microlab-runner-contracts' or (folder / 'terminal.json').exists()):
            raise RuntimeError('inactive MicroLab verification')
        del sys.argv[1:3]
    environment = dict(os.environ)
    apply_qa_environment(root, environment)
    environment["CARGO_BUILD_JOBS"] = "2"
    result = subprocess.call(sys.argv[1:], cwd='/opt/fullmag/source', env=environment, pass_fds=(fd,))
finally:
    os.close(fd)
sys.exit(result)
'''


def microlab_observer():
    """Record the host process and the exact guest admission check before dispatch."""
    return dict(boot_id=Path('/proc/sys/kernel/random/boot_id').read_text().strip(),
                pid_namespace=os.readlink('/proc/self/ns/pid'), pid=os.getpid(),
                script_sha256=hashlib.sha256(CHECK_SCRIPT.encode()).hexdigest())


def _source_hashes(selected: Path, *, static_probes: bool = False, bdmm: bool = False,
                   woodpile: bool = False, storage_integrity: bool = False, prescribed_mel: bool = False,
                   relax_stop: bool = False, models: bool = False, fmr: bool = False) -> dict[str, str]:
    paths = [selected / name for name in ('Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml',
                                         'scripts/docker_authoring_contract_checks.py',
                                         'scripts/docker_qa_target.py',
                                         'scripts/docker_diagnostic_source_checks.py',
                                         'scripts/docker_volume_checks.py',
                                         'scripts/just_storage_shell.sh')]
    for directory in ('crates', '.cargo'):
        paths.extend(path for path in (selected / directory).rglob('*')
                     if path.is_file() and path.suffix in ('.rs', '.toml'))
    for directory in ('packages/fullmag-py/src', 'packages/fullmag-py/tests'):
        paths.extend(path for path in (selected / directory).rglob('*.py') if path.is_file())
    if storage_integrity:
        paths.extend((selected / "docker/all-in-one").glob("backend*.py"))
        paths.extend(selected / "scripts" / name for name in (
            "docker_disk_budget.py", "test_docker_disk_budget.py", "test_backend_shared_store.py",
            "test_backend_auto_maintenance.py", "test_backend_package_trial.py", "test_backend_package_metrics.py",
            "test_docker_backend_dev.py",
        ))
    if fmr:
        paths.append(selected / 'tests/fem_woodpile_validation/relaxation_contracts.py')
        paths.extend((selected / 'backends/fem/tests/frequency_domain').glob('driven_response*cpp'))
    if prescribed_mel:
        paths.extend(selected / name for name in (
            'scripts/check_fdm_cuda_prescribed_mel.py',
            'examples/validation/test_task07_fdm_cpu_reference.py',
            'examples/validation/test_task08_fdm_gpu_cuda.py',
        ))
    if models:
        paths.append(selected / 'scripts/check_analyze_models.py')
    if relax_stop:
        paths.append(selected / 'examples/validation/fdm_gpu_relax_stop_independence.py')
    if woodpile:
        paths.append(selected / 'packages/fullmag-py/src/fullmag/runtime/dsl_schema.v1.json')
        paths.append(selected / 'examples/fem_woodpile_mesh_qa.py')
        paths.append(selected / 'examples/fem_woodpile_ni_28.py')
        paths.append(selected / 'backends/fem/tests/pgbb_sphere_chord_contract.cpp')
        paths.append(selected / 'backends/fem/tests/ni_prism_pgbb_contract.cpp')
        paths.append(selected / 'backends/fem/tests/ni_prism_r47.txt')
        paths.append(selected / 'tests/fixtures/runtime/accepted-fem-preparation-run-v2.json')
        paths.extend((selected / 'tests/fem_woodpile_validation').glob('*.py'))
    if bdmm:
        paths.extend(selected / 'examples' / 'validation' / name for name in (
            'bdmm_uniform.py', 'bdmm_stripes.py', 'check_bdmm_native.py', 'check_fdm_bloch_slab_eigen.py',
            'bdmm_fem_exchange.py', 'bdmm_fem_bulk.py', 'bdmm_fem_antidot.py',
            'check_bdmm_fem.py', 'check_bdmm_fem_contract.py',
        ))
    if static_probes:
        paths.extend(selected / name for name in (
            'scripts/test_fullmagvalid_study_variants.py',
            'testlab/portal/orchestration/src/study-codegen.ts',
            'testlab/portal/verification/src/static-demag.ts',
            'testlab/workers/solver/python/fullmagvalid_harness.py',
            'testlab/workers/solver/test/verify_studies.py',
            'testlab/catalog/repo-suites.json',
        ))
        for scenario in ('regional-exchange-spatial-convergence', 'anisenergy-parity-convergence'):
            paths.extend((selected / 'testlab/adapters/fullmag-scenarios' / scenario).glob('*.py'))
        paths.extend((selected / 'testlab/workers/solver/python/mx3').glob('*.py'))
    return {str(path.relative_to(selected)): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in sorted(paths)}


def _fdm_cuda_build(backend: str, selected: Path, *, include_fem: bool = False) -> dict[str, str]:
    receipt, provenance, receipt_sha, binary = codegen._backend_documents(backend)
    package, _, _ = codegen._validate_backend(receipt, provenance, receipt_sha, binary)
    probe, _ = codegen._probe_source(backend, uuid4().hex)
    if (package['commit'] != git(selected, 'rev-parse', 'HEAD')
            or package['worktree_state'] != 'clean' or not codegen._source_matches(probe, package)):
        raise BuildControlError('FDM CUDA verification requires the clean selected commit and matching package')
    # The linker opens .so and the ELF loader resolves its .so.0 SONAME.
    libraries = ('fdm', 'fem') if include_fem else ('fdm',)
    link_names = tuple(f'lib/libfullmag_{lib}.so' for lib in libraries)
    names = tuple(name + suffix for name in link_names for suffix in ('', '.0'))
    if include_fem:
        names += ('_fullmag_core.so',)
    artifacts = {item['path']: item['sha256'] for item in receipt['artifacts'] if item.get('path') in names}
    package_root = '/opt/fullmag/package/'
    hashes = docker_capture('exec', backend, 'sha256sum', '--', *(package_root + name for name in names))
    actual = {name.replace(package_root, '', 1): digest
              for digest, name in (line.split() for line in hashes.stdout.decode().splitlines())}
    if (set(artifacts) != set(names) or actual != artifacts
            or any(actual[name] != actual[name + '.0'] for name in link_names)):
        raise BuildControlError('Solver library, SONAME and requested native modules must match the package receipt')
    return {'commit': package['commit'], 'snapshot': package['snapshot'],
            **{f'{lib}_library_sha256': actual[f'lib/libfullmag_{lib}.so'] for lib in libraries},
            **({'python_core_sha256': actual['_fullmag_core.so']} if include_fem else {}),
            'package_receipt_sha256': receipt_sha}


def _analyze_package(backend: str, selected: Path) -> dict[str, str]:
    receipt, provenance, receipt_sha, binary = codegen._backend_documents(backend)
    package, _, _ = codegen._validate_backend(receipt, provenance, receipt_sha, binary)
    probe, _ = codegen._probe_source(backend, uuid4().hex)
    if (package['commit'] != git(selected, 'rev-parse', 'HEAD')
            or package['worktree_state'] != 'clean' or not codegen._source_matches(probe, package)):
        raise BuildControlError('Analyze parity requires a clean commit and its running API')
    return {'commit': package['commit'], 'snapshot': package['snapshot'], 'package_receipt_sha256': receipt_sha}


def _published_cli_binding(backend):
    receipt, provenance, _, _ = codegen._backend_documents(backend)
    artifacts = [item for item in receipt.get('artifacts', []) if item.get('path') == 'bin/fullmag-bin']
    if (len(artifacts) != 1 or not re.fullmatch(r'[0-9a-f]{64}', artifacts[0].get('sha256', ''))
            or provenance.get('binary_hashes', {}).get('fullmag-bin') != artifacts[0]['sha256']):
        raise BuildControlError('FDM CUDA CLI is not bound to the published package')
    actual = docker_capture('exec', backend, 'sha256sum', '--', '/opt/fullmag/package/bin/fullmag-bin')
    if actual.stdout.decode().split() != [artifacts[0]['sha256'], '/opt/fullmag/package/bin/fullmag-bin']:
        raise BuildControlError('FDM CUDA CLI differs from the published package')
    return artifacts[0]['sha256']


def _relax_stop_gpu(stdout, target):
    rows = list(csv.reader(stdout.decode('utf-8', 'strict').splitlines(), skipinitialspace=True))
    if len(rows) != 1 or len(rows[0]) != 4:
        raise BuildControlError('Relaxation verification requires exactly one visible CUDA GPU')
    index, name, uuid, capability = (value.strip() for value in rows[0])
    match = re.fullmatch(r'([1-9][0-9]?)\.([0-9])', capability)
    if (not index.isdigit() or not name or not re.fullmatch(r'GPU-[0-9a-fA-F-]{36}', uuid)
            or match is None or ''.join(match.groups()) + '-real' != target):
        raise BuildControlError('Visible CUDA GPU does not match the published architecture')
    return dict(index=int(index), name=name, uuid=uuid, compute_capability=capability)


def _relax_stop_report(stdout):
    lines = stdout.decode('utf-8', 'strict').splitlines()
    prefix = 'FDM_RELAX_STOP_REPORT '
    reports = [line[len(prefix):] for line in lines if line.startswith(prefix)]
    if len(reports) != 1 or not lines or lines[-1] != 'failures: 0':
        raise BuildControlError('Relaxation verification has no complete report')
    try:
        report = json.loads(reports[0])
        cases = report['cases']
        if report['schema'] != 'fdm.relax-stop.cuda.v1' or not isinstance(cases, list):
            raise ValueError('invalid report schema')
        lanes = ('single layer projected_gradient_bb double', 'single layer projected_gradient_bb single',
                 'single layer nonlinear_cg double', 'single layer nonlinear_cg single',
                 'multilayer projected_gradient_bb double')
        expected = {(lane, 'satisfied', energy) for lane in lanes for energy in (None, 1e-20, 1e-28)}
        expected.update((lane, kind, None) for lane in lanes if not lane.endswith(' single')
                        for kind in ('resolvable', 'near_roundoff'))
        seen = set()
        for case in cases:
            key = (case['lane'], case['kind'], case.get('energy_j'))
            if key not in expected or key in seen:
                raise ValueError('unexpected or duplicate case')
            seen.add(key)
            if case['kind'] == 'satisfied':
                if (case['converged'] is not True or case['reason'] != 'torque'
                        or 'cuda' not in str(case.get('execution_engine')).lower()):
                    raise ValueError('satisfied torque lacks CUDA completion')
                continue
            probe = case['initial_probe']
            torque = probe['initial_torque_apm']
            if (case['converged'] is not False or probe['initial_step'] != 0
                    or type(torque) not in (int, float) or not math.isfinite(torque) or torque <= 1e-9
                    or 'cuda' not in str(probe.get('execution_engine')).lower()):
                raise ValueError('control lacks a nonconverged initial CUDA torque')
            if case['reason'] == 'max_steps':
                if 'cuda' not in str(case['execution'].get('execution_engine')).lower():
                    raise ValueError('control completion lacks CUDA provenance')
            elif case['kind'] == 'near_roundoff' and case['reason'] == 'line_search_error':
                diagnostic = case['diagnostic']
                value = diagnostic['value_apm']
                if (diagnostic['kind'] not in ('active_tangent_gradient', 'max_torque')
                        or type(value) not in (int, float) or not math.isfinite(value) or value <= 1e-9):
                    raise ValueError('control line search lacks a nonzero CUDA residual')
            else:
                raise ValueError('control did not reach its expected stop')
        if seen != expected:
            raise ValueError('missing cases')
    except (KeyError, TypeError, ValueError, OverflowError) as error:
        raise BuildControlError(f'Relaxation verification did not pass every CUDA lane and control: {error}') from error
    return {'satisfied_cases': 15, 'resolvable_controls': 3, 'near_roundoff_controls': 3,
            'line_search_errors': sum(case['reason'] == 'line_search_error' for case in cases)}


def _static_probe_tests():
    tests = (
        (('fullmag-ir', '--lib'), (
            'project_output_policy::tests::static_field_probe_requires_explicit_zero_horizon_and_no_periodic_writer',)),
        (('fullmag-authoring', '--lib'), (
            'study_contract::tests::static_probe_preserves_a_zero_duration_only_with_an_explicit_field',)),
        (('fullmag-plan', '--lib'), (
            'study_lowering::tests::static_field_probe_requires_a_run_without_an_integration_horizon',)),
        (('fullmag-application', '--lib'), (
            'script_stage_materialization::static_field_probe_is_local_to_one_zero_duration_stage',)),
        (('fullmag-runner', '--features', 'cuda,fem-gpu', '--lib'), (
            'static_field_probe::tests::volume_average_excludes_air_and_keeps_magnetic_zeros',
            'static_field_probe::tests::volume_average_rejects_bad_support_and_nonfinite_components',
            'tests::accepted_static_probe_publishes_the_initial_state_without_step_recovery',
            'fdm::cpu::reference::tests::static_demag_cube_observes_each_prescribed_orientation_without_a_step',
            'fdm::gpu::cuda::native::tests::static_demag_cube_proves_device_fields_at_stage_origin_without_stepping',
            'fdm::gpu::cuda::native::tests::static_cuda_fields_use_solver_values_and_active_cell_volumes',
            'fem::execution_receipt::tests::static_probe_receipt_is_disjoint_from_a_step_and_requires_full_field_accounting',
            'native_fem::tests::static_field_probe_does_not_require_a_fem_timestep_policy',
            'native_fem::runtime_info::tests::static_field_probe_requires_device_operators_and_no_time_advance',
            'native_fem::tests::static_field_probe_native_fem_agrees_on_both_devices_without_certifying_equilibrium',
        )),
        (('fullmag-cli', '--features', 'cuda,fem-gpu', '--bin', 'fullmag'), (
            'orchestrator::tests::static_probe_preserves_worker_origin_and_explicit_stage_resets',)),
        (('fullmag-api', '--bin', 'fullmag-api-accepted-worker'), (
            'accepted_fem_gpu_state::tests::static_fem_state_requires_a_matching_plan_sample_clock_and_native_proofs',)),
    )
    worker = tuple(
        ('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
         'PYTHONPATH=/opt/fullmag/package:/opt/fullmag/source/packages/fullmag-py/src',
         f'FULLMAG_TEST_STATIC_PROBE_LANE={lane}', 'PYTHONDONTWRITEBYTECODE=1',
         '/usr/local/bin/python3', '-B', '-m', 'unittest', '-v',
         'testlab.workers.solver.test.verify_studies.NativeStudyTests.test_static_demag_cube')
        for lane in ('fdm_cpu', 'fdm_gpu')
    )
    return (('nvidia-smi', '--query-gpu=index,name,uuid,compute_cap', '--format=csv,noheader'),) + worker + tuple(
        ('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
         'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0', 'FULLMAG_REQUIRE_CUDA_TESTS=1',
         'FULLMAG_FDM_LIB_DIR=/opt/fullmag/package/lib', 'FULLMAG_FEM_LIB_DIR=/opt/fullmag/package/lib',
         '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev', '-p',
         *package, '--', '--test-threads=1', '--exact', '--nocapture', *cases)
        for package, cases in tests
    )


WOODPILE_CASES = (
    "A", "B", "C1", "C0.5", "D9", "D8", "D256", "D289", "E",
    "Compact-B", "Compact-C1", "Compact-C0.5",
    "F-gap", "F-tangent", "F-gap-mesh",
    *(f"F{p}-{case}" for p in ("0.5", "1", "4") for case in ("A", "B", "C1", "C0.5")),
    "R1", "R2-base", "R2-joints", "R2-caps", "R2-both", "R2-global",
)
WOODPILE_DENSE_SCOPE = "woodpile-qualify-dense"
WOODPILE_DENSE_MEMORY_MIB = 8192
WOODPILE_TRIALS = {f"woodpile-qualify-{name}": (name,) for name in WOODPILE_CASES}
WOODPILE_TRIALS.update({
    "woodpile-qualify-AB": ("A", "B"),
    "woodpile-qualify-resolution": ("C1", "C0.5", "E"),
    WOODPILE_DENSE_SCOPE: ("C0.5", "F0.5-C0.5", "F1-C0.5"),
    "woodpile-qualify-compact": ("Compact-B", "Compact-C1", "Compact-C0.5"),
    "woodpile-qualify-selection": ("D9", "D8"),
    "woodpile-qualify-scale": ("D256", "D289"),
    "woodpile-qualify-contact": ("F-gap", "F-tangent", "F-gap-mesh"),
    "woodpile-qualify-penetration": tuple(case for case in WOODPILE_CASES
                                         if case.startswith("F") and not case.startswith("F-")),
    "woodpile-qualify-stack": tuple(case for case in WOODPILE_CASES if case.startswith("R2-")),
})
WOODPILE_CONVERGENCE = {f"woodpile-convergence-{device}": device for device in ("cpu", "gpu")}
WOODPILE_R3 = {f'woodpile-r3-{key}': key for key in (
    'R1-static', 'R1-rf', 'R2-rf',
    *(f'R2-{field}mT-{angle}deg' for field in (200, 800) for angle in (0, 45)),
)}


def _woodpile_commands():
    python = ('/usr/bin/env', 'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src',
              'PYTHONDONTWRITEBYTECODE=1', 'FULLMAG_RUN_GMSH_TESTS=1', '/usr/local/bin/python3', '-B')
    native = ('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
              'PYTHONPATH=/opt/fullmag/package:/opt/fullmag/source/packages/fullmag-py/src',
              'PYTHONDONTWRITEBYTECODE=1', '/usr/local/bin/python3', '-B')
    discover = (*python, '-m', 'unittest', 'discover', '-v', '-s')
    tests = tuple(
        (*discover, 'packages/fullmag-py/tests', '-p', module)
        for module in ('test_cad_entities.py', 'test_cad_measurements.py',
                       'test_woodpile_geometry.py', 'test_fem_magnetization_order.py', 'test_live_command_preparation.py',
                       'test_fem_cache_writer_lock.py', 'test_gpu_reservation_ledger.py',
                       'test_local_mesh_rules.py', 'test_mesh_size_field_json.py',
                       'test_mesh_bulk_fields.py',
                       'test_airbox_feature_refinement.py', 'test_mesh_diagnostics.py', 'test_stl_inspection.py',
                       'test_geometry_mesh_build.py', 'test_script_builder_roundtrip.py', 'test_mesh_section.py',
                       'test_quadratic_section.py')
    )
    cargo = ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             'FULLMAG_FDM_LIB_DIR=/opt/fullmag/package/lib', 'FULLMAG_FEM_LIB_DIR=/opt/fullmag/package/lib',
             # Only disposable test sessions run on the container's local tmpfs.
             # Cargo, rustc, build scripts and verification logs stay on /build.
             '/root/.cargo/bin/cargo', 'test', '--config',
             """target.'cfg(target_os = "linux")'.runner = ["/usr/bin/env", "TMPDIR=/dev/shm"]""",
             '--locked', '--profile', 'backend-dev', '-p')
    return {
        'woodpile-quadratic-geometry': tuple(
            (*discover, 'packages/fullmag-py/tests', '-p', pattern)
            for pattern in ('test_gmsh_quadratic.py', 'test_quadratic*.py', 'test_fem_geometry_order.py',
                            'test_geometry_mesh_build.py')
        ),
        'woodpile-quadratic-geometry-rust': (
            (*cargo, 'fullmag-ir', '--lib', '--', '--test-threads=1', '--exact', '--nocapture',
             'study::frequency_preconditioner_tests::frequency_response_two_level_preconditioner_is_explicit',
             'mesh_hints::multilayer_contract_tests::geometry_order_survives_without_changing_the_solver_order',
             'quadratic_geometry::tests::topology_hashes_match_python_and_preserve_linear_identity',
             'quadratic_geometry::tests::material_and_air_share_edges_across_wire_and_reordering',
             'quadratic_geometry::tests::concatenation_offsets_indices_and_keeps_affine_parts_straight',
             'quadratic_geometry::tests::bad_edge_carriers_reject_on_read_and_after_mesh_mutation',
             'quadratic_geometry::tests::periodic_mixed_and_spurious_facets_cannot_reuse_quadratic_geometry'),
            (*cargo, 'fullmag-runner', '--features', 'fem-gpu', '--lib', '--',
             '--test-threads=1', '--exact', '--nocapture',
             'types::tests::fem_payload_roundtrips_quadratic_geometry_and_rejects_stale_edges',
             'native_fem::task5_energy_density_tests::curved_dg0_projection_uses_cell_moments',
             'native_fem::p2_magnetization::tests::p2_support_positions_follow_global_geometry',
             'frequency_response::p2_tests::curved_rf_p1_and_p2_preserve_native_weights',
             'frequency_response::p2_tests::mapped_rf_plan_feeds_exchange_poisson_observables_and_equilibrium_identity',
             'native_fem::tests::mapped_dg0_handoff_requires_independent_finite_upper_bound',
             'dispatch::tests::normalized_fem_plan_inherits_thread_local_gpu_device_index_without_env_mutation',
             'frequency_response::p2_tests::mapped_rf_v3_binds_dg0_to_cell_order_and_separates_volume_from_moment',
             'frequency_response::p2_tests::mapped_rf_v3_rejects_stale_geometry_missing_cells_and_nonpositive_moments',
             'frequency_response::p2_tests::bernstein_two_level_requires_a_single_open_mapped_cpu_p2_point',
             'frequency_response::p2_tests::bernstein_two_level_carries_mfem_edges_and_real_gmres_proof',
             'frequency_response::p2_tests::bernstein_two_level_rejects_missing_or_inconsistent_execution_proof',
             'frequency_response::p2_tests::bernstein_two_level_compacts_air_holes_without_reordering_mfem_edges',
             'frequency_response::p2_tests::mapped_uniform_requires_matching_pg_bb_for_both_orders',
             'frequency_response::p2_tests::mapped_uniform_rejects_nonstationary_field_aligned_input',
             'frequency_response::p2_tests::mapped_dg0_rejects_stale_map_unbound_state_and_unsupported_rf',
             'frequency_response::p2_tests::mapped_dg0_pg_bb_transfers_accepted_nonuniform_state_to_native_response',
             'frequency_response::p2_tests::mapped_dg0_response_matches_dense_gilbert_fields_and_absorption',
             'frequency_response::p2_tests::p2_rf_exchange_native_p1_and_p2_follow_the_complex_uniform_mode',
             'frequency_response::p2_tests::mapped_rf_excludes_conductor_cells_from_mass_and_drive',
             'tests::curved_rf_handoff_rejects_moved_support_with_the_same_dof_map',
             'types::tests::displaced_edge_changes_mesh_identity_for_every_fem_plan_family',
             'types::tests::fem_payload_subset_keeps_only_edges_of_selected_cells_after_reindexing',
             'native_fem::mesh_preparation::tests::runner_preparation_exercises_native_mesh_space_abi',
             'native_fem::tests::runner_mesh_pack_borrows_complete_lagrange_geometry_in_si',
             'native_fem::steady_transport::tests::moving_only_an_edge_changes_solver_and_transport_identities',
             'native_fem::mesh_preparation::tests::runner_preparation_tracks_geometry_independently_of_field_order'),
            (*cargo, 'fullmag-session', '--lib', '--', '--test-threads=1', '--exact', '--nocapture',
             'fms::tests::large_fem_snapshot_shares_geometry_and_restores_exact_bytes',
             'fms::tests::legacy_live_snapshot_stays_inline_and_oversized_metadata_fails_closed',
             'fem_snapshot::tests::fem_snapshot_maps_only_typed_plan_preview_and_material_leaves',
             'fem_snapshot::tests::fem_snapshot_rejects_missing_wrong_digest_rows_and_shape',
             'fem_snapshot::tests::fem_snapshot_validates_schema_kind_and_repeated_expansion_before_io'),
            (*cargo, 'fullmag-authoring', '--lib', '--', '--test-threads=1', '--exact', '--nocapture',
             'adapters::tests::geometry_order_survives_scene_draft_and_overrides',
             'region_revisions::tests::geometry_order_invalidates_the_mesh_and_dependent_state'),
            (*cargo, 'fullmag-plan', '--lib', '--', '--test-threads=1', '--exact', '--nocapture',
             'tests::mapped_rf_planner_preserves_two_objects_in_a_common_airbox',
             'tests::mapped_rf_material_packs_cells_not_shared_vertices',
             'tests::mapped_magnetic_cpu_scope_distinguishes_the_driven_proxy_from_an_eigensolve',
             'tests::two_level_response_refuses_a_linear_fem_plan',
             'tests::fdm_t0_plans_volume_and_links_without_sparse_demag',
             'tests::tilted_cylinder_bounds_and_voxels_include_the_cap_rims',
             'tests::fem_planner_rejects_unqualified_quadratic_operators_before_flattening'),
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-api', '--features', 'fem-gpu', '--bin', 'fullmag-api', '-j1', '--',
             '--test-threads=1', '--exact', '--nocapture',
             'router_v2::handlers::meshing::mesh::tests::passing_corner_gates_are_not_a_tet10_jacobian_certificate',
             'router_v2::handlers::meshing::mesh::tests::curved_volume_and_histogram_use_the_same_geometry',
             'router_v2::handlers::shared::tests::topology_etag_preserves_v2_and_prevents_v3_from_accepting_a_stale_304',
             'router_v2::handlers::data::bernstein_trace::tests::bernstein_trace_keeps_native_order_separate_from_geometry_and_support',
             'router_v2::handlers::data::bernstein_trace::tests::bernstein_trace_rejects_wrong_digest_or_incomplete_support',
             'router_v2::handlers::data::bernstein_trace::tests::bernstein_trace_reads_real_mfem_layout_and_preserves_the_restart',
             'router_v2::handlers::data::bernstein_trace::tests::bernstein_trace_requires_negotiation_and_preserves_existing_vary',
             'router_v2::handlers::data::fields::bernstein_rf_samples_complex_coefficients_before_amplitude_and_phase',
             'router_v2::handlers::persistence::solutions::study_state::p2_display_trace_limits_saved_fmvp_and_fmsp_to_geometry_vertices',
             'router_v2::handlers::data::response_source_map::tests::response_map_accepts_exact_nonprefix_native_order',
             'router_v2::handlers::data::response_source_map::tests::response_map_binds_verified_p1_equilibrium_to_both_manifest_declarations',
             'router_v2::handlers::data::response_source_map::tests::response_map_p2_authenticates_all_coefficients_before_selecting_vertices',
             'router_v2::handlers::data::response_source_map::tests::response_map_rejects_same_count_permutation_or_corrupt_digest',
             'router_v2::handlers::data::response_source_map::tests::response_map_rejects_foreign_topology_or_generation_even_when_counts_match',
             'router_v2::handlers::data::response_source_map::tests::response_map_rejects_missing_payload_or_out_of_range_duplicate_indices',
             'router_v2::handlers::data::fields::tests::response_map_p2_run_scoped_fmvp_projects_only_authenticated_vertices',
             'router_v2::handlers::data::fields::tests::response_map_p1_run_scoped_fmvp_uses_verified_nonprefix_map',
             'router_v2::middleware::cors::tests::default_cors_preflight_explicitly_allows_authentication_and_operator_headers',
             'router_v2::middleware::cors::tests::configured_and_default_cors_branches_allow_idempotency_key_and_exclude_authoring_pin',
             'field_store::tests::fem_mesh_topology_v3_preserves_corner_numbering_and_rejects_geometry_loss',
             'session_persistence::accepted_fms_persistence_tests::compact_fms_restores_identical_curved_topology_in_a_fresh_session',
             'router_v2::tests::openapi_documents_malformed_topology_without_claiming_fmmt_v1_limitations',
             'router_v2::handlers::persistence::solutions::saved_geometry::tests::fmmt_preflight_counts_geometry_after_unaligned_final_marker',
             'live_geometry_mesh_build::tests::geometry_mesh_publication_rebinds_worst_elements_after_air_moves_last',
             'live_geometry_mesh_build::tests::geometry_mesh_publication_keeps_explicit_sources_and_checks_ownership',
             'live_geometry_mesh_build::tests::geometry_mesh_publication_resolves_explicit_script_and_scratch_roots',
             'live_geometry_mesh_build::tests::geometry_mesh_publication_import_preserves_quadratic_edge_points',
             'live_geometry_mesh_build::tests::geometry_order_reaches_both_build_paths_and_invalidates_reuse',
             'router_v2::handlers::model::script_authoring::tests::script_authoring_routes::fem_geometry_order_patch_has_a_distinct_binding'),
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-cli', '--features', 'fem-gpu', '--bin', 'fullmag', '-j1', '--',
             '--test-threads=1', '--exact', '--nocapture',
             'python_bridge::tests::parse_remesh_cli_response_preserves_quality_data_artifact',
             'orchestrator::tests::mapped_p1_pg_bb_binds_nonuniform_state_to_driven_rf_without_sampled_initializer',
             'orchestrator::tests::mapped_p1_dg0_with_unavailable_modal_certificate_cannot_feed_eigenmodes',
             'orchestrator::tests::continuation_source_classification_is_centralized_and_fail_closed',
             'orchestrator::tests::p2_continuation_binds_only_the_matching_plan_and_preserves_every_edge'),
            (*cargo, 'fullmag-fem-sys', '--lib', '--', '--test-threads=1', '--exact', '--nocapture',
             'tests::frequency_domain_driven_response_solver_option_abi_fields_and_flags_layout',
             'tests::frequency_domain_runtime_abi_layout_matches_rust_bindings'),
        ),
        'woodpile-meshing-contracts': (*tests, (*discover, 'tests/fem_woodpile_validation', '-p', 'test_qualify.py'),
                                      (*discover, 'tests/fem_woodpile_validation', '-p', 'test_reference.py'),
                                      (*discover, 'tests/fem_woodpile_validation', '-p', 'test_convergence.py'),
                                      (*discover, 'tests/fem_woodpile_validation', '-p', 'test_r3.py'),
                                      (*discover, 'tests/fem_woodpile_validation', '-p', 'test_native_comparison.py'),
                                      (*discover, 'tests/fem_woodpile_validation', '-p', 'test_verify_ni_caps.py')),
        'woodpile-relaxation-contracts': ((*native, 'tests/fem_woodpile_validation/relaxation_contracts.py'),),
        'woodpile-ledger-contracts': (
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-session', '--lib', '-j1', '--', '--test-threads=1',
             'accepted_stage_', 'accepted_stage_replay_uses_shared_fence_but_first_publish_requires_writer',
             'accepted_stage_replay_rejects_corrupt_pointer_and_task_under_shared_fence',
             'accepted_stage_first_publish_preserves_uncertain_directory_barrier',
             'accepted_stage_receipt_rejects_fifo_and_symlink_task_sources',
             'journal_snapshot_shares_readers_and_pins_the_existing_writer_without_heartbeat',
             'writer::tests::publication_barriers_for_writer_acquisition_and_release',
             'writer::tests::nested_writers_pin_one_owner_and_preserve_data_and_release_barriers',
             'host_resource_ledger::tests::publication_barriers_for_fresh_replayed_and_uncertain_host_proofs',
             'host_resource_ledger::tests::publication_barriers_for_compute_node_snapshot',
             'coordinator_journal_is_contiguous_idempotent_and_terminal_fenced',
             'task_preparation_receipt_is_scoped_immutable_and_replayable',
             'inventory_polling_shares_the_launch_reader', 'inventory_polling_never_recreates',
             'compute_node_observation_', 'read_transaction_reuses_shared_fence_without_owner_writes',
             'preparation_retry_requires_the_exact_failed_attempt_and_sequence',
             'durable_resource_lease_is_fenced_and_explicitly_released',
             'preparation_launch_adopts_existing_intent_with_current_owner_once',
             'consumed_launch_validation_shares_read_transactions', 'previous_owner_sample_remains_typed_pending',
             'v4_runtime_state_is_pointer_only', 'host_inventory_owner_', 'expired_compute_sample_refusal'),
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-runtime-control', '--lib', '-j1', '--', '--test-threads=1',
             'closed_cancelled_worker_releases_exact_bound_lease_once',
             'preparation_prelaunch_allocation_retries_the_contended_ledger_read',
             'host_admission_retries_when_ledger_writer_is_temporarily_busy',
             'missing_compute_node_sample_defers_host_admission', 'required_current_snapshot_',
             'current_snapshot_requires_the_active_shared_host_inventory_owner',
             'snapshot_from_previous_boot_defers_host_admission', 'stale_compute_node_sample_defers_admission',
             'no_spawn_genesis_recovers_only_exact_immutable_admission_and_replays',
             'accepted_task_stop_waits_for_writer_before_recovery_without_duplicating_stop',
             'prepare_and_start_rehydration_', 'prepare_and_start_rehydration_refuse_completion_changed_after_publication',
             'prepare_and_start_rehydration_preserve_busy_and_bounded_wait_under_foreign_writer',
             'prepare_and_start_rehydration_share_readers_and_pin_owned_writer_without_heartbeat',
             'readiness_shares_readers_and_reuses_the_callers_writer_without_heartbeats',
             'shared_frontier_rechecks_completion_after_the_producer_finishes',
             'stale_successful_attempt_or_epoch_cannot_authorize_new_consumer'),
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-api', '--bin', 'fullmag-api-accepted-scheduler', '-j1', '--', '--test-threads=1',
             'reaped_worker_waits_past_scheduler_poll_and_settles_without_replay',
             'reaped_child_receipt_survives_unacknowledged_final_heartbeat',
             'started_solver_exit_137_does_not_schedule_automatic_retry',
             'host_bound_pre_spawn_retries_writer_busy_without_re_admission'),
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-api', '--bin', 'fullmag-api-accepted-supervisor', '-j1', '--', '--test-threads=1',
             'settlement_accepts_only_heartbeat_renewal_and_exact_release',
             'settlement_reuses_locked_store_and_replays_proof_after_local_release',
             'settlement_requires_four_exact_files_and_a_plain_nonzero_wait',
             'settlement_has_no_unpinned_or_launch_capable_cli_mode'),
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-api', '--bin', 'fullmag-api', '-j1', '--', '--test-threads=1',
             'live_view_continuity_busy_preparation_publication_keeps_m_but_invalid_proof_clears_it',
             'live_view_continuity_rejected_final_fence_preserves_the_current_snapshot_and_receipt',
             'accepted_commit_ignores_busy_live_journal_and_legacy_commit_still_uses_it',
             'final_attempt_fence_rechecks_identity_after_short_native_writer_contention',
             'optional_journal_pending_does_not_bypass_publication_resource_cas',
             'retryable_store_contention_keeps_the_normal_live_poll_period',
             'failed_native_preparation_surfaces_and_retries_without_a_catalog_change',
             'compute_prepares_replacement_view_for_the_exact_admitted_run',
             'task_failure_', 'stage_recovery_', 'retry_action_is_bound_to_the_exact_preparation_failure',
             'operator_retries_only_the_failed_eigen_stage_and_keeps_relax_output',
             'preclaim_cancellation_completes_bound_command_and_keeps_workspace_open',
             'busy_gpu_handoff_rollback_is_bounded_and_restores_exact_lease',
             'busy_gpu_retirement_replay_keeps_the_commitment_for_retry',
             'router_v2::handlers::sessions::gpu_reservation::observation_tests::',
             'gpu_reservation_delete_session_and_restart_reconciliation_never_leak_gpu',
             'gpu_reservation_put_and_delete_preserve_old_lease_across_failed_commit_under_concurrent_contention',
             'gpu_reservation_put_and_delete_reject_stale_scope_and_deleted_context_preserving_reimported_lease',
             'delete_replace_and_import_preserve_session_when_both_gpu_release_and_durable_marker_fail',
             'gpu_to_gpu_session_replace_post_handoff_failure_rolls_back_atomically_and_skips_redundant_release',
             'gpu_reservation_put_same_gpu_cross_instance_commit_failure_restores_prior_lease',
             'adopted_legacy_gpu_lease_released_by_delete_session_replace_to_cpu_and_fms_reimport',
             'delete_session_survives_http_future_cancellation_after_gpu_release_closing_ws_and_removing_session',
             'gpu_reservation_get_reconciles_pending_delete_without_renewing_stale_lease',
             'gpu_reservation_post_commit_release_failure_returns_500_and_reconciles_idempotently',
             'shared_ledger_old_generation_gpu_operations_never_touch_newer_generation_same_session_id',
             'gpu_reservation_legacy_isolation_adopted_cleanup_and_put_conflict_no_zombie_rollback'),
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-runner', '--lib', '-j1', '--', '--test-threads=1',
             'gpu_reservations::tests::bounded_registry_read_is_non_mutating_and_excludes_expired_and_pending_leases',
             'gpu_reservations::tests::relative_gpu_ledger_observes_the_local_file',
             'gpu_reservations::tests::registry_rejects_non_regular_files_without_blocking_its_lock'),
        ),
        'woodpile-rust-contracts': (
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-session', '--lib', '--', '--test-threads=1',
             'expired_compute_sample_refusal', 'previous_owner_sample_remains_typed_pending',
             'cancelled_preparation', 'cancellation_intent_fences_preparation',
             'consumed_launch_validation_shares_read_transactions_but_fences_host_and_store_writers',
             'terminal_evidence_accepts_historical_preparation_retry_with_exact_exit_history'),
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-api', '--bin', 'fullmag-api-accepted-fem-preparer', '--',
             '--test-threads=1', 'preparation_launch_'),
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-runtime-control', '--lib', '--', '--test-threads=1', 'preparation_prelaunch'),
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-api', '--bin', 'fullmag-api-accepted-fem-preparation-scheduler', '--',
             '--test-threads=1', 'preparation_prelaunch', 'only_a_matching_expired_sample'),
            (*cargo, 'fullmag-ir', '--lib', '--', '--test-threads=1', 'cad_entities'),
            (*cargo, 'fullmag-runner', '--lib', '--', '--test-threads=1',
             'patched_dense_points_and_sweeps_stay_within_the_native_preflight_bound'),
            (*cargo, 'fullmag-runner', '--features', 'fem-gpu', '--lib', '--', '--test-threads=1',
             'production_rf_p1_rows_scale_exchange_and_project_the_static_internal_field',
             'production_rf_payload_matches_macrospin_gyromagnetic_susceptibility',
             'p2_rf_exchange', 'p2_rejects_vertex_only_equilibrium', 'p2_magnetization',
             'rf_observables_tests', 'native_rf_metadata_accepts_legacy_and_weighted_pairs',
             'native_uncalibrated_power_keeps_its_original_factor_key',
             'runner_preparation_exercises_native_mesh_space_abi'),
            (*cargo, 'fullmag-application', '--lib', '--', '--test-threads=1',
             'p2_state_requires_edge_layout'),
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-cli', '--features', 'fem-gpu', '--bin', 'fullmag', '--',
             '--test-threads=1', 'p2_scripted_frequency_response', 'p2_continuation', 'initial_p2_live_'),
            (*cargo, 'fullmag-ir', '--test', 'woodpile_geometry', '--', '--test-threads=1', 'woodpile'),
            (*cargo, 'fullmag-plan', '--lib', '--', '--test-threads=1', 'woodpile', 'local_rule',
             'p2_magnetization', 'fem_materialization_binds_p2'),
            (*cargo, 'fullmag-authoring', '--lib', '--', '--test-threads=1', 'woodpile', 'local_rule',
             'magnetic_order_'),
            (*cargo, 'fullmag-script-cst', '--test', 'surgical_patch_and_corpus', '--', '--test-threads=1', 'local_rule'),
            (*cargo, 'fullmag-script-cst', '--test', 'analyze_and_classify', '--', '--test-threads=1', 'woodpile'),
            # The API unit tests own a private runner queue and temporary SessionStore.
            # Do not let them discover the live service's socket or session profile.
            (cargo[0], '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             *cargo[1:], 'fullmag-api', '--bin', 'fullmag-api', '--', '--test-threads=1', 'woodpile',
             'cad_entities', 'mesh_realized_size_fields', 'geometry_mesh_publication', 'live_mesh_refinement',
             'p2_display_trace', 'response_map_p2', 'p2_large_active_support', 'p2_relax_to_provided_rf',
             'large_p2_terminal_fields_round_trip', 'fem_order_patch_',
             'accepted_worker_claim_retry_tests',
             'bdmm_cpu_relax_at_step_zero_requires_the_certified_initial_endpoint',
             'live_geometry_mesh_build::tests', 'remesh_snapshot_preserves_canonical_policies',
             'quality_box_survives_scene_roundtrip_and_reaches_the_mesh_payload'),
        ),
        **{scope: ((*python, 'tests/fem_woodpile_validation/qualify.py', '--output', '-',
                    *(('--memory-mib', str(WOODPILE_DENSE_MEMORY_MIB)) if scope == WOODPILE_DENSE_SCOPE else ()),
                    '--case', *cases),)
           for scope, cases in WOODPILE_TRIALS.items()},
        **{scope: ((*native, 'tests/fem_woodpile_validation/convergence.py', '--device', device),)
           for scope, device in WOODPILE_CONVERGENCE.items()},
        **{scope: ((*native, 'tests/fem_woodpile_validation/r3.py', '--scenario', key),)
           for scope, key in WOODPILE_R3.items()},
    }


WOODPILE_COMMANDS = _woodpile_commands()


def _woodpile_report(scope, stdout):
    """Native diagnostics can share stdout. Require a single complete report for this attempt."""
    prefix = b'WOODPILE_REPORT '
    rows = [line[len(prefix):] for line in stdout.splitlines() if line.startswith(prefix)]
    if len(rows) != 1:
        raise BuildControlError('Missing or duplicate woodpile mesh report')
    report = json.loads(rows[0])
    if (report.get('schema') != 'woodpile.mesh-qualification.v1'
            or report.get('solver_status') != 'NOT VERIFIED'
            or set(report.get('trials', {})) != set(WOODPILE_TRIALS[scope])):
        raise BuildControlError('Woodpile mesh report does not match the requested trials')
    if scope == WOODPILE_DENSE_SCOPE:
        if report.get('memory_mib') != WOODPILE_DENSE_MEMORY_MIB or report.get('seconds') != 600:
            raise BuildControlError('Dense woodpile report has a different requested budget')
        for trial in report['trials'].values():
            effective = trial.get('memory_limit_mib')
            if type(effective) is not int or not 0 <= effective <= WOODPILE_DENSE_MEMORY_MIB:
                raise BuildControlError('Dense woodpile report has no valid effective memory budget')
            if trial.get('status') == 'measured':
                peak = trial.get('peak_rss_bytes')
                elapsed = trial.get('elapsed_s')
                code = trial.get('exit_code')
                if (effective < 256 or type(peak) is not int or not 0 < peak <= effective << 20
                        or type(elapsed) not in (int, float) or not 0 < elapsed <= report['seconds']
                        or type(code) is not int or code != 0 or trial.get('violations') != []):
                    raise BuildControlError('Dense woodpile measurement failed its budget or geometry checks')
    return report


def _convergence_report(scope, stdout):
    prefix = b'WOODPILE_CONVERGENCE '
    rows = [line[len(prefix):] for line in stdout.splitlines() if line.startswith(prefix)]
    if len(rows) != 1:
        raise BuildControlError('Missing or duplicate native woodpile report')
    report = json.loads(rows[0])
    device = WOODPILE_CONVERGENCE[scope]
    trials = report.get('trials', {})
    passed = report.get('comparison', {}).get('passed')
    if (report.get('schema') != 'woodpile.convergence.v1' or report.get('device') != device
            or set(trials) != {'B', 'C1', 'C0.5', 'E'} or type(passed) is not bool
            or 'comparable' not in report.get('global_control', {})
            or (report['global_control']['comparable'] is not None
                and (type(report['global_control']['comparable']) is not bool
                     or any(trials[k].get('status') != 'measured' for k in ('B', 'E'))))
            or any(t.get('native', {}).get('device') != device for t in trials.values()
                   if t.get('status') == 'measured')
            or (passed and any(trials[k].get('status') != 'measured' for k in ('B', 'C1', 'C0.5')))):
        raise BuildControlError('Woodpile convergence report does not match the requested device or levels')
    return report


def _r3_report(scope, stdout):
    prefix = b'WOODPILE_R3 '
    rows = [line[len(prefix):] for line in stdout.splitlines() if line.startswith(prefix)]
    if len(rows) != 1:
        raise BuildControlError('Missing or duplicate R3 report')
    report = json.loads(rows[0])
    key = WOODPILE_R3[scope]
    response = key.endswith('-rf')
    field = .79 if response else (.2 if '-200mT-' in key else .8)
    angle = 0 if key.endswith('-0deg') else 45
    trial = report.get('trial', {})
    if (report.get('schema') != 'woodpile.reconstruction.v1' or report.get('scenario') != key
            or report.get('case') != ('R1' if key.startswith('R1-') else 'R2-both')
            or report.get('device') != 'cpu' or report.get('reproduction') != 'NOT VERIFIED'
            or report.get('response_requested') is not response or report.get('field_t') != field
            or report.get('angle_deg') != angle or report.get('seconds') != 600
            or not 0 <= report.get('memory_bytes', -1) <= 4096 << 20 or not trial.get('status')):
        raise BuildControlError('R3 measurement did not match the requested reconstruction')
    if trial['status'] == 'measured':
        if (trial.get('static_device', {}).get('engine') != 'fem_cpu_native'
                or not trial.get('static_run_id') or not 0 < trial.get('elapsed_s', 0) <= 600
                or not 0 < trial.get('peak_rss_bytes', 0) <= report['memory_bytes']
                or response != ('response' in trial)
                or (response and (not trial.get('response_run_id')
                    or trial['response_run_id'] == trial['static_run_id']
                    or trial.get('response_engine') != 'native_fem.frequency_domain.production_cpu'
                    or trial['response'].get('physical_validation') != 'NOT VERIFIED'
                    or trial['response'].get('frequency_hz') != 14.26e9))):
            raise BuildControlError('R3 measurement lacks a matching CPU run or exceeded its budget')
    return report


def _relaxation_architecture(receipt):
    target = receipt.get("build", {}).get("cuda_architectures")
    if not isinstance(target, str) or not re.fullmatch(r"[1-9][0-9]{1,2}-real", target):
        raise BuildControlError("Native relaxation checks require one resolved DEV CUDA architecture")
    return target


def _fmr_operators_passed(output):
    return all(output.splitlines().count(marker) == 1 for marker in (
        'PASS: FEM CPU driven response', 'PASS: FEM GPU driven response and Floquet Krylov',
    ))


def _relaxation_contracts_passed(output):
    lines = output.splitlines()
    return all(lines.count(marker) == 1 for marker in (
        "PASS: FEM relaxation source contract", "PASS: FEM relaxation energy derivative matrix",
        "PASS: fem_mesh_space_preparation_contract", "PASS: fem_plan_fields_contract",
        "PASS: fem_contract_validation", "PASS: fem_relaxation_operator_contract",
        "PASS: fem_bernstein_tangent_transfer_contract", "PASS: fem_bernstein_two_level_contract",
        "PASS: fem_bernstein_mixed_cycle_contract",
        "PASS: fem_stage_completion_contract", "PASS: fem_rk_explicit_contract",
        "PASS: fem_pgbb_sphere_chord_contract",
        "PASS: fem_ni_prism_pgbb_contract", "PASS: fem_ni_prism_poisson_probe",
    ))


STORAGE_TESTS = {
    'fullmag-session': (
        'writer::tests::terminal_observation_requires_released_writer_without_rewriting_owner',
        'docker_desktop_storage::tests::development_receipt_allows_large_packages_but_still_bounds_reads',
        'docker_desktop_storage::fem_library_tests::loaded_executable_mapping_matches_its_open_file',
        'docker_desktop_storage::fem_library_tests::restore_crash_and_gc_during_hash_require_a_stable_final_read',
        'docker_desktop_storage::fem_library_tests::no_retry_for_replaced_path_permission_change_tampering_or_remap',
        'docker_desktop_storage::fem_library_tests::initial_size_hash_mapping_and_execution_mode_must_match',
    ),
    'fullmag-runner': (
        'frequency_response::accepted_artifacts::output_publication_tests::'
        'publishes_auto_gpu_cudss_with_native_solver_provenance',
        'frequency_response::accepted_artifacts::output_publication_tests::'
        'open_cpu_labels_are_resolved_from_the_drive_without_replacing_phase',
        'frequency_response::accepted_artifacts::output_publication_tests::'
        'rejects_cudss_point_and_sweep_provenance_drift',
        'frequency_response::accepted_artifacts::output_publication_tests::'
        'rejects_cudss_diagnostic_count_and_residual_drift',
        'frequency_response::accepted_artifacts::output_publication_tests::'
        'rejects_gpu_moment_residual_when_auto_resolves_to_gpu',
        'frequency_response::accepted_artifacts::output_publication_tests::'
        'requires_periodic_pairs_and_budgets_their_publication',
        'frequency_response::accepted_artifacts::output_publication_tests::'
        'rejects_replaced_links_in_verified_native_reads',
        'frequency_response::accepted_artifacts::output_publication_tests::'
        'rejects_inconsistent_gpu_cudss_evidence_before_publication',
        'frequency_response::accepted_artifacts::output_publication_tests::'
        'accepts_gpu_cudss_auto_pbc_and_relaxed_equilibrium_while_rejecting_gpu_to_cpu_fallback',
    ),
    'fullmag-api': (
        'entry::tests::terminal_pool_fence_requires_durable_host_inventory_release',
        'entry::tests::terminal_pool_fence_rejects_missing_generation_and_membership_changes',
        'development_accepted_restore::terminal_observation::tests::'
        'private_input_rejects_unknown_and_incomplete_controls',
        'development_accepted_restore::terminal_observation::tests::'
        'process_receipt_allows_only_supported_optional_annotation_shapes',
        'development_accepted_restore::terminal_observation::tests::'
        'historical_terminal_observation_annotation_accepts_producer_cas_bindings',
        'development_accepted_restore::terminal_observation::tests::'
        'historical_compute_terminal_observation_annotation_accepts_producer_cas_bindings',
        'development_accepted_restore::terminal_observation::tests::'
        'historical_terminal_observation_annotation_rejects_partial_tampered_and_foreign_pins',
        'accepted_study_worker::fdm_gpu_charge::tests::'
        'fdm_gpu_charge_rejects_unverified_publication_and_retries_incomplete_staging',
        'worker_startup_gate::tests::runtime_children_reject_mixed_source_capsules',
        'development_accepted_restore::tests::target_build_identity_is_the_compiled_commit_and_snapshot',
        'router_v2::handlers::data::fields::tests::fdm_gpu_charge_zarr_resolves_saved_fields_after_solve',
        'router_v2::handlers::data::fields::tests::fdm_gpu_charge_zarr_rejects_mismatched_metadata_or_payload',
        'live_accepted_execution::tests::fdm_gpu_charge_defaults_preserve_authored_outputs',
        'accepted_study_worker::completion_receipt_tests::fdm_gpu_charge_receipt_reopens_without_magnetic_steps',
        'accepted_study_worker::fdm_gpu_charge::tests::fdm_gpu_charge_publishes_only_solver_artifacts',
    ),
}


def _check_timeout(scope, command):
    if scope in ('woodpile-relaxation-contracts', FMR_OPERATOR_SCOPE):
        return 2 * 60 * 60
    if scope in WOODPILE_TRIALS:
        return 600 * len(WOODPILE_TRIALS[scope]) + 120
    if scope in WOODPILE_R3:
        return 600 + 120
    if scope in WOODPILE_CONVERGENCE:
        return 4 * 600 + 120
    # The private test target must compile the API and both native solver
    # paths. A cold link can outlive a short source-test observation.
    if (scope in ('static-field-probes', 'microlab-runner-contracts', 'storage-integrity', 'fmr-sweep-contracts', FMR_NATIVE_SCOPE,
                  'woodpile-rust-contracts', 'woodpile-ledger-contracts',
                  'woodpile-quadratic-geometry-rust', FEM_LAGRANGE_CPU_SCOPE) and '/root/.cargo/bin/cargo' in command):
        return 2 * 60 * 60
    return 30 * 60


def _run_guest(operation, backend, cargo_home, command, timeout):
    nonce = uuid4().hex
    operation['daemon_pending'] = True
    result = docker_capture('exec', '-e', 'CARGO_HOME=' + cargo_home, backend,
                            '/bin/sh', '-c', EXIT_WITNESS, 'qa', nonce,
                            '/usr/local/bin/python3', '-B', '-c', CHECK_SCRIPT, *command,
                            allow_failure=True, timeout=timeout)
    marker = f"\nFULLMAG_QA_EXIT={nonce}:{result.returncode}\n".encode()
    if not result.stderr.endswith(marker):
        raise ControlOutcomeUnknown("Backend QA client lost its guest exit record")
    result.stderr = result.stderr[:-len(marker)]
    operation['daemon_pending'] = False
    operation['receipt'].setdefault('confirmed_guest_exits', []).append(result.returncode)
    return result


def run(control, selected: Path, identity, *, scope="authoring-contracts", layout=None) -> int:
    commands = {
        **WOODPILE_COMMANDS,
        "bdmm-contracts": (
            ('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src:/opt/fullmag/package',
             'PYTHONDONTWRITEBYTECODE=1', '/usr/local/bin/python3', '-B', '-m', 'unittest', 'discover',
             '-s', '/opt/fullmag/source/examples/validation', '-p', 'check_bdmm_native.py', '-v'),
            ('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src:/opt/fullmag/package',
             'PYTHONDONTWRITEBYTECODE=1', '/usr/local/bin/python3', '-B', '-m', 'unittest', 'discover',
             '-s', '/opt/fullmag/source/examples/validation', '-p', 'check_bdmm_fem_contract.py', '-v'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-ir', '--test', 'bdmm_contract', '--', '--test-threads=1'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             'FULLMAG_FDM_LIB_DIR=/opt/fullmag/package/lib',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-plan', '-p', 'fullmag-runner', '-p', 'fullmag-application',
             '-p', 'fullmag-authoring', '--lib', 'bdmm', '--', '--test-threads=1'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             'FULLMAG_FDM_LIB_DIR=/opt/fullmag/package/lib',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-api', '--bin', 'fullmag-api-accepted-worker',
             'bdmm', '--', '--test-threads=1'),
        ),
        "static-field-probes": _static_probe_tests(),
        "authoring-contracts": (
            COMMAND,
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-application', '--lib', 'script_imported_run'),
        ),
        "magnetoelastic-native-contracts": (
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             'FULLMAG_FDM_LIB_DIR=/opt/fullmag/package/lib',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev', '-p',
             'fullmag-fdm-sys', '--lib', '--', '--test-threads=1', '--exact', '--nocapture',
             'tests::adaptive_attempt_v1_is_a_fixed_batched_trace_record',
             'tests::adaptive_batch_step_v1_has_stable_layout_and_ffi_symbol'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             'FULLMAG_REQUIRE_CUDA_TESTS=1',
             'FULLMAG_FDM_LIB_DIR=/opt/fullmag/package/lib', 'FULLMAG_FEM_LIB_DIR=/opt/fullmag/package/lib',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev', '-p',
             'fullmag-runner', '--features', 'cuda,fem-gpu', '--lib', '--', '--test-threads=1',
             '--exact', '--nocapture',
             'native_fem::magnetoelastic_abl_contract_tests::magnetoelastic_abl_preserves_profile_ramp_frame_owner_and_rejects_unsupported_masks',
             'schedules::tests::finite_strain_steps_include_short_durations_and_partial_endpoints',
             'schedules::tests::mechanical_field_clock_rejects_early_samples_on_resumed_runs',
             'schedules::tests::coupled_fdm_segment_preserves_clipped_steps_and_the_restored_cursor',
             'schedules::tests::coupled_fdm_long_fixed_grid_ends_on_the_requested_update',
             'schedules::tests::coupled_fdm_long_periodic_grid_keeps_the_stage_origin',
             'schedules::tests::coupled_fdm_clock_retains_short_deadlines_and_rejects_early_fields',
             'schedules::tests::coupled_fdm_step_never_grows_or_skips_a_short_interval_on_retry',
             'schedules::tests::coupled_fdm_roundoff_applies_only_to_an_accepted_advance',
             'table_autosave::tests::coupled_fdm_table_does_not_consume_a_short_deadline_at_initialization',
             'table_autosave::tests::coupled_fdm_table_keeps_its_phase_after_a_late_first_sample',
             'table_autosave::tests::coupled_fdm_table_uses_the_absolute_initial_time_as_its_origin',
             'schedules::tests::coupled_fdm_outputs_follow_their_own_periods_after_coalescing',
             'artifacts::tests::coupled_fdm_counts_advances_instead_of_sampled_rows',
             'artifacts::tests::fem_torque_confirmation_does_not_count_as_an_advance',
             'fem::relax::finalize::tests::terminal_confirmation_preserves_the_accepted_minimizer_row',
             'table_autosave::tests::table_store_appends_initial_periodic_and_final_accepted_steps',
             'artifact_pipeline::tests::fem_minimizer_publishes_one_scalar_per_state_including_initial_equilibrium',
             'dispatch::tests::native_fem_direct_minimizer_execute_fem_forwards_initial_torque_completion',
             'dispatch::tests::native_fem_direct_minimizer_execute_fem_forwards_backend_completion',
             'native_fem::tests::static_field_probe_native_fem_agrees_on_both_devices_without_certifying_equilibrium',
             'fdm::cpu::multilayer_reference::tests::coupled_fdm_multilayer_aligns_scalar_magnetic_and_mechanical_clocks',
             'fdm::cpu::multilayer_reference::tests::coupled_fdm_multilayer_prescribed_strain_does_not_skip_the_periodic_field',
             'fdm::cpu::multilayer_reference::tests::coupled_fdm_frozen_magnets_do_not_skip_the_multilayer_mechanical_clock',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_loaded_relaxation_publishes_initial_and_accepted_fields_on_cpu',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_cpu_unbounded_relaxation_respects_the_step_limit',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_clock_also_preserves_the_pure_elastic_step_and_terminal_snapshot',
             'fdm::cpu::reference::tests::coupled_adaptive_controller_fails_closed_and_makes_progress',
             'fdm::gpu::cuda::execute::adaptive_batch_tests::initial_scalar_consumes_t0_schedule_before_adaptive_batching',
             'fdm::gpu::cuda::execute::adaptive_batch_tests::prescribed_adaptive_batch_respects_short_output_intervals',
             'fdm::gpu::cuda::execute::adaptive_batch_tests::mechanical_batch_keeps_the_native_clock_between_observations',
             'fdm::gpu::cuda::execute::adaptive_batch_tests::mechanical_batch_caps_launches_at_the_estimated_work_to_the_boundary',
             'fdm::gpu::cuda::execute::adaptive_batch_tests::prescribed_strain_keeps_subattosecond_drive_edges',
             'fdm::gpu::cuda::execute::adaptive_batch_tests::mechanical_cuda_rejects_unrepresentable_time_and_retains_cylinder_edges',
             'fdm::gpu::cuda::native::tests::prescribed_pulse_commits_the_full_rotation_on_cuda',
             'fdm::gpu::cuda::native::tests::quasistatic_cuda_load_work_matches_twice_the_equilibrium_strain_energy',
             'fdm::gpu::cuda::native::tests::quasistatic_cuda_trial_uses_electric_enthalpy_and_separate_charge_work',
             'fdm::gpu::cuda::native::tests::coupled_cuda_rolls_back_motion_when_final_statistics_fail',
             'fdm::gpu::cuda::native::tests::prescribed_cuda_replaces_an_already_observed_initial_field',
             'fdm::gpu::cuda::native::tests::prescribed_cuda_does_not_apply_current_one_ulp_early',
             'fdm::gpu::cuda::native::tests::prescribed_rk45_stage_end_keeps_policy_and_committed_prefix_on_cuda',
             'fdm::gpu::cuda::execute::adaptive_batch_tests::batch_stops_at_earliest_future_output_boundary',
             'fdm::gpu::cuda::execute::adaptive_batch_tests::batch_without_outputs_targets_stage_end',
             'fdm::gpu::cuda::execute::adaptive_batch_tests::due_output_forces_one_accepted_step_before_observation',
             'fdm::gpu::cuda::execute::adaptive_batch_tests::accepted_step_autosave_cadence_disables_batching_but_time_only_streams_do_not',
             'fdm::gpu::cuda::artifacts::tests::cuda_field_ledger_deduplicates_both_schedule_orders_and_keeps_terminal_clock',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_prescribed_strain_keeps_the_first_deadline_and_the_terminal_state',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_prescribed_strain_checks_progress_before_rounding_the_last_step',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_prescribed_strain_respects_adaptive_endpoint_policy',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_prescribed_strain_separates_drive_edges_from_sampling_periods',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_regional_pulse_delivers_the_full_spin_rotation',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_direct_torques_advance_the_lattice_coupled_spin',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_prescribed_strain_tracks_the_current_window',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_rounded_difference_keeps_the_authored_pulse_edges',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_cylinder_pulse_delivers_the_full_spin_rotation',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_prescribed_strain_observes_cylinder_pulse_edges',
             'fdm::cpu::reference::tests::mixed_prescribed_energy_fields_keep_each_initial_scheduled_and_terminal_state',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_cpu_steps_and_saves_when_horizon_equals_dt_below_old_tolerance',
             'fdm::cpu::reference::coupled_clock_tests::coupled_fdm_cpu_advances_a_partial_final_interval_below_old_tolerance',
             'dispatch::tests::native_fem_direct_minimizer_records_initial_field_snapshots_before_relaxation',
             'dispatch::tests::native_fem_stage_autosave_initial_table_is_t0_only_and_skips_direct_minimizer',
             'frames_index::tests::json_record_waits_for_pending_native_zarr_and_resumes_after_flush',
             'artifact_pipeline::tests::regular_zarr_metadata_batches_samples_and_publishes_frame_index_after_shapes',
             'artifact_pipeline::tests::zarr_field_sample_indexes_survive_interleaved_buffer_flushes',
             'artifact_pipeline::tests::duplicate_mechanical_initial_field_does_not_consume_the_next_deadline',
             'artifact_pipeline::tests::coupled_cpu_relaxation_samples_only_accepted_states_and_uses_loaded_plateau',
             'artifact_pipeline::tests::accepted_step_field_policy_samples_step_zero_and_forces_one_terminal_sample',
             'artifact_pipeline::tests::accepted_step_table_cadence_is_detected_without_field_schedules',
             'fdm::gpu::cuda::multilayer::multilayer_bb::tests::terminal_field_reuses_an_accepted_autosave_at_the_same_step',
             'fdm::gpu::cuda::multilayer::multilayer_bb::tests::terminal_field_at_same_time_as_initial_is_retained_when_accepted_step_changed',
             'fdm::gpu::cuda::multilayer::multilayer_bb::tests::m_only_capture_requires_union_of_live_and_artifact_demands',
             'artifact_pipeline::tests::cuda_direct_minimizers_save_each_due_field_at_the_accepted_step',
             'fdm::gpu::cuda::direct_minimizer::tests::cuda_nonlinear_cg_converges_and_gates_live_magnetization_cadence',
             'fdm::gpu::cuda::direct_minimizer::tests::nonlinear_cg_hot_loop_avoids_copy_m_on_trials_and_gates_live_magnetization',
             'artifact_pipeline::tests::field_autosave_filters_on_the_producer_clock_and_publishes_physical_time'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             'FULLMAG_FDM_LIB_DIR=/opt/fullmag/package/lib', 'FULLMAG_FEM_LIB_DIR=/opt/fullmag/package/lib',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev', '-p',
             'fullmag-cli', '--features', 'cuda,fem-gpu', '--bin', 'fullmag', '--',
             '--test-threads=1', '--exact', '--nocapture',
             'tests::magnetoelastic_preflight_defers_field_and_torque_to_the_solver',
             'tests::native_mixed_fem_initial_diagnostic_does_not_use_legacy_tet_only_topology',
             'tests::tetrahedral_fem_initial_diagnostic_keeps_numeric_observables',
             'tests::diagnose_initial_fdm_plan_warns_for_uniform_exchange_only_state',
             'tests::diagnose_initial_fdm_plan_warns_for_overdamped_relax_with_zero_alpha'),
        ),
        "magnetoelastic-contracts": tuple(
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', package, '--lib', '--', *filters)
            for package, filters in (
                ('fullmag-authoring', ('mechanical_constraints_drives_and_interfaces',
                                       'scene_mechanics_survive_builder', 'magnetoelastic')),
                ('fullmag-engine', ('elastic_pk1_snapshot_tests', 'magnetoelastic::tests', 'magnetoelastic_abl',
                                    'normal_dashpot_tests', 'split_traction_tests',
                                    'quasistatic_source_work_tests', 'load_potential_tests',
                                    'linear_ghost_variational_work_tests')),
                ('fullmag-plan', ('magnetoelastic', 'explicit_stage_mechanics_none')),
                ('fullmag-quantities', ('magnetoelastic',)),
                ('fullmag-runner', ('finite_strain', 'green_lagrange', 'coupled_fdm', 'table_store_',
                                    'coupled_adaptive_controller', 'multilayer_all_frozen', 'mixed_prescribed_energy_fields',
                                    'native_fem_direct_minimizer_records_initial_field_snapshots_before_relaxation',
                                    'native_fem_stage_autosave_initial_table_is_t0_only_and_skips_direct_minimizer',
                                    'frames_index::tests', 'regular_zarr_metadata_batches_samples',
                                    'zarr_field_sample_indexes_survive_interleaved_buffer_flushes',
                                    'accepted_fdm_step_checkpoint_resumes_exactly_after_process_death',
                                    'mechanical_field_clock', 'field_autosave_filters_on_the_producer_clock',
                                    'coupled_cpu_relaxation_samples_only_accepted_states', 'accepted_step_field_policy_samples')),
            )
        ),
        "time-expression-contracts": (
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-expr', '--test', 'expr_tests'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-ir', '--lib', 'time_expression'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-plan', '--lib', 'time_expression'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-engine', '--lib', 'time_expression_tests'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-runner', '--lib', 'time_expression_events_remain_absolute_and_are_not_coalesced'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-api', '--bin', 'fullmag-api-accepted-worker', 'accepted_fdm_precision_tests'),
            ('/usr/bin/env', 'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src',
             '/usr/local/bin/python3', '-B', '-m', 'unittest', 'discover',
             '-s', '/opt/fullmag/source/packages/fullmag-py/tests',
             '-p', 'test_stno_spin_torque.py', '-v'),
            ('/usr/bin/env', 'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src',
             '/usr/local/bin/python3', '-B', '-m', 'unittest', 'discover',
             '-s', '/opt/fullmag/source/packages/fullmag-py/tests',
             '-p', 'test_spin_transport_runtime_roundtrip.py', '-v'),
            ('/usr/bin/env', 'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src',
             '/usr/local/bin/python3', '-B', '-m', 'unittest', 'discover',
             '-s', '/opt/fullmag/source/packages/fullmag-py/tests',
             '-p', 'test_fdm_ui_roundtrip.py', '-k',
             'scene_ui_round_trip_keeps_exchange_only_time_dependent_stt', '-v'),
        ),
        "fdm-cuda-prescribed-mel": (
            ('/usr/bin/env', 'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src:/opt/fullmag/package',
             'PYTHONDONTWRITEBYTECODE=1', 'FULLMAG_BIN=/opt/fullmag/package/bin/fullmag-bin',
             'FULLMAG_ARTIFACT_FIELD_STORAGE=json', 'FULLMAG_FDM_LIB_DIR=/opt/fullmag/package/lib',
             '/usr/local/bin/python3', '-B', '/opt/fullmag/source/scripts/check_fdm_cuda_prescribed_mel.py'),
        ),
        "fdm-cuda-relax-stop": (
            ('nvidia-smi', '--query-gpu=index,name,uuid,compute_cap', '--format=csv,noheader'),
            ('/usr/bin/env', 'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src:/opt/fullmag/package',
             'PYTHONDONTWRITEBYTECODE=1', 'FULLMAG_BIN=/opt/fullmag/package/bin/fullmag-bin',
             'FULLMAG_FDM_LIB_DIR=/opt/fullmag/package/lib',
             '/usr/local/bin/python3', '-B',
             '/opt/fullmag/source/examples/validation/fdm_gpu_relax_stop_independence.py'),
        ),
        "fdm-cuda-single-layer": (
            ('nvidia-smi', '--query-gpu=index,name,uuid,compute_cap', '--format=csv,noheader'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             'FULLMAG_FDM_LIB_DIR=/opt/fullmag/package/lib', 'FULLMAG_REQUIRE_CUDA_TESTS=1',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev', '-p',
             'fullmag-runner', '--features', 'cuda', '--lib', '--', '--test-threads=1', '--exact', '--nocapture',
             'fdm::gpu::cuda::native::tests::native_fdm_periodic_truncated_demag_matches_cpu_reference_when_cuda_is_available',
             'fdm::gpu::cuda::artifacts::tests::terminal_preview_resolves_regional_drive_without_native_observable',
             'fdm::gpu::cuda::native::tests::native_fdm_without_async_preview_pool_preserves_field_snapshots_when_cuda_is_available'),
        ),
        "gpu-temperature-contracts": (
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-runtime-control', '--lib', 'gpu_temperature'),
        ),
        "material-library-python-contracts": (
            ('/usr/bin/env', 'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src',
             '/usr/local/bin/python3', '-B', '-m', 'unittest', 'discover',
             '-s', '/opt/fullmag/source/packages/fullmag-py/tests',
             '-p', 'test_material_assets_roundtrip.py', '-v'),
        ),
        "material-library-contracts": (
            ('/usr/bin/env', 'CARGO_BUILD_JOBS=1', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-api', '--bin', 'fullmag-api', 'material_library'),
        ),
        # Source-only tests keep native solver/runtime packages untouched.
        # Disable debug output and incremental duplication in this private target.
        "magnetic-textures-contracts": tuple(
            # The session fixtures own their temporary stores. Never resolve
            # their accepted runs through the development service or its state.
            ('/usr/bin/env', '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG', '-u', 'FULLMAG_STATE_ROOT',
             '-u', 'FULLMAG_SESSION_STORAGE_PROFILE', '-u', 'FULLMAG_RUNS_ROOT',
             'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src:/opt/fullmag/package',
             'CARGO_INCREMENTAL=0',
             'CARGO_PROFILE_BACKEND_DEV_DEBUG=0', 'CARGO_PROFILE_BACKEND_DEV_OPT_LEVEL=0',
             'CARGO_BUILD_JOBS=6', 'RUST_MIN_STACK=16777216',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev', *target)
            for target in (
                ('-p', 'fullmag-api', '--bin', 'fullmag-api', '--bin', 'fullmag-api-accepted-worker',
                 'texture', '--', '--test-threads=2'),
                ('-p', 'fullmag-api', '--bin', 'fullmag-api',
                 'session_scope', '--', '--test-threads=2'),
                # Exercise the same source discovery path and latency budget as bootstrap-rust.
                ('-p', 'fullmag-api', '--bin', 'fullmag-api',
                 'router_v2::handlers::analysis::sessionless_data::tests::', '--', '--test-threads=1'),
                ('-p', 'fullmag-runner', '--test', 'texture_monitor_stream', '--test', 'texture_support'),
                ('-p', 'fullmag-runner', '--lib', '--', 'live_field_cadence::tests',
                 'native_cuda_scalar_output_boundary_reduces_m_before_recording',
                 'fdm_texture_layout_preserves_magnetic_owner_mask_and_periodicity',
                 'stage_field_uses_current_fdm_layout_without_replacing_other_provenance',
                 'fixed_step_endpoint_roundoff',
                 'texture_initial_snapshot_requires_a_due_time_evolution_and_excludes_probes',
                 'fully_frozen_time_evolution_still_publishes_the_initial_live_state',
                 'llg_initial_texture_capture_does_not_require_display_fields', 'fixed_fem_clock_',
                 'llg_texture_capture_uses_physical_time_and_synchronous_magnetization'),
                ('-p', 'fullmag-application', '--lib', 'texture_monitor'),
                ('-p', 'fullmag-session', '--lib', 'snapshot'),
                ('-p', 'fullmag-authoring', '--lib', 'texture_monitors_survive_scene_and_builder_overrides'),
                ('-p', 'fullmag-ir', '--lib', 'texture_monitor'),
                ('-p', 'fullmag-plan', '--test', 'texture_monitor'),
                ('-p', 'fullmag-plan', '--lib', '--', 'texture_stage_matches_only_its_verified_script_execution',
                 'texture_probe_drives_the_certified_object_even_without_region_markers'),
                ('-p', 'fullmag-api', '--bin', 'fullmag-api', '--',
                 '--test-threads=2', 'topological_charge', 'skyrmion_trajectory', 'core_tracking',
                 'asyncapi_document_matches_realtime_rust_schema_names'),
            )
        ),
        "live-observation-contracts": (
            ('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE', 'CARGO_INCREMENTAL=0',
             'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-runtime-control', '--lib',
             'prepare_and_start_rehydration_refuse_completion_changed_after_publication'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0',
             'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-api', '--bin', 'fullmag-api-accepted-worker',
             'accepted_live_layout_tests'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0',
             'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-api', '--bin', 'fullmag-api', 'live_view_continuity'),
        ),
        "storage-integrity": (
            ('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE', '-u', 'FULLMAG_SHARED_BACKEND_STORE',
             '-u', 'FULLMAG_PRIVATE_GROUP_STORAGE', 'PYTHONPATH=/opt/fullmag/source/scripts',
             '/usr/local/bin/python3', '-B', '-m', 'unittest', 'test_docker_disk_budget',
             'test_backend_shared_store', 'test_backend_auto_maintenance', 'test_backend_package_metrics',
             'test_backend_package_trial',
             'test_docker_backend_dev.BackendPackageTests.test_make_default_and_direct_install_roots_are_distinct'),
            *(('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE', '-u', 'FULLMAG_RUNTIME_SERVICE_CONFIG',
               'FULLMAG_FDM_LIB_DIR=/opt/fullmag/package/lib', 'CARGO_INCREMENTAL=0',
               'CARGO_PROFILE_BACKEND_DEV_DEBUG=0', '/root/.cargo/bin/cargo', 'test', '--locked',
               '--profile', 'backend-dev', '-j1', '-p', crate, *target,
               '--', '--test-threads=1', '--exact', *STORAGE_TESTS[crate])
              for crate, target in (
                  ('fullmag-session', ('--lib',)),
                  ('fullmag-runner', ('--lib',)),
                  ('fullmag-api', ('--bin', 'fullmag-api', '--bin', 'fullmag-api-accepted-worker',
                                   '--bin', 'fullmag-runtime-service')),
              )),
        ),
        "accepted-runtime-ownership-contracts": tuple(
            # These tests allocate private native SessionStores under TMPDIR.
            # The live service's /state mount profile belongs to user sessions.
            ('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE', 'CARGO_INCREMENTAL=0',
             'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev', *test)
            for test in (
                ('-p', 'fullmag-runtime-control', '--lib', 'store_retry_repeats_transient_enomem'),
                ('-p', 'fullmag-runtime-control', '--lib', 'closes_portable_solution_after_transient'),
                ('-p', 'fullmag-runtime-control', '--lib', 'missing_gpu_sample_does_not_change'),
                ('-p', 'fullmag-session', '--lib', 'durable_prestart_stop_fences'),
                ('-p', 'fullmag-session', '--lib', 'runtime_service::retained_'),
                ('-p', 'fullmag-session', '--lib', 'repository_path::tests::bounded_metadata_reader'),
                ('-p', 'fullmag-api', '--bin', 'fullmag-api-accepted-scheduler',
                 'transient_pre_spawn_read_releases_slot'),
                ('-p', 'fullmag-api', '--bin', 'fullmag-api-accepted-worker', 'gpu_launch_'),
            )
        ),
        "fem-response-worker-contracts": (
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-api', '--bin', 'fullmag-api-accepted-worker',
             'accepted_fem_frequency_response_worker::tests'),
        ),
        "fem-response-descriptor-contracts": (
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-runner', '--lib', 'accepted_input::tests'),
        ),
        "fem-response-preparer-contracts": (
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-api', '--bin', 'fullmag-api-accepted-fem-preparer',
             'accepted_fem_preparer::tests'),
        ),
        FMR_OPERATOR_SCOPE: WOODPILE_COMMANDS['woodpile-relaxation-contracts'],
        FMR_NATIVE_SCOPE: (
            ('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             'FULLMAG_FDM_LIB_DIR=/opt/fullmag/package/lib', 'FULLMAG_FEM_LIB_DIR=/opt/fullmag/package/lib',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '--jobs', '6', '--config', 'profile.backend-dev.package.fullmag-api.opt-level=0',
             '-p', 'fullmag-api', '--bin', 'fullmag-api', '--features', 'fem-native', '--',
             '--test-threads=1', '--exact', '--nocapture', FMR_NATIVE_CASE),
        ),
        FEM_LAGRANGE_CPU_SCOPE: (
            # Test outputs live in the private verification volume, outside the
            # operator's session storage and its managed ACL contract.
            ('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             'FULLMAG_FDM_LIB_DIR=/opt/fullmag/package/lib', 'FULLMAG_FEM_LIB_DIR=/opt/fullmag/package/lib',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-runner', '--features', 'fem-native', '--lib', '--',
             '--test-threads=1', '--exact', '--nocapture', *FEM_LAGRANGE_CPU_TESTS),
        ),
        "fem-response-input-contracts": (
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-runner', '--lib',
             'fem_frequency_response_'),
        ),
        "fem-response-preparation-contracts": (
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-runtime-control', '--lib',
             'accepted_frequency_response_preparation_binds_native_evidence_to_exact_run_problem_and_step'),
        ),
        "fem-response-codec-contracts": (
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-application', '--lib', 'study_frequency_response_artifact'),
        ),
        "fem-live-control-contracts": tuple(
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-runner', '--lib', name)
            for name in ('fem_live_control_tests',
                         'fdm_multilayer_interrupt_publishes_accepted_update_before_stop')
        ),
        "fem-preparation-contracts": (
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-api', '--bin', 'fullmag-api', 'imported_geometry_sources::tests'),
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0',
             'CARGO_PROFILE_BACKEND_DEV_DEBUG=0', '/usr/bin/timeout', '--kill-after=5', '60',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-api', '--bin', 'fullmag-api',
             'script::tests::accepted_fem_preparation_resolves_imported_asset_from_source_root',
             '--', '--exact', '--nocapture'),
        ),
        "stl-classification-contracts": (
            ('/usr/bin/env', 'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src',
             '/usr/local/bin/python3', '-B', '-m', 'unittest', 'discover',
             '-s', '/opt/fullmag/source/packages/fullmag-py/tests',
             '-p', 'test_stl_shell_domains.py', '-v'),
            ('/usr/bin/env', 'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src',
             '/usr/local/bin/python3', '-B', '-m', 'unittest', 'discover',
             '-s', '/opt/fullmag/source/packages/fullmag-py/tests',
             '-p', 'test_frozen_boundary_stl_export.py', '-v'),
        ),
        "stl-meshing-contracts": tuple(
            ('/usr/bin/env', 'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src',
             '/usr/local/bin/python3', '-B', '-m', 'unittest', 'discover',
             '-s', '/opt/fullmag/source/packages/fullmag-py/tests', '-p', module, '-v')
            for module in ('test_meshing.py', 'test_stl_shell_domains.py',
                           'test_frozen_boundary_stl_export.py')
        ),
        "analyze-model-contracts": (
            ('/usr/bin/env', 'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-analytical-models', '--lib', '--features', 'openapi', '--', '--test-threads=1'),
            ('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             'PYTHONPATH=/opt/fullmag/source/packages/fullmag-py/src:/opt/fullmag/package',
             '/usr/local/bin/python3', '-B', '/opt/fullmag/source/scripts/check_analyze_models.py'),
        ),
        "fmr-sweep-contracts": tuple(
            ('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             'CARGO_BUILD_JOBS=6', 'RUST_MIN_STACK=16777216',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '--config', 'profile.backend-dev.package.fullmag-api.opt-level=0',
             *target, '--', '--test-threads=1')
            for target in (
                ('-p', 'fullmag-plan', '--test', 'sweep_dag_lowering'),
                ('-p', 'fullmag-plan', '--lib', 'frequency_response_provenance_tests::'),
                ('-p', 'fullmag-runner', '--lib', 'fem::eigen_equilibrium_contract::producer_provenance_tests::'),
                ('-p', 'fullmag-runner', '--lib', 'frequency_response::tests::frequency_response_manifest_'),
                ('-p', 'fullmag-api', '--bin', 'fullmag-api', 'microlab::'),
                ('-p', 'fullmag-api', '--bin', 'fullmag-api', 'accepted_relax_equilibrium::'),
                ('-p', 'fullmag-api', '--bin', 'fullmag-api', 'recovered_modal_publication::tests::'),
                ('-p', 'fullmag-api', '--bin', 'fullmag-api', 'results::generation_snapshot_tests::'),
                ('-p', 'fullmag-api', '--bin', 'fullmag-api', 'sessions::fmr_study::'),
                ('-p', 'fullmag-application', '--lib', 'fmr_map_'),
                ('-p', 'fullmag-runtime-control', '--lib', 'process_environment::'),
                ('-p', 'fullmag-api', '--test', 'microlab_study_dag_orchestrator'),
            )
        ),
        "microlab-runner-contracts": (
            # Artifact and checkpoint fixtures live under private TMPDIR. They
            # do not inherit the ACL of the live service's /state bind.
            ('/usr/bin/env', '-u', 'FULLMAG_SESSION_STORAGE_PROFILE',
             'CARGO_INCREMENTAL=0', 'CARGO_PROFILE_BACKEND_DEV_DEBUG=0',
             '/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-api', '--bin', 'fullmag-api', 'microlab::',
             '--', '--test-threads=1'),
        ),
        "stl-api-contracts": tuple(
            ('/root/.cargo/bin/cargo', 'test', '--locked', '--profile', 'backend-dev',
             '-p', 'fullmag-api', '--bin', 'fullmag-api', name)
            for name in ('imported_geometry_sources::tests',
                         'model::imported_surface::tests', 'stl', 'authoring_open_tests')
        ),
    }[scope]
    selector, document = codegen._running_service(control.project, 'backend', identity, selected)
    backend = document.get('Id', '')
    if not re.fullmatch('[0-9a-f]{64}', backend) or selector not in (backend[:12], backend):
        raise BuildControlError('Authoring backend identity changed during inspection')
    diagnostic = None
    if document.get('State', {}).get('Health', {}).get('Status') != 'healthy':
        if scope not in ('material-library-contracts', 'material-library-python-contracts', 'gpu-temperature-contracts'):
            raise BuildControlError('Authoring checks require a healthy selected backend')
        from docker_diagnostic_source_checks import admit_diagnostic_source_checks
        diagnostic = admit_diagnostic_source_checks(backend, document, control.volume)
    admit_backend_mounts(document, control)
    cargo_home = admit_cargo_home(document, layout or {})
    probes = scope == 'static-field-probes'
    source_options = dict(static_probes=probes, bdmm=scope == 'bdmm-contracts',
                          woodpile=scope in WOODPILE_COMMANDS, prescribed_mel=scope == 'fdm-cuda-prescribed-mel',
                          relax_stop=scope == 'fdm-cuda-relax-stop')
    if scope == "storage-integrity":
        source_options["storage_integrity"] = True
    models = scope == 'analyze-model-contracts'
    if models:
        source_options['models'] = True
    if scope == FMR_OPERATOR_SCOPE:
        source_options['fmr'] = True
    before = _source_hashes(selected, **source_options)
    inputs = {'scope': scope, 'container_id': backend[:12], 'backend_container_id': backend, 'cargo_home': cargo_home,
              'qa_target': QA_TARGET, 'controller_sha256': hashlib.sha256(CHECK_SCRIPT.encode()).hexdigest(),
              'image_id': document['Image'], 'source_hashes': before,
              'commands': [list(command) for command in commands],
              'diagnostic_source_admission': diagnostic, 'runtime_qualification': 'NOT VERIFIED'}
    if models:
        inputs['api_package'] = _analyze_package(backend, selected)
    requires_fem = (probes or scope in ('magnetoelastic-native-contracts', 'woodpile-relaxation-contracts', FMR_OPERATOR_SCOPE)
                    or scope == 'woodpile-quadratic-geometry-rust'
                    or scope in WOODPILE_CONVERGENCE or scope in WOODPILE_R3)
    native_cpu = scope in (FEM_LAGRANGE_CPU_SCOPE, FMR_NATIVE_SCOPE)
    native_checks = requires_fem or scope in ('fdm-cuda-single-layer', 'fdm-cuda-relax-stop', 'fdm-cuda-prescribed-mel') or native_cpu
    package_key = 'native_cpu_package' if native_cpu else 'fdm_cuda_package'
    if native_checks:
        inputs[package_key] = _fdm_cuda_build(backend, selected, include_fem=requires_fem or native_cpu)
    if scope == FMR_NATIVE_SCOPE:
        # The test runner produces a real Relax certificate. Use the same
        # verified source identity as the linked native libraries.
        package = inputs[package_key]
        command, = commands
        cargo = command.index('/root/.cargo/bin/cargo')
        commands = ((*command[:cargo],
                     'FULLMAG_SOURCE_GIT_COMMIT=' + package['commit'],
                     'FULLMAG_SOURCE_WORKTREE_STATE=clean',
                     'FULLMAG_SOURCE_SNAPSHOT_SHA256=' + package['snapshot'],
                     *command[cargo:]),)
        inputs['commands'] = [list(commands[0])]
    if scope == 'fdm-cuda-relax-stop':
        receipt, _, receipt_sha, _ = codegen._backend_documents(backend)
        if receipt_sha != inputs['fdm_cuda_package']['package_receipt_sha256']:
            raise BuildControlError('Native package changed before relaxation verification')
        inputs['cuda_architectures'] = _relaxation_architecture(receipt)
    if scope in ('fdm-cuda-relax-stop', 'fdm-cuda-prescribed-mel'):
        inputs['cli_sha256'] = _published_cli_binding(backend)
    if scope in ('woodpile-relaxation-contracts', FMR_OPERATOR_SCOPE):
        receipt, _, receipt_sha, _ = codegen._backend_documents(backend)
        package = inputs['fdm_cuda_package']
        if receipt_sha != package['package_receipt_sha256']:
            raise BuildControlError('Native package changed before relaxation verification')
        arch = _relaxation_architecture(receipt)
        inputs['cuda_architectures'] = arch
        suite_args = ('fmr',) if scope == FMR_OPERATOR_SCOPE else ()
        commands = ((*commands[0], package['snapshot'], arch, *suite_args),)
        inputs['commands'] = [list(commands[0])]
    with control.operation('verification', inputs) as operation:
        root = operation['root']
        qualification = {
            'analyze-model-contracts': 'Analytical Rust models and Python extension parity with the same API build',
            'fdm-cuda-prescribed-mel': 'FDM CUDA prescribed-strain field and energy snapshots',
            'fdm-cuda-single-layer': 'single-layer FDM CUDA device regressions',
            'fdm-cuda-relax-stop': 'FDM CUDA relaxation stopping criteria, five lanes and six controls',
            'magnetoelastic-native-contracts': 'Mechanical clocks, output cadence and FEM absorber descriptors with the matching native package',
            'static-field-probes': 'static field observations on native FDM and FEM',
            'woodpile-relaxation-contracts': 'Isolated checks of FEM relaxation, energy, operators, magnetic spaces and stage completion',
            FMR_OPERATOR_SCOPE: 'FEM CPU and CUDA driven response, cuDSS and device Krylov Floquet projection',
            FMR_NATIVE_SCOPE: 'Native FEM P1 CPU, two Relax visits and four driven bands in 1-4 GHz',
            FEM_LAGRANGE_CPU_SCOPE: 'Native CPU Lagrange P2 sweep and partial publication contracts',
        }.get(scope, 'source tests only')
        if scope in WOODPILE_TRIALS:
            qualification = 'Gmsh mesh measurements only, no solver execution'
        if scope in WOODPILE_CONVERGENCE:
            qualification = 'Native FEM exchange at t=0 on four coupon meshes, ' + WOODPILE_CONVERGENCE[scope]
        if scope in WOODPILE_R3:
            qualification = 'Bounded CPU reconstruction only, no publication reproduction: ' + WOODPILE_R3[scope]
        admission = ()
        if scope == 'microlab-runner-contracts' and sys.platform.startswith('linux') and not control.namespace:
            operation['receipt']['host_observer'] = microlab_observer()
            admission = ('--microlab-attempt', operation['receipt']['attempt'])
        operation['receipt'].update(inputs, state='running', qualification=qualification)
        control.write(root + '/receipt.json', operation['receipt'])
        outputs = []
        exit_code = 0
        harness_error = None
        for command in commands:
            result = _run_guest(operation, backend, cargo_home, (*admission, *command),
                                _check_timeout(scope, command))
            outputs.append((result.stdout, result.stderr))
            if result.returncode:
                exit_code = result.returncode
                if exit_code == 75 and b'backend build lock is busy' in result.stderr:
                    operation['receipt']['error'] = 'Backend build lock busy before command, retry after package maintenance'
                    operation['receipt']['blocked_command_index'] = len(outputs) - 1
                break
            if scope == 'fdm-cuda-prescribed-mel':
                from check_fdm_cuda_prescribed_mel import validate_report
                try:
                    operation['receipt']['prescribed_mel_report'] = validate_report(result.stdout)
                except (ValueError, TypeError) as error:
                    harness_error = str(error)
                    break
            if scope == 'fdm-cuda-relax-stop':
                try:
                    if command[0] == 'nvidia-smi':
                        operation['receipt']['gpu'] = _relax_stop_gpu(result.stdout, inputs['cuda_architectures'])
                    else:
                        operation['receipt']['cases'] = _relax_stop_report(result.stdout)
                except (BuildControlError, UnicodeError, csv.Error) as error:
                    harness_error = str(error)
                    break
            output = result.stdout.decode('utf-8', 'replace')
            if ('/root/.cargo/bin/cargo' in command
                    and ('test result: ok.' not in output or 'running 0 tests' in output)):
                harness_error = 'Selected Rust test harness did not execute tests'
                break
            if scope == 'storage-integrity' and '/root/.cargo/bin/cargo' in command:
                names = STORAGE_TESTS[command[command.index('-p') + 1]]
                passed = set(output.splitlines())
                if any(f'test {name} ... ok' not in passed for name in names):
                    harness_error = 'Required storage integrity regressions did not all execute and pass'
                    break
            if models and command[-1].endswith('/check_analyze_models.py'):
                diagnostic_log = result.stderr.decode('utf-8', 'replace').rstrip()
                if not re.search(r'(?m)^Ran [1-9][0-9]* tests in ', diagnostic_log) or not diagnostic_log.endswith('\nOK'):
                    harness_error = 'All analytical tests and live API parity must run without skips'
                    break
            if scope == FMR_OPERATOR_SCOPE and not _fmr_operators_passed(output):
                harness_error = 'Both CPU and actual CUDA FMR operators must execute and pass'
                break
            if scope == 'woodpile-relaxation-contracts' and not _relaxation_contracts_passed(output):
                harness_error = 'All native relaxation and magnetic space contracts must complete'
                break
            if scope in ('woodpile-rust-contracts', 'woodpile-ledger-contracts'):
                filters = command[command.index('--test-threads=1') + 1:]
                lines = [line for line in output.splitlines() if line.startswith('test ') and line.endswith(' ... ok')]
                if any(not any(name in line for line in lines) for name in filters):
                    harness_error = 'A requested woodpile Rust filter did not exercise a passing test'
                    break
            if native_checks and '/root/.cargo/bin/cargo' in command:
                cases = command[command.index('--nocapture') + 1:]
                if (f'test result: ok. {len(cases)} passed; 0 failed; 0 ignored;' not in output
                        or any(f'test {case} ... ok' not in output for case in cases)):
                    harness_error = 'All named native regressions must execute and pass'
                    break
            if 'unittest' in command:
                test_diagnostic = result.stderr.decode('utf-8', 'replace')
                if (scope in ('woodpile-meshing-contracts', 'woodpile-quadratic-geometry')
                        and not test_diagnostic.rstrip().endswith('OK')):
                    harness_error = 'All selected mesh regressions must run without skips'
                    break
                if (scope == 'woodpile-quadratic-geometry' and 'test_gmsh_quadratic.py' in command
                        and 'test_real_occ_sphere_and_surrounding_air_share_curved_interface (' not in test_diagnostic):
                    harness_error = 'The real Gmsh OCC interface regression must execute and pass'
                    break
                if probes and ('Ran 1 test in ' not in test_diagnostic
                               or 'skipped' in test_diagnostic or not test_diagnostic.rstrip().endswith('OK')):
                    harness_error = 'The generated static FDM worker job must run and pass'
                    break
                if 'Ran ' not in test_diagnostic or 'Ran 0 tests' in test_diagnostic:
                    harness_error = 'Selected Python test harness did not execute tests'
                    break
        control.write_bytes(root + '/stdout.log', b'\n'.join(value[0] for value in outputs))
        control.write_bytes(root + '/stderr.log', b'\n'.join(value[1] for value in outputs))
        # A refused command cannot publish a report. Keep its retryable lock diagnostic.
        command_blocked = 'blocked_command_index' in operation['receipt']
        if not command_blocked and scope in WOODPILE_TRIALS:
            try:
                report = _woodpile_report(scope, outputs[0][0])
                report_path = root + '/mesh-report.json'
                control.write(report_path, report)
                operation['receipt']['mesh_report'] = report_path
                print('Mesh report: ' + report_path)
            except (BuildControlError, ValueError) as error:
                harness_error = str(error)
        if not command_blocked and scope in WOODPILE_CONVERGENCE:
            try:
                report = _convergence_report(scope, outputs[0][0])
                report_path = root + '/convergence.json'
                control.write(report_path, report)
                operation['receipt']['convergence_report'] = report_path
                print('Convergence report: ' + report_path)
                if not report['comparison']['passed']:
                    harness_error = 'Native woodpile convergence was not demonstrated'
            except (BuildControlError, ValueError) as error:
                harness_error = str(error)
        if not command_blocked and scope in WOODPILE_R3:
            try:
                report = _r3_report(scope, outputs[0][0])
                report_path = root + '/reconstruction.json'
                control.write(report_path, report)
                operation['receipt']['reconstruction_report'] = report_path
                print('Reconstruction report: ' + report_path)
                if report['trial']['status'] != 'measured':
                    harness_error = 'R3 did not complete: ' + report['trial']['status']
            except (BuildControlError, ValueError) as error:
                harness_error = str(error)
        after_backend, after = codegen._running_service(control.project, 'backend', identity, selected)
        if (after_backend != selector or after.get('Id') != backend
                or after['State']['StartedAt'] != document['State']['StartedAt']):
            raise BuildControlError('Backend identity changed during authoring tests')
        if diagnostic is not None and admit_diagnostic_source_checks(backend, after, control.volume) != diagnostic:
            raise BuildControlError('Diagnostic source-check authority changed during tests')
        if models and _analyze_package(backend, selected) != inputs['api_package']:
            raise BuildControlError('Analyze API package changed during the parity check')
        if (scope in ('fdm-cuda-relax-stop', 'fdm-cuda-prescribed-mel')
                and _published_cli_binding(backend) != inputs['cli_sha256']):
            raise BuildControlError('FDM CUDA CLI changed during verification')
        if native_checks and _fdm_cuda_build(backend, selected, include_fem=requires_fem or native_cpu) != inputs[package_key]:
            raise BuildControlError('Native solver package changed during the regressions')
        if _source_hashes(selected, **source_options) != before:
            raise BuildControlError('Authoring inputs changed during tests')
        for stdout, stderr in outputs:
            print(stdout.decode('utf-8', 'replace')[-24000:] + stderr.decode('utf-8', 'replace')[-8000:])
        print('Source check receipt: ' + root + '/receipt.json')
        if harness_error is not None:
            print(harness_error)
            exit_code = 1
            operation['receipt']['error'] = harness_error
        if models and exit_code == 0:
            operation['receipt']['runtime_qualification'] = qualification
        if scope in ('fdm-cuda-relax-stop', 'fdm-cuda-prescribed-mel') and exit_code == 0:
            operation['receipt']['runtime_qualification'] = qualification
        if scope == 'fdm-cuda-single-layer' and exit_code == 0:
            operation['receipt']['runtime_qualification'] = 'single-layer FDM CUDA field, energy and preview residency'
        if (scope in WOODPILE_CONVERGENCE or scope in WOODPILE_R3) and exit_code == 0:
            operation['receipt']['runtime_qualification'] = qualification
        if (native_cpu or scope == FMR_OPERATOR_SCOPE) and exit_code == 0:
            operation['receipt']['runtime_qualification'] = qualification
        if probes and exit_code == 0:
            operation['receipt']['runtime_qualification'] = 'FDM cube field and FEM two-tetrahedron observation on CPU and GPU'
        operation['receipt'].update(state='succeeded' if exit_code == 0 else 'failed-confirmed',
                                    exit_code=exit_code)
        control.write(root + '/receipt.json', operation['receipt'])
        return exit_code
