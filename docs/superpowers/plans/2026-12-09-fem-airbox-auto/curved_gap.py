#!/usr/bin/env python3
"""Analytic curved-shell air-gap and P1/P2-potential interpolation benchmark.

Python 3 + NumPy only. Internal coordinates are SI metres; displayed geometry
is nm. Magnetic scalar potential is A, magnetization/field are A/m, and B is T.
"""
from dataclasses import dataclass
from itertools import combinations, permutations
import math
import numpy as np
from numpy.polynomial.legendre import leggauss

NM = 1.0e-9
M0 = 8.0e5  # A/m; prescribed uniform magnetization in each shell
N_AIR = 4
N_FERRO = 3
ARROW_FRACTION = 20.0
H_ATOL = 1.0e3       # A/m; proposed initial field tolerance scale
H_RTOL = 0.02
INTERPOLATION_BUDGET = 0.50
QUADRATURE_ATOL = 0.1  # A/m for max-tetra RMS indicator, order 4 vs 8

# Prescribed magnetization; these field samples do not include an exchange term.
C_LEFT = np.array([0.0, 0.0, 0.0])
C_RIGHT = np.array([38.0 * NM, 0.0, 0.0])
R_LEFT, R_RIGHT = 20.0 * NM, 15.0 * NM
T_LEFT, T_RIGHT = 2.0 * NM, 1.5 * NM
A_LEFT, A_RIGHT = R_LEFT - T_LEFT, R_RIGHT - T_RIGHT
E_LEFT = np.array([0.0, 0.45 * NM, 0.20 * NM])
E_RIGHT = np.array([0.0, -0.35 * NM, 0.15 * NM])

@dataclass(frozen=True)
class Sphere:
    center: np.ndarray
    radius: float
    magnetization: np.ndarray


def sphere_potential(sphere, points):
    """Potential of a uniformly magnetized sphere; H=-grad(phi)."""
    r = np.asarray(points, dtype=float) - sphere.center
    rn = np.linalg.norm(r, axis=-1)
    mdotr = np.sum(r * sphere.magnetization, axis=-1)
    inside = rn < sphere.radius
    out = np.empty_like(rn)
    out[inside] = mdotr[inside] / 3.0
    out[~inside] = sphere.radius**3 * mdotr[~inside] / (3.0 * rn[~inside]**3)
    return out


def sphere_field(sphere, points):
    """Analytic H=-grad(phi), including the uniform sphere interior value."""
    r = np.asarray(points, dtype=float) - sphere.center
    rn = np.linalg.norm(r, axis=-1)
    mdotr = np.sum(r * sphere.magnetization, axis=-1)
    inside = rn < sphere.radius
    out = np.empty_like(r)
    out[inside] = -sphere.magnetization / 3.0
    ro, rno, mdotro = r[~inside], rn[~inside], mdotr[~inside]
    out[~inside] = sphere.radius**3 / 3.0 * (
        3.0 * mdotro[:, None] * ro / rno[:, None]**5
        - sphere.magnetization / rno[:, None]**3
    )
    return out


def spheres_for_state(state):
    if state == "M||x":
        ml = mr = np.array([M0, 0.0, 0.0])
    elif state == "M||y":
        ml = mr = np.array([0.0, M0, 0.0])
    elif state == "H=0":
        ml = mr = np.zeros(3)
    else:
        raise ValueError(state)
    return (Sphere(C_LEFT, R_LEFT, ml), Sphere(C_LEFT + E_LEFT, A_LEFT, ml),
            Sphere(C_RIGHT, R_RIGHT, mr), Sphere(C_RIGHT + E_RIGHT, A_RIGHT, mr))


def air_potential(points, spheres):
    # Each material shell is exactly outer sphere minus its hollow inner ball.
    return (sphere_potential(spheres[0], points) - sphere_potential(spheres[1], points)
            + sphere_potential(spheres[2], points) - sphere_potential(spheres[3], points))


