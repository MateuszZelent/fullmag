"""Regression checks for the native evidence consumed by the FullMagValid worker."""
import hashlib
import json
import math
import os
import stat
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from fullmagvalid_harness import (
    _extract_characteristic_lengths_nm,
    _is_demag_enabled,
    _is_exchange_enabled,
    _read_native_stage_provenance,
    _read_zarr_final_magnetization,
    _validate_stage_gpu_receipts,
    execute_captured_study,
    verify_multistage_provenance,
)


GPU_A = "GPU-11111111-1111-1111-1111-111111111111"
GPU_B = "GPU-22222222-2222-2222-2222-222222222222"
GAMMA = 1.7595e11 * 4e-7 * math.pi


class LLG(SimpleNamespace):
    pass


class TimeEvolution(SimpleNamespace):
    pass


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


class EnergyRatioEvidenceTests(unittest.TestCase):
    def setUp(self):
        direction = (1., 0., 0.1)
        m = [v / math.hypot(*direction) for v in direction]
        self.tables = None
        self.edit_table = None
        self.managed = False
        self.gpu = None
        self.stages = []
        self.plans = []
        self.steps = []
        self.ids = ["py-10-1", "py-10-2"]
        for i, alpha in enumerate((1., 0.)):
            mag = SimpleNamespace(name="film", geometry=SimpleNamespace(size=(32e-9, 20e-9, 6e-9)),
                                  material=SimpleNamespace(alpha=alpha, Ms=1e6, A=1e-11, Ku1=1e6, anisU=(0, 0, 1)),
                                  m0=SimpleNamespace(value=direction))
            dynamics = LLG(integrator="rk4", fixed_timestep=20e-15, gamma=GAMMA)
            problem = SimpleNamespace(magnets=[mag], energy=[type("Exchange", (), {})()],
                                      study=TimeEvolution(dynamics=dynamics))
            self.reset = (SimpleNamespace(object_id="film", region_id=None, initializer=mag.m0),)
            self.stages.append(SimpleNamespace(stage_id=f"run_{i}", problem=problem,
                                               default_until_seconds=1e-9, magnetization_assignments=self.reset if i else ()))
            material = {"damping": alpha, "saturation_magnetisation": 1e6, "exchange_stiffness": 1e-11,
                        "uniaxial_anisotropy_ku1": 1e6, "anisotropy_axis": [0., 0., 1.]}
            self.plans.append({"backend_plan": {"kind": "fdm", "material": material,
                                                "grid": {"cells": [32, 10, 2]}, "cell_size": [1e-9, 2e-9, 3e-9],
                                                "integrator": "rk4", "fixed_timestep": 20e-15, "gyromagnetic_ratio": GAMMA,
                                                "enable_exchange": True, "enable_demag": False}})
            self.steps.append([
                dict(time=0., e_total=-1e-19, mx=m[0], my=m[1], mz=m[2]),
                dict(time=1e-9, e_total=-2e-19 if not i else -1e-19 + 1e-27, mx=0., my=0., mz=1.),
            ])

    def execute(self, *, require_ratio=True, hook=None, spec=None, edit_metadata=None):
        fixture = self

        class Simulation:
            def __init__(self, _):
                pass

            def run(self, *, until, output_dir):
                root = Path(output_dir)
                index = min(int(root.name.split("_")[-1]), len(fixture.ids) - 1)
                meta, receipt = native_records(root, run_id=fixture.ids[index], gpu=fixture.gpu)
                meta["execution_plan"] = fixture.plans[index]
                meta["execution_provenance"]["resolved_integrator"] = "Rk4"
                meta["artifact_layout"] = dict(backend="fdm", grid_cells=[32, 10, 2],
                                               cell_size=[1e-9, 2e-9, 3e-9], active_cell_count=640)
                if fixture.plans[index].get("backend_plan", {}).get("kind") == "fem":
                    native = meta["execution_provenance"]
                    native["execution_engine"] = "fem_native_gpu" if fixture.gpu else "fem_cpu_native"
                    native["execution_resolution"]["resolved_execution"]["backend"] = "fem"
                    if fixture.gpu:
                        native["fem_gpu_execution_receipt"] = make_fem_gpu_receipt_dict()
                    meta["artifact_layout"] = dict(backend="fem", topology_fingerprint="film-v6", n_nodes=8, n_elements=6)
                    meta["mesh"] = dict(topology_fingerprint="film-v6", node_count=8, element_count=6)
                if edit_metadata:
                    edit_metadata(meta, index)
                artifact_root = root / "artifacts" if fixture.managed else root
                if fixture.tables:
                    fixture.write_fem_table(artifact_root, index, meta)
                write_records(root, None, receipt)
                if fixture.managed:
                    (root / "fullmag-run.json").write_text(json.dumps({"run_id": fixture.ids[index]}))
                write_records(artifact_root, meta, None)
                return SimpleNamespace(status="completed", output_dir=output_dir, steps=fixture.steps[index])

        env = {"FULLMAGVALID_ENERGY_RATIO": "1"} if require_ratio else {}
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, env, clear=True):
            output = execute_captured_study(
                fm_module=SimpleNamespace(Simulation=Simulation), captured_stages=self.stages,
                workspace_problem=None, script_globals={"compute_observables": hook}, out_dir=tmp, spec=spec or {},
            )
            execution = json.loads(output.read_text())
            obs = json.loads((output.parent / "observables.json").read_text())
            series = json.loads((output.parent / "series.json").read_text())
        return execution, obs, series

    def assert_rejected(self, check_id, **kwargs):
        execution, obs, _ = self.execute(**kwargs)
        self.assertEqual(execution["fidelity_status"], "diverged")
        self.assertIn(check_id, {c["check_id"] for c in execution["fidelity_checks"] if not c["passed"]})
        self.assertNotIn("energy_ratio_R", obs)

    def test_independent_measurements_and_both_sides_of_the_reset_are_retained(self):
        execution, obs, series = self.execute()
        self.assertEqual(execution["fidelity_status"], "verified")
        self.assertAlmostEqual(obs["energy_ratio_R"], 1e-8, delta=1e-15)
        self.assertEqual(obs["dE0"], obs["E2_1"] - obs["E2_0"])
        self.assertEqual(obs["dE1"], obs["E1_1"] - obs["E1_0"])
        left, right = series["stage_boundaries"]
        self.assertEqual([left["run_id"], right["run_id"]], self.ids)
        self.assertEqual(left["end"]["e_total"], obs["E1_1"])
        self.assertEqual(right["start"]["e_total"], obs["E2_0"])
        self.assertEqual(right["start"]["time"], 0.)
        self.assertNotEqual(left["end"]["mz"], right["start"]["mz"])

    def test_unrelated_multistage_runs_never_self_certify(self):
        execution, obs, _ = self.execute(require_ratio=False)
        self.assertEqual(execution["fidelity_status"], "not_applicable")
        self.assertNotIn("energy_ratio_R", obs)

    def test_must_have_exactly_two_distinct_native_runs(self):
        self.ids[1] = self.ids[0]
        self.assert_rejected("energy_ratio_runs")
        self.stages.pop()
        self.assert_rejected("energy_ratio_stages")
        self.stages.extend([self.stages[0], self.stages[0]])
        self.assert_rejected("energy_ratio_stages")

    def test_checks_native_and_authored_damping_independently(self):
        self.plans[1]["backend_plan"]["material"]["damping"] = 1.
        self.assert_rejected("stage_2_alpha")
        self.plans[1] = {}
        self.assert_rejected("stage_2_alpha")
        self.stages[0].problem.magnets[0].material.alpha = 0.
        self.assert_rejected("stage_1_alpha")

    def test_requires_the_reference_grid_in_the_native_plan_and_artifacts(self):
        for key, wrong in (("grid", {"cells": [64, 10, 2]}), ("cell_size", [2e-9, 1e-9, 3e-9])):
            with self.subTest(key=key), patch.dict(self.plans[1]["backend_plan"], {key: wrong}):
                self.assert_rejected("energy_ratio_mesh")
        for change in ({"grid_cells": [32, 10, 1]}, {"active_cell_count": 639}, {"cell_size": [2e-9] * 3}):
            self.assert_rejected("energy_ratio_mesh", edit_metadata=lambda m, i: m["artifact_layout"].update(change))
        self.use_fem_table()
        def changed_mesh(meta, index):
            if index:
                for key in ("mesh", "artifact_layout"):
                    meta[key]["topology_fingerprint"] = "other"
        self.assert_rejected("energy_ratio_mesh", edit_metadata=changed_mesh)

    def test_integrator_and_time_step_match_both_stages_and_sweep_coordinate(self):
        spec = dict(sweep_param_name="dt", sweep_param_numeric=20, sweep_param_unit="fs", integrator="rk4")
        execution, _, _ = self.execute(spec=spec)
        self.assertEqual(execution["fidelity_status"], "verified")
        self.assertEqual(execution["resolved_solver_spec"]["integrator"], "rk4")
        for change in ({"sweep_param_numeric": 40}, {"sweep_param_unit": "ps"}, {"integrator": "heun"}):
            self.assert_rejected("energy_ratio_integration", spec={**spec, **change})
        for change in ({"fixed_timestep": 10e-15}, {"integrator": "heun"}):
            with patch.dict(self.plans[1]["backend_plan"], change):
                self.assert_rejected("energy_ratio_integration")
        self.assert_rejected("energy_ratio_integration", edit_metadata=lambda m, i:
                             m["execution_provenance"].update(resolved_integrator="Heun"))
        with patch.object(self.stages[0].problem.study.dynamics, "fixed_timestep", 40e-15):
            self.assert_rejected("energy_ratio_integration")

    def test_native_gamma_roundoff_does_not_change_the_reference(self):
        for record in self.plans:
            record["backend_plan"]["gyromagnetic_ratio"] = math.nextafter(GAMMA, 0)
        self.assertEqual(self.execute()[0]["fidelity_status"], "verified")

    def test_llg_precession_and_gamma_are_fixed_even_if_both_stages_agree(self):
        plan = self.plans[1]["backend_plan"]
        second = self.stages[1].problem
        for change in ({"gyromagnetic_ratio": None}, {"gyromagnetic_ratio": GAMMA / 10}, {"relaxation": {}}):
            with self.subTest(change=change), patch.dict(plan, change):
                self.assert_rejected("energy_ratio_integration")
        with patch.object(second.study.dynamics, "gamma", GAMMA / 10):
            self.assert_rejected("energy_ratio_integration")
        with patch.object(second, "study", SimpleNamespace(dynamics=second.study.dynamics)):
            self.assert_rejected("energy_ratio_integration")
        with patch.object(second.study, "dynamics", SimpleNamespace(**vars(second.study.dynamics))):
            self.assert_rejected("energy_ratio_integration")
        self.assert_rejected("energy_ratio_integration", edit_metadata=lambda m, i:
                             m["execution_provenance"].update(llg_mode="pure_damping"))
        for stage, record in zip(self.stages, self.plans):
            stage.problem.study.dynamics.gamma = 221100.
            record["backend_plan"]["gyromagnetic_ratio"] = 221100.
        self.assert_rejected("energy_ratio_integration")

    def test_no_dmi_thermal_forcing_spin_drives_or_frozen_spins(self):
        problem = self.stages[0].problem
        material = problem.magnets[0].material
        for name in ("Dind", "Dbulk", "Dind_field", "Dbulk_field"):
            with self.subTest(authored=name), patch.dict(vars(material), {name: 0.0007}):
                self.assert_rejected("stage_1_model")
        for name in ("temperature", "spin_torque", "current_modules", "spin_torques",
                     "spin_transports", "magnetization_constraints"):
            with self.subTest(authored=name), patch.dict(vars(problem), {name: 300 if name == "temperature" else [1]}):
                self.assert_rejected("stage_1_model")
        plan = self.plans[1]["backend_plan"]
        for backend in ("fdm", "fem"):
            if backend == "fem":
                self.use_fem_plan()
            plan.update(temperature=0., current_density=[0., 0., 0.], interfacial_dmi=0., bulk_dmi=0.)
            self.assertEqual(self.execute(edit_metadata=lambda m, i:
                             m["execution_provenance"].update(llg_mode="precessional"))[0]["fidelity_status"], "verified")
            for source in (plan, plan["material"]):
                for name in ("interfacial_dmi", "bulk_dmi", "rotated_interfacial_dmi"):
                    with self.subTest(backend=backend, name=name), patch.dict(source, {name: 0.0007}):
                        self.assert_rejected("stage_2_model")
            for name in ("dind_field", "dbulk_field", "temperature", "current_density", "thermal_seed_config",
                         "sot_current_density", "spin_torque_contract", "frozen_spins"):
                with self.subTest(backend=backend, name=name), patch.dict(plan, {name: [1., 0., 0.] if name == "current_density" else 1}):
                    self.assert_rejected("stage_2_model")

    def test_imported_uniform_texture_is_the_same_direction_as_the_catalog_initializer(self):
        preset = SimpleNamespace(preset_kind="uniform", params={"direction": [1., 0., 0.1]})
        for stage in self.stages:
            stage.problem.magnets[0].m0 = preset
        self.reset[0].initializer = preset
        self.assertEqual(self.execute()[0]["fidelity_status"], "verified")
        preset.preset_kind = "vortex"
        self.assert_rejected("stage_1_m0")

    def use_fem_plan(self):
        for stage in self.plans:
            plan = stage["backend_plan"]
            material = plan["material"]
            plan["kind"] = "fem"
            material["uniaxial_anisotropy"] = material.pop("uniaxial_anisotropy_ku1")
            plan["mesh"] = {
                "nodes": [[x, y, z] for x in (-16e-9, 16e-9) for y in (-10e-9, 10e-9) for z in (-3e-9, 3e-9)],
                "element_markers": [1] * 6,
            }

    def test_native_fem_material_fields_and_nonuniform_parameters(self):
        self.use_fem_plan()
        self.assertEqual(self.execute()[0]["fidelity_status"], "verified")
        self.plans[0]["backend_plan"]["ms_element_field"] = [800e3, 1e6]
        self.assert_rejected("stage_1_model")

    def test_fem_requires_magnetic_film_dimensions_even_when_both_fingerprints_match(self):
        self.use_fem_plan()
        execution, _, _ = self.execute()
        mesh = next(c for c in execution["fidelity_checks"] if c["check_id"] == "energy_ratio_mesh")
        self.assertEqual(mesh["observed"], [dict(topology_fingerprint="film-v6", magnetic_only=True,
                                                 size_m=[32e-9, 20e-9, 6e-9])] * 2)

    def test_same_wrong_fem_geometry_or_air_in_both_runs_cannot_certify_the_film(self):
        self.use_fem_plan()
        first, second = [plan["backend_plan"]["mesh"] for plan in self.plans]
        nodes = first["nodes"]
        for change in (
            {"nodes": [[x / 2, y, z] for x, y, z in nodes]},
            {"nodes": nodes[:-1]},
            {"nodes": nodes[:-1] + [[0, 0]]},
            {"element_markers": [1] * 5 + [0]},
            {"element_markers": [1] * 5},
            {"element_markers": []},
        ):
            with self.subTest(change=change), patch.dict(first, change), patch.dict(second, change):
                self.assert_rejected("energy_ratio_mesh")

    def test_only_uniform_first_order_uniaxial_anisotropy_is_allowed(self):
        authored = vars(self.stages[0].problem.magnets[0].material)
        for key in ("Ku2", "Kc1", "Kc2", "Kc3"):
            for name, value in ((key, 2e5), (key + "_field", [0., 2e5])):
                with self.subTest(authored=name), patch.dict(authored, {name: value}):
                    self.assert_rejected("stage_1_model")
        for kind, ku2 in (("fdm", "uniaxial_anisotropy_ku2"), ("fem", "uniaxial_anisotropy_k2")):
            if kind == "fem":
                self.use_fem_plan()
            material = self.plans[1]["backend_plan"]["material"]
            for key in (ku2, "cubic_anisotropy_kc1", "cubic_anisotropy_kc2", "cubic_anisotropy_kc3"):
                with self.subTest(kind=kind, native=key), patch.dict(material, {key: -2e5}):
                    self.assert_rejected("stage_2_model")
            with self.subTest(kind=kind, defaults=True), patch.dict(material, {ku2: None, "cubic_anisotropy_kc1": 0.}):
                execution, _, _ = self.execute()
                self.assertEqual(execution["fidelity_status"], "verified")
                model = next(c["observed"] for c in execution["fidelity_checks"] if c["check_id"] == "stage_2_model")
                for source in ("authored", "native"):
                    for key in ("Ku2", "Kc1", "Kc2", "Kc3"):
                        self.assertEqual(model[source].get(key), 0.)

    def test_dynamic_fields_cannot_be_hidden_by_zero_static_field(self):
        problem = self.stages[0].problem
        for name in ("field_drives", "mask_field_drives", "solved_antenna_drives"):
            with self.subTest(authored=name), patch.dict(vars(problem), {name: [SimpleNamespace(enabled=True)]}):
                self.assert_rejected("stage_1_field")
        plan = self.plans[1]["backend_plan"]
        for name in ("regional_field_drive_bases", "static_external_field_xyz"):
            with self.subTest(native=name), patch.dict(plan, {name: [[0., 1., 0.]]}):
                self.assert_rejected("stage_2_field")
        self.use_fem_plan()
        for name in ("field_drives", "antenna_zeeman_masks", "mask_field_term_bases", "solved_antenna_drive_bases"):
            with self.subTest(native=name), patch.dict(plan, {name: [{"amplitude_B_T": 1e-3}]}):
                self.assert_rejected("stage_2_field")

    def use_fem_table(self):
        # Native FEM returns accepted steps. The only t=0 sample is in StageAutosave.
        self.use_fem_plan()
        self.tables = []
        for steps in self.steps:
            initial = dict(steps.pop(0), step=0)
            steps[0]["step"] = 50000
            # The physical-time table need not sample the terminal accepted step.
            steps[:0] = [dict(initial, step=1, time=2e-14, my=0.01),
                         dict(initial, step=50, time=1e-12, my=0.1)]
            self.tables.append([initial, steps[1].copy()])

    def write_fem_table(self, root, index, meta):
        rows = self.tables[index]
        columns = ["e_total", "step", "my", "mx", "t", "mz"]
        meta["problem_meta"]["entrypoint_kind"] = "direct"
        meta.update(problem_name="anisenergy", ir_version="v1", source_hash=None,
                    build_identity={"git_commit": "a" * 40, "built_at_utc": "2026-01-01T00:00:00Z"})
        producer = {key: meta[key] for key in ("problem_name", "ir_version", "source_hash", "build_identity")}
        producer.update(meta["execution_provenance"])
        policy = dict(target="results", format="zarr", layout="separate")
        identity = dict(target="results", stage_index=0, stage_id="direct")
        stage = dict(policy, stage_id="direct", stage_index=0, complete=True, provenance=producer,
                     schema_version="stage_autosave.v1", table_quantities=columns, table_sample_count=len(rows))
        aggregate = dict(policy, schema_version="fullmag.stage_autosave.artifact.v1", stages=[stage])
        attrs = dict(dimension_order=["sample", "quantity"], quantities=columns,
                     completion_stage_identity=identity, provenance=producer)
        shape = [len(rows), len(columns)]
        array = dict(zarr_format=2, dtype="<f8", order="C", shape=shape, chunks=shape,
                     compressor=None, filters=None, dimension_separator=".")
        table = root / "results.zarr/stages/stage_0000_direct/table"
        table.mkdir(parents=True)
        for path, data in ((root / "results.autosave.json", aggregate), (table.parent / "manifest.json", stage),
                           (table / ".zattrs", attrs), (table / ".zarray", array)):
            path.write_text(json.dumps(data), encoding="utf-8")
        values = [row["time" if key == "t" else key] for row in rows for key in columns]
        (table / "0.0").write_bytes(struct.pack(f"<{len(values)}d", *values))
        if index == 1 and self.edit_table:
            self.edit_table(table)

    def test_native_fem_initial_table_completes_both_stages_without_replacing_accepted_steps(self):
        self.use_fem_table()
        execution, obs, series = self.execute()
        self.assertEqual(execution["fidelity_status"], "verified")
        self.assertAlmostEqual(obs["energy_ratio_R"], 1e-8, delta=1e-15)
        self.assertEqual(series["x"][:4], [0., 2e-14, 1e-12, 1e-9])
        for i, boundary in enumerate(series["stage_boundaries"]):
            self.assertEqual(boundary["start"]["time"], 0.)
            self.assertEqual(boundary["start"]["my"], 0.)
            self.assertEqual(boundary["end"]["e_total"], self.steps[i][-1]["e_total"])
        self.assertEqual(self.execute(require_ratio=False)[2]["x"][0], 2e-14)

    def test_managed_fem_measurements_are_beside_the_bound_metadata(self):
        self.use_fem_table()
        self.managed = True
        execution, _, series = self.execute()
        self.assertEqual(execution["fidelity_status"], "verified")
        for boundary in series["stage_boundaries"]:
            self.assertEqual(boundary["start_source"], "stage_autosave")
        # A stray table outside the selected artifact directory must not be used.
        def move_table(table):
            artifacts = table.parents[3]
            for name in ("results.zarr", "results.autosave.json"):
                (artifacts / name).rename(artifacts.parent / name)

        self.edit_table = move_table
        self.assert_rejected("stage_2_samples")

    def test_fem_gpu_table_must_come_from_the_same_gpu(self):
        self.use_fem_table()
        self.gpu = GPU_B
        self.assertEqual(self.execute()[0]["fidelity_status"], "verified")

        def move_gpu(table):
            for path in (table.parents[3] / "results.autosave.json", table.parent / "manifest.json", table / ".zattrs"):
                path.write_text(path.read_text(encoding="utf-8").replace(GPU_B, GPU_A), encoding="utf-8")

        self.edit_table = move_gpu
        self.assert_rejected("stage_2_samples")

    def test_fem_missing_or_unbound_table_does_not_certify_an_initial_state(self):
        self.use_fem_table()
        for filename, changes in (
            ("../manifest.json", {"complete": False}),
            ("../../../../results.autosave.json", {"stages": []}),
            (".zattrs", {"completion_stage_identity": {"stage_id": "unrelated"}}),
            (".zattrs", {"quantities": ["step", "t", "mx", "my", "mz", "e_total"]}),
            (".zattrs", {"provenance": {"execution_engine": "fem_native_gpu"}}),
            (".zarray", {"chunks": [1, 6]}),
            (".zarray", {"dtype": ">f8"}),
        ):
            def edit(table):
                path = table / filename
                raw = json.loads(path.read_text(encoding="utf-8"))
                path.write_text(json.dumps({**raw, **changes}), encoding="utf-8")

            with self.subTest(filename=filename, changes=changes):
                self.edit_table = edit
                self.assert_rejected("stage_2_samples")
        self.edit_table = lambda table: (table / "0.0").write_bytes(b"truncated")
        self.assert_rejected("stage_2_samples")
        self.edit_table = lambda table: (table / "0.0").unlink()
        self.assert_rejected("stage_2_samples")

    def test_fem_table_must_start_at_zero_and_agree_with_the_accepted_trajectory(self):
        self.use_fem_table()
        first, later = self.tables[1]
        for row, changes in ((first, {"time": 1e-15}), (first, {"step": 1}), (first, {"e_total": math.inf}),
                             (later, {"step": 51}), (later, {"e_total": -2e-19}), (later, {"my": -0.5})):
            with self.subTest(changes=changes), patch.dict(row, changes):
                self.assert_rejected("stage_2_samples")
        self.tables[1] = [first]
        self.assert_rejected("stage_2_samples")

    def test_native_zero_time_step_cannot_be_overwritten_by_the_fem_table(self):
        self.use_fem_table()
        self.steps[1].insert(0, dict(self.tables[1][0], mx=0., mz=1.))
        self.assert_rejected("stage_2_m0")

    def test_nonfinite_difference_is_not_a_valid_zero_drift(self):
        self.steps[0][0]["e_total"] = 1e308
        self.steps[1][0]["e_total"] = 1e308
        self.steps[1][-1]["e_total"] = -1e308
        self.assert_rejected("energy_ratio_finite")

    def test_wrong_material_geometry_or_extra_physics_cannot_certify_the_benchmark(self):
        magnet = self.stages[1].problem.magnets[0]
        plan = self.plans[1]["backend_plan"]
        for obj, field, value in (
            (vars(magnet.geometry), "size", (128e-9, 128e-9, 4e-9)),
            (vars(magnet.material), "Ms", 8e5),
            (vars(magnet.material), "A", 13e-12),
            (vars(magnet.material), "Ku1", 5e5),
            (vars(magnet.material), "anisU", (1, 0, 0)),
            (plan["material"], "uniaxial_anisotropy_ku1", 0.),
            (plan["material"], "alpha_field", [0.1]),
            (plan, "enable_demag", True),
            (plan, "enable_exchange", False),
        ):
            with self.subTest(field=field), patch.dict(obj, {field: value}):
                self.assert_rejected("stage_2_model")
        for field in ((0., 0., 1.), (0.,), None):
            with self.subTest(field=field):
                self.stages[1].problem.energy[1:] = [type("Zeeman", (), {"B": field})()]
                self.assert_rejected("stage_2_field")
        self.stages[1].problem.energy[1:] = []
        plan["external_field"] = [0., 0., 0.1]
        self.assert_rejected("stage_2_field")

    def test_extra_action_and_reset_of_another_magnet_are_not_the_protocol(self):
        self.stages.insert(1, SimpleNamespace(action="relax"))
        self.assert_rejected("energy_ratio_stages")
        self.stages.pop(1)
        self.reset[0].object_id = "other"
        self.assert_rejected("stage_2_reset")

    def test_explicit_reset_must_match_authored_and_measured_magnetization(self):
        self.stages[1].magnetization_assignments = ()
        self.assert_rejected("stage_2_reset")
        self.stages[1].magnetization_assignments = self.reset
        self.stages[1].problem.magnets[0].m0.value = (0., 0., 1.)
        self.assert_rejected("stage_2_m0")
        self.stages[1].problem.magnets[0].m0.value = (1., 0., 0.1)
        self.steps[1][0].update(mx=0., my=0., mz=1.)
        self.assert_rejected("stage_2_m0")
        self.steps[0][0].pop("mx")
        self.assert_rejected("stage_1_m0")

    def test_incomplete_nonfinite_misordered_and_truncated_measurements(self):
        start, end = self.steps[1]
        for case in ([start], [dict(start, time=1e-15), end], [start, dict(end, time=0.9e-9)],
                     [start, dict(end, time=math.nan)], [start, dict(start), end],
                     [start, dict(end, e_total=math.inf)], [start, {"time": 1e-9}]):
            with self.subTest(case=case):
                self.steps[1] = case
                self.assert_rejected("stage_2_samples")

    def test_rejects_missing_dissipation_numerical_noise_and_increase(self):
        for energy in (-1e-19, -1e-19 - 1e-33, -0.5e-19):
            with self.subTest(energy=energy):
                self.steps[0][-1]["e_total"] = energy
                self.assert_rejected("energy_ratio_dissipation")

    def test_missing_or_nonfinite_interior_energy_samples_are_not_dropped(self):
        for i in (0, 1):
            for value in (None, math.nan, math.inf):
                with self.subTest(stage=i+1, value=value):
                    self.steps[i][1:-1] = [dict(self.steps[i][0], time=5e-10, e_total=value)]
                    self.assert_rejected(f"stage_{i+1}_samples")
            self.steps[i][1:-1] = []

    def test_damped_stage_cannot_hide_a_spike_between_valid_endpoints(self):
        self.steps[0].insert(1, dict(self.steps[0][0], time=5e-10, e_total=-1e-22))
        self.assert_rejected("energy_ratio_monotonic")
        self.steps[0][1]["e_total"] = -1e-19 + 1e-34
        self.assertEqual(self.execute()[0]["fidelity_status"], "verified")

    def test_postprocessing_preserves_the_native_trace_and_keeps_reset_separate(self):
        hook = lambda results: {"observables": {"extra": 1, "e_total_final": 7}, "series": {"x": [7], "channels": {}}}
        self.steps[0][-1]["time"] = 1e-9 - 1e-23
        execution, obs, series = self.execute(hook=hook)
        self.assertEqual(execution["fidelity_status"], "verified")
        self.assertEqual(obs["extra"], 1)
        self.assertEqual(obs["e_total_final"], obs["E2_1"])
        self.assertEqual(series["x"], [0., self.steps[0][-1]["time"], 2e-9])
        self.assertEqual(series["channels"]["e_total"], {
            "unit": "J", "values": [obs["E1_0"], obs["E1_1"], obs["E2_1"]],
        })
        self.assertEqual(series["stage_boundaries"][1]["start"]["e_total"], obs["E2_0"])

    def test_postprocessing_cannot_fabricate_an_accepted_ratio(self):
        self.steps[1][0]["e_total"] *= 2.
        self.assert_rejected("stage2_initial_energy_reset", hook=lambda results: {"energy_ratio_R": 0.})

    def test_large_undamped_drift_is_returned_for_the_separate_numeric_gate(self):
        self.steps[1][-1]["e_total"] = -1.5e-19
        execution, obs, _ = self.execute(hook=lambda results: {"energy_ratio_R": 0., "dE0": 0.})
        self.assertEqual(execution["fidelity_status"], "verified")
        self.assertAlmostEqual(obs["energy_ratio_R"], 0.5)
        self.assertEqual(obs["dE0"], obs["E2_1"] - obs["E2_0"])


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

    def test_managed_zarr_metadata_requires_the_matching_run_receipt(self):
        metadata, receipt = native_records(self.root)
        write_records(self.root, None, receipt)
        (self.root / "artifacts").mkdir()
        write_records(self.root / "artifacts", metadata, None)
        result = SimpleNamespace(output_dir=self.root)
        self.assertIsNone(_read_native_stage_provenance(result)["device"])
        (self.root / "fullmag-run.json").write_text("{}", encoding="utf-8")
        self.assertEqual(_read_native_stage_provenance(result)["gpu_uuid"], GPU_B)
        receipt["resolved"]["run_id"] = "another"
        write_records(self.root, None, receipt)
        with self.assertRaises(RuntimeError):
            _read_native_stage_provenance(result)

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


