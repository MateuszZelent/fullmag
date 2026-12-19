---
title: Hysteresis
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-studies-hysteresis)=
# Hysteresis

(python-api-studies-hysteresis-problem-statement)=
## Sweep the applied field

Use `study.stages.add_hysteresis_sweep(...)` to trace a quasistatic hysteresis
loop as a single stage, or `study.stages.add_hysteresis_branch(...)` for an
explicit one-branch sequence of `add_relax(...)` stages. Choose the initial
protocol, field schedule (explicit uniform bounds, piecewise segments, or
physics-based `"auto"` bounds and step sizing via `field_min_mT="auto"`,
`field_max_mT="auto"`, `field_step_mT="auto"`, and `fm.AutoFieldSchedule`),
optional constant laboratory-frame `bias_field_mT`, per-point `settle_pipeline`,
and snapshot `storage` policy. Near a switching field, reduce the field step
(via `schedule_refinements`, `adaptive_refinement`, or automatic adaptive
synthesis enabled by default in `AutoFieldSchedule`) and verify that the
switching field is converged.

**Interaction with earlier script state (`study.b_ext`, `study.solver`, and
previous stages):**

- **External field (`study.b_ext`)**: any uniform `study.b_ext(...)` set
  earlier in the script applies to non-hysteresis stages before and after the
  sweep (for example a preceding `add_relax(...)` or a following
  `add_run(...)`) and is **ignored during the hysteresis sweep itself**, where
  each field point defines its own swept field. Similarly,
  `add_hysteresis_branch(...)` replaces any prior `b_ext` on each branch point
  and restores the prior `b_ext` afterward. To apply a constant offset across
  all points of a hysteresis stage (such as a $1\,\text{nT}$ symmetry-breaking
  field), pass `bias_field_mT=(bx_mT, by_mT, bz_mT)` explicitly.
- **Solver defaults (`study.solver`)**: timestep, integrator, and gyromagnetic
  ratio configured via `study.solver(...)` before `add_hysteresis_sweep(...)`
  are inherited into `Hysteresis.dynamics` for LLG/dynamics settle steps
  (unless overridden per step by `timestep_s`).
- **Magnetization continuity**: with `initial_protocol="as_authored"`, the
  hysteresis stage starts directly from the final magnetization state of the
  preceding stage (for example an initial `add_relax(...)`).

For a magnetic tunnel junction, `record_electrical` and
`per_layer_magnetization` let you compare electrical resistance changes with
the reversal of individual layers. Set `dc_bias_current` in amperes. See
{doc}`../interactions/mtj-interfaces` for the junction and circuit.

(python-api-studies-hysteresis-governing-equations)=
## Governing equations

At each sweep point $i$ with authored amplitude $\mu_0 h_i$ along unit field
axis $\mathbf{u}_H$ and optional constant laboratory-frame bias
$\mathbf{H}_{\text{bias}}$, the applied {doc}`Zeeman field <../interactions/zeeman>` is:

```{math}
:label: public-hysteresis-applied-field
\mathbf{H}_{\text{ext}, i} = \mathbf{H}_{\text{bias}} + h_i \mathbf{u}_H
```

The bias $\mathbf{H}_{\text{bias}}$ is zero unless `bias_field_mT` is authored
explicitly; when set, it applies uniformly to preparation, auto-saturation
probes, major-loop points, angular-family variants, adaptive refinement, and
minor loops. Each field point relaxes from the previous settled magnetization
state (warm start) using the configured `settle_pipeline`. See
{doc}`relaxation` for stopping criteria at a fixed field.

The reported loop magnetization $\langle \mathbf{m} \rangle$ is the
moment-weighted average over the magnetic volume:

```{math}
:label: public-hysteresis-moment-average
\langle \mathbf{m} \rangle = \frac{\int M_s(\mathbf{r})\,\mathbf{m}(\mathbf{r})\,dV}{\int M_s(\mathbf{r})\,dV}
```

Loop metrics (`H_c+`, `H_c-`, `M_r+`, `M_r-`, `loop_area`) are evaluated
against the swept amplitude $h_i$ (not $|\mathbf{H}_{\text{ext}, i}|$), while
every point record stores the full applied vector $\mathbf{H}_{\text{ext}, i}$
in $\text{A/m}$.

### Physics-based automatic field bounds and step sizing

Setting `field_min_mT="auto"`, `field_max_mT="auto"`, and/or `field_step_mT="auto"`
(optionally tuned via `auto_field_schedule=fm.AutoFieldSchedule(...)`) activates
a two-layer physics estimator:

