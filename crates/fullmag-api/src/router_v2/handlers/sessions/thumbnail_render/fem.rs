//! Home renders all material facets, including curved edges. Keep one small tag per
//! source face and a fixed-size depth buffer, never a sorted copy of the triangles.
use fullmag_runner::FemMeshPayload;

use crate::router_v2::handlers::shared::FacetGlobalOrdinalIndex;

use super::{
    append_box_wireframe, cross, dot, encode_rgb_png, normalize, paint_background, sub,
    vec3_finite, Camera, Pixmap, PreviewScene, Projected, Vec3, AIRBOX_LINE_COLOR,
    ANTENNA_COLOR, OBJECT_PALETTE, THUMBNAIL_HEIGHT, THUMBNAIL_WIDTH,
};

type Color = [u8; 3];

#[derive(Clone, Copy)]
enum Face {
    Unassigned,
    Air,
    Interface(Color),
    Exterior,
    Body(Color),
}

impl Face {
    // Surface selectors can overlap the volume parts' face ranges. The owning
    // body determines the colour, regardless of the order of the annotations.
    fn assign(&mut self, incoming: Self) {
        use Face::*;
        match (*self, incoming) {
            (Body(_), _) | (Exterior, Interface(_) | Air) | (Interface(_), Air) => {}
            _ => *self = incoming,
        }
    }

    fn color(self) -> Option<Color> {
        match self {
            Self::Air | Self::Exterior => None,
            Self::Body(c) | Self::Interface(c) => Some(c),
            Self::Unassigned => Some(OBJECT_PALETTE[0]), // Single or legacy mesh.
        }
    }
}

fn classify(mesh: &FemMeshPayload) -> Vec<Face> {
    let mut faces = vec![Face::Unassigned; mesh.facets.len()];
    let mut next_body = 0;
    let mut global_index = None;
    for part in &mesh.mesh_parts {
        let tag = match part.role.to_ascii_lowercase().as_str() {
            "outer_boundary" => Face::Exterior,
            "air" | "airbox" | "transition_air" | "far_air" | "void" | "background" => Face::Air,
            "interface" => Face::Interface(OBJECT_PALETTE[0]),
            "antenna" | "conductor" => Face::Body(ANTENNA_COLOR),
            _ => {
                let color = OBJECT_PALETTE[next_body % OBJECT_PALETTE.len()];
                next_body += 1;
                Face::Body(color)
            }
        };
        // Match the selector precedence of mesh_part_surface_faces_with_indices.
        // Build the reverse map only for meshes that use global ordinals.
        if !part.facet_global_ordinals.is_empty() {
            let index = global_index.get_or_insert_with(|| FacetGlobalOrdinalIndex::new(&mesh.facets));
            for &ordinal in &part.facet_global_ordinals {
                if let Some(face) = index.get(ordinal).and_then(|i| faces.get_mut(i)) {
                    face.assign(tag);
                }
            }
        } else if part.boundary_face_indices.is_empty() {
            let start = (part.boundary_face_start as usize).min(faces.len());
            let count = part.boundary_face_count as usize;
            for face in faces[start..].iter_mut().take(count) {
                face.assign(tag);
            }
        } else {
            for &id in &part.boundary_face_indices {
                if let Some(face) = faces.get_mut(id as usize) {
                    face.assign(tag);
                }
            }
        }
    }
    faces
}

