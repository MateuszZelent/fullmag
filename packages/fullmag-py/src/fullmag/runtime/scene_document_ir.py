"""Lower an authored SceneDocument through the canonical Python DSL to ProblemIR."""

from __future__ import annotations

import copy
from contextlib import contextmanager
from dataclasses import dataclass, replace
from pathlib import Path
from typing import Iterator, Mapping

from fullmag.model import BackendTarget, ExecutionMode, ExecutionPrecision
from fullmag.model.output_storage import OutputStorage
from fullmag.runtime.output_storage_lowering import (
    configure_scene_stage_autosaves,
    configure_study_pipeline_autosaves,
)
from fullmag.model.constraints import FrozenSpins
from fullmag.model.selection import SelectionDefinition
from fullmag.runtime.fem_demag_accuracy import validate_fem_demag_accuracy_contract
from fullmag.runtime.loader import LoadedProblem
from fullmag.runtime.run_config_export import RunConfigExportOptions, export_run_config
from fullmag.runtime.execution_intent import validate_execution_intent_fields
from fullmag.runtime.scene_document import build_builder_from_scene_document, validate_fem_domain_mesh_reference
from fullmag.runtime.script_builder import materialize_loaded_problem
from fullmag.runtime.script_builder.domains.stages import (
    _enabled_scene_stages,
    _scene_antenna_stage_sequence,
)

_SCENE_DOCUMENT_FIELDS = frozenset(
    {
        "version",
        "revision",
        "scene",
        "universe",
        "objects",
        "materials",
        "magnetization_assets",
        "current_modules",
        "current_transports",
        "antenna_port_modes",
        "antenna_field_solve_stages",
        "antenna_target_projections",
        "solved_antenna_drives",
        "antenna_spectrum_requests",
        "couplings",
        "field_drives",
        "monitors",
        "study",
        "outputs",
        "editor",
        # Rust authoring validates this non-physical Results metadata before lowering.
        "analysis",
        "selections",
        "magnetization_constraints",
        "spin_torques",
        "spin_transports",
        "oersted_fields",
        "elasticity_modules",
        "magnetoelastic_modules",
        "piezoelectric_modules",
        "electric_bcs",
        "acoustic_drives",
        "mechanical_bcs",
        "mechanical_interfaces",
        "mechanical_loads",
        "tunnel_barriers",
        "exchange_bias_interfaces",
        "interfacial_anisotropies",
        "external_circuits",
        # Read-only compatibility input accepted by the existing builder.
        "oersted_terms",
    }
)
_STUDY_FIELDS = frozenset(
    {
        "backend",
        "requested_backend",
        "requested_device",
        "requested_precision",
        "requested_mode",
        "requested_cpu_threads",
        "interactive_session_requested",
        "wait_for_solve",
        "parallel_execution",
        "pbc",
        "execution_profile",
        "execution_layers",
        "compute_resources",
        "fem_demag_solver_policy",
        "fem_magnetization_order",
        "fem_p2_formulation",
        "fem_geometry_order",
        "fem_bb_preconditioner",
        "fem_demag_accuracy_contract",
        "exchange_enabled",
        "demag_enabled",
        "demag_realization",
        "fdm",
        "external_field",
        "thermal_noise",
        "rotated_interfacial_dmi",
        "rotated_interfacial_dmi_object_ids",
        "solver",
        "universe_mesh",
        "shared_domain_mesh",
        "shared_domain_mesh_source",
        "fem_domain_mesh",
        "automatic_mesh",
        "mesh_defaults",
        "mesh_interfaces",
        "stages",
        "study_pipeline",
        "table_autosave",
        "output_storage",
        "initial_state",
        # Preserved by the canonical renderer as presentation metadata only.
        "visualization_hint",
    }
)
_TABLE_AUTOSAVE_FIELDS = frozenset(
    {
        "kind",
        "table_id",
        "sample_period_s",
        "sample_period_policy",
        "resolved_sample_period_s",
        "every_steps",
        "quantities",
        "expressions",
    }
)


@dataclass(frozen=True, slots=True)
class _SceneDocumentCapture:
    scene: dict[str, object]
    loaded: LoadedProblem
    backend: BackendTarget
    device: str
    precision: ExecutionPrecision
    mode: ExecutionMode
    source_root: Path
    source_stem: str


