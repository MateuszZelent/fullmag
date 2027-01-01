# FDM foundations for exchange, demagnetization, and external field

- Status: draft
- Owners: Fullmag core
- Last updated: 2026-08-12
- Related ADRs: `docs/adr/0001-physics-first-python-api.md`
- Related specs:
  - `docs/specs/problem-ir-v0.md`
  - `docs/specs/capability-matrix-v0.md`
  - `docs/specs/material-assignment-and-spatial-fields-v0.md`
  - `docs/specs/output-naming-policy-v0.md`
  - `docs/specs/exchange-bc-policy-v0.md`
- Related physics notes:
  - `docs/physics/0050-shared-problem-semantics-and-embedded-python-api.md`
  - `docs/physics/0200-llg-exchange-reference-engine.md`
  - `docs/physics/0300-gpu-fdm-precision-and-calibration.md`

(problem-statement)=
## 1. Problem statement

This note defines the continuum model, discrete formulas, and GPU-oriented implementation target
for the three most important micromagnetic field contributions in the Fullmag FDM backend:

- exchange,
- demagnetization,
- external (Zeeman) field.

The purpose of this note is to freeze the *physical and numerical contract* as Fullmag expands
beyond the original exchange-only executable slice.

At the time of writing:

- shared semantics already include `Exchange`, `Demag`, and `Zeeman`,
- the public-executable CPU/FDM reference path now supports these three terms in executable
  combinations,
- the GPU FDM rollout is still structured around a later CUDA path with explicit precision policy.

This note therefore describes the now-active CPU reference contract and the constraints that the
later CUDA backend must preserve.

## 2. Physical model

(governing-equations)=
### 2.1 Governing equations

The state variable is the reduced magnetization

$$
\mathbf{m}(\mathbf{x}, t) = \frac{\mathbf{M}(\mathbf{x}, t)}{M_s(\mathbf{x})},
\qquad
\|\mathbf{m}\| = 1,
$$

with magnetization density

$$
\mathbf{M}(\mathbf{x}, t) = M_s(\mathbf{x})\,\mathbf{m}(\mathbf{x}, t).
$$

The effective field used by the LLG integrator is the sum

$$
\mathbf{H}_{\mathrm{eff}}
=
\mathbf{H}_{\mathrm{ex}}
+
\mathbf{H}_{\mathrm{demag}}
+
\mathbf{H}_{\mathrm{ext}}
+ \cdots
$$

where this note covers only the three displayed terms.

The field is defined from the energy functional by

$$
\delta E[\mathbf{m}; \boldsymbol\eta]
=
-\mu_0 \int_\Omega M_s\,\mathbf{H}_{\mathrm{eff}}\cdot\boldsymbol\eta\,dV,
$$

for admissible perturbations $\boldsymbol\eta$ tangent to the unit sphere.
In practical derivations below, we first compute the variational derivative of each energy term and
then identify the corresponding contribution to $\mathbf{H}_{\mathrm{eff}}$.

#### 2.1.1 Exchange

The exchange energy is

$$
E_{\mathrm{ex}}[\mathbf{m}]
=
\int_\Omega A(\mathbf{x})\,|\nabla \mathbf{m}|^2\,dV
=
\int_\Omega A(\mathbf{x})
\sum_{\alpha\in\{x,y,z\}} |\nabla m_\alpha|^2\,dV.
$$

Its first variation is

$$
\delta E_{\mathrm{ex}}[\mathbf{m};\boldsymbol\eta]
=
2\int_\Omega A\,\nabla\mathbf{m}:\nabla\boldsymbol\eta\,dV.
$$

Integrating by parts gives

$$
\delta E_{\mathrm{ex}}
=
-2\int_\Omega \nabla\cdot(A\nabla\mathbf{m})\cdot\boldsymbol\eta\,dV
+
2\int_{\partial\Omega} A\,\partial_n \mathbf{m}\cdot\boldsymbol\eta\,dS.
$$

For the exchange-only release, Fullmag freezes homogeneous Neumann boundary conditions,

$$
\partial_n \mathbf{m}|_{\partial\Omega}=0,
$$

so the boundary term vanishes and

$$
\mathbf{H}_{\mathrm{ex}}
=
\frac{2}{\mu_0 M_s}
\nabla\cdot(A\nabla\mathbf{m}).
$$

For constant $A$ this reduces to

$$
\mathbf{H}_{\mathrm{ex}}
=
\frac{2A}{\mu_0 M_s}\,\nabla^2\mathbf{m}.
$$

#### 2.1.2 Zeeman / external field

The Zeeman energy is

$$
E_{\mathrm{ext}}[\mathbf{m}]
=
-\mu_0\int_\Omega \mathbf{M}\cdot\mathbf{H}_{\mathrm{ext}}\,dV
=
-\mu_0\int_\Omega M_s\,\mathbf{m}\cdot\mathbf{H}_{\mathrm{ext}}\,dV.
$$

Therefore

$$
\delta E_{\mathrm{ext}}[\mathbf{m};\boldsymbol\eta]
=
-\mu_0\int_\Omega M_s\,\mathbf{H}_{\mathrm{ext}}\cdot\boldsymbol\eta\,dV,
$$

so directly

$$
\mathbf{H}_{\mathrm{ext}} = \mathbf{H}_{\mathrm{ext}}.
$$

That sounds trivial, but it is architecturally important:
this contribution is **not** a differential operator and **not** a solve.
It is a sampled or analytic vector field in units of `A/m`.

#### 2.1.3 Demagnetization

The demagnetizing field is fixed by magnetostatics with no free current:

$$
\nabla\times\mathbf{H}_{\mathrm{demag}} = 0,
\qquad
\nabla\cdot\mathbf{B} = 0,
\qquad
\mathbf{B}=\mu_0(\mathbf{H}_{\mathrm{demag}} + \mathbf{M}).
$$

Because the curl vanishes, introduce a scalar potential $u$:

$$
\mathbf{H}_{\mathrm{demag}} = -\nabla u.
$$

Substituting into Gauss' law yields the full-space Poisson problem

$$
\Delta u = \nabla\cdot\mathbf{M}
\quad\text{in }\mathbb{R}^3,
\qquad
u(\mathbf{x})\to 0 \text{ as } |\mathbf{x}|\to\infty.
$$

Equivalently, one may write the magnetostatic energy as either

$$
E_{\mathrm{demag}} = \frac{\mu_0}{2}\int_{\mathbb{R}^3}|\mathbf{H}_{\mathrm{demag}}|^2\,dV
$$

or

$$
E_{\mathrm{demag}} = -\frac{\mu_0}{2}\int_\Omega \mathbf{M}\cdot\mathbf{H}_{\mathrm{demag}}\,dV.
$$

The effective field contribution is simply

$$
\mathbf{H}_{\mathrm{demag}} = -\nabla u,
$$

which in a translation-invariant Cartesian discretization becomes a convolution of the cell-averaged
magnetization with a demagnetizing tensor kernel.

(symbols-and-si-units)=
### 2.2 Symbols and SI units

| Symbol | Meaning | Unit |
|--------|---------|------|
| $\mathbf{m}$ | reduced magnetization | 1 |
| $\mathbf{M}$ | magnetization density | A/m |
| $M_s$ | saturation magnetization | A/m |
| $A$ | exchange stiffness | J/m |
| $\mu_0$ | vacuum permeability | N/A$^2$ |
| $\mathbf{H}_{\mathrm{ex}}$ | exchange field | A/m |
| $\mathbf{H}_{\mathrm{demag}}$ | demagnetizing field | A/m |
| $\mathbf{H}_{\mathrm{ext}}$ | external field | A/m |
| $u$ | magnetic scalar potential | A |
| $E_{\mathrm{ex}}$ | exchange energy | J |
| $E_{\mathrm{demag}}$ | demagnetization energy | J |
| $E_{\mathrm{ext}}$ | Zeeman energy | J |
| $\Delta x,\Delta y,\Delta z$ | grid cell sizes | m |
| $V_i$ | cell volume | m$^3$ |
| $S_f$ | face area | m$^2$ |
| $d_f$ | distance between cell centers across face $f$ | m |
| $\mathbf{H}_{\mathrm{eff},m}^{\mathrm{LLG}}$ | complete effective field used by the accepted active-support LLG evaluation | A/m |
| $\mathcal{A}_{m,\mathrm{LLG}}$ | resolved contributions used by the accepted active-support LLG evaluation | $1$ |
| $\mathcal{A}_{m,E}$ | energy-derived subset of active LLG contributions | $1$ |
| $\mathcal{A}_{m,\mathrm{obs}}$ | contributions available in one same-state terminal observation | $1$ |
| $\mathbf{H}_{\mathrm{eff},\mathrm{air}}$ | observable effective field in the FDM airbox | A/m |
| $\mathbf{H}_{\mathrm{oe}}$ | Oersted field contribution | A/m |
| $\mathbf{H}_{\mathrm{ant}}$ | antenna field contribution | A/m |
| $\Omega_m$ | active magnetic support | $\mathrm{m^3}$ |
| $\Omega_{\mathrm{air}}$ | inactive FDM cells in the same structured grid | $\mathrm{m^3}$ |
| $\overline{\mathbf m}$ | średnia objętościowa magnetyzacji znormalizowanej | $1$ |
| $N_c$ | liczba komórek | $1$ |
| $\mathbf m_i$ | znormalizowana magnetyzacja komórki | $1$ |
| $i$ | globalny indeks komórki | $1$ |

(assumptions-and-validity)=
### 2.3 Assumptions and approximations

- FDM uses a regular Cartesian grid with cell-centered magnetization.
- Exchange BC is homogeneous Neumann at free surfaces.
- Demag uses open-boundary magnetostatics unless future explicit periodic policies are added.
- Cell dimensions are uniform along each axis in a given FDM plan.
- Spatially varying coefficients are allowed conceptually, but the implementation must preserve the
  semantic split between regions, material assignment, and parameter fields.
- Nonmagnetic cells are represented by `M_s = 0` and/or an inactive mask.
- The current public `Zeeman(B=...)` API is physically ambiguous because the solver ultimately
  needs `H_ext` in `A/m`. Until the API is cleaned up, the planner must normalize the user input
  and record the conversion in provenance.

(discrete-realization)=
## 3. Numerical interpretation

### 3.1 FDM

#### 3.1.1 Grid, masks, and state realization

An FDM execution plan should realize at least:

- grid dimensions $(n_x,n_y,n_z)$,
- cell sizes $(\Delta x,\Delta y,\Delta z)$,
- active magnetic mask,
- region/material ownership,
- per-cell or per-material values of $M_s$, $A$, and future coefficients,
- cell-centered reduced magnetization $\mathbf{m}_i$,
- optional cell-centered external field samples $\mathbf{H}_{\mathrm{ext},i}$.

The GPU implementation should store vector fields in structure-of-arrays form:

- `m_x`, `m_y`, `m_z`,
- `H_ex_x`, `H_ex_y`, `H_ex_z`,
- `H_demag_x`, `H_demag_y`, `H_demag_z`,
- `H_eff_x`, `H_eff_y`, `H_eff_z`,
- optional `M_x`, `M_y`, `M_z` scratch for demag.

