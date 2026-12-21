from __future__ import annotations

import importlib.util
import math
import os
from collections.abc import Iterable, Mapping
from contextlib import ExitStack
from dataclasses import dataclass, field, replace
from pathlib import Path
from types import ModuleType
from typing import TYPE_CHECKING
from uuid import uuid4

from fullmag.model import (
    FloquetStability, NonlinearDispersion, Problem, Relaxation, StageAutosave, TableAutosave,
    TimeEvolution,
)
from fullmag.model.antenna_inventory import AntennaAuthoringInventory
from fullmag.model.structure import MagnetizationAssignment
from fullmag.runtime.output_storage_lowering import configure_problem_ir_autosave
from fullmag.runtime.static_field_probe import validate_probe_marker

if TYPE_CHECKING:
    from fullmag.runtime.provenance import CallSiteRecord


@dataclass(frozen=True, slots=True)
class LoadedStage:
    problem: Problem
    entrypoint_kind: str
    default_until_seconds: float | None = None
    action: dict[str, object] | None = None
    stage_id: str | None = None
    output_every_seconds: float | None = None
    table_autosave: TableAutosave | None = None
    autosave: StageAutosave | None = None
    magnetization_assignments: tuple[MagnetizationAssignment, ...] = ()

    def to_ir(
        self,
        *,
        requested_backend,
        execution_mode,
        execution_precision,
        script_source: str,
        source_root: str | Path | None = None,
        source_stem: str | None = None,
        until_seconds: float | None = None,
        asset_cache: dict[str, dict[str, object] | None] | None = None,
        include_geometry_assets: bool = True,
        study_pipeline: dict[str, object] | None = None,
        runtime_device_override: str | None = None,
        stage_start_time_s: float = 0.0,
        _copy_cached_geometry_assets: bool = True,
    ) -> dict[str, object]:
        ir = self.problem.to_ir(
            requested_backend=requested_backend,
            execution_mode=execution_mode,
            execution_precision=execution_precision,
            script_source=script_source,
            source_root=source_root,
            entrypoint_kind=self.entrypoint_kind,
              asset_cache=asset_cache,
              include_geometry_assets=include_geometry_assets,
              study_pipeline=study_pipeline,
              runtime_device_override=runtime_device_override,
              _copy_cached_geometry_assets=_copy_cached_geometry_assets,
        )
        study = ir.get("study")
        sampling = study.get("sampling") if isinstance(study, dict) else None
        if not isinstance(sampling, dict):
            raise ValueError("ProblemIR study.sampling must be an object")
        if self.table_autosave is not None:
            sampling["table_autosave"] = self.table_autosave.to_ir()
        if self.autosave is not None:
            sampling["stage_autosave"] = self.autosave.to_ir()
        problem_meta = ir.get("problem_meta")
        runtime_metadata = (
            problem_meta.get("runtime_metadata") if isinstance(problem_meta, dict) else None
        )
        if isinstance(runtime_metadata, dict) and source_root is not None:
            runtime_metadata["output_storage_source_dir"] = str(Path(source_root).resolve())
            if source_stem:
                runtime_metadata["output_storage_source_stem"] = source_stem
        # Neither an action nor a single measurement has a periodic output clock.
        horizon = self.default_until_seconds if until_seconds is None else until_seconds
        probe = isinstance(runtime_metadata, dict) and "static_field_probe" in runtime_metadata
        if probe:
            if self.action is not None or not isinstance(self.problem.study, TimeEvolution):
                raise ValueError("static_field_probe requires a time-evolution stage")
            validate_probe_marker(runtime_metadata["static_field_probe"], horizon)
        elif isinstance(runtime_metadata, dict) and self.action is None:
            configure_problem_ir_autosave(
                ir,
                runtime_metadata.get("output_storage"),
                until_seconds=horizon,
                output_every_seconds=self.output_every_seconds,
            )
        if self.stage_id is not None or probe:
            if not isinstance(runtime_metadata, dict):
                raise ValueError("ProblemIR problem_meta.runtime_metadata must be an object")
            if self.stage_id is not None:
                runtime_metadata["active_stage_id"] = self.stage_id
            if (
                not isinstance(stage_start_time_s, (int, float))
                or not math.isfinite(float(stage_start_time_s))
                or float(stage_start_time_s) < 0.0
            ):
                raise ValueError("stage_start_time_s must be finite and non-negative")
            runtime_metadata["stage_start_time_s"] = float(stage_start_time_s)
        if runtime_device_override is not None:
            apply_ir_runtime_device_override(ir, runtime_device_override)
        return ir


