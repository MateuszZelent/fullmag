"""Single-source ``dsl_schema.v1`` extractor combining Fullmag Python DSL ASTs and python-api source-maps.

Pure-stdlib and non-executing (ADR 0047 / ADR 0091): parses ``packages/fullmag-py/src/fullmag``
directly via ``ast`` (extracting ``ParamMeta`` PEP 593 ``Annotated`` metadata, promoted
``Literal[...]`` and ``SUPPORTED_*`` enums, ``inherit_doc`` bindings, signatures, and docstrings)
and cross-joins all ``public_docs/site/python-api/**/*.source-map.json`` manifests.
"""

from __future__ import annotations

import ast
import hashlib
import json
import os
from pathlib import Path
import re
from typing import Any

DSL_SCHEMA_VERSION_V1 = "dsl_schema.v1"
DSL_SCHEMA_V1_PATH = Path(__file__).resolve().with_name("dsl_schema.v1.json")

_REPO_ROOT_DEFAULT = Path(__file__).resolve().parents[5]

# Command-scoped parameter-to-enum inference (never bare param names, so unrelated
# commands like ``study.couplings.rkky.target`` or ``fm.PlanarMonitor.operator``
# never receive false-positive eigenmode enum choices).
_EIGEN_HINT_OWNERS: frozenset[str] = frozenset(
    {
        "fm.Eigenmodes",
        "Eigenmodes",
        "fm.eigenmodes",
        "fm.eigenmodes_stage",
        "study.eigenmodes",
        "study.stages.add_eigenmodes",
    }
)
_FREQ_RESPONSE_HINT_OWNERS: frozenset[str] = frozenset(
    {
        "fm.FrequencyResponse",
        "FrequencyResponse",
        "fm.frequency_response",
        "fm.frequency_response_stage",
        "study.frequency_response",
        "study.stages.add_frequency_response",
    }
)
_SPECTRAL_HINT_OWNERS: frozenset[str] = _EIGEN_HINT_OWNERS | _FREQ_RESPONSE_HINT_OWNERS
_RELAX_HINT_OWNERS: frozenset[str] = frozenset(
    {
        "fm.Relaxation",
        "Relaxation",
        "fm.relax",
        "fm.relax_stage",
        "study.relax",
        "study.stages.add_relax",
    }
)
_SOLVER_HINT_OWNERS: frozenset[str] = frozenset(
    {
        "fm.LLG",
        "LLG",
        "fm.solver",
        "study.solver",
    }
)
_AUTOSAVE_HINT_OWNERS: frozenset[str] = frozenset({"fm.StageAutosave", "StageAutosave"})
_MECHANICAL_STAGE_HINT_OWNERS: frozenset[str] = frozenset(
    {
        "fm.Relaxation",
        "Relaxation",
        "fm.TimeEvolution",
        "TimeEvolution",
        "fm.relax_stage",
        "fm.run_stage",
        "study.stages.add_relax",
        "study.stages.add_run",
    }
)
_VIZ_HINT_OWNERS: frozenset[str] = frozenset(
    {
        "MagnetHandle.visualization",
        "fm.visualization",
        "study.visualization",
    }
)

_SCOPED_PARAM_ENUM_HINTS: tuple[tuple[frozenset[str], str, str], ...] = (
    (_SOLVER_HINT_OWNERS, "integrator", "SUPPORTED_INTEGRATORS"),
    (_RELAX_HINT_OWNERS, "algorithm", "SUPPORTED_RELAXATION_ALGORITHMS"),
    (_RELAX_HINT_OWNERS, "relax_algorithm", "SUPPORTED_RELAXATION_ALGORITHMS"),
    (_EIGEN_HINT_OWNERS, "target", "SUPPORTED_EIGEN_TARGETS"),
    (_SPECTRAL_HINT_OWNERS, "operator", "SUPPORTED_EIGEN_OPERATORS"),
    (_SPECTRAL_HINT_OWNERS, "equilibrium_source", "SUPPORTED_EQUILIBRIUM_SOURCES"),
    (_SPECTRAL_HINT_OWNERS, "normalization", "SUPPORTED_EIGEN_NORMALIZATIONS"),
    (_SPECTRAL_HINT_OWNERS, "damping_policy", "SUPPORTED_EIGEN_DAMPING_POLICIES"),
    (_SPECTRAL_HINT_OWNERS, "magnetostatic_bc", "SUPPORTED_MAGNETOSTATIC_BCS"),
    (_MECHANICAL_STAGE_HINT_OWNERS, "mechanical_solver", "SUPPORTED_MECHANICAL_SOLVERS"),
    (_MECHANICAL_STAGE_HINT_OWNERS, "mechanical_scheme", "SUPPORTED_MECHANICAL_SCHEMES"),
    (_MECHANICAL_STAGE_HINT_OWNERS, "kinematics", "SUPPORTED_ELASTIC_KINEMATICS"),
    (_AUTOSAVE_HINT_OWNERS, "layout", "SUPPORTED_AUTOSAVE_LAYOUTS"),
    (_VIZ_HINT_OWNERS, "surface_color_source", "SURFACE_COLOR_SOURCE"),
    (_VIZ_HINT_OWNERS, "geometry_scope", "GEOMETRY_SCOPE"),
    (_VIZ_HINT_OWNERS, "vector_domain", "VECTOR_DOMAIN"),
    (_VIZ_HINT_OWNERS, "vector_color_mode", "VECTOR_COLOR_MODE"),
    (_VIZ_HINT_OWNERS, "field_component", "FIELD_COMPONENT"),
)


_AMBIGUOUS_SOURCE_MAP_PARAMS: frozenset[str] = frozenset(
    {
        "algorithm",
        "axis",
        "direction",
        "domain",
        "frame",
        "id",
        "kind",
        "layout",
        "mode",
        "name",
        "normalization",
        "offset",
        "operator",
        "options",
        "phi",
        "scale",
        "shape",
        "source",
        "target",
        "theta",
        "value",
        "values",
    }
)


def _resolve_scoped_enum_hint(
    owner_candidates: tuple[str, ...],
    param_name: str,
) -> str | None:
    """Return an enum ref only when both command owner and parameter name match."""
    owner_set = set(owner_candidates)
    for allowed_owners, target_param, enum_ref in _SCOPED_PARAM_ENUM_HINTS:
        if param_name == target_param and owner_set.intersection(allowed_owners):
            return enum_ref
    return None


def _extract_fullmag_public_exports(init_path: Path) -> tuple[frozenset[str], frozenset[str]]:
    """Parse ``fullmag/__init__.py`` via AST to return ``(__all__, top_level_bound_names)``."""
    tree = ast.parse(init_path.read_text(encoding="utf-8"), filename=str(init_path))
    all_names: set[str] = set()
    bound_names: set[str] = set()
    for node in tree.body:
        if isinstance(node, ast.ImportFrom):
            for alias in node.names:
                bound_names.add(alias.asname or alias.name)
        elif isinstance(node, ast.Import):
            for alias in node.names:
                bound_names.add(alias.asname or alias.name.split(".", 1)[0])
        elif isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
            bound_names.add(node.name)
        elif isinstance(node, ast.Assign):
            for target in node.targets:
                if isinstance(target, ast.Name):
                    bound_names.add(target.id)
                    if target.id == "__all__" and isinstance(node.value, (ast.List, ast.Tuple)):
                        for elt in node.value.elts:
                            if isinstance(elt, ast.Constant) and isinstance(elt.value, str):
                                all_names.add(elt.value)
    return frozenset(all_names), frozenset(bound_names)

_PARAM_ALIAS_HINTS: dict[str, str] = {
    "dt": "fix_dt",
    "max_error": "max_err",
    "tolA": "tolT",
    "hmax": "maximum_element_size",
    "hmin": "minimum_element_size",
    "growth_rate": "maximum_element_growth_rate",
    "interface_hmax": "interface_maximum_element_size",
    "edge_hmax": "edge_maximum_element_size",
    "corner_hmax": "corner_maximum_element_size",
}

