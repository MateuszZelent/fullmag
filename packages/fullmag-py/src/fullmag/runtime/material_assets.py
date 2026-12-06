"""Non-executable material identities and source snapshots for script round trips.

The explicit DSL remains authoritative for every assigned material coefficient.
This metadata never looks up the catalog and never activates a physics module.
"""
from __future__ import annotations

import copy
import hashlib
import keyword
import math
import re
from collections.abc import Mapping, Sequence
from typing import Any

MATERIAL_ASSETS_VERSION = "fullmag.material-assets.v1"

MATERIAL_CLASSES = frozenset({"ferromagnet", "magnetoelastic", "elastic_solid"})
ELASTIC_SYMMETRIES = frozenset({
    "isotropic",
    "cubic",
    "hexagonal",
    "trigonal_3m",
    "tetragonal_4mmm",
    "orthorhombic",
    "anisotropic",
})
MAGNETOELASTIC_KINDS = frozenset({"isotropic", "cubic", "hexagonal"})
ANISOTROPY_REFERENCES = frozenset({"clamped", "stress_free"})

_PROPERTY_KEYS = ("Ms", "Aex", "alpha", "Dind", "Dbulk")
_MAGNETIC_NULLABLE_KEYS = ("Ms", "Aex", "Dind", "Dbulk")
_MECHANICAL_PROPERTY_KEYS = (
    "density_kg_m3",
    "elastic_symmetry",
    "youngs_modulus_pa",
    "poissons_ratio",
    "c11_pa",
    "c12_pa",
    "c44_pa",
    "c13_pa",
    "c33_pa",
    "c14_pa",
    "c22_pa",
    "c23_pa",
    "c55_pa",
    "c66_pa",
    "voigt_21_pa",
    "crystal_rotation_so3",
    "mechanical_damping_eta_m_per_s",
    "mechanical_damping",
)
_STIFFNESS_PROPERTY_KEYS = (
    "youngs_modulus_pa",
    "poissons_ratio",
    "c11_pa",
    "c12_pa",
    "c44_pa",
    "c13_pa",
    "c33_pa",
    "c14_pa",
    "c22_pa",
    "c23_pa",
    "c55_pa",
    "c66_pa",
    "voigt_21_pa",
)
_MAGNETOELASTIC_PROPERTY_KEYS = (
    "magnetoelastic_kind",
    "b1_j_m3",
    "b2_j_m3",
    "b3_j_m3",
    "b4_j_m3",
    "lambda_s",
    "lambda_100",
    "lambda_111",
    "anisotropy_reference",
    "include_lattice_rotation",
)
_ALL_PROPERTY_KEYS = (
    *_PROPERTY_KEYS,
    *_MECHANICAL_PROPERTY_KEYS,
    *_MAGNETOELASTIC_PROPERTY_KEYS,
)
_ELASTIC_SYMMETRY_ALIASES = {
    "isotropic": "isotropic",
    "cubic": "cubic",
    "hexagonal": "hexagonal",
    "trigonal_3m": "trigonal_3m",
    "trigonal3m": "trigonal_3m",
    "tetragonal_4mmm": "tetragonal_4mmm",
    "tetragonal4mmm": "tetragonal_4mmm",
    "orthorhombic": "orthorhombic",
    "anisotropic": "anisotropic",
    "anisotropic_voigt21": "anisotropic",
    "anisotropic_voigt_21": "anisotropic",
    "general_anisotropic": "anisotropic",
}


def _mapping(value: object, context: str) -> Mapping[str, Any]:
    if not isinstance(value, Mapping):
        raise ValueError(f"{context} must be an object")
    return value


