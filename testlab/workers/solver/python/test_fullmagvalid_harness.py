"""Regression checks for the native evidence consumed by the FullMagValid worker."""
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from fullmagvalid_harness import _read_native_stage_provenance, execute_captured_study


GPU_A = "GPU-11111111-1111-1111-1111-111111111111"
GPU_B = "GPU-22222222-2222-2222-2222-222222222222"


def native_records(root, *, run_id="py-10-1", gpu=GPU_B):
    storage = {"run_id": run_id, "output_dir": str(root), "data_format": "zarr"}
    resolution = {"backend": "fdm", "device": "gpu" if gpu else "cpu", "precision": "double", "mode": "strict"}
    provider = {
        "execution_engine": "cuda_fdm" if gpu else "cpu_reference", "precision": "double",
        "resolved_integrator": "heun",
        "execution_resolution": {"resolved_execution": resolution, "fallback_occurred": False, "fallback_reason": None},
    }
    if gpu:
        provider.update(device_name="GPU B", gpu_selection={"resolved_gpu_uuid": gpu, "resolved_gpu_name": "GPU B"})
    metadata = {"status": "completed", "execution_provenance": provider,
                "problem_meta": {"runtime_metadata": {"resolved_output_storage": storage.copy()}}}
    return metadata, {"schema": "fullmag.output_storage.resolved.v1", "state": "succeeded", "resolved": storage}


def write_records(root, metadata, receipt):
    root.mkdir(exist_ok=True)
    if metadata is not None:
        (root / "metadata.json").write_text(json.dumps(metadata), encoding="utf-8")
    if receipt is not None:
        (root / "output-storage.json").write_text(json.dumps(receipt), encoding="utf-8")


class NativeStageEvidenceTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name).resolve()

    def execute_gpu_stages(self, *records, allocated=""):
        runtime = SimpleNamespace(backend_target="fdm", device_target="gpu", execution_precision="double", execution_mode="strict")
        problem = SimpleNamespace(runtime=runtime)
        cases = iter(records)

        class Simulation:
            def __init__(self, _):
                pass

            def run(self, *, until, output_dir):
                root = Path(output_dir)
                write_records(root, *next(cases)(root))
                # Simulation.run carries these three fields forward from the caller.
                return SimpleNamespace(status="completed", output_dir=output_dir, backend="fdm", mode="strict", precision="double",
                                       steps=[{"time": until, "mx": 1., "my": 0., "mz": 0.}])

        stages = [SimpleNamespace(stage_id=f"stage_{i}", problem=problem, default_until_seconds=1e-12)
                  for i in range(len(records))]
        spec = {"device": "gpu", "discretization": "fdm", "precision": "double", "execution_mode": "strict"}
        inventory = subprocess.CompletedProcess(["nvidia-smi"], 0, f"{GPU_A}, GPU A\n{GPU_B}, GPU B\n", "")
        with patch.dict(os.environ, {"TESTLAB_ALLOCATED_GPU_UUID": allocated}, clear=True), patch("subprocess.run", return_value=inventory):
            output = execute_captured_study(fm_module=SimpleNamespace(Simulation=Simulation), captured_stages=stages,
                                            workspace_problem=None, script_globals={}, out_dir=self.root, spec=spec)
        return json.loads(output.read_text(encoding="utf-8"))

    def test_completed_run_uses_the_bound_device_even_if_another_is_listed_first(self):
        result = self.execute_gpu_stages(native_records, allocated=GPU_B)
        self.assertEqual((result["confirmed_gpu_uuid"], result["confirmed_gpu_model"]), (GPU_B, "GPU B"))
        self.assertEqual(result["resolved_solver_spec"]["integrator"], "heun")
        self.assertEqual(result["run_id"], "py-10-1")

    def test_binary_identity_requires_matching_native_metadata_in_every_stage(self):
        identity = {"git_commit": "a" * 40, "built_at_utc": "2026-12-09T12:00:00Z",
                    "worktree_state": "clean", "source_snapshot_sha256": "1" * 64}

        def with_identity(value):
            def records(out):
                metadata, receipt = native_records(out)
                metadata["build_identity"] = value
                return metadata, receipt
            return records

        first = with_identity(identity)
        result = self.execute_gpu_stages(first, first)
        self.assertEqual(result["build_identity"], identity)
        missing = self.execute_gpu_stages(native_records, first)
        self.assertIsNone(missing["build_identity"])
        unknown = self.execute_gpu_stages(with_identity({**identity, "git_commit": "unknown"}))
        self.assertIsNone(unknown["build_identity"])
        with self.assertRaisesRegex(RuntimeError, "different native builds"):
            self.execute_gpu_stages(first, with_identity({**identity, "git_commit": "b" * 40}))

    def test_wrong_device_on_an_earlier_stage_cannot_be_hidden_by_the_final_stage(self):
        with self.assertRaises(RuntimeError):
            self.execute_gpu_stages(native_records, lambda out: native_records(out, gpu=GPU_A), allocated=GPU_A)

    def test_multiple_unconstrained_gpu_stages_do_not_claim_one_physical_uuid(self):
        result = self.execute_gpu_stages(native_records, lambda out: native_records(out, gpu=GPU_A))
        self.assertNotIn("confirmed_gpu_uuid", result)
        self.assertNotIn("gpu_uuid", result["resolved_solver_spec"])

    def test_requested_device_and_smi_inventory_cannot_replace_missing_metadata(self):
        result = self.execute_gpu_stages(lambda out: ({}, native_records(out)[1]), allocated=GPU_A)
        self.assertEqual(result["run_id"], "py-10-1")
        self.assertFalse(result["provenance_verified"])
        self.assertIsNone(result["resolved_solver_spec"])
        self.assertNotIn("confirmed_gpu_uuid", result)

    def test_incomplete_earlier_stage_cannot_borrow_the_last_stage_provenance(self):
        result = self.execute_gpu_stages(lambda out: (None, native_records(out)[1]), native_records, allocated=GPU_B)
        self.assertEqual(result["run_id"], "py-10-1")
        self.assertFalse(result["provenance_verified"])
        self.assertIsNone(result["resolved_solver_spec"])

    def test_model_without_uuid_remains_unidentified(self):
        def model_only(out):
            metadata, storage = native_records(out)
            del metadata["execution_provenance"]["gpu_selection"]
            return metadata, storage

        result = self.execute_gpu_stages(model_only)
        self.assertEqual(result["confirmed_gpu_model"], "GPU B")
        self.assertNotIn("confirmed_gpu_uuid", result)
        constrained = self.execute_gpu_stages(model_only, allocated=GPU_A)
        self.assertFalse(constrained["provenance_verified"])
        self.assertNotIn("confirmed_gpu_uuid", constrained)

    def test_only_the_output_directory_returned_after_a_collision_is_read(self):
        old, selected = self.root / "stage", self.root / "stage-py-20-2-0"
        write_records(old, *native_records(old, run_id="py-10-1"))
        write_records(selected, *native_records(selected, run_id="py-20-2", gpu=None))
        record = _read_native_stage_provenance(SimpleNamespace(output_dir=selected), old)
        self.assertEqual((record["run_id"], record["device"]), ("py-20-2", "cpu"))
        self.assertIsNone(record["gpu_uuid"])

    def test_mismatched_nonterminal_or_incomplete_storage_cannot_verify_a_run(self):
        for fault in ("run", "path", "state", "missing_receipt", "missing_metadata_identity"):
            with self.subTest(fault=fault):
                root = self.root / fault
                metadata, receipt = native_records(root)
                if fault == "run":
                    receipt["resolved"]["run_id"] = "py-other"
                elif fault == "path":
                    receipt["resolved"]["output_dir"] = str(self.root)
                elif fault == "state":
                    receipt["state"] = "running"
                elif fault == "missing_receipt":
                    receipt = None
                else:
                    del metadata["problem_meta"]["runtime_metadata"]["resolved_output_storage"]
                write_records(root, metadata, receipt)
                if fault.startswith("missing_"):
                    observed = _read_native_stage_provenance(SimpleNamespace(output_dir=root), root)
                    self.assertIsNone(observed["device"])
                    self.assertEqual(observed["run_id"], "py-10-1" if receipt else None)
                else:
                    with self.assertRaises(RuntimeError):
                        _read_native_stage_provenance(SimpleNamespace(output_dir=root), root)

    def test_retained_flat_cpu_metadata_preserves_only_observed_fields(self):
        metadata = {"status": "completed", "execution_provenance": {"execution_engine": "fem_cpu_native",
                    "precision": "double", "resolved_integrator": "rk45", "device_name": "mfem_cpu_mesh_ready"}}
        write_records(self.root, metadata, None)
        result = _read_native_stage_provenance(SimpleNamespace(output_dir=self.root), self.root)
        self.assertEqual((result["backend"],result["device"],result["precision"],result["integrator"]), ("fem","cpu","double","rk45"))
        self.assertIsNone(result["gpu_model"])
        self.assertIsNone(result["run_id"])


if __name__ == "__main__":
    unittest.main()
