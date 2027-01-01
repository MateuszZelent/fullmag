# Canonical LLG time-domain solver and qualification contract

- Status: approved for implementation
- Owners: Fullmag core
- Last updated: 2026-12-28
- Related audit:
  - `docs/audits/2026-07-16-llg-time-domain-solver-audit.md`
- Related ADRs:
  - `docs/adr/0001-physics-first-python-api.md`
- Related specs:
  - `docs/specs/problem-ir-v0.md`
  - `docs/specs/capability-matrix-v0.md`
- Related physics notes:
  - `docs/physics/0480-fdm-higher-order-and-adaptive-time-integrators.md`
  - `docs/physics/0490-fem-higher-order-and-adaptive-time-integrators-mfem-gpu.md`
  - `docs/physics/0580-canonical-relaxation-equilibrium-contract.md`

(problem-statement)=

## 1. Problem statement

This note defines the canonical physical, numerical, public-API, provenance,
and qualification contract for advancing the full Landau-Lifshitz-Gilbert
(LLG) equation in physical time after initialization or relaxation. It closes
the ambiguity between a fixed timestep and the initial seed of an adaptive
solver, removes hidden timestep sentinels, defines a MuMax-style maximum-error
convenience policy, and specifies the fail-closed behavior required of every
FDM and FEM realization.

The immediate motivating failure is an autonomous high-damping run whose
energy grows after relaxation. In the absence of explicitly time-dependent
drives, spin-transfer torque, thermal noise, or another nonconservative term,
that behavior is not physically admissible beyond a bounded numerical error.
The solver must reject or fail a step that cannot satisfy its error, geometry,
field-solve, and stability contracts; it must never publish a known-invalid
state.

This note covers:

- fixed-step explicit LLG;
- adaptive embedded explicit LLG;
- exact requested/resolved timestep semantics;
- controller, guard, transaction, demagnetization, and telemetry contracts;
- scientific qualification for FDM CPU/CUDA and FEM CPU/GPU;
- the separate future stiff tangent-plane time-integration lane.

Direct energy minimization and overdamped relaxation remain governed by
`0580-canonical-relaxation-equilibrium-contract.md`. They may provide the
initial state but are not substitutes for physical-time LLG integration.

Stable contract identifiers used by cross-document checks are:

- `LLG-TD-POLICY-V1`: fixed/adaptive public and resolved timestep policy;
- `LLG-TD-ATTEMPT-V1`: fail-closed attempted-step transaction and telemetry;
- `LLG-TD-STIFF-V1`: separately selected stiff physical-time integrator lane.
- `LLG-TD-FIRST-DT-V1`: omitted `dt_initial` resolves to exactly `dt_min`;
- `LLG-TD-MAX-ERR-V1`: `max_err` is an absolute maximum vector error;
- `LLG-TD-ATOMIC-V1`: every attempted step commits all state exactly once or
  restores the complete pre-attempt state.

## 2. Physical model

(governing-equations)=

### 2.1 Governing equation

For reduced magnetization `m = M/Ms`, with `|m| = 1`, Fullmag advances

```{math}
:label: eq-canonical-llg-rhs
\frac{\partial m}{\partial t}
=-\frac{\gamma_0}{1+\alpha^2}
\left[m\times H_\mathrm{eff}
+\alpha m\times(m\times H_\mathrm{eff})\right]
+\tau_\mathrm{nc},
```

where `gamma_0 = mu_0 |gamma|` under the canonical Fullmag convention and
`tau_nc` collects explicitly enabled nonconservative torques.

The effective field is the variational derivative of the modeled energy,

```{math}
:label: eq-effective-field-variational
H_\mathrm{eff}=-\frac{1}{\mu_0 M_s}\frac{\delta E}{\delta m},
```

with the exact interaction set recorded in the problem and runtime
provenance.

(planned-dissipation-invariant)=

### 2.2 Autonomous dissipation invariant

For time-independent energy, `alpha > 0`, and `tau_nc = 0`,

```{math}
:label: eq-autonomous-energy-dissipation
\frac{dE}{dt}
=-\frac{\alpha\gamma_0\mu_0 M_s}{1+\alpha^2}
\int |m\times H_\mathrm{eff}|^2\,dV \le 0.
```

Discrete trajectories may exceed strict monotonicity by only the documented
integration, field-solve, and energy-evaluation budget. A persistent or
convergence-order-inconsistent energy increase is a solver failure, not a
physical consequence of large damping. Increasing `alpha` does not remove
the explicit stability restriction; the dissipative rate is proportional to
`alpha/(1+alpha^2)`.

(symbols-and-si-units)=

### 2.3 Symbols and SI units

| Symbol / field | Meaning | SI unit |
|---|---|---|
| `m` | reduced magnetization | 1 |
| `H_eff` | effective field | A/m |
| `Ms` | saturation magnetization | A/m |
| `alpha` | Gilbert damping | 1 |
| `gamma_0` | `mu_0 |gamma|` | m/(A s) |
| `t`, `dt`, `fix_dt`, `dt_initial`, `dt_min`, `dt_max` | physical time or timestep | s |
| `max_err` | maximum node/cell embedded vector error | 1 |
| `atol`, `rtol` | advanced absolute/relative error tolerances | 1 |
| `eta` | normalized error acceptance metric | 1 |
| `theta_max` | maximum spin rotation in an attempted step | rad |
| $\tau_\mathrm{nc}$ | explicitly enabled nonconservative contribution to $\partial m/\partial t$ | `1/s` |
| $\mu_0$ | vacuum permeability | `N A^-2` |
| $E$ | modeled magnetic energy | `J` |
| $\Omega_m$ | magnetic material domain of integration | `m^3` |
| $e_i$ | embedded vector error at active degree of freedom $i$ | 1 |
| $m_i^{lo}$ | low-order embedded magnetization state | 1 |
| $m_i^{hi}$ | high-order embedded magnetization state | 1 |
| $\eta_i$ | normalized embedded error at degree of freedom $i$ | 1 |
| $i$ | active node or cell index | 1 |
| $r$ | proposed timestep ratio | 1 |
| $s$ | dimensionless controller safety factor | 1 |
| $q$ | embedded estimator order | 1 |
| $\eta_n$ | current normalized error metric | 1 |
| $\eta_{n-1}$ | previous normalized error metric | 1 |
| $m_i^n$ | accepted magnetization at active degree of freedom $i$ | 1 |
| $dV$ | volume integration element | `m^3` |
| $A$ | exchange stiffness | `J/m` |
| $\varphi_i$ | first-order shape function of node $i$ | 1 |
| $H_{\mathrm{ex},i}$ | exchange field at node $i$ | `A/m` |
| $K_{ij}$ | exchange stiffness matrix | `J` |
| $W_i$ | magnetic moment of node $i$ | `A m^2` |
| $\rho$ | spectral radius of a matrix, here `W^-1 K` | `T` |
| $v_i$ | positive weight of node $i$ | 1 |
| $\omega_\mathrm{ex}$ | largest angular rate of a wave with exchange alone | `1/s` |
| $\omega$ | estimated angular rate of the fastest linear wave | `1/s` |
| $H_\mathrm{ext}$ | uniform applied field | `A/m` |
| $K_\Sigma$ | sum of the absolute anisotropy constants, with $K_{u2}$ counted twice | `J/m^3` |
| $R$ | amplification polynomial of the solver | 1 |
| $z$ | complex rate of a wave times the step | 1 |

(assumptions-and-validity)=

### 2.4 Assumptions and validity limits

- `m` is reduced magnetization and is finite at every active cell/node.
- Fixed and adaptive timestep policies are mutually exclusive.
- Explicit embedded RK methods are not unconditionally stable. Passing a
  local-error estimator alone is not proof of stability on a stiff mesh.
- Demagnetization and any other iterative field solve are part of the RHS
  contract. Their failure invalidates the attempted step.
- Output sampling times are distinct from internal solver steps.
- Stochastic thermal dynamics require separate statistical validation and do
  not obey pathwise energy monotonicity.

(discrete-realization)=

## 3. Numerical interpretation

### 3.1 Canonical fixed and adaptive policies

The fixed policy is

```python
# %%
study.solver(integrator="rk45", fix_dt=1e-15, g=2.115)
```

Despite the embedded tableau, `fix_dt` means exactly one fixed attempted
timestep policy: no error-based retry and no adaptive next-step suggestion.

The adaptive policy is

```python
study.solver(
    integrator="rk45",
    dt_initial=1e-15,  # optional
    dt_min=1e-16,
    dt_max=1e-14,
    max_err=1e-6,
    g=2.115,
)
```

If `dt_initial` is omitted, requested intent remains `null` in ProblemIR and
the resolved first attempted step is exactly `dt_min`. Equality
`dt_initial == dt_min` is an explicit value, never a sentinel. There is no
global `1e-13` or `1e-10` fallback. Bounds and defaults, if any, must be
defined once in the public model and preserved in provenance.

`fix_dt` cannot be combined with `dt_initial`, `dt_min`, `dt_max`, `max_err`,
or an advanced adaptive-timestep object. Adaptive bounds require

```{math}
:label: eq-adaptive-timestep-bounds
0 < dt_\min \le dt_\mathrm{initial} \le dt_\max
```

