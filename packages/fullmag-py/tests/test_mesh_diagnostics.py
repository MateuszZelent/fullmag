"""Regression checks for the public local mesh evidence API."""
from __future__ import annotations

import json
import math
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest

import numpy as np

from fullmag import mesh_diagnostics as diagnostics


def _mesh():
    # Two coplanar slivers sharing a face, one inverted, and a regular isolated tet.
    nodes = np.array([
        [0., 0., 0.], [1., 0., 0.], [0., 1., 0.],
        [.1, .1, .0001], [.1, .1, -.0001],
        [4., 0., 0.], [5., 0., 0.], [4.5, math.sqrt(3) / 2, 0.],
        [4.5, 1 / math.sqrt(12), math.sqrt(2 / 3)],
    ]) * 1e-9
    return SimpleNamespace(
        nodes=nodes,
        cell_types=np.array(["tet4"] * 3),
        elements=np.array([[0, 1, 2, 3], [0, 1, 2, 4], [5, 6, 7, 8]]),
        element_markers=np.array([1, 1, 0]),
    )


def _hit(hit_id="crossing", x=0., **kwargs):
    return dict(
        rule_id="all", hit_id=hit_id, owner="geom", status="applied",
        resolved_target={"kind": "ball", "center": [x, 0., 0.], "radius": 2e-9},
        params={"SizeMin": 1e-9}, **kwargs,
    )


