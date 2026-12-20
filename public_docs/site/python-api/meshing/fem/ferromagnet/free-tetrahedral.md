---
title: Free-Tetrahedral API
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-meshing-fem-ferromagnet-free-tetrahedral)=
# Free-Tetrahedral API

(python-api-meshing-fem-ferromagnet-free-tetrahedral-symbols-and-si-units)=
## Symbols and SI units

All mesh sizes and the exchange length are in metres. The polynomial order is dimensionless.

(python-api-meshing-fem-ferromagnet-free-tetrahedral-assumptions-and-validity)=
## Assumptions and validity

Use free tetrahedra for curved or irregular solids where you do not need a prescribed stack of layers.

(python-api-meshing-fem-ferromagnet-free-tetrahedral-problem-statement)=
## 1. When to use it

By default, `object.mesh(...)` asks Gmsh to fill the object with
unstructured tetrahedra. For a thin film, use {doc}`thin-film-tetrahedral`
to control the spacing through its thickness or {doc}`swept-prism` to
fix the layer count. If you have an existing mesh, see {doc}`imported-mesh`.

(python-api-meshing-fem-ferromagnet-free-tetrahedral-governing-equations)=
## 2. Physical and mathematical explanation

The exchange length gives a starting scale for `maximum_element_size`. It compares exchange stiffness with the magnetostatic energy scale:

$$
l_{\mathrm{ex}} = \sqrt{\frac{2A}{\mu_0 M_s^2}},
$$

where $A$ — exchange stiffness ($\mathrm{J\,m^{-1}}$), $M_s$ — saturation
magnetization ($\mathrm{A\,m^{-1}}$), $\mu_0$ — vacuum permeability
($\mathrm{H\,m^{-1}}$). To resolve a domain wall, begin with elements comparable to or smaller than $l_{\mathrm{ex}}$, then check convergence of the quantity of interest.

| Symbol | Meaning | SI unit |
|---|---|---|
| $l_{\mathrm{ex}}$ | exchange length | $\mathrm{m}$ |
| $A$ | exchange stiffness | $\mathrm{J\,m^{-1}}$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | vacuum permeability | $\mathrm{H\,m^{-1}}$ |

## 3. Python example

```python
# %% Free-tetrahedral object mesh
import fullmag as fm

nm = 1.0e-9

study = fm.study("free_tetrahedral_example")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")

study.universe(mode="manual", size=(800 * nm, 400 * nm, 300 * nm))
study.universe.mesh(
    minimum_element_size=8 * nm,
    maximum_element_size=80 * nm,
    maximum_element_growth_rate=1.5,
    grading="geometric",
)

film = study.geometry(fm.Box(300 * nm, 100 * nm, 5 * nm), name="film")
film.Ms = 800.0e3          # A/m
film.Aex = 13.0e-12        # J/m
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
film.mesh(
    minimum_element_size=2.5 * nm,
    maximum_element_size=5 * nm,
    order=1,
    compute_quality=True,
)

study.exchange()
study.demag(model="airbox", variant="robin")
study.build_domain_mesh()
study.stages.add_relax(stage_id="equilibrium", algorithm="projected_gradient_bb", tolT=1.0e-6)
```

(python-api-meshing-fem-ferromagnet-free-tetrahedral-python-api)=
## 4. Python API

Signature: `object.mesh(**kwargs)` — `GeometryMeshHandle.__call__`
(`packages/fullmag-py/src/fullmag/world.py`). The most common arguments:

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `maximum_element_size` / `hmax` | `float \| str \| None` | `None` (inherits study) | $\mathrm{m}$ | finite positive | maximum element size | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `minimum_element_size` / `hmin` | `float \| str \| None` | `None` | $\mathrm{m}$ | finite positive | minimum element size | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `order` | `int \| None` | `None` | $1$ | `>= 1` | element order | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `growth_rate` / `maximum_element_growth_rate` | `float \| None` | `None` | $1$ | positive | maximum size growth rate | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `curvature_factor`, `size_from_curvature` | `float \| int \| None` | `None` | $1$ | positive | curvature fitting | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `narrow_regions`, `narrow_region_resolution` | `int \| float \| None` | `None` | $1$ | nonnegative / positive | narrow-region resolution | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `algorithm_2d`, `algorithm_3d` | `int \| None` | `None` | $1$ | Gmsh algorithm numbers | mesher algorithm selection | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `optimize`, `optimize_iterations` | `str \| int \| None` | `None` | $1$ | Gmsh optimizer name | mesh post-optimization | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `smoothing_steps` | `int \| None` | `None` | $1$ | non-negative | node smoothing | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `calibrate_for`, `size_preset`, `size_factor` | `str \| float \| None` | `None` | $1$ | preset names | calibrated size presets | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `source` | `str \| None` | `None` | $1$ | unavailable on `PerObjectMeshRecipe` (raises `ValueError`); use study-level `FEM(mesh=...)` or `study.mesh.import_(...)` | reserved per-object mesh source (fail-closed) | Unavailable (fail-closed) | `none` |
| `compute_quality`, `per_element_quality` | `bool \| None` | `None` | $1$ | bool | quality statistics request | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |

Advanced recipes (`PerObjectMeshRecipe`) additionally expose
`mesh_strategy="free_tetrahedral"`, Gmsh algorithms, size fields (`size_field`),
ordered operations (currently fail-closed on build), and boundary layers — see
{doc}`boundary-layers` and the source index below. For FEM GPU demagnetization
performance on tetrahedral meshes see {ref}`numerical-methods-performance-fem-gpu-demag`.

Failure behavior: non-positive sizes, `order < 1`, and contradictory aliases raise
`ValueError` immediately, before any mesh is built.

ProblemIR mapping: fields land in the canonical object recipe
(`PerObjectMeshRecipe`) and then in the mesh workflow metadata.

(python-api-meshing-fem-ferromagnet-free-tetrahedral-problem-ir)=
## ProblemIR

`mesh_workflow` stores the object sizing settings alongside the study defaults.

(python-api-meshing-fem-ferromagnet-free-tetrahedral-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

| Check | What to look for |
|---|---|
| Requested intent | The element sizes and order requested for the object. |
| Resolved execution | Check the tetrahedron sizes and quality near curved surfaces. |
| Validation errors | Use finite, positive size limits and keep the minimum below or equal to the maximum. |
| Unsupported combinations | For a fixed number of layers, choose a swept prism mesh. |

(python-api-meshing-fem-ferromagnet-free-tetrahedral-discrete-realization)=
## Discrete realization

Gmsh fills the volume with tetrahedra. Edges close to a curve or interface can be shorter than the bulk target.

## 5. Control Room

```
Model Explorer
└── Objects
    └── <object>
        └── Mesh            → selection kind: object.mesh
```

The **Object Mesh Policy** inspector (`apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx`, `ObjectMeshInspectorSpecPanel`): the
*Element Size Parameters*, *Mesh Size Presets*, and *Backend Mesh Parameters*
groups (Gmsh algorithms, optimizer, quality). **Apply Object Policy** writes the
recipe; **Build Mesh** materializes it. Full description:
{doc}`../../../../frontend/meshing/object-mesh`.

(python-api-meshing-fem-ferromagnet-free-tetrahedral-implementation-mapping)=
## 6. Backend support

| Solver | Device | Status | Notes |
|---|---|---|---|
| FEM | CPU | implemented | Gmsh free-tet, full quality pipeline |
| FEM | GPU | capability-gated | identical content-addressed mesh; coverage gated |
| FDM | CPU/GPU | not applicable | use the FDM meshing API ({doc}`../../fdm/index`) |

(python-api-meshing-fem-ferromagnet-free-tetrahedral-validation)=
## Validation

Compare the largest elements in the magnet with its exchange length. Reduce the size target and check that the quantity you measure converges.

(python-api-meshing-fem-ferromagnet-free-tetrahedral-limitations)=
## 7. Limitations

- Tetrahedra do not guarantee through-thickness layers — for films with strong
  resolution anisotropy prefer {doc}`swept-prism`.
- `maximum_element_size` is a target, not a local guarantee; realized extrema are
  in the build report.

(python-api-meshing-fem-ferromagnet-free-tetrahedral-scientific-bibliography)=
## 8. Scientific bibliography

1. C. Geuzaine and J.-F. Remacle, “Gmsh,” *Int. J. Numer. Methods Eng.* **79**, 1309–1331 (2009).
2. A. Hubert and R. Schäfer, *Magnetic Domains*, Springer, 1998.

(python-api-meshing-fem-ferromagnet-free-tetrahedral-source-code-index)=
## 9. Source-code index

| Claim | Path | Symbol | Evidence |
|---|---|---|---|
| free-tetrahedral object policy and lowering | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L694) | [`class PerObjectMeshRecipe`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L694) | validation tests |
| `object.mesh(...)` facade | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L1681) | `GeometryMeshHandle.__call__` / `configure` | signature and validation in code |
| size fields | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L2169) | `GeometryMeshHandle.size_field` | method signature |
