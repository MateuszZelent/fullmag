from __future__ import annotations

import json
import math
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import fullmag as fm
from fullmag.runtime.run_config_export import RunConfigExportOptions, export_run_config
from fullmag.runtime.scene_document import build_scene_document_from_builder
from fullmag.runtime.scene_document_ir import scene_document_to_execution_config
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_scene_document_as_script,
    rewrite_loaded_problem_script,
)

_MODEL = """
import fullmag as fm
study = fm.study("cube")
study.engine("fdm")
study.cell(1e-9, 1e-9, 1e-9)
cube = study.geometry(fm.Box(2e-9, 2e-9, 2e-9), name="cube")
cube.Ms = 800e3
cube.Aex = 13e-12
cube.alpha = 0.01
cube.m = fm.init.UniformMagnetization((1, 0, 0))
"""
_PROBES = """
study.storage(data_format="zarr")
study.stages.add_static_probe(stage_id="probe_x", quantity="B_demag")
cube.m = fm.init.UniformMagnetization((0, 1, 0))
study.stages.add_static_probe(stage_id="probe_y", quantity="H_demag")
cube.m = fm.init.UniformMagnetization((0, 0, 1))
study.stages.add_static_probe(stage_id="probe_z", quantity="B_demag")
"""
_MEASUREMENT = {
    "quantity": "H_demag", "unit": "A/m", "average": [-2.0, 0.0, 1.0],
    "magnetic_volume_m3": 8e-27, "step": 0, "time_s": 0.0,
}


