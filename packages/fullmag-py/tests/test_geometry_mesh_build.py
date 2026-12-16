"""Geometry-only mesh build contract consumed by the Rust API (ADR 0074)."""

from __future__ import annotations

from copy import deepcopy
import unittest

from fullmag.meshing.geometry_mesh_build import (
    GEOMETRY_MESH_BUILD_SCHEMA,
    GeometryMeshBuildError,
    _remap_report_geometry_owners,
    _sanitize_automatic_scene_document,
    build_geometry_only_mesh,
    matches_solver_geometry_reuse,
)


def _sphere(object_id: str, x: float) -> dict[str, object]:
    # Same shape as the API lowering: geometry name == object_id.
    return {
        "kind": "translate",
        "name": object_id,
        "by": [x, 0.0, 0.0],
        "base": {"kind": "sphere", "name": f"{object_id}_base", "radius": 5e-8},
    }


def _payload(**overrides: object) -> dict[str, object]:
    payload: dict[str, object] = {
        "geometries": [_sphere("sphere-left", -6e-8), _sphere("sphere-right", 6e-8)],
        "geometry_object_ids": {"sphere-left": "sphere-left", "sphere-right": "sphere-right"},
        "declared_universe": {
            "mode": "manual",
            "size": [4e-7, 2.4e-7, 2.4e-7],
            "center": [0.0, 0.0, 0.0],
            "airbox_hmax": 3e-8,
        },
        "hmax": 2e-8,
        "order": 1,
        "mesh_name": "study_domain",
        "mesh_options": {"hmin": 3e-9, "optimize": "Netgen", "compute_quality": True},
    }
    payload.update(overrides)
    return payload


