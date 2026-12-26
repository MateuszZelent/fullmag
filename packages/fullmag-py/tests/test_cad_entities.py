"""CAD selections use OCC topology, independently of any Tessellation or MeshIR."""
from __future__ import annotations

import importlib.util
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import numpy as np
import fullmag as fm
from fullmag.meshing._local_rules import validate_rule
from fullmag.meshing.geometry_mesh_build import build_geometry_only_mesh


def rule(**target):
    return dict(id="edge", name="Contact", enabled=True, frame="world", hmax=1.5e-9, transition=12e-9,
                target={"kind": "cad", "level": "edge", "mode": "object", "include": [], "exclude": [],
                        "angle_deg": 45., "hmin": .25e-9, "thickness": 4e-9, "growth": 1.6,
                        "scope": "both", **target})


def payload(*bodies, selection=None):
    names = [g.geometry_name for g in bodies]
    per_geometry = [{"geometry": names[0], "object_id": names[0],
                     "size_fields": [{"kind": "LocalRule", "params": selection}]}] if selection else []
    return dict(geometries=[g.to_ir() for g in bodies], geometry_object_ids={n: n for n in names},
                geometry_material_ids={n: "mat-" + n for n in names},
                declared_universe=dict(mode="manual", size=[240e-9]*3, center=[0.]*3, airbox_hmax=25e-9),
                hmax=12e-9, order=1, mesh_name="study_domain",
                mesh_options={"per_geometry": per_geometry, "algorithm_3d": 1})


def woodpile(spacing=15e-9):
    return fm.Woodpile(name="pile", layers=2, rods_per_layer=1, length=160e-9, radius=25e-9,
                       half_height=10e-9, pitch=70e-9, axis_spacing=spacing, mode="union")


