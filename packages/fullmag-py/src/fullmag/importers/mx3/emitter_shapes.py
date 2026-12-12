"""CSG geometry, texture, ObjectRegion, and inter-region coupling emitters."""

from __future__ import annotations

import math

from .emitter_drives import _emit_b_ext_vector_drive, _negate_mx3_vector
from .interpreter import Mx3ModelState, RegionDef, UnsupportedItem
from .values import Mx3Config, Mx3Shape, Mx3Vector, TimeExpr, fmt_float, is_time_dependent

_REGION_MATERIAL_ATTR_MAP: dict[str, str] = {
    "msat": "Ms",
    "aex": "Aex",
    "alpha": "Alpha",
}

_REGION_UNSUPPORTED_PARAMS = frozenset(
    {
        "ku1",
        "ku2",
        "anisu",
        "kc1",
        "kc2",
        "kc3",
        "anisc1",
        "anisc2",
        "dind",
        "dbulk",
        "temp",
        "nodemagspins",
        "b1",
        "b2",
        "j",
        "pol",
        "xi",
        "lambda",
        "epsilonprime",
        "fixedlayer",
        "freelayerthickness",
        "j_oersted",
    }
)

_EMPTY_SHAPE = "__FULLMAG_EMPTY_SHAPE__"


def _max_shape_translation(shape: Mx3Shape) -> float:
    if shape.kind == "Transl" and len(shape.children) == 1:
        dx, dy, dz = (float(v) for v in shape.args)
        return math.sqrt(dx * dx + dy * dy + dz * dz) + _max_shape_translation(shape.children[0])
    if shape.children:
        return max((_max_shape_translation(c) for c in shape.children), default=0.0)
    return 0.0


def _has_inf_dim(shape: Mx3Shape) -> bool:
    if shape.kind in {"Cuboid", "Rect", "Square", "Circle", "Cylinder", "Ellipsoid", "Ellipse"}:
        return any(math.isinf(float(v)) and float(v) > 0.0 for v in shape.args)
    return any(_has_inf_dim(c) for c in shape.children)


def _resolve_pos_dim(raw_val: float, inf_bound: float) -> float | None:
    if math.isnan(raw_val) or raw_val <= 0.0:
        return None
    if math.isinf(raw_val):
        return inf_bound
    return raw_val


def _clip_range(
    a: float, b: float, half_len: float
) -> tuple[float, float] | None:
    lo = -half_len if (math.isinf(a) and a < 0) else max(-half_len, a)
    hi = half_len if (math.isinf(b) and b > 0) else min(half_len, b)
    if lo >= hi:
        return None
    return (lo, hi)


def _shape_region_whitelist_issue(shape: Mx3Shape) -> str | None:
    """Return None if shape lowers cleanly into Fullmag ObjectRegion, else reason."""
    k = shape.kind
    if k in {"Universe", "Cuboid", "Rect", "Square", "Circle", "Cylinder", "XRange", "YRange", "ZRange", "Layer", "Layers", "Cell"}:
        return None
    if k == "Ellipsoid":
        rx, ry, rz = (0.5 * float(v) for v in shape.args)
        if rx == ry == rz:
            return None
        return "non-spherical Ellipsoid is rejected by Fullmag ObjectRegion (spherical only)"
    if k == "Ellipse":
        rx, ry = (0.5 * float(v) for v in shape.args)
        if rx == ry:
            return None
        return "anisotropic Ellipse is rejected by Fullmag ObjectRegion"
    if k == "Transl" and len(shape.children) == 1:
        return _shape_region_whitelist_issue(shape.children[0])
    if k in {"Add", "Sub", "Intersect"} and len(shape.children) == 2:
        left = _shape_region_whitelist_issue(shape.children[0])
        if left is not None:
            return left
        return _shape_region_whitelist_issue(shape.children[1])
    if k == "Inverse" and len(shape.children) == 1:
        return _shape_region_whitelist_issue(shape.children[0])
    return f"shape '{k}' is outside Fullmag ObjectRegion whitelist (Box/Cylinder/Sphere/Translate/Union/Difference/Intersection)"


