"""Synthetic failure-receipt observations; never native or qualification evidence."""
from __future__ import annotations

import json
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import tarfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_fem_positive_mass_contract as contract


def _profile(test_count: int) -> dict[str, object]:
    return {
        "tests": [
            {
                "name": f"contract_{index:02}",
                "source_suffix": f"tests/contract_{index:02}.cpp",
                "compile_definitions": ["-DFULLMAG_HAS_MFEM_STACK=1"],
            }
            for index in range(1, test_count + 1)
        ]
    }


def _write_compile_commands(path: Path, profile: dict[str, object]) -> None:
    tests = profile["tests"]
    entries = [
        {
            "file": f"/workspace/native/{test['source_suffix']}",
            "command": "c++ -DFULLMAG_HAS_MFEM_STACK=1 -c source.cpp",
        }
        for test in tests
    ]
    path.write_text(json.dumps(entries), encoding="utf-8")


def _ctest_log(
    profile: dict[str, object], *, failed_tests: set[int] | frozenset[int] = frozenset()
) -> str:
    tests = profile["tests"]
    total = len(tests)
    failed_count = len(failed_tests)
    passed_percent = round((total - failed_count) * 100 / total)
    lines = ["Test project /build/backends/fem"]
    for ordinal, test in enumerate(tests, start=1):
        name = test["name"]
        status = "***Failed" if ordinal in failed_tests else "Passed"
        lines.extend(
            (
                f"Start {ordinal}: {name}",
                f"{ordinal}/{total} Test #{ordinal}: {name} .............. {status} 0.01 sec",
            )
        )
    lines.append(
        f"{passed_percent}% tests passed, {failed_count} tests failed out of {total}"
    )
    return "\n".join(lines) + "\n"


