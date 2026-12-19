"""Resolve authored SI selectors without persisting transient CAD entity tags."""
from __future__ import annotations

import math
from collections.abc import Mapping, Sequence
from typing import Any

import numpy as np

from fullmag.model.geometry import Transform, Translate, rotation_matrix_from_quaternion
from ._woodpile import WoodpileSpec

NEUTRAL = 1e22
SHAPES = {"box", "ball", "point", "edge", "cylinder", "surface"}
TARGETS = SHAPES | {"object", "pair", "region", "layers", "crossing", "wall", "caps", "cad"}


def _number(value: Any, key: str, *, zero: bool = False) -> float:
    if (type(value) not in (int, float) or not math.isfinite(value)
            or value < 0 or (not zero and value == 0)):
        raise ValueError(f"local mesh rule requires a finite {'nonnegative' if zero else 'positive'} {key}")
    return float(value)


def _vector(value: Any, key: str) -> np.ndarray:
    if not isinstance(value, (tuple, list)) or len(value) != 3 or any(
        type(x) not in (int, float) or not math.isfinite(x) for x in value
    ):
        raise ValueError(f"local mesh rule requires three finite {key} coordinates")
    return np.asarray(value, dtype=float)


def validate_rule(rule: Mapping[str, Any]) -> None:
    if not isinstance(rule, Mapping) or any(
        not isinstance(rule.get(k), str) or not rule[k].strip() for k in ("id", "name")
    ):
        raise ValueError("local mesh rule requires an ID and name")
    if type(rule.get("enabled")) is not bool or rule.get("frame") not in ("world", "object"):
        raise ValueError("invalid local mesh rule frame or enabled flag")
    _number(rule.get("hmax"), "hmax")
    _number(rule.get("transition"), "transition", zero=True)
    target = rule.get("target")
    if not isinstance(target, Mapping) or target.get("kind") not in TARGETS:
        raise ValueError("unknown local mesh rule target")
    kind = target["kind"]
    if set(rule) - {"id", "name", "target", "hmax", "transition", "enabled", "frame",
                    "exclude", "overrides", "origin", "field_origin"}:
        raise ValueError("unknown local mesh rule parameter")
    if "field_origin" in rule:
        origin = rule["field_origin"]
        if (not isinstance(origin, Mapping) or "origin" in rule or
                origin.get("metric") != "max_neighbor_angle" or
                any(not isinstance(origin.get(k), str) or not origin[k].strip()
                    for k in ("generation_id", "field_revision", "part_id")) or
                _number(origin.get("angle_rad"), "angle", zero=True) > math.pi):
            raise ValueError("invalid magnetization angle provenance")
        _number(origin.get("edge_length_m"), "edge length")
    if "origin" in rule:
        origin = rule["origin"]
        if (not isinstance(origin, Mapping) or origin.get("metric") not in ("gamma", "sicn")
                or not isinstance(origin.get("generation_id"), str) or not origin["generation_id"].strip()
                or type(origin.get("element_index")) is not int or origin["element_index"] < 0):
            raise ValueError("invalid element quality provenance")
    if kind == "cad":
        from ._cad_entities import validate_cad_target
        validate_cad_target(rule)
        return
    if kind in SHAPES or (kind == "pair" and ("center" in target or "radius" in target)):
        center = _vector(target.get("center"), "center")
        if kind == "edge" and np.array_equal(center, _vector(target.get("end"), "end")):
            raise ValueError("mesh edge endpoints coincide")
    if kind == "box" and np.any(_vector(target.get("size"), "size") <= 0):
        raise ValueError("box dimensions must be positive")
    if kind in ("ball", "surface", "cylinder", "edge") or "radius" in target or (
        kind == "pair" and "center" in target
    ):
        _number(target.get("radius"), "radius")
    if kind in ("surface", "cylinder") and not np.linalg.norm(_vector(target.get("axis"), "axis")):
        raise ValueError("zero mesh axis")
    if kind == "cylinder":
        _number(target.get("height"), "height")
    if "thickness" in target:
        _number(target["thickness"], "thickness")
    for key, lower in (("through_thickness_elements", 1), ("layer", 0)):
        if key in target and (type(target[key]) is not int or target[key] < lower):
            raise ValueError(f"invalid {key}")
    if target.get("zone", "core") not in ("core", "rim", "air"):
        raise ValueError("unknown crossing zone")
    if "inner_state" in target and (kind not in ("crossing", "layers") or
                                    target["inner_state"] not in ("overlap", "tangent", "gap")):
        raise ValueError("invalid inner contact state")
    if target.get("state", "gap") not in ("overlap", "tangent", "gap"):
        raise ValueError("unknown crossing state")
    for selector, key in (("region", "region_id"), ("pair", "other_id"), ("crossing", "hit_id")):
        if selector == kind and (not isinstance(target.get(key), str) or not target[key].strip()):
            raise ValueError(f"{kind} requires {key}")
    if "first_id" in target or "shared_only" in target:
        first = target.get("first_id")
        if (kind != "pair" or not isinstance(first, str) or not first.strip()
                or first == target["other_id"] or target.get("shared_only") is not True
                or "center" in target):
            raise ValueError("material pair needs two distinct objects and an unanchored shared interface")
    exclude = rule.get("exclude", [])
    overrides = rule.get("overrides", {})
    if not isinstance(exclude, list) or not all(isinstance(k, str) for k in exclude) or (
        not isinstance(overrides, Mapping) or len(set(exclude)) != len(exclude) or set(exclude) & overrides.keys()
    ):
        raise ValueError("invalid or conflicting local exclusions and overrides")
    for value in overrides.values():
        _number(value, "override hmax")


