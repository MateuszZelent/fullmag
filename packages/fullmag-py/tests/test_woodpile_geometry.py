"""Analytical and optional CAD regressions for the woodpile generator."""

from __future__ import annotations

from dataclasses import replace
import math
import unittest

import numpy as np

from fullmag.meshing._woodpile import (
    WoodpileSpec,
    add_woodpile_to_occ,
    normal_profile,
    woodpile_to_trimesh,
)

NM = 1e-9


def _nickel(**overrides):
    options = dict(
        layers=2, rods_per_layer=1, length=4.31e-6,
        radius=125 * NM, half_height=350 * NM, pitch=1e-6,
        axis_spacing=math.sqrt(2) * 1e-6 / 4, shell_thickness=30 * NM,
    )
    return WoodpileSpec(**{**options, **overrides})


def _volume(spec):
    return math.pi * spec.radius * spec.half_height * (spec.length - 2 * spec.radius) + (
        4 * math.pi * spec.radius**2 * spec.half_height / 3
    )


class WoodpileGeometryTests(unittest.TestCase):
    def test_entire_crossing_must_fit_the_straight_span(self):
        with self.assertRaisesRegex(ValueError, "straight spans"):
            WoodpileSpec(length=242e-9)
        self.assertEqual(len(WoodpileSpec(length=270e-9).crossings()), 9)
        self.assertEqual(WoodpileSpec(length=242e-9, axis_spacing=22e-9).contact_state, "gap")

    def test_roundtrip_stable_identity_and_exact_bounds(self):
        spec = WoodpileSpec()
        self.assertEqual(WoodpileSpec.from_mapping(spec.to_dict()), spec)
        self.assertEqual(len(spec.rods()), 6)
        self.assertEqual(spec.rods()[0].axis, "x")
        self.assertEqual(spec.rods()[3].axis, "y")
        np.testing.assert_allclose(np.array(spec.bounds()) / NM, [[-150, -150, -19], [150, 150, 19]])
        hits = spec.crossings()
        self.assertEqual(len(hits), 9)
        self.assertEqual(hits[4].id, "L0:R1/L1:R1")
        self.assertEqual(hits[4].center, (0.0, 0.0, 0.0))
        moved = replace(spec, pitch=95 * NM).crossings()
        self.assertEqual([x.id for x in hits], [x.id for x in moved])
        self.assertNotEqual(hits[0].center, moved[0].center)

    def test_enumerate_every_pair_independently_of_probe_budget(self):
        grid = WoodpileSpec(length=1.6e-6, rods_per_layer=16)
        self.assertEqual(len({p.id for p in grid.crossings()}), 256)
        reference = _nickel(layers=8, rods_per_layer=3, stagger=0.5e-6)
        self.assertEqual(len(reference.crossings()), 63)
        self.assertAlmostEqual(reference.vertical_period / 1e-6, math.sqrt(2))
        np.testing.assert_allclose(np.array(reference.rods()[7].center)[:2] / NM, [0, 500])

    def test_cross_section_oracle_and_topology_changes(self):
        for penetration, expected in ((-1, 0), (0, 0), (0.5, 177.75), (1, 351), (2, 684), (4, 1296)):
            spec = WoodpileSpec(axis_spacing=(20 - penetration) * NM)
            hit = spec.crossings()[4]
            self.assertAlmostEqual(spec.penetration / NM, penetration)
            self.assertEqual(hit.state, "overlap" if penetration > 0 else "gap" if penetration < 0 else "tangent")
            self.assertAlmostEqual(hit.area / NM**2, expected, delta=1e-8)
            self.assertAlmostEqual(hit.width**2 / NM**2, expected, delta=1e-8)

    def test_offset_is_orthogonal_and_constant_on_the_whole_meridian(self):
        spec = _nickel()
        theta = np.linspace(-math.pi / 2, math.pi / 2, 257)
        outside = np.asarray([normal_profile(spec, u) for u in theta])
        inside = np.asarray([normal_profile(spec, u, inner=True) for u in theta])
        tangent = np.column_stack((-spec.radius * np.sin(theta), spec.half_height * np.cos(theta)))
        delta = outside - inside
        np.testing.assert_allclose(np.linalg.norm(delta, axis=1), spec.shell_thickness, atol=0, rtol=1e-12)
        np.testing.assert_allclose(
            np.sum(delta * tangent, axis=1) / (spec.shell_thickness * spec.half_height),
            0, atol=1e-12,
        )
        self.assertTrue(np.all(np.diff(inside[:, 1]) > 0))
        self.assertGreater(abs(inside[192, 0] - (spec.radius - spec.shell_thickness) / math.sqrt(2)), NM)

    def test_material_occupancy_excludes_internal_partitions(self):
        spec = _nickel()
        bottom = -spec.axis_spacing / 2
        self.assertFalse(spec.contains((0, 0, 0)))
        self.assertFalse(spec.contains((0, 0, bottom + spec.half_height - 10 * NM)))
        self.assertTrue(spec.contains((0, 0, bottom - spec.half_height + 10 * NM)))
        self.assertTrue(spec.contains((spec.length / 2 - 10 * NM, 0, bottom)))
        self.assertFalse(spec.contains((spec.length / 2 - 40 * NM, 0, bottom)))
        self.assertFalse(spec.contains((spec.length / 2 + NM, 0, bottom)))
        self.assertTrue(WoodpileSpec().contains((0, 0, 0)))

    def test_reject_invalid_geometry_or_loss_of_identity(self):
        for change in (
            {"layers": True}, {"layers": 1.5}, {"rods_per_layer": 0},
            {"radius": float("inf")}, {"half_height": 0}, {"length": 60 * NM},
            {"shell_thickness": -NM}, {"shell_thickness": 4 * NM},
            {"axis_spacing": 0}, {"stagger": float("nan")}, {"mode": "guess"},
            {"pitch": 59 * NM}, {"rods_per_layer": 7},
            {"layers": 2501, "rods_per_layer": 1},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                WoodpileSpec(**change)
        with self.assertRaises(ValueError):
            WoodpileSpec.from_mapping({"unrecognized": True})
        with self.assertRaisesRegex(ValueError, "tangen"):
            add_woodpile_to_occ(None, WoodpileSpec(axis_spacing=20 * NM))
        with self.assertRaisesRegex(ValueError, "separate"):
            add_woodpile_to_occ(None, WoodpileSpec(mode="separate"))

    def test_interpolated_cross_section_tangents_follow_both_half_arcs(self):
        from fullmag.meshing._woodpile import _capsule_occ

        # Interpolation tangents at each pole must follow the sampled arc.
        # A reversed lower half otherwise curls back near the capsule seam.
        class Capture:
            def __init__(self):
                self.points = []
                self.arcs = []

            def addPoint(self, *xyz):
                self.points.append(np.asarray(xyz))
                return len(self.points) - 1

            def addBSpline(self, tags, *, degree, knots, multiplicities):
                from scipy.interpolate import BSpline
                self.arcs.append(BSpline(np.repeat(knots, multiplicities),
                                         np.asarray(self.points)[tags], degree))
                return len(self.arcs)

            def extrude(self, *args):
                raise StopIteration

        capture = Capture()
        with self.assertRaises(StopIteration):
            _capsule_occ(capture, _nickel(), 1e6, inner=True)
        self.assertEqual(len(capture.arcs), 2)
        for sign, curve in zip((1, -1), capture.arcs, strict=True):
            theta = np.linspace(-math.pi / 2, math.pi / 2, 1025)
            points = curve(theta)
            tangents = curve(theta[[0, -1]], 1)
            np.testing.assert_allclose(tangents[:, 2], 0., atol=1e-12)
            self.assertGreater((points[1] - points[0]) @ tangents[0], 0)
            self.assertGreater((points[-1] - points[-2]) @ tangents[1], 0)
            ideal = np.array([normal_profile(_nickel(), t, inner=True) for t in theta])
            np.testing.assert_allclose(points[:, 1:], sign * 1e6 * ideal, rtol=0., atol=1e-6)

    def test_viewport_surface_is_closed_and_scaled_to_si(self):
        try:
            import trimesh  # noqa: F401
            import manifold3d  # noqa: F401
        except ImportError as exc:
            self.skipTest(str(exc))
        solid = WoodpileSpec(layers=1, rods_per_layer=1)
        preview = woodpile_to_trimesh(solid)
        self.assertTrue(preview.is_volume)
        self.assertAlmostEqual(preview.volume / _volume(solid), 1.0, delta=0.02)
        np.testing.assert_allclose(preview.bounds, solid.bounds(), rtol=1e-6, atol=1e-14)
        shell = woodpile_to_trimesh(_nickel())
        self.assertTrue(shell.is_volume)
        self.assertEqual(len(shell.split(only_watertight=False)), 2)


class WoodpileApiTests(unittest.TestCase):
    def setUp(self):
        import fullmag as fm
        fm.reset()
        self.addCleanup(fm.reset)

    def test_penetration_series_keeps_initial_binding_and_blocks_topology_changes(self):
        import fullmag as fm
        from fullmag.meshing._local_rules import resolve_local_rules

        study = fm.study("woodpile-series")
        study.engine("fem")
        obj = study.geometry(fm.Woodpile(), name="bars", object_id="stack")
        target = {"kind": "layers"}
        study.objects.mesh.by_id("stack").local_rule(
            id="j", name="Joints", hmax=2e-9, target=target,
            exclude=["L0:R0/L1:R0"], overrides={"L0:R2/L1:R2": 1e-9},
        )
        self.assertEqual(target, {"kind": "layers"})
        field, = obj._mesh_spec.size_fields
        self.assertEqual(field["params"]["target"]["state"], "overlap")
        spec = fm.WoodpileSpec()
        rows = spec.penetration_series([-NM, 0, NM, 2 * NM, -NM, 2 * NM], size_fields=[field])
        self.assertEqual([r["state"] for r in rows[:3]], ["gap", "tangent", "overlap"])
        self.assertEqual([r["crossings"] for r in rows], [9] * 6)
        self.assertEqual([r["overlaps"] for r in rows], [0, 0, 9, 9, 0, 9])
        self.assertEqual([r["rule_hits"]["j"] for r in rows], [0, 0, 8, 8, 0, 8])
        self.assertEqual([r["valid"] for r in rows], [True, False, True, True, True, True])
        self.assertEqual(rows[1]["rebind_rule_ids"], ["j"])
        self.assertIn("tangent", rows[1]["reason"])
        self.assertAlmostEqual(rows[3]["area_m2"] / NM**2, 684)
        self.assertEqual(rows[3], rows[-1])
        self.assertEqual(field["params"]["target"]["state"], "overlap")
        self.assertEqual(field["params"]["overrides"], {"L0:R2/L1:R2": 1e-9})
        self.assertEqual(spec, fm.Woodpile().spec)
        with self.assertRaisesRegex(ValueError, "topology changed"):
            list(resolve_local_rules(
                [{"geometry": "bars", "size_fields": [field]}],
                [fm.Woodpile(name="bars", axis_spacing=rows[0]["axis_spacing_m"])], 5e-9,
            ))

    def test_penetration_series_reports_lost_selections_and_shell_singularities(self):
        import fullmag as fm
        rule = {"kind": "LocalRule", "params": {
            "id": "removed", "name": "Removed layer", "frame": "object", "enabled": True,
            "hmax": 1e-9, "transition": 0.0, "target": {"kind": "layers", "layer": 2, "state": "overlap"},
        }}
        row, = fm.WoodpileSpec().penetration_series([2e-9], size_fields=[rule])
        self.assertEqual(row["missing_rule_ids"], ["removed"])
        self.assertFalse(row["rebind_rule_ids"])
        shell, = _nickel().penetration_series([60e-9])
        self.assertFalse(shell["valid"])
        self.assertIn("inner cores", shell["reason"])
        for depths in [[], [False], [math.nan], [math.inf], [20e-9]]:
            with self.subTest(depths=depths), self.assertRaises(ValueError):
                fm.WoodpileSpec().penetration_series(depths)
        with self.assertRaises(ValueError):
            fm.WoodpileSpec(layers=1).penetration_series([1e-9])
        with self.assertRaisesRegex(ValueError, "duplicate"):
            fm.WoodpileSpec().penetration_series([2e-9], size_fields=[rule, rule])

    def test_public_shape_roundtrip_through_remesh_and_render(self):
        import fullmag as fm
        from fullmag.meshing._gmsh_occ import is_occ_compatible
        from fullmag.meshing.remesh_cli import _geometry_from_ir
        from fullmag.model.domain_frame import geometry_bounds
        from fullmag.runtime.script_builder.domains.geometry_materials import render_geometry_spec
        from fullmag.runtime.script_builder.extractors.extract_geometry import _export_geometry_descriptor

        spec = _nickel()
        shape = fm.Woodpile(**spec.to_dict(), name="Ni")
        self.assertEqual(shape.to_ir(), {"kind": "woodpile", "name": "Ni", **spec.to_dict()})
        self.assertEqual(_geometry_from_ir(shape.to_ir()), shape)
        self.assertTrue(is_occ_compatible([shape]))
        self.assertEqual(geometry_bounds(shape), spec.bounds())
        descriptor = _export_geometry_descriptor(shape, flatten_translation=True)
        expr = render_geometry_spec(descriptor["geometry_kind"], descriptor["geometry_params"], name="Ni")
        self.assertIn("fm.Woodpile(", expr)
        self.assertEqual(eval(expr, {"fm": fm, "__builtins__": {}}).to_ir(), shape.to_ir())

    def test_study_to_ir_preserves_parameters_under_rename(self):
        import fullmag as fm

        study = fm.study("woodpile-geometry")
        study.engine("fem")
        study.device("cpu", precision="double")
        study.mode("strict")
        study.universe(mode="manual", size=(600e-9, 600e-9, 200e-9))
        body = study.geometry(fm.Woodpile(name="crossings"), name="sample")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.02
        body.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
        body.mesh(maximum_element_size=5e-9)
        study.exchange()
        study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=1)
        ir = study.to_ir(include_geometry_assets=False)
        entry = ir["geometry"]["entries"][0]
        self.assertEqual(entry["kind"], "woodpile")
        for key, value in WoodpileSpec().to_dict().items():
            self.assertEqual(entry[key], value)

    def test_edited_scene_materializes_and_reloads_both_crossing_rules(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        import fullmag as fm
        from fullmag.runtime.scene_document import build_scene_document_from_builder
        from fullmag.runtime.script_builder import export_builder_draft, render_scene_document_as_script

        def read_scene(path):
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            return build_scene_document_from_builder(export_builder_draft(loaded)), loaded.problem.magnets[0].m0

        scene, initial = read_scene(Path(__file__).resolve().parents[3] / "examples/fem_woodpile_mesh_qa.py")
        # Browser QA must work without granting write access to the examples checkout.
        storage = scene["study"]["output_storage"]
        self.assertEqual(storage["output_dir"], "/state/woodpile-mesh-qa/fem_woodpile_mesh_qa.zarr")
        self.assertEqual(storage["temp_dir"], "/state/woodpile-mesh-qa/.fullmag-tmp")
        self.assertEqual(storage["existing_output"], "error")
        obj = scene["objects"][0]
        obj["geometry"]["geometry_params"]["pitch"] = 94e-9
        fields = [
            dict(kind="LocalRule", params=dict(
                id=key, name=key, frame="object", enabled=True, transition=10e-9,
                target=dict(kind="layers", layer=0, state="overlap", radius=20e-9),
                hmax=h, exclude=["L0:R0/L1:R0"], overrides={"L0:R2/L1:R2": 1e-9},
            ))
            for key, h in (("contact-a", 2e-9), ("contact-b", 1.5e-9))
        ]
        obj["object_mesh"]["size_fields"] = fields
        obj["mesh_override"] = obj["object_mesh"].copy()
        with TemporaryDirectory() as directory:
            script = render_scene_document_as_script(scene)
            self.assertEqual(script.count(".local_rule("), 2)
            path = Path(directory) / "canonical.py"
            path.write_text(script, encoding="utf-8")
            reopened, restored_initial = read_scene(path)
            restored = reopened["objects"][0]
        self.assertEqual(restored_initial, initial)
        self.assertEqual(restored["id"], "woodpile-coupon")
        self.assertEqual(restored["geometry"]["geometry_params"]["pitch"], 94e-9)
        self.assertEqual(restored["object_mesh"]["size_fields"], fields)
        self.assertEqual(restored["mesh_override"]["size_fields"], fields)

    def test_woodpile_examples_keep_custom_mesh_policy_in_scene_materialization_and_export(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory

        import fullmag as fm
        from fullmag.runtime.scene_document import build_scene_document_from_builder
        from fullmag.runtime.script_builder import export_builder_draft, render_scene_document_as_script
        from fullmag.runtime.script_builder.direct_problem import materialize_loaded_problem

        def object_from_scene(loaded):
            return build_scene_document_from_builder(export_builder_draft(loaded))["objects"][0]

        examples = Path(__file__).resolve().parents[3] / "examples"
        for filename in ("fem_woodpile_mesh_qa.py", "fem_woodpile_ni_28.py"):
            loaded = fm.load_problem_from_script(examples / filename, lightweight_assets=True)
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            expected = scene["objects"][0]
            with self.subTest(example=filename, path="materialize"):
                materialized = materialize_loaded_problem(scene, lightweight_assets=True)
                self.assertEqual(object_from_scene(materialized)["object_mesh"], expected["object_mesh"])
            with self.subTest(example=filename, path="export"), TemporaryDirectory() as directory:
                script = Path(directory) / "canonical.py"
                script.write_text(render_scene_document_as_script(scene), encoding="utf-8")
                restored = fm.load_problem_from_script(script, lightweight_assets=True)
                actual = object_from_scene(restored)
                self.assertEqual(actual["id"], expected["id"])
                self.assertEqual(actual["geometry"], expected["geometry"])
                self.assertEqual(actual["object_mesh"], expected["object_mesh"])

    def test_editing_one_of_two_identical_woodpiles_keeps_each_objects_mesh_policy(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory

        import fullmag as fm
        from fullmag.runtime.scene_document import build_scene_document_from_builder
        from fullmag.runtime.script_builder import export_builder_draft, render_scene_document_as_script

        source = """
import fullmag as fm
fm.reset()
study = fm.study("two-woodpiles")
study.engine("fem")
study.device("cpu", precision="double")
study.universe(mode="manual", size=(780e-9, 600e-9, 200e-9))
study.objects.mesh.defaults(
    algorithm_3d=10, compute_quality=False, per_element_quality=False,
    size_factor=1.5, size_from_curvature=6, narrow_regions=2,
    smoothing_steps=3, optimize_iterations=4,
)
for object_id, x, hmax, algorithm_3d, quality in (
    ("left", -180e-9, 5e-9, 1, True),
    ("right", 180e-9, 7e-9, 4, False),
):
    body = study.geometry(fm.Woodpile().translate((x, 0, 0)), name=object_id, object_id=object_id)
    body.Ms = 800e3
    body.Aex = 13e-12
    body.m = fm.texture.uniform(1, 0, 0)
    body.mesh(maximum_element_size=hmax, algorithm_3d=algorithm_3d,
              compute_quality=quality, per_element_quality=quality)
    if object_id == "left":
        body.mesh(size_factor=1.0, size_from_curvature=0, narrow_regions=0,
                  smoothing_steps=1, optimize_iterations=1)
    body.mesh.local_rule(
        id=object_id + "-crossing", name=object_id + " crossing", hmax=2e-9,
        target=dict(kind="layers", layer=0, state="overlap", radius=20e-9),
    )
study.exchange()
study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=1)
"""

        def read_scene(path):
            return build_scene_document_from_builder(export_builder_draft(
                fm.load_problem_from_script(path, lightweight_assets=True)
            ))

        with TemporaryDirectory() as directory:
            authored = Path(directory) / "authored.py"
            authored.write_text(source, encoding="utf-8")
            scene = read_scene(authored)
            left, right = scene["objects"]
            self.assertEqual(left["geometry"]["geometry_kind"], right["geometry"]["geometry_kind"])
            self.assertEqual(left["geometry"]["geometry_params"], right["geometry"]["geometry_params"])
            self.assertNotEqual(left["transform"], right["transform"])
            explicit_defaults = {
                "size_factor": 1.0, "size_from_curvature": 0, "narrow_regions": 0,
                "smoothing_steps": 1, "optimize_iterations": 1,
            }
            self.assertEqual(
                {key: left["object_mesh"][key] for key in explicit_defaults},
                explicit_defaults,
            )
            self.assertTrue(all(right["object_mesh"][key] in (None, "") for key in explicit_defaults))
            left["geometry"]["geometry_params"]["pitch"] = 95e-9
            canonical = Path(directory) / "canonical.py"
            canonical.write_text(render_scene_document_as_script(scene), encoding="utf-8")
            restored = read_scene(canonical)

        self.assertEqual(restored["objects"], [left, right])
        defaults = scene["study"]["mesh_defaults"]
        self.assertEqual(defaults["algorithm_3d"], 10)
        self.assertFalse(defaults["per_element_quality"])
        self.assertEqual(restored["study"]["mesh_defaults"], defaults)

    def test_canonical_mesh_export_matches_runtime_for_inherited_and_legacy_modes(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory

        import fullmag as fm
        from fullmag.runtime.scene_document import build_scene_document_from_builder
        from fullmag.runtime.script_builder import export_builder_draft, render_scene_document_as_script
        from fullmag.runtime.script_builder.direct_problem import materialize_loaded_problem

        def as_scene(model):
            return build_scene_document_from_builder(export_builder_draft(model))

        example = Path(__file__).resolve().parents[3] / "examples/fem_woodpile_mesh_qa.py"
        authored = fm.load_problem_from_script(example, lightweight_assets=True)
        for mesh in (
            {"mode": "inherit", "build_requested": True, "hmax": "8e-09", "algorithm_3d": 4},
            {"hmax": "8e-09", "algorithm_3d": 4},
        ):
            scene = as_scene(authored)
            scene["study"]["mesh_defaults"]["maximum_element_size"] = 5e-9
            scene["objects"][0]["object_mesh"] = mesh
            scene["objects"][0]["mesh_override"] = mesh
            expected = as_scene(materialize_loaded_problem(scene, lightweight_assets=True))
            with self.subTest(mesh=mesh), TemporaryDirectory() as directory:
                script = Path(directory) / "canonical.py"
                script.write_text(render_scene_document_as_script(scene), encoding="utf-8")
                restored = as_scene(fm.load_problem_from_script(script, lightweight_assets=True))
                self.assertEqual(restored["objects"][0]["object_mesh"], expected["objects"][0]["object_mesh"])

    def test_editable_script_roundtrip_for_translated_shell(self):
        import fullmag as fm
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from fullmag.runtime.script_builder import render_loaded_problem_as_script

        source = """
import fullmag as fm
fm.reset()
study = fm.study("woodpile-roundtrip")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(6e-6, 6e-6, 3e-6))
rod = fm.Woodpile(rods_per_layer=1, length=4.31e-6, radius=125e-9, half_height=350e-9,
                  axis_spacing=3.535533905932738e-7, shell_thickness=30e-9, name="coat")
body = study.geometry(rod.translate((10e-9, 0.0, 0.0)), name="sample")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.02
body.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
body.mesh(maximum_element_size=5e-9)
study.exchange()
study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=1)
"""
        with TemporaryDirectory() as directory:
            path = Path(directory) / "woodpile.py"
            path.write_text(source)
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            script = render_loaded_problem_as_script(loaded)
            self.assertIn("fm.Woodpile(", script)
            self.assertIn("shell_thickness=", script)
            path.write_text(script)
            restored = fm.load_problem_from_script(path, lightweight_assets=True)
            self.assertEqual(restored.problem.magnets[0].geometry.to_ir(), loaded.problem.magnets[0].geometry.to_ir())

    def test_lightweight_fdm_rejects_transformed_woodpile(self):
        import fullmag as fm

        study = fm.study("woodpile-fdm")
        study.engine("fdm")
        study.device("cpu", precision="double")
        study.mode("strict")
        study.universe(mode="manual", size=(600e-9, 600e-9, 200e-9))
        study.universe.mesh(cell_size=(5e-9, 5e-9, 5e-9))
        body = study.geometry(fm.Woodpile().translate((10e-9, 0, 0)), name="sample")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.02
        body.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
        study.exchange()
        study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=1)
        with self.assertRaisesRegex(ValueError, "requires FEM"):
            study.to_ir(include_geometry_assets=False)

    def test_fdm_grid_rejects_woodpile(self):
        import fullmag as fm
        from fullmag.meshing.voxelization import _contains
        axis = np.zeros((1, 1, 1))
        with self.assertRaisesRegex(ValueError, "requires FEM"):
            _contains(fm.Woodpile(), axis, axis, axis)


class WoodpileOwnershipTests(unittest.TestCase):
    def test_fragment_descendants_keep_exactly_one_owner_and_all_ordinal_ranges(self):
        from fullmag.meshing._gmsh_occ import _woodpile_descendants, _woodpile_fragment_rows
        children = [[(3, 5), (3, 8), (2, 1)], [(3, 9)]]
        owners = _woodpile_descendants("sample", [(3, 2), (3, 3)], {2: "L0:R0", 3: "L1:R0"}, children)
        rows = _woodpile_fragment_rows(owners, {8: (0, 1, 2), 5: (1, 2, 1), 9: (3, 1, 1)})
        self.assertEqual({row["volume_tag"]: row["rod_id"] for row in rows},
                         {5: "L0:R0", 8: "L0:R0", 9: "L1:R0"})
        self.assertEqual({(row["global_ordinal_start"], row["cell_count"], row["marker"]) for row in rows},
                         {(0, 1, 2), (1, 2, 1), (3, 1, 1)})
        for bad in (children[:1], [[], children[1]], [children[0], [(3, 5)]]):
            with self.assertRaisesRegex(ValueError, "woodpile"):
                _woodpile_descendants("sample", [(3, 2), (3, 3)], {2: "L0:R0", 3: "L1:R0"}, bad)
        for missing in ({}, {8: (0, 1, 2), 5: (1, 2, 1), 9: (3, 0, 1)}):
            with self.assertRaisesRegex(ValueError, "woodpile"):
                _woodpile_fragment_rows(owners, missing)

    def test_automatic_report_uses_the_same_rod_owner_as_manual_build(self):
        from fullmag.meshing.geometry_mesh_build import _remap_report_geometry_owners

        fragment = dict(kind="woodpile_fragment", rod_id="L0:R0", geometry_name="sample", cell_count=4)
        boundary = dict(kind="boundary", resolved_tags=[7])
        _, report = _remap_report_geometry_owners(
            [], {"selector_resolution": [boundary, fragment]}, {"sample": "magnet-42"})
        other, rod = report["selector_resolution"]
        self.assertEqual(other, boundary)
        self.assertEqual(rod, {**fragment, "geometry_name": "magnet-42", "owner_object_id": "magnet-42"})
        self.assertEqual(fragment["geometry_name"], "sample")

    def test_extraction_records_volume_ranges_without_per_element_quality(self):
        from unittest.mock import Mock
        from fullmag.meshing._gmsh_extraction import _extract_mesh_data

        gmsh = Mock()
        model = gmsh.model
        model.getPhysicalGroups.side_effect = lambda dim: [(dim, 7)] if dim == 3 else [(dim, 2)]
        model.getPhysicalName.return_value = "sample"
        model.getEntitiesForPhysicalGroup.side_effect = lambda dim, tag: [91, 13] if dim == 3 else [20]
        xyz = np.vstack(([0., 0., 0.], np.eye(3), [0., 0., -1.]))
        model.mesh.getNodes.return_value = (np.arange(1, 6), xyz.ravel(), [])
        model.mesh.getElementProperties.side_effect = lambda et: (
            ("Tetrahedron 4", 3, 1, 4, [], 4) if et == 4 else ("Triangle 3", 2, 1, 3, [], 3)
        )

        def blocks(dim, tag=None):
            if dim == 2:
                return [2], [np.arange(6)], [np.array([1, 2, 4, 2, 3, 4, 3, 1, 4,
                                                        1, 5, 2, 2, 5, 3, 3, 5, 1])]
            return [4], [np.array([tag or 1])], [np.array([1, 2, 3, 4] if tag == 91 else [1, 3, 2, 5])]

        model.mesh.getElements.side_effect = blocks
        ranges = {}
        mesh = _extract_mesh_data(gmsh, has_physical_groups=True, volume_cell_ranges=ranges)
        self.assertEqual(mesh.cell_global_ordinals.tolist(), [0, 1])
        self.assertEqual(ranges, {91: (0, 1, 7), 13: (1, 1, 7)})
        self.assertEqual(mesh.elements.tolist(), [[0, 1, 2, 3], [0, 2, 1, 4]])
        model.getEntitiesForPhysicalGroup.side_effect = lambda dim, tag: [91, 91]
        with self.assertRaisesRegex(ValueError, "multiple physical groups"):
            _extract_mesh_data(gmsh, has_physical_groups=True, volume_cell_ranges={})

    def test_partition_cannot_fall_back_to_stl_or_single_geometry_without_provenance(self):
        from unittest.mock import patch
        import fullmag as fm
        from fullmag.meshing.asset_pipeline import realize_fem_domain_mesh_asset_from_components_with_report
        from fullmag.model.discretization import FEM

        universe = dict(mode="manual", size=[600e-9, 600e-9, 200e-9], airbox_hmax=30e-9)
        for direct in (True, False):
            with patch("fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ",
                       side_effect=ValueError("broken fragment map")) as occ, patch(
                    "fullmag.meshing.asset_pipeline._import_trimesh",
                    side_effect=AssertionError("partition reached STL")):
                with self.assertRaisesRegex(ValueError, "broken fragment map"):
                    realize_fem_domain_mesh_asset_from_components_with_report(
                        [fm.Woodpile(mode="partition")], FEM(order=1, maximum_element_size=5e-9),
                        study_universe=universe, mesh_workflow={"single_geometry_occ_direct": direct})
                occ.assert_called_once()

    def test_hollow_woodpile_requires_occ_instead_of_reconstructing_the_preview(self):
        from unittest.mock import patch
        import fullmag as fm
        from fullmag.meshing.asset_pipeline import realize_fem_domain_mesh_asset_from_components_with_report
        from fullmag.model.discretization import FEM

        universe = dict(mode="manual", size=[6e-6, 6e-6, 5e-6], airbox_hmax=300e-9)
        for direct in (True, False):
            with patch("fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ",
                       side_effect=ValueError("overlapping facets")) as occ, patch(
                    "fullmag.meshing.asset_pipeline._import_trimesh",
                    side_effect=AssertionError("hollow CAD reached STL")):
                with self.assertRaisesRegex(ValueError, "overlapping facets"):
                    realize_fem_domain_mesh_asset_from_components_with_report(
                        [fm.Woodpile(**_nickel().to_dict())], FEM(order=1, maximum_element_size=30e-9),
                        study_universe=universe, mesh_workflow={"single_geometry_occ_direct": direct})
                occ.assert_called_once()

    def test_partition_report_tracks_all_magnetic_cells_after_airbox(self):
        try:
            import gmsh  # noqa: F401
        except ImportError as exc:
            self.skipTest(str(exc))
        import fullmag as fm
        from fullmag.meshing.asset_pipeline import realize_fem_domain_mesh_asset_from_components_with_report
        from fullmag.model.discretization import FEM

        geometry = fm.Woodpile(mode="partition", rods_per_layer=1, length=120e-9)
        mesh, _, report = realize_fem_domain_mesh_asset_from_components_with_report(
            [geometry], FEM(order=1, maximum_element_size=5e-9),
            study_universe=dict(mode="manual", size=[250e-9]*3, airbox_hmax=25e-9),
            geometry_object_ids={geometry.geometry_name: "magnet-42"})
        fragments = [row for row in report.to_dict()["selector_resolution"]
                     if row.get("kind") == "woodpile_fragment"]
        self.assertEqual({row["rod_id"] for row in fragments}, {"L0:R0", "L1:R0"})
        self.assertEqual({row["geometry_name"] for row in fragments}, {geometry.geometry_name})
        self.assertEqual({row["owner_object_id"] for row in fragments}, {"magnet-42"})
        ids = []
        for row in fragments:
            start = row["global_ordinal_start"]
            ids.extend(range(start, start + row["cell_count"]))
        self.assertEqual(sorted(ids), sorted(mesh.cell_global_ordinals[mesh.element_markers != 0].tolist()))


class LocalOccRetryTests(unittest.TestCase):
    def test_existing_positional_fallback_reason_is_preserved(self):
        from fullmag.meshing._gmsh_types import SharedDomainMeshResult

        report = SharedDomainMeshResult(None, {}, {}, {}, [], [], {}, [], None, [], 1, 10, "reason")
        self.assertEqual(report.algorithm_3d_fallback_reason, "reason")
        self.assertFalse(report.local_slivers_optimized)

    def test_local_fields_do_not_fall_through_to_frontal(self):
        from fullmag.meshing._gmsh_types import MeshOptions
        from fullmag.meshing.asset_pipeline import _conformal_occ_degenerate_retry

        for first, second in ((1, 10), (10, 1)):
            options = MeshOptions(algorithm_3d=first, size_fields=[{"rule_id": "joints"}])
            self.assertEqual(_conformal_occ_degenerate_retry(options, {first})[0], second)
            self.assertIsNone(_conformal_occ_degenerate_retry(options, {first, second}))
        self.assertEqual(_conformal_occ_degenerate_retry(MeshOptions(), {1, 10})[0], 4)

    def test_local_sliver_repair_observes_occ_units(self):
        from unittest.mock import Mock
        from fullmag.meshing._gmsh_occ import _repair_local_tet_slivers

        for det, expected in ((9.555631e-31, True), (1.061996e-31, True),
                              (1.001e-30, False), (0., False), (-1.e-31, False)):
            native = Mock()
            native.getElementsByType.return_value = ([1], [1, 2, 3, 4])
            native.getElementQualities.return_value = [det * 1.e18 / 6.]
            self.assertEqual(_repair_local_tet_slivers(native, 1.e6), expected)
            if expected:
                native.optimize.assert_called_once_with("", niter=3)
            else:
                native.optimize.assert_not_called()


class WoodpileOccTests(unittest.TestCase):
    def setUp(self):
        try:
            import gmsh
        except ImportError as exc:
            self.skipTest(str(exc))
        self.gmsh = gmsh
        gmsh.initialize()
        self.addCleanup(gmsh.finalize)
        gmsh.option.setNumber("General.Terminal", 0)
        gmsh.model.add("woodpile_cad")

    def _build(self, spec, owners=None):
        tags = add_woodpile_to_occ(self.gmsh, spec, scale=1e6, owners=owners)
        self.gmsh.model.occ.synchronize()
        self.assertEqual(set(tags), set(self.gmsh.model.getEntities(3)))
        return tags

    def test_capsule_volume_includes_both_caps(self):
        spec = WoodpileSpec(layers=1, rods_per_layer=1)
        tags = self._build(spec)
        self.assertEqual(len(tags), 1)
        volume = self.gmsh.model.occ.getMass(*tags[0])
        self.assertAlmostEqual(volume * 1e-18 / _volume(spec), 1.0, delta=1e-4)
        boundary = self.gmsh.model.getBoundary(tags, oriented=False)
        self.assertEqual(set(boundary), set(self.gmsh.model.getEntities(2)))
        self.assertEqual(len(boundary), 4)

    def test_occ_inner_meridians_are_monotone_up_to_both_poles(self):
        from fullmag.meshing._woodpile import _capsule_occ
        spec = _nickel()
        gmsh = self.gmsh
        _capsule_occ(gmsh.model.occ, spec, 1e6, inner=True)
        gmsh.model.occ.synchronize()
        count = 0
        for dim, tag in gmsh.model.getEntities(1):
            lo, hi = gmsh.model.getParametrizationBounds(dim, tag)
            params = np.linspace(float(lo[0]), float(hi[0]), 1025)
            xyz = np.asarray(gmsh.model.getValue(dim, tag, params)).reshape(-1, 3)
            if np.ptp(xyz[:, 2]) < .5:
                continue
            count += 1
            if xyz[0, 2] > xyz[-1, 2]:
                xyz = xyz[::-1]
            self.assertTrue(np.all(np.diff(xyz[:, 2]) > 0), (tag, xyz[:4]))
            radius = np.abs(xyz[:, 1])
            half = np.argmax(radius)
            self.assertTrue(np.all(np.diff(radius[:half + 1]) >= -1e-10))
            self.assertTrue(np.all(np.diff(radius[half:]) <= 1e-10))
        self.assertEqual(count, 4)

    def test_connected_shell_has_no_internal_membrane(self):
        spec = _nickel()
        tags = self._build(spec)
        self.assertEqual(len(tags), 1)
        bottom = -spec.axis_spacing / 2
        for z, expected in ((0, 0), (bottom + spec.half_height - 10 * NM, 0),
                            (bottom - spec.half_height + 10 * NM, 1)):
            self.assertEqual(self.gmsh.model.isInside(*tags[0], [0, 0, z * 1e6]), expected)
        self.gmsh.option.setNumber("Mesh.MeshSizeMax", 0.1)
        self.gmsh.model.mesh.generate(3)
        self.assertGreater(len(self.gmsh.model.mesh.getElements(3)[1][0]), 0)

    def test_partition_has_unique_owners_and_conserves_union_volume(self):
        spec = WoodpileSpec(rods_per_layer=1)
        volume = sum(self.gmsh.model.occ.getMass(*tag) for tag in self._build(spec))
        self.gmsh.clear()
        self.gmsh.model.add("woodpile_partition")
        owners = {}
        tags = self._build(replace(spec, mode="partition"), owners)
        self.assertEqual(set(owners), {tag for _, tag in tags})
        self.assertEqual(set(owners.values()), {"L0:R0", "L1:R0"})
        partition_volume = sum(self.gmsh.model.occ.getMass(*tag) for tag in tags)
        self.assertAlmostEqual(partition_volume / volume, 1, delta=1e-4)

    def test_separated_rods_are_distinct_volumes(self):
        owners = {}
        tags = self._build(WoodpileSpec(rods_per_layer=1, mode="separate", axis_spacing=24e-9), owners)
        self.assertEqual(len(tags), 2)
        self.assertEqual(set(owners.values()), {"L0:R0", "L1:R0"})


if __name__ == "__main__":
    unittest.main()
