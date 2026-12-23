# Relaxation algorithms for FEM micromagnetics on MFEM/libCEED/hypre with GPU

- Status: executable implementation paths for LLG/PG-BB/NCG; qualification
  remains unvalidated; TPI under development
- Owners: Fullmag core
- Last reviewed: 2026-12-22
- Related ADRs:
  - `docs/adr/0001-physics-first-python-api.md`
- Related specs:
  - `docs/specs/problem-ir-v0.md`
  - `docs/specs/capability-matrix-v0.md`
- Related physics notes:
  - `docs/physics/0000-physics-documentation-standard.md`
  - `docs/physics/0410-fem-exchange-demag-zeeman-mfem-gpu.md`
  - `docs/physics/0430-fem-dipolar-demag-mfem-gpu-foundations.md`
  - `docs/physics/0490-fem-higher-order-and-adaptive-time-integrators-mfem-gpu.md`
  - `docs/physics/0530-shared-relaxation-stop-and-field-refresh-semantics.md`
  - `docs/physics/0500-fdm-relaxation-algorithms.md`
  - `docs/physics/0580-canonical-relaxation-equilibrium-contract.md`

The cross-layer equilibrium, legality, observable, and completion contract is
canonical in `0580`. This note retains FEM implementation and qualification
detail; any conflicting historical statement here is superseded by `0580`.

(fem-relax-problem-statement)=
## 1. Problem statement

This note defines the current FEM relaxation / energy-minimization algorithms
and the remaining roadmap beyond explicit damped LLG alone.

Current repo status relevant to this note:

- the planner can construct a `FemPlanIR` from a precomputed `MeshIR`,
- `FemPlanIR` already carries mesh data, per-node initial magnetization, material payload,
  active term flags, precision, and LLG timing parameters,
- the runner executes FEM relaxation through the maintained native FEM lanes,
- `StudyIR::Relaxation` exists. `llg_overdamped`, `nonlinear_cg`, and
  `projected_gradient_bb` have executable FEM demag paths at
  `rtol<=1e-12`; this source-level availability is not a production
  qualification. PG-BB uses direct polarized Armijo increments and never
  substitutes NCG silently. A fresh source-bound managed receipt is still
  required before any lane is promoted.
  `tangent_plane_implicit` is a CPU/MFEM development capability only:
  strict mode and forced GPU reject it, while extended mode may resolve it to
  CPU/MFEM with explicit requested/resolved provenance,
- native CPU/MFEM owns executable FEM `projected_gradient_bb` and
  FEM `nonlinear_cg` with or without demag through the
  `fullmag_fem_backend_relax_step` ABI, using
  tangent gradients, Armijo line search, sphere retraction, FEM lumped-mass
  inner products, and exchange-plus-mass preconditioned gradient directions
  with serial MFEM CG as the current default. HyprePCG/BoomerAMG remains an
  explicit opt-in qualification path via
  `FULLMAG_FEM_DIRECT_MINIMIZER_PRECONDITIONER_SOLVER=hypre`,
- native CPU/MFEM carries the development FEM
  `tangent_plane_implicit` path through the same ABI; it solves a global tangent-plane linear system with
  `mass + step * exchange` plus local uniaxial/cubic anisotropy, Zeeman tangent
  curvature, and matrix-free DMI weak-residual and demag fresh-solve actions,
  while nonconservative torques, stochastic fields, time-dependent terms, and
  interactions without matched field/energy realizations are rejected before
  every relaxation algorithm,
- GPU/libCEED residual kernels, broader preconditioning policy, and
  full-device-resident tangent-plane solves are under development, not
  runner-owned fallback paths.
- native CUDA `projected_gradient_bb` building-block kernels now live under
  `backends/fem/gpu/cuda/relaxation/`: tangent-gradient projection from
  `H_eff`, FEM lumped-mass metric reductions, and normalized nodal retraction.
  `pgbb.cpp` also owns the native GPU PG-BB preflight/step boundary reached
  from `run_backend_relaxation_step` when a GPU state is allocated. The CUDA
  branch contains the device-resident Armijo accepted-step loop and BB1/BB2
  step-size update. The native GPU path carries PG-BB on `fem_native_gpu`,
  including demag workloads at `rtol<=1e-12`, subject to capability and
  runtime gates. Runtime provenance keeps controlled compute scalar
  readbacks for Armijo/BB decisions distinct from rejected exchange hot-loop
  host sync.
- native CUDA `nonlinear_cg` now lives under
  `backends/fem/gpu/cuda/relaxation/`: it owns device-resident tangent-gradient
  reduction, FEM mass-metric dot products, normalized retraction, Armijo
  accepted-step loop, persistent search-direction state, PR+ update, rollback,
  and the native GPU NCG preflight/step boundary reached from
  `run_backend_relaxation_step` when a GPU state is allocated.
- runner capability checks keep `tangent_plane_implicit` CPU/MFEM
  development-only. Strict mode and every forced GPU request reject. Only
  extended automatic selection may resolve TPI to the CPU/MFEM development
  lane, with explicit warning and requested/resolved provenance; no hidden
  GPU-to-CPU fallback is legal while the full GPU/libCEED device-resident
  tangent-plane solve remains under development.

Shared stop/refresh semantics now live in
`0530-shared-relaxation-stop-and-field-refresh-semantics.md`. This note focuses
on how those shared controls are interpreted by the FEM stack.

The following scope concerns FEM magnetic controls. The FDM entries refer
to their separate discretization. Source coverage and runtime qualification
are recorded separately.

| Solver | Device | Realization | Qualification boundary |
|---|---|---|---|
| FEM | CPU | MFEM LLG, PG-BB and NCG. TPI is a development path. | The operator and trajectory tests in section 5 are required. No runtime result is inferred here. |
| FEM | GPU | CUDA LLG, PG-BB and NCG subject to capabilities. TPI is unavailable. | Requires device identity, accepted-step evidence and transfer checks. CPU tests cannot qualify CUDA. |
| FDM | CPU | Outside this FEM mass and stiffness formulation. | See [FDM relaxation](0500-fdm-relaxation-algorithms.md). |
| FDM | GPU | The CUDA finite-difference minimizer uses cell weights. | Its precision and acceptance policy belong to [FDM relaxation](0500-fdm-relaxation-algorithms.md). |

The quadratic **magnetization** option on linear Tet4 geometry uses
Bernstein controls at vertices and edges. For relaxation the planner
limits this option to PG-BB with explicit FEM CPU double precision,
one uniform magnetic body and supported conservative terms. It rejects
a bare sampled field, GPU preconditioning options and incompatible
constraints. This restriction is separate from the geometric order of
a mesh or the order of the scalar potential. An edge coefficient is not
a sample at the edge midpoint.

For FEM, relaxation is especially important because:

- curved geometries and open-boundary demag often make static equilibria the main target,
- explicit dynamic integration can be severely stiffness-limited,
- FE operators admit strong preconditioning and tangent-space linearization strategies.

Recommended algorithm families:

1. overdamped LLG with adaptive explicit integrator,
2. projected gradient / Barzilai–Borwein on FE nodal spheres,
3. nonlinear conjugate gradient with FE-aware preconditioning,
4. tangent-plane linearly implicit relaxation on CPU/MFEM,
5. later: manifold L-BFGS or Newton-like methods.

(fem-relax-governing-equations)=
## 2. Physical model

(governing-equations)=
### 2.1 Constrained minimization

For reduced field $m_h$ in the vector finite-element space, the
implemented constraint applies at each active free control. Frozen
values are prescribed separately. Unit control vectors allow a spatially
varying interpolant whose norm can differ from one between controls.

```{math}
:label: fem-relax-minimum

\min_{m_h\in V_h^3} E[m_h],\qquad \lVert m_i\rVert=1
\quad\text{for each free magnetic control }i .
```

With a lumped magnetic moment metric, the ambient derivative of the
discrete conservative energy is

```{math}
:label: fem-relax-derivative

F_i=\frac{\partial E}{\partial m_i}=-\mu_0 W_{ii}H_{\mathrm{eff},i}.
```

Here $W_{ii}$ is the moment in the test function for control $i$.
The negative effective field is the gradient in the corresponding
energy-weighted metric. Projecting it gives the tangent field gradient.

The tangent projection at nodal/DOF level must remain exact for the
representable state stored by the solver. Although nodal retraction targets a
unit vector, binary64 normalization can leave
$m_i\mathbin{\cdot}m_i\ne 1$ by one or more ulps. Therefore the canonical
projector is

```{math}
:label: fem-relax-projection

P_m v = v-m\frac{m\mathbin{\cdot}v}{m\mathbin{\cdot}m},
```

interpreted cellwise / nodewise according to the chosen DOF layout. Replacing
the denominator by one is not equivalent in floating-point arithmetic: a
longitudinal field can otherwise create a spurious non-orthogonal gradient
whose squared norm pollutes the Armijo slope.

For normalization retraction

```{math}
:label: fem-relax-retraction

R_m(\lambda p)=\frac{m+\lambda p}{\lVert m+\lambda p\rVert},
```

the actual derivative at the representable base state is

```{math}
:label: fem-relax-retraction-derivative

\left.\frac{dR_m(\lambda p)}{d\lambda}\right|_{\lambda=0}
=\frac{P_m p}{\lVert m\rVert}.
```

Consequently a line-search directional derivative must use this retraction
derivative, including the per-node $1/\lVert m_i\rVert$ factor; it must not
silently substitute the ambient direction. Zero-norm magnetic states remain
invalid input and are not repaired by a tolerance or projector fallback.
The binary64 projector evaluates the denominator explicitly and applies one
unconditional residual reprojection, again with the same denominator, so the
stored result is orthogonal to the stored `m` even when the first subtraction
loses low bits. This is algebraically the same projector, not a stopping
tolerance.

For the stored-chord model the sufficient-decrease test uses the
representable chord

```{math}
:label: fem-relax-chord

s_i=R_{m_i}(\lambda p_i)_{\mathrm{fp}}-m_i
```

and the current ambient energy gradient:

```{math}
:label: fem-relax-linear

\Delta E_{\mathrm{lin,fp}}
=-\mu_0\sum_i M_{s,i}V_i
 H_{\mathrm{eff},i}(m)\mathbin{\cdot}s_i.
```

The strict Armijo threshold is
$c_1\Delta E_{\mathrm{lin,fp}}$, and a trial is eligible only when this
quantity is finite and strictly negative. A zero/non-descent chord is rejected;
an unchanged chord is never accepted. For a unit state and tangent direction
in exact arithmetic, $s=\lambda p+O(\lambda^2)$, so the rule recovers the
classical $c_1\lambda\phi'(0)$ threshold. The representable form is required
because binary64 normalization can leave one component bitwise fixed even when
the analytic retraction derivative has a nonzero component. No norm, energy,
or component tolerance is introduced.

### 2.2 Torque and stopping criteria

The field torque observable is

```{math}
:label: fem-relax-torque

\tau=\max_i\lVert m_i\times H_{\mathrm{eff},i}\rVert .
```

