---
title: Time Evolution
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-studies-time-evolution)=
# `TimeEvolution` Study and `add_run` Stage Contract

(python-api-studies-time-evolution-problem-statement)=
## 1. Physical problem and overview

`fm.TimeEvolution` evolves the magnetization $\mathbf m(\mathbf x,t)$ under the Landau–Lifshitz–Gilbert equation with precession enabled. In a stage workflow, use `study.stages.add_run(until=..., stage_id=...)`. The live helpers are `fm.run(...)`, `fm.run_while(...)` and `fm.RunWhile`. Configure the `LLG` policy, output schedules, optional table autosave and applicable `FrozenSpins` constraints on the study or stage.

(python-api-studies-time-evolution-governing-equations)=
## 2. Governing equations

Over a time-evolution stage of duration $T = t_{\mathrm{end}} - t_0 > 0$, each active magnetic degree of freedom $i \in \mathcal{A}$ ($M_{s,i} > 0$) integrates

```{math}
:label: eq-time-evolution-ode
\frac{\mathrm{d}\mathbf{m}_i}{\mathrm{d}t}
=
-\frac{\gamma_0}{1 + \alpha_i^2}
\left[
\mathbf{m}_i \times \mathbf{H}_{\mathrm{eff},i}(\mathbf{m}, t)
+
\alpha_i\,\mathbf{m}_i \times \left(\mathbf{m}_i \times \mathbf{H}_{\mathrm{eff},i}(\mathbf{m}, t)\right)
\right]
+
\boldsymbol{\tau}_{\mathrm{direct},i}(\mathbf{m}, t),
\qquad
t \in [t_0, t_0 + T],
```

The first cross product describes precession about the effective field. The double cross product gives damping. The final term adds direct current-induced torque as a rate of change of the unit magnetization.

subject to $\|\mathbf{m}_i(t)\|_2 = 1$ and $\dot{\mathbf{m}}_j(t) = \mathbf{0}$ on any degree of freedom $j$ belonging to an active `FrozenSpins` constraint set.

(python-api-studies-time-evolution-symbols-and-si-units)=
## 3. Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $\mathbf{m}_i$ | Reduced magnetization unit vector at active node/cell $i$ | $1$ |
| $\mathbf{H}_{\mathrm{eff},i}$ | Total effective magnetic field at node/cell $i$ | $\mathrm{A\,m^{-1}}$ |
| $\gamma_0$ | Reduced gyromagnetic ratio (`gamma`) | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\alpha_i$ | Dimensionless Gilbert damping parameter | $1$ |
| $\boldsymbol{\tau}_{\mathrm{direct},i}$ | Direct current-induced spin-torque rate | $\mathrm{s^{-1}}$ |
| $t_0$ | Stage initial physical time | $\mathrm{s}$ |
| $T$ | Stage physical duration (`until`) | $\mathrm{s}$ |
| $t$ | Physical simulation time | $\mathrm{s}$ |

(python-api-studies-time-evolution-assumptions-and-validity)=
## 4. Assumptions and limits of validity

- **Full precessional dynamics**: Unlike `Relaxation(algorithm="llg_overdamped")`, `TimeEvolution` always retains the conservative precessional torque $-\gamma_0(1+\alpha^2)^{-1}\mathbf{m}\times\mathbf{H}_{\mathrm{eff}}$.
- **Output horizon requirement**: Standalone `TimeEvolution` studies accept explicit field/scalar/snapshot `outputs` and optional `table_autosave`; in stage workflows (`study.stages.add_run(until=...)`), the explicit `until` horizon sets $T > 0$ and `.autosave(fm.StageAutosave(...))` configures stage-scoped table and field persistence.

(python-api-studies-time-evolution-python-api)=
## 5. Python API and parameter contract

### Constructor and stage-builder signatures

