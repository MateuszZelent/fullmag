"""Single source of truth for FEM mesh-target resolution.

PR 2 — Extracts all hmax/hmin/order resolution logic from
``asset_pipeline.py`` into pure-data functions with explicit precedence.

Resolution precedence (highest to lowest):
  1. ``PerObjectMeshRecipe.hmax`` — per-geometry DSL override
  2. ``mesh_workflow.per_geometry[hmax]`` — frontend / control-room override
  3. ``mesh_workflow.default_mesh[hmax]`` — frontend global object default
  4. ``FEM.hmax`` — study-level default
"""
from __future__ import annotations

import math
from dataclasses import dataclass, field
from typing import Literal, Mapping, Sequence

from fullmag._validation import TypedValidationError, parse_finite_float
from fullmag.model.discretization import FEM, PerObjectMeshRecipe
from fullmag.model.geometry import Geometry


# ===================================================================
# Resolved-target dataclasses
# ===================================================================

@dataclass(frozen=True, slots=True)
class ResolvedObjectPreviewTarget:
    """Resolved targets for a single-object FEM preview mesh."""
    hmax: float
    order: int
    source: str  # "fem_default" | "recipe_override" | "workflow_override"


@dataclass(frozen=True, slots=True)
class ResolvedAirboxTarget:
    """Resolved airbox mesh-size targets."""
    hmax: float | None
    hmin: float | None = None
    growth_rate: float | None = None


@dataclass(frozen=True, slots=True)
class ResolvedSharedObjectTarget:
    """Resolved targets for one magnetic object within a shared domain."""
    geometry_name: str
    hmax: float | None
    interface_hmax: float | None = None
    interface_thickness: float | None = None
    transition_distance: float | str | None = None
    transition_distance_requested: float | str | None = None
    transition_distance_effective: float | None = None
    transition_realization: Literal["none", "auto", "explicit", "airbox_boundary", "degraded"] = "none"
    transition_growth: float | None = None
    edge_hmax: float | None = None
    edge_thickness: float | None = None
    edge_transition_distance: float | str | None = None
    corner_hmax: float | None = None
    corner_extent: float | None = None
    corner_transition_distance: float | str | None = None
    source: str = "study_default"
    marker: int | None = None


@dataclass(frozen=True, slots=True)
class ResolvedSharedDomainTargets:
    """Complete resolved targets for a shared-domain FEM mesh."""
    airbox: ResolvedAirboxTarget
    per_object: dict[str, ResolvedSharedObjectTarget]
    effective_hmax: float  # max(airbox_hmax, max object VIn, FEM.hmax)


# ===================================================================
# Utility helpers (moved from asset_pipeline)
# ===================================================================

def _coerce_positive_float(value: object) -> float | None:
    """Parse legacy metadata without silently accepting malformed numbers.

    Numeric strings remain supported only for the JSON/GUI compatibility
    adapter.  Missing/empty/``auto`` and the historical explicit zero disable
    optional refinements; all other malformed, non-finite, or negative values
    fail before Gmsh is started.
    """
    if value is None:
        return None
    if isinstance(value, str) and value.strip().lower() in {
        "",
        "auto",
        # These are intent tokens, not numeric values.  Callers that
        # resolve transition distances inspect the raw value and expand
        # them through ``_coerce_transition_distance_intent`` or the
        # airbox-boundary resolver below.
        "airbox_boundary",
        "airbox-boundary",
        "auto_boundary",
    }:
        return None
    if isinstance(value, (int, float)) and not isinstance(value, bool) and float(value) == 0.0:
        return None
    candidate = parse_finite_float(
        value,
        "/mesh_workflow/numeric_value",
        allow_numeric_string=True,
    )
    if candidate == 0.0:
        return None
    if candidate < 0.0:
        raise TypedValidationError(
            code="numeric_range_error",
            pointer="/mesh_workflow/numeric_value",
            message="value must be positive or exactly zero to disable an optional field",
            value=candidate,
        )
    return float(candidate)


def _missing_owner_error_code(policy: object, default: str) -> str:
    # Classify a missing owner from this policy's active lower bound only.
    if isinstance(policy, PerObjectMeshRecipe):
        policy = policy.to_ir()
    if not isinstance(policy, Mapping):
        return default

    minimum_element_size = policy.get("minimum_element_size")
    if minimum_element_size is None:
        minimum_element_size = policy.get("hmin")
    if _coerce_positive_float(minimum_element_size) is not None:
        return "mesh_lower_bound_owner_binding_missing"
    return default


