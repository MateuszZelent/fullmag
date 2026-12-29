"""In-memory SceneDocument / AuthoringDoc -> LoadedProblem materializer (Plan B Task 6).

Replaces both legacy temp-file ``exec()`` hops by executing the public
``StudyBuilder`` / ``fullmag.model.*`` / ``world._build_problem`` pipeline
directly inside ``world.scoped_world_state(...)``.
"""

from __future__ import annotations

import copy
from dataclasses import replace as _dataclass_replace
import math
from collections.abc import Mapping, Sequence
from pathlib import Path
from typing import TYPE_CHECKING, Any, cast

from fullmag.runtime.static_field_probe import stage_probe_quantity
from fullmag.runtime.script_builder.bloch_basis import bloch_basis_from_stage

from .authoring_doc import (
    AuthoringDoc,
    PinnedFemMeshSourceOutsideRoot,
    canonical_material_constitutive_hint,
    frequency_workspace_bytes,
    normalize_adaptive_timestep_fields,
    normalize_stage_mechanics_fields,
    scene_pbc_from_ir,
    validate_fem_domain_mesh_reference,
)

if TYPE_CHECKING:
    from fullmag.runtime.loader import LoadedProblem


# ---------------------------------------------------------------------------
# Path containment & SceneDocument pipeline guards (stdlib-safe)
# ---------------------------------------------------------------------------


def resolve_pinned_fem_mesh_source(
    fem_domain_mesh: Mapping[str, object],
    *,
    source_root: str | Path,
) -> Path:
    """Resolve ``fem_domain_mesh['source']`` and enforce containment under ``source_root``."""
    raw_source = fem_domain_mesh.get("source")
    if not isinstance(raw_source, str) or not raw_source.strip():
        raise PinnedFemMeshSourceOutsideRoot(
            "SceneDocument.study.fem_domain_mesh.source must be a non-empty path"
        )
    stable_root = Path(source_root).resolve()
    raw_path = Path(raw_source).expanduser()
    resolved_mesh = (
        raw_path.resolve() if raw_path.is_absolute() else (stable_root / raw_path).resolve()
    )
    try:
        resolved_mesh.relative_to(stable_root)
    except ValueError as exc:
        raise PinnedFemMeshSourceOutsideRoot(
            "SceneDocument.study.fem_domain_mesh.source must resolve beneath source_root"
        ) from exc
    return resolved_mesh


def _flat_pipeline_for_stage_magnetization(
    study: Mapping[str, object],
) -> dict[str, object] | None:
    stages = study.get("stages")
    if not isinstance(stages, list) or not any(
        isinstance(stage, Mapping)
        and any(
            key in stage
            for key in ("magnetization_assignments", "stage_magnetization_assignments")
        )
        for stage in stages
    ):
        return None
    nodes = []
    for index, stage in enumerate(stages):
        if not isinstance(stage, Mapping) or stage.get("kind") not in {"run", "relax"}:
            raise ValueError(
                "stage magnetization assignments require an ordered physical Study"
            )
        payload = dict(stage)
        identifier = payload.get("stage_id")
        if not isinstance(identifier, str) or not identifier.strip():
            identifier = f"scene-stage-{index}"
        payload["stage_id"] = identifier
        nodes.append(
            {
                "id": identifier,
                "label": payload.pop("label", None) or stage["kind"],
                "source": payload.pop("source", None) or "script_imported",
                "notes": payload.pop("notes", None),
                "enabled": payload.pop("enabled", True),
                "node_kind": "primitive",
                "stage_kind": stage["kind"],
                "payload": payload,
            }
        )
    return {"version": "study_pipeline.v2", "nodes": nodes}


def _scene_pipeline_contains_macro(pipeline: object) -> bool:
    if not isinstance(pipeline, Mapping):
        return False
    nodes = pipeline.get("nodes")
    if not isinstance(nodes, list):
        return False
    for node in nodes:
        if not isinstance(node, Mapping):
            continue
        if node.get("enabled", True) is False:
            continue
        if node.get("node_kind") == "macro":
            return True
        if node.get("node_kind") in {"group", "sweep"} and _scene_pipeline_contains_macro(
            {"nodes": node.get("children")}
        ):
            return True
    return False


def _scene_pipeline_contains_sweep(pipeline: object) -> bool:
    if not isinstance(pipeline, Mapping):
        return False
    nodes = pipeline.get("nodes")
    if not isinstance(nodes, list):
        return False
    for node in nodes:
        if not isinstance(node, Mapping):
            continue
        if node.get("node_kind") == "sweep":
            return True
        if node.get("node_kind") == "group" and _scene_pipeline_contains_sweep(
            {"nodes": node.get("children")}
        ):
            return True
    return False


def _finite_number(value: object) -> float | None:
    if value is None or isinstance(value, bool):
        return None
    if isinstance(value, (int, float)):
        number = float(value)
        return number if math.isfinite(number) else None
    if isinstance(value, str) and value.strip():
        try:
            number = float(value.strip())
        except ValueError:
            return None
        return number if math.isfinite(number) else None
    return None


def _positive_int(value: object) -> int | None:
    if isinstance(value, bool):
        return None
    if isinstance(value, int):
        return value if value > 0 else None
    if isinstance(value, float) and value.is_integer() and value > 0:
        return int(value)
    if isinstance(value, str) and value.strip():
        try:
            parsed = int(value.strip())
        except ValueError:
            return None
        return parsed if parsed > 0 else None
    return None


def _non_negative_int(value: object) -> int | None:
    if isinstance(value, bool):
        return None
    if isinstance(value, int):
        return value if value >= 0 else None
    if isinstance(value, float) and value.is_integer() and value >= 0:
        return int(value)
    if isinstance(value, str) and value.strip():
        try:
            parsed = int(value.strip())
        except ValueError:
            return None
        return parsed if parsed >= 0 else None
    return None


def _text(value: object) -> str:
    return value.strip() if isinstance(value, str) else ""


def _normalize_mapping(value: object) -> dict[str, Any]:
    return dict(value) if isinstance(value, Mapping) else {}


def _vec3(value: object) -> tuple[float, float, float] | None:
    if not isinstance(value, (list, tuple)) or len(value) != 3:
        return None
    nums = [_finite_number(item) for item in value]
    if any(item is None for item in nums):
        return None
    return (float(nums[0]), float(nums[1]), float(nums[2]))  # type: ignore[arg-type]


def _axis_vec3(value: object) -> tuple[float, float, float]:
    vec = _vec3(value)
    if vec is not None:
        return vec
    if isinstance(value, str):
        key = value.strip().lower()
        axis_map = {
            "x": (1.0, 0.0, 0.0),
            "+x": (1.0, 0.0, 0.0),
            "-x": (-1.0, 0.0, 0.0),
            "y": (0.0, 1.0, 0.0),
            "+y": (0.0, 1.0, 0.0),
            "-y": (0.0, -1.0, 0.0),
            "z": (0.0, 0.0, 1.0),
            "+z": (0.0, 0.0, 1.0),
            "-z": (0.0, 0.0, -1.0),
        }
        if key in axis_map:
            return axis_map[key]
        raise ValueError(f"Unsupported geometry axis specifier {value!r}")
    return (0.0, 0.0, 1.0)


def _float_sequence(value: object, *, count: int | None = None) -> tuple[float, ...] | None:
    if isinstance(value, str):
        parts = [part.strip() for part in value.split(",")] if value.strip() else []
        raw_items: object = parts
    else:
        raw_items = value
    if not isinstance(raw_items, (list, tuple)):
        return None
    if count is not None and len(raw_items) != count:
        return None
    nums: list[float] = []
    for item in raw_items:
        num = _finite_number(item)
        if num is None:
            return None
        nums.append(num)
    return tuple(nums)


def _scene_relax_uses_llg(stage: Mapping[str, object]) -> bool:
    return (
        stage.get("algorithm") or stage.get("relax_algorithm") or "llg_overdamped"
    ) == "llg_overdamped"


def _inherit_scene_stage_timestep(
    scene: dict[str, object], builder: Mapping[str, object]
) -> None:
    solver = builder.get("solver")
    if not isinstance(solver, Mapping):
        return
    fixed_timestep = solver.get("fixed_timestep")
    if _finite_number(fixed_timestep) is None:
        return
    study = scene.get("study")
    if not isinstance(study, dict) or not isinstance(study.get("stages"), list):
        return
    for stage in study["stages"]:
        if (
            isinstance(stage, dict)
            and str(stage.get("kind") or "relax") == "relax"
            and _scene_relax_uses_llg(stage)
        ):
            stage.setdefault("fixed_timestep", fixed_timestep)


# ---------------------------------------------------------------------------
# AuthoringDoc -> normalized builder dict adapter
# ---------------------------------------------------------------------------


def _builder_from_authoring_doc(doc: AuthoringDoc) -> dict[str, object]:
    """Convert an ``AuthoringDoc`` into the flat builder dictionary consumed by materialization."""
    materials_by_id: dict[str, dict[str, object]] = {}
    for mat_id, entry in (doc.materials or {}).items():
        if isinstance(entry, Mapping):
            props = entry.get("properties")
            materials_by_id[str(mat_id)] = (
                dict(props) if isinstance(props, Mapping) else dict(entry)
            )
    mag_assets_by_id: dict[str, dict[str, object]] = {}
    raw_mag_assets = (doc.metadata or {}).get("magnetization_assets")
    if isinstance(raw_mag_assets, list):
        for asset in raw_mag_assets:
            if isinstance(asset, Mapping) and asset.get("id") is not None:
                mag_assets_by_id[str(asset["id"])] = dict(asset)

    geometries: list[dict[str, object]] = []
    for obj in doc.objects or []:
        if not isinstance(obj, Mapping):
            continue
        entry = copy.deepcopy(dict(obj))
        oid = str(entry.get("object_id") or entry.get("id") or entry.get("name") or "")
        entry.setdefault("object_id", oid)
        entry.setdefault("name", str(entry.get("name") or oid))
        entry.setdefault("role", "magnet")
        # Flatten SceneDocument nested geometry + transform if present
        raw_geom = entry.get("geometry")
        if isinstance(raw_geom, Mapping) and not entry.get("geometry_kind"):
            entry["geometry_kind"] = str(raw_geom.get("geometry_kind") or "")
            g_params = copy.deepcopy(dict(raw_geom.get("geometry_params") or {}))
            if "geometry_name" in raw_geom and "geometry_name" not in entry:
                entry["geometry_name"] = raw_geom["geometry_name"]
            transform = entry.get("transform")
            if isinstance(transform, Mapping):
                trans = transform.get("translation")
                rot = transform.get("rotation_quat")
                scale_tf = transform.get("scale")
                pivot_tf = transform.get("pivot")
                has_trans = isinstance(trans, (list, tuple)) and len(trans) == 3 and any(
                    abs(float(v)) > 0.0 for v in trans
                )
                has_rot = isinstance(rot, (list, tuple)) and len(rot) == 4 and any(
                    abs(float(a) - b) > 1e-12 for a, b in zip(rot, (0.0, 0.0, 0.0, 1.0))
                )
                has_scale = isinstance(scale_tf, (list, tuple)) and len(scale_tf) == 3 and any(
                    abs(float(v) - 1.0) > 1e-12 for v in scale_tf
                )
                has_pivot = isinstance(pivot_tf, (list, tuple)) and len(pivot_tf) == 3 and any(
                    abs(float(v)) > 0.0 for v in pivot_tf
                )
                if has_rot or has_scale or has_pivot:
                    owner_tf = (
                        dict(g_params["transform"])
                        if isinstance(g_params.get("transform"), Mapping)
                        else {}
                    )
                    if has_trans:
                        owner_tf.setdefault("translation", [float(v) for v in trans])
                    if has_rot:
                        owner_tf.setdefault("rotation_quat", [float(v) for v in rot])
                    if has_scale:
                        owner_tf.setdefault("scale", [float(v) for v in scale_tf])
                    if has_pivot:
                        owner_tf.setdefault("pivot", [float(v) for v in pivot_tf])
                    g_params["transform"] = owner_tf
                elif has_trans:
                    g_params.setdefault("translation", [float(v) for v in trans])
            entry["geometry_params"] = g_params
        # Resolve material_ref when material is not inline
        if entry.get("role") == "magnet" and not isinstance(entry.get("material"), Mapping):
            mat_ref = str(entry.get("material_ref") or "")
            if mat_ref in materials_by_id:
                entry["material"] = copy.deepcopy(materials_by_id[mat_ref])
        # Resolve magnetization_ref when magnetization is not inline
        if entry.get("role") == "magnet" and not isinstance(entry.get("magnetization"), Mapping):
            mag_ref = str(entry.get("magnetization_ref") or "")
            if mag_ref in mag_assets_by_id:
                entry["magnetization"] = copy.deepcopy(mag_assets_by_id[mag_ref])
            elif isinstance(entry.get("initial_state"), Mapping):
                entry["magnetization"] = copy.deepcopy(dict(entry["initial_state"]))
        # Normalize mesh key
        if entry.get("mesh") is None:
            for alt in ("object_mesh", "mesh_override"):
                if isinstance(entry.get(alt), Mapping):
                    entry["mesh"] = copy.deepcopy(dict(entry[alt]))
                    break
        # Normalize object_regions key
        if "object_regions" not in entry and isinstance(entry.get("regions"), list):
            entry["object_regions"] = copy.deepcopy(entry["regions"])
        geometries.append(entry)

    intent = dict(doc.execution_intent or {})
    runtime = dict(doc.runtime or {})
    mesh = dict(doc.mesh or {})
    outputs = dict(doc.outputs or {})
    antennas = dict(doc.antennas or {})
    transports = dict(doc.transports or {})
    mechanics = dict(doc.mechanics or {})
    mtj = dict(doc.mtj or {})
    metadata = dict(doc.metadata or {})

    current_modules = [
        *copy.deepcopy(list(transports.get("current_modules") or [])),
        *copy.deepcopy(list(transports.get("current_transports") or [])),
    ]
    excitation_list = antennas.get("excitation_analysis")
    excitation = (
        copy.deepcopy(excitation_list[0])
        if isinstance(excitation_list, list) and excitation_list
        else (copy.deepcopy(excitation_list) if isinstance(excitation_list, Mapping) else None)
    )

    raw_universe = mesh.get("universe")
    raw_universe_mesh = mesh.get("universe_mesh")
    if isinstance(raw_universe, Mapping) and isinstance(raw_universe_mesh, Mapping):
        merged_universe: object = {
            **copy.deepcopy(dict(raw_universe)),
            **copy.deepcopy(dict(raw_universe_mesh)),
        }
    else:
        merged_universe = copy.deepcopy(raw_universe_mesh or raw_universe)

    builder: dict[str, object] = {
        "study_name": doc.name or "scene_document",
        "backend": intent.get("backend") or intent.get("requested_backend") or "auto",
        "requested_backend": intent.get("requested_backend") or intent.get("backend") or "auto",
        "requested_device": intent.get("requested_device") or "auto",
        "requested_precision": intent.get("requested_precision") or "double",
        "requested_mode": intent.get("requested_mode") or "strict",
        "cpu_threads": intent.get("requested_cpu_threads", intent.get("cpu_threads")),
        "parallel_execution": copy.deepcopy(intent.get("parallel_execution")),
        "fem_demag_solver_policy": copy.deepcopy(runtime.get("fem_demag_solver_policy")),
        "fem_bb_preconditioner": copy.deepcopy(runtime.get("fem_bb_preconditioner")),
        "fem_magnetization_order": runtime.get("fem_magnetization_order"),
        "fem_p2_formulation": runtime.get("fem_p2_formulation"),
        "fem_geometry_order": runtime.get("fem_geometry_order"),
        "fem_demag_accuracy_contract": copy.deepcopy(runtime.get("fem_demag_accuracy_contract")),
        "exchange_enabled": runtime.get("exchange_enabled", True),
        "demag_enabled": runtime.get("demag_enabled", True),
        "demag_realization": copy.deepcopy(runtime.get("demag_realization")),
        "external_field": copy.deepcopy(runtime.get("external_field")),
        "rotated_interfacial_dmi": copy.deepcopy(runtime.get("rotated_interfacial_dmi")),
        "rotated_interfacial_dmi_object_ids": copy.deepcopy(
            runtime.get("rotated_interfacial_dmi_object_ids")
        ),
        "solver": copy.deepcopy(dict(doc.solver or {})),
        "mesh": copy.deepcopy(dict(mesh.get("global_mesh") or {}))
        if isinstance(mesh.get("global_mesh"), Mapping)
        else {},
        "universe": merged_universe,
        **({"automatic_mesh": copy.deepcopy(mesh["automatic"])} if mesh.get("automatic") else {}),
        "stages": copy.deepcopy(list(doc.stages or [])),
        "study_pipeline": copy.deepcopy(metadata.get("study_pipeline")),
        "table_autosave": copy.deepcopy(outputs.get("table_autosave")),
        "output_storage": copy.deepcopy(outputs.get("output_storage")),
        "initial_state": copy.deepcopy(outputs.get("initial_state")),
        "geometries": geometries,
        "hidden_scene_object_ids": copy.deepcopy(metadata.get("hidden_scene_object_ids") or []),
        "scene_object_notes": copy.deepcopy(metadata.get("scene_object_notes") or {}),
        "material_assets": copy.deepcopy(metadata.get("material_assets")),
        "couplings": copy.deepcopy(list(doc.couplings or [])),
        "current_modules": current_modules,
        "excitation_analysis": excitation,
        "field_drives": copy.deepcopy(list(antennas.get("field_drives") or [])),
        "mask_field_drives": copy.deepcopy(list(antennas.get("mask_field_drives") or [])),
        "planar_monitors": copy.deepcopy(list(outputs.get("monitors") or [])),
        "texture_monitors": copy.deepcopy(list(outputs.get("texture_monitors") or [])),
        "spin_torques": copy.deepcopy(list(transports.get("spin_torques") or [])),
        "spin_transports": copy.deepcopy(list(transports.get("spin_transports") or [])),
        "oersted_terms": copy.deepcopy(list(transports.get("oersted_fields") or [])),
        "antenna_port_modes": copy.deepcopy(list(antennas.get("port_modes") or [])),
        "antenna_field_solve_stages": copy.deepcopy(list(antennas.get("field_solve_stages") or [])),
        "antenna_target_projections": copy.deepcopy(list(antennas.get("target_projections") or [])),
        "solved_antenna_drives": copy.deepcopy(list(antennas.get("solved_drives") or [])),
        "antenna_spectrum_requests": copy.deepcopy(list(antennas.get("spectrum_requests") or [])),
        "elasticity_modules": copy.deepcopy(list(mechanics.get("elasticity_modules") or [])),
        "magnetoelastic_modules": copy.deepcopy(
            list(mechanics.get("magnetoelastic_modules") or [])
        ),
        "acoustic_drives": copy.deepcopy(list(mechanics.get("acoustic_drives") or [])),
        "mechanical_bcs": copy.deepcopy(list(mechanics.get("mechanical_bcs") or [])),
        "mechanical_interfaces": copy.deepcopy(
            list(mechanics.get("mechanical_interfaces") or [])
        ),
        "mechanical_loads": copy.deepcopy(list(mechanics.get("mechanical_loads") or [])),
        "piezoelectric_modules": copy.deepcopy(
            list(mechanics.get("piezoelectric_modules") or [])
        ),
        "electric_bcs": copy.deepcopy(list(mechanics.get("electric_bcs") or [])),
        "tunnel_barriers": copy.deepcopy(list(mtj.get("tunnel_barriers") or [])),
        "exchange_bias_interfaces": copy.deepcopy(list(mtj.get("exchange_bias_interfaces") or [])),
        "interfacial_anisotropies": copy.deepcopy(list(mtj.get("interfacial_anisotropies") or [])),
        "external_circuits": copy.deepcopy(list(mtj.get("external_circuits") or [])),
    }
    for key in ("execution_profile", "execution_layers", "compute_resources"):
        if key in intent and intent[key] is not None:
            builder[key] = copy.deepcopy(intent[key])
    for key in ("interactive_session_requested", "wait_for_solve"):
        if key in intent:
            builder[key] = intent[key]
    if runtime.get("thermal_noise") is not None:
        builder["thermal_noise"] = copy.deepcopy(runtime["thermal_noise"])
    if runtime.get("pbc") is not None:
        builder["pbc"] = copy.deepcopy(runtime["pbc"])
    if mesh.get("fdm") is not None:
        builder["fdm"] = copy.deepcopy(mesh["fdm"])
    if mesh.get("shared_domain_mesh") is not None:
        builder["shared_domain_mesh_source"] = copy.deepcopy(mesh["shared_domain_mesh"])
    if mesh.get("fem_domain_mesh") is not None:
        builder["fem_domain_mesh"] = copy.deepcopy(mesh["fem_domain_mesh"])
    if outputs.get("selections"):
        builder["selections"] = copy.deepcopy(list(outputs["selections"]))  # type: ignore[arg-type]
    if outputs.get("magnetization_constraints"):
        builder["magnetization_constraints"] = copy.deepcopy(
            list(outputs["magnetization_constraints"])  # type: ignore[arg-type]
        )
    if metadata.get("visualization_hint") is not None:
        builder["visualization_hint"] = copy.deepcopy(metadata["visualization_hint"])
    return builder


# ---------------------------------------------------------------------------
# In-memory model builders (zero exec(), zero temp files)
# ---------------------------------------------------------------------------


def _build_shape(raw_object: Mapping[str, object], *, source_root: Path) -> object:
    from fullmag.model import geometry as geom

    kind = str(raw_object.get("geometry_kind") or raw_object.get("kind") or "").strip()
    params = dict(raw_object.get("geometry_params") or {})
    if not params and isinstance(raw_object.get("params"), Mapping):
        params = dict(raw_object["params"])  # type: ignore[arg-type]
    name_val = raw_object.get("geometry_name") or raw_object.get("name") or raw_object.get("id")
    shape_name = str(name_val) if isinstance(name_val, str) and name_val.strip() else None

    if kind == "MicrostripAntennaLayout":
        payload = {"kind": "microstrip", **params, **({"name": shape_name} if shape_name and "name" not in params else {})}
        return geom.MicrostripAntennaLayout.from_ir(payload)
    if kind == "CPWAntennaLayout":
        payload = {"kind": "cpw", **params, **({"name": shape_name} if shape_name and "name" not in params else {})}
        return geom.CPWAntennaLayout.from_ir(payload)
    if kind == "MeanderAntennaLayout":
        payload = {"kind": "meander", **params, **({"name": shape_name} if shape_name and "name" not in params else {})}
        return geom.MeanderAntennaLayout.from_ir(payload)
    if kind == "InductiveLoopLayout":
        payload = {"kind": "inductive_loop", **params, **({"name": shape_name} if shape_name and "name" not in params else {})}
        return geom.InductiveLoopLayout.from_ir(payload)
    if kind == "PiecewisePath3DLayout":
        payload = {"kind": "piecewise_3d_path", **params, **({"name": shape_name} if shape_name and "name" not in params else {})}
        return geom.PiecewisePath3DLayout.from_ir(payload)

    def _resolve_rot_quat(tf_map: Mapping[str, object], fallback_map: Mapping[str, object] | None = None) -> tuple[float, float, float, float]:
        raw_q = tf_map.get("rotation_quat")
        if raw_q is None and fallback_map is not None:
            raw_q = fallback_map.get("rotation_quat")
        if isinstance(raw_q, (list, tuple)) and len(raw_q) == 4:
            return tuple(float(c) for c in raw_q)  # type: ignore[return-value]
        raw_euler = tf_map.get("euler_xyz_deg")
        if raw_euler is None and fallback_map is not None:
            raw_euler = fallback_map.get("euler_xyz_deg")
        euler = _vec3(raw_euler)
        if euler is not None:
            return geom.quaternion_from_euler_xyz_deg(euler)
        return (0.0, 0.0, 0.0, 1.0)

    def _apply_child_transform(target_shape: object, tf_map: Mapping[str, object]) -> object:
        rot_q = _resolve_rot_quat(tf_map)
        scale_v = _vec3(tf_map.get("scale"))
        pivot_v = _vec3(tf_map.get("pivot"))
        trans_v = _vec3(tf_map.get("translation"))
        has_non_id_rot = any(abs(a - b) > 1e-12 for a, b in zip(rot_q, (0.0, 0.0, 0.0, 1.0)))
        has_non_id_scale = scale_v is not None and any(abs(v - 1.0) > 1e-12 for v in scale_v)
        has_non_zero_trans = trans_v is not None and any(abs(v) > 0.0 for v in trans_v)
        has_non_zero_pivot = pivot_v is not None and any(abs(v) > 0.0 for v in pivot_v)
        if has_non_id_rot or has_non_id_scale or has_non_zero_pivot:
            return geom.Transform(
                target_shape,
                translation=trans_v or (0.0, 0.0, 0.0),
                rotation_quat=rot_q,
                scale=scale_v or (1.0, 1.0, 1.0),
                pivot=pivot_v or (0.0, 0.0, 0.0),
            )
        if has_non_zero_trans:
            return target_shape.translate(trans_v)  # type: ignore[attr-defined]
        return target_shape

    def _from_spec(spec_kind: str, spec_params: Mapping[str, object], explicit_name: str | None) -> object:
        k_lower = spec_kind.lower()
        if k_lower == "csg":
            raw_op = str(spec_params.get("op") or spec_params.get("operation") or "").strip().lower()
            k_lower = {"subtract": "difference", "intersect": "intersection"}.get(raw_op, raw_op)
        elif k_lower in {"subtract", "intersect"}:
            k_lower = {"subtract": "difference", "intersect": "intersection"}[k_lower]
        param_name = spec_params.get("name")
        resolved_name = (
            str(param_name).strip()
            if isinstance(param_name, str) and param_name.strip()
            else explicit_name
        )
        name_kw = {"name": resolved_name} if resolved_name else {}
        if k_lower == "box":
            size = _vec3(spec_params.get("size"))
            if size is None:
                sx = _finite_number(spec_params.get("x", spec_params.get("lx")))
                sy = _finite_number(spec_params.get("y", spec_params.get("ly")))
                sz = _finite_number(spec_params.get("z", spec_params.get("lz")))
                if sx is not None and sy is not None and sz is not None:
                    size = (sx, sy, sz)
            if size is None:
                raise ValueError("Box geometry requires three positive size values.")
            shape: object = geom.Box(size[0], size[1], size[2], **name_kw)
        elif k_lower == "woodpile":
            from fullmag.meshing._woodpile import WoodpileSpec

            spec = WoodpileSpec.from_mapping({
                key: value for key, value in spec_params.items()
                if key not in {"name", "translation", "transform"}
            })
            shape = geom.Woodpile(**spec.to_dict(), **name_kw)
        elif k_lower == "cylinder":
            radius = _finite_number(spec_params.get("radius", spec_params.get("r")))
            height = _finite_number(spec_params.get("height", spec_params.get("h")))
            if radius is None or height is None:
                raise ValueError("Cylinder geometry requires radius and height.")
            axis = _axis_vec3(spec_params.get("axis"))
            shape = geom.Cylinder(radius, height, axis=axis, **name_kw)
        elif k_lower == "sphere":
            radius = _finite_number(spec_params.get("radius", spec_params.get("r")))
            if radius is None:
                raise ValueError("Sphere geometry requires radius.")
            shape = geom.Sphere(radius, **name_kw)
        elif k_lower == "ellipsoid":
            radii = _vec3(spec_params.get("radii"))
            if radii is None:
                rx = _finite_number(spec_params.get("rx"))
                ry = _finite_number(spec_params.get("ry"))
                rz = _finite_number(spec_params.get("rz"))
                if rx is not None and ry is not None and rz is not None:
                    radii = (rx, ry, rz)
            if radii is None:
                raise ValueError("Ellipsoid geometry requires rx, ry, rz.")
            shape = geom.Ellipsoid(radii[0], radii[1], radii[2], **name_kw)
        elif k_lower == "ellipse":
            rx = _finite_number(spec_params.get("rx"))
            ry = _finite_number(spec_params.get("ry"))
            height = _finite_number(spec_params.get("height", spec_params.get("h")))
            if rx is None or ry is None or height is None:
                raise ValueError("Ellipse geometry requires rx, ry, and height.")
            shape = geom.Ellipse(rx, ry, height, **name_kw)
        elif k_lower in {"cone", "frustum"}:
            rb = _finite_number(spec_params.get("radius_bottom"))
            rt = _finite_number(spec_params.get("radius_top", 0.0))
            height = _finite_number(spec_params.get("height", spec_params.get("h")))
            if rb is None or rt is None or height is None:
                raise ValueError("Cone geometry requires radius_bottom, radius_top, and height.")
            axis = _axis_vec3(spec_params.get("axis"))
            shape = geom.Cone(rb, rt, height, axis=axis, **name_kw)
        elif k_lower == "torus":
            major = _finite_number(spec_params.get("major_radius"))
            minor = _finite_number(spec_params.get("minor_radius"))
            if major is None or minor is None:
                raise ValueError("Torus geometry requires major_radius and minor_radius.")
            axis = _axis_vec3(spec_params.get("axis"))
            shape = geom.Torus(major, minor, axis=axis, **name_kw)
        elif k_lower in {"polygonprism", "polygon_prism"}:
            verts = spec_params.get("vertices_xy") or spec_params.get("vertices")
            thickness = _finite_number(spec_params.get("thickness", spec_params.get("height")))
            if not isinstance(verts, list) or thickness is None:
                raise ValueError("PolygonPrism requires vertices_xy and thickness.")
            pts = [tuple(float(c) for c in pt) for pt in verts]
            shape = geom.PolygonPrism(pts, thickness, **name_kw)
        elif k_lower in {"sinwaveguide", "sin_waveguide"}:
            shape = geom.SinWaveguide(
                float(spec_params["length"]),
                float(spec_params["width"]),
                float(spec_params["height"]),
                float(spec_params["period"]),
                float(spec_params["amplitude"]),
                phase=float(spec_params.get("phase", 0.0)),
                z0=float(spec_params.get("z0", 0.0)),
                **name_kw,
            )
        elif k_lower in {"archwaveguide", "arch_waveguide"}:
            shape = geom.ArchWaveguide(
                float(spec_params["length"]),
                float(spec_params["width"]),
                float(spec_params["height"]),
                float(spec_params["arch_height"]),
                z0=float(spec_params.get("z0", 0.0)),
                **name_kw,
            )
        elif k_lower in {"importedgeometry", "imported_geometry", "imported", "stl", "step", "brep"}:
            raw_src = spec_params.get("source") or spec_params.get("path")
            if not isinstance(raw_src, str) or not raw_src.strip():
                raise ValueError("ImportedGeometry requires source path.")
            src_path = Path(raw_src)
            if not src_path.is_absolute():
                src_path = (source_root / src_path).resolve()
            raw_scale = spec_params.get("scale", 1.0)
            scale_vec = _vec3(raw_scale)
            scale: object = (
                scale_vec
                if scale_vec is not None
                else (_finite_number(raw_scale) if _finite_number(raw_scale) is not None else 1.0)
            )
            imp_kw: dict[str, object] = {
                "source": str(src_path),
                "scale": scale,
                **name_kw,
            }
            raw_units = spec_params.get("units")
            if isinstance(raw_units, str) and raw_units.strip():
                imp_kw["units"] = raw_units.strip()
            raw_vol = spec_params.get("volume")
            if raw_vol is not None:
                imp_kw["volume"] = raw_vol
            shape = geom.ImportedGeometry(**imp_kw)  # type: ignore[arg-type]
        elif k_lower in {"union", "intersection", "difference", "xor"}:
            raw_operands = spec_params.get("operands")
            if isinstance(raw_operands, list):
                active_shapes: list[object] = []
                for raw_operand in raw_operands:
                    if not isinstance(raw_operand, Mapping):
                        raise ValueError(f"{spec_kind} operand must be a mapping.")
                    if raw_operand.get("enabled", True) is False:
                        continue
                    op_source = (
                        raw_operand.get("geometry")
                        if isinstance(raw_operand.get("geometry"), Mapping)
                        else raw_operand
                    )
                    op_shape = _build_shape(op_source, source_root=source_root)
                    op_transform = raw_operand.get("transform")
                    if isinstance(op_transform, Mapping):
                        op_shape = _apply_child_transform(op_shape, op_transform)
                    active_shapes.append(op_shape)
                if not active_shapes:
                    raise ValueError(f"{spec_kind} geometry requires at least one enabled operand.")
                csg_cls = {
                    "union": geom.Union,
                    "intersection": geom.Intersection,
                    "difference": geom.Difference,
                    "xor": geom.Xor,
                }[k_lower]
                acc = active_shapes[0]
                for idx_op, rhs in enumerate(active_shapes[1:], start=1):
                    kw = name_kw if idx_op == len(active_shapes) - 1 else {}
                    acc = csg_cls(acc, rhs, **kw)
                shape = acc
            else:
                a_raw = spec_params.get("a") or spec_params.get("base") or spec_params.get("left")
                b_raw = spec_params.get("b") or spec_params.get("tool") or spec_params.get("right")
                if not isinstance(a_raw, Mapping) or not isinstance(b_raw, Mapping):
                    raise ValueError(f"{spec_kind} requires two child geometries.")
                a_shape = _build_shape(a_raw, source_root=source_root)
                b_shape = _build_shape(b_raw, source_root=source_root)
                if k_lower == "union":
                    shape = geom.Union(a_shape, b_shape, **name_kw)
                elif k_lower == "intersection":
                    shape = geom.Intersection(a_shape, b_shape, **name_kw)
                elif k_lower == "difference":
                    shape = geom.Difference(a_shape, b_shape, **name_kw)
                else:
                    shape = geom.Xor(a_shape, b_shape, **name_kw)
        elif k_lower == "translate":
            child_raw = (
                spec_params.get("base")
                or spec_params.get("geometry")
                or spec_params.get("child")
            )
            node_key = next(
                (
                    key
                    for key in ("offset", "by", "translate", "translation")
                    if spec_params.get(key) is not None
                ),
                None,
            )
            offset = _vec3(spec_params.get(node_key)) if node_key is not None else None
            if not isinstance(child_raw, Mapping) or offset is None:
                raise ValueError("Translate geometry requires child and 3-vector offset.")
            child_spec = dict(child_raw)
            if (
                explicit_name
                and not child_spec.get("name")
                and not (
                    isinstance(child_spec.get("geometry_params"), Mapping)
                    and child_spec["geometry_params"].get("name")
                )
            ):
                child_spec["name"] = explicit_name
            child_shape = _build_shape(child_spec, source_root=source_root)
            explicit_translate_name = (
                str(param_name).strip()
                if isinstance(param_name, str) and param_name.strip()
                else None
            )
            if explicit_translate_name is not None:
                shape = geom.Translate(child_shape, offset, name=explicit_translate_name)
            else:
                shape = child_shape.translate(offset)  # type: ignore[attr-defined]
            if node_key != "translation" and spec_params.get("translation") is not None:
                owner_offset = _vec3(spec_params.get("translation"))
                if owner_offset is None:
                    raise ValueError("Translate owner translation must contain three finite coordinates.")
                if any(v != 0.0 for v in owner_offset):
                    shape = shape.translate(owner_offset)  # type: ignore[attr-defined]
        elif k_lower == "transform":
            child_raw = (
                spec_params.get("child")
                or spec_params.get("base")
                or spec_params.get("geometry")
            )
            if not isinstance(child_raw, Mapping):
                raise ValueError("Transform geometry requires child.")
            child_shape = _build_shape(child_raw, source_root=source_root)
            nested_tf = (
                spec_params.get("transform")
                if isinstance(spec_params.get("transform"), Mapping)
                else {}
            )
            raw_trans = (
                nested_tf.get("translation")
                if nested_tf.get("translation") is not None
                else spec_params.get("translation")
            )
            raw_rot = (
                nested_tf.get("rotation_quat")
                if nested_tf.get("rotation_quat") is not None
                else spec_params.get("rotation_quat")
            )
            raw_scale = (
                nested_tf.get("scale")
                if nested_tf.get("scale") is not None
                else spec_params.get("scale")
            )
            raw_pivot = (
                nested_tf.get("pivot")
                if nested_tf.get("pivot") is not None
                else spec_params.get("pivot")
            )
            trans = _vec3(raw_trans) or (0.0, 0.0, 0.0)
            rot = _resolve_rot_quat(nested_tf, spec_params)
            scale = _vec3(raw_scale) or (1.0, 1.0, 1.0)
            pivot = _vec3(raw_pivot) or (0.0, 0.0, 0.0)
            shape = geom.Transform(child_shape, translation=trans, rotation_quat=rot, scale=scale, pivot=pivot, **name_kw)
        elif k_lower in {"sliceplane", "slice_plane"}:
            child_raw = (
                spec_params.get("child")
                or spec_params.get("base")
                or spec_params.get("geometry")
            )
            origin = _vec3(
                spec_params.get("plane_origin_m")
                if spec_params.get("plane_origin_m") is not None
                else (spec_params.get("plane_origin") or spec_params.get("origin"))
            )
            normal = _vec3(spec_params.get("plane_normal") or spec_params.get("normal"))
            if not isinstance(child_raw, Mapping) or origin is None or normal is None:
                raise ValueError("SlicePlane requires child, plane_origin, and plane_normal.")
            keep_side = str(spec_params.get("keep_side") or "positive")
            shape = geom.SlicePlane(
                _build_shape(child_raw, source_root=source_root),
                plane_origin=origin,
                plane_normal=normal,
                keep_side=keep_side,
                **name_kw,
            )
        elif k_lower in {"array3d", "array_3d"}:
            child_raw = (
                spec_params.get("child")
                or spec_params.get("base")
                or spec_params.get("geometry")
            )
            axes_raw = spec_params.get("axes")
            if not isinstance(child_raw, Mapping) or not isinstance(axes_raw, list):
                raise ValueError("Array3D requires child and axes list.")
            axes = tuple(
                geom.ArrayAxisSpec.from_ir(item)
                for item in axes_raw
                if isinstance(item, Mapping)
            )
            merge_overlapping = bool(spec_params.get("merge_overlapping", False))
            child_shape = _build_shape(child_raw, source_root=source_root)
            child_tf = spec_params.get("child_transform")
            if isinstance(child_tf, Mapping):
                child_shape = _apply_child_transform(child_shape, child_tf)
            shape = geom.Array3D(
                child_shape,
                axes=axes,
                merge_overlapping=merge_overlapping,
                **name_kw,
            )
        else:
            raise ValueError(f"Unsupported geometry kind {spec_kind!r} in direct_problem")

        # Apply owner-frame translation / transform if stored on params (not already Transform/Translate)
        if k_lower not in {"transform", "translate"}:
            owner_tf = (
                spec_params.get("transform")
                if isinstance(spec_params.get("transform"), Mapping)
                else {}
            )
            is_imported_geom = k_lower in {
                "importedgeometry",
                "imported_geometry",
                "imported",
                "stl",
                "step",
                "brep",
            }
            rot_q = _resolve_rot_quat(owner_tf, spec_params)
            # ImportedGeometry.scale is an intrinsic shape parameter, not an owner Transform scale.
            scale_v = _vec3(
                owner_tf.get("scale")
                if owner_tf.get("scale") is not None
                else (None if is_imported_geom else spec_params.get("scale"))
            )
            pivot_v = _vec3(
                owner_tf.get("pivot")
                if owner_tf.get("pivot") is not None
                else spec_params.get("pivot")
            )
            trans_v = _vec3(
                owner_tf.get("translation")
                if owner_tf.get("translation") is not None
                else spec_params.get("translation")
            )
            has_non_id_rot = any(
                abs(a - b) > 1e-12 for a, b in zip(rot_q, (0.0, 0.0, 0.0, 1.0))
            )
            has_non_id_scale = scale_v is not None and any(
                abs(v - 1.0) > 1e-12 for v in scale_v
            )
            if has_non_id_rot or has_non_id_scale:
                shape = geom.Transform(
                    shape,
                    translation=trans_v or (0.0, 0.0, 0.0),
                    rotation_quat=rot_q,
                    scale=scale_v or (1.0, 1.0, 1.0),
                    pivot=pivot_v or (0.0, 0.0, 0.0),
                )
            elif trans_v is not None and any(abs(v) > 0.0 for v in trans_v):
                shape = shape.translate(trans_v)  # type: ignore[attr-defined]
        return shape

    return _from_spec(kind, params, shape_name)


