# Hysteresis Sweep Semantics

- Status: implementation-audited
- Owners: Fullmag Core
- Last updated: 2026-12-19
- Last implementation audit: 2026-12-19 (worktree `hysteresis-auto-field-20261219`)
- Related ADRs: `docs/adr/0011-resource-first-api.md`
- Related specs: `docs/specs/resource-first-control-room-api-v2.md`, `docs/specs/frontend-v2/16-charts-analysis-module.md`, `docs/superpowers/specs/2026-12-19-hysteresis-supervisor-design.md`
- Related physics notes: [Hysteresis Supervisor and Nucleation Control](0935-hysteresis-supervisor-and-nucleation-control.md)

(problem-statement)=
## 1. Problem Statement

Quasistatic hysteresis loops are a primary scientific diagnostic in micromagnetics, representing the response of a ferromagnet to a sequence of external fields. This note documents the physics-first semantics for authoring, planning, executing, and analyzing hysteresis loops, including OOP/IP field geometries, auto-saturation probe passes, and history-dependent minor loops. For online adaptive field stepping, rollback, saddle-point/PBC lock-in detection, variational escape probes, isothermal finite-temperature sweeps, and preflight sample realism (`GrainsPreset`, `NucleationSpot`), see [Hysteresis Supervisor and Nucleation Control](0935-hysteresis-supervisor-and-nucleation-control.md).

## 2. Physical Model

(governing-equations)=
### 2.1 Governing Equations

Hysteresis is treated as a sequence of equilibrium or metastable states. For each external field magnitude $h_i$ along a unit direction vector $\mathbf{u}_H$, the total magnetic field is:

```{math}
:label: hysteresis-applied-field
\mathbf{H}_{\text{ext}, i} = \mathbf{H}_{\text{bias}} + h_i \mathbf{u}_H
```

$\mathbf{H}_{\text{bias}}$ is an optional constant laboratory-frame bias field
that stays the same at every point of the stage. It is zero when
`bias_field_mT` is not authored, which gives the pure swept field
$\mathbf{H}_{\text{ext}, i} = h_i \mathbf{u}_H$.
A typical use is a small symmetry-breaking field, for example a sweep of
$B_y$ from $-100$ to $-15$ mT with a constant $B_z = +1$ nT
(`bias_field_mT=(0.0, 0.0, 1e-6)`). This matches the mumax-style loop
`B_ext = vector(0, B, 1e-9)` with one `minimize()` per field.
Any uniform Zeeman field (`study.b_ext(...)`) authored earlier in the script
applies to non-hysteresis stages before and after the sweep (for example a
preceding `add_relax(...)` or a following `add_run(...)`) and is silently
ignored during the hysteresis sweep itself, preventing accidental field
doubling when a script sets `b_ext` before a preparation relax stage.
Analogously, `study.stages.add_hysteresis_branch(...)` replaces any active
`b_ext` with each branch point's swept field and restores the prior `b_ext`
when the branch finishes. A constant offset inside a hysteresis stage must
therefore always be authored explicitly via `bias_field_mT`.
The bias also applies to the preparation settle and to the auto-saturation
probe. With `initial_protocol="zero_field_relaxed"` the preparation field is
therefore $\mathbf{H}_{\text{bias}}$ alone. A large bias perpendicular to
$\mathbf{u}_H$ can make the probe's transverse-magnetization check report that
the sample is not saturated. When `bias_field_mT` is combined with
`angular_family`, $\mathbf{H}_{\text{bias}}$ acts as a fixed global
(laboratory-frame) vector added to every orientation variant's swept field
$h_i \mathbf{u}_{H,v}$.
Non-field script-sequence settings authored before `add_hysteresis_sweep(...)`
— including `study.solver(...)` (`dynamics`), materials, interactions, and the
preceding stage's final magnetization state when
`initial_protocol="as_authored"` — are preserved by the hysteresis stage.

The magnetization $\mathbf{m}$ is relaxed to a local minimum of the total energy density:

```{math}
:label: hysteresis-total-energy
E_{\text{total}} = E_{\text{ex}} + E_{\text{demag}} + E_{\text{ext}} + E_{\text{ani}} + E_{\text{dmi}} + \dots
```

#### Projections and Averages
The averaged magnetization vector $\langle\mathbf{m}\rangle$ is moment-weighted across multi-material geometries:

```{math}
:label: hysteresis-moment-weighted-average
\langle\mathbf{m}\rangle = \frac{\int M_s(\mathbf{r}) \mathbf{m}(\mathbf{r}) dV}{\int M_s(\mathbf{r}) dV}
```

We define the following scalar observables:
- Parallel Magnetization: $m_{\parallel} = \langle\mathbf{m}\rangle \cdot \mathbf{u}_H$
- Out-of-Plane (OOP) Magnetization: $m_{\text{oop}} = \langle\mathbf{m}\rangle \cdot \mathbf{n}_{\text{sample}}$
- In-Plane (IP) Magnetization: $m_{\text{ip}} = |\langle\mathbf{m}\rangle - m_{\text{oop}}\mathbf{n}_{\text{sample}}|$
- Transverse component: $\mathbf{m}_{\text{transverse}} = \langle\mathbf{m}\rangle - m_{\parallel} \mathbf{u}_H$

#### Metrics
- Field coordinate of a point: all loop metrics use the swept amplitude
  $h_i$ (the authored `field_values_mT`), not $|\mathbf{H}_{\text{ext}, i}|$.
  A bias parallel to $\mathbf{u}_H$ therefore shifts the loop along the
  field axis, and a perpendicular bias changes the equilibrium states but not
  the field coordinate. Point records report the full vector
  $\mathbf{H}_{\text{ext}, i}$, bias included.
- Remanence $M_{r\pm}$: Interpolated value of $m_{\parallel}$ at $h = 0$.
- Coercivity $H_{c\pm}$: Interpolated value of $h$ where $m_{\parallel} = 0$.
- Differential susceptibility diagnostic:
  $\chi_{\Delta,i}=\Delta m_{\parallel}/\Delta H_{\text{mT}}$ between adjacent
  settled points. Fullmag reports the maximum absolute finite value in
  `max_differential_susceptibility` with units $1/\text{mT}$.
- Switching field candidates: adjacent point pairs with the largest finite
  $|\chi_{\Delta}|$ are reported as candidate switching intervals. They are
  derivative-based diagnostics, not confirmed coercive fields. A candidate may
  correspond to nucleation, domain-wall motion, reversal, or a numerical
  under-resolved jump depending on the problem and field spacing.
- Loop Area (Energy Dissipation): $W$, defined below.

```{math}
:label: hysteresis-loop-area
W = \mu_0 \oint \mathbf{M} \cdot d\mathbf{H}_{\text{ext}}
```

The bias is constant, so $d\mathbf{H}_{\text{ext}} = \mathbf{u}_H\,dh$ and
the bias does not enter $W$ directly.
Fullmag also reports `loop_closure_summary` with the first/last field gap
and $m_{\parallel}$ gap. `loop_area` remains numeric for compatibility, but
its metric status is `warning` unless the sampled path returns to the initial
field and closes within the configured magnetization tolerance.

Metric warnings are part of the scientific result. Missing positive/negative
coercive crossings, missing remanence interpolation, too few points, unverified
saturation, and non-converged field points must be exposed as warnings rather
than silently represented by zero-valued metrics.

Every reported metric has an explicit status in `metric_statuses`:
`available` means the numeric value is physically supported by the current
loop data, `unavailable` means the value is absent because the required
crossing, interpolation, or data support is missing, and `warning` means the
numeric value exists but interpretation is limited by saturation, convergence,
or loop-completeness diagnostics.

(symbols-and-si-units)=
### 2.2 Symbols and SI Units

| Symbol | Description | SI Unit |
|---|---|---|
| $\mathbf{H}_{\text{ext}}$ | External magnetic field vector | $\text{A/m}$ |
| $\mathbf{H}_{\text{ext}, i}$ | External magnetic field vector applied at sweep point $i$ | $\text{A/m}$ |
| $i$ | Index of a sweep point | $1$ |
| $h_i$ | Field amplitude at step $i$ | $\text{A/m}$ |
| $\mathbf{H}_{\text{bias}}$ | Constant bias field of the stage (default zero) | $\text{A/m}$ |
| $\mu_0$ | Vacuum permeability ($4\pi \times 10^{-7}$) | $\text{H/m}$ |
| $M_s$ | Saturation magnetization | $\text{A/m}$ |
| $\mathbf{M}$ | Magnetization vector $M_s \mathbf{m}$ | $\text{A/m}$ |
| $\mathbf{m}$ | Normalized local magnetization vector | $1$ |
| $\langle\mathbf{m}\rangle$ | Moment-weighted average of $\mathbf{m}$ over the magnetic volume | $1$ |
| $\mathbf{r}$ | Position vector | $\text{m}$ |
| $dV$ | Volume element | $\text{m}^3$ |
| $E_{\text{total}}$ | Total micromagnetic energy density minimized at each field point | $\text{J/m}^3$ |
| $E_{\text{ex}}, E_{\text{demag}}, E_{\text{ext}}, E_{\text{ani}}, E_{\text{dmi}}$ | Exchange, demagnetizing, Zeeman, anisotropy and DMI energy densities | $\text{J/m}^3$ |
| $m_{\parallel}$ | Parallel projection of averaged magnetization | $1$ |
| $\mathbf{n}_{\text{sample}}$ | Unit sample normal (currently $+z$) | $1$ |
| $m_{\text{oop}}, m_{\text{ip}}$ | Out-of-plane and in-plane parts of $\langle\mathbf{m}\rangle$ | $1$ |
| $\mathbf{m}_{\text{transverse}}$ | Part of $\langle\mathbf{m}\rangle$ perpendicular to $\mathbf{u}_H$ | $1$ |
| $M_{r\pm}$ | Remanence: interpolated $m_{\parallel}$ at $h = 0$ on each branch | $1$ |
| $H_{c\pm}$ | Coercivity: interpolated $h$ where $m_{\parallel} = 0$ on each branch | $\text{A/m}$ |
| $\mathbf{u}_H$ | Unit vector of the applied hysteresis field | $1$ |
| $\hat{\mathbf{u}}_{\text{meas}}$ | Unit vector used for reported loop projection | $1$ |
| $\chi_{\Delta}$ | Finite-difference differential susceptibility of $m_{\parallel}$ versus field amplitude | $1/\text{mT}$ |
| $W$ | Hysteresis loop energy loss per unit volume | $\text{J/m}^3$ |
| $\theta, \phi$ | Field orientation angles | $\text{rad}$ (in UI: $\text{deg}$) |
| $\mathbf{N} = \operatorname{diag}(N_x, N_y, N_z)$ | Aharoni rectangular-prism demagnetizing tensor ($N_x + N_y + N_z = 1$) | $1$ |
| $N_{\parallel}, N_{\min}$ | Demagnetizing factor along $\mathbf{u}_H$ ($\mathbf{u}_H^\top \mathbf{N}\mathbf{u}_H$) and minimum principal demagnetizing factor | $1$ |
| $l_{\text{ex}}$ | Exchange length $\sqrt{2 A_{\text{ex}} / (\mu_0 M_s^2)}$ | $\text{m}$ |
| $A_{\text{ex}}$ | Exchange stiffness constant | $\text{J/m}$ |
| $K_{u1}, K_{u2}, K_{c1}, K_{c2}$ | Uniaxial and cubic magnetocrystalline anisotropy constants | $\text{J/m}^3$ |
| $K_s$ | Interfacial perpendicular anisotropy energy density | $\text{J/m}^2$ |
| $D$ | Interfacial or bulk Dzyaloshinskii–Moriya interaction constant | $\text{J/m}^2$ |
| $J_{\text{RKKY}}, J_{\text{eb}}$ | Interlayer RKKY and exchange-bias interface coupling constants | $\text{J/m}^2$ |
| $\mathbf{Q}$ | Macrospin quadratic anisotropy–demagnetization stiffness tensor | $\text{A/m}$ |
| $\sigma_{\text{vortex}}$ | Dimensionless multi-domain / flux-closure regime weight in $[0, 1]$ | $1$ |
| $H_{\text{char}}, H_{\text{est}}$ | Per-material characteristic field and overall Layer-A analytical estimate | $\text{A/m}$ |
| $c_{\text{margin}}$ | Safety margin multiplier applied to $H_{\text{est}}$ or $H_{\text{sat}}$ ($\ge 1$) | $1$ |
| $b_{\parallel}$ | Swept-axis projection of the constant bias field $\mu_0 \mathbf{H}_{\text{bias}} \cdot \mathbf{u}_H$ | $\text{mT}$ |
| $\Delta H_{\text{coarse}}, \Delta H_{\text{min}}$ | Resolved coarse sweep field step and adaptive refinement minimum step | $\text{mT}$ |