def _frame(body: Any):
    rotation, origin = np.eye(3), np.zeros(3)
    while isinstance(body, (Transform, Translate)):
        if isinstance(body, Translate):
            origin += rotation @ body.offset
            body = body.geometry
        else:
            if tuple(body.scale) != (1., 1., 1.):
                raise ValueError("rebind local selection after a scale transform")
            r = np.asarray(rotation_matrix_from_quaternion(body.rotation_quat))
            origin += rotation @ (np.array(body.translation) + body.pivot - r @ body.pivot)
            rotation = rotation @ r
            body = body.child
    return body, rotation, origin


def bind_contact_state(rule: dict, body: Any) -> dict:
    target = rule["target"]
    if target["kind"] not in ("layers", "crossing") or "state" in target:
        return rule
    spec = getattr(_frame(body)[0], "spec", None)
    if not isinstance(spec, WoodpileSpec):
        raise ValueError("crossing rules require a parametric woodpile")
    bound = {**target, "state": spec.contact_state}
    if spec.inner_state is not None:
        bound.setdefault("inner_state", spec.inner_state)
    return {**rule, "target": bound}


def _hits(target: dict, body: Any, owner: str, others: dict, regions: Sequence[dict]):
    kind = target["kind"]
    if kind == "region":
        matches = [r for r in regions if r.get("enabled", True)
                   and r.get("region_id") == target["region_id"]
                   and (r.get("owner_geometry_name") or r.get("owner_object")) in others[owner]]
        if len(matches) != 1:
            raise ValueError("missing or ambiguous region, rebind local rule")
        region = matches[0]
        shape = dict(region["shape"])
        if shape["kind"] == "sphere":
            shape["kind"] = "ball"
        if shape["kind"] not in {"ball", "cylinder", "box"}:
            raise ValueError("unsupported local region shape")
        shape.setdefault("center", [0., 0., 0.])
        shape.setdefault("axis", [0., 0., 1.])
        yield target["region_id"], shape, region.get("frame", "object"), owner
    elif kind == "pair":
        first = [owner]
        if "first_id" in target:
            first = [name for name, ids in others.items() if target["first_id"] in ids]
            if len(first) != 1:
                raise ValueError("missing or ambiguous first object, rebind pair")
        names = [name for name, ids in others.items() if target["other_id"] in ids]
        if len(names) != 1 or names == first:
            raise ValueError("missing or ambiguous second object, rebind pair")
        physical = {"first": first[0]} if "first_id" in target else {}
        yield target["other_id"], {**target, **physical, "other": names[0]}, None, None
    elif kind in ("crossing", "layers", "caps", "wall"):
        spec = getattr(body, "spec", None)
        if not isinstance(spec, WoodpileSpec):
            raise ValueError(f"{kind} requires a parametric woodpile, rebind to a manual zone")
        if kind == "wall":
            thickness = target.get("thickness", spec.shell_thickness)
            if not thickness:
                raise ValueError("wall requires a shell or explicit thickness")
            yield "wall", {**target, "thickness": thickness}, "object", owner
        elif kind == "caps":
            for rod in spec.rods():
                if target.get("layer", rod.layer) != rod.layer:
                    continue
                for sign in (-1, 1):
                    center = list(rod.center)
                    center[0 if rod.axis == "x" else 1] += sign * spec.straight_half_length
                    yield f"{rod.id}/{sign}", dict(kind="ball", center=center,
                        radius=target.get("radius", max(spec.radius, spec.half_height))), "object", None
        else:
            if (target.get("state") != spec.contact_state or
                    target.get("inner_state") != spec.inner_state):
                raise ValueError("crossing topology changed, rebind mesh rule")
            for hit in spec.crossings():
                if kind == "crossing" and hit.id != target["hit_id"]:
                    continue
                if "layer" in target and not hit.first.startswith(f"L{target['layer']}:"):
                    continue
                radius = target.get("radius", hit.width / 2 or spec.radius / 2)
                zone = target.get("zone", "core")
                yield hit.id, dict(kind="rim" if zone == "rim" else "ball",
                    center=hit.center, radius=radius, thickness=target.get("thickness", radius / 4),
                    state=hit.state, inner_state=spec.inner_state, width=hit.width), "object", "__fullmag_airbox__" if zone == "air" else None
    else:
        yield owner, target, None, owner if kind == "object" else None