class CadSelections(unittest.TestCase):
    def test_smooth_join_between_distinct_faces_is_available_without_a_periodic_seam(self):
        from unittest.mock import Mock
        from fullmag.meshing._cad_entities import collect_entities, select_entities

        gmsh = Mock()
        model = gmsh.model
        boundary = {
            (3, 5): [(2, 4), (2, 6)],
            (2, 4): [(1, 1), (1, 2), (1, 2)],
            (2, 6): [(1, 1)],
            (1, 1): [],
            (1, 2): [],
        }
        model.getBoundary.side_effect = lambda entities, **kwargs: boundary[entities[0]]
        model.getType.return_value = "Line"
        model.occ.getMass.return_value = .04
        model.occ.getCenterOfMass.return_value = [0.] * 3
        model.getBoundingBox.return_value = [-.02] * 3 + [.02] * 3
        model.getParametrizationBounds.return_value = ([-.02], [.02])
        model.getValue.side_effect = lambda dim, tag, z: np.column_stack(
            (np.full_like(z, .02 * tag), np.zeros_like(z), z)).ravel()
        model.getNormal.return_value = [0., 1., 0.] * 3

        body = fm.Box(40e-9, 40e-9, 40e-9, name="body")
        rows = collect_entities(gmsh, [body], {"body": [5]}, [], {}, {}, 1e6, {}, [])
        edges = {row["_tag"]: row for row in rows if row["level"] == "edge"}
        join, seam = edges[1], edges[2]
        self.assertEqual(join["_surfaces"], [4, 6])
        self.assertEqual(join["angle_deg"], 0.)
        self.assertFalse(join["seam"])
        self.assertEqual(seam["_surfaces"], [4])
        self.assertTrue(seam["seam"])
        for mode in ("all", "object"):
            selected = select_entities(rows, "body", rule(mode=mode)["target"])
            self.assertEqual([edge["id"] for edge in selected], [join["id"]])

    def test_manual_edge_follows_its_owner_when_another_edge_moves_into_its_old_place(self):
        from unittest.mock import Mock
        from fullmag.meshing._cad_entities import collect_entities, select_entities

        # Two vertical edges of a 40 nm box. A full-width translation puts
        # the left edge exactly where the selected right edge used to be.
        box = fm.Box(40e-9, 40e-9, 40e-9, name="box")
        gmsh = Mock()
        model = gmsh.model
        boundary = {(3, 5): [(2, 4)], (2, 4): [(1, 1), (1, 2)], (1, 1): [], (1, 2): []}
        model.getBoundary.side_effect = lambda entities, **kw: boundary[entities[0]]
        model.getType.return_value = "Line"
        model.occ.getMass.return_value = .04
        model.occ.getCenterOfMass.return_value = [0.] * 3
        model.getBoundingBox.return_value = [-.02] * 3 + [.02] * 3
        model.getParametrizationBounds.return_value = ([-.02], [.02])

        def catalog(body, x, y):
            model.getValue.side_effect = lambda dim, tag, z: np.column_stack(
                (z*0 + x[tag-1], z*0 + y[tag-1], z)).ravel()
            return collect_entities(gmsh, [body], {"box": [5]}, [], {"box": "owner"}, {}, 1e6, {}, [])

        original = catalog(box, [-.02, .02], [.02, .02])
        right, = [r for r in original if r["level"] == "edge" and r["_points"][0, 0] > 0]
        self.assertEqual(right["id"], right["_fingerprint"])  # Untransformed project IDs stay valid.
        target = rule(mode="manual", include=[right["id"]])["target"]
        moved = fm.Translate(box, (40e-9, 0., 0.), name="box")
        turned = fm.Transform(box, rotation_quat=(0., 0., 1., 0.), name="box")
        for rows, expected_xy in ((catalog(moved, [.02, .06], [.02, .02]), [60., 20.]),
                                  (catalog(turned, [.02, -.02], [-.02, -.02]), [-20., -20.])):
            selected, = select_entities(rows, "owner", target)
            np.testing.assert_allclose(selected["_points"][0, :2] * 1e9, expected_xy)
            self.assertNotEqual(selected["_fingerprint"], right["_fingerprint"])

    def test_boolean_single_layer_witness_requires_transverse_skins_on_the_whole_occ_edge(self):
        from fullmag.meshing._cad_entities import _mark_boolean_edges, _straight_layer_crossings

        def layer(name):
            return fm.Woodpile(name=name, layers=1, rods_per_layer=1, length=160e-9,
                               radius=25e-9, half_height=10e-9, pitch=70e-9)

        a = layer("a").translate((0., 0., -7.5e-9))
        b = layer("b").transform(translation=(0., 0., 7.5e-9),
                                 rotation_quat=(0., 0., .5**.5, .5**.5))
        z = np.linspace(-2.5, 2.5, 33)
        x = 25 * np.sqrt(1 - ((z - 7.5) / 10)**2)
        y = 25 * np.sqrt(1 - ((z + 7.5) / 10)**2)
        arc = np.column_stack((x, y, z)) * 1e-9
        row = dict(_points=arc, intersection=False)
        # A proven curve needs no second copy of the OCC assembly.
        _mark_boolean_edges(None, a.union(b), [row], 1e6)
        self.assertTrue(row["intersection"])
        bad = arc.copy()
        bad[4, 0] += .2e-9
        for parts, points in (
            ([a, b], bad),
            ([a, b], arc * [1, 1, 0]),
            ([a, a], arc),
            ([a, b], arc + [90e-9, 0., 0.]),
            ([a, woodpile()], arc),
            ([a, b.transform(scale=(1., 1., 2.))], arc),
        ):
            self.assertFalse(_straight_layer_crossings(parts, [dict(_points=points)], 1e6))

    def test_crossing_recognizes_profiles_on_a_cap_and_outside_the_two_axis_planes(self):
        from fullmag.meshing._cad_entities import _woodpile_crossing

        # Sample the two exact elliptical skins in nm, including a rounded end.
        pile = fm.Woodpile(length=270e-9)
        z = np.linspace(0., .8, 33)
        x = 90 + 30 * np.sqrt(1 - ((z - 9) / 10)**2)
        y = 90 + np.sqrt(30**2 * (1 - ((z + 9) / 10)**2) - np.maximum(0., x - 105)**2)
        points = np.column_stack((x, y, z)) * 1e-9
        self.assertGreater(x.max(), 105.)
        self.assertLess(y.max(), 105.)
        self.assertTrue(_woodpile_crossing(pile, points).startswith("L0:R2/L1:R2/outer/outer/"))
        self.assertIsNone(_woodpile_crossing(pile, points + [0., 1e-9, 0.]))

        # With s < h an intersection arc can lie above both axes.
        z = np.linspace(3., 4., 33)
        x = 25 * np.sqrt(1 - ((z - 2.5) / 10)**2)
        y = 25 * np.sqrt(1 - ((z + 2.5) / 10)**2)
        points = np.column_stack((x, y, z)) * 1e-9
        self.assertTrue(_woodpile_crossing(woodpile(5e-9), points).startswith("L0:R0/L1:R0/"))

    def test_crossing_keeps_its_identity_after_a_scaled_placement(self):
        from fullmag.meshing._cad_entities import _woodpile_crossing

        pile = woodpile()
        z = np.linspace(-2.5, 2.5, 33)
        x = 25 * np.sqrt(1 - ((z - 7.5) / 10)**2)
        y = 25 * np.sqrt(1 - ((z + 7.5) / 10)**2)
        local_points = np.column_stack((x, y, z)) * 1e-9
        pivot = np.array([4., -12., 9.]) * 1e-9
        translation = np.array([25., 35., -40.]) * 1e-9
        offset = np.array([-12., 19., 11.]) * 1e-9
        scale = np.array([1.75, 1.5, 2.])
        transformed = pile.transform(pivot=tuple(pivot), translation=tuple(translation),
                                     scale=tuple(scale), rotation_quat=(0., 0., .5**.5, .5**.5))
        placed = transformed.translate(tuple(offset))
        scaled = (local_points - pivot) * scale
        world_points = np.column_stack((-scaled[:, 1], scaled[:, 0], scaled[:, 2]))
        world_points += pivot + translation + offset
        key = _woodpile_crossing(pile, local_points)
        self.assertTrue(key.startswith("L0:R0/L1:R0/"))
        self.assertEqual(_woodpile_crossing(placed, world_points), key)
        self.assertIsNone(_woodpile_crossing(placed, world_points + [2e-9, 0., 0.]))

    def test_cad_conflicts_follow_volume_ownership_and_actual_field_restrictions(self):
        from types import SimpleNamespace
        from fullmag.meshing._cad_fields import _plans

        edge = dict(id="line", level="edge", object_ids=["a"], ambiguous=False, seam=False,
                    intersection=False, material=False, angle_deg=90., _names=["a"], _tag=17,
                    _material_volumes=[7], _air_volumes=[11], _fingerprint="witness")
        rows = [edge, dict(edge, id="shared", _tag=18, _material_volumes=[7, 8],
                           _names=["a", "b"], object_ids=["a", "b"])]
        for owner, tag in (("a", 7), ("b", 8)):
            rows.append(dict(edge, level="domain", id=owner, _tag=tag, _names=[owner],
                             _material_volumes=[tag], _air_volumes=[], object_ids=[owner]))
        target = rule(mode="manual", include=["line"], scope="material")["target"]
        descriptor = dict(kind="CadSelection", owner="a", rule_id="edge",
                          params=dict(Shape=target, SizeMin=1.5e-9, Transition=12e-9))
        floor = dict(kind="ComponentVolumeLowerBound", params=dict(GeometryName="b", MinimumElementSize=2e-9))
        options = SimpleNamespace(hmin=None, lower_bound_fields=[floor], size_fields=[descriptor])
        air = SimpleNamespace(minimum_element_size=None, maximum_element_size=25e-9)
        args = ([descriptor], rows, options, {}, {}, 12e-9, air)
        self.assertEqual(len(_plans(*args)[0]), 1)
        floor["params"]["GeometryName"] = "a"
        with self.assertRaisesRegex(ValueError, "conflict"):
            _plans(*args)
        target["scope"] = "air"
        zone = dict(kind="LocalZone", restriction="a", params=dict(GeometryName="a", SizeMin=.1e-9))
        options.size_fields.append(zone)
        self.assertEqual(len(_plans(*args)[0]), 1)
        zone["restriction"] = None
        with self.assertRaisesRegex(ValueError, "conflict"):
            _plans(*args)

    def test_both_requires_samples_on_every_incident_side(self):
        from types import SimpleNamespace
        from unittest.mock import Mock
        from fullmag.mesh_diagnostics import measure_hits
        from fullmag.meshing._cad_fields import measure_cad_hits
        from fullmag.meshing.mesh_build_report import _realized_size_field_report

        model = Mock()
        model.mesh.getNodes.return_value = (np.array([1]), np.zeros(3), [])
        row = dict(level="vertex", _tag=1, _points=np.zeros((1, 3)), _air_volumes=[11])
        cells = np.array([[0,1,2,3], [0,2,1,4]])
        for missing, z, incident in (("air", (1, -8), [7,11]), ("material", (8, -1), [7,11]),
                                     (None, (1, -1), [7,11]), (None, (1, -1), [7])):
            with self.subTest(missing=missing, incident=incident):
                row["_air_volumes"] = [11] if 11 in incident else []
                nodes = np.array([[0,0,0], [1,0,0], [0,1,0], [0,0,z[0]], [0,0,z[1]]]) * 1e-9
                mesh = SimpleNamespace(nodes=nodes, elements=cells, cell_types=["tet4", "tet4"])
                descriptor = dict(kind="CadSelection", owner="body", rule_id="edge", params={})
                target = dict(kind="cad", scope="both", thickness=1e-9)
                hit = dict(hit_id="v", status="applied", resolved_target=target)
                measure_cad_hits(model, [(descriptor, row, incident, hit)], mesh,
                                 {7:(0,1,1), 11:(1,1,0)}, 1e6)
                result, = measure_hits(mesh, _realized_size_field_report([descriptor]))
                self.assertEqual(result["coverage"]["complete"], missing is None)
                measurement = result["measurement"]
                self.assertEqual(measurement["magnetic_count"], int(missing != "material"))
                self.assertEqual(measurement["air_count"], int(11 in incident and missing != "air"))
                if missing:
                    self.assertEqual(measurement["status"], "unmeasured")
                    self.assertEqual(measurement["reason"], "no_" + missing + "_cell_centroids")
                    self.assertIsNone(measurement["median_m"])

    def test_material_coverage_requires_centroids_from_each_distinct_incident_policy(self):
        from types import SimpleNamespace
        from unittest.mock import Mock
        from fullmag.mesh_diagnostics import measure_hits
        from fullmag.meshing._cad_entities import collect_entities
        from fullmag.meshing._cad_fields import _plans, measure_cad_hits
        from fullmag.meshing.mesh_build_report import _realized_size_field_report

        # Two Tet4 share the z=0 face. The near centroid is 0.354 nm from
        # the x edge, while the far centroid is more than 3 nm away.
        gmsh = Mock()
        model = gmsh.model
        boundary = {(3, 701): [(2, 80)], (3, 902): [(2, 80)], (2, 80): [(1, 501)], (1, 501): []}
        model.getBoundary.side_effect = lambda entities, **kw: boundary[entities[0]]
        model.getType.return_value = "Line"
        model.occ.getMass.return_value = 1e-3
        model.occ.getCenterOfMass.return_value = [0., 0., 0.]
        model.getBoundingBox.return_value = [0., 0., 0., .001, .001, .001]
        model.getParametrizationBounds.return_value = ([0.], [.001])
        model.getValue.side_effect = lambda dim, tag, u: np.column_stack((u, u*0, u*0)).ravel()
        model.mesh.getNodes.return_value = (np.array([8, 2]), np.array([0., 0., 0., .001, 0., 0.]), [])
        model.mesh.getElementsByType.return_value = ([10], [8, 2])
        override = dict(parameter="ms", value=dict(kind="uniform", value=8e5))
        for material_ids, regions, depth, complete in (
            ({"a": "Ni", "b": "Py"}, [], 12, False),
            ({"a": "Ni", "b": "Py"}, [], 1, True),
            ({"a": "Ni", "b": "Ni"}, [], 12, True),
            ({"a": "Ni", "b": "Ni"}, [dict(region_id="core", material_overrides=[override])], 12, False),
            ({}, [], 12, False),
        ):
            with self.subTest(materials=material_ids, regions=regions, depth=depth):
                rows = collect_entities(gmsh, [], {"a": [701], "b": [902]}, [], {}, material_ids,
                                        1e6, {"core": [902]}, regions)
                edge, = [r for r in rows if r["level"] == "edge"]
                target = rule(mode="manual", include=[edge["id"]], scope="material", thickness=1e-9)["target"]
                field = dict(kind="CadSelection", owner="a", rule_id="edge",
                             params=dict(Shape=target, SizeMin=1.5e-9, Transition=12e-9))
                opts = SimpleNamespace(hmin=None, lower_bound_fields=[], size_fields=[field])
                _, hits = _plans([field], rows, opts, {}, {}, 1e-8, None)
                mesh = SimpleNamespace(
                    nodes=np.array([[0,0,0], [1,0,0], [0,1,0], [0,0,1], [0,0,-depth]]) * 1e-9,
                    elements=np.array([[0,1,2,3], [0,2,1,4]]),
                    cell_types=["tet4", "tet4"], element_markers=np.array([1, 2]),
                )
                measure_cad_hits(model, hits, mesh, {701: (0, 1, 1), 902: (1, 1, 2)}, 1e6)
                result, = measure_hits(mesh, _realized_size_field_report([field]))
                measurement = result["measurement"]
                self.assertEqual(measurement["magnetic_count"], 2 if depth == 1 else 1)
                self.assertEqual(measurement["air_count"], 0)
                self.assertEqual(result["coverage"]["complete"], complete)
                self.assertEqual(result["coverage"]["unmeasured"], int(not complete))
                self.assertEqual(measurement["status"], "measured" if complete else "unmeasured")
                if not complete:
                    self.assertEqual(measurement["reason"], "missing_material_side_centroids")
                    self.assertIsNone(measurement["median_m"])
                    self.assertIsNone(measurement["p95_m"])
                self.assertNotIn("_material_refs", str(result))
                self.assertNotIn("_tag", str(result))

    def test_only_active_cad_rules_invalidate_older_shared_domain_coverage(self):
        from fullmag.model.problem import _fem_shared_domain_cache_document

        body = fm.Box(30e-9, 30e-9, 30e-9, name="body")
        for selection, active in ((None, False), (dict(rule(), enabled=False), False), (rule(), True)):
            digest, doc = _fem_shared_domain_cache_document(
                [body], fm.FEM(order=1, hmax=1e-8), study_universe=None,
                mesh_workflow=payload(body, selection=selection)["mesh_options"],
                per_object_recipes=None, object_regions=None,
            )
            self.assertEqual(doc.get("cad_centroid_coverage"), "material_sides.v1" if active else None)
            self.assertEqual(doc.get("cad_selection_policy"), "owner_sizing.v3" if active else None)
            # Old entries have the same script and geometric inputs, but may
            # refer to a different local edge or lack one of two material ramps.
            from hashlib import sha256
            import json

            for previous_policy in (None, "owner_sizing.v2"):
                legacy = dict(doc)
                legacy.pop("cad_selection_policy", None)
                if active and previous_policy is not None:
                    legacy["cad_selection_policy"] = previous_policy
                encoded = json.dumps(legacy, sort_keys=True, separators=(",", ":"), ensure_ascii=False,
                                     allow_nan=False).encode("utf-8")
                self.assertEqual(sha256(encoded).hexdigest() != digest, active)

    def test_comparison_uses_physical_probe_and_excludes_ramp_controls(self):
        from fullmag.mesh_diagnostics import compare_resolutions

        def level(index, **changes):
            target = dict(kind="cad", level="edge", entity_id="abc", geometry_fingerprint="g1",
                          scope="both", thickness=4e-9, growth=1.6, hmin=.25e-9,
                          effective_transition=12e-9, transition_by_side={"air": 12e-9})
            field = dict(owner_object_id="owner", hit_id="abc", rule_id="rule",
                         pair_components=None, resolved_target={**target, **changes},
                         measurement=dict(metric="tet4_longest_edge", status="measured", basis="cad_edge",
                                          median_m=1e-8/index, p95_m=1.5e-8/index))
            return dict(generation_id=str(index), geometry_sha256="b"*64, input_sha256=str(index)*64,
                        size_fields_realized=[field])

        for changes, expected in ((dict(hmin=.1e-9, growth=1.3, effective_transition=20e-9,
                                        transition_by_side={"air": 20e-9}), "compared"),
                                  (dict(scope="air"), "not_comparable"),
                                  (dict(geometry_fingerprint="g2"), "not_comparable"),
                                  (dict(thickness=8e-9), "not_comparable")):
            result = compare_resolutions([level(1), level(2, **changes)])
            self.assertEqual(result["comparisons"][0]["hits"][0]["status"], expected)

    def test_material_identity_uses_conformal_override_values_and_not_assignment_order(self):
        from fullmag.meshing._cad_entities import _volume_materials

        a = dict(parameter="ms", value=dict(kind="uniform", value=8e5))
        b = dict(parameter="alpha", value=dict(kind="uniform", value=.01))
        regions = [dict(region_id=str(i), material_overrides=overrides)
                   for i, overrides in enumerate(([a, b], [b, a], [b], []))]
        refs = _volume_materials({i: "body" for i in range(5)}, {"body": "oid"}, {"oid": "Py"},
                                 {str(i): [i] for i in range(4)}, regions)
        self.assertEqual(refs[0], refs[1])
        self.assertNotEqual(refs[1], refs[2])
        self.assertNotEqual(refs[2], refs[3])
        self.assertEqual(refs[3], refs[4])

    def test_scoped_report_counts_only_incident_tet4_cells_without_occ_tags(self):
        from types import SimpleNamespace
        from unittest.mock import Mock
        from fullmag.mesh_diagnostics import measure_hits
        from fullmag.meshing._cad_fields import apply_cad_fields, measure_cad_hits
        from fullmag.meshing.mesh_build_report import _realized_size_field_report

        model = Mock()
        model.occ.getMass.return_value = .01
        model.mesh.field.add.side_effect = iter(range(1, 200))
        nodes = np.array([[0,0,0], [1,0,0], [0,1,0], [0,0,1], [0,0,-1]], dtype=float) * 1e-9
        mesh = SimpleNamespace(nodes=nodes, elements=np.array([[0,1,2,3], [0,2,1,4]]),
                               cell_types=["tet4", "tet4"], element_markers=np.array([1,0]))
        model.mesh.getNodes.return_value = (np.array([8, 2]), (nodes[:2] * 1e6).ravel(), [])
        model.mesh.getElementsByType.return_value = ([10], [2,8])
        selected = dict(id="line", level="edge", object_ids=["a"], ambiguous=False, seam=False,
                        intersection=False, material=False, angle_deg=90., _names=["body"], _tag=17,
                        _material_volumes=[7], _air_volumes=[11], _fingerprint="witness")
        for scope, counts, query in [("material", (1, 0), {}), ("air", (0, 1), {}), ("both", (1, 1), {}),
                                     ("both", (1, 1), dict(mode="manual", include=["line"]))]:
            descriptor = dict(kind="CadSelection", owner="body", rule_id="edge",
                              params=dict(Shape=rule(scope=scope, exclude=["skip"], **query)["target"],
                                          SizeMin=1.5e-9, Transition=12e-9))
            options = SimpleNamespace(hmin=None, lower_bound_fields=[], size_fields=[descriptor])
            air = SimpleNamespace(minimum_element_size=None, maximum_element_size=25e-9)
            rows = [selected, dict(selected, id="skip", _tag=19)]
            _, _, hits = apply_cad_fields(model, [descriptor], rows, options, {"body": "a"}, {}, 1e-8, air, 1e6)
            self.assertEqual([(hit["hit_id"], hit["status"]) for _, _, _, hit in hits],
                             [("line", "applied"), ("skip", "skipped")])
            measure_cad_hits(model, hits, mesh, {7:(0,1,1), 11:(1,1,0)}, 1e6)
            report, excluded = measure_hits(mesh, _realized_size_field_report([descriptor]))
            m = report["measurement"]
            self.assertEqual((m["magnetic_count"], m["air_count"]), counts)
            self.assertEqual(m["basis"], "cad_edge")
            self.assertAlmostEqual(m["median_m"] * 1e9, 2**.5)
            self.assertEqual(excluded["measurement"]["status"], "excluded")
            self.assertEqual((report["expected_hits"], report["excluded_hits"]), (2, 1))
            self.assertEqual(report["coverage"]["excluded"], 1)
            self.assertTrue(report["coverage"]["complete"])
            self.assertNotIn("_tag", str(report))

    def test_disabled_manual_can_await_rebinding_and_references_are_display_only(self):
        from unittest.mock import patch
        from fullmag.meshing._cad_entities import build_cad_catalog, requires_cad

        selection = dict(rule(mode="manual"), enabled=False)
        validate_rule(selection)
        source = payload(fm.Box(20e-9, 20e-9, 20e-9, name="solid"), selection=selection)
        self.assertFalse(requires_cad(source["mesh_options"]))
        stub = dict(version=1, entities=[dict(id="edge", points=[[0., 0., 0.]])])
        request = dict(geometries=[], reference_catalogs=[source])
        with patch("fullmag.meshing._cad_entities._domain_catalog", return_value=stub):
            reference, = build_cad_catalog(request)["entities"]
            self.assertEqual(reference["id"], "reference:edge")
            self.assertIn("not part", reference["unavailable_reason"])
            with patch("fullmag.meshing._cad_entities._MAX_POINTS", 0), self.assertRaisesRegex(ValueError, "budget"):
                build_cad_catalog(request)

    def test_stl_reference_leaves_active_and_reference_cad_edges_visible(self):
        from unittest.mock import patch
        from fullmag.meshing._cad_entities import build_cad_catalog

        active = payload(fm.Box(20e-9, 20e-9, 20e-9, name="active"))
        stl = payload(fm.ImportedGeometry("reference.stl", name="reference-stl"))
        cad_reference = payload(fm.Box(20e-9, 20e-9, 20e-9, name="reference"))
        request = dict(active, reference_catalogs=[stl, cad_reference])

        def catalog(geometries, **_):
            solid, = geometries
            return dict(version=1, entities=[dict(id=solid.geometry_name, points=[[0., 0., 0.]])])

        with patch("fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ",
                   side_effect=catalog) as generate:
            result = build_cad_catalog(request)
            rows = result["entities"]
            self.assertEqual([row["id"] for row in rows], ["active", "reference:reference"])
            self.assertEqual(result["omitted_reference_owners"], ["reference-stl"])
            self.assertIn("not part", rows[1]["unavailable_reason"])
            self.assertEqual(generate.call_count, 2)
            with self.assertRaisesRegex(ValueError, "OCC-compatible"):
                build_cad_catalog(dict(stl, reference_catalogs=[cad_reference]))
            generate.side_effect = [catalog([fm.Box(20e-9, 20e-9, 20e-9)]),
                                    ValueError("invalid OCC shape")]
            with self.assertRaisesRegex(ValueError, "invalid OCC shape"):
                build_cad_catalog(request)

    def test_build_auto_and_compute_reach_occ_with_matching_material_and_object_identity(self):
        from unittest.mock import patch
        from test_geometry_mesh_build import GeometryMeshBuildTests
        from fullmag.meshing.geometry_mesh_build import _sanitize_automatic_scene_document
        from fullmag.model import BackendTarget
        from fullmag.runtime.script_builder.direct_problem import materialize_loaded_problem

        scene_payload = GeometryMeshBuildTests()._automatic_payload()
        scene = scene_payload["automatic_scene"]
        owner = scene["objects"][0]
        owner["object_mesh"] = {"mode": "custom", "size_fields": [{"kind": "LocalRule", "params": rule()}]}
        loaded = materialize_loaded_problem(
            _sanitize_automatic_scene_document(scene), lightweight_assets=True, include_authored_stages=False,
        )
        basic = payload(fm.Box(50e-9, 50e-9, 50e-9, name="body"), selection=rule())
        basic["geometry_object_ids"] = {"body": "stable-id"}
        basic["geometry_material_ids"] = {"stable-id": "mat"}
        class BeforeMeshing(BaseException):
            pass

        for label, action, stable_id in (
            ("Build", lambda: build_geometry_only_mesh(basic), "stable-id"),
            ("Auto", lambda: build_geometry_only_mesh(scene_payload), owner["id"]),
            ("Compute", lambda: loaded.problem.to_ir(requested_backend=BackendTarget.FEM), owner["id"]),
        ):
            with self.subTest(path=label), patch("fullmag.model.problem._fem_mesh_cache_dir", return_value=None), patch(
                "fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ", side_effect=BeforeMeshing,
            ) as build, self.assertRaises(BeforeMeshing):
                action()
            kwargs = build.call_args.kwargs
            descriptor, = [f for f in kwargs["options"].size_fields if f["kind"] == "CadSelection"]
            self.assertEqual(kwargs["cad_object_ids"][descriptor["owner"]], stable_id)
            self.assertTrue(kwargs["cad_materials"][stable_id])
            self.assertEqual(descriptor["params"]["Shape"], rule()["target"])

    def test_cad_rule_export_preserves_exact_numbers_and_float_types(self):
        import ast
        import json
        from fullmag.runtime.script_builder.domains.mesh_workflow import _render_mesh_size_fields

        params = rule(angle_deg=35.0, growth=1.2345678901234567)
        params["transition"] = 1.2345678901234567e-8
        source, = _render_mesh_size_fields("body", {"size_fields": [{"kind": "LocalRule", "params": params}]})
        call = ast.parse(source, mode="eval").body
        restored = {kw.arg: ast.literal_eval(kw.value) for kw in call.keywords}
        self.assertEqual(json.dumps(restored, sort_keys=True), json.dumps(params, sort_keys=True))

    def test_material_identity_survives_auto_compute_and_python_roundtrip(self):
        from copy import deepcopy
        from unittest.mock import patch
        from test_geometry_mesh_build import GeometryMeshBuildTests
        from fullmag.meshing.geometry_mesh_build import _sanitize_automatic_scene_document
        from fullmag.runtime.script_builder.direct_problem import materialize_loaded_problem
        from fullmag.model import BackendTarget

        request = GeometryMeshBuildTests()._automatic_payload()
        scene = request["automatic_scene"]
        original = scene["objects"][0]
        scene["materials"].append({**deepcopy(scene["materials"][0]), "id": "mat:other"})
        scene["objects"] = []
        for index, shift in enumerate((-20e-9, 0., 20e-9)):
            body = {**deepcopy(original), "id": f"part-{index}" if index else original["id"], "name": f"part_{index}",
                    "geometry": {"geometry_kind": "Box", "geometry_params": {
                        "size": [20e-9]*3}}, "transform": {"translation": [shift, 0., 0.]}}
            if index == 2:
                body["material_ref"] = "mat:other"
            scene["objects"].append(body)
        scene["objects"][0]["object_mesh"] = {"mode": "custom", "size_fields": [
            {"kind": "LocalRule", "params": rule(mode="material")}]}
        expected = {o["id"]: o["material_ref"] for o in scene["objects"]}
        loaded = materialize_loaded_problem(_sanitize_automatic_scene_document(scene),
                                            lightweight_assets=True, include_authored_stages=False)

        from fullmag.runtime.loader import load_problem_from_script
        from fullmag.runtime.script_builder import render_scene_document_as_script

        with TemporaryDirectory() as directory:
            script = Path(directory) / "material-edges.py"
            script.write_text(render_scene_document_as_script(_sanitize_automatic_scene_document(scene),
                              include_authored_stages=False), encoding="utf-8")
            reloaded = load_problem_from_script(script, lightweight_assets=True)

        class Captured(BaseException):
            pass

        for action in (lambda: build_geometry_only_mesh(request),
                       lambda: loaded.problem.to_ir(requested_backend=BackendTarget.FEM),
                       lambda: reloaded.problem.to_ir(requested_backend=BackendTarget.FEM)):
            with patch("fullmag.model.problem._fem_mesh_cache_dir", return_value=None), patch(
                "fullmag.meshing._gmsh_occ.generate_shared_domain_mesh_via_occ", side_effect=Captured,
            ) as build, self.assertRaises(Captured):
                action()
            self.assertEqual(build.call_args.kwargs["cad_materials"], expected)

    def test_shared_edge_reaches_each_material_background_in_its_own_volumes(self):
        from types import SimpleNamespace
        from unittest.mock import Mock
        from fullmag.meshing._cad_fields import apply_cad_fields

        model = Mock()
        model.occ.getMass.return_value = .08
        api = model.mesh.field
        api.add.side_effect = iter(range(1, 200))
        target = rule(mode="manual", include=["shared"], scope="both", growth=1.5)["target"]
        descriptor = dict(kind="CadSelection", owner="a", rule_id="edge",
                          params=dict(Shape=target, SizeMin=1e-9, Transition=0.))
        options = SimpleNamespace(hmin=None, lower_bound_fields=[], size_fields=[descriptor])
        air = SimpleNamespace(minimum_element_size=None, maximum_element_size=31e-9)
        edge = dict(id="shared", level="edge", object_ids=["one", "two"], ambiguous=False, seam=False,
                    intersection=True, material=True, angle_deg=90., _names=["a", "b"], _tag=17,
                    _material_volumes=[7, 11, 19], _air_volumes=[8], _fingerprint="witness")
        # Tag order differs from owner order, and one body has two fragments.
        rows = [edge] + [dict(level="domain", _tag=tag, _names=[owner], _air_volumes=[])
                         for owner, tag in (("a", 19), ("b", 7), ("b", 11))]
        targets = {"a": {"hmax": 4e-9}, "b": {"hmax": 24e-9}}
        upper, _, hits = apply_cad_fields(model, [descriptor], rows, options, {"a": "one", "b": "two"},
                                          targets, 31e-9, air, 1e6)
        values = {}
        for call in api.setNumbers.call_args_list + api.setNumber.call_args_list:
            fid, key, value = call.args
            values[fid, key] = value
        ramps = {}
        for field in upper:
            threshold = values[field, "InField"]
            self.assertEqual(values[values[threshold, "InField"], "CurvesList"], [17])
            volumes = tuple(values[field, "VolumesList"])
            ramps[volumes] = [values[threshold, key] * 1e3 for key in ("SizeMax", "DistMin", "DistMax")]
        self.assertEqual(set(ramps), {(7, 11), (19,), (8,)})
        np.testing.assert_allclose([ramps[(19,)], ramps[(7, 11)], ramps[(8,)]],
                                   [[4, 4, 10], [24, 4, 50], [31, 4, 64]])
        (_, _, sampled, hit), = hits
        self.assertCountEqual(sampled, [7, 11, 19, 8])
        resolved = hit["resolved_target"]
        limits = resolved["transition_by_side"]
        self.assertEqual(set(limits), {"material", "material:one", "material:two", "air"})
        np.testing.assert_allclose([limits[k] * 1e9 for k in ("material", "material:one", "material:two", "air")],
                                   [46, 6, 46, 60])
        self.assertAlmostEqual(resolved["effective_transition"] * 1e9, 60.)

    def test_scoped_growth_lower_bound_and_conservative_conflict_check(self):
        from types import SimpleNamespace
        from unittest.mock import Mock
        from fullmag.meshing._cad_fields import apply_cad_fields

        model = Mock()
        model.occ.getMass.return_value = .08
        fields = model.mesh.field
        fields.add.side_effect = iter(range(1, 200))
        target = rule()["target"]
        row = dict(id="line", level="edge", object_ids=["a"], ambiguous=False, seam=False,
                   intersection=False, material=False, angle_deg=90., _names=["body"], _tag=17,
                   _material_volumes=[7], _air_volumes=[11], _fingerprint="witness")
        descriptor = dict(kind="CadSelection", owner="body", rule_id="edge",
                          params=dict(Shape=target, SizeMin=1.5e-9, Transition=12e-9))
        options = SimpleNamespace(hmin=None, lower_bound_fields=[], size_fields=[descriptor])
        air = SimpleNamespace(minimum_element_size=None, maximum_element_size=25e-9)
        args = (model, [descriptor], [row], options, {"body": "a"}, {}, 12e-9, air, 1e6)
        options.size_fields.append(dict(kind="Ball", params={"VIn": .1e-9}))
        with self.assertRaisesRegex(ValueError, "conflict"):
            apply_cad_fields(*args)
        fields.add.assert_not_called()
        options.size_fields.pop()
        upper, lower, hits = apply_cad_fields(*args)
        self.assertEqual(len(upper), 2)
        self.assertEqual(len(lower), 2)
        self.assertEqual(len(hits), 1)
        self.assertIn(("CurvesList", [17]), [c.args[1:] for c in fields.setNumbers.call_args_list])
        limits = sorted(c.args[2] for c in fields.setNumber.call_args_list if c.args[1] == "DistMax")
        np.testing.assert_allclose(limits, [(.004+(.012-.0015)/.6), (.004+(.025-.0015)/.6)])
        self.assertTrue(any(c.args[1] == "VIn" and np.isclose(c.args[2], .00025)
                            for c in fields.setNumber.call_args_list))

    def test_strict_contract_rejects_malformed_or_unsupported_selections(self):
        validate_rule(rule())
        for patch in (dict(level="face"), dict(level="domain", scope="air"), dict(scope="ghost"),
                      dict(level="boundary", mode="sharp"), dict(level="domain", mode="intersection"),
                      dict(mode="manual"), dict(include=["a", "a"]), dict(include=["a"], exclude=["a"]),
                      dict(include=["reference:edge"]), dict(exclude=["reference:vertex"]),
                      dict(include=[" edge"]), dict(exclude=["edge "]),
                      dict(angle_deg=181), dict(thickness=0.), dict(growth=1.), dict(hmin=3e-9),
                      dict(hmin=False), dict(growth=float("nan")), dict(tag=14)):
            with self.subTest(patch=patch), self.assertRaises(ValueError):
                validate_rule(rule(**patch))
        for key, value in (("exclude", ["x"]), ("overrides", {"x": 1e-9})):
            with self.assertRaises(ValueError):
                validate_rule({**rule(), key: value})

    def test_global_object_and_semantic_filters_honor_manual_additions_and_exclusions(self):
        from fullmag.meshing._cad_entities import select_entities

        def edge(key, *owners, **flags):
            return dict(id=key, object_ids=list(owners), level="edge", angle_deg=flags.get("angle", 0.),
                        intersection=flags.get("intersection", False), material=len(owners) == 2,
                        ambiguous=False, seam=flags.get("seam", False))
        rows = [edge("a", "obj", angle=90.), edge("b", "second", angle=30., intersection=True),
                edge("c", "obj", "second"), edge("s", "obj", seam=True)]

        def resolve(**options):
            return {row["id"] for row in select_entities(rows, "obj", rule(**options)["target"])}

        self.assertEqual(resolve(mode="all"), {"a", "b", "c"})
        self.assertEqual(resolve(mode="object"), {"a", "c"})
        self.assertEqual(resolve(mode="sharp", angle_deg=90.), {"a"})
        self.assertEqual(resolve(mode="intersection"), {"b"})
        self.assertEqual(resolve(mode="material"), {"c"})
        self.assertEqual(resolve(mode="object", include=["b"], exclude=["a"]), {"b", "c"})
        self.assertEqual(resolve(mode="manual", include=["s"]), {"s"})
        for options in (dict(mode="manual", include=["gone"]), dict(exclude=["gone"]),
                        dict(mode="object", exclude=["a", "c"])):
            with self.assertRaises(ValueError):
                resolve(**options)
        rows[0]["ambiguous"] = True
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            resolve(mode="all")

    def test_public_dsl_and_export_roundtrip_require_no_mesh_or_transient_occ_number(self):
        from fullmag.runtime.script_builder import render_loaded_problem_as_script

        with TemporaryDirectory() as root:
            script = Path(root) / "edge.py"
            script.write_text(f"""import fullmag as fm
study = fm.study("cad")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(maximum_element_size=12e-9, order=1)
body = study.geometry(fm.Box(80e-9,80e-9,80e-9),name="left",object_id="a-1")
body.material = fm.Material(name="Py", Ms=8e5, A=1e-11, alpha=.01)
body.m = fm.texture.uniform(1,0,0)
body.mesh.local_rule(**{rule(mode="sharp")!r})
""", encoding="utf-8")
            loaded = fm.load_problem_from_script(script, lightweight_assets=True)
            script.write_text(render_loaded_problem_as_script(loaded), encoding="utf-8")
            restored = fm.load_problem_from_script(script, lightweight_assets=True)
            entry, = restored.problem.runtime_metadata["mesh_workflow"]["per_geometry"]
            self.assertEqual(entry["size_fields"][0]["params"], rule(mode="sharp"))