class FakeNativeProblem:
    """Top-level picklable Problem stand-in for fullmag-bin subprocess tests."""

    def __init__(self, *, backend: str = "fem", device: str = "gpu", precision: str = "double"):
        self.runtime = SimpleNamespace(
            backend_target=backend,
            device_target=device,
            execution_precision=precision,
        )
        self.study = None
        self.magnets = []


class FullmagBinExecutionTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)

    def tearDown(self):
        self.temp.cleanup()

    def _write_attested_artifacts(self, run_dir: Path, *, run_id: str = "run-session-1234-42", gpu: str | None = GPU_A):
        art_dir = run_dir / "artifacts"
        art_dir.mkdir(parents=True, exist_ok=True)
        meta, _ = native_records(run_dir, run_id=run_id, gpu=gpu)
        meta["build_identity"] = {
            "git_commit": "e9ef8e07877bb368540464046b3ac9ec998882bc",
            "built_at_utc": "2026-12-12T13:49:18Z",
            "source_snapshot_sha256": "a" * 64,
            "worktree_state": "clean",
        }
        meta_bytes = json.dumps(meta).encode("utf-8")
        (art_dir / "metadata.json").write_bytes(meta_bytes)
        (run_dir / "fullmag-run.json").write_text(json.dumps({"run_id": run_id}), encoding="utf-8")
        attestation = {
            "schema": "fullmag.run_artifact_attestation.v1",
            "status": "completed",
            "exit_code": 0,
            "run_id": run_id,
            "session_id": "session-1234-42",
            "source_sha256": "b" * 64,
            "metadata_relative_path": "artifacts/metadata.json",
            "metadata_sha256": hashlib.sha256(meta_bytes).hexdigest(),
            "manifest_sha256": "c" * 64,
        }
        (run_dir / ".fullmag-run-artifacts.v1.json").write_text(json.dumps(attestation), encoding="utf-8")
        return art_dir

    def test_run_artifact_attestation_binds_metadata_sha256_and_rejects_tampering(self):
        run_dir = self.root / "attested"
        art_dir = self._write_attested_artifacts(run_dir, run_id="run-session-99-1", gpu=GPU_A)
        observed = _read_native_stage_provenance(SimpleNamespace(output_dir=str(run_dir)), run_dir)
        self.assertEqual(observed["run_id"], "run-session-99-1")
        self.assertEqual(observed["backend"], "fdm")
        self.assertEqual(observed["device"], "gpu")
        self.assertEqual(observed["gpu_uuid"], GPU_A)
        self.assertEqual(observed["build_identity"]["git_commit"], "e9ef8e07877bb368540464046b3ac9ec998882bc")

        # Tampering with metadata.json after attestation must fail closed.
        tampered = json.loads((art_dir / "metadata.json").read_text(encoding="utf-8"))
        tampered["execution_provenance"]["precision"] = "single"
        (art_dir / "metadata.json").write_text(json.dumps(tampered), encoding="utf-8")
        with self.assertRaisesRegex(RuntimeError, "SHA-256 mismatch"):
            _read_native_stage_provenance(SimpleNamespace(output_dir=str(run_dir)), run_dir)

    def test_execute_captured_study_runs_real_problem_via_fullmag_bin_and_reads_4lane_artifacts(self):
        fake_bin = self.root / "fake-fullmag-bin"
        fake_bin.write_text(
            f"#!{sys.executable}\n"
            "import hashlib, json, runpy, sys\n"
            "from pathlib import Path\n"
            "runner_py = Path(sys.argv[1])\n"
            "out_idx = sys.argv.index('--output-dir') + 1\n"
            "out_dir = Path(sys.argv[out_idx]).resolve()\n"
            "ns = runpy.run_path(str(runner_py))\n"
            "prob = ns['problem']\n"
            "until = ns.get('DEFAULT_UNTIL')\n"
            "assert prob.runtime.backend_target == 'fem'\n"
            "assert prob.runtime.device_target == 'gpu'\n"
            "assert abs(until - 1.0e-17) < 1e-30\n"
            "art_dir = out_dir / 'artifacts'\n"
            "art_dir.mkdir(parents=True, exist_ok=True)\n"
            "run_id = 'run-session-777-1'\n"
            "storage = {'run_id': run_id, 'output_dir': str(out_dir), 'data_format': 'zarr'}\n"
            "(out_dir / 'output-storage.json').write_text(json.dumps({\n"
            "    'schema': 'fullmag.output_storage.resolved.v1', 'state': 'succeeded', 'resolved': storage\n"
            "}))\n"
            "(out_dir / 'fullmag-run.json').write_text(json.dumps({'run_id': run_id}))\n"
            "meta = {\n"
            "    'status': 'completed',\n"
            "    'build_identity': {\n"
            "        'git_commit': 'e9ef8e07877bb368540464046b3ac9ec998882bc',\n"
            "        'built_at_utc': '2026-12-12T13:49:18Z',\n"
            "        'source_snapshot_sha256': 'd' * 64,\n"
            "        'worktree_state': 'clean',\n"
            "    },\n"
            "    'demag_runtime': {'model': 'airbox', 'boundary_variant': 'robin'},\n"
            "    'execution_provenance': {\n"
            "        'execution_engine': 'fem_native_gpu',\n"
            "        'precision': 'double',\n"
            "        'resolved_integrator': 'rk4',\n"
            "        'device_name': 'NVIDIA GeForce RTX 3080',\n"
            "        'gpu_selection': {'resolved_gpu_uuid': " + repr(GPU_A) + ", 'resolved_gpu_name': 'NVIDIA GeForce RTX 3080'},\n"
            "        'execution_resolution': {\n"
            "            'resolved_execution': {'backend': 'fem', 'device': 'gpu', 'precision': 'double', 'mode': 'strict'},\n"
            "            'fallback_occurred': False,\n"
            "            'fallback_reason': None,\n"
            "        },\n"
            "    },\n"
            "    'problem_meta': {'runtime_metadata': {'resolved_output_storage': storage}},\n"
            "}\n"
            "meta_bytes = json.dumps(meta).encode('utf-8')\n"
            "(art_dir / 'metadata.json').write_bytes(meta_bytes)\n"
            "(out_dir / '.fullmag-run-artifacts.v1.json').write_text(json.dumps({\n"
            "    'schema': 'fullmag.run_artifact_attestation.v1',\n"
            "    'status': 'completed',\n"
            "    'exit_code': 0,\n"
            "    'run_id': run_id,\n"
            "    'session_id': 'session-777-1',\n"
            "    'source_sha256': 'e' * 64,\n"
            "    'metadata_relative_path': 'artifacts/metadata.json',\n"
            "    'metadata_sha256': hashlib.sha256(meta_bytes).hexdigest(),\n"
            "    'manifest_sha256': 'f' * 64,\n"
            "}))\n"
            "(art_dir / 'scalars.csv').write_text(\n"
            "    'step,time,solver_dt,mx,my,mz,E_ex,E_demag,E_ext,E_ani,E_total\\n'\n"
            "    '1,1.0e-17,1.0e-17,1.0,0.0,0.0,0.0,1.061032953945969e-21,0.0,0.0,1.061032953945969e-21\\n'\n"
            ")\n"
            "(art_dir / 'm_final.json').write_text(json.dumps({'values': [[1.0, 0.0, 0.0], [1.0, 0.0, 0.0]]}))\n"
            "print(json.dumps({'status': 'completed', 'workspace_dir': str(out_dir), 'artifact_dir': str(art_dir)}))\n",
            encoding="utf-8",
        )
        fake_bin.chmod(fake_bin.stat().st_mode | stat.S_IXUSR)

        class ForbiddenSim:
            def __init__(self, _):
                raise AssertionError("Simulation.run must not be called when fullmag-bin handles real Problem")

        out_dir = self.root / "study_out"
        stages = [SimpleNamespace(stage_id="stage_1", problem=FakeNativeProblem(), default_until_seconds=1.0e-17)]
        env = {
            "FULLMAG_BIN": str(fake_bin),
            "TESTLAB_ALLOCATED_GPU_UUID": GPU_A,
            "PYTHONPATH": str(Path(__file__).resolve().parent),
        }
        with patch.dict(os.environ, env, clear=False):
            execute_captured_study(
                fm_module=SimpleNamespace(Problem=FakeNativeProblem, Simulation=ForbiddenSim),
                captured_stages=stages,
                workspace_problem=None,
                script_globals={},
                out_dir=out_dir,
                spec={"discretization": "fem", "device": "gpu", "precision": "double"},
            )
        obs = json.loads((out_dir / "observables.json").read_text(encoding="utf-8"))
        self.assertAlmostEqual(obs["e_demag_final"], 1.061032953945969e-21, places=30)
        self.assertAlmostEqual(obs["mx_final"], 1.0)
        exec_rec = json.loads((out_dir / "fullmag_execution.json").read_text(encoding="utf-8"))
        self.assertEqual(exec_rec["resolved_lane"], "fem_gpu")
        self.assertEqual(exec_rec["run_id"], "run-session-777-1")
        self.assertEqual(exec_rec["confirmed_gpu_uuid"], GPU_A)
        self.assertEqual(exec_rec["resolved_solver_spec"]["fem_demag"], "poisson_robin")
        self.assertEqual(exec_rec["build_identity"]["git_commit"], "e9ef8e07877bb368540464046b3ac9ec998882bc")

    def test_fullmag_bin_nonzero_exit_fails_closed_without_fallback(self):
        fail_bin = self.root / "fail-fullmag-bin"
        fail_bin.write_text(
            f"#!{sys.executable}\n"
            "import sys\n"
            "sys.stderr.write('native FEM GPU unavailable\\n')\n"
            "sys.exit(14)\n",
            encoding="utf-8",
        )
        fail_bin.chmod(fail_bin.stat().st_mode | stat.S_IXUSR)

        class ForbiddenSim:
            def __init__(self, _):
                raise AssertionError("Must never fall back to Simulation.run on fullmag-bin failure")

        stages = [SimpleNamespace(stage_id="stage_1", problem=FakeNativeProblem(), default_until_seconds=1.0e-17)]
        env = {"FULLMAG_BIN": str(fail_bin), "PYTHONPATH": str(Path(__file__).resolve().parent)}
        with patch.dict(os.environ, env, clear=False):
            with self.assertRaisesRegex(RuntimeError, "fullmag-bin failed for stage 'stage_1'"):
                execute_captured_study(
                    fm_module=SimpleNamespace(Problem=FakeNativeProblem, Simulation=ForbiddenSim),
                    captured_stages=stages,
                    workspace_problem=None,
                    script_globals={},
                    out_dir=self.root / "fail_out",
                    spec={"discretization": "fem", "device": "gpu", "precision": "double"},
                )