1. **Layer A (deterministic analytical estimate):** computes the Aharoni (1998)
   rectangular-prism demagnetizing tensor $\mathbf{N}$, the coupled macrospin
   anisotropy–demagnetization stiffness tensor $\mathbf{Q}$, the multi-domain /
   flux-closure demagnetizing scale (using exchange length
   $l_{\text{ex}} = \sqrt{2 A_{\text{ex}} / (\mu_0 M_s^2)}$), and any authored
   interfacial/bulk DMI, interlayer RKKY, and exchange-bias couplings, centered
   around the parallel bias projection
   $-b_{\parallel} = -\mu_0 \mathbf{H}_{\text{bias}} \cdot \mathbf{u}_H$ and
   rounded to clean decimal bounds and steps.
2. **Layer B (runtime saturation bracketing, default `mode="physics_and_probe"`):**
   reuses the stage's persistent `HysteresisBackendSession` (zero backend
   rebuilds) to verify actual saturation at the Layer-A seed field, doubling
   geometrically up to `max_probe_field_mT` when edge domains or non-uniform
   states are not yet saturated. When `enable_adaptive_refinement=True` and no
   manual `adaptive_refinement` is authored, the runner automatically
   synthesizes adaptive switching-region refinement scaled to the softest
   magnetic layer.

Use `mode="physics_only"` to skip Layer-B runtime probing and sweep directly
using the analytical Layer-A bounds. You can also mix explicit bounds with
`field_step_mT="auto"` (for example `field_min_mT=-120, field_max_mT=120,
field_step_mT="auto"`).

(python-api-studies-hysteresis-symbols-and-si-units)=
## Symbols and SI units

Field schedules and `bias_field_mT` are authored and displayed in millitesla
($\text{mT}$, representing $\mu_0 H$) and lowered canonically with a
`field_unit_provenance` record mapping `mu0_h` ($\text{mT}$) to canonical
`h_ext` ($\text{A/m}$) via $\mu_0 = 4\pi \times 10^{-7}\,\text{H/m}$
($1\,\text{nT} = 10^{-6}\,\text{mT}$).

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $\mathbf{H}_{\text{ext}, i}$ | External magnetic field vector applied at sweep point $i$ | $\text{A/m}$ |
| $\mathbf{H}_{\text{bias}}$ | Optional constant laboratory-frame bias field of the stage | $\text{A/m}$ |
| $h_i$ | Swept magnetic field amplitude at step $i$ | $\text{A/m}$ |
| $\mathbf{u}_H$ | Unit direction vector of the swept magnetic field | $1$ |
| $i$ | Sweep point index | $1$ |
| $\mu_0$ | Vacuum permeability ($4\pi \times 10^{-7}$) | $\text{H/m}$ |
| $M_s$ | Saturation magnetization | $\text{A/m}$ |
| $\mathbf{m}$ | Normalized local magnetization vector | $1$ |
| $\langle \mathbf{m} \rangle$ | Moment-weighted volume average of $\mathbf{m}$ | $1$ |
| $\mathbf{r}$ | Position vector | $\text{m}$ |
| $dV$ | Volume element | $\text{m}^3$ |

(python-api-studies-hysteresis-assumptions-and-validity)=
## Assumptions and validity

- Quasistatic equilibrium assumption: the sweep advances from equilibrium to
  equilibrium without dynamic sweep-rate ($dH/dt$) effects.
- Constructor checks run immediately (`bias_field_mT` must contain 3 finite
  millitesla values; `dynamics` must be LLG, rejecting LLB; `direction` must be
  non-zero; `on_non_convergence="run_next_algorithm"` requires a following
  step).
- Lowering and planning additionally verify sweep monotonicity, branch
  scheduling, settle-step consistency, `fem.gpu_bb_preconditioner` legality
  (requires an explicit FEM GPU lane and at least one `projected_gradient_bb`
  settle step), mesh cardinality, and backend capabilities without silent
  GPU-to-CPU fallback.

(python-api-studies-hysteresis-python-api)=
## Python API

