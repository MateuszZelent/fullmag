---
title: Bloch dynamic matrix method
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/physics/0854-bloch-dynamic-matrix.md
---

(public-docs-bloch-dynamic-matrix)=
# Bloch dynamic matrix method


(bdmm-problem-statement)=
## 1. What the method calculates

The Bloch dynamic matrix method (BDMM) finds small, free spin-wave
oscillations about a periodic equilibrium. The output is a frequency for each
requested Bloch wave vector, together with mode profiles and spatial harmonic
weights. A cell can contain a nonuniform texture or a hole. Repeating the cell
represents an infinite periodic structure. An isolated object has resonances
and needs a specified periodic model to have Bloch dispersion.

The calculation has two parts. First relax the static magnetization and check
the remaining torque. Then linearize the conservative dynamics about that
same state and solve the modal problem at each wave vector. The reported
frequencies describe small oscillations. They do not predict the response to a
strong RF drive.

For a step-by-step workflow in Control Room, see
{doc}`/tutorials/control-room-bdmm-antidot`. For ordinary FEM eigenmodes,
see {doc}`linearized-llg`.

(bdmm-governing-equations)=
## 2. Equilibrium and Bloch phase

Let $\mathbf m_0$ be the equilibrium unit magnetization and
$\delta\mathbf m$ a small perturbation. The effective field follows from the
energy functional and equilibrium requires zero torque.

```{math}
:label: eq-bdmm-public-equilibrium
\mathbf H_{\mathrm{eff}}=-\frac{1}{\mu_0 M_s}\frac{\delta E}{\delta\mathbf m},
\qquad \mathbf m_0\times\mathbf H_{\mathrm{eff}}[\mathbf m_0]=0,
\qquad \mathbf m_0\cdot\delta\mathbf m=0.
```

The last condition leaves two tangent coordinates per magnetic node. For a
translation $\mathbf a_j$, the physical perturbation acquires the phase shown
below. The time convention is $\exp(+\mathrm{i}\omega t)$.

```{math}
:label: eq-bdmm-public-phase
\delta\mathbf m(\mathbf r+\mathbf a_j)
=e^{-\mathrm{i}\mathbf q\cdot\mathbf a_j}\delta\mathbf m(\mathbf r),
\qquad f=\frac{\omega}{2\pi}.
```

In FEM, the Bloch map $C_{\mathbf q}$ expands independent tangent coordinates
to the paired boundary nodes. It transports the local tangent frames and
applies the phase once. Both the stiffness and gyrotropic mass use that map.
For the undamped energy form the pencil is

```{math}
:label: eq-bdmm-public-pencil
K_{\mathbf q}v=-\mathrm{i}\omega G_{\mathbf q}v,\qquad
K_{\mathbf q}=C_{\mathbf q}^{\dagger} K C_{\mathbf q},\qquad
G_{\mathbf q}=C_{\mathbf q}^{\dagger} G C_{\mathbf q},\qquad
\lambda=\mathrm{i}\omega.
```

Here $K$ is the conservative constrained energy Hessian and $G$ is the
gyrotropic mass. The native rate-form pencil uses the equivalent sign
convention described in
{doc}`/numerical-methods/eigensolvers/linearized-llg`. A mode with
$\operatorname{Re}\lambda$ appreciably different from zero fails the
conservative stability check. Near a zero mode, inspect the residual and
equilibrium torque before interpreting a gap.

### Magnetostatic coupling

The scalar potential solves the magnetostatic problem in the magnetic and
surrounding air regions. For a test function with the same Bloch phase the
weak form is

```{math}
:label: eq-bdmm-public-poisson
\mathbf H_d=-\nabla\phi,\qquad
\int \nabla v_\phi^{*}\cdot\nabla\phi\,\mathrm dV
=\int_{\mathrm{mag}}\nabla v_\phi^{*}\cdot\mathbf M\,\mathrm dV,
\qquad \mathbf M=M_s\mathbf m.
```

The dynamic solve uses the perturbation of the magnetization and the same
periodic phase for the potential. The magnetic and potential blocks are
coupled through a Schur complement. The perforated bar example sets a
Dirichlet condition on the outer nonperiodic faces of the airbox.
Check the dependence on air padding and mesh refinement.
The example uses P1 magnetization and a P2 potential, including the potential
edge degrees of freedom on periodic faces.

### Spatial harmonics

Let the columns of $L$ be independent translations, and let $n$ contain
integer reciprocal orders. The physical wave vector of a harmonic is

```{math}
:label: eq-bdmm-public-harmonics
R=2\pi L(L^{\mathsf T}L)^{-1},\qquad
\mathbf G=Rn,\qquad \mathbf k=\mathbf q+\mathbf G.
```

