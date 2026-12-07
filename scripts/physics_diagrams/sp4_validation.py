"""Publication-grade dual-theme schematic diagram for µMAG Standard Problem 4.

Generates ``sp4-geometry-and-protocol.svg`` (light) and
``sp4-geometry-and-protocol-dark.svg`` (dark) under
``public_docs/site/_static/diagrams/``.
"""

from __future__ import annotations

import math
from pathlib import Path

from .primitives import (
    DEFAULT_DIAGRAMS_DIR,
    SvgCanvas,
    arc_arrow,
    bracket_dim,
    curve_path,
    flow_node,
    math_span,
    panel_divider,
    panel_label,
    spin_arrow,
    sub,
    sup,
    vec,
    vector_arrow,
    write_themed_svg,
)
from .theme import FONT_MONO, Theme


def _code(text: str) -> str:
    return f'<tspan font-family="{FONT_MONO}" font-size="9.8" font-weight="500">{text}</tspan>'


def _draw_sp4_geometry_and_protocol(c: SvgCanvas, t: Theme) -> None:
    """Two-panel PRB/Nature schematic: SP4 protocol (a) and FDM vs FEM discretization (b)."""
    panel_divider(c, 492, 16, 492, 466)

    # =========================================================================
    # Panel a: Thin-film geometry, equilibrium S-state & switching fields
    # =========================================================================
    sub_a = (
        "Permalloy 500 × 125 × 3 nm · "
        + math_span("M" + sub("s") + " = 800 kA/m, A" + sub("ex") + " = 13 pJ/m, α = 0.02")
    )
    panel_label(
        c,
        16,
        24,
        "a",
        "µMAG Standard Problem #4 geometry & protocol",
        subtitle=sub_a,
        subtitle_markup=True,
    )

    # Top-view Permalloy nanostrip (exact 4:1 aspect ratio: 304 x 76)
    sx, sy, sw, sh = 92.0, 98.0, 304.0, 76.0
    # Subtle thickness shadow hint (3 nm film edge)
    c.polygon(
        [(sx, sy), (sx + 8, sy - 6), (sx + sw + 8, sy - 6), (sx + sw, sy)],
        fill="fm_top",
        stroke="fm_stroke",
        stroke_width=0.9,
    )
    c.polygon(
        [(sx + sw, sy), (sx + sw + 8, sy - 6), (sx + sw + 8, sy + sh - 6), (sx + sw, sy + sh)],
        fill="fm_side",
        stroke="fm_stroke",
        stroke_width=0.9,
    )
    c.rect(sx, sy, sw, sh, fill="fm_fill", stroke="fm_stroke", stroke_width=1.4)

    # Iconic S-state magnetization vector field (symmetric edge canting +y at both x-ends)
    nx_arr, ny_arr = 9, 3
    for ix in range(nx_arr):
        u = (ix + 0.5) / nx_arr  # 0 .. 1
        # S-state canting angle peaks near x=0 and x=L_x (both tilted toward +y, ~38 deg)
        # and aligns almost horizontally (~3 deg) in the center
        edge_factor = math.exp(-((u - 0.04) / 0.16) ** 2) + math.exp(-((u - 0.96) / 0.16) ** 2)
        for iy in range(ny_arr):
            v = (iy + 0.5) / ny_arr  # 0 (top/+y) .. 1 (bottom/-y)
            # Slight y-variation for authentic flower-to-S closure near corners
            y_asym = 1.0 + 0.18 * (0.5 - v) * (1.0 if u < 0.5 else -1.0)
            angle_deg = min(46.0, (4.0 + 35.0 * edge_factor) * y_asym)
            px = sx + u * sw
            py = sy + v * sh
            spin_arrow(
                c,
                px,
                py,
                angle_deg,
                length=22.0,
                color="m",
                width=1.55,
                size="sm",
                opacity=0.92,
            )

    # Dimension callouts
    bracket_dim(
        c,
        sx,
        sy + sh,
        sx + sw,
        sy + sh,
        offset=16.0,
        label=math_span("L" + sub("x") + " = 500 nm", italic=False),
        math_label=False,
        color="ink_secondary",
        label_offset=12.0,
    )
    bracket_dim(
        c,
        sx,
        sy,
        sx,
        sy + sh,
        offset=14.0,
        label=math_span("L" + sub("y") + " = 125 nm", italic=False),
        math_label=False,
        color="ink_secondary",
        label_offset=8.0,
    )
    # Thickness callout at top-right isometric edge
    c.line(sx + sw + 10, sy - 6, sx + sw + 22, sy - 16, stroke="ink_muted", stroke_width=0.9)
    c.text(
        sx + sw + 25,
        sy - 13,
        math_span("d = 3 nm", italic=False),
        cls="fm-label-bold",
        fill="ink_secondary",
        size=10.4,
        raw_markup=True,
    )
    c.text(
        sx + sw + 25,
        sy - 0.5,
        "(" + math_span("ℓ" + sub("ex") + " = 5.69 nm") + ")",
        cls="fm-note",
        fill="ink_muted",
        size=9.5,
        raw_markup=True,
    )

    # Coordinate triad top-left above strip
    tx0, ty0 = 30.0, 82.0
    vector_arrow(c, tx0, ty0, tx0 + 24, ty0, color="axis", width=1.2, size="sm")
    vector_arrow(c, tx0, ty0, tx0, ty0 - 22, color="axis", width=1.2, size="sm")
    c.math_text(tx0 + 28, ty0 + 3, "x", fill="axis", size=10.5)
    c.math_text(tx0 - 4, ty0 - 26, "y", fill="axis", size=10.5)

    # Label for S-state above strip
    c.text(
        sx + sw * 0.5,
        sy - 14.0,
        "Equilibrium zero-field S-state (" + math_span("⟨m" + sub("x") + "⟩ ≈ 0.967, ⟨m" + sub("y") + "⟩ ≈ 0.126") + ")",
        cls="fm-note",
        fill="m",
        size=10.2,
        anchor="middle",
        raw_markup=True,
    )

    # ---- Lower-left: In-plane switching field compass (Field 1 vs Field 2) ----
    cx, cy = 148.0, 354.0
    r_cmp = 74.0
    c.circle(cx, cy, r_cmp, fill="surface_subtle", stroke="hairline", stroke_width=0.9)
    c.line(cx - r_cmp - 12, cy, cx + r_cmp + 16, cy, stroke="axis", stroke_width=0.95, dash="3,3")
    c.line(cx, cy - r_cmp - 12, cx, cy + r_cmp + 12, stroke="axis", stroke_width=0.95, dash="3,3")
    c.math_text(cx + r_cmp + 21, cy + 3.5, "+x", fill="axis", size=10.0)
    c.math_text(cx - r_cmp - 24, cy + 3.5, "−x", fill="axis", size=10.0)
    c.math_text(cx + 5, cy - r_cmp - 13, "+y", fill="axis", size=10.0)

    c.text(
        cx,
        248.0,
        "Applied switching fields (t ≥ 0)",
        cls="fm-label-bold",
        fill="ink",
        size=10.8,
        anchor="middle",
    )

    # Equilibrium S-state mean vector (+7.4 deg)
    th_s = math.radians(7.4)
    vector_arrow(
        c,
        cx,
        cy,
        cx + 58 * math.cos(th_s),
        cy - 58 * math.sin(th_s),
        color="m",
        width=2.1,
        size="sm",
    )
    c.text(
        cx + 42,
        cy - 18,
        math_span("⟨" + vec("m") + sub("S") + "⟩"),
        cls="fm-note",
        fill="m",
        size=10.5,
        raw_markup=True,
    )

    # Field 1 (Case A): (-24.6, +4.3) mT -> 170.08 deg (scaled r = 60)
    th1 = math.atan2(4.3, -24.6)
    x1, y1 = cx + 60 * math.cos(th1), cy - 60 * math.sin(th1)
    vector_arrow(c, cx, cy, x1, y1, color="H", width=2.2, size="md")
    c.text(
        cx - 68,
        cy - 42,
        "Field 1 (170°)",
        cls="fm-label-bold",
        fill="H",
        size=10.0,
        anchor="middle",
        halo=True,
    )
    c.text(
        cx - 68,
        cy - 29,
        "(−24.6, +4.3) mT",
        cls="fm-note",
        fill="H",
        size=9.2,
        anchor="middle",
        halo=True,
    )

    # Field 2 (Case B): (-35.5, -6.3) mT -> 190.06 deg (scaled r = 74)
    th2 = math.atan2(-6.3, -35.5)
    x2, y2 = cx + 74 * math.cos(th2), cy - 74 * math.sin(th2)
    vector_arrow(c, cx, cy, x2, y2, color="accent_warm", width=2.2, size="md")
    c.text(
        cx - 64,
        cy + 38,
        "Field 2 (190°)",
        cls="fm-label-bold",
        fill="accent_warm",
        size=10.0,
        anchor="middle",
        halo=True,
    )
    c.text(
        cx - 64,
        cy + 51,
        "(−35.5, −6.3) mT",
        cls="fm-note",
        fill="accent_warm",
        size=9.2,
        anchor="middle",
        halo=True,
    )

    # Subtle angle arc from +x to Field 1
    arc_arrow(c, cx, cy, 26.0, 0.0, -168.0, color="H", width=1.1, size="sm", opacity=0.75)

    # ---- Lower-right: Two-stage workflow cards ----
    fx, fw = 258.0, 218.0
    flow_node(
        c,
        fx,
        248.0,
        fw,
        78.0,
        "Stage 1 · Zero-field S-state",
        subtitle=[
            "Init: " + math_span(vec("m") + sub("0") + " = (1, 0.1, 0)/√1.01"),
            "Relax " + math_span(vec("B") + sub("ext") + " = 0") + " to equilibrium",
            "Gate: " + math_span("max|m×B" + sub("eff") + "| ≤ 10" + sup("−5") + "–10" + sup("−6") + " T"),
        ],
        accent="m",
        align="left",
        title_size=10.8,
        sub_size=9.3,
        sub_markup=True,
    )

    vector_arrow(
        c,
        fx + fw * 0.5,
        328.0,
        fx + fw * 0.5,
        352.0,
        color="ink_secondary",
        width=1.5,
        size="sm",
    )

    flow_node(
        c,
        fx,
        356.0,
        fw,
        96.0,
        "Stage 2 · Dynamic Reversal",
        subtitle=[
            "Apply Field 1 or Field 2 at " + math_span("t = 0"),
            "Integrate LLG (" + math_span("α = 0.02, γ" + sub("0") + " = 2.211×10" + sup("5")) + ")",
            "Track " + math_span("⟨m⟩(t), E(t)") + " over " + math_span("0 → 1.0 ns"),
            "Metric: zero-crossing " + math_span("t(⟨m" + sub("x") + "⟩ = 0)"),
        ],
        accent="H",
        align="left",
        title_size=10.8,
        sub_size=9.3,
        sub_markup=True,
    )

    # =========================================================================
    # Panel b: FDM GPU vs FEM GPU magnetostatic & mesh realization
    # =========================================================================
    sub_b = (
        "Shared continuum LLG & SI constants · contrasted spatial & demag operators (FP64 Strict)"
    )
    panel_label(
        c,
        510,
        24,
        "b",
        "FDM GPU vs. FEM GPU discretization",
        subtitle=sub_b,
    )

    # ---- Top subpanel: FDM GPU (Structured Cartesian + Newell FFT) ----
    c.text(
        516.0,
        74.0,
        "FDM GPU (" + _code("cuda_fdm") + ") · Structured Grid + Newell FFT",
        cls="fm-label-bold",
        fill="H",
        size=11.0,
        raw_markup=True,
    )
    # Draw crisp Cartesian grid (16 x 4 visual cells representing 200 x 50 x 1)
    gx, gy, gw, gh = 524.0, 90.0, 224.0, 56.0
    c.rect(gx, gy, gw, gh, fill="H_soft", stroke="H", stroke_width=1.35)
    for ix in range(1, 16):
        lx = gx + ix * (gw / 16.0)
        c.line(lx, gy, lx, gy + gh, stroke="H", stroke_width=0.55, opacity=0.45)
    for iy in range(1, 4):
        ly = gy + iy * (gh / 4.0)
        c.line(gx, ly, gx + gw, ly, stroke="H", stroke_width=0.55, opacity=0.45)
    # Highlight one active cell
    cw_cell, ch_cell = gw / 16.0, gh / 4.0
    c.rect(
        gx + 5 * cw_cell,
        gy + 1 * ch_cell,
        cw_cell,
        ch_cell,
        fill="H",
        stroke="ink",
        stroke_width=0.9,
        opacity=0.85,
    )
    c.text(
        gx + gw * 0.5,
        gy + gh + 15.0,
        "200 × 50 × 1 cells (Δ = 2.5 × 2.5 × 3 nm, 10 000 cells)",
        cls="fm-note",
        fill="ink_secondary",
        size=9.6,
        anchor="middle",
    )
    c.text(
        gx + gw * 0.5,
        gy + gh + 28.0,
        "No external airbox required · zero-padded 2N cuFFT",
        cls="fm-note",
        fill="ink_muted",
        size=9.2,
        anchor="middle",
    )

    # Equation / operator summary card for FDM
    flow_node(
        c,
        762.0,
        84.0,
        198.0,
        96.0,
        "Exact Newell Tensor",
        subtitle=[
            math_span(vec("H") + sub("d") + " = −ℱ" + sup("−1") + "[N̂ · ℱ(M)]"),
            "6-pt central stencil for ∇" + sup("2") + "m",
            "Relax: RK23 overdamped",
            "Run: RK45 fixed Δt = 0.2 ps",
        ],
        accent="H",
        align="left",
        title_size=10.4,
        sub_size=9.4,
        sub_markup=True,
    )

    # Horizontal divider between FDM and FEM subpanels
    panel_divider(c, 514, 206, 956, 206, dashed=True, opacity=0.5)

    # ---- Bottom subpanel: FEM GPU (Conforming Graded Airbox + P2 Potential) ----
    c.text(
        516.0,
        228.0,
        "FEM GPU (" + _code("fem_native_gpu") + ") · Shared Graded Airbox + P₂",
        cls="fm-label-bold",
        fill="accent_warm",
        size=11.0,
        raw_markup=True,
    )

    # Nested graded airbox with magnetic strip at center
    ax, ay, aw, ah = 524.0, 246.0, 224.0, 140.0
    acx, acy = ax + aw * 0.5, ay + ah * 0.5
    c.rect(ax, ay, aw, ah, fill="air_fill", stroke="air_stroke", stroke_width=1.4)
    # Mid grading ring
    mw, mh = 166.0, 92.0
    c.rect(acx - mw * 0.5, acy - mh * 0.5, mw, mh, fill="none", stroke="hairline", stroke_width=0.85, dash="3,2.5")
    # Inner magnetic strip
    bw, bh = 112.0, 28.0
    c.rect(acx - bw * 0.5, acy - bh * 0.5, bw, bh, fill="fm_fill", stroke="m", stroke_width=1.5)

    # Tetrahedral triangulation hints inside strip and airbox
    for k in range(1, 8):
        xk = acx - bw * 0.5 + k * (bw / 8.0)
        c.line(xk, acy - bh * 0.5, xk, acy + bh * 0.5, stroke="fm_stroke", stroke_width=0.55, opacity=0.65)
        c.line(
            acx - bw * 0.5 + (k - 1) * (bw / 8.0),
            acy - bh * 0.5,
            xk,
            acy + bh * 0.5,
            stroke="fm_stroke",
            stroke_width=0.5,
            opacity=0.5,
        )
    # Radial grading lines from strip corners/edges to airbox boundary
    strip_pts = [
        (acx - bw * 0.5, acy - bh * 0.5),
        (acx, acy - bh * 0.5),
        (acx + bw * 0.5, acy - bh * 0.5),
        (acx + bw * 0.5, acy + bh * 0.5),
        (acx, acy + bh * 0.5),
        (acx - bw * 0.5, acy + bh * 0.5),
    ]
    outer_pts = [
        (ax, ay),
        (acx, ay),
        (ax + aw, ay),
        (ax + aw, ay + ah),
        (acx, ay + ah),
        (ax, ay + ah),
    ]
    for p1, p2 in zip(strip_pts, outer_pts):
        c.line(p1[0], p1[1], p2[0], p2[1], stroke="hairline", stroke_width=0.7, opacity=0.75)

    # Smooth dipolar stray field loops in airbox (clipped)
    air_clip = c.add_clip_rect(ax + 1, ay + 1, aw - 2, ah - 2)
    with c.layer(clip_path=air_clip):
        for r_loop in (46.0, 72.0):
            for sign in (-1.0, 1.0):
                pts = []
                for k in range(12, 69):
                    th = math.pi * k / 80.0
                    rad = r_loop * (math.sin(th) ** 2)
                    pts.append((acx + rad * math.cos(th), acy + sign * rad * math.sin(th) * 0.78))
                c.path(
                    curve_path(pts),
                    stroke="flux",
                    stroke_width=1.05,
                    dash="4,3",
                    opacity=0.72,
                    marker_end=c.marker_url("flux", size="sm"),
                )

    c.text(
        ax + 6.0,
        ay + 13.0,
        math_span("Ω" + sub("air"), italic=False) + ": 700×250×250 nm",
        cls="fm-note",
        fill="air_stroke",
        size=9.1,
        raw_markup=True,
        halo=True,
    )
    c.text(
        ax + aw - 6.0,
        ay + ah - 6.0,
        "Robin BC: " + math_span("∂" + sub("n") + "φ + φ/r = 0"),
        cls="fm-note",
        fill="flux",
        size=9.0,
        anchor="end",
        raw_markup=True,
        halo=True,
    )
    c.text(
        acx,
        ay + ah + 15.0,
        _code("all_tet") + " " + math_span("h" + sub("max") + " = 3 nm") + " (138 301 tets, 26 170 nodes)",
        cls="fm-note",
        fill="ink_secondary",
        size=9.5,
        anchor="middle",
        raw_markup=True,
    )
    c.text(
        acx,
        ay + ah + 28.0,
        "Airbox grading " + math_span("h" + sub("max,air") + " = 20 nm, g = 1.7") + " · 193 298 " + math_span("P" + sub("2"), italic=False) + " DOFs",
        cls="fm-note",
        fill="ink_muted",
        size=9.2,
        anchor="middle",
        raw_markup=True,
    )

    # Equation / operator summary card for FEM
    flow_node(
        c,
        762.0,
        246.0,
        198.0,
        140.0,
        "Quadratic Poisson (P₂)",
        subtitle=[
            math_span("−∇²φ = −∇·M") + " in " + math_span("Ω" + sub("m")),
            math_span("−∇²φ = 0") + " in " + math_span("Ω" + sub("air")),
            math_span(vec("H") + sub("d") + " = −∇φ") + " (P₂ → P₁)",
            "Direct GPU Cholesky (cuDSS)",
            "Relax: PG-BB (106 steps, 23 s)",
            "Run: Adaptive RK45 (tol 10" + sup("−7") + ")",
        ],
        accent="accent_warm",
        align="left",
        title_size=10.4,
        sub_size=9.4,
        sub_markup=True,
    )


