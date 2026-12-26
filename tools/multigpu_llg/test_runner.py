"""Synthetic fixtures test orchestration only. They are never benchmark results."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from . import runner


def result(gpus=2, nx=16, ny=32, steps=3, warmup=1):
    return dict(schema=1, backend="cuda", precision="fp64", integrator="heun",
                gpus=gpus, parts=gpus, nx=nx, ny=ny, steps=steps, warmup=warmup,
                seconds_per_step=0.04 / gpus, demag_evaluations=2 * steps,
                distributed_evaluations=0 if gpus == 1 else 2 * steps,
                p2p_pairs=gpus * (gpus - 1), m_error=0.0, field_error=0.0,
                energy_error=0.0, torque_error=0.0, validated=True,
                pci_bus_ids=[f"0000:{i + 1:02x}:00.0" for i in range(gpus)])


class ValidationTests(unittest.TestCase):
    def validate(self, value):
        return runner.validate_result("other output\nLLG_JSON " + json.dumps(value),
                                      gpus=2, nx=16, ny=32, steps=3, warmup=1)

    def test_valid(self):
        self.assertEqual(self.validate(result()), result())

    def test_invalid_fields(self):
        for key, value in (("schema", True), ("gpus", 1), ("parts", 1), ("nx", 17),
                           ("steps", 4), ("warmup", 0), ("backend", "cpu"),
                           ("precision", "fp32"), ("integrator", "euler"),
                           ("validated", False), ("seconds_per_step", 0),
                           ("seconds_per_step", float("nan")), ("m_error", -1),
                           ("m_error", 10 ** 400),
                           ("field_error", float("inf")), ("energy_error", None),
                           ("m_error", 2.01e-10), ("field_error", 2.01e-10),
                           ("energy_error", 2.01e-9), ("torque_error", 2.01e-9),
                           ("pci_bus_ids", ["0000:01:00.0"]),
                           ("pci_bus_ids", ["0000:01:00.0", "00000000:01:00.0"]),
                           ("pci_bus_ids", ["0000:01:00.0", "invalid"]),
                           ("demag_evaluations", 5), ("distributed_evaluations", 0),
                           ("p2p_pairs", 0)):
            with self.subTest(key=key, value=value):
                bad = result()
                bad[key] = value
                with self.assertRaises(ValueError):
                    self.validate(bad)

    def test_invalid_lines(self):
        for stdout in ("", "LLG_JSON {", "LLG_JSON []", 'LLG_JSON {"schema":1,"schema":1}', "LLG_JSON {}\nLLG_JSON {}"):
            with self.subTest(stdout=stdout), self.assertRaises(ValueError):
                runner.validate_result(stdout, gpus=2, nx=16, ny=32, steps=3, warmup=1)

    def test_sizes(self):
        self.assertEqual(runner.parse_sizes("16x32, 2048X16"), [(16, 32), (2048, 16)])
        for value in ("", "15x32", "16x2049", "16x16,16x16", "16x16,"):
            with self.subTest(value=value), self.assertRaises(argparse.ArgumentTypeError):
                runner.parse_sizes(value)

    def test_error_limits_are_inclusive(self):
        value = result()
        value.update(runner.ERROR_LIMITS)
        self.validate(value)

    def test_pci_normalization_and_order(self):
        self.assertEqual(runner.normalize_pci("00000000:A1:00.0"), "0000:a1:00.0")
        self.assertEqual(runner.normalize_pci("00010000:A1:00.0"), "10000:a1:00.0")
        for value in (None, "bad", "0000:01:20.0", "0000:01:00.8"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                runner.normalize_pci(value)
        known = {"0000:01:00.0", "0000:02:00.0"}
        ordered = []
        runner.check_device_order(["0000:01:00.0"], known, ordered)
        runner.check_device_order(["0000:01:00.0", "0000:02:00.0"], known, ordered)
        for ids in (["0000:02:00.0"], ["0000:03:00.0"]):
            with self.subTest(ids=ids), self.assertRaises(ValueError):
                runner.check_device_order(ids, known, ordered)

    def test_summary_includes_range(self):
        samples = [dict(nx=16, ny=32, gpus=p, seconds_per_step=t)
                   for p in runner.GPU_COUNTS for t in (1 / p, 3 / p, 2 / p)]
        rows = runner.summarize(samples, [(16, 32)], 3)
        self.assertEqual(rows[1]["median_seconds_per_step"], 1)
        self.assertEqual(rows[1]["min_seconds_per_step"], 0.5)
        self.assertEqual(rows[1]["max_seconds_per_step"], 1.5)
        self.assertEqual(rows[1]["speedup"], 2)

    def test_topology_requires_distinct_devices(self):
        for text in ("", "0,GPU-a,Name,1,0000:01:00.0\n" * 4, "bad\n"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                runner.gpu_identities(text)


FAKE_NATIVE = r'''
import json, os, sys
args = sys.argv[1:]
def arg(name):
    return int(args[args.index(name) + 1])
p, x, y, steps, warm = (arg(n) for n in ("--gpus", "--nx", "--ny", "--steps", "--warmup"))
if os.environ.get("TEST_FAIL") == "native" and p == 2:
    print("synthetic native failure", file=sys.stderr)
    sys.exit(7)
d = dict(schema=1, backend="cuda", precision="fp64", integrator="heun",
         gpus=p, parts=p, nx=x, ny=y, steps=steps, warmup=warm,
         seconds_per_step=0.04 / p, demag_evaluations=2 * steps,
         distributed_evaluations=0 if p == 1 else 2 * steps,
         p2p_pairs=p * (p - 1), m_error=0, field_error=0, energy_error=0,
         torque_error=0, pci_bus_ids=[f"0000:{i + 1:02x}:00.0" for i in range(p)],
         validated=True, visible=os.environ.get("CUDA_VISIBLE_DEVICES"))
if os.environ.get("TEST_FAIL") == "order" and p == 4:
    d["pci_bus_ids"].reverse()
if os.environ.get("TEST_FAIL") == "unknown" and p == 2:
    d["pci_bus_ids"][1] = "0000:ff:00.0"
if os.environ.get("TEST_FAIL") == "torque" and p == 2:
    d["torque_error"] = 3e-9
if os.environ.get("TEST_FAIL") == "malformed" and p == 2:
    print("LLG_JSON {")
else:
    print("LLG_JSON " + json.dumps(d))
'''


FAKE_SMI = r'''
import os, sys
if os.environ.get("TEST_FAIL") == "smi":
    print("synthetic topology failure", file=sys.stderr)
    sys.exit(4)
if sys.argv[1:] == ["topo", "-m"]:
    print("synthetic topology")
else:
    for i in range(4):
        print(f"{i}, GPU-{i}, Test GPU, 123, 00000000:0{i + 1}:00.0")
'''


@unittest.skipUnless(os.name == "posix", "executable fixtures require POSIX")
class IntegrationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for name, body in (("native", FAKE_NATIVE), ("nvidia-smi", FAKE_SMI)):
            path = self.root / name
            path.write_text("#!" + sys.executable + "\n" + body, encoding="utf-8")
            path.chmod(0o755)
        self.env = dict(os.environ, PATH=str(self.root) + os.pathsep + os.environ.get("PATH", ""),
                        CUDA_VISIBLE_DEVICES="3,2,1,0", SLURM_JOB_ID="12345")

    def invoke(self, fail=None):
        env = self.env.copy()
        if fail:
            env["TEST_FAIL"] = fail
        return subprocess.run(
            [sys.executable, "-B", "-m", "tools.multigpu_llg",
             "--binary", str(self.root / "native"), "--output", str(self.root / "out"),
             "--sizes", "16x32", "--steps", "3", "--warmup", "1", "--repeats", "3"],
            cwd=runner.ROOT, env=env, capture_output=True, text=True, check=False)

    def test_success_and_rotation(self):
        completed = self.invoke()
        self.assertEqual(completed.returncode, 0, completed.stderr)
        output = self.root / "out"
        manifest = json.loads((output / "manifest.json").read_text())
        self.assertEqual(manifest["status"], "success")
        self.assertEqual(manifest["slurm_job_id"], "12345")
        self.assertEqual(manifest["cuda_visible_devices"], "3,2,1,0")
        self.assertEqual(len(manifest["binary_sha256"]), 64)
        self.assertEqual(len(manifest["gpus"]), 4)
        self.assertEqual(manifest["visible_pci_bus_ids"],
                         [f"0000:{i + 1:02x}:00.0" for i in range(4)])
        events = [json.loads(line) for line in (output / "events.jsonl").read_text().splitlines()]
        self.assertEqual([e["gpus"] for e in events if e["kind"] == "llg"],
                         [1, 2, 4, 2, 4, 1, 4, 1, 2])
        for event in events:
            if event["kind"] == "llg":
                payload = json.loads(event["stdout"].split("LLG_JSON ")[1])
                self.assertEqual(payload["visible"], "3,2,1,0")
        rows = json.loads((output / "summary.json").read_text())
        self.assertEqual([row["speedup"] for row in rows], [1, 2, 4])
        self.assertEqual([row["efficiency"] for row in rows], [1, 1, 1])
        self.assertEqual([row["min_seconds_per_step"] for row in rows],
                         [row["max_seconds_per_step"] for row in rows])
        self.assertTrue((output / "summary.csv").is_file())
        second = self.invoke()
        self.assertNotEqual(second.returncode, 0)
        self.assertEqual(json.loads((output / "manifest.json").read_text())["status"], "success")

    def test_failures_preserve_diagnostics_without_summary(self):
        for failure in ("native", "malformed", "smi", "order", "unknown", "torque"):
            with self.subTest(failure=failure):
                # Each run gets an independent output directory.
                output = self.root / "out"
                completed = self.invoke(failure)
                self.assertNotEqual(completed.returncode, 0)
                self.assertIn("Benchmark failed", completed.stderr)
                manifest = json.loads((output / "manifest.json").read_text())
                self.assertEqual(manifest["status"], "failed")
                self.assertTrue((output / "events.jsonl").stat().st_size)
                self.assertFalse((output / "summary.json").exists())
                self.assertFalse((output / "summary.csv").exists())
                for file in output.iterdir():
                    file.unlink()
                output.rmdir()

    def test_slurm_launcher_rejects_missing_allocation(self):
        env = self.env.copy()
        for key in ("SLURM_JOB_ID", "SLURM_JOB_NUM_NODES", "SLURM_NTASKS"):
            env.pop(key, None)
        completed = subprocess.run(["bash", str(Path(__file__).with_name("proxima.sh"))],
                                   env=env, capture_output=True, text=True, check=False)
        self.assertEqual(completed.returncode, 2)
        self.assertIn("Slurm", completed.stderr)


if __name__ == "__main__":
    unittest.main()