### `Hysteresis` parameters

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `Hysteresis.outputs` | `Sequence[TimeOutputSpec]` | `required` | $1$ | Field/scalar outputs | Per-point sampling | FEM/FDM CPU/GPU | `sampling.outputs` |
| `Hysteresis.field_min_mT` | `float \| Literal["auto"] \| None` | `None` | $\text{mT}$ | Finite number or `"auto"`; required for a uniform or auto sweep | Lower sweep field bound (or physics-estimated bound when `"auto"`) | FEM/FDM CPU/GPU | `field_min_mT` / `auto_field_schedule.auto_min` |
| `Hysteresis.field_max_mT` | `float \| Literal["auto"] \| None` | `None` | $\text{mT}$ | Finite number or `"auto"`; required for a uniform or auto sweep | Upper sweep field bound (or physics-estimated bound when `"auto"`) | FEM/FDM CPU/GPU | `field_max_mT` / `auto_field_schedule.auto_max` |
| `Hysteresis.field_step_mT` | `float \| Literal["auto"] \| None` | `None` | $\text{mT}$ | Finite nonzero number or `"auto"`; required for a uniform or auto sweep | Sweep field increment (or physics-estimated nice step when `"auto"`) | FEM/FDM CPU/GPU | `field_step_mT` / `auto_field_schedule.auto_step` |
| `Hysteresis.auto_field_schedule` | `AutoFieldSchedule \| None` | `None` | $1$ | Validated `AutoFieldSchedule` (`mode`, `margin_factor`, `target_points_per_branch`, `angular_policy`, `max_probe_field_mT`) | Fine-grained policy for physics-based automatic bounds, Layer-B saturation probing, and adaptive-step synthesis | FEM/FDM CPU/GPU | `auto_field_schedule` |
| `Hysteresis.field_values_mT` | `Sequence[float] \| None` | `None` | $\text{mT}$ | Non-empty, finite | Explicit field-point schedule | FEM/FDM CPU/GPU | `field_values_mT` |
| `Hysteresis.direction` | `tuple[float, float, float] \| None` | `None` | $1$ | Non-zero length-3 vector | Field sweep direction | FEM/FDM CPU/GPU | `direction` |
| `Hysteresis.orientation` | `FieldOrientation \| None` | `None` | $1$ | Validated `FieldOrientation` (spherical angles, preset, or vector) | Structured field-axis orientation | FEM/FDM CPU/GPU | `orientation` |
| `Hysteresis.measurement_axis` | `str \| MeasurementAxis` | `"field_axis"` | $1$ | `field_axis`, `sample_normal`, `easy_axis`, or `MeasurementAxis` | Projection axis for the loop | FEM/FDM CPU/GPU | `measurement_axis` |
| `Hysteresis.angular_family` | `HysteresisAngularFamily \| None` | `None` | $1$ | Non-empty sequence of `HysteresisAngularVariant`; compatible with fixed laboratory-frame `bias_field_mT` | Multi-angle family of hysteresis loops | FEM/FDM CPU/GPU | `angular_family` |
| `Hysteresis.initial_protocol` | `str` | `"positive_saturation"` | $1$ | `as_authored`, `zero_field_relaxed`, `positive_saturation`, `negative_saturation`, or `checkpoint` | Initial-state preparation | FEM/FDM CPU/GPU | `initial_protocol` |
| `Hysteresis.initial_state_ref` | `str \| None` | `None` | $1$ | Non-empty checkpoint reference when `initial_protocol="checkpoint"` | Saved checkpoint reference for initial state | FEM/FDM CPU/GPU | `initial_state_ref` |
| `Hysteresis.saturation` | `SaturationProbe \| None` | `None` | $\text{mT}$ | Validated `SaturationProbe` thresholds and failure policy | Automatic saturation verification probe | FEM/FDM CPU/GPU | `saturation` |
| `Hysteresis.branch_mode` | `str` | `"major_loop"` | $1$ | `major_loop`, `major_with_minor_loops`, `virgin_curve`, `virgin_then_major_loop` | Loop topology | FEM/FDM CPU/GPU | `branch_mode` |
| `Hysteresis.settle_pipeline` | `SettlePipeline \| SettleTree \| None` | `None` | $1$ | At least one step; `run_next_algorithm` needs a successor | Per-point settle program | FEM/FDM CPU/GPU | `settle_pipeline` |
| `Hysteresis.storage` | `HysteresisStorage \| None` | `None` | $1$ | Valid magnetization storage mode (`key_events`, `selected`, `every_n`, `every_step`, `none`) | Storage policy | FEM/FDM CPU/GPU | `storage` |
| `Hysteresis.field_schedule` | `PiecewiseFieldSchedule \| None` | `None` | $\text{mT}$ | Non-empty `FieldSegment` sequence | Piecewise multi-resolution field schedule | FEM/FDM CPU/GPU | `field_schedule` |
| `Hysteresis.schedule_refinements` | `Sequence[FieldWindow] \| None` | `None` | $\text{mT}$ | Validated `FieldWindow` list | Local static field-grid refinement windows | FEM/FDM CPU/GPU | `schedule_refinements` |
| `Hysteresis.adaptive_refinement` | `AdaptiveRefinement \| None` | `None` | $1$ | Positive pass/insertion limits and step bounds | Adaptive susceptibility/coercivity refinement | FEM/FDM CPU/GPU | `adaptive_refinement` |
| `Hysteresis.minor_loops` | `Sequence[MinorLoop] \| None` | `None` | $\text{mT}$ | Required/validated reversal loops when `branch_mode="major_with_minor_loops"` | Minor/recoil reversal loop specifications | FEM/FDM CPU/GPU | `minor_loops` |
| `Hysteresis.record_electrical` | `bool` | `False` | $1$ | Boolean | Record electrical observables at field points | MTJ studies | `record_electrical` |
| `Hysteresis.per_layer_magnetization` | `bool` | `False` | $1$ | Boolean | Record magnetization for each layer | MTJ studies | `per_layer_magnetization` |
| `Hysteresis.dc_bias_current` | `float` | `0.0` | $\text{A}$ | Finite | DC bias current during the sweep | MTJ studies | `dc_bias_current` |
| `Hysteresis.circuit_id` | `str \| None` | `None` | $1$ | Nonempty when set | Select an external circuit | MTJ studies | `circuit_id` |
| `Hysteresis.bias_field_mT` | `tuple[float, float, float] \| None` | `None` | $\text{mT}$ | Exactly 3 finite values; fixed laboratory-frame vector | Constant bias $\mu_0 \mathbf{H}_{\text{bias}}$ added at every sweep point | FEM/FDM CPU/GPU | `bias_field_mT` |
| `Hysteresis.dynamics` | `MagneticDynamics \| None` | `None` | $1$ | LLG dynamics only (LLB rejected); populated automatically from `study.solver(...)` | Inherited solver defaults (timestep, integrator, $\gamma$) for LLG settle steps | FEM/FDM CPU/GPU | `dynamics` |

