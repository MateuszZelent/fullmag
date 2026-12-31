//! Exercise the actual Home PNG path without a client capture.
use super::{render_session_3d_thumbnail, test_snapshot};
use fullmag_ir::{FemConnectivityIR, FemFacetConnectivityIR, FemFacetTypeIR, QuadraticGeometryIR};
use fullmag_runner::{FemMeshPartPayload, FemMeshPayload};
use tiny_skia::Pixmap;

fn part(role: &str, start: u32, count: u32) -> FemMeshPartPayload {
    FemMeshPartPayload {
        id: role.into(),
        label: role.into(),
        role: role.into(),
        object_id: None,
        geometry_id: None,
        material_id: None,
        element_start: 0,
        element_count: 0,
        boundary_face_start: start,
        boundary_face_count: count,
        boundary_face_indices: vec![],
        node_start: 0,
        node_count: 0,
        node_indices: vec![],
        facet_global_ordinals: vec![],
        bounds_min: None,
        bounds_max: None,
    }
}

fn patch(n: u32) -> FemMeshPayload {
    let mut nodes = Vec::new();
    let mut faces = Vec::new();
    for y in 0..=n {
        for x in 0..=n {
            let at = |i| (f64::from(i) / f64::from(n) - 0.5) * 1e-6;
            nodes.push([at(x), at(y), 0.0]);
            if x < n && y < n {
                let a = y * (n + 1) + x;
                let b = a + n + 1;
                faces.extend([[a, a + 1, b], [a + 1, b + 1, b]]);
            }
        }
    }
    FemMeshPayload {
        quadratic_geometry: None,
        mesh_name: "patch".into(),
        mesh_id: "patch".into(),
        nodes,
        cells: FemConnectivityIR::from_tet4(vec![]),
        element_markers: vec![],
        facets: FemFacetConnectivityIR::from_tri3(faces),
        boundary_markers: vec![1; (2 * n * n) as usize],
        periodic_boundary_pairs: vec![],
        periodic_node_pairs: vec![],
        object_segments: vec![],
        mesh_parts: vec![],
        domain_mesh_mode: None,
        domain_frame: None,
        generation_id: None,
        per_domain_quality: Default::default(),
        build_report: None,
    }
}

fn png(mesh: FemMeshPayload) -> Pixmap {
    let mut snap = test_snapshot("s-fem");
    snap.fem_mesh = Some(mesh.into());
    let bytes = render_session_3d_thumbnail(&snap).expect("FEM thumbnail");
    Pixmap::decode_png(&bytes).unwrap()
}

fn coverage(image: &Pixmap) -> usize {
    image.pixels().iter().filter(|p| p.blue() > 70).count()
}

#[test]
fn dense_fem_has_the_same_solid_silhouette_as_a_coarse_patch() {
    let coarse = coverage(&png(patch(1)));
    let dense = coverage(&png(patch(128)));
    assert!(coarse > 3_500);
    assert!(coarse.abs_diff(dense) < 20, "{coarse} vs {dense}");
    let mut quad = patch(1);
    quad.facets.types = vec![FemFacetTypeIR::Quad4];
    quad.facets.offsets = vec![0, 4];
    quad.facets.nodes = vec![0, 1, 3, 2];
    quad.facets.roles.truncate(1);
    quad.facets.global_ordinals.truncate(1);
    quad.boundary_markers.truncate(1);
    assert!(coverage(&png(quad)).abs_diff(coarse) < 20);
}

