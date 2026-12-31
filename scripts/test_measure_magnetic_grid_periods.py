"""Check that archive periods come from certified FDM cells, as in live analysis."""
import json
from pathlib import Path
import sys
import tempfile
import unittest

import numpy as np
import zarr

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/analysis"))
import measure_magnetic_array_smoke as measure


class GridPeriodTests(unittest.TestCase):
    def test_native_period_is_not_rounded_authored_extent(self):
        nx, ny = 72, 83
        dx, dy = 2e-9, 2.003335873814605e-9
        authored = (1.44e-7, 1.6627687752661222e-7)
        case = {"size_xy_m": authored, "periodic": True, "objects": {"film": None}}
        with tempfile.TemporaryDirectory() as tmp:
            store = Path(tmp) / "main.zarr"
            root = zarr.open_group(str(store), mode="w")
            stage = "stages/stage_0000_ringdown"
            data = np.tile([0., 0., 1.], nx * ny)[None, :]
            array = root.create_dataset(f"{stage}/fields/m", data=data)
            array.attrs.update(dict(
                quantity="m", dimension_order=["sample", "value"], component_count=3,
                component_order="xyz", storage_layout="aos_interleaved", location="cell",
                scope="full", time_s=[0.0], provenance={"layout": dict(
                    backend="fdm", grid_cells=[nx, ny, 1], cell_size=[dx, dy, 8e-9],
                    origin_m=[-authored[0]/2, -authored[1]/2, -4e-9],
                    magnetic_object_id="film", active_mask=None, periodic_axes=[True, True, False])}))
            (store / stage / "manifest.json").write_text(json.dumps({"stage_id": "ringdown"}))
            support = measure.open_object(store, case, "film", "ringdown").support
            self.assertEqual(support.period_vectors_uv_m, ((nx * dx, 0.), (0., ny * dy)))
            self.assertNotEqual(support.period_vectors_uv_m[1][1], authored[1])


if __name__ == "__main__":
    unittest.main()