def _emit_shape_expr(
    shape: Mx3Shape,
    world_size: tuple[float, float, float],
    cell_size: tuple[float, float, float],
    grid_size: tuple[int, int, int],
    *,
    line: int,
    unsupported: list[UnsupportedItem],
    in_region: bool = False,
    inf_bound: float | None = None,
) -> str | None:
    """Convert an Mx3Shape AST into canonical Fullmag geometry expression source."""
    lx, ly, lz = world_size
    cx, cy, cz = cell_size
    nx, ny, nz = grid_size
    k = shape.kind
    is_root = inf_bound is None
    if is_root:
        diag = math.sqrt(lx * lx + ly * ly + lz * lz)
        bound = max(lx, ly, lz, diag, 1e-9) * 4.0 + 2.0 * _max_shape_translation(shape)
        res = _emit_shape_expr(
            shape,
            world_size,
            cell_size,
            grid_size,
            line=line,
            unsupported=unsupported,
            in_region=in_region,
            inf_bound=bound,
        )
        if res is not None and res != _EMPTY_SHAPE and _has_inf_dim(shape):
            return f"({res} & fm.Box(({fmt_float(lx)}, {fmt_float(ly)}, {fmt_float(lz)})))"
        return res
    bound = inf_bound

    if k == "Universe":
        if lx <= 0.0 or ly <= 0.0 or lz <= 0.0:
            return _EMPTY_SHAPE
        return f"fm.Box(({fmt_float(lx)}, {fmt_float(ly)}, {fmt_float(lz)}))"
    if k == "Cuboid":
        sx = _resolve_pos_dim(float(shape.args[0]), bound)
        sy = _resolve_pos_dim(float(shape.args[1]), bound)
        sz = _resolve_pos_dim(float(shape.args[2]), bound)
        if sx is None or sy is None or sz is None:
            return _EMPTY_SHAPE
        return f"fm.Box(({fmt_float(sx)}, {fmt_float(sy)}, {fmt_float(sz)}))"
    if k == "Rect":
        sx = _resolve_pos_dim(float(shape.args[0]), bound)
        sy = _resolve_pos_dim(float(shape.args[1]), bound)
        if sx is None or sy is None or lz <= 0.0:
            return _EMPTY_SHAPE
        return f"fm.Box(({fmt_float(sx)}, {fmt_float(sy)}, {fmt_float(lz)}))"
    if k == "Square":
        s = _resolve_pos_dim(float(shape.args[0]), bound)
        if s is None or lz <= 0.0:
            return _EMPTY_SHAPE
        return f"fm.Box(({fmt_float(s)}, {fmt_float(s)}, {fmt_float(lz)}))"
    if k == "Circle":
        d = _resolve_pos_dim(float(shape.args[0]), bound)
        if d is None or lz <= 0.0:
            return _EMPTY_SHAPE
        return f"fm.Cylinder({fmt_float(0.5 * d)}, {fmt_float(lz)})"
    if k == "Cylinder":
        d = _resolve_pos_dim(float(shape.args[0]), bound)
        h = _resolve_pos_dim(float(shape.args[1]), bound)
        if d is None or h is None:
            return _EMPTY_SHAPE
        return f"fm.Cylinder({fmt_float(0.5 * d)}, {fmt_float(h)})"
    if k == "Ellipsoid":
        dx = _resolve_pos_dim(float(shape.args[0]), bound)
        dy = _resolve_pos_dim(float(shape.args[1]), bound)
        dz = _resolve_pos_dim(float(shape.args[2]), bound)
        if dx is None or dy is None or dz is None:
            return _EMPTY_SHAPE
        rx, ry, rz = 0.5 * dx, 0.5 * dy, 0.5 * dz
        if rx == ry == rz:
            return f"fm.Sphere({fmt_float(rx)})"
        return f"fm.Ellipsoid({fmt_float(rx)}, {fmt_float(ry)}, {fmt_float(rz)})"
    if k == "Ellipse":
        dx = _resolve_pos_dim(float(shape.args[0]), bound)
        dy = _resolve_pos_dim(float(shape.args[1]), bound)
        if dx is None or dy is None or lz <= 0.0:
            return _EMPTY_SHAPE
        rx, ry = 0.5 * dx, 0.5 * dy
        if rx == ry:
            return f"fm.Cylinder({fmt_float(rx)}, {fmt_float(lz)})"
        return f"fm.Ellipse({fmt_float(rx)}, {fmt_float(ry)}, {fmt_float(lz)})"
    if k == "Cone":
        r = 0.5 * float(shape.args[0])
        h = float(shape.args[1])
        if r <= 0.0 or h == 0.0:
            return _EMPTY_SHAPE
        if h > 0:
            return (
                f"fm.Cone(radius_bottom={fmt_float(r)}, radius_top=0.0, "
                f"height={fmt_float(h)}).translate((0.0, 0.0, {fmt_float(0.5 * h)}))"
            )
        return (
            f"fm.Cone(radius_bottom=0.0, radius_top={fmt_float(r)}, "
            f"height={fmt_float(abs(h))}).translate((0.0, 0.0, {fmt_float(0.5 * h)}))"
        )
    if k in {"XRange", "YRange", "ZRange"}:
        a, b = float(shape.args[0]), float(shape.args[1])
        half = {"XRange": 0.5 * lx, "YRange": 0.5 * ly, "ZRange": 0.5 * lz}[k]
        clipped = _clip_range(a, b, half)
        if clipped is None:
            unsupported.append(
                UnsupportedItem(line, f"{k}({a}, {b})", k, "empty clipped range outside universe", "partial")
            )
            return None
        lo, hi = clipped
        span = hi - lo
        mid = 0.5 * (lo + hi)
        if k == "XRange":
            box = f"fm.Box(({fmt_float(span)}, {fmt_float(ly)}, {fmt_float(lz)}))"
            return box if mid == 0.0 else f"{box}.translate(({fmt_float(mid)}, 0.0, 0.0))"
        if k == "YRange":
            box = f"fm.Box(({fmt_float(lx)}, {fmt_float(span)}, {fmt_float(lz)}))"
            return box if mid == 0.0 else f"{box}.translate((0.0, {fmt_float(mid)}, 0.0))"
        box = f"fm.Box(({fmt_float(lx)}, {fmt_float(ly)}, {fmt_float(span)}))"
        return box if mid == 0.0 else f"{box}.translate((0.0, 0.0, {fmt_float(mid)}))"
    if k in {"Layer", "Layers"}:
        a = int(shape.args[0])
        b = a + 1 if k == "Layer" else int(shape.args[1])
        z0 = (-0.5 * nz + a) * cz
        z1 = (-0.5 * nz + b) * cz
        span = z1 - z0
        mid = 0.5 * (z0 + z1)
        if span <= 0:
            unsupported.append(
                UnsupportedItem(line, f"{k}(...)", k, "empty layer range", "partial")
            )
            return None
        box = f"fm.Box(({fmt_float(lx)}, {fmt_float(ly)}, {fmt_float(span)}))"
        return box if mid == 0.0 else f"{box}.translate((0.0, 0.0, {fmt_float(mid)}))"
    if k == "Cell":
        ix, iy, iz = int(shape.args[0]), int(shape.args[1]), int(shape.args[2])
        xc = (-0.5 * nx + ix + 0.5) * cx
        yc = (-0.5 * ny + iy + 0.5) * cy
        zc = (-0.5 * nz + iz + 0.5) * cz
        return (
            f"fm.Box(({fmt_float(cx)}, {fmt_float(cy)}, {fmt_float(cz)}))."
            f"translate(({fmt_float(xc)}, {fmt_float(yc)}, {fmt_float(zc)}))"
        )
    if k == "Triangle":
        x0, y0, x1, y1, x2, y2 = (float(v) for v in shape.args)
        verts = f"[({fmt_float(x0)}, {fmt_float(y0)}), ({fmt_float(x1)}, {fmt_float(y1)}), ({fmt_float(x2)}, {fmt_float(y2)})]"
        return f"fm.PolygonPrism({verts}, {fmt_float(lz)})"
    if k == "EqTriangle":
        s = float(shape.args[0])
        if s <= 0.0 or lz <= 0.0:
            return _EMPTY_SHAPE
        h = s * math.sqrt(3.0) / 2.0
        verts = (
            f"[({fmt_float(-0.5 * s)}, {fmt_float(-h / 3.0)}), "
            f"({fmt_float(0.5 * s)}, {fmt_float(-h / 3.0)}), "
            f"(0.0, {fmt_float(2.0 * h / 3.0)})]"
        )
        return f"fm.PolygonPrism({verts}, {fmt_float(lz)})"
    if k == "Diamond":
        sx, sy = (0.5 * float(v) for v in shape.args)
        if sx <= 0.0 or sy <= 0.0 or lz <= 0.0:
            return _EMPTY_SHAPE
        verts = f"[({fmt_float(sx)}, 0.0), (0.0, {fmt_float(sy)}), ({fmt_float(-sx)}, 0.0), (0.0, {fmt_float(-sy)})]"
        return f"fm.PolygonPrism({verts}, {fmt_float(lz)})"
    if k == "Hexagon":
        s = float(shape.args[0])
        if s <= 0.0 or lz <= 0.0:
            return _EMPTY_SHAPE
        pts = [(s * math.cos(i * math.pi / 3.0), s * math.sin(i * math.pi / 3.0)) for i in range(6)]
        verts = "[" + ", ".join(f"({fmt_float(px)}, {fmt_float(py)})" for px, py in pts) + "]"
        return f"fm.PolygonPrism({verts}, {fmt_float(lz)})"
    if k in {"Add", "Sub", "Intersect", "Xor"} and len(shape.children) == 2:
        left = _emit_shape_expr(
            shape.children[0], world_size, cell_size, grid_size, line=line, unsupported=unsupported, in_region=in_region, inf_bound=bound
        )
        right = _emit_shape_expr(
            shape.children[1], world_size, cell_size, grid_size, line=line, unsupported=unsupported, in_region=in_region, inf_bound=bound
        )
        if left is None or right is None:
            return None
        if k == "Add":
            if left == _EMPTY_SHAPE and right == _EMPTY_SHAPE:
                return _EMPTY_SHAPE
            if left == _EMPTY_SHAPE:
                return right
            if right == _EMPTY_SHAPE:
                return left
        elif k == "Sub":
            if left == _EMPTY_SHAPE:
                return _EMPTY_SHAPE
            if right == _EMPTY_SHAPE:
                return left
        elif k == "Intersect":
            if left == _EMPTY_SHAPE or right == _EMPTY_SHAPE:
                return _EMPTY_SHAPE
        elif k == "Xor":
            if left == _EMPTY_SHAPE and right == _EMPTY_SHAPE:
                return _EMPTY_SHAPE
            if left == _EMPTY_SHAPE:
                return right
            if right == _EMPTY_SHAPE:
                return left
        op = {"Add": "|", "Sub": "-", "Intersect": "&", "Xor": "^"}[k]
        return f"({left} {op} {right})"
    if k == "Inverse" and len(shape.children) == 1:
        inner = _emit_shape_expr(
            shape.children[0], world_size, cell_size, grid_size, line=line, unsupported=unsupported, in_region=in_region, inf_bound=bound
        )
        if inner is None:
            return None
        if inner == _EMPTY_SHAPE:
            return f"fm.Box(({fmt_float(lx)}, {fmt_float(ly)}, {fmt_float(lz)}))"
        return f"(fm.Box(({fmt_float(lx)}, {fmt_float(ly)}, {fmt_float(lz)})) - {inner})"
    if k == "Transl" and len(shape.children) == 1:
        inner = _emit_shape_expr(
            shape.children[0], world_size, cell_size, grid_size, line=line, unsupported=unsupported, in_region=in_region, inf_bound=bound
        )
        if inner is None or inner == _EMPTY_SHAPE:
            return inner
        dx, dy, dz = (float(v) for v in shape.args)
        return f"{inner}.translate(({fmt_float(dx)}, {fmt_float(dy)}, {fmt_float(dz)}))"
    if k in {"RotX", "RotY", "RotZ"} and len(shape.children) == 1:
        inner = _emit_shape_expr(
            shape.children[0], world_size, cell_size, grid_size, line=line, unsupported=unsupported, in_region=in_region, inf_bound=bound
        )
        if inner is None or inner == _EMPTY_SHAPE:
            return inner
        axis = {
            "RotX": "(1.0, 0.0, 0.0)",
            "RotY": "(0.0, 1.0, 0.0)",
            "RotZ": "(0.0, 0.0, 1.0)",
        }[k]
        deg = math.degrees(float(shape.args[0]))
        return f"{inner}.rotate(axis={axis}, angle_deg={fmt_float(deg)})"
    if k == "Scale" and len(shape.children) == 1:
        sx, sy, sz = (float(v) for v in shape.args)
        if sx <= 0.0 or sy <= 0.0 or sz <= 0.0:
            unsupported.append(
                UnsupportedItem(
                    line,
                    f"Scale({sx}, {sy}, {sz})",
                    "Scale",
                    "Fullmag shape.scale() requires strictly positive factors (no negative mirroring)",
                    "unsupported",
                )
            )
            return None
        inner = _emit_shape_expr(
            shape.children[0], world_size, cell_size, grid_size, line=line, unsupported=unsupported, in_region=in_region, inf_bound=bound
        )
        if inner is None or inner == _EMPTY_SHAPE:
            return inner
        return f"{inner}.scale({fmt_float(sx)}, {fmt_float(sy)}, {fmt_float(sz)})"
    if k == "Repeat" and len(shape.children) == 1:
        inner = _emit_shape_expr(
            shape.children[0], world_size, cell_size, grid_size, line=line, unsupported=unsupported, in_region=in_region, inf_bound=bound
        )
        if inner is None or inner == _EMPTY_SHAPE:
            return inner
        px, py, pz = (float(v) for v in shape.args)
        rep_nx = (max(1, 2 * math.ceil(lx / px) + 1)) if px > 0 else 1
        rep_ny = (max(1, 2 * math.ceil(ly / py) + 1)) if py > 0 else 1
        rep_nz = (max(1, 2 * math.ceil(lz / pz) + 1)) if pz > 0 else 1
        return (
            f"({inner}.array_3d(nx={rep_nx}, ny={rep_ny}, nz={rep_nz}, "
            f"dx={fmt_float(px)}, dy={fmt_float(py)}, dz={fmt_float(pz)}, "
            f"direction=('symmetric', 'symmetric', 'symmetric')) & "
            f"fm.Box(({fmt_float(lx)}, {fmt_float(ly)}, {fmt_float(lz)})))"
        )

    unsupported.append(
        UnsupportedItem(
            line,
            f"{k}(...)",
            k,
            f"MuMax3 shape '{k}' has no direct Fullmag CSG primitive equivalent",
            "unsupported",
        )
    )
    return None


