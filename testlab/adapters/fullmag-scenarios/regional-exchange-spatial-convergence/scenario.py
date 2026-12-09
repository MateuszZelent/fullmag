"""Regional Exchange Spatial Convergence (FDM & FEM vs Exact Analytical Decay).

Matches ``scripts/benchmarks/regional_fdm_fem_convergence.py``:
- Two-region rod: L = 64 nm, cross-section W x W = 4 nm x 4 nm, Neumann x, periodic y/z
- Left half  (x < L/2):  Ms1 = 800 kA/m,  A1 = 13 pJ/m
- Right half (x >= L/2): Ms2 = 1600 kA/m, A2 = 26 pJ/m (equal diffusivity D)
- Pure-damping analytical decay: a(t) = 0.2 * exp(-D * k^2 * t), k = 2*pi/L
- Spatial convergence sweep: NX in {8, 16, 32}
"""

from math import atan2, cos, exp, pi, sin, sqrt

import fullmag as fm

MU0 = 4.0e-7 * pi
L = 64.0e-9
W = 4.0e-9
NX = 16
DX = L / NX

MS1, A1 = 800.0e3, 13.0e-12
MS2, A2 = 1_600.0e3, 26.0e-12
ALPHA = 0.5
GAMMA = 2.211e5
DT = 10.0e-15
STEPS = 100
T_END = DT * STEPS
K = 2.0 * pi / L
A0 = 0.2
D = ALPHA * GAMMA / (1.0 + ALPHA * ALPHA) * 2.0 * A1 / (MU0 * MS1)

study = fm.study("regional_exchange_spatial_convergence")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(L, W, W),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(DX, W, W)
study.pbc(x=False, y=True, z=True, demag="open")

rod = study.geometry(fm.Box(L, W, W), name="rod")
rod.Ms = MS1
rod.Aex = A1
rod.alpha = ALPHA
rod.m = fm.init.SampledMagnetization(
    [(cos(A0 * cos(K * (i + 0.5) * DX)), sin(A0 * cos(K * (i + 0.5) * DX)), 0.0) for i in range(NX)]
)

right_half = rod.add_region(
    "right_half",
    fm.Box(L / 2.0, W, W).translate((L / 4.0, 0.0, 0.0)),
)
right_half.material.Ms = MS2
right_half.material.Aex = A2

study.exchange()
study.disable_demag()
study.solver(gamma=GAMMA, integrator="rk4", fix_dt=DT)
study.save("E_ex", every=DT)
study.save("m", every=DT)

study.stages.add_run(T_END, stage_id="exchange_decay")


def exact_amplitude(t_s: float) -> float:
    return A0 * exp(-D * K * K * t_s)


def exact_energy(t_s: float) -> float:
    a = exact_amplitude(t_s)
    return W * W * L / 4.0 * (A1 + A2) * a * a * K * K