def resolve_local_rules(entries, geometries, default_hmax, regions=()):
    """Expand named selections, preserving a report entry for every exclusion."""
    from ._mesh_targets import _coerce_positive_float

    owners = {g.geometry_name: g for g in geometries}
    aliases = {name: {name} for name in owners}
    for entry in entries:
        name = entry.get("geometry")
        if name in owners:
            aliases[name].update(v for v in (entry.get("object_id"), entry.get("geometry_name")) if v)
    seen = set()
    for entry in entries:
        owner = entry.get("geometry")
        for field in entry.get("size_fields") or ():
            if not isinstance(field, Mapping) or field.get("kind") != "LocalRule":
                continue
            rule = field.get("params")
            validate_rule(rule)
            key = (owner, rule["id"])
            if key in seen:
                raise ValueError(f"duplicate local mesh rule {key}")
            seen.add(key)
            source = "quality_threshold_refinement" if "origin" in rule else "local_rule"
            if "field_origin" in rule:
                source = "magnetization_angle"
            base = dict(rule_id=rule["id"], rule_name=rule["name"], owner=owner,
                        owner_object_id=entry.get("object_id") or owner, source=source)
            base.update({k: rule[k] for k in ("origin", "field_origin") if k in rule})
            if not rule["enabled"]:
                yield dict(base, kind="LocalRule", params=dict(rule), _gmsh_status="skipped",
                           _gmsh_reason="disabled")
                continue
            if owner not in owners:
                raise ValueError(f"unresolved local mesh owner {owner}")
            target = rule["target"]
            if target["kind"] == "cad":
                # The final OCC topology exists only after the Airbox fragment.
                # Hold the semantic selection until then, including during Auto.
                yield dict(base, kind="CadSelection", params=dict(
                    GeometryName=owner, Shape=dict(target), SizeMin=rule["hmax"],
                    SizeMax=default_hmax, Transition=rule["transition"],
                ))
                continue
            world = rule["frame"] == "world" and target["kind"] in SHAPES
            body, rot, pos = (owners[owner], np.eye(3), np.zeros(3)) if world else _frame(owners[owner])
            hits = list(_hits(target, body, owner, aliases, regions or ()))
            excluded, overrides = set(rule.get("exclude", [])), rule.get("overrides", {})
            missing = (excluded | overrides.keys()) - {hit[0] for hit in hits}
            if not hits or missing:
                raise ValueError(f"lost target for {rule['name']}, rebind selection {sorted(missing)}")
            for hit, shape, frame, restriction in hits:
                meta = dict(base, hit_id=hit, expected_hits=len(hits), excluded_hits=len(excluded))
                if hit in excluded:
                    yield dict(meta, kind="LocalRule", params=dict(shape), _gmsh_status="skipped",
                               _gmsh_reason="excluded")
                    continue
                h = float(overrides.get(hit, rule["hmax"]))
                if shape.get("through_thickness_elements"):
                    h = min(h, _number(shape.get("thickness", shape.get("height")), "thickness")
                            / shape["through_thickness_elements"])
                minimum = entry.get("minimum_element_size") or entry.get("hmin")
                if minimum and minimum != "auto" and float(minimum) > h and restriction != "__fullmag_airbox__":
                    raise ValueError(f"minimum element size exceeds local target for {rule['name']}")
                r, p = (rot, pos) if (frame or rule["frame"]) == "object" else (np.eye(3), np.zeros(3))
                shape = dict(shape)
                for k in ("center", "end"):
                    if k in shape:
                        shape[k] = (p + r @ _vector(shape[k], k)).tolist()
                if "axis" in shape:
                    axis = r @ _vector(shape["axis"], "axis")
                    shape["axis"] = (axis / np.linalg.norm(axis)).tolist()
                if shape["kind"] in ("box", "rim"):
                    shape["rotation"] = r.tolist()
                # Store the actual measurement window. Keep implicit pair thickness
                # out of the generator input, where an explicit band opts into gaps.
                resolved = dict(shape)
                if shape["kind"] == "point":
                    resolved.setdefault("radius", h)
                if shape["kind"] in {"surface", "pair"}:
                    resolved.setdefault("thickness", h)
                meta.update(resolved_target=resolved, restriction=restriction)
                transition = float(rule["transition"])
                if shape["kind"] == "box" and np.array_equal(r, np.eye(3)) and not transition and not restriction:
                    params = {"VIn": h, "VOut": NEUTRAL}
                    for axis, c, size in zip("XYZ", shape["center"], shape["size"]):
                        params[axis+"Min"], params[axis+"Max"] = c-size/2, c+size/2
                    yield dict(meta, kind="Box", params=params)
                else:
                    background = default_hmax
                    if restriction != "__fullmag_airbox__":
                        background = _coerce_positive_float(
                            entry.get("maximum_element_size") or entry.get("bulk_hmax") or entry.get("hmax")
                        ) or default_hmax
                    yield dict(meta, kind="LocalZone", params=dict(GeometryName=owner, Shape=shape,
                        SizeMin=h, SizeMax=max(h, background), Transition=transition))


