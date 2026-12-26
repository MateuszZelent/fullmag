//! SDF-based sub-cell geometry computation for FDM boundary correction.
//!
//! Computes volume fractions (φ), face-link fractions (f), and intersection
//! distances (δ) from an implicit SDF representation of the geometry.
//!
//! The SDF is defined via a closure `sdf(x, y, z) -> f64` where negative = inside,
//! positive = outside, and zero = on the boundary.

use fullmag_ir::BoundaryGeometryIR;

/// Sub-sampling resolution for volume fraction and face-link computation.
/// Each cell is sub-divided into `R x R x R` sub-cells for volume fraction,
/// and each face into `R x R` sub-samples for face-link fraction.
const SUB_SAMPLE_R: usize = 4;

/// Compute sub-cell boundary geometry from an SDF function.
///
/// # Arguments
/// * `sdf` — Signed distance function: `sdf(x, y, z) -> f64`. Negative = inside material.
/// * `nx, ny, nz` — Grid dimensions.
/// * `dx, dy, dz` — Cell sizes in metres.
/// * `compute_delta` — If true, compute intersection distances (T1 mode).
pub fn compute_boundary_geometry(
    sdf: &dyn Fn(f64, f64, f64) -> f64,
    nx: u32,
    ny: u32,
    nz: u32,
    dx: f64,
    dy: f64,
    dz: f64,
    compute_delta: bool,
) -> BoundaryGeometryIR {
    compute_boundary_geometry_periodic(sdf, nx, ny, nz, dx, dy, dz, compute_delta, [false; 3])
}