def _emit_stage_magnetization_reset(
    lines: list[str],
    cfg: object,
    state: Mx3ModelState,
    world_size: tuple[float, float, float],
    cell: tuple[float, float, float],
    line: int,
    unsupported: list[UnsupportedItem],
) -> None:
    """A repeated Uniform(...) is an explicit reset even when the direction matches."""
    if (
        isinstance(cfg, Mx3Config)
        and cfg.kind == "Uniform"
        and not cfg.transforms
        and not cfg.overlays
        and all(isinstance(v, (int, float)) and math.isfinite(v) for v in cfg.args)
        and any(cfg.args)
        and not state.m_in_shape_ops
        and not any(region.texture is not None for region in state.regions.values())
    ):
        expr = _emit_texture_expr(cfg, world_size, cell, line=line, unsupported=unsupported)
        lines.append(f"body.m = {expr}")
        return
    unsupported.append(
        UnsupportedItem(
            line,
            "m = ... (between stages)",
            "m",
            "mid-pipeline reset requires a finite nonzero Uniform(...) without transforms or regional textures",
            "unsupported",
        )
    )


def _emit_texture_expr(
    cfg: Mx3Config,
    world_size: tuple[float, float, float],
    cell_size: tuple[float, float, float],
    *,
    line: int,
    unsupported: list[UnsupportedItem],
) -> str | None:
    lx, ly, _ = world_size
    cx, cy, _ = cell_size
    core_r = 2.0 * min(cx, cy)
    k = cfg.kind
    expr: str | None = None

    if k == "Uniform":
        mx, my, mz = (float(v) for v in cfg.args)
        expr = f"fm.texture.uniform({fmt_float(mx)}, {fmt_float(my)}, {fmt_float(mz)})"
    elif k == "RandomMag":
        expr = "fm.texture.random(seed=0)"
    elif k == "RandomMagSeed":
        expr = f"fm.texture.random(seed={int(cfg.args[0])})"
    elif k == "Vortex":
        circ, pol = int(cfg.args[0]), int(cfg.args[1])
        expr = f"fm.texture.vortex(circulation={circ}, core_polarity={pol}, core_radius={fmt_float(core_r)})"
    elif k == "Antivortex":
        circ, pol = int(cfg.args[0]), int(cfg.args[1])
        expr = f"fm.texture.antivortex(circulation={circ}, core_polarity={pol}, core_radius={fmt_float(core_r)})"
    elif k in {"BlochSkyrmion", "NeelSkyrmion"}:
        charge, pol = int(cfg.args[0]), int(cfg.args[1])
        fn = "bloch_skyrmion" if k == "BlochSkyrmion" else "neel_skyrmion"
        radius = max(0.25 * min(lx, ly), 4.0 * min(cx, cy))
        wall_w = 8.0 * min(cx, cy)
        expr = (
            f"fm.texture.{fn}(radius={fmt_float(radius)}, wall_width={fmt_float(wall_w)}, "
            f"chirality={charge}, core_polarity={pol})"
        )
    elif k == "TwoDomain":
        mx1, my1, mz1, wx, wy, wz, mx2, my2, mz2 = (float(v) for v in cfg.args)
        if (mx1 == 0.0 and my1 == 0.0 and mz1 == 0.0) or (mx2 == 0.0 and my2 == 0.0 and mz2 == 0.0):
            unsupported.append(
                UnsupportedItem(
                    line,
                    "TwoDomain(...)",
                    "TwoDomain",
                    "Fullmag two_domain requires non-zero left and right domain magnetization vectors",
                    "unsupported",
                )
            )
            return None
        if wx == 0.0 and wy == 0.0 and wz == 0.0:
            lnorm = math.sqrt(mx1 * mx1 + my1 * my1 + mz1 * mz1)
            ux, uy, uz = mx1 / lnorm, my1 / lnorm, mz1 / lnorm
            wx_emit, wy_emit, wz_emit = (1.0, 0.0, 0.0) if abs(ux) < 0.9 else (0.0, 1.0, 0.0)
            expr = (
                f"fm.texture.two_domain("
                f"({fmt_float(mx1)}, {fmt_float(my1)}, {fmt_float(mz1)}), "
                f"({fmt_float(mx2)}, {fmt_float(my2)}, {fmt_float(mz2)}), "
                f"({fmt_float(wx_emit)}, {fmt_float(wy_emit)}, {fmt_float(wz_emit)}), "
                f'normal_axis="x", '
                f"sharp=True)"
            )
            unsupported.append(
                UnsupportedItem(
                    line,
                    "TwoDomain(...)",
                    "TwoDomain",
                    "MuMax3 TwoDomain with zero wall vector (0,0,0) lowered to sharp domain boundary (wall substituted at x=0)",
                    "partial",
                )
            )
        else:
            expr = (
                f"fm.texture.two_domain("
                f"({fmt_float(mx1)}, {fmt_float(my1)}, {fmt_float(mz1)}), "
                f"({fmt_float(mx2)}, {fmt_float(my2)}, {fmt_float(mz2)}), "
                f"({fmt_float(wx)}, {fmt_float(wy)}, {fmt_float(wz)}), "
                f'normal_axis="x", '
                f"wall_width={fmt_float(2.0 * cx)})"
            )
            unsupported.append(
                UnsupportedItem(
                    line,
                    "TwoDomain(...)",
                    "TwoDomain",
                    "MuMax3 TwoDomain uses Gaussian wall profile exp(-(x/(2*dx))^2) whereas Fullmag uses tanh profile",
                    "partial",
                )
            )
    elif k == "VortexWall":
        ml, mr, circ, pol = float(cfg.args[0]), float(cfg.args[1]), int(cfg.args[2]), int(cfg.args[3])
        expr = (
            f"fm.texture.vortex_wall(wall_half_width={fmt_float(4.0 * cx)}, "
            f"left_mx={fmt_float(ml)}, right_mx={fmt_float(mr)}, "
            f"circulation={circ}, core_polarity={pol}, core_radius={fmt_float(core_r)})"
        )
    elif k == "Helical":
        q = cfg.args[0]
        qx, qy, qz = float(q[0]), float(q[1]), float(q[2])
        qnorm = math.sqrt(qx * qx + qy * qy + qz * qz)
        if qnorm > 0.0:
            ux, uy, uz = qx / qnorm, qy / qnorm, qz / qnorm
            if abs(uz) >= 1.0 - 1e-12:
                ua, ub = (1.0, 0.0, 0.0), (0.0, 1.0, 0.0)
            else:
                p = math.sqrt(max(0.0, 1.0 - uz * uz))
                ua = (ux * uz / p, uy * uz / p, (uz * uz - 1.0) / p)
                ub = (-uy / p, ux / p, 0.0)
        else:
            ua, ub = (1.0, 0.0, 0.0), (0.0, 1.0, 0.0)
        expr = (
            f"fm.texture.helical(({fmt_float(qx)}, {fmt_float(qy)}, {fmt_float(qz)}), "
            f"e1=({fmt_float(ua[0])}, {fmt_float(ua[1])}, {fmt_float(ua[2])}), "
            f"e2=({fmt_float(ub[0])}, {fmt_float(ub[1])}, {fmt_float(ub[2])}))"
        )
    elif k == "Conical":
        q, axis, angle = cfg.args
        expr = (
            f"fm.texture.conical(({fmt_float(q[0])}, {fmt_float(q[1])}, {fmt_float(q[2])}), "
            f"cone_axis=({fmt_float(axis[0])}, {fmt_float(axis[1])}, {fmt_float(axis[2])}), "
            f"cone_angle_rad={fmt_float(float(angle))})"
        )
    elif k == "HopfionCompactSupport":
        r_maj, r_min = float(cfg.args[0]), float(cfg.args[1])
        expr = f"fm.texture.hopfion_compact_support({fmt_float(r_maj)}, {fmt_float(r_min)})"
    else:
        unsupported.append(
            UnsupportedItem(
                line,
                f"{k}(...)",
                k,
                f"MuMax3 Config '{k}' has no direct Fullmag PresetTexture equivalent",
                "unsupported",
            )
        )
        return None

    for tr_kind, tr_args in cfg.transforms:
        if tr_kind == "Transl":
            dx, dy, dz = (float(v) for v in tr_args)
            expr = f"{expr}.translate({fmt_float(dx)}, {fmt_float(dy)}, {fmt_float(dz)})"
        elif tr_kind == "RotZ":
            expr = f"{expr}.rotate_z({fmt_float(float(tr_args[0]))})"
        elif tr_kind == "Scale":
            sx, sy, sz = (float(v) for v in tr_args)
            if sx <= 0.0 or sy <= 0.0 or sz <= 0.0:
                unsupported.append(
                    UnsupportedItem(
                        line,
                        f"Config.Scale({sx}, {sy}, {sz})",
                        "Config.Scale",
                        "Fullmag PresetTexture.scale requires positive scale factors",
                        "unsupported",
                    )
                )
            else:
                expr = f"{expr}.scale({fmt_float(sx)}, {fmt_float(sy)}, {fmt_float(sz)})"

    if cfg.overlays:
        unsupported.append(
            UnsupportedItem(
                line,
                "Config.Add(...)",
                "Config.Add",
                "weighted Config.Add(...) superposition is not supported on Fullmag PresetTexture",
                "partial",
            )
        )
    return expr


