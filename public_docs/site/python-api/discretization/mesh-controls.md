---
title: Mesh Controls
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
reviewed_revision: 752450f8d259ab97c76c36fe666d5474b02abe9a
source_of_truth: MeshSizeControls, SharedMeshAssemblyPolicy, stage-first mesh facades, Control Room object/region/airbox panels, and realized mesh reports
---

(public-docs-python-api-discretization-mesh-controls)=
# Mesh controls: Python, Control Room, and realized FEM mesh

:::{admonition} Three states must never be confused
:class: important

The authored policy, the policy effective in the backend and the realized mesh are separate records. Applying a policy marks the current FEM mesh stale. A successful build publishes the new mesh and its realization report.
:::

(python-api-discretization-mesh-controls-problem-statement)=
## Control hierarchy

FEM meshing is controlled at several nested scopes:

| Scope | Python owner | Control Room owner | Numerical role |
|---|---|---|---|
| study default | `FEM(...)` | resolved session/backend policy | default order, hmax, imported mesh, demag linear policy |
| universe/airbox | `study.universe(...)` and `study.universe.mesh(...)` | `Airbox Mesh Parameters` | exterior geometry, air hmin/hmax, growth, grading |
| magnetic object | `object.mesh(...)`, `object.mesh.thin_film(...)`, or `PerObjectMeshRecipe` | `Object Mesh Policy` | object target, topology, layers, local fields, operations |
| authored object region | region mesh policy | `Region Mesh` | regional hmin/hmax, transition distance, order |
| shared assembly compatibility record | `SharedMeshAssemblyPolicy` | not exposed as an effective UI policy | preserved API data; the current shared-domain builder does not consume its fields |
| realized asset | `study.build_domain_mesh()` result | Mesh Build monitor/report/quality | exact nodes, elements, markers, quality, fallbacks, digest |

A more specific policy overrides only the keys it owns. Empty and `None` values inherit the enclosing policy. The shared-domain builder combines the active policies and checks conformity.

(python-api-discretization-mesh-controls-governing-equations)=
## Numerical interpretation

Each size field supplies a target element size. Where several fields apply, the smallest target is

```{math}
:label: eq-python-api-mesh-controls-min-field
h_{\mathrm{target}}(\mathbf x)
=\min_{s\in\mathcal S(\mathbf x)}h_s(\mathbf x),
```

Here $\mathcal S(\mathbf x)$ is the set of fields active at $\mathbf x$. The minimum gives the local target before the mesher applies conformity and geometry constraints.

Growth and geometry constraints also influence the elements Gmsh generates. Consequently:

- the smallest overlapping field wins locally;
- requested `hmax` is not a guaranteed measured maximum;
- transition and grading controls can propagate refinement beyond the selected feature;
- a local object or region request can increase the airbox element count through conformity;
- the realized size distribution must be inspected in the build report and quality histogram.

(python-api-discretization-mesh-controls-symbols-and-si-units)=
## Symbols and SI units

| Symbol/control | Meaning | SI unit |
|---|---|---|
| hmin, hmax, padding, size, center, interface/edge/corner distances | authored geometric length controls | $\mathrm{m}$ |
| boundary-layer thickness and region transition distance | authored layer and transition lengths | $\mathrm{m}$ |
| growth, curvature, stretching, size factor, element ratio | dimensionless grading controls | $1$ |
| element order, layers, algorithms, iterations, smoothing | discrete controls and identifiers | $1$ |
| quality statistics | metric named by the realized report | metric-specific, named by the report |
| $h_{\mathrm{target}}(\mathbf x)$ | resolved local target element size before mesher/conformity constraints | $\mathrm{m}$ |
| $\mathcal S(\mathbf x)$ | active size fields at the spatial point | $1$ |

All Control Room length inputs are canonical SI metres. The interface does not silently convert a
number entered as `5` into five nanometres.

(python-api-discretization-mesh-controls-assumptions-and-validity)=
## Authoring state machine

```text
geometry + authored policies
          |
          v
backend-effective policy  -- capability and inheritance resolution
          |
          v
mesh build command        -- Gmsh generation, extraction, validation
          |
          +--> failure: current/latest successful mesh remains unchanged
          |
          v
realized mesh + report + quality + digest
```

### Object transaction

