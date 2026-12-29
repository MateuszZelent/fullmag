---
title: FEM Meshing API
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-meshing-fem-root)=
# FEM Meshing API

(python-api-meshing-fem-problem-statement)=
## Problem statement

Use `FEM(...)` for study defaults. Refine individual magnets, regions or the surrounding air as needed. The builder combines the policies into one conforming mesh.

(python-api-meshing-fem-governing-equations)=
## Governing equations

Use `study.fem_magnetization_order(1)` or `study.fem_magnetization_order(2)`
to select the magnetic field space for all objects. Keep Tet4 connectivity
with `order=1` in both cases. To detect curved CAD faces and edges, use
`study.fem_geometry_order("auto")` before the first stage. This setting
applies to the entire shared geometry, including the air. Neither choice
sets the scalar potential order. See {doc}`../../discretization/fem` for the two interpolants,
the nickel example and the support limits.

After selecting order 2, call `study.fem_p2_formulation("lagrange_consistent")`
before adding stages to use nodal P2 for both equilibrium and driven response.
Keep the default `bernstein_lumped` for existing studies. A state saved with
one basis cannot serve as input to the other, even on the same mesh.

(python-api-meshing-fem-symbols-and-si-units)=
## Symbols and SI units

Element sizes, airbox geometry, layer thicknesses, interface distances, and transition distances use
SI metres ($\mathrm{m}$). Orders, counts, algorithms, ratios, and quality controls are dimensionless ($1$).

(python-api-meshing-fem-assumptions-and-validity)=
## Assumptions and validity

Order is at least one. A positive maximum element size is required. `hmax` is an alias and must agree
with `maximum_element_size` when both are present. Imported mesh references are nonempty and remain
subject to native validation. Element-family/device support is capability-gated.

(python-api-meshing-fem-python-api)=
## Python API

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---:|---:|---|---|---|---|
| `FEM.order` | `int` | required | $1$ | Positive integer. Use `1` with an explicit magnetization order. | Mesh order, also used as the legacy field order if no separate order is set. | FEM CPU and GPU | `problem_meta.runtime_metadata.mesh_workflow.fem.order` |
| `FEM.magnetization_order` | `Literal[1, 2] \| None` | `None` | $1$ | `1` or `2` with Tet4 connectivity. Omit for legacy settings. | Polynomial order of reduced magnetization. | P1 on FEM CPU and GPU. P2 on FEM CPU double with Tet4. | `backend_policy.discretization_hints.fem.order` |
| `FEM.p2_formulation` | `FemP2Formulation \| None` | `None` | $1$ | Requires explicit magnetic order 2. Choose `bernstein_lumped` or `lagrange_consistent`. | Omission preserves lumped Bernstein P2. Consistent P2 uses Lagrange nodal values, full mass and a quadrature multiplier. | FEM CPU double on Tet4 with air. | `backend_policy.discretization_hints.fem.p2_formulation` |
| `FEM.geometry_order` | `Literal["auto", "linear", "quadratic"] \| None` | `None` | $1$ | Exact lowercase value. Select FEM before the first stage. Use connectivity order 1. | Coordinate map for materials and air. Omission preserves the previous recipe. | FEM Build. Curved Solve requires explicit operator and device support. | `backend_policy.discretization_hints.fem.geometry_order` |
| `FEM.maximum_element_size` | `float \| None` | `None` | $\mathrm{m}$ | Finite and positive; required unless `hmax` is supplied. | Canonical study-level maximum-size target. | FEM | `backend_policy.discretization_hints.fem.hmax` |
| `FEM.hmax` | `float \| None` | `None` | $\mathrm{m}$ | Finite positive alias; equal to `maximum_element_size` when both are supplied. | Compatibility spelling of the same target. | FEM | `backend_policy.discretization_hints.fem.hmax` |
| `FEM.mesh` | `str \| None` | `None` | $1$ | Nonempty when present; asset is revalidated during extraction. | Imported or prebuilt FEM mesh reference. | FEM import/extraction path | `backend_policy.discretization_hints.fem.mesh` |
| `FEM.demag_solver_policy` | `FemLinearSolverPolicy \| None` | `None` | $1$ | Typed solver policy (`solver`, `preconditioner`, `rtol`, `atol`, `max_iterations`, `print_level`, `gpu_strategy`). | Algebraic Poisson/demag solver request; not mesh geometry. | FEM demagnetization lanes | `backend_policy.discretization_hints.fem.demag_solver_policy` |
| `FEM.gpu_bb_preconditioner` | `str \| None` | `None` | $1$ | `auto`, `none`, or `exchange_mass`. Explicit values require FEM GPU `projected_gradient_bb` relaxation. | GPU BB search direction. Omission and `auto` resolve to the qualified `exchange_mass` default when eligible; `none` forces the raw tangent gradient; explicit `exchange_mass` fails closed if unavailable. | FEM GPU `projected_gradient_bb` qualified (default `auto` -> `exchange_mass`). | `backend_policy.discretization_hints.fem.gpu_bb_preconditioner` |

