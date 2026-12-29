"""Solver-free checks of generated IR and measurements on a small Zarr fixture."""
from __future__ import annotations

import json
from pathlib import Path
import subprocess
from types import SimpleNamespace
import sys
import tempfile
import unittest

import numpy as np
import zarr

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/analysis"))
import prepare_magnetic_array_smoke as prepare
import measure_magnetic_array_smoke as measure
from export_magnetic_texture_project import monitor_declarations
import fullmag as fm
from fullmag.analysis.textures import TextureConfigV1, save_texture_result, track_textures


class MagneticArraySmokeTests(unittest.TestCase):
    def test_generated_scripts_compile_to_requested_ir(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            for label, case in prepare.CASES.items():
                with self.subTest(case=label):
                    script = directory / f"{label}.py"
                    script.write_text(prepare.render(label), encoding="utf-8")
                    declarations = monitor_declarations(script.read_bytes())
                    self.assertEqual(len(declarations), len(case["objects"]))
                    self.assertEqual({d["support"]["object_id"] for d in declarations}, set(case["objects"]))
                    self.assertIn(b".interactive(True)", script.read_bytes())
                    self.assertIn(b".wait_for_solve(True)", script.read_bytes())
                    loaded = fm.load_problem_from_script(script, lightweight_assets=True)
                    outputs = []
                    stages = {s.stage_id for s in loaded.stages}
                    self.assertIn("settle_probe", stages)
                    self.assertIn(case["stage_id"], stages)
                    for stage in loaded.stages:
                        self.assertEqual(stage.problem.runtime_metadata["output_storage"]["output_dir"],
                                         str(script.with_suffix(".zarr")))
                        if stage.stage_id in ("settle_probe", case["stage_id"]):
                            self.assertEqual(stage.autosave.fields[0].quantity, "m")
                            expected_period = (case.get("field_period_s", prepare.FIELD_PERIOD_S)
                                               if stage.stage_id == case["stage_id"] else prepare.FIELD_PERIOD_S)
                            self.assertEqual(stage.autosave.fields[0].every, expected_period)
                    for stage in loaded.stages:
                        ir = stage.problem.to_ir(include_geometry_assets=False)
                        outputs.extend(o for o in ir["study"]["sampling"]["outputs"]
                                       if o.get("kind") == "texture_monitor")
                    self.assertEqual({o["object_id"] for o in outputs}, set(case["objects"]))
                    self.assertTrue(all(o["stage_id"] == case["stage_id"] for o in outputs))
                    self.assertTrue(all(o["every_s"] == prepare.LIVE_PERIOD_S for o in outputs))
                    self.assertTrue(all(o["analysis_device"] == "cpu" for o in outputs))
                    if label == "skyrmion_lattice_defect_smoke":
                        ir = loaded.stages[-1].problem.to_ir(include_geometry_assets=False)
                        self.assertEqual(len(ir["magnets"]), 1)
                        self.assertEqual(len(ir["object_regions"]), 1)
                        region = ir["object_regions"][0]
                        self.assertEqual(region["owner_object"], "b20_plate")
                        self.assertEqual(region["shape"]["center"], [0.0, 0.0, 0.0])
                        self.assertEqual(region["shape"]["radius"], 20e-9)
                        self.assertEqual(region["texture_override"]["initial_magnetization"]["preset_kind"], "uniform")
                        overrides = {o["parameter"]: o["value"]["value"] for o in region["material_overrides"]}
                        self.assertEqual(overrides["ku1"], 1.8e5)
                        self.assertEqual(overrides["anisotropy_axis"], [0.0, 0.0, 1.0])
                    if label == "pbc_crossing_long":
                        self.assertEqual(loaded.stages[-1].default_until_seconds, 512e-12)
                    if label == "vortex_array_smoke":
                        ir = loaded.stages[-1].problem.to_ir(include_geometry_assets=False)
                        self.assertEqual(len(ir["magnets"]), 1)
                        self.assertEqual(len(ir["object_regions"]), 4)
                        self.assertEqual(outputs[0]["config"]["max_cores"], 4)
                    self.assertIn(str(script.with_suffix(".zarr").name), prepare.render(label).replace(
                        'Path(__file__).resolve().with_suffix(".zarr")', f'"{label}.zarr"'))
                    self.assertFalse(script.with_suffix(".zarr").exists())

    def test_live_lattice_timestep_preserves_monitor_and_non_lattice_sources(self):
        for label in ("skyrmion_lattice_smoke", "skyrmion_lattice_defect_smoke"):
            slow = prepare.render(label, lattice_step_fs=2)
            self.assertIn("fix_dt=2.0e-15", slow)
            self.assertEqual(slow.replace("fix_dt=2.0e-15", "fix_dt=1.0e-13"), prepare.render(label))
        for label in ("vortex_array_smoke", "pbc_crossing_long"):
            self.assertEqual(prepare.render(label, lattice_step_fs=2), prepare.render(label))
        with self.assertRaisesRegex(ValueError, "time step"):
            prepare.render("skyrmion_lattice_smoke", lattice_step_fs=0)

    def test_reference_vacancy_and_hexatic_order(self):
        case = prepare.CASES["skyrmion_lattice_defect_smoke"]
        refs = case["reference_sites_m"]
        self.assertEqual(len(refs), 12)
        self.assertEqual(case["expected_cores"], 11)
        centers = [p for p in refs if np.linalg.norm(p) > 1e-15]
        self.assertEqual(len(centers), 11)
        detections = [SimpleNamespace(center_m=p, detection_id=f"site-{i}") for i, p in enumerate(centers)]
        ordering = measure._ordering(detections, case)
        self.assertTrue(ordering["count_matches_expected"])
        self.assertTrue(ordering["reference_vacancy"]["expected_vacancy_observed"])
        self.assertGreater(ordering["psi6_modulus_of_mean"], 0.5)
        self.assertFalse(measure._reference_vacancies(detections[:-1], case)["expected_vacancy_observed"])
        wrapped = [SimpleNamespace(center_m=np.asarray(d.center_m) + case["size_xy_m"],
                                   detection_id=d.detection_id) for d in detections]
        self.assertTrue(measure._reference_vacancies(wrapped, case)["expected_vacancy_observed"])

    def test_seam_evidence_requires_a_continuous_physical_track(self):
        def sample(seq, x, unwrapped, shift, segment="s"):
            return SimpleNamespace(sequence=seq, time_s=seq * 1e-12, detection_id=f"d{seq}",
                                   track_id="track", segment_id=segment, wrapped_m=(x, 0.0),
                                   unwrapped_m=(unwrapped, 0.0), image_shift=(shift, 0))
        result = SimpleNamespace(
            frame_summaries=[SimpleNamespace(sequence=i, time_kind="physical_s", time_s=i*1e-12)
                             for i in range(3)],
            tracks=[sample(0, 31e-9, 31e-9, 0), sample(1, -31e-9, 33e-9, 1)])
        case = prepare.CASES["pbc_crossing_long"]
        evidence = measure._seam_evidence(result, case)
        self.assertEqual(evidence["status"], "observed")
        self.assertAlmostEqual(evidence["x_crossings"][0]["unwrapped_displacement_m"][0] / 1e-9, 2.0)
        result.tracks[1].segment_id = "other"
        self.assertEqual(measure._seam_evidence(result, case)["status"], "not_observed")
        result.tracks[1].segment_id = "s"
        result.tracks[1].sequence = 2
        self.assertEqual(measure._seam_evidence(result, case)["status"], "not_observed")

    def test_select_only_new_cases_without_overwriting_existing_outputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            old = directory / "pbc_crossing_smoke.py"
            old.write_text("existing", encoding="utf-8")
            command = [sys.executable, "-B", str(ROOT / "scripts/analysis/prepare_magnetic_array_smoke.py"),
                       "--output-dir", str(directory), "--only", "skyrmion_lattice_defect_smoke",
                       "--only", "pbc_crossing_long"]
            subprocess.run(command, check=True, capture_output=True, text=True)
            self.assertEqual(old.read_text(), "existing")
            manifest = json.loads((directory / "magnetic_array_smoke_selected.json").read_text())
            self.assertEqual(set(manifest["cases"]), {"skyrmion_lattice_defect_smoke", "pbc_crossing_long"})
            self.assertFalse((directory / "skyrmion_lattice_smoke.py").exists())
            self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)

    def test_saved_fields_and_live_comparison(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Path(tmp) / "main.zarr"
            root = zarr.open_group(str(store), mode="w")
            n, h, length = 32, 2e-9, 64e-9
            x, y = np.meshgrid((np.arange(n) + .5)*h - length/2,
                               (np.arange(n) + .5)*h - length/2)
            dx = (x - 31e-9 + length/2) % length - length/2
            dy = y
            radius = np.hypot(dx, dy)
            t = np.minimum(radius / 12e-9, 1)
            theta = np.pi * (1 - 3*t*t + 2*t*t*t)
            field = np.stack((np.sin(theta)*dx/radius, np.sin(theta)*dy/radius, np.cos(theta)), axis=-1)
            values = np.stack([field.reshape(-1, 3).T.ravel()] * 2)
            layout = {"backend": "fdm", "grid_cells": [n, n, 1],
                      "cell_size": [h, h, h], "origin_m": [-length/2, -length/2, -h/2],
                      "magnetic_object_id": "periodic_track", "active_mask": None,
                      "periodic_axes": [True, True, False]}
            attrs = {"quantity": "m", "dimension_order": ["sample", "value"],
                     "component_count": 3, "component_order": "xyz", "storage_layout": "soa_component_major",
                     "location": "cell", "scope": "full", "time_s": [0., 0.8e-12],
                     "provenance": {"layout": layout}}
            for i, stage in enumerate(("settle_probe", "cross_seam")):
                path = f"stages/stage_{i:04d}_{stage}"
                array = root.create_dataset(f"{path}/fields/m", data=values)
                array.attrs.update(attrs)
                (store / path / "manifest.json").write_text(json.dumps({"stage_id": stage}))
            case = prepare.CASES["pbc_crossing_smoke"]
            source = measure.open_object(store, case, "periodic_track", "cross_seam")
            result = track_textures(source, config=TextureConfigV1(texture_family="skyrmion"))
            live_path = Path(tmp) / "live.textures.zarr"
            save_texture_result(result, live_path)
            report = measure.measure(store, "pbc_crossing_smoke", {"periodic_track": live_path}, 1e-3)
            rows = report["frames_by_object"]["periodic_track"]
            self.assertEqual([r["core_count"] for r in rows], [1, 1])
            self.assertAlmostEqual(rows[0]["q_total"], -1.0, places=6)
            self.assertIn(rows[0]["cores"][0]["polarity"], (-1, 1))
            self.assertTrue(report["settling"]["periodic_track"]["below_threshold"])
            comparison = report["live_comparison"]["periodic_track"]
            self.assertEqual(comparison["matched_times"], 2)
            self.assertEqual(comparison["matched_centers"], 2)
            self.assertAlmostEqual(comparison["max_center_difference_m"], 0)
            self.assertFalse(report["convergence_verified"])
            self.assertEqual(report["tracks_by_object"]["periodic_track"]["tracks"][0]["sample_count"], 2)
            self.assertTrue(all(f["count_matches_expected"] for f in rows))
            support = result.support
            distances = measure._distance_matrix(support, [(31e-9, 0.)], [(-31e-9, 0.)])
            self.assertAlmostEqual(distances[0, 0] / 1e-9, 2.0)
            evidence = {"monitor": {"object_id": "periodic_track"}, "frames": []}
            for frame in result.frame_summaries:
                samples = [s.to_dict() for s in result.tracks if s.frame_id == frame.frame_id]
                evidence["frames"].append({"sequence": frame.sequence, "source_time_s": frame.time_s,
                                           "support": {"object_id": "periodic_track"}, "track_samples": samples})
            comparison = measure.compare_evidence(result, evidence, "periodic_track", 2*h)
            self.assertEqual(comparison["matched_centers"], 2)
            self.assertEqual(comparison["identity_switches"], 0)
            evidence["frames"][0]["support"]["object_id"] = "other"
            with self.assertRaisesRegex(ValueError, "another object"):
                measure.compare_evidence(result, evidence, "periodic_track", 2*h)
            json.dumps(report, allow_nan=False)

    def test_four_vortices_in_one_certified_object(self):
        with tempfile.TemporaryDirectory() as tmp:
            case = prepare.CASES["vortex_array_smoke"]
            n, h, length = 96, 2e-9, 192e-9
            x, y = np.meshgrid((np.arange(n) + .5)*h - length/2,
                               (np.arange(n) + .5)*h - length/2)
            field = np.zeros((n, n, 3))
            mask = np.zeros((n, n), dtype=bool)
            for name, (cx, cy, radius) in case["disk_centers_m"].items():
                i, j = (int(v) for v in name.split("_")[1:])
                dx, dy = x - cx, y - cy
                r = np.hypot(dx, dy)
                part = r < radius
                mz = (1 if (i + j) % 2 == 0 else -1) * np.exp(-(r/5e-9)**2)
                in_plane = np.sqrt(1 - mz*mz)
                safe = np.maximum(r, 1e-30)
                field[part] = np.stack((-dy/safe*in_plane, dx/safe*in_plane, mz), axis=-1)[part]
                mask |= part
            store = Path(tmp) / "main.zarr"
            root = zarr.open_group(str(store), mode="w")
            stage = "stages/stage_0000_ringdown"
            array = root.create_dataset(f"{stage}/fields/m", data=field.reshape(-1, 3).T.ravel()[None, :])
            array.attrs.update(dict(
                quantity="m", dimension_order=["sample", "value"], component_count=3,
                component_order="xyz", storage_layout="soa_component_major", location="cell",
                scope="full", time_s=[0.0], provenance={"layout": dict(
                    backend="fdm", grid_cells=[n, n, 1], cell_size=[h, h, 8e-9],
                    origin_m=[-length/2, -length/2, -4e-9], magnetic_object_id="vortex_array",
                    active_mask=mask.ravel().tolist(), periodic_axes=[False]*3)}))
            (store / stage / "manifest.json").write_text(json.dumps({"stage_id": "ringdown"}))
            stream = measure.open_object(store, case, "vortex_array", "ringdown")
            result = track_textures(stream, config=TextureConfigV1(texture_family="vortex"))
            detections = result.detections_for_frame(result.frame_summaries[0].frame_id)
            self.assertEqual(len(detections), 4)
            ordering = measure._ordering(detections, case)
            self.assertEqual(ordering["status"], "measured")
            self.assertEqual(ordering["disk_count"], 4)
            self.assertEqual(sorted(ordering["polarities"]), [-1, -1, 1, 1])
            self.assertAlmostEqual(ordering["disk_spacing_m"], 96e-9)
            self.assertTrue(all(np.linalg.norm(d) < h for d in ordering["core_displacements_m"]))
            self.assertEqual(measure._ordering(detections[:3], case)["status"], "core_count_mismatch")

    def test_accepted_attempts_are_selected_by_stage_and_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "array.zarr"
            zarr.open_group(str(root), mode="w")
            run = root / "run-live-test"
            for stage in ("settle_probe", "ringdown"):
                dataset = run / f"{stage}-attempt-1" / "main.zarr"
                manifest = dataset / "stages" / f"stage_0000_{stage}" / "manifest.json"
                manifest.parent.mkdir(parents=True)
                manifest.write_text(json.dumps({"stage_id": stage, "complete": True}))
                self.assertEqual(measure.resolve_store(root, stage), dataset)
            with self.assertRaisesRegex(ValueError, "one complete"):
                measure.resolve_store(root, "unknown")
            (root / "run-live-other").mkdir()
            with self.assertRaisesRegex(ValueError, "one physical run"):
                measure.resolve_store(root, "ringdown")

    def test_ambiguous_store_is_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("a.zarr", "b.zarr"):
                zarr.open_group(str(root / name), mode="w")
            with self.assertRaisesRegex(ValueError, "Expected one"):
                measure.resolve_store(root)


if __name__ == "__main__":
    unittest.main()
