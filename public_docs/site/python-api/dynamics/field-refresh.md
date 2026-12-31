---
title: Field Refresh
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-dynamics-field-refresh)=
# `FieldRefreshPolicy` Contract

(python-api-dynamics-field-refresh-problem-statement)=
## 1. Physical problem and overview

`fm.FieldRefreshPolicy` controls how often the nonlocal demagnetizing field $\mathbf H_{\mathrm d}$ is recalculated. By default, `demag_interval_s=None` evaluates it at every Runge–Kutta stage. On a backend that supports interval-based refresh, a positive $\Delta t_{\mathrm{demag}}$ holds the last field until $t-t_{\mathrm{last}}\ge\Delta t_{\mathrm{demag}}$. The FEM GPU computes the field in every stage and refuses an interval.

In stage-first scripts, attach this cadence via `study.solver(demag_interval_s=...)` or pass `field_refresh=fm.FieldRefreshPolicy(...)` to `study.stages.add_relax(...)`.

(python-api-dynamics-field-refresh-governing-equations)=
## 2. Governing equations

Splitting the total effective field into fast local/exchange contributions $\mathbf{H}_{\mathrm{fast}}(\mathbf{m}, t)$ and the non-local demagnetizing field $\mathbf{H}_{\mathrm{d}}(\mathbf{m})$ yields

```{math}
:label: eq-python-field-refresh
\mathbf{H}_{\mathrm{eff}}(\mathbf{m}, t)
=
\mathbf{H}_{\mathrm{fast}}(\mathbf{m}, t)
+
\mathbf{H}_{\mathrm{d}}\!\left(\mathbf{m}(t_{\mathrm{last}})\right),
\qquad
t - t_{\mathrm{last}} < \Delta t_{\mathrm{demag}}.
```

The fast field uses the current magnetization. The demagnetizing contribution uses the magnetization at the last refresh time $t_{\mathrm{last}}$. The approximation saves field solves between refreshes and introduces an error that depends on how quickly the magnetization changes.

On the FEM CPU, a run with demagnetization and a refresh interval can use
a field from an earlier state. Fullmag saves the time-domain result and
writes the reason in `equilibrium/certification_unavailable.v1.json`.
For a modal analysis, repeat the relaxation with `demag_interval_s=None`.

(python-api-dynamics-field-refresh-symbols-and-si-units)=
## 3. Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $\mathbf{H}_{\mathrm{eff}}$ | Total effective magnetic field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf{H}_{\mathrm{fast}}$ | Local and short-range effective field contributions | $\mathrm{A\,m^{-1}}$ |
| $\mathbf{H}_{\mathrm{d}}$ | Demagnetizing field | $\mathrm{A\,m^{-1}}$ |
| $\Delta t_{\mathrm{demag}}$ | Demagnetization refresh interval (`demag_interval_s`) | $\mathrm{s}$ |
| $t_{\mathrm{last}}$ | Physical time of the most recent demagnetization evaluation | $\mathrm{s}$ |
| $t$ | Current simulation time | $\mathrm{s}$ |

(python-api-dynamics-field-refresh-assumptions-and-validity)=
## 4. Assumptions and limits of validity

- **Time-scale separation**: Holding $\mathbf{H}_{\mathrm{d}}$ frozen over $\Delta t_{\mathrm{demag}}$ is accurate only when $\Delta t_{\mathrm{demag}}$ is much smaller than the magnetostatic precession period $(\gamma_0 M_s)^{-1}$.
- **First-order splitting error**: Freezing $\mathbf{H}_{\mathrm{d}}$ across intermediate Runge–Kutta stages reduces the formal temporal order of accuracy for dipolar-dominated modes to $\mathcal{O}(\Delta t_{\mathrm{demag}})$ whenever $\Delta t_{\mathrm{demag}} > \Delta t$.
- **Energy gain at weak damping**: A held field can add energy to the magnet. This was measured on the FEM CPU without any drive, where the total energy must fall: a YIG bar of $384\times48\times32\ \mathrm{nm}$ with damping $10^{-3}$, all spins tilted by about 3 degrees, $50\ \mathrm{mT}$ along the bar, RK23 with `max_err=1e-6`. From 10 ps to 1 ns the energy changed by $-1.07\times10^{-21}\ \mathrm{J}$ with a refresh in every stage. With an interval of 0.5 ps it changed by $+1.64\times10^{-21}\ \mathrm{J}$, and with 2 ps by $+1.60\times10^{-20}\ \mathrm{J}$. `fm.demag_quality("balanced")` and `fm.demag_quality("fast")` set exactly these two intervals. Use `None`, the same as `fm.demag_quality("exact")`, for weakly damped dynamics.