when the optional middle value is present.

### 3.2 `max_err` and advanced tolerance semantics

The public convenience parameter `max_err` follows the MuMax-style maximum
vector-error interpretation. For each active cell or FEM node/block,

```{math}
:label: eq-maximum-vector-error
\eta_i=\frac{\|m_i^{hi}-m_i^{lo}\|_2}{\mathrm{max\_err}},
\qquad \eta=\max_i\eta_i.
```

The embedded-error condition is `eta <= 1`. This is an absolute error on the
dimensionless reduced-magnetization vector. It is intentionally not diluted
by a hidden relative tolerance of order `1e-3` when a physically relevant
transverse perturbation is much smaller than `|m| = 1`.

The lower-level `AdaptiveTimestep(atol=..., rtol=...)` policy remains an
advanced alternative. It uses

```{math}
:label: eq-advanced-vector-error
\eta_i=\frac{\|e_i\|_2}
{atol+rtol\max(\|m_i^n\|_2,\|m_i^{hi}\|_2)}.
```

Exactly one tolerance policy is active. Canonical lowering of `max_err=x`
may resolve numerically to `atol=x, rtol=0`, but ProblemIR and provenance must
retain that the user requested maximum-error mode. At least one of `atol` and
`rtol` must be positive; both must be finite and nonnegative. Legacy
`max_error` is a deprecated alias of `max_err`, with identical semantics, and
must be rejected when mixed with `max_err` or advanced tolerances.

For each active node, the advanced relative-error scale is
`atol + rtol * max(||m_old||, ||m_hi||)`, where `m_old` is the accepted
pre-attempt state and `m_hi` is the unnormalized high-order candidate. Neither
post-normalization state alone nor an artificial unit floor may replace this
scale. Invalid sizes, nonfinite values, or a nonpositive resolved scale fail
the attempt closed.

### 3.3 Order-aware adaptive controller

One backend-neutral scalar decision contract governs all adaptive lanes. For
an embedded estimator of order `q`, the controller consumes the current and
previous finite error metrics, attempted `dt`, bounds, safety factor, and
growth/shrink limits. The proportional exponent depends on `q`; a PI history
term may be used, but its coefficients and startup rule must be documented
and tested with shared golden vectors.

The canonical controller uses the embedded estimator order `q = order_est`
from the selected tableau, with the defensive scalar-contract range
`1 <= q <= 16`; current RK23 and RK45 use `q=2` and `q=4`. On startup, after a reset, or after an exactly zero
accepted error, no PI history is active and

```{math}
:label: eq-adaptive-controller-startup
r=s\,\eta_n^{-1/(q+1)}.
```

For an accepted step with positive current error and positive accepted-step
history `eta_(n-1)`, the PI ratio is

```{math}
:label: eq-adaptive-controller-pi
r=s\,\eta_n^{-0.7/(q+1)}\eta_{n-1}^{0.4/(q+1)}.
```

Rejected steps use the startup proportional expression and never publish
their error as accepted history. The ratio is clamped to
`[shrink_limit, growth_limit]`, then the proposed timestep is clamped to
`[dt_min, dt_max]`. The decision reports the resulting bounded ratio
`dt_next/dt_attempt`. This rule intentionally permits an accepted step to
suggest a smaller next timestep.

Controller limits require finite `0 < safety <= 1`, `growth_limit > 1`, and
`0 < shrink_limit < 1`. Exactly `safety=1` is legal and is not a sentinel.
Acceptance and timestep bounds are inclusive: `eta=1` is accepted, and
attempts exactly at `dt_min` or `dt_max` are valid. The previous-error scalar
must always be finite, even while history is inactive; it must additionally be
positive when history is active. Finite zero is the canonical inactive-history
placeholder and is ignored by the startup expression.

A physical stage endpoint has one narrow exception to the attempted-step lower
bound. When the positive remaining physical interval is shorter than `dt_min`,
the runtime may make one terminal RK45 attempt using that exact remaining
interval to reach the requested endpoint. This endpoint-bounded interval is
not a controller proposal: the adaptive controller keeps the authored
`[dt_min, dt_max]` bounds for every subsequent proposal. The terminal attempt
must pass the same error, geometry, stability, and final-field checks as any
other attempt, and its magnetization and physical clock commit together. If the
error estimate exceeds tolerance, the runtime reports `dt_min_exhausted`; any
other failed guard keeps its typed failure. Every failed terminal attempt
restores the pre-attempt state and is never retried below the endpoint interval
or force-accepted. The runtime must not extend the physical stage beyond its
endpoint or change a checkpoint time without solving the corresponding
interval. This exception does not change ordinary attempt bounds or the
resolved first-step policy.

For a prescribed regional rectangular field and an interval clipped to a
jump, a derivative at the right boundary uses the incoming value. The
accepted observation and the next step use the outgoing value. The same
rule applies if an interior Runge–Kutta time rounds onto a boundary of a
very short interval. If the driver requested exactly the difference
between a scheduled event and the current time, the event itself remains
the timestamp even when re-addition rounds to an adjacent float.

When an interactive session resumes the live FEM solver after a pause,
keep the same waveform origin for the field and the event schedule.
For a stage-local drive, use the explicit waveform origin if present.
Otherwise use the original stage start. The resume time starts a new
output segment only. For example,
a stage that starts at 10 ps and has a pulse from 100 ps to 1700 ps
must switch the field off at 1710 ps even after a pause at 818 ps.
Absolute drive times do not move.

For an interactive fixed-step FEM LLG stage without thermal noise or a
time-dependent input, record the accepted step before pausing. The step
number, time, table and terminal field must refer to the same state.
Resume the remaining duration with the interrupted stage's field, solver
and output definitions. For example, if the field is 75 mT for 400 ps
and the next stage requests 25 mT, a pause at 166.5 ps must leave 75 mT
active for the remaining 233.5 ps. The interactive command resumes that
stage only. Later scripted stages remain skipped.

In this fixed-step path, a pause request waits for the accepted-step
callback. It must not abort a native step as a cancellation. Stop, close,
skip and loss of the owner can still interrupt a step. An interactive
`solve` with a time limit uses the same remaining duration as `run`.
When the user changes Frozen Spins at the pause, update only the selection,
constraints and source state revision in the interrupted problem. Keep
the other stage inputs. Check and plan the edit on a copy first. A rejected
edit leaves the stage paused. Time-dependent inputs include field drives,
antenna currents, spin-orbit torque envelopes, mask fields and Oersted
fields. These inputs require the live solver on resume. If the solver
cannot be retained, reject the resume. If the CPU holds the demagnetizing field between
updates, it computes a fresh field on resume. This restarts
`demag_interval_s` at the resume time and can change the trajectory.
The CLI warns on each such resume. This is a logical resume. To avoid
restarting the interval, use fresh fields from the start of the run.

The CLI keeps the original sampling origin in the execution plan when
it rebuilds the stage from the accepted magnetization. The segment start
and the waveform origin have separate meanings. This adds no Python
parameter and does not change the LLG equation or the requested step.

When a sample and an interior drive edge differ by at most two ULPs,
use the drive time for both. The field changes at the prescribed time.
If the adaptive upper bound would stop the solver just before this edge,
take two legal steps to reach it. A nearby output time must not move the
field transition.

If an in-stage edge is up to two ULPs before the requested end, finish
at the edge. Never extend a stage to reach a later edge. At the final
boundary RK23 must leave room for a legal step. If the upper step limit
would end one or two ULPs early, both adaptive solvers use two legal
steps when possible. This keeps the final sample at the measured end.
RK45 must still integrate any positive remainder, even when it is only
one ULP. Keep the measured time for the next stage.

Keep distinct interior pulse edges even when they are only one or two
ULPs apart. The same applies to a pulse immediately after the stage start.
Reject an interior interval if the adaptive lower bound cannot be met.

For two output ticks within two ULPs, target the later tick. A step that
ends two ULPs before this target is due for both outputs. Group earlier
ticks against this target so that successive comparisons do not extend
the tolerance. Stage boundaries and drive edges still take priority.

When a sample tick rounds to one or two ULPs before the end, use the
end as the deadline for both the table and the field. Apply the two-ULP
test once to this deadline. For example, seven periods of 10 ps round
to one ULP before 70 ps. A step three ULPs before 70 ps is too early.
Save the initial state and seven samples. Keep every solver step,
including the short final step. A separate tick three ULPs before the
end must still produce its own sample.

For fixed FEM steps, use the most recent physical event as the time origin.
Count the full nominal steps from that origin to the current accepted time.
If the reconstructed time agrees within two units in the last place (ULPs),
compute the next target from the origin and the next step number. Request the
difference between that target and the current time. For a state off this
grid, keep the nominal proposal. Clip the proposal to the next event with the
same two-ULP comparison. This avoids cumulative rounding and keeps a real
partial interval at a drive edge or the end of a stage.

The solver still integrates the requested interval. Checkpoint recovery
reconstructs the grid from the same event list and accepted time. Removing
a spurious short step also removes its thermal noise sample. The subsequent
random sequence can therefore differ from that of an older run.