```text
fm.TimeEvolution(
    dynamics: LLG,
    outputs: Sequence[TimeOutputSpec],
    constraints: Sequence[FrozenSpins] = (),
    table_autosave: TableAutosave | None = None,
    mechanics: Literal["none", "prescribed_strain", "quasistatic", "elastodynamics"] = "none",
    mechanical_scheme: Literal["auto", "verlet", "imex_z", "implicit_hht", "central_difference", "generalized_alpha"] = "auto",
    mechanical_solver: Literal["auto", "direct", "iterative"] = "auto",
    elastic_rtol: float = 1e-10,
    mechanical_dt: float | None = None,
    mechanical_layout: str | None = None,
    rho_inf: float | None = None,
    kinematics: Literal["small_strain", "green_lagrange"] | None = None,
    newton_max_iterations: int | None = None,
    newton_rtol: float | None = None,
    newton_atol: float | None = None,
    load_steps: int | None = None,
)

study.stages.add_run(
    until: float | None = None,
    *,
    stage_id: str | None = None,
    mechanics: str | None = None,
    mechanical_scheme: str = "auto",
    mechanical_solver: str = "auto",
    mechanical_dt: float | None = None,
    mechanical_layout: str | None = None,
    rho_inf: float | None = None,
    # Other optional stage arguments omitted.
) -> RunStageBuilder  # chain .autosave(StageAutosave(...))
```

### Parameter reference

| Python parameter | Type | Default | SI unit | Validation | Meaning | Backend support | `ProblemIR` |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `TimeEvolution.dynamics` | `LLG` | required | mixed | typed dynamics policy | time-domain equation and integrator | planner-dependent | `study.dynamics` |
| `TimeEvolution.outputs` | `Sequence[TimeOutputSpec]` | required | mixed | typed outputs; empty sequence legal | requested field/scalar/snapshot sampling | planner-dependent | `study.sampling.outputs` |
| `TimeEvolution.constraints` | `Sequence[FrozenSpins]` | `()` | $1$ | typed frozen-spin constraints; references resolved at problem/planner boundary | stage-applicable magnetization constraints | capability-gated by target and lane | canonical magnetization constraints associated with the study |
| `TimeEvolution.table_autosave` | `TableAutosave \| None` | `None` | mixed | typed autosave policy | optional scalar-table sampling | planner/runtime-dependent | `study.sampling.table_autosave` |
| `TimeEvolution.mechanics` | `Literal["none", "prescribed_strain", "quasistatic", "elastodynamics"]` | `"none"` | $1$ | validated coupling mode | optional mechanical/elastodynamic coupling mode | capability-gated by target and lane | `study.mechanics` |
| `TimeEvolution.mechanical_scheme` | `Literal["auto", "verlet", "imex_z", "implicit_hht", "central_difference", "generalized_alpha"]` | `"auto"` | $1$ | validated time-integration scheme | mechanical time-stepping scheme for elastodynamics | capability-gated by target and lane | stage mechanics policy |
| `TimeEvolution.mechanical_solver` | `Literal["auto", "direct", "iterative"]` | `"auto"` | $1$ | validated linear solver choice | linear solver policy for elastic subproblems | capability-gated by target and lane | stage mechanics policy |
| `TimeEvolution.elastic_rtol` | `float` | `1e-10` | $1$ | strictly positive finite tolerance | Picard convergence tolerance for quasistatic elasticity | capability-gated by target and lane | `study.mechanics.picard_tolerance` |
| `TimeEvolution.mechanical_dt` | `float \| None` | `None` | $\mathrm{s}$ | strictly positive finite time step when provided | optional explicit elastodynamics sub-step | capability-gated by target and lane | `study.mechanics.mechanical_dt` |
| `TimeEvolution.mechanical_layout` | `str \| None` | `None` | $1$ | `lebedev_4grid` for 3D small strain | Four staggered grids for quasistatics or Verlet dynamics | FDM reference CPU | `problem_meta.runtime_metadata.mechanical_policy.mechanical_layout` |
| `TimeEvolution.rho_inf` | `float \| None` | `None` | $1$ | Finite and between 0 and 1 inclusive | High-frequency spectral radius of generalized alpha, default 0.8 | FEM CPU and GPU | `problem_meta.runtime_metadata.mechanical_policy.rho_inf` |
| `TimeEvolution.kinematics` | `Literal["small_strain", "green_lagrange"] \| None` | `None` | $1$ | validated elastic kinematics override when provided | stage override selecting small-strain or Total-Lagrangian Green-Lagrange finite strain | capability-gated by target and lane | `problem_meta.runtime_metadata.mechanical_policy.kinematics` |
| `TimeEvolution.newton_max_iterations` | `int \| None` | `None` | $1$ | strictly positive integer when provided | maximum Newton-Raphson iterations per load step for finite-strain quasistatics | capability-gated by target and lane | `problem_meta.runtime_metadata.mechanical_policy.newton_max_iterations` |
| `TimeEvolution.newton_rtol` | `float \| None` | `None` | $1$ | strictly positive finite tolerance when provided | relative Newton-Raphson residual convergence tolerance | capability-gated by target and lane | `problem_meta.runtime_metadata.mechanical_policy.newton_rtol` |
| `TimeEvolution.newton_atol` | `float \| None` | `None` | $\mathrm{N}$ | non-negative finite tolerance when provided | absolute Newton-Raphson residual convergence floor | capability-gated by target and lane | `problem_meta.runtime_metadata.mechanical_policy.newton_atol` |
| `TimeEvolution.load_steps` | `int \| None` | `None` | $1$ | strictly positive integer when provided | number of incremental continuation load steps for finite-strain quasistatics | capability-gated by target and lane | `problem_meta.runtime_metadata.mechanical_policy.load_steps` |

