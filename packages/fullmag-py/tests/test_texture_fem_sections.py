"""Tests for object-scoped FDM masks, exact FEM Tet4 P1 planar cuts, and 3D depth tube linking."""

from __future__ import annotations

import math
from pathlib import Path
import sys

import numpy as np
import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures.magnetic_textures.generate import (
    eval_skyrmion_uvn,
    make_multi_skyrmion_plane,
    uvn_to_world_field,
)

from fullmag.analysis.textures.depth import fdm_weighted_mean, link_depth_tubes
from fullmag.analysis.textures.detectors import detect_textures
from fullmag.analysis.textures.sources import open_texture_frames_from_array
from fullmag.analysis.textures.support import (
    UnsupportedGeometryError,
    bind_fdm_object_mask,
    build_fdm_support_triangulation,
    cut_fem_p1_plane,
    cut_fem_p1_profile,
)
from fullmag.analysis.textures.topology import compute_oriented_charge


def _build_tet4_slab_mesh(
    *,
    x_bounds: tuple[float, float],
    y_bounds: tuple[float, float],
    z_bounds: tuple[float, float],
    nx: int,
    ny: int,
    nz: int,
    object_id: str = "disk_a",
    nonuniform_warp: bool = False,
    hole_center_radius: tuple[float, float, float] | None = None,
) -> tuple[np.ndarray, np.ndarray, list[str]]:
    """Subdivide an ``nx x ny x nz`` hexahedral grid into 6 conformally shared-edge Kuhn Tet4s per cell."""
    xs = np.linspace(x_bounds[0], x_bounds[1], nx + 1, dtype=np.float64)
    ys = np.linspace(y_bounds[0], y_bounds[1], ny + 1, dtype=np.float64)
    zs = np.linspace(z_bounds[0], z_bounds[1], nz + 1, dtype=np.float64)
    zz, yy, xx = np.meshgrid(zs, ys, xs, indexing="ij")
    if nonuniform_warp:
        lx = x_bounds[1] - x_bounds[0]
        ly = y_bounds[1] - y_bounds[0]
        # Smooth interior node perturbation preserving domain boundaries
        sx = np.sin(math.pi * (xx - x_bounds[0]) / lx) * np.sin(math.pi * (yy - y_bounds[0]) / ly)
        xx = xx + 0.03 * lx * sx / max(nx, 4)
        yy = yy - 0.025 * ly * sx / max(ny, 4)

    nodes = np.column_stack((xx.ravel(), yy.ravel(), zz.ravel()))

    def _nid(iz: int, iy: int, ix: int) -> int:
        return (iz * (ny + 1) + iy) * (nx + 1) + ix

    # 6 Kuhn tetrahedra sharing the main diagonal v000 -> v111 conformally across every shared face!
    kuhn_6 = (
        (0, 1, 3, 7),
        (0, 1, 7, 5),
        (0, 2, 3, 7),
        (0, 2, 7, 6),
        (0, 4, 5, 7),
        (0, 4, 7, 6),
    )
    tets: list[tuple[int, int, int, int]] = []
    obj_ids: list[str] = []
    for iz in range(nz):
        for iy in range(ny):
            for ix in range(nx):
                verts = [
                    _nid(iz, iy, ix),         # 0: 000
                    _nid(iz, iy, ix + 1),     # 1: 100
                    _nid(iz, iy + 1, ix),     # 2: 010
                    _nid(iz, iy + 1, ix + 1), # 3: 110
                    _nid(iz + 1, iy, ix),     # 4: 001
                    _nid(iz + 1, iy, ix + 1), # 5: 101
                    _nid(iz + 1, iy + 1, ix), # 6: 011
                    _nid(iz + 1, iy + 1, ix + 1), # 7: 111
                ]
                cell_center = np.mean(nodes[verts], axis=0)
                if hole_center_radius is not None:
                    hx, hy, hr = hole_center_radius
                    if math.hypot(float(cell_center[0]) - hx, float(cell_center[1]) - hy) < hr:
                        continue
                for a, b, c, d in kuhn_6:
                    tets.append((verts[a], verts[b], verts[c], verts[d]))
                    obj_ids.append(object_id)
    return nodes, np.asarray(tets, dtype=np.int64), obj_ids


