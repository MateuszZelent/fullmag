"""Constructive CSG shape AST and spatial containment predicates for MuMax3 Shape."""

from __future__ import annotations

from dataclasses import dataclass, field
import math
from typing import Any, Callable

from .ast_nodes import Mx3InterpretError


def _point_in_triangle_2d(
    px: float,
    py: float,
    x0: float,
    y0: float,
    x1: float,
    y1: float,
    x2: float,
    y2: float,
) -> bool:
    d1 = (px - x1) * (y0 - y1) - (x0 - x1) * (py - y1)
    d2 = (px - x2) * (y1 - y2) - (x1 - x2) * (py - y2)
    d3 = (px - x0) * (y2 - y0) - (x2 - x0) * (py - y0)
    has_neg = (d1 < 0) or (d2 < 0) or (d3 < 0)
    has_pos = (d1 > 0) or (d2 > 0) or (d3 > 0)
    return not (has_neg and has_pos)


def _dist_point_segment(
    px: float,
    py: float,
    pz: float,
    x1: float,
    y1: float,
    z1: float,
    x2: float,
    y2: float,
    z2: float,
    linecap: str,
) -> float:
    dx, dy, dz = x2 - x1, y2 - y1, z2 - z1
    seg_len2 = dx * dx + dy * dy + dz * dz
    if seg_len2 == 0.0:
        return math.sqrt((px - x1) ** 2 + (py - y1) ** 2 + (pz - z1) ** 2)
    u = ((px - x1) * dx + (py - y1) * dy + (pz - z1) * dz) / seg_len2
    cap = linecap.lower()
    if cap == "flat":
        if u < 0.0 or u > 1.0:
            return math.inf
    elif cap == "round":
        u = max(0.0, min(1.0, u))
    proj_x = x1 + u * dx
    proj_y = y1 + u * dy
    proj_z = z1 + u * dz
    return math.sqrt((px - proj_x) ** 2 + (py - proj_y) ** 2 + (pz - proj_z) ** 2)


