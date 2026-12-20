---
title: "Free tetrahedral ferromagnet mesh"
description: "The public `object.mesh(...)` route for general unstructured FEM volume meshing."
summary: "The public `object.mesh(...)` route for general unstructured FEM volume meshing."
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-11-26
reviewed_revision: 752450f8d259ab97c76c36fe666d5474b02abe9a
source_of_truth: "current public authoring, ProblemIR lowering, mesh realization, CompactMarkerMap, and build report"
---

(public-docs-numerical-methods-meshing-fem-ferromagnet-free-tetrahedral)=
# Free tetrahedral ferromagnet mesh

(free-tetrahedral-problem-statement)=
## Problem statement

`object.mesh(...)` requests an unstructured tetrahedral volume mesh for a general magnetic body.

(free-tetrahedral-governing-equations)=
## Governing equations

For tetrahedron $K$, the determinant of three edges from vertex $0$ gives six times its signed volume. The sign records the vertex orientation.

```{math}
:label: eq-free-tetrahedral-contract
V_K=\frac{1}{6}\det[\mathbf{x}_1-\mathbf{x}_0,\mathbf{x}_2-\mathbf{x}_0,\mathbf{x}_3-\mathbf{x}_0].
```

(free-tetrahedral-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $V_K$ | signed tetrahedron volume | $\mathrm{m^3}$ |
| $\mathbf{x}_i$ | tetrahedron vertex position | $\mathrm{m}$ |

(free-tetrahedral-assumptions-and-validity)=
## Assumptions and validity

The geometry must define a meshable volume. Alias pairs must agree when both forms are supplied. The exported geometric connectivity is first order; `order` controls the FEM solution space. Positive volume is necessary but sliver quality and observable convergence still require checks.

(free-tetrahedral-python-api)=
## Python API

The table is exhaustive for this public family entry point. Alias rows are alternatives, not extra simultaneous requirements.

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `hmax` | `float \| str \| None` | `None` | $\mathrm{m}$ | positive length or auto; alias of maximum_element_size | maximum size alias | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].hmax` |
| `maximum_element_size` | `float \| str \| None` | `None` | $\mathrm{m}$ | positive length or auto | maximum element-size request | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].maximum_element_size` |
| `hmin` | `float \| None` | `None` | $\mathrm{m}$ | positive and <= maximum when both supplied | minimum size alias | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].hmin` |
| `minimum_element_size` | `float \| None` | `None` | $\mathrm{m}$ | positive and <= maximum when both supplied | minimum element-size request | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].minimum_element_size` |
| `order` | `int \| None` | `None` | $1$ | integer order when supplied | FEM solution-space order request | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].order` |
| `calibrate_for` | `str \| None` | `None` | $1$ | supported calibration vocabulary | physics calibration family | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].calibrate_for` |
| `size_preset` | `str \| None` | `None` | $1$ | supported size-preset vocabulary | named sizing preset | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].size_preset` |
| `algorithm_2d` | `int \| None` | `None` | $1$ | integer Gmsh algorithm identifier | surface algorithm request | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].algorithm_2d` |
| `algorithm_3d` | `int \| None` | `None` | $1$ | integer Gmsh algorithm identifier | volume algorithm request | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].algorithm_3d` |
| `optimize` | `str \| None` | `None` | $1$ | supported Gmsh optimizer name | post-generation optimizer | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].optimize` |
| `optimize_iterations` | `int \| None` | `None` | $1$ | integer >= 1 | optimizer pass count | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].optimize_iterations` |
| `smoothing_steps` | `int \| None` | `None` | $1$ | integer >= 0 | Gmsh smoothing passes | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].smoothing_steps` |
| `size_factor` | `float \| None` | `None` | $1$ | finite and > 0 | global factor on requested sizes | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].size_factor` |
| `size_from_curvature` | `int \| None` | `None` | $1$ | integer >= 0 | curvature points control | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].size_from_curvature` |
| `curvature_factor` | `float \| None` | `None` | $1$ | finite and > 0 | curvature refinement factor | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].curvature_factor` |
| `growth_rate` | `float \| None` | `None` | $1$ | finite, > 1.0, and <= 2.5 | size-growth alias | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].growth_rate` |
| `maximum_element_growth_rate` | `float \| None` | `None` | $1$ | finite, > 1.0, and <= 2.5 | maximum growth request | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].maximum_element_growth_rate` |
| `narrow_regions` | `int \| None` | `None` | $1$ | integer >= 0 | narrow-region sampling count | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].narrow_regions` |
| `narrow_region_resolution` | `float \| None` | `None` | $1$ | finite and > 0 | narrow-region resolution | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].narrow_region_resolution` |
| `interface_maximum_element_size` | `float \| None` | `None` | $\mathrm{m}$ | finite and > 0 | interface size request | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].interface_hmax` |
| `interface_hmax` | `float \| None` | `None` | $\mathrm{m}$ | finite and > 0; alias | interface size alias | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].interface_hmax` |
| `interface_thickness` | `float \| None` | `None` | $\mathrm{m}$ | finite and > 0 | interface refinement shell | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].interface_thickness` |
| `transition_distance` | `float \| str \| None` | `None` | $\mathrm{m}$ | zero or positive length, or supported automatic value | interface transition distance | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].transition_distance` |
| `transition_growth` | `float \| None` | `None` | $1$ | finite and > 0 | interface transition growth | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].transition_growth` |
| `edge_maximum_element_size` | `float \| None` | `None` | $\mathrm{m}$ | finite and > 0 | edge size request | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].edge_hmax` |
| `edge_hmax` | `float \| None` | `None` | $\mathrm{m}$ | finite and > 0; alias | edge size alias | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].edge_hmax` |
| `edge_thickness` | `float \| None` | `None` | $\mathrm{m}$ | finite and > 0 | edge refinement shell | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].edge_thickness` |
| `edge_transition_distance` | `float \| str \| None` | `None` | $\mathrm{m}$ | positive length or supported automatic value | edge transition distance | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].edge_transition_distance` |
| `corner_maximum_element_size` | `float \| None` | `None` | $\mathrm{m}$ | finite and > 0 | corner size request | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].corner_hmax` |
| `corner_hmax` | `float \| None` | `None` | $\mathrm{m}$ | finite and > 0; alias | corner size alias | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].corner_hmax` |
| `corner_extent` | `float \| None` | `None` | $\mathrm{m}$ | finite and > 0 | corner refinement extent | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].corner_extent` |
| `corner_transition_distance` | `float \| str \| None` | `None` | $\mathrm{m}$ | positive length or supported automatic value | corner transition distance | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].corner_transition_distance` |
| `compute_quality` | `bool \| None` | `None` | $1$ | boolean when supplied | request aggregate quality | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].compute_quality` |
| `per_element_quality` | `bool \| None` | `None` | $1$ | boolean when supplied | request per-cell quality arrays | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].per_element_quality` |
| `mesh_strategy` | `str \| None` | `None` | $1$ | use free_tetrahedral for this family | explicit general tetrahedral strategy | FEM CPU source-backed; FEM GPU capability-gated | `mesh_workflow.per_geometry[].mesh_strategy` |

