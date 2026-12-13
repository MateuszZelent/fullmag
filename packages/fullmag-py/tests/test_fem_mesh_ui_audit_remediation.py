"""TDD regression tests for the 2026-12-13 FEM Mesh UI Audit backend remediation.

Covers:
- A1: object_regions local refinement, conformal markers, region order=2, reuse matching
- A2 & B1-1: study.automatic_mesh in live geometry_mesh_build + fast estimate_only on curved perforated CSG
- A3: free_tetrahedral, thin_film_tetrahedral, swept_prism (with inherited global defaults),
      swept_hex (pure hex8 + mixed hex8/pyramid5/tet4 + non-Box error)
- A4: P2 (order=2) Tet10/Tri6 extraction, canonical Fullmag node ordering, and quality statistics
- B1-5: post-optimization avg_quality == mean(sicn) and HighOrder-on-P1 handling
- B3-1 & B3-9a: per_geometry override precedence + size_preset/size_factor scaling
- B3-5: ObjectCoreRelaxation display-name aliasing and owning object_id defaulting
- B3-6: realized size_fields_realized emission for Manual Box and Edge/Corner/Interface
- B3-9b & B4-4: non-null mesh_statistics across all topologies, skewness & aspect_ratio metrics,
                and per-scope worst_elements
"""

from __future__ import annotations

import time
import unittest
from typing import Any

import numpy as np

from fullmag.meshing._gmsh_types import (
    AirboxOptions,
    MeshOptions,
    _build_mesh_statistics_report,
    _mesh_statistics_report_to_ir,
)
from fullmag.meshing._size_field_plan import (
    _mesh_options_from_runtime_metadata,
    _validate_region_mesh_policy_order,
)
from fullmag.meshing.geometry_mesh_build import (
    GeometryMeshBuildError,
    build_geometry_only_mesh,
    matches_solver_geometry_reuse,
)
from fullmag.meshing.gmsh_bridge import generate_mesh
from fullmag.model.geometry import Box
from fullmag.runtime.airbox_estimate import estimate_airbox_from_scene


def _box_geometry_ir(
    name: str,
    size: tuple[float, float, float] = (120e-9, 80e-9, 16e-9),
) -> dict[str, Any]:
    return {
        "kind": "box",
        "name": name,
        "size": [float(v) for v in size],
    }


def _sphere_geometry_ir(name: str, radius: float = 40e-9) -> dict[str, Any]:
    return {
        "kind": "sphere",
        "name": name,
        "radius": float(radius),
    }


def _perforated_hollow_sphere_scene() -> dict[str, Any]:
    """Build a SceneDocument matching mini_buckyball_csg (hollow sphere minus 6 cylinders)."""
    r_out = 80e-9
    r_in = 62e-9
    cyl_r = 20e-9
    cyl_h = 180e-9
    obj_id = "mini-buckyball-csg-test"
    return {
        "schema_version": "scene_document.v1",
        "revision": 1,
        "study": {
            "requested_backend": "fem",
            "backend": "fem",
            "requested_device": "cpu",
            "demag_enabled": True,
            "demag_method": "poisson_open",
            "exchange_enabled": True,
            "shared_domain_mesh": {
                "hmax": "18e-9",
                "order": 1,
                "optimize": "Netgen",
                "optimize_iterations": 1,
            },
            "universe_mesh": {
                "mode": "auto",
                "padding": [100e-9, 100e-9, 100e-9],
                "airbox_hmax": "70e-9",
                "airbox_grading": "geometric",
                "airbox_growth_rate": 1.4,
            },
            "automatic_mesh": {
                "airbox": {
                    "field_atol": 1000.0,
                    "field_rtol": 0.02,
                },
                "body_object_ids": [obj_id],
            },
        },
        "universe": {
            "mode": "auto",
            "padding": [100e-9, 100e-9, 100e-9],
        },
        "materials": [
            {
                "id": "mat-1",
                "name": "BuckyFerromagnet",
                "properties": {
                    "Ms": 400e3,
                    "Aex": 8e-12,
                    "alpha": 0.5,
                },
            }
        ],
        "magnetization_assets": [
            {
                "id": "mag-1",
                "name": "UniformZ",
                "kind": "uniform",
                "direction": [0.0, 0.0, 1.0],
            }
        ],
        "objects": [
            {
                "id": obj_id,
                "name": "mini_buckyball_csg",
                "role": "magnet",
                "enabled": True,
                "material_ref": "mat-1",
                "magnetization_ref": "mag-1",
                "geometry": {
                    "geometry_kind": "Difference",
                    "geometry_params": {
                        "operands": [
                            {
                                "geometry_kind": "Sphere",
                                "geometry_params": {"radius": r_out},
                            },
                            {
                                "geometry_kind": "Sphere",
                                "geometry_params": {"radius": r_in},
                            },
                            {
                                "geometry_kind": "Cylinder",
                                "geometry_params": {
                                    "radius": cyl_r,
                                    "height": cyl_h,
                                    "axis": [1.0, 0.0, 0.0],
                                },
                            },
                            {
                                "geometry_kind": "Cylinder",
                                "geometry_params": {
                                    "radius": cyl_r,
                                    "height": cyl_h,
                                    "axis": [0.0, 1.0, 0.0],
                                },
                            },
                            {
                                "geometry_kind": "Cylinder",
                                "geometry_params": {
                                    "radius": cyl_r,
                                    "height": cyl_h,
                                    "axis": [0.0, 0.0, 1.0],
                                },
                            },
                        ],
                    },
                },
            }
        ],
    }


def _simple_box_automatic_scene() -> dict[str, Any]:
    obj_id = "box-auto-1"
    return {
        "schema_version": "scene_document.v1",
        "revision": 1,
        "study": {
            "requested_backend": "fem",
            "backend": "fem",
            "requested_device": "cpu",
            "demag_enabled": True,
            "demag_method": "poisson_open",
            "exchange_enabled": True,
            "shared_domain_mesh": {
                "hmax": "15e-9",
                "order": 1,
            },
            "universe_mesh": {
                "mode": "auto",
                "padding": [60e-9, 60e-9, 60e-9],
            },
            "automatic_mesh": {
                "airbox": {
                    "field_atol": 2000.0,
                    "field_rtol": 0.05,
                },
            },
        },
        "universe": {
            "mode": "auto",
            "padding": [60e-9, 60e-9, 60e-9],
        },
        "materials": [
            {
                "id": "mat-1",
                "name": "Permalloy",
                "properties": {
                    "Ms": 800e3,
                    "Aex": 13e-12,
                    "alpha": 0.5,
                },
            }
        ],
        "magnetization_assets": [
            {
                "id": "mag-1",
                "name": "UniformX",
                "kind": "uniform",
                "direction": [1.0, 0.0, 0.0],
            }
        ],
        "objects": [
            {
                "id": obj_id,
                "name": "auto_box",
                "role": "magnet",
                "enabled": True,
                "material_ref": "mat-1",
                "magnetization_ref": "mag-1",
                "geometry": {
                    "geometry_kind": "Box",
                    "geometry_params": {"size": [60e-9, 40e-9, 20e-9]},
                },
            }
        ],
    }


def _base_payload(
    *,
    obj_id: str = "slab-1",
    size: tuple[float, float, float] = (120e-9, 80e-9, 16e-9),
    hmax: float = 16e-9,
    order: int = 1,
    mesh_options: dict[str, Any] | None = None,
    object_regions: list[dict[str, Any]] | None = None,
    universe: dict[str, Any] | None = None,
) -> dict[str, Any]:
    payload: dict[str, Any] = {
        "geometries": [_box_geometry_ir(obj_id, size=size)],
        "geometry_object_ids": {obj_id: obj_id},
        "declared_universe": universe
        or {
            "mode": "auto",
            "padding": [60e-9, 60e-9, 40e-9],
            "airbox_hmax": 50e-9,
            "airbox_grading": "geometric",
            "airbox_growth_rate": 1.5,
        },
        "hmax": hmax,
        "order": order,
        "mesh_name": "study_domain",
        "mesh_options": mesh_options if mesh_options is not None else {"per_geometry": []},
    }
    if object_regions is not None:
        payload["object_regions"] = object_regions
    return payload