Public hysteresis authoring fields named `*_mT` represent the magnetic flux
density equivalent $\mu_0 H$ in millitesla, matching common micromagnetics UI
and mumax-style sweep notation. The canonical physical field remains
$\mathbf{H}_{\text{ext}}$ in $\text{A/m}$; lowering therefore records
`field_unit_provenance` with `authored_quantity="mu0_h"`,
`authored_unit="mT"`, `canonical_quantity="h_ext"`,
`canonical_unit="A/m"`, `display_unit="mT"`, and
`mu0_h_per_m=1.2566370614359172e-6`.
The optional `bias_field_mT` is the vector $\mu_0 \mathbf{H}_{\text{bias}}$ in
millitesla with the same convention; $1$ nT is `1e-6` mT.

(assumptions-and-validity)=
### 2.3 Assumptions and Approximations
- **Quasistatic limit:** The sweep rate $dH/dt$ is assumed to be slow enough that magnetization relaxes fully to a steady state at each step.
- **Warm start:** Backends carry over the final magnetization state of step $i$ as the starting guess for step $i+1$ on the same branch.
- **Projection axis:** `field_axis` reports
  $m_{\parallel}=\langle\mathbf{m}\rangle\cdot\mathbf{u}_H$.
  `sample_normal` reports projection onto the sample $+z$ normal, independent
  of the applied field direction. This keeps in-plane sweeps and OOP readouts
  scientifically distinguishable.
- **OOP/IP decomposition:** `m_oop` and `m_ip` are sample-frame observables,
  not aliases for whichever axis is used by `measurement_axis`.
  `m_oop = <m> . n_sample` and
  `m_ip = |<m> - m_oop n_sample|`. The current default sample frame uses
  `n_sample = +z`; future object/sample-frame extensions must resolve and
  record their `n_sample` instead of silently falling back to global axes.

(discrete-realization)=
## 3. Numerical Interpretation

### 3.1 FDM (CPU and GPU)
- Computes moment-weighted volume averages (`moment_weighted_fdm_ms_volume`)
  using cell-level $M_s$, active mask, and boundary volume fractions.
- External field components are uniform across the grid (or stack) and updated
  in-place between sweep points.
- **FDM CPU:** open-boundary 3D and single-layer Newell demagnetizing kernels
  share the bounded 32 MiB kernel cache
  (`PeriodicNewellKernelCacheKey::with_layout`) alongside periodic kernels,
  avoiding repeated Newell tensor recomputation across sweep points and settle
  steps.
- **FDM GPU (single-grid and multilayer):** `HysteresisBackendSession` retains
  `PersistentCudaFdmSession` (single-grid, including plans with static/constant
  `field_drives`) and `PersistentCudaMultilayerSession` (multilayer stacks for
  both LLG and projected-gradient BB settles). Across sweep points and
  multi-step settle pipelines, CUDA contexts, cuFFT plans, demag kernels, and
  device-resident magnetization remain allocated on the GPU:
  `fullmag_fdm_backend_reconfigure_hysteresis_stage_v1` updates the applied
  field, timestep, and relaxation state in-place, while
  `fullmag_fdm_backend_set_uniform_damping_v1` and
  `fullmag_fdm_backend_set_multilayer_layer_damping_v1` update uniform or
  per-layer damping in-place without destroying the CUDA context or triggering
  extra H2D magnetization uploads.
- Multilayer FDM settle steps apply `step_alpha_override` consistently across
  all layers and clear per-cell `alpha_field` overrides on the temporary settle
  plan, matching single-grid FDM semantics.

### 3.2 FEM (CPU and GPU)
- Averages are weighted by element volumes and nodal basis functions
  (`fem_accumulate_cell_nodal_moment_weights`), supporting lumped nodal moment
  weights for both P1 tetrahedra (`Tet4`: $M_s V_e / 4$ per vertex) and
  hexahedra (`Hex8`: exact $2\times2\times2$ Gauss-Legendre nodal weights),
  skipping marker-0 air elements.
- Multi-region assemblies integrate $M_s(\mathbf{r})$ elements appropriately.
- **FEM CPU and GPU persistent reuse:** `HysteresisBackendSession` retains
  `PersistentNativeFemSession` across all sweep points and settle-pipeline
  steps so MFEM meshes, exchange/mass operators, hypre AMG preconditioners, and
  cuDSS direct factorizations are built once per stage.
  `fullmag_fem_backend_set_uniform_damping_v1` updates uniform $\alpha$
  in-place (syncing device `materials.alpha` only when $\alpha$ actually
  changes so STT/SOT kernels stay exact with zero-byte no-op transfers when
  $\alpha$ is unchanged).
- On FEM GPU, `fem.gpu_bb_preconditioner` is valid on any `StudyIR::Hysteresis`
  stage whose `settle_pipeline` includes a `projected_gradient_bb` step
  (including through the nonexecuted `flat_workspace` carrier). During fallback
  `llg_overdamped` or `DynamicsSettleStep` attempts inside the same sweep,
  `create_persistent_hysteresis_with_initial_effective_field` keeps the
  preconditioner dormant on the persistent handle rather than rebuilding the
  MFEM/GPU context.

### 3.3 Settle Pipeline, Live Publication, and Retry Semantics
- Each hysteresis field point owns a settle pipeline made of relaxation,
  minimization, or dynamics-settle steps.
- On FDM (single-grid and multilayer) and FEM, `RelaxStep.alpha` (default 1)
  and `DynamicsSettleStep.damping` specify a positive, finite, dimensionless
  damping for that attempt. The runner applies the value from `SettleStepIR`
  to a copy of the material and clears its cellwise damping field (leaving the
  authored material intact for subsequent stages). A direct minimizer has no
  LLG time derivative. Persistent CUDA FDM and native FEM sessions update
  uniform (and multilayer per-layer) damping in-place without rebuilding the
  backend handle.
- Stage-level `study.solver(...)` settings lower into `StudyIR::Hysteresis.dynamics`
  (`DynamicsIR::Llg`, rejecting `Llb`). When a settle step omits `timestep_s`,
  the planner/runner inherits the stage dynamics timestep, integrator
  (`"auto"` resolving to `rk23` when adaptive stepping is active else `heun`),
  and gyromagnetic ratio $\gamma$.
- Nested settle steps suppress per-settle full-catalog derived-field dumps
  (`LiveFieldCadence::without_full_catalog`) and strip inner terminal/preview
  flags (`annotate_hysteresis_live_update`) so inner settle completions neither
  trigger redundant D2H derived-field transfers nor prematurely mark the outer
  hysteresis stage complete. Stage step concatenation (`append_stage_steps`)
  rebases `magnetization_source_step` and `magnetization_source_revision` to
  the outer stage step counter so terminal live publication remains consistent
  for both FDM and FEM.
- Each settle step may define an explicit fixed `timestep_s` in seconds. When
  present, the runtime must pass it to the backend for that algorithm attempt
  and disable backend adaptive stepping for the attempt. When omitted, the
  resolved backend timestep or the hysteresis runtime default is used.
- Each settle step may define `max_pseudotime_s` and/or
  `max_physical_time_s` stop limits in seconds. These limits are part of the
  per-algorithm convergence contract, not a UI-only timeout. Runtime lowering
  must propagate them into `RelaxStopIR` so stop reasons and non-convergence
  handling remain auditable.
- `on_non_convergence="run_next_algorithm"` means the next sequence step or
  non-converged tree branch is executed only after the previous step reports a
  non-converged stop reason such as max steps or time limit.
- `on_non_convergence="retry_with_smaller_dt"` requires an explicit
  `retry_timestep_scale` in the public authoring contract. The retry attempt
  re-runs the same settle step from the step input magnetization with a smaller
  resolved fixed timestep. If the original step defines `timestep_s`, the retry
  scale is applied to that value; otherwise it is applied to the backend/default
  resolved timestep. `retry_max_attempts` bounds the retry count and defaults
  to one attempt when omitted.
- The runtime settle trace records the actually executed algorithm, status,
  fallback reason, retry attempt, resolved timestep, torque, and total energy
  for audit and Control Room inspection.
- Stage-level preparation and saturation-probe settles are recorded in the
  same settle trace with `protocol_role="preparation"` or
  `protocol_role="saturation_probe"` and without a measured sweep `point_id`.
  This preserves pre-sweep provenance without shifting `hysteresis_points.json`
  point identifiers or the `/steps/{point_id}` resource contract.

