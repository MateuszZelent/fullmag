"""Contract tests for the split GitHub/code and documentation changelog views."""

from __future__ import annotations

from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
PAGE = ROOT / "public_docs/site/changelog/index.md"
EXTENSION = ROOT / "public_docs/site/_extensions/documentation_changelog.py"
WORKFLOW = ROOT / ".github/workflows/documentation.yml"


def _git_shas(repository: Path, *pathspecs: str, limit: int = 40) -> list[str]:
    result = subprocess.run(
        [
            "git",
            "log",
            "--first-parent",
            "--no-merges",
            f"--max-count={limit}",
            "--format=%H",
            "--",
            *pathspecs,
        ],
        cwd=repository,
        check=True,
        capture_output=True,
        text=True,
        encoding="utf-8",
    )
    return result.stdout.splitlines()


class DocumentationChangelogTabsContractTests(unittest.TestCase):
    def test_page_declares_two_history_tabs(self) -> None:
        page = PAGE.read_text(encoding="utf-8")
        self.assertIn("documentation-changelog-tabs", page)
        self.assertIn(":documentation-limit: 80", page)
        self.assertIn(":code-limit: 40", page)
        self.assertIn("GitHub / code", page)

    def test_extension_declares_independent_scope_and_timestamp_contracts(self) -> None:
        extension = EXTENSION.read_text(encoding="utf-8")
        for required in (
            "documentation_code_changelog_pathspecs",
            "Latest documentation change",
            "Latest code change",
            "fm-changelog-summary__time",
            "documentation-changelog-tabs",
        ):
            self.assertIn(required, extension)
        self.assertIn(":(exclude)public_docs/site", extension)
        self.assertIn(":(exclude)**/*.md", extension)
        self.assertIn(":(exclude)**/*.rst", extension)

    def test_history_scopes_include_mixed_commits_in_both_tabs(self) -> None:
        documentation_paths = ("public_docs/site",)
        code_paths = (
            ".",
            ":(exclude)public_docs/site",
            ":(exclude)docs",
            ":(exclude)**/*.md",
            ":(exclude)**/*.rst",
            ":(exclude).github/workflows/documentation.yml",
            ":(exclude).github/workflows/documentation-build.yml",
            ":(exclude).agents/skills/scientific-documentation-contract",
            ":(exclude)packages/fullmag-py/tests/test_public_python_api_documentation.py",
            ":(exclude)packages/fullmag-py/tests/test_public_exchange_documentation.py",
            ":(exclude)packages/fullmag-py/tests/test_material_dmi_units.py",
            ":(exclude)scripts/public_docs_information_architecture.py",
            ":(exclude)scripts/check_public_docs_information_architecture.py",
            ":(exclude)scripts/test_public_docs_information_architecture.py",
            ":(exclude)scripts/check_public_doc_examples.py",
            ":(exclude)scripts/test_documentation_changelog_tabs.py",
            ":(exclude)scripts/physics_diagrams",
            ":(exclude)scripts/generate_physics_diagrams.py",
            ":(exclude)scripts/test_public_docs_physics_diagrams.py",
        )
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            git = [
                "git", "-c", "user.name=Documentation Fixture",
                "-c", "user.email=docs-ci@example.test",
            ]
            subprocess.run([*git, "init", "--quiet", "--template="], cwd=repo, check=True)

            def commit(message: str, *paths: str) -> str:
                for name in paths:
                    file = repo / name
                    file.parent.mkdir(parents=True, exist_ok=True)
                    file.write_text(message + "\n", encoding="utf-8")
                subprocess.run([*git, "add", "--", *paths], cwd=repo, check=True)
                subprocess.run([*git, "commit", "--quiet", "-m", message], cwd=repo, check=True)
                return _git_shas(repo, ".", limit=1)[0]

            docs = "public_docs/site/example.md"
            code = "apps/control-room/src/example.ts"
            code_sha = commit("Change the application", code)
            docs_sha = commit("Document the application", docs)
            self.assertEqual(_git_shas(repo, *documentation_paths), [docs_sha])
            self.assertEqual(_git_shas(repo, *code_paths), [code_sha])

            mixed_sha = commit("Change and document one behavior", code, docs)
            self.assertEqual(_git_shas(repo, *documentation_paths), [mixed_sha, docs_sha])
            self.assertEqual(_git_shas(repo, *code_paths), [mixed_sha, code_sha])

    def test_workflow_verifies_both_panels_and_directory_report(self) -> None:
        workflow = WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("VERSION_CHANGES_URL: https://fullmag.mzelent.pl/version-changes/index.html", workflow)
        for required in (
            "fm-changelog-tab-panel--documentation",
            "fm-changelog-tab-panel--code",
            "Latest documentation change",
            "Latest code change",
            "fm-changelog-summary__time",
            "Automatically generated list of changes",
        ):
            self.assertIn(required, workflow)


if __name__ == "__main__":
    unittest.main()
