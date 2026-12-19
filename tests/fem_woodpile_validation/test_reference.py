"""Tests of published-data preflight, R3 authoring and coherent integration."""

import hashlib
import math
from pathlib import Path
import tempfile
import unittest

import numpy as np

from reference import audit_stl, check_hashes, layer_evidence, r3_script, response_signal, spectrum


class ReferenceTests(unittest.TestCase):
    def test_hashes_and_watertight_nested_data_without_claiming_reproduction(self):
        points = np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]], dtype=float)
        faces = [[0, 2, 1], [1, 2, 3], [0, 1, 3], [0, 3, 2]]
        triangles = np.concatenate((points[faces], (.3 * points + .1)[faces][:, ::-1]))
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "8_sublayers.stl"
            def write(values):
                path.write_text("solid sample\n" + "".join(
                    "vertex " + " ".join(map(str, xyz)) + "\n" for tri in values for xyz in tri
                ) + "endsolid sample\n")
            write(triangles)
            digests = check_hashes(path.parent)
            self.assertEqual(digests[path.name]["status"], "mismatch")
            self.assertEqual(digests[path.name]["sha256"], hashlib.sha256(path.read_bytes()).hexdigest())
            self.assertEqual(digests["woodpile_14GHz_FULL_ROT.mph"]["status"], "missing")
            with self.assertRaisesRegex(ValueError, "checksum"):
                audit_stl(path, "um")
            result = audit_stl(path, "um", require_reference=False)
            self.assertFalse(result["scale_matches"])
            self.assertEqual(result["shell_depths"], [0, 1])
            self.assertAlmostEqual(result["material_volume_m3"] / 1e-18, (1 - .3**3) / 6)
            self.assertEqual(result["mph_sections"], "NOT VERIFIED")
            with self.assertRaisesRegex(ValueError, "unit"):
                audit_stl(path, "unknown", require_reference=False)
            write(triangles[:-1])
            with self.assertRaises(ValueError):
                audit_stl(path, "um", require_reference=False)

    def test_layer_evidence_uses_both_ends_and_interleaved_axes(self):
        pts = []
        for i in range(8):
            direction = np.eye(3)[i % 2]
            for sign in (-1, 1):
                pts.append(sign * direction * (4.31e-6 / 2) + [0, 0, i * math.sqrt(2) * 1e-6 / 4])
        self.assertTrue(layer_evidence(np.array(pts))["matches"])
        self.assertFalse(layer_evidence(np.array(pts[:-1]))["matches"])
        self.assertFalse(layer_evidence(np.array(pts) * 1e3)["matches"])

    def test_r3_is_editable_fem_with_top_row_angle_reference(self):
        import fullmag as fm

        self.addCleanup(fm.reset)
        for field in (.2, .8):
            for angle in (0, 45):
                script = r3_script(field, angle, "cpu", case="R2-both")
                namespace = {}
                exec(script, namespace)
                ir = namespace["study"].to_ir(include_geometry_assets=False)
                workflow = ir["problem_meta"]["runtime_metadata"]["mesh_workflow"]
                self.assertEqual(workflow["per_geometry"][0]["algorithm_3d"], 10)
                material = ir["materials"][0]
                self.assertEqual(material["saturation_magnetisation"], 400e3)
                self.assertEqual(material["exchange_stiffness"], 8e-12)
                self.assertEqual(ir["geometry"]["entries"][0]["layers"], 8)
                self.assertEqual(ir["study"]["kind"], "relaxation")
                np.testing.assert_allclose(namespace["B"], [-field*math.sin(math.radians(angle)),
                                                            field*math.cos(math.radians(angle)), 0])
        namespace = {}
        exec(r3_script(.79, 45, "gpu", response=True), namespace)
        ir = namespace["study"].to_ir(include_geometry_assets=False)
        self.assertEqual(ir["materials"][0]["damping"], .008)
        self.assertEqual(ir["backend_policy"]["requested_backend"], "fem")
        self.assertEqual(ir["problem_meta"]["runtime_metadata"]["runtime_selection"]["device"], "gpu")
        self.assertEqual(ir["study"]["frequencies_hz"]["values_hz"], [14.26e9])
        self.assertEqual(ir["study"]["equilibrium"]["kind"], "relaxed_initial_state")
        self.assertEqual(ir["study"]["sampling"]["outputs"][0]["observable"], "m_complex")
        self.assertAlmostEqual(ir["study"]["excitation"]["field_au_per_m"][2], 1e-3 / (4e-7*math.pi))
        self.assertAlmostEqual(ir["study"]["dynamics"]["gyromagnetic_ratio"], 193.6e9 * 4e-7 * math.pi)

    def test_phase_cancellation_and_separate_peak_normalization(self):
        points = np.array([[0., 0, 0], [1., 0, 0], [0, 1., 0], [0, 0, 1.]]) * 1e-9
        cells = np.arange(8).reshape((2, 4))
        nodes = np.vstack((points, points + [2e-6, 0, 0]))
        values = np.array([1j] * 4 + [-1j] * 4)
        signal = response_signal(nodes, cells, values)
        self.assertAlmostEqual(signal["total_m6"] / (1e-27/6)**2, 0)
        self.assertAlmostEqual(signal["caps_m6"] / (1e-27/6)**2, 1)
        data = spectrum([.8, .7, .6], [1., 4., 1.], [1., 2., 1.])
        self.assertEqual(data["fields_t"], [.6, .7, .8])
        self.assertEqual(data["caps"]["peaks_t"], [.7])
        self.assertEqual(data["caps"]["normalized"], [.5, 1., .5])
        self.assertEqual(data["total"]["normalized"], [.25, 1., .25])
        with self.assertRaises(ValueError):
            spectrum([.8, .8, .6], [1., 4., 1.], [1., 2., 1.])


if __name__ == "__main__":
    unittest.main()