def _coerce_transition_distance_intent(value: object) -> float | str | None:
    if isinstance(value, str) and value.strip().lower() in {
        "airbox_boundary",
        "airbox-boundary",
        "auto_boundary",
    }:
        return "airbox_boundary"
    return _coerce_positive_float(value)


def _geometry_name_aliases(name: str) -> tuple[str, ...]:
    """Return canonical aliases for *name* (with and without ``_geom`` suffix)."""
    resolved = name.strip()
    if not resolved:
        return tuple()
    aliases = [resolved]
    if resolved.endswith("_geom") and len(resolved) > len("_geom"):
        aliases.append(resolved[: -len("_geom")])
    else:
        aliases.append(f"{resolved}_geom")
    return tuple(dict.fromkeys(aliases))


_MESH_GEOMETRY_POLICY_KEYS = frozenset(
    {
        "source",
        "bulk_hmax",
        "hmax",
        "maximum_element_size",
        "minimum_element_size",
        "hmin",
        "surface_maximum_element_size",
        "surface_hmax",
        "interface_hmax",
        "interface_thickness",
        "transition_distance",
        "transition_growth",
        "edge_maximum_element_size",
        "edge_hmax",
        "edge_thickness",
        "edge_transition_distance",
        "corner_maximum_element_size",
        "corner_hmax",
        "corner_extent",
        "corner_transition_distance",
        "size_fields",
        "mesh_strategy",
        "through_thickness_elements",
        "through_thickness_distribution",
        "through_thickness_element_ratio",
        "through_thickness_symmetric",
        "sweep_face_meshing",
        "sweep_direction",
        "boundary_layer_count",
        "boundary_layer_thickness",
        "boundary_layer_stretching",
        "boundary_layer_target_surface_tags",
        "boundary_layer_target_curve_tags",
        "boundary_layer_target_surface_selectors",
        "boundary_layer_target_curve_selectors",
    }
)


def _geometry_owner_alias_index(
    geometries: Sequence[Geometry],
    owner_geometry_names: Sequence[str] | None = None,
) -> tuple[set[str], dict[str, set[str]], dict[str, Geometry]]:
    """Resolve aliases to authoritative names, preferring exact name matches."""
    owner_names = (
        list(owner_geometry_names)
        if owner_geometry_names is not None
        else [geometry.geometry_name for geometry in geometries]
    )
    alias_candidates: dict[str, set[str]] = {}
    seen_names: set[str] = set()
    for raw_name in owner_names:
        if not isinstance(raw_name, str) or not raw_name.strip():
            raise ValueError("mesh_geometry_owner_binding_missing: geometry name is empty")
        owner_name = raw_name.strip()
        if owner_name in seen_names:
            raise ValueError(
                "mesh_geometry_owner_binding_ambiguous: "
                f"duplicate geometry name '{owner_name}'"
            )
        seen_names.add(owner_name)
        for alias in _geometry_name_aliases(owner_name):
            alias_candidates.setdefault(alias, set()).add(owner_name)

    current_geometries: dict[str, Geometry] = {}
    for geometry in geometries:
        owner_name = _resolve_geometry_owner_name(
            geometry.geometry_name,
            owner_names=seen_names,
            alias_candidates=alias_candidates,
        )
        if owner_name is None:
            raise ValueError(
                "mesh_geometry_owner_binding_missing: "
                f"current geometry='{geometry.geometry_name}' is absent from the owner roster"
            )
        if owner_name in current_geometries:
            raise ValueError(
                "mesh_geometry_owner_binding_ambiguous: "
                f"multiple mesh geometries resolve to owner '{owner_name}'"
            )
        current_geometries[owner_name] = geometry
    return seen_names, alias_candidates, current_geometries


def _resolve_geometry_owner_name(
    owner: object,
    *,
    owner_names: set[str],
    alias_candidates: Mapping[str, set[str]],
) -> str | None:
    if not isinstance(owner, str) or not owner.strip():
        return None
    resolved = owner.strip()
    if resolved in owner_names:
        return resolved
    candidates = alias_candidates.get(resolved, set())
    if len(candidates) > 1:
        raise ValueError(
            "mesh_geometry_owner_binding_ambiguous: "
            f"owner='{resolved}' matches {sorted(candidates)}"
        )
    return next(iter(candidates), None)


