"""Verify an archived P2 shell against the generated mesh and the current model."""
from __future__ import annotations

from collections.abc import Mapping, Sequence

from fullmag.model.discretization import FEM
from fullmag.model.geometry import Geometry

from ._curved_operations import CURVED_OPERATIONS, validate_curved_sequence
from ._curved_workflow import shell_recipe
from .persistence import MeshArtifact, mesh_inputs_match


def validate_shell_result(artifact: MeshArtifact) -> None:
    """Require the native build report to account for every archived operation."""
    report = artifact.build_report
    owners = artifact.authoring_document.get("per_geometry_mesh")
    if (not artifact.source_sha256 or (artifact.provenance or {}).get("origin") != "generated"
            or artifact.mesh.quadratic_geometry is None or not isinstance(report, Mapping)
            or report.get("build_mode") != "conformal_occ" or report.get("degraded")
            or not isinstance(owners, list) or len(owners) != 1 or not isinstance(owners[0], Mapping)):
        raise ValueError("woodpile_shell requires a generated native quadratic mesh archive")
    owner = owners[0]
    name = owner.get("geometry")
    mesh = owner.get("mesh")
    ops = mesh.get("operations") if isinstance(mesh, Mapping) else None
    statuses = report.get("operation_statuses")
    if (not name or not owner.get("object_id")
            or artifact.region_markers != [{"geometry_name": name, "marker": 1}]
            or artifact.object_region_markers or not (artifact.mesh.element_markers == 0).any()
            or not isinstance(ops, list) or not ops or not isinstance(statuses, list)):
        raise ValueError("woodpile_shell archive has inconsistent domains or missing operations")
    validate_curved_sequence(ops)
    applied = [row for row in statuses if isinstance(row, Mapping) and row.get("kind") in CURVED_OPERATIONS]
    if len(applied) != len(ops):
        raise ValueError("woodpile_shell archive does not account for all operations")
    cells = None
    for i, (op, row) in enumerate(zip(ops, applied, strict=True)):
        details = row.get("details")
        if (row.get("kind") != op["kind"] or row.get("scope") != name
                or row.get("requested") is not True or row.get("status") != "applied"
                or row.get("actual_method") != ("quadratic_edge_bisection" if i else "conformal_occ")
                or not isinstance(details, Mapping)
                or (i and (details.get("splits") != op["params"]["splits"] or details.get("cells_before") != cells))):
            raise ValueError(f"woodpile_shell archive has an inconsistent result for operation {i}")
        cells = details.get("cells_after")
    if cells != artifact.mesh.n_elements:
        raise ValueError("woodpile_shell archive cell count differs from the build report")


def validate_shell_inputs(
    artifact: MeshArtifact, workflow: Mapping[str, object], geometries: Sequence[Geometry], *,
    geometry_object_ids: Mapping[str, str] | None, fem: FEM, universe: Mapping[str, object],
    periodic_boundary_conditions: Mapping[str, object] | None,
) -> None:
    """Reconstruct the native authoring inputs independently of the archived document."""
    if not geometry_object_ids or workflow.get("domain_mesh_mode") != "explicit_shared_domain_mesh":
        raise ValueError("woodpile_shell archive requires an explicit domain with a known owner")
    generated = dict(workflow, domain_mesh_mode="generated_shared_domain_mesh", domain_mesh_source=None)
    shell_recipe(
        generated, list(geometries), geometry_object_ids=geometry_object_ids,
        geometry_order=fem.geometry_order, universe=universe,
    )
    entry, = workflow["per_geometry"]
    obj = {key: value for key, value in entry.items() if key not in {"geometry", "object_id", "mode"}}
    expected = {
        "geometries": [geometry.to_ir() for geometry in geometries],
        "fem": {k: v for k, v in fem.to_mesh_ir().items() if k not in {"mesh", "gpu_bb_preconditioner"}},
        "study_universe": universe,
        "default_mesh": workflow.get("default_mesh", {}),
        "per_geometry_mesh": [{"geometry": entry["geometry"], "object_id": entry["object_id"], "mesh": obj}],
        "periodic_boundary_conditions": periodic_boundary_conditions,
        "object_regions": [],
    }
    if not mesh_inputs_match(artifact.authoring_document, expected):
        raise ValueError("woodpile_shell archive authoring differs from the current model")
    validate_shell_result(artifact)