### Companion schedule, settle, and storage schemas

| Class | Key parameters & defaults | Purpose |
| --- | --- | --- |
| `FieldOrientation` | `kind`, `preset_name=None`, `theta_deg=None`, `phi_deg=None`, `vector=None` | Structured applied-field orientation descriptor |
| `MeasurementAxis` | `kind`, `vector=None` | Custom projection axis for $M(B)$ hysteresis loops |
| `HysteresisAngularFamily` / `HysteresisAngularVariant` | `variants`, `family_id="angular_family"`, `label=""`; `variant_id`, `orientation`, `label=""`, `measurement_axis=None` | Sweep multiple field orientations in one hysteresis specification |
| `SaturationProbe` | `mode="auto"`, `max_field_mT=300.0`, `susceptibility_threshold=1e-3`, `transverse_threshold=1e-2`, `on_failure="continue_with_warning"` | Automated saturation certification before starting the loop |
| `AutoFieldSchedule` | `mode="physics_and_probe"`, `auto_min=True`, `auto_max=True`, `auto_step=True`, `margin_factor=1.25`, `target_points_per_branch=21`, `enable_adaptive_refinement=True`, `adaptive_min_step_ratio=0.1`, `angular_policy="per_variant"`, `max_probe_field_mT=None` | Physics-based automatic field bounds, Layer-B saturation bracketing, and coarse/adaptive step sizing |
| `PiecewiseFieldSchedule` / `FieldSegment` | `segments`; `start`, `stop`, `step`, `segment_id=""`, `label=""`, `endpoint_policy="include_stop"`, `reason=""` | Multi-segment nonuniform field schedule |
| `FieldWindow` | `center_mT`, `half_width_mT`, `step_mT`, `reason=""`, `priority=None` | Local refinement window around switching fields |
| `AdaptiveRefinement` | `enabled=True`, `max_passes=1`, `max_insertions_per_pass=16`, `dm_dh_threshold_per_mT=0.02`, `max_step_mT=5.0`, `min_step_mT=0.1`, `include_zero_crossings=True`, `include_high_susceptibility=True`, `include_in_metrics=False` | On-the-fly insertion of points near coercive/high-$\chi$ transitions |
| `MinorLoop` | `reversal_mT`, `return_mT`, `intermediate_fields_mT=None`, `continuation_policy="branch_only"` | Reversal/recoil minor loop definition |
| `SettlePipeline` / `SettleTree` / `SettleBranch` | `steps`; `default`, `branches`; `when`, `run` | Ordered fallback pipeline or branch-conditioned settle tree |
| `RelaxStep` / `MinimizeStep` / `DynamicsSettleStep` | `method` (`llg_overdamped` / `projected_gradient_bb` / `heun_dynamics_settle`), tolerances, `max_steps`, `applies_to`, `stop_criteria`, `timestep_s`, `max_pseudotime_s`, `max_physical_time_s`, `on_non_convergence`, `retry_timestep_scale`, `retry_max_attempts` | Per-point settle steps inside a pipeline or tree |
| `HysteresisStorage` | `scalar_history=True`, `magnetization="selected"`, `every_n=5`, `key_events=True`, `key_event_threshold_dm=0.02` | Snapshot retention policy across loop points |

