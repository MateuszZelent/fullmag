"""Authoring and project round trips for ordered P2 mesh operations."""
from __future__ import annotations

import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import fullmag as fm
from fullmag.runtime.scene_document import build_scene_document_from_builder
from fullmag.runtime.scene_document_ir import scene_document_to_problem_ir
from fullmag.runtime.script_builder import (
    authoring_doc_from_scene_document,
    export_builder_draft,
    materialize_loaded_problem,
    render_domain_fragment,
    render_loaded_problem_as_script,
    render_scene_document_as_script,
)


SHELL = dict(
    cap_start=1.9325678901234567e-6,
    cap_maximum_element_size=28e-9,
    transition_distance=250e-9,
    grading_half_size=(2.155e-6, 2.155e-6, 1.6156601717798212e-6),
    interface_tolerance=0.0,
)
ENDS = dict(splits=6500, outside_xy=1.95e-6, priority_ramp=(0.0, 2.155e-6))
TIP = dict(splits=1000, bounds=((-155e-9, -2.155e-6, -550e-9), (155e-9, -1.95e-6, 200e-9)))


class CurvedOperationValidation(unittest.TestCase):
    def test_normalization_accepts_equivalent_python_and_project_parameters(self):
        from fullmag.meshing._curved_operations import normalize_operation

        for kind, params in (("woodpile_shell", SHELL), ("refine_region", ENDS), ("refine_region", TIP)):
            with self.subTest(kind=kind, params=params):
                canonical = json.loads(json.dumps(params))
                self.assertEqual(normalize_operation(kind, params), canonical)
                self.assertEqual(normalize_operation(kind, canonical), canonical)
        self.assertEqual(
            normalize_operation("refine_region", {**ENDS, "bounds": None, "priority_ramp": None}),
            {"splits": 6500, "outside_xy": 1.95e-6},
        )

    def test_malformed_project_data_cannot_change_selection_or_budget(self):
        from fullmag.meshing._curved_operations import normalize_operation

        for params in (
            {}, {**SHELL, "other": 1}, {**SHELL, "cap_start": 0.0},
            {**SHELL, "cap_maximum_element_size": float("inf")},
            {**SHELL, "transition_distance": -1e-9}, {**SHELL, "interface_tolerance": -1e-9},
            {**SHELL, "grading_half_size": (1, 2)}, {**SHELL, "grading_half_size": (1, 0, 3)},
            {**SHELL, "grading_half_size": (1, float("nan"), 3)},
        ):
            with self.subTest(params=params), self.assertRaises(ValueError):
                normalize_operation("woodpile_shell", params)
        for params in (
            {"splits": 1}, {"outside_xy": 1}, {**ENDS, **TIP}, {**TIP, "delta": 1},
            *({**ENDS, "splits": splits} for splits in (0, -1, 2.0, True, "2")),
            *({**ENDS, "outside_xy": width} for width in (0, -1, True, float("nan"))),
            *({**ENDS, "priority_ramp": ramp} for ramp in ((0,), (-1, 1), (2, 1), (1, 1), (0, float("inf")))),
            {**TIP, "bounds": [1, 2]}, {**TIP, "bounds": [(1, 2, 3), (0, 3, 4)]},
            {**TIP, "bounds": [(1, 2, 3), (2, 3, float("nan"))]},
        ):
            with self.subTest(params=params), self.assertRaises(ValueError):
                normalize_operation("refine_region", params)
        with self.assertRaises(ValueError):
            normalize_operation("refine", {"steps": 2})


