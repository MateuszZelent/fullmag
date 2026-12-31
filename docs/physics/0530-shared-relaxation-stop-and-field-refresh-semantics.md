# Shared relaxation stop and field-refresh semantics

- Status: implemented backend-specific detail; canonical equilibrium contract in 0580
- Owners: Fullmag core
- Last updated: 2026-12-22
- Related ADRs:
  - `docs/adr/0001-physics-first-python-api.md`
- Related specs:
  - `docs/specs/problem-ir-v0.md`
  - `docs/specs/capability-matrix-v0.md`
  - `docs/specs/fullmag-application-architecture-v2.md`
- Related physics notes:
  - `docs/physics/0500-fdm-relaxation-algorithms.md`
  - `docs/physics/0510-fem-relaxation-algorithms-mfem-gpu.md`
  - `docs/physics/0580-canonical-relaxation-equilibrium-contract.md`

The cross-layer equilibrium, legality, observable, and completion contract is
canonical in `0580`. This note retains field-refresh and backend stop detail;
any conflicting historical pseudo-time or torque statement is superseded by
`0580`.

(relax-stop-refresh-problem-statement)=
## 1. Problem statement

Fullmag needs one shared contract for two concerns that previously drifted
between backends and authoring surfaces:

1. how a relaxation stage decides that it is finished,
2. how often slowly varying expensive fields, especially demagnetizing field
   realizations, are refreshed relative to the integrator step.

The public model must stay physics-first:

- `dt` belongs to the integrator,
- demag refresh cadence belongs to a field-refresh policy,
- relaxation stopping belongs to an explicit stop contract,
- runtime/UI/provenance must record why a stage ended.

## 2. Physical model

(relax-stop-refresh-governing-equations)=
### 2.1 Governing equations

Relaxation still targets the equilibrium condition

```{math}
:label: eq-shared-relax-equilibrium
\mathbf{m} \times \mathbf{H}_{\mathrm{eff}} = \mathbf{0},
```

with $\lVert \mathbf{m} \rVert = 1$ pointwise.

The shared stop contract does not change the governing equations. It only makes
the execution control explicit. The stage converges when any enabled criterion
holds; a criterion that is not set counts as false:

```{math}
:label: eq-shared-relax-stop
\mathcal C_{\mathrm{stop}}=\mathcal C_{\mathrm T}\lor\mathcal C_{\mathrm E},
\qquad
\mathcal C_{\mathrm T}=\left(\tau_{\max}\leq\varepsilon_\tau\right)_{3\ \mathrm{consecutive\ samples}},
\qquad
\mathcal C_{\mathrm E}=\left(\Delta E_{50}\leq\varepsilon_E\right).
```

(relax-stop-refresh-symbols-and-si-units)=
### 2.2 Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---|
| $\mathbf{m}$ | unit magnetization | $1$ |
| $\mathbf{H}_{\mathrm{eff}}$ | effective field | $\mathrm{A\,m^{-1}}$ |
| $\tau_{\max}$ | maximum torque residual over magnetic points | $\mathrm{A\,m^{-1}}$ |
| $\varepsilon_\tau$ | torque tolerance | $\mathrm{A\,m^{-1}}$ |
| $\Delta E_{50}$ | energy range over the last 50 accepted states | $\mathrm{J}$ |
| $\varepsilon_E$ | energy tolerance | $\mathrm{J}$ |
| $\mathcal C_{\mathrm T}$ | torque criterion holds | $1$ |
| $\mathcal C_{\mathrm E}$ | energy criterion holds | $1$ |
| $\mathcal C_{\mathrm{stop}}$ | stage converged | $1$ |
| $N_{\max}$ | accepted-step budget | $1$ |
| $t_{\mathrm{relax,max}}$ | stage-local execution-time budget for llg_overdamped | $\mathrm{s}$ |
| $\Delta t_{\mathrm{demag}}$ | maximum allowed interval between demag refreshes | $\mathrm{s}$ |

(relax-stop-refresh-assumptions-and-validity)=
### 2.3 Assumptions and approximations

1. The stop contract is shared across FDM and FEM. Every backend publishes the
   exact fresh accepted-state field residual; approximate torque reconstruction
   is not a convergence path.
2. `demag_interval_s` is an execution-policy control, not a new physical
   observable.
3. Fullmag public and IR units remain SI-clean. Any ps display is UI-only.
4. `max_relaxation_time_s` is valid only for `llg_overdamped`. Its clock is a
   stage-local execution coordinate and does not advance a later physical
   timeline. Direct minimizers (`projected_gradient_bb`, `nonlinear_cg`, and
   `tangent_plane_implicit`) own neither physical nor pseudo time. Their
   accepted line-search step has unit `m/A`; runtime reports zero stage time,
   no synthetic `dt`, and never converts `max_steps` into a time budget.
