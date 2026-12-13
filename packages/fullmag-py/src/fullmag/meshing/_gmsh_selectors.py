from __future__ import annotations

from collections.abc import Mapping, Sequence
import math
from typing import Any

from ._mesh_targets import _geometry_name_aliases


def _selector_point(selector: Mapping[str, object]) -> tuple[float, float, float]:
    raw_point = selector.get("point")
    if not isinstance(raw_point, Sequence) or isinstance(raw_point, (str, bytes)):
        raise ValueError("mesh selector point must be a 3-vector")
    point = [float(component) for component in raw_point]
    if len(point) != 3:
        raise ValueError("mesh selector point must be a 3-vector")
    return point[0], point[1], point[2]


def _selector_count(selector: Mapping[str, object]) -> int:
    count = int(selector.get("count", 1))
    if count < 1:
        raise ValueError("mesh selector count must be >= 1")
    return count


def _geometry_name(selector: Mapping[str, object]) -> str | None:
    raw_geometry = selector.get("geometry")
    if raw_geometry is None:
        return None
    geometry = str(raw_geometry).strip()
    if not geometry:
        raise ValueError("mesh selector geometry must be a non-empty string")
    return geometry


def _copy_selector(selector: Mapping[str, object]) -> dict[str, object]:
    return {str(key): value for key, value in selector.items()}


def _curve_tags_from_surfaces(gmsh: Any, surface_tags: Sequence[int]) -> list[int]:
    if not surface_tags:
        return []
    boundary = gmsh.model.getBoundary(
        [(2, int(tag)) for tag in surface_tags],
        oriented=False,
        recursive=False,
    )
    return sorted({int(tag) for dim, tag in boundary if int(dim) == 1})


def _resolve_surface_tags_from_aliases(
    geometry_name: str,
    component_surface_tags: dict[str, list[int]],
) -> list[int]:
    """Look up component surface tags by geometry_name, trying canonical aliases."""
    for alias in _geometry_name_aliases(geometry_name):
        tags = component_surface_tags.get(alias)
        if tags:
            return [int(tag) for tag in tags]
    return []


def _candidate_entities(
    gmsh: Any,
    *,
    dimension: int,
    selector: Mapping[str, object],
    component_surface_tags: dict[str, list[int]] | None,
) -> list[tuple[int, int]]:
    geometry = _geometry_name(selector)
    if geometry and component_surface_tags:
        surface_tags = _resolve_surface_tags_from_aliases(geometry, component_surface_tags)
        if dimension == 2:
            return [(2, tag) for tag in surface_tags]
        if dimension == 1:
            return [(1, tag) for tag in _curve_tags_from_surfaces(gmsh, surface_tags)]
    return [(int(dim), int(tag)) for dim, tag in gmsh.model.getEntities(dimension)]


def _fallback_closest_entities(
    gmsh: Any,
    query_scaled: tuple[float, float, float],
    candidates: Sequence[tuple[int, int]],
    count: int,
) -> tuple[list[tuple[int, int]], list[float], list[float]]:
    """Deterministic closest-entity fallback for non-OCC GEO and discrete STL models."""
    import numpy as np

    qx, qy, qz = query_scaled
    q = np.array([qx, qy, qz], dtype=np.float64)
    ranked: list[tuple[float, int, int, tuple[float, float, float]]] = []
    for dim, tag in candidates:
        closest: tuple[float, float, float] | None = None
        dist: float | None = None
        try:
            _, coords, _ = gmsh.model.mesh.getNodes(int(dim), int(tag), includeBoundary=True)
            if len(coords) >= 3:
                pts = np.asarray(coords, dtype=np.float64).reshape(-1, 3)
                diffs = pts - q
                d2 = np.einsum("ij,ij->i", diffs, diffs)
                best_idx = int(np.argmin(d2))
                dist = float(math.sqrt(max(0.0, float(d2[best_idx]))))
                best_pt = pts[best_idx]
                closest = (float(best_pt[0]), float(best_pt[1]), float(best_pt[2]))
        except Exception:  # noqa: BLE001
            pass
        if dist is None or closest is None:
            try:
                xmin, ymin, zmin, xmax, ymax, zmax = gmsh.model.getBoundingBox(int(dim), int(tag))
                cx = min(max(qx, float(xmin)), float(xmax))
                cy = min(max(qy, float(ymin)), float(ymax))
                cz = min(max(qz, float(zmin)), float(zmax))
                dist = float(math.sqrt((qx - cx) ** 2 + (qy - cy) ** 2 + (qz - cz) ** 2))
                closest = (cx, cy, cz)
            except Exception:  # noqa: BLE001
                continue
        ranked.append((dist, int(tag), int(dim), closest))
    ranked.sort(key=lambda item: (item[0], item[1]))
    chosen = ranked[:count]
    out_dim_tags = [(dim, tag) for _dist, tag, dim, _pt in chosen]
    distances = [dist for dist, _tag, _dim, _pt in chosen]
    coord: list[float] = []
    for _dist, _tag, _dim, pt in chosen:
        coord.extend(pt)
    return out_dim_tags, distances, coord