def air_field(points, spheres):
    return (sphere_field(spheres[0], points) - sphere_field(spheres[1], points)
            + sphere_field(spheres[2], points) - sphere_field(spheres[3], points))


def gap_at_y(y):
    """Horizontal x-width at (y,z=0), retained only to locate the cell center."""
    left_face = math.sqrt(R_LEFT**2 - y**2)
    right_face = C_RIGHT[0] - math.sqrt(R_RIGHT**2 - y**2)
    return right_face - left_face, 0.5 * (left_face + right_face)


def selected_opposite_clearances(y):
    """Two point-to-opposite-ball clearances; each connecting segment is in air."""
    x_left = math.sqrt(R_LEFT**2 - y**2)
    x_right = C_RIGHT[0] - math.sqrt(R_RIGHT**2 - y**2)
    p_left = np.array([x_left, y, 0.0])
    p_right = np.array([x_right, y, 0.0])
    d_left_to_right = float(np.linalg.norm(p_left-C_RIGHT) - R_RIGHT)
    d_right_to_left = float(np.linalg.norm(p_right-C_LEFT) - R_LEFT)

    # The nearest point on a ball is radial. Certify the open segment from each
    # selected surface point to the opposite ball's nearest surface point.
    q_right = C_RIGHT + R_RIGHT*(p_left-C_RIGHT)/np.linalg.norm(p_left-C_RIGHT)
    q_left = C_LEFT + R_LEFT*(p_right-C_LEFT)/np.linalg.norm(p_right-C_LEFT)
    def segment_min_distance(point, start, end):
        d = end-start
        u = np.clip(np.dot(point-start, d)/np.dot(d, d), 0.0, 1.0)
        return float(np.linalg.norm(start+u*d-point))
    tol = 1e-12*NM
    assert abs(np.linalg.norm(p_left-C_LEFT)-R_LEFT) <= tol
    assert abs(np.linalg.norm(p_right-C_RIGHT)-R_RIGHT) <= tol
    assert d_left_to_right > 0.0 and d_right_to_left > 0.0
    assert abs(np.linalg.norm(q_right-C_RIGHT)-R_RIGHT) <= tol
    assert abs(np.linalg.norm(q_left-C_LEFT)-R_LEFT) <= tol
    assert p_left[0] < p_right[0] and q_right[0] < C_RIGHT[0] and q_left[0] > C_LEFT[0]
    assert segment_min_distance(C_LEFT, p_left, q_right) >= R_LEFT-tol
    assert segment_min_distance(C_RIGHT, p_left, q_right) >= R_RIGHT-tol
    assert segment_min_distance(C_LEFT, q_left, p_right) >= R_LEFT-tol
    assert segment_min_distance(C_RIGHT, q_left, p_right) >= R_RIGHT-tol
    # These are two conservative one-sided normal clearances, not asserted to
    # be the exact common-normal distance between the curved surfaces.
    return d_left_to_right, d_right_to_left, min(d_left_to_right, d_right_to_left)


def box_distance(point, lo, hi):
    d = np.maximum(np.maximum(lo - point, point - hi), 0.0)
    return float(np.linalg.norm(d))


def certify_air_gap_cell(center, h):
    """Certify the complete cube is in the facing gap and outside both balls."""
    lo, hi = center - 0.5*h, center + 0.5*h
    clearances = (box_distance(C_LEFT, lo, hi) - R_LEFT,
                  box_distance(C_RIGHT, lo, hi) - R_RIGHT)
    yz_lo, yz_hi = lo[1:], hi[1:]
    rho_min = np.linalg.norm(np.maximum(np.maximum(-yz_hi, yz_lo), 0.0))
    rho_max = np.linalg.norm(np.maximum(np.abs(yz_lo), np.abs(yz_hi)))
    if rho_max >= min(R_LEFT, R_RIGHT):
        raise AssertionError("cell leaves common facing-sphere projection")
    left_max = math.sqrt(R_LEFT**2 - rho_min**2)
    right_min = C_RIGHT[0] - math.sqrt(R_RIGHT**2 - rho_min**2)
    in_gap = lo[0] > left_max and hi[0] < right_min
    clearance = min(clearances)
    if clearance <= 0.0 or not in_gap:
        raise AssertionError(f"cell crosses/leaves air gap at h={h/NM:.6g} nm")
    return clearance


