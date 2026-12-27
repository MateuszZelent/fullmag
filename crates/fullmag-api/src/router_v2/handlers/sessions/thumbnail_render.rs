//! Software 3D thumbnail renderer for live session structures (320×200 RGB PNG).
//!
//! Used as an immediate, zero-WebGL preview when a session has geometry (FEM mesh,
//! authored `SceneDocument` objects, or an FDM grid) before a browser viewport has
//! uploaded a live WebGL capture.

use std::f64::consts::{PI, TAU};

use fullmag_authoring::{SceneGeometry, SceneObject, Transform3D};
use fullmag_runner::FemMeshPayload;
use serde_json::Value;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};

use crate::router_v2::handlers::sessions::status::{fdm_grid_geometry, fdm_grid_shape};
use crate::types::SessionStateResponse;

pub(crate) const THUMBNAIL_WIDTH: u32 = 320;
pub(crate) const THUMBNAIL_HEIGHT: u32 = 200;
const MAX_RENDER_TRIANGLES: usize = 6_000;
const MAX_RENDER_LINES: usize = 2_400;
const MAX_CSG_DEPTH: usize = 4;

/// Catppuccin Mocha domain palette for multi-object structural previews.
const OBJECT_PALETTE: [[u8; 3]; 5] = [
    [0x89, 0xb4, 0xfa], // blue
    [0x94, 0xe2, 0xd5], // teal
    [0xcb, 0xa6, 0xf7], // mauve
    [0xa6, 0xe3, 0xa1], // green
    [0xf9, 0xe2, 0xaf], // yellow
];
const ANTENNA_COLOR: [u8; 3] = [0xfa, 0xb3, 0x87]; // peach / copper
const AIRBOX_LINE_COLOR: [u8; 3] = [0x89, 0xdc, 0xeb]; // sky wireframe
const FDM_DOMAIN_COLOR: [u8; 3] = [0x74, 0xc7, 0xec]; // sapphire
const FDM_GRID_LINE_COLOR: [u8; 3] = [0xcd, 0xd6, 0xf4]; // subtle grid lines

type Vec3 = [f64; 3];

#[derive(Clone, Copy)]
struct Triangle {
    v: [Vec3; 3],
    color: [u8; 3],
    alpha: f32,
    edge_highlight: bool,
}

#[derive(Clone, Copy)]
struct LineSegment {
    a: Vec3,
    b: Vec3,
    color: [u8; 3],
    alpha: f32,
    width: f32,
}

#[derive(Default)]
struct PreviewScene {
    triangles: Vec<Triangle>,
    lines: Vec<LineSegment>,
    focus_points: Vec<Vec3>,
    all_points: Vec<Vec3>,
}

impl PreviewScene {
    fn push_tri(&mut self, a: Vec3, b: Vec3, c: Vec3, color: [u8; 3], alpha: f32, edge: bool) {
        if self.triangles.len() >= MAX_RENDER_TRIANGLES {
            return;
        }
        if !vec3_finite(a) || !vec3_finite(b) || !vec3_finite(c) {
            return;
        }
        self.triangles.push(Triangle {
            v: [a, b, c],
            color,
            alpha,
            edge_highlight: edge,
        });
    }

    fn push_quad(
        &mut self,
        a: Vec3,
        b: Vec3,
        c: Vec3,
        d: Vec3,
        color: [u8; 3],
        alpha: f32,
        edge: bool,
    ) {
        self.push_tri(a, b, c, color, alpha, edge);
        self.push_tri(a, c, d, color, alpha, edge);
    }

    fn push_line(&mut self, a: Vec3, b: Vec3, color: [u8; 3], alpha: f32, width: f32) {
        if self.lines.len() >= MAX_RENDER_LINES {
            return;
        }
        if !vec3_finite(a) || !vec3_finite(b) {
            return;
        }
        self.lines.push(LineSegment {
            a,
            b,
            color,
            alpha,
            width,
        });
    }

    fn record_point(&mut self, p: Vec3, focus: bool) {
        if !vec3_finite(p) {
            return;
        }
        self.all_points.push(p);
        if focus {
            self.focus_points.push(p);
        }
    }

    fn is_empty(&self) -> bool {
        self.triangles.is_empty() && self.lines.is_empty()
    }
}

/// Fast O(1) structural revision key used by `GET /v2/sessions` and thumbnail caching.
/// Returns `None` when the session has no renderable 3D structure at all.
pub(crate) fn session_geometry_revision(snapshot: &SessionStateResponse) -> Option<String> {
    let scene_rev = snapshot
        .scene_document
        .as_ref()
        .map(|scene| scene.revision)
        .unwrap_or(0);
    let object_count = snapshot
        .scene_document
        .as_ref()
        .map(|scene| scene.objects.len())
        .unwrap_or(0);
    let has_fem = snapshot
        .fem_mesh
        .as_ref()
        .is_some_and(|mesh| !mesh.nodes.is_empty() && !mesh.facets.is_empty());
    let latest_grid = snapshot.live_state.as_ref().map(|ls| ls.latest_step.grid);
    let fdm_shape = fdm_grid_shape(snapshot, latest_grid);
    let has_fdm = fdm_shape.iter().all(|v| *v > 0);

    if object_count == 0 && !has_fem && !has_fdm {
        return None;
    }

    let fem_tag = if has_fem {
        let mesh = snapshot.fem_mesh.as_ref().unwrap();
        format!("f{}x{}", mesh.nodes.len(), mesh.facets.len())
    } else {
        "f0".to_string()
    };
    let fdm_tag = if has_fdm {
        format!("g{}x{}x{}", fdm_shape[0], fdm_shape[1], fdm_shape[2])
    } else {
        "g0".to_string()
    };
    Some(format!(
        "s{scene_rev}:o{object_count}:m{}:{fem_tag}:{fdm_tag}",
        snapshot.mesh_revision
    ))
}