def make_fem_gpu_receipt_dict(
    *,
    execution_class: str = "device_resident",
    resolved_host_operator_mask: int = 0,
    executed_host_operator_mask: int = 0,
    resolved_unknown_operator_mask: int = 0,
    executed_unknown_operator_mask: int = 0,
    fallback_count: int = 0,
    hot_loop_compute_h2d_bytes: int = 0,
    hot_loop_compute_d2h_bytes: int = 0,
    accounting_valid: bool = True,
    integrator: str = "rk4",
) -> dict:
    return {
        "requested": "strict_device",
        "resolved": execution_class,
        "executed": "cuda_fem",
        "execution_class": execution_class,
        "device_ordinal": 0,
        "precision": "double",
        "integrator": integrator,
        "required_operator_mask": 0x3FF,
        "resolved_device_operator_mask": 0x3FF,
        "resolved_host_operator_mask": resolved_host_operator_mask,
        "resolved_unknown_operator_mask": resolved_unknown_operator_mask,
        "executed_device_operator_mask": 0x3FF,
        "executed_host_operator_mask": executed_host_operator_mask,
        "executed_unknown_operator_mask": executed_unknown_operator_mask,
        "fallback_count": fallback_count,
        "accepted_step_count": 4,
        "rejected_attempt_count": 0,
        "failed_attempt_count": 0,
        "hot_loop_compute_h2d_bytes": hot_loop_compute_h2d_bytes,
        "hot_loop_compute_d2h_bytes": hot_loop_compute_d2h_bytes,
        "hot_loop_compute_host_sync_count": 0,
        "accounting_valid": accounting_valid,
    }


def make_fem_gpu_metadata(
    *,
    execution_class: str = "device_resident",
    resolved_host_operator_mask: int = 0,
    executed_host_operator_mask: int = 0,
    fallback_count: int = 0,
    hot_loop_compute_h2d_bytes: int = 0,
    hot_loop_compute_d2h_bytes: int = 0,
    accounting_valid: bool = True,
    minimizer_algorithm: str | None = None,
    flat_minimizer: bool = False,
    include_receipt: bool = True,
    mode: str = "strict",
    fem_demag: str = "poisson_robin",
    integrator: str | None = "rk4",
    gpu_uuid: str = GPU_A,
) -> dict:
    receipt = make_fem_gpu_receipt_dict(
        execution_class=execution_class,
        resolved_host_operator_mask=resolved_host_operator_mask,
        executed_host_operator_mask=executed_host_operator_mask,
        fallback_count=fallback_count,
        hot_loop_compute_h2d_bytes=hot_loop_compute_h2d_bytes,
        hot_loop_compute_d2h_bytes=hot_loop_compute_d2h_bytes,
        accounting_valid=accounting_valid,
        integrator="not_used" if minimizer_algorithm else (integrator or "rk4"),
    )
    prov: dict = {
        "execution_engine": "fem_native_gpu",
        "precision": "double",
        "device_name": "NVIDIA RTX 4080",
        "gpu_selection": {"resolved_gpu_uuid": gpu_uuid, "resolved_gpu_name": "NVIDIA RTX 4080"},
        "execution_resolution": {
            "resolved_execution": {
                "backend": "fem",
                "device": "gpu",
                "precision": "double",
                "mode": mode,
            },
            "fallback_occurred": False,
            "fallback_reason": None,
        },
    }
    if minimizer_algorithm:
        prov["resolved_energy_minimizer"] = minimizer_algorithm
        if include_receipt:
            if flat_minimizer:
                prov["fem_gpu_minimizer_execution_receipt"] = {
                    "schema_version": "fullmag.fem.gpu.minimizer_receipt.v1",
                    "algorithm": minimizer_algorithm,
                    **receipt,
                }
            else:
                prov["fem_gpu_minimizer_execution_receipt"] = {
                    "schema_version": "fullmag.fem.gpu.minimizer_receipt.v1",
                    "algorithm": minimizer_algorithm,
                    "accounting": receipt,
                }
    else:
        if integrator is not None:
            prov["resolved_integrator"] = integrator
        if include_receipt:
            prov["fem_gpu_execution_receipt"] = receipt

    demag_runtime = (
        {"model": "fredkin_koehler"}
        if fem_demag == "fredkin_koehler"
        else {"model": "airbox", "boundary_variant": "dirichlet" if fem_demag == "poisson_dirichlet" else "robin"}
    )
    return {
        "status": "completed",
        "demag_runtime": demag_runtime,
        "execution_provenance": prov,
    }