Remove the Bloch phase at each node to obtain the periodic envelope $u_a$.
Let $f_{\mathbf G}$ be the nodal P1 interpolant of the plane wave
$\exp(-\mathrm{i}\mathbf G\cdot\mathbf r)$. The weight of Cartesian component
$a$ on the magnetic mesh is

```{math}
:label: eq-bdmm-public-weight
I_a=\frac{|f_{\mathbf G}^{\dagger}M u_a|^2}
{(f_{\mathbf G}^{\dagger}M f_{\mathbf G})\sum_b u_b^\dagger M u_b},
\qquad M^{(e)}=\frac{V}{20}(I+\mathbf 1\mathbf 1^{\mathsf T}).
```

The element mass matrix uses magnetic tetrahedra of volume $V$. The weights
are nonnegative. For irregular domains, plane-wave references of different
orders need not be orthogonal, so the sum over orders need not be one.
The weights describe spatial overlap. Excitation, damping and detection
sensitivity also influence measured intensity.

### Continuing the FEM subspace along a path

The CPU FP64 FEM path with demagnetization can reuse phase-independent
parts of the magnetic assembly and modes from an earlier point in the same
serial sweep. The first nonzero point is solved
in the full space. Later points may use the previous modes to build a smaller
trial space. The phase is applied separately to magnetization and potential
at every point. The zero-phase point $\Gamma$ is solved separately. A change
of wave-vector sign requires a solve at the new phase, even when the
frequencies happen to be reciprocal.

After eliminating the potential, let $H_{\mathbf q}$ be the stiffness and
$G_{\mathbf q}^{\mathrm H}$ the Hermitian gyrotropic matrix in the
frequency pencil. In the convention above, $H_{\mathbf q}=K_{\mathbf q}$
and $G_{\mathbf q}^{\mathrm H}=-\mathrm{i}G_{\mathbf q}$.
Shifted solves expand the trial space $Z$, then a
Rayleigh–Ritz solve gives the candidate modes.

```{math}
:label: eq-bdmm-public-continuation
w=(H_{\mathbf q}-\sigma G_{\mathbf q}^{\mathrm H})^{-1}G_{\mathbf q}^{\mathrm H}v,
\qquad
(Z^\dagger H_{\mathbf q}Z)c=\omega(Z^\dagger G_{\mathbf q}^{\mathrm H}Z)c,
\qquad v_{\mathrm{Ritz}}=Zc.
```

The shift $\sigma$ is an angular frequency. The full magnetic and Poisson
residuals and a count of modes in the lower part of the window decide
whether to accept the reduced result. The count uses the difference in
negative inertia of shifted coupled matrices at the interval endpoints.
The lower pole is the window minimum. The upper pole lies 6% beyond the
previous highest requested frequency, measured from that minimum and
clipped to the window maximum. The two factorizations also supply inverse
actions for constructing the basis. Ambiguous endpoint counts, missed
modes, a failed residual check or a failed periodicity check trigger a
full solve. Only the requested lower modes are tested this way.

The current optimization targets best-effort windows of 1–8 modes on
meshes with more than 256 complex magnetic degrees of freedom. It requires
the real PETSc and MUMPS implementation and uses at most 64 trial vectors.
On difficult spectra the extra work can increase runtime. At nonzero
wavevectors, inspect `bdmm_continuation` in the per-sample diagnostics for
the decision, basis size, cumulative assembly cache hits and number of
shifted solves. The separate Γ solver omits this record. FDM basis
controls remain independent of this procedure.