def _support(shape, params):
    center = np.asarray(shape["center"], dtype=float)
    radius = shape.get("radius", params.get("SizeMin", params.get("VIn")))
    kind = shape["kind"]
    if kind == "edge":
        end = np.asarray(shape["end"], dtype=float)
        half = np.abs(center - end) / 2 + radius
        center = (center + end) / 2
    elif kind in ("box", "rim"):
        if kind == "rim":
            tube = shape["thickness"]
            half = [radius + tube, radius + tube, tube]
        else:
            half = np.asarray(shape["size"]) / 2
        half = np.abs(shape["rotation"]) @ half
    elif kind in ("surface", "cylinder"):
        axis = np.abs(shape["axis"])
        height = shape.get("height", shape.get("thickness", params["SizeMin"]))
        half = radius * np.sqrt(np.maximum(0., 1 - axis**2)) + height / 2 * axis
    else:
        half = np.full(3, radius)
    return center, half + params.get("Transition", 0.)


def periodic_images(fields, pair_ids, bounds):
    """Expand spatial targets at identified faces, preserving one report row per image."""
    from collections import Counter
    from itertools import product
    from ._gmsh_occ import _axis_from_periodic_pair_id

    axes = {_axis_from_periodic_pair_id(pair) for pair in pair_ids}
    if None in axes:
        raise ValueError("Periodic local rules require axis-aligned x_faces, y_faces or z_faces")
    if bounds is None:
        raise ValueError("Periodic local rules require rectangular domain bounds")
    lo, hi = np.asarray(bounds, dtype=float)
    period = hi - lo
    if not np.all(np.isfinite(period) & (period > 0.)):
        raise ValueError("Invalid periodic domain span")
    extras = Counter()
    result = []
    for field in fields:
        result.append(field)
        shape = field.get("resolved_target") or {}
        if "center" not in shape or not field.get("rule_id") or field.get("_gmsh_status") == "skipped":
            continue
        params = field["params"]
        center, half = _support(shape, params)
        shifts = []
        for i in range(3):
            if i not in axes:
                shifts.append((0,))
                continue
            start = math.ceil((lo[i] - center[i] - half[i]) / period[i])
            stop = math.floor((hi[i] - center[i] + half[i]) / period[i])
            if start > 0 or stop < 0:
                raise ValueError("Rebind periodic target outside the current unit cell")
            if stop - start > 2:
                raise ValueError("Local zone spans multiple periods, reduce its reach or use a bulk policy")
            shifts.append(range(start, stop + 1))
        for index in product(*shifts):
            if not any(index):
                continue
            if shape["kind"] == "pair":
                raise ValueError("Rebind anchored periodic pairs to explicit interface components")
            delta = period * index
            image = dict(shape)
            for key in ("center", "end"):
                if key in shape:
                    image[key] = (np.asarray(shape[key]) + delta).tolist()
            translated = dict(params)
            if field["kind"] == "Box":
                for axis, offset in zip("XYZ", delta):
                    for suffix in ("Min", "Max"):
                        translated[axis + suffix] += float(offset)
            else:
                translated["Shape"] = image
            suffix = ",".join(map(str, index))
            result.append(dict(field, hit_id=f"{field['hit_id']}@P[{suffix}]",
                               params=translated, resolved_target=image))
            extras[field["owner"], field["rule_id"]] += 1
    for field in result:
        if field.get("expected_hits"):
            field["expected_hits"] += extras[field["owner"], field["rule_id"]]
    return result