def make_fdm_gpu_metadata(
    *,
    precision: str = "double",
    realization_id: str = "fullmag.fdm.cuda.precision.full_double.v1",
    flat_contract: str | None = None,
    fallback_count: int = 0,
    hot_loop_full_vector_d2h_bytes: int = 0,
    accounting_valid: bool = True,
    integrator: str = "rk45",
) -> dict:
    fdm_receipt: dict = {
        "requested": "gpu",
        "resolved": "device_resident",
        "executed": "cuda_fdm",
        "device": "cuda:0",
        "precision": precision,
        "fallback_count": fallback_count,
        "transfer_counts": {
            "setup_full_vector_h2d_bytes": 4096,
            "hot_loop_full_vector_d2h_bytes": hot_loop_full_vector_d2h_bytes,
        },
        "accounting_valid": accounting_valid,
    }
    if flat_contract is not None:
        fdm_receipt["precision_contract"] = flat_contract
    else:
        storage = "single" if "single_storage" in realization_id else "double"
        fdm_receipt["precision_policy"] = {
            "schema_version": "fullmag.fdm.cuda.precision-policy.v1",
            "requested": precision,
            "resolved": {
                "storage": storage,
                "compute": storage,
                "fft": storage,
                "reduction": "double",
                "realization_id": realization_id,
            },
            "executed": {
                "storage": storage,
                "compute": storage,
                "fft": storage,
                "reduction": "double",
                "realization_id": realization_id,
            },
            "accounting_valid": accounting_valid,
        }
    return {
        "status": "completed",
        "execution_provenance": {
            "execution_engine": "cuda_fdm",
            "precision": precision,
            "resolved_integrator": integrator,
            "gpu_selection": {"resolved_gpu_uuid": GPU_A, "resolved_gpu_name": "NVIDIA RTX 4080"},
            "execution_resolution": {
                "resolved_execution": {
                    "backend": "fdm",
                    "device": "gpu",
                    "precision": precision,
                    "mode": "strict",
                },
                "fallback_occurred": False,
                "fallback_reason": None,
            },
            "fdm_gpu_execution_receipt": fdm_receipt,
        },
    }


class Relaxation(SimpleNamespace):
    pass


class FourLaneReceiptAndMultistageProvenanceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name).resolve()

    def tearDown(self):
        self.temp.cleanup()

    def test_multistage_provenance_rejects_stage1_hybrid_cpu_poisson(self):
        stage1_meta = make_fem_gpu_metadata(
            execution_class="hybrid_cpu_poisson",
            executed_host_operator_mask=4,
            fallback_count=1,
            hot_loop_compute_h2d_bytes=8192,
            hot_loop_compute_d2h_bytes=8192,
        )
        stage2_meta = make_fem_gpu_metadata(
            execution_class="device_resident",
            executed_host_operator_mask=0,
            fallback_count=0,
            hot_loop_compute_h2d_bytes=0,
            hot_loop_compute_d2h_bytes=0,
        )
        checks = verify_multistage_provenance(
            [stage1_meta, stage2_meta],
            requested_spec={"discretization": "fem", "device": "gpu", "precision": "double"},
        )
        failed_codes = [c["check_id"] for c in checks if not c["passed"]]
        self.assertIn("FEM_GPU_HYBRID_FALLBACK_FORBIDDEN", failed_codes)

    def test_fem_gpu_receipt_allows_hybrid_only_when_explicitly_requested_and_rejects_missing_or_invalid(self):
        stage1_hybrid = make_fem_gpu_metadata(
            execution_class="hybrid_cpu_poisson",
            executed_host_operator_mask=4,
            fallback_count=1,
            hot_loop_compute_h2d_bytes=8192,
            hot_loop_compute_d2h_bytes=8192,
            mode="hybrid_cpu_poisson",
        )
        stage2_resident = make_fem_gpu_metadata(execution_class="device_resident")
        allowed_checks = verify_multistage_provenance(
            [stage1_hybrid, stage2_resident],
            requested_spec={
                "discretization": "fem",
                "device": "gpu",
                "precision": "double",
                "execution_mode": "hybrid_cpu_poisson",
            },
        )
        self.assertEqual([c["check_id"] for c in allowed_checks if not c["passed"]], [])

        allowed_canonical_hybrid = verify_multistage_provenance(
            [stage1_hybrid, stage2_resident],
            requested_spec={
                "discretization": "fem",
                "device": "gpu",
                "precision": "double",
                "execution_mode": "hybrid",
            },
        )
        self.assertEqual([c["check_id"] for c in allowed_canonical_hybrid if not c["passed"]], [])

        for bad_meta in (
            make_fem_gpu_metadata(include_receipt=False),
            make_fem_gpu_metadata(accounting_valid=False),
            make_fem_gpu_metadata(resolved_host_operator_mask=2),
            make_fem_gpu_metadata(hot_loop_compute_h2d_bytes=64),
            make_fem_gpu_metadata(hot_loop_compute_d2h_bytes=64),
            make_fem_gpu_metadata(fallback_count=1),
        ):
            _, _, checks = _validate_stage_gpu_receipts(
                bad_meta,
                backend="fem",
                device="gpu",
                precision="double",
                requested_mode="strict",
            )
            self.assertIn(
                "FEM_GPU_HYBRID_FALLBACK_FORBIDDEN",
                [c["check_id"] for c in checks if not c["passed"]],
            )

    def test_fem_gpu_minimizer_receipt_parses_accounting_subobject_and_flat_fields(self):
        nested_min = make_fem_gpu_metadata(
            minimizer_algorithm="projected_gradient_bb",
            execution_class="device_resident",
        )
        fem_rec, fdm_rec, checks = _validate_stage_gpu_receipts(
            nested_min,
            backend="fem",
            device="gpu",
            precision="double",
            requested_mode="strict",
        )
        self.assertIsNotNone(fem_rec)
        self.assertIsNone(fdm_rec)
        self.assertEqual(fem_rec["execution_class"], "device_resident")
        self.assertEqual(fem_rec["minimizer_algorithm"], "projected_gradient_bb")
        self.assertEqual([c for c in checks if not c["passed"]], [])

        flat_bad_min = make_fem_gpu_metadata(
            minimizer_algorithm="nonlinear_cg",
            flat_minimizer=True,
            execution_class="hybrid_cpu_poisson",
            executed_host_operator_mask=4,
            fallback_count=1,
        )
        fem_bad, _, bad_checks = _validate_stage_gpu_receipts(
            flat_bad_min,
            backend="fem",
            device="gpu",
            precision="double",
            requested_mode="strict",
        )
        self.assertEqual(fem_bad["minimizer_algorithm"], "nonlinear_cg")
        self.assertIn(
            "FEM_GPU_HYBRID_FALLBACK_FORBIDDEN",
            [c["check_id"] for c in bad_checks if not c["passed"]],
        )

    def test_fdm_gpu_receipt_enforces_precision_contract(self):
        bad_double = make_fdm_gpu_metadata(
            precision="double",
            realization_id="fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1",
        )
        _, fdm_rec, checks = _validate_stage_gpu_receipts(
            bad_double,
            backend="fdm",
            device="gpu",
            precision="double",
            requested_mode="strict",
        )
        self.assertIsNotNone(fdm_rec)
        self.assertEqual(fdm_rec["precision_contract"], "single_storage_fp64_reduction.v1")
        self.assertIn(
            "FDM_GPU_PRECISION_CONTRACT_MISMATCH",
            [c["check_id"] for c in checks if not c["passed"]],
        )

        good_single = make_fdm_gpu_metadata(
            precision="single",
            flat_contract="single_storage_fp64_reduction.v1",
        )
        _, fdm_single, single_checks = _validate_stage_gpu_receipts(
            good_single,
            backend="fdm",
            device="gpu",
            precision="single",
            requested_mode="strict",
        )
        self.assertEqual(fdm_single["precision_contract"], "single_storage_fp64_reduction.v1")
        self.assertEqual([c for c in single_checks if not c["passed"]], [])

    def test_multistage_provenance_enforces_integrator_on_time_evolution_and_relaxation_on_relax_stages(self):
        stage1_relax = make_fem_gpu_metadata(
            minimizer_algorithm="llg_overdamped",
            execution_class="device_resident",
        )
        stage2_dyn = make_fem_gpu_metadata(
            integrator="heun",
            execution_class="device_resident",
        )
        checks = verify_multistage_provenance(
            [stage1_relax, stage2_dyn],
            requested_spec={
                "discretization": "fem",
                "device": "gpu",
                "precision": "double",
                "relaxation": "projected_gradient_bb",
                "integrator": "rk45",
            },
        )
        failed = {c["check_id"] for c in checks if not c["passed"]}
        self.assertIn("RELAXATION_MISMATCH", failed)
        self.assertIn("INTEGRATOR_MISMATCH", failed)

        matching_checks = verify_multistage_provenance(
            [stage1_relax, stage2_dyn],
            requested_spec={
                "discretization": "fem",
                "device": "gpu",
                "precision": "double",
                "relaxation": "llg_overdamped",
                "integrator": "heun",
            },
        )
        self.assertEqual([c for c in matching_checks if not c["passed"]], [])

    def test_execute_captured_study_persists_all_stages_provenance_and_exposes_stage1_hybrid_violation(self):
        stage1_prob = SimpleNamespace(
            runtime=SimpleNamespace(backend_target="fem", device_target="gpu", execution_precision="double", execution_mode="strict"),
            study=Relaxation(algorithm="projected_gradient_bb"),
        )
        stage2_prob = SimpleNamespace(
            runtime=SimpleNamespace(backend_target="fem", device_target="gpu", execution_precision="double", execution_mode="strict"),
            study=TimeEvolution(dynamics=LLG(integrator="rk4")),
        )
        stages = [
            SimpleNamespace(stage_id="stage_1", problem=stage1_prob, default_until_seconds=1e-12),
            SimpleNamespace(stage_id="stage_2", problem=stage2_prob, default_until_seconds=1e-12),
        ]

        class TwoStageFemGpuSim:
            def __init__(self, _):
                pass

            def run(self, *, until, output_dir):
                out = Path(output_dir).resolve()
                is_first = out.name in ("stage_1", "stage_0000")
                run_id = "run-fem-1" if is_first else "run-fem-2"
                storage = {"run_id": run_id, "output_dir": str(out), "data_format": "zarr"}
                if is_first:
                    meta = make_fem_gpu_metadata(
                        minimizer_algorithm="projected_gradient_bb",
                        execution_class="hybrid_cpu_poisson",
                        executed_host_operator_mask=4,
                        fallback_count=1,
                        hot_loop_compute_h2d_bytes=8192,
                        hot_loop_compute_d2h_bytes=8192,
                    )
                else:
                    meta = make_fem_gpu_metadata(
                        integrator="rk4",
                        execution_class="device_resident",
                    )
                meta["problem_meta"] = {"runtime_metadata": {"resolved_output_storage": storage}}
                receipt = {"schema": "fullmag.output_storage.resolved.v1", "state": "succeeded", "resolved": storage}
                write_records(out, meta, receipt)
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[{"time": until or 1e-12, "mx": 1.0, "my": 0.0, "mz": 0.0, "e_total": -1.0e-19}],
                )

        with patch.dict(os.environ, {"TESTLAB_ALLOCATED_GPU_UUID": GPU_A}, clear=True):
            exec_path = execute_captured_study(
                fm_module=SimpleNamespace(Simulation=TwoStageFemGpuSim),
                captured_stages=stages,
                workspace_problem=None,
                script_globals={},
                out_dir=self.root / "two_stage_out",
                spec={
                    "discretization": "fem",
                    "device": "gpu",
                    "precision": "double",
                    "execution_mode": "strict",
                    "relaxation": "projected_gradient_bb",
                    "integrator": "rk4",
                },
            )
        manifest = json.loads(exec_path.read_text(encoding="utf-8"))
        self.assertEqual(len(manifest["stages_provenance"]), 2)
        s1, s2 = manifest["stages_provenance"]
        self.assertEqual(s1["stage_id"], "stage_1")
        self.assertEqual(s1["study_kind"], "Relaxation")
        self.assertEqual(s1["relaxation"], "projected_gradient_bb")
        self.assertEqual(s1["fem_gpu_receipt"]["execution_class"], "hybrid_cpu_poisson")
        self.assertEqual(s2["stage_id"], "stage_2")
        self.assertEqual(s2["study_kind"], "TimeEvolution")
        self.assertEqual(s2["integrator"], "rk4")
        self.assertEqual(s2["fem_gpu_receipt"]["execution_class"], "device_resident")
        # Stage 2's clean receipt must never hide Stage 1's hybrid fallback in top-level summary or fidelity_status
        self.assertEqual(manifest["fem_gpu_receipt"]["execution_class"], "hybrid_cpu_poisson")
        self.assertEqual(manifest["fidelity_status"], "diverged")
        self.assertIn(
            "FEM_GPU_HYBRID_FALLBACK_FORBIDDEN",
            [c["check_id"] for c in manifest["fidelity_checks"] if not c["passed"]],
        )

    def test_dual_rk_and_minimizer_receipts_on_same_stage_never_mask_minimizer_fallback(self):
        meta = make_fem_gpu_metadata(execution_class="device_resident")
        meta["execution_provenance"]["fem_gpu_minimizer_execution_receipt"] = {
            "schema_version": "fullmag.fem.gpu.minimizer_receipt.v1",
            "algorithm": "projected_gradient_bb",
            "accounting": make_fem_gpu_receipt_dict(
                execution_class="hybrid_cpu_poisson",
                executed_host_operator_mask=4,
                fallback_count=1,
                hot_loop_compute_h2d_bytes=4096,
                hot_loop_compute_d2h_bytes=4096,
                integrator="not_used",
            ),
        }
        fem_rec, _, checks = _validate_stage_gpu_receipts(
            meta,
            backend="fem",
            device="gpu",
            precision="double",
            requested_mode="strict",
        )
        self.assertEqual(fem_rec["execution_class"], "hybrid_cpu_poisson")
        self.assertIn(
            "FEM_GPU_HYBRID_FALLBACK_FORBIDDEN",
            [c["check_id"] for c in checks if not c["passed"]],
        )

    def test_incomplete_later_stage_metadata_does_not_suppress_earlier_stage_hybrid_violation(self):
        prob = SimpleNamespace(
            runtime=SimpleNamespace(backend_target="fem", device_target="gpu", execution_precision="double", execution_mode="strict"),
            study=TimeEvolution(dynamics=LLG(integrator="rk4")),
        )
        stages = [
            SimpleNamespace(stage_id="stage_1", problem=prob, default_until_seconds=1e-12),
            SimpleNamespace(stage_id="stage_2", problem=prob, default_until_seconds=1e-12),
        ]

        class PartialSim:
            def __init__(self, _):
                pass

            def run(self, *, until, output_dir):
                out = Path(output_dir).resolve()
                run_id = "run-1" if out.name == "stage_1" else "run-2"
                storage = {"run_id": run_id, "output_dir": str(out), "data_format": "zarr"}
                receipt = {"schema": "fullmag.output_storage.resolved.v1", "state": "succeeded", "resolved": storage}
                if out.name == "stage_1":
                    meta = make_fem_gpu_metadata(
                        execution_class="hybrid_cpu_poisson",
                        executed_host_operator_mask=4,
                        fallback_count=1,
                    )
                    meta["problem_meta"] = {"runtime_metadata": {"resolved_output_storage": storage}}
                else:
                    meta = {}
                write_records(out, meta, receipt)
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[{"time": until or 1e-12, "mx": 1.0, "my": 0.0, "mz": 0.0}],
                )

        with patch.dict(os.environ, {}, clear=True):
            exec_path = execute_captured_study(
                fm_module=SimpleNamespace(Simulation=PartialSim),
                captured_stages=stages,
                workspace_problem=None,
                script_globals={},
                out_dir=self.root / "partial_violation_out",
                spec={"discretization": "fem", "device": "gpu", "precision": "double"},
            )
        manifest = json.loads(exec_path.read_text(encoding="utf-8"))
        self.assertFalse(manifest["provenance_verified"])
        self.assertIsNone(manifest["resolved_solver_spec"])
        self.assertEqual(manifest["fidelity_status"], "diverged")
        self.assertIn(
            "FEM_GPU_HYBRID_FALLBACK_FORBIDDEN",
            [c["check_id"] for c in manifest["fidelity_checks"] if not c["passed"]],
        )

    def test_fullmag_bin_multistage_fem_gpu_extracts_minimizer_and_rk_receipts_into_stages_provenance(self):
        fake_bin = self.root / "fake-multistage-fullmag-bin"
        fake_bin.write_text(
            f"#!{sys.executable}\n"
            "import hashlib, json, runpy, sys\n"
            "from pathlib import Path\n"
            "runner_py = Path(sys.argv[1])\n"
            "out_dir = Path(sys.argv[sys.argv.index('--output-dir') + 1]).resolve()\n"
            "ns = runpy.run_path(str(runner_py))\n"
            "is_relax = out_dir.name.startswith(('stage_1', 'stage_0000'))\n"
            "art_dir = out_dir / 'artifacts'\n"
            "art_dir.mkdir(parents=True, exist_ok=True)\n"
            "run_id = 'run-bin-relax-1' if is_relax else 'run-bin-dyn-2'\n"
            "storage = {'run_id': run_id, 'output_dir': str(out_dir), 'data_format': 'zarr'}\n"
            "(out_dir / 'output-storage.json').write_text(json.dumps({\n"
            "    'schema': 'fullmag.output_storage.resolved.v1', 'state': 'succeeded', 'resolved': storage\n"
            "}))\n"
            "(out_dir / 'fullmag-run.json').write_text(json.dumps({'run_id': run_id}))\n"
            "receipt_core = {\n"
            "    'requested': 'strict_device', 'resolved': 'device_resident', 'executed': 'cuda_fem',\n"
            "    'execution_class': 'device_resident', 'resolved_host_operator_mask': 0,\n"
            "    'executed_host_operator_mask': 0, 'fallback_count': 0,\n"
            "    'hot_loop_compute_h2d_bytes': 0, 'hot_loop_compute_d2h_bytes': 0, 'accounting_valid': True,\n"
            "}\n"
            "prov = {\n"
            "    'execution_engine': 'fem_native_gpu',\n"
            "    'precision': 'double',\n"
            "    'device_name': 'NVIDIA RTX 4080',\n"
            "    'gpu_selection': {'resolved_gpu_uuid': " + repr(GPU_A) + ", 'resolved_gpu_name': 'NVIDIA RTX 4080'},\n"
            "    'execution_resolution': {\n"
            "        'resolved_execution': {'backend': 'fem', 'device': 'gpu', 'precision': 'double', 'mode': 'strict'},\n"
            "        'fallback_occurred': False, 'fallback_reason': None,\n"
            "    },\n"
            "}\n"
            "if is_relax:\n"
            "    prov['resolved_energy_minimizer'] = 'projected_gradient_bb'\n"
            "    prov['fem_gpu_minimizer_execution_receipt'] = {\n"
            "        'schema_version': 'fullmag.fem.gpu.minimizer_receipt.v1',\n"
            "        'algorithm': 'projected_gradient_bb',\n"
            "        'accounting': dict(receipt_core, integrator='not_used'),\n"
            "    }\n"
            "else:\n"
            "    prov['resolved_integrator'] = 'rk4'\n"
            "    prov['fem_gpu_execution_receipt'] = dict(receipt_core, integrator='rk4')\n"
            "meta = {\n"
            "    'status': 'completed',\n"
            "    'demag_runtime': {'model': 'airbox', 'boundary_variant': 'robin'},\n"
            "    'execution_provenance': prov,\n"
            "    'problem_meta': {'runtime_metadata': {'resolved_output_storage': storage}},\n"
            "}\n"
            "meta_bytes = json.dumps(meta).encode('utf-8')\n"
            "(art_dir / 'metadata.json').write_bytes(meta_bytes)\n"
            "(out_dir / '.fullmag-run-artifacts.v1.json').write_text(json.dumps({\n"
            "    'schema': 'fullmag.run_artifact_attestation.v1', 'status': 'completed', 'exit_code': 0,\n"
            "    'run_id': run_id, 'session_id': 'sess-bin', 'source_sha256': 'a' * 64,\n"
            "    'metadata_relative_path': 'artifacts/metadata.json',\n"
            "    'metadata_sha256': hashlib.sha256(meta_bytes).hexdigest(), 'manifest_sha256': 'b' * 64,\n"
            "}))\n"
            "(art_dir / 'scalars.csv').write_text('step,time,mx,my,mz,E_total\\n1,1e-12,1.0,0.0,0.0,-1e-19\\n')\n"
            "(art_dir / 'm_final.json').write_text(json.dumps({'values': [[1.0, 0.0, 0.0]]}))\n"
            "print(json.dumps({'status': 'completed', 'workspace_dir': str(out_dir), 'artifact_dir': str(art_dir)}))\n",
            encoding="utf-8",
        )
        fake_bin.chmod(fake_bin.stat().st_mode | stat.S_IXUSR)

        p1 = FakeNativeProblem(backend="fem", device="gpu", precision="double")
        p1.study = Relaxation(algorithm="projected_gradient_bb")
        p2 = FakeNativeProblem(backend="fem", device="gpu", precision="double")
        p2.study = TimeEvolution(dynamics=LLG(integrator="rk4"))
        stages = [
            SimpleNamespace(stage_id="stage_1", problem=p1, default_until_seconds=1e-12),
            SimpleNamespace(stage_id="stage_2", problem=p2, default_until_seconds=1e-12),
        ]
        env = {
            "FULLMAG_BIN": str(fake_bin),
            "TESTLAB_ALLOCATED_GPU_UUID": GPU_A,
            "PYTHONPATH": str(Path(__file__).resolve().parent),
        }
        with patch.dict(os.environ, env, clear=False):
            exec_path = execute_captured_study(
                fm_module=SimpleNamespace(Problem=FakeNativeProblem, Simulation=None),
                captured_stages=stages,
                workspace_problem=None,
                script_globals={},
                out_dir=self.root / "bin_multistage_out",
                spec={
                    "discretization": "fem",
                    "device": "gpu",
                    "precision": "double",
                    "relaxation": "projected_gradient_bb",
                    "integrator": "rk4",
                },
            )
        manifest = json.loads(exec_path.read_text(encoding="utf-8"))
        self.assertTrue(manifest["provenance_verified"])
        self.assertEqual(len(manifest["stages_provenance"]), 2)
        self.assertEqual(manifest["stages_provenance"][0]["relaxation"], "projected_gradient_bb")
        self.assertEqual(
            manifest["stages_provenance"][0]["fem_gpu_receipt"]["minimizer_algorithm"],
            "projected_gradient_bb",
        )
        self.assertEqual(manifest["stages_provenance"][1]["integrator"], "rk4")
        self.assertEqual(manifest["fem_gpu_receipt"]["execution_class"], "device_resident")
        self.assertEqual(manifest["resolved_solver_spec"]["relaxation"], "projected_gradient_bb")
        self.assertEqual(manifest["resolved_solver_spec"]["integrator"], "rk4")

    def test_authored_hybrid_mode_is_preserved_when_spec_omits_execution_mode(self):
        prob = SimpleNamespace(
            runtime=SimpleNamespace(
                backend_target="fem",
                device_target="gpu",
                execution_precision="double",
                execution_mode="hybrid",
            ),
            study=TimeEvolution(dynamics=LLG(integrator="rk4")),
        )
        stages = [SimpleNamespace(stage_id="stage_1", problem=prob, default_until_seconds=1e-12)]

        class HybridSim:
            def __init__(self, _):
                pass

            def run(self, *, until, output_dir):
                out = Path(output_dir).resolve()
                storage = {"run_id": "run-hybrid-1", "output_dir": str(out), "data_format": "zarr"}
                meta = make_fem_gpu_metadata(
                    execution_class="hybrid_cpu_poisson",
                    executed_host_operator_mask=4,
                    fallback_count=1,
                    hot_loop_compute_h2d_bytes=8192,
                    hot_loop_compute_d2h_bytes=8192,
                    mode="hybrid",
                )
                meta["problem_meta"] = {"runtime_metadata": {"resolved_output_storage": storage}}
                receipt = {"schema": "fullmag.output_storage.resolved.v1", "state": "succeeded", "resolved": storage}
                write_records(out, meta, receipt)
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[{"time": until or 1e-12, "mx": 1.0, "my": 0.0, "mz": 0.0}],
                )

        with patch.dict(os.environ, {}, clear=True):
            exec_path = execute_captured_study(
                fm_module=SimpleNamespace(Simulation=HybridSim),
                captured_stages=stages,
                workspace_problem=None,
                script_globals={},
                out_dir=self.root / "authored_hybrid_out",
                spec={"discretization": "fem", "device": "gpu", "precision": "double"},
            )
        manifest = json.loads(exec_path.read_text(encoding="utf-8"))
        self.assertNotEqual(manifest["fidelity_status"], "diverged")
        self.assertEqual([c for c in manifest["fidelity_checks"] if not c["passed"]], [])
        self.assertEqual(manifest["fem_gpu_receipt"]["execution_class"], "hybrid_cpu_poisson")

    def test_missing_stage1_metadata_on_fem_gpu_never_borrows_stage2_clean_receipt_and_emits_forbidden_fallback(self):
        prob = SimpleNamespace(
            runtime=SimpleNamespace(
                backend_target="fem",
                device_target="gpu",
                execution_precision="double",
                execution_mode="strict",
            ),
            study=TimeEvolution(dynamics=LLG(integrator="rk4")),
        )
        stages = [
            SimpleNamespace(stage_id="stage_1", problem=prob, default_until_seconds=1e-12),
            SimpleNamespace(stage_id="stage_2", problem=prob, default_until_seconds=1e-12),
        ]

        class MissingStage1FemGpuSim:
            def __init__(self, _):
                pass

            def run(self, *, until, output_dir):
                out = Path(output_dir).resolve()
                is_first = out.name in ("stage_1", "stage_0000")
                run_id = "run-fem-m1" if is_first else "run-fem-m2"
                storage = {"run_id": run_id, "output_dir": str(out), "data_format": "zarr"}
                receipt = {"schema": "fullmag.output_storage.resolved.v1", "state": "succeeded", "resolved": storage}
                if is_first:
                    meta = {}
                else:
                    meta = make_fem_gpu_metadata(execution_class="device_resident")
                    meta["problem_meta"] = {"runtime_metadata": {"resolved_output_storage": storage}}
                write_records(out, meta, receipt)
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[{"time": until or 1e-12, "mx": 1.0, "my": 0.0, "mz": 0.0}],
                )

        with patch.dict(os.environ, {}, clear=True):
            exec_path = execute_captured_study(
                fm_module=SimpleNamespace(Simulation=MissingStage1FemGpuSim),
                captured_stages=stages,
                workspace_problem=None,
                script_globals={},
                out_dir=self.root / "missing_stage1_fem_gpu_out",
                spec={"discretization": "fem", "device": "gpu", "precision": "double"},
            )
        manifest = json.loads(exec_path.read_text(encoding="utf-8"))
        self.assertFalse(manifest["provenance_verified"])
        self.assertIsNone(manifest["resolved_solver_spec"])
        self.assertIsNone(manifest["fem_gpu_receipt"])
        self.assertEqual(manifest["fidelity_status"], "diverged")
        self.assertIn(
            "FEM_GPU_HYBRID_FALLBACK_FORBIDDEN",
            [c["check_id"] for c in manifest["fidelity_checks"] if not c["passed"]],
        )

        # Also verify clean Stage 2 fdm_gpu_receipt is not borrowed at top level when Stage 1 metadata is missing
        fdm_prob = SimpleNamespace(
            runtime=SimpleNamespace(
                backend_target="fdm",
                device_target="gpu",
                execution_precision="double",
                execution_mode="strict",
            ),
            study=TimeEvolution(dynamics=LLG(integrator="rk45")),
        )
        fdm_stages = [
            SimpleNamespace(stage_id="stage_1", problem=fdm_prob, default_until_seconds=1e-12),
            SimpleNamespace(stage_id="stage_2", problem=fdm_prob, default_until_seconds=1e-12),
        ]

        class MissingStage1FdmGpuSim:
            def __init__(self, _):
                pass

            def run(self, *, until, output_dir):
                out = Path(output_dir).resolve()
                is_first = out.name in ("stage_1", "stage_0000")
                run_id = "run-fdm-m1" if is_first else "run-fdm-m2"
                storage = {"run_id": run_id, "output_dir": str(out), "data_format": "zarr"}
                receipt = {"schema": "fullmag.output_storage.resolved.v1", "state": "succeeded", "resolved": storage}
                if is_first:
                    meta = {}
                else:
                    meta = make_fdm_gpu_metadata(precision="double")
                    meta["problem_meta"] = {"runtime_metadata": {"resolved_output_storage": storage}}
                write_records(out, meta, receipt)
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[{"time": until or 1e-12, "mx": 1.0, "my": 0.0, "mz": 0.0}],
                )

        with patch.dict(os.environ, {}, clear=True):
            fdm_exec_path = execute_captured_study(
                fm_module=SimpleNamespace(Simulation=MissingStage1FdmGpuSim),
                captured_stages=fdm_stages,
                workspace_problem=None,
                script_globals={},
                out_dir=self.root / "missing_stage1_fdm_gpu_out",
                spec={"discretization": "fdm", "device": "gpu", "precision": "double"},
            )
        fdm_manifest = json.loads(fdm_exec_path.read_text(encoding="utf-8"))
        self.assertFalse(fdm_manifest["provenance_verified"])
        self.assertIsNone(fdm_manifest["resolved_solver_spec"])
        self.assertNotIn("fdm_gpu_receipt", fdm_manifest)