class CurvedMeshAuthoring(unittest.TestCase):
    def setUp(self):
        fm.reset()
        self.addCleanup(fm.reset)

    def test_only_magnetic_fem_objects_accept_curved_operations(self):
        study = fm.study("validation")
        study.engine("fem")
        study.geometry_object(fm.Box(1, 1, 1), name="wire", object_id="lead", type="conductor")
        auxiliary = study.objects.mesh.by_id("lead")
        with self.assertRaisesRegex(ValueError, "magnetic"):
            auxiliary.woodpile_shell(**SHELL)
        with self.assertRaisesRegex(ValueError, "magnetic"):
            auxiliary.refine_region(**ENDS)
        body = study.geometry(fm.Box(1, 1, 1), name="film")
        with self.assertRaisesRegex(ValueError, "splits"):
            body.mesh.refine_region(splits=True, outside_xy=1e-6)
        body.mesh(cell_size=(1e-9,)*3)
        with self.assertRaisesRegex(ValueError, "FEM"):
            body.mesh.refine_region(**ENDS)
        fm.reset()
        study = fm.study("fdm")
        study.engine("fdm")
        body = study.geometry(fm.Box(1, 1, 1), name="film")
        with self.assertRaisesRegex(ValueError, "FEM"):
            body.mesh.woodpile_shell(**SHELL)

    def test_artifact_fingerprint_tracks_operation_owner_and_budget(self):
        from fullmag.meshing.persistence import mesh_authoring_fingerprint
        from fullmag.world import _current_mesh_authoring_document

        def fingerprint(owner, splits):
            fm.reset()
            study = fm.study("archive")
            study.engine("fem")
            study.fem_geometry_order("quadratic")
            study.universe(mode="manual", size=(40e-6,) * 3)
            study.universe.mesh(maximum_element_size=2e-6, maximum_element_growth_rate=1.95)
            body = study.geometry(fm.Box(1e-6, 1e-6, 1e-6), name="sample", geometry_name="Ni", object_id=owner)
            body.mesh(maximum_element_size=140e-9, minimum_element_size=15e-9)
            body.mesh.woodpile_shell(**SHELL).refine_region(splits=splits, outside_xy=150e-9)
            return mesh_authoring_fingerprint(_current_mesh_authoring_document())

        original = fingerprint("first", 1)
        self.assertNotEqual(original, fingerprint("first", 2))
        self.assertNotEqual(original, fingerprint("second", 1))

    def test_mesh_fragment_recovers_a_missing_project_build_flag_but_respects_false(self):
        payload = {"per_object": {"body": {"mode": "custom", "operations": [
            {"kind": "woodpile_shell", "params": SHELL},
            {"kind": "refine_region", "params": TIP},
        ]}}}
        text = render_domain_fragment("mesh_workflow", payload)
        self.assertIn("body.mesh.woodpile_shell(", text)
        self.assertIn("body.mesh.refine_region(", text)
        self.assertIn("study.build_mesh()", text)
        payload["global_mesh"] = {"build_requested": False}
        self.assertNotIn("study.build_mesh()", render_domain_fragment("mesh_workflow", payload))

    def test_project_source_and_shared_size_policy_stay_distinct(self):
        source = {"kind": "generated"}
        policy = {"maximum_element_size": "2e-6"}
        study = {"shared_domain_mesh_source": source, "shared_domain_mesh": policy}
        doc = authoring_doc_from_scene_document({"study": study})
        self.assertEqual(doc.mesh["global_mesh"], policy)
        self.assertEqual(doc.mesh["shared_domain_mesh"], source)
        study["mesh_defaults"] = {"periodic_pair_ids": ["x_faces"]}
        self.assertEqual(
            authoring_doc_from_scene_document({"study": study}).mesh["global_mesh"]["periodic_pair_ids"],
            ["x_faces"],
        )
        legacy = authoring_doc_from_scene_document({"study": {"shared_domain_mesh": source}})
        self.assertEqual(legacy.mesh["shared_domain_mesh"], source)

    @staticmethod
    def _base_script():
        return f"""import fullmag as fm
study = fm.study("shell")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.fem_geometry_order("quadratic")
study.universe(mode="manual", size=(40e-6, 40e-6, 40e-6 * 2**0.5))
study.universe.mesh(maximum_element_size=2.000000000000003e-6, maximum_element_growth_rate=1.950000000000023)
def layer(coating):
    return fm.Woodpile(name="layer", layers=1, rods_per_layer=2, length=4.25e-6 + 2 * coating,
                       radius=125e-9 + coating, half_height=350e-9 + coating, pitch=1e-6)
shape = fm.Difference(layer(30e-9), layer(0.0), name="Ni")
body = study.geometry(shape, name="Ni 30 nm", object_id="woodpile-ni", geometry_name="Ni")
body.Ms = 400e3
body.Aex = 8e-12
body.alpha = 0.008
body.m = fm.texture.uniform(1, 0, 0)
body.mesh(maximum_element_size=140.00000000000023e-9, minimum_element_size=15.000000000000123e-9)
body.mesh.woodpile_shell(**{SHELL!r})
"""

    def test_unknown_only_operation_is_not_dropped_from_the_scene(self):
        with TemporaryDirectory() as root:
            path = Path(root) / "shell.py"
            path.write_text(self._base_script() + "study.build_mesh()\n", encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            obj, = scene["objects"]
            for key in ("object_mesh", "mesh_override"):
                if obj.get(key):
                    obj[key]["operations"][0]["kind"] = "woodpile_shel"
            with self.subTest(path="script"), self.assertRaisesRegex(ValueError, "woodpile_shel"):
                render_scene_document_as_script(scene)
            with self.subTest(path="ir"), self.assertRaisesRegex(ValueError, "woodpile_shel"):
                scene_document_to_problem_ir(
                    scene, requested_backend="fem", requested_device="cpu", requested_precision="double",
                    requested_mode="strict", source_root=Path(root),
                )
            with self.subTest(path="fragment"), self.assertRaisesRegex(ValueError, "woodpile_shel"):
                render_domain_fragment("mesh_workflow", {"per_object": {"body": obj["object_mesh"]}})

    def test_active_operations_preserve_legacy_kinds_and_ignore_disabled_entries(self):
        ops = [{"kind": "future", "enabled": False}] + [
            {"kind": kind, "params": {}}
            for kind in ("Refine", " smooth ", "optimize", "swept")
        ]
        text = render_domain_fragment("mesh_workflow", {"per_object": {
            "body": {"mode": "custom", "operations": ops},
        }})
        for operation in ops[1:]:
            self.assertIn(f"body.mesh.{operation['kind'].strip().lower()}()", text)
        self.assertNotIn("future", text)

    def test_local_shell_build_does_not_hide_an_explicit_shared_build(self):
        with TemporaryDirectory() as root:
            path = Path(root) / "shell.py"
            for shared in (True, False, None):
                with self.subTest(shared=shared):
                    source = self._base_script() + "body.mesh.build()\n"
                    if shared:
                        source += "study.build_mesh()\n"
                    path.write_text(source, encoding="utf-8")
                    loaded = fm.load_problem_from_script(path, lightweight_assets=True)
                    scene = build_scene_document_from_builder(export_builder_draft(loaded))
                    if shared is None:
                        for key in ("mesh_defaults", "shared_domain_mesh"):
                            scene["study"][key].pop("build_requested", None)
                    restored = materialize_loaded_problem(scene, source_root=root, lightweight_assets=True)
                    self.assertEqual(restored.problem.runtime_metadata["mesh_workflow"],
                                     loaded.problem.runtime_metadata["mesh_workflow"])
                    text = render_scene_document_as_script(scene)
                    self.assertEqual(text.count(".mesh.build()"), 1)
                    self.assertEqual(text.count("study.build_mesh()"), int(bool(shared)))

    def test_operations_round_trip_through_loaded_script_project_scene_and_direct_ir(self):
        source = self._base_script() + f"""body.mesh.refine_region(**{ENDS!r})
study.objects.mesh.by_id("woodpile-ni").refine_region(**{TIP!r})
study.build_mesh()
"""
        with TemporaryDirectory() as root:
            script = Path(root) / "shell.py"

            def load(text):
                script.write_text(text, encoding="utf-8")
                return fm.load_problem_from_script(script, lightweight_assets=True)

            loaded = load(source)
            expected = loaded.problem.runtime_metadata["mesh_workflow"]
            entry, = expected["per_geometry"]
            self.assertEqual((entry["geometry"], entry["object_id"]), ("Ni", "woodpile-ni"))
            operations = [
                {"kind": "woodpile_shell", "params": json.loads(json.dumps(SHELL))},
                {"kind": "refine_region", "params": json.loads(json.dumps(ENDS))},
                {"kind": "refine_region", "params": json.loads(json.dumps(TIP))},
            ]
            self.assertEqual(entry["operations"], operations)
            self.assertEqual(expected["operations"], [
                {"geometry": "Ni", "object_id": "woodpile-ni", **op} for op in operations
            ])
            scene = json.loads(json.dumps(build_scene_document_from_builder(export_builder_draft(loaded))))
            obj, = scene["objects"]
            self.assertEqual(obj["object_mesh"]["operations"], operations)
            self.assertTrue(scene["study"]["shared_domain_mesh"]["build_requested"])
            self.assertTrue(scene["study"]["mesh_defaults"]["build_requested"])
            self.assertEqual(
                materialize_loaded_problem(scene, source_root=root, lightweight_assets=True)
                .problem.runtime_metadata["mesh_workflow"], expected,
            )
            # Reopen an older project that predates the shared build flag.
            for key in ("mesh_defaults", "shared_domain_mesh"):
                scene["study"][key].pop("build_requested", None)
            for path, text in (
                ("loaded", render_loaded_problem_as_script(loaded)),
                ("scene", render_scene_document_as_script(scene)),
            ):
                with self.subTest(path=path):
                    self.assertIn(".mesh.woodpile_shell(", text)
                    self.assertEqual(text.count(".mesh.refine_region("), 2)
                    self.assertIn("study.build_mesh()", text)
                    restored = load(text).problem
                    self.assertEqual(restored.runtime_metadata["mesh_workflow"], expected)
                    self.assertEqual(restored.runtime_metadata["study_universe"],
                                     loaded.problem.runtime_metadata["study_universe"])
                    self.assertEqual(restored.magnets[0].geometry.to_ir(), loaded.problem.magnets[0].geometry.to_ir())
            for document in (scene, authoring_doc_from_scene_document(scene)):
                direct = materialize_loaded_problem(document, source_root=root, lightweight_assets=True)
                self.assertEqual(direct.problem.runtime_metadata["mesh_workflow"], expected)
            ir = scene_document_to_problem_ir(
                scene, requested_backend="fem", requested_device="cpu", requested_precision="double",
                requested_mode="strict", source_root=Path(root),
            )
            self.assertEqual(ir["problem_meta"]["runtime_metadata"]["mesh_workflow"], expected)
            broken = json.loads(json.dumps(scene))
            for key in ("object_mesh", "mesh_override"):
                if broken["objects"][0].get(key):
                    broken["objects"][0][key]["operations"][-1]["kind"] = "refine_regoin"
            with self.assertRaisesRegex(ValueError, "refine_regoin"):
                materialize_loaded_problem(broken, source_root=root, lightweight_assets=True)
            with self.assertRaisesRegex(ValueError, "refine_regoin"):
                render_scene_document_as_script(broken)
            obj["object_mesh"]["operations"][1]["params"]["splits"] = False
            with self.assertRaisesRegex(ValueError, "splits"):
                materialize_loaded_problem(scene, source_root=root, lightweight_assets=True)
            with self.assertRaisesRegex(ValueError, "splits"):
                render_scene_document_as_script(scene)
