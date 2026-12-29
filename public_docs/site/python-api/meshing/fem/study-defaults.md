---
title: FEM Study Defaults
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-meshing-fem-study-defaults)=
# FEM Study Defaults

The typed low-level constructor is:

```text
fm.FEM(order=1, maximum_element_size=20e-9)
```

`hmax=` is an alias for `maximum_element_size=`. The stage-first facade usually captures equivalent
intent through study and object mesh methods. Explicit object recipes and mesh-workflow overrides take precedence over study defaults.

`demag_solver_policy` configures the algebraic Poisson solve (including `gpu_strategy`); `gpu_bb_preconditioner` configures FEM GPU `projected_gradient_bb` search-direction preconditioning (qualified `auto` -> `exchange_mass` default). Neither changes element geometry. See {ref}`numerical-methods-performance-fem-gpu-demag` and {ref}`numerical-methods-performance-fem-gpu-kernels`.

(python-api-meshing-fem-study-defaults-symbols-and-si-units)=
## Symbols and SI units

`maximum_element_size` is in metres. The polynomial order is dimensionless.

(python-api-meshing-fem-study-defaults-assumptions-and-validity)=
## Assumptions and validity

Object and airbox settings can override study defaults. Check them before changing the global size.

(python-api-meshing-fem-study-defaults-problem-statement)=
## 1. When to use it

`FEM` stores study-level finite-element defaults. Use it as the lowest-
precedence FEM policy; explicit object recipes, airbox settings, and workflow
overrides take precedence where defined.

(python-api-meshing-fem-study-defaults-governing-equations)=
## 2. Physical and mathematical explanation

Set the study-wide field order with `study.fem_magnetization_order(1)` for
linear magnetization or `study.fem_magnetization_order(2)` for quadratic
magnetization on Tet4. Keep mesh `order=1` for both. The size target
`maximum_element_size` and the magnetostatic solver policy remain independent.
See {doc}`../../discretization/fem` for the Bernstein interpolant and a
two-stage nickel example.

## 3. Python example

Use `study.fem_geometry_order("auto")` to detect curved CAD across the
shared domain. The film below has plane faces and straight edges. Auto
keeps its geometry linear. Choose `"linear"` to use chords on a curved
solid or `"quadratic"` to require edge positions. The field order remains
independent. Omitting the selector preserves the previous recipe.

```python
# %% FEM study defaults through the stage-first builder
import fullmag as fm

nm = 1.0e-9
study = fm.study("fem_study_defaults")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.fem_geometry_order("auto")
study.fem_magnetization_order(1)
study.objects.mesh.defaults(order=1, maximum_element_size=20 * nm)
body = study.geometry(fm.Box(80 * nm, 40 * nm, 4 * nm), name="film")
body.Ms = 800.0e3
body.Aex = 13.0e-12
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
study.exchange()
study.demag(realization="poisson_robin")
study.build_domain_mesh()
study.stages.add_relax(
    stage_id="equilibrium",
    algorithm="llg_overdamped",
    dt=5.0e-13,
    tolA=1.0e-4,
    max_steps=1_000,
)
```