For adaptive FEM time evolution, use the same event times for step selection
and output in both headless and interactive runs. Include the end of the
stage even when no sample falls inside it. If the proposed step would leave
less than `dt_min` before an event, split the remaining interval in half when
both halves fit the bounds. Otherwise try to reach the event in one legal
step. If neither choice fits, report the incompatible bounds. Apply the
short RK45 exception only at the physical end of the stage.

For deterministic adaptive FEM time evolution, an interior output time can
shorten a proposal. If the first attempt reaches that output with the exact
requested step and the controller does not request a reduction, the runner
uses the larger of the original proposal and the controller suggestion for
the next step. It enforces the upper bound and clips the next step to its
own events. At the lower bound a suggestion equal to the step can hide a
reduction, so it remains in force. A retry, an intermediate step to respect
the lower bound, a drive edge or a stage end keeps the controller suggestion.

The recorded attempt, error, controller suggestion and PI history still
describe the actual accepted step. The next proposal is a scheduling choice.
The rule excludes relaxation, thermal sampling and coupled mechanics.

The host comparison of an accepted CUDA decision must use the same
interval classification as the solver. The ordinary comparison rejects
steps below the configured lower bound. Only a verified first attempt of
a bounded RK45 endpoint may take the short interval. Both comparisons use
the original bounds for the next controller proposal. A nonzero count of
decision divergences invalidates strict execution.

The bounded decision vocabulary is `accepted`, `retry`, and `failed`. The
bounded reason vocabulary is `within_tolerance`, `error_above_tolerance`,
`dt_min_exhausted`, `invalid_order`, `invalid_bounds`,
`invalid_controller_limits`, `invalid_timestep`, `invalid_current_error`, and
`invalid_previous_error`. Invalid input returns `failed` before controller
history or counters change. An error above one at `dt_min` returns
`failed/dt_min_exhausted`; it is neither accepted nor retried, but the failed
numerical attempt increments the rejection counter exactly once. CPU and GPU
restore candidate magnetization before returning this terminal failure.

FEM CPU and the transitional FEM CUDA host-control adapter consume the same
immutable scalar golden vectors. Their FP64 scalar parity budget is
`2e-15` for dimensionless ratios; FP32-rounded input parity uses `8e-6`.
This host scalar parity is not evidence of a device-resident adaptive control
loop or full FEM GPU scientific qualification.

The decision contract must permit an accepted step to suggest
`dt_next < dt_attempt`. It must not clamp every accepted ratio to one or
larger. A rejected attempt at `dt_min` returns typed `dt_min_exhausted`; it is
never force-accepted and never retried indefinitely. Invalid bounds, invalid
order, and nonfinite metrics fail before state mutation.

### 3.4 Geometry and stability guards

Acceptance requires all enabled guards to pass:

- finite candidate and embedded error;
- maximum pre-normalization norm defect;
- maximum spin rotation
  `acos(clamp(m_n dot m_candidate, -1, 1))`;
- embedded error;
- field-solve convergence;
- optional autonomous energy/stability diagnostic.

Normalization is not a repair for a zero, subnormal-norm, or nonfinite active
stage vector. Such a stage fails the attempt. Norm defect is measured before
normalization, and normalization of a valid candidate occurs only within the
candidate transaction.

Local error control cannot detect every explicit-stability violation. The
planner and runtime must therefore expose stiffness diagnostics, and the
scientific qualification must include a fast exchange-mode oracle and
`dt`, `dt/2`, `dt/4` convergence. For a fixed step on a FEM mesh, the planner
diagnostic is defined in Section 3.4.1.

(fixed-step-stability-limit)=

#### 3.4.1 Stability limit of a fixed step on a FEM mesh

The planner compares every fixed LLG step of a FEM plan with the stability
limit of the fastest linear wave on the resolved mesh. The limit depends on the
mesh, the material, the solver and the damping.

**Exchange.** With first-order elements and lumped volumes, the exchange field
at node $i$ and the largest angular rate of a wave with exchange alone are

```{math}
:label: eq-fem-exchange-rate
\begin{aligned}
H_{\mathrm{ex},i}&=-\frac{2}{\mu_0 W_i}\sum_j K_{ij}m_j, &
K_{ij}&=\int_{\Omega_m} A\,\nabla\varphi_i\cdot\nabla\varphi_j\,dV,\\
\omega_\mathrm{ex}&=\frac{2\gamma_0}{\mu_0}\,\rho(W^{-1}K), &
W_i&=\int_{\Omega_m} M_s\,\varphi_i\,dV .
\end{aligned}
```

The planner does not solve this eigenvalue problem. It uses an upper bound that
holds for all positive node weights $v_i$:

```{math}
:label: eq-fem-exchange-rate-bound
\rho(W^{-1}K)\le\rho(W^{-1}|K|)
\le\max_i\frac{\sum_j|K_{ij}|\,v_j}{W_i v_i}.
```

The first inequality compares a matrix with its absolute values, the second is
the Collatz–Wielandt bound of a nonnegative matrix (Horn and Johnson, Theorems
8.1.18 and 8.1.26). The planner starts with $v_i=W_i^{-1/2}$, replaces $v$ by
$W^{-1}|K|v$ 32 times and keeps the smallest value. Every pass gives a valid
bound, and more passes make it sharper.

For a tetrahedron $K_{ij}$ is exact. For a prism the planner uses six
integration points and the largest nodal $A$ of the cell. When the two triangles
of the prism are equal and parallel, this can only raise the bound. In a
distorted prism the gradients are rational functions, the six points are an
approximation, and the bound is not proven.

**Other fields.** The rate of the fastest wave is estimated as

```{math}
:label: eq-fixed-step-rate-estimate
\omega=\omega_\mathrm{ex}+\gamma_0\left(
|H_\mathrm{ext}|+2M_s+\frac{2K_\Sigma}{\mu_0M_s}\right),
```

with $K_\Sigma=|K_{u1}|+2|K_{u2}|+|K_{c1}|+|K_{c2}|+|K_{c3}|$. The term $2M_s$
is present only when the demagnetizing field is on. One $M_s$ bounds the
demagnetizing field of the wave itself, the other stands for the static field.
Near edges and corners the static field can be larger, so $\omega$ is an
estimate and not a bound.

**Limit of the solver.** A small deviation from a uniform state changes by the
factor $R(z)$ in one step, where $R$ is the amplification polynomial of the
accepted solution. The step is stable when

```{math}
:label: eq-explicit-step-stability
|R(z)|\le 1,\qquad z=\omega\,dt\,\frac{\pm\mathrm{i}-\alpha}{1+\alpha^2}
\quad\text{or, without precession,}\quad
z=-\omega\,dt\,\frac{\alpha}{1+\alpha^2}.
```

| Solver | largest $\omega\,dt$ with precession | largest $-z$ without precession |
|---|---|---|
| `heun` | root of $x^3-4\alpha x^2+8\alpha^2x=8\alpha(1+\alpha^2)$, about $2\alpha^{1/3}$ for small $\alpha$ | 2 |
| `rk23` | $\sqrt3$ | 2.5127 |
| `rk4` | $\sqrt8$ | 2.7852 |
| `rk45` | root of $\lvert R\rvert=1$: 0.997 at $\alpha=0$, 1.381 at 0.001, 1.872 at 0.01 | 3.3065 |

The values of `rk23` and `rk4` hold for every damping. The values of `heun` and
`rk45` grow with the damping, so the lowest damping of the magnet is used.
Without damping `heun` has no stable step. With precession and weak damping
`rk45` needs a smaller step than `rk4`, although its order is higher.
Overdamped relaxation and the settle steps of a hysteresis loop run without
precession. There the largest $\alpha/(1+\alpha^2)$ of the magnet gives the
limit, and each settle step is checked with its own step and damping. A loop
that sets no fixed or adaptive step is checked with the runner default of
0.1 ps.

**Decision.** In strict mode a step above the limit is refused. In extended and
hybrid mode the run goes on, and the planner note is also printed as a warning
before the stage starts. The message names the limits of all four solvers. A
step inside the limit leaves the same numbers in the provenance notes. When the
limit is not known, the step is accepted with a warning that it was not checked.
This is the case for `abm3`, without exchange, for the LLB equation, for a
consistent mass matrix, for magnetic cells other than first-order tetrahedra
and prisms, and for overdamped steps with zero damping. It is also the case for
a FEM plan with a tunnel barrier when the study is a hysteresis loop or the
solver is not `heun`, `rk4` or `rk23`: its sweep session can replace the solver
or keep the precession.

**Not included.** The estimate leaves out regional and time-dependent drives,
the field of a hysteresis loop, DMI, spin torques, thermal noise and the thermal
steps of a hysteresis supervisor. A step inside the limit can still be
inaccurate, have wrong thermal statistics or let a disturbance grow for a short
time. Adaptive steps are not checked here.

### 3.5 Atomic attempted-step transaction

An attempted step owns a private candidate state. Magnetization, physical
time, accepted-step index, effective fields, energy/torque observables,
demagnetization caches, FSAL history, adaptive history, device-residency
state, and trace counters become live together exactly once after every
acceptance condition and final refresh succeeds.

Any rejection or error restores the complete pre-attempt state. Failure after
candidate construction, during final field refresh, or during statistics
collection cannot leak a partial commit.