### FEM GPU demag solver strategy and BB preconditioning

Set `FemLinearSolverPolicy.gpu_strategy` with `study.fem_demag_solver(...)` or `fm.fem_demag_solver(...)`.
The default `"auto"` selects FP64 cuDSS when available within the memory budget. Otherwise it records
the fallback to hypre. Use `"cg_amg"` for Krylov or `"cudss"` to require FP64 cuDSS.
The experimental `"cudss_fp32"` strategy requires a strict FEM GPU Poisson run or relaxation with
`precision="double"`. It uses FP32 factors and FP64 refinement. A failed factorization or residual
check stops the run. The performance data below apply to the existing FP64 strategies.

For GPU relaxation, `study.fem_bb_preconditioner(policy)` / `fm.fem_bb_preconditioner(policy)` sets `FEM.gpu_bb_preconditioner`, where `"auto"` resolves to the qualified device-resident `exchange_mass` preconditioner by default. See {ref}`numerical-methods-performance-fem-gpu-demag` and {ref}`numerical-methods-performance-fem-gpu-kernels` for measured RTX A/B parity and speedup evidence.

```python
# %% FEM mesh and relaxation
import fullmag as fm

nm = 1.0e-9
study = fm.study("fem_meshing_api")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.fem_magnetization_order(1)

study.universe(mode="manual", size=(800 * nm, 400 * nm, 300 * nm))
study.universe.mesh(
    minimum_element_size=8 * nm,
    maximum_element_size=80 * nm,
    maximum_element_growth_rate=1.5,
    grading="geometric",
)

film = study.geometry(fm.Box(300 * nm, 100 * nm, 5 * nm), name="film")
film.mesh(
    minimum_element_size=2.5 * nm,
    maximum_element_size=5 * nm,
    order=1,
    compute_quality=True,
)
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)

study.exchange()
study.demag(model="airbox", variant="robin")
study.build_domain_mesh()
study.stages.add_relax(stage_id="equilibrium", algorithm="projected_gradient_bb", tolT=1.0e-6)
```

(python-api-meshing-fem-problem-ir)=
## ProblemIR

The table lists the fields stored for `FEM(...)`. Objects, regions and
the surrounding air have separate settings. Check the build report for
element and facet types, markers, selectors, fallbacks, quality statistics,
versions and the mesh digest.