def _canonicalize_geometry_owner_mapping(
    mapping: Mapping[str, object] | None,
    *,
    owner_names: set[str],
    alias_candidates: Mapping[str, set[str]],
    owner_label: str,
    missing_error_code: str = "mesh_geometry_owner_binding_missing",
) -> dict[str, object]:
    """Bind a name-keyed policy map to owners, preferring exact keys.

    When a legacy alias and an exact owner key both resolve to one owner, the
    exact key wins regardless of mapping insertion order. Among aliases,
    first-entry order is retained.
    """
    if not mapping:
        return {}
    result: dict[str, object] = {}
    exact_keys: set[str] = set()
    for raw_owner, value in mapping.items():
        owner = _resolve_geometry_owner_name(
            raw_owner,
            owner_names=owner_names,
            alias_candidates=alias_candidates,
        )
        if owner is None:
            error_code = _missing_owner_error_code(value, missing_error_code)
            raise ValueError(
                f"{error_code}: "
                f"{owner_label} owner='{raw_owner}' has no matching geometry"
            )
        is_exact = isinstance(raw_owner, str) and raw_owner.strip() == owner
        if owner not in result or (is_exact and owner not in exact_keys):
            result[owner] = value
            if is_exact:
                exact_keys.add(owner)
    return result


def _scope_per_geometry_entries(
    per_geometry: object,
    *,
    geometries: Sequence[Geometry],
    owner_geometry_names: Sequence[str] | None = None,
    missing_error_code: str = "mesh_size_field_owner_binding_missing",
) -> list[tuple[str, Mapping[str, object]]]:
    """Return ordered per-geometry entries bound to current owners.

    Valid policies for other names in a supplied full owner roster are kept
    out of a single-object mesh. Original list order and duplicate entries are
    retained for callers that combine or compare values.
    """
    owner_names, alias_candidates, current_geometries = _geometry_owner_alias_index(
        geometries,
        owner_geometry_names,
    )
    if not isinstance(per_geometry, list):
        return []

    result: list[tuple[str, Mapping[str, object]]] = []
    for entry in per_geometry:
        if not isinstance(entry, Mapping):
            continue
        raw_owner = entry.get("geometry") or entry.get("geometry_name")
        has_policy = any(
            key in _MESH_GEOMETRY_POLICY_KEYS
            and value is not None
            and not (key == "size_fields" and value == [])
            for key, value in entry.items()
        )
        if not isinstance(raw_owner, str) or not raw_owner.strip():
            if has_policy:
                error_code = _missing_owner_error_code(entry, missing_error_code)
                raise ValueError(
                    f"{error_code}: per_geometry owner='{raw_owner}' "
                    "has no matching mesh geometry"
                )
            continue
        try:
            owner = _resolve_geometry_owner_name(
                raw_owner,
                owner_names=owner_names,
                alias_candidates=alias_candidates,
            )
        except ValueError:
            if has_policy:
                raise
            continue
        if owner is None:
            if has_policy:
                error_code = _missing_owner_error_code(entry, missing_error_code)
                raise ValueError(
                    f"{error_code}: per_geometry owner='{raw_owner}' "
                    "has no matching mesh geometry"
                )
            continue
        if owner not in current_geometries:
            continue
        result.append((owner, entry))
    return result


def _resolve_per_geometry_overrides(
    per_geometry: object,
    *,
    geometries: Sequence[Geometry],
    owner_geometry_names: Sequence[str] | None = None,
    missing_error_code: str = "mesh_size_field_owner_binding_missing",
) -> dict[str, Mapping[str, object]]:
    """Resolve entries to current owners with first-entry-wins semantics."""
    result: dict[str, Mapping[str, object]] = {}
    for owner, entry in _scope_per_geometry_entries(
        per_geometry,
        geometries=geometries,
        owner_geometry_names=owner_geometry_names,
        missing_error_code=missing_error_code,
    ):
        result.setdefault(owner, entry)
    return result