@dataclass(frozen=True)
class Mx3Shape:
    """Constructive CSG AST + optional spatial containment predicate for MuMax3 Shape."""

    kind: str
    args: tuple[Any, ...] = ()
    children: tuple[Mx3Shape, ...] = ()
    predicate: Callable[[float, float, float], bool] | None = field(
        default=None, repr=False, compare=False
    )

    def contains(self, x: float, y: float, z: float) -> bool:
        if self.predicate is not None:
            return bool(self.predicate(x, y, z))
        k = self.kind
        if k == "Universe":
            return True
        if k == "Cuboid":
            sx, sy, sz = (float(v) for v in self.args)
            return abs(x) < 0.5 * sx and abs(y) < 0.5 * sy and abs(z) < 0.5 * sz
        if k == "Rect":
            sx, sy = (float(v) for v in self.args)
            return abs(x) < 0.5 * sx and abs(y) < 0.5 * sy
        if k == "Square":
            s = float(self.args[0])
            return abs(x) < 0.5 * s and abs(y) < 0.5 * s
        if k == "Circle":
            r = 0.5 * float(self.args[0])
            return (x * x + y * y) <= r * r
        if k == "Cylinder":
            r = 0.5 * float(self.args[0])
            h = float(self.args[1])
            return (x * x + y * y) <= r * r and abs(z) <= 0.5 * h
        if k == "Ellipsoid":
            rx, ry, rz = (0.5 * float(v) for v in self.args)
            if rx <= 0 or ry <= 0 or rz <= 0:
                return False
            return (x / rx) ** 2 + (y / ry) ** 2 + (z / rz) ** 2 <= 1.0
        if k == "Ellipse":
            rx, ry = (0.5 * float(v) for v in self.args)
            if rx <= 0 or ry <= 0:
                return False
            return (x / rx) ** 2 + (y / ry) ** 2 <= 1.0
        if k == "Cone":
            diam, h = float(self.args[0]), float(self.args[1])
            if h == 0.0:
                return False
            r0 = 0.5 * diam
            if h > 0:
                if z < 0.0 or z > h:
                    return False
                r = r0 * (1.0 - z / h)
            else:
                if z > 0.0 or z < h:
                    return False
                r = r0 * (1.0 - z / h)
            return (x * x + y * y) <= r * r
        if k == "Superball":
            r = 0.5 * float(self.args[0])
            p = float(self.args[1])
            if p <= 0 or r <= 0:
                return False
            exp = 2.0 * p
            return (abs(x / r) ** exp + abs(y / r) ** exp + abs(z / r) ** exp) <= 1.0
        if k == "Triangle":
            x0, y0, x1, y1, x2, y2 = (float(v) for v in self.args)
            return _point_in_triangle_2d(x, y, x0, y0, x1, y1, x2, y2)
        if k == "XRange":
            a, b = float(self.args[0]), float(self.args[1])
            return a <= x < b
        if k == "YRange":
            a, b = float(self.args[0]), float(self.args[1])
            return a <= y < b
        if k == "ZRange":
            a, b = float(self.args[0]), float(self.args[1])
            return a <= z < b
        if k in {"Layer", "Layers", "Cell"}:
            if k == "Cell" and len(self.args) >= 9:
                x0, x1, y0, y1, z0, z1 = (float(v) for v in self.args[3:9])
                return x0 <= x < x1 and y0 <= y < y1 and z0 <= z < z1
            if len(self.args) >= 3:
                z0, z1 = float(self.args[-2]), float(self.args[-1])
                return z0 <= z < z1
            return True
        if k == "Line":
            x1, y1, z1, x2, y2, z2, diam, cap = self.args
            d = _dist_point_segment(
                x, y, z, float(x1), float(y1), float(z1), float(x2), float(y2), float(z2), str(cap)
            )
            r = max(0.5 * float(diam), 1e-15)
            return d <= r
        if k == "Line2D":
            x1, y1, x2, y2, diam, cap = self.args
            d = _dist_point_segment(
                x, y, 0.0, float(x1), float(y1), 0.0, float(x2), float(y2), 0.0, str(cap)
            )
            r = max(0.5 * float(diam), 1e-15)
            return d <= r
        if k == "EqTriangle":
            side = float(self.args[0])
            h = side * math.sqrt(3.0) / 2.0
            return _point_in_triangle_2d(
                x, y, -0.5 * side, -h / 3.0, 0.5 * side, -h / 3.0, 0.0, 2.0 * h / 3.0
            )
        if k == "Diamond":
            sx, sy = float(self.args[0]), float(self.args[1])
            if sx <= 0 or sy <= 0:
                return False
            return abs(x) / (0.5 * sx) + abs(y) / (0.5 * sy) <= 1.0
        if k == "Add" and len(self.children) == 2:
            return self.children[0].contains(x, y, z) or self.children[1].contains(x, y, z)
        if k == "Sub" and len(self.children) == 2:
            return self.children[0].contains(x, y, z) and not self.children[1].contains(x, y, z)
        if k == "Intersect" and len(self.children) == 2:
            return self.children[0].contains(x, y, z) and self.children[1].contains(x, y, z)
        if k == "Xor" and len(self.children) == 2:
            return self.children[0].contains(x, y, z) != self.children[1].contains(x, y, z)
        if k == "Inverse" and len(self.children) == 1:
            return not self.children[0].contains(x, y, z)
        if k == "Transl" and len(self.children) == 1:
            dx, dy, dz = (float(v) for v in self.args)
            return self.children[0].contains(x - dx, y - dy, z - dz)
        if k == "Scale" and len(self.children) == 1:
            sx, sy, sz = (float(v) for v in self.args)
            if sx == 0.0 or sy == 0.0 or sz == 0.0:
                return False
            return self.children[0].contains(x / sx, y / sy, z / sz)
        if k == "RotX" and len(self.children) == 1:
            th = float(self.args[0])
            c, s = math.cos(-th), math.sin(-th)
            return self.children[0].contains(x, c * y - s * z, s * y + c * z)
        if k == "RotY" and len(self.children) == 1:
            th = float(self.args[0])
            c, s = math.cos(-th), math.sin(-th)
            return self.children[0].contains(c * x + s * z, y, -s * x + c * z)
        if k == "RotZ" and len(self.children) == 1:
            th = float(self.args[0])
            c, s = math.cos(-th), math.sin(-th)
            return self.children[0].contains(c * x - s * y, s * x + c * y, z)
        if k == "Repeat" and len(self.children) == 1:
            px, py, pz = (float(v) for v in self.args)
            rx = ((x + 0.5 * px) % px - 0.5 * px) if px > 0 else x
            ry = ((y + 0.5 * py) % py - 0.5 * py) if py > 0 else y
            rz = ((z + 0.5 * pz) % pz - 0.5 * pz) if pz > 0 else z
            return self.children[0].contains(rx, ry, rz)
        if k == "VoxelShape" and len(self.args) >= 4:
            voxels, cx, cy, cz = self.args[0], float(self.args[1]), float(self.args[2]), float(self.args[3])
            if getattr(voxels, "_is_mx3_slice", False) and cx > 0 and cy > 0 and cz > 0:
                nx, ny, nz = voxels.size
                ix = int(math.floor(x / cx + 0.5 * nx))
                iy = int(math.floor(y / cy + 0.5 * ny))
                iz = int(math.floor(z / cz + 0.5 * nz))
                if 0 <= ix < nx and 0 <= iy < ny and 0 <= iz < nz:
                    return voxels.Get(0, ix, iy, iz) != 0.0
                return False
        if k == "Hexagon":
            side = float(self.args[0])
            ax, ay = abs(x), abs(y)
            return ay <= 0.5 * math.sqrt(3.0) * side and (ax + ay / math.sqrt(3.0)) <= side
        if k == "Squircle":
            sx, sy, sz, a = (float(v) for v in self.args)
            if sx <= 0 or sy <= 0 or sz <= 0:
                return False
            if abs(z) > 0.5 * sz:
                return False
            p = max(a, 1.0)
            return (abs(2.0 * x / sx) ** p + abs(2.0 * y / sy) ** p) <= 1.0
        return True

    def Add(self, other: Mx3Shape) -> Mx3Shape:
        if not isinstance(other, Mx3Shape):
            raise Mx3InterpretError("Shape.Add expects a Shape")
        return Mx3Shape("Add", children=(self, other))

    def Sub(self, other: Mx3Shape) -> Mx3Shape:
        if not isinstance(other, Mx3Shape):
            raise Mx3InterpretError("Shape.Sub expects a Shape")
        return Mx3Shape("Sub", children=(self, other))

    def Intersect(self, other: Mx3Shape) -> Mx3Shape:
        if not isinstance(other, Mx3Shape):
            raise Mx3InterpretError("Shape.Intersect expects a Shape")
        return Mx3Shape("Intersect", children=(self, other))

    def Xor(self, other: Mx3Shape) -> Mx3Shape:
        if not isinstance(other, Mx3Shape):
            raise Mx3InterpretError("Shape.Xor expects a Shape")
        return Mx3Shape("Xor", children=(self, other))

    def Inverse(self) -> Mx3Shape:
        return Mx3Shape("Inverse", children=(self,))

    def Transl(self, dx: Any, dy: Any, dz: Any) -> Mx3Shape:
        return Mx3Shape("Transl", args=(float(dx), float(dy), float(dz)), children=(self,))

    def RotX(self, theta: Any) -> Mx3Shape:
        return Mx3Shape("RotX", args=(float(theta),), children=(self,))

    def RotY(self, theta: Any) -> Mx3Shape:
        return Mx3Shape("RotY", args=(float(theta),), children=(self,))

    def RotZ(self, theta: Any) -> Mx3Shape:
        return Mx3Shape("RotZ", args=(float(theta),), children=(self,))

    def Scale(self, sx: Any, sy: Any, sz: Any) -> Mx3Shape:
        return Mx3Shape("Scale", args=(float(sx), float(sy), float(sz)), children=(self,))

    def Repeat(self, px: Any, py: Any, pz: Any) -> Mx3Shape:
        return Mx3Shape("Repeat", args=(float(px), float(py), float(pz)), children=(self,))


__all__ = ["Mx3Shape"]
