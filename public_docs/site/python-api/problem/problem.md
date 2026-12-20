---
title: Problem
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-problem-problem)=
# Problem

(python-api-problem-problem-problem-statement)=
## Contract

When you load a study, `Problem` collects its objects, interactions, constraints, mesh and solver settings. Inspect `PhysicsGraph` to see the dependencies between model components. `ParameterDefinition`, `ParameterExpression` and `ParameterValue` describe parameters and units. `ComponentDefinition` and `ModelDefinition` describe how the components fit together.

`ParameterDefinition`, `ParameterExpression` and `ParameterValue` describe
parameters and their units. `ComponentDefinition` and `ModelDefinition`
describe how the components fit together.

(python-api-problem-problem-governing-equations)=
## Governing equations

Each active module supplies its own equations, sign conventions, units
and boundary conditions. See {doc}`../../physics/interactions/index`
for the individual terms.

(python-api-problem-problem-symbols-and-si-units)=
## Symbols and SI units

Each nested module retains its declared SI units. Names, IDs, policies, selections, activation
rules, graph edges, and runtime choices are dimensionless semantic/provenance data ($1$).

(python-api-problem-problem-assumptions-and-validity)=
## Assumptions and validity

At least one magnet and one active interaction/material anisotropy are required. Exactly one
canonical study or a compatible legacy dynamics/output route must be supplied. All named graph,
selection, constraint, torque, transport, geometry, material, stage, and interface references are
validated before execution.

(python-api-problem-problem-frozen-spins)=
## Frozen-spins constraints (`FrozenSpins`)

`Problem.magnetization_constraints` carries `FrozenSpins` intent as typed contract data that remains explicit through to planning rather than being flattened prematurely into backend masks:

- `selector`: geometry, object, or region selection defining the frozen domain.
- `membership`: static freeze or snapshot-at-activation behavior.
- `reference`: orientation source mode (`capture_current_at_activation`, `initial_state`, or `explicit_field_asset`).
- `stage_ids` / `activation`: stage-scoped applicability controls.

Constraint definitions are validated before planning; unsupported runtime or lane combinations fail closed rather than silently rewriting intent.

### Validation and helper entrypoints

- `class FrozenSpins` (`packages/fullmag-py/src/fullmag/model/constraints.py`): validates inputs in `__init__` and normalizes `reference` and `activation`.
- `ObjectRegion.freeze_spins` (`packages/fullmag-py/src/fullmag/model/structure.py`): constructs `FrozenSpins` for a region (`in_region_selection`).
- `Ferromagnet.freeze_spins` (`packages/fullmag-py/src/fullmag/model/structure.py`): constructs `FrozenSpins` for an object (`in_object_selection`), requiring `object_id`.
- `class Problem` (`packages/fullmag-py/src/fullmag/model/problem.py`): serializes constraints into `ProblemIR`.

### Authoring `FrozenSpins` constraints

```python
from fullmag.model.constraints import FrozenSpins
from fullmag.model.selection import in_object_selection

constraint = FrozenSpins(
    id="film_frozen_capture",
    selector=in_object_selection("film"),
    reference="capture_current_at_activation",
    membership="snapshot_at_activation",
    stage_ids=("run",),
    empty_selection="error",
    inactive_selection="warn_and_intersect",
)
```

### Functions and arguments

| Function | Arguments |
|---|---|
| `FrozenSpins.__init__(*, id, selector, name=None, enabled=True, reference="capture_current_at_activation", membership=None, activation=None, stage_ids=None, empty_selection="error", inactive_selection="warn_and_intersect")` | Full source contract with policy validation and defaults. |
| `ObjectRegion.freeze_spins(*, id=None, name=None, enabled=True, reference="capture_current_at_activation", membership=None, activation=None, stage_ids=None, empty_selection="error", inactive_selection="warn_and_intersect")` | Region helper: default `id` is `<region_id>_frozen`; selector is `in_region_selection`. |
| `Ferromagnet.freeze_spins(*, id, name=None, enabled=True, reference="capture_current_at_activation", membership=None, activation=None, stage_ids=None, empty_selection="error", inactive_selection="warn_and_intersect")` | Object helper: selector is `in_object_selection`; requires explicit `object_id`. |
| `Problem(..., magnetization_constraints=(...))` | Carries constraints into the problem-level field and into IR (`ProblemIR`). |