The native explicit FEM realization implements this boundary with a
solver-local transaction that spans backend dispatch through final statistics.
The CPU high-order magnetization is constructed in a private candidate buffer;
the live magnetization is exchanged only after the endpoint field refresh has
succeeded.  The transaction snapshots published interaction fields and
energies, demagnetization field/cache and potential warm-start state, FSAL
state, adaptive-controller state, stage-completion state, transfer/timing
counters, and accepted time/index. Cache validity belongs to the field
generation. A trial with fresh working buffers must rematerialize regional
fields, time-scaled Oersted fields and the thermal draw for that interval.
Static prescribed fields and a demagnetizing field held by the refresh policy
remain available to each trial. Rollback restores the published buffers
together with their validity, source revision and clock.
The CUDA realization additionally keeps
persistent device-to-device rollback storage for magnetization, dynamic field
components, FSAL `k0`, and Poisson solution buffers, so rollback does not depend
on an unbounded device-to-host round trip.  Device residency metadata is
committed or restored with those buffers.  Deterministic internal failpoints at
post-candidate, endpoint-refresh, and final-statistics boundaries are reserved
for native atomicity contracts and are disabled by default.

### 3.6 Demagnetization convergence

Every iterative demagnetization realization must report solver kind,
iterations, finite residual, requested absolute/relative tolerance, maximum
iterations, and converged status. A false convergence flag, nonfinite
residual, or residual above the requested bound is a typed RHS failure. The
field is not marked current or cached and cannot enter LLG, energy, or output.

### 3.7 FDM interpretation

FDM CPU AoS/SoA and CUDA FP32/FP64 consume the same public policy and scalar
decision vectors. Fixed RK23/RK45 remain fixed. Adaptive batch execution must
use each accepted `dt_next`; it may not keep an immutable initial `dt`.
Unsupported multilayer adaptive execution fails before native
materialization. FP32 capability remains separate from FP64 qualification.

The Task 7 implementation establishes fixed-versus-adaptive separation for
the CPU reference AoS/SoA paths and source-visible CUDA FP64/FP32 paths. A
versioned `fullmag_fdm_backend_create_time_policy_v2` ABI carries tolerance
mode, `atol`, `rtol`, timestep bounds, safety and growth/shrink limits, plus
optional norm and rotation guard intent without reinterpreting the legacy ABI.
Guard-enabled execution fails closed until those guards are enforced.
Adaptive v2 execution is restricted to RK23/RK45, and maximum-error mode
requires `rtol=0`. Advanced mode accepts absolute-only, relative-only, or
combined control, provided at least one of `atol` and `rtol` is positive;
incompatible intent is rejected before stepping.
Rejected attempts above tolerance at `dt_min` report
`dt_min_exhausted`; CPU behavioral tests also prove pre-attempt state is not
committed. CUDA batch orchestration consumes the accepted `dt_suggested` on
the following attempt. The legacy create symbol retains its historical
embedded-adaptive proportional controller, including the absence of a ratio
clamp beyond the historical timestep bounds.

This is implementation and contract evidence, not scientific qualification.
The managed `verify-fdm-time-domain-native-contract` gate compiles the native
FDM library, including the RK23/RK45 CUDA FP64 and FP32 translation units, and
runs the v2 ABI/source contract. It does not execute trajectory parity on GPU
hardware, so no CUDA FP64 or FP32 runtime qualification claim follows.
The canonical scalar decision has one backend-neutral native owner used by
FEM and FDM. FDM CPU mirrors and tests the same immutable q=2/q=4 vectors,
accepted-error PI history, startup rule, accepted shrink, zero-error growth
limit, and terminal floor failure. Device guard enforcement and complete
attempt-trace evidence remain later work. Multilayer adaptive intent remains unsupported and
fails closed for both maximum-error and advanced modes before native
materialization.

### 3.8 FEM interpretation

FEM CPU/MFEM and FEM GPU/CUDA use separate performance realizations but the
same equations, tolerance modes, scalar decision semantics, attempt reasons,
and artifact schema. Error, norm, rotation, and nonfinite reductions are
node/block based; GPU reductions remain device-resident until bounded scalar
results are copied to the host. `order_est` comes from the selected RK
tableau. Error and guard reductions include active magnetic nodes only;
nonmagnetic shared-domain/airbox nodes cannot create a zero relative scale or
otherwise influence acceptance.

The legacy `fullmag_fem_adaptive_config` layout and
`fullmag_fem_backend_create` symbol remain unchanged. Guard-capable callers use
`fullmag_fem_adaptive_config_v2`, whose `abi_version` and `struct_size` precede
the complete legacy base plus optional norm/rotation guards, together with
`fullmag_fem_backend_create_v2`. A stale version or size fails before any v2
field is interpreted; the legacy entrypoint never reads the v2 tail.

(planned-tangent-plane-weak-form)=

### 3.9 Stiff tangent-plane time-integration lane

The existing `tangent_plane_implicit` relaxation algorithm is not a physical
time integrator: its step is an energy-search scale, it omits the full
precessional LLG operator, and it advances no physical clock. It must not be
advertised as a stiff time-domain solver.

The approved design selects the normalized first-order theta-tangent-plane
method with `theta = 1` as the intended first production scheme. Once
implemented, it will be selected explicitly as `integrator="tangent_plane"`
and use a fixed physical `fix_dt`. Adaptive control and switching from an
explicit method are not part of this lane.

Let `V_h` be the vector P1 magnetic finite-element space and

\[
K_h(m_h^n)=\{\phi_h\in V_h:\phi_h(z)\cdot m_h^n(z)=0
\text{ at every active magnetic node }z\}.
\]

The step first evaluates every non-exchange field and every direct torque at
the accepted state `(m_h^n,t_n)`. It then finds a tangent velocity
`v_h^n in K_h(m_h^n)`, with SI unit `1/s`, such that for every
`phi_h in K_h(m_h^n)`:

```{math}
:label: eq-tangent-plane-weak-form
\begin{aligned}
&\int_{\Omega_m}\mu_0 M_s
  \left[\alpha v_h^n+m_h^n\times v_h^n\right]\cdot\phi_h\,dV\\
&\quad+2\gamma_0\theta\Delta t
  \int_{\Omega_m} A\,\nabla v_h^n:\nabla\phi_h\,dV\\
&=-2\gamma_0\int_{\Omega_m}A\,\nabla m_h^n:\nabla\phi_h\,dV
 +\gamma_0\int_{\Omega_m}\mu_0 M_s
  H_{\mathrm{other}}(m_h^n,t_n)\cdot\phi_h\,dV\\
&\quad+\int_{\Omega_m}\mu_0 M_s
  \left[\alpha\tau_{\mathrm{nc}}^n
  +m_h^n\times\tau_{\mathrm{nc}}^n\right]\cdot\phi_h\,dV .
\end{aligned}
```

Here `H_other = H_eff - H_ex`; it includes enabled demagnetization, Zeeman,
anisotropy, DMI, Oersted, magnetoelastic, thermal, and regional-drive fields.
All of those terms are explicit in this first-order lane. A direct torque is
already expressed as a contribution to `dm/dt`, which is why its Gilbert-form
right-hand side is `alpha*tau_nc + m cross tau_nc`. No field or torque may be
counted in both terms. Elementwise `A`, nodal/elementwise `Ms`, and nodal
`alpha` use the same material quadrature policy as the production FEM field
operators. Nonmagnetic airbox degrees of freedom are excluded from `V_h` and
the tangent solve.

After the linear solve, active nodal values are retracted once:

```{math}
:label: eq-tangent-plane-retraction
m_h^{n+1}(z)=
\frac{m_h^n(z)+\Delta t\,v_h^n(z)}
{\left|m_h^n(z)+\Delta t\,v_h^n(z)\right|}.
```

The planned method is first-order in physical time. With `theta=1`, exchange
is implicit; qualification must establish whether the implemented lane avoids
an explicit `dt proportional to h^2` exchange-stability restriction. Explicit
local/nonlocal interactions can still impose accuracy or stability
restrictions, so the method is not intended to be an unconditionally stable
solver for every enabled model. Dense output is not part of this contract.
The planned runtime shortens a step to land exactly on an output event or
rejects an incompatible fixed clock; it does not interpolate this method as
if it were RK45.

The planned tangent system is nonsymmetric because of the gyrotropic
`m cross v` block. Its proposed CPU solver is MFEM/Hypre GMRES with an
exchange-plus-damping symmetric proxy preconditioner. Proposed defaults are
relative residual `1e-10`, absolute residual `0`, maximum `500` iterations,
and restart dimension `50`. A future implementation must check the achieved
finite true residual, iteration count, requested limits, and convergence flag
after every solve. Reaching the iteration limit, a nonfinite residual, or a
residual above the requested bound must fail the attempted step. These values
are intended as typed resolved configuration and provenance; changing them
would require a new qualification identity. A future public expert override
must be added as a typed object, not an unvalidated JSON escape hatch.

One attempted step is a transaction. The old magnetization, time, fields,
demagnetization cache and potential, direct-torque state, solver diagnostics,
and output counters remain live until the tangent solve, retraction, endpoint
field refresh, norm/finite checks, energy evaluation, and statistics all
succeed. Any failure restores all pre-attempt state. Autonomous energy is a
qualification diagnostic: exchange-only theta=1 must dissipate within the
linear-solve/roundoff budget, while explicit non-exchange terms are required
to converge under `dt`, `dt/2`, and `dt/4`; an energy increase is never hidden
by normalization.