(python-api-dynamics-field-refresh-python-api)=
## 5. Python API and parameter contract

### Constructor signature

```text
fm.FieldRefreshPolicy(
    demag_interval_s: float | None = None,
)
```

### Parameter reference

| Python parameter | Type | Default | SI unit | Validation | Meaning | Backend support | `ProblemIR` |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `FieldRefreshPolicy.demag_interval_s` | `float \| None` | `None` | $\mathrm{s}$ | Positive finite when set | Demag refresh cadence | FEM CPU; refused on the FEM GPU; planner and runtime capability checks remain authoritative for the other lanes | `field_refresh.demag_interval_s` |
| `LLG.field_refresh` | `FieldRefreshPolicy \| None` | `None` | $1$ | Valid `FieldRefreshPolicy` instance | Attach refresh cadence to `fm.LLG` dynamics (see {doc}`llg` for other `LLG` fields) | FEM CPU; refused on the FEM GPU; planner and runtime capability checks remain authoritative for the other lanes | `dynamics.field_refresh` |

### Executable Python example

```python
# %% Configure demagnetization refresh cadence in a stage-first FDM study
import fullmag as fm

nm = 1.0e-9

refresh = fm.FieldRefreshPolicy(demag_interval_s=5.0e-13)
dynamics = fm.LLG(
    integrator="rk4",
    fixed_timestep=1.0e-13,
    field_refresh=refresh,
)
assert dynamics.to_ir()["field_refresh"]["demag_interval_s"] == 5.0e-13

study = fm.study("field_refresh_example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(cell_size=(5 * nm, 5 * nm, 5 * nm))

strip = study.geometry(fm.Box(size=(80 * nm, 20 * nm, 5 * nm)), name="strip")
strip.Ms = 800.0e3
strip.Aex = 13.0e-12
strip.alpha = 0.02
strip.m = fm.texture.uniform(1.0, 0.05, 0.0)

study.exchange()
study.demag()
study.b_ext(0.0, 5.0e-3, 0.0)
study.solver(
    integrator="rk4",
    fix_dt=1.0e-13,
    demag_interval_s=refresh.demag_interval_s,
)
study.stages.add_run(until=0.1e-9, stage_id="pulse").autosave(
    fm.StageAutosave(fields=[fm.FieldAutosave("m", every=50.0e-12)])
)
```

(python-api-dynamics-field-refresh-problem-ir)=
## 6. `ProblemIR` and canonical script representation

```json
{
  "kind": "llg",
  "gyromagnetic_ratio": 221100.0,
  "integrator": "rk4",
  "fixed_timestep": 1e-13,
  "field_refresh": {
    "demag_interval_s": 5e-13
  }
}
```

(python-api-dynamics-field-refresh-round-trip-and-failure-semantics)=
## 7. Round-trip, provenance, and failure semantics

- **Requested intent vs. resolved execution**: `FieldRefreshPolicy` serializes into `study.dynamics.field_refresh` (`requested intent`) and is validated against the selected backend lane during planning (`resolved execution`).
- **Validation errors**: Non-positive or non-finite `demag_interval_s` values raise immediate `ValueError` validation errors in Python.
- **Unsupported combinations**: The FEM GPU refuses a non-null `demag_interval_s`, and therefore also `fm.demag_quality("balanced")` and `fm.demag_quality("fast")`. The planner reports the error for a requested GPU. When `auto` selects the GPU, the native backend reports it before the first step of that stage. Remove the interval or use `fm.demag_quality("exact")`.

