"""Repeated spatial fields and bulk tag alignment on the shared OCC route."""
from types import SimpleNamespace
import tracemalloc
import unittest
from unittest.mock import Mock

import numpy as np

from fullmag.meshing._gmsh_extraction import (
    MeshPhysicalTagCoverageError, _extract_element_markers_for_tags,
)


def model(blocks):
    mesh = Mock()
    mesh.getElements.side_effect = lambda dim, entity: ([4], [blocks[entity]], [])
    return SimpleNamespace(model=SimpleNamespace(mesh=mesh,
        getPhysicalGroups=lambda dim: [(dim, tag) for tag in blocks],
        getEntitiesForPhysicalGroup=lambda dim, tag: [tag],
        getPhysicalName=lambda dim, tag: "air" if tag in (11, 12) else "magnet"))


class BulkMeshTests(unittest.TestCase):
    def test_control_room_sizes_survive_empty_aliases_and_python_reimport(self):
        import fullmag as fm
        from fullmag.meshing._mesh_targets import resolve_shared_domain_targets
        from fullmag.meshing._size_field_plan import _build_field_stack

        sizes = {"left": 2e-9, "right": 8e-9}
        bodies = [fm.Box(30e-9, 30e-9, 30e-9, name=owner) for owner in sizes]
        policies = [
            {"geometry": owner, "mode": "custom", "maximum_element_size": str(size),
             "hmax": "", "transition_distance": "8e-9"}
            for owner, size in sizes.items()
        ]
        for alias in ("", "  ", None, "normalized"):
            with self.subTest(alias=alias):
                entries = [dict(p, hmax=p["maximum_element_size"] if alias == "normalized" else alias)
                           for p in reversed(policies)]
                targets = resolve_shared_domain_targets(
                    bodies, fm.FEM(order=1, maximum_element_size=8e-9), airbox_hmax=30e-9,
                    mesh_workflow={"per_geometry": entries}, per_object_recipes=None,
                )
                fields = _build_field_stack(bodies, default_hmax=30e-9,
                                            per_geometry=entries, component_aware=True)
                self.assertEqual({k: v.hmax for k, v in targets.per_object.items()}, sizes)
                for kind, value in (("ComponentVolumeConstant", "VIn"),
                                    ("TransitionShellThreshold", "SizeMin")):
                    measured = [(f["params"]["GeometryName"], f["params"][value])
                                for f in fields if f["kind"] == kind]
                    self.assertCountEqual(measured, sizes.items())

    def test_explicit_bulk_disable_cannot_be_reactivated_by_an_alias(self):
        import fullmag as fm
        from fullmag.meshing._mesh_targets import resolve_shared_domain_targets
        from fullmag.meshing._size_field_plan import _build_field_stack

        body = fm.Box(30e-9, 30e-9, 30e-9, name="body")
        for value in (0, "0"):
            with self.subTest(value=value):
                entries = [{"geometry": "body", "bulk_hmax": value, "hmax": "2e-9",
                            "maximum_element_size": "2e-9"}]
                targets = resolve_shared_domain_targets(
                    [body], fm.FEM(order=1, maximum_element_size=8e-9), airbox_hmax=30e-9,
                    mesh_workflow={"per_geometry": entries}, per_object_recipes=None,
                )
                self.assertEqual(targets.per_object["body"].hmax, 8e-9)
                self.assertEqual(targets.per_object["body"].source, "study_default")
                self.assertEqual(_build_field_stack([body], default_hmax=30e-9,
                                                    per_geometry=entries, component_aware=True), [])

    def test_marker_mapping_does_not_allocate_a_python_set_per_element(self):
        tags = np.arange(100_000, 150_000, dtype=np.uint64)
        gmsh = model({11: tags[::2], 7: tags[1::2]})
        requested = tags[::-1].tolist()
        tracemalloc.start()
        try:
            values = _extract_element_markers_for_tags(gmsh, requested)
            peak = tracemalloc.get_traced_memory()[1]
        finally:
            tracemalloc.stop()
        np.testing.assert_array_equal(values, np.tile([7,0], len(tags)//2))
        self.assertLess(peak, 200 * len(tags))

    def test_missing_extra_and_duplicate_physical_air_are_diagnosed_together(self):
        with self.assertRaises(MeshPhysicalTagCoverageError) as error:
            _extract_element_markers_for_tags(model({11:[3,5], 12:[3,8], 7:[4]}), [4,3,5,6])
        self.assertEqual(error.exception.missing_tags, (6,))
        self.assertEqual(error.exception.extra_tags, (8,))
        self.assertEqual(error.exception.duplicate_tags, {3:(11,12)})
        with self.assertRaises(MeshPhysicalTagCoverageError) as error:
            _extract_element_markers_for_tags(model({7:[3,4]}), [4,3,4])
        self.assertEqual(error.exception.duplicate_tags, {4:(4,)})
        self.assertIsNone(_extract_element_markers_for_tags(model({}), [4]))

    def test_equal_balls_share_one_distance_field_with_per_hit_coverage(self):
        import fullmag as fm
        from fullmag.meshing._size_field_plan import _build_field_stack
        from fullmag.meshing._local_rules import prepare_ball_centers
        from fullmag.meshing._gmsh_fields import _configure_mesh_size_fields

        geometry = fm.Woodpile(rods_per_layer=4, length=400e-9, name="stack")
        rule = {"kind":"LocalRule", "params":dict(id="r", name="Joints", hmax=2e-9, enabled=True, frame="object",
            transition=6e-9, target=dict(kind="layers", state="overlap", radius=20e-9),
            exclude=["L0:R0/L1:R0"], overrides={"L0:R2/L1:R1":1e-9})}
        fields = [f for f in _build_field_stack([geometry], default_hmax=5e-9,
            per_geometry=[{"geometry":"stack", "size_fields":[rule]}]) if f.get("rule_id")]
        gmsh = Mock()
        gmsh.model.occ.addPoint.side_effect = iter(range(91,105))
        gmsh.model.mesh.field.add.side_effect = iter(range(1,90))
        groups = prepare_ball_centers(gmsh.model.occ, fields, 1e6)
        self.assertEqual(len(groups), 14)
        self.assertEqual(set(groups.values()), {tuple(range(91,105))})
        _configure_mesh_size_fields(gmsh, fields, hscale=1e6, ball_centers=groups)
        shared = [f for f in fields if id(f) in groups]
        ids = {f["_gmsh_field_id"] for f in shared}
        self.assertEqual(len(ids), 1)
        self.assertEqual(len({f["hit_id"] for f in shared}), 14)
        self.assertTrue(all(f["_gmsh_status"] == "applied" for f in shared))
        skipped, = [f for f in fields if f["_gmsh_status"] == "skipped"]
        self.assertEqual(skipped["hit_id"], "L0:R0/L1:R0")
        override, = [f for f in fields if f["hit_id"] == "L0:R2/L1:R1"]
        self.assertNotIn(override["_gmsh_field_id"], ids)
        settings = {key:value for (tag,key,value), _ in gmsh.model.mesh.field.setNumber.call_args_list if tag in ids}
        self.assertAlmostEqual(settings["DistMin"], .02)
        self.assertAlmostEqual(settings["DistMax"], .026)
        self.assertEqual(settings["StopAtDistMax"], 1)