@contextmanager
def _capture_scene_document(
    scene_document: Mapping[str, object],
    *,
    requested_backend: str,
    requested_device: str,
    requested_precision: str,
    requested_mode: str,
    source_root: str | Path | None,
    include_authored_stages: bool,
    include_legacy_relax_stages: bool,
    source_preparation_assets=None,
) -> Iterator[_SceneDocumentCapture]:
    """Render and capture one scene while its private source file is alive."""

    if not isinstance(scene_document, Mapping):
        raise TypeError("SceneDocument must be a JSON object")
    scene = copy.deepcopy(dict(scene_document))
    _reject_unlowered_scene_fields(scene)
    if source_preparation_assets:
        from fullmag.runtime.script_builder.domains.antennas_fields import (
            _source_preparation_from_capture,
        )
        roots = {_source_preparation_from_capture({"asset_id": key, "content_sha256": record["sha256"]}, source_preparation_assets)[1]
                 for key, record in source_preparation_assets.items()}
        if len(roots) != 1:
            raise ValueError("source preparation scene capture requires one immutable input closure")
        captured_root = next(iter(roots))
        if source_root is not None and Path(source_root).resolve() != captured_root.resolve():
            raise ValueError("source preparation scene capture root differs from immutable input closure")
        source_root = captured_root
    stable_source_root = (
        Path(source_root).resolve() if source_root is not None else Path.cwd().resolve()
    )

    device = str(requested_device).strip().lower()
    if device not in {"auto", "cpu", "gpu"}:
        raise ValueError("requested_device must be 'auto', 'cpu', or 'gpu'")

    study = scene.get("study")
    if not isinstance(study, dict):
        study = {}
    fem_domain_mesh = study.get("fem_domain_mesh")
    if fem_domain_mesh is not None:
        reference = validate_fem_domain_mesh_reference(fem_domain_mesh)
        declared_backends = {
            str(value).strip().lower()
            for value in (
                requested_backend,
                study.get("requested_backend"),
                study.get("backend"),
            )
            if value is not None
        }
        if "fdm" in declared_backends:
            raise ValueError("fem_domain_mesh requires the FEM backend")
    output_storage = study.get("output_storage")
    if output_storage is not None:
        output_storage = OutputStorage.from_ir(output_storage).to_ir()
        study["output_storage"] = output_storage
        study["stages"] = configure_scene_stage_autosaves(
            study.get("stages") or [],
            output_storage,
            table_autosave=study.get("table_autosave"),
        )
        study["study_pipeline"] = configure_study_pipeline_autosaves(
            study.get("study_pipeline"),
            output_storage,
            table_autosave=study.get("table_autosave"),
        )
    backend = BackendTarget(requested_backend)
    mode = ExecutionMode(requested_mode)
    precision = ExecutionPrecision(requested_precision)
    study["backend"] = backend.value
    study["requested_backend"] = backend.value
    study["requested_device"] = device
    study["requested_precision"] = precision.value
    study["requested_mode"] = mode.value
    scene["study"] = study

    selections = scene.get("selections", [])
    if not isinstance(selections, list):
        raise ValueError("SceneDocument.selections must be a list")
    constraints = scene.get("magnetization_constraints", [])
    if not isinstance(constraints, list):
        raise ValueError("SceneDocument.magnetization_constraints must be a list")
    typed_selections = tuple(SelectionDefinition.from_ir(item) for item in selections)
    typed_constraints = tuple(FrozenSpins.from_ir(item) for item in constraints)
    accuracy_contract = validate_fem_demag_accuracy_contract(
        study.get("fem_demag_accuracy_contract"),
        context="SceneDocument.study.fem_demag_accuracy_contract",
    )
    study_pipeline = study.get("study_pipeline")
    if study_pipeline is not None and not isinstance(study_pipeline, Mapping):
        raise ValueError("SceneDocument.study.study_pipeline must be an object")

    def attach_scene_semantics(problem, execution_intent=None):
        runtime_metadata = dict(problem.runtime_metadata)
        execution_intent = execution_intent or {}
        runtime_metadata.update(execution_intent)
        if accuracy_contract is None:
            runtime_metadata.pop("fem_demag_accuracy_contract", None)
        else:
            runtime_metadata["fem_demag_accuracy_contract"] = copy.deepcopy(
                accuracy_contract
            )
        if output_storage is not None:
            runtime_metadata["output_storage"] = copy.deepcopy(output_storage)
        if isinstance(study_pipeline, Mapping):
            pipeline = copy.deepcopy(dict(study_pipeline))
            runtime_metadata["study_pipeline"] = pipeline
            if (
                "wait_for_solve" not in study
                and "wait_for_solve" not in execution_intent
                and runtime_metadata.get("interactive_session_requested") is True
                and _has_enabled_study_pipeline_node(pipeline.get("nodes"))
            ):
                runtime_metadata["wait_for_solve"] = True
        return replace(
            problem,
            runtime_metadata=runtime_metadata,
            selections=typed_selections,
            magnetization_constraints=typed_constraints,
        )

    loaded = materialize_loaded_problem(
        scene,
        source_root=stable_source_root,
        lightweight_assets=True,
        include_authored_stages=include_authored_stages,
        include_legacy_relax_stages=include_legacy_relax_stages,
        source_preparation_assets=source_preparation_assets,
    )
    builder = build_builder_from_scene_document(scene, source_root=stable_source_root)
    if include_authored_stages:
        authored_stages = _enabled_scene_stages(_scene_antenna_stage_sequence(builder))
    elif include_legacy_relax_stages:
        authored_stages = [
            stage
            for stage in builder.get("stages") or []
            if isinstance(stage, Mapping) and str(stage.get("kind") or "relax") == "relax"
        ]
    else:
        authored_stages = []
    if len(authored_stages) != len(loaded.stages):
        raise ValueError("SceneDocument execution intent requires exact ordered stage snapshots")
    active_execution_intent = validate_execution_intent_fields(study, context="SceneDocument.study")
    stage_intents = {}
    for stage, authored in zip(loaded.stages, authored_stages):
        active_execution_intent.update(
            validate_execution_intent_fields(authored, context="SceneDocument stage")
        )
        stage_intents[id(stage.problem)] = dict(active_execution_intent)
    loaded = replace(
        loaded,
        problem=attach_scene_semantics(loaded.problem, stage_intents.get(id(loaded.problem))),
        workspace_problem=(
            attach_scene_semantics(loaded.workspace_problem)
            if loaded.workspace_problem is not None
            else None
        ),
        stages=tuple(
            replace(
                stage,
                problem=attach_scene_semantics(stage.problem, stage_intents[id(stage.problem)]),
            )
            for stage in loaded.stages
        ),
    )
    raw_study_name = scene.get("study_name")
    stable_source_stem = (
        raw_study_name.strip()
        if isinstance(raw_study_name, str) and raw_study_name.strip()
        else "scene_document"
    )
    yield _SceneDocumentCapture(
        scene=scene,
        loaded=loaded,
        backend=backend,
        device=device,
        precision=precision,
        mode=mode,
        source_root=stable_source_root,
        source_stem=stable_source_stem,
    )