The planned CPU implementation location is
`backends/fem/cpu/mfem/integrators/tangent_plane/`; planned backend-neutral
scheme configuration and diagnostics belong under `backends/fem/core/`. The
planned GPU implementation location is
`backends/fem/gpu/cuda/integrators/tangent_plane/`. These physical-time source
paths are not present in the current checkout and neither lane is implemented
or qualified. Any future GPU implementation must use device-resident state and
must not call the CPU implementation or fall back to it. The existing
`run_tangent_plane_implicit_step()` remains an energy minimizer and is not
physical-time evidence.

### 3.10 Hybrid interpretation

Hybrid execution is unsupported until it can preserve the complete timestep
policy, transaction, trace, and convergence contracts across the boundary.
It must fail closed rather than silently drop adaptive intent.

(implementation-mapping)=

## 4. API, IR, planner, runtime, and artifacts

(python-api)=

### 4.1 Python API surface

Both module-level `solver(...)` and `StudyBuilder.solver(...)` expose:

- `integrator`;
- `fix_dt`;
- `dt_initial`, `dt_min`, `dt_max`, `max_err`;
- `gamma` or `g` under the existing mutual-exclusion convention;
- advanced `adaptive_timestep` where already supported.

`integrator="tangent_plane"` accepts `fix_dt` and rejects every adaptive knob.
It is FEM-only. The intended first qualification target is strict FP64 CPU,
followed by a separately qualified strict FP64 GPU realization. FDM, FP32,
and hybrid execution, plus multilayer configurations that cannot assemble the
documented material weak form and unsupported direct-torque combinations, fail
during validation or planning before native materialization.

Canonical script export emits `fix_dt` for fixed mode and the four adaptive
names for maximum-error mode. It never reconstructs adaptive intent as a
fixed `dt`. Import/export and UI/scene round-trips preserve omitted
`dt_initial` losslessly.

(problem-ir)=

### 4.2 ProblemIR representation

`DynamicsIR` retains the mutual exclusion between `fixed_timestep` and
`adaptive_timestep`. Adaptive IR preserves:

- nullable requested `dt_initial`;
- finite positive `dt_min` and `dt_max` with ordered bounds;
- either `max_error` mode or advanced `atol/rtol` mode;
- safety and growth/shrink limits;
- optional norm and spin-rotation guards.

Deserialization of an explicit `dt_initial == dt_min` preserves that explicit
value. Missing or `null` remains omitted. Legacy payload migration is
deterministic and cannot infer intent from floating-point equality.

The integrator vocabulary adds the explicit `tangent_plane` family without
reusing `RelaxationAlgorithmIR::TangentPlaneImplicit`. Its fixed timestep and
gyromagnetic convention remain in `DynamicsIR`; requested/resolved stiff
scheme, `theta`, field splitting, linear-solver policy, temporal order, and
qualification identity are typed planner/runtime provenance. Unknown scheme
versions or a request that would drop any of these semantics fail closed.

### 4.3 Planner and capability matrix

Planner validation occurs before backend materialization. It rejects illegal
fixed/adaptive combinations, unsupported integrators, dropped guards or
tolerances, unsupported multilayer/hybrid adaptive execution, and forced
device/precision lanes without the required capability.

For LLG time evolution, the planner keeps `integrator="auto"` in ProblemIR.
It resolves the method once, before the first step. FDM uses RK45. FEM CPU
and GPU use RK23 only when all these conditions hold.

- The step is adaptive, with `atol + rtol` (or `max_err`) of at least
  $10^{-6}$. Exchange and demagnetization are active. Each Runge–Kutta
  stage uses the field for its own magnetic state.
- The material of every magnet has scalar Gilbert damping
  $0 < \alpha \le 0.01$. No nodal field, parameter field or enabled region
  overrides damping. Unused catalog materials do not count.
- Each magnet declares an enabled absorbing layer on its own faces. The
  layer must apply to the object without a region mask, and its maximum
  damping must be above 0.01. This damping does not enter the bulk test.
- The model has no thermal noise, spin torque, spin or charge transport,
  tunnel barrier, external circuit, exchange bias, mechanics or
  inter-object coupling. A microwave antenna field is allowed.

Other FEM LLG time runs use RK45 for `auto`. An explicit method takes
precedence. Relaxation, hysteresis and LLB keep their own rules. A pause
or a change in the initial magnetization cannot change this decision.

The cutoff is a planning choice. For a stability-limited trajectory, RK23
can use fewer field solves per unit of physical time. When the error
estimate limits the step, RK45 can take longer steps and finish sooner.
The paired runs behind this rule used `max_err=1e-6`. Below that limit
there is no measurement, so `auto` keeps RK45.
Check both methods at the same tolerance on the same mesh. Compare field
solves, retries, elapsed time and the observable of interest. For a free
wall, compare the fitted frequency and decay time with the same fit window.

Capability rows are separate for explicit fixed, explicit adaptive, and stiff
time-domain integration, with backend, device, precision, supported guards,
demag realization, validation scope, and status. A narrow fixture cannot
promote a broad production claim.

(round-trip-and-failure-semantics)=

### 4.4 Requested and resolved provenance

Provenance stores typed requested and resolved policies, not a lossy string.
For adaptive mode it records requested nullable `dt_initial`, resolved first
`dt`, resolution reason `explicit` or `dt_min_default`, bounds, tolerance
mode, estimator order, controller parameters, guards, backend, device,
precision, and capability/qualification identity.

Canonical round-trips preserve requested intent.
They record resolved execution separately. Validation errors reject invalid or
lossy policies before materialization, and unsupported combinations fail closed.

### 4.5 Runtime telemetry and artifacts

Attempt telemetry is bounded and solver-owned. Each attempt produces exactly
one record containing at least:

```text
attempt, t, dt_attempt, eta, norm_defect, max_rotation,
decision, reason, dt_next, demag_iterations, demag_residual
```

Native FEM publishes the latest step trace through the versioned
`fullmag_fem_backend_solver_attempt_count_v1` and
`fullmag_fem_backend_copy_solver_attempts_v1` ABI symbols. The v1 record
remains frozen for compatibility; the additive
`fullmag_fem_backend_copy_solver_attempts_v2` record additionally carries the
executed error-norm type, active-node count, active measure, normalization
denominator, maximum scaled error, and weighted RMS. The trace capacity is 64
records, which is greater than the canonical 50-rejection budget plus the
accepted attempt. Capacity exhaustion fails the step; records are never
silently truncated. A failed outer step transaction restores the previously
published trace together with solver state.

For maximum-error mode, accepted-step telemetry converts `eta` back to the
absolute embedded vector error `eta * max_err`, so live `Error` and `MaxError`
have identical semantics. For advanced `atol + rtol` mode the scalar `eta`
remains the authoritative acceptance metric and no misleading absolute
`MaxError` comparison is published.

Required run artifacts are:

- `solver_config.json` for requested/resolved configuration and runtime
  fingerprint;
- `solver_attempts.csv` for every accepted/rejected attempt;
- `solver_steps.csv` for committed state, energy terms, torque/RHS, solve
  counts, and accepted `dt`;
- `qualification.json` for analytic expectations, measured errors/orders,
  parity budgets, and pass/fail.

For `tangent_plane`, step telemetry additionally records `theta`, linear
solver kind, preconditioner kind, requested relative/absolute residual,
achieved true residual, iteration count, convergence, tangent-constraint
leakage, maximum retraction norm defect, and autonomous energy change. The
Control Room exposes these as read-only solver diagnostics through the
existing resource-first diagnostics path; no component invents a second
solver policy or estimates convergence from wall-clock progress.

Artifact creation alone writes `qualification.json` with status
`not_evaluated`. Only the dedicated scientific qualification gate may replace
that state with pass/fail evidence.

Fixed-step FDM CUDA relaxation must compute its due `CONTROL` statistics
from the accepted endpoint, including the torque in A/m used by the stop
criterion. This applies to RK23 in both storage precisions as well as other
fixed-step integrators. A metadata-only sample with zero-initialized torque
is not evidence of equilibrium and must not satisfy torque confirmation.
The statistics stride remains explicit; this requirement does not enable
full energy reductions or alter adaptive integration. The October 24, 2026
repair is a correction to observation and stopping, not a new scientific
qualification of RK23.

Attempt trace is not a coalesced table-autosave observable. Output samples do
not redefine internal steps and may be interpolated only under an explicitly
documented dense-output contract.

### 4.6 Artifact-bound validation state and energy balance

The LLG timestep validation state is owned by
`benchmarks/fem-llg/qualification-registry-v1.json`. Its exact vocabulary is
`unvalidated`, `algebra_validated`, `physics_validated`, and
`production_qualified`. A registry row is selected only by the complete tuple

```text
capability ID, qualification ID, backend, device, precision,
integrator, timestep policy
```