def compute_observables(results: list[dict]) -> dict:
    """Evaluate energy_relative, field_relative_l2, and amplitude_relative against exact decay."""
    res = results[-1]["result"]
    steps = results[-1]["steps"]
    times = [float(st.time) for st in steps]
    energies = [float(st.e_ex) for st in steps]
    t_final = times[-1]
    e_exact = exact_energy(t_final)
    a_exact = exact_amplitude(t_final)
    energy_relative = abs(energies[-1] - e_exact) / abs(e_exact)

    m_raw = list(getattr(res, "final_magnetization", ()) or ())
    m_vecs = [(float(v[0]), float(v[1]), float(v[2])) for v in m_raw]
    if len(m_vecs) < 2:
        raise RuntimeError(
            "Fullmag result missing final_magnetization field vectors "
            f"(got {len(m_vecs)}, expected >= 2); cannot evaluate spatial field or amplitude error."
        )

    n_pts = len(m_vecs)
    sample_dx = L / n_pts
    xs = [(i + 0.5) * sample_dx for i in range(n_pts)]

    norm_error = max(abs(sqrt(v[0] ** 2 + v[1] ** 2 + v[2] ** 2) - 1.0) for v in m_vecs)
    num = sum(cos(K * x) * atan2(m[1], m[0]) for x, m in zip(xs, m_vecs))
    den = sum(cos(K * x) ** 2 for x in xs)
    amp_final = num / max(den, 1.0e-30)
    amplitude_relative = abs(amp_final - a_exact) / abs(a_exact)

    a_vals = [A1 if x < L / 2.0 else A2 for x in xs]
    ms_vals = [MS1 if x < L / 2.0 else MS2 for x in xs]
    faces = [2.0 * a_vals[i] * a_vals[i + 1] / (a_vals[i] + a_vals[i + 1]) for i in range(len(xs) - 1)]
    pref_exact = 2.0 * A1 / (MU0 * MS1)
    err_num, err_den = 0.0, 0.0
    for i, (x, m) in enumerate(zip(xs, m_vecs)):
        acc = [0.0, 0.0, 0.0]
        if i > 0:
            for c in range(3):
                acc[c] += faces[i - 1] * (m_vecs[i - 1][c] - m[c])
        if i + 1 < len(xs):
            for c in range(3):
                acc[c] += faces[i] * (m_vecs[i + 1][c] - m[c])
        scale = 2.0 / (sample_dx * sample_dx * MU0 * ms_vals[i])
        hs = (scale * acc[0], scale * acc[1], scale * acc[2])
        ck, sk = cos(K * x), sin(K * x)
        th = a_exact * ck
        ct, st_v = cos(th), sin(th)
        c1, c2 = -a_exact * K * K * ck, -a_exact * a_exact * K * K * sk * sk
        he = (pref_exact * (-c1 * st_v + c2 * ct), pref_exact * (c1 * ct + c2 * st_v), 0.0)
        err_num += sum((hs[c] - he[c]) ** 2 for c in range(3))
        err_den += sum(he[c] ** 2 for c in range(3))
    field_relative_l2 = sqrt(err_num / max(err_den, 1.0e-30))

    monotonic_ok = all(e2 <= e1 + 1.0e-10 * abs(e1) for e1, e2 in zip(energies, energies[1:]))
    diffusivity_match = abs((A2 / MS2) - (A1 / MS1)) / (A1 / MS1) <= 1.0e-12
    fidelity_checks = [
        {
            "check_id": "regional_diffusivity_invariance",
            "label": "Two-region diffusivity match A1/Ms1 == A2/Ms2 across x=L/2",
            "expected": A1 / MS1,
            "observed": A2 / MS2,
            "passed": diffusivity_match,
            "severity": "error",
        },
        {
            "check_id": "energy_monotonic_decay",
            "label": "Pure-damping exchange energy monotonically non-increasing",
            "expected": True,
            "observed": monotonic_ok,
            "passed": monotonic_ok,
            "severity": "error",
        },
        {
            "check_id": "magnetization_norm",
            "label": "Unit magnetization norm constraint | ||m|| - 1 | <= 1e-10",
            "expected": 1.0e-10,
            "observed": norm_error,
            "passed": norm_error <= 1.0e-10,
            "severity": "error",
        },
    ]

    return {
        "observables": {
            "energy_relative": energy_relative,
            "field_relative_l2": field_relative_l2,
            "amplitude_relative": amplitude_relative,
            "nx": NX,
            "h_nm": DX * 1.0e9,
            "dx_nm": DX * 1.0e9,
            "e_ex_final": energies[-1],
            "e_ex_exact_final": e_exact,
            "norm_error": norm_error,
        },
        "series": {
            "x_label": "t",
            "x_unit": "s",
            "x": times,
            "channels": {
                "e_ex": {"unit": "J", "values": energies},
                "e_ex_exact": {"unit": "J", "values": [exact_energy(t) for t in times]},
            },
        },
        "fidelity_checks": fidelity_checks,
    }
