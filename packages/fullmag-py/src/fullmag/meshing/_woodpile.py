"""Parametric woodpile in SI. See docs/physics/woodpile-geometry.md.

The geometry stage is independent of mesh sizing. Both the OCC solid and
preview use the same normal-offset meridian and the same Boolean ordering.
"""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import asdict, dataclass, fields, replace
import math
from numbers import Integral, Real
import re
from typing import Any, Literal

Point = tuple[float, float, float]
DimTag = tuple[int, int]


@dataclass(frozen=True, slots=True)
class WoodpileRod:
    id: str
    layer: int
    index: int
    axis: Literal["x", "y"]
    center: Point


@dataclass(frozen=True, slots=True)
class WoodpileCrossing:
    id: str
    first: str
    second: str
    center: Point
    state: Literal["gap", "tangent", "overlap"]
    width: float
    area: float


def _finite(name: str, value: object) -> float:
    if isinstance(value, bool) or not isinstance(value, Real) or not math.isfinite(value):
        raise ValueError(f"woodpile {name} must be a finite number")
    return float(value)


@dataclass(frozen=True, slots=True)
class WoodpileSpec:
    """One regular stack, with the origin between the outermost layer axes."""

    layers: int = 2
    rods_per_layer: int = 3
    length: float = 300e-9
    radius: float = 30e-9
    half_height: float = 10e-9
    pitch: float = 90e-9
    axis_spacing: float = 18e-9
    shell_thickness: float = 0.0
    stagger: float = 0.0
    mode: str = "union"

    def __post_init__(self) -> None:
        for name in ("layers", "rods_per_layer"):
            value = getattr(self, name)
            if isinstance(value, bool) or not isinstance(value, Integral) or value < 1:
                raise ValueError(f"woodpile {name} must be a positive integer")
            object.__setattr__(self, name, int(value))
        from fullmag.model.geometry import MAX_ARRAY_INSTANCES_FEM_OCC
        if self.layers * self.rods_per_layer > MAX_ARRAY_INSTANCES_FEM_OCC:
            raise ValueError(f"woodpile exceeds the FEM OCC limit of {MAX_ARRAY_INSTANCES_FEM_OCC} rods")
        for name in ("length", "radius", "half_height", "pitch", "axis_spacing",
                     "shell_thickness", "stagger"):
            value = _finite(name, getattr(self, name))
            if name not in ("shell_thickness", "stagger") and value <= 0:
                raise ValueError(f"woodpile {name} must be positive")
            object.__setattr__(self, name, value)
        if self.mode not in ("union", "partition", "separate"):
            raise ValueError("woodpile mode must be union, partition or separate")
        if self.length <= 2 * self.radius:
            raise ValueError("woodpile length must exceed twice the radius")
        if self.rods_per_layer > 1 and self.pitch <= 2 * self.radius:
            raise ValueError("woodpile pitch must leave parallel rods disjoint")
        if self.layers > 2 and self.axis_spacing <= self.half_height:
            raise ValueError("woodpile only supports intersections of adjacent layers")
        offset = abs(self.stagger) if self.layers > 2 else 0.0
        reach = (self.rods_per_layer - 1) * self.pitch / 2 + offset
        if self.layers > 1 and reach + self._crossing_width() / 2 > self.straight_half_length:
            raise ValueError("woodpile crossings must lie on the straight spans of both rods")
        minimum_radius = min(self.radius, self.half_height) ** 2 / max(self.radius, self.half_height)
        if not 0 <= self.shell_thickness < minimum_radius:
            raise ValueError("woodpile shell_thickness must be non-negative and below "
                             "the minimum radius of curvature")

    @classmethod
    def from_mapping(cls, values: Mapping[str, object]) -> WoodpileSpec:
        if not isinstance(values, Mapping):
            raise ValueError("woodpile parameters must be a mapping")
        unknown = set(values) - {field.name for field in fields(cls)}
        if unknown:
            raise ValueError(f"unknown woodpile parameters: {sorted(map(str, unknown))}")
        return cls(**dict(values))

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)

    @property
    def straight_half_length(self) -> float:
        return self.length / 2 - self.radius

    @property
    def penetration(self) -> float:
        return 2 * self.half_height - self.axis_spacing

    @property
    def vertical_period(self) -> float:
        return 4 * self.axis_spacing

    @property
    def contact_state(self) -> Literal["gap", "tangent", "overlap"]:
        if math.isclose(self.axis_spacing, 2 * self.half_height, rel_tol=1e-14):
            return "tangent"
        return "overlap" if self.penetration > 0 else "gap"

    @property
    def inner_state(self) -> Literal["gap", "tangent", "overlap"] | None:
        if not self.shell_thickness:
            return None
        diameter = 2 * (self.half_height - self.shell_thickness)
        if math.isclose(self.axis_spacing, diameter, rel_tol=1e-14):
            return "tangent"
        return "overlap" if self.axis_spacing < diameter else "gap"

    def _crossing_width(self) -> float:
        if self.contact_state != "overlap":
            return 0.0
        ratio = self.axis_spacing / (2 * self.half_height)
        return 2 * self.radius * math.sqrt((1 - ratio) * (1 + ratio))

    def _selected_crossings(self, rule: Mapping[str, Any]) -> int | None:
        """Count by index range, without allocating the Cartesian product."""
        target = rule["target"]
        layer = target.get("layer")
        if layer is not None and layer >= self.layers - 1:
            return None
        single = target["kind"] == "crossing"
        ids = set(rule.get("exclude", [])) | set(rule.get("overrides", {}))
        if single:
            ids.add(target["hit_id"])
        for hit_id in ids:
            match = re.fullmatch(r"L([0-9]+):R([0-9]+)/L([0-9]+):R([0-9]+)", hit_id)
            if not match or any(len(part) > 4 for part in match.groups()):
                return None
            first, a, second, b = map(int, match.groups())
            if (hit_id != f"L{first}:R{a}/L{second}:R{b}" or first + 1 != second
                    or second >= self.layers or max(a, b) >= self.rods_per_layer
                    or (layer is not None and layer != first)
                    or (single and hit_id != target["hit_id"])):
                return None
        pairs = self.layers - 1 if layer is None else 1
        return (1 if single else pairs * self.rods_per_layer**2) - len(rule.get("exclude", []))

    def penetration_series(
        self, depths_m: Sequence[float], *, size_fields: Sequence[Mapping[str, Any]] = (),
    ) -> tuple[dict[str, Any], ...]:
        """Preview signed outer penetrations (m) in order, preserving authored bindings.

        Each row separates geometric crossings, positive outer overlaps and
        enabled crossing-rule hits after exclusions. Width and area are per
        crossing. The valid flag covers geometry only. No CAD or mesh is built.
        """
        from ._local_rules import validate_rule

        if self.layers < 2:
            raise ValueError("woodpile penetration series requires at least two layers")
        if not isinstance(depths_m, Sequence) or isinstance(depths_m, (str, bytes)) or not depths_m:
            raise ValueError("woodpile depths_m must be a nonempty sequence")
        selectors = {}
        seen = set()
        for field in size_fields:
            if not isinstance(field, Mapping):
                raise ValueError("expected an object size field descriptor")
            if field.get("kind") != "LocalRule":
                continue
            rule = field.get("params")
            validate_rule(rule)
            key = rule["id"]
            if key in seen:
                raise ValueError(f"duplicate local mesh rule {key}")
            seen.add(key)
            target = rule["target"]
            if rule["enabled"] and target["kind"] in ("crossing", "layers"):
                selectors[key] = ((target.get("state"), target.get("inner_state")), self._selected_crossings(rule))

        count = (self.layers - 1) * self.rods_per_layer**2
        rows = []
        for value in depths_m:
            depth = _finite("penetration", value)
            spec = replace(self, axis_spacing=2 * self.half_height - depth)
            reason = None
            try:
                spec.validate_topology()
            except ValueError as error:
                reason = str(error)
            state = spec.contact_state
            width = spec._crossing_width()
            missing, rebind, hits = [], [], {}
            contact = (state, spec.inner_state)
            for key, (pinned, selected) in selectors.items():
                if selected is None:
                    missing.append(key)
                elif pinned != contact:
                    rebind.append(key)
                hits[key] = selected if selected is not None and pinned == contact else 0
            rows.append(dict(
                penetration_m=depth, axis_spacing_m=spec.axis_spacing, state=state, inner_state=spec.inner_state,
                crossings=count, overlaps=count if state == "overlap" else 0,
                width_m=width, area_m2=width**2, valid=reason is None, reason=reason,
                rule_hits=hits, rebind_rule_ids=rebind, missing_rule_ids=missing,
            ))
        return tuple(rows)

    def rods(self) -> tuple[WoodpileRod, ...]:
        rods = []
        for layer in range(self.layers):
            z = (layer - (self.layers - 1) / 2) * self.axis_spacing
            shift = self.stagger if layer % 4 >= 2 else 0.0
            for index in range(self.rods_per_layer):
                u = (index - (self.rods_per_layer - 1) / 2) * self.pitch + shift
                center = (u, 0.0, z) if layer % 2 else (0.0, u, z)
                rods.append(WoodpileRod(f"L{layer}:R{index}", layer, index,
                                        "y" if layer % 2 else "x", center))
        return tuple(rods)

    def crossings(self) -> tuple[WoodpileCrossing, ...]:
        """Every adjacent-layer pair, including gaps and zero-area tangencies."""
        state = self.contact_state
        width = self._crossing_width()
        rods = self.rods()
        n = self.rods_per_layer
        hits = []
        for layer in range(self.layers - 1):
            for first in rods[layer * n:(layer + 1) * n]:
                for second in rods[(layer + 1) * n:(layer + 2) * n]:
                    x = first.center[0] + second.center[0]
                    y = first.center[1] + second.center[1]
                    z = (first.center[2] + second.center[2]) / 2
                    hits.append(WoodpileCrossing(
                        f"{first.id}/{second.id}", first.id, second.id,
                        (x, y, z), state, width, width**2,
                    ))
        return tuple(hits)

    def bounds(self) -> tuple[Point, Point]:
        rods = self.rods()
        extents = [
            (self.length / 2, self.radius, self.half_height)
            if rod.axis == "x" else (self.radius, self.length / 2, self.half_height)
            for rod in rods
        ]
        low = tuple(min(rod.center[i] - size[i] for rod, size in zip(rods, extents))
                    for i in range(3))
        high = tuple(max(rod.center[i] + size[i] for rod, size in zip(rods, extents))
                     for i in range(3))
        return low, high

    def contains(self, point: Sequence[float]) -> bool:
        """Independent material-membership oracle at one point in object coordinates."""
        if len(point) != 3:
            raise ValueError("woodpile point must have three coordinates")
        x, y, z = (_finite("point", value) for value in point)
        in_outer = False
        for rod in self.rods():
            dx, dy = x - rod.center[0], y - rod.center[1]
            along, across = (dx, dy) if rod.axis == "x" else (dy, dx)
            rho = math.hypot(across, max(0.0, abs(along) - self.straight_half_length))
            height = abs(z - rod.center[2])
            if (rho / self.radius)**2 + (height / self.half_height)**2 > 1:
                continue
            in_outer = True
            if not self.shell_thickness:
                return True
            if height > self.half_height - self.shell_thickness:
                continue
            # The regular inner profile is monotone in height up to the pole.
            lo, hi = 0.0, math.pi / 2
            for _ in range(55):
                mid = (lo + hi) / 2
                if normal_profile(self, mid, inner=True)[1] < height:
                    lo = mid
                else:
                    hi = mid
            if rho <= normal_profile(self, lo, inner=True)[0]:
                return False
        return in_outer

    def validate_topology(self) -> None:
        if self.layers < 2:
            return
        if self.contact_state == "tangent":
            raise ValueError("woodpile tangent contact is singular; specify a gap or positive overlap")
        if self.mode == "separate" and self.contact_state == "overlap":
            raise ValueError("woodpile separate mode requires a gap; select partition or union")
        if self.shell_thickness and math.isclose(
            self.axis_spacing, 2 * (self.half_height - self.shell_thickness), rel_tol=1e-14,
        ):
            raise ValueError("woodpile inner cores are tangent; change axis_spacing or shell_thickness")