The canonical stage entrypoints `study.stages.add_hysteresis_sweep(...)` and
`study.stages.add_hysteresis_branch(field_values_t=..., timestep=..., direction=..., settle=..., save_state=...)`
expose these fields directly by keyword.

### Complete stage-first example

```python
# %% Multi-stage workflow: prepare at fixed b_ext, sweep with explicit bias, then continue
import fullmag as fm

nm = 1.0e-9

# %% Study and execution lane
study = fm.study("hysteresis_api_example")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")

# %% Geometry, material, initial state, and interactions
study.universe(mode="manual", size=(32 * nm, 32 * nm, 4 * nm), center=(0.0, 0.0, 0.0))
study.cell(4 * nm, 4 * nm, 4 * nm)
film = study.geometry(fm.Box(32 * nm, 32 * nm, 4 * nm), name="film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(0.0, -1.0, 0.0)
study.exchange()
study.demag()

# %% Stage 1: prepare equilibrium at a fixed external field (used by relax & final run)
study.b_ext(0.0, -0.1, 1.0e-9)
study.stages.add_relax(algorithm="projected_gradient_bb", max_steps=100, tolA=1.0)

# %% Stage 2: hysteresis sweep with explicit 1 nT out-of-plane symmetry-breaking bias
# Prior study.b_ext(...) is ignored during the sweep; initial_protocol="as_authored"
# starts from Stage 1's relaxed magnetization.
study.solver(fix_dt=1.0e-13)
study.stages.add_hysteresis_sweep(
    field_values_mT=[-80.0, 0.0, 80.0],
    direction=(0.0, 1.0, 0.0),
    bias_field_mT=(0.0, 0.0, 1.0e-6),
    initial_protocol="as_authored",
    branch_mode="major_loop",
    settle_pipeline=fm.SettlePipeline([
        fm.MinimizeStep(
            method="projected_gradient_bb",
            torque_tolerance=1.0,
            max_steps=300,
            on_non_convergence="run_next_algorithm",
        ),
        fm.RelaxStep(
            method="llg_overdamped",
            alpha=1.0,
            torque_tolerance=1.0,
            max_steps=200,
        ),
    ]),
    storage=fm.HysteresisStorage(magnetization="every_step", scalar_history=True),
)

# %% Stage 3: downstream dynamics run still sees original study.b_ext(0.0, -0.1, 1.0e-9)
study.stages.add_run(until=5.0e-13)
```

### Automatic physics-based field bounds and step example

```python
# %% Automatic field bounds & step sizing for a 500 x 500 x 10 nm Permalloy thin film
import fullmag as fm

nm = 1.0e-9
study = fm.study("py_thin_film_auto_hysteresis")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")

study.universe(mode="manual", size=(500 * nm, 500 * nm, 10 * nm), center=(0.0, 0.0, 0.0))
study.cell(500 * nm / 64.0, 500 * nm / 64.0, 10 * nm)

film = study.geometry(fm.Box(500 * nm, 500 * nm, 10 * nm), name="py_film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
study.exchange()
study.demag()

# Layer A estimates in-plane demag/flux-closure bounds (~+/-75 mT vs ~+/-1250 mT OOP);
# Layer B brackets true saturation on the persistent GPU session and enables adaptive switching refinement.
study.stages.add_hysteresis_sweep(
    field_min_mT="auto",
    field_max_mT="auto",
    field_step_mT="auto",
    auto_field_schedule=fm.AutoFieldSchedule(
        mode="physics_and_probe",
        margin_factor=1.25,
        target_points_per_branch=21,
        enable_adaptive_refinement=True,
    ),
    direction=(1.0, 0.0, 0.0),
    bias_field_mT=(0.0, 0.5, 0.0),
    branch_mode="major_loop",
    storage=fm.HysteresisStorage(magnetization="key_events", scalar_history=True),
)
```

(python-api-studies-hysteresis-problem-ir)=
## ProblemIR

`Hysteresis.to_ir()` emits `{"kind": "hysteresis", ...}` including
`field_unit_provenance`, `measurement_axis`, `initial_protocol`, `branch_mode`,
`sampling`, and optional sweep, orientation, `bias_field_mT`, `dynamics`,
refinement, minor-loop, settle, and storage extensions. Optional keys are
omitted when left at default.

