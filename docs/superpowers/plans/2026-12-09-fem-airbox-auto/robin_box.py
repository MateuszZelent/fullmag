"""Cell-centred finite-volume check of the dipole Robin boundary on a box.

The adjacent two_layers module provides the open-space field of two finite
200 x 100 x 4 nm prisms, with 4 nm of air between them and both magnetized
along +z. Only the harmonic correction is solved. Coordinates are in nm.
"""

import sys
import time

import numpy as np
import scipy
from scipy import sparse
from scipy.interpolate import RegularGridInterpolator
from scipy.sparse.linalg import LinearOperator, cg

from two_layers import BODY_SPAN as BODY_SPAN_NM, NM, open_potential_and_field


def fullmag_robin_beta(padding_nm):
    """Mirror robin_reference_radius_for_mesh for a non-periodic bbox mesh."""
    lengths_nm = BODY_SPAN_NM + 2.0 * padding_nm
    r_star_nm = 0.5 * float(np.max(lengths_nm))
    return 2.0 / (r_star_nm * NM), r_star_nm, lengths_nm


def _face_data(axis, side, centers_nm, lengths_nm, beta_m, trace):
    """Boundary arrays (cell ids, area, Robin g) for one outer face."""
    shape = tuple(len(c) for c in centers_nm)
    face_index = 0 if side < 0 else shape[axis] - 1
    slicer = [slice(None)] * 3
    slicer[axis] = face_index
    indices = np.arange(np.prod(shape), dtype=np.int64).reshape(shape)[tuple(slicer)]

    tangential_axes = [d for d in range(3) if d != axis]
    tangential = np.meshgrid(
        centers_nm[tangential_axes[0]], centers_nm[tangential_axes[1]], indexing="ij"
    )
    face_shape = tangential[0].shape
    coords = [None, None, None]
    coords[axis] = np.full(face_shape, side * lengths_nm[axis] / 2.0)
    coords[tangential_axes[0]] = tangential[0]
    coords[tangential_axes[1]] = tangential[1]
    x, y, z = coords
    phi, hfield = trace(x, y, z)
    normal = np.zeros(3)
    normal[axis] = side
    # B(phi)=d_n(phi)+beta*phi=-H.n+beta*phi. For e=phi_Robin-phi_open,
    # B(e)=-B(phi_open), hence g=H_open.n-beta*phi_open.
    g = np.einsum("...i,i->...", hfield, normal) - beta_m * phi

    h_m = np.array([np.mean(np.diff(c)) * NM for c in centers_nm])
    area_m2 = float(np.prod(np.delete(h_m, axis)))
    return indices.ravel(), area_m2, np.asarray(g).ravel()