class FemContractFailureReceiptTests(unittest.TestCase):
    def test_cpu_accepted_control_also_exercises_strict_relaxation_and_mesh_spaces(self):
        profile = contract._contract_profile("accepted-control-cpu")
        tests = profile["tests"]
        names = contract._test_targets(profile)
        required = {
            "fem_accepted_control_checkpoint_cpu",
            "fem_relaxation_source_contract",
            "fem_relaxation_energy_derivative_contract",
            "fem_demag_fem_bem_contract",
            "fem_mesh_space_preparation_contract",
            "fem_ni_prism_poisson_probe",
            "fem_plan_fields_contract",
            "fem_contract_validation",
            "fem_relaxation_operator_contract",
            "fem_bernstein_tangent_transfer_contract",
            "fem_bernstein_two_level_contract",
            "fem_bernstein_mixed_cycle_contract",
            "fem_lagrange_p2_contract",
            "fem_bernstein_poisson_fp32_contract",
            "fem_bernstein_poisson_ras_contract",
            "fem_frequency_domain_contract",
            "fem_pgbb_sphere_chord_contract",
            "fem_ni_prism_pgbb_contract",
            "fem_stage_completion_contract",
            "fem_rk_explicit_contract",
        }
        self.assertTrue(required.issubset(names), required.difference(names))
        self.assertEqual(len(names), len(set(names)))
        self.assertFalse(profile["uses_slepc"])
        self.assertIn("relaxation", profile["qualification_scope"])
        self.assertIn("source_contract_only", profile["qualification_scope"])
        self.assertNotRegex("fem_relaxation_operator_contract_unrelated", contract._ctest_regex(profile))
        for test in tests:
            with self.subTest(target=test["name"]):
                self.assertRegex(test["name"], contract._ctest_regex(profile))
                self.assertIn("-DFULLMAG_HAS_MFEM_STACK=1", test["compile_definitions"])
                source = contract.REPO_ROOT / test["source_suffix"]
                self.assertIn(test["marker"], source.read_text(encoding="utf-8"))
        self.assertEqual(len(tests), len({test["marker"] for test in tests}))


    def test_cpu_accepted_control_runs_exact_rust_tests_against_this_cpu_build(self):
        for name, profile in contract.CONTRACT_PROFILES.items():
            commands = contract._native_rust_checks(profile)
            if name != "accepted-control-cpu":
                self.assertEqual(commands, [], name)
                continue
            checks = [shlex.split(cmd) for cmd in commands if cmd.startswith("python3 ")]
            names = [cmd[-3] for cmd in checks]
            self.assertEqual(len(names), len(set(names)))
            self.assertEqual(len(names), sum(len(cases) for _, cases in profile["rust_targets"]))
            for case in (
                "tests::frequency_domain_runtime_abi_layout_matches_rust_bindings",
                "accepted_fem_frequency_response_worker::tests::pending_lagrange_rf_checks_full_layout_without_changing_the_frozen_state",
                "frequency_response::p2_tests::bernstein_two_level_carries_mfem_edges_and_real_gmres_proof",
                "native_fem::frequency_domain::tests::bernstein_gmres_preflight_accounts_for_both_bases_and_restart",
                "native_fem::frequency_domain::tests::poisson_workspace_v6_requires_explicit_coupled_policy",
                "adaptive_resources::linux::tests::available_memory_bytes_respects_host_and_cgroup_ancestors",
                "adaptive_resources::linux::tests::available_memory_bytes_checks_slurm_job_and_rejects_missing_usage",
                "frequency_response::p2_tests::mapped_dg0_pg_bb_transfers_accepted_nonuniform_state_to_native_response",
                "orchestrator::tests::mapped_p1_pg_bb_binds_nonuniform_state_to_driven_rf_without_sampled_initializer",
                "orchestrator::tests::p2_continuation_binds_only_the_matching_plan_and_preserves_every_edge",
                "frequency_response::p2_tests::lagrange_cpu_newton_publishes_one_verified_driven_point",
                "frequency_response::p2_tests::lagrange_cpu_sweep_matches_separate_fields_and_honors_stop",
                "frequency_response::lagrange_artifacts::tests::partial_sweep_cannot_publish_or_overwrite_a_completed_point",
            ):
                self.assertIn(case, names)
            setup = "\n".join(commands[:len(commands) - len(checks)])
            for guard in (
                "FULLMAG_ENABLE_CUDA:BOOL=OFF", "FULLMAG_ENABLE_FEM_GPU:BOOL=OFF",
                "FULLMAG_USE_MFEM_STACK:BOOL=ON", 'CUDA_VISIBLE_DEVICES=""',
                'FULLMAG_FEM_LIB_DIR="$FM_BUILD_DIR/backends/fem"',
                'CARGO_TARGET_DIR="$FM_BUILD_DIR/cargo-test"',
            ):
                self.assertIn(guard, setup)
            for cmd in checks:
                self.assertEqual(cmd[:3], ["python3", "-B", "scripts/ci/run_exact_cargo_test.py"])
                self.assertIn("--locked", cmd)
                self.assertEqual(cmd[-2:], ["--", "--exact"])
                self.assertNotIn("cuda", cmd)
                if cmd[cmd.index("-p") + 1] in ("fullmag-cli", "fullmag-runner"):
                    self.assertEqual(cmd[cmd.index("--features") + 1], "fem-gpu")

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux CPU profile")
    def test_independent_rust_failure_is_recorded_after_cli_without_masking_failed_admission(self):
        profile = contract.CONTRACT_PROFILES["accepted-control-cpu"]
        script = "\n".join(contract._post_ctest_checks(profile))
        subprocess.run(["bash", "-n"], input=script, text=True, check=True)
        checks = [line for line in script.splitlines() if "run_exact_cargo_test.py" in line]
        self.assertEqual(len(checks), sum(len(cases) for _, cases in profile["rust_targets"]))
        self.assertTrue(all("rust_failure=$code" in line for line in checks))
        self.assertLess(script.index(checks[-1]), script.index("run_quadratic_response.py"))
        first, second = [line[line.index(" || "):] for line in checks[:2]]
        for admission, expected, output in [("false", 1, ""), ("true", 7, "CLI")]:
            commands = ["set -euo pipefail", admission, "rust_failure=0",
                        "(exit 7)" + first, "(exit 9)" + second, "printf CLI", script.splitlines()[-1]]
            result = subprocess.run(["bash"], input="\n".join(commands), text=True, capture_output=True)
            self.assertEqual((result.returncode, result.stdout), (expected, output))

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux CPU profile")
    def test_private_cli_outputs_are_archived_even_on_refusal(self):
        profile = contract.CONTRACT_PROFILES["accepted-control-cpu"]
        commands = contract._quadratic_cpu_commands(profile)
        tail = commands[commands.index('report_dir="$FM_RUN_DIR/curved-geometry"'):]
        for status in (0, 7):
            with tempfile.TemporaryDirectory() as root:
                run, tmp = Path(root) / "evidence", Path(root) / "work"
                run.mkdir()
                work = tmp / "curved-geometry"
                work.mkdir(parents=True)
                payload = work / "fixture.fullmag-mesh"
                payload.write_bytes(b"synthetic mesh")
                payload.chmod(0o600)
                (work / "comparison.json").write_bytes(b'{"synthetic": true}')
                (work / "field.zarr").mkdir()
                (work / "field.zarr/.zattrs").write_bytes(b'{}')
                script = ["set -euo pipefail", "umask 077", "rust_failure=" + str(status),
                          "FM_RUN_DIR=" + shlex.quote(str(run)), "FM_TEMP_DIR=" + shlex.quote(str(tmp)),
                          *tail, 'exit "$rust_failure"']
                result = subprocess.run(["bash"], input="\n".join(script), text=True, capture_output=True)
                self.assertEqual(result.returncode, status, result.stderr)
                report = run / "curved-geometry"
                self.assertEqual((report.stat().st_mode & 0o777), 0o755)
                for name in ("comparison.json", "fixtures.tar"):
                    self.assertEqual((report / name).stat().st_mode & 0o777, 0o644)
                self.assertEqual(payload.stat().st_mode & 0o777, 0o600)
                with tarfile.open(report / "fixtures.tar") as archive:
                    self.assertEqual(archive.extractfile("./fixture.fullmag-mesh").read(), payload.read_bytes())
                    self.assertIn("./field.zarr/.zattrs", archive.getnames())

    def test_curved_solve_is_bound_to_the_same_cpu_job_and_fresh_output(self):
        for name, profile in contract.CONTRACT_PROFILES.items():
            commands = contract._quadratic_cpu_commands(profile)
            if name != "accepted-control-cpu":
                self.assertEqual(commands, [], name)
                continue
            script = "\n".join(commands)
            self.assertIn("cargo build --locked --no-default-features --features fem-gpu", script)
            self.assertIn('test "$FULLMAG_MANAGED_FEM_DEVICE" = cpu', script)
            self.assertIn('test ! -e "$FM_RUN_DIR/curved-geometry"', script)
            self.assertIn("--cli \"$CARGO_TARGET_DIR/debug/fullmag\"", script)
            self.assertIn('scripts/ci/run_quadratic_response.py', script)
            self.assertIn('scripts/ci/test_quadratic_reference.py', script)
            self.assertNotIn("|| true", script)

    def test_rust_observation_excludes_skipped_empty_and_repeated_selections(self):
        profile = {"rust_targets": ((("pkg", "--lib"), ("a", "b", "c", "d")),)}
        log = "test a ... ok\ntest b ... ignored\ntest d ... ok\ntest d ... ok\n"
        self.assertEqual(contract._rust_passes(profile, log), ["a"])
        self.assertEqual(contract._rust_passes(profile, "running 0 tests\n"), [])

    def test_completed_ctest_failure_records_twelve_of_fourteen_without_qualification(self):
        profile = _profile(14)
        first_error = "ContractRunError: Command failed with exit code 8; see ctest.log"
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            compile_commands = root / "compile_commands.json"
            ctest_log = root / "native-build-and-ctest.log"
            _write_compile_commands(compile_commands, profile)
            ctest_log.write_text(
                _ctest_log(profile, failed_tests={4, 12}), encoding="utf-8"
            )
            receipt = {"error": first_error, "observation_errors": []}

            contract._record_failure_observation(
                receipt,
                profile=profile,
                compile_commands=compile_commands,
                ctest_log=ctest_log,
                execution_status="returned_nonzero",
            )

        observation = receipt["failure_observation"]
        self.assertEqual(receipt["error"], first_error)
        self.assertEqual(observation["primary_error"], first_error)
        self.assertEqual(observation["execution"]["status"], "returned_nonzero")
        self.assertFalse(observation["qualification_claimed"])
        self.assertEqual(observation["compile_commands"]["status"], "observed")
        self.assertTrue(observation["compile_commands"]["all_required_gates_passed"])

        ctest = observation["ctest"]
        self.assertEqual(ctest["status"], "terminal_observation_complete")
        self.assertEqual(ctest["terminal_summary"]["reported_total_count"], 14)
        self.assertEqual(ctest["terminal_summary"]["reported_failed_count"], 2)
        self.assertEqual(ctest["observed_counts"]["passed_count"], 12)
        self.assertEqual(ctest["observed_counts"]["failed_count"], 2)
        self.assertEqual(len(ctest["test_results"]), 14)
        self.assertFalse(ctest["qualification_claimed"])
        self.assertEqual(receipt["observation_errors"], [])

    def test_compile_failure_without_ctest_keeps_test_status_unavailable(self):
        profile = _profile(2)
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            compile_commands = root / "compile_commands.json"
            ctest_log = root / "native-build-and-ctest.log"
            _write_compile_commands(compile_commands, profile)
            ctest_log.write_text(
                "[ 50%] Building CXX object\nfatal error: missing dependency\n",
                encoding="utf-8",
            )
            receipt = {"error": "ContractRunError: compiler failed", "observation_errors": []}

            contract._record_failure_observation(
                receipt,
                profile=profile,
                compile_commands=compile_commands,
                ctest_log=ctest_log,
                execution_status="returned_nonzero",
            )

        observation = receipt["failure_observation"]
        self.assertEqual(observation["execution"]["status"], "returned_nonzero")
        self.assertEqual(observation["compile_commands"]["status"], "observed")
        self.assertIn("does not prove compilation completed", observation["compile_commands"]["scope"])
        self.assertEqual(observation["ctest"]["status"], "unavailable")
        self.assertIsNone(observation["ctest"]["terminal_summary"])
        self.assertIsNone(observation["ctest"]["test_results"])

    def test_truncated_log_is_partial_and_missing_log_is_explicitly_unavailable(self):
        profile = _profile(14)
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            compile_commands = root / "compile_commands.json"
            missing_compile_commands = root / "missing_compile_commands.json"
            partial_log = root / "partial.log"
            missing_log = root / "missing.log"
            _write_compile_commands(compile_commands, profile)
            partial_log.write_text(
                "Test project /build/backends/fem\n"
                "Start 1: contract_01\n"
                "1/14 Test #1: contract_01 ............ Passed 0.01 sec\n",
                encoding="utf-8",
            )
            partial_receipt = {"error": "primary timeout", "observation_errors": []}
            contract._record_failure_observation(
                partial_receipt,
                profile=profile,
                compile_commands=compile_commands,
                ctest_log=partial_log,
                execution_status="timed_out_or_not_started",
            )
            missing_receipt = {"error": "primary compile failure", "observation_errors": []}
            contract._record_failure_observation(
                missing_receipt,
                profile=profile,
                compile_commands=missing_compile_commands,
                ctest_log=missing_log,
                execution_status="returned_nonzero",
            )

        partial = partial_receipt["failure_observation"]["ctest"]
        self.assertEqual(partial["status"], "partial")
        self.assertIsNone(partial["terminal_summary"])
        self.assertEqual(partial["observed_counts"]["passed_count"], 1)
        self.assertEqual(len(partial["test_results"]), 1)
        missing = missing_receipt["failure_observation"]["ctest"]
        self.assertEqual(missing["status"], "unavailable")
        self.assertIsNone(missing["test_results"])
        self.assertIsNone(missing["observed_counts"])
        missing_compile = missing_receipt["failure_observation"]["compile_commands"]
        self.assertEqual(missing_compile["status"], "unavailable")
        self.assertIsNone(missing_compile["compile_gates"])

    def test_observation_error_is_secondary_to_the_original_failure(self):
        profile = _profile(1)
        first_error = "ContractRunError: native command failed"
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            compile_commands = root / "compile_commands.json"
            compile_commands.write_text("{truncated", encoding="utf-8")
            receipt = {"error": first_error, "observation_errors": []}

            contract._record_failure_observation(
                receipt,
                profile=profile,
                compile_commands=compile_commands,
                ctest_log=root / "missing.log",
                execution_status="returned_nonzero",
            )

        self.assertEqual(receipt["error"], first_error)
        self.assertEqual(receipt["failure_observation"]["primary_error"], first_error)
        self.assertEqual(receipt["failure_observation"]["compile_commands"]["status"], "observation_error")
        self.assertEqual(receipt["failure_observation"]["ctest"]["status"], "unavailable")
        self.assertTrue(any(error.startswith("compile_commands:") for error in receipt["observation_errors"]))

    def test_duplicate_terminal_ordinals_or_ctest_ids_are_inconsistent(self):
        profile = _profile(2)
        cases = (
            (
                "duplicate ordinal",
                "1/2 Test #1: contract_01 .............. Passed 0.01 sec\n"
                "1/2 Test #2: contract_02 .............. Passed 0.01 sec\n",
                "duplicate ordinals",
            ),
            (
                "duplicate CTest ID",
                "1/2 Test #1: contract_01 .............. Passed 0.01 sec\n"
                "2/2 Test #1: contract_02 .............. Passed 0.01 sec\n",
                "duplicate test IDs",
            ),
        )
        for label, rows, expected_error in cases:
            with self.subTest(label=label):
                parsed = contract._parse_ctest_failure_log(
                    "Test project /build/backends/fem\n"
                    + rows
                    + "100% tests passed, 0 tests failed out of 2\n",
                    tests=profile["tests"],
                )
                self.assertEqual(parsed["status"], "inconsistent")
                self.assertIn(expected_error, parsed["observation_error"])

    def test_skipped_result_does_not_hide_failure_count_mismatch(self):
        profile = _profile(2)
        parsed = contract._parse_ctest_failure_log(
            "Test project /build/backends/fem\n"
            "1/2 Test #1: contract_01 .............. Skipped 0.01 sec\n"
            "2/2 Test #2: contract_02 .............. Passed 0.01 sec\n"
            "50% tests passed, 1 tests failed out of 2\n",
            tests=profile["tests"],
        )

        self.assertEqual(parsed["status"], "inconsistent")
        self.assertEqual(parsed["observed_counts"]["skipped_count"], 1)
        self.assertEqual(parsed["terminal_summary"]["reported_failed_count"], 1)
        self.assertIn("outcomes disagree", parsed["observation_error"])


if __name__ == "__main__":
    unittest.main()
