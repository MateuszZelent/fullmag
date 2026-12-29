"""Canonical normalized AuthoringDoc model and shared SceneDocument/script_builder decoders."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
import copy
from dataclasses import dataclass, field
import math
from typing import Any

from fullmag.model.current_transport import (
    CurrentSourceDrive,
    CurrentSourceInterfacePair,
    CurrentSourceOuterTerminal,
    CurrentSourceTerminalObservation,
    ExternalLeadCurrentSource,
    ExternalLeadPreparation,
    TerminalLeadExtension,
    _CURRENT_SOURCE_MAX_ITEMS,
)
from fullmag.model.energy import RotatedInterfacialDMI
from fullmag.model.problem import FdmPbc
from fullmag.model.study import validate_preconditioner_workspace


INTERACTION_ORDER: tuple[str, ...] = (
    "exchange",
    "demag",
    "interfacial_dmi",
    "bulk_dmi",
    "uniaxial_anisotropy",
    "cubic_anisotropy",
)


class PinnedFemMeshSourceOutsideRoot(ValueError):
    """A pinned domain mesh cannot be carried by this source script."""


_ADAPTIVE_TIMESTEP_NUMERIC_FIELDS: tuple[str, ...] = (
    "atol",
    "rtol",
    "dt_initial",
    "dt_min",
    "dt_max",
    "safety",
    "growth_limit",
    "shrink_limit",
    "max_spin_rotation",
    "norm_tolerance",
)


def frequency_workspace_bytes(stage: Mapping[str, object]) -> int | None:
    """Preserve exact byte counts across both scene aliases and script exports."""
    selected = stage.get("frequency_solver_preconditioner") or stage.get("solver_preconditioner")
    budget = None
    for key in ("frequency_solver_preconditioner_workspace_bytes", "solver_preconditioner_workspace_bytes"):
        value = stage.get(key)
        if value is not None:
            method = stage.get("frequency_solver_method") or stage.get("solver_method")
            size = validate_preconditioner_workspace(selected, value, method=method)
            if budget is not None and size != budget:
                raise ValueError("conflicting solver_preconditioner_workspace_bytes")
            budget = size
    return budget


def validate_fem_domain_mesh_reference(
    value: object,
    *,
    context: str = "SceneDocument.study.fem_domain_mesh",
) -> dict[str, object]:
    """Validate the portable, content-pinned reference to a native FEM mesh."""
    if not isinstance(value, Mapping):
        raise ValueError(f"{context} must be an object")
    entry = dict(value)
    expected_fields = frozenset({"source", "sha256", "build_requested"})
    if set(entry) != expected_fields:
        missing = expected_fields - set(entry)
        unknown = set(entry) - expected_fields
        details = []
        if missing:
            details.append("missing " + ", ".join(sorted(missing)))
        if unknown:
            details.append(
                "unsupported " + ", ".join(sorted(str(key) for key in unknown))
            )
        raise ValueError(f"{context} has invalid fields: {'; '.join(details)}")

    source = entry["source"]
    if not isinstance(source, str) or not source or source.strip() != source:
        raise ValueError(f"{context}.source must be a non-empty relative path")
    components = source.split("/")
    if (
        source.startswith("/")
        or "\\" in source
        or ":" in source
        or "\x00" in source
        or any(component in {"", ".", ".."} for component in components)
        or not source.endswith(".fullmag-mesh")
    ):
        raise ValueError(
            f"{context}.source must be a normalized relative .fullmag-mesh path"
        )

    digest = entry["sha256"]
    if (
        not isinstance(digest, str)
        or len(digest) != 64
        or any(character not in "0123456789abcdef" for character in digest)
    ):
        raise ValueError(
            f"{context}.sha256 must be 64 lowercase hexadecimal characters"
        )

    build_requested = entry["build_requested"]
    if not isinstance(build_requested, bool):
        raise ValueError(f"{context}.build_requested must be a bool")
    return {
        "source": source,
        "sha256": digest,
        "build_requested": build_requested,
    }


def normalize_adaptive_timestep_fields(
    adaptive: Mapping[str, object],
    *,
    context: str = "adaptive_timestep",
) -> dict[str, float]:
    """Coerce numeric ``AdaptiveTimestep`` fields from JSON/UI dicts, omitting blank/None values."""
    normalized: dict[str, float] = {}
    for key in _ADAPTIVE_TIMESTEP_NUMERIC_FIELDS:
        if key not in adaptive:
            continue
        raw = adaptive[key]
        if raw is None or (isinstance(raw, str) and not raw.strip()):
            continue
        if isinstance(raw, bool):
            raise ValueError(f"{context}.{key} must be a finite number, got bool")
        if isinstance(raw, (int, float)):
            num = float(raw)
        elif isinstance(raw, str):
            try:
                num = float(raw.strip())
            except ValueError as exc:
                raise ValueError(
                    f"{context}.{key} must be a finite number, got {raw!r}"
                ) from exc
        else:
            raise ValueError(
                f"{context}.{key} must be a finite number, got {type(raw).__name__}"
            )
        if not math.isfinite(num):
            raise ValueError(f"{context}.{key} must be finite, got {raw!r}")
        normalized[key] = num
    return normalized


def normalize_region_vars_mapping(raw: object) -> dict[tuple[str, str], str]:
    """Normalize ``region_vars`` from Python tuple-keyed dicts OR JSON-safe encodings.

    Supported formats:
    1. ``{(object_id, region_id): var_name}`` (Python mapping with 2-tuple keys)
    2. ``{"object_id::region_id": var_name}`` or ``{"object_id:region_id": var_name}``
       (JSON object with delimited string keys; ``"obj:reg"`` registers both
       ``(obj, "obj:reg")`` and ``(obj, "reg")`` so both full and leaf region IDs resolve)
    3. ``[{"object_id": ..., "region_id": ..., "var": ...}]`` (JSON list of objects;
       accepts ``"var"``, ``"var_name"``, or ``"name"``)
    4. ``[[object_id, region_id, var_name], ...]`` or ``[[[object_id, region_id], var_name], ...]``
    """
    result: dict[tuple[str, str], str] = {}
    if isinstance(raw, Mapping):
        for key, value in raw.items():
            if not isinstance(value, str) or not value.strip():
                continue
            var_name = value.strip()
            if isinstance(key, tuple) and len(key) == 2:
                result[(str(key[0]), str(key[1]))] = var_name
            elif isinstance(key, str) and key.strip():
                text = key.strip()
                if "::" in text:
                    oid, rid = text.split("::", 1)
                    if oid and rid:
                        result[(oid, rid)] = var_name
                elif ":" in text:
                    oid, leaf = text.split(":", 1)
                    if oid and leaf:
                        result[(oid, text)] = var_name
                        result.setdefault((oid, leaf), var_name)
    elif isinstance(raw, Sequence) and not isinstance(raw, (str, bytes)):
        for entry in raw:
            if isinstance(entry, Mapping):
                oid = entry.get("object_id")
                rid = entry.get("region_id")
                var = entry.get("var") or entry.get("var_name") or entry.get("name")
                if (
                    isinstance(oid, str)
                    and oid.strip()
                    and isinstance(rid, str)
                    and rid.strip()
                    and isinstance(var, str)
                    and var.strip()
                ):
                    result[(oid.strip(), rid.strip())] = var.strip()
            elif isinstance(entry, Sequence) and not isinstance(entry, (str, bytes)):
                if len(entry) == 3 and all(isinstance(x, str) and x.strip() for x in entry):
                    result[(entry[0].strip(), entry[1].strip())] = entry[2].strip()
                elif (
                    len(entry) == 2
                    and isinstance(entry[0], Sequence)
                    and not isinstance(entry[0], (str, bytes))
                    and len(entry[0]) == 2
                    and isinstance(entry[1], str)
                    and entry[1].strip()
                ):
                    result[(str(entry[0][0]), str(entry[0][1]))] = entry[1].strip()
    return result


@dataclass
class AuthoringDoc:
    """Normalized authoring document bridging SceneDocument and LoadedProblem + overrides."""

    name: str = "study"
    surface: str = "study"
    source_kind: str = "scene_document"
    objects: list[dict[str, object]] = field(default_factory=list)
    materials: dict[str, dict[str, object]] = field(default_factory=dict)
    regions: list[dict[str, object]] = field(default_factory=list)
    couplings: list[dict[str, object]] = field(default_factory=list)
    antennas: dict[str, list[dict[str, object]]] = field(default_factory=dict)
    transports: dict[str, list[dict[str, object]]] = field(default_factory=dict)
    mechanics: dict[str, list[dict[str, object]]] = field(default_factory=dict)
    mtj: dict[str, list[dict[str, object]]] = field(default_factory=dict)
    mesh: dict[str, object] = field(default_factory=dict)
    stages: list[dict[str, object]] = field(default_factory=list)
    execution_intent: dict[str, object] = field(default_factory=dict)
    runtime: dict[str, object] = field(default_factory=dict)
    solver: dict[str, object] = field(default_factory=dict)
    outputs: dict[str, object] = field(default_factory=dict)
    metadata: dict[str, object] = field(default_factory=dict)


def normalize_stage_mechanics_fields(stage: Mapping[str, object]) -> dict[str, object]:
    """Project legacy nested mechanics IR into canonical stage authoring fields."""
    result = dict(stage)
    for key in ("include_mechanics", "eigen_include_mechanics", "frequency_include_mechanics"):
        if key in result and type(result[key]) is not bool:
            raise ValueError(f"{key} must be a boolean")
    kind = result.get("kind")
    if kind in ("eigenmodes", "frequency_response"):
        prefix = "eigen_" if kind == "eigenmodes" else "frequency_"
        for field in ("include_mechanics", "equilibrium_mechanics", "mechanical_damping_policy"):
            if field in result:
                result.setdefault(prefix + field, result.pop(field))
    raw = result.get("mechanics")
    if not isinstance(raw, Mapping):
        return result
    kind = raw.get("kind")
    if not isinstance(kind, str) or not kind.strip():
        raise ValueError("stage mechanics.kind must be a non-empty string")
    mode = kind.strip().lower()
    if mode == "quasistatic_elasticity":
        mode = "quasistatic"
    if mode not in {"none", "prescribed_strain", "quasistatic", "elastodynamics"}:
        raise ValueError(f"unsupported stage mechanics.kind {kind!r}")
    result["mechanics"] = mode
    for source, target in (
        ("mechanical_dt", "mechanical_dt"),
        ("picard_tolerance", "elastic_rtol"),
        ("elastic_rtol", "elastic_rtol"),
        ("mechanical_scheme", "mechanical_scheme"),
        ("scheme", "mechanical_scheme"),
        ("mechanical_solver", "mechanical_solver"),
        ("solver", "mechanical_solver"),
        ("mechanical_layout", "mechanical_layout"),
        ("rho_inf", "rho_inf"),
        ("kinematics", "kinematics"),
        ("newton_max_iterations", "newton_max_iterations"),
        ("newton_rtol", "newton_rtol"),
        ("newton_atol", "newton_atol"),
        ("load_steps", "load_steps"),
    ):
        if source in raw:
            # The nested mechanics payload is the legacy editable source of truth;
            # its flattened companion fields may be stale copies from export.
            result[target] = copy.deepcopy(raw[source])
    return result


def _mapping(value: object, context: str) -> dict[str, object]:
    if not isinstance(value, Mapping):
        raise ValueError(f"{context} must be an object")
    return dict(value)


def _finite_number(value: object, context: str) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ValueError(f"{context} must be a finite number")
    result = float(value)
    if not math.isfinite(result):
        raise ValueError(f"{context} must be a finite number")
    return result


def _number_or_none(value: Any) -> float | str | None:
    if value is None:
        return None
    if isinstance(value, str):
        stripped = value.strip()
        if not stripped:
            return None
        if stripped.lower() == "auto":
            return "auto"
        try:
            return float(stripped)
        except ValueError:
            return None
    if isinstance(value, (int, float)):
        return float(value)
    return None


def scene_pbc_from_ir(value: object) -> FdmPbc | None:
    """Decode the canonical PBC object without lossy Python coercions."""
    if value is None:
        return None
    if isinstance(value, FdmPbc):
        return value
    if not isinstance(value, Mapping):
        raise TypeError("SceneDocument.study.pbc must be an object or null")

    unknown = set(value) - {"axes", "demag", "image_counts"}
    if unknown:
        names = ", ".join(sorted(str(name) for name in unknown))
        raise ValueError(f"SceneDocument.study.pbc has unsupported fields: {names}")

    raw_axes = value.get("axes")
    if (
        isinstance(raw_axes, (str, bytes))
        or not isinstance(raw_axes, Sequence)
        or len(raw_axes) != 3
    ):
        raise ValueError("SceneDocument.study.pbc.axes must contain three axis values")
    if any(
        type(axis) is not str or axis not in {"open", "periodic"}
        for axis in raw_axes
    ):
        raise ValueError(
            "SceneDocument.study.pbc.axes values must be 'open' or 'periodic'"
        )

    demag = value.get("demag")
    if type(demag) is not str or demag not in {
        "open",
        "truncated_images",
        "periodic_airbox_k0",
    }:
        raise ValueError(
            "SceneDocument.study.pbc.demag must be 'open', 'truncated_images', "
            "or 'periodic_airbox_k0'"
        )

    image_counts: tuple[int, int, int] | None = None
    if "image_counts" in value and value["image_counts"] is not None:
        raw_counts = value["image_counts"]
        if (
            isinstance(raw_counts, (str, bytes))
            or not isinstance(raw_counts, Sequence)
            or len(raw_counts) != 3
        ):
            raise ValueError(
                "SceneDocument.study.pbc.image_counts must contain three integers or null"
            )
        maximum = (1 << 32) - 1
        if any(
            type(count) is not int or count < 0 or count > maximum
            for count in raw_counts
        ):
            raise ValueError(
                "SceneDocument.study.pbc.image_counts values must be u32 integers"
            )
        image_counts = tuple(raw_counts)

    return FdmPbc(
        axes=tuple(axis == "periodic" for axis in raw_axes),
        demag=demag,
        image_counts=image_counts,
    )


def scene_pbc_to_ir(value: object) -> dict[str, object] | None:
    pbc = scene_pbc_from_ir(value)
    return pbc.to_ir() if pbc is not None else None


def decode_external_lead_preparation(value: object) -> ExternalLeadPreparation:
    entry = dict(_mapping(value, "external_lead_preparation"))
    if set(entry) != {"schema_version", "kind", "revision", "extensions", "drives"}:
        raise ValueError("external_lead_preparation has unknown or missing fields")
    if entry.pop("kind") != "isolated_branch_straight_stubs":
        raise ValueError("unsupported external_lead_preparation kind")
    extensions, drives = entry["extensions"], entry["drives"]
    if not isinstance(extensions, list) or not isinstance(drives, list):
        raise ValueError("external_lead_preparation extensions and drives must be lists")
    if (
        not 2 <= len(extensions) <= 128
        or not drives
        or len(drives) * len(extensions) > _CURRENT_SOURCE_MAX_ITEMS
    ):
        raise ValueError(
            "external_lead_preparation exceeds bounded input support before construction"
        )
    for values, key in (
        (extensions, "boundary_markers"),
        (drives, "outer_terminal_currents_a"),
    ):
        count = 0
        for raw in values:
            item = _mapping(raw, "external_lead_preparation entry")
            controls = item.get(key)
            expected_type = list if key == "boundary_markers" else Mapping
            if not isinstance(controls, expected_type):
                raise ValueError(
                    f"external_lead_preparation.{key} has an invalid shape"
                )
            count += len(controls)
            if count > _CURRENT_SOURCE_MAX_ITEMS:
                raise ValueError(
                    "external_lead_preparation exceeds bounded input support before construction"
                )
    groups = (
        (
            "extensions",
            TerminalLeadExtension,
            {
                "id",
                "observation_id",
                "object_id",
                "boundary_markers",
                "length_m",
                "outward_direction_xyz",
                "conductivity_spm",
                "layers",
            },
        ),
        (
            "drives",
            CurrentSourceDrive,
            {"id", "port_mode_ref", "outer_terminal_currents_a"},
        ),
    )
    for name, cls, fields in groups:
        values = []
        for raw in entry[name]:
            item = _mapping(raw, f"external_lead_preparation.{name}")
            required = fields - {"layers"} if name == "extensions" else fields
            if not required <= item.keys() or not item.keys() <= fields:
                raise ValueError(
                    f"external_lead_preparation.{name} has unknown or missing fields"
                )
            values.append(cls(**item))
        entry[name] = values
    return ExternalLeadPreparation(**entry)


def decode_conservative_current_source(value: object) -> ExternalLeadCurrentSource:
    entry = dict(_mapping(value, "conservative_current_source"))
    fields = {
        "schema_version",
        "kind",
        "revision",
        "device_stable_vertex_ids",
        "lead_mesh",
        "lead_stable_vertex_ids",
        "lead_conductivity_spm_per_element",
        "interface_pairs",
        "outer_terminals",
        "terminal_observations",
        "drives",
    }
    if set(entry) != fields:
        raise ValueError("conservative_current_source has unknown or missing fields")
    if entry.pop("kind") != "external_lead_current":
        raise ValueError("unsupported conservative_current_source kind")
    groups = (
        (
            "interface_pairs",
            CurrentSourceInterfacePair,
            {"id", "device_face_vertex_ids", "lead_face_vertex_ids", "vertex_pairs"},
        ),
        (
            "outer_terminals",
            CurrentSourceOuterTerminal,
            {"id", "boundary_face_vertex_ids"},
        ),
        (
            "terminal_observations",
            CurrentSourceTerminalObservation,
            {"id", "object_id", "interface_pair_ids"},
        ),
        (
            "drives",
            CurrentSourceDrive,
            {"id", "port_mode_ref", "outer_terminal_currents_a"},
        ),
    )
    for name, cls, keys in groups:
        if not isinstance(entry[name], list):
            raise ValueError(f"conservative_current_source.{name} must be a list")
        values = []
        for raw in entry[name]:
            item = _mapping(raw, f"conservative_current_source.{name}")
            if set(item) != keys:
                raise ValueError(
                    f"conservative_current_source.{name} has unknown or missing fields"
                )
            values.append(cls(**item))
        entry[name] = values
    return ExternalLeadCurrentSource(**entry)


def canonical_material_constitutive_hint(
    raw: object,
    *,
    context: str = "SceneDocument.study.visualization_hint.material_constitutive",
) -> dict[str, dict[str, Any]]:
    """Validate and canonicalize ``visualization_hint.material_constitutive``."""
    if not isinstance(raw, Mapping):
        raise ValueError(f"{context} must be an object")
    allowed_entry_keys = {
        "gamma",
        "lande_g",
        "conductivity",
        "density",
        "magnetoelastic",
    }
    allowed_magnetoelastic_keys = {"enabled", "b1", "b2", "c11", "c12", "c44"}
    canonical: dict[str, dict[str, Any]] = {}
    for raw_key, raw_entry in raw.items():
        if not isinstance(raw_key, str) or not raw_key.strip():
            raise ValueError(f"{context} keys must be non-empty strings")
        entry_ctx = f"{context}[{raw_key!r}]"
        if not isinstance(raw_entry, Mapping):
            raise ValueError(f"{entry_ctx} must be an object")
        unknown = sorted(str(k) for k in set(raw_entry) - allowed_entry_keys)
        if unknown:
            raise ValueError(
                f"{entry_ctx} has unsupported fields: {', '.join(unknown)}"
            )
        entry_out: dict[str, Any] = {}
        for num_key in ("gamma", "lande_g", "conductivity", "density"):
            if num_key in raw_entry and raw_entry[num_key] is not None:
                entry_out[num_key] = _finite_number(
                    raw_entry[num_key], f"{entry_ctx}.{num_key}"
                )
        if "magnetoelastic" in raw_entry and raw_entry["magnetoelastic"] is not None:
            raw_me = raw_entry["magnetoelastic"]
            me_ctx = f"{entry_ctx}.magnetoelastic"
            if not isinstance(raw_me, Mapping):
                raise ValueError(f"{me_ctx} must be an object")
            unknown_me = sorted(
                str(k) for k in set(raw_me) - allowed_magnetoelastic_keys
            )
            if unknown_me:
                raise ValueError(
                    f"{me_ctx} has unsupported fields: {', '.join(unknown_me)}"
                )
            me_out: dict[str, Any] = {}
            if "enabled" in raw_me and raw_me["enabled"] is not None:
                if not isinstance(raw_me["enabled"], bool):
                    raise ValueError(f"{me_ctx}.enabled must be a boolean")
                me_out["enabled"] = raw_me["enabled"]
            for me_num_key in ("b1", "b2", "c11", "c12", "c44"):
                if me_num_key in raw_me and raw_me[me_num_key] is not None:
                    me_out[me_num_key] = _finite_number(
                        raw_me[me_num_key], f"{me_ctx}.{me_num_key}"
                    )
            if me_out:
                entry_out["magnetoelastic"] = me_out
        if entry_out:
            canonical[raw_key] = entry_out
    return canonical


def normalize_axis3(value: object) -> list[float]:
    if isinstance(value, (list, tuple)) and len(value) == 3:
        try:
            return [float(value[0]), float(value[1]), float(value[2])]
        except (TypeError, ValueError):
            return [0.0, 0.0, 1.0]
    return [0.0, 0.0, 1.0]


def normalize_unit_axis3(
    value: object,
    *,
    field: str,
    fallback: tuple[float, float, float],
) -> list[float]:
    if value is None:
        raw = list(fallback)
    elif isinstance(value, (list, tuple)) and len(value) == 3:
        raw = []
        for idx, item in enumerate(value):
            if isinstance(item, bool) or not isinstance(item, (int, float)):
                raise ValueError(f"{field}[{idx}] must be a finite number")
            numeric = float(item)
            if not math.isfinite(numeric):
                raise ValueError(f"{field}[{idx}] must be finite")
            raw.append(numeric)
    else:
        raise ValueError(f"{field} must be a 3-element numeric vector")
    norm = math.sqrt(raw[0] * raw[0] + raw[1] * raw[1] + raw[2] * raw[2])
    if norm <= 1e-12:
        raise ValueError(f"{field} must have nonzero norm")
    return [raw[0] / norm, raw[1] / norm, raw[2] / norm]


def default_interaction_params(
    kind: str,
    *,
    material_dind: object,
    material_dbulk: object,
) -> dict[str, object] | None:
    if kind == "interfacial_dmi":
        dind = _number_or_none(material_dind)
        return {
            "dind": dind if dind is not None else 1e-3,
            "interface_normal": [0.0, 0.0, 1.0],
        }
    if kind == "bulk_dmi":
        dbulk = _number_or_none(material_dbulk)
        return {"dbulk": dbulk if dbulk is not None else 1e-3}
    if kind == "uniaxial_anisotropy":
        return {"ku1": 0.0, "ku2": 0.0, "axis": [0.0, 0.0, 1.0]}
    if kind == "cubic_anisotropy":
        return {
            "kc1": 0.0,
            "kc2": 0.0,
            "kc3": 0.0,
            "axis1": [1.0, 0.0, 0.0],
            "axis2": [0.0, 1.0, 0.0],
        }
    return None


def normalize_interaction_entry(
    raw: object,
    *,
    material_dind: object,
    material_dbulk: object,
) -> dict[str, object] | None:
    if not isinstance(raw, dict):
        return None
    kind = str(raw.get("kind") or "").strip()
    if kind == "rotated_interfacial_dmi":
        raise ValueError(
            "rotated_interfacial_dmi is study-scoped and cannot appear in object physics_stack"
        )
    if kind not in INTERACTION_ORDER:
        return None
    if kind in {"exchange", "demag"}:
        return {"kind": kind, "enabled": bool(raw.get("enabled", True)), "params": None}
    params = raw.get("params")
    params_map = (
        dict(params)
        if isinstance(params, dict)
        else (
            default_interaction_params(
                kind,
                material_dind=material_dind,
                material_dbulk=material_dbulk,
            )
            or {}
        )
    )
    if kind == "interfacial_dmi":
        dind = _number_or_none(params_map.get("dind"))
        if dind is None:
            dind = _number_or_none(material_dind)
        params_map["dind"] = dind if dind is not None else 1e-3
        params_map["interface_normal"] = normalize_unit_axis3(
            params_map.get("interface_normal"),
            field="interfacial_dmi.interface_normal",
            fallback=(0.0, 0.0, 1.0),
        )
    elif kind == "bulk_dmi":
        dbulk = _number_or_none(params_map.get("dbulk"))
        if dbulk is None:
            dbulk = _number_or_none(material_dbulk)
        params_map["dbulk"] = dbulk if dbulk is not None else 1e-3
    elif kind == "uniaxial_anisotropy":
        ku1 = _number_or_none(params_map.get("ku1"))
        ku2 = _number_or_none(params_map.get("ku2"))
        params_map["ku1"] = ku1 if ku1 is not None else 0.0
        params_map["ku2"] = ku2 if ku2 is not None else 0.0
        params_map["axis"] = normalize_axis3(params_map.get("axis"))
    elif kind == "cubic_anisotropy":
        kc1 = _number_or_none(params_map.get("kc1"))
        kc2 = _number_or_none(params_map.get("kc2"))
        kc3 = _number_or_none(params_map.get("kc3"))
        axis1 = normalize_unit_axis3(
            params_map.get("axis1"),
            field="cubic_anisotropy.axis1",
            fallback=(1.0, 0.0, 0.0),
        )
        axis2 = normalize_unit_axis3(
            params_map.get("axis2"),
            field="cubic_anisotropy.axis2",
            fallback=(0.0, 1.0, 0.0),
        )
        dot = axis1[0] * axis2[0] + axis1[1] * axis2[1] + axis1[2] * axis2[2]
        if abs(dot) >= 1e-6:
            raise ValueError(
                "cubic_anisotropy axis1 and axis2 must be orthogonal "
                "(|c1·c2| / (||c1|| ||c2||) < 1e-6)"
            )
        params_map["kc1"] = kc1 if kc1 is not None else 0.0
        params_map["kc2"] = kc2 if kc2 is not None else 0.0
        params_map["kc3"] = kc3 if kc3 is not None else 0.0
        params_map["axis1"] = axis1
        params_map["axis2"] = axis2
    return {
        "kind": kind,
        "enabled": bool(raw.get("enabled", True)),
        "params": params_map,
    }


def ensure_physics_stack(
    raw: object,
    *,
    material_dind: object = None,
    material_dbulk: object = None,
) -> list[dict[str, object]]:
    by_kind: dict[str, dict[str, object]] = {}
    if isinstance(raw, list):
        for entry in raw:
            normalized = normalize_interaction_entry(
                entry,
                material_dind=material_dind,
                material_dbulk=material_dbulk,
            )
            if normalized is not None:
                by_kind[str(normalized["kind"])] = normalized
    for required in ("exchange", "demag"):
        if required not in by_kind:
            by_kind[required] = {"kind": required, "enabled": True, "params": None}
    material_dind_value = _number_or_none(material_dind)
    material_dbulk_value = _number_or_none(material_dbulk)
    if material_dind_value not in (None, 0.0) and "interfacial_dmi" not in by_kind:
        by_kind["interfacial_dmi"] = normalize_interaction_entry(
            {"kind": "interfacial_dmi", "enabled": True, "params": None},
            material_dind=material_dind,
            material_dbulk=None,
        ) or {"kind": "interfacial_dmi", "enabled": True, "params": {"dind": 1e-3}}
    if material_dbulk_value not in (None, 0.0) and "bulk_dmi" not in by_kind:
        by_kind["bulk_dmi"] = normalize_interaction_entry(
            {"kind": "bulk_dmi", "enabled": True, "params": None},
            material_dind=None,
            material_dbulk=material_dbulk,
        ) or {"kind": "bulk_dmi", "enabled": True, "params": {"dbulk": 1e-3}}
    ordered: list[dict[str, object]] = []
    for kind in INTERACTION_ORDER:
        entry = by_kind.get(kind)
        if entry is not None:
            ordered.append(entry)
    return ordered


def validate_dmi_scope_exclusivity(
    objects: object,
    rotated_interfacial_dmi: object,
    *,
    materials: Mapping[str, Mapping[str, object]] | None = None,
) -> None:
    if _number_or_none(rotated_interfacial_dmi) is None:
        return
    conflicts: set[str] = set()
    if isinstance(objects, list):
        for obj in objects:
            if not isinstance(obj, Mapping):
                continue
            if str(obj.get("role") or "magnet") != "magnet":
                continue
            stack = obj.get("physics_stack")
            if materials is not None:
                material_ref = str(obj.get("material_ref") or "")
                material = materials.get(material_ref, {})
                stack = ensure_physics_stack(
                    stack,
                    material_dind=material.get("Dind"),
                    material_dbulk=material.get("Dbulk"),
                )
            elif not isinstance(stack, list):
                continue
            for entry in stack:
                if not isinstance(entry, Mapping):
                    continue
                kind = str(entry.get("kind") or "").strip()
                if (
                    kind in {"interfacial_dmi", "bulk_dmi"}
                    and entry.get("enabled", True) is not False
                ):
                    conflicts.add(kind)
    if conflicts:
        raise ValueError(
            "rotated_interfacial_dmi is study-scoped and cannot coexist with active "
            f"object-scoped {', '.join(sorted(conflicts))}"
        )


def validate_rotated_dmi_exchange_requirement(
    rotated_interfacial_dmi: object,
    exchange_enabled: object,
    *,
    pbc: object = None,
) -> None:
    """Require Exchange for nonzero rotated DMI when a magnetic axis is open.

    An explicitly fully periodic 3D problem has no open magnetic boundary, so
    the coupled natural-boundary condition does not require study Exchange.
    The planner remains responsible for validating overall PBC legality.
    """
    d = _number_or_none(rotated_interfacial_dmi)
    if d is None or d == 0.0:
        return
    disabled = exchange_enabled is False or (
        isinstance(exchange_enabled, str)
        and exchange_enabled.strip().lower() == "false"
    )
    if disabled:
        pbc_config = scene_pbc_from_ir(pbc)
        has_open_magnetic_boundary = pbc_config is None or not all(pbc_config.axes)
        if has_open_magnetic_boundary:
            raise ValueError(
                "RotatedInterfacialDmi with open magnetic boundaries requires Exchange "
                "for the coupled natural boundary condition"
            )


def validated_rotated_dmi_object_ids(
    raw_object_ids: object,
    rotated_interfacial_dmi: object,
    objects: object,
) -> list[str] | None:
    if raw_object_ids is None:
        return None
    d = _number_or_none(rotated_interfacial_dmi)
    if d is None:
        raise ValueError(
            "rotated_interfacial_dmi_object_ids requires a rotated_interfacial_dmi value"
        )
    term = RotatedInterfacialDMI(D=d, object_ids=raw_object_ids)
    magnetic_object_ids: set[str] = set()
    if isinstance(objects, Sequence) and not isinstance(objects, (str, bytes)):
        for obj in objects:
            if not isinstance(obj, Mapping):
                continue
            if str(obj.get("role") or "magnet") != "magnet":
                continue
            object_id = obj.get("object_id") or obj.get("id") or obj.get("name")
            if object_id is not None:
                magnetic_object_ids.add(str(object_id))
    unknown_object_ids = sorted(set(term.object_ids or ()) - magnetic_object_ids)
    if unknown_object_ids:
        raise ValueError(
            "rotated_interfacial_dmi references unknown magnetic object_id(s): "
            + ", ".join(unknown_object_ids)
        )
    return list(term.object_ids or ())


def validate_physics_stack_compatibility(
    objects: object,
    *,
    rotated_interfacial_dmi: object = None,
    rotated_interfacial_dmi_object_ids: object = None,
    exchange_enabled: object = True,
    pbc: object = None,
    materials: Mapping[str, Mapping[str, object]] | None = None,
) -> list[str] | None:
    """Validate rotated DMI targets, DMI scope exclusivity, and open-boundary exchange."""
    resolved_object_ids = validated_rotated_dmi_object_ids(
        rotated_interfacial_dmi_object_ids,
        rotated_interfacial_dmi,
        objects,
    )
    validate_dmi_scope_exclusivity(
        objects,
        rotated_interfacial_dmi,
        materials=materials,
    )
    validate_rotated_dmi_exchange_requirement(
        rotated_interfacial_dmi,
        exchange_enabled,
        pbc=pbc,
    )
    return resolved_object_ids


def _copy_dict_list(value: object) -> list[dict[str, object]]:
    if not isinstance(value, Sequence) or isinstance(value, (str, bytes)):
        return []
    return [copy.deepcopy(dict(item)) for item in value if isinstance(item, Mapping)]


def _extract_object_regions(
    objects: Sequence[Mapping[str, object]],
    explicit_regions: object = None,
) -> list[dict[str, object]]:
    regions: list[dict[str, object]] = []
    for obj in objects:
        owner_id = str(obj.get("id") or obj.get("object_id") or obj.get("name") or "")
        raw_regions = (
            obj.get("regions")
            if obj.get("regions") is not None
            else obj.get("object_regions")
        )
        if isinstance(raw_regions, Sequence) and not isinstance(raw_regions, (str, bytes)):
            for region in raw_regions:
                if isinstance(region, Mapping):
                    entry = copy.deepcopy(dict(region))
                    if owner_id and "owner_object_id" not in entry:
                        entry["owner_object_id"] = owner_id
                    regions.append(entry)
    for region in _copy_dict_list(explicit_regions):
        regions.append(region)
    return regions


def _extract_per_object_mesh(
    objects: Sequence[Mapping[str, object]],
) -> dict[str, dict[str, object]]:
    per_object: dict[str, dict[str, object]] = {}
    for obj in objects:
        mesh_cfg = obj.get("object_mesh")
        if not isinstance(mesh_cfg, Mapping):
            mesh_cfg = obj.get("mesh_override")
        if not isinstance(mesh_cfg, Mapping):
            mesh_cfg = obj.get("mesh")
        if not isinstance(mesh_cfg, Mapping):
            continue
        obj_id = str(obj.get("id") or obj.get("object_id") or obj.get("name") or "")
        if obj_id:
            per_object[obj_id] = copy.deepcopy(dict(mesh_cfg))
    return per_object


def _normalize_excitation_analysis_list(value: object) -> list[dict[str, object]]:
    if isinstance(value, Mapping):
        return [copy.deepcopy(dict(value))]
    return _copy_dict_list(value)


def _normalize_execution_intent(source: Mapping[str, object]) -> dict[str, object]:
    intent: dict[str, object] = {}
    for key in (
        "backend",
        "requested_backend",
        "requested_device",
        "requested_precision",
        "requested_mode",
        "interactive_session_requested",
        "wait_for_solve",
        "parallel_execution",
        "execution_profile",
        "execution_layers",
        "compute_resources",
        "requested_execution_intent",
        "execution_intent",
    ):
        if key in source and source[key] is not None:
            intent[key] = copy.deepcopy(source[key])
    if "requested_cpu_threads" in source and source["requested_cpu_threads"] is not None:
        intent["requested_cpu_threads"] = copy.deepcopy(source["requested_cpu_threads"])
    elif "cpu_threads" in source and source["cpu_threads"] is not None:
        intent["requested_cpu_threads"] = copy.deepcopy(source["cpu_threads"])
    runtime_selection = source.get("runtime_selection")
    if isinstance(runtime_selection, Mapping):
        selection_map = (
            ("backend", "requested_backend"),
            ("device", "requested_device"),
            ("precision", "requested_precision"),
            ("cpu_threads", "requested_cpu_threads"),
            ("parallel_execution", "parallel_execution"),
        )
        for src_key, dst_key in selection_map:
            if src_key in runtime_selection and runtime_selection[src_key] is not None:
                intent[dst_key] = copy.deepcopy(runtime_selection[src_key])
        if "backend" in runtime_selection and runtime_selection["backend"] is not None:
            intent["backend"] = copy.deepcopy(runtime_selection["backend"])
    if "requested_backend" not in intent and "backend" in intent:
        intent["requested_backend"] = intent["backend"]
    return intent


def authoring_doc_from_scene_document(scene: Mapping[str, object]) -> AuthoringDoc:
    """Normalize a validated ``SceneDocument`` mapping into a canonical ``AuthoringDoc``."""
    scene_map = _mapping(scene, "SceneDocument")
    raw_study = scene_map.get("study")
    study: Mapping[str, object] = raw_study if isinstance(raw_study, Mapping) else {}
    raw_scene_meta = scene_map.get("scene")
    scene_meta: Mapping[str, object] = (
        raw_scene_meta if isinstance(raw_scene_meta, Mapping) else {}
    )

    objects = _copy_dict_list(scene_map.get("objects"))

    materials: dict[str, dict[str, object]] = {}
    material_props_by_id: dict[str, Mapping[str, object]] = {}
    raw_materials = scene_map.get("materials")
    if isinstance(raw_materials, Mapping):
        for mat_id, entry in raw_materials.items():
            if isinstance(entry, Mapping):
                mat_copy = copy.deepcopy(dict(entry))
                materials[str(mat_id)] = mat_copy
                props = mat_copy.get("properties")
                material_props_by_id[str(mat_id)] = (
                    props if isinstance(props, Mapping) else mat_copy
                )
    elif isinstance(raw_materials, Sequence) and not isinstance(raw_materials, (str, bytes)):
        for entry in raw_materials:
            if not isinstance(entry, Mapping):
                continue
            mat_id = str(entry.get("id") or f"mat:{entry.get('name') or ''}")
            mat_copy = copy.deepcopy(dict(entry))
            materials[mat_id] = mat_copy
            props = mat_copy.get("properties")
            material_props_by_id[mat_id] = (
                props if isinstance(props, Mapping) else mat_copy
            )

    rotated_dmi = study.get("rotated_interfacial_dmi")
    rotated_dmi_ids = validate_physics_stack_compatibility(
        objects,
        rotated_interfacial_dmi=rotated_dmi,
        rotated_interfacial_dmi_object_ids=study.get("rotated_interfacial_dmi_object_ids"),
        exchange_enabled=study.get("exchange_enabled", True),
        pbc=study.get("pbc"),
        materials=material_props_by_id,
    )

    raw_field_drives = scene_map.get("field_drives")
    if isinstance(raw_field_drives, Mapping):
        field_drives_list = _copy_dict_list(raw_field_drives.get("drives"))
        mask_drives_list = _copy_dict_list(raw_field_drives.get("mask_drives"))
    else:
        field_drives_list = _copy_dict_list(raw_field_drives)
        mask_drives_list = _copy_dict_list(scene_map.get("mask_field_drives"))

    raw_current_modules = scene_map.get("current_modules")
    nested_excitation_analysis: object = None
    if isinstance(raw_current_modules, Mapping):
        raw_current_module_items = raw_current_modules.get("modules")
        nested_excitation_analysis = raw_current_modules.get("excitation_analysis")
    else:
        raw_current_module_items = raw_current_modules
    current_modules: list[dict[str, object]] = []
    current_transports = _copy_dict_list(scene_map.get("current_transports"))
    for entry in _copy_dict_list(raw_current_module_items):
        if entry.get("kind") == "current_transport":
            current_transports.append(entry)
        else:
            current_modules.append(entry)

    oersted_fields = _copy_dict_list(
        scene_map.get("oersted_fields")
        if scene_map.get("oersted_fields") is not None
        else scene_map.get("oersted_terms")
    )

    pbc_ir = scene_pbc_to_ir(study.get("pbc")) if "pbc" in study else None
    name = str(scene_meta.get("name") or study.get("name") or "study")

    # SceneDocument stores shared size settings separately from the source.
    # AuthoringDoc uses shared_domain_mesh for the typed source alone.
    shared = study.get("shared_domain_mesh")
    source = study.get("shared_domain_mesh_source")
    if isinstance(shared, Mapping) and "kind" in shared:
        # Older drafts may already carry the source under the AuthoringDoc key.
        if source is not None and source != shared:
            raise ValueError("conflicting shared domain mesh sources")
        source, shared = shared, None
    defaults = study.get("mesh_defaults")
    settings = shared or defaults
    global_mesh = copy.deepcopy(dict(settings)) if isinstance(settings, Mapping) else {}
    if not global_mesh.get("periodic_pair_ids") and isinstance(defaults, Mapping) and defaults.get("periodic_pair_ids"):
        global_mesh["periodic_pair_ids"] = copy.deepcopy(defaults["periodic_pair_ids"])
    mesh: dict[str, object] = {
        "global_mesh": global_mesh,
        "per_object": _extract_per_object_mesh(objects),
    }
    if source is not None:
        mesh["shared_domain_mesh"] = copy.deepcopy(source)
    if scene_map.get("universe") is not None:
        mesh["universe"] = copy.deepcopy(scene_map["universe"])
    if study.get("automatic_mesh") is not None:
        mesh["automatic"] = copy.deepcopy(study["automatic_mesh"])
    for key in (
        "universe_mesh",
        "fem_domain_mesh",
        "mesh_interfaces",
        "fdm",
    ):
        if key in study and study[key] is not None:
            mesh[key] = copy.deepcopy(study[key])

    runtime: dict[str, object] = {
        "pbc": pbc_ir,
        "exchange_enabled": study.get("exchange_enabled", True),
        "demag_enabled": study.get("demag_enabled", True),
        "demag_realization": copy.deepcopy(study.get("demag_realization")),
        "external_field": copy.deepcopy(study.get("external_field")),
        "thermal_noise": copy.deepcopy(study.get("thermal_noise")),
        "rotated_interfacial_dmi": copy.deepcopy(rotated_dmi),
        "rotated_interfacial_dmi_object_ids": copy.deepcopy(rotated_dmi_ids),
        "fem_demag_solver_policy": copy.deepcopy(study.get("fem_demag_solver_policy")),
        "fem_bb_preconditioner": copy.deepcopy(study.get("fem_bb_preconditioner")),
        "fem_magnetization_order": study.get("fem_magnetization_order"),
        "fem_p2_formulation": study.get("fem_p2_formulation"),
        "fem_geometry_order": study.get("fem_geometry_order"),
        "fem_demag_accuracy_contract": copy.deepcopy(
            study.get("fem_demag_accuracy_contract")
        ),
    }

    solver = (
        copy.deepcopy(dict(study["solver"]))
        if isinstance(study.get("solver"), Mapping)
        else {}
    )
    raw_monitors = scene_map.get("monitors")
    planar_monitors = (
        _copy_dict_list(raw_monitors.get("planar"))
        if isinstance(raw_monitors, Mapping)
        else _copy_dict_list(raw_monitors)
    )
    outputs: dict[str, object] = {
        "table_autosave": copy.deepcopy(study.get("table_autosave")),
        "output_storage": copy.deepcopy(study.get("output_storage")),
        "monitors": planar_monitors,
        "texture_monitors": (
            _copy_dict_list(raw_monitors.get("textures"))
            if isinstance(raw_monitors, Mapping) else []
        ),
        "selections": _copy_dict_list(scene_map.get("selections")),
        "magnetization_constraints": _copy_dict_list(
            scene_map.get("magnetization_constraints")
        ),
        "initial_state": copy.deepcopy(study.get("initial_state")),
    }
    if isinstance(scene_map.get("outputs"), Mapping):
        outputs["save_outputs"] = copy.deepcopy(dict(scene_map["outputs"]))

    metadata: dict[str, object] = {}
    if study.get("study_pipeline") is not None:
        metadata["study_pipeline"] = copy.deepcopy(study["study_pipeline"])
    if study.get("visualization_hint") is not None:
        metadata["visualization_hint"] = copy.deepcopy(study["visualization_hint"])
    for key in ("version", "revision", "magnetization_assets", "editor", "analysis"):
        if key in scene_map and scene_map[key] is not None:
            metadata[key] = copy.deepcopy(scene_map[key])

    return AuthoringDoc(
        name=name,
        surface="study",
        source_kind="scene_document",
        objects=objects,
        materials=materials,
        regions=_extract_object_regions(objects, scene_map.get("regions")),
        couplings=_copy_dict_list(scene_map.get("couplings")),
        antennas={
            "port_modes": _copy_dict_list(scene_map.get("antenna_port_modes")),
            "field_solve_stages": _copy_dict_list(
                scene_map.get("antenna_field_solve_stages")
            ),
            "target_projections": _copy_dict_list(
                scene_map.get("antenna_target_projections")
            ),
            "solved_drives": _copy_dict_list(scene_map.get("solved_antenna_drives")),
            "spectrum_requests": _copy_dict_list(
                scene_map.get("antenna_spectrum_requests")
            ),
            "field_drives": field_drives_list,
            "mask_field_drives": mask_drives_list,
            "excitation_analysis": _normalize_excitation_analysis_list(
                nested_excitation_analysis
                if nested_excitation_analysis is not None
                else scene_map.get("excitation_analysis")
            ),
        },
        transports={
            "current_modules": current_modules,
            "current_transports": current_transports,
            "spin_transports": _copy_dict_list(scene_map.get("spin_transports")),
            "spin_torques": _copy_dict_list(scene_map.get("spin_torques")),
            "oersted_fields": oersted_fields,
        },
        mechanics={
            "elasticity_modules": _copy_dict_list(scene_map.get("elasticity_modules")),
            "magnetoelastic_modules": _copy_dict_list(
                scene_map.get("magnetoelastic_modules")
            ),
            "acoustic_drives": _copy_dict_list(scene_map.get("acoustic_drives")),
            "mechanical_bcs": _copy_dict_list(scene_map.get("mechanical_bcs")),
            "mechanical_interfaces": _copy_dict_list(
                scene_map.get("mechanical_interfaces")
            ),
            "mechanical_loads": _copy_dict_list(scene_map.get("mechanical_loads")),
            "piezoelectric_modules": _copy_dict_list(
                scene_map.get("piezoelectric_modules")
            ),
            "electric_bcs": _copy_dict_list(scene_map.get("electric_bcs")),
        },
        mtj={
            "tunnel_barriers": _copy_dict_list(scene_map.get("tunnel_barriers")),
            "exchange_bias_interfaces": _copy_dict_list(
                scene_map.get("exchange_bias_interfaces")
            ),
            "interfacial_anisotropies": _copy_dict_list(
                scene_map.get("interfacial_anisotropies")
            ),
            "external_circuits": _copy_dict_list(scene_map.get("external_circuits")),
        },
        mesh=mesh,
        stages=_copy_dict_list(study.get("stages")),
        execution_intent=_normalize_execution_intent(study),
        runtime=runtime,
        solver=solver,
        outputs=outputs,
        metadata=metadata,
    )


def authoring_doc_from_builder_draft(
    draft: Mapping[str, object],
    *,
    overrides: Mapping[str, object] | None = None,
    surface: str = "study",
    source_kind: str = "loaded_problem",
) -> AuthoringDoc:
    """Normalize a builder draft (with optional overrides) into a canonical ``AuthoringDoc``."""
    merged: dict[str, object] = copy.deepcopy(dict(_mapping(draft, "builder_draft")))
    override_map: Mapping[str, object] = (
        _mapping(overrides, "overrides") if overrides is not None else {}
    )
    for key, value in override_map.items():
        if key == "solver" and isinstance(value, Mapping) and isinstance(merged.get("solver"), Mapping):
            merged["solver"] = {**dict(merged["solver"]), **copy.deepcopy(dict(value))}  # type: ignore[arg-type]
        elif key == "mesh" and isinstance(value, Mapping) and isinstance(merged.get("mesh"), Mapping):
            merged["mesh"] = {**dict(merged["mesh"]), **copy.deepcopy(dict(value))}  # type: ignore[arg-type]
        else:
            merged[key] = copy.deepcopy(value)

    objects = _copy_dict_list(merged.get("geometries"))
    materials: dict[str, dict[str, object]] = {}
    raw_assets = merged.get("material_assets")
    if isinstance(raw_assets, Mapping):
        raw_catalog = raw_assets.get("materials")
        if isinstance(raw_catalog, Mapping):
            for mat_id, entry in raw_catalog.items():
                if isinstance(entry, Mapping):
                    materials[str(mat_id)] = copy.deepcopy(dict(entry))
        elif isinstance(raw_catalog, Sequence) and not isinstance(raw_catalog, (str, bytes)):
            for entry in raw_catalog:
                if isinstance(entry, Mapping):
                    mat_id = str(entry.get("id") or f"mat:{entry.get('name') or ''}")
                    materials[mat_id] = copy.deepcopy(dict(entry))
    for obj in objects:
        mat_props = obj.get("material")
        if not isinstance(mat_props, Mapping):
            continue
        mat_name = str(obj.get("material_name") or obj.get("name") or obj.get("id") or "material")
        mat_id = str(obj.get("material_ref") or f"mat:{mat_name}")
        if mat_id not in materials:
            materials[mat_id] = {
                "id": mat_id,
                "name": mat_name,
                "properties": copy.deepcopy(dict(mat_props)),
            }

    current_modules: list[dict[str, object]] = []
    current_transports = _copy_dict_list(merged.get("current_transports"))
    for entry in _copy_dict_list(merged.get("current_modules")):
        if entry.get("kind") == "current_transport":
            current_transports.append(entry)
        else:
            current_modules.append(entry)

    oersted_fields = _copy_dict_list(
        merged.get("oersted_fields")
        if merged.get("oersted_fields") is not None
        else merged.get("oersted_terms")
    )

    pbc_ir = scene_pbc_to_ir(merged.get("pbc")) if "pbc" in merged else None

    mesh: dict[str, object] = {
        "global_mesh": copy.deepcopy(dict(merged["mesh"]))
        if isinstance(merged.get("mesh"), Mapping)
        else {},
        "per_object": _extract_per_object_mesh(objects),
    }
    if merged.get("universe") is not None:
        mesh["universe"] = copy.deepcopy(merged["universe"])
    if merged.get("shared_domain_mesh_source") is not None:
        mesh["shared_domain_mesh"] = copy.deepcopy(merged["shared_domain_mesh_source"])
    if merged.get("automatic_mesh") is not None:
        mesh["automatic"] = copy.deepcopy(merged["automatic_mesh"])
    for key in ("fem_domain_mesh", "domain_frame", "fdm", "mesh_interfaces", "universe_mesh"):
        if key in merged and merged[key] is not None:
            mesh[key] = copy.deepcopy(merged[key])

    runtime: dict[str, object] = {
        "pbc": pbc_ir,
        "exchange_enabled": merged.get("exchange_enabled", True),
        "demag_enabled": merged.get("demag_enabled", True),
        "demag_realization": copy.deepcopy(merged.get("demag_realization")),
        "external_field": copy.deepcopy(merged.get("external_field")),
        "thermal_noise": copy.deepcopy(merged.get("thermal_noise")),
        "rotated_interfacial_dmi": copy.deepcopy(merged.get("rotated_interfacial_dmi")),
        "rotated_interfacial_dmi_object_ids": copy.deepcopy(
            merged.get("rotated_interfacial_dmi_object_ids")
        ),
        "fem_demag_solver_policy": copy.deepcopy(merged.get("fem_demag_solver_policy")),
        "fem_bb_preconditioner": copy.deepcopy(merged.get("fem_bb_preconditioner")),
        "fem_magnetization_order": merged.get("fem_magnetization_order"),
        "fem_p2_formulation": merged.get("fem_p2_formulation"),
        "fem_geometry_order": merged.get("fem_geometry_order"),
        "fem_demag_accuracy_contract": copy.deepcopy(
            merged.get("fem_demag_accuracy_contract")
        ),
    }

    solver = (
        copy.deepcopy(dict(merged["solver"]))
        if isinstance(merged.get("solver"), Mapping)
        else {}
    )
    raw_draft_monitors = (
        merged.get("planar_monitors")
        if merged.get("planar_monitors") is not None
        else merged.get("monitors")
    )
    draft_monitors = (
        _copy_dict_list(raw_draft_monitors.get("planar"))
        if isinstance(raw_draft_monitors, Mapping)
        else _copy_dict_list(raw_draft_monitors)
    )
    outputs: dict[str, object] = {
        "table_autosave": copy.deepcopy(merged.get("table_autosave")),
        "output_storage": copy.deepcopy(merged.get("output_storage")),
        "monitors": draft_monitors,
        "texture_monitors": _copy_dict_list(merged.get("texture_monitors")),
        "selections": _copy_dict_list(merged.get("selections")),
        "magnetization_constraints": _copy_dict_list(
            merged.get("magnetization_constraints")
        ),
        "initial_state": copy.deepcopy(merged.get("initial_state")),
    }

    metadata: dict[str, object] = {}
    for key in (
        "revision",
        "study_pipeline",
        "material_assets",
        "visualization_hint",
        "hidden_scene_object_ids",
        "scene_object_notes",
    ):
        if key in merged and merged[key] is not None:
            metadata[key] = copy.deepcopy(merged[key])

    return AuthoringDoc(
        name=str(merged.get("study_name") or "study"),
        surface=surface,
        source_kind=source_kind,
        objects=objects,
        materials=materials,
        regions=_extract_object_regions(objects, merged.get("regions")),
        couplings=_copy_dict_list(merged.get("couplings")),
        antennas={
            "port_modes": _copy_dict_list(merged.get("antenna_port_modes")),
            "field_solve_stages": _copy_dict_list(
                merged.get("antenna_field_solve_stages")
            ),
            "target_projections": _copy_dict_list(
                merged.get("antenna_target_projections")
            ),
            "solved_drives": _copy_dict_list(merged.get("solved_antenna_drives")),
            "spectrum_requests": _copy_dict_list(
                merged.get("antenna_spectrum_requests")
            ),
            "field_drives": _copy_dict_list(merged.get("field_drives")),
            "mask_field_drives": _copy_dict_list(merged.get("mask_field_drives")),
            "excitation_analysis": _normalize_excitation_analysis_list(
                merged.get("excitation_analysis")
            ),
        },
        transports={
            "current_modules": current_modules,
            "current_transports": current_transports,
            "spin_transports": _copy_dict_list(merged.get("spin_transports")),
            "spin_torques": _copy_dict_list(merged.get("spin_torques")),
            "oersted_fields": oersted_fields,
        },
        mechanics={
            "elasticity_modules": _copy_dict_list(merged.get("elasticity_modules")),
            "magnetoelastic_modules": _copy_dict_list(
                merged.get("magnetoelastic_modules")
            ),
            "acoustic_drives": _copy_dict_list(merged.get("acoustic_drives")),
            "mechanical_bcs": _copy_dict_list(merged.get("mechanical_bcs")),
            "mechanical_interfaces": _copy_dict_list(
                merged.get("mechanical_interfaces")
            ),
            "mechanical_loads": _copy_dict_list(merged.get("mechanical_loads")),
            "piezoelectric_modules": _copy_dict_list(
                merged.get("piezoelectric_modules")
            ),
            "electric_bcs": _copy_dict_list(merged.get("electric_bcs")),
        },
        mtj={
            "tunnel_barriers": _copy_dict_list(merged.get("tunnel_barriers")),
            "exchange_bias_interfaces": _copy_dict_list(
                merged.get("exchange_bias_interfaces")
            ),
            "interfacial_anisotropies": _copy_dict_list(
                merged.get("interfacial_anisotropies")
            ),
            "external_circuits": _copy_dict_list(merged.get("external_circuits")),
        },
        mesh=mesh,
        stages=_copy_dict_list(merged.get("stages")),
        execution_intent=_normalize_execution_intent(merged),
        runtime=runtime,
        solver=solver,
        outputs=outputs,
        metadata=metadata,
    )


def authoring_doc_from_loaded_problem(
    loaded: Any,
    *,
    overrides: Mapping[str, object] | None = None,
    replay_initial_magnetization: bool = True,
) -> AuthoringDoc:
    """Extract a ``LoadedProblem`` (plus optional overrides) into a canonical ``AuthoringDoc``."""
    from fullmag.runtime.script_builder.extractors.extract_problem import (
        authoring_doc_from_loaded_problem as _extract_authoring_doc_from_loaded_problem,
    )

    return _extract_authoring_doc_from_loaded_problem(
        loaded,
        overrides=overrides,
        replay_initial_magnetization=replay_initial_magnetization,
    )


def build_shape_from_scene_object(
    raw_object: Mapping[str, object],
    *,
    source_root: Any,
) -> object:
    """Build an in-memory geometry shape from a normalized ``SceneDocument`` object entry."""
    from pathlib import Path
    from fullmag.runtime.script_builder.direct_problem import _build_shape

    return _build_shape(raw_object, source_root=Path(source_root))


__all__ = [
    "AuthoringDoc",
    "INTERACTION_ORDER",
    "PinnedFemMeshSourceOutsideRoot",
    "authoring_doc_from_builder_draft",
    "authoring_doc_from_loaded_problem",
    "authoring_doc_from_scene_document",
    "build_shape_from_scene_object",
    "canonical_material_constitutive_hint",
    "decode_conservative_current_source",
    "decode_external_lead_preparation",
    "default_interaction_params",
    "ensure_physics_stack",
    "normalize_adaptive_timestep_fields",
    "normalize_axis3",
    "normalize_interaction_entry",
    "normalize_region_vars_mapping",
    "normalize_unit_axis3",
    "scene_pbc_from_ir",
    "scene_pbc_to_ir",
    "validate_dmi_scope_exclusivity",
    "validate_fem_domain_mesh_reference",
    "validate_physics_stack_compatibility",
    "validate_rotated_dmi_exchange_requirement",
    "validated_rotated_dmi_object_ids",
]