_FALLBACK_SUMMARIES: dict[str, str] = {
    "study.name": "Return the authored name of the active study.",
    "study.load": "Load an initial or saved field state onto the study.",
    "study.mesh": "Configure global FEM meshing defaults for the study.",
    "study.object_mesh_defaults": "Configure per-object default FEM mesh parameters.",
    "study.conductor": "Register an electrically conducting auxiliary solid in the study.",
    "study.antenna_field_source": "Attach a legacy or analytical RF antenna field source to the study.",
    "study.current_transport": "Register a charge current-transport solve module in the study.",
    "study.spin_torque": "Register a spin-transfer or spin-orbit torque module in the study.",
    "study.oersted": "Register an Oersted magnetic field source in the study.",
    "study.spin_wave_excitation": "Configure spin-wave excitation k-spectrum analysis for an antenna source.",
    "study.RunWhile": "Create a conditional run-while termination policy object.",
    "study.stages.add_stage": "Append an explicit stage specification to the study stage pipeline.",
    "study.stages.change_device": "Schedule an execution-device switch stage in the study pipeline.",
    "MagnetHandle.add_region": "Attach a named geometric sub-region to this magnetic body.",
    "MagnetHandle.remove_region": "Remove an authored geometric sub-region from this magnetic body.",
    "MagnetHandle.rename_region": "Rename an authored sub-region on this magnetic body.",
    "MagnetHandle.reorder_region": "Reorder an authored sub-region in priority order on this magnetic body.",
    "MagnetHandle.set_material_field": "Assign a spatially varying MaterialParameterField to this body or region.",
    "MagnetHandle.surface": "Select a named boundary surface on this magnetic body for couplings or BCs.",
    "MagnetHandle.load": "Load a magnetization or field state onto this magnetic body.",
    "MagnetHandle.save": "Save a magnetization or field state from this magnetic body.",
    "GeometryMeshHandle.build": "Build the finite-element mesh for this geometry using its configured policy.",
    "GeometryMeshHandle.optimize": "Run mesh-quality optimization passes on this geometry mesh.",
    "GeometryMeshHandle.refine": "Uniformly refine the finite-element mesh of this geometry.",
    "GeometryMeshHandle.smooth": "Apply Laplacian smoothing iterations to this geometry mesh.",
    "RelaxStageBuilder.autosave": "Attach stage-level field autosave settings to this relaxation stage.",
    "RelaxStageBuilder.tableautosave": "Attach scalar table autosave cadence to this relaxation stage.",
    "RunStageBuilder.autosave": "Attach stage-level field autosave settings to this time-evolution stage.",
    "StudyUniverseHandle.mesh": "Configure background airbox/universe mesh sizing parameters.",
    "StudyAirboxHandle.load": "Load a persisted field state onto the airbox domain.",
    "StudyAirboxHandle.save": "Save a field state from the airbox domain.",
    "StudyMeshHandle.save": "Persist the built shared FEM domain mesh to disk with SHA-256 metadata.",
    "StudyMeshHandle.load": "Load and pin a persisted shared FEM domain mesh from disk.",
    "StudyMeshHandle.save_or_load": "Load a persisted shared FEM domain mesh if present, or build and save it.",
    "StudyMeshHandle.export": "Export the shared domain mesh to an external mesh file.",
    "StudyMeshHandle.import_": "Import an external mesh file as the study domain mesh.",
    "StudyCouplingsHandle.exchange": "Register direct inter-object or inter-region exchange coupling.",
    "StudyCouplingsHandle.rkky": "Register bilinear RKKY interlayer exchange coupling between two bodies or surfaces.",
    "StudyCouplingsHandle.interlayer_exchange": "Register bilinear and biquadratic interlayer exchange coupling.",
    "StudyAcousticDriveRegistry.add_idt": "Register an interdigital transducer (IDT) surface acoustic traction drive.",
    "StudyAcousticDriveRegistry.add_picosecond_strain": "Register an ultrafast picosecond thermoelastic strain pulse drive.",
    "StudyAcousticDriveRegistry.add_harmonic_traction": "Register a harmonic complex-phasor surface traction drive.",
}

_DOMAIN_BY_METHOD_PREFIX: tuple[tuple[tuple[str, ...], str], ...] = (
    (
        (
            "engine",
            "device",
            "mode",
            "threads",
            "parallel_execution",
            "execution_profile",
            "resources",
            "fem_demag_solver",
            "fem_bb_preconditioner",
            "solver",
            "pbc",
            "fdm",
            "cell",
            "boundary_correction",
            "interactive",
            "wait_for_solve",
            "runtime_metadata",
            "b_ext",
            "demag",
            "exchange",
            "disable_exchange",
            "disable_demag",
            "thermal_noise",
            "visualization",
            "study",
            "parameter",
        ),
        "runtime_solver",
    ),
    (
        (
            "geometry",
            "geometry_object",
            "solid",
            "conductor",
            "add_region",
            "remove_region",
            "rename_region",
            "reorder_region",
            "set_material_field",
            "surface",
            "Box",
            "Cylinder",
            "Sphere",
            "Cone",
            "Torus",
            "Ellipse",
            "Ellipsoid",
            "PolygonPrism",
            "SinWaveguide",
            "ArchWaveguide",
            "ImportedGeometry",
            "Array3D",
            "ArrayAxisSpec",
            "Union",
            "Difference",
            "Intersection",
            "Xor",
            "Translate",
            "Transform",
            "Material",
            "Ferromagnet",
            "MaterialParameterField",
            "ObjectRegion",
        ),
        "geometry_materials",
    ),
    (
        (
            "rkky",
            "interlayer_exchange",
            "absorbing_boundary",
            "SpatialAbsorbingLayer",
            "AbsorbingBoundaryLayer",
            "AbsorbingBoundaryLayers",
            "FloquetBC",
            "PeriodicBC",
        ),
        "couplings_boundaries",
    ),
    (
        (
            "Elasticity",
            "MagnetoelasticCoupling",
            "MechanicalBoundaryCondition",
            "EquilibriumMechanicalState",
            "add_mechanical_bc",
            "add_idt",
            "add_picosecond_strain",
            "add_harmonic_traction",
        ),
        "mechanics",
    ),
    (
        (
            "current_transport",
            "spin_transport",
            "spin_torque",
            "oersted",
            "CurrentTransport",
            "SpinDriftDiffusion",
            "SlonczewskiSTT",
            "ZhangLiSTT",
            "SpinOrbitTorque",
            "PrescribedSpinOrbitTorque",
            "InterfaceCppSTT",
            "DriftDiffusionSpinTorque",
            "OerstedCylinder",
            "OerstedField",
        ),
        "transport_spin",
    ),
    (
        (
            "antenna",
            "field_drive",
            "spin_wave_excitation",
            "CPWAntenna",
            "MicrostripAntenna",
            "AntennaFieldSource",
            "AntennaPortMode",
            "AntennaFieldSolveStage",
            "AntennaTargetProjection",
            "SolvedAntennaDrive",
            "AntennaSpectrumRequest",
            "RegionalFieldDrive",
            "MaskAntenna",
            "SpinWaveExcitationAnalysis",
            "Constant",
            "Sinusoidal",
            "Pulse",
            "SincPulse",
            "PiecewiseLinear",
        ),
        "antennas_fields",
    ),
    (
        (
            "mesh",
            "hmax",
            "fem_order",
            "build_mesh",
            "build_domain_mesh",
            "domain_mesh",
            "frozen_magnetic_submesh",
            "adaptive_mesh",
            "universe",
            "airbox",
            "configure",
            "size_field",
            "optimize",
            "refine",
            "smooth",
            "swept",
            "thin_film",
            "quality",
            "algorithm",
            "FDM",
            "FEM",
            "FDMGrid",
            "FDMDemag",
            "FemLinearSolverPolicy",
            "DiscretizationHints",
        ),
        "mesh_workflow",
    ),
    (
        (
            "save",
            "save_response",
            "clear_outputs",
            "snapshot",
            "tableautosave",
            "tableadd",
            "storage",
            "SaveField",
            "SaveScalar",
            "SaveSpectrum",
            "SaveMode",
            "SaveDispersion",
            "SaveResponse",
            "SaveEigenDiagnostics",
            "Snapshot",
            "OutputStorage",
            "TableAutosave",
            "StageAutosave",
            "FieldAutosave",
            "PlanarMonitor",
            "PlanarFrame",
            "PlanarExtent",
            "MonitorTarget",
            "PlaneSample",
            "SlabAverage",
            "DepthProjection",
            "SurfaceProjection",
            "SurfaceBoundary",
            "FrozenSpins",
            "freeze_spins",
        ),
        "outputs_monitors",
    ),
    (
        (
            "add_stage",
            "add_relax",
            "add_run",
            "add_minimize",
            "add_eigenmodes",
            "add_frequency_response",
            "add_hysteresis",
            "add_save_state",
            "add_load_state",
            "set_transport_current",
            "set_spin_torque_enabled",
            "add_field_drive",
            "update_field_drive",
            "remove_field_drive",
            "fft_response",
            "change_device",
            "run",
            "run_while",
            "RunWhile",
            "relax",
            "minimize",
            "eigenmodes",
            "frequency_response",
            "dispersion_validation",
            "k0_kittel_validation",
            "TimeEvolution",
            "Relaxation",
            "Eigenmodes",
            "FrequencyResponse",
            "Hysteresis",
            "FieldOnly",
            "AntennaFieldSolve",
            "KPath",
            "KPoint",
            "BiasFieldSweep",
            "ModeTracking",
            "LLG",
            "AdaptiveTimestep",
            "FieldRefreshPolicy",
            "Problem",
        ),
        "stages",
    ),
)