This layout aligns with CUDA coalescing and with batched FFT execution.

#### 3.1.2 Exchange: discrete energy and field

For a robust FDM implementation, exchange should be derived from a **face-based discrete energy**,
not from a naive per-cell formula.

Let $f=i|j$ denote a face shared by neighboring magnetic cells $i$ and $j$.
Define the discrete exchange energy by

$$
E_{\mathrm{ex},h}
=
\sum_{f=i|j}
A_f\,\frac{S_f}{d_f}\,\|\mathbf{m}_j-\mathbf{m}_i\|^2.
$$

This formula has the correct dimensions and naturally supports

- non-cubic cells,
- piecewise materials,
- spatially varying exchange stiffness,
- interface-aware coefficients.

Taking the derivative with respect to the vector in cell $i$ gives

$$
\frac{\partial E_{\mathrm{ex},h}}{\partial \mathbf{m}_i}
=
2\sum_{f=i|j} A_f\,\frac{S_f}{d_f}\,(\mathbf{m}_i-\mathbf{m}_j).
$$

Therefore the discrete exchange field must be

$$
\mathbf{H}_{\mathrm{ex},i}
=
-\frac{1}{\mu_0 M_{s,i}V_i}
\frac{\partial E_{\mathrm{ex},h}}{\partial \mathbf{m}_i}
=
\frac{2}{\mu_0 M_{s,i}V_i}
\sum_{f=i|j} A_f\,\frac{S_f}{d_f}\,(\mathbf{m}_j-\mathbf{m}_i).
$$

For a uniform magnetic material on a rectangular grid, this collapses to the familiar second-order
central-difference form

$$
\mathbf{H}_{\mathrm{ex},i,j,k}
=
\frac{2A}{\mu_0 M_s}
\left(
\frac{\mathbf{m}_{i+1,j,k}-2\mathbf{m}_{i,j,k}+\mathbf{m}_{i-1,j,k}}{\Delta x^2}
+
\frac{\mathbf{m}_{i,j+1,k}-2\mathbf{m}_{i,j,k}+\mathbf{m}_{i,j-1,k}}{\Delta y^2}
+
\frac{\mathbf{m}_{i,j,k+1}-2\mathbf{m}_{i,j,k}+\mathbf{m}_{i,j,k-1}}{\Delta z^2}
\right).
$$

##### Boundary treatment

For a free surface with Neumann BC, an exterior face contributes zero flux.
In implementation this is equivalent to either:

- omitting the exterior-face contribution, or
- mirroring the boundary value so that $\mathbf{m}_{\mathrm{ghost}}=\mathbf{m}_{\mathrm{boundary}}$.

These are equivalent for the second-order stencil currently frozen in Fullmag.

##### Heterogeneous exchange coefficient

At a magnetic interface, `A_f` must be a face-centered coefficient.
A good default for ordinary material jumps is the harmonic mean

$$
A_f = \frac{2A_iA_j}{A_i+A_j},
$$

because it is consistent with diffusive flux continuity.

Crucially, Fullmag should **not** implement heterogeneous exchange as

$$
A_i\,\nabla_h^2\mathbf{m}_i,
$$

because that mishandles material jumps.
The face-based form is the correct architectural foundation.

When every face coefficient equals the same $A$, the face-based sum
$\sum_f A_f(\mathbf{m}_j-\mathbf{m}_i)/h_f^2$ equals $A\,\nabla_h^2\mathbf{m}_i$
exactly in real arithmetic. The CUDA fp64 field kernel
(`backends/fdm/gpu/cuda/interactions/exchange_fp64.cu`,
`launch_exchange_field_fp64`) therefore evaluates the uniform Laplacian when
the whole region-pair table equals $A$ (`Context::exchange_lut_uniform`, set
where `fullmag_fdm_backend_create_impl` in `backends/fdm/api/c_api.cpp` builds the table). The two evaluation orders
differ only by floating-point roundoff, measured at a relative
$4\times10^{-16}$ of $\max|\mathbf{H}_{\mathrm{ex}}|$ on a random state. The
energy reduction still uses the table.

##### CPU MPI partitioned exchange (candidate realization)

The candidate CPU MPI operator uses the same face energy and field above on a
rectangular grid. A rank owns an exclusive rectangle in $x,y$ and all $z$.
Global cell IDs are $g=x+n_x(y+n_y z)$ and the local ordering is $x$ fastest,
then $y$, then $z$. A ghost contains the current stage magnetization of the
adjacent owner. Material masks and face coefficients are prepared before the
stage loop. At a free surface or inactive neighbor the face contributes zero.
For an active pair the scalar stiffness is the harmonic mean of the two
cell stiffnesses, or zero when either stiffness is zero. Explicit face tables,
periodic boundaries and tensor exchange are outside this first candidate.
An active cell with $M_s=0$ must also have $A=0$ in this candidate.
A positive stiffness at zero saturation is rejected collectively until its
field and energy semantics are specified consistently.

For spacing $h_d$, volume $V=h_x h_y h_z$, and face stiffness $A_f$, the
contribution at cell $i$ is $2 A_f (\mathbf{m}_j-\mathbf{m}_i)/(\mu_0 M_{s,i} h_d^2)$.
Each owned positive-direction face contributes $A_f V\|\mathbf{m}_j-\mathbf{m}_i\|^2/h_d^2$
to the rank-local energy. Summation over ranks counts each face once, including
faces crossing a partition. $x,y,z$ and $n_x,n_y,n_z$ are integer cell indices
and counts (dimensionless), $h_d$ is in m, $V$ in m³, $A_f$ in J/m, $M_{s,i}$
in A/m, $\mu_0$ in N/A² and $\mathbf{m}$ is dimensionless. The field is in A/m and energy in J.

This is a candidate operator and a focused MPI test interface. It does not
activate the public distributed solver or establish runtime qualification.
The candidate requires a common grid, spacing, stage number and partition plan
on every rank. Each stage must exchange its own magnetization before boundary
cells are evaluated. Validate uneven partitions, masks, anisotropic spacing,
field response on both sides of a cut and the energy directional derivative.