def _build_region_shape(raw_shape: Mapping[str, object], *, source_root: Path) -> object:
    from fullmag.model import geometry as geom

    kind = str(raw_shape.get("kind") or raw_shape.get("geometry_kind") or "").strip().lower()
    if kind == "csg":
        return copy.deepcopy(dict(raw_shape))
    if kind == "box":
        size = _vec3(raw_shape.get("size"))
        if size is None:
            raise ValueError("region box shape requires size")
        shape: object = geom.Box(size[0], size[1], size[2])
        center = _vec3(raw_shape.get("center") or raw_shape.get("translation"))
        if center is not None and any(abs(v) > 0.0 for v in center):
            shape = shape.translate(center)  # type: ignore[attr-defined]
        return shape
    if kind == "cylinder":
        radius = float(raw_shape["radius"])
        height = float(raw_shape["height"])
        axis = _axis_vec3(raw_shape.get("axis"))
        shape = geom.Cylinder(radius, height, axis=axis)
        center = _vec3(raw_shape.get("center") or raw_shape.get("translation"))
        if center is not None and any(abs(v) > 0.0 for v in center):
            shape = shape.translate(center)  # type: ignore[attr-defined]
        return shape
    if kind == "sphere":
        shape = geom.Sphere(float(raw_shape["radius"]))
        center = _vec3(raw_shape.get("center") or raw_shape.get("translation"))
        if center is not None and any(abs(v) > 0.0 for v in center):
            shape = shape.translate(center)  # type: ignore[attr-defined]
        return shape
    if kind == "translate":
        child = raw_shape.get("geometry") or raw_shape.get("child")
        offset = _vec3(raw_shape.get("by") or raw_shape.get("offset"))
        if not isinstance(child, Mapping) or offset is None:
            raise ValueError("region translate shape requires child and offset")
        return _build_region_shape(child, source_root=source_root).translate(offset)  # type: ignore[attr-defined]
    if "geometry_kind" in raw_shape:
        return _build_shape(raw_shape, source_root=source_root)
    return _build_shape(
        {"geometry_kind": str(raw_shape.get("kind") or ""), "geometry_params": dict(raw_shape)},
        source_root=source_root,
    )


def _build_magnetization(
    mag: Mapping[str, object],
    *,
    source_root: Path,
    as_texture: bool = True,
) -> object | None:
    from fullmag.init.magnetization import (
        RandomMagnetization,
        SampledMagnetization,
        UniformMagnetization,
    )
    from fullmag.init.state_io import load_magnetization
    from fullmag.init.textures import (
        PresetTexture,
        TextureMapping,
        TextureTransform3D,
        texture,
    )

    kind = str(mag.get("kind") or "uniform").strip().lower()
    if kind == "uniform":
        vec = _vec3(mag.get("value") if mag.get("value") is not None else mag.get("direction"))
        if vec is None:
            return None
        if as_texture:
            return texture.uniform(vec[0], vec[1], vec[2])
        return UniformMagnetization(vec)
    if kind in {"random", "random_seeded"}:
        seed = mag.get("seed")
        if as_texture:
            return texture.random(seed=int(seed) if seed is not None else 1)
        return RandomMagnetization(seed=int(seed) if seed is not None else 0)
    if kind == "preset_texture":
        preset_kind = str(mag.get("preset_kind") or "")
        preset_version = int(mag.get("preset_version") or 2)
        preset_params = dict(mag.get("preset_params") or {})
        raw_mapping = mag.get("mapping")
        if isinstance(raw_mapping, Mapping):
            tile_period = _vec3(raw_mapping.get("tile_period"))
            bg_vec = _vec3(raw_mapping.get("background_vector"))
            mapping = TextureMapping(
                space=cast(Any, str(raw_mapping.get("space") or "object")),
                projection=str(raw_mapping.get("projection") or "object_local"),
                clamp_mode=cast(Any, str(raw_mapping.get("clamp_mode") or "none")),
                tile_period=tile_period,
                background_vector=bg_vec,
                axis_extent_mode=cast(Any, str(raw_mapping.get("axis_extent_mode") or "uniform")),
                axis_thickness_m=_finite_number(raw_mapping.get("axis_thickness_m")),
            )
        else:
            mapping = TextureMapping()
        raw_transform = mag.get("texture_transform")
        if isinstance(raw_transform, Mapping):
            trans = _vec3(raw_transform.get("translation")) or (0.0, 0.0, 0.0)
            rot_raw = raw_transform.get("rotation_quat") or (0.0, 0.0, 0.0, 1.0)
            rot = tuple(float(c) for c in rot_raw)  # type: ignore[union-attr]
            scale = _vec3(raw_transform.get("scale")) or (1.0, 1.0, 1.0)
            pivot = _vec3(raw_transform.get("pivot")) or (0.0, 0.0, 0.0)
            rotate_vectors = bool(raw_transform.get("rotate_vectors", True))
            transform = TextureTransform3D(
                translation=trans,
                rotation_quat=rot,  # type: ignore[arg-type]
                scale=scale,
                pivot=pivot,
                rotate_vectors=rotate_vectors,
            )
        else:
            transform = TextureTransform3D()
        from .domains.geometry_materials import _DEFAULT_TEXTURE_PREVIEW_PROXY

        preset_kw: dict[str, object] = {
            "preset_kind": preset_kind,
            "preset_version": preset_version,
            "params": preset_params,
            "mapping": mapping,
            "transform": transform,
            "ui_label": str(mag["ui_label"]) if isinstance(mag.get("ui_label"), str) else None,
        }
        raw_proxy = mag.get("preview_proxy")
        if isinstance(raw_proxy, str):
            preset_kw["preview_proxy"] = raw_proxy
        elif preset_kind in _DEFAULT_TEXTURE_PREVIEW_PROXY:
            preset_kw["preview_proxy"] = _DEFAULT_TEXTURE_PREVIEW_PROXY[preset_kind]
        return PresetTexture(**preset_kw)  # type: ignore[arg-type]
    if kind in {"file", "sampled", "sampled_field"}:
        raw_values = mag.get("values")
        if isinstance(raw_values, list) and raw_values:
            vectors = [tuple(float(c) for c in pt) for pt in raw_values]
            return SampledMagnetization(
                vectors,
                source_path=(
                    str(mag["source_path"])
                    if isinstance(mag.get("source_path"), str) and mag["source_path"].strip()
                    else None
                ),
                source_format=(
                    str(mag["source_format"])
                    if isinstance(mag.get("source_format"), str) and mag["source_format"].strip()
                    else None
                ),
                dataset=(
                    str(mag["dataset"])
                    if isinstance(mag.get("dataset"), str) and mag["dataset"].strip()
                    else None
                ),
                sample_index=int(mag["sample_index"]) if mag.get("sample_index") is not None else None,
            )
        src = mag.get("source_path")
        if not isinstance(src, str) or not src.strip():
            raise ValueError("sampled magnetization requires values or source_path")
        path = Path(src)
        if not path.is_absolute():
            path = (source_root / path).resolve()
        fmt = str(mag.get("source_format") or "auto")
        dataset = mag.get("dataset")
        sample = mag.get("sample_index")
        return load_magnetization(
            path,
            format=fmt,
            dataset=str(dataset) if isinstance(dataset, str) and dataset.strip() else None,
            sample=int(sample) if sample is not None else -1,
        )
    raise ValueError(f"Unsupported magnetization kind {kind!r} in direct_problem")


def _build_material_parameter_field(raw: Mapping[str, object]) -> object:
    from fullmag.model.field_function import (
        compile_field_function,
        compile_vector_field_function,
    )
    from fullmag.model.structure import MaterialParameterField

    kind = str(raw.get("kind") or "constant")
    if kind == "constant":
        return MaterialParameterField.constant(
            raw["value"],  # type: ignore[arg-type]
            unit=str(raw["unit"]) if isinstance(raw.get("unit"), str) else None,
        )
    if kind == "linear":
        return MaterialParameterField.linear(
            base=float(raw["base"]),  # type: ignore[arg-type]
            gradient=cast(Any, tuple(float(c) for c in raw["gradient"])),  # type: ignore[union-attr]
            frame=str(raw.get("frame") or "object"),
            unit=str(raw["unit"]) if isinstance(raw.get("unit"), str) else None,
        )
    if kind == "radial":
        return MaterialParameterField.radial(
            center=cast(Any, tuple(float(c) for c in raw["center"])),  # type: ignore[union-attr]
            radius=float(raw["radius"]),  # type: ignore[arg-type]
            inside=float(raw["inside"]),  # type: ignore[arg-type]
            outside=float(raw["outside"]),  # type: ignore[arg-type]
            frame=str(raw.get("frame") or "object"),
            unit=str(raw["unit"]) if isinstance(raw.get("unit"), str) else None,
        )
    if kind == "sampled":
        raw_values = raw.get("values")
        values = (
            [float(v) for v in raw_values]
            if isinstance(raw_values, (list, tuple))
            else None
        )
        return MaterialParameterField.sampled(
            asset_id=str(raw["asset_id"]),
            component_count=int(raw["component_count"]),  # type: ignore[arg-type]
            location=str(raw["location"]),
            unit=str(raw["unit"]),
            values=values,
        )
    if kind == "function":
        fn_ir = raw.get("function")
        if not isinstance(fn_ir, Mapping):
            raise ValueError("function material parameter field requires function IR")
        # Validate expression grammar & parameters in memory without exec().
        compile_field_function(fn_ir)
        payload: dict[str, object] = {
            "kind": "function",
            "function": copy.deepcopy(dict(fn_ir)),
            "frame": str(raw.get("frame") or "object"),
        }
        if isinstance(raw.get("unit"), str) and raw["unit"]:
            payload["unit"] = str(raw["unit"])
        return MaterialParameterField(payload)
    if kind == "surface_normal":
        return MaterialParameterField.surface_normal(
            polarity=str(raw.get("polarity") or "outward"),
            source=str(raw.get("source") or "auto"),
            unit=str(raw["unit"]) if isinstance(raw.get("unit"), str) else None,
        )
    if kind == "vector_function":
        fn_ir = raw.get("function")
        if not isinstance(fn_ir, Mapping):
            raise ValueError("vector_function material parameter field requires function IR")
        compile_vector_field_function(fn_ir)
        payload = {
            "kind": "vector_function",
            "function": copy.deepcopy(dict(fn_ir)),
            "frame": str(raw.get("frame") or "object"),
        }
        if isinstance(raw.get("unit"), str) and raw["unit"]:
            payload["unit"] = str(raw["unit"])
        return MaterialParameterField(payload)
    raise ValueError(f"Unsupported MaterialParameterField kind {kind!r}")


def _build_voronoi_parameter_field(raw: Mapping[str, object]) -> object:
    from fullmag.model.structure import VoronoiParameterField

    cone_axis_raw = raw.get("cone_axis")
    cone_axis: tuple[float, float, float] | None = None
    if isinstance(cone_axis_raw, (list, tuple)) and len(cone_axis_raw) == 3:
        cone_axis = (
            float(cone_axis_raw[0]),
            float(cone_axis_raw[1]),
            float(cone_axis_raw[2]),
        )
    cone_angle_raw = raw.get("cone_angle_rad")
    cone_angle = float(cone_angle_raw) if cone_angle_raw is not None else None
    return VoronoiParameterField(
        grain_size=float(raw["grain_size"]),  # type: ignore[arg-type]
        seed=int(raw["seed"]),  # type: ignore[arg-type]
        ms_std=float(raw.get("ms_std", 0.0)),  # type: ignore[arg-type]
        ku1_mean=float(raw.get("ku1_mean", 0.0)),  # type: ignore[arg-type]
        ku1_std=float(raw.get("ku1_std", 0.0)),  # type: ignore[arg-type]
        axis_distribution=str(raw.get("axis_distribution") or "uniform_3d"),
        gb_exchange_scale=float(raw.get("gb_exchange_scale", 1.0)),  # type: ignore[arg-type]
        cone_angle_rad=cone_angle,
        cone_axis=cone_axis,
    )


def _apply_absorbing_boundary(handle: Any, raw: object) -> None:
    if raw is None:
        return
    if not isinstance(raw, Mapping):
        raise ValueError("absorbing_boundary must be an object")
    if "layers" in raw:
        from fullmag.model.absorbing_boundary import SpatialAbsorbingLayer

        if set(raw) != {"layers"} or not isinstance(raw["layers"], (list, tuple)):
            raise ValueError("absorbing_boundary requires a layers array")
        layers = tuple(SpatialAbsorbingLayer.from_ir(row) for row in raw["layers"])
        handle.alpha.absorbing_boundary(layers=layers)
        return
    faces = raw.get("faces")
    if not isinstance(faces, (list, tuple)):
        raise ValueError("absorbing_boundary.faces must be an array")
    total_width = _finite_number(raw.get("total_width_m", raw.get("total_width")))
    ramp_width = _finite_number(raw.get("ramp_width_m", raw.get("ramp_width")))
    max_damping = _finite_number(raw.get("max_damping"))
    if total_width is None or ramp_width is None or max_damping is None:
        raise ValueError("absorbing_boundary requires total_width, ramp_width, and max_damping")
    kwargs: dict[str, object] = {
        "total_width": total_width,
        "ramp_width": ramp_width,
        "max_damping": max_damping,
        "faces": tuple(str(f) for f in faces),
        "profile": str(raw.get("profile") or "smootherstep"),
        "frame": str(raw.get("frame") or "object"),
    }
    if raw.get("expression") is not None:
        kwargs["expression"] = str(raw["expression"])
    handle.alpha.absorbing_boundary(**kwargs)


def _build_waveform(raw: Mapping[str, object]) -> object:
    from fullmag.model import energy

    kind = str(raw.get("kind") or "").strip().lower()
    if kind == "constant":
        return energy.Constant()
    if kind == "sinusoidal":
        return energy.Sinusoidal(
            frequency_hz=float(raw["frequency_hz"]),  # type: ignore[arg-type]
            phase_rad=float(raw.get("phase_rad", 0.0)),  # type: ignore[arg-type]
            offset=float(raw.get("offset", 0.0)),  # type: ignore[arg-type]
        )
    if kind == "pulse":
        return energy.Pulse(
            t_on=float(raw["t_on"]),  # type: ignore[arg-type]
            t_off=float(raw["t_off"]),  # type: ignore[arg-type]
        )
    if kind in {"sinc_pulse", "sinc"}:
        cutoff = raw["cutoff_hz"] if "cutoff_hz" in raw else raw["f_cut_hz"]
        t0 = raw.get("t0", raw.get("t0_s", 0.0))
        return energy.SincPulse(
            cutoff_hz=float(cutoff),  # type: ignore[arg-type]
            t0=float(t0),  # type: ignore[arg-type]
            amplitude=float(raw.get("amplitude", 1.0)),  # type: ignore[arg-type]
        )
    if kind == "piecewise_linear":
        raw_pts = raw.get("points") or []
        points = [(float(pt[0]), float(pt[1])) for pt in raw_pts]  # type: ignore[union-attr]
        return energy.PiecewiseLinear(points)
    raise ValueError(f"Unsupported antenna waveform kind {kind!r}")


def _build_field_target(raw: Mapping[str, object]) -> object:
    from fullmag.model.antenna import FieldTarget

    kind = str(raw.get("kind") or "")
    if kind == "global":
        return FieldTarget.global_domain()
    if kind == "object":
        return FieldTarget.object(str(raw.get("object_id") or ""))
    if kind == "region":
        return FieldTarget.region(
            str(raw.get("object_id") or ""),
            str(raw.get("region_id") or ""),
        )
    raise ValueError(f"unsupported field target kind: {kind!r}")


def _build_drive_activation(raw: Mapping[str, object] | None) -> object:
    from fullmag.model.antenna import DriveActivation

    if not raw:
        return DriveActivation.all_time_evolution()
    kind = str(raw.get("kind") or "all_time_evolution")
    if kind == "all_time_evolution":
        return DriveActivation.all_time_evolution()
    if kind == "stage_ids":
        return DriveActivation.stage_ids(list(raw.get("stage_ids") or []))  # type: ignore[arg-type]
    raise ValueError(f"unsupported drive activation kind: {kind!r}")


def _build_field_profile(raw: Mapping[str, object]) -> object:
    from fullmag.model import antenna as ant

    kind = str(raw.get("kind") or "")
    if kind == "uniform":
        return ant.UniformFieldProfile()
    if kind == "sinc":
        kwargs: dict[str, object] = {
            "axis": raw.get("axis"),
            "period_m": float(raw.get("period_m", 0.0)),  # type: ignore[arg-type]
        }
        if raw.get("center_m") is not None:
            kwargs["center_m"] = float(raw["center_m"])  # type: ignore[arg-type]
        if raw.get("width_m") is not None:
            kwargs["width_m"] = float(raw["width_m"])  # type: ignore[arg-type]
        if raw.get("window") not in (None, "none"):
            kwargs["window"] = str(raw["window"])
        return ant.SincFieldProfile(**kwargs)  # type: ignore[arg-type]
    if kind == "geometry_mask":
        envelope = raw.get("envelope")
        if not isinstance(envelope, Mapping):
            raise ValueError("geometry_mask profile requires envelope")
        return ant.GeometryMaskFieldProfile(
            object_id=str(raw.get("object_id") or ""),
            envelope=_build_field_profile(envelope),  # type: ignore[arg-type]
        )
    if kind == "gaussian_plane_wave":
        kwargs = {
            "center_x_m": float(raw.get("center_x_m", 0.0)),  # type: ignore[arg-type]
            "center_y_m": float(raw.get("center_y_m", 0.0)),  # type: ignore[arg-type]
            "carrier_origin_x_m": float(raw.get("carrier_origin_x_m", 0.0)),  # type: ignore[arg-type]
            "sigma_x_m": float(raw.get("sigma_x_m", 0.0)),  # type: ignore[arg-type]
            "sigma_y_m": float(raw.get("sigma_y_m", 0.0)),  # type: ignore[arg-type]
            "wavelength_m": float(raw.get("wavelength_m", 0.0)),  # type: ignore[arg-type]
        }
        if raw.get("carrier_phase_rad") is not None:
            kwargs["carrier_phase_rad"] = float(raw["carrier_phase_rad"])  # type: ignore[arg-type]
        return ant.GaussianPlaneWaveFieldProfile(**kwargs)  # type: ignore[arg-type]
    raise ValueError(f"unsupported field profile kind: {kind!r}")


def _build_regional_field_drive(raw: Mapping[str, object]) -> object:
    from fullmag.model.antenna import RegionalFieldDrive

    direction = _vec3(raw.get("direction"))
    if direction is None:
        raise ValueError("RegionalFieldDrive requires 3-vector direction")
    return RegionalFieldDrive(
        id=str(raw.get("id") or ""),
        name=str(raw.get("name") or raw.get("id") or ""),
        target=_build_field_target(dict(raw.get("target") or {})),  # type: ignore[arg-type]
        amplitude_B_T=float(raw.get("amplitude_B_T", 0.0)),  # type: ignore[arg-type]
        direction=direction,
        spatial_profile=_build_field_profile(dict(raw.get("spatial_profile") or {})),  # type: ignore[arg-type]
        waveform=_build_waveform(dict(raw.get("waveform") or {})),  # type: ignore[arg-type]
        time_origin=str(raw.get("time_origin") or "stage_local"),
        activation=_build_drive_activation(
            dict(raw["activation"]) if isinstance(raw.get("activation"), Mapping) else None
        ),  # type: ignore[arg-type]
        enabled=bool(raw.get("enabled", True)),
    )


def _build_mask_antenna(
    raw: Mapping[str, object],
    *,
    source_root: Path,
) -> object:
    from fullmag.model.mask_field_drive import MaskAntenna
    from fullmag.model.mask_function import LibraryCall, MaskFunction, TimeFunction
    from fullmag.model.vector_mask import VectorMask

    antenna = MaskAntenna(
        id=str(raw["id"]),
        name=str(raw.get("name") or raw["id"]),
        target=_build_field_target(dict(raw["target"])),  # type: ignore[arg-type]
        shape=_build_region_shape(dict(raw["shape"]), source_root=source_root),  # type: ignore[arg-type]
        position=tuple(float(v) for v in (raw.get("position_m") or (0.0, 0.0, 0.0))),  # type: ignore[union-attr]
        frame=str(raw.get("frame") or "local"),
        time_origin=str(raw.get("time_origin") or "stage_local"),
        activation=_build_drive_activation(
            dict(raw["activation"]) if isinstance(raw.get("activation"), Mapping) else None
        ),  # type: ignore[arg-type]
        enabled=bool(raw.get("enabled", True)),
    )
    raw_terms = raw.get("terms") or []
    if not isinstance(raw_terms, list):
        raise ValueError("mask_field_drive.terms must be a list")
    for idx, term in enumerate(raw_terms):
        if not isinstance(term, Mapping):
            raise ValueError(f"mask_field_drive.terms[{idx}] must be an object")
        raw_mask = term.get("mask")
        if not isinstance(raw_mask, Mapping):
            raise ValueError(f"mask_field_drive.terms[{idx}].mask must be an object")
        mask_kind = str(raw_mask.get("kind") or "function")
        if (
            mask_kind in {"sampled", "vector_mask"}
            or "encoding" in raw_mask
            or "values" in raw_mask
        ):
            mask_obj: object = VectorMask.from_ir(raw_mask)
        else:
            fn_payload = raw_mask.get("function") if isinstance(raw_mask.get("function"), Mapping) else raw_mask
            mask_obj = MaskFunction.from_ir(
                cast(Mapping[str, object], fn_payload),
                kind="mask",
                name=f"mask_{idx}",
            )
        raw_time = term.get("time")
        time_obj: object | None = None
        if isinstance(raw_time, Mapping):
            time_obj = TimeFunction.from_ir(raw_time, kind="time", name=f"time_{idx}")
        origin = term.get("origin")
        if isinstance(origin, Mapping) and isinstance(mask_obj, MaskFunction):
            call = LibraryCall(
                function=str(origin["function"]),
                arguments=tuple(
                    (str(k), float(v))
                    for k, v in dict(origin.get("arguments") or {}).items()
                ),
                call_token=int(origin.get("call_index", 0)),
                output_index=int(origin.get("output_index", 0)),
            )
            mask_obj = mask_obj.with_library_call(call)
            if isinstance(time_obj, TimeFunction):
                time_obj = time_obj.with_library_call(call)
        term_name = term.get("name")
        antenna.add(
            mask_obj,  # type: ignore[arg-type]
            time_obj,  # type: ignore[arg-type]
            name=str(term_name) if isinstance(term_name, str) and term_name else None,
        )
    return antenna


def _build_antenna_port_mode(raw: Mapping[str, object]) -> object:
    from fullmag.model.antenna import (
        ANTENNA_PORT_MODE_SCHEMA_VERSION,
        AntennaPortBranch,
        AntennaPortMode,
        AntennaSourceCutRt0,
    )

    if not isinstance(raw, Mapping):
        raise ValueError("antenna_port_modes must contain objects")
    kwargs = dict(raw)
    schema = kwargs.pop("schema_version", None)
    if schema not in {ANTENNA_PORT_MODE_SCHEMA_VERSION, "antenna_port_mode.v3"}:
        raise ValueError("unsupported antenna port mode schema_version")
    normalization = kwargs.pop("normalization", None)
    if schema == "antenna_port_mode.v3":
        kwargs["schema_version"] = schema
        if not isinstance(normalization, Mapping) or normalization.get("kind") != "source_cut_rt0":
            raise ValueError("antenna port mode v3 requires source_cut_rt0 normalization")
        kwargs["normalization"] = AntennaSourceCutRt0(
            source_cut_ref=str(normalization["source_cut_ref"]),
            orientation=str(normalization.get("orientation", "minus_outward")),
        )
    elif normalization is not None:
        raise ValueError("antenna port mode v2 cannot use source-cut normalization")
    raw_branches = kwargs.pop("branches", None)
    if not isinstance(raw_branches, list):
        raise ValueError("antenna port mode branches must be a list")
    branches = [AntennaPortBranch(**dict(b)) for b in raw_branches]
    return AntennaPortMode(**kwargs, branches=branches)  # type: ignore[arg-type]


