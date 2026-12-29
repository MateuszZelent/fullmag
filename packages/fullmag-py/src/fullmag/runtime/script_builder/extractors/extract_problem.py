"""Top-level LoadedProblem -> builder draft and AuthoringDoc extractors."""

from __future__ import annotations

from collections.abc import Mapping
import copy

from fullmag.model.compute_resources import ComputeResources
from fullmag.model.dynamics import DEFAULT_GAMMA
from fullmag.model.energy import OerstedCylinder, OerstedField
from fullmag.model.execution_profile import ExecutionProfile, ExecutionRequestLayer
from fullmag.model.problem import FdmPbc, Problem
from fullmag.model.study import (
    DEFAULT_RELAXATION_MAX_STEPS,
    DEFAULT_RELAXATION_TORQUE_TOLERANCE_APM,
)
from fullmag.runtime.execution_intent import copy_execution_intent
from fullmag.runtime.fem_demag_accuracy import validate_authored_fem_demag_accuracy_contract
from fullmag.runtime.loader import LoadedProblem
from fullmag.runtime.script_builder.authoring_doc import (
    AuthoringDoc,
    authoring_doc_from_builder_draft,
    authoring_doc_from_scene_document,
)
from fullmag.runtime.script_builder.extractors.extract_geometry import (
    _export_auxiliary_geometry_entry,
    _export_domain_frame,
    _export_fem_domain_mesh_reference,
    _export_geometry_entry,
    _export_global_mesh_state,
    _export_initial_state,
    _export_universe,
    _script_api_surface,
)
from fullmag.runtime.script_builder.extractors.extract_physics import (
    _export_current_module_entry,
    _export_demag_realization,
    _export_excitation_analysis,
    _export_fdm,
    _export_fem_bb_preconditioner,
    _export_fem_demag_solver_policy,
    _export_output_storage,
    _export_spin_torque_entry,
    _export_spin_transport_entry,
    _export_table_autosave,
    _export_thermal_noise,
    _normalize_mapping,
    _object_damping,
    _problem_external_field,
    _problem_has_demag,
    _problem_has_exchange,
    _problem_rotated_interfacial_dmi,
    _problem_rotated_interfacial_dmi_object_ids,
    _text_number,
)
from fullmag.runtime.script_builder.extractors.extract_stages import (
    _adaptive_timestep_draft,
    _builder_base_problem,
    _builder_stage_sequence,
    _export_stage_draft_with_identity,
    _first_relax_stage,
    _is_exact_max_err_policy,
    export_study_pipeline_document,
)


def _execution_profile_values(
    source: Mapping[str, object],
    *,
    context: str,
) -> tuple[ExecutionProfile | None, list[ExecutionRequestLayer]]:
    if "execution_profile" not in source:
        if "execution_layers" not in source:
            return None, []
        layers = source["execution_layers"]
        if not isinstance(layers, list):
            raise ValueError(f"{context}.execution_layers must be a list")
        if layers:
            raise ValueError(f"{context}.execution_layers requires execution_profile")
        return None, []

    profile = ExecutionProfile.from_ir(source["execution_profile"])
    raw_layers = source.get("execution_layers", [])
    if not isinstance(raw_layers, list):
        raise ValueError(f"{context}.execution_layers must be a list")
    return profile, [ExecutionRequestLayer.from_ir(layer) for layer in raw_layers]


def _compute_resources_values(
    source: Mapping[str, object],
    *,
    context: str,
) -> ComputeResources | None:
    if "compute_resources" not in source:
        return None
    value = source["compute_resources"]
    if not isinstance(value, Mapping):
        raise ValueError(f"{context}.compute_resources must be an object")
    return ComputeResources.from_ir(value)


