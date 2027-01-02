"""Independent geometric measurements of linear FEM elements in the managed CAD gate."""
from __future__ import annotations

import importlib.util
import itertools
import json
import os
import sys
import time
import unittest

import numpy as np

import fullmag as fm
from fullmag.meshing.geometry_mesh_build import build_geometry_only_mesh
from test_cad_entities import payload, rule, woodpile

NM = 1e-9


def _magnet(mesh):
    indices = np.asarray(mesh["cells"]["nodes"]).reshape(-1, 4)
    return np.asarray(mesh["nodes"])[indices[np.asarray(mesh["element_markers"]) != 0]] / NM


def _boundary_segments(tets, curve):
    """Measure unique tet edges lying on the central half of a known straight CAD edge."""
    start, end = np.asarray(curve["points"])[[0, -1]] / NM
    axis = end - start
    points = np.unique(tets.reshape(-1, 3), axis=0)
    fraction = (points - start) @ axis / (axis @ axis)
    on_line = np.linalg.norm(points - start - fraction[:, None] * axis, axis=1) < 1e-5
    coords = np.sort(fraction[on_line])
    mid = (coords[:-1] + coords[1:]) / 2
    return np.diff(coords)[(mid >= .25) & (mid <= .75)] * np.linalg.norm(axis)


def _nearest_diameters(tets, probes):
    centers = tets.mean(axis=1)
    diameters = np.maximum.reduce([
        np.linalg.norm(tets[:, i] - tets[:, j], axis=1)
        for i, j in itertools.combinations(range(4), 2)
    ])
    ids = {int(np.argmin(np.sum((centers - point)**2, axis=1))) for point in probes}
    return diameters[sorted(ids)]


def _stats(samples):
    if not len(samples) or not np.isfinite(samples).all() or min(samples) <= 0:
        raise AssertionError("no valid local samples")
    return {"count": len(samples), "median_nm": float(np.median(samples))}


def _measure(bodies, selection):
    started = time.monotonic()
    result = build_geometry_only_mesh(payload(*bodies, selection=selection))
    mesh = result["mesh"]
    if result["mesh_provenance"]["fallbacks_triggered"]:
        raise AssertionError("CAD measurement requires OCC without fallback")
    report = result["mesh_provenance"]["shared_domain_build_report"]
    hits = [r["hit_id"] for r in report.get("size_fields_realized", [])
            if r.get("rule_id") == "edge" and r["status"] == "applied"]
    return _magnet(mesh), hits, dict(nodes=len(mesh["nodes"]), cells=len(mesh["element_markers"]),
                                    seconds=time.monotonic() - started, hits=len(hits))


def _catalog(*bodies):
    from fullmag.meshing._cad_entities import build_cad_catalog

    return [e for e in build_cad_catalog(payload(*bodies))["entities"] if e["level"] == "edge"]


def _emit(name, started, data):
    import resource

    data = dict(name=name, cases=data, elapsed_s=time.monotonic() - started,
                peak_mib=resource.getrusage(resource.RUSAGE_SELF).ru_maxrss / 1024)
    print("CAD_MEASUREMENTS " + json.dumps(data, allow_nan=False, sort_keys=True), flush=True)
    if data["elapsed_s"] > 600 or data["peak_mib"] > 4096:
        raise AssertionError("CAD measurement budget exceeded")


class CadRulerTests(unittest.TestCase):
    def test_ruler_ignores_off_line_nodes_duplicate_tets_and_corner_segments(self):
        points = np.array([[x, 0, 0] for x in (0, 1, 3, 5, 7, 8)] + [[2, .5, 0], [1, 0, 1]])
        curve = {"points": [[0., 0., 0.], [8e-9, 0., 0.]]}
        cells = points[[[i, i+1, 6, 7] for i in range(5)]]
        segments = _boundary_segments(np.concatenate([cells, cells]), curve)
        np.testing.assert_allclose(segments, [2, 2, 2])
        with self.assertRaises(AssertionError):
            _stats([])


@unittest.skipUnless(sys.platform == "linux" and (importlib.util.find_spec("gmsh")
                     or os.getenv("FULLMAG_RUN_GMSH_TESTS")), "Linux Gmsh measurements")