def _build_antenna_solution_ref(raw: Mapping[str, object]) -> object:
    from fullmag.model.antenna import AntennaFieldSolutionRef, AntennaStageOutputRef

    kind = raw.get("kind")
    if kind == "stage_output":
        return AntennaStageOutputRef(
            stage_id=str(raw["stage_id"]),
            output_id=str(raw["output_id"]),
        )
    if kind == "artifact" or "asset_id" in raw:
        return AntennaFieldSolutionRef(
            stage_id=str(raw["stage_id"]),
            output_id=str(raw["output_id"]),
            asset_id=str(raw["asset_id"]),
            content_digest=str(raw["content_digest"]),
        )
    return AntennaStageOutputRef(
        stage_id=str(raw["stage_id"]),
        output_id=str(raw["output_id"]),
    )


def _build_antenna_field_solve_stage(
    definition: Mapping[str, object],
    *,
    source_preparation_assets: Mapping[str, object] | None = None,
) -> object:
    from fullmag.model.antenna import (
        AntennaFieldSolveStage,
        AntennaNamedOutput,
        AntennaRetainedCurrentSource,
        AntennaSourcePreparationAsset,
        AntennaSurfaceFieldPolicy,
    )
    from .domains.antennas_fields import _source_preparation_from_capture

    kwargs: dict[str, object] = {
        field: definition[field]
        for field in (
            "id",
            "source_object_id",
            "current_transport_id",
            "port_mode_ids",
            "model",
            "oersted_realization",
            "conductor_mesh_policy",
            "solver_policy",
        )
    }
    if definition.get("surface_field_policy") is not None:
        kwargs["surface_field_policy"] = AntennaSurfaceFieldPolicy(
            **dict(definition["surface_field_policy"])  # type: ignore[arg-type]
        )
    if definition.get("retained_current_source") is not None:
        kwargs["retained_current_source"] = AntennaRetainedCurrentSource(
            **dict(definition["retained_current_source"])  # type: ignore[arg-type]
        )
    if definition.get("retained_source_preparation") is not None:
        asset, _ = _source_preparation_from_capture(
            definition["retained_source_preparation"],
            source_preparation_assets,
        )
        kwargs["retained_source_preparation"] = AntennaSourcePreparationAsset(
            source=str(asset.source),
            content_sha256=asset.content_sha256,
        )
    if definition.get("conservative_current_view_ref") is not None:
        kwargs["conservative_current_view_ref"] = definition["conservative_current_view_ref"]
    kwargs["field_sampling_domain"] = _build_field_target(
        dict(definition["field_sampling_domain"])  # type: ignore[arg-type]
    )
    targets = definition.get("target_refs")
    outputs = definition.get("outputs")
    if not isinstance(targets, list) or not isinstance(outputs, list):
        raise ValueError("antenna solve definition requires target_refs and outputs")
    kwargs["target_refs"] = [_build_field_target(dict(t)) for t in targets]
    kwargs["outputs"] = [AntennaNamedOutput(**dict(o)) for o in outputs]
    return AntennaFieldSolveStage(**kwargs)  # type: ignore[arg-type]


def _build_antenna_projection(raw: Mapping[str, object]) -> object:
    from fullmag.model.antenna import AntennaTargetProjection

    return AntennaTargetProjection(
        id=str(raw["id"]),
        solution=_build_antenna_solution_ref(dict(raw["solution"])),  # type: ignore[arg-type]
        target=_build_field_target(dict(raw["target"])),  # type: ignore[arg-type]
        output_id=str(raw["output_id"]),
    )


def _build_solved_antenna_drive(raw: Mapping[str, object]) -> object:
    from fullmag.model.antenna import (
        AntennaWaveformBandwidthDeclaration,
        SolvedAntennaDrive,
    )

    kwargs: dict[str, object] = {
        field: raw[field]
        for field in (
            "id",
            "name",
            "projection_ref",
            "port_mode_id",
            "peak_current_a",
            "time_origin",
        )
    }
    kwargs["waveform"] = _build_waveform(dict(raw["waveform"]))  # type: ignore[arg-type]
    kwargs["activation"] = _build_drive_activation(dict(raw["activation"]))  # type: ignore[arg-type]
    if "bandwidth_declaration" in raw and raw["bandwidth_declaration"] is not None:
        bw = dict(raw["bandwidth_declaration"])  # type: ignore[arg-type]
        kwargs["bandwidth_declaration"] = AntennaWaveformBandwidthDeclaration(
            f_max_hz=float(bw["f_max_hz"])
        )
    return SolvedAntennaDrive(**kwargs)  # type: ignore[arg-type]


def _build_antenna_spectrum_request(raw: Mapping[str, object]) -> object:
    from fullmag.model.antenna import (
        AntennaSpectrumKGrid,
        AntennaSpectrumRequest,
        AntennaSpectrumSamplingPlane,
        EquilibriumArtifactRef,
        EquilibriumStageOutputRef,
    )

    kwargs: dict[str, object] = {
        "id": str(raw["id"]),
        "solution_ref": _build_antenna_solution_ref(dict(raw["solution_ref"])),  # type: ignore[arg-type]
        "target": _build_field_target(dict(raw["target"])),  # type: ignore[arg-type]
        "sampling_plane": AntennaSpectrumSamplingPlane(**dict(raw["sampling_plane"])),  # type: ignore[arg-type]
    }
    for field in ("transform", "window", "normalization", "component", "output_id"):
        kwargs[field] = raw[field]
    if "nonuniform_k_grid" in raw and raw["nonuniform_k_grid"] is not None:
        kwargs["nonuniform_k_grid"] = AntennaSpectrumKGrid(
            **dict(raw["nonuniform_k_grid"])  # type: ignore[arg-type]
        )
    for field in ("port_mode_id", "mode_basis_ref"):
        if field in raw and raw[field] is not None:
            kwargs[field] = raw[field]
    if "equilibrium_ref" in raw and raw["equilibrium_ref"] is not None:
        ref = raw["equilibrium_ref"]
        if isinstance(ref, Mapping):
            kind = ref.get("kind")
            if kind == "stage_output":
                kwargs["equilibrium_ref"] = EquilibriumStageOutputRef(
                    stage_id=str(ref["stage_id"]),
                    output_id=str(ref["output_id"]),
                )
            elif kind == "artifact":
                kwargs["equilibrium_ref"] = EquilibriumArtifactRef(
                    asset_id=str(ref["asset_id"]),
                    equilibrium_id=str(ref["equilibrium_id"]),
                    content_digest=str(ref["content_digest"]),
                )
            else:
                raise ValueError("unknown equilibrium reference kind")
        else:
            kwargs["equilibrium_ref"] = ref
    return AntennaSpectrumRequest(**kwargs)  # type: ignore[arg-type]


def _apply_current_module(study: Any, module: Mapping[str, object]) -> None:
    from fullmag.model.antenna import CPWAntenna, MicrostripAntenna, RfDrive
    from fullmag.runtime.scene_document import _decode_current_transport

    kind = str(module.get("kind") or "antenna_field_source")
    if kind == "current_transport":
        transport = _decode_current_transport(module)
        study.current_transport(
            name=transport.name,
            model=transport.model,
            current_density=transport.current_density,
            solve_region=transport.solve_region,
            conductivity_s_per_m=transport.conductivity_s_per_m,
            coupling=transport.coupling,
            domain=transport.domain,
            materials=transport.materials,
            boundaries=transport.boundaries,
            gauge=transport.gauge,
            solver=transport.solver,
            time_envelope=transport.time_envelope,
            conservative_current_view=transport.conservative_current_view,
            structured_current_closure=transport.structured_current_closure,
            conservative_current_source=transport.conservative_current_source,
            external_lead_preparation=transport.external_lead_preparation,
        )
        return
    model = str(module.get("model") or "mqs_2p5d_az")
    if model == "prescribed_zeeman_mask":
        kwargs: dict[str, object] = {
            "name": str(module.get("name") or "antenna"),
            "model": "prescribed_zeeman_mask",
            "object": str(module.get("object") or "antenna_object"),
            "B": float(module.get("B", 0.0)),  # type: ignore[arg-type]
        }
        direction = _vec3(module.get("direction"))
        if direction is not None:
            kwargs["direction"] = direction
        if isinstance(module.get("waveform"), Mapping):
            kwargs["waveform"] = _build_waveform(cast(Mapping[str, object], module["waveform"]))
        study.antenna_field_source(**kwargs)
        return
    ant_kind = str(module.get("antenna_kind") or "")
    ant_kind_key = ant_kind.strip().lower()
    ant_params = dict(module.get("antenna_params") or {})  # type: ignore[arg-type]
    if ant_kind_key in {"microstrip", "microstripantenna"}:
        antenna_obj: object = MicrostripAntenna(**ant_params)
    elif ant_kind_key in {"cpw", "cpwantenna"}:
        antenna_obj = CPWAntenna(**ant_params)
    else:
        raise ValueError(f"Unsupported antenna_kind {ant_kind!r}")
    raw_drive = dict(module.get("drive") or {})  # type: ignore[arg-type]
    drive_kwargs: dict[str, object] = {"current_a": float(raw_drive["current_a"])}
    if raw_drive.get("frequency_hz") is not None:
        drive_kwargs["frequency_hz"] = float(raw_drive["frequency_hz"])
    if raw_drive.get("phase_rad") is not None:
        drive_kwargs["phase_rad"] = float(raw_drive["phase_rad"])
    if isinstance(raw_drive.get("waveform"), Mapping):
        drive_kwargs["waveform"] = _build_waveform(cast(Mapping[str, object], raw_drive["waveform"]))
    drive_obj = RfDrive(**drive_kwargs)  # type: ignore[arg-type]
    call_kwargs: dict[str, object] = {
        "name": str(module.get("name") or "antenna"),
        "antenna": antenna_obj,
        "drive": drive_obj,
    }
    solver_name = str(module.get("solver") or "mqs_2p5d_az")
    if solver_name != "mqs_2p5d_az":
        call_kwargs["solver"] = solver_name
    air_box_factor = _finite_number(module.get("air_box_factor"))
    if air_box_factor is not None and abs(air_box_factor) > 1e-12:
        call_kwargs["air_box_factor"] = air_box_factor
    study.antenna_field_source(**call_kwargs)


def _build_spin_transport(raw: Mapping[str, object]) -> object:
    from fullmag.model import spin_transport as st
    from fullmag.runtime.scene_document import _region_ref

    def _surface_ref(val: object) -> st.SurfaceRef:
        if not isinstance(val, Mapping):
            raise ValueError("surface reference must be a mapping")
        orient = _vec3(val.get("orientation"))
        if orient is None:
            raise ValueError("spin transport SurfaceRef requires 3-vector orientation")
        return st.SurfaceRef(
            object_id=str(val["object_id"]),
            surface_id=str(val["surface_id"]),
            orientation=orient,
        )

    def _spin_material(val: Mapping[str, object]) -> st.SpinTransportMaterial:
        mat_kw: dict[str, object] = {
            "sigma_s_Spm": float(val["sigma_s_Spm"]),  # type: ignore[arg-type]
            "polarization_p": float(val["polarization_p"]),  # type: ignore[arg-type]
            "theta_sh": float(val["theta_sh"]),  # type: ignore[arg-type]
            "lambda_sf_m": float(val["lambda_sf_m"]),  # type: ignore[arg-type]
        }
        for opt_num in (
            "lambda_j_m",
            "lambda_phi_m",
            "spin_capacitance_As_per_V_m3",
            "density_of_states_per_spin_Jinv_m3",
        ):
            if val.get(opt_num) is not None:
                mat_kw[opt_num] = float(val[opt_num])  # type: ignore[arg-type]
        if val.get("capacitance_formula_version") is not None:
            mat_kw["capacitance_formula_version"] = str(val["capacitance_formula_version"])
        return st.SpinTransportMaterial(**mat_kw)  # type: ignore[arg-type]

    def _spin_interface(val: Mapping[str, object]) -> object:
        kind = str(val.get("kind") or "")
        if kind == "transparent":
            normal = _vec3(val.get("normal_a_to_b"))
            if normal is None:
                raise ValueError("transparent spin interface requires 3-vector normal_a_to_b")
            return st.TransparentSpinInterface(
                id=str(val["id"]),
                side_a=_region_ref(val["side_a"], "interface.side_a"),
                side_b=_region_ref(val["side_b"], "interface.side_b"),
                normal_a_to_b=normal,
            )
        if kind == "mixing_conductance":
            normal = _vec3(val.get("normal_to_ferromagnet"))
            if normal is None:
                raise ValueError(
                    "mixing_conductance spin interface requires 3-vector normal_to_ferromagnet"
                )
            mc_kw: dict[str, object] = {
                "id": str(val["id"]),
                "normal_to_ferromagnet": normal,
                "normal_side": _region_ref(val["normal_side"], "interface.normal_side"),
                "ferromagnet_side": _region_ref(
                    val["ferromagnet_side"], "interface.ferromagnet_side"
                ),
                "g_up_Spm2": float(val["g_up_Spm2"]),  # type: ignore[arg-type]
                "g_down_Spm2": float(val["g_down_Spm2"]),  # type: ignore[arg-type]
                "g_r_Spm2": float(val["g_r_Spm2"]),  # type: ignore[arg-type]
                "g_i_Spm2": float(val["g_i_Spm2"]),  # type: ignore[arg-type]
            }
            if val.get("normal_surface") is not None:
                mc_kw["normal_surface"] = _surface_ref(val["normal_surface"])
            if val.get("ferromagnet_surface") is not None:
                mc_kw["ferromagnet_surface"] = _surface_ref(val["ferromagnet_surface"])
            raw_sml = val.get("spin_memory_loss")
            if isinstance(raw_sml, Mapping):
                sml_kw: dict[str, object] = {
                    "g_n_Spm2": float(raw_sml["g_n_Spm2"]),  # type: ignore[arg-type]
                    "g_f_Spm2": float(raw_sml["g_f_Spm2"]),  # type: ignore[arg-type]
                    "g_lattice_Spm2": float(raw_sml["g_lattice_Spm2"]),  # type: ignore[arg-type]
                }
                if raw_sml.get("formula_version") is not None:
                    sml_kw["formula_version"] = str(raw_sml["formula_version"])
                mc_kw["spin_memory_loss"] = st.SpinMemoryLossReservoir(**sml_kw)  # type: ignore[arg-type]
            return st.MixingConductanceSpinInterface(**mc_kw)  # type: ignore[arg-type]
        raise ValueError(f"Unsupported spin transport interface kind {kind!r}")

    def _spin_boundary(val: Mapping[str, object]) -> object:
        kind = str(val.get("kind") or "")
        bid = str(val["id"])
        if kind in {"periodic_spin", "periodic"}:
            return st.PeriodicSpin(
                bid,
                _surface_ref(val["minus_surface"]),
                _surface_ref(val["plus_surface"]),
                tuple(float(c) for c in val["translation_m"]),  # type: ignore[union-attr]
            )
        surfaces = [_surface_ref(s) for s in (val.get("surfaces") or [])]  # type: ignore[union-attr]
        if kind == "spin_insulating":
            return st.SpinInsulating(bid, surfaces)
        if kind in {"homogeneous_spin_potential_gradient", "homogeneous_gradient"}:
            return st.HomogeneousSpinPotentialGradient(bid, surfaces)
        if kind == "spin_sink":
            return st.SpinSink(bid, surfaces)
        if kind == "specified_spin_potential":
            return st.SpecifiedSpinPotential(
                bid,
                surfaces,
                tuple(float(c) for c in val["spin_potential_V"]),  # type: ignore[union-attr]
            )
        if kind == "specified_spin_flux":
            return st.SpecifiedSpinFlux(
                bid,
                surfaces,
                tuple(float(c) for c in val["normal_spin_flux_Apm2"]),  # type: ignore[union-attr]
            )
        raise ValueError(f"Unsupported spin boundary kind {kind!r}")

    solver_raw = raw.get("solver")
    solver_obj: object | None = None
    if isinstance(solver_raw, Mapping):
        s_kwargs: dict[str, object] = {}
        linear_raw = solver_raw.get("linear")
        if isinstance(linear_raw, Mapping):
            for key in ("relative_tolerance", "absolute_tolerance", "max_iterations"):
                if key in linear_raw and linear_raw[key] is not None:
                    s_kwargs[key] = linear_raw[key]
        for key in (
            "engine",
            "relative_tolerance",
            "absolute_tolerance",
            "max_iterations",
            "operator_version",
            "default_external_boundary",
        ):
            if key in solver_raw and solver_raw[key] is not None:
                s_kwargs[key] = solver_raw[key]
        if isinstance(solver_raw.get("reciprocal_nonlinear"), Mapping):
            s_kwargs["reciprocal_nonlinear"] = st.ReciprocalNonlinearSolverPolicy(
                **dict(solver_raw["reciprocal_nonlinear"])  # type: ignore[arg-type]
            )
        solver_obj = st.SpinSolverPolicy(**s_kwargs)  # type: ignore[arg-type]

    domain = [_region_ref(item, "spin_transport.domain") for item in (raw.get("domain") or [])]  # type: ignore[union-attr]
    materials = [
        st.SpinTransportMaterialAssignment(
            _region_ref(item["region"], "spin_transport.material.region"),
            _spin_material(item["material"]),
        )
        for item in (raw.get("materials") or [])  # type: ignore[union-attr]
        if isinstance(item, Mapping)
    ]
    interfaces = [
        _spin_interface(item)
        for item in (raw.get("interfaces") or [])  # type: ignore[union-attr]
        if isinstance(item, Mapping)
    ]
    boundaries = [
        _spin_boundary(item)
        for item in (raw.get("boundaries") or [])  # type: ignore[union-attr]
        if isinstance(item, Mapping)
    ]
    kwargs: dict[str, object] = {
        "id": str(raw.get("id") or raw.get("name") or "spin_transport"),
        "current_source_id": str(raw["current_source_id"]),
        "domain": domain,
        "materials": materials,
        "interfaces": interfaces,
        "boundaries": boundaries,
    }
    if solver_obj is not None:
        kwargs["solver"] = solver_obj
    raw_exec = raw.get("requested_execution")
    if isinstance(raw_exec, Mapping):
        exec_kw = {
            k: str(raw_exec[k])
            for k in ("discretization", "device", "precision", "execution_mode")
            if raw_exec.get(k) is not None
        }
        kwargs["requested_execution"] = st.TransportExecution(**exec_kw)  # type: ignore[arg-type]
    elif raw_exec is not None:
        kwargs["requested_execution"] = raw_exec
    if raw.get("mode") is not None:
        kwargs["mode"] = str(raw["mode"])
    return st.SpinDriftDiffusion(**kwargs)  # type: ignore[arg-type]


def _apply_coupling(
    study: Any,
    raw: Mapping[str, object],
    *,
    handles_by_id: Mapping[str, Any],
    handles_by_name: Mapping[str, Any],
    region_handles: Mapping[tuple[str, str], Any],
) -> None:
    def _lookup_handle(key: str) -> Any | None:
        if key in handles_by_id:
            return handles_by_id[key]
        if key in handles_by_name:
            return handles_by_name[key]
        return None

    def _resolve_endpoint(ep: object) -> object:
        if isinstance(ep, Mapping):
            kind = ep.get("kind")
            oid = str(ep.get("object") or ep.get("object_id") or "")
            handle = _lookup_handle(oid)
            if kind == "region" and ep.get("region_id"):
                rid = str(ep["region_id"])
                resolved_oid = (
                    getattr(handle, "_object_id", None) or oid if handle is not None else oid
                )
                if (resolved_oid, rid) in region_handles:
                    return region_handles[(resolved_oid, rid)]
                if (oid, rid) in region_handles:
                    return region_handles[(oid, rid)]
            if kind == "surface":
                selector = str(ep.get("selector") or "")
                if handle is not None and selector:
                    return handle.surface(selector)
            if handle is not None:
                return handle
            return oid
        handle = _lookup_handle(str(ep))
        return handle if handle is not None else ep

    kind = str(raw.get("kind") or "exchange").strip().lower()
    src = _resolve_endpoint(raw.get("source"))
    dst = _resolve_endpoint(raw.get("target"))
    params = dict(raw.get("parameters") or {})  # type: ignore[arg-type]
    binding = params.get("binding")
    volume = binding.get("spacer") if isinstance(binding, dict) else None
    if isinstance(volume, dict) and "thickness_map" in volume and (
        kind != "interlayer_exchange" or params.get("kind") != "interlayer_exchange_table"
    ):
        raise ValueError("thickness map requires a tabulated IEC law")
    common: dict[str, object] = {}
    if raw.get("coupling_id") or raw.get("id"):
        common["coupling_id"] = str(raw.get("coupling_id") or raw.get("id"))
    if "enabled" in raw:
        common["enabled"] = bool(raw["enabled"])
    if raw.get("capability_policy") is not None:
        common["capability_policy"] = str(raw["capability_policy"])
    if kind == "exchange":
        if "mode" in params:
            common["mode"] = str(params["mode"])
        if "scale" in params and params["scale"] is not None:
            common["scale"] = float(params["scale"])
        if "inter_exchange" in params and params["inter_exchange"] is not None:
            common["inter_exchange"] = float(params["inter_exchange"])
        study.couplings.exchange(src, dst, **common)
    elif kind == "rkky":
        raw_j1 = params["j1"] if "j1" in params else params["J1"]
        study.couplings.rkky(src, dst, J1=float(raw_j1), **common)  # type: ignore[arg-type]
    elif kind == "interlayer_exchange":
        binding = dict(params.get("binding") or {})
        if params.get("kind") == "interlayer_exchange_table":
            if (set(params) != {"kind", "law", "binding"} or binding.get("version") != "table_iec.v1"
                    or binding.get("requested_kind") != "interlayer_exchange"):
                raise ValueError("invalid tabulated IEC declaration")
            from fullmag.model.couplings import snapshot_table_binding

            law, binding = snapshot_table_binding(binding, params["law"])
            volume = binding["spacer"]
            assert isinstance(volume, dict)
            common.update(spacer=volume["object_id"], spacer_material=volume["material"],
                          spacer_thickness_m=volume.get("thickness_m"))
            if "thickness_map" in volume:
                common["spacer_thickness_map"] = volume["thickness_map"]
            study.couplings.interlayer_exchange(src, dst, law=law, **common)
            return
        if binding.get("spacer"):
            volume = binding["spacer"]
            common.update(spacer=volume["object_id"], spacer_material=volume["material"],
                          spacer_thickness_m=volume.get("thickness_m"))
        if "law" in params or (binding and binding.get("version") != "constant_iec.v1"):
            raise ValueError("invalid constant IEC declaration")
        raw_j1 = params["j1"] if "j1" in params else params["J1"]
        raw_j2 = params.get("j2") if "j2" in params else params.get("J2")
        if binding.get("requested_kind") == "rkky":
            if raw_j2 != 0.0:
                raise ValueError("versioned RKKY requires zero J2")
            study.couplings.rkky(src, dst, J1=float(raw_j1), execution="iec_v1", **common)
            return
        if raw_j2 is not None:
            common["J2"] = float(raw_j2)  # type: ignore[arg-type]
        if params.get("surface_selector") is not None:
            common["surface_selector"] = params["surface_selector"]
        study.couplings.interlayer_exchange(src, dst, J1=float(raw_j1), **common)  # type: ignore[arg-type]
    else:
        raise ValueError(f"Unsupported coupling kind {kind!r}")


def _apply_planar_monitor(study: Any, raw: Mapping[str, object]) -> None:
    from fullmag.model import planar_monitor as pm

    raw_target = dict(raw.get("target") or {})  # type: ignore[arg-type]
    tkind = raw_target.get("kind")
    if tkind == "magnetic_domain":
        target = pm.MonitorTarget.magnetic_domain()
    elif tkind == "domain":
        target = pm.MonitorTarget.domain()
    elif tkind == "object":
        target = pm.MonitorTarget.object(str(raw_target.get("object_id") or ""))
    elif tkind == "region":
        target = pm.MonitorTarget.region(
            str(raw_target.get("object_id") or ""),
            str(raw_target.get("region_id") or ""),
        )
    else:
        raise ValueError(f"unsupported planar monitor target kind {tkind!r}")

    raw_frame = dict(raw.get("frame") or {})  # type: ignore[arg-type]
    raw_ext = dict(raw_frame.get("extent") or {})  # type: ignore[arg-type]
    ekind = raw_ext.get("kind")
    pad_val = float(raw_ext.get("padding_m", raw_ext.get("padding", 0.0)))
    if ekind == "target_bounds":
        extent = pm.PlanarExtent.target_bounds(padding=pad_val)
    elif ekind == "magnetic_domain":
        extent = pm.PlanarExtent.magnetic_domain(padding=pad_val)
    elif ekind == "universe":
        extent = pm.PlanarExtent.universe(padding=pad_val)
    elif ekind == "explicit":
        if "u_min_m" in raw_ext and "u_max_m" in raw_ext:
            u_bounds: tuple[float, float] = (
                float(raw_ext["u_min_m"]),
                float(raw_ext["u_max_m"]),
            )
        else:
            u_bounds = tuple(float(v) for v in raw_ext["u"])  # type: ignore[assignment,union-attr]
        if "v_min_m" in raw_ext and "v_max_m" in raw_ext:
            v_bounds: tuple[float, float] = (
                float(raw_ext["v_min_m"]),
                float(raw_ext["v_max_m"]),
            )
        else:
            v_bounds = tuple(float(v) for v in raw_ext["v"])  # type: ignore[assignment,union-attr]
        extent = pm.PlanarExtent.explicit(u=u_bounds, v=v_bounds)
    else:
        raise ValueError(f"unsupported planar monitor extent kind {ekind!r}")

    preset = raw_frame.get("preset")
    origin = raw_frame.get("origin_m", raw_frame.get("origin"))
    if preset in {"xy", "xz", "yz"} and isinstance(origin, (list, tuple)) and len(origin) == 3:
        pos_idx = {"xy": 2, "xz": 1, "yz": 0}[str(preset)]
        frame = getattr(pm.PlanarFrame, str(preset))(
            position=float(origin[pos_idx]),
            extent=extent,
        )
    else:
        frame = pm.PlanarFrame(
            origin=tuple(float(v) for v in origin),  # type: ignore[arg-type,union-attr]
            normal=tuple(float(v) for v in raw_frame["normal"]),  # type: ignore[arg-type,union-attr]
            u_axis=tuple(float(v) for v in raw_frame["u_axis"]),  # type: ignore[arg-type,union-attr]
            extent=extent,
        )

    raw_op = dict(raw.get("operator") or {})  # type: ignore[arg-type]
    okind = raw_op.get("kind")
    if okind == "plane_sample":
        operator: object = pm.PlaneSample()
    elif okind == "slab_average":
        operator = pm.SlabAverage(thickness=float(raw_op["thickness_m"]))
    elif okind == "depth_projection":
        operator = pm.DepthProjection(
            reduction=cast(Any, str(raw_op.get("reduction", "mean_occupied"))),
            empty_policy=cast(Any, str(raw_op.get("empty_policy", "exclude_empty"))),
        )
    elif okind == "surface_projection":
        raw_b = dict(raw_op["boundary"])  # type: ignore[arg-type]
        boundary = pm.SurfaceBoundary(
            kind=cast(Any, str(raw_b["kind"])),
            region_id=str(raw_b["region_id"]) if raw_b.get("region_id") is not None else None,
            surface_id=str(raw_b["surface_id"]) if raw_b.get("surface_id") is not None else None,
        )
        operator = pm.SurfaceProjection(
            boundary=boundary,
            visibility_policy=cast(Any, str(raw_op.get("visibility_policy", "frontmost"))),
        )
    else:
        raise ValueError(f"unsupported planar operator kind {okind!r}")

    raw_mid = raw.get("id") if raw.get("id") is not None else raw.get("monitor_id")
    monitor_id = str(raw_mid).strip() if raw_mid is not None and str(raw_mid).strip() else None
    study.monitors.add_planar(
        monitor_id=monitor_id,
        name=str(raw.get("name") or monitor_id or "planar_monitor"),
        target=target,
        frame=frame,
        operator=operator,
    )


def _apply_execution_intent(study: Any, intent: Mapping[str, object]) -> None:
    if "interactive_session_requested" in intent:
        study.interactive(bool(intent["interactive_session_requested"]))
    if "wait_for_solve" in intent:
        study.wait_for_solve(bool(intent["wait_for_solve"]))


def _apply_solver(study: Any, source: Mapping[str, object]) -> bool:
    from fullmag.model.dynamics import AdaptiveTimestep
    from .domains.runtime_solver import _validate_adaptive_snapshot

    _validate_adaptive_snapshot(source.get("adaptive_timestep"))
    kwargs: dict[str, object] = {}
    integrator = source.get("integrator")
    if isinstance(integrator, str) and integrator.strip():
        kwargs["integrator"] = integrator.strip()
    for src_key, dst_key in (
        ("fixed_timestep", "fix_dt"),
        ("dt_initial", "dt_initial"),
        ("dt_min", "dt_min"),
        ("dt_max", "dt_max"),
        ("max_err", "max_err"),
        ("max_error", "max_error"),
        ("demag_interval_s", "demag_interval_s"),
        ("gamma", "gamma"),
        ("g", "g"),
    ):
        val = _finite_number(source.get(src_key))
        if val is not None:
            kwargs[dst_key] = val
    adaptive = source.get("adaptive_timestep")
    if isinstance(adaptive, Mapping) and adaptive:
        mode = adaptive.get("tolerance_mode")
        adapt_kw = normalize_adaptive_timestep_fields(
            adaptive, context="SceneDocument adaptive_timestep"
        )
        if mode == "max_error":
            max_err = adapt_kw.get("atol")
            if max_err is None:
                raise ValueError("SceneDocument adaptive_timestep max_error requires atol")
            kwargs["max_err"] = max_err
            for key in ("dt_initial", "dt_min", "dt_max"):
                num = adapt_kw.get(key)
                if num is not None:
                    kwargs[key] = num
        elif mode in {None, "advanced"}:
            if not adapt_kw:
                raise ValueError("SceneDocument adaptive_timestep is empty")
            kwargs["adaptive_timestep"] = AdaptiveTimestep(**adapt_kw)  # type: ignore[arg-type]
        else:
            raise ValueError(f"SceneDocument adaptive_timestep mode {mode!r} is unsupported")
    if kwargs:
        study.solver(**kwargs)
        return True
    return False


def _apply_fdm(
    study: Any,
    fdm_cfg: Mapping[str, object],
    *,
    object_names_by_id: Mapping[str, str],
    carries_fem_mesh_controls: bool = False,
) -> bool:
    from fullmag.model.discretization import FDMDemag, FDMGrid

    kwargs: dict[str, object] = {}
    default_cell = _vec3(fdm_cfg.get("default_cell") or fdm_cfg.get("cell_size_m"))
    if default_cell is not None:
        kwargs["default_cell"] = default_cell
    per_magnet = fdm_cfg.get("per_magnet") or fdm_cfg.get("per_object_grid")
    if isinstance(per_magnet, Mapping):
        grids: dict[str, FDMGrid] = {}
        for name, raw_grid in per_magnet.items():
            if isinstance(raw_grid, Mapping):
                cell = _vec3(raw_grid.get("cell"))
                if cell is not None:
                    resolved_name = object_names_by_id.get(str(name), str(name))
                    grids[resolved_name] = FDMGrid(cell=cell)
        if grids:
            kwargs["per_magnet"] = grids
    demag_cfg = fdm_cfg.get("demag")
    if isinstance(demag_cfg, Mapping):
        d_kwargs: dict[str, object] = {
            "strategy": demag_cfg.get("strategy", "auto"),
            "mode": demag_cfg.get("mode", "auto"),
            "explain": bool(demag_cfg.get("explain", True)),
        }
        if demag_cfg.get("fft_backend") is not None:
            d_kwargs["fft_backend"] = demag_cfg["fft_backend"]
        for key in ("common_cells", "common_cells_xy", "common_cell_size"):
            val = demag_cfg.get(key)
            if val is not None:
                if not isinstance(val, (list, tuple)):
                    raise ValueError(f"fdm.demag.{key} must be a vector when present")
                d_kwargs[key] = tuple(val)
        kwargs["demag"] = FDMDemag(**d_kwargs)  # type: ignore[arg-type]
    if fdm_cfg.get("boundary_correction") is not None:
        kwargs["boundary_correction"] = str(fdm_cfg["boundary_correction"])
    for key in ("boundary_phi_floor", "boundary_delta_min"):
        val = _finite_number(fdm_cfg.get(key))
        if val is not None:
            kwargs[key] = val

    supported_simple = {"default_cell", "cell_size_m", "per_magnet", "per_object_grid"}
    has_advanced = any(
        key not in supported_simple and fdm_cfg.get(key) not in (None, "", [], {})
        for key in fdm_cfg
    )
    if has_advanced:
        if kwargs:
            study.fdm(**kwargs)
            return True
        return False
    if default_cell is not None:
        if carries_fem_mesh_controls:
            study.cell(*default_cell)
        else:
            study.objects.mesh.defaults(cell_size=default_cell)
        return True
    return False