def _is_nonzero_b_ext(bv: Any) -> bool:
    if isinstance(bv, Mx3Vector):
        if is_time_dependent(bv):
            return True
        tup = bv.as_float_tuple()
        return tup is not None and (tup[0] != 0.0 or tup[1] != 0.0 or tup[2] != 0.0)
    return False


def _emit_regions_and_couplings(
    lines: list[str],
    state: Mx3ModelState,
    world_size: tuple[float, float, float],
    cell: tuple[float, float, float],
    grid: tuple[int, int, int],
    unsupported: list[UnsupportedItem],
    *,
    region_overrides: dict[int, dict[str, Any]] | None = None,
    global_b_ext: Any = None,
    global_b_ext_varies: bool = False,
    global_frozen: bool = False,
    blockers: list[str] | None = None,
) -> tuple[dict[int, str], list[str]]:
    target_blockers = blockers if blockers is not None else state.blockers
    overrides_by_rid = (
        region_overrides
        if region_overrides is not None
        else {rid: rdef.params for rid, rdef in state.regions.items() if rdef.params}
    )

    def _record_skipped_region_effects(rid_num: int, rdef_obj: RegionDef) -> None:
        r_params = overrides_by_rid.get(rid_num, rdef_obj.params)
        if r_params:
            p_list = ", ".join(sorted(r_params))
            unsupported.append(
                UnsupportedItem(
                    rdef_obj.line,
                    f"Region {rid_num} params ({p_list})",
                    "SetRegion",
                    f"per-region parameter overrides ({p_list}) skipped because region {rid_num} shape could not be lowered to ObjectRegion",
                    "unsupported",
                )
            )
        if rdef_obj.texture is not None:
            unsupported.append(
                UnsupportedItem(
                    rdef_obj.line,
                    f"m.SetRegion({rid_num}, ...)",
                    "m.SetRegion",
                    f"per-region magnetization texture skipped because region {rid_num} shape could not be lowered to ObjectRegion",
                    "unsupported",
                )
            )

    r0_def = state.regions.get(0)
    emit_reg_0 = (
        r0_def is not None
        and (bool(overrides_by_rid.get(0)) or r0_def.texture is not None)
    )

    painted_shapes: dict[int, tuple[Mx3Shape, int]] = {}
    paint_ops = state.region_paint_ops
    if paint_ops:
        paint_indices_by_rid: dict[int, list[int]] = {}
        for p_idx, (p_rid, _p_shape, _p_line) in enumerate(paint_ops):
            paint_indices_by_rid.setdefault(p_rid, []).append(p_idx)
        for rid, indices in paint_indices_by_rid.items():
            if rid == 0 and not emit_reg_0:
                continue
            acc: Mx3Shape | None = None
            prev_idx = -1
            for idx in indices:
                p_shape = paint_ops[idx][1]
                if acc is not None:
                    for m_idx in range(prev_idx + 1, idx):
                        m_rid, m_shape, _ = paint_ops[m_idx]
                        if m_rid != rid:
                            acc = Mx3Shape("Sub", children=(acc, m_shape))
                acc = p_shape if acc is None else Mx3Shape("Add", children=(acc, p_shape))
                prev_idx = idx
            assert acc is not None
            if rid != 0 and not emit_reg_0:
                for m_idx in range(prev_idx + 1, len(paint_ops)):
                    m_rid, m_shape, _ = paint_ops[m_idx]
                    if m_rid == 0:
                        acc = Mx3Shape("Sub", children=(acc, m_shape))
            painted_shapes[rid] = (acc, prev_idx + 1)

    emitted_regions: dict[int, str] = {}
    unfrozen_vars: list[str] = []
    candidate_items: list[tuple[int, int, RegionDef, Mx3Shape]] = []
    for rid, rdef in state.regions.items():
        if rid == 0 and not emit_reg_0:
            continue
        if rid != 0 and not getattr(rdef, "has_geometry", True):
            continue
        if rid in painted_shapes:
            eff_shape, prio = painted_shapes[rid]
        else:
            eff_shape, prio = rdef.shape, (0 if rid == 0 else rid + 1)
        candidate_items.append((prio, rid, rdef, eff_shape))

    for prio, rid, rdef, eff_shape in sorted(candidate_items, key=lambda x: (x[0], x[1])):
        active_params = overrides_by_rid.get(rid, rdef.params if region_overrides is None else {})
        wl_issue = _shape_region_whitelist_issue(eff_shape)
        if wl_issue is not None:
            unsupported.append(
                UnsupportedItem(
                    rdef.line,
                    f"DefRegion({rid}, {eff_shape.kind}(...))",
                    "DefRegion",
                    wl_issue,
                    "unsupported",
                )
            )
            _record_skipped_region_effects(rid, rdef)
            continue
        r_shape_expr = _emit_shape_expr(
            eff_shape, world_size, cell, grid, line=rdef.line, unsupported=unsupported, in_region=True
        )
        if r_shape_expr is None or r_shape_expr == _EMPTY_SHAPE:
            if r_shape_expr == _EMPTY_SHAPE:
                unsupported.append(
                    UnsupportedItem(
                        rdef.line,
                        f"DefRegion({rid}, {eff_shape.kind}(...))",
                        "DefRegion",
                        f"region {rid} has degenerate zero-dimension shape",
                        "partial",
                    )
                )
            _record_skipped_region_effects(rid, rdef)
            continue
        reg_var = f"reg_{rid}"
        emitted_regions[rid] = reg_var
        lines.append(
            f'{reg_var} = body.add_region("region_{rid}", {r_shape_expr}, '
            f'region_id="{rid}", frame="world", priority={prio})'
        )
        needs_sharp = False
        for pkey, pval in sorted(active_params.items()):
            if pkey == "frozenspins":
                if isinstance(pval, (int, float)):
                    if global_frozen and float(pval) == 0.0:
                        unfrozen_vars.append(reg_var)
                    elif (not global_frozen) and float(pval) != 0.0:
                        lines.append(f'{reg_var}.freeze_spins(id="frozen_region_{rid}")')
                continue
            if pkey == "b_ext":
                if isinstance(pval, Mx3Vector):
                    if global_b_ext_varies and isinstance(global_b_ext, Mx3Vector):
                        msg = "regional B_ext.SetRegion combined with stage-varying global B_ext is not supported"
                        unsupported.append(
                            UnsupportedItem(
                                rdef.line,
                                f"B_ext.SetRegion({rid}, ...)",
                                "B_ext.SetRegion",
                                msg,
                                "unsupported",
                            )
                        )
                        target_blockers.append(msg)
                    elif isinstance(global_b_ext, Mx3Vector) and _is_nonzero_b_ext(global_b_ext):
                        if (not is_time_dependent(pval)) and (not is_time_dependent(global_b_ext)):
                            r_tup = pval.as_float_tuple() or (0.0, 0.0, 0.0)
                            g_tup = global_b_ext.as_float_tuple() or (0.0, 0.0, 0.0)
                            delta = Mx3Vector(
                                r_tup[0] - g_tup[0],
                                r_tup[1] - g_tup[1],
                                r_tup[2] - g_tup[2],
                            )
                            if delta.as_float_tuple() != (0.0, 0.0, 0.0):
                                _emit_b_ext_vector_drive(
                                    lines,
                                    f"b_ext_reg_{rid}",
                                    delta,
                                    world_size,
                                    state,
                                    unsupported,
                                    target_expr=reg_var,
                                    target_region_id=str(rid),
                                    line_num=rdef.line,
                                )
                        else:
                            _emit_b_ext_vector_drive(
                                lines,
                                f"b_ext_reg_{rid}",
                                pval,
                                world_size,
                                state,
                                unsupported,
                                target_expr=reg_var,
                                target_region_id=str(rid),
                                line_num=rdef.line,
                            )
                            _emit_b_ext_vector_drive(
                                lines,
                                f"b_ext_reg_{rid}_cancel",
                                _negate_mx3_vector(global_b_ext),
                                world_size,
                                state,
                                unsupported,
                                target_expr=reg_var,
                                target_region_id=str(rid),
                                line_num=rdef.line,
                            )
                    else:
                        _emit_b_ext_vector_drive(
                            lines,
                            f"b_ext_reg_{rid}",
                            pval,
                            world_size,
                            state,
                            unsupported,
                            target_expr=reg_var,
                            target_region_id=str(rid),
                            line_num=rdef.line,
                        )
                continue
            if pkey in _REGION_UNSUPPORTED_PARAMS:
                msg = f"per-region override '{pkey}' is not supported by Fullmag planner (only Ms, Aex, Alpha)"
                unsupported.append(
                    UnsupportedItem(
                        rdef.line,
                        f"{pkey}.SetRegion({rid}, ...)",
                        f"{pkey}.SetRegion",
                        msg,
                        "unsupported",
                    )
                )
                target_blockers.append(msg)
                continue
            if pkey in _REGION_MATERIAL_ATTR_MAP:
                if isinstance(pval, (TimeExpr,)) or (isinstance(pval, Mx3Vector) and pval.depends_on_t()):
                    unsupported.append(
                        UnsupportedItem(
                            rdef.line,
                            f"{pkey}.SetRegion({rid}, <time_expr>)",
                            f"{pkey}.SetRegion",
                            "time-dependent per-region material override is not supported on ObjectRegion",
                            "partial",
                        )
                    )
                    continue
                attr_name = _REGION_MATERIAL_ATTR_MAP[pkey]
                if isinstance(pval, Mx3Vector):
                    tup = pval.as_float_tuple()
                    if tup is not None:
                        lines.append(
                            f"{reg_var}.material.{attr_name} = ({fmt_float(tup[0])}, {fmt_float(tup[1])}, {fmt_float(tup[2])})"
                        )
                else:
                    scalar_val = float(pval)
                    if pkey == "msat" and scalar_val <= 0.0:
                        unsupported.append(
                            UnsupportedItem(
                                rdef.line,
                                f"Msat.SetRegion({rid}, {scalar_val})",
                                "Msat.SetRegion",
                                "Fullmag ObjectRegion.material.Ms must be > 0 (zero/non-magnetic region masks are not supported via ObjectRegion)",
                                "partial",
                            )
                        )
                        continue
                    if pkey in {"aex", "alpha"} and scalar_val < 0.0:
                        unsupported.append(
                            UnsupportedItem(
                                rdef.line,
                                f"{pkey}.SetRegion({rid}, {scalar_val})",
                                f"{pkey}.SetRegion",
                                f"Fullmag ObjectRegion.material.{attr_name} must be >= 0",
                                "unsupported",
                            )
                        )
                        continue
                    lines.append(f"{reg_var}.material.{attr_name} = {fmt_float(scalar_val)}")
                    if pkey in {"msat", "aex"}:
                        needs_sharp = True
        if needs_sharp:
            lines.append(f'{reg_var}.material_transition(kind="sharp")')
        if isinstance(rdef.texture, Mx3Config):
            r_tex = _emit_texture_expr(rdef.texture, world_size, cell, line=rdef.line, unsupported=unsupported)
            if r_tex is not None:
                lines.append(f"{reg_var}.texture = {r_tex}")

    for idx, (sh, cfg, sline) in enumerate(state.m_in_shape_ops):
        wl_issue = _shape_region_whitelist_issue(sh)
        if wl_issue is None:
            sh_expr = _emit_shape_expr(sh, world_size, cell, grid, line=sline, unsupported=unsupported, in_region=True)
            cfg_expr = _emit_texture_expr(cfg, world_size, cell, line=sline, unsupported=unsupported)
            if sh_expr and sh_expr != _EMPTY_SHAPE and cfg_expr:
                lines.append(f'_inshape_{idx} = body.add_region("inshape_{idx}", {sh_expr}, frame="world")')
                lines.append(f"_inshape_{idx}.texture = {cfg_expr}")
                continue
        unsupported.append(
            UnsupportedItem(sline, "m.SetInShape(...)", "m.SetInShape", wl_issue or "unsupported shape/config in m.SetInShape", "partial")
        )

    skipped_couplings: dict[str, int] = {}
    for coup in state.couplings:
        if coup.kind in {"scale_dind", "inter_dind"}:
            continue
        if coup.value < 0.0:
            sym = "ext_ScaleExchange" if coup.kind == "scale_exchange" else "ext_InterExchange"
            msg = f"negative/antiferromagnetic inter-region exchange {sym} ({coup.value}) is not supported by Fullmag"
            unsupported.append(
                UnsupportedItem(
                    coup.line,
                    f"{sym}({coup.region1}, {coup.region2}, {coup.value})",
                    sym,
                    msg,
                    "unsupported",
                )
            )
            target_blockers.append(msg)
            continue
        r1_var = emitted_regions.get(coup.region1)
        r2_var = emitted_regions.get(coup.region2)
        if r1_var is not None and r2_var is not None:
            if coup.kind == "scale_exchange":
                if coup.value == 0.0:
                    lines.append(f'study.couplings.exchange({r1_var}, {r2_var}, mode="disabled")')
                else:
                    lines.append(
                        f'study.couplings.exchange({r1_var}, {r2_var}, mode="harmonic_mean", scale={fmt_float(coup.value)})'
                    )
            elif coup.kind == "inter_exchange":
                lines.append(
                    f'study.couplings.exchange({r1_var}, {r2_var}, mode="explicit", inter_exchange={fmt_float(coup.value)})'
                )
        else:
            skipped_couplings[coup.kind] = skipped_couplings.get(coup.kind, 0) + 1
    for ckind, count in sorted(skipped_couplings.items()):
        unsupported.append(
            UnsupportedItem(
                0,
                f"{ckind} ({count} pair(s))",
                "ext_ScaleExchange" if ckind == "scale_exchange" else "ext_InterExchange",
                f"{count} inter-region exchange coupling pair(s) skipped because regions were not defined as Fullmag ObjectRegions",
                "partial",
            )
        )
    return emitted_regions, unfrozen_vars