_CORE_MODEL_TARGETS: tuple[tuple[str, str], ...] = (
    # Geometry
    ("fullmag/model/geometry.py", "Box"),
    ("fullmag/model/geometry.py", "Cylinder"),
    ("fullmag/model/geometry.py", "Sphere"),
    ("fullmag/model/geometry.py", "Cone"),
    ("fullmag/model/geometry.py", "Torus"),
    ("fullmag/model/geometry.py", "Ellipse"),
    ("fullmag/model/geometry.py", "Ellipsoid"),
    ("fullmag/model/geometry.py", "PolygonPrism"),
    ("fullmag/model/geometry.py", "SinWaveguide"),
    ("fullmag/model/geometry.py", "ArchWaveguide"),
    ("fullmag/model/geometry.py", "ImportedGeometry"),
    ("fullmag/model/geometry.py", "Array3D"),
    ("fullmag/model/geometry.py", "ArrayAxisSpec"),
    ("fullmag/model/geometry.py", "Union"),
    ("fullmag/model/geometry.py", "Difference"),
    ("fullmag/model/geometry.py", "Intersection"),
    ("fullmag/model/geometry.py", "Xor"),
    ("fullmag/model/geometry.py", "Translate"),
    ("fullmag/model/geometry.py", "Transform"),
    # Structure & materials
    ("fullmag/model/structure.py", "Material"),
    ("fullmag/model/structure.py", "Ferromagnet"),
    ("fullmag/model/structure.py", "MaterialParameterField"),
    ("fullmag/model/structure.py", "ObjectRegion"),
    # Energy & waveforms
    ("fullmag/model/energy.py", "Exchange"),
    ("fullmag/model/energy.py", "Demag"),
    ("fullmag/model/energy.py", "InterfacialDMI"),
    ("fullmag/model/energy.py", "RotatedInterfacialDMI"),
    ("fullmag/model/energy.py", "BulkDMI"),
    ("fullmag/model/energy.py", "Zeeman"),
    ("fullmag/model/energy.py", "UniaxialAnisotropy"),
    ("fullmag/model/energy.py", "CubicAnisotropy"),
    ("fullmag/model/energy.py", "ThermalNoise"),
    ("fullmag/model/energy.py", "Constant"),
    ("fullmag/model/energy.py", "Sinusoidal"),
    ("fullmag/model/energy.py", "Pulse"),
    ("fullmag/model/energy.py", "SincPulse"),
    ("fullmag/model/energy.py", "PiecewiseLinear"),
    ("fullmag/model/energy.py", "OerstedCylinder"),
    ("fullmag/model/energy.py", "OerstedField"),
    # Study & stages
    ("fullmag/model/study.py", "TimeEvolution"),
    ("fullmag/model/study.py", "Relaxation"),
    ("fullmag/model/study.py", "Eigenmodes"),
    ("fullmag/model/study.py", "FrequencyResponse"),
    ("fullmag/model/study.py", "Hysteresis"),
    ("fullmag/model/study.py", "FieldOnly"),
    ("fullmag/model/study.py", "AntennaFieldSolve"),
    ("fullmag/model/study.py", "TableAutosave"),
    ("fullmag/model/study.py", "StageAutosave"),
    ("fullmag/model/study.py", "FieldAutosave"),
    ("fullmag/model/study.py", "FloquetBC"),
    ("fullmag/model/study.py", "PeriodicBC"),
    ("fullmag/model/study.py", "FiniteKResponseAnalysis"),
    # Dynamics & discretization & problem
    ("fullmag/model/dynamics.py", "LLG"),
    ("fullmag/model/dynamics.py", "AdaptiveTimestep"),
    ("fullmag/model/dynamics.py", "FieldRefreshPolicy"),
    ("fullmag/model/discretization.py", "FDM"),
    ("fullmag/model/discretization.py", "FEM"),
    ("fullmag/model/discretization.py", "FDMGrid"),
    ("fullmag/model/discretization.py", "FDMDemag"),
    ("fullmag/model/discretization.py", "FemLinearSolverPolicy"),
    ("fullmag/model/discretization.py", "DiscretizationHints"),
    ("fullmag/model/problem.py", "Problem"),
    ("fullmag/model/problem.py", "FdmPbc"),
    ("fullmag/model/problem.py", "ParallelExecutionPolicy"),
    ("fullmag/model/execution_profile.py", "ExecutionProfile"),
    ("fullmag/model/execution_profile.py", "ExecutionRequestLayer"),
    ("fullmag/model/compute_resources.py", "ComputeResources"),
    ("fullmag/model/output_storage.py", "OutputStorage"),
    # Outputs & monitors & constraints
    ("fullmag/model/outputs.py", "SaveField"),
    ("fullmag/model/outputs.py", "SaveScalar"),
    ("fullmag/model/outputs.py", "SaveSpectrum"),
    ("fullmag/model/outputs.py", "SaveMode"),
    ("fullmag/model/outputs.py", "SaveDispersion"),
    ("fullmag/model/outputs.py", "SaveResponse"),
    ("fullmag/model/outputs.py", "SaveEigenDiagnostics"),
    ("fullmag/model/outputs.py", "Snapshot"),
    ("fullmag/model/planar_monitor.py", "PlanarMonitor"),
    ("fullmag/model/planar_monitor.py", "PlanarFrame"),
    ("fullmag/model/planar_monitor.py", "PlanarExtent"),
    ("fullmag/model/planar_monitor.py", "MonitorTarget"),
    ("fullmag/model/planar_monitor.py", "PlaneSample"),
    ("fullmag/model/planar_monitor.py", "SlabAverage"),
    ("fullmag/model/planar_monitor.py", "DepthProjection"),
    ("fullmag/model/planar_monitor.py", "SurfaceProjection"),
    ("fullmag/model/planar_monitor.py", "SurfaceBoundary"),
    ("fullmag/model/constraints.py", "FrozenSpins"),
    ("fullmag/model/absorbing_boundary.py", "SpatialAbsorbingLayer"),
    ("fullmag/model/absorbing_boundary.py", "AbsorbingBoundaryLayer"),
    ("fullmag/model/absorbing_boundary.py", "AbsorbingBoundaryLayers"),
    # Eigen helpers
    ("fullmag/model/eigen.py", "KPath"),
    ("fullmag/model/eigen.py", "KPoint"),
    ("fullmag/model/eigen.py", "BiasFieldSweep"),
    ("fullmag/model/eigen.py", "ModeTracking"),
    # Mechanics
    ("fullmag/model/mechanics.py", "Elasticity"),
    ("fullmag/model/mechanics.py", "MagnetoelasticCoupling"),
    ("fullmag/model/mechanics.py", "MechanicalBoundaryCondition"),
    ("fullmag/model/mechanics.py", "EquilibriumMechanicalState"),
    # Transport & spin torque
    ("fullmag/model/spin_transport.py", "SpinDriftDiffusion"),
    ("fullmag/model/current_transport.py", "CurrentTransport"),
    ("fullmag/model/spin_torque.py", "SlonczewskiSTT"),
    ("fullmag/model/spin_torque.py", "ZhangLiSTT"),
    ("fullmag/model/spin_torque.py", "SpinOrbitTorque"),
    ("fullmag/model/spin_torque.py", "PrescribedSpinOrbitTorque"),
    ("fullmag/model/spin_torque.py", "InterfaceCppSTT"),
    ("fullmag/model/spin_torque.py", "DriftDiffusionSpinTorque"),
    # Antennas & field drives
    ("fullmag/model/antenna.py", "RegionalFieldDrive"),
    ("fullmag/model/antenna.py", "CPWAntenna"),
    ("fullmag/model/antenna.py", "MicrostripAntenna"),
    ("fullmag/model/antenna.py", "AntennaFieldSource"),
    ("fullmag/model/antenna.py", "AntennaPortMode"),
    ("fullmag/model/antenna.py", "AntennaFieldSolveStage"),
    ("fullmag/model/antenna.py", "AntennaTargetProjection"),
    ("fullmag/model/antenna.py", "SolvedAntennaDrive"),
    ("fullmag/model/antenna.py", "AntennaSpectrumRequest"),
    ("fullmag/model/antenna.py", "SpinWaveExcitationAnalysis"),
    ("fullmag/model/mask_field_drive.py", "MaskAntenna"),
)


def _infer_domain(name: str, owner: str | None = None) -> str:
    if owner in {"StudyCouplingsHandle"}:
        return "couplings_boundaries"
    if owner in {"StudyAcousticDriveRegistry"}:
        return "mechanics"
    if owner in {"GeometryMeshHandle", "StudyMeshHandle", "StudyUniverseHandle", "StudyAirboxHandle"}:
        return "mesh_workflow"
    if owner in {"StudyStagesBuilder", "RelaxStageBuilder", "RunStageBuilder"}:
        return "stages"
    if owner in {"ObjectRegion"}:
        return "outputs_monitors" if name == "freeze_spins" else "geometry_materials"
    for prefixes, domain in _DOMAIN_BY_METHOD_PREFIX:
        if name in prefixes or any(name.startswith(p) for p in prefixes if len(p) > 4):
            return domain
    return "runtime_solver"


def _first_summary_line(doc: str | None) -> str:
    if not doc:
        return ""
    for line in doc.strip().splitlines():
        stripped = line.strip()
        if stripped:
            return stripped
    return ""


def _normalize_si_unit(raw: object) -> str | None:
    if not isinstance(raw, str):
        return None
    text = raw.strip()
    if not text or text in {"—", "-", "N/A", "n/a", "none", "None", "text", "bool", "str", "enum"}:
        return None
    # Strip surrounding Markdown / LaTeX math delimiters
    if text.startswith("`") and text.endswith("`") and len(text) >= 2:
        text = text[1:-1].strip()
    if text.startswith("$") and text.endswith("$") and len(text) >= 2:
        text = text[1:-1].strip()
    # Unwrap \mathrm{...} and \text{...}
    text = re.sub(r"\\(?:mathrm|text|operatorname)\{([^{}]+)\}", r"\1", text)
    text = text.replace("\\cdot", "*").replace("\\,", " ").replace("\\;", " ").strip()
    text = re.sub(r"\s+", " ", text)
    # Normalize common fractions like \frac{A}{m}
    frac_match = re.fullmatch(r"\\frac\{([^{}]+)\}\{([^{}]+)\}", text)
    if frac_match:
        text = f"{frac_match.group(1)}/{frac_match.group(2)}"
    text = text.replace("{", "").replace("}", "").strip()
    if text.lower() in {"dimensionless", "unitless"}:
        return "1"
    if not text or text in {"—", "-"}:
        return None
    return text


def _safe_json_literal(node: ast.AST | None) -> tuple[bool, object]:
    """Return ``(is_json_value, value)`` when an AST default is a pure JSON literal."""
    if node is None:
        return (False, None)
    try:
        val = ast.literal_eval(node)
    except Exception:
        return (False, None)
    if isinstance(val, (bool, int, float, str)) or val is None:
        return (True, val)
    if isinstance(val, (tuple, list)):
        converted = []
        for item in val:
            if isinstance(item, (bool, int, float, str)) or item is None:
                converted.append(item)
            else:
                return (False, None)
        return (True, converted)
    return (False, None)


