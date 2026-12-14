"""Input checks for the local TestLab portal browser gate."""

import tempfile
import unittest
from pathlib import Path

from run_testlab_browser import fingerprint


class PortalInputs(unittest.TestCase):
    def test_hash_ignores_docker_exclusions_and_tracks_sources(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            src = root / "portal" / "web"
            src.mkdir(parents=True)
            ui = src / "index.html"
            ui.write_text("before")
            digest = fingerprint(root)
            for relative in ("portal/web/dist/index.html", "node_modules/dep/index.js",
                             "deploy/remote-runner/.env", "workers/solver/python/__pycache__/stale.pyc",
                             "workers/solver/python/loose.pyc",
                             "portal/web/node_modules/dependency/data", "dev.sqlite", ".DS_Store"):
                path = root / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("not shipped")
            self.assertEqual(fingerprint(root), digest)
            self.assertEqual(fingerprint(root, {"portal/web/index.html"}), digest)
            ui.write_text("after")
            self.assertNotEqual(fingerprint(root), digest)

    def test_solver_build_has_fixed_target_and_does_not_replace_the_deployed_image(self):
        from build_testlab_solver import build_document, check_build

        root = Path("/source/testlab")
        for invalid in ("master", "snapshot", "f" * 7):
            with self.assertRaises(ValueError):
                build_document(root, "fullmag-master", {}, invalid, "0" * 64)
        document = build_document(root, "fullmag-master", {}, "a" * 40, "0" * 64)
        self.assertEqual(list(document["services"]), ["backend"])
        backend = document["services"]["backend"]
        self.assertEqual(backend["build"]["target"], "runtime")
        self.assertEqual(backend["build"]["dockerfile"], "deploy/Dockerfile.solver")
        self.assertTrue(backend["image"].startswith("fullmag/fullmag-master-testlab-solver:"))
        check_build(document, document)
        for override in ({"volumes": ["/:/host"]}, {"image": "runner:latest"},
                         {"build": {**backend["build"], "context": "/other"}}):
            actual = {**document, "services": {"backend": {**backend, **override}}}
            with self.assertRaises(ValueError):
                check_build(document, actual)

    def test_pinned_input_rejects_extra_files_and_links(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "expected.ts").write_text("ok")
            (root / "extra.ts").write_text("unexpected")
            with self.assertRaisesRegex(ValueError, "extra.ts"):
                fingerprint(root, {"expected.ts"})
            (root / "link").symlink_to(root, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "link"):
                fingerprint(root)


if __name__ == "__main__":
    unittest.main()
