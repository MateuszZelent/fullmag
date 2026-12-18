//! 4-tier curvilinear surface-normal and vector-field pipeline for `fullmag-plan`.
//!
//! Scientific contract:
//! `docs/physics/1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.md`
//!
//! Resolution hierarchy for `MaterialParameterFieldIR::SurfaceNormal`:
//! 1. **Tier 1 (`analytic_sdf`)**: Exact analytic surface normal / signed-distance
//!    gradient on parametric CSG geometries (`Sphere`, `Ellipsoid`, `Cylinder`,
//!    `Cone`, `Torus`, `Ellipse`, `SinWaveguide`, `ArchWaveguide`, concentric
//!    hollow shells `Difference(Outer, Inner)`, `SlicePlane`, `Translate`,
//!    `Transform`, general CSG).
//! 2. **Tier 2 (`cad_brep`)**: Explicit CAD B-Rep surface normal metadata when
//!    available (fails closed when explicitly requested and unavailable; falls
//!    through to Tier 3 under `source = Auto`).
//! 3. **Tier 3 (`mesh_harmonic`)**:
//!    - FEM: Extracts boundary faces directly from the object's 3D volume
//!      elements (`tet4`, `prism6`, `pyramid5`, `hex8`) — works identically on
//!      standalone and shared-domain airbox meshes — orients faces outward from
//!      incident cell centroids, reconciles inner-cavity shell components
//!      ($V(C) < 0$) on closed hollow shells (e.g. imported `.stl` buckyballs or
//!      spherical shells), computes area-weighted boundary vertex normals, and
//!      extends them harmonically into any interior vertices via Laplace
//!      relaxation.
//!    - FDM: Computes normalized smooth indicator gradient $-\nabla\tilde\chi$
//!      from the 3D active cell mask.
//! 4. **Tier 4 (`vector_function` / `sampled`)**: Handled in `material.rs` via
//!    `FunctionKind::VectorField` and 3-component sampled assets.
//!
//! Every tier enforces the fail-closed `degenerate_normal_field` check
//! ($\|\mathbf N_i\| \le 10^{-8}$) at every active sample point.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::f64::consts::{PI, TAU};

use fullmag_ir::{
    FemCellTypeIR, GeometryEntryIR, MeshIR, SurfaceNormalPolarityIR, SurfaceNormalSourceIR,
};

use crate::geometry::GeometryShape;

/// Minimum admissible unnormalized normal norm before failing closed with
/// `degenerate_normal_field` (contract §7 of note 1060).
pub const DEGENERATE_NORMAL_NORM_MIN: f64 = 1.0e-8;

#[inline]
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn norm3(v: [f64; 3]) -> f64 {
    dot3(v, v).sqrt()
}

pub(crate) fn normalize_nondegenerate_normal(
    raw: [f64; 3],
    polarity_sign: f64,
    context: &str,
) -> Result<[f64; 3], String> {
    if !raw.iter().all(|c| c.is_finite()) {
        return Err(format!(
            "degenerate_normal_field: {context} evaluated to non-finite vector {raw:?}"
        ));
    }
    let len = norm3(raw);
    if !len.is_finite() || len <= DEGENERATE_NORMAL_NORM_MIN {
        return Err(format!(
            "degenerate_normal_field: {context} has ||N||={len:.3e} <= {DEGENERATE_NORMAL_NORM_MIN:.1e} \
             (for example, surface_normal evaluated at the singular center/axis of a solid sphere, cylinder, or torus)"
        ));
    }
    Ok([
        polarity_sign * raw[0] / len,
        polarity_sign * raw[1] / len,
        polarity_sign * raw[2] / len,
    ])
}

#[inline]
fn rotate_vec3_by_quat(v: [f64; 3], q: [f64; 4]) -> [f64; 3] {
    let qn = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if !qn.is_finite() || qn <= 1e-15 {
        return v;
    }
    let (qx, qy, qz, qw) = (q[0] / qn, q[1] / qn, q[2] / qn, q[3] / qn);
    let tx = 2.0 * (qy * v[2] - qz * v[1]);
    let ty = 2.0 * (qz * v[0] - qx * v[2]);
    let tz = 2.0 * (qx * v[1] - qy * v[0]);
    [
        v[0] + qw * tx + (qy * tz - qz * ty),
        v[1] + qw * ty + (qz * tx - qx * tz),
        v[2] + qw * tz + (qx * ty - qy * tx),
    ]
}

#[inline]
fn apply_trs_inverse_local(
    p: [f64; 3],
    translation: [f64; 3],
    rotation_quat: [f64; 4],
    scale: [f64; 3],
    pivot: [f64; 3],
) -> [f64; 3] {
    let shifted = [
        p[0] - translation[0] - pivot[0],
        p[1] - translation[1] - pivot[1],
        p[2] - translation[2] - pivot[2],
    ];
    let inv_quat = [
        -rotation_quat[0],
        -rotation_quat[1],
        -rotation_quat[2],
        rotation_quat[3],
    ];
    let unrotated = rotate_vec3_by_quat(shifted, inv_quat);
    [
        unrotated[0] / scale[0] + pivot[0],
        unrotated[1] / scale[1] + pivot[1],
        unrotated[2] / scale[2] + pivot[2],
    ]
}