(bdmm-symbols-and-si-units)=
## 3. Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $\boldsymbol\eta_{j\ell},\mathbf c_{hp},\chi_p$ | Tangent coordinates, coefficients and thickness profiles | $1$ |
| $x_j,\Lambda$ | Grid position and period | $\mathrm{m}$ |
| $g_x$ | Reciprocal period in the x direction | $\mathrm{rad\,m^{-1}}$ |
| $h_{\max},N_z,P,h,p,j,\ell$ | Maximum order, layer count, profile count and grid indices | $1$ |
| $\mathbf m_0,\delta\mathbf m$ | Static unit magnetization and its tangent perturbation | $1$ |
| $\mathbf H_{\mathrm{eff}},\mathbf H_d$ | Effective and demagnetizing fields | $\mathrm{A\,m^{-1}}$ |
| $M_s$ | Saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | Vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $\gamma_0$ | Gyromagnetic factor for fields in A/m | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $E$ | Micromagnetic energy | $\mathrm{J}$ |
| $\mathbf r,\mathbf a_j$ | Position and periodic translation | $\mathrm{m}$ |
| $\mathbf q,\mathbf G,\mathbf k$ | Bloch, reciprocal-lattice and unfolded wave vectors | $\mathrm{rad\,m^{-1}}$ |
| $\omega,\lambda$ | Angular frequency and temporal eigenvalue | $\mathrm{s^{-1}}$ |
| $f$ | Cyclic frequency | $\mathrm{Hz}$ |
| $C_{\mathbf q},v$ | Bloch expansion and independent tangent coordinates | $1$ |
| $K_{\mathbf q}$ | Conservative tangent energy Hessian | $\mathrm{J}$ |
| $G_{\mathbf q}$ | Gyrotropic mass matrix | $\mathrm{J\,s}$ |
| $\phi$ | Magnetostatic scalar potential | $\mathrm{A}$ |
| $\mathbf M$ | Magnetization in physical units | $\mathrm{A\,m^{-1}}$ |
| $M$ | Consistent P1 mass matrix on the magnetic domain | $\mathrm{m^3}$ |
| $u_a,f_{\mathbf G}$ | Periodic mode component and nodal plane-wave reference | $1$ |
| $I_a$ | Normalized Cartesian harmonic weight | $1$ |
| $V$ | Tetrahedron volume | $\mathrm{m^3}$ |
| $L,R$ | Direct and reciprocal lattice matrices | $\mathrm{m},\ \mathrm{rad\,m^{-1}}$ |
| $n,a$ | Reciprocal order and Cartesian component index | $1$ |
| $\mathrm{i}$ | Imaginary unit | $1$ |
| $H_{\mathbf q},G_{\mathbf q}^{\mathrm H}$ | Eliminated stiffness and Hermitian gyrotropic matrix | $\mathrm{J},\ \mathrm{J\,s}$ |
| $\sigma$ | Angular-frequency shift | $\mathrm{rad\,s^{-1}}$ |
| $Z,c,v_{\mathrm{Ritz}}$ | Trial basis, reduced coordinates and reconstructed mode | $1$ |
| $w$ | Shifted solve before normalization | $\mathrm{s}$ |

(bdmm-assumptions-and-validity)=
## 4. Assumptions and supported execution

BDMM here uses a certified static equilibrium, small amplitudes and a
conservative linearization with damping ignored. The mesh and periodic
pairing must represent the intended physical cell. The path samples Bloch
vectors in the span of the periodic translations.

| Solver | Support for BDMM | Representation |
| --- | --- | --- |
| FEM CPU | Implemented in FP64 | P1 magnetic tetrahedra, full nodal problem, one to three periodic directions without demagnetization. Floquet airbox demagnetization supports one or two directions and automatic subspace continuation. |
| FEM GPU | Unsupported | No BDMM GPU execution lane is implemented. |
| FDM CPU | Implemented in FP64 | Layered $N_x\times1\times N_z$ grid, one varying in-plane direction and optional thickness profiles. |
| FDM GPU | Unsupported | The BDMM reference implementation runs on CPU. |

FDM represents the tangent amplitudes with Fourier orders in $x$ and cosine
profiles through the thickness. A smaller trial space can reduce the solve
cost. FEM uses the magnetic nodes of an unstructured 3D cell and pairs
periodic boundaries. The complete nodal problem is the reference for
automatic continuation. Harmonic weights are projections of computed modes.
For a truncated FDM basis, the tangent coordinates on a grid can be written
as the following expansion. The coefficients absorb the basis normalization.

```{math}
:label: eq-bdmm-public-fdm-basis
\begin{aligned}
\boldsymbol\eta_{j\ell}
&=e^{-\mathrm{i}q_x x_j}
\sum_{h=-h_{\max}}^{h_{\max}}\sum_{p=0}^{P-1}
\mathbf c_{hp}e^{-\mathrm{i}h g_x x_j}\chi_p(\ell),\\
g_x&=\frac{2\pi}{\Lambda},
\qquad
\chi_p(\ell)=\cos\!\left(\frac{\pi p(\ell+1/2)}{N_z}\right).
\end{aligned}
```

The full FDM basis retains all grid coordinates. A truncated basis retains
only the selected Fourier orders and thickness profiles. Increasing the
order tests the approximation. The corresponding residual in the full
space can remain nonzero even when the projected residual is small.

FDM supports the material and boundary combinations checked by its planner.
The fully active grid must have a common cell size and contiguous layers.
The FEM planner checks periodic translations, tangent formulation and mesh
order. Use the same physical interactions for relaxation and the modal stage.
Dynamic magnetostatics requires a matching field model.

(bdmm-python-api)=
## 5. Calculate a perforated bar