```python
# %% imports
import fullmag as fm

# %% stage-first study and complete free-tetrahedral request
study = fm.study("free_tetrahedral_reference")
study.engine("fem")
body = study.geometry(fm.Box(size=(80e-9, 40e-9, 20e-9)), name="body")
body.Ms = 800.0e3
body.Aex = 13.0e-12
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
body.mesh(
    mesh_strategy="free_tetrahedral",
    maximum_element_size=8e-9,
    minimum_element_size=2e-9,
    algorithm_2d=6,
    algorithm_3d=1,
    optimize="Netgen",
    optimize_iterations=1,
    smoothing_steps=1,
    size_factor=1.0,
    size_from_curvature=0,
    curvature_factor=0.5,
    growth_rate=1.3,
    narrow_regions=0,
    interface_maximum_element_size=4e-9,
    interface_thickness=4e-9,
    transition_distance=16e-9,
    edge_maximum_element_size=3e-9,
    edge_thickness=4e-9,
    edge_transition_distance=12e-9,
    corner_maximum_element_size=2e-9,
    corner_extent=3e-9,
    corner_transition_distance=8e-9,
    order=1,
    compute_quality=True,
    per_element_quality=True,
)
study.stages.add_relax(stage_id="equilibrium", dt=5.0e-13, max_steps=1)
```

(free-tetrahedral-problem-ir)=
## ProblemIR

`GeometryMeshHandle.configure` coalesces canonical names and aliases. `_mesh_spec_to_metadata` writes every `body.mesh(...)` value under the matching `mesh_workflow.per_geometry[]` entry. `_collect_mesh_workflow_metadata` derives top-level `mesh_options` from the default spec only; it is not the authoring destination for this per-object call. The build report separately records actual method and quality.

