# Coupled magnon–polaron frequency domain

- Status: reference contract (v2.1 coupled $(k, \omega)$ eigenmodes & driven response with Barnett/EdH and Nanson shape rotation)
- Owners: fullmag-core
- Last updated: 2026-12-04
- Parent notes: `docs/physics/0700-shared-magnetoelastic-semantics.md`, `docs/physics/0700-frequency-domain-linearized-llg.md`
- Related specs: `docs/specs/problem-ir-magnetoelastic-v1.md`, `docs/specs/mechanical-bc-policy-v0.md`, `docs/specs/output-naming-policy-magnetoelastic-v1.md`
- Related physics notes: `docs/physics/0710-fdm-magnetoelastic-small-strain.md`, `docs/physics/0720-fem-magnetoelastic-small-strain-mfem-gpu.md`, `docs/physics/0831-fem-dynamic-pencil-modal-response-and-krylov.md`

---

(mp-fd-problem-statement)=
## 1. Problem statement

This note defines the direct frequency- and wavevector-domain $(k, \omega)$ linearized operator
contract for coupled **magnon–polaron** dispersion (`stages.add_eigenmodes` with
`include_mechanics=True`) and forced harmonic magnetoacoustic response
(`stages.add_frequency_response` with `include_mechanics=True`) around a certified coupled static
equilibrium $(\mathbf{m}_0, \mathbf{u}_0)$. Rather than extracting dispersion curves through
thousands of time-domain FFT steps—and avoiding the $\kappa \sim 10^{21}$ catastrophic precision
loss of unscaled SI pencils in `FP64`—Fullmag constructs a **congruently scaled** coupled pencil,
eliminates modal velocity $\delta\mathbf{v}$ algebraically via Schur complement inside
shift-and-invert solves, counts dense HBAR substrate overtone combs using lossless parallel MUMPS
Sylvester inertia (with full static-Hessian kernel verification), solves selected windows via
two-matrix `SLEPc EPS_GNHEP` (default/fallback for `EPS_GHIEP`) or complex `cuDSS`, and classifies
hybridized branches via the unscaled phonon participation index $\chi_{\text{ph}}^{(n)} \in [0, 1]$.

### Support and qualification matrix