(python-api-dynamics-field-refresh-discrete-realization)=
## 8. Discrete realization and numerical operators

- **Default (`demag_interval_s=None`)**: Full stage-wise demagnetization evaluation at every RK stage (`evaluate_rk_stage_rhs` on FEM CPU, `rk_demag_dispatch.cu` on FEM GPU, and FFT/Poisson demag on FDM).
- **Interval-gated refresh (FEM CPU)**: Caches the most recent $\mathbf{H}_{\mathrm{d}}$ buffer until the accumulated step time reaches `demag_interval_s`.

(python-api-dynamics-field-refresh-implementation-mapping)=
## 9. Backend and device implementation mapping

| Solver | Device | Status | Notes |
| --- | --- | --- | --- |
| FEM | CPU | `documented` | Validated by planner and stage-refresh policy in `dynamics.py`. |
| FEM | GPU | `documented` | Every stage computes the field: device RK demag dispatch (`rk_demag_dispatch.cu`) and final refresh (`rk_final_refresh.cu`). An interval is refused. |
| FDM | CPU | `documented` | Reference FDM stage evaluation and refresh cadence. |
| FDM | GPU | `documented` | CUDA FFT demagnetization evaluation. |

(python-api-dynamics-field-refresh-validation)=
## 10. Validation and benchmark gates

- Validated in `packages/fullmag-py/tests/test_llg_solver_contract.py` and `packages/fullmag-py/tests/test_problem_ir.py`.
- Refusal on the FEM GPU: `fem_demag_interval_is_refused_on_a_requested_gpu_and_kept_elsewhere` in `crates/fullmag-plan/src/tests.rs` and `second_stage_with_demag_interval_stops_on_gpu_and_applies_on_cpu` in `crates/fullmag-runner/src/native_fem.rs`.

(python-api-dynamics-field-refresh-limitations)=
## 11. Known limitations and operational constraints

- Using `demag_interval_s` disables FSAL derivative reuse across steps where a deferred demagnetization refresh occurs at the step boundary.

(python-api-dynamics-field-refresh-scientific-bibliography)=
## 12. Scientific bibliography

1. M. J. Donahue and D. G. Porter, *OOMMF User's Guide, Version 1.0*, NISTIR 6376 (1999).

(python-api-dynamics-field-refresh-source-code-index)=
## 13. Source-code index

| Layer | File | Symbol / entrypoint | Responsibility |
| --- | --- | --- | --- |
| Python DSL | [`packages/fullmag-py/src/fullmag/model/dynamics.py`](https://github.com/MateuszZelent/fullmag/blob/f200ee8f1936d4b41987f508a114db00f4ba798e/packages/fullmag-py/src/fullmag/model/dynamics.py#L142) | [`class FieldRefreshPolicy`](https://github.com/MateuszZelent/fullmag/blob/f200ee8f1936d4b41987f508a114db00f4ba798e/packages/fullmag-py/src/fullmag/model/dynamics.py#L142) | Demagnetization refresh policy validation and IR lowering |
| Python DSL | [`packages/fullmag-py/src/fullmag/model/dynamics.py`](https://github.com/MateuszZelent/fullmag/blob/f200ee8f1936d4b41987f508a114db00f4ba798e/packages/fullmag-py/src/fullmag/model/dynamics.py#L159) | [`class LLG`](https://github.com/MateuszZelent/fullmag/blob/f200ee8f1936d4b41987f508a114db00f4ba798e/packages/fullmag-py/src/fullmag/model/dynamics.py#L159) | Attaches `FieldRefreshPolicy` to the `LLG` dynamics contract |
| Runner | [`crates/fullmag-runner/src/fem_eigen.rs`](https://github.com/MateuszZelent/fullmag/blob/f200ee8f1936d4b41987f508a114db00f4ba798e/crates/fullmag-runner/src/fem_eigen.rs#L63) | [`validate_fem_relaxation_producer_source_scope`](https://github.com/MateuszZelent/fullmag/blob/f200ee8f1936d4b41987f508a114db00f4ba798e/crates/fullmag-runner/src/fem_eigen.rs#L63) | Check whether a FEM state can supply a modal equilibrium |
