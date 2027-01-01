# FEM CPU MPI — LLG with RK4 and adaptive RK45

These internal qualification steps advance magnetic true DOFs with exchange,
constant applied field and optional Dirichlet Poisson demagnetization.
It is not connected to production dispatch.

(problem-statement)=
## Problem statement

A distributed magnetic mesh evolves under exchange and a constant external
field. Every RK stage evaluates the effective field using the current
stage's shared true DOFs. Air-only ranks participate in all collectives.

(governing-equations)=
## Governing equations

The Gilbert-form equation used here is

```{math}
:label: eq-fem-cpu-mpi-llg-rhs

\frac{d\mathbf m}{dt}=-\frac{\gamma_0}{1+\alpha^2}
\left(\mathbf m\times\mathbf H+
\alpha\,\mathbf m\times(\mathbf m\times\mathbf H)\right),
\qquad \mathbf H=\mathbf H_{\rm ex}+\mathbf H_{\rm ext}+\mathbf H_{\rm d}
```

The precession term may be disabled. The classical four-stage update uses

```{math}
:label: eq-fem-cpu-mpi-llg-rk4

\mathbf m_{n+1}=\mathcal P\left(\mathbf m_n+
\frac{\Delta t}{6}(\mathbf k_1+2\mathbf k_2+2\mathbf k_3+\mathbf k_4)\right)
```

Here each stage is projected onto the unit sphere by $\mathcal P$ and its
right-hand side is evaluated at that projected stage.

The embedded error uses the difference between the fifth- and fourth-order
weights of the seven-stage Dormand–Prince tableau.

```{math}
:label: eq-fem-cpu-mpi-llg-embedded

\mathbf e_n = \Delta t \sum_{i=1}^{7}(b_i^{(5)}-b_i^{(4)})\mathbf k_i
```

For each owned magnetic node the vector error is divided by the absolute
tolerance plus the relative tolerance times the larger old or unprojected
candidate norm. The maximum over all ranks controls acceptance. The
volume-weighted RMS is diagnostic only. Optional norm-defect and rotation
guards contribute to the maximum acceptance metric.

```{math}
:label: eq-fem-cpu-mpi-llg-scaled

\epsilon = \max_j \frac{|\mathbf e_{n,j}|}
{a_{\rm tol}+r_{\rm tol}\max(|\mathbf m_{n,j}|,|\widetilde{\mathbf m}_{n+1,j}|)}
```

Here the maximum runs over magnetic true DOFs. The scalar controller
uses the shared `LLG-TD-ATTEMPT-V1` decision with order estimate four.

The fixed-state evaluator also reports the Zeeman energy using the
saturation-weighted lumped quadrature.

```{math}
:label: eq-fem-cpu-mpi-llg-zeeman

E_{\rm Z}=-\mu_0\int_{\Omega_m}M_s\,\mathbf m\cdot\mathbf H_{\rm ext}\,dV
```

The integral is evaluated as the sum of the nodal weights times the nodal
magnetization and constant applied field. The global maximum torque is
the largest magnitude of the cross product of reduced magnetization and
effective field.

```{math}
:label: eq-fem-cpu-mpi-llg-torque

\tau_{\max}=\max_j|\mathbf m_j\times\mathbf H_j|
```

(symbols-and-si-units)=
## Symbols and SI units

| Token | Meaning | SI unit |
|---|---|---|
| $\mathbf m$ | Reduced magnetization | $1$ |
| $t$ | Time | $\mathrm{s}$ |
| $\gamma_0$ | Positive gyromagnetic coefficient | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\alpha$ | Gilbert damping | $1$ |
| $\mathbf H$ | Effective magnetic field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\rm ex}$ | Exchange field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\rm ext}$ | Constant applied field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\rm d}$ | Optional projected demagnetizing field | $\mathrm{A\,m^{-1}}$ |
| $\Delta t$ | Fixed time step | $\mathrm{s}$ |
| $\mathbf k_i$ | Stage derivative | $\mathrm{s^{-1}}$ |
| $\mathcal P$ | Unit-sphere projection | $1$ |
| $n$ | Step index | $1$ |
| $\mathbf e_n$ | Embedded magnetization error | $1$ |
| $b_i^{(5)}, b_i^{(4)}$ | Fifth- and fourth-order tableau weights | $1$ |
| $\epsilon$ | Maximum scaled embedded error | $1$ |
| $a_{\rm tol}$ | Absolute tolerance | $1$ |
| $r_{\rm tol}$ | Relative tolerance | $1$ |
| $\widetilde{\mathbf m}_{n+1}$ | Unprojected high-order candidate | $1$ |
| $\overline{\mathbf m}$ | Volume-weighted mean reduced magnetization | $1$ |
| $w_j$ | Lumped magnetic volume at an owned true DOF | $\mathrm{m^3}$ |
| $\mathbf m_j$ | Reduced magnetization at a true DOF | $1$ |
| $j$ | Magnetic true-DOF index | $1$ |
| $E_{\rm Z}$ | Zeeman energy | $\mathrm{J}$ |
| $\mu_0$ | Vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $\Omega_m$ | Magnetic region | $\mathrm{m^3}$ |
| $M_s$ | Saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $dV$ | Volume measure | $\mathrm{m^3}$ |
| $\tau_{\max}$ | Maximum field torque magnitude | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_j$ | Effective field at an owned magnetic true DOF | $\mathrm{A\,m^{-1}}$ |