def _lookup_geometry_name_alias(
    mapping: Mapping[str, object] | None,
    geometry_name: str,
) -> object | None:
    """Look up *geometry_name* in *mapping*, trying canonical aliases."""
    if not mapping:
        return None
    for alias in _geometry_name_aliases(geometry_name):
        if alias in mapping:
            return mapping[alias]
    return None


def _parse_per_geometry_overrides(
    per_geometry: object,
) -> dict[str, Mapping[str, object]]:
    """Parse per_geometry list into a name-keyed dict (alias-expanded)."""
    if not isinstance(per_geometry, list):
        return {}
    result: dict[str, Mapping[str, object]] = {}
    for entry in per_geometry:
        if not isinstance(entry, Mapping):
            continue
        raw_name = entry.get("geometry") or entry.get("geometry_name")
        if not isinstance(raw_name, str) or not raw_name.strip():
            continue
        for alias in _geometry_name_aliases(raw_name):
            result.setdefault(alias, entry)
    return result


# ===================================================================
# Single-object preview resolution
# ===================================================================

def _entry_hmax(entry: Mapping[str, object] | None) -> float | None:
    if not isinstance(entry, Mapping):
        return None
    # A UI scene may store hmax="" alongside maximum_element_size. Preserve
    # the field stack's legacy zero-disable semantics in the target report too.
    for key in ("bulk_hmax", "hmax", "maximum_element_size"):
        value = entry.get(key)
        if value is None or (isinstance(value, str) and not value.strip()):
            continue
        return _coerce_positive_float(value)
    return None


def resolve_object_preview_target(
    geometry: Geometry,
    hints: FEM,
    *,
    mesh_workflow: Mapping[str, object] | None = None,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None = None,
    owner_geometry_names: Sequence[str] | None = None,
) -> ResolvedObjectPreviewTarget:
    """Resolve the effective hmax/order for a single-object preview mesh.

    Precedence (highest wins):
      1. ``PerObjectMeshRecipe.hmax``
      2. ``mesh_workflow.per_geometry[hmax]``
      3. ``mesh_workflow.default_mesh[hmax]``
      4. ``FEM.hmax``
    """
    hmax = float(hints.hmax)
    order = int(hints.order)
    source = "fem_default"
    owner_names, alias_candidates, current_geometries = _geometry_owner_alias_index(
        [geometry],
        owner_geometry_names,
    )
    geometry_owner = _resolve_geometry_owner_name(
        geometry.geometry_name,
        owner_names=owner_names,
        alias_candidates=alias_candidates,
    )
    if geometry_owner is None or geometry_owner not in current_geometries:
        raise ValueError(
            "mesh_geometry_owner_binding_missing: "
            f"current geometry='{geometry.geometry_name}' has no owner"
        )

    # Level 3: mesh_workflow.default_mesh[hmax]
    if isinstance(mesh_workflow, Mapping):
        default_mesh = mesh_workflow.get("default_mesh")
        if isinstance(default_mesh, Mapping):
            v = _entry_hmax(default_mesh)
            if v is not None:
                hmax = v
                source = "workflow_default"

    # Level 2: mesh_workflow.per_geometry[hmax]
    if isinstance(mesh_workflow, Mapping):
        per_geometry_by_owner = _resolve_per_geometry_overrides(
            mesh_workflow.get("per_geometry"),
            geometries=[geometry],
            owner_geometry_names=owner_geometry_names,
        )
        entry = per_geometry_by_owner.get(geometry_owner)
        override_hmax = (
            _entry_hmax(entry)
            if isinstance(entry, Mapping)
            else None
        )
        if override_hmax is not None:
            hmax = override_hmax
            source = "workflow_override"

    # Level 1: PerObjectMeshRecipe.hmax (highest priority)
    if per_object_recipes:
        recipe_by_owner = _canonicalize_geometry_owner_mapping(
            per_object_recipes,
            owner_names=owner_names,
            alias_candidates=alias_candidates,
            owner_label="per-object recipe",
        )
        recipe = recipe_by_owner.get(geometry_owner)
        if isinstance(recipe, PerObjectMeshRecipe):
            recipe_hmax = (
                recipe.maximum_element_size
                if recipe.maximum_element_size is not None
                else recipe.hmax
            )
            if recipe_hmax is not None and float(recipe_hmax) > 0:
                hmax = float(recipe_hmax)
                source = "recipe_override"
        if isinstance(recipe, PerObjectMeshRecipe) and recipe.order is not None:
            order = int(recipe.order)

    return ResolvedObjectPreviewTarget(hmax=hmax, order=order, source=source)


