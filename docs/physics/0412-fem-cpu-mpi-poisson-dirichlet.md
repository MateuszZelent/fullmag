# FEM CPU MPI — Poisson demagnetization with Dirichlet boundaries

This internal CPU qualification operator uses a conforming Tet4/P1 airbox.
The MicroLab CPU MPI worker uses this operator for a spatial FEM model
with explicit air. Production Study dispatch remains separate.

| Realization | Scope |
|---|---|
| FEM CPU | Distributed Tet4/P1 qualification, fixed exterior Dirichlet |
| FEM GPU | Separate implementation, outside this qualification |
| FDM CPU | Separate grid operator, outside this qualification |
| FDM GPU | Separate grid operator, outside this qualification |

(problem-statement)=
## Problem statement

A magnetic body and its surrounding air share a scalar potential on the
entire finite domain. The potential is zero on the exterior boundary.
Partition interfaces preserve continuity and carry no artificial boundary
condition.

(governing-equations)=
## Governing equations

The magnetostatic weak problem is

```{math}
:label: eq-fem-cpu-mpi-poisson-weak

\int_{\Omega}\nabla u\cdot\nabla v\,dV
=\int_{\Omega_m}M_s\mathbf m\cdot\nabla v\,dV
```

for test functions vanishing on the exterior boundary. The recovered field
and variational energy are

```{math}
:label: eq-fem-cpu-mpi-poisson-field

\mathbf H_{\rm d}=-\nabla u
```

```{math}
:label: eq-fem-cpu-mpi-poisson-energy

E_{\rm d}=\frac{\mu_0}{2}\int_{\Omega}|\nabla u|^2\,dV
=\frac{\mu_0}{2}\int_{\Omega_m}M_s\mathbf m\cdot\nabla u\,dV
```

(symbols-and-si-units)=
## Symbols and SI units

| Token | Meaning | SI unit |
|---|---|---|
| $u$ | Scalar magnetic potential | $\mathrm{A}$ |
| $v$ | Scalar test function | $1$ |
| $\mathbf m$ | Reduced magnetization | $1$ |
| $M_s$ | Saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\rm d}$ | Demagnetizing field | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | Vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $E_{\rm d}$ | Demagnetization energy | $\mathrm{J}$ |
| $\Omega$ | Airbox and magnetic domain | $\mathrm{m^3}$ |
| $\Omega_m$ | Magnetic subdomain | $\mathrm{m^3}$ |
| $dV$ | Volume measure | $\mathrm{m^3}$ |
| $\nabla$ | Spatial derivative | $\mathrm{m^{-1}}$ |

(assumptions-and-validity)=
## Assumptions and validity

The finite airbox approximates the open-space problem. Zero exterior
potential introduces a domain-truncation error that requires an independent
airbox-size study. Straight Tet4 elements use continuous P1 potential and
elementwise constant saturation. Magnetization is represented by continuous
P1 components. Periodic, Robin, curved-element and FEM/BEM boundaries need
separate implementations and qualification.

(python-api)=
## Python API

The public model selects the airbox Dirichlet realization. It does not expose
MPI partitioning or request this internal operator. The following example
authors the physical problem on FEM CPU.

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| StudyBuilder.demag.model | str | None | $1$ | airbox, fredkin_koehler or bem | Demag model | Shared physics | energy_terms[kind=demag] |
| StudyBuilder.demag.variant | str | None | $1$ | airbox variant, including dirichlet | Boundary variant | Shared physics | energy_terms[kind=demag].boundary |

```python
# %% Define the study
import fullmag as fm

study = fm.study("tet4_poisson_example")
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
study.demag(model="airbox", variant="dirichlet")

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

The airbox and Dirichlet selection lowers to the demag energy term with
realization `poisson_dirichlet`. The replicated mesh and partition are internal
qualification inputs. The example does not serialize MPI ownership.

(round-trip-and-failure-semantics)=
## Round trip and failure semantics

Requested intent retains the selected physical model and backend. resolved execution and provenance identify the actual runtime separately. Validation errors
include nonfinite magnetization, inconsistent policy and stale operators.
Unsupported combinations remain outside this qualification scope.

(discrete-realization)=
## Discrete realization

MFEM assembles diffusion and the magnetization-gradient source on shared
true DOFs. Exterior essential DOFs are eliminated globally. The first
CG solve uses BoomerAMG for up to 64 iterations within the total budget
(default 500). After the solve all ranks recompute the Euclidean norm
of the load minus the assembled matrix applied to the potential. The
acceptance limit is the larger of the absolute tolerance (default zero)
and the relative tolerance (default 1e-10) times the original global
load norm. An exactly zero load gives zero potential without iterations.

If a finite iterate misses this limit, one correction uses CG with diagonal
scaling on the same operator, with the recomputed residual as load. If the
residual has not decreased, start that correction from zero with the original
load. Only the unused iteration budget is available. The final potential
must pass the original global residual and both energy checks. A failed
solve leaves the caller's previous result unchanged. The magnetic field is recovered by
lumped projection of the element gradients onto magnetic P1 nodes, summing
shared contributions before division. Energy is evaluated from the global
potential and source. Air-only ranks participate in every collective.

(implementation-mapping)=
## Implementation mapping

The internal operator binds its matrix and AMG hierarchy to the mesh and
space revisions, including the node-coordinate revision. Material arrays
belong to the imported mesh revision.
Field recovery checks the same revisions before using those arrays. Its lifetime must end before the spaces and MPI communicator.
The production dispatcher remains unchanged.

(validation)=
## Validation

The C++ contract compares potential, magnetic field and energy with an
independent serial MFEM solve on the same mesh. It covers an interface
source, an air-only rank and collective rejection of invalid input.
A one-iteration AMG budget forces the correction path. The test compares
against serial MFEM and checks the residual and total iteration count.
A single total iteration must reject an unconverged candidate on every rank.
The spatial worker test also compares one and five ranks for adaptive
FEM with demagnetization. The
rejection test also checks direct field recovery after a coordinate change,
with the old potential size still matching the old space. The exchange
contract separately checks invalidation after mesh refinement. Managed
runtime and multi-host results remain unverified until their respective gates
have run.

(limitations)=
## Limitations

The initial mesh import is replicated. Only fixed homogeneous exterior
Dirichlet conditions and linear tetrahedra are supported. Changing the mesh
requires rebuilding the operator. Mesh convergence and airbox truncation
studies remain separate scientific gates.

(scientific-bibliography)=
## Scientific bibliography

- W. F. Brown, *Micromagnetics*, Interscience, 1963.
- R. Anderson et al., “MFEM: A modular finite element methods library,”
  Computers & Mathematics with Applications 81, 42–74, 2021.

(source-code-index)=
## Source code index

| Path | Symbol | Responsibility | Evidence |
|---|---|---|---|
| backends/fem/cpu/mfem/distributed/poisson.cpp | solve_poisson_dirichlet | Assemble and solve | Internal source |
| backends/fem/cpu/mfem/distributed/field_recovery.cpp | recover_parallel_demag | Recover shared magnetic field | Internal source |
| backends/fem/tests/mpi_poisson.cpp | run_poisson_contract | Compare with serial MFEM | Qualification test |
| native/mpi/tests/spatial.py | run | Check adaptive demagnetization on five ranks | Qualification test |
| backends/fem/cpu/mfem/distributed/mesh.hpp | current | Check mesh and space revisions | Internal source |