(python-api-problem-problem-python-api)=
## Python API

| Python | Type | Default | SI unit | Meaning / validation | ProblemIR |
|---|---|---|---|---|---|
| `Problem.name` | `str` | required | $1$ | non-empty problem identity | `problem_meta.name` |
| `Problem.magnets` | `Sequence[Ferromagnet]` | required | mixed | non-empty magnetic objects with unique identities | `magnets` and owned geometry/material records |
| `Problem.energy` | `Sequence[EnergyTerm]` | required | mixed | interaction list; duplicate legality checked | `energy_terms` |
| `Problem.study` | study or `None` | `None` | mixed | canonical study; conflicts with incompatible legacy route | `study` |
| `Problem.dynamics` | `LLG \| None` | `None` | mixed | legacy dynamics input | `study.dynamics` after normalization |
| `Problem.outputs` | sequence or `None` | `None` | mixed | legacy outputs requiring legacy dynamics | `study.sampling.outputs` |
| `Problem.discretization` | `DiscretizationHints \| None` | `None` | mixed | FDM/FEM/hybrid authoring hints | `backend_policy.discretization_hints` |
| `Problem.description` | `str \| None` | `None` | $1$ | optional human description | `problem_meta.description` |
| `Problem.runtime` | `RuntimeSelection` | factory default | $1$ | requested backend/device/precision/mode | `backend_policy` and runtime metadata |
| `Problem.runtime_metadata` | mapping | `{}` | $1$ | user/runtime provenance | `problem_meta.runtime_metadata` |
| `Problem.auxiliary_geometries` | sequence | `()` | mixed | nonmagnetic/helper geometries | `geometry.entries` |
| `Problem.auxiliary_geometry_roles` | mapping | `{}` | $1$ | role mapping; unknown geometry rejected | `geometry.entries[].type` |
| `Problem.current_modules` | sequence | `()` | mixed | current and Oersted source modules | `current_modules` |
| `Problem.field_drives` | sequence | `()` | mixed | regional/time-dependent field drives | `field_drives` |
| `Problem.mask_field_drives` | sequence | `()` | mixed | hand-written mask antennas (`mask_field_drive.v1`) | `mask_field_drives` |
| `Problem.couplings` | sequence | `()` | mixed | explicit coupling graph | `couplings` |
| `Problem.monitors` | sequence | `()` | mixed | planar monitor definitions | `planar_monitors` |
| `Problem.excitation_analysis` | analysis or `None` | `None` | mixed | optional excitation analysis | `excitation_analysis` |
| `Problem.geometry_asset_cache` | mapping | `{}` | $1$ | internal deterministic asset cache | generated `geometry_assets` |
| `Problem.spin_torque` | legacy torque or `None` | `None` | mixed | legacy single-torque input; exclusive with canonical list | normalized torque modules |
| `Problem.spin_torques` | sequence | `()` | mixed | canonical torque modules | `spin_torque_modules` / study runtime contract |
| `Problem.spin_torque_activation` | mapping | `{}` | $1$ | stage-local activation; unknown IDs rejected | stage torque activation |
| `Problem.spin_transports` | sequence | `()` | mixed | canonical spin drift-diffusion modules | `spin_transport_modules` |
| `Problem.temperature` | `float \| None` | `None` | $\mathrm{K}$ | non-negative compatibility temperature; thermal-term consistency checked | `temperature` |
| `Problem.thermodynamics` | `Thermodynamics \| None` | `None` | mixed | optional Callen-Callen / Kuz'min thermodynamic scaling law and paramagnetic zero-Ms masking policy | `thermodynamics` |
| `Problem.elastic_materials` | sequence | `()` | mixed | elastic constitutive records | `elastic_materials` |
| `Problem.elastic_bodies` | sequence | `()` | mixed | elastic body assignments | `elastic_bodies` |
| `Problem.magnetostriction_laws` | sequence | `()` | mixed | magnetostriction laws | `magnetostriction_laws` |
| `Problem.mechanical_bcs` | sequence | `()` | mixed | mechanical boundary conditions | `mechanical_bcs` |
| `Problem.mechanical_interfaces` | `Sequence[SchoenbergInterface]` | `()` | mixed | compliant Schoenberg linear-slip acoustic interfaces between distinct elastic objects (unique IDs and object pairs) | `mechanical_interfaces` |
| `Problem.mechanical_loads` | sequence | `()` | mixed | mechanical loads | `mechanical_loads` |
| `Problem.elasticity_modules` | `Sequence[ObjectElasticityModule]` | `()` | mixed | object-scoped multidomain linear elasticity modules (unique IDs and object bindings) | `elasticity_modules` |
| `Problem.magnetoelastic_modules` | `Sequence[ObjectMagnetoelasticModule]` | `()` | mixed | object-scoped ferromagnet magnetoelastic coupling modules (FM objects only) | `magnetoelastic_modules` |
| `Problem.piezoelectric_modules` | `Sequence[ObjectPiezoelectricModule]` | `()` | mixed | object-scoped linear piezoelectric modules (validates finite e_{kI}, SPD epsilon^S, requires owner elasticity) | `piezoelectric_modules` |
| `Problem.electric_bcs` | `Sequence[ElectricBoundary]` | `()` | mixed | quasi-electrostatic / piezoelectric boundary conditions and IDT voltage drives | `electric_bcs` |
| `Problem.solids` | `Sequence[NonMagneticSolid]` | `()` | mixed | non-magnetic elastic/piezoelectric solid domains with optional ElasticMaterial or PiezoelectricMaterial auto-deriving ObjectElasticityModule and ObjectPiezoelectricModule | `physics_objects` |
| `Problem.acoustic_drives` | `Sequence[AcousticDrive]` | `()` | mixed | IDT, picosecond laser, and harmonic surface acoustic drives | `acoustic_drives` |
| `Problem.equilibrium_mechanical_state` | `EquilibriumMechanicalState \| None` | `None` | mixed | optional certified equilibrium mechanical state handoff from quasistatic relaxation | `equilibrium_mechanical_state` |
| `Problem.selections` | `Sequence[SelectionDefinition]` | `()` | $1$ | unique definitions; reference existence, cycles, and complexity validated | canonical selection definitions |
| `Problem.magnetization_constraints` | `Sequence[FrozenSpins]` | `()` | $1$ | typed constraints; selection/object/region/stage references validated | canonical magnetization constraints |
| `Problem.parameters` | `ParameterLibrary \| None` | `None` | mixed | optional versioned SI-normalized authoring parameter library; resolved at construction (unknown references, cycles, dimension conflicts rejected), lowered as authoring metadata only | `parameters` |
| `Problem.pbc` | `FdmPbc \| tuple[bool,bool,bool] \| None` | `None` | $1$ | requested periodic axes and demag policy | `backend_policy.pbc` |