def _scene_capture_to_ir(
    capture: _SceneDocumentCapture,
    *,
    include_geometry_assets: bool,
    _accepted_preparation: dict[str, object] | None = None,
) -> dict[str, object]:
    loaded = capture.loaded
    result = loaded.to_ir(
        requested_backend=capture.backend,
        execution_mode=capture.mode,
        execution_precision=capture.precision,
        asset_cache=loaded.problem.geometry_asset_cache,
        include_geometry_assets=include_geometry_assets,
        runtime_device_override=(
            capture.device if capture.device in {"cpu", "gpu"} else None
        ),
        source_root=capture.source_root,
        _copy_cached_geometry_assets=False,
        _accepted_preparation=_accepted_preparation,
    )
    runtime_metadata = result.get("problem_meta", {}).get("runtime_metadata")
    if isinstance(runtime_metadata, dict):
        runtime_metadata["output_storage_source_dir"] = str(capture.source_root)
        # The capture bootstrap is synthetic, not an authored script filename.
        # Preserve the Problem-name fallback used by output storage.
        runtime_metadata.pop("output_storage_source_stem", None)
        study_pipeline = _scene_capture_study_pipeline(capture)
        if study_pipeline is not None:
            runtime_metadata["study_pipeline"] = copy.deepcopy(study_pipeline)
            model_builder = runtime_metadata.get("model_builder")
            if isinstance(model_builder, dict):
                model_builder["study_pipeline"] = copy.deepcopy(study_pipeline)
            script_sync = runtime_metadata.get("script_sync")
            if isinstance(script_sync, dict):
                script_sync["study_pipeline_version"] = study_pipeline.get("version")
    return result