class FdmMultilayerAndExchangeLengthFidelityTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_preserves_fdm_multilayer_discretization_in_resolved_spec_and_stages_provenance(self) -> None:
        prob = SimpleNamespace(
            runtime=SimpleNamespace(
                backend_target="fdm",
                device_target="gpu",
                execution_precision="single",
                execution_mode="strict",
            ),
            study=TimeEvolution(dynamics=LLG(integrator="rk45")),
        )
        stages = [SimpleNamespace(stage_id="stage_1", problem=prob, default_until_seconds=1e-12)]

        class MultilayerFdmGpuSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                storage = {"run_id": "run-ml-1", "output_dir": str(out), "data_format": "zarr"}
                meta = make_fdm_gpu_metadata(
                    precision="single",
                    realization_id="fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1",
                )
                meta["problem_meta"] = {"runtime_metadata": {"resolved_output_storage": storage}}
                meta["execution_plan"] = {
                    "backend_plan": {
                        "kind": "fdm",
                        "multilayer_layout": {
                            "mode": "two_d_stack",
                            "layers": [
                                {"layer_id": "free", "native_cell_size": [2.0e-9, 2.0e-9, 1.0e-9]},
                                {"layer_id": "ref", "native_cell_size": [2.0e-9, 2.0e-9, 1.0e-9]},
                            ],
                        },
                        "material": {
                            "saturation_magnetisation": 800.0e3,
                            "exchange_stiffness": 13.0e-12,
                        },
                        "enable_exchange": True,
                    }
                }
                receipt = {
                    "schema": "fullmag.output_storage.resolved.v1",
                    "state": "succeeded",
                    "resolved": storage,
                }
                write_records(out, meta, receipt)
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[{"time": until or 1e-12, "mx": 1.0, "my": 0.0, "mz": 0.0}],
                )

        with patch.dict(os.environ, {}, clear=True):
            exec_path = execute_captured_study(
                fm_module=SimpleNamespace(Simulation=MultilayerFdmGpuSim),
                captured_stages=stages,
                workspace_problem=None,
                script_globals={},
                out_dir=self.root / "fdm_multilayer_out",
                spec={"discretization": "fdm_multilayer", "device": "gpu", "precision": "single"},
            )
        manifest = json.loads(exec_path.read_text(encoding="utf-8"))
        self.assertTrue(manifest["provenance_verified"])
        self.assertEqual(manifest["resolved_lane"], "fdm_gpu")
        self.assertEqual(manifest["resolved_solver_spec"]["discretization"], "fdm_multilayer")
        self.assertEqual(
            manifest["resolved_solver_spec"]["fdm_precision_policy"],
            "fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1",
        )
        self.assertEqual(len(manifest["stages_provenance"]), 1)
        self.assertEqual(manifest["stages_provenance"][0]["discretization"], "fdm_multilayer")
        self.assertNotIn(
            "DISCRETIZATION_MISMATCH",
            [c["check_id"] for c in manifest["fidelity_checks"] if not c["passed"]],
        )

    def test_emits_under_resolved_exchange_length_warning_when_h_max_body_exceeds_min_l_ex_delta_w(self) -> None:
        # Ms = 800 kA/m, Aex = 13 pJ/m -> l_ex ≈ 5.686 nm; Ku1 = 1.3 MJ/m^3 -> delta_w ≈ 3.162 nm.
        # With cell_size = [4 nm, 4 nm, 2 nm], h_max_body = 4.0 nm > min(5.686, 3.162) = 3.162 nm!
        prob = SimpleNamespace(
            runtime=SimpleNamespace(
                backend_target="fdm",
                device_target="cpu",
                execution_precision="double",
                execution_mode="strict",
            ),
            study=TimeEvolution(dynamics=LLG(integrator="rk4")),
        )
        stages = [SimpleNamespace(stage_id="stage_1", problem=prob, default_until_seconds=1e-12)]

        def run_with_cell(
            cell_m: list[float],
            ku1: float = 1.3e6,
            enable_exchange: bool = True,
            extra_spec: dict | None = None,
        ) -> dict:
            class CoarseSim:
                def __init__(self, _: object) -> None:
                    pass

                def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                    out = Path(output_dir).resolve()
                    meta, receipt = native_records(out, run_id="run-lex-1", gpu=None)
                    meta["execution_provenance"]["resolved_integrator"] = "rk4"
                    meta["execution_plan"] = {
                        "backend_plan": {
                            "kind": "fdm",
                            "grid": {"cells": [16, 16, 1]},
                            "cell_size": cell_m,
                            "enable_exchange": enable_exchange,
                            "material": {
                                "saturation_magnetisation": 800.0e3,
                                "exchange_stiffness": 13.0e-12,
                                "uniaxial_anisotropy_ku1": ku1,
                            },
                        }
                    }
                    write_records(out, meta, receipt)
                    return SimpleNamespace(
                        status="completed",
                        output_dir=str(out),
                        steps=[{"time": until or 1e-12, "mx": 1.0, "my": 0.0, "mz": 0.0}],
                    )

            sub_dir = self.root / f"lex_{cell_m[0]}_{ku1}_{enable_exchange}"
            with patch.dict(os.environ, {}, clear=True):
                exec_path = execute_captured_study(
                    fm_module=SimpleNamespace(Simulation=CoarseSim),
                    captured_stages=stages,
                    workspace_problem=None,
                    script_globals={},
                    out_dir=sub_dir,
                    spec={
                        "discretization": "fdm",
                        "device": "cpu",
                        "precision": "double",
                        **(extra_spec or {}),
                    },
                )
            return json.loads(exec_path.read_text(encoding="utf-8"))

        # 1. h_max_body = 4.0 nm > delta_w (3.162 nm) -> warning UNDER_RESOLVED_EXCHANGE_LENGTH
        warn_wall = run_with_cell([4.0e-9, 4.0e-9, 2.0e-9], ku1=1.3e6)
        self.assertTrue(warn_wall["provenance_verified"])
        self.assertEqual(warn_wall["fidelity_status"], "warning")
        under_checks = [
            c for c in warn_wall["fidelity_checks"] if c["check_id"] == "UNDER_RESOLVED_EXCHANGE_LENGTH"
        ]
        self.assertEqual(len(under_checks), 1)
        self.assertFalse(under_checks[0]["passed"])
        self.assertEqual(under_checks[0]["severity"], "warning")

        # 2. Isotropic (Ku1 = 0): l_ex ≈ 5.686 nm; h_max_body = 8.0 nm > l_ex -> warning
        warn_lex = run_with_cell([8.0e-9, 8.0e-9, 2.0e-9], ku1=0.0)
        self.assertEqual(warn_lex["fidelity_status"], "warning")
        self.assertIn(
            "UNDER_RESOLVED_EXCHANGE_LENGTH",
            [c["check_id"] for c in warn_lex["fidelity_checks"]],
        )

        # 3. Resolved mesh: h_max_body = 2.5 nm <= min(5.686, 3.162) -> no warning
        clean_manifest = run_with_cell([2.5e-9, 2.5e-9, 2.0e-9], ku1=1.3e6)
        self.assertNotEqual(clean_manifest["fidelity_status"], "warning")
        self.assertNotEqual(clean_manifest["fidelity_status"], "diverged")
        self.assertNotIn(
            "UNDER_RESOLVED_EXCHANGE_LENGTH",
            [c["check_id"] for c in clean_manifest["fidelity_checks"]],
        )

        # 4. Exchange disabled (enable_exchange=False): coarse cell must not trigger exchange-length warning,
        # even if study-level characteristic_lengths_nm metadata/spec overrides are present.
        no_ex_manifest = run_with_cell(
            [50.0e-9, 50.0e-9, 50.0e-9],
            ku1=0.0,
            enable_exchange=False,
            extra_spec={"characteristic_lengths_nm": {"l_ex_nm": 5.0}},
        )
        self.assertNotIn(
            "UNDER_RESOLVED_EXCHANGE_LENGTH",
            [c["check_id"] for c in no_ex_manifest["fidelity_checks"]],
        )

    def test_disable_demag_regional_exchange_omits_l_ex_and_preserves_verified_status(self) -> None:
        # Simulates regional-exchange-spatial-convergence (nx=8, L=64 nm -> h=8 nm, W=4 nm,
        # Ms1=8e5 A/m, Aex1=1.3e-11 J/m, Ku1=0) with study.exchange() + study.disable_demag().
        exchange_cls = type("Exchange", (), {"to_ir": lambda self: {"kind": "exchange"}})
        demag_cls = type("Demag", (), {"to_ir": lambda self: {"kind": "demag", "realization": "auto"}})

        rod_mat = SimpleNamespace(name="rod_mat", Ms=8.0e5, A=1.3e-11, alpha=0.5, Ku1=None)
        rod_mag = SimpleNamespace(name="rod", material=rod_mat)

        def make_problem_and_ir(*, enable_exchange: bool = True, enable_demag: bool = False):
            energy_terms_objs = []
            if enable_exchange:
                energy_terms_objs.append(exchange_cls())
            if enable_demag:
                energy_terms_objs.append(demag_cls())
            energy_tuple = tuple(energy_terms_objs)
            ir_dict = {
                "ir_version": "1.0.0",
                "materials": [
                    {
                        "name": "rod_mat",
                        "saturation_magnetisation": 8.0e5,
                        "exchange_stiffness": 1.3e-11,
                        "damping": 0.5,
                        "uniaxial_anisotropy": None,
                    }
                ],
                "magnets": [{"name": "rod", "material": "rod_mat"}],
                "energy_terms": [t.to_ir() for t in energy_tuple],
                "backend_policy": {
                    "requested_backend": "fdm",
                    "execution_precision": "double",
                    "discretization_hints": {
                        "fdm": {"default_cell": [8.0e-9, 4.0e-9, 4.0e-9]},
                        "fem": None,
                    },
                },
            }

            class AuthoredProblem:
                def __init__(self) -> None:
                    self.name = "regional_exchange_spatial_convergence"
                    self.magnets = (rod_mag,)
                    self.energy = energy_tuple
                    self.runtime = SimpleNamespace(
                        backend_target="fdm",
                        device_target="cpu",
                        execution_precision="double",
                        execution_mode="strict",
                    )
                    self.discretization = SimpleNamespace(
                        fdm=SimpleNamespace(default_cell=(8.0e-9, 4.0e-9, 4.0e-9)),
                        fem=None,
                    )
                    self.study = Relaxation(algorithm="llg_overdamped")

                def to_ir(self, **_kwargs: object) -> dict:
                    return ir_dict

            return AuthoredProblem(), ir_dict

        prob_no_demag, ir_no_demag = make_problem_and_ir(enable_exchange=True, enable_demag=False)
        prob_with_demag, ir_with_demag = make_problem_and_ir(enable_exchange=True, enable_demag=True)
        prob_no_ex_no_demag, ir_no_ex_no_demag = make_problem_and_ir(
            enable_exchange=False, enable_demag=False
        )

        # 1. Direct _is_demag_enabled / _is_exchange_enabled / _extract_characteristic_lengths_nm checks
        # across Problem, ProblemIR, explicit boolean/interactions mocks, and minimal synthetic mocks.
        self.assertFalse(_is_demag_enabled(prob_no_demag))
        self.assertFalse(_is_demag_enabled(ir_no_demag))
        self.assertTrue(_is_exchange_enabled(None, prob_no_demag))
        self.assertTrue(_is_exchange_enabled(None, ir_no_demag))
        self.assertEqual(_extract_characteristic_lengths_nm(None, None, problem=prob_no_demag), (None, None))
        self.assertEqual(_extract_characteristic_lengths_nm(None, None, problem=ir_no_demag), (None, None))

        # Explicit disable flags / interactions variants also return False, while minimal mock stays True.
        self.assertFalse(_is_demag_enabled(SimpleNamespace(demag_enabled=False)))
        self.assertFalse(_is_demag_enabled(SimpleNamespace(disable_demag=True)))
        self.assertFalse(_is_demag_enabled({"interactions": {"demag": {"enabled": False}}}))
        self.assertTrue(_is_demag_enabled(SimpleNamespace(magnets=[rod_mag])))

        # When both exchange and demag are disabled on Problem (energy=()) or ProblemIR (energy_terms=[]),
        # _is_exchange_enabled is False and characteristic_lengths_nm overrides do NOT fabricate lengths.
        self.assertFalse(_is_exchange_enabled(None, prob_no_ex_no_demag))
        self.assertFalse(_is_exchange_enabled(None, ir_no_ex_no_demag))
        self.assertEqual(
            _extract_characteristic_lengths_nm(
                {"characteristic_lengths_nm": {"l_ex_nm": 5.0}},
                None,
                problem=prob_no_ex_no_demag,
                spec={"characteristic_lengths_nm": {"l_ex_nm": 5.0}},
            ),
            (None, None),
        )
        self.assertEqual(
            _extract_characteristic_lengths_nm(
                {"exchange_enabled": False, "characteristic_lengths_nm": {"l_ex_nm": 5.0}},
                None,
            ),
            (None, None),
        )

        # When exchange IS enabled and demag is disabled, an explicit spec/metadata l_ex_nm override
        # is still honored for test harnesses, while delta_w_nm remains active if Ku1 != 0.
        self.assertEqual(
            _extract_characteristic_lengths_nm(
                None,
                None,
                problem=prob_no_demag,
                spec={"characteristic_lengths_nm": {"l_ex_nm": 6.25}},
            ),
            (6.25, None),
        )
        lex_anis, dw_anis = _extract_characteristic_lengths_nm(
            None,
            {
                "enable_exchange": True,
                "enable_demag": False,
                "material": {
                    "saturation_magnetisation": 8.0e5,
                    "exchange_stiffness": 1.3e-11,
                    "uniaxial_anisotropy_ku1": 1.3e6,
                },
            },
            problem=prob_no_demag,
        )
        self.assertIsNone(lex_anis)
        self.assertIsNotNone(dw_anis)
        assert dw_anis is not None
        self.assertAlmostEqual(dw_anis, math.sqrt(1.3e-11 / 1.3e6) * 1.0e9, places=6)

        # When demag IS enabled, l_ex ≈ 5.6858 nm is extracted from both Problem and ProblemIR.
        expected_lex_nm = math.sqrt((2.0 * 1.3e-11) / (4.0e-7 * math.pi * (8.0e5 ** 2))) * 1.0e9
        self.assertTrue(_is_demag_enabled(prob_with_demag))
        self.assertTrue(_is_demag_enabled(ir_with_demag))
        lex_prob, dw_prob = _extract_characteristic_lengths_nm(None, None, problem=prob_with_demag)
        lex_ir, dw_ir = _extract_characteristic_lengths_nm(None, None, problem=ir_with_demag)
        self.assertIsNone(dw_prob)
        self.assertIsNone(dw_ir)
        assert lex_prob is not None and lex_ir is not None
        self.assertAlmostEqual(lex_prob, expected_lex_nm, places=6)
        self.assertAlmostEqual(lex_ir, expected_lex_nm, places=6)

        # 2. End-to-end execute_captured_study simulation for regional-exchange-spatial-convergence:
        def run_regional_study(
            *,
            stage_problem: object,
            dx_m: float,
            plan_enable_demag: bool | None,
            tag: str,
        ) -> tuple[dict, dict]:
            captured_prov: list[dict] = []

            def regional_hook(results: list[dict]) -> dict:
                captured_prov.append(dict(results[0]["provenance"]))
                return {
                    "observables": {"nx": int(round(64.0e-9 / dx_m)), "h_nm": dx_m * 1.0e9},
                    "fidelity_checks": [
                        {
                            "check_id": "energy_monotonic_decay",
                            "label": "Pure-damping exchange energy monotonically non-increasing",
                            "expected": True,
                            "observed": True,
                            "passed": True,
                            "severity": "error",
                        },
                        {
                            "check_id": "magnetization_norm",
                            "label": "Unit magnetization norm constraint",
                            "expected": 1.0e-10,
                            "observed": 0.0,
                            "passed": True,
                            "severity": "error",
                        },
                    ],
                }

            class RegionalSim:
                def __init__(self, _: object) -> None:
                    pass

                def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                    out = Path(output_dir).resolve()
                    meta, receipt = native_records(out, run_id=f"run-reg-{tag}", gpu=None)
                    meta["execution_provenance"]["resolved_integrator"] = "rk4"
                    bplan: dict[str, object] = {
                        "kind": "fdm",
                        "grid": {"cells": [int(round(64.0e-9 / dx_m)), 1, 1]},
                        "cell_size": [dx_m, 4.0e-9, 4.0e-9],
                        "integrator": "rk4",
                        "relaxation": {"algorithm": "llg_overdamped"},
                        "enable_exchange": True,
                        "material": {
                            "damping": 0.5,
                            "saturation_magnetisation": 8.0e5,
                            "exchange_stiffness": 1.3e-11,
                            "uniaxial_anisotropy_ku1": 0.0,
                        },
                    }
                    if plan_enable_demag is not None:
                        bplan["enable_demag"] = plan_enable_demag
                    meta["execution_plan"] = {"backend_plan": bplan}
                    write_records(out, meta, receipt)
                    return SimpleNamespace(
                        status="completed",
                        output_dir=str(out),
                        steps=[{"time": until or 1.0e-12, "mx": 1.0, "my": 0.0, "mz": 0.0}],
                    )

            stages = [
                SimpleNamespace(
                    stage_id="exchange_decay",
                    problem=stage_problem,
                    default_until_seconds=1.0e-12,
                )
            ]
            out_dir = self.root / f"regional_{tag}"
            with patch.dict(os.environ, {}, clear=True):
                exec_path = execute_captured_study(
                    fm_module=SimpleNamespace(Simulation=RegionalSim),
                    captured_stages=stages,
                    workspace_problem=None,
                    script_globals={"compute_observables": regional_hook},
                    out_dir=out_dir,
                    spec={
                        "discretization": "fdm",
                        "device": "cpu",
                        "precision": "double",
                        "sweep_param_name": "nx",
                        "sweep_param_numeric": int(round(64.0e-9 / dx_m)),
                    },
                )
            return json.loads(exec_path.read_text(encoding="utf-8")), captured_prov[0]

        # (a) study.disable_demag() at nx=8 (h = 8.0 nm > 5.6858 nm): l_ex_nm is None,
        # zero UNDER_RESOLVED_EXCHANGE_LENGTH check failure, fidelity_status == "verified".
        for tag, stage_prob, plan_demag in (
            ("problem_nodemag_plan_false", prob_no_demag, False),
            ("problem_nodemag_plan_omitted", prob_no_demag, None),
            ("ir_nodemag_plan_omitted", ir_no_demag, None),
        ):
            with self.subTest(case=tag):
                manifest, prov = run_regional_study(
                    stage_problem=stage_prob,
                    dx_m=8.0e-9,
                    plan_enable_demag=plan_demag,
                    tag=tag,
                )
                self.assertIsNone(prov["l_ex_nm"])
                self.assertEqual(
                    [c for c in manifest["fidelity_checks"] if c["check_id"] == "UNDER_RESOLVED_EXCHANGE_LENGTH"],
                    [],
                )
                self.assertEqual(manifest["fidelity_status"], "verified")

        # (b) Demag ENABLED control case (h = 12.0 nm > l_ex ≈ 5.6858 nm):
        # UNDER_RESOLVED_EXCHANGE_LENGTH MUST still fire and set fidelity_status == "warning".
        warn_manifest, warn_prov = run_regional_study(
            stage_problem=prob_with_demag,
            dx_m=12.0e-9,
            plan_enable_demag=True,
            tag="demag_enabled_h12nm",
        )
        self.assertIsNotNone(warn_prov["l_ex_nm"])
        assert warn_prov["l_ex_nm"] is not None
        self.assertAlmostEqual(warn_prov["l_ex_nm"], expected_lex_nm, places=6)
        under_checks = [
            c for c in warn_manifest["fidelity_checks"] if c["check_id"] == "UNDER_RESOLVED_EXCHANGE_LENGTH"
        ]
        self.assertEqual(len(under_checks), 1)
        self.assertFalse(under_checks[0]["passed"])
        self.assertEqual(under_checks[0]["severity"], "warning")
        self.assertEqual(warn_manifest["fidelity_status"], "warning")


