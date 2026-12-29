"""Free-space reference independent of both native field solvers.

Uniform piecewise cuboids. Integrate the Coulomb interaction of their surface
charges via a separable Gaussian integral, in nm. No solver kernels or mesh.
"""

import math
from functools import lru_cache

MU0 = 4e-7 * math.pi
VOLUME = 20 * 20 * 30
AREA_M2 = 400e-18


def blocks(z, rough):
    slab = [((-10, 10), (-10, 10), (z, z + 30), 1)]
    if rough:
        # Exact signed union. Removing the bottom tile and adding the top tile
        # also accounts for the charges on all vertical step faces.
        slab.extend(
            [
                ((-5, 5), (-5, 5), (z, z + 1), -1),
                ((-5, 5), (-5, 5), (z + 30, z + 31), 1),
            ]
        )
    return slab


def overlap(a, b, t):
    """Integral of exp(-t²(u-v)²) over two intervals."""

    def primitive(x):
        r = t * x
        return (math.sqrt(math.pi) * r * math.erf(r) + math.expm1(-r * r)) / (2 * t * t)

    return math.fsum(
        (1 if i != j else -1) * primitive(x - y)
        for i, x in enumerate(a)
        for j, y in enumerate(b)
    )


def integrand(a, b, k, t):
    # Outward normal charges on the two pairs of faces normal to axis k.
    charge = math.fsum(
        (1 if i == j else -1) * math.expm1(-(((x - y) * t) ** 2))
        for i, x in enumerate(a[k])
        for j, y in enumerate(b[k])
    )
    u, v = (k + 1) % 3, (k + 2) % 3
    return a[3] * b[3] * charge * overlap(a[u], b[u], t) * overlap(a[v], b[v], t)


def factor(first, second, axis, per_log=8, end=28, volume=VOLUME):
    # 1/r = 2/sqrt(pi) integral exp(-t² r²) dt, t = exp(q).
    samples = (math.exp(i / per_log) for i in range(-end * per_log, end * per_log + 1))
    value = math.fsum(
        t * math.fsum(integrand(a, b, axis, t) for a in first for b in second)
        for t in samples
    )
    return value / (2 * math.pi**1.5 * volume * per_log)


@lru_cache(maxsize=2)
def factors(rough):
    lower, upper = blocks(0, rough), blocks(31.48, rough)
    # Rotations by pi/2 and both vertical reflections force Nxx=Nyy and
    # zero off-diagonal entries even for the common raised central square.
    out = {}
    for kind, other, trace in [("self", lower, 1.0), ("mutual", upper, 0.0)]:
        xy, z = [factor(lower, other, k) for k in (0, 2)]
        if abs(2 * xy + z - trace) > 2e-10:
            raise ValueError(f"free-space trace {kind}")
        out[kind] = [xy, xy, z]
    return out


def demag(initial, rough, ms):
    n = factors(rough)
    a, b = initial
    return (
        0.5
        * MU0
        * ms**2
        * VOLUME
        * 1e-27
        * math.fsum(
            (a[k] ** 2 + b[k] ** 2) * n["self"][k] + 2 * a[k] * b[k] * n["mutual"][k]
            for k in range(3)
        )
    )


def coupling(law, gap_nm=1.48):
    pts = law["points"]
    d = gap_nm * 1e-9
    for a, b in zip(pts, pts[1:]):
        if a["d_m"] <= d <= b["d_m"]:
            u = (d - a["d_m"]) / (b["d_m"] - a["d_m"])
            return [(1 - u) * a[j] + u * b[j] for j in ("j1", "j2")]
    raise ValueError("outside C04 calibration range")


def dot(a, b):
    return math.fsum(x * y for x, y in zip(a, b, strict=True))


def cross(a, b):
    return [a[i - 2] * b[i - 1] - a[i - 1] * b[i - 2] for i in range(3)]


def initial_slopes(protocol, py, rough, js, use_demag, pair):
    """Exact volume-average LLG slope only at t=0 (uniform in each film)."""
    ms = py["ms_A_m"]
    g = 2 * math.pi * py["gamma_GHz_T"] * 1e9
    alpha = protocol["damping"]
    n = factors(rough)
    j = js[0] + 2 * js[1] * dot(*pair)
    result = []
    for m, partner in (pair, pair[::-1]):
        field = protocol["field_T"].copy()
        field[0] += 1e-4 * py["mode_anisotropy_Oe"] * m[0]
        for k in range(3):
            field[k] += j * partner[k] / (ms * py["t_m"])
            if use_demag:
                field[k] -= (
                    MU0 * ms * (n["self"][k] * m[k] + n["mutual"][k] * partner[k])
                )
        torque = cross(m, field)
        double = cross(m, torque)
        result.append(
            [-g * (x + alpha * y) / (1 + alpha**2) for x, y in zip(torque, double)]
        )
    return result