def _scene_capture_study_pipeline(
    capture: _SceneDocumentCapture,
) -> dict[str, object] | None:
    study = capture.scene.get("study")
    pipeline = study.get("study_pipeline") if isinstance(study, Mapping) else None
    return copy.deepcopy(dict(pipeline)) if isinstance(pipeline, Mapping) else None


def scene_document_to_problem_ir(
    scene_document: Mapping[str, object],
    *,
    requested_backend: str,
    requested_device: str,
    requested_precision: str,
    requested_mode: str,
    source_root: str | Path | None = None,
    source_preparation_assets=None,
) -> dict[str, object]:
    """Return the canonical, geometry-light ProblemIR for a SceneDocument.

    The caller must pass a SceneDocument validated by Rust authoring. Its
    non-physical analysis Results metadata is intentionally excluded from
    ProblemIR.
    """

    with _capture_scene_document(
        scene_document,
        requested_backend=requested_backend,
        requested_device=requested_device,
        requested_precision=requested_precision,
        requested_mode=requested_mode,
        source_root=source_root,
        include_authored_stages=False,
        include_legacy_relax_stages=True,
        source_preparation_assets=source_preparation_assets,
    ) as capture:
        problem_ir = _scene_capture_to_ir(capture, include_geometry_assets=False)
        if capture.loaded.stages:
            _drop_stage_default_table_cadence(problem_ir)
        return problem_ir


def _drop_stage_default_table_cadence(problem_ir: dict[str, object]) -> None:
    """Keep a staged Study's accepted-step table clock out of its base study.

    ``study.tableautosave(every_steps=...)`` on a staged Study is the default
    its relaxation stages inherit. ProblemIR admits an accepted-step cadence
    only on a relaxation study, so the non-relaxation base study must not
    carry it; each stage still does.
    """

    study = problem_ir.get("study")
    if not isinstance(study, dict) or study.get("kind") == "relaxation":
        return
    sampling = study.get("sampling")
    if not isinstance(sampling, dict):
        return
    table = sampling.get("table_autosave")
    if (
        isinstance(table, dict)
        and table.get("every_steps") is not None
        and table.get("sample_period_s") is None
        and table.get("sample_period_policy") is None
        and table.get("resolved_sample_period_s") is None
    ):
        del sampling["table_autosave"]


