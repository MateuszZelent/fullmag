"""P1/P2 reference for the 13.9 GHz driven cell, independent of the solver.

Use check_fem_forced_2b_bloch_demag.py --recompute with one BLAS thread.
The only native input used in the solve is the tetrahedral mesh. The orbit
comes from Cartesian collocation. Direct integration of all tangent columns
over a pump period gives a spectrum independent of the Hill basis.
"""

import math

import numpy as np
from scipy.integrate import solve_ivp
from scipy.linalg import block_diag, solve
from scipy.optimize import linear_sum_assignment

if __package__:
    from ._fem_p1_p2_reference import assemble, rel
else:
    from _fem_p1_p2_reference import assemble, rel

MU = 4e-7 * math.pi
A = 3.7e-12
MS = 1.4e5
ALPHA = 0.024
GAMMA = 2.211e5
OMEGA = math.tau * 13.9e9
L = 40e-9

# Specific to the 66-node, 13.9 GHz reference. The closest Gamma and
# Q=100 rad/m lines are only 6.79e-10 apart (observed CPU error <3.42e-11).
REFERENCE_MULTIPLIER_ABS_TOL = 2.5e-10


def build(mesh):
    """Assemble full real element matrices before identifying a signed seam."""
    operators, nodes, mc, sizes = assemble(mesh, MS, A, period=L)
    if sizes != (66, 220, 60, 30, 25, 242):
        raise ValueError("unexpected P1/P2 reference mesh")
    if not abs(mc.sum() / (L * (8e-9) ** 2) - 1) < 1e-10:
        raise ValueError("lumped magnetic volume differs from the reference cell")
    return operators, nodes, mc


def cross(x):
    a, b, c = np.moveaxis(x, -1, 0)
    z = np.zeros_like(a)
    return np.stack((z, -c, b, c, z, -a, -b, a, z), axis=-1).reshape((*x.shape[:-1], 3, 3))


def block(x):
    return (np.eye(len(x))[:, None, :, None] * x[:, :, None, :]).reshape(3 * len(x), 3 * len(x))


def field(m, phase, a0):
    ext = np.stack(
        (1000 * np.cos(phase), 1000 * np.sin(phase), np.full_like(phase, 0.32 / MU)), axis=-1
    )
    return (m.reshape(*m.shape[:-2], -1) @ a0.T).reshape(m.shape) + ext[..., None, :]


def rhs(m, h):
    v = np.cross(m, h)
    return -GAMMA / ((1 + ALPHA**2) * OMEGA) * (v + ALPHA * np.cross(m, v))


def jac(m, h, aq):
    """Cartesian derivative of the complete explicit Gilbert velocity."""
    cm = block(cross(m))
    dh = cm @ aq - block(cross(h))
    return (
        -GAMMA / ((1 + ALPHA**2) * OMEGA) * (dh + ALPHA * (cm @ dh - block(cross(np.cross(m, h)))))
    )


def orbit(a0, ngrid=17):
    # Solve the exact nonlinear Gilbert equation in the north chart, using
    # Cartesian x,y rather than the native equal-area coordinates.
    n = len(a0) // 3
    theta = math.tau * np.arange(ngrid) / ngrid
    freqs = np.fft.fftfreq(ngrid) * ngrid
    D = np.fft.ifft(1j * freqs[:, None] * np.fft.fft(np.eye(ngrid), axis=0), axis=0).real
    d = np.kron(D, np.eye(2 * n))
    m = np.zeros((ngrid, n, 3))
    xy = np.flatnonzero(np.arange(3 * n) % 3 != 2)
    for it in range(12):
        m[:, :, 2] = np.sqrt(1 - np.sum(m[:, :, :2] ** 2, axis=-1))
        h = field(m, theta, a0)
        e = (D @ m.reshape(ngrid, -1)).reshape(m.shape) - rhs(m, h)
        if np.max(abs(e)) < 2e-13:
            break
        blocks = []
        for u, v in zip(m, h):
            B = np.eye(3 * n)[:, xy]
            B[2::3] = ((-u[:, :2] / u[:, 2:])[:, None, :] * np.eye(n)[:, :, None]).reshape(n, 2 * n)
            blocks.append(jac(u, v, a0)[xy] @ B)
        dx = solve(d - block_diag(*blocks), -e[:, :, :2].ravel())
        m[:, :, :2] += dx.reshape(ngrid, n, 2)
    if not np.max(abs(e)) < 2e-13:
        raise ValueError("Cartesian Gilbert orbit did not converge")
    modes = np.fft.fft(m, axis=0).reshape(ngrid, -1) / ngrid

    def eval_m(theta, order=0):
        v = np.exp(1j * np.asarray(theta)[..., None] * freqs) * (1j * freqs) ** order
        return (v @ modes).real.reshape((*np.shape(theta), n, 3))

    dense = math.tau * np.arange(103) / 103
    sample = eval_m(dense)
    dm = eval_m(dense, 1)
    verify = rel(dm, rhs(sample, field(sample, dense, a0)))
    norm = float(np.max(abs(np.linalg.norm(sample, axis=-1) - 1)))
    if not (verify < 1e-8 and norm < 2e-10):
        raise ValueError("independent orbit fails the dense Gilbert or unit-length check")
    return eval_m, dict(
        iterations=it, defect=verify, norm=norm, max_angle=float(np.max(np.arccos(sample[:, :, 2])))
    )


