---
title: FEM Airbox Mesh API
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-meshing-fem-airbox-root)=
# FEM Airbox Mesh API

## 1. What it is and when to use it

An airbox surrounds the magnets when the FEM solver calculates the
stray field in the exterior domain. Use `study.universe(...)` to set
its extent and `study.universe.mesh(...)` to size the elements in air.
Choose the boundary condition separately with `study.demag(...)`.

Use small elements near the magnets and allow them to grow with distance. To measure the effect of the outer boundary, enlarge the airbox while keeping the near-field mesh fixed, then compare the field or energy.

## 2. Physical and mathematical explanation

Outside magnetic bodies, the scalar potential satisfies the source-free magnetostatic equation in the airbox:

$$
\nabla \cdot \left( \mu \nabla \phi \right) = 0
\quad \text{in air},
$$

where $\phi$ — scalar potential ($\mathrm{A}$), $\mu$ — permeability
($\mathrm{H\,m^{-1}}$). The air element size should grow with distance from the
bodies (geometric grading), and the airbox extent must be large enough that the
boundary condition (Dirichlet/Robin) does not distort the near field.

| Symbol | Meaning | SI unit |
|---|---|---|
| $\phi$ | scalar potential | $\mathrm{A}$ |
| $\mu$ | magnetic permeability | $\mathrm{H\,m^{-1}}$ |
| $h_{\min}$, $h_{\max}$ | air element size bounds | $\mathrm{m}$ |
| $g$ | maximum size growth rate | $1$ |

## 3. Example — complete Python script

```python
# %% Airbox geometry and grading
import fullmag as fm

nm = 1.0e-9

study = fm.study("airbox_mesh_api_example")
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
film.mesh(algorithm_2d=1, minimum_element_size=2.5 * nm, maximum_element_size=5 * nm)

study.exchange()
study.demag(model="airbox", variant="robin")
study.build_domain_mesh()
study.stages.add_relax(stage_id="equilibrium", algorithm="projected_gradient_bb", tolT=1.0e-6)
```

## 4. Exact API

`study.universe.mesh(**kwargs)` (`StudyUniverseHandle.mesh`, `packages/fullmag-py/src/fullmag/world.py`):

| Parameter | Type | Default | Unit | Validation | Meaning |
|---|---|---|---|---|---|
| `minimum_element_size` / `hmin` | `float \| None` | `None` | $\mathrm{m}$ | positive, at most the maximum | inner target, default from the adjacent body |
| `maximum_element_size` / `hmax` | `float \| None` | `None` | $\mathrm{m}$ | positive | maximum air element size |
| `maximum_element_growth_rate` / `growth_rate` | `float \| None` | `None` | $1$ | finite, above 1 and at most 2.5 | growth control |
| `grading` | `str \| None` | `None` | $1$ | `"auto"`, `"geometric"`, `"linear"` | grading type |

Advanced policy (universe resource advanced policy) additionally covers curvature
and narrow-region resolution. For FEM GPU demagnetization solver strategies
(`cg_amg` vs `cudss`) on airbox domains, see
{ref}`numerical-methods-performance-fem-gpu-demag`.

Failure behavior: `cell_size` (FDM) cannot be combined with FEM controls and vice
versa → `ValueError`; non-positive sizes → `ValueError`. Values are **targets**,
not guaranteed realized extrema.

The example sets an inner air target of 8 nm. If you omit the air minimum,
grading starts at the film target of 5 nm. See {doc}`grading` for interface
limits, local refinement and automatic sizing.

ProblemIR keeps the requested settings in `problem_meta.runtime_metadata.study_universe`.
An omitted minimum leaves `airbox_hmin` null. Check the build report for the
actual mesh.

## 5. How to set it in Control Room

```
Model Explorer
└── Universe / Airbox      → selection kinds: airbox.* 
```

In **Airbox Mesh Parameters**, set the size, growth rate and grading.
Choose **Apply Airbox Policy** to save the settings or **Apply & Build
Shared-Domain Mesh** to also start meshing. See
{doc}`/frontend/meshing/airbox-mesh` for the field names and units.

```{image} /_static/images/ui/inspector-fem-mesh-and-airbox.png
:alt: Semantic Inspector panel configuring FEM airbox padding, element sizing, and grading
:width: 92%
```

```{image} /_static/images/ui/viewport-3d-fem-mesh-airbox.png
:alt: 3D Viewport rendering FEM object mesh framed by the exterior airbox domain
:width: 92%
```

## 6. Backend support

| Solver | Device | Status | Notes |
|---|---|---|---|
| FEM | CPU | implemented | Gmsh sizing + grading; report is authoritative |
| FEM | GPU | capability-gated | identical content-addressed mesh |
| FDM | CPU/GPU | not applicable | FDM uses Cartesian grids ({doc}`../../fdm/index`) |

## 7. Limitations and known pitfalls

- Airbox extent and boundary policy (`study.demag`) are two different decisions;
  changing one does not fix the other.
- Size extrema are targets — check realized values in the build report.

## 8. Scientific bibliography

1. J. D. Jackson, *Classical Electrodynamics*, 3rd ed., Wiley, 1999.
2. C. Geuzaine and J.-F. Remacle, “Gmsh,” *Int. J. Numer. Methods Eng.* **79**, 1309–1331 (2009).

## 9. Source-code index

| Claim | Path | Symbol | Evidence |
|---|---|---|---|
| air sizing | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L9047) | `StudyUniverseHandle.mesh` | validation and `_configure_study_universe` |
| universe geometry | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L9025) | `StudyUniverseHandle.__call__` | facade signature |
| FDM/FEM mutual exclusion | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L9068) | `StudyUniverseHandle.mesh` | `cell_size` vs FEM controls branch |

```{toctree}
:maxdepth: 2

geometry
grading
build
```