class StaticFieldProbeTests(unittest.TestCase):
    def setUp(self) -> None:
        fm.reset()
        self.addCleanup(fm.reset)
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def load(self, source: str):
        path = self.root / "probe.py"
        path.write_text(source, encoding="utf-8")
        return fm.load_problem_from_script(path, lightweight_assets=True)

    def metadata(self, measurement, *, nested=False) -> None:
        directory = self.root / "artifacts" if nested else self.root
        directory.mkdir(exist_ok=True)
        (directory / "metadata.json").write_text(
            json.dumps({"static_field_probe": measurement}), encoding="utf-8"
        )

    def assert_probes(self, loaded) -> None:
        self.assertEqual([s.stage_id for s in loaded.stages], ["probe_x", "probe_y", "probe_z"])
        config = export_run_config(
            loaded, loaded.to_ir(requested_backend=None, execution_mode=None,
                                 execution_precision=None, include_geometry_assets=False),
            options=RunConfigExportOptions(include_geometry_assets=False),
        )
        for axis, stage in enumerate(config["stages"]):
            self.assertEqual(stage["entrypoint_kind"], "flat_run")
            self.assertEqual(stage["default_until_seconds"], 0.0)
            ir = stage["ir"]
            self.assertEqual(ir["study"]["kind"], "time_evolution")
            self.assertIsNone(ir["study"]["sampling"].get("stage_autosave"))
            metadata = ir["problem_meta"]["runtime_metadata"]
            self.assertEqual(metadata["static_field_probe"], {"quantity": "H_demag"})
            self.assertEqual(metadata["stage_start_time_s"], 0.0)
            init = ir["magnets"][0]["initial_magnetization"]
            direction = init["value"] if init["kind"] == "uniform" else init["preset_params"]["direction"]
            self.assertEqual(direction, [int(i == axis) for i in range(3)])
            self.assertEqual(len(loaded.stages[axis].magnetization_assignments), int(axis > 0))

    def test_declaration_does_not_execute_or_require_timestep(self) -> None:
        with patch("fullmag.runtime.Simulation.run") as run:
            self.assert_probes(self.load(_MODEL + _PROBES))
            run.assert_not_called()

    def test_editable_exports_preserve_all_three_orientations(self) -> None:
        loaded = self.load(_MODEL + _PROBES)
        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        for source in (rewrite_loaded_problem_script(loaded)["rendered_source"],
                       render_scene_document_as_script(scene)):
            with self.subTest(source=source):
                self.assertIn("study.stages.add_static_probe(", source)
                self.assert_probes(self.load(source))
        config = scene_document_to_execution_config(
            scene, requested_backend="fdm", requested_device="cpu",
            requested_precision="double", requested_mode="strict",
        )
        self.assertEqual(len(config["study_pipeline"]["nodes"]), 3)
        for node in config["study_pipeline"]["nodes"]:
            self.assertEqual(float(node["payload"]["until_seconds"]), 0.0)
            self.assertEqual(node["payload"]["static_field_probe"], {"quantity": "H_demag"})

    def test_base_ir_does_not_inherit_the_last_probe_of_a_sequence(self) -> None:
        loaded = self.load(_MODEL + """
study.run(1e-12)
study.static_probe(quantity="B_demag")
""")
        base = loaded.to_ir(requested_backend=None, execution_mode=None, execution_precision=None,
                            include_geometry_assets=False)
        self.assertNotIn("static_field_probe", base["problem_meta"]["runtime_metadata"])
        config = export_run_config(loaded, base, options=RunConfigExportOptions(include_geometry_assets=False))
        origin = config["stages"][1]["ir"]["problem_meta"]["runtime_metadata"]["stage_start_time_s"]
        self.assertEqual(origin, 1e-12)
        self.assertNotIn("static_field_probe", loaded.stages[0].problem.runtime_metadata)
        self.assertEqual(loaded.stages[1].problem.runtime_metadata["static_field_probe"],
                         {"quantity": "H_demag"})

    def test_standalone_problem_accepts_zero_only_with_an_explicit_probe(self) -> None:
        source = """
import fullmag as fm
DEFAULT_UNTIL = 0.0
problem = fm.Problem(
    name="standalone",
    magnets=[fm.Ferromagnet(name="cube", geometry=fm.Box(2e-9, 2e-9, 2e-9, name="cube"),
        material=fm.Material(name="Py", Ms=800e3, A=13e-12, alpha=0.01),
        m0=fm.texture.uniform(1, 0, 0))],
    energy=[fm.Demag()],
    study=fm.TimeEvolution(dynamics=fm.LLG(), outputs=[]),
    runtime_metadata={"static_field_probe": {"quantity": "H_demag"}},
)
"""
        loaded = self.load(source)
        self.assertEqual(loaded.default_until_seconds, 0.0)
        self.assertEqual(loaded.entrypoint_kind, "problem")
        ir = loaded.to_ir(requested_backend=None, execution_mode=None, execution_precision=None,
                          include_geometry_assets=False)
        self.assertEqual(ir["problem_meta"]["runtime_metadata"]["static_field_probe"],
                         {"quantity": "H_demag"})
        for invalid in (
            source.replace('{"static_field_probe": {"quantity": "H_demag"}}', '{}'),
            source.replace("DEFAULT_UNTIL = 0.0", "DEFAULT_UNTIL = 1e-12"),
            source.replace("H_demag", "m"),
        ):
            with self.subTest(source=invalid), self.assertRaises(ValueError):
                self.load(invalid)

    def test_normal_run_stays_positive_and_unmarked(self) -> None:
        loaded = self.load(_MODEL + _PROBES + 'study.stages.add_run(until=1e-12)\n')
        self.assertNotIn("static_field_probe", loaded.stages[-1].problem.runtime_metadata)
        self.assertEqual(loaded.stages[-1].default_until_seconds, 1e-12)
        with self.assertRaises(ValueError):
            self.load(_MODEL + 'study.stages.add_run(until=0.0)\n')
        with self.assertRaisesRegex(ValueError, "quantity"):
            self.load(_MODEL + 'study.stages.add_static_probe(quantity="m")\n')

    def test_probe_rejects_nonzero_horizon_overrides(self) -> None:
        loaded = self.load(_MODEL + _PROBES)
        with self.assertRaises(ValueError):
            loaded.stages[0].to_ir(
                requested_backend=None, execution_mode=None, execution_precision=None,
                script_source=loaded.script_source, include_geometry_assets=False,
                until_seconds=1e-12,
            )

    def test_direct_capture_never_starts_solver(self) -> None:
        with patch("fullmag.runtime.Simulation.run") as run:
            loaded = self.load(_MODEL + 'study.static_probe(quantity="B_exch")\n')
            self.assertEqual(loaded.stages[0].default_until_seconds, 0.0)
            self.assertEqual(loaded.stages[0].problem.runtime_metadata["static_field_probe"],
                             {"quantity": "H_ex"})
            run.assert_not_called()

    def test_imperative_cli_preserves_probe_magnetization_assignments(self) -> None:
        from fullmag.runtime.cli import main

        source = self.root / "probe.py"
        source.write_text(_MODEL + """
study.static_probe(quantity="B_demag")
cube.m = fm.init.UniformMagnetization((0, 1, 0))
study.static_probe(quantity="B_demag")
cube.m = fm.init.UniformMagnetization((0, 0, 1))
study.static_probe(quantity="B_demag")
""", encoding="utf-8")
        payload = {"status": "completed", "steps": [], "final_magnetization": [[1, 0, 0]]}
        with (patch("fullmag.runtime.cli.run_problem_json", return_value=payload) as run,
              patch("fullmag.runtime.cli.extract_fem_mesh_ir", return_value=None),
              patch("fullmag.runtime.cli.print_human_summary")):
            self.assertEqual(main([str(source), "--output-dir", str(self.root / "out")]), 0)
        self.assertEqual(len(run.call_args_list), 3)
        for axis, call in enumerate(run.call_args_list):
            init = call.args[0]["magnets"][0]["initial_magnetization"]
            self.assertEqual(init, {"kind": "uniform", "value": [int(i == axis) for i in range(3)]})

    def test_direct_probe_records_only_current_measurement(self) -> None:
        namespace = {}
        exec(_MODEL, namespace)
        self.metadata(_MEASUREMENT, nested=True)
        payload = {
            "status": "completed", "resolved_output_storage": {"output_dir": str(self.root)},
        }
        with patch("fullmag.runtime.simulation.run_problem_json", return_value=payload) as run:
            namespace["study"].static_probe(quantity="B_demag")
            self.metadata(dict(_MEASUREMENT, average=[100, 200, 300]), nested=True)
            self.assertEqual(fm.H_demag.Average(), (-2.0, 0.0, 1.0))
            self.assertEqual(fm.B_demag.Average(), (-8e-7 * math.pi, 0.0, 4e-7 * math.pi))
            with self.assertRaises(RuntimeError):
                fm.H_eff.Average()
            namespace["cube"].m = fm.init.UniformMagnetization((0, 1, 0))
            with self.assertRaises(RuntimeError):
                fm.B_demag.Average()
            namespace["cube"].m = fm.init.UniformMagnetization((1, 0, 0))
            with self.assertRaises(RuntimeError):
                fm.B_demag.Average()
            run.assert_called_once()
            self.assertEqual(run.call_args.args[1], 0.0)
            meta = run.call_args.args[0]["problem_meta"]["runtime_metadata"]
            self.assertEqual(meta["static_field_probe"], {"quantity": "H_demag"})

    def test_probe_preserves_global_sampling_for_next_run_only(self) -> None:
        loaded = self.load(_MODEL + """
study.save("m", every=1e-12)
study.tableautosave(1e-12, quantities=["mx"])
study.stages.add_static_probe(quantity="H_eff")
study.stages.add_run(until=5e-12)
""")
        probe, run = [stage.problem.study.to_ir()["sampling"] for stage in loaded.stages]
        self.assertEqual(probe, {"outputs": []})
        self.assertEqual(run["outputs"][0]["name"], "m")
        self.assertIsNotNone(run.get("table_autosave"))

    def test_measurement_time_and_missing_directory_are_checked(self) -> None:
        from fullmag.runtime.static_field_probe import read_static_field_average

        with self.assertRaises(ValueError):
            read_static_field_average(self.root, "H_demag")
        self.metadata(dict(_MEASUREMENT, time_s=1e-12))
        with self.assertRaises(ValueError):
            read_static_field_average(self.root, "H_demag", expected_time_s=0.0)
        self.assertEqual(read_static_field_average(self.root, "H_demag", expected_time_s=1e-12),
                         (-2.0, 0.0, 1.0))

    def test_reader_validates_physical_metadata_and_units(self) -> None:
        from fullmag.runtime.static_field_probe import read_static_field_average

        for alias, field in (("B_demag", "H_demag"), ("B_exch", "H_ex"),
                             ("B_eff", "H_eff"), ("B_ext", "H_ext")):
            self.metadata(dict(_MEASUREMENT, quantity=field))
            self.assertEqual(read_static_field_average(self.root, field), (-2.0, 0.0, 1.0))
            self.assertEqual(read_static_field_average(self.root, alias),
                             (-8e-7 * math.pi, 0.0, 4e-7 * math.pi))
        for malformed in ({"quantity": "H_eff"}, {"unit": "T"}, {"average": [1.0]},
                          {"average": [True, 1, 2]}, {"average": [0, math.nan, 2]},
                          {"step": False}, {"step": 1}, {"time_s": -1},
                          {"time_s": math.inf}, {"magnetic_volume_m3": 0}):
            self.metadata({**_MEASUREMENT, **malformed})
            with self.subTest(malformed=malformed), self.assertRaises(ValueError):
                read_static_field_average(self.root, "H_demag")
        self.metadata(_MEASUREMENT)
        self.metadata(dict(_MEASUREMENT, average=[1.0, 2.0, 3.0]), nested=True)
        with self.assertRaises(ValueError):
            read_static_field_average(self.root, "H_demag")