Use physically meaningful stopping criteria:

- max torque norm,
- total-energy plateau range over a sufficiently long accepted-step window.

The norm defect and the projected residual norm are diagnostics, not stop
criteria.

The two criteria are independent, as section 3.4 of `0580` requires. Either
enabled criterion completes the stage, and a criterion that is not set counts
as false:

```{math}
:label: eq-fem-relax-stop
\mathcal C_{\mathrm{stop}}=\mathcal C_{\mathrm T}\lor\mathcal C_{\mathrm E},
\qquad
\mathcal C_{\mathrm T}=\left(\tau_{\max}\leq\varepsilon_\tau\right)_{3\ \mathrm{consecutive\ samples}},
\qquad
\mathcal C_{\mathrm E}=\left(\Delta E_{50}\leq\varepsilon_E\right).
```

Do **not** treat one small step-to-step energy delta as relaxation. The energy
criterion needs 50 accepted steps and reports `reason=energy`, also when a
configured torque tolerance is not satisfied. When both criteria hold on the
same sample, the reason is `torque`.

**No further step possible.** A state that already satisfies the torque
tolerance can have an exactly zero gradient, or no trial with a representable
lower energy. PG-BB, NCG and TPI therefore check the torque before they search
for a step. They return the unchanged state as a zero-`dt` sample until three
consecutive samples confirm the torque, and the stage converges with
`reason=torque`. A configured energy tolerance does not change this.

A state above the torque tolerance is never promoted this way. A zero gradient
ends as `numerical_stagnation`, and an exhausted line search ends as
`representability_stationary` or with a line-search error. An energy-only stage
at zero gradient also ends as `numerical_stagnation`, because a state without
accepted steps has no energy plateau.

For shared product semantics with the current FDM runner, the public
`torque_tolerance` control is expressed in `A/m` as
`max |m × H_eff|`. A derived `max_torque_T = μ0 * max_torque_Apm` observable may
still be surfaced for mumax-style comparability, but it is auxiliary and must
not replace the canonical stop threshold.
The accepted-state field reduction publishes exact `max_torque_Apm` in `A/m`,
including exact zero. `max_torque_T = mu0 * max_torque_Apm` is the equivalent
induction residual in `T`, not mechanical torque. `max_rhs_norm_per_s` is the
separate `max |dm/dt|` dynamic observable in `1/s`; no stop path reconstructs
field torque from it.

(fem-relax-symbols-and-si-units)=
### 2.3 Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---|
| $m$ | Stored vector of reduced magnetic controls | $1$ |
| $m_i$ | Reduced magnetization at active control i | $1$ |
| $m_h$ | Finite-element interpolation of the controls | $1$ |
| $V_h$ | Scalar approximation space for a reduced component | $1$ |
| $i$ | Magnetic control index | $1$ |
| $k$ | Accepted iteration or endpoint index, as specified locally | $1$ |
| $n$ | Tangent-plane iteration index | $1$ |
| $\Omega_m$ | Magnetic domain, measured by volume | $\mathrm{m^3}$ |
| $dV$ | Volume measure | $\mathrm{m^3}$ |
| $B_i$ | Magnetic shape function for control i | $1$ |
| $E$ | Conservative magnetic energy | $\mathrm{J}$ |
| $M_{s,i}$ | Saturation magnetization at a control | $\mathrm{A\,m^{-1}}$ |
| $M_s$ | Saturation magnetization inside magnetic elements | $\mathrm{A\,m^{-1}}$ |
| $V_i$ | Nodal magnetic integration volume | $\mathrm{m^3}$ |
| $W$ | Diagonal matrix of magnetic moments | $\mathrm{A\,m^2}$ |
| $\mu_0$ | Vacuum permeability in the energy metric | $\mathrm{N\,A^{-2}}$ |
| $\mu_{0,p}$ | Permeability constant in the preconditioner scale | $\mathrm{N\,A^{-2}}$ |
| $H_{\mathrm{eff},i}$ | Conservative effective field at the base state | $\mathrm{A\,m^{-1}}$ |
| $H_{d,k,i}$ | Demagnetizing field at endpoint k and control i | $\mathrm{A\,m^{-1}}$ |
| $F_i$ | Energy derivative with respect to the ambient control | $\mathrm{J}$ |
| $P_m$ | Orthogonal projector onto the control tangent plane | $1$ |
| $v$ | Vector projected to the tangent plane, here a field | $\mathrm{A\,m^{-1}}$ |
| $g$ | Tangent field gradient for the full state | $\mathrm{A\,m^{-1}}$ |
| $g_i$ | Tangent field gradient at a control | $\mathrm{A\,m^{-1}}$ |
| $p$ | Search direction in the line search | $\mathrm{A\,m^{-1}}$ |
| $q$ | Tangent perturbation for the derivative oracle | $1$ |
| $\lambda$ | Line-search step | $\mathrm{m\,A^{-1}}$ |
| $R_m$ | Normalization retraction of a control increment | $1$ |
| $p_n$ | Tangent-plane direction at iteration n | $\mathrm{A\,m^{-1}}$ |
| $\mathcal{T}_{m_n}$ | Tangent space of admissible field directions at iteration n | $\mathrm{A\,m^{-1}}$ |
| $\tau$ | Maximum field torque over active controls | $\mathrm{A\,m^{-1}}$ |
| $s_i$ | Representable normalized chord for control i | $1$ |
| $\Delta E_{\mathrm{lin,fp}}$ | Ambient linear increment on the stored chord | $\mathrm{J}$ |
| $\langle a,b\rangle_E$ | Energy-weighted inner product of two field vectors | $\mathrm{J\,A\,m^{-1}}$ |
| $a$ | First field argument of the metric | $\mathrm{A\,m^{-1}}$ |
| $b$ | Second field argument of the metric | $\mathrm{A\,m^{-1}}$ |
| $\widetilde{s}_k$ | Transported control displacement | $1$ |
| $\widetilde{y}_k$ | Transported gradient change | $\mathrm{A\,m^{-1}}$ |
| $\gamma_N$ | Relative floating-point reduction bound for N terms | $1$ |
| $N$ | Number of scalar terms in the bound | $1$ |
| $\epsilon_{64}$ | Binary64 machine epsilon | $1$ |
| $A$ | Exchange-plus-mass operator on one Cartesian component | $\mathrm{A\,m^2}$ |
| $M_C$ | Consistent magnetic mass matrix | $\mathrm{A\,m^2}$ |
| $K_A$ | Stiffness matrix including exchange stiffness | $\mathrm{J}$ |
| $\alpha_b$ | Bounded step used to construct the preconditioner | $\mathrm{m\,A^{-1}}$ |
| $u$ | Solution before tangent projection | $\mathrm{A\,m^{-1}}$ |
| $d$ | Negative projected preconditioned gradient | $\mathrm{A\,m^{-1}}$ |
| $\Delta E_{\mathrm{ex}}$ | Polarized exchange increment | $\mathrm{J}$ |
| $\widehat{\Delta E}$ | Computed direct increment used in the decision | $\mathrm{J}$ |
| $B_{\Delta E}$ | Nonnegative arithmetic allowance for the decision | $\mathrm{J}$ |
| $\Delta E_{\mathrm{upper}}$ | Upper endpoint of the energy increment interval | $\mathrm{J}$ |
| $c_1$ | Armijo sufficient-decrease factor | $1$ |
| $\Delta E_{\mathrm{ani}}$ | Uniaxial anisotropy increment | $\mathrm{J}$ |
| $\hat a_i$ | Unit anisotropy axis at a control | $1$ |
| $s_{k,i}$ | Axial component at endpoint k, distinct from the vector chord | $1$ |
| $K_{u1,i}$ | First uniaxial energy density coefficient | $\mathrm{J\,m^{-3}}$ |
| $K_{u2,i}$ | Second uniaxial energy density coefficient | $\mathrm{J\,m^{-3}}$ |
| $\Delta E_d$ | Polarized demagnetization increment | $\mathrm{J}$ |
| \varepsilon_\tau | torque tolerance | \mathrm{A\,m^{-1}} |
| \Delta E_{50} | energy range over the last 50 accepted states | \mathrm{J} |
| \varepsilon_E | energy tolerance | \mathrm{J} |
| \mathcal C_{\mathrm T} | torque criterion holds | 1 |
| \mathcal C_{\mathrm E} | energy criterion holds | 1 |
| \mathcal C_{\mathrm{stop}} | stage converged | 1 |

Subscripts $0$ and $1$ denote the accepted and trial endpoints.
Subscripts on control vectors select one Cartesian triplet. The indices
and the transpose, dot, cross and Euclidean norm operations carry no
extra SI factor. Superscript or subscript $\mathrm{fp}$ denotes the
stored floating-point result. The inner product row gives the unit for
two field arguments. Replacing either argument by a control displacement
removes one factor of $\mathrm{A\,m^{-1}}$.

(fem-relax-assumptions-and-validity)=
### 2.4 Assumptions and approximations

This note targets deterministic equilibrium search only.
Deferred:

- thermal annealing,
- string / NEB methods,
- saddle search,
- full Newton methods with exact Hessians.

(fem-relax-discrete-realization)=
## 3. Numerical interpretation

### 3.1 FDM

See:

- `0500-fdm-relaxation-algorithms.md`

### 3.2 FEM

#### 3.2.1 Algorithm A — overdamped LLG with adaptive explicit RK

This baseline reuses the dynamic right-hand side and an explicit RK method
admitted for the selected FEM lane.

Only `llg_overdamped` owns an RK integrator, `dt`, and a stage-local relaxation
clock in seconds. PG-BB, NCG, and TPI own no RK or physical/pseudo time; their
accepted line-search step is in `m/A`. Direct minimizers report zero stage time
and no synthetic `dt`.

Canonical authoring defaults must also remain aligned across Python and UI.
For `Relaxation`, the public defaults are a `torque_tolerance_apm` of
`1e-6 T/mu0`, stored in `A/m` (it replaced the earlier `1e-4 A/m`), and
`max_steps=50000`; Python, generated API, UI, and script export share them.
The `dynamics` payload is algorithm-specific: `llg_overdamped` requires it,
while the direct minimizers `projected_gradient_bb` and `nonlinear_cg` must
omit it. Those minimizers own their native search direction and line search;
rejecting an incompatible `dynamics` payload in Python authoring occurs before
ProblemIR construction and is not evidence about native convergence.

Pros:

- minimal new architecture,
- easy user mental model.

Cons:

- can be very stiffness-limited on fine meshes,
- not the best final FEM relaxation strategy.

#### 3.2.2 Algorithm B — projected gradient / BB in FE space

Compute a mass-projected gradient on controls with positive moment

```{math}
:label: fem-relax-lumped-gradient

W_{ii}g_i=\frac{1}{\mu_0}P_{m_i}F_i .
```

For the raw direction, one normalized trial has the form