def normal_profile(spec: WoodpileSpec, theta: float, *, inner: bool = False) -> tuple[float, float]:
    """Horizontal radius and local height of the meridian, in metres."""
    angle = _finite("meridian angle", theta)
    if abs(angle) > math.pi / 2:
        raise ValueError("woodpile meridian angle must be between -pi/2 and pi/2")
    c = 0.0 if abs(angle) == math.pi / 2 else math.cos(angle)
    s = math.sin(angle)
    rho, z = spec.radius * c, spec.half_height * s
    if inner:
        nr, nz = c / spec.radius, s / spec.half_height
        factor = spec.shell_thickness / math.hypot(nr, nz)
        rho, z = rho - nr * factor, z - nz * factor
    return rho, z


def _capsule_occ(occ: Any, spec: WoodpileSpec, scale: float, *, inner: bool) -> DimTag:
    # The two extruded faces and both caps use the same meridian. Sewing
    # avoids a Boolean on coincident planar end faces at a nearly flat pole.
    a = spec.straight_half_length * scale
    if inner:
        import numpy as np
        from scipy.interpolate import make_interp_spline

        angles = np.linspace(-math.pi / 2, math.pi / 2, 65)
        profile = np.array([normal_profile(spec, angle, inner=True) for angle in angles])
        # Specify derivatives in metres per radian. Raw direction vectors
        # on OCC's chord-length interpolant can fold back near a tight pole.
        slope = spec.radius - spec.shell_thickness * spec.half_height / spec.radius
        spline = make_interp_spline(angles, profile, k=3,
                                    bc_type=([(1, [slope, 0.])], [(1, [-slope, 0.])]))
        knots, multiplicities = np.unique(spline.t, return_counts=True)
        bottom = occ.addPoint(-a, 0.0, profile[0, 1] * scale)
        top = occ.addPoint(-a, 0.0, profile[-1, 1] * scale)

    def arc(sign: int) -> int:
        if not inner:
            # OCC requires the major semiaxis first. Both orientations
            # start on the pole, so a half turn closes the entire cap.
            r, h = spec.radius * scale, spec.half_height * scale
            axis = [0., sign, 0.] if r >= h else [0., 0., -sign]
            start = -math.pi / 2 if r >= h else 0.
            return occ.addEllipse(-a, 0., 0., max(r, h), min(r, h),
                                  angle1=start, angle2=start + math.pi,
                                  zAxis=[1., 0., 0.], xAxis=axis)
        points = [bottom] + [
            occ.addPoint(-a, sign * rho * scale, z * scale) for rho, z in spline.c[1:-1]
        ] + [top]
        if sign < 0:
            points.reverse()
        return occ.addBSpline(points, degree=3, knots=knots.tolist(),
                              multiplicities=multiplicities.tolist())

    front, back = arc(1), arc(-1)
    faces = []
    for edge in (front, back):
        sweep = occ.extrude([(1, edge)], 2 * a, 0., 0.)
        faces.extend(tag for dim, tag in sweep if dim == 2)
        if edge == front:
            far = sweep[0]
    for side, edge in ((-1, (1, front)), (1, far)):
        cap = occ.revolve([edge], side * a, 0., 0., 0., 0., -side, math.pi)
        faces.extend(tag for dim, tag in cap if dim == 2)
    if len(faces) != 4:
        raise ValueError(f"woodpile capsule expected four boundary surfaces, got {len(faces)}")
    shell = occ.addSurfaceLoop(faces, sewing=True)
    tag = occ.addVolume([shell])
    # Sewing can replace faces to share their edges. OCC preserves the
    # boundary of the new volume when removing the construction faces.
    occ.remove([(2, face) for face in faces], recursive=True)
    return 3, tag


