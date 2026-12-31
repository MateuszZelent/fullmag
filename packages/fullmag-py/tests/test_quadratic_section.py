"""Cross-sections of an analytic non-affine, conforming two-material mesh."""
from itertools import combinations
from types import SimpleNamespace
import unittest

import numpy as np

from fullmag import mesh_diagnostics as diag
from fullmag.meshing._quadratic_mesh import QuadraticGeometry


def pair(scale=1e-9, move=.4):
    # z' = z - move*x*(2-x-y-|z|). The exterior faces z=±(2-x-y) stay fixed.
    v = np.array([[0, 0, 0], [2, 0, 0], [0, 2, 0], [0, 0, 2], [0, 0, -2]], dtype=float)
    c = np.array([[0, 1, 2, 3], [0, 2, 1, 4]])
    e = np.array(sorted({p for cell in c for p in combinations(sorted(cell), 2)}))
    m = v[e].mean(axis=1)
    m[0, 2] = -move
    return SimpleNamespace(nodes=v*scale, elements=c, cell_types=["tet4"]*2,
                           element_markers=np.asarray([5, 0]), quadratic_geometry=QuadraticGeometry(e, m*scale))


class QuadraticSectionTests(unittest.TestCase):
    def test_curved_interface_uses_both_sides_in_either_direction_and_units(self):
        for scale in [1., 1e-9]:
            obj = pair(scale)
            start = np.array([.5, .25, -2.])*scale
            end = np.array([.5, .25, 2.])*scale
            for sign in [1, -1]:
                a, b = (start, end) if sign == 1 else (end, start)
                runs = diag.line_probe(obj, start=a, end=b)[::sign]
                self.assertEqual([r["marker"] for r in runs], [None, 0, 5, None])
                self.assertEqual([r["cells"] for r in runs], [0, 1, 1, 0])
                np.testing.assert_allclose([r["length_m"]/scale for r in runs], [.75, 1, 1.5, .75],
                                           rtol=0, atol=1e-8)

    def test_reentry_across_same_face_and_parent_accounting(self):
        # Both endpoints of the sampled chord lie outside the material.
        runs = diag.line_probe(pair(1.), start=(-.2, .25, -.2), end=(2.1, .25, -.2))
        self.assertEqual([r["marker"] for r in runs], [None, 0, 5, 0, None])
        self.assertEqual([r["cells"] for r in runs], [0, 1, 1, 1, 0])
        self.assertAlmostEqual(runs[2]["length_m"], np.sqrt(1.75**2-2.), places=8)
        m = pair(1.)
        m.element_markers[:] = 5
        joined = diag.line_probe(m, start=(-.2, .25, -.2), end=(2.1, .25, -.2))
        self.assertEqual(joined[1]["cells"], 2)
        self.assertAlmostEqual(joined[1]["length_m"], 1.55, places=8)

    def test_no_corner_straddles_plane_and_no_artificial_edges(self):
        cut = diag.section_mesh(pair(1.), axis=2, offset=-.2)
        self.assertEqual(cut["markers"], [5, 0])
        self.assertEqual(len(cut["lines_m"]), sum(cut["edge_counts"]))
        p = cut["lines_m"][:cut["edge_counts"][0]].reshape(-1, 3)
        self.assertTrue(np.all(p[:, 2]==-.2))
        # The boundary of the upper cap is either on y=0 or on its curved interface.
        self.assertTrue(np.all((abs(p[:, 1])<1e-12) | (abs(.4*p[:, 0]*(2-p[:, 0]-p[:, 1])-.2)<.01)))
        self.assertGreater(p[:, 1].max(), .5)
        self.assertFalse(diag.section_mesh(pair(1.), axis=2, offset=-.41)["markers"].count(5))

    def test_tangent_line_with_multiple_subsegments_has_no_section_area(self):
        obj = pair(1., move=0.)
        points = obj.nodes[obj.quadratic_geometry.edges].mean(axis=1)
        # z' = z + (x-1)^2 has determinant one. At z'=0 the upper cell
        # only touches the plane along the line x=1.
        for arr in (obj.nodes, points):
            arr[:, 2] += (arr[:, 0]-1.)**2
        obj.quadratic_geometry = QuadraticGeometry(obj.quadratic_geometry.edges, points)
        self.assertEqual(diag.section_mesh(obj, axis=2, offset=0.)["markers"], [0])
        self.assertIn(5, diag.section_mesh(obj, axis=2, offset=.125)["markers"])

    def test_cut_through_vertex_and_interpolated_points(self):
        for offset in (-.4, -.1, 0., .25):
            cut = diag.section_mesh(pair(1.), axis=2, offset=offset)
            self.assertTrue(len(cut["markers"]))
            self.assertTrue(np.all(cut["lines_m"][:, :, 2] == offset))
            self.assertEqual(len(cut["lines_m"]), sum(cut["edge_counts"]))

    def test_scan_clipping_ambiguity_and_missing_edges(self):
        obj = pair(1.)
        opts = dict(start=(.5, .25, -2.), end=(.5, .25, 2.), axis=0, span=.5, count=3, marker=5)
        result = diag.minimum_chord(obj, **opts)
        self.assertEqual((result["measured"], result["best"]["index"], result["best"]["cells"]), (3, 2, 1))
        self.assertAlmostEqual(result["best"]["length_m"], 1.3, places=8)
        self.assertAlmostEqual(result["best"]["start_m"][2], -.3, places=8)
        self.assertEqual(diag.minimum_chord(obj, **dict(opts, end=(.5,.25,.5)))["clipped"], 3)
        inside = diag.line_probe(obj, start=(.5,.25,-.1), end=(.5,.25,.1))
        self.assertEqual(len(inside), 1)
        self.assertEqual(inside[0]["marker"], 5)
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            diag.line_probe(obj, start=(0,0,0), end=(0,1,0))
        geom = obj.quadratic_geometry
        obj.quadratic_geometry = QuadraticGeometry(geom.edges[1:], geom.points_m[1:])
        with self.assertRaisesRegex(ValueError, "edge"):
            diag.line_probe(obj, start=opts["start"], end=opts["end"])

    def test_quadratic_edge_extremum_can_extend_beyond_its_midpoint(self):
        # Quadratic z at x=1 is -.2 and z at x=2 is .2, giving a minimum below -.2.
        obj = pair(1., move=.2)
        obj.nodes[1, 2] = .2
        q = obj.quadratic_geometry
        mid = obj.nodes[q.edges].mean(axis=1)
        mid[0, 2] = -.2
        obj.quadratic_geometry = QuadraticGeometry(q.edges, mid)
        runs = diag.line_probe(obj, start=(.6,.001,-.204), end=(1.1,.001,-.204))
        self.assertEqual([r["marker"] for r in runs], [0, 5, 0])
        self.assertGreater(runs[1]["length_m"], .1)

    def test_tangency_on_extension_outside_segment_does_not_invalidate_probe(self):
        for move in [1., 1e-9]:
            obj = pair(move)
            a = np.array([.1, .25, -.30625])*move
            b = np.array([.3, .25, -.30625])*move
            for start, end in [(a, b), (b, a)]:
                runs = diag.line_probe(obj, start=start, end=end)
                self.assertEqual([r["marker"] for r in runs], [0])
                self.assertAlmostEqual(runs[0]["length_m"]/move, .2, places=10)

    def test_scan_rejects_clipped_ends_very_close_to_non_affine_face(self):
        for scale in [1., 1e-9]:
            a = np.array([.78101, 1.21099, -.002189627998])*scale
            b = np.array([.78101, 1.21099, .015])*scale
            for start, end in [(a, b), (b, a)]:
                result = diag.minimum_chord(pair(scale), start=start, end=end, axis=0,
                                            span=.002*scale, count=3, marker=5)
                self.assertEqual((result["measured"], result["clipped"], result["best"]), (0, 3, None))

    def test_affine_edge_points_and_an_oblique_line(self):
        obj = pair(1e-9, move=0.)
        points = dict(start=(-1e-9, .18e-9, -1e-9), end=(1.5e-9, .39e-9, 1.2e-9))
        q = diag.line_probe(obj, **points)
        obj.quadratic_geometry = None
        r = diag.line_probe(obj, **points)
        self.assertEqual([x["marker"] for x in q], [x["marker"] for x in r])
        np.testing.assert_allclose([x["length_m"] for x in q], [x["length_m"] for x in r], atol=1e-19)