```{math}
:label: fem-relax-raw-step

m_{\mathrm{trial}}=R_m(-\lambda g).
```

Section 4 describes the CPU preconditioned direction. The BB secant
continues to use changes in the tangent field gradient.

Use BB step-length formulas with line search and the physical FEM energy
weight. For nodal vectors `a` and `b`, define

```{math}
:label: fem-relax-metric

\langle a,b\rangle_E = \mu_0\sum_i M_{s,i}V_i a_i\mathbin{\cdot}b_i.
```
The admissible FEM state is a product of nodal spheres, so successive tangent
gradients must first be compared in the accepted tangent space. With the
normalization retraction, both lanes use the representable-state projection
transport `P_m(v)=v-m(m dot v)/(m dot m)` and form

```{math}
:label: fem-relax-secant

\widetilde{s}_k=P_{m_k}(m_k-m_{k-1}),
\qquad
\widetilde{y}_k=g_k-P_{m_k}g_{k-1}.
```

The weighted products of `s_tilde` and `y_tilde` have units `J m/A`, `J`, and
`J A/m` for `ss`, `sy`, and `yy`, respectively, so both BB1 `ss/sy` and BB2
`sy/yy` have the required `m/A` step unit. The CUDA and CPU reductions
accumulate the unscaled physical products. An ambient `g_k-g_{k-1}` or chord
`m_k-m_{k-1}` is not a production BB secant after a retracted step. A shared
absolute floor is forbidden because no single number can have all three
units. For `N=3 n_m` active scalar terms, both lanes instead bound reduction
roundoff with

```{math}
:label: fem-relax-roundoff

\gamma_N = \frac{N\epsilon_{64}}{1-N\epsilon_{64}}.
```

Positive curvature is numerically resolved only when
`sy > gamma_N sqrt(ss yy)`. The square-root scale has units `J`, matching
`sy`; `ss` and `yy` must also be finite and nonnegative. This one guard is
sufficient for both BB quotients because `yy` is a nonnegative sum. The
previous common `1e-6` factor is removed: while it cancelled algebraically in
exact quotients, it changed the meaning of any absolute denominator test.

The production seed and clamp remain `lambda_0=1e-6 m/A` and
`lambda in [1e-15, 1e-3] m/A`. They do not require numerical recalibration:
removing a common factor from both vectors leaves `ss/sy` and `sy/yy`
scale-equivalent apart from roundoff, and the reset divides `lambda_0` only by
a dimensionless failure count. These values are algorithmic step controls,
not dimensionless curvature tolerances.

`cuda_heterogeneous_nodal_ms_pgbb_ncg_calibration` is the named native
calibration workload for this step policy. Its three-entry realized FEM metric
has two active nodes with `Ms={4e5,9e5} A/m` and one masked node containing
large but finite sentinel values. It compares CUDA PG-BB `ss/sy/yy` and the
production CUDA NCG gradient, denominator, numerator, PR+ direction, and
descent product with independent CPU `mu0 Ms_i V_i` arithmetic over active
nodes only. The test checks that heterogeneous nodal weights and magnetic-node
mask semantics enter the adaptive BB/PR products consistently while the seed
and clamps retain their `m/A` units. It does not claim discontinuous
sharp-element `Ms` support; that remains owned by `FEM-TD-PHY-MAT-001`.

#### 3.2.3 Algorithm C — nonlinear CG with FE-aware preconditioning

Use projected gradient plus a conjugate search direction.
Recommended enhancements over the FDM version:

- use FE mass-weighted inner products,
- allow simple preconditioning, e.g. exchange-plus-mass preconditioners,
- include restart logic when conjugacy deteriorates.

The effect on iteration counts depends on the mesh, material and initial state.

#### 3.2.4 Algorithm D — tangent-plane linearly implicit relaxation

This CPU/MFEM development method requires extended execution mode.

At state $m_n$, solve for a direction $p_n$ in the tangent space

```{math}
:label: fem-relax-tangent

p_n \in \mathcal{T}_{m_n},
\qquad
m_n \cdot p_n = 0,
```

using a linearized or semi-implicit system built from the exchange, demag, DMI, and Zeeman operators.
The current CPU/MFEM implementation includes exchange, local uniaxial/cubic
anisotropy, Zeeman curvature, DMI weak-residual action, and demag fresh-solve
linear response in that implicit tangent operator. The remaining production gap
is the full GPU/libCEED/device-resident tangent-plane solve path, not the
CPU/MFEM demag operator action.
Then update via

```{math}
:label: fem-relax-tangent-update

m_{n+1}=R_{m_n}(\lambda p_n),
```

with a norm-preserving retraction.

Why this is the right production direction for FEM:

- better stiffness handling,
- natural compatibility with sparse / matrix-free FE solvers,
- preconditioning via hypre becomes meaningful,
- geometry of `|m|=1` is handled more honestly than by raw explicit RK.

Recommended software stack:

- MFEM for operator blocks and tangent-space constraints,
- libCEED for local operator application,
- hypre CG / GMRES + preconditioners for linear solves.

#### 3.2.5 Algorithm E — manifold L-BFGS / quasi-Newton (later)

A strong later option once gradient and tangent-space infrastructure are stable.
Likely very effective near equilibrium, but implementation is more involved.

#### 3.2.6 Recommended rollout order

1. Overdamped LLG + adaptive explicit RK.
2. Projected gradient + BB.
3. Nonlinear CG.
4. Tangent-plane linearly implicit relaxation.
5. Later: manifold L-BFGS.

If the project prioritizes serious FEM equilibrium quality over quick parity with FDM,
swap steps 3 and 4.

### 3.3 Hybrid

Deferred.

## 4. API, IR, and planner impact

(fem-relax-python-api)=
### 4.1 Python API surface

The following script inspects an exchange-only P1 problem on CPU. A
uniform initial field is stationary for this energy. The example tests
authoring and units without advancing a solver. The independent Ni
regression below instead uses demagnetization to generate a nontrivial
trajectory.

```python
# %% Define a magnetic film and a static exchange-only problem
import json
import fullmag as fm

study = fm.study("fem_exchange_relaxation")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(80e-9, 60e-9, 40e-9))
film = study.geometry(fm.Box(size=(42e-9, 28e-9, 14e-9)), name="film")
film.Ms = 4.0e5
film.Aex = 8.0e-12
film.alpha = 0.02
film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
study.exchange()
study.disable_demag()

# %% Request PG-BB and inspect its IR without generating a mesh
study.stages.add_relax(
    stage_id="relax", algorithm="projected_gradient_bb", tolA=1.0, max_steps=50000,
)
ir = study.to_ir(stage_index=0, include_geometry_assets=False)
print(json.dumps(ir["study"], indent=2))
```

The example requests no saved fields. Its only output is the serialized
`study` fragment in section 4.2. `study.disable_demag()` removes the demag
term entirely. The runtime can select other eligible realizations only
under their own capability checks.

| Python parameter | Type | Default | SI unit | Domain | Meaning | Backend support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `fm.study.problem_name` | `str or None` | `None` | $1$ | Nonempty when given | Study name | FEM CPU/GPU for P1 | `problem_meta.name` |
| `study.engine.backend` | `str` | `auto` | $1$ | Use fem for this example | Requested discretization | FEM CPU/GPU for P1 | `backend_policy.requested_backend` |
| `study.device.spec` | `str` | `auto` | $1$ | Use cpu here or a supported device selector | Requested device | FEM CPU/GPU for P1 | `problem_meta.runtime_metadata.runtime_selection.device` |
| `study.device.precision` | `str or None` | `None` | $1$ | Use double for magnetic P2 | Floating-point precision | FEM CPU/GPU for P1 | `backend_policy.execution_precision` |
| `study.mode.execution_mode` | `str` | `required` | $1$ | strict, extended or hybrid | Resolution policy | FEM CPU/GPU for P1 | `validation_profile.execution_mode` |
| `study.universe.mode` | `str or None` | `None` | $1$ | auto or manual when set | Domain construction mode | FEM CPU/GPU for P1 | `problem_meta.runtime_metadata.study_universe.mode` |
| `study.universe.size` | `sequence or None` | `None` | $\mathrm{m}$ | Three finite positive lengths when set | Domain side lengths | FEM CPU/GPU for P1 | `problem_meta.runtime_metadata.study_universe.size` |
| `fm.Box.size` | `sequence` | `required in this form` | $\mathrm{m}$ | Three finite positive lengths | Magnetic box dimensions | FEM CPU/GPU for P1 | `geometry.entries[].size` |
| `study.geometry.name` | `str` | `body` | $1$ | Use a distinct nonempty name | Magnet display name | FEM CPU/GPU for P1 | `magnets[].name` |
| `film.Ms` | `float` | `None before assignment` | $\mathrm{A\,m^{-1}}$ | Finite and positive for this magnet | Saturation magnetization | FEM CPU/GPU for P1 | `materials[].saturation_magnetisation` |
| `film.Aex` | `float` | `None before assignment` | $\mathrm{J\,m^{-1}}$ | Finite and positive for this material | Exchange stiffness | FEM CPU/GPU for P1 | `materials[].exchange_stiffness` |
| `film.alpha` | `float` | `0.01` | $1$ | Finite and nonnegative | Gilbert damping, unused in PG-BB | FEM CPU/GPU for P1 | `materials[].damping` |
| `fm.init.UniformMagnetization.value` | `sequence` | `required` | $1$ | Three floats, use a unit direction for relaxation | Initial reduced direction | FEM CPU/GPU for P1 | `magnets[].initial_magnetization.value` |
| `study.exchange.enabled` | `bool` | `True` | $1$ | Enable exchange explicitly | Include exchange in the energy | FEM CPU/GPU for P1 | `energy_terms[].kind = exchange` |
| `study.stages.add_relax.stage_id` | `str or None` | `None` | $1$ | Nonempty and unique when given | Pipeline stage identity | FEM CPU/GPU for P1 | `study_pipeline.nodes[].id when exported as a pipeline` |
| `study.stages.add_relax.algorithm` | `str` | `llg_overdamped` | $1$ | llg_overdamped, projected_gradient_bb, nonlinear_cg or tangent_plane_implicit | Minimization method | FEM P1 CPU/GPU except TPI on extended CPU only. Magnetic P2 uses CPU PG-BB. | `study.algorithm` |
| `study.stages.add_relax.tolA` | `float` | `omitted` | $\mathrm{A\,m^{-1}}$ | Finite, positive and exclusive with tolT | Direct field torque threshold | FEM CPU/GPU for P1 | `study.stop.torque_tolerance_apm` |
| `study.stages.add_relax.tolT` | `float` | `1e-6 if neither unit supplied` | $\mathrm{T}$ | Finite, positive and exclusive with tolA | Induction threshold divided by permeability | FEM CPU/GPU for P1 | `study.stop.torque_tolerance_apm` |
| `study.stages.add_relax.energy_tolerance` | `float or None` | `None` | $\mathrm{J}$ | Finite and positive when enabled | Energy range over a complete plateau window | FEM CPU/GPU for P1 | `study.stop.energy_tolerance_j` |
| `study.stages.add_relax.max_steps` | `int or None` | `50000` | $1$ | Positive integer excluding bool, or None to remove the budget | Maximum accepted steps | FEM CPU/GPU for P1 | `study.stop.max_steps` |
| `study.to_ir.stage_index` | `int or None` | `None` | $1$ | Index an existing stage from zero | Select the stage to inspect | FEM CPU/GPU for P1 | `study selected by index, index is not serialized` |
| `study.to_ir.include_geometry_assets` | `bool` | `True` | $1$ | False for this inspection | Control generation of geometry payloads | FEM CPU/GPU for P1 | `geometry_assets` |
| fm.RelaxStop(torque_tolerance_apm=...) | float or None | $10^{-6}\,\mathrm{T}/\mu_0$ | $\mathrm{A\,m^{-1}}$ | finite and positive; None disables the criterion | torque threshold | FDM and FEM, CPU and GPU | study.stop.torque_tolerance_apm |
| fm.RelaxStop(energy_tolerance_j=...) | float or None | None | $\mathrm{J}$ | finite and positive; None disables the criterion | threshold for the energy range over 50 accepted states | FDM and FEM, CPU and GPU | study.stop.energy_tolerance_j |
| fm.RelaxStop(max_steps=...) | int or None | 50000 | $1$ | positive integer; None removes the budget | accepted-step budget | FDM and FEM, CPU and GPU | study.stop.max_steps |
| fm.RelaxStop(max_relaxation_time_s=...) | float or None | None | $\mathrm{s}$ | finite and positive; llg_overdamped only | stage-local relaxation clock budget | FDM and FEM, CPU and GPU | study.stop.max_relaxation_time_s |