(free-tetrahedral-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

**Requested intent** is the complete `object.mesh(...)` configuration. **Resolved execution** records normalized aliases, selected effective algorithm, actual mesh method, element counts, and quality. **Validation errors** cover conflicting aliases, nonpositive sizes, minimum greater than maximum, a growth rate above `2.5`, invalid counts, and FDM `cell_size` mixed with FEM controls. Interface `transition_distance=0` is valid; edge and corner transition distances remain strictly positive when numeric. **Unsupported combinations** must be reported; the known MMG3D-with-background-fields case resolves to HXT with an explicit reason, not silently.

(free-tetrahedral-discrete-realization)=
## Discrete realization

`_apply_mesh_options` applies sizes, first-order geometric connectivity, algorithms, smoothing, optimization, and fields. `generate_mesh` dispatches supported geometries, while domain realization and `_build_shared_domain_build_report` record actual method, requested method, and fallbacks. At native FEM ingress, `CompactMarkerMap` (`FemMarkerMaps`, `backends/fem/core/fem_marker_map.hpp`) compacts canonical semantic domain and boundary markers (including canonical `0` for air) onto contiguous positive MFEM attributes `1..K` so `0` remains exclusively MFEM's absent-attribute sentinel across both CPU and GPU boundaries.

| Solver | Device | Status | Reason / Limit |
| --- | --- | --- | --- |
| FEM | CPU | implemented | General unstructured `tet4` volume meshing with compact canonical FEM marker mapping (`CompactMarkerMap`) |
| FEM | GPU | implemented (capability-gated) | Consumes realized `tet4` MeshIR with `CompactMarkerMap`, `cg_amg`/`cuDSS`, and unified CSR GPU DMI |
| FDM | CPU | not applicable | Structured Cartesian FDM grids do not use tetrahedral Gmsh meshing |
| FDM | GPU | not applicable | Structured Cartesian FDM grids do not use tetrahedral Gmsh meshing |

(free-tetrahedral-implementation-mapping)=
## Implementation mapping

The source index maps public authoring, lowering, realization, reporting, and backend consumption. Source-backed FEM CPU support does not imply that every requested topology is supported; FEM GPU remains capability-gated by the realized mesh and active runtime.

### FEM CPU/GPU plan and runtime consumption

`plan_fem` resolves the domain or per-object mesh asset, validates typed MeshIR and region ownership, and places that mesh in `FemPlanIR`; this is the planning consumer after Python realization. The production runner enters `execute_fem_with_context_in_mode`, normalizes the FEM plan, resolves CPU/GPU behavior, and calls the configuration-selected `execute_native_fem` implementation for native execution. `apply_native_fem_runtime_contract` is not a gate: after runtime observations exist, it returns `()` and only populates `ExecutionProvenance` fields such as execution mode, qualification status, data residency, CUDA-kernel use, GPU Poisson use, and hot-loop synchronization counts. A source-backed Python mesh build is therefore not itself CPU or GPU runtime proof; actual execution and its populated provenance provide that evidence.

(free-tetrahedral-validation)=
## Validation

Confirm source identity, requested and actual methods, typed cell families, complete region/boundary markers, zero inverted or degenerate cells, and the relevant quality distributions. Then refine the controlling size or layer count while holding geometry, materials, solver tolerances, and outputs fixed, and require convergence of a physical observable.

(free-tetrahedral-limitations)=
## Limitations

This page does not cover imported `FEM(mesh=...)`, boundary layers, or thin-film/swept topology. `mesh_strategy="free_tetrahedral"` requests the family, but only the realized typed cells prove it.

(free-tetrahedral-scientific-bibliography)=
## Scientific bibliography

- C. Geuzaine and J.-F. Remacle, "Gmsh: a three-dimensional finite element mesh generator with built-in pre- and post-processing facilities," *International Journal for Numerical Methods in Engineering* **79** (2009), 1309-1331, [doi:10.1002/nme.2579](https://doi.org/10.1002/nme.2579).
- C. Abert, "Micromagnetics and spintronics: models and numerical methods," *European Physical Journal B* **92**, 120 (2019), [doi:10.1140/epjb/e2019-90599-6](https://doi.org/10.1140/epjb/e2019-90599-6).

(free-tetrahedral-source-code-index)=
## Source-code index

| Repository path | Stable symbol | Responsibility |
| --- | --- | --- |
| [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L1679) | [`class GeometryMeshHandle`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L1679) | Public object.mesh authoring and validation. |
| [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L8749) | [`_mesh_spec_to_metadata`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L8749) | Per-object ProblemIR lowering. |
| [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L8875) | [`_collect_mesh_workflow_metadata`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L8875) | Generator mesh_options lowering. |
| [`packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L158) | [`_apply_mesh_options`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L158) | Gmsh option normalization and effective algorithm. |
| [`packages/fullmag-py/src/fullmag/meshing/_gmsh_generators.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_generators.py#L322) | [`generate_mesh`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_generators.py#L322) | Geometry-specific free volume generation. |
| [`packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py#L30) | [`_build_shared_domain_build_report`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py#L30) | Requested/resolved method and fallback report. |
| [`packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L4283) | [`realize_fem_domain_mesh_asset_from_components_with_report`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L4283) | FEM domain MeshIR realization. |
| [`crates/fullmag-plan/src/fem.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fem.rs#L4287) | [`plan_fem`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fem.rs#L4287) | Validated MeshIR consumption and FEM plan construction. |
| [`crates/fullmag-runner/src/dispatch.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/dispatch.rs#L2440) | [`execute_fem_with_context_in_mode`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/dispatch.rs#L2440) | Production plan normalization and CPU/GPU native execution routing. |
| [`crates/fullmag-runner/src/dispatch.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/dispatch.rs#L3509) | [`execute_native_fem`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/dispatch.rs#L3509) | Configuration-selected native CPU/GPU execution implementation. |
| [`backends/fem/core/fem_marker_map.hpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/core/fem_marker_map.hpp#L17) | [`class CompactMarkerMap`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/core/fem_marker_map.hpp#L17) | Compact canonical domain/boundary FEM markers onto contiguous positive MFEM attributes. |
| [`crates/fullmag-runner/src/dispatch.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/dispatch.rs#L3363) | [`apply_native_fem_runtime_contract`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/dispatch.rs#L3363) | Populates runtime provenance fields after observations exist; returns `()`. |