1. edit structured fields or advanced JSON;
2. `Apply Policy` writes the object policy resource;
3. object, report, quality, scene, current-build, and latest-successful resource views are
   invalidated;
4. the UI reports: `Policy saved. Current solver mesh is stale until a mesh build completes.`;
5. `Build Mesh` executes `mesh.build-selected`;
6. `Apply & Build Mesh` applies a dirty draft first, then executes the same command.

### Airbox transaction

1. edit canonical Airbox geometry or FEM air sizing;
2. `Apply Airbox Policy` writes the universe policy resource;
3. `Build Shared-Domain Mesh` or `Apply & Build Shared-Domain Mesh` executes
   `mesh.build-shared-domain`;
4. FDM exposes only structured-grid universe geometry here; FEM-only air sizing fields are removed
   from an FDM request.

### Region transaction

The FEM `Region Mesh` panel can enable one region policy and edit regional maximum size, minimum
size, transition distance, and element order. FDM region mesh is read-only cell membership because
the structured grid is owned by the execution plan.

## Calibration families

The public calibration vocabulary is:

- `general_physics`;
- `micromagnetics_static`;
- `micromagnetics_relaxation`;
- `micromagnetics_frequency_domain`;
- `magnetostatics_dominated`;
- `imported_surface_cleanup`.

A calibration name is normalized and preserved as provenance, but it does not currently select or
change numerical defaults. `size_preset` and explicit numeric controls determine those defaults.
Calibration provenance is not evidence that the resulting mesh is converged for a particular
observable.

## Size presets

When the corresponding numeric control is absent, the reviewed preset resolver supplies these
fallbacks:

| Preset | Maximum growth | Curvature factor | Narrow-region resolution |
|---|---:|---:|---:|
| `extremely_fine` | 1.2 | 0.20 | 1.00 |
| `extra_fine` | 1.3 | 0.25 | 0.85 |
| `finer` | 1.4 | 0.40 | 0.70 |
| `fine` | 1.5 | 0.50 | 0.60 |
| `normal` | 1.6 | 0.60 | 0.50 |
| `coarse` | 1.8 | 0.80 | 0.30 |
| `coarser` | 2.0 | 1.00 | 0.20 |
| `extra_coarse` | 2.2 | 1.20 | 0.15 |
| `extremely_coarse` | 2.4 | 1.50 | 0.10 |

Explicit numeric values override preset fallbacks. `size_factor` then scales preset-derived targets
where the active mesh workflow applies that factor.

(python-api-discretization-mesh-controls-python-api)=
## `MeshSizeControls`

| Python field | Type | Default | SI unit | Validation / meaning | ProblemIR |
|---|---|---:|---:|---|---|
| `MeshSizeControls.calibrate_for` | `str or None` | `None` | $1$ | standalone compatibility payload; constructor does not validate it | none; no authoring facade attaches it |
| `MeshSizeControls.size_preset` | `str or None` | `None` | $1$ | standalone compatibility payload; constructor does not validate it | none; no authoring facade attaches it |
| `MeshSizeControls.maximum_element_size` | `float or None` | `None` | $\mathrm{m}$ | standalone compatibility payload; constructor does not validate it | none; no authoring facade attaches it |
| `MeshSizeControls.minimum_element_size` | `float or None` | `None` | $\mathrm{m}$ | standalone compatibility payload; constructor does not validate it | none; no authoring facade attaches it |
| `MeshSizeControls.maximum_element_growth_rate` | `float or None` | `None` | $1$ | standalone compatibility payload; constructor does not validate it | none; no authoring facade attaches it |
| `MeshSizeControls.curvature_factor` | `float or None` | `None` | $1$ | standalone compatibility payload; constructor does not validate it | none; no authoring facade attaches it |
| `MeshSizeControls.narrow_region_resolution` | `float or None` | `None` | $1$ | standalone compatibility payload; constructor does not validate it | none; no authoring facade attaches it |

## `SharedMeshAssemblyPolicy`

| Python field | Default | Validation | Meaning |
|---|---:|---|---|
| `SharedMeshAssemblyPolicy.interface_hmax_factor` | `0.5` | in `(0, 1]` | preserved compatibility value; currently not consumed by assembly |
| `SharedMeshAssemblyPolicy.enforce_conforming` | `True` | Boolean | preserved compatibility value; currently not consumed by assembly |
| `SharedMeshAssemblyPolicy.airbox_hmax_factor` | `3.0` | positive | preserved compatibility value; currently not consumed by assembly |

