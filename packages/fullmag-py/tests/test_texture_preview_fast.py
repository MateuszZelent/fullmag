"""Independent numerical checks for the tiled FDM preview."""
from itertools import permutations, product

import numpy as np
import pytest

from fixtures.magnetic_textures.generate import make_multi_skyrmion_plane
from fullmag.analysis.textures import TextureConfigV1, open_texture_source
from fullmag.analysis.textures.detectors import detect_textures
from fullmag.analysis.textures.preview import _charge, _local_components, detect_textures_preview
from fullmag.analysis.textures.topology import compute_oriented_charge


def test_scalar_triple_and_shared_edge_match_numpy_cross():
    rng = np.random.default_rng(411)
    a, b, c = rng.normal(size=(3, 37, 29, 3))
    a, b, c = (v / np.linalg.norm(v, axis=-1, keepdims=True) for v in (a, b, c))
    ab = np.einsum("...i,...i->...", a, b)
    bc = np.einsum("...i,...i->...", b, c)
    ca = np.einsum("...i,...i->...", c, a)
    ref = np.arctan2(np.einsum("...i,...i->...", a, np.cross(b, c)), 1 + ab + bc + ca) / (2*np.pi)
    expected_valid = (ab > 0) & (bc > 0) & (ca > 0)
    for kwargs in ({}, {"ab": ab}, {"ca": ca}, {"ab": ab, "ca": ca}):
        charge, valid = _charge(a, b, c, **kwargs)
        np.testing.assert_allclose(charge, ref, rtol=2e-13, atol=2e-15)
        np.testing.assert_array_equal(valid, expected_valid)


def test_basis_projection_checks_signed_permutations_and_oblique_axes():
    rng = np.random.default_rng(872)
    vectors = rng.normal(size=(13, 17, 3))
    bases = [np.eye(3)[list(p)] * np.asarray(signs)[:, None]
             for p in permutations(range(3)) for signs in product((-1, 1), repeat=3)]
    bases.append(np.linalg.qr(rng.normal(size=(3, 3)))[0])
    almost = np.eye(3)
    almost[0, 1] = 1e-12
    bases.append(almost)
    for axes in bases:
        np.testing.assert_allclose(_local_components(vectors, axes),
                                   np.einsum("...j,ij->...i", vectors, axes), rtol=1e-14, atol=1e-15)


@pytest.mark.parametrize("plane", ["xy", "xz", "yz"])
@pytest.mark.parametrize("sign", [-1, 1])
def test_anisotropic_masked_preview_matches_independent_triangles_and_full_detector(plane, sign):
    nu, nv, du, dv = 104, 85, .8e-9, 1.3e-9
    centers = [(23.7e-9, 42.2e-9), (57.4e-9, 66.1e-9)]
    m = sign * make_multi_skyrmion_plane(centers, nu=nu, nv=nv, du=du, dv=dv,
                                       radius_m=7e-9, wall_width_m=2.5e-9, plane=plane)
    active = np.ones((nv, nu), bool)
    active[:3, :4] = False
    frame = next(iter(open_texture_source(m, cell_size_m=(du, dv, du), plane=plane, active_mask=active)))
    cfg = TextureConfigV1(texture_family="skyrmion")
    result = detect_textures_preview(frame, config=cfg)
    full = detect_textures(frame, config=cfg)
    assert len(result.detections) == len(full.detections) == 2

    jj, ii = np.nonzero(active[:-1, :-1] & active[:-1, 1:] & active[1:, 1:] & active[1:, :-1])
    a = jj * nu + ii
    triangles = np.concatenate((np.column_stack((a, a + 1, a + nu + 1)),
                                np.column_stack((a, a + nu + 1, a + nu))))
    exact = compute_oriented_charge(m.reshape(-1, 3), triangles, active_vertex_mask=active.ravel())
    assert result.q_total == pytest.approx(exact.charge, abs=1e-11)
    assert result.q_total == pytest.approx(full.q_total, abs=1e-11)
    for detection in result.detections:
        match = min(full.detections, key=lambda d: np.linalg.norm(np.subtract(d.center_m, detection.center_m)))
        assert np.linalg.norm(np.subtract(match.center_m, detection.center_m)) < .1e-9
        assert detection.q_local == pytest.approx(match.q_local, abs=.01)


def test_unresolved_edge_across_tile_boundary_is_rejected_only_when_owned():
    from dataclasses import replace
    from fullmag.analysis.textures.preview import PreviewUnavailable

    m = np.zeros((70, 19, 3))
    m[..., 2] = 1.
    m[32, 9] = [1., 0., 0.]
    frame = next(iter(open_texture_source(m, cell_size_m=(1e-9,)*3)))
    cfg = TextureConfigV1(texture_family="skyrmion")
    with pytest.raises(PreviewUnavailable, match="under-resolved"):
        detect_textures_preview(frame, config=cfg)
    active = np.ones(m.shape[:2], dtype=bool)
    active[32, 9] = False
    masked = replace(frame, support=replace(frame.support, active_mask=active))
    assert detect_textures_preview(masked, config=cfg).detections == ()


def test_boundary_and_holes_match_scipy_for_masks_and_diagonal_contacts():
    from scipy import ndimage
    from fullmag.analysis.textures.preview import _active_boundary, _has_holes

    rng = np.random.default_rng(1081)
    masks = [np.zeros((3, 3), dtype=bool), np.ones((3, 3), dtype=bool)]
    ring = np.ones((9, 9), dtype=bool)
    ring[2:7, 2:7] = False
    masks.extend([ring, ~ring])
    diagonal = np.eye(5, dtype=bool)
    masks.extend([diagonal, ~diagonal])
    for shape in ((3, 13), (13, 3), (29, 37)):
        for probability in (.05, .25, .5, .75, .95):
            masks.extend(rng.random(shape) < probability for _ in range(10))
    for mask in masks:
        np.testing.assert_array_equal(_active_boundary(mask), mask & ~ndimage.binary_erosion(mask))
        assert _has_holes(mask) == bool(np.any(ndimage.binary_fill_holes(mask) & ~mask))