### 3.4 Saturation Preparation Status
- A `positive_saturation` or `negative_saturation` initial protocol applies a
  preparation field before the measured sweep.
- Applying a preparation field is not equivalent to proving saturation. When no
  `SaturationProbe` is configured, runtime metrics report
  `preparation_from_schedule_unverified` for a preparation field inferred from
  the requested sweep range.
- When `SaturationProbe` is configured, runtime executes probe points up to
  `max_field_mT`, records them in `hysteresis_saturation.json`, and classifies
  the start as `saturated`, `probably_saturated`, or `capped_by_limit` using
  the last-point susceptibility, transverse magnetization, and
  distance-to-saturation checks.
- `SaturationProbe.on_failure` controls what happens when the probe cannot
  verify at least `probably_saturated` before the field limit. The default is
  `continue_with_warning` for backward compatibility: the main sweep continues,
  but metrics and saturation resources expose the limited interpretation.
  `stop_stage` records the saturation artifact and terminates the hysteresis
  stage before writing ordinary major-loop points, preventing a capped
  preparation field from being presented as a valid measured loop.
- The reported saturation estimates are named `H_sat+` and `H_sat-` for
  positive and negative preparation directions. They are only available when
  probe evidence exists; a preparation field inferred from a schedule is
  reported as unverified and must not be relabeled as `H_sat`.
- The saturation artifact is exposed through
  `/v2/sessions/current/analysis/hysteresis/{stage_id}/saturation` and includes
  probe points, thresholds, status, and decision reason.
- The metrics artifact exposes the applied preparation field as
  `saturation_preparation_field_mT` when such a field was used.
- `as_authored` and `zero_field_relaxed` runs report saturation status
  `not_requested`.
- A checkpoint-started hysteresis run is requested as
  `initial_protocol="checkpoint"` plus a non-empty `initial_state_ref` that
  identifies the field-state artifact or hysteresis magnetization snapshot to
  load. The reference is part of the public experiment intent and must survive
  Python DSL, ProblemIR, UI authoring, and provenance round trips.

### 3.5 Magnetization Snapshot Storage
- `magnetization="every_step"` stores a full vector magnetization snapshot for
  every hysteresis field point.
- `magnetization="every_n"` stores a full vector magnetization snapshot when
  `point_index % every_n == 0`.
- `magnetization="key_events"` stores full vector magnetization snapshots only
  at scientifically relevant points: zero-field crossings, field turning
  points, large changes in $m_{\parallel}$ above `key_event_threshold_dm`, and
  points whose settle trace reports a non-converged warning or failed status.
- Stored snapshots are immutable artifacts referenced from the scalar
  hysteresis history by `snapshot_id`; visualization consumers must load the
  corresponding vector magnetization from that snapshot instead of inferring it
  from averaged loop data.
- Snapshot containers must preserve the averaging provenance used for
  `m_avg`, `m_parallel`, `m_oop`, and `m_ip`. When the reported
  `magnetization_average_weighting` is not `uniform_sample_average`, the
  container must include the per-sample averaging weights or an equivalent
  reproducible weighting reference. A verifier must not compare weighted FEM or
  multi-material FDM loop points against the unweighted full-snapshot mean,
  because `scope=full` may include airbox or zero-weight samples.
- Production storage for full hysteresis field playback is a data container,
  not a large JSON array. The preferred native container for per-point sampled
  magnetization is Zarr; HDF5 is the portable/export container. Small JSON
  artifacts may remain as manifests, point tables, metrics, and compatibility
  metadata, but full `m` playback frames should be referenced from the
  container by `snapshot_id`, point id, branch id, quantity id, mesh identity,
  and field revision.
- The playback container must record the resolved magnetization snapshot
  policy as `magnetization_storage_policy` in both `hysteresis.zarr/.zattrs`
  and `hysteresis.zarr/fields/m/.zattrs`. This policy is the provenance for
  whether the container represents `every_step`, `every_n`/`selected`, or
  `key_events` capture and must match the stage's resolved storage intent.
- Optional auxiliary field snapshots such as `H_demag` and `H_eff` are useful
  for debugging, diagnostics, and publication figures, but they are not part of
  the mandatory baseline hysteresis workflow and must not be treated as an MVP
  or production-readiness gate for magnetization playback. They must be
  controlled by an explicit auxiliary-field storage policy, disabled by default,
  because they can require extra backend recomputation or GPU/FEM host
  synchronization. The baseline "mumax-style playback" requirement is full `m`
  for every requested field point when `magnetization="every_step"`.

### 3.6 Minor Loop Execution Status
- The current runtime artifact policy `derived_from_major_loop_window` means
  that the reported minor-loop resource is derived from an already executed
  major-loop window between the configured reversal and return fields.
- This policy is useful for UI/API contract validation and branch-aware
  analysis plumbing, but it is not a history-dependent minor-loop fork.
- The runner now supports the first history-dependent execution policy:
  `branch_only`. If the configured reversal field is an already executed
  parent major-loop field, the branch forks from that parent magnetization. If
  the configured reversal field is off-grid, the runtime selects the nearest
  executed parent major-loop state as the physical initial state, executes an
  additional settle point at the exact configured reversal field, then forks
  the return branch from that computed reversal magnetization. The artifact
  must report the configured reversal field, not the nearest parent field, and
  must record both the parent point reference and the reversal settle trace.
  This avoids presenting an interpolated or snapped state as a measured minor
  loop branch.
- The public contract uses `minor_loop_id`, `reversal_field`, `return_field`,
  and `parent_branch_id` to keep a minor-loop branch distinct from the major
  loop and from derived chart windows.
- `branch_only` and `resume_parent` are intentionally non-mutating: after the
  minor-loop branch is recorded, the parent/major-loop state remains the final
  stage state. `resume_parent` records the requested continuation provenance
  explicitly for consumers that need to distinguish branch-only analysis from
  parent-resume intent.
- `replace_parent` is an explicit advanced continuation policy. It updates the
  runtime's working parent state at the minor-loop return field, so subsequent
  minor loops in the same stage can fork from the returned branch state instead
  of the originally executed major-loop state. It does not rewrite already
  published `hysteresis_points.json` major-loop points; consumers must treat
  the replacement as minor-loop continuation provenance recorded in
  `hysteresis_minor_loops.json`.
- Minor loops may include `intermediate_fields_mT` to execute additional
  history-dependent field points between the reversal field and return field.
  The runtime advances through each intermediate point in order from the
  previous computed magnetization; it does not interpolate magnetization or snap
  reported fields to major-loop points. `return_point_id` identifies the final
  point in the minor-loop artifact.
- Interpolated reversal states and richer labeled/segmented minor-loop schedule
  metadata remain deferred.
- Consumers must not interpret `derived_from_major_loop_window` as evidence
  that such a branch was executed.

### 3.7 Magnetization Average Weighting Status
- The physical target for hysteresis observables is the moment-weighted average
  $\langle\mathbf{m}\rangle = \int M_s \mathbf{m} dV / \int M_s dV$.
- The runtime reports `magnetization_average_weighting` in
  `hysteresis_metrics.json`, the v2 metrics resource, and stored snapshot
  container metadata.
- FDM hysteresis metrics use `moment_weighted_fdm_ms_volume` when the resolved
  plan has usable per-cell weights: $M_s$ from `ms_field` or uniform material
  $M_s$, active-mask exclusion, and boundary volume fraction where available.
  If those arrays are missing or inconsistent, the runtime falls back to
  `uniform_sample_average`.
- FEM hysteresis metrics use `moment_weighted_fem_p1_lumped_ms_volume` for the
  current P1 magnetization field (`fem_accumulate_cell_nodal_moment_weights`):
  each magnetic tetrahedron (`Tet4`) contributes $M_s V_e / 4$ to its four
  nodes and each magnetic hexahedron (`Hex8`) contributes exact $2\times2\times2$
  Gauss-Legendre lumped nodal moment weights, with marker-0 air elements
  skipped. If node, element, or coefficient arrays are inconsistent, the
  runtime falls back to `uniform_sample_average`.
- `uniform_sample_average` remains scientifically valid only for uniform-
  material, uniform-sampling cases where all active samples represent the same
  magnetic moment. Consumers must inspect the reported weighting before using
  coercivity, remanence, or loop-area metrics for multi-material comparisons.
- Stored Zarr playback for weighted averages records the one-dimensional
  `average_weights` array alongside `fields/m`. The array length matches the
  `spatial_sample` axis, zero weights exclude airbox or inactive samples, and
  the weighted point average is
  `sum_i average_weights[i] * m_i / sum_i average_weights[i]`.

### 3.8 Physics-Based Auto Field Bounds and Step (`auto_field_schedule`)

When a user requests `field_min_mT="auto"`, `field_max_mT="auto"`,
`field_step_mT="auto"`, or an explicit `AutoFieldSchedule`, Fullmag determines
the hysteresis field window and step size in two auditable layers while
preserving `"auto"` in `ProblemIR` and recording every resolved value and
physical contribution in provenance (`auto_field_resolution`).

#### Layer A — Deterministic Analytical Physics Estimator (`estimate_hysteresis_auto_field`)
From canonical `ProblemIR` inputs (magnetic geometries, periodic boundary
conditions, active materials, `energy_terms`, `couplings`,
`interfacial_anisotropies`, `exchange_bias_interfaces`, field axis
$\mathbf{u}_H$, and explicit `bias_field_mT`), the planner computes:

**1. Demagnetizing tensor $\mathbf{N} = \operatorname{diag}(N_x, N_y, N_z)$:**
When `EnergyTermIR::Demag` is enabled, each magnetic body's bounding box
$(L_x, L_y, L_z)$ is evaluated with Aharoni's closed-form rectangular-prism
demagnetizing factor (Ref. 6), with exact spherical limit
$N = (1/3, 1/3, 1/3)$ for spheres and exact infinite-axis limits ($N_k = 0$)
for periodic axes under non-open demag boundaries:

```{math}
:label: hysteresis-aharoni-demag
\pi N_z(a, b, c) = \frac{b^2 - c^2}{2bc}\ln\!\left(\frac{r - a}{r + a}\right)
+ \frac{a^2 - c^2}{2ac}\ln\!\left(\frac{r - b}{r + b}\right)
+ \frac{b}{2c}\ln\!\left(\frac{d_{ab} + a}{d_{ab} - a}\right)
+ \frac{a}{2c}\ln\!\left(\frac{d_{ab} + b}{d_{ab} - b}\right)
+ \frac{c}{2a}\ln\!\left(\frac{d_{bc} - b}{d_{bc} + b}\right)
+ \frac{c}{2b}\ln\!\left(\frac{d_{ac} - a}{d_{ac} + a}\right)
+ 2\arctan\!\left(\frac{ab}{cr}\right)
+ \frac{a^3 + b^3 - 2c^3}{3abc}
+ \frac{a^2 + b^2 - 2c^2}{3abc}\,r
+ \frac{c}{ab}(d_{ac} + d_{bc})
- \frac{d_{ab}^3 + d_{bc}^3 + d_{ac}^3}{3abc}
```

with $r = \sqrt{a^2 + b^2 + c^2}$, $d_{ij} = \sqrt{i^2 + j^2}$, and cyclic
permutations $N_x(a, b, c) = N_z(b, c, a)$, $N_y(a, b, c) = N_z(c, a, b)$.

**2. Coupled macrospin anisotropy–demagnetization stiffness tensor $\mathbf{Q}$:**
For each active magnetic material with $M_s > 0$, uniaxial anisotropy
$K_{u,\text{eff}} = K_{u1} + \sum K_s / t$ along unit axis $\hat{\mathbf{u}}_K$,
and demagnetizing tensor $\mathbf{N}$ ($\mathbf{0}$ when demag is disabled):

```{math}
:label: hysteresis-macrospin-stiffness
\mathbf{Q} = M_s \mathbf{N} - \frac{2 K_{u,\text{eff}}}{\mu_0 M_s}\,\hat{\mathbf{u}}_K \hat{\mathbf{u}}_K^\top
```

With ordered eigenvalues $\lambda_{\min} \le \lambda_{\text{mid}} \le \lambda_{\max}$
and easy eigenvector $\mathbf{e}_1$ corresponding to $\lambda_{\min}$, the
macrospin switching/saturation scale along $\mathbf{u}_H$ is:

```{math}
:label: hysteresis-macrospin-field
H_{\text{macro}}(\mathbf{u}_H) = \max\!\Big(\max(0, \mathbf{u}_H^\top \mathbf{Q}\mathbf{u}_H - \lambda_{\min}),\; (\mathbf{u}_H \cdot \mathbf{e}_1)^2 (\lambda_{\text{mid}} - \lambda_{\min})\Big) + \frac{4|K_{u2}| + 2|K_{c1}| + |K_{c2}|}{\mu_0 M_s}
```

**3. Multi-domain / flux-closure demagnetizing scale:**
With exchange length $l_{\text{ex}} = \sqrt{2 A_{\text{ex}} / (\mu_0 M_s^2)}$
and regime weight
$\sigma_{\text{vortex}} = \operatorname{clamp}\big((L_{\max}/l_{\text{ex}} - 5) / 15,\; 0,\; 1\big)$,
the non-uniform flux-closure / vortex annihilation scale along
$N_{\parallel} = \mathbf{u}_H^\top \mathbf{N}\mathbf{u}_H$ is:

```{math}
:label: hysteresis-closure-field
H_{\text{closure}}(\mathbf{u}_H) = \sigma_{\text{vortex}}\, M_s \min\!\big(1,\; 1.8\,N_{\parallel}(1 - N_{\parallel})^2 + N_{\parallel}^2\big)
```

**4. DMI, interlayer RKKY, and exchange-bias contributions:**
- $H_D = D_{\max}^2 / (2 \mu_0 M_s A_{\text{ex}})$ (when $A_{\text{ex}} > 0$),
- $H_{\text{RKKY}} = 2 |J_{\text{RKKY}}| / (\mu_0 M_{s,\min} t_{\min})$,
- $H_{\text{eb}} = |J_{\text{eb}}| / (\mu_0 M_{s,\min} t_{\min})$.

**5. Characteristic field, bias centering, and nice-step discretization:**
Per magnetic material,
$H_{\text{char},k} = \max(H_{\text{macro},k}, H_{\text{closure},k}) + H_{D,k} + H_{\text{RKKY},k} + H_{\text{eb},k}$.
Across all active magnetic materials, $H_{\text{est}} = \max_k H_{\text{char},k}$
(with an explicit $10\text{ mT}$ fallback floor when all physical anisotropy,
demag, and coupling terms vanish) and $H_{\text{soft}} = \min_k H_{\text{char},k}$.
With safety multiplier $c_{\text{margin}} \ge 1$ and constant bias projection
$b_{\parallel} = \mu_0 \mathbf{H}_{\text{bias}} \cdot \mathbf{u}_H$ in mT:

```{math}
:label: hysteresis-auto-bounds
H_{\text{span,mT}} = \operatorname{nice\_ceil}\!\big(c_{\text{margin}} \cdot 10^3 \mu_0 H_{\text{est}}\big), \qquad
[h_{\min}, h_{\max}] = [-b_{\parallel} - H_{\text{span,mT}},\; -b_{\parallel} + H_{\text{span,mT}}]
```

The coarse step $\Delta H_{\text{coarse}}$ snaps
$(h_{\max} - h_{\min}) / (N_{\text{branch}} - 1)$ onto clean decimal
increments $\{1, 2, 2.5, 5\} \times 10^k\text{ mT}$. When
`enable_adaptive_refinement=true` and no explicit `adaptive_refinement` is
authored, the runner synthesizes an `AdaptiveRefinementIR` whose minimum step
$\Delta H_{\text{min}}$ is bounded by both `adaptive_min_step_ratio * ΔH_coarse`
and the softest magnetic layer scale $H_{\text{soft}}$ so narrow free-layer
switches inside multi-layer stacks are not stepped over.

#### Layer B — Runtime Saturation Bracketing (`resolve_hysteresis_auto_field_runtime`)
When `auto_field_schedule.mode == "physics_and_probe"` and at least one bound
(`auto_min` or `auto_max`) is automatic, the runner verifies the Layer-A seed
$H_{\text{est}}$ directly on the persistent `HysteresisBackendSession` (zero
backend rebuilds):
- Starting at $h = -b_{\parallel} + s \cdot H_{\text{est}}$ ($s \in \{+1, -1\}$),
  the probe evaluates saturation criteria ($1 - |m_{\parallel}|$, $m_{\perp}$,
  and differential susceptibility $|\Delta m_{\parallel}/\Delta h|$).
- If the sample is not yet saturated, the trial amplitude doubles geometrically
  ($2 H_{\text{est}}, 4 H_{\text{est}}, \dots$, up to 6 expansions or
  `max_probe_field_mT`) until saturation is confirmed or capped.
- In single-domain regimes ($\sigma_{\text{vortex}} < 0.25$) where the initial
  trial is already deeply saturated, a single half-field check ($0.5 H_{\text{est}}$)
  trims excessive high-field tails; in multi-domain/vortex regimes
  ($\sigma_{\text{vortex}} \ge 0.25$) downward trimming is suppressed so a
  uniform initial state cannot under-estimate the vortex annihilation field.
- For symmetric loops ($|b_{\parallel}| \le 10^{-9}$ and no exchange bias),
  one direction verifies both $\pm H_{\text{span}}$; asymmetric biased loops
  probe both polarities when both `auto_min` and `auto_max` are requested.
- When `angular_family` is present, `angular_policy="per_variant"` (default)
  resolves each orientation variant's own bounds and step along $\mathbf{u}_{H,v}$,
  whereas `angular_policy="shared_envelope"` takes the union envelope across
  all variants.

## 4. API, IR, and Planner Impact

(python-api)=
### 4.1 Python API Surface
`study.stages.add_hysteresis_sweep(...)` builds one `fm.Hysteresis` stage and
takes the same keywords. The example below lowers cleanly through
`fullmag.runtime.loader.load_problem_from_script(...)` and was executed
end-to-end on `NVIDIA GeForce RTX 4080 SUPER` (FDM GPU FP64, commit
`cd615260c06721e63293da2b877113efdbffcfc1`): `study.b_ext(0.0, -0.1, 1e-9)`
applies to Stage 1 (`add_relax`) and Stage 4 (`add_run`), is ignored by both
hysteresis stages, Stage 2 carries `bias_field_mT=[0.0, 0.0, 1e-06]`, and
Stage 3 sweeps the pure field $h_i \mathbf{u}_H$ with zero bias.

```python
# %%
import fullmag as fm

study = fm.study("hysteresis_bias")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(32e-9, 32e-9, 4e-9), center=(0.0, 0.0, 0.0))
study.cell(4e-9, 4e-9, 4e-9)

# %%
film = study.geometry(fm.Box(size=(32e-9, 32e-9, 4e-9), name="film"), name="film")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.02
film.m = fm.init.UniformMagnetization((0.0, -1.0, 0.0))
study.exchange()
study.demag()

# %%
# Initial field applies to relax and downstream run stages, NOT to hysteresis sweeps.
study.b_ext(0.0, -0.1, 1e-9)
study.stages.add_relax(algorithm="projected_gradient_bb", max_steps=100, tolA=1.0)

# One minimize() per field point; torque_tolerance is in A/m (1 A/m ~= 1.26 uT).
minimize = fm.SettlePipeline([
    fm.MinimizeStep(
        method="projected_gradient_bb",
        torque_tolerance=1.0,
        max_steps=300,
        on_non_convergence="continue_with_warning",
    ),
])

# %%
# Stage 2: mumax-style loop B_ext = vector(0, B, 1e-9): sweep B_y, constant B_z = +1 nT.
study.stages.add_hysteresis_sweep(
    field_values_mT=[-80.0, 0.0, 80.0],
    direction=(0.0, 1.0, 0.0),
    bias_field_mT=(0.0, 0.0, 1e-6),
    initial_protocol="as_authored",
    settle_pipeline=minimize,
    storage=fm.HysteresisStorage(magnetization="every_step", scalar_history=True),
)

# %%
# Stage 3: pure sweep along y (prior b_ext is ignored; no bias_field_mT authored).
study.stages.add_hysteresis_sweep(
    field_values_mT=[80.0, -80.0],
    direction=(0.0, 1.0, 0.0),
    initial_protocol="as_authored",
    settle_pipeline=minimize,
)

# %%
# Stage 4: downstream time evolution still receives original study.b_ext(0.0, -0.1, 1e-9).
study.solver(fix_dt=1e-13)
study.stages.add_run(until=5e-13)
```

Each such call is one stage. A script with a relaxation, three sweeps and a
time run has five stages; the number of points and the settle steps of each
sweep are independent.

