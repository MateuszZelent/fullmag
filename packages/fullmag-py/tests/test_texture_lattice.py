"""Unit tests for 2D/1D magnetic-texture lattice structure and defect metrics (Task 11)."""

from __future__ import annotations

from dataclasses import dataclass
import math
import numpy as np
import pytest

from fullmag.analysis.textures.lattice import (
    LatticeAnalysisConfig,
    analyze_chain_order,
    analyze_lattice,
    analyze_vortex_array,
    compute_burgers_circuit,
    compute_pair_correlation,
    compute_strain_field,
    compute_structure_factor,
)


@dataclass(frozen=True)
class _DuckDetectionV1:
    """Duck-typed stand-in for TextureDetectionV1 without importing models.py."""

    detection_id: str
    object_id: str
    center_m: tuple[float, float]
    q_local: float = -1.0
    polarity: int = -1
    circulation: int = 1
    radius_m: float = 15.0e-9
    quality: str = "ok"


def _make_triangular_lattice(
    nx: int,
    ny: int,
    a0: float,
    *,
    angle_rad: float = 0.0,
) -> tuple[np.ndarray, np.ndarray]:
    """Generate a 2D triangular lattice and periodic supercell vectors (when ny is even)."""
    pts = []
    for j in range(ny):
        y = j * (math.sqrt(3.0) / 2.0) * a0
        x_offset = 0.5 * a0 if (j % 2 == 1) else 0.0
        for i in range(nx):
            pts.append([i * a0 + x_offset, y])
    arr = np.asarray(pts, dtype=np.float64)
    c, s = math.cos(angle_rad), math.sin(angle_rad)
    rot = np.array([[c, -s], [s, c]], dtype=np.float64)
    period = np.array(
        [[nx * a0, 0.0], [0.0, ny * (math.sqrt(3.0) / 2.0) * a0]],
        dtype=np.float64,
    )
    return arr @ rot.T, period @ rot.T


def _make_square_lattice(
    nx: int,
    ny: int,
    a0: float,
    *,
    angle_rad: float = 0.0,
) -> tuple[np.ndarray, np.ndarray]:
    xs, ys = np.meshgrid(
        np.arange(nx, dtype=np.float64) * a0,
        np.arange(ny, dtype=np.float64) * a0,
        indexing="xy",
    )
    arr = np.column_stack([xs.ravel(), ys.ravel()])
    c, s = math.cos(angle_rad), math.sin(angle_rad)
    rot = np.array([[c, -s], [s, c]], dtype=np.float64)
    period = np.array([[nx * a0, 0.0], [0.0, ny * a0]], dtype=np.float64)
    return arr @ rot.T, period @ rot.T


def _make_dislocation_5_7_triangular(a0: float = 50.0e-9) -> np.ndarray:
    """Create a 2D triangular crystal with a single bulk 5-7 edge dislocation via Volterra displacement."""
    xc, yc = -0.01 * a0, 0.20 * a0
    nu = 0.30
    pts: list[list[float]] = []
    for j in range(-7, 8):
        y0 = j * (math.sqrt(3.0) / 2.0) * a0
        x_off = 0.5 * a0 if (j % 2 != 0) else 0.0
        for i in range(-7, 8):
            x0 = i * a0 + x_off
            dx, dy = x0 - xc, y0 - yc
            r2 = dx * dx + dy * dy
            theta = math.atan2(dx, -dy)
            ux = (a0 / (2.0 * math.pi)) * (theta + dx * dy / (2.0 * (1.0 - nu) * r2))
            uy = -(a0 / (2.0 * math.pi)) * (
                ((1.0 - 2.0 * nu) / (4.0 * (1.0 - nu))) * math.log(r2 / (a0 * a0))
                + (dx * dx - dy * dy) / (4.0 * (1.0 - nu) * r2)
            )
            pts.append([x0 + ux, y0 + uy])
    for j in range(1, 8):
        y0 = j * (math.sqrt(3.0) / 2.0) * a0
        x_ins = -0.5 * a0 if (j % 2 == 0) else 0.0
        dy = y0 - yc
        r2 = dy * dy
        uy = -(a0 / (2.0 * math.pi)) * (
            ((1.0 - 2.0 * nu) / (4.0 * (1.0 - nu))) * math.log(r2 / (a0 * a0))
            - dy * dy / (4.0 * (1.0 - nu) * r2)
        )
        pts.append([x_ins, y0 + uy])
    pos = np.asarray(pts, dtype=np.float64)
    return pos[np.linalg.norm(pos, axis=1) <= 5.5 * a0]