def _eval_nodal_skyrmion_tube(
    nodes_xyz: np.ndarray,
    *,
    base_center_xy: tuple[float, float] = (80.0e-9, 80.0e-9),
    tilt_dx_dz: float = 0.0,
    bow_amp_x_m: float = 0.0,
    twist_rad_total: float = 0.0,
    z_span: tuple[float, float] = (0.0, 20.0e-9),
    radius_m: float = 18.0e-9,
    wall_width_m: float = 5.0e-9,
) -> np.ndarray:
    z0, z1 = z_span
    lz = max(z1 - z0, 1.0e-15)
    z_rel = (nodes_xyz[:, 2] - z0) / lz  # in [0, 1]
    cx = base_center_xy[0] + tilt_dx_dz * (nodes_xyz[:, 2] - 0.5 * (z0 + z1)) + bow_amp_x_m * np.sin(math.pi * z_rel)
    cy = np.full_like(cx, base_center_xy[1])
    hel = twist_rad_total * (z_rel - 0.5)

    # Evaluate pointwise skyrmion
    du_c = nodes_xyz[:, 0] - cx
    dv_c = nodes_xyz[:, 1] - cy
    r = np.hypot(du_c, dv_c)
    phi = np.arctan2(dv_c, du_c)
    ratio_R = radius_m / wall_width_m
    ratio_r = r / wall_width_m
    log_sinh_R = ratio_R - math.log(2.0) + math.log1p(-math.exp(-2.0 * ratio_R))
    log_sinh_r = np.where(
        ratio_r < 1.0e-5,
        np.log(np.maximum(ratio_r, 1.0e-30)),
        ratio_r - math.log(2.0) + np.log1p(-np.exp(-2.0 * np.minimum(ratio_r, 300.0))),
    )
    theta = 2.0 * np.arctan(np.exp(np.clip(log_sinh_R - log_sinh_r, -40.0, 40.0)))
    phase = phi + hel
    mx = np.sin(theta) * np.cos(phase)
    my = np.sin(theta) * np.sin(phase)
    mz = np.cos(theta)  # core_polarity = -1 -> at r=0 theta=pi -> mz=-1, far away theta=0 -> mz=+1
    return np.column_stack((mx, my, mz))


def test_fdm_four_corner_plaquette_ownership_isolates_adjacent_objects() -> None:
    # Two skyrmions on one shared 200x100 nm FDM grid: disk_left owns x < 98 nm, disk_right owns x > 102 nm, void in between
    m_two = make_multi_skyrmion_plane(
        [(50.0e-9, 50.0e-9), (150.0e-9, 50.0e-9)],
        nu=200,
        nv=100,
        du=1.0e-9,
        dv=1.0e-9,
    )
    obj_grid = np.full((100, 200), "air", dtype=object)
    obj_grid[:, :98] = "disk_left"
    obj_grid[:, 102:] = "disk_right"

    # Non-magnetic void cells have zero magnetization in solver output
    m_masked = m_two.copy()
    m_masked[obj_grid == "air"] = 0.0

    raw_frame_left = next(
        iter(open_texture_frames_from_array(m_masked, cell_size_m=(1e-9, 1e-9), object_id="disk_left"))
    )
    # Multi-object scene without mask must fail closed
    with pytest.raises(UnsupportedGeometryError, match="Multi-object FDM"):
        bind_fdm_object_mask(raw_frame_left.support, object_ids_grid=None, multi_object_scene=True)

    bound_left = bind_fdm_object_mask(raw_frame_left.support, object_ids_grid=obj_grid)
    tri_left = build_fdm_support_triangulation(bound_left)
    # 98 columns -> 97 four-corner plaquettes along x, 99 along y -> 97 * 99 * 2 triangles!
    assert len(tri_left.triangles) == 97 * 99 * 2

    res_left = detect_textures(
        next(
            iter(
                open_texture_frames_from_array(
                    m_masked,
                    cell_size_m=(1e-9, 1e-9),
                    object_id="disk_left",
                    active_mask=bound_left.active_mask,
                )
            )
        )
    )
    assert len(res_left.detections) == 1
    assert res_left.detections[0].object_id == "disk_left"
    assert res_left.detections[0].center_m[0] == pytest.approx(50.0e-9, abs=0.3e-9)
    assert res_left.q_total == pytest.approx(-1.0, abs=0.02)