# ===================================================================
# Shared-domain resolution (previously _resolve_requested_partition_hmaxs)
# ===================================================================

def _resolve_requested_partition_hmaxs(
    geometries: list[Geometry],
    hints: FEM,
    *,
    airbox_hmax: float | None,
    mesh_workflow: Mapping[str, object] | None,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None,
) -> tuple[float | None, dict[str, float | None]]:
    """Resolve requested hmax for airbox and each geometry partition.

    Returns ``(airbox_hmax, {geometry_name: hmax | None})``.
    """
    requested_airbox_hmax = (
        float(airbox_hmax)
        if airbox_hmax is not None and float(airbox_hmax) > 0.0
        else (float(hints.hmax) if hints.hmax is not None else None)
    )

    default_object_hmax: float | None = None
    if isinstance(mesh_workflow, Mapping):
        default_mesh = mesh_workflow.get("default_mesh")
        if isinstance(default_mesh, Mapping):
            default_object_hmax = _entry_hmax(default_mesh)

    owner_names, alias_candidates, current_geometries = _geometry_owner_alias_index(
        geometries
    )
    per_geometry_by_owner: dict[str, Mapping[str, object]] = {}
    if isinstance(mesh_workflow, Mapping):
        per_geometry_by_owner = _resolve_per_geometry_overrides(
            mesh_workflow.get("per_geometry"),
            geometries=geometries,
        )

    recipe_by_owner = _canonicalize_geometry_owner_mapping(
        per_object_recipes,
        owner_names=owner_names,
        alias_candidates=alias_candidates,
        owner_label="per-object recipe",
    )

    object_hmax_by_geometry: dict[str, float | None] = {}
    for geometry in geometries:
        geometry_owner = _resolve_geometry_owner_name(
            geometry.geometry_name,
            owner_names=owner_names,
            alias_candidates=alias_candidates,
        )
        per_geometry_entry = per_geometry_by_owner.get(geometry_owner)
        recipe = recipe_by_owner.get(geometry_owner)
        recipe_hmax = None
        if isinstance(recipe, PerObjectMeshRecipe):
            recipe_hmax = (
                recipe.maximum_element_size
                if recipe.maximum_element_size is not None
                else recipe.hmax
            )
        requested = None
        if recipe_hmax is not None and float(recipe_hmax) > 0.0:
            requested = float(recipe_hmax)
        elif isinstance(per_geometry_entry, Mapping):
            requested = _entry_hmax(per_geometry_entry)
        if requested is None:
            requested = default_object_hmax
        if requested is None:
            requested = float(hints.hmax) if hints.hmax is not None else None
        object_hmax_by_geometry[geometry.geometry_name] = requested
    return requested_airbox_hmax, object_hmax_by_geometry