def tetrahedron_quadrature(order):
    """Normalized volume-average Gauss rule in tetrahedron barycentrics."""
    roots, weights = leggauss(order)
    unit, unit_weights = (roots + 1.0) / 2.0, weights / 2.0
    a, b, c = np.meshgrid(unit, unit, unit, indexing="ij")
    bary = np.stack(((1-a)*(1-b)*(1-c), a, (1-a)*b, (1-a)*(1-b)*c), axis=-1)
    tensor = (unit_weights[:, None, None] * unit_weights[None, :, None]
              * unit_weights[None, None, :])
    volume_weights = (6.0 * tensor * (1-a)**2 * (1-b)).ravel()
    bary = bary.reshape(-1, 4)
    np.testing.assert_allclose(volume_weights.sum(), 1.0, rtol=0, atol=2e-14)
    return bary, volume_weights


def cube_six_tetrahedra(center, h):
    """Six conforming tetrahedra sharing the cube body diagonal 000--111."""
    lo = center - 0.5*h
    eye = np.eye(3)
    for axes in permutations(range(3)):
        lattice = [np.zeros(3)]
        vertex = np.zeros(3)
        for axis in axes:
            vertex = vertex + eye[axis]
            lattice.append(vertex.copy())
        yield lo + h*np.asarray(lattice)


def potential_gradient(vertices, bary, potential_at, order):
    """Nodal P1/P2 scalar interpolation gradient on one tetrahedron.

    Coordinates in vertices are already SI metres, so gradients are directly
    A/m. P2 uses four vertex nodes and all six edge-midpoint nodes.
    """
    phi_v = potential_at(vertices)
    edges = vertices[1:] - vertices[0]
    if order == 1:
        h_p1 = -np.linalg.solve(edges, phi_v[1:] - phi_v[0])
        return np.broadcast_to(h_p1, (len(bary), 3)).copy()
    if order != 2:
        raise ValueError("potential order must be 1 or 2")

    gradients = np.empty((4, 3))
    gradients[1:] = np.linalg.inv(edges).T
    gradients[0] = -gradients[1:].sum(axis=0)
    origin = phi_v[0]
    grad_phi = ((4.0*bary - 1.0) * (phi_v - origin)) @ gradients
    pairs = list(combinations(range(4), 2))
    midpoints = np.array([(vertices[i] + vertices[j]) / 2.0 for i, j in pairs])
    phi_edges = potential_at(midpoints) - origin
    for (i, j), value in zip(pairs, phi_edges):
        grad_phi += 4.0*value*(bary[:, i, None]*gradients[j]
                               + bary[:, j, None]*gradients[i])
    return -grad_phi


def potential_indicator(center, h, spheres, order, bary4, weights4, bary8, weights8):
    """Maximum over 6 tets of RMS |H_ref - (-grad(I_order phi))|."""
    eta4, eta8, href8 = [], [], []
    potential_at = lambda points: air_potential(points, spheres)
    for vertices in cube_six_tetrahedra(center, h):
        per_order = []
        for bary, weights in ((bary4, weights4), (bary8, weights8)):
            h_interp = potential_gradient(vertices, bary, potential_at, order)
            points = bary @ vertices
            href = air_field(points, spheres)
            squared = np.sum((href - h_interp)**2, axis=1)
            href_squared = np.sum(href**2, axis=1)
            per_order.append(math.sqrt(float(weights @ squared)))
            if len(per_order) == 2:
                href8.append(math.sqrt(float(weights @ href_squared)))
        eta4.append(per_order[0])
        eta8.append(per_order[1])
    return {
        "eta4": max(eta4),
        "eta8": max(eta8),
        "eta8_volume_rms": math.sqrt(float(np.mean(np.square(eta8)))),
        "href_rms": math.sqrt(float(np.mean(np.square(href8)))),
        "quad_delta": max(abs(a-b) for a, b in zip(eta4, eta8)),
    }