class TestFemMeshUiAuditRemediation(unittest.TestCase):
    def test_geometry_mesh_build_object_regions_local_refinement_and_conformal_markers(self) -> None:
        self.assertEqual(_validate_region_mesh_policy_order("inner_core", {"order": 2}), 2)

        obj_id = "slab-1"
        base_result = build_geometry_only_mesh(_base_payload(obj_id=obj_id, hmax=16e-9))
        base_cells = len(base_result["mesh"]["cells"]["types"])

        region = {
            "region_id": "inner_core",
            "name": "inner_core",
            "owner_object": obj_id,
            "owner_geometry_name": obj_id,
            "enabled": True,
            "priority": 10,
            "realization_policy": "conformal",
            "shape": {"kind": "box", "size": [50e-9, 36e-9, 10e-9], "center": [0.0, 0.0, 0.0]},
            "frame": "object",
            "mesh_policy": {
                "maximum_element_size": 5e-9,
                "minimum_element_size": 2.5e-9,
                "transition_distance": 15e-9,
            },
        }
        reg_result = build_geometry_only_mesh(
            _base_payload(obj_id=obj_id, hmax=16e-9, object_regions=[region])
        )
        reg_cells = len(reg_result["mesh"]["cells"]["types"])
        self.assertGreater(
            reg_cells,
            base_cells,
            "Refined object_region must increase element count compared to unrefined build",
        )
        object_region_markers = reg_result.get("object_region_markers") or []
        self.assertTrue(
            any(m.get("geometry_name") == "inner_core" for m in object_region_markers),
            f"Conformal region marker missing: {object_region_markers}",
        )

        # Verify cells inside inner_core have strictly smaller mean characteristic edge than outer slab cells
        nodes = np.asarray(reg_result["mesh"]["nodes"], dtype=np.float64)
        c_nodes = np.asarray(reg_result["mesh"]["cells"]["nodes"], dtype=np.int64).reshape(-1, 4)
        markers = np.asarray(reg_result["mesh"]["element_markers"], dtype=np.int64)
        inner_marker = next(
            int(m["marker"]) for m in object_region_markers if m.get("geometry_name") == "inner_core"
        )
        owner_marker = next(
            int(m["marker"]) for m in reg_result["region_markers"] if m.get("geometry_name") == obj_id
        )
        edges_pairs = ((0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3))

        def mean_edge(mask: np.ndarray) -> float:
            sel = c_nodes[mask]
            lengths = [np.linalg.norm(nodes[sel[:, a]] - nodes[sel[:, b]], axis=1) for a, b in edges_pairs]
            return float(np.mean(np.concatenate(lengths)))

        inner_mean = mean_edge(markers == inner_marker)
        outer_mean = mean_edge(markers == owner_marker)
        self.assertLess(inner_mean, outer_mean)

        # Reuse matching respects object_regions
        payload_with_reg = _base_payload(obj_id=obj_id, hmax=16e-9, object_regions=[region])
        recipe = {
            "order": 1,
            "hmax": 16e-9,
            "mesh": None,
            "geometries": payload_with_reg["geometries"],
            "geometry_object_ids": payload_with_reg["geometry_object_ids"],
            "study_universe": payload_with_reg["declared_universe"],
            "mesh_workflow": {"mesh_options": payload_with_reg["mesh_options"], "per_geometry": []},
            "object_regions": [region],
        }
        self.assertTrue(matches_solver_geometry_reuse(payload_with_reg, [recipe]))
        recipe_no_reg = {**recipe, "object_regions": []}
        self.assertFalse(matches_solver_geometry_reuse(payload_with_reg, [recipe_no_reg]))

    def test_geometry_mesh_build_automatic_mesh_produces_automatic_mesh_operation_status(self) -> None:
        scene = _simple_box_automatic_scene()
        payload = {
            "geometries": [_box_geometry_ir("box-auto-1", size=(60e-9, 40e-9, 20e-9))],
            "geometry_object_ids": {"box-auto-1": "box-auto-1"},
            "declared_universe": {"mode": "auto"},
            "hmax": None,
            "order": 1,
            "mesh_name": "study_domain",
            "mesh_options": {"per_geometry": []},
            "automatic_mesh": scene["study"]["automatic_mesh"],
            "scene_document": scene,
        }
        result = build_geometry_only_mesh(payload)
        self.assertGreater(len(result["mesh"]["nodes"]), 0)
        statuses = result["mesh_provenance"].get("operation_statuses") or []
        auto_statuses = [s for s in statuses if isinstance(s, dict) and s.get("kind") == "automatic_mesh"]
        self.assertTrue(auto_statuses, f"Missing automatic_mesh operation status: {statuses}")
        self.assertIn(auto_statuses[0].get("status"), {"applied", "degraded"})

    def test_automatic_mesh_estimate_only_curved_csg_completes_under_budget(self) -> None:
        scene = _perforated_hollow_sphere_scene()
        t0 = time.monotonic()
        est = estimate_airbox_from_scene(scene, include_mesh_proposal=True)
        elapsed = time.monotonic() - t0
        self.assertLess(
            elapsed,
            15.0,
            f"estimate_airbox_from_scene on perforated CSG took {elapsed:.2f}s (must be <15s)",
        )
        self.assertIn("bounds_m", est)
        self.assertIn("converged", est)
        self.assertIn("mesh_proposal", est)

    def test_geometry_mesh_build_all_strategies(self) -> None:
        obj_id = "slab-1"
        # 1. thin_film_tetrahedral with grading_mode="auto"
        tf_result = build_geometry_only_mesh(
            _base_payload(
                obj_id=obj_id,
                hmax=20e-9,
                universe={
                    "mode": "auto",
                    "padding": [60e-9, 60e-9, 40e-9],
                    "airbox_hmax": 60e-9,
                    "airbox_grading": "auto",
                    "airbox_growth_rate": 1.5,
                },
                mesh_options={
                    "optimize": "Netgen",
                    "per_geometry": [
                        {
                            "geometry": obj_id,
                            "mode": "custom",
                            "mesh_strategy": "thin_film_tetrahedral",
                            "through_thickness_elements": 2,
                        }
                    ],
                },
            )
        )
        self.assertEqual(set(tf_result["mesh"]["cells"]["types"]), {"tet4"})
        self.assertEqual(
            tf_result["mesh_provenance"]["shared_domain_build_mode"],
            "single_geometry_geo_layered_box",
        )

        # 2. swept_prism with inherited global optimize="Netgen" and hmin (must NOT reject!)
        prism_result = build_geometry_only_mesh(
            _base_payload(
                obj_id=obj_id,
                hmax=24e-9,
                mesh_options={
                    "hmin": 4e-9,
                    "optimize": "Netgen",
                    "optimize_iterations": 1,
                    "per_geometry": [
                        {
                            "geometry": obj_id,
                            "mode": "custom",
                            "mesh_strategy": "swept_prism",
                            "topology": "prismatic",
                            "element_family": "prism",
                            "sweep_face_meshing": "triangular",
                            "transition_policy": "pyramid_to_tetrahedra",
                            "exact_layer_count": True,
                            "through_thickness_elements": 2,
                        }
                    ],
                },
            )
        )
        prism_families = set(prism_result["mesh"]["cells"]["types"])
        self.assertIn("prism6", prism_families)
        self.assertIsNotNone(prism_result["mesh_statistics"])

        # 3. swept_hex pure hex8
        hex_pure_result = build_geometry_only_mesh(
            _base_payload(
                obj_id=obj_id,
                hmax=24e-9,
                mesh_options={
                    "hmin": 4e-9,
                    "optimize": "Netgen",
                    "per_geometry": [
                        {
                            "geometry": obj_id,
                            "mode": "custom",
                            "mesh_strategy": "swept_hex",
                            "topology": "hexahedral",
                            "element_family": "hex",
                            "sweep_face_meshing": "quadrilateral",
                            "transition_policy": "pure_hex",
                            "exact_layer_count": True,
                            "through_thickness_elements": 2,
                        }
                    ],
                },
            )
        )
        self.assertEqual(set(hex_pure_result["mesh"]["cells"]["types"]), {"hex8"})
        self.assertEqual(set(hex_pure_result["mesh"]["facets"]["types"]), {"quad4"})
        self.assertIsNotNone(hex_pure_result["mesh_statistics"])

        # 4. swept_hex mixed hex8 + pyramid5 + tet4
        hex_mixed_result = build_geometry_only_mesh(
            _base_payload(
                obj_id=obj_id,
                hmax=24e-9,
                mesh_options={
                    "hmin": 4e-9,
                    "optimize": "Netgen",
                    "per_geometry": [
                        {
                            "geometry": obj_id,
                            "mode": "custom",
                            "mesh_strategy": "swept_hex",
                            "topology": "hexahedral",
                            "element_family": "hex",
                            "sweep_face_meshing": "quadrilateral",
                            "transition_policy": "pyramid_to_tetrahedra",
                            "exact_layer_count": True,
                            "through_thickness_elements": 2,
                        }
                    ],
                },
            )
        )
        mixed_families = set(hex_mixed_result["mesh"]["cells"]["types"])
        self.assertIn("hex8", mixed_families)
        self.assertIn("pyramid5", mixed_families)
        self.assertIn("tet4", mixed_families)
        self.assertIsNotNone(hex_mixed_result["mesh_statistics"])

        # 5. swept_hex on Sphere produces clean GeometryMeshBuildError
        sphere_payload = _base_payload(
            obj_id="sphere-1",
            hmax=20e-9,
            mesh_options={
                "per_geometry": [
                    {
                        "geometry": "sphere-1",
                        "mode": "custom",
                        "mesh_strategy": "swept_hex",
                        "through_thickness_elements": 2,
                    }
                ]
            },
        )
        sphere_payload["geometries"] = [_sphere_geometry_ir("sphere-1", radius=40e-9)]
        sphere_payload["geometry_object_ids"] = {"sphere-1": "sphere-1"}
        with self.assertRaises(GeometryMeshBuildError) as ctx:
            build_geometry_only_mesh(sphere_payload)
        self.assertIn("swept_hex", str(ctx.exception))

    def test_geometry_mesh_build_p2_order2_extracts_tet10_tri6_and_quality_statistics(self) -> None:
        p1 = build_geometry_only_mesh(_base_payload(obj_id="slab-1", hmax=24e-9, order=1))
        p2 = build_geometry_only_mesh(_base_payload(obj_id="slab-1", hmax=24e-9, order=2))

        self.assertGreater(len(p2["mesh"]["nodes"]), len(p1["mesh"]["nodes"]))
        self.assertEqual(set(p2["mesh"]["cells"]["types"]), {"tet10"})
        self.assertEqual(set(p2["mesh"]["facets"]["types"]), {"tri6"})

        # Verify canonical Fullmag tet10 mid-edge ordering:
        # 4=mid(0,1), 5=mid(1,2), 6=mid(2,0), 7=mid(0,3), 8=mid(1,3), 9=mid(2,3)
        nodes = np.asarray(p2["mesh"]["nodes"], dtype=np.float64)
        first_tet = np.asarray(p2["mesh"]["cells"]["nodes"][:10], dtype=np.int64)
        expected_pairs = [(4, 0, 1), (5, 1, 2), (6, 2, 0), (7, 0, 3), (8, 1, 3), (9, 2, 3)]
        for mid_idx, a, b in expected_pairs:
            mid_pt = nodes[first_tet[mid_idx]]
            expected_mid = 0.5 * (nodes[first_tet[a]] + nodes[first_tet[b]])
            self.assertLess(
                float(np.linalg.norm(mid_pt - expected_mid)),
                1e-11,
                f"tet10 local node {mid_idx} is not midpoint of ({a},{b})",
            )

        stats = p2["mesh_statistics"]
        self.assertIsNotNone(stats)
        glob = stats["global"]
        for metric in ("sicn", "gamma", "skewness", "aspect_ratio"):
            self.assertIsNotNone(glob.get(metric), f"Missing {metric} on P2 mesh_statistics.global")
            self.assertTrue(glob[metric]["histogram"], f"Empty histogram for {metric} on P2")

    def test_mesh_statistics_emits_skewness_and_aspect_ratio_for_tet4_mixed_and_tet10(self) -> None:
        tet4_res = build_geometry_only_mesh(_base_payload(obj_id="slab-1", hmax=24e-9, order=1))
        for metric in ("sicn", "gamma", "skewness", "aspect_ratio"):
            block = tet4_res["mesh_statistics"]["global"].get(metric)
            self.assertIsNotNone(block, f"Missing {metric} on tet4")
            self.assertIsInstance(block["min"], float)
            self.assertIsInstance(block["max"], float)
            self.assertIsInstance(block["mean"], float)
            self.assertIsInstance(block["p05"], float)
            self.assertGreater(len(block["histogram"]), 0)

    def test_gmsh_extraction_avg_quality_updates_after_netgen_optimization(self) -> None:
        box = Box(size=(100e-9, 60e-9, 20e-9))
        airbox = AirboxOptions(padding_factor=2.5, maximum_element_size=40e-9)
        unopt = generate_mesh(
            box,
            hmax=18e-9,
            airbox=airbox,
            options=MeshOptions(optimize=None, compute_quality=True, per_element_quality=True),
        )
        opt = generate_mesh(
            box,
            hmax=18e-9,
            airbox=airbox,
            options=MeshOptions(optimize="Netgen", optimize_iters=2, compute_quality=True, per_element_quality=True),
        )
        assert unopt.quality is not None and unopt.quality.element_sicn is not None
        assert opt.quality is not None and opt.quality.element_sicn is not None
        self.assertAlmostEqual(
            unopt.quality.avg_quality,
            float(np.mean(unopt.quality.element_sicn)),
            places=6,
        )
        self.assertAlmostEqual(
            opt.quality.avg_quality,
            float(np.mean(opt.quality.element_sicn)),
            places=6,
        )
        self.assertNotAlmostEqual(unopt.quality.avg_quality, opt.quality.avg_quality, places=5)

    def test_per_geometry_size_preset_factor_and_optimizer_override_shared_domain_defaults(self) -> None:
        obj_id = "slab-1"
        coarse = build_geometry_only_mesh(
            _base_payload(
                obj_id=obj_id,
                hmax=20e-9,
                mesh_options={
                    "hmax": 20e-9,
                    "curvature_factor": 0.6,
                    "growth_rate": 1.6,
                    "optimize": "Netgen",
                    "optimize_iterations": 1,
                    "per_geometry": [
                        {
                            "geometry": obj_id,
                            "mode": "custom",
                            "size_preset": "coarse",
                            "size_factor": 1.2,
                        }
                    ],
                },
            )
        )
        fine = build_geometry_only_mesh(
            _base_payload(
                obj_id=obj_id,
                hmax=20e-9,
                mesh_options={
                    "hmax": 20e-9,
                    "curvature_factor": 0.6,
                    "growth_rate": 1.6,
                    "optimize": "Netgen",
                    "optimize_iterations": 1,
                    "per_geometry": [
                        {
                            "geometry": obj_id,
                            "mode": "custom",
                            "size_preset": "fine",
                            "size_factor": 0.9,
                            "size_from_curvature": 10,
                        }
                    ],
                },
            )
        )
        self.assertGreater(
            len(fine["mesh"]["cells"]["types"]),
            len(coarse["mesh"]["cells"]["types"]),
            "per_geometry Fine (0.9) must refine more than Coarse (1.2) even with global hmax",
        )

        # Verify object-level optimize & optimize_iterations override global Netgen/1
        opts = _mesh_options_from_runtime_metadata(
            {
                "mesh_options": {
                    "optimize": "Netgen",
                    "optimize_iterations": 1,
                    "curvature_factor": 0.6,
                    "growth_rate": 1.6,
                },
                "per_geometry": [
                    {
                        "geometry": obj_id,
                        "mode": "custom",
                        "optimize": "Relocate3D",
                        "optimize_iterations": 3,
                        "curvature_factor": 0.3,
                        "growth_rate": 1.25,
                    }
                ],
            },
            geometries=[Box(size=(120e-9, 80e-9, 16e-9), name=obj_id)],
            default_hmax=20e-9,
        )
        self.assertEqual(opts.optimize, "Relocate3D")
        self.assertEqual(opts.optimize_iters, 3)
        self.assertAlmostEqual(opts.curvature_factor, 0.3)
        self.assertAlmostEqual(opts.growth_rate, 1.25)

    def test_geometry_mesh_build_publishes_realized_size_fields_for_manual_box_and_edge_corner(self) -> None:
        obj_id = "slab-1"
        res = build_geometry_only_mesh(
            _base_payload(
                obj_id=obj_id,
                hmax=20e-9,
                mesh_options={
                    "per_geometry": [
                        {
                            "geometry": obj_id,
                            "mode": "custom",
                            "edge_maximum_element_size": 7e-9,
                            "edge_thickness": 8e-9,
                            "corner_maximum_element_size": 6e-9,
                            "corner_extent": 10e-9,
                            "size_fields": [
                                {
                                    "kind": "Box",
                                    "params": {
                                        "VIn": 6e-9,
                                        "VOut": 20e-9,
                                        "XMin": -30e-9,
                                        "XMax": 30e-9,
                                        "YMin": -20e-9,
                                        "YMax": 20e-9,
                                        "ZMin": -8e-9,
                                        "ZMax": 8e-9,
                                    },
                                }
                            ],
                        }
                    ]
                },
            )
        )
        realized = res["mesh_provenance"].get("size_fields_realized")
        self.assertIsInstance(realized, list)
        self.assertGreater(len(realized), 0)
        kinds = {entry.get("kind") for entry in realized if isinstance(entry, dict)}
        self.assertIn("Box", kinds)

    def test_scoped_mesh_statistics_publishes_per_object_worst_elements_even_when_airbox_has_worst_global(
        self,
    ) -> None:
        res = build_geometry_only_mesh(_base_payload(obj_id="slab-1", hmax=20e-9))
        stats = res["mesh_statistics"]
        self.assertIsNotNone(stats)
        domain_scopes = [s for s in stats["scopes"] if s.get("kind") == "domain"]
        self.assertTrue(domain_scopes)
        for scope in domain_scopes:
            self.assertTrue(
                scope.get("worst_elements"),
                f"Domain scope {scope.get('id')} must publish per-scope worst_elements",
            )
            self.assertTrue(
                all(e.get("marker") == scope["marker"] for e in scope["worst_elements"]),
                "Per-scope worst_elements must belong to that scope's marker",
            )

    def test_core_relaxation_defaults_and_resolves_display_name_to_object_id(self) -> None:
        obj_id = "mini-bucky-id-123"
        res = build_geometry_only_mesh(
            _base_payload(
                obj_id=obj_id,
                hmax=22e-9,
                mesh_options={
                    "object_name_aliases": {"mini_buckyball_csg": obj_id},
                    "per_geometry": [
                        {
                            "geometry": obj_id,
                            "object_name": "mini_buckyball_csg",
                            "mode": "custom",
                            "size_fields": [
                                {
                                    "kind": "ObjectCoreRelaxation",
                                    "params": {
                                        "GeometryName": "mini_buckyball_csg",
                                        "core_maximum_element_size": 22e-9,
                                        "surface_maximum_element_size": 8e-9,
                                        "surface_distance": 12e-9,
                                        "sampling_surface": 12,
                                        "sampling_edge": 12,
                                    },
                                }
                            ],
                        }
                    ],
                },
            )
        )
        realized = res["mesh_provenance"].get("size_fields_realized") or []
        core_fields = [
            f
            for f in realized
            if isinstance(f, dict) and f.get("params", {}).get("Source") == "ObjectCoreRelaxation"
        ]
        self.assertTrue(core_fields, f"ObjectCoreRelaxation fields missing: {realized}")
        self.assertTrue(
            all(f.get("status") == "applied" for f in core_fields),
            f"ObjectCoreRelaxation fields were not applied: {core_fields}",
        )
        self.assertTrue(
            all(f.get("target") == obj_id for f in core_fields),
            f"ObjectCoreRelaxation target should resolve to canonical object_id: {core_fields}",
        )

    def test_h1_swept_prism_accepts_full_ui_serialized_per_geometry_and_explicit_sweep_direction(
        self,
    ) -> None:
        """H1: swept_prism must accept UI-serialized per_geometry defaults + explicit sweep_direction."""
        obj_id = "slab-h1"
        res = build_geometry_only_mesh(
            _base_payload(
                obj_id=obj_id,
                size=(120e-9, 80e-9, 16e-9),
                hmax=20e-9,
                mesh_options={
                    "hmax": 20e-9,
                    "hmin": 5e-9,
                    "optimize": "Netgen",
                    "optimize_iterations": 1,
                    "algorithm_2d": 6,
                    "algorithm_3d": 10,
                    "per_geometry": [
                        {
                            "geometry": obj_id,
                            "object_id": obj_id,
                            "object_name": "SlabH1",
                            "mode": "custom",
                            "mesh_strategy": "swept_prism",
                            "topology": "prismatic",
                            "element_family": "prism",
                            "sweep_face_meshing": "triangular",
                            "transition_policy": "pyramid_to_tetrahedra",
                            "through_thickness_elements": 2,
                            "through_thickness_distribution": "fixed",
                            "exact_layer_count": True,
                            "sweep_direction": "z",
                            "hmax": 20e-9,
                            "maximum_element_size": 20e-9,
                            "hmin": 5e-9,
                            "minimum_element_size": 5e-9,
                            "optimize": "Netgen",
                            "optimize_iterations": 1,
                            "size_factor": 1.0,
                            "size_preset": "normal",
                            "calibrate_for": "micromagnetics_relaxation",
                            "curvature_factor": 0.4,
                            "growth_rate": 1.3,
                            "narrow_regions": 1,
                            "source": "custom",
                        }
                    ],
                },
            )
        )
        mesh = res["mesh"]
        families = set(mesh["cells"]["types"])
        self.assertIn("prism6", families, f"Expected prism6 cells, got {families}")
        self.assertIn("pyramid5", families, f"Expected pyramid5 transition cells, got {families}")
        self.assertIn("tet4", families, f"Expected tet4 airbox cells, got {families}")
        report = res["mesh_provenance"]["shared_domain_build_report"]
        self.assertFalse(report.get("degraded"), f"swept_prism should not be degraded: {report}")

    def test_h2_p2_tet10_with_netgen_and_high_order_on_conformal_region_and_global(
        self,
    ) -> None:
        """H2: P2 (order=2) + Netgen/HighOrder must not downgrade 3D tet10->tet4 while leaving tri6."""
        obj_id = "slab-p2-h2"
        region_spec = [
            {
                "region_id": "inner_core",
                "name": "inner_core",
                "owner_object": obj_id,
                "owner_geometry_name": obj_id,
                "enabled": True,
                "priority": 10,
                "frame": "object",
                "shape": {
                    "kind": "box",
                    "center": [0.0, 0.0, 0.0],
                    "size": [40e-9, 40e-9, 16e-9],
                },
                "realization_policy": "conformal",
                "mesh_policy": {"maximum_element_size": 10e-9, "order": 2},
            }
        ]
        # Test BOTH global P2 + Netgen (no regions) AND conformal region P2 + Netgen/HighOrder/None.
        global_p2 = build_geometry_only_mesh(
            _base_payload(
                obj_id=obj_id,
                size=(100e-9, 80e-9, 16e-9),
                hmax=24e-9,
                order=2,
                mesh_options={"order": 2, "hmax": 24e-9, "optimize": "Netgen", "optimize_iterations": 1},
            )
        )
        self.assertEqual(set(global_p2["mesh"]["cells"]["types"]), {"tet10"})
        self.assertEqual(set(global_p2["mesh"]["facets"]["types"]), {"tri6"})

        for optimize_method in ("Netgen", "HighOrder", None):
            opts: dict[str, Any] = {"order": 2, "hmax": 24e-9}
            if optimize_method is not None:
                opts["optimize"] = optimize_method
                opts["optimize_iterations"] = 1
            res = build_geometry_only_mesh(
                _base_payload(
                    obj_id=obj_id,
                    size=(100e-9, 80e-9, 16e-9),
                    hmax=24e-9,
                    order=2,
                    mesh_options=opts,
                    object_regions=region_spec,
                )
            )
            mesh = res["mesh"]
            self.assertEqual(
                set(mesh["cells"]["types"]),
                {"tet10"},
                f"optimize={optimize_method!r} must yield pure tet10 cells",
            )
            self.assertEqual(
                set(mesh["facets"]["types"]),
                {"tri6"},
                f"optimize={optimize_method!r} must yield pure tri6 boundary facets",
            )
            self.assertTrue(
                res.get("object_region_markers"),
                f"optimize={optimize_method!r} must emit conformal object_region_markers",
            )
            self.assertIsNotNone(res.get("mesh_statistics"))

    def test_h3_swept_hex_reports_non_degraded_provenance_and_element_counts(self) -> None:
        """H3: swept_hex build report must not claim degraded/fallback and must emit element_counts_by_type."""
        obj_id = "slab-hex-h3"
        res = build_geometry_only_mesh(
            _base_payload(
                obj_id=obj_id,
                size=(120e-9, 80e-9, 16e-9),
                hmax=24e-9,
                mesh_options={
                    "hmax": 24e-9,
                    "optimize": "Netgen",
                    "per_geometry": [
                        {
                            "geometry": obj_id,
                            "mode": "custom",
                            "mesh_strategy": "swept_hex",
                            "topology": "hexahedral",
                            "element_family": "hex",
                            "sweep_face_meshing": "quadrilateral",
                            "transition_policy": "pyramid_to_tetrahedra",
                            "through_thickness_elements": 2,
                            "through_thickness_distribution": "fixed",
                            "exact_layer_count": True,
                            "sweep_direction": "z",
                            "hmax": 24e-9,
                        }
                    ],
                },
            )
        )
        report = res["mesh_provenance"]["shared_domain_build_report"]
        self.assertFalse(report.get("degraded"), f"swept_hex must not be marked degraded: {report}")
        self.assertEqual(report.get("build_mode"), "swept_hex_mixed_shared_domain")
        counts = report.get("element_counts_by_type") or {}
        self.assertGreater(counts.get("hex8", 0), 0, f"Expected hex8 counts: {counts}")
        self.assertGreater(counts.get("pyramid5", 0), 0, f"Expected pyramid5 counts: {counts}")
        self.assertGreater(counts.get("tet4", 0), 0, f"Expected tet4 counts: {counts}")
        for diag in report.get("thin_film_diagnostics") or []:
            warnings = diag.get("warnings") or []
            self.assertFalse(
                any("fell back to free tetrahedral" in str(w) for w in warnings),
                f"swept_hex must not emit false free-tet fallback warning: {diag}",
            )

    def test_h4_airbox_estimate_fast_on_six_hole_perforated_mini_buckyball_csg(self) -> None:
        """H4: live 6-hole hollow mini_buckyball_csg airbox estimate & proposal must finish < 15 s."""
        scene = _perforated_hollow_sphere_scene()
        scene["study"]["shared_domain_mesh"].update(
            {
                "hmax": "22e-9",
                "hmin": "6e-9",
                "curvature_factor": 0.4,
                "narrow_regions": 1,
                "optimize": "Netgen",
                "optimize_iterations": 1,
            }
        )
        scene["study"]["universe_mesh"].update(
            {
                "airbox_hmax": "60e-9",
                "padding": [60e-9, 60e-9, 60e-9],
            }
        )
        scene["universe"]["padding"] = [60e-9, 60e-9, 60e-9]

        def _patch_bucky(node: Any) -> None:
            if not isinstance(node, dict):
                return
            params = node.get("geometry_params") or {}
            kind = node.get("geometry_kind")
            if kind == "Sphere" and params.get("radius") == 62e-9:
                params["radius"] = 55e-9
            elif kind == "Cylinder":
                params["radius"] = 22e-9
                params["height"] = 192e-9
            for key in ("left", "right", "operands"):
                child = params.get(key)
                if isinstance(child, dict):
                    _patch_bucky(child)
                elif isinstance(child, list):
                    for item in child:
                        _patch_bucky(item)

        _patch_bucky(scene["objects"][0]["geometry"])

        t0 = time.perf_counter()
        est = estimate_airbox_from_scene(scene, include_mesh_proposal=False)
        elapsed_est = time.perf_counter() - t0
        self.assertTrue(est.get("converged"), f"airbox estimate failed to converge: {est}")
        self.assertLess(
            elapsed_est,
            15.0,
            f"6-hole buckyball estimate_airbox took {elapsed_est:.2f}s (limit 15s)",
        )

        scene["study"]["automatic_mesh"]["forced_body_object_ids"] = [scene["objects"][0]["id"]]
        t1 = time.perf_counter()
        prop = estimate_airbox_from_scene(scene, include_mesh_proposal=True)
        elapsed_prop = time.perf_counter() - t1
        self.assertTrue(prop.get("converged"), f"airbox proposal failed to converge: {prop}")
        self.assertIn("mesh_proposal", prop)
        self.assertLess(
            elapsed_prop,
            15.0,
            f"6-hole buckyball preview automatic mesh took {elapsed_prop:.2f}s (limit 15s)",
        )

    def test_h3_explicit_x_sweep_direction_reports_resolved_x_in_operation_status(self) -> None:
        """Verifier #99 #1: explicit sweep_direction='x' on a thin Box must report resolved_sweep_direction='x'."""
        obj_id = "slab-hex-x"
        res = build_geometry_only_mesh(
            _base_payload(
                obj_id=obj_id,
                size=(120e-9, 80e-9, 16e-9),
                hmax=24e-9,
                mesh_options={
                    "hmax": 24e-9,
                    "per_geometry": [
                        {
                            "geometry": obj_id,
                            "mode": "custom",
                            "mesh_strategy": "swept_hex",
                            "topology": "hexahedral",
                            "element_family": "hex",
                            "sweep_face_meshing": "quadrilateral",
                            "transition_policy": "pyramid_to_tetrahedra",
                            "through_thickness_elements": 2,
                            "through_thickness_distribution": "fixed",
                            "exact_layer_count": True,
                            "sweep_direction": "x",
                            "hmax": 24e-9,
                        }
                    ],
                },
            )
        )
        report = res["mesh_provenance"]["shared_domain_build_report"]
        swept_statuses = [
            s for s in report.get("operation_statuses") or [] if s.get("kind") == "swept_prism"
        ]
        self.assertTrue(swept_statuses, f"Missing swept operation status: {report}")
        details = swept_statuses[0].get("details") or {}
        self.assertEqual(details.get("requested_sweep_direction"), "x")
        self.assertEqual(details.get("resolved_sweep_direction"), "x")

    def test_h9b_3d_boundary_layer_realizes_as_graded_background_field_and_geo_selector_fallback(
        self,
    ) -> None:
        """H9b: 3D boundary layers must not crash Gmsh with 2D-only error, and GEO selectors must resolve without OCC."""
        import gmsh
        from fullmag.meshing._gmsh_selectors import resolve_entity_selectors

        # 1. End-to-end 3D shared-domain build with explicit surface selector + boundary layer.
        obj_id = "slab-bl-h9b"
        res = build_geometry_only_mesh(
            _base_payload(
                obj_id=obj_id,
                size=(100e-9, 80e-9, 20e-9),
                hmax=22e-9,
                mesh_options={
                    "hmax": 22e-9,
                    "per_geometry": [
                        {
                            "geometry": obj_id,
                            "mode": "custom",
                            "hmax": 22e-9,
                            "boundary_layer_count": 3,
                            "boundary_layer_thickness": 4e-9,
                            "boundary_layer_stretching": 1.25,
                            "boundary_layer_target_surface_selectors": [
                                {"kind": "nearest_surface_to_point", "point": [50e-9, 0.0, 0.0]}
                            ],
                        }
                    ],
                },
            )
        )
        report = res["mesh_provenance"]["shared_domain_build_report"]
        bl_statuses = [
            s for s in report.get("operation_statuses") or [] if s.get("kind") == "boundary_layer"
        ]
        self.assertTrue(bl_statuses, f"Expected boundary_layer operation status: {report}")
        self.assertEqual(bl_statuses[0].get("status"), "degraded")
        self.assertEqual(bl_statuses[0].get("actual_method"), "background_size_field")
        self.assertTrue(
            report.get("selector_resolution")
            and report["selector_resolution"][0].get("resolved_tags"),
            f"Expected resolved surface tags in selector_resolution: {report}",
        )

        # 2. Non-OCC GEO model selector fallback (where gmsh.model.occ.getClosestEntities fails).
        gmsh.initialize()
        try:
            gmsh.option.setNumber("General.Terminal", 0)
            gmsh.model.add("geo_only_selector_fallback")
            p1 = gmsh.model.geo.addPoint(0.0, 0.0, 0.0, 1.0)
            p2 = gmsh.model.geo.addPoint(10.0, 0.0, 0.0, 1.0)
            p3 = gmsh.model.geo.addPoint(10.0, 10.0, 0.0, 1.0)
            p4 = gmsh.model.geo.addPoint(0.0, 10.0, 0.0, 1.0)
            l1 = gmsh.model.geo.addLine(p1, p2)
            l2 = gmsh.model.geo.addLine(p2, p3)
            l3 = gmsh.model.geo.addLine(p3, p4)
            l4 = gmsh.model.geo.addLine(p4, p1)
            cl = gmsh.model.geo.addCurveLoop([l1, l2, l3, l4])
            s1 = gmsh.model.geo.addPlaneSurface([cl])
            gmsh.model.geo.extrude([(2, s1)], 0.0, 0.0, 5.0)
            gmsh.model.geo.synchronize()
            tags, reports = resolve_entity_selectors(
                gmsh,
                [{"kind": "nearest_surface_to_point", "point": [5.0, 5.0, 0.0]}],
                dimension=2,
                coord_scale=1.0,
            )
            self.assertEqual(tags, [s1], f"GEO fallback must select z=0 face {s1}, got {tags}")
            self.assertEqual(len(reports), 1)
            self.assertAlmostEqual(reports[0]["distances"][0], 0.0, places=6)
        finally:
            gmsh.finalize()

    def test_mo1_mo2_multi_object_mixed_topologies_gap_and_touching(self) -> None:
        """MO-1 & MO-2: multi-object heterogeneous & touching mixed topologies realize cleanly via OCC."""
        import fullmag as fm
        from fullmag.meshing.asset_pipeline import (
            realize_fem_domain_mesh_asset_from_components_with_report,
        )

        def _run_case(
            geometries: list[object],
            per_geometry: list[dict[str, object]],
            *,
            hmax: float = 24e-9,
            order: int = 1,
        ) -> tuple[object, list[dict[str, object]], object]:
            return realize_fem_domain_mesh_asset_from_components_with_report(
                geometries,
                fm.FEM(order=order, hmax=hmax),
                study_universe={
                    "mode": "manual",
                    "size": [360e-9, 220e-9, 140e-9],
                    "center": [0.0, 0.0, 0.0],
                },
                mesh_workflow={
                    "mesh_options": {
                        "hmax": hmax,
                        "optimize": "Netgen",
                        "algorithm_3d": 10,
                    },
                    "per_geometry": per_geometry,
                },
            )

        # 1. gap_hex_tet: Box A (swept_hex, 2 layers) + Box B (free_tetrahedral) separated by 20 nm
        mesh_gh, rows_gh, rep_gh = _run_case(
            [
                fm.Translate(fm.Box(size=(100e-9, 60e-9, 12e-9)), offset=(0.0, 0.0, -16e-9), name="bot_hex"),
                fm.Translate(fm.Box(size=(100e-9, 60e-9, 12e-9)), offset=(0.0, 0.0, 16e-9), name="top_tet"),
            ],
            [
                {
                    "geometry": "bot_hex",
                    "mode": "custom",
                    "mesh_strategy": "swept_hex",
                    "through_thickness_elements": 2,
                    "hmax": 24e-9,
                },
                {
                    "geometry": "top_tet",
                    "mode": "custom",
                    "mesh_strategy": "free_tetrahedral",
                    "hmax": 24e-9,
                },
            ],
        )
        self.assertEqual(rep_gh.build_mode, "conformal_occ_multi_object_mixed")
        self.assertFalse(rep_gh.degraded, f"gap_hex_tet must not degrade: {rep_gh.to_dict()}")
        mesh_gh.validate_strict(require_positive_orientation=True)
        self.assertGreater(rep_gh.element_counts_by_type.get("hex8", 0), 0)
        self.assertGreater(rep_gh.element_counts_by_type.get("pyramid5", 0), 0)
        self.assertGreater(rep_gh.element_counts_by_type.get("tet4", 0), 0)
        markers_gh = {r["geometry_name"]: r["marker"] for r in rows_gh}
        self.assertEqual(
            set(mesh_gh.cell_types[mesh_gh.element_markers == markers_gh["bot_hex"]].tolist()),
            {"hex8"},
        )
        self.assertEqual(
            set(mesh_gh.cell_types[mesh_gh.element_markers == markers_gh["top_tet"]].tolist()),
            {"tet4"},
        )

        # 2. gap_prism_tet: Box A (swept_prism, 2 layers) + Box B (free_tetrahedral) separated by 20 nm
        mesh_gp, rows_gp, rep_gp = _run_case(
            [
                fm.Translate(fm.Box(size=(100e-9, 60e-9, 12e-9)), offset=(0.0, 0.0, -16e-9), name="bot_prism"),
                fm.Translate(fm.Box(size=(100e-9, 60e-9, 12e-9)), offset=(0.0, 0.0, 16e-9), name="top_tet"),
            ],
            [
                {
                    "geometry": "bot_prism",
                    "mode": "custom",
                    "mesh_strategy": "swept_prism",
                    "through_thickness_elements": 2,
                    "hmax": 24e-9,
                },
                {
                    "geometry": "top_tet",
                    "mode": "custom",
                    "mesh_strategy": "free_tetrahedral",
                    "hmax": 24e-9,
                },
            ],
        )
        self.assertEqual(rep_gp.build_mode, "conformal_occ_multi_object_mixed")
        self.assertFalse(rep_gp.degraded, f"gap_prism_tet must not degrade: {rep_gp.to_dict()}")
        mesh_gp.validate_strict(require_positive_orientation=True)
        self.assertGreater(rep_gp.element_counts_by_type.get("prism6", 0), 0)
        self.assertGreater(rep_gp.element_counts_by_type.get("pyramid5", 0), 0)
        self.assertGreater(rep_gp.element_counts_by_type.get("tet4", 0), 0)
        markers_gp = {r["geometry_name"]: r["marker"] for r in rows_gp}
        self.assertEqual(
            set(mesh_gp.cell_types[mesh_gp.element_markers == markers_gp["bot_prism"]].tolist()),
            {"prism6"},
        )

        # 3. touching_hex_tet: bottom_fm (swept_hex, z in [-12, 0]) + top_fm (free_tetrahedral, z in [0, +12])
        mesh_th, rows_th, rep_th = _run_case(
            [
                fm.Translate(fm.Box(size=(120e-9, 60e-9, 12e-9)), offset=(0.0, 0.0, -6e-9), name="bottom_fm"),
                fm.Translate(fm.Box(size=(120e-9, 60e-9, 12e-9)), offset=(0.0, 0.0, 6e-9), name="top_fm"),
            ],
            [
                {
                    "geometry": "bottom_fm",
                    "mode": "custom",
                    "mesh_strategy": "swept_hex",
                    "through_thickness_elements": 2,
                    "hmax": 24e-9,
                },
                {
                    "geometry": "top_fm",
                    "mode": "custom",
                    "mesh_strategy": "free_tetrahedral",
                    "hmax": 24e-9,
                },
            ],
        )
        self.assertEqual(rep_th.build_mode, "conformal_occ_multi_object_mixed")
        self.assertFalse(rep_th.degraded, f"touching_hex_tet must not degrade: {rep_th.to_dict()}")
        mesh_th.validate_strict(require_positive_orientation=True)
        self.assertGreater(rep_th.element_counts_by_type.get("hex8", 0), 0)
        self.assertGreater(rep_th.element_counts_by_type.get("pyramid5", 0), 0)
        self.assertGreater(rep_th.element_counts_by_type.get("tet4", 0), 0)
        markers_th = {r["geometry_name"]: r["marker"] for r in rows_th}
        self.assertEqual(
            set(mesh_th.cell_types[mesh_th.element_markers == markers_th["bottom_fm"]].tolist()),
            {"hex8"},
        )
        self.assertIn(
            "material_interface",
            set(mesh_th.facet_roles.tolist()),
            "touching bilayer must emit material_interface facets",
        )

        # 4. touching_prism_prism: bottom_fm (swept_prism, 2 layers) + top_fm (swept_prism, 3 layers)
        mesh_tp, rows_tp, rep_tp = _run_case(
            [
                fm.Translate(fm.Box(size=(120e-9, 60e-9, 12e-9)), offset=(0.0, 0.0, -6e-9), name="bottom_fm"),
                fm.Translate(fm.Box(size=(120e-9, 60e-9, 12e-9)), offset=(0.0, 0.0, 6e-9), name="top_fm"),
            ],
            [
                {
                    "geometry": "bottom_fm",
                    "mode": "custom",
                    "mesh_strategy": "swept_prism",
                    "through_thickness_elements": 2,
                    "hmax": 24e-9,
                },
                {
                    "geometry": "top_fm",
                    "mode": "custom",
                    "mesh_strategy": "swept_prism",
                    "through_thickness_elements": 3,
                    "hmax": 24e-9,
                },
            ],
        )
        self.assertEqual(rep_tp.build_mode, "conformal_occ_multi_object_mixed")
        self.assertFalse(rep_tp.degraded, f"touching_prism_prism must not degrade: {rep_tp.to_dict()}")
        mesh_tp.validate_strict(require_positive_orientation=True)
        self.assertGreater(rep_tp.element_counts_by_type.get("prism6", 0), 0)
        self.assertGreater(rep_tp.element_counts_by_type.get("pyramid5", 0), 0)
        self.assertGreater(rep_tp.element_counts_by_type.get("tet4", 0), 0)
        markers_tp = {r["geometry_name"]: r["marker"] for r in rows_tp}
        self.assertEqual(
            set(mesh_tp.cell_types[mesh_tp.element_markers == markers_tp["bottom_fm"]].tolist()),
            {"prism6"},
        )
        self.assertEqual(
            set(mesh_tp.cell_types[mesh_tp.element_markers == markers_tp["top_fm"]].tolist()),
            {"prism6"},
        )

        # 5. P2 order=2 on swept multi-object fails cleanly before Gmsh
        with self.assertRaises(ValueError) as ctx:
            _run_case(
                [
                    fm.Translate(fm.Box(size=(100e-9, 60e-9, 12e-9)), offset=(0.0, 0.0, -16e-9), name="bot_hex"),
                    fm.Translate(fm.Box(size=(100e-9, 60e-9, 12e-9)), offset=(0.0, 0.0, 16e-9), name="top_tet"),
                ],
                [
                    {
                        "geometry": "bot_hex",
                        "mode": "custom",
                        "mesh_strategy": "swept_hex",
                        "through_thickness_elements": 2,
                    },
                    {"geometry": "top_tet", "mode": "custom", "mesh_strategy": "free_tetrahedral"},
                ],
                order=2,
            )
        self.assertIn("first-order", str(ctx.exception))

    def test_mo3_automesh_two_separated_boxes_completes_cleanly_with_delaunay(self) -> None:
        """MO-3: Automesh on 2 separated boxes (12 nm gap) must finish cleanly via conformal OCC without HXT crash or fallback."""
        scene = {
            "schema_version": "scene_document.v1",
            "revision": 1,
            "study": {
                "requested_backend": "fem",
                "backend": "fem",
                "requested_device": "cpu",
                "demag_enabled": True,
                "demag_method": "poisson_open",
                "exchange_enabled": True,
                "shared_domain_mesh": {"hmax": "12e-9", "order": 1},
                "universe_mesh": {"mode": "auto", "padding": [24e-9, 24e-9, 24e-9]},
                "automatic_mesh": {
                    "airbox": {"field_atol": 12000.0, "field_rtol": 0.20},
                    "body_object_ids": [],
                },
            },
            "universe": {"mode": "auto", "padding": [24e-9, 24e-9, 24e-9]},
            "materials": [
                {
                    "id": "mat-1",
                    "name": "Permalloy",
                    "properties": {"Ms": 400e3, "Aex": 13e-12, "alpha": 0.5},
                }
            ],
            "magnetization_assets": [
                {"id": "mag-1", "name": "UniformX", "kind": "uniform", "direction": [1.0, 0.0, 0.0]}
            ],
            "objects": [
                {
                    "id": "bot-box",
                    "name": "bottom_box",
                    "role": "magnet",
                    "enabled": True,
                    "material_ref": "mat-1",
                    "magnetization_ref": "mag-1",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": {"size": [12e-9, 10e-9, 8e-9]},
                    },
                    "transform": {"translation": [0.0, 0.0, -10e-9]},
                },
                {
                    "id": "top-box",
                    "name": "top_box",
                    "role": "magnet",
                    "enabled": True,
                    "material_ref": "mat-1",
                    "magnetization_ref": "mag-1",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": {"size": [12e-9, 10e-9, 8e-9]},
                    },
                    "transform": {"translation": [0.0, 0.0, 10e-9]},
                },
            ],
        }
        payload = {
            "geometries": [
                {
                    "kind": "translate",
                    "name": "bot-box",
                    "by": [0.0, 0.0, -10e-9],
                    "base": _box_geometry_ir("bot-box", size=(12e-9, 10e-9, 8e-9)),
                },
                {
                    "kind": "translate",
                    "name": "top-box",
                    "by": [0.0, 0.0, 10e-9],
                    "base": _box_geometry_ir("top-box", size=(12e-9, 10e-9, 8e-9)),
                },
            ],
            "geometry_object_ids": {"bot-box": "bot-box", "top-box": "top-box"},
            "declared_universe": {"mode": "auto"},
            "hmax": 12e-9,
            "order": 1,
            "mesh_name": "study_domain",
            "mesh_options": {"per_geometry": []},
            "automatic_mesh": scene["study"]["automatic_mesh"],
            "scene_document": scene,
        }
        t0 = time.monotonic()
        res = build_geometry_only_mesh(payload)
        elapsed = time.monotonic() - t0
        report = res["mesh_provenance"]["shared_domain_build_report"]
        self.assertLess(elapsed, 35.0, f"MO-3 two-box Automesh took {elapsed:.2f}s (limit 35s)")
        self.assertEqual(report.get("build_mode"), "conformal_occ")
        self.assertFalse(report.get("degraded"), f"MO-3 Automesh must not degrade: {report}")
        self.assertEqual(report.get("fallbacks_triggered"), [])
        auto_statuses = [
            s
            for s in (res["mesh_provenance"].get("operation_statuses") or [])
            if isinstance(s, dict) and s.get("kind") == "automatic_mesh"
        ]
        self.assertTrue(auto_statuses, f"Missing automatic_mesh status: {res['mesh_provenance']}")
        self.assertEqual(
            auto_statuses[0]["details"]["effective_settings"]["algorithm_3d"],
            1,
        )

        # Also verify MO-1/MO-2 end-to-end via build_geometry_only_mesh JSON wire payload (touching hex + tet).
        mixed_wire_res = build_geometry_only_mesh(
            {
                "geometries": [
                    {
                        "kind": "translate",
                        "name": "bot-hex-wire",
                        "by": [0.0, 0.0, -6e-9],
                        "base": _box_geometry_ir("bot-hex-wire", size=(120e-9, 60e-9, 12e-9)),
                    },
                    {
                        "kind": "translate",
                        "name": "top-tet-wire",
                        "by": [0.0, 0.0, 6e-9],
                        "base": _box_geometry_ir("top-tet-wire", size=(120e-9, 60e-9, 12e-9)),
                    },
                ],
                "geometry_object_ids": {
                    "bot-hex-wire": "bot-hex-wire",
                    "top-tet-wire": "top-tet-wire",
                },
                "declared_universe": {
                    "mode": "manual",
                    "size": [360e-9, 220e-9, 140e-9],
                    "center": [0.0, 0.0, 0.0],
                },
                "hmax": 24e-9,
                "order": 1,
                "mesh_name": "study_domain",
                "mesh_options": {
                    "hmax": 24e-9,
                    "optimize": "Netgen",
                    "per_geometry": [
                        {
                            "geometry": "bot-hex-wire",
                            "mode": "custom",
                            "mesh_strategy": "swept_hex",
                            "through_thickness_elements": 2,
                            "hmax": 24e-9,
                        },
                        {
                            "geometry": "top-tet-wire",
                            "mode": "custom",
                            "mesh_strategy": "free_tetrahedral",
                            "hmax": 24e-9,
                        },
                    ],
                },
            }
        )
        mixed_rep = mixed_wire_res["mesh_provenance"]["shared_domain_build_report"]
        self.assertEqual(mixed_rep.get("build_mode"), "conformal_occ_multi_object_mixed")
        self.assertFalse(mixed_rep.get("degraded"))
        self.assertGreater(mixed_rep.get("element_counts_by_type", {}).get("hex8", 0), 0)
        self.assertGreater(mixed_rep.get("element_counts_by_type", {}).get("pyramid5", 0), 0)
        self.assertGreater(mixed_rep.get("element_counts_by_type", {}).get("tet4", 0), 0)

    def test_mo5_disabled_and_inherited_regions_do_not_block_automesh(self) -> None:
        """MO-5: disabled or material-only/inherited object_regions must not block Automesh."""
        from fullmag.model.problem import _has_active_mesh_blocking_regions

        self.assertFalse(_has_active_mesh_blocking_regions(None))
        self.assertFalse(_has_active_mesh_blocking_regions([]))
        self.assertFalse(
            _has_active_mesh_blocking_regions(
                [
                    {
                        "region_id": "disabled-conformal",
                        "enabled": False,
                        "realization_policy": "conformal",
                        "mesh_policy": {"maximum_element_size": 5e-9},
                    },
                    {
                        "region_id": "material-only",
                        "enabled": True,
                        "realization_policy": "inherit",
                        "mesh_policy": None,
                    },
                ]
            )
        )
        self.assertTrue(
            _has_active_mesh_blocking_regions(
                [
                    {
                        "region_id": "active-conformal",
                        "enabled": True,
                        "realization_policy": "conformal",
                        "mesh_policy": None,
                    }
                ]
            )
        )
        self.assertTrue(
            _has_active_mesh_blocking_regions(
                [
                    {
                        "region_id": "active-mesh-policy",
                        "enabled": True,
                        "realization_policy": "inherit",
                        "mesh_policy": {"maximum_element_size": 6e-9},
                    }
                ]
            )
        )

    def test_mo11b_matches_solver_geometry_reuse_supports_automatic_mesh_and_rejects_drift(
        self,
    ) -> None:
        """MO-11b: matches_solver_geometry_reuse must qualify unchanged automatic_mesh studies and reject drift."""
        from copy import deepcopy
        from fullmag.runtime.scene_document_ir import scene_document_to_execution_config

        scene = {
            "version": "scene.v2",
            "revision": 28,
            "study": {
                "requested_backend": "fem",
                "backend": "fem",
                "requested_device": "cpu",
                "demag_enabled": True,
                "exchange_enabled": True,
                "shared_domain_mesh": {
                    "hmax": "",
                    "maximum_element_size": None,
                    "order": 1,
                    "optimize": "Netgen",
                    "optimize_iterations": 2,
                },
                "mesh_defaults": {"hmax": "", "maximum_element_size": None, "order": 1},
                "universe_mesh": {"mode": "auto", "padding": [60e-9, 60e-9, 60e-9]},
                "automatic_mesh": {
                    "airbox": {"field_atol": 3000.0, "field_rtol": 0.08, "max_dofs": 25000},
                    "body_object_ids": ["bot-box", "top-box"],
                    "forced_body_object_ids": ["bot-box"],
                },
                "stages": [
                    {
                        "kind": "relax",
                        "entrypoint_kind": "relax",
                        "algorithm": "projected_gradient_bb",
                        "max_steps": 2000,
                    }
                ],
            },
            "universe": {"mode": "auto", "padding": [60e-9, 60e-9, 60e-9]},
            "materials": [
                {
                    "id": "mat-1",
                    "name": "Permalloy",
                    "properties": {"Ms": 800e3, "Aex": 13e-12, "alpha": 0.5},
                }
            ],
            "magnetization_assets": [
                {"id": "mag-1", "name": "UniformX", "kind": "uniform", "direction": [1.0, 0.0, 0.0]}
            ],
            "objects": [
                {
                    "id": "bot-box",
                    "name": "bottom_box",
                    "role": "magnet",
                    "enabled": True,
                    "material_ref": "mat-1",
                    "magnetization_ref": "mag-1",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": {"size": [60e-9, 40e-9, 16e-9]},
                    },
                    "transform": {"translation": [0.0, 0.0, -14e-9]},
                },
                {
                    "id": "top-box",
                    "name": "top_box",
                    "role": "magnet",
                    "enabled": True,
                    "material_ref": "mat-1",
                    "magnetization_ref": "mag-1",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": {"size": [60e-9, 40e-9, 16e-9]},
                    },
                    "transform": {"translation": [0.0, 0.0, 14e-9]},
                },
            ],
        }
        cfg = scene_document_to_execution_config(
            scene,
            requested_backend="fem",
            requested_device="cpu",
            requested_precision="double",
            requested_mode="strict",
            materialize_geometry_assets=False,
        )
        prob = cfg["stages"][0]["ir"]
        rm = prob["problem_meta"]["runtime_metadata"]
        hints = prob["backend_policy"]["discretization_hints"]["fem"]
        geom_to_owner = {
            prob["regions"][0]["geometry"]: "bot-box",
            prob["regions"][1]["geometry"]: "top-box",
        }
        recipe = {
            "order": hints["order"],
            "hmax": hints["hmax"],
            "mesh": hints["mesh"],
            "geometries": prob["geometry"]["entries"],
            "geometry_object_ids": geom_to_owner,
            "object_regions": prob.get("object_regions", []),
            "study_universe": rm.get("study_universe"),
            "mesh_workflow": rm.get("mesh_workflow"),
        }
        # Payload matching Rust geometry_only_mesh_payload (including hmax=None & Rust default fields).
        payload = {
            "geometries": [
                {
                    "kind": "translate",
                    "name": "bot-box",
                    "by": [0.0, 0.0, -14e-9],
                    "base": _box_geometry_ir("bot-box", size=(60e-9, 40e-9, 16e-9)),
                },
                {
                    "kind": "translate",
                    "name": "top-box",
                    "by": [0.0, 0.0, 14e-9],
                    "base": _box_geometry_ir("top-box", size=(60e-9, 40e-9, 16e-9)),
                },
            ],
            "geometry_object_ids": {"bot-box": "bot-box", "top-box": "top-box"},
            "object_regions": [],
            "declared_universe": {"mode": "auto", "padding": [60e-9, 60e-9, 60e-9]},
            "hmax": None,
            "order": 1,
            "mesh_name": "study_domain",
            "mesh_options": {
                "optimize": "Netgen",
                "optimize_iterations": 2,
                "size_factor": 1.0,
                "size_from_curvature": 0,
                "narrow_regions": 0,
                "smoothing_steps": 1,
                "adaptive_enabled": False,
                "per_geometry": [],
                "object_name_aliases": {"bottom_box": "bot-box", "top_box": "top-box"},
            },
            "automatic_mesh": {
                "airbox": {"field_atol": 3000.0, "field_rtol": 0.08, "max_dofs": 25000, "force": False},
                "body_object_ids": ["top-box", "bot-box"],
                "forced_body_object_ids": ["bot-box"],
            },
        }
        self.assertTrue(
            matches_solver_geometry_reuse(payload, [recipe]),
            "unchanged automatic_mesh study must qualify for live CAS geometry reuse",
        )

        # Drift checks: each mutation must cleanly return False.
        drift_cases: list[tuple[str, dict[str, Any]]] = []
        p_rtol = deepcopy(payload)
        p_rtol["automatic_mesh"]["airbox"]["field_rtol"] = 0.02
        drift_cases.append(("airbox.field_rtol", p_rtol))

        p_bodies = deepcopy(payload)
        p_bodies["automatic_mesh"]["body_object_ids"] = ["bot-box"]
        drift_cases.append(("body_object_ids", p_bodies))

        p_forced = deepcopy(payload)
        p_forced["automatic_mesh"]["forced_body_object_ids"] = []
        drift_cases.append(("forced_body_object_ids", p_forced))

        p_per_geo = deepcopy(payload)
        p_per_geo["mesh_options"]["per_geometry"] = [
            {"geometry": "bot-box", "mode": "custom", "hmax": 8e-9}
        ]
        drift_cases.append(("per_geometry", p_per_geo))

        p_reg = deepcopy(payload)
        p_reg["object_regions"] = [
            {
                "region_id": "core",
                "owner_object": "bot-box",
                "enabled": True,
                "realization_policy": "conformal",
                "shape": {"kind": "box", "size": [20e-9, 20e-9, 10e-9], "center": [0.0, 0.0, 0.0]},
            }
        ]
        drift_cases.append(("object_regions", p_reg))

        for label, mutated_payload in drift_cases:
            self.assertFalse(
                matches_solver_geometry_reuse(mutated_payload, [recipe]),
                f"drift in {label} must reject automatic_mesh reuse",
            )

        # Verifier #184 real Control Room variants: optimize unset/None, auto without padding,
        # manual airbox, default airbox_shape='bbox', body_object_ids=[], and inherited object_regions.
        inherited_region = {
            "region_id": "core_graded",
            "name": "core_graded",
            "owner_object": "bot-box",
            "enabled": True,
            "priority": 0,
            "frame": "object",
            "shape": {"kind": "box", "center": [0.0, 0.0, 0.0], "size": [30e-9, 20e-9, 12e-9]},
            "realization_policy": "inherit",
            "mesh_policy": None,
        }
        variant_specs = [
            (
                "auto_no_padding_opt_none_empty_bodies_inherited_region",
                {"mode": "auto"},
                {"mode": "auto", "airbox_shape": "bbox", "airbox_grading": "auto"},
                {"airbox": {"field_atol": 3000.0, "field_rtol": 0.08}, "body_object_ids": []},
                [dict(inherited_region)],
            ),
            (
                "manual_airbox_opt_none",
                {"mode": "manual", "size": [300e-9, 200e-9, 160e-9], "center": [0.0, 0.0, 0.0]},
                {
                    "mode": "manual",
                    "size": [300e-9, 200e-9, 160e-9],
                    "center": [0.0, 0.0, 0.0],
                    "airbox_shape": "bbox",
                },
                {"airbox": {"field_atol": 3000.0, "field_rtol": 0.08}, "body_object_ids": []},
                [],
            ),
        ]
        for label, scene_univ, declared_univ, auto_cfg, regions in variant_specs:
            v_scene = deepcopy(scene)
            v_scene["study"]["shared_domain_mesh"] = {
                "hmax": "",
                "maximum_element_size": None,
                "order": 1,
            }
            v_scene["study"]["universe_mesh"] = dict(scene_univ)
            v_scene["universe"] = dict(scene_univ)
            v_scene["study"]["automatic_mesh"] = dict(auto_cfg)
            v_scene["objects"][0]["regions"] = list(regions)
            v_cfg = scene_document_to_execution_config(
                v_scene,
                requested_backend="fem",
                requested_device="cpu",
                requested_precision="double",
                requested_mode="strict",
                materialize_geometry_assets=False,
            )
            v_prob = v_cfg["stages"][0]["ir"]
            v_rm = v_prob["problem_meta"]["runtime_metadata"]
            v_hints = v_prob["backend_policy"]["discretization_hints"]["fem"]
            v_recipe = {
                "order": v_hints["order"],
                "hmax": v_hints["hmax"],
                "mesh": v_hints["mesh"],
                "geometries": v_prob["geometry"]["entries"],
                "geometry_object_ids": {
                    v_prob["regions"][0]["geometry"]: "bot-box",
                    v_prob["regions"][1]["geometry"]: "top-box",
                },
                "object_regions": v_prob.get("object_regions", []),
                "study_universe": v_rm.get("study_universe"),
                "mesh_workflow": v_rm.get("mesh_workflow"),
            }
            v_payload = deepcopy(payload)
            v_payload["declared_universe"] = dict(declared_univ)
            v_payload["automatic_mesh"] = dict(auto_cfg)
            v_payload["object_regions"] = [
                {**r, "owner_geometry_name": r["owner_object"]} for r in regions
            ]
            v_payload["mesh_options"].pop("optimize", None)
            v_payload["mesh_options"]["optimize_iterations"] = 1
            self.assertTrue(
                matches_solver_geometry_reuse(v_payload, [v_recipe]),
                f"real-scene automatic_mesh variant '{label}' must qualify for CAS reuse",
            )

    def test_mo11b_realize_automatic_domain_mesh_remaps_region_markers_to_object_ids(
        self,
    ) -> None:
        """Addendum 9d: realize_automatic_domain_mesh_from_scene must emit canonical object_ids, not lowered *_geom names."""
        from fullmag.runtime.airbox_estimate import realize_automatic_domain_mesh_from_scene

        scene = {
            "version": "scene.v2",
            "revision": 25,
            "study": {
                "requested_backend": "fem",
                "backend": "fem",
                "requested_device": "cpu",
                "demag_enabled": True,
                "exchange_enabled": True,
                "shared_domain_mesh": {
                    "hmax": 8e-9,
                    "maximum_element_size": 8e-9,
                    "order": 1,
                },
                "mesh_defaults": {
                    "hmax": 8e-9,
                    "maximum_element_size": 8e-9,
                    "order": 1,
                },
                "universe_mesh": {"mode": "auto"},
                "automatic_mesh": {
                    "airbox": {
                        "field_atol": 50000.0,
                        "field_rtol": 0.25,
                        "max_dofs": 20000,
                    },
                    "body_object_ids": [],
                },
                "stages": [],
            },
            "universe": {"mode": "auto"},
            "materials": [
                {
                    "id": "mat-1",
                    "name": "Permalloy",
                    "properties": {"Ms": 400e3, "Aex": 20e-12, "alpha": 0.5},
                }
            ],
            "magnetization_assets": [
                {
                    "id": "mag-1",
                    "name": "UniformX",
                    "kind": "uniform",
                    "direction": [1.0, 0.0, 0.0],
                }
            ],
            "objects": [
                {
                    "id": "thin-film-pad-mxmebic5",
                    "name": "thin_film_pad",
                    "role": "magnet",
                    "enabled": True,
                    "material_ref": "mat-1",
                    "magnetization_ref": "mag-1",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": {"size": [12e-9, 10e-9, 8e-9]},
                    },
                    "transform": {"translation": [0.0, 0.0, -8e-9]},
                },
                {
                    "id": "bulk-pillar-mxmedncv",
                    "name": "bulk_pillar",
                    "role": "magnet",
                    "enabled": True,
                    "material_ref": "mat-1",
                    "magnetization_ref": "mag-1",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": {"size": [10e-9, 10e-9, 8e-9]},
                    },
                    "transform": {"translation": [0.0, 0.0, 8e-9]},
                },
            ],
        }

        _mesh, region_markers, report_payload = realize_automatic_domain_mesh_from_scene(scene)
        expected_ids = {"thin-film-pad-mxmebic5", "bulk-pillar-mxmedncv"}
        emitted_names = {entry["geometry_name"] for entry in region_markers}
        self.assertEqual(
            emitted_names,
            expected_ids,
            f"region_markers must use canonical object_ids, got {region_markers!r}",
        )
        self.assertNotIn("thin_film_pad_geom", emitted_names)
        self.assertNotIn("bulk_pillar_geom", emitted_names)
        report_markers = report_payload.get("region_markers")
        if isinstance(report_markers, list) and report_markers:
            report_names = {entry["geometry_name"] for entry in report_markers}
            self.assertEqual(
                report_names,
                expected_ids,
                f"report_payload['region_markers'] must use canonical object_ids, got {report_markers!r}",
            )


if __name__ == "__main__":
    unittest.main()