def test_triangular_pbc_and_open_boundary_exclusion() -> None:
    a0 = 60.0e-9
    pts_pbc, period = _make_triangular_lattice(6, 6, a0)
    res_pbc = analyze_lattice(
        pts_pbc,
        config=LatticeAnalysisConfig(
            expected_symmetry="hexagonal",
            period_vectors_m=period,
            periodic_axes=(True, True),
        ),
    )
    assert res_pbc.site_count == 36
    assert not np.any(res_pbc.is_boundary)
    assert np.all(res_pbc.coordination_numbers == 6)
    assert res_pbc.psi6_modulus_of_mean == pytest.approx(1.0, abs=1.0e-10)
    assert res_pbc.psi6_mean_of_modulus == pytest.approx(1.0, abs=1.0e-10)
    assert res_pbc.lattice_constant_median_m == pytest.approx(a0, rel=1.0e-6)
    assert len(res_pbc.bulk_disclinations) == 0
    assert len(res_pbc.dislocation_pairs_5_7) == 0

    # Open finite triangular patch: boundary cells have < 6 neighbors, MUST be excluded from bulk defects
    pts_open, _ = _make_triangular_lattice(7, 7, a0)
    res_open = analyze_lattice(
        pts_open,
        config=LatticeAnalysisConfig(expected_symmetry="hexagonal"),
    )
    assert np.any(res_open.is_boundary)
    bulk_mask = ~res_open.is_boundary
    assert np.sum(bulk_mask) >= 15
    assert np.all(res_open.coordination_numbers[bulk_mask] == 6)
    assert len(res_open.bulk_disclinations) == 0
    assert res_open.psi6_mean_of_modulus == pytest.approx(1.0, abs=1.0e-8)
    # Boundary sites carry non-bulk cell quality
    for idx in np.flatnonzero(res_open.is_boundary):
        assert res_open.cell_quality[idx] != "bulk_complete"


def test_square_lattice_no_diagonal_first_shell_and_rotation_phase() -> None:
    a0 = 50.0e-9
    angle = math.radians(23.0)
    pts, period = _make_square_lattice(6, 6, a0, angle_rad=angle)
    # Add tiny numerical jitter to break exact QHull cocircularity and test diagonal rejection
    rng = np.random.default_rng(42)
    pts_jittered = pts + rng.normal(0.0, 0.005 * a0, size=pts.shape)

    res = analyze_lattice(
        pts_jittered,
        config=LatticeAnalysisConfig(
            expected_symmetry="square",
            period_vectors_m=period,
            periodic_axes=(True, True),
        ),
    )
    assert res.first_shell_criterion != ""
    assert np.all(res.coordination_numbers == 4)
    assert res.psi4_mean_of_modulus > 0.995
    assert res.psi4_modulus_of_mean > 0.995
    # Hexatic order on a square lattice must be near 0
    assert res.psi6_mean_of_modulus < 0.05
    # Orientation modulo pi/2 matches 23 degrees
    diff_angle = ((res.domain_orientation_psi4_rad - angle + math.pi / 4) % (math.pi / 2)) - math.pi / 4
    assert abs(diff_angle) < math.radians(1.0)


def test_bicrystal_separates_modulus_of_mean_from_mean_of_modulus() -> None:
    a0 = 40.0e-9
    grain_a, _ = _make_triangular_lattice(6, 6, a0, angle_rad=0.0)
    grain_b, _ = _make_triangular_lattice(6, 6, a0, angle_rad=math.radians(30.0))
    grain_b[:, 0] += 8.0 * a0
    pts = np.vstack([grain_a, grain_b])

    res = analyze_lattice(
        pts,
        config=LatticeAnalysisConfig(expected_symmetry="hexagonal"),
    )
    # Locally each grain interior is crystalline (<|psi_6|> high),
    # but the 30-degree misorientation flips exp(i*6*theta) -> -1 so |<psi_6>| cancels!
    assert res.psi6_mean_of_modulus > 0.95
    assert res.psi6_modulus_of_mean < 0.15