(assumptions-and-validity)=
## Assumptions and validity

The step supports fixed scalar damping and gyromagnetic coefficient,
constant external field, exchange and precession selection. It uses
continuous P1 magnetization on straight Tet4 elements. Air-only DOFs are
excluded from the state. The optional demagnetizing field uses the
[Dirichlet Poisson realization](0412-fem-cpu-mpi-poisson-dirichlet.md).
The adaptive method uses Dormand–Prince 5(4) with projected stage states.
Time-dependent fields and production trajectory dispatch require separate
qualification.

(python-api)=
## Python API

The public study describes the physical interactions. No MPI stepper switch
is exposed. This example authors a FEM CPU problem.

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| StudyBuilder.exchange.enabled | bool | True | $\mathrm{1}$ | Boolean conversion | Enable exchange | Shared physics | energy_terms[kind=exchange] |
| StudyBuilder.demag.enabled | bool | True | $\mathrm{1}$ | Boolean conversion | Enable demagnetization | Shared physics | energy_terms[kind=demag] |

```python
# %% Define the study
import fullmag as fm

study = fm.study("tet4_llg_example")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(
    mode="manual",
    size=(1200e-9, 600e-9, 550e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=110e-9)

# %% Define the magnetic region
film = study.geometry(fm.Box(size=(500e-9, 125e-9, 3e-9), name="film"), name="film")
film.Ms = 8.0e5
film.Aex = 1.3e-11
film.alpha = 0.02
film.m = fm.init.UniformMagnetization((1.0, 0.1, 0.0))
film.mesh(maximum_element_size=3e-9, order=1)
study.exchange(enabled=True)
study.demag(enabled=False)

# %% Add a relaxation stage
study.stages.add_relax(
    stage_id="relax",
    algorithm="projected_gradient_bb",
    max_steps=10,
    tolT=5.8349e-9,
)
```

(problem-ir)=
## ProblemIR

Exchange and demagnetization are shared energy terms. The internal stepper
uses an explicit communicator and owned true DOFs. Neither is serialized
by the public example.

(round-trip-and-failure-semantics)=
## Round trip and failure semantics

Requested intent retains the selected physical backend. resolved execution
and provenance identify the actual runtime. Validation errors include
inconsistent time, nonfinite state and invalid coefficients. unsupported combinations remain outside this internal qualification.

(discrete-realization)=
## Discrete realization

The exchange matrix exchanges shared true DOFs at each stage. When enabled,
the Poisson solve uses that stage's magnetization and projects the gradient
onto magnetic nodes with saturation-weighted lumped mass. Its initial guess
is zero for each evaluation. The applied field energy uses magnetic nodal
weights. Global reductions compute energy and maximum diagnostics. A failed
stage leaves the accepted state and time unchanged. The endpoint fields and
energies are refreshed before committing the step.

RK45 performs one collective attempt per call. A retry returns a suggested
time step and leaves magnetization, time and controller history unchanged.
An accepted attempt refreshes endpoint fields before publishing the state
and updating the controller history. The caller owns retry limits and
physical event boundaries. No FSAL derivative is retained across calls.

The collective `LlgStepper::evaluate` operation evaluates a fixed,
unit-length magnetization using the same exchange and optional Poisson
operators as the time stepper. It writes the effective field in amperes
per metre in owned magnetic true-DOF order and returns global exchange,
Zeeman and demagnetizing energies in joules and the maximum field torque.
The caller supplies three distinct output vectors with the same local sizes
as the input. The input is read only and must not alias the output.
The evaluator does not advance time or controller history. Invalid inputs
or a failed field solve leave the output and metrics unchanged on every rank.
The field is valid only after a successful call. The stepper reuses its
allocated LLG workspace. The existing Poisson solve retains its own
allocation behavior.

### Reserved CPU qualification driver

The legacy v1 driver constructs a Cartesian Tet4/P1 box with a rectangular
magnet centered in a shell one cell thick on every side. The v2 driver imports
a conforming Tet4 mesh with element-wise exchange stiffness and saturation,
and vertex-wise initial magnetization. Air-only vertices are excluded from
the state. Original vertex indices identify output values independently
of partition count. A spatially ordered element partition is built during
import. MFEM requires replicated input topology for this construction, and
the temporary topology and index are released before evolution.