def _extract_literal_values(
    node: ast.AST | None,
    literal_aliases: dict[str, list[object]],
) -> list[object]:
    """Extract literal choice values from ``Literal[...]`` or union containing ``Literal[...]``."""
    if node is None:
        return []
    if isinstance(node, ast.Name) and node.id in literal_aliases:
        return list(literal_aliases[node.id])
    if isinstance(node, ast.Subscript):
        base = node.value
        base_name = base.id if isinstance(base, ast.Name) else (
            base.attr if isinstance(base, ast.Attribute) else ""
        )
        if base_name == "Literal":
            slc = node.slice
            items = list(slc.elts) if isinstance(slc, ast.Tuple) else [slc]
            out: list[object] = []
            for item in items:
                ok, val = _safe_json_literal(item)
                if ok and val is not None and val not in out:
                    out.append(val)
            return out
        if base_name == "Annotated" and isinstance(node.slice, ast.Tuple) and node.slice.elts:
            return _extract_literal_values(node.slice.elts[0], literal_aliases)
        if base_name in {"Optional", "Union"}:
            slc = node.slice
            elts = list(slc.elts) if isinstance(slc, ast.Tuple) else [slc]
            merged: list[object] = []
            for elt in elts:
                for v in _extract_literal_values(elt, literal_aliases):
                    if v not in merged:
                        merged.append(v)
            return merged
    if isinstance(node, ast.BinOp) and isinstance(node.op, ast.BitOr):
        merged = _extract_literal_values(node.left, literal_aliases)
        for v in _extract_literal_values(node.right, literal_aliases):
            if v not in merged:
                merged.append(v)
        return merged
    return []


def _extract_param_meta(
    annotation: ast.AST | None,
) -> tuple[ast.AST | None, dict[str, object]]:
    """Unwrap PEP 593 ``Annotated[T, ParamMeta(...)]`` into ``(inner_ast, meta_dict)``."""
    if annotation is None:
        return (None, {})
    if isinstance(annotation, ast.Subscript):
        base = annotation.value
        base_name = base.id if isinstance(base, ast.Name) else (
            base.attr if isinstance(base, ast.Attribute) else ""
        )
        if base_name == "Annotated" and isinstance(annotation.slice, ast.Tuple) and len(annotation.slice.elts) >= 2:
            inner = annotation.slice.elts[0]
            meta: dict[str, object] = {}
            for extra in annotation.slice.elts[1:]:
                if isinstance(extra, ast.Call):
                    callee = extra.func.id if isinstance(extra.func, ast.Name) else (
                        extra.func.attr if isinstance(extra.func, ast.Attribute) else ""
                    )
                    if callee == "ParamMeta":
                        for kw in extra.keywords:
                            if kw.arg is None:
                                continue
                            ok, val = _safe_json_literal(kw.value)
                            if ok:
                                meta[kw.arg] = val
            return (inner, meta)
    return (annotation, {})


def _extract_enums_and_literal_aliases(
    src_root: Path,
) -> tuple[dict[str, dict[str, object]], dict[str, list[object]]]:
    """Scan all ``SUPPORTED_*``, promoted visualization sets, ``Enum`` classes, and ``Literal`` aliases."""
    enums: dict[str, dict[str, object]] = {}
    literal_aliases: dict[str, list[object]] = {}

    promoted_world_constants = {
        "VISUALIZATION_MODE",
        "SURFACE_COLOR_SOURCE",
        "GEOMETRY_SCOPE",
        "VECTOR_DOMAIN",
        "VECTOR_COLOR_MODE",
        "FIELD_COMPONENT",
    }

    for py_path in sorted((src_root / "fullmag").rglob("*.py")):
        try:
            tree = ast.parse(py_path.read_text(encoding="utf-8"))
        except SyntaxError:
            continue
        rel_mod = py_path.relative_to(src_root).as_posix()

        # Pass 1: collect literal aliases and scalar-sequence SUPPORTED_* / promoted sets
        local_sets: dict[str, list[object]] = {}
        for node in tree.body:
            if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name):
                name = node.targets[0].id
                # Check Literal[...] type alias
                lit_vals = _extract_literal_values(node.value, literal_aliases)
                if lit_vals:
                    literal_aliases[name] = lit_vals
                    continue
                if not (name.startswith("SUPPORTED_") or name in promoted_world_constants):
                    continue
                values = _eval_choice_collection(node.value, local_sets)
                if values:
                    local_sets[name] = values
                    enums[name] = {
                        "id": name,
                        "values": values,
                        "description": f"Promoted choices from {rel_mod}:{node.lineno}",
                    }
            elif isinstance(node, ast.ClassDef) and not node.name.startswith("_"):
                # Capture public Enum subclasses (e.g. BackendTarget, ExecutionMode, ExecutionPrecision)
                base_names = {
                    (b.id if isinstance(b, ast.Name) else (b.attr if isinstance(b, ast.Attribute) else ""))
                    for b in node.bases
                }
                if "Enum" in base_names or "StrEnum" in base_names:
                    vals: list[object] = []
                    for item in node.body:
                        if isinstance(item, ast.Assign) and len(item.targets) == 1 and isinstance(item.targets[0], ast.Name):
                            if item.targets[0].id.startswith("_"):
                                continue
                            ok, v = _safe_json_literal(item.value)
                            if ok and isinstance(v, (str, int)) and v not in vals:
                                vals.append(v)
                    if vals:
                        enums[node.name] = {
                            "id": node.name,
                            "values": vals,
                            "description": _first_summary_line(ast.get_docstring(node))
                            or f"Enum choices from {rel_mod}:{node.lineno}",
                        }

    # Ensure well-known runtime choice sets exist explicitly
    for key, vals, desc in (
        ("ExecutionDevice", ["auto", "cpu", "gpu"], "Requested execution device target."),
        ("BoundaryCorrection", ["none", "volume", "full"], "FDM boundary correction mode."),
        (
            "DemagRealization",
            ["auto", "fft", "exact", "fmm", "hmatrix", "treecode", "fem_open", "fem_periodic"],
            "Demagnetization operator realization.",
        ),
        (
            "FemBbPreconditioner",
            ["auto", "none", "jacobi", "amg"],
            "FEM Barzilai-Borwein preconditioner policy.",
        ),
    ):
        enums.setdefault(key, {"id": key, "values": vals, "description": desc})

    return enums, literal_aliases


def _eval_choice_collection(node: ast.AST, local_sets: dict[str, list[object]]) -> list[object]:
    """Evaluate constant set/tuple/list/frozenset/dict-keys/union AST expressions to sorted choices."""
    if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id in {"frozenset", "set", "tuple", "list"}:
        if node.args:
            return _eval_choice_collection(node.args[0], local_sets)
        return []
    if isinstance(node, ast.BinOp) and isinstance(node.op, ast.BitOr):
        left = _eval_choice_collection(node.left, local_sets)
        right = _eval_choice_collection(node.right, local_sets)
        merged = list(left)
        for v in right:
            if v not in merged:
                merged.append(v)
        return merged
    if isinstance(node, ast.Name) and node.id in local_sets:
        return list(local_sets[node.id])
    if isinstance(node, (ast.Set, ast.Tuple, ast.List)):
        out: list[object] = []
        for elt in node.elts:
            ok, val = _safe_json_literal(elt)
            if ok and isinstance(val, (str, int)) and val not in out:
                out.append(val)
        return sorted(out, key=lambda v: str(v)) if isinstance(node, ast.Set) else out
    if isinstance(node, ast.Dict):
        out = []
        for k in node.keys:
            ok, val = _safe_json_literal(k)
            if ok and isinstance(val, (str, int)) and val not in out:
                out.append(val)
        return sorted(out, key=lambda v: str(v))
    return []


def _load_source_map_index(
    repo_root: Path,
) -> tuple[
    dict[tuple[str, str], dict[str, object]],
    dict[str, dict[str, object]],
    dict[str, str],
]:
    """Load all ``public_docs/site/python-api/**/*.source-map.json`` files.

    Returns:
        - ``by_owner_param[(owner_symbol, param_name)] -> param_meta``
        - ``by_param_only[param_name] -> param_meta`` (only when unique across docs)
        - ``doc_path_by_owner[owner_symbol] -> relative_md_path``
    """
    docs_root = repo_root / "public_docs" / "site" / "python-api"
    by_owner_param: dict[tuple[str, str], dict[str, object]] = {}
    by_param_candidates: dict[str, list[dict[str, object]]] = {}
    doc_path_by_owner: dict[str, str] = {}

    if not docs_root.is_dir():
        return by_owner_param, {}, doc_path_by_owner

    for map_path in sorted(docs_root.rglob("*.source-map.json")):
        try:
            manifest = json.loads(map_path.read_text(encoding="utf-8"))
        except Exception:
            continue
        doc_rel = map_path.with_suffix("").with_suffix(".md").relative_to(repo_root / "public_docs" / "site").as_posix()
        public_api = manifest.get("public_api")
        if not isinstance(public_api, dict):
            continue
        owner_field = str(public_api.get("owner") or "").strip()
        if owner_field:
            # Extract class/function symbol names from owner declarations like `Box`, `fm.solver`, `StudyBuilder.solver`
            for token in re.findall(r"[A-Za-z_][A-Za-z0-9_.]*", owner_field):
                doc_path_by_owner.setdefault(token, doc_rel)
                leaf = token.rsplit(".", 1)[-1]
                doc_path_by_owner.setdefault(leaf, doc_rel)

        for raw_param in public_api.get("parameters") or []:
            if not isinstance(raw_param, dict):
                continue
            py_name = str(raw_param.get("python") or "").strip()
            if not py_name:
                continue
            entry: dict[str, object] = {
                "unit": _normalize_si_unit(raw_param.get("si_unit")),
                "meaning": str(raw_param.get("meaning") or "").strip() or None,
                "validation": str(raw_param.get("validation") or "").strip() or None,
                "problem_ir": str(raw_param.get("problem_ir") or "").strip() or None,
                "doc_path": doc_rel,
            }
            if "." in py_name:
                owner_part, param_part = py_name.rsplit(".", 1)
                owner_clean = owner_part.removeprefix("fm.")
                by_owner_param[(owner_clean, param_part)] = entry
                by_owner_param[(owner_clean.rsplit(".", 1)[-1], param_part)] = entry
                doc_path_by_owner.setdefault(owner_clean, doc_rel)
                doc_path_by_owner.setdefault(owner_clean.rsplit(".", 1)[-1], doc_rel)
                by_param_candidates.setdefault(param_part, []).append(entry)
            else:
                if owner_field:
                    for token in re.findall(r"[A-Za-z_][A-Za-z0-9_.]*", owner_field):
                        by_owner_param[(token.removeprefix("fm."), py_name)] = entry
                        by_owner_param[(token.rsplit(".", 1)[-1], py_name)] = entry
                by_param_candidates.setdefault(py_name, []).append(entry)

    by_param_only: dict[str, dict[str, object]] = {}
    for pname, entries in by_param_candidates.items():
        # Prefer first entry with an explicit SI unit if all non-None units agree
        units = {e["unit"] for e in entries if e.get("unit")}
        if len(units) == 1:
            unit_entry = next(e for e in entries if e.get("unit"))
            by_param_only[pname] = unit_entry
        elif len(entries) == 1:
            by_param_only[pname] = entries[0]

    return by_owner_param, by_param_only, doc_path_by_owner


