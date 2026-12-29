"""Matrix-free reference modes at Gamma for a masked, periodic FDM film.

The output is an independent analysis of a converged Fullmag snapshot.
The undamped LL convention is exp(+i omega t). Fields in this file are in T.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
from pathlib import Path
import sys
import time

import numpy as np
from scipy import fft, sparse
from scipy.sparse import linalg as sla

MU0 = 4e-7 * np.pi
COMPONENTS = ((0, 0), (1, 1), (2, 2), (0, 1), (0, 2), (1, 2))


# Portable run directories carry the checked-in oracle next to this script.
if not Path(__file__).with_name("verify_fdm_multilayer_independent_oracle.py").is_file():
    sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "scripts"))
from verify_fdm_multilayer_independent_oracle import independent_newell_tensor


def periodic_tensor(shape, cell_m, images):
    """Average over both cells, sum XY images and reflect the signed lags."""

    nz, ny, nx = shape
    cell = np.array(cell_m, dtype=float) / max(cell_m)
    dx, dy, dz = cell
    ix, iy = images
    scale = np.prod(cell) / (4 * np.pi)
    # Store only one octant including the even Nyquist representatives.
    y0, x0 = np.indices((ny // 2 + 1, nx // 2 + 1))
    quadrant = np.zeros((6, nz, *x0.shape))
    for iz in range(nz):
        for row in range(-iy, iy + 1):
            for col in range(-ix, ix + 1):
                x = (x0 + col * nx) * dx
                y = (y0 + row * ny) * dy
                z = np.full_like(x, iz * dz)
                r2 = x*x + y*y + z*z
                near = r2 < 40**2
                r2[near] = np.inf
                weight = scale / (r2 * np.sqrt(r2))
                coords = (x, y, z)
                for k, (a, b) in enumerate(COMPONENTS):
                    quadrant[k, iz] += weight * ((a == b) - 3 * coords[a] * coords[b] / r2)
                for j, i in zip(*np.nonzero(near)):
                    delta = (x[j, i], y[j, i], z[j, i])
                    quadrant[:, iz, j, i] += independent_newell_tensor(tuple(cell), tuple(cell), delta)

    # Open-z convolution requires 2*nz-1 lags. Full reflection makes the
    # Fourier symbol real even for xz and yz, which are odd in two axes.
    pz = 1 if nz == 1 else fft.next_fast_len(2 * nz)
    padded = np.zeros((6, pz, ny, nx))
    lag, sign = [], []
    for n in (nx, ny, pz):
        i = np.arange(n)
        mirror = (-i) % n
        lag.append(np.minimum(i, mirror))
        sign.append(np.sign(mirror - i))
    iz = np.nonzero(lag[2] < nz)[0]
    sel = np.ix_(lag[2][iz], lag[1], lag[0])
    parity = (sign[0][None, None, :], sign[1][None, :, None], sign[2][iz, None, None])
    for k, (a, b) in enumerate(COMPONENTS):
        values = quadrant[k][sel]
        padded[k, iz] = values if a == b else values * parity[a] * parity[b]
    return padded


def exchange_matrix(mask, cell_m, ms_am, aex_jm):
    """Graph Laplacian with one bond per positive face and no bond into voids."""
    ids = np.full(mask.shape, -1, dtype=int)
    ids[mask] = np.arange(mask.sum())
    pairs, factors = [], []
    for axis, step in enumerate(cell_m[::-1]):
        neighbor = np.roll(ids, -1, axis=axis)
        if axis == 0:
            neighbor[-1] = -1
        keep = mask & (neighbor >= 0) & (ids != neighbor)
        pairs.append((ids[keep], neighbor[keep]))
        factors.append(np.full(keep.sum(), 2 * aex_jm / (ms_am * step**2)))
    src, dst = np.concatenate(pairs, axis=1)
    g = np.concatenate(factors)
    matrix = sparse.coo_matrix(
        (np.r_[g, g, -g, -g], (np.r_[src, dst, src, dst], np.r_[dst, src, src, dst])),
        shape=(int(mask.sum()),) * 2,
    )
    return matrix.tocsr()


class GammaOperator:
    """Hessian with two transverse coordinates per active cell, in teslas."""

    def __init__(self, m0, mask, cell_m, bias_t, ms_am, aex_jm, images):
        if (mask.ndim != 3 or mask.dtype != np.bool_ or m0.shape != (*mask.shape, 3)
                or not mask.any() or not np.isfinite(m0).all()
                or not np.allclose(np.linalg.norm(m0[mask], axis=1), 1, rtol=0, atol=1e-8)):
            raise ValueError("Invalid magnetic mask or non-unit equilibrium")
        if (len(cell_m) != 3 or len(bias_t) != 3 or min(cell_m) <= 0 or ms_am <= 0
                or aex_jm <= 0 or not np.isfinite([*cell_m, *bias_t, ms_am, aex_jm]).all()
                or len(images) != 2 or not all(isinstance(n, int) and n >= 0 for n in images)):
            raise ValueError("Invalid material, grid or image count")
        self.mask = mask
        self.ids = np.flatnonzero(mask)
        self.m = m0[mask].T.copy()
        self.n = self.m.shape[1]
        self.shape = mask.shape
        self.exchange_weights = 2 * aex_jm / (ms_am * np.square(cell_m))
        self.exchange = exchange_matrix(mask, cell_m, ms_am, aex_jm)
        kernel = periodic_tensor(mask.shape, cell_m, images)
        self.padding = kernel.shape[1:]
        transformed = fft.rfftn(kernel, axes=(1, 2, 3))
        if np.max(np.abs(transformed.imag)) > 1e-11:
            raise ValueError("Demagnetizing convolution lost inversion symmetry")
        self.symbol = -MU0 * ms_am * transformed.real.copy()
        self.b_ex = (self.exchange @ self.m.T).T
        self.b_demag = self.demag(self.m)
        self.b_eff = self.b_ex + self.b_demag + np.asarray(bias_t)[:, None]
        self.torque = np.max(np.linalg.norm(np.cross(self.m.T, self.b_eff.T), axis=1))
        self.parallel = np.sum(self.m * self.b_eff, axis=0)
        # Use a smooth transverse frame around in-plane equilibria.
        axis = np.eye(3)[np.where(np.abs(self.m[2]) < 0.9, 2, 0)]
        e1 = np.cross(self.m.T, axis)
        e1 /= np.linalg.norm(e1, axis=1)[:, None]
        self.frame = np.stack((e1.T, np.cross(self.m.T, e1).T)).copy()
        self.K = sla.LinearOperator((2 * self.n,) * 2, matvec=self.stiffness, dtype=float)

    def demag(self, v):
        grid = np.zeros((3, np.prod(self.shape)))
        grid[:, self.ids] = v
        mx, my, mz = fft.rfftn(grid.reshape(3, *self.shape), s=self.padding, axes=(1, 2, 3))
        xx, yy, zz, xy, xz, yz = self.symbol
        field = np.array([xx*mx + xy*my + xz*mz, xy*mx + yy*my + yz*mz, xz*mx + yz*my + zz*mz])
        real = fft.irfftn(field, s=self.padding, axes=(1, 2, 3), overwrite_x=True)
        return real.reshape(3, -1)[:, self.ids]

    def lift(self, q):
        return np.einsum("ajn,an->jn", self.frame, q.reshape(2, self.n))

    def stiffness(self, q):
        if np.iscomplexobj(q):
            return self.stiffness(q.real) + 1j * self.stiffness(q.imag)
        delta = self.lift(q)
        derivative = self.demag(delta) + (self.exchange @ delta.T).T
        projected = np.einsum("ajn,jn->an", self.frame, derivative)
        return (self.parallel * q.reshape(2, self.n) - projected).reshape(-1)

    def rotate(self, q):
        return np.concatenate((-q[self.n:], q[:self.n]))


def film_preconditioner(op):
    """Spectral inverse of exchange plus a positive field shift on a full film.

    The restriction of this inverse to the active sites is positive definite.
    Only CG uses the padding across the hole. The LL operator retains free faces.
    """
    nz, ny, nx = op.shape
    weights = op.exchange_weights
    shape = (2, nz, ny, nx)
    laplace = (
        4 * weights[0] * np.sin(np.pi * fft.rfftfreq(nx))**2
        + 4 * weights[1] * np.sin(np.pi * fft.fftfreq(ny))[:, None]**2
        + 4 * weights[2] * np.sin(np.pi * np.arange(nz)[:, None, None] / (2*nz))**2
    )
    scale = 1 / (0.25 + laplace)

    def smooth(q):
        grid = np.zeros((2, nz*ny*nx))
        grid[:, op.ids] = q.reshape(2, op.n)
        spectrum = fft.rfft2(fft.dct(grid.reshape(shape), axis=1, norm="ortho"))
        smooth_grid = fft.idct(fft.irfft2(spectrum * scale, s=(ny, nx)), axis=1, norm="ortho")
        return smooth_grid.reshape(2, -1)[:, op.ids].reshape(-1)

    return sla.LinearOperator(op.K.shape, matvec=smooth, dtype=float)


def solve_modes(op, gamma0, count, *, tolerance_t=1e-6):
    """Apply K^-1 J with CG. Keep the positive-frequency half of each pair."""
    if not np.isfinite(gamma0) or gamma0 <= 0 or not 1 <= count <= op.n - 3:
        raise ValueError("Invalid gyromagnetic constant or mode count")
    if not np.isfinite(op.torque) or not 0 < tolerance_t <= 1e-6 or op.torque > tolerance_t:
        raise ValueError(f"Nonstationary equilibrium, max torque {op.torque:.5g} T")
    rng = np.random.default_rng(1807)
    size = 2 * op.n
    x, y = rng.normal(size=(2, size))
    if abs(x @ (op.K @ y) - y @ (op.K @ x)) > 1e-11 * np.linalg.norm(x) * np.linalg.norm(y):
        raise ValueError("Stiffness failed reciprocity check")
    lowest, vec = sla.eigsh(op.K, which="SA", v0=x, k=1, tol=1e-7)
    error = np.linalg.norm(op.K @ vec[:, 0] - lowest[0] * vec[:, 0])
    print(f"Smallest stiffness {lowest[0]:.10g} T, Ritz residual {error:.3g} T", flush=True)
    if not np.isfinite(lowest[0]) or lowest[0] <= max(1e-10, error):
        raise ValueError("Unstable or marginal equilibrium")
    preconditioner = film_preconditioner(op)
    calls = 0

    def inverse(v):
        nonlocal calls
        q, status = sla.cg(op.K, op.rotate(v), M=preconditioner, rtol=2e-11, atol=0, maxiter=1000)
        if status != 0:
            raise ArithmeticError(f"CG did not converge (status {status})")
        calls += 1
        if calls % 25 == 0:
            print(f"Arnoldi products {calls}", flush=True)
        return q

    operator = sla.LinearOperator((size, size), matvec=inverse, dtype=float)
    wanted = 2 * (count + 1)
    values, vectors = sla.eigs(
        operator, k=wanted, which="LM", ncv=min(size, 2*wanted+12), v0=y, tol=1e-10,
    )
    if not np.isfinite(values).all() or np.max(np.abs(values.real / values.imag)) > 1e-7:
        raise ArithmeticError("Nonoscillatory or unresolved eigenvalue")
    selection = np.flatnonzero(values.imag > 0)
    if len(selection) != wanted // 2:
        raise ArithmeticError("Unpaired spectrum")
    order = selection[np.argsort(-values.imag[selection])[:count]]
    modes = np.zeros((count, *op.shape, 3), dtype=complex)
    fields = 1 / values.imag[order]
    residuals = np.empty(count)
    for i, index in enumerate(order):
        q = vectors[:, index] / np.linalg.norm(vectors[:, index])
        residuals[i] = np.linalg.norm(op.rotate(op.K @ q) - 1j * fields[i] * q) / fields[i]
        delta = op.lift(q).T
        delta *= np.exp(-1j * np.angle(delta.flat[np.abs(delta).argmax()]))
        modes[i, op.mask] = delta
    tangent = np.max(np.abs(np.sum(modes[:, op.mask] * op.m.T, axis=-1)))
    if not np.all(np.isfinite(residuals)) or max(residuals) > 1e-7 or tangent > 1e-10:
        raise ArithmeticError(f"Failed LL residual {max(residuals)} or tangency {tangent}")
    checks = dict(stiffness_min_ritz_t=float(lowest[0]), stiffness_residual_t=float(error),
                  max_tangency_error=float(tangent), arnoldi_products=calls)
    return fields * gamma0 / (2 * np.pi * MU0), modes, residuals, checks


def spectrum_line(frequencies_hz, weights, width_hz=40e6):
    """Sum peak-normalized Lorentzians for display, independent of damping."""
    f = np.asarray(frequencies_hz, dtype=float)
    w = np.asarray(weights, dtype=float)
    if (f.ndim != 1 or f.size == 0 or f.size > 400 or w.shape != f.shape
            or not np.isfinite(f).all() or not np.isfinite(w).all()
            or np.any(f <= 0) or np.any(w < 0) or np.any(np.diff(f) < 0)
            or not np.isfinite(width_hz) or width_hz <= 0):
        raise ValueError("Expected 1 to 400 ordered positive frequencies, nonnegative weights and a positive FWHM")
    # Keep every peak center and stay within the 4000-row Analyze Studio request.
    grid = np.linspace(max(0, f[0] - 8*width_hz), f[-1] + 8*width_hz, 3600)
    grid = np.unique(np.concatenate((grid, f)))
    curve = np.zeros_like(grid)
    for center, amplitude in zip(f, w):
        curve += amplitude / (1 + (2*(grid-center)/width_hz)**2)
    return grid, curve


def write_outputs(destination, op, m0, cell_m, bias_t, metadata, frequencies, modes, residuals):
    """Export all layers in C-order (mode, z, y, x, Cartesian component)."""
    mask = op.mask
    nz, ny, nx = mask.shape
    x = (np.arange(nx) - (nx - 1) / 2) * cell_m[0]
    y = (np.arange(ny) - (ny - 1) / 2) * cell_m[1]
    near = mask & (np.hypot(x, y[:, None]) < metadata["diameter_m"]/2 + 25e-9)
    power = np.sum(abs(modes)**2, axis=-1)
    norm = power.sum(axis=(1, 2, 3))
    weight = abs(modes[..., 1].sum(axis=(1, 2, 3)))**2 / (op.n * norm)
    ring = power[:, near].sum(axis=1) / norm
    width_hz = 40e6
    grid, curve = spectrum_line(frequencies, weight, width_hz)
    metadata.update(display_fwhm_hz=width_hz, display_profile="Lorentzian, unit peak",
                    n_active=op.n, n_dof=2*op.n, ring_width_m=25e-9,
                    ring_active_fraction=float(near.sum()/op.n), max_residual=float(max(residuals)),
                    frequencies_hz=frequencies.tolist(), bias_t=list(bias_t), cell_m=list(cell_m),
                    axis_order=["mode", "z", "y", "x", "xyz"], time_convention="exp(+i omega t)")
    destination.mkdir(parents=True, exist_ok=True)
    with (destination / "modes.npz").open("xb") as stream:
        np.savez_compressed(stream, mask=mask, m0=m0, modes=modes, frequencies_hz=frequencies,
                            residuals=residuals, cell_m=cell_m, bias_t=bias_t, wy=weight, ring=ring,
                            diameter_m=metadata["diameter_m"], ms_am=metadata["ms_am"],
                            aex_jm=metadata["aex_jm"])
    with (destination / "spectrum.csv").open("x", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(["mode", "frequency_GHz", "relative_residual", "Wy_percent", "ring25_percent"])
        for i, f in enumerate(frequencies):
            writer.writerow([i+1, f/1e9, residuals[i], 100*weight[i], 100*ring[i]])
            print(f"M{i+1:02d} {f/1e9:.8f} GHz  r={residuals[i]:.2e}  "
                  f"Wy={100*weight[i]:.6g}%  ring={100*ring[i]:.3f}%")
    with (destination / "gamma_line.csv").open("x", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(["Frequency (GHz)", "Uniform y (%)"])
        writer.writerows(zip(grid / 1e9, 100*curve))
    with (destination / "verification.json").open("x", encoding="utf-8") as stream:
        json.dump(metadata, stream, indent=2, allow_nan=False)
        stream.write("\n")


def read_equilibrium(bundle):
    """Check that the run matches the reference cell and recover the same final frame."""
    import zarr

    base = bundle / "artifacts"
    stage = base / "relax.zarr/stages/stage_0000_relax"

    def read(path):
        return json.loads(path.read_text(encoding="utf-8"))

    meta = read(base / "metadata.json")
    plan = meta["execution_plan"]["backend_plan"]
    provenance = meta["execution_provenance"]["fdm_gpu_execution_receipt"]
    completion = read(stage / "manifest.json")["completion"]
    pbc = read(base / "mesh/fdm_pbc_provenance.v1.json")["resolved"]
    final = read(base / "m_final.json")
    cell = tuple(plan["cell_size"])
    shape = tuple(reversed(plan["grid"]["cells"]))
    mask = np.array(final["layout"]["active_mask"]).reshape(shape)
    images = pbc["periodic_images"]["resolved_image_counts"]
    bias = np.asarray(plan["external_field"]) * MU0
    material = plan["material"]
    ms_am = material["saturation_magnetisation"]
    aex_jm = material["exchange_stiffness"]
    gamma0 = plan["gyromagnetic_ratio"]
    if (meta["status"] != "completed" or not completion["converged"]
            or completion["reason"] != "torque" or provenance["executed"] != "cuda_fdm"
            or provenance["precision"] != "double" or provenance["executed_host_operator_mask"] != 0
            or not plan["enable_exchange"] or not plan["enable_demag"]
            or plan["boundary_correction"] != "none" or plan["exchange_bc"] != "neumann"
            or pbc["axes"] != [True, True, False] or images != [16, 16, 0]
            or pbc["executed_fft_kernel"] != "tensor_fft_newell_periodic_xy_centered"):
        raise ValueError("Expected a converged, centered XY FP64 CUDA FDM relaxation")
    angle = np.deg2rad(0.001)
    if (shape != (4, 100, 100) or cell != (5e-9,)*3 or ms_am != 8e5 or aex_jm != 13e-12
            or gamma0 != 2.211e5 or not np.allclose(bias, 0.05*np.array([np.cos(angle), np.sin(angle), 0]),
                                                     rtol=0, atol=1e-14)):
        raise ValueError("Grid, material or bias differs from the Py reference")
    y, x = np.indices(shape[1:]) - 49.5
    diameters = [d for d in (100, 200) if np.array_equal(
        mask, np.broadcast_to(x*x + y*y >= (d/10)**2, shape))]
    if len(diameters) != 1 or not np.array_equal(mask.ravel(), plan["active_mask"]):
        raise ValueError("Expected a centered through-hole of diameter 100 or 200 nm")

    def snapshot(key):
        path = stage / "fields" / key
        attrs = read(path / ".zattrs")
        unit = "dimensionless" if key == "m" else "A/m"
        if (attrs["storage_layout"] != "soa_component_major" or attrs["component_order"] != "xyz"
                or attrs["unit"] != unit or attrs["quantity"] != key):
            raise ValueError(f"Unexpected storage or units for {key}")
        values = zarr.open_array(str(path), mode="r")[-1]
        if values.dtype != np.float64 or not np.isfinite(values).all():
            raise ValueError(f"Invalid FP64 data for {key}")
        return np.moveaxis(values.reshape(3, *shape), 0, -1)

    m0 = snapshot("m")
    if not np.allclose(m0, np.array(final["values"]).reshape(m0.shape), rtol=0, atol=1e-14):
        raise ValueError("Zarr frame differs from the final magnetization")
    op = GammaOperator(m0, mask, cell, bias, ms_am, aex_jm, tuple(images[:2]))
    errors = {}
    for key, field in (("H_ex", op.b_ex), ("H_demag", op.b_demag), ("H_eff", op.b_eff)):
        errors[key] = float(np.max(np.abs(field - MU0 * snapshot(key)[mask].T)))
        if not np.isfinite(errors[key]) or errors[key] > 1e-9:
            raise ValueError(f"{key} mismatch in T: {errors[key]}")
    print(f"Field errors in T: {errors}, max torque {op.torque:.7g} T", flush=True)
    metadata = dict(
        reference=bundle.name, build=meta["build_identity"], input_hash=meta["source_hash"],
        requested=meta["requested_execution"], device=provenance["device"],
        executed=provenance["executed"], precision=provenance["precision"], step=final["step"],
        kernel=pbc["executed_fft_kernel"], images=images, relaxation=completion,
        max_torque_t=float(op.torque), field_max_abs_error_t=errors, diameter_m=diameters[0]*1e-9,
        ms_am=ms_am, aex_jm=aex_jm, gamma0_m_per_as=gamma0, analysis="CPU FP64, undamped LL",
        m0_sha256=hashlib.sha256(m0.astype("<f8").tobytes()).hexdigest(),
    )
    return op, m0, cell, bias, metadata


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bundle", type=Path, help="Fullmag py_gamma_d100_g5.zarr run directory")
    parser.add_argument("destination", type=Path, help="Directory for NPZ, CSV and verification")
    parser.add_argument("--count", type=int, default=32)
    args = parser.parse_args()
    if not 1 <= args.count <= 400:
        parser.error("--count must be in [1, 400] for Analyze Studio export")
    for name in ("modes.npz", "spectrum.csv", "gamma_line.csv", "verification.json"):
        if (args.destination / name).exists():
            parser.error(f"Output already exists: {args.destination / name}")
    start = time.perf_counter()
    op, m0, cell, bias, metadata = read_equilibrium(args.bundle)
    f, modes, residuals, checks = solve_modes(op, metadata["gamma0_m_per_as"], args.count, tolerance_t=1e-7)
    metadata.update(checks, analysis_seconds=time.perf_counter()-start)
    write_outputs(args.destination, op, m0, cell, bias, metadata, f, modes, residuals)


if __name__ == "__main__":
    main()
