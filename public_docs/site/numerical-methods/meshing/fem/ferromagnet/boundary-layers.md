---
title: "FEM boundary-layer mesh controls"
description: "How a Gmsh boundary-layer request differs from a layered film mesh."
summary: "How a Gmsh boundary-layer request differs from a layered film mesh."
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-11-26
reviewed_revision: 752450f8d259ab97c76c36fe666d5474b02abe9a
source_of_truth: "current public authoring, ProblemIR lowering, mesh realization, and build report"
---

(public-docs-numerical-methods-meshing-fem-ferromagnet-boundary-layers)=
# FEM boundary-layer mesh controls

(boundary-layers-problem-statement)=
## Problem statement

Gmsh's `BoundaryLayer` field refines a 2D mesh along curves. On a
closed 3D magnet such as a box, each edge belongs to two faces and Gmsh
can stop with “Only 2D Boundary Layers are supported.” To divide a 3D
film into an exact number of layers, use a {doc}`swept-prism` mesh.

(boundary-layers-governing-equations)=
## Governing equations

For a geometric sequence, each requested layer thickness is multiplied by the ratio $q$. Starting at $d_0$, layer $j$ has thickness

```{math}
:label: eq-boundary-layers-contract
d_j=d_0q^j,\qquad j=0,\ldots,N-1.
```