Both versions use homogeneous exterior Dirichlet potential when demagnetization
is enabled. The v2 importer requires exterior faces to belong to air. The
caller must choose and validate the airbox size for the desired accuracy.
The v2 driver uses the same projected RK4 or RK45 operators. For RK45 it
lands on each requested output time with adaptive substeps. A final substep
shorter than the controller minimum is permitted at that boundary. Failure
of that bounded attempt stops the run. The controller history persists
across output samples.

The volume mean is computed using only owned magnetic true DOFs, so shared
vertices are counted once.

```{math}
:label: eq-fem-cpu-mpi-llg-volume-mean

\overline{\mathbf m} = \frac{\sum_j w_j \mathbf m_j}{\sum_j w_j}
```

The timing covers the step loop and global metrics. The input and result
format is described in [the worker contract](../guides/cpu-mpi-spatial-model-v2.md).
The driver currently enables precession and accepts constant scalar damping,
a constant external field and optional demagnetization. Cluster execution
and open-boundary accuracy require separate qualification.

(implementation-mapping)=
## Implementation mapping

The stepper borrows the exchange operator and its communicator. The caller
owns the accepted state. The spatial driver maps original vertex indices to
owned true DOFs and schedules adaptive attempts at fixed output times.
The worker contract does not cover arbitrary interactions or stage graphs.

(validation)=
## Validation

The C++ contract compares a projected RK4 step against independent serial
MFEM assembly on the same mesh, with and without a serial Poisson solve.
A deliberately stale second-stage field tests sensitivity to missed refresh.
Two- and three-rank cases include a magnetic interface and an air-only rank.
Collective rejection cases check preservation of the accepted state and time,
including an uninitialized exchange on one rank, a failed Poisson policy
on one rank and a subsequent valid step. The 100-step and uniform-precession
cases compare against serial MFEM and the analytical rotation, respectively.
Fixed-state evaluation is exercised by the existing distributed LLG cases.
A uniform magnetization with zero exchange and a constant oblique field
checks the field, Zeeman energy, torque and unchanged input against
analytical values. A rank-local invalid input and an output size mismatch
must reject collectively without publishing output. The air-only rank
participates in the same calls.
With demagnetization enabled, the field, energy and torque are also compared
with an independently assembled serial Poisson solve on the same mesh.
Adaptive tests cover acceptance, an air-only rank, retry, a rank-local
endpoint failure with Poisson enabled, and inconsistent or nonfinite input.
The spatial driver tests compare one and three ranks for heterogeneous
materials, spatial initial states, demagnetization and analytic precession.
They also reject truncated input. Runtime qualification of these tests is pending.

(limitations)=
## Limitations

The initial mesh import is replicated. Exchange, constant Zeeman fields and
optional finite-airbox Dirichlet demagnetization are covered. The adaptive controller permits a bounded final attempt below its minimum
step at an output boundary. A rejected bounded attempt fails. Frozen spins and
time-dependent fields require separate work.
Multi-host execution and production trajectory qualification remain separate gates.

(scientific-bibliography)=
## Scientific bibliography

- W. F. Brown, *Micromagnetics*, Interscience, 1963.
- J. C. Butcher, *Numerical Methods for Ordinary Differential Equations*,
  Wiley, 2016.

(source-code-index)=
## Source code index

| Path | Symbol | Responsibility | Evidence |
|---|---|---|---|
| backends/fem/cpu/mfem/distributed/llg.cpp | rk4 | Collective fixed step | Internal source |
| backends/fem/cpu/mfem/distributed/exchange.cpp | apply | Shared exchange field | Internal source |
| backends/fem/cpu/mfem/distributed/poisson.cpp | solve_poisson_dirichlet | Refresh demagnetization | Internal source |
| backends/fem/tests/mpi_llg.cpp | run_llg_contract | Serial comparison | Qualification test |
| backends/fem/cpu/mfem/distributed/llg.cpp | prepare | Validate operators collectively | Internal source |
| backends/fem/cpu/mfem/distributed/llg.cpp | evaluate | Evaluate fixed-state fields and energies collectively | Internal source |
| backends/fem/cpu/mfem/distributed/llg.cpp | rk45 | Collective embedded attempt and atomic endpoint publication | Internal source |
| backends/fem/tests/mpi_adaptive.cpp | run_adaptive_contract | Acceptance, retry and failure contracts | Qualification test |
| native/mpi/solve_fem.cpp | load_mesh | Import Tet4 topology and validate material and initial state | Runtime qualification pending |
| native/mpi/solve_fem.cpp | solve_fem | Import the spatial mesh and advance RK4 or RK45 | Runtime qualification pending |
| native/mpi/advance.hpp | advance_sample | Land on fixed output times using collective attempts | Internal source |
| native/mpi/tests/spatial.py | run | Compare spatial runs and analytical precession across ranks | Runtime qualification pending |
