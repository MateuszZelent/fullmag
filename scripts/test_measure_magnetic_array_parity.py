"""Regression tests for live/archive FDM layer and monitor configuration parity."""
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/analysis"))
import measure_magnetic_array_smoke as measure
from fullmag.analysis.textures.sources import _build_fdm_support_metadata


def support(layer):
    return {"object_id": "film", "discretization": "fdm", "plane": "xy", "layer_index": layer,
            "origin_m": [0., 0., -4e-9], "cell_size_m": [2e-9, 2e-9],
            "slice_coordinate_m": -2e-9, "u_axis": [1., 0., 0.], "v_axis": [0., 1., 0.],
            "normal": [0., 0., 1.], "periodic_axes": [False, False, False]}


def evidence():
    return {"monitor": {"monitor_id": "film-vortex", "object_id": "film", "stage_id": "ringdown",
                        "texture_family": "vortex", "support": {"plane": "xy", "slice_mode": "midplane"},
                        "config": {"texture_family": "vortex", "min_abs_mz": .6,
                                   "charge_threshold": .3, "max_cores": 4, "power": 6.}},
            "frames": [{"support": support(0)}, {"support": support(0)}]}


class MagneticArrayParityTests(unittest.TestCase):
    def test_archived_midplane_selects_positive_side_of_even_grid(self):
        for count, expected in ((1, 0), (2, 1), (3, 1), (4, 2)):
            with self.subTest(count=count):
                plane, layer = _build_fdm_support_metadata(
                    grid_shape_xyz=(4, 4, count), cell_size_xyz_m=(2e-9,) * 3,
                    origin_xyz_m=(0., 0., -4e-9), plane="xy", layer=None,
                    slice_coordinate_m=None, object_id="film", active_mask=None,
                    periodic_axes=(False, False), period_vectors_uv_m=(None, None),
                    roi_bounds_uv_m=None,
                )
                self.assertEqual(layer, expected)
                self.assertAlmostEqual(plane.slice_coordinate_m, -4e-9 + (expected + .5) * 2e-9, delta=1e-22)

    def test_live_layer_and_support_are_checked(self):
        ev = evidence()
        self.assertEqual(measure.evidence_layer(ev, "film"), 0)
        archived, _ = _build_fdm_support_metadata(
            grid_shape_xyz=(4, 4, 2), cell_size_xyz_m=(2e-9, 2e-9, 4e-9),
            origin_xyz_m=(0., 0., -4e-9), plane="xy", layer=0,
            slice_coordinate_m=None, object_id="film", active_mask=None,
            periodic_axes=(False, False), period_vectors_uv_m=(None, None), roi_bounds_uv_m=None,
        )
        measure.validate_evidence_support(ev, archived)
        ev["frames"][1]["support"]["layer_index"] = 1
        with self.assertRaisesRegex(ValueError, "changes FDM layer"):
            measure.evidence_layer(ev, "film")
        ev["frames"][1]["support"]["slice_coordinate_m"] = 2e-9
        with self.assertRaisesRegex(ValueError, "slice_coordinate_m"):
            measure.validate_evidence_support(ev, archived)
        with self.assertRaises(ValueError):
            measure.evidence_layer(ev, "other")

    def test_config_uses_retained_values_and_rejects_missing_or_foreign_source(self):
        ev = evidence()
        cfg, source = measure.monitor_analysis_config(ev, "film", "ringdown", None)
        self.assertEqual(source, "retained_monitor_config")
        self.assertEqual((cfg.vortex_min_abs_mn, cfg.min_local_charge, cfg.max_cores, cfg.vortex_weight_power),
                         (.6, .3, 4, 6.))
        del ev["monitor"]["config"]
        with self.assertRaisesRegex(ValueError, "monitor-source"):
            measure.monitor_analysis_config(ev, "film", "ringdown", None)
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "study.py"
            source.write_text('study.monitors.add_textures(monitor_id="film-vortex", stage_id="ringdown", '
                              'support=TextureSupportSpec(plane="xy", slice_mode="midplane", object_id="film"), '
                              'config=TextureMonitorConfig(texture_family="vortex", max_cores=4))\n')
            cfg, _ = measure.monitor_analysis_config(ev, "film", "ringdown", source)
            self.assertEqual((cfg.vortex_min_abs_mn, cfg.min_local_charge, cfg.max_cores, cfg.vortex_weight_power),
                             (.5, .25, 4, 4.))
            with self.assertRaisesRegex(ValueError, "object or stage"):
                measure.monitor_analysis_config(ev, "film", "other", source)
            ev["monitor"]["source_sha256"] = "0" * 64
            with self.assertRaisesRegex(ValueError, "script digest"):
                measure.monitor_analysis_config(ev, "film", "ringdown", source)
            del ev["monitor"]["source_sha256"]
            ev["monitor"]["config"] = {"max_cores": 10}
            with self.assertRaisesRegex(ValueError, "retained configuration"):
                measure.monitor_analysis_config(ev, "film", "ringdown", source)
            del ev["monitor"]["config"]
            source.write_text(source.read_text().replace('"film-vortex"', '"foreign"'))
            with self.assertRaisesRegex(ValueError, "matching monitor ID"):
                measure.monitor_analysis_config(ev, "film", "ringdown", source)


if __name__ == "__main__":
    unittest.main()