```json
{
  "kind": "hysteresis",
  "field_unit_provenance": {
    "authored_quantity": "mu0_h",
    "authored_unit": "mT",
    "canonical_quantity": "h_ext",
    "canonical_unit": "A/m",
    "display_unit": "mT",
    "mu0_h_per_m": 1.2566370614359173e-06
  },
  "measurement_axis": "field_axis",
  "initial_protocol": "as_authored",
  "branch_mode": "major_loop",
  "sampling": {"outputs": [{"kind": "scalar", "name": "E_total", "every_seconds": 1e-12}]},
  "field_values_mT": [-80.0, 0.0, 80.0],
  "direction": [0.0, 1.0, 0.0],
  "bias_field_mT": [0.0, 0.0, 1e-06],
  "dynamics": {"kind": "llg", "gyromagnetic_ratio": 221100.0, "integrator": "auto", "fixed_timestep": 1e-13},
  "settle_pipeline": {
    "kind": "sequence",
    "steps": [
      {"kind": "minimize", "method": "projected_gradient_bb", "torque_tolerance": 1.0, "energy_tolerance": 1e-20, "max_steps": 300, "on_non_convergence": "run_next_algorithm"},
      {"kind": "relax", "method": "llg_overdamped", "alpha": 1.0, "torque_tolerance": 1.0, "max_steps": 200, "on_non_convergence": "continue_with_warning"}
    ]
  }
}
```

At runtime, `hysteresis_metrics.json` records `bias_field_mT`,
`bias_field_source` (`"explicit_bias_field_mT"` when authored, omitted
otherwise), `magnetization_average_weighting`
(`moment_weighted_fdm_ms_volume` or `moment_weighted_fem_p1_lumped_ms_volume`),
and—when automatic field estimation is used—`auto_field_resolution`, pairing the
requested `AutoFieldSchedule` intent with the Layer-A analytical estimate,
Layer-B saturation probe outcome, and resolved `resolved_field_min_mT`,
`resolved_field_max_mT`, `resolved_field_step_mT`, and
`resolved_adaptive_min_step_mT`.