def apply_ir_runtime_device_override(ir: dict[str, object], device: str) -> None:
    problem_meta = ir.get("problem_meta")
    if not isinstance(problem_meta, dict):
        return
    runtime_metadata = problem_meta.get("runtime_metadata")
    if not isinstance(runtime_metadata, dict):
        return
    if device not in {"cpu", "gpu"}:
        raise ValueError("managed runtime device override must be 'cpu' or 'gpu'")
    runtime_metadata["runtime_device_override"] = {
        "device": device,
        "source": "managed_launcher",
    }


def apply_ir_runtime_device_selection(ir: dict[str, object], device: str) -> None:
    problem_meta = ir.get("problem_meta")
    if not isinstance(problem_meta, dict):
        return
    runtime_metadata = problem_meta.get("runtime_metadata")
    if not isinstance(runtime_metadata, dict):
        return
    for runtime in _runtime_metadata_runtime_maps(runtime_metadata):
        runtime["device"] = device
        if device == "cpu":
            runtime["gpu_count"] = 0
            runtime["device_index"] = None
        elif device == "gpu" or device.startswith("cuda"):
            runtime["gpu_count"] = max(int(runtime.get("gpu_count") or 0), 1)
            runtime["device_index"] = _cuda_device_index(device)


def _runtime_metadata_runtime_maps(
    runtime_metadata: dict[str, object],
) -> tuple[dict[str, object], ...]:
    runtime_maps: list[dict[str, object]] = []
    runtime_selection = runtime_metadata.get("runtime_selection")
    if isinstance(runtime_selection, dict):
        runtime_maps.append(runtime_selection)
    model_builder = runtime_metadata.get("model_builder")
    if isinstance(model_builder, dict):
        problem = model_builder.get("problem")
        if isinstance(problem, dict):
            runtime = problem.get("runtime")
            if isinstance(runtime, dict):
                runtime_maps.append(runtime)
    return tuple(runtime_maps)


def _cuda_device_index(device: str) -> int | None:
    if not device.startswith("cuda:"):
        return None
    _, raw_index = device.split(":", 1)
    try:
        return int(raw_index)
    except ValueError:
        return None


