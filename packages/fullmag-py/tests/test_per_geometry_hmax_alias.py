"""Regression tests for per-geometry maximum_element_size / bulk_hmax resolution."""
from __future__ import annotations

import unittest

from fullmag.meshing._mesh_targets import (
    _resolve_requested_partition_hmaxs,
    resolve_object_preview_target,
    resolve_shared_domain_targets,
)
from fullmag.meshing._size_field_plan import _legacy_box_size_fields
from fullmag.model.discretization import FEM
from fullmag.model.geometry import Box


class PerGeometryHmaxAliasTests(unittest.TestCase):
    def _film_geometry(self):
        return Box(300e-9, 300e-9, 5e-9, name="py-layer-1")

    def test_shared_domain_targets_honor_per_geometry_maximum_element_size(self) -> None:
        geom = self._film_geometry()
        hints = FEM(order=1, maximum_element_size=40e-9)
        workflow = {
            "per_geometry": [
                {
                    "geometry": "py-layer-1",
                    "geometry_name": "py-layer-1",
                    "object_id": "py-layer-1",
                    "mode": "custom",
                    "maximum_element_size": "5e-9",
                    "minimum_element_size": "5e-9",
                }
            ]
        }

        airbox_hmax, per_geom = _resolve_requested_partition_hmaxs(
            [geom],
            hints,
            airbox_hmax=80e-9,
            mesh_workflow=workflow,
            per_object_recipes=None,
        )
        self.assertAlmostEqual(airbox_hmax or 0.0, 80e-9, delta=1e-12)
        self.assertAlmostEqual(per_geom["py-layer-1"] or 0.0, 5e-9, delta=1e-12)

        resolved = resolve_shared_domain_targets(
            [geom],
            hints,
            airbox_hmax=80e-9,
            mesh_workflow=workflow,
            per_object_recipes=None,
        )
        self.assertAlmostEqual(resolved.per_object["py-layer-1"].hmax or 0.0, 5e-9, delta=1e-12)
        self.assertEqual(resolved.per_object["py-layer-1"].source, "local_override")

    def test_preview_target_and_box_size_field_honor_maximum_element_size(self) -> None:
        geom = self._film_geometry()
        hints = FEM(order=1, maximum_element_size=40e-9)
        workflow = {
            "per_geometry": [
                {
                    "geometry": "py-layer-1",
                    "maximum_element_size": "5e-9",
                }
            ]
        }

        preview = resolve_object_preview_target(geom, hints, mesh_workflow=workflow)
        self.assertAlmostEqual(preview.hmax, 5e-9, delta=1e-12)
        self.assertEqual(preview.source, "workflow_override")

        fields = _legacy_box_size_fields(
            [geom],
            default_hmax=40e-9,
            per_geometry=workflow["per_geometry"],
            bounds_by_name={"py-layer-1": ((-150e-9, -150e-9, -2.5e-9), (150e-9, 150e-9, 2.5e-9))},
        )
        self.assertEqual(len(fields), 1)
        self.assertAlmostEqual(float(fields[0]["params"]["VIn"]), 5e-9, delta=1e-12)


if __name__ == "__main__":
    unittest.main()