def test_chain_spacing_and_order_metric() -> None:
    a0 = 45.0e-9
    n = 10
    axis = np.array([math.cos(0.3), math.sin(0.3)])
    perp = np.array([-axis[1], axis[0]])
    s_true = np.arange(n, dtype=np.float64) * a0
    pts = np.outer(s_true, axis) + np.outer(np.sin(np.arange(n)) * 0.5e-9, perp)
    # Permute input order to verify ordering & inversion metric
    perm = [0, 2, 1, 3, 4, 5, 6, 7, 8, 9]
    pts_perm = pts[perm]

    chain = analyze_chain_order(pts_perm, ids=[f"sk_{k}" for k in perm])
    assert chain.mean_spacing_m == pytest.approx(a0, rel=1.0e-3)
    assert chain.spacing_cv < 0.01
    assert chain.transverse_rms_m < 1.0e-9
    assert chain.rank_inversions == 1
    assert chain.ordered_ids[:3] == ("sk_0", "sk_2", "sk_1") or list(chain.ordered_indices[:3]) == [0, 2, 1]
    assert chain.translational_order_modulus > 0.99


def test_vacancy_vs_uncertain_detection_and_5_7_burgers_circuit() -> None:
    a0 = 50.0e-9
    pts, _ = _make_triangular_lattice(7, 7, a0)
    center = np.mean(pts, axis=0)
    victim = int(np.argmin(np.linalg.norm(pts - center, axis=1)))
    missing_pos = pts[victim].copy()
    pts_vac = np.delete(pts, victim, axis=0)

    detections = [
        _DuckDetectionV1(
            detection_id=f"det_{k}",
            object_id="film",
            center_m=(float(p[0]), float(p[1])),
            quality="ambiguous" if k == 0 else "ok",
        )
        for k, p in enumerate(pts_vac)
    ]
    res_vac = analyze_lattice(
        detections,
        config=LatticeAnalysisConfig(expected_symmetry="hexagonal"),
    )
    assert res_vac.uncertain_detection_ids == ("det_0",)
    assert len(res_vac.vacancy_candidates_m) >= 1
    dists = np.linalg.norm(res_vac.vacancy_candidates_m - missing_pos, axis=1)
    assert float(np.min(dists)) < 0.25 * a0

    # Defect-free Burgers circuit gives b = (0, 0)
    res_clean = analyze_lattice(pts, config=LatticeAnalysisConfig(expected_symmetry="hexagonal"))
    clean_bulk = int(np.flatnonzero(~res_clean.is_boundary)[0])
    circuit_clean = compute_burgers_circuit(res_clean, center_indices=[clean_bulk])
    assert circuit_clean.burgers_lattice_steps == (0, 0)
    assert np.linalg.norm(circuit_clean.burgers_vector_m) == pytest.approx(0.0, abs=1.0e-15)

    # 5-7 edge dislocation gives a detected 5-7 pair and non-zero Burgers vector |b| ~= a0
    pts_disl = _make_dislocation_5_7_triangular(a0=a0)
    res_disl = analyze_lattice(
        pts_disl,
        config=LatticeAnalysisConfig(expected_symmetry="hexagonal"),
    )
    assert len(res_disl.dislocation_pairs_5_7) >= 1
    pair = res_disl.dislocation_pairs_5_7[0]
    assert res_disl.coordination_numbers[pair.index_5] == 5
    assert res_disl.coordination_numbers[pair.index_7] == 7
    assert pair.burgers_circuit is not None
    assert pair.burgers_circuit.burgers_lattice_steps != (0, 0)
    assert np.linalg.norm(pair.burgers_circuit.burgers_vector_m) == pytest.approx(a0, rel=0.15)