### Executable Python example

```python
# %% Stage-first time evolution with adaptive RK45 and autosave
import fullmag as fm

nm = 1.0e-9

study = fm.study("time_evolution_api_example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(cell_size=(5 * nm, 5 * nm, 5 * nm))

strip = study.geometry(fm.Box(size=(100 * nm, 25 * nm, 5 * nm)), name="strip")
strip.Ms = 800.0e3
strip.Aex = 13.0e-12
strip.alpha = 0.02
strip.m = fm.texture.uniform(1.0, 0.05, 0.0)

study.exchange()
study.demag()
study.b_ext(20.0e-3, 3.0e-3, 0.0)
study.solver(
    integrator="rk45",
    gamma=2.211e5,
    adaptive_timestep=fm.AdaptiveTimestep(
        atol=1e-6,
        rtol=1e-4,
        dt_initial=1e-13,
        dt_min=1e-15,
        dt_max=2e-12,
    ),
)
study.stages.add_run(until=0.5e-9, stage_id="rf_pulse").autosave(
    fm.StageAutosave(
        table=fm.TableAutosave(t_sampl=10.0e-12),
        fields=[fm.FieldAutosave("m", every=50.0e-12)],
    )
)

te = fm.TimeEvolution(
    dynamics=fm.LLG(
        gamma=2.211e5,
        integrator="rk45",
        adaptive_timestep=fm.AdaptiveTimestep(atol=1e-6, rtol=1e-4, dt_initial=1e-13, dt_min=1e-15, dt_max=2e-12),
    ),
    outputs=[fm.SaveField("m", every=50.0e-12)],
    table_autosave=fm.TableAutosave(t_sampl=10.0e-12),
)
ir = te.to_ir()
assert ir["kind"] == "time_evolution"
assert ir["dynamics"]["integrator"] == "rk45"
```

(python-api-studies-time-evolution-problem-ir)=
## 6. `ProblemIR` and canonical script representation

```json
{
  "kind": "time_evolution",
  "dynamics": {
    "kind": "llg",
    "gyromagnetic_ratio": 221100.0,
    "integrator": "rk45",
    "fixed_timestep": null,
    "adaptive_timestep": {
      "tolerance_mode": "advanced",
      "atol": 1e-06,
      "rtol": 0.0001,
      "dt_initial": 1e-13,
      "dt_min": 1e-15,
      "safety": 0.9,
      "growth_limit": 2.0,
      "shrink_limit": 0.2,
      "dt_max": 2e-12
    }
  },
  "sampling": {
    "outputs": [
      {
        "kind": "field",
        "name": "m",
        "every_seconds": 5e-11
      }
    ],
    "table_autosave": {
      "sample_period_s": 1e-11,
      "quantities": ["step", "t", "mx", "my", "mz", "e_total", "max_torque"],
      "table_id": "default"
    }
  }
}
```

(python-api-studies-time-evolution-round-trip-and-failure-semantics)=
## 7. Round-trip, provenance, and failure semantics

