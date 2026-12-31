"""Bloch demagnetizing Fourier symbols for centered, truncated XY images."""

from itertools import product
import math

import numpy as np
from scipy import fft

# Cartesian tensor order matches Fullmag's Newell kernels.
_COMPONENTS = ((0, 0), (1, 1), (2, 2), (0, 1), (0, 2), (1, 2))


def _ratio(a, b):
    return np.divide(a, b, out=np.zeros_like(a), where=b != 0)


def _newell(x, y, z):
    """Primitives on the unit cubic mesh, evaluated at signed corners."""
    xx, yy, zz = x*x, y*y, z*z
    r = np.sqrt(xx+yy+zz)
    ax = np.arctan(_ratio(y*z, x*r))
    ay = np.arctan(_ratio(x*z, y*r))
    az = np.arctan(_ratio(x*y, z*r))
    sx = np.arcsinh(_ratio(x, np.sqrt(yy+zz)))
    sy = np.arcsinh(_ratio(y, np.sqrt(xx+zz)))
    sz = np.arcsinh(_ratio(z, np.sqrt(xx+yy)))
    xyz = x*y*z

    def diag(a, b, c, sb, sc, angle):
        return ((2*a*a-b*b-c*c)*r/6 + b*(c*c-a*a)*sb/2
                + c*(b*b-a*a)*sc/2 - xyz*angle)

    def off(a, b, c, sa, sb, sc, ta, tb, tc):
        return (-a*b*r/3 + xyz*sc + b*(3*c*c-b*b)*sa/6 + a*(3*c*c-a*a)*sb/6
                - c**3*tc/6 - b*b*c*tb/2 - a*a*c*ta/2)

    return np.array([
        diag(x, y, z, sy, sz, ax), diag(y, x, z, sx, sz, ay), diag(z, y, x, sy, sx, az),
        off(x, y, z, sx, sy, sz, ax, ay, az), off(x, z, y, sx, sz, sy, ax, az, ay),
        off(y, z, x, sy, sz, sx, ay, az, ax),
    ])


def _near_table(extent):
    # The six corner differences collapse into three second differences for
    # identical cubes. Reflect after integration to preserve exact odd zeros.
    z, y, x = np.indices(extent, dtype=float)
    table = np.zeros((6, *extent))
    compensation = np.zeros_like(table)
    for dx, dy, dz in product((-1, 0, 1), repeat=3):
        factor = math.prod(2 if s == 0 else -1 for s in (dx, dy, dz))
        term = factor * _newell(x+dx, y+dy, z+dz) - compensation
        updated = table + term
        compensation = (updated - table) - term
        table = updated
    return table / (4*np.pi)


def _image_terms(x, y, z, near):
    """Return real tensor values for a tile of signed displacements."""
    r2 = x*x + y*y + z*z
    sel = r2 < 40**2
    r2 = r2.astype(float)
    r2[sel] = np.inf
    w = 1 / (4 * np.pi * r2 * np.sqrt(r2))
    coords = x, y, z
    out = np.empty((x.shape[0], 6, x.shape[1]))
    local = [a[sel] for a in coords]
    exact = near[:, abs(local[2]), abs(local[1]), abs(local[0])]
    for j, (a, b) in enumerate(_COMPONENTS):
        term = w * ((a == b) - 3. * coords[a] * coords[b] / r2)
        if a != b:
            exact[j] *= np.sign(local[a]) * np.sign(local[b])
        term[sel] = exact[j]
        out[:, j] = term
    return out


class BlochTensor:
    """Build a bounded batch of k symbols without a dense cell-pair tensor."""

    def __init__(self, shape, step, images, wavevectors):
        self.shape = shape
        self.step = step
        self.images = images
        self.wavevectors = np.asarray(wavevectors, dtype=float)
        nz, ny, nx = shape
        ix, iy = images
        self._near = _near_table((min(nz, 40), min(iy*ny + ny//2 + 1, 40),
                                  min(ix*nx + nx//2 + 1, 40)))
        self._offset = -1
        self._batch = None

    def symbol(self, index):
        """Real in Fourier space by inversion plus complex conjugation."""
        if index < 0 or index >= len(self.wavevectors):
            raise IndexError("Wavevector index outside the specified path")
        if self._batch is None or not self._offset <= index < self._offset + len(self._batch):
            self._batch = self._assemble(self.wavevectors[index:index+8])
            self._offset = index
        return self._batch[index-self._offset]

    def _assemble(self, vectors):
        nz, ny, nx = self.shape
        ix, iy = self.images
        z, y, x = np.indices((nz, 2*(ny//2)+1, 2*(nx//2)+1))
        x, y = x - nx//2, y - ny//2
        kx, ky = (vectors * self.step).T
        rx, ry = np.meshgrid(np.arange(-ix, ix+1)*nx, np.arange(-iy, iy+1)*ny)
        rx, ry = rx.ravel()[:, None], ry.ravel()[:, None]
        angle = kx[:, None]*rx.T + ky[:, None]*ry.T
        # The geometric images only depend on integer displacements. Evaluate
        # Newell once per tile for a batch of k points, then phase the sum.
        weights = np.vstack((np.cos(angle), np.sin(angle)))
        batch = np.empty((len(vectors), 6, x.size), dtype=complex)
        width = max(1, 262144 // rx.size)
        for start in range(0, x.size, width):
            tile = slice(start, start + width)
            dx, dy, dz = x.ravel()[tile], y.ravel()[tile], z.ravel()[tile]
            values = _image_terms(dx+rx, dy+ry, np.broadcast_to(dz, (rx.size, dx.size)), self._near)
            re, im = np.split(weights @ values.reshape(rx.size, -1), 2)
            batch[:, :, tile] = (re + 1j*im).reshape(len(vectors), 6, -1)
        batch = batch.reshape(len(vectors), 6, *x.shape)
        batch *= np.exp(1j*(kx[:, None, None]*x[0] + ky[:, None, None]*y[0]))[:, None, None]
        # Average both Nyquist representatives, *after* applying their phases.
        if nx % 2 == 0:
            batch[..., 0] = 0.5 * (batch[..., 0] + batch[..., -1])
        if ny % 2 == 0:
            batch[..., 0, :] = 0.5 * (batch[..., 0, :] + batch[..., -1, :])
        pz = 1 if nz == 1 else fft.next_fast_len(2*nz)
        symbols = np.empty((len(vectors), 6, pz, ny, nx))
        for i, kernel in enumerate(batch):
            grid = np.zeros((6, pz, ny, nx), dtype=complex)
            grid[:, :nz] = fft.ifftshift(kernel[:, :, :ny, :nx], axes=(-2, -1))
            if nz > 1:
                grid[:, 1-nz:] = grid[:, nz-1:0:-1]
                grid[4:, 1-nz:] *= -1
            symbol = fft.fftn(grid, axes=(-3, -2, -1), overwrite_x=True)
            if np.max(abs(symbol.imag)) > 1e-10:
                raise ArithmeticError("Bloch demagnetizing tensor lost reciprocity")
            symbols[i] = symbol.real
        return symbols