@unittest.skipUnless(importlib.util.find_spec("gmsh") or os.getenv("FULLMAG_RUN_GMSH_TESTS"),
                     "Gmsh unavailable")
class CadOcc(unittest.TestCase):
    def test_smooth_capsule_joins_are_in_all_edges_of_the_real_occ_catalog(self):
        from fullmag.meshing._cad_entities import build_cad_catalog, select_entities

        rod = fm.Woodpile(name="rod", layers=1, rods_per_layer=1, length=160e-9,
                          radius=25e-9, half_height=10e-9, pitch=70e-9)
        rows = build_cad_catalog(payload(rod))["entities"]
        join_ids = set()
        for end in (-55e-9, 55e-9):
            joins = [row for row in rows if row["level"] == "edge"
                     and np.allclose(np.array(row["points"])[:, 0], end, rtol=0., atol=1e-13)]
            self.assertTrue(joins, f"missing cap join at {end}")
            self.assertTrue(all(not row["seam"] and not row["intersection"] for row in joins))
            join_ids.update(row["id"] for row in joins)
        for mode in ("all", "object"):
            selected = select_entities(rows, "rod", rule(mode=mode)["target"])
            self.assertTrue(join_ids.issubset({row["id"] for row in selected}))

    def test_occ_manual_edge_and_exclusion_follow_a_rigid_box_placement(self):
        from fullmag.meshing._cad_entities import build_cad_catalog, select_entities

        box = fm.Box(40e-9, 40e-9, 40e-9, name="box")
        original = build_cad_catalog(payload(box))["entities"]
        right, = [r for r in original if r["level"] == "edge"
                  and np.allclose(np.array(r["points"])[:, :2] * 1e9, [20., 20.])]
        for body, xy in ((fm.Translate(box, (40e-9, 0., 0.), name="box"), [60., 20.]),
                         (fm.Transform(box, rotation_quat=(0., 0., 1., 0.), name="box"), [-20., -20.])):
            rows = build_cad_catalog(payload(body))["entities"]
            query = rule(mode="manual", include=[right["id"]])["target"]
            current, = select_entities(rows, "box", query)
            self.assertTrue(np.allclose(np.array(current["points"])[:, :2] * 1e9, xy))
            others = select_entities(rows, "box", rule(mode="all", exclude=[right["id"]])["target"])
            self.assertEqual(len(others), 11)
            self.assertFalse(any(np.allclose(np.array(r["points"])[:, :2] * 1e9, xy) for r in others))

    def test_ni_28_penetration_moves_both_skins_and_requires_manual_rebinding(self):
        from fullmag.meshing._cad_entities import build_cad_catalog, select_entities

        script = Path(__file__).resolve().parents[3] / "examples/fem_woodpile_ni_28.py"
        source = script.read_bytes()
        self.assertEqual(source.count(b"penetration = 410."), 1)
        owner = "woodpile-ni"
        # COMSOL reconstruction in nm. Pair centers stay fixed while the
        # spacing inside each pair and the gap to the next change oppositely.
        centers = [(np.arange(n) - (n - 1) / 2) * 1000 for n in (4, 4, 3, 3) * 2]
        for depth in (410, 430):
            data = source.replace(b"penetration = 410.", f"penetration = {depth}.".encode())
            problem = fm.load_problem_from_script(script, source_bytes=data, lightweight_assets=True).problem
            shape = problem.magnets[0].geometry
            self.assertIsInstance(shape, fm.Difference)
            entry, = problem.runtime_metadata["mesh_workflow"]["per_geometry"]
            params, = [f["params"] for f in entry["size_fields"] if f["kind"] == "LocalRule"]
            target = params["target"]
            self.assertEqual((params["enabled"], target["mode"]), (True, "manual"))
            request = payload(shape)
            request["geometry_object_ids"] = {shape.geometry_name: owner}
            request["geometry_material_ids"] = {owner: "Ni"}
            request["declared_universe"].update(size=[6.465e-6, 6.465e-6, 5e-6], airbox_hmax=300e-9)
            if depth == 410:
                request["validate_rules"] = [{"geometry": owner, "params": params}]
            rows = build_cad_catalog(request)["entities"]
            z = [(i // 2 - 1.5) * 500 * np.sqrt(2) + (i % 2 - .5) * (760 - depth)
                 for i in range(8)]
            groups = {}
            for edge in rows:
                if edge["level"] != "edge" or not edge["intersection"]:
                    continue
                self.assertFalse(edge["seam"] or edge["ambiguous"])
                self.assertEqual(edge["object_ids"], [owner])
                p = np.asarray(edge["points"]) * 1e9
                self.assertGreaterEqual(len(p), 33)
                # All 28 rods cross within the straight spans. Check every
                # OCC sample against two independent, adjacent ellipse skins.
                hits = [(layer, rod, inset)
                        for inset in (0, 30)
                        for layer in range(8)
                        for rod, axis in enumerate(centers[layer])
                        if np.max(np.abs(np.hypot((p[:, layer % 2] - axis) / (155 - inset),
                                                 (p[:, 2] - z[layer]) / (380 - inset)) - 1)) < .003]
                self.assertEqual(len(hits), 2, (depth, edge["id"], hits))
                (lower, i, inset), (upper, j, other) = hits
                self.assertEqual((upper, other), (lower + 1, inset))
                groups.setdefault((lower, i, j, inset), []).append(edge)
            self.assertEqual(len(groups), 2 * 86)
            for (layer, _, _, inset), arcs in groups.items():
                curves = [np.asarray(e["points"]) * 1e9 for e in arcs]
                ends = np.vstack([curve[[0, -1]] for curve in curves])
                links = np.linalg.norm(ends[:, None] - ends[None, :], axis=2) < .01
                self.assertTrue(np.all(links.sum(axis=1) == 2), (depth, layer, inset))
                heights = np.vstack(curves)[:, 2]
                h = 380 - inset
                np.testing.assert_allclose([heights.min(), heights.max()],
                                           [z[layer+1] - h, z[layer] + h], atol=2., rtol=0.)
            key = (2, 1, 1, 0)
            ids = sorted(e["id"] for e in groups[key])
            if depth == 410:
                self.assertEqual(len(ids), 4)
                self.assertEqual(sorted(target["include"]), ids)
                original = target
            else:
                self.assertEqual(target, original)
                self.assertTrue(set(original["include"]).isdisjoint(e["id"] for e in rows))
                with self.assertRaisesRegex(ValueError, "missing CAD edge.*rebind"):
                    select_entities(rows, owner, original)
            rebound = select_entities(rows, owner, dict(target, include=ids))
            self.assertEqual(sorted(e["id"] for e in rebound), ids)

    def test_intersections_cover_all_nine_pairs_when_outer_arcs_extend_onto_caps(self):
        from fullmag.meshing._cad_entities import build_cad_catalog

        pile = fm.Woodpile(name="pile", length=270e-9)
        source = payload(pile)
        # Both sets of 270 nm rods must fit inside the manual universe.
        source["declared_universe"]["size"] = [320e-9, 320e-9, 240e-9]
        curves = [r for r in build_cad_catalog(source)["entities"]
                  if r["level"] == "edge" and r["intersection"]]
        centers = np.array([hit.center[:2] for hit in pile.spec.crossings()])
        covered = set()
        for row in curves:
            p = np.asarray(row["points"])
            index = np.argmin(np.linalg.norm(centers - p.mean(axis=0)[:2], axis=1))
            covered.add(index)
        self.assertEqual(covered, set(range(9)))
        self.assertTrue(any(np.abs(np.asarray(r["points"])[:, :2]).max() > pile.spec.straight_half_length
                            for r in curves))

    def test_material_selector_distinguishes_conformal_region_from_geometric_partition(self):
        from fullmag.meshing._cad_entities import build_cad_catalog

        source = payload(fm.Box(60e-9, 60e-9, 60e-9, name="body"))
        region = dict(region_id="core", owner_object="body", owner_geometry_name="body", frame="world",
                      enabled=True, realization_policy="conformal",
                      shape=dict(kind="box", center=[0.,0.,0.], size=[20e-9]*3))
        source["object_regions"] = [region]
        before = build_cad_catalog(source)["entities"]
        self.assertFalse(any(row["material"] for row in before))
        region["material_overrides"] = [dict(parameter="ms", value=dict(kind="uniform", value=8e5))]
        after = build_cad_catalog(source)["entities"]
        self.assertEqual(sum(r["level"] == "edge" and r["material"] for r in after), 12)
        self.assertEqual(sum(r["level"] == "boundary" and r["material"] for r in after), 6)
        self.assertEqual({row["id"] for row in before}, {row["id"] for row in after})

    def test_public_catalog_domain_boundary_vertex_resolve_and_measure_requested_side(self):
        body = fm.Box(30e-9, 30e-9, 30e-9, name="body")
        rows = fm.mesh_diagnostics.cad_catalog(body, declared_universe=payload(body)["declared_universe"])["entities"]
        for level, scope in [("vertex", "air"), ("boundary", "both"), ("domain", "material")]:
            key = next(row["id"] for row in rows if row["level"] == level)
            selection = rule(mode="manual", level=level, include=[key], scope=scope)
            source = payload(body, selection=selection)
            if level == "domain":
                source["order"] = 2  # FEM order does not change extracted linear Tet4 connectivity.
            report = build_geometry_only_mesh(source)["mesh_provenance"]["shared_domain_build_report"]
            hit, = [r for r in report["size_fields_realized"] if r.get("rule_id") == "edge"]
            self.assertEqual(hit["hit_id"], key)
            measurement = hit["measurement"]
            self.assertEqual(measurement["basis"], "cad_" + level)
            self.assertEqual(measurement["status"], "measured")
            self.assertEqual(measurement["magnetic_count"] > 0, scope != "air")
            self.assertEqual(measurement["air_count"] > 0, scope != "material")

    def test_union_reports_only_new_intersection_edges_including_straight_segments(self):
        from fullmag.meshing._cad_entities import build_cad_catalog

        first = fm.Box(80e-9, 40e-9, 40e-9, name="first")
        second = fm.Box(40e-9, 80e-9, 20e-9, name="second")
        merged = fm.Union(a=first, b=second, name="cross")
        edges = [r for r in build_cad_catalog(payload(merged))["entities"] if r["level"] == "edge"]
        intersections = [r for r in edges if r["intersection"]]
        self.assertEqual(len(intersections), 8)
        self.assertGreater(len(edges), len(intersections))
        for row in intersections:
            p = abs(np.array(row["points"])) / 1e-9
            np.testing.assert_allclose(p[:,1], 20., atol=1e-4)
            self.assertTrue(np.allclose(p[:,0], 20.) or np.allclose(p[:,2], 10.))

    def test_box_occ_catalog_has_exact_topology_for_each_owner_and_shared_material_boundary(self):
        from fullmag.meshing._cad_entities import build_cad_catalog

        box = fm.Box(60e-9, 60e-9, 60e-9, name="body")
        source = payload(box)
        source["hmax"] = None
        rows = build_cad_catalog(source)["entities"]
        counts = {level: sum(r["level"] == level for r in rows) for level in ("domain", "boundary", "edge", "vertex")}
        self.assertEqual(counts, {"domain": 1, "boundary": 6, "edge": 12, "vertex": 8})
        self.assertEqual(len({r["id"] for r in rows}), len(rows))
        for row in rows:
            self.assertEqual(row["object_ids"], ["body"])
            self.assertTrue(row["points"])
            self.assertLessEqual(np.abs(row["points"]).max(), 30.001e-9)
            if row["level"] == "edge":
                self.assertAlmostEqual(row["angle_deg"], 90., places=6)
                self.assertFalse(row["intersection"] or row["seam"])
            if row["level"] in ("boundary", "domain"):
                self.assertEqual(len(row["points"]) % 3, 0)
        second = fm.Translate(geometry=box, offset=(60e-9, 0., 0.), name="second")
        source = payload(box, second)
        others = build_cad_catalog(source)["entities"]
        shared = [r for r in others if r["level"] == "boundary" and r["material"]]
        self.assertEqual(len(shared), 1)
        self.assertEqual(shared[0]["object_ids"], ["body", "second"])
        source["geometry_material_ids"]["second"] = "mat-body"
        self.assertFalse(any(r["material"] for r in build_cad_catalog(source)["entities"]))

    def test_woodpile_measures_real_intersection_not_seams_and_detects_lost_contact(self):
        from fullmag.meshing._cad_entities import build_cad_catalog, select_entities

        def edges(spacing):
            rows = build_cad_catalog(payload(woodpile(spacing)))["entities"]
            return [r for r in rows if r["level"] == "edge"]

        target = rule(mode="intersection")["target"]
        before = edges(15e-9)
        selected = select_entities(before, "pile", target)
        self.assertTrue(selected)
        self.assertLess(len(selected), len(before))
        self.assertEqual({r["id"] for r in selected}, {r["id"] for r in before if r["intersection"]})
        self.assertFalse(any(r["seam"] or r["ambiguous"] for r in selected))
        after = select_entities(edges(17e-9), "pile", target)
        self.assertTrue(after)
        self.assertEqual({r["id"] for r in selected}, {r["id"] for r in after})
        self.assertGreater(max(np.abs(r["points"]).max() for r in selected),
                           max(np.abs(r["points"]).max() for r in after))
        lost = payload(woodpile(24e-9))
        lost["validate_rules"] = [{"geometry": "pile", "params": rule(mode="manual", include=[selected[0]["id"]])}]
        with self.assertRaisesRegex(ValueError, "missing|lost|rebind"):
            build_cad_catalog(lost, validate_only=True)

    def test_one_all_and_excluded_edges_reach_occ_and_change_size_near_the_curve(self):
        from fullmag.meshing._cad_entities import build_cad_catalog

        body = fm.Box(80e-9, 80e-9, 80e-9, name="body")
        edges = [r for r in build_cad_catalog(payload(body))["entities"] if r["level"] == "edge"]
        key = edges[0]["id"]
        for selection, applied in [(rule(mode="manual", include=[key]), 1),
                                   (rule(mode="all"), 12), (rule(mode="all", exclude=[key]), 11)]:
            result = build_geometry_only_mesh(payload(body, selection=selection))
            report = result["mesh_provenance"]["shared_domain_build_report"]
            rows = [r for r in report["size_fields_realized"] if r.get("rule_id") == "edge"]
            self.assertEqual(sum(r["status"] == "applied" for r in rows), applied)
            self.assertFalse(result["mesh_provenance"]["fallbacks_triggered"])
            if applied != 1:
                continue
            self.assertEqual(rows[0]["hit_id"], key)
            self.assertEqual(rows[0]["measurement"]["status"], "measured")
            mesh = result["mesh"]
            xyz = np.asarray(mesh["nodes"])[np.asarray(mesh["cells"]["nodes"]).reshape(-1, 4)]
            centers = xyz.mean(axis=1)
            p, q = np.asarray(edges[0]["points"])[[0,-1]]
            fraction = np.clip((centers-p) @ (q-p) / np.dot(q-p, q-p), 0., 1.)
            distance = np.linalg.norm(centers-p-fraction[:,None]*(q-p), axis=1)
            diameters = np.linalg.norm(xyz[:,:,None] - xyz[:,None,:], axis=-1).max(axis=(1,2))
            material = np.asarray(mesh["element_markers"]) != 0
            near = diameters[material & (distance < 4e-9)]
            far = diameters[material & (distance > 35e-9)]
            self.assertTrue(len(near) and len(far))
            self.assertLess(np.median(near), .8*np.median(far))
