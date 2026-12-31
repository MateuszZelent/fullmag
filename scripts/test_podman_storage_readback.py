"""Read back isolated DEV results without invoking a launcher or changing a file."""
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest

from podman_storage_readback import readback, verify_response


@unittest.skipUnless(os.name == "posix", "Podman result readback uses nofollow files")
class ReadbackTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name).resolve()
        self.source = root / "case.py"
        self.source.write_bytes(b"fixture")
        self.run = "run-live-" + "7" * 64
        self.sha = hashlib.sha256(b"fixture").hexdigest()
        self.artifacts = root / "case.zarr" / self.run / "relax-1-attempt-1"
        self.artifacts.mkdir(parents=True)
        for group in (self.artifacts, self.artifacts.parent, self.artifacts.parent.parent):
            (group / ".zattrs").write_text("{}")
            (group / ".zgroup").write_text('{"zarr_format":2}')
        identity = dict(backend="fdm", device="gpu", mode="strict", precision="double")
        self.record = dict(schema="fullmag.run_manifest.v1", status="completed", run_id=self.run + "-1",
                           requested=identity, resolved=dict(identity),
                           source=dict(kind="project", sha256="d"*64, project_id="case", revision=1),
                           outputs=[dict(kind="field", path="m_final.json"),
                                    dict(kind="storage_receipt", path="output-storage.json")])
        self.save()
        self.field = self.artifacts / "m_final.json"
        self.field.write_text('{"values":[0,1]}')
        resolved = dict(run_id=self.run + "-1", data_format="zarr",
                        output_dir="/opt/fullmag/script-output/case.zarr/" + self.run + "/" + self.artifacts.name)
        (self.artifacts / "run.json").write_text(json.dumps(dict(
            schema="fullmag.accepted_project_output.v1", resolved_output_storage=resolved)))
        (self.artifacts / "output-storage.json").write_text(json.dumps(dict(
            schema="fullmag.output_storage.resolved.v1", state="succeeded", resolved=resolved)))

    def save(self):
        (self.artifacts / "fullmag-run.json").write_text(json.dumps(self.record))

    def test_digest_tracks_data_and_missing_paths_do_not_pass(self):
        before = readback(self.source, self.run, self.sha)
        self.assertFalse(before["authorizes_deletion"])
        self.assertEqual(readback(self.source, self.run, self.sha, before["sha256"]), before)
        self.field.write_text('{"values":[1,0]}')
        with self.assertRaises(ValueError):
            readback(self.source, self.run, self.sha, before["sha256"])
        self.field.unlink()
        with self.assertRaises(ValueError):
            readback(self.source, self.run, self.sha)

    def test_reject_foreign_source_device_fallback_and_escaped_output(self):
        with self.assertRaises(ValueError):
            readback(self.source, self.run, "0"*64)
        self.record["resolved"]["device"] = "cpu"
        self.save()
        with self.assertRaises(ValueError):
            readback(self.source, self.run, self.sha)
        self.record["resolved"]["device"] = "gpu"
        self.record["outputs"][0]["path"] = "../m_final.json"
        self.save()
        with self.assertRaises(ValueError):
            readback(self.source, self.run, self.sha)

    def test_active_writer_symlink_or_extra_attempt_blocks_proof(self):
        lock = self.artifacts / ".fullmag-active.lock"
        lock.touch()
        with self.assertRaises(ValueError):
            readback(self.source, self.run, self.sha)
        lock.unlink()
        extra = self.artifacts / "extra"
        extra.symlink_to(self.field)
        with self.assertRaises(ValueError):
            readback(self.source, self.run, self.sha)
        extra.unlink()
        (self.artifacts.parent / "second").mkdir()
        with self.assertRaises(ValueError):
            readback(self.source, self.run, self.sha)

    def test_receipt_must_still_point_at_this_attempt(self):
        path = self.artifacts / "run.json"
        value = json.loads(path.read_bytes())
        value["resolved_output_storage"]["output_dir"] = "/foreign"
        path.write_text(json.dumps(value))
        with self.assertRaisesRegex(ValueError, "binding"):
            readback(self.source, self.run, self.sha)

    def test_reject_failed_result_even_with_payload_present(self):
        self.record["status"] = "failed"
        self.save()
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            readback(self.source, self.run, self.sha)

    def test_large_field_bytes_do_not_use_the_document_reader(self):
        from docker_activation_history_policy import MAX_DOCUMENT_BYTES
        self.field.write_bytes(b"X" * (MAX_DOCUMENT_BYTES + 1))
        previous = readback(self.source, self.run, self.sha)
        (self.artifacts.parents[1] / ".zattrs").write_text('{"added":1}')
        with self.assertRaisesRegex(ValueError, "differs"):
            readback(self.source, self.run, self.sha, previous["sha256"])

    def _response(self):
        root = self.artifacts
        (root / "scalars.csv").write_bytes(b"step,time\n1,0\n")
        for path, width, name in (("vector_xyz_complex", 3, "vector_xyz.bin"),
                                  ("vector_tangent_complex", 2, "vector.bin")):
            arr = root / "response/field_payloads.zarr/frequency_0000" / path
            arr.mkdir(parents=True)
            data = bytes(width * 2 * 8)
            (arr / "0.0.0").write_bytes(data)
            (arr / ".zarray").write_text(json.dumps(dict(zarr_format=2, shape=[1,width,2],
                        chunks=[1,width,2], order="C", dtype="<f8", compressor=None, filters=None)))
            dest = root / "response/field_payloads/frequency_0000" / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(data)
        return root, arr, dest, data

    def test_all_frequency_arrays_must_agree_with_their_binary_copy_and_manifest(self):
        from shutil import copytree
        root, *_ = self._response()
        for store in ("field_payloads.zarr", "field_payloads"):
            base = root / "response" / store
            copytree(base / "frequency_0000", base / "frequency_0001")
        paths = ["response/frequency_points/frequency_0000.json",
                 "response/frequency_points/frequency_0001.json"]
        manifest = {"diagnostics": {"completed_frequency_point_count": 2},
                    "artifacts": {"frequency_point_paths": paths}}
        self.assertEqual(verify_response(root, manifest)["values"], 20)
        for count, names in ((True, paths[:1]), (1, paths[:1]), (2, paths[::-1]),
                             (2, paths[:1] * 2), (3, paths), (None, paths)):
            with self.subTest(count=count, paths=names), self.assertRaises(ValueError):
                verify_response(root, {"diagnostics": {"completed_frequency_point_count": count},
                                       "artifacts": {"frequency_point_paths": names}})
        other = root / "response/field_payloads/frequency_0001/vector.bin"
        other.write_bytes(b"!" * other.stat().st_size)
        with self.assertRaisesRegex(ValueError, "Mismatched response data"):
            verify_response(root, manifest)

    def test_binary_and_zarr_response_must_agree(self):
        root, arr, dest, data = self._response()
        manifest = {"diagnostics": {"completed_frequency_point_count": 1},
                    "artifacts": {"frequency_point_paths": ["response/frequency_points/frequency_0000.json"]}}
        self.assertEqual(verify_response(root, manifest)["values"], 10)
        metadata = arr / ".zarray"
        spec = json.loads(metadata.read_bytes())
        spec["shape"][0] = spec["chunks"][0] = 2
        metadata.write_text(json.dumps(spec))
        dest.write_bytes(data * 2)
        (arr / "0.0.0").write_bytes(data * 2)
        with self.assertRaisesRegex(ValueError, "node counts"):
            verify_response(root, manifest)
        spec["shape"][0] = spec["chunks"][0] = 1
        metadata.write_text(json.dumps(spec))
        (arr / "0.0.0").write_bytes(data)
        dest.write_bytes(b"!" * len(data))
        with self.assertRaises(ValueError):
            verify_response(root, manifest)

    def test_large_finite_vector_stream_is_not_a_json_document(self):
        from podman_storage_readback import vector_digest
        path = self.artifacts / "vector.bin"
        size = 9 * 1024**2
        with path.open("wb") as stream:
            stream.truncate(size)
        self.assertEqual(vector_digest(path, size), hashlib.sha256(bytes(size)).hexdigest())
        with path.open("r+b") as stream:
            stream.seek(size - 8)
            stream.write(bytes.fromhex("000000000000f87f"))
        with self.assertRaisesRegex(ValueError, "Nonfinite"):
            vector_digest(path, size)