#[test]
fn air_exterior_and_material_interface_are_annotations_not_objects() {
    let reference = png(patch(1));
    let mut mesh = patch(1);
    mesh.nodes.extend([[0., 0., 1e-5], [-2e-5, 0., 0.], [0., -2e-5, 0.]]);
    mesh.facets = FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [1, 3, 2], [4, 5, 6]]);
    mesh.boundary_markers.push(2);
    let mut body = part("magnetic_object", 0, 2);
    body.label = "Airbox sensor".into();
    let mut air = part("air", 2, 1);
    air.bounds_min = Some([-2e-5; 3]);
    air.bounds_max = Some([2e-5; 3]);
    let mut outer = part("outer_boundary", 0, 0);
    outer.boundary_face_indices = vec![2];
    let mut interface = part("interface", 0, 0);
    interface.boundary_face_indices = vec![0, 1];
    mesh.mesh_parts = vec![body, air, outer, interface];
    assert_eq!(png(mesh.clone()).data(), reference.data());

    // A partition may use arbitrary global ordinals. The local selector
    // must not take precedence or project the exterior over the body.
    mesh.facets.global_ordinals = vec![31, 99, 2_000_000_001];
    mesh.mesh_parts.remove(1);
    mesh.mesh_parts[1].facet_global_ordinals = vec![2_000_000_001];
    mesh.mesh_parts[1].boundary_face_indices = vec![0];
    assert_eq!(png(mesh.clone()).data(), reference.data());
    mesh.mesh_parts.reverse();
    mesh.mesh_parts.push(part("air", u32::MAX, 17));
    assert!(coverage(&png(mesh)).abs_diff(coverage(&reference)) < 20);
}

#[test]
fn nearest_body_wins_and_both_objects_remain_visible() {
    let mut mesh = patch(1);
    let shifted: Vec<_> = mesh
        .nodes
        .iter()
        .map(|[x, y, z]| [x + 0.38e-6, y - 0.18e-6, z + 0.26e-6])
        .collect();
    mesh.nodes.extend(shifted);
    mesh.mesh_parts = vec![part("conductor", 0, 2), part("magnetic_object", 2, 2)];
    mesh.facets = FemFacetConnectivityIR::from_tri3(vec![
        [0, 1, 2], [1, 3, 2], [4, 5, 6], [5, 7, 6],
    ]);
    mesh.boundary_markers.extend([2, 2]);
    let img = png(mesh);
    let center = img.pixel(160, 100).unwrap();
    assert!(center.green() > center.red());
    assert!(img.pixels().iter().filter(|p| p.red() > p.blue()).count() > 50);
}

#[test]
fn curved_edge_points_expand_the_projected_tetrahedron() {
    let mut flat = patch(1);
    let s = 1e-6;
    flat.nodes = vec![[0.; 3], [s, 0., 0.], [0., s, 0.], [0., 0., s]];
    flat.cells = FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
    flat.element_markers = vec![1];
    flat.facets = FemFacetConnectivityIR::from_tri3(vec![
        [0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3],
    ]);
    flat.boundary_markers = vec![1; 4];
    let mut curved = flat.clone();
    let q = QuadraticGeometryIR {
        edges: vec![[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
        points_m: vec![
            [0.5e-6, 0., 0.],
            [0., 0.5e-6, 0.],
            [0., 0., 0.5e-6],
            [0.68e-6, 0.68e-6, 0.],
            [0.5e-6, 0., 0.5e-6],
            [0., 0.5e-6, 0.5e-6],
        ],
    };
    q.validate_for_topology(&flat.nodes, &flat.cells, &flat.facets, &[], &[])
        .expect("complete quadratic edge carrier");
    curved.quadratic_geometry = Some(q);
    // Edge 1–2 bows out without changing the world bounds or camera.
    // The projected hull grows from about 4,709 to 5,555 pixels.
    assert!(coverage(&png(curved)) > coverage(&png(flat)) + 450);
}

#[test]
fn air_only_mesh_without_bounds_cannot_masquerade_as_a_body() {
    let mut mesh = patch(1);
    mesh.mesh_parts.push(part("air", 0, 2));
    let mut snap = test_snapshot("s-air");
    snap.fem_mesh = Some(mesh.into());
    assert!(render_session_3d_thumbnail(&snap).is_none());
}