With no custom `stop` object, the stage accepts one of `tolT` and `tolA`.
Omitting both gives `torque_tolerance_apm=0.7957747154594767`. Passing
both or using the removed `tol` keyword raises `ValueError`. The
`RelaxStop` object must retain at least one active criterion or budget.
An explicit stop object and scalar aliases must agree. See the [complete
relaxation interface](0580-canonical-relaxation-equilibrium-contract.md)
for damping-only integration and optional timing controls.

The public relaxation stage is shared across backends. FEM-specific
solver choices belong in execution hints or backend policy.

Current executable subset (FEM backend; not production-qualified without a
fresh source-bound managed receipt):

- `algorithm = "llg_overdamped"`
- `algorithm = "projected_gradient_bb"`
- `algorithm = "nonlinear_cg"`

`algorithm = "tangent_plane_implicit"` remains under development. It has a
native CPU/MFEM implementation path for development and compatibility checks,
but it is not part of the production-qualified relaxation set and its
GPU/libCEED device-resident tangent-plane solve remains under development.

Status 2026-06-04: native CPU/MFEM direct-relaxation runs publish
`requested_energy_minimizer`, `resolved_energy_minimizer`, and
`energy_minimizer_realization = "native_mfem_backend_relax_step"`, and clear
`resolved_integrator` so metadata does not imply that Heun/RK time integration
executed the stage. The Rust runner selects the native ABI and owns stage
orchestration, artifacts, provenance, and live updates; it does not own FEM
line-search or tangent-plane algorithms.

Use the managed container-backed FEM qualification recipes for runtime
evidence. Record the source revision, requested device, resolved device
and receipt for the selected profile. The managed relaxation smoke validator requires monotone
`E_total`, finite final energy, valid magnetization norm defect, matching
runtime provenance/qualification metadata, and at least `1.0e-3` relative
energy decrease across the smoke trajectory. It also rejects runs where final
`max_torque_T` grows beyond `2.0x` the initial value, allowing short-line-search
torque fluctuations while catching non-relaxing or unstable trajectories.
Use `just verify-fem-relaxation-convergence` for the longer managed
container-backed LLG/PG-BB/NCG convergence gate; it raises the default run to 16
steps and requires at least `1.0e-2` relative energy decrease. Set
`FULLMAG_FEM_RELAXATION_KEEP_LOGS=1` when the runtime logs need to be preserved
as audit evidence for a local verification run.
Use `just verify-fem-relaxation-cpu-gpu-consistency-smoke` for the focused
Box500 exchange-only CPU/GPU consistency slice. It exercises the existing FEM
benchmark runner with a deterministic heun relaxation case across the active
algorithms `llg_overdamped`, `projected_gradient_bb`,
and `nonlinear_cg`. The smoke requires a separate CPU/GPU pair for each active
algorithm and intentionally excludes `tangent_plane_implicit`
because that method remains under development. It is a parity smoke, not a
replacement for the broader benchmark matrix.
Use `just verify-fem-relaxation-production-benchmark` for the broader managed
container-backed interaction-matrix gate. It runs the deterministic Box500
airbox CPU/GPU consistency preset across exchange, Zeeman, demag, anisotropy,
DMI, and STT/Oersted scenario families for the current active algorithms.
It requires per-algorithm CPU/GPU pairs for the active algorithms and strict
managed FEM runtime availability. These contracts and smokes do not replace
the FM-RELAX-017 source-bound receipt, mesh-refinement, repeatability,
independent-oracle, and FP32 gates.
The benchmark authoring path must preserve that same algorithm-specific
contract: it passes `dynamics` only for `llg_overdamped` and constructs PGBB or
NCG without `dynamics`. A matrix row rejected by this authoring validation has
not reached the managed native runtime and cannot be counted as an Armijo,
energy-monotonicity, or CPU/GPU physics result.

(implementation-mapping)=
#### Lumped CPU exchange preconditioner

For the lumped CPU/MFEM direct minimizers the tangent gradient $g$ is
represented in the diagonal magnetic moment metric $W$. Nodal material
data use the saturation times the nodal integration volume. Piecewise
constant material data use the integrated moment instead.

```{math}
:label: fem-relax-load

W_{ii} =
\begin{cases}
 M_{s,i} V_i & \text{nodal data},\\
 \displaystyle\int_{\Omega_m} M_s B_i\,dV & \text{element data}.
\end{cases}
```

The common factor $\mu_0$ in the energy scalar product cancels in the choice
of metric. For each Cartesian component we solve

```{math}
:label: fem-relax-preconditioner

A u = W g, \qquad A = M_C + (2\alpha_b/\mu_{0,p}) K_A,
  \qquad d = -P_m u .
```

Here $M_C$ is the consistent magnetic mass matrix, $K_A$ includes exchange
stiffness, and $\alpha_b$ is the proposed step clamped to
$[10^{-12},10^{-6}]\,\mathrm{m\,A^{-1}}$ for this operator only.
The coefficient helper uses
$\mu_{0,p}=1.25663706212\times10^{-6}\,\mathrm{N\,A^{-2}}$. The energy product uses
$\mu_0=4\pi\times10^{-7}\,\mathrm{N\,A^{-2}}$. Both sides of the
system have units $\mathrm{A^2\,m}$. The projection acts on the three
components after the solves. A consistent load $M_C g$ need not yield
a positive symmetric part in the $W$ metric on nonuniform meshes.

For a nonzero tangent gradient restricted to the positive-weight
subspace, $P_m g=g$ and the scalar weight at each control commutes with
the orthogonal projection. Summing over the three components, an exact
symmetric positive definite solve therefore gives

```{math}
:label: fem-relax-descent

g^T W d=-(Wg)^T A^{-1}(Wg)<0 .
```

Zero-weight and air controls supply no load. The computed sign
and finite-value checks still guard inexact solves. The consistent-mass
branch, raw direction override, GPU direction and Armijo acceptance policy
are unchanged. The consistent branch retains $M_Cg$ on the right.
The native operator test independently multiplies back by $A$ for a
nonconstant tangent vector and checks weighted reciprocity.

Both `projected_gradient_bb` and `nonlinear_cg` use FEM
lumped-mass inner products and native Armijo line search on both maintained
lanes. The CPU/MFEM lane uses exchange-plus-mass preconditioned gradients; the
preconditioner uses serial MFEM CG with a Gauss-Seidel smoother by default.
HyprePCG/BoomerAMG is kept as an explicit opt-in qualification path via
`FULLMAG_FEM_DIRECT_MINIMIZER_PRECONDITIONER_SOLVER=hypre`. CUDA resolves its own direction policy.
A device exchange-mass PG-BB solve requires compatible MFEM forms and
cooperative launch support. Its device PCG/Jacobi path and the raw
device tangent gradient are separate from the CPU change above.
`tangent_plane_implicit` is executable on the
native CPU/MFEM lane through a global tangent-plane `mass + step * exchange`
solve; it includes local anisotropy, Zeeman curvature, DMI weak-residual
action, and demag fresh-solve linear response in the implicit operator, but is
not yet a GPU/libCEED-resident tangent-plane solver.
Both CPU/MFEM and CUDA direct minimizers use a direct energy
increment. For example, subtracting two separately rounded total
energies near `1e-17 J` can obscure a physical change near `1e-33 J`.
The Armijo test must use the increment and the threshold of the same
model. It has no absolute energy window.

#### 3.2.1 Term-complete direct increments

The phrase "directly reduced increment" requires a term-complete numerical
contract. Every enabled discrete energy term is classified exactly once as a
direct increment or an explicit endpoint residual. A directly replaced term
must not also participate in endpoint-total subtraction. Any endpoint residual
must carry a subtraction-error scale derived from the magnitudes of its base
and trial operands, not from the already cancelled residual.

For the symmetric discrete CPU exchange operator `K_A`, PG-BB evaluates

```{math}
:label: fem-relax-exchange

\Delta E_{\mathrm{ex}}=(m_1-m_0)^T K_A(m_1+m_0),
```

using the same energy normalization and SI-joule convention as the canonical
exchange owner. This polarized identity remains accurate near an exchange
nullspace where separately accumulated endpoint energies cannot resolve the
descent. The reduction also reports a componentwise absolute-term sum for its
forward-error bound.

The CUDA direct-increment batch classifies every `GpuFinalScalarSlot` from the
enabled `Context` semantics. Exchange, polarized demag, external Zeeman,
uniaxial anisotropy, and interfacial/bulk DMI use qualified direct identities
exactly once. The current local direct kernel does not consume `H_drive`, so an
enabled regional drive uses its already-reduced endpoint scalar; cubic
anisotropy and magnetoelastic energy use the same explicit endpoint-residual
route. Each residual contributes `trial_q - base_q` and
`abs(trial_q) + abs(base_q)` to the operand-scale bound. The Robin boundary
diagnostic is not a separate Armijo energy because the polarized demag identity
already includes that variational boundary form. Disabled terms and observable
slots are excluded, and an unclassified energy semantic fails closed. This
prevents cancellation of a physical `1e-39 J` decrement by unrelated endpoint
totals of order `1e-17 J`.