and a promotion additionally binds `artifact_sha256`,
`runtime_source_inputs_sha256`, `validated_scope`, `validated_at`, and the
validator schema. Missing rows, stale or mismatched hashes, dirty runtime
sources, incomplete evidence, or absent prerequisite gates resolve to
`unvalidated`. An engine name, executable capability, or qualification ID is
never evidence by itself. FEM single precision cannot be promoted by the
current registry. The initial registry intentionally leaves every lane
`unvalidated` until fresh managed CPU, GPU, and parity artifacts carry the
exact source-provenance schema and pass the registry validator.

Every physics qualification artifact declares one energy-balance class and
its exact validator:

| `energy_balance_kind` | Required validator | Acceptance contract |
|---|---|---|
| `undriven_dissipative` | `undriven_dissipative_energy_balance.v1` | $\Delta E \le \varepsilon_E$ |
| `externally_driven` | `externally_driven_power_balance.v1` | $|\Delta E-W_\mathrm{source}+E_\mathrm{diss}|\le\varepsilon_E$ |
| `spin_torque_driven` | `spin_torque_power_balance.v1` | $|\Delta E-W_\mathrm{source}-W_\mathrm{nc}+E_\mathrm{diss}|\le\varepsilon_E$ |

Here all energies and works are in joules and `epsilon_E` is the recorded
discretization, field-solve, and energy-evaluation budget. The driven
validators require explicit source work and dissipated energy. The spin-torque
validator additionally requires the nonconservative-work term. If a backend
does not publish those observables, that scope remains unqualified; it is not
tested with the autonomous monotonic-energy rule. CPU/GPU parity requires the
same energy-balance class and validator on both lanes.

### 4.7 Kontrole na granicy kroku i przy kwalifikacji

Dla jawnych par RK23 i RK45 o akceptacji decyduje maksimum lokalnych
wartości $\eta_i$ na aktywnych, swobodnych stopniach swobody w obu
politykach tolerancji. RMS pozostaje miarą diagnostyczną. Skalę względną
i defekt normy liczymy przed projekcją kandydata wysokiego rzędu.
Podetap na końcu przedziału dochodzącego do skoku pola używa granicy
lewostronnej. Obserwacja po zatwierdzeniu i pierwszy podetap następnego
przedziału używają wartości prawostronnej. Takiej pochodnej końcowej
nie wolno ponownie użyć jako FSAL po zmianie pola. Zegar pozostaje w s.
Koniec przedziału nie przesuwa się pod wpływem dolnego ograniczenia kroku.
Wyjątek RK45 z §3.3 dotyczy wyłącznie końca fizycznego etapu.

Granice impulsu są zdarzeniami fizycznymi. Tolerancja używana do łączenia
terminów zapisu nie może usuwać tych granic. Gdy planista wyznaczył krok
$h=t_b-t_n$ do granicy $t_b$, podetapy końcowe i odczyt stanu muszą
rozpoznać tę samą granicę również wtedy, gdy suma zmiennoprzecinkowa
$t_n+h$ różni się od $t_b$ o jedną jednostkę ostatniego miejsca.
Przy ponowieniu z krótszym krokiem obowiązuje jego rzeczywisty koniec.
Wartości funkcji pola dla chwil sąsiadujących ze skokiem pozostają
rozróżnialne. W teście sprawdzamy pole po obu stronach skoku i zachowanie
magnetyzacji w przedziale bez pola.

Odczyt $\max_i |d\mathbf m_i/dt|$ w s⁻¹ w danym stanie i czasie obejmuje
te same momenty i ograniczenia co pierwszy podetap. Aktualizacja wartości
chwilowej podczas odczytu nie może przesuwać stanu transportu, historii
integratora ani indeksu losowania.

Pauza między przyjętymi krokami w tej samej sesji zachowuje pole, zegar,
propozycję następnego kroku w s, ostatni błąd regulatora i stan generatora
szumu. Ponowienie odrzuconej próby dotyczy tego samego losowania.
Wznowienie korzysta z kolejnego przedziału. Czas raportowany lokalnie
przez solver dodajemy do czasu sesji tylko raz. Przy utracie kontekstu
sam zapis magnetyzacji nie wystarcza do wiernego wznowienia.
Testy rozdzielają adaptacyjną LLG bez szumu i termiczną LLG według
[0406](0406-thermal-noise.md). Zakaz adaptacyjnego kroku termicznego
dla FDM i FEM GPU pozostaje w mocy. Rozpoczęcie następnego etapu oraz
odtworzenie procesu po awarii mają osobne procedury.

W kwalifikacji FEM FP64 dla stałego pola $H_z=8\cdot10^5$ A/m,
$\gamma_0=2{,}211\cdot10^5$ m/(A·s), $m(0)=(0{,}6,0,0{,}8)$
i $t=2$ ps sprawdzamy wektor, normę, fazę i tłumienie z końcowego $m$.
Dla $\phi=\gamma_0 H_z t/(1+\alpha^2)$ współrzędna
$m_z=\tanh(\operatorname{atanh}(0{,}8)+\alpha\phi)$,
a $m_x+i m_y=\sqrt{1-m_z^2}\exp(i\phi)$.
Miary błędu i rozproszona energia są nieujemne. Walidator odtwarza resztę
z pracy i energii w J według §4.6. Sprawdza osobno budżet fizyczny
i zgodność deklaracji w granicach zaokrąglenia arytmetyki FP64.

Zakres dowodu obejmuje makrospinę, mod wymiany, szybki mod i przejście
Relax → Run. W formacie v1 mod wymiany sprawdza stały krok i rząd
zbieżności. Pozostałe trzy próby, w tym bilans energii po relaksacji,
dotyczą kroku adaptacyjnego. Tego bilansu nie przenosimy na stały krok.
Dla próby bez pracy źródeł zmiana energii i jej budżet w podsumowaniu
muszą odpowiadać tym samym danym w Relax → Run. Wymagamy dodatniego
kroku oraz jednostkowych wektorów w czterech węzłach przed i po kroku
z tolerancją normy $10^{-10}$.
Promocja wymaga związania zakresu, bramek i tożsamości
wejść runtime z zawartością sprawdzonego artefaktu. Skrót snapshotu
źródeł i skrót wejść runtime identyfikują odrębne zbiory danych.
Sam nagłówek lub porównanie dwóch wyników nie stanowi kwalifikacji.
Na GPU sprawdzamy też wykonanie wymaganych operacji dla planu przekazania
stanu. Stanu kwalifikacji nie podnosimy bez pełnego dowodu.

### 4.8 Zakres kwalifikacji algebraicznej RK45

Dziesięć wpisów obejmuje stały i adaptacyjny krok dla FEM CPU i GPU FP64
oraz FDM CPU FP64, CUDA FP64 i CUDA FP32. W tej próbie
$\mathbf m(0)=(1,0,0)$, $\alpha=0{,}1$, $M_s=8\cdot10^5$ A/m,
$H_z=8\cdot10^5$ A/m i $\gamma_0=2{,}211\cdot10^5$ m/(A·s).
Wyłączamy pozostałe oddziaływania. Dla
$\omega=\gamma_0 H_z/(1+\alpha^2)$ i $T=1{,}6/\omega$ rozwiązanie ma postać

$$
\mathbf m(t)=\left(
\frac{\cos(\omega t)}{\cosh(\alpha\omega t)},
\frac{\sin(\omega t)}{\cosh(\alpha\omega t)},
\tanh(\alpha\omega t)
\right).
$$

Energia Zeemana wynosi $E_Z=-\mu_0 M_s V H_z m_z$ w J. Objętość $V$
to $(2\,\mathrm{nm})^3$ dla komórki FDM lub $(12\,\mathrm{nm})^3/6$
dla czworościanu FEM. Wykonujemy ten sam przypadek na CPU i GPU.
Dla stałego kroku sprawdzamy $T/N$ przy $N=4,8,16$ w FP64
i $N=1,2,4$ w FP32. W FP32 drobniejszy podział zaciera rząd metody
przez błąd zaokrąglenia. Powyżej progu zaokrągleń wymagamy
$\log_2(e_N/e_{2N})\geq4$ dla błędu wektora $e_N$ na końcu przedziału.
Osobno sprawdzamy dokładne warunki rzędu 5 i 4 obu formuł Dormanda–Prince'a.
Krok adaptacyjny startuje od $T/2$ i musi wykazać odrzucenie próby.
Progi dla normy, energii i błędu końcowego określa
[walidator pomiaru](../../scripts/validate_llg_rk45_lane_evidence.py).

Przed promocją wymagamy jednego kompletnego zestawu pomiarów, zgodności
ze źródłami na początku i na końcu przebiegu, zgodności identyfikatora
kompilacji w pomiarach oraz porównania CPU/GPU. Pomiary ze zmodyfikowanego
drzewa służą wyłącznie diagnostyce. Wpis `algebra_validated` obejmuje
współczynniki, zbieżność i tę próbę makrospinową. Osobnej weryfikacji
wymagają niejednorodne konfiguracje oddziaływań, pełny zakres fizyki
oraz wydanie produkcyjne. Archiwalny wynik pozostaje czytelny po zmianie
kodu. Przypisanie go do wykonywanego programu wymaga zgodności źródeł,
artefaktu i konfiguracji kompilacji. Skrót konfiguracji obejmuje obraz
narzędzi, architekturę CUDA, profil i flagi kompilatorów przekazane
zarządzanej recepcie. Recepta Make i jej powłoka wchodzą do skrótu
źródeł. Test zgodnej kompilacji z zakwalifikowanym zestawem wymaga
rozpoznania wszystkich dziesięciu wpisów. Zmiana flag lub architektury
unieważnia ich zastosowanie do nowego programu.