| Solver | Device | Status | Scope and evidence summary |
|---|---|---|---|
| FEM | CPU | `implemented` | Executable congruently-scaled 3D P1 coupled magnon–polaron `Eigenmodes` & `FrequencyResponse` E2E (airbox Poisson static+dynamic demag, harmonic & IDT drives, multi-$k$ $\mathcal{M}_{\text{track}}$ `branch_id`, multi-window `SLEPc EPS_GNHEP` with Schur $\delta\mathbf{v}$, lossless parallel `MUMPS` Sylvester inertia across `np=1,4`, `oneMKL PARDISO mtype=13`) plus kernel-level 2.5D canonical-$\hat{\mathbf{z}}$ waveguide template (`assemble_waveguide_2p5d_template`). Unsupported options (`fe_order=2`, DMI, Fredkin–Koehler FEM-BEM, oblique roller/LK/PML/SpongeAbl, `PicosecondLaserStrain`, 2.5D E2E dispatch, multi-$k$ `FrequencyResponse`) fail closed. |
| FEM | GPU | `implemented` | Executable congruently-scaled 3D P1 complex `cuDSS` (`CUDSS_C_64F`, full `CUDSS_PHASE_FACTORIZATION`, `NPIVOTS == 0`) Shift-and-Invert Block-Ritz eigensolver (including lossless Hermitian `cuDSS` Sylvester inertia window slicing) and frequency-sweep driven response E2E (`magnon_polaron_gpu_ritz.cu` & `crates/fullmag-runner/src/fem/magnon_polaron.rs`); identical fail-closed scope as FEM CPU. |
| FDM | CPU | `implemented` | Executable congruently-scaled 1D-in-$z$ Virieux staggered Floquet–Bloch multilayer $(k_x, k_y, \omega)$ eigensolver (`oneMKL LAPACK zgeev` via `Fullmag::MklGnuThread`, `libgomp.so.1` ONLY, exact thin-film/multilayer dynamic demag $\widehat{\mathsf{N}}_{k,k'}$, Melcher $\widehat{\mathbf{K}}_{uu}^{\text{rot}}$ Goldstone preservation, exact static-Schur / dynamic-viscous boundary ghost shear closure, $\mathcal{M}_{\text{track}}$ `branch_id`) AND 3D Virieux Harmonic Balance driven response (`oneMKL PARDISO mtype=13` reusing Phase 11 symbolic analysis across frequencies, `04 §3.4.5` per-block residual certification $\le 10^{-8}$, `m_complex` on `fdm_base.grid`, `absorbed_power_density` in $[\mathrm{W/m^3}]$). Double precision only; `Float32`, scalar/spatial DMI, `Lebedev4Grid`, `PlaneStress2D`, non-periodic/non-uniform lateral 1D-$z$ eigen, `AdeCfsPml` / $k \neq 0$ / periodic-demag / multi-$k$ 3D `FrequencyResponse`, STT/SOT/Oersted/frozen-spins/thermal, and uncertified `EquilibriumMechanicalStateIR` fail closed. |
| FDM | GPU | `implemented` | Executable congruently-scaled 1D-in-$z$ Virieux staggered Floquet–Bloch eigensolver via CUDA 12.6 `cusolverDnXgeev` (`CUDA_C_64F`, ZERO silent CPU fallback) AND 3D Virieux Harmonic Balance driven response via NVIDIA `cuDSS` (`CUDSS_C_64F`, `CUDSS_DATA_INFO == 0`, physical block residuals and explicit pivot measurement status) with receipt-accounted CUDA transfers (`floquet_dispersion_1d.cu` & `crates/fullmag-runner/src/fdm/spectral.rs`); identical fail-closed scope as FDM CPU. |

---

(mp-fd-governing-equations)=
## 2. Governing linearized equations

### 2.1 Coupled equilibrium $(\mathbf{m}_0, \mathbf{u}_0)$ and both Turov–Shavrov frozen-lattice oracles

Every $(k, \omega)$ solve starts from a jointly relaxed equilibrium $(\mathbf{m}_0, \mathbf{u}_0)$
satisfying $\mathbf{m}_0 \times \mathbf{H}_{\text{eff},0}[\mathbf{m}_0, \mathbf{u}_0] = \mathbf{0}$
and $\nabla\cdot\boldsymbol{\sigma}(\mathbf{m}_0, \mathbf{u}_0) + \mathbf{f}_{\text{ext},0} = \mathbf{0}$.
At $\mathbf{k} = \mathbf{0}$, dynamic strain is frozen ($\delta\boldsymbol{\varepsilon}(\mathbf{0}) = \mathbf{0}$),
so precessing magnetization experiences the frozen static eigenstrain $\boldsymbol{\varepsilon}_0 = \boldsymbol{\varepsilon}^{\text{mag}}(\mathbf{m}_0)$.
Consistent with `0700` §2.3, Fullmag distinguishes both cubic reference conventions in $\mathbf{k} = \mathbf{0}$
(for YIG: $B_1 = 0.348\,\mathrm{MPa}$, $B_2 = 0.696\,\mathrm{MPa}$, $C_{11}-C_{12} = 161.3\,\mathrm{GPa}$,
$C_{44} = 76.4\,\mathrm{GPa}$, $M_s = 140\,\mathrm{kA/m}$):

- **`anisotropy_reference = "stress_free"` (default, measured relative to $H_{\text{ani}}^{\text{free}}$):**
  $$
  H_{\text{me,gap}}^{[001]} = \frac{B_2^2}{\mu_0 M_s C_{44}} = \mathbf{36.040\,\mathrm{A/m}}, \qquad
  H_{\text{me,gap}}^{[111]} = \frac{4 B_1^2}{3\mu_0 M_s(C_{11} - C_{12})} + \frac{B_2^2}{3\mu_0 M_s C_{44}} = \mathbf{17.704\,\mathrm{A/m}}.
  $$
- **`anisotropy_reference = "clamped"` (measured relative to $H_{\text{ani}}^{\text{clamped}}$):**
  $$
  \Delta H_{\text{mel},0}^{[001]} = \frac{2 B_1^2}{\mu_0 M_s(C_{11} - C_{12})} = \mathbf{8.535\,\mathrm{A/m}}, \qquad
  \Delta H_{\text{mel},0}^{[111]} = \frac{B_2^2}{\mu_0 M_s C_{44}} = \mathbf{36.040\,\mathrm{A/m}}.
  $$

A cubic FEM verification problem uses a uniform equilibrium along $+z$ and
symmetry planes at $x_{\min}$, $y_{\min}$ and $z_{\min}$. Each plane sets the
normal displacement to zero and allows sliding in the tangent directions.
With no static body force, minimization of the cubic elastic and traceless
magnetoelastic energies gives $a=B_1/[3(C_{11}-C_{12})]$ and
$\mathbf u_0=(a(x-x_{\min}),a(y-y_{\min}),-2a(z-z_{\min}))$.
The shear strain and magnetic torque both vanish. A Tet4 mesh reproduces this
affine displacement exactly up to the static solve tolerance. The driven
and eigenmode checks compare the producer's nodal magnetization with the
spectral reference and use the parent vertex map when comparing displacement.

For $s=m\cdot u$ along the magnetic easy axis, the uniaxial energy density is
$e_u=-K_{u1}s^2-K_{u2}s^4$. Its derivatives along $s$ are
$e'_u=-2K_{u1}s-4K_{u2}s^3$, $e''_u=-2K_{u1}-12K_{u2}s^2$, and
$e^{\prime\prime\prime}_u=-24K_{u2}s$. The FEM magnetic Hessian and lattice rotation use this same convention.

For the FEM cubic anisotropy, let $x_i = m\cdot c_i$ in the magnetic crystal axes,
$\sigma=x_1^2x_2^2+x_2^2x_3^2+x_3^2x_1^2$ and $\pi=x_1^2x_2^2x_3^2$.
The energy density is $e=K_{c1}\sigma+K_{c2}\pi+K_{c3}\sigma^2$ in $\mathrm{J/m^3}$.
The laboratory Hessian is the rotated sum of $(K_{c1}+2K_{c3}\sigma)\nabla^2\sigma$,
$K_{c2}\nabla^2\pi$ and $2K_{c3}\nabla\sigma\,\nabla\sigma^T$. The cubic frame is
independent of the elastic tensor frame. A supplied nodal coefficient is interpolated
at each integration point. A `stress_free` reference shifts each supplied $K_{c1}$
value by the owning magnetic body's $\Delta K_{c1}^{ms}$ before interpolation.
For a nonzero shift the intrinsic cubic axes must agree with the elastic axes up to
cubic symmetry, including when the intrinsic coefficients are purely nodal.
The Melcher energy, rotational stiffness and mixed stress
derivatives use the same local cubic law. The local polynomial has degree eight when
$K_{c3}$ is present. The symmetric eight-point differentiation stencil used for its
mixed blocks is exact for this polynomial in exact arithmetic. Spatial quadrature
is elevated for these terms; nonuniform normalized spin textures require mesh convergence.

### 2.2 Coupled first-order pencil $L_{\text{mp}}\Psi = \lambda B_{\text{mp}}\Psi$ and exact Schur elimination of $\delta\mathbf{v}$

Using Fullmag's canonical phasor ansatz $\exp(+\mathrm{i}\omega t)$ ($\lambda = \mathrm{i}\omega = -\Gamma + \mathrm{i}\omega_r$,
$\Gamma = \operatorname{Im}\omega \ge 0$), Bloch–Floquet phase $p_\alpha(\mathbf{k}) = \exp(-\mathrm{i}\mathbf{k}\cdot\Delta\mathbf{r}_\alpha)$,
tangent projection $\delta\mathbf{m} = T\mathbf{q}$, and state vector
$\Psi = [q^{\mathsf{T}}, u^{\mathsf{T}}, v^{\mathsf{T}}, \phi^{\mathsf{T}}]^{\mathsf{T}}$ in
energy-normalized blocks ($A_{qq}$ in $[\mathrm{J}]$, $K_{qu}$ in $[\mathrm{N}]$, $K_{uq} = K_{qu}^{\mathsf{H}}$
with complex conjugation placed strictly on the row test function $N_i^*$ to preserve SAW/DE
chirality, $K_{uu} = \mathbf{K} + \mathbf{K}_{\text{rot,2}}(\mathbf{m}_0)$):

```{math}
:label: eq-mp-coupled-pencil
\begin{aligned}
\underbrace{\begin{bmatrix}
A_{qq}(\mathbf{k}) & K_{qu}(\mathbf{k}) & 0 & A_{q\phi}(\mathbf{k}) \\
K_{uq}(\mathbf{k}) & K_{uu}(\mathbf{k}) & 0 & 0 \\
0 & 0 & M_{uu}(\mathbf{k}) & 0 \\
A_{\phi q}(\mathbf{k}) & 0 & 0 & P(\mathbf{k})
\end{bmatrix}}_{L_{\text{mp}}(\mathbf{k})}
\begin{bmatrix} q \\ u \\ v \\ \phi \end{bmatrix}
&= \lambda
\underbrace{\begin{bmatrix}
-G_{qq}(\mathbf{k}) - D_{qq}^\alpha(\mathbf{k}) & 0 & 0 & 0 \\
0 & -D_{uu}(\mathbf{k}) & -M_{uu}(\mathbf{k}) & 0 \\
0 & M_{uu}(\mathbf{k}) & 0 & 0 \\
0 & 0 & 0 & 0
\end{bmatrix}}_{B_{\text{mp}}(\mathbf{k})}
\begin{bmatrix} q \\ u \\ v \\ \phi \end{bmatrix}, \qquad \lambda = \mathrm{i}\omega, \\
\left(L_{\text{mp}}(\mathbf{k}) - \mathrm{i}\omega B_{\text{mp}}(\mathbf{k})\right)\Psi(\omega) &= +f_{\text{mp}}^{\text{drive}}(\omega)
\;\xrightarrow{\;v = \mathrm{i}\omega u\;}\;
\underbrace{\begin{bmatrix}
A_{qq} + \mathrm{i}\omega(G_{qq} + D_{qq}^\alpha) & K_{qu} & A_{q\phi} \\
K_{uq} & K_{uu} + \mathrm{i}\omega D_{uu} - \omega^2 M_{uu} & 0 \\
A_{\phi q} & 0 & P
\end{bmatrix}}_{\mathcal{Z}_{\text{desc}}(\omega)}
\begin{bmatrix} q \\ u \\ \phi \end{bmatrix}
=
\begin{bmatrix} f_q^{\text{drive}} \\ f_u^{\text{drive}} \\ 0 \end{bmatrix}.
\end{aligned}
```

- **Anti-duplication rule for $A_{qq}$:** Because the native magnetic assembler already incorporates
  the longitudinal equilibrium field $H_\parallel = \mathbf{m}_0\cdot(\mathbf{H}_{\text{mag},0} + \mathbf{H}_{\text{mel},0})$,
  the magnetoelastic assembler adds **only** the second-derivative Hessian block $K_{qq}^{\text{mel,hess}}$.
- **Exact algebraic Schur elimination of $\delta\mathbf{v}$ in Shift-and-Invert:**
  Inside $(L_{\text{mp}} - \sigma B_{\text{mp}})\Psi = r$ at shift $\sigma = \mathrm{i}\omega_{\text{target}}$,
  the velocity row $M_{uu} v - \sigma M_{uu} u = r_v$ gives $v = \sigma u + M_{uu}^{-1} r_v$
  (and when $r = B_{\text{mp}}\tilde{\Psi}$, $r_v = M_{uu}\tilde{u}$ so $M_{uu}^{-1} r_v = \tilde{u}$
  **without inverting $M_{uu}$**!). Substituting into the displacement row yields
  $K_{uq} q + (K_{uu} + \sigma D_{uu} + \sigma^2 M_{uu}) u = r_u - \sigma r_v$, cutting the
  factorized matrix dimension from $2N_{\text{FM}} + N_\phi + 6N_{\text{mech}}$ to
  $N_{\text{aug}} = 2N_{\text{FM}} + N_\phi + 3N_{\text{mech}}$ while preserving exact Hermiticity
  (after scaling row $\phi$ by $-\mu_0$) in the lossless limit $\alpha = 0, D_{uu} = 0$.

`SaveMode` selects eigenfields by raw slot or tracked branch within the requested
samples. Sample indices and path labels form a union, and `all_modes=True`
selects every computed mode at those samples. The scalar dispersion retains
the solver indices. Each selected mode links to little-endian float64 files in
`eigen/mode_fields/sample_NNNN/mode_NNNN/`. Complex pairs are ordered real then
imaginary, with time factor $\exp(+i\omega t)$. The native eigenvector has an
arbitrary common amplitude and phase. The tangent coordinates $q_1,q_2$ are
dimensionless, and the recovered displacement coordinates are in meters.

FEM publishes the two tangent coordinates and three Cartesian displacement
components in parent-vertex order. Its Cartesian magnetic view is
$\delta\mathbf m=q_1\mathbf e_1+q_2\mathbf e_2$ in the native equilibrium frame.
FDM publishes one lateral Fourier profile through the mechanical stack. The
origin and cell sizes define the coordinates. Within a reference cell, the
magnetic pair is at $(1/2,1/2,1/2)$ and the offsets of $u_x,u_y,u_z$ are
$(0,1/2,1/2)$, $(1/2,0,1/2)$ and $(1/2,1/2,0)$. Passive layers have zero
magnetic amplitude. Open stacks include both exterior normal faces, with zero
amplitude on constrained faces. Periodic stacks contain each normal face once.
For a purely acoustic eigenvector the Cartesian view is displacement. On FDM
it collocates both faces of each component using its Bloch phase. The three
native staggered fields can be read independently. The mixed YIG/GGG readback
is exercised by T14 and the equivalent periodic FEM vertices by T15b.

The FEM nodal field stored by the native ABI is the periodic complex displacement envelope.
Every member of a periodic equivalence class receives the same reduced amplitude. The physical
Bloch phasor at node $x$ is the envelope multiplied by $\exp(-i k\cdot x)$.
At Γ the driven FDM phasor at a mechanical cell center is the arithmetic
mean of the two displacement phasors on its staggered faces along each component.
`SaveResponse("u_complex")` stores these values in meters, including passive
mechanical material, in a Zarr array with axes `[z,y,x,component,complex]`.
Its active-cell mean and maximum vector modulus reproduce the two scalar outputs.
For FDM harmonic balance, a cuDSS pivot count carries the status `measured`,
`unsupported` or `not_applicable`. A successful factorization on a device
without this diagnostic is certified by its original SI block residuals.
An error reading an available diagnostic fails the solve. FEM reports the maximum
measured cuDSS pivot count for a sweep or path in `cudss_npivots_max`, together
with its status. A lossless Hermitian inertia count requires a measured zero.
Each active magnetic, potential and mechanical residual must be finite before
the solver accepts a forced response or a positive-frequency mode.

For FEM driven response, `SaveResponse("u_complex")` publishes these values in meters
at `response/field_payloads.zarr/frequency_NNNN/u_complex`. Each frequency point and
both sweep manifests link to its array. Its shape is `[parent mesh nodes, 3, 2]`, with
Cartesian `x,y,z` and real/imaginary parts in that order. Constrained components and
nodes outside the mechanical domain have zero amplitude. The field uses the time
convention $\exp(+i\omega t)$.
For the periodic FDM demagnetizing image sum, combine the numerator decay across the stack
with the layer-separation exponent before exponentiation. The nearest image on the opposite
side of a thick periodic stack has a finite contribution even when $\exp(-qL_z)$ underflows. A finite
stack with two physical end faces admits standing modes through its thickness and a lateral
Bloch vector $(k_x,k_y,0)$. A nonzero $k_z$ requires identification of the two ends.

### 2.3 Mandatory diagonal congruence scaling ($S_L^{\mathsf{T}}, S$)

In raw SI units at GHz frequencies, $\|K_{uu}\| / \|M_{uu}\| \sim \omega^2 \approx 10^{21}\,\mathrm{s^{-2}}$
gives $\kappa(L_{\text{mp}}) \sim 10^{21}$, destroying `FP64` accuracy. Before any LU/$LDL^{\mathsf{H}}$
factorization or `SLEPc`/Ritz call, Fullmag applies the exact diagonal congruence transformation:

```{math}
:label: eq-mp-congruent-scaling
\begin{aligned}
\Psi &= S\,\widetilde{\Psi}, \qquad
S := \operatorname{diag}\!\left(I_q,\; u_{\text{ref}} I_u,\; \omega_{\text{ref}} u_{\text{ref}} I_v,\; \phi_{\text{ref}} I_\phi\right), \qquad
S_L^{\mathsf{T}} := \operatorname{diag}\!\left(I_q,\; u_{\text{ref}} I_u,\; \omega_{\text{ref}} u_{\text{ref}} I_v,\; -\mu_0 \phi_{\text{ref}} I_\phi\right), \\
\widetilde{L}_{\text{mp}}(\mathbf{k})\,\widetilde{\Psi} &= \widetilde{\lambda}\,\widetilde{B}_{\text{mp}}(\mathbf{k})\,\widetilde{\Psi}, \qquad
\widetilde{L}_{\text{mp}} := E_{\text{scale}}^{-1}\,S_L^{\mathsf{T}} L_{\text{mp}} S, \qquad
\widetilde{B}_{\text{mp}} := \omega_{\text{ref}}\,E_{\text{scale}}^{-1}\,S_L^{\mathsf{T}} B_{\text{mp}} S, \qquad
\lambda = \omega_{\text{ref}}\,\widetilde{\lambda} = \mathrm{i}\omega,
\end{aligned}
```

with physical reference scales
$u_{\text{ref}} = \sqrt{\mu_0 M_{s,\text{ref}} / (\gamma_0 \rho_{\text{ref}} \omega_{\text{ref}})}$,
$\phi_{\text{ref}} = M_{s,\text{ref}}\ell_{\text{ref}}$, and
$E_{\text{scale}} = \mu_0 M_{s,\text{ref}}\omega_{\text{ref}} V_{\text{ref}} / \gamma_0$.
Because $A_{q\phi} = -\mu_0 A_{\phi q}^{\mathsf{H}}$, the factor $-\mu_0 \phi_{\text{ref}}$ in
$S_L^{\mathsf{T}}$ restores exact Hermiticity of the 4-block matrix $\widetilde{L}_{\text{mp}} = \widetilde{L}_{\text{mp}}^{\mathsf{H}}$,
preserves every eigenvalue $\lambda = \mathrm{i}\omega$, and reduces $\kappa$ from $\sim 10^{21}$ to $\mathcal{O}(1)$.

### 2.4 Anticrossing gap (isolated TA vs. 3D cubic TA doublet) and unscaled hybridization index $\chi_{\text{ph}}^{(n)}$

At phase matching $\omega_m(k^*) = \omega_{\text{ph},\nu}(k^*) = \omega^*$ ($k^* = \omega^* / c_\nu$,
$C_\nu = \rho c_\nu^2$), single-channel coupling gives the secular splitting $\Delta\omega_{\text{mp}} = 2 g_{\text{mp}}$;
for collinear propagation $\mathbf{k} \parallel \mathbf{m}_0 \parallel [001]$ in cubic YIG
($K_{u1} = 0$, $\Omega_1 = \Omega_2 = \omega^*$, $f^* = 5.0\,\mathrm{GHz}$,
$\gamma_0 = 2.211\times 10^5\,\mathrm{m\,A^{-1}\,s^{-1}}$, $c_T = 3844.160\,\mathrm{m/s}$,
$k^* = 8.17238\,\mathrm{rad/\mu m}$), the two mode spaces yield strictly distinct gaps:

```{math}
:label: eq-mp-anticrossing-gap
\begin{aligned}
\Delta f_{\text{mp}}^{\text{1-TA}} &= \frac{|B_2|}{2\pi}\sqrt{\frac{\gamma_0 \omega^*}{\mu_0 M_s C_{44}}} = \mathbf{79.6312\,\mathrm{MHz}}
\qquad (\text{single isolated linear TA polarization, 2 modes } \{\pm g_{\text{mp}}\}), \\
\Delta f_{\text{mp}}^{\text{3D,doublet}} &= \sqrt{2}\,\Delta f_{\text{mp}}^{\text{1-TA}} = \mathbf{112.6155\,\mathrm{MHz}}
\qquad (\text{full 3D cubic degenerate TA doublet, 3 modes } \{-\sqrt{2}g_{\text{mp}},\, 0,\, +\sqrt{2}g_{\text{mp}}\}), \\
\chi_{\text{ph}}^{(n)}(\mathbf{k}) &:= \frac{\overline{\mathcal{E}}_{\text{ph}}^{(n)}}{\overline{\mathcal{E}}_{\text{mag}}^{(n)} + \overline{\mathcal{E}}_{\text{ph}}^{(n)}} \in [0, 1], \qquad
\Psi^{(n)} = S\,\widetilde{\Psi}^{(n)} \quad (\text{evaluated strictly after unscaling to physical SI units}),
\end{aligned}
```

where the bright circular polarization $\text{TA}_+$ hybridizes with splitting $2\sqrt{2}g_{\text{mp}} = 112.6155\,\mathrm{MHz}$
and $\chi_{\text{ph}}^{(\pm)}(k^*) = \frac{1}{2} + \mathcal{O}(g_{\text{mp}}/\omega^*)$, while the
orthogonal circular polarization $\text{TA}_-$ remains a **dark mode** at $5.000\,\mathrm{GHz}$
($\chi_{\text{ph}}^{\text{dark}} > 0.999$). Sector energies use the unscaled physical eigenvector
$\Psi^{(n)} = S\widetilde{\Psi}^{(n)}$:
$\overline{\mathcal{E}}_{\text{mag}}^{(n)} = \frac{1}{4}(q^{(n)})^{\mathsf{H}} A_{qq}^{\text{sym}} q^{(n)} + \frac{1}{4}\mu_0(\phi^{(n)})^{\mathsf{H}} P \phi^{(n)}$
(positive magnetostatic energy after Schur elimination) and
$\overline{\mathcal{E}}_{\text{ph}}^{(n)} = \frac{1}{4}(u^{(n)})^{\mathsf{H}} K_{uu} u^{(n)} + \frac{1}{4}(v^{(n)})^{\mathsf{H}} M_{uu} v^{(n)}$.
Branch tracking across $\mathbf{k}_m \to \mathbf{k}_{m+1}$ uses the dimensionally uniform energy
metric $\mathcal{M}_{\text{track}}(\omega_{\text{ref}}) = \operatorname{diag}(\omega_{\text{ref}} M_{G,qq},\; \omega_{\text{ref}}^2 M_{uu})$ [$\mathrm{J}$].

### 2.5 v2.1 Barnett/EdH rotational Gilbert block $\mathcal{D}^{\text{rot}}(\mathbf{k})$ and Nanson shape-rotation blocks

When `include_barnett_gyromagnetic = true` with $\alpha > 0$ or `include_shape_rotation = true`
(`0700` §§2.5–2.6), the linearized frequency-domain pencil receives two exact variational block
extensions:

```{math}
:label: eq-mp-barnett-shape-blocks
\begin{aligned}
\mathcal{D}^{\text{rot}}(\mathbf{k}) &=
\begin{bmatrix}
D_{qq}^\alpha & D_{qu}^{\text{Barnett}}(\mathbf{k}) \\
D_{uq}^{\text{Barnett}}(\mathbf{k}) & D_{uu}^{\text{Barnett}}(\mathbf{k})
\end{bmatrix} \succeq \mathbf{0}, \qquad
c_{\text{rot}} := \frac{\alpha\mu_0 M_s}{\gamma_0}, \\
D_{qu}^{\text{Barnett}}(\mathbf{k}) &= \int_{\Omega_{\text{FM}}} c_{\text{rot}}\,T^{\mathsf{H}}\!\left(\mathbf{m}_0 \times \mathbf{B}_\theta(\mathbf{k})\right) dV, \qquad
D_{uq}^{\text{Barnett}} = \left(D_{qu}^{\text{Barnett}}\right)^{\mathsf{H}}, \\
D_{uu}^{\text{Barnett}}(\mathbf{k}) &= \int_{\Omega_{\text{FM}}} c_{\text{rot}}\left(\mathbf{m}_0 \times \mathbf{B}_\theta(\mathbf{k})\right)^{\mathsf{H}}\!\left(\mathbf{m}_0 \times \mathbf{B}_\theta(\mathbf{k})\right) dV, \\
K_{qu}^{\text{shape}}(\mathbf{k})\big|_{\mathbf{s}_0 = \mathbf{0}} &= \int_{\Omega_{\text{FM}}} \mu_0 M_s^2\,T^{\mathsf{H}}\!\left(\hat{\mathbf{n}}_0\mathbf{m}_{0,\perp}^{\mathsf{T}} + m_{0,n}\mathbf{P}_\perp\right)\mathbf{B}_s(\mathbf{k})\,dV, \qquad
K_{uu}^{\text{shape}}(\mathbf{k}) = \int_{\Omega_{\text{FM}}} \mathbf{B}_s(\mathbf{k})^{\mathsf{H}}\,\mathbf{K}_{ss}^{\text{shape}}(\mathbf{m}_0)\,\mathbf{B}_s(\mathbf{k})\,dV.
\end{aligned}
```

- **Schur $\delta\mathbf{v}$ invariance and cross-susceptibility (`G9c`):**
  The Hermitian positive semi-definite rotational Gilbert block $\mathcal{D}^{\text{rot}}(\mathbf{k})$
  enters $B_{\text{mp}}$ (`-D_{qu}^{\text{Barnett}}`, `-D_{uq}^{\text{Barnett}}`, `-D_{uu}^{\text{Barnett}}`)
  and $\mathcal{Z}_{\text{desc}}(\omega)$ (`+\mathrm{i}\omega \mathcal{D}^{\text{rot}}`) under the
  same diagonal congruence scaling ($\widetilde{D}_{qu}^{\text{Barnett}} = \omega_{\text{ref}} E_{\text{scale}}^{-1} u_{\text{ref}} D_{qu}^{\text{Barnett}}$).
  Because $\delta\mathbf{v}$ still couples exclusively to $\delta\mathbf{u}$ through $M_{uu}$, the
  exact 3-block Schur elimination of $\delta\mathbf{v}$ is algebraically unchanged. On a uniform
  ferromagnet with $\mathbf{m}_0 = \hat{\mathbf{z}}$ and FMR frequency $\omega_0 = \gamma_0 H_0$
  driven by harmonic lattice rotation $\theta_+(\omega) = \theta_x + \mathrm{i}\theta_y$, solving
  the coupled linear response reproduces the exact analytical cross-susceptibility
  $m_+(\omega)/\theta_+(\omega) = \alpha\omega / (\omega_0 - \omega + \mathrm{i}\alpha\omega)$
  (purely imaginary $-\mathrm{i}$ at $\omega = \omega_0$, with strictly non-negative absorbed power).
  Whenever $\mathcal{D}^{\text{rot}}$ is nonzero, the pencil is non-Hermitian dissipative and
  lossless Sylvester inertia slicing is disallowed.
- **Conservative Nanson shape-rotation blocks (`G10b` / `G10c`):**
  With $\mathbf{B}_s(\mathbf{k})$ mapping $\delta\mathbf{u} \mapsto \delta\mathbf{s} = -\mathbf{P}_\perp((\nabla - \mathrm{i}\mathbf{k})\delta\mathbf{u})^{\mathsf{T}}\hat{\mathbf{n}}_0$,
  $K_{qq}^{\text{shape}}$ (when $\mathbf{s}_0 \neq \mathbf{0}$), $K_{qu}^{\text{shape}}(\mathbf{k}) = (K_{uq}^{\text{shape}}(\mathbf{k}))^{\mathsf{H}}$,
  and $K_{uu}^{\text{shape}}(\mathbf{k})$ enter $L_{\text{mp}}(\mathbf{k})$ as purely conservative
  Hermitian blocks, preserving lossless Sylvester inertia and exact Goldstone cancellation when
  uniaxial PMA $K_{u1} = \frac{1}{2}\mu_0 M_s^2$ balances thin-film shape anisotropy.

---

(mp-fd-symbols-and-si-units)=
## 3. Symbols and SI units

| Token | Meaning | SI unit |
|---|---|---|
| $L_{\text{mp}}, B_{\text{mp}}$ | coupled magnon–polaron stiffness and gyrotropic-mass pencil matrices | $\mathrm{J}, \mathrm{J\,s}$ |
| $\widetilde{L}_{\text{mp}}, \widetilde{B}_{\text{mp}}$ | congruently scaled dimensionless pencil matrices | $1$ |
| $S, S_L^{\mathsf{T}}$ | right and left diagonal congruence scaling matrices | $1, \mathrm{m}, \mathrm{m\,s^{-1}}, \mathrm{A}$ |
| $u_{\text{ref}}, \phi_{\text{ref}}$ | displacement and scalar-potential congruence scales | $\mathrm{m}, \mathrm{A}$ |
| $E_{\text{scale}}$ | characteristic modal energy scale | $\mathrm{J}$ |
| $\omega, \lambda$ | angular frequency and modal eigenvalue $\lambda = \mathrm{i}\omega$ | $\mathrm{rad\,s^{-1}}, \mathrm{s^{-1}}$ |
| $K_{qu}, K_{uq}$ | cross-coupling magnetoelastic and rotational tangent blocks | $\mathrm{N}$ |
| $H_{\text{me,gap}}$ | Turov–Shavrov frozen-lattice effective field gap | $\mathrm{A\,m^{-1}}$ |
| $\Delta f_{\text{mp}}$ | magnon–polaron anticrossing frequency gap | $\mathrm{Hz}$ |
| $\chi_{\text{ph}}^{(n)}$ | dimensionless phonon participation hybridization index | $1$ |
| $\mathcal{M}_{\text{track}}$ | dimensionally uniform branch-tracking energy metric | $\mathrm{J}$ |
| $\nu_-^{\text{Herm}}$ | lossless Hermitian Sylvester negative eigenvalue count | $1$ |
| $\mathcal{D}^{\text{rot}}$ | Hermitian PSD Barnett/EdH rotational Gilbert damping block | $\mathrm{J\,s}, \mathrm{N\,s}, \mathrm{N\,s\,m^{-1}}$ |
| $D_{qu}^{\text{Barnett}}$ | Barnett/EdH spin-lattice dissipative cross-coupling block | $\mathrm{N\,s}$ |
| $K_{uu}^{\text{shape}}$ | conservative Nanson shape-rotation mechanical stiffness block | $\mathrm{N\,m^{-1}}$ |

---

(mp-fd-assumptions-and-validity)=
## 4. Assumptions and validity

1. **Certified equilibrium prerequisite:** Linearization is valid only around a converged static
   equilibrium $(\mathbf{m}_0, \mathbf{u}_0)$ with $|\mathbf{m}_0 \times \mathbf{H}_{\text{eff},0}|$
   and `elastic_residual_norm` within tolerances; omitting $\mathbf{u}_0$ destroys the positive
   Turov–Shavrov gap.
2. **Strict domain of Sylvester inertia:** Sylvester inertia slicing applies **exclusively to the
   lossless Hermitian pencil** ($\alpha = 0, D_{uu} = 0$) on strictly positive intervals
   $0 < \omega_{\min} \le \omega_a < \omega_b$ with exact factorization (`ICNTL(35) = 0`, no BLR).
   Calling `INFOG(12)` or `CUDSS_DATA_INERTIA` on a damped non-Hermitian matrix is forbidden.
3. **Frequency-dependent CFS-PML in `modal_eigen`:** Because $s_j(\omega)$ depends rationally on
   $\omega$, `modal_eigen` uses linear acoustic ABL or frozen $s_j(\omega_{\text{ref}})$ with a
   non-Hermitian complex solver rather than the lossless `real_frequency_rotated` path.

---

(mp-fd-python-api)=
## 5. Python API

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `study.stages.add_eigenmodes.include_mechanics` | `bool` | `False` | $1$ | boolean requiring active elasticity | enable coupled magnon–polaron eigenproblem | FEM CPU/GPU & FDM CPU/GPU (implemented) | `studies[].eigenmodes.include_mechanics` |
| `study.stages.add_eigenmodes.equilibrium_source` | `str` | `required` | $1$ | valid prior coupled relax stage id | certified $(\mathbf{m}_0, \mathbf{u}_0)$ handoff source | FEM CPU/GPU & FDM CPU/GPU (implemented) | `studies[].eigenmodes.equilibrium_source` |
| `study.stages.add_frequency_response.include_mechanics` | `bool` | `False` | $1$ | boolean requiring active elasticity | enable coupled harmonic response and $S_{21}(\omega)$ | FEM CPU/GPU & FDM CPU/GPU (implemented) | `studies[].frequency_response.include_mechanics` |

```python
# %% Coupled magnon-polaron dispersion and driven response around certified equilibrium
import fullmag as fm

study = fm.study("yig_magnon_polaron_dispersion_contract")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")

yig = study.geometry(fm.Box(200.0e-9, 200.0e-9, 200.0e-9), name="YIG", object_id="yig-mp")
yig.Ms = 140.0e3
yig.Aex = 3.7e-12
yig.alpha = 0.0
yig.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
yig.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
yig.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic",
    B1=3.48e5,
    B2=6.96e5,
    include_rotation=True,
    anisotropy_reference="stress_free",
)

study.exchange()
study.b_ext(0.1785, theta=0.0, phi=0.0)
study.stages.add_relax(stage_id="relax_coupled", mechanics="quasistatic", elastic_rtol=1.0e-10)
study.stages.add_eigenmodes(
    stage_id="mp_bands",
    equilibrium_source="relax_coupled",
    include_mechanics=True,
    count=12,
    target="frequency_window",
    frequency_min=4.5e9,
    frequency_max=5.5e9,
    k_sampling=fm.KPath(
        points=[fm.KPoint("Gamma", (0.0, 0.0, 0.0)), fm.KPoint("KZ", (0.0, 0.0, 1.2e7))],
        samples_per_segment=[40],
    ),
    bc=fm.FloquetBC(["z_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
)
```

---

(mp-fd-problem-ir)=
## 6. ProblemIR

Extends `StudyIR` eigenmode and frequency-response stages (`docs/specs/problem-ir-magnetoelastic-v1.md`)
with `include_mechanics`, `equilibrium_source` pointing to a certified `EquilibriumMechanicalStateIR`,
Floquet phase `exp_minus_i_k_dot_delta_r`, and V2 modal artifacts exporting `omega_rad_s`,
`frequency_hz`, `branch_id`, block residuals `max(eps_q, eps_phi, eps_u)`, and
`mode_hybridization_index` ($\chi_{\text{ph}}^{(n)}$). Driven-response artifacts additionally export
$S_{21}(\omega) = b_2(\omega)/a_1(\omega)$ for electrical RF/IDT ports ($Z_{0,p} = 50\,\Omega$) or
acoustic directional power ratios $b_{\text{ac},2}/a_{\text{ac},1}$ ($Z_{\text{ac}} = \rho c$).

---

For a driven scan the reported phase is $\arg z$ in radians of the same complex
component whose modulus gives `response_amplitude`. The point records the component basis
and its index. Elastic-only spectra use displacement in metres. Mixed spectra use the
dimensionless magnetic response. A zero-amplitude phasor has undefined phase, represented
by JSON null and `undefined_zero_amplitude`. For a mixed system, the dimensionless SI
`susceptibility_tensor` is the response of the mean magnetic moment density to three
independent unit Cartesian field envelopes, in A/m. Each column solves the same
linearized impedance with zero acoustic excitation. For the $e^{+i\omega t}$ convention,
$\chi_{ij}=b_i^H q_j/(\mu_0 V_{\mathrm{FM}})$, where $q_j$ is the physical tangent
response and $(b_i)_{na}=\mu_0\int_{\Omega_\mathrm{FM}} M_s N_n e_{a,n,i}\,dV$.
FDM uses the active magnetic cells and their volumes. FEM integrates its nodal tangent
basis and spatial $M_s$ over magnetic elements. This is the volume mean of
$M_s\,\delta m_i$ per applied $H_j$. At finite Bloch wavevector it refers to the
periodic envelope. Point artifacts store Cartesian response rows, drive columns, and
real/imaginary pairs, together with the magnetic volume and each column's physical
block residual. The authored fields and tractions still determine the reported
displacement and absorbed power. The modal $\chi_{\rm ph}$ belongs to an eigenpair.

In the 3D FDM harmonic balance, `strain_complex` reports the symmetric displacement
gradient. Normal components use opposing staggered faces. Shear components use half
the mean engineering shear of four incident edges, including each solved traction
ghost. Normal stresses use the actual cell constitutive coefficients. For shear the
solver forms $(C_e+i\omega\eta_e)\gamma_e$ on each edge and adds the adjacent-cell
anisotropy and linearized magnetoelastic stress with the same weights as the force
operator. The cell output averages those edge tractions. Both phasors use component
order $xx,yy,zz,yz,xz,xy$. The symmetric stress in pascals excludes antisymmetric
rotational stress. Air cells are zero outside the active mechanical domain.

(mp-fd-round-trip-and-failure-semantics)=
## 7. Round-trip and failure semantics

The quasistatic stage handoff binds the displacement file to the residual
measured on the same accepted step. Its producer records the run, stage, step,
resolved static plan, topology and final magnetization. The spectral consumer
checks the displacement bytes, the topology and the magnetization before
linearizing. The source plan identifies the material, constraints and loads of
the preceding relaxation, including static loads that need not occur in a sweep.
For independent input files the residual is supplied by the author. A
SHA-256 pin verifies those file bytes. Spectral output records the source of
the residual so an externally supplied value can be distinguished from a
solver measurement.

The native study runner exports the coupled response from the mechanical and magnetic
degrees of freedom. The accepted FEM worker uses a magnetic FMR publication schema.
Its preflight reports `accepted_coupled_driven_artifacts_unsupported` before a
coupled solve can consume a solver allocation or publish fields.

- **Requested intent and resolved execution:** Preserves requested product split (`modal_eigen` vs.
  `driven_response`), `include_mechanics`, damping policy, and frequency window separately from
  resolved solver path (`EPS_GNHEP` vs. `EPS_GHIEP`, `MUMPS` inertia vs. contour quadrature,
  `cuDSS` complex type).
- **Validation errors:** Rejects `include_mechanics=True` without active elasticity, missing or
  unconverged `equilibrium_source`, non-positive frequency windows, inconsistent Floquet phase
  metadata, and original-descriptor residuals exceeding $\max(\epsilon_q, \epsilon_\phi, \epsilon_u) > 10^{-8}$.
- **Unsupported combinations:** Requesting Sylvester inertia slicing with nonzero damping
  ($\alpha > 0$, $D_{uu} \neq 0$, or active Barnett/EdH $\mathcal{D}^{\text{rot}} \neq 0$),
  requesting `fe_order = 2` (P2) or mixed Taylor–Hood `P2/P1` in coupled FEM spectral mode
  (`fem_coupled_spectral_taylor_hood_unsupported`), scalar or spatial
  interfacial/bulk/rotated DMI, hybrid Fredkin–Koehler FEM-BEM demagnetization, oblique
  `RollerSymmetry` / `LysmerKuhlemeyer` / `AdeCfsPml` / `SpongeAbl`, time-domain
  `PicosecondLaserStrain`, 2.5D waveguide C ABI E2E dispatch on 3D `MeshIR`, multi-$k$ or
  nonzero-$k$ or periodic-demag or `AdeCfsPml` FDM 3D `FrequencyResponse`, `bias_field_sweep`,
  single-precision (`Float32`), STT/Slonczewski/SOT/Oersted/frozen-spins/thermal/sub-cell
  boundary-correction/inter-region-exchange/legacy-prescribed-strain, or non-periodic /
  laterally non-uniform 1D-in-$z$ FDM eigenmodes fail closed with explicit capability
  diagnostics.
- **Frozen legacy C ABI `v1` vs. append-only production C ABI (`v1` / `v21`):** The frozen v1 stub
  `fullmag_fdm_solve_floquet_1d_v1` in `backends/fdm/api/c_api.cpp` intentionally returns
  `FULLMAG_FDM_ERR_UNSUPPORTED` (preserving binary ABI layout freeze for the v1 descriptor
  header). Production calls route through the append-only entrypoints
  `fullmag_fdm_solve_floquet_1d_ext_v1` / `fullmag_fdm_solve_floquet_1d_v21_v1`,
  `fullmag_fdm_solve_harmonic_balance_3d_v1` / `fullmag_fdm_solve_harmonic_balance_3d_v21_v1`, and
  `fullmag_fem_solve_coupled_magnon_polaron_v21_v1` (passing `fullmag_fem_mechanics_v21_ext_v1`
  without mutating any frozen v1 struct or function signature).

---

(mp-fd-discrete-realization)=
### Published FEM branch assignments

The modal sweep compares displacement and tangent magnetization on their assembled reduced
degrees of freedom. At adjacent samples $a,b$ it stores $q_a^H M_G q_b$ and
$u_a^H M_{uu}u_b$, together with both sector norms. These products include consistent
off-diagonal element masses, spatial material weighting and periodic identification.
The common angular frequency is the arithmetic mean of the positive modal frequencies
in the sweep. The normalized modulus of $q_a^H M_G q_b + \omega_{\rm ref}u_a^H M_{uu}u_b$
determines the descending one-to-one assignment, with indices breaking exact score ties.
Unmatched samples receive fresh labels. The spectrum and dispersion CSV publish the
same labels. The eigen solver diagnostics record the metric and angular frequency.
The native postprocessor operates on the reduced CPU or CUDA eigenvectors after the solve.

### Lowest positive frequency

`Lowest` selects eigenvalues in ascending order of $\operatorname{Re}\omega>0$, with multiplicity.
For a stable conservative pencil, eliminating the negative definite potential block gives a
positive physical energy on the complement of the rigid kernel. A pure displacement null
vector contributes one negative direction to $Z(0^+)$ through $-\omega^2 M_{uu}$.
If $r$ such directions span the kernel, the number of positive modes below a regular
endpoint $b$ equals $n_-(Z(b))-n_\phi-r$. The lower slice endpoint must have zero
positive count. An inertia count at an arbitrary small positive frequency alone cannot
establish that property. Every regular slice is verified against the number of independent
eigenvectors and the original SI block residuals before returning the requested prefix.

With damping or an unresolved conservative kernel, a bounded complete finite spectrum
eliminates the algebraic potential. In descriptor order $(D,\phi)$ with $D=(q,u,v)$,
solving $[iB_{:D},-L_{:\phi}]X=L_{:D}$ yields $T=X_D$ and $\phi=X_\phi z_D$.
The eigenvalues of $T$ are the dimensionless finite roots. The reference angular frequency
rescales these roots and sets no physical frequency cutoff. Roots at zero and purely
relaxational roots do not count as positive oscillations. Size, separation and residual
checks can report an unresolved `Lowest` request before publishing a mode.

## 8. Discrete realization (`SLEPc`, parallel `MUMPS` HBAR inertia, complex `cuDSS`, 2.5D waveguide, 1D-in-$z$ FDM)

1. **Real-split `SLEPc` (`EPS_GNHEP` default / `EPS_GHIEP` fallback):**
   Because Fullmag compiles `PETSc`/`SLEPc` in real `double`, the congruently scaled lossless
   pencil uses the exact $2\times 2$ realification $(R(\widetilde{L}_{\text{mp}}), R(\mathrm{i}\widetilde{B}_{\text{mp},0}))$.
   Since $R(\mathrm{i}\widetilde{B}_{\text{mp},0})$ is symmetric **indefinite and singular**
   (zero block of size $2N_\phi$), `EPS_GHEP` is illegal; **`SLEPc EPS_GNHEP`** with
   `STSetType(st, STSINVERT)`, `STSetShift(st, omega_target)`, `EPSSetTarget(eps, omega_target)`,
   and `EPSSetWhichEigenpairs(eps, EPS_TARGET_MAGNITUDE)` serves as the unconditionally stable
   default production path and automatic fallback for `EPS_GHIEP` (with true-residual certification
   on the original unscaled descriptor).
2. **Lossless HBAR Sylvester inertia slicing in parallel `MUMPS`:**
   For thick-substrate HBAR combs (e.g., $\sim 450$ overtones in $200\,\mu\mathrm{m}$ GGG across
   $2\text{–}6\,\mathrm{GHz}$), window mode counts use exact $LDL^T$ inertia
   $N_{\text{modes}}(\omega_a, \omega_b) = |\nu_-^{\text{Herm}}(\omega_b) - \nu_-^{\text{Herm}}(\omega_a)| = \frac{1}{2}|\nu_-^{\text{real-split}}(\omega_b) - \nu_-^{\text{real-split}}(\omega_a)|$
   exclusively for $\alpha = 0, D_{uu} = 0$ with parallel MUMPS configured strictly as
   **`ICNTL(13)=1, ICNTL(24)=1, ICNTL(35)=0`** (disabling ScaLAPACK root omission in `INFOG(12)`,
   enabling zero-pivot detection in `INFOG(28)`, and disabling BLR) and asserting
   **`INFOG(1)==0, INFOG(28)==0`**. Base inertia at $\omega_{\min} > 0$ is verified explicitly
   against the **actual kernel of the full static Hessian $\mathcal{H}_{\text{stat}}$** (including
   $K_{uu}^{\text{rot}}$) rather than assuming $N_\phi + d_{\text{null}}$ blindly. Damped problems
   slice via a lossless surrogate or Cauchy contour quadrature (`contour_interval_solver.cpp`).
3. **Complex `cuDSS` (`CUDSS_C_64F`), 2.5D waveguide, and 1D-in-$z$ FDM:**
   GPU frequency sweeps reuse symbolic `CUDSS_PHASE_ANALYSIS` across $\omega_m$ (`CUDSS_MTYPE_HERMITIAN`
   for lossless, `CUDSS_MTYPE_SYMMETRIC` for damped $k=0$ mechanics, `CUDSS_MTYPE_GENERAL` for
   general damped $\mathbf{k}\neq\mathbf{0}$). Cross-sectional 2.5D waveguides pre-assemble five
   real $k$-independent matrices ($K_{uu}^{(0,1,2)}, A_{qu}^{(0,1)}$), while 1D-in-$z$ FDM builds
   the congruently scaled Virieux Bloch operator directly (`MKL zgeev` / `cuSOLVER`).

---

(mp-fd-implementation-mapping)=
## 9. Implementation mapping

The coupled FEM $(k, \omega)$ magnon–polaron solver is implemented in:
- `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp` (`assemble_coupled_magnon_polaron_3d`, `assemble_waveguide_2p5d_template`, `build_congruent_scaling`, `unscale_and_certify_mode`, `evaluate_m_track_overlap`),
- `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_slepc.cpp` (`compute_lossless_sylvester_inertia_mumps`, `solve_magnon_polaron_slepc`, `solve_magnon_polaron_driven_cpu`),
- `backends/fem/gpu/frequency_domain/magnon_polaron/magnon_polaron_gpu_ritz.cu` (`solve_magnon_polaron_gpu_block_ritz`, `solve_magnon_polaron_driven_gpu_cudss`, `compute_lossless_sylvester_inertia_cudss`),
- `crates/fullmag-runner/src/fem/magnon_polaron.rs` (`execute_fem_coupled_magnon_polaron_frequency_response`, `execute_fem_coupled_magnon_polaron_eigen`, strict `EquilibriumMechanicalStateIR` certification).

The coupled FDM $(k_x, k_y, \omega)$ 1D-in-$z$ multilayer Virieux Floquet–Bloch eigensolver and
3D Virieux Harmonic Balance driven-response solver are implemented in:
- `backends/fdm/cpu/elastodynamics/floquet_dispersion_1d.cpp` (`solve_floquet_1d_ext`, `solve_harmonic_balance_3d`, exact Virieux $\hat{d}_\alpha, \hat{\mu}_\alpha$ symbols, canonical FullMag $K_{u2}$ / $K_{c3}$ anisotropy with $SO(3)$ static $\boldsymbol{\omega}_0$ pullback, static-Schur / dynamic-viscous boundary ghost shear closure, Melcher $\widehat{\mathbf{K}}_{uu}^{\text{rot}}$, exact layer-averaged 1D-$z$ dynamic demag $\widehat{\mathsf{N}}_{k,k'}$, solid–air-safe interior $\mathbf{u}_0$ gradient reconstruction, `oneMKL LAPACK zgeev`, `oneMKL PARDISO mtype=13` with Phase 11 symbolic analysis reuse, and strict `04 §3.4.5` per-block operator-norm residual certification $\le 10^{-8}$),
- `backends/fdm/gpu/cuda/elastodynamics/floquet_dispersion_1d.cu` (`gpu_cusolver_zgeev_colmajor` via CUDA 12.6 `cusolverDnXgeev` `CUDA_C_64F`, `gpu_cudss_harmonic_balance_sweep` via `cuDSS` `CUDSS_C_64F` with SI residuals and receipt-accounted CUDA transfers),
- `crates/fullmag-runner/src/fdm/spectral.rs` (`execute_fdm_coupled_eigen`, `execute_fdm_coupled_frequency_response`, canonical Voigt isotropic $b_{\text{iso}} = -3\lambda_s\mu_{\text{Voigt}}$, strict `EquilibriumMechanicalStateIR` certification, independent sector damping policies, `m_complex` extraction on `fdm_base.grid`, and `absorbed_power_density` in $[\mathrm{W/m^3}]$).
- Frozen C ABI compatibility note: `backends/fdm/api/c_api.cpp` retains the frozen v1 signature `fullmag_fdm_solve_floquet_1d_v1` as an explicit fail-closed stub (`FULLMAG_FDM_ERR_UNSUPPORTED`), while all production calls route through the append-only entrypoints `fullmag_fdm_solve_floquet_1d_ext_v1` and `fullmag_fdm_solve_harmonic_balance_3d_v1`.

Existing magnetic-only foundations remain in `packages/fullmag-py/src/fullmag/world.py` (`frequency_response_stage`) and `backends/fem/include/frequency_domain/linearized_dynamic_pencil.hpp` (`apply_Aomega`).

---

(mp-fd-validation)=
## 10. Validation

- **G4 Turov–Shavrov oracles ($\mathbf{k} = \mathbf{0}$, $< 2\times 10^{-4}$):** Verifies YIG
  `stress_free` gaps ($36.040\,\mathrm{A/m}$ for $[001]$, $17.704\,\mathrm{A/m}$ for $[111]$) and
  `clamped` shifts ($8.535\,\mathrm{A/m}$ for $[001]$, $36.040\,\mathrm{A/m}$ for $[111]$).
- **G5 YIG anticrossing split ($f^* = 5.0\,\mathrm{GHz}$, $< 0.5\%$):** Verifies separately the
  single isolated TA gap **$79.6312\,\mathrm{MHz}$** and the full 3D cubic TA doublet bright gap
  **$112.6155\,\mathrm{MHz}$** (plus dark mode $\text{TA}_-$ at $5.000\,\mathrm{GHz}$ with
  $\chi_{\text{ph}}^{\text{dark}} > 0.999$ and bright $|\chi_{\text{ph}}^{(\pm)}(k^*) - 0.500| \le 5\times 10^{-3}$).
- **G6 HBAR & G7 Melcher ratio:** Verifies Mason transfer-matrix HBAR resonances with parallel MUMPS
  inertia parity against dense LAPACK on small meshes, Melcher birefringence matrix-element ratio
  $|B_2 - K_{u1}|/|B_2 + K_{u1}|$ ($< 10^{-9}$) and 3D doublet-to-singlet gap ratio
  $\sqrt{2}|B_2 - K_{u1}|/|B_2 + K_{u1}|$ ($< 0.5\%$), plus original-descriptor residuals $\le 10^{-8}$.
- **G9c Barnett/EdH cross-susceptibility & G10b/G10c Nanson shape rotation (`examples/validation/magnetoelastic_g{9,10}_*.py`):**
  Verifies exact frequency-domain Barnett cross-susceptibility
  $m_+/\theta_+ = \alpha\omega / (\omega_0 - \omega + \mathrm{i}\alpha\omega)$ ($< 10^{-6}$ across
  all 4 lanes, plus 1D-$z$ Floquet rotational Gilbert damping), exact 1D-$z$ Floquet Goldstone
  cancellation at $K_{u1} = \frac{1}{2}\mu_0 M_s^2$, and Xu et al. chiral SAW drive & nonreciprocal
  rectification $P(+k)/P(-k)$.

---

(mp-fd-limitations)=
## 11. Limitations

- Lossless Sylvester inertia cannot be applied directly to damped non-Hermitian pencils ($\alpha > 0$,
  $D_{uu} \neq 0$, or active Barnett/EdH $\mathcal{D}^{\text{rot}} \neq 0$) or frequency-dependent
  `CFS-PML` eigenproblems.
- Mixed Taylor–Hood `P2/P1` ($\nu_{\text{eff}} \ge 0.499$) is unsupported in coupled FEM
  frequency-domain spectral solves (`fem_coupled_spectral_taylor_hood_unsupported`).
- Coupled FDM 1D-in-$z$ Floquet–Bloch eigenmodes require periodic lateral $(x, y)$ boundary
  conditions, zero lateral magnetic-to-mechanical subgrid offset, and laterally uniform $(x, y)$
  material, $\mathbf{m}_0$, $\mathbf{u}_0$, $M_s$, $A_{\text{ex}}$, $\alpha$, and static field
  profiles (and $n_z \ge 2$ whenever $\mathbf{u}_0 \neq \mathbf{0}$); arbitrary 3D finite-lateral-geometry
  eigenmodes remain on the FEM lane.
- Coupled FDM 3D Harmonic Balance currently requires $\mathbf{k} = \mathbf{0}$, rejects
  `AdeCfsPml` boundaries (requiring `LysmerKuhlemeyer`, `SpongeAbl`, `TractionFree`, or `Clamped`
  BCs), rejects periodic boundary conditions when 3D Newell demagnetization is enabled, and bounds
  exact 3D Newell demagnetization to $\le 512$ ferromagnetic cells.
- Single precision (`Float32`), scalar/spatial interfacial/bulk/rotated DMI, `Lebedev4Grid`,
  `PlaneStress2D`, STT/Slonczewski/SOT/Oersted/frozen-spins/thermal/sub-cell boundary-correction/
  inter-region-exchange/legacy-prescribed-strain, multi-FM distinct $\Delta K_{c1}^{\text{ms}}$,
  and multi-$k$ `FrequencyResponse` sweeps fail closed across coupled spectral lanes.

---

(mp-fd-scientific-bibliography)=
## 12. Scientific bibliography

1. C. Kittel, *Interaction of Spin Waves and Ultrasonic Waves in Ferromagnetic Crystals*, Phys. Rev. **110**, 836 (1958).
2. E. A. Turov and V. G. Shavrov, *Broken symmetry and magnetoacoustic effects in ferro- and antiferromagnetics*, Sov. Phys. Usp. **26**, 593 (1983).
3. B. A. Kalinikos and A. N. Slavin, *Theory of dipole-exchange spin wave spectrum for ferromagnetic films*, J. Phys. C **19**, 7013 (1986), DOI: `10.1088/0022-3719/19/35/7013`.
4. R. L. Melcher, *Experimental Verification of First-Order Rotational Effects in the Magnetoelastic Properties of an Antiferromagnet*, Phys. Rev. Lett. **25**, 1201 (1970).
5. MUMPS Team, *MUMPS User's Guide (v5.9.2)* (`ICNTL(13)`, `ICNTL(24)`, `INFOG(12)`, `INFOG(28)`).
6. V. Hernandez, J. E. Roman, and V. Vidal, *SLEPc: A scalable and flexible toolkit for the solution of eigenvalue problems*, ACM Trans. Math. Softw. **31**, 351–362 (2005).

---

(mp-fd-source-code-index)=
## 13. Source-code index

| Path | Symbol | Responsibility | Evidence status |
|---|---|---|---|
| `examples/validation/test_task13_fem_magnon_polaron_spectrum.py` | `test_5_audit_p02_e2e_driven_response_eigenmodes_and_fail_closed` | Checks the magnetization and affine displacement used to linearize the manufactured cubic FEM problem. | `implemented` |
| `crates/fullmag-runner/src/mechanical_equilibrium.rs` | `capture_quasistatic` | Connects a converged quasistatic displacement and its measured residual to the spectral linearization. | `implemented` |
| `packages/fullmag-py/src/fullmag/world.py` | `frequency_response_stage` | Existing stage-first frequency-response lowering and Floquet metadata entrypoint. | `implemented` |
| `backends/fem/include/frequency_domain/linearized_dynamic_pencil.hpp` | `apply_Aomega` | Existing phase-aware magnetic linearized dynamic pencil operator. | `implemented` |
| `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp` | `assemble_coupled_magnon_polaron_3d` | 3D open/clamped/`floquet_airbox` coupled magnon–polaron pencil assembly with disjoint $K_{qq}^{\text{mel},0}$, $K_{uu}^{\text{rot}}(\mathbf{m}_0)$, $N_i^*$-conjugated $A_{qu}(\mathbf{k})$, and unscaled dynamic magnetostatics. | `implemented` |
| `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp` | `assemble_waveguide_2p5d_template` | Pre-assembled 2.5D cross-section waveguide template along canonical $\hat{\mathbf{z}}$. | `implemented` |
| `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp` | `build_congruent_scaling` | Mandatory diagonal congruence scaling $S_L^{\mathsf{T}}, S, E_{\text{scale}}$ with corrected row-4 signs and 3-block Schur impedance assembly. | `implemented` |
| `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp` | `unscale_and_certify_mode` | Post-unscaling $\Psi = S\widetilde{\Psi}$ evaluation of $\chi_{\text{ph}}^{(n)}$ and original-descriptor block residuals. | `implemented` |
| `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp` | `evaluate_m_track_overlap` | Dimensionally homogeneous branch-tracking energy metric $\mathcal{M}_{\text{track}}(\omega_{\text{ref}})$ in $[\mathrm{J}]$. | `implemented` |
| `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_slepc.cpp` | `compute_lossless_sylvester_inertia_mumps` | Multi-window `SLEPc EPS_GNHEP`, lossless parallel `MUMPS` Sylvester inertia (`ICNTL(13)=1, 24=1, 35=0`) with static Hessian kernel verification, and CPU `oneMKL PARDISO mtype=13` driven response. | `implemented` |
| `backends/fem/gpu/frequency_domain/magnon_polaron/magnon_polaron_gpu_ritz.cu` | `solve_magnon_polaron_gpu_block_ritz` | GPU complex `cuDSS` (`CUDSS_C_64F`) Shift-and-Invert Block-Ritz eigensolver, lossless Hermitian `cuDSS` Sylvester inertia, and driven frequency sweep (`NPIVOTS == 0`). | `implemented` |
| `crates/fullmag-runner/src/fem/magnon_polaron.rs` | `execute_fem_coupled_magnon_polaron_frequency_response` | Strict `EquilibriumMechanicalStateIR` certification, coupled FEM CPU/GPU `FrequencyResponse` & `Eigenmodes` execution, and canonical spectral artifact emission. | `implemented` |
| `backends/fdm/cpu/elastodynamics/floquet_dispersion_1d.cpp` | `solve_floquet_1d_ext` | Congruently-scaled 1D-in-$z$ Virieux staggered Floquet–Bloch multilayer eigensolver (`oneMKL LAPACK zgeev`), Melcher $\widehat{\mathbf{K}}_{uu}^{\text{rot}}$, exact 1D-$z$ dynamic demag $\widehat{\mathsf{N}}_{k,k'}$, Schur ghost elimination, unscaled certification, and $\mathcal{M}_{\text{track}}$ `branch_id`. | `implemented` |
| `backends/fdm/cpu/elastodynamics/floquet_dispersion_1d.cpp` | `solve_harmonic_balance_3d` | Congruently-scaled 3D Virieux Harmonic Balance driven-response solver (`oneMKL PARDISO mtype=13` CPU / `cuDSS` GPU dispatch) with unscaled block residual and absorbed power certification. | `implemented` |
| `backends/fdm/gpu/cuda/elastodynamics/floquet_dispersion_1d.cu` | `gpu_cusolver_zgeev_colmajor` | Genuine GPU 1D-in-$z$ Floquet eigensolver via CUDA 12.6 `cusolverDnXgeev` (`CUDA_C_64F`) and GPU 3D Harmonic Balance via complex `cuDSS` (`CUDSS_C_64F`, physical residuals and pivot telemetry) with receipt-accounted transfers. | `implemented` |
| `crates/fullmag-runner/src/fdm/spectral.rs` | `execute_fdm_coupled_eigen` | Production FDM CPU/GPU runner wiring for `FdmEigenPlanIR` and `FdmFrequencyResponsePlanIR`, strict `EquilibriumMechanicalStateIR` validation, independent sector damping policies, and canonical artifact emission. | `implemented` |
| `examples/validation/magnetoelastic_g9_barnett_edh.py` | `run_g9` | Gate `G9c` frequency-domain Barnett/EdH cross-susceptibility $m_+/\theta_+$ and 1D-$z$ Floquet rotational damping validation. | `implemented` |
| `examples/validation/magnetoelastic_g10_shape_rotation.py` | `run_g10` | Gate `G10b`/`G10c` Nanson shape-rotation spectral Goldstone cancellation and Xu et al. chiral SAW nonreciprocity validation. | `implemented` |

### Baza zespolonego pola magnetycznego w odpowiedzi wymuszonej

W FEM pole `m_complex` zachowuje kolejność par zespolonych $q_1,q_2$ w węźle
rodzica. Metadane `m_complex_metadata` podają lokalną bazę styczną. Tablica
Zarr `delta_m_complex` zawiera bezwymiarową amplitudę
$\delta\mathbf m=q_1\mathbf e_1+q_2\mathbf e_2$ w bazie globalnej XYZ na tych
samych węzłach. Oba pola zachowują periodyczną obwiednię Blocha. W FDM
`m_complex` zawiera tę globalną amplitudę w środkach komórek magnetycznych.

### Zespolone odkształcenie i naprężenie na elementach FEM

Średnia po objętości każdego aktywnego elementu $e$ korzysta z tej samej
reguły MFEM, transformacji geometrii i klas periodycznych co macierze 3D.
Dla obwiedni $\exp(-i\mathbf k\cdot\mathbf r)$ przyjmujemy
$D_k N=\nabla N-i\mathbf k N$ i $\gamma=B_k u$ w konwencji inżynierskiej.
`strain_complex` publikuje sześć składowych $\langle\epsilon\rangle_e$
w kolejności $xx,yy,zz,yz,xz,xy$, ze ścinaniami $\gamma_j/2$.
`stress_complex` publikuje w Pa średnią symetrycznego naprężenia
$\langle (C+i\omega(\eta+\beta_R C))\gamma+
\operatorname{sym}(\partial_m\sigma_{mag})\,\delta m\rangle_e$.
Macierze materiałowe są stałe w obrębie elementu. Pochodna magnetostrykcji,
interpolowana magnetyzacja równowagowa oraz lokalne ramy styczne korzystają
z kwadratury sprzężenia magnetosprężystego. Tarcie masowe i antysymetryczne
naprężenie rotacyjne pozostają w odpowiednich równaniach dynamicznych.

Oba bufory mają osie `[parent_mesh_element, tensor_component, complex]`.
Poza mechaniczną podsiatką wartości są zerowe. Dla dyskretyzacji pierwszego
rzędu elementami mechanicznymi mogą być Tet4, Prism6 i Hex8. Pyramid5 jest
obsługiwany w powietrzu. Pyramid5 z mechanicznym znacznikiem materiałowym
lub inny niż pierwszy rząd wymaga zatrzymania przed rozwiązaniem.