(boundary-layers-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $d_0$ | first requested layer thickness | $\mathrm{m}$ |
| $q$ | requested layer stretching ratio | $1$ |
| $N$ | requested layer count | $1$ |

(boundary-layers-assumptions-and-validity)=
## Assumptions and validity

Choose a surface or curve explicitly. A surface selects its boundary
curves. Numeric Gmsh tags can change after geometry edits. A selector
can find the intended entity again when you rebuild the geometry.

(boundary-layers-python-api)=
## Python API

These settings describe the field stored in the mesh recipe.

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `boundary_layer_count` | `int \| None` | `None` | $1$ | coerced with int(...), then result must be >= 1; non-integral numeric values truncate toward zero | requested layer count | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow.per_geometry[].boundary_layer_count` |
| `boundary_layer_thickness` | `float \| None` | `None` | $\mathrm{m}$ | finite and > 0 when supplied | first-wall spacing passed as hwall_n and thickness | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow.per_geometry[].boundary_layer_thickness` |
| `boundary_layer_stretching` | `float \| None` | `None` | $1$ | finite and > 0 when supplied | successive-layer growth ratio | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow.per_geometry[].boundary_layer_stretching` |
| `boundary_layer_target_surface_tags` | `Sequence[int] \| None` | `None` | $1$ | positive integer entity tags | explicit target surfaces; their boundary curves are derived | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow.per_geometry[].boundary_layer_target_surface_tags` |
| `boundary_layer_target_curve_tags` | `Sequence[int] \| None` | `None` | $1$ | positive integer entity tags | explicit target curves | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow.per_geometry[].boundary_layer_target_curve_tags` |
| `boundary_layer_target_surface_selectors` | `Sequence[Mapping[str, object]] \| None` | `None` | $1$ | each item must be a selector mapping | semantic surface targets resolved at build time | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow.per_geometry[].boundary_layer_target_surface_selectors` |
| `boundary_layer_target_curve_selectors` | `Sequence[Mapping[str, object]] \| None` | `None` | $1$ | each item must be a selector mapping | semantic curve targets resolved at build time | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow.per_geometry[].boundary_layer_target_curve_selectors` |

This snippet records the request so you can inspect its parameters. It
stops before mesh generation. For a working 3D film, see the
{doc}`two-layer prism example </python-api/meshing/fem/ferromagnet/boundary-layers>`.

```python
# %% imports
import fullmag as fm

# %% stage-first study and a target-bearing mesh recipe
study = fm.study("boundary_layer_reference")
study.engine("fem")
film = study.geometry(
    fm.Box(size=(80e-9, 40e-9, 8e-9), name="film"),
    name="film",
)
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
film.mesh(
    maximum_element_size=6e-9,
    boundary_layer_count=3,
    boundary_layer_thickness=1e-9,
    boundary_layer_stretching=1.25,
    boundary_layer_target_surface_tags=[1],
    compute_quality=True,
)
study.stages.add_relax(stage_id="equilibrium", dt=5.0e-13, max_steps=1)
```

(boundary-layers-problem-ir)=
## ProblemIR

`GeometryMeshHandle.configure` normalizes the four target forms and `_mesh_spec_to_metadata` writes them under the matching `mesh_workflow.per_geometry[]` entry. `_collect_mesh_workflow_metadata` uses `mesh_workflow.mesh_options` only for the default mesh spec, not for this `film.mesh(...)` request. Tags and selectors are requested intent; selector-resolution records and `BoundaryLayerResult` are resolved evidence.

(boundary-layers-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

| Check | What to look for |
|---|---|
| Requested intent | Count, first spacing, ratio and targets in the recipe. |
| Resolved execution | `applied` means Gmsh accepted the field. Missing targets or a failed surface lookup give `ignored`. If `setAsBoundaryLayer` fails, the status is `degraded`. |
| Validation errors | Provide a positive thickness, valid tags and a count of at least one. Integer conversion precedes the range check, so `3.9` becomes `3` and `0.9` is rejected. |
| Unsupported combinations | An accepted field can still fail when Gmsh meshes a closed 3D magnet. |

(boundary-layers-discrete-realization)=
## Discrete realization

`_add_boundary_layer_field` converts selected surfaces to boundary curves, sets `CurvesList`, `hwall_n`, `thickness`, `ratio`, and `NbLayers`, then calls `setAsBoundaryLayer`. This is a Gmsh field request; the extracted cell topology and build report remain authoritative.

| Solver | Device | Status | Reason / Limit |
| --- | --- | --- | --- |
| FEM | CPU | unsupported on closed 3D magnets | The field requires 2D boundary curves. |
| FEM | GPU | unsupported on closed 3D magnets | The same mesh must be built before the GPU solve. |
| FDM | CPU | not applicable | Structured Cartesian FDM grids do not use Gmsh boundary-layer fields |
| FDM | GPU | not applicable | Structured Cartesian FDM grids do not use Gmsh boundary-layer fields |

(boundary-layers-implementation-mapping)=
## Implementation mapping

The field helper runs during meshing. Only a completed mesh can reach
`plan_fem`, which validates region ownership and the element topology
before storing the mesh in `FemPlanIR`.

(boundary-layers-validation)=
## Validation

Check which curves matched the requested surface. If a mesh was built,
inspect the element types and layer spacing at the target. For a film,
count the prism layers on a cross section.

(boundary-layers-limitations)=
## Limitations

A configured layer without targets is deliberately ignored. The implementation sets both `hwall_n` and `thickness` from `boundary_layer_thickness`; it does not document that value as total geometric-series thickness. Tag-based targeting is not stable across geometry revisions.

(boundary-layers-scientific-bibliography)=
## Scientific bibliography

- C. Geuzaine and J.-F. Remacle, "Gmsh: a three-dimensional finite element mesh generator with built-in pre- and post-processing facilities," *International Journal for Numerical Methods in Engineering* **79** (2009), 1309-1331, [doi:10.1002/nme.2579](https://doi.org/10.1002/nme.2579).
- C. Abert, "Micromagnetics and spintronics: models and numerical methods," *European Physical Journal B* **92**, 120 (2019), [doi:10.1140/epjb/e2019-90599-6](https://doi.org/10.1140/epjb/e2019-90599-6).

(boundary-layers-source-code-index)=
## Source-code index

| Repository path | Stable symbol | Responsibility |
| --- | --- | --- |
| [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L1679) | [`class GeometryMeshHandle`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L1679) | Public object.mesh arguments and validation. |
| [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L8749) | [`_mesh_spec_to_metadata`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L8749) | Per-object ProblemIR metadata lowering. |
| [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L8875) | [`_collect_mesh_workflow_metadata`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L8875) | Requested mesh_options lowering. |
| [`packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L158) | [`_apply_mesh_options`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L158) | Selector resolution and field-plan application. |
| [`packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L701) | [`_add_boundary_layer_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L701) | Gmsh boundary-layer status and realization. |
| [`packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py#L442) | [`_build_mesh_operation_statuses`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py#L442) | Requested/resolved operation statuses. |
| [`packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L4283) | [`realize_fem_domain_mesh_asset_from_components_with_report`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L4283) | FEM domain mesh realization and report. |
| [`crates/fullmag-plan/src/fem.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fem.rs#L4287) | [`plan_fem`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fem.rs#L4287) | Validated MeshIR consumption and FEM plan construction. |
| [`crates/fullmag-runner/src/dispatch.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/dispatch.rs#L2440) | [`execute_fem_with_context_in_mode`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/dispatch.rs#L2440) | Production plan normalization and CPU/GPU native execution routing. |
| [`crates/fullmag-runner/src/dispatch.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/dispatch.rs#L3509) | [`execute_native_fem`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/dispatch.rs#L3509) | Configuration-selected native CPU/GPU execution implementation. |
| [`crates/fullmag-runner/src/dispatch.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/dispatch.rs#L3363) | [`apply_native_fem_runtime_contract`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/dispatch.rs#L3363) | Populates runtime provenance fields after observations exist; returns `()`. |
