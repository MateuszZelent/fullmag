#!/usr/bin/env python3
"""Small stdlib-only 1D Bloch-wall mesh and anisotropy-quadrature probe.
Run this file with Python 3; no Fullmag backend or third-party package is used.
"""

from __future__ import annotations

import math
import platform
from dataclasses import dataclass

MU0 = 4.0e-7 * math.pi
# Values from Fullmag's examples/cofeb_finite_dispersion_gpu.py.
AEX, MS, KU1 = 15.0e-12, 521.0e3, 161_950.0
L_OVER_DELTA = 10.0
# Example acceptance tolerances; each observable has its own gate.
TOL_DIRECTION_DEG = 0.5
TOL_E_EX_REL = TOL_E_K_REL = TOL_E_TOTAL_REL = 0.01


@dataclass(frozen=True)
class Metrics:
    n: int
    h_center: float
    h_max: float
    max_theta_step_deg: float
    max_direction_error_deg: float
    max_norm_deficit: float
    d_exchange_pct: float
    d_anisotropy_pct: float
    d_total_pct: float


def theta(x: float, delta: float) -> float:
    return 2.0 * math.atan(math.exp(x / delta))


def uniform_mesh(n_half: int, length: float) -> list[float]:
    step = length / n_half
    return [-length + i * step for i in range(2 * n_half + 1)]


def graded_mesh(hc_over_delta: float, delta: float, cap: float = 4.0) -> list[float]:
    """Use h(x)=hc*cosh(|x|/Delta), capped at cap*hc; mirror about x=0."""
    length, hc = L_OVER_DELTA * delta, hc_over_delta * delta
    positive, x = [0.0], 0.0
    while x < length:
        x_next = min(length, x + hc * min(cap, math.cosh(x / delta)))
        if x_next <= x:
            raise RuntimeError("mesh generation stopped making progress")
        positive.append(x_next)
        x = x_next
        if len(positive) > 1_000_000:
            raise RuntimeError("mesh exceeded safety bound")
    return [-xv for xv in reversed(positive[1:])] + positive


def interval_energies(h, m0, m1, rule):
    """Exchange and excess anisotropy per unit cross-section for raw vector P1."""
    y0, z0 = m0
    y1, z1 = m1
    exchange = AEX * ((y1 - y0)**2 + (z1 - z0)**2) / h
    if rule == "exact":
        mean_z_squared = (z0*z0 + z0*z1 + z1*z1) / 3.0
    elif rule == "lumped":
        mean_z_squared = 0.5 * (z0*z0 + z1*z1)
    else:
        raise ValueError(f"unknown anisotropy rule: {rule}")
    return exchange, KU1 * h * (1.0 - mean_z_squared)


def evaluate(nodes: list[float], delta: float, rule: str) -> Metrics:
    """Evaluate raw vector P1; rule is exact cell integral or nodal h/2 lumping."""
    th = [theta(x, delta) for x in nodes]
    yz = [(math.sin(a), math.cos(a)) for a in th]  # unit nodal m=(0,my,mz)
    hs = [b - a for a, b in zip(nodes, nodes[1:])]
    e_ex = e_k = max_step = max_angle = max_deficit = 0.0
    for i, h in enumerate(hs):
        t0, t1 = th[i], th[i + 1]
        y0, z0 = yz[i]
        y1, z1 = yz[i + 1]
        dt = t1 - t0
        max_step = max(max_step, abs(dt))
        cell_exchange, cell_anisotropy = interval_energies(h, yz[i], yz[i+1], rule)
        e_ex += cell_exchange
        e_k += cell_anisotropy
        # Chord norm is smallest at t=1/2; normalize only direction diagnostics.
        max_deficit = max(max_deficit, 1.0 - math.cos(0.5 * abs(dt)))
        for j in range(1, 65):
            t = j / 65.0
            yh, zh = (1.0-t)*y0 + t*y1, (1.0-t)*z0 + t*z1
            norm = math.hypot(yh, zh)
            exact = theta(nodes[i] + t*h, delta)
            dot = (yh*math.sin(exact) + zh*math.cos(exact)) / norm
            max_angle = max(max_angle, math.acos(max(-1.0, min(1.0, dot))))

    length = 0.5 * (nodes[-1] - nodes[0])
    tail = math.tanh(length / delta)
    ref_ex, ref_k = 2.0*AEX/delta*tail, 2.0*KU1*delta*tail
    ref_total = ref_ex + ref_k
    rel = lambda value, reference: 100.0 * (value - reference) / reference
    ci = min(range(len(hs)), key=lambda i: abs(0.5*(nodes[i] + nodes[i+1])))
    return Metrics(
        len(hs), hs[ci]/delta, max(hs)/delta, math.degrees(max_step),
        math.degrees(max_angle), max_deficit,
        rel(e_ex, ref_ex), rel(e_k, ref_k), rel(e_ex+e_k, ref_total),
    )