The moment-load change preserves `c1`, BB1/BB2, restart, rollback,
demagnetization policy and torque/energy tolerances. PG-BB and NCG use the same
term-complete direct-increment owner and the model-specific threshold
for the initial trial and all eligible restarts.
The NCG search direction and PR+ update remain NCG-owned; sharing the Armijo
oracle does not substitute PG-BB or accept a failed NCG step as success. A
resolved uphill interval is rejected.
An interval overlapping the Armijo threshold is refined by a supported
uncertain owner or fails as numerical stagnation/non-convergence after state
restoration. No energy noise window or absolute raw-gradient threshold is
introduced. The authoritative design and qualification contract is
`docs/superpowers/specs/2026-07-23-fem-direct-armijo-energy-increments-design.md`.

#### 3.2.2 Accepted-step Armijo proof telemetry

The direct-increment estimate $\widehat{\Delta E}$ and its nonnegative
arithmetic allowance $B_{\Delta E}$ determine an upper endpoint in joules.

```{math}
:label: fem-relax-upper

\Delta E_{\mathrm{upper}}=\widehat{\Delta E}+B_{\Delta E}.
```

For the stored-chord model the certified inequality is

```{math}
:label: fem-relax-armijo

\Delta E_{\mathrm{upper}}\le c_1\Delta E_{\mathrm{lin,fp}}<0.
```

The formula above describes the ambient model. When the [equilibrium
contract](0580-canonical-relaxation-equilibrium-contract.md) specifies
a constrained model, use its effective increment, arithmetic allowance
and linear threshold together. The two sides of the test must refer to
the same base, trial and energy model.

Every accepted CPU/MFEM or CUDA PG-BB or NCG line-search step must export
`accepted_energy_proof_available=true`. The original stored-chord
query `fullmag_fem_backend_take_accepted_energy_proof_v1` returns the
decision once. The runner copies `accepted_energy_delta_j`,
`accepted_energy_roundoff_bound_j`, `accepted_energy_delta_upper_j` and
`armijo_increment_rhs_j` into the accepted `solver_steps.csv` row. All
four values are in joules. Rejected trials and confirmation polls cannot
publish a new decision. LLG has no Armijo proof. The development TPI
path also records its own accepted line-search decision. These fields
do not change the unversioned `fullmag_fem_step_stats` layout.

This proof is deliberately distinct from subtracting published endpoint
`E_total` values. The latter are independently accumulated observables and may
show an absolute drift dominated by cancellation at the scale of the full
energy. Such drift neither replaces nor invalidates a direct Armijo proof; it
remains a recomputation-consistency diagnostic (record count and maximum
positive drift) and must not be silently relabelled as the accepted direct
increment or used as a Task 8 acceptance gate. Task 8 instead validates every
accepted PG-BB solver-step proof row and requires the valid proof-row count to
equal the executed-step count. Conversely, the four proof fields establish only
the native line-search decision for that accepted step. They do not by
themselves qualify long-horizon convergence, torque reduction, or agreement of
recomputed total-energy trajectories.

NCG acceptance is covered by the same per-step proof contract. Its CPU initial,
preconditioned-restart, and raw-gradient-restart routes call the shared CPU
direct-increment and refinement owner. Its CUDA initial and forced-restart
routes call the shared device direct-increment batch after precomputing the
representable chord against the accepted-state `H_eff`. Every accepted route
validates and publishes the exact proof before committing solver metadata.
Endpoint-total subtraction and a monotone-total fallback are not legal NCG
acceptance criteria. Exhaustion, a non-finite chord, an unchanged trial, or an
unresolved direct-increment interval restores magnetization, cached fields,
direction history, and accepted-proof state and fails closed.

This 2026-07-27 amendment is confined to the FEM direct-minimizer line-search
subsystem. It changes no energy equation, SI unit, public Python control,
ProblemIR field, planner capability, execution selection, OpenAPI resource,
workspace surface, tolerance, or provenance vocabulary. Validation requires
CPU/CUDA source and derivative contracts, consumable accepted-proof telemetry,
the three previously failing NCG interaction groups, and the existing broader
physics/parity gates. A passing focused group is not by itself production
qualification.

#### 3.2.3 Representability-stationary termination

A trial whose retraction returns the unchanged magnetic state is never an
accepted relaxation step. CPU and GPU may report
`representability_stationary` termination only after the line search proves
that every active retracted magnetic DOF is bitwise unchanged from the current
accepted state and that no representable trial exists under the permitted step
sequence. A norm estimate, small total-energy subtraction, one unchanged node,
or one underflowed trial is insufficient. Nonmagnetic/masked DOFs do not enter
this all-active-DOF proof.

This termination commits no new state, creates no accepted `solver_steps.csv`
row, and cannot satisfy torque convergence by implication. Completion and
convergence remain governed by the canonical equilibrium contract and the
accepted-state torque/plateau evidence. CPU/MFEM and CUDA must use the same
bitwise active-DOF condition; a device lane may reduce the all-unchanged flag
without copying trial vectors to the host. CUDA PG-BB owns a persistent
accepted-state `H_eff` device vector in its relaxation workspace. That vector
is allocated and byte-accounted with backend state, copied device-to-device
once before the line search, and reused for every representable-chord reduction;
trial field evaluation cannot replace the Armijo derivative owner on later
backtracks. No line-search allocation, vector readback, synchronization, or
extra demag solve is introduced. Focused CPU and real-CUDA contracts cover all
permitted unchanged trials, masked differences, one active-DOF negative
control, and reuse of accepted `H_eff` after a rejected trial overwrites the
live field.

#### 3.2.4 Cancellation-resistant uniaxial increment

For uniaxial anisotropy with unit axis $\hat a_i$, nodal coefficient-volume
weights $K_{u1,i}V_i$ and $K_{u2,i}V_i$ in joules, and
$s_{k,i}=m_{k,i}\cdot\hat a_i$, the direct accepted trial increment must use the
factored identity

```{math}
:label: fem-relax-uniaxial

\Delta E_{\mathrm{ani}}
=-\sum_i V_i(s_{1,i}-s_{0,i})(s_{1,i}+s_{0,i})
  \left[K_{u1,i}+K_{u2,i}(s_{1,i}^2+s_{0,i}^2)\right],
```

which is algebraically identical to subtracting the canonical endpoint energy
$V_i[K_{u1,i}(1-s_{k,i}^2)+K_{u2,i}(1-s_{k,i}^4)]$ but does not first form
two nearly equal powers. Equivalently, the quadratic owner uses
$(s_1-s_0)(s_1+s_0)$, and the quartic owner multiplies that factor by
$(s_1^2+s_0^2)$. The sign, joule unit, per-node material semantics, magnetic
masking, and CPU/GPU reduction domain remain unchanged. The forward-error
owner must also accumulate an absolute component scale from the two factored
products; it must not use the already-cancelled increment as its roundoff
scale.

This identity changes only the numerical evaluation of the existing uniaxial
energy increment. It does not change `H_ani`, the public anisotropy energy,
ProblemIR, planner legality, or endpoint scalar artifacts. The native CPU and
CUDA direct-increment owners implement the same factored quadratic/quartic
contract, with a shared cancellation-focused test covering finite increments,
the descent sign, first-order directional agreement, and strict Armijo
acceptance at the observed near-aligned failure scale.

For Poisson demag, with endpoint fields from deterministic fresh solves, the
direct increment uses the polarized quadratic identity

```{math}
:label: fem-relax-demag

\Delta E_d=-\frac{\mu_0}{2}\sum_i M_{s,i}V_i
  (m_{1,i}-m_{0,i})\mathbin{\cdot}(H_{d,0,i}+H_{d,1,i}),
```

For an airbox Robin realization, the same identity remains complete: each
endpoint field is recovered from $(K+\beta M_\Gamma)u=b(M)$, so the Robin
condition is already part of $H_d$. Adding
$\mu_0\beta u^TM_\Gamma u/2$ separately double-counts the boundary form
and breaks the variational identity $\delta E/\delta m=-\mu_0M_sH_d$.
Local and exchange terms are reduced as local energy-density differences. If
the direct floating-point interval overlaps
the Armijo threshold, the native lane repeats current and trial demag snapshots
from fresh initial states at an internal stricter tolerance. A trial is
accepted on refinement only when the ordinary point estimate is at or
below the threshold and the refined upper endpoint also satisfies that
threshold. Unresolved ambiguity fails closed and restores the accepted state. No user-visible noise tolerance, algorithm substitution,
or device fallback is permitted.

For an accepted CUDA NCG endpoint $m_{k+1}$, the already evaluated tuple
$(m_{k+1}, H_d(m_{k+1}), H_\mathrm{eff}(m_{k+1}), E(m_{k+1}))$ may seed
exactly one next-step current evaluation. Reuse is legal only when the state,
drive, material, enabled-interaction, linear-solver policy, tolerance,
direct-increment refinement, device-residency, and workspace signatures all
match. The accepted endpoint token is consumed at most once. Any mismatch,
rollback, external state upload, or distinct trial endpoint invalidates the
token and requires a fresh zero-initial demag solve. This changes neither the
energy in joules nor the FEM mass metric; it removes a duplicate evaluation of
the same physical endpoint.

CPU/MFEM relaxation qualification artifacts carry an `algorithm_policy` block
with the resolved native realization, FEM mass metric, line-search policy, and
preconditioner/linear-solver contract. They intentionally do not report an
actual per-step Hypre-vs-serial preconditioner selection until the native ABI
exports that runtime measurement.

### 4.1 Energy derivative metric for direct minimizers

The field tangent gradient is intentionally retained as

```{math}
:label: fem-relax-gradient

g_i=-P_{m_i}H_{\mathrm{eff},i},
```

with units `A/m`. Its lumped-volume norm is a solver and stop-control
quantity; it is not an energy derivative and therefore remains independent of
the Armijo product. Production PG-BB/NCG directions `p` also have units
`A/m`, and the trial state is `R(m + lambda p)` with `lambda` in `m/A`.
For unit base controls and tangent directions, the exact-arithmetic physical
line-search slope with nodal lumped volumes $V_i$ is

```{math}
:label: fem-relax-slope

\frac{dE(R(m+\lambda p))}{d\lambda}\bigg|_{\lambda=0}
=-\mu_0\sum_i M_{s,i}V_i H_{\mathrm{eff},i}\mathbin{\cdot}p_i
=\mu_0\sum_i M_{s,i}V_i g_i\mathbin{\cdot}p_i,
```

with units `J A/m`. Its classical Armijo decrement
`lambda * phi'(0)` is in joules. The binary64 stored-chord model evaluates the linear term on the
representable retraction chord instead:

```{math}
:label: fem-relax-stored-chord

\Delta E_{\mathrm{lin,fp}}
=-\mu_0\sum_i M_{s,i}V_iH_{\mathrm{eff},i}(m)\mathbin{\cdot}
\left[R_m(\lambda p)_{\mathrm{fp},i}-m_i\right].
```

