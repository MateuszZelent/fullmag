"""Prove that the FullMagValid physics limits reject wrong solvers and accept a correct one.

Each scenario is solved by a small independent NumPy solver, once correctly and once per
deliberate physics error. The results pass through the scenario's own observables where that
is possible, and the verdicts come from the Hub's TypeScript evaluators with the limits of the
reviewed catalog. A limit that is loosened until it accepts an error therefore fails here.

The reference solvers use coarser grids than the scenarios. They measure sensitivity to an
error, which hardly depends on the grid; they do not qualify any Fullmag lane.
"""
import json
from pathlib import Path
import runpy
import subprocess
from tempfile import TemporaryDirectory
import unittest

import numpy as np

ROOT = Path(__file__).resolve().parents[1] / "testlab"
PACKAGES = ROOT / "adapters/fullmag-scenarios"
MU0 = 4e-7 * np.pi
GAMMA0 = 1.7595e11 * MU0

# The sources are type-stripped by Node, so this needs neither npm packages nor a build.
JUDGE = """
import {readFileSync} from "node:fs";
import {registerHooks} from "node:module";
registerHooks({resolve(specifier, context, next) {
  return next(specifier.startsWith("./") ? specifier.replace(/\\.js$/, ".ts") : specifier, context);
}});
const {evaluateNumericClose} = await import("./portal/verification/src/index.ts");
const {evaluateSeriesClose, evaluateConvergenceOrder} =
  await import("./portal/verification/src/physics-validators.ts");
const {resolveAssertionLimits} = await import("./contracts/src/assertion-limits.ts");
const judge = ({assertion, lane, actual, reference, scale}) => {
  const rule = resolveAssertionLimits(assertion, lane);
  if (rule.kind === "series.close") return evaluateSeriesClose(reference, actual, rule);
  if (rule.kind === "convergence.order") return evaluateConvergenceOrder(actual, rule);
  return evaluateNumericClose({actual, reference, norm: rule.norm, atol: rule.atol, rtol: rule.rtol,
    toleranceProfile: rule.tolerance_profile ?? null, scaleFloor: rule.unit === "J" ? scale : null,
    actualUnit: rule.unit, referenceUnit: rule.unit, expectedUnit: rule.unit});
};
console.log(JSON.stringify(JSON.parse(readFileSync(0, "utf8")).map((c) => judge(c).passed)));
"""


def catalog_assertions(scenario):
    catalog = json.loads((ROOT / "catalog/repo-suites.json").read_text(encoding="utf-8"))
    entry = next(s for s in catalog["scenarios"] if s["scenario_id"] == scenario)
    return {a["assertion_id"]: a for a in entry["assertions"]}


def failed_assertions(cases):
    """Judge {name: [case]} in one Node call and return the failed assertion ids per name."""
    flat = [(name, case) for name, group in cases.items() for case in group]
    verdicts = json.loads(subprocess.check_output(
        ["node", "--input-type=module", "-e", JUDGE], cwd=ROOT, text=True,
        input=json.dumps([case for _, case in flat], allow_nan=False)))
    failed = {name: [] for name in cases}
    for (name, case), passed in zip(flat, verdicts):
        if not passed:
            failed[name].append(case["assertion"]["assertion_id"])
    return failed


def cross(a, b):
    return np.stack((a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]))


def rk4(m, dt, slope):
    a = slope(m)
    b = slope(m + dt / 2 * a)
    c = slope(m + dt / 2 * b)
    d = slope(m + dt * c)
    m = m + dt / 6 * (a + 2 * b + 2 * c + d)
    return m / np.sqrt((m * m).sum(axis=0))


# --- Newell demagnetizing tensor --------------------------------------------------------------

def _newell_f(x, y, z):
    x2, y2, z2 = x * x, y * y, z * z
    r = np.sqrt(x2 + y2 + z2)
    with np.errstate(all="ignore"):
        out = (2 * x2 - y2 - z2) * r / 6
        out += np.where(x2 + z2 > 0, y / 2 * (z2 - x2) * np.arcsinh(y / np.sqrt(x2 + z2)), 0)
        out += np.where(x2 + y2 > 0, z / 2 * (y2 - x2) * np.arcsinh(z / np.sqrt(x2 + y2)), 0)
        out -= np.where((x != 0) & (r > 0), x * y * z * np.arctan(y * z / (x * r)), 0)
    return out


