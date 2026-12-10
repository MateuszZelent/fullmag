"""Exercise the published CLI with real tar/gzip and little-endian field bytes."""

import copy
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest


CASES = ("bilayer", "curved_shells", "perforated")
MANIFEST = "accepted_observables_stream.v1.json"
ARCHIVE = "20-pola-wezlowe-19-przebiegow.tar.gz"
CHECKER = Path(__file__).with_name("sprawdz-pola.py")
SUCCESS = "Verified all three CPU/GPU pairs"


def digest(data):
    return hashlib.sha256(data).hexdigest()


class ArchivedFieldsTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.script = self.root / "sprawdz-pola.py"
        shutil.copyfile(CHECKER, self.script)
        self.index = []
        self.expected = {}
        self.bundles = {}
        clock = {"accepted_step": 1, "time_seconds": 1e-17, "dt_seconds": 1e-17}
        for i, case in enumerate(CASES):
            topo_hex = digest(case.encode())
            topology = f"sha256:{topo_hex}"
            layout = {"n_nodes": 2, "topology_fingerprint": topo_hex, "field_semantics": {
                "descriptor": {"function_space": {"ordering": "by_node"}, "topology_id": topology},
                "active_node_mask": [True, False],
            }}
            run_ids = []
            for lane, device in enumerate(("cpu", "gpu")):
                run_id = "run-live-" + digest(f"{case}-{device}".encode())
                run_ids.append(run_id)
                blob = struct.pack("<6d", i + lane, 0, 0, i, 2 * lane, 0)
                sha = digest(blob)
                name = f"accepted-observable-H_demag-{sha}.f64le"
                row = {"solver_run_id": run_id, "run_id": run_id + "-1",
                       "folder": f"solver/{run_id}/", "script": f"native/airbox_{case}_{device}.py",
                       "nodes": 2, "source_clock": dict(clock), "topology": topology,
                       "observables": {"H_demag": name}}
                self.index.append(row)
                carrier = {"layout": copy.deepcopy(layout), "source_clock": dict(clock),
                           "fem_local_node_map": {"node_count": 2, "mesh_generation_id": str(i + 1),
                                                  "local_node_index_map_sha256": digest(b"map")}}
                field = {"file_name": name, "values_sha256": sha, "value_count": 6,
                         "metadata": {"layout": carrier["layout"], "quantity_id": "H_demag",
                                      "carrier_id": "fem:local_nodes", "n_comp": 3}}
                spool = {"schema_version": "fullmag.terminal_observation_spool.v1",
                         "capture": {"carrier": carrier}, "fields": [field]}
                self.bundles[run_id] = (spool, blob)
            self.expected[case] = {
                "run_ids": run_ids, "clock": dict(clock), "topology": topology, "total_nodes": 2,
                "magnetic_active_nodes": 1, "max_abs_delta_all_nodes_Apm": 2.0,
                "max_abs_delta_active_nodes_Apm": 1.0, "rms_delta_active_nodes_Apm": 1.0,
            }

    def check_cli(self, *, succeeds, optimized=False):
        (self.root / "indeks-pol.json").write_text(json.dumps(self.index))
        (self.root / "porownanie-pol.json").write_text(json.dumps(self.expected))
        with tarfile.open(self.root / ARCHIVE, "w:gz") as archive:
            for run_id, (spool, blob) in self.bundles.items():
                for name, payload in ((MANIFEST, json.dumps(spool).encode()),
                                      (spool["fields"][0]["file_name"], blob)):
                    info = tarfile.TarInfo(f"solver/{run_id}/{name}")
                    info.size = len(payload)
                    archive.addfile(info, io.BytesIO(payload))
        args = [sys.executable, "-B"]
        if optimized:
            args.append("-O")
        # Ignore external Python optimization settings to exercise each requested mode.
        env = os.environ.copy()
        env.pop("PYTHONOPTIMIZE", None)
        env["OPENBLAS_NUM_THREADS"] = "1"
        proc = subprocess.run([*args, str(self.script)], text=True, capture_output=True, env=env)
        self.assertEqual(proc.returncode == 0, succeeds, proc.stdout + proc.stderr)
        self.assertEqual(SUCCESS in proc.stdout, succeeds, proc.stdout + proc.stderr)

    def test_valid_pairs_in_both_modes(self):
        for optimized in (False, True):
            with self.subTest(optimized=optimized):
                self.check_cli(succeeds=True, optimized=optimized)

    def test_index_order_does_not_select_historical_repeat(self):
        older = copy.deepcopy(self.index[0])
        older["solver_run_id"] = "run-live-" + digest(b"historical")
        older["run_id"] = older["solver_run_id"] + "-1"
        older["folder"] = "solver/" + older["solver_run_id"] + "/"
        self.index.append(older)
        self.check_cli(succeeds=True)

    def test_cpu_gpu_archive_payload_swap(self):
        cpu, gpu = self.expected["perforated"]["run_ids"]
        self.bundles[cpu], self.bundles[gpu] = self.bundles[gpu], self.bundles[cpu]
        for optimized in (False, True):
            with self.subTest(optimized=optimized):
                self.check_cli(succeeds=False, optimized=optimized)

    def test_byte_corruption_with_optimized_python(self):
        run_id = self.index[0]["solver_run_id"]
        spool, blob = self.bundles[run_id]
        self.bundles[run_id] = spool, bytes((blob[0] ^ 1,)) + blob[1:]
        self.check_cli(succeeds=False, optimized=True)

    def test_bad_published_rms_with_optimized_python(self):
        self.expected["curved_shells"]["rms_delta_active_nodes_Apm"] *= 2
        self.check_cli(succeeds=False, optimized=True)

    def test_common_foreign_topology(self):
        for run_id in self.expected["bilayer"]["run_ids"]:
            layout = self.bundles[run_id][0]["capture"]["carrier"]["layout"]
            foreign = digest(b"another mesh")
            layout["topology_fingerprint"] = foreign
            layout["field_semantics"]["descriptor"]["topology_id"] = "sha256:" + foreign
        self.check_cli(succeeds=False)

    def test_index_clock_is_bound_to_capture(self):
        self.index[-1]["source_clock"]["time_seconds"] *= 2
        self.check_cli(succeeds=False)


if __name__ == "__main__":
    unittest.main()