/// Compute sub-cell boundary geometry from an SDF function with optional periodic
/// seam wrapping along `[periodic_x, periodic_y, periodic_z]`.
pub fn compute_boundary_geometry_periodic(
    sdf: &dyn Fn(f64, f64, f64) -> f64,
    nx: u32,
    ny: u32,
    nz: u32,
    dx: f64,
    dy: f64,
    dz: f64,
    compute_delta: bool,
    periodic: [bool; 3],
) -> BoundaryGeometryIR {
    let n = (nx as usize) * (ny as usize) * (nz as usize);

    let mut volume_fraction = vec![0.0f64; n];
    let mut face_link_xp = vec![0.0f64; n];
    let mut face_link_xm = vec![0.0f64; n];
    let mut face_link_yp = vec![0.0f64; n];
    let mut face_link_ym = vec![0.0f64; n];
    let mut face_link_zp = vec![0.0f64; n];
    let mut face_link_zm = vec![0.0f64; n];
    let mut delta_xp = vec![dx; n];
    let mut delta_xm = vec![dx; n];
    let mut delta_yp = vec![dy; n];
    let mut delta_ym = vec![dy; n];
    let mut delta_zp = vec![dz; n];
    let mut delta_zm = vec![dz; n];

    let r = SUB_SAMPLE_R;

    for iz in 0..nz as usize {
        for iy in 0..ny as usize {
            for ix in 0..nx as usize {
                let idx = ix + nx as usize * (iy + ny as usize * iz);
                let cx = (ix as f64 + 0.5) * dx;
                let cy = (iy as f64 + 0.5) * dy;
                let cz = (iz as f64 + 0.5) * dz;

                // ── Volume fraction: R³ sub-sampling ──
                let mut inside_count = 0usize;
                for sz in 0..r {
                    for sy in 0..r {
                        for sx in 0..r {
                            let px = ix as f64 * dx + (sx as f64 + 0.5) / r as f64 * dx;
                            let py = iy as f64 * dy + (sy as f64 + 0.5) / r as f64 * dy;
                            let pz = iz as f64 * dz + (sz as f64 + 0.5) / r as f64 * dz;
                            if sdf(px, py, pz) <= 0.0 {
                                inside_count += 1;
                            }
                        }
                    }
                }
                volume_fraction[idx] = inside_count as f64 / (r * r * r) as f64;

                // ── Face-link fractions: R² sub-sampling on each face ──
                // +x face: x = (ix+1)*dx, y ∈ [iy*dy, (iy+1)*dy], z ∈ [iz*dz, (iz+1)*dz]
                face_link_xp[idx] = face_fraction(
                    sdf,
                    (ix + 1) as f64 * dx,
                    iy as f64 * dy,
                    iz as f64 * dz,
                    0.0,
                    dy,
                    dz,
                    r,
                );
                face_link_xm[idx] = face_fraction(
                    sdf,
                    ix as f64 * dx,
                    iy as f64 * dy,
                    iz as f64 * dz,
                    0.0,
                    dy,
                    dz,
                    r,
                );
                face_link_yp[idx] = face_fraction(
                    sdf,
                    ix as f64 * dx,
                    (iy + 1) as f64 * dy,
                    iz as f64 * dz,
                    dx,
                    0.0,
                    dz,
                    r,
                );
                face_link_ym[idx] = face_fraction(
                    sdf,
                    ix as f64 * dx,
                    iy as f64 * dy,
                    iz as f64 * dz,
                    dx,
                    0.0,
                    dz,
                    r,
                );
                face_link_zp[idx] = face_fraction(
                    sdf,
                    ix as f64 * dx,
                    iy as f64 * dy,
                    (iz + 1) as f64 * dz,
                    dx,
                    dy,
                    0.0,
                    r,
                );
                face_link_zm[idx] = face_fraction(
                    sdf,
                    ix as f64 * dx,
                    iy as f64 * dy,
                    iz as f64 * dz,
                    dx,
                    dy,
                    0.0,
                    r,
                );

                // ── Intersection distances (T1 mode) ──
                if compute_delta {
                    // +x: find root along (cx, cy, cz) → (cx + dx, cy, cz)
                    delta_xp[idx] = find_boundary_distance(sdf, cx, cy, cz, dx, 0.0, 0.0);
                    delta_xm[idx] = find_boundary_distance(sdf, cx, cy, cz, -dx, 0.0, 0.0);
                    delta_yp[idx] = find_boundary_distance(sdf, cx, cy, cz, 0.0, dy, 0.0);
                    delta_ym[idx] = find_boundary_distance(sdf, cx, cy, cz, 0.0, -dy, 0.0);
                    delta_zp[idx] = find_boundary_distance(sdf, cx, cy, cz, 0.0, 0.0, dz);
                    delta_zm[idx] = find_boundary_distance(sdf, cx, cy, cz, 0.0, 0.0, -dz);
                }
            }
        }
    }

    // ── Inactive-neighbor face-aperture masking (vacuum isolation invariant) ──
    // If either cell across a Cartesian face is empty (volume_fraction <= 0),
    // zero both sides of the face aperture so active boundary spins can never
    // couple to vacuum m = 0 in cut-cell T0 exchange or Bond-Moriya DMI.
    // Along periodic PBC axes, wrap seam indices modulo the grid extent so
    // opposite seam faces share identical symmetric apertures.
    let nx_u = nx as usize;
    let ny_u = ny as usize;
    let nz_u = nz as usize;
    let cell_idx_3d = |x: usize, y: usize, z: usize| -> usize { x + nx_u * (y + ny_u * z) };
    for iz in 0..nz_u {
        for iy in 0..ny_u {
            for ix in 0..nx_u {
                let idx = cell_idx_3d(ix, iy, iz);
                let active_i = volume_fraction[idx] > 0.0;
                if !active_i {
                    face_link_xp[idx] = 0.0;
                    face_link_xm[idx] = 0.0;
                    face_link_yp[idx] = 0.0;
                    face_link_ym[idx] = 0.0;
                    face_link_zp[idx] = 0.0;
                    face_link_zm[idx] = 0.0;
                    continue;
                }
                // -x neighbor
                let xm_nbr = if ix > 0 {
                    Some(cell_idx_3d(ix - 1, iy, iz))
                } else if periodic[0] && nx_u > 0 {
                    Some(cell_idx_3d(nx_u - 1, iy, iz))
                } else {
                    None
                };
                if xm_nbr.is_none_or(|n_idx| volume_fraction[n_idx] <= 0.0) {
                    face_link_xm[idx] = 0.0;
                }
                // +x neighbor
                let xp_nbr = if ix + 1 < nx_u {
                    Some(cell_idx_3d(ix + 1, iy, iz))
                } else if periodic[0] && nx_u > 0 {
                    Some(cell_idx_3d(0, iy, iz))
                } else {
                    None
                };
                match xp_nbr {
                    Some(n_idx) if volume_fraction[n_idx] > 0.0 => {
                        let sym = face_link_xp[idx].min(face_link_xm[n_idx]);
                        face_link_xp[idx] = sym;
                        face_link_xm[n_idx] = sym;
                    }
                    _ => {
                        face_link_xp[idx] = 0.0;
                    }
                }
                // -y neighbor
                let ym_nbr = if iy > 0 {
                    Some(cell_idx_3d(ix, iy - 1, iz))
                } else if periodic[1] && ny_u > 0 {
                    Some(cell_idx_3d(ix, ny_u - 1, iz))
                } else {
                    None
                };
                if ym_nbr.is_none_or(|n_idx| volume_fraction[n_idx] <= 0.0) {
                    face_link_ym[idx] = 0.0;
                }
                // +y neighbor
                let yp_nbr = if iy + 1 < ny_u {
                    Some(cell_idx_3d(ix, iy + 1, iz))
                } else if periodic[1] && ny_u > 0 {
                    Some(cell_idx_3d(ix, 0, iz))
                } else {
                    None
                };
                match yp_nbr {
                    Some(n_idx) if volume_fraction[n_idx] > 0.0 => {
                        let sym = face_link_yp[idx].min(face_link_ym[n_idx]);
                        face_link_yp[idx] = sym;
                        face_link_ym[n_idx] = sym;
                    }
                    _ => {
                        face_link_yp[idx] = 0.0;
                    }
                }
                // -z neighbor
                let zm_nbr = if iz > 0 {
                    Some(cell_idx_3d(ix, iy, iz - 1))
                } else if periodic[2] && nz_u > 0 {
                    Some(cell_idx_3d(ix, iy, nz_u - 1))
                } else {
                    None
                };
                if zm_nbr.is_none_or(|n_idx| volume_fraction[n_idx] <= 0.0) {
                    face_link_zm[idx] = 0.0;
                }
                // +z neighbor
                let zp_nbr = if iz + 1 < nz_u {
                    Some(cell_idx_3d(ix, iy, iz + 1))
                } else if periodic[2] && nz_u > 0 {
                    Some(cell_idx_3d(ix, iy, 0))
                } else {
                    None
                };
                match zp_nbr {
                    Some(n_idx) if volume_fraction[n_idx] > 0.0 => {
                        let sym = face_link_zp[idx].min(face_link_zm[n_idx]);
                        face_link_zp[idx] = sym;
                        face_link_zm[n_idx] = sym;
                    }
                    _ => {
                        face_link_zp[idx] = 0.0;
                    }
                }
            }
        }
    }

    BoundaryGeometryIR {
        volume_fraction,
        face_link_xp,
        face_link_xm,
        face_link_yp,
        face_link_ym,
        face_link_zp,
        face_link_zm,
        delta_xp,
        delta_xm,
        delta_yp,
        delta_ym,
        delta_zp,
        delta_zm,
        // T0 already weights the FFT source. T1 would need a separate
        // subcell near-field integral minus the coarse field (note 0550).
        demag_corr_target_idx: Vec::new(),
        demag_corr_source_idx: Vec::new(),
        demag_corr_tensor: Vec::new(),
        demag_corr_stencil_size: 0,
    }
}

