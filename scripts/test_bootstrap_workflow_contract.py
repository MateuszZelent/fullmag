import configparser
import json
import os
from pathlib import Path
import shlex
import subprocess
import unittest
from unittest.mock import mock_open, patch

import yaml


ROOT = Path(__file__).resolve().parents[1]


def _workflow_uses(workflow: str) -> list[str]:
    document = yaml.safe_load(workflow)
    references: list[str] = []

    def visit(value: object) -> None:
        if isinstance(value, dict):
            reference = value.get("uses")
            if isinstance(reference, str) and reference.strip():
                references.append(reference.strip())
            for child in value.values():
                visit(child)
        elif isinstance(value, list):
            for child in value:
                visit(child)

    visit(document)
    return references


def _assert_required_action_version(
    workflow: str,
    action: str,
    expected_reference: str,
) -> None:
    references = [
        reference
        for reference in _workflow_uses(workflow)
        if reference.partition("@")[0] == action
    ]
    if not references:
        raise AssertionError(f"workflow does not use required action {action}")
    stale = [reference for reference in references if reference != expected_reference]
    if stale:
        raise AssertionError(
            f"{action} must use {expected_reference}; found {stale}"
        )


def _submodule_urls_by_path(gitmodules: str) -> dict[str, str]:
    parser = configparser.ConfigParser(interpolation=None, strict=True)
    parser.read_string(gitmodules)
    records: dict[str, str] = {}
    for section in parser.sections():
        if not section.startswith('submodule "'):
            continue
        path = parser.get(section, "path", fallback="").strip()
        if not path:
            raise AssertionError(f"{section} must define a nonempty path")
        url = parser.get(section, "url", fallback="").strip()
        if not url:
            raise AssertionError(f"{path} must define a nonempty url")
        if path in records:
            raise AssertionError(f"duplicate submodule path {path}")
        records[path] = url
    return records