def test_pair_correlation_ring_area_structure_factor_and_strain() -> None:
    # 1. Pair correlation g(r) normalized by available ring area inside a finite box
    rng = np.random.default_rng(12345)
    lx, ly = 1.0e-6, 1.0e-6
    bounds = ((0.0, lx), (0.0, ly))
    # Average g(r) over realizations of uniform Poisson points in finite open box:
    # available-area normalization keeps g(r) ~= 1 even at r = 0.35 * L where naive 2*pi*r*dr drops by ~35%!
    g_accum = []
    r_edges = np.linspace(0.05e-6, 0.45e-6, 9)
    for _ in range(12):
        pts_rand = rng.uniform([0.0, 0.0], [lx, ly], size=(180, 2))
        gr = compute_pair_correlation(pts_rand, r_edges_m=r_edges, bounds_m=bounds)
        g_accum.append(gr.g_r)
    g_mean = np.mean(g_accum, axis=0)
    assert np.all(np.abs(g_mean - 1.0) < 0.08)

    # 2. Structure factor S_R(k) = |sum_j exp(-i k . R_j)|^2 / N
    a0 = 50.0e-9
    pts_sq, _ = _make_square_lattice(8, 8, a0)
    n_sites = len(pts_sq)
    k_bragg = np.array(
        [
            [0.0, 0.0],
            [2.0 * math.pi / a0, 0.0],
            [0.0, 2.0 * math.pi / a0],
            [math.pi / a0, 0.73 * math.pi / a0],  # off-Bragg
        ],
        dtype=np.float64,
    )
    sf = compute_structure_factor(pts_sq, k_vectors_rad_m=k_bragg)
    assert sf.s_k[0] == pytest.approx(float(n_sites), rel=1.0e-12)
    assert sf.s_k[1] == pytest.approx(float(n_sites), rel=1.0e-12)
    assert sf.s_k[2] == pytest.approx(float(n_sites), rel=1.0e-12)
    assert sf.s_k[3] < 1.0

    # 3. Strain tensor against explicit reference configuration
    f_true = np.array([[1.04, 0.03], [-0.01, 0.98]], dtype=np.float64)
    pts_def = pts_sq @ f_true.T
    strain = compute_strain_field(pts_def, reference_positions_m=pts_sq)
    eps_true = 0.5 * (f_true + f_true.T) - np.eye(2)
    assert np.allclose(strain.global_deformation_gradient, f_true, atol=1.0e-12)
    assert np.allclose(strain.global_small_strain, eps_true, atol=1.0e-12)
    assert float(np.max(strain.fit_residual_rms_m)) < 1.0e-18


def test_vortex_array_separates_disk_geometry_from_core_displacements() -> None:
    pitch = 200.0e-9
    disk_radius = 75.0e-9
    disk_centers = {}
    detections = []
    idx = 0
    for ix in range(3):
        for iy in range(3):
            obj_id = f"disk_{ix}_{iy}"
            cx, cy = ix * pitch, iy * pitch
            disk_centers[obj_id] = (cx, cy)
            polarity = 1 if (ix + iy) % 2 == 0 else -1
            # Displace vortex core away from geometric disk center
            dx = 12.0e-9 * polarity
            dy = -8.0e-9 * polarity
            detections.append(
                _DuckDetectionV1(
                    detection_id=f"v_{idx}",
                    object_id=obj_id,
                    center_m=(cx + dx, cy + dy),
                    q_local=0.5 * polarity,
                    polarity=polarity,
                    circulation=1,
                    radius_m=10.0e-9,
                )
            )
            idx += 1

    va = analyze_vortex_array(
        detections,
        disk_centers_m=disk_centers,
        disk_radius_m=disk_radius,
        expected_symmetry="square",
    )
    # Geometric disk lattice is an exact square lattice of pitch 200 nm, unaffected by core shifts!
    assert va.disk_lattice.lattice_constant_median_m == pytest.approx(pitch, rel=1.0e-9)
    assert va.disk_lattice.psi4_mean_of_modulus == pytest.approx(1.0, abs=1.0e-9)
    # Core displacements relative to disk centers equal sqrt(12^2 + 8^2) nm
    expected_disp = math.hypot(12.0e-9, 8.0e-9)
    assert np.allclose(np.linalg.norm(va.core_displacements_m, axis=1), expected_disp, rtol=1.0e-12)
    assert np.allclose(va.normalized_core_shifts, expected_disp / disk_radius, rtol=1.0e-12)
    # Checkerboard polarity pattern has pure antiferromagnetic nearest-neighbor correlation -1.0
    assert va.nearest_neighbor_polarity_correlation == pytest.approx(-1.0, abs=1.0e-12)