fn visit(mesh: &FemMeshPayload, faces: &[Face], mut emit: impl FnMut([Vec3; 3], Color)) {
    let node = |i: u32| mesh.nodes.get(i as usize).copied().filter(|p| vec3_finite(*p));
    let midpoint = |i: u32, j: u32| {
        let q = mesh.quadratic_geometry.as_ref()?;
        let k = q.edges.binary_search(&[i.min(j), i.max(j)]).ok()?;
        q.points_m.get(k).copied().filter(|p| vec3_finite(*p))
    };
    for (index, tag) in faces.iter().enumerate() {
        let Some(color) = tag.color() else { continue };
        let Some(&[i, j, k, ref rest @ ..]) = mesh.facets.item_nodes(index) else { continue };
        let (Some(a), Some(b), Some(c)) = (node(i), node(j), node(k)) else { continue };
        match rest {
            [] if mesh.quadratic_geometry.is_some() => {
                // Use the physical edge nodes of the Tet10 surface, as in the viewport.
                if let (Some(ab), Some(bc), Some(ca)) =
                    (midpoint(i, j), midpoint(j, k), midpoint(k, i))
                {
                    emit([a, ab, ca], color);
                    emit([ab, b, bc], color);
                    emit([ca, bc, c], color);
                    emit([ab, bc, ca], color);
                }
            }
            [] => emit([a, b, c], color),
            &[l] => {
                if let Some(d) = node(l) {
                    emit([a, b, c], color);
                    emit([a, c, d], color);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn render(mesh: &FemMeshPayload, fallback: &mut PreviewScene) -> Option<Vec<u8>> {
    let faces = classify(mesh);
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    visit(mesh, &faces, |triangle, _| {
        for p in triangle {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    });
    if !vec3_finite(lo) {
        // Never paint a solid wall for an air-only mesh.
        for part in &mesh.mesh_parts {
            if part.role.eq_ignore_ascii_case("air") || part.role.eq_ignore_ascii_case("airbox") {
                if let (Some(min), Some(max)) = (part.bounds_min, part.bounds_max) {
                    append_box_wireframe(fallback, min, max, AIRBOX_LINE_COLOR, 0.72, 0.85, true);
                }
            }
        }
        return None;
    }

    let camera = Camera::frame(lo, hi, WIDTH as f64, HEIGHT as f64);
    let key = normalize([0.48, -0.62, 0.78]);
    let rim = normalize([-0.68, 0.42, 0.35]);
    let mut samples = vec![Sample::default(); WIDTH * HEIGHT];
    visit(mesh, &faces, |[a, b, c], color| {
        let (Some(pa), Some(pb), Some(pc)) =
            (camera.project(a), camera.project(b), camera.project(c))
        else {
            return;
        };
        // Normalize the edges before crossing: areas in m² can be below 1e-18.
        let n = normalize(cross(normalize(sub(b, a)), normalize(sub(c, a))));
        let shade = 0.34 + 0.54 * dot(n, key).abs() + 0.22 * dot(n, rim).abs();
        let rgb = color.map(|v| (v as f64 * shade).round() as u8);
        rasterize(&mut samples, pa, pb, pc, rgb);
    });
    let mut pixmap = Pixmap::new(THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT)?;
    paint_background(&mut pixmap);
    for (i, px) in pixmap.data_mut().chunks_exact_mut(4).enumerate() {
        let start = (i / THUMBNAIL_WIDTH as usize) * 2 * WIDTH + (i % THUMBNAIL_WIDTH as usize) * 2;
        for (channel, v) in px[..3].iter_mut().enumerate() {
            let mut sum = 0u16;
            for offset in [0, 1, WIDTH, WIDTH + 1] {
                let sample = &samples[start + offset];
                let value = if sample.inverse_z > 0.0 { sample.rgb[channel] } else { *v };
                sum += u16::from(value);
            }
            *v = ((sum + 2) / 4) as u8;
        }
    }
    encode_rgb_png(&pixmap)
}

const WIDTH: usize = THUMBNAIL_WIDTH as usize * 2;
const HEIGHT: usize = THUMBNAIL_HEIGHT as usize * 2;

#[derive(Clone, Copy, Default)]
struct Sample {
    inverse_z: f32,
    rgb: Color,
}

fn rasterize(samples: &mut [Sample], a: Projected, b: Projected, c: Projected, rgb: Color) {
    let edge = |p: &Projected, q: &Projected, x: f32, y: f32| {
        (q.x - p.x) * (y - p.y) - (q.y - p.y) * (x - p.x)
    };
    let area = edge(&a, &b, c.x, c.y);
    if !area.is_finite() || area.abs() < f32::EPSILON {
        return;
    }
    let span = |u: f32, v: f32, w: f32, limit: usize| {
        u.min(v).min(w).floor() as usize..(u.max(v).max(w).ceil() as usize).min(limit)
    };
    let xs = span(a.x, b.x, c.x, WIDTH);
    let ys = span(a.y, b.y, c.y, HEIGHT);
    for y in ys {
        for x in xs.clone() {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let u = edge(&b, &c, px, py) / area;
            let v = edge(&c, &a, px, py) / area;
            let w = edge(&a, &b, px, py) / area;
            if u.min(v).min(w) < -1e-6 {
                continue;
            }
            // Reciprocal depth is affine in screen space under perspective projection.
            let inverse_z = u / a.depth as f32 + v / b.depth as f32 + w / c.depth as f32;
            let sample = &mut samples[y * WIDTH + x];
            if inverse_z > sample.inverse_z {
                *sample = Sample { inverse_z, rgb };
            }
        }
    }
}
