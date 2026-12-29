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
        "study.airbox.visualization",
        "StudyAirboxVisualizationHandle.__call__",
    }
)
_ENGINE_HINT_OWNERS: frozenset[str] = frozenset({"study.engine", "fm.engine", "engine", "fm.Problem", "Problem", "fm.Simulation", "Simulation"})
_DEVICE_HINT_OWNERS: frozenset[str] = frozenset({"study.device", "fm.device", "device", "study.stages.change_device", "change_device"})
_MODE_HINT_OWNERS: frozenset[str] = frozenset({"study.mode", "fm.mode", "mode"})
_DEMAG_HINT_OWNERS: frozenset[str] = frozenset({"study.demag", "fm.demag", "demag", "fm.Demag", "Demag"})
_BOUNDARY_CORR_OWNERS: frozenset[str] = frozenset({"study.boundary_correction", "fm.boundary_correction", "boundary_correction"})
_FEM_BB_PRECOND_OWNERS: frozenset[str] = frozenset({"study.fem_bb_preconditioner", "fm.fem_bb_preconditioner", "fem_bb_preconditioner"})
_HYSTERESIS_HINT_OWNERS: frozenset[str] = frozenset(
    {
        "fm.Hysteresis",
        "Hysteresis",
        "study.stages.add_hysteresis_sweep",
        "study.stages.add_hysteresis_branch",
        "fm.HysteresisStorage",
        "HysteresisStorage",
        "fm.AutoFieldSchedule",
        "AutoFieldSchedule",
        "fm.HysteresisSupervisor",
        "HysteresisSupervisor",
        "fm.AdaptiveFieldStep",
        "AdaptiveFieldStep",
        "fm.SaddleProbe",
        "SaddleProbe",
        "fm.ThermalKickPolicy",
        "ThermalKickPolicy",
        "fm.IsothermalPolicy",
        "IsothermalPolicy",
        "fm.GrainsPreset",
        "GrainsPreset",
        "fm.NucleationSpot",
        "NucleationSpot",
        "fm.SupervisorBudget",
        "SupervisorBudget",
        "fm.SaturationProbe",
        "SaturationProbe",
        "fm.MinorLoop",
        "MinorLoop",
        "fm.FieldSegment",
        "FieldSegment",
        "fm.FieldOrientation",
        "FieldOrientation",
        "fm.FieldOrientation.preset",
        "fm.SettleBranch",
        "SettleBranch",
        "fm.SettleStep",
        "SettleStep",
        "fm.RelaxStep",
        "RelaxStep",
        "fm.MinimizeStep",
        "MinimizeStep",
        "fm.DynamicsSettleStep",
        "DynamicsSettleStep",
    }
)
_TABLE_AUTOSAVE_OWNERS: frozenset[str] = frozenset(
    {
        "study.tableautosave",
        "fm.tableautosave",
        "tableautosave",
        "RelaxStageBuilder.tableautosave",
        "study.stages.tableautosave",
        "fm.TableAutosave",
        "TableAutosave",
    }
)
_FIELD_AUTOSAVE_OWNERS: frozenset[str] = frozenset(
    {
        "fm.StageAutosave",
        "StageAutosave",
        "fm.FieldAutosave",
        "FieldAutosave",
        "study.stages.autosave",
        "RelaxStageBuilder.autosave",
        "RunStageBuilder.autosave",
    }
)
_MESH_CONFIG_OWNERS: frozenset[str] = frozenset(
    {
        "GeometryMeshHandle.configure",
        "GeometryMeshHandle.__call__",
        "study.objects.mesh.defaults",
        "study.universe.mesh",
        "study.mesh",
        "fm.mesh",
        "fm.FEM",
        "FEM",
        "fm.PerObjectMeshRecipe",
        "PerObjectMeshRecipe",
        "fm.MeshSizeControls",
        "MeshSizeControls",
    }
)
_MODE_TRACKING_OWNERS: frozenset[str] = frozenset({"fm.ModeTracking", "ModeTracking"})
_DISPERSION_VAL_OWNERS: frozenset[str] = frozenset(
    {
        "study.dispersion_validation",
        "fm.dispersion_validation",
        "fm.ThinFilmDEBVDispersionValidation",
        "ThinFilmDEBVDispersionValidation",
        "fm.DispersionValidationScenario",
        "DispersionValidationScenario",
    }
)
_KITTEL_VAL_OWNERS: frozenset[str] = frozenset(
    {
        "study.k0_kittel_validation",
        "fm.k0_kittel_validation",
        "fm.K0KittelFieldSweepValidation",
        "K0KittelFieldSweepValidation",
    }
)
_BC_OWNERS: frozenset[str] = frozenset({"fm.FloquetBC", "FloquetBC", "fm.PeriodicBC", "PeriodicBC"})
_RELAX_MECH_OWNERS: frozenset[str] = frozenset({"fm.Relaxation", "Relaxation", "fm.relax_stage", "study.stages.add_relax"})
_RUN_MECH_OWNERS: frozenset[str] = frozenset({"fm.TimeEvolution", "TimeEvolution", "fm.run_stage", "study.stages.add_run"})

