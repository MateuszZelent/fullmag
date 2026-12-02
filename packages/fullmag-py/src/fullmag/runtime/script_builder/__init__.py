"""Modular canonical Python script builder package."""

from __future__ import annotations

from . import authoring_doc, direct_problem, domains, extractors, render, statement_ir
from .authoring_doc import (
    AuthoringDoc,
    PinnedFemMeshSourceOutsideRoot,
    authoring_doc_from_builder_draft,
    authoring_doc_from_scene_document,
    canonical_material_constitutive_hint,
    decode_conservative_current_source,
    decode_external_lead_preparation,
    scene_pbc_from_ir,
    validate_physics_stack_compatibility,
)
from .direct_problem import (
    materialize_loaded_problem,
    resolve_pinned_fem_mesh_source,
)
from .domains import (
    DEFAULT_ADAPTIVE_ATOL,
    DEFAULT_ADAPTIVE_DT_MIN,
    emit_antennas_fields,
    emit_couplings_boundaries,
    emit_geometry_materials,
    emit_mechanics,
    emit_mesh_workflow,
    emit_outputs_monitors,
    emit_runtime_solver,
    emit_stages,
    emit_transport_spin,
)
from .extractors import (
    authoring_doc_from_loaded_problem,
    export_builder_draft,
    export_study_pipeline_document,
)
from .render import (
    DOMAIN_EMITTERS,
    build_script_plan,
    render_domain_fragment,
    render_domain_fragment_payload,
    render_loaded_problem_as_flat_script,
    render_loaded_problem_as_script,
    render_scene_document_as_script,
    render_script_plan,
    rewrite_loaded_problem_script,
)
from .statement_ir import ScriptPlan, StyleHints

__all__ = [
    "AuthoringDoc",
    "DEFAULT_ADAPTIVE_ATOL",
    "DEFAULT_ADAPTIVE_DT_MIN",
    "DOMAIN_EMITTERS",
    "PinnedFemMeshSourceOutsideRoot",
    "ScriptPlan",
    "StyleHints",
    "authoring_doc",
    "authoring_doc_from_builder_draft",
    "authoring_doc_from_loaded_problem",
    "authoring_doc_from_scene_document",
    "build_script_plan",
    "canonical_material_constitutive_hint",
    "decode_conservative_current_source",
    "decode_external_lead_preparation",
    "direct_problem",
    "domains",
    "emit_antennas_fields",
    "emit_couplings_boundaries",
    "emit_geometry_materials",
    "emit_mechanics",
    "emit_mesh_workflow",
    "emit_outputs_monitors",
    "emit_runtime_solver",
    "emit_stages",
    "emit_transport_spin",
    "export_builder_draft",
    "export_study_pipeline_document",
    "extractors",
    "materialize_loaded_problem",
    "render",
    "render_domain_fragment",
    "render_domain_fragment_payload",
    "render_loaded_problem_as_flat_script",
    "render_loaded_problem_as_script",
    "render_scene_document_as_script",
    "render_script_plan",
    "resolve_pinned_fem_mesh_source",
    "rewrite_loaded_problem_script",
    "scene_pbc_from_ir",
    "statement_ir",
    "validate_physics_stack_compatibility",
]


def __dir__() -> list[str]:
    return sorted(__all__)