def _text(value: object, context: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{context} must be a nonempty string")
    return value


def _is_finite_number(value: object) -> bool:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return False
    try:
        return math.isfinite(value)
    except OverflowError:
        return False


def _finite_number(value: object, context: str) -> int | float:
    if not _is_finite_number(value):
        raise ValueError(f"{context} must be finite")
    return value  # type: ignore[return-value]


def _material_class(value: object, context: str) -> str:
    if value is None:
        return "ferromagnet"
    if not isinstance(value, str) or value not in MATERIAL_CLASSES:
        raise ValueError(
            f"{context}.material_class must be one of ferromagnet, magnetoelastic, elastic_solid"
        )
    return value


def _normalize_elastic_symmetry(value: object, context: str) -> str:
    if not isinstance(value, str):
        raise ValueError(
            f"{context}.elastic_symmetry must be one of isotropic, cubic, hexagonal, "
            "trigonal_3m, tetragonal_4mmm, orthorhombic, anisotropic"
        )
    normalized = _ELASTIC_SYMMETRY_ALIASES.get(value.strip().lower())
    if normalized is None:
        raise ValueError(
            f"{context}.elastic_symmetry must be one of isotropic, cubic, hexagonal, "
            "trigonal_3m, tetragonal_4mmm, orthorhombic, anisotropic"
        )
    return normalized


def validate_material_properties_for_class(
    material_class: str,
    value: object,
    *,
    require_publish_complete: bool = False,
    require_positive_ms: bool = False,
    context: str = "material.properties",
) -> dict[str, Any]:
    """Validate and canonicalize material properties for a given MaterialClass.

    Returns a canonical dict whose keys match Section 2.2 wire serialization:
    - ``ferromagnet``: exact 5 legacy keys (Ms, Aex, alpha, Dind, Dbulk)
    - ``magnetoelastic``: 5 magnetic keys + non-None mechanical + magnetoelastic keys
    - ``elastic_solid``: Ms=None, Aex=None, Dind=None, Dbulk=None (alpha omitted) + non-None mechanical keys
    """
    resolved_class = _material_class(material_class, context)
    raw = _mapping(value, context)

    if resolved_class == "elastic_solid":
        for key in _PROPERTY_KEYS:
            if raw.get(key) is not None:
                raise ValueError(f"{context}.{key} is forbidden for elastic_solid material")
        for key in _MAGNETOELASTIC_PROPERTY_KEYS:
            if raw.get(key) is not None:
                raise ValueError(f"{context}.{key} is forbidden for elastic_solid material")
        result: dict[str, Any] = {
            "Ms": None,
            "Aex": None,
            "Dind": None,
            "Dbulk": None,
        }
    else:
        # Ferromagnet or Magnetoelastic
        if raw.get("alpha") is None:
            raise ValueError(f"{context}.alpha is required")
        result = {}
        for key in _PROPERTY_KEYS:
            number = raw.get(key)
            if number is None and key != "alpha":
                result[key] = None
                continue
            finite_val = _finite_number(number, f"{context}.{key}")
            if key in {"Ms", "Aex", "alpha"} and finite_val < 0:
                raise ValueError(f"{context}.{key} must be nonnegative")
            result[key] = finite_val

        if resolved_class == "magnetoelastic":
            if require_publish_complete and (result["Ms"] is None or result["Aex"] is None):
                raise ValueError(f"{context} requires Ms and Aex for a published version")
            if result["Ms"] is None or result["Ms"] <= 0:
                raise ValueError(f"{context}.Ms must be positive for magnetoelastic material")
            if result["Aex"] is None:
                raise ValueError(f"{context}.Aex is required for magnetoelastic material")
            if require_publish_complete and result["Aex"] <= 0:
                raise ValueError(f"{context}.Aex must be positive for a published version")
        else:
            # Ferromagnet
            if require_positive_ms and result["Ms"] is not None and result["Ms"] <= 0:
                raise ValueError(f"{context}.Ms must be positive or null")
            if require_publish_complete:
                if result["Ms"] is None or result["Aex"] is None:
                    raise ValueError(f"{context} requires Ms and Aex for a published version")
                if result["Ms"] <= 0:
                    raise ValueError(f"{context}.Ms must be positive or null")
                if result["Aex"] <= 0:
                    raise ValueError(f"{context}.Aex must be positive for a published version")
            for key in (*_MECHANICAL_PROPERTY_KEYS, *_MAGNETOELASTIC_PROPERTY_KEYS):
                if raw.get(key) is not None:
                    raise ValueError(f"{context}.{key} is forbidden for ferromagnet material")
            return result

    # Mechanical properties (required for both elastic_solid and magnetoelastic).
    # Delegate directly to fullmag.model.mechanics for authoritative 7-symmetry
    # 6x6 Cholesky Born SPD, SO(3) orientation, and cyclic Jacobi PSD damping checks.
    from fullmag.model.mechanics import (
        elasticity_from_catalog_properties,
        elasticity_to_catalog_properties,
    )

    try:
        elasticity = elasticity_from_catalog_properties(raw)
    except (ValueError, TypeError) as exc:
        raise ValueError(f"{context}: {exc}") from exc

    elastic_symmetry = elasticity.symmetry
    result.update(elasticity_to_catalog_properties(elasticity))

    if resolved_class == "elastic_solid":
        return result

    # Magnetoelastic coupling properties (required for magnetoelastic)
    raw_kind = raw.get("magnetoelastic_kind")
    if not isinstance(raw_kind, str) or raw_kind.strip().lower() not in MAGNETOELASTIC_KINDS:
        raise ValueError(
            f"{context}.magnetoelastic_kind must be one of isotropic, cubic, hexagonal"
        )
    mel_kind = raw_kind.strip().lower()
    result["magnetoelastic_kind"] = mel_kind

    if mel_kind == "isotropic":
        for forbidden in ("b1_j_m3", "b2_j_m3", "b3_j_m3", "b4_j_m3", "lambda_100", "lambda_111"):
            if raw.get(forbidden) is not None:
                raise ValueError(
                    f"{context}.{forbidden} is forbidden for isotropic magnetoelastic coupling"
                )
        if raw.get("lambda_s") is None:
            raise ValueError(f"{context}.lambda_s is required for isotropic magnetoelastic coupling")
        if elastic_symmetry != "isotropic":
            raise ValueError(
                f"{context}: isotropic magnetoelastic coupling requires elastic_symmetry='isotropic'"
            )
        result["lambda_s"] = _finite_number(raw["lambda_s"], f"{context}.lambda_s")
    elif mel_kind == "cubic":
        for forbidden in ("b3_j_m3", "b4_j_m3", "lambda_s"):
            if raw.get(forbidden) is not None:
                raise ValueError(
                    f"{context}.{forbidden} is forbidden for cubic magnetoelastic coupling"
                )
        has_b1 = raw.get("b1_j_m3") is not None
        has_l100 = raw.get("lambda_100") is not None
        has_b2 = raw.get("b2_j_m3") is not None
        has_l111 = raw.get("lambda_111") is not None
        if has_b1 == has_l100:
            raise ValueError(
                f"{context}: cubic magnetoelastic coupling requires exactly one of b1_j_m3 or lambda_100"
            )
        if has_b2 == has_l111:
            raise ValueError(
                f"{context}: cubic magnetoelastic coupling requires exactly one of b2_j_m3 or lambda_111"
            )
        if (has_l100 or has_l111) and elastic_symmetry not in {"cubic", "isotropic"}:
            raise ValueError(
                f"{context}: cubic lambda_100/lambda_111 requires cubic or isotropic elastic_symmetry"
            )
        for key in ("b1_j_m3", "b2_j_m3", "lambda_100", "lambda_111"):
            if raw.get(key) is not None:
                result[key] = _finite_number(raw[key], f"{context}.{key}")
    elif mel_kind == "hexagonal":
        for forbidden in ("lambda_s", "lambda_100", "lambda_111"):
            if raw.get(forbidden) is not None:
                raise ValueError(
                    f"{context}.{forbidden} is forbidden for hexagonal magnetoelastic coupling"
                )
        for key in ("b1_j_m3", "b2_j_m3", "b3_j_m3", "b4_j_m3"):
            if raw.get(key) is None:
                raise ValueError(
                    f"{context}.{key} is required for hexagonal magnetoelastic coupling"
                )
            result[key] = _finite_number(raw[key], f"{context}.{key}")

    raw_ref = raw.get("anisotropy_reference")
    if raw_ref is not None:
        if not isinstance(raw_ref, str) or raw_ref.strip().lower() not in ANISOTROPY_REFERENCES:
            raise ValueError(
                f"{context}.anisotropy_reference must be 'clamped' or 'stress_free'"
            )
        result["anisotropy_reference"] = raw_ref.strip().lower()

    raw_rot = raw.get("include_lattice_rotation")
    if raw_rot is not None:
        if not isinstance(raw_rot, bool):
            raise ValueError(f"{context}.include_lattice_rotation must be a bool")
        result["include_lattice_rotation"] = raw_rot

    return result


def _properties(
    value: object,
    context: str,
    *,
    material_class: str = "ferromagnet",
    require_publish_complete: bool = False,
    require_positive_ms: bool = False,
) -> dict[str, Any]:
    return validate_material_properties_for_class(
        material_class,
        value,
        require_publish_complete=require_publish_complete,
        require_positive_ms=require_positive_ms,
        context=context,
    )


def _references(value: object, context: str, *, catalog_source: bool = False) -> list[dict[str, Any]]:
    if not isinstance(value, list):
        raise ValueError(f"{context} must be a list")
    if catalog_source and len(value) > 64:
        raise ValueError(f"{context} supports at most 64 references")
    result = []
    for index, raw in enumerate(value):
        entry = _mapping(raw, f"{context}[{index}]")
        if set(entry) - {"label", "url", "citation"}:
            raise ValueError(f"{context}[{index}] has unsupported fields")
        if any(item is not None and not isinstance(item, str) for item in entry.values()):
            raise ValueError(f"{context}[{index}] values must be strings or null")
        if not catalog_source:
            result.append(dict(entry))
            continue
        for key, limit in (("label", 512), ("url", 4096), ("citation", 16384)):
            text = entry.get(key)
            if text is not None and len(text.encode("utf-8")) > limit:
                raise ValueError(f"{context}[{index}].{key} exceeds its size limit")
        url = entry.get("url")
        if url is not None:
            match = re.match(r"^https?://([^/?#]+)", url)
            if (not match or match[1].startswith(":") or any(
                    character.isspace() or ord(character) < 32 or 127 <= ord(character) <= 159 or character == "\\"
                    for character in url)):
                raise ValueError(f"{context}[{index}].url must use http or https with a valid host")
        result.append(copy.deepcopy(dict(entry)))
    return result


def _version_key(value: object, context: str) -> str:
    if not isinstance(value, str) or not re.fullmatch(r"[a-z][a-z0-9_]{0,47}", value) or keyword.iskeyword(value):
        raise ValueError(f"{context} must be a lowercase, non-keyword ASCII Python identifier of at most 48 characters")
    return value


def _version_source(value: object, context: str) -> dict[str, str]:
    raw = _mapping(value, context)
    if set(raw) - {"family", "version", "source_project", "copied_from_family"}:
        raise ValueError(f"{context} has unsupported fields")
    result = {key: _version_key(raw.get(key), f"{context}.{key}") for key in ("family", "version")}
    if raw.get("source_project") is not None:
        project = _text(raw["source_project"], f"{context}.source_project")
        if len(project.encode("utf-8")) > 4096:
            raise ValueError(f"{context}.source_project exceeds its size limit")
        result["source_project"] = project
    if raw.get("copied_from_family") is not None:
        copied_from = _version_key(raw["copied_from_family"], f"{context}.copied_from_family")
        if copied_from == result["family"]:
            raise ValueError(f"{context}.copied_from_family must differ from family")
        result["copied_from_family"] = copied_from
    return result


def _source(value: object, context: str) -> dict[str, Any]:
    raw = _mapping(value, context)
    if set(raw) - {
        "catalog_id",
        "catalog_revision",
        "name",
        "kind",
        "material_class",
        "properties",
        "references",
        "version",
    }:
        raise ValueError(f"{context} has unsupported fields")
    revision = raw.get("catalog_revision")
    if isinstance(revision, bool) or not isinstance(revision, int) or not 0 < revision <= 2**64 - 1:
        raise ValueError(f"{context}.catalog_revision must be a positive u64")
    if not isinstance(raw.get("kind"), str) or raw["kind"] not in {"builtin", "custom", "modified"}:
        raise ValueError(f"{context}.kind must be builtin, custom, or modified")
    catalog_id = _text(raw.get("catalog_id"), f"{context}.catalog_id")
    expected_prefix = "builtin:" if raw["kind"] == "builtin" else "custom:"
    if len(catalog_id.encode("utf-8")) > 160 or not re.fullmatch(r"[A-Za-z0-9:_-]+", catalog_id):
        raise ValueError(f"{context}.catalog_id contains invalid characters or exceeds its size limit")
    if not catalog_id.startswith(expected_prefix):
        raise ValueError(f"{context}.catalog_id and kind disagree")
    name = _text(raw.get("name"), f"{context}.name")
    if len(name) > 240:
        raise ValueError(f"{context}.name exceeds its size limit")
    material_class = _material_class(raw.get("material_class"), context)
    has_version = raw.get("version") is not None
    properties = _properties(
        raw.get("properties"),
        f"{context}.properties",
        material_class=material_class,
        require_publish_complete=has_version,
        require_positive_ms=True,
    )
    result: dict[str, Any] = {
        "catalog_id": catalog_id,
        "catalog_revision": revision,
        "name": name,
        "kind": raw["kind"],
    }
    if material_class != "ferromagnet":
        result["material_class"] = material_class
    result["properties"] = properties
    result["references"] = _references(
        raw.get("references", []), f"{context}.references", catalog_source=True
    )
    published_prefix = "custom:published:"
    if has_version:
        version = _version_source(raw["version"], f"{context}.version")
        if catalog_id != f"{published_prefix}{version['family']}:{version['version']}":
            raise ValueError(f"{context}.catalog_id and version disagree")
        result["version"] = version
    return result


def validate_material_source(value: object, context: str = "material_source") -> dict[str, Any]:
    """Validate and normalize a SceneMaterialSource payload."""
    return _source(value, context)


def scene_material_source_from_dict(value: object, context: str = "material_source") -> dict[str, Any]:
    """Parse and validate a SceneMaterialSource dict."""
    return _source(value, context)


def scene_material_asset_from_dict(value: object, context: str = "material_asset") -> dict[str, Any]:
    """Parse and validate a single SceneMaterialAsset dict."""
    entry = _mapping(value, context)
    if set(entry) - {"id", "name", "material_class", "properties", "references", "source"}:
        raise ValueError(f"{context} has unsupported fields")
    identity = _text(entry.get("id"), f"{context}.id")
    name = entry.get("name")
    if not isinstance(name, str):
        raise ValueError(f"{context}.name must be a string")
    material_class = _material_class(entry.get("material_class"), context)
    material: dict[str, Any] = {
        "id": identity,
        "name": name,
    }
    if material_class != "ferromagnet":
        material["material_class"] = material_class
    material["properties"] = _properties(
        entry.get("properties"),
        f"{context}.properties",
        material_class=material_class,
    )
    material["references"] = _references(entry.get("references", []), f"{context}.references")
    if entry.get("source") is not None:
        material["source"] = _source(entry["source"], f"{context}.source")
    return material


_DMI_KINDS = {"Dind": "interfacial_dmi", "Dbulk": "bulk_dmi"}


def _interactions_by_kind(stack: Sequence[Mapping[str, Any]]) -> dict[str, Mapping[str, Any]]:
    return {str(entry.get("kind")): entry for entry in stack if isinstance(entry, Mapping)}


def _inactive_dmi(stack: Sequence[Mapping[str, Any]]) -> list[str]:
    interactions = _interactions_by_kind(stack)
    return [key for key, kind in _DMI_KINDS.items()
            if interactions.get(kind, {}).get("enabled") is False]


def canonical_material_assets(value: object) -> dict[str, Any]:
    context = "material_assets"
    raw = _mapping(value, context)
    if raw.get("version") != MATERIAL_ASSETS_VERSION:
        raise ValueError(f"{context}.version must be {MATERIAL_ASSETS_VERSION}")
    dmi_metadata_fields = ("inactive_dmi", "active_dmi_without_coefficient")
    if set(raw) - {"version", "materials", "assignments", "object_ids", *dmi_metadata_fields}:
        raise ValueError(f"{context} has unsupported fields")
    entries = raw.get("materials")
    if not isinstance(entries, list):
        raise ValueError(f"{context}.materials must be a list")
    if len(entries) > 10000:
        raise ValueError(f"{context}.materials exceeds its item limit")
    materials = []
    identities = set()
    for index, entry_value in enumerate(entries):
        label = f"{context}.materials[{index}]"
        material = scene_material_asset_from_dict(entry_value, label)
        identity = material["id"]
        if identity in identities:
            raise ValueError(f"{context} contains duplicate material ID {identity!r}")
        identities.add(identity)
        materials.append(material)
    raw_assignments = _mapping(raw.get("assignments"), f"{context}.assignments")
    raw_object_ids = _mapping(raw.get("object_ids"), f"{context}.object_ids")
    if len(raw_assignments) > 10000 or len(raw_object_ids) > 10000:
        raise ValueError(f"{context} exceeds its item limit")
    assignments = {}
    for object_id, material_id in raw_assignments.items():
        object_id = _text(object_id, f"{context}.assignments object ID")
        material_id = _text(material_id, f"{context}.assignments[{object_id!r}]")
        if material_id not in identities:
            raise ValueError(f"{context}.assignments references missing material {material_id!r}")
        assignments[object_id] = material_id
    object_ids = {}
    for name, object_id in raw_object_ids.items():
        name = _text(name, f"{context}.object_ids geometry name")
        object_id = _text(object_id, f"{context}.object_ids[{name!r}]")
        if object_id in object_ids.values():
            raise ValueError(f"{context}.object_ids contains duplicate object ID {object_id!r}")
        object_ids[name] = object_id
    result: dict[str, Any] = {
        "version": MATERIAL_ASSETS_VERSION,
        "materials": materials,
        "assignments": assignments,
        "object_ids": object_ids,
    }
    for field in dmi_metadata_fields:
        flags = {}
        for object_id, values in _mapping(raw.get(field, {}), f"{context}.{field}").items():
            if (object_id not in assignments or not isinstance(values, list)
                    or any(not isinstance(value, str) or value not in _DMI_KINDS for value in values)
                    or len(values) != len(set(values))):
                raise ValueError(f"{context}.{field} has invalid object or coefficient")
            if values:
                flags[object_id] = [key for key in _DMI_KINDS if key in values]
        if flags:
            result[field] = flags
    return result


def serialize_material_assets(value: object) -> dict[str, Any]:
    """Canonicalize and serialize material_assets metadata."""
    return canonical_material_assets(value)


def material_assets_from_scene(scene: Mapping[str, Any]) -> dict[str, Any]:
    """Capture independent assets, including unassigned entries, by immutable ID."""
    materials = scene.get("materials") or []
    by_id = {entry["id"]: entry["properties"] for entry in materials}
    active_without_coefficient = {}
    object_ids: dict[str, str] = {}
    assignments: dict[str, str] = {}
    inactive_dmi: dict[str, list[str]] = {}

    for obj in scene.get("objects") or []:
        role = str(obj.get("role") or "magnet")
        if role == "magnet":
            obj_name = str(obj.get("name") or obj["id"]).strip()
            object_ids[obj_name] = obj["id"]
            assignments[obj["id"]] = obj["material_ref"]
            properties = by_id.get(obj.get("material_ref"))
            if properties is not None:
                physics = _interactions_by_kind(obj.get("physics_stack") or [])
                if fields := [key for key, kind in _DMI_KINDS.items() if properties.get(key) is None
                              and (term := physics.get(kind)) is not None and term.get("enabled", True)
                              and (term.get("params") or {}).get(key.lower()) == 0]:
                    active_without_coefficient[obj["id"]] = fields
            if inactive := _inactive_dmi(obj.get("physics_stack") or []):
                inactive_dmi[obj["id"]] = inactive
        elif role == "solid":
            material_ref = obj.get("material_ref")
            if isinstance(material_ref, str) and material_ref.strip() and material_ref in by_id:
                obj_name = str(obj.get("name") or obj["id"]).strip()
                object_ids[obj_name] = obj["id"]
                assignments[obj["id"]] = material_ref

    return canonical_material_assets({
        "version": MATERIAL_ASSETS_VERSION,
        "materials": materials,
        "active_dmi_without_coefficient": active_without_coefficient,
        "object_ids": object_ids,
        "assignments": assignments,
        "inactive_dmi": inactive_dmi,
    })


def restore_inactive_material_dmi(
    metadata: Mapping[str, Any], geometries: Sequence[dict[str, Any]],
) -> None:
    """Restore dormant coefficients omitted by the executable Python API."""
    inactive_dmi = metadata.get("inactive_dmi") or {}
    if not inactive_dmi:
        return
    entries = {entry["id"]: entry["properties"] for entry in metadata["materials"]}
    for geometry in geometries:
        if str(geometry.get("role") or "magnet") != "magnet":
            continue
        object_id = geometry.get("object_id") or metadata["object_ids"].get(geometry.get("name"))
        keys = inactive_dmi.get(object_id)
        if not keys:
            continue
        material = geometry["material"]
        stack = list(geometry.get("physics_stack") or [])
        geometry["physics_stack"] = stack
        original = entries[metadata["assignments"][object_id]]
        for key in keys:
            kind = _DMI_KINDS[key]
            if material.get(key) is not None or any(
                entry.get("enabled", True) and (entry.get("kind") == kind
                    or (key == "Dind" and entry.get("kind") == "rotated_interfacial_dmi"))
                for entry in stack
            ):
                continue
            material[key] = original[key]
            if not any(entry.get("kind") == kind for entry in stack):
                stack.append({"kind": kind, "enabled": False, "params": {key.lower(): original[key] or 0.0}})


def _overlay_elasticity_module(
    properties: dict[str, Any],
    el_module: Mapping[str, Any],
    saved_properties: Mapping[str, Any] | None = None,
) -> None:
    """Overlay canonical ObjectElasticityModuleIR fields onto catalog properties."""
    stiffness = el_module.get("stiffness")
    if not isinstance(stiffness, Mapping):
        return
    raw_sym = str(stiffness.get("symmetry") or "").strip().lower()
    sym = _ELASTIC_SYMMETRY_ALIASES.get(raw_sym)
    if sym is None:
        return

    for key in _MECHANICAL_PROPERTY_KEYS:
        properties.pop(key, None)

    properties["density_kg_m3"] = float(el_module["density_kg_m3"])
    properties["elastic_symmetry"] = sym

    if sym == "isotropic":
        lam = float(stiffness["lambda_pa"])
        mu = float(stiffness["mu_pa"])
        preserved = False
        if (
            saved_properties is not None
            and saved_properties.get("elastic_symmetry") == "isotropic"
            and saved_properties.get("youngs_modulus_pa") is not None
            and saved_properties.get("poissons_ratio") is not None
        ):
            e0 = float(saved_properties["youngs_modulus_pa"])
            nu0 = float(saved_properties["poissons_ratio"])
            if e0 > 0.0 and -1.0 < nu0 < 0.5:
                lam0 = (e0 * nu0) / ((1.0 + nu0) * (1.0 - 2.0 * nu0))
                mu0 = e0 / (2.0 * (1.0 + nu0))
                if math.isclose(lam0, lam, rel_tol=1.0e-12, abs_tol=1.0e-6) and math.isclose(
                    mu0, mu, rel_tol=1.0e-12, abs_tol=1.0e-6
                ):
                    properties["youngs_modulus_pa"] = saved_properties["youngs_modulus_pa"]
                    properties["poissons_ratio"] = saved_properties["poissons_ratio"]
                    preserved = True
        if not preserved:
            properties["youngs_modulus_pa"] = (mu * (3.0 * lam + 2.0 * mu)) / (lam + mu)
            properties["poissons_ratio"] = lam / (2.0 * (lam + mu))
    elif sym == "cubic":
        properties["c11_pa"] = float(stiffness["c11_pa"])
        properties["c12_pa"] = float(stiffness["c12_pa"])
        properties["c44_pa"] = float(stiffness["c44_pa"])
    elif sym == "hexagonal":
        properties["c11_pa"] = float(stiffness["c11_pa"])
        properties["c12_pa"] = float(stiffness["c12_pa"])
        properties["c13_pa"] = float(stiffness["c13_pa"])
        properties["c33_pa"] = float(stiffness["c33_pa"])
        properties["c44_pa"] = float(stiffness["c44_pa"])
    elif sym == "trigonal_3m":
        properties["c11_pa"] = float(stiffness["c11_pa"])
        properties["c12_pa"] = float(stiffness["c12_pa"])
        properties["c13_pa"] = float(stiffness["c13_pa"])
        properties["c14_pa"] = float(stiffness["c14_pa"])
        properties["c33_pa"] = float(stiffness["c33_pa"])
        properties["c44_pa"] = float(stiffness["c44_pa"])
    elif sym == "tetragonal_4mmm":
        properties["c11_pa"] = float(stiffness["c11_pa"])
        properties["c12_pa"] = float(stiffness["c12_pa"])
        properties["c13_pa"] = float(stiffness["c13_pa"])
        properties["c33_pa"] = float(stiffness["c33_pa"])
        properties["c44_pa"] = float(stiffness["c44_pa"])
        properties["c66_pa"] = float(stiffness["c66_pa"])
    elif sym == "orthorhombic":
        properties["c11_pa"] = float(stiffness["c11_pa"])
        properties["c12_pa"] = float(stiffness["c12_pa"])
        properties["c13_pa"] = float(stiffness["c13_pa"])
        properties["c22_pa"] = float(stiffness["c22_pa"])
        properties["c23_pa"] = float(stiffness["c23_pa"])
        properties["c33_pa"] = float(stiffness["c33_pa"])
        properties["c44_pa"] = float(stiffness["c44_pa"])
        properties["c55_pa"] = float(stiffness["c55_pa"])
        properties["c66_pa"] = float(stiffness["c66_pa"])
    elif sym == "anisotropic":
        properties["voigt_21_pa"] = [float(v) for v in stiffness["upper_triangle_pa"]]

    rot = el_module.get("crystal_rotation_so3")
    if isinstance(rot, Sequence) and not isinstance(rot, (str, bytes)):
        properties["crystal_rotation_so3"] = [[float(v) for v in row] for row in rot]

    damping = el_module.get("damping")
    if isinstance(damping, Mapping):
        damping_kind = str(damping.get("kind") or "none").strip().lower()
        if damping_kind == "mass_proportional":
            eta_val = damping.get("eta_m_per_s")
            if eta_val is not None:
                eta_f = float(eta_val)
                if eta_f > 0.0 or (
                    eta_f == 0.0
                    and saved_properties is not None
                    and saved_properties.get("mechanical_damping_eta_m_per_s") == 0.0
                ):
                    properties["mechanical_damping_eta_m_per_s"] = eta_f
        elif damping_kind == "kelvin_voigt":
            visc = [float(v) for v in damping["viscosity_voigt_pa_s"]]
            preserved_fq = False
            if saved_properties is not None and isinstance(
                saved_properties.get("mechanical_damping"), Mapping
            ):
                saved_md = saved_properties["mechanical_damping"]
                if (
                    str(saved_md.get("kind") or "").strip().lower() == "kelvin_voigt"
                    and saved_md.get("fq_longitudinal_hz") is not None
                    and saved_md.get("fq_transverse_hz") is not None
                ):
                    try:
                        from fullmag.model.mechanics import (
                            KelvinVoigtDamping,
                            elasticity_from_catalog_properties,
                        )

                        fq_l = float(saved_md["fq_longitudinal_hz"])
                        fq_t = float(saved_md["fq_transverse_hz"])
                        stiff_6x6 = elasticity_from_catalog_properties(properties).voigt_matrix_6x6()
                        resolved_visc = KelvinVoigtDamping.from_fQ(
                            fQ_longitudinal=fq_l, fQ_transverse=fq_t
                        ).resolve_viscosity_voigt_pa_s(stiff_6x6)
                        if len(visc) == 21 and all(
                            math.isclose(a, b, rel_tol=1.0e-12, abs_tol=1.0e-15)
                            for a, b in zip(resolved_visc, visc)
                        ):
                            properties["mechanical_damping"] = {
                                "kind": "kelvin_voigt",
                                "fq_longitudinal_hz": fq_l,
                                "fq_transverse_hz": fq_t,
                            }
                            preserved_fq = True
                    except (ValueError, TypeError):
                        preserved_fq = False
            if not preserved_fq:
                properties["mechanical_damping"] = {
                    "kind": "kelvin_voigt",
                    "viscosity_voigt_pa_s": visc,
                }
        elif damping_kind == "rayleigh":
            properties["mechanical_damping"] = {
                "kind": "rayleigh",
                "alpha_r_per_s": float(damping["alpha_r_per_s"]),
                "beta_r_s": float(damping["beta_r_s"]),
            }
        elif damping_kind == "combined":
            properties["mechanical_damping"] = {
                "kind": "combined",
                "eta_m_per_s": float(damping["eta_m_per_s"]),
                "viscosity_voigt_pa_s": [float(v) for v in damping["viscosity_voigt_pa_s"]],
            }


def _cubic_stiffness_for_lambda(properties: Mapping[str, Any]) -> tuple[float, float, float] | None:
    sym = properties.get("elastic_symmetry")
    if sym == "cubic" and all(properties.get(k) is not None for k in ("c11_pa", "c12_pa", "c44_pa")):
        return (
            float(properties["c11_pa"]),
            float(properties["c12_pa"]),
            float(properties["c44_pa"]),
        )
    if sym == "isotropic" and all(
        properties.get(k) is not None for k in ("youngs_modulus_pa", "poissons_ratio")
    ):
        e_val = float(properties["youngs_modulus_pa"])
        nu_val = float(properties["poissons_ratio"])
        lam = (e_val * nu_val) / ((1.0 + nu_val) * (1.0 - 2.0 * nu_val))
        mu = e_val / (2.0 * (1.0 + nu_val))
        return (lam + 2.0 * mu, lam, mu)
    return None


def _overlay_magnetoelastic_module(
    properties: dict[str, Any],
    mel_module: Mapping[str, Any],
    saved_properties: Mapping[str, Any] | None = None,
) -> None:
    """Overlay canonical ObjectMagnetoelasticModuleIR fields onto catalog properties."""
    law = mel_module.get("law")
    if not isinstance(law, Mapping):
        return
    kind = str(law.get("kind") or "").strip().lower()
    if kind not in MAGNETOELASTIC_KINDS:
        return

    for key in _MAGNETOELASTIC_PROPERTY_KEYS:
        properties.pop(key, None)

    properties["magnetoelastic_kind"] = kind
    if kind == "isotropic":
        properties["lambda_s"] = float(law["lambda_s"])
    elif kind == "cubic":
        b1 = float(law["b1"])
        b2 = float(law["b2"])
        stiff = _cubic_stiffness_for_lambda(properties)
        preserved_l100 = False
        preserved_l111 = False
        if saved_properties is not None and stiff is not None:
            c11, c12, c44 = stiff
            if saved_properties.get("lambda_100") is not None:
                l100 = float(saved_properties["lambda_100"])
                if math.isclose(-1.5 * l100 * (c11 - c12), b1, rel_tol=1.0e-12, abs_tol=1.0e-6):
                    properties["lambda_100"] = saved_properties["lambda_100"]
                    preserved_l100 = True
            if saved_properties.get("lambda_111") is not None:
                l111 = float(saved_properties["lambda_111"])
                if math.isclose(-3.0 * l111 * c44, b2, rel_tol=1.0e-12, abs_tol=1.0e-6):
                    properties["lambda_111"] = saved_properties["lambda_111"]
                    preserved_l111 = True
        if not preserved_l100:
            properties["b1_j_m3"] = b1
        if not preserved_l111:
            properties["b2_j_m3"] = b2
    elif kind == "hexagonal":
        properties["b1_j_m3"] = float(law["b1_pa"])
        properties["b2_j_m3"] = float(law["b2_pa"])
        properties["b3_j_m3"] = float(law["b3_pa"])
        properties["b4_j_m3"] = float(law["b4_pa"])

    ref = mel_module.get("anisotropy_reference")
    if isinstance(ref, str) and ref.strip().lower() in ANISOTROPY_REFERENCES:
        properties["anisotropy_reference"] = ref.strip().lower()
    if isinstance(mel_module.get("include_lattice_rotation"), bool):
        properties["include_lattice_rotation"] = mel_module["include_lattice_rotation"]


def _freeze_for_signature(value: object) -> Any:
    if isinstance(value, Mapping):
        return tuple(sorted((str(k), _freeze_for_signature(v)) for k, v in value.items()))
    if isinstance(value, (list, tuple)):
        return tuple(_freeze_for_signature(item) for item in value)
    if isinstance(value, float) and not isinstance(value, bool):
        return 0.0 if value == 0.0 else value
    return value


def _property_signature(material_class: str, properties: Mapping[str, Any]) -> tuple[Any, ...]:
    return (material_class, *(_freeze_for_signature(properties.get(key)) for key in _ALL_PROPERTY_KEYS))


def reconcile_material_assets(
    value: object,
    geometries: Sequence[Mapping[str, Any]],
    *,
    elasticity_modules: Sequence[Mapping[str, Any]] | None = None,
    magnetoelastic_modules: Sequence[Mapping[str, Any]] | None = None,
) -> dict[str, Any]:
    """Merge current DSL coefficients into identity metadata without overwriting them.

    A human may edit just one member of a formerly shared material. Such a
    divergence creates a deterministic independent asset with the same source.
    Deleted objects may leave unassigned materials; new objects have no source.
    """
    metadata = canonical_material_assets(value)
    materials = metadata["materials"]
    by_id = {entry["id"]: entry for entry in materials}
    previous_assignments = metadata["assignments"]
    el_by_oid = {
        str(mod["object_id"]): mod
        for mod in (elasticity_modules or ())
        if isinstance(mod, Mapping) and mod.get("object_id")
    }
    mel_by_oid = {
        str(mod["object_id"]): mod
        for mod in (magnetoelastic_modules or ())
        if isinstance(mod, Mapping) and mod.get("object_id")
    }
    groups: dict[str, dict[tuple[Any, ...], list[tuple[str, dict[str, Any]]]]] = {}
    assignments: dict[str, str] = {}
    object_ids: dict[str, str] = {}
    inactive: dict[str, list[str]] = {}
    active_without_coefficient: dict[str, list[str]] = {}

    for geometry in geometries:
        role = str(geometry.get("role") or "magnet")
        if role not in {"magnet", "solid"}:
            continue
        name = str(geometry.get("name") or geometry.get("object_id") or "")
        object_id = _text(
            geometry.get("object_id") or metadata["object_ids"].get(name) or name,
            "material_assets object ID",
        )
        material_id = previous_assignments.get(object_id)

        if role == "solid":
            raw_solid_mat = geometry.get("material")
            has_catalog_el = (
                object_id in el_by_oid
                and isinstance(el_by_oid[object_id].get("stiffness"), Mapping)
                and str(el_by_oid[object_id]["stiffness"].get("symmetry") or "").strip().lower()
                in _ELASTIC_SYMMETRY_ALIASES
            )
            if material_id is None and not isinstance(raw_solid_mat, Mapping) and not has_catalog_el:
                continue
            if name in object_ids:
                raise ValueError(f"material_assets contains duplicate geometry name {name!r}")
            object_ids[name] = object_id
            if object_id in assignments:
                raise ValueError(f"material_assets contains duplicate object ID {object_id!r}")

            saved_props = by_id[material_id]["properties"] if material_id is not None else None
            merged: dict[str, Any] = copy.deepcopy(dict(saved_props)) if saved_props is not None else {}
            if isinstance(raw_solid_mat, Mapping):
                has_raw_md = raw_solid_mat.get("mechanical_damping") is not None
                has_raw_eta = raw_solid_mat.get("mechanical_damping_eta_m_per_s") is not None
                if has_raw_md and not has_raw_eta:
                    merged.pop("mechanical_damping_eta_m_per_s", None)
                elif has_raw_eta and not has_raw_md:
                    merged.pop("mechanical_damping", None)
                for key, val in raw_solid_mat.items():
                    if key in _MECHANICAL_PROPERTY_KEYS:
                        merged[key] = copy.deepcopy(val)
            if object_id in el_by_oid:
                _overlay_elasticity_module(merged, el_by_oid[object_id], saved_props)
            properties = _properties(
                merged,
                f"material_assets object {object_id!r}.properties",
                material_class="elastic_solid",
            )
            if material_id is None:
                stem_name = str(geometry.get("name") or object_id)
                stem = f"mat:{stem_name}"
                candidate = stem
                suffix = 1
                while candidate in by_id:
                    candidate = f"{stem}:{suffix}"
                    suffix += 1
                by_id[candidate] = {
                    "id": candidate,
                    "name": f"{stem_name} material",
                    "material_class": "elastic_solid",
                    "properties": properties,
                    "references": [],
                }
                materials.append(by_id[candidate])
                assignments[object_id] = candidate
                continue
            assignments[object_id] = material_id
            signature = _property_signature("elastic_solid", properties)
            groups.setdefault(material_id, {}).setdefault(signature, []).append((object_id, properties))
            continue

        # role == "magnet"
        if name in object_ids:
            raise ValueError(f"material_assets contains duplicate geometry name {name!r}")
        object_ids[name] = object_id
        if object_id in assignments:
            raise ValueError(f"material_assets contains duplicate object ID {object_id!r}")

        if material_id is None:
            raw_mag = _mapping(
                geometry.get("material"),
                f"material_assets object {object_id!r}.properties",
            )
            merged_new: dict[str, Any] = {key: raw_mag.get(key) for key in _PROPERTY_KEYS}
            inferred_class = "ferromagnet"
            if object_id in el_by_oid and object_id in mel_by_oid:
                candidate_props = dict(merged_new)
                _overlay_elasticity_module(candidate_props, el_by_oid[object_id])
                _overlay_magnetoelastic_module(candidate_props, mel_by_oid[object_id])
                if (
                    candidate_props.get("elastic_symmetry") is not None
                    and candidate_props.get("magnetoelastic_kind") is not None
                ):
                    merged_new = candidate_props
                    inferred_class = "magnetoelastic"
            properties = _properties(
                merged_new,
                f"material_assets object {object_id!r}.properties",
                material_class=inferred_class,
            )
            stem_name = str(geometry.get("name") or object_id)
            stem = f"mat:{stem_name}"
            candidate = stem
            suffix = 1
            while candidate in by_id:
                candidate = f"{stem}:{suffix}"
                suffix += 1
            new_entry: dict[str, Any] = {
                "id": candidate,
                "name": f"{stem_name} material",
            }
            if inferred_class != "ferromagnet":
                new_entry["material_class"] = inferred_class
            new_entry["properties"] = properties
            new_entry["references"] = []
            by_id[candidate] = new_entry
            materials.append(by_id[candidate])
            assignments[object_id] = candidate
            continue

        assignments[object_id] = material_id
        original = by_id[material_id]
        orig_class = original.get("material_class", "ferromagnet")
        raw_mag = _mapping(
            geometry.get("material"),
            f"material_assets object {object_id!r}.properties",
        )
        merged_mag: dict[str, Any] = {key: raw_mag.get(key) for key in _PROPERTY_KEYS}
        if orig_class == "magnetoelastic":
            saved_props = original["properties"]
            for key in (*_MECHANICAL_PROPERTY_KEYS, *_MAGNETOELASTIC_PROPERTY_KEYS):
                if key in saved_props:
                    merged_mag[key] = copy.deepcopy(saved_props[key])
            if object_id in el_by_oid:
                _overlay_elasticity_module(merged_mag, el_by_oid[object_id], saved_props)
            if object_id in mel_by_oid:
                _overlay_magnetoelastic_module(merged_mag, mel_by_oid[object_id], saved_props)

        properties = _properties(
            merged_mag,
            f"material_assets object {object_id!r}.properties",
            material_class=orig_class,
        )
        # An inactive zero DMI coefficient has no executable DSL assignment:
        # assigning zero there would register an explicit DMI interaction.
        # Preserve only this authoring-only zero from editable asset metadata.
        # Explicit DSL coefficients always win; absent nonzero coefficients
        # are never restored, and source baselines never supply live values.
        enabled_kinds = {
            term.get("kind") for term in geometry.get("physics_stack") or []
            if isinstance(term, Mapping) and term.get("enabled", True) is not False
        }
        for key, kind in _DMI_KINDS.items():
            saved = original["properties"][key]
            if (key in metadata.get("active_dmi_without_coefficient", {}).get(object_id, ())
                    and properties[key] in (None, 0) and kind in enabled_kinds):
                # The script needs an executable zero to preserve an enabled
                # interaction. The catalog copy still has an unset coefficient.
                properties[key] = None
                active_without_coefficient.setdefault(object_id, []).append(key)
            elif (properties[key] is None and saved == 0 and kind not in enabled_kinds
                    and not (key == "Dind" and "rotated_interfacial_dmi" in enabled_kinds)):
                properties[key] = 0.0
        if flags := _inactive_dmi(geometry.get("physics_stack") or []):
            inactive[object_id] = flags
        signature = _property_signature(orig_class, properties)
        groups.setdefault(material_id, {}).setdefault(signature, []).append((object_id, properties))

    for material_id, variants in groups.items():
        material = by_id[material_id]
        mat_class = material.get("material_class", "ferromagnet")
        original_signature = _property_signature(mat_class, material["properties"])
        primary = original_signature if original_signature in variants else min(
            variants, key=lambda signature: min(item[0] for item in variants[signature])
        )
        original = copy.deepcopy(material)
        for signature, objects in variants.items():
            if signature == primary:
                material["properties"] = objects[0][1]
                continue
            fork = copy.deepcopy(original)
            fork["id"] = _fork_id(material_id, min(item[0] for item in objects), by_id)
            fork["properties"] = objects[0][1]
            materials.append(fork)
            by_id[fork["id"]] = fork
            for object_id, _properties_value in objects:
                assignments[object_id] = fork["id"]

    result: dict[str, Any] = {
        "version": MATERIAL_ASSETS_VERSION,
        "materials": materials,
        "assignments": assignments,
        "object_ids": object_ids,
    }
    if inactive:
        result["inactive_dmi"] = inactive
    if active_without_coefficient:
        result["active_dmi_without_coefficient"] = active_without_coefficient
    return result


def add_published_material_asset(
    metadata: dict[str, Any],
    *,
    name: str,
    object_id: str,
    display_name: str,
    source: dict[str, Any],
    properties: dict[str, Any],
    active_dmi: set[str],
    material_class: str | None = None,
) -> None:
    """Store a new model copy while keeping the source coefficients immutable."""
    resolved_class = _material_class(
        material_class if material_class is not None else source.get("material_class"),
        f"material_assets object {object_id!r}",
    )
    occupied = {entry["id"]: entry for entry in metadata["materials"]}
    asset_id = _fork_id(source["catalog_id"], object_id, occupied)
    canonical_props = _properties(
        properties,
        f"material_assets object {object_id!r}.properties",
        material_class=resolved_class,
    )
    entry: dict[str, Any] = {
        "id": asset_id,
        "name": display_name,
    }
    if resolved_class != "ferromagnet":
        entry["material_class"] = resolved_class
    entry["properties"] = canonical_props
    entry["references"] = copy.deepcopy(source["references"])
    entry["source"] = source
    metadata["materials"].append(entry)
    metadata["object_ids"][name] = object_id
    metadata["assignments"][object_id] = asset_id
    if resolved_class == "elastic_solid":
        for field in ("inactive_dmi", "active_dmi_without_coefficient"):
            if field in metadata:
                metadata[field].pop(object_id, None)
        return
    flags = {
        "inactive_dmi": [key for key in _DMI_KINDS if key not in active_dmi and canonical_props[key] is not None],
        "active_dmi_without_coefficient": [key for key in _DMI_KINDS if key in active_dmi and canonical_props[key] is None],
    }
    for field, values in flags.items():
        if values:
            metadata.setdefault(field, {})[object_id] = values
        elif field in metadata:
            metadata[field].pop(object_id, None)


def _fork_id(material_id: str, object_id: str, occupied: Mapping[str, Any]) -> str:
    digest = hashlib.sha256((material_id + "\0" + object_id).encode("utf-8")).hexdigest()[:24]
    candidate = f"mat:script:{digest}"
    suffix = 1
    while candidate in occupied:
        candidate = f"mat:script:{digest}:{suffix}"
        suffix += 1
    return candidate