_SCOPED_PARAM_ENUM_HINTS: tuple[tuple[frozenset[str], str, str], ...] = (
    (_ENGINE_HINT_OWNERS, "backend", "BackendTarget"),
    (_ENGINE_HINT_OWNERS, "target", "BackendTarget"),
    (_DEVICE_HINT_OWNERS, "spec", "ExecutionDevice"),
    (_DEVICE_HINT_OWNERS, "device", "ExecutionDevice"),
    (_DEVICE_HINT_OWNERS, "precision", "ExecutionPrecision"),
    (_MODE_HINT_OWNERS, "mode", "ExecutionMode"),
    (_MODE_HINT_OWNERS, "execution_mode", "ExecutionMode"),
    (_BOUNDARY_CORR_OWNERS, "mode", "BoundaryCorrection"),
    (_DEMAG_HINT_OWNERS, "realization", "DemagRealization"),
    (_DEMAG_HINT_OWNERS, "model", "DemagRealization"),
    (_DEMAG_HINT_OWNERS, "variant", "DemagRealization"),
    (_FEM_BB_PRECOND_OWNERS, "policy", "FemBbPreconditioner"),
    (_FEM_BB_PRECOND_OWNERS, "preconditioner", "FemBbPreconditioner"),
    (_SOLVER_HINT_OWNERS, "integrator", "SUPPORTED_INTEGRATORS"),
    (_RELAX_HINT_OWNERS, "algorithm", "SUPPORTED_RELAXATION_ALGORITHMS"),
    (_RELAX_HINT_OWNERS, "relax_algorithm", "SUPPORTED_RELAXATION_ALGORITHMS"),
    (_RELAX_MECH_OWNERS, "mechanics", "SUPPORTED_RELAX_MECHANICS"),
    (_RUN_MECH_OWNERS, "mechanics", "SUPPORTED_RUN_MECHANICS"),
    (_EIGEN_HINT_OWNERS, "target", "SUPPORTED_EIGEN_TARGETS"),
    (_SPECTRAL_HINT_OWNERS, "operator", "SUPPORTED_EIGEN_OPERATORS"),
    (_SPECTRAL_HINT_OWNERS, "equilibrium_source", "SUPPORTED_EQUILIBRIUM_SOURCES"),
    (_SPECTRAL_HINT_OWNERS, "normalization", "SUPPORTED_EIGEN_NORMALIZATIONS"),
    (_SPECTRAL_HINT_OWNERS, "damping_policy", "SUPPORTED_EIGEN_DAMPING_POLICIES"),
    (_SPECTRAL_HINT_OWNERS, "magnetostatic_bc", "SUPPORTED_MAGNETOSTATIC_BCS"),
    (_FREQ_RESPONSE_HINT_OWNERS | {"fm.FrequencyResponseSolverPolicy", "FrequencyResponseSolverPolicy"}, "solver_method", "SUPPORTED_FREQUENCY_RESPONSE_SOLVER_METHODS"),
    (_FREQ_RESPONSE_HINT_OWNERS | {"fm.FrequencyResponseSolverPolicy", "FrequencyResponseSolverPolicy"}, "method", "SUPPORTED_FREQUENCY_RESPONSE_SOLVER_METHODS"),
    (_FREQ_RESPONSE_HINT_OWNERS | {"fm.FrequencyResponseSolverPolicy", "FrequencyResponseSolverPolicy"}, "preconditioner", "SUPPORTED_FREQUENCY_RESPONSE_PRECONDITIONERS"),
    (_FREQ_RESPONSE_HINT_OWNERS, "solver_preconditioner", "SUPPORTED_FREQUENCY_RESPONSE_PRECONDITIONERS"),
    (_MECHANICAL_STAGE_HINT_OWNERS, "mechanical_solver", "SUPPORTED_MECHANICAL_SOLVERS"),
    (_MECHANICAL_STAGE_HINT_OWNERS, "mechanical_scheme", "SUPPORTED_MECHANICAL_SCHEMES"),
    (_MECHANICAL_STAGE_HINT_OWNERS, "mechanical_layout", "SUPPORTED_MECHANICAL_LAYOUTS"),
    (_MECHANICAL_STAGE_HINT_OWNERS, "kinematics", "SUPPORTED_ELASTIC_KINEMATICS"),
    (_FIELD_AUTOSAVE_OWNERS, "layout", "SUPPORTED_AUTOSAVE_LAYOUTS"),
    (_FIELD_AUTOSAVE_OWNERS, "format", "SUPPORTED_AUTOSAVE_FORMATS"),
    (_TABLE_AUTOSAVE_OWNERS, "quantities", "SUPPORTED_TABLE_AUTOSAVE_QUANTITIES"),
    (_HYSTERESIS_HINT_OWNERS, "branch_mode", "SUPPORTED_HYSTERESIS_BRANCH_MODES"),
    (_HYSTERESIS_HINT_OWNERS, "initial_protocol", "SUPPORTED_HYSTERESIS_INITIAL_PROTOCOLS"),
    (_HYSTERESIS_HINT_OWNERS, "measurement_axis", "SUPPORTED_HYSTERESIS_MEASUREMENT_AXES"),
    (_HYSTERESIS_HINT_OWNERS, "continuation_policy", "SUPPORTED_HYSTERESIS_MINOR_LOOP_CONTINUATION_POLICIES"),
    (_HYSTERESIS_HINT_OWNERS, "magnetization", "SUPPORTED_HYSTERESIS_STORAGE_MAGNETIZATION"),
    (_HYSTERESIS_HINT_OWNERS, "endpoint_policy", "SUPPORTED_FIELD_SEGMENT_ENDPOINT_POLICIES"),
    (_HYSTERESIS_HINT_OWNERS, "preset", "SUPPORTED_FIELD_ORIENTATION_PRESETS"),
    (_HYSTERESIS_HINT_OWNERS, "failure_policy", "SUPPORTED_SATURATION_FAILURE_POLICIES"),
    (_HYSTERESIS_HINT_OWNERS, "on_non_convergence", "SUPPORTED_SETTLE_NON_CONVERGENCE_POLICIES"),
    (_HYSTERESIS_HINT_OWNERS, "applies_to", "SUPPORTED_SETTLE_APPLIES_TO"),
    (_HYSTERESIS_HINT_OWNERS, "stop_criteria_group", "SUPPORTED_SETTLE_STOP_CRITERIA_GROUPS"),
    ({"fm.HysteresisSupervisor", "HysteresisSupervisor"}, "mode", "SUPPORTED_HYSTERESIS_SUPERVISOR_MODES"),
    ({"fm.HysteresisSupervisor", "HysteresisSupervisor"}, "solver_escalation", "SUPPORTED_SUPERVISOR_TOOL_POLICIES"),
    ({"fm.HysteresisSupervisor", "HysteresisSupervisor"}, "grains_policy", "SUPPORTED_SUPERVISOR_REALISM_POLICIES"),
    ({"fm.HysteresisSupervisor", "HysteresisSupervisor"}, "nucleation_spot_policy", "SUPPORTED_SUPERVISOR_REALISM_POLICIES"),
    ({"fm.SaddleProbe", "SaddleProbe", "fm.ThermalKickPolicy", "ThermalKickPolicy"}, "policy", "SUPPORTED_SUPERVISOR_TOOL_POLICIES"),
    ({"fm.GrainsPreset", "GrainsPreset"}, "axis_distribution", "SUPPORTED_GRAINS_AXIS_DISTRIBUTIONS"),
    ({"fm.NucleationSpot", "NucleationSpot"}, "parameter", "SUPPORTED_NUCLEATION_SPOT_PARAMETERS"),
    (_MODE_TRACKING_OWNERS, "method", "SUPPORTED_TRACKING_METHODS"),
    (_DISPERSION_VAL_OWNERS, "geometry", "SUPPORTED_DISPERSION_VALIDATION_GEOMETRIES"),
    (_KITTEL_VAL_OWNERS, "model", "SUPPORTED_K0_KITTEL_MODELS"),
    (_KITTEL_VAL_OWNERS, "demag_kind", "SUPPORTED_K0_KITTEL_DEMAG_KINDS"),
    (_BC_OWNERS, "spin_wave_bc", "SUPPORTED_SPIN_WAVE_BCS"),
    (_BC_OWNERS, "magnetostatic_bc", "SUPPORTED_MAGNETOSTATIC_BCS"),
    (_MESH_CONFIG_OWNERS, "preset", "MESH_SIZE_PRESETS"),
    (_MESH_CONFIG_OWNERS, "calibration", "MESH_SIZE_CALIBRATIONS"),
    (_VIZ_HINT_OWNERS, "mode", "VISUALIZATION_MODE"),
    (_VIZ_HINT_OWNERS, "surface_color_source", "SURFACE_COLOR_SOURCE"),
    (_VIZ_HINT_OWNERS, "geometry_scope", "GEOMETRY_SCOPE"),
    (_VIZ_HINT_OWNERS, "vector_domain", "VECTOR_DOMAIN"),
    (_VIZ_HINT_OWNERS, "vector_color_mode", "VECTOR_COLOR_MODE"),
    (_VIZ_HINT_OWNERS, "field_component", "FIELD_COMPONENT"),
    (_VIZ_HINT_OWNERS, "color_mode", "SUPPORTED_COLOR_MODES"),
    (_VIZ_HINT_OWNERS, "complex_representation", "SUPPORTED_COMPLEX_REPRESENTATIONS"),
    (_VIZ_HINT_OWNERS, "coordinate_scale", "SUPPORTED_COORDINATE_SCALES"),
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
    "StudyCouplingsHandle.interlayer_exchange": "Register constant J1/J2 or a Ru table with a uniform gap or local thickness map.",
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
            "fem_magnetization_order",
            "fem_p2_formulation",
            "fem_geometry_order",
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
            "Woodpile",
            "WrinkleShell",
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
            "StrainThermodynamicLaw",
            "Thermodynamics",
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
            "FourierProjection",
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
            "add_static_probe",
            "add_minimize",
            "add_eigenmodes",
            "add_nonlinear_dispersion",
            "add_nonlinear_frequency_response",
            "add_floquet_stability",
            "add_dispersive_nep",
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
            "static_probe",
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
            "NonlinearAutoOscillator",
            "NonlinearDispersion",
            "NonlinearFrequencyResponse",
            "PalcContinuationPolicy",
            "FloquetStability",
            "DispersiveNep",
            "WaveguideOrbit",
            "FrequencyResponse",
            "Hysteresis",
            "FieldOnly",
            "AntennaFieldSolve",
            "KPath",
            "KPoint",
            "BiasFieldSweep",
            "ModeTracking",
            "LLG",
            "LLBDynamics",
            "llb",
            "dipolar_tip_field",
            "DipolarTipField",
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
    ("fullmag/model/geometry.py", "Woodpile"),
    ("fullmag/model/geometry.py", "WrinkleShell"),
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
    ("fullmag/model/structure.py", "StrainThermodynamicLaw"),
    ("fullmag/model/structure.py", "Thermodynamics"),
    # Energy & waveforms
    ("fullmag/model/energy.py", "Exchange"),
    ("fullmag/model/energy.py", "Demag"),
    ("fullmag/model/energy.py", "AirBoxPolicy"),
    ("fullmag/model/energy.py", "InterfacialDMI"),
    ("fullmag/model/energy.py", "RotatedInterfacialDMI"),
    ("fullmag/model/energy.py", "BulkDMI"),
    ("fullmag/model/energy.py", "Zeeman"),
    ("fullmag/model/energy.py", "UniaxialAnisotropy"),
    ("fullmag/model/energy.py", "CubicAnisotropy"),
    ("fullmag/model/energy.py", "ThermalNoise"),
    ("fullmag/model/energy.py", "DipolarTipField"),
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
    ("fullmag/model/study.py", "NonlinearAutoOscillator"),
    ("fullmag/model/study.py", "NonlinearDispersion"),
    ("fullmag/model/study.py", "NonlinearFrequencyResponse"),
    ("fullmag/model/study.py", "FloquetStability"),
    ("fullmag/model/study.py", "DispersiveNep"),
    ("fullmag/model/study.py", "PalcContinuationPolicy"),
    ("fullmag/model/study.py", "WaveguideOrbit"),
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
    ("fullmag/model/dynamics.py", "LLBDynamics"),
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
    ("fullmag/model/outputs.py", "FourierProjection"),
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
    if not text or text in {"—", "-", "N/A", "n/a", "none", "None", "text", "bool", "str", "enum", "mixed"}:
        return None
    if text.lower().startswith("mixed"):
        return None
    # Strip surrounding Markdown / LaTeX math delimiters
    if text.startswith("`") and text.endswith("`") and len(text) >= 2:
        text = text[1:-1].strip()
    if text.startswith("$") and text.endswith("$") and len(text) >= 2:
        text = text[1:-1].strip()
    # Simplify brace-wrapped exponents like `^{-1}`, `^{2}`, `^{3}` BEFORE unwrapping `\mathrm{...}`
    text = re.sub(r"\^\{([^{}]+)\}", r"^\1", text)
    text = re.sub(r"_\{([^{}]+)\}", r"_\1", text)
    # Iteratively unwrap \mathrm{...}, \text{...}, \operatorname{...} (handles nesting)
    for _ in range(4):
        updated = re.sub(r"\\(?:mathrm|text|operatorname)\{([^{}]+)\}", r"\1", text)
        if updated == text:
            break
        text = updated
    # Remove any leftover bare \mathrm / \text tokens
    text = re.sub(r"\\(?:mathrm|text|operatorname)\b", "", text)
    text = text.replace("\\cdot", "*").replace("\\times", "*").replace("\\,", " ").replace("\\;", " ").replace("\\ ", " ")
    text = text.replace("\\Omega", "Ohm").replace("Ω", "Ohm").replace("µ", "u").replace("°", "deg")
    text = re.sub(r"\s+", " ", text).strip()
    # Normalize common fractions like \frac{A}{m}
    frac_match = re.fullmatch(r"\\frac\{([^{}]+)\}\{([^{}]+)\}", text)
    if frac_match:
        text = f"{frac_match.group(1)}/{frac_match.group(2)}"
    text = text.replace("{", "").replace("}", "").strip()
    if text.lower() in {"dimensionless", "unitless"}:
        return "1"
    if not text or text in {"—", "-"} or "\\" in text:
        return None
    # Canonicalize exponent SI spellings to clean ASCII SI keys matching UNIT_CATALOG_BY_SI
    canonical_si_map = {
        "A m^-1": "A/m",
        "A*m^-1": "A/m",
        "A / m": "A/m",
        "A m^-2": "A/m^2",
        "A*m^-2": "A/m^2",
        "A / m^2": "A/m^2",
        "J m^-1": "J/m",
        "J*m^-1": "J/m",
        "J / m": "J/m",
        "J m^-2": "J/m^2",
        "J*m^-2": "J/m^2",
        "J / m^2": "J/m^2",
        "J m^-3": "J/m^3",
        "J*m^-3": "J/m^3",
        "J / m^3": "J/m^3",
        "kg m^-3": "kg/m^3",
        "kg*m^-3": "kg/m^3",
        "S m^-1": "S/m",
        "S*m^-1": "S/m",
        "S m^-2": "S/m^2",
        "S*m^-2": "S/m^2",
        "rad m^-1": "rad/m",
        "rad*m^-1": "rad/m",
        "rad s^-1": "rad/s",
        "rad*s^-1": "rad/s",
        "rad s^-1 T^-1": "rad/(s*T)",
        "rad / (s T)": "rad/(s*T)",
        "m A^-1 s^-1": "m/(A*s)",
        "m / (A s)": "m/(A*s)",
        "m s^-1": "m/s",
        "m*s^-1": "m/s",
        "s^-1": "1/s",
        "N m^-2": "Pa",
        "N*m^-2": "Pa",
        "W m^-1 K^-1": "W/(m*K)",
        "J kg^-1 K^-1": "J/(kg*K)",
        "Ohm m": "Ohm*m",
        "Ohm*m": "Ohm*m",
        "T m^-1": "T/m",
        "A m^-1 m^-1": "A/m^2",
        "V m^-1": "V/m",
        "deg": "deg",
        "degrees": "deg",
        "radians": "rad",
    }
    if text in canonical_si_map:
        return canonical_si_map[text]
    if len(text) > 28 or " or " in text.lower() or " and " in text.lower():
        return None
    return text


_CURATED_ENUM_LABELS: dict[str, str] = {
    "auto": "Auto (recommended)",
    "fdm": "FDM (Finite Difference)",
    "fem": "FEM (Finite Element)",
    "hybrid": "Hybrid (FDM + FEM)",
    "cpu": "CPU",
    "gpu": "GPU (CUDA)",
    "cuda": "CUDA GPU",
    "single": "Single (FP32)",
    "double": "Double (FP64)",
    "full_double": "Full Double (FP64)",
    "single_storage_fp64_reduction": "FP32 Storage + FP64 Reduction",
    "strict": "Strict (qualified scope)",
    "extended": "Extended",
    "none": "None",
    "volume": "Volume correction",
    "full": "Full boundary correction",
    "fft": "FFT Convolution",
    "exact": "Exact Direct Summation",
    "fmm": "Fast Multipole (FMM)",
    "hmatrix": "H-Matrix Compression",
    "treecode": "Treecode",
    "fem_open": "FEM Open Boundary",
    "fem_periodic": "FEM Periodic Boundary",
    "poisson_robin": "Poisson (Robin BC)",
    "jacobi": "Jacobi Preconditioner",
    "amg": "AMG (Algebraic Multigrid)",
    "rk45": "RK45 (Dormand-Prince)",
    "rk23": "RK23 (Bogacki-Shampine)",
    "rk4": "RK4 (Classic 4th-Order)",
    "heun": "Heun (2nd-Order Predictor-Corrector)",
    "abm3": "ABM3 (Adams-Bashforth-Moulton)",
    "coupled_imex_ark2": "Coupled IMEX ARK2 (Magnetoelastic)",
    "llg_overdamped": "LLG Overdamped Dynamics",
    "projected_gradient_bb": "Projected Gradient (Barzilai-Borwein)",
    "nonlinear_cg": "Nonlinear Conjugate Gradient",
    "tangent_plane_implicit": "Tangent-Plane Implicit",
    "tangent_newton": "Tangent Newton",
    "bernstein_lumped": "Bernstein (lumped mass)",
    "lagrange_consistent": "Lagrange (consistent mass)",
    "prescribed_strain": "Prescribed Strain",
    "quasistatic": "Quasistatic Elasticity",
    "elastodynamics": "Full Elastodynamics",
    "direct": "Direct Sparse Solver",
    "iterative": "Iterative Krylov Solver",
    "verlet": "Velocity Verlet",
    "imex_z": "IMEX-Z",
    "implicit_hht": "Implicit HHT-alpha",
    "central_difference": "Central Difference",
    "generalized_alpha": "Generalized-alpha",
    "full_2x2": "Full 2x2 Linearized Operator",
    "linearized_llg": "Linearized LLG Operator",
    "lowest": "Lowest Frequencies",
    "nearest": "Nearest Target Frequency",
    "frequency_window": "Frequency Window",
    "unit_l2": "Unit L2 Norm",
    "unit_max_amplitude": "Unit Max Amplitude",
    "ignore": "Ignore Damping (Conservative)",
    "include": "Include Gilbert Damping",
    "open": "Open Boundary",
    "open_airbox_k0": "Open Airbox (k=0)",
    "periodic_airbox_k0": "Periodic Airbox (k=0)",
    "floquet_airbox": "Floquet-Bloch Airbox",
    "cpu_sparse_direct": "CPU Sparse Direct",
    "lagrange_direct_fp32": "Lagrange FP32 with FP64 refinement",
    "gpu_sparse_direct": "GPU Sparse Direct (cuDSS)",
    "gpu_device_krylov": "GPU Device Krylov",
    "gpu_operator_host_krylov": "GPU Operator + Host Krylov",
    "full_coupled_field_split": "Full Coupled Field-Split",
    "dense_reference": "Dense Reference",
    "modal_reduced": "Modal Reduced-Order",
    "block_jacobi": "Block Jacobi",
    "demag_coarse": "Demag Coarse-Grid",
    "graph_demag_coarse": "Graph Demag Coarse-Grid",
    "bernstein_two_level": "Bernstein P2/P1 (FEM CPU)",
    "bernstein_poisson": "Bernstein P2/P1 + Poisson (FEM CPU)",
    "bernstein_poisson_ras": "Bernstein + Poisson RAS (FEM CPU, oneMKL)",
    "bernstein_poisson_fp32": "Bernstein + Poisson FP32 factorization (FEM CPU, oneMKL)",
    "zarr": "Zarr v3 Store",
    "hdf5": "HDF5 Archive",
    "txt": "Plain Text Table",
    "continuous": "Continuous Timeline",
    "separate": "Separate Per-Stage Files",
    "major_loop": "Major Hysteresis Loop",
    "major_with_minor_loops": "Major + Minor Loops",
    "virgin_curve": "Virgin Curve Only",
    "virgin_then_major_loop": "Virgin Curve + Major Loop",
    "in_plane_x": "In-Plane (+x)",
    "in_plane_y": "In-Plane (+y)",
    "oop_positive": "Out-of-Plane (+z)",
    "oop_negative": "Out-of-Plane (-z)",
    "overlap_greedy": "Overlap Greedy",
    "overlap_hungarian": "Overlap Hungarian (Optimal)",
    "x": "X Component",
    "y": "Y Component",
    "z": "Z Component",
    "magnitude": "Magnitude |v|",
    "surface": "Surface",
    "vectors": "Vectors (Arrows)",
    "wireframe": "Wireframe",
    "surface+edges": "Surface + Mesh Edges",
    "points": "Point Cloud",
}


def _human_label_for_enum_value(value: object) -> str:
    s = str(value)
    if s in _CURATED_ENUM_LABELS:
        return _CURATED_ENUM_LABELS[s]
    cleaned = s.replace("_", " ").replace("-", " ").strip()
    if not cleaned:
        return s
    acronyms = {"fdm", "fem", "gpu", "cpu", "cuda", "llg", "dmi", "rkky", "mtj", "sot", "stt", "rf", "cpw", "bc", "bcs", "si", "nm", "um", "mm", "fft", "amg", "pbc", "sal", "idt", "oop"}
    words = [w.upper() if w.lower() in acronyms else w.capitalize() for w in cleaned.split()]
    return " ".join(words)


def _annotation_allows_numeric(
    node: ast.AST | None,
    literal_aliases: dict[str, list[object]],
    numeric_aliases: set[str],
) -> bool:
    """Return True when a type annotation permits numeric values (int/float) in addition to any Literal."""
    if node is None:
        return False
    if isinstance(node, ast.Name):
        return node.id in {"float", "int", "Real", "Number"} or node.id in numeric_aliases
    if isinstance(node, ast.Attribute):
        return node.attr in {"float", "int", "Real", "Number"}
    if isinstance(node, ast.Subscript):
        base = node.value
        base_name = base.id if isinstance(base, ast.Name) else (
            base.attr if isinstance(base, ast.Attribute) else ""
        )
        if base_name == "Annotated" and isinstance(node.slice, ast.Tuple) and node.slice.elts:
            return _annotation_allows_numeric(node.slice.elts[0], literal_aliases, numeric_aliases)
        if base_name in {"Optional", "Union"}:
            elts = list(node.slice.elts) if isinstance(node.slice, ast.Tuple) else [node.slice]
            return any(_annotation_allows_numeric(e, literal_aliases, numeric_aliases) for e in elts)
        return False
    if isinstance(node, ast.BinOp) and isinstance(node.op, ast.BitOr):
        return _annotation_allows_numeric(node.left, literal_aliases, numeric_aliases) or _annotation_allows_numeric(
            node.right, literal_aliases, numeric_aliases
        )
    return False


def _is_non_numeric_annotation(ann_str: str | None) -> bool:
    if not ann_str:
        return False
    low = ann_str.replace(" ", "").lower()
    if any(tok in low for tok in ("float", "int", "real", "number", "samplingperiod", "vec", "array")):
        return False
    return any(
        tok in low
        for tok in ("str", "bool", "path", "literal", "mapping", "dict", "callable", "none", "sequence[str]", "list[str]")
    )


_INFERRED_SI_UNIT_BY_PARAM: dict[str, str] = {
    "dx": "m", "dy": "m", "dz": "m", "radius": "m", "radius_bottom": "m", "radius_top": "m",
    "inner_radius": "m", "outer_radius": "m", "height": "m", "thickness": "m", "width": "m",
    "length": "m", "size": "m", "size_or_x": "m", "hmax": "m", "hmin": "m",
    "maximum_element_size": "m", "minimum_element_size": "m", "interface_hmax": "m",
    "edge_hmax": "m", "corner_hmax": "m", "interface_maximum_element_size": "m",
    "edge_maximum_element_size": "m", "corner_maximum_element_size": "m",
    "boundary_layer_thickness": "m", "wall_width": "m", "arch_height": "m",
    "padding_m": "m", "pitch_m": "m", "center_m": "m", "origin": "m", "center": "m",
    "position": "m", "spacing": "m", "gap": "m", "wavelength": "m", "cell_size": "m",
    "dt": "s", "fix_dt": "s", "dt_initial": "s", "dt_min": "s", "dt_max": "s",
    "duration": "s", "until": "s", "max_time": "s", "t0": "s", "t_start": "s", "t_end": "s",
    "t_sampling": "s", "t_sampl": "s", "every": "s", "demag_interval_s": "s",
    "mechanical_dt": "s", "pulse_width": "s", "rise_time": "s", "fall_time": "s", "delay": "s",
    "freq": "Hz", "frequency": "Hz", "f0": "Hz", "f_min": "Hz", "f_max": "Hz",
    "frequency_seed_rad_s": "rad/s", "action_target_j_s": "J*s",
    "f_cut": "Hz", "cutoff": "Hz", "bandwidth": "Hz", "frequency_window_hz": "Hz",
    "bx": "T", "by": "T", "bz": "T", "b_min": "T", "b_max": "T", "b_step": "T",
    "b_amp": "T", "tolT": "T", "excitation_field_t": "T",
    "k_min_rad_per_m": "rad/m", "k_max_rad_per_m": "rad/m", "k_vectors_rad_per_m": "rad/m",
    "origin_rad_per_m": "rad/m", "k_src_rad_per_m": "rad/m",
    "k1_min_rad_per_m": "rad/m", "k1_max_rad_per_m": "rad/m",
    "k2_min_rad_per_m": "rad/m", "k2_max_rad_per_m": "rad/m",
    "Ms": "A/m", "ms": "A/m", "tolA": "A/m",
    "A": "J/m", "Aex": "J/m", "aex": "J/m", "A_perp": "J/m", "a_perp": "J/m", "inter_exchange": "J/m",
    "Dind": "J/m^2", "Dbulk": "J/m^2", "dind": "J/m^2", "dbulk": "J/m^2", "J1": "J/m^2", "J2": "J/m^2",
    "Tc": "K", "tc": "K", "Tc_field": "K", "tc0_k": "K",
    "Ku": "J/m^3", "Ku1": "J/m^3", "Ku2": "J/m^3", "Kc1": "J/m^3", "Kc2": "J/m^3", "Kc3": "J/m^3",
    "B1": "J/m^3", "B2": "J/m^3", "B3": "J/m^3", "B4": "J/m^3",
    "C11": "Pa", "C12": "Pa", "C13": "Pa", "C33": "Pa", "C44": "Pa", "C14": "Pa",
    "E": "Pa", "youngs_modulus": "Pa", "shear_modulus": "Pa", "bulk_modulus": "Pa",
    "traction_amplitude_pa": "Pa", "traction_phasor_pa": "Pa",
    "rho": "kg/m^3", "density": "kg/m^3", "density_kg_m3": "kg/m^3",
    "temperature": "K", "temp": "K", "temperature_k": "K",
    "current": "A", "dc_bias_current": "A", "current_density": "A/m^2",
    "voltage": "V", "conductivity": "S/m", "conductivity_s_per_m": "S/m", "sigma": "S/m",
    "theta": "deg", "phi": "deg",
}

_QUANTITY_ID_BY_PARAM: dict[str, str] = {
    "Ms": "mat_ms", "ms": "mat_ms",
    "A": "mat_aex", "Aex": "mat_aex", "aex": "mat_aex",
    "alpha": "mat_alpha",
    "Dind": "mat_dind", "dind": "mat_dind",
    "Dbulk": "mat_dbulk", "dbulk": "mat_dbulk",
    "m": "m", "m0": "m",
}

_CANONICAL_PARAM_MEANINGS: dict[str, str] = {
    "name": "Human-readable name identifying this entity, object, or stage.",
    "problem_name": "Title of the micromagnetic study / problem.",
    "seed_angle_rad": "Initial finite-cone angle around the scene magnetization direction (rad).",
    "frequency_seed_rad_s": "Initial angular-frequency seed for the periodic orbit (rad/s).",
    "action_target_j_s": "Target action of the periodic orbit (J*s).",
    "object_id": "Immutable identifier linking this object across scene, mesh, and script bindings.",
    "stage_id": "Unique identifier for this study stage in the execution pipeline.",
    "backend": "Requested numerical solver backend (auto, fdm, fem, or hybrid).",
    "spec": "Requested execution device target (auto, cpu, or gpu).",
    "device": "Execution compute device target (auto, cpu, or gpu).",
    "precision": "Floating-point arithmetic precision (single FP32 or double FP64).",
    "mode": "Operational mode governing behavior or qualification scope.",
    "threads": "Maximum number of CPU worker threads to allocate.",
    "dx": "FDM grid cell size along the x axis (m).",
    "dy": "FDM grid cell size along the y axis (m).",
    "dz": "FDM grid cell size along the z axis (m).",
    "size": "3D bounding extents (Lx, Ly, Lz) in meters.",
    "size_or_x": "Either full 3D extents tuple (Lx, Ly, Lz) or scalar length Lx in meters.",
    "radius": "Circular or spherical radius in meters.",
    "radius_bottom": "Bottom radius of the frustum or cone in meters.",
    "radius_top": "Top radius of the frustum or cone in meters.",
    "inner_radius": "Inner radius in meters.",
    "outer_radius": "Outer radius in meters.",
    "height": "Height along the extrusion or symmetry axis in meters.",
    "thickness": "Layer or slab thickness in meters.",
    "width": "Lateral width in meters.",
    "length": "Longitudinal length in meters.",
    "center": "3D center coordinates (x, y, z) in meters.",
    "origin": "3D reference origin coordinates (x, y, z) in meters.",
    "position": "3D position coordinates (x, y, z) in meters.",
    "axis": "Direction axis vector (ax, ay, az).",
    "direction": "Unit or unnormalized 3D direction vector.",
    "normal": "Surface or interface normal vector (nx, ny, nz).",
    "padding": "Airbox/universe margin around scene objects in meters.",
    "padding_m": "Margin padding in meters.",
    "shape": "Geometry primitive, CSG tree, or imported mesh defining the spatial domain.",
    "geometry": "Spatial geometry defining the domain of this object or region.",
    "material": "Material parameter definition or library preset assigned to this body.",
    "Ms": "Saturation magnetization in A/m.",
    "A": "Exchange stiffness constant in J/m.",
    "Aex": "Exchange stiffness constant in J/m.",
    "alpha": "Dimensionless Gilbert damping parameter.",
    "Ku1": "First-order uniaxial magnetocrystalline anisotropy constant in J/m^3.",
    "Ku2": "Second-order uniaxial magnetocrystalline anisotropy constant in J/m^3.",
    "anisU": "Uniaxial anisotropy easy-axis direction vector.",
    "Kc1": "First-order cubic anisotropy constant in J/m^3.",
    "Kc2": "Second-order cubic anisotropy constant in J/m^3.",
    "Kc3": "Third-order cubic anisotropy constant in J/m^3.",
    "anisC1": "First cubic crystallographic axis vector.",
    "anisC2": "Second cubic crystallographic axis vector.",
    "Dind": "Interfacial Dzyaloshinskii-Moriya interaction constant in J/m^2.",
    "Dbulk": "Bulk Dzyaloshinskii-Moriya interaction constant in J/m^2.",
    "dmi_interface_normal": "Interface normal vector for interfacial DMI.",
    "m0": "Initial reduced magnetization texture on this body.",
    "pbc": "Periodic boundary repeat counts or flags along (x, y, z).",
    "realization": "Numerical realization strategy for demagnetization.",
    "integrator": "Time-integration scheme for LLG / coupled dynamics.",
    "fix_dt": "Fixed integration timestep in seconds.",
    "dt": "Integration or relaxation timestep in seconds (or 'auto' where supported).",
    "dt_initial": "Initial adaptive integration timestep in seconds.",
    "dt_min": "Minimum allowed adaptive timestep in seconds.",
    "dt_max": "Maximum allowed adaptive timestep in seconds.",
    "max_err": "Maximum per-step error tolerance for adaptive time integration.",
    "max_error": "Alias for max_err adaptive integration error tolerance.",
    "gamma": "Gyromagnetic ratio in m/(A*s).",
    "g": "Dimensionless Lande g-factor.",
    "lande_g": "Dimensionless Lande g-factor.",
    "algorithm": "Relaxation or numerical algorithm selection.",
    "tol": "Convergence stopping tolerance.",
    "tolA": "Torque stopping tolerance in A/m.",
    "tolT": "Torque stopping tolerance in Tesla.",
    "max_steps": "Maximum number of solver iterations or steps.",
    "relax_alpha": "Temporary Gilbert damping factor used during relaxation.",
    "duration": "Total simulated physical time duration in seconds.",
    "until": "Target end time or stopping condition for time evolution.",
    "every": "Sampling cadence in seconds (or 'auto').",
    "every_steps": "Sampling cadence measured in solver step intervals.",
    "t_sampling": "Scalar table autosave interval in seconds (or 'auto').",
    "t_sampl": "Scalar table autosave interval in seconds (or 'auto').",
    "quantities": "List of canonical physical quantity identifiers to record.",
    "quantity": "Canonical physical quantity identifier.",
    "hmax": "Maximum finite-element mesh edge length in meters.",
    "hmin": "Minimum finite-element mesh edge length in meters.",
    "maximum_element_size": "Maximum finite-element mesh edge length in meters.",
    "minimum_element_size": "Minimum finite-element mesh edge length in meters.",
    "order": "Finite-element polynomial interpolation order (1 = P1, 2 = P2).",
    "algorithm_2d": "Gmsh 2D surface meshing algorithm identifier.",
    "algorithm_3d": "Gmsh 3D volume meshing algorithm identifier.",
    "growth_rate": "Maximum adjacent element size growth ratio.",
    "maximum_element_growth_rate": "Maximum adjacent element size growth ratio.",
    "optimize": "Enable post-generation mesh quality optimization.",
    "curvature_factor": "Curvature-driven mesh refinement sensitivity factor.",
    "narrow_region_resolution": "Element resolution control across narrow geometric features.",
    "through_thickness_elements": "Target number of finite elements across thin-film thickness.",
    "mesh_strategy": "Meshing strategy (e.g. tetrahedral, swept_prism).",
    "topology": "Domain mesh topology mode.",
    "magnitude": "Field magnitude in Tesla (or x-component when by/bz are given).",
    "bx": "External magnetic flux density x-component in Tesla.",
    "by": "External magnetic flux density y-component in Tesla.",
    "bz": "External magnetic flux density z-component in Tesla.",
    "theta": "Polar inclination angle from +z in degrees.",
    "phi": "Azimuthal angle in the xy-plane in degrees.",
    "temperature": "Thermal bath temperature in Kelvin.",
    "seed": "Deterministic pseudorandom number generator seed.",
    "current": "Electric current in Amperes.",
    "current_density": "Electric current density in A/m^2.",
    "polarization": "Spin polarization efficiency factor (dimensionless).",
    "xi": "Non-adiabatic spin-transfer torque parameter (dimensionless).",
    "J1": "Bilinear interlayer exchange coupling energy per unit area in J/m^2.",
    "spacer_thickness_map": "Optional ru_thickness_map.v1 grid in global XY (m). Interpolate thickness before applying the Ru law.",
    "law": "Inline iec_table.v1 Ru series in m and J/m2. Requires a spacer and excludes J1 and J2.",
    "J2": "Biquadratic interlayer exchange coupling energy per unit area in J/m^2.",
    "inter_exchange": "Direct inter-object exchange stiffness in J/m.",
    "mechanics": "Coupled mechanical / elasticity physics mode for this stage.",
    "mechanical_solver": "Linear solver selection for mechanical elasticity system.",
    "mechanical_scheme": "Time-integration scheme for elastodynamics.",
    "mechanical_layout": "Use lebedev_4grid for small-strain mechanics on the reference FDM CPU in 3D.",
    "mechanical_dt": "Mechanical sub-step or explicit elastodynamics timestep in seconds.",
    "rho_inf": "High-frequency spectral radius for FEM generalized-alpha elastodynamics. The default is 0.8.",
    "rho": "Mass density in kg/m^3.",
    "density_kg_m3": "Mass density in kg/m^3.",
    "E": "Young's elastic modulus in Pascals.",
    "nu": "Dimensionless Poisson's ratio.",
    "C11": "Elastic stiffness tensor component C11 in Pascals.",
    "C12": "Elastic stiffness tensor component C12 in Pascals.",
    "C13": "Elastic stiffness tensor component C13 in Pascals.",
    "C33": "Elastic stiffness tensor component C33 in Pascals.",
    "C44": "Elastic stiffness tensor component C44 in Pascals.",
    "C14": "Elastic stiffness tensor component C14 in Pascals.",
    "B1": "First cubic magnetoelastic coupling constant in J/m^3.",
    "B2": "Second cubic magnetoelastic coupling constant in J/m^3.",
    "B3": "Third hexagonal magnetoelastic coupling constant in J/m^3.",
    "B4": "Fourth hexagonal magnetoelastic coupling constant in J/m^3.",
    "lambda_s": "Isotropic saturation magnetostriction constant (dimensionless).",
    "lambda_100": "Cubic [100] magnetostriction constant (dimensionless).",
    "lambda_111": "Cubic [111] magnetostriction constant (dimensionless).",
    "chirality": "Topological texture winding chirality (+1 or -1).",
    "core_polarity": "Core out-of-plane polarity (+1 or -1).",
    "wall_width": "Domain-wall or skyrmion-wall width parameter in meters.",
    "target": "Target entity, object, or eigenmode selection target.",
    "source": "Source entity, surface, or equilibrium source.",
    "operator": "Operator specification.",
    "damping_policy": "Treatment of Gilbert damping in eigenmode/spectral calculation.",
    "normalization": "Mode or drive normalization convention.",
    "equilibrium_source": "Source of static equilibrium state for linearization.",
    "num_modes": "Number of lowest/nearest eigenmodes to compute.",
    "k_points": "Reciprocal-space wavevector sampling path or points.",
    "enabled": "Enable or disable this feature or stage.",
    "interactive": "Keep the interactive Control Room / live session active.",
    "wait_for_solve": "Block script execution until the triggered solve completes.",
    "show": "Toggle visibility of this layer or overlay.",
    "wireframe": "Render geometry/mesh as wireframe overlay.",
    "active_quantity_id": "Physical quantity ID displayed on this visualization layer.",
    "preset_version": "Version identifier of the analytical texture preset.",
    "faces": "Boundary face selectors (e.g. 'x-', 'x+', 'y-', 'y+', 'z-', 'z+').",
    "path": "Filesystem path to the referenced asset or output artifact.",
    "filepath": "Filesystem path to load from or save to.",
    "filename": "Target file path for persistence.",
    "output_dir": "Output directory path for simulation artifacts.",
}


def _parse_docstring_param_docs(doc: str | None) -> dict[str, str]:
    """Extract parameter descriptions from Google/NumPy-style ``Args:`` / ``Parameters:`` docstrings."""
    if not doc:
        return {}
    out: dict[str, str] = {}
    in_section = False
    current_param: str | None = None
    buf: list[str] = []

    def _flush() -> None:
        nonlocal current_param, buf
        if current_param and buf:
            text = " ".join(s.strip() for s in buf if s.strip()).strip()
            if text:
                out[current_param] = text
        current_param = None
        buf = []

    for raw_line in doc.splitlines():
        stripped = raw_line.strip()
        if re.fullmatch(r"(?:Args|Arguments|Parameters|Attributes|Keyword Arguments)\s*:?", stripped):
            _flush()
            in_section = True
            continue
        if in_section and re.fullmatch(r"(?:Returns|Yields|Raises|Notes|Examples|See Also)\s*:?", stripped):
            _flush()
            in_section = False
            continue
        if not in_section:
            continue
        if not stripped or set(stripped) <= {"-", "="}:
            continue
        m = re.match(r"^\*{0,2}([A-Za-z_][A-Za-z0-9_]*)\s*(?:\([^)]*\))?\s*:\s*(.*)$", stripped)
        if m:
            _flush()
            current_param = m.group(1)
            if m.group(2).strip():
                buf.append(m.group(2).strip())
        elif current_param and (raw_line.startswith(" ") or raw_line.startswith("\t")):
            buf.append(stripped)
    _flush()
    return out


def _infer_param_control(
    name: str,
    ann_str: str | None,
    *,
    unit: str | None,
    choices: list[object],
    choices_ref: str | None,
    allows_numeric_and_auto: bool,
) -> str:
    if allows_numeric_and_auto:
        return "quantity_or_auto" if unit and unit != "1" else "number_or_auto"
    low = (ann_str or "").replace(" ", "").lower()
    if (
        name in {"quantities", "faces", "stage_ids", "tags", "object_ids"}
        or "sequence[str]" in low
        or "list[str]" in low
        or "tuple[str,...]" in low
        or "iterable[str]" in low
    ):
        return "string_list"
    if choices or choices_ref:
        return "select"
    if low in {"bool", "bool|none", "optional[bool]"}:
        return "switch"
    if (
        "tuple[float,float,float]" in low
        or "tuple[int,int,int]" in low
        or "tuple[bool,bool,bool]" in low
        or "vec3" in low
        or (name in {"size", "center", "origin", "position", "axis", "direction", "normal", "anisU", "anisC1", "anisC2", "dmi_interface_normal", "padding", "pbc", "offset", "vector", "displacement", "traction"} and ("tuple" in low or "sequence" in low))
    ):
        return "vec3"
    if "tuple[float,float]" in low or "tuple[int,int]" in low or "vec2" in low:
        return "vec2"
    if name in {"material", "material_ref"} or any(
        tok in low for tok in ("material", "publishedmaterialversion", "elasticmaterial", "magnetoelasticmaterial")
    ):
        if "field" not in low and "override" not in low and "transition" not in low:
            return "material_ref"
    if name in {"m", "m0", "texture"} or "initialmagnetization" in low or "presettexture" in low:
        return "magnetization"
    if "path" in low or name.endswith(("_path", "_file", "_dir")) or name in {"path", "filepath", "filename", "output_dir"}:
        return "file_path"
    if low in {"int", "int|none", "optional[int]"} and not unit:
        return "integer"
    if unit and unit != "1" and not _is_non_numeric_annotation(ann_str):
        return "quantity"
    if any(tok in low for tok in ("float", "int", "real", "number")) and not ("tuple" in low or "sequence" in low or "list" in low):
        return "number"
    if low in {"str", "str|none", "optional[str]"}:
        return "text"
    return "expression"


def _synthesize_param_meaning(
    name: str,
    owner_label: str,
    ann_str: str | None,
    unit: str | None,
    kind: str,
) -> str:
    if kind == "var_positional":
        return f"Additional positional arguments forwarded to {owner_label}."
    if kind == "var_keyword":
        return f"Additional keyword configuration options forwarded to {owner_label}."
    if name in _CANONICAL_PARAM_MEANINGS:
        return _CANONICAL_PARAM_MEANINGS[name]
    readable = name.replace("_", " ").strip()
    if unit and unit != "1":
        return f"{readable.capitalize()} parameter for {owner_label} ({unit})."
    if ann_str:
        return f"{readable.capitalize()} parameter for {owner_label} ({ann_str})."
    return f"{readable.capitalize()} parameter for {owner_label}."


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
) -> tuple[dict[str, dict[str, object]], dict[str, list[object]], set[str]]:
    """Scan all ``SUPPORTED_*``, promoted visualization/meshing sets, ``Enum`` classes, and ``Literal`` aliases."""
    enums: dict[str, dict[str, object]] = {}
    literal_aliases: dict[str, list[object]] = {}
    numeric_union_aliases: set[str] = set()

    promoted_world_constants = {
        "VISUALIZATION_MODE",
        "SURFACE_COLOR_SOURCE",
        "GEOMETRY_SCOPE",
        "VECTOR_DOMAIN",
        "VECTOR_COLOR_MODE",
        "FIELD_COMPONENT",
        "MESH_SIZE_PRESETS",
        "MESH_SIZE_CALIBRATIONS",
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
                    if _annotation_allows_numeric(node.value, literal_aliases, numeric_union_aliases):
                        numeric_union_aliases.add(name)
                    continue
                if not (name.startswith("SUPPORTED_") or name in promoted_world_constants):
                    continue
                values = _eval_choice_collection(node.value, local_sets)
                if values:
                    local_sets[name] = values
                    enums[name] = {
                        "id": name,
                        "values": values,
                        "labels": {str(v): _human_label_for_enum_value(v) for v in values},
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
                            "labels": {str(v): _human_label_for_enum_value(v) for v in vals},
                            "description": _first_summary_line(ast.get_docstring(node))
                            or f"Enum choices from {rel_mod}:{node.lineno}",
                        }

    # Ensure well-known runtime choice sets exist explicitly
    for key, vals, desc in (
        ("ExecutionDevice", ["auto", "cpu", "gpu"], "Requested execution device target."),
        ("BoundaryCorrection", ["none", "volume", "full"], "FDM boundary correction mode."),
        (
            "DemagRealization",
            ["auto", "fft", "exact", "fmm", "hmatrix", "treecode", "fem_open", "fem_periodic", "poisson_robin"],
            "Demagnetization operator realization.",
        ),
        (
            "FemBbPreconditioner",
            ["auto", "none", "jacobi", "amg"],
            "FEM Barzilai-Borwein preconditioner policy.",
        ),
    ):
        enums.setdefault(
            key,
            {
                "id": key,
                "values": vals,
                "labels": {str(v): _human_label_for_enum_value(v) for v in vals},
                "description": desc,
            },
        )

    return enums, literal_aliases, numeric_union_aliases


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
    numeric_union_aliases: set[str],
    enums: dict[str, dict[str, object]],
    source_map_by_owner: dict[tuple[str, str], dict[str, object]],
    source_map_by_param: dict[str, dict[str, object]],
    skip_first: bool,
    extra_param_docs: dict[str, str] | None = None,
) -> list[dict[str, object]]:
    args = fn_node.args
    pos_args = list(args.posonlyargs) + list(args.args)
    if skip_first and pos_args and pos_args[0].arg in {"self", "cls"}:
        pos_args = pos_args[1:]
    pos_only_count = len(args.posonlyargs) - (1 if skip_first and args.posonlyargs and args.posonlyargs[0].arg in {"self", "cls"} else 0)
    pos_defaults_offset = len(pos_args) - len(args.defaults)
    doc_param_docs = _parse_docstring_param_docs(ast.get_docstring(fn_node))
    if extra_param_docs:
        for k, v in extra_param_docs.items():
            doc_param_docs.setdefault(k, v)
    owner_label = owner_candidates[0] if owner_candidates else fn_node.name

    params: list[dict[str, object]] = []

    def _build_one(
        arg: ast.arg,
        kind: str,
        default_node: ast.AST | None,
    ) -> dict[str, object]:
        inner_ann, meta = _extract_param_meta(arg.annotation)
        ann_str = ast.unparse(inner_ann) if inner_ann is not None else None
        # Omitted relaxation still defaults to LLG for the standard formulation.
        if isinstance(default_node, ast.Name) and default_node.id == "_DEFAULT_RELAX_ALGORITHM":
            default_node = ast.Constant("llg_overdamped")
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

        raw_unit = meta.get("unit") or (sm_entry.get("unit") if sm_entry else unit_fallback)
        unit = _normalize_si_unit(raw_unit) if isinstance(raw_unit, str) else None
        if unit == "1" and _is_non_numeric_annotation(ann_str):
            unit = None
        if unit is None and not _is_non_numeric_annotation(ann_str):
            inferred = _INFERRED_SI_UNIT_BY_PARAM.get(arg.arg)
            if inferred is None:
                if arg.arg.endswith("_m"):
                    inferred = "m"
                elif arg.arg.endswith("_s"):
                    inferred = "s"
                elif arg.arg.endswith("_hz"):
                    inferred = "Hz"
                elif arg.arg.endswith("_pa"):
                    inferred = "Pa"
                elif arg.arg.endswith("_deg"):
                    inferred = "deg"
                elif arg.arg.endswith("_rad"):
                    inferred = "rad"
                elif arg.arg.endswith("_apm"):
                    inferred = "A/m"
            if inferred is not None:
                unit = inferred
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
        lit_choices = _extract_literal_values(inner_ann, literal_aliases)
        allows_numeric = _annotation_allows_numeric(inner_ann, literal_aliases, numeric_union_aliases)
        allows_numeric_and_auto = bool(
            allows_numeric and lit_choices and all(str(v) == "auto" for v in lit_choices)
        )
        choices: list[object] = [] if allows_numeric_and_auto else list(lit_choices)
        choices_ref = spec.get("choices_ref")
        if not choices_ref and not allows_numeric_and_auto:
            hint_key = _resolve_scoped_enum_hint(owner_candidates, arg.arg)
            if hint_key is not None and hint_key in enums:
                choices_ref = hint_key
                spec["choices_ref"] = hint_key
            elif ann_str:
                for tok in re.findall(r"[A-Za-z_][A-Za-z0-9_]*", ann_str):
                    if tok in enums and not allows_numeric:
                        choices_ref = tok
                        spec["choices_ref"] = tok
                        break
        if not choices and isinstance(choices_ref, str) and choices_ref in enums:
            choices = list(enums[choices_ref]["values"])  # type: ignore[arg-type]
        if choices:
            spec["choices"] = choices

        if "quantity_id" not in spec and arg.arg in _QUANTITY_ID_BY_PARAM:
            spec["quantity_id"] = _QUANTITY_ID_BY_PARAM[arg.arg]

        if "control" not in spec:
            spec["control"] = _infer_param_control(
                arg.arg,
                ann_str,
                unit=unit,
                choices=choices,
                choices_ref=str(choices_ref) if isinstance(choices_ref, str) else None,
                allows_numeric_and_auto=allows_numeric_and_auto,
            )

        if sm_entry:
            for skey in ("problem_ir", "meaning", "validation"):
                if sm_entry.get(skey):
                    spec[skey] = sm_entry[skey]
        if not spec.get("meaning"):
            spec["meaning"] = doc_param_docs.get(arg.arg) or _synthesize_param_meaning(
                arg.arg, owner_label, ann_str, unit, kind
            )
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
    numeric_union_aliases: set[str],
    enums: dict[str, dict[str, object]],
    source_map_by_owner: dict[tuple[str, str], dict[str, object]],
    source_map_by_param: dict[str, dict[str, object]],
) -> list[dict[str, object]]:
    params: list[dict[str, object]] = []
    doc_param_docs = _parse_docstring_param_docs(ast.get_docstring(cls_node))
    owner_label = owner_candidates[0] if owner_candidates else cls_node.name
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
        raw_unit = meta.get("unit") or (sm_entry.get("unit") if sm_entry else unit_fallback)
        unit = _normalize_si_unit(raw_unit) if isinstance(raw_unit, str) else None
        if unit == "1" and _is_non_numeric_annotation(ann_str):
            unit = None
        if unit is None and not _is_non_numeric_annotation(ann_str):
            inferred = _INFERRED_SI_UNIT_BY_PARAM.get(item.target.id)
            if inferred is None:
                if item.target.id.endswith("_m"):
                    inferred = "m"
                elif item.target.id.endswith("_s"):
                    inferred = "s"
                elif item.target.id.endswith("_hz"):
                    inferred = "Hz"
                elif item.target.id.endswith("_pa"):
                    inferred = "Pa"
                elif item.target.id.endswith("_deg"):
                    inferred = "deg"
                elif item.target.id.endswith("_rad"):
                    inferred = "rad"
                elif item.target.id.endswith("_apm"):
                    inferred = "A/m"
            if inferred is not None:
                unit = inferred
        if isinstance(unit, str) and unit:
            spec["unit"] = unit
        for mkey in ("min", "max", "control", "group", "alias_of", "choices_ref", "scene_field"):
            if meta.get(mkey) is not None:
                spec[mkey] = meta[mkey]
        if meta.get("exclusive_min") is True:
            spec["exclusive_min"] = True
        lit_choices = _extract_literal_values(inner_ann, literal_aliases)
        allows_numeric = _annotation_allows_numeric(inner_ann, literal_aliases, numeric_union_aliases)
        allows_numeric_and_auto = bool(
            allows_numeric and lit_choices and all(str(v) == "auto" for v in lit_choices)
        )
        choices: list[object] = [] if allows_numeric_and_auto else list(lit_choices)
        choices_ref = spec.get("choices_ref")
        if not choices_ref and not allows_numeric_and_auto:
            hint_key = _resolve_scoped_enum_hint(owner_candidates, item.target.id)
            if hint_key is not None and hint_key in enums:
                choices_ref = hint_key
                spec["choices_ref"] = hint_key
            elif ann_str:
                for tok in re.findall(r"[A-Za-z_][A-Za-z0-9_]*", ann_str):
                    if tok in enums and not allows_numeric:
                        choices_ref = tok
                        spec["choices_ref"] = tok
                        break
        if not choices and isinstance(choices_ref, str) and choices_ref in enums:
            choices = list(enums[choices_ref]["values"])  # type: ignore[arg-type]
        if choices:
            spec["choices"] = choices
        if "quantity_id" not in spec and item.target.id in _QUANTITY_ID_BY_PARAM:
            spec["quantity_id"] = _QUANTITY_ID_BY_PARAM[item.target.id]
        if "control" not in spec:
            spec["control"] = _infer_param_control(
                item.target.id,
                ann_str,
                unit=unit,
                choices=choices,
                choices_ref=str(choices_ref) if isinstance(choices_ref, str) else None,
                allows_numeric_and_auto=allows_numeric_and_auto,
            )
        if sm_entry:
            for skey in ("problem_ir", "meaning", "validation"):
                if sm_entry.get(skey):
                    spec[skey] = sm_entry[skey]
        if not spec.get("meaning"):
            spec["meaning"] = doc_param_docs.get(item.target.id) or _synthesize_param_meaning(
                item.target.id, owner_label, ann_str, unit, "positional_or_keyword"
            )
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
        ("A_perp", "float | MaterialParameterField", "J/m", 0.0, False, "scientific_number", "material.A_perp", "Out-of-plane van der Waals interlayer exchange stiffness A_perp in J/m."),
        ("Tc", "float", "K", 0.0, True, "number", "material.Tc", "Scalar Curie temperature Tc in Kelvin."),
        ("Tc_field", "float | MaterialParameterField", "K", 0.0, True, "number", "material.Tc_field", "Spatially varying Curie temperature field Tc(r) in Kelvin."),
        ("alpha", "float | MaterialParameterField", "1", 0.0, False, "number", "material.alpha", "Gilbert damping constant (dimensionless)."),
        ("Dind", "float | MaterialParameterField", "J/m^2", None, False, "scientific_number", "material.Dind", "Interfacial Dzyaloshinskii-Moriya interaction constant or spatial field in J/m^2."),
        ("Dbulk", "float", "J/m^2", None, False, "scientific_number", "material.Dbulk", "Bulk Dzyaloshinskii-Moriya interaction constant in J/m^2."),
        ("dind", "float", "J/m^2", None, False, "scientific_number", "material.Dind", "Alias for interfacial DMI constant Dind in J/m^2."),
        ("dbulk", "float", "J/m^2", None, False, "scientific_number", "material.Dbulk", "Alias for bulk DMI constant Dbulk in J/m^2."),
        ("dmi_interface_normal", "tuple[float, float, float] | MaterialParameterField", "1", None, False, "vec3", "material.dmi_interface_normal", "Unit interface normal vector or curvilinear normal field for interfacial DMI."),
        ("Ku1", "float", "J/m^3", None, False, "scientific_number", "material.Ku1", "First-order uniaxial magnetocrystalline anisotropy constant in J/m^3."),
        ("Ku2", "float", "J/m^3", None, False, "scientific_number", "material.Ku2", "Second-order uniaxial magnetocrystalline anisotropy constant in J/m^3."),
        ("anisU", "tuple[float, float, float] | MaterialParameterField", "1", None, False, "vec3", "material.anisU", "Uniaxial anisotropy easy-axis direction vector or curvilinear normal field."),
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
        if name in _QUANTITY_ID_BY_PARAM:
            entry["quantity_id"] = _QUANTITY_ID_BY_PARAM[name]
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
    attrs["SolidHandle.material"] = {
        "id": "SolidHandle.material",
        "name": "material",
        "owner": "SolidHandle",
        "domain": "geometry_materials",
        "annotation": "ElasticMaterial | PublishedMaterialVersion | None",
        "control": "material_ref",
        "scene_field": "material_ref",
        "summary": "Elastic material preset or library version assigned to this non-magnetic solid.",
    }
    attrs["ObjectRegion.texture"] = {
        "id": "ObjectRegion.texture",
        "name": "texture",
        "owner": "ObjectRegion",
        "domain": "geometry_materials",
        "annotation": "InitialMagnetization | None",
        "unit": "1",
        "quantity_id": "m",
        "control": "magnetization",
        "scene_field": "regions.texture_override",
        "summary": "Region-scoped initial magnetization texture override.",
    }
    return attrs