def resolve_shared_domain_targets(
    geometries: list[Geometry],
    hints: FEM,
    *,
    airbox_hmax: float | None,
    airbox_hmin: float | None = None,
    airbox_growth_rate: float | None = None,
    mesh_workflow: Mapping[str, object] | None,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None,
) -> ResolvedSharedDomainTargets:
    """Resolve all shared-domain targets in one shot.

    This replaces the former ``_resolve_effective_shared_domain_targets`` which
    returned raw dicts.  The new API returns typed dataclasses that downstream
    code can rely on without dict-key guessing.
    """
    requested_airbox_hmax, requested_hmax_by_geometry = _resolve_requested_partition_hmaxs(
        geometries, hints,
        airbox_hmax=airbox_hmax,
        mesh_workflow=mesh_workflow,
        per_object_recipes=per_object_recipes,
    )

    airbox = ResolvedAirboxTarget(
        hmax=requested_airbox_hmax,
        hmin=airbox_hmin,
        growth_rate=airbox_growth_rate,
    )

    default_hmax = float(hints.hmax) if hints.hmax is not None else None

    owner_names, alias_candidates, current_geometries = _geometry_owner_alias_index(
        geometries
    )
    workflow_by_owner: dict[str, Mapping[str, object]] = {}
    if isinstance(mesh_workflow, Mapping):
        workflow_by_owner = _resolve_per_geometry_overrides(
            mesh_workflow.get("per_geometry"),
            geometries=geometries,
        )

    recipe_by_owner = _canonicalize_geometry_owner_mapping(
        per_object_recipes,
        owner_names=owner_names,
        alias_candidates=alias_candidates,
        owner_label="per-object recipe",
    )

    per_object: dict[str, ResolvedSharedObjectTarget] = {}
    for geometry in geometries:
        geometry_owner = _resolve_geometry_owner_name(
            geometry.geometry_name,
            owner_names=owner_names,
            alias_candidates=alias_candidates,
        )
        if geometry_owner is None or geometry_owner not in current_geometries:
            raise ValueError(
                "mesh_geometry_owner_binding_missing: "
                f"current geometry='{geometry.geometry_name}' has no owner"
            )
        workflow_entry = workflow_by_owner.get(geometry_owner)
        recipe = recipe_by_owner.get(geometry_owner)
        bulk_hmax = requested_hmax_by_geometry.get(geometry.geometry_name)

        interface_hmax = (
            _coerce_positive_float(workflow_entry.get("interface_hmax"))
            if isinstance(workflow_entry, Mapping)
            else None
        )
        # interface_hmax is only set when the user explicitly requests it.
        # The previous auto-default (0.6×bulk) created elements finer than
        # the body interior, throttling SmoothRatio growth in the airbox.
        interface_thickness = (
            _coerce_positive_float(workflow_entry.get("interface_thickness"))
            if isinstance(workflow_entry, Mapping)
            else None
        )

        transition_distance_requested = (
            _coerce_transition_distance_intent(workflow_entry.get("transition_distance"))
            if isinstance(workflow_entry, Mapping)
            else None
        )
        transition_distance = (
            transition_distance_requested
            if isinstance(transition_distance_requested, float)
            else transition_distance_requested
        )
        transition_realization: Literal["none", "auto", "explicit", "airbox_boundary", "degraded"] = (
            "airbox_boundary"
            if transition_distance_requested == "airbox_boundary"
            else "explicit" if transition_distance_requested is not None else "none"
        )
        transition_growth = (
            _coerce_positive_float(workflow_entry.get("transition_growth"))
            if isinstance(workflow_entry, Mapping)
            else None
        )
        edge_hmax = (
            _coerce_positive_float(workflow_entry.get("edge_hmax"))
            if isinstance(workflow_entry, Mapping)
            else None
        )
        edge_thickness = (
            _coerce_positive_float(workflow_entry.get("edge_thickness"))
            if isinstance(workflow_entry, Mapping)
            else None
        )
        edge_transition_distance = (
            _coerce_transition_distance_intent(workflow_entry.get("edge_transition_distance"))
            if isinstance(workflow_entry, Mapping)
            else None
        )
        corner_hmax = (
            _coerce_positive_float(workflow_entry.get("corner_hmax"))
            if isinstance(workflow_entry, Mapping)
            else None
        )
        corner_extent = (
            _coerce_positive_float(workflow_entry.get("corner_extent"))
            if isinstance(workflow_entry, Mapping)
            else None
        )
        corner_transition_distance = (
            _coerce_transition_distance_intent(workflow_entry.get("corner_transition_distance"))
            if isinstance(workflow_entry, Mapping)
            else None
        )
        recipe_hmax = (
            recipe.maximum_element_size
            if isinstance(recipe, PerObjectMeshRecipe)
            and recipe.maximum_element_size is not None
            else recipe.hmax if isinstance(recipe, PerObjectMeshRecipe) else None
        )
        workflow_hmax = _entry_hmax(workflow_entry)
        workflow_default_hmax = None
        if isinstance(mesh_workflow, Mapping):
            default_mesh = mesh_workflow.get("default_mesh")
            if isinstance(default_mesh, Mapping):
                workflow_default_hmax = _entry_hmax(default_mesh)

        source = "study_default"
        if recipe_hmax is not None:
            source = "recipe_override"
        elif workflow_hmax is not None:
            source = "local_override"
        elif workflow_default_hmax is not None:
            source = "workflow_default"

        per_object[geometry.geometry_name] = ResolvedSharedObjectTarget(
            geometry_name=geometry.geometry_name,
            hmax=bulk_hmax,
            interface_hmax=interface_hmax,
            interface_thickness=interface_thickness,
            transition_distance=transition_distance,
            transition_distance_requested=transition_distance_requested,
            transition_distance_effective=(
                transition_distance if isinstance(transition_distance, float) else None
            ),
            transition_realization=transition_realization,
            transition_growth=transition_growth,
            edge_hmax=edge_hmax,
            edge_thickness=edge_thickness,
            edge_transition_distance=edge_transition_distance,
            corner_hmax=corner_hmax,
            corner_extent=corner_extent,
            corner_transition_distance=corner_transition_distance,
            source=source,
        )

    # effective_hmax is the maximum across all targets — used as the Gmsh
    # CharacteristicLengthMax so the mesh generator doesn't clip size fields.
    all_hmaxs = [float(hints.hmax)]
    if requested_airbox_hmax is not None:
        all_hmaxs.append(float(requested_airbox_hmax))
    for value in requested_hmax_by_geometry.values():
        if value is not None:
            all_hmaxs.append(float(value))
    effective_hmax = max(all_hmaxs)

    return ResolvedSharedDomainTargets(
        airbox=airbox,
        per_object=per_object,
        effective_hmax=effective_hmax,
    )