### 4.9 Krótka odpowiedź dynamiczna RKKY

Dla dwóch warstw o grubości 2 nm i przekładki 1 nm używamy energii
powierzchniowej z [noty 0104](0104-material-regions-parameter-fields-and-interface-couplings.md).
W parze o $\mathbf m_1=(1,0,0)$ i $\mathbf m_2=(0{,}6,0{,}8,0)$
współczynnik $J_1+2J_2(\mathbf m_1\cdot\mathbf m_2)$ jest ujemny dla
$J_1=-0{,}5$ i $J_2=-0{,}1$ mJ/m². Znak precesji wymaga początkowego
wzrostu średniej składowej $m_{1z}$ i spadku $m_{2z}$. Próbę RK4
z 12 krokami po $2^{-47}$ s zestawiamy z przebiegiem o $J_1=J_2=0$.
Porównujemy przyrost, wektory końcowe i energię na CPU i GPU osobno
w obrębie każdej dyskretyzacji. Ten test nie określa dokładności map
przestrzennych sprzężenia ani długookresowej dynamiki przełączania.

(validation)=

## 5. Validation strategy

### 5.1 Unit and contract checks

- fixed/adaptive API exclusivity and lossless serialization;
- omitted, equal-to-minimum, and explicit `dt_initial` resolution;
- finite/range validation for every controller parameter;
- shared RK23/RK45 order-aware controller golden vectors;
- accepted shrink and typed `dt_min_exhausted`;
- zero/subnormal/NaN/Inf stage injection and full rollback;
- demag nonconvergence rejection for CPU, periodic, GPU, and hybrid solves;
- exact trace replay of controller decisions.

The managed LLG test compares even the floating-point attempt fields and final
state bit for bit within one lane. Its FEM qualification processes use one host
thread for OpenMP and BLAS to fix reduction ordering. This does not change the
production thread policy, prove multithreaded reproducibility or require
bitwise equality between CPU and GPU.

### 5.2 Analytical checks

1. Macrospin in constant field: verify precession frequency, damping envelope,
   and norm for `alpha = 0.1, 1, 10`.
2. Periodic exchange eigenmode: verify frequency, decay, and expected temporal
   order under `dt`, `dt/2`, `dt/4`.
3. Fast linear exchange mode from the audit: a decaying exact mode must not be
   accepted as a growing numerical mode.
4. Autonomous relax-to-run: verify state handoff, fresh fields, run-clock
   semantics, and energy descent within the computed error budget.
5. Tangent-plane macrospin: verify nonzero precession, Gilbert damping envelope,
   first-order convergence, and distinction from the relaxation minimizer.
6. Tangent-plane periodic exchange eigenmode: verify first-order common-time
   convergence, decay, and absence of the explicit `dt proportional to h^2`
   stability failure across the checked mesh/timestep matrix.
7. Tangent-plane failure injection: prove linear-solve nonconvergence,
   endpoint-refresh failure, and final-statistics failure restore the complete
   pre-attempt state.
8. Stability limit of a fixed FEM step: compare the exchange bound with the
   exact largest eigenvalue. It is $16A/(M_s a^2)$ for one right tetrahedron
   with three edges $a$, and $4A/(M_s h^2)$ for one flat straight prism of
   height $h$. Compare the solver limits with the exact roots of $|R|=1$.

### 5.3 Cross-backend checks

- FDM CPU double as structured-grid reference against CUDA double;
- FEM CPU FP64 before FEM GPU FP64;
- common-time trajectory, energy, torque, accepted-step trace, and demag
  residual comparisons;
- no forced-device fallback;
- FP32 remains unqualified until separate budgets pass.

### 5.4 Production fixture

The reduced periodic-antidot fixture must use a repository-owned,
deterministic mesh asset and preserve periodic `x/y`, open `z`,
`periodic_airbox_k0`, material parameters, field, and strict relaxation
certificate from the audited case. Geometry/mesh reduction requires an
explicit checked-in definition; it must not be invented by a test harness.

The approved reduced fixture is
`examples/assets/fem_periodic_antidot_llg_qualification.mesh.json`, with
SHA-256
`087b87f922c17b1200d7adc4011721f34e7998b1939907677a06e0df6ab35540`.
Its checked-in problem manifest records the complete reduction rule. The
shared-domain mesh has 1781 nodes, 8530 tetrahedra, 1769 magnetic tetrahedra,
6761 air tetrahedra, 623 magnetic nodes, and 384 certified periodic node
pairs. The physical cell is `80 nm x 80 nm x 8 nm`, the central hole radius is
`10 nm`, and the full periodic-airbox extent is `80 nm x 80 nm x 72 nm`.
Region marker 0 is air, marker 1 is the magnetic body, and marker 2 is the
conformal magnetic refinement region. Changing any count, marker, extent,
periodic certificate, or asset hash creates a different fixture and requires
review rather than silently updating the validator.

The production relax-to-run gate uses `alpha=10`, `g=2.115`, an external
field of `10 mT` along `+x`, strict projected-gradient BB relaxation to
`max_torque <= 500 A/m`, and RK45 with explicit `dt_initial=1e-15 s`,
`dt_min=1e-16 s`, `dt_max=1e-14 s`, and `max_err=1e-6`. The run advances one
common physical interval of `1e-15 s`. CPU and GPU must each prove a bitwise
exact persisted `relax.m_final -> run.m_initial` transfer; normalization may
not perturb an already-unit FP64 continuation state. The GPU lane must execute
CUDA RK kernels and device Hypre Poisson with fallback forbidden.

### 5.5 Managed gates

The canonical native FEM gate must build and run the adaptive controller and
LLG RHS contracts in addition to the existing explicit-RK targets. Separate
managed recipes qualify exact relax-to-run energy descent and, later, the CPU
and GPU stiff lanes. Host-only builds are diagnostics, not production proof.

The explicit-FEM qualification recipe writes a machine-readable
`qualification.json`; a zero exit status without that validated artifact is
not qualification. The first lane is FEM CPU FP64 and uses the production C
ABI, RK stepper, field assembly, energy evaluation, and state transfer:

- a uniform P1 tetrahedron in a constant `+z` field, initially
  `m=(0.6,0,0.8)`, is integrated with RK45 for
  `alpha={0.1,1,10}` and compared with the exact Gilbert macrospin solution
  `m_z=tanh(atanh(m_z0)+lambda*t)`,
  `phi=phi0+omega*t`, where
  `omega=gamma_mu0*H/(1+alpha^2)` and `lambda=alpha*omega`;
- a non-constant transverse eigenvector of the production P1 exchange
  operator is measured from the operator itself, then its small-amplitude
  frequency, decay, and RK45 temporal order are checked at common physical
  times for `dt`, `dt/2`, and `dt/4`;
- the fastest measured exchange mode is launched with an intentionally large
  adaptive first proposal; acceptance is forbidden while its amplitude grows
  relative to the analytically decaying envelope;
- direct minimization followed by RK45 on the same backend handle proves exact
  state ownership, zero physical run clock before the first RK attempt, fresh
  endpoint fields, converged demag where enabled, and autonomous energy descent
  within the recorded numerical budget.

The GPU FP64 lane must consume the same checked-in inputs and analytic
expectations, compare at common physical times, and prove strict device
execution without fallback. It may have device-specific numerical budgets but
must not replace the CPU oracle or silently reduce the fixture. FP32 remains a
separate unqualified capability.

The managed production evidence is generated by
`verify-fem-llg-time-domain-qualification-production` for the analytic
fixtures and `verify-fem-llg-periodic-antidot-qualification-production` for
the production mesh/runtime path. The latter independently validates CPU and
GPU artifacts and then compares the post-relax LLG increment at the common
physical time. It publishes the sign and magnitude of each lane's energy
change, demag residual, controller eta, PBC seam diagnostics, and
`m`/`H_demag`/`demag_phi` snapshots. Independently relaxed CPU/GPU endpoints
are not asserted bitwise equal; parity applies to the subsequent common-time
increment, while each relaxation must independently hold a strict certificate.

## 6. Completeness checklist

- [ ] Python API
- [ ] ProblemIR
- [ ] planner and capability matrix
- [ ] requested/resolved provenance
- [ ] FDM CPU
- [ ] FDM CUDA FP64
- [ ] FDM CUDA FP32 qualification
- [x] FEM CPU explicit
- [x] FEM GPU explicit FP64
- [ ] FEM GPU explicit FP32 qualification
- [ ] stiff FEM CPU time-domain integrator
- [ ] stiff FEM GPU time-domain integrator
- [ ] hybrid backend
- [ ] OpenAPI and Control Room
- [x] solver attempt/step artifacts
- [x] explicit FEM analytical and CPU/GPU FP64 qualification
- [x] canonical documentation contract

(limitations)=

## 7. Known limits and deferred work

- This note freezes the stiff-lane requirements but does not declare an
  implicit scheme qualified before its separate publication-level discrete
  formulation and RED fixtures exist.