def resolve_entity_selectors(
    gmsh: Any,
    selectors: Sequence[Mapping[str, object]] | None,
    *,
    dimension: int,
    component_surface_tags: dict[str, list[int]] | None = None,
    coord_scale: float = 1.0,
) -> tuple[list[int], list[dict[str, object]]]:
    """Resolve semantic entity selectors to Gmsh entity tags.

    The public selector payload stores physical intent in SI meters. When the
    active Gmsh OCC model is scaled by ``coord_scale`` (for example,
    ``SCALE = 1e6`` for micrometer CAD conditioning), query coordinates are
    multiplied by ``coord_scale`` before calling OCC and returned diagnostic
    distances and closest points are divided back into SI meters.
    """
    scale = float(coord_scale)
    if not math.isfinite(scale) or scale <= 0.0:
        raise ValueError(f"coord_scale must be finite and positive, got {coord_scale!r}")

    if selectors is None:
        return [], []

    resolved_tags: list[int] = []
    reports: list[dict[str, object]] = []
    for raw_selector in selectors:
        if not isinstance(raw_selector, Mapping):
            raise ValueError("mesh selectors must be dictionaries")
        selector = _copy_selector(raw_selector)
        kind = str(selector.get("kind", "")).strip()
        expected_kind = (
            "nearest_surface_to_point"
            if dimension == 2
            else "nearest_curve_to_point"
        )
        if kind != expected_kind:
            raise ValueError(
                f"dimension {dimension} selectors must have kind {expected_kind!r}"
            )

        point = _selector_point(selector)
        count = _selector_count(selector)
        candidates = _candidate_entities(
            gmsh,
            dimension=dimension,
            selector=selector,
            component_surface_tags=component_surface_tags,
        )
        if candidates:
            try:
                out_dim_tags, distances, coord = gmsh.model.occ.getClosestEntities(
                    point[0] * scale,
                    point[1] * scale,
                    point[2] * scale,
                    candidates,
                    n=count,
                )
            except Exception:  # noqa: BLE001
                out_dim_tags, distances, coord = _fallback_closest_entities(
                    gmsh,
                    (point[0] * scale, point[1] * scale, point[2] * scale),
                    candidates,
                    count,
                )
        else:
            out_dim_tags, distances, coord = [], [], []

        tags = [int(tag) for dim, tag in out_dim_tags if int(dim) == dimension]
        resolved_tags.extend(tags)
        reports.append(
            {
                "selector": selector,
                "dimension": dimension,
                "candidate_count": len(candidates),
                "resolved_tags": tags,
                "distances": [float(distance) / scale for distance in distances],
                "closest_points": [float(value) / scale for value in coord],
            }
        )

    return sorted(set(resolved_tags)), reports


def collect_orphan_entity_diagnostics(gmsh: Any) -> list[dict[str, int]]:
    if not hasattr(gmsh.model, "isEntityOrphan"):
        return []

    diagnostics: list[dict[str, int]] = []
    for dimension in (0, 1, 2, 3):
        for dim, tag in gmsh.model.getEntities(dimension):
            if gmsh.model.isEntityOrphan(int(dim), int(tag)):
                diagnostics.append({"dimension": int(dim), "tag": int(tag)})
    return diagnostics