/// Renders a 320×200 RGB PNG thumbnail of the session's 3D structure.
/// Returns `None` when there is no renderable geometry.
pub(crate) fn render_session_3d_thumbnail(snapshot: &SessionStateResponse) -> Option<Vec<u8>> {
    let mut scene = PreviewScene::default();

    if let Some(mesh) = snapshot.fem_mesh.as_ref() {
        if !mesh.nodes.is_empty() && !mesh.facets.is_empty() {
            append_fem_mesh(&mut scene, mesh);
        }
    }

    if scene.is_empty() {
        if let Some(doc) = snapshot.scene_document.as_ref() {
            append_scene_objects(&mut scene, &doc.objects);
        }
    }

    if scene.is_empty() {
        let latest_grid = snapshot.live_state.as_ref().map(|ls| ls.latest_step.grid);
        let shape = fdm_grid_shape(snapshot, latest_grid);
        if shape.iter().all(|v| *v > 0) {
            append_fdm_domain(&mut scene, snapshot, shape);
        }
    }

    if scene.is_empty() {
        return None;
    }

    let (bmin, bmax) = compute_bounds(if !scene.focus_points.is_empty() {
        &scene.focus_points
    } else {
        &scene.all_points
    })?;

    let mut pixmap = Pixmap::new(THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT)?;
    paint_background(&mut pixmap);

    let camera = Camera::frame(bmin, bmax, THUMBNAIL_WIDTH as f64, THUMBNAIL_HEIGHT as f64);

    // Painter's algorithm: sort triangles back-to-front by camera-space depth.
    let mut projected_tris: Vec<(f64, [(f32, f32); 3], [u8; 3], f32, bool)> =
        Vec::with_capacity(scene.triangles.len());
    let key_light = normalize([0.48, -0.62, 0.78]);
    let rim_light = normalize([-0.68, 0.42, 0.35]);

    for tri in &scene.triangles {
        let p0 = camera.project(tri.v[0]);
        let p1 = camera.project(tri.v[1]);
        let p2 = camera.project(tri.v[2]);
        let (Some(p0), Some(p1), Some(p2)) = (p0, p1, p2) else {
            continue;
        };
        let depth = (p0.depth + p1.depth + p2.depth) / 3.0;
        let normal = normalize(cross(sub(tri.v[1], tri.v[0]), sub(tri.v[2], tri.v[0])));
        // Two-sided Lambert shading so winding differences in authored meshes never turn black.
        let n_dot_k = dot(normal, key_light).abs();
        let n_dot_r = dot(normal, rim_light).abs();
        let shade = (0.34 + 0.54 * n_dot_k + 0.22 * n_dot_r).clamp(0.24, 1.08);
        let shaded = [
            ((tri.color[0] as f64 * shade).round()).clamp(0.0, 255.0) as u8,
            ((tri.color[1] as f64 * shade).round()).clamp(0.0, 255.0) as u8,
            ((tri.color[2] as f64 * shade).round()).clamp(0.0, 255.0) as u8,
        ];
        projected_tris.push((
            depth,
            [(p0.x, p0.y), (p1.x, p1.y), (p2.x, p2.y)],
            shaded,
            tri.alpha,
            tri.edge_highlight,
        ));
    }

    // Larger depth is further from the camera -> draw first.
    projected_tris.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));

    let edge_stroke = Stroke {
        width: 0.45,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };

    for (_, pts, color, alpha, edge_highlight) in projected_tris {
        let mut pb = PathBuilder::new();
        pb.move_to(pts[0].0, pts[0].1);
        pb.line_to(pts[1].0, pts[1].1);
        pb.line_to(pts[2].0, pts[2].1);
        pb.close();
        let Some(path) = pb.finish() else {
            continue;
        };
        let a_u8 = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba8(color[0], color[1], color[2], a_u8));
        pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);

        if edge_highlight {
            let mut ep = Paint::default();
            ep.anti_alias = true;
            ep.set_color(Color::from_rgba8(
                color[0].saturating_add(24),
                color[1].saturating_add(24),
                color[2].saturating_add(24),
                ((alpha * 0.28).clamp(0.0, 1.0) * 255.0).round() as u8,
            ));
            pixmap.stroke_path(&path, &ep, &edge_stroke, Transform::identity(), None);
        }
    }

    for seg in &scene.lines {
        let (Some(a), Some(b)) = (camera.project(seg.a), camera.project(seg.b)) else {
            continue;
        };
        let mut pb = PathBuilder::new();
        pb.move_to(a.x, a.y);
        pb.line_to(b.x, b.y);
        let Some(path) = pb.finish() else {
            continue;
        };
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba8(
            seg.color[0],
            seg.color[1],
            seg.color[2],
            (seg.alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
        ));
        let stroke = Stroke {
            width: seg.width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    encode_rgb_png(&pixmap)
}

fn append_fem_mesh(scene: &mut PreviewScene, mesh: &FemMeshPayload) {
    let facet_count = mesh.facets.len();
    if facet_count == 0 {
        return;
    }

    // Classify facets belonging to airbox parts vs solid magnetic/device parts.
    let mut part_for_facet: Vec<Option<usize>> = vec![None; facet_count];
    for (part_idx, part) in mesh.mesh_parts.iter().enumerate() {
        if !part.boundary_face_indices.is_empty() {
            for &face_idx in &part.boundary_face_indices {
                if let Some(slot) = part_for_facet.get_mut(face_idx as usize) {
                    *slot = Some(part_idx);
                }
            }
        } else {
            let start = part.boundary_face_start as usize;
            let end = start.saturating_add(part.boundary_face_count as usize).min(facet_count);
            for slot in &mut part_for_facet[start..end] {
                if slot.is_none() {
                    *slot = Some(part_idx);
                }
            }
        }
    }

    let is_air_part = |part_idx: Option<usize>| -> bool {
        part_idx
            .and_then(|idx| mesh.mesh_parts.get(idx))
            .is_some_and(|part| {
                let role = part.role.to_ascii_lowercase();
                let label = part.label.to_ascii_lowercase();
                role.contains("air")
                    || role.contains("void")
                    || role.contains("background")
                    || label.contains("airbox")
            })
    };

    let solid_facets: Vec<usize> = (0..facet_count)
        .filter(|&idx| !is_air_part(part_for_facet[idx]))
        .collect();
    let has_solid = !solid_facets.is_empty();

    let stride = (solid_facets.len() / (MAX_RENDER_TRIANGLES / 2)).max(1);
    for (i, &facet_idx) in solid_facets.iter().enumerate() {
        if i % stride != 0 {
            continue;
        }
        let Some(node_ids) = mesh.facets.item_nodes(facet_idx) else {
            continue;
        };
        let color = match part_for_facet[facet_idx] {
            Some(part_idx) => {
                let part = &mesh.mesh_parts[part_idx];
                if part.role.eq_ignore_ascii_case("antenna") {
                    ANTENNA_COLOR
                } else {
                    OBJECT_PALETTE[part_idx % OBJECT_PALETTE.len()]
                }
            }
            None => OBJECT_PALETTE[0],
        };
        if node_ids.len() == 3 {
            let (Some(&a), Some(&b), Some(&c)) = (
                mesh.nodes.get(node_ids[0] as usize),
                mesh.nodes.get(node_ids[1] as usize),
                mesh.nodes.get(node_ids[2] as usize),
            ) else {
                continue;
            };
            scene.record_point(a, true);
            scene.record_point(b, true);
            scene.record_point(c, true);
            scene.push_tri(a, b, c, color, 0.96, true);
        } else if node_ids.len() >= 4 {
            let (Some(&a), Some(&b), Some(&c), Some(&d)) = (
                mesh.nodes.get(node_ids[0] as usize),
                mesh.nodes.get(node_ids[1] as usize),
                mesh.nodes.get(node_ids[2] as usize),
                mesh.nodes.get(node_ids[3] as usize),
            ) else {
                continue;
            };
            scene.record_point(a, true);
            scene.record_point(b, true);
            scene.record_point(c, true);
            scene.record_point(d, true);
            scene.push_quad(a, b, c, d, color, 0.96, true);
        }
    }

    // Draw airbox parts as a subtle wireframe box instead of occluding solids.
    for (part_idx, part) in mesh.mesh_parts.iter().enumerate() {
        if !is_air_part(Some(part_idx)) {
            continue;
        }
        if let (Some(bmin), Some(bmax)) = (part.bounds_min, part.bounds_max) {
            append_box_wireframe(
                scene,
                bmin,
                bmax,
                AIRBOX_LINE_COLOR,
                if has_solid { 0.35 } else { 0.72 },
                0.85,
                !has_solid,
            );
        }
    }

    // Fallback when every facet belonged to an air part without bounds metadata.
    if scene.is_empty() {
        let fallback_stride = (facet_count / (MAX_RENDER_TRIANGLES / 2)).max(1);
        for facet_idx in (0..facet_count).step_by(fallback_stride) {
            let Some(node_ids) = mesh.facets.item_nodes(facet_idx) else {
                continue;
            };
            if node_ids.len() >= 3 {
                let (Some(&a), Some(&b), Some(&c)) = (
                    mesh.nodes.get(node_ids[0] as usize),
                    mesh.nodes.get(node_ids[1] as usize),
                    mesh.nodes.get(node_ids[2] as usize),
                ) else {
                    continue;
                };
                scene.record_point(a, true);
                scene.record_point(b, true);
                scene.record_point(c, true);
                scene.push_tri(a, b, c, OBJECT_PALETTE[0], 0.5, true);
            }
        }
    }
}

fn append_scene_objects(scene: &mut PreviewScene, objects: &[SceneObject]) {
    let mut palette_idx = 0usize;
    for obj in objects {
        if !obj.visible {
            continue;
        }
        let role = obj.role.to_ascii_lowercase();
        let is_airbox = role == "airbox" || role == "void" || role == "background";
        let color = if role == "antenna" {
            ANTENNA_COLOR
        } else {
            let c = OBJECT_PALETTE[palette_idx % OBJECT_PALETTE.len()];
            if !is_airbox {
                palette_idx += 1;
            }
            c
        };
        if is_airbox {
            if let Some((bmin, bmax)) = object_local_bounds(&obj.geometry) {
                let corners = box_corners(bmin, bmax);
                let transformed = corners.map(|p| apply_transform(p, &obj.transform));
                append_hex_wireframe(scene, &transformed, AIRBOX_LINE_COLOR, 0.42, 0.9, false);
            }
            continue;
        }
        append_geometry(scene, &obj.geometry, &obj.transform, color, 0);
    }
}

fn append_geometry(
    scene: &mut PreviewScene,
    geometry: &SceneGeometry,
    transform: &Transform3D,
    color: [u8; 3],
    depth: usize,
) {
    let kind = geometry.geometry_kind.as_str();
    let params = &geometry.geometry_params;

    match kind {
        "Box" => {
            if let Some(size) = read_vec3(params, "size") {
                let half = [size[0] * 0.5, size[1] * 0.5, size[2] * 0.5];
                let center = read_vec3(params, "center").unwrap_or([0.0, 0.0, 0.0]);
                append_box_solid(
                    scene,
                    sub(center, half),
                    add(center, half),
                    transform,
                    color,
                    0.96,
                );
                return;
            }
        }
        "Cylinder" => {
            if let (Some(radius), Some(height)) =
                (read_positive_f64(params, "radius"), read_positive_f64(params, "height"))
            {
                let axis = normalize_or(
                    read_vec3(params, "axis").unwrap_or([0.0, 0.0, 1.0]),
                    [0.0, 0.0, 1.0],
                );
                let center = read_vec3(params, "center").unwrap_or([0.0, 0.0, 0.0]);
                append_cylinder(scene, center, radius, radius, height, axis, 24, transform, color);
                return;
            }
        }
        "Ring" | "Annulus" | "HollowCylinder" => {
            let outer = read_positive_f64(params, "outer_radius")
                .or_else(|| read_positive_f64(params, "outerRadius"))
                .or_else(|| read_positive_f64(params, "radius"));
            let inner = read_f64(params, "inner_radius")
                .or_else(|| read_f64(params, "innerRadius"))
                .unwrap_or(0.0);
            let height = read_positive_f64(params, "height")
                .or_else(|| read_positive_f64(params, "thickness"));
            if let (Some(outer), Some(height)) = (outer, height) {
                let axis = normalize_or(
                    read_vec3(params, "axis").unwrap_or([0.0, 0.0, 1.0]),
                    [0.0, 0.0, 1.0],
                );
                let center = read_vec3(params, "center").unwrap_or([0.0, 0.0, 0.0]);
                append_ring(
                    scene,
                    center,
                    inner.max(0.0).min(outer * 0.96),
                    outer,
                    height,
                    axis,
                    24,
                    transform,
                    color,
                );
                return;
            }
        }
        "Sphere" | "Ellipsoid" => {
            let radii = read_vec3(params, "radii").or_else(|| {
                read_positive_f64(params, "radius").map(|r| [r, r, r])
            });
            if let Some(radii) = radii {
                let center = read_vec3(params, "center").unwrap_or([0.0, 0.0, 0.0]);
                append_ellipsoid(scene, center, radii, 14, 8, transform, color);
                return;
            }
        }
        "Cone" | "TruncatedCone" => {
            let r_bot = read_f64(params, "bottom_radius")
                .or_else(|| read_f64(params, "radius_bottom"))
                .or_else(|| read_f64(params, "radius"))
                .unwrap_or(0.0);
            let r_top = read_f64(params, "top_radius")
                .or_else(|| read_f64(params, "radius_top"))
                .unwrap_or(0.0);
            if let Some(height) = read_positive_f64(params, "height") {
                if r_bot > 0.0 || r_top > 0.0 {
                    let axis = normalize_or(
                        read_vec3(params, "axis").unwrap_or([0.0, 0.0, 1.0]),
                        [0.0, 0.0, 1.0],
                    );
                    let center = read_vec3(params, "center").unwrap_or([0.0, 0.0, 0.0]);
                    append_cylinder(
                        scene,
                        center,
                        r_bot.max(0.0),
                        r_top.max(0.0),
                        height,
                        axis,
                        24,
                        transform,
                        color,
                    );
                    return;
                }
            }
        }
        "Pyramid" => {
            let base = read_positive_f64(params, "base_size")
                .or_else(|| read_positive_f64(params, "width"))
                .or_else(|| read_positive_f64(params, "size"));
            if let (Some(base), Some(height)) = (base, read_positive_f64(params, "height")) {
                let center = read_vec3(params, "center").unwrap_or([0.0, 0.0, 0.0]);
                let h = base * 0.5;
                let z0 = center[2] - height * 0.5;
                let z1 = center[2] + height * 0.5;
                let b0 = apply_transform([center[0] - h, center[1] - h, z0], transform);
                let b1 = apply_transform([center[0] + h, center[1] - h, z0], transform);
                let b2 = apply_transform([center[0] + h, center[1] + h, z0], transform);
                let b3 = apply_transform([center[0] - h, center[1] + h, z0], transform);
                let apex = apply_transform([center[0], center[1], z1], transform);
                for p in [b0, b1, b2, b3, apex] {
                    scene.record_point(p, true);
                }
                scene.push_quad(b0, b3, b2, b1, color, 0.96, true);
                scene.push_tri(b0, b1, apex, color, 0.96, true);
                scene.push_tri(b1, b2, apex, color, 0.96, true);
                scene.push_tri(b2, b3, apex, color, 0.96, true);
                scene.push_tri(b3, b0, apex, color, 0.96, true);
                return;
            }
        }
        "SinWaveguide" => {
            if let (Some(length), Some(width), Some(height), Some(period)) = (
                read_positive_f64(params, "length"),
                read_positive_f64(params, "width"),
                read_positive_f64(params, "height"),
                read_positive_f64(params, "period"),
            ) {
                let amplitude = read_f64(params, "amplitude").unwrap_or(0.0);
                let phase = read_f64(params, "phase").unwrap_or(0.0);
                let z0 = read_f64(params, "z0").unwrap_or(0.0);
                append_waveguide(scene, length, width, height, 28, transform, color, |x| {
                    amplitude * (TAU * x / period + phase).sin() + z0
                });
                return;
            }
        }
        "ArchWaveguide" => {
            if let (Some(length), Some(width), Some(height)) = (
                read_positive_f64(params, "length"),
                read_positive_f64(params, "width"),
                read_positive_f64(params, "height"),
            ) {
                let arch_height = read_f64(params, "arch_height")
                    .or_else(|| read_f64(params, "amplitude"))
                    .unwrap_or(height);
                append_waveguide(scene, length, width, height, 28, transform, color, |x| {
                    let t = (x / (length * 0.5)).clamp(-1.0, 1.0);
                    arch_height * (1.0 - t * t)
                });
                return;
            }
        }
        "MicrostripAntennaLayout" | "CPWAntennaLayout" => {
            if append_antenna_layout(scene, kind, params, transform) {
                return;
            }
        }
        "Union" | "Difference" | "Intersection" | "Csg" => {
            if depth < MAX_CSG_DEPTH {
                if let Some(operands) = params.get("operands").and_then(Value::as_array) {
                    let mut rendered_any = false;
                    for (idx, op) in operands.iter().enumerate() {
                        // In a Difference CSG, show the base operand solid and skip cutouts
                        // unless it is a ring-like concentric hollow shape.
                        if kind == "Difference" && idx > 0 {
                            continue;
                        }
                        if let Some(child_geom) = extract_operand_geometry(op) {
                            let child_transform = op
                                .get("transform")
                                .and_then(|v| serde_json::from_value::<Transform3D>(v.clone()).ok())
                                .unwrap_or_default();
                            let composed = compose_transform(transform, &child_transform);
                            append_geometry(scene, &child_geom, &composed, color, depth + 1);
                            rendered_any = true;
                        }
                    }
                    if rendered_any {
                        return;
                    }
                }
            }
        }
        _ => {}
    }

    // Fallback: bounds box (handles ImportedGeometry and specialized primitives).
    if let Some((bmin, bmax)) = object_local_bounds(geometry) {
        append_box_solid(scene, bmin, bmax, transform, color, 0.9);
    }
}

fn append_antenna_layout(
    scene: &mut PreviewScene,
    kind: &str,
    params: &Value,
    transform: &Transform3D,
) -> bool {
    let width = read_positive_f64(params, "width")
        .or_else(|| read_positive_f64(params, "signal_width"))
        .or_else(|| read_positive_f64(params, "strip_width"));
    let length = read_positive_f64(params, "length")
        .or_else(|| read_positive_f64(params, "antenna_length"));
    let thickness = read_positive_f64(params, "thickness")
        .or_else(|| read_positive_f64(params, "metal_thickness"))
        .or_else(|| read_positive_f64(params, "height"));
    let (Some(w), Some(l), Some(t)) = (width, length, thickness) else {
        return false;
    };
    let z_offset = read_f64(params, "z_offset").unwrap_or(0.0);
    // Signal conductor bar
    append_box_solid(
        scene,
        [-w * 0.5, -l * 0.5, z_offset],
        [w * 0.5, l * 0.5, z_offset + t],
        transform,
        ANTENNA_COLOR,
        0.96,
    );
    if kind == "CPWAntennaLayout" {
        let gap = read_positive_f64(params, "gap")
            .or_else(|| read_positive_f64(params, "slot_width"))
            .unwrap_or(w * 0.5);
        let gnd_w = read_positive_f64(params, "ground_width").unwrap_or(w * 0.8);
        let x0 = w * 0.5 + gap;
        append_box_solid(
            scene,
            [x0, -l * 0.5, z_offset],
            [x0 + gnd_w, l * 0.5, z_offset + t],
            transform,
            ANTENNA_COLOR,
            0.88,
        );
        append_box_solid(
            scene,
            [-(x0 + gnd_w), -l * 0.5, z_offset],
            [-x0, l * 0.5, z_offset + t],
            transform,
            ANTENNA_COLOR,
            0.88,
        );
    }
    true
}

fn append_fdm_domain(scene: &mut PreviewScene, snapshot: &SessionStateResponse, shape: [u32; 3]) {
    let spacing = fdm_grid_geometry(snapshot)
        .map(|(_, s)| s)
        .unwrap_or([1.0, 1.0, 1.0]);
    let origin = fdm_grid_geometry(snapshot)
        .map(|(o, _)| o)
        .unwrap_or([0.0, 0.0, 0.0]);
    let sx = (shape[0] as f64) * if spacing[0] > 0.0 { spacing[0] } else { 1.0 };
    let sy = (shape[1] as f64) * if spacing[1] > 0.0 { spacing[1] } else { 1.0 };
    let sz = (shape[2] as f64) * if spacing[2] > 0.0 { spacing[2] } else { 1.0 };
    let bmin = origin;
    let bmax = [origin[0] + sx, origin[1] + sy, origin[2] + sz];

    append_box_solid(scene, bmin, bmax, &Transform3D::default(), FDM_DOMAIN_COLOR, 0.85);

    // Subtle grid lines across the top plane so users immediately recognize an FDM grid.
    let nx = shape[0].clamp(2, 10) as usize;
    let ny = shape[1].clamp(2, 10) as usize;
    let z = bmax[2];
    for i in 1..nx {
        let x = bmin[0] + (i as f64 / nx as f64) * sx;
        scene.push_line([x, bmin[1], z], [x, bmax[1], z], FDM_GRID_LINE_COLOR, 0.25, 0.6);
    }
    for j in 1..ny {
        let y = bmin[1] + (j as f64 / ny as f64) * sy;
        scene.push_line([bmin[0], y, z], [bmax[0], y, z], FDM_GRID_LINE_COLOR, 0.25, 0.6);
    }
}

fn append_box_solid(
    scene: &mut PreviewScene,
    bmin: Vec3,
    bmax: Vec3,
    transform: &Transform3D,
    color: [u8; 3],
    alpha: f32,
) {
    let c = box_corners(bmin, bmax).map(|p| apply_transform(p, transform));
    for p in c {
        scene.record_point(p, true);
    }
    // Six faces of the box (CCW outward winding)
    scene.push_quad(c[0], c[3], c[2], c[1], color, alpha, true); // -z
    scene.push_quad(c[4], c[5], c[6], c[7], color, alpha, true); // +z
    scene.push_quad(c[0], c[1], c[5], c[4], color, alpha, true); // -y
    scene.push_quad(c[3], c[7], c[6], c[2], color, alpha, true); // +y
    scene.push_quad(c[0], c[4], c[7], c[3], color, alpha, true); // -x
    scene.push_quad(c[1], c[2], c[6], c[5], color, alpha, true); // +x
}

fn append_box_wireframe(
    scene: &mut PreviewScene,
    bmin: Vec3,
    bmax: Vec3,
    color: [u8; 3],
    alpha: f32,
    width: f32,
    focus: bool,
) {
    let corners = box_corners(bmin, bmax);
    append_hex_wireframe(scene, &corners, color, alpha, width, focus);
}

fn append_hex_wireframe(
    scene: &mut PreviewScene,
    c: &[Vec3; 8],
    color: [u8; 3],
    alpha: f32,
    width: f32,
    focus: bool,
) {
    for &p in c {
        scene.record_point(p, focus);
    }
    const EDGES: [(usize, usize); 12] = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    for (i, j) in EDGES {
        scene.push_line(c[i], c[j], color, alpha, width);
    }
}

#[allow(clippy::too_many_arguments)]
fn append_cylinder(
    scene: &mut PreviewScene,
    center: Vec3,
    r_bot: f64,
    r_top: f64,
    height: f64,
    axis: Vec3,
    segments: usize,
    transform: &Transform3D,
    color: [u8; 3],
) {
    let (u, v, w) = ortho_basis(axis);
    let half_h = height * 0.5;
    let bot_c = sub(center, scale(w, half_h));
    let top_c = add(center, scale(w, half_h));

    let bot_pts: Vec<Vec3> = (0..segments)
        .map(|i| {
            let theta = TAU * (i as f64) / (segments as f64);
            let radial = add(scale(u, r_bot * theta.cos()), scale(v, r_bot * theta.sin()));
            apply_transform(add(bot_c, radial), transform)
        })
        .collect();
    let top_pts: Vec<Vec3> = (0..segments)
        .map(|i| {
            let theta = TAU * (i as f64) / (segments as f64);
            let radial = add(scale(u, r_top * theta.cos()), scale(v, r_top * theta.sin()));
            apply_transform(add(top_c, radial), transform)
        })
        .collect();

    let bot_center_t = apply_transform(bot_c, transform);
    let top_center_t = apply_transform(top_c, transform);
    for &p in &bot_pts {
        scene.record_point(p, true);
    }
    for &p in &top_pts {
        scene.record_point(p, true);
    }

    for i in 0..segments {
        let j = (i + 1) % segments;
        scene.push_quad(bot_pts[i], bot_pts[j], top_pts[j], top_pts[i], color, 0.96, false);
        if r_bot > 0.0 {
            scene.push_tri(bot_center_t, bot_pts[j], bot_pts[i], color, 0.96, false);
        }
        if r_top > 0.0 {
            scene.push_tri(top_center_t, top_pts[i], top_pts[j], color, 0.96, false);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn append_ring(
    scene: &mut PreviewScene,
    center: Vec3,
    r_in: f64,
    r_out: f64,
    height: f64,
    axis: Vec3,
    segments: usize,
    transform: &Transform3D,
    color: [u8; 3],
) {
    if r_in <= 1e-18 {
        append_cylinder(scene, center, r_out, r_out, height, axis, segments, transform, color);
        return;
    }
    let (u, v, w) = ortho_basis(axis);
    let half_h = height * 0.5;
    let bot_c = sub(center, scale(w, half_h));
    let top_c = add(center, scale(w, half_h));

    let ring_pt = |c: Vec3, r: f64, i: usize| -> Vec3 {
        let theta = TAU * (i as f64) / (segments as f64);
        let radial = add(scale(u, r * theta.cos()), scale(v, r * theta.sin()));
        apply_transform(add(c, radial), transform)
    };

    for i in 0..segments {
        let j = (i + 1) % segments;
        let bo0 = ring_pt(bot_c, r_out, i);
        let bo1 = ring_pt(bot_c, r_out, j);
        let to0 = ring_pt(top_c, r_out, i);
        let to1 = ring_pt(top_c, r_out, j);
        let bi0 = ring_pt(bot_c, r_in, i);
        let bi1 = ring_pt(bot_c, r_in, j);
        let ti0 = ring_pt(top_c, r_in, i);
        let ti1 = ring_pt(top_c, r_in, j);
        for p in [bo0, to0, bi0, ti0] {
            scene.record_point(p, true);
        }
        scene.push_quad(bo0, bo1, to1, to0, color, 0.96, false); // outer
        scene.push_quad(bi1, bi0, ti0, ti1, color, 0.96, false); // inner
        scene.push_quad(to0, to1, ti1, ti0, color, 0.96, false); // top
        scene.push_quad(bi0, bi1, bo1, bo0, color, 0.96, false); // bottom
    }
}

fn append_ellipsoid(
    scene: &mut PreviewScene,
    center: Vec3,
    radii: Vec3,
    lon_segs: usize,
    lat_segs: usize,
    transform: &Transform3D,
    color: [u8; 3],
) {
    let pt = |lat_i: usize, lon_i: usize| -> Vec3 {
        let phi = PI * (lat_i as f64) / (lat_segs as f64);
        let theta = TAU * (lon_i as f64) / (lon_segs as f64);
        let local = [
            center[0] + radii[0] * phi.sin() * theta.cos(),
            center[1] + radii[1] * phi.sin() * theta.sin(),
            center[2] + radii[2] * phi.cos(),
        ];
        apply_transform(local, transform)
    };
    for lat in 0..lat_segs {
        for lon in 0..lon_segs {
            let a = pt(lat, lon);
            let b = pt(lat + 1, lon);
            let c = pt(lat + 1, (lon + 1) % lon_segs);
            let d = pt(lat, (lon + 1) % lon_segs);
            scene.record_point(a, true);
            scene.record_point(b, true);
            scene.push_quad(a, b, c, d, color, 0.96, false);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn append_waveguide<F>(
    scene: &mut PreviewScene,
    length: f64,
    width: f64,
    height: f64,
    segments: usize,
    transform: &Transform3D,
    color: [u8; 3],
    z_fn: F,
) where
    F: Fn(f64) -> f64,
{
    let hy = width * 0.5;
    let hz = height * 0.5;
    let ring = |x: f64| -> [Vec3; 4] {
        let zc = z_fn(x);
        [
            apply_transform([x, -hy, zc - hz], transform),
            apply_transform([x, hy, zc - hz], transform),
            apply_transform([x, hy, zc + hz], transform),
            apply_transform([x, -hy, zc + hz], transform),
        ]
    };
    let mut prev = ring(-length * 0.5);
    for p in prev {
        scene.record_point(p, true);
    }
    scene.push_quad(prev[0], prev[3], prev[2], prev[1], color, 0.96, true);
    for i in 1..=segments {
        let x = -length * 0.5 + length * (i as f64) / (segments as f64);
        let next = ring(x);
        for p in next {
            scene.record_point(p, true);
        }
        scene.push_quad(prev[0], next[0], next[1], prev[1], color, 0.96, false);
        scene.push_quad(prev[1], next[1], next[2], prev[2], color, 0.96, false);
        scene.push_quad(prev[2], next[2], next[3], prev[3], color, 0.96, true);
        scene.push_quad(prev[3], next[3], next[0], prev[0], color, 0.96, false);
        prev = next;
    }
    scene.push_quad(prev[0], prev[1], prev[2], prev[3], color, 0.96, true);
}

fn extract_operand_geometry(op: &Value) -> Option<SceneGeometry> {
    if let Some(geom) = op.get("geometry") {
        if let Ok(parsed) = serde_json::from_value::<SceneGeometry>(geom.clone()) {
            return Some(parsed);
        }
    }
    serde_json::from_value::<SceneGeometry>(op.clone()).ok()
}

fn object_local_bounds(geometry: &SceneGeometry) -> Option<(Vec3, Vec3)> {
    if let (Some(bmin), Some(bmax)) = (geometry.bounds_min, geometry.bounds_max) {
        if vec3_finite(bmin) && vec3_finite(bmax) {
            return Some((bmin, bmax));
        }
    }
    let size = read_vec3(&geometry.geometry_params, "size")?;
    let center = read_vec3(&geometry.geometry_params, "center").unwrap_or([0.0, 0.0, 0.0]);
    let half = [size[0] * 0.5, size[1] * 0.5, size[2] * 0.5];
    Some((sub(center, half), add(center, half)))
}

fn box_corners(bmin: Vec3, bmax: Vec3) -> [Vec3; 8] {
    [
        [bmin[0], bmin[1], bmin[2]],
        [bmax[0], bmin[1], bmin[2]],
        [bmax[0], bmax[1], bmin[2]],
        [bmin[0], bmax[1], bmin[2]],
        [bmin[0], bmin[1], bmax[2]],
        [bmax[0], bmin[1], bmax[2]],
        [bmax[0], bmax[1], bmax[2]],
        [bmin[0], bmax[1], bmax[2]],
    ]
}

fn paint_background(pixmap: &mut Pixmap) {
    let pw = pixmap.width();
    let ph = pixmap.height();
    let w = pw as f32;
    let h = ph as f32;
    let cx = w * 0.5;
    let cy = h * 0.46;
    let max_r = (cx * cx + cy * cy).sqrt().max(1.0);
    let data = pixmap.data_mut();
    for y in 0..ph {
        let dy = y as f32 - cy;
        for x in 0..pw {
            let dx = x as f32 - cx;
            let t = ((dx * dx + dy * dy).sqrt() / max_r).clamp(0.0, 1.0);
            // Catppuccin Mocha mantle (#181825) center fading to crust (#11111b) edges.
            let r = (30.0 * (1.0 - t) + 17.0 * t).round() as u8;
            let g = (30.0 * (1.0 - t) + 17.0 * t).round() as u8;
            let b = (46.0 * (1.0 - t) + 27.0 * t).round() as u8;
            let idx = ((y * pw + x) * 4) as usize;
            data[idx] = r;
            data[idx + 1] = g;
            data[idx + 2] = b;
            data[idx + 3] = 255;
        }
    }
}

fn encode_rgb_png(pixmap: &Pixmap) -> Option<Vec<u8>> {
    let width = pixmap.width();
    let height = pixmap.height();
    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    for px in pixmap.data().chunks_exact(4) {
        rgb.push(px[0]);
        rgb.push(px[1]);
        rgb.push(px[2]);
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&rgb).ok()?;
    }
    Some(bytes)
}

struct Projected {
    x: f32,
    y: f32,
    depth: f64,
}

struct Camera {
    center: Vec3,
    right: Vec3,
    up: Vec3,
    forward: Vec3,
    distance: f64,
    focal_px: f64,
    cx: f64,
    cy: f64,
}

impl Camera {
    fn frame(bmin: Vec3, bmax: Vec3, width: f64, height: f64) -> Self {
        let center = [
            (bmin[0] + bmax[0]) * 0.5,
            (bmin[1] + bmax[1]) * 0.5,
            (bmin[2] + bmax[2]) * 0.5,
        ];
        let ext = [
            (bmax[0] - bmin[0]).max(1e-12),
            (bmax[1] - bmin[1]).max(1e-12),
            (bmax[2] - bmin[2]).max(1e-12),
        ];
        let radius = ((ext[0] * ext[0] + ext[1] * ext[1] + ext[2] * ext[2]).sqrt() * 0.5)
            .max(1e-12);

        // 3/4 view matching SessionPreviewViewport's camera angle.
        let view_dir = normalize([0.45, -0.78, 0.55]);
        let forward = scale(view_dir, -1.0);
        let world_up = [0.0, 0.0, 1.0];
        let right = normalize_or(cross(forward, world_up), [1.0, 0.0, 0.0]);
        let up = normalize_or(cross(right, forward), [0.0, 1.0, 0.0]);

        let fov_y = 36.0_f64.to_radians();
        let half_tan_y = (fov_y * 0.5).tan();
        let aspect = width / height.max(1.0);
        let half_tan_x = half_tan_y * aspect;
        let distance_y = radius / half_tan_y;
        let distance_x = radius / half_tan_x;
        let distance = distance_x.max(distance_y) * 1.24;
        let focal_px = (height * 0.5) / half_tan_y;

        Self {
            center,
            right,
            up,
            forward,
            distance,
            focal_px,
            cx: width * 0.5,
            cy: height * 0.5,
        }
    }

    fn project(&self, point: Vec3) -> Option<Projected> {
        let eye = sub(self.center, scale(self.forward, self.distance));
        let rel = sub(point, eye);
        let depth = dot(rel, self.forward);
        if !depth.is_finite() || depth <= 1e-15 {
            return None;
        }
        let cam_x = dot(rel, self.right);
        let cam_y = dot(rel, self.up);
        let sx = self.cx + (cam_x / depth) * self.focal_px;
        let sy = self.cy - (cam_y / depth) * self.focal_px;
        if !sx.is_finite() || !sy.is_finite() {
            return None;
        }
        Some(Projected {
            x: sx as f32,
            y: sy as f32,
            depth,
        })
    }
}

fn compute_bounds(points: &[Vec3]) -> Option<(Vec3, Vec3)> {
    let mut bmin = [f64::INFINITY; 3];
    let mut bmax = [f64::NEG_INFINITY; 3];
    let mut any = false;
    for &p in points {
        if !vec3_finite(p) {
            continue;
        }
        any = true;
        for i in 0..3 {
            bmin[i] = bmin[i].min(p[i]);
            bmax[i] = bmax[i].max(p[i]);
        }
    }
    any.then_some((bmin, bmax))
}

fn apply_transform(p: Vec3, t: &Transform3D) -> Vec3 {
    let shifted = sub(p, t.pivot);
    let scaled = [
        shifted[0] * t.scale[0],
        shifted[1] * t.scale[1],
        shifted[2] * t.scale[2],
    ];
    let rotated = rotate_quat(scaled, t.rotation_quat);
    add(add(rotated, t.pivot), t.translation)
}

fn compose_transform(parent: &Transform3D, child: &Transform3D) -> Transform3D {
    Transform3D {
        translation: apply_transform(child.translation, parent),
        rotation_quat: quat_mul(parent.rotation_quat, child.rotation_quat),
        scale: [
            parent.scale[0] * child.scale[0],
            parent.scale[1] * child.scale[1],
            parent.scale[2] * child.scale[2],
        ],
        pivot: child.pivot,
    }
}

fn quat_mul(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let (ax, ay, az, aw) = (a[0], a[1], a[2], a[3]);
    let (bx, by, bz, bw) = (b[0], b[1], b[2], b[3]);
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

fn rotate_quat(v: Vec3, q: [f64; 4]) -> Vec3 {
    let [qx, qy, qz, qw] = q;
    let qv = [qx, qy, qz];
    let t = scale(cross(qv, v), 2.0);
    add(add(v, scale(t, qw)), cross(qv, t))
}

fn ortho_basis(axis: Vec3) -> (Vec3, Vec3, Vec3) {
    let w = normalize_or(axis, [0.0, 0.0, 1.0]);
    let ref_v = if w[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let u = normalize_or(cross(ref_v, w), [1.0, 0.0, 0.0]);
    let v = normalize_or(cross(w, u), [0.0, 1.0, 0.0]);
    (u, v, w)
}

fn read_f64(value: &Value, key: &str) -> Option<f64> {
    value.get(key)?.as_f64().filter(|v| v.is_finite())
}

fn read_positive_f64(value: &Value, key: &str) -> Option<f64> {
    read_f64(value, key).filter(|v| *v > 0.0)
}

fn read_vec3(value: &Value, key: &str) -> Option<Vec3> {
    let arr = value.get(key)?.as_array()?;
    let x = arr.first()?.as_f64()?;
    let y = arr.get(1)?.as_f64()?;
    let z = arr.get(2)?.as_f64()?;
    let out = [x, y, z];
    vec3_finite(out).then_some(out)
}

fn vec3_finite(v: Vec3) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(v: Vec3) -> Vec3 {
    normalize_or(v, [0.0, 0.0, 1.0])
}

fn normalize_or(v: Vec3, fallback: Vec3) -> Vec3 {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-18 && len.is_finite() {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_authoring::{SceneDocument, SceneMetadata, SceneObject, SceneStudyState};
    use fullmag_ir::{FemConnectivityIR, FemFacetConnectivityIR};
    use fullmag_runner::FemMeshPartPayload;
    use serde_json::json;

    fn test_snapshot() -> SessionStateResponse {
        let req: crate::types::CurrentLiveSnapshotRequest =
            serde_json::from_value(json!({ "session_id": "s-thumb-test" })).expect("req");
        let mut snap = crate::default_current_live_state(&req);
        snap.scene_document = None;
        snap.fem_mesh = None;
        snap.live_state = None;
        snap.metadata = None;
        snap
    }

    fn sample_object(id: &str, role: &str, geometry_kind: &str, params: Value) -> SceneObject {
        SceneObject {
            id: id.to_string(),
            name: id.to_string(),
            role: role.to_string(),
            geometry: SceneGeometry {
                geometry_name: Some(id.to_string()),
                source_asset: None,
                geometry_kind: geometry_kind.to_string(),
                geometry_params: params,
                bounds_min: None,
                bounds_max: None,
            },
            transform: Transform3D::default(),
            material_ref: "mat-1".to_string(),
            region_name: None,
            magnetization_ref: None,
            region_overrides: Default::default(),
            physics_stack: Vec::new(),
            object_mesh: None,
            mesh_override: None,
            regions: Vec::new(),
            allocated_region_ids: Vec::new(),
            material_parameter_fields: Vec::new(),
            voronoi_fields: Vec::new(),
            absorbing_boundary: None,
            notes: None,
            visible: true,
            locked: false,
            tags: Vec::new(),
            visualization_hint: Default::default(),
        }
    }

    fn scene_snapshot(objects: Vec<SceneObject>) -> SessionStateResponse {
        let mut snap = test_snapshot();
        snap.scene_document = Some(SceneDocument {
            version: "scene.v2".to_string(),
            revision: 3,
            scene: SceneMetadata {
                id: "s-thumb-test".to_string(),
                name: "Thumb test".to_string(),
                ..SceneMetadata::default()
            },
            objects,
            study: SceneStudyState::default(),
            ..SceneDocument::default()
        });
        snap
    }

    fn assert_valid_png(bytes: &[u8]) {
        assert!(bytes.starts_with(&fullmag_workspace::PNG_SIGNATURE));
        assert!(bytes.len() <= fullmag_workspace::MAX_THUMBNAIL_BYTES);
        let decoder = png::Decoder::new(bytes);
        let reader = decoder.read_info().expect("valid PNG header");
        assert_eq!(reader.info().width, THUMBNAIL_WIDTH);
        assert_eq!(reader.info().height, THUMBNAIL_HEIGHT);
    }

    #[test]
    fn empty_session_has_no_geometry_revision_or_thumbnail() {
        let snap = test_snapshot();
        assert!(session_geometry_revision(&snap).is_none());
        assert!(render_session_3d_thumbnail(&snap).is_none());
    }

    #[test]
    fn renders_box_cylinder_sphere_and_airbox_objects() {
        let box_snap = scene_snapshot(vec![
            sample_object("air", "airbox", "Box", json!({ "size": [400e-9, 400e-9, 200e-9] })),
            sample_object("film", "magnetic", "Box", json!({ "size": [100e-9, 50e-9, 10e-9] })),
        ]);
        let cyl_snap = scene_snapshot(vec![sample_object(
            "pillar",
            "magnetic",
            "Cylinder",
            json!({ "radius": 40e-9, "height": 120e-9 }),
        )]);
        let sph_snap = scene_snapshot(vec![sample_object(
            "dot",
            "magnetic",
            "Sphere",
            json!({ "radius": 50e-9 }),
        )]);

        let box_png = render_session_3d_thumbnail(&box_snap).expect("box thumbnail");
        let cyl_png = render_session_3d_thumbnail(&cyl_snap).expect("cylinder thumbnail");
        let sph_png = render_session_3d_thumbnail(&sph_snap).expect("sphere thumbnail");

        assert_valid_png(&box_png);
        assert_valid_png(&cyl_png);
        assert_valid_png(&sph_png);
        assert_ne!(box_png, cyl_png, "distinct 3D geometries must produce distinct thumbnails");
        assert_ne!(cyl_png, sph_png, "distinct 3D geometries must produce distinct thumbnails");
    }

    #[test]
    fn renders_fem_mesh_and_fdm_grid_fallbacks() {
        let mut fem_snap = test_snapshot();
        fem_snap.fem_mesh = Some(
            FemMeshPayload {
                quadratic_geometry: None,
                mesh_name: "tet".to_string(),
                mesh_id: "tet:1".to_string(),
                nodes: vec![
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                cells: FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                element_markers: vec![1],
                facets: FemFacetConnectivityIR::from_tri3(vec![
                    [0, 1, 2],
                    [0, 1, 3],
                    [1, 2, 3],
                    [0, 2, 3],
                ]),
                boundary_markers: vec![1, 1, 1, 1],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                object_segments: Vec::new(),
                mesh_parts: vec![FemMeshPartPayload {
                    id: "part-1".to_string(),
                    label: "Sample".to_string(),
                    role: "magnetic".to_string(),
                    object_id: None,
                    geometry_id: None,
                    material_id: None,
                    element_start: 0,
                    element_count: 1,
                    boundary_face_start: 0,
                    boundary_face_count: 4,
                    boundary_face_indices: Vec::new(),
                    node_start: 0,
                    node_count: 4,
                    node_indices: Vec::new(),
                    facet_global_ordinals: Vec::new(),
                    bounds_min: Some([0.0, 0.0, 0.0]),
                    bounds_max: Some([1.0, 1.0, 1.0]),
                }],
                domain_mesh_mode: None,
                domain_frame: None,
                generation_id: None,
                per_domain_quality: Default::default(),
                build_report: None,
            }
            .into(),
        );
        let fem_png = render_session_3d_thumbnail(&fem_snap).expect("fem thumbnail");
        assert_valid_png(&fem_png);
        assert!(session_geometry_revision(&fem_snap).is_some());

        let mut fdm_snap = test_snapshot();
        fdm_snap.metadata = Some(
            json!({
                "artifact_layout": {
                    "backend": "fdm",
                    "grid_cells": [64, 32, 4],
                    "cell_size": [2e-9, 2e-9, 2e-9]
                }
            })
            .into(),
        );
        let fdm_png = render_session_3d_thumbnail(&fdm_snap).expect("fdm thumbnail");
        assert_valid_png(&fdm_png);
        assert!(session_geometry_revision(&fdm_snap).is_some());
    }
}