def build_dsl_schema_v1(repo_root: Path | None = None) -> dict[str, object]:
    """Build the canonical, deterministic ``dsl_schema.v1`` catalog."""
    root = Path(repo_root).resolve() if repo_root is not None else _REPO_ROOT_DEFAULT
    src_root = root / "packages" / "fullmag-py" / "src"

    enums, literal_aliases, numeric_union_aliases = _extract_enums_and_literal_aliases(src_root)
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
        domain_override: str | None = None,
    ) -> None:
        domain = domain_override or _infer_domain(name, owner)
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

    world_class_specs: dict[str, tuple[str, list[str], bool, str | None]] = {
        "StudyBuilder": ("study.", ["study", "build_fn"], False, None),
        "StudyStagesBuilder": ("study.stages.", ["study", "build_fn"], False, "stages"),
        "StudyCouplingsHandle": ("study.couplings.", ["study", "build_fn"], False, "couplings_boundaries"),
        "StudyMeshHandle": ("study.mesh.", ["study", "build_fn"], True, "mesh_workflow"),
        "StudyObjectsMeshHandle": ("study.objects.mesh.", ["study", "build_fn"], False, "mesh_workflow"),
        "StudyUniverseHandle": ("study.universe.", ["study", "build_fn"], True, "mesh_workflow"),
        "StudyAirboxHandle": ("study.airbox.", ["study", "build_fn"], True, "mesh_workflow"),
        "StudyAirboxVisualizationHandle": ("study.airbox.visualization.", ["study", "build_fn"], True, "mesh_workflow"),
        "StudyAcousticDriveRegistry": ("study.acoustic_drives.", ["study", "build_fn"], False, "mechanics"),
        "StudyFieldDriveRegistry": ("study.field_drives.", ["study", "build_fn"], False, "antennas_fields"),
        "StudySimpleAntennaFactory": ("study.add_simpleantenna.", ["study", "build_fn"], False, "antennas_fields"),
        "ScopedSimpleAntennaFactory": ("MagnetHandle.add_simpleantenna.", ["study", "flat", "build_fn"], False, "antennas_fields"),
        "StudyEnergyTermRegistry": ("study.terms.", ["study", "build_fn"], False, "runtime_solver"),
        "MechanicalBoundaryHandle": ("MechanicalBoundaryHandle.", ["study", "flat", "build_fn"], False, "mechanics"),
        "AlphaControl": ("AlphaControl.", ["study", "flat", "build_fn"], False, "couplings_boundaries"),
        "MagnetizationHandle": ("MagnetizationHandle.", ["study", "flat", "build_fn"], False, "geometry_materials"),
        "RegionRegistry": ("RegionRegistry.", ["study", "flat", "build_fn"], False, "geometry_materials"),
        "StudyRegionRegistry": ("study.regions.", ["study", "build_fn"], False, "geometry_materials"),
        "MagnetHandle": ("MagnetHandle.", ["study", "flat", "build_fn"], False, None),
        "GeometryMeshHandle": ("GeometryMeshHandle.", ["study", "flat", "build_fn"], False, "mesh_workflow"),
        "RelaxStageBuilder": ("RelaxStageBuilder.", ["study", "build_fn"], False, "stages"),
        "RunStageBuilder": ("RunStageBuilder.", ["study", "build_fn"], False, "stages"),
        "SolidHandle": ("SolidHandle.", ["study", "flat", "build_fn"], False, None),
    }

    for node in world_tree.body:
        if not isinstance(node, ast.ClassDef) or node.name not in world_class_specs:
            continue
        prefix, surface, include_call, domain_override = world_class_specs[node.name]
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
                    aliases.extend(["MagnetHandle.mesh", "SolidHandle.mesh", "GeometryMeshHandle.__call__"])

            summary = (
                _first_summary_line(ast.get_docstring(fn_node))
                or delegate_docs.get((node.name, mname), "")
                or _FALLBACK_SUMMARIES.get(cmd_id, "")
            )
            params = _params_from_fn_ast(
                fn_node,
                owner_candidates=(cmd_id, f"{node.name}.{mname}", leaf_name),
                literal_aliases=literal_aliases,
                numeric_union_aliases=numeric_union_aliases,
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
                domain_override=domain_override,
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
            numeric_union_aliases=numeric_union_aliases,
            enums=enums,
            source_map_by_owner=source_map_by_owner,
            source_map_by_param=source_map_by_param,
            skip_first=False,
        )
        doc_path = doc_path_by_owner.get(f"fm.{fname}") or doc_path_by_owner.get(fname)
        aliases = [fname]
        if fname == "name":
            aliases.extend(["set_name", "fm.set_name"])
        _register_command(
            cmd_id=cmd_id,
            name=fname,
            owner="fullmag",
            surface=["flat", "study", "build_fn"] if fname == "study" else ["flat"],
            summary=summary,
            aliases=aliases,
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
            numeric_union_aliases=numeric_union_aliases,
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
            domain_override="mesh_workflow",
        )

    # 2. Extract ALL public model classes/constructors/factories exported in fullmag.__all__
    #    (starting with _CORE_MODEL_TARGETS, then auto-discovering every remaining exported symbol).
    parsed_files: dict[str, ast.Module] = {}

    def _get_tree(rel_file: str) -> ast.Module | None:
        fpath = src_root / rel_file
        if not fpath.is_file():
            return None
        if rel_file not in parsed_files:
            parsed_files[rel_file] = ast.parse(fpath.read_text(encoding="utf-8"))
        return parsed_files[rel_file]

    # Static/classmethod constructors commonly emitted by script_builder and authored in scripts
    factory_class_names: frozenset[str] = frozenset(
        {
            "FieldTarget",
            "MonitorTarget",
            "PlanarExtent",
            "PlanarFrame",
            "SurfaceBoundary",
            "FieldOrientation",
            "PiecewiseFieldSchedule",
            "VectorMask",
            "MaterialParameterField",
        }
    )

    def _register_class_or_fn_target(
        rel_file: str,
        cls_name: str,
        *,
        cmd_prefix: str = "fm.",
        owner_name: str = "fullmag",
        domain_override: str | None = None,
    ) -> ast.ClassDef | None:
        tree = _get_tree(rel_file)
        if tree is None:
            return None
        target_node = next(
            (
                n
                for n in tree.body
                if isinstance(n, (ast.ClassDef, ast.FunctionDef)) and n.name == cls_name
            ),
            None,
        )
        if target_node is None:
            return None
        # Skip pure Enum classes already indexed under schema.enums
        if isinstance(target_node, ast.ClassDef):
            base_names = {
                (b.id if isinstance(b, ast.Name) else (b.attr if isinstance(b, ast.Attribute) else ""))
                for b in target_node.bases
            }
            if "Enum" in base_names or "StrEnum" in base_names:
                return None

        cmd_id = f"{cmd_prefix}{cls_name}"
        if cmd_id in commands:
            return target_node if isinstance(target_node, ast.ClassDef) else None
        owner_cands = (cls_name, cmd_id)
        if isinstance(target_node, ast.FunctionDef):
            params = _params_from_fn_ast(
                target_node,
                owner_candidates=owner_cands,
                literal_aliases=literal_aliases,
                numeric_union_aliases=numeric_union_aliases,
                enums=enums,
                source_map_by_owner=source_map_by_owner,
                source_map_by_param=source_map_by_param,
                skip_first=False,
            )
            summary = _first_summary_line(ast.get_docstring(target_node)) or (
                f"Construct or invoke {cmd_id} in the Fullmag Python DSL."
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
                    numeric_union_aliases=numeric_union_aliases,
                    enums=enums,
                    source_map_by_owner=source_map_by_owner,
                    source_map_by_param=source_map_by_param,
                    skip_first=True,
                    extra_param_docs=_parse_docstring_param_docs(ast.get_docstring(cls_node)),
                )
            else:
                params = _params_from_dataclass_ast(
                    cls_node,
                    owner_candidates=owner_cands,
                    literal_aliases=literal_aliases,
                    numeric_union_aliases=numeric_union_aliases,
                    enums=enums,
                    source_map_by_owner=source_map_by_owner,
                    source_map_by_param=source_map_by_param,
                )
            summary = _first_summary_line(ast.get_docstring(cls_node)) or (
                f"Construct a Fullmag {cls_name} model object."
            )
        _register_command(
            cmd_id=cmd_id,
            name=cls_name,
            owner=owner_name,
            surface=["study", "flat", "build_fn"],
            summary=summary,
            aliases=[cls_name] if cmd_prefix == "fm." else [],
            params=params,
            doc_path=doc_path_by_owner.get(cls_name),
            domain_override=domain_override,
        )

        # Register public @classmethod / @staticmethod factory constructors on key model classes
        if cls_node is not None and cls_name in factory_class_names:
            for item in cls_node.body:
                if not isinstance(item, ast.FunctionDef) or item.name.startswith("_"):
                    continue
                if item.name in {"to_ir", "from_ir", "to_dict", "from_dict"}:
                    continue
                is_factory = any(
                    isinstance(d, ast.Name) and d.id in {"classmethod", "staticmethod"}
                    for d in item.decorator_list
                )
                if not is_factory:
                    continue
                fac_id = f"{cmd_id}.{item.name}"
                is_cm = any(isinstance(d, ast.Name) and d.id == "classmethod" for d in item.decorator_list)
                fac_params = _params_from_fn_ast(
                    item,
                    owner_candidates=(fac_id, f"{cls_name}.{item.name}", item.name),
                    literal_aliases=literal_aliases,
                    numeric_union_aliases=numeric_union_aliases,
                    enums=enums,
                    source_map_by_owner=source_map_by_owner,
                    source_map_by_param=source_map_by_param,
                    skip_first=is_cm,
                )
                _register_command(
                    cmd_id=fac_id,
                    name=item.name,
                    owner=cls_name,
                    surface=["study", "flat", "build_fn"],
                    summary=_first_summary_line(ast.get_docstring(item))
                    or f"Construct {cls_name} via {cls_name}.{item.name}.",
                    aliases=[f"{cls_name}.{item.name}"],
                    params=fac_params,
                    doc_path=doc_path_by_owner.get(cls_name),
                    domain_override=domain_override or _infer_domain(cls_name),
                )
        return cls_node

    for rel_file, cls_name in _CORE_MODEL_TARGETS:
        if cls_name not in init_bound_exports:
            continue
        cls_node = _register_class_or_fn_target(rel_file, cls_name)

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
                    numeric_union_aliases=numeric_union_aliases,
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

    # 2b. Auto-discover ALL remaining public symbols in fullmag.__all__ from model/*.py & top-level modules
    _AUTO_DISCOVERY_DIRS_AND_FILES: tuple[tuple[str, str | None], ...] = (
        ("fullmag/model/geometry.py", "geometry_materials"),
        ("fullmag/model/structure.py", "geometry_materials"),
        ("fullmag/model/energy.py", "runtime_solver"),
        ("fullmag/model/study.py", "stages"),
        ("fullmag/model/eigen.py", "stages"),
        ("fullmag/model/dynamics.py", "stages"),
        ("fullmag/model/discretization.py", "mesh_workflow"),
        ("fullmag/model/problem.py", "runtime_solver"),
        ("fullmag/model/execution_profile.py", "runtime_solver"),
        ("fullmag/model/compute_resources.py", "runtime_solver"),
        ("fullmag/model/output_storage.py", "outputs_monitors"),
        ("fullmag/model/outputs.py", "outputs_monitors"),
        ("fullmag/model/planar_monitor.py", "outputs_monitors"),
        ("fullmag/model/constraints.py", "outputs_monitors"),
        ("fullmag/model/absorbing_boundary.py", "couplings_boundaries"),
        ("fullmag/model/couplings.py", "couplings_boundaries"),
        ("fullmag/model/mtj.py", "couplings_boundaries"),
        ("fullmag/model/circuit.py", "couplings_boundaries"),
        ("fullmag/model/mechanics.py", "mechanics"),
        ("fullmag/model/current_transport.py", "transport_spin"),
        ("fullmag/model/spin_transport.py", "transport_spin"),
        ("fullmag/model/spin_torque.py", "transport_spin"),
        ("fullmag/model/antenna.py", "antennas_fields"),
        ("fullmag/model/mask_field_drive.py", "antennas_fields"),
        ("fullmag/model/mask_function.py", "antennas_fields"),
        ("fullmag/model/space_time.py", "antennas_fields"),
        ("fullmag/model/vector_mask.py", "antennas_fields"),
        ("fullmag/model/field_function.py", "geometry_materials"),
        ("fullmag/model/selection.py", "geometry_materials"),
        ("fullmag/model/parameters.py", "runtime_solver"),
        ("fullmag/model/authoring.py", "runtime_solver"),
        ("fullmag/model/physics_scope.py", "runtime_solver"),
        ("fullmag/shapes.py", "geometry_materials"),
        ("fullmag/gpu_selection.py", "runtime_solver"),
        ("fullmag/runtime/simulation.py", "runtime_solver"),
        ("fullmag/runtime/loader.py", "runtime_solver"),
        ("fullmag/init/magnetization.py", "geometry_materials"),
        ("fullmag/init/textures.py", "geometry_materials"),
        ("fullmag/init/state_io.py", "outputs_monitors"),
        ("fullmag/init/preset_eval.py", "geometry_materials"),
        ("fullmag/meshing/mesh_generator.py", "mesh_workflow"),
        ("fullmag/meshing/mesh_controls.py", "mesh_workflow"),
        ("fullmag/analysis/vortex_core.py", "outputs_monitors"),
        ("fullmag/analysis/spatial_fft.py", "outputs_monitors"),
    )
    for rel_file, dom in _AUTO_DISCOVERY_DIRS_AND_FILES:
        tree = _get_tree(rel_file)
        if tree is None:
            continue
        for node in tree.body:
            if not isinstance(node, (ast.ClassDef, ast.FunctionDef)):
                continue
            if node.name.startswith("_") or node.name not in init_all_exports:
                continue
            if node.name in enums:
                continue
            _register_class_or_fn_target(rel_file, node.name, domain_override=dom)

    # 2c. StudyMonitorRegistry (study.monitors.add_planar / items) from model/planar_monitor.py
    pm_tree = _get_tree("fullmag/model/planar_monitor.py")
    if pm_tree is not None:
        for node in pm_tree.body:
            if isinstance(node, ast.ClassDef) and node.name == "StudyMonitorRegistry":
                for item in node.body:
                    if not isinstance(item, ast.FunctionDef) or item.name.startswith("_"):
                        continue
                    mon_id = f"study.monitors.{item.name}"
                    mon_params = _params_from_fn_ast(
                        item,
                        owner_candidates=(mon_id, f"StudyMonitorRegistry.{item.name}", item.name),
                        literal_aliases=literal_aliases,
                        numeric_union_aliases=numeric_union_aliases,
                        enums=enums,
                        source_map_by_owner=source_map_by_owner,
                        source_map_by_param=source_map_by_param,
                        skip_first=True,
                    )
                    _register_command(
                        cmd_id=mon_id,
                        name=item.name,
                        owner="StudyMonitorRegistry",
                        surface=["study", "build_fn"],
                        summary=_first_summary_line(ast.get_docstring(item))
                        or f"Configure {item.name} on study.monitors.",
                        aliases=[f"StudyMonitorRegistry.{item.name}"],
                        params=mon_params,
                        doc_path=doc_path_by_owner.get("PlanarMonitor"),
                        domain_override="outputs_monitors",
                    )

    # 2d. Fluent Geometry operations from _GeometryOps (`.translate`, `.rotate`, `.scale`, `.union`, etc.)
    geom_tree = _get_tree("fullmag/model/geometry.py")
    if geom_tree is not None:
        for node in geom_tree.body:
            if isinstance(node, ast.ClassDef) and node.name == "_GeometryOps":
                for item in node.body:
                    if not isinstance(item, ast.FunctionDef) or item.name.startswith("_"):
                        continue
                    op_id = f"Geometry.{item.name}"
                    op_params = _params_from_fn_ast(
                        item,
                        owner_candidates=(op_id, f"Geometry.{item.name}", item.name),
                        literal_aliases=literal_aliases,
                        numeric_union_aliases=numeric_union_aliases,
                        enums=enums,
                        source_map_by_owner=source_map_by_owner,
                        source_map_by_param=source_map_by_param,
                        skip_first=True,
                    )
                    _register_command(
                        cmd_id=op_id,
                        name=item.name,
                        owner="Geometry",
                        surface=["study", "flat", "build_fn"],
                        summary=_first_summary_line(ast.get_docstring(item))
                        or f"Apply fluent geometry operation .{item.name}(...) on a shape.",
                        aliases=[],
                        params=op_params,
                        doc_path=doc_path_by_owner.get("Box"),
                        domain_override="geometry_materials",
                    )

    # 2e. Public submodule namespaces (fm.fields.*, fm.shapes.*, fm.select.*, fm.couplings.*, fm.mesh.*, fm.antennas.*, fm.live.*)
    _SUBMODULE_NAMESPACES: tuple[tuple[str, str, str, str], ...] = (
        ("fullmag/fields.py", "fm.fields.", "fields", "geometry_materials"),
        ("fullmag/shapes.py", "fm.shapes.", "shapes", "geometry_materials"),
        ("fullmag/select.py", "fm.select.", "select", "geometry_materials"),
        ("fullmag/couplings.py", "fm.couplings.", "couplings", "couplings_boundaries"),
        ("fullmag/antennas.py", "fm.antennas.", "antennas", "antennas_fields"),
        ("fullmag/meshing/mesh_controls.py", "fm.mesh.", "mesh", "mesh_workflow"),
        ("fullmag/live/__init__.py", "fm.live.", "live", "runtime_solver"),
    )
    for rel_file, prefix, ns_owner, dom in _SUBMODULE_NAMESPACES:
        tree = _get_tree(rel_file)
        if tree is None:
            continue
        for node in tree.body:
            if not isinstance(node, ast.FunctionDef) or node.name.startswith("_"):
                continue
            sub_id = f"{prefix}{node.name}"
            if sub_id in commands:
                continue
            sub_params = _params_from_fn_ast(
                node,
                owner_candidates=(sub_id, f"{ns_owner}.{node.name}", node.name),
                literal_aliases=literal_aliases,
                numeric_union_aliases=numeric_union_aliases,
                enums=enums,
                source_map_by_owner=source_map_by_owner,
                source_map_by_param=source_map_by_param,
                skip_first=False,
            )
            _register_command(
                cmd_id=sub_id,
                name=node.name,
                owner=ns_owner,
                surface=["study", "flat", "build_fn"],
                summary=_first_summary_line(ast.get_docstring(node))
                or f"Invoke {sub_id} helper in the Fullmag Python DSL.",
                aliases=[f"{ns_owner}.{node.name}"],
                params=sub_params,
                doc_path=doc_path_by_owner.get(sub_id),
                domain_override=dom,
            )

    # Also register fm.fields.function (re-exported in fields.py from model/field_function.py)
    ff_tree = _get_tree("fullmag/model/field_function.py")
    if ff_tree is not None:
        for node in ff_tree.body:
            if isinstance(node, ast.FunctionDef) and node.name == "function":
                ff_params = _params_from_fn_ast(
                    node,
                    owner_candidates=("fm.fields.function", "fields.function", "function"),
                    literal_aliases=literal_aliases,
                    numeric_union_aliases=numeric_union_aliases,
                    enums=enums,
                    source_map_by_owner=source_map_by_owner,
                    source_map_by_param=source_map_by_param,
                    skip_first=False,
                )
                _register_command(
                    cmd_id="fm.fields.function",
                    name="function",
                    owner="fields",
                    surface=["study", "flat", "build_fn"],
                    summary=_first_summary_line(ast.get_docstring(node))
                    or "Create a spatially varying field from an analytical Python function.",
                    aliases=["fields.function"],
                    params=ff_params,
                    domain_override="geometry_materials",
                )

    # 2f. PublishedMaterialVersion conversion helpers (`fm.materials.<family>.<version>.to_*`)
    mat_ver_tree = _get_tree("fullmag/_material_versions.py")
    if mat_ver_tree is not None:
        for node in mat_ver_tree.body:
            if isinstance(node, ast.ClassDef) and node.name == "PublishedMaterialVersion":
                for item in node.body:
                    if not isinstance(item, ast.FunctionDef) or item.name.startswith("_"):
                        continue
                    is_prop = any(isinstance(d, ast.Name) and d.id == "property" for d in item.decorator_list)
                    if is_prop:
                        continue
                    mv_id = f"PublishedMaterialVersion.{item.name}"
                    mv_params = _params_from_fn_ast(
                        item,
                        owner_candidates=(mv_id, item.name),
                        literal_aliases=literal_aliases,
                        numeric_union_aliases=numeric_union_aliases,
                        enums=enums,
                        source_map_by_owner=source_map_by_owner,
                        source_map_by_param=source_map_by_param,
                        skip_first=True,
                    )
                    _register_command(
                        cmd_id=mv_id,
                        name=item.name,
                        owner="PublishedMaterialVersion",
                        surface=["study", "flat", "build_fn"],
                        summary=_first_summary_line(ast.get_docstring(item))
                        or f"Convert a Material Library entry via .{item.name}().",
                        aliases=[],
                        params=mv_params,
                        domain_override="geometry_materials",
                    )

    # 3. Extract ALL 21 texture.* presets from `class texture:` in fullmag/init/textures.py
    #    plus PresetTexture fluent transformation methods.
    tex_tree = _get_tree("fullmag/init/textures.py")
    if tex_tree is not None:
        for node in tex_tree.body:
            if isinstance(node, ast.ClassDef) and node.name == "texture":
                for item in node.body:
                    if not isinstance(item, ast.FunctionDef) or item.name.startswith("_"):
                        continue
                    cmd_id = f"fm.texture.{item.name}"
                    params = _params_from_fn_ast(
                        item,
                        owner_candidates=(f"texture.{item.name}", cmd_id, item.name),
                        literal_aliases=literal_aliases,
                        numeric_union_aliases=numeric_union_aliases,
                        enums=enums,
                        source_map_by_owner=source_map_by_owner,
                        source_map_by_param=source_map_by_param,
                        skip_first=False,
                    )
                    _register_command(
                        cmd_id=cmd_id,
                        name=item.name,
                        owner="texture",
                        surface=["study", "flat", "build_fn"],
                        summary=_first_summary_line(ast.get_docstring(item))
                        or f"Construct a {item.name} initial magnetization texture preset.",
                        aliases=[f"texture.{item.name}"],
                        params=params,
                        doc_path=doc_path_by_owner.get(f"texture.{item.name}"),
                        domain_override="geometry_materials",
                    )
            elif isinstance(node, ast.ClassDef) and node.name == "PresetTexture":
                for item in node.body:
                    if not isinstance(item, ast.FunctionDef) or item.name.startswith("_") or item.name in {"to_ir", "copy"}:
                        continue
                    pt_id = f"PresetTexture.{item.name}"
                    pt_params = _params_from_fn_ast(
                        item,
                        owner_candidates=(pt_id, item.name),
                        literal_aliases=literal_aliases,
                        numeric_union_aliases=numeric_union_aliases,
                        enums=enums,
                        source_map_by_owner=source_map_by_owner,
                        source_map_by_param=source_map_by_param,
                        skip_first=True,
                    )
                    _register_command(
                        cmd_id=pt_id,
                        name=item.name,
                        owner="PresetTexture",
                        surface=["study", "flat", "build_fn"],
                        summary=_first_summary_line(ast.get_docstring(item))
                        or f"Transform or map a magnetization PresetTexture via .{item.name}(...).",
                        aliases=[],
                        params=pt_params,
                        domain_override="geometry_materials",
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