def export_builder_draft(
    loaded: LoadedProblem,
    *,
    replay_initial_magnetization: bool = True,
) -> dict[str, object]:
    base_problem = loaded.pipeline_base_problem(
        loaded.workspace_problem or loaded.problem,
        replay_initial_magnetization=replay_initial_magnetization,
    )
    authored_problem = loaded.workspace_problem or loaded.problem
    base_damping = _object_damping(base_problem)
    base_field = _problem_external_field(base_problem)
    relax_stage = _first_relax_stage(loaded)
    source_root = loaded.source_path.parent
    base_dynamics = getattr(base_problem.study, "dynamics", None)
    adaptive_policy = (
        base_dynamics.adaptive_timestep if base_dynamics is not None else None
    )
    exact_max_err = (
        adaptive_policy is not None and _is_exact_max_err_policy(adaptive_policy)
    )
    pbc = base_problem.pbc
    fem = base_problem.discretization.fem if base_problem.discretization is not None else None
    if isinstance(pbc, FdmPbc):
        pbc_ir = pbc.to_ir()
    elif pbc is None:
        pbc_ir = None
    else:
        pbc_ir = FdmPbc(tuple(bool(value) for value in pbc)).to_ir()

    draft = {
        **copy_execution_intent(authored_problem.runtime_metadata),
        "revision": 1,
        "study_name": base_problem.name,
        "backend": base_problem.runtime.backend_target.value,
        "requested_backend": base_problem.runtime.backend_target.value,
        "requested_device": base_problem.runtime.device_target.value,
        "requested_precision": base_problem.runtime.execution_precision.value,
        "requested_mode": base_problem.runtime.execution_mode.value,
        "cpu_threads": base_problem.runtime.cpu_threads,
        "parallel_execution": base_problem.runtime.parallel_execution.to_ir(),
        "pbc": pbc_ir,
        "fem_demag_solver_policy": _export_fem_demag_solver_policy(base_problem),
        "fem_bb_preconditioner": _export_fem_bb_preconditioner(base_problem),
        **({"fem_magnetization_order": fem.magnetization_order}
           if fem is not None and fem.magnetization_order is not None else {}),
        **({"fem_p2_formulation": fem.p2_formulation}
           if fem is not None and fem.p2_formulation is not None else {}),
        **({"fem_geometry_order": fem.geometry_order}
           if fem is not None and fem.geometry_order is not None else {}),
        "fem_demag_accuracy_contract": validate_authored_fem_demag_accuracy_contract(
            base_problem.runtime_metadata,
            context="runtime_metadata.fem_demag_accuracy_contract",
        ),
        "exchange_enabled": _problem_has_exchange(base_problem),
        "demag_enabled": _problem_has_demag(base_problem),
        "demag_realization": _export_demag_realization(base_problem),
        "external_field": _problem_external_field(base_problem),
        "thermal_noise": _export_thermal_noise(base_problem),
        "rotated_interfacial_dmi": _problem_rotated_interfacial_dmi(base_problem),
        "rotated_interfacial_dmi_object_ids": (
            _problem_rotated_interfacial_dmi_object_ids(base_problem)
        ),
        "solver": {
            "integrator": base_dynamics.integrator if base_dynamics is not None else None,
            "fixed_timestep": _text_number(base_dynamics.fixed_timestep) if base_dynamics is not None else None,
            "dt_initial": _text_number(
                adaptive_policy.dt_initial
                if exact_max_err
                else None
            ),
            "dt_min": _text_number(
                adaptive_policy.dt_min
                if exact_max_err
                else None
            ),
            "dt_max": _text_number(
                adaptive_policy.dt_max
                if exact_max_err
                else None
            ),
            "max_err": _text_number(
                adaptive_policy.atol
                if exact_max_err
                else None
            ),
            "adaptive_timestep": _adaptive_timestep_draft(adaptive_policy),
            "demag_interval_s": _text_number(
                base_dynamics.field_refresh.demag_interval_s
                if base_dynamics is not None and base_dynamics.field_refresh is not None
                else None
            ),
            "gamma": _text_number(
                base_dynamics.gamma
                if base_dynamics is not None
                and base_dynamics.gamma is not None
                and abs(base_dynamics.gamma - DEFAULT_GAMMA) > 1e-12
                else None
            ),
            "relax_algorithm": relax_stage.algorithm if relax_stage is not None else "llg_overdamped",
            "torque_tolerance": _text_number(
                relax_stage.torque_tolerance
                if relax_stage is not None
                else DEFAULT_RELAXATION_TORQUE_TOLERANCE_APM
            ),
            "energy_tolerance": _text_number(
                relax_stage.energy_tolerance if relax_stage is not None else None
            ),
            "max_relax_steps": str(
                relax_stage.max_steps
                if relax_stage is not None
                else DEFAULT_RELAXATION_MAX_STEPS
            ),
            "max_relaxation_time_s": _text_number(
                relax_stage.stop.max_relaxation_time_s
                if relax_stage is not None
                else None
            ),
        },
        "mesh": _export_global_mesh_state(base_problem),
        **(
            {"automatic_mesh": copy.deepcopy(base_problem.runtime_metadata["mesh_workflow"]["automatic"])}
            if (base_problem.runtime_metadata.get("mesh_workflow") or {}).get("automatic")
            else {}
        ),
        "universe": _export_universe(base_problem),
        "domain_frame": _export_domain_frame(base_problem, source_root=source_root),
        "stages": [
            _export_stage_draft_with_identity(stage, base_damping, base_field)
            for stage in _builder_stage_sequence(loaded)
        ],
        "study_pipeline": export_study_pipeline_document(loaded),
        "table_autosave": _export_table_autosave(base_problem),
        "output_storage": _export_output_storage(base_problem),
        "initial_state": _export_initial_state(base_problem),
        "geometries": [
            *[
                _export_geometry_entry(magnet, base_problem, source_root=source_root)
                for magnet in base_problem.magnets
            ],
            *[
                _export_auxiliary_geometry_entry(
                    geometry,
                    base_problem,
                    source_root=source_root,
                )
                for geometry in base_problem.auxiliary_geometries
            ],
        ],
        "couplings": [coupling.to_ir() for coupling in base_problem.couplings],
        "current_modules": [
            _export_current_module_entry(module) for module in base_problem.current_modules
        ],
        "antenna_port_modes": [
            mode.to_ir() for mode in base_problem.antenna_port_modes
        ],
        "antenna_field_solve_stages": [
            stage.to_ir(source_root=source_root) for stage in authored_problem.antenna_field_solve_stages
        ],
        "antenna_target_projections": [
            projection.to_ir() for projection in authored_problem.antenna_target_projections
        ],
        "solved_antenna_drives": [
            drive.to_ir() for drive in authored_problem.solved_antenna_drives
        ],
        "antenna_spectrum_requests": [
            request.to_ir() for request in authored_problem.antenna_spectrum_requests
        ],
        "spin_transports": [
            _export_spin_transport_entry(base_problem, module)
            for module in base_problem.spin_transports
        ],
        "field_drives": [drive.to_ir() for drive in base_problem.field_drives],
        "mask_field_drives": [antenna.to_ir() for antenna in base_problem.mask_field_drives],
        "planar_monitors": [monitor.to_ir() for monitor in base_problem.monitors],
        "texture_monitors": copy.deepcopy(
            (base_problem.runtime_metadata or {}).get("texture_monitors") or []
        ),
        "spin_torques": [
            _export_spin_torque_entry(module) for module in base_problem.spin_torques
        ],
        "oersted_terms": [
            term.to_ir()
            for term in base_problem.energy
            if isinstance(term, (OerstedCylinder, OerstedField))
        ],
        "excitation_analysis": _export_excitation_analysis(base_problem),
    }
    if base_problem.elasticity_modules:
        draft["elasticity_modules"] = [
            module.to_ir() for module in base_problem.elasticity_modules
        ]
    if base_problem.magnetoelastic_modules:
        elasticity_by_object = {
            module.object_id: module.elasticity
            for module in base_problem.elasticity_modules
        }
        draft["magnetoelastic_modules"] = [
            module.to_ir(elasticity=elasticity_by_object.get(module.object_id))
            for module in base_problem.magnetoelastic_modules
        ]
    if base_problem.piezoelectric_modules:
        draft["piezoelectric_modules"] = [
            module.to_ir() for module in base_problem.piezoelectric_modules
        ]
    if base_problem.electric_bcs:
        draft["electric_bcs"] = [
            bc.to_ir() for bc in base_problem.electric_bcs
        ]
    if base_problem.acoustic_drives:
        draft["acoustic_drives"] = [
            drive.to_ir() for drive in base_problem.acoustic_drives
        ]
    if base_problem.mechanical_bcs:
        draft["mechanical_bcs"] = [
            bc.to_ir() for bc in base_problem.mechanical_bcs
        ]
    if base_problem.mechanical_interfaces:
        draft["mechanical_interfaces"] = [
            iface.to_ir() for iface in base_problem.mechanical_interfaces
        ]
    if base_problem.mechanical_loads:
        draft["mechanical_loads"] = [
            load.to_ir() for load in base_problem.mechanical_loads
        ]
    if base_problem.tunnel_barriers:
        draft["tunnel_barriers"] = [tb.to_ir() for tb in base_problem.tunnel_barriers]
    if base_problem.exchange_bias_interfaces:
        draft["exchange_bias_interfaces"] = [
            eb.to_ir() for eb in base_problem.exchange_bias_interfaces
        ]
    if base_problem.interfacial_anisotropies:
        draft["interfacial_anisotropies"] = [
            ipma.to_ir() for ipma in base_problem.interfacial_anisotropies
        ]
    if base_problem.external_circuits:
        default_barrier_id = (
            base_problem.tunnel_barriers[0].id
            if len(base_problem.tunnel_barriers) == 1
            else None
        )
        draft["external_circuits"] = [
            circ.to_ir(default_tunnel_barrier_id=default_barrier_id)
            for circ in base_problem.external_circuits
        ]
    hidden_object_ids = authored_problem.runtime_metadata.get("hidden_scene_object_ids")
    if hidden_object_ids:
        draft["hidden_scene_object_ids"] = hidden_object_ids
    object_notes = authored_problem.runtime_metadata.get("scene_object_notes")
    if isinstance(object_notes, Mapping) and object_notes:
        normalized_notes = {
            str(obj_id): str(note)
            for obj_id, note in sorted(object_notes.items())
            if isinstance(note, str) and note != ""
        }
        if normalized_notes:
            draft["scene_object_notes"] = normalized_notes
    from fullmag.runtime.domain_mesh_source import source_from_problem
    shared_source = source_from_problem(base_problem)
    if shared_source is not None:
        draft["shared_domain_mesh_source"] = shared_source
    material_metadata = base_problem.runtime_metadata.get("material_assets")
    if material_metadata is not None:
        from fullmag.runtime.material_assets import (
            canonical_material_assets,
            reconcile_material_assets,
            restore_inactive_material_dmi,
        )

        material_metadata = canonical_material_assets(material_metadata)
        for magnet in base_problem.magnets:
            if magnet.object_id is None:
                # The DSL's default ID remains its name, but a newly authored
                # geometry without an explicit ID cannot inherit an old asset.
                material_metadata["assignments"].pop(magnet.name, None)
                material_metadata.get("inactive_dmi", {}).pop(magnet.name, None)
                material_metadata.get("active_dmi_without_coefficient", {}).pop(magnet.name, None)
        restore_inactive_material_dmi(material_metadata, draft["geometries"])
        draft["material_assets"] = reconcile_material_assets(
            material_metadata,
            draft["geometries"],
            elasticity_modules=draft.get("elasticity_modules"),
            magnetoelastic_modules=draft.get("magnetoelastic_modules"),
        )
    fem_domain_mesh = _export_fem_domain_mesh_reference(
        base_problem,
        source_root=source_root,
    )
    if fem_domain_mesh is not None:
        draft["fem_domain_mesh"] = fem_domain_mesh
        from fullmag.meshing._curved_operations import has_shell_profile

        if has_shell_profile(_normalize_mapping(base_problem.runtime_metadata.get("mesh_workflow"))):
            # The pinned load is the sole source declaration for a generated
            # shell. Replaying domain_mesh as well would request a foreign import.
            draft.pop("shared_domain_mesh_source", None)
            for key in ("domain_mesh_mode", "domain_mesh_source", "domain_region_markers",
                        "domain_object_region_markers"):
                draft["mesh"].pop(key, None)
    fdm_draft = _export_fdm(base_problem)
    if fdm_draft is not None:
        draft["fdm"] = fdm_draft
    solver_draft = draft["solver"]
    if base_dynamics is None or base_dynamics.fixed_timestep is None:
        solver_draft.pop("fixed_timestep", None)
    if not solver_draft.get("gamma"):
        solver_draft.pop("gamma", None)
    if not exact_max_err:
        for key in ("dt_initial", "dt_min", "dt_max", "max_err"):
            solver_draft.pop(key, None)
    if adaptive_policy is None or exact_max_err:
        solver_draft.pop("adaptive_timestep", None)
    profile, layers = _execution_profile_values(
        _normalize_mapping(base_problem.runtime_metadata),
        context="runtime_metadata",
    )
    if profile is not None:
        draft["execution_profile"] = profile.to_ir()
        if layers:
            draft["execution_layers"] = [layer.to_ir() for layer in layers]
    resources = _compute_resources_values(
        _normalize_mapping(base_problem.runtime_metadata),
        context="runtime_metadata",
    )
    if resources is not None:
        draft["compute_resources"] = resources.to_ir()
    runtime_meta = _normalize_mapping(base_problem.runtime_metadata)
    visualization_hint = _normalize_mapping(runtime_meta.get("visualization_hint"))
    draft_viz_hint: dict[str, object] = {}
    airbox_hint = visualization_hint.get("airbox")
    if airbox_hint is not None:
        draft_viz_hint["airbox"] = copy.deepcopy(airbox_hint)
    material_constitutive_hint = runtime_meta.get(
        "material_constitutive",
        visualization_hint.get("material_constitutive"),
    )
    if material_constitutive_hint is not None:
        from fullmag.runtime.script_builder.authoring_doc import (
            canonical_material_constitutive_hint,
        )

        canonical_mc = canonical_material_constitutive_hint(
            material_constitutive_hint,
            context="runtime_metadata.material_constitutive",
        )
        if canonical_mc:
            draft_viz_hint["material_constitutive"] = canonical_mc
    if draft_viz_hint:
        draft["visualization_hint"] = draft_viz_hint
    if authored_problem.selections:
        draft["selections"] = [selection.to_ir() for selection in authored_problem.selections]
    constraints = authored_problem._collect_magnetization_constraints()
    if constraints:
        draft["magnetization_constraints"] = [
            constraint.to_ir(selections=authored_problem.selections)
            for constraint in constraints
        ]
    return draft

def authoring_doc_from_loaded_problem(
    loaded: LoadedProblem,
    *,
    overrides: Mapping[str, object] | None = None,
    replay_initial_magnetization: bool = True,
) -> AuthoringDoc:
    """Extract a ``LoadedProblem`` (plus optional overrides) into a canonical ``AuthoringDoc``."""
    draft = export_builder_draft(
        loaded,
        replay_initial_magnetization=replay_initial_magnetization,
    )
    base_problem = _builder_base_problem(loaded)
    override_dict = dict(overrides) if overrides is not None else None
    surface = _script_api_surface(base_problem, overrides=override_dict)
    return authoring_doc_from_builder_draft(
        draft,
        overrides=overrides,
        surface=surface,
        source_kind="loaded_problem",
    )