def passes(m: Metrics) -> bool:
    return (m.max_direction_error_deg <= TOL_DIRECTION_DEG
            and abs(m.d_exchange_pct) <= 100*TOL_E_EX_REL
            and abs(m.d_anisotropy_pct) <= 100*TOL_E_K_REL
            and abs(m.d_total_pct) <= 100*TOL_E_TOTAL_REL)


def select_meshes(delta: float, length: float, rule: str):
    uniform = None
    for n_half in range(2, 2001):
        nodes = uniform_mesh(n_half, length)
        m = evaluate(nodes, delta, rule)
        if passes(m):
            uniform = nodes, m
            break
    graded_candidates = []
    for i in range(4, 401):
        hc = i / 400.0
        nodes = graded_mesh(hc, delta)
        m = evaluate(nodes, delta, rule)
        if passes(m):
            graded_candidates.append((nodes, m, hc))
    if uniform is None or not graded_candidates:
        raise RuntimeError(f"no passing mesh found for {rule} rule")
    return uniform, min(graded_candidates, key=lambda row: row[1].n)


def row(label: str, m: Metrics) -> str:
    return (f"{label:<19} {m.n:>6d} {m.h_center:>8.3f} {m.h_max:>8.3f} "
            f"{m.max_theta_step_deg:>9.3f} {m.max_direction_error_deg:>9.4f} "
            f"{m.max_norm_deficit:>11.4e} {fmt_pct(m.d_exchange_pct):>11} "
            f"{fmt_pct(m.d_anisotropy_pct):>11} {fmt_pct(m.d_total_pct):>11} "
            f"{'PASS' if passes(m) else 'FAIL':>5}")


def fmt_pct(value: float) -> str:
    return f"{value:.2e}" if abs(value) < 1e-4 else f"{value:.4f}"


def constant_m(nodes: list[float], mz: float) -> tuple[float, float, float, float]:
    """Eex, exact relative EK, lumped relative EK, native absolute EK for constant unit m."""
    e_ex = e_exact = e_lumped = e_absolute = 0.0
    m = (math.sqrt(1.0 - mz*mz), mz)
    for x0, x1 in zip(nodes, nodes[1:]):
        h = x1 - x0
        local_ex, local_exact = interval_energies(h, m, m, "exact")
        _, local_lumped = interval_energies(h, m, m, "lumped")
        e_ex += local_ex
        e_exact += local_exact
        e_lumped += local_lumped
        e_absolute -= KU1*h*mz*mz
    return e_ex, e_exact, e_lumped, e_absolute