class CadMeasurements(unittest.TestCase):
    def test_single_cad_rule_still_checks_tet_volumes(self):
        from unittest.mock import patch
        from fullmag.meshing import _gmsh_occ

        cube = fm.Box(30e-9, 30e-9, 30e-9, name="body")
        with patch.object(_gmsh_occ, "_repair_local_tet_slivers",
                          wraps=_gmsh_occ._repair_local_tet_slivers) as screen:
            _measure((cube,), rule(mode="all"))
        self.assertTrue(screen.called)

    def test_two_objects_and_one_exclusion(self):
        started = time.monotonic()
        cube = fm.Box(60e-9, 60e-9, 60e-9, name="body")
        bodies = (cube, fm.Translate(geometry=cube, offset=(75e-9, 0., 0.), name="second"))
        edges = _catalog(*bodies)
        self.assertEqual(len(edges), 24)
        first = next(e for e in edges if e["object_ids"] == ["body"])
        selected = first["id"]
        all_ids = {e["id"] for e in edges}
        self.assertEqual(len(all_ids), 24)
        samples = {}
        for label, selection, wanted in (
            ("background", None, set()),
            ("one", rule(mode="manual", include=[selected]), {selected}),
            ("all", rule(mode="all"), all_ids),
            ("except", rule(mode="all", exclude=[selected]), all_ids - {selected}),
        ):
            tets, hits, row = _measure(bodies, selection)
            self.assertCountEqual(hits, wanted)
            row["target"] = _stats(_boundary_segments(tets, first))
            for owner in ("body", "second"):
                parts = [_boundary_segments(tets, e) for e in edges if e["object_ids"] == [owner]]
                self.assertEqual(len(parts), 12)
                self.assertTrue(all(len(p) for p in parts))
                row[owner] = _stats(np.concatenate(parts))
            samples[label] = row
        _emit("boxes", started, samples)

        def ratio(case, key, reference="background"):
            return samples[case][key]["median_nm"] / samples[reference][key]["median_nm"]

        self.assertLessEqual(ratio("one", "target"), .8)
        self.assertLessEqual(abs(ratio("one", "second") - 1), .15)
        for owner in ("body", "second"):
            self.assertLessEqual(ratio("all", owner), .8)
        self.assertGreaterEqual(ratio("except", "target", "all"), 1.25)

    def test_union_uses_the_moving_spatial_intersection(self):
        started = time.monotonic()
        samples = {}
        previous = None
        for spacing in (15, 17):
            pile = woodpile(spacing * NM)
            curves = [e for e in _catalog(pile) if e["intersection"]]
            self.assertTrue(curves)
            self.assertFalse(any(e["ambiguous"] or e["seam"] for e in curves))
            ids = {e["id"] for e in curves}
            points = np.vstack([np.asarray(e["points"]) for e in curves]) / NM
            x, y, z = points.T
            residual = max(np.abs((y/25)**2 + ((z+spacing/2)/10)**2 - 1).max(),
                           np.abs((x/25)**2 + ((z-spacing/2)/10)**2 - 1).max())
            self.assertLessEqual(residual, .01)
            self.assertGreater(np.ptp(z), 1)
            if previous is not None:
                from fullmag.meshing._cad_entities import build_cad_catalog

                self.assertEqual(ids, previous[0])
                self.assertLess(np.ptp(z), previous[1])
                source = payload(pile)
                pinned = rule(mode="manual", include=[sorted(previous[0])[0]])
                source["validate_rules"] = [{"geometry": "pile", "params": pinned}]
                build_cad_catalog(source, validate_only=True)
            previous = ids, np.ptp(z)
            for label, selection in (("background", None), ("refined", rule(mode="intersection"))):
                tets, hits, record = _measure([pile], selection)
                self.assertCountEqual(hits, ids if selection else [])
                record.update(near=_stats(_nearest_diameters(tets, points)),
                              far=_stats(_nearest_diameters(tets, [[v, 0., -spacing/2]
                                         for v in (-70, -60, -50, 50, 60, 70)])),
                              z_span_nm=float(np.ptp(z)), residual=float(residual))
                samples[f"{spacing}-{label}"] = record
        _emit("union", started, samples)
        for spacing in (15, 17):
            self.assertLessEqual(samples[f"{spacing}-refined"]["near"]["median_nm"],
                                 .8 * samples[f"{spacing}-background"]["near"]["median_nm"])