def _first_non_empty(
    mapping: Mapping[str, object],
    primary: str,
    fallback: str,
) -> object:
    val = mapping.get(primary)
    if val is not None and not (isinstance(val, str) and not val.strip()):
        return val
    return mapping.get(fallback)


def _parse_mesh_hmax(value: object) -> float | str | None:
    """Parse ``maximum_element_size``/``hmax`` from numeric or SceneDocument text form.

    Numeric strings such as ``"5e-09"`` (emitted by ``_export_geometry_mesh_entry``)
    are parsed to ``float`` before checking ``"auto"``, matching
    ``domains/mesh_workflow.py`` and ``world.py:_validate_mesh_control_values``.
    """
    num = _finite_number(value)
    if num is not None:
        return num
    if isinstance(value, str) and value.strip().lower() == "auto":
        return "auto"
    return None


def _extract_filtered_mesh_kwargs(
    raw_mesh: Mapping[str, object],
    *,
    source_root: Path,
    scope: str = "object",
) -> dict[str, object]:
    """Extract typed FEM mesh kwargs matching ``GeometryMeshHandle.configure`` or ``study.objects.mesh.defaults``.

    ``cell_size`` is intentionally excluded here because ``world.py`` forbids combining
    ``cell_size`` with FEM mesh controls; callers handle ``cell_size`` exclusively.
    """
    kwargs: dict[str, object] = {}

    hmax_val = _parse_mesh_hmax(
        _first_non_empty(raw_mesh, "maximum_element_size", "hmax")
    )
    if hmax_val is not None:
        kwargs["maximum_element_size"] = hmax_val

    hmin_num = _finite_number(
        _first_non_empty(raw_mesh, "minimum_element_size", "hmin")
    )
    if hmin_num is not None:
        kwargs["minimum_element_size"] = hmin_num

    order_val = _positive_int(raw_mesh.get("order"))
    if order_val is not None:
        kwargs["order"] = order_val

    raw_src = raw_mesh.get("source")
    if isinstance(raw_src, str) and raw_src.strip():
        src_p = Path(raw_src.strip())
        if not src_p.is_absolute():
            src_p = (source_root / src_p).resolve()
        kwargs["source"] = str(src_p)

    shared_str_keys = ("calibrate_for", "size_preset", "optimize")
    object_str_keys = (
        "mesh_strategy",
        "topology",
        "through_thickness_distribution",
        "sweep_face_meshing",
        "sweep_direction",
        "element_family",
        "transition_policy",
    )
    for str_key in (
        shared_str_keys + object_str_keys if scope == "object" else shared_str_keys
    ):
        val = raw_mesh.get(str_key)
        if isinstance(val, str) and val.strip():
            kwargs[str_key] = val.strip()

    shared_int_keys = (
        "algorithm_2d",
        "algorithm_3d",
        "optimize_iterations",
        "smoothing_steps",
        "size_from_curvature",
        "narrow_regions",
        "boundary_layer_count",
    )
    for int_key in shared_int_keys:
        parsed_int = _non_negative_int(raw_mesh.get(int_key))
        if parsed_int is not None:
            kwargs[int_key] = parsed_int
    if scope == "object":
        tte = _positive_int(raw_mesh.get("through_thickness_elements"))
        if tte is not None:
            kwargs["through_thickness_elements"] = tte

    shared_num_keys = (
        "size_factor",
        "curvature_factor",
        "narrow_region_resolution",
        "interface_thickness",
        "transition_growth",
        "boundary_layer_thickness",
        "boundary_layer_stretching",
    )
    object_num_keys = (
        "edge_thickness",
        "corner_extent",
        "through_thickness_element_ratio",
    )
    for num_key in (
        shared_num_keys + object_num_keys if scope == "object" else shared_num_keys
    ):
        num = _finite_number(raw_mesh.get(num_key))
        if num is not None:
            kwargs[num_key] = num

    alias_pairs: tuple[tuple[str, str], ...] = (
        ("maximum_element_growth_rate", "growth_rate"),
        ("interface_maximum_element_size", "interface_hmax"),
    )
    if scope == "object":
        alias_pairs += (
            ("edge_maximum_element_size", "edge_hmax"),
            ("corner_maximum_element_size", "corner_hmax"),
        )
    for dst_key, alias_key in alias_pairs:
        raw_v = _first_non_empty(raw_mesh, dst_key, alias_key)
        num = _finite_number(raw_v)
        if num is not None:
            kwargs[dst_key] = num

    trans_keys: tuple[str, ...] = ("transition_distance",)
    if scope == "object":
        trans_keys += ("edge_transition_distance", "corner_transition_distance")
    for trans_key in trans_keys:
        raw_t = raw_mesh.get(trans_key)
        t_num = _finite_number(raw_t)
        if t_num is not None:
            kwargs[trans_key] = t_num
        elif isinstance(raw_t, str) and raw_t.strip():
            kwargs[trans_key] = raw_t.strip()

    for list_key in (
        "boundary_layer_target_surface_tags",
        "boundary_layer_target_curve_tags",
        "boundary_layer_target_surface_selectors",
        "boundary_layer_target_curve_selectors",
    ):
        val = raw_mesh.get(list_key)
        if isinstance(val, list) and val:
            kwargs[list_key] = [int(t) for t in val] if list_key.endswith("_tags") else list(val)

    if scope == "defaults":
        periodic_ids = raw_mesh.get("periodic_pair_ids")
        if isinstance(periodic_ids, list):
            cleaned_ids = [
                str(item).strip()
                for item in periodic_ids
                if isinstance(item, str) and item.strip()
            ]
            if cleaned_ids:
                kwargs["periodic_pair_ids"] = cleaned_ids

    shared_bool_keys = ("compute_quality", "per_element_quality")
    object_bool_keys = ("through_thickness_symmetric", "exact_layer_count")
    for bool_key in (
        shared_bool_keys + object_bool_keys if scope == "object" else shared_bool_keys
    ):
        val = raw_mesh.get(bool_key)
        if isinstance(val, bool):
            kwargs[bool_key] = val

    return kwargs


def _extract_global_mesh_defaults_kwargs(
    raw_mesh: Mapping[str, object],
    *,
    source_root: Path,
) -> dict[str, object]:
    """Filter SceneDocument editor defaults and extract global ``study.objects.mesh.defaults`` kwargs."""
    from .domains.mesh_workflow import _omit_scene_mesh_editor_defaults

    mesh_wrapper: dict[str, object] = {"mesh": copy.deepcopy(dict(raw_mesh))}
    _omit_scene_mesh_editor_defaults(mesh_wrapper)
    sanitized = mesh_wrapper.get("mesh")
    if not isinstance(sanitized, Mapping):
        return {}
    return _extract_filtered_mesh_kwargs(
        sanitized,
        source_root=source_root,
        scope="defaults",
    )


def _apply_mesh_kwargs(
    target_mesh_callable: Any,
    raw_mesh: Mapping[str, object],
    *,
    source_root: Path = Path("."),
) -> bool:
    mesh_kwargs = _extract_global_mesh_defaults_kwargs(
        raw_mesh, source_root=source_root
    )
    if mesh_kwargs:
        target_mesh_callable(**mesh_kwargs)
        return True
    return False


def _apply_mesh_workflow(
    mesh_handle: Any,
    raw_mesh: Mapping[str, object],
    *,
    source_root: Path,
    has_pinned_domain_mesh: bool = False,
    is_pure_fdm: bool = False,
) -> bool:
    """Apply filtered per-object ``GeometryMeshHandle`` configuration, size fields, and operations."""
    from fullmag.meshing._curved_operations import CURVED_OPERATIONS, active_object_operations, normalize_operation
    from .domains.mesh_workflow import _omit_scene_mesh_editor_defaults

    sanitized_wrapper: dict[str, object] = {
        "geometries": [{"mesh": copy.deepcopy(dict(raw_mesh))}],
    }
    if has_pinned_domain_mesh:
        sanitized_wrapper["fem_domain_mesh"] = {}
    _omit_scene_mesh_editor_defaults(sanitized_wrapper)
    sanitized_mesh = sanitized_wrapper["geometries"][0]["mesh"]  # type: ignore[index]
    if not isinstance(sanitized_mesh, Mapping):
        return False

    fields = sanitized_mesh.get("size_fields") or []
    has_local = any(isinstance(f, Mapping) and f.get("kind") == "LocalRule" for f in fields)
    if has_local and (is_pure_fdm or sanitized_mesh.get("cell_size") is not None):
        raise ValueError("local mesh rules require FEM, local FDM refinement is unavailable")
    inherit = str(sanitized_mesh.get("mode")).strip().lower() == "inherit"
    operations = [] if inherit else active_object_operations(sanitized_mesh.get("operations"))
    if is_pure_fdm or sanitized_mesh.get("cell_size") is not None:
        if any(op.get("kind") in CURVED_OPERATIONS for op in operations):
            raise ValueError("curved mesh operations require FEM and cannot use cell_size")
    # Handle FDM cell_size exclusively; world.py forbids combining cell_size with FEM controls.
    cell = _vec3(sanitized_mesh.get("cell_size"))
    if cell is not None:
        mesh_handle(cell_size=cell)
        return True

    if is_pure_fdm:
        return False

    build_requested = bool(sanitized_mesh.get("build_requested", False))
    if inherit:
        # Inheritance applies to the background, independently of local fields.
        if not fields:
            if build_requested:
                mesh_handle.build()
            return build_requested
        sanitized_mesh = {"size_fields": fields}

    kwargs = _extract_filtered_mesh_kwargs(
        sanitized_mesh,
        source_root=source_root,
        scope="object",
    )

    applied = False
    if kwargs:
        mesh_handle(**kwargs)
        applied = True

    size_fields = sanitized_mesh.get("size_fields")
    if isinstance(size_fields, list):
        for sf in size_fields:
            if not isinstance(sf, Mapping):
                continue
            kind = sf.get("kind")
            params = sf.get("params")
            if isinstance(kind, str) and kind.strip() and isinstance(params, Mapping) and params:
                mesh_handle.size_field(kind.strip(), **dict(params))
                applied = True

    if operations:
        for op in operations:
            kind = str(op.get("kind") or "").strip().lower()
            params = dict(op.get("params") or {}) if isinstance(op.get("params"), Mapping) else {}
            if kind in CURVED_OPERATIONS:
                getattr(mesh_handle, kind)(**normalize_operation(kind, params))
                applied = True
            elif kind == "refine":
                mesh_handle.refine(steps=int(params.get("steps", 1)))
                applied = True
            elif kind == "smooth":
                mesh_handle.smooth(iterations=int(params.get("iterations", 1)))
                applied = True
            elif kind == "optimize":
                mesh_handle.optimize(
                    method=str(params["method"]) if params.get("method") is not None else None,
                    iterations=int(params.get("iterations", 1)),
                )
                applied = True

    if build_requested:
        mesh_handle.build()
        applied = True

    return applied


def _build_stage_autosave(raw: object) -> object | None:
    from fullmag.model.study import FieldAutosave, StageAutosave, TableAutosave
    from .domains.outputs_monitors import _requested_sampling_period_from_ir

    if not isinstance(raw, Mapping):
        return None
    table_obj: TableAutosave | None = None
    raw_table = raw.get("table")
    if isinstance(raw_table, Mapping):
        es = _positive_int(raw_table.get("every_steps"))
        sp = _requested_sampling_period_from_ir(dict(raw_table), "sample_period_s")
        t_kw: dict[str, object] = {}
        if es is not None:
            t_kw["every_steps"] = es
        elif sp is not None:
            t_kw["t_sampl"] = sp
        if isinstance(raw_table.get("quantities"), list):
            t_kw["quantities"] = list(raw_table["quantities"])
        if isinstance(raw_table.get("extra_quantities"), list) and raw_table["extra_quantities"]:
            t_kw["extra_quantities"] = list(raw_table["extra_quantities"])
        if isinstance(raw_table.get("expressions"), list) and raw_table["expressions"]:
            t_kw["expressions"] = list(raw_table["expressions"])
        if raw_table.get("table_id") not in (None, "default"):
            t_kw["table_id"] = str(raw_table["table_id"])
        table_obj = TableAutosave(**t_kw)  # type: ignore[arg-type]
    fields_list: list[FieldAutosave] = []
    for item in raw.get("fields") or []:  # type: ignore[union-attr]
        if not isinstance(item, Mapping):
            continue
        es = _positive_int(item.get("every_steps"))
        ev = _requested_sampling_period_from_ir(dict(item), "every_seconds")
        f_kw: dict[str, object] = {"quantity": str(item.get("quantity") or "m")}
        if es is not None:
            f_kw["every_steps"] = es
        elif ev is not None:
            f_kw["every"] = ev
        fields_list.append(FieldAutosave(**f_kw))  # type: ignore[arg-type]
    return StageAutosave(
        target=str(raw.get("target") or "main"),
        layout=str(raw.get("layout") or "continuous"),
        format=str(raw.get("format") or "zarr"),
        table=table_obj,
        fields=tuple(fields_list),
    )


def _relax_stage_kwargs_direct(
    stage: Mapping[str, object],
    *,
    solver: object,
) -> dict[str, object]:
    from fullmag.model.dynamics import AdaptiveTimestep, FieldRefreshPolicy

    kwargs: dict[str, object] = {}
    stage_id = stage.get("stage_id")
    if isinstance(stage_id, str) and stage_id.strip():
        kwargs["stage_id"] = stage_id.strip()
    algorithm = stage.get("algorithm") or stage.get("relax_algorithm")
    if isinstance(algorithm, str) and algorithm.strip():
        kwargs["algorithm"] = algorithm.strip()
    for key in ("torque_tolerance_apm", "torque_tolerance", "tol"):
        val = _finite_number(stage.get(key))
        if val is not None:
            kwargs["tolA"] = val
            break
    for key in ("energy_tolerance_j", "energy_tolerance"):
        val = _finite_number(stage.get(key))
        if val is not None:
            kwargs["energy_tolerance"] = val
            break
    max_steps = _positive_int(stage.get("max_steps"))
    if max_steps is not None:
        kwargs["max_steps"] = max_steps
    for key in ("max_relaxation_time_s", "max_physical_time_s", "max_pseudotime_s"):
        val = _finite_number(stage.get(key))
        if val is not None:
            kwargs["max_relaxation_time_s"] = val
            break
    relax_alpha = _finite_number(stage.get("relax_alpha"))
    if relax_alpha is not None:
        kwargs["relax_alpha"] = relax_alpha
    refresh = stage.get("field_refresh")
    if refresh is not None and (
        not isinstance(refresh, Mapping) or set(refresh) - {"demag_interval_s"}
    ):
        raise ValueError("Relax field_refresh supports only demag_interval_s")
    nested_iv = _finite_number(refresh.get("demag_interval_s")) if isinstance(refresh, Mapping) else None
    demag_iv = _finite_number(stage.get("demag_interval_s"))
    if nested_iv is not None and demag_iv is not None and nested_iv != demag_iv:
        raise ValueError("Relax demag_interval_s conflicts with field_refresh")
    if demag_iv is None:
        demag_iv = nested_iv
    if demag_iv is not None:
        kwargs["field_refresh"] = FieldRefreshPolicy(demag_interval_s=demag_iv)

    # Timestep policy: stage wins over study solver; only inherit global solver for llg_overdamped.
    solver_map = solver if isinstance(solver, Mapping) and _scene_relax_uses_llg(stage) else {}
    integrator = stage.get("integrator") or stage.get("solver")
    if isinstance(integrator, str) and integrator.strip() and integrator != "auto":
        kwargs["solver"] = integrator.strip()
    for source in (stage, solver_map):
        fixed = _finite_number(source.get("fixed_timestep"))
        if fixed is None:
            fixed = _finite_number(source.get("dt"))
        if fixed is not None:
            kwargs["dt"] = fixed
            break
        advanced = source.get("adaptive_timestep")
        if isinstance(advanced, Mapping):
            mode = advanced.get("tolerance_mode")
            numbers = normalize_adaptive_timestep_fields(
                advanced, context="SceneDocument relax adaptive_timestep"
            )
            if mode == "max_error" and "atol" in numbers:
                kwargs["max_err"] = numbers["atol"]
                for key in ("dt_initial", "dt_min", "dt_max"):
                    if key in numbers:
                        kwargs[key] = numbers[key]
                break
            if "atol" in numbers and "rtol" in numbers:
                kwargs["adaptive_timestep"] = AdaptiveTimestep(**numbers)  # type: ignore[arg-type]
                break
            continue
        max_err = _finite_number(source.get("max_err"))
        if max_err is None:
            max_err = _finite_number(source.get("max_error"))
        if max_err is not None:
            kwargs["max_err"] = max_err
            for key in ("dt_initial", "dt_min", "dt_max"):
                val = _finite_number(source.get(key))
                if val is not None:
                    kwargs[key] = val
            break

    relax_mech = _text(stage.get("mechanics"))
    if relax_mech:
        kwargs["mechanics"] = relax_mech
    relax_el_rtol = _finite_number(stage.get("elastic_rtol"))
    if relax_el_rtol is not None:
        kwargs["elastic_rtol"] = relax_el_rtol
    relax_mech_solver = _text(stage.get("mechanical_solver"))
    if relax_mech_solver and relax_mech_solver != "auto":
        kwargs["mechanical_solver"] = relax_mech_solver
    relax_mechanical_layout = _text(stage.get("mechanical_layout"))
    if relax_mechanical_layout:
        kwargs["mechanical_layout"] = relax_mechanical_layout
    relax_kin = _text(stage.get("kinematics"))
    if relax_kin:
        kwargs["kinematics"] = relax_kin
    relax_nmax = _positive_int(stage.get("newton_max_iterations"))
    if relax_nmax is not None:
        kwargs["newton_max_iterations"] = relax_nmax
    relax_nrtol = _finite_number(stage.get("newton_rtol"))
    if relax_nrtol is not None:
        kwargs["newton_rtol"] = relax_nrtol
    relax_natol = _finite_number(stage.get("newton_atol"))
    if relax_natol is not None:
        kwargs["newton_atol"] = relax_natol
    relax_lsteps = _positive_int(stage.get("load_steps"))
    if relax_lsteps is not None:
        kwargs["load_steps"] = relax_lsteps
    return kwargs


def _parse_k_path_object(raw: str) -> object | None:
    from fullmag.model.eigen import KPath, KPoint

    text = raw.strip()
    if not text:
        return None
    point_part, _, option_part = text.partition("|")
    points: list[KPoint] = []
    for item in point_part.split(";"):
        entry = item.strip()
        if not entry:
            continue
        label, sep, vec_text = entry.partition(":")
        if not sep:
            label = f"k{len(points)}"
            vec_text = entry
        components = [part.strip() for part in vec_text.split(",")]
        if len(components) != 3:
            return None
        try:
            vec = (float(components[0]), float(components[1]), float(components[2]))
        except ValueError:
            return None
        points.append(KPoint(label.strip() or f"k{len(points)}", vec))
    if len(points) < 2:
        return None
    samples: list[int] = []
    closed = False
    for option in option_part.split(";"):
        key, sep, opt_val = option.strip().partition("=")
        opt_key = key.strip().lower()
        if sep and opt_key in {"samples", "samples_per_segment"}:
            try:
                samples = [max(1, int(p.strip())) for p in opt_val.split(",") if p.strip()]
            except ValueError:
                return None
        elif sep and opt_key == "closed":
            lv = opt_val.strip().lower()
            if lv in {"1", "true", "yes"}:
                closed = True
            elif lv not in {"0", "false", "no"}:
                return None
    seg_count = len(points) if closed else len(points) - 1
    if not samples:
        samples = [41] * seg_count
    elif len(samples) == 1 and seg_count > 1:
        samples = samples * seg_count
    elif len(samples) != seg_count:
        return None
    return KPath(points=points, samples_per_segment=samples, closed=closed)


def _build_spin_wave_bc(raw: object) -> object:
    from fullmag.model.study import FloquetBC, PeriodicBC

    if isinstance(raw, str):
        return raw
    if isinstance(raw, Mapping):
        kind = raw.get("kind")
        pair_ids = raw.get("pair_ids")
        if kind == "periodic" and isinstance(pair_ids, list):
            return PeriodicBC(pair_ids=list(pair_ids))
        if kind == "floquet" and isinstance(pair_ids, list):
            phase_conv = raw.get("phase_convention")
            if phase_conv is not None:
                return FloquetBC(pair_ids=list(pair_ids), phase_convention=str(phase_conv))
            return FloquetBC(pair_ids=list(pair_ids))
        return dict(raw)
    return "free"


def _build_hysteresis_kwargs(stage: Mapping[str, object]) -> dict[str, object]:
    from fullmag.model import study as st

    kwargs: dict[str, object] = {}
    for key in ("field_min_mT", "field_max_mT", "field_step_mT"):
        raw_val = stage.get(key)
        if isinstance(raw_val, str) and raw_val.strip().lower() == "auto":
            kwargs[key] = "auto"
            continue
        val = _finite_number(raw_val)
        if val is not None:
            kwargs[key] = val
    fv = _float_sequence(stage.get("field_values_mT"))
    if fv:
        kwargs["field_values_mT"] = list(fv)
    direction = _float_sequence(stage.get("direction"), count=3)
    if direction is not None:
        kwargs["direction"] = direction
    for key, default in (
        ("measurement_axis", "field_axis"),
        ("initial_protocol", "positive_saturation"),
        ("initial_state_ref", None),
        ("branch_mode", "major_loop"),
    ):
        val = stage.get(key, default)
        if val not in (None, ""):
            if key == "measurement_axis" and isinstance(val, Mapping):
                mkind = val.get("kind")
                if mkind == "custom":
                    kwargs["measurement_axis"] = st.MeasurementAxis.custom(tuple(float(c) for c in val["vector"]))  # type: ignore[union-attr]
                elif isinstance(mkind, str) and hasattr(st.MeasurementAxis, mkind):
                    kwargs["measurement_axis"] = getattr(st.MeasurementAxis, mkind)()
                else:
                    kwargs["measurement_axis"] = val
            else:
                kwargs[key] = val

    def _build_orientation(raw_o: Mapping[str, object]) -> st.FieldOrientation:
        okind = raw_o.get("kind")
        if okind == "preset":
            return st.FieldOrientation.preset(str(raw_o["preset_name"]))
        if okind == "sample":
            theta_val = raw_o.get("theta_deg", raw_o.get("theta"))
            phi_val = raw_o.get("phi_deg", raw_o.get("phi"))
            return st.FieldOrientation.sample(
                theta_deg=float(theta_val),  # type: ignore[arg-type]
                phi_deg=float(phi_val),  # type: ignore[arg-type]
            )
        if okind in ("global", "global_vector"):
            return st.FieldOrientation.global_vector(
                tuple(float(c) for c in raw_o["vector"])  # type: ignore[arg-type,union-attr]
            )
        return st.FieldOrientation(**dict(raw_o))  # type: ignore[arg-type]

    if isinstance(stage.get("orientation"), Mapping):
        kwargs["orientation"] = _build_orientation(cast(Mapping[str, object], stage["orientation"]))
    if isinstance(stage.get("angular_family"), Mapping):
        af = cast(Mapping[str, object], stage["angular_family"])
        variants = []
        for v in af.get("variants") or []:  # type: ignore[union-attr]
            if isinstance(v, Mapping):
                vm = v.get("measurement_axis")
                v_ma: object = vm
                if isinstance(vm, Mapping):
                    v_ma = (
                        st.MeasurementAxis.custom(tuple(float(c) for c in vm["vector"]))  # type: ignore[union-attr]
                        if vm.get("kind") == "custom"
                        else getattr(st.MeasurementAxis, str(vm["kind"]))()
                    )
                variants.append(
                    st.HysteresisAngularVariant(
                        variant_id=str(v["variant_id"]),
                        orientation=_build_orientation(cast(Mapping[str, object], v["orientation"])),
                        label=str(v["label"]) if v.get("label") is not None else None,
                        measurement_axis=cast(Any, v_ma),
                    )
                )
        kwargs["angular_family"] = st.HysteresisAngularFamily(
            variants=tuple(variants),
            family_id=str(af["family_id"]) if af.get("family_id") is not None else None,
            label=str(af["label"]) if af.get("label") is not None else None,
        )
    if isinstance(stage.get("saturation"), Mapping):
        kwargs["saturation"] = st.SaturationProbe(**dict(stage["saturation"]))  # type: ignore[arg-type]
    if isinstance(stage.get("storage"), Mapping):
        kwargs["storage"] = st.HysteresisStorage(**dict(stage["storage"]))  # type: ignore[arg-type]
    if isinstance(stage.get("field_schedule"), Mapping):
        fs = cast(Mapping[str, object], stage["field_schedule"])
        segs = tuple(
            st.FieldSegment(**dict(s))  # type: ignore[arg-type]
            for s in (fs.get("segments") or [])  # type: ignore[union-attr]
            if isinstance(s, Mapping)
        )
        kwargs["field_schedule"] = st.PiecewiseFieldSchedule(segments=segs)
    if isinstance(stage.get("schedule_refinements"), list) and stage["schedule_refinements"]:
        kwargs["schedule_refinements"] = tuple(
            st.FieldWindow(**dict(w))
            for w in stage["schedule_refinements"]
            if isinstance(w, Mapping)
        )
    if isinstance(stage.get("adaptive_refinement"), Mapping):
        kwargs["adaptive_refinement"] = st.AdaptiveRefinement(**{k: v for k, v in stage["adaptive_refinement"].items() if k != "kind"})  # type: ignore[arg-type]
    if isinstance(stage.get("auto_field_schedule"), Mapping):
        kwargs["auto_field_schedule"] = st.AutoFieldSchedule(**{k: v for k, v in stage["auto_field_schedule"].items() if k != "kind"})  # type: ignore[arg-type]
    if isinstance(stage.get("minor_loops"), list) and stage["minor_loops"]:
        kwargs["minor_loops"] = tuple(
            st.MinorLoop(**dict(ml))
            for ml in stage["minor_loops"]
            if isinstance(ml, Mapping)
        )
    if isinstance(stage.get("settle_pipeline"), Mapping):
        sp = cast(Mapping[str, object], stage["settle_pipeline"])

        def _build_step(step: Mapping[str, object]) -> st.SettleStep:
            sk = step.get("kind")
            editor_only_keys = {"kind", "step_id", "branch_id", "_rowId"}
            if sk == "relax":
                allowed = {
                    "method", "alpha", "torque_tolerance", "max_steps",
                    "applies_to", "stop_criteria", "timestep_s",
                    "max_pseudotime_s", "max_physical_time_s",
                    "on_non_convergence", "retry_timestep_scale", "retry_max_attempts",
                }
                body = {k: v for k, v in step.items() if k in allowed and v is not None}
                return st.RelaxStep(**body)  # type: ignore[arg-type]
            if sk == "minimize":
                allowed = {
                    "method", "torque_tolerance", "energy_tolerance", "max_steps",
                    "applies_to", "stop_criteria", "timestep_s",
                    "max_pseudotime_s", "max_physical_time_s",
                    "on_non_convergence", "retry_timestep_scale", "retry_max_attempts",
                }
                body = {k: v for k, v in step.items() if k in allowed and v is not None}
                return st.MinimizeStep(**body)  # type: ignore[arg-type]
            if sk in ("dynamics", "dynamics_settle"):
                allowed = {
                    "method", "damping", "max_steps",
                    "applies_to", "stop_criteria", "timestep_s",
                    "max_pseudotime_s", "max_physical_time_s",
                    "on_non_convergence", "retry_timestep_scale", "retry_max_attempts",
                }
                body = {k: v for k, v in step.items() if k in allowed and v is not None}
                if "damping" not in body and step.get("alpha") is not None:
                    body["damping"] = step["alpha"]
                return st.DynamicsSettleStep(**body)  # type: ignore[arg-type]
            unknown_keys = [k for k in step.keys() if k not in editor_only_keys]
            raise ValueError(f"Unsupported settle step kind {sk!r} (keys={unknown_keys})")

        if sp.get("kind") == "tree" or "branches" in sp:
            raw_default = sp.get("default")
            if isinstance(raw_default, Mapping) and "steps" in raw_default and "kind" not in raw_default:
                default_list = [s for s in (raw_default.get("steps") or []) if isinstance(s, Mapping)]
                if not default_list:
                    raise ValueError("SettleTree requires a default settle step")
                default_step = _build_step(default_list[0])
            elif isinstance(raw_default, Mapping):
                default_step = _build_step(raw_default)
            else:
                raise ValueError("SettleTree requires a default settle step")
            branches_out: list[st.SettleBranch] = []
            for b in (sp.get("branches") or []):  # type: ignore[union-attr]
                if not isinstance(b, Mapping):
                    continue
                raw_run = b.get("run")
                if isinstance(raw_run, Mapping) and "steps" in raw_run and "kind" not in raw_run:
                    run_list = [s for s in (raw_run.get("steps") or []) if isinstance(s, Mapping)]
                    if not run_list:
                        raise ValueError("SettleBranch requires a run settle step")
                    run_step = _build_step(run_list[0])
                elif isinstance(raw_run, Mapping):
                    run_step = _build_step(raw_run)
                else:
                    raise ValueError("SettleBranch requires a run settle step")
                branches_out.append(st.SettleBranch(when=str(b["when"]), run=run_step))
            kwargs["settle_pipeline"] = st.SettleTree(
                default=default_step,
                branches=tuple(branches_out),
            )
        else:
            steps = tuple(
                _build_step(s) for s in (sp.get("steps") or []) if isinstance(s, Mapping)  # type: ignore[union-attr]
            )
            kwargs["settle_pipeline"] = st.SettlePipeline(steps=steps)
    if stage.get("record_electrical") is True:
        kwargs["record_electrical"] = True
    if stage.get("per_layer_magnetization") is True:
        kwargs["per_layer_magnetization"] = True
    if stage.get("dc_bias_current") is not None:
        dc_bias = _finite_number(stage.get("dc_bias_current"))
        if dc_bias is not None and dc_bias != 0.0:
            kwargs["dc_bias_current"] = dc_bias
    if stage.get("circuit_id") not in (None, ""):
        kwargs["circuit_id"] = str(stage["circuit_id"])
    bias_field = stage.get("bias_field_mT")
    if isinstance(bias_field, Sequence) and not isinstance(bias_field, (str, bytes)):
        kwargs["bias_field_mT"] = tuple(float(component) for component in bias_field)
    raw_supervisor = stage.get("supervisor")
    if isinstance(raw_supervisor, st.HysteresisSupervisor):
        kwargs["supervisor"] = raw_supervisor
    elif isinstance(raw_supervisor, (str, Mapping)):
        kwargs["supervisor"] = st.HysteresisSupervisor.from_ir(raw_supervisor)
    return kwargs


def _pbc_kwargs_from_value(raw_pbc: object) -> dict[str, object] | None:
    """Extract canonical ``study.pbc(**kwargs)`` from either ``FdmPbc`` or a PBC mapping."""
    pbc_scene = scene_pbc_from_ir(raw_pbc)
    if pbc_scene is None:
        return None
    if isinstance(pbc_scene, Mapping):
        raw_axes = pbc_scene.get("axes") or ("open", "open", "open")
        axes_tuple = tuple(axis is True or axis == "periodic" for axis in raw_axes)  # type: ignore[union-attr]
        demag = str(pbc_scene.get("demag") or "open")
        image_counts = pbc_scene.get("image_counts")
    else:
        raw_axes = getattr(pbc_scene, "axes", None)
        if not isinstance(raw_axes, Sequence) or len(raw_axes) != 3:
            raise ValueError("Invalid PBC axes specification")
        axes_tuple = tuple(axis is True or axis == "periodic" for axis in raw_axes)
        demag = str(getattr(pbc_scene, "demag", None) or "open")
        image_counts = getattr(pbc_scene, "image_counts", None)
    pbc_kw: dict[str, object] = {
        "x": bool(axes_tuple[0]),
        "y": bool(axes_tuple[1]),
        "z": bool(axes_tuple[2]),
        "demag": demag,
    }
    if image_counts is not None:
        pbc_kw["images"] = tuple(int(c) for c in image_counts)  # type: ignore[union-attr]
    return pbc_kw


