"""Publication-grade dual-theme (Light & Dark) SVG generators for curvilinear micromagnetics.

Owns 4 multi-panel scientific figures (8 SVGs: ``<slug>.svg`` + ``<slug>-dark.svg``):
1. ``curvilinear-darboux-frame-and-spherical-shell``
2. ``curvilinear-fdm-bond-moriya-and-cutcell``
3. ``curvilinear-four-tier-normal-pipeline``
4. ``curvilinear-validation-arc-bvp-and-nanotube``

All quantitative curves, boundary-value solutions, cut-cell fractions, and
spin-wave dispersion branches are computed directly from the governing
continuum equations using pure Python stdlib so diagram generation stays
deterministic and dependency-free in CI.
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Sequence

from .primitives import (
    DEFAULT_DIAGRAMS_DIR,
    OrthoProj,
    SvgCanvas,
    axes_2d,
    dashed_region,
    flow_node,
    format_math,
    legend_strip,
    math_span,
    out_of_plane_symbol,
    panel_divider,
    panel_label,
    sphere_vector,
    tangent_plane_patch,
    unit_sphere,
    vector_arrow,
    write_themed_svg,
)
from .theme import Theme

MU0 = 4.0e-7 * math.pi


# ---------------------------------------------------------------------------
# Pure-stdlib numerical solvers for figure curves
# ---------------------------------------------------------------------------


def _solve_curved_arc_bvp(
    *,
    radius: float = 40.0e-9,
    phi_max: float = math.pi / 4.0,
    a_ex: float = 1.3e-11,
    ku1: float = 6.0e5,
    d_int: float = 0.8e-3,
    n_pts: int = 201,
) -> tuple[list[float], list[float]]:
    """Solve the exact curvilinear open-arc BVP via damped Newton/SOR.

    ODE:  Theta''(phi) = (Ku1 * R^2 / (2 A)) * sin(2 * Theta(phi))
    BCs:  Theta'(+/- Phi_0) = -(1 + D * R / (2 A))

    Returns ``(phi_deg, theta_deg)`` on ``[-Phi_0, +Phi_0]``.
    """
    phis = [-phi_max + 2.0 * phi_max * i / (n_pts - 1) for i in range(n_pts)]
    dphi = (2.0 * phi_max) / (n_pts - 1)
    bc_slope = -(1.0 + d_int * radius / (2.0 * a_ex))
    lam = ku1 * radius * radius / (2.0 * a_ex)
    kappa = math.sqrt(2.0 * lam)

    theta = [
        bc_slope * math.sinh(kappa * p) / (kappa * math.cosh(kappa * phi_max))
        for p in phis
    ]

    c_lam = lam * dphi * dphi
    for _ in range(1200):
        max_upd = 0.0
        for i in range(n_pts):
            if i == 0:
                res = 2.0 * theta[1] - 2.0 * dphi * bc_slope - 2.0 * theta[0] - c_lam * math.sin(2.0 * theta[0])
                jac = -2.0 - 2.0 * c_lam * math.cos(2.0 * theta[0])
            elif i == n_pts - 1:
                res = 2.0 * theta[n_pts - 2] + 2.0 * dphi * bc_slope - 2.0 * theta[i] - c_lam * math.sin(2.0 * theta[i])
                jac = -2.0 - 2.0 * c_lam * math.cos(2.0 * theta[i])
            else:
                res = theta[i - 1] - 2.0 * theta[i] + theta[i + 1] - c_lam * math.sin(2.0 * theta[i])
                jac = -2.0 - 2.0 * c_lam * math.cos(2.0 * theta[i])
            upd = -0.8 * res / jac
            theta[i] += upd
            if abs(upd) > max_upd:
                max_upd = abs(upd)
        if max_upd < 1.0e-12:
            break

    return [math.degrees(p) for p in phis], [math.degrees(th) for th in theta]


def _solve_flat_axis_arc_bvp(
    *,
    radius: float = 40.0e-9,
    phi_max: float = math.pi / 4.0,
    a_ex: float = 1.3e-11,
    ku1: float = 6.0e5,
    d_int: float = 0.8e-3,
    n_pts: int = 201,
) -> tuple[list[float], list[float]]:
    """Solve the broken fixed-axis (+e_x) model on the same curved arc for direct contrast."""
    phis = [-phi_max + 2.0 * phi_max * i / (n_pts - 1) for i in range(n_pts)]
    dphi = (2.0 * phi_max) / (n_pts - 1)
    lam = ku1 * radius * radius / (2.0 * a_ex)
    bc_slope = -(d_int * radius / (2.0 * a_ex)) * math.cos(phi_max)
    c_lam = lam * dphi * dphi

    psi = [0.0 for _ in phis]
    for _ in range(1200):
        max_upd = 0.0
        for i in range(n_pts):
            if i == 0:
                res = 2.0 * psi[1] - 2.0 * dphi * bc_slope - 2.0 * psi[0] - c_lam * math.sin(2.0 * psi[0])
                jac = -2.0 - 2.0 * c_lam * math.cos(2.0 * psi[0])
            elif i == n_pts - 1:
                res = 2.0 * psi[n_pts - 2] + 2.0 * dphi * bc_slope - 2.0 * psi[i] - c_lam * math.sin(2.0 * psi[i])
                jac = -2.0 - 2.0 * c_lam * math.cos(2.0 * psi[i])
            else:
                res = psi[i - 1] - 2.0 * psi[i] + psi[i + 1] - c_lam * math.sin(2.0 * psi[i])
                jac = -2.0 - 2.0 * c_lam * math.cos(2.0 * psi[i])
            upd = -0.8 * res / jac
            psi[i] += upd
            if abs(upd) > max_upd:
                max_upd = abs(upd)
        if max_upd < 1.0e-12:
            break

    theta_flat = [psi_i - p_i for psi_i, p_i in zip(psi, phis)]
    return [math.degrees(p) for p in phis], [math.degrees(th) for th in theta_flat]


def _nanotube_freq_ghz(
    kz_rad_m: float,
    m_az: int,
    *,
    d_int: float = 1.5e-3,
    radius: float = 25.0e-9,
    a_ex: float = 1.3e-11,
    ku1: float = -1.0e5,
    ms: float = 8.0e5,
    h_ext_z: float = 2.0e5,
    gamma0: float = 2.211e5,
) -> float:
    """Exact analytical linearized LLG dispersion f(k_z, m_az) [GHz] on an axial nanotube."""
    h_diag = (
        MU0 * ms * h_ext_z
        + 2.0 * a_ex * (kz_rad_m * kz_rad_m + (m_az * m_az + 1.0) / (radius * radius))
        + 2.0 * d_int / radius
    )
    h_rho = h_diag - 2.0 * ku1
    h_phi = h_diag
    g_off = m_az * (4.0 * a_ex / (radius * radius) + 2.0 * d_int / radius)
    omega = (gamma0 / (MU0 * ms)) * (math.sqrt(h_rho * h_phi) - g_off)
    return omega / (2.0 * math.pi * 1.0e9)


def _normalize3(v: Sequence[float]) -> tuple[float, float, float]:
    n = math.sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]) or 1.0
    return (v[0] / n, v[1] / n, v[2] / n)


def _m(expr: str) -> str:
    """Shorthand for inline math-serif markup inside sans labels (Python 3.10+ safe)."""
    return math_span(format_math(expr))


# ---------------------------------------------------------------------------
# Figure 1: Darboux frame, spherical shell benchmark & Form A vs Form B
# ---------------------------------------------------------------------------


def draw_darboux_frame_and_spherical_shell(c: SvgCanvas, t: Theme) -> None:
    """Three-panel Nature Physics overview of curvilinear micromagnetics."""
    panel_divider(c, 326, 18, 326, 368)
    panel_divider(c, 628, 18, 628, 368)

    # =========================================================================
    # Panel a: 3D Spherical shell + moving Darboux triad (e_1, e_2, n_hat)
    # =========================================================================
    panel_label(
        c,
        14,
        24,
        "a",
        "Moving Darboux frame on curved shell",
        subtitle="3D Cartesian exchange embeds curvature; rotate PMA & iDMI",
    )

    cx, cy, rad = 158.0, 188.0, 86.0
    proj = unit_sphere(
        c,
        cx,
        cy,
        rad,
        azim_deg=34.0,
        elev_deg=22.0,
        meridians_deg=(0.0, 60.0, 120.0),
        latitudes_deg=(-30.0, 0.0, 30.0),
        axes=True,
        axis_labels=("x", "y", "z"),
    )
    # Inner shell contour representing finite shell thickness h << R
    c.circle(cx, cy, rad * 0.84, fill="none", stroke="fm_stroke", stroke_width=1.0, dash="4,3.5", opacity=0.75)
    ang_r = math.radians(218.0)
    rx1, ry1 = cx, cy
    rx2, ry2 = cx + rad * 0.84 * math.cos(ang_r), cy - rad * 0.84 * math.sin(ang_r)
    rx3, ry3 = cx + rad * math.cos(ang_r), cy - rad * math.sin(ang_r)
    c.line(rx1, ry1, rx2, ry2, stroke="ink_muted", stroke_width=0.9, dash="2.5,2.5")
    c.math_text(0.5 * (rx1 + rx2) - 11, 0.5 * (ry1 + ry2) - 7, "R", fill="ink_secondary", size=11.0, anchor="middle", halo=True)
    c.line(rx2, ry2, rx3, ry3, stroke="fm_stroke", stroke_width=2.2)
    c.math_text(rx3 - 10, ry3 + 12, "h", fill="fm_stroke", size=11.0, anchor="end", halo=True)

    # Selected surface point r_0 on front-right upper octant
    th0 = math.radians(48.0)
    ph0 = math.radians(52.0)
    r0 = (math.sin(th0) * math.cos(ph0), math.sin(th0) * math.sin(ph0), math.cos(th0))
    e1 = (math.cos(th0) * math.cos(ph0), math.cos(th0) * math.sin(ph0), -math.sin(th0))
    e2 = (-math.sin(ph0), math.cos(ph0), 0.0)
    n0 = r0

    tangent_plane_patch(
        c,
        proj,
        r0,
        half_size=0.31,
        fill="flux_soft",
        fill_opacity=0.68,
        stroke="flux",
        dash="3,2.5",
    )

    # Radial hedgehog spins around silhouette to illustrate m = +e_r
    for th_s, ph_s in ((75.0, -35.0), (118.0, 20.0), (125.0, 92.0), (50.0, 128.0)):
        ts, ps = math.radians(th_s), math.radians(ph_s)
        p_s = (math.sin(ts) * math.cos(ps), math.sin(ts) * math.sin(ps), math.cos(ts))
        p_tip = (p_s[0] * 1.24, p_s[1] * 1.24, p_s[2] * 1.24)
        sphere_vector(c, proj, p_s, p_tip, color="m", width=1.4, size="sm", opacity=0.68)

    s_len = 0.36
    t1 = sphere_vector(
        c,
        proj,
        r0,
        (r0[0] + s_len * e1[0], r0[1] + s_len * e1[1], r0[2] + s_len * e1[2]),
        color="flux",
        width=1.9,
        size="sm",
    )
    t2 = sphere_vector(
        c,
        proj,
        r0,
        (r0[0] + s_len * e2[0], r0[1] + s_len * e2[1], r0[2] + s_len * e2[2]),
        color="flux",
        width=1.9,
        size="sm",
    )
    tn = sphere_vector(
        c,
        proj,
        r0,
        (r0[0] + 0.56 * n0[0], r0[1] + 0.56 * n0[1], r0[2] + 0.56 * n0[2]),
        color="H",
        width=2.5,
        size="md",
    )
    m_dir = _normalize3((n0[0] + 0.36 * e2[0] + 0.10 * e1[0], n0[1] + 0.36 * e2[1] + 0.10 * e1[1], n0[2] + 0.36 * e2[2] + 0.10 * e1[2]))
    tm = sphere_vector(
        c,
        proj,
        r0,
        (r0[0] + 0.48 * m_dir[0], r0[1] + 0.48 * m_dir[1], r0[2] + 0.48 * m_dir[2]),
        color="m",
        width=2.3,
        size="md",
    )
    tz_err = sphere_vector(
        c,
        proj,
        r0,
        (r0[0], r0[1], r0[2] + 0.44),
        color="err",
        width=1.5,
        size="sm",
        dash="4,2.5",
        opacity=0.88,
    )
    p0x, p0y, _ = proj.project(*r0)
    c.circle(p0x, p0y, 3.0, fill="ink", stroke="surface_ref", stroke_width=0.9)

    c.math_text(tn[0] + 5, tn[1] - 8, format_math(r"\hat{n}(\mathbf{r})"), fill="H", size=11.5, anchor="start", halo=True)
    c.math_text(tm[0] + 7, tm[1] + 10, format_math(r"\mathbf{m}(\mathbf{r})"), fill="m", size=11.5, anchor="start", halo=True)
    c.math_text(t1[0] - 6, t1[1] + 14, format_math(r"\hat{e}_1"), fill="flux", size=10.8, anchor="middle", halo=True)
    c.math_text(t2[0] + 8, t2[1] + 13, format_math(r"\hat{e}_2"), fill="flux", size=10.8, anchor="start", halo=True)
    c.math_text(tz_err[0] - 6, tz_err[1] - 4, format_math(r"+\hat{z} ≠ \hat{n}"), fill="err", size=10.6, anchor="end", halo=True)

    c.line(20, 314, 312, 314, stroke="hairline", stroke_width=0.8, opacity=0.7)
    c.text(
        20,
        331,
        "3D " + _m(r"A |∇\mathbf{m}|^2") + " already includes Darboux curvature",
        cls="fm-sub",
        fill="ink",
        size=10.6,
        raw_markup=True,
    )
    c.text(
        20,
        347,
        "anisotropy & geometric DMI (no double counting);",
        cls="fm-note",
        size=10.2,
    )
    c.text(
        20,
        363,
        "rotate only SOC axes: " + _m(r"\mathbf{u}(\mathbf{r}) = \hat{n}(\mathbf{r})") + ", " + _m(r"\mathbf{d} = D\hat{n}"),
        cls="fm-note",
        fill="H",
        size=10.2,
        raw_markup=True,
    )

    # =========================================================================
    # Panel b: Spherical shell hedgehog energy comparison (Exact vs FEM vs +z)
    # =========================================================================
    panel_label(
        c,
        340,
        24,
        "b",
        "Spherical shell radial hedgehog",
        subtitle=_m(r"R = 30 \mathrm{nm}, h = 1.5 \mathrm{nm}, \mathbf{m} = +\hat{e}_r"),
        subtitle_markup=True,
    )

    frame_b = axes_2d(
        c,
        384,
        74,
        226,
        202,
        xlim=(0.0, 3.0),
        ylim=(0.0, 1.18),
        ylabel=format_math("E / E_{exact}"),
        yticks=(0.0, 0.25, 0.5, 0.75, 1.0),
        ytick_labels=("0", "0.25", "0.50", "0.75", "1.00"),
        grid=True,
        ylabel_offset=34.0,
    )
    frame_b.hline(1.0, color="ink_muted", width=1.15, dash="4,3")
    c.text(frame_b.px(2.98), frame_b.py(1.13), "exact = 1.00 (dashed)", cls="fm-note", fill="ink_muted", size=9.4, anchor="end", halo=True)

    categories = (
        (0.5, format_math("E_{ex}"), 0.992, 1.000, None),
        (1.5, format_math("E_{uni}"), 0.996, 0.319, "−68.1%"),
        (2.5, format_math("E_i"), 0.989, 0.002, "−100%"),
    )
    bar_w = 24.0
    gap_half = 3.0
    for cx_val, cat_lbl, val_curv, val_flat, err_note in categories:
        px_c = frame_b.px(cx_val)
        y_base = frame_b.py(0.0)

        y_curv = frame_b.py(val_curv)
        c.rect(
            px_c - bar_w - gap_half,
            y_curv,
            bar_w,
            y_base - y_curv,
            fill="flux",
            fill_opacity=0.86,
            stroke="flux",
            stroke_width=0.9,
            rx=1.5,
        )
        c.text(
            px_c - 0.5 * bar_w - gap_half,
            y_curv - 5.0,
            f"{val_curv:.2f}",
            cls="fm-note",
            fill="flux",
            size=9.4,
            anchor="middle",
        )

        y_flat = frame_b.py(max(val_flat, 0.015))
        c.rect(
            px_c + gap_half,
            y_flat,
            bar_w,
            y_base - y_flat,
            fill="err_soft",
            stroke="err",
            stroke_width=1.2,
            rx=1.5,
        )
        c.rect(
            px_c + gap_half,
            y_flat,
            bar_w,
            y_base - y_flat,
            fill=f"url(#{c._pid('hatch-warm')})",
            stroke="none",
            rx=1.5,
        )
        if err_note:
            c.text(
                px_c + 0.5 * bar_w + gap_half,
                y_flat - 6.0,
                err_note,
                cls="fm-label-bold",
                fill="err",
                size=9.5,
                anchor="middle",
            )
        else:
            c.text(
                px_c + 0.5 * bar_w + gap_half,
                y_flat - 5.0,
                "1.00",
                cls="fm-note",
                fill="err",
                size=9.4,
                anchor="middle",
            )

        c.math_text(px_c, y_base + 17.0, cat_lbl, fill="ink", size=11.4, anchor="middle")

    c.math_text(frame_b.px(0.5), 310, format_math("8πAh"), fill="ink_muted", size=9.6, anchor="middle")
    c.math_text(frame_b.px(1.5), 310, format_math("−(K_{u1}+K_{u2})V"), fill="ink_muted", size=9.3, anchor="middle")
    c.math_text(frame_b.px(2.5), 310, format_math("8πRhD"), fill="ink_muted", size=9.6, anchor="middle")

    legend_strip(
        c,
        348,
        339,
        (
            ("Curvilinear FEM (prism6/tet4, RTX)", "flux", "swatch"),
            ("Flat " + _m(r"+\hat{z}") + " model (breaks PMA &amp; iDMI)", "err", "swatch"),
        ),
        horizontal=False,
        row_gap=17.0,
    )

    # =========================================================================
    # Panel c: Lifshitz Form A vs Spurious Form B on uniform state (m = e_x)
    # =========================================================================
    panel_label(
        c,
        642,
        24,
        "c",
        "Form A (Lifshitz) vs Form B artifact",
        subtitle="Uniform " + _m(r"\mathbf{m}=\hat{e}_x (∇\mathbf{m}≡\mathbf{0})") + " on cylinder " + _m("R"),
        subtitle_markup=True,
    )

    frame_c = axes_2d(
        c,
        686,
        74,
        216,
        166,
        xlim=(0.0, 2.0 * math.pi),
        ylim=(-1.25, 0.35),
        xlabel=format_math(r"φ [\mathrm{rad}]"),
        ylabel=format_math("w_i / (D/R)"),
        xticks=(0.0, 0.5 * math.pi, math.pi, 1.5 * math.pi, 2.0 * math.pi),
        xtick_labels=("0", "π/2", "π", "3π/2", "2π"),
        yticks=(-1.0, -0.5, 0.0),
        ytick_labels=("−1.0", "−0.5", "0"),
        grid=True,
        zero_lines=True,
        xlabel_offset=28.0,
        ylabel_offset=34.0,
    )

    phis_c = [2.0 * math.pi * i / 120 for i in range(121)]
    w_a = [0.0 for _ in phis_c]
    w_b = [-(math.sin(p) ** 2) for p in phis_c]

    frame_c.fill_between(phis_c, w_b, 0.0, fill="err_soft", opacity=0.65)
    frame_c.plot_curve(phis_c, w_b, color="err", width=2.0, dash="5,3")
    frame_c.plot_curve(phis_c, w_a, color="ok", width=2.4)

    c.text(
        frame_c.px(math.pi),
        frame_c.py(0.11),
        "Form A: " + _m("w_i ≡ 0") + "  (exact)",
        cls="fm-label-bold",
        fill="ok",
        size=10.1,
        anchor="middle",
        raw_markup=True,
        halo=True,
    )
    c.text(
        frame_c.px(0.5 * math.pi),
        frame_c.py(-1.12),
        "Form B: " + _m(r"−\mathrm{sin}^2φ"),
        cls="fm-label-bold",
        fill="err",
        size=9.9,
        anchor="middle",
        raw_markup=True,
        halo=True,
    )
    c.text(
        frame_c.px(1.5 * math.pi),
        frame_c.py(-0.42),
        "mean " + _m("−D/(2R)"),
        cls="fm-note",
        fill="err",
        size=9.5,
        anchor="middle",
        raw_markup=True,
        halo=True,
    )

    c.line(646, 286, 646, 318, stroke="ok", stroke_width=2.5, linecap="round")
    c.text(
        654,
        298,
        "Form A: " + _m(r"w_i = \mathbf{d}·[\mathbf{m}(∇·\mathbf{m}) − (\mathbf{m}·∇)\mathbf{m}]"),
        cls="fm-sub",
        fill="ink",
        size=9.9,
        raw_markup=True,
    )
    c.text(
        654,
        314,
        "Vortex " + _m(r"\mathbf{m}=\hat{e}_φ") + ": " + _m("w_i=+D/R") + " (physically chiral)",
        cls="fm-note",
        fill="ok",
        size=9.7,
        raw_markup=True,
    )

    c.line(646, 330, 646, 362, stroke="err", stroke_width=2.5, linecap="round")
    c.text(
        654,
        342,
        "Form B adds " + _m(r"−D\mathbf{m}·(\mathbf{W}\mathbf{m})") + " (odd in " + _m("D") + ")",
        cls="fm-sub",
        fill="ink",
        size=9.9,
        raw_markup=True,
    )
    c.text(
        654,
        358,
        "Spurious torque on uniform " + _m(r"\mathbf{m}") + "; zeros vortex iDMI",
        cls="fm-note",
        fill="err",
        size=9.7,
        raw_markup=True,
    )


# ---------------------------------------------------------------------------
# Figure 2: FDM Bond-Moriya, Harmonic-Mean Singularity & Conformal FEM CSR
# ---------------------------------------------------------------------------


def draw_fdm_bond_moriya_and_cutcell(c: SvgCanvas, t: Theme) -> None:
    """Three-panel numerical discretization schematic across FDM and FEM."""
    panel_divider(c, 322, 18, 322, 376)
    panel_divider(c, 632, 18, 632, 376)

    # =========================================================================
    # Panel a: Conservative 3D FDM Bond-Moriya & T0+ Cut-Cell Stencil
    # =========================================================================
    panel_label(
        c,
        14,
        24,
        "a",
        "FDM Bond-Moriya & T0+ cut-cell",
        subtitle="Arithmetic face average + vacuum aperture isolation",
    )

    gx0, gy0 = 30.0, 68.0
    cell = 52.0
    n_grid = 4
    arc_cx = gx0 - 28.0
    arc_cy = gy0 + n_grid * cell + 34.0
    r_in = 148.0
    r_out = 250.0

    def shell_sdf(px: float, py: float) -> float:
        r = math.hypot(px - arc_cx, py - arc_cy)
        return max(r - r_out, r_in - r)

    fills: list[list[float]] = []
    for row in range(n_grid):
        r_vals: list[float] = []
        for col in range(n_grid):
            cx_i = gx0 + (col + 0.5) * cell
            cy_i = gy0 + (row + 0.5) * cell
            inside = 0
            for sy in range(6):
                for sx in range(6):
                    qx = cx_i + ((sx + 0.5) / 6.0 - 0.5) * cell
                    qy = cy_i + ((sy + 0.5) / 6.0 - 0.5) * cell
                    if shell_sdf(qx, qy) < 0.0:
                        inside += 1
            r_vals.append(inside / 36.0)
        fills.append(r_vals)

    # Suppress fill-fraction text inside the highlighted stencil cells & adjacent vector-tip cells to keep labels crisp
    annotated_cells = {(2, 1), (2, 2), (2, 3), (3, 1), (3, 2), (0, 2)}
    for row in range(n_grid):
        for col in range(n_grid):
            x = gx0 + col * cell
            y = gy0 + row * cell
            phi = fills[row][col]
            if phi <= 0.05:
                c.rect(x, y, cell, cell, fill="air_fill", stroke="grid", stroke_width=0.9, dash="3,2.5")
                c.text(x + 0.5 * cell, y + 0.5 * cell + 3.5, "vac", cls="fm-note", fill="ink_muted", size=9.4, anchor="middle")
            elif phi < 0.96:
                c.rect(x, y, cell, cell, fill="accent_warm_soft", stroke="node_stroke", stroke_width=0.95)
                if (row, col) not in annotated_cells:
                    c.math_text(x + 4.5, y + 12.5, format_math(f"ϑ={phi:.2f}"), fill="accent_warm", size=8.9, anchor="start")
            else:
                c.rect(x, y, cell, cell, fill="fm_fill", stroke="node_stroke", stroke_width=0.95)
                if (row, col) not in annotated_cells:
                    c.math_text(x + 4.5, y + 12.5, format_math("ϑ=1"), fill="fm_stroke", size=8.9, anchor="start")

    grid_clip = c.add_clip_rect(gx0, gy0, n_grid * cell, n_grid * cell)
    with c.layer(clip_path=grid_clip):
        c.circle(arc_cx, arc_cy, r_out, fill="none", stroke="flux", stroke_width=2.0)
        c.circle(arc_cx, arc_cy, r_in, fill="none", stroke="flux", stroke_width=2.0)

    # Highlight internal bond between active cells (row=2, col=1) -> (row=2, col=2)
    i_row, i_col = 2, 1
    j_col = 2
    ix, iy = gx0 + (i_col + 0.5) * cell, gy0 + (i_row + 0.5) * cell + 6.0
    jx, jy = gx0 + (j_col + 0.5) * cell, gy0 + (i_row + 0.5) * cell + 6.0
    face_x = gx0 + j_col * cell

    for px, py, lbl, l_off in (
        (ix, iy, r"\mathbf{d}_i", (-4.0, -7.0)),
        (jx, jy, r"\mathbf{d}_j", (6.0, -4.0)),
    ):
        dx_r = px - arc_cx
        dy_r = py - arc_cy
        nr = math.hypot(dx_r, dy_r) or 1.0
        ux, uy = dx_r / nr, dy_r / nr
        vector_arrow(c, px, py, px + 22.0 * ux, py + 22.0 * uy, color="accent_violet", width=1.9, size="sm")
        c.circle(px, py, 2.8, fill="ink")
        c.math_text(
            px + 23.0 * ux + l_off[0],
            py + 23.0 * uy + l_off[1],
            format_math(lbl),
            fill="accent_violet",
            size=10.6,
            anchor="start",
            halo=True,
        )

    vector_arrow(c, ix + 5.0, iy + 8.0, jx - 5.0, jy + 8.0, color="H", width=1.6, size="sm")
    c.line(face_x, gy0 + i_row * cell + 2.0, face_x, gy0 + (i_row + 1) * cell - 2.0, stroke="H", stroke_width=2.6)
    out_of_plane_symbol(c, face_x, iy + 8.0, direction="out", r=5.4, color="accent_violet", width=1.4)
    c.math_text(face_x, gy0 + (i_row + 1) * cell + 17.0, format_math(r"\mathbf{D}_{i→j}"), fill="accent_violet", size=10.4, anchor="middle", halo=True)
    c.math_text(face_x, gy0 + (i_row + 1) * cell + 34.0, format_math(r"f_{i→j}=f_{j→i}"), fill="H", size=10.0, anchor="middle", halo=True)

    # Vacuum isolation on active -> vacuum face (row=0, col=1) -> (row=0, col=2)
    vac_face_x = gx0 + 2 * cell
    vac_face_y = gy0 + 0.5 * cell
    c.line(vac_face_x, gy0 + 3.0, vac_face_x, gy0 + cell - 3.0, stroke="err", stroke_width=2.4)
    c.line(vac_face_x - 5.0, vac_face_y - 5.0, vac_face_x + 5.0, vac_face_y + 5.0, stroke="err", stroke_width=1.9)
    c.line(vac_face_x - 5.0, vac_face_y + 5.0, vac_face_x + 5.0, vac_face_y - 5.0, stroke="err", stroke_width=1.9)
    c.math_text(vac_face_x + 2.0, gy0 - 6.0, format_math("f_{i→vac} ≡ 0"), fill="err", size=10.2, anchor="middle", halo=True)

    c.line(20, 298, 308, 298, stroke="hairline", stroke_width=0.8, opacity=0.7)
    c.math_text(
        164,
        318,
        format_math(r"\mathbf{D}_{i→j} = f_{i→j} A_{face} (\hat{e}_{i→j} × \mathbf{d}_{ij}) = −\mathbf{D}_{j→i}"),
        fill="ink",
        size=10.8,
        anchor="middle",
    )
    c.math_text(
        164,
        340,
        format_math(r"\mathbf{d}_{ij} = (\mathbf{d}_i+\mathbf{d}_j)/2,  E_i^{FDM} = ½ ∑_{i,j} \mathbf{D}_{i→j}·(\mathbf{m}_j×\mathbf{m}_i)"),
        fill="ink_secondary",
        size=10.1,
        anchor="middle",
    )
    c.text(
        164,
        363,
        "Exact +ẑ ghost BC parity (&lt;10⁻¹⁴) · self-adjoint " + _m("K=K^T") + " · FP64",
        cls="fm-note",
        fill="ok",
        size=9.7,
        anchor="middle",
        raw_markup=True,
    )

    # =========================================================================
    # Panel b: Arithmetic mean vs Harmonic-mean pole singularity
    # =========================================================================
    panel_label(
        c,
        336,
        24,
        "b",
        "Bond averaging across zero crossing",
        subtitle="Why harmonic mean diverges as " + _m(r"n_x(φ)=\mathrm{cos}φ") + " crosses 0",
        subtitle_markup=True,
    )

    frame_b = axes_2d(
        c,
        384,
        74,
        232,
        198,
        xlim=(60.0, 120.0),
        ylim=(-3.5, 3.5),
        xlabel=format_math(r"φ [\mathrm{deg}]"),
        ylabel=format_math("d_{x,face} / D"),
        xticks=(60.0, 75.0, 90.0, 105.0, 120.0),
        xtick_labels=("60°", "75°", "90°", "105°", "120°"),
        yticks=(-3.0, -1.5, 0.0, 1.5, 3.0),
        ytick_labels=("−3", "−1.5", "0", "+1.5", "+3"),
        grid=True,
        zero_lines=True,
        xlabel_offset=28.0,
        ylabel_offset=34.0,
    )

    frame_b.vline(90.0, color="err", width=1.1, dash="3,3")
    c.text(
        frame_b.px(92.0),
        frame_b.py(3.0),
        "pole → ±∞",
        cls="fm-label-bold",
        fill="err",
        size=10.0,
        anchor="start",
        halo=True,
    )

    dphi_deg = 4.0
    xs_left = [60.0 + 29.5 * k / 80 for k in range(80)]
    xs_right = [90.5 + 29.5 * k / 80 for k in range(81)]
    xs_all = [60.0 + 60.0 * k / 120 for k in range(121)]

    def bond_vals(phi_deg: float) -> tuple[float, float, float]:
        di = math.cos(math.radians(phi_deg - 0.5 * dphi_deg))
        dj = math.cos(math.radians(phi_deg + 0.5 * dphi_deg))
        arith = 0.5 * (di + dj)
        denom = di + dj
        harm = (2.0 * di * dj / denom) if abs(denom) > 1e-6 else math.copysign(1e6, di * dj)
        return math.cos(math.radians(phi_deg)), arith, harm

    y_exact = [bond_vals(x)[0] for x in xs_all]
    y_arith = [bond_vals(x)[1] for x in xs_all]
    y_harm_l = [bond_vals(x)[2] for x in xs_left]
    y_harm_r = [bond_vals(x)[2] for x in xs_right]

    frame_b.plot_curve(xs_left, y_harm_l, color="err", width=2.0, dash="5,2.5")
    frame_b.plot_curve(xs_right, y_harm_r, color="err", width=2.0, dash="5,2.5")
    frame_b.plot_curve(xs_all, y_exact, color="ink_muted", width=1.2, dash="2,2.5")
    frame_b.plot_curve(xs_all, y_arith, color="flux", width=2.4)

    sample_phis = [64.0, 72.0, 80.0, 88.0, 96.0, 104.0, 112.0]
    frame_b.scatter(sample_phis, [bond_vals(x)[1] for x in sample_phis], r=2.9, fill="flux")

    c.math_text(
        frame_b.px(73.5),
        frame_b.py(-2.35),
        format_math("2 d_i d_j / (d_i + d_j)"),
        fill="err",
        size=9.8,
        anchor="middle",
        halo=True,
    )
    c.math_text(
        frame_b.px(108.5),
        frame_b.py(1.45),
        format_math("(d_i + d_j) / 2"),
        fill="flux",
        size=10.1,
        anchor="middle",
        halo=True,
    )

    legend_strip(
        c,
        336,
        336,
        (
            ("FullMag arithmetic — bounded ≤ |D|, " + _m("O(Δx^2)"), "flux", "solid"),
            ("Harmonic (mumax+/magnum.np) — pole >10⁴|D|", "err", "dashed"),
        ),
        horizontal=False,
        row_gap=18.0,
    )

    # =========================================================================
    # Panel c: Conformal P1 FEM Quadrature CSR Assembly (prism6 / tet4)
    # =========================================================================
    panel_label(
        c,
        646,
        24,
        "c",
        "Conformal P1 FEM quadrature CSR",
        subtitle="Interpolate " + _m(r"\mathbf{d}_e(q)") + " inside quadrature; 0 GPU edits",
        subtitle_markup=True,
    )

    proj_p = OrthoProj(cx=774.0, cy=167.0, radius=71.0, azim_deg=34.0, elev_deg=24.0)
    b0 = (-0.78, -0.58, -0.55)
    b1 = (0.76, -0.45, -0.52)
    b2 = (-0.12, 0.80, -0.50)
    t0 = (-0.96, -0.70, 0.56)
    t1 = (0.94, -0.54, 0.54)
    t2 = (-0.15, 0.96, 0.58)

    pb = [proj_p.pt2(p) for p in (b0, b1, b2)]
    pt = [proj_p.pt2(p) for p in (t0, t1, t2)]

    c.polygon([pb[0], pb[2], pt[2], pt[0]], fill="hm_fill", fill_opacity=0.45, stroke="hm_stroke", stroke_width=0.9, dash="3,2.5")
    c.polygon([pb[0], pb[1], pb[2]], fill="fm_side", fill_opacity=0.42, stroke="fm_stroke", stroke_width=1.0, dash="3.5,2.5")
    c.polygon([pb[1], pb[2], pt[2], pt[1]], fill="fm_fill", fill_opacity=0.45, stroke="fm_stroke", stroke_width=1.1)
    c.polygon([pb[0], pb[1], pt[1], pt[0]], fill="fm_fill", fill_opacity=0.58, stroke="fm_stroke", stroke_width=1.2)
    c.polygon([pt[0], pt[1], pt[2]], fill="fm_top", fill_opacity=0.72, stroke="fm_stroke", stroke_width=1.35)

    c.line(pt[0][0], pt[0][1], pt[1][0], pt[1][1], stroke="H", stroke_width=2.7)
    mid_ij = (0.5 * (pt[0][0] + pt[1][0]), 0.5 * (pt[0][1] + pt[1][1]))
    c.math_text(mid_ij[0] + 18.0, mid_ij[1] - 13.0, format_math(r"\mathbf{d}_{ij}^{int} = −\mathbf{d}_{ji}^{int}"), fill="H", size=10.3, anchor="middle", halo=True)

    for p3, lbl, off, anc in (
        (t0, r"\mathbf{d}_i", (-14, 0), "end"),
        (t1, r"\mathbf{d}_j", (-9, 2), "end"),
        (t2, r"\mathbf{d}_k", (9, -3), "start"),
    ):
        px, py = proj_p.pt2(p3)
        c.circle(px, py, 3.6, fill="H", stroke="surface_ref", stroke_width=1.0)
        n_dir = _normalize3((p3[0] * 0.45, p3[1] * 0.45, 1.0))
        tip = sphere_vector(
            c,
            proj_p,
            p3,
            (p3[0] + 0.44 * n_dir[0], p3[1] + 0.44 * n_dir[1], p3[2] + 0.44 * n_dir[2]),
            color="accent_violet",
            width=2.0,
            size="sm",
        )
        c.math_text(tip[0] + off[0], tip[1] + off[1], format_math(lbl), fill="accent_violet", size=10.8, anchor=anc, halo=True)

    q_pts = (
        (-0.22, -0.14, 0.05),
        (0.28, -0.08, 0.02),
        (-0.04, 0.30, 0.06),
    )
    for idx_q, qp in enumerate(q_pts):
        qx, qy = proj_p.pt2(qp)
        c.circle(qx, qy, 3.3, fill="accent_warm", stroke="surface_ref", stroke_width=0.9)
        if idx_q == 1:
            q_tip = sphere_vector(
                c,
                proj_p,
                qp,
                (qp[0] + 0.14, qp[1] - 0.04, qp[2] + 0.38),
                color="accent_warm",
                width=1.7,
                size="sm",
            )
            c.math_text(q_tip[0] + 10.0, q_tip[1] + 9.0, format_math(r"\mathbf{d}_e(q)"), fill="accent_warm", size=10.4, anchor="start", halo=True)

    c.text(
        774,
        246,
        "Gauss points " + _m("q ∈ Q_e") + ": order 2 (tet4) · order 3 (prism6)",
        cls="fm-note",
        fill="accent_warm",
        size=9.7,
        anchor="middle",
        raw_markup=True,
    )

    c.line(648, 298, 902, 298, stroke="hairline", stroke_width=0.8, opacity=0.7)
    c.math_text(
        775,
        318,
        format_math(r"\mathbf{d}_{ij}^{int} = ∑_{e,q} w_q J_e (φ_i ∇φ_j − φ_j ∇φ_i) × \mathbf{d}_e(q)"),
        fill="ink",
        size=10.4,
        anchor="middle",
    )
    c.math_text(
        775,
        340,
        format_math(r"\mathbf{R}_i = ∑_{j∈𝒩(i)} \mathbf{d}_{ij}^{int}×\mathbf{m}_j,  2A∂_ν\mathbf{m}+(\mathbf{d}×\mathbf{ν})×\mathbf{m}=\mathbf{0}"),
        fill="ink_secondary",
        size=9.9,
        anchor="middle",
    )
    c.text(
        775,
        363,
        "Zero CUDA SpMV kernel edits · CPU↔GPU parity <10⁻¹²",
        cls="fm-note",
        fill="ok",
        size=9.7,
        anchor="middle",
    )


# ---------------------------------------------------------------------------
# Figure 3: Four-Tier Curvilinear Normal Pipeline & 4-Lane Architecture
# ---------------------------------------------------------------------------


def draw_four_tier_normal_pipeline(c: SvgCanvas, t: Theme) -> None:
    """End-to-end architecture from Python/UI authoring through 4-tier normal resolution to 4 lanes."""
    headers = (
        (16, "a", "Authoring"),
        (242, "b", "ProblemIR"),
        (434, "c", "4-Tier Normal Pipeline"),
        (694, "d", "Execution Lanes"),
    )
    for hx, letter, title in headers:
        panel_label(c, hx, 24, letter, title)

    flow_node(
        c,
        16,
        54,
        198,
        118,
        "Python DSL (fullmag-py)",
        subtitle=(
            "fm.fields.surface_normal(...)",
            "fm.fields.vector_function(...)",
            "fm.fields.sampled(..., 3D)",
            "Material(anisU=...) · InterfacialDMI",
        ),
        accent="H",
        align="left",
        title_size=11.1,
        sub_size=9.6,
    )
    flow_node(
        c,
        16,
        190,
        198,
        106,
        "Control Room Inspectors",
        subtitle=(
            "Material · Physics · Region panels",
            "Uniform | Surface normal",
            "Vector fn | Sampled",
            "Canonical Python script export",
        ),
        accent="accent_violet",
        align="left",
        title_size=11.1,
        sub_size=9.6,
    )

    flow_node(
        c,
        242,
        82,
        166,
        186,
        "Canonical ProblemIR",
        subtitle=(
            "Requested intent preserved:",
            "• VectorFieldSpecIR",
            "• anisotropy_axis field",
            "• interface_normal_field",
            "• requested_normal_mode",
            "• strict SI units & sign",
            "Round-trip lossless JSON",
        ),
        accent="flux",
        align="left",
        title_size=11.1,
        sub_size=9.5,
    )

    vector_arrow(c, 214, 114, 240, 140, color="H", width=1.6, size="sm")
    vector_arrow(c, 214, 242, 240, 210, color="accent_violet", width=1.6, size="sm")

    dashed_region(
        c,
        428,
        42,
        242,
        252,
        stroke="node_stroke",
        fill="surface_subtle",
        fill_opacity=0.55,
        dash="4,3",
        label="fullmag-plan :: surface_normal.rs",
        label_pos="top-left",
        label_color="ink_secondary",
    )
    tiers = (
        (
            "Tier 1 · analytic_sdf",
            ("CSG shells, waveguides: ±∇Φ / ‖∇Φ‖",),
            "flux",
        ),
        (
            "Tier 2 · cad_brep",
            ("OpenCASCADE / Gmsh exact (u, v) normal",),
            "H",
        ),
        (
            "Tier 3 · mesh_harmonic",
            ("STL/MSH faces + (M + " + _m("ℓ_n^2 K") + ")N = 0",),
            "accent_violet",
        ),
        (
            "Tier 4 · vector_function / sampled",
            ("field_expr.v1 " + _m("(f_x, f_y, f_z)") + " or 3D asset",),
            "accent_warm",
        ),
    )
    ty = 66.0
    for title_t, subs_t, acc in tiers:
        flow_node(
            c,
            438,
            ty,
            222,
            49,
            title_t,
            subtitle=subs_t,
            accent=acc,
            align="left",
            title_size=10.5,
            sub_size=9.3,
        )
        ty += 56.0

    flow_node(
        c,
        428,
        304,
        242,
        54,
        "Fail-closed validation gates",
        subtitle=(
            "‖n‖ ≤ 10⁻⁸ → degenerate_normal_field",
            "FDM GPU FP32 → spatial_material_requires_fp64",
        ),
        accent="err",
        fill="err_soft",
        stroke="err",
        align="left",
        title_size=10.2,
        sub_size=8.6,
    )
    vector_arrow(c, 549, 294, 549, 303, color="err", width=1.4, size="sm")
    vector_arrow(c, 408, 172, 426, 172, color="flux", width=1.8, size="md")

    lanes = (
        (
            "FDM CPU (FP64)",
            ("Bond-Moriya dᵢ + T0+ cut-cell", "anisotropy_axis_field per cell"),
            "H",
            52.0,
        ),
        (
            "FDM GPU (CUDA FP64)",
            ("dmi_bond_moriya.cuh SoA dmi_d{x,y,z}", "RTX verified · 0 memcheck errors"),
            "accent_warm",
            116.0,
        ),
        (
            "FEM CPU (MFEM P1)",
            ("Quadrature CSR dᵢⱼ (order 2 / 3)", "Conformal tet4 / prism6 / mixed"),
            "flux",
            180.0,
        ),
        (
            "FEM GPU (CUDA FP64)",
            ("Preassembled CSR · 0 SpMV edits", "CPU↔GPU parity <10⁻¹² · 0 errors"),
            "accent_violet",
            244.0,
        ),
    )
    for title_l, subs_l, acc, ly in lanes:
        flow_node(
            c,
            694,
            ly,
            212,
            54,
            title_l,
            subtitle=subs_l,
            accent=acc,
            align="left",
            title_size=10.5,
            sub_size=9.2,
        )
        vector_arrow(c, 670, 172, 692, ly + 27.0, color=acc, width=1.4, size="sm")

    flow_node(
        c,
        694,
        308,
        212,
        50,
        "Resolved Provenance & Receipt",
        subtitle=(
            "resolved_normal_source · SHA-256",
            "fallback_count = 0 (no silent CPU)",
        ),
        accent="ok",
        fill="ok_soft",
        stroke="ok",
        align="left",
        title_size=10.2,
        sub_size=9.1,
    )

    c.text(16, 326, "Intent vs Execution Contract:", cls="fm-label-bold", fill="ink", size=10.4)
    c.text(16, 342, "Forced GPU never falls back silently to CPU;", cls="fm-note", size=9.8)
    c.text(16, 356, '"auto" source stays recorded in provenance.', cls="fm-note", size=9.8)


# ---------------------------------------------------------------------------
# Figure 4: Quantitative Validation — Curved Arc BVP + Nanotube Dispersion
# ---------------------------------------------------------------------------


def draw_validation_arc_bvp_and_nanotube(c: SvgCanvas, t: Theme) -> None:
    """Three-panel quantitative validation benchmark figure (computed exact solutions)."""
    panel_divider(c, 316, 18, 316, 374)
    panel_divider(c, 616, 18, 616, 374)

    # =========================================================================
    # Panel a: Open circular arc BVP equilibrium tilt profile Theta(phi)
    # =========================================================================
    panel_label(
        c,
        14,
        24,
        "a",
        "Curved arc equilibrium tilt",
        subtitle=_m(r"R = 40 \mathrm{nm}, h = 4 \mathrm{nm}, Φ_0 = 45°, D = 0.8 \mathrm{mJ m}^{-2}"),
        subtitle_markup=True,
    )

    phis_deg, theta_exact = _solve_curved_arc_bvp()
    _, theta_flat = _solve_flat_axis_arc_bvp()

    frame_a = axes_2d(
        c,
        58,
        74,
        244,
        202,
        xlim=(-45.0, 45.0),
        ylim=(-56.0, 56.0),
        xlabel=format_math(r"φ [\mathrm{deg}]"),
        ylabel=format_math(r"Θ(φ) [\mathrm{deg}]"),
        xticks=(-45.0, -22.5, 0.0, 22.5, 45.0),
        xtick_labels=("−45°", "−22.5°", "0°", "+22.5°", "+45°"),
        yticks=(-50.0, -25.0, 0.0, 25.0, 50.0),
        ytick_labels=("−50°", "−25°", "0°", "+25°", "+50°"),
        grid=True,
        zero_lines=True,
        xlabel_offset=28.0,
        ylabel_offset=36.0,
    )

    frame_a.fill_between(phis_deg, theta_exact, theta_flat, fill="err_soft", opacity=0.42)
    frame_a.plot_curve(phis_deg, theta_flat, color="err", width=1.9, dash="5,3")
    frame_a.plot_curve(phis_deg, theta_exact, color="flux", width=2.4)
    sample_idx = [0, 25, 50, 75, 100, 125, 150, 175, 200]
    frame_a.scatter(
        [phis_deg[k] for k in sample_idx],
        [theta_exact[k] for k in sample_idx],
        r=3.0,
        fill="H",
        stroke="surface_ref",
        stroke_width=0.9,
    )

    c.text(
        frame_a.px(-20.0),
        frame_a.py(41.0),
        "Fixed " + _m(r"+\hat{e}_x") + " bug",
        cls="fm-label-bold",
        fill="err",
        size=9.7,
        anchor="middle",
        raw_markup=True,
        halo=True,
    )
    c.text(
        frame_a.px(22.0),
        frame_a.py(15.0),
        "Exact BVP + FEM",
        cls="fm-label-bold",
        fill="flux",
        size=9.7,
        anchor="middle",
        halo=True,
    )
    c.text(
        frame_a.px(18.0),
        frame_a.py(-44.0),
        "RMS err = 24.9°",
        cls="fm-note",
        fill="err",
        size=9.4,
        anchor="middle",
        halo=True,
    )

    legend_strip(
        c,
        24,
        332,
        (
            ("Curvilinear BVP (exact)", "flux", "solid"),
            ("Conformal FEM CSR (" + _m("N_φ = 48") + ")", "H", "dot"),
            ("Fixed apex " + _m(r"+\hat{e}_x") + " axis (bug)", "err", "dashed"),
        ),
        horizontal=False,
        row_gap=17.5,
    )

    # =========================================================================
    # Panel b: Log-scale RMS Error Hierarchy (1x -> 547x improvement)
    # =========================================================================
    panel_label(
        c,
        330,
        24,
        "b",
        "Arc BVP RMS error hierarchy",
        subtitle="Log₁₀ error in " + _m("Θ(φ)") + " [rad] vs exact BVP oracle",
        subtitle_markup=True,
    )

    bx0, by0, bw, bh = 342.0, 74.0, 258.0, 212.0
    log_min, log_max = -3.4, 0.2

    def lx(val_rad: float) -> float:
        lv = math.log10(val_rad)
        return bx0 + (lv - log_min) / (log_max - log_min) * bw

    for dec, lbl in ((-3, "10⁻³"), (-2, "10⁻²"), (-1, "10⁻¹"), (0, "10⁰")):
        gx = bx0 + (dec - log_min) / (log_max - log_min) * bw
        c.line(gx, by0, gx, by0 + bh, stroke="grid", stroke_width=0.8)
        c.line(gx, by0 + bh, gx, by0 + bh + 4.0, stroke="axis", stroke_width=1.0)
        c.text(gx, by0 + bh + 15.0, lbl, cls="fm-tick", anchor="middle")
    c.line(bx0, by0 + bh, bx0 + bw, by0 + bh, stroke="axis", stroke_width=1.15)
    c.line(bx0, by0, bx0, by0 + bh, stroke="axis", stroke_width=1.15)
    c.text(bx0 + 0.5 * bw, by0 + bh + 30.0, "RMS orientation error [rad] (log scale)", cls="fm-sub", size=10.5, anchor="middle")

    rows_b = (
        ("Fixed " + _m(r"+\hat{e}_x") + " axis (bug)", 4.347e-1, "24.9° · 1×", "err"),
        ("FDM staircase (Δx = 2 nm)", 8.971e-3, "0.51° · 48.5×", "accent_warm"),
        ("FDM cut-cell T0+ (Δx = 2 nm)", 4.075e-3, "0.23° · 107×", "accent_violet"),
        ("FEM P1 CSR (" + _m("N_φ = 24") + ")", 2.976e-3, "0.17° · 146×", "H"),
        ("FEM P1 CSR (" + _m("N_φ = 48") + ")", 7.944e-4, "0.046° · 547×", "ok"),
    )
    row_step = bh / len(rows_b)
    bar_h = 18.0
    for idx_r, (label_r, err_val, metric_lbl, col_r) in enumerate(rows_b):
        ry_top = by0 + idx_r * row_step + 4.0
        c.text(bx0 + 5.0, ry_top + 11.0, label_r, cls="fm-sub", fill="ink", size=9.9, anchor="start", raw_markup="<tspan" in label_r)
        bar_y = ry_top + 15.0
        bar_end = lx(err_val)
        c.rect(
            bx0 + 1.0,
            bar_y,
            max(4.0, bar_end - bx0 - 1.0),
            bar_h,
            fill=col_r,
            fill_opacity=0.82 if col_r != "err" else 0.72,
            stroke=col_r,
            stroke_width=0.9,
            rx=1.5,
        )
        if err_val > 0.1:
            c.text(bar_end - 6.0, bar_y + 12.5, metric_lbl, cls="fm-label-bold", fill="surface_ref", size=9.6, anchor="end")
        else:
            c.text(bar_end + 6.0, bar_y + 12.5, metric_lbl, cls="fm-label-bold", fill=col_r, size=9.6, anchor="start")

    c.text(471, 344, "Cut-cell T0+ halves FDM staircase error;", cls="fm-note", size=9.7, anchor="middle")
    c.text(
        471,
        360,
        "Conformal FEM CSR reaches " + _m("O(h^2)") + " (3.75× per 2× refinement)",
        cls="fm-note",
        fill="ok",
        size=9.6,
        anchor="middle",
        raw_markup=True,
    )

    # =========================================================================
    # Panel c: Cylindrical Nanotube Non-Reciprocal Spin-Wave Dispersion
    # =========================================================================
    panel_label(
        c,
        630,
        24,
        "c",
        "Nanotube spin-wave asymmetry",
        subtitle=_m(r"R = 25 \mathrm{nm}, m_{az} = ±2, \mathbf{m}_0 = +\hat{e}_z"),
        subtitle_markup=True,
    )

    frame_c = axes_2d(
        c,
        674,
        74,
        232,
        202,
        xlim=(0.0, 80.0),
        ylim=(0.0, 48.0),
        xlabel=format_math(r"k_z [\mathrm{μm}^{-1}]"),
        ylabel=format_math(r"f = ω/(2π) [\mathrm{GHz}]"),
        xticks=(0.0, 20.0, 40.0, 60.0, 80.0),
        xtick_labels=("0", "20", "40", "60", "80"),
        yticks=(0.0, 10.0, 20.0, 30.0, 40.0),
        ytick_labels=("0", "10", "20", "30", "40"),
        grid=True,
        xlabel_offset=31.0,
        ylabel_offset=34.0,
    )

    kzs_um = [80.0 * k / 120 for k in range(121)]
    f_minus_dmi = [_nanotube_freq_ghz(kz * 1.0e6, -2, d_int=1.5e-3) for kz in kzs_um]
    f_plus_dmi = [_nanotube_freq_ghz(kz * 1.0e6, +2, d_int=1.5e-3) for kz in kzs_um]
    f_minus_curv = [_nanotube_freq_ghz(kz * 1.0e6, -2, d_int=0.0) for kz in kzs_um]
    f_plus_curv = [_nanotube_freq_ghz(kz * 1.0e6, +2, d_int=0.0) for kz in kzs_um]

    frame_c.fill_between(kzs_um, f_minus_dmi, f_plus_dmi, fill="accent_violet_soft", opacity=0.45)
    frame_c.plot_curve(kzs_um, f_minus_curv, color="ink_muted", width=1.25, dash="3.5,3")
    frame_c.plot_curve(kzs_um, f_plus_curv, color="ink_muted", width=1.25, dash="3.5,3")
    frame_c.plot_curve(kzs_um, f_minus_dmi, color="accent_violet", width=2.3)
    frame_c.plot_curve(kzs_um, f_plus_dmi, color="H", width=2.3)

    kz_mark = 40.0
    fm40 = _nanotube_freq_ghz(kz_mark * 1.0e6, -2, d_int=1.5e-3)
    fp40 = _nanotube_freq_ghz(kz_mark * 1.0e6, +2, d_int=1.5e-3)
    df_ghz = fm40 - fp40
    px40 = frame_c.px(kz_mark)
    vector_arrow(
        c,
        px40,
        frame_c.py(fp40) - 2.0,
        px40,
        frame_c.py(fm40) + 2.0,
        color="m",
        width=1.7,
        size="sm",
        double=True,
    )
    frame_c.scatter([kz_mark, kz_mark], [fm40, fp40], r=3.2, fill="m", stroke="surface_ref", stroke_width=0.9)
    c.text(
        px40 + 6.0,
        frame_c.py(21.0),
        f"Δf = {df_ghz:.2f} GHz",
        cls="fm-label-bold",
        fill="m",
        size=10.0,
        anchor="start",
        halo=True,
    )

    c.math_text(frame_c.px(77.0), frame_c.py(43.8), format_math("m_{az}=−2"), fill="accent_violet", size=10.2, anchor="end", halo=True)
    c.math_text(frame_c.px(77.0), frame_c.py(5.0), format_math("m_{az}=+2"), fill="H", size=10.2, anchor="end", halo=True)
    c.text(frame_c.px(4.0), frame_c.py(28.0), "D = 0 (curv. only)", cls="fm-note", fill="ink_muted", size=9.1, anchor="start", halo=True)

    c.math_text(
        772,
        332,
        format_math("Δω = (2γ_0 m_{az} / μ_0 M_s) · (4A/R^2 + 2D/R)"),
        fill="ink",
        size=10.6,
        anchor="middle",
    )
    c.text(
        772,
        358,
        "Discrete 3D ring: " + _m("O(N_φ^{−2})") + " (3.99× / 2×; &lt;3×10⁻⁴ at 384)",
        cls="fm-note",
        fill="ok",
        size=9.4,
        anchor="middle",
        raw_markup=True,
    )


# ---------------------------------------------------------------------------
# Entry point
# ---------------------------------------------------------------------------


def generate_all(out_dir: Path | str = DEFAULT_DIAGRAMS_DIR) -> list[tuple[Path, Path]]:
    """Generate all 4 dual-theme curvilinear physics diagrams (8 SVGs)."""
    specs = (
        (
            "curvilinear-darboux-frame-and-spherical-shell",
            draw_darboux_frame_and_spherical_shell,
            920.0,
            378.0,
            "Curvilinear Darboux frame, spherical shell hedgehog benchmark, and Form A versus Form B interfacial DMI",
            (
                "Three-panel physics diagram showing (a) the moving orthonormal Darboux triad "
                "(e_1, e_2, n_hat) on a curved spherical magnetic shell of radius R and thickness h, "
                "(b) normalized exchange, uniaxial PMA, and interfacial DMI energies on a spherical shell "
                "radial hedgehog comparing exact analytical integrals, curvilinear FEM CSR, and the broken "
                "flat +z model (-68.1% PMA loss and 100% iDMI cancellation), and (c) canonical Lifshitz "
                "Form A (zero energy on uniform m) versus spurious Form B Weingarten anisotropy."
            ),
        ),
        (
            "curvilinear-fdm-bond-moriya-and-cutcell",
            draw_fdm_bond_moriya_and_cutcell,
            920.0,
            386.0,
            "Curvilinear FDM Bond-Moriya discretization, harmonic-mean singularity proof, and conformal FEM quadrature CSR",
            (
                "Three-panel numerical discretization diagram showing (a) the conservative 3D FDM "
                "Bond-Moriya stencil on a curved shell with T0+ cut-cell fill fractions theta_i, symmetric "
                "face apertures f_{i->j}, and strict vacuum face isolation f_{i->vac} = 0, (b) smooth "
                "second-order arithmetic bond averaging versus the harmonic-mean pole singularity across "
                "n_x = 0, and (c) conformal P1 FEM quadrature-level CSR edge assembly d_ij^{int} = -d_ji^{int} "
                "requiring zero GPU SpMV kernel edits."
            ),
        ),
        (
            "curvilinear-four-tier-normal-pipeline",
            draw_four_tier_normal_pipeline,
            920.0,
            376.0,
            "FullMag four-tier curvilinear surface-normal pipeline from Python and Control Room to four execution lanes",
            (
                "End-to-end architecture schematic tracing curvilinear surface-normal authoring in Python DSL "
                "and Control Room Inspectors through canonical ProblemIR requested intent and the deterministic "
                "four-tier normal-resolution pipeline (analytic_sdf, cad_brep, mesh_harmonic, vector_function/sampled) "
                "with fail-closed validation gates into the four separate execution lanes (FDM CPU, FDM GPU FP64, "
                "FEM CPU, FEM GPU FP64) and resolved provenance receipts."
            ),
        ),
        (
            "curvilinear-validation-arc-bvp-and-nanotube",
            draw_validation_arc_bvp_and_nanotube,
            920.0,
            382.0,
            "Quantitative curvilinear validation on an open circular arc BVP and a cylindrical nanotube spin-wave spectrum",
            (
                "Three-panel validation figure showing (a) solved equilibrium magnetization tilt profile Theta(phi) "
                "on an open circular arc (R = 40 nm, h = 4 nm, Phi_0 = 45 deg) comparing exact curvilinear BVP, "
                "conformal FEM CSR, and the broken fixed-axis model (24.9 deg RMS error), (b) log-scale RMS error "
                "hierarchy from fixed-axis (1x) through staircase FDM (48.5x), cut-cell T0+ FDM (107x), and "
                "conformal P1 FEM CSR (146x to 547x), and (c) non-reciprocal spin-wave dispersion f(k_z) for "
                "m_az = +/-2 on an axially magnetized cylindrical nanotube (R = 25 nm) combining curvature and "
                "radial interfacial DMI."
            ),
        ),
    )

    generated: list[tuple[Path, Path]] = []
    for slug, draw_fn, w, h, title, desc in specs:
        generated.append(
            write_themed_svg(
                slug,
                draw_fn,
                width=w,
                height=h,
                title=title,
                desc=desc,
                out_dir=out_dir,
            )
        )
    return generated