5. `energy_tolerance_j` is a stagnation / plateau criterion, not a proof of a
   zero-torque state. Backends that publish `reason=energy` must evaluate it over
   a fixed accepted-step window of 50 total-energy samples. A single small
   step-to-step energy delta is too noisy and must not by itself terminate
   relaxation.
6. The plateau metric is the unsigned range `max(E)-min(E)`, not a signed
   descent difference. This keeps the criterion valid when Zeeman or other
   terms make the physical total energy negative.
7. A demag field that is held between two refreshes is not energy-consistent.
   At weak damping it can add energy to the magnet. The measured case is in
   `public_docs/site/python-api/dynamics/field-refresh.md`, section 4.

(relax-stop-refresh-discrete-realization)=
## 3. Numerical interpretation

### 3.1 FDM

- FDM keeps using the existing integrator `dt` or adaptive step proposal.
- `FieldRefreshPolicy.demag_interval_s` is interpreted as a separate upper
  bound on how stale the demag field may become relative to accepted solver
  time.
- `RelaxStop` is interpreted as the canonical stop configuration for
  `StudyIR::Relaxation`.

### 3.2 FEM

- FEM uses the same public `RelaxStop` and `FieldRefreshPolicy` contract.
- The native MFEM CPU implementation may evaluate exchange every RHS call while
  refreshing demag only when the refresh policy requires it.
- The FEM GPU computes demag in every RHS call. An interval would have no
  effect there, so the planner refuses `demag_interval_s` for a requested GPU,
  and the native backend refuses it when `auto` selects the GPU.
- Native FEM must emit an explicit completion summary containing:
  - stage status,
  - stop reason,
  - metric name,
  - metric value,
  - threshold.
- When a FEM plan enables demagnetization and sets a refresh interval,
  the accepted field can belong to an earlier magnetization. At a refresh
  deadline the final observation can use a fresh field. Between deadlines
  two evaluations can reuse the same field. Neither comparison proves
  equilibrium at the accepted state. Store the time-domain result and
  `equilibrium/certification_unavailable.v1.json`. To produce a modal
  source, run the relaxation with `demag_interval_s=None`.

### 3.3 CPU/GPU/backend interpretation

- CPU and GPU backends must preserve the same stop reasons.
- Every backend computes `max_torque_Apm = max |m x H_eff|` in `A/m` directly
  from the fresh accepted state. Exact zero is valid. `max_torque_T = mu0 *
  max_torque_Apm` is the same residual in `T`; neither value is mechanical
  torque. `max_rhs_norm_per_s = max |dm/dt|` is separate and has unit `1/s`.
- `llg_overdamped` remains the public meaning of “precession disabled during
  relaxation”; no backend-specific boolean alias is introduced.
- The native energy stop metric is `total_energy_plateau_range_J`, computed as
  `max(E)-min(E)` over the last 50 accepted relax steps.
- The torque and energy criteria are independent, as section 3.4 of `0580`
  requires. An energy plateau completes the stage with `reason=energy` also
  when a configured torque tolerance is not satisfied, and a confirmed torque
  completes it with `reason=torque` without an energy plateau. `torque` has
  reporting priority when both hold.
- An energy plateau shows only that the energy no longer falls measurably. For
  a guaranteed torque bound, leave `energy_tolerance_j` unset, or check that
  the reported reason is `torque`.
- Native FEM direct minimizers check the torque before they search for a step.
  An unchanged state that satisfies the torque tolerance is sampled again until
  three consecutive samples confirm it, also when no lower energy is
  representable. A state above the tolerance ends as `gradient` with
  `converged=false`, or with a line-search error.

## 4. API, IR, and planner impact

(relax-stop-refresh-python-api)=
### 4.1 Python API surface

Add:

- `FieldRefreshPolicy(demag_interval_s=...)`
- `LLG(field_refresh=FieldRefreshPolicy(...))`
- `RelaxStop(torque_tolerance_apm=..., energy_tolerance_j=..., max_steps=..., max_relaxation_time_s=...)`
- `Relaxation(stop=RelaxStop(...))`

Existing scalar relax arguments remain supported as compatibility aliases and
lower into `RelaxStop`. Canonical defaults are a threshold of
`1e-6 T/mu0`, stored in `A/m` (it replaced the earlier `1e-4 A/m`), and `50000` steps.
The relaxation-time member is legal only with `llg_overdamped`.

