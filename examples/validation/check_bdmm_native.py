"""Exercise the installed Python-to-Rust BDMM solver and a small parameter scan."""

from dataclasses import replace
import math
from pathlib import Path
import time
import unittest

import fullmag as fm
from fullmag.analysis.bdmm import solve_bdmm
from fullmag.analysis.bdmm_fit import FrequencyObservation, evaluate_candidates

from check_fdm_bloch_slab_eigen import expected_omega


def case(name):
    path = Path(__file__).with_name(f"bdmm_{name}.py")
    return fm.load_problem_from_script(path, lightweight_assets=True).stages[0].problem


class NativeBdmmTests(unittest.TestCase):
    def test_signed_folded_spectrum_and_fit(self):
        problem = case("uniform")
        data = solve_bdmm(problem)
        self.assertEqual(len(data.samples), 9)
        self.assertIsNone(data.envelope_path)
        g = math.tau / data.period_m
        for sample in data.samples:
            q = sample.k_rad_per_m[0]
            expected = sorted(expected_omega(q + n * g) for n in range(-2, 3))
            self.assertEqual(len(sample.modes), len(expected))
            for mode, ref in zip(sample.modes, expected):
                self.assertAlmostEqual(math.tau * mode.frequency_hz / ref, 1.0, delta=1e-8)
                self.assertAlmostEqual(sum(sum(h.incoherent_xyz) for h in mode.harmonics), 1.0, delta=1e-10)
        film = problem.magnets[0]
        q = data.samples[0].k_rad_per_m[0]

        def spectrum_at(parameters):
            material = replace(film.material, A=parameters["A"])
            candidate = replace(problem, magnets=[replace(film, material=material)])
            return solve_bdmm(candidate, k_range_rad_per_m=(q - 1.0, q + 1.0))

        trials = evaluate_candidates(
            [{"A": a} for a in (3.4e-12, 3.7e-12, 4e-12)], spectrum_at,
            [FrequencyObservation(q, expected_omega(q) / math.tau, 1e8, 1.0)],
            min_weight=1e-7,
        )
        self.assertTrue(all(t.status == "ok" for t in trials), trials)
        self.assertEqual(min(trials, key=lambda t: t.fit.chi2).parameters["A"], 3.7e-12)

    def test_relaxed_stripes(self):
        problem = case("stripes")
        started = time.perf_counter()
        data = solve_bdmm(problem, k_range_rad_per_m=(-8e7, 8e7))
        elapsed = time.perf_counter() - started
        self.assertEqual(len(data.samples), 41)
        self.assertGreater(data.equilibrium.iterations, 0)
        self.assertLessEqual(data.equilibrium.torque_max_a_per_m, 1e-3)
        volume = data.period_m * data.cell_size_m[1] * data.cell_size_m[2]
        self.assertAlmostEqual(data.equilibrium.energy_j / volume, -286260, delta=30)
        # Discrete reference from a separate minimization and stiffness matrix.
        for index, frequencies in ((20, (0.68333, 2.84496, 24.85701)), (30, (1.00404, 2.24348))):
            sample = data.samples[index]
            for i, ghz in enumerate(frequencies):
                self.assertAlmostEqual(sample.modes[i].frequency_hz / 1e9, ghz, delta=0.005)
            self.assertTrue(all(abs(h.k_rad_per_m[0]) <= 8e7 for m in sample.modes for h in m.harmonics))
        print(f"BDMM stripe path, 41 samples, eight modes, {elapsed:.3f} s including relaxation")


if __name__ == "__main__":
    unittest.main(verbosity=2)