def test_fem_tet4_p1_two_disks_hole_nonuniform_coincident_face_and_local_node_numbering() -> None:
    # Build two neighboring Tet4 meshes (disk_a with no hole containing a skyrmion; disk_b with an interior hole)
    nodes_a, tets_a, objs_a = _build_tet4_slab_mesh(
        x_bounds=(0.0, 140.0e-9),
        y_bounds=(0.0, 140.0e-9),
        z_bounds=(0.0, 12.0e-9),
        nx=36,
        ny=36,
        nz=2,  # z = 6 nm is an EXACT coincident shared tetrahedral face plane!
        object_id="disk_a",
        nonuniform_warp=True,
    )
    nodes_b, tets_b, objs_b = _build_tet4_slab_mesh(
        x_bounds=(160.0e-9, 300.0e-9),
        y_bounds=(0.0, 140.0e-9),
        z_bounds=(0.0, 12.0e-9),
        nx=24,
        ny=24,
        nz=2,
        object_id="disk_b",
        hole_center_radius=(230.0e-9, 70.0e-9, 25.0e-9),
    )

    # Combine with air gap / void and non-identity global node IDs + compact magnetic_only field ordering!
    all_nodes = np.vstack((nodes_a, nodes_b))
    all_tets = np.vstack((tets_a, tets_b + len(nodes_a)))
    all_objs = objs_a + objs_b

    # Non-contiguous global node IDs starting at 10_000, shuffled in compact field array!
    global_ids = 10_000 + np.arange(len(all_nodes), dtype=np.int64) * 3
    rng = np.random.default_rng(20261225)
    perm = rng.permutation(len(all_nodes))
    field_global_ids = global_ids[perm]

    mag_a = _eval_nodal_skyrmion_tube(
        nodes_a,
        base_center_xy=(71.5e-9, 68.5e-9),
        z_span=(0.0, 12.0e-9),
        radius_m=20.0e-9,
        wall_width_m=5.5e-9,
    )
    mag_b = np.tile(np.array([[0.0, 0.0, 1.0]]), (len(nodes_b), 1))
    mag_full = np.vstack((mag_a, mag_b))
    compact_shuffled_mag = mag_full[perm]

    # Cut disk_a right on coincident tetrahedral face z = 6.0e-9 AND interior z = 4.3e-9
    for z_cut in (6.0e-9, 4.3e-9):
        cut_a = cut_fem_p1_plane(
            nodes_xyz_m=all_nodes,
            elements=all_tets,
            nodal_magnetization=compact_shuffled_mag,
            fe_order=1,
            element_type="tet4",
            plane="xy",
            slice_coordinate_m=z_cut,
            object_id="disk_a",
            element_object_ids=all_objs,
            node_global_ids=global_ids,
            field_global_node_ids=field_global_ids,
            mesh_revision="rev_1",
        )
        assert cut_a.status == "ok"
        assert cut_a.triangulation is not None
        qual = cut_a.triangulation.qualification
        assert qual.is_manifold
        assert qual.duplicate_triangle_count == 0
        assert qual.nonmanifold_edge_count == 0
        assert qual.orientation_mismatch_count == 0
        assert qual.connected_component_count == 1
        assert qual.boundary_loop_count == 1
        assert qual.euler_characteristic == 1

        # Exact parity with compute_oriented_charge
        strict_q = compute_oriented_charge(
            cut_a.cut_magnetization,
            cut_a.triangulation.triangles,
            strict=True,
        )
        res_a = detect_textures(cut_a.frame)
        assert res_a.q_total == pytest.approx(strict_q.charge, abs=1e-14)
        assert res_a.q_total == pytest.approx(-1.0, abs=0.03)
        assert len(res_a.detections) == 1
        det = res_a.detections[0]
        assert det.object_id == "disk_a"
        assert det.texture_class == "neel_skyrmion"
        assert det.center_m is not None
        assert math.hypot(det.center_m[0] - 71.5e-9, det.center_m[1] - 68.5e-9) < 1.5e-9
        assert det.radius_m == pytest.approx(20.0e-9, rel=0.05)

    # Reversed orientation flips Q sign cleanly
    cut_rev = cut_fem_p1_plane(
        nodes_xyz_m=all_nodes,
        elements=all_tets,
        nodal_magnetization=compact_shuffled_mag,
        fe_order=1,
        plane="xy",
        slice_coordinate_m=4.3e-9,
        orientation_sign=-1,
        object_id="disk_a",
        element_object_ids=all_objs,
        node_global_ids=global_ids,
        field_global_node_ids=field_global_ids,
    )
    assert detect_textures(cut_rev.frame).q_total == pytest.approx(+1.0, abs=0.03)

    # Disk B with an interior hole has 2 boundary loops and Euler characteristic 0!
    cut_b = cut_fem_p1_plane(
        nodes_xyz_m=all_nodes,
        elements=all_tets,
        nodal_magnetization=compact_shuffled_mag,
        fe_order=1,
        plane="xy",
        slice_coordinate_m=3.0e-9,
        object_id="disk_b",
        element_object_ids=all_objs,
        node_global_ids=global_ids,
        field_global_node_ids=field_global_ids,
    )
    assert cut_b.triangulation is not None
    assert cut_b.triangulation.qualification.is_manifold
    assert cut_b.triangulation.qualification.boundary_loop_count == 2
    assert cut_b.triangulation.qualification.euler_characteristic == 0

    # Mesh revision change produces distinct support_id & space_fingerprint
    cut_rev2 = cut_fem_p1_plane(
        nodes_xyz_m=all_nodes,
        elements=all_tets,
        nodal_magnetization=compact_shuffled_mag,
        fe_order=1,
        plane="xy",
        slice_coordinate_m=4.3e-9,
        object_id="disk_a",
        element_object_ids=all_objs,
        node_global_ids=global_ids,
        field_global_node_ids=field_global_ids,
        mesh_revision="rev_2",
    )
    assert cut_rev2.support.space_fingerprint() != cut_a.support.space_fingerprint()


