"""Filesystem capture regressions; no DSL/scientific fixture execution."""
from __future__ import annotations
import importlib.util
from io import BytesIO
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

MODULE = Path(__file__).parents[1] / "src/fullmag/runtime/accepted_source_capture.py"
spec = importlib.util.spec_from_file_location("accepted_capture_under_test", MODULE)
capture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(capture)

class SourceCaptureTests(unittest.TestCase):
    def test_capture_wire_keeps_small_responses_byte_identical(self):
        import json
        authoring = {"config": {"ir": {"material_field_assets": [{"values": [0.0]}]},
                                 "stages": [{"ir": {"material_field_assets": [{"values": [0.0]}]}}]}}
        pins = {"id": "test"}
        expected = json.dumps({**authoring, "capture": pins}, separators=(",", ":"))
        self.assertEqual(capture.serialize_capture_response(authoring, pins), expected)

    def test_capture_wire_compacts_only_over_response_limit(self):
        import json
        authoring = {"config": {"ir": {"material_field_assets": [{"values": [0.0]}]},
                                 "stages": [{"ir": {"material_field_assets": [{"values": [0.0]}]}}]}}
        with patch.object(capture, "RUN_CONFIG_RESPONSE_LIMIT", 32):
            result = json.loads(capture.serialize_capture_response(authoring, {}))
        self.assertEqual(result["shared_material_field_asset_stages"], [0])
        self.assertEqual(result["config"]["stages"][0]["ir"]["material_field_assets"], [])
        self.assertEqual(authoring["config"]["stages"][0]["ir"]["material_field_assets"], [{"values": [0.0]}])

    def test_capture_shares_only_identical_material_assets_without_mutating_config(self):
        import copy
        assets = [{"asset_id": "ku", "values": [0.0, 1.0]}]
        config = {"ir": {"material_field_assets": assets}, "stages": [
            {"ir": {"material_field_assets": copy.deepcopy(assets), "other": 1}},
            {"ir": {"material_field_assets": [{"asset_id": "ku", "values": [-0.0, 1.0]}]}},
            {"ir": {"material_field_assets": copy.deepcopy(assets)}},
            {"ir": {}},
        ]}
        original = copy.deepcopy(config)
        compact, indices = capture.compact_material_field_assets_for_capture(config)
        self.assertEqual(indices, [0, 2])
        self.assertEqual(compact["stages"][0]["ir"]["material_field_assets"], [])
        self.assertEqual(compact["stages"][0]["ir"]["other"], 1)
        self.assertEqual(compact["stages"][1], config["stages"][1])
        self.assertEqual(config, original)
        self.assertEqual(compact["ir"], config["ir"])

    def test_capture_does_not_share_empty_or_nonidentical_material_assets(self):
        for config in ({}, {"ir": {"material_field_assets": []}, "stages": [
                {"ir": {"material_field_assets": []}}]},
                {"ir": {"material_field_assets": [{"values": [1]}]}, "stages": [
                {"ir": {"material_field_assets": [{"values": [True]}]}}]}):
            compact, indices = capture.compact_material_field_assets_for_capture(config)
            self.assertEqual(indices, [])
            self.assertEqual(compact, config)

    def test_material_snapshot_input_is_bounded_and_must_be_an_array(self):
        self.assertEqual(capture.read_material_catalog(BytesIO(b'[{"source": {}}]')), [{"source": {}}])
        self.assertIsNone(capture.read_material_catalog(BytesIO(b'{"unavailable":true}')))
        with self.assertRaisesRegex(RuntimeError, "material_catalog_invalid"):
            capture.read_material_catalog(BytesIO(b'{}'))
        with self.assertRaisesRegex(RuntimeError, "material_catalog_invalid"):
            capture.read_material_catalog(BytesIO(b'['))
        with patch.object(capture, "MATERIAL_CATALOG_LIMIT", 2):
            with self.assertRaisesRegex(RuntimeError, "material_catalog_budget"):
                capture.read_material_catalog(BytesIO(b'[1]'))

    def test_catalog_stdin_descriptor_is_closed_before_script_execution(self):
        check = """
import os
import runpy
import sys
read = runpy.run_path(sys.argv[1])["read_material_catalog_stdin"]
assert read() == []
try:
    os.fstat(0)
except OSError:
    pass
else:
    raise AssertionError("material catalog input descriptor is still open")
"""
        with tempfile.TemporaryFile() as incoming:
            incoming.write(b"[]")
            incoming.seek(0)
            result = subprocess.run(
                [sys.executable, "-B", "-c", check, str(MODULE)],
                stdin=incoming, capture_output=True, timeout=10,
            )
        self.assertEqual(result.returncode, 0, result.stderr.decode())

    def test_exact_bytes_identity(self):
        with tempfile.TemporaryDirectory() as root:
            file = Path(root) / "script.py"
            file.write_bytes(b"# stable\n")
            size, digest = capture.read_identity(file)
            self.assertEqual(size, 9)
            self.assertEqual(digest, capture.hashlib.sha256(b"# stable\n").hexdigest())

    def test_size_budget_before_file_read(self):
        with tempfile.TemporaryDirectory() as root:
            file = Path(root) / "script.py"
            file.write_bytes(b"large")
            with patch.object(capture, "FILE_LIMIT", 2):
                with self.assertRaisesRegex(RuntimeError, "file_budget"):
                    capture.read_identity(file)

    def test_missing_and_directory_paths_are_refused(self):
        with tempfile.TemporaryDirectory() as root:
            with self.assertRaises(FileNotFoundError):
                capture.regular(Path(root) / "missing")
            with self.assertRaisesRegex(RuntimeError, "regular_file"):
                capture.regular(Path(root))

    def test_symlink_refused_even_if_target_exists(self):
        with tempfile.TemporaryDirectory() as root:
            target = Path(root) / "target"
            target.write_bytes(b"x")
            link = Path(root) / "alias"
            try:
                link.symlink_to(target)
            except (OSError, NotImplementedError):
                self.skipTest("symlink privilege unavailable")
            with self.assertRaisesRegex(RuntimeError, "alias_or_symlink"):
                capture.read_identity(link)

if __name__ == "__main__":
    unittest.main()