def _rod_solids(occ: Any, spec: WoodpileSpec, scale: float, *, inner: bool) -> list[DimTag]:
    template = _capsule_occ(occ, spec, scale, inner=inner)
    rods = spec.rods()
    solids = [occ.copy([template])[0] for _ in rods[1:]] + [template]
    for rod, tag in zip(rods, solids, strict=True):
        if rod.axis == "y":
            occ.rotate([tag], 0., 0., 0., 0., 0., 1., math.pi / 2)
        occ.translate([tag], *(coord * scale for coord in rod.center))
    return solids


def add_woodpile_to_occ(
    gmsh: Any,
    spec: WoodpileSpec,
    *,
    scale: float = 1.0,
    owners: dict[int, str] | None = None,
) -> list[DimTag]:
    """Build the magnetic volume. Ownership applies before any later air fragmentation.

    Partition assigns an overlap to its first rod in layer/index order.
    All inner-core fragments are removed, regardless of outer ownership.
    """
    spec.validate_topology()
    scale = _finite("OCC scale", scale)
    if scale <= 0:
        raise ValueError("woodpile OCC scale must be positive")
    occ = gmsh.model.occ
    outer = _rod_solids(occ, spec, scale, inner=False)
    inner = _rod_solids(occ, spec, scale, inner=True) if spec.shell_thickness else []
    rods = spec.rods()
    if spec.mode == "union":
        def combine(parts: list[DimTag]) -> list[DimTag]:
            if len(parts) < 2:
                return parts
            result, _ = occ.fuse(parts[:1], parts[1:])
            return [tag for tag in result if tag[0] == 3]

        solids = combine(outer)
        if inner:
            solids, _ = occ.cut(solids, combine(inner))
        solids = [tag for tag in solids if tag[0] == 3]
        if not solids or (spec.contact_state == "overlap" and spec.layers > 1 and len(solids) != 1):
            raise ValueError("woodpile OCC union produced an unexpected number of volumes")
        return solids

    # Fragments use one common interface where rods meet. A pair of
    # overlapping top-level physical groups would duplicate the material.
    parts = outer + inner
    if len(parts) > 1:
        _, children = occ.fragment(parts[:1], parts[1:])
    else:
        children = [parts]
    if len(children) != len(parts):
        raise ValueError("woodpile OCC fragment lost input ownership")
    core = {tuple(tag) for group in children[len(outer):] for tag in group if tag[0] == 3}
    if core:
        occ.remove(sorted(core), recursive=True)
    by_volume: dict[int, str] = {}
    for rod, group in zip(rods, children[:len(outer)], strict=True):
        for dim, tag in group:
            if dim == 3 and (dim, tag) not in core:
                by_volume.setdefault(int(tag), rod.id)
    if set(by_volume.values()) != {rod.id for rod in rods}:
        raise ValueError("woodpile partition lost a rod at an intersection")
    if owners is not None:
        owners.update(by_volume)
    return [(3, tag) for tag in sorted(by_volume)]