def _distance_expression(shape: dict, scale: float, h: float) -> str:
    """Construct Gmsh expressions only from validated finite numbers."""
    kind = shape["kind"]
    xyz = [f"({a}-({v*scale:.17g}))" for a, v in zip("xyz", shape["center"])]
    def dot(axis):
        return "(" + "+".join(f"{x}*({u:.17g})" for x, u in zip(xyz, axis)) + ")"
    def norm(terms):
        return "Sqrt(" + "+".join(f"({v})^2" for v in terms) + ")"
    radius = shape.get("radius", h) * scale
    if kind == "box":
        return norm([f"Max(0,Fabs({dot(axis)})-{length * scale / 2:.17g})"
                     for axis, length in zip(np.transpose(shape["rotation"]), shape["size"])])
    if kind == "rim":
        points = [dot(axis) for axis in np.transpose(shape["rotation"])]
        lateral = f"Max(Fabs({points[0]}),Fabs({points[1]}))"
        return f"Max(0,{norm([f'({lateral}-{radius})', points[2]])}-{shape['thickness']*scale})"
    if kind in ("ball", "point", "pair"):
        return f"Max(0,{norm(xyz)}-{radius:.17g})"
    if kind == "edge":
        segment = np.asarray(shape["end"]) - shape["center"]
        length = np.linalg.norm(segment)
        axis = segment / length
        projection = f"Max(0,Min({dot(axis)},{length * scale:.17g}))"
        radial = norm([f"{v}-({u:.17g})*{projection}" for v, u in zip(xyz, axis)])
        return f"Max(0,{radial}-{radius:.17g})"
    if kind in ("surface", "cylinder"):
        axis = shape["axis"]
        projection = dot(axis)
        radial = norm([f"{v}-({u:.17g})*{projection}" for v, u in zip(xyz, axis)])
        half = shape.get("height", shape.get("thickness", h)) * scale / 2
        return norm([f"Max(0,{radial}-{radius:.17g})", f"Max(0,Fabs({projection})-{half:.17g})"])
    raise ValueError(f"unresolved local mesh shape {kind}")


def prepare_ball_centers(occ, fields, scale):
    """Prepare unembedded Distance sources after fragmentation, before OCC sync."""
    groups = {}
    for row in fields:
        if row.get("kind") != "LocalZone" or not row.get("rule_id"):
            continue
        p = row["params"]
        shape = p["Shape"]
        if shape["kind"] != "ball":
            continue
        key = (p["GeometryName"], row["rule_id"], row.get("restriction"), shape["radius"],
               p["SizeMin"], p["SizeMax"], p["Transition"])
        groups.setdefault(key, []).append(row)
    result = {}
    for group in groups.values():
        if len(group) < 8:
            continue
        points = tuple(occ.addPoint(*(v * scale for v in row["params"]["Shape"]["center"]))
                       for row in group)
        # Bind only these in-memory descriptors. Never deserialize CAD tags.
        result.update((id(row), points) for row in group)
    return result


