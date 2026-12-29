---
title: Quantities
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-outputs-quantities)=
# Quantities

(python-api-outputs-quantities-problem-statement)=
## Contract

Use `fm.SaveQuantity` to sample a quantity by name. Select a component or reduction to save one value per sample. For a spatial map, use `fm.SaveField`.

(python-api-outputs-quantities-governing-equations)=
## Governing equations

An average of `m.x` can vanish even when each spin is fully magnetized.
Save the vector field as well if you need to distinguish opposing domains.

(python-api-outputs-quantities-symbols-and-si-units)=
## Symbols and SI units
Fields and energies carry the units defined in their owning pages; magnitude reductions preserve those units.

(python-api-outputs-quantities-assumptions-and-validity)=
## Assumptions and validity
`fm.SaveQuantity` checks the name, component and reduction when you
create the request. The Python constructor accepts a subset of the
{doc}`full observable catalogue <../../physics/foundations/observables>`.
The active model determines which of those quantities the solver can supply.

(python-api-outputs-quantities-python-api)=
## Python API

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `SaveQuantity.quantity_id` | `str` | `required` | $1$ | Canonical id; uppercase `M` normalizes to `m` | Quantity to save | FEM/FDM CPU/GPU; planner and runtime capability checks remain authoritative | `save_quantity.quantity_id` |
| `SaveQuantity.every` | `float` | `required` | $\mathrm{s}$ | Positive finite | Save interval | FEM/FDM CPU/GPU; planner and runtime capability checks remain authoritative | `save_quantity.every_seconds` |
| `SaveQuantity.reduction` | `str \| None` | `None` | $1$ | `average`, `sum`, `min`, `max`, or `magnitude` | Spatial reduction | FEM/FDM CPU/GPU; planner and runtime capability checks remain authoritative | `save_quantity.reduction` |
| `SaveQuantity.component` | `str \| None` | `None` | $1$ | `x`, `y`, `z`, `magnitude`, or `3D` | Component selector | FEM/FDM CPU/GPU; planner and runtime capability checks remain authoritative | `save_quantity.component` |

### Accepted quantity names

| Group | Identifiers |
|---|---|
| Magnetization and dynamics | `m`, `dm_dt`, `torque_stt`, `torque_sot` |
| Magnetic fields and potential | `H_eff`, `H_ex`, `H_demag`, `H_ext`, `H_ant`, `H_ani`, `H_ani_cubic`, `H_dmi`, `H_dmi_bulk`, `H_rotated_dmi`, `H_mel`, `H_oe`, `H_therm`, `demag_phi` |
| Energy | `E_ex`, `E_demag`, `E_ext`, `E_ani`, `E_dmi`, `E_rotated_dmi`, `E_total` |
| Energy density | `eden_ex`, `eden_demag`, `eden_ext`, `eden_ani`, `eden_dmi`, `eden_total` |
| Transport | `V_electric`, `J_charge`, `spin_potential`, `spin_current_tensor` |
| Mode profile | `mode_amplitude`, `mode_real`, `mode_imag`, `mode_phase` |
| Piezoelectric fields | `phi_e`, `e_field`, `d_field` |

Use `fm.SaveField` for `H_drive` and `B_drive`. The two constructors
accept different sets of names.

With a `QuantityHandle`, use `.get()` or `.average()` to read a value and
`.region(...)` or `.comp(...)` to narrow the selection. The capitalized
aliases `.Get()`, `.Average()`, `.Region()` and `.Comp()` are also available.
Use `study.tableadd(...)` for a table column.

### Example

```python
# %% Generic quantity-driven output
import fullmag as fm

nm = 1.0e-9

study = fm.study("quantities_api_example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")

study.objects.mesh.defaults(cell_size=(2 * nm, 2 * nm, 5 * nm))
film = study.geometry(fm.Box(100 * nm, 20 * nm, 5 * nm), name="film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
study.exchange()
study.save("m", every=1.0e-13)
study.stages.add_run(stage_id="run", until=1.0e-12)

req = fm.SaveQuantity("m", every=1.0e-13, reduction="average", component="x")
assert req.to_ir()["kind"] == "save_quantity"
assert req.to_ir()["every_seconds"] == 1.0e-13
```

(python-api-outputs-quantities-problem-ir)=
## ProblemIR
`SaveQuantity.to_ir()` emits `{"kind": "save_quantity", "quantity_id": ..., "every_seconds": ...}` plus optional `reduction` and `component`.

(python-api-outputs-quantities-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

| Check | What to look for |
|---|---|
| Requested intent | The quantity name, component, reduction and interval. The legacy name `M` becomes `m`. |
| Resolved execution | Check the normalized name and the shape of the data returned for each sample. |
| Validation errors | Unknown names, reductions and components raise `ValueError`. |
| Unsupported combinations | Check the active interactions and use `SaveField` for drive fields absent from `SaveQuantity`. |

(python-api-outputs-quantities-discrete-realization)=
## Discrete realization
The output records the normalized identifier. For example, an input of `M` is stored as `m`.

(python-api-outputs-quantities-implementation-mapping)=
## Implementation mapping

| Solver | Device | Status | Notes |
| --- | --- | --- | --- |
| FEM | CPU | `documented` | Evaluates requested canonical field, scalar, and reduction quantities. |
| FEM | GPU | `documented` | Evaluates GPU reductions and field extracts for enabled interactions. |
| FDM | CPU | `documented` | Evaluates Cartesian quantities and spatial reductions. |
| FDM | GPU | `documented` | Evaluates CUDA reductions and accepted-endpoint observations. |

(python-api-outputs-quantities-validation)=
## Validation
Check the identifier and reduction in `req.to_ir()` before running.

(python-api-outputs-quantities-limitations)=
## Limitations
For example, an exchange-field request requires exchange to be active.

(python-api-outputs-quantities-scientific-bibliography)=
## Scientific bibliography
See {doc}`../../physics/foundations/observables` for quantity definitions and units.

## Control Room support

Open the **Autosave** settings for the stage. Use Python for options missing from the form.

| Python/API surface | Control Room path | Status | Transaction |
| --- | --- | --- | --- |
| Parameters documented on this page | `Model Explorer -> Stages -> <stage> -> Autosave` (`FieldAutosaveStageSpec`) | `partial` | Submit autosave draft; output resources are revised after execution |
| Parameters without a named UI field | `Model Explorer -> Stages -> <stage> -> Autosave` | `Python-only` | Authored in Python |

See {doc}`/frontend/capability-register` for the UI support matrix.
Frontend source owner: `apps/control-room/src/modules/inspector/inspectors/study/stages/FieldAutosaveStageSpec.tsx`.

(python-api-outputs-quantities-source-code-index)=
## Source-code index
| Claim | Path | Stable symbol | Responsibility | Evidence |
| --- | --- | --- | --- | --- |
| Generic quantity output validation and lowering | [`packages/fullmag-py/src/fullmag/model/outputs.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/outputs.py#L389) | [`class SaveQuantity`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/outputs.py#L389) | Id-driven quantity output validation and lowering | Ownership and API contract tests |