The managed [CPU MPI checks](../guides/docker-development-architecture.md#lokalne-testy-cpu-mpi-dla-microlaba)
ran the serial-reference comparison on one host with 1, 2, 3 and 4 processes.
This covers the small test grids and the supported boundary conditions only.

##### CPU MPI LLG candidate

The CPU MPI candidate advances one shared fixed-step LLG trajectory using the
normalized RK4 stages specified by the [canonical LLG contract](0960-canonical-llg-time-domain-solver-and-qualification-contract.md).
Each stage exchanges its own magnetization before evaluating exchange and the
uniform Zeeman field. With $k_1,\ldots,k_4$ denoting the LLG derivatives in
s$^{-1}$ and $\Delta t$ in s, the candidate update is the unit-sphere
projection of $\mathbf{m}^n+\Delta t(k_1+2k_2+2k_3+k_4)/6$.
Inactive cells retain their input state. All ranks must agree on parameters,
finite stage values and the final field evaluation before publishing the new
state. Global energy is the sum of owned contributions in J and maximum
torque $|\mathbf{m}\times\mathbf{H}|$ is in A/m. A rejected or failed
attempt leaves the accepted magnetization and physical time unchanged.

The candidate initially supports scalar exchange and a constant external
field on open boundaries. The distributed FFT demagnetization and public
execution routes require separate qualification. The single-host MPI tests
compare individual owned cells against an independent serial calculation and
exercise a cross-partition disturbance and invalid input on one rank.

##### CPU MPI demagnetization test oracle

The small-grid test oracle evaluates the open-boundary Newell tensor for each
source and destination cell pair and streams source blocks between ranks.
For a source magnetization $\mathbf{M}_j=M_{s,j}\mathbf{m}_j$ in A/m, the
field is $\mathbf{H}_{\mathrm{demag},i}=-\sum_j\mathsf{N}_{ij}\mathbf{M}_j$,
where $\mathsf{N}_{ij}$ is the dimensionless cell-averaged demagnetizing
tensor. The energy is $-\mu_0 V\sum_i\mathbf{M}_i\cdot
\mathbf{H}_{\mathrm{demag},i}/2$ in J. Inactive sources are zero. The test
uses the Newell 27-point stencil for nearby cells and a split Gauss–Legendre
volume integral for separated cells in a film. The latter avoids cancellation
in the stencil at large lags. Its work grows quadratically with cell count, so it is
limited to small validation fixtures. It is not a production solver or an FFT
implementation. The distributed FFT, its normalization, and its memory
scaling remain unqualified.

##### Energy density and scalar output

A compatible per-cell exchange energy density is obtained by splitting face contributions between
neighbors:

$$
e_{\mathrm{ex},i}
=
\frac{1}{2V_i}
\sum_{f=i|j}
A_f\,\frac{S_f}{d_f}\,\|\mathbf{m}_j-\mathbf{m}_i\|^2,
$$

and then

$$
E_{\mathrm{ex},h} = \sum_i e_{\mathrm{ex},i}V_i.
$$

This is the quantity that should ultimately back the canonical scalar output `E_ex`.

With sub-cell boundary correction (`boundary_correction`, note 0550) the CUDA
reductions in `backends/fdm/gpu/cuda/runtime/reductions_fp64.cu` report the
exchange energy as a sum over forward links, each counted once with weight
$A_{ij}\,w_{ij}\,\|\mathbf m_j-\mathbf m_i\|^2$. The dynamics use the field; this
energy is a diagnostic.

- **T0 (volume-weighted):** $w_{ij} = f_{i\to j}\,V/\Delta x^2$ with the full
  cell volume $V$. The T0 field carries $1/\varphi_i^{\mathrm{eff}}$ and the cell
  energy weight carries $\varphi_i^{\mathrm{eff}}V$, so $\varphi_i^{\mathrm{eff}}$
  cancels and this energy is the exact variational partner of the T0 field.
  Links to a neighbour with $\varphi_j = 0$ are skipped, as in the field. The
  per-cell density `eden_ex` (and its share of `eden_total`) uses the same
  weight: $e_{\mathrm{ex},i}=-\tfrac12\mu_0M_s\,\varphi_i^{\mathrm{eff}}\,
  \mathbf m_i\cdot\mathbf H_{\mathrm{ex},i}$, so $\sum_i e_{\mathrm{ex},i}V=E_\mathrm{ex}$
  even when $0<\varphi_i<\varphi_\mathrm{floor}$; the other terms keep $\varphi_i$.
- **T1 (boundary-corrected):** not qualified and rejected at runtime (see
  *T1 consistency* below); the reduction is kept for a later rederivation. The
  corrected field operator is not symmetric,
  because the denominator at cell $i$ uses the boundary distance on the
  opposite side of $i$, so no exact discrete energy exists. The reported energy
  uses the symmetric link weight

  $$
  w_{ij} = V\cdot\frac{1}{2}\left(
  \frac{2}{\Delta x\,(\Delta x+\delta_{\mp,i})}
  +\frac{2}{\Delta x\,(\Delta x+\delta_{\pm,j})}
  \right),
  $$

  which reduces to $V/\Delta x^2$ away from boundaries.
- **Uncorrected path with volume fractions:** the link weight uses the pair
  fraction $\tfrac12(\varphi_i+\varphi_j)\,V$, so a link has the same weight
  whichever cell it is reduced from.

Like the T0/T1 fields, these energies use open, non-periodic neighbours.

**T1 consistency (review 2026-11-02).** Note 0550 §3.2.1 writes the T1
boundary stencil with denominator $\Delta x(\Delta x+\delta)$, where the planner
defines $\delta$ as the distance from the cell centre to the boundary
($\Delta x$ when no crossing lies within one cell step). With a Neumann boundary
at $x_i+\delta$ and an interior neighbour at $x_i-\Delta x$, Taylor expansion
gives $m_{i-1}-m_i=-\Delta x\,m'_i+\tfrac12\Delta x^2m''_i+O(\Delta x^3)$ and
$m'_i+\delta\,m''_i=O(\delta^2)$, hence

$$
\partial_x^2 m\big|_i=\frac{2\,(m_{i-1}-m_i)}{\Delta x\,(\Delta x+2\delta)}+O(\Delta x),
$$

exact for quadratic profiles. The one-sided form correctly takes $\delta$ from
the boundary on the opposite side of the neighbour (an audit claim that the
two distances are swapped is not supported); the error is the factor in front
of $\delta$. Consequences with the current planner data:

- a free face aligned with the grid has $\delta=\Delta x/2$, where the exact
  discrete Neumann operator is the clamped stencil $1/\Delta x^2$ (T0 and the
  uncorrected kernel), but T1 gives $4/(3\Delta x^2)$, over-coupling by $4/3$;
- the T1 field also divides by $\varphi_i^{\mathrm{eff}}$, so for a cut cell
  the $\delta$ denominator and $1/\varphi_i^{\mathrm{eff}}$ both count the
  reduced control volume;
- the sentinel $\delta=\Delta x$ cannot distinguish "no crossing" from a
  boundary at the grid edge.

Analytic check through the public C ABI
(`scripts/benchmarks/fdm_cuda_analytic_abi_checks.py`, check 4): a three-cell
chain with $\mathbf m=(+\hat x,-\hat x,+\hat x)$ and free ends on the outer
cell faces, where the exact end-cell field is $H_x=-4A/(\mu_0M_s\Delta x^2)$.
On the CUDA build of master c6c07b8ad the uncorrected kernel and T0 give ratio
$1.0000000000000$ to the exact value and T1 gives $1.333333333333333$. Until the
stencil is rederived consistently with $\varphi$ and $\delta$, the CUDA runner
and the C ABI reject `boundary_correction="full"` with
`fdm_boundary_correction_t1_unqualified` before any allocation, with no
fallback; T0 (`"volume"`) remains available and the planner still produces the
T1 data. Check 5 of the same harness verifies the T0 density weighting above
with a cell at $\varphi=0.02$: before the change $\sum_i e_{\mathrm{ex},i}V$ differed
from $E_\mathrm{ex}$ by a relative $0.15$ (the density used $\varphi_i$).

#### 3.1.3 Demag: tensor convolution and FFT realization

The FDM demag operator on a uniform grid should be implemented as a discrete convolution

$$
H_{\mathrm{demag},\alpha}(\mathbf{r}_i)
=
-\sum_{\beta\in\{x,y,z\}}
\sum_j N_{\alpha\beta}(\mathbf{r}_i-\mathbf{r}_j)\,M_\beta(\mathbf{r}_j),
$$

where

- $\alpha,\beta\in\{x,y,z\}$,
- $\mathbf{M}_j = M_{s,j}\mathbf{m}_j$,
- $N_{\alpha\beta}$ is the cell-averaged demagnetizing tensor for rectangular cells.

For cuboidal cells, the real-space kernel should be built from analytic Newell-type formulas.
Only six real kernels are unique by symmetry:

- $N_{xx}$,
- $N_{yy}$,
- $N_{zz}$,
- $N_{xy}$,
- $N_{xz}$,
- $N_{yz}$.

The diagonal self-term is finite and must be included correctly.
This is where a physically correct FDM demag implementation differs from a naive point-dipole sum.

##### FFT realization

Because the kernel is translation invariant on a regular grid, the open-boundary demag calculation
should use FFT-based convolution:

1. form cell-centered magnetization arrays $M_x$, $M_y$, $M_z$,
2. zero-pad each array to avoid circular-wrap contamination,
3. compute forward real-to-complex FFTs,
4. multiply by the precomputed Fourier-space demag tensor,
5. inverse FFT back to real space,
6. crop the physical domain,
7. divide by the FFT normalization convention,
8. write `H_demag` in `A/m`.

For CUDA FP64 single-grid with explicit XY truncated-image demagnetization and open Z,
the runner checks the memory cost of the legacy expanded image tensor before
creating the native context. If the expanded six-component FP64 tensor exceeds
the runner's 8 GiB guard, it uses the centered XY Newell implementation shared
with the periodic multilayer operator. This computes a symmetric finite image
sum around the nearest periodic lag and uses FFT shape
`[N_x, N_y, 2N_z]`. Here `N_x, N_y, N_z` are the dimensionless physical grid counts.
The kernel uses the existing near-cell Newell and far-cell point-dipole terms.
The requested image counts, open Z, and cell sizes in metres are unchanged.
This backend decision does not depend on whether Frozen Spins are active.
The CUDA receipt identifies the centered operator as
`tensor_fft_newell_periodic_xy_centered`. Small legacy CUDA requests,
FDM CPU, and FEM keep their previous realization.

The qualification target is a resolved XY FP64 case above the expanded-memory
limit and the corresponding native periodic multilayer calculation on identical
aligned cells. Compare the active-cell field in A/m and the demagnetization
energy in J at a common initial state. With a frozen mask also require unchanged
frozen vectors and verify that the unconstrained cells are advanced. Selection
and allocation-bound tests alone do not qualify the GPU calculation.
The implementation anchors are `centered_periodic_xy_images` in
`crates/fullmag-runner/src/fdm/gpu/cuda/native.rs` and
`try_compute_periodic_xy_kernel` in
`crates/fullmag-fdm-demag/src/shifted_kernel.rs`.

In Fourier space the operator is simply

$$
\widehat{\mathbf{H}}_{\mathrm{demag}}(\mathbf{k})
=
-\widehat{\mathbf{N}}(\mathbf{k})\,\widehat{\mathbf{M}}(\mathbf{k}),
$$

with a $3\times 3$ symmetric tensor multiply at each wavevector.

##### Padding policy

For open boundaries the standard choice is at least doubled padding in each active dimension,
for example

$$
(2n_x, 2n_y, 2n_z),
$$

so that the FFT realizes the linear convolution instead of an unphysical circular one.
The exact padding policy belongs to the execution plan and provenance.
It must not leak into the shared Python semantics.

Update 2026-11-10, CPU single-layer candidate (runtime unqualified):
`ExchangeLlgProblem::create_workspace` selects an internal transform with
`pz=1` only for one physical layer, an entirely open stencil policy and open
demagnetization. All source and target cells then share the same z coordinate;
only the six Newell tensor planes at zero z displacement contribute to the
cropped convolution. The physical cell thickness and all six tensor components
are retained. XY padding and inverse normalization are unchanged.
The length-one Z transform is an identity and is skipped in the serial and
Rayon helpers, avoiding scheduling and scratch handling for each XY column.
The independent DFT and normalized round-trip test includes this shape.
The public
`FftWorkspace::new`, 3D, periodic and GPU routes retain their existing policies.
The workspace lifecycle digest includes the actual transform dimensions and
reports schema `fullmag.fdm.fft_workspace.v3`. Tests compare both AoS and SoA
fields and energy against an explicitly constructed legacy `pz=2` workspace,
including a mask hole, heterogeneous saturation magnetization and non-cubic
cells. These tests and an identical-input full-Zarr timing/parity comparison
must pass before claiming numerical qualification or a speedup.

##### GPU implementation contract

The CUDA implementation should:

- precompute and cache the Fourier-space kernel once per `(nx, ny, nz, dx, dy, dz)` geometry,
- keep `cufftHandle`s persistent across time steps,
- reuse device work buffers,
- use batched R2C/C2R transforms for the three magnetization components,
- fuse or tightly stage the $3\times 3$ complex tensor multiply,
- compute demag energy from either
  - the real-space identity
    $E_{\mathrm{demag}} = -\frac{\mu_0}{2}\sum_i V_i\,\mathbf{M}_i\cdot\mathbf{H}_{\mathrm{demag},i}$,
    or
  - an equivalent Fourier-space reduction.

##### Nonmagnetic cells

Cells outside the magnetic body should contribute zero magnetization to the convolution.
This means the demag operator is evaluated on the full padded grid. The magnetic solver state
and LLG stepping remain restricted to active cells, but that mask must not erase full-domain
observables used to inspect the surrounding airbox.

The solver field on the active magnetic support is the full active contribution sum, not a
visualization-only subset:

```{math}
:label: fdm-active-effective-field

\mathbf{H}_{\mathrm{eff},m,i}^{\mathrm{LLG}}
=
\sum_{\ell\in\mathcal{A}_{m,\mathrm{LLG}}}
\mathbf{H}_{\ell,i},
\qquad i\in\Omega_m .
```

Here $\mathcal{A}_{m,\mathrm{LLG}}$ is the complete resolved set of contributions used by the
accepted final LLG evaluation: energy-derived material terms, external and other direct drives,
and any stochastic contribution sampled for that evaluation. It is not restricted to the three
exchange/demag/Zeeman terms introduced earlier in this note. Let
$\mathcal{A}_{m,E}\subseteq\mathcal{A}_{m,\mathrm{LLG}}$ denote the energy-derived terms;
their scalar energies remain separately reduced. A direct or stochastic field may belong to
$\mathcal{A}_{m,\mathrm{LLG}}\setminus\mathcal{A}_{m,E}$ and must still be included in the
field used by LLG without acquiring a fictitious energy.

The terminal materialized `H_eff` has the same physical meaning only if it is constructed from
the same accepted state and the same contribution set,
$\mathcal{A}_{m,\mathrm{obs}}=\mathcal{A}_{m,\mathrm{LLG}}$. In particular, a stochastic
term requires the exact accepted sample/realization token; it must not be recomputed with a new
random draw. If a direct, stochastic, or other active contribution cannot be materialized under
that identity, terminal `H_eff` is unavailable rather than a partial sum. This is the full
active-sum contract; energy reporting and terminal field materialization are distinct operations.

The separate airbox observable is defined only when every listed source has been resolved and
materialized for the same state. For each of `H_demag`, `H_ext`, `H_oe`, and `H_ant`, terminal
legality additionally requires explicit `full_domain` coverage of this exact structured grid,
step, time, and state generation. A vector length equal to the grid cell count is insufficient:
the source may still be `magnetic_only`. This requirement applies to `H_ant` as well; its spatial
support must never be inferred from its name or its participation in the sum.

```{math}
:label: fdm-airbox-effective-field

\mathbf{H}_{\mathrm{eff},\mathrm{air},i}
=
\mathbf{H}_{\mathrm{demag},i}
+
\mathbf{H}_{\mathrm{ext},i}
+
\mathbf{H}_{\mathrm{oe},i}
+
\mathbf{H}_{\mathrm{ant},i},
\qquad i\in\Omega_{\mathrm{air}} .
```

An absent physical source contributes zero only when the resolved plan says that source is absent.
If a required source is not `full_domain` or has not been materialized for the same state, the
airbox observable is unavailable rather than a mixture of epochs or a reconstructed substitute.
`H_demag` is `full_domain` by the FDM observable contract. `H_ext` is `full_domain` only when
its own observable metadata says so. `H_oe` is `full_domain` only when its own observable metadata
says so. `H_ant` is `full_domain` only when its own observable metadata says so. A uniform Zeeman
source is one admissible `H_ext` case, but a material-only field is not silently promoted.
Material-only quantities such as
$\mathbf{H}_{\mathrm{ex}}$, anisotropy, DMI, magnetoelastic and thermal fields, and torque are
zero or unavailable in $\Omega_{\mathrm{air}}$ with explicit quantity metadata; they are not
airbox physics. A uniform Zeeman source can be spatially defined in the airbox, although its
energy and torque remain restricted to magnetic cells. `H_demag` is always a full-domain
observable on the FDM structured grid; this does not expand the active magnetic state or LLG
support.

#### 3.1.4 Final single-grid field snapshot contract — planned / in implementation

This is a terminal-output contract for one FDM structured grid and its airbox. It introduces no
Python constructor, parameter, `ProblemIR` field, or planner capability. The source-level pieces
exist, but there is no fresh completed CPU runtime proof and no executed CUDA-device proof for this
contract; it is therefore **planned / in implementation**, not a production qualification claim.

On a `Completed` run, the target is one atomic terminal batch containing the final magnetization
$\mathbf{m}(t_f)$ and all requested materialized fields. Every member carries the same final step
and time $t_f$ as `RunResult.final_magnetization`; a field captured from an earlier step cannot be
labeled final. The batch replaces the prior terminal materialization as one generation. Consumers
must not merge individual quantities from an older batch with quantities from the new one.

The session field metadata exposes this coordinate as `source_step` and optional
`source_time_seconds` (SI seconds). During `StepUpdate` ingestion, a finite non-negative
`StepStats.time` is copied to each received field before terminal promotion. Older nonterminal
live frames may omit `source_time_seconds` for wire compatibility, but a `Completed` terminal
batch must expose it and it must equal the current run's `solver_time_seconds`; availability or a
matching generation alone is insufficient terminal provenance.

The interactive batch described here is session-memory state, not a durable field artifact. It survives only while the
interactive session remains resident; restart, reconnect, or process recovery requires an explicit
scheduled artifact/output path and must not claim that this cache is disk persistence. `Failed` or
`Cancelled` runs do not publish a `Completed` terminal batch. They may retain a previously complete
nonterminal batch with its original step/time and status, but must not relabel it as final.

The accepted-worker path additionally captures observations from the original
solver context and binds them to the immutable final state before publishing
`accepted_quantity_bundle.v1` in CAS. This is separate from the interactive
cache above. `capture_solver_observables` and
`materialize_captured_observables` require the exact clock, layout and
magnetization digest; delayed/sampled previews cannot be relabelled final.
Dynamic drive, transport, thermal and constraint inputs remain owned by that
original context. A missing legacy capture does not authorize reconstructing
those inputs from magnetization alone. Live fields use bounded binary
generations at accepted-step cadence; the browser observes resource revisions,
not one guaranteed rendered frame for each solver iteration. These source
changes have no new runtime or CUDA qualification evidence.

Terminal capture is independent of display cadence. Producers emit one complete
catalog quantity per callback, preserving the same final M digest, clock and
carrier; the accepted worker writes private F64LE files and metadata, then
validates completeness before publishing an atomic CAS metadata bundle with
bounded binary chunks. Catalog/readiness consumers resolve metadata only.
Selecting a quantity reads that field within its admitted memory budget; this
does not provide fully out-of-core solving or chunk-selective spatial queries.
Live preview limits remain separate. FEM uses its native local-node map and
topology rather than a FDM grid; no node map is inferred from array length.

`disable_preview_3d` is a benchmark/display switch for intermediate preview payloads. It is not a
request to skip terminal scientific-field finalization, nor proof that a final field was persisted.
The planned CPU single-grid lane is responsible for host materialization and atomic replacement;
the CUDA single-grid lane must either publish the same complete contract with executed-device
evidence or report the requested terminal quantity unsupported. Source visibility, compilation,
or a CPU result cannot establish CUDA support.

#### 3.1.5 Zeeman field realization

The discrete Zeeman energy is

$$
E_{\mathrm{ext},h}
=
-\mu_0\sum_i V_i\,M_{s,i}\,\mathbf{m}_i\cdot\mathbf{H}_{\mathrm{ext},i}.
$$

The field contribution is therefore simply

$$
\mathbf{H}_{\mathrm{ext},i} = \mathbf{H}_{\mathrm{ext}}(\mathbf{r}_i,t).
$$

The CUDA scalar reduction and the per-cell `eden_ext`/`eden_total` materialization use the same
resolved external field: the uniform component, an optional static sampled profile, and active
regional field drives at the current solver time. For partial boundary cells, non-DMI energy-density
terms are multiplied by `volume_fraction` so their cell-volume sum agrees with the corresponding
global reduction. The existing DMI reduction still uses full structured-cell volume, so its density
map retains that measure until the DMI boundary-volume contract changes. These are source-level
contracts; CUDA runtime and CPU/GPU parity remain `NOT VERIFIED` in this change.

Implementation paths:

- **uniform static field**: keep one host/device vector and broadcast in the update kernel,
- **uniform time-dependent field**: evaluate the time signal once per step and broadcast,
- **sampled spatial field**: store per-cell arrays in SoA form,
- **future scripted field**: sample during lowering, never in the hot loop.

##### Current API ambiguity: `B` vs `H`

The current public `Zeeman(B=...)` surface suggests a magnetic flux density in tesla, while the
solver contract and canonical output naming use `H_ext` in `A/m`.

For physical correctness, the FDM backend should consume an external field in `A/m`.
If the public input remains `B`, the planner/runtime must convert

$$
\mathbf{H}_{\mathrm{ext}} = \frac{\mathbf{B}}{\mu_0}
$$

for vacuum units and record this conversion in provenance.
A later API cleanup should prefer an explicit `H=` surface or an explicit unit-tagged field object.

#### 3.1.6 Total field accumulation

At each FDM evaluation point, the backend must accumulate the complete resolved LLG set already
defined in {eq}`fdm-active-effective-field`; this expands the earlier three-term instructional
slice rather than contradicting it:

$$
\mathbf{H}_{\mathrm{eff},i}
=
\sum_{\ell\in\mathcal{A}_{m,\mathrm{LLG}}}\mathbf{H}_{\ell,i},
\qquad i\in\Omega_m.
$$

`H_ex + H_demag + H_ext` is only the minimum three-term case, not the definition of `H_eff`.
The interaction energies remain separate and should back separate canonical scalar outputs only
for $\mathcal{A}_{m,E}$:

- `E_ex`,
- `E_demag`,
- `E_ext`,
- later `E_total = \sum_{\ell\in\mathcal{A}_{m,E}} E_\ell`.

The canonical field outputs should remain backend-independent:

- `H_ex`,
- `H_demag`,
- `H_ext`,
- `H_eff`, subject to the same-state complete-sum condition for a terminal materialization.

#### 3.1.7 CUDA production architecture

The intended production FDM architecture remains:

- host-side planning and dispatch in Rust/C++,
- heavy compute in CUDA kernels,
- SoA device buffers,
- persistent cuFFT plans for demag,
- explicit public precision policy `single` / `double`.

Recommended kernel split:

1. `exchange_kernel` — reads `m`, writes `H_ex` and optionally exchange energy density,
2. `assemble_M_kernel` — computes `M = M_s m` for demag,
3. `fft_demag_kernel` / FFT plan execution — writes `H_demag`,
4. `external_field_kernel` or broadcast logic — realizes `H_ext`,
5. `sum_fields_kernel` — accumulates `H_eff`,
6. `llg_step_kernel` — consumes `H_eff` and advances `m`,
7. reduction kernels for `E_ex`, `E_demag`, `E_ext`, diagnostics, and norms.

This separation keeps the physics terms modular while still allowing later fusion where profiling
proves it beneficial.

### 3.2 FEM

This note is FDM-specific.
For the FEM weak forms and the MFEM/libCEED/hypre GPU architecture, see:

- `0410-fem-exchange-demag-zeeman-mfem-gpu.md`

The only invariant enforced here is semantic:
`Exchange`, `Demag`, and `Zeeman` must mean the same continuum physics in FDM and FEM.

### 3.3 Hybrid

Hybrid execution is deferred.
The most likely future hybrid use for these interactions is grid-assisted demag for FEM or coupled
mesh/grid representations.
That is a planner/backend concern, not a shared-physics change.

### FDM CPU MPI — otwarte brzegi i wspólny krok LLG

Każda ranga posiada rozłączny prostokąt w płaszczyźnie XY i pełną kolumnę Z.
Indeks globalny ma postać $x+n_x(y+n_y z)$, gdzie indeksy i rozmiary są liczbami
komórek. Wymiana korzysta z sześciu ścian i bieżącego podetapu. Na granicy
fizycznej oraz przy nieaktywnym sąsiedzie nie ma wiązania. Granica procesu
zachowuje wiązanie i przesyła stan sąsiada. Współczynnik ściany jest średnią
harmoniczną sztywności obu komórek. Energię liczy się raz, po dodatniej stronie
każdej osi. Pole Zeemana jest jednorodne i stałe w czasie kroku.

Dla pola odmagnesowującego operator FFTW MPI FP64 stosuje pasy w kolejności
$[y,x]$ dla jednej warstwy i $[y,z,x]$ dla 3D. Siatka do splotu ma podwojone
rozmiary osi fizycznych, z wyjątkiem pojedynczej warstwy Z. Zera poza zakresem
przesunięć $-(n_d-1),\ldots,n_d-1$ zapewniają otwarty brzeg. Osobne
wyrównanie ostatniego wymiaru tablicy rzeczywistej wynika z formatu FFTW i nie
zmienia rozmiaru fizycznego splotu. Rangi przekazują $M_s\mathbf m$ właścicielom
pasów, wykonują trzy transformaty proste i trzy odwrotne, po czym zwracają pole
właścicielom komórek. Nie przechowują pełnego pola na każdej randze.

```{math}
:label: fdm-mpi-demag-transform
\mathbf H_{\mathrm{demag}} = -\mathcal F^{-1}\!\left[
\widehat{\mathsf N}\,\mathcal F(\mathbf M)\right].
```

Macierz widmowa zawiera sześć niezależnych składowych symetrycznego tensora
Newella dla par jednakowych prostopadłościennych komórek. W tej konwencji
transformata odwrotna obejmuje dzielenie przez liczbę punktów siatki FFT.
Energia jest sumą wkładów komórek własnych rang.

```{math}
:label: fdm-mpi-demag-energy
E_{\mathrm{demag}}=-\frac{\mu_0\Delta V}{2}
\sum_i \mathbf M_i\cdot\mathbf H_{\mathrm{demag},i}.
```

Przy każdym podetapie RK4 lub osadzonego Dormand–Prince 5(4) pola są liczone
ponownie dla bieżącego stanu. Stan po aktualizacji jest rzutowany na sferę
jednostkową. Równanie w użytej konwencji pola $\mathrm{A\,m^{-1}}$ ma postać

```{math}
:label: fdm-mpi-llg-rhs
\dot{\mathbf m}=\frac{-\gamma_0}{1+\alpha^2}
\left[\mathbf m\times\mathbf H_{\mathrm{eff}}+
\alpha\,\mathbf m\times(\mathbf m\times\mathbf H_{\mathrm{eff}})\right].
```

Wyłączenie precesji usuwa pierwszy składnik w nawiasie. Maksimum normy wektora
osadzonego błędu, podzielone przez tolerancję, jest redukowane przez MPI MAX.
Przygotowanie uzgadnia obecność demagnetyzacji na wszystkich rangach.
Operator demagnetyzacji musi być związany z tym samym obiektem komórek,
co krok LLG, co zapewnia również zgodność komunikatora. Niezgodność zatrzymuje
przygotowanie na wszystkich rangach przed wejściem w kolektywy demagnetyzacji.
Po akceptacji końcowe pola i energia odpowiadają stanowi po projekcji. Odrzucona
próba nie zmienia magnetyzacji ani czasu. Regulator kroku korzysta ze wspólnej
polityki Fullmaga. W estymatorze używa się różnicy wag pary osadzonej przed
końcową projekcją, więc jest to estymator dla tego schematu projekcyjnego.

```{math}
:label: fdm-mpi-rk-error
 e=\max_{i\,\mathrm{aktywnych}}\frac{\left\|\Delta t\sum_s
 b_s^{\mathrm{err}}\mathbf k_{s,i}\right\|_2}{\varepsilon}.
```

| Symbol | Znaczenie | Jednostka |
|---|---|---|
| $\mathcal F$ | transformata dyskretna w konwencji z normalizacją odwrotną | $1$ |
| $\widehat{\mathsf N}$ | widmo tensora odmagnesowania | $1$ |
| $\Delta V$ | objętość komórki | $\mathrm{m^3}$ |
| $\gamma_0$ | dodatni współczynnik żyromagnetyczny dla pola H | $\mathrm{m\,(A\,s)^{-1}}$ |
| $\alpha$ | tłumienie Gilberta | $1$ |
| $\Delta t$ | czas próby | $\mathrm{s}$ |
| $\mathbf k_{s,i}$ | pochodna magnetyzacji w podetapie s komórki i | $\mathrm{s^{-1}}$ |
| $b_s^{\mathrm{err}}$ | różnica wag osadzonej pary | $1$ |
| $\varepsilon$ | tolerancja błędu wektora | $1$ |
| $e$ | znormalizowany maksymalny błąd | $1$ |

Kontrakt wewnętrzny przyjmuje pełne, regularne komórki, otwarte brzegi,
stałe parametry materiałowe podczas kroku i pole zewnętrzne stałe w czasie.
Nie obejmuje PBC, warstw o różnych grubościach, częściowych objętości ani szumu.
Wartości pola w powietrzu są wyliczane przez splot, a źródło w powietrzu jest
zerowe. Bajty w metryce operatora obejmują jawne przekazanie komórek między
właścicielami i pasami. Wewnętrzne transpozycje FFTW wymagają osobnego pomiaru.
Dla dużych odległości dokładna suma 27 składników traci cyfry znaczące.
Dla 3D przy odległości co najmniej 40 największych wymiarów komórki operator
używa wiodącego członu dipolowego, zgodnie z progiem referencji 3D.
Dla filmu jednowarstwowego zachowuje całkę objętościową Newella. Przy
oddalonych komórkach oblicza ją kwadraturą, ponieważ odejmowanie narożników
traci cyfry znaczące, szczególnie dla cienkich komórek. Różnica dwóch
niezależnych współrzędnych jednostajnych ma gęstość $1-|t_d|$ na $[-1,1]$.
Po uśrednieniu po obu komórkach daje to poniższą całkę jądra dipolowego.
Dla odległości mniejszej niż dwie największe szerokości stosowany jest
27-punktowy wzór Newella. Od dwóch szerokości używa się 12 węzłów Gaussa
na oś, od czterech ośmiu, a od 16 pięciu. Kwadratury obejmują momenty
wielomianowe do stopnia odpowiednio 23, 15 i 9. Momenty parzyste gęstości
wynoszą $2/((k+1)(k+2))$ dla parzystego $k$, a nieparzyste znikają.
Węzły i wagi wyznacza się dla tej gęstości. Przy większych odległościach
jądro jest gładkie, a pominięte momenty maleją wraz z potęgami stosunku
rozmiaru komórki do odległości. Nie jest to przybliżenie punktowym dipolem.

```{math}
:label: fdm-mpi-dipole
\mathsf N(\mathbf r) \simeq \frac{\Delta V}{4\pi |\mathbf r|^3}
\left[\mathsf I - 3\frac{\mathbf r\otimes\mathbf r}{|\mathbf r|^2}\right].
```

```{math}
:label: fdm-mpi-film-average
\mathsf N(\mathbf r)=\frac{\Delta V}{4\pi}\int_{[-1,1]^3}
\prod_{d=1}^3(1-|t_d|)
\left[\frac{\mathsf I}{|\mathbf q|^3}
-3\frac{\mathbf q\otimes\mathbf q}{|\mathbf q|^5}\right]\,d^3t,
\qquad q_d=r_d+h_dt_d .
```

Tutaj $h_d$ jest szerokością komórki w osi $d$, $t_d$ bezwymiarową
różnicą współrzędnych wewnątrz komórek, a $q_d$ składową odległości
między punktami obu komórek. Wzór całkowy obowiązuje dla rozłącznych
komórek. Odbicia osi zmieniają znak odpowiednich składowych mieszanych;
składowe mieszane na osiach są zerowe. Testy obejmują wartości referencyjne
z 80-cyfrowego wzoru Newella po obu stronach progów i niezależną
kwadraturę Gaussa–Legendre'a w splocie bezpośrednim. Błąd kwadratury
zależy od kierunku i proporcji komórki. Dla dowolnie cienkich komórek
bliskiego pola dokładność odejmowania narożników wymaga osobnej kontroli.

Wektor $\mathbf r$ oznacza przesunięcie środków komórek, a $\mathsf I$
macierz jednostkową. Wiodący względny błąd geometryczny maleje jak kwadrat
stosunku największego wymiaru komórki do odległości. W pobliżu zer pojedynczych
składowych względny błąd składowej nie jest miarodajny. Test porównuje normę
tensora z dokładną sumą w pobliżu progu dla kilku kierunków. Osobny test
filmu obejmuje przesunięcia powyżej progu i porównuje FFT z bezpośrednim
splotem. Kwalifikacja dużych siatek i silnie anizotropowych komórek wymaga
dalszej kontroli błędu.

| Symbol | Znaczenie | Jednostka |
|---|---|---|
| $\mathbf r$ | przesunięcie środków komórek | $\mathrm{m}$ |
| $\mathsf I$ | macierz jednostkowa | $1$ |
| $\mathsf N$ | tensor odmagnesowania w przestrzeni | $1$ |
| $h_d$ | szerokość komórki w osi $d$ | $\mathrm{m}$ |
| $t_d$ | różnica znormalizowanych współrzędnych w osi $d$ | $1$ |
| $q_d$ | składowa odległości między punktami obu komórek | $\mathrm{m}$ |
| $d^3t$ | element bezwymiarowej objętości całkowania | $1$ |

Testy porównują pole po indeksie globalnym i energię z bezpośrednim splotem,
uwzględniają źródła zdalne, wszystkie kierunki, otwory, anizotropowe komórki
oraz krok RK4 z demagnetyzacją. Osobne testy sprawdzają zamrożone halo,
odrzucenie RK45 i błąd wejścia na jednej randze. Wyniki na jednym hoście nie
kwalifikują transportu InfiniBand ani skalowania na węzłach PCSS. Stan wykonania
bramek należy odczytać z aktualnych wyników testów i kwalifikacji klastra.

### Ewaluacja stanu FDM CPU MPI

Pole i energie można wyznaczyć dla ustalonej magnetyzacji bez kroku LLG i bez
zmiany czasu. Ewaluacja wykorzystuje te same operatory wymiany, pola Zeemana i
opcjonalnego odmagnesowania co prawa strona LLG. Zwraca pole efektywne w
$\mathrm{A\,m^{-1}}$ dla własnych komórek każdej rangi. Poza obszarem
magnetycznym zwracane pole efektywne jest zerowe. Energie wymiany, Zeemana i
odmagnesowania w $\mathrm{J}$ oraz maksimum normy iloczynu wektorowego
magnetyzacji i pola są globalne. Maksimum ma jednostkę
$\mathrm{A\,m^{-1}}$ i nie obejmuje współczynnika żyromagnetycznego.
Bez operatora odmagnesowania jego wkład wynosi zero. To kontrakt wewnętrzny
operatora, bez odrębnego publicznego konstruktora Python ani nowego pola IR.

Wywołanie jest kolektywne. Wszystkie rangi muszą podać ten sam identyfikator
ewaluacji i pole zewnętrzne, a lokalny stan musi mieć właściwy rozmiar i
skończone wartości. Magnetyzacja aktywnych komórek musi być jednostkowa.
Bufor wyjściowy musi być osobny i mieć rozmiar lokalnej partycji. Opcjonalne
bufory pól wymiany, Zeemana i odmagnesowania również muszą być rozłączne i
mieć ten rozmiar. Rangi uzgadniają wybór buforów. Pole odmagnesowania w
buforze składowym obejmuje także powietrze. Przy wyłączonym operatorze
odmagnesowania jest zerowe. Błąd na dowolnej randze odrzuca wywołanie na
wszystkich rangach. Dane wejściowe pozostają niezmienione.
Zakres testów obejmuje wymianę, pole Zeemana i odmagnesowanie.

Testy kontraktu porównują pole, energie i maksymalny moment z niezależnym
wynikiem dla dwóch sąsiednich kierunków magnetyzacji oraz jednorodnego pola
zewnętrznego. Osobno sprawdzają odrzucenie błędnego stanu, niezgodnego pola,
identyfikatora oraz nieprawidłowego bufora na jednej randze. Test splotu
odmagnesowania pozostaje oddzielną bramką operatora.

### Sterownik FDM CPU MPI dla zarezerwowanych węzłów

Sterownik uruchamia rozproszony operator wymiany na jednej lub wielu
rangach. Format v1 przyjmuje jednorodny materiał i stan początkowy. Format
v2 odczytuje własne wiersze komórek na każdej randze. Pozwala określić
obszar magnetyczny, sztywność wymiany, nasycenie i magnetyzację początkową
w każdej komórce. Powietrze ma zerowe źródło magnetyzacji. Opcjonalna
demagnetyzacja korzysta z rozproszonego splotu Newella FFTW MPI o otwartych
brzegach. Pole wejściowe jest natężeniem
$\mathbf H_{\mathrm{ext}}$ w $\mathrm{A\,m^{-1}}$, a energie próbek są globalne w
dżulach.

Po każdym zaakceptowanym kroku wyjściowym sterownik zapisuje średnią
objętościową magnetyzacji z komórek magnetycznych posiadanych przez wszystkie
rangi. Dla jednorodnego pudełka jest to

```{math}
:label: fdm-mpi-volume-mean
\overline{\mathbf m}=\frac{1}{N_c}\sum_{i=0}^{N_c-1}\mathbf m_i.
```

Tutaj $N_c$ oznacza liczbę komórek magnetycznych, a $\mathbf m_i$ jest
bezwymiarową magnetyzacją komórki $i$. Redukcja obejmuje każdy punkt raz.
Wyniki końcowe zachowują globalny indeks $x+n_x(y+n_y z)$ niezależnie od
podziału. Wymiary $n_x,n_y,n_z$ i indeksy są bezwymiarowe.
Sterownik v2 obsługuje RK4 i RK45. RK45 stosuje skalę błędu z tolerancją
bezwzględną i względną jak w
[FEM CPU MPI](0413-fem-cpu-mpi-llg-rk4.md). Podkroki kończą się na
ustalonych chwilach próbkowania. Ostatni podkrok może być krótszy od
minimum regulatora. Jego odrzucenie zatrzymuje obliczenia.
[Kontrakt plików](../guides/cpu-mpi-spatial-model-v2.md) określa format danych i
ograniczenia oddziaływań. Czas pomiaru obejmuje pętlę kroków wraz z redukcjami
obserwabli. Wykonanie na wielu węzłach wymaga osobnej kwalifikacji.

(implementation-mapping)=
### Obwiednia walca i pole odmagnesowujące FDM w trybie T0

W uzupełnieniu do noty 0550 zakres obejmuje istniejący planer FDM i
jednosiatkowe FDM CUDA FP64. Korekta nie zmienia wyboru backendu,
trasy importu geometrii ani domyślnej maski binarnej. Nie kwalifikuje
T1, CPU dla T0, CUDA FP32 dla T0, układów wielowarstwowych dla T0,
szumu w komórkach częściowych ani żadnego wariantu FEM.

Dla walca o środku $\mathbf c$ [m], promieniu $r$ [m], wysokości
$h$ [m] oraz jednostkowej osi $\mathbf u$ [1] połówka rozpiętości
wzdłuż osi kartezjańskiej $i$ wynosi w metrach

```{math}
:label: fdm-cylinder-projection-width

b_i=\frac h2 |u_i| + r\sqrt{u_j^2+u_k^2},\qquad
\{i,j,k\}=\{x,y,z\},\qquad x_i\in[c_i-b_i,c_i+b_i].
```

Każdy punkt można zapisać jako $\mathbf c+s\mathbf u+\mathbf q$,
gdzie $|s|\le h/2$, $\mathbf q\perp\mathbf u$ i $|\mathbf q|\le r$.
Maksima obu niezależnych składników dodają się na obrzeżu podstawy.
Długość rzutu kierunku $i$ na płaszczyznę podstawy można obliczyć
z dwóch pozostałych składowych osi przez `hypot`, bez odejmowania
bliskich liczb przy osi niemal współliniowej z $i$. Ten sam wzór
obowiązuje dla obwiedni używanej przez złożenia i dla bezpośredniej
wokselizacji walca. Pozostaje dotychczasowe zaokrąglanie liczby komórek
oraz sprawdzanie ich środków. Zmiana rozpiętości może zmienić początek
siatki, liczbę komórek, nakładanie obiektów i identyfikatory geometrii.
Należy wtedy odbudować plan wraz z danymi zależnymi od siatki.

Dla aktywności $\chi_j\in\{0,1\}$, ułamka objętości
$\varphi_j\in[0,1]$, magnetyzacji nasycenia $M_{s,j}$ [A/m] i
kierunku $\mathbf m_j$ [1] źródłem T0 w splocie jest

```{math}
:label: fdm-masked-fft-t0

\mathbf M_j^{(0)}=\chi_j\varphi_j M_{s,j}\mathbf m_j,\qquad
\mathbf H^{(0)}_{d,i}=-\sum_j N^{\rm coarse}_{ij}\mathbf M_j^{(0)} .
```

Tensor Newella $N^{\rm coarse}_{ij}$ jest bezwymiarowy, a oba
pola mają jednostkę A/m. Maska wyłącza próżnię jako źródło także
przy niezerowej zawartości wektora magazynowanego poza magnesem.
Pole wizualne w próżni pozostaje mierzalne. Energia komórki aktywnej
ma wagę $-\mu_0\varphi_i M_{s,i}\Delta V\,\mathbf m_i\cdot
\mathbf H^{(0)}_{d,i}/2$ [J], gdzie $\Delta V=\Delta x\Delta y\Delta z$
[m³]. Wymiana korzysta z istniejących udziałów powierzchni $f_{ij}$
[1] i progu $\varphi_{\min}$ z sekcji 3.1 noty 0550. Próg wymiany nie
powiększa momentu dipolowego.

W T0 wystarcza pełny splot z siatki zgrubnej. W sekcji 3.2.2 zastrzeżono
dla przyszłego T1 różnicę między osobno obliczonym polem na
podkomórkach a polem siatki zgrubnej. Dawny czynnik
$(\varphi_i\varphi_j-1)N^{\rm coarse}_{ij}$ nie oblicza pierwszego
składnika. Dla pary z $\varphi_i=\varphi_j=1/2$ i składowej $xx$
łącznie z FFT dawał tylko $1/4$ oczekiwanego pola T0. Dla pojedynczego
źródła z $N_{xx}=1/3$, $M_s=600\,000$ A/m, $m_x=1$ wynikiem T0 jest
$-100\,000$ A/m, a błędnym wynikiem $-25\,000$ A/m. Dodatkowo dawny
producent zapisywał `xx, yy, zz, xy, xz, yz`, a kernel interpretował
`xx, xy, xz, yy, yz, zz`. Sama permutacja nie przywraca zgodności.

#### Python, IR i wykonanie

`Cylinder(radius=..., height=..., axis=...)` przekazuje długości w SI
oraz bezwymiarowy kierunek do `GeometryEntryIR::Cylinder`. Planer
normalizuje oś i odrzuca zera oraz wartości nieskończone i NaN.
Jawne `boundary_correction("volume")` lub alias `"T0"` ustawia
`backend_policy.discretization_hints.fdm.boundary_correction` na
`"volume"`. Brak wartości lub `"none"` zachowuje tryb binarny.
Odpowiednie dane w `FdmPlanIR.boundary_geometry` to $\varphi$ oraz
sześć kierunkowych $f$. T0 nie produkuje ani nie wysyła tablic
$\Delta N$. Pola historyczne pozostają w formacie IR i w ABI dla
zgodności odczytu. Plan z żądaniem dawnej korekty wymaga przebudowy
przed uruchomieniem. Żądanie `"full"` pozostaje jawne i nie wykonuje
się jako T0. Powód odrzucenia T1 podano w analizie zgodności tego schematu.

#### Dowody liczbowe i warunki walidacji

- Dla $r=h/2=20$ nm i osi $(1,0,1)/\sqrt2$ otrzymujemy
  $(28{,}284271,\ 20,\ 28{,}284271)$ nm. Dawna obwiednia o połówkach
  $(20,20,20)$ nm pozostawiała ułamek
  $\frac4\pi\int_0^1\min(1,\sqrt2-t)\sqrt{1-t^2}\,dt=0{,}88216351$
  objętości. Tutaj $t$ jest bezwzględną współrzędną poprzeczną w
  płaszczyźnie $xz$, podzieloną przez promień. Niezależne całkowanie
  metodą prostokątów w 200 000 środkach i zliczenie środków wokseli
  przy kroku 1 nm dały odpowiednio tę wartość oraz $49\,840$
  aktywnych komórek w poprawionej obwiedni $57\times40\times57$.
- Dla kuli o średnicy 8 komórek, w pudełku $8^3$ i przy $4^3$
  podpróbkach w każdej komórce, niezależne zliczenie daje w stosunku
  do objętości kuli $1{,}044454$ dla maski środkowej, $1{,}005754$
  dla samych $\varphi$ i $0{,}942340$ dla $\chi\varphi$. Przy $8^3$
  podpróbkach ostatnia liczba wynosi $0{,}937619$. Zagęszczenie samego
  próbkowania nie przywraca momentu w pominiętych komórkach. Zmiana
  zbioru aktywnego wymaga osobnego sprawdzenia wymiany, masek regionów,
  warunków brzegowych, energii i stabilności. Ta korekta pozostawia
  definicję zbioru aktywnego bez zmian.
- Szum Browna obecnie korzysta z pełnego $\Delta V$. Gdyby efektywny
  moment termiczny miał objętość $\varphi_i\Delta V$, odchylenie
  standardowe szumu musiałoby wzrosnąć o $1/\sqrt{\varphi_i}$
  przy stałych pozostałych parametrach. Dla $\varphi_i=1/4$
  oznaczałoby to dwukrotną zmianę amplitudy. Szczegóły dyskretyzacji
  stochastycznej należą do noty 0406. Nie zmieniono szumu ani progów.
- Dla dwukomórkowej próby z maską $(1,0)$, $\varphi=(1/2,1/4)$,
  $m_x=(1,1)$, $M_s=600\,000$ A/m i syntetycznym symbolem
  $N_{xx}=(1-\cos k_x)/3$ niezależna czteropunktowa DFT po dopełnieniu
  zerami daje $H_x=(-100\,000,\ 50\,000)$ A/m na aktywnej komórce
  i w próżni. Dopuszczenie drugiego źródła dałoby $(-75\,000,0)$ A/m.
  Przy kroku $2$ nm energia pierwszej komórki wynosi
  $\mu_0\Delta V M_s^2\varphi_0^2/6=1{,}50796447\cdot10^{-22}$ J.
  Jest to kontrola pakowania, maski i energii przy zadanym widmie,
  niezależna od jakości samego przybliżenia Newella.
- Testy regresji muszą sprawdzić maskę końców pochylonego walca z obiema
  orientacjami osi, brak tablic korekcji w planie, odmowę starych
  deskryptorów, zachowanie odmowy T1 oraz pole T0 przez publiczne
  ABI dla źródła częściowego i nieaktywnego. Powyższe rachunki są
  niezależnymi kontrolami liczbowymi. Kompilacja, testy natywne i
  kwalifikacja GPU wymagają odrębnego dowodu.

| Symbol | Znaczenie | SI |
|---|---|---|
| $\mathbf c$ | środek walca | m |
| $r$ | promień walca | m |
| $h$ | wysokość walca | m |
| $\mathbf u$ | jednostkowy kierunek osi walca | 1 |
| $b_i$ | połowa szerokości obwiedni | m |
| $x_i$ | współrzędna punktu walca | m |
| $\chi_j$ | wskaźnik aktywności magnetycznej | 1 |
| $\varphi_j$ | udział objętości komórki | 1 |
| $M_{s,j}$ | magnetyzacja nasycenia | A/m |
| $\mathbf m_j$ | kierunek magnetyzacji | 1 |
| $\mathbf M_j^{(0)}$ | średnia magnetyzacja źródłowa | A/m |
| $\mathbf H^{(0)}_{d,i}$ | pole odmagnesowujące | A/m |
| $N^{\rm coarse}_{ij}$ | tensor odmagnesowania w siatce FDM | 1 |

## 4. API, IR, and planner impact

(python-api)=
### 4.1 Python API surface

The shared Python API already has:

- `fm.Exchange()`,
- `fm.Demag()`,
- `fm.Zeeman(...)`.

For this interaction set, the API should eventually support:

- `Zeeman` as either a uniform field, sampled field, or time signal,
- explicit unit semantics for the external field,
- no FDM-only leakage such as cell indices or FFT padding choices.

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `fm.Exchange()` | `Exchange` | empty constructor | $1$ | no arguments | exchange energy term | FDM/FEM authoring | `energy_terms[].kind=exchange` |
| `fm.Demag(model="airbox")` | `Demag` | `model=None` (`auto`) | $1$ | model/variant vocabulary | demagnetization term and realization request | FDM/FEM authoring; lane gated | `energy_terms[].kind=demag` plus realization |
| `fm.Zeeman(B=(Bx, By, Bz))` | `Zeeman` | required | T at the transitional API boundary | three finite values | external-field request; planner normalizes to $H$ | FDM/FEM authoring; unit conversion gated | `energy_terms[].kind=zeeman` plus normalized field |

```python
# %% Import
import fullmag as fm

# %% Shared interaction intent
exchange = fm.Exchange()
demag = fm.Demag(model="airbox")
zeeman = fm.Zeeman(B=(0.0, 0.0, 20e-3))

# %% Canonical lowering smoke check
assert exchange.to_ir()["kind"] == "exchange"
assert demag.to_ir()["kind"] == "demag"
assert zeeman.to_ir()["kind"] == "zeeman"
```

(problem-ir)=
### 4.2 ProblemIR representation

The shared IR should remain backend-neutral:

- `EnergyTermIR::Exchange`,
- `EnergyTermIR::Demag`,
- `EnergyTermIR::Zeeman`.

However, the execution plan for FDM must carry more realized data than the current exchange-only
slice. In particular, a future `FdmPlanIR` for these interactions will need:

- active mask,
- realized material payloads (`M_s`, `A`, `alpha`),
- external field payload in `A/m`,
- demag realization metadata (open boundary, kernel geometry, padding policy),
- output scheduling for `H_demag`, `H_ext`, `E_demag`, `E_ext`.

These are execution-plan fields, not shared `ProblemIR` fields.

(round-trip-and-failure-semantics)=
### 4.3 Planner, round-trip, and capability-matrix impact

The planner should own:

- Box/Cylinder/imported-geometry lowering to a regular grid,
- active mask construction,
- per-cell material realization,
- seeded/random `m0` realization,
- external-field sampling and unit normalization,
- demag kernel planning and padding decisions,
- precision propagation into the executable FDM plan.

The Python request is the **requested intent**; the normalized `ProblemIR` and
planner result are the **resolved execution**. The exporter must preserve both
without turning an FDM-only hint into shared physics. Validation errors are
reported before lowering, and unsupported combinations remain explicit instead
of falling back to a different interaction, precision, or boundary policy.

Current executable FDM plans still carry uniform material constants only. If a used material
contains per-cell material fields such as `ms_field`, `a_field`, `alpha_field`, `ku*_field`, or
`kc*_field`, the FDM planner must reject the plan with an explicit unsupported-capability
diagnostic rather than lowering the material to uniform constants and silently dropping the field.

The capability matrix should continue to distinguish clearly between:

- semantic legality,
- internal numerical reference,
- public executability.

For this topic, `Exchange + Demag + Zeeman` are now executable in the public FDM path:

- CPU reference FDM executes the full interaction set in `double`,
- native CUDA FDM executes the same interaction set in `double`,
- native CUDA `single` exists as an implementation path but remains unqualified for public use
  until the documented calibration tiers are completed.

(validation)=
## 5. Validation strategy

### 5.1 Analytical checks

#### Exchange

- Uniform magnetization must give `H_ex = 0` and `E_ex = 0`.
- A one-dimensional sinusoidal state
  $$
  \mathbf{m}(x)=(\cos kx, \sin kx, 0)
  $$
  should satisfy
  $$
  \mathbf{H}_{\mathrm{ex}} = -\frac{2A}{\mu_0 M_s}k^2\mathbf{m}.
  $$
- For a two-material interface, the discrete face-flux form should converge under refinement and
  must not reduce to a cell-local `A_i \nabla_h^2 m_i` artifact.

#### Demag

- Uniformly magnetized ellipsoids should reproduce the expected demag tensor relation
  $$
  \mathbf{H}_{\mathrm{demag}} = -\mathbf{N}\mathbf{M}
  $$
  within discretization error.
- Thin-film and long-rod limiting cases should show the correct shape-anisotropy trend.
- The kernel symmetry
  $$
  N_{\alpha\beta}(\mathbf{r}) = N_{\beta\alpha}(\mathbf{r})
  $$
  and parity properties should be verified in precomputation tests.

#### Zeeman

- With Zeeman as the only field and high damping, magnetization should relax toward the external
  field direction.
- Unit tests must explicitly verify the `B -> H` conversion path if the public API keeps `B`.

### 5.2 Cross-backend checks

- FDM CPU double vs CUDA double for exchange remains the first calibration tier.
- FDM CPU double vs CUDA double for `Exchange + Demag + Zeeman` must be checked on small
  deterministic open-boundary problems.
- Once FEM exists, compare FDM/FEM on the same physical geometry after projection to common
  observables (`E_ex`, `E_demag`, total magnetization, sampled fields).

### 5.3 Regression tests

- exchange stencil tests on tiny grids,
- heterogeneous-exchange interface test,
- Newell-kernel symmetry and self-term tests,
- FFT demag parity test against direct $O(N^2)$ summation on tiny grids,
- Zeeman unit-conversion tests,
- artifact tests for `H_demag`, `H_ext`, `E_demag`, `E_ext`,
- GPU parity suite:
  - CPU double vs GPU double,
  - GPU double vs GPU single.

## 6. Completeness checklist

- [x] Python API (shared semantics)
- [x] ProblemIR (shared semantics)
- [x] Planner-facing design
- [x] Capability-matrix implications documented
- [x] FDM backend fully implemented for this whole interaction set
- [ ] FEM backend
- [ ] Hybrid backend
- [x] Outputs / observables fully wired for this whole interaction set
- [ ] Tests / benchmarks complete
- [x] Documentation

(limitations)=
## 7. Known limits and deferred work

- The current public executable FDM path exposes demag and Zeeman through both the CPU reference
  engine and the native CUDA backend in `double`.
- Periodic demag, multilayer demag, and nonuniform FFT variants are deferred.
- Interface-specific exchange terms beyond ordinary material jumps are deferred.
- Public `single` precision remains deferred until GPU `double` vs GPU `single` qualification is
  frozen as part of the calibration policy.
- The current `Zeeman(B=...)` API should be treated as transitional until units are made explicit.
- The final scientific artifact layer should move beyond transitional JSON/CSV bootstrap storage.

(scientific-bibliography)=
## 8. References

1. W. F. Brown, *Micromagnetics*, Interscience, 1963.
2. A. Hubert and R. Schäfer, *Magnetic Domains*, Springer, 1998.
3. A. Aharoni, *Introduction to the Theory of Ferromagnetism*, 2nd ed., Oxford University Press.
4. A. J. Newell, W. Williams, and D. J. Dunlop, “A generalization of the demagnetizing tensor for
   nonuniform magnetization,” *J. Geophys. Res.* 98(B6), 9551–9555 (1993).
5. D. M. Fredkin and T. R. Koehler, “Hybrid method for computing demagnetizing fields,”
   *IEEE Trans. Magn.* 26(2), 415–417 (1990).

(source-code-index)=
## Source-code index

| Claim | Path | Symbol | Responsibility | Lane | Evidence status |
|---|---|---|---|---|---|
| fdm_mpi_newell | `backends/fdm/cpu/distributed/newell.cpp` | `newell_tensor` | Oblicza tensor Newella dla przesunięcia komórek. | FDM CPU MPI | Źródła, kwalifikacja wymagana |
| fdm_mpi_fft | `backends/fdm/cpu/distributed/demag_fft.cpp` | `DemagOperator::apply` | Wykonuje rozproszony splot i oblicza lokalną energię. | FDM CPU MPI | Źródła, kwalifikacja wymagana |
| fdm_mpi_fft_layout | `backends/fdm/cpu/distributed/demag_fft.cpp` | `real_index` | Wyznacza pozycję komórki w pasie FFTW. | FDM CPU MPI | Źródła, kwalifikacja wymagana |
| fdm_mpi_reserved_solve | `native/mpi/solve_fdm.cpp` | `solve_fdm` | Steruje RK4 i RK45, redukuje średnią i zachowuje indeksy punktów. | FDM CPU MPI | Kwalifikacja klastra wymagana |
| fdm_mpi_scaled | `backends/fdm/cpu/distributed/llg.cpp` | `LlgStepper::rk45_scaled` | Stosuje skalę tolerancji względnej i ogranicza krok do granicy próbki. | FDM CPU MPI | Kwalifikacja wymagana |
| fdm_mpi_spatial_test | `native/mpi/tests/spatial.py` | `run` | Porównuje wyniki przestrzenne i rozwiązanie analityczne na jednej i trzech rangach. | FDM CPU MPI | Kwalifikacja wymagana |
| fdm_mpi_llg_evaluate | `backends/fdm/cpu/distributed/llg.cpp` | `LlgStepper::evaluate` | Wyznacza pole i globalne energie ustalonego stanu. | FDM CPU MPI | Test analityczny MPI |
| fdm_mpi_llg_evaluate_test | `backends/fdm/tests/mpi_llg_cases.hpp` | `evaluate_case` | Sprawdza wartości analityczne i kolektywne odrzucenie. | FDM CPU MPI | Test kontraktu MPI |
| fdm_mpi_llg_rhs | `backends/fdm/cpu/distributed/llg.cpp` | `LlgStepper::rhs` | Składa pola i oblicza pochodną LLG. | FDM CPU MPI | Źródła, kwalifikacja wymagana |
| fdm_mpi_fft_test | `backends/fdm/tests/mpi_demag_cases.hpp` | `serial_step` | Porównuje krok z bezpośrednim splotem. | FDM CPU MPI | Źródła, kwalifikacja wymagana |
| fdm_mpi_demag_binding | `backends/fdm/cpu/distributed/demag_fft.cpp` | `DemagOperator::cells` | Udostępnia tożsamość właściciela komórek. | FDM CPU MPI | Test powiązania |
| fdm_mpi_llg_prepare | `backends/fdm/cpu/distributed/llg.cpp` | `LlgStepper::prepare` | Uzgadnia tryb i powiązanie operatorów. | FDM CPU MPI | Test powiązania |
| fdm_mpi_llg_contract | `backends/fdm/tests/mpi_llg_cases.hpp` | `run` | Sprawdza różne powiązania i odrzucenie wywołane na jednej randze. | FDM CPU MPI | Test kontraktu |
| fdm_mpi_grid | `backends/fdm/cpu/distributed/grid.cpp` | `build_grid_partition` | Validates and partitions global XY cells with full Z columns. | FDM CPU MPI candidate | Single host, 1–4 ranks |
| fdm_mpi_halo | `backends/fdm/cpu/distributed/halo.cpp` | `begin_halo` | Posts face-neighbor stage transfers on the dedicated communicator. | FDM CPU MPI candidate | Single host, 1–4 ranks |
| fdm_mpi_exchange | `backends/fdm/cpu/distributed/exchange.cpp` | `ExchangeOperator::apply` | Computes owned face fields and single-counted local exchange energy. | FDM CPU MPI candidate | Single host, 1–4 ranks |
| fdm_mpi_llg | `backends/fdm/cpu/distributed/llg.cpp` | `LlgStepper::rk4` | Collective projected RK4 with stage-specific exchange and final observables. | FDM CPU MPI candidate | Focused 2/3-rank serial comparison pending |
| fdm_mpi_rk45 | `backends/fdm/cpu/distributed/llg.cpp` | `LlgStepper::rk45` | Projected embedded attempt with maximum vector error and atomic commit. | FDM CPU MPI candidate | Focused rejection tests pending |
| fdm_mpi_film_average | `backends/fdm/cpu/distributed/newell.cpp` | `film_average` | Całkuje jądro filmu kwadraturą dla różnic współrzędnych komórek. | FDM CPU MPI | Kwalifikacja wymagana |
| fdm_mpi_film_oracle | `backends/fdm/tests/mpi_demag_oracle.hpp` | `film_tensor` | Integruje jądro filmu niezależną kwadraturą Gaussa–Legendre’a. | FDM CPU MPI test | Kontrola liczbowa |
| fdm_mpi_demag_oracle | `backends/fdm/tests/mpi_demag_oracle.hpp` | `newell_tensor` | Test-only compensated Newell cell-pair tensor. | FDM CPU MPI test | Numerical qualification pending |
| fdm_mpi_demag_ring | `backends/fdm/tests/mpi_demag_oracle.hpp` | `ring_field` | Streams source blocks for small-grid test convolution. | FDM CPU MPI test | Numerical qualification pending |
| fdm_mpi_test | `backends/fdm/tests/mpi_exchange.cpp` | `main` | Compares local fields and global energy with a serial face reference. | FDM CPU MPI candidate | Single host, 1–4 ranks |
| t0_plan_0 | `packages/fullmag-py/src/fullmag/model/geometry.py` | `class Cylinder` | długości i kierunek | Python | kontrakt źródłowy |
| t0_plan_1 | `crates/fullmag-plan/src/geometry.rs` | `cylinder_half_extents` | normalizacja i obwiednia | FDM CPU i GPU | kontrakt źródłowy |
| t0_plan_2 | `packages/fullmag-py/src/fullmag/world.py` | `class StudyBuilder` | jawny tryb | Python | kontrakt źródłowy |
| t0_plan_3 | `crates/fullmag-plan/src/boundary_geometry.rs` | `compute_boundary_geometry_periodic` | próbkowanie SDF | planer FDM | kontrakt źródłowy |
| t0_plan_4 | `crates/fullmag-runner/src/fdm/gpu/cuda/native.rs` | `ensure_cuda_boundary_correction_supported` | kontrola planu | FDM GPU | próba zarządzana wymagana |
| t0_plan_5 | `backends/fdm/api/c_api.cpp` | `fullmag_fdm_backend_create` | odmowa niewspieranych danych | FDM GPU | próba zarządzana wymagana |
| t0_plan_6 | `backends/fdm/gpu/cuda/interactions/demag_fp64.cu` | `pack_magnetization_fft_fp64_kernel` | źródła i splot | FDM GPU FP64 | próba zarządzana wymagana |
| t0_plan_7 | `backends/fdm/gpu/cuda/interactions/demag_fp64.cu` | `launch_demag_field_fp64` | źródła i splot | FDM GPU FP64 | próba zarządzana wymagana |
| t0_plan_8 | `crates/fullmag-plan/src/tests.rs` | `tilted_cylinder_bounds_and_voxels_include_the_cap_rims` | obwiednia i brak korekty w planie | Rust | kontrakt źródłowy |
| t0_plan_9 | `crates/fullmag-plan/src/tests.rs` | `fdm_t0_plans_volume_and_links_without_sparse_demag` | obwiednia i brak korekty w planie | Rust | kontrakt źródłowy |
| t0_plan_10 | `backends/fdm/tests/exchange_fp64_parity.cu` | `main` | jawna próba przez ABI i odmowa niezgodnych planów | FDM GPU FP64 | próba zarządzana wymagana |
| Exchange interaction | `packages/fullmag-py/src/fullmag/model/energy.py` | `class Exchange` | Public exchange-term authoring and IR lowering. | Python/FDM/FEM | executable authoring contract |
| Demagnetization interaction | `packages/fullmag-py/src/fullmag/model/energy.py` | `class Demag` | Public demagnetization realization request. | Python/FDM/FEM | executable authoring contract |
| Zeeman interaction | `packages/fullmag-py/src/fullmag/model/energy.py` | `class Zeeman` | Transitional external-field authoring contract. | Python/FDM/FEM | executable authoring contract; unit normalization gated |
| FDM effective field | `crates/fullmag-engine/src/fdm/cpu/fields.rs` | `effective_field_from_vectors` | CPU reference assembly of the effective field. | FDM CPU | runtime implementation; qualification is lane-specific |
| Runner observable assembly | `crates/fullmag-runner/src/fdm/cpu/reference.rs` | `observe_state_with_antenna_field` | Assembles same-state observables and reconstructs active/airbox effective fields. | FDM CPU | source-level owner; no terminal-batch qualification |
| Airbox visualization field | `crates/fullmag-runner/src/fdm/cpu/reference.rs` | `reconstruct_inactive_fdm_visual_effective_field` | Reconstructs full-domain visualization fields outside magnetic support. | FDM CPU | target-only observation contract |
| Full-grid materialization | `crates/fullmag-runner/src/interactive_runtime.rs` | `build_cached_grid_preview_fields` | Selectively builds live fields from one observable state. | FDM CPU | part of current path, not proof of an atomic terminal generation/batch |
| CUDA centered XY admission | `crates/fullmag-runner/src/fdm/gpu/cuda/native.rs` | `centered_periodic_xy_images` | Bound the expanded and compact allocations. | FDM GPU FP64 | selection tests; managed parity pending |
| Centered XY tensor | `crates/fullmag-fdm-demag/src/shifted_kernel.rs` | `try_compute_periodic_xy_kernel` | Assemble the finite-image tensor spectra. | FDM GPU FP64 | shared kernel; single-grid managed parity pending |
| CUDA external-energy reduction | `backends/fdm/gpu/cuda/runtime/reductions_fp64.cu` | `reduce_external_energy_fp64` | Reduces uniform, sampled, and regional external fields with partial-cell volume weighting. | FDM GPU | source-level contract; runtime parity `NOT VERIFIED` |
| CUDA exchange field (uniform-table branch) | `backends/fdm/gpu/cuda/interactions/exchange_fp64.cu` | `exchange_field_fp64_kernel` | fp64 exchange field; the standard launch takes the uniform-Laplacian branch when every region-pair entry equals A. | FDM GPU | kernel timing and field difference measured by `scripts/benchmarks/cuda_exchange_region_bench.cu` |
| CUDA uniform exchange-table flag | `backends/fdm/api/c_api.cpp` | `fullmag_fdm_backend_create_impl` | Builds the region-pair table and sets `Context::exchange_lut_uniform`. | FDM GPU | source-visible; exercised by the FDM GPU hot-loop benchmark runs |
| CUDA energy-density materialization | `backends/fdm/gpu/cuda/interactions/energy_density_fp64.cu` | `launch_energy_density_observable` | Materializes external and total density using the resolved field sources and current volume measure. | FDM GPU | source-level contract; runtime parity `NOT VERIFIED` |
| CPU terminal outcome | `crates/fullmag-runner/src/fdm/cpu/reference.rs` | `execute_reference_fdm` | Returns CPU run outcome and scheduled fields. | FDM CPU | part of current path, not proof of an atomic terminal generation/batch |
| Preview-disable switch | `crates/fullmag-cli/src/live_workspace.rs` | `feature_flags` | Reads the benchmark/display preview configuration. | CLI control plane | does not qualify or replace terminal field finalization |
| Session field promotion | `crates/fullmag-cli/src/live_workspace.rs` | `ingest_preview_fields_from_update` | Promotes incoming fields individually into session state. | CLI control plane | part of current path, not proof of an atomic terminal generation/batch |
| Field source-time transport | `crates/fullmag-runner/src/types.rs` | `LivePreviewField` | Carries the optional solver-time provenance for live and terminal fields. | Runner/API | source-level contract; terminal proof remains lane-gated |
| Field metadata resource | `crates/fullmag-api/src/schemas/fields.rs` | `FieldMeta`, `FieldDescriptor` | Exposes `source_time_seconds` with SI-second semantics to resource consumers. | API | source-level contract; terminal proof remains lane-gated |
| Accepted original-context fields | crates/fullmag-runner/src/accepted_materialization.rs | capture_solver_observables, materialize_captured_observables | Copy complete same-clock fields and bind them to the final immutable state before CAS publication. | FDM CPU/GPU | source-visible; runtime NOT VERIFIED |
| Terminal binary spool | crates/fullmag-api/src/accepted_observation_spool.rs | write_fragment | Write one complete quantity with accepted-source guards and admitted budgets. | FDM/FEM CPU/GPU | source-only; runtime NOT VERIFIED |
| Terminal binary publication | crates/fullmag-api/src/accepted_field_materialization_worker.rs | materialize_spool | Validate complete catalog and publish immutable CAS chunks plus metadata. | FDM/FEM CPU/GPU | source-only; runtime NOT VERIFIED |
| CPU single-layer transform | `crates/fullmag-engine/src/fdm/cpu/fft.rs` | `new_open_single_layer` | Retains all six zero-z-displacement Newell planes with one transform plane. | FDM CPU | source candidate; managed numerical/runtime qualification pending |
| CPU single-layer oracle | `crates/fullmag-engine/src/fdm/shared/problem.rs` | `open_single_layer_workspace_matches_legacy_aos_and_soa_oracle` | Compares fields and energy against the legacy transform. | FDM CPU | executable regression; not yet run |