class MeshDiagnosticsTests(unittest.TestCase):
    def test_angle_proposal_uses_one_part_and_refuses_unmatched_undefined_or_uniform_fields(self):
        from fullmag.meshing._local_rules import validate_rule
        mesh = _mesh()
        values = np.tile([1., 0., 0.], (9, 1))
        values[1] = [-1., 0., 0.]
        values[5:] = 0.0  # Air is outside the chosen part.
        meta = dict(id="wall", marker=1, part_id="part-a", field_revision="f1",
                    generation_id="g1", field_generation_id="g1",
                    topology_hash="mesh-a", field_topology_hash="mesh-a")
        row = diagnostics.suggest_magnetization_angle(mesh, values, **meta)
        validate_rule(row)
        np.testing.assert_allclose(row["target"]["center"], [.5e-9, 0., 0.])
        self.assertEqual(row["field_origin"]["angle_rad"], math.pi)
        self.assertEqual(row["hmax"], .5e-9)
        for key in ["field_generation_id", "field_topology_hash"]:
            with self.assertRaisesRegex(ValueError, "identity"):
                diagnostics.suggest_magnetization_angle(mesh, values, **{**meta, key: "stale"})
        for value in (0., 1., math.nan):
            values[1, 0] = value
            with self.assertRaises(ValueError):
                diagnostics.suggest_magnetization_angle(mesh, values, **meta)

    def test_quality_proposal_matches_world_box_and_threshold_order(self):
        from fullmag.meshing._local_rules import validate_rule
        mesh = _mesh()
        centroid = mesh.nodes[mesh.elements[0]].mean(axis=0).tolist()
        ranking = [dict(element_index=0, centroid=centroid)]
        metrics = dict(gamma=dict(min=.07), sicn=dict(p05=.09), edge_length=dict(mean=2e-9))
        mesh.statistics_ir = lambda name: {"global": metrics, "worst_elements_by_metric":
                                           {"gamma": ranking, "sicn": ranking}}
        def proposal():
            return diagnostics.suggest_quality(mesh, id="quality", generation_id="g1")
        row = proposal()
        validate_rule(row)
        self.assertEqual(row["origin"]["metric"], "gamma")
        self.assertEqual(row["target"]["size"], [8e-9]*3)
        self.assertEqual(row["hmax"], 1e-9)
        self.assertEqual(row["frame"], "world")
        metrics["gamma"]["min"] = .08
        self.assertEqual(proposal()["origin"]["metric"], "sicn")
        ranking[0]["centroid"] = [0., 0., 0.]
        with self.assertRaisesRegex(ValueError, "centroid"):
            proposal()
        metrics["sicn"]["p05"] = .1
        self.assertIsNone(proposal())
        metrics["gamma"] = None
        with self.assertRaisesRegex(ValueError, "statistics"):
            proposal()

    def test_pair_anchor_uses_connected_clipped_interfaces_and_rejects_lost_selection(self):
        import fullmag as fm
        from fullmag.meshing._gmsh_types import MeshOptions
        from fullmag.meshing.mesh_build_report import _build_shared_domain_build_report

        mesh = _mesh()
        mesh.nodes = np.vstack([mesh.nodes[:5], mesh.nodes[:5] + [4e-9, 0., 0.]])
        mesh.elements = np.vstack([mesh.elements[:2], mesh.elements[:2] + 5])
        mesh.element_markers = np.array([1, 2, 1, 2])
        mesh.cell_types = np.array(["tet4"] * 4)
        markers = [{"geometry_name": "geom", "marker": 1}, {"geometry_name": "right", "marker": 2}]
        def build(x, radius):
            target = dict(kind="pair", other="right", center=[x, 0., 0.], radius=radius)
            field = dict(_hit("pair"), kind="LocalZone", resolved_target=target, _gmsh_status="applied")
            return _build_shared_domain_build_report(
                [fm.Box(10e-9, 10e-9, 10e-9, name=name) for name in ("geom", "right")],
                fm.FEM(order=1, hmax=1e-9), airbox=None, mesh_workflow={}, per_object_recipes=None,
                size_fields=[field], region_markers=markers, build_mode="conformal_occ",
                fallbacks_triggered=[], mesh_options=MeshOptions(), realized_mesh=mesh,
            ).size_fields_realized[0]
        for x in (0., 4e-9):
            row = build(x, 1.1e-9)
            self.assertEqual(row["pair_components"], 1)
            self.assertEqual(row["measurement"]["count"], 2)
        with self.assertRaisesRegex(ValueError, "2 components.*rebind"):
            build(2e-9, 4e-9)
        with self.assertRaisesRegex(ValueError, "0 components.*rebind"):
            build(2e-9, .25e-9)

    def test_gap_anchor_components_use_shared_faces_not_corner_contact(self):
        mesh = _mesh()
        mesh.element_markers = np.array([1, 0, 2])
        markers = [{"geometry_name": "geom", "marker": 1}, {"geometry_name": "right", "marker": 2}]
        pair = dict(_hit("pair"), resolved_target={
            "kind": "pair", "other": "right", "thickness": 5e-9, "center": [0., 0., 0.], "radius": 6e-9,
        })
        row, = diagnostics.measure_hits(mesh, [pair], region_markers=markers)
        self.assertEqual(row["pair_components"], 2)
        self.assertEqual(row["measurement"]["reason"], "ambiguous_pair_anchor")
        pair["resolved_target"]["radius"] = 1e-9
        row, = diagnostics.measure_hits(mesh, [pair], region_markers=markers)
        self.assertEqual(row["pair_components"], 1)
        self.assertEqual(row["measurement"]["count"], 2)

    def test_surface_distance_obeys_common_face_wall_owner_and_pair_gap(self):
        mesh = _mesh()
        mesh.element_markers = np.array([1, 2, 0])
        markers = [{"geometry_name": "geom", "marker": 1}, {"geometry_name": "right", "marker": 2}]
        pair = dict(_hit("pair"), resolved_target={"kind": "pair", "other": "right", "thickness": 1e-12})
        wall = dict(_hit("wall"), resolved_target={"kind": "wall", "thickness": 1e-12}, restriction="geom")
        distant = dict(_hit("distant"), resolved_target={**pair["resolved_target"],
                       "center": [4e-9, 0., 0.], "radius": 1e-9})
        rows = diagnostics.measure_hits(mesh, [pair, wall, distant], region_markers=markers)
        self.assertEqual(rows[0]["measurement"]["basis"], "shared_mesh_surface")
        self.assertEqual(rows[0]["measurement"]["count"], 2)
        self.assertEqual(rows[1]["measurement"]["basis"], "mesh_wall")
        self.assertEqual(rows[1]["measurement"]["count"], 1)
        self.assertEqual(rows[2]["measurement"]["status"], "unmeasured")
        # Move the second body across air. Only a gap rule reaching both surfaces qualifies.
        mesh.element_markers = np.array([1, 0, 2])
        wide = dict(_hit("gap"), resolved_target={**pair["resolved_target"], "thickness": 5e-9})
        rows = diagnostics.measure_hits(mesh, [pair, wide], region_markers=markers)
        self.assertEqual(rows[0]["measurement"]["status"], "unmeasured")
        self.assertEqual(rows[1]["measurement"]["basis"], "mesh_surface_gap")
        self.assertEqual(rows[1]["measurement"]["count"], 3)
        self.assertEqual(rows[1]["measurement"]["air_count"], 1)
        unbound, = diagnostics.measure_hits(mesh, [pair], region_markers=markers[:1])
        self.assertEqual(unbound["measurement"]["reason"], "unresolved_surface")

    def test_build_report_measures_local_fields_and_explicit_region_policy(self):
        import fullmag as fm
        from fullmag.meshing._gmsh_types import MeshOptions
        from fullmag.meshing.mesh_build_report import _build_shared_domain_build_report

        fields = [
            dict(_hit(), kind="LocalZone", _gmsh_status="applied"),
            dict(kind="Ball", params={"Source": "region_mesh_policy", "RegionId": "core"},
                 _gmsh_status="applied"),
        ]
        report = _build_shared_domain_build_report(
            [fm.Box(10e-9, 10e-9, 10e-9, name="geom")], fm.FEM(order=1, hmax=1e-9),
            airbox=None, mesh_workflow={}, per_object_recipes=None, size_fields=fields,
            region_markers=[{"geometry_name": "geom", "marker": 1}],
            build_mode="conformal_occ", fallbacks_triggered=[], mesh_options=MeshOptions(),
            realized_mesh=_mesh(), geometry_object_ids={"geom": "stable-id"},
            object_regions=[{"region_id": "core", "mesh_policy": {"maximum_element_size": 1e-9}}],
        )
        self.assertEqual((report.authored_regions_count, report.realized_regions_count), (1, 1))
        hit = report.to_dict()["size_fields_realized"][0]
        self.assertEqual(hit["owner_object_id"], "stable-id")
        self.assertEqual(hit["measurement"]["count"], 2)

    def test_quality_uses_signed_volume_and_face_connected_groups(self):
        rows = diagnostics.measure_hits(
            _mesh(), [_hit(), _hit("second", 4e-9), _hit("empty", 12e-9),
                      dict(_hit("excluded"), status="skipped", reason="excluded")],
            geometry_object_ids={"geom": "stable-id"},
        )
        self.assertEqual(rows[0]["owner_object_id"], "stable-id")
        self.assertEqual(rows[0]["coverage"], {
            "expected": 4, "found": 4, "excluded": 1, "applied": 3,
            "measured": 2, "unmeasured": 1, "complete": False,
        })
        stats = rows[0]["measurement"]
        self.assertAlmostEqual(stats["median_m"] / 1e-9, math.sqrt(2))
        self.assertEqual(stats["metric"], "tet4_longest_edge")
        self.assertEqual(stats["magnetic_count"], 2)
        self.assertEqual(stats["invalid_count"], 1)
        self.assertEqual(len(stats["weak_groups"]), 1)
        self.assertEqual(stats["weak_groups"][0]["count"], 2)
        self.assertEqual(stats["weak_groups"][0]["invalid_count"], 1)
        self.assertAlmostEqual(rows[1]["measurement"]["min_mean_ratio"], 1.)
        self.assertEqual(rows[1]["measurement"]["air_count"], 1)
        self.assertEqual(rows[2]["measurement"]["status"], "unmeasured")
        self.assertEqual(rows[3]["measurement"]["status"], "excluded")
        self.assertNotIn("element_markers", json.dumps(rows, allow_nan=False))

    def test_spatial_queries_obey_frame_owner_and_missing_hits(self):
        rows = diagnostics.measure_hits(
            _mesh(), [
                dict(_hit("rotated", expected_hits=4), resolved_target={
                    "kind": "box", "center": [0., 0., 0.], "size": [2e-9, 1e-8, 2e-9],
                    "rotation": [[0., -1., 0.], [1., 0., 0.], [0., 0., 1.]],
                }, restriction="__fullmag_airbox__"),
                _hit("a"), _hit("b"),
            ],
        )
        self.assertEqual(rows[0]["measurement"]["count"], 1)
        self.assertEqual(rows[0]["coverage"]["unmeasured"], 1)
        self.assertFalse(rows[0]["coverage"]["complete"])
        mixed = _mesh()
        mixed.cell_types[0] = "hex8"
        rows = diagnostics.measure_hits(mixed, [_hit()])
        self.assertEqual(rows[0]["measurement"]["reason"], "requires_tet4")
        self.assertFalse(rows[0]["coverage"]["complete"])

    def test_comparison_requires_matching_geometry_ids_and_stores_si(self):
        rows = diagnostics.measure_hits(_mesh(), [_hit()])
        def level(i, value):
            return dict(
                geometry_sha256="a" * 64, generation_id=f"g{i}", input_sha256=str(i) * 64,
                size_fields_realized=rows, observables={"exchange": value},
            )
        levels = [level(1, 1e-20), level(2, 1e-23), level(3, 0.)]
        tolerances = {"exchange": dict(atol=2e-23, rtol=.01, unit="J")}
        result = diagnostics.compare_resolutions(levels, tolerances=tolerances)
        self.assertEqual(result["schema"], "fullmag.mesh-convergence.v1")
        self.assertFalse(result["comparisons"][0]["observables"]["exchange"]["within_tolerance"])
        self.assertTrue(result["comparisons"][1]["observables"]["exchange"]["within_tolerance"])
        self.assertEqual(result["comparisons"][0]["hits"][0]["median_ratio"], 1.)
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "comparison.json"
            diagnostics.save_convergence(result, path)
            self.assertEqual(json.loads(path.read_text()), result)
            with self.assertRaises(FileExistsError):
                diagnostics.save_convergence(result, path)
        with self.assertRaisesRegex(ValueError, "geometry"):
            diagnostics.compare_resolutions([levels[0], dict(levels[1], geometry_sha256="b" * 64)])
        with self.assertRaisesRegex(ValueError, "generation"):
            diagnostics.compare_resolutions([levels[0], levels[0]])

    def test_exhaustive_coverage_and_no_element_arrays_on_256_hits(self):
        hits = [_hit(str(i), x=4e-9, expected_hits=256) for i in range(256)]
        rows = diagnostics.measure_hits(_mesh(), hits)
        self.assertEqual(rows[0]["coverage"]["measured"], 256)
        self.assertTrue(rows[0]["coverage"]["complete"])
        self.assertNotIn("nodes", json.dumps(rows))

    def test_weak_groups_require_a_face_and_signal_truncation(self):
        mesh = _mesh()
        mesh.elements[1] = [0, 2, 5, 4]  # only edge 0--2 remains shared
        groups = diagnostics.weak_clusters(mesh)
        self.assertEqual(len(groups["weak_groups"]), 2)
        self.assertFalse(groups["weak_groups_truncated"])
        limited = diagnostics.weak_clusters(mesh, max_weak_cells=1)
        self.assertTrue(limited["weak_groups_truncated"])
        self.assertEqual(limited["weak_groups"], [])