```python
# %%
import fullmag as fm

nm = 1.0e-9
study = fm.study("relax_stop_and_refresh")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")

# %%
study.cell(5 * nm, 5 * nm, 3 * nm)
film = study.geometry(fm.Box(200 * nm, 100 * nm, 3 * nm), name="film")
film.Ms = 8.0e5
film.Aex = 1.3e-11
film.alpha = 0.5
film.m = fm.texture.uniform(1.0, 0.1, 0.0)
study.exchange()
study.demag()

# %%
study.stages.add_relax(
    stage_id="relax",
    algorithm="llg_overdamped",
    dt=1.0e-13,
    stop=fm.RelaxStop(torque_tolerance_apm=1.0, energy_tolerance_j=1.0e-20),
    field_refresh=fm.FieldRefreshPolicy(demag_interval_s=1.0e-12),
)
```

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| fm.RelaxStop(torque_tolerance_apm=...) | float or None | $10^{-6}\,\mathrm{T}/\mu_0$ | $\mathrm{A\,m^{-1}}$ | finite and positive; None disables the criterion | torque threshold | FDM and FEM, CPU and GPU | study.stop.torque_tolerance_apm |
| fm.RelaxStop(energy_tolerance_j=...) | float or None | None | $\mathrm{J}$ | finite and positive; None disables the criterion | threshold for the energy range over 50 accepted states | FDM and FEM, CPU and GPU | study.stop.energy_tolerance_j |
| fm.RelaxStop(max_steps=...) | int or None | 50000 | $1$ | positive integer; None removes the budget | accepted-step budget | FDM and FEM, CPU and GPU | study.stop.max_steps |
| fm.RelaxStop(max_relaxation_time_s=...) | float or None | None | $\mathrm{s}$ | finite and positive; llg_overdamped only | stage-local relaxation clock budget | FDM and FEM, CPU and GPU | study.stop.max_relaxation_time_s |
| fm.FieldRefreshPolicy(demag_interval_s=...) | float or None | None | $\mathrm{s}$ | finite and positive; llg_overdamped only | largest demag field age | FEM CPU; refused on the FEM GPU; recorded but not applied on single-grid FDM; refused for multilayer FDM CPU | study.dynamics.field_refresh.demag_interval_s |

(relax-stop-refresh-problem-ir)=
### 4.2 ProblemIR representation

Add canonical records:

- `FieldRefreshPolicyIR`
- `RelaxStopIR`
- `StageStopReason`
- `StageCompletionIR`

`StudyIR::Relaxation` carries one explicit stop record rather than ad hoc
scalar fields spread across layers.

### 4.3 Planner and capability-matrix impact

- Planner materialization must preserve `field_refresh` and `stop` into
  backend plans.
- Absence of a time stop in `RelaxStop` remains semantically unbounded across
  Python, CLI, planner, runner, and UI. No layer injects `dt_initial * max_steps`.
- Planner rejects `max_relaxation_time_s` and every `dynamics` payload for
  direct minimizers. Only `llg_overdamped` owns those controls.
- Strict mode and forced GPU reject `tangent_plane_implicit`; extended mode may
  resolve it only to the CPU/MFEM development lane with visible provenance.
- Capability language remains shared; no UI-only relaxation semantics are
  permitted.
- The capability matrix must describe this as shared executable relaxation
  semantics for FDM/FEM, while any higher-level hysteresis authoring surface is
  documented separately from backend authority claims.

(relax-stop-refresh-round-trip-and-failure-semantics)=
## 5. Runtime, session, and provenance impact

- Every relax stage terminates with authoritative execution-owned `status`,
  `converged`, `reason`, metric kind/value/unit, threshold, step count, and
  optional algorithm-specific diagnostics. Reaching an iteration/time budget
  is completed but not converged; numerical stagnation is failed and not
  converged. Sampled artifacts never infer terminal state.
- Session/live state carries structured per-stage completion metadata.
- The requested intent (stop and refresh records) is stored separately from the
  resolved execution. A criterion that is not set is omitted from the record
  and stays absent after a round trip.
- Validation errors: a non-positive tolerance, budget or refresh interval, or a
  `RelaxStop` without any criterion, raises `ValueError` before `ProblemIR` is
  built.
- Unsupported combinations: direct minimizers reject `max_relaxation_time_s`,
  `field_refresh` and every other `dynamics` control. The FEM GPU refuses
  `demag_interval_s`.
- Control-room logs must expose both requested execution intent and resolved
  refresh policy.

(relax-stop-refresh-validation)=
## 6. Validation strategy

### 6.1 Analytical checks

- validate SI units and positivity of all stop / refresh controls,
- validate that `dt` and `demag_interval_s` remain independent parameters.