/// Compute the fraction of a face that lies inside the material.
///
/// The face is a 2D rectangle starting at `(x0, y0, z0)` with extent
/// `(span_x, span_y, span_z)`. Exactly two of the span components
/// should be non-zero (the face lies in a plane).
fn face_fraction(
    sdf: &dyn Fn(f64, f64, f64) -> f64,
    x0: f64,
    y0: f64,
    z0: f64,
    span_x: f64,
    span_y: f64,
    span_z: f64,
    r: usize,
) -> f64 {
    // Determine which two axes are non-zero
    let (s1, s2) = if span_x == 0.0 {
        (span_y, span_z)
    } else if span_y == 0.0 {
        (span_x, span_z)
    } else {
        (span_x, span_y)
    };

    let mut inside = 0usize;
    for a in 0..r {
        for b in 0..r {
            let t1 = (a as f64 + 0.5) / r as f64;
            let t2 = (b as f64 + 0.5) / r as f64;
            let (px, py, pz) = if span_x == 0.0 {
                (x0, y0 + t1 * s1, z0 + t2 * s2)
            } else if span_y == 0.0 {
                (x0 + t1 * s1, y0, z0 + t2 * s2)
            } else {
                (x0 + t1 * s1, y0 + t2 * s2, z0)
            };
            if sdf(px, py, pz) <= 0.0 {
                inside += 1;
            }
        }
    }
    inside as f64 / (r * r) as f64
}