def _resolve_selection_refs_in_selector(
    selector: object,
    selections_by_id: Mapping[str, Mapping[str, object]],
    *,
    _seen: frozenset[str] = frozenset(),
) -> object:
    """Inline ``{"kind": "ref", "selection_id": ...}`` expressions using named selection definitions."""
    if not isinstance(selector, Mapping):
        return copy.deepcopy(selector)
    kind = selector.get("kind")
    if kind == "ref":
        sel_id = str(selector.get("selection_id") or "")
        if sel_id and sel_id in selections_by_id and sel_id not in _seen:
            return _resolve_selection_refs_in_selector(
                selections_by_id[sel_id],
                selections_by_id,
                _seen=_seen | {sel_id},
            )
        return copy.deepcopy(dict(selector))
    resolved = copy.deepcopy(dict(selector))
    if isinstance(resolved.get("expression"), Mapping):
        resolved["expression"] = _resolve_selection_refs_in_selector(
            resolved["expression"], selections_by_id, _seen=_seen
        )
    if isinstance(resolved.get("expressions"), list):
        resolved["expressions"] = [
            _resolve_selection_refs_in_selector(item, selections_by_id, _seen=_seen)
            for item in resolved["expressions"]
        ]
    return resolved


def _constraint_stage_ids(entry: Mapping[str, object]) -> list[str] | None:
    """Return explicit stage_ids list for a serialized FrozenSpins entry, or None for all_stages."""
    raw_ids = entry.get("stage_ids")
    if isinstance(raw_ids, Sequence) and not isinstance(raw_ids, (str, bytes)) and raw_ids:
        return [str(sid) for sid in raw_ids]
    activation = entry.get("activation")
    if isinstance(activation, Mapping) and activation.get("kind") == "stage_ids":
        act_ids = activation.get("stage_ids")
        if isinstance(act_ids, Sequence) and not isinstance(act_ids, (str, bytes)) and act_ids:
            return [str(sid) for sid in act_ids]
    return None


def _build_stage_frozen_spins(
    entry: Mapping[str, object],
    *,
    selections_by_id: Mapping[str, Mapping[str, object]],
    strip_stage_ids: bool = True,
) -> object:
    """Materialize a ``FrozenSpins`` instance from IR, optionally resetting activation for per-stage merge."""
    from fullmag.model.constraints import FrozenSpins

    payload = copy.deepcopy(dict(entry))
    if isinstance(payload.get("selector"), Mapping) and selections_by_id:
        payload["selector"] = _resolve_selection_refs_in_selector(
            payload["selector"], selections_by_id
        )
    if strip_stage_ids:
        payload.pop("stage_ids", None)
        payload["activation"] = {"kind": "all_stages"}
    return FrozenSpins.from_ir(payload)


def _build_mtj_surface_selector(raw: Mapping[str, object]) -> Any:
    from fullmag.model.mtj import SurfaceSelector

    kind = str(raw.get("kind") or "").strip().lower()
    if kind == "box_face":
        return SurfaceSelector(kind="box_face", object_id=str(raw["object_id"]), face=str(raw["face"]))
    if kind == "axial_cap":
        return SurfaceSelector(kind="axial_cap", object_id=str(raw["object_id"]), cap=str(raw["cap"]))
    if kind == "interface_marker":
        normal = tuple(float(c) for c in (raw.get("normal") or (0.0, 0.0, 1.0)))  # type: ignore[union-attr]
        return SurfaceSelector(
            kind="interface_marker",
            marker_name=str(raw["marker_name"]),
            minus_object_id=str(raw["minus_object_id"]),
            plus_object_id=str(raw["plus_object_id"]),
            normal=(normal[0], normal[1], normal[2]),
        )
    if kind == "multilayer_face_pair":
        return SurfaceSelector(
            kind="multilayer_face_pair",
            lower_object_id=str(raw["lower_object_id"]),
            upper_object_id=str(raw["upper_object_id"]),
            axis=str(raw["axis"]),
        )
    raise ValueError(f"unsupported MTJ surface_selector kind {kind!r}")


def _apply_mtj_builder_collections(study: Any, builder: Mapping[str, object]) -> None:
    from fullmag.model.circuit import ExternalCircuit
    from fullmag.model.mtj import (
        ExchangeBiasInterface,
        InterfacialAnisotropy,
        TunnelBarrierInterface,
    )

    for raw in builder.get("tunnel_barriers") or []:
        if not isinstance(raw, Mapping):
            continue
        sel = _build_mtj_surface_selector(_normalize_mapping(raw.get("surface_selector")))
        if sel.kind == "interface_marker":
            ref_side, free_side = str(sel.minus_object_id), str(sel.plus_object_id)
        elif sel.kind == "multilayer_face_pair":
            ref_side, free_side = str(sel.lower_object_id), str(sel.upper_object_id)
        else:
            ref_side = free_side = str(sel.object_id)
        tb_kw: dict[str, object] = {
            "reference_side": ref_side,
            "free_side": free_side,
            "surface_selector": sel,
            "bdr_c1_p": float(raw.get("bdr_c1_p", 0.0)),
            "bdr_c2_p": float(raw.get("bdr_c2_p", 0.0)),
            "bdr_c1_ap": float(raw.get("bdr_c1_ap", 0.0)),
            "bdr_c2_ap": float(raw.get("bdr_c2_ap", 0.0)),
            "torkance_dl_a1": float(raw.get("torkance_dl_a1", 0.0)),
            "torkance_dl_a2": float(raw.get("torkance_dl_a2", 0.0)),
            "torkance_fl_b0": float(raw.get("torkance_fl_b0", 0.0)),
            "torkance_fl_b1": float(raw.get("torkance_fl_b1", 0.0)),
            "torkance_fl_b2": float(raw.get("torkance_fl_b2", 0.0)),
            "v_breakdown": float(raw.get("v_breakdown", 1.5)),
            "breakdown_policy": str(raw.get("breakdown_policy") or "abort_stage"),
            "refresh_mode": str(raw.get("refresh_mode") or "per_rk_stage"),
            "barrier_formulation": str(raw.get("barrier_formulation") or "broken_h1_robin"),
            "reaction_on_reference": bool(raw.get("reaction_on_reference", True)),
            "enabled": bool(raw.get("enabled", True)),
        }
        if raw.get("ra_p") is not None:
            tb_kw["ra_p"] = float(raw["ra_p"])
            tb_kw["tmr_0"] = float(raw.get("tmr_0", 0.0))
        else:
            tb_kw["g_p"] = float(raw["g_p"])
            tb_kw["g_ap"] = float(raw["g_ap"])
        for opt_float in ("v_half", "refresh_epsilon_m", "barrier_thickness_m"):
            if raw.get(opt_float) is not None:
                tb_kw[opt_float] = float(raw[opt_float])
        if raw.get("id") is not None:
            tb_kw["id"] = str(raw["id"])
        study.add(TunnelBarrierInterface(**tb_kw))  # type: ignore[arg-type]

    for raw in builder.get("exchange_bias_interfaces") or []:
        if not isinstance(raw, Mapping):
            continue
        sel = _build_mtj_surface_selector(_normalize_mapping(raw.get("surface_selector")))
        target_id = (
            str(sel.object_id)
            if sel.kind in {"box_face", "axial_cap"}
            else str(sel.minus_object_id if sel.kind == "interface_marker" else sel.lower_object_id)
        )
        eb_kw: dict[str, object] = {
            "target": target_id,
            "J_eb": float(raw["J_eb"]),
            "direction": tuple(float(c) for c in (raw.get("direction") or (0.0, 1.0, 0.0))),  # type: ignore[union-attr]
            "K_rot": float(raw.get("K_rot", 0.0)),
            "surface_selector": sel,
            "af_model": str(raw.get("af_model") or "static_unidirectional"),
            "enabled": bool(raw.get("enabled", True)),
        }
        for opt_float in ("af_thickness_m", "af_anisotropy_Jpm3", "af_grain_size_m"):
            if raw.get(opt_float) is not None:
                eb_kw[opt_float] = float(raw[opt_float])
        if raw.get("af_seed") is not None:
            eb_kw["af_seed"] = int(raw["af_seed"])
        if raw.get("id") is not None:
            eb_kw["id"] = str(raw["id"])
        study.add(ExchangeBiasInterface(**eb_kw))  # type: ignore[arg-type]

    for raw in builder.get("interfacial_anisotropies") or []:
        if not isinstance(raw, Mapping):
            continue
        sel = _build_mtj_surface_selector(_normalize_mapping(raw.get("surface_selector")))
        target_id = (
            str(sel.object_id)
            if sel.kind in {"box_face", "axial_cap"}
            else str(sel.minus_object_id if sel.kind == "interface_marker" else sel.lower_object_id)
        )
        ipma_kw: dict[str, object] = {
            "target": target_id,
            "K_s": float(raw["K_s"]),
            "normal": tuple(float(c) for c in (raw.get("normal") or (0.0, 0.0, 1.0))),  # type: ignore[union-attr]
            "surface_selector": sel,
            "vcma_xi": float(raw.get("vcma_xi", 0.0)),
            "enabled": bool(raw.get("enabled", True)),
        }
        if raw.get("barrier_thickness") is not None:
            ipma_kw["barrier_thickness"] = float(raw["barrier_thickness"])
        if raw.get("tunnel_barrier_id") is not None:
            ipma_kw["tunnel_barrier_id"] = str(raw["tunnel_barrier_id"])
        if raw.get("id") is not None:
            ipma_kw["id"] = str(raw["id"])
        study.add(InterfacialAnisotropy(**ipma_kw))  # type: ignore[arg-type]

    for raw in builder.get("external_circuits") or []:
        if not isinstance(raw, Mapping):
            continue
        bid = raw.get("tunnel_barrier_id")
        circ_kw: dict[str, object] = {
            "topology": str(raw["topology"]),
            "tunnel_barrier_id": str(bid) if isinstance(bid, str) and bid.strip() else None,
            "top_terminal_id": str(raw.get("top_terminal_id") or "top"),
            "bottom_terminal_id": str(raw.get("bottom_terminal_id") or "bottom"),
            "z0": float(raw.get("z0", 50.0)),
            "r_series": float(raw.get("r_series", 0.0)),
            "c_pad": float(raw.get("c_pad", 0.0)),
            "l_field_line": float(raw.get("l_field_line", 0.0)),
            "rf_phase_rad": float(raw.get("rf_phase_rad", 0.0)),
            "enabled": bool(raw.get("enabled", True)),
        }
        for opt_float in ("r_shunt", "bias_tee_c", "bias_tee_l", "r_load", "rf_power_dbm", "rf_frequency_hz"):
            if raw.get(opt_float) is not None:
                circ_kw[opt_float] = float(raw[opt_float])
        if raw.get("dc_bias_voltage") is not None:
            circ_kw["dc_bias_voltage"] = float(raw["dc_bias_voltage"])
            circ_kw["dc_bias_current"] = 0.0
        else:
            circ_kw["dc_bias_current"] = float(raw.get("dc_bias_current", 0.0))
        if raw.get("dc_envelope") is not None:
            circ_kw["dc_envelope"] = copy.deepcopy(raw["dc_envelope"])
        if raw.get("field_line_drive") is not None:
            circ_kw["field_line_drive"] = copy.deepcopy(raw["field_line_drive"])
        if raw.get("id") is not None:
            circ_kw["id"] = str(raw["id"])
        study.add(ExternalCircuit(**circ_kw))  # type: ignore[arg-type]


def _ensure_scene_texture_monitor(study: Any, monitor: Any) -> None:
    # Stage sampling and the scene inventory may both declare the same monitor.
    # Preserve a single registration and reject inconsistent duplicate definitions.
    for existing in study.monitors.texture_items():
        if existing.id == monitor.id:
            if existing.to_ir() != monitor.to_ir():
                raise ValueError(f"conflicting texture monitor definitions for {monitor.id!r}")
            return
    study.monitors.add_textures(
        monitor_id=monitor.monitor_id,
        name=monitor.name,
        stage_id=monitor.stage_id,
        object_id=monitor.object_id,
        support=monitor.support,
        every_s=monitor.every_s,
        storage=monitor.storage,
        config=monitor.config,
        analysis_device=monitor.analysis_device,
    )


def _apply_scene_stage_sampling(
    study: Any,
    sampling: object,
    *,
    handles_by_name: Mapping[str, Any],
    stage_kind: str,
) -> None:
    """Apply stage-local outputs and table policy before a captured stage is added."""
    if sampling is None:
        return
    from .domains.outputs_monitors import (
        _reject_unrendered_scene_nested_fields,
        _requested_sampling_period_from_ir,
    )

    if not isinstance(sampling, Mapping):
        raise ValueError(f"SceneDocument {stage_kind} sampling must be an object")
    _reject_unrendered_scene_nested_fields(
        sampling,
        context=f"{stage_kind}_sampling",
        rendered_fields={"outputs", "table_autosave"},
    )
    study.clear_outputs()
    raw_outputs = sampling.get("outputs", [])
    if not isinstance(raw_outputs, list):
        raise ValueError(f"SceneDocument {stage_kind} sampling outputs must be a list")
    for output in raw_outputs:
        if not isinstance(output, Mapping):
            raise ValueError(f"SceneDocument {stage_kind} sampling outputs must contain objects")
        output_kind = output.get("kind")
        allowed_fields = {
            "kind",
            "name",
            "every_seconds",
            "sample_period_policy",
            "resolved_sample_period_s",
            "requested_policy",
        }
        if output_kind == "snapshot":
            allowed_fields = {"kind", "field", "component", "layer", "every_seconds"}
        elif output_kind == "texture_monitor":
            allowed_fields = {
                "kind", "monitor_id", "name", "stage_id", "object_id", "support",
                "every_s", "storage_policy", "texture_family", "analysis_device", "config",
            }
        _reject_unrendered_scene_nested_fields(
            output,
            context=f"{stage_kind}_sampling_output",
            rendered_fields=allowed_fields,
        )
        every = _requested_sampling_period_from_ir(dict(output), "every_seconds")
        if output_kind == "texture_monitor":
            from fullmag.model.texture_monitor import TextureMonitor

            monitor = TextureMonitor.from_ir(output)
            _ensure_scene_texture_monitor(study, monitor)
            continue
        if every is None:
            raise ValueError(f"SceneDocument {stage_kind} sampling output requires cadence")
        if output_kind in {
            "field",
            "field_auto",
            "field_resolved_auto",
            "scalar",
            "scalar_auto",
            "scalar_resolved_auto",
        }:
            name = _text(output.get("name"))
            if not name:
                raise ValueError(f"SceneDocument {stage_kind} sampling output requires name")
            study.save(name, every=every)
        elif output_kind == "snapshot":
            field = _text(output.get("field")) or "m"
            component = _text(output.get("component"))
            quantity = f"{field}_{component}" if component else field
            layer = output.get("layer")
            if layer is not None:
                if str(layer) not in handles_by_name:
                    raise ValueError(f"SceneDocument {stage_kind} snapshot references an unknown layer")
                study.snapshot(handles_by_name[str(layer)], quantity, every=every)
            else:
                study.snapshot(quantity, every=every)
        else:
            raise ValueError(
                f"SceneDocument {stage_kind} sampling output kind {output_kind!r} is unsupported"
            )

    raw_table = sampling.get("table_autosave")
    if raw_table is None:
        study.tableautosave(enabled=False)
        return
    if not isinstance(raw_table, Mapping):
        raise ValueError(f"SceneDocument {stage_kind} table_autosave must be an object")
    _reject_unrendered_scene_nested_fields(
        raw_table,
        context=f"{stage_kind}_table_autosave",
        rendered_fields={
            "kind",
            "table_id",
            "every_steps",
            "quantities",
            "expressions",
            "sample_period_s",
            "sample_period_policy",
            "resolved_sample_period_s",
            "requested_policy",
        },
    )
    if "every_steps" in raw_table and (
        type(raw_table["every_steps"]) is not int or raw_table["every_steps"] <= 0
    ):
        raise ValueError(
            f"SceneDocument {stage_kind} table_autosave requires positive every_steps"
        )
    for key in ("quantities", "expressions"):
        if key in raw_table and not isinstance(raw_table[key], list):
            raise ValueError(f"SceneDocument {stage_kind} table_autosave {key} must be a list")
    if "table_id" in raw_table and (
        not isinstance(raw_table["table_id"], str) or not raw_table["table_id"].strip()
    ):
        raise ValueError(f"SceneDocument {stage_kind} table_autosave table_id must be a nonempty string")
    table_kwargs: dict[str, object] = {}
    if isinstance(raw_table.get("quantities"), list):
        table_kwargs["quantities"] = list(raw_table["quantities"])
    if raw_table.get("table_id") not in (None, "default"):
        table_kwargs["table_id"] = str(raw_table["table_id"])
    every_steps = _positive_int(raw_table.get("every_steps"))
    period = _requested_sampling_period_from_ir(dict(raw_table), "sample_period_s")
    if every_steps is not None:
        study.tableautosave(every_steps=every_steps, **table_kwargs)
    elif period is not None:
        study.tableautosave(period, **table_kwargs)
    else:
        raise ValueError(
            f"SceneDocument {stage_kind} table_autosave requires a supported kind and cadence"
        )
    if isinstance(raw_table.get("expressions"), list):
        for expression in raw_table["expressions"]:
            study.tableadd(str(expression))