- Energy monotonicity is not a pathwise invariant for explicitly driven,
  spin-torque, or stochastic runs; provenance must identify those exceptions.
- Explicit adaptive RK remains stability-limited even after local-error and
  geometry guards are corrected.
- Exact dense output is method-specific and remains unavailable unless
  implemented and qualified.
- The approved reduced periodic-antidot fixture qualifies the explicit FEM
  FP64 path only; it does not qualify FP32 or the stiff tangent-plane lanes.

(scientific-bibliography)=

## 8. References

- MuMax3 API, adaptive timestep variables and fixed-step override:
  `https://mumax.github.io/api.html`
- COMSOL time-dependent solver reference, used only as a solver-semantics and
  observability comparison:
  `https://doc.comsol.com/6.4/doc/com.comsol.help.comsol/comsol_ref_solver.36.139.html`
- R. A. Horn and C. R. Johnson, *Matrix Analysis*, 2nd ed., Cambridge
  University Press (2013), DOI:
  [10.1017/CBO9781139020411](https://doi.org/10.1017/CBO9781139020411).
- E. Hairer and G. Wanner, *Solving Ordinary Differential Equations II: Stiff
  and Differential-Algebraic Problems*, 2nd ed., Springer (1996), Section IV.2,
  DOI: [10.1007/978-3-642-05221-7](https://doi.org/10.1007/978-3-642-05221-7).
- Local MuMax3 source: `external_solvers/3/engine/`
- Local TetraX source: `external_solvers/TetraX/`

(source-code-index)=

## 9. Source Code Index

| Repository path | Symbol | Responsibility |
|---|---|---|
| `crates/fullmag-runner/src/time_events.rs` | `native_fem_fixed_event_dt` | Recover the fixed FEM grid and clip each interval to the next event. |
| `crates/fullmag-runner/src/schedules.rs` | `next_deadline` | Align a rounded FEM output deadline with the end of the stage. |
| `crates/fullmag-runner/src/time_events.rs` | `coalesce_native_fem_events` | Prefer the drive edge when an output tick rounds to a nearby time. |
| `crates/fullmag-runner/src/time_events.rs` | `native_fem_event_end` | Stop at the in-stage edge when only rounding separates it from the end. |
| `crates/fullmag-runner/src/time_events.rs` | `native_fem_physical_event_dt_with_terminal` | Keep adaptive intervals within bounds at a sample, drive edge or stage end. |
| `crates/fullmag-runner/src/interactive_runtime.rs` | `native_interactive_fem_dt` | Use the same event grid and step limits during interactive FEM runs. |
| `crates/fullmag-runner/src/interactive_runtime.rs` | `waveform_origin` | Keep the stage-local drive clock through a pause. |
| `crates/fullmag-runner/src/time_events.rs` | `native_fem_next_dt` | Select the next proposal after an adaptive FEM output step. |
| `backends/fem/cpu/mfem/integrators/rk_stage_rhs.cpp` | `evaluate_rk_stage_rhs` | Compose FEM CPU effective fields, LLG contribution, and enabled direct-torque terms for an RK stage. |
| `backends/fem/gpu/cuda/integrators/rk/rk_rhs_runtime.cu` | `gpu_rk_compute_rhs_for_magnetization` | Compose the FEM GPU effective-field, LLG, and direct-torque RHS for an RK stage. |
| `backends/fem/cpu/mfem/interactions/effective_field.cpp` | `compute_effective_fields_for_magnetization` | Assemble the FEM CPU effective field consumed by the time integrator. |
| `backends/fem/gpu/cuda/integrators/rk/rk_rhs_runtime.cu` | `gpu_rk_compute_effective_field_for_magnetization` | Assemble the FEM GPU effective field for a magnetization state. |
| `backends/fem/cpu/mfem/integrators/adaptive_dt.cpp` | `compute_adaptive_error_norm` | Compute the maximum active-node scaled embedded error. |
| `native/include/fullmag_adaptive_step_decision.hpp` | `decide` | Implement the shared order-aware scalar adaptive timestep decision. |
| `crates/fullmag-plan/src/fem_step_limit.rs` | `check_fixed_step` | Compare a fixed FEM step with the estimated stability limit, then refuse it or warn. |
| `crates/fullmag-plan/src/fem_step_limit.rs` | `fastest_wave` | Estimate the largest angular rate from exchange, applied field, demagnetizing field and anisotropy. |
| `crates/fullmag-plan/src/fem_step_limit.rs` | `field_bound` | Compute the upper bound of the exchange eigenvalue. |
| `crates/fullmag-ir/src/study.rs` | `AdaptiveTimeStepIR` | Preserve requested adaptive-timestep policy in ProblemIR. |
| `crates/fullmag-ir/src/validation.rs` | `validate_adaptive_timestep` | Reject invalid adaptive settings and incompatible integrators. |
| `crates/fullmag-cli/src/orchestrator/llg_pause.rs` | `PausedLlg` | Zachowanie etapu i planu wraz z tożsamością właściwego solvera podczas pauzy. |
| `crates/fullmag-cli/src/orchestrator/llg_pause.rs` | `PausedFixedFem` | Preserve the active fixed-step FEM stage and its sampling origin. |
| `crates/fullmag-cli/src/diagnostics.rs` | `diagnose_initial_backend_plan` | Warn when a fixed-step CPU resume restarts a held field interval. |
| `crates/fullmag-cli/src/orchestrator.rs` | `fixed_fem_resume_warns_only_for_a_held_demag_field` | Check the warning on resume and its absence for fresh fields and uninterrupted stages. |
| `crates/fullmag-cli/src/interactive_runtime_host.rs` | `RunningInterruptSignals` | Separate pause at an accepted step from cancellation inside a step. |
| `crates/fullmag-cli/src/interactive_runtime_host.rs` | `fixed_fem_defers_only_pause_to_the_step_callback` | Check pause, stop, close and skip requests. |
| `crates/fullmag-cli/src/step_utils.rs` | `frozen_spins_replan_keeps_the_paused_fem_field_and_duration` | Check a constraint edit during a pause. |
| `crates/fullmag-runner/src/fem/relax/llg_overdamped.rs` | `execute_llg_overdamped_with_vortex` | Record the accepted step before a pause ends a segment. |
| `crates/fullmag-runner/src/fem/relax/llg_overdamped.rs` | `pausing_after_acceptance_keeps_the_last_step` | Check the terminal step and time after a pause. |
| `crates/fullmag-cli/src/orchestrator/llg_pause.rs` | `fixed_fem_pause_keeps_the_authored_stage` | Check the original stage and the remaining duration on resume. |
| `crates/fullmag-runner/src/time_events.rs` | `resumed_fixed_fem_events_keep_the_original_grid` | Check the next sample after a pause between ticks. |
| `crates/fullmag-runner/src/table_autosave.rs` | `fem_table_of_a_live_segment_resumes_at_the_next_grid_tick` | Check the first table row after a live pause, also on a stored tick. |
| `crates/fullmag-cli/src/orchestrator/llg_pause.rs` | `llg_pause_retains_thermal_stream_and_rejects_lost_runtime` | Odrzucenie wznowienia po utracie solvera i kontrola ziarna oraz przesunięcia. |
| `packages/fullmag-py/src/fullmag/world.py` | `class StudyBuilder` | Expose the public study-level solver authoring API. |
| `crates/fullmag-plan/src/validate.rs` | `planned_study_controls` | Resolve the automatic time integrator and keep the request. |
| `crates/fullmag-plan/src/tests.rs` | `fem_auto_uses_rk23_for_weakly_damped_waveguides` | Check the damping cutoff, absorber, backend, and explicit method. |
| `backends/fem/tests/llg_rhs_contract.cpp` | `llg_rhs_uses_llg_gilbert_form_and_nodewise_damping` | Check the FEM LLG RHS convention and nodewise damping behavior. |
| `backends/fem/tests/adaptive_dt_contract.cpp` | `adaptive_error_norm_uses_nodewise_vector_l2_scale` | Check the adaptive vector-error norm against nodewise golden expectations. |
| `backends/fem/tests/adaptive_dt_contract.cpp` | `shared_golden_vectors_match_cpu_and_gpu_host_adapters` | Check shared adaptive-controller decisions across CPU and GPU host adapters. |
| `crates/fullmag-plan/src/fem_step_limit.rs` | `exchange_bound_matches_the_exact_eigenvalues` | Check the exchange bound against exact eigenvalues of small meshes. |
| `crates/fullmag-plan/src/fem_step_limit.rs` | `heun_and_rk45_limits_match_the_exact_roots` | Check the damping-dependent solver limits. |
| `packages/fullmag-py/tests/test_llg_solver_contract.py` | `test_adaptive_policy_preserves_omitted_initial` | Check that omitted initial timestep intent survives Python-to-IR lowering. |
| `docs/physics/0960-canonical-llg-time-domain-solver-and-qualification-contract.md` | `DOC-ANCHOR:planned-dissipation-invariant` | Scientific dissipation requirement only; it does not claim production qualification. |
| `docs/physics/0960-canonical-llg-time-domain-solver-and-qualification-contract.md` | `DOC-ANCHOR:planned-tangent-plane-weak-form` | Future tangent-plane formulation only; no present physical-time implementation is claimed. |