def verify_p2_quadratic_reproduction(bary):
    """P2 must exactly recover the gradient of a quadratic potential."""
    h = 0.8*NM
    center = np.zeros(3)
    field_scale = 1.0e5
    def phi_quadratic(points):
        u = points / NM
        return NM*field_scale*(3.0 + u[:, 0]*u[:, 1] + u[:, 1]*u[:, 2] + u[:, 2]**2)
    max_error = 0.0
    for vertices in cube_six_tetrahedra(center, h):
        points = bary @ vertices
        estimated = potential_gradient(vertices, bary, phi_quadratic, 2)
        u = points / NM
        exact = -field_scale*np.column_stack((u[:, 1], u[:, 0]+u[:, 2], u[:, 1]+2.0*u[:, 2]))
        max_error = max(max_error, float(np.max(np.linalg.norm(estimated-exact, axis=1))))
    assert max_error < 1.0e-7, max_error
    print(f"P2 quadratic reproduction: max |H_P2-H_exact|={max_error:.3e} A/m over 6 tets.")
    return max_error

def curvature_chord_limit(radius, arrow):
    """Largest chord whose sagitta on a circle of radius R is <= arrow."""
    if arrow <= 0.0 or radius <= 0.0:
        return math.inf
    if arrow >= radius:
        return 2.0 * radius
    return 2.0 * math.sqrt(2.0*radius*arrow - arrow**2)


def geometry_limits(y):
    gap_x, _ = gap_at_y(y)
    d_left_to_right, d_right_to_left, gap_conservative = selected_opposite_clearances(y)
    t_left_min, t_right_min = T_LEFT - np.linalg.norm(E_LEFT), T_RIGHT - np.linalg.norm(E_RIGHT)
    delta_left = min(t_left_min, gap_conservative) / ARROW_FRACTION
    delta_right = min(t_right_min, gap_conservative) / ARROW_FRACTION
    # The air-gap faces are the two outer spheres. Each uses its local arrow.
    h_curve_air = min(curvature_chord_limit(R_LEFT, delta_left),
                      curvature_chord_limit(R_RIGHT, delta_right))
    h_air_gap = gap_conservative / N_AIR
    h_air = min(h_curve_air, h_air_gap)
    h_curve_left = min(curvature_chord_limit(R_LEFT, delta_left),
                       curvature_chord_limit(A_LEFT, delta_left))
    h_curve_right = min(curvature_chord_limit(R_RIGHT, delta_right),
                        curvature_chord_limit(A_RIGHT, delta_right))
    h_left_thickness = t_left_min / N_FERRO
    h_right_thickness = t_right_min / N_FERRO
    return {
        "gap_x": gap_x, "gap": gap_conservative,
        "d_left_to_right": d_left_to_right, "d_right_to_left": d_right_to_left,
        "delta_left": delta_left, "delta_right": delta_right,
        "h_curve_air": h_curve_air, "h_gap": h_air_gap, "h_air": h_air,
        "t_left_min": t_left_min, "t_right_min": t_right_min,
        "h_curve_left": h_curve_left, "h_curve_right": h_curve_right,
        "h_left": min(h_left_thickness, h_curve_left),
        "h_right": min(h_right_thickness, h_curve_right),
        "h_left_thickness": h_left_thickness, "h_right_thickness": h_right_thickness,
    }


def field_limited_choice(center, h_geometry, spheres, order, bary4, weights4, bary8, weights8):
    """Choose coarsest tested dyadic h<=geometry bound passing the field budget."""
    h = h_geometry
    history = []
    for _ in range(12):
        certify_air_gap_cell(center, h)
        stats = potential_indicator(center, h, spheres, order, bary4, weights4, bary8, weights8)
        budget = INTERPOLATION_BUDGET * (H_ATOL + H_RTOL*stats["href_rms"])
        history.append((h, stats, budget))
        if stats["eta8"] <= budget:
            if len(history) > 1:
                assert history[-2][1]["eta8"] > history[-2][2]
            return history[-1][0], history[-1], history
        h *= 0.5
    raise AssertionError("field tolerance not reached within 12 dyadic refinements")