(python-api-meshing-fem-study-defaults-python-api)=
## 4. Python API

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `FEM.order` | `int` | required | $1$ | Positive integer. Use `1` with an explicit magnetization order. | Mesh order, also used as the legacy field order if no separate order is set. | FEM CPU and GPU | `problem_meta.runtime_metadata.mesh_workflow.fem.order` |
| `FEM.magnetization_order` | `Literal[1, 2] \| None` | `None` | $1$ | `1` or `2` with Tet4 connectivity. Omit for legacy settings. | Polynomial order of reduced magnetization. | P1 on FEM CPU and GPU. P2 on FEM CPU double with Tet4. | `backend_policy.discretization_hints.fem.order` |
| `StudyBuilder.fem_magnetization_order.order` | `Literal[1, 2]` | required when called | $1$ | Integer `1` or `2`. Boolean, float and string values fail. | Global magnetization order across the study. Omission retains P1 on linear meshes. | P1 on FEM CPU and GPU. P2 on FEM CPU double with Tet4. | `backend_policy.discretization_hints.fem.order` |
| `FEM.geometry_order` | `Literal["auto", "linear", "quadratic"] \| None` | `None` | $1$ | Exact lowercase value. Select FEM before the first stage. Use connectivity order 1. | Coordinate map for materials and air. Omission preserves the previous recipe. | FEM Build. Curved Solve requires explicit operator and device support. | `backend_policy.discretization_hints.fem.geometry_order` |
| `StudyBuilder.fem_geometry_order.order` | `Literal["auto", "linear", "quadratic"]` | required when called | $1$ | Exact lowercase value. Select FEM before the first stage. Use connectivity order 1. | Coordinate map for materials and air. Omission preserves the previous recipe. | FEM Build. Curved Solve requires explicit operator and device support. | `backend_policy.discretization_hints.fem.geometry_order` |
| `FEM.maximum_element_size` | `float` | required | $\mathrm{m}$ | strictly positive | global hmax target | FEM CPU/GPU | `backend_policy.discretization_hints.fem.hmax` |
| `FEM.hmax` | `float \| None` | `None` | $\mathrm{m}$ | compatibility alias equal to `maximum_element_size` when both provided | compatibility spelling of global hmax | FEM CPU/GPU | `backend_policy.discretization_hints.fem.hmax` |
| `FEM.demag_solver_policy` | `FemLinearSolverPolicy \| None` | `None` | $1$ | typed `FemLinearSolverPolicy` | algebraic Poisson solver request | FEM CPU/GPU demag lanes | `backend_policy.discretization_hints.fem.demag_solver_policy` |
| `FEM.gpu_bb_preconditioner` | `str \| None` | `None` | $1$ | `"auto"`, `"none"`, or `"exchange_mass"`; explicit values require FEM GPU `projected_gradient_bb` | GPU BB search-direction preconditioner (`"auto"` and omission resolve to qualified `exchange_mass` default) | FEM GPU `projected_gradient_bb` qualified | `backend_policy.discretization_hints.fem.gpu_bb_preconditioner` |
| `FemLinearSolverPolicy.newton_workspace_bytes` | `int \| None` | `None` | B | Integer from 1 to 68719476736 for `lagrange_consistent` only. | Workspace limit for the coupled Newton and Poisson solve. The default is 5 GiB. The RF stage has a separate limit. | FEM CPU double, tangent Newton. | `backend_policy.discretization_hints.fem.demag_solver_policy.newton_workspace_bytes` |
| `FemLinearSolverPolicy.gpu_strategy` | `Literal["auto", "cg_amg", "cudss", "cudss_fp32"]` | `"auto"` | $1$ | One of `"auto"`, `"cg_amg"`, `"cudss"`, or `"cudss_fp32"`. | GPU Poisson solver. `"auto"` selects FP64 cuDSS within budget or hypre. `"cudss_fp32"` requires an FP32 factor and FP64 refinement. | FEM GPU demag. `"cudss_fp32"` is experimental for strict Poisson runs and relaxation with `precision="double"`. | `backend_policy.discretization_hints.fem.demag_solver_policy.gpu_strategy` |
| `StudyBuilder.fem_demag_solver` | `(*, solver="CG", preconditioner="AMG", rtol=1e-8, atol=None, max_iterations=500, print_level=0, gpu_strategy="auto") -> StudyBuilder` | defaults | $1$ | delegates to `FemLinearSolverPolicy` | stage-first FEM Poisson solver policy setter (`fm.fem_demag_solver` mirrors the same kwargs) | FEM CPU/GPU demag lanes | `backend_policy.discretization_hints.fem.demag_solver_policy` |
| `StudyBuilder.fem_bb_preconditioner` | `(policy: str) -> StudyBuilder` | `None` | $1$ | `"auto"`, `"none"`, or `"exchange_mass"` | stage-first GPU BB preconditioner setter (`fm.fem_bb_preconditioner` mirrors the same signature) | FEM GPU `projected_gradient_bb` qualified | `backend_policy.discretization_hints.fem.gpu_bb_preconditioner` |
| `StudyBuilder.hmax` | `(value: float \| str) -> StudyBuilder` | current state | $\mathrm{m}$ | delegated validation | stage-first size setter | FEM CPU/GPU | `backend_policy.discretization_hints.fem.hmax` |