def generate_all(out_dir: Path | str = DEFAULT_DIAGRAMS_DIR) -> list[tuple[Path, Path]]:
    """Generate the SP4 geometry & discretization schematic SVG pair."""
    return [
        write_themed_svg(
            "sp4-geometry-and-protocol",
            _draw_sp4_geometry_and_protocol,
            width=980,
            height=478,
            title="µMAG Standard Problem #4 Geometry, Two-Stage Protocol, and FDM vs. FEM Discretization",
            desc=(
                "Two-panel scientific schematic of NIST µMAG Standard Problem 4 in FullMag: "
                "(a) 500 x 125 x 3 nm Permalloy thin film in its zero-field equilibrium S-state "
                "with in-plane Field 1 (-24.6, +4.3, 0) mT and Field 2 (-35.5, -6.3, 0) mT switching "
                "vectors and two-stage relaxation-to-dynamics protocol; (b) side-by-side contrast of "
                "FDM GPU structured Cartesian Newell FFT convolution (200 x 50 x 1 cells, no airbox) "
                "versus FEM GPU conforming graded airbox Poisson-Robin discretization with quadratic "
                "P2 scalar potential (193 298 DOFs) and direct GPU cuDSS factorization."
            ),
            out_dir=out_dir,
        )
    ]


if __name__ == "__main__":
    pairs = generate_all()
    for lp, dp in pairs:
        print("Wrote:", lp, dp)
