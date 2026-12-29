"""Local sizing must survive the same field plan used by Build and Compute."""
import importlib.util
import os
import unittest
from fullmag.model.geometry import Box, Translate
from fullmag.meshing._size_field_plan import _build_field_stack


def rule(**extra):
    return {"kind": "LocalRule", "params": {
        "id": "q1", "name": "Worst element", "frame": "world", "enabled": True,
        "hmax": 2e-9, "transition": 0.0, "target": {
            "kind": "box", "center": [10e-9, 20e-9, 3e-9], "size": [16e-9]*3},
        **extra}}


def plan(*fields, **policy):
    body = Translate(geometry=Box(size=(80e-9,)*3), offset=(5e-9,0,0), name="disk")
    return _build_field_stack([body], default_hmax=5e-9,
        per_geometry=[{"geometry":"disk", "size_fields": list(fields), **policy}])


class LocalRules(unittest.TestCase):
    def test_shell_inner_contact_is_pinned_independently_of_outer_overlap(self):
        import fullmag as fm
        from fullmag.meshing._local_rules import bind_contact_state
        def shell(spacing):
            return fm.Woodpile(name="Ni", length=4.31e-6, rods_per_layer=1, radius=125e-9,
                               half_height=350e-9, shell_thickness=30e-9, axis_spacing=spacing)
        body = shell(630e-9)
        selection = rule(target=dict(kind="layers"))
        selection["params"] = bind_contact_state(selection["params"], body)
        self.assertEqual(selection["params"]["target"]["inner_state"], "overlap")
        series = body.spec.penetration_series([70e-9, 60e-9, 50e-9], size_fields=[selection])
        self.assertEqual([x["inner_state"] for x in series], ["overlap", "tangent", "gap"])
        self.assertEqual([x["rule_hits"]["q1"] for x in series], [1, 0, 0])
        self.assertEqual(series[2]["rebind_rule_ids"], ["q1"])
        with self.assertRaisesRegex(ValueError, "rebind"):
            _build_field_stack([shell(650e-9)], default_hmax=5e-9,
                per_geometry=[{"geometry": "Ni", "size_fields": [selection]}])

    def test_resolved_measurement_support_includes_size_dependent_defaults(self):
        for target, key in ((dict(kind="point", center=[0.]*3), "radius"),
                            (dict(kind="surface", center=[0.]*3, radius=5e-9, axis=[0.,0.,1.]), "thickness"),
                            (dict(kind="pair", other_id="right"), "thickness")):
            for h in (1e-9, 2e-9):
                fields = _build_field_stack([Box(size=(20e-9,)*3, name=name) for name in ("left", "right")],
                    default_hmax=5e-9, per_geometry=[{"geometry": "left", "size_fields": [
                        rule(target=target, hmax=h)]}])
                local, = [f for f in fields if f.get("rule_id")]
                self.assertEqual(local["resolved_target"].get(key), h)
                self.assertNotIn(key, target)
                if target["kind"] == "pair":
                    self.assertNotIn("thickness", local["params"]["Shape"])

    def _runtime_options(self, *fields, **options):
        from fullmag.meshing._size_field_plan import _mesh_options_from_runtime_metadata
        return _mesh_options_from_runtime_metadata(
            {"mesh_options": options, "per_geometry": [{"geometry": "disk", "size_fields": list(fields)}]},
            geometries=[Box(size=(80e-9,)*3, name="disk")], default_hmax=5e-9,
            airbox_bounds=((-60e-9,)*3, (60e-9,)*3),
        )

    def test_explicit_periodic_corner_repeats_zone_and_transition_as_distinct_hits(self):
        field = rule(target=dict(kind="edge", center=[-56e-9, 58e-9, 0.],
                                 end=[-52e-9, 58e-9, 3e-9], radius=3e-9), transition=2e-9)
        options = self._runtime_options(field, periodic_pair_ids=["x_faces", "y_faces"])
        realized = [f for f in options.size_fields if f.get("rule_id")]
        self.assertEqual(len(realized), 4)
        self.assertEqual(len({f["hit_id"] for f in realized}), 4)
        self.assertTrue(all(f["expected_hits"] == 4 for f in realized))
        corner, = (f for f in realized if f["hit_id"].endswith("@P[1,-1,0]"))
        shape = corner["params"]["Shape"]
        self.assertEqual(shape, corner["resolved_target"])
        for key, expected in (("center", [64, -62, 0]), ("end", [68, -62, 3])):
            self.assertEqual([round(x * 1e9) for x in shape[key]], expected)
        self.assertEqual(field["params"]["target"]["center"][0], -56e-9)
        self.assertEqual(len([f for f in self._runtime_options(field).size_fields if f.get("rule_id")]), 1)

    def test_periodic_preview_uses_geometry_bounds_without_air(self):
        from fullmag.meshing._size_field_plan import _mesh_options_from_runtime_metadata
        field = rule(target=dict(kind="point", center=[40e-9, 0., 0.], radius=3e-9))
        options = _mesh_options_from_runtime_metadata(
            {"default_mesh": {"periodic_pair_ids": ["x_faces"]},
             "per_geometry": [{"geometry": "disk", "size_fields": [field]}]},
            geometries=[Box(size=(80e-9,)*3, name="disk")], default_hmax=5e-9,
        )
        self.assertEqual(len([f for f in options.size_fields if f.get("rule_id")]), 2)

    def test_periodic_box_updates_actual_gmsh_extents_and_preserves_noop_size(self):
        field = rule(target=dict(kind="box", center=[59e-9, 0., 0.], size=[6e-9]*3))
        options = self._runtime_options(field, periodic_pair_ids=["x_faces"])
        image, = (f for f in options.size_fields if "@P[" in f.get("hit_id", ""))
        self.assertAlmostEqual(image["params"]["XMin"]*1e9, -64.)
        self.assertAlmostEqual(image["params"]["XMax"]*1e9, -58.)
        self.assertEqual(image["params"]["VOut"], 1e22)

    def test_fields_cannot_vanish_in_swept_or_be_clamped_by_global_floor(self):
        for options in (dict(mesh_strategy="swept_prism"), dict(mesh_strategy="swept_hex"),
                        dict(mesh_strategy="auto", through_thickness_elements=2)):
            with self.subTest(options=options), self.assertRaisesRegex(ValueError, "swept"):
                self._runtime_options(rule(), **options)
        with self.assertRaisesRegex(ValueError, "minimum"):
            self._runtime_options(rule(), hmin=3e-9)
        self._runtime_options(rule(enabled=False), hmin=3e-9)

    def test_material_pair_roundtrip_exports_individual_rules_with_both_object_ids(self):
        import fullmag as fm
        from fullmag.runtime.script_builder import render_loaded_problem_as_script
        from pathlib import Path
        from tempfile import TemporaryDirectory

        with TemporaryDirectory() as root:
            path = Path(root) / "grains.py"
            path.write_text("""import fullmag as fm
study = fm.study("material-interfaces")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(maximum_element_size=2e-9, order=1)
a = fm.Material(name="Py", Ms=8e5, A=1e-11, alpha=.01)
b = fm.Material(name="Fe", Ms=9e5, A=1e-11, alpha=.01)
left = study.geometry(fm.Box(4e-9,4e-9,4e-9),name="left",object_id="a-1")
right = study.geometry(fm.Box(4e-9,4e-9,4e-9).translate((4e-9,0,0)),name="right",object_id="b-7")
left.material = a
right.material = b
left.m = fm.texture.uniform(1,0,0)
right.m = fm.texture.uniform(1,0,0)
left.mesh.material_pairs(b,id="py-fe",name="Interfaces",hmax=1e-9)
""", encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            script = render_loaded_problem_as_script(loaded)
            self.assertIn(".mesh.local_rule(", script)
            self.assertNotIn(".material_pairs(", script)
            path.write_text(script, encoding="utf-8")
            restored = fm.load_problem_from_script(path, lightweight_assets=True)
            def policy(problem):
                return problem.runtime_metadata["mesh_workflow"]["per_geometry"][0]["size_fields"]
            self.assertEqual(policy(loaded.problem), policy(restored.problem))
            self.assertEqual(policy(restored.problem)[0]["params"]["target"], {
                "kind":"pair", "first_id":"a-1", "other_id":"b-7", "shared_only":True,
            })

    def test_material_pair_expansion_is_explicit_atomic_and_excludes_only_selected_grains(self):
        import fullmag as fm
        with fm.execution_context():
            study = fm.study("grains")
            study.engine("fem")
            a = fm.Material(name="a", Ms=8e5, A=1e-11, alpha=.01)
            b = fm.Material(name="b", Ms=9e5, A=1e-11, alpha=.01)
            objects = []
            for i, material in enumerate([a, a, b, b]):
                body = study.geometry(fm.Box(4e-9, 4e-9, 4e-9), name=f"grain{i}", object_id=f"obj{i}")
                body.material = material
                objects.append(body)
            mesh = objects[0].mesh
            with self.assertRaisesRegex(ValueError, "exclude"):
                mesh.material_pairs(b, id="ab", name="Grains", hmax=1e-9, exclude=["lost"])
            self.assertEqual(objects[0]._mesh_spec.size_fields, [])
            mesh.material_pairs(b, id="ab", name="Grains", hmax=1e-9, exclude=["obj2"])
            fields = objects[0]._mesh_spec.size_fields
            self.assertEqual(len(fields), 2)
            self.assertEqual([f["params"]["target"] for f in fields], [
                {"kind":"pair", "first_id":first, "other_id":"obj3", "shared_only":True}
                for first in ("obj0", "obj1")
            ])
            with self.assertRaisesRegex(ValueError, "duplicate"):
                mesh.material_pairs(b, id="ab", name="Grains", hmax=1e-9)
            self.assertEqual(len(fields), 2)
            self.assertEqual([obj.material for obj in objects], [a, a, b, b])
            self.assertEqual(objects[1]._mesh_spec.size_fields, [])

    def test_material_pairs_install_only_actual_shared_surfaces_for_the_physical_pair(self):
        from unittest.mock import MagicMock
        from fullmag.meshing._gmsh_fields import _configure_mesh_size_fields
        from fullmag.meshing._local_rules import resolve_local_rules
        shapes = [Box(size=(1e-8,)*3, name=name) for name in ("policy", "g1", "g2")]
        entries = [{"geometry":g.geometry_name, "object_id":f"id-{g.geometry_name}"} for g in shapes]
        entries[0]["size_fields"] = [rule(target={
            "kind":"pair", "first_id":"id-g1", "other_id":"id-g2", "shared_only":True})]
        installed, = resolve_local_rules(entries, shapes, 4e-9)
        self.assertEqual(installed["resolved_target"]["first"], "g1")
        for common in (True, False):
            gmsh = MagicMock()
            fields = [dict(installed)]
            _configure_mesh_size_fields(gmsh, fields, hscale=1e6,
                component_surface_tags={"policy":[42], "g1":[5], "g2":[42, 5 if common else 9]})
            if common:
                self.assertEqual(fields[0]["_gmsh_status"], "applied")
                self.assertEqual(gmsh.model.mesh.field.setNumbers.call_args.args[2], [5])
            else:
                self.assertEqual(fields[0]["_gmsh_reason"], "not_adjacent")
                self.assertEqual(fields[0]["_gmsh_status"], "skipped")
                gmsh.model.mesh.field.add.assert_not_called()
        entries[0]["size_fields"][0]["params"]["target"]["first_id"] = "missing"
        with self.assertRaisesRegex(ValueError, "first object"):
            list(resolve_local_rules(entries, shapes, 4e-9))

    def test_field_guided_point_requires_complete_measurement_provenance(self):
        origin = dict(generation_id="g", field_revision="s1", part_id="part",
                      metric="max_neighbor_angle", angle_rad=1.5, edge_length_m=3e-9)
        target = dict(kind="point", center=[1e-9, 0, 0], radius=3e-9)
        actual, = [f for f in plan(rule(field_origin=origin, target=target)) if f.get("rule_id")]
        self.assertEqual(actual["source"], "magnetization_angle")
        self.assertEqual(actual["field_origin"], origin)
        for bad in [dict(origin, angle_rad=4), dict(origin, edge_length_m=0), {}, []]:
            with self.assertRaises(ValueError):
                plan(rule(field_origin=bad, target=target))

    def test_script_keywords_are_validated_before_interpolation(self):
        from fullmag.runtime.script_builder.domains.mesh_workflow import _render_mesh_size_fields
        field = rule()
        field["params"]["not a keyword"] = 1
        with self.assertRaisesRegex(ValueError, "keyword"):
            _render_mesh_size_fields("owner", {"size_fields":[field]})

    @unittest.skipUnless(importlib.util.find_spec("gmsh") or os.getenv("FULLMAG_RUN_GMSH_TESTS"),
                         "Gmsh unavailable")
    def test_quality_box_reaches_live_gmsh_and_refines_the_ranked_centroid(self):
        import gmsh
        import numpy as np
        from collections import defaultdict
        from unittest.mock import patch
        from test_geometry_mesh_build import _payload
        from fullmag.meshing.geometry_mesh_build import build_geometry_only_mesh

        args = _payload()
        args["mesh_options"].update(per_element_quality=True)
        baseline = build_geometry_only_mesh(args)
        stats = baseline["mesh_statistics"]
        worst = stats["worst_elements_by_metric"]["gamma"][0]
        center = np.asarray(worst["centroid"])
        target = stats["global"]["edge_length"]["mean"] / 2
        owner = next((entry["geometry_name"] for entry in baseline["region_markers"]
                      if entry["marker"] == worst["marker"]), "sphere-left")
        config = rule(hmax=target, target=dict(kind="box", center=center.tolist(), size=[8*target]*3),
                      origin=dict(generation_id="baseline", element_index=worst["element_index"], metric="gamma"))
        args["mesh_options"]["per_geometry"] = [{"geometry": owner, "object_id": owner,
                                                  "size_fields": [config]}]
        recorded = defaultdict(dict)
        setter = gmsh.model.mesh.field.setNumber

        def observe(tag, key, value):
            recorded[tag][key] = value
            return setter(tag, key, value)

        with patch.object(gmsh.model.mesh.field, "setNumber", side_effect=observe):
            refined = build_geometry_only_mesh(args)
        report = refined["mesh_provenance"]["shared_domain_build_report"]
        field, = [f for f in report["size_fields_realized"] if f.get("rule_id") == "q1"]
        self.assertEqual(field["status"], "applied")
        self.assertEqual(field["measurement"]["status"], "measured")
        self.assertEqual(field["source"], "quality_threshold_refinement")
        actual = recorded[field["gmsh_field_id"]]
        self.assertGreater(actual["VIn"], 0.)
        scale = actual["VIn"] / target
        for axis, expected in zip("XYZ", center):
            self.assertAlmostEqual(actual[axis+"Min"]/scale, expected - 4*target, delta=target*1e-8)
            self.assertAlmostEqual(actual[axis+"Max"]/scale, expected + 4*target, delta=target*1e-8)

        def lengths(built):
            mesh = built["mesh"]
            xyz = np.asarray(mesh["nodes"])[np.asarray(mesh["cells"]["nodes"]).reshape(-1, 4)]
            d = abs(xyz.mean(axis=1) - center).max(axis=1)
            edges = np.linalg.norm(xyz[:, [0,0,0,1,1,2]] - xyz[:, [1,2,3,2,3,3]], axis=2)
            return [np.median(edges[mask]) for mask in (d < 4*target, d > 8*target)]

        before, far_before = lengths(baseline)
        after, far_after = lengths(refined)
        self.assertLess(after, before)
        self.assertLess(after / before, far_after / far_before)

    def test_quality_rule_is_lowered_to_a_real_gmsh_box_in_si(self):
        field, = [f for f in plan(rule()) if f.get("rule_id") == "q1"]
        self.assertEqual(field["kind"], "Box")
        p = field["params"]
        for key, nm in dict(XMin=2, XMax=18, YMin=12, YMax=28, ZMin=-5, ZMax=11, VIn=2).items():
            self.assertAlmostEqual(p[key] / 1e-9, nm)
        self.assertEqual(p["VOut"], 1e22)

    def test_frame_identity_duplicate_geometry_and_disable(self):
        fields = plan(rule(), rule(id="q2",frame="object"), rule(id="q3",enabled=False))
        by_id = {f.get("rule_id"):f for f in fields}
        self.assertAlmostEqual(by_id["q2"]["params"]["XMin"] / 1e-9, 7)
        self.assertEqual(by_id["q3"]["_gmsh_status"], "skipped")
        with self.assertRaisesRegex(ValueError, "duplicate"):
            plan(rule(), rule())

    def test_invalid_or_lost_targets_never_become_global_fields(self):
        for bad in (rule(hmax=0), rule(transition=-1), rule(frame="screen"),
                    rule(target={"kind":"region", "region_id":"lost"}),
                    rule(target={"kind":"pair","other_id":"lost"})):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                plan(bad)
        with self.assertRaisesRegex(ValueError, "minimum"):
            plan(rule(), minimum_element_size=3e-9)

    def test_inheriting_bulk_size_keeps_explicit_local_rules_in_direct_compute(self):
        from unittest.mock import Mock
        from pathlib import Path
        from fullmag.runtime.script_builder.direct_problem import _apply_mesh_workflow
        handle = Mock()
        policy = {"mode":"inherit", "size_fields":[rule()]}
        self.assertTrue(_apply_mesh_workflow(handle, policy, source_root=Path.cwd()))
        handle.size_field.assert_called_once_with("LocalRule", **rule()["params"])
        with self.assertRaisesRegex(ValueError, "FEM"):
            _apply_mesh_workflow(handle, policy, source_root=Path.cwd(), is_pure_fdm=True)

    def test_selected_layers_follow_owner_and_reject_changes_of_topology(self):
        import fullmag as fm
        from fullmag.model.geometry import Transform
        body = fm.Woodpile()
        selection = rule(frame="object", target=dict(kind="layers", state="overlap"),
                         exclude=["L0:R0/L1:R0"], overrides={"L0:R1/L1:R1": 1e-9})
        def build(body):
            obj = Transform(body, name="stack", translation=(1e-8,0,0),
                            rotation_quat=(0.,0.,2**-.5,2**-.5))
            fields = _build_field_stack([obj], default_hmax=5e-9,
                per_geometry=[{"geometry":"stack","size_fields":[selection]}])
            return {f["hit_id"]: f for f in fields if f.get("rule_id") == "q1"}
        hits = build(body)
        self.assertEqual(len(hits), 9)
        self.assertEqual(hits["L0:R0/L1:R0"]["_gmsh_status"], "skipped")
        self.assertEqual(hits["L0:R1/L1:R1"]["params"]["SizeMin"], 1e-9)
        self.assertAlmostEqual(hits["L0:R2/L1:R1"]["resolved_target"]["center"][0]/1e-9, -80)
        with self.assertRaisesRegex(ValueError, "topology changed"):
            build(fm.Woodpile(axis_spacing=21e-9))

    def test_interface_is_restricted_to_the_pair_in_both_build_paths(self):
        from fullmag.meshing._local_rules import with_interface_fields
        config = [{"interface_id":"ab","owner_a":"a","owner_b":"b",
                   "config":{"interface_hmax":"2e-9","interface_thickness":"4e-9"}}]
        policies = {"a":{"mode":"inherit","size_fields":[rule()]},"b":None}
        result = with_interface_fields(policies, config)
        self.assertEqual(len(policies["a"]["size_fields"]), 1)
        self.assertEqual(result["a"]["size_fields"][1]["params"]["target"],
                         {"kind":"pair","other_id":"b","thickness":4e-9})
        self.assertIsNone(result["b"])
        with self.assertRaisesRegex(ValueError,"owner"):
            with_interface_fields({"a":None}, config)
        with self.assertRaisesRegex(ValueError,"unsupported"):
            with_interface_fields(policies, [{**config[0], "config":{"order":2}}])

    def test_editable_dsl_roundtrip_keeps_stable_identity(self):
        import fullmag as fm
        from fullmag.runtime.script_builder import render_loaded_problem_as_script
        from pathlib import Path
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as root, fm.execution_context():
            path = Path(root) / "rules.py"
            path.write_text("""import fullmag as fm
study = fm.study("pair")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(maximum_element_size=5e-9, order=1)
study.antenna_object(fm.Box(1e-6,1e-6,90e-9),name="source",object_id="a")
study.objects.mesh.by_id("a").local_rule(name="spot",id="id1",hmax=2e-9,
    target={"kind":"ball","center":[0.,0.,0.],"radius":1e-8})
""")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            script = render_loaded_problem_as_script(loaded)
            self.assertIn(".local_rule(", script)
            path.write_text(script)
            restored = fm.load_problem_from_script(path, lightweight_assets=True)
            for problem in (loaded.problem, restored.problem):
                fields = problem.runtime_metadata["mesh_workflow"]["per_geometry"][0]["size_fields"]
                self.assertEqual(fields[0]["params"]["id"], "id1")

    def test_owner_transition_uses_body_background_even_with_coarser_air(self):
        import fullmag as fm
        body = fm.Woodpile(name="sample")
        body_rule = rule(target={"kind":"layers","state":"overlap"}, transition=10e-9)
        air_rule = rule(id="q2", target={"kind":"layers","state":"overlap","zone":"air"}, transition=10e-9)
        fields = _build_field_stack([body], default_hmax=30e-9,
            per_geometry=[{"geometry":"sample","maximum_element_size":"5e-9",
                           "size_fields":[body_rule, air_rule]}])
        for key, background in [("q1",5e-9), ("q2",30e-9)]:
            resolved = [v for v in fields if v.get("rule_id") == key]
            self.assertEqual(len(resolved), 9)
            self.assertTrue(all(v["params"]["SizeMax"] == background for v in resolved))
            self.assertTrue(all(v["params"]["Transition"] == 10e-9 for v in resolved))

    def test_generator_receives_center_and_extent_in_its_working_units(self):
        from fullmag.meshing._gmsh_fields import _configure_mesh_size_fields
        from unittest.mock import MagicMock
        gmsh = MagicMock()
        gmsh.model.mesh.field.add.return_value = 41
        config, = [f for f in plan(rule()) if f.get("rule_id") == "q1"]
        _configure_mesh_size_fields(gmsh, [config], hscale=1e6)
        gmsh.model.mesh.field.add.assert_called_once_with("Box")
        inputs = {call.args[1]: call.args[2] for call in gmsh.model.mesh.field.setNumber.call_args_list}
        self.assertAlmostEqual(inputs["XMin"], .002)
        self.assertAlmostEqual(inputs["YMax"], .028)
        self.assertAlmostEqual(inputs["VIn"], .002)
        self.assertEqual(config["_gmsh_status"], "applied")
        gmsh.model.mesh.field.setAsBackgroundMesh.assert_called_once_with(41)

    def test_implicit_contact_state_is_pinned_before_export(self):
        import fullmag as fm
        with fm.execution_context():
            study = fm.study("pin")
            study.engine("fem")
            obj = study.geometry(fm.Woodpile(), name="bars")
            obj.mesh.local_rule(id="j",name="Joints",hmax=2e-9,target={"kind":"layers"})
            field, = obj._mesh_spec.size_fields
            self.assertEqual(field["params"]["target"]["state"], "overlap")