# ===================================================================
# Build report (promoted from asset_pipeline — PR 5)
# ===================================================================

@dataclass(frozen=True, slots=True)
class SharedDomainBuildReport:
    """Typed report for a shared-domain FEM mesh build.

    Uses typed ``Resolved*Target`` fields instead of loose dicts.
    Call :meth:`to_dict` for IR-compatible serialization.
    """
    build_mode: str
    fallbacks_triggered: list[str]
    effective_airbox_target: ResolvedAirboxTarget
    effective_per_object_targets: dict[str, ResolvedSharedObjectTarget]
    used_size_field_kinds: list[str]
    region_markers: list[dict[str, object]] = field(default_factory=list)
    object_region_markers: list[dict[str, object]] = field(default_factory=list)
    size_fields_realized: list[dict[str, object]] = field(default_factory=list)
    operation_statuses: list["MeshOperationStatus"] = field(default_factory=list)
    thin_film_diagnostics: list["ThinFilmDiagnostic"] = field(default_factory=list)
    magnetic_submesh_signatures: list[dict[str, object]] = field(default_factory=list)
    selector_resolution: list[dict[str, object]] = field(default_factory=list)
    orphan_entities: list[dict[str, object]] = field(default_factory=list)
    rejected_element_types: list[dict[str, object]] = field(default_factory=list)
    algorithm_3d_requested: int | None = None
    algorithm_3d_effective: int | None = None
    algorithm_3d_fallback_reason: str | None = None
    degraded: bool = False
    authored_regions_count: int = 0
    realized_regions_count: int = 0
    mixed_layer_topology_certificate: dict[str, object] | None = None
    mixed_layer_topology_certificate_v2: dict[str, object] | None = None
    mixed_layer_topology_certificate_v3: dict[str, object] | None = None
    pure_prism_topology_certificate: dict[str, object] | None = None
    element_counts_by_type: dict[str, int] = field(default_factory=dict)

    def to_dict(self) -> dict[str, object]:
        """Serialize to a plain-dict form suitable for JSON / IR embedding."""
        return {
            "build_mode": self.build_mode,
            "fallbacks_triggered": list(self.fallbacks_triggered),
            "effective_airbox_target": {
                "hmax": self.effective_airbox_target.hmax,
                "hmin": self.effective_airbox_target.hmin,
                "growth_rate": self.effective_airbox_target.growth_rate,
            },
            "effective_per_object_targets": {
                name: {
                    "marker": target.marker,
                    "hmax": target.hmax,
                    "interface_hmax": target.interface_hmax,
                    "interface_thickness": target.interface_thickness,
                    "transition_distance": target.transition_distance,
                    "transition_distance_requested": target.transition_distance_requested,
                    "transition_distance_effective": target.transition_distance_effective,
                    "transition_realization": target.transition_realization,
                    "transition_growth": target.transition_growth,
                    "edge_hmax": target.edge_hmax,
                    "edge_thickness": target.edge_thickness,
                    "edge_transition_distance": target.edge_transition_distance,
                    "corner_hmax": target.corner_hmax,
                    "corner_extent": target.corner_extent,
                    "corner_transition_distance": target.corner_transition_distance,
                    "source": target.source,
                }
                for name, target in self.effective_per_object_targets.items()
            },
            "region_markers": [dict(marker) for marker in self.region_markers],
            "object_region_markers": [
                dict(marker) for marker in self.object_region_markers
            ],
            "used_size_field_kinds": list(self.used_size_field_kinds),
            "size_fields_realized": [dict(field) for field in self.size_fields_realized],
            "operation_statuses": [status.to_dict() for status in self.operation_statuses],
            "thin_film_diagnostics": [
                diagnostic.to_dict() for diagnostic in self.thin_film_diagnostics
            ],
            "magnetic_submesh_signatures": [
                dict(signature) for signature in self.magnetic_submesh_signatures
            ],
            "selector_resolution": [
                dict(resolution) for resolution in self.selector_resolution
            ],
            "orphan_entities": [dict(entity) for entity in self.orphan_entities],
            "rejected_element_types": [
                dict(element) for element in self.rejected_element_types
            ],
            "algorithm_3d": {
                "requested": self.algorithm_3d_requested,
                "effective": self.algorithm_3d_effective,
                "fallback_reason": self.algorithm_3d_fallback_reason,
            },
            "degraded": self.degraded,
            "authored_regions_count": self.authored_regions_count,
            "realized_regions_count": self.realized_regions_count,
            "mixed_layer_topology_certificate": (
                dict(self.mixed_layer_topology_certificate)
                if self.mixed_layer_topology_certificate is not None
                else None
            ),
            "mixed_layer_topology_certificate_v2": (
                dict(self.mixed_layer_topology_certificate_v2)
                if self.mixed_layer_topology_certificate_v2 is not None
                else None
            ),
            "mixed_layer_topology_certificate_v3": (
                dict(self.mixed_layer_topology_certificate_v3)
                if self.mixed_layer_topology_certificate_v3 is not None
                else None
            ),
            "pure_prism_topology_certificate": (
                dict(self.pure_prism_topology_certificate)
                if self.pure_prism_topology_certificate is not None
                else None
            ),
            **(
                {"element_counts_by_type": dict(self.element_counts_by_type)}
                if self.element_counts_by_type
                else {}
            ),
        }