def _rust_ryu_v2_topology_fingerprint(mesh: dict) -> str:
    import re as _re

    payload = {
        "nodes": [[float(c) for c in n] for n in mesh["nodes"]],
        "cells": {
            "types": list(mesh["cells"]["types"]),
            "offsets": [int(x) for x in mesh["cells"]["offsets"]],
            "nodes": [int(x) for x in mesh["cells"]["nodes"]],
            "global_ordinals": [int(x) for x in mesh["cells"].get("global_ordinals", [])],
            "mesh_parts": list(mesh["cells"].get("mesh_parts", [])),
        },
        "element_markers": [int(x) for x in mesh["element_markers"]],
        "facets": {
            "types": list(mesh.get("facets", {}).get("types", [])),
            "roles": list(mesh.get("facets", {}).get("roles", [])),
            "offsets": [int(x) for x in mesh.get("facets", {}).get("offsets", [0])],
            "nodes": [int(x) for x in mesh.get("facets", {}).get("nodes", [])],
            "global_ordinals": [int(x) for x in mesh.get("facets", {}).get("global_ordinals", [])],
        },
        "boundary_markers": [int(x) for x in mesh.get("boundary_markers", [])],
        "periodic_boundary_pairs": list(mesh.get("periodic_boundary_pairs", [])),
        "periodic_node_pairs": list(mesh.get("periodic_node_pairs", [])),
    }
    raw = json.dumps(payload, separators=(",", ":"), ensure_ascii=False, allow_nan=False)
    ryu_json = _re.sub(
        r"([0-9])e\+0*([0-9]+)",
        r"\1e\2",
        _re.sub(r"([0-9])e-0*([0-9]+)", r"\1e-\2", raw),
    )
    digest = hashlib.sha256(
        b"fullmag:fem-mesh-topology-fingerprint:v2" + ryu_json.encode("utf-8")
    ).hexdigest()
    return f"sha256:{digest}"