In the stored-chord model this value is multiplied by `c1` and published as
`armijo_increment_rhs_j`. It is required to be strictly negative. At ordinary
scales it agrees with `lambda * phi'(0)` to first order; at a representability
boundary it truthfully excludes analytic motion that did not occur in the
stored trial.
For the derivative-matrix oracle, the perturbation direction `q` and sweep
parameter `epsilon` are dimensionless; the corresponding
`mu0 * sum(Ms_i V_i g_i . q_i)` is therefore directly in joules and is
compared with a retracted central difference in joules.

CPU/MFEM PG-BB, NCG and TPI, plus CUDA PG-BB/NCG, use this nodal
`mu0 * Ms_i * V_i` weighted product for descent checks and the
ambient first-order term. `Ms_i` is
the per-node field when supplied, otherwise the material fallback; nonmagnetic
nodes contribute zero.  The same geometry is used for BB/PR+ curvature where
an energy-weighted product is required. For PR+, numerator and denominator
both have units `J A/m`, so `beta` is dimensionless. It must not replace the
RMS/max field-or-torque stopping metrics, whose `A/m` semantics are deliberately
mesh-extent independent.

CPU PR+ uses the preconditioned signed denominator
`d=sum_i mu0 Ms_i V_i g_i.z_i`. Its forward-error scale is the independently
accumulated `S_d=sum_i mu0 Ms_i V_i |g_i.z_i|`, never the PR numerator.
Positive curvature is resolved only when `d > gamma_N S_d`. For unpreconditioned CUDA NCG the denominator is the nonnegative square sum
`sum_i mu0 Ms_i V_i |g_i|^2`; its absolute-term sum is the denominator itself
and the derived roundoff check reduces to exact positivity for finite
`gamma_N < 1`. The PR numerator is not used as a denominator-roundoff proxy.

The squared lumped-volume tangent-gradient norm has units `A^2 m` and is likewise a
nonnegative sum. Consequently `norm > gamma_N norm` reduces to exact
positivity: zero is the only dimensionally justified degenerate norm, while a
negative or non-finite result is an error. No joule label or joule-valued
absolute floor is used for that stop diagnostic.

### 4.2 Directional-derivative oracle tolerance

The native interaction matrix uses a retracted central difference
`D_h=(E(+h)-E(-h))/(2h)`. Its acceptance bound contains no fixed joule
constant. At each sweep point it is derived from:

- double-precision subtraction roundoff,
  `8 epsilon_64 max(|E(+h)|,|E(-h)|)/h`;
- the central-difference/retraction truncation estimate from the sweep,
  `|D_h-D_2h|/3`;
- analytic weighted-sum roundoff. The independent analytic oracle accumulates
  each scalar product before any vector-component cancellation,
  `S_D=sum_i sum_c |mu0 Ms_i V_i H_(i,c) q_(i,c)|`, and uses `gamma_N S_D`, not
  `gamma_N |D_analytic|`, because cancellation can make the latter arbitrarily
  smaller than the forward error. The qualification output retains the field
  name `absolute_term_sum_j` and reports
  `absolute_term_granularity=scalar_component` to make this reduction
  convention explicit.

At least one sweep point must satisfy `|D_h-D_analytic|` against the sum of
those three bounds. Independently, successive Richardson estimates must
contract by at least a factor of two after accounting for their energy
subtraction roundoff. This is weaker than the ideal factor of four for a
second-order central difference, but still proves convergence rather than
merely checking finiteness. The sweep
`h={2e-3,...,6.25e-5}` brackets the observed second-order region for the
four-node P1 qualification tetrahedron without tuning an interaction-specific
absolute tolerance. Demag additionally requires the reported linear-solve
relative residual to satisfy its configured `1e-10` limit. That dimensionless
solver gate remains separate because a residual cannot be converted to joules
without an operator-condition bound.

The CPU and CUDA NCG initial-step heuristic deliberately retains the existing
lumped-volume scaling convention; it is not presented as an energy derivative
and both lanes use the same convention. The trajectory and iteration count are
not public compatibility contracts.

Qualification artifacts for a runtime-resolved energy-weighted Armijo
algorithm record `metric = "mu0_ms_fem_lumped_volume"`,
`gradient_metric = "mu0_ms_fem_lumped_volume"`, `gradient_units = "A/m"`,
`search_direction_units = "A/m"`, `line_search_step_units = "m/A"`,
`armijo_slope_units = "J A/m"`, and `armijo_decrement_units = "J"`.
This applies to CPU TPI as well as PGBB/NCG because TPI's line search uses the
same energy-weighted slope and retraction units.

The audit compatibility field `armijo_derivative_units = "J"` names the
dimensionless-direction derivative oracle
`dE(R(m + epsilon q))/d epsilon`, not the production derivative with respect
to `lambda`. It is retained for migration from the audit schema while the
additional `armijo_slope_units = "J A/m"`,
`line_search_step_units = "m/A"`, and `armijo_decrement_units = "J"` fields
state the rigorous production convention. Thus `gradient_metric` is a stable
schema alias of `metric`, not a second numerical product. Requested but
unrealized algorithms, and payloads whose realization is absent or differs
from the exact `native_mfem_backend_relax_step` identifier, do not receive any
of those resolved-runtime claims.
Old payloads that omit the new optional fields remain readable; consumers must
not infer the new convention from omission and should rerun the workload when
resolved provenance is required.

Public final-state and total-energy meanings remain unchanged. This is valid for nodal material fields. Discontinuous
element `Ms` requires the separate material-interface qualification work.

(fem-relax-problem-ir)=
### 4.2 ProblemIR representation

The example emits this complete `ir["study"]` value. There is no
`dynamics` member because the selected algorithm has no integrator.

```json
{
  "kind": "relaxation",
  "algorithm": "projected_gradient_bb",
  "stop": {
    "torque_tolerance_apm": 1.0,
    "max_steps": 50000
  },
  "sampling": {
    "outputs": []
  }
}
```

The enclosing request records `backend_policy.requested_backend="fem"`,
`backend_policy.execution_precision="double"` and
`validation_profile.execution_mode="strict"`. The device request is
`problem_meta.runtime_metadata.runtime_selection.device="cpu"`. The
stage identifier belongs to the enclosing pipeline when one is exported.
This fragment contains no materialized solver mesh or execution receipt.

All backends share the `StudyIR::Relaxation` shape.
Backend-specific items such as:

- mass-lumped vs consistent,
- preconditioner family,
- tangent-plane linear solver options,

belong in `ExecutionPlanIR`.

The example lowers to this `study` record:

```json
{
  "kind": "relaxation",
  "algorithm": "projected_gradient_bb",
  "stop": {
    "torque_tolerance_apm": 1.0,
    "energy_tolerance_j": 1e-20,
    "max_steps": 50000
  }
}
```

(fem-relax-round-trip-and-failure-semantics)=
#### Round trip and failure semantics

- The requested intent (backend, device, mode, algorithm and stop record) is
  stored separately from the resolved execution (lane, engine and
  `energy_minimizer_realization`). A criterion that is not set is omitted from
  the record and stays absent after a round trip.
- Validation errors: a non-positive tolerance or budget, or a `RelaxStop`
  without any criterion, raises `ValueError` before `ProblemIR` is built.
- Unsupported combinations: strict mode and forced GPU reject
  `tangent_plane_implicit`; direct minimizers reject `dynamics` and
  `max_relaxation_time_s`.
- `gradient` always means `converged=false`. A rejected trial, a rollback, or a step-budget stop cannot certify equilibrium.
- Magnetic P2 NCG is rejected before execution. Preserve the threshold's physical value when re-exporting in a different unit.

### 4.3 Planner and capability-matrix impact

Planner must:

- reject unsupported relaxation algorithms on unsupported FE realizations,
- estimate whether a method requires:
  - only field evaluations,
  - line searches,
  - or linear solves,
- record stop reason and convergence metrics in provenance.

Capability matrix should separate explicit relaxation support from tangent-plane implicit support.

(fem-relax-validation)=
## 5. Validation strategy

### 5.1 Analytical checks

- energy descent on smooth convex-like test cases,
- torque-to-zero convergence on uniform-field equilibria,
- norm-defect control.

### 5.2 Cross-backend checks

- same initial condition on box geometry,
- compare final energies and average magnetization,
- compare final domain-wall / skyrmion chirality once DMI is available.

### 5.3 Regression tests

The `accepted-control-cpu` profile requires compiled MFEM targets,
successful termination and the post-assertion markers. The following
requirements describe the source under review. This page provides no
new managed native result.

| Required native target | Check and scope |
|---|---|
| `fem_relaxation_operator_contract` | `lumped_preconditioner_uses_the_energy_metric_on_the_right` solves for two nonconstant tangent fields on a Tet4 cube at $5.2\times10^{-8}\,\mathrm{m\,A^{-1}}$. It rejects a raw direction, multiplies the first solution by the operator and checks relative maximum residual at $10^{-8}$. Both quadratic forms must be positive. Weighted cross products must agree within $10^{-8}$ times the geometric mean of those forms. |
| `fem_relaxation_energy_derivative_contract` | Check retracted derivatives and Armijo decisions independently. Conditional CUDA cases require a real device and their own evidence. |
| `fem_ni_prism_pgbb_contract` | Run both orders on `ni_prism_r47.txt` with 453 geometric vertices and 1,897 tetrahedra. Count one proof per accepted step, require three torque confirmations at $0.003\,\mathrm{A\,m^{-1}}$ within 500 accepted steps and compare fields by volume integration. |
| `fem_stage_completion_contract` | Check torque confirmations, energy windows and budget stop reasons separately. |

The nonconstant-gradient operator case tests two vectors on one CPU
fixture. Its reciprocal products are a regression check, not a spectral
bound for all meshes. The Ni test covers one projected-gradient trajectory
per order. It does not qualify NCG, mesh convergence or GPU parity.

Additional validation work includes

- projected-gradient FE relaxation benchmark,
- NCG restart/preconditioner benchmark,
- tangent-plane linear solve convergence benchmark,
- independent CPU and GPU parity checks on eligible workloads.

### 5.4 Stop-criteria check

`examples/validation/fem_relax_stop_independence.py` runs both minimizers in
the managed runtime from a film magnetized along its field, with a torque
tolerance alone and together with an energy tolerance. It also runs controls
above the torque tolerance and with an energy tolerance only.

Result of 2026-12-22 on the managed DEV runtime (GPU: RTX 4080 SUPER), 20 cases
per device:

| Lane | Failed before the correction | Failed after |
|---|---|---|
| FEM CPU | 8 | 0 |
| FEM GPU | 6 | 0 |

Every failure was a start with satisfied torque and an energy tolerance. FEM CPU
ended it as `numerical_stagnation`, `representability_stationary` or a
line-search error. Strict FEM GPU rejected the execution receipt, because no
step was committed. Controls above the torque tolerance did not converge before
or after the correction.

This is a check of the stop rule on one small film. It does not qualify the
lanes, and the native contract test was not compiled for it.

(fem-relax-implementation-mapping)=
### 5.5 GPU/libCEED implementation entry point