def install_local_zone(gmsh, config, scale, volumes, surfaces, *, centers=None):
    """Only now resolve the current OCC entities of the selected components."""
    params = config["params"]
    owner, shape = params["GeometryName"], params["Shape"]
    h, background = params["SizeMin"], params["SizeMax"]
    field = gmsh.model.mesh.field

    def expression(text):
        fid = field.add("MathEval")
        field.setString(fid, "F", text)
        return fid

    def distance(name):
        tags = sorted(set((surfaces or {}).get(name, ())))
        if not tags:
            raise ValueError(f"missing mesh surfaces for {name}, rebind selection")
        fid = field.add("Distance")
        field.setNumbers(fid, "SurfacesList", tags)
        field.setNumber(fid, "Sampling", 32)
        return fid

    kind = shape["kind"]
    if kind == "object":
        fid = expression(f"{h * scale:.17g}")
    else:
        if kind == "wall":
            d = f"Max(0,F{distance(owner)}-{shape['thickness'] * scale:.17g})"
        elif kind == "pair":
            a, b = shape.get("first", owner), shape["other"]
            if not (surfaces or {}).get(a) or not (surfaces or {}).get(b):
                raise ValueError(f"missing mesh surfaces for {a} or {b}, rebind pair")
            shared = sorted(set((surfaces or {}).get(a, ())) & set((surfaces or {}).get(b, ())))
            if shared:
                pair = field.add("Distance")
                field.setNumbers(pair, "SurfacesList", shared)
                field.setNumber(pair, "Sampling", 32)
                proximity = f"F{pair}"
            elif shape.get("shared_only"):
                return None
            elif "center" in shape or "thickness" in shape:
                proximity = f"Max(F{distance(a)},F{distance(b)})"
            else:
                raise ValueError(f"no common surface for {a} and {b}, select a gap anchor and thickness")
            d = f"Max(0,{proximity}-{shape.get('thickness', h) * scale:.17g})"
            if "center" in shape:
                d = f"Max({d},{_distance_expression(shape, scale, h)})"
        else:
            d = _distance_expression(shape, scale, h)
        distance_min = 0.
        if centers:
            source = field.add("Distance")
            field.setNumbers(source, "PointsList", list(centers))
            distance_min = shape["radius"] * scale
        else:
            source = expression(d)
        fid = field.add("Threshold")
        for key, value in {
            "InField": source, "SizeMin": h * scale, "SizeMax": background * scale,
            "DistMin": distance_min,
            "DistMax": distance_min + max(params["Transition"], h * 1e-10) * scale,
            "StopAtDistMax": 1,
        }.items():
            field.setNumber(fid, key, value)
    restriction = config.get("restriction")
    if restriction:
        tags = (volumes or {}).get(restriction)
        if not tags:
            raise ValueError(f"missing mesh volumes for {restriction}, rebind selection")
        restricted = field.add("Restrict")
        field.setNumber(restricted, "InField", fid)
        field.setNumbers(restricted, "VolumesList", list(tags))
        fid = restricted
    return fid


def with_interface_fields(policies: Mapping[str, Any], interfaces) -> dict:
    """Lower pre-existing scene interface policies into the same named pair selectors."""
    from ._mesh_targets import _coerce_positive_float

    out = dict(policies)
    seen = set()
    for entry in interfaces:
        if not isinstance(entry, Mapping):
            raise ValueError("invalid interface policy")
        a, b, key = (entry.get(k) for k in ("owner_a", "owner_b", "interface_id"))
        if a not in out or b not in out or a == b:
            raise ValueError(f"unresolved interface owners {a}, {b}")
        if not isinstance(key, str) or not key or key in seen:
            raise ValueError(f"missing or duplicate interface ID {key}")
        seen.add(key)
        cfg = entry.get("config")
        if not isinstance(cfg, Mapping):
            raise ValueError(f"missing interface policy {key}")
        supported = {"mode", "maximum_element_size", "hmax", "interface_hmax",
                     "interface_thickness", "transition_distance"}
        unknown = [k for k, v in cfg.items() if k not in supported and v not in (None, "", [], False)]
        if unknown:
            raise ValueError(f"unsupported interface options for {key}: {unknown}")
        size = _coerce_positive_float(cfg.get("interface_hmax") or cfg.get("maximum_element_size")
                                      or cfg.get("hmax"))
        if size is None:
            raise ValueError(f"interface {key} needs a positive maximum element size")
        thickness = _coerce_positive_float(cfg.get("interface_thickness")) or 2 * size
        transition = _coerce_positive_float(cfg.get("transition_distance")) or 0.
        policy = dict(out[a] or {})
        rule = {"id": f"interface-{key}", "name": key, "frame": "world", "enabled": True,
                "hmax": size, "transition": transition,
                "target": {"kind": "pair", "other_id": b, "thickness": thickness}}
        policy["size_fields"] = [*(policy.get("size_fields") or []), {"kind":"LocalRule", "params":rule}]
        out[a] = policy
    return out
