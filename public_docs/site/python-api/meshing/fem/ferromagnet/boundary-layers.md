---
title: Boundary-Layer API
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-meshing-fem-ferromagnet-boundary-layers)=
# Boundary-Layer API

(python-api-meshing-fem-ferromagnet-boundary-layers-symbols-and-si-units)=
## Symbols and SI units
Lengths are in metres. Counts and stretching ratios are dimensionless.

(python-api-meshing-fem-ferromagnet-boundary-layers-assumptions-and-validity)=
## Assumptions and validity

Gmsh's `BoundaryLayer` field works on 2D meshes. On a closed 3D object such
as `fm.Box`, each edge borders two surfaces. Selecting such an edge can stop
mesh generation with “Only 2D Boundary Layers are supported.” The same
restriction applies on FEM CPU and FEM GPU.

(python-api-meshing-fem-ferromagnet-boundary-layers-problem-statement)=
## 1. Which settings to use

For a thin 3D film, use `film.mesh.thin_film(...)` with an exact number of
prism layers. The example below places two layers across a 4 nm film.

You can still read and edit the `boundary_layer_*` settings in a mesh
recipe. They describe a field along selected curves. A surface selector
identifies the curves along that surface's boundary. Check the mesh report
after building. A field marked `applied` only tells you that Gmsh accepted
the field settings.

(python-api-meshing-fem-ferromagnet-boundary-layers-governing-equations)=
## 2. Physical and mathematical explanation

For a first spacing $t_1$ and a growth ratio $s$, the ideal spacings and
total thickness $T$ follow a geometric series.

$$
t_i \;=\; t_1\,s^{\,i-1}, \qquad T \;=\; \sum_{i=1}^{N} t_i,
$$

Fullmag passes the same input length to Gmsh's `hwall_n` and `thickness`.
The formula describes the requested grading. It does not predict the number
of elements Gmsh will generate.

| Symbol | Meaning | SI unit |
|---|---|---|
| $t_1$ | first-layer wall thickness (`boundary_layer_thickness`, Gmsh `hwall_n`) | $\mathrm{m}$ |
| $t_i$ | thickness of the $i$-th layer | $\mathrm{m}$ |
| $s$ | stretching ratio (`boundary_layer_stretching`) | $1$ |
| $T$ | resulting total boundary-layer stack thickness | $\mathrm{m}$ |
| $N$ | number of layers (`boundary_layer_count`) | $1$ |

## 3. Supported alternative for a thin 3D film

Build the film and the surrounding air in one mesh. The pyramids connect
the prism layers in the film to the tetrahedra in the air.

```python
# %% FEM film with exact prismatic layers through its thickness
import fullmag as fm

nm = 1.0e-9
study = fm.study("thin_film_prism_layers")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(1.2e-6, 600 * nm, 550 * nm))
study.universe.mesh(
    minimum_element_size=8 * nm,
    maximum_element_size=100 * nm,
    maximum_element_growth_rate=1.3,
    grading="geometric",
)

film = study.geometry(fm.Box(size=(500 * nm, 125 * nm, 4 * nm)), name="film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
film.mesh.thin_film(
    minimum_element_size=3 * nm,
    maximum_element_size=5 * nm,
    layers=2,
    topology="prismatic",
    exact_layers=True,
    transition="pyramid_to_tetrahedra",
    order=1,
)

study.exchange()
study.demag(model="airbox", variant="robin")
study.build_domain_mesh()
study.stages.add_relax(
    stage_id="equilibrium",
    algorithm="projected_gradient_bb",
    tolT=1.0e-6,
    max_steps=50_000,
)
```

Check the layer count and element quality in the mesh report. Changing
the film thickness or the mesh sizes requires a new mesh.

(python-api-meshing-fem-ferromagnet-boundary-layers-python-api)=
## 4. Exact API

`object.mesh(...)` stores these fields in `PerObjectMeshRecipe`.

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `boundary_layer_count` | `int \| None` | `None` | $1$ | integer >= 1 | layer count | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow` |
| `boundary_layer_thickness` | `float \| None` | `None` | $\mathrm{m}$ | positive finite float | first-layer wall thickness (`hwall_n`) | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow` |
| `boundary_layer_stretching` | `float \| None` | `None` | $1$ | positive finite float (runtime fallback 1.2) | thickness growth ratio between layers | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow` |
| `boundary_layer_target_surface_selectors` | `Sequence[Mapping[str, object]] \| None` | `None` | $1$ | semantic selector dicts | target surfaces (converted to boundary curves) | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow` |
| `boundary_layer_target_curve_selectors` | `Sequence[Mapping[str, object]] \| None` | `None` | $1$ | semantic selector dicts | target edges / curves | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow` |
| `boundary_layer_target_surface_tags` | `Sequence[int] \| None` | `None` | $1$ | Gmsh surface tags | raw numeric surface targets | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow` |
| `boundary_layer_target_curve_tags` | `Sequence[int] \| None` | `None` | $1$ | Gmsh curve tags | raw numeric curve targets | FEM recipe only, unsupported on closed 3D magnets | `mesh_workflow` |