/// Find the distance from `(x0, y0, z0)` to the SDF zero-crossing along
/// direction `(dir_x, dir_y, dir_z)`, using bisection.
///
/// Returns the Euclidean distance to the intersection point if found,
/// or the full step length `|dir|` if no sign change is detected.
fn find_boundary_distance(
    sdf: &dyn Fn(f64, f64, f64) -> f64,
    x0: f64,
    y0: f64,
    z0: f64,
    dir_x: f64,
    dir_y: f64,
    dir_z: f64,
) -> f64 {
    let step_len = (dir_x * dir_x + dir_y * dir_y + dir_z * dir_z).sqrt();
    if step_len == 0.0 {
        return 0.0;
    }

    let f0 = sdf(x0, y0, z0);
    let f1 = sdf(x0 + dir_x, y0 + dir_y, z0 + dir_z);

    // No sign change → no boundary crossing along this segment
    if f0 * f1 > 0.0 {
        return step_len;
    }

    // Bisection: find t ∈ [0, 1] where SDF changes sign
    let mut lo = 0.0f64;
    let mut hi = 1.0f64;
    for _ in 0..20 {
        let mid = 0.5 * (lo + hi);
        let f_mid = sdf(x0 + mid * dir_x, y0 + mid * dir_y, z0 + mid * dir_z);
        if f0 * f_mid <= 0.0 {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    0.5 * (lo + hi) * step_len
}

/// Build SDF for a cylinder geometry centered in the XY plane.
///
/// Returns a closure `sdf(x, y, z) -> f64` for a cylinder of given radius
/// centered at `(cx, cy)` spanning all z. Negative = inside.
pub fn cylinder_sdf(radius: f64, cx: f64, cy: f64) -> impl Fn(f64, f64, f64) -> f64 {
    move |x, y, _z| {
        let dx = x - cx;
        let dy = y - cy;
        (dx * dx + dy * dy).sqrt() - radius
    }
}

/// Signed distance for a finite cylinder centered at `center` with an
/// arbitrary (not necessarily unit) axis. Negative values are inside.
pub fn finite_cylinder_sdf(
    radius: f64,
    height: f64,
    center: [f64; 3],
    axis: [f64; 3],
) -> impl Fn(f64, f64, f64) -> f64 {
    let norm = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    let unit = [axis[0] / norm, axis[1] / norm, axis[2] / norm];
    move |x, y, z| {
        let point = [x - center[0], y - center[1], z - center[2]];
        let axial = point[0] * unit[0] + point[1] * unit[1] + point[2] * unit[2];
        let radial = (point[0] * point[0] + point[1] * point[1] + point[2] * point[2]
            - axial * axial)
            .max(0.0)
            .sqrt();
        let radial_distance = radial - radius;
        let axial_distance = axial.abs() - 0.5 * height;
        let outside = (radial_distance.max(0.0).powi(2) + axial_distance.max(0.0).powi(2)).sqrt();
        let inside = radial_distance.max(axial_distance).min(0.0);
        outside + inside
    }
}

/// Build SDF for a Cylinder-minus-Cylinder (hole) CSG difference.
///
/// `base_radius` is the outer cylinder, `hole_radius` is the subtracted cylinder.
/// Both centered at `(cx, cy)`. Returns `max(sdf_outer, -sdf_inner)`.
pub fn cylinder_hole_sdf(
    base_radius: f64,
    hole_radius: f64,
    cx: f64,
    cy: f64,
) -> impl Fn(f64, f64, f64) -> f64 {
    move |x, y, z| {
        let sdf_outer = cylinder_sdf(base_radius, cx, cy)(x, y, z);
        let sdf_inner = cylinder_sdf(hole_radius, cx, cy)(x, y, z);
        // CSG difference: inside outer AND outside inner
        sdf_outer.max(-sdf_inner)
    }
}