def woodpile_to_trimesh(spec: WoodpileSpec) -> Any:
    """Closed SI preview. Work in micrometres to preserve the nested shells."""
    import numpy as np
    import trimesh
    from scipy.spatial import ConvexHull

    spec.validate_topology()
    scale = 1e6

    def template(inner: bool) -> Any:
        # A capsule is convex. Sampling both end ellipsoids and taking
        # their hull also closes the straight span and the two polar edges.
        angles = np.linspace(-math.pi / 2, math.pi / 2, 33)
        azimuth = np.linspace(0, 2 * math.pi, 48, endpoint=False)
        points = []
        for theta in angles:
            rho, z = normal_profile(spec, theta, inner=inner)
            for side in (-1, 1):
                x = side * spec.straight_half_length
                if rho == 0:
                    points.append((x, 0., z))
                else:
                    points.extend((x + rho * math.cos(phi), rho * math.sin(phi), z)
                                  for phi in azimuth)
        coords = np.array(points) * scale
        hull = ConvexHull(coords)
        faces = hull.simplices.copy()
        p, q, r = coords[faces].transpose(1, 0, 2)
        flip = np.sum(np.cross(q - p, r - p) * hull.equations[:, :3], axis=1) < 0
        faces[flip] = faces[flip, ::-1]
        mesh = trimesh.Trimesh(vertices=coords, faces=faces, process=False)
        mesh.remove_unreferenced_vertices()
        return mesh

    def merged(inner: bool) -> Any:
        shape = template(inner)
        parts = []
        for rod in spec.rods():
            mesh = shape.copy()
            if rod.axis == "y":
                mesh.apply_transform(trimesh.transformations.rotation_matrix(math.pi / 2, [0, 0, 1]))
            mesh.apply_translation(np.asarray(rod.center) * scale)
            parts.append(mesh)
        if len(parts) == 1:
            return parts[0]
        if spec.contact_state == "gap" or spec.layers == 1:
            return trimesh.util.concatenate(parts)
        return trimesh.boolean.union(parts, engine="manifold")

    result = merged(False)
    if spec.shell_thickness:
        result = trimesh.boolean.difference([result, merged(True)], engine="manifold")
    if not result.is_volume:
        raise ValueError("woodpile preview must be an oriented closed surface")
    result.vertices = np.asarray(result.vertices) / scale
    return result
