"""Matrix-free complex Landau–Lifshitz operator on a masked cubic FDM grid."""

import numpy as np
from scipy import fft, sparse
from scipy.sparse import linalg as sla

MU0 = 4e-7 * np.pi


def exchange_matrix(mask, step, ms, aex, k):
    """Hermitian envelope Laplacian. Keep self-image bonds on one-cell axes."""
    ids = np.full(mask.shape, -1, dtype=int)
    ids[mask] = np.arange(mask.sum())
    pairs, phases = [], []
    for axis, wave in enumerate((0., k[1], k[0])):
        neighbor = np.roll(ids, -1, axis=axis)
        if axis == 0:
            neighbor[-1] = -1
        keep = mask & (neighbor >= 0)
        pairs.append((ids[keep], neighbor[keep]))
        phases.append(np.full(keep.sum(), np.exp(-1j*wave*step)))
    src, dst = np.concatenate(pairs, axis=1)
    phase = np.concatenate(phases)
    diag = -np.ones_like(phase)
    val = (2 * aex / (ms * step**2)) * np.r_[phase, phase.conj(), diag, diag]
    return sparse.coo_matrix(
        (val, (np.r_[src, dst, src, dst], np.r_[dst, src, src, dst])),
        shape=(int(mask.sum()),) * 2,
    ).tocsr()


class BlochOperator:
    """Static curvature from Gamma plus the dynamic field at the selected k."""

    def __init__(self, m0, mask, step, bias_t, ms, aex, tensor):
        self.mask = mask
        self.step, self.ms, self.aex, self.tensor = step, ms, aex, tensor
        self.ids = np.flatnonzero(mask)
        self.n = self.ids.size
        self.m = m0[mask].T.copy()
        if (not self.n or not np.isfinite(self.m).all()
                or not np.allclose(np.linalg.norm(self.m, axis=0), 1., atol=1e-8, rtol=0)):
            raise ValueError("Invalid equilibrium unit vectors")
        if np.any(tensor.wavevectors[0] != 0):
            raise ValueError("The equilibrium operator requires Gamma first")
        self.at(0)
        static = self.field(self.m)
        if np.max(abs(static.imag)) > 1e-10:
            raise ArithmeticError("Complex static field at Gamma")
        self.effective = static.real + np.asarray(bias_t)[:, None]
        self.torque = float(np.max(np.linalg.norm(np.cross(self.m.T, self.effective.T), axis=1)))
        if not np.isfinite(self.torque) or self.torque > 1e-6:
            raise ValueError(f"Nonstationary equilibrium, max |m × B_eff| = {self.torque:.5g} T")
        self.parallel = np.sum(self.m * self.effective, axis=0)
        axis = np.eye(3)[np.where(abs(self.m[2]) < 0.9, 2, 0)]
        e1 = np.cross(self.m.T, axis)
        e1 /= np.linalg.norm(e1, axis=1)[:, None]
        self.frame = np.stack((e1.T, np.cross(self.m.T, e1).T)).copy()
        self.K = sla.LinearOperator((2*self.n,)*2, matvec=self.stiffness, dtype=complex)

    def at(self, index):
        self.k = self.tensor.wavevectors[index]
        self.symbol = -MU0 * self.ms * self.tensor.symbol(index)
        self.exchange = exchange_matrix(self.mask, self.step, self.ms, self.aex, self.k)

    def field(self, v):
        grid = np.zeros((3, self.mask.size), dtype=complex)
        grid[:, self.ids] = v
        shape = self.symbol.shape[1:]
        mx, my, mz = fft.fftn(grid.reshape(3, *self.mask.shape), s=shape, axes=(1, 2, 3), overwrite_x=True)
        xx, yy, zz, xy, xz, yz = self.symbol
        field = np.array([xx*mx + xy*my + xz*mz, xy*mx + yy*my + yz*mz, xz*mx + yz*my + zz*mz])
        demag = fft.ifftn(field, axes=(1, 2, 3), overwrite_x=True)
        return demag.reshape(3, -1)[:, self.ids] + (self.exchange @ v.T).T

    def lift(self, q):
        return np.einsum("ajn,an->jn", self.frame, q.reshape(2, self.n))

    def stiffness(self, q):
        projected = np.einsum("ajn,jn->an", self.frame, self.field(self.lift(q)))
        return (self.parallel * q.reshape(2, self.n) - projected).reshape(-1)

    def rotate(self, q):
        return np.concatenate((-q[self.n:], q[:self.n]), axis=0)

    def preconditioner(self):
        # Restrict the shifted inverse of a full-film Laplacian to the magnetic
        # sites. The actual stiffness retains the free boundary of every hole.
        nz, ny, nx = self.mask.shape
        shape = (2, nz, ny, nx)
        kx, ky = self.k * self.step
        laplace = (
            np.sin(np.pi * fft.fftfreq(nx) - kx/2)**2
            + np.sin(np.pi * fft.fftfreq(ny) - ky/2)[:, None]**2
            + np.sin(np.pi * np.arange(nz)[:, None, None] / (2*nz))**2
        )
        scale = 1 / (0.25 + 8*self.aex/(self.ms*self.step**2)*laplace)

        def smooth(q):
            grid = np.zeros((2, self.mask.size), dtype=complex)
            grid[:, self.ids] = q.reshape(2, self.n)
            spectrum = fft.fft2(fft.dct(grid.reshape(shape), axis=1, norm="ortho"), overwrite_x=True)
            out = fft.idct(fft.ifft2(spectrum * scale, overwrite_x=True), axis=1, norm="ortho")
            return out.reshape(2, -1)[:, self.ids].reshape(-1)

        return sla.LinearOperator(self.K.shape, matvec=smooth, dtype=complex)