def solve_robin_fv(padding_nm, target_h_nm, beta_m, boundary_trace):
    """Cell-centred 3-D finite-volume solve of Laplace(e)=0 with Robin data."""
    lengths_nm = BODY_SPAN_NM + 2.0 * padding_nm
    counts = np.maximum(3, np.ceil(lengths_nm / target_h_nm).astype(int))
    spacing_nm = lengths_nm / counts
    centers_nm = tuple(
        -length / 2.0 + (np.arange(count) + 0.5) * (length / count)
        for length, count in zip(lengths_nm, counts)
    )
    shape = tuple(int(v) for v in counts)
    ids = np.arange(np.prod(shape), dtype=np.int64).reshape(shape)
    h_m = spacing_nm * NM
    n = int(np.prod(shape))

    diag = np.zeros(n)
    rhs = np.zeros(n)
    rows = []
    cols = []
    vals = []
    for axis in range(3):
        left_slice = [slice(None)] * 3
        right_slice = [slice(None)] * 3
        left_slice[axis] = slice(0, -1)
        right_slice[axis] = slice(1, None)
        i = ids[tuple(left_slice)].ravel()
        j = ids[tuple(right_slice)].ravel()
        face_area = float(np.prod(np.delete(h_m, axis)))
        conductance = face_area / h_m[axis]
        degree = np.bincount(
            np.concatenate((i, j)),
            weights=np.full(i.size + j.size, conductance),
            minlength=n,
        )
        diag += degree
        rows.extend((i, j))
        cols.extend((j, i))
        vals.extend((np.full(i.size, -conductance), np.full(j.size, -conductance)))

    for axis in range(3):
        distance_m = h_m[axis] / 2.0
        denominator = 1.0 + beta_m * distance_m
        face_area = float(np.prod(np.delete(h_m, axis)))
        boundary_diag = face_area * beta_m / denominator
        for side in (-1, 1):
            face_ids, _, g = _face_data(
                axis, side, centers_nm, lengths_nm, beta_m, boundary_trace
            )
            diag[face_ids] += boundary_diag
            rhs[face_ids] += face_area * g / denominator

    rows.append(np.arange(n))
    cols.append(np.arange(n))
    vals.append(diag)
    matrix = sparse.coo_matrix(
        (np.concatenate(vals), (np.concatenate(rows), np.concatenate(cols))),
        shape=(n, n),
    ).tocsr()
    preconditioner = LinearOperator(matrix.shape, matvec=lambda v: v / diag)
    iterations = 0

    def count_iteration(_):
        nonlocal iterations
        iterations += 1

    started = time.monotonic()
    solution, info = cg(
        matrix,
        rhs,
        rtol=2.0e-10,
        atol=0.0,
        maxiter=2500,
        M=preconditioner,
        callback=count_iteration,
    )
    elapsed = time.monotonic() - started
    residual = np.linalg.norm(matrix @ solution - rhs) / max(np.linalg.norm(rhs), 1.0e-300)
    if info != 0:
        raise RuntimeError(f"CG failed: info={info}, iterations={iterations}, relres={residual:.3g}")

    values = solution.reshape(shape)
    grad = np.gradient(values, *h_m, edge_order=2)
    points = np.stack(
        np.meshgrid(
            np.linspace(-80.0, 80.0, 9),
            np.linspace(-40.0, 40.0, 5),
            np.array([0.0]),
            indexing="ij",
        ),
        axis=-1,
    ).reshape(-1, 3)
    interpolators = [
        RegularGridInterpolator(centers_nm, component, bounds_error=True)
        for component in grad
    ]
    # Delta H = -grad(e); SI conversion occurs in grad via metre spacings.
    h_error = -np.column_stack([interp(points) for interp in interpolators])
    # Match the 100 probes used for the Dirichlet reference in two_layers.py.
    line = np.zeros((100, 3))
    line[:, 0] = np.arange(100)
    line_delta_hz = -interpolators[2](line)
    exact_h = open_potential_and_field(*points.T)[1]
    robin_h = exact_h + h_error
    magnitude_error = np.linalg.norm(robin_h - exact_h, axis=1)
    scale = np.sqrt(np.mean(np.sum(exact_h * exact_h, axis=1)))
    return {
        "padding_nm": padding_nm,
        "target_h_nm": target_h_nm,
        "counts": counts,
        "spacing_nm": spacing_nm,
        "iterations": iterations,
        "relative_residual": residual,
        "seconds": elapsed,
        "h_error": h_error,
        "line_delta_hz": line_delta_hz,
        "exact_h": exact_h,
        "robin_h": robin_h,
        "max_error": float(np.max(magnitude_error)),
        "rms_error": float(np.sqrt(np.mean(magnitude_error**2))),
        "reference_rms": float(scale),
        "values": values,
    }


def manufactured_linear_check(padding_nm, target_h_nm, beta_m):
    """A linear harmonic potential is reproduced exactly by this FV closure."""
    gradient = np.array([1.2e5, -0.7e5, 2.1e5])  # A/m
    offset = 0.04  # A

    def manufactured_trace(x, y, z):
        xyz_m = np.stack((x, y, z), axis=-1) * NM
        # Set the trace's open potential to -u. Since g=-B(phi_open), the
        # correction equation then has the exact manufactured solution e=u.
        phi = -(offset + np.einsum("...i,i->...", xyz_m, gradient))
        return phi, np.broadcast_to(gradient, xyz_m.shape)

    result = solve_robin_fv(padding_nm, target_h_nm, beta_m, manufactured_trace)
    lengths_nm = BODY_SPAN_NM + 2.0 * padding_nm
    counts = result["counts"]
    centers_nm = tuple(
        -length / 2.0 + (np.arange(count) + 0.5) * (length / count)
        for length, count in zip(lengths_nm, counts)
    )
    xyz_nm = np.meshgrid(*centers_nm, indexing="ij")
    exact = offset + np.einsum("...i,i->...", np.stack(xyz_nm, axis=-1) * NM, gradient)
    potential_error = np.max(np.abs(result["values"] - exact))
    # The discrete solution should recover a linear field; interior differences
    # are exact up to the iterative linear-solve tolerance.
    numerical_grad = np.gradient(result["values"], *(result["spacing_nm"] * NM), edge_order=2)
    field_error = max(float(np.max(np.abs(numerical_grad[a] - gradient[a]))) for a in range(3))
    return potential_error, field_error, result