All public parameters of `fm.Hysteresis` are listed below. Fields named
`*_mT` are $\mu_0 H$ in millitesla (section 2.2). The ProblemIR column is the
key in the serialized `study` object (`"kind": "hysteresis"`); optional keys
are omitted when they keep their default.

| Python | type | default | SI unit | validation | meaning | backend_support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `Hysteresis.outputs` | `Sequence[TimeOutputSpec]` | required; add_hysteresis_sweep passes the study outputs | $1$ | output specs | scalar and field outputs of the stage | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.sampling.outputs` |
| `Hysteresis.field_min_mT` | `Optional[float or Literal["auto"]]` | None | $\text{mT}$ ($\mu_0 H$) | finite float or "auto" | lower end of the uniform sweep range, or "auto" to estimate from model physics | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.field_min_mT` |
| `Hysteresis.field_max_mT` | `Optional[float or Literal["auto"]]` | None | $\text{mT}$ ($\mu_0 H$) | finite float or "auto" | upper end of the uniform sweep range, or "auto" to estimate from model physics | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.field_max_mT` |
| `Hysteresis.field_step_mT` | `Optional[float or Literal["auto"]]` | None | $\text{mT}$ ($\mu_0 H$) | finite non-zero float or "auto" | step of the uniform sweep range, or "auto" to derive from resolved span and physics | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.field_step_mT` |
| `Hysteresis.auto_field_schedule` | `Optional[AutoFieldSchedule]` | None | $1$ (limits in $\text{mT}$) | mode in physics_and_probe, physics_only; margin_factor >= 1; 3 <= target_points_per_branch <= 500; 0 < adaptive_min_step_ratio < 1; angular_policy in per_variant, shared_envelope | explicit configuration for physics-based automatic bounds, runtime saturation bracketing, and coarse/adaptive stepping | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.auto_field_schedule` |
| `Hysteresis.field_values_mT` | `Optional[Sequence[float]]` | None | $\text{mT}$ ($\mu_0 H$) | non-empty, finite values | explicit swept amplitudes $\mu_0 h_i$ in sweep order | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.field_values_mT` |
| `Hysteresis.direction` | `Optional[tuple[float, float, float]]` | None | $1$ | 3 finite values, non-zero norm; normalized by the runner | global direction of $\mathbf{u}_H$ when no orientation is set; default $+z$ | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.direction` |
| `Hysteresis.orientation` | `Optional[FieldOrientation]` | None | $1$ (angles in $\text{deg}$) | supported preset name, finite sample angles, or global vector | field orientation that resolves $\mathbf{u}_H$; takes precedence over direction | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.orientation` |
| `Hysteresis.measurement_axis` | `str or MeasurementAxis` | field_axis | $1$ | field_axis, sample_normal, easy_axis, or MeasurementAxis.custom(vector) | projection axis $\hat{\mathbf{u}}_{\text{meas}}$ of the reported loop | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.measurement_axis` |
| `Hysteresis.angular_family` | `Optional[HysteresisAngularFamily]` | None | $1$ | HysteresisAngularFamily instance; compatible with fixed laboratory-frame bias_field_mT | family of orientation variants swept in the stage | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.angular_family` |
| `Hysteresis.initial_protocol` | `str` | positive_saturation | $1$ | as_authored, zero_field_relaxed, positive_saturation, negative_saturation, checkpoint | preparation of the initial state before the sweep | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.initial_protocol` |
| `Hysteresis.initial_state_ref` | `Optional[str]` | None | $1$ | non-empty when initial_protocol is checkpoint | field-state artifact or hysteresis snapshot loaded as the initial state | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.initial_state_ref` |
| `Hysteresis.saturation` | `Optional[SaturationProbe]` | None | $\text{mT}$ ($\mu_0 H$) | SaturationProbe instance | auto-saturation probe run before the sweep | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.saturation` |
| `Hysteresis.branch_mode` | `str` | major_loop | $1$ | major_loop, major_with_minor_loops, virgin_curve, virgin_then_major_loop | branch structure of the sweep | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.branch_mode` |
| `Hysteresis.settle_pipeline` | `Optional[SettlePipeline or SettleTree]` | None | $1$ (time limits in $\text{s}$) | SettlePipeline or SettleTree with valid settle steps | settle algorithms run at every field point | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.settle_pipeline` |
| `Hysteresis.storage` | `Optional[HysteresisStorage]` | None | $1$ | magnetization in none, selected, every_n, every_step, key_events | snapshot and scalar-history storage policy | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.storage` |
| `Hysteresis.field_schedule` | `Optional[PiecewiseFieldSchedule]` | None | $\text{mT}$ ($\mu_0 H$) | non-empty segments; finite start, stop; positive step | piecewise field schedule | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.field_schedule` |
| `Hysteresis.schedule_refinements` | `Optional[Sequence[FieldWindow]]` | None | $\text{mT}$ ($\mu_0 H$) | dense windows normalized by _normalize_dense_windows | denser field windows inside the schedule | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.schedule_refinements` |
| `Hysteresis.adaptive_refinement` | `Optional[AdaptiveRefinement]` | None | $1$ | AdaptiveRefinement instance | runtime insertion of extra points near large changes of $m_{\parallel}$ | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.adaptive_refinement` |
| `Hysteresis.minor_loops` | `Optional[Sequence[MinorLoop]]` | None | $\text{mT}$ ($\mu_0 H$) | MinorLoop instances | history-dependent minor loops of the stage | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.minor_loops` |
| `Hysteresis.record_electrical` | `bool` | False | $1$ | bool | record electrical channels of the MTJ stack | MTJ electrical hysteresis lanes only | `study.record_electrical` |
| `Hysteresis.per_layer_magnetization` | `bool` | False | $1$ | bool | record per-layer magnetization averages | MTJ electrical hysteresis lanes only | `study.per_layer_magnetization` |
| `Hysteresis.dc_bias_current` | `float` | 0.0 | $\text{A}$ | finite | DC bias current during the settle | MTJ electrical hysteresis lanes only | `study.dc_bias_current` |
| `Hysteresis.circuit_id` | `Optional[str]` | None | $1$ | non-empty | external circuit used for electrical channels | MTJ electrical hysteresis lanes only | `study.circuit_id` |
| `Hysteresis.bias_field_mT` | `Optional[tuple[float, float, float]]` | None | $\text{mT}$ ($\mu_0 H$) | exactly 3 finite values; fixed laboratory-frame vector compatible with angular_family | constant bias $\mu_0 \mathbf{H}_{\text{bias}}$ added at every point | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.bias_field_mT` |
| `Hysteresis.dynamics` | `Optional[MagneticDynamics]` | None | $1$ (timestep in $\text{s}$) | LLG dynamics only (LLB rejected) | inherited stage solver defaults (timestep, integrator, $\gamma$) for LLG settle steps | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.dynamics` |

(problem-ir)=
### 4.2 ProblemIR Representation
`StudyIR` is extended to support `Hysteresis` containing a `field_schedule`, `settle_pipeline`, and `storage_policy`.
Adaptive refinement is represented as an explicit policy. Refined points affect
global hysteresis metrics only when `include_in_metrics=true`; the default is
`false`, so reproducible metrics remain tied to the requested field schedule
unless the user explicitly opts into refinement-aware metrics.
Runtime adaptive refinement honors `max_passes` as a bounded iterative
scheduler: each pass proposes at most `max_insertions_per_pass` candidates from
the current sweep order, including adaptive points inserted by earlier passes.