GPU/libCEED relaxation production units belong under
`backends/fem/gpu/cuda/relaxation/`, not in a Rust-side solver. The executable
device-resident direct-minimizer slice currently covers projected-gradient BB
and nonlinear CG:

- reuse the existing GPU effective-field pipeline for exchange, local fields,
  DMI, demag, and energy reductions,
- use the native CUDA tangent-gradient, FEM metric-reduction, and normalized
  retraction kernels from `pgbb_kernels.cu`,
- keep Armijo/BB step control inside `pgbb.cpp` without host field copies in
  the hot loop beyond scalar energy/curvature decisions,
- publish through the existing `fullmag_fem_backend_relax_step` ABI only after
  CUDA parity and transfer-audit gates prove that the accepted-step loop has no
  hidden device-host synchronization beyond scalar convergence decisions.

The tangent-plane implicit GPU/libCEED solve is under development and remains
outside the active GPU solver set. Strict mode rejects TPI. Extended automatic
selection may resolve the requested GPU/auto intent to the CPU/MFEM development
lane with explicit provenance; forced GPU rejects with a clear diagnostic.

## 6. Completeness checklist

- [x] Python API
- [x] ProblemIR
- [x] Planner
- [x] Capability matrix
- [x] FDM backend (`llg_overdamped`, `projected_gradient_bb`, `nonlinear_cg`)
- [x] FEM backend (`llg_overdamped` on native CPU/MFEM and supported native GPU time-integration lanes)
- [x] FEM backend (`projected_gradient_bb` and `nonlinear_cg` native mass-weighted minimizers, including demag at `rtol<=1e-12`)
- [x] FEM backend (`projected_gradient_bb` and `nonlinear_cg` exchange-plus-mass preconditioned minimizers with serial MFEM CG as the current default and explicit Hypre/AMG opt-in for qualification)
- [ ] FEM PG-BB with demag source-bound managed qualification and direct polarized Armijo CPU/GPU evidence
- [x] FEM NCG initial/restart routes share the term-complete direct-increment and representable-chord Armijo proof contract on CPU/GPU
- [x] FEM backend (`tangent_plane_implicit` native CPU/MFEM tangent-plane solve with exchange, local anisotropy, Zeeman, DMI, and demag linear-response actions)
- [x] FEM GPU backend (`projected_gradient_bb` native CUDA tangent-gradient, mass-metric reduction, normalized-retraction kernels, Armijo/BB step source, native preflight/step boundary, and runner availability)
- [x] FEM GPU backend (`nonlinear_cg` native CUDA tangent-gradient, mass-metric dot products, normalized retraction, Armijo/PR+ step source, persistent direction state, native preflight/step boundary, and runner availability)
- [ ] FEM backend (`tangent_plane_implicit` full GPU/libCEED device-resident tangent-plane solve; under development)
- [ ] Hybrid backend
- [x] Outputs / observables
- [x] Targeted source-contract and managed runtime smoke coverage for current LLG/PG-BB/NCG executable lanes
- [x] Broader interaction-matrix CPU/GPU benchmark gate is wired for current LLG/PG-BB/NCG executable lanes
- [ ] Broader interaction-matrix CPU/GPU qualification pass with source-bound receipt
- [ ] Extended benchmark campaign across mesh refinements, adaptive timesteps, and publication-scale physics cases
- [x] Documentation (this note + `0500-fdm-relaxation-algorithms.md`)

(fem-relax-limitations)=
## 7. Known limits and deferred work

- no full Newton/Hessian methods,
- no NEB or saddle search,
- no thermal annealing,
- explicit relaxation can still be stiff on fine meshes,
- tangent-plane implicit design needs careful linear algebra ownership.

(fem-relax-scientific-bibliography)=
## 8. References