class GeometryMeshBuildTests(unittest.TestCase):
    def test_two_spheres_mesh_without_physics_in_mesh_ir_layout(self) -> None:
        result = build_geometry_only_mesh(_payload())

        self.assertEqual(result["schema"], GEOMETRY_MESH_BUILD_SCHEMA)
        mesh = result["mesh"]
        self.assertEqual(mesh["mesh_name"], "study_domain")
        self.assertEqual(set(mesh["cells"]), {"types", "offsets", "nodes", "global_ordinals", "mesh_parts"})
        self.assertEqual(set(mesh["facets"]), {"types", "roles", "offsets", "nodes", "global_ordinals"})
        self.assertEqual(len(mesh["cells"]["types"]), len(mesh["element_markers"]))
        self.assertEqual(len(mesh["cells"]["offsets"]), len(mesh["cells"]["types"]) + 1)
        self.assertNotIn("cell_types", result)
        names = {entry["geometry_name"] for entry in result["region_markers"]}
        self.assertEqual(names, {"sphere-left", "sphere-right"})
        markers = set(mesh["element_markers"])
        self.assertIn(0, markers)
        self.assertTrue({entry["marker"] for entry in result["region_markers"]} <= markers)
        self.assertGreater(result["quality"]["nElements"], 0)
        self.assertEqual(result["mesh_provenance"]["hmax"], 2e-8)

    def test_requires_a_surrounding_air_domain(self) -> None:
        with self.assertRaisesRegex(GeometryMeshBuildError, "Universe size"):
            build_geometry_only_mesh(_payload(declared_universe={"mode": "auto", "padding": [0, 0, 0]}))

    def test_reuse_matches_actual_geometry_and_policy_across_stage_labels(self) -> None:
        payload = _payload()
        recipe = {
            "order": payload["order"],
            "hmax": payload["hmax"],
            "mesh": None,
            "geometries": [dict(entry, name=entry["name"] + "_geom") for entry in payload["geometries"]],
            "geometry_object_ids": {name + "_geom": owner for name, owner in payload["geometry_object_ids"].items()},
            "study_universe": payload["declared_universe"],
            "mesh_workflow": {
                "domain_mesh_mode": "generated_shared_domain_mesh",
                "mesh_options": payload["mesh_options"],
                "operations": [],
                "per_geometry": [{"geometry": "sphere-left", "mode": "inherit"}],
            },
        }
        self.assertTrue(matches_solver_geometry_reuse(payload, [recipe, deepcopy(recipe)]))
        # Build Mesh serializes ScriptBuilderPerGeometryMeshState, including
        # the form's unset text inputs. The solver exports sparse recipes.
        inherited = {
            "geometry": "sphere-left", "geometry_name": "sphere-left", "object_id": "sphere-left",
            "mode": "inherit", "build_requested": False,
            "hmax": "", "hmin": "", "maximum_element_size": "", "minimum_element_size": "",
            "curvature_factor": "", "growth_rate": "", "maximum_element_growth_rate": "",
            "narrow_region_resolution": "", "interface_hmax": "", "interface_thickness": "",
            "transition_distance": "", "edge_maximum_element_size": "", "edge_thickness": "",
            "edge_transition_distance": "", "corner_maximum_element_size": "",
            "corner_extent": "", "corner_transition_distance": "", "resolved_growth_rate": "",
        }
        built = deepcopy(payload)
        built["mesh_options"]["per_geometry"] = [inherited]
        self.assertTrue(matches_solver_geometry_reuse(built, [recipe]))
        for override in ({"hmax": "1e-8"}, {"build_requested": True}, {"build_requested": 0},
                         {"order": 2}, {"mode": "override"}, {"unknown": ""}, {"unknown": []}):
            with self.subTest(override=override):
                built["mesh_options"]["per_geometry"] = [{**inherited, **override}]
                self.assertFalse(matches_solver_geometry_reuse(built, [recipe]))


        cases = []
        changed = deepcopy(recipe)
        changed["geometries"][1]["by"][0] *= 2
        cases.append(changed)
        changed = deepcopy(recipe)
        changed["study_universe"]["airbox_hmax"] *= 2
        cases.append(changed)
        changed = deepcopy(recipe)
        changed["mesh_workflow"]["mesh_options"]["optimize"] = "Gmsh"
        cases.append(changed)
        changed = deepcopy(recipe)
        changed["mesh_workflow"]["per_geometry"] = [{"geometry": "sphere-left", "mode": "override", "hmax": 5e-9}]
        cases.append(changed)
        changed = deepcopy(recipe)
        changed["geometry_object_ids"]["sphere-left_geom"] = "another-owner"
        cases.append(changed)

        for changed in cases:
            with self.subTest(changed=changed):
                self.assertFalse(matches_solver_geometry_reuse(payload, [recipe, changed]))

    def test_requires_an_authored_maximum_element_size(self) -> None:
        with self.assertRaisesRegex(GeometryMeshBuildError, "h_max"):
            build_geometry_only_mesh(_payload(hmax=None))

    def test_reuse_rejects_automatic_mesh_recipe_against_ordinary_geometry_mesh(self) -> None:
        payload = _payload()
        recipe = {
            "order": payload["order"],
            "hmax": payload["hmax"],
            "mesh": None,
            "geometries": [dict(entry, name=entry["name"] + "_geom") for entry in payload["geometries"]],
            "geometry_object_ids": {name + "_geom": owner for name, owner in payload["geometry_object_ids"].items()},
            "study_universe": payload["declared_universe"],
            "mesh_workflow": {
                "automatic": {"airbox": {}, "body_object_ids": ["sphere-left"]},
                "domain_mesh_mode": "generated_shared_domain_mesh",
                "mesh_options": payload["mesh_options"],
                "operations": [],
                "per_geometry": [{"geometry": "sphere-left", "mode": "inherit"}],
            },
        }
        self.assertFalse(matches_solver_geometry_reuse(payload, [recipe]))

    def test_automatic_scene_builds_shared_domain_mesh_without_explicit_hmax(self) -> None:
        object_id = "new-sphere-mxos2ioz"
        automatic_scene = {
            "version": "scene.v2",
            "revision": 0,
            "universe": {
                "mode": "manual",
                "size": [8e-8, 8e-8, 1.6e-7],
                "center": [0.0, 0.0, 0.0],
                "padding": [2.5e-8, 2.5e-8, 5e-8],
            },
            "objects": [
                {
                    "id": object_id,
                    "name": "New sphere",
                    "role": "magnet",
                    "geometry": {
                        "geometry_kind": "Sphere",
                        "geometry_params": {"radius": 1.2e-8},
                    },
                    "material_ref": "mat:permalloy",
                    "magnetization_ref": "mag:uniform-x",
                }
            ],
            "materials": [
                {
                    "id": "mat:permalloy",
                    "name": "Permalloy Ni80Fe20",
                    "material_class": "magnetoelastic",
                    "properties": {
                        "Aex": 1.3e-11,
                        "Dbulk": None,
                        "Dind": None,
                        "Ms": 800000.0,
                        "alpha": 0.01,
                        "anisotropy_reference": "stress_free",
                        "density_kg_m3": 8700.0,
                        "elastic_symmetry": "isotropic",
                        "include_lattice_rotation": True,
                        "lambda_s": 1e-06,
                        "magnetoelastic_kind": "isotropic",
                        "poissons_ratio": 0.3,
                        "youngs_modulus_pa": 200000000000.0,
                    },
                }
            ],
            "magnetization_assets": [
                {
                    "id": "mag:uniform-x",
                    "kind": "preset_texture",
                    "preset_version": 2,
                    "preset_kind": "uniform",
                    "preset_params": {"direction": [1.0, 0.0, 0.0]},
                    "mapping": {
                        "space": "object",
                        "projection": "object_local",
                        "clamp_mode": "none",
                    },
                }
            ],
            "study": {
                "requested_backend": "fem",
                "requested_device": "cpu",
                "requested_precision": "double",
                "requested_mode": "strict",
                "exchange_enabled": True,
                "demag_enabled": True,
                "automatic_mesh": {
                    "airbox": {
                        "field_atol": 50000.0,
                        "field_rtol": 0.25,
                        "max_dofs": 150000,
                    },
                    "body_object_ids": [object_id],
                },
                "shared_domain_mesh_source": None,
                "fem_domain_mesh": None,
                "initial_state": None,
                "shared_domain_mesh": {
                    "hmax": "auto",
                    "growth_rate": "auto",
                    "order": 1,
                    "optimize": True,
                },
                "universe_mesh": {
                    "mode": "manual",
                    "size": [8e-8, 8e-8, 1.6e-7],
                    "center": [0.0, 0.0, 0.0],
                    "padding": [2.5e-8, 2.5e-8, 5e-8],
                },
            },
        }
        payload = _payload(
            geometries=[{"kind": "sphere", "name": object_id, "radius": 1.2e-8}],
            geometry_object_ids={object_id: object_id},
            declared_universe=automatic_scene["universe"],
            hmax=None,
            mesh_options={"hmax": "auto", "growth_rate": "auto"},
            automatic_scene=automatic_scene,
        )

        result = build_geometry_only_mesh(payload)

        self.assertEqual(result["schema"], GEOMETRY_MESH_BUILD_SCHEMA)
        self.assertEqual(
            result["region_markers"],
            [{"geometry_name": object_id, "marker": 1}],
        )
        provenance = result["mesh_provenance"]
        self.assertGreater(provenance["hmax"], 0.0)
        self.assertIn(object_id, provenance["effective_per_object_targets"])
        report = provenance["shared_domain_build_report"]
        self.assertIn(object_id, report["effective_per_object_targets"])
        self.assertEqual(
            report["region_markers"],
            [{"geometry_name": object_id, "marker": 1}],
        )
        auto_status = next(
            (op for op in report["operation_statuses"] if op["kind"] == "automatic_mesh"),
            None,
        )
        self.assertIsNotNone(auto_status)
        details = auto_status["details"]
        self.assertIn(details["status"], {"measured", "tolerance_unmet"})
        settings = details["effective_settings"]
        self.assertEqual(settings["optimize"], "Relocate3D")
        self.assertGreater(settings["airbox"]["airbox_hmax"], 0.0)
        self.assertNotEqual(provenance["mesh_options"].get("growth_rate"), "auto")
        self.assertGreater(
            settings["bodies"][object_id]["maximum_element_size"],
            0.0,
        )

    def test_automatic_scene_reports_user_facing_error_when_material_missing(self) -> None:
        object_id = "new-sphere-mxos2ioz"
        incomplete_scene = {
            "version": "scene.v2",
            "objects": [
                {
                    "id": object_id,
                    "name": "New sphere",
                    "role": "magnet",
                    "geometry": {
                        "geometry_kind": "Sphere",
                        "geometry_params": {"radius": 5e-8},
                    },
                    "material_ref": "",
                }
            ],
            "study": {
                "requested_backend": "fem",
                "automatic_mesh": {"airbox": {}, "body_object_ids": [object_id]},
            },
        }
        payload = _payload(
            geometries=[{"kind": "sphere", "name": object_id, "radius": 5e-8}],
            geometry_object_ids={object_id: object_id},
            hmax=None,
            mesh_options={},
            automatic_scene=incomplete_scene,
        )
        with self.assertRaisesRegex(GeometryMeshBuildError, "Assign a magnetic material"):
            build_geometry_only_mesh(payload)

    def test_sanitize_automatic_scene_omits_null_optional_fields(self) -> None:
        raw_scene = {
            "version": "scene.v2",
            "universe": None,
            "objects": [
                {
                    "id": "sphere-1",
                    "name": "Sphere",
                    "object_mesh": None,
                    "mesh_override": None,
                    "region_name": None,
                }
            ],
            "study": {
                "requested_backend": "fem",
                "automatic_mesh": {"airbox": {}},
                "shared_domain_mesh_source": None,
                "fem_domain_mesh": None,
                "initial_state": None,
                "demag_realization": None,
                "pbc": None,
            },
        }
        cleaned = _sanitize_automatic_scene_document(raw_scene)
        self.assertNotIn("universe", cleaned)
        self.assertNotIn("object_mesh", cleaned["objects"][0])
        self.assertNotIn("mesh_override", cleaned["objects"][0])
        self.assertNotIn("region_name", cleaned["objects"][0])
        self.assertNotIn("shared_domain_mesh_source", cleaned["study"])
        self.assertNotIn("fem_domain_mesh", cleaned["study"])
        self.assertNotIn("initial_state", cleaned["study"])
        self.assertNotIn("demag_realization", cleaned["study"])
        self.assertIn("pbc", cleaned["study"])
        self.assertIsNone(cleaned["study"]["pbc"])

    def test_validation_rejects_nonfinite_hmax_zero_aex_and_missing_magnetization_ref(self) -> None:
        with self.assertRaisesRegex(GeometryMeshBuildError, "maximum element size"):
            build_geometry_only_mesh(_payload(hmax=float("inf")))

        object_id = "sphere-1"
        base_scene = {
            "version": "scene.v2",
            "objects": [
                {
                    "id": object_id,
                    "name": "Sphere",
                    "role": "magnet",
                    "geometry": {"geometry_kind": "Sphere", "geometry_params": {"radius": 1.2e-8}},
                    "material_ref": "mat:bad",
                }
            ],
            "materials": [
                {
                    "id": "mat:bad",
                    "name": "ZeroAex",
                    "material_class": "ferromagnet",
                    "properties": {"Ms": 800000.0, "Aex": 0.0, "alpha": 0.01},
                }
            ],
            "study": {
                "requested_backend": "fem",
                "automatic_mesh": {"airbox": {}, "body_object_ids": [object_id]},
                "initial_state": {"kind": "uniform", "direction": [1.0, 0.0, 0.0]},
            },
        }
        with self.assertRaisesRegex(GeometryMeshBuildError, "positive Ms and Aex"):
            build_geometry_only_mesh(
                _payload(
                    geometries=[{"kind": "sphere", "name": object_id, "radius": 1.2e-8}],
                    geometry_object_ids={object_id: object_id},
                    hmax=None,
                    automatic_scene=base_scene,
                )
            )

        base_scene["materials"][0]["properties"]["Aex"] = 1.3e-11
        with self.assertRaisesRegex(GeometryMeshBuildError, "Assign an initial magnetization"):
            build_geometry_only_mesh(
                _payload(
                    geometries=[{"kind": "sphere", "name": object_id, "radius": 1.2e-8}],
                    geometry_object_ids={object_id: object_id},
                    hmax=None,
                    automatic_scene=base_scene,
                )
            )

    def test_remap_report_geometry_owners_updates_object_region_markers(self) -> None:
        markers, report = _remap_report_geometry_owners(
            [{"geometry_name": "Sphere_geom", "marker": 1}],
            {
                "region_markers": [{"geometry_name": "Sphere_geom", "marker": 1}],
                "object_region_markers": [
                    {"geometry_name": "Sphere_geom", "owner_geometry": "Sphere_geom", "marker": 2}
                ],
                "effective_per_object_targets": {"Sphere_geom": {"hmax": 5e-9}},
            },
            {"Sphere_geom": "obj-sphere-1"},
        )
        self.assertEqual(markers, [{"geometry_name": "obj-sphere-1", "marker": 1}])
        self.assertEqual(
            report["object_region_markers"],
            [{"geometry_name": "obj-sphere-1", "owner_geometry": "obj-sphere-1", "marker": 2}],
        )
        self.assertIn("obj-sphere-1", report["effective_per_object_targets"])


if __name__ == "__main__":
    unittest.main()
