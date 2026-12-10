"""Regression checks for the native evidence consumed by the FullMagValid worker."""
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from fullmagvalid_harness import _read_native_stage_provenance, _read_zarr_final_magnetization, execute_captured_study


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

    def test_emits_m_norm_final_and_final_m_summary_from_steps(self):
        self.execute_gpu_stages(native_records, allocated=GPU_B)
        obs = json.loads((self.root / "observables.json").read_text(encoding="utf-8"))
        self.assertAlmostEqual(obs["mx_final"], 1.0)
        self.assertAlmostEqual(obs["my_final"], 0.0)
        self.assertAlmostEqual(obs["mz_final"], 0.0)
        self.assertAlmostEqual(obs["m_norm_final"], 1.0)
        summary_path = self.root / "final_m_summary.json"
        self.assertTrue(summary_path.is_file())
        summary = json.loads(summary_path.read_text(encoding="utf-8"))
        self.assertEqual(summary["source"], "steps")
        self.assertAlmostEqual(summary["m_norm_final"], 1.0)

    def test_falls_back_to_final_magnetization_active_cells_when_steps_omit_m(self):
        runtime = SimpleNamespace(backend_target="fdm", device_target="cpu", execution_precision="double", execution_mode="strict")
        problem = SimpleNamespace(runtime=runtime)

        class RelaxSim:
            def __init__(self, _):
                pass

            def run(self, *, until, output_dir):
                root = Path(output_dir)
                write_records(root, *native_records(root, gpu=None))
                return SimpleNamespace(
                    status="completed",
                    output_dir=output_dir,
                    backend="fdm",
                    mode="strict",
                    precision="double",
                    steps=[{"time": until, "e_total": -2.5e-18}],
                    # Moment weights 3:1 would give +0.5. The vectors cannot determine them.
                    final_magnetization=[[0., 0., 1.], [0., 0., 0.], [0., 0., -1.]],
                )

        stages = [SimpleNamespace(stage_id="relax_1", problem=problem, default_until_seconds=1e-12)]
        spec = {"device": "cpu", "discretization": "fdm", "precision": "double", "execution_mode": "strict"}
        execute_captured_study(
            fm_module=SimpleNamespace(Simulation=RelaxSim),
            captured_stages=stages,
            workspace_problem=None,
            script_globals={},
            out_dir=self.root,
            spec=spec,
        )
        obs = json.loads((self.root / "observables.json").read_text(encoding="utf-8"))
        self.assertNotIn("mx_final", obs)
        self.assertNotIn("m_norm_final", obs)
        summary = json.loads((self.root / "final_m_summary.json").read_text(encoding="utf-8"))
        self.assertEqual(summary["canonical_status"], "missing_moment_weights")
        self.assertEqual(summary["source"], "final_magnetization")
        self.assertAlmostEqual(summary["active_point_mean"][2], 0.0)
        self.assertEqual(summary["point_count"], 3)
        self.assertEqual(summary["active_point_count"], 2)
        self.assertAlmostEqual(summary["norm_error_max"], 0.0)

    def test_falls_back_to_zarr_magnetization_dataset_when_steps_and_final_m_absent(self):
        import struct

        runtime = SimpleNamespace(backend_target="fdm", device_target="cpu", execution_precision="double", execution_mode="strict")
        problem = SimpleNamespace(runtime=runtime)

        class ZarrOnlySim:
            def __init__(self, _):
                pass

            def run(self, *, until, output_dir):
                root = Path(output_dir)
                write_records(root, *native_records(root, gpu=None))
                m_dir = root / "fields.zarr" / "m"
                m_dir.mkdir(parents=True, exist_ok=True)
                (root / "fields.zarr" / ".zgroup").write_text(json.dumps({"zarr_format": 2}), encoding="utf-8")
                (m_dir / ".zarray").write_text(
                    json.dumps(
                        {
                            "zarr_format": 2,
                            "shape": [2, 2, 3],
                            "chunks": [2, 2, 3],
                            "dtype": "<f8",
                            "compressor": None,
                            "fill_value": 0.0,
                            "order": "C",
                            "filters": None,
                        }
                    ),
                    encoding="utf-8",
                )
                # Frame 0: (1, 0, 0); Frame 1 (final): (0.6, 0.8, 0.0) and (0.6, 0.8, 0.0)
                vals = [
                    1.0, 0.0, 0.0, 1.0, 0.0, 0.0,
                    0.6, 0.8, 0.0, 0.6, 0.8, 0.0,
                ]
                (m_dir / "0.0.0").write_bytes(struct.pack("<12d", *vals))
                return SimpleNamespace(
                    status="completed",
                    output_dir=output_dir,
                    backend="fdm",
                    mode="strict",
                    precision="double",
                    steps=[{"time": until, "e_total": -1.0e-18}],
                    final_magnetization=None,
                )

        stages = [SimpleNamespace(stage_id="relax_zarr", problem=problem, default_until_seconds=1e-12)]
        spec = {"device": "cpu", "discretization": "fdm", "precision": "double", "execution_mode": "strict"}
        execute_captured_study(
            fm_module=SimpleNamespace(Simulation=ZarrOnlySim),
            captured_stages=stages,
            workspace_problem=None,
            script_globals={},
            out_dir=self.root,
            spec=spec,
        )
        obs = json.loads((self.root / "observables.json").read_text(encoding="utf-8"))
        self.assertNotIn("mx_final", obs)
        self.assertNotIn("m_norm_final", obs)
        summary = json.loads((self.root / "final_m_summary.json").read_text(encoding="utf-8"))
        self.assertEqual(summary["source"], "zarr")
        self.assertEqual(summary["canonical_status"], "missing_moment_weights")
        self.assertEqual(summary["active_point_mean"], [0.6, 0.8, 0.0])
        self.assertEqual(summary["point_count"], 2)
        self.assertEqual(summary["active_point_count"], 2)
        self.assertTrue(str(summary["zarr_path"]).endswith("fields.zarr/m"))

    def test_native_field_series_reads_component_major_final_chunk_and_checks_step(self):
        import struct
        field = self.root / "artifacts/fields/m.zarr"
        field.mkdir(parents=True)
        (field / ".zattrs").write_text(json.dumps({
            "observable": "m", "unit": "1", "axes": ["sample", "component", "cell"],
            "component_order": ["x", "y", "z"], "storage_layout": "soa_component_major",
            "sample_index_file": "samples.csv",
        }))
        (field / ".zarray").write_text(json.dumps({
            "zarr_format": 2, "shape": [2, 3, 4], "chunks": [1, 3, 4], "dtype": "<f8",
            "compressor": None, "filters": None, "order": "C", "dimension_separator": ".",
        }))
        # Four active x-directed spins with opposite orientation at one site.
        (field / "0.0.0").write_bytes(struct.pack("<12d", *([0] * 8 + [1] * 4)))
        (field / "1.0.0").write_bytes(struct.pack("<12d", *([1, 1, 1, -1] + [0] * 8)))
        (field / "samples.csv").write_text(
            "sample,step,time,solver_dt,chunk_key,dtype,scalar_bytes,cell_count\n"
            "0,0,0,1e-13,0.0.0,<f8,8,4\n1,7,1e-12,1e-13,1.0.0,<f8,8,4\n"
        )
        found = _read_zarr_final_magnetization(self.root, final_step={"step": 7, "time": 1e-12})
        self.assertEqual(found[1], "artifacts/fields/m.zarr")
        self.assertEqual(found[0]["active_point_mean"], [0.5, 0, 0])
        self.assertIsNone(_read_zarr_final_magnetization(self.root, final_step={"step": 8, "time": 2e-12}))

    def test_one_spatial_frame_includes_both_z_planes(self):
        import struct
        m = self.root / "fields.zarr/m"
        m.mkdir(parents=True)
        (m / ".zarray").write_text(json.dumps({
            "zarr_format": 2, "shape": [2, 1, 1, 3], "chunks": [2, 1, 1, 3], "dtype": "<f8",
            "compressor": None, "filters": None, "order": "C",
        }))
        (m / "0.0.0.0").write_bytes(struct.pack("<6d", 1, 0, 0, 0, 1, 0))
        found = _read_zarr_final_magnetization(self.root)
        self.assertEqual(found[0]["active_point_mean"], [0.5, 0.5, 0])
        self.assertEqual(found[0]["point_count"], 2)
        (m / ".zattrs").write_text(json.dumps({"quantity_id": "H_eff", "units": "A/m"}))
        self.assertIsNone(_read_zarr_final_magnetization(self.root))


if __name__ == "__main__":
    unittest.main()