@dataclass(frozen=True, slots=True)
class MeshOperationStatus:
    """Truth report for an operation requested during mesh build."""

    kind: str
    scope: str
    requested: bool
    status: str
    requested_method: str | None = None
    actual_method: str | None = None
    reason: str | None = None
    details: dict[str, object] = field(default_factory=dict)

    def to_dict(self) -> dict[str, object]:
        return {
            "kind": self.kind,
            "scope": self.scope,
            "requested": self.requested,
            "status": self.status,
            "requested_method": self.requested_method,
            "actual_method": self.actual_method,
            "reason": self.reason,
            "details": dict(self.details),
        }


@dataclass(frozen=True, slots=True)
class ThinFilmDiagnostic:
    """Per-object thin-film meshing diagnostic for shared-domain builds."""

    geometry_name: str
    scope: str
    is_thin_film: bool
    thickness: float | None
    lateral_size: float | None
    aspect_ratio: float | None
    requested_layers: int | None
    estimated_layers_from_hmax: int | None
    hmax_to_thickness_ratio: float | None
    requested_method: str | None
    actual_method: str
    warnings: list[str] = field(default_factory=list)

    def to_dict(self) -> dict[str, object]:
        return {
            "geometry_name": self.geometry_name,
            "scope": self.scope,
            "is_thin_film": self.is_thin_film,
            "thickness": self.thickness,
            "lateral_size": self.lateral_size,
            "aspect_ratio": self.aspect_ratio,
            "requested_layers": self.requested_layers,
            "estimated_layers_from_maximum_element_size": self.estimated_layers_from_hmax,
            "maximum_element_size_to_thickness_ratio": self.hmax_to_thickness_ratio,
            "requested_method": self.requested_method,
            "actual_method": self.actual_method,
            "warnings": list(self.warnings),
        }


def _unique_size_field_kinds(size_fields: list[dict[str, object]]) -> list[str]:
    """Return unique field kinds from a list of field descriptors, preserving order."""
    kinds: list[str] = []
    for field_desc in size_fields:
        kind = field_desc.get("kind")
        if isinstance(kind, str) and kind not in kinds:
            kinds.append(kind)
    return kinds