### Antenna collections and auxiliary-object identity

Containers and identifiers are dimensionless; physical parameters of nested objects retain their own
SI units ($\mathrm{m}$, $\mathrm{A}$, $\mathrm{T}$, $\mathrm{Hz}$, $\mathrm{s}$). The table below
does not alter their normalization and does not imply solver execution on all lanes.

| Python | Type | Default | SI | Construction validation | Meaning | Support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `Problem.auxiliary_geometry_names` | `Mapping[str, str]` | `{}` | $1$ | Keys must identify existing auxiliary geometry and labels must be nonempty | Editable auxiliary-object display labels | Shared FDM/FEM CPU/GPU authoring | `physics_objects[].name and physics_graph.objects[].name` |
| `Problem.auxiliary_geometry_object_ids` | `Mapping[str, str]` | `{}` | $1$ | non-empty names and IDs; keys belong to auxiliary_geometry_roles; unique object_ids across magnets | immutable auxiliary-entity identity, independent of display name | shared FDM/FEM CPU/GPU authoring; execution follows explicit capabilities | `physics_objects[].object_id` |
| `Problem.antenna_port_modes` | `Sequence[AntennaPortMode]` | `()` | $1$ | AntennaPortMode entries; unique id within collection | port current-basis declarations without automatic solve | shared FDM/FEM CPU/GPU authoring; execution follows explicit capabilities | `antenna_port_modes` |
| `Problem.antenna_field_solve_stages` | `Sequence[AntennaFieldSolveStage]` | `()` | $1$ | AntennaFieldSolveStage entries; unique id within collection | field-solve declarations separated from explicit stage action | shared FDM/FEM CPU/GPU authoring; execution follows explicit capabilities | `antenna_field_solve_stages` |
| `Problem.antenna_target_projections` | `Sequence[AntennaTargetProjection]` | `()` | $1$ | AntennaTargetProjection entries; unique id within collection | requested basis projections onto a selected target | shared FDM/FEM CPU/GPU authoring; execution follows explicit capabilities | `antenna_target_projections` |
| `Problem.solved_antenna_drives` | `Sequence[SolvedAntennaDrive]` | `()` | $1$ | SolvedAntennaDrive entries; unique id within collection | time-domain consumption of a previously solved basis | shared FDM/FEM CPU/GPU authoring; execution follows explicit capabilities | `solved_antenna_drives` |
| `Problem.antenna_spectrum_requests` | `Sequence[AntennaSpectrumRequest]` | `()` | $1$ | AntennaSpectrumRequest entries; unique id within collection | source-spectrum requests rather than magnetization response | shared FDM/FEM CPU/GPU authoring; execution follows explicit capabilities | `antenna_spectrum_requests` |

