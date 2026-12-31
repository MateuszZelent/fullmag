# FEM CPU MPI — exchange on Tet4/P1 meshes

This is an internal qualification operator. Production dispatch and multi-host
qualification are outside this note's scope.

(problem-statement)=
## Problem statement

A conforming tetrahedral mesh contains magnetic material and optionally air.
The exchange field is defined on magnetic nodes. Partition interfaces retain
the same physical continuity as interfaces inside one partition.

(governing-equations)=
## Governing equations

Let $\Omega_m$ be the magnetic domain. The exchange energy and variation are

```{math}
:label: eq-fem-cpu-mpi-exchange-energy

E_{\mathrm{ex}} = \int_{\Omega_m} A_{\mathrm{ex}}
\nabla\mathbf{m}:\nabla\mathbf{m}\,dV
```

```{math}
:label: eq-fem-cpu-mpi-exchange-stiffness

(K_A)_{ij} = \int_{\Omega_m} A_{\mathrm{ex}}
\nabla\phi_i\cdot\nabla\phi_j\,dV
```

```{math}
:label: eq-fem-cpu-mpi-exchange-field

\delta E_{\mathrm{ex}} = 2\boldsymbol{\eta}^{T}K_A\mathbf{m},
\qquad H_{\mathrm{ex},i} = -\frac{2}{\mu_0}
\frac{(K_A\mathbf{m})_i}{w_i},
\qquad w_i = \int_{\Omega_m} M_s\phi_i\,dV
```

(symbols-and-si-units)=
## Symbols and SI units

| Token | Meaning | SI unit |
|---|---|---|
| $A_{\mathrm{ex}}$ | Exchange stiffness | $\mathrm{J\,m^{-1}}$ |
| $M_s$ | Saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | Vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $\mathbf{m}$ | Reduced magnetization | $1$ |
| $\boldsymbol{\eta}$ | Variation of reduced magnetization | $1$ |
| $\phi_i$ | P1 nodal basis function | $1$ |
| $K_A$ | Exchange stiffness matrix | $\mathrm{J}$ |
| $w_i$ | Lumped magnetic weight | $\mathrm{A\,m^2}$ |
| $H_{\mathrm{ex},i}$ | Nodal exchange field | $\mathrm{A\,m^{-1}}$ |
| $E_{\mathrm{ex}}$ | Exchange energy | $\mathrm{J}$ |
| $\Omega_m$ | Magnetic integration domain | $\mathrm{m^3}$ |
| $dV$ | Volume measure | $\mathrm{m^3}$ |
| $i$ | Global nodal index | $1$ |
| $j$ | Global nodal index | $1$ |

(assumptions-and-validity)=
## Assumptions and validity

The operator accepts straight Tet4 elements with P1 basis functions and
elementwise constant nonnegative coefficients. Natural exchange boundary
conditions apply. Air has zero exchange stiffness and saturation. A shared
magnetic interface node remains active when its assembled magnetic weight is
positive. Curved elements, anisotropic exchange, periodic identification and
demagnetization require separate qualification.

(python-api)=
## Python API

The public study interface can describe the underlying physics. There is
currently no public switch for this internal MPI operator. This example
authors a CPU study and does not request distributed execution.

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| StudyBuilder.exchange.enabled | bool | True | $\mathrm{1}$ | Boolean conversion | Enable exchange | Shared physics | energy_terms[kind=exchange] |

```python
# %% Define the study
import fullmag as fm

study = fm.study("tet4_exchange_example")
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

Exchange remains a shared interaction in ProblemIR. The internal qualification
operator receives a mesh, an explicit partition and elementwise coefficients.
No MPI communicator or rank ownership is serialized by the Python example.

(round-trip-and-failure-semantics)=
## Round trip and failure semantics

Requested intent retains the selected FEM CPU lane. Resolved execution must
identify the actual runtime separately. Validation errors include inconsistent
partitions and invalid coefficients. Unsupported combinations remain outside
the qualification scope and must not silently fall back.

(discrete-realization)=
## Discrete realization

MFEM constructs a parallel mesh from the replicated input, preserving original
element ordinals and attributes. The scalar potential space spans the whole
domain. Exchange uses three scalar components with active magnetic true DOFs.
MFEM assembles the stiffness and magnetic weights on true DOFs before division.
Hypre matrix multiplication exchanges off-rank values. Energy is reduced once
over owned true DOFs.

(implementation-mapping)=
## Implementation mapping

The internal library owns partition import and exchange assembly. It is built
only when the configured MFEM stack exposes MPI and a launcher. Production
dispatch remains unchanged.

(validation)=
## Validation

The C++ contract compares fields at each local vertex, global energy and an
energy directional derivative against a serial MFEM assembly on the same mesh.
The cases cover a shared face, an air-only rank and reordered elements.
They also reject an invalid partition, inconsistent coefficients, nonfinite
coordinates and a degenerate tetrahedron on one rank. All three comparisons
passed the managed [CPU MPI checks](../guides/docker-development-architecture.md#lokalne-testy-cpu-mpi-dla-microlaba)
on one host with two or three processes. Multi-host communication and production
trajectories need separate evidence.

(limitations)=
## Limitations

The initial import replicates the serial mesh on every rank. Large distributed
mesh I/O, Poisson demagnetization, LLG integration, checkpointing and
multi-host execution are outside this operator. The qualification code does
not establish GPU support.

(scientific-bibliography)=
## Scientific bibliography

- W. F. Brown, Micromagnetics, Interscience, 1963.
- R. Anderson et al., “MFEM: A modular finite element methods library,”
  Computers & Mathematics with Applications 81, 42–74, 2021.

(source-code-index)=
## Source code index

| Path | Symbol | Responsibility | Evidence |
|---|---|---|---|
| backends/fem/cpu/mfem/distributed/mesh.cpp | build_parallel_spaces | Partition and true spaces | Internal source |
| backends/fem/cpu/mfem/distributed/exchange.cpp | apply | Exchange and global energy | Internal source |
| backends/fem/tests/mpi_exchange.cpp | main | MPI and serial comparison | Single host, 2 and 3 ranks |