This low-level policy is currently inert: `_resolve_per_object_mesh_options` accepts it for API
compatibility but does not read its fields. Use explicit interface, object, and airbox targets;
the resolved target report records which effective value controlled each partition.

### Exhaustive public-API and Python-to-ProblemIR mapping

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `fullmag.model.discretization.MeshSizeControls.calibrate_for` | `str \| None` | `None` | $1$ | Standalone compatibility payload; no authoring facade attaches it to ProblemIR. | Recorded calibration-family data. | Unattached | `none` |
| `fullmag.model.discretization.MeshSizeControls.size_preset` | `str \| None` | `None` | $1$ | Standalone compatibility payload; no authoring facade attaches it to ProblemIR. | Named size-policy data. | Unattached | `none` |
| `fullmag.model.discretization.MeshSizeControls.maximum_element_size` | `float \| None` | `None` | $\mathrm{m}$ | Standalone compatibility payload; constructor does not validate it. | Upper element-size data. | Unattached | `none` |
| `fullmag.model.discretization.MeshSizeControls.minimum_element_size` | `float \| None` | `None` | $\mathrm{m}$ | Standalone compatibility payload; constructor does not validate it. | Lower element-size data. | Unattached | `none` |
| `fullmag.model.discretization.MeshSizeControls.maximum_element_growth_rate` | `float \| None` | `None` | $1$ | Standalone compatibility payload; constructor does not validate it. | Element-growth data. | Unattached | `none` |
| `fullmag.model.discretization.MeshSizeControls.curvature_factor` | `float \| None` | `None` | $1$ | Standalone compatibility payload; constructor does not validate it. | Curvature-sizing data. | Unattached | `none` |
| `fullmag.model.discretization.MeshSizeControls.narrow_region_resolution` | `float \| None` | `None` | $1$ | Standalone compatibility payload; constructor does not validate it. | Narrow-region data. | Unattached | `none` |
| `fullmag.model.discretization.SharedMeshAssemblyPolicy.interface_hmax_factor` | `float` | `0.5` | $1$ | Strictly greater than zero and no greater than one. | Preserved compatibility value; not consumed by the current builder. | Inert compatibility data | `shared_mesh_assembly_policy.interface_hmax_factor` |
| `fullmag.model.discretization.SharedMeshAssemblyPolicy.enforce_conforming` | `bool` | `True` | $1$ | Boolean. | Preserved compatibility value; not consumed by the current builder. | Inert compatibility data | `shared_mesh_assembly_policy.enforce_conforming` |
| `fullmag.model.discretization.SharedMeshAssemblyPolicy.airbox_hmax_factor` | `float` | `3.0` | $1$ | Finite and positive. | Preserved compatibility value; not consumed by the current builder. | Inert compatibility data | `shared_mesh_assembly_policy.airbox_hmax_factor` |
| `FemLinearSolverPolicy.atol` | `float \| None` | `None` | $1$ | Finite and positive when supplied. | Optional absolute residual floor for the FEM Poisson linear solver. | FEM CPU/GPU demag lanes | `backend_policy.discretization_hints.fem.demag_solver_policy.atol` |
| `FemLinearSolverPolicy.print_level` | `int` | `0` | $1$ | Integer >= 0. | Native FEM linear-solver diagnostic verbosity level. | FEM CPU/GPU demag lanes | `backend_policy.discretization_hints.fem.demag_solver_policy.print_level` |
| `FemLinearSolverPolicy.newton_workspace_bytes` | `int \| None` | `None` | B | Integer from 1 to 68719476736 for `lagrange_consistent` only. | Workspace limit for the coupled Newton and Poisson solve. The default is 5 GiB. The RF stage has a separate limit. | FEM CPU double, tangent Newton. | `backend_policy.discretization_hints.fem.demag_solver_policy.newton_workspace_bytes` |
| `FemLinearSolverPolicy.gpu_strategy` | `Literal["auto", "cg_amg", "cudss", "cudss_fp32"]` | `"auto"` | $1$ | One of `"auto"`, `"cg_amg"`, `"cudss"`, or `"cudss_fp32"`. | GPU Poisson solver. `"auto"` selects FP64 cuDSS within budget or hypre. `"cudss_fp32"` requires an FP32 factor and FP64 refinement. | FEM GPU demag. `"cudss_fp32"` is experimental for strict Poisson runs and relaxation with `precision="double"`. | `backend_policy.discretization_hints.fem.demag_solver_policy.gpu_strategy` |