def _apply_stage(
    study: Any,
    stage: Mapping[str, object],
    *,
    index: int,
    solver: object,
    handles_by_name: Mapping[str, Any],
    handles_by_id: Mapping[str, Any],
    source_root: Path,
    source_preparation_assets: Mapping[str, object] | None,
    stage_constraints: Sequence[object] = (),
) -> None:
    import fullmag.world as world
    from fullmag.model.mechanics import EquilibriumMechanicalState
    from fullmag.model.study import FiniteKResponseAnalysis
    from .domains.outputs_monitors import (
        _reject_unrendered_scene_nested_fields,
        _requested_sampling_period_from_ir,
    )
    from .domains.stages import (
        _reject_unrendered_scene_stage_fields,
        _run_spin_wave_response,
        _validate_orbit_regime_fields,
        _without_default_hysteresis_sampling,
    )

    stage = normalize_stage_mechanics_fields(stage)
    kind = str(stage.get("kind") or "relax").strip().lower()
    stage_id_value = stage.get("stage_id")
    stage_id = (
        stage_id_value.strip()
        if isinstance(stage_id_value, str) and stage_id_value.strip()
        else None
    )
    stage_id_kw: dict[str, object] = {"stage_id": stage_id} if stage_id is not None else {}

    if kind == "antenna_field_solve":
        _reject_unrendered_scene_stage_fields(
            stage, kind=kind, rendered_fields={"definition", "port_mode_ids"}
        )
        definition = cast(Mapping[str, object], stage["definition"])
        study.stages.add_antenna_field_solve(
            id=str(definition["id"]),
            definition=_build_antenna_field_solve_stage(
                definition, source_preparation_assets=source_preparation_assets
            ),
        )
        return
    if kind == "antenna_source_spectrum":
        _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"request"})
        study.add_antenna_spectrum_request(
            request=_build_antenna_spectrum_request(cast(Mapping[str, object], stage["request"]))
        )
        return
    if kind == "add_solved_antenna_drive":
        _reject_unrendered_scene_stage_fields(
            stage, kind=kind, rendered_fields={"drive", "projection"}
        )
        study.add_solved_antenna_drive(
            drive=_build_solved_antenna_drive(cast(Mapping[str, object], stage["drive"])),
            projection=_build_antenna_projection(cast(Mapping[str, object], stage["projection"])),
        )
        return

    if kind == "relax":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "until_seconds", "algorithm", "relax_algorithm", "torque_tolerance",
                "torque_tolerance_apm", "tol", "energy_tolerance", "energy_tolerance_j",
                "max_steps", "max_relaxation_time_s", "max_pseudotime_s",
                "max_physical_time_s", "relax_alpha", "integrator", "solver",
                "fixed_timestep", "dt", "adaptive_timestep", "dt_initial", "dt_min",
                "dt_max", "max_err", "max_error", "demag_interval_s", "field_refresh",
                "gamma", "g", "autosave", "table_autosave", "mechanics",
                "elastic_rtol", "mechanical_solver", "mechanical_layout", "kinematics",
                "newton_max_iterations", "newton_rtol", "newton_atol", "load_steps",
                "constraints",
            },
        )
        kwargs = _relax_stage_kwargs_direct(stage, solver=solver)
        if stage_id is not None:
            kwargs["stage_id"] = stage_id
        if stage_constraints:
            kwargs["constraints"] = list(stage_constraints)
        relax_handle = study.stages.add_relax(**kwargs)
        raw_tbl = stage.get("table_autosave")
        if raw_tbl is not None:
            if not isinstance(raw_tbl, Mapping):
                raise ValueError(f"SceneDocument stages[{index}] {kind} table_autosave must be an object")
            _reject_unrendered_scene_nested_fields(
                raw_tbl,
                context=f"{kind}.table_autosave",
                rendered_fields={
                    "kind", "table_id", "every_steps", "sample_period_s",
                    "sample_period_policy", "resolved_sample_period_s", "quantities",
                },
            )
            every_steps = _positive_int(raw_tbl.get("every_steps"))
            if every_steps is None:
                raise ValueError(
                    f"SceneDocument stages[{index}] {kind} table_autosave requires positive every_steps"
                )
            t_kw: dict[str, object] = {"every_steps": every_steps}
            if isinstance(raw_tbl.get("quantities"), list):
                t_kw["quantities"] = list(raw_tbl["quantities"])
            if raw_tbl.get("table_id") not in (None, "default"):
                t_kw["table_id"] = str(raw_tbl["table_id"])
            relax_handle.tableautosave(**t_kw)
        stage_au = _build_stage_autosave(stage.get("autosave"))
        if stage_au is not None:
            relax_handle.autosave(stage_au)
        return

    if kind == "run":
        probe = stage_probe_quantity(stage)
        if probe is not None:
            study.stages.add_static_probe(quantity=probe, **stage_id_kw)
            return
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "until_seconds", "integrator", "fixed_timestep", "adaptive_timestep",
                "dt_initial", "dt_min", "dt_max", "max_err", "demag_interval_s",
                "spin_wave_response",
                "gamma", "g", "autosave", "sampling", "mechanics",
                "mechanical_scheme", "mechanical_solver", "elastic_rtol", "mechanical_dt",
                "mechanical_layout", "rho_inf", "kinematics", "newton_max_iterations",
                "newton_rtol", "newton_atol", "load_steps",
                "constraints",
            },
        )
        until_seconds = _finite_number(stage.get("until_seconds"))
        if until_seconds is None or until_seconds <= 0.0:
            raise ValueError(
                f"SceneDocument stages[{index}] run requires positive until_seconds"
            )
        _apply_solver(study, stage)
        _apply_scene_stage_sampling(
            study,
            stage.get("sampling"),
            handles_by_name=handles_by_name,
            stage_kind=kind,
        )
        run_kwargs: dict[str, object] = {"until": until_seconds, **stage_id_kw}
        run_mech = _text(stage.get("mechanics"))
        if run_mech:
            run_kwargs["mechanics"] = run_mech
        run_scheme = _text(stage.get("mechanical_scheme"))
        if run_scheme and run_scheme != "auto":
            run_kwargs["mechanical_scheme"] = run_scheme
        run_msolver = _text(stage.get("mechanical_solver"))
        if run_msolver and run_msolver != "auto":
            run_kwargs["mechanical_solver"] = run_msolver
        run_el_rtol = _finite_number(stage.get("elastic_rtol"))
        if run_el_rtol is not None and run_mech == "quasistatic":
            run_kwargs["elastic_rtol"] = run_el_rtol
        run_mech_dt = _finite_number(stage.get("mechanical_dt"))
        if run_mech_dt is not None:
            run_kwargs["mechanical_dt"] = run_mech_dt
        run_mechanical_layout = _text(stage.get("mechanical_layout"))
        if run_mechanical_layout:
            run_kwargs["mechanical_layout"] = run_mechanical_layout
        rho_inf = _finite_number(stage.get("rho_inf"))
        if rho_inf is not None:
            run_kwargs["rho_inf"] = rho_inf
        run_kin = _text(stage.get("kinematics"))
        if run_kin:
            run_kwargs["kinematics"] = run_kin
        run_nmax = _positive_int(stage.get("newton_max_iterations"))
        if run_nmax is not None:
            run_kwargs["newton_max_iterations"] = run_nmax
        run_nrtol = _finite_number(stage.get("newton_rtol"))
        if run_nrtol is not None:
            run_kwargs["newton_rtol"] = run_nrtol
        run_natol = _finite_number(stage.get("newton_atol"))
        if run_natol is not None:
            run_kwargs["newton_atol"] = run_natol
        run_lsteps = _positive_int(stage.get("load_steps"))
        if run_lsteps is not None:
            run_kwargs["load_steps"] = run_lsteps
        if stage_constraints:
            run_kwargs["constraints"] = list(stage_constraints)
        response = _run_spin_wave_response(stage.get("spin_wave_response"))
        if response is not None:
            study.runtime_metadata("spin_wave_response", response)
        run_handle = study.stages.add_run(**run_kwargs)
        stage_au = _build_stage_autosave(stage.get("autosave"))
        if stage_au is not None:
            run_handle.autosave(stage_au)
        return

    if kind == "minimize":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "algorithm", "relax_algorithm", "torque_tolerance", "energy_tolerance",
                "max_steps", "max_relaxation_time_s", "integrator", "fixed_timestep",
                "adaptive_timestep", "dt_initial", "dt_min", "dt_max", "max_err",
                "demag_interval_s", "gamma", "g", "autosave", "table_autosave",
                "mechanics", "elastic_rtol", "mechanical_solver", "kinematics",
                "newton_max_iterations", "newton_rtol", "newton_atol", "load_steps",
                "constraints",
            },
        )
        kwargs = _relax_stage_kwargs_direct(stage, solver=solver)
        kwargs["algorithm"] = "projected_gradient_bb"
        if stage_id is not None:
            kwargs["stage_id"] = stage_id
        if stage_constraints:
            kwargs["constraints"] = list(stage_constraints)
        min_handle = study.stages.add_relax(**kwargs)
        raw_tbl = stage.get("table_autosave")
        if raw_tbl is not None:
            every_steps = _positive_int(raw_tbl.get("every_steps")) if isinstance(raw_tbl, Mapping) else None
            if every_steps is None:
                raise ValueError(f"SceneDocument stages[{index}] {kind} table_autosave requires positive every_steps")
            t_kw = {"every_steps": every_steps}
            if isinstance(raw_tbl.get("quantities"), list):
                t_kw["quantities"] = list(raw_tbl["quantities"])
            if raw_tbl.get("table_id") not in (None, "default"):
                t_kw["table_id"] = str(raw_tbl["table_id"])
            min_handle.tableautosave(**t_kw)
        stage_au = _build_stage_autosave(stage.get("autosave"))
        if stage_au is not None:
            min_handle.autosave(stage_au)
        return

    if kind == "floquet_stability":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "integrator", "fixed_timestep", "adaptive_timestep", "until_seconds",
                "relax_algorithm", "torque_tolerance", "energy_tolerance", "max_steps",
                "orbit_stage_id", "orbit_method", "arc_step_selector", "modulation_q_grid",
                "hill_harmonics", "num_exponents", "goldstone_multiplier_tol",
            },
        )
        orbit_stage_id = _text(stage.get("orbit_stage_id"))
        authored_orbit_method = _text(stage.get("orbit_method"))
        if not orbit_stage_id:
            raise ValueError(
                f"SceneDocument stages[{index}] floquet_stability requires orbit_stage_id"
            )
        kwargs: dict[str, object] = {
            "orbit_stage_id": orbit_stage_id,
            "arc_step_selector": stage.get("arc_step_selector", "last"),
            "modulation_q_grid": stage.get("modulation_q_grid", ((0.0, 0.0, 0.0),)),
            **stage_id_kw,
        }
        for key in ("hill_harmonics", "num_exponents"):
            raw_value = stage.get(key)
            if raw_value in (None, ""):
                continue
            value = _positive_int(raw_value)
            if value is None:
                raise ValueError(
                    f"SceneDocument stages[{index}] floquet_stability has invalid {key}"
                )
            kwargs[key] = value
        raw_tol = stage.get("goldstone_multiplier_tol")
        if raw_tol not in (None, ""):
            tolerance = _finite_number(raw_tol)
            if tolerance is None:
                raise ValueError(
                    f"SceneDocument stages[{index}] floquet_stability has invalid goldstone_multiplier_tol"
                )
            kwargs["goldstone_multiplier_tol"] = tolerance
        if authored_orbit_method not in (None, "", "hbm_s2", "tw_bloch_s2"):
            raise ValueError(
                f"SceneDocument stages[{index}] Floquet orbit_method is unsupported"
            )
        source_stage = next(
            (
                candidate
                for candidate in world._state._declared_stages
                if candidate.stage_id == orbit_stage_id
            ),
            None,
        )
        if source_stage is None:
            raise ValueError(
                f"SceneDocument stages[{index}] floquet_stability source stage was not declared earlier"
            )
        source_study = source_stage.problem.study
        expected_orbit_method = (
            "tw_bloch_s2"
            if isinstance(source_study, world.NonlinearDispersion)
            and source_study.waveguide is not None
            else "hbm_s2"
        )
        if authored_orbit_method and authored_orbit_method != expected_orbit_method:
            raise ValueError(
                f"SceneDocument stages[{index}] orbit_method does not match the compiled source stage"
            )
        _apply_solver(study, stage)
        study.stages.add_floquet_stability(**kwargs)
        return

    if kind == "dispersive_nep":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "integrator", "fixed_timestep", "adaptive_timestep", "until_seconds",
                "relax_algorithm", "torque_tolerance", "energy_tolerance", "max_steps",
                "equilibrium_source", "frequency_min_hz", "frequency_max_hz",
                "k_vector", "provider", "engine", "max_candidates",
                "backward_error_tol", "min_magnetic_participation",
                "equilibrium_mechanics",
            },
        )
        frequency_min_hz = _finite_number(stage.get("frequency_min_hz"))
        frequency_max_hz = _finite_number(stage.get("frequency_max_hz"))
        if frequency_min_hz is None or frequency_max_hz is None:
            raise ValueError(
                f"SceneDocument stages[{index}] dispersive_nep requires finite frequency_min_hz and frequency_max_hz"
            )
        kwargs = {
            "frequency_min_hz": frequency_min_hz,
            "frequency_max_hz": frequency_max_hz,
            "equilibrium_source": _text(stage.get("equilibrium_source")) or "relax",
            "k_vector": stage.get("k_vector", (0.0, 0.0, 0.0)),
            "provider": _text(stage.get("provider")) or "finite_elastic_slab",
            "engine": _text(stage.get("engine")) or "auto",
            **stage_id_kw,
        }
        raw_equilibrium_mechanics = stage.get("equilibrium_mechanics")
        if raw_equilibrium_mechanics is not None:
            if not isinstance(raw_equilibrium_mechanics, Mapping):
                raise ValueError(
                    f"SceneDocument stages[{index}] dispersive_nep has invalid equilibrium_mechanics"
                )
            kwargs["equilibrium_mechanics"] = EquilibriumMechanicalState.from_ir(
                raw_equilibrium_mechanics
            )
        for key in ("max_candidates",):
            raw_value = stage.get(key)
            if raw_value in (None, ""):
                continue
            value = _positive_int(raw_value)
            if value is None:
                raise ValueError(
                    f"SceneDocument stages[{index}] dispersive_nep has invalid {key}"
                )
            kwargs[key] = value
        for key in ("backward_error_tol", "min_magnetic_participation"):
            raw_value = stage.get(key)
            if raw_value in (None, ""):
                continue
            value = _finite_number(raw_value)
            if value is None:
                raise ValueError(
                    f"SceneDocument stages[{index}] dispersive_nep has invalid {key}"
                )
            kwargs[key] = value
        _apply_solver(study, stage)
        study.stages.add_dispersive_nep(**kwargs)
        return

    if kind == "nonlinear_dispersion":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "integrator", "fixed_timestep", "adaptive_timestep",
                "dt_initial", "dt_min", "dt_max", "max_err",
                "demag_interval_s", "gamma", "g", "sampling",
                "method", "regime", "waveguide", "seed_angle_rad", "frequency_seed_rad_s",
                "action_target_j_s", "harmonics", "phase_samples",
                "validation_samples", "output_phase_count", "llg_residual_rtol",
                "driven_response", "auto_oscillator",
            },
        )
        regime = _text(stage.get("regime"))
        _validate_orbit_regime_fields(
            stage, regime=regime or "conservative_nnm"
        )
        if regime == "auto_oscillator":
            method = _text(stage.get("method"))
            if method and method != "hbm_s2":
                raise ValueError(
                    "SceneDocument nonlinear auto-oscillator requires method='hbm_s2'"
                )
            raw_auto = stage.get("auto_oscillator")
            if not isinstance(raw_auto, Mapping):
                raise ValueError(
                    f"SceneDocument stages[{index}] auto_oscillator requires an object"
                )
            allowed_auto_fields = {
                "current_density_a_per_m2",
                "power_balance_rtol",
                "second_current_density_a_per_m2",
                "second_seed_angle_rad",
                "second_frequency_seed_rad_s",
                "continuation",
            }
            unsupported_auto_fields = set(raw_auto) - allowed_auto_fields
            if unsupported_auto_fields:
                raise ValueError(
                    "auto_oscillator contains unsupported field(s): "
                    + ", ".join(sorted(str(key) for key in unsupported_auto_fields))
                )
            current = _finite_number(raw_auto.get("current_density_a_per_m2"))
            seed_angle = _finite_number(stage.get("seed_angle_rad"))
            frequency_seed = _finite_number(stage.get("frequency_seed_rad_s"))
            if current is None or seed_angle is None or frequency_seed is None:
                raise ValueError(
                    f"SceneDocument stages[{index}] auto_oscillator requires finite "
                    "current_density_a_per_m2 and finite seed_angle_rad/frequency_seed_rad_s"
                )
            kwargs: dict[str, object] = {
                "seed_angle_rad": seed_angle,
                "frequency_seed_rad_s": frequency_seed,
                "current_density_a_per_m2": current,
            }
            if stage_id is not None:
                kwargs["stage_id"] = stage_id
            raw_power_rtol = raw_auto.get("power_balance_rtol")
            if raw_power_rtol not in (None, ""):
                power_rtol = _finite_number(raw_power_rtol)
                if power_rtol is None:
                    raise ValueError(
                        f"SceneDocument stages[{index}] auto_oscillator has invalid power_balance_rtol"
                    )
                kwargs["power_balance_rtol"] = power_rtol
            for key in (
                "second_current_density_a_per_m2",
                "second_seed_angle_rad",
                "second_frequency_seed_rad_s",
            ):
                raw_value = raw_auto.get(key)
                if raw_value in (None, ""):
                    continue
                value = _finite_number(raw_value)
                if value is None:
                    raise ValueError(
                        f"SceneDocument stages[{index}] auto_oscillator has invalid {key}"
                    )
                kwargs[key] = value
            raw_continuation = raw_auto.get("continuation")
            if raw_continuation is not None:
                if not isinstance(raw_continuation, Mapping):
                    raise ValueError(
                        f"SceneDocument stages[{index}] auto_oscillator has invalid continuation"
                    )
                kwargs["continuation"] = dict(raw_continuation)
            for key in (
                "harmonics",
                "phase_samples",
                "validation_samples",
                "output_phase_count",
            ):
                raw_value = stage.get(key)
                if raw_value in (None, ""):
                    continue
                value = _positive_int(raw_value)
                if value is None:
                    raise ValueError(
                        f"SceneDocument stages[{index}] nonlinear auto-oscillator has invalid {key}"
                    )
                kwargs[key] = value
            raw_rtol = stage.get("llg_residual_rtol")
            if raw_rtol not in (None, ""):
                residual_rtol = _finite_number(raw_rtol)
                if residual_rtol is None:
                    raise ValueError(
                        f"SceneDocument stages[{index}] nonlinear auto-oscillator has invalid llg_residual_rtol"
                    )
                kwargs["llg_residual_rtol"] = residual_rtol
            _apply_solver(study, stage)
            study.stages.add_nonlinear_auto_oscillator(**kwargs)
            return
        if regime == "driven_frc":
            method = _text(stage.get("method"))
            if method and method != "hbm_s2":
                raise ValueError(
                    "SceneDocument nonlinear frequency response requires method='hbm_s2'"
                )
            raw_response = stage.get("driven_response")
            if not isinstance(raw_response, Mapping):
                raise ValueError(
                    f"SceneDocument stages[{index}] nonlinear frequency response requires driven_response"
                )
            frequency_start = _finite_number(raw_response.get("frequency_start_hz"))
            frequency_stop = _finite_number(raw_response.get("frequency_stop_hz"))
            excitation = _vec3(raw_response.get("excitation_field_a_per_m"))
            if frequency_start is None or frequency_stop is None or excitation is None:
                raise ValueError(
                    f"SceneDocument stages[{index}] driven_response requires finite frequency endpoints and a 3-vector excitation_field_a_per_m"
                )
            raw_quadrature = raw_response.get("excitation_quadrature_field_a_per_m")
            quadrature = None if raw_quadrature is None else _vec3(raw_quadrature)
            if raw_quadrature is not None and quadrature is None:
                raise ValueError(
                    f"SceneDocument stages[{index}] driven_response has invalid excitation_quadrature_field_a_per_m"
                )
            phase = _finite_number(raw_response.get("excitation_phase_rad", 0.0))
            if phase is None:
                raise ValueError(
                    f"SceneDocument stages[{index}] driven_response has invalid excitation_phase_rad"
                )
            raw_continuation = raw_response.get("continuation")
            if raw_continuation is not None and not isinstance(raw_continuation, Mapping):
                raise ValueError(
                    f"SceneDocument stages[{index}] driven_response has invalid continuation"
                )
            kwargs: dict[str, object] = {
                "method": "hbm_s2",
                "frequency_start_hz": frequency_start,
                "frequency_stop_hz": frequency_stop,
                "excitation_field_a_per_m": excitation,
                "excitation_phase_rad": phase,
            }
            if quadrature is not None:
                kwargs["excitation_quadrature_field_a_per_m"] = quadrature
            if raw_continuation is not None:
                kwargs["continuation"] = dict(raw_continuation)
            if stage_id is not None:
                kwargs["stage_id"] = stage_id
            for key in (
                "harmonics",
                "phase_samples",
                "validation_samples",
                "output_phase_count",
            ):
                raw_value = stage.get(key)
                if raw_value in (None, ""):
                    continue
                value = _positive_int(raw_value)
                if value is None:
                    raise ValueError(
                        f"SceneDocument stages[{index}] nonlinear frequency response has invalid {key}"
                    )
                kwargs[key] = value
            raw_rtol = stage.get("llg_residual_rtol")
            if raw_rtol not in (None, ""):
                residual_rtol = _finite_number(raw_rtol)
                if residual_rtol is None:
                    raise ValueError(
                        f"SceneDocument stages[{index}] nonlinear frequency response has invalid llg_residual_rtol"
                    )
                kwargs["llg_residual_rtol"] = residual_rtol
            _apply_solver(study, stage)
            study.stages.add_nonlinear_frequency_response(**kwargs)
            return
        if regime and regime != "conservative_nnm":
            raise ValueError(
                "SceneDocument nonlinear_dispersion regime must be conservative_nnm, driven_frc, or auto_oscillator"
            )
        waveguide = stage.get("waveguide")
        expected_method = "tw_bloch_s2" if waveguide is not None else "hbm_s2"
        method = _text(stage.get("method"))
        regime = _text(stage.get("regime"))
        if (method and method != expected_method) or (regime and regime != "conservative_nnm"):
            raise ValueError(
                "SceneDocument nonlinear_dispersion method must match its waveguide request "
                "and regime must be conservative_nnm"
            )
        seed_angle = _finite_number(stage.get("seed_angle_rad"))
        frequency_seed = _finite_number(stage.get("frequency_seed_rad_s"))
        if seed_angle is None or frequency_seed is None:
            raise ValueError(
                f"SceneDocument stages[{index}] nonlinear_dispersion requires finite seed_angle_rad and frequency_seed_rad_s"
            )
        kwargs: dict[str, object] = {
            "seed_angle_rad": seed_angle,
            "frequency_seed_rad_s": frequency_seed,
        }
        if waveguide is not None:
            kwargs["waveguide"] = waveguide
        if stage_id is not None:
            kwargs["stage_id"] = stage_id
        for key in (
            "action_target_j_s",
            "harmonics",
            "phase_samples",
            "validation_samples",
            "output_phase_count",
            "llg_residual_rtol",
        ):
            raw_value = stage.get(key)
            if raw_value in (None, ""):
                continue
            value = (
                _finite_number(raw_value)
                if key in {"action_target_j_s", "llg_residual_rtol"}
                else _positive_int(raw_value)
            )
            if value is None:
                raise ValueError(
                    f"SceneDocument stages[{index}] nonlinear_dispersion has invalid {key}"
                )
            kwargs[key] = value
        _apply_solver(study, stage)
        study.stages.add_nonlinear_dispersion(**kwargs)
        return

    if kind == "eigenmodes":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "integrator", "fixed_timestep", "demag_interval_s", "gamma", "g",
                "eigen_count", "eigen_solver_rtol", "eigen_solver_residual_tolerance",
                "eigen_solver_max_outer_iterations", "max_outer_iterations",
                "eigen_solver_max_linear_iterations", "max_linear_iterations",
                "eigen_target", "eigen_target_frequency", "eigen_frequency_min",
                "eigen_frequency_max", "eigen_operator", "eigen_include_demag",
                "bdmm_harmonics", "bdmm_thickness_modes",
                "eigen_equilibrium_source", "eigen_equilibrium_artifact",
                "eigen_normalization", "eigen_damping_policy", "eigen_k_vector",
                "eigen_k_path", "eigen_spin_wave_bc", "eigen_spin_wave_bc_config",
                "eigen_magnetostatic_bc", "eigen_bias_field_sweep",
                "eigen_calculation_mode", "mode_tracking",
                "eigen_include_mechanics", "eigen_equilibrium_mechanics",
                "eigen_mechanical_damping_policy",
            },
        )
        raw_count = stage.get("eigen_count")
        count = 10 if raw_count in (None, "") else _positive_int(raw_count)
        if count is None:
            raise ValueError(f"SceneDocument eigenmodes stage {index} has invalid eigen_count.")
        e_kw: dict[str, object] = {
            "count": count,
            "target": _text(stage.get("eigen_target")) or "lowest",
            "operator": _text(stage.get("eigen_operator")) or "linearized_llg",
            "include_demag": stage.get("eigen_include_demag", True),
            "equilibrium_source": _text(stage.get("eigen_equilibrium_source")) or "relax",
            "normalization": _text(stage.get("eigen_normalization")) or "unit_l2",
            "damping_policy": _text(stage.get("eigen_damping_policy")) or "ignore",
            "magnetostatic_bc": _text(stage.get("eigen_magnetostatic_bc")) or "open",
        }
        if e_kw["operator"] == "bdmm":
            e_kw.update(operator="full_2x2", method="bdmm", basis=bloch_basis_from_stage(stage))
        for target_k, source_k in (
            ("target_frequency", "eigen_target_frequency"),
            ("frequency_min", "eigen_frequency_min"),
            ("frequency_max", "eigen_frequency_max"),
        ):
            if stage.get(source_k) not in (None, ""):
                val = _finite_number(stage.get(source_k))
                if val is None:
                    raise ValueError(f"SceneDocument eigenmodes stage {index} has invalid {source_k}.")
                e_kw[target_k] = val
        eq_art = _text(stage.get("eigen_equilibrium_artifact"))
        if eq_art:
            e_kw["equilibrium_artifact"] = eq_art
        if stage.get("eigen_include_mechanics") is True:
            e_kw["include_mechanics"] = True
        mech_damp = _text(stage.get("eigen_mechanical_damping_policy"))
        if mech_damp:
            e_kw["mechanical_damping_policy"] = mech_damp
        if isinstance(stage.get("eigen_equilibrium_mechanics"), Mapping):
            e_kw["equilibrium_mechanics"] = EquilibriumMechanicalState.from_ir(
                stage["eigen_equilibrium_mechanics"]
            )
        for field_k, primary_k, aliases in (
            ("solver_rtol", "eigen_solver_rtol", ("eigen_solver_residual_tolerance",)),
            ("solver_max_outer_iterations", "eigen_solver_max_outer_iterations", ("max_outer_iterations",)),
            ("solver_max_linear_iterations", "eigen_solver_max_linear_iterations", ("max_linear_iterations",)),
        ):
            raw_v = stage.get(primary_k)
            if raw_v in (None, ""):
                for alias in aliases:
                    raw_v = stage.get(alias)
                    if raw_v not in (None, ""):
                        break
            if raw_v in (None, ""):
                continue
            val = _finite_number(raw_v) if field_k == "solver_rtol" else _positive_int(raw_v)
            if val is None:
                raise ValueError(f"SceneDocument eigenmodes stage {index} has invalid {primary_k}.")
            e_kw[field_k] = val
        raw_kvec = stage.get("eigen_k_vector")
        k_vec = _float_sequence(raw_kvec, count=3) if raw_kvec not in (None, "") else None
        if raw_kvec not in (None, "") and k_vec is None:
            raise ValueError(f"SceneDocument eigenmodes stage {index} has invalid eigen_k_vector.")
        if k_vec is not None:
            e_kw["k_vector"] = k_vec
        if stage.get("eigen_bias_field_sweep") not in (None, "", {}, []):
            raise ValueError(
                "SceneDocument eigenmodes bias_field_sweep requires the typed canonical renderer"
            )
        raw_tracking = stage.get("mode_tracking")
        if raw_tracking is not None:
            if not isinstance(raw_tracking, Mapping):
                raise ValueError(
                    f"SceneDocument eigenmodes stage {index} has invalid mode_tracking."
                )
            from fullmag.model.eigen import ModeTracking
            from fullmag.model.sweep import (
                ParametricModeTracking,
                is_parametric_mode_tracking_ir,
            )

            if is_parametric_mode_tracking_ir(raw_tracking):
                e_kw["mode_tracking"] = ParametricModeTracking.from_ir(raw_tracking)
            else:
                e_kw["mode_tracking"] = ModeTracking(
                    method=str(raw_tracking.get("method", "overlap_hungarian")),
                    frequency_window_hz=raw_tracking.get("frequency_window_hz"),  # type: ignore[arg-type]
                    overlap_floor=float(raw_tracking.get("overlap_floor", 0.50)),
                    max_branch_gap=int(raw_tracking.get("max_branch_gap", 1)),
                )
        raw_kpath = stage.get("eigen_k_path")
        if raw_kpath not in (None, "") and k_vec is not None:
            raise ValueError(
                f"SceneDocument eigenmodes stage {index} cannot set both eigen_k_path and eigen_k_vector."
            )
        if raw_kpath not in (None, ""):
            k_obj = _parse_k_path_object(str(raw_kpath))
            if k_obj is None:
                raise ValueError("SceneDocument eigenmodes k_path is invalid")
            e_kw["k_sampling"] = k_obj
        raw_bc = stage.get("eigen_spin_wave_bc_config")
        bc = dict(raw_bc) if isinstance(raw_bc, Mapping) else stage.get("eigen_spin_wave_bc")
        if isinstance(bc, dict) and isinstance(stage.get("eigen_spin_wave_bc"), str):
            bc["kind"] = stage["eigen_spin_wave_bc"]
        if isinstance(bc, (str, Mapping)) and bc:
            e_kw["bc"] = _build_spin_wave_bc(bc)
        capture_dispersion = stage.get("eigen_calculation_mode") == "dispersion_modal"
        capture_k0_modes = e_kw["magnetostatic_bc"] in {
            "periodic_airbox_k0",
            "open_airbox_k0",
        }
        state = (
            world._state.current()
            if (capture_dispersion or capture_k0_modes)
            else None
        )
        previous_outputs = list(state._outputs) if state is not None else None
        previous_outputs_explicit = state._outputs_explicit if state is not None else None
        try:
            if state is not None:
                from fullmag.model.outputs import SaveDispersion, SaveMode, SaveSpectrum

                if not any(isinstance(output, SaveSpectrum) for output in state._outputs):
                    study.save("spectrum")
                if capture_dispersion and not any(
                    isinstance(output, SaveDispersion) for output in state._outputs
                ):
                    study.save("dispersion")
                if capture_k0_modes and not any(
                    isinstance(output, SaveMode) for output in state._outputs
                ):
                    study.save("mode", all_modes=True, profile="scientific")
            _apply_solver(study, stage)
            spec = world.eigenmodes_stage(**e_kw)  # type: ignore[arg-type]
            study.stages.add_stage(spec, **stage_id_kw)
        finally:
            if state is not None:
                state._outputs = previous_outputs
                state._outputs_explicit = previous_outputs_explicit
        return

    if kind == "frequency_response":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "integrator", "fixed_timestep", "demag_interval_s", "gamma", "g",
                "calculation_mode", "frequency_calculation_mode",
                "frequency_values_hz", "frequencies_hz",
                "frequency_excitation_field_au_per_m", "excitation_field_au_per_m",
                "frequency_excitation_phase_rad", "excitation_phase_rad",
                "frequency_excitation_spatial_profile", "excitation_spatial_profile",
                "frequency_solver_rtol", "solver_rtol",
                "frequency_include_demag", "include_demag",
                "frequency_observable", "observable",
                "frequency_equilibrium_source", "equilibrium_source",
                "frequency_equilibrium_artifact", "equilibrium_artifact",
                "frequency_normalization", "normalization",
                "frequency_damping_policy", "damping_policy",
                "frequency_magnetostatic_bc", "magnetostatic_bc",
                "frequency_solver_method", "solver_method",
                "frequency_solver_preconditioner", "solver_preconditioner",
                "frequency_solver_preconditioner_workspace_bytes", "solver_preconditioner_workspace_bytes",
                "frequency_solver_max_iterations", "solver_max_iterations",
                "frequency_solver_restart_iterations", "solver_restart_iterations",
                "frequency_k_vector", "k_vector",
                "frequency_k_sampling", "k_sampling",
                "frequency_k_path", "k_path",
                "frequency_spin_wave_bc_config", "spin_wave_bc_config",
                "frequency_spin_wave_bc", "spin_wave_bc", "bc",
                "frequency_include_mechanics", "include_mechanics",
                "frequency_equilibrium_mechanics", "equilibrium_mechanics",
                "frequency_mechanical_damping_policy", "mechanical_damping_policy",
            },
        )
        raw_calc_mode = stage.get("frequency_calculation_mode") or stage.get("calculation_mode")
        if raw_calc_mode == "response_map":
            raise ValueError(
                "SceneDocument frequency_response calculation_mode='response_map' (2D/3D k-grid) is not supported yet"
            )
        freqs = _float_sequence(stage.get("frequency_values_hz") or stage.get("frequencies_hz"))
        if not freqs:
            raise ValueError(
                f"SceneDocument stages[{index}] frequency_response requires frequencies"
            )
        fr_kw: dict[str, object] = {"frequencies_hz": freqs}
        exc = _float_sequence(
            stage.get("frequency_excitation_field_au_per_m")
            if stage.get("frequency_excitation_field_au_per_m") is not None
            else stage.get("excitation_field_au_per_m"),
            count=3,
        )
        if exc is not None:
            fr_kw["excitation_field_au_per_m"] = exc
        raw_spatial_profile = (
            stage.get("frequency_excitation_spatial_profile")
            if stage.get("frequency_excitation_spatial_profile") is not None
            else stage.get("excitation_spatial_profile")
        )
        if isinstance(raw_spatial_profile, Mapping):
            fr_kw["excitation_spatial_profile"] = raw_spatial_profile
        for tk, sk, ak in (
            ("excitation_phase_rad", "frequency_excitation_phase_rad", "excitation_phase_rad"),
            ("solver_rtol", "frequency_solver_rtol", "solver_rtol"),
        ):
            raw_num = stage.get(sk) if stage.get(sk) not in (None, "") else stage.get(ak)
            val = _finite_number(raw_num)
            if val is not None:
                fr_kw[tk] = val
        for tk, sk, ak in (
            ("include_demag", "frequency_include_demag", "include_demag"),
            ("observable", "frequency_observable", "observable"),
            ("equilibrium_source", "frequency_equilibrium_source", "equilibrium_source"),
            ("equilibrium_artifact", "frequency_equilibrium_artifact", "equilibrium_artifact"),
            ("normalization", "frequency_normalization", "normalization"),
            ("damping_policy", "frequency_damping_policy", "damping_policy"),
            ("magnetostatic_bc", "frequency_magnetostatic_bc", "magnetostatic_bc"),
            ("solver_method", "frequency_solver_method", "solver_method"),
            ("solver_preconditioner", "frequency_solver_preconditioner", "solver_preconditioner"),
        ):
            val = stage.get(sk) if stage.get(sk) not in (None, "") else stage.get(ak)
            if val not in (None, ""):
                fr_kw[tk] = val
        if stage.get("frequency_include_mechanics") is True or stage.get("include_mechanics") is True:
            fr_kw["include_mechanics"] = True
        mech_damp = _text(
            stage.get("frequency_mechanical_damping_policy")
            or stage.get("mechanical_damping_policy")
        )
        if mech_damp:
            fr_kw["mechanical_damping_policy"] = mech_damp
        raw_eq_mech = (
            stage.get("frequency_equilibrium_mechanics")
            if isinstance(stage.get("frequency_equilibrium_mechanics"), Mapping)
            else stage.get("equilibrium_mechanics")
        )
        if isinstance(raw_eq_mech, Mapping):
            fr_kw["equilibrium_mechanics"] = EquilibriumMechanicalState.from_ir(raw_eq_mech)
        workspace = frequency_workspace_bytes(stage)
        if workspace is not None:
            fr_kw["solver_preconditioner_workspace_bytes"] = workspace
        max_it = _positive_int(
            stage.get("frequency_solver_max_iterations")
            if stage.get("frequency_solver_max_iterations") not in (None, "")
            else stage.get("solver_max_iterations")
        )
        if max_it is not None:
            fr_kw["solver_max_iterations"] = max_it
        restart_it = _positive_int(
            stage.get("frequency_solver_restart_iterations")
            if stage.get("frequency_solver_restart_iterations") not in (None, "")
            else stage.get("solver_restart_iterations")
        )
        if restart_it is not None:
            fr_kw["solver_restart_iterations"] = restart_it
        k_vec = _float_sequence(
            stage.get("frequency_k_vector")
            if stage.get("frequency_k_vector") not in (None, "")
            else stage.get("k_vector"),
            count=3,
        )
        if k_vec is not None:
            fr_kw["k_vector"] = k_vec
        raw_ksampling = (
            stage.get("frequency_k_sampling")
            if stage.get("frequency_k_sampling") is not None
            else stage.get("k_sampling")
        )
        if isinstance(raw_ksampling, Mapping):
            ks_kind = raw_ksampling.get("kind")
            if ks_kind == "single":
                ks_vec = _float_sequence(raw_ksampling.get("k_vector"), count=3)
                if ks_vec is not None and "k_vector" not in fr_kw:
                    fr_kw["k_vector"] = ks_vec
            else:
                raise ValueError(
                    f"SceneDocument frequency_response k_sampling kind={ks_kind!r} is not supported"
                )
        raw_kpath = (
            stage.get("frequency_k_path")
            if stage.get("frequency_k_path") not in (None, "")
            else stage.get("k_path")
        )
        if raw_kpath not in (None, ""):
            k_obj = _parse_k_path_object(str(raw_kpath))
            if k_obj is None:
                raise ValueError("SceneDocument frequency_response k_path is invalid")
            fr_kw["k_sampling"] = k_obj
        raw_bc_cfg = (
            stage.get("frequency_spin_wave_bc_config")
            if isinstance(stage.get("frequency_spin_wave_bc_config"), Mapping)
            else stage.get("spin_wave_bc_config")
        )
        raw_sw_bc = (
            stage.get("frequency_spin_wave_bc")
            if stage.get("frequency_spin_wave_bc") not in (None, "")
            else stage.get("spin_wave_bc")
        )
        raw_bc_val = (
            dict(raw_bc_cfg)
            if isinstance(raw_bc_cfg, Mapping)
            else (raw_sw_bc if raw_sw_bc not in (None, "") else stage.get("bc"))
        )
        if isinstance(raw_bc_val, dict) and isinstance(raw_sw_bc, str) and raw_sw_bc:
            raw_bc_val.setdefault("kind", raw_sw_bc)
        if isinstance(raw_bc_val, (str, Mapping)) and raw_bc_val:
            fr_kw["bc"] = _build_spin_wave_bc(raw_bc_val)
        _apply_solver(study, stage)
        spec = world.frequency_response_stage(**fr_kw)  # type: ignore[arg-type]
        study.stages.add_stage(spec, **stage_id_kw)
        return

    if kind == "hysteresis":
        _reject_unrendered_scene_stage_fields(
            _without_default_hysteresis_sampling(stage),
            kind=kind,
            rendered_fields={
                "field_unit_provenance", "integrator", "fixed_timestep",
                "adaptive_timestep", "demag_interval_s", "gamma", "g",
                "field_min_mT", "field_max_mT",
                "field_step_mT", "field_values_mT", "direction", "measurement_axis",
                "initial_protocol", "initial_state_ref", "branch_mode", "orientation",
                "angular_family", "saturation", "settle_pipeline", "storage",
                "field_schedule", "schedule_refinements", "adaptive_refinement",
                "auto_field_schedule",
                "minor_loops", "record_electrical", "per_layer_magnetization",
                "dc_bias_current", "circuit_id", "bias_field_mT",
                "supervisor", "sampling",
                "torque_tolerance", "hysteresis_torque_tolerance",
            },
        )
        stage_for_build: dict[str, object] = dict(stage)
        stage_torque_tol = _finite_number(
            stage_for_build.get("torque_tolerance", stage_for_build.get("hysteresis_torque_tolerance"))
        )
        if stage_torque_tol is not None and stage_torque_tol > 0.0:
            raw_pipeline = stage_for_build.get("settle_pipeline")
            if not isinstance(raw_pipeline, Mapping) or not raw_pipeline:
                stage_for_build["settle_pipeline"] = {
                    "kind": "sequence",
                    "steps": [
                        {
                            "kind": "relax",
                            "method": "llg_overdamped",
                            "alpha": 1.0,
                            "torque_tolerance": stage_torque_tol,
                            "max_steps": 10000,
                            "on_non_convergence": "continue_with_warning",
                        }
                    ],
                }
            else:
                pipeline_copy = dict(raw_pipeline)
                if isinstance(pipeline_copy.get("steps"), list):
                    patched_steps = []
                    for step in pipeline_copy["steps"]:
                        if (
                            isinstance(step, Mapping)
                            and step.get("kind") in ("relax", "minimize")
                            and step.get("torque_tolerance") is None
                        ):
                            patched_steps.append({**step, "torque_tolerance": stage_torque_tol})
                        else:
                            patched_steps.append(step)
                    pipeline_copy["steps"] = patched_steps
                if isinstance(pipeline_copy.get("default"), Mapping):
                    raw_default = pipeline_copy["default"]
                    if (
                        raw_default.get("kind") in ("relax", "minimize")
                        and raw_default.get("torque_tolerance") is None
                    ):
                        pipeline_copy["default"] = {
                            **raw_default,
                            "torque_tolerance": stage_torque_tol,
                        }
                    elif isinstance(raw_default.get("steps"), list):
                        patched_default_steps = []
                        for step in raw_default["steps"]:
                            if (
                                isinstance(step, Mapping)
                                and step.get("kind") in ("relax", "minimize")
                                and step.get("torque_tolerance") is None
                            ):
                                patched_default_steps.append({**step, "torque_tolerance": stage_torque_tol})
                            else:
                                patched_default_steps.append(step)
                        pipeline_copy["default"] = {**raw_default, "steps": patched_default_steps}
                stage_for_build["settle_pipeline"] = pipeline_copy
        _apply_solver(study, stage_for_build)
        _apply_scene_stage_sampling(
            study,
            stage.get("sampling"),
            handles_by_name=handles_by_name,
            stage_kind=kind,
        )
        study.stages.add_hysteresis_sweep(**stage_id_kw, **_build_hysteresis_kwargs(stage_for_build))
        return

    if kind == "iv_sweep":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "schema_version", "mode", "schedule", "circuit_id",
                "settle_policy", "stop_on_breakdown_ratio",
                "record_per_layer_magnetization", "sampling",
            },
        )
        from .domains.stages import _iv_sweep_kwargs_items

        _apply_solver(study, stage)
        _apply_scene_stage_sampling(
            study,
            stage.get("sampling"),
            handles_by_name=handles_by_name,
            stage_kind=kind,
        )
        study.stages.add_iv_sweep(**dict(_iv_sweep_kwargs_items(stage, stage_id=stage_id)))
        return

    if kind == "bias_current_sweep":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "schema_version", "currents_a", "transient_discard_s",
                "window_duration_s", "circuit_id", "record_psd",
                "record_vortex_core", "sampling",
            },
        )
        from .domains.stages import _bias_current_sweep_kwargs_items

        _apply_solver(study, stage)
        _apply_scene_stage_sampling(
            study,
            stage.get("sampling"),
            handles_by_name=handles_by_name,
            stage_kind=kind,
        )
        study.stages.add_bias_current_sweep(
            **dict(_bias_current_sweep_kwargs_items(stage, stage_id=stage_id))
        )
        return

    if kind == "rf_frequency_sweep":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "schema_version", "frequencies_hz", "rf_power_dbm",
                "circuit_id", "field_vector_T", "field_schedule_t",
                "dc_bias_current", "transient_cycles", "average_cycles",
                "lockin_demodulation", "record_spatial_fft_snapshots", "sampling",
            },
        )
        from .domains.stages import _rf_frequency_sweep_kwargs_items

        _apply_solver(study, stage)
        _apply_scene_stage_sampling(
            study,
            stage.get("sampling"),
            handles_by_name=handles_by_name,
            stage_kind=kind,
        )
        study.stages.add_rf_frequency_sweep(
            **dict(_rf_frequency_sweep_kwargs_items(stage, stage_id=stage_id))
        )
        return

    if kind == "save_state":
        _reject_unrendered_scene_stage_fields(
            stage, kind=kind, rendered_fields={"artifact_name", "format", "dataset"}
        )
        ss_kw: dict[str, object] = {}
        for key in ("artifact_name", "format", "dataset"):
            val = _text(stage.get(key))
            if val:
                ss_kw[key] = val
        study.stages.add_stage(world.save_state_stage(**ss_kw), **stage_id_kw)  # type: ignore[arg-type]
        return

    if kind == "load_state":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"artifact_name", "state_path", "format", "dataset", "sample_index"},
        )
        ls_kw: dict[str, object] = dict(stage_id_kw)
        for key in ("artifact_name", "state_path", "format", "dataset"):
            val = _text(stage.get(key))
            if val:
                ls_kw[key] = val
        s_idx = _non_negative_int(stage.get("sample_index"))
        if s_idx is not None:
            ls_kw["sample_index"] = s_idx
        study.stages.add_load_state(**ls_kw)
        return

    if kind == "set_transport_current":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"module_id", "terminal_outward_current_density_Apm2"},
        )
        mid = _text(stage.get("module_id"))
        vals = stage.get("terminal_outward_current_density_Apm2")
        if not mid or not isinstance(vals, Mapping):
            raise ValueError(
                f"SceneDocument stages[{index}] set_transport_current requires a module and current map"
            )
        study.stages.set_transport_current(
            module_id=mid,
            terminal_outward_current_density_Apm2=dict(vals),
            **stage_id_kw,
        )
        return

    if kind == "set_spin_torque_enabled":
        _reject_unrendered_scene_stage_fields(
            stage, kind=kind, rendered_fields={"module_id", "enabled"}
        )
        mid = _text(stage.get("module_id"))
        en = stage.get("enabled")
        if not mid or not isinstance(en, bool):
            raise ValueError(
                f"SceneDocument stages[{index}] set_spin_torque_enabled requires module_id and bool enabled"
            )
        study.stages.set_spin_torque_enabled(module_id=mid, enabled=en, **stage_id_kw)
        return

    if kind == "add_field_drive":
        _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"drive"})
        drv = stage.get("drive")
        if not isinstance(drv, Mapping):
            raise ValueError(f"SceneDocument stages[{index}] add_field_drive requires drive")
        study.stages.add_field_drive(_build_regional_field_drive(drv), **stage_id_kw)
        return

    if kind == "add_mask_field_drive":
        _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"drive"})
        drv = stage.get("drive")
        if not isinstance(drv, Mapping):
            raise ValueError(f"SceneDocument stages[{index}] add_mask_field_drive requires drive")
        antenna = _build_mask_antenna(drv, source_root=source_root)
        study.stages.add_field_drive(antenna, **stage_id_kw)
        return

    if kind == "update_mask_field_drive":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"drive_id", "term", "mask_parameters", "time_parameters"},
        )
        drive_id = _text(stage.get("drive_id"))
        if not drive_id:
            raise ValueError(f"SceneDocument stages[{index}] update_mask_field_drive requires drive_id")
        up_kw: dict[str, object] = dict(stage_id_kw)
        if stage.get("term") is not None:
            up_kw["term"] = stage["term"]
        if isinstance(stage.get("mask_parameters"), Mapping):
            up_kw["mask_parameters"] = {
                str(k): float(v) for k, v in stage["mask_parameters"].items()  # type: ignore[union-attr]
            }
        if isinstance(stage.get("time_parameters"), Mapping):
            up_kw["time_parameters"] = {
                str(k): float(v) for k, v in stage["time_parameters"].items()  # type: ignore[union-attr]
            }
        study.stages.update_field_drive(drive_id, **up_kw)
        return

    if kind == "remove_field_drive":
        _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"drive_id"})
        drive_id = _text(stage.get("drive_id"))
        if not drive_id:
            raise ValueError(f"SceneDocument stages[{index}] remove_field_drive requires drive_id")
        study.stages.remove_field_drive(drive_id, **stage_id_kw)
        return

    if kind == "table_autosave":
        _reject_unrendered_scene_stage_fields(
            stage, kind=kind, rendered_fields={"enabled", "table_autosave"}
        )
        en = stage.get("enabled", True)
        if not isinstance(en, bool):
            raise ValueError("SceneDocument table_autosave enabled must be boolean")
        if en:
            table = stage.get("table_autosave")
            if not isinstance(table, Mapping):
                raise ValueError(f"SceneDocument stages[{index}] table_autosave requires settings")
            _reject_unrendered_scene_nested_fields(
                table,
                context="table_autosave",
                rendered_fields={
                    "kind", "table_id", "every_steps", "sample_period_s",
                    "sample_period_policy", "resolved_sample_period_s", "quantities",
                },
            )
            if table.get("table_id", "default") != "default":
                raise ValueError(
                    "SceneDocument table_autosave custom table_id is not represented by the public scene DSL"
                )
            es = _positive_int(table.get("every_steps"))
            period = _requested_sampling_period_from_ir(dict(table), "sample_period_s")
            ta_kw: dict[str, object] = dict(stage_id_kw)
            if isinstance(table.get("quantities"), list):
                ta_kw["quantities"] = list(table["quantities"])
            if es is not None:
                study.stages.tableautosave(every_steps=es, **ta_kw)
            elif period is not None:
                study.stages.tableautosave(period, **ta_kw)
            else:
                raise ValueError(f"SceneDocument stages[{index}] table_autosave requires cadence")
        else:
            study.stages.tableautosave(enabled=False, **stage_id_kw)
        return

    if kind == "autosave":
        _reject_unrendered_scene_stage_fields(
            stage, kind=kind, rendered_fields={"enabled", "quantity", "output"}
        )
        en = stage.get("enabled", True)
        if not isinstance(en, bool):
            raise ValueError("SceneDocument autosave enabled must be boolean")
        quantity = _text(stage.get("quantity")) or None
        if en:
            output = stage.get("output")
            if not isinstance(output, Mapping):
                raise ValueError(f"SceneDocument stages[{index}] autosave requires output")
            _reject_unrendered_scene_nested_fields(
                output,
                context="autosave_output",
                rendered_fields={
                    "kind", "name", "every_seconds", "every_steps",
                    "sample_period_s", "sample_period_policy", "resolved_sample_period_s",
                },
            )
            out_name = _text(output.get("name")) or quantity
            every = _requested_sampling_period_from_ir(dict(output), "every_seconds")
            if not out_name or every is None:
                raise ValueError(f"SceneDocument stages[{index}] autosave requires name and cadence")
            study.stages.autosave(out_name, every=every, **stage_id_kw)
        else:
            study.stages.autosave(quantity, enabled=False, **stage_id_kw)
        return

    if kind == "fft_response":
        _reject_unrendered_scene_stage_fields(
            stage, kind=kind, rendered_fields={"enabled", "request"}
        )
        en = stage.get("enabled", True)
        if not isinstance(en, bool):
            raise ValueError("SceneDocument fft_response enabled must be boolean")
        if en:
            req = stage.get("request")
            if req is not None and not isinstance(req, Mapping):
                raise ValueError("SceneDocument fft_response request must be an object")
            req_map = dict(req) if isinstance(req, Mapping) else {}
            analysis = req_map.get("analysis", "gamma")
            if analysis == "finite_k":
                _reject_unrendered_scene_nested_fields(
                    req_map,
                    context="fft_response_request",
                    rendered_fields={
                        "schema_version", "analysis", "response_component",
                        "probe_count", "analysis_x_min_m", "analysis_x_max_m",
                        "thermal_sample_period_s", "thermal_warmup_s",
                    },
                )
                if req_map.get("schema_version", "spin_wave_response.request.v1") != "spin_wave_response.request.v1":
                    raise ValueError("unsupported finite-k request schema_version")
                model = FiniteKResponseAnalysis(
                    **{k: v for k, v in req_map.items() if k not in {"schema_version", "analysis"}}  # type: ignore[arg-type]
                )
                study.stages.fft_response(model, **stage_id_kw)
            elif analysis == "gamma":
                _reject_unrendered_scene_nested_fields(
                    req_map,
                    context="fft_response_request",
                    rendered_fields={
                        "schema_version", "analysis", "response_component",
                        "weighting", "detrend", "window", "susceptibility_floor_fraction",
                    },
                )
                if req_map.get("weighting", "Ms_times_lumped_volume") != "Ms_times_lumped_volume":
                    raise ValueError(
                        "SceneDocument fft_response weighting is not represented by the public scene DSL"
                    )
                fft_kw: dict[str, object] = dict(stage_id_kw)
                for key, default in (("detrend", "linear"), ("window", "hann")):
                    val = req_map.get(key, default)
                    if val != default:
                        fft_kw[key] = val
                floor = _finite_number(req_map.get("susceptibility_floor_fraction"))
                if floor is not None and floor != 1e-6:
                    fft_kw["susceptibility_floor_fraction"] = floor
                study.stages.fft_response(
                    str(req_map.get("response_component") or "my"),
                    **fft_kw,
                )
            else:
                raise ValueError(f"unsupported FFT response analysis '{analysis}'")
        else:
            study.stages.fft_response(enabled=False, **stage_id_kw)
        return

    if kind == "change_device":
        _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"device"})
        if stage_id is not None:
            raise ValueError(
                "SceneDocument change_device stage IDs cannot be replayed by the public DSL"
            )
        study.stages.change_device(_text(stage.get("device")) or "auto")
        return

    raise ValueError(
        f"SceneDocument stage kind {kind!r} cannot be captured by the canonical scene renderer"
    )