def _params_from_fn_ast(
    fn_node: ast.FunctionDef,
    *,
    owner_candidates: tuple[str, ...],
    literal_aliases: dict[str, list[object]],
    enums: dict[str, dict[str, object]],
    source_map_by_owner: dict[tuple[str, str], dict[str, object]],
    source_map_by_param: dict[str, dict[str, object]],
    skip_first: bool,
) -> list[dict[str, object]]:
    args = fn_node.args
    pos_args = list(args.posonlyargs) + list(args.args)
    if skip_first and pos_args and pos_args[0].arg in {"self", "cls"}:
        pos_args = pos_args[1:]
    pos_only_count = len(args.posonlyargs) - (1 if skip_first and args.posonlyargs and args.posonlyargs[0].arg in {"self", "cls"} else 0)
    pos_defaults_offset = len(pos_args) - len(args.defaults)

    params: list[dict[str, object]] = []

    def _build_one(
        arg: ast.arg,
        kind: str,
        default_node: ast.AST | None,
    ) -> dict[str, object]:
        inner_ann, meta = _extract_param_meta(arg.annotation)
        ann_str = ast.unparse(inner_ann) if inner_ann is not None else None
        has_default = default_node is not None
        ok_default, default_val = _safe_json_literal(default_node)
        default_repr = ast.unparse(default_node) if default_node is not None else None

        spec: dict[str, object] = {
            "name": arg.arg,
            "kind": kind,
            "required": not has_default,
        }
        if ann_str:
            spec["annotation"] = ann_str
        if ok_default and default_val is not None:
            spec["default"] = default_val
        if default_repr is not None:
            spec["default_repr"] = default_repr

        # Cross-join source-map entry (owner-specific for full docs; bare param fallback for unambiguous SI units only)
        sm_entry: dict[str, object] | None = None
        for cand in owner_candidates:
            if (cand, arg.arg) in source_map_by_owner:
                sm_entry = source_map_by_owner[(cand, arg.arg)]
                break
        unit_fallback: object = None
        if sm_entry is None and arg.arg not in _AMBIGUOUS_SOURCE_MAP_PARAMS and arg.arg in source_map_by_param:
            unit_fallback = source_map_by_param[arg.arg].get("unit")

        unit = meta.get("unit") or (sm_entry.get("unit") if sm_entry else unit_fallback)
        if isinstance(unit, str) and unit:
            spec["unit"] = unit

        for mkey in ("min", "max", "control", "group", "alias_of", "choices_ref", "scene_field"):
            if meta.get(mkey) is not None:
                spec[mkey] = meta[mkey]
        if meta.get("exclusive_min") is True:
            spec["exclusive_min"] = True

        # Canonical alias hints when not explicitly set via ParamMeta
        if "alias_of" not in spec and arg.arg in _PARAM_ALIAS_HINTS:
            spec["alias_of"] = _PARAM_ALIAS_HINTS[arg.arg]

        # Extract Literal[...] choices from annotation or choices_ref or command-scoped hint
        choices = _extract_literal_values(inner_ann, literal_aliases)
        choices_ref = spec.get("choices_ref")
        if not choices_ref:
            hint_key = _resolve_scoped_enum_hint(owner_candidates, arg.arg)
            if hint_key is not None and hint_key in enums:
                choices_ref = hint_key
                spec["choices_ref"] = hint_key
        if not choices and isinstance(choices_ref, str) and choices_ref in enums:
            choices = list(enums[choices_ref]["values"])  # type: ignore[arg-type]
        if choices:
            spec["choices"] = choices

        if sm_entry:
            for skey in ("problem_ir", "meaning", "validation"):
                if sm_entry.get(skey):
                    spec[skey] = sm_entry[skey]
        return spec

    for idx, arg in enumerate(pos_args):
        kind = "positional_only" if idx < pos_only_count else "positional_or_keyword"
        default_node = args.defaults[idx - pos_defaults_offset] if idx >= pos_defaults_offset else None
        params.append(_build_one(arg, kind, default_node))

    for arg, default_node in zip(args.kwonlyargs, args.kw_defaults):
        params.append(_build_one(arg, "keyword_only", default_node))

    if args.vararg is not None:
        params.append(_build_one(args.vararg, "var_positional", None))
    if args.kwarg is not None:
        params.append(_build_one(args.kwarg, "var_keyword", None))

    return params


def _params_from_dataclass_ast(
    cls_node: ast.ClassDef,
    *,
    owner_candidates: tuple[str, ...],
    literal_aliases: dict[str, list[object]],
    enums: dict[str, dict[str, object]],
    source_map_by_owner: dict[tuple[str, str], dict[str, object]],
    source_map_by_param: dict[str, dict[str, object]],
) -> list[dict[str, object]]:
    params: list[dict[str, object]] = []
    for item in cls_node.body:
        if not isinstance(item, ast.AnnAssign) or not isinstance(item.target, ast.Name):
            continue
        if item.target.id.startswith("_"):
            continue
        if item.value is not None and "init=False" in ast.unparse(item.value):
            continue
        inner_ann, meta = _extract_param_meta(item.annotation)
        ann_str = ast.unparse(inner_ann) if inner_ann is not None else None
        has_default = item.value is not None
        ok_default, default_val = _safe_json_literal(item.value)
        default_repr = ast.unparse(item.value) if item.value is not None else None
        spec: dict[str, object] = {
            "name": item.target.id,
            "kind": "positional_or_keyword",
            "required": not has_default,
        }
        if ann_str:
            spec["annotation"] = ann_str
        if ok_default and default_val is not None:
            spec["default"] = default_val
        if default_repr is not None:
            spec["default_repr"] = default_repr
        sm_entry: dict[str, object] | None = None
        for cand in owner_candidates:
            if (cand, item.target.id) in source_map_by_owner:
                sm_entry = source_map_by_owner[(cand, item.target.id)]
                break
        unit_fallback: object = None
        if sm_entry is None and item.target.id not in _AMBIGUOUS_SOURCE_MAP_PARAMS and item.target.id in source_map_by_param:
            unit_fallback = source_map_by_param[item.target.id].get("unit")
        unit = meta.get("unit") or (sm_entry.get("unit") if sm_entry else unit_fallback)
        if isinstance(unit, str) and unit:
            spec["unit"] = unit
        for mkey in ("min", "max", "control", "group", "alias_of", "choices_ref", "scene_field"):
            if meta.get(mkey) is not None:
                spec[mkey] = meta[mkey]
        if meta.get("exclusive_min") is True:
            spec["exclusive_min"] = True
        choices = _extract_literal_values(inner_ann, literal_aliases)
        choices_ref = spec.get("choices_ref")
        if not choices_ref:
            hint_key = _resolve_scoped_enum_hint(owner_candidates, item.target.id)
            if hint_key is not None and hint_key in enums:
                choices_ref = hint_key
                spec["choices_ref"] = hint_key
        if not choices and isinstance(choices_ref, str) and choices_ref in enums:
            choices = list(enums[choices_ref]["values"])  # type: ignore[arg-type]
        if choices:
            spec["choices"] = choices
        if sm_entry:
            for skey in ("problem_ir", "meaning", "validation"):
                if sm_entry.get(skey):
                    spec[skey] = sm_entry[skey]
        params.append(spec)
    return params