## Stage-first commands

| Python command | Scope | Effect |
|---|---|---|
| `study.engine("fem")` | study | selects FEM semantics; unresolved/FDM UI lanes withhold FEM writes |
| `study.universe(mode=..., size=...)` | universe | authors exterior-domain mode and geometry |
| `study.universe.mesh(...)` | universe | authors airbox hmin/hmax, growth, grading, calibration and preset |
| `object.mesh(...)` | object | authors ordinary object size, order, algorithms, quality and refinements |
| `object.mesh.thin_film(...)` | object | authors thickness layers and tetrahedral/prismatic thin-film topology (`transition="pyramid_to_tetrahedra"` or `"pure_prism"`) |
| region mesh policy | region | authors regional size/order/transition override |
| `study.build_domain_mesh()` | shared domain | explicitly requests mesh materialization |
| `study.fem_demag_solver(*, solver="CG", preconditioner="AMG", rtol=1e-8, atol=None, max_iterations=500, print_level=0, gpu_strategy="auto")` | algebraic solver | configures Poisson/demag Krylov/direct GPU solver (`fm.fem_demag_solver(...)` mirrors the same signature); does not change mesh geometry |

### Complete stage-first example

```python
# %% Global, airbox, object, and exact thin-film mesh controls
import fullmag as fm

nm = 1.0e-9
study = fm.study("fem_mesh_controls")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")

study.universe(mode="manual", size=(1.0e-6, 500 * nm, 400 * nm))
study.universe.mesh(
    minimum_element_size=8 * nm,
    maximum_element_size=90 * nm,
    maximum_element_growth_rate=1.3,
    grading="geometric",
)

film = study.geometry(
    fm.Box(size=(400 * nm, 120 * nm, 4 * nm), name="film"),
    name="film",
)
film.mesh.thin_film(
    minimum_element_size=2 * nm,
    maximum_element_size=4 * nm,
    layers=2,
    topology="prismatic",
    exact_layers=True,
    transition="pyramid_to_tetrahedra",
    order=1,
)
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)

study.exchange()
study.demag(model="airbox", variant="robin")
study.build_domain_mesh()
study.stages.add_relax(
    stage_id="equilibrium",
    algorithm="nonlinear_cg",
    tolT=1.0e-6,
    max_steps=50_000,
)
```

This exact block passed an authoring-contract execution check during review with only the
expensive mesh materialization mocked; domain, policy, and stage construction completed without
exception. The repository integration pattern is
`tests/standard_problems/mumag/sp4/fem/scenarios/relax_projected_gradient_bb.py`; this example
shortens the SP4 qualification run while preserving its stage-first domain, film, and relaxation setup.

## Control Room support

### Airbox Mesh Parameters

| UI label | Canonical JSON key | Meaning |
|---|---|---|
| Maximum element size | `airbox_hmax` | far-field/air upper target |
| Minimum element size | `airbox_hmin` | near/interface lower target |
| Maximum element growth rate | `airbox_growth_rate` | requested grading growth |
| Curvature factor | `curvature_factor` | curved-boundary refinement |
| Resolution of narrow regions | `narrow_region_resolution` | small-gap/thin-feature resolution |
| Element grading | `airbox_grading` | `auto`, `geometric`, or `linear` |
| Domain mode | `mode` | inherited, `auto`, or `manual` |
| Padding X/Y/Z | `padding` | exterior clearance vector in metres |
| Size X/Y/Z | `size` | explicit exterior size vector in metres |
| Center X/Y/Z | `center` | explicit exterior centre in metres |

The panel shows backend-effective values separately. Unknown effective keys are counted rather than
silently presented as structured fields.

### Object Mesh Policy