Use selectors when editing a saved recipe. Numeric Gmsh tags can change
when you rebuild the geometry.

(python-api-meshing-fem-ferromagnet-boundary-layers-problem-ir)=
## ProblemIR
The object settings are stored in `mesh_workflow.per_geometry[*]`. Study
defaults appear in `mesh_workflow.mesh_options` or `default_mesh`.

(python-api-meshing-fem-ferromagnet-boundary-layers-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

| Check | What to look for |
|---|---|
| Requested intent | The saved recipe contains the layer count, thickness, ratio and selected targets. |
| Resolved execution | `MeshOperationStatus` reports `ignored` when no targets match. Check the final mesh separately. |
| Validation errors | Provide a positive count, thickness and stretching ratio. |
| Unsupported combinations | An explicit `MeshOperation(kind="boundary_layers", params=...)` in `operations` raises `ValueError` during the shared mesh build. |

(python-api-meshing-fem-ferromagnet-boundary-layers-discrete-realization)=
## Discrete realization
The current helper converts selected surfaces to boundary curves and configures
Gmsh `BoundaryLayer` with `CurvesList`. Gmsh only supports this field in 2D; a
3D edge adjacent to two surfaces fails during mesh generation. A field setup
status does not certify that elements were generated.

## 5. How to set it in Control Room

```
Model Explorer
└── Objects
    └── <object>
        └── Mesh            → selection kind: object.mesh
```

Open **Backend Mesh Parameters** to inspect saved boundary-layer
settings. To mesh a thin film, use **Thin-Film Sweep Strategy** in
the {doc}`object mesh panel <../../../../frontend/meshing/object-mesh>`.

(python-api-meshing-fem-ferromagnet-boundary-layers-implementation-mapping)=
## 6. Backend support

| Solver | Device | Status | Notes |
|---|---|---|---|
| FEM | CPU | unsupported | Gmsh cannot apply this 2D field to a closed 3D magnet. |
| FEM | GPU | unsupported | The mesh is built by the same Gmsh path. |
| FDM | CPU/GPU | not applicable | FDM uses a Cartesian grid. |

(python-api-meshing-fem-ferromagnet-boundary-layers-validation)=
## Validation

Check the target curves, the field status and the final element types.
In the film example, inspect a cross section to confirm that the two
prism layers span the thickness.

(python-api-meshing-fem-ferromagnet-boundary-layers-limitations)=
## 7. Limitations and known pitfalls

An empty target list leaves the mesh unchanged. A surface tag from a previous
build may point to a different face after a geometry change. If the build
fails on an edge shared by two faces, changing the stretching ratio cannot
resolve that geometry restriction.

(python-api-meshing-fem-ferromagnet-boundary-layers-scientific-bibliography)=
## 8. Scientific bibliography

1. C. Geuzaine and J.-F. Remacle, “Gmsh,” *Int. J. Numer. Methods Eng.* **79**, 1309–1331 (2009).

(python-api-meshing-fem-ferromagnet-boundary-layers-source-code-index)=
## 9. Source-code index

| Claim | Path | Symbol | Evidence |
|---|---|---|---|
| object boundary-layer recipe validation and lowering | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L694) | [`class PerObjectMeshRecipe`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L694) | recipe validation tests |
| mesh operation dataclass schema (fail-closed at build) | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L583) | [`class MeshOperation`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L583) | fail-closed operation tests |
| boundary-layer authoring handle | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L1811) | [`GeometryMeshHandle.configure`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L1811) | signature (`boundary_layer_*`) |
| Gmsh `BoundaryLayer` field (`hwall_n` first-layer thickness, explicit targets) | [`packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L703) | [`_add_boundary_layer_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L703) | boundary-layer field tests |
| fail-closed validation of declared mesh operations | [`packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L927) | [`_validate_declared_mesh_operations`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L927) | fallback and rejection tests |
| boundary-layer `MeshOperationStatus` reporting | [`packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py#L518) | [`MeshOperationStatus`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py#L585) | mesh build report tests |
| Control Room object mesh inspector | [`apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx#L181) | [`ObjectMeshInspectorSpecPanel`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx#L181) | frontend inspector component |