def _newell_g(x, y, z):
    x2, y2, z2 = x * x, y * y, z * z
    r = np.sqrt(x2 + y2 + z2)
    with np.errstate(all="ignore"):
        out = -x * y * r / 3
        out += np.where(x2 + y2 > 0, x * y * z * np.arcsinh(z / np.sqrt(x2 + y2)), 0)
        out += np.where(y2 + z2 > 0, y / 6 * (3 * z2 - y2) * np.arcsinh(x / np.sqrt(y2 + z2)), 0)
        out += np.where(x2 + z2 > 0, x / 6 * (3 * z2 - x2) * np.arcsinh(y / np.sqrt(x2 + z2)), 0)
        out -= np.where(z != 0, z * z2 / 6 * np.arctan(x * y / (z * r)), 0)
        out -= np.where(y != 0, z * y2 / 2 * np.arctan(x * z / (y * r)), 0)
        out -= np.where(x != 0, z * x2 / 2 * np.arctan(y * z / (x * r)), 0)
    return out


class Demag:
    """Open-boundary demagnetizing field by zero-padded FFT convolution."""
    ORDER = {"xx": (_newell_f, (0, 1, 2)), "yy": (_newell_f, (1, 0, 2)), "zz": (_newell_f, (2, 1, 0)),
             "xy": (_newell_g, (0, 1, 2)), "xz": (_newell_g, (0, 2, 1)), "yz": (_newell_g, (1, 2, 0))}

    def __init__(self, cells, size, pairs=("xx", "yy", "zz", "xy", "xz", "yz")):
        self.cells = cells
        self.pad = [2 * n if n > 1 else 1 for n in cells]
        self.kernel = {}
        # Signed offsets of the periodic convolution, with one extra layer for the differences.
        axes = [np.arange(-n, n + 1) * h if n > 1 else np.arange(-1, 2) * h for n, h in zip(cells, size)]
        grid = np.meshgrid(*axes, indexing="ij")
        for pair in pairs:
            function, order = self.ORDER[pair]
            values = function(*(grid[i] for i in order))
            for axis in range(3):
                values = np.moveaxis(values, axis, 0)
                values = 2 * values[1:-1] - values[:-2] - values[2:]
                values = np.moveaxis(values, 0, axis)
            full = np.zeros(self.pad)
            index = np.ix_(*[np.arange(-n + 1, n) % p if n > 1 else [0] for n, p in zip(cells, self.pad)])
            full[index] = values / (4 * np.pi * np.prod(size))
            self.kernel[pair] = np.fft.rfftn(full)

    def field(self, magnetization):
        """Return H (A/m) for M of shape (3, nx, ny, nz); absent tensor components are zero."""
        spectrum = [np.fft.rfftn(component, s=self.pad, axes=(0, 1, 2)) for component in magnetization]
        nx, ny, nz = self.cells
        out = []
        for a in "xyz":
            total = 0
            for b, component in zip("xyz", spectrum):
                kernel = self.kernel.get("".join(sorted(a + b)))
                if kernel is not None:
                    total = total - kernel * component
            out.append(np.fft.irfftn(total, s=self.pad, axes=(0, 1, 2))[:nx, :ny, :nz]
                       if not np.isscalar(total) else np.zeros(self.cells))
        return np.stack(out)


def exchange_field(m, size, aex, ms):
    out = np.zeros_like(m)
    for axis, h in enumerate(size, 1):
        flux = np.diff(m, axis=axis) / h**2
        lower, upper = [slice(None)] * 4, [slice(None)] * 4
        lower[axis], upper[axis] = slice(None, -1), slice(1, None)
        out[tuple(lower)] += flux
        out[tuple(upper)] -= flux
    return 2 * aex / (MU0 * ms) * out