Serialized `study` of a two-point sweep with a bias (the output of
`Hysteresis.to_ir()`):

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
  "field_values_mT": [-99.0, -98.0],
  "direction": [0.0, 1.0, 0.0],
  "settle_pipeline": {
    "kind": "sequence",
    "steps": [{"kind": "relax", "method": "projected_gradient_bb", "alpha": 1.0,
               "torque_tolerance": 0.7957747154594766, "max_steps": 10000,
               "on_non_convergence": "stop_stage"}]
  },
  "bias_field_mT": [0.0, 0.0, 1e-06]
}
```

### 4.3 Planner and Capability-Matrix Impact
The planner expands the piecewise segments and refinements into a sequence of concrete `HysteresisPointIR` steps before execution.
Runtime adaptive-refinement points remain separate from `hysteresis_points.json`
and are reported through `hysteresis_adaptive_refinement.json`, even when they
are included in the final metrics calculation.

(round-trip-and-failure-semantics)=
### 4.4 Round Trip and Failure Semantics
- Round trip: `Hysteresis.to_ir()` writes the authored keys. `bias_field_mT`
  and `dynamics` are written only when set, so documents without them remain
  byte-compatible. The canonical script export (`_render_hysteresis_payload_args`
  and `stages.py` solver/field transition emission) and scene import
  (`_build_hysteresis_kwargs`) preserve `bias_field_mT`, stage `study.solver(...)`
  dynamics, and surrounding `study.b_ext(...)` state across round trips.
- Requested intent: the `study` object keeps the authored fields in mT
  ($\mu_0 H$) together with `field_unit_provenance`. The runner converts them
  to A/m (`field_mT_to_h_apm`) only when it applies a field.
- Resolved execution: every point record reports the applied vector
  $\mathbf{H}_{\text{ext}, i}$ in A/m, bias included, and the field coordinate
  $h_i$. `hysteresis_metrics.json` records `bias_field_mT` and
  `bias_field_source` (`"explicit_bias_field_mT"` when authored, omitted
  otherwise). The engine chosen by the FDM or FEM dispatcher, persistent
  session counters (`create_count`, `reuse_count`, `magnetization_upload_count`),
  any recorded fallback, and the FEM crossover decision are attached to the
  provenance of each settle run.
- Validation errors: `fm.Hysteresis` raises `ValueError` before lowering, for
  example when `bias_field_mT` does not have exactly 3 finite values or when
  LLB dynamics are passed. `validate_study_contracts` rejects the same cases in
  `ProblemIR` with messages such as
  `study.stages[].hysteresis.bias_field_mT must contain finite values`.
- Unsupported combinations: `initial_protocol="checkpoint"` without
  `initial_state_ref`; a zero `field_step_mT`; a zero `direction`;
  `DynamicsIR::Llb` on `StudyIR::Hysteresis`; `fem.gpu_bb_preconditioner` on a
  hysteresis stage that has no `projected_gradient_bb` step; and a non-zero
  `dc_bias_current` with a direct minimizer on the MTJ multilayer lane (runtime
  error). A uniform `b_ext` authored earlier in the script is not an error: it
  applies to stages before and after the hysteresis stage and is silently
  ignored during the sweep itself.

(implementation-mapping)=
### 4.5 Implementation Mapping and Backend Support
The runner computes the field of every point with `hysteresis_applied_field`
from $h_i$, $\mathbf{u}_H$ (`hysteresis_field_axis`), and the resolved explicit
bias (`resolve_hysteresis_bias`). The same helper serves the preparation
settle, the saturation probe, the main sweep, angular-family variants, adaptive
refinement, and minor loops. `execute_settle_step_at_field` then overwrites the
uniform `external_field` of the FDM, FDM multilayer, or FEM plan with
$\mathbf{H}_{\text{ext}, i}$ while preserving the authored script's `b_ext` for
subsequent stages.

| Lane | Field injection, persistent session reuse, and engine | Bias & reuse verification status |
|---|---|---|
| FDM CPU | `BackendPlanIR::Fdm` or `FdmMultilayer`; bounded 32 MiB Newell kernel cache (`PeriodicNewellKernelCacheKey::with_layout`) shared across open-BC and periodic workspaces | runtime-verified: unit + MTJ + E2E (`case3_fdm_cpu_angular_bias.py`, `angular_family` + explicit global bias, prior `b_ext` ignored) |
| FDM GPU | `PersistentCudaFdmSession` (single-grid, including static `field_drives`) & `PersistentCudaMultilayerSession` (multilayer LLG & PG-BB); in-place field & uniform/per-layer damping updates (`fullmag_fdm_backend_set_uniform_damping_v1`, `fullmag_fdm_backend_set_multilayer_layer_damping_v1`) | runtime-verified on `NVIDIA GeForce RTX 4080 SUPER`: FP32 & FP64 E2E (`create_count=1`, `fallback_count=0`, `step_device_allocation_count=0`), multi-damping & multilayer parity `< 1e-10` |
| FEM CPU | `PersistentNativeFemSession` retaining MFEM meshes, operators, and hypre AMG preconditioners; in-place uniform damping update (`fullmag_fem_backend_set_uniform_damping_v1`) | runtime-verified: unit parity (`create_count=1`) + E2E (`case5_fem_cpu_bias.py`, `builds=1`, `reuses=128`, Poisson-Robin demag + explicit bias) |
| FEM GPU | `PersistentNativeFemSession` retaining GPU MFEM/cuDSS/hypre state, dormant `gpu_bb_preconditioner` across fallback LLG/dynamics steps, and conditional device `materials.alpha` sync | runtime-verified on `NVIDIA GeForce RTX 4080 SUPER`: unit parity + preconditioner/multi-damping reuse (`create_count=1`) + E2E (`case4_fem_gpu_precond_bias.py`, `fallback_count=0`, `hot_loop_compute_h2d_bytes=0`, `hot_loop_compute_d2h_bytes=0`) |

(validation)=
## 5. Validation Strategy

### 5.1 Analytical Checks
- Stoner-Wohlfarth coherent rotation loops for various angles $\theta$. The
  fast FDM macrospin regression uses a near-easy-axis variant at
  $\theta=30^\circ$ rather than the exactly collinear $\theta=0^\circ$ case,
  because ideal easy-axis switching is a torque-free saddle in deterministic
  local minimization and needs an explicit perturbation/noise policy (documented in
  [0935-hysteresis-supervisor-and-nucleation-control.md](0935-hysteresis-supervisor-and-nucleation-control.md)). The fast
  artifact validator also rejects gross violations of the analytical
  Stoner-Wohlfarth astroid coercivity ratio between the $\theta=30^\circ$ and
  $\theta=45^\circ$ variants. The same validator exposes an explicit
  publication astroid-ratio gate via `--require-publication-astroid-ratio`
  and `--astroid-ratio-abs-tolerance`; this gate is separate from the default
  coarse smoke contract and is intended for denser publication sweeps.
- Thin-film demagnetizing contrast for OOP versus in-plane applied fields. The
  fast FDM CPU regression uses a tiny strip with demag enabled and verifies that
  the in-plane high-field projection remains much larger than the OOP
  high-field projection while both branches show a measurable hysteresis
  response.
- Projection-axis regression: an in-plane applied field with
  `measurement_axis="sample_normal"` must not report the in-plane component as
  $m_{\parallel}$.
- Runtime artifact projection benchmark: the small FEM waveguide projection
  smoke computes `ip_x`, `oop`, and `custom_theta45_phi30` angular-family
  variants and verifies that each stored point satisfies
  `m_parallel = <m> . u_meas`, `m_oop = <m> . n_sample`, and
  `m_ip = |<m> - m_oop n_sample|`.
- The publication-suite manifest validator requires the fast FDM macrospin
  Stoner-Wohlfarth trend, the FDM thin-film OOP/IP demag contrast fixture, and
  the projection/custom-angle benchmark to be present, reproducibly described,
  and individually valid before the suite is accepted. Case-level
  `validator_args` are part of that reproducibility contract: a suite manifest
  can require stricter validator modes such as the macrospin
  `--require-publication-astroid-ratio` gate instead of relying on the default
  coarse smoke behavior.
- Playback artifact validation must verify `m_avg` directly from stored `m`
  snapshots. For `uniform_sample_average`, the verifier uses the unweighted
  mean. For weighted FDM/FEM cases, the verifier uses the stored
  `average_weights` array and must fail if the weights are missing or
  inconsistent with the snapshot sample axis.

### 5.2 Cross-Backend Checks

For single-grid FDM, compare two materials with different damping at the same
`RelaxStep(alpha=1)` and fixed step size. The final vectors must agree. Change
the step damping alone and check that the transient changes. See
`fdm_settle_uses_step_damping_instead_of_material_damping`.

- Matching coercivity and remanence between FDM and FEM solver references.

### 5.3 Bias-Field, Session-Reuse, and End-to-End Runtime Evidence
All tests below were executed on 2026-12-18 against commit
`cd615260c06721e63293da2b877113efdbffcfc1` inside the managed Docker Compose
worktree group (`NVIDIA GeForce RTX 4080 SUPER`, CUDA 12.6, driver `617.42`):

- **Python authoring, round-trip, and schema contracts:**
  - `packages/fullmag-py/tests/test_hysteresis_bias_field.py`
    (`HysteresisBiasFieldTests`, 11/11 passed): explicit `bias_field_mT` IR
    round trip, finiteness checks, `angular_family` compatibility, canonical
    script rewrite preserving `b_ext` and `study.solver(...)`, silent prior
    `b_ext` ignore during sweeps, `add_hysteresis_branch` field replacement &
    restoration, and `study.solver(...)` inheritance/reset.
  - `packages/fullmag-py/tests/test_fem_gpu_bb_preconditioner.py` (18/18
    passed): `fem.gpu_bb_preconditioner` accepted for PG-BB hysteresis (both
    stage IR and nonexecuted `flat_workspace` carrier) and rejected for
    non-PG-BB hysteresis.
  - Full Python regression suite (`test_public_python_api_documentation.py`,
    `test_script_builder_roundtrip.py`,
    `test_stage_external_field_roundtrip.py`,
    `test_script_builder_domains_group2.py`): 127 passed, 80 subtests passed.
- **Rust IR, planner, engine, and 4-lane GPU/CPU runner verification:**
  - `crates/fullmag-ir/tests/ir_tests.rs` (23/23 hysteresis tests passed) and
    `crates/fullmag-ir/tests/gpu_bb_pipeline.rs` (2/2 shared fixture tests
    passed).
  - `crates/fullmag-engine` (`newell_kernel`, 11/11 passed): bounded 32 MiB
    Newell kernel cache reuse across open-BC 3D, open-BC single-layer, and
    periodic workspaces.
  - `crates/fullmag-runner` (`hysteresis::tests`, 84/84 passed;
    `direct_minimizer::tests`, 4/4 passed; `mtj_m1_2_b2_rh_hysteresis`, 2/2
    passed including strict CUDA/CPU parity):
    - `hysteresis_ignores_prior_b_ext_unless_explicit_bias_field_mT_is_authored`
      and `hysteresis_inherits_study_dynamics_timestep_and_gamma`.
    - `cuda_fdm_hysteresis_reuses_persistent_backend_with_exact_parity` and
      `cuda_fdm_hysteresis_multi_damping_pipeline_reuses_single_backend_with_parity`
      (`create_count=1`, `reuse_count=5`, `upload_count=1`, `upload_skipped=5`,
      exact parity `< 1e-11` across `Relax(alpha=1.0)` + `DynamicsSettle(0.05)`).
    - `cuda_fdm_multilayer_hysteresis_reuses_persistent_backend_with_exact_parity`
      (`create_count=1`, `reuse_count=5`, exact parity `< 1e-10` across PG-BB
      and LLG on a 2-layer stack with heterogeneous dampings).
    - `fem_cpu_hysteresis_reuses_persistent_backend_with_exact_parity`,
      `fem_gpu_hysteresis_reuses_persistent_backend_with_exact_parity`, and
      `fem_gpu_hysteresis_with_preconditioner_and_multi_damping_reuses_single_backend`
      (`create_count=1`, `reuse_count=5`, `upload_count=1`, `upload_skipped=5`
      with `gpu_bb_preconditioner="auto"` across PG-BB → LLG → DynamicsSettle).
- **End-to-end `fullmag-bin --headless` `.py` execution across all 4 lanes:**
  1. **FDM GPU FP32** (`precision="single"`, prior `b_ext` ignored, explicit
     `bias_field_mT=(0, 0, 1e-6)`, inherited `fix_dt=1e-13`): `create_count=1`,
     `reuse_count=7` (`reuse_wall_time_ns=76001`), `upload_count=1`,
     `fallback_count=0`.
  2. **FDM GPU FP64 4-stage pipeline** (`b_ext` → `add_relax` →
     `add_hysteresis_sweep(bias)` → `add_hysteresis_sweep()` → `add_run`):
     Stage 1 and Stage 4 retain `b_ext`, Stage 2 applies explicit bias
     (`create_count=1`, `reuse_count=2`), Stage 3 ignores prior `b_ext`.
  3. **FDM CPU FP64** (`angular_family` $[0^\circ, 45^\circ]$ + explicit
     global `bias_field_mT=(0, 0, 5.0)`, prior `b_ext` ignored).
  4. **FEM GPU FP64** (conformal Poisson-Robin airbox, cuDSS,
     `fem_bb_preconditioner="auto"`, PG-BB → LLG, explicit
     `bias_field_mT=(10, 0, 0)`, prior `b_ext` ignored): `fallback_count=0`,
     `hot_loop_compute_h2d_bytes=0`, `hot_loop_compute_d2h_bytes=0`.
  5. **FEM CPU FP64** (conformal Poisson-Robin airbox, explicit
     `bias_field_mT=(10, 0, 0)`, prior `b_ext` ignored): `builds=1`,
     `reuses=128`, `execution_engine="fem_cpu_native"`.

Full external MuMax3 cross-code benchmark comparison (e.g., matching coercivity
and switching thresholds at equal mesh/tolerances) remains part of the broader
publication validation suite in section 6.

### 5.4 Physics-Based Automatic Field Estimation & Layer-B Bracketing Evidence
All auto-field checks below were executed on 2026-12-19 inside the managed
Docker Compose worktree group (`NVIDIA GeForce RTX 4080 SUPER`, CUDA 12.6):

- **Layer-A analytical estimator (`crates/fullmag-plan/src/hysteresis_auto.rs`, 5/5 passed):**
  - Exact Aharoni (1998) prism demagnetizing limits (cube $1/3$, ultra-thin film
    $N_z \to 1$, long rod $N_x \to 0$) with $N_x + N_y + N_z = 1$.
  - Permalloy $500\times 500\times 10\text{ nm}$ ($M_s = 800\text{ kA/m}$,
    $A_{\text{ex}} = 13\text{ pJ/m}$) in-plane ($N = (0.030, 0.030, 0.941)$,
    `demag_flux_closure`, $\pm 75\text{ mT}$) vs. out-of-plane (`demag_shape`,
    $\pm 1250\text{ mT}$, $> 10\times$ IP).
  - Thin-film CoFeB/MgO PMA effective anisotropy cancellation
    $H_{k,\text{eff}} = 2 K_u / (\mu_0 M_s) - M_s (N_z - N_x)$.
  - Synthetic antiferromagnet RKKY coupling scaling and parallel `bias_field_mT`
    recentering around $-b_{\parallel}$.
  - Mixed explicit bounds with `field_step_mT="auto"`.
- **IR, Python DSL, OpenAPI v2, and Control Room authoring:**
  - `crates/fullmag-ir/tests/ir_tests.rs` (`hysteresis_auto_field_schedule_validates_defaults_mixed_and_conflicts`, 24/24 hysteresis IR tests).
  - `packages/fullmag-py/tests/test_hysteresis_auto_field.py` (14/14 hysteresis Python tests): `"auto"` sentinels, `AutoFieldSchedule`, `ProblemIR` round-trip, canonical script export, and validation rejection of conflicting schedules.
  - `crates/fullmag-api` (`hysteresis_plan_endpoint_exposes_auto_field_schedule_and_physics_estimate`): live `GET /v2/sessions/current/simulation/stages/{stage_id}/hysteresis/plan` returns `auto_field_schedule` and `auto_field_estimate`.
  - Control Room Vitest (`StudyStageAuthoringModel.hysteresisAuto.test.ts`, `HysteresisP0AndBudget.dom.test.tsx`, `StudyAndStagesSpecs.dom.test.tsx`, `Wave6ConnectedRoutes.dom.test.tsx`) + live browser verification on `http://127.0.0.1:3475` confirming IP (`-75..75 mT`, `demag flux closure`) vs. OOP (`-1250..1250 mT`, `demag shape`), `"Copy estimate to manual bounds"`, WebGL viewport health, and zero console/page errors.
