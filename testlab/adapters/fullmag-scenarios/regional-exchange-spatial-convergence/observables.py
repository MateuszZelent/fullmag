"""Analytical observables evaluator for Regional Exchange Spatial Convergence.

Kept separate from ``scenario.py`` so the physical study script remains concise canonical
Fullmag DSL while the supervisor automatically invokes ``compute_observables`` after the
simulation finishes (including for generated ``variants/*.py`` sweep scripts).
"""

from math import atan2, cos, exp, pi, sin, sqrt

MU0 = 4.0e-7 * pi
DEFAULT_L = 64.0e-9
DEFAULT_W = 4.0e-9
DEFAULT_NX = 16
DEFAULT_MS1, DEFAULT_A1 = 800.0e3, 13.0e-12
DEFAULT_MS2, DEFAULT_A2 = 1_600.0e3, 26.0e-12
DEFAULT_ALPHA = 0.5
DEFAULT_GAMMA = 2.211e5
DEFAULT_A0 = 0.2


def _read_float(ctx: dict | None, name: str, default: float) -> float:
    if isinstance(ctx, dict) and name in ctx:
        try:
            return float(ctx[name])
        except (TypeError, ValueError):
            pass
    return default


def exact_amplitude(
    t_s: float,
    *,
    a0: float = DEFAULT_A0,
    diffusivity: float,
    wavevector: float,
) -> float:
    return a0 * exp(-diffusivity * wavevector * wavevector * t_s)


def exact_energy(
    t_s: float,
    *,
    length: float = DEFAULT_L,
    width: float = DEFAULT_W,
    a1: float = DEFAULT_A1,
    a2: float = DEFAULT_A2,
    a0: float = DEFAULT_A0,
    diffusivity: float,
    wavevector: float,
) -> float:
    amp = exact_amplitude(t_s, a0=a0, diffusivity=diffusivity, wavevector=wavevector)
    return width * width * length / 4.0 * (a1 + a2) * amp * amp * wavevector * wavevector


def compute_observables(results: list[dict], script_globals: dict | None = None) -> dict:
    """Evaluate energy_relative, field_relative_l2, and amplitude_relative against exact decay."""
    length = _read_float(script_globals, "L", DEFAULT_L)
    width = _read_float(script_globals, "W", DEFAULT_W)
    ms1 = _read_float(script_globals, "MS1", DEFAULT_MS1)
    a1 = _read_float(script_globals, "A1", DEFAULT_A1)
    ms2 = _read_float(script_globals, "MS2", DEFAULT_MS2)
    a2 = _read_float(script_globals, "A2", DEFAULT_A2)
    alpha = _read_float(script_globals, "ALPHA", DEFAULT_ALPHA)
    gamma = _read_float(script_globals, "GAMMA", DEFAULT_GAMMA)
    a0 = _read_float(script_globals, "A0", DEFAULT_A0)
    wavevector = 2.0 * pi / length
    diffusivity = alpha * gamma / (1.0 + alpha * alpha) * 2.0 * a1 / (MU0 * ms1)

    res = results[-1]["result"]
    steps = results[-1]["steps"]
    times = [float(st.time) for st in steps]
    energies = [float(st.e_ex) for st in steps]
    t_final = times[-1]
    e_exact = exact_energy(
        t_final,
        length=length,
        width=width,
        a1=a1,
        a2=a2,
        a0=a0,
        diffusivity=diffusivity,
        wavevector=wavevector,
    )
    a_exact = exact_amplitude(
        t_final,
        a0=a0,
        diffusivity=diffusivity,
        wavevector=wavevector,
    )
    energy_relative = abs(energies[-1] - e_exact) / abs(e_exact)

    m_raw = list(getattr(res, "final_magnetization", ()) or ())
    nx_default = len(m_raw) if len(m_raw) >= 2 else DEFAULT_NX
    nx = int(round(_read_float(script_globals, "NX", float(nx_default))))
    dx = length / max(nx, 1)

    n_pts = max(len(m_raw), 1)
    sample_dx = length / n_pts
    xs = [(i + 0.5) * sample_dx for i in range(n_pts)]
    m_vecs = [(float(v[0]), float(v[1]), float(v[2])) for v in m_raw]

    amplitude_relative = 0.0
    field_relative_l2 = 0.0
    norm_error = 0.0
    if len(m_vecs) >= 2:
        norm_error = max(abs(sqrt(v[0] ** 2 + v[1] ** 2 + v[2] ** 2) - 1.0) for v in m_vecs)
        num = sum(cos(wavevector * x) * atan2(m[1], m[0]) for x, m in zip(xs, m_vecs))
        den = sum(cos(wavevector * x) ** 2 for x in xs)
        amp_final = num / max(den, 1.0e-30)
        amplitude_relative = abs(amp_final - a_exact) / abs(a_exact)

        a_vals = [a1 if x < length / 2.0 else a2 for x in xs]
        ms_vals = [ms1 if x < length / 2.0 else ms2 for x in xs]
        faces = [2.0 * a_vals[i] * a_vals[i + 1] / (a_vals[i] + a_vals[i + 1]) for i in range(len(xs) - 1)]
        pref_exact = 2.0 * a1 / (MU0 * ms1)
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
            ck, sk = cos(wavevector * x), sin(wavevector * x)
            th = a_exact * ck
            ct, st_v = cos(th), sin(th)
            c1, c2 = (
                -a_exact * wavevector * wavevector * ck,
                -a_exact * a_exact * wavevector * wavevector * sk * sk,
            )
            he = (pref_exact * (-c1 * st_v + c2 * ct), pref_exact * (c1 * ct + c2 * st_v), 0.0)
            err_num += sum((hs[c] - he[c]) ** 2 for c in range(3))
            err_den += sum(he[c] ** 2 for c in range(3))
        field_relative_l2 = sqrt(err_num / max(err_den, 1.0e-30))

    return {
        "observables": {
            "energy_relative": energy_relative,
            "field_relative_l2": field_relative_l2,
            "amplitude_relative": amplitude_relative,
            "nx": nx,
            "dx_nm": dx * 1.0e9,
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
                "e_ex_exact": {
                    "unit": "J",
                    "values": [
                        exact_energy(
                            t,
                            length=length,
                            width=width,
                            a1=a1,
                            a2=a2,
                            a0=a0,
                            diffusivity=diffusivity,
                            wavevector=wavevector,
                        )
                        for t in times
                    ],
                },
            },
        },
    }