Full low-level constructor:
`FEM(order, maximum_element_size=None, *, hmax=None, mesh=None, demag_solver_policy=None, gpu_bb_preconditioner=None, magnetization_order=None, geometry_order=None)`.
Supplying both size aliases requires equal values; missing size, booleans, or
invalid order fail during construction. Solver policy and GPU BB preconditioning
are serialized separately from mesh geometry.

(python-api-meshing-fem-study-defaults-problem-ir)=
## ProblemIR

`backend_policy.discretization_hints.fem` stores the study defaults and linear solver policy.
The magnetic selector sets its `order` field. This example produces
the following object in the FEM hints and in
`problem_meta.runtime_metadata.mesh_workflow.fem`. The latter uses `order`
for connectivity. Both store the coordinate request as `geometry_order`.

```json
{"order": 1, "hmax": 2e-08, "mesh": null, "geometry_order": "auto"}
```

The legacy `study.fem_order(...)` raises a migration
error. Move the field choice to `study.fem_magnetization_order(...)` and
set the mesh defaults and object connectivity to order 1.

(python-api-meshing-fem-study-defaults-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

| Check | What to look for |
|---|---|
| Requested intent | The global mesh size, order and solver settings. |
| Resolved execution | Check the mesh report and the selected demagnetization solver. |
| Validation errors | Use a positive maximum size. |
| Unsupported combinations | If you pass both `hmax` and `maximum_element_size`, their values must agree. |

(python-api-meshing-fem-study-defaults-discrete-realization)=
## Discrete realization

The final mesh combines the defaults with local constraints. The resolved Poisson solver (`hypre_krylov`, `cudss_direct`, or `cudss_fp32_refined`) and BB preconditioner are separate choices.

## 5. Control Room

Under **Study → Execution → Geometry order** select **Auto**, **Linear**
or **Quadratic**. After **Apply** run **Mesh → Build**. Recompute the
equilibrium on the new geometry. Check support for the requested device
and interactions before using the result.

Open **Study → Execution → Magnetization order**, choose **P1 linear** or
**P2 quadratic**, and press **Apply**. Reopening the project preserves
this setting in the scene and Python script.

Route: `Model Explorer -> Universe / Airbox -> Mesh` (`apps/control-room/src/modules/inspector/inspectors/universe/AirboxMeshSizingSpecs.tsx`, `AirboxMeshParametersInspectorSpecPanel`) and
`Model Explorer -> Mesh` / `Objects -> <object> -> Mesh` (`apps/control-room/src/modules/inspector/inspectors/mesh/MeshRootSpec.tsx`, `apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx`) author exterior air sizing and per-object
FEM sizing/order before executing **Apply & Build Shared-Domain Mesh** (`mesh.build-shared-domain`). See
{doc}`/frontend/meshing/index`, {doc}`/frontend/meshing/object-mesh`, and {doc}`/frontend/meshing/airbox-mesh` for
supported UI fields; low-level `FEM(mesh=...)` or solver-policy fields (`gpu_strategy`, `gpu_bb_preconditioner`) not rendered in Control Room remain Python-only.
See [Control Room capability register](/frontend/capability-register).

```{image} /_static/images/ui/inspector-fem-mesh-and-airbox.png
:alt: Semantic Inspector panel showing FEM object mesh and airbox parameters in Control Room
:width: 92%
```

(python-api-meshing-fem-study-defaults-implementation-mapping)=
## 6. Backend and frontend support

| Lane | Status | Notes |
|---|---|---|
| FEM CPU | P1 by default, P2 experimental | P2 requires double precision and a single uniform magnet on Tet4 for PG-BB relaxation and driven FMR. |
| FEM GPU | P1 magnetization | GPU solver policies apply to that device. |
| FDM CPU | Not applicable | Use object grid cell sizes. |
| FDM GPU | Not applicable | Use object grid cell sizes. |
| Control Room | Supported authoring | Field order belongs to Study. Mesh sizes belong to the objects and surrounding air. |

(python-api-meshing-fem-study-defaults-validation)=
## Validation

Compare one object with an explicit size and another that inherits the study default. Check which mesh changes after editing the global size.

(python-api-meshing-fem-study-defaults-limitations)=
## 7. Limitations

- Study defaults have lower precedence than explicit object/workflow policies.
- `hmax` is an alias, not a second independent value.
- A policy object does not materialize or qualify a mesh by itself.

(python-api-meshing-fem-study-defaults-scientific-bibliography)=
## 8. Scientific bibliography

1. P. G. Ciarlet, *The Finite Element Method for Elliptic Problems*, SIAM, 2002.
2. C. Geuzaine and J.-F. Remacle, “Gmsh: a three-dimensional finite element
   mesh generator,” *International Journal for Numerical Methods in Engineering*
   **79**, 1309-1331 (2009), [doi:10.1002/nme.2579](https://doi.org/10.1002/nme.2579).

(python-api-meshing-fem-study-defaults-source-code-index)=
## 9. Source-code index

| Claim | Repository path | Stable symbol | Evidence |
|---|---|---|---|
| Magnetic order | `packages/fullmag-py/src/fullmag/world.py` | `_resolve_flat_fem_hint` | Validate the study-wide choice independently of the coordinate map. |
| Study Inspector | `apps/control-room/src/modules/inspector/panels/StudyGlobalAuthoringModel.ts` | `buildStudyGlobalMergePatch` | Write the global order to the scene when the user applies the draft. |
| P2 restrictions | `crates/fullmag-plan/src/fem/p2.rs` | `validate_request` | Restrict quadratic magnetization to the supported CPU double problem. |
| Round trip | `packages/fullmag-py/tests/test_fem_magnetization_order.py` | `class FemMagnetizationOrderTest` | Exercise script, scene, stage and mesh identity round trips. |
| study-level FEM mesh policy | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L484) | [`class FEM`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L484) | constructor and API tests |
| FEM Poisson linear-solver policy | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L161) | [`class FemLinearSolverPolicy`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L161) | API and GPU Poisson contract tests |
| shared-domain assembly defaults | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L1050) | [`class SharedMeshAssemblyPolicy`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L1050) | assembly and API tests |
| stage-first solver and default setters | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L6439) | [`class StudyBuilder`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L6439) (`fem_demag_solver`, `fem_bb_preconditioner`, `fem_order`, `hmax`, `build_domain_mesh`) | builder delegation and round-trip tests |
| Geometry order | `packages/fullmag-py/src/fullmag/model/discretization.py` | `validate_fem_geometry_order` | Validate the three coordinate map choices. |
| Geometry order | `packages/fullmag-py/src/fullmag/meshing/_gmsh_quadratic.py` | `curved_occ_entities` | Identify curved CAD entities across the final volumes. |
| Geometry order | `apps/control-room/src/modules/inspector/inspectors/study/StudyExecutionModelAndSolver.tsx` | `buildExecutionDeviceRows` | Author the coordinate map separately from the magnetic order. |
| Geometry order | `packages/fullmag-py/tests/test_fem_geometry_order.py` | `class FemGeometryOrderTest` | Check the scene, script, cache key and ProblemIR for both magnetic orders. |