The FEM CPU Poisson cache compares the absolute solver time with the last
refresh time plus `demag_interval_s`. At a later time, a gap of at most
two representable double values counts as reaching the deadline. This
allows for rounding of the absolute clock and the deadline. Repeated
evaluations at the refresh time reuse the cached field. The contract test
`demag_cache_refresh_policy_matches_bridge_contract` checks the boundary
and a nonzero stage start.

For a 0.5 ps RK4 step and a 5 ps refresh interval, check the last state
at 19.5 ps and 20 ps. Keep all 39 or 40 accepted steps. In both cases
the output must explain why a modal certificate is unavailable. A missing
interval or disabled demagnetization must keep the original eligibility.

### 6.2 Cross-backend checks

- FDM/FEM relax runs should agree on the reported stop reason for equivalent
  stop budgets and convergence outcomes within discretization tolerance.

### 6.3 Regression tests

- Python → IR round-trip for `LLG(field_refresh=...)` and `Relaxation(stop=...)`,
- runner/native FEM tests for torque stop, 50-step energy plateau stop,
  max-step stop, and demag cadence,
- API/UI tests for structured stage completion state,
- STNO vortex acceptance with explicit relax completion metadata,
- `examples/validation/fem_relax_stop_independence.py` for the independence of
  both criteria in the native FEM minimizers (result in section 5.4 of `0510`).

(relax-stop-refresh-implementation-mapping)=
### 6.4 Implementation mapping

The runner owns the stop rule for the FDM and reference lanes. The native FEM
library owns it for the FEM lanes and returns a completed summary; the runner
only translates that summary.

## 7. Completeness checklist

- [x] Python API
- [x] ProblemIR
- [x] Planner
- [x] Capability matrix
- [x] FDM backend
- [x] FEM backend
- [ ] Hybrid backend
- [x] Outputs / observables
- [x] Tests / benchmarks
- [x] Documentation

(relax-stop-refresh-limitations)=
## 8. Known limits and deferred work

- This slice does not introduce a Tetmag backend.
- It does not yet claim matrix-free eigensolve/operator-cache work.
- Hysteresis authoring can land semantically ahead of full backend-native loop
  execution, but it must still lower through the canonical stage contract.

(relax-stop-refresh-scientific-bibliography)=
## 9. Scientific bibliography

- W. F. Brown, Jr., *Micromagnetics*, Wiley, 1963.
- J. Nocedal and S. J. Wright, *Numerical Optimization*, 2nd ed., Springer,
  2006, DOI: [10.1007/978-0-387-40065-5](https://doi.org/10.1007/978-0-387-40065-5).

(relax-stop-refresh-source-code-index)=
## 10. Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `crates/fullmag-runner/src/relaxation/convergence.rs` | `relaxation_converged` | the same disjunction in the FDM and shared runner lanes |
| `backends/fem/cpu/mfem/interactions/demag_poisson_cache.cpp` | `demag_poisson_should_refresh_field` | FEM CPU refresh deadline on the absolute solver clock |
| `crates/fullmag-ir/src/plan.rs` | `has_demag_refresh_interval` | Identify FEM plans that can reuse a demagnetizing field |
| `crates/fullmag-runner/src/fem_eigen.rs` | `validate_fem_relaxation_producer_source_scope` | Check whether a field can certify a modal equilibrium |
| `crates/fullmag-cli/src/orchestrator.rs` | `needs_modal_relaxation_certificate` | Keep observation-only FEM runs out of the modal handoff |
| `backends/fem/cpu/mfem/runtime/stage_completion.hpp` | `update_stage_completion_from_stats` | native torque confirmation and energy plateau, in that priority order |
| `backends/fem/cpu/mfem/runtime/stage_completion.cpp` | `relaxation_torque_confirmation_pending` | requests fresh samples of an unchanged state that already satisfies the torque tolerance |
| `backends/fem/cpu/mfem/runtime/stage_completion.cpp` | `relaxation_degenerate_gradient_requires_stagnation` | zero gradient with torque above its tolerance, or without a torque criterion, is stagnation |
| `packages/fullmag-py/src/fullmag/model/study.py` | `class RelaxStop` | stop validation and ProblemIR serialization |
| `packages/fullmag-py/src/fullmag/model/dynamics.py` | `class FieldRefreshPolicy` | demag refresh cadence |
| `crates/fullmag-ir/src/study.rs` | `RelaxStopIR` | typed stop record |
| `backends/fem/tests/stage_completion_contract.cpp` | `main` | native stop contract, including torque confirmation with and without an energy tolerance |
| `examples/validation/fem_relax_stop_independence.py` | `film_ir` | managed FEM CPU and GPU check of both criteria |
