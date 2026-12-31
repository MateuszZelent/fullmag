---
title: "Airbox mesh grading"
description: "Universe-scoped FEM airbox element-size controls."
summary: "Airbox controls are authored independently of magnetic-object controls and are normalized into universe metadata."
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-12-29
reviewed_revision: d35bd71a3e40e1f2f8415f96f6fbb2287740a06e
source_of_truth: "StudyUniverseHandle.mesh and StudyUniverseConfig"
---

(public-docs-numerical-methods-meshing-fem-airbox-grading)=
# Airbox mesh grading

(airbox-grading-problem-statement)=
## Physical problem

`study.universe.mesh(...)` sets the requested resolution of the FEM airbox. Magnetic bodies have their own mesh controls. The requested sizes do not give an error bound for the computed field.

(airbox-grading-governing-equations)=
## Governing equations

The requested minimum size $h_{\min}$ must be positive and no larger than the maximum $h_{\max}$.

```{math}
:label: eq-airbox-grading-bounds
0<h_{\min}\leq h_{\max}.
```

The growth control $g$ is restricted to

```{math}
:label: eq-airbox-grading-growth
1.0 < g \leq 2.5.
```

(airbox-grading-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $h_{\min}$ | requested airbox minimum element size | $\mathrm{m}$ |
| $h_{\max}$ | requested airbox maximum element size | $\mathrm{m}$ |
| $g$ | requested airbox growth-rate control | $1$ |

(airbox-grading-assumptions-and-validity)=
## Assumptions and validity

Controls are input constraints, not a quality or convergence certificate. Both
`_validate_mesh_control_values` and `StudyUniverseConfig.__post_init__` require a finite growth
rate satisfying $1.0 < g \leq 2.5$ when you specify it. The default growth rate is 1.3.
Optional `curvature_factor` and `narrow_region_resolution` must be finite and
strictly positive and require `maximum_element_size` (`airbox_hmax`) to be set so air feature
refinement relaxes cleanly toward the far-field cap. `asset_pipeline` lowers authored
`airbox_grading="auto"` to the realized `AirboxOptions.grading_mode="geometric"`. Gmsh
narrow-region fields restrict body-surface/body-volume refinement so outer airbox faces are not
treated as magnetic narrow-region walls.

For OCC and component-aware STL meshes, omitting `minimum_element_size` starts air
grading at the target size of each adjacent body. The study size applies to bodies
without an override. A smaller interface target takes precedence. The starting size
cannot exceed the outer air size. The derived value does not limit finer curvature
or gap refinement. Automatic sizing and swept layers keep their own rules.

If component-aware meshing fails, the builder can mesh all bodies as one surface.
The air then starts at the smallest body target.

If the starting and outer sizes agree at all interfaces, the profile is constant.
If you omit `maximum_element_size`, the outer size is the study size $h_{\max}$.
When you specify a growth rate, `asset_pipeline` warns about this case and keeps the
mesh. A mesh from the cache gives no warning.

`curvature_factor` can still start growth, but only at curved surfaces where the
factor times the radius is below `maximum_element_size`. It changes nothing at a flat
face. `narrow_region_resolution` refines the air in gaps, but this refinement does not
use the growth rate. Before meshing, the warning can rule out curvature refinement
only for boxes and circular cylinders. Other shapes with a `curvature_factor` give no
warning.

Meshes with an implicit minimum can grow in size after an upgrade. A conforming mesh
can also change the number of magnetic elements. Check convergence again.

For a uniform air target, you can set the minimum equal to the maximum if local
refinements allow it. An explicit minimum also limits CAD refinement in the air.
If a local target in the same volume is smaller, the mesher can reject the
settings. Omit the minimum or reduce it to the local target or below.

| Solver lane | Status | Limit |
| --- | --- | --- |
| FEM CPU | source-backed | No completed numerical convergence claimed. |
| FEM GPU | capability-gated | No GPU runtime qualification claimed. |
| FDM CPU | not applicable | `cell_size` cannot be combined with these FEM controls. |
| FDM GPU | not applicable | `cell_size` cannot be combined with these FEM controls. |

(airbox-grading-python-api)=
## Python API

```python
# %%
import fullmag as fm
nm = 1e-9
study = fm.study("airbox_grading")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(600 * nm, 400 * nm, 200 * nm))

# %%
study.universe.mesh(
    maximum_element_size=80 * nm,
    minimum_element_size=10 * nm,
    maximum_element_growth_rate=1.3,
    grading="geometric",
    curvature_factor=0.5,
    narrow_region_resolution=1.0,
)
body = study.geometry(fm.Box(size=(200 * nm, 100 * nm, 10 * nm), name="film"), name="film")
body.mesh(maximum_element_size=8 * nm, minimum_element_size=4 * nm, order=1)
body.Ms = 800e3
body.Aex = 13e-12
body.m = fm.texture.uniform(1.0, 0.0, 0.0)

# %%
study.exchange()
study.demag(model="airbox", variant="robin")
study.stages.add_relax(stage_id="equilibrium", algorithm="llg_overdamped", dt=5.0e-13, max_steps=1000)
```

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `study.universe.mesh.cell_size` | `Sequence[float] \| None` | `None` | $\mathrm{m}$ | `None`, a positive scalar, or a positive length-3 vector; same-call FEM controls conflict, prior FDM state blocks later FEM controls, but a later `cell_size` does not inspect prior FEM controls | common FDM cell size | FDM authoring state only; runtime lane requires separate qualification; FEM not applicable | `_state._common_fdm_cell_size` |
| `study.universe.mesh.hmax` | `float \| None` | `None` | $\mathrm{m}$ | positive; ignored when canonical maximum is supplied | compatibility alias for airbox maximum | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study_universe.airbox_hmax` |
| `study.universe.mesh.hmin` | `float \| None` | `None` | $\mathrm{m}$ | positive; ignored when canonical minimum is supplied | compatibility alias for airbox minimum | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study_universe.airbox_hmin` |
| `study.universe.mesh.maximum_element_size` | `float \| None` | `None` | $\mathrm{m}$ | positive; canonical value wins over `hmax` | far-airbox size | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study_universe.airbox_hmax` |
| `study.universe.mesh.minimum_element_size` | `float \| None` | `None` | $\mathrm{m}$ | positive and not greater than resolved maximum; canonical value wins over `hmin` | inner target, default from the adjacent body | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study_universe.airbox_hmin` |
| `study.universe.mesh.growth_rate` | `float \| None` | `None` | $1$ | Finite and `1.0 < value <= 2.5`; ignored when `maximum_element_growth_rate` is supplied | compatibility growth alias | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study_universe.airbox_growth_rate` |
| `study.universe.mesh.maximum_element_growth_rate` | `float \| None` | `None` | $1$ | Finite and `1.0 < value <= 2.5`; canonical value wins over `growth_rate` | growth control | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study_universe.airbox_growth_rate` |
| `study.universe.mesh.grading` | `str \| None` | `None` | $1$ | `auto`, `geometric`, or `linear`; `auto` resolves to `geometric`; `None` and `"auto"` both resolve to `"geometric"` | grading vocabulary | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study_universe.airbox_grading` |
| `study.universe.mesh.curvature_factor` | `float \| None` | `None` | $1$ | Finite and `> 0`; requires `maximum_element_size` (`airbox_hmax`) | air curvature refinement factor next to curved magnetic faces | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study_universe.airbox_curvature_factor` |
| `study.universe.mesh.narrow_region_resolution` | `float \| None` | `None` | $1$ | Finite and `> 0`; requires `maximum_element_size` (`airbox_hmax`) | air-gap refinement between bodies or body and outer boundary | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study_universe.airbox_narrow_region_resolution` |

### Realized defaults and asymmetric `cell_size` state

The Python signature exposes authored defaults of `None`. Asset-pipeline realization is more specific: an absent growth control resolves to `grading_ratio=1.3`, and both absent `grading` and authored `grading="auto"` resolve to `grading="geometric"`. Every supplied growth value must be finite and satisfy $1.0 < g \leq 2.5$; omit the argument (`None`) to disable geometric grading. Both `curvature_factor` and `narrow_region_resolution` are emitted to `StudyUniverseConfig.to_ir()` only when authored, keeping serialized IR bytes unchanged when omitted.

| Call/state ordering | Actual validation or mutation |
| --- | --- |
| One `mesh(...)` call supplies `cell_size` together with any FEM size, growth, grading, curvature, or narrow-region control. | Rejected before either route is applied. |
| FDM `cell_size` is already stored, then a later `mesh(...)` call supplies FEM controls. | Rejected because the prior FDM state blocks the FEM route. |
| FEM controls are already stored, then a later `mesh(cell_size=...)` call is made. | Accepted by the current code: it writes `_common_fdm_cell_size` and returns without checking or clearing the prior FEM controls. |

The third case can leave contradictory authored state. This is a source-backed limitation, not a supported mixed FEM/FDM configuration and not evidence that either runtime consumes both routes coherently.

(airbox-grading-problem-ir)=
## ProblemIR

The facade resolves each canonical name over its alias, validates values, and
`problem_meta.runtime_metadata.study_universe` records `airbox_hmax`, `airbox_hmin`,
`airbox_growth_rate`, and `airbox_grading`, plus optional `airbox_curvature_factor` and
`airbox_narrow_region_resolution` when authored. `cell_size` takes the separate FDM branch and
writes `_state._common_fdm_cell_size`. The asset pipeline maps `auto` grading to `geometric` and
passes the resolved values to `AirboxOptions`; these remain requested/effective controls, not
measured edge lengths. An omitted `airbox_hmin` stays null in the model and in the
effective air target. The grading field resolves it separately at each body.

(airbox-grading-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

**Requested intent** is the full ten-parameter call. **Resolved execution** separates the FDM
`cell_size` branch from normalized FEM controls, then records effective `AirboxOptions`, Gmsh
field plan, and elements. **Validation errors** include non-positive sizes, non-finite growth,
growth outside $(1.0, 2.5]$, `hmin > hmax`, invalid grading, non-positive or non-finite
`curvature_factor`/`narrow_region_resolution`, supplying either feature control without
`maximum_element_size`, and the documented same-call and prior-state conflict branches for
`cell_size` and FEM controls.
**Unsupported combinations** include retaining a prior common FDM `cell_size` while configuring
FEM universe controls or treating growth as a guaranteed layer sequence.

(airbox-grading-discrete-realization)=
## Discrete realization

Gmsh receives mesh options after shared-domain assembly. The narrow-region field confines body refinement to component surfaces/volumes; inspect the realized field plan, size statistics, and operation status.

(airbox-grading-implementation-mapping)=
## Implementation mapping

| Responsibility | Repository path | Stable symbol |
| --- | --- | --- |
| public mesh controls | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L9010) | [`class StudyUniverseHandle`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L9010) |
| normalized controls | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L4061) | [`class StudyUniverseConfig`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L4061) |
| generic validation | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L438) | [`def _validate_mesh_control_values`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L438) |
| auto grading realization | [`packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L1875) | [`def _study_universe_airbox_options`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L1875) |
| Gmsh options | [`packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L164) | [`def _apply_mesh_options`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L164) |
| body-only field restriction | [`packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L382) | [`def _add_narrow_region_field`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L382) |

