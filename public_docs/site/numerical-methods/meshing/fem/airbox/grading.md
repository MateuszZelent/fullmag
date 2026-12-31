---
title: "Airbox mesh grading"
description: "Universe-scoped FEM airbox element-size controls."
summary: "Airbox controls are authored independently of magnetic-object controls and are normalized into universe metadata."
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-11-26
reviewed_revision: 752450f8d259ab97c76c36fe666d5474b02abe9a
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
rate satisfying $1.0 < g \leq 2.5$ (omit `maximum_element_growth_rate` or pass `None` to disable
geometric grading). Optional `curvature_factor` and `narrow_region_resolution` must be finite and
strictly positive and require `maximum_element_size` (`airbox_hmax`) to be set so air feature
refinement relaxes cleanly toward the far-field cap. `asset_pipeline` lowers authored
`airbox_grading="auto"` to the realized `AirboxOptions.grading_mode="geometric"`. Gmsh
narrow-region fields restrict body-surface/body-volume refinement so outer airbox faces are not
treated as magnetic narrow-region walls.

Set `minimum_element_size` together with the growth rate. Without an inner size the air mesh starts
at the magnet with $h_{\max}$, and the growth rate has no effect. If you omit `maximum_element_size`,
the element size of the magnet limits the air too, so the inner size must be smaller than that.
`asset_pipeline` gives a warning when it generates such a mesh, and keeps the mesh. A mesh from the
cache gives no warning.

An `interface_hmax` of the magnet also gives the air an inner size. `curvature_factor` does so only
at curved surfaces where the factor times the radius is below `maximum_element_size`. It changes
nothing at a flat face. `narrow_region_resolution` refines the air in gaps, but this refinement does
not use the growth rate. Before meshing, the warning can rule out curvature refinement only for
boxes and circular cylinders. Other shapes with a `curvature_factor` give no warning.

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
| `study.universe.mesh.hmax` | `float \| None` | `None` | $\mathrm{m}$ | positive; ignored when canonical maximum is supplied | compatibility alias for airbox maximum | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study.universe.airbox_hmax` |
| `study.universe.mesh.hmin` | `float \| None` | `None` | $\mathrm{m}$ | positive; ignored when canonical minimum is supplied | compatibility alias for airbox minimum | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study.universe.airbox_hmin` |
| `study.universe.mesh.maximum_element_size` | `float \| None` | `None` | $\mathrm{m}$ | positive; canonical value wins over `hmax` | far-airbox size | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study.universe.airbox_hmax` |
| `study.universe.mesh.minimum_element_size` | `float \| None` | `None` | $\mathrm{m}$ | positive and not greater than resolved maximum; canonical value wins over `hmin` | near-airbox size | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study.universe.airbox_hmin` |
| `study.universe.mesh.growth_rate` | `float \| None` | `None` | $1$ | Finite and `1.0 < value <= 2.5`; ignored when `maximum_element_growth_rate` is supplied | compatibility growth alias | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study.universe.airbox_growth_rate` |
| `study.universe.mesh.maximum_element_growth_rate` | `float \| None` | `None` | $1$ | Finite and `1.0 < value <= 2.5`; canonical value wins over `growth_rate` | growth control | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study.universe.airbox_growth_rate` |
| `study.universe.mesh.grading` | `str \| None` | `None` | $1$ | `auto`, `geometric`, or `linear`; `auto` resolves to `geometric`; `None` and `"auto"` both resolve to `"geometric"` | grading vocabulary | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `AirboxOptions.grading_mode` |
| `study.universe.mesh.curvature_factor` | `float \| None` | `None` | $1$ | Finite and `> 0`; requires `maximum_element_size` (`airbox_hmax`) | air curvature refinement factor next to curved magnetic faces | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study.universe.airbox_curvature_factor` |
| `study.universe.mesh.narrow_region_resolution` | `float \| None` | `None` | $1$ | Finite and `> 0`; requires `maximum_element_size` (`airbox_hmax`) | air-gap refinement between bodies or body and outer boundary | FEM authoring/lowering is source-backed; runtime lane requires separate qualification | `study.universe.airbox_narrow_region_resolution` |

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
`StudyUniverseConfig.to_ir` stores `airbox_hmax`, `airbox_hmin`,
`airbox_growth_rate`, and `airbox_grading`, plus optional `airbox_curvature_factor` and
`airbox_narrow_region_resolution` when authored. `cell_size` takes the separate FDM branch and
writes `_state._common_fdm_cell_size`. The asset pipeline maps `auto` grading to `geometric` and
passes the resolved values to `AirboxOptions`; these remain requested/effective controls, not
measured edge lengths.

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
| public mesh controls | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L5691) | [`class StudyUniverseHandle`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L5691) |
| normalized controls | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L2591) | [`class StudyUniverseConfig`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L2591) |
| generic validation | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L295) | [`def _validate_mesh_control_values`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L295) |
| auto grading realization | [`packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L1726) | [`def _study_universe_airbox_options`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L1726) |
| Gmsh options | [`packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L158) | [`def _apply_mesh_options`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L158) |
| body-only field restriction | [`packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L370) | [`def _add_narrow_region_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L370) |

(airbox-grading-validation)=
## Validation

Test rejection first, then record requested controls, realized field plan, size distribution, quality, and solver iterations. Refine one control at a time. No runtime receipt is provided.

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
| API and aliases | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L5691) | [`class StudyUniverseHandle`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L5691) | source-backed |
| constraints and IR | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L2591) | [`class StudyUniverseConfig`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L2591) | source-backed |
| input validation | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L295) | [`def _validate_mesh_control_values`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L295) | source-backed |
| `auto` to `geometric` realization | [`packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L1726) | [`def _study_universe_airbox_options`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L1726) | source-backed |
| Gmsh application | [`packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L158) | [`def _apply_mesh_options`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L158) | source-backed |
| airbox-safe refinement | [`packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L370) | [`def _add_narrow_region_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py#L370) | source-backed |