| UI family | Canonical keys |
|---|---|
| presets | `calibrate_for`, `size_preset`, `size_factor` |
| element size | `maximum_element_size`, `minimum_element_size`, `maximum_element_growth_rate`, `curvature_factor`, `size_from_curvature`, `narrow_regions`, `narrow_region_resolution`, `order`, `source` |
| topology/layers | `mesh_strategy`, `topology`, `element_family`, `through_thickness_*`, `sweep_*`, `transition_policy`, `exact_layer_count` |
| interface | `interface_hmax`, `interface_thickness`, `transition_distance`, `transition_growth` |
| edge | `edge_maximum_element_size`, `edge_thickness`, `edge_transition_distance` |
| corner | `corner_maximum_element_size`, `corner_extent`, `corner_transition_distance` |
| backend | `algorithm_2d`, `algorithm_3d`, `smoothing_steps`, `optimize`, `optimize_iterations` |
| quality | `compute_quality`, `per_element_quality` |
| boundary layer | count, thickness, stretching, semantic selectors or raw entity tags |
| advanced | complete object policy JSON |

Transition distance accepts a positive SI length or the sentinel `airbox_boundary` in the object,
edge, and corner structured editors.

### Region Mesh

| UI label | Meaning |
|---|---|
| Enable mesh policy | activate/deactivate the regional override |
| Max element size | regional upper target in metres |
| Min element size | regional lower target in metres |
| Transition distance | distance over which the region target blends to its parent policy |
| Order | regional finite-element order where supported |

Region quality distributions are read from the realized region membership and quality resources,
not synthesized from the authored policy.

## Explicit size fields

### Manual Box field

The object inspector can author one explicit box size field with:

- x/y/z minimum and maximum bounds in metres;
- `VIn`, the target inside the box;
- `VOut`, the target outside the box;
- a source marker distinguishing the structured object-policy editor from unmarked advanced JSON.

### Object-core relaxation field

`ObjectCoreRelaxation` can grade from fine surface/edge targets toward a coarser object core. The UI
exposes geometry name, core maximum size, surface and edge distances, surface and edge maximum
sizes, and sampling controls. The field is valid only when its geometry/selector resolution is
published in the realization report.

## Ordered mesh operations

| Operation | Intended effect | Qualification boundary |
|---|---|---|
| `free_tetrahedral` | unstructured volume fill | general FEM path |
| `boundary_layers` | layered elements on selected surfaces/curves | selector/topology dependent |
| `refine` | uniform h-refinement pass | operation status must confirm execution |
| `adapt` | adaptive refinement intent | no universal production solve–estimate–remesh loop is claimed |
| `swept` | structured extrusion | geometry and capability dependent |
| `size_field` | inject an additional size field | field kind and selectors must resolve |

The operation schema is representable, but the current public build boundary rejects every authored
operation with `mesh operation executor unavailable` before mesh generation, including entries with
`enabled=False`. Therefore no operation is currently classified as applied, ignored, skipped,
degraded, or failed in a build report. The table above describes intended families, not executable
public capability.

(python-api-discretization-mesh-controls-problem-ir)=
## ProblemIR and provenance

A reproducible mesh record contains:

- study, universe, object, and region authored policies with revisions;
- backend-effective values and inheritance source;
- geometry and material digests;
- requested and actual algorithms, topology, order, layers, and transitions;
- ordered size fields and operations with realization status;
- selector-to-native-tag resolution;
- build mode, fallback list, degradation flag, and exact failure reason;
- nodes/elements/facets by family, order, region, and boundary role;
- bounds, volumes, surfaces, connected components, and periodic pairs;
- Jacobian, SICN, gamma/radius, volume, edge-size, and histogram statistics;
- Gmsh/native versions, deterministic inputs, mesh/submesh digests;
- current versus latest-successful mesh identity.

(python-api-discretization-mesh-controls-round-trip-and-failure-semantics)=
## Validation and failure semantics

Structured Python/UI controls reject invalid numeric values, unsupported vocabulary, inconsistent
hmin/hmax, invalid layer tuples, and unresolved FEM/FDM lane selection before build. The mesh build
then rejects or explicitly degrades:

- nonconformal or failed CAD assembly;
- empty magnetic or air partitions;
- inverted, collapsed, orphan, duplicate, or nonmanifold entities;
- missing material/boundary attributes;
- invalid periodic pairing;
- unresolved semantic selectors;
- unsupported family/order/device combinations;
- requested-versus-realized topology mismatch in strict mode.

A failed build must not overwrite the latest successful mesh. A green policy request without a green
mesh build is not a usable solver discretization.

### Round-trip contract

The exported Python preserves **requested intent**. ProblemIR and the build report preserve
**resolved execution** separately. Invalid values produce explicit **validation errors**, while
**unsupported combinations** are rejected before meshing rather than silently degraded.

