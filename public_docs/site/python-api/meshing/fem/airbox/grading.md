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

Grade the air mesh to use smaller elements near the magnets and larger elements farther away.

(python-api-meshing-fem-airbox-grading-problem-statement)=
## 1. When to use it

`study.universe.mesh(...)` controls air sizing: element size bounds and how the
size grows with distance from magnetic bodies (grading).

Geometric grading concentrates resolution near the magnets. A steep change in size can produce poor transition elements. A gradual change can increase the element count.

(python-api-meshing-fem-airbox-grading-governing-equations)=
## 2. Physical and mathematical explanation

Far from a localized magnet, the dipole contribution to the stray field decays as $r^{-3}$. Its magnitude also depends on the angle to the magnetic moment:

$$
\|\mathbf{H}\| \;\propto\; \frac{m}{4\pi}\, r^{-3},
$$

Here $m$ is the magnetic dipole moment and $r$ is distance from the dipole. The proportionality omits the angular factor.
The far-field decay motivates a coarser air mesh away from the magnet. For the geometric size profile, Fullmag first maps a normalized distance $t$ in $[0,1]$ to a target size:

```{math}
:label: eq-python-airbox-geometric-profile
h(t)=h_{\min}\exp\left[
\log\left(\frac{h_{\max}}{h_{\min}}\right)
\frac{\log(1+(g-1)t)}{\log g}
\right].
```

Here $h_{\min}$ and $h_{\max}>h_{\min}$ are the inner and outer target sizes. The parameter $g>1$ shapes the profile. For a distance-based field, $t$ is the distance from the selected surfaces divided by the grading span, clipped to $[0,1]$. The builder can also combine this field with an airbox-envelope field. The generated element sizes depend on the other meshing constraints.

| Symbol | Meaning | SI unit |
|---|---|---|
| $\mathbf{H}$ | magnetic field strength | $\mathrm{A\,m^{-1}}$ |
| $r$ | distance from the dipole | $\mathrm{m}$ |
| $m$ | magnetic moment | $\mathrm{A\,m^{2}}$ |
| $h(t)$ | target element size at normalized coordinate $t$ | $\mathrm{m}$ |
| $g$ | geometric profile growth parameter | $1$ |
| $h_{\min}$ | inner target element size | $\mathrm{m}$ |
| $h_{\max}$ | outer target element size | $\mathrm{m}$ |
| $t$ | normalized clipped grading coordinate | $1$ |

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
film.mesh(algorithm_2d=1, minimum_element_size=2.5 * nm, maximum_element_size=5 * nm)

study.exchange()
study.demag(model="airbox", variant="robin")
study.build_domain_mesh()
study.stages.add_relax(stage_id="equilibrium", algorithm="projected_gradient_bb", tolT=1.0e-6)
```

(python-api-meshing-fem-airbox-grading-python-api)=
## 4. Python API

The example requests an air target of 8 nm near the film. Omit
`minimum_element_size` in `study.universe.mesh(...)` to start at the film target
of 5 nm. In a model with several bodies, each body supplies its own target.
A smaller interface target still applies. The outer air size caps the result.
Automatic sizing and swept layers keep their own rules.

`study.universe.mesh(**kwargs)`:

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `minimum_element_size` / `hmin` | `float \| None` | `None` | $\mathrm{m}$ | positive, at most the maximum | inner target, default from the adjacent body | FEM CPU/GPU; FDM not applicable to this mesh policy | `study_universe.airbox_hmin` |
| `maximum_element_size` / `hmax` | `float \| None` | `None` | $\mathrm{m}$ | positive | size far from bodies | FEM CPU/GPU; FDM not applicable to this mesh policy | `study_universe.airbox_hmax` |
| `maximum_element_growth_rate` / `growth_rate` | `float \| None` | `None` | $1$ | finite, above 1 and at most 2.5 | growth control | FEM CPU/GPU; FDM not applicable to this mesh policy | `study_universe.airbox_growth_rate` |
| `grading` | `str \| None` | `None` | $1$ | `"auto"`, `"geometric"`, `"linear"` | grading type | FEM CPU/GPU; FDM not applicable to this mesh policy | `study_universe.airbox_grading` |

The advanced universe resource policy adds curvature and narrow-region resolution.
Check the actual element sizes after meshing. For FEM GPU demagnetization
performance on graded airbox meshes, see {ref}`numerical-methods-performance-fem-gpu-demag`.

Use positive sizes. The minimum cannot exceed the maximum. Keep FDM `cell_size`
separate from FEM controls. During generation, a specified growth rate gives a
warning if the air already starts at its maximum size at every interface. A mesh
from the cache gives no warning. Use a smaller minimum or increase the maximum to
allow growth.

(python-api-meshing-fem-airbox-grading-problem-ir)=
## ProblemIR

The fields in `problem_meta.runtime_metadata.study_universe` record the air sizes,
growth rate and grading rule. If you omit the minimum, `airbox_hmin` stays null.
Fullmag computes the interface targets when it builds the mesh.

(python-api-meshing-fem-airbox-grading-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

| Check | What to look for |
|---|---|
| Requested intent | Minimum and maximum sizes and the way they change with distance. |
| Resolved execution | Check the size distribution from the magnet surface to the outer boundary. |
| Validation errors | Use positive sizes and a growth rate above 1 and at most 2.5. |
| Unsupported combinations | Use `geometric` or `linear`. The `auto` setting selects `geometric`. |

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

- Omitting the air minimum can give more nodes than in earlier versions. Fullmag
  rebuilds affected cached meshes. A conforming mesh can also change the number
  of magnetic elements. Check convergence again.
- For a uniform air target, set the minimum equal to the maximum only if local
  refinements allow it. For example, a CAD rule with a 12 nm maximum in both
  the body and the air conflicts with an explicit air minimum of 80 nm in the
  same volume. Omit the minimum or set it to 12 nm or less.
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
| Gmsh mesh sizing and grading options | [`packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py#L582) | [`class MeshOptions`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py#L582) | meshing and API tests |
| air sizing and grading | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L9047) | `StudyUniverseHandle.mesh` | validation and `_configure_study_universe` |
| FDM/FEM mutual exclusion | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L9068) | `StudyUniverseHandle.mesh` | `cell_size` vs FEM controls branch |
| Geometric size profile | [`packages/fullmag-py/src/fullmag/meshing/_airbox_grading.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_airbox_grading.py#L47) | `_geometric_size_profile_expression` | Airbox size-field construction |
| Airbox grading field | [`packages/fullmag-py/src/fullmag/meshing/_airbox_grading.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_airbox_grading.py#L288) | `_add_airbox_grading_field` | Airbox size-field construction |
| Air grading start | [`packages/fullmag-py/src/fullmag/meshing/_airbox_grading.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_airbox_grading.py#L11) | [`def _component_interface_size_targets`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_airbox_grading.py#L11) | Source |
| Per-body targets | [`packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L3405) | [`def _realize_fem_domain_mesh_asset_from_components_impl`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L3405) | Source |
| Growth warning | [`packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L1978) | [`def _warn_if_air_cannot_grow`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L1978) | Source |
| Cache identity | [`packages/fullmag-py/src/fullmag/model/problem.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/model/problem.py#L169) | [`def _air_grading_cache_contract`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/model/problem.py#L169) | Source |
| Local CAD limits | [`packages/fullmag-py/src/fullmag/meshing/_cad_fields.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_cad_fields.py#L22) | [`def _plans`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_cad_fields.py#L22) | Source |