def test_fem_explicitly_refuses_unsupported_element_orders_types_and_missing_node_maps() -> None:
    nodes, tets, _ = _build_tet4_slab_mesh(
        x_bounds=(0.0, 20e-9),
        y_bounds=(0.0, 20e-9),
        z_bounds=(0.0, 10e-9),
        nx=3,
        ny=3,
        nz=2,
    )
    mag = np.tile(np.array([[0.0, 0.0, 1.0]]), (len(nodes), 1))

    with pytest.raises(UnsupportedGeometryError, match="fe_order=2"):
        cut_fem_p1_plane(nodes_xyz_m=nodes, elements=tets, nodal_magnetization=mag, fe_order=2)

    with pytest.raises(UnsupportedGeometryError, match="Missing fe_order"):
        cut_fem_p1_plane(nodes_xyz_m=nodes, elements=tets, nodal_magnetization=mag, fe_order=None)

    with pytest.raises(UnsupportedGeometryError, match="prism6"):
        cut_fem_p1_plane(
            nodes_xyz_m=nodes,
            elements=tets,
            nodal_magnetization=mag,
            fe_order=1,
            element_type="prism6",
        )

    # Compact magnetic_only array without explicit field_global_node_ids must fail closed
    with pytest.raises(UnsupportedGeometryError, match="field_global_node_ids"):
        cut_fem_p1_plane(
            nodes_xyz_m=nodes,
            elements=tets,
            nodal_magnetization=mag[:-1],
            fe_order=1,
        )