@dataclass(frozen=True, slots=True)
class LoadedProblem:
    problem: Problem
    source_path: Path
    script_source: str
    entrypoint_kind: str
    default_until_seconds: float | None = None
    stages: tuple[LoadedStage, ...] = ()
    workspace_problem: Problem | None = None
    auto_execute_stages: bool = False
    antenna_inventory: AntennaAuthoringInventory = field(default_factory=AntennaAuthoringInventory)
    provenance_trace: list[CallSiteRecord] = field(default_factory=list)
    runtime_dependencies: list[str] = field(default_factory=list)
    study_pipeline: dict[str, object] | None = None

    def has_declared_execution_profile(self) -> bool:
        """Whether any lowered problem in this script uses typed execution intent.

        A single launcher-wide runtime-device override cannot represent a
        script whose independent stages declare different backends/devices.
        The Rust execution-profile binder imports legacy environment values
        per ProblemIR after export, so Python must not stamp a global override
        onto any problem in such a script.
        """
        problems = [self.problem, *[stage.problem for stage in self.stages]]
        if self.workspace_problem is not None:
            problems.append(self.workspace_problem)
        return any(
            "execution_profile" in problem.runtime_metadata
            or "execution_materialization" in problem.runtime_metadata
            for problem in problems
        )

    def pipeline_base_problem(
        self,
        problem: Problem | None = None,
        *,
        replay_initial_magnetization: bool = True,
    ) -> Problem:
        """Return persistent problem state before ordered action stages run."""
        candidate = self.antenna_inventory.execution_base(problem or self.problem)
        introduced_ids: set[str] = set()
        introduced_antenna_drive_ids: set[str] = set()
        introduced_projection_ids: set[str] = set()
        introduced_spectrum_ids: set[str] = set()
        for stage in self.stages:
            action = stage.action
            if not isinstance(action, dict):
                continue
            kind = action.get("kind")
            if kind in {"add_field_drive", "add_mask_field_drive"}:
                drive = action.get("drive")
                drive_id = getattr(drive, "id", None)
                if drive_id is None and isinstance(drive, dict):
                    drive_id = drive.get("id")
                if isinstance(drive_id, str):
                    introduced_ids.add(drive_id)
            elif kind == "add_solved_antenna_drive":
                drive = action.get("drive")
                projection = action.get("projection")
                if isinstance(drive, dict) and isinstance(drive.get("id"), str):
                    introduced_antenna_drive_ids.add(drive["id"])
                if isinstance(projection, dict) and isinstance(projection.get("id"), str):
                    introduced_projection_ids.add(projection["id"])
            elif kind == "antenna_source_spectrum":
                request = action.get("request")
                if isinstance(request, dict) and isinstance(request.get("id"), str):
                    introduced_spectrum_ids.add(request["id"])
        base_stage_problem = self.stages[0].problem if self.stages else None
        study = candidate.study
        runtime_metadata = dict(candidate.runtime_metadata)
        if self.entrypoint_kind == "flat_sequence":
            # The last imperative stage also supplies the workspace snapshot.
            # Its measurement belongs only to its own stage.
            runtime_metadata.pop("static_field_probe", None)
        if base_stage_problem is not None:
            base_study = base_stage_problem.study
            if isinstance(study, TimeEvolution) and isinstance(
                base_study,
                (Relaxation, TimeEvolution),
            ):
                study = TimeEvolution(
                    dynamics=study.dynamics,
                    outputs=tuple(base_study.outputs),
                    table_autosave=base_study._table_autosave,
                    mechanics=study.mechanics,
                    mechanical_scheme=study.mechanical_scheme,
                    mechanical_solver=study.mechanical_solver,
                    elastic_rtol=study.elastic_rtol,
                    mechanical_dt=study.mechanical_dt,
                    kinematics=study.kinematics,
                    newton_max_iterations=study.newton_max_iterations,
                    newton_rtol=study.newton_rtol,
                    newton_atol=study.newton_atol,
                    load_steps=study.load_steps,
                )
            if "spin_wave_response" in base_stage_problem.runtime_metadata:
                runtime_metadata["spin_wave_response"] = (
                    base_stage_problem.runtime_metadata["spin_wave_response"]
                )
            else:
                runtime_metadata.pop("spin_wave_response", None)
        if replay_initial_magnetization and any(
            stage.magnetization_assignments for stage in self.stages
        ):
            # The workspace reflects the last edit. Replaying the pipeline starts
            # with the first physical stage's texture, before later assignments.
            first_physical_problem = next(
                stage.problem for stage in self.stages
                if stage.entrypoint_kind in {"flat_run", "flat_relax"} and stage.action is None
            )
            initial_magnets = {
                magnet.object_id or magnet.name: magnet
                for magnet in first_physical_problem.magnets
            }
            magnets = []
            for magnet in candidate.magnets:
                initial = initial_magnets.get(magnet.object_id or magnet.name)
                if initial is None:
                    magnets.append(magnet)
                    continue
                initial_textures = {
                    region.region_id: region.texture_override for region in initial.object_regions
                }
                magnets.append(
                    replace(
                        magnet,
                        m0=initial.m0,
                        object_regions=tuple(
                            replace(region, texture_override=initial_textures.get(region.region_id))
                            for region in magnet.object_regions
                        ),
                    )
                )
            candidate = replace(candidate, magnets=magnets)
        return replace(
            candidate,
            field_drives=tuple(
                drive for drive in candidate.field_drives if drive.id not in introduced_ids
            ),
            mask_field_drives=self._base_mask_field_drives(candidate, introduced_ids),
            antenna_target_projections=tuple(
                projection for projection in candidate.antenna_target_projections
                if projection.id not in introduced_projection_ids
            ),
            solved_antenna_drives=tuple(
                drive for drive in candidate.solved_antenna_drives
                if drive.id not in introduced_antenna_drive_ids
            ),
            antenna_spectrum_requests=tuple(
                request for request in candidate.antenna_spectrum_requests
                if request.id not in introduced_spectrum_ids
            ),
            runtime_metadata=runtime_metadata,
            study=study,
        )

    def _base_mask_field_drives(
        self, candidate: Problem, introduced_ids: set[str]
    ) -> tuple[object, ...]:
        """Whole-study mask antennas as they are before the first stage.

        Stage actions update or remove a whole-study antenna in the final problem;
        the base keeps the definition captured before any stage ran. Antennas added
        with ``study.field_drives.add`` after the first stage are kept as well.
        """
        if not self.stages:
            return tuple(
                drive for drive in candidate.mask_field_drives if drive.id not in introduced_ids
            )
        initial = tuple(self.stages[0].problem.mask_field_drives)
        initial_ids = {drive.id for drive in initial}
        late = tuple(
            drive
            for drive in candidate.mask_field_drives
            if drive.id not in initial_ids and drive.id not in introduced_ids
        )
        return initial + late

    def study_pipeline_document(self) -> dict[str, object] | None:
        from fullmag.runtime.script_builder import export_study_pipeline_document

        return export_study_pipeline_document(self)

    def to_ir(
        self,
        *,
        requested_backend,
        execution_mode,
        execution_precision,
        asset_cache: dict[str, dict[str, object] | None] | None = None,
        include_geometry_assets: bool = True,
        runtime_device_override: str | None = None,
        source_root: str | Path | None = None,
        _copy_cached_geometry_assets: bool = True,
        _accepted_preparation: dict[str, object] | None = None,
    ) -> dict[str, object]:
        study_pipeline = self.study_pipeline_document()
        physical_stages = [stage for stage in self.stages if stage.action is None]
        if physical_stages and all(
            (isinstance(stage.problem.study, NonlinearDispersion) and stage.problem.study.waveguide is not None)
            or (isinstance(stage.problem.study, FloquetStability) and stage.problem.study.orbit_method == "tw_bloch_s2")
            for stage in physical_stages
        ):
            # A waveguide-only pipeline carries its own 2D cross section. The
            # base scene still supplies stable geometry/material identity, but
            # must not trigger an unrelated 3D tetrahedral mesh build.
            include_geometry_assets = False
        base_problem = self.pipeline_base_problem()
        effective_source_root = (
            Path(source_root) if source_root is not None else self.source_path.parent
        )
        ir = base_problem.to_ir(
            requested_backend=requested_backend,
            execution_mode=execution_mode,
            execution_precision=execution_precision,
            script_source=self.script_source,
            source_root=effective_source_root,
            entrypoint_kind=self.entrypoint_kind,
              asset_cache=asset_cache,
              include_geometry_assets=include_geometry_assets,
              study_pipeline=study_pipeline,
              runtime_device_override=runtime_device_override,
              _copy_cached_geometry_assets=_copy_cached_geometry_assets,
              _accepted_preparation=_accepted_preparation,
        )
        runtime_metadata = ir.get("problem_meta", {}).get("runtime_metadata")
        if isinstance(runtime_metadata, dict):
            runtime_metadata["output_storage_source_dir"] = str(
                self.source_path.parent.resolve()
            )
            runtime_metadata["output_storage_source_stem"] = self.source_path.stem
        workspace_problem = (
            self.pipeline_base_problem(self.workspace_problem)
            if self.workspace_problem is not None
            else None
        )
        if workspace_problem is None or workspace_problem == base_problem:
            if runtime_device_override is not None:
                apply_ir_runtime_device_override(ir, runtime_device_override)
            return ir

        workspace_ir = workspace_problem.to_ir(
            requested_backend=requested_backend,
            execution_mode=execution_mode,
            execution_precision=execution_precision,
            script_source=self.script_source,
            source_root=effective_source_root,
            entrypoint_kind="flat_workspace",
            asset_cache=asset_cache,
            include_geometry_assets=False,
            study_pipeline=study_pipeline,
            runtime_device_override=runtime_device_override,
        )
        runtime_metadata = ir["problem_meta"]["runtime_metadata"]
        workspace_runtime_metadata = workspace_ir["problem_meta"]["runtime_metadata"]
        for key in ("model_builder", "script_sync", "domain_frame", "study_pipeline"):
            if key in workspace_runtime_metadata:
                runtime_metadata[key] = workspace_runtime_metadata[key]
        if runtime_device_override is not None:
            apply_ir_runtime_device_override(ir, runtime_device_override)
        return ir