def main():
    # There is no margin-independent default beta: the production helper uses
    # the current mesh bbox. Use the p=50 nm value for the manufactured test
    # and a beta recomputed from each bbox in the principal physical sweep.
    reference_padding = 50.0
    fixed_beta, reference_radius_nm, _ = fullmag_robin_beta(reference_padding)
    print("Independent Robin airbox check; all coordinates nm, output fields SI")
    print(f"versions: Python {sys.version.split()[0]}, NumPy {np.__version__}, SciPy {scipy.__version__}")
    print("geometry: 200 x 100 x 4 nm per layer; gap=4 nm; M=800 kA/m along +z")
    print(f"manufactured-test beta: c=2, p={reference_padding:g} nm, "
          f"R_star={reference_radius_nm:g} nm, beta={fixed_beta:.9g} 1/m")
    print("Fullmag bbox-derived default beta by padding:")
    for padding in (25.0, 50.0, 100.0, 150.0):
        beta, radius, lengths = fullmag_robin_beta(padding)
        print(
            f"  p={padding:5.1f} nm  L={lengths[0]:.1f}x{lengths[1]:.1f}x{lengths[2]:.1f} nm"
            f"  R_star={radius:6.1f} nm  beta={beta:.7g} 1/m"
        )

    m_pot, m_field, manufactured = manufactured_linear_check(50.0, 10.0, fixed_beta)
    assert m_pot < 1e-10 and m_field < 1e-2, (m_pot, m_field)
    print("manufactured linear harmonic check (p=50 nm, h about 10 nm):")
    print(
        f"  cells={np.prod(manufactured['counts']):,}, CG={manufactured['iterations']}, "
        f"relres={manufactured['relative_residual']:.3e}, "
        f"max|delta phi|={m_pot:.3e} A, max|delta grad phi|={m_field:.3e} A/m"
    )

    print("ROI: z=0 nm; x=linspace(-80,80,9) nm; y=linspace(-40,40,5) nm; 9x5x1=45 samples")
    for padding in (25.0, 50.0, 100.0, 150.0):
        beta, radius, _ = fullmag_robin_beta(padding)
        coarse = solve_robin_fv(padding, 10.0, beta, open_potential_and_field)
        fine = solve_robin_fv(padding, 5.0, beta, open_potential_and_field)
        difference = np.linalg.norm(fine["h_error"] - coarse["h_error"], axis=1)
        delta_max = float(np.max(difference))
        delta_rms = float(np.sqrt(np.mean(difference**2)))
        print(
            f"  p={padding:5.1f} nm R_star={radius:6.1f} nm beta={beta:.7g} 1/m; "
            f"coarse {tuple(coarse['counts'])} max/rms={coarse['max_error']/1000:.5f}/{coarse['rms_error']/1000:.5f} kA/m; "
            f"fine {tuple(fine['counts'])} max/rms={fine['max_error']/1000:.5f}/{fine['rms_error']/1000:.5f} kA/m; "
            f"delta_h max/rms={delta_max/1000:.5f}/{delta_rms/1000:.5f} kA/m "
            f"({100*delta_max/fine['reference_rms']:.4f}/{100*delta_rms/fine['reference_rms']:.4f}% of open RMS); "
            f"fine RMS error/open RMS={100*fine['rms_error']/fine['reference_rms']:.3f}%, "
            f"CG={fine['iterations']}, relres={fine['relative_residual']:.2e}, "
            f"time={fine['seconds']:.1f}s"
        )
        line_max = np.max(np.abs(fine["line_delta_hz"]))
        line_change = np.max(np.abs(fine["line_delta_hz"] - coarse["line_delta_hz"]))
        print(
            f"    Dirichlet probe line x=0..99 nm, y=z=0, max |delta H_z| "
            f"= {line_max/1000:.5f} kA/m; max coarse/fine change "
            f"= {line_change/1000:.5f} kA/m"
        )

    print("secondary fixed-beta sweep (beta equal to the p=50 nm default; isolates margin effect):")
    for padding in (25.0, 50.0, 100.0, 150.0):
        coarse = solve_robin_fv(padding, 10.0, fixed_beta, open_potential_and_field)
        result = solve_robin_fv(padding, 5.0, fixed_beta, open_potential_and_field)
        difference = np.linalg.norm(result["h_error"] - coarse["h_error"], axis=1)
        delta_max = float(np.max(difference))
        delta_rms = float(np.sqrt(np.mean(difference**2)))
        print(
            f"  p={padding:5.1f} nm beta={fixed_beta:.7g} 1/m  "
            f"max/rms={result['max_error']/1000:.5f}/{result['rms_error']/1000:.5f} kA/m  "
            f"delta_h max/rms={delta_max/1000:.5f}/{delta_rms/1000:.5f} kA/m "
            f"({100*delta_max/result['reference_rms']:.4f}/{100*delta_rms/result['reference_rms']:.4f}% of open RMS)"
        )


if __name__ == "__main__":
    main()
