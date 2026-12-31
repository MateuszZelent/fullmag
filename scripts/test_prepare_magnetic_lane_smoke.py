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
            self.assertIn('slice_coordinate_m=SLICE_Z_M', source)
            if engine == "fem":
                self.assertIn('topology="tetrahedral", order=1', source)
                self.assertNotIn('topology="prismatic"', source)
            self.assertEqual(info["lanes"][lane]["device"], device)
        self.assertGreaterEqual(MODULE.STEPS // MODULE.SAMPLE_STEPS, 3)

    def test_domains_contain_film_and_slice_is_inside_first_layer(self):
        for lane, (engine, _) in MODULE.LANES.items():
            with self.subTest(lane=lane):
                tree = ast.parse(MODULE.render(lane, Path("/tmp/magnetic-lane-test-results")))
                assignments = {
                    node.targets[0].id: node.value
                    for node in tree.body
                    if isinstance(node, ast.Assign) and len(node.targets) == 1
                    and isinstance(node.targets[0], ast.Name)
                }
                film = ast.literal_eval(assignments["FILM_SIZE_M"])
                domain_node = assignments["DOMAIN_SIZE_M"]
                domain = film if isinstance(domain_node, ast.Name) else ast.literal_eval(domain_node)
                z = ast.literal_eval(assignments["SLICE_Z_M"])
                calls = [node for node in ast.walk(tree) if isinstance(node, ast.Call)]
                universe = next(node for node in calls if isinstance(node.func, ast.Attribute)
                                and node.func.attr == "universe")
                box = next(node for node in calls if isinstance(node.func, ast.Attribute)
                           and node.func.attr == "Box")
                self.assertEqual(next(kw.value.id for kw in universe.keywords if kw.arg == "size"), "DOMAIN_SIZE_M")
                self.assertEqual(next(kw.value.id for kw in box.keywords if kw.arg == "size"), "FILM_SIZE_M")
                self.assertEqual(film, MODULE.FILM_SIZE_M)
                self.assertAlmostEqual(z / film[2], -0.25)
                mesh_calls = [
                    node for node in calls if isinstance(node.func, ast.Attribute)
                    and node.func.attr == "mesh" and isinstance(node.func.value, ast.Attribute)
                    and node.func.value.attr == "universe"
                ]
                if engine == "fem":
                    self.assertTrue(all(outer > inner for outer, inner in zip(domain, film)))
                    self.assertEqual(domain, MODULE.FEM_DOMAIN_SIZE_M)
                    self.assertEqual(len(mesh_calls), 1)
                    self.assertEqual(
                        next(ast.literal_eval(kw.value) for kw in mesh_calls[0].keywords if kw.arg == "grading"),
                        "geometric",
                    )
                else:
                    self.assertEqual(domain, film)
                    self.assertFalse(mesh_calls)
                entry = MODULE.manifest(Path("/tmp/magnetic-lane-test-results"))["lanes"][lane]
                self.assertEqual(entry["domain_size_m"], list(domain))
                self.assertEqual(entry["film_size_m"], list(film))
                self.assertEqual(entry["slice_coordinate_m"], z)
                self.assertEqual(entry["slice_bounds_uv_m"], [-film[0]/2, film[0]/2, -film[1]/2, film[1]/2])

    def test_held_variants_preserve_each_lane_and_wait_for_solve(self):
        root = Path("/tmp/magnetic-lane-test-results")
        for lane in MODULE.LANES:
            with self.subTest(lane=lane):
                normal = MODULE.render(lane, root)
                held = MODULE.render(lane, root, held=True)
                self.assertNotIn(".wait_for_solve(True)", normal)
                expected, dt_s = (1_600, 1e-16) if MODULE.LANES[lane][0] == "fem" else (40_000, 2e-16)
                if MODULE.LANES[lane][0] == "fem":
                    self.assertAlmostEqual(expected * dt_s, 160e-15, delta=1e-28)
                expected_source = normal.replace("STEPS = 8\nSAMPLE_STEPS = 2",
                                                 f"STEPS = {expected}\nSAMPLE_STEPS = {expected // 4}")
                expected_source = expected_source.replace("DT_S = 2e-15", f"DT_S = {dt_s!r}")
                self.assertTrue(held.startswith(expected_source))
                self.assertTrue(held.endswith("study.interactive(True)\nstudy.wait_for_solve(True)\n"))
                tree = ast.parse(held)
                values = {n.targets[0].id: ast.literal_eval(n.value) for n in tree.body
                          if isinstance(n, ast.Assign) and len(n.targets) == 1
                          and isinstance(n.targets[0], ast.Name)
                          and n.targets[0].id in ("STEPS", "SAMPLE_STEPS")}
                self.assertEqual(values, {"STEPS": expected, "SAMPLE_STEPS": expected // 4})
                lane_info = MODULE.manifest(root, held=True)["lanes"][lane]
                self.assertEqual(lane_info["steps"], expected)
                self.assertEqual(lane_info["sample_steps"], expected // 4)
                self.assertEqual(lane_info["sample_period_s"], expected // 4 * dt_s)
                self.assertEqual(lane_info["dt_s"], dt_s)
        with tempfile.TemporaryDirectory(prefix="magnetic-lane-held-", dir="/tmp") as tmp:
            root = Path(tmp)
            subprocess.run([sys.executable, "-B", str(SCRIPT), "--held", "--output-dir", str(root / "scripts"),
                            "--results-dir", str(root / "results")], check=True, capture_output=True)
            data = json.loads((root / "scripts/magnetic-lanes.json").read_text())
            self.assertTrue(data["held_for_solve"])
            for lane in MODULE.LANES:
                self.assertIn(".wait_for_solve(True)", (root / f"scripts/{lane}.py").read_text())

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