`Problem.__post_init__` rejects wrong element types and duplicate `id` values. This is not a full
preflight of cross-references between port, solve, projection, and drive declarations: the
IR/planner/runtime boundary must verify that before execution. A valid collection type alone must
never be treated as a solved or available basis.

`auxiliary_geometry_names` maps an auxiliary geometry key to an editable display label.
The label defaults to the geometry key. Changing a label preserves the object and geometry IDs.

`auxiliary_geometry_object_ids` maps an auxiliary geometry key to an immutable `object_id`; keys must appear
in `auxiliary_geometry_roles`. When omitted, the serializer preserves the `object_id = name`
compatibility fallback. In each `physics_objects[]` entry, `name` stays a separate field,
`geometry_id` references the geometry, and `type` comes from the explicit role. Antenna type or
name never triggers current transport, field solve, projection, or LLG dynamics. An ID dictionary
alone does not create a `physics_objects` record: a record is emitted only for a declared role.

The five collections serialize via `value.to_ir()` to identically named IR fields. Registering a
field-solve declaration is not a stage action: a dedicated stage-first workflow must invoke it
explicitly. A source spectrum is not evidence of an excited magnetization wavevector response; that
requires a separate magnetization analysis.

### Multilayer MTJ interface and circuit collections

Containers and identifiers are dimensionless ($1$); physical parameters of nested MTJ interface and
circuit objects retain their declared SI units ($\mathrm{J\,m^{-2}}$, $\mathrm{J\,V^{-1}\,m^{-1}}$,
$\Omega\,\mathrm{m^2}$, $\Omega$, $\mathrm{F}$, $\mathrm{H}$, $\mathrm{A}$, $\mathrm{V}$, $\mathrm{Hz}$).
Authoring in `Problem` preserves requested intent separately from planner capability resolution and
does not imply execution on unsupported lanes.