- **Requested intent vs. resolved execution**: `TimeEvolution` and `add_run` stages preserve the user's `dynamics`, `outputs`, `constraints`, and `table_autosave` in `ProblemIR` (`requested intent`) while recording resolved stepper decisions and sample counts in the execution receipt (`resolved execution`).
- **Validation errors**: Non-`LLG` dynamics, invalid `TimeOutputSpec` or `FrozenSpins` items, or non-positive stage `until` horizon raise immediate `TypeError` / `ValueError` validation errors in Python.
- **Unsupported combinations**: Combining `FrozenSpins` or coupled elastodynamics with an unqualified backend/integrator lane is rejected as an unsupported combination by the planner.

(python-api-studies-time-evolution-discrete-realization)=
## 8. Discrete realization and numerical operators

- **FEM CPU & GPU**: Advances nodal magnetization via `context_step_explicit_rk_mfem` (CPU) or `gpu_rk_device_resident_step` (GPU) and records scheduled field/scalar snapshots at accepted step boundaries. See {ref}`numerical-methods-performance-fem-gpu-demag` and {ref}`numerical-methods-performance-fem-gpu-kernels` for FEM GPU `cuDSS` demagnetization, RK FSAL `k0` reuse, and fused short-range kernels.
- **FDM CPU & GPU**: Advances Cartesian SoA/AoS magnetization via explicit RK, `abm3`, or `coupled_imex_ark2` in `crates/fullmag-runner/src/solvers/fdm/workflows/time_domain/`. See {ref}`numerical-methods-performance-fdm-core` for batched Hermitian cuFFT and FSAL stepping.

(python-api-studies-time-evolution-implementation-mapping)=
## 9. Backend and device implementation mapping

| Solver | Device | Status | Notes |
| --- | --- | --- | --- |
| FEM | CPU | `documented` | Native MFEM explicit RK time-domain loop and snapshot emission. |
| FEM | GPU | `documented` | Device-resident CUDA RK loop (`rk_step.cu`), `cuDSS` / AMG demag, and device observable reductions. |
| FDM | CPU | `documented` | Cartesian SoA time-domain workflow (`crates/fullmag-runner/src/solvers/fdm/workflows/time_domain/`). |
| FDM | GPU | `documented` | CUDA time-domain workflow, batched Hermitian cuFFT demagnetization, and fused FP64 RK45 spin torques. |

(python-api-studies-time-evolution-validation)=
## 10. Validation and benchmark gates

- Validated in `packages/fullmag-py/tests/test_llg_solver_contract.py`, `test_standard_problem_4_fem.py`, `test_standard_problem_5_fdm.py`, and `test_standard_problem_5_fem.py`.

(python-api-studies-time-evolution-limitations)=
## 11. Known limitations and operational constraints

- Snapshots and tables use accepted solver states. The table includes the last state even when the last interval is shorter than the sampling period.
- For [FFT and PSD analysis](../outputs/index.md), choose a duration that is a multiple of the period or omit the short final interval from the analysis. Check that the remaining timestamps are uniformly spaced.

(python-api-studies-time-evolution-scientific-bibliography)=
## 12. Scientific bibliography

1. M. J. Donahue and D. G. Porter, *OOMMF User's Guide, Version 1.0*, NISTIR 6376 (1999).

## Control Room support

In the Mechanics section you can choose the solver and strain measure.
For finite strain, a blank absolute tolerance uses the default `1e-12`.
An explicit zero leaves the relative test active and lets only a zero residual
pass the absolute test. FEM uses the force norm on free degrees of freedom.
FDM scales the cutoff by the smallest cell face area in square metres,
capped at one. Use the in-plane area for plane stress.

For FEM elastodynamics, `rho_inf=1` removes high-frequency numerical
damping and `rho_inf=0` maximizes it. This setting does not change the
material damping. It applies to generalized alpha, including the automatic
FEM choice. Central differences have no such parameter.

Leave the grid override empty for automatic selection. The four-grid
Lebedev option is restricted to the reference CPU FDM implementation.
It excludes a single mechanical layer, finite strain, slip interfaces,
piezoelectric coupling, noise and absorbing boundaries.