(python-api-discretization-mesh-controls-discrete-realization)=
## Discrete realization

FEM mesh generation is normally host/Gmsh work. CPU and GPU solvers must consume the same
content-addressed extracted asset when parity is claimed. FDM uses a different structured-grid
contract: interactive default grid sizing is live in `MeshRootSpec.tsx`, while per-object and
per-region cell membership remains read-only in Control Room.

(python-api-discretization-mesh-controls-implementation-mapping)=
## Implementation mapping

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| reusable size policy | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L614) | [`class MeshSizeControls`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L614) |
| shared assembly policy | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L1050) | [`class SharedMeshAssemblyPolicy`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L1050) |
| FEM Poisson linear-solver policy | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L161) | [`class FemLinearSolverPolicy`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L161) |
| public normalization and validation | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L297) | `_normalize_mesh_calibration`, `_normalize_mesh_preset`, [`_validate_mesh_control_values`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L297) |
| resolved preset values and quality schemas | [`packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py#L886) | [`resolve_user_mesh_size_controls`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py#L886), `MeshQualityReport`, `MeshStatisticsReport` |
| size-field composition | [`packages/fullmag-py/src/fullmag/meshing/_size_field_plan.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_size_field_plan.py#L1180) | [`_build_field_stack`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_size_field_plan.py#L1180) |
| target precedence | [`packages/fullmag-py/src/fullmag/meshing/_mesh_targets.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_mesh_targets.py#L576) | [`resolve_shared_domain_targets`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_mesh_targets.py#L576) |
| operation/fallback reporting | [`packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py#L32) | `_build_mesh_operation_statuses`, [`_build_shared_domain_build_report`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py#L32) |
| object UI transaction | [`apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx#L181) | [`ObjectMeshInspectorSpecPanel`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx#L181) |
| object request | [`apps/control-room/src/modules/inspector/panels/ObjectMeshPolicyPanelModel.ts`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/panels/ObjectMeshPolicyPanelModel.ts#L504) | [`buildObjectMeshPolicyReplaceRequest`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/panels/ObjectMeshPolicyPanelModel.ts#L504) |
| airbox UI transaction | [`apps/control-room/src/modules/inspector/inspectors/universe/AirboxMeshSizingSpecs.tsx`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/inspectors/universe/AirboxMeshSizingSpecs.tsx#L61) | [`AirboxMeshParametersInspectorSpecPanel`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/inspectors/universe/AirboxMeshSizingSpecs.tsx#L61) |
| airbox request | [`apps/control-room/src/modules/inspector/panels/airbox/airboxMeshPolicyDraft.ts`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/panels/airbox/airboxMeshPolicyDraft.ts#L291) | [`buildAirboxMeshPolicyReplaceRequest`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/panels/airbox/airboxMeshPolicyDraft.ts#L291) |
| region UI | [`apps/control-room/src/modules/inspector/inspectors/objects/regions/RegionMeshSpec.tsx`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/inspectors/objects/regions/RegionMeshSpec.tsx#L71) | [`ObjectRegionMeshInspectorPanel`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/inspectors/objects/regions/RegionMeshSpec.tsx#L71) |

(python-api-discretization-mesh-controls-validation)=
## Scientific mesh-convergence workflow

1. choose a target observable and physical parameter range;
2. make temporal, equilibrium, algebraic, and airbox errors smaller than the expected spatial
   change;
3. retain the exact authored/effective policy and realized mesh for at least three controlled
   levels where possible;
4. compare geometry volume and marker topology independently of field error;
5. compare fields on a common space and modes by complex overlap;
6. refine thickness layers, geometry order, airbox extent, and h/p independently;
7. inspect worst elements and lower quality percentiles, not only averages;
8. verify CPU/GPU on the identical mesh digest;
9. archive every build report and acceptance decision.

(python-api-discretization-mesh-controls-limitations)=
## Limitations

- presets are convenience policies, not accuracy grades;
- advanced JSON can contain keys not consumed by the active backend;
- raw Gmsh tags are not stable geometry identifiers;
- region/object requests may be altered by conformity and shared-domain constraints;
- exact prism, boundary-layer, swept, and adaptive operations have bounded support scopes;
- this contract does not claim universal automatic adaptive remeshing.

(python-api-discretization-mesh-controls-scientific-bibliography)=
## Scientific bibliography

1. C. Geuzaine and J.-F. Remacle, “Gmsh: a three-dimensional finite element mesh generator with
   built-in pre- and post-processing facilities,” *International Journal for Numerical Methods in
   Engineering* **79**, 1309–1331 (2009),
   [doi:10.1002/nme.2579](https://doi.org/10.1002/nme.2579).
2. P. G. Ciarlet, *The Finite Element Method for Elliptic Problems*, SIAM Classics, 2002,
   [doi:10.1137/1.9780898719208](https://doi.org/10.1137/1.9780898719208).
3. R. Anderson et al., “MFEM: a modular finite element methods library,” *Computers & Mathematics
   with Applications* **81**, 42–74 (2021),
   [doi:10.1016/j.camwa.2020.06.009](https://doi.org/10.1016/j.camwa.2020.06.009).

(python-api-discretization-mesh-controls-source-code-index)=
## Source-code index

| Claim | Lane | Path | Stable symbol | Evidence | Evidence status | Immutable revision |
|---|---|---|---|---|---|---|
| reusable size policy | FEM CPU/GPU authoring | `packages/fullmag-py/src/fullmag/model/discretization.py` | `class MeshSizeControls` | constructor and attachment audit | source-backed | [reviewed source](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L614) |
| shared assembly policy | FEM CPU/GPU authoring | `packages/fullmag-py/src/fullmag/model/discretization.py` | `class SharedMeshAssemblyPolicy` | assembly policy tests | source-backed | [reviewed source](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L1050) |
| FEM Poisson linear-solver policy | FEM CPU/GPU demag | `packages/fullmag-py/src/fullmag/model/discretization.py` | `class FemLinearSolverPolicy` | API and GPU Poisson contract tests | source-backed | [reviewed source](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L161) |
| public size validation | FEM CPU/GPU authoring | `packages/fullmag-py/src/fullmag/world.py` | `_validate_mesh_control_values` | validation tests | source-backed | [reviewed source](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L297) |
| preset resolution | FEM CPU/GPU authoring | `packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py` | `resolve_user_mesh_size_controls` | preset resolution tests | source-backed | [reviewed source](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py#L886) |
| size-field composition | FEM CPU/GPU meshing | `packages/fullmag-py/src/fullmag/meshing/_size_field_plan.py` | `_build_field_stack` | size-field plan tests | source-backed | [reviewed source](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_size_field_plan.py#L1180) |
| target precedence | FEM CPU/GPU meshing | `packages/fullmag-py/src/fullmag/meshing/_mesh_targets.py` | `resolve_shared_domain_targets` | target precedence tests | source-backed | [reviewed source](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_mesh_targets.py#L576) |
| UI object lifecycle | Control Room, FEM | `apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx` | `ObjectMeshInspectorSpecPanel` | component tests | source-backed | [reviewed source](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx#L181) |
| UI object request | Control Room, FEM | `apps/control-room/src/modules/inspector/panels/ObjectMeshPolicyPanelModel.ts` | `buildObjectMeshPolicyReplaceRequest` | model tests | source-backed | [reviewed source](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/panels/ObjectMeshPolicyPanelModel.ts#L504) |
| UI airbox lifecycle | Control Room, FEM | `apps/control-room/src/modules/inspector/inspectors/universe/AirboxMeshSizingSpecs.tsx` | `AirboxMeshParametersInspectorSpecPanel` | panel/model tests | source-backed | [reviewed source](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/inspectors/universe/AirboxMeshSizingSpecs.tsx#L61) |
| UI airbox request | Control Room, FEM | `apps/control-room/src/modules/inspector/panels/airbox/airboxMeshPolicyDraft.ts` | `buildAirboxMeshPolicyReplaceRequest` | draft/model tests | source-backed | [reviewed source](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/panels/airbox/airboxMeshPolicyDraft.ts#L291) |
| UI region controls | Control Room, FEM | `apps/control-room/src/modules/inspector/inspectors/objects/regions/RegionMeshSpec.tsx` | `ObjectRegionMeshInspectorPanel` | component tests | source-backed | [reviewed source](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/inspectors/objects/regions/RegionMeshSpec.tsx#L71) |
| final provenance | FEM CPU/GPU shared mesh | `packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py` | `_build_shared_domain_build_report` | fallback/report tests | source-backed | [reviewed source](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py#L32) |

