"""Thirteen review counterexamples, using copies of the measured C04 evidence."""

from copy import deepcopy
import json
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import assess
import calibration as c


class ReviewMutations(unittest.TestCase):
    def setUp(self):
        self.report = json.loads((c.ROOT / "qualification.json").read_text())

    def rows(self):
        for group in self.report["tests"]:
            if group["name"].endswith("_material_qualification"):
                for i, line in enumerate(group["observations"]):
                    if line.startswith("C04 {"):
                        yield group["observations"], i, json.loads(line[4:])

    def wrong_energy(self, factor, invert_j2=False):
        lines, i, r = next((lines, i, r) for lines, i, r in self.rows() if r.get("series") == "co2")
        j1 = factor * r["j1"]
        j2 = factor * r["j2"] * (-1 if invert_j2 else 1)
        # Keep the inversion self-consistent. The independent law must still reject it.
        r["energy_J_m2"] = [-j1 - j2, 0.0, j1 - j2]
        r["recovered"] = [j1, j2]
        lines[i] = "C04 " + json.dumps(r)
        with self.assertRaisesRegex(ValueError, "recovered j|energy inversion"):
            assess.score(self.report)

    def test_m1a_reverse_biquadratic_energy(self):
        self.wrong_energy(1, invert_j2=True)

    def isolated_inputs(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        copy = Path(temp.name) / "c04"
        copy.mkdir()
        for name in [*c.PROTOCOL["measurement_sha256"], "training.json", "protocol.json"]:
            shutil.copyfile(c.ROOT / name, copy / name)
        for mod in (c, assess):
            root = patch.object(mod, "ROOT", copy)
            root.start()
            self.addCleanup(root.stop)
        return copy

    def test_m1b_reverse_measured_j2(self):
        path = self.isolated_inputs() / "co_ru_fig3.csv"
        header, *points = path.read_text().splitlines()
        result = [header]
        for line in points:
            fields = line.split(",")
            fields[2] = str(-float(fields[2]))
            result.append(",".join(fields))
        path.write_text("\n".join(result) + "\n")
        with self.assertRaisesRegex(ValueError, "source measurements"):
            assess.score(self.report)

    def test_m2a_missing_two_in_mode_stiffness(self):
        row = next(
            r
            for _, _, r in self.rows()
            if r.get("mode", {}).get("input", {}).get("mode") == "optic"
        )
        assess.mode_frequency(row)
        # Probe the physics check itself, before the independent coefficient guard.
        with self.assertRaisesRegex(ValueError, "depth eigenvector residual"):
            assess.mode_frequency(dict(row, j2=row["j2"] / 2))

    def test_m2b_missing_two_in_static_field(self):
        row = next(r for _, _, r in self.rows() if r.get("equilibrium", {}).get("H_Oe") == 300)
        assess.static_balance(row)
        with self.assertRaisesRegex(ValueError, "unbalanced angular derivative"):
            assess.static_balance(dict(row, j2=row["j2"] / 2))

    def test_m3_double_contact_area(self):
        self.wrong_energy(0.5)

    def test_m4a_wrong_table_unit(self):
        law = dict(c.laws())["py30"]
        with self.assertRaisesRegex(ValueError, "table in SI"):
            c.split(dict(law, energy_unit="mJ/m2"), [0.49])

    def test_m4b_energy_in_millijoules(self):
        self.wrong_energy(1000)

    def test_m5a_missing_fem_cuda(self):
        group = next(g for g in self.report["tests"] if "fem_saf/rkky_c04_cuda" in g["name"])
        self.report["tests"].remove(group)
        with self.assertRaisesRegex(ValueError, "missing regression|four lanes|missing C04"):
            assess.score(self.report)

    def test_m5b_gpu_fallback(self):
        for key in ["equilibrium", "mode"]:
            lines, i, r = next(
                (a, i, r) for a, i, r in self.rows() if r["device"] == "gpu" and key in r
            )
            original = lines[i]
            lines[i] = "C04 " + json.dumps(dict(r, fallback=True))
            with self.assertRaisesRegex(ValueError, "fallback"):
                assess.score(self.report)
            lines[i] = original

    def test_m5c_mislabeled_series_and_missing_libraries(self):
        changed = 0
        for lines, i, r in self.rows():
            if "series" in r:
                r.update(
                    used_gpu=False,
                    fallback=True,
                    precision="single",
                    engine="cpu_reference_multilayer",
                )
                lines[i] = "C04 " + json.dumps(r)
                changed += 1
        self.assertEqual(changed, 24)
        with self.assertRaisesRegex(ValueError, "fallback"):
            assess.score(self.report)
        del self.report["libraries"]
        with self.assertRaisesRegex(ValueError, "missing binary digests"):
            assess.score(self.report)

    def test_m6a_training_contains_holdout(self):
        path = self.isolated_inputs() / "training.json"
        data = json.loads(path.read_text())
        held = next(p for p in dict(c.laws())["py30"]["points"] if c.nm(p) == 0.49)
        points = data["cases"]["py30"]["law"]["points"]
        points.append(held)
        points.sort(key=c.nm)
        path.write_text(c.encode(data))
        with self.assertRaisesRegex(ValueError, "training mismatch"):
            assess.score(self.report)

    def test_m6b_unresolved_neighbor(self):
        law = deepcopy(dict(c.laws())["py30"])
        p = next(p for p in law["points"] if c.nm(p) == 0.49)
        law["points"].insert(law["points"].index(p) + 1, dict(p, d_m=0.4901e-9))
        with self.assertRaisesRegex(ValueError, "neighbouring"):
            c.split(law, [0.49])

    def test_m6c_changed_held_sign_and_acoustic_frequency(self):
        folder = self.isolated_inputs()
        path = folder.parent / "ru-py-2007.json"
        law = json.loads(path.read_text())
        next(p for p in law["points"] if c.nm(p) == 1.48)["j1"] *= -1
        path.write_text(c.encode(law))
        fmr = folder / "fig2b_vna_fmr.csv"
        header, *rows = fmr.read_text().splitlines()
        result = [header]
        for line in rows:
            fields = line.split(",")
            if fields[1] == "acoustic":
                fields[3] = "100"
            result.append(",".join(fields))
        fmr.write_text("\n".join(result) + "\n")
        with self.assertRaisesRegex(ValueError, "source measurements"):
            assess.score(self.report)
