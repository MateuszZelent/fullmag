import unittest
from types import SimpleNamespace
import numpy as np
from fullmag import mesh_diagnostics as diag


def coupon():
    return SimpleNamespace(
        nodes=np.array([[0,0,0],[2,0,0],[0,2,0],[0,0,2],[0,0,-2]], dtype=float)*1e-9,
        elements=np.array([[0,1,2,3], [0,2,1,4]]),
        element_markers=np.array([5,0]), cell_types=["tet4","tet4"],
    )


class SectionTests(unittest.TestCase):
    def test_triangles_keep_markers_and_exact_world_coordinates(self):
        cut = diag.section_mesh(coupon(), axis=2, offset=1e-9)
        self.assertEqual(cut["markers"], [5])
        self.assertEqual(cut["lines_m"].shape, (3, 2, 3))
        self.assertTrue(np.all(cut["lines_m"][:,:,2] == 1e-9))
        self.assertEqual(len(diag.section_mesh(coupon(), axis=2, offset=0.)["markers"]), 2)
        self.assertEqual(len(diag.section_mesh(coupon(), axis=2, offset=2e-9)["markers"]), 0)

    def test_probe_separates_air_matter_and_outside(self):
        p = diag.line_probe(coupon(), start=(.25e-9,.25e-9,-2e-9), end=(.25e-9,.25e-9,2e-9))
        self.assertEqual([x["marker"] for x in p], [None,0,5,None])
        np.testing.assert_allclose([x["length_m"] * 1e9 for x in p], [.5,1.5,1.5,.5])
        self.assertEqual([x["cells"] for x in p], [0,1,1,0])
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            diag.line_probe(coupon(), start=(0,0,0), end=(1e-9,0,0))

    def test_minimum_chord_excludes_clipped_hits_and_never_promotes_a_miss(self):
        opts = dict(start=(.5e-9,.25e-9,-2e-9), end=(.5e-9,.25e-9,2e-9),
                    axis=0, span=.5e-9, count=3, marker=5)
        result = diag.minimum_chord(coupon(), **opts)
        self.assertEqual((result["measured"], result["clipped"], result["count"]), (3, 0, 3))
        best = result["best"]
        self.assertEqual((best["index"], best["cells"]), (2,1))
        np.testing.assert_allclose([best["length_m"], best["offset_m"]], [1e-9,.25e-9])
        np.testing.assert_allclose(best["start_m"], [.75e-9,.25e-9,0.], atol=1e-22)
        np.testing.assert_allclose(best["end_m"], [.75e-9,.25e-9,1e-9], atol=1e-22)
        self.assertIsNone(diag.minimum_chord(coupon(), **dict(opts, marker=9))["best"])
        air = diag.minimum_chord(coupon(), **dict(opts, marker=0))
        np.testing.assert_allclose(air["best"]["start_m"], [.75e-9,.25e-9,-1e-9])
        clipped = diag.minimum_chord(coupon(), **dict(opts, end=(.5e-9,.25e-9,.5e-9)))
        self.assertEqual(clipped, dict(measured=0, clipped=3, count=3, best=None))
        for change in (dict(marker=-1), dict(count=2), dict(count=35), dict(span=0.),
                       dict(axis=2), dict(axis=True), dict(span=np.nan)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                diag.minimum_chord(coupon(), **dict(opts, **change))

    def test_reject_unsupported_topology_and_degenerate_probe(self):
        mesh = coupon()
        with self.assertRaisesRegex(ValueError, "distinct"):
            diag.line_probe(mesh, start=(0,0,0), end=(0,0,0))
        mesh.cell_types[0] = "prism6"
        with self.assertRaisesRegex(ValueError, "Tet4"):
            diag.section_mesh(mesh, axis=1, offset=0)