| Python | Type | Default | SI | Construction validation | Meaning | Support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `Problem.exchange_bias_interfaces` | `Sequence[ExchangeBiasInterface]` | `()` | $1$ | ExchangeBiasInterface entries; unique id within collection; target_object_id must match a magnet | interfacial unidirectional exchange-bias pinning modules | shared FDM/FEM CPU/GPU authoring; execution follows explicit multilayer FDM FP64 capabilities | `exchange_bias_interfaces` |
| `Problem.interfacial_anisotropies` | `Sequence[InterfacialAnisotropy]` | `()` | $1$ | InterfacialAnisotropy entries; unique id within collection; target_object_id must match a magnet | interfacial PMA and optional VCMA surface anisotropy modules | shared FDM/FEM CPU/GPU authoring; execution follows explicit multilayer FDM FP64 capabilities | `interfacial_anisotropies` |
| `Problem.tunnel_barriers` | `Sequence[TunnelBarrierInterface]` | `()` | $1$ | TunnelBarrierInterface entries; unique id within collection | sharp MgO tunnel-barrier conductance, torkance, and breakdown modules | shared FDM/FEM CPU/GPU authoring; execution follows explicit multilayer FDM FP64 capabilities | `tunnel_barriers` |
| `Problem.external_circuits` | `Sequence[ExternalCircuit]` | `()` | $1$ | ExternalCircuit entries; unique id within collection; tunnel_barrier_id references an authored barrier | lumped external circuit, bias-tee, RF generator, and field-line coupling modules | shared FDM/FEM CPU/GPU authoring; execution follows explicit multilayer FDM FP64 capabilities | `external_circuits` |

### Physics graph (`PhysicsGraph` and `build_physics_graph`)

`packages/fullmag-py/src/fullmag/model/physics_scope.py` exposes the deterministic multiphysics
dependency graph lowered into `physics_graph` inside `ProblemIR`:

| Symbol | Signature / enum values | Role | ProblemIR |
| --- | --- | --- | --- |
| `fm.PhysicsActivation` | `str` enum: `configured`, `active`, `inactive`, `blocked`, `unsupported`, `unresolved` | Activation state of a physics module or dependency edge | `physics_graph.modules[].activation`, `physics_graph.edges[].status` |
| `fm.PhysicsScope` | `(kind, object_id=None, region_id=None, object_ids=(), side_a=None, side_b=None, reason=None, source_path=None)` | Typed target scope (object, region, pair, or boundary side) to which a module applies | `physics_graph.modules[].applies_to[]` |
| `fm.PhysicsModule` | `(id, kind, applies_to, solve_domain, depends_on, activation, authored_state, capability, source_path, family_payload)` | Typed node describing one authored physics module, its solve domain, capability status, and payload | `physics_graph.modules[]` |
| `fm.PhysicsEdge` | `(kind, source_id, target_id, status)` | Directed dependency edge between physics modules | `physics_graph.edges[]` |
| `fm.PhysicsGraph` | `(modules=(), edges=(), objects=(), schema_version='physics_graph.v1', scene_revision=0)` | Versioned snapshot of authored physics modules, edges, and object summaries | `physics_graph` |
| `fm.build_physics_graph` | `(problem) -> PhysicsGraph` | Deterministically constructs a `PhysicsGraph` from a `Problem` instance | `physics_graph` |

### Parameter library (`ParameterDefinition`, `ParameterExpression`, `ParameterValue`)

`packages/fullmag-py/src/fullmag/model/parameters.py` provides versioned, dimension-checked SI
authoring parameters attached via `Problem.parameters`:

| Symbol | Signature / methods | Role | ProblemIR |
| --- | --- | --- | --- |
| `fm.ParameterValue` | `(value_si: float, dimension: str)` | Resolved SI numeric value paired with its canonical physical dimension string | `parameters.resolved` |
| `fm.ParameterExpression` | Base expression AST with `constant(...)`, `reference(...)`, `evaluate(...)`, `dimension(...)`, `references()`, `to_ir()`, `from_ir(...)` | Serializable arithmetic/unit expression referencing other parameters without arbitrary Python execution | `parameters.definitions[].expression` |
| `fm.ParameterDefinition` | `(name: str, expression: ParameterExpression, display_unit: str \| None = None, description: str \| None = None)` | Named parameter entry validated for cycles, unknown references, and dimensional consistency | `parameters.definitions[]` |

### Structured authoring records (`ComponentDefinition` and `ModelDefinition`)

`packages/fullmag-py/src/fullmag/model/authoring.py` provides schema-versioned component and
multi-component model records used by canonical round-trip tooling:

| Symbol | Signature | Role | Schema version |
| --- | --- | --- | --- |
| `fm.ComponentDefinition` | `(component_id, name, geometry, material_ref, region_ids=(), material_parameter_assignment_ids=(), physics_assignment_ids=(), initial_state=None, mesh_recipe=None, schema_version='component_definition.v1')` | Self-contained object authoring record binding geometry, material reference, regions, fields, initial state, and mesh recipe | `component_definition.v1` |
| `fm.ModelDefinition` | `(model_id, name, components, physics_configurations, couplings=(), discretization=None, parameters=None, parameter_numerical_sha256=None, schema_version='authoring_model.v1')` | Aggregate multi-component authoring model carrying physics configurations, couplings, discretization, and parameter digest | `authoring_model.v1` |

### Authoring boundary matrix

| Solver | Device | Aggregate contract | Execution qualification |
|---|---|---|---|
| FDM | CPU | shared typed graph and lowering | separate projection/import and LLG qualification |
| FDM | GPU | shared typed graph and lowering | separate CUDA qualification; no CPU fallback |
| FEM | CPU | shared typed graph and lowering | separate native solve, projection, and time evolution |
| FEM | GPU | shared typed graph and lowering | CPU precompute is not GPU solve; device consumption has separate gates |

Source: `packages/fullmag-py/src/fullmag/model/problem.py`, `class Problem` (`__post_init__`
validation and `to_ir` lowering). Field physics and realizations are documented in the
[CPW antenna reference](/python-api/current-and-excitations/cpw-antenna), not in this aggregate API page.

### Canonical stage-first authoring

```python
# %% Build a Problem through the public study API
import fullmag as fm

study = fm.study("problem_api_example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(cell_size=(2e-9, 2e-9, 2e-9))
film = study.geometry(fm.Box(40e-9, 20e-9, 4e-9), name="film")
film.Ms = 8.0e5
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
study.exchange()
study.stages.add_run(stage_id="run", until=1e-12)
```

(python-api-problem-problem-problem-ir)=
## ProblemIR

The excerpt below comes from lowering the example `study` through the repository loader without
running a solver. Because no antenna collection is declared, each collection stays empty and no
automatic field solve or RF drive appears. The `physics_objects` field is omitted when no auxiliary
roles are declared. This is an excerpt rather than a complete problem snapshot.

```json
{
  "antenna_port_modes": [],
  "antenna_field_solve_stages": [],
  "antenna_target_projections": [],
  "solved_antenna_drives": [],
  "antenna_spectrum_requests": []
}
```

Requested intent remains distinct from planner resolution and execution evidence. The serializer
preserves selections, `physics_graph`, parameters, and frozen-spin constraints as typed graph data;
it must not flatten them to backend masks before planning.

