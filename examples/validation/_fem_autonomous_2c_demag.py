"""Cartesian collocation and time-domain monodromy of a finite 2C sample.

The motion callback returns the full LLGS divided by a fixed rate. This
reference uses neither the native orbit coefficients nor the Hill generator.
"""

import math

import numpy as np
from scipy.integrate import solve_ivp
from scipy.linalg import block_diag, solve

if __package__:
    from ._fem_p1_p2_reference import assemble, rel
else:
    from _fem_p1_p2_reference import assemble, rel


def operators(mesh, ms, aex, ids, volume, exchange):
    sector, nodes, mass, sizes = assemble(mesh, ms, aex)
    if sizes != (24, 76, 12, 10, 10, 85) or not np.array_equal(nodes, ids):
        raise ValueError("unexpected finite P1/P2 reference mesh")
    ex, dem, _ = sector(0.0)
    if rel(ex, np.kron(exchange, np.eye(3))) > 1e-12 or rel(mass, volume) > 1e-12:
        raise ValueError("P1 exchange or magnetic mass disagrees with the scalar assembly")
    if np.max(abs(dem.imag)) != 0.0 or np.max(abs(ex.imag)) != 0.0:
        raise ValueError("a finite magnetic field must be real")
    return ex.real + dem.real


def jacobian(m, motion):
    h = 1e-25
    d = len(m) * 3
    return (
        (motion(m[None, :, :] + 1j * h * np.eye(d).reshape(-1, len(m), 3)).imag / h).reshape(d, d).T
    )


def collocation(motion, n, cone=math.pi / 6, ngrid=25):
    """Solve for x,y and the dimensionless frequency with mean y(0)=0."""
    if ngrid < 3 or ngrid % 2 == 0:
        raise ValueError("Cartesian collocation requires an odd grid")
    theta = math.tau * np.arange(ngrid) / ngrid
    freqs = np.fft.fftfreq(ngrid) * ngrid
    dt = np.fft.ifft(1j * freqs[:, None] * np.fft.fft(np.eye(ngrid), axis=0), axis=0).real
    d = np.kron(dt, np.eye(2 * n))
    m = np.zeros((ngrid, n, 3))
    m[:, :, 0] = np.sin(cone) * np.cos(theta[:, None])
    m[:, :, 1] = np.sin(cone) * np.sin(theta[:, None])
    w = 0.6 + 0.4 * np.cos(cone)
    xy = np.flatnonzero(np.arange(3 * n) % 3 != 2)
    for it in range(20):
        if np.max(np.sum(m[:, :, :2] ** 2, axis=-1)) >= 1:
            raise ValueError("finite CPP trajectory left the north chart")
        m[:, :, 2] = np.sqrt(1 - np.sum(m[:, :, :2] ** 2, axis=-1))
        mt = (dt @ m.reshape(ngrid, -1)).reshape(m.shape)
        e = w * mt - motion(m)
        gauge = np.mean(m[0, :, 1])
        a = np.r_[e[:, :, :2].ravel(), gauge]
        if np.max(abs(a)) < 2e-12:
            break
        blocks = []
        for u in m:
            B = np.eye(3 * n)[:, xy]
            B[2::3] = ((-u[:, :2] / u[:, 2:])[:, None, :] * np.eye(n)[:, :, None]).reshape(n, 2 * n)
            blocks.append(jacobian(u, motion)[xy] @ B)
        W = np.zeros((len(a), len(a)))
        W[:-1, :-1] = w * d - block_diag(*blocks)
        W[:-1, -1] = mt[:, :, :2].ravel()
        W[-1, 1 : 2 * n : 2] = 1 / n
        dx = solve(W, -a)
        m[:, :, :2] += dx[:-1].reshape(ngrid, n, 2)
        w += dx[-1]
    if np.max(abs(a)) > 2e-11:
        raise ValueError(("convergence", np.max(abs(a))))
    modes = np.fft.fft(m, axis=0).reshape(ngrid, -1) / ngrid

    def eval_m(theta, order=0):
        v = np.exp(1j * np.asarray(theta)[..., None] * freqs) * (1j * freqs) ** order
        return (v @ modes).real.reshape((*np.shape(theta), n, 3))

    dense = math.tau * np.arange(117) / 117
    sample = eval_m(dense)
    dm = eval_m(dense, 1)
    verify = rel(w * dm, motion(sample))
    norm = float(np.max(abs(np.linalg.norm(sample, axis=-1) - 1)))
    if not (verify < 1e-9 and norm < 2e-10 and w > 0.0):
        raise ValueError("Cartesian solve failed independent full LLGS validation")
    return eval_m, w, verify


def align(traj, frames):
    """Remove only one common phase via the first circular harmonic."""
    theta = math.tau * np.arange(len(frames)) / len(frames)

    def harmonic(m):
        return np.mean((m[..., 0] + 1j * m[..., 1]) * np.exp(-1j * theta[:, None]))

    a, b = harmonic(frames), harmonic(traj(theta))
    if min(abs(a), abs(b)) < 0.1:
        raise ValueError("unresolved circular harmonic for phase alignment")
    phase = float(np.angle(a / b))
    return lambda t: traj(t + phase)


def direct(traj, motion, w, rtol=2e-10):
    """Propagate the nonlinear state and all 2N tangent columns over one period."""
    initial = traj(0.0)
    v = np.cross(initial, [0.0, 1.0, 0.0])
    v /= np.linalg.norm(v, axis=1)[:, None]
    basis = block_diag(*np.stack([v, np.cross(initial, v)], axis=-1))
    u0 = np.column_stack((initial.ravel(), basis))

    def step(t, x):
        u = x.reshape(u0.shape)
        m = u[:, 0].reshape(initial.shape)
        f = motion(m)
        jvp = jacobian(m, motion) @ u[:, 1:]
        return (np.column_stack((f.ravel(), jvp)) / w).ravel()

    sol = solve_ivp(
        step,
        (0.0, math.tau),
        u0.ravel(),
        method="DOP853",
        rtol=rtol,
        atol=rtol * 0.008,
        t_eval=np.arange(1, 33) * math.tau / 32,
    )
    if not sol.success:
        raise ValueError(sol.message)
    array = sol.y.T.reshape(len(sol.t), *u0.shape)
    end = array[-1, :, 1:]
    leak = rel(end, basis @ (basis.T @ end))
    val = np.linalg.eigvals(basis.T @ end)
    top = val[np.argsort(-abs(val))]
    propagated = array[:, :, 0].reshape(32, len(initial), 3)
    if not (leak < 1e-8 and np.max(abs(propagated - traj(sol.t))) < 1e-8):
        raise ValueError("3D LLGS propagation leaves the periodic orbit or tangent space")
    return top, float(leak)