- **Layer-B runtime saturation bracketing & real GPU E2E (`fullmag-bin --headless`):**
  1. **Py $500\times 500\times 10\text{ nm}$ IP (FDM GPU FP64, $64\times 64\times 1$):**
     Layer A seeded $51.27\text{ mT}$ (`demag_flux_closure`, $\pm 75\text{ mT}$);
     Layer B probed $51.27\text{ mT}$ ($m_{\parallel}=0.969$) and doubled to
     $102.54\text{ mT}$ ($m_{\parallel}=0.990$, converged, 2 probe points),
     resolving $[-150, +150]\text{ mT}$, $\Delta H = 25\text{ mT}$ with
     synthesized adaptive refinement ($\Delta H_{\min} = 1.0\text{ mT}$),
     yielding $H_c = 30.07\text{ mT}$, $M_{r+} = 0.872$, $M_{r-} = -0.880$,
     `loop_area = 64.61 mT`, `create_count=1`, `reuse_count=119`,
     `fallback_count=0`, `step_device_allocation_count=0`,
     `hot_loop_full_vector_h2d_bytes=0`, `hot_loop_full_vector_d2h_bytes=0`.
  2. **Py $500\times 500\times 10\text{ nm}$ OOP (FDM GPU FP64, $32\times 32\times 1$):**
     Layer A seeded $916.13\text{ mT}$ (`demag_shape`, $\pm 1250\text{ mT}$);
     Layer B verified OOP saturation at $1832.26\text{ mT}$ (2 probe points),
     resolving $[-2500, +2500]\text{ mT}$, $\Delta H = 500\text{ mT}$,
     $H_c \approx 0$, $M_r \approx 0$, `create_count=1`, `reuse_count=47`,
     `fallback_count=0`, `step_device_allocation_count=0`.
  3. **Py $80\times 40\times 10\text{ nm}$ IP (FEM GPU FP64, conformal OCC Poisson-Robin airbox):**
     Completed Layer-A estimation, Layer-B saturation bracketing, and full major
     loop cleanly on native FEM GPU (`status=completed`, `backend=fem`,
     `precision=double`).

## 6. Completeness Checklist
- [x] Documentation
- [x] Python API for canonical sweep authoring, piecewise schedules, dense
  windows, settle pipelines, storage policy, and derived minor-loop contract
- [x] ProblemIR validation for current canonical sweep fields and settle
  pipeline constraints
- [x] Planner routes canonical hysteresis as one workflow stage and leaves
  per-point field injection to runtime
- [x] Constant bias field `bias_field_mT` ($\mathbf{H}_{\text{bias}}$) in the
  Python API, ProblemIR, runner field injection, point records, metrics
  provenance, angular-family global-frame support, and canonical script export
- [x] Persistent zero-rebuild backend session reuse across all four solver
  lanes (FDM CPU Newell cache, FDM GPU single-grid & multilayer, FEM CPU & GPU
  with in-place damping updates and dormant `gpu_bb_preconditioner`) and stage
  `study.solver(...)` (`dynamics`) inheritance
- [x] Physics-based automatic field bounds and step sizing (`field_min_mT="auto"`,
  `field_max_mT="auto"`, `field_step_mT="auto"`, `AutoFieldSchedule`), Layer-A
  Aharoni/stiffness/flux-closure/DMI/RKKY/exchange-bias estimator, Layer-B
  runtime saturation bracketing on persistent sessions, automatic adaptive
  refinement synthesis, OpenAPI live preview, and Control Room `Auto (physics)`
  authoring
- [x] Moment-weighted FEM averaging for both `Tet4` and `Hex8` (`2x2x2`
  Gauss-Legendre lumped weights)
- [x] Runner execution for average-only major-loop workflow, settle trace,
  auto-saturation probe artifacts, selected snapshots, and explicit
  average-weighting provenance
- [x] Production moment-weighted multi-material hysteresis metrics for FDM
  cell sampling and current FEM P1 tetrahedral sampling, with explicit fallback
  provenance
- [x] Initial history-dependent `branch_only` minor-loop fork/return execution
  with dedicated settle trace and non-mutating parent continuation
- [x] OpenAPI endpoints for current hysteresis points, metrics, saturation,
  minor-loop, settle-trace, and snapshot resources
- [x] Control Room UI for current inspector, explorer, and analysis chart
  surfaces
- [x] Live Charts for current progress/history selection workflow
- [x] Viewport 3D Replay for stored magnetization snapshots
- [x] Runtime artifact projection benchmark for OOP, in-plane, and custom-angle
  angular-family variants
- [x] Runtime artifact smoke for insufficient auto-saturation field limits with
  `capped_by_limit` provenance
- [x] Runtime artifact smoke for `branch_only` minor-loop execution with
  branch-local points and settle trace
- [x] Public DSL/ProblemIR/runtime provenance for `resume_parent` minor-loop
  continuation without mutating the major-loop artifact
- [x] Public DSL/ProblemIR/runtime provenance for `replace_parent` minor-loop
  continuation as a working-parent state replacement for later minor loops,
  without rewriting the major-loop artifact
- [ ] Higher-order FEM and future non-P1 basis-specific hysteresis averaging
- [x] Multi-point minor-loop schedules through `intermediate_fields_mT`, with
  history-dependent execution and final return-point provenance
- [ ] Complete remaining minor-loop extensions: interpolated reversal states
  and richer labeled/segmented schedule metadata
- [x] Explicit adaptive-refinement metrics policy (`include_in_metrics`) with
  default schedule-only metrics
- [x] Adaptive refinement scheduler honors `max_passes`,
  `max_insertions_per_pass`, and descendant adaptive points in metrics when
  explicitly opted in
- [x] Fast publication-suite manifest gate across macrospin, OOP/IP thin-film,
  and custom-angle projection benchmark cases
- [x] Fast publication validators require `metric_statuses` entries with
  `available` status and non-empty reasons for required publication metrics in
  OOP/IP thin-film and custom-angle projection benchmark artifacts
- [x] Publication-suite manifest declares cross-backend acceptance scope,
  reference lane, required coercivity/remanence metrics, explicit
  FDM/FEM CPU/GPU lane statuses, and deferred tolerance rationale
- [x] Optional cross-backend metrics parity validator for paired
  `hysteresis_metrics.json` artifacts, requiring finite coercivity/remanence
  values, `metric_statuses[*].status="available"`, and explicit per-metric
  tolerances for the required `H_c+/-` and `M_r+/-` set before a
  publication-suite manifest may claim validated cross-backend acceptance.
  Metrics and parity manifests must resolve only within the manifest tree, and
  a `validated` cross-backend acceptance claim may not retain deferred
  tolerance entries, omit any required Hc/Mr tolerance entry, retain
  non-validated lane statuses, or declare lane statuses not covered by parity
  checks whose pair reference is the declared reference lane.
- [ ] Publication-grade scientific validation suite with analytical
  Stoner-Wohlfarth tolerances and validated cross-backend numerical parity

(limitations)=
## 7. Limitations and Deferred Work
- The bias is one constant laboratory-frame vector per stage. A bias that
  changes between points requires separate stages or a piecewise workflow.
- All loop metrics use the swept amplitude $h_i$, not
  $|\mathbf{H}_{\text{ext}, i}|$ (section 2.1).