Status: Time-evolution stage authoring, live scalar time-series charts, and interactive stage re-execution are `partial`; custom stopping predicates (`fm.run_until`), low-level integrator hooks, and specialized stage closures remain Python-only.

| Python/API surface | Control Room path | Status | Transaction |
| --- | --- | --- | --- |
| Stage duration, timestep / integrator policy, & initial-state handoff | `Model Explorer -> Stages -> Add stage -> Run` (`RunStageSpec`, `StudyStagesSpec`) | `partial` | Commit stage draft and trigger stage compute (`scene_revision`-pinned) |
| Live magnetization, energy & torque traces | `Live Charts` (`LiveChartsModule`, `LiveChartControls`) | `inspection-only` | Binary FMTB stream + WebSocket `scalar.sample` follow window & CSV export |
| Per-stage texture overrides | `Model Explorer -> Stages -> <stage> -> Initial State / Textures` | `partial` | Staged draft mutation on `scene_revision` |
| Python-only constraints or programmatic callbacks | `Model Explorer -> Stages -> <stage>` | `Python-only` | Authored via Python script or live `fm.run()` / `fm.run_until()` |

```{image} /_static/images/ui/inspector-study-stages-and-rerun.png
:alt: Control Room Run Stage Inspector and stage re-run transaction controls
:align: center
:width: 100%
```

```{image} /_static/images/ui/charts-live-time-series.png
:alt: Live Charts time-series view plotting magnetization components and energy during a time-evolution run
:align: center
:width: 100%
```

See {doc}`/frontend/capability-register` and {doc}`/frontend/inspectors/studies-and-stages`.
Frontend source owners: `apps/control-room/src/modules/inspector/inspectors/study/stages/RunStageSpec.tsx`, `apps/control-room/src/modules/inspector/inspectors/study/StudyStagesSpec.tsx`, and `apps/control-room/src/modules/live-charts/LiveChartsView.tsx`.

(python-api-studies-time-evolution-source-code-index)=
## 13. Source-code index

| Layer | File | Symbol / entrypoint | Responsibility |
| --- | --- | --- | --- |
| Python DSL | [`packages/fullmag-py/src/fullmag/model/study.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/study.py#L761) | [`class TimeEvolution`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/study.py#L761) | Owns dynamics, outputs, frozen-spin constraints, autosave, and lowering |
| Python DSL | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L6439) | [`class StudyBuilder`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L6439) | Stage-workflow `.stages.add_run(...)` and `.solver(...)` authoring |
| Native FEM CPU | [`backends/fem/cpu/mfem/integrators/rk_explicit_step.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/integrators/rk_explicit_step.cpp#L126) | [`context_step_explicit_rk_mfem`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/integrators/rk_explicit_step.cpp#L126) | Native FEM CPU explicit RK step execution |
| Native FEM GPU | [`backends/fem/gpu/cuda/integrators/rk/rk_step.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_step.cu#L24) | [`gpu_rk_device_resident_step`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_step.cu#L24) | Native FEM GPU device-resident explicit RK step execution |
| Table output | [`crates/fullmag-runner/src/table_autosave.rs`](https://github.com/MateuszZelent/fullmag/blob/630b5a01bcde2edc7cb32923aeac30c07e8cda1b/crates/fullmag-runner/src/table_autosave.rs#L227) | [`append_final_if_needed`](https://github.com/MateuszZelent/fullmag/blob/630b5a01bcde2edc7cb32923aeac30c07e8cda1b/crates/fullmag-runner/src/table_autosave.rs#L227) | Include the final accepted state once. |
| Python analysis | [`packages/fullmag-py/src/fullmag/analysis/spectrum.py`](https://github.com/MateuszZelent/fullmag/blob/630b5a01bcde2edc7cb32923aeac30c07e8cda1b/packages/fullmag-py/src/fullmag/analysis/spectrum.py#L28) | [`_prepare_uniform_trace`](https://github.com/MateuszZelent/fullmag/blob/630b5a01bcde2edc7cb32923aeac30c07e8cda1b/packages/fullmag-py/src/fullmag/analysis/spectrum.py#L28) | Check time intervals before FFT or PSD analysis. |