1. W. F. Brown Jr., *Micromagnetics*, Wiley, 1963.
2. L. Exl et al., [LaBonte's method revisited: An effective steepest descent method for micromagnetic energy minimization](https://arxiv.org/abs/1309.5796), 2014.
3. L. Exl et al., [Preconditioned nonlinear conjugate gradient method for micromagnetic energy minimization](https://arxiv.org/abs/1801.03690), 2018.
4. J. Kraus et al., [Iterative solution and preconditioning for the tangent plane scheme in computational micromagnetics](https://arxiv.org/abs/1808.10281), 2019.

Internal references:

- `docs/physics/0490-fem-higher-order-and-adaptive-time-integrators-mfem-gpu.md`
- `docs/physics/0500-fdm-relaxation-algorithms.md`
- [Canonical relaxation and equilibrium contract](0580-canonical-relaxation-equilibrium-contract.md)
- J. Nocedal and S. J. Wright, *Numerical Optimization*, 2nd ed., Springer, 2006. [DOI](https://doi.org/10.1007/978-0-387-40065-5)

(fem-relax-source-code-index)=
## 9. Source-code index

The [source map](0510-fem-relaxation-algorithms-mfem-gpu.source-map.json)
links equation labels and API rows to these declarations. The immutable
links describe the reviewed sources. A required test names its oracle
without asserting a passing execution.

| Claim | Repository path | Symbol | Responsibility | Lane | Evidence | Immutable link |
|---|---|---|---|---|---|---|
| dsl | `packages/fullmag-py/src/fullmag/world.py` | `add_relax` | Registers an ordered stage and its identifier before lowering. | Python | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/src/fullmag/world.py#L6835) |
| units | `packages/fullmag-py/src/fullmag/world.py` | `_resolve_flat_relax_stop` | Converts tesla to A/m, checks aliases and validates stopping budgets. | Python | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/src/fullmag/world.py#L5298) |
| stop | `packages/fullmag-py/src/fullmag/model/study.py` | `class RelaxStop` | Validates enabled criteria and serializes canonical stop fields. | Python | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/src/fullmag/model/study.py#L1140) |
| study | `packages/fullmag-py/src/fullmag/model/study.py` | `class Relaxation` | Checks algorithm and dynamics compatibility and writes the study fragment. | Python | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/src/fullmag/model/study.py#L1210) |
| input | `packages/fullmag-py/src/fullmag/model/problem.py` | `class Problem` | Combines runtime selection, geometry, material, terms and study in ProblemIR. | Python | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/src/fullmag/model/problem.py#L3181) |
| ir | `crates/fullmag-ir/src/study.rs` | `StudyIR` | Distinguishes relaxation, its algorithm, optional dynamics, stop and sampling. | IR | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/crates/fullmag-ir/src/study.rs#L2471) |
| legality | `crates/fullmag-plan/src/validate.rs` | `validate_conservative_relaxation` | Rejects nonconservative and time-dependent inputs for equilibrium search. | Planner | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/crates/fullmag-plan/src/validate.rs#L685) |
| p2 | `crates/fullmag-plan/src/fem/p2.rs` | `validate_request` | Restricts Bernstein relaxation on linear geometry to eligible CPU PG-BB requests. | Planner | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/crates/fullmag-plan/src/fem/p2.rs#L18) |
| abi | `backends/fem/src/api.cpp` | `fullmag_fem_backend_relax_step` | Checks the active native context and routes a relaxation step. | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/src/api.cpp#L7700) |
| proof | `backends/fem/src/api.cpp` | `fullmag_fem_backend_take_accepted_energy_proof_v1` | Exposes the original single-use stored-chord decision record. | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/src/api.cpp#L9125) |
| completion | `backends/fem/cpu/mfem/runtime/stage_completion.cpp` | `context_update_stage_completion_from_stats` | Delegates to the completion rule for torque confirmations, the energy window and budgets in priority order. | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/runtime/stage_completion.cpp#L441) |
| dispatch | `backends/fem/cpu/mfem/relaxation/relaxation_step.cpp` | `run_native_relaxation_step` | Dispatches the three native CPU minimizers and clears the old proof. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/relaxation/relaxation_step.cpp#L18) |
| pg | `backends/fem/cpu/mfem/relaxation/projected_gradient_bb.cpp` | `run_projected_gradient_bb_step` | Owns PG-BB trials, fallback to the raw tangent gradient and state restoration. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/relaxation/projected_gradient_bb.cpp#L195) |
| ncg | `backends/fem/cpu/mfem/relaxation/nonlinear_cg.cpp` | `run_nonlinear_cg_step` | Owns conjugate directions, restarts and accepted NCG state. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/relaxation/nonlinear_cg.cpp#L419) |
| tpi | `backends/fem/cpu/mfem/relaxation/tangent_plane_implicit.cpp` | `run_tangent_plane_implicit_step` | Computes the development-only tangent-plane direction and retraction. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/relaxation/tangent_plane_implicit.cpp#L1349) |
| mass | `backends/fem/cpu/mfem/interactions/exchange_operator.cpp` | `initialize_exchange_operator_mfem` | Assembles magnetic mass, exchange and nodal integration weights. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/interactions/exchange_operator.cpp#L527) |
| weights | `backends/fem/cpu/mfem/relaxation/relaxation_math.cpp` | `for_each_magnetic_moment_weight` | Uses the magnetic mask and the nodal or element-integrated moment weight. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/relaxation/relaxation_math.cpp#L638) |
| metric | `backends/fem/cpu/mfem/relaxation/relaxation_math.cpp` | `energy_weighted_dot_fields_with_absolute_term_sum` | Uses the same moment weights with permeability in the scalar product. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/relaxation/relaxation_math.cpp#L687) |
| direction | `backends/fem/cpu/mfem/relaxation/relaxation_math.cpp` | `exchange_mass_preconditioned_gradient` | Loads the lumped or consistent right-hand side, solves per component and projects. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/relaxation/relaxation_math.cpp#L901) |
| scale | `backends/fem/src/relaxation_operator_units.hpp` | `exchange_hessian_scale_from_step_m_per_a` | Converts the bounded step to the coefficient of the exchange stiffness. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/src/relaxation_operator_units.hpp#L7) |
| gradient | `backends/fem/cpu/mfem/relaxation/relaxation_math.cpp` | `tangent_gradient_from_field` | Forms the negative tangential effective field at magnetic controls. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/relaxation/relaxation_math.cpp#L773) |
| retract | `backends/fem/cpu/mfem/relaxation/relaxation_math.cpp` | `retracted_step` | Forms the normalized trial, respecting constraints and inactive controls. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/relaxation/relaxation_math.cpp#L1200) |
| secant | `backends/fem/cpu/mfem/relaxation/relaxation_math.cpp` | `transported_bb_secant` | Transports the displacement and previous gradient to the current tangent space. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/relaxation/relaxation_math.cpp#L852) |
| chord | `backends/fem/cpu/mfem/relaxation/relaxation_math.cpp` | `representable_chord_energy_linear_increment` | Contracts the actual stored displacement with the accepted field. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/relaxation/relaxation_math.cpp#L720) |
| exchange | `backends/fem/cpu/mfem/interactions/exchange_energy_difference.cpp` | `exchange_energy_difference` | Computes the polarized exchange increment and operand scale. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/interactions/exchange_energy_difference.cpp#L78) |
| uniaxial | `backends/fem/cpu/mfem/interactions/anisotropy_uniaxial.cpp` | `uniaxial_anisotropy_energy_difference` | Factors quadratic and quartic endpoint differences. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/interactions/anisotropy_uniaxial.cpp#L372) |
| demag | `backends/fem/cpu/mfem/interactions/demag_poisson_energy.cpp` | `demag_poisson_energy_difference_from_endpoint_fields` | Contracts the endpoint demagnetizing fields with the magnetic displacement. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/interactions/demag_poisson_energy.cpp#L101) |
| increment | `backends/fem/cpu/mfem/relaxation/direct_energy_increment.cpp` | `direct_minimizer_armijo_evaluate` | Evaluates the energy interval and any eligible refinement. | CPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/relaxation/direct_energy_increment.cpp#L264) |
| curvature | `backends/fem/src/relaxation_numerics.hpp` | `positive_bb_curvature_resolved` | Checks the dimensional roundoff threshold for BB curvature. | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/src/relaxation_numerics.hpp#L47) |
| accept | `backends/fem/src/relaxation_numerics.hpp` | `strict_armijo_difference_refinement_accepts` | Reuses the strict interval test after checking the ordinary increment against the same threshold. | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/src/relaxation_numerics.hpp#L169) |
| gpu-pg | `backends/fem/gpu/cuda/relaxation/pgbb.cpp` | `gpu_relax_projected_gradient_bb_step` | Owns the CUDA PG-BB trial sequence and accepted-state updates. | GPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/gpu/cuda/relaxation/pgbb.cpp#L941) |
| gpu-ncg | `backends/fem/gpu/cuda/relaxation/nonlinear_cg.cpp` | `gpu_relax_nonlinear_cg_step` | Owns the CUDA NCG trial sequence and PR+ updates. | GPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/gpu/cuda/relaxation/nonlinear_cg.cpp#L1603) |
| gpu-direction | `backends/fem/gpu/cuda/relaxation/bb_exchange_mass.cpp` | `gpu_bb_exchange_mass_enabled` | Queries the separate device exchange-mass policy and eligibility. | GPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/gpu/cuda/relaxation/bb_exchange_mass.cpp#L88) |
| gpu-increment | `backends/fem/gpu/cuda/relaxation/direct_energy_increment.cpp` | `gpu_compose_term_complete_energy_difference` | Combines direct contributions and explicitly classified endpoint residuals. | GPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/gpu/cuda/relaxation/direct_energy_increment.cpp#L699) |
| gpu-chord | `backends/fem/gpu/cuda/relaxation/direct_energy_increment.cpp` | `gpu_direct_minimizer_precompute_representable_chord_increment` | Reduces the representable chord against accepted-state device data. | GPU | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/gpu/cuda/relaxation/direct_energy_increment.cpp#L934) |
| python-test | `packages/fullmag-py/tests/test_relaxation_contract.py` | `test_torque_tolerance_round_trips_at_object_boundary_in_both_units` | Checks round-trip of both public tolerance units. | Python test | Test source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/tests/test_relaxation_contract.py#L51) |
| planner-test | `crates/fullmag-plan/src/tests.rs` | `p2_magnetization_accepts_one_uniform_tet4_cpu_relaxation_only_in_scope` | Checks both admission and rejection of quadratic magnetic controls. | Planner test | Required test, not run here | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/crates/fullmag-plan/src/tests.rs#L16034) |
| operator-test | `backends/fem/tests/relaxation_operator_contract.cpp` | `main` | Invokes the nonconstant lumped-load, positivity and reciprocity check and operator cache regressions. | CPU test | Required test, not run here | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/tests/relaxation_operator_contract.cpp#L561) |
| derivative-test | `backends/fem/tests/relaxation_energy_derivative_contract.cpp` | `main` | Runs the derivative and line-search oracle matrix with CUDA cases conditional on device support. | FEM test | Required test, not run here | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/tests/relaxation_energy_derivative_contract.cpp#L3690) |
| prism-test | `backends/fem/tests/ni_prism_pgbb_contract.cpp` | `main` | Runs the archived Ni shell regression at both magnetic orders unless one is explicitly selected. | CPU test | Required test, not run here | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/tests/ni_prism_pgbb_contract.cpp#L476) |
| stop-test | `backends/fem/tests/stage_completion_contract.cpp` | `main` | Exercises the native completion reasons and stopping criteria. | FEM test | Required test, not run here | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/tests/stage_completion_contract.cpp#L642) |
| ci | `scripts/ci/run_fem_positive_mass_contract.py` | `_execute_contract` | Runs the managed profile and checks native contract results and expected markers. | CI | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/scripts/ci/run_fem_positive_mass_contract.py#L1117) |
| ci-profile | `scripts/ci/run_fem_positive_mass_contract.py` | `CONTRACT_PROFILES` | Defines required native targets and success markers for the accepted-control-cpu profile. | CI | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/scripts/ci/run_fem_positive_mass_contract.py#L53) |
| builder | `packages/fullmag-py/src/fullmag/world.py` | `class StudyBuilder` | Captures runtime choice, interaction switches and the selected stage for inspection. | Python | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/src/fullmag/world.py#L9569) |
| universe | `packages/fullmag-py/src/fullmag/world.py` | `class StudyUniverseConfig` | Stores the explicit domain and its mesh metadata. | Python | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/src/fullmag/world.py#L4046) |
| geometry | `packages/fullmag-py/src/fullmag/model/geometry.py` | `class Box` | Checks and serializes the film dimensions. | Python | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/src/fullmag/model/geometry.py#L2047) |
| material | `packages/fullmag-py/src/fullmag/model/structure.py` | `class Material` | Validates saturation, exchange stiffness and damping in SI. | Python | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/src/fullmag/model/structure.py#L21) |
| uniform | `packages/fullmag-py/src/fullmag/init/magnetization.py` | `class UniformMagnetization` | Serializes the three-component initial state. | Python | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/src/fullmag/init/magnetization.py#L14) |
| defaults-test | `packages/fullmag-py/tests/test_relaxation_contract.py` | `test_direct_minimizer_facade_rejects_every_llg_control` | Requires rejection of integration controls for direct minimizers. | Python test | Required test, not run here | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/tests/test_relaxation_contract.py#L150) |
| reader | `crates/fullmag-runner/src/native_fem.rs` | `take_accepted_energy_proof` | Consumes the native record at the accepted-step boundary. | Runner | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/crates/fullmag-runner/src/native_fem.rs#L9468) |
| pipeline | `packages/fullmag-py/src/fullmag/runtime/script_builder/extractors/extract_stages.py` | `_export_study_pipeline_node` | Preserves stage identity in the exported pipeline. | Python | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/src/fullmag/runtime/script_builder/extractors/extract_stages.py#L263) |
| stopping-defaults | `packages/fullmag-py/tests/test_relaxation_contract.py` | `test_canonical_defaults_are_shared` | Checks the tesla conversion and step budget at the object boundary. | Python test | Required test, not run here | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/packages/fullmag-py/tests/test_relaxation_contract.py#L12) |
| native-dispatch | `backends/fem/cpu/mfem/runtime/backend_step.cpp` | `run_backend_relaxation_step` | Routes requested algorithms to the eligible native lane or rejects the request. | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/8f3fde86799335948c086cbbfa1c41a690ad7428/backends/fem/cpu/mfem/runtime/backend_step.cpp#L486) |
| stop-update | `backends/fem/cpu/mfem/runtime/stage_completion.hpp` | `update_stage_completion_from_stats` | native torque confirmation and energy plateau, in that priority order | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/93e9b3cfc446133f83b61051d8fc0532aab5c726/backends/fem/cpu/mfem/runtime/stage_completion.hpp#L186) |
| torque-pending | `backends/fem/cpu/mfem/runtime/stage_completion.cpp` | `relaxation_torque_confirmation_pending` | requests fresh samples of an unchanged state that already satisfies the torque tolerance | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/93e9b3cfc446133f83b61051d8fc0532aab5c726/backends/fem/cpu/mfem/runtime/stage_completion.cpp#L219) |
| degenerate | `backends/fem/cpu/mfem/runtime/stage_completion.cpp` | `relaxation_degenerate_gradient_requires_stagnation` | zero gradient with torque above its tolerance, or without a torque criterion, is stagnation | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/93e9b3cfc446133f83b61051d8fc0532aab5c726/backends/fem/cpu/mfem/runtime/stage_completion.cpp#L246) |
| degenerate-step | `backends/fem/cpu/mfem/relaxation/relaxation_math.cpp` | `finish_degenerate_gradient_relaxation_step` | FEM CPU zero-gradient exit | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/93e9b3cfc446133f83b61051d8fc0532aab5c726/backends/fem/cpu/mfem/relaxation/relaxation_math.cpp#L1829) |
| cpu-bb | `backends/fem/cpu/mfem/relaxation/projected_gradient_bb.cpp` | `run_projected_gradient_bb_step` | FEM CPU PG-BB step | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/93e9b3cfc446133f83b61051d8fc0532aab5c726/backends/fem/cpu/mfem/relaxation/projected_gradient_bb.cpp#L151) |
| cpu-ncg | `backends/fem/cpu/mfem/relaxation/nonlinear_cg.cpp` | `run_nonlinear_cg_step` | FEM CPU NCG step | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/93e9b3cfc446133f83b61051d8fc0532aab5c726/backends/fem/cpu/mfem/relaxation/nonlinear_cg.cpp#L420) |
| gpu-bb | `backends/fem/gpu/cuda/relaxation/pgbb.cpp` | `gpu_relax_projected_gradient_bb_step` | FEM CUDA PG-BB step | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/93e9b3cfc446133f83b61051d8fc0532aab5c726/backends/fem/gpu/cuda/relaxation/pgbb.cpp#L929) |
| python-stop | `packages/fullmag-py/src/fullmag/model/study.py` | `class RelaxStop` | stop validation and ProblemIR serialization | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/93e9b3cfc446133f83b61051d8fc0532aab5c726/packages/fullmag-py/src/fullmag/model/study.py#L1140) |
| ir-stop | `crates/fullmag-ir/src/study.rs` | `RelaxStopIR` | typed stop record | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/93e9b3cfc446133f83b61051d8fc0532aab5c726/crates/fullmag-ir/src/study.rs#L953) |
| stop-contract-test | `backends/fem/tests/stage_completion_contract.cpp` | `main` | native stop contract, including torque confirmation with and without an energy tolerance | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/93e9b3cfc446133f83b61051d8fc0532aab5c726/backends/fem/tests/stage_completion_contract.cpp#L693) |
| stop-runtime-check | `examples/validation/fem_relax_stop_independence.py` | `film_ir` | managed FEM CPU and GPU check of both criteria | FEM | Source reviewed | [source](https://github.com/MateuszZelent/fullmag/blob/93e9b3cfc446133f83b61051d8fc0532aab5c726/examples/validation/fem_relax_stop_independence.py#L145) |