def scene_document_to_execution_config(
    scene_document: Mapping[str, object],
    *,
    requested_backend: str,
    requested_device: str,
    requested_precision: str,
    requested_mode: str,
    source_root: str | Path | None = None,
    materialize_geometry_assets: bool = False,
    _accepted_preparation: dict[str, object] | None = None,
    source_preparation_assets=None,
) -> dict[str, object]:
    """Capture stages without solving; geometry realization is execution-only opt-in.

    The default remains geometry-light authoring. Opt-in uses the existing
    canonical geometry/lead producers, preserving their validation and device
    restrictions. It is not a native preparation receipt or a field result.
    """

    if not isinstance(materialize_geometry_assets, bool):
        raise TypeError("materialize_geometry_assets must be a bool")

    if _accepted_preparation is not None and not materialize_geometry_assets:
        raise ValueError("accepted preparation requires geometry materialization")
    raw_study = scene_document.get("study") if isinstance(scene_document, Mapping) else None
    raw_pipeline = (
        raw_study.get("study_pipeline") if isinstance(raw_study, Mapping) else None
    )
    scene_pipeline_owns_stage_expansion = raw_pipeline is not None
    if _accepted_preparation is not None and not scene_pipeline_owns_stage_expansion:
        raise ValueError("accepted preparation requires the canonical Scene pipeline")

    with _capture_scene_document(
        scene_document,
        requested_backend=requested_backend,
        requested_device=requested_device,
        requested_precision=requested_precision,
        requested_mode=requested_mode,
        source_root=source_root,
        include_authored_stages=not scene_pipeline_owns_stage_expansion,
        include_legacy_relax_stages=not scene_pipeline_owns_stage_expansion,
        source_preparation_assets=source_preparation_assets,
    ) as capture:
        study_pipeline = _scene_capture_study_pipeline(capture)
        run_capture = capture
        if study_pipeline is not None:
            # The shared Rust materializer expands typed Scene pipeline nodes.
            # Leave explicit Python stages empty so macros/groups remain the
            # single execution source instead of being shadowed by flattened
            # DSL captures.
            base_problem = capture.loaded.workspace_problem or (
                capture.loaded.pipeline_base_problem()
            )
            run_capture = replace(
                capture,
                loaded=replace(
                    capture.loaded,
                    problem=base_problem,
                    entrypoint_kind="flat_workspace",
                    stages=(),
                    workspace_problem=base_problem,
                ),
            )
        base_ir = _scene_capture_to_ir(run_capture, include_geometry_assets=materialize_geometry_assets,
                                       _accepted_preparation=_accepted_preparation)
        return export_run_config(
            run_capture.loaded,
            base_ir,
            options=RunConfigExportOptions(
                requested_backend=capture.backend,
                execution_mode=capture.mode,
                execution_precision=capture.precision,
                runtime_device_override=(
                    capture.device if capture.device in {"cpu", "gpu"} else None
                ),
                include_geometry_assets=materialize_geometry_assets,
                source_root=capture.source_root,
                source_stem=capture.source_stem,
                study_pipeline=_scene_capture_study_pipeline(capture),
            ),
        )


def _has_enabled_study_pipeline_node(nodes: object) -> bool:
    if not isinstance(nodes, list):
        return False
    for node in nodes:
        if not isinstance(node, Mapping) or node.get("enabled", True) is False:
            continue
        if node.get("node_kind") in {"group", "sweep"}:
            if _has_enabled_study_pipeline_node(node.get("children")):
                return True
        elif node.get("node_kind") in {"primitive", "macro"}:
            return True
    return False