(python-api-studies-hysteresis-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

Requested intent (field schedule, `bias_field_mT`, inherited `dynamics`,
protocol, branch mode, settle pipeline, and storage) is preserved verbatim in
Python, `ProblemIR`, and canonical script / `SceneDocument` round trips.
Resolved execution (backend lane, integrator resolution of `"auto"` to `rk23`
or `heun`, persistent session counters, and actual settle algorithm trace) is
recorded separately in execution provenance. Validation errors reject zero field
steps, non-finite `bias_field_mT`, LLB dynamics, invalid protocols/axes,
inconsistent settle pipelines, and `fem.gpu_bb_preconditioner` without a
`projected_gradient_bb` step. Unsupported combinations fail capability checks
without silent GPU-to-CPU fallback.

(python-api-studies-hysteresis-discrete-realization)=
## Discrete realization

All four solver lanes avoid rebuilding contexts, FFT plans, or linear-solver
factorizations between hysteresis field points and settle-pipeline steps:

- **FDM CPU:** open-boundary 3D/single-layer and periodic Newell demagnetizing
  kernels share a bounded 32 MiB kernel cache across sweep points and settle
  steps; averaging uses cellwise $M_s V$ weights.
- **FDM GPU (single-grid and multilayer):** persistent CUDA sessions
  (`PersistentCudaFdmSession` and `PersistentCudaMultilayerSession`) keep CUDA
  contexts, cuFFT plans, demag kernels, and device magnetization resident on
  the GPU across sweep points and PG-BB / LLG / `DynamicsSettleStep`
  transitions. Applied fields, timesteps, and uniform/per-layer dampings update
  in-place (`step_device_allocation_count = 0`, `step_fft_plan_creation_count = 0`).
  See {ref}`numerical-methods-performance-fdm-core`.
- **FEM CPU and FEM GPU:** `PersistentNativeFemSession` keeps MFEM meshes,
  exchange/mass operators, hypre AMG preconditioners, and cuDSS factorizations
  alive across sweep points, updates uniform damping in-place (syncing device
  `materials.alpha` only when $\alpha$ changes), and keeps
  `fem.gpu_bb_preconditioner` dormant during fallback LLG/dynamics steps without
  rebuilding the context. Moment-weighted averaging supports both `Tet4` and
  `Hex8` (`2x2x2` Gauss-Legendre lumped weights). See
  {ref}`numerical-methods-performance-fem-gpu-kernels`.

(python-api-studies-hysteresis-implementation-mapping)=
## Implementation mapping

| Solver | Device | Status | Notes |
| --- | --- | --- | --- |
| FEM | CPU | `runtime_verified_smoke` | Persistent `PersistentNativeFemSession` (MFEM/hypre AMG reuse, in-place uniform damping); verified with Poisson-Robin demag and explicit `bias_field_mT`. |
| FEM | GPU | `runtime_verified_smoke` | Persistent GPU session (cuDSS/hypre + dormant `gpu_bb_preconditioner` across PG-BB and LLG fallback); verified on `NVIDIA GeForce RTX 4080 SUPER` (`fallback_count=0`, `hot_loop_compute_h2d_bytes=0`, `hot_loop_compute_d2h_bytes=0`). |
| FDM | CPU | `runtime_verified_smoke` | Bounded 32 MiB Newell demag kernel cache shared across open-BC and periodic workspaces; verified with `angular_family` and explicit laboratory-frame `bias_field_mT`. |
| FDM | GPU | `runtime_verified_smoke` | Persistent single-grid and multilayer CUDA sessions with in-place field/damping updates (`create_count=1`, `fallback_count=0`); verified in FP32 and FP64 on `NVIDIA GeForce RTX 4080 SUPER`. |

(python-api-studies-hysteresis-validation)=
## Validation

Compare ascending and descending branches at matching fields and inspect
`hysteresis_settle_trace.json` and `metric_statuses` before interpreting
coercive fields or jumps as switching. Unit, parity, and end-to-end
`fullmag-bin --headless` verification across FDM CPU, FDM GPU (FP32/FP64 and
multilayer), FEM CPU, and FEM GPU passed on 2026-12-18 on `NVIDIA GeForce RTX
4080 SUPER` (CUDA 12.6, driver `617.42`) and host CPU (`84/84 hysteresis::tests`,
`11/11 newell_kernel`, `4/4 direct_minimizer`, `2/2 mtj_m1_2_b2_rh_hysteresis`,
`127` Python tests, and 5 end-to-end `.py` runs).

(python-api-studies-hysteresis-limitations)=
## Limitations

- A saved loop can include points that reached `max_steps`; inspect
  `convergence_quality_summary` and `warnings` in `hysteresis_metrics.json`.
- `bias_field_mT` is a single constant laboratory-frame vector per stage; a
  field-dependent offset requires separate stages.
- `loop_area` is reported as the reduced trapezoid integral of $m_{\parallel}$
  over $h_i$ in $\text{mT}$ rather than physical energy loss $W$ in
  $\text{J/m}^3$.
- Higher-order non-P1 FEM averaging and interpolated minor-loop reversal states
  remain deferred.

(python-api-studies-hysteresis-scientific-bibliography)=
## Scientific bibliography

1. E. C. Stoner and E. P. Wohlfarth, "A mechanism of magnetic hysteresis in
   heterogeneous alloys", *Phil. Trans. R. Soc. Lond. A* 240, 599–642 (1948),
   DOI: `10.1098/rsta.1948.0007`.
2. W. F. Brown, Jr., *Micromagnetics*, Interscience Publishers, New York (1963).
3. G. Bertotti, *Hysteresis in Magnetism*, Academic Press, San Diego (1998).
4. A. Vansteenkiste et al., "The design and verification of MuMax3",
   *AIP Advances* 4, 107133 (2014), DOI: `10.1063/1.4899186`.
5. A. Aharoni, "Demagnetizing factors for rectangular ferromagnetic prisms",
   *Journal of Applied Physics* 83, 3432–3434 (1998),
   DOI: `10.1063/1.367113`.

## Control Room support

Status: Stage authoring, $M(B)$ loop plotting, and snapshot replay are `partial`; the stage editor exposes core sweep bounds and settle controls, while nested `SettleTree` pipelines remain Python-only.

| Python/API surface | Control Room path | Status | Transaction |
| --- | --- | --- | --- |
| Sweep field bounds, `Auto (physics)` live estimator, steps, & settle tolerance (`HysteresisStageSpec`) | `Model Explorer -> Stages -> Add stage -> Hysteresis` (`HysteresisStageSpec`) | `partial` | Submit stage draft (manual uniform, `Auto (physics)` with live Layer-A preview & one-click copy to manual bounds, or piecewise segments) and trigger stage compute; downstream result resources are invalidated |
| Interactive $M(B)$ hysteresis curve & snapshot scrub | `Analysis Plots` (`HysteresisChart`) linked with `PlanarSnapshotNavigator` (2D) & `HysteresisReplayGlyphLayer` (3D) | `inspection-only` | Clicking any point updates `Selection` (`stageId`, `snapshotId`, `field_value_mT`, `branch_id`) for synchronized 2D/3D replay |
| Arbitrary `SettlePipeline` / `SettleTree` schedules | `Model Explorer -> Stages -> <stage>` | `Python-only` | Stage renders read-only metadata in UI; authored in Python |

```{image} /_static/images/ui/charts-hysteresis-loop-playback.png
:alt: Control Room hysteresis loop plot synchronized with field-sweep snapshot playback in 2D and 3D views
:align: center
:width: 100%
```

```{image} /_static/images/ui/inspector-study-stages-and-rerun.png
:alt: Control Room Study and Stage Inspectors for editing and re-running hysteresis stages
:align: center
:width: 100%
```

Study parameters and nested settle pipelines outside `HysteresisStageSpec` remain Python-only.
See {doc}`/frontend/capability-register` and {doc}`/frontend/inspectors/studies-and-stages`.
Frontend source owners: `apps/control-room/src/modules/inspector/inspectors/study/StudyStagesSpec.tsx`, `apps/control-room/src/modules/inspector/inspectors/study/stages/HysteresisStageSpec.tsx`, and `apps/control-room/src/modules/analysis-plots/AnalysisPlotsView.tsx`.

(python-api-studies-hysteresis-source-code-index)=
## Source-code index

| Claim | Path | Stable symbol | Responsibility | Evidence |
| --- | --- | --- | --- | --- |
| Constructor, validation, lowering | [`packages/fullmag-py/src/fullmag/model/study.py`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/packages/fullmag-py/src/fullmag/model/study.py#L4100) | [`class Hysteresis`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/packages/fullmag-py/src/fullmag/model/study.py#L4100), `class AutoFieldSchedule` | Hysteresis study schedule, `"auto"` field bounds/step, `bias_field_mT`, `dynamics`, settle, and storage lowering | `test_hysteresis_auto_field.py`, `test_hysteresis_bias_field.py` & API contract tests |
| Layer-A analytical auto estimator | `crates/fullmag-plan/src/hysteresis_auto.rs` | `aharoni_prism_demag_factors`, `estimate_hysteresis_auto_field_from_inputs` | Deterministic Layer-A Aharoni demag, stiffness tensor $\mathbf{Q}$, flux-closure, DMI/RKKY/exchange-bias, and bias-centered bounds/step estimator | `fullmag-plan::hysteresis_auto::tests` (5/5) & OpenAPI v2 live preview |
| Layer-B runtime saturation bracketing | `crates/fullmag-runner/src/hysteresis.rs` | `resolve_hysteresis_auto_field_runtime` | Persistent-session saturation bracketing, adaptive-refinement synthesis, and `auto_field_resolution` provenance | `hysteresis::tests` & FDM/FEM GPU E2E runs |
| Settle policy | [`packages/fullmag-py/src/fullmag/model/study.py`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/packages/fullmag-py/src/fullmag/model/study.py#L4059) | `class SettlePipeline`, `SettleTree`, `RelaxStep`, `MinimizeStep`, `DynamicsSettleStep` | Per-point settle program | Ownership & round-trip tests |
| Stage surface | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/packages/fullmag-py/src/fullmag/world.py#L7530) | [`add_hysteresis_sweep`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/packages/fullmag-py/src/fullmag/world.py#L7530) | Stage-first authoring entrypoint inheriting `study.solver(...)` and preserving prior `b_ext` for non-hysteresis stages | `test_hysteresis_bias_field.py` |
| Branch surface | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/packages/fullmag-py/src/fullmag/world.py#L7705) | [`add_hysteresis_branch`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/packages/fullmag-py/src/fullmag/world.py#L7705) | Explicit branch builder replacing and restoring prior `b_ext` | `test_hysteresis_bias_field.py` |
| Field & bias resolution | [`crates/fullmag-runner/src/hysteresis.rs`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/crates/fullmag-runner/src/hysteresis.rs#L6370) | [`resolve_hysteresis_bias`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/crates/fullmag-runner/src/hysteresis.rs#L6370), [`hysteresis_applied_field`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/crates/fullmag-runner/src/hysteresis.rs#L6407) | Explicit `bias_field_mT` resolution and $\mathbf{H}_{\text{ext}, i} = \mathbf{H}_{\text{bias}} + h_i \mathbf{u}_H$ | `hysteresis::tests` (84/84) & 5 E2E runs |
| Persistent 4-lane reuse | [`crates/fullmag-runner/src/hysteresis.rs`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/crates/fullmag-runner/src/hysteresis.rs#L3825) | [`HysteresisBackendSession`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/crates/fullmag-runner/src/hysteresis.rs#L3825) | Cross-lane persistent CUDA FDM, multilayer CUDA FDM, and native FEM CPU/GPU session reuse | GPU/CPU parity tests on RTX 4080 SUPER |
| Moment-weighted FEM averaging | [`crates/fullmag-runner/src/hysteresis.rs`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/crates/fullmag-runner/src/hysteresis.rs#L5341) | [`fem_accumulate_cell_nodal_moment_weights`](https://github.com/MateuszZelent/fullmag/blob/cd615260c06721e63293da2b877113efdbffcfc1/crates/fullmag-runner/src/hysteresis.rs#L5341) | Lumped nodal moment weights for `Tet4` and $2\times2\times2$ Gauss-Legendre `Hex8` cells | `hysteresis::tests` |
