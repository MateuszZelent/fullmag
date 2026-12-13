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
                             "portal/web/node_modules/dependency/data", "dev.sqlite", ".DS_Store"):
                path = root / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("not shipped")
            self.assertEqual(fingerprint(root), digest)
            self.assertEqual(fingerprint(root, {"portal/web/index.html"}), digest)
            ui.write_text("after")
            self.assertNotEqual(fingerprint(root), digest)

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