def solve_modes(op, gamma0, count):
    """Select the largest positive imaginary eigenvalues of K(k)^-1 J."""
    if not 1 <= count <= op.n:
        raise ValueError("Requested modes exceed the number of active sites")
    size = 2 * op.n
    rng = np.random.default_rng(1807)
    x, y = rng.normal(size=(2, size)) + 1j*rng.normal(size=(2, size))
    if abs(np.vdot(x, op.K @ y) - np.vdot(op.K @ x, y)) > 1e-11 * np.linalg.norm(x)*np.linalg.norm(y):
        raise ArithmeticError("Bloch stiffness failed the Hermitian check")
    if size <= 128:
        # Avoid ARPACK's small-system limits and resolve exact degeneracies.
        stiffness = op.K @ np.eye(size, dtype=complex)
        lowest = np.linalg.eigvalsh(stiffness)[0]
        if not np.isfinite(lowest) or lowest <= 1e-10:
            raise ValueError("Unstable or marginal equilibrium at the requested wavevector")
        values, vectors = np.linalg.eig(op.rotate(stiffness))
        fields = values.imag
        order = np.argsort(np.where(fields > 0, fields, np.inf))[:count]
    else:
        lowest, vec = sla.eigsh(op.K, which="SA", v0=x, k=1, tol=1e-6)
        error = np.linalg.norm(op.K @ vec[:, 0] - lowest[0] * vec[:, 0])
        if not np.isfinite(lowest[0]) or lowest[0] <= max(1e-10, error):
            raise ValueError("Unstable or marginal equilibrium at the requested wavevector")
        preconditioner = op.preconditioner()

        def inverse(v):
            q, status = sla.cg(op.K, op.rotate(v), M=preconditioner, rtol=2e-10, atol=0, maxiter=1000)
            if status != 0:
                raise ArithmeticError(f"Bloch CG did not converge (status {status})")
            return q

        operator = sla.LinearOperator((size, size), matvec=inverse, dtype=complex)
        values, vectors = sla.eigs(operator, k=count, which="LI", ncv=min(size, max(20, 2*count+8)),
                                   v0=y, tol=1e-10)
        fields = 1 / values.imag
        order = np.argsort(fields)
    if (not np.isfinite(fields[order]).all() or np.min(fields[order]) <= 0
            or np.max(abs(values[order].real / values[order].imag)) > 1e-7):
        raise ArithmeticError("Unresolved positive-frequency spectrum")
    modes = np.empty((count, op.n, 3), dtype=complex)
    residuals = np.empty(count)
    for i, index in enumerate(order):
        q = vectors[:, index] / np.linalg.norm(vectors[:, index])
        b = fields[index]
        residuals[i] = np.linalg.norm(op.rotate(op.K @ q) - 1j*b*q) / b
        mode = op.lift(q).T
        modes[i] = mode * np.exp(-1j * np.angle(mode.flat[np.abs(mode).argmax()]))
    tangent = np.max(abs(np.sum(modes * op.m.T, axis=-1)))
    if not np.isfinite(residuals).all() or max(residuals) > 1e-7 or tangent > 1e-10:
        raise ArithmeticError(f"LL residual {max(residuals)} or tangency {tangent} exceeds tolerance")
    return fields[order] * gamma0 / (2*np.pi*MU0), modes, residuals