(python-api-problem-problem-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

Requested intent preserves module identities, signs, units, formula/operator versions, selection
graphs, constraint policies, stage activation, and requested runtime. Resolved execution records
the chosen planner realization, concrete meshes/masks, solver, device, precision, and capability
decisions without replacing requested intent. Validation errors reject unknown references, cycles,
duplicates, malformed data, and stale source identities. Unsupported combinations fail closed and
are not silently omitted, converted, or executed on a fallback lane.

(python-api-problem-problem-discrete-realization)=
## Discrete realization

Planners resolve the same `ProblemIR` into FDM/FEM and CPU/GPU execution plans. Representation in
`Problem` is not evidence that every nested module executes on every lane.

(python-api-problem-problem-implementation-mapping)=
## Implementation mapping

- `packages/fullmag-py/src/fullmag/model/problem.py`, `class Problem`, owns aggregate validation,
  legacy migration, canonical lowering, geometry assets, selections, constraints, and multiphysics
  reference integrity.
- `packages/fullmag-py/src/fullmag/model/physics_scope.py` owns `PhysicsGraph`, `PhysicsModule`,
  `PhysicsEdge`, `PhysicsScope`, `PhysicsActivation`, and `build_physics_graph`.
- `packages/fullmag-py/src/fullmag/model/parameters.py` owns `ParameterDefinition`,
  `ParameterExpression`, and `ParameterValue`.
- `packages/fullmag-py/src/fullmag/model/authoring.py` owns `ComponentDefinition` and
  `ModelDefinition`.

(python-api-problem-problem-validation)=
## Validation

The documentation ownership test compares this inventory with the live constructor
signature. Runtime qualification remains module- and lane-specific.

(python-api-problem-problem-limitations)=
## Limitations

Some fields are compatibility or internal build inputs. The stage-first API should remain the
primary user surface while direct construction stays fully documented for reproducibility.

(python-api-problem-problem-scientific-bibliography)=
## Scientific bibliography

For background on micromagnetic discretization and constraints, see the following references.

1. C. Abert, “Micromagnetics and spintronics: models and numerical methods,” *European Physical Journal B* **92**, 120 (2019), [doi:10.1140/epjb/e2019-90599-6](https://doi.org/10.1140/epjb/e2019-90599-6).

## Control Room support

Status: Control Room authors a study, objects, couplings, and `FrozenSpins` constraints and lowers them to `ProblemIR`; direct standalone `Problem`/`ProblemIR` editing remains Python-only.

| Python/API surface | Control Room path | Status | Transaction |
|---|---|---|---|
| `Problem.magnetization_constraints` (`FrozenSpins`) | `Model Explorer -> Physics / Constraints -> Frozen Spins` (`FrozenSpinsInspectorPanel`, `SelectionExpressionBuilder`) | `partial` | `runAuthoringMutationWithHistory` on `scene_revision`; `FrozenSpinsOverlay` viewport preview |
| `Problem.couplings` & `Problem.field_drives` | `Model Explorer -> Physics -> Couplings / Drives` (`CouplingInspectorPanel`, `RegionalFieldDrivePanel`) | `partial` | `runAuthoringMutationWithHistory` via `MODEL_COUPLINGS_RESOURCE_KEY` / scene deltas |
| `Problem.antenna_*` / `solved_antenna_drives` | `Model Explorer -> Physics Objects -> <antenna>` (`AntennaObjectPanel`, `AntennaFieldSolveAuthoring`) | `partial` | `runAuthoringMutationWithHistory` with pre-solved basis overlays |
| Standalone `Problem` aggregate constructor / raw IR parameters without UI fields | `No standalone Control Room route` | `Python-only` | Authored in Python |

```{image} /_static/images/ui/inspector-physics-couplings-frozen-spins.png
:alt: Control Room Frozen Spins constraint inspector showing frz_edge_pin, Left Edge Pinning, and In region selection for reg_pinning_ring on obj_yig_film
:align: center
:width: 100%
```

Standalone `Problem`/`ProblemIR` authoring and aggregate parameters without inspector panels remain Python-only.
See [Control Room capability register](/frontend/capability-register) and [Physics, Couplings & Frozen Spins Inspectors](/frontend/inspectors/physics-antennas-and-transport).
Frontend source owners: `apps/control-room/src/modules/inspector/panels/StudyInspectorPanel.tsx` (`StudyInspectorPanel`), `FrozenSpinsInspectorPanel`, and `CouplingInspectorPanel`.

(python-api-problem-problem-source-code-index)=
## Source-code index

| Claim | Path | Stable symbol | Responsibility | Evidence |
|---|---|---|---|---|
| aggregate API and IR | [`packages/fullmag-py/src/fullmag/model/problem.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/problem.py#L2733) | [`class Problem`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/problem.py#L2733) | graph validation and lowering | signature and round-trip tests |
| physics graph | [`packages/fullmag-py/src/fullmag/model/physics_scope.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/physics_scope.py#L99) | [`class PhysicsGraph`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/physics_scope.py#L99), `build_physics_graph` | multiphysics module/edge dependency graph | physics graph tests |
| parameter library | [`packages/fullmag-py/src/fullmag/model/parameters.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/parameters.py#L318) | [`class ParameterDefinition`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/parameters.py#L318) | SI parameter expressions and resolution | parameter library tests |
| authoring definitions | [`packages/fullmag-py/src/fullmag/model/authoring.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/authoring.py#L330) | [`class ModelDefinition`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/authoring.py#L330), `ComponentDefinition` | versioned component/model authoring records | authoring round-trip tests |
| selections | `packages/fullmag-py/src/fullmag/model/selection.py` | `SelectionDefinition` | canonical selection graph | selection validation tests |
| constraints | `packages/fullmag-py/src/fullmag/model/constraints.py` | `FrozenSpins` | magnetization constraint semantics | constraint tests |
