---
title: Airbox Grading API
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-meshing-fem-airbox-grading)=
# Airbox Grading API

(python-api-meshing-fem-airbox-grading-symbols-and-si-units)=
## Symbols and SI units

Element sizes are in metres. The growth rate is dimensionless.

(python-api-meshing-fem-airbox-grading-assumptions-and-validity)=
## Assumptions and validity

Grade the air mesh when you need small elements near magnets and larger ones far away.

(python-api-meshing-fem-airbox-grading-problem-statement)=
## 1. When to use it

`study.universe.mesh(...)` controls air sizing: element size bounds and how the
size grows with distance from magnetic bodies (grading).

When to use it: always with a FEM airbox. Geometric grading gives fine elements
near objects (accurate near field) and coarse ones far away (low cost).
Impact on the simulation: an overly aggressive growth rate degrades transition
element quality; an overly gentle one inflates the element count.

(python-api-meshing-fem-airbox-grading-governing-equations)=
## 2. Physical and mathematical explanation

Grading controls discretization of the stray field, whose strength decays with
distance (dipolar $\sim r^{-3}$):

$$
\|\mathbf{H}\| \;\propto\; \frac{m}{4\pi}\, r^{-3},
$$

where $m$ — magnetic moment ($\mathrm{A\,m^{2}}$), $r$ — distance ($\mathrm{m}$).
The element size should therefore grow with $r$; for geometric grading the local
size satisfies

$$
h(\mathbf{x}) \;\le\; h_{\min} \, g^{\,d(\mathbf{x})/h_{\min}},
$$

where $h_{\min}$ — minimum size ($\mathrm{m}$), $g$ — growth rate ($1$),
$d(\mathbf{x})$ — distance to the nearest body ($\mathrm{m}$).

| Symbol | Meaning | SI unit |
|---|---|---|
| $\mathbf{H}$ | magnetic field strength | $\mathrm{A\,m^{-1}}$ |
| $m$ | magnetic moment | $\mathrm{A\,m^{2}}$ |
| $h(\mathbf{x})$ | local element size | $\mathrm{m}$ |
| $g$ | maximum size growth rate | $1$ |

## 3. Python example

```python
# %% Geometric air grading
import fullmag as fm

nm = 1.0e-9

study = fm.study("airbox_grading_example")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")

study.universe(mode="manual", size=(800 * nm, 400 * nm, 300 * nm))
study.universe.mesh(
    minimum_element_size=8 * nm,
    maximum_element_size=100 * nm,
    maximum_element_growth_rate=1.3,
    grading="geometric",
)

film = study.geometry(fm.Box(300 * nm, 100 * nm, 5 * nm), name="film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
film.mesh(minimum_element_size=2.5 * nm, maximum_element_size=5 * nm)

study.exchange()
study.demag(model="airbox", variant="robin")
study.build_domain_mesh()
study.stages.add_relax(stage_id="equilibrium", algorithm="projected_gradient_bb", tolT=1.0e-6)
```

(python-api-meshing-fem-airbox-grading-python-api)=
## 4. Python API

`study.universe.mesh(**kwargs)`:

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `minimum_element_size` / `hmin` | `float \| None` | `None` | $\mathrm{m}$ | positive | size near bodies | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `maximum_element_size` / `hmax` | `float \| None` | `None` | $\mathrm{m}$ | positive | size far from bodies | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `maximum_element_growth_rate` / `growth_rate` | `float \| None` | `None` | $1$ | positive | maximum growth rate | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `grading` | `str \| None` | `None` | $1$ | `"geometric"`, `"linear"` | grading type | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |

The advanced universe resource policy adds curvature and narrow-region resolution.
All values are **targets**, not guaranteed extrema. For FEM GPU demagnetization
performance on graded airbox meshes, see {ref}`numerical-methods-performance-fem-gpu-demag`.

Failure behavior: non-positive values → `ValueError`; mixing FDM controls
(`cell_size`) with FEM ones → `ValueError`.

ProblemIR mapping: airbox hmin/hmax/growth/grading in mesh workflow metadata;
realization in the build report.

(python-api-meshing-fem-airbox-grading-problem-ir)=
## ProblemIR

`mesh_workflow` records the air sizing limits, growth rate and grading rule.

(python-api-meshing-fem-airbox-grading-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

| Check | What to look for |
|---|---|
| Requested intent | Minimum and maximum sizes and the way they change with distance. |
| Resolved execution | Check the size distribution from the magnet surface to the outer boundary. |
| Validation errors | Specify positive sizes and a positive growth rate. |
| Unsupported combinations | Choose `linear` or `geometric` grading. |

(python-api-meshing-fem-airbox-grading-discrete-realization)=
## Discrete realization

Gmsh combines air sizing with the interface constraints. The smallest and largest elements can differ from the requested targets.

## 5. Control Room

```
Model Explorer
└── Universe / Airbox      → selection kinds: airbox.*
```

The **Airbox Mesh Parameters** inspector (`apps/control-room/src/modules/inspector/inspectors/universe/AirboxMeshSizingSpecs.tsx`, `AirboxMeshParametersInspectorSpecPanel`) configures `airbox_hmin`, `airbox_hmax`, `airbox_growth_rate`, `airbox_grading` (`auto`, `geometric`, `linear`), `airbox_curvature_factor`, and `airbox_narrow_region_resolution`. Full description: {doc}`../../../../frontend/meshing/airbox-mesh`.

```{image} /_static/images/ui/inspector-fem-mesh-and-airbox.png
:alt: Semantic Inspector Airbox Mesh Parameters showing hmin, hmax, growth rate, and grading fields
:width: 92%
```

(python-api-meshing-fem-airbox-grading-implementation-mapping)=
## 6. Backend support

| Solver | Device | Status | Notes |
|---|---|---|---|
| FEM | CPU | implemented | Gmsh size fields + grading |
| FEM | GPU | capability-gated | identical content-addressed mesh |
| FDM | CPU/GPU | not applicable | constant Cartesian step |

(python-api-meshing-fem-airbox-grading-validation)=
## Validation

Reduce the growth rate with the same airbox and magnetic mesh. Compare field accuracy, element count and the worst element quality.

(python-api-meshing-fem-airbox-grading-limitations)=
## 7. Limitations

- Growth rates well above $1.5$ usually degrade transition element quality; check
  quality statistics after the build.
- Realized extrema may deviate from the request — the report is authoritative.

(python-api-meshing-fem-airbox-grading-scientific-bibliography)=
## 8. Scientific bibliography

1. J. D. Jackson, *Classical Electrodynamics*, 3rd ed., Wiley, 1999.
2. C. Geuzaine and J.-F. Remacle, “Gmsh,” *Int. J. Numer. Methods Eng.* **79**, 1309–1331 (2009).

(python-api-meshing-fem-airbox-grading-source-code-index)=
## 9. Source-code index

| Claim | Path | Symbol | Evidence |
|---|---|---|---|
| Gmsh mesh sizing and grading options | [`packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py#L544) | [`class MeshOptions`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py#L544) | meshing and API tests |
| air sizing and grading | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L5730) | `StudyUniverseHandle.mesh` | validation and `_configure_study_universe` |
| FDM/FEM mutual exclusion | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L5751) | `StudyUniverseHandle.mesh` | `cell_size` vs FEM controls branch |
