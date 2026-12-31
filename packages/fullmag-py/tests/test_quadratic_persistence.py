"""Quadratic FEM geometry survives every native topology transport."""

from __future__ import annotations

from dataclasses import replace
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
import zipfile

import numpy as np

import fullmag as fm
from fullmag.meshing._gmsh_types import MeshData
from fullmag.meshing._quadratic_mesh import QuadraticGeometry
from fullmag.meshing.persistence import (
    MeshArtifactCorruptionError,
    MeshSemanticMappingError,
    export_comsol_mesh,
    export_gmsh_mesh,
    load_mesh_artifact,
    mesh_data_from_ir,
    save_mesh_artifact,
)
from fullmag.meshing.remesh_cli import _mesh_result_payload, _topology_byte_count
from fullmag.model.problem import BackendTarget, build_geometry_assets_for_request


def _curved_pair() -> MeshData:
    """A magnetic cell and an air cell sharing a nonplanar interface."""
    nodes = np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [0, 0, -1]]) * 1.0e-9
    edges = np.array(
        [[0, 1], [0, 2], [0, 3], [0, 4], [1, 2], [1, 3], [1, 4], [2, 3], [2, 4]],
        dtype=np.uint32,
    )
    points = nodes[edges].mean(axis=1)
    points[0, 2] = -0.07e-9
    mesh = MeshData.from_legacy_tet4(
        nodes=nodes,
        elements=[[0, 1, 2, 3], [0, 2, 1, 4]],
        element_markers=[1, 0],
        boundary_faces=[
            [0, 1, 3], [1, 2, 3], [2, 0, 3],
            [0, 2, 4], [2, 1, 4], [1, 0, 4],
            [0, 2, 1],
        ],
        boundary_markers=[10] * 6 + [20],
        facet_roles=["exterior"] * 6 + ["material_interface"],
        quadratic_geometry=QuadraticGeometry(edges, points),
    )
    return replace(mesh, cell_mesh_parts=np.array(["magnetic", "far_air"]))


def _save(path: Path, mesh: MeshData) -> None:
    save_mesh_artifact(
        path,
        mesh=mesh,
        mesh_name="study_domain",
        authoring_document={},
        region_markers=[{"geometry_name": "film", "marker": 1}],
        boundary_map={"outer": 10, "interface": 20},
    )


