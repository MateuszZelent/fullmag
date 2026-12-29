import hashlib
import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from fullmag.live import ArtifactIntegrityError, verify_shared_delivery
from fullmag.live.shared_delivery import _digest


class DeliveryTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        intent = dict(method="fdm", precision="double", device="cpu")
        self.input = dict(run_id="r", execution=intent, resolved_device="cpu",
                          require_final=False, budget_bytes=8000000)
        script = b"example"
        source = hashlib.sha256(script).hexdigest()
        resolved = dict(backend="fdm", device="cpu", precision="double", mode="strict", fallback=None)
        report = dict(schema="fullmag.run_manifest.v1", status="completed", run_id="native",
                      source=dict(sha256=source), resolved=resolved)
        files = []
        for name, data in {
            "input.json": json.dumps(self.input, sort_keys=True, separators=(",", ":")).encode(),
            "stage.py": script,
            "results.zarr/fullmag-run.json": json.dumps(report).encode(),
        }.items():
            path = self.root / name
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(data)
            digest = hashlib.sha256(data).hexdigest()
            files.append(dict(path=name, size=len(data), sha256=digest, parts=[digest]))
        self.manifest = dict(schema="fullmag.runner_output.v1", execution_id="e", run_id="r",
                             input_sha256=_digest(self.input), script_sha256=source,
                             solver_run_id="native", files=files, requested=intent, resolved=resolved)
        self.step = dict(state="completed", execution_id="e", run_id="r",
                         input_sha256=_digest(self.input), manifest_sha256=_digest(self.manifest))

    def verify(self):
        return verify_shared_delivery(self.root, snapshot=self.input, step=self.step, manifest=self.manifest)

    def test_roundtrip_and_same_size_corruption(self):
        self.assertEqual(self.verify()["run_id"], "native")
        (self.root / "stage.py").write_bytes(b"changed")
        with self.assertRaises(ArtifactIntegrityError):
            self.verify()

    def test_swapped_execution(self):
        self.step["execution_id"] = "other"
        with self.assertRaises(ArtifactIntegrityError):
            self.verify()

    def test_missing_provenance(self):
        self.manifest["files"].pop()
        self.step["manifest_sha256"] = _digest(self.manifest)
        with self.assertRaises(ArtifactIntegrityError):
            self.verify()

    def test_unsafe_path(self):
        self.manifest["files"][0]["path"] = "../input.json"
        self.step["manifest_sha256"] = _digest(self.manifest)
        with self.assertRaises(ArtifactIntegrityError):
            self.verify()