def load_problem_from_script(
    path: str | Path,
    *,
    lightweight_assets: bool = False,
    source_bytes: bytes | None = None,
    material_catalog: Iterable[Mapping[str, object]] | None = None,
    material_catalog_unavailable: bool = False,
    capture_provenance: bool = False,
    excluded_dependency_paths: Iterable[str | Path] = (),
) -> LoadedProblem:
    import fullmag.world as world
    from fullmag._material_versions import _bind_catalog, _bind_unavailable_catalog

    source_path = Path(path).resolve()
    if source_bytes is None:
        spec = importlib.util.spec_from_file_location(
            f"fullmag_user_script_{uuid4().hex}", source_path
        )
        if spec is None or spec.loader is None:
            raise RuntimeError(f"Could not load script from {source_path}")
        module = importlib.util.module_from_spec(spec)
        dont_inherit = True
    else:
        try:
            script_source = source_bytes.decode("utf-8")
            source_text = importlib.util.decode_source(source_bytes)
        except (UnicodeDecodeError, SyntaxError) as error:
            raise RuntimeError(f"Could not decode captured script {source_path}: {error}") from error
        module = ModuleType(f"fullmag_user_script_{uuid4().hex}")
        module.__file__ = str(source_path)
        module.__package__ = ""
        # Mask and time functions are transpiled from their source; let
        # inspect read the captured text instead of the file on disk.
        from fullmag.model.mask_function import register_script_source

        register_script_source(str(source_path), source_text)
        dont_inherit = False

    with ExitStack() as stack:
        if material_catalog_unavailable:
            stack.enter_context(_bind_unavailable_catalog())
        elif material_catalog is not None:
            stack.enter_context(_bind_catalog(material_catalog))
        capture_root = source_path.parent
        env_session_dir = os.environ.get("FULLMAG_SESSION_DIR")
        if capture_root.name == ".fullmag" and env_session_dir:
            try:
                resolved_session_dir = Path(env_session_dir).resolve()
                if capture_root.parent == resolved_session_dir:
                    capture_root = resolved_session_dir
            except OSError:
                pass
        world.begin_script_capture(capture_root)
        stack.callback(world.finish_script_capture)
        world.set_script_capture_lightweight_assets(lightweight_assets)
        if source_bytes is None:
            # SourceFileLoader.exec_module may accept timestamp-and-size-valid
            # bytecode after this file is rewritten within one second. Capture
            # and execute the source once, then retain that same content.
            source_content = source_path.read_bytes()
            source_text = importlib.util.decode_source(source_content)
            script_source = (
                source_content.decode("utf-8")
                .replace("\r\n", "\n")
                .replace("\r", "\n")
            )
        recorder = None
        if capture_provenance:
            from fullmag.runtime.provenance import capture_provenance as _capture_provenance

            recorder = stack.enter_context(
                _capture_provenance(
                    source_path,
                    source_text=source_text,
                    excluded_paths=excluded_dependency_paths,
                )
            )
        code = compile(source_text, str(source_path), "exec", dont_inherit=dont_inherit)
        exec(code, module.__dict__)
        workspace_problem = world.capture_workspace_problem()
        extracted_entrypoint_kind = None
        if workspace_problem is None and not world.capture_executed_stages():
            # build() can author declarations itself. Keep capture alive until
            # it returns, and use its returned Problem rather than ambient world.
            workspace_problem, extracted_entrypoint_kind = _extract_problem(module)
        if recorder is not None and workspace_problem is not None:
            recorder.bind_problem_objects(workspace_problem)
        execution_problem = workspace_problem
        antenna_inventory = world.capture_antenna_authoring_inventory()
        if workspace_problem is not None:
            workspace_problem = antenna_inventory.merge_into(workspace_problem)
        declared_stages = world.capture_declared_stages()
        authored_study_pipeline = world.capture_study_pipeline_document(workspace_problem)
        captured_stages = world.finish_script_capture()
        provenance_trace = list(recorder.records) if recorder is not None else []
        runtime_dependencies = (
            recorder.finalize_runtime_dependencies() if recorder is not None else []
        )
        if captured_stages:
            loaded_stages = tuple(
                LoadedStage(
                    problem=stage.problem,
                    entrypoint_kind=stage.entrypoint_kind,
                    default_until_seconds=stage.default_until_seconds,
                    action=stage.action,
                    stage_id=stage.stage_id,
                    output_every_seconds=stage.output_every_seconds,
                    table_autosave=stage.table_autosave,
                    autosave=stage.autosave,
                    magnetization_assignments=stage.magnetization_assignments,
                )
                for stage in captured_stages
            )
            final_stage = loaded_stages[-1]
            return LoadedProblem(
                problem=final_stage.problem,
                source_path=source_path,
                script_source=script_source,
                entrypoint_kind="flat_sequence" if len(loaded_stages) > 1 else final_stage.entrypoint_kind,
                default_until_seconds=final_stage.default_until_seconds,
                stages=loaded_stages,
                workspace_problem=workspace_problem,
                auto_execute_stages=True,
                antenna_inventory=antenna_inventory,
                provenance_trace=provenance_trace,
                runtime_dependencies=runtime_dependencies,
                study_pipeline=authored_study_pipeline,
            )

        if declared_stages and workspace_problem is not None:
            loaded_stages = tuple(
                LoadedStage(
                    problem=stage.problem,
                    entrypoint_kind=stage.entrypoint_kind,
                    default_until_seconds=stage.default_until_seconds,
                    action=stage.action,
                    stage_id=stage.stage_id,
                    output_every_seconds=stage.output_every_seconds,
                    table_autosave=stage.table_autosave,
                    autosave=stage.autosave,
                    magnetization_assignments=stage.magnetization_assignments,
                )
                for stage in declared_stages
            )
            return LoadedProblem(
                problem=execution_problem,
                source_path=source_path,
                script_source=script_source,
                entrypoint_kind=extracted_entrypoint_kind or "flat_workspace",
                default_until_seconds=_extract_default_until(module, execution_problem) if extracted_entrypoint_kind else None,
                stages=loaded_stages,
                workspace_problem=workspace_problem,
                auto_execute_stages=False,
                antenna_inventory=antenna_inventory,
                provenance_trace=provenance_trace,
                runtime_dependencies=runtime_dependencies,
                study_pipeline=authored_study_pipeline,
            )

        if workspace_problem is not None:
            return LoadedProblem(
                problem=execution_problem,
                source_path=source_path,
                script_source=script_source,
                entrypoint_kind=extracted_entrypoint_kind or "flat_workspace",
                default_until_seconds=_extract_default_until(module, execution_problem) if extracted_entrypoint_kind else None,
                stages=(),
                workspace_problem=workspace_problem,
                antenna_inventory=antenna_inventory,
                provenance_trace=provenance_trace,
                runtime_dependencies=runtime_dependencies,
                study_pipeline=authored_study_pipeline,
            )


def _extract_problem(module: ModuleType) -> tuple[Problem, str]:
    build = getattr(module, "build", None)
    if callable(build):
        problem = build()
        if not isinstance(problem, Problem):
            raise TypeError("build() must return a fullmag.Problem instance")
        return problem, "build"

    problem = getattr(module, "problem", None)
    if isinstance(problem, Problem):
        return problem, "problem"

    raise RuntimeError(
        "Script must define build() -> Problem, a top-level problem, or use flat fm.run()/fm.relax()"
    )


def _extract_default_until(module: ModuleType, problem: Problem) -> float | None:
    for attr_name in ("DEFAULT_UNTIL", "default_until"):
        value = getattr(module, attr_name, None)
        if value is None:
            continue
        if "static_field_probe" in problem.runtime_metadata:
            if not isinstance(problem.study, TimeEvolution):
                raise ValueError("static_field_probe requires a time-evolution study")
            validate_probe_marker(problem.runtime_metadata["static_field_probe"], value)
            return 0.0
        if not isinstance(value, (int, float)):
            raise TypeError(f"{attr_name} must be a positive number if defined")
        value = float(value)
        if value <= 0.0:
            raise ValueError(f"{attr_name} must be positive if defined")
        return value
    return None