(airbox-grading-validation)=
## Validation

For a uniform body with no local refinement, compare the nodes and cells against
an explicit minimum equal to the body target. Change only the growth rate between
pairs. Check the mesh quality and convergence of the target observable separately.

(airbox-grading-limitations)=
## Limitations

Current code bounds `g` and resolves the grading vocabulary, but has no universal formula from
`g` to every realized element and no universal physics error estimator or runtime qualification.

(airbox-grading-scientific-bibliography)=
## Scientific bibliography

- C. Geuzaine and J.-F. Remacle, *International Journal for Numerical Methods in Engineering* **79** (2009), [doi:10.1002/nme.2579](https://doi.org/10.1002/nme.2579).

(airbox-grading-source-code-index)=
## Source-code index

| Claim | Repository path | Stable symbol | Evidence |
| --- | --- | --- | --- |
| API and aliases | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L9010) | [`class StudyUniverseHandle`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L9010) | source-backed |
| constraints and IR | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L4061) | [`class StudyUniverseConfig`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L4061) | source-backed |
| input validation | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L438) | [`def _validate_mesh_control_values`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/world.py#L438) | source-backed |
| `auto` to `geometric` realization | [`packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L1875) | [`def _study_universe_airbox_options`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L1875) | source-backed |
| Gmsh application | [`packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L164) | [`def _apply_mesh_options`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L164) | source-backed |
| airbox-safe refinement | [`packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L382) | [`def _add_narrow_region_field`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L382) | source-backed |
| Air grading start | [`packages/fullmag-py/src/fullmag/meshing/_airbox_grading.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_airbox_grading.py#L11) | [`def _component_interface_size_targets`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_airbox_grading.py#L11) | Source |
| Per-body targets | [`packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L3405) | [`def _realize_fem_domain_mesh_asset_from_components_impl`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L3405) | Source |
| Growth warning | [`packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L1978) | [`def _warn_if_air_cannot_grow`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L1978) | Source |
| Cache identity | [`packages/fullmag-py/src/fullmag/model/problem.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/model/problem.py#L169) | [`def _air_grading_cache_contract`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/model/problem.py#L169) | Source |
| Local CAD limits | [`packages/fullmag-py/src/fullmag/meshing/_cad_fields.py`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_cad_fields.py#L22) | [`def _plans`](https://github.com/MateuszZelent/fullmag/blob/d35bd71a3e40e1f2f8415f96f6fbb2287740a06e/packages/fullmag-py/src/fullmag/meshing/_cad_fields.py#L22) | Source |
