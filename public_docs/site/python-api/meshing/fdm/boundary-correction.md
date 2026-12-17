---
title: FDM Boundary-Correction API
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-meshing-fdm-boundary-correction)=
# FDM Boundary-Correction API

`FDM.boundary_correction` accepts `none`, `volume`, or `full`.

| Field | Unit | Constraint |
|---|---|---|
| `boundary_correction` | $1$ | supported name |
| `boundary_phi_floor` | $1$ | value in `(0, 1)` |
| `boundary_delta_min` | $\mathrm{m}$ | nonnegative |

These values request a policy. The result provenance must state the resolved interaction/device
coverage. Do not infer that every CUDA or DMI kernel applied the correction from successful Python
construction alone.

(python-api-meshing-fdm-boundary-correction-symbols-and-si-units)=
## Symbols and SI units

The volume fraction is dimensionless. `boundary_delta_min` is in metres.

(python-api-meshing-fdm-boundary-correction-assumptions-and-validity)=
## Assumptions and validity

The correction affects cells cut by a surface. A box aligned with cell faces may show little change.

(python-api-meshing-fdm-boundary-correction-problem-statement)=
## 1. When to use it

`FDM.boundary_correction` selects the embedded-boundary policy used by FDM
operators: `none` is the binary-mask baseline, `volume` is the T0
volume-fraction correction, and `full` is the T1 boundary-stencil and
demagnetization correction when the selected lane advertises it.

(python-api-meshing-fdm-boundary-correction-governing-equations)=
## 2. Physical and mathematical explanation

This is a numerical correction policy, not a new physical interaction. It
changes how partially occupied boundary cells contribute to the discrete
operator while leaving authored geometry and cell size unchanged.

## 3. Python example

```python
# %% FDM boundary correction policy
import fullmag as fm

nm = 1.0e-9
study = fm.study("fdm_boundary_correction")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.fdm(
    default_cell=(2 * nm, 2 * nm, 2 * nm),
    boundary_correction="volume",
    boundary_phi_floor=0.05,
    boundary_delta_min=0.2 * nm,
)
body = study.geometry(fm.Box(40 * nm, 20 * nm, 4 * nm), name="film")
body.Ms = 800.0e3
body.Aex = 13.0e-12
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
study.stages.add_relax(stage_id="relax", algorithm="llg_overdamped", dt=5e-13, max_steps=100)
```

Set these options with `study.fdm(...)`. For uniform spacing alone, use
`study.objects.mesh.defaults(...)`.

(python-api-meshing-fdm-boundary-correction-python-api)=
## 4. Python API

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `FDM.boundary_correction` | `str \| None` | `None` | $1$ | `none`, `volume`, or `full` | embedded-boundary policy | FDM CPU/GPU; FEM not applicable to Cartesian grid authoring | `backend_policy.discretization_hints.fdm.boundary_correction` |
| `FDM.boundary_phi_floor` | `float \| None` | `None` | $1$ | `0 < value < 1` | minimum occupied-volume fraction | FDM CPU/GPU; FEM not applicable to Cartesian grid authoring | `backend_policy.discretization_hints.fdm.boundary_phi_floor` |
| `FDM.boundary_delta_min` | `float \| None` | `None` | $\mathrm{m}$ | non-negative | minimum T1 stencil distance | FDM CPU/GPU; FEM not applicable to Cartesian grid authoring | `backend_policy.discretization_hints.fdm.boundary_delta_min` |

`FDM.__init__(*, cell=None, default_cell=None, per_magnet=None, demag=None, projection_policy=None, boundary_correction=None, boundary_phi_floor=None, boundary_delta_min=None)`
rejects conflicting cell aliases, invalid modes, non-positive cells, out-of-range phi floors, and negative delta minima.
For FDM CPU and CUDA solver realization details see {ref}`numerical-methods-performance-fdm-core`.

(python-api-meshing-fdm-boundary-correction-problem-ir)=
## ProblemIR

`backend_policy.discretization_hints.fdm` stores `boundary_correction`, `boundary_phi_floor` and `boundary_delta_min`.

(python-api-meshing-fdm-boundary-correction-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

| Check | What to look for |
|---|---|
| Requested intent | The correction mode and the limits on small fractions and distances. |
| Resolved execution | Check which correction the chosen device and interactions support. |
| Validation errors | Use a fraction strictly between zero and one and a nonnegative minimum distance. |
| Unsupported combinations | If the solver rejects `full`, choose a supported mode explicitly. |

(python-api-meshing-fdm-boundary-correction-discrete-realization)=
## Discrete realization

The `volume` correction (Tier T0+) weights partially occupied cells by sub-cell SDF fill fractions
$\vartheta_i \in [\vartheta_{\min}, 1]$ and scales interior exchange and curvilinear Bond-Moriya
interfacial DMI bonds by symmetric face apertures $f_{i\to j} = f_{j\to i}$, enforcing strict
vacuum face isolation ($f_{i\to\mathrm{vac}} \equiv 0$) across curved primitives (`Sphere`,
`Ellipsoid`, `Cylinder`, hollow CSG shells, `Cone`, `Torus`, and curved waveguides); see
{doc}`/physics/curvilinear-geometries`. The `full` option also changes boundary stencils and
demagnetization where supported.

## 5. Control Room

Default FDM grid sizing is interactive in `apps/control-room/src/modules/inspector/inspectors/mesh/MeshRootSpec.tsx` (`MeshRootInspectorSpecPanel`), whereas authoring `boundary_correction`, `boundary_phi_floor`, and `boundary_delta_min` remains Python-only; realized structured-grid inspection uses the FDM grid and region views described in {doc}`/frontend/meshing/fdm-grid-view`. See [Control Room capability register](/frontend/capability-register).

(python-api-meshing-fdm-boundary-correction-implementation-mapping)=
## 6. Backend and frontend support

| Lane | Status | Notes |
|---|---|---|
| FDM CPU | planner-gated | Source policy exists; execution requires lane qualification. |
| FDM GPU | planner-gated | Source presence is not CUDA qualification. |
| FEM CPU/GPU | not applicable | This policy belongs to FDM discretization. |
| Control Room | Python-only | Boundary correction parameters are authored in Python. |

(python-api-meshing-fdm-boundary-correction-validation)=
## Validation

Compare the sum of occupied cell volumes with the geometric volume. Repeat at a finer spacing, keeping the correction fixed.

(python-api-meshing-fdm-boundary-correction-limitations)=
## 7. Limitations

- Construction does not prove that a correction kernel executed.
- `full` may be rejected by interaction, geometry, precision, or device capability.
- A rejected correction must not silently become `none` or a CPU fallback.

(python-api-meshing-fdm-boundary-correction-scientific-bibliography)=
## 8. Scientific bibliography

1. C. Abert, “Micromagnetics and spintronics: models and numerical methods,”
   *European Physical Journal B* **92**, 120 (2019),
   [doi:10.1140/epjb/e2019-90599-6](https://doi.org/10.1140/epjb/e2019-90599-6).

(python-api-meshing-fdm-boundary-correction-source-code-index)=
## 9. Source-code index

| Claim | Repository path | Stable symbol | Evidence |
|---|---|---|---|
| FDM boundary-correction authoring and lowering | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L220) | [`class FDM`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L220) | constructor and IR tests |
| FDM fields and validation | `packages/fullmag-py/src/fullmag/model/discretization.py` | `FDM.__init__` | constructor and IR implementation |
| stage-first attachment | `packages/fullmag-py/src/fullmag/world.py` | `StudyBuilder.fdm` | builder delegation |
| accepted correction modes | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L7857) | `boundary_correction` | mode validation and state update |