- The runtime `loop_area` is the absolute trapezoid area of $m_{\parallel}$
  over the major-loop amplitudes in mT (`calculate_metrics_with_weighting`),
  not $W$ of equation {eq}`hysteresis-loop-area` in $\text{J/m}^3$. For uniform
  $M_s$, $W = 10^{-3}\,M_s \cdot$ `loop_area`, with `loop_area` in mT.
- Open items of the checklist in section 6 (higher-order non-P1 FEM averaging,
  interpolated minor-loop reversal states, and the publication-grade external
  cross-code parity suite) remain deferred.

(scientific-bibliography)=
## 8. Scientific Bibliography
1. E. C. Stoner and E. P. Wohlfarth, "A mechanism of magnetic hysteresis in
   heterogeneous alloys", *Phil. Trans. R. Soc. Lond. A* 240, 599–642 (1948),
   DOI: `10.1098/rsta.1948.0007`.
2. W. F. Brown, Jr., *Micromagnetics*, Interscience Publishers, New York (1963).
3. G. Bertotti, *Hysteresis in Magnetism*, Academic Press, San Diego (1998).
4. A. Hubert and R. Schäfer, *Magnetic Domains*, Springer (1998),
   DOI: `10.1007/978-3-540-85054-0`.
5. A. Vansteenkiste et al., "The design and verification of MuMax3",
   *AIP Advances* 4, 107133 (2014), DOI: `10.1063/1.4899186`.
6. A. Aharoni, "Demagnetizing factors for rectangular ferromagnetic prisms",
   *Journal of Applied Physics* 83, 3432–3434 (1998),
   DOI: `10.1063/1.367113`.

(source-code-index)=
## 9. Source-Code Index
The full mapping of equations, symbols, parameters, and lanes is in
`0930-hysteresis-sweep-semantics.source-map.json`.

| Path | Symbol | Responsibility |
|---|---|---|
| `packages/fullmag-py/src/fullmag/model/study.py` | `class Hysteresis` | Public stage object: validation, explicit bias_field_mT, auto_field_schedule, and dynamics, to_ir(). |
| `packages/fullmag-py/src/fullmag/model/study.py` | `class AutoFieldSchedule` | Physics-based automatic field-range and step-size configuration policy. |
| `packages/fullmag-py/src/fullmag/model/study.py` | `_normalize_finite_vec3` | Require exactly 3 finite values for bias_field_mT and direction. |
| `packages/fullmag-py/src/fullmag/world.py` | `add_hysteresis_sweep` | Stage builder accepting numeric or `"auto"` bounds/step, attaching study.solver(...) dynamics, and preserving prior b_ext for non-hysteresis stages. |
| `packages/fullmag-py/src/fullmag/world.py` | `add_hysteresis_branch` | Branch sweep builder replacing and restoring prior b_ext across branch points. |
| `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/stages.py` | `_render_hysteresis_payload_args` | Canonical script export of the stage, bias and auto_field_schedule included. |
| `packages/fullmag-py/src/fullmag/runtime/script_builder/direct_problem.py` | `_build_hysteresis_kwargs` | Scene/IR import of the stage back to Python keywords, including `"auto"` sentinels and `AutoFieldSchedule`. |
| `crates/fullmag-ir/src/study.rs` | `StudyIR` | Canonical ProblemIR Hysteresis variant, including bias_field_mT, auto_field_schedule, dynamics, and uses_projected_gradient_bb(). |
| `crates/fullmag-ir/src/study.rs` | `AutoFieldScheduleIR` | Canonical ProblemIR schema for requested automatic field estimation parameters. |
| `crates/fullmag-ir/src/study_v04.rs` | `StudyIRV04` | v0.4 wire form of the Hysteresis study. |
| `crates/fullmag-ir/src/lib.rs` | `validate_study_contracts` | ProblemIR validation errors for hysteresis keys, auto_field_schedule, bias finiteness, dynamics, and gpu_bb_preconditioner. |
| `crates/fullmag-ir/src/bb_pipeline.rs` | `is_gpu_bb_only_pipeline` | Nonexecuted workspace carrier validation accepting PG-BB hysteresis stages with gpu_bb_preconditioner. |
| `crates/fullmag-plan/src/hysteresis_auto.rs` | `aharoni_prism_demag_factors` | Cancellation-free Aharoni (1998) rectangular-prism demagnetizing factors with periodic-axis handling. |
| `crates/fullmag-plan/src/hysteresis_auto.rs` | `estimate_hysteresis_auto_field_from_inputs` | Deterministic Layer-A physics field-range and step estimator from geometry, materials, anisotropy, demag, DMI, RKKY, exchange bias, and constant bias. |
| `crates/fullmag-plan/src/hysteresis_auto.rs` | `estimate_hysteresis_auto_field` | ProblemIR wrapper extracting model inputs and returning `HysteresisAutoFieldEstimate`. |
| `crates/fullmag-api/src/router_v2/handlers/simulation/runtime.rs` | `estimate_hysteresis_auto_field_for_current_scene` | Live OpenAPI v2 Layer-A physics estimate projection for `GET .../hysteresis/plan`. |
| `crates/fullmag-engine/src/fdm/cpu/fft.rs` | `PeriodicNewellKernelCacheKey` | Bounded 32 MiB Newell demag kernel cache shared across open-BC and periodic FDM CPU workspaces. |
| `backends/fdm/api/c_api.cpp` | `fullmag_fdm_backend_set_uniform_damping_v1` | In-place uniform damping update for persistent single-grid CUDA FDM hysteresis sessions. |
| `backends/fdm/api/c_api.cpp` | `fullmag_fdm_backend_set_multilayer_layer_damping_v1` | In-place per-layer damping update for persistent multilayer CUDA FDM hysteresis sessions. |
| `backends/fem/src/api.cpp` | `fullmag_fem_backend_set_uniform_damping_v1` | In-place uniform damping update (with conditional GPU materials.alpha sync) for persistent native FEM sessions. |
| `crates/fullmag-runner/src/fdm/gpu/cuda/multilayer.rs` | `PersistentCudaMultilayerSession` | Persistent CUDA multilayer session handle reused across hysteresis LLG and PG-BB settle steps. |
| `crates/fullmag-runner/src/hysteresis.rs` | `HysteresisBackendSession` | Cross-lane persistent session owner (FDM CUDA single-grid, FDM CUDA multilayer, native FEM CPU/GPU). |
| `crates/fullmag-runner/src/hysteresis.rs` | `run_planned_hysteresis_with_live_preview_and_session` | Stage runtime: preparation settle, main sweep, point records. |
| `crates/fullmag-runner/src/hysteresis.rs` | `hysteresis_applied_field` | Applied field of one point, H_i = H_bias + h_i u_H. |
| `crates/fullmag-runner/src/hysteresis.rs` | `resolve_hysteresis_bias` | Resolve explicit bias_field_mT from the study (ignoring prior b_ext) and convert it to A/m. |
| `crates/fullmag-runner/src/hysteresis.rs` | `field_mT_to_h_apm` | Convert mu0 H in mT to H in A/m. |
| `crates/fullmag-runner/src/hysteresis.rs` | `hysteresis_field_axis` | Resolve u_H from orientation or direction (default +z). |
| `crates/fullmag-runner/src/hysteresis.rs` | `execute_settle_step_at_field` | Apply the field and the step damping to the local plan before dispatch. |
| `crates/fullmag-runner/src/hysteresis.rs` | `annotate_hysteresis_live_update` | Strip inner settle terminal/preview flags and attach hysteresis point progress metadata. |
| `crates/fullmag-runner/src/hysteresis.rs` | `append_stage_steps` | Concatenate settle step stats and rebase magnetization_source_step to the outer stage timeline. |
| `crates/fullmag-runner/src/hysteresis.rs` | `run_hysteresis_saturation_probe` | Auto-saturation probe points with the bias applied. |
| `crates/fullmag-runner/src/hysteresis.rs` | `resolve_hysteresis_auto_field_runtime` | Layer-B geometric saturation bracketing, adaptive-refinement synthesis, and `HysteresisAutoFieldResolution` provenance on the persistent session. |
| `crates/fullmag-runner/src/hysteresis.rs` | `HysteresisAutoFieldResolution` | Auditable provenance artifact pairing requested `AutoFieldScheduleIR`, Layer-A estimate, Layer-B probe results, and resolved schedule. |
| `crates/fullmag-runner/src/hysteresis.rs` | `run_hysteresis_angular_family_variant` | Angular-family variant sweeps with fixed laboratory-frame bias applied. |
| `crates/fullmag-runner/src/hysteresis.rs` | `run_hysteresis_adaptive_refinement` | Adaptive refinement points with the bias applied. |
| `crates/fullmag-runner/src/hysteresis.rs` | `run_hysteresis_minor_loops` | Minor-loop reversal and return points with the bias applied. |
| `crates/fullmag-runner/src/hysteresis.rs` | `average_hysteresis_magnetization` | Weighted average <m> of one settled state. |
| `crates/fullmag-runner/src/hysteresis.rs` | `fdm_hysteresis_averaging_context` | FDM per-cell Ms-volume weights. |
| `crates/fullmag-runner/src/hysteresis.rs` | `fem_hysteresis_averaging_context` | FEM P1 lumped Ms-volume node weights (Tet4 and Hex8). |
| `crates/fullmag-runner/src/hysteresis.rs` | `fem_accumulate_cell_nodal_moment_weights` | Per-cell nodal moment weighting for Tet4 and 2x2x2 Gauss-Legendre Hex8 cells. |
| `crates/fullmag-runner/src/hysteresis.rs` | `calculate_metrics_with_weighting` | Coercivity, remanence and loop_area from the swept amplitudes h_i. |
| `packages/fullmag-py/tests/test_hysteresis_bias_field.py` | `class HysteresisBiasFieldTests` | Python tests: IR round trip, finiteness, script export, prior b_ext ignore, branch restore, solver inheritance, angular-family bias. |
| `packages/fullmag-py/tests/test_hysteresis_auto_field.py` | `class HysteresisAutoFieldTests` | Python tests: `"auto"` sentinels, `AutoFieldSchedule`, `ProblemIR` round-trip, canonical script export, and validation errors. |
| `crates/fullmag-ir/tests/ir_tests.rs` | `hysteresis_bias_field_is_optional_finite_and_round_trips` | Rust IR test: optional key, finite values, JSON round trip. |
| `crates/fullmag-ir/tests/ir_tests.rs` | `hysteresis_auto_field_schedule_validates_defaults_mixed_and_conflicts` | Rust IR test: `AutoFieldScheduleIR` validation, mixed bounds, and conflict rejection. |