class TestScratchDirIsolationAndFemMeshIrExport(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_routes_stage_out_dir_to_testlab_scratch_dir_and_fallback_temp_outside_out_dir(self) -> None:
        observed_dirs: list[Path] = []
        runtime = SimpleNamespace(
            backend_target="fdm",
            device_target="cpu",
            execution_precision="double",
            execution_mode="strict",
        )
        prob = SimpleNamespace(runtime=runtime)

        class ScratchSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                observed_dirs.append(out)
                (out / "results.zarr").mkdir(parents=True, exist_ok=True)
                (out / "results.zarr" / "0.0.0").write_bytes(b"\x00" * 24)
                write_records(out, *native_records(out, run_id=f"run-{len(observed_dirs)}", gpu=None))
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[{"time": until or 1e-12, "mx": 1.0, "my": 0.0, "mz": 0.0}],
                )

        stages = [
            SimpleNamespace(stage_id="relax", problem=prob, default_until_seconds=1e-12),
            SimpleNamespace(stage_id="evolve", problem=prob, default_until_seconds=2e-12),
        ]
        out_dir = self.root / "clean_out"
        scratch_dir = self.root / "scratch_stages"
        with patch.dict(os.environ, {"TESTLAB_SCRATCH_DIR": str(scratch_dir)}, clear=True):
            execute_captured_study(
                fm_module=SimpleNamespace(Simulation=ScratchSim),
                captured_stages=stages,
                workspace_problem=None,
                script_globals={},
                out_dir=out_dir,
                spec={"discretization": "fdm", "device": "cpu", "precision": "double"},
            )

        self.assertEqual(
            observed_dirs,
            [(scratch_dir / "stage_0000").resolve(), (scratch_dir / "stage_0001").resolve()],
        )
        from fullmagvalid_field3d import _resolve_stage_dir

        self.assertEqual(_resolve_stage_dir(scratch_dir, "relax"), observed_dirs[0])
        self.assertEqual(_resolve_stage_dir(scratch_dir, "evolve"), observed_dirs[1])
        self.assertEqual(_resolve_stage_dir(scratch_dir), observed_dirs[1])
        with self.assertRaises(FileNotFoundError):
            _resolve_stage_dir(scratch_dir, "missing")
        out_entries = sorted(p.name for p in out_dir.iterdir())
        self.assertEqual(
            out_entries,
            ["final_m_summary.json", "fullmag_execution.json", "observables.json", "series.json"],
        )

        # Fallback when TESTLAB_SCRATCH_DIR is unset: stage_0000 must still be outside out_dir
        observed_dirs.clear()
        hook_stage_dirs: list[Path] = []

        def hook(results: list[dict]) -> dict:
            for r in results:
                p = Path(r["output_dir"]).resolve()
                hook_stage_dirs.append(p)
                self.assertTrue(p.is_dir())
            return {}

        out_dir_unset = self.root / "clean_out_unset"
        with patch.dict(os.environ, {}, clear=True):
            execute_captured_study(
                fm_module=SimpleNamespace(Simulation=ScratchSim),
                captured_stages=[stages[0]],
                workspace_problem=None,
                script_globals={"compute_observables": hook},
                out_dir=out_dir_unset,
                spec={"discretization": "fdm", "device": "cpu", "precision": "double"},
            )

        self.assertEqual(len(hook_stage_dirs), 1)
        self.assertEqual(hook_stage_dirs[0].name, "stage_0000")
        self.assertFalse(hook_stage_dirs[0].is_relative_to(out_dir_unset.resolve()))
        self.assertEqual(
            sorted(p.name for p in out_dir_unset.iterdir()),
            ["final_m_summary.json", "fullmag_execution.json", "observables.json", "series.json"],
        )

    def test_extracts_and_cross_verifies_fem_mesh_ir_json_via_pyo3_and_enriches_regional_ms_for_task6(self) -> None:
        import re as _re

        # 2 magnetic Tet4 of volume ratio 1:2 (markers 1 and 2, Ms = 500e3 and 1500e3) + 1 Airbox Pyramid5 (marker 0)
        fem_mesh = {
            "mesh_name": "mixed_fem_two_region",
            "nodes": [
                [0.0, 0.0, 0.0],
                [1.0e-9, 0.0, 0.0],
                [0.0, 1.0e-9, 0.0],
                [0.0, 0.0, 1.0e-9],
                [0.0, 0.0, 0.0],
                [2.0e-9, 0.0, 0.0],
                [0.0, 1.0e-9, 0.0],
                [0.0, 0.0, 1.0e-9],
                [0.0, 0.0, 2.0e-9],
                [1.0e-9, 0.0, 2.0e-9],
                [1.0e-9, 1.0e-9, 2.0e-9],
                [0.0, 1.0e-9, 2.0e-9],
                [0.5e-9, 0.5e-9, 3.0e-9],
            ],
            "cells": {
                "types": ["tet4", "tet4", "pyramid5"],
                "offsets": [0, 4, 8, 13],
                "nodes": [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
                "global_ordinals": [0, 1, 2],
                "mesh_parts": ["magnetic", "magnetic", "transition_air"],
            },
            "element_markers": [1, 2, 0],
            "facets": {
                "types": [],
                "roles": [],
                "offsets": [0],
                "nodes": [],
                "global_ordinals": [],
            },
            "boundary_markers": [],
        }
        expected_fp = _rust_ryu_v2_topology_fingerprint(fem_mesh)
        # Simulate Rust serde_json / ryu output (1e-9 instead of 1e-09, no topology_fingerprint field on MeshIR)
        rust_mesh_json = _re.sub(
            r"([0-9])e-0*([0-9]+)",
            r"\1e-\2",
            json.dumps(fem_mesh, separators=(",", ":")),
        )

        extracted_calls: list[dict] = []

        def fake_extract_fem_mesh_ir_json(ir_json: str) -> str:
            extracted_calls.append(json.loads(ir_json))
            return rust_mesh_json

        runtime = SimpleNamespace(
            backend_target="fem",
            device_target="cpu",
            execution_precision="double",
            execution_mode="strict",
        )

        class FemDslProblem:
            def __init__(self) -> None:
                self.runtime = runtime
                self.magnets = (
                    SimpleNamespace(name="reg1", material=SimpleNamespace(Ms=500e3)),
                    SimpleNamespace(name="reg2", material=SimpleNamespace(Ms=1500e3)),
                )

            def to_ir(self, **_kwargs: object) -> dict:
                return {
                    "materials": [
                        {"name": "mat1", "saturation_magnetisation": 500e3},
                        {"name": "mat2", "saturation_magnetisation": 1500e3},
                    ],
                    "regions": [
                        {"name": "reg1", "material": "mat1"},
                        {"name": "reg2", "material": "mat2"},
                    ],
                }

        nodal_m = [[1.0, 0.0, 0.0]] * 4 + [[-1.0, 0.0, 0.0]] * 4 + [[0.0, 0.0, 0.0]] * 5

        class FemZarrSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                out.mkdir(parents=True, exist_ok=True)
                storage = {"run_id": "run-fem-pyo3-1", "output_dir": str(out), "data_format": "zarr"}
                meta = {
                    "status": "completed",
                    "mesh": {
                        "mesh_name": "mixed_fem_two_region",
                        "topology_fingerprint": expected_fp,
                        "node_count": 13,
                        "element_count": 3,
                    },
                    "artifact_layout": {
                        "backend": "fem",
                        "topology_fingerprint": expected_fp,
                        "n_nodes": 13,
                        "n_elements": 3,
                    },
                    "execution_provenance": {
                        "execution_engine": "fem_cpu_native",
                        "precision": "double",
                        "resolved_integrator": "rk4",
                        "execution_resolution": {
                            "resolved_execution": {
                                "backend": "fem",
                                "device": "cpu",
                                "precision": "double",
                                "mode": "strict",
                            },
                            "fallback_occurred": False,
                            "fallback_reason": None,
                        },
                    },
                    "problem_meta": {"runtime_metadata": {"resolved_output_storage": storage}},
                }
                receipt = {
                    "schema": "fullmag.output_storage.resolved.v1",
                    "state": "succeeded",
                    "resolved": storage,
                }
                write_records(out, meta, receipt)
                m_zarr = out / "fields" / "m.zarr"
                m_zarr.mkdir(parents=True, exist_ok=True)
                (m_zarr / ".zattrs").write_text(
                    json.dumps(
                        {
                            "observable": "m",
                            "unit": "1",
                            "axes": ["sample", "component", "cell"],
                            "component_order": ["x", "y", "z"],
                            "storage_layout": "soa_component_major",
                            "sample_index_file": "samples.csv",
                        }
                    ),
                    encoding="utf-8",
                )
                (m_zarr / ".zarray").write_text(
                    json.dumps(
                        {
                            "zarr_format": 2,
                            "shape": [1, 3, 13],
                            "chunks": [1, 3, 13],
                            "dtype": "<f8",
                            "compressor": None,
                            "filters": None,
                            "order": "C",
                            "dimension_separator": ".",
                        }
                    ),
                    encoding="utf-8",
                )
                xs = [v[0] for v in nodal_m]
                ys = [v[1] for v in nodal_m]
                zs = [v[2] for v in nodal_m]
                (m_zarr / "0.0.0").write_bytes(struct.pack("<39d", *(xs + ys + zs)))
                (m_zarr / "samples.csv").write_text(
                    f"sample,step,time,chunk_key,dtype,scalar_bytes,cell_count\n0,3,{until},0.0.0,<f8,8,13\n",
                    encoding="utf-8",
                )
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[{"step": 3, "time": until, "e_total": -2.0e-19}],
                    final_magnetization=None,
                )

        fake_core = SimpleNamespace(extract_fem_mesh_ir_json=fake_extract_fem_mesh_ir_json)
        scratch_dir = self.root / "fem_scratch"
        out_dir = self.root / "fem_out"
        with patch.dict(
            sys.modules,
            {"fullmag._fullmag_core": fake_core},
        ), patch.dict(os.environ, {"TESTLAB_SCRATCH_DIR": str(scratch_dir)}, clear=True):
            execute_captured_study(
                fm_module=SimpleNamespace(Simulation=FemZarrSim, _fullmag_core=fake_core),
                captured_stages=[
                    SimpleNamespace(stage_id="s1", problem=FemDslProblem(), default_until_seconds=1.0e-12)
                ],
                workspace_problem=None,
                script_globals={},
                out_dir=out_dir,
                spec={"discretization": "fem", "device": "cpu", "precision": "double"},
            )

        self.assertEqual(len(extracted_calls), 1)
        exported_path = scratch_dir / "stage_0000" / "fem_mesh_ir.json"
        self.assertTrue(exported_path.is_file(), f"Expected fem_mesh_ir.json at {exported_path}")
        exported_doc = json.loads(exported_path.read_text(encoding="utf-8"))
        self.assertEqual(exported_doc["topology_fingerprint"], expected_fp)
        self.assertEqual(len(exported_doc["nodes"]), 13)

        obs = json.loads((out_dir / "observables.json").read_text(encoding="utf-8"))
        self.assertAlmostEqual(obs["mx_volume_weighted"], -1.0 / 3.0, places=12)
        self.assertAlmostEqual(obs["mx_moment_weighted"], -5.0 / 7.0, places=12)

    def test_rejects_fem_mesh_ir_on_fingerprint_node_count_or_mixed_cell_count_mismatch_before_writing(self) -> None:
        base_mesh = {
            "mesh_name": "single_tet",
            "nodes": [
                [0.0, 0.0, 0.0],
                [1.0e-9, 0.0, 0.0],
                [0.0, 1.0e-9, 0.0],
                [0.0, 0.0, 1.0e-9],
            ],
            "cells": {
                "types": ["tet4"],
                "offsets": [0, 4],
                "nodes": [0, 1, 2, 3],
                "global_ordinals": [0],
                "mesh_parts": ["magnetic"],
            },
            "element_markers": [1],
            "facets": {"types": [], "roles": [], "offsets": [0], "nodes": [], "global_ordinals": []},
            "boundary_markers": [],
        }
        good_fp = _rust_ryu_v2_topology_fingerprint(base_mesh)
        runtime = SimpleNamespace(
            backend_target="fem",
            device_target="cpu",
            execution_precision="double",
            execution_mode="strict",
        )

        class SimpleFemProblem:
            def __init__(self) -> None:
                self.runtime = runtime

            def to_ir(self, **_kwargs: object) -> dict:
                return {"materials": [{"name": "m1", "saturation_magnetisation": 800e3}]}

        for case_name, meta_override in (
            ("fingerprint_mismatch", {"topology_fingerprint": "sha256:" + "f" * 64, "node_count": 4, "element_count": 1}),
            ("node_count_mismatch", {"topology_fingerprint": good_fp, "node_count": 5, "element_count": 1}),
            ("cell_count_mismatch", {"topology_fingerprint": good_fp, "node_count": 4, "element_count": 2}),
        ):
            with self.subTest(case=case_name):
                scratch_dir = self.root / f"scratch_{case_name}"
                out_dir = self.root / f"out_{case_name}"

                class MismatchSim:
                    def __init__(self, _: object) -> None:
                        pass

                    def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                        out = Path(output_dir).resolve()
                        out.mkdir(parents=True, exist_ok=True)
                        storage = {"run_id": f"run-{case_name}", "output_dir": str(out), "data_format": "zarr"}
                        meta = {
                            "status": "completed",
                            "mesh": dict(meta_override),
                            "artifact_layout": {
                                "backend": "fem",
                                "topology_fingerprint": meta_override["topology_fingerprint"],
                                "n_nodes": meta_override["node_count"],
                                "n_elements": meta_override["element_count"],
                            },
                            "execution_provenance": {
                                "execution_engine": "fem_cpu_native",
                                "precision": "double",
                                "resolved_integrator": "rk4",
                                "execution_resolution": {
                                    "resolved_execution": {
                                        "backend": "fem",
                                        "device": "cpu",
                                        "precision": "double",
                                        "mode": "strict",
                                    },
                                    "fallback_occurred": False,
                                    "fallback_reason": None,
                                },
                            },
                            "problem_meta": {"runtime_metadata": {"resolved_output_storage": storage}},
                        }
                        receipt = {
                            "schema": "fullmag.output_storage.resolved.v1",
                            "state": "succeeded",
                            "resolved": storage,
                        }
                        write_records(out, meta, receipt)
                        return SimpleNamespace(
                            status="completed",
                            output_dir=str(out),
                            steps=[{"step": 1, "time": until, "mx": 1.0, "my": 0.0, "mz": 0.0}],
                        )

                fake_core = SimpleNamespace(
                    extract_fem_mesh_ir_json=lambda _ir_json: json.dumps(base_mesh)
                )
                with patch.dict(
                    sys.modules,
                    {"fullmag._fullmag_core": fake_core},
                ), patch.dict(os.environ, {"TESTLAB_SCRATCH_DIR": str(scratch_dir)}, clear=True):
                    with self.assertRaises((RuntimeError, ValueError)):
                        execute_captured_study(
                            fm_module=SimpleNamespace(Simulation=MismatchSim, _fullmag_core=fake_core),
                            captured_stages=[
                                SimpleNamespace(
                                    stage_id="s1",
                                    problem=SimpleFemProblem(),
                                    default_until_seconds=1.0e-12,
                                )
                            ],
                            workspace_problem=None,
                            script_globals={},
                            out_dir=out_dir,
                            spec={"discretization": "fem", "device": "cpu", "precision": "double"},
                        )
                self.assertFalse((scratch_dir / "stage_0000" / "fem_mesh_ir.json").exists())

    def test_rehashes_nodes_cells_and_pbc_v3_instead_of_short_circuiting_on_stale_topology_fingerprint(self) -> None:
        from fullmagvalid_field3d import _compute_fem_mesh_topology_fingerprints as compute_f3d_fps
        from fullmagvalid_harness import _compute_fem_mesh_topology_fingerprints as compute_harness_fps

        pbc_mesh = {
            "mesh_name": "pbc_tet",
            "nodes": [
                [0.0, 0.0, 0.0],
                [1.0e-9, 0.0, 0.0],
                [0.0, 1.0e-9, 0.0],
                [0.0, 0.0, 1.0e-9],
            ],
            "cells": {
                "types": ["tet4"],
                "offsets": [0, 4],
                "nodes": [0, 1, 2, 3],
                "global_ordinals": [0],
                "mesh_parts": ["magnetic"],
            },
            "element_markers": [1],
            "facets": {
                "types": ["tri3", "tri3"],
                "roles": ["periodic_seam", "periodic_seam"],
                "offsets": [0, 3, 6],
                "nodes": [0, 2, 3, 1, 2, 3],
                "global_ordinals": [0, 1],
            },
            "boundary_markers": [10, 11],
            "periodic_boundary_pairs": [
                {
                    "pair_id": "x_pbc",
                    "source_marker": "xmin",
                    "destination_marker": "xmax",
                    "marker_a": 10,
                    "marker_b": 11,
                    "translation": [1.0e-9, 0.0, 0.0],
                    "tolerance": 1.0e-15,
                    "axis_hint": "x",
                    "orientation": "direct",
                    "pairing_policy": "exact",
                }
            ],
            "periodic_node_pairs": [{"pair_id": "x_pbc", "node_a": 0, "node_b": 1}],
        }
        expected_fps = compute_f3d_fps(pbc_mesh)
        self.assertEqual(compute_harness_fps(pbc_mesh), expected_fps)
        self.assertGreaterEqual(len(expected_fps), 2)  # v2 + v3 binary PBC hash

        # Summary-only document (no nodes/cells) still falls back to explicit topology_fingerprint
        summary_fp = "sha256:" + ("a" * 64)
        self.assertEqual(compute_harness_fps({"topology_fingerprint": summary_fp}), {summary_fp})

        # Full geometry with a stale/corrupted explicit topology_fingerprint MUST NOT short-circuit to {stale_fp}!
        tampered_doc = json.loads(json.dumps(pbc_mesh))
        tampered_doc["nodes"][1] = [2.5e-9, 0.0, 0.0]
        stale_fp = sorted(expected_fps)[0]
        tampered_doc["topology_fingerprint"] = stale_fp
        with self.assertRaises((RuntimeError, ValueError)):
            compute_harness_fps(tampered_doc)

        # Also verify file fallback fem_mesh_ir.json on disk with tampered nodes + stale header is rejected
        runtime = SimpleNamespace(
            backend_target="fem",
            device_target="cpu",
            execution_precision="double",
            execution_mode="strict",
        )
        prob = SimpleNamespace(runtime=runtime)
        scratch_dir = self.root / "scratch_stale_disk_mesh"
        out_dir = self.root / "out_stale_disk_mesh"

        class CorruptedOnDiskMeshSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                out.mkdir(parents=True, exist_ok=True)
                storage = {"run_id": "run-stale-mesh", "output_dir": str(out), "data_format": "zarr"}
                meta = {
                    "status": "completed",
                    "mesh": {"topology_fingerprint": stale_fp, "node_count": 4, "element_count": 1},
                    "artifact_layout": {
                        "backend": "fem",
                        "topology_fingerprint": stale_fp,
                        "n_nodes": 4,
                        "n_elements": 1,
                    },
                    "execution_provenance": {
                        "execution_engine": "fem_cpu_native",
                        "precision": "double",
                        "resolved_integrator": "rk4",
                        "execution_resolution": {
                            "resolved_execution": {
                                "backend": "fem",
                                "device": "cpu",
                                "precision": "double",
                                "mode": "strict",
                            },
                            "fallback_occurred": False,
                            "fallback_reason": None,
                        },
                    },
                    "problem_meta": {"runtime_metadata": {"resolved_output_storage": storage}},
                }
                receipt = {
                    "schema": "fullmag.output_storage.resolved.v1",
                    "state": "succeeded",
                    "resolved": storage,
                }
                write_records(out, meta, receipt)
                (out / "fem_mesh_ir.json").write_text(json.dumps(tampered_doc), encoding="utf-8")
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[{"step": 1, "time": until, "mx": 1.0, "my": 0.0, "mz": 0.0}],
                )

        with patch.dict(os.environ, {"TESTLAB_SCRATCH_DIR": str(scratch_dir)}, clear=True):
            with self.assertRaises((RuntimeError, ValueError)):
                execute_captured_study(
                    fm_module=SimpleNamespace(Simulation=CorruptedOnDiskMeshSim),
                    captured_stages=[SimpleNamespace(stage_id="s1", problem=prob, default_until_seconds=1.0e-12)],
                    workspace_problem=None,
                    script_globals={},
                    out_dir=out_dir,
                    spec={"discretization": "fem", "device": "cpu", "precision": "double"},
                )
        self.assertFalse((scratch_dir / "stage_0000" / "fem_mesh_ir.json").exists())

    def test_relaxation_stage_resolves_stop_time_bounds_or_positive_infinity_never_zero(self):
        from fullmagvalid_harness import _resolve_stage_until_seconds

        runtime = SimpleNamespace(
            backend_target="fdm",
            device_target="cpu",
            execution_precision="double",
            execution_mode="strict",
        )
        prob_phys = SimpleNamespace(
            runtime=runtime,
            study=Relaxation(max_physical_time_s=1.0e-12, max_pseudotime_s=4.0e-12),
        )
        prob_pseudo = SimpleNamespace(
            runtime=runtime,
            study=Relaxation(stop=SimpleNamespace(max_pseudotime_s=2.5e-12)),
        )
        prob_unbounded = SimpleNamespace(
            runtime=runtime,
            study=Relaxation(stop=SimpleNamespace(max_steps=100)),
        )

        self.assertEqual(_resolve_stage_until_seconds(prob_phys, None), 1.0e-12)
        self.assertEqual(_resolve_stage_until_seconds(prob_pseudo, None), 2.5e-12)
        unbounded_until = _resolve_stage_until_seconds(prob_unbounded, None)
        self.assertTrue(math.isinf(unbounded_until) and unbounded_until > 0.0)

        observed_untils = []

        class RecordingRelaxSim:
            def __init__(self, _):
                pass

            def run(self, *, until, output_dir):
                observed_untils.append(until)
                out = Path(output_dir).resolve()
                write_records(out, *native_records(out, gpu=None))
                t_step = until if math.isfinite(until) else 1.0e-12
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[{"step": 1, "time": t_step, "e_total": -1.0e-18}],
                )

        stages = [
            SimpleNamespace(stage_id="relax_phys", problem=prob_phys, default_until_seconds=None),
            SimpleNamespace(stage_id="relax_unbounded", problem=prob_unbounded, default_until_seconds=None),
        ]
        with patch.dict(os.environ, {}, clear=True):
            execute_captured_study(
                fm_module=SimpleNamespace(Simulation=RecordingRelaxSim),
                captured_stages=stages,
                workspace_problem=None,
                script_globals={},
                out_dir=self.root / "relax_until_check",
                spec={"discretization": "fdm", "device": "cpu", "precision": "double"},
            )
        self.assertEqual(len(observed_untils), 2)
        self.assertEqual(observed_untils[0], 1.0e-12)
        self.assertTrue(math.isinf(observed_untils[1]) and observed_untils[1] > 0.0)


if __name__ == "__main__":
    unittest.main()
