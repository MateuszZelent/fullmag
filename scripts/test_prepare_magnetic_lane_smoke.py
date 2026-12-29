"""Check generated smoke scripts without importing or running Fullmag."""
import ast
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parent / "analysis/prepare_magnetic_lane_smoke.py"
SPEC = importlib.util.spec_from_file_location("prepare_magnetic_lane_smoke", SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class MagneticLaneSmokePreparationTests(unittest.TestCase):
    def test_explicit_lanes_and_physical_sampling(self):
        root = Path("/tmp/magnetic-lane-test-results")
        info = MODULE.manifest(root)
        self.assertEqual(set(info["lanes"]), {"fdm_gpu", "fem_cpu", "fem_gpu"})
        for lane, (engine, device) in MODULE.LANES.items():
            source = MODULE.render(lane, root)
            tree = ast.parse(source)
            calls = [node for node in ast.walk(tree) if isinstance(node, ast.Call)]
            device_calls = [c for c in calls if isinstance(c.func, ast.Attribute) and c.func.attr == "device"]
            self.assertEqual(len(device_calls), 1)
            self.assertEqual(ast.literal_eval(device_calls[0].args[0]), device)
            engine_calls = [c for c in calls if isinstance(c.func, ast.Attribute) and c.func.attr == "engine"]
            self.assertEqual(ast.literal_eval(engine_calls[0].args[0]), engine)
            self.assertIn('analysis_device="cpu"', source)
            self.assertIn('storage="replayable"', source)
            self.assertIn('fix_dt=DT_S', source)
            self.assertIn('FieldAutosave("m"', source)
            self.assertIn('slice_coordinate_m=-1.5e-9', source)
            if engine == "fem":
                self.assertIn('topology="tetrahedral", order=1', source)
                self.assertNotIn('topology="prismatic"', source)
            self.assertEqual(info["lanes"][lane]["device"], device)
        self.assertGreaterEqual(MODULE.STEPS // MODULE.SAMPLE_STEPS, 3)

    def test_cli_writes_only_in_temporary_directory_and_refuses_overwrite(self):
        with tempfile.TemporaryDirectory(prefix="magnetic-lane-smoke-", dir="/tmp") as tmp:
            root = Path(tmp)
            command = [sys.executable, "-B", str(SCRIPT), "--output-dir", str(root / "scripts"),
                       "--results-dir", str(root / "results")]
            subprocess.run(command, check=True, capture_output=True, text=True)
            generated = root / "scripts"
            self.assertEqual(len(list(generated.glob("*.py"))), 3)
            manifest = json.loads((generated / "magnetic-lanes.json").read_text())
            self.assertEqual(len(manifest["lanes"]), 3)
            self.assertFalse((root / "results").exists())
            second = subprocess.run(command, capture_output=True, text=True)
            self.assertNotEqual(second.returncode, 0)
            for path in generated.glob("*.py"):
                ast.parse(path.read_text(), filename=str(path))


if __name__ == "__main__":
    unittest.main()