def finite_difference_check(point, spheres, steps):
    exact = air_field(point[None, :], spheres)[0]
    errors = []
    for step in steps:
        fd = np.zeros(3)
        for axis in range(3):
            delta = np.zeros(3)
            delta[axis] = step
            plus = air_potential((point + delta)[None, :], spheres)[0]
            minus = air_potential((point - delta)[None, :], spheres)[0]
            fd[axis] = -(plus-minus)/(2.0*step)
        errors.append(float(np.linalg.norm(fd-exact)/max(np.linalg.norm(exact), 1.0)))
    return errors


def print_geometry():
    e_l, e_r = np.linalg.norm(E_LEFT), np.linalg.norm(E_RIGHT)
    assert e_l < T_LEFT and e_r < T_RIGHT
    assert np.linalg.norm(C_RIGHT-C_LEFT) > R_LEFT+R_RIGHT
    print("GEOMETRY: shell = uniform-M outer sphere minus hollow inner sphere; air in cavities/gap")
    print("name   R_outer[nm]  t_nom[nm]  |e|[nm]  radial t_min..max[nm]  k_outer/inner[m^-1]")
    for name, radius, thickness, e in (("left", R_LEFT, T_LEFT, e_l),
                                        ("right", R_RIGHT, T_RIGHT, e_r)):
        print(f"{name:5s} {radius/NM:11.3f} {thickness/NM:10.3f} {e/NM:8.3f} "
              f"{(thickness-e)/NM:8.3f}..{(thickness+e)/NM:6.3f} "
              f"{1/radius:9.3e}/{1/(radius-thickness):9.3e}")
    print("inner-center offsets [nm]: left (0,+0.45,+0.20); right (0,-0.35,+0.15)")
    print("M states: both shells +8.0e5 A/m along x or y; H=0 control sets M=0.")
    print("site       x_gap[nm] pL->right[nm] pR->left[nm] w_cons[nm] face_normal_tilts[deg]")
    for label, y in (("axis", 0.0), ("off-axis", 8.0*NM)):
        gap_x, _ = gap_at_y(y)
        d_lr, d_rl, w_cons = selected_opposite_clearances(y)
        tilt_l = math.degrees(math.asin(y/R_LEFT))
        tilt_r = math.degrees(math.asin(y/R_RIGHT))
        print(f"{label:10s} {gap_x/NM:8.4f} {d_lr/NM:12.4f} {d_rl/NM:12.4f} "
              f"{w_cons/NM:10.4f} {tilt_l:8.3f}/{tilt_r:8.3f}")


def print_geometry_size_limits():
    print("\nGEOMETRY-ONLY SIZE LIMITS (Na=4, Nf=3, delta=min(local t,w)/20)")
    print("site       w_cons[nm] deltaL/R[nm] hcurve_air[nm] w_cons/Na[nm] h_air[nm] "
          "tLmin/Nf hL[nm] tRmin/Nf hR[nm]")
    limits_by_site = {}
    for label, y in (("axis", 0.0), ("off-axis", 8.0*NM)):
        g = geometry_limits(y)
        limits_by_site[label] = g
        print(f"{label:10s} {g['gap']/NM:7.3f} "
              f"{g['delta_left']/NM:5.3f}/{g['delta_right']/NM:5.3f} "
              f"{g['h_curve_air']/NM:13.3f} {g['h_gap']/NM:8.3f} {g['h_air']/NM:8.3f} "
              f"{g['h_left_thickness']/NM:8.3f} {g['h_left']/NM:6.3f} "
              f"{g['h_right_thickness']/NM:8.3f} {g['h_right']/NM:6.3f}")
    print("Here h_air is limited by the conservative opposite-surface clearance; layers use global t minima.")
    print("t_min values are global shell minima, not local thicknesses at y=8 nm.")
    print("pL/pR are facing-side points; both point-to-opposite-ball normal segments are certified in air.")
    print("The curved-gap measure is not claimed to be an exact shared-normal distance.")
    return limits_by_site