def nonlinear_closure(traj, a0):
    ref = traj(0.0)

    def step(t, x):
        m = x.reshape(ref.shape)
        return rhs(m, field(m, t, a0)).ravel()

    sol = solve_ivp(step, (0.0, math.tau), ref.ravel(), method="DOP853", rtol=2e-11, atol=2e-14)
    err = rel(sol.y[:, -1], ref.ravel())
    if not (sol.success and err < 1e-9):
        raise ValueError("direct time integration fails to close the orbit")
    return err


def monodromy(traj, a0, aq, rtol=3e-11):
    m0 = traj(0.0)
    v = np.cross(m0, [0.0, 1.0, 0.0])
    v /= np.linalg.norm(v, axis=1)[:, None]
    basis = block_diag(*np.stack([v, np.cross(m0, v)], axis=-1))

    # Evolve all independent tangent directions in 3D. No Hill matrices
    # or transport coefficients enter this full-period time integration.
    def step(t, x):
        m = traj(t)
        h = field(m, t, a0)
        return (jac(m, h, aq) @ x.reshape(basis.shape)).ravel()

    sol = solve_ivp(
        step,
        (0.0, math.tau),
        basis.astype(aq.dtype).ravel(),
        method="DOP853",
        rtol=rtol,
        atol=rtol * 0.003,
        t_eval=[math.tau],
    )
    if not sol.success:
        raise ValueError("tangent propagation failed")
    end = sol.y[:, -1].reshape(basis.shape)
    leak = rel(end, basis @ (basis.T @ end))
    val = np.linalg.eigvals(basis.T @ end)
    top = val[np.argsort(-abs(val))[:6]]
    return top, dict(
        nfev=sol.nfev,
        leak=leak,
        radius=float(max(abs(top))),
        eig=np.stack((top.real, top.imag), axis=-1).tolist(),
    )


def recompute(mesh, stored, spectra):
    """Compare every magnetic sample and six leading complex roots per Q."""
    ops, nodes, _ = build(mesh)
    exchange, demag, _ = ops(0.0)
    field0 = (exchange + demag).real
    trajectory, diagnostics = orbit(field0)
    closure = nonlinear_closure(trajectory, field0)
    reference = trajectory(math.tau * np.arange(32) / 32)
    maximum_m = float(np.max(np.abs(stored[:, nodes] - reference)))
    if not math.isfinite(maximum_m) or maximum_m > 2e-8:
        raise ValueError(f"saved phase samples differ from nonlinear collocation by {maximum_m}")
    for pair in mesh["periodic_node_pairs"]:
        if not np.array_equal(stored[:, pair["node_a"]], stored[:, pair["node_b"]]):
            raise ValueError("the saved periodic base orbit jumps across the cell seam")
    error = 0.0
    leakage = 0.0
    weak = 0.0
    for q, pairs in spectra.items():
        eq, dq, proof = ops(q)
        matrix = eq + dq
        top, report = monodromy(trajectory, field0, matrix if q else matrix.real)
        saved = np.array([complex(x, y) for x, y in pairs])
        cost = abs(top[:, None] - saved[None, :])
        if cost.shape != (6, 6) or not np.isfinite(cost).all():
            raise ValueError("incomplete independent Floquet spectrum")
        rows, cols = linear_sum_assignment(cost)
        error = max(error, float(cost[rows, cols].max()))
        leakage = max(leakage, report["leak"])
        weak = max(weak, *proof.values())
    if leakage > 1e-9 or error > REFERENCE_MULTIPLIER_ABS_TOL:
        raise ValueError(f"direct monodromy disagrees with Hill: {error=}, {leakage=}")
    return {
        "maximum_weak_form_error": weak,
        "reference_llg_residual": diagnostics["defect"],
        "orbit_closure_error": closure,
        "maximum_magnetization_error": maximum_m,
        "tangency_leakage": leakage,
        "recomputed_multiplier_error": error,
    }