def _canonical_param_groups() -> dict[str, list[dict[str, object]]]:
    """Declarative polymorphic parameter groups and mutually exclusive alias pairs."""
    return {
        "GeometryMeshHandle.configure": [
            {
                "id": "mesh.hmax_alias",
                "command": "GeometryMeshHandle.configure",
                "label": "Maximum element size alias",
                "mode": "alias_pair",
                "params": ["hmax", "maximum_element_size"],
                "description": "Use either hmax or maximum_element_size, never both.",
            },
            {
                "id": "mesh.hmin_alias",
                "command": "GeometryMeshHandle.configure",
                "label": "Minimum element size alias",
                "mode": "alias_pair",
                "params": ["hmin", "minimum_element_size"],
                "description": "Use either hmin or minimum_element_size, never both.",
            },
            {
                "id": "mesh.growth_rate_alias",
                "command": "GeometryMeshHandle.configure",
                "label": "Element growth rate alias",
                "mode": "alias_pair",
                "params": ["growth_rate", "maximum_element_growth_rate"],
                "description": "Use either growth_rate or maximum_element_growth_rate.",
            },
        ],
        "fm.Box": [
            {
                "id": "box.dimensions",
                "command": "fm.Box",
                "label": "Box dimensions",
                "mode": "one_of",
                "params": ["size_or_x", "y", "z", "size"],
                "description": "Accepts Box(lx, ly, lz), Box((lx, ly, lz)), or Box(size=(lx, ly, lz)).",
            }
        ],
        "fm.Demag": [
            {
                "id": "demag.realization",
                "command": "fm.Demag",
                "label": "Demagnetization solver realization",
                "mode": "one_of",
                "params": ["model", "variant", "realization"],
                "description": "Selects demagnetization approximation or realization strategy.",
            }
        ],
        "fm.b_ext": [
            {
                "id": "b_ext.representation",
                "command": "fm.b_ext",
                "label": "External field coordinates",
                "mode": "one_of",
                "params": ["magnitude", "by", "bz", "theta", "phi"],
                "description": "Cartesian (bx, by, bz) or spherical (magnitude, theta=..., phi=...).",
            }
        ],
        "fm.relax": [
            {
                "id": "relax.tolerance_alias",
                "command": "fm.relax",
                "label": "Torque tolerance unit alias",
                "mode": "alias_pair",
                "params": ["tolA", "tolT"],
                "description": "Torque tolerance in A/m (tolA) vs Tesla (tolT); mutually exclusive.",
            },
            {
                "id": "relax.tolerance_controls",
                "command": "fm.relax",
                "label": "Relaxation stopping controls",
                "mode": "one_of",
                "params": ["tol", "tolA", "tolT", "energy_tolerance", "stop"],
                "description": "Stopping tolerance threshold or structured RelaxStop policy.",
            },
        ],
        "fm.solver": [
            {
                "id": "solver.timestep_mode",
                "command": "fm.solver",
                "label": "Timestepping mode",
                "mode": "one_of",
                "params": [
                    "fix_dt",
                    "dt",
                    "dt_initial",
                    "dt_min",
                    "dt_max",
                    "max_err",
                    "max_error",
                    "adaptive_timestep",
                ],
                "description": "Fixed timestep (fix_dt/dt) vs adaptive controls (max_err/dt_initial) vs AdaptiveTimestep policy.",
            },
            {
                "id": "solver.dt_alias",
                "command": "fm.solver",
                "label": "Fixed timestep alias",
                "mode": "alias_pair",
                "params": ["dt", "fix_dt"],
                "description": "Deprecated dt aliases fix_dt; mutually exclusive.",
            },
            {
                "id": "solver.max_err_alias",
                "command": "fm.solver",
                "label": "Error tolerance alias",
                "mode": "alias_pair",
                "params": ["max_error", "max_err"],
                "description": "Deprecated max_error aliases max_err; mutually exclusive.",
            },
            {
                "id": "solver.gyromagnetic",
                "command": "fm.solver",
                "label": "Gyromagnetic ratio specification",
                "mode": "one_of",
                "params": ["gamma", "g"],
                "description": "Specify either gamma in m/(A*s) or dimensionless g-factor.",
            },
        ],
        "study.b_ext": [
            {
                "id": "b_ext.representation",
                "command": "study.b_ext",
                "label": "External field coordinates",
                "mode": "one_of",
                "params": ["magnitude", "by", "bz", "theta", "phi"],
                "description": "Cartesian (bx, by, bz) or spherical (magnitude, theta=..., phi=...).",
            }
        ],
        "study.demag": [
            {
                "id": "demag.realization",
                "command": "study.demag",
                "label": "Demagnetization solver realization",
                "mode": "one_of",
                "params": ["model", "variant", "realization"],
                "description": "Selects demagnetization approximation or realization strategy.",
            }
        ],
        "study.solver": [
            {
                "id": "solver.timestep_mode",
                "command": "study.solver",
                "label": "Timestepping mode",
                "mode": "one_of",
                "params": [
                    "fix_dt",
                    "dt",
                    "dt_initial",
                    "dt_min",
                    "dt_max",
                    "max_err",
                    "max_error",
                    "adaptive_timestep",
                ],
                "description": "Fixed timestep (fix_dt/dt) vs adaptive controls (max_err/dt_initial) vs AdaptiveTimestep policy.",
            },
            {
                "id": "solver.dt_alias",
                "command": "study.solver",
                "label": "Fixed timestep alias",
                "mode": "alias_pair",
                "params": ["dt", "fix_dt"],
                "description": "Deprecated dt aliases fix_dt; mutually exclusive.",
            },
            {
                "id": "solver.max_err_alias",
                "command": "study.solver",
                "label": "Error tolerance alias",
                "mode": "alias_pair",
                "params": ["max_error", "max_err"],
                "description": "Deprecated max_error aliases max_err; mutually exclusive.",
            },
            {
                "id": "solver.gyromagnetic",
                "command": "study.solver",
                "label": "Gyromagnetic ratio specification",
                "mode": "one_of",
                "params": ["gamma", "g"],
                "description": "Specify either gamma in m/(A*s) or dimensionless g-factor.",
            },
        ],
        "study.stages.add_relax": [
            {
                "id": "add_relax.tolerance_alias",
                "command": "study.stages.add_relax",
                "label": "Torque tolerance unit alias",
                "mode": "alias_pair",
                "params": ["tolA", "tolT"],
                "description": "Torque tolerance in A/m (tolA) vs Tesla (tolT); mutually exclusive.",
            },
            {
                "id": "add_relax.tolerance_controls",
                "command": "study.stages.add_relax",
                "label": "Relaxation stopping controls",
                "mode": "one_of",
                "params": ["tol", "tolA", "tolT", "energy_tolerance", "stop"],
                "description": "Stopping tolerance threshold or structured RelaxStop policy.",
            },
            {
                "id": "add_relax.timestep_mode",
                "command": "study.stages.add_relax",
                "label": "Relaxation timestepping controls",
                "mode": "one_of",
                "params": ["dt", "dt_initial", "dt_min", "dt_max", "max_err", "max_error", "adaptive_timestep"],
                "description": "Fixed/auto dt vs adaptive error controls or explicit AdaptiveTimestep.",
            },
        ],
    }


def _canonical_attributes(
    source_map_by_owner: dict[tuple[str, str], dict[str, object]],
) -> dict[str, dict[str, object]]:
    """Build mutable handle attributes catalog aligned with ``MagnetHandle``, ``ObjectRegion``, and ``SolidHandle``."""
    magnet_attrs: tuple[tuple[str, str, str | None, float | None, bool, str, str, str], ...] = (
        ("Ms", "float", "A/m", 0.0, False, "scientific_number", "material.Ms", "Saturation magnetization in A/m."),
        ("Aex", "float", "J/m", 0.0, False, "scientific_number", "material.Aex", "Exchange stiffness constant in J/m."),
        ("alpha", "float | MaterialParameterField", "1", 0.0, False, "number", "material.alpha", "Gilbert damping constant (dimensionless)."),
        ("Dind", "float", "J/m^2", None, False, "scientific_number", "material.Dind", "Interfacial Dzyaloshinskii-Moriya interaction constant in J/m^2."),
        ("Dbulk", "float", "J/m^2", None, False, "scientific_number", "material.Dbulk", "Bulk Dzyaloshinskii-Moriya interaction constant in J/m^2."),
        ("dind", "float", "J/m^2", None, False, "scientific_number", "material.Dind", "Alias for interfacial DMI constant Dind in J/m^2."),
        ("dbulk", "float", "J/m^2", None, False, "scientific_number", "material.Dbulk", "Alias for bulk DMI constant Dbulk in J/m^2."),
        ("dmi_interface_normal", "tuple[float, float, float]", "1", None, False, "vec3", "material.dmi_interface_normal", "Unit interface normal vector for interfacial DMI."),
        ("Ku1", "float", "J/m^3", None, False, "scientific_number", "material.Ku1", "First-order uniaxial magnetocrystalline anisotropy constant in J/m^3."),
        ("Ku2", "float", "J/m^3", None, False, "scientific_number", "material.Ku2", "Second-order uniaxial magnetocrystalline anisotropy constant in J/m^3."),
        ("anisU", "tuple[float, float, float]", "1", None, False, "vec3", "material.anisU", "Uniaxial anisotropy easy-axis direction vector."),
        ("Kc1", "float", "J/m^3", None, False, "scientific_number", "material.Kc1", "First-order cubic anisotropy constant in J/m^3."),
        ("Kc2", "float", "J/m^3", None, False, "scientific_number", "material.Kc2", "Second-order cubic anisotropy constant in J/m^3."),
        ("Kc3", "float", "J/m^3", None, False, "scientific_number", "material.Kc3", "Third-order cubic anisotropy constant in J/m^3."),
        ("anisC1", "tuple[float, float, float]", "1", None, False, "vec3", "material.anisC1", "First cubic crystallographic axis vector."),
        ("anisC2", "tuple[float, float, float]", "1", None, False, "vec3", "material.anisC2", "Second cubic crystallographic axis vector."),
        ("m", "InitialMagnetization", "1", None, False, "magnetization", "magnetization", "Initial or reassigned reduced magnetization texture on this body."),
        ("material", "Material", None, None, False, "material_ref", "material_ref", "Complete Material parameter preset assigned to this body."),
        ("elasticity", "Elasticity | None", None, None, False, "object", "elasticity", "Linear elasticity constitutive module attached to this body."),
        ("magnetoelastic", "MagnetoelasticCoupling | None", None, None, False, "object", "magnetoelastic", "Magnetoelastic coupling module attached to this magnetic body."),
    )

    attrs: dict[str, dict[str, object]] = {}
    for name, ann, unit, min_v, ex_min, control, scene_field, summary in magnet_attrs:
        sm = source_map_by_owner.get(("Material", name)) or source_map_by_owner.get(("Ferromagnet", name))
        resolved_unit = unit or (sm.get("unit") if sm else None)
        resolved_summary = str(sm.get("meaning")).strip() if sm and sm.get("meaning") else summary
        entry: dict[str, object] = {
            "id": f"MagnetHandle.{name}",
            "name": name,
            "owner": "MagnetHandle",
            "domain": "mechanics" if name in {"elasticity", "magnetoelastic"} else "geometry_materials",
            "annotation": ann,
            "control": control,
            "scene_field": scene_field,
            "summary": resolved_summary,
        }
        if resolved_unit:
            entry["unit"] = resolved_unit
        if min_v is not None:
            entry["min"] = min_v
        if ex_min:
            entry["exclusive_min"] = True
        attrs[entry["id"]] = entry

        if name in {"Ms", "Aex", "alpha", "Dind", "Dbulk", "Ku1", "Ku2", "anisU", "Kc1", "Kc2", "Kc3", "anisC1", "anisC2"}:
            reg_entry = dict(entry)
            reg_entry["id"] = f"ObjectRegionMaterialProxy.{name}"
            reg_entry["owner"] = "ObjectRegionMaterialProxy"
            attrs[reg_entry["id"]] = reg_entry

    attrs["SolidHandle.elasticity"] = {
        "id": "SolidHandle.elasticity",
        "name": "elasticity",
        "owner": "SolidHandle",
        "domain": "mechanics",
        "annotation": "Elasticity | None",
        "control": "object",
        "scene_field": "elasticity",
        "summary": "Linear elasticity constitutive module attached to this non-magnetic solid.",
    }
    attrs["ObjectRegion.texture"] = {
        "id": "ObjectRegion.texture",
        "name": "texture",
        "owner": "ObjectRegion",
        "domain": "geometry_materials",
        "annotation": "InitialMagnetization | None",
        "unit": "1",
        "control": "magnetization",
        "scene_field": "regions.texture_override",
        "summary": "Region-scoped initial magnetization texture override.",
    }
    return attrs