def _reject_unlowered_scene_fields(scene: Mapping[str, object]) -> None:
    version = scene.get("version", "scene.v2")
    if version != "scene.v2":
        raise ValueError(
            f"scene_document_version_not_supported: expected scene.v2, got {version!r}"
        )

    unknown_scene_fields = set(scene) - _SCENE_DOCUMENT_FIELDS
    if unknown_scene_fields:
        names = ", ".join(sorted(str(name) for name in unknown_scene_fields))
        raise ValueError(f"scene_document_unlowered_fields: {names}")

    for collection in (
        "antenna_port_modes", "antenna_field_solve_stages",
        "antenna_target_projections", "solved_antenna_drives",
        "antenna_spectrum_requests",
    ):
        values = scene.get(collection, [])
        if not isinstance(values, list):
            raise ValueError(f"SceneDocument.{collection} must be a list")

    outputs = scene.get("outputs")
    if outputs is not None and not isinstance(outputs, Mapping):
        raise ValueError("SceneDocument.outputs must be an object")
    if isinstance(outputs, Mapping):
        unknown_output_fields = set(outputs) - {"items"}
        if unknown_output_fields:
            names = ", ".join(sorted(str(name) for name in unknown_output_fields))
            raise ValueError(f"scene_document_unlowered_output_fields: {names}")
        items = outputs.get("items", [])
        if not isinstance(items, list):
            raise ValueError("SceneDocument.outputs.items must be a list")
        if items:
            raise ValueError("scene_document_outputs_not_supported: outputs.items")

    study = scene.get("study")
    if study is not None and not isinstance(study, Mapping):
        raise ValueError("SceneDocument.study must be an object")
    if isinstance(study, Mapping):
        if study.get("fem_domain_mesh") is not None:
            validate_fem_domain_mesh_reference(study["fem_domain_mesh"])
        validate_fem_demag_accuracy_contract(
            study.get("fem_demag_accuracy_contract"),
            context="SceneDocument.study.fem_demag_accuracy_contract",
        )
        unknown_study_fields = set(study) - _STUDY_FIELDS
        if unknown_study_fields:
            names = ", ".join(sorted(str(name) for name in unknown_study_fields))
            raise ValueError(f"scene_document_unlowered_study_fields: {names}")

        pipeline = study.get("study_pipeline")
        if pipeline is not None:
            if not isinstance(pipeline, Mapping):
                raise ValueError("SceneDocument.study.study_pipeline must be an object")
            if pipeline.get("version", "study_pipeline.v1") not in {
                "study_pipeline.v1", "study_pipeline.v2", "study_pipeline.v3"
            }:
                raise ValueError("scene_document_study_pipeline_version_not_supported")
            if not isinstance(pipeline.get("nodes", []), list):
                raise ValueError("SceneDocument.study.study_pipeline.nodes must be a list")

        mesh_interfaces = study.get("mesh_interfaces", [])
        if not isinstance(mesh_interfaces, list):
            raise ValueError("SceneDocument.study.mesh_interfaces must be a list")
        if any(not isinstance(item, Mapping) or not all(item.get(k) for k in (
            "interface_id", "owner_a", "owner_b", "config"
        )) for item in mesh_interfaces):
            raise ValueError(
                "scene_document_mesh_interfaces_not_supported: each interface requires "
                "an ID, two owners and a sizing policy"
            )

        table_autosave = study.get("table_autosave")
        if table_autosave is not None:
            if not isinstance(table_autosave, Mapping):
                raise ValueError("SceneDocument.study.table_autosave must be an object")
            unknown_table_fields = set(table_autosave) - _TABLE_AUTOSAVE_FIELDS
            if unknown_table_fields:
                names = ", ".join(sorted(str(name) for name in unknown_table_fields))
                raise ValueError(f"scene_document_unlowered_table_autosave_fields: {names}")
            if table_autosave.get("kind", "table_autosave") != "table_autosave":
                raise ValueError("scene_document_table_autosave_kind_not_supported")
            table_id = table_autosave.get("table_id", "default")
            if not isinstance(table_id, str) or not table_id.strip():
                raise ValueError("SceneDocument.study.table_autosave.table_id must be non-empty")

            every_steps = table_autosave.get("every_steps")
            sample_period = table_autosave.get("sample_period_s")
            sample_policy = table_autosave.get("sample_period_policy")
            requested_cadences = sum(
                value is not None
                for value in (every_steps, sample_period, sample_policy)
            )
            if requested_cadences != 1:
                raise ValueError(
                    "SceneDocument.study.table_autosave must declare exactly one "
                    "requested cadence"
                )
            if every_steps is not None and (
                isinstance(every_steps, bool)
                or not isinstance(every_steps, int)
                or every_steps <= 0
            ):
                raise ValueError(
                    "SceneDocument.study.table_autosave.every_steps must be a positive integer"
                )
            for key in ("quantities", "expressions"):
                values = table_autosave.get(key)
                if values is not None and (
                    not isinstance(values, list)
                    or any(not isinstance(value, str) for value in values)
                ):
                    raise ValueError(
                        f"SceneDocument.study.table_autosave.{key} must be a list of strings"
                    )

    if isinstance(study, Mapping):
        declared_universe = scene.get("universe")
        study_universe = study.get("universe_mesh")
        if (
            declared_universe is not None
            and study_universe is not None
            and declared_universe != study_universe
        ):
            raise ValueError(
                "scene_document_universe_conflict: universe and study.universe_mesh differ"
            )

    objects = scene.get("objects", [])
    if not isinstance(objects, list):
        raise ValueError("SceneDocument.objects must be a list")
    for index, raw_object in enumerate(objects):
        if not isinstance(raw_object, Mapping):
            raise ValueError(f"SceneDocument.objects[{index}] must be an object")
        if raw_object.get("region_overrides"):
            object_id = raw_object.get("id", index)
            raise ValueError(
                "scene_document_legacy_region_overrides_not_supported: "
                f"object {object_id!r} must be migrated to authored object regions"
            )


__all__ = [
    "scene_document_to_execution_config",
    "scene_document_to_problem_ir",
]