class MutationTests(unittest.TestCase):
    maxDiff = None

    def assert_discriminates(self, cases, correct):
        failed = failed_assertions(cases)
        for name, ids in failed.items():
            print(f"{name:38s} {'PASS' if not ids else 'FAIL ' + ', '.join(ids)}", flush=True)
        for name, ids in failed.items():
            with self.subTest(solver=name):
                if name in correct:
                    self.assertEqual(ids, [], "a correct solver must pass")
                else:
                    self.assertTrue(ids, "a wrong solver passed every limit")

    def test_anisotropy(self):
        rules = catalog_assertions("anisenergy-parity-convergence")
        observe = runpy.run_path(str(PACKAGES / "anisenergy-parity-convergence/observables.py"))
        ku, volume, dt, samples = 1e6, 3.84e-24, 40e-15, 250

        default = dict(field=1., energy=1., gamma=1., precession=1., damping=1., power=1, axis=2)
        solvers = {
            "correct": {}, "field and energy x2": dict(field=2., energy=2.), "field +1%": dict(field=1.01),
            "energy x5, field correct": dict(energy=5.), "energy +1%": dict(energy=1.01),
            "cubic law": dict(power=3), "gamma +1%": dict(gamma=1.01), "precession reversed": dict(precession=-1.),
            "damping x0.9": dict(damping=.9), "easy axis x": dict(axis=0),
        }
        # One column per solver, so that all of them share the time loop.
        p = {key: np.array([{**default, **m}[key] for m in solvers.values()]) for key in default}
        columns = np.arange(len(solvers))
        easy = np.eye(3)[:, p["axis"]]

        def trajectory(alpha):
            a = alpha * p["damping"]
            rate = -1.7595e11 * p["gamma"] / (1 + a * a)

            def slope(m):
                torque = cross(m, 2 * p["field"] * m[p["axis"], columns]**p["power"] * easy)
                return rate * (p["precession"] * torque + a * cross(m, torque))

            m = np.repeat(np.array([[1.], [0.], [.1]]) / np.hypot(1., .1), len(solvers), axis=1)
            out = [m]
            for i in range(samples * 100):
                m = rk4(m, dt, slope)
                if i % 100 == 99:
                    out.append(m)
            return np.array(out)

        runs = [trajectory(alpha) for alpha in (1., 0.)]

        def judge(column):
            stages = [{"steps": [dict(time=i * 100 * dt, mx=m[0], my=m[1], mz=m[2])
                                 for i, m in enumerate(run[:, :, column])]} for run in runs]
            along = [run[[0, -1], p["axis"][column], column] for run in runs]
            change = [-p["energy"][column] * ku * volume * (end**2 - start**2) for start, end in along]
            values = observe["compute_observables"](stages, {})["observables"]
            values.update(dE1=change[0], energy_ratio_R=abs(change[1] / change[0]))
            return [dict(assertion=a, lane="fdm", actual=values[a["actual"]["field"]],
                         reference=a["expected_value"], scale=MU0 * 1e12 * volume)
                    for a in rules.values() if a["kind"] == "numeric.close"]

        self.assert_discriminates({name: judge(i) for i, name in enumerate(solvers)}, {"correct"})

    def test_regional_exchange(self):
        name = "regional-exchange-spatial-convergence"
        rules = catalog_assertions(name)
        s = runpy.run_path(str(PACKAGES / name / "scenario.py"))
        observe = runpy.run_path(str(PACKAGES / name / "observables.py"))
        shape, amplitude, energy, errors = (observe[k] for k in (
            "mode_shape", "exact_amplitude", "exact_energy", "_field_errors"))
        length, width, alpha = s["L"], s["W"], s["ALPHA"]

        def measure(nx, fem=False, interface="harmonic", rate=1., field=1., one_ms=False, one_a=False):
            h = length / nx
            centers = (np.arange(nx) + .5) * h
            left = centers < length / 2
            a_cell = np.where(left | one_a, s["A1"], s["A2"])
            ms_cell = np.where(left | one_ms, s["MS1"], s["MS2"])
            true_ms = np.where(left, s["MS1"], s["MS2"])
            if fem:
                x, bond = np.arange(nx + 1) * h, a_cell
                lump = lambda c: (np.r_[c, 0.] + np.r_[0., c]) * h / 2
                weights, moments, solver_moments = lump(np.ones(nx)), lump(true_ms), lump(ms_cell)
            else:
                x, weights = centers, np.full(nx, h)
                moments, solver_moments = weights * true_ms, weights * ms_cell
                bond = 2 * a_cell[1:] * a_cell[:-1] / (a_cell[1:] + a_cell[:-1])
                middle = nx // 2 - 1
                bond[middle] *= {"harmonic": 1., "x0.9": .9, "closed": 0.}.get(interface, 1.)
                if interface == "arithmetic":
                    bond[middle] = (s["A1"] + s["A2"]) / 2
            theta = s["A0"] * shape(x, s)
            m = np.stack((np.cos(theta), np.sin(theta), np.zeros_like(theta)))

            def exchange(v):
                flux = bond * np.diff(v, axis=1) / h
                return field * 2 / (MU0 * solver_moments) * (
                    np.pad(flux, ((0, 0), (0, 1))) - np.pad(flux, ((0, 0), (1, 0))))

            prefactor = -s["GAMMA"] * alpha / (1 + alpha**2) * rate
            # The time error at 250 fs stays far below the spatial one at every resolution.
            steps = round(s["T_END"] / 250e-15)
            for _ in range(steps):
                m = rk4(m, s["T_END"] / steps, lambda v: prefactor * cross(v, cross(v, exchange(v))))
            total = field * width**2 * float((bond * (np.diff(m, axis=1)**2).sum(axis=0)).sum() / h)
            fitted, field_error, norm = errors(x, weights, moments, m.T, exchange(m).T, s["T_END"], s)
            a_exact, e_exact = amplitude(s["T_END"], s), energy(s["T_END"], s)
            return dict(energy_relative=abs(total - e_exact) / e_exact, field_relative_l2=field_error,
                        amplitude_relative=abs(fitted - a_exact) / a_exact, norm_error_over_limit=norm / 1e-10)

        def solve(**mutation):
            levels = {nx: measure(nx, **mutation) for nx in (8, 16, 32)}
            lane = "fem" if mutation.get("fem") else "fdm"
            cases = [dict(assertion=a, lane=lane, actual=levels[32][a["actual"]["field"]],
                          reference=a["expected_value"], scale=0.)
                     for a in rules.values() if a["kind"] == "numeric.close"]
            cases += [dict(assertion=a, lane=lane, actual=[
                dict(h=length / nx, error=v[a["metric"]]) for nx, v in levels.items()])
                for a in rules.values() if a["kind"] == "convergence.order"]
            return cases

        self.assert_discriminates({
            "correct FDM": solve(), "correct FEM": solve(fem=True),
            "arithmetic interface mean": solve(interface="arithmetic"),
            "interface coupling x0.9": solve(interface="x0.9"),
            "no exchange across interface": solve(interface="closed"),
            "decay rate +2%": solve(rate=1.02), "decay rate -2%": solve(rate=.98),
            "exchange field +1%": solve(field=1.01),
            "Ms of region 2 ignored": solve(one_ms=True), "A of region 2 ignored": solve(one_a=True),
            "FEM decay rate +2%": solve(fem=True, rate=1.02),
        }, {"correct FDM", "correct FEM"})

    def test_sphere(self):
        name = "demag-sphere-analytic"
        rules = catalog_assertions(name)
        observe = runpy.run_path(str(PACKAGES / name / "observables.py"))["compute_observables"]
        exact = json.loads((PACKAGES / name / "references/analytic_sphere.json").read_text(encoding="utf-8"))
        radius, ms = 50e-9, 800e3
        fields = {}
        for n in (20, 24, 30, 40):
            h = 2 * radius / n
            c = (np.arange(n) + .5) * h - radius
            x, y, z = np.meshgrid(c, c, c, indexing="ij")
            mask = x * x + y * y + z * z <= radius**2
            m = np.stack((np.zeros_like(x), np.zeros_like(x), mask * ms))
            fields[n] = h, mask, Demag((n,) * 3, (h,) * 3, ("xz", "yz", "zz")).field(m)

        def observables(n, field, energy, offset):
            h, mask, demag = fields[n]
            demag = field * demag + np.array(offset)[:, None, None, None] * ms
            joules = -MU0 / 2 * ms * float((mask * fields[n][2][2]).sum()) * h**3 * energy
            with TemporaryDirectory() as scratch:
                root = Path(scratch)
                (root / "fields/H_demag").mkdir(parents=True)
                (root / "metadata.json").write_text(json.dumps({"artifact_layout": {
                    "backend": "fdm", "cell_size": [h] * 3, "grid_cells": [n] * 3,
                    "active_mask": mask.ravel(order="F").tolist(), "origin_m": [-radius] * 3}}))
                (root / "fields/H_demag/step_000001.json").write_text(json.dumps({
                    "values": demag.reshape(3, -1, order="F").T.tolist()}))
                stage = {"result": type("R", (), {"output_dir": scratch})(),
                         "steps": [type("S", (), {"e_demag": joules})()]}
                return observe([stage], {})["observables"]

        def solve(field=1., energy=1., offset=(0., 0., 0.)):
            levels = {n: observables(n, field, energy, offset) for n in fields}
            reference = lambda a: a["expected_value"] if "expected_value" in a else exact[a["reference"]["field"]]
            return [dict(assertion=a, lane="fdm", actual=levels[40][a["actual"]["field"]],
                         reference=reference(a), scale=MU0 * ms**2 * 4 / 3 * np.pi * radius**3)
                    for a in rules.values() if a["kind"] == "numeric.close"] + [
                dict(assertion=a, lane="fdm", actual=[
                    dict(h=fields[n][0], error=v[a["metric"]]) for n, v in levels.items()])
                for a in rules.values() if a["kind"] == "convergence.order"]

        self.assert_discriminates({
            "correct": solve(), "field +1%": solve(field=1.01), "field sign reversed": solve(field=-1.),
            "energy without the factor 1/2": solve(energy=2.), "energy +0.5%": solve(energy=1.005),
            "transverse stray field 1% of Ms": solve(offset=(.01, 0., 0.)),
        }, {"correct"})

    def test_flower_state(self):
        rules = catalog_assertions("mx3-demagcube-flower-state")
        n, edge = 10, 30e-9
        h = edge / n
        demag = Demag((n,) * 3, (h,) * 3)

        def relax(ms=800e3, aex=13e-12, scale=1., start=(0., 0., 1.), frozen=False):
            m = np.broadcast_to(np.array(start)[:, None, None, None], (3, n, n, n)).copy()
            rng = np.random.default_rng(3)
            if start != (0., 0., 1.):
                m += .1 * rng.standard_normal(m.shape)
            m /= np.sqrt((m * m).sum(axis=0))
            parts = lambda v: (scale * demag.field(ms * v), exchange_field(v, (h,) * 3, aex, ms))
            previous = None
            step = 1e-7
            for i in range(0 if frozen else 600):
                field = sum(parts(m))
                gradient = (field * m).sum(axis=0) * m - field
                if np.sqrt((gradient**2).sum(axis=0)).max() * MU0 < 1e-7:
                    break
                if previous is not None:
                    ds, dg = m - previous[0], gradient - previous[1]
                    sy = float((ds * dg).sum())
                    step = abs(float((ds * ds).sum()) / sy if i % 2 else sy / float((dg * dg).sum()))
                    step = min(max(step, 1e-8), 1e-4)
                previous = m, gradient
                m = m - step * gradient
                m /= np.sqrt((m * m).sum(axis=0))
            hd, hx = parts(m)
            e_demag, e_ex = (-MU0 / 2 * ms * float((f * m).sum()) * h**3 for f in (hd, hx))
            axis = int(np.argmax(np.abs(m.mean(axis=(1, 2, 3)))))
            return dict(e_demag_final=e_demag, e_ex_final=e_ex, e_total_final=e_demag + e_ex,
                        mz_final=float(m[2].mean()), along=float(abs(m[axis].mean())))

        base = relax()

        def judge(values, lane="fdm"):
            return [dict(assertion=a, lane=lane, actual=values[a["actual"]["field"]],
                         reference=base[a["baseline"]["field"]], scale=MU0 * 800e3**2 * edge**3)
                    for a in rules.values() if a["kind"] == "parity.close"]

        # The state is unique up to symmetry: another start must reach the same energies.
        other = relax(start=(.3, .2, 1.))
        self.assertAlmostEqual(other["e_total_final"] / base["e_total_final"], 1., delta=1e-4)
        self.assertAlmostEqual(other["along"], base["along"], delta=1e-3)
        self.assert_discriminates({
            "correct": judge(base),
            "Aex +10%": judge(relax(aex=14.3e-12)), "Aex -10%": judge(relax(aex=11.7e-12)),
            "FEM Aex +10%": judge(relax(aex=14.3e-12), "fem"),
            "Ms +2%": judge(relax(ms=816e3)), "FEM Ms +2%": judge(relax(ms=816e3), "fem"),
            "demag +1%": judge(relax(scale=1.01)), "FEM demag +5%": judge(relax(scale=1.05), "fem"),
            "never relaxed": judge(relax(frozen=True)), "FEM never relaxed": judge(relax(frozen=True), "fem"),
        }, {"correct"})

    def test_sp4(self):
        rules = catalog_assertions("mumag-sp4")
        path = PACKAGES / "mumag-sp4/references/sp4_s_state.ovf"
        rows = [line.split() for line in path.read_text(encoding="utf-8").splitlines() if line[:1] not in ("#", "")]
        fine = np.array(rows, dtype=float).reshape(32, 128, 3).transpose(2, 1, 0)
        start = fine.reshape(3, 64, 2, 16, 2).mean(axis=(2, 4))[..., None]
        start /= np.sqrt((start**2).sum(axis=0))
        cells, size, ms, dt = (64, 16, 1), (500e-9 / 64, 125e-9 / 16, 3e-9), 800e3, 1e-12
        demag = Demag(cells, size, ("xx", "yy", "zz", "xy"))

        def solve(alpha=.02, gamma=1., aex=13e-12, scale=1., applied=1., flip_y=False):
            external = np.array([-.0246, -.0043 if flip_y else .0043, 0.])[:, None, None, None] * applied / MU0

            def slope(damping, drive):
                def f(m):
                    field = scale * demag.field(ms * m) + exchange_field(m, size, aex, ms) + drive * external
                    torque = cross(m, field)
                    return -gamma * GAMMA0 / (1 + damping**2) * (torque + damping * cross(m, torque))
                return f

            m = start
            for _ in range(200):
                m = rk4(m, dt, slope(1., 0.))
            means = [m.mean(axis=(1, 2, 3))]
            for _ in range(1000):
                m = rk4(m, dt, slope(alpha, 1.))
                means.append(m.mean(axis=(1, 2, 3)))
            means = np.array(means)
            return {"t": (np.arange(1001) * dt).tolist(), "mx": means[:, 0].tolist(), "my": means[:, 1].tolist()}

        base = solve()
        curve = lambda data, key: dict(x=data["t"], y=data[key], unit="1")
        judge = lambda data, lane="fdm": [
            dict(assertion=a, lane=lane, actual=curve(data, a["metric"]), reference=curve(base, a["metric"]))
            for a in rules.values() if a["kind"] == "series.close"]
        strong = solve(gamma=1.02)
        self.assert_discriminates({
            "correct": judge(base),
            "gamma +2%": judge(strong), "FEM gamma +2%": judge(strong, "fem"),
            "alpha 0.015": judge(solve(alpha=.015)), "field +2%": judge(solve(applied=1.02)),
            "Aex +10%": judge(solve(aex=14.3e-12)), "demag +2%": judge(solve(scale=1.02)),
            "field y component reversed": judge(solve(flip_y=True), "fem"),
        }, {"correct"})


if __name__ == "__main__":
    unittest.main()