class QuadraticPersistenceTests(unittest.TestCase):
    def setUp(self) -> None:
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.path = self.root / "film.fullmag-mesh"
        self.mesh = _curved_pair()
        self.linear = replace(self.mesh, quadratic_geometry=None)

    def _explicit_payload(self):
        return {
            "source_root": str(self.root),
            "geometry_order": "quadratic",
            "geometries": [{"kind": "sphere", "name": "sample", "radius": 1e-9}],
            "declared_universe": {"size": [4e-9, 4e-9, 4e-9]},
            "hmax": None,
            "geometry_object_ids": {"sample": "sample"},
            "shared_domain_mesh_source": {
                "kind": "explicit", "source": str(self.path),
                "region_markers": [{"geometry_name": "film", "marker": 1}],
                "marker_owners": [{
                    "table": "region_markers", "geometry_name": "film", "marker": 1,
                    "target": {"object_id": "sample"},
                }],
            },
        }

    def test_build_mesh_publishes_explicit_domain_without_meshing_or_size_targets(self):
        from fullmag.meshing.geometry_mesh_build import build_geometry_only_mesh

        _save(self.path, self.mesh)
        for path in (self.path.name, str(self.path)):
            payload = self._explicit_payload()
            payload["shared_domain_mesh_source"]["source"] = path
            result = build_geometry_only_mesh(payload)
            restored = mesh_data_from_ir(result["mesh"])
            self.assertEqual(restored.topology_fingerprint_v3(), self.mesh.topology_fingerprint_v3())
            self.assertEqual(result["region_markers"], [{"geometry_name": "sample", "marker": 1}])
            self.assertEqual(result["mesh"]["element_markers"], [1, 0])
            self.assertIn("mesh_statistics", result)
            provenance = result["mesh_provenance"]
            self.assertEqual(provenance["shared_domain_build_mode"], "explicit")
            self.assertEqual(provenance["source_sha256"], sha256(self.path.read_bytes()).hexdigest())
            self.assertEqual(provenance["resolved_geometry_order"], 2)
            self.assertNotIn(str(self.root), json.dumps(provenance))
            self.assertIsNone(provenance.get("hmax"))

    def test_build_uses_archive_region_owners_only_when_table_is_omitted(self):
        from fullmag.meshing.geometry_mesh_build import GeometryMeshBuildError, build_geometry_only_mesh

        mesh = replace(self.mesh, element_markers=np.array([1, 2], dtype=np.uint32),
                       cell_mesh_parts=np.array(["magnetic", "magnetic"]))
        save_mesh_artifact(
            self.path, mesh=mesh, mesh_name="study_domain", authoring_document={},
            region_markers=[{"geometry_name": "film", "marker": 1}],
            object_region_markers=[{"geometry_name": "Cap", "marker": 2}],
            boundary_map={"outer": 10, "interface": 20},
        )
        payload = self._explicit_payload()
        region = {"name": "Cap", "region_id": "cap-id", "enabled": True, "owner_object": "sample"}
        payload["object_regions"] = [region]
        result = build_geometry_only_mesh(payload)
        self.assertEqual(result["object_region_markers"], [{"geometry_name": "cap-id", "marker": 2}])
        for invalid in ([], [dict(region, enabled=False)], [dict(region, owner_object="other")],
                        [region, dict(region, region_id="another")]):
            payload["object_regions"] = invalid
            with self.assertRaisesRegex(GeometryMeshBuildError, "owner"):
                build_geometry_only_mesh(payload)
        payload["object_regions"] = [region]
        payload["shared_domain_mesh_source"]["object_region_markers"] = []
        with self.assertRaisesRegex(GeometryMeshBuildError, "markers"):
            build_geometry_only_mesh(payload)

    def test_explicit_domain_rejects_mismatch_and_out_of_scope_paths_without_regeneration(self):
        from fullmag.meshing.geometry_mesh_build import GeometryMeshBuildError, build_geometry_only_mesh

        _save(self.path, self.mesh)
        for case, message in [
            ("order", "geometry_order"), ("owner", "owner"), ("markers", "markers"),
            ("outside", "root"), ("missing", "unavailable"), ("checksum", "SHA256"),
        ]:
            with self.subTest(case=case):
                payload = self._explicit_payload()
                source = payload["shared_domain_mesh_source"]
                if case == "order":
                    payload["geometry_order"] = "linear"
                elif case == "owner":
                    source["marker_owners"][0]["target"]["object_id"] = "unknown"
                elif case == "markers":
                    source["region_markers"][0]["marker"] = 2
                    source["marker_owners"][0]["marker"] = 2
                elif case == "outside":
                    payload["source_root"] = str(self.root / "subdirectory")
                elif case == "missing":
                    source["source"] = "absent.fullmag-mesh"
                elif case == "checksum":
                    payload["fem_domain_mesh"] = {
                        "source": self.path.name, "sha256": "f" * 64, "build_requested": False,
                    }
                with self.assertRaisesRegex(GeometryMeshBuildError, message):
                    build_geometry_only_mesh(payload)

    def test_ir_and_native_artifact_preserve_exact_edge_points(self) -> None:
        restored = mesh_data_from_ir(self.mesh.to_ir("study_domain"))
        self.assertEqual(restored.topology_fingerprint_v3(), self.mesh.topology_fingerprint_v3())
        _save(self.path, restored)
        artifact = load_mesh_artifact(self.path)
        self.assertEqual(artifact.topology_fingerprint, self.mesh.topology_fingerprint_v3())
        self.assertNotEqual(artifact.topology_fingerprint, self.linear.topology_fingerprint_v3())
        geometry = artifact.mesh.quadratic_geometry
        np.testing.assert_array_equal(geometry.edges, self.mesh.quadratic_geometry.edges)
        np.testing.assert_array_equal(geometry.points_m, self.mesh.quadratic_geometry.points_m)
        with zipfile.ZipFile(self.path) as archive:
            with np.load(BytesIO(archive.read("topology.npz")), allow_pickle=False) as arrays:
                self.assertEqual(arrays["geometry_order"].shape, ())
                self.assertEqual(arrays["geometry_order"].dtype, np.uint8)
                self.assertEqual(arrays["geometry_order"].item(), 2)
                self.assertEqual(arrays["geometry_edges"].dtype, np.uint32)
                self.assertEqual(arrays["geometry_points_m"].dtype, np.float64)
                self.assertNotIn("points_m", str(arrays["metadata_json"]))
            self.assertNotIn(b"points_m", archive.read("manifest.json"))

    def test_missing_corrupted_or_stripped_geometry_fails_even_with_new_member_digest(self) -> None:
        _save(self.path, self.mesh)
        with zipfile.ZipFile(self.path) as archive:
            manifest = json.loads(archive.read("manifest.json"))
            with np.load(BytesIO(archive.read("topology.npz")), allow_pickle=False) as data:
                arrays = dict(data)
        names = ("geometry_order", "geometry_edges", "geometry_points_m")
        moved = arrays["geometry_points_m"].copy()
        moved[0, 2] *= 0.9
        cases = {
            "wrong_order": {"geometry_order": np.uint8(1)},
            "non_scalar_order": {"geometry_order": np.array([2], dtype=np.uint8)},
            "wrong_indices": {"geometry_edges": arrays["geometry_edges"].astype(np.int32)},
            "lost_precision": {"geometry_points_m": moved.astype(np.float32)},
            "moved": {"geometry_points_m": moved},
            "missing_both": {name: None for name in names[1:]},
            "stripped": {name: None for name in names},
            **{name: {name: None} for name in names},
        }
        for case, changes in cases.items():
            with self.subTest(case=case):
                stream = BytesIO()
                updated = {k: v for k, v in (arrays | changes).items() if v is not None}
                np.savez_compressed(stream, **updated)
                member = stream.getvalue()
                manifest["members"]["topology.npz"] = {
                    "bytes": len(member), "sha256": sha256(member).hexdigest(),
                }
                with zipfile.ZipFile(self.path, "w") as archive:
                    archive.writestr("manifest.json", json.dumps(manifest))
                    archive.writestr("topology.npz", member)
                pattern = "fingerprint" if case in {"stripped", "moved"} else "geometry"
                with self.assertRaisesRegex(MeshArtifactCorruptionError, pattern):
                    load_mesh_artifact(self.path)

    def _reply(self, mesh: MeshData, limit: int) -> dict:
        return _mesh_result_payload(
            mesh,
            mesh_name="study_domain",
            generation_mode="manual_remesh",
            mesh_provenance={},
            topology_artifact_dir=self.root,
            inline_topology_max_bytes=limit,
        )

    def test_remesh_edges_count_towards_threshold_and_travel_only_once(self) -> None:
        geometry = self.mesh.quadratic_geometry
        total = _topology_byte_count(self.linear) + geometry.edges.nbytes + geometry.points_m.nbytes
        inline = self._reply(self.mesh, total)
        self.assertNotIn("topology_artifact", inline)
        self.assertEqual(inline["quadratic_geometry"], geometry.to_ir())
        self.assertEqual(
            inline["quality_data_artifact_v2"]["topology_fingerprint"],
            self.mesh.topology_fingerprint_v3(),
        )
        external = self._reply(self.mesh, total - 1)
        self.assertNotIn("quadratic_geometry", external)
        self.assertNotIn("points_m", json.dumps(external))
        artifact = external["topology_artifact"]
        self.assertEqual(artifact["topology_nbytes"], total)
        document = json.loads(Path(artifact["path"]).read_text(encoding="utf-8"))
        self.assertEqual(document["quadratic_geometry"], geometry.to_ir())
        for payload in (inline, document):
            decoded = MeshData._from_serialized_mapping(payload)
            self.assertEqual(decoded.topology_fingerprint_v3(), self.mesh.topology_fingerprint_v3())

    def test_explicit_domain_asset_preserves_geometry_for_both_magnetization_orders(self) -> None:
        _save(self.path, self.mesh)
        for order in (1, 2):
            with self.subTest(order=order):
                assets = build_geometry_assets_for_request(
                    requested_backend=BackendTarget.FEM,
                    geometries=[],
                    discretization=fm.DiscretizationHints(fem=fm.FEM(order=order, hmax=1e-9)),
                    mesh_workflow={
                        "domain_mesh_source": str(self.path),
                        "domain_region_markers": [{"geometry_name": "film", "marker": 1}],
                    },
                )
                mesh_ir = assets["fem_domain_mesh_asset"]["mesh"]
                self.assertEqual(mesh_ir["element_markers"], [1, 0])
                self.assertEqual(mesh_ir["cells"]["mesh_parts"], ["magnetic", "far_air"])
                self.assertEqual(mesh_ir["quadratic_geometry"], self.mesh.quadratic_geometry.to_ir())

    def test_linear_mesh_retains_legacy_transport(self) -> None:
        self.assertNotIn("quadratic_geometry", self._reply(self.linear, 100000))
        _save(self.path, self.linear)
        with zipfile.ZipFile(self.path) as archive:
            with np.load(BytesIO(archive.read("topology.npz")), allow_pickle=False) as arrays:
                self.assertFalse(any(key.startswith("geometry_") for key in arrays))
        self.assertIsNone(load_mesh_artifact(self.path).mesh.quadratic_geometry)

    def test_linear_exporters_never_silently_discard_edge_points(self) -> None:
        _save(self.path, self.mesh)
        artifact = load_mesh_artifact(self.path)
        for export, suffix in ((export_gmsh_mesh, ".msh"), (export_comsol_mesh, ".mphtxt")):
            with self.subTest(suffix=suffix):
                target = self.path.with_suffix(suffix)
                target.write_bytes(b"existing mesh")
                with self.assertRaisesRegex(MeshSemanticMappingError, "quadratic geometry"):
                    export(artifact, target)
                self.assertEqual(target.read_bytes(), b"existing mesh")
                self.assertFalse(Path(f"{target}.fullmag.json").exists())