#[inline]
fn unit_axis_or_z(axis: [f64; 3]) -> [f64; 3] {
    let n = norm3(axis);
    if n.is_finite() && n > 1e-15 {
        [axis[0] / n, axis[1] / n, axis[2] / n]
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// Strip outer translation layers to compare primitive centers/families when
/// detecting concentric hollow shells `Difference(Outer, Inner)`.
fn peel_translations(entry: &GeometryEntryIR) -> (&GeometryEntryIR, [f64; 3]) {
    let mut cur = entry;
    let mut offset = [0.0; 3];
    loop {
        match cur {
            GeometryEntryIR::Translate { base, by, .. } => {
                offset[0] += by[0];
                offset[1] += by[1];
                offset[2] += by[2];
                cur = base;
            }
            GeometryEntryIR::Transform {
                child,
                translation,
                rotation_quat,
                scale,
                ..
            } if (rotation_quat[0].abs() < 1e-12
                && rotation_quat[1].abs() < 1e-12
                && rotation_quat[2].abs() < 1e-12
                && (rotation_quat[3].abs() - 1.0).abs() < 1e-12
                && (scale[0] - 1.0).abs() < 1e-12
                && (scale[1] - 1.0).abs() < 1e-12
                && (scale[2] - 1.0).abs() < 1e-12) =>
            {
                offset[0] += translation[0];
                offset[1] += translation[1];
                offset[2] += translation[2];
                cur = child;
            }
            _ => return (cur, offset),
        }
    }
}

/// Detect whether `Difference(base, tool)` represents a concentric/coaxial
/// hollow shell (`Sphere`/`Ellipsoid`, `Cylinder`, `Cone`, `Torus`, `Ellipse`).
/// For such shells the physical film normal is defined consistently by the
/// outer envelope `base` across the entire shell thickness without flipping
/// sign at the mid-surface.
fn is_concentric_hollow_shell(base: &GeometryEntryIR, tool: &GeometryEntryIR) -> bool {
    let (b_prim, b_off) = peel_translations(base);
    let (t_prim, t_off) = peel_translations(tool);
    let d_off = sub3(b_off, t_off);
    match (b_prim, t_prim) {
        (
            GeometryEntryIR::Sphere { .. } | GeometryEntryIR::Ellipsoid { .. },
            GeometryEntryIR::Sphere { .. } | GeometryEntryIR::Ellipsoid { .. },
        ) => norm3(d_off) <= 1e-12,
        (
            GeometryEntryIR::Cylinder { axis: ab, .. },
            GeometryEntryIR::Cylinder { axis: at, .. },
        ) => {
            let ub = unit_axis_or_z(*ab);
            let ut = unit_axis_or_z(*at);
            let parallel = dot3(ub, ut).abs() >= 1.0 - 1e-9;
            // Allow axial offset along cylinder axis (e.g., taller inner cutout).
            let axial = dot3(d_off, ub);
            let perp = sub3(d_off, [axial * ub[0], axial * ub[1], axial * ub[2]]);
            parallel && norm3(perp) <= 1e-12
        }
        (
            GeometryEntryIR::Cone { axis: ab, .. },
            GeometryEntryIR::Cone { axis: at, .. },
        ) => {
            let ub = unit_axis_or_z(*ab);
            let ut = unit_axis_or_z(*at);
            let parallel = dot3(ub, ut).abs() >= 1.0 - 1e-9;
            let axial = dot3(d_off, ub);
            let perp = sub3(d_off, [axial * ub[0], axial * ub[1], axial * ub[2]]);
            parallel && norm3(perp) <= 1e-12
        }
        (
            GeometryEntryIR::Torus {
                major_radius: rb,
                axis: ab,
                ..
            },
            GeometryEntryIR::Torus {
                major_radius: rt,
                axis: at,
                ..
            },
        ) => {
            let ub = unit_axis_or_z(*ab);
            let ut = unit_axis_or_z(*at);
            dot3(ub, ut).abs() >= 1.0 - 1e-9
                && norm3(d_off) <= 1e-12
                && (rb - rt).abs() <= 1e-9 * rb.max(1.0e-12)
        }
        (GeometryEntryIR::Ellipse { .. }, GeometryEntryIR::Ellipse { .. }) => {
            d_off[0].abs() <= 1e-12 && d_off[1].abs() <= 1e-12
        }
        _ => false,
    }
}

/// Whether `entry` supports Tier-1 analytic surface-normal evaluation.
pub(crate) fn geometry_supports_analytic_normal(entry: &GeometryEntryIR) -> bool {
    match entry {
        GeometryEntryIR::Sphere { .. }
        | GeometryEntryIR::Ellipsoid { .. }
        | GeometryEntryIR::Cylinder { .. }
        | GeometryEntryIR::Cone { .. }
        | GeometryEntryIR::Torus { .. }
        | GeometryEntryIR::Ellipse { .. }
        | GeometryEntryIR::SinWaveguide { .. }
        | GeometryEntryIR::ArchWaveguide { .. }
        | GeometryEntryIR::WrinkleShell { .. }
        | GeometryEntryIR::Box { .. } => true,
        GeometryEntryIR::Translate { base, .. } => geometry_supports_analytic_normal(base),
        GeometryEntryIR::Transform { child, .. } | GeometryEntryIR::SlicePlane { child, .. } => {
            geometry_supports_analytic_normal(child)
        }
        GeometryEntryIR::Difference { base, tool, .. } => {
            if is_concentric_hollow_shell(base, tool) {
                geometry_supports_analytic_normal(base)
            } else {
                geometry_supports_analytic_sdf(base) && geometry_supports_analytic_sdf(tool)
            }
        }
        GeometryEntryIR::Union { a, b, .. } | GeometryEntryIR::Intersection { a, b, .. } => {
            geometry_supports_analytic_sdf(a) && geometry_supports_analytic_sdf(b)
        }
        GeometryEntryIR::Woodpile { .. }
        | GeometryEntryIR::ImportedGeometry { .. }
        | GeometryEntryIR::PolygonPrism { .. }
        | GeometryEntryIR::Xor { .. }
        | GeometryEntryIR::Array3D { .. }
        | GeometryEntryIR::MicrostripAntenna { .. }
        | GeometryEntryIR::CpwAntenna { .. } => false,
    }
}

fn geometry_supports_analytic_sdf(entry: &GeometryEntryIR) -> bool {
    match entry {
        GeometryEntryIR::Sphere { .. }
        | GeometryEntryIR::Ellipsoid { .. }
        | GeometryEntryIR::Cylinder { .. }
        | GeometryEntryIR::Cone { .. }
        | GeometryEntryIR::Torus { .. }
        | GeometryEntryIR::Ellipse { .. }
        | GeometryEntryIR::SinWaveguide { .. }
        | GeometryEntryIR::ArchWaveguide { .. }
        | GeometryEntryIR::WrinkleShell { .. }
        | GeometryEntryIR::Box { .. } => true,
        GeometryEntryIR::Translate { base, .. } => geometry_supports_analytic_sdf(base),
        GeometryEntryIR::Transform { child, .. } | GeometryEntryIR::SlicePlane { child, .. } => {
            geometry_supports_analytic_sdf(child)
        }
        GeometryEntryIR::Difference { base, tool, .. } => {
            geometry_supports_analytic_sdf(base) && geometry_supports_analytic_sdf(tool)
        }
        GeometryEntryIR::Union { a, b, .. } | GeometryEntryIR::Intersection { a, b, .. } => {
            geometry_supports_analytic_sdf(a) && geometry_supports_analytic_sdf(b)
        }
        _ => false,
    }
}

/// Evaluate exact/smooth SDF (negative inside, positive outside) for analytic CSG geometries.
pub(crate) fn evaluate_geometry_entry_sdf(entry: &GeometryEntryIR, p: [f64; 3]) -> Option<f64> {
    match entry {
        GeometryEntryIR::Sphere { radius, .. } => Some(norm3(p) - *radius),
        GeometryEntryIR::Ellipsoid { radii, .. } => {
            let [rx, ry, rz] = *radii;
            if rx <= 0.0 || ry <= 0.0 || rz <= 0.0 {
                return None;
            }
            let k0 = ((p[0] / rx).powi(2) + (p[1] / ry).powi(2) + (p[2] / rz).powi(2)).sqrt();
            if k0 <= 1e-18 {
                return Some(-rx.min(ry).min(rz));
            }
            let k1 = ((p[0] / (rx * rx)).powi(2)
                + (p[1] / (ry * ry)).powi(2)
                + (p[2] / (rz * rz)).powi(2))
            .sqrt();
            Some(k0 * (k0 - 1.0) / k1.max(1e-30))
        }
        GeometryEntryIR::Box { size, .. } => {
            let q = [
                p[0].abs() - 0.5 * size[0],
                p[1].abs() - 0.5 * size[1],
                p[2].abs() - 0.5 * size[2],
            ];
            let outside = (q[0].max(0.0).powi(2) + q[1].max(0.0).powi(2) + q[2].max(0.0).powi(2))
                .sqrt();
            let inside = q[0].max(q[1]).max(q[2]).min(0.0);
            Some(outside + inside)
        }
        GeometryEntryIR::Cylinder {
            radius,
            height,
            axis,
            ..
        } => {
            let u = unit_axis_or_z(*axis);
            let axial = dot3(p, u);
            let radial = (dot3(p, p) - axial * axial).max(0.0).sqrt();
            let dr = radial - *radius;
            let dz = axial.abs() - 0.5 * *height;
            let outside = (dr.max(0.0).powi(2) + dz.max(0.0).powi(2)).sqrt();
            let inside = dr.max(dz).min(0.0);
            Some(outside + inside)
        }
        GeometryEntryIR::Ellipse { radii, height, .. } => {
            let [rx, ry] = *radii;
            let k0 = ((p[0] / rx).powi(2) + (p[1] / ry).powi(2)).sqrt();
            let dr = if k0 <= 1e-18 {
                -rx.min(ry)
            } else {
                let k1 = ((p[0] / (rx * rx)).powi(2) + (p[1] / (ry * ry)).powi(2)).sqrt();
                k0 * (k0 - 1.0) / k1.max(1e-30)
            };
            let dz = p[2].abs() - 0.5 * *height;
            let outside = (dr.max(0.0).powi(2) + dz.max(0.0).powi(2)).sqrt();
            let inside = dr.max(dz).min(0.0);
            Some(outside + inside)
        }
        GeometryEntryIR::Cone {
            radius_bottom,
            radius_top,
            height,
            axis,
            ..
        } => {
            let u = unit_axis_or_z(*axis);
            let z = dot3(p, u);
            let r = (dot3(p, p) - z * z).max(0.0).sqrt();
            let half_h = 0.5 * *height;
            let t = ((z + half_h) / *height).clamp(0.0, 1.0);
            let r_at_z = *radius_bottom + t * (*radius_top - *radius_bottom);
            let slope = (*radius_bottom - *radius_top) / *height;
            let inv_slant = 1.0 / (1.0 + slope * slope).sqrt();
            let d_side = (r - r_at_z) * inv_slant;
            let d_cap = z.abs() - half_h;
            let outside = (d_side.max(0.0).powi(2) + d_cap.max(0.0).powi(2)).sqrt();
            let inside = d_side.max(d_cap).min(0.0);
            Some(outside + inside)
        }
        GeometryEntryIR::Torus {
            major_radius,
            minor_radius,
            axis,
            ..
        } => {
            let u = unit_axis_or_z(*axis);
            let z = dot3(p, u);
            let rho = (dot3(p, p) - z * z).max(0.0).sqrt();
            let dr = rho - *major_radius;
            Some((dr * dr + z * z).sqrt() - *minor_radius)
        }
        GeometryEntryIR::SinWaveguide {
            length,
            width,
            height,
            period,
            amplitude,
            phase,
            z0,
            ..
        } => {
            let z_center = *z0 + *amplitude * ((TAU / *period) * p[0] + *phase).sin();
            let slope = *amplitude * (TAU / *period) * ((TAU / *period) * p[0] + *phase).cos();
            let d_x = p[0].abs() - 0.5 * *length;
            let d_y = p[1].abs() - 0.5 * *width;
            let d_z = ((p[2] - z_center).abs() - 0.5 * *height) / (1.0 + slope * slope).sqrt();
            let outside = (d_x.max(0.0).powi(2) + d_y.max(0.0).powi(2) + d_z.max(0.0).powi(2))
                .sqrt();
            let inside = d_x.max(d_y).max(d_z).min(0.0);
            Some(outside + inside)
        }
        GeometryEntryIR::ArchWaveguide {
            length,
            width,
            height,
            arch_height,
            z0,
            ..
        } => {
            let half_l = 0.5 * *length;
            let t = (p[0] + half_l) / *length;
            let z_center = *z0 + *arch_height * (PI * t).sin();
            let slope = (*arch_height * PI / *length) * (PI * t).cos();
            let d_x = p[0].abs() - half_l;
            let d_y = p[1].abs() - 0.5 * *width;
            let d_z = ((p[2] - z_center).abs() - 0.5 * *height) / (1.0 + slope * slope).sqrt();
            let outside = (d_x.max(0.0).powi(2) + d_y.max(0.0).powi(2) + d_z.max(0.0).powi(2))
                .sqrt();
            let inside = d_x.max(d_y).max(d_z).min(0.0);
            Some(outside + inside)
        }
        GeometryEntryIR::WrinkleShell {
            width,
            period_y,
            thickness,
            profile_expr,
            z0,
            ..
        } => {
            let compiled = crate::geometry::compile_wrinkle_profile(profile_expr).ok()?;
            Some(crate::geometry::evaluate_wrinkle_shell_sdf(
                &compiled,
                *width,
                *period_y,
                *thickness,
                *z0,
                p,
            ))
        }
        GeometryEntryIR::Translate { base, by, .. } => {
            evaluate_geometry_entry_sdf(base, sub3(p, *by))
        }
        GeometryEntryIR::Transform {
            child,
            translation,
            rotation_quat,
            scale,
            pivot,
            ..
        } => {
            let local = apply_trs_inverse_local(p, *translation, *rotation_quat, *scale, *pivot);
            let min_scale = scale[0].abs().min(scale[1].abs()).min(scale[2].abs());
            evaluate_geometry_entry_sdf(child, local).map(|d| d * min_scale)
        }
        GeometryEntryIR::SlicePlane {
            child,
            plane_origin,
            plane_normal,
            keep_side,
            ..
        } => {
            let d_child = evaluate_geometry_entry_sdf(child, p)?;
            let n = unit_axis_or_z(*plane_normal);
            let signed = dot3(sub3(p, *plane_origin), n);
            let d_plane = if keep_side == "negative" {
                signed
            } else {
                -signed
            };
            Some(d_child.max(d_plane))
        }
        GeometryEntryIR::Difference { base, tool, .. } => {
            Some(evaluate_geometry_entry_sdf(base, p)?.max(-evaluate_geometry_entry_sdf(tool, p)?))
        }
        GeometryEntryIR::Union { a, b, .. } => {
            Some(evaluate_geometry_entry_sdf(a, p)?.min(evaluate_geometry_entry_sdf(b, p)?))
        }
        GeometryEntryIR::Intersection { a, b, .. } => {
            Some(evaluate_geometry_entry_sdf(a, p)?.max(evaluate_geometry_entry_sdf(b, p)?))
        }
        _ => None,
    }
}

/// Evaluate exact Tier-1 outward unit normal vector (before polarity flip) for
/// `GeometryEntryIR` at world coordinate `p`.
pub(crate) fn evaluate_analytic_outward_normal(
    entry: &GeometryEntryIR,
    p: [f64; 3],
) -> Result<[f64; 3], String> {
    match entry {
        GeometryEntryIR::Sphere { radius, .. } => {
            let scale = radius.abs().max(1.0e-12);
            let scaled = [p[0] / scale, p[1] / scale, p[2] / scale];
            normalize_nondegenerate_normal(scaled, 1.0, "analytic_sdf Sphere normal")
        }
        GeometryEntryIR::Ellipsoid { radii, .. } => {
            let [rx, ry, rz] = *radii;
            let r_max = rx.abs().max(ry.abs()).max(rz.abs()).max(1.0e-12);
            let raw = [
                r_max * p[0] / (rx * rx),
                r_max * p[1] / (ry * ry),
                r_max * p[2] / (rz * rz),
            ];
            normalize_nondegenerate_normal(raw, 1.0, "analytic_sdf Ellipsoid normal")
        }
        GeometryEntryIR::Cylinder { radius, axis, .. } => {
            let u = unit_axis_or_z(*axis);
            let axial = dot3(p, u);
            let perp = sub3(p, [axial * u[0], axial * u[1], axial * u[2]]);
            let scale = radius.abs().max(1.0e-12);
            let scaled = [perp[0] / scale, perp[1] / scale, perp[2] / scale];
            normalize_nondegenerate_normal(scaled, 1.0, "analytic_sdf Cylinder radial normal")
        }
        GeometryEntryIR::Ellipse { radii, .. } => {
            let [rx, ry] = *radii;
            let r_max = rx.abs().max(ry.abs()).max(1.0e-12);
            let raw = [r_max * p[0] / (rx * rx), r_max * p[1] / (ry * ry), 0.0];
            normalize_nondegenerate_normal(raw, 1.0, "analytic_sdf Ellipse lateral normal")
        }
        GeometryEntryIR::Cone {
            radius_bottom,
            radius_top,
            height,
            axis,
            ..
        } => {
            let u = unit_axis_or_z(*axis);
            let axial = dot3(p, u);
            let perp = sub3(p, [axial * u[0], axial * u[1], axial * u[2]]);
            let r_max = radius_bottom.abs().max(radius_top.abs()).max(1.0e-12);
            let r_hat = normalize_nondegenerate_normal(
                [perp[0] / r_max, perp[1] / r_max, perp[2] / r_max],
                1.0,
                "analytic_sdf Cone radial axis",
            )?;
            let slope = (*radius_bottom - *radius_top) / *height;
            let raw = [
                r_hat[0] + slope * u[0],
                r_hat[1] + slope * u[1],
                r_hat[2] + slope * u[2],
            ];
            normalize_nondegenerate_normal(raw, 1.0, "analytic_sdf Cone lateral normal")
        }
        GeometryEntryIR::Torus {
            major_radius,
            minor_radius,
            axis,
            ..
        } => {
            let u = unit_axis_or_z(*axis);
            let axial = dot3(p, u);
            let perp = sub3(p, [axial * u[0], axial * u[1], axial * u[2]]);
            let r_maj = major_radius.abs().max(1.0e-12);
            let r_hat = normalize_nondegenerate_normal(
                [perp[0] / r_maj, perp[1] / r_maj, perp[2] / r_maj],
                1.0,
                "analytic_sdf Torus symmetry axis",
            )?;
            let tube_center = [
                *major_radius * r_hat[0],
                *major_radius * r_hat[1],
                *major_radius * r_hat[2],
            ];
            let tube_vec = sub3(p, tube_center);
            let r_min = minor_radius.abs().max(1.0e-12);
            let scaled = [
                tube_vec[0] / r_min,
                tube_vec[1] / r_min,
                tube_vec[2] / r_min,
            ];
            normalize_nondegenerate_normal(scaled, 1.0, "analytic_sdf Torus tube normal")
        }
        GeometryEntryIR::SinWaveguide {
            period,
            amplitude,
            phase,
            ..
        } => {
            let dz_dx = *amplitude * (TAU / *period) * ((TAU / *period) * p[0] + *phase).cos();
            normalize_nondegenerate_normal([-dz_dx, 0.0, 1.0], 1.0, "analytic_sdf SinWaveguide")
        }
        GeometryEntryIR::ArchWaveguide {
            length,
            arch_height,
            ..
        } => {
            let t = (p[0] + 0.5 * *length) / *length;
            let dz_dx = (*arch_height * PI / *length) * (PI * t).cos();
            normalize_nondegenerate_normal([-dz_dx, 0.0, 1.0], 1.0, "analytic_sdf ArchWaveguide")
        }
        GeometryEntryIR::WrinkleShell {
            width,
            period_y,
            profile_expr,
            z0,
            ..
        } => {
            let compiled = crate::geometry::compile_wrinkle_profile(profile_expr)?;
            let n = crate::geometry::evaluate_wrinkle_shell_normal(
                &compiled, *width, *period_y, *z0, p,
            );
            normalize_nondegenerate_normal(n, 1.0, "analytic_sdf WrinkleShell")
        }
        GeometryEntryIR::Box { size, .. } => {
            let nx = (p[0] / (0.5 * size[0])).abs();
            let ny = (p[1] / (0.5 * size[1])).abs();
            let nz = (p[2] / (0.5 * size[2])).abs();
            let m = nx.max(ny).max(nz);
            if m <= DEGENERATE_NORMAL_NORM_MIN {
                return Err(
                    "degenerate_normal_field: analytic_sdf Box normal is degenerate at exact box center (use a uniform constant axis for flat planar boxes)"
                        .to_string(),
                );
            }
            if nz >= nx && nz >= ny {
                Ok([0.0, 0.0, if p[2] >= 0.0 { 1.0 } else { -1.0 }])
            } else if ny >= nx {
                Ok([0.0, if p[1] >= 0.0 { 1.0 } else { -1.0 }, 0.0])
            } else {
                Ok([if p[0] >= 0.0 { 1.0 } else { -1.0 }, 0.0, 0.0])
            }
        }
        GeometryEntryIR::Translate { base, by, .. } => {
            evaluate_analytic_outward_normal(base, sub3(p, *by))
        }
        GeometryEntryIR::Transform {
            child,
            translation,
            rotation_quat,
            scale,
            pivot,
            ..
        } => {
            let local = apply_trs_inverse_local(p, *translation, *rotation_quat, *scale, *pivot);
            let n_local = evaluate_analytic_outward_normal(child, local)?;
            // Covariant normal transform: (R * S)^{-T} n_local = R * S^{-1} n_local.
            let inv_scaled = [
                n_local[0] / scale[0],
                n_local[1] / scale[1],
                n_local[2] / scale[2],
            ];
            let rotated = rotate_vec3_by_quat(inv_scaled, *rotation_quat);
            normalize_nondegenerate_normal(rotated, 1.0, "analytic_sdf Transform normal")
        }
        GeometryEntryIR::SlicePlane { child, .. } => {
            // Slicing a curved shell (e.g. hemisphere or half-tube) preserves the
            // smooth curved surface normal of the underlying shell.
            evaluate_analytic_outward_normal(child, p)
        }
        GeometryEntryIR::Difference { base, tool, .. } => {
            if is_concentric_hollow_shell(base, tool) {
                evaluate_analytic_outward_normal(base, p)
            } else {
                evaluate_sdf_fd_normal(entry, p)
            }
        }
        GeometryEntryIR::Union { .. } | GeometryEntryIR::Intersection { .. } => {
            evaluate_sdf_fd_normal(entry, p)
        }
        _ => Err(format!(
            "surface_normal tier 'analytic_sdf' does not support geometry '{}'",
            entry.name()
        )),
    }
}

fn evaluate_sdf_fd_normal(entry: &GeometryEntryIR, p: [f64; 3]) -> Result<[f64; 3], String> {
    let h = 1.0e-11;
    let gx = (evaluate_geometry_entry_sdf(entry, [p[0] + h, p[1], p[2]])
        .ok_or_else(|| "analytic_sdf unavailable for CSG geometry".to_string())?
        - evaluate_geometry_entry_sdf(entry, [p[0] - h, p[1], p[2]])
            .ok_or_else(|| "analytic_sdf unavailable for CSG geometry".to_string())?)
        / (2.0 * h);
    let gy = (evaluate_geometry_entry_sdf(entry, [p[0], p[1] + h, p[2]])
        .ok_or_else(|| "analytic_sdf unavailable for CSG geometry".to_string())?
        - evaluate_geometry_entry_sdf(entry, [p[0], p[1] - h, p[2]])
            .ok_or_else(|| "analytic_sdf unavailable for CSG geometry".to_string())?)
        / (2.0 * h);
    let gz = (evaluate_geometry_entry_sdf(entry, [p[0], p[1], p[2] + h])
        .ok_or_else(|| "analytic_sdf unavailable for CSG geometry".to_string())?
        - evaluate_geometry_entry_sdf(entry, [p[0], p[1], p[2] - h])
            .ok_or_else(|| "analytic_sdf unavailable for CSG geometry".to_string())?)
        / (2.0 * h);
    normalize_nondegenerate_normal([gx, gy, gz], 1.0, "analytic_sdf CSG gradient")
}

/// Build an SDF closure for curved FDM cut-cell `boundary_correction` (`T0`/`T1`).
///
/// Supports `Cylinder`, `Sphere`, `Ellipsoid`, `Cone`, `Torus`, `Ellipse`,
/// `SinWaveguide`, `ArchWaveguide`, plus `Translate`, `Transform`, `SlicePlane`,
/// `Difference`, `Union`, and `Intersection` over them. Deliberately returns
/// `None` for flat axis-aligned `Box` and unsupported shapes (`Imported`,
/// `PolygonPrism`) so existing fail-closed capability contracts remain intact.
pub(crate) fn build_curved_sdf_for_shape(
    shape: &GeometryShape,
) -> Option<Box<dyn Fn(f64, f64, f64) -> f64>> {
    if !shape_is_curved_sdf_supported(shape) {
        return None;
    }
    let entry = shape_to_sdf_entry(shape)?;
    Some(Box::new(move |x, y, z| {
        evaluate_geometry_entry_sdf(&entry, [x, y, z]).unwrap_or(1.0)
    }))
}

fn shape_is_curved_sdf_supported(shape: &GeometryShape) -> bool {
    match shape {
        GeometryShape::Cylinder { .. }
        | GeometryShape::Sphere { .. }
        | GeometryShape::Ellipsoid { .. }
        | GeometryShape::Ellipse { .. }
        | GeometryShape::Cone { .. }
        | GeometryShape::Torus { .. }
        | GeometryShape::SinWaveguide { .. }
        | GeometryShape::ArchWaveguide { .. }
        | GeometryShape::WrinkleShell { .. } => true,
        GeometryShape::Translate { child, .. }
        | GeometryShape::Transform { child, .. }
        | GeometryShape::SlicePlane { child, .. } => shape_is_curved_sdf_supported(child),
        GeometryShape::Difference { base, tool } => {
            shape_is_sdf_composable(base)
                && shape_is_sdf_composable(tool)
                && (shape_is_curved_sdf_supported(base) || shape_is_curved_sdf_supported(tool))
        }
        GeometryShape::Union { a, b } | GeometryShape::Intersection { a, b } => {
            shape_is_sdf_composable(a)
                && shape_is_sdf_composable(b)
                && (shape_is_curved_sdf_supported(a) || shape_is_curved_sdf_supported(b))
        }
        GeometryShape::Box { .. }
        | GeometryShape::PolygonPrism { .. }
        | GeometryShape::Xor { .. }
        | GeometryShape::Array3D { .. }
        | GeometryShape::Woodpile(_)
        | GeometryShape::Imported { .. } => false,
    }
}

fn shape_is_sdf_composable(shape: &GeometryShape) -> bool {
    match shape {
        GeometryShape::Box { .. }
        | GeometryShape::Cylinder { .. }
        | GeometryShape::Sphere { .. }
        | GeometryShape::Ellipsoid { .. }
        | GeometryShape::Ellipse { .. }
        | GeometryShape::Cone { .. }
        | GeometryShape::Torus { .. }
        | GeometryShape::SinWaveguide { .. }
        | GeometryShape::ArchWaveguide { .. }
        | GeometryShape::WrinkleShell { .. } => true,
        GeometryShape::Translate { child, .. }
        | GeometryShape::Transform { child, .. }
        | GeometryShape::SlicePlane { child, .. } => shape_is_sdf_composable(child),
        GeometryShape::Difference { base, tool } => {
            shape_is_sdf_composable(base) && shape_is_sdf_composable(tool)
        }
        GeometryShape::Union { a, b } | GeometryShape::Intersection { a, b } => {
            shape_is_sdf_composable(a) && shape_is_sdf_composable(b)
        }
        _ => false,
    }
}

fn shape_to_sdf_entry(shape: &GeometryShape) -> Option<GeometryEntryIR> {
    match shape {
        GeometryShape::Box { size } => Some(GeometryEntryIR::Box {
            name: "sdf_box".to_string(),
            size: *size,
        }),
        GeometryShape::Cylinder {
            radius,
            height,
            axis,
        } => Some(GeometryEntryIR::Cylinder {
            name: "sdf_cyl".to_string(),
            radius: *radius,
            height: *height,
            axis: *axis,
        }),
        GeometryShape::Sphere { radius } => Some(GeometryEntryIR::Sphere {
            name: "sdf_sphere".to_string(),
            radius: *radius,
        }),
        GeometryShape::Ellipsoid { radii } => Some(GeometryEntryIR::Ellipsoid {
            name: "sdf_ellipsoid".to_string(),
            radii: *radii,
        }),
        GeometryShape::Ellipse { radii, height } => Some(GeometryEntryIR::Ellipse {
            name: "sdf_ellipse".to_string(),
            radii: *radii,
            height: *height,
        }),
        GeometryShape::Cone {
            radius_bottom,
            radius_top,
            height,
            axis,
        } => Some(GeometryEntryIR::Cone {
            name: "sdf_cone".to_string(),
            radius_bottom: *radius_bottom,
            radius_top: *radius_top,
            height: *height,
            axis: *axis,
        }),
        GeometryShape::Torus {
            major_radius,
            minor_radius,
            axis,
        } => Some(GeometryEntryIR::Torus {
            name: "sdf_torus".to_string(),
            major_radius: *major_radius,
            minor_radius: *minor_radius,
            axis: *axis,
        }),
        GeometryShape::SinWaveguide {
            length,
            width,
            height,
            period,
            amplitude,
            phase,
            z0,
        } => Some(GeometryEntryIR::SinWaveguide {
            name: "sdf_sin".to_string(),
            length: *length,
            width: *width,
            height: *height,
            period: *period,
            amplitude: *amplitude,
            phase: *phase,
            z0: *z0,
        }),
        GeometryShape::ArchWaveguide {
            length,
            width,
            height,
            arch_height,
            z0,
        } => Some(GeometryEntryIR::ArchWaveguide {
            name: "sdf_arch".to_string(),
            length: *length,
            width: *width,
            height: *height,
            arch_height: *arch_height,
            z0: *z0,
        }),
        GeometryShape::WrinkleShell {
            width,
            period_y,
            thickness,
            profile_expr,
            membrane_strain,
            c13_over_c33,
            z0,
        } => Some(GeometryEntryIR::WrinkleShell {
            name: "sdf_wrinkle_shell".to_string(),
            width: *width,
            period_y: *period_y,
            thickness: *thickness,
            profile_expr: profile_expr.clone(),
            membrane_strain: *membrane_strain,
            c13_over_c33: *c13_over_c33,
            z0: *z0,
        }),
        GeometryShape::Translate { child, by } => Some(GeometryEntryIR::Translate {
            name: "sdf_tr".to_string(),
            base: Box::new(shape_to_sdf_entry(child)?),
            by: *by,
        }),
        GeometryShape::Transform {
            child,
            translation,
            rotation_quat,
            scale,
            pivot,
        } => Some(GeometryEntryIR::Transform {
            name: "sdf_xform".to_string(),
            child: Box::new(shape_to_sdf_entry(child)?),
            translation: *translation,
            rotation_quat: *rotation_quat,
            scale: *scale,
            pivot: *pivot,
        }),
        GeometryShape::SlicePlane {
            child,
            plane_origin,
            plane_normal,
            keep_side,
        } => Some(GeometryEntryIR::SlicePlane {
            name: "sdf_slice".to_string(),
            child: Box::new(shape_to_sdf_entry(child)?),
            plane_origin: *plane_origin,
            plane_normal: *plane_normal,
            keep_side: keep_side.clone(),
        }),
        GeometryShape::Difference { base, tool } => Some(GeometryEntryIR::Difference {
            name: "sdf_diff".to_string(),
            base: Box::new(shape_to_sdf_entry(base)?),
            tool: Box::new(shape_to_sdf_entry(tool)?),
        }),
        GeometryShape::Union { a, b } => Some(GeometryEntryIR::Union {
            name: "sdf_union".to_string(),
            a: Box::new(shape_to_sdf_entry(a)?),
            b: Box::new(shape_to_sdf_entry(b)?),
        }),
        GeometryShape::Intersection { a, b } => Some(GeometryEntryIR::Intersection {
            name: "sdf_inter".to_string(),
            a: Box::new(shape_to_sdf_entry(a)?),
            b: Box::new(shape_to_sdf_entry(b)?),
        }),
        _ => None,
    }
}

/// Optional mesh/grid context passed into the 4-tier normal resolver so Tier 3
/// (`mesh_harmonic`) can run on imported `.stl`/`.msh` geometries and FDM masks.
#[derive(Clone, Copy)]
pub(crate) enum SurfaceNormalContext<'a> {
    FdmGrid {
        grid_cells: [u32; 3],
        cell_size: [f64; 3],
        active_mask: Option<&'a [bool]>,
    },
    FemMesh {
        mesh: &'a MeshIR,
        /// Global mesh node indices corresponding 1:1 to `points`.
        node_indices: &'a [usize],
        /// Range of 3D elements belonging to this magnetic object segment
        /// (`element_start..element_start + element_count`).
        element_start: usize,
        element_count: usize,
    },
    None,
}

/// Resolve a `SurfaceNormal` field on `points` using the 4-tier pipeline.
pub(crate) fn resolve_surface_normal_points(
    geometry: Option<&GeometryEntryIR>,
    points: &[[f64; 3]],
    polarity: SurfaceNormalPolarityIR,
    source: SurfaceNormalSourceIR,
    context: SurfaceNormalContext<'_>,
) -> Result<Vec<[f64; 3]>, String> {
    let sign = polarity.sign();
    let active_mask = match context {
        SurfaceNormalContext::FdmGrid { active_mask, .. } => active_mask,
        _ => None,
    };

    match source {
        SurfaceNormalSourceIR::AnalyticSdf => {
            let geom = geometry.ok_or_else(|| {
                "surface_normal source='analytic_sdf' requires a geometry entry for the owner object"
                    .to_string()
            })?;
            if !geometry_supports_analytic_normal(geom) {
                return Err(format!(
                    "surface_normal source='analytic_sdf' is not supported for geometry '{}'; use source='auto' or source='mesh_harmonic'",
                    geom.name()
                ));
            }
            evaluate_analytic_normals_for_points(geom, points, sign, active_mask)
        }
        SurfaceNormalSourceIR::CadBrep => Err(
            "surface_normal source='cad_brep' requested, but CAD B-Rep normal metadata is not materialized on this mesh; use source='auto', 'analytic_sdf', or 'mesh_harmonic'"
                .to_string(),
        ),
        SurfaceNormalSourceIR::MeshHarmonic => {
            evaluate_tier3_mesh_harmonic(points, sign, context)
        }
        SurfaceNormalSourceIR::Auto => {
            if let Some(geom) = geometry {
                if geometry_supports_analytic_normal(geom) {
                    return evaluate_analytic_normals_for_points(geom, points, sign, active_mask);
                }
            }
            evaluate_tier3_mesh_harmonic(points, sign, context)
        }
    }
}

fn evaluate_analytic_normals_for_points(
    geom: &GeometryEntryIR,
    points: &[[f64; 3]],
    polarity_sign: f64,
    active_mask: Option<&[bool]>,
) -> Result<Vec<[f64; 3]>, String> {
    let mut out = Vec::with_capacity(points.len());
    for (idx, &p) in points.iter().enumerate() {
        let is_active = active_mask.map_or(true, |mask| mask.get(idx).copied().unwrap_or(false));
        if !is_active {
            // Inactive vacuum cells never enter the Hamiltonian; keep a valid unit sentinel.
            out.push([0.0, 0.0, polarity_sign]);
            continue;
        }
        let n = evaluate_analytic_outward_normal(geom, p)?;
        out.push([
            polarity_sign * n[0],
            polarity_sign * n[1],
            polarity_sign * n[2],
        ]);
    }
    Ok(out)
}

fn evaluate_tier3_mesh_harmonic(
    points: &[[f64; 3]],
    polarity_sign: f64,
    context: SurfaceNormalContext<'_>,
) -> Result<Vec<[f64; 3]>, String> {
    match context {
        SurfaceNormalContext::FemMesh {
            mesh,
            node_indices,
            element_start,
            element_count,
        } => resolve_fem_mesh_harmonic_normals(
            mesh,
            node_indices,
            element_start,
            element_count,
            polarity_sign,
        ),
        SurfaceNormalContext::FdmGrid {
            grid_cells,
            cell_size,
            active_mask,
        } => resolve_fdm_mask_normals(grid_cells, cell_size, active_mask, points.len(), polarity_sign),
        SurfaceNormalContext::None => Err(
            "surface_normal tier 'mesh_harmonic' requires an FEM mesh or FDM grid context"
                .to_string(),
        ),
    }
}

/// Extract faces of a 3D FEM element (node indices in global mesh numbering).
fn element_faces(elem_type: FemCellTypeIR, nodes: &[u32]) -> Vec<Vec<usize>> {
    let g = |i: usize| nodes[i] as usize;
    match elem_type {
        FemCellTypeIR::Tet4 if nodes.len() >= 4 => vec![
            vec![g(0), g(2), g(1)],
            vec![g(0), g(1), g(3)],
            vec![g(1), g(2), g(3)],
            vec![g(0), g(3), g(2)],
        ],
        FemCellTypeIR::Prism6 if nodes.len() >= 6 => vec![
            vec![g(0), g(2), g(1)],
            vec![g(3), g(4), g(5)],
            vec![g(0), g(1), g(4), g(3)],
            vec![g(1), g(2), g(5), g(4)],
            vec![g(2), g(0), g(3), g(5)],
        ],
        FemCellTypeIR::Pyramid5 if nodes.len() >= 5 => vec![
            vec![g(0), g(3), g(2), g(1)],
            vec![g(0), g(1), g(4)],
            vec![g(1), g(2), g(4)],
            vec![g(2), g(3), g(4)],
            vec![g(3), g(0), g(4)],
        ],
        FemCellTypeIR::Hex8 if nodes.len() >= 8 => vec![
            vec![g(0), g(3), g(2), g(1)],
            vec![g(4), g(5), g(6), g(7)],
            vec![g(0), g(1), g(5), g(4)],
            vec![g(1), g(2), g(6), g(5)],
            vec![g(2), g(3), g(7), g(6)],
            vec![g(3), g(0), g(4), g(7)],
        ],
        _ => Vec::new(),
    }
}

fn resolve_fem_mesh_harmonic_normals(
    mesh: &MeshIR,
    node_indices: &[usize],
    element_start: usize,
    element_count: usize,
    polarity_sign: f64,
) -> Result<Vec<[f64; 3]>, String> {
    if node_indices.is_empty() {
        return Ok(Vec::new());
    }
    let elem_end = (element_start + element_count).min(mesh.cells.len());
    if elem_end <= element_start {
        return Err(
            "surface_normal mesh_harmonic: object segment contains no 3D volume elements"
                .to_string(),
        );
    }

    // 1. Collect all 3D faces belonging to elements in this object segment and
    //    keep only faces appearing once (the exact object boundary, even when
    //    embedded inside a shared-domain airbox!).
    struct FaceRecord {
        verts: Vec<usize>,
        elem_centroid: [f64; 3],
        count: usize,
    }
    let mut face_map: HashMap<Vec<usize>, FaceRecord> = HashMap::new();
    let mut adjacency: BTreeMap<usize, HashSet<usize>> = BTreeMap::new();

    for elem_idx in element_start..elem_end {
        let Some(elem_type) = mesh.cells.types.get(elem_idx).copied() else {
            continue;
        };
        let Some(elem_nodes) = mesh.cells.item_nodes(elem_idx) else {
            continue;
        };
        if elem_nodes.is_empty() {
            continue;
        }
        let mut centroid = [0.0; 3];
        for &n in elem_nodes {
            let p = mesh.nodes[n as usize];
            centroid[0] += p[0];
            centroid[1] += p[1];
            centroid[2] += p[2];
        }
        let inv = 1.0 / elem_nodes.len() as f64;
        centroid = [centroid[0] * inv, centroid[1] * inv, centroid[2] * inv];

        // Build vertex adjacency graph across element vertices for harmonic interior extension.
        for i in 0..elem_nodes.len() {
            let u = elem_nodes[i] as usize;
            let entry = adjacency.entry(u).or_default();
            for j in 0..elem_nodes.len() {
                if i != j {
                    entry.insert(elem_nodes[j] as usize);
                }
            }
        }

        for face in element_faces(elem_type, elem_nodes) {
            let mut key = face.clone();
            key.sort_unstable();
            face_map
                .entry(key)
                .and_modify(|rec| rec.count += 1)
                .or_insert(FaceRecord {
                    verts: face,
                    elem_centroid: centroid,
                    count: 1,
                });
        }
    }

    // 2. Triangulate boundary faces and orient every triangle strictly outward
    //    from its incident magnetic element centroid.
    struct BoundaryTri {
        verts: [usize; 3],
        area_vec: [f64; 3], // 0.5 * (p1 - p0) x (p2 - p0), pointing outward from solid
    }
    let mut tris: Vec<BoundaryTri> = Vec::new();
    for rec in face_map.values() {
        if rec.count != 1 || rec.verts.len() < 3 {
            continue;
        }
        let v = &rec.verts;
        let sub_tris: Vec<[usize; 3]> = if v.len() == 3 {
            vec![[v[0], v[1], v[2]]]
        } else {
            vec![[v[0], v[1], v[2]], [v[0], v[2], v[3]]]
        };
        for [a, b, c] in sub_tris {
            let pa = mesh.nodes[a];
            let pb = mesh.nodes[b];
            let pc = mesh.nodes[c];
            let mut area = cross3(sub3(pb, pa), sub3(pc, pa));
            area = [0.5 * area[0], 0.5 * area[1], 0.5 * area[2]];
            let f_center = [
                (pa[0] + pb[0] + pc[0]) / 3.0,
                (pa[1] + pb[1] + pc[1]) / 3.0,
                (pa[2] + pb[2] + pc[2]) / 3.0,
            ];
            let outward = sub3(f_center, rec.elem_centroid);
            if dot3(area, outward) < 0.0 {
                tris.push(BoundaryTri {
                    verts: [a, c, b],
                    area_vec: [-area[0], -area[1], -area[2]],
                });
            } else {
                tris.push(BoundaryTri {
                    verts: [a, b, c],
                    area_vec: area,
                });
            }
        }
    }

    if tris.is_empty() {
        return Err(
            "surface_normal mesh_harmonic: failed to extract any boundary triangles from FEM object"
                .to_string(),
        );
    }

    // 3. Connected-component signed-volume reconciliation for closed hollow shells
    //    (e.g. spherical shells or imported buckyball .stl meshes):
    //    An outer closed shell has V(C) > 0, while an inner cavity boundary has
    //    V(C) < 0 (solid outward points into the cavity). Flipping V(C) < 0
    //    components makes inner and outer walls consistently outward!
    let mut edge_to_tris: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for (ti, tri) in tris.iter().enumerate() {
        for e in 0..3 {
            let u = tri.verts[e];
            let v = tri.verts[(e + 1) % 3];
            let key = if u < v { (u, v) } else { (v, u) };
            edge_to_tris.entry(key).or_default().push(ti);
        }
    }

    let mut comp_id = vec![usize::MAX; tris.len()];
    let mut comp_vols: Vec<(f64, bool)> = Vec::new();
    for start in 0..tris.len() {
        if comp_id[start] != usize::MAX {
            continue;
        }
        let cid = comp_vols.len();
        let mut queue = VecDeque::new();
        queue.push_back(start);
        comp_id[start] = cid;
        let mut signed_vol6 = 0.0;
        let mut is_closed = true;
        while let Some(ti) = queue.pop_front() {
            let [a, b, c] = tris[ti].verts;
            signed_vol6 += dot3(mesh.nodes[a], cross3(mesh.nodes[b], mesh.nodes[c]));
            for e in 0..3 {
                let u = tris[ti].verts[e];
                let v = tris[ti].verts[(e + 1) % 3];
                let key = if u < v { (u, v) } else { (v, u) };
                if let Some(incident) = edge_to_tris.get(&key) {
                    if incident.len() != 2 {
                        is_closed = false;
                    }
                    for &nbr in incident {
                        if comp_id[nbr] == usize::MAX {
                            comp_id[nbr] = cid;
                            queue.push_back(nbr);
                        }
                    }
                }
            }
        }
        comp_vols.push((signed_vol6 / 6.0, is_closed));
    }

    let closed_count = comp_vols.iter().filter(|(_, closed)| *closed).count();
    let has_positive_closed = comp_vols
        .iter()
        .any(|(vol, closed)| *closed && *vol > 0.0);
    if closed_count >= 2 && has_positive_closed {
        for (ti, tri) in tris.iter_mut().enumerate() {
            let (vol, closed) = comp_vols[comp_id[ti]];
            if closed && vol < 0.0 {
                tri.area_vec = [-tri.area_vec[0], -tri.area_vec[1], -tri.area_vec[2]];
            }
        }
    }

    // 4. Accumulate area-weighted vertex normals on boundary vertices.
    let mut bnd_accum: HashMap<usize, [f64; 3]> = HashMap::new();
    for tri in &tris {
        for &v in &tri.verts {
            let entry = bnd_accum.entry(v).or_insert([0.0; 3]);
            entry[0] += tri.area_vec[0];
            entry[1] += tri.area_vec[1];
            entry[2] += tri.area_vec[2];
        }
    }

    let mut nodal_normals: HashMap<usize, [f64; 3]> = HashMap::new();
    let mut is_boundary: HashSet<usize> = HashSet::new();
    for (&v, &acc) in &bnd_accum {
        let unit = normalize_nondegenerate_normal(
            acc,
            1.0,
            &format!("mesh_harmonic boundary vertex {v}"),
        )?;
        nodal_normals.insert(v, unit);
        is_boundary.insert(v);
    }

    // 5. Discrete harmonic Laplace extension into interior vertices (if any).
    let interior_nodes: Vec<usize> = node_indices
        .iter()
        .copied()
        .filter(|v| !is_boundary.contains(v))
        .collect();
    if !interior_nodes.is_empty() {
        for &v in &interior_nodes {
            nodal_normals.insert(v, [0.0, 0.0, 0.0]);
        }
        for _iter in 0..500 {
            let mut max_delta = 0.0f64;
            for &v in &interior_nodes {
                let Some(nbrs) = adjacency.get(&v) else {
                    continue;
                };
                if nbrs.is_empty() {
                    continue;
                }
                let mut sum = [0.0; 3];
                let mut deg = 0usize;
                for &u in nbrs {
                    if let Some(&nu) = nodal_normals.get(&u) {
                        sum[0] += nu[0];
                        sum[1] += nu[1];
                        sum[2] += nu[2];
                        deg += 1;
                    }
                }
                if deg > 0 {
                    let next = [
                        sum[0] / deg as f64,
                        sum[1] / deg as f64,
                        sum[2] / deg as f64,
                    ];
                    let prev = nodal_normals[&v];
                    let d = (next[0] - prev[0])
                        .abs()
                        .max((next[1] - prev[1]).abs())
                        .max((next[2] - prev[2]).abs());
                    if d > max_delta {
                        max_delta = d;
                    }
                    nodal_normals.insert(v, next);
                }
            }
            if max_delta < 1.0e-11 {
                break;
            }
        }
    }

    // 6. Final per-node normalization + degenerate_normal_field guard.
    let mut out = Vec::with_capacity(node_indices.len());
    for &v in node_indices {
        let raw = nodal_normals.get(&v).copied().unwrap_or([0.0; 3]);
        let unit = normalize_nondegenerate_normal(
            raw,
            polarity_sign,
            &format!("mesh_harmonic FEM node {v}"),
        )?;
        out.push(unit);
    }
    Ok(out)
}

fn resolve_fdm_mask_normals(
    grid_cells: [u32; 3],
    cell_size: [f64; 3],
    active_mask: Option<&[bool]>,
    point_count: usize,
    polarity_sign: f64,
) -> Result<Vec<[f64; 3]>, String> {
    let [nx, ny, nz] = [
        grid_cells[0] as usize,
        grid_cells[1] as usize,
        grid_cells[2] as usize,
    ];
    let total = nx * ny * nz;
    if total != point_count {
        return Err(format!(
            "surface_normal mesh_harmonic FDM grid cell count {total} != point count {point_count}"
        ));
    }
    let Some(mask) = active_mask else {
        return Err(
            "degenerate_normal_field: surface_normal mesh_harmonic on an unmasked rectangular FDM box has no curved boundary (use a uniform axis or curved geometry)"
                .to_string(),
        );
    };
    let idx = |x: usize, y: usize, z: usize| x + nx * (y + ny * z);
    let mut chi = vec![0.0f64; total];
    for i in 0..total {
        if mask[i] {
            chi[i] = 1.0;
        }
    }

    // 3-pass separable 1D [0.25, 0.5, 0.25] smoothing to obtain a smooth indicator gradient.
    let mut tmp = vec![0.0f64; total];
    for _pass in 0..3 {
        // X pass
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let c = chi[idx(x, y, z)];
                    let l = if x > 0 { chi[idx(x - 1, y, z)] } else { 0.0 };
                    let r = if x + 1 < nx { chi[idx(x + 1, y, z)] } else { 0.0 };
                    tmp[idx(x, y, z)] = 0.25 * l + 0.5 * c + 0.25 * r;
                }
            }
        }
        chi.copy_from_slice(&tmp);
        // Y pass
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let c = chi[idx(x, y, z)];
                    let l = if y > 0 { chi[idx(x, y - 1, z)] } else { 0.0 };
                    let r = if y + 1 < ny { chi[idx(x, y + 1, z)] } else { 0.0 };
                    tmp[idx(x, y, z)] = 0.25 * l + 0.5 * c + 0.25 * r;
                }
            }
        }
        chi.copy_from_slice(&tmp);
        // Z pass
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let c = chi[idx(x, y, z)];
                    let l = if z > 0 { chi[idx(x, y, z - 1)] } else { 0.0 };
                    let r = if z + 1 < nz { chi[idx(x, y, z + 1)] } else { 0.0 };
                    tmp[idx(x, y, z)] = 0.25 * l + 0.5 * c + 0.25 * r;
                }
            }
        }
        chi.copy_from_slice(&tmp);
    }

    let mut out = vec![[0.0, 0.0, polarity_sign]; total];
    let scale = cell_size[0].min(cell_size[1]).min(cell_size[2]).max(1.0e-12);
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let i = idx(x, y, z);
                if !mask[i] {
                    continue;
                }
                let xm = if x > 0 { chi[idx(x - 1, y, z)] } else { 0.0 };
                let xp = if x + 1 < nx { chi[idx(x + 1, y, z)] } else { 0.0 };
                let ym = if y > 0 { chi[idx(x, y - 1, z)] } else { 0.0 };
                let yp = if y + 1 < ny { chi[idx(x, y + 1, z)] } else { 0.0 };
                let zm = if z > 0 { chi[idx(x, y, z - 1)] } else { 0.0 };
                let zp = if z + 1 < nz { chi[idx(x, y, z + 1)] } else { 0.0 };
                // Outward normal points down the indicator gradient (-∇chi).
                let gx = -(xp - xm) / (2.0 * cell_size[0]) * scale;
                let gy = -(yp - ym) / (2.0 * cell_size[1]) * scale;
                let gz = -(zp - zm) / (2.0 * cell_size[2]) * scale;
                out[i] = normalize_nondegenerate_normal(
                    [gx, gy, gz],
                    polarity_sign,
                    &format!("mesh_harmonic FDM cell ({x},{y},{z})"),
                )?;
            }
        }
    }
    Ok(out)
}