(python-api-meshing-fem-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

Requested intent and resolved execution remain separate. Validation errors reject malformed sizes,
orders, and contradictory topology fields. Unsupported combinations fail capability checks.
Strict mode forbids silent replacement of requested prism, airbox shape, periodic, selector, or GPU
semantics.

(python-api-meshing-fem-discrete-realization)=
## Discrete realization

| Solver | Device | Contract |
|---|---|---|
| FEM | CPU | P1 by default. Experimental P2 uses Tet4 connectivity, one uniform magnetic material and double precision. Use PG-BB for lumped Bernstein or tangent Newton for consistent Lagrange before driven FMR. Check operator support before using curved geometry. |
| FEM | GPU | P1 magnetization. Quadratic scalar potential on certified pure prisms remains a separate choice. |
| FDM | CPU | Cartesian cells have no magnetic FE order. |
| FDM | GPU | Cartesian cells have no magnetic FE order. |

Meshing itself is normally a host/Gmsh operation even when the simulation executes on GPU.

(python-api-meshing-fem-implementation-mapping)=
## Implementation mapping

`FEM` owns study defaults. `PerObjectMeshRecipe`, `MeshOperation`, and `SweptMeshControls` own
ferromagnet topology. Universe and region facades add airbox and local-region policy. Backend reports
are authoritative for what ran.

(python-api-meshing-fem-validation)=
## Validation

Validate geometry/volume, conformity, markers, selectors, Jacobians, quality tails, topology
certificates, mesh and layer convergence, airbox convergence, and CPU/GPU identity using one mesh
digest.

(python-api-meshing-fem-limitations)=
## Limitations

`hmax` is a target, exact layered support is intentionally bounded, swept hex is not production
enabled in the reviewed UI gate, and general multi-object or airbox-plus-swept support is
scenario-dependent.

(python-api-meshing-fem-scientific-bibliography)=
## Scientific bibliography

1. P. G. Ciarlet, *The Finite Element Method for Elliptic Problems*, SIAM, 2002.
2. C. Geuzaine and J.-F. Remacle, “Gmsh: A 3-D finite element mesh generator with built-in pre- and post-processing facilities,” *International Journal for Numerical Methods in Engineering* **79**(11), 1309–1331 (2009), [doi:10.1002/nme.2579](https://doi.org/10.1002/nme.2579) | [Open-access HAL PDF](https://hal.science/hal-03406365v1/file/Geuzaine2009.pdf).
3. R. Anderson et al., “MFEM: A modular finite element methods library,” *Computers & Mathematics with Applications* **81**, 42–74 (2021), [doi:10.1016/j.camwa.2020.06.009](https://doi.org/10.1016/j.camwa.2020.06.009).

## Control Room

In **Model**, select a mesh, object, region or airbox to edit its
settings. Use Python for Gmsh options without a corresponding control.

| Python/API surface | Control Room path | Status | Interaction |
|---|---|---|---|
| `study.fem_geometry_order(...)` | Study → Execution → Geometry order | Supported authoring | Choose Auto, Linear or Quadratic, apply and rebuild the mesh. |
| `study.fem_magnetization_order(...)` | Study → Execution → Magnetization order | Supported authoring | Choose P1 or P2 and press Apply. The object and air sizes stay unchanged. |
| `study.universe.mesh(...)` / Airbox sizing and grading | `Model Explorer -> Universe / Airbox -> Mesh` | `supported` | Apply airbox mesh draft and trigger mesh build in Airbox Mesh Parameters ({doc}`/frontend/meshing/airbox-mesh`) |
| `Object.mesh(...)` / `ObjectRegion.mesh(...)` | `Model Explorer -> Mesh` / `Objects -> <object> -> Mesh` / `Regions` | `supported` | Apply `MeshRootInspectorSpecPanel`, `ObjectMeshInspectorSpecPanel`, or `ObjectRegionMeshInspectorPanel` draft and mark dependent mesh stale ({doc}`/frontend/meshing/object-mesh`, {doc}`/frontend/meshing/region-mesh`) |
| Unlisted Gmsh / sizing-field options | — | `Python-only` | Configured directly in Python |

See {doc}`/frontend/meshing/index`, {doc}`/frontend/meshing/quality-and-reports` and {doc}`/frontend/capability-register`.

```{image} /_static/images/ui/inspector-fem-mesh-and-airbox.png
:alt: Semantic Inspector panel configuring FEM object mesh sizing and airbox parameters
:width: 92%
```

```{image} /_static/images/ui/viewport-3d-fem-mesh-airbox.png
:alt: 3D Viewport rendering FEM tetrahedral mesh and surrounding airbox shell
:width: 92%
```

(python-api-meshing-fem-source-code-index)=
## Source-code index

| Claim | Path | Stable symbol | Responsibility | Evidence |
|---|---|---|---|---|
| Magnetic order | `packages/fullmag-py/src/fullmag/world.py` | `_resolve_flat_fem_hint` | Validate the study-wide choice and keep linear mesh geometry independent. | Source inspection |
| Study Inspector | `apps/control-room/src/modules/inspector/panels/StudyGlobalAuthoringModel.ts` | `buildStudyGlobalMergePatch` | Write the global order to the scene when the user applies the draft. | Source inspection |
| P2 restrictions | `crates/fullmag-plan/src/fem/p2.rs` | `validate_request` | Restrict quadratic magnetization to the supported CPU double problem. | Source inspection |
| Round trip | `packages/fullmag-py/tests/test_fem_magnetization_order.py` | `class FemMagnetizationOrderTest` | Exercise script, scene, stage and mesh identity round trips. | Authoring tests |
| study defaults | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L484) | [`class FEM`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L484) | order, hmax alias, imported mesh, demag solver policy, optional GPU BB policy | signature, IR, and policy validation tests |
| Poisson linear-solver policy | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L161) | [`class FemLinearSolverPolicy`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L161) | Krylov/direct GPU strategy (`auto`, `cg_amg`, `cudss`, `cudss_fp32`), tolerances, and verbosity | API and GPU Poisson contract tests |
| explicit GPU BB policy scope | [`packages/fullmag-py/src/fullmag/model/problem.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/problem.py#L2733) | [`class Problem`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/problem.py#L2733) | Rejects explicit FEM GPU BB policies outside FEM GPU `projected_gradient_bb` relaxation | [`test_explicit_policy_rejects_unsupported_execution`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/tests/test_fem_gpu_bb_preconditioner.py#L52) |
| object recipe | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L694) | [`class PerObjectMeshRecipe`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L694) | sizes, algorithms, topology, layers, fields, operations | validation and meshing tests |
| operation sequence | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L583) | [`class MeshOperation`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L583) | ordered mesh operations | serialization tests |
| typed swept controls | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L413) | [`class SweptMeshControls`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L413) | distribution, direction, family, transition, exact layers | validation tests |

```{toctree}
:maxdepth: 3

../../discretization/fem
study-defaults
../../discretization/mesh-controls
ferromagnet/index
airbox/index
regions
local-rules
build-and-quality
```