The example uses an 80 nm period and a 22 nm diameter hole. The magnetic bar
and surrounding air share a tetrahedral mesh. The relaxed state feeds the
modal stage. The following script follows the repository's
[antidot example](https://github.com/MateuszZelent/fullmag/blob/master/examples/validation/bdmm_fem_antidot.py).

```python
"""Bloch modes of a 3D antidot bar with dynamic dipolar fields.

The perforated bar repeats in x and is open in y and z. A shared-domain
magnetic/air mesh supplies both the static field and the Bloch potential.
The small P1 mesh is a demonstration. Refine the magnetic mesh and enlarge
the airbox to assess convergence before interpreting absolute frequencies.
"""

# %% Geometry and mesh
import math

import fullmag as fm


PERIOD_M = 80e-9
WIDTH_M = 60e-9
THICKNESS_M = 8e-9
HOLE_RADIUS_M = 11e-9
AIR_PADDING_M = 16e-9
Q_MAX = math.pi / (2 * PERIOD_M)
STEPS_PER_SEGMENT = 8

study = fm.study("bdmm_fem_antidot")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)
study.universe(
    mode="manual", size=(PERIOD_M, WIDTH_M + 2 * AIR_PADDING_M, THICKNESS_M + 2 * AIR_PADDING_M),
    center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(minimum_element_size=6e-9, maximum_element_size=14e-9, growth_rate=1.5)
study.pbc(x=True, demag="periodic_airbox_k0")
study.objects.mesh.defaults(
    order=1, periodic_pair_ids=["x_faces"], algorithm_2d=6, algorithm_3d=1,
    smoothing_steps=1, optimize_iterations=1, size_from_curvature=6, narrow_regions=1,
)

film = fm.Box(PERIOD_M, WIDTH_M, THICKNESS_M, name="bar")
hole = fm.Cylinder(radius=HOLE_RADIUS_M, height=THICKNESS_M, name="hole")
bar = study.geometry(film - hole, name="antidot bar", object_id="antidot-bar")
bar.Ms = 8.0e5
bar.Aex = 13.0e-12
bar.alpha = 0.02
bar.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
bar.mesh(minimum_element_size=4e-9, maximum_element_size=6e-9, order=1)


# %% Fields, saved outputs and stages
study.b_ext(0.03, 0.0, 0.0)
study.exchange()
study.demag(model="airbox", variant="dirichlet")
study.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1e-12, max_iterations=1000)
study.solver(gamma=2.211e5)
study.build_domain_mesh()
study.save("spectrum")
study.save("dispersion", include_branch_table=True)
study.save("diagnostics")
study.save(
    "mode", indices=(0, 1), sample_indices=(0, STEPS_PER_SEGMENT, 2 * STEPS_PER_SEGMENT),
    profile="qualification",
)

# %% Relax and calculate Bloch modes
# The relaxed texture and the dynamic scalar potential use the same mesh.
study.stages.add_relax(
    stage_id="relax", algorithm="nonlinear_cg", max_steps=30_000, tolT=1e-6,
)
study.stages.add_eigenmodes(
    stage_id="antidot_bloch", method="bdmm", operator="full_2x2",
    count=2, target="frequency_window", frequency_min=0.1e9, frequency_max=20e9,
    include_demag=True, equilibrium_source="relax", damping_policy="ignore",
    k_sampling=fm.KPath(
        [fm.KPoint("-q", (-Q_MAX, 0.0, 0.0)), fm.KPoint("Gamma", (0.0, 0.0, 0.0)),
         fm.KPoint("+q", (Q_MAX, 0.0, 0.0))], [STEPS_PER_SEGMENT, STEPS_PER_SEGMENT],
    ),
    bc=fm.FloquetBC(["x_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    magnetostatic_bc="floquet_airbox",
)
```

### Options and validation

The stage builder takes SI values. The limits below apply to BDMM. The
defaults are the builder defaults before selecting `method="bdmm"`.

| Python | Type | Default | SI unit | Validation | Meaning | Backend | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `method` | `str \| None` | `None` | $1$ | Use bdmm for this method | Selects Bloch dynamic matrix | FEM/FDM CPU FP64 | `study.operator.kind.bdmm` |
| `basis` | `BlochBasis \| None` | `None` | $1$ | Requires method bdmm; FEM uses full basis | Optional FDM trial space | FEM/FDM CPU FP64 | `study.operator.kind.bdmm` |
| `BlochBasis.harmonics` | `int \| None` | `None` | $1$ | 0 <= M <= (Nx-1)/2 in FDM | Largest signed FDM Fourier order | FDM CPU FP64 | `study.operator.kind.bdmm.harmonics` |
| `BlochBasis.thickness_modes` | `int \| None` | `None` | $1$ | 1 <= P <= Nz in FDM | Number of FDM thickness profiles | FDM CPU FP64 | `study.operator.kind.bdmm.thickness_modes` |
| `operator` | `str` | `linearized_llg` | $1$ | Use full_2x2 for BDMM | Two tangent components | FEM/FDM CPU FP64 | `study.operator` |
| `count` | `int` | `10` | $1$ | Positive integer | Maximum modes per sample | FEM/FDM CPU FP64 | `study.count` |
| `target` | `str` | `lowest` | $1$ | Use frequency_window for FEM | Mode selection | FEM/FDM CPU FP64 | `study.target.kind` |
| `frequency_min` | `float \| None` | `None` | $\mathrm{Hz}$ | Nonnegative in frequency_window | Lower frequency bound | FEM/FDM CPU FP64 | `study.target.frequency_min_hz` |
| `frequency_max` | `float \| None` | `None` | $\mathrm{Hz}$ | Greater than frequency_min | Upper frequency bound | FEM/FDM CPU FP64 | `study.target.frequency_max_hz` |
| `include_demag` | `bool \| None` | `None` | $1$ | Must match the registered field | Include dynamic magnetostatics | FEM/FDM CPU FP64 | `study.operator.include_demag` |
| `equilibrium_source` | `str` | `relax` | $1$ | Use relax or provided with BDMM | Source of static equilibrium | FEM/FDM CPU FP64 | `study.equilibrium.kind` |
| `damping_policy` | `str` | `ignore` | $1$ | BDMM requires ignore | Conservative linearization | FEM/FDM CPU FP64 | `study.damping_policy` |
| `k_sampling` | `KPath \| None` | `None` | $\mathrm{rad\,m^{-1}}$ | Finite vectors and positive segment counts | Signed Bloch path | FEM/FDM CPU FP64 | `study.k_sampling` |
| `bc` | `str \| FloquetBC` | `free` | $1$ | Use FloquetBC with FEM periodic pairs | Spin-wave seam phase | FEM/FDM CPU FP64 | `study.spin_wave_bc` |
| `magnetostatic_bc` | `str` | `open` | $1$ | FEM demag uses floquet_airbox | Boundary for dynamic potential | FEM/FDM CPU FP64 | `study.magnetostatic_bc` |

For FEM, set `target="frequency_window"` and supply both bounds. The requested
count is an upper limit per sample. A narrow window can return fewer modes.
FEM with `floquet_airbox` requires demagnetization, a KPath and the complete
nodal basis. With demagnetization disabled, use `magnetostatic_bc="open"`.
FDM supports `fm.BlochBasis(harmonics=M, thickness_modes=P)`, where $M$
is the largest retained signed Fourier order and $P$ is the number of
thickness profiles. The default retains the full grid basis. Repeat with
larger $M$ and $P$ to test convergence.

:::{dropdown} Path and analysis API reference
:open:

Path fields are serialized into the stage. Analysis functions operate on
saved results and do not change the study's ProblemIR.

| Python | Type | Default | SI unit | Validation | Meaning | Backend | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `stage_id` | `str \| None` | `None` | $1$ | Nonempty when provided | Identifier for the modal stage | FEM/FDM CPU FP64 | `pipeline.stages[*].stage_id` |
| `KPoint.label` | `str \| None` | `required` | $1$ | Nonempty when provided | Label for a path point | FEM/FDM CPU FP64 | `study.k_sampling.points[*].label` |
| `KPoint.k` | `Sequence[float]` | `required` | $\mathrm{rad\,m^{-1}}$ | Three finite components | Bloch wave vector | FEM/FDM CPU FP64 | `study.k_sampling.points[*].k_vector` |
| `KPath.points` | `Sequence[KPoint]` | `required` | $1$ | At least two points | Ordered path vertices | FEM/FDM CPU FP64 | `study.k_sampling.points` |
| `KPath.samples_per_segment` | `Sequence[int]` | `required` | $1$ | Positive counts for every segment | Sampling along each segment | FEM/FDM CPU FP64 | `study.k_sampling.samples_per_segment` |
| `KPath.closed` | `bool` | `False` | $1$ | Boolean | Include the closing segment | FEM/FDM CPU FP64 | `study.k_sampling.closed` |
| `FloquetBC.pair_ids` | `Sequence[str]` | `required` | $1$ | At least one nonempty pair ID | Select periodic mesh faces | FEM CPU FP64 | `study.spin_wave_bc.pair_ids` |
| `FloquetBC.phase_convention` | `str` | `exp_minus_i_k_dot_delta_r` | $1$ | Use the documented negative phase | Sign convention for seam transport | FEM CPU FP64 | `study.spin_wave_bc.phase_convention` |
| `load_fem_bdmm_spectrum.source` | `FemBdmmSpectrum \| Mapping \| str \| Path` | `required` | $1$ | Valid committed spectrum or run directory | Input spectrum | FEM CPU postprocessing | `none (postprocessing)` |
| `unfold_fem_spectrum.source` | `FemBdmmSpectrum \| Mapping \| str \| Path` | `required` | $1$ | Valid FEM spectrum | Source for unfolding | FEM CPU postprocessing | `none (postprocessing)` |
| `unfold_fem_spectrum.direction` | `Sequence[float]` | `(1,0,0)` | $1$ | Finite nonzero three-vector | Axis for signed wave vectors | FEM CPU postprocessing | `none (postprocessing)` |
| `unfold_fem_spectrum.k_min_rad_per_m` | `float` | `-inf` | $\mathrm{rad\,m^{-1}}$ | Not NaN and at most the maximum | Lower signed wave-vector limit | FEM CPU postprocessing | `none (postprocessing)` |
| `unfold_fem_spectrum.k_max_rad_per_m` | `float` | `inf` | $\mathrm{rad\,m^{-1}}$ | Not NaN and at least the minimum | Upper signed wave-vector limit | FEM CPU postprocessing | `none (postprocessing)` |
| `unfold_fem_spectrum.component` | `str \| None` | `None` | $1$ | x, y, z or None | Select a Cartesian weight | FEM CPU postprocessing | `none (postprocessing)` |
| `unfold_fem_spectrum.min_weight` | `float` | `0.0` | $1$ | Finite and nonnegative | Minimum returned weight | FEM CPU postprocessing | `none (postprocessing)` |
| `unfold_fem_spectrum.include_zero` | `bool` | `True` | $1$ | Boolean | Include zero modes | FEM CPU postprocessing | `none (postprocessing)` |
| `project_fem_mode.nodes_m` | `array-like` | `required` | $\mathrm{m}$ | Finite array of shape N by 3 | Mesh coordinates | FEM CPU postprocessing | `none (postprocessing)` |
| `project_fem_mode.tetrahedra` | `array-like` | `required` | $1$ | Unique nondegenerate tetrahedra with valid indices | Mesh connectivity | FEM CPU postprocessing | `none (postprocessing)` |
| `project_fem_mode.u_xyz` | `array-like` | `required` | $1$ | Finite complex array of shape N by 3 | Cartesian mode | FEM CPU postprocessing | `none (postprocessing)` |
| `project_fem_mode.reciprocal_vectors_rad_per_m` | `array-like` | `required` | $\mathrm{rad\,m^{-1}}$ | Finite array with three columns | Requested reciprocal vectors | FEM CPU postprocessing | `none (postprocessing)` |
| `project_fem_mode.bloch_k_rad_per_m` | `Sequence[float]` | `(0,0,0)` | $\mathrm{rad\,m^{-1}}$ | Three finite components | Bloch wave vector | FEM CPU postprocessing | `none (postprocessing)` |
| `project_fem_mode.representation` | `str` | `physical` | $1$ | physical or periodic_envelope | Phase convention of the input | FEM CPU postprocessing | `none (postprocessing)` |
| `project_fem_mode.phase_origin_m` | `Sequence[float]` | `(0,0,0)` | $\mathrm{m}$ | Three finite components | Phase reference position | FEM CPU postprocessing | `none (postprocessing)` |
| `project_fem_mode.cell_mask` | `array-like \| None` | `None` | $1$ | Boolean mask selecting magnetic cells | Exclude air from projection | FEM CPU postprocessing | `none (postprocessing)` |
| `fit_fem_frequencies.modes` | `Sequence[FemUnfoldedMode]` | `required` | $1$ | Modes from unfolding | Candidate modes | FEM CPU postprocessing | `none (postprocessing)` |
| `fit_fem_frequencies.observations` | `Sequence[FemFrequencyObservation]` | `required` | $1$ | At least one observation | Measured frequency points | FEM CPU postprocessing | `none (postprocessing)` |
| `fit_fem_frequencies.unmatched_chi2` | `float` | `25.0` | $1$ | Finite and positive | Penalty per unmatched point | FEM CPU postprocessing | `none (postprocessing)` |
| `fit_fem_frequencies.n_parameters` | `int` | `0` | $1$ | Nonnegative integer | Number of fitted parameters | FEM CPU postprocessing | `none (postprocessing)` |
| `fit_fem_frequencies.min_weight` | `float` | `0.0` | $1$ | Finite and nonnegative | Minimum candidate weight | FEM CPU postprocessing | `none (postprocessing)` |
| `FemFrequencyObservation.k_rad_per_m` | `Vector3` | `required` | $\mathrm{rad\,m^{-1}}$ | Three finite components | Measured wave vector | FEM CPU postprocessing | `none (postprocessing)` |
| `FemFrequencyObservation.frequency_hz` | `float` | `required` | $\mathrm{Hz}$ | Finite and nonnegative | Measured frequency | FEM CPU postprocessing | `none (postprocessing)` |
| `FemFrequencyObservation.sigma_hz` | `float` | `required` | $\mathrm{Hz}$ | Finite and positive | Frequency uncertainty | FEM CPU postprocessing | `none (postprocessing)` |
| `FemFrequencyObservation.k_tolerance_rad_per_m` | `float` | `required` | $\mathrm{rad\,m^{-1}}$ | Finite and nonnegative | Wave-vector matching tolerance | FEM CPU postprocessing | `none (postprocessing)` |
| `FemFrequencyObservation.component` | `str \| None` | `None` | $1$ | x, y, z or None | Measured Cartesian component | FEM CPU postprocessing | `none (postprocessing)` |

:::

### Read modes and compare observations

The study writes spectrum, dispersion and diagnostics alongside the requested
mode profiles. Open the committed result directory with
`load_fem_bdmm_spectrum`. `unfold_fem_spectrum` returns signed wave vectors,
frequency and Cartesian weights. The default reported orders are the origin
and the positive and negative first order of each periodic direction.
`project_fem_mode` accepts additional reciprocal vectors for a saved nodal
field. `fit_fem_frequencies` assigns a measured point to at most one raw
mode per sample and scores its frequency error using the supplied uncertainty.
Use the wave-vector tolerance in rad/m and frequency uncertainty in Hz.
Harmonic overlap alone does not determine measured intensity.

(bdmm-problem-ir)=
## 6. Python to ProblemIR

`Eigenmodes.to_ir()` writes `kind="eigenmodes"` with the requested operator,
target, equilibrium source, path, boundary conditions and outputs.
For example, the operator part of a full-basis request is

```json
{"kind": {"bdmm": {"harmonics": null, "thickness_modes": null}}, "include_demag": true}
```

The requested intent includes solver family, precision and device in the study.
The planner records the resolved execution separately, including the mesh,
periodic pairs and magnetostatic boundary. Saved results retain the sampled
wave vectors, mode identities and harmonic weights. The canonical Python
script can be exported from the scene.

(bdmm-round-trip-and-failure-semantics)=
## 7. Round-trip and failures

The requested intent survives export and import. The resolved execution names
the actual lane. Validation errors include inconsistent field registration,
missing periodic pairs and invalid frequency bounds. Unsupported combinations
include forced GPU, damped or RF-driven BDMM, mechanics and an incomplete FEM
basis for the Floquet airbox. The planner rejects unsupported requests without
a silent fallback. A failed equilibrium certificate or a failed eigensolve
prevents publication of the stage.

(bdmm-discrete-realization)=
## 8. Discrete realizations

### FEM CPU

Each magnetic P1 node contributes two tangent coordinates before periodic
reduction. The mesh can vary in all three dimensions. The dynamic potential
uses the shared magnetic and air mesh. The solver searches the requested
frequency window. The result is a bounded selection of modes, with no general
guarantee that the complete spectrum has been found.

### FDM CPU

The periodic cell has $N_x$ cells along $x$, one along $y$ and $N_z$ layers
along $z$. The Fourier and thickness basis can be truncated. The demagnetizing
field uses the layered Green operator. The reduced residual measures accuracy
inside the trial space. The full residual also exposes error outside it.

### FEM GPU

BDMM has no GPU realization. Other FEM eigenmode methods have their own
capabilities and qualification limits.

### FDM GPU

BDMM has no GPU realization. Select CPU explicitly for this method.

(bdmm-implementation-mapping)=
## 9. Implementation and diagnostics

The planner validates geometry and material assumptions before execution.
The native FEM path assembles the tangent pencil and applies the Bloch
boundary map. It resolves the physical sector after the real-valued
representation and checks independent mode residuals. The FEM projector
uses the consistent magnetic mass matrix. The FDM solver uses a separate
Fourier and thickness trial space.

Read `bdmm_continuation` in the saved per-sample diagnostics to see whether
the FEM continuation succeeded or the full solve was used. The existing
`method="bdmm"` and `operator="full_2x2"` settings select it automatically.
Check the reason and shifted-solve count before interpreting a timing.

A dense or sparse solve, window size and requested mode count affect cost.
Saving more mode fields also increases output size. Treat elapsed time as a
measurement of a specific mesh, window, path, device and output policy.

(bdmm-validation)=
## 10. Check a result

Run the [FEM validation script](https://github.com/MateuszZelent/fullmag/blob/master/examples/validation/check_bdmm_fem.py)
on the saved result directory. It checks exchange-only bars and periodic
cubes against continuum frequencies, and checks the coupled antidot spectrum
and dipolar diagnostics. A separate SciPy assembly can compare the same
discrete problem. Agreement on one mesh establishes algebraic consistency.
Mesh and airbox convergence are separate checks. Compare mode subspaces near
degeneracies and inspect both frequency and weight convergence.
For a continuation check, use the [FEM comparison script](https://github.com/MateuszZelent/fullmag/blob/master/examples/validation/compare_bdmm_fem.py).
It reads two committed results, verifies that the mesh, equilibrium and
physical settings agree, then matches the modes. A global phase change
does not affect the profile comparison. Within a degenerate cluster, the
test compares subspaces in the P1 mass metric. The per-mode harmonic
weights can still change if the basis rotates within that subspace.
Record which points used the reduced solution and time the modal stage
separately from relaxation. The {doc}`perforated bar tutorial
</tutorials/control-room-bdmm-antidot>` includes the commands.

(bdmm-limitations)=
## 11. Limits

This method covers conservative linear modes of a periodic equilibrium.
It does not include finite-amplitude dynamics or a driven measurement model.
FEM uses P1 magnetization and a full nodal basis. The airbox approximates the
open magnetic environment. A finite path samples only the selected vectors.
More Fourier orders in a plot do not add new solved modes. For measured
intensity, specify the excitation and detection model separately.

(bdmm-scientific-bibliography)=
## References

- Körber et al., [finite-element dynamic matrix method](https://arxiv.org/abs/2104.06943).
- González-Chávez et al., [discretized dynamic matrix method](https://arxiv.org/abs/2401.02933).

(bdmm-source-code-index)=
## Source-code index

| Repository path | Stable symbol | Responsibility |
| --- | --- | --- |
| `crates/fullmag-runner/src/fem/eigen_operator.rs` | `bdmm_exchange_curvature` | Constrained exchange curvature |
| `packages/fullmag-py/src/fullmag/model/eigen.py` | `class BlochBasis` | FDM trial-space parameters |
| `packages/fullmag-py/src/fullmag/model/eigen.py` | `class KPath` | Wave-vector path validation and lowering |
| `packages/fullmag-py/src/fullmag/model/eigen.py` | `class KPoint` | Validate and serialize a path vertex |
| `packages/fullmag-py/src/fullmag/model/study.py` | `class FloquetBC` | Periodic pairs and phase convention |
| `packages/fullmag-py/src/fullmag/world.py` | `add_eigenmodes` | Public stage builder |
| `packages/fullmag-py/src/fullmag/model/study.py` | `class Eigenmodes` | Input validation and canonical study fields |
| `crates/fullmag-ir/src/study.rs` | `EigenOperatorIR` | Eigen-operator representation |
| `crates/fullmag-plan/src/fem_bdmm.rs` | `lattice` | FEM capability and seam validation |
| `crates/fullmag-plan/src/bdmm.rs` | `plan_fdm_bdmm` | FDM capability validation |
| `crates/fullmag-runner/src/fem/eigen_solve.rs` | `native_bdmm_bloch_floquet_dense_payload` | Native dense Floquet pencil |
| `crates/fullmag-runner/src/fem/eigen_bdmm.rs` | `project_path` | P1 mass-weighted harmonic projection |
| `backends/fem/cpu/frequency_domain/modal/bdmm_continuation.cpp` | `try_bdmm_continuation` | Certified FEM subspace continuation and fallback |
| `packages/fullmag-py/src/fullmag/analysis/fem_bdmm.py` | `project_fem_mode` | Cartesian mode projection on the magnetic mesh |
| `packages/fullmag-py/src/fullmag/analysis/fem_bdmm.py` | `load_fem_bdmm_spectrum` | Read and validate a committed FEM spectrum |
| `packages/fullmag-py/src/fullmag/analysis/fem_bdmm.py` | `unfold_fem_spectrum` | Unfold signed spatial harmonics |
| `packages/fullmag-py/src/fullmag/analysis/fem_bdmm.py` | `fit_fem_frequencies` | Assign observations and score frequency residuals |
| `packages/fullmag-py/src/fullmag/analysis/fem_bdmm.py` | `class FemFrequencyObservation` | Validate measured frequencies and matching tolerances |
| `crates/fullmag-runner/src/fdm/bdmm/spectrum.rs` | `solve` | FDM reduced or full basis spectrum |
| `crates/fullmag-runner/src/fdm/bdmm/spectrum.rs` | `Basis` | Fourier and thickness trial space |