def test_z_stack_3d_skyrmion_tube_tilt_bow_twist_discontinuity_and_single_layer_guard() -> None:
    nodes, tets, _ = _build_tet4_slab_mesh(
        x_bounds=(0.0, 140.0e-9),
        y_bounds=(0.0, 140.0e-9),
        z_bounds=(0.0, 40.0e-9),
        nx=36,
        ny=36,
        nz=8,
    )
    true_tilt_dx_dz = 0.25  # 10 nm lateral shift over 40 nm thickness
    true_bow = 6.0e-9
    true_twist = 0.8  # rad from bottom to top
    mag = _eval_nodal_skyrmion_tube(
        nodes,
        base_center_xy=(70.0e-9, 70.0e-9),
        tilt_dx_dz=true_tilt_dx_dz,
        bow_amp_x_m=true_bow,
        twist_rad_total=true_twist,
        z_span=(0.0, 40.0e-9),
        radius_m=18.0e-9,
        wall_width_m=5.5e-9,
    )

    cuts = cut_fem_p1_profile(
        nodes_xyz_m=nodes,
        elements=tets,
        nodal_magnetization=mag,
        fe_order=1,
        slice_coordinates_m=[4.0e-9, 12.0e-9, 20.0e-9, 28.0e-9, 36.0e-9],
    )
    profile = link_depth_tubes([c.frame for c in cuts])
    assert profile.q_thickness_mean == pytest.approx(-1.0, abs=0.03)
    assert len(profile.tubes) == 1
    tube = profile.tubes[0]
    assert tube.is_continuous is True
    assert tube.gap_slice_indices == ()
    assert tube.bloch_point_proven is False
    assert tube.tilt_slope_uv is not None
    assert tube.tilt_slope_uv[0] == pytest.approx(true_tilt_dx_dz, abs=0.03)
    assert abs(tube.tilt_slope_uv[1]) < 0.03
    # Chord from z=4 nm to z=36 nm has sin(pi*0.1)=0.309 at endpoints and sin(pi*0.5)=1.0 at midplane -> bow ~= (1 - 0.309)*6 nm = 4.145 nm
    expected_chord_bow = true_bow * (1.0 - math.sin(math.pi * 4.0 / 40.0))
    assert tube.bow_max_m == pytest.approx(expected_chord_bow, abs=1.0e-9)
    # Twist over [4 nm, 36 nm] is (32 / 40) * 0.8 = 0.64 rad
    assert tube.total_twist_rad == pytest.approx(0.8 * (32.0 / 40.0), abs=0.08)

    # Gap in slices marks is_continuous=False and NEVER claims a proven Bloch point!
    gapped_results = list(profile.slice_results)
    # Replace middle slice (index 2) with a uniform frame result
    uniform_mid = next(
        iter(
            open_texture_frames_from_array(
                np.tile(np.array([[[0.0, 0.0, 1.0]]]), (20, 20, 1)),
                cell_size_m=(7e-9, 7e-9),
            )
        )
    )
    gapped_frames = [cuts[0].frame, cuts[1].frame, uniform_mid, cuts[3].frame, cuts[4].frame]
    gapped_prof = link_depth_tubes(
        gapped_frames,
        slice_coordinates_m=[4.0e-9, 12.0e-9, 20.0e-9, 28.0e-9, 36.0e-9],
    )
    assert len(gapped_prof.tubes) == 1
    assert gapped_prof.tubes[0].is_continuous is False
    assert gapped_prof.tubes[0].gap_slice_indices == (2,)
    assert gapped_prof.tubes[0].bloch_point_proven is False
    _ = gapped_results

    # Single-layer state refuses thickness metrics with insufficient_sampling
    single_prof = link_depth_tubes([cuts[2].frame])
    assert "insufficient_sampling" in single_prof.reason_codes
    assert len(single_prof.tubes) == 1
    assert single_prof.tubes[0].tilt_angle_rad is None
    assert single_prof.tubes[0].bow_max_m is None
    assert single_prof.tubes[0].total_twist_rad is None

    # fdm_weighted_mean returns None if any slice is invalid
    assert fdm_weighted_mean([-1.0, None, -1.0], [1.0, 1.0, 1.0]) is None