def print_potential_order_selection(limits_by_site, order):
    bary4, weights4 = tetrahedron_quadrature(4)
    bary8, weights8 = tetrahedron_quadrature(8)
    print(f"\nP{order} POTENTIAL INDICATOR: H_P{order}=-grad(I{order} phi), max tetra RMS over 6 tets")
    print("volume quadrature order 4 vs 8; local budget=0.5*(1000+0.02*RMS(|H_ref|)) A/m")
    print("site       state h_geom[nm] eta4 eta8 Href_RMS budget pass@geom h_final[nm] eta8@final winner")
    comparisons = []
    max_quad_delta = 0.0
    for label, y in (("axis", 0.0), ("off-axis", 8.0*NM)):
        _, xmid = gap_at_y(y)
        center = np.array([xmid, y, 0.0])
        h_geom = limits_by_site[label]["h_air"]
        certify_air_gap_cell(center, h_geom)
        for state in ("H=0", "M||x", "M||y"):
            spheres = spheres_for_state(state)
            final_h, final_record, history = field_limited_choice(
                center, h_geom, spheres, order, bary4, weights4, bary8, weights8
            )
            geom_record = history[0][1]
            budget = history[0][2]
            pass_geometry = geom_record["eta8"] <= budget
            max_quad_delta = max(max_quad_delta, geom_record["quad_delta"],
                                 final_record[1]["quad_delta"])
            winner = "geometria" if len(history) == 1 else "pole"
            print(f"{label:10s} {state:5s} {h_geom/NM:11.4f} "
                  f"{geom_record['eta4']:8.2f} {geom_record['eta8']:8.2f} "
                  f"{geom_record['href_rms']:9.1f} {budget:9.2f} {str(pass_geometry):>9s} "
                  f"{final_h/NM:11.5f} {final_record[1]['eta8']:10.2f} {winner}")
            comparisons.append((state, label, geom_record, final_record[1], budget,
                                len(history), pass_geometry, final_h))
    print(f"max |eta4-eta8|={max_quad_delta:.3e} A/m; acceptance <= {QUADRATURE_ATOL:g} A/m")
    assert max_quad_delta <= QUADRATURE_ATOL
    assert all(row[3]["eta8"] <= row[4] for row in comparisons)
    return comparisons

def print_sign_check():
    steps = np.array([0.2, 0.1, 0.05, 0.025, 0.0125, 0.00625]) * NM
    max_error = 0.0
    for y in (0.0, 8.0*NM):
        _, xmid = gap_at_y(y)
        point = np.array([xmid, y, 0.0])
        for state in ("M||x", "M||y"):
            errors = finite_difference_check(point, spheres_for_state(state), steps)
            assert all(b < a for a, b in zip(errors, errors[1:])), (y, state, errors)
            max_error = max(max_error, errors[-1])
    print(f"SIGN CHECK: central-difference -grad(phi), 0.00625 nm step; "
          f"max relative error={max_error:.3e}; error decreases at every halving.")
    assert max_error < 2.0e-6


def main():
    print_geometry()
    limits = print_geometry_size_limits()
    bary_test, _ = tetrahedron_quadrature(8)
    verify_p2_quadratic_reproduction(bary_test)
    p1_results = print_potential_order_selection(limits, 1)
    p2_results = print_potential_order_selection(limits, 2)
    print("Repo open-Poisson selector uses P2 for all-tet meshes without periodic/tie reduction; this sample matches that branch.")
    print_sign_check()
    print("PASS: inner spheres contained, outer shells disjoint, all sampled P1/P2 cubes stay in air.")
    print("LIMIT: prescribed-M free-space benchmark; sub-nm selected h is only numerical. No exchange/atomistic validation, FEM solve, or airbox-boundary/runtime qualification.")


if __name__ == "__main__":
    main()