class BootstrapWorkflowContractTests(unittest.TestCase):
    def test_action_version_contract_reads_uses_instead_of_step_names(self) -> None:
        workflow = """
jobs:
  test:
    steps:
      - name: Clone sources
        uses: actions/checkout@v6
"""

        with self.assertRaisesRegex(
            AssertionError,
            r"actions/checkout.*actions/checkout@v7",
        ):
            _assert_required_action_version(
                workflow,
                "actions/checkout",
                "actions/checkout@v7",
            )

    def test_action_version_contract_reads_unnamed_action_steps(self) -> None:
        workflow = """
jobs:
  test:
    steps:
      - uses: actions/checkout@v7
      - uses: actions/checkout@v6
"""

        with self.assertRaisesRegex(
            AssertionError,
            r"actions/checkout.*actions/checkout@v7.*actions/checkout@v6",
        ):
            _assert_required_action_version(
                workflow,
                "actions/checkout",
                "actions/checkout@v7",
            )

    def test_action_version_contract_accepts_whitespace_before_yaml_separator(self) -> None:
        workflow = """
jobs:
  test:
    steps:
      - uses : actions/checkout@v6
"""

        with self.assertRaisesRegex(
            AssertionError,
            r"actions/checkout.*actions/checkout@v7.*actions/checkout@v6",
        ):
            _assert_required_action_version(
                workflow,
                "actions/checkout",
                "actions/checkout@v7",
            )

    def test_action_version_contract_reads_flow_style_action_steps(self) -> None:
        workflow = """
jobs:
  test:
    steps:
      - { name: Checkout, uses: actions/checkout@v6 }
"""

        with self.assertRaisesRegex(
            AssertionError,
            r"actions/checkout.*actions/checkout@v7.*actions/checkout@v6",
        ):
            _assert_required_action_version(
                workflow,
                "actions/checkout",
                "actions/checkout@v7",
            )

    def test_submodule_metadata_requires_nonempty_url(self) -> None:
        gitmodules = """
[submodule "external_solvers/example"]
    path = external_solvers/example
"""

        with self.assertRaisesRegex(
            AssertionError,
            r"external_solvers/example.*nonempty url",
        ):
            _submodule_urls_by_path(gitmodules)

    def test_submodule_metadata_rejects_duplicate_paths(self) -> None:
        gitmodules = """
[submodule "first"]
    path = external_solvers/example
    url = https://example.test/first
[submodule "second"]
    path = external_solvers/example
    url = https://example.test/second
"""

        with self.assertRaisesRegex(
            AssertionError,
            r"duplicate submodule path external_solvers/example",
        ):
            _submodule_urls_by_path(gitmodules)

    def test_ci_installs_native_tools_before_contract_checks(self) -> None:
        workflow = (ROOT / ".github/workflows/bootstrap.yml").read_text()

        jobs = yaml.safe_load(workflow)["jobs"]
        for job_name, first_consumer in (
            ("api-hygiene-rg13", "check-api-hygiene.mjs"),
            ("control-room-contracts", "ci-resource-first-gates.sh"),
        ):
            with self.subTest(job=job_name):
                steps = jobs[job_name]["steps"]
                installations = [
                    index for index, step in enumerate(steps)
                    if "sudo apt-get install -y ripgrep" in step.get("run", "")
                ]
                consumers = [
                    index for index, step in enumerate(steps)
                    if first_consumer in step.get("run", "")
                ]
                self.assertEqual(len(installations), 1)
                self.assertEqual(len(consumers), 1)
                self.assertLess(installations[0], consumers[0])
        python_workflow = ROOT / ".github/workflows/bootstrap-python.yml"
        self.assertIn("sudo apt-get install -y libglu1-mesa", python_workflow.read_text())
        self.assertIn('test "$(/usr/bin/rg --version | head -n 1)" = "ripgrep 13.0.0"', workflow)

    def test_ci_uses_node24_actions(self) -> None:
        workflow = (ROOT / ".github/workflows/bootstrap.yml").read_text()

        required = {
            "actions/checkout": "actions/checkout@v7",
            "actions/setup-node": "actions/setup-node@v7",
            "actions/setup-python": "actions/setup-python@v7",
            "actions/upload-artifact": "actions/upload-artifact@v7",
            "pnpm/action-setup": "pnpm/action-setup@v6",
        }
        for action, expected_reference in required.items():
            with self.subTest(action=action):
                _assert_required_action_version(workflow, action, expected_reference)

    def test_ci_runs_openapi_build_identity_regressions(self) -> None:
        workflow = (ROOT / ".github/workflows/bootstrap.yml").read_text()
        generated_job = workflow.split("  generated-api-determinism:\n", 1)[1].split(
            "\n  api-hygiene-rg13:", 1
        )[0]

        test_command = (
            "node --test "
            "apps/control-room/scripts/normalize-openapi-build-identity.node-test.mjs"
        )
        gate_command = (
            "./scripts/ci/run_frontend3d_required_gate.sh generated-api-determinism"
        )
        self.assertIn(test_command, generated_job)
        self.assertLess(generated_job.index(test_command), generated_job.index(gate_command))

    def test_rust_contracts_install_python_runtime_dependencies(self) -> None:
        workflow = (ROOT / ".github/workflows/bootstrap-rust.yml").read_text()
        rust_steps = yaml.safe_load(workflow)["jobs"]["rust-contracts"]["steps"]

        self.assertIn(
            "actions/setup-python@v7",
            [step.get("uses") for step in rust_steps],
        )
        install_index = next(
            index
            for index, step in enumerate(rust_steps)
            if step.get("id") == "install-python-runtime"
        )
        run_index = next(
            index
            for index, step in enumerate(rust_steps)
            if "rust-quantity-api-cli-contracts" in step.get("run", "")
        )
        self.assertLess(install_index, run_index)

        install_commands = [
            line.strip()
            for line in rust_steps[install_index].get("run", "").splitlines()
            if line.strip().startswith("python -m pip install ")
        ]
        self.assertEqual(len(install_commands), 1)
        self.assertEqual(
            shlex.split(install_commands[0]),
            [
                "python",
                "-m",
                "pip",
                "install",
                "-e",
                "packages/fullmag-py[meshing,reports]",
            ],
        )

    def test_rust_contracts_resolve_artifact_storage_before_running_tests(self) -> None:
        workflow = yaml.safe_load((ROOT / ".github/workflows/bootstrap-rust.yml").read_text())
        steps = workflow["jobs"]["rust-contracts"]["steps"]
        index = next(i for i, step in enumerate(steps)
                     if step.get("name") == "Resolve storage for API artifact fixtures")
        contract_indices = [
            i for i, step in enumerate(steps)
            if "cargo test" in step.get("run", "")
            or "rust-quantity-api-cli-contracts" in step.get("run", "")
        ]
        self.assertTrue(contract_indices, "Rust contract steps must be present")
        self.assertIn("Run Rust quantity, API and CLI contracts",
                      [steps[i].get("name") for i in contract_indices])
        for contract_index in contract_indices:
            self.assertLess(index, contract_index,
                            f"Storage must precede {steps[contract_index].get('name')}")
        lines = steps[index]["run"].rstrip().splitlines()
        self.assertEqual(lines[-1], "PY")
        source = "\n".join(lines[1:-1])
        reply = subprocess.CompletedProcess(
            [], 0, json.dumps({"storage_root": str(ROOT.parent / "storage")}), ""
        )
        output = mock_open()
        with patch.dict(os.environ, {"GITHUB_ENV": "fixture-env"}), \
                patch("subprocess.run", return_value=reply) as resolver, \
                patch("builtins.open", output):
            exec(source, {})
        self.assertIn("scripts/fullmag_storage.py", resolver.call_args.args[0])
        self.assertIn("--create", resolver.call_args.args[0])
        self.assertTrue(resolver.call_args.kwargs["check"])
        output.assert_called_once_with("fixture-env", "a", encoding="utf-8")
        output().write.assert_called_once_with(
            f"FULLMAG_PROJECT_STORAGE_ROOT={ROOT.parent / 'storage'}\n"
        )
        with patch("subprocess.run", side_effect=subprocess.CalledProcessError(2, [])), \
                patch("builtins.open", mock_open()) as output:
            with self.assertRaises(subprocess.CalledProcessError):
                exec(source, {})
            output.assert_not_called()

    def test_spectrum_scope_contracts_resolve_storage_before_runner_tests(self) -> None:
        workflows = ROOT / ".github/workflows"
        spectrum = yaml.safe_load(
            (workflows / "eigensolve-spectrum-scope-contracts.yml").read_text()
        )["jobs"]["scope-source-contracts"]["steps"]
        method = yaml.safe_load(
            (workflows / "eigensolve-method-contracts.yml").read_text()
        )["jobs"]["source-contracts"]["steps"]
        name = "Resolve storage for runner artifact fixtures"
        index = next(i for i, step in enumerate(spectrum) if step.get("name") == name)
        reference = next(step for step in method if step.get("name") == name)
        self.assertEqual(spectrum[index]["run"], reference["run"])
        runner_steps = [
            i for i, step in enumerate(spectrum)
            if "cargo test --locked -p fullmag-runner" in step.get("run", "")
        ]
        self.assertTrue(runner_steps, "Runner contracts must be present")
        self.assertLess(index, min(runner_steps))

    def test_cuda_wait_mode_provenance_contracts_run_in_rust_receipt_gate(self) -> None:
        workflow = yaml.safe_load((ROOT / ".github/workflows/bootstrap-rust.yml").read_text())
        steps = workflow["jobs"]["rust-contracts"]["steps"]
        receipt_gate = next(
            step
            for step in steps
            if step.get("name") == "Run Docker accepted FEM GPU and host admission contracts"
        )
        run = receipt_gate.get("run", "")
        expected = [
            "python3 -B scripts/test_cuda_wait_mode_provenance_source.py",
            "cargo test --locked -p fullmag-runner --lib cuda_wait_mode_provenance_tests -- --nocapture",
            "cargo test --locked -p fullmag-runner --lib fdm_gpu_execution_receipt_contract_tests -- --nocapture",
            "cargo test -p fullmag-runner --lib fem_gpu_execution_receipt_contract_tests",
        ]
        for command in expected:
            self.assertIn(command, run)
        positions = [run.index(command) for command in expected]
        self.assertEqual(positions, sorted(positions))

    def test_texture_compatibility_regressions_run_in_required_contract_jobs(self) -> None:
        workflow = (ROOT / ".github/workflows/bootstrap-python.yml").read_text()
        gate = (ROOT / "scripts/ci/run_frontend3d_required_gate.sh").read_text()

        self.assertIn(
            "cargo test -p fullmag-plan --test magnetization_textures_v2_parity "
            "--test mumax3_texture_compatibility --no-fail-fast",
            gate,
        )
        python_job = workflow.split("  python-contracts:\n", 1)[1]
        self.assertIn(
            "python -m pip install 'pytest>=9,<10'",
            python_job,
        )
        self.assertIn("python -m pytest -q", python_job)
        self.assertIn(
            "packages/fullmag-py/tests/test_mumax3_texture_compatibility.py",
            python_job,
        )
        self.assertIn(
            "packages/fullmag-py/tests/test_preset_texture_v2_parity.py",
            python_job,
        )
        self.assertNotIn("actions/checkout@v4", workflow)
        self.assertIn("actions/setup-python@v7", workflow)
        self.assertIn("actions/upload-artifact@v7", workflow)

    def test_meshing_extra_provides_trimesh_boolean_backend(self) -> None:
        pyproject = (ROOT / "packages/fullmag-py/pyproject.toml").read_text()

        self.assertIn('"manifold3d>=3,<4"', pyproject)
        for dockerfile_path in (
            "docker/fem-gpu/Dockerfile",
            "docker/fem-cpu/Dockerfile",
        ):
            dockerfile = (ROOT / dockerfile_path).read_text()
            self.assertIn(
                "manifold3d>=3,<4",
                dockerfile,
                f"{dockerfile_path} must install manifold3d for trimesh CSG booleans",
            )

    def test_viewport_audit_installs_playwright_from_control_room_workspace(self) -> None:
        workflow = (ROOT / ".github/workflows/bootstrap.yml").read_text()

        self.assertIn(
            "pnpm --dir apps/control-room exec playwright install --with-deps chromium",
            workflow,
        )
        self.assertNotIn("pnpm exec playwright install --with-deps chromium", workflow)

    def test_every_tracked_gitlink_has_submodule_metadata(self) -> None:
        gitmodules = (ROOT / ".gitmodules").read_text()
        index = subprocess.check_output(
            ["git", "ls-files", "--stage"], cwd=ROOT, text=True
        )
        gitlinks = [
            line.split("\t", 1)[1]
            for line in index.splitlines()
            if line.startswith("160000 ")
        ]

        self.assertTrue(gitlinks)
        metadata = _submodule_urls_by_path(gitmodules)
        self.assertEqual(
            set(metadata),
            set(gitlinks),
            "tracked gitlinks and complete .gitmodules records must match exactly",
        )
        for path in gitlinks:
            self.assertIn(f"path = {path}", gitmodules)


if __name__ == "__main__":
    unittest.main()
