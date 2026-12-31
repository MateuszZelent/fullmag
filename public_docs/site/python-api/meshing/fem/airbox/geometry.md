---
title: Airbox Geometry API
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-meshing-fem-airbox-geometry)=
# Airbox Geometry API

(python-api-meshing-fem-airbox-geometry-symbols-and-si-units)=
## Symbols and SI units

`size`, `center` and `padding` use metres.

(python-api-meshing-fem-airbox-geometry-assumptions-and-validity)=
## Assumptions and validity

The airbox must enclose every magnet in its transformed position.

(python-api-meshing-fem-airbox-geometry-problem-statement)=
## 1. When to use it

`study.universe(mode="manual", size=(Lx, Ly, Lz))` defines the exterior universe
(airbox) geometry: a box enclosing all magnetic objects.

A nearby outer boundary can distort the stray field inside the magnets. Moving the boundary farther away generally increases the number of air elements.

(python-api-meshing-fem-airbox-geometry-governing-equations)=
## 2. Physical and mathematical explanation

The solver finds the scalar potential in the {doc}`airbox <index>`. The negative gradient gives the magnetic field strength:

$$
\mathbf{H} = -\nabla \phi,
$$

where $\mathbf{H}$ — magnetic field strength ($\mathrm{A\,m^{-1}}$), $\phi$ —
scalar potential ($\mathrm{A}$).

| Symbol | Meaning | SI unit |
|---|---|---|
| $\mathbf{H}$ | magnetic field strength | $\mathrm{A\,m^{-1}}$ |
| $\phi$ | scalar potential | $\mathrm{A}$ |
| $L_x, L_y, L_z$ | universe dimensions | $\mathrm{m}$ |

## 3. Python example

```python
# %% Manual universe geometry
import fullmag as fm

nm = 1.0e-9

study = fm.study("airbox_geometry_example")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")

study.universe(mode="manual", size=(800 * nm, 400 * nm, 300 * nm))
study.universe.mesh(maximum_element_size=100 * nm)

film = study.geometry(fm.Box(300 * nm, 100 * nm, 5 * nm), name="film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
film.mesh(algorithm_2d=1, minimum_element_size=2.5 * nm, maximum_element_size=5 * nm)

study.exchange()
study.demag(model="airbox", variant="robin")
study.build_domain_mesh()
study.stages.add_relax(stage_id="equilibrium", algorithm="projected_gradient_bb", tolT=1.0e-6)
```

(python-api-meshing-fem-airbox-geometry-python-api)=
## 4. Python API

`study.universe(**kwargs)` (`StudyBuilder.universe`, `packages/fullmag-py/src/fullmag/world.py`):

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `mode` | `str \| None` | `None` | $1$ | `"auto"` or `"manual"` | universe definition mode | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `size` | `Sequence[float] \| None` | `None` (required in manual) | $\mathrm{m}$ | three positive values | dimensions $(L_x, L_y, L_z)$ | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `padding` | `Sequence[float] \| None` | `None` | $\mathrm{m}$ | three non-negative values | exterior clearance vector | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |
| `center` | `Sequence[float] \| None` | `None` | $\mathrm{m}$ | three finite coordinates | explicit exterior box center | FEM CPU/GPU; FDM not applicable to this mesh policy | `mesh_workflow` |

Failure behavior: an invalid size vector → `ValueError`; passing FEM mesh-sizing kwargs (`airbox_hmax`, `maximum_element_size`, etc.) to `study.universe(...)` raises a migration `ValueError` directing callers to `study.universe.mesh(...)`. Realized clearances and
shape are recorded in the build report. For FEM GPU demagnetization solver performance on airbox domains see {ref}`numerical-methods-performance-fem-gpu-demag`.

ProblemIR mapping: universe policy in mesh workflow metadata; realization in the
report/provenance.

(python-api-meshing-fem-airbox-geometry-problem-ir)=
## ProblemIR

`mesh_workflow` records the universe settings used to define the outer boundary.

(python-api-meshing-fem-airbox-geometry-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

| Check | What to look for |
|---|---|
| Requested intent | The box mode, dimensions, centre and padding. |
| Resolved execution | Compare the outer mesh bounds with the magnet positions. |
| Validation errors | Manual mode requires three positive dimensions. |
| Unsupported combinations | The FEM airbox cannot set FDM grid dimensions. |

(python-api-meshing-fem-airbox-geometry-discrete-realization)=
## Discrete realization

The outer faces of the air mesh carry the magnetostatic boundary condition. Moving those faces can change the computed field inside the magnet.

## 5. Control Room

```
Model Explorer
└── Universe / Airbox      → selection kinds: airbox.*
```

Exterior geometry (`mode`, `size`, `padding`, `center`) is editable in `apps/control-room/src/modules/inspector/inspectors/universe/UniverseAndAirboxSpec.tsx` (`AirboxRootInspectorSpecPanel`) and `apps/control-room/src/modules/inspector/inspectors/universe/AirboxMeshOverviewSpec.tsx` (`AirboxMeshInspectorSpecPanel`); air sizing and **Apply & Build Shared-Domain Mesh** (`mesh.build-shared-domain`) live in **Airbox Mesh Parameters** (`apps/control-room/src/modules/inspector/inspectors/universe/AirboxMeshSizingSpecs.tsx`, {doc}`../../../../frontend/meshing/airbox-mesh`). Full panel overview: {doc}`../../../../frontend/meshing/index`.

```{image} /_static/images/ui/viewport-3d-fem-mesh-airbox.png
:alt: 3D Viewport rendering the FEM exterior airbox domain framing the magnetic geometry
:width: 92%
```

(python-api-meshing-fem-airbox-geometry-implementation-mapping)=
## 6. Backend support

| Solver | Device | Status | Notes |
|---|---|---|---|
| FEM | CPU | implemented | manual universe + airbox mesh |
| FEM | GPU | capability-gated | identical content-addressed mesh |
| FDM | CPU/GPU | not applicable | FDM defines the domain through its grid |

(python-api-meshing-fem-airbox-geometry-validation)=
## Validation

Enlarge the airbox while keeping the magnetic mesh and near-field resolution fixed. Compare the same field component or demagnetizing energy.

(python-api-meshing-fem-airbox-geometry-limitations)=
## 7. Limitations

- Changing universe geometry invalidates a built mesh (invalidation).
- Clearances are a physical decision: verify demag convergence with respect to
  airbox size instead of assuming one "good" size.

(python-api-meshing-fem-airbox-geometry-scientific-bibliography)=
## 8. Scientific bibliography

1. J. D. Jackson, *Classical Electrodynamics*, 3rd ed., Wiley, 1999.

(python-api-meshing-fem-airbox-geometry-source-code-index)=
## 9. Source-code index

| Claim | Path | Symbol | Evidence |
|---|---|---|---|
| airbox option schema and validation | [`packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py#L967) | [`class AirboxOptions`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py#L967) | option schema and API tests |
| universe facade | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L9010) | [`class StudyUniverseHandle`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L9010) | method signature |
| airbox configuration | `packages/fullmag-py/src/fullmag/world.py` | `_configure_study_universe` | implementation |
