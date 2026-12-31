"""The package helper must not replace unrelated files in operator-selected paths."""

import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import package_theme


class ThemeOutputTests(unittest.TestCase):
    def test_refuses_nonempty_destination_and_directory_symlinks(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            keep = root / "operator"
            keep.mkdir()
            config = keep / "config"
            config.write_text("untouched")
            with self.assertRaises(FileExistsError):
                package_theme.populate_theme_dir(keep)
            self.assertEqual(config.read_text(), "untouched")
            empty = root / "empty"
            empty.mkdir()
            alias = root / "alias"
            alias.symlink_to(empty, target_is_directory=True)
            with self.assertRaises(FileExistsError):
                package_theme.populate_theme_dir(alias)
            self.assertEqual(list(empty.iterdir()), [])
            package_theme.populate_theme_dir(empty)
            self.assertTrue((empty / "about.json").is_file())

    def test_replacing_zip_does_not_overwrite_link_targets(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            original = root / "operator"
            original.write_text("untouched")
            output = root / "theme.zip"
            output.hardlink_to(original)
            package_theme.build_theme_zip(output)
            self.assertEqual(original.read_text(), "untouched")
            with ZipFile(output) as archive:
                self.assertIn("about.json", archive.namelist())
            alias = root / "alias.zip"
            alias.symlink_to(original)
            with self.assertRaises(FileExistsError):
                package_theme.build_theme_zip(alias)
            self.assertEqual(original.read_text(), "untouched")

    def test_failed_zip_preserves_last_complete_package(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            output = root / "theme.zip"
            output.write_bytes(b"previous")
            with patch.dict(package_theme.CANONICAL_ASSETS, {"missing.svg": root / "absent"}):
                with self.assertRaises(FileNotFoundError):
                    package_theme.build_theme_zip(output)
            self.assertEqual(output.read_bytes(), b"previous")
            self.assertEqual(list(root.iterdir()), [output])