def test_oblique_bravais_pbc_and_real_texture_detection_v1_compat() -> None:
    from fullmag.analysis.textures.models import TextureDetectionV1

    a0 = 50.0e-9
    a1 = np.array([a0, 0.0], dtype=np.float64)
    a2 = np.array([0.5 * a0, (math.sqrt(3.0) / 2.0) * a0], dtype=np.float64)
    nx, ny = 5, 5
    period_oblique = np.vstack([nx * a1, ny * a2])

    dets = []
    for i in range(nx):
        for j in range(ny):
            p = i * a1 + j * a2
            dets.append(
                TextureDetectionV1(
                    detection_id=f"det_{i}_{j}",
                    frame_id="frm_0",
                    object_id="film",
                    texture_class="neel_skyrmion",
                    center_m=(float(p[0]), float(p[1])),
                    q_local=-1.0,
                    polarity=-1,
                    radius_m=15.0e-9,
                )
            )

    cfg = LatticeAnalysisConfig(
        symmetry="hexagonal",
        square_shell_cutoff_ratio=1.22,
        exclude_boundary_cells=True,
        gr_bin_width_m=5.0e-9,
        period_vectors_m=period_oblique,
        periodic_axes=(True, True),
    )
    res = analyze_lattice(dets, config=cfg)
    assert res.site_count == 25
    assert np.all(res.coordination_numbers == 6)
    assert res.psi6_modulus_of_mean == pytest.approx(1.0, abs=1.0e-10)
    assert res.pair_correlation is not None
    assert np.allclose(np.diff(res.pair_correlation.r_edges_m), 5.0e-9)


def test_direct_texture_result_v1_acceptance_in_lattice() -> None:
    from fullmag.analysis.textures.models import (
        TextureDetectionV1,
        TextureFrameResultV1,
        TextureResultV1,
        TextureSourceV1,
        TextureSupportV1,
    )

    a0 = 50.0e-9
    pts, period = _make_triangular_lattice(4, 4, a0)
    dets_f0 = tuple(
        TextureDetectionV1(
            detection_id=f"d0_{k}",
            frame_id="frm_0",
            object_id="film",
            texture_class="neel_skyrmion",
            center_m=(float(p[0]), float(p[1])),
            q_local=-1.0,
            polarity=-1,
        )
        for k, p in enumerate(pts)
    )
    dets_f1 = tuple(
        TextureDetectionV1(
            detection_id=f"d1_{k}",
            frame_id="frm_1",
            object_id="film",
            texture_class="neel_skyrmion",
            center_m=(float(p[0] + 5.0e-9), float(p[1])),
            q_local=-1.0,
            polarity=-1,
        )
        for k, p in enumerate(pts)
    )
    sup = TextureSupportV1(
        support_id="sup_pbc",
        object_id="film",
        periodic_axes=(True, True),
        period_vectors_uv_m=(
            (float(period[0, 0]), float(period[0, 1])),
            (float(period[1, 0]), float(period[1, 1])),
        ),
    )
    fs0 = TextureFrameResultV1(
        frame_id="frm_0",
        sequence=0,
        time_s=0.0,
        time_kind="physical_s",
        object_id="film",
        scene_class="localized_textures",
        q_total=-16.0,
        q_assigned=-16.0,
        q_unassigned_residual=0.0,
        total_area_m2=1.0e-12,
        assigned_area_m2=1.0e-12,
        unassigned_area_m2=0.0,
        detections=(),
    )
    fs1 = TextureFrameResultV1(
        frame_id="frm_1",
        sequence=1,
        time_s=1.0e-9,
        time_kind="physical_s",
        object_id="film",
        scene_class="localized_textures",
        q_total=-16.0,
        q_assigned=-16.0,
        q_unassigned_residual=0.0,
        total_area_m2=1.0e-12,
        assigned_area_m2=1.0e-12,
        unassigned_area_m2=0.0,
        detections=(),
    )
    tex_res = TextureResultV1(
        analysis_id="ana_lat",
        source=TextureSourceV1(source_id="src_lat"),
        support=sup,
        frame_summaries=(fs0, fs1),
        detections=dets_f0 + dets_f1,
    )

    lat0 = analyze_lattice(tex_res)
    assert lat0.site_count == 16
    assert np.all(lat0.coordination_numbers == 6)
    assert lat0.psi6_modulus_of_mean == pytest.approx(1.0, abs=1.0e-10)

    lat1 = analyze_lattice(tex_res, frame_index=1)
    assert lat1.site_count == 16
    assert np.allclose(lat1.positions_m[:, 0], lat0.positions_m[:, 0] + 5.0e-9)