def build_dsl_schema_v1(repo_root: Path | None = None) -> dict[str, object]:
    """Build the canonical, deterministic ``dsl_schema.v1`` catalog."""
    root = Path(repo_root).resolve() if repo_root is not None else _REPO_ROOT_DEFAULT
    src_root = root / "packages" / "fullmag-py" / "src"

    enums, literal_aliases = _extract_enums_and_literal_aliases(src_root)
    source_map_by_owner, source_map_by_param, doc_path_by_owner = _load_source_map_index(root)
    param_groups = _canonical_param_groups()

    commands: dict[str, dict[str, object]] = {}

    def _register_command(
        *,
        cmd_id: str,
        name: str,
        owner: str,
        surface: list[str],
        summary: str,
        aliases: list[str],
        params: list[dict[str, object]],
        doc_path: str | None = None,
    ) -> None:
        domain = _infer_domain(name, owner)
        resolved_summary = summary.strip() or _FALLBACK_SUMMARIES.get(cmd_id) or (
            f"Configure or invoke {owner}.{name} in the Fullmag Python DSL."
        )
        entry: dict[str, object] = {
            "id": cmd_id,
            "name": name,
            "owner": owner,
            "domain": domain,
            "surface": surface,
            "summary": resolved_summary,
            "params": params,
        }
        if aliases:
            entry["aliases"] = sorted(set(aliases))
        if cmd_id in param_groups:
            entry["param_groups"] = [str(g["id"]) for g in param_groups[cmd_id]]
        if doc_path:
            entry["doc_path"] = doc_path
        commands[cmd_id] = entry

    # 1. Extract all classes & top-level flat functions from world.py
    world_path = src_root / "fullmag" / "world.py"
    world_tree = ast.parse(world_path.read_text(encoding="utf-8"))

    world_top_funcs: dict[str, ast.FunctionDef] = {
        node.name: node
        for node in world_tree.body
        if isinstance(node, ast.FunctionDef) and not node.name.startswith("_")
    }

    # Parse _STUDY_BUILDER_DOC_DELEGATES and _STUDY_STAGES_DOC_DELEGATES statically
    delegate_docs: dict[tuple[str, str], str] = {}
    for node in world_tree.body:
        if isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name):
            cls_owner = (
                "StudyBuilder"
                if node.target.id == "_STUDY_BUILDER_DOC_DELEGATES"
                else ("StudyStagesBuilder" if node.target.id == "_STUDY_STAGES_DOC_DELEGATES" else None)
            )
            if cls_owner and isinstance(node.value, ast.Tuple):
                for elt in node.value.elts:
                    if (
                        isinstance(elt, ast.Tuple)
                        and len(elt.elts) == 2
                        and isinstance(elt.elts[0], ast.Constant)
                        and isinstance(elt.elts[0].value, str)
                        and isinstance(elt.elts[1], ast.Name)
                    ):
                        src_fn = world_top_funcs.get(elt.elts[1].id)
                        if src_fn is not None:
                            doc_line = _first_summary_line(ast.get_docstring(src_fn))
                            if doc_line:
                                delegate_docs[(cls_owner, elt.elts[0].value)] = doc_line

    world_class_specs: dict[str, tuple[str, list[str], bool]] = {
        "StudyBuilder": ("study.", ["study", "build_fn"], False),
        "StudyStagesBuilder": ("study.stages.", ["study", "build_fn"], False),
        "StudyCouplingsHandle": ("study.couplings.", ["study", "build_fn"], False),
        "StudyMeshHandle": ("study.mesh.", ["study", "build_fn"], False),
        "StudyObjectsMeshHandle": ("study.objects.mesh.", ["study", "build_fn"], False),
        "StudyUniverseHandle": ("study.universe.", ["study", "build_fn"], True),
        "StudyAirboxHandle": ("study.airbox.", ["study", "build_fn"], True),
        "StudyAcousticDriveRegistry": ("study.acoustic_drives.", ["study", "build_fn"], False),
        "MagnetHandle": ("MagnetHandle.", ["study", "flat", "build_fn"], False),
        "GeometryMeshHandle": ("GeometryMeshHandle.", ["study", "flat", "build_fn"], False),
        "RelaxStageBuilder": ("RelaxStageBuilder.", ["study", "build_fn"], False),
        "RunStageBuilder": ("RunStageBuilder.", ["study", "build_fn"], False),
        "SolidHandle": ("SolidHandle.", ["study", "flat", "build_fn"], False),
    }

    for node in world_tree.body:
        if not isinstance(node, ast.ClassDef) or node.name not in world_class_specs:
            continue
        prefix, surface, include_call = world_class_specs[node.name]
        # Keep the last definition when a method name is overridden inside a class (e.g. StudyBuilder.save)
        methods_by_name: dict[str, ast.FunctionDef] = {}
        for item in node.body:
            if not isinstance(item, ast.FunctionDef):
                continue
            if item.name == "__call__" and include_call:
                methods_by_name["__call__"] = item
                continue
            if item.name.startswith("_"):
                continue
            is_prop = any(
                (isinstance(d, ast.Name) and d.id == "property")
                or (isinstance(d, ast.Attribute) and d.attr in {"setter", "deleter"})
                for d in item.decorator_list
            )
            if is_prop:
                continue
            methods_by_name[item.name] = item

        for mname, fn_node in methods_by_name.items():
            if mname == "__call__":
                cmd_id = prefix.rstrip(".")
                leaf_name = cmd_id.rsplit(".", 1)[-1]
                aliases = [f"{node.name}.__call__"]
            else:
                cmd_id = f"{prefix}{mname}"
                leaf_name = mname
                aliases = [f"{node.name}.{mname}"] if not cmd_id.startswith(f"{node.name}.") else []
                if node.name == "GeometryMeshHandle" and mname == "configure":
                    aliases.append("MagnetHandle.mesh")

            summary = (
                _first_summary_line(ast.get_docstring(fn_node))
                or delegate_docs.get((node.name, mname), "")
                or _FALLBACK_SUMMARIES.get(cmd_id, "")
            )
            params = _params_from_fn_ast(
                fn_node,
                owner_candidates=(cmd_id, f"{node.name}.{mname}", leaf_name),
                literal_aliases=literal_aliases,
                enums=enums,
                source_map_by_owner=source_map_by_owner,
                source_map_by_param=source_map_by_param,
                skip_first=True,
            )
            doc_path = (
                doc_path_by_owner.get(cmd_id)
                or doc_path_by_owner.get(f"{node.name}.{mname}")
                or doc_path_by_owner.get(leaf_name)
            )
            _register_command(
                cmd_id=cmd_id,
                name=leaf_name,
                owner=node.name,
                surface=surface,
                summary=summary,
                aliases=aliases,
                params=params,
                doc_path=doc_path,
            )

    # Parse fullmag/__init__.py exports so internal world.py helpers never leak into fm.*
    init_all_exports, init_bound_exports = _extract_fullmag_public_exports(
        src_root / "fullmag" / "__init__.py"
    )

    # Register public top-level flat functions from world.py (`fm.<fn>`) strictly in fullmag.__all__
    for fname, fn_node in sorted(world_top_funcs.items()):
        if fname not in init_all_exports:
            continue
        cmd_id = f"fm.{fname}"
        summary = (
            _first_summary_line(ast.get_docstring(fn_node))
            or _FALLBACK_SUMMARIES.get(f"study.{fname}", "")
        )
        params = _params_from_fn_ast(
            fn_node,
            owner_candidates=(f"fm.{fname}", fname, f"study.{fname}"),
            literal_aliases=literal_aliases,
            enums=enums,
            source_map_by_owner=source_map_by_owner,
            source_map_by_param=source_map_by_param,
            skip_first=False,
        )
        doc_path = doc_path_by_owner.get(f"fm.{fname}") or doc_path_by_owner.get(fname)
        _register_command(
            cmd_id=cmd_id,
            name=fname,
            owner="fullmag",
            surface=["flat", "study", "build_fn"] if fname == "study" else ["flat"],
            summary=summary,
            aliases=[fname],
            params=params,
            doc_path=doc_path,
        )

    # Register study.objects.mesh.defaults from _configure_object_mesh_defaults
    defaults_fn = next(
        (
            n
            for n in world_tree.body
            if isinstance(n, ast.FunctionDef) and n.name == "_configure_object_mesh_defaults"
        ),
        None,
    )
    if defaults_fn is not None:
        defaults_params = _params_from_fn_ast(
            defaults_fn,
            owner_candidates=("study.objects.mesh.defaults", "GeometryMeshHandle.configure", "object_mesh_defaults"),
            literal_aliases=literal_aliases,
            enums=enums,
            source_map_by_owner=source_map_by_owner,
            source_map_by_param=source_map_by_param,
            skip_first=False,
        )
        _register_command(
            cmd_id="study.objects.mesh.defaults",
            name="defaults",
            owner="StudyObjectsMeshDefaultsHandle",
            surface=["study", "build_fn"],
            summary=_first_summary_line(ast.get_docstring(defaults_fn))
            or "Configure shared default mesher settings for magnetic objects.",
            aliases=["StudyObjectsMeshDefaultsHandle.__call__"],
            params=defaults_params,
            doc_path=doc_path_by_owner.get("study.objects.mesh.defaults")
            or doc_path_by_owner.get("GeometryMeshHandle.configure"),
        )

    # 2. Extract core model classes/constructors/factories + ObjectRegion methods
    parsed_files: dict[str, ast.Module] = {}
    for rel_file, cls_name in _CORE_MODEL_TARGETS:
        if cls_name not in init_bound_exports:
            continue
        if rel_file not in parsed_files:
            parsed_files[rel_file] = ast.parse((src_root / rel_file).read_text(encoding="utf-8"))
        tree = parsed_files[rel_file]
        target_node = next(
            (
                n
                for n in tree.body
                if isinstance(n, (ast.ClassDef, ast.FunctionDef)) and n.name == cls_name
            ),
            None,
        )
        if target_node is None:
            continue
        owner_cands = (cls_name, f"fm.{cls_name}")
        if isinstance(target_node, ast.FunctionDef):
            params = _params_from_fn_ast(
                target_node,
                owner_candidates=owner_cands,
                literal_aliases=literal_aliases,
                enums=enums,
                source_map_by_owner=source_map_by_owner,
                source_map_by_param=source_map_by_param,
                skip_first=False,
            )
            summary = _first_summary_line(ast.get_docstring(target_node)) or (
                f"Construct a Fullmag {cls_name} model object."
            )
            cls_node = None
        else:
            cls_node = target_node
            init_fn = next(
                (item for item in cls_node.body if isinstance(item, ast.FunctionDef) and item.name == "__init__"),
                None,
            )
            if init_fn is not None:
                params = _params_from_fn_ast(
                    init_fn,
                    owner_candidates=owner_cands,
                    literal_aliases=literal_aliases,
                    enums=enums,
                    source_map_by_owner=source_map_by_owner,
                    source_map_by_param=source_map_by_param,
                    skip_first=True,
                )
            else:
                params = _params_from_dataclass_ast(
                    cls_node,
                    owner_candidates=owner_cands,
                    literal_aliases=literal_aliases,
                    enums=enums,
                    source_map_by_owner=source_map_by_owner,
                    source_map_by_param=source_map_by_param,
                )
            summary = _first_summary_line(ast.get_docstring(cls_node)) or (
                f"Construct a Fullmag {cls_name} model object."
            )
        cmd_id = f"fm.{cls_name}"
        _register_command(
            cmd_id=cmd_id,
            name=cls_name,
            owner="fullmag",
            surface=["study", "flat", "build_fn"],
            summary=summary,
            aliases=[cls_name],
            params=params,
            doc_path=doc_path_by_owner.get(cls_name),
        )

        # Also extract public methods on ObjectRegion (set_material, freeze_spins, mesh, material_transition)
        if cls_node is not None and cls_name == "ObjectRegion":
            for item in cls_node.body:
                if not isinstance(item, ast.FunctionDef) or item.name.startswith("_"):
                    continue
                if item.name in {"to_ir", "from_ir"}:
                    continue
                is_prop = any(
                    (isinstance(d, ast.Name) and d.id == "property")
                    or (isinstance(d, ast.Attribute) and d.attr in {"setter", "deleter"})
                    for d in item.decorator_list
                )
                if is_prop:
                    continue
                reg_cmd_id = f"ObjectRegion.{item.name}"
                reg_params = _params_from_fn_ast(
                    item,
                    owner_candidates=(reg_cmd_id, item.name),
                    literal_aliases=literal_aliases,
                    enums=enums,
                    source_map_by_owner=source_map_by_owner,
                    source_map_by_param=source_map_by_param,
                    skip_first=True,
                )
                _register_command(
                    cmd_id=reg_cmd_id,
                    name=item.name,
                    owner="ObjectRegion",
                    surface=["study", "flat", "build_fn"],
                    summary=_first_summary_line(ast.get_docstring(item))
                    or f"Configure {item.name} on an authored ObjectRegion.",
                    aliases=[],
                    params=reg_params,
                    doc_path=doc_path_by_owner.get(reg_cmd_id),
                )

    # 3. Extract texture.* helpers from fullmag/init/{magnetization,textures}.py
    for rel_file in ("fullmag/init/magnetization.py", "fullmag/init/textures.py"):
        fpath = src_root / rel_file
        if not fpath.is_file():
            continue
        tree = ast.parse(fpath.read_text(encoding="utf-8"))
        for node in tree.body:
            if not isinstance(node, ast.FunctionDef) or node.name.startswith("_"):
                continue
            cmd_id = f"fm.texture.{node.name}"
            params = _params_from_fn_ast(
                node,
                owner_candidates=(f"texture.{node.name}", cmd_id, node.name),
                literal_aliases=literal_aliases,
                enums=enums,
                source_map_by_owner=source_map_by_owner,
                source_map_by_param=source_map_by_param,
                skip_first=False,
            )
            _register_command(
                cmd_id=cmd_id,
                name=node.name,
                owner="texture",
                surface=["study", "flat", "build_fn"],
                summary=_first_summary_line(ast.get_docstring(node))
                or f"Construct a {node.name} initial magnetization texture.",
                aliases=[f"texture.{node.name}"],
                params=params,
                doc_path=doc_path_by_owner.get(f"texture.{node.name}"),
            )

    attributes = _canonical_attributes(source_map_by_owner)

    # Sort all maps deterministically before computing schema_sha256
    sorted_commands = dict(sorted(commands.items()))
    sorted_attributes = dict(sorted(attributes.items()))
    sorted_enums = dict(sorted(enums.items()))
    sorted_param_groups = dict(sorted(param_groups.items()))

    payload_for_hash = {
        "schema_version": DSL_SCHEMA_VERSION_V1,
        "commands": sorted_commands,
        "attributes": sorted_attributes,
        "enums": sorted_enums,
        "param_groups": sorted_param_groups,
        "quantities": [],
    }
    canonical_bytes = json.dumps(
        payload_for_hash,
        sort_keys=True,
        separators=(",", ":"),
        ensure_ascii=False,
    ).encode("utf-8")
    schema_sha256 = hashlib.sha256(canonical_bytes).hexdigest()

    return {
        "schema_version": DSL_SCHEMA_VERSION_V1,
        "schema_sha256": schema_sha256,
        "commands": sorted_commands,
        "attributes": sorted_attributes,
        "enums": sorted_enums,
        "param_groups": sorted_param_groups,
        "quantities": [],
    }


def serialize_dsl_schema_v1(schema: dict[str, object]) -> str:
    """Serialize ``dsl_schema.v1`` deterministically for snapshot persistence and CI drift checks."""
    return json.dumps(schema, indent=2, sort_keys=True, ensure_ascii=False) + "\n"


def write_dsl_schema_v1_snapshot(
    out_path: Path | None = None,
    *,
    repo_root: Path | None = None,
) -> tuple[Path, dict[str, object]]:
    """Build and atomically write ``dsl_schema.v1.json``."""
    target = Path(out_path) if out_path is not None else DSL_SCHEMA_V1_PATH
    schema = build_dsl_schema_v1(repo_root)
    text = serialize_dsl_schema_v1(schema)
    target.parent.mkdir(parents=True, exist_ok=True)
    tmp = target.with_name(f".{target.name}.{os.getpid()}.tmp")
    tmp.write_text(text, encoding="utf-8")
    tmp.replace(target)
    return target, schema


__all__ = [
    "DSL_SCHEMA_V1_PATH",
    "DSL_SCHEMA_VERSION_V1",
    "build_dsl_schema_v1",
    "serialize_dsl_schema_v1",
    "write_dsl_schema_v1_snapshot",
]