def main() -> None:
    delta = math.sqrt(AEX / KU1)
    lex = math.sqrt(2.0*AEX / (MU0*MS*MS))
    length = L_OVER_DELTA * delta
    e_ref = 2.0*AEX/delta*math.tanh(L_OVER_DELTA)
    wall_total = 4.0*math.sqrt(AEX*KU1)
    print(f"Python {platform.python_version()}, stdlib only; material: Aex={AEX:g} J/m, Ms={MS:g} A/m, Ku1={KU1:g} J/m^3")
    print(f"Delta=sqrt(Aex/Ku1)={delta*1e9:.4f} nm; pi*Delta={math.pi*delta*1e9:.4f} nm; l_ex={lex*1e9:.4f} nm")
    print(f"Domain [-10Delta,+10Delta], omitted analytic tail={1-math.tanh(10):.3e}; sigma_wall={wall_total:.9e} J/m^2")
    print(f"Exact E_ex=E_K={e_ref:.9e} J/m^2 per cross-section; m=(0,sin(theta),cos(theta)), theta=2 atan(exp(x/Delta)).")
    baseline = -KU1*2.0*length
    print(f"Relative anisotropy is Ku1*(1-mz^2); Fullmag uses -Ku1*mz^2, offset={baseline:.9e} J/m^2 on this domain.")
    print(f"Independent gates: direction <= {TOL_DIRECTION_DEG:g} deg; E_ex <= {100*TOL_E_EX_REL:g}%; "
          f"E_K <= {100*TOL_E_K_REL:g}%; total <= {100*TOL_E_TOTAL_REL:g}%.")
    print(f"{'rule / mesh':<19} {'cells':>6} {'hc/Delta':>8} {'hmax/Delta':>8} {'max dtheta':>9} "
          f"{'dir err(deg)':>9} {'max 1-|m|':>11} {'dEex%':>11} {'dEK%':>11} {'dEtot%':>11} {'gate':>5}")

    selected = {}
    for rule in ("exact", "lumped"):
        uniform, graded = select_meshes(delta, length, rule)
        selected[rule] = (uniform, graded)
        label = "exact P1" if rule == "exact" else "1D lumped"
        print(row(f"{label} uniform", uniform[1]))
        print(row(f"{label} graded", graded[1]))
        reduction = 100.0*(1.0-graded[1].n/uniform[1].n)
        print(f"  {label}: {uniform[1].n}->{graded[1].n} intervals ({reduction:.2f}% fewer), graded hc={graded[2]:.3f}Delta")
    print("\nSame-mesh anisotropy error (% against continuum wall excess):")
    print(f"{'mesh':<19} {'cells':>6} {'exact P1':>12} {'lumped h/2':>12}")
    for label, pair in (
        ("exact uniform", selected["exact"][0]),
        ("exact graded", selected["exact"][1]),
        ("lumped uniform", selected["lumped"][0]),
        ("lumped graded", selected["lumped"][1]),
    ):
        nodes, m = pair[0], pair[1]
        exact = evaluate(nodes, delta, "exact")
        lumped = evaluate(nodes, delta, "lumped")
        print(f"{label:<19} {m.n:>6d} {fmt_pct(exact.d_anisotropy_pct):>12} {fmt_pct(lumped.d_anisotropy_pct):>12}")
    print("Exact minus lumped relative EK = Ku1*sum[h*(z0-z1)^2/6] >= 0.")

    print("\nConstant-m controls; direction error and norm deficit are zero for constant unit m:")
    print(f"{'mesh':<17} {'state':<12} {'cells':>6} {'Eex':>11} {'EK exact rel':>14} {'EK lumped rel':>14} {'EK native abs':>14}")
    for rule in ("exact", "lumped"):
        for kind, pair in (("uniform", selected[rule][0]), ("graded", selected[rule][1])):
            nodes, m = pair[0], pair[1]
            for state, mz in (("easy-axis", 1.0), ("perpendicular", 0.0)):
                ex, ek_exact, ek_lumped, ek_abs = constant_m(nodes, mz)
                domain_length = nodes[-1] - nodes[0]
                target = KU1*domain_length*(1.0-mz*mz)
                assert ex == 0.0 and math.isclose(ek_exact, target, rel_tol=2e-14, abs_tol=1e-16)
                assert math.isclose(ek_lumped, target, rel_tol=2e-14, abs_tol=1e-16)
                assert math.isclose(ek_abs, -KU1*domain_length*mz*mz, rel_tol=2e-14, abs_tol=1e-16)
                print(f"{rule+' '+kind:<17} {state:<12} {m.n:>6d} {ex:>11.3e} "
                      f"{ek_exact:>14.6e} {ek_lumped:>14.6e} {ek_abs:>14.6e}")

    # Explicit model checks and demag boundary.
    for x in (-length, -delta, 0.0, delta, length):
        assert abs(math.hypot(math.sin(theta(x, delta)), math.cos(theta(x, delta)))-1.0) < 2e-15
    assert abs(e_ref - 2.0*KU1*delta*math.tanh(L_OVER_DELTA)) / e_ref < 1e-12
    assert all(passes(pair[1]) for rule in selected.values() for pair in (rule[0], rule[1]))
    print("Checks PASS: unit nodal vectors; div(M)=dMx/dx=0; analytic Eex=EK; all four mesh/rule gates; constant-m energies.")
    print("Demag is zero only in the ideal infinite-transverse 1D model; this does not qualify finite-body demag or an airbox.")


if __name__ == "__main__":
    main()
