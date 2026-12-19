"""Contract tests for the split GitHub/code and documentation changelog views."""

from __future__ import annotations

import importlib
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest


ROOT = Path(__file__).resolve().parents[1]
PAGE = ROOT / "public_docs/site/changelog/index.md"
EXTENSION = ROOT / "public_docs/site/_extensions/documentation_changelog.py"
WORKFLOW = ROOT / ".github/workflows/documentation.yml"


def _git(root: Path, *args: str) -> str:
    return subprocess.run(
        ["git", "-C", str(root), *args],
        check=True,
        capture_output=True,
        text=True,
        encoding="utf-8",
    ).stdout.strip()


def _write_commit(root: Path, message: str, *paths: str) -> str:
    for path in paths:
        target = root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(message, encoding="utf-8")
    _git(root, "add", "--", *paths)
    _git(root, "commit", "-m", message)
    return _git(root, "rev-parse", "HEAD")


class DocumentationChangelogTabsContractTests(unittest.TestCase):
    def test_page_declares_two_history_tabs(self) -> None:
        page = PAGE.read_text(encoding="utf-8")
        self.assertIn("documentation-changelog-tabs", page)
        self.assertIn(":documentation-limit: 80", page)
        self.assertIn(":code-limit: 40", page)
        self.assertIn("GitHub / all changes", page)

    def test_extension_declares_independent_scope_and_timestamp_contracts(self) -> None:
        extension = EXTENSION.read_text(encoding="utf-8")
        for required in (
            "Latest documentation change",
            "Latest repository change",
            "fm-changelog-summary__time",
            "documentation-changelog-tabs",
        ):
            self.assertIn(required, extension)

    def test_all_history_and_documentation_scopes(self) -> None:
        sys.path.insert(0, str(EXTENSION.parent))
        try:
            changelog = importlib.import_module("documentation_changelog")
        finally:
            sys.path.pop(0)
        with TemporaryDirectory() as temporary:
            repo = Path(temporary)
            _git(repo, "init", "-b", "master", "--template=")
            _git(repo, "config", "user.name", "Changelog test")
            _git(repo, "config", "user.email", "changelog@example.invalid")
            docs_sha = _write_commit(repo, "docs: initial", "public_docs/site/index.md")
            _git(repo, "switch", "-c", "topic")
            topic_sha = _write_commit(repo, "feat: solver", "src/solver.rs")
            _git(repo, "switch", "master")
            _git(repo, "merge", "--no-ff", "topic", "-m", "Merge solver PR")
            merge_sha = _git(repo, "rev-parse", "HEAD")
            code_sha = _write_commit(repo, "fix: solver", "src/solver.rs")
            mixed_sha = _write_commit(
                repo, "feat: document solver option", "src/solver.rs", "public_docs/site/index.md"
            )
            notes_sha = _write_commit(repo, "docs: repository notes", "docs/notes.md")
            _git(repo, "commit", "--allow-empty", "-m", "chore: release marker")
            head_sha = _git(repo, "rev-parse", "HEAD")

            all_entries = changelog._documentation_commits(str(repo), 10, ())
            self.assertEqual(
                [entry.sha for entry in all_entries],
                [head_sha, notes_sha, mixed_sha, code_sha, merge_sha, docs_sha],
            )
            self.assertNotIn(topic_sha, [entry.sha for entry in all_entries])

            docs_entries = changelog._documentation_commits(
                str(repo), 10, ("public_docs/site",)
            )
            self.assertEqual([entry.sha for entry in docs_entries], [mixed_sha, docs_sha])

            from sphinx.cmd.build import build_main

            source = repo / "site"
            (source / "changelog").mkdir(parents=True)
            (source / "conf.py").write_text(
                "import sys\n"
                f"sys.path.insert(0, {str(EXTENSION.parent)!r})\n"
                "extensions = ['documentation_changelog']\n",
                encoding="utf-8",
            )
            (source / "index.rst").write_text(
                "Test\n====\n\n.. toctree::\n\n   changelog/index\n",
                encoding="utf-8",
            )
            (source / "changelog/index.rst").write_text(
                "Changes\n=======\n\n.. documentation-changelog-tabs::"
                "\n   :show-paths:\n",
                encoding="utf-8",
            )
            output = repo / "output"
            self.assertEqual(build_main(["-q", "-W", "-b", "html", str(source), str(output)]), 0)
            html = (output / "changelog/index.html").read_text(encoding="utf-8")
            self.assertIn('id="fm-changelog-tab-code" checked="checked"', html)
            self.assertIn(f"/commit/{head_sha}", html)
            self.assertIn(f"/commit/{merge_sha}", html)
            self.assertIn(f"/commit/{notes_sha}", html)
            self.assertIn(f"/commit/{code_sha}", html)
            self.assertIn(f"/commit/{mixed_sha}", html)
            self.assertNotIn("docs/notes.md", html)

    def test_workflow_builds_after_every_default_branch_push(self) -> None:
        workflow = WORKFLOW.read_text(encoding="utf-8")
        triggers = workflow.split("\non:\n", 1)[1].split("\npermissions:", 1)[0]
        self.assertIn("branches: [master, main]", triggers)
        self.assertNotIn("paths:", triggers)
        self.assertIn("workflow_dispatch:", triggers)

    def test_workflow_verifies_both_panels_and_directory_report(self) -> None:
        workflow = WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("VERSION_CHANGES_URL: https://docs.fullmag.mzelent.pl/version-changes/index.html", workflow)
        for required in (
            "fm-changelog-tab-panel--documentation",
            "fm-changelog-tab-panel--code",
            "Latest documentation change",
            "Latest repository change",
            "fm-changelog-summary__time",
            "Automatically generated list of changes",
        ):
            self.assertIn(required, workflow)


if __name__ == "__main__":
    unittest.main()