# ---------------------------------------------------------------------------
# Top-level in-memory materializer
# ---------------------------------------------------------------------------


def materialize_loaded_problem(
    doc_or_scene: AuthoringDoc | Mapping[str, object],
    *,
    source_root: str | Path | None = None,
    lightweight_assets: bool = False,
    include_authored_stages: bool = True,
    include_legacy_relax_stages: bool = True,
    source_preparation_assets: Mapping[str, object] | None = None,
    load_pinned_mesh: bool = True,
) -> LoadedProblem:
    """Materialize an ``AuthoringDoc`` or ``SceneDocument`` directly into a ``LoadedProblem``.

    Executes entirely in memory inside ``world.scoped_world_state(...)`` with
    zero temporary files and zero ``exec()`` calls, preserving all 9 domains
    and every ``world._build_problem`` invariant.
    """
    import fullmag.world as world
    from fullmag.meshing._curved_operations import requests_shell_build
    from fullmag.model.compute_resources import ComputeResources
    from fullmag.model.constraints import FrozenSpins
    from fullmag.model.energy import RotatedInterfacialDMI
    from fullmag.model.execution_profile import ExecutionProfile, ExecutionRequestLayer
    from fullmag.model.mechanics import (
        Elasticity,
        MagnetoelasticCoupling,
        MechanicalBoundaryCondition,
        MechanicalLoad,
        SchoenbergInterface,
        ObjectPiezoelectricModule,
        ElectricBoundary,
        acoustic_drive_from_ir,
    )
    from fullmag.model.output_storage import OutputStorage
    from fullmag.model.problem import ParallelExecutionPolicy
    from fullmag.model.selection import SelectionDefinition
    from fullmag.runtime.execution_intent import validate_execution_intent_fields
    from fullmag.runtime.loader import LoadedProblem, LoadedStage
    from fullmag.runtime.scene_document import (
        _decode_oersted_field,
        _decode_spin_torque,
        build_builder_from_scene_document,
    )
    from fullmag.runtime.thermal_noise_authoring import canonical_thermal_noise
    from .domains.antennas_fields import (
        _ANTENNA_SCENE_COLLECTIONS,
        _source_preparation_from_capture,
    )
    from .domains.geometry_materials import (
        _is_object_alpha_function,
        _is_object_anisotropy_axis_field,
        _physics_stack_cubic_params,
        _physics_stack_uniaxial_params,
        _resolve_geometry_dmi_selection,
        _resolve_initial_magnetization_selection,
    )
    from .domains.mesh_workflow import (
        _automatic_mesh_body_ids,
        _render_universe_kwargs,
        _render_universe_mesh_kwargs,
    )
    from .domains.outputs_monitors import _requested_sampling_period_from_ir
    from .domains.runtime_solver import _validate_fem_bb_preconditioner
    from .domains.stages import (
        _enabled_scene_stages,
        _parse_stage_external_field,
        _scene_antenna_stage_sequence,
    )
    from .extractors import (
        _compute_resources_values,
        _execution_profile_values,
        _fem_demag_solver_policy_from_value,
    )

    if isinstance(doc_or_scene, AuthoringDoc):
        builder = _builder_from_authoring_doc(doc_or_scene)
        if include_authored_stages and _scene_pipeline_contains_macro(
            builder.get("study_pipeline")
        ):
            raise ValueError(
                "scene_document_macro_requires_shared_study_pipeline_materializer: "
                "render the SceneDocument through the shared execution pipeline"
            )
    elif isinstance(doc_or_scene, Mapping):
        scene = copy.deepcopy(dict(doc_or_scene))
        if include_authored_stages:
            study_map = scene.get("study")
            if isinstance(study_map, Mapping) and study_map.get("study_pipeline") is None:
                pipeline = _flat_pipeline_for_stage_magnetization(study_map)
                if pipeline is not None:
                    scene["study"] = {**study_map, "study_pipeline": pipeline}
        builder = build_builder_from_scene_document(scene, source_root=source_root)
        if include_authored_stages and _scene_pipeline_contains_macro(
            builder.get("study_pipeline")
        ):
            raise ValueError(
                "scene_document_macro_requires_shared_study_pipeline_materializer: "
                "render the SceneDocument through the shared execution pipeline"
            )
    else:
        raise TypeError("materialize_loaded_problem expects an AuthoringDoc or SceneDocument mapping")

    # Resolve source_root (respecting single immutable source_preparation closure if given)
    if source_preparation_assets:
        roots = {
            _source_preparation_from_capture(
                {"asset_id": key, "content_sha256": record["sha256"]},  # type: ignore[index]
                source_preparation_assets,
            )[1]
            for key, record in source_preparation_assets.items()
        }
        if len(roots) != 1:
            raise ValueError(
                "source preparation export requires one observed source closure"
            )
        closure_root = next(iter(roots)).resolve()
        if source_root is not None and Path(source_root).resolve() != closure_root:
            raise ValueError(
                "source preparation scene capture root differs from immutable input closure"
            )
        resolved_root = closure_root
    else:
        resolved_root = (
            Path(source_root).resolve() if source_root is not None else Path.cwd().resolve()
        )

    # Review Focus #3: ALWAYS validate pinned FEM mesh containment AND schema contract
    # before touching world state (for both SceneDocument and AuthoringDoc).
    persisted_mesh = builder.get("fem_domain_mesh")
    validated_persisted_mesh: dict[str, object] | None = None
    resolved_pinned_mesh_path: Path | None = None
    if persisted_mesh is not None:
        if not isinstance(persisted_mesh, Mapping):
            raise ValueError("fem_domain_mesh must be an object")
        resolved_pinned_mesh_path = resolve_pinned_fem_mesh_source(
            persisted_mesh, source_root=resolved_root
        )
        mesh_context = (
            "AuthoringDoc.mesh.fem_domain_mesh"
            if isinstance(doc_or_scene, AuthoringDoc)
            else "SceneDocument.study.fem_domain_mesh"
        )
        validated_persisted_mesh = validate_fem_domain_mesh_reference(
            persisted_mesh, context=mesh_context
        )
        if any(
            str(value).strip().lower() == "fdm"
            for value in (builder.get("requested_backend"), builder.get("backend"))
            if value is not None
        ):
            raise ValueError("fem_domain_mesh requires the FEM backend")

    with world.scoped_world_state(
        source_root=resolved_root,
        lightweight_assets=lightweight_assets,
    ):
        study = world.study(str(builder.get("study_name") or "scene_document"))

        # 1. Runtime & execution selection
        profile, layers = _execution_profile_values(builder, context="builder")
        resources = _compute_resources_values(builder, context="builder")
        backend = str(builder.get("backend") or builder.get("requested_backend") or "auto")
        mode = str(builder.get("requested_mode") or "strict")
        device = str(builder.get("requested_device") or "auto")
        precision = str(
            builder.get("requested_precision")
            or builder.get("execution_precision")
            or "double"
        )
        if profile is not None:
            resolved_profile = (
                ExecutionProfile.from_ir(profile) if isinstance(profile, Mapping) else profile
            )
            resolved_layers = [
                ExecutionRequestLayer.from_ir(layer) if isinstance(layer, Mapping) else layer
                for layer in layers
            ]
            study.execution_profile(resolved_profile, layers=resolved_layers)
        else:
            study.engine(backend)
            study.mode(mode)
            if device != "auto" or precision != "double":
                study.device(device, precision=precision)
            cpu_threads = _positive_int(builder.get("cpu_threads"))
            if cpu_threads is not None:
                study.threads(cpu_threads)

        parallel_policy = builder.get("parallel_execution")
        if isinstance(parallel_policy, Mapping):
            study.parallel_execution(ParallelExecutionPolicy.from_ir(parallel_policy))
        if resources is not None:
            resolved_resources = (
                ComputeResources.from_ir(resources) if isinstance(resources, Mapping) else resources
            )
            study.resources(resolved_resources)
        demag_policy = _fem_demag_solver_policy_from_value(
            builder.get("fem_demag_solver_policy"),
            context="builder.fem_demag_solver_policy",
        )
        if demag_policy is not None:
            if isinstance(demag_policy, Mapping):
                study.fem_demag_solver(**demag_policy)
            else:
                study.fem_demag_solver(
                    solver=demag_policy.solver,
                    preconditioner=demag_policy.preconditioner,
                    rtol=demag_policy.rtol,
                    atol=demag_policy.atol,
                    max_iterations=demag_policy.max_iterations,
                    print_level=demag_policy.print_level,
                    gpu_strategy=demag_policy.gpu_strategy,
                    newton_workspace_bytes=demag_policy.newton_workspace_bytes,
                )

        initial_intent = validate_execution_intent_fields(builder, context="builder")
        _apply_execution_intent(study, initial_intent)

        if builder.get("fem_magnetization_order") is not None:
            study.fem_magnetization_order(builder["fem_magnetization_order"])
        if builder.get("fem_p2_formulation") is not None:
            study.fem_p2_formulation(builder["fem_p2_formulation"])
        if builder.get("fem_geometry_order") is not None:
            study.fem_geometry_order(builder["fem_geometry_order"])
        bb_policy = _validate_fem_bb_preconditioner(builder.get("fem_bb_preconditioner"))
        if bb_policy is not None:
            study.fem_bb_preconditioner(bb_policy)

        raw_storage = builder.get("output_storage")
        if isinstance(raw_storage, Mapping):
            study.storage(OutputStorage.from_ir(raw_storage))

        if builder.get("pbc") is not None:
            pbc_kw = _pbc_kwargs_from_value(builder["pbc"])
            if pbc_kw is not None:
                study.pbc(**pbc_kw)

        if "shared_domain_mesh_source" in builder:
            from fullmag.runtime.domain_mesh_source import (
                normalize_shared_domain_mesh_source,
            )

            dm_src = normalize_shared_domain_mesh_source(builder["shared_domain_mesh_source"])
            if dm_src["kind"] == "explicit":
                study.domain_mesh(
                    dm_src["source"],
                    region_markers=dm_src["region_markers"],
                    object_region_markers=dm_src.get("object_region_markers"),
                    marker_owners=dm_src.get("marker_owners"),
                )

        solver = builder.get("solver")
        if isinstance(solver, Mapping):
            _apply_solver(study, solver)

        # 2. Geometries, materials, physics_stack, magnetization, absorbing boundary, per-object mesh
        objects = builder.get("geometries")
        if not isinstance(objects, list) or not objects:
            raise ValueError("SceneDocument export requires at least one geometry object.")

        object_names_by_id: dict[str, str] = {}
        for raw_object in objects:
            if not isinstance(raw_object, Mapping):
                continue
            oid = raw_object.get("object_id") or raw_object.get("id")
            obj_name = raw_object.get("name") or oid
            if obj_name is not None:
                for alias in (oid, raw_object.get("id"), raw_object.get("region_name")):
                    if alias is not None:
                        object_names_by_id[str(alias)] = str(obj_name)

        is_pure_fdm = backend.lower() == "fdm"
        has_pinned_domain_mesh = isinstance(persisted_mesh, Mapping)
        raw_mesh = builder.get("mesh")
        global_fem_mesh_kwargs = (
            _extract_global_mesh_defaults_kwargs(raw_mesh, source_root=resolved_root)
            if isinstance(raw_mesh, Mapping) and not is_pure_fdm
            else {}
        )

        fdm = builder.get("fdm")
        fdm_configured_default = False
        if isinstance(fdm, Mapping):
            fdm_configured_default = _apply_fdm(
                study,
                fdm,
                object_names_by_id=object_names_by_id,
                carries_fem_mesh_controls=bool(global_fem_mesh_kwargs),
            )
        fdm_per_magnet = (
            fdm.get("per_magnet") or fdm.get("per_object_grid")
            if isinstance(fdm, Mapping)
            else None
        )

        handles_by_name: dict[str, Any] = {}
        handles_by_id: dict[str, Any] = {}
        shell_build = False
        mechanics_handles_by_id: dict[str, Any] = {}
        base_alpha_by_id: dict[str, float] = {}
        initial_state_override = (
            builder.get("initial_state")
            if isinstance(builder.get("initial_state"), Mapping)
            else None
        )

        for index, raw_object in enumerate(objects):
            if not isinstance(raw_object, Mapping):
                raise ValueError(f"SceneDocument geometry {index} must be an object.")
            role = str(raw_object.get("role") or "magnet").lower()
            geom_key = raw_object.get("geometry_name")
            name = str(raw_object.get("name") or raw_object.get("id") or f"object_{index}")
            object_id = str(raw_object.get("object_id") or raw_object.get("id") or name)
            shape = _build_shape(raw_object, source_root=resolved_root)

            if role != "magnet":
                if role == "antenna":
                    study.antenna_object(
                        shape, name=name, object_id=object_id, geometry_name=geom_key
                    )
                elif role == "solid":
                    solid_handle = study.solid(
                        shape, name=name, object_id=object_id, geometry_name=geom_key
                    )
                    mechanics_handles_by_id[object_id] = solid_handle
                else:
                    study.geometry_object(
                        shape, name=name, type=role, object_id=object_id, geometry_name=geom_key
                    )
                obj_mesh = raw_object.get("mesh")
                if isinstance(obj_mesh, Mapping):
                    _apply_mesh_workflow(
                        study.objects.mesh.by_id(object_id),
                        obj_mesh,
                        source_root=resolved_root,
                        has_pinned_domain_mesh=has_pinned_domain_mesh,
                        is_pure_fdm=is_pure_fdm,
                    )
                continue

            handle = study.geometry(
                shape, name=name, object_id=object_id, geometry_name=geom_key
            )
            handles_by_name[name] = handle
            handles_by_id[object_id] = handle
            mechanics_handles_by_id[object_id] = handle

            material = raw_object.get("material")
            physics_stack = raw_object.get("physics_stack")
            if isinstance(material, Mapping):
                for key in ("Ms", "Aex", "alpha"):
                    val = _finite_number(material.get(key))
                    if val is None:
                        continue
                    setattr(handle, key, val)
                    if key == "alpha":
                        base_alpha_by_id[object_id] = val
                # Legacy material-only anisotropy fallback ONLY when physics_stack is absent
                if not isinstance(physics_stack, list):
                    ku1_raw = _finite_number(material.get("Ku1"))
                    ku2_raw = _finite_number(material.get("Ku2"))
                    if (ku1_raw is not None and ku1_raw != 0.0) or (ku2_raw is not None and ku2_raw != 0.0):
                        if ku1_raw is not None:
                            handle.Ku1 = ku1_raw
                        if ku2_raw is not None and ku2_raw != 0.0:
                            handle.Ku2 = ku2_raw
                        u_vec = _vec3(material.get("anisU") or material.get("anis_u"))
                        if u_vec is not None:
                            handle.anisU = u_vec
                    kc_vals = (
                        _finite_number(material.get("Kc1")),
                        _finite_number(material.get("Kc2")),
                        _finite_number(material.get("Kc3")),
                    )
                    if any(v is not None and v != 0.0 for v in kc_vals):
                        for key, val in zip(("Kc1", "Kc2", "Kc3"), kc_vals):
                            if val is not None:
                                setattr(handle, key, val)
                        for v_key, alias in (("anisC1", "anis_c1"), ("anisC2", "anis_c2")):
                            vec = _vec3(material.get(v_key) or material.get(alias))
                            if vec is not None:
                                setattr(handle, v_key, vec)

            dmi_selection = _resolve_geometry_dmi_selection(
                physics_stack,
                material=material if isinstance(material, Mapping) else None,
            )
            normalized_stack = dmi_selection["physics_stack"]  # type: ignore[assignment]
            dmi_val = dmi_selection["dind"]
            if dmi_val is not None:
                handle.Dind = float(dmi_val)  # type: ignore[arg-type]
                dmi_normal_field = dmi_selection.get("dmi_interface_normal_field")
                if isinstance(dmi_normal_field, Mapping):
                    handle.dmi_interface_normal = _build_material_parameter_field(  # type: ignore[assignment]
                        dmi_normal_field
                    )
                else:
                    dmi_normal = dmi_selection["dmi_interface_normal"]
                    if dmi_normal is not None:
                        handle.dmi_interface_normal = tuple(dmi_normal)  # type: ignore[arg-type]
            bulk_dmi_val = dmi_selection["dbulk"]
            if bulk_dmi_val is not None:
                handle.Dbulk = float(bulk_dmi_val)  # type: ignore[arg-type]
            uniaxial = _physics_stack_uniaxial_params(normalized_stack)
            if uniaxial is not None:
                handle.Ku1 = uniaxial["ku1"]
                if uniaxial["ku2"] != 0.0:
                    handle.Ku2 = uniaxial["ku2"]
                axis_field = uniaxial.get("axis_field")
                if isinstance(axis_field, Mapping):
                    handle.anisU = _build_material_parameter_field(axis_field)  # type: ignore[assignment]
                else:
                    handle.anisU = tuple(uniaxial["axis"])
            cubic = _physics_stack_cubic_params(normalized_stack)
            if cubic is not None:
                handle.Kc1 = cubic["kc1"]
                handle.Kc2 = cubic["kc2"]
                handle.Kc3 = cubic["kc3"]
                handle.anisC1 = tuple(cubic["axis1"])
                handle.anisC2 = tuple(cubic["axis2"])

            init_selection = _resolve_initial_magnetization_selection(
                raw_object.get("magnetization"),
                initial_state_override=initial_state_override,
                magnet_name=name,
                object_id=object_id,
            )
            if init_selection is not None:
                if init_selection.get("kind") == "initial_state_file":
                    raw_state_path = str(init_selection["source_path"])
                    state_path_obj = Path(raw_state_path)
                    resolved_state_path = (
                        state_path_obj
                        if state_path_obj.is_absolute()
                        else (resolved_root / state_path_obj).resolve()
                    )
                    load_kw: dict[str, object] = {}
                    fmt = init_selection.get("format")
                    if isinstance(fmt, str) and fmt:
                        load_kw["format"] = fmt
                    ds = init_selection.get("dataset")
                    if isinstance(ds, str) and ds:
                        load_kw["dataset"] = ds
                    s_idx = init_selection.get("sample_index")
                    if isinstance(s_idx, int) and s_idx >= 0:
                        load_kw["sample"] = s_idx
                    handle.m.loadfile(resolved_state_path, **load_kw)  # type: ignore[arg-type]
                elif isinstance(init_selection.get("magnetization"), Mapping):
                    mag_obj = _build_magnetization(
                        init_selection["magnetization"],  # type: ignore[arg-type]
                        source_root=resolved_root,
                    )
                    if mag_obj is not None:
                        handle.m = mag_obj

            _apply_absorbing_boundary(handle, raw_object.get("absorbing_boundary"))

            obj_mesh = raw_object.get("mesh")
            applied_mesh = False
            if isinstance(obj_mesh, Mapping):
                applied_mesh = _apply_mesh_workflow(
                    handle.mesh,
                    obj_mesh,
                    source_root=resolved_root,
                    has_pinned_domain_mesh=has_pinned_domain_mesh,
                    is_pure_fdm=is_pure_fdm,
                )
                if obj_mesh.get("mode") != "inherit":
                    shell_build = shell_build or requests_shell_build(
                        obj_mesh, raw_mesh if isinstance(raw_mesh, Mapping) else {}
                    )
            if not applied_mesh and isinstance(fdm_per_magnet, Mapping):
                raw_grid = fdm_per_magnet.get(name) or fdm_per_magnet.get(object_id)
                if isinstance(raw_grid, Mapping):
                    cell = _vec3(raw_grid.get("cell"))
                    if cell is not None:
                        handle.mesh(cell_size=cell)

        # 3. Regions & object-owned material parameter fields
        region_handles: dict[tuple[str, str], Any] = {}
        for raw_object in objects:
            if not isinstance(raw_object, Mapping):
                continue
            oid = str(raw_object.get("object_id") or raw_object.get("id") or raw_object.get("name") or "")
            obj_name = str(raw_object.get("name") or oid)
            handle = handles_by_id.get(oid)
            if handle is None:
                continue
            raw_regions = raw_object.get("object_regions") or raw_object.get("regions") or []
            live_region_ids = {
                str(r.get("region_id") or r.get("id"))
                for r in raw_regions
                if isinstance(r, Mapping) and (r.get("region_id") or r.get("id"))
            } if isinstance(raw_regions, list) else set()
            allocated_ids = raw_object.get("allocated_region_ids")
            if isinstance(allocated_ids, list):
                for raw_alloc in allocated_ids:
                    alloc_id = str(raw_alloc)
                    if alloc_id and alloc_id not in live_region_ids:
                        handle.regions.reserve_id(alloc_id)
            if isinstance(raw_regions, list):
                for reg in raw_regions:
                    if not isinstance(reg, Mapping):
                        continue
                    reg_id = reg.get("region_id") or reg.get("id")
                    reg_name = str(reg.get("name") or reg_id or "region")
                    reg_shape = _build_region_shape(
                        dict(reg["shape"]), source_root=resolved_root
                    )
                    reg_h = handle.add_region(
                        reg_name,
                        reg_shape,
                        region_id=str(reg_id) if reg_id is not None else None,
                        frame=str(reg.get("frame") or "object"),
                        enabled=bool(reg.get("enabled", True)),
                        priority=int(reg.get("priority", 0)),
                        realization_policy=str(reg.get("realization_policy") or "inherit"),
                    )
                    if reg_h.region_id:
                        region_handles[(oid, reg_h.region_id)] = reg_h
                    for ov in reg.get("material_overrides") or []:
                        if not isinstance(ov, Mapping):
                            continue
                        raw_val = ov.get("value")
                        field_val = (
                            _build_material_parameter_field(raw_val)
                            if isinstance(raw_val, Mapping)
                            else raw_val
                        )
                        reg_h.set_material(
                            str(ov["parameter"]),
                            field_val,
                            priority=int(ov.get("priority", 0)),
                            conflict_policy=str(ov.get("conflict_policy") or "error"),
                        )
                    if isinstance(reg.get("material_transition"), Mapping):
                        mt = reg["material_transition"]
                        mt_kind = str(mt["kind"])
                        mt_kw: dict[str, object] = {"kind": mt_kind}
                        if mt_kind != "sharp":
                            mt_kw["scope"] = str(mt.get("scope") or "boundary")
                        if mt.get("cells") is not None:
                            mt_kw["cells"] = int(mt["cells"])
                        if mt.get("width") is not None:
                            mt_kw["width"] = float(mt["width"])
                        reg_h.material_transition(**mt_kw)
                    if isinstance(reg.get("mesh_policy"), Mapping):
                        raw_mp = reg["mesh_policy"]
                        mp_kw = {
                            k: raw_mp[k]
                            for k in (
                                "maximum_element_size",
                                "minimum_element_size",
                                "transition_distance",
                                "order",
                            )
                            if raw_mp.get(k) is not None
                        }
                        if mp_kw:
                            reg_h.mesh(**mp_kw)
                    if isinstance(reg.get("texture_override"), Mapping):
                        tex_ov = reg["texture_override"]
                        init_m = tex_ov.get("initial_magnetization")
                        if isinstance(init_m, Mapping):
                            tex_obj = _build_magnetization(init_m, source_root=resolved_root)
                            if tex_obj is not None:
                                reg_h.texture = tex_obj
            for field_entry in raw_object.get("material_parameter_fields") or []:
                if not isinstance(field_entry, Mapping):
                    continue
                raw_val = field_entry.get("value")
                field_val = (
                    _build_material_parameter_field(raw_val)
                    if isinstance(raw_val, Mapping)
                    else raw_val
                )
                if _is_object_alpha_function(dict(field_entry), magnet_name=obj_name):
                    handle.alpha = field_val
                    continue
                if _is_object_anisotropy_axis_field(dict(field_entry), magnet_name=obj_name):
                    handle.anisU = field_val
                    continue
                target_region = None
                if field_entry.get("region_id"):
                    target_region = region_handles.get((oid, str(field_entry["region_id"])))
                handle.set_material_field(
                    str(field_entry["parameter"]),
                    field_val,
                    assignment_id=(
                        str(field_entry["assignment_id"])
                        if field_entry.get("assignment_id")
                        else None
                    ),
                    region=target_region,
                    priority=int(field_entry.get("priority", 0)),
                    conflict_policy=str(field_entry.get("conflict_policy") or "error"),
                )
            for raw_vf in raw_object.get("voronoi_fields") or []:
                if not isinstance(raw_vf, Mapping):
                    continue
                handle.material_fields.add(_build_voronoi_parameter_field(raw_vf))

        # 4. Global energy terms (exchange, demag, thermal noise, rotated DMI)
        if builder.get("exchange_enabled") is False:
            study.disable_exchange()
        demag_realization = builder.get("demag_realization")
        if isinstance(demag_realization, str) and demag_realization.strip():
            study.demag(realization=demag_realization.strip())
        if builder.get("demag_enabled") is False:
            study.disable_demag()
        thermal = canonical_thermal_noise(builder.get("thermal_noise"))
        if thermal is not None:
            tn_kw: dict[str, object] = {"temperature": float(thermal["temperature"])}
            if "seed" in thermal:
                tn_kw["seed"] = int(thermal["seed"])
            study.thermal_noise(**tn_kw)
        rot_dmi = _finite_number(builder.get("rotated_interfacial_dmi"))
        if rot_dmi is not None:
            rot_ids = builder.get("rotated_interfacial_dmi_object_ids")
            study.terms.add(
                RotatedInterfacialDMI(
                    D=rot_dmi,
                    object_ids=tuple(str(i) for i in rot_ids) if rot_ids else None,  # type: ignore[union-attr]
                )
            )

        # 5. Universe, global object mesh defaults, universe mesh, pinned FEM domain mesh
        universe = builder.get("universe")
        if isinstance(universe, Mapping):
            u_kwargs = _render_universe_kwargs(dict(universe))
            if u_kwargs:
                study.universe(**u_kwargs)
        if global_fem_mesh_kwargs:
            study.objects.mesh.defaults(**global_fem_mesh_kwargs)
        elif isinstance(raw_mesh, Mapping) and not fdm_configured_default:
            global_cell = _vec3(raw_mesh.get("cell_size"))
            if global_cell is not None:
                study.objects.mesh.defaults(cell_size=global_cell)
        if isinstance(universe, Mapping):
            um_kwargs = _render_universe_mesh_kwargs(dict(universe), backend=backend)
            if um_kwargs:
                study.universe.mesh(**um_kwargs)
        automatic = builder.get("automatic_mesh")
        if isinstance(automatic, Mapping):
            selected, forced = _automatic_mesh_body_ids(automatic)
            airbox = automatic.get("airbox")
            if isinstance(airbox, Mapping):
                study.airbox.auto(True, **dict(airbox))
            for object_id in selected:
                study.objects.mesh.by_id(object_id).auto(True, force=object_id in forced)
        if (
            validated_persisted_mesh is not None
            and resolved_pinned_mesh_path is not None
            and load_pinned_mesh
        ):
            study.mesh.load(
                resolved_pinned_mesh_path,
                expected_sha256=str(validated_persisted_mesh["sha256"]),
                build_requested=bool(validated_persisted_mesh["build_requested"]),
            )
        # A pinned load restores the flag recorded at save time. A later
        # explicit Build is a separate command on that same verified mesh.
        if shell_build and (validated_persisted_mesh is None or (
            isinstance(raw_mesh, Mapping) and raw_mesh.get("build_requested")
            and not validated_persisted_mesh["build_requested"]
        )):
            study.build_mesh()

        # 6. Mechanics (elasticity, magnetoelasticity, acoustic drives, mechanical BCs)
        for mod in builder.get("elasticity_modules") or []:
            if not isinstance(mod, Mapping):
                continue
            oid = str(mod.get("object_id") or "")
            target_h = mechanics_handles_by_id.get(oid)
            if target_h is None:
                raise ValueError(f"elasticity module references unknown object_id {oid!r}")
            _, _, target_h.elasticity = Elasticity.from_module_ir(mod)
        for mod in builder.get("magnetoelastic_modules") or []:
            if not isinstance(mod, Mapping):
                continue
            oid = str(mod.get("object_id") or "")
            target_h = handles_by_id.get(oid)
            if target_h is None:
                raise ValueError(f"magnetoelastic module references unknown object_id {oid!r}")
            _, _, target_h.magnetoelastic = MagnetoelasticCoupling.from_module_ir(mod)
        for drv in builder.get("acoustic_drives") or []:
            if isinstance(drv, Mapping):
                oid = str(drv.get("object_id") or "")
                if oid not in mechanics_handles_by_id:
                    raise ValueError(
                        f"acoustic drive references unknown or non-mechanical object_id {oid!r}"
                    )
                study.acoustic_drives._register(acoustic_drive_from_ir(drv))
        for bc in builder.get("mechanical_bcs") or []:
            if isinstance(bc, Mapping):
                study.add_mechanical_bc(MechanicalBoundaryCondition.from_ir(bc))
        for iface in builder.get("mechanical_interfaces") or []:
            if isinstance(iface, Mapping):
                study.add_mechanical_interface(SchoenbergInterface.from_ir(iface))
        for load in builder.get("mechanical_loads") or []:
            study.add(MechanicalLoad.from_scene(load))
        for mod in builder.get("piezoelectric_modules") or []:
            if not isinstance(mod, Mapping):
                continue
            oid = str(mod.get("object_id") or "")
            target_h = mechanics_handles_by_id.get(oid)
            if target_h is None:
                raise ValueError(f"piezoelectric module references unknown object_id {oid!r}")
            target_h.piezoelectricity = ObjectPiezoelectricModule.from_ir(mod).piezoelectricity
        for bc in builder.get("electric_bcs") or []:
            if isinstance(bc, Mapping):
                study.add_electric_bc(ElectricBoundary.from_ir(bc))
        _apply_mtj_builder_collections(study, builder)

        # 7. Current modules, antenna port modes, spin transports, field drives, Oersted, spin torques, couplings, monitors
        for mod in builder.get("current_modules") or []:
            if isinstance(mod, Mapping):
                _apply_current_module(study, mod)
        for mode_item in builder.get("antenna_port_modes") or []:
            if isinstance(mode_item, Mapping):
                study.add_antenna_port_mode(port_mode=_build_antenna_port_mode(mode_item))
        for st_item in builder.get("spin_transports") or []:
            if isinstance(st_item, Mapping):
                study.spin_transport(_build_spin_transport(st_item))
        for fd_item in builder.get("field_drives") or []:
            if isinstance(fd_item, Mapping):
                study.field_drives.add(_build_regional_field_drive(fd_item))
        for oe_item in builder.get("oersted_terms") or []:
            if isinstance(oe_item, Mapping):
                study.oersted(_decode_oersted_field(oe_item))
        for torque_item in builder.get("spin_torques") or []:
            if isinstance(torque_item, Mapping):
                study.spin_torque(_decode_spin_torque(torque_item))
        for coupling_item in builder.get("couplings") or []:
            if isinstance(coupling_item, Mapping):
                _apply_coupling(
                    study,
                    coupling_item,
                    handles_by_id=handles_by_id,
                    handles_by_name=handles_by_name,
                    region_handles=region_handles,
                )
        for monitor_item in builder.get("planar_monitors") or []:
            if isinstance(monitor_item, Mapping):
                _apply_planar_monitor(study, monitor_item)
        from fullmag.model.texture_monitor import TextureMonitor
        for monitor_item in builder.get("texture_monitors") or []:
            if not isinstance(monitor_item, Mapping):
                raise ValueError("SceneDocument.monitors.textures must contain objects")
            monitor = TextureMonitor.from_ir(monitor_item)
            _ensure_scene_texture_monitor(study, monitor)

        # Study-level table autosave (before stages so relax stages inherit if set)
        raw_table_au = builder.get("table_autosave")
        if isinstance(raw_table_au, Mapping):
            es = _positive_int(raw_table_au.get("every_steps"))
            sp = _requested_sampling_period_from_ir(dict(raw_table_au), "sample_period_s")
            ta_kw: dict[str, object] = {}
            if isinstance(raw_table_au.get("quantities"), list):
                ta_kw["quantities"] = list(raw_table_au["quantities"])
            if raw_table_au.get("table_id") not in (None, "default"):
                ta_kw["table_id"] = str(raw_table_au["table_id"])
            if es is not None:
                study.tableautosave(every_steps=es, **ta_kw)
            elif sp is not None:
                study.tableautosave(sp, **ta_kw)
            if isinstance(raw_table_au.get("expressions"), list):
                for expr in raw_table_au["expressions"]:
                    study.tableadd(str(expr))

        raw_exc = builder.get("excitation_analysis")
        if isinstance(raw_exc, Mapping):
            exc_kw: dict[str, object] = {
                "source": str(raw_exc["source"]),
                "method": str(raw_exc.get("method") or "source_k_profile"),
                "propagation_axis": tuple(float(c) for c in raw_exc["propagation_axis"]),  # type: ignore[union-attr]
                "samples": int(raw_exc.get("samples", 256)),
            }
            if raw_exc.get("k_max_rad_per_m") is not None:
                exc_kw["k_max_rad_per_m"] = float(raw_exc["k_max_rad_per_m"])
            study.spin_wave_excitation(**exc_kw)

        # 8. Selections, magnetization constraints, whole-study mask field drives, External field, Ordered Stages
        raw_selections = builder.get("selections")
        if raw_selections is not None and not isinstance(raw_selections, list):
            raise ValueError("SceneDocument.selections must be a list")
        typed_selections = tuple(
            SelectionDefinition.from_ir(item) for item in (raw_selections or [])
        )
        selections_by_id: dict[str, dict[str, object]] = {
            sel.selection_id: sel.expression.to_ir() for sel in typed_selections
        }

        raw_stages = builder.get("stages") or []
        authored_stages: list[dict[str, object]] = []
        if include_authored_stages:
            if not isinstance(raw_stages, list):
                raise ValueError("SceneDocument stages must be a list")
            authored_stages = _scene_antenna_stage_sequence(builder)
        enabled_stages = cast(list[dict[str, object]], _enabled_scene_stages(authored_stages))
        raw_pipeline = builder.get("study_pipeline")
        has_sweep_pipeline = include_authored_stages and _scene_pipeline_contains_sweep(raw_pipeline)
        from .domains.outputs_monitors import (
            _constraint_capable_stage_ids,
            _pipeline_constraint_capable_stage_ids,
        )

        emitted_constraint_stage_ids = _constraint_capable_stage_ids(enabled_stages)
        if has_sweep_pipeline:
            emitted_constraint_stage_ids |= _pipeline_constraint_capable_stage_ids(raw_pipeline)

        raw_constraints = builder.get("magnetization_constraints")
        if raw_constraints is not None and not isinstance(raw_constraints, list):
            raise ValueError("SceneDocument.magnetization_constraints must be a list")
        stage_scoped_constraints: list[tuple[Mapping[str, object], set[str]]] = []
        materialized_constraint_ids: set[str] = set()
        for raw_constraint in raw_constraints or []:
            if not isinstance(raw_constraint, Mapping):
                raise ValueError("SceneDocument.magnetization_constraints entries must be objects")
            c_stage_ids = _constraint_stage_ids(raw_constraint)
            if (
                c_stage_ids is None
                or not c_stage_ids
                or not all(sid in emitted_constraint_stage_ids for sid in c_stage_ids)
            ):
                c_obj = cast(
                    FrozenSpins,
                    _build_stage_frozen_spins(
                        raw_constraint,
                        selections_by_id=selections_by_id,
                        strip_stage_ids=False,
                    ),
                )
                world._state.current()._magnetization_constraints.append(c_obj)
                materialized_constraint_ids.add(c_obj.id)
            else:
                stage_scoped_constraints.append((raw_constraint, set(c_stage_ids)))

        external_field = builder.get("external_field")
        base_field = list(_vec3(external_field)) if _vec3(external_field) is not None else None
        defer_base_field = any(
            "external_field" in stage and stage["external_field"] is None
            for stage in enabled_stages
        )
        if not defer_base_field and has_sweep_pipeline and isinstance(raw_pipeline, Mapping):
            for top_node in raw_pipeline.get("nodes") or []:
                if (
                    isinstance(top_node, Mapping)
                    and top_node.get("enabled", True) is not False
                    and top_node.get("node_kind") == "primitive"
                    and isinstance(top_node.get("payload"), Mapping)
                    and "external_field" in top_node["payload"]
                    and top_node["payload"]["external_field"] is None
                ):
                    defer_base_field = True
                    break
        active_field = None if defer_base_field else base_field
        if active_field is not None:
            study.b_ext(active_field[0], active_field[1], active_field[2])

        # Whole-study mask field drives exist before stages (which may update/remove them)
        for m_drv in builder.get("mask_field_drives") or []:
            if isinstance(m_drv, Mapping):
                study.field_drives.add(_build_mask_antenna(m_drv, source_root=resolved_root))

        active_intent = dict(initial_intent)

        def _materialize_single_stage(
            stage: Mapping[str, object],
            *,
            index: int,
            inside_sweep: bool,
        ) -> None:
            nonlocal active_field
            active_intent.update(
                validate_execution_intent_fields(stage, context="SceneDocument stage")
            )
            _apply_execution_intent(study, active_intent)
            payload = dict(stage)
            kind = payload.get("kind")
            if "external_field" in payload and kind not in {"relax", "run"}:
                raise ValueError("stage external_field requires Run or Relax")
            cur_state = world._state.current()
            restore_sweep_b_ext: tuple[bool, Any] = (False, None)
            if inside_sweep:
                if "external_field" in payload:
                    desired_sweep_field = _parse_stage_external_field(payload.pop("external_field"))
                    if desired_sweep_field is not None:
                        restore_sweep_b_ext = (True, cur_state._b_ext)
                        cur_state._b_ext = (
                            desired_sweep_field[0],
                            desired_sweep_field[1],
                            desired_sweep_field[2],
                        )
            elif kind in {
                "relax", "run", "minimize", "eigenmodes", "frequency_response",
                "hysteresis", "iv_sweep", "bias_current_sweep", "rf_frequency_sweep",
            }:
                desired_field = _parse_stage_external_field(
                    payload.pop("external_field", base_field)
                )
                if desired_field != active_field:
                    if desired_field is None:
                        raise ValueError(
                            "canonical Python DSL cannot clear the external field after it has been set"
                        )
                    study.b_ext(desired_field[0], desired_field[1], desired_field[2])
                    active_field = desired_field
            batch = payload.pop("magnetization_assignments", None)
            payload.pop("stage_magnetization_assignments", None)
            if isinstance(batch, Mapping) and isinstance(batch.get("assignments"), list):
                for assignment in batch["assignments"]:
                    if not isinstance(assignment, Mapping):
                        continue
                    oid = str(assignment["object_id"])
                    rid = assignment.get("region_id")
                    init_val = assignment.get("initializer")
                    mag_obj = (
                        _build_magnetization(
                            init_val, source_root=resolved_root, as_texture=False
                        )
                        if isinstance(init_val, Mapping)
                        else None
                    )
                    if rid is not None:
                        reg_h = region_handles.get((oid, str(rid)))
                        if reg_h is None:
                            raise ValueError(
                                f"unknown magnetization assignment object {oid!r} region {rid!r}"
                            )
                        reg_h.texture = mag_obj
                    else:
                        mag_h = handles_by_id.get(oid)
                        if mag_h is None:
                            raise ValueError(
                                f"unknown magnetization assignment object {oid!r}"
                            )
                        mag_h.m = mag_obj
            damping = payload.pop("gilbert_damping_by_object", None) or {}
            if damping and payload.get("kind") != "run":
                raise ValueError("gilbert_damping_by_object requires a run stage")
            restore_alpha: list[tuple[Any, float]] = []
            if isinstance(damping, Mapping):
                for oid, alpha_val in damping.items():
                    h = handles_by_id.get(str(oid))
                    if h is None:
                        raise ValueError(
                            f"gilbert_damping_by_object references unknown magnetic object {oid!r}"
                        )
                    if _finite_number(alpha_val) is not None:
                        prev_alpha = base_alpha_by_id.get(str(oid), getattr(h, "_alpha_value", None))
                        h.alpha = float(alpha_val)  # type: ignore[arg-type]
                        if prev_alpha is not None:
                            restore_alpha.append((h, float(prev_alpha)))
            matched_stage_constraints: list[object] = []
            if kind in {"relax", "run", "minimize"}:
                raw_sid = payload.get("stage_id")
                if isinstance(raw_sid, str) and raw_sid.strip():
                    resolved_stage_id = raw_sid.strip()
                else:
                    existing_sids = {
                        st.stage_id for st in cur_state._declared_stages if st.stage_id
                    } | set(cur_state._used_pipeline_node_ids)
                    prefix = "run" if kind == "run" else "relax"
                    seq_n = 1
                    while f"{prefix}-{seq_n}" in existing_sids:
                        seq_n += 1
                    resolved_stage_id = f"{prefix}-{seq_n}"
                seen_stage_cids: set[str] = set()
                raw_local_constraints = payload.get("constraints")
                if isinstance(raw_local_constraints, Sequence) and not isinstance(
                    raw_local_constraints, (str, bytes)
                ):
                    for entry in raw_local_constraints:
                        if isinstance(entry, Mapping):
                            c_obj = cast(
                                FrozenSpins,
                                _build_stage_frozen_spins(
                                    entry,
                                    selections_by_id=selections_by_id,
                                    strip_stage_ids=True,
                                ),
                            )
                            matched_stage_constraints.append(c_obj)
                            seen_stage_cids.add(c_obj.id)
                            materialized_constraint_ids.add(c_obj.id)
                for entry, target_sids in stage_scoped_constraints:
                    cid = str(entry.get("id") or "")
                    if resolved_stage_id in target_sids and cid not in seen_stage_cids:
                        c_obj = cast(
                            FrozenSpins,
                            _build_stage_frozen_spins(
                                entry,
                                selections_by_id=selections_by_id,
                                strip_stage_ids=True,
                            ),
                        )
                        matched_stage_constraints.append(c_obj)
                        seen_stage_cids.add(c_obj.id)
                        materialized_constraint_ids.add(c_obj.id)
            saved_solver_attrs = (
                cur_state._integrator,
                cur_state._fixed_timestep,
                cur_state._adaptive_timestep_policy,
                cur_state._gamma,
                cur_state._demag_interval_s,
            )
            try:
                _apply_stage(
                    study,
                    payload,
                    index=index,
                    solver=solver,
                    handles_by_name=handles_by_name,
                    handles_by_id=handles_by_id,
                    source_root=resolved_root,
                    source_preparation_assets=source_preparation_assets,
                    stage_constraints=matched_stage_constraints,
                )
            finally:
                for h, prev_a in restore_alpha:
                    h.alpha = prev_a
                if restore_sweep_b_ext[0]:
                    cur_state._b_ext = restore_sweep_b_ext[1]
                (
                    cur_state._integrator,
                    cur_state._fixed_timestep,
                    cur_state._adaptive_timestep_policy,
                    cur_state._gamma,
                    cur_state._demag_interval_s,
                ) = saved_solver_attrs

        if has_sweep_pipeline and isinstance(raw_pipeline, Mapping):
            from fullmag.model.sweep import (
                AdaptiveBisectionPolicy,
                FieldRetention,
                SweepAxis,
                SweepComputeRouting,
                SweepStatePolicy,
            )

            def _resolve_sweep_expr_value(
                val: object, scopes_by_axis: Mapping[str, Any]
            ) -> object:
                if isinstance(val, str) and val.startswith("$sw."):
                    axis_name = val[4:]
                    if axis_name not in scopes_by_axis:
                        raise ValueError(
                            f"sweep set_field references unknown axis {val!r}"
                        )
                    return scopes_by_axis[axis_name]
                return float(val)  # type: ignore[arg-type]

            def _materialize_sweep_nodes(
                nodes: Sequence[object],
                scopes_by_axis: dict[str, Any],
                *,
                inside_sweep: bool,
                stage_counter: list[int],
            ) -> None:
                for node in nodes:
                    if not isinstance(node, Mapping):
                        raise ValueError("study_pipeline nodes must be objects")
                    node_kind = node.get("node_kind")
                    if node_kind == "sweep":
                        axes = [
                            SweepAxis.from_ir(ax)
                            for ax in (node.get("axes") or [])
                            if isinstance(ax, Mapping)
                        ]
                        state_policy = SweepStatePolicy.from_ir(node["state_policy"])  # type: ignore[arg-type]
                        field_retention = (
                            FieldRetention.from_ir(node["field_retention"])  # type: ignore[arg-type]
                            if node.get("field_retention") is not None
                            else FieldRetention.all()
                        )
                        bisection = (
                            AdaptiveBisectionPolicy.from_ir(node["adaptive_bisection"])  # type: ignore[arg-type]
                            if node.get("adaptive_bisection") is not None
                            else None
                        )
                        routing = (
                            SweepComputeRouting.from_ir(node["compute_routing"])  # type: ignore[arg-type]
                            if node.get("compute_routing") is not None
                            else None
                        )
                        with study.sweep(
                            str(node["id"]),
                            axes=axes,
                            combinator=str(node.get("combinator", "product")),
                            state_policy=state_policy,
                            field_retention=field_retention,
                            adaptive_bisection=bisection,
                            compute_routing=routing,
                            label=str(node.get("label") or node["id"]),
                            enabled=bool(node.get("enabled", True)),
                            notes=node.get("notes"),  # type: ignore[arg-type]
                            source=node.get("source"),  # type: ignore[arg-type]
                            invalidation_scope=node.get("invalidation_scope"),  # type: ignore[arg-type]
                        ) as sw:
                            child_scopes = dict(scopes_by_axis)
                            for ax in axes:
                                child_scopes[ax.name] = getattr(sw, ax.name)
                            _materialize_sweep_nodes(
                                node.get("children") or [],  # type: ignore[arg-type]
                                child_scopes,
                                inside_sweep=True,
                                stage_counter=stage_counter,
                            )
                    elif node_kind == "group":
                        if node.get("enabled", True) is not False:
                            _materialize_sweep_nodes(
                                node.get("children") or [],  # type: ignore[arg-type]
                                scopes_by_axis,
                                inside_sweep=inside_sweep,
                                stage_counter=stage_counter,
                            )
                    elif node_kind == "primitive":
                        if node.get("enabled", True) is False:
                            continue
                        stage_kind = str(node.get("stage_kind") or "")
                        payload = dict(node.get("payload") or {})  # type: ignore[arg-type]
                        node_id = str(node.get("id") or "")
                        if stage_kind == "set_field":
                            if "h_ext_spherical_si_expr" in payload:
                                sph = payload["h_ext_spherical_si_expr"]
                                if not isinstance(sph, Mapping):
                                    raise ValueError("set_field.h_ext_spherical_si_expr must be an object")
                                mag_arg = _resolve_sweep_expr_value(
                                    sph["magnitude_a_per_m"], scopes_by_axis
                                )
                                theta_arg = _resolve_sweep_expr_value(
                                    sph["theta_rad"], scopes_by_axis
                                )
                                phi_arg = _resolve_sweep_expr_value(
                                    sph["phi_rad"], scopes_by_axis
                                )
                                study.h_ext(
                                    mag_arg,  # type: ignore[arg-type]
                                    theta_rad=theta_arg,  # type: ignore[arg-type]
                                    phi_rad=phi_arg,  # type: ignore[arg-type]
                                    stage_id=node_id or None,
                                )
                            elif "h_ext_a_per_m_expr" in payload:
                                expr = payload["h_ext_a_per_m_expr"]
                                if not isinstance(expr, Sequence) or isinstance(expr, (str, bytes)) or len(expr) != 3:
                                    raise ValueError("set_field.h_ext_a_per_m_expr must be a 3-element list")
                                resolved = [
                                    _resolve_sweep_expr_value(item, scopes_by_axis)
                                    for item in expr
                                ]
                                study.h_ext(
                                    resolved[0],  # type: ignore[arg-type]
                                    resolved[1],  # type: ignore[arg-type]
                                    resolved[2],  # type: ignore[arg-type]
                                    stage_id=node_id or None,
                                )
                            else:
                                raise ValueError(
                                    "set_field stage requires h_ext_a_per_m_expr or h_ext_spherical_si_expr"
                                )
                            continue
                        payload["kind"] = stage_kind
                        if node_id and stage_kind != "change_device":
                            payload.setdefault("stage_id", node_id)
                        idx = stage_counter[0]
                        stage_counter[0] += 1
                        _materialize_single_stage(
                            payload,
                            index=idx,
                            inside_sweep=inside_sweep,
                        )
                    elif node_kind == "macro":
                        if node.get("enabled", True) is not False:
                            raise ValueError(
                                "scene_document_macro_requires_shared_study_pipeline_materializer: "
                                "render the SceneDocument through the shared execution pipeline"
                            )

            _materialize_sweep_nodes(
                raw_pipeline.get("nodes") or [],  # type: ignore[arg-type]
                {},
                inside_sweep=False,
                stage_counter=[0],
            )
            if active_field != base_field and base_field is not None:
                study.b_ext(base_field[0], base_field[1], base_field[2])
        elif include_authored_stages:
            for index, stage in enumerate(enabled_stages):
                _materialize_single_stage(stage, index=index, inside_sweep=False)
            if active_field != base_field and base_field is not None:
                study.b_ext(base_field[0], base_field[1], base_field[2])
        elif include_legacy_relax_stages:
            for stage in raw_stages:
                if (
                    not isinstance(stage, Mapping)
                    or str(stage.get("kind") or "relax") != "relax"
                ):
                    continue
                active_intent.update(
                    validate_execution_intent_fields(stage, context="SceneDocument stage")
                )
                _apply_execution_intent(study, active_intent)
                study.stages.add_relax(**_relax_stage_kwargs_direct(stage, solver=solver))

        # Preserve any stage-scoped constraints whose stage_ids were not materialized above
        # (e.g. include_authored_stages=False or disabled stages) so constraints are never dropped.
        for entry, _ in stage_scoped_constraints:
            cid = str(entry.get("id") or "")
            if cid and cid in materialized_constraint_ids:
                continue
            c_obj = cast(
                FrozenSpins,
                _build_stage_frozen_spins(
                    entry,
                    selections_by_id=selections_by_id,
                    strip_stage_ids=False,
                ),
            )
            if all(existing.id != c_obj.id for existing in world._state.current()._magnetization_constraints):
                world._state.current()._magnetization_constraints.append(c_obj)
                materialized_constraint_ids.add(c_obj.id)

        # 9. Unscheduled antenna authoring inventory declarations
        scheduled_ids: dict[str, set[str]] = {
            "antenna_field_solve_stages": {
                str(st["definition"]["id"])  # type: ignore[index]
                for st in authored_stages
                if st.get("kind") == "antenna_field_solve" and isinstance(st.get("definition"), Mapping)
            },
            "antenna_target_projections": {
                str(st["projection"]["id"])  # type: ignore[index]
                for st in authored_stages
                if st.get("kind") == "add_solved_antenna_drive" and isinstance(st.get("projection"), Mapping)
            },
            "solved_antenna_drives": {
                str(st["drive"]["id"])  # type: ignore[index]
                for st in authored_stages
                if st.get("kind") == "add_solved_antenna_drive" and isinstance(st.get("drive"), Mapping)
            },
            "antenna_spectrum_requests": {
                str(st["request"]["id"])  # type: ignore[index]
                for st in authored_stages
                if st.get("kind") == "antenna_source_spectrum" and isinstance(st.get("request"), Mapping)
            },
        }
        for item in builder.get("antenna_field_solve_stages") or []:
            if isinstance(item, Mapping) and str(item.get("id")) not in scheduled_ids["antenna_field_solve_stages"]:
                study.declare_antenna_field_solve(
                    definition=_build_antenna_field_solve_stage(
                        item, source_preparation_assets=source_preparation_assets
                    )
                )
        for item in builder.get("antenna_target_projections") or []:
            if isinstance(item, Mapping) and str(item.get("id")) not in scheduled_ids["antenna_target_projections"]:
                study.declare_antenna_target_projection(
                    projection=_build_antenna_projection(item)
                )
        for item in builder.get("solved_antenna_drives") or []:
            if isinstance(item, Mapping) and str(item.get("id")) not in scheduled_ids["solved_antenna_drives"]:
                study.declare_solved_antenna_drive(drive=_build_solved_antenna_drive(item))
        for item in builder.get("antenna_spectrum_requests") or []:
            if isinstance(item, Mapping) and str(item.get("id")) not in scheduled_ids["antenna_spectrum_requests"]:
                study.declare_antenna_spectrum_request(
                    request=_build_antenna_spectrum_request(item)
                )

        # 10. Restore study-level execution intent & runtime metadata trailers
        _apply_execution_intent(study, initial_intent)
        if builder.get("study_pipeline") is not None and not has_sweep_pipeline:
            world.runtime_metadata("study_pipeline", copy.deepcopy(builder["study_pipeline"]))
        if builder.get("material_assets") is not None:
            from fullmag.runtime.material_assets import canonical_material_assets

            world.runtime_metadata(
                "material_assets",
                canonical_material_assets(builder["material_assets"]),
            )
        viz_hint = builder.get("visualization_hint")
        if isinstance(viz_hint, Mapping) and viz_hint.get("material_constitutive") is not None:
            canonical_mc = canonical_material_constitutive_hint(
                viz_hint["material_constitutive"],
                context="SceneDocument.study.visualization_hint.material_constitutive",
            )
            if canonical_mc:
                world.runtime_metadata("material_constitutive", canonical_mc)
        hidden_ids = builder.get("hidden_scene_object_ids")
        if hidden_ids:
            world.runtime_metadata("hidden_scene_object_ids", list(hidden_ids))  # type: ignore[arg-type]
        object_notes = builder.get("scene_object_notes")
        if isinstance(object_notes, Mapping) and object_notes:
            normalized_notes = {
                str(obj_id): str(note)
                for obj_id, note in sorted(object_notes.items())
                if isinstance(note, str) and note != ""
            }
            if normalized_notes:
                world.runtime_metadata("scene_object_notes", normalized_notes)  # type: ignore[arg-type]

        # 11. Materialize final LoadedProblem (exact mirror of loader.load_problem_from_script)
        workspace_problem = world.capture_workspace_problem()
        execution_problem = workspace_problem
        antenna_inventory = world.capture_antenna_authoring_inventory()
        if workspace_problem is not None:
            workspace_problem = antenna_inventory.merge_into(workspace_problem)
        declared_stages = world.capture_declared_stages()
        authored_study_pipeline = world.capture_study_pipeline_document(workspace_problem)

        source_path = (resolved_root / "scene_document.py").resolve()
        if workspace_problem is None:
            raise RuntimeError("Direct materialization produced no workspace Problem")

        if typed_selections:
            workspace_problem = _dataclass_replace(
                workspace_problem, selections=typed_selections
            )
            if execution_problem is not None:
                execution_problem = _dataclass_replace(
                    execution_problem, selections=typed_selections
                )

        loaded_stages = tuple(
            LoadedStage(
                problem=(
                    _dataclass_replace(st_item.problem, selections=typed_selections)
                    if typed_selections
                    else st_item.problem
                ),
                entrypoint_kind=st_item.entrypoint_kind,
                default_until_seconds=st_item.default_until_seconds,
                action=st_item.action,
                stage_id=st_item.stage_id,
                output_every_seconds=st_item.output_every_seconds,
                table_autosave=st_item.table_autosave,
                autosave=st_item.autosave,
                magnetization_assignments=st_item.magnetization_assignments,
            )
            for st_item in declared_stages
        )
        loaded = LoadedProblem(
            problem=execution_problem,
            source_path=source_path,
            script_source="",
            entrypoint_kind="flat_workspace",
            default_until_seconds=None,
            stages=loaded_stages,
            workspace_problem=workspace_problem,
            auto_execute_stages=False,
            antenna_inventory=antenna_inventory,
            study_pipeline=authored_study_pipeline,
        )

        # Preserve antenna round-trip verification contract
        for collection in _ANTENNA_SCENE_COLLECTIONS:
            if collection in builder:
                actual = [
                    (
                        item.to_ir(source_root=source_path.parent)
                        if collection == "antenna_field_solve_stages"
                        else item.to_ir()
                    )
                    for item in getattr(loaded.workspace_problem or loaded.problem, collection)
                ]
                if actual != builder[collection]:
                    raise ValueError(
                        f"{collection} did not round-trip through the public antenna DSL"
                    )
        return loaded


__all__ = [
    "materialize_loaded_problem",
    "resolve_pinned_fem_mesh_source",
]
