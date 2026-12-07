---
title: "µMAG Standard Problem #4: Comparative FDM GPU vs. FEM GPU Study"
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-validation-mumag-sp4-fem-fdm-study)=
# µMAG Standard Problem #4: Comparative FDM GPU vs. FEM GPU Study

This comparative study presents a publication-grade verification of FullMag's GPU finite-difference
(**FDM GPU**, `cuda_fdm`) and GPU finite-element (**FEM GPU**, `fem_native_gpu`) micromagnetic
solvers against the authoritative **NIST µMAG Standard Problem #4** reference corpus — M. Donahue
and D. Porter's **OOMMF** (`1 × 1 × 1 nm`) and the **Albuquerque** (`2 nm` / `4 nm`) submissions —
as well as **MuMax3 3.12**. All FullMag computations reported here were executed in double-precision
strict mode (`FP64 Strict`, `lossy_fallback_used = false`) on an **NVIDIA GeForce RTX 4080 SUPER**
(`sm_89`, `16 GiB` VRAM).

Beyond headline accuracy, this article quantifies three physical and numerical questions central to
cross-method micromagnetics:

1. **Cross-solver physical equivalence:** When both engines integrate the same continuum
   Landau–Lifshitz–Gilbert (LLG) model on adequately resolved thin-film discretizations, do FDM
   (analytic Newell FFT) and FEM (quadratic $P_2$ scalar potential with Robin airbox closure)
   converge to identical S-state energies, switching times, and 2D domain-wall textures?
2. **Discretization sensitivity in thin films:** Why do naive linear-potential ($P_1$) or
   under-resolved airbox FEM setups systematically underestimate thin-film demagnetizing energy by
   $15\text{–}17\%$ and switch $3\text{–}4\;\mathrm{ps}$ early, and how completely does quadratic
   $P_2$ potential recovery close that gap?
3. **Algorithmic and hardware trade-offs:** How do Barzilai–Borwein projected-gradient relaxation
   (`PG-BB`), overdamped Runge–Kutta relaxation, zero-padded `cuFFT` convolution, sparse direct
   GPU Cholesky factorization (`cuDSS`), and iterative `hypre` CG/AMG compare in wall time and
   memory footprint on modern GPU hardware?

::::{grid} 1 1 2 2
:gutter: 3

:::{grid-item-card} S-State Energy Agreement
**`+0.48%` $E_{\mathrm{demag}}$ · `−0.93%` $E_{\mathrm{total}}$**

FEM GPU (`3 nm` $P_2$) vs. FDM GPU (`2.5 nm` Newell FFT), well inside the $\pm 3\%$ acceptance gate; `2 nm` $P_2$ narrows the gap to `−0.72%`.
:::

:::{grid-item-card} Field 1 Switching Time
**$\Delta t_0 = -0.32\;\mathrm{ps}$ (`0.23%`)**

FEM GPU (`138.18 ps`) and FDM GPU (`138.50 ps`) bracket NIST OOMMF (`138.42 ps`) squarely inside the Albuquerque band `[137.97, 139.90] ps`.
:::

:::{grid-item-card} Spatial Texture Fidelity
**$r = 0.99996$ (FDM) · $r = 0.99985$ (FEM)**

Midplane 2D vector correlation at $\langle m_x \rangle = 0$ against NIST OOMMF `stdprob4a-138ps.omf` (`0.9999996` / `0.99987` in S-state).
:::

:::{grid-item-card} Field 2 & Relaxation Speed
**FDM `136.85 ps` · FEM PG-BB `2.37×` faster**

FDM GPU matches NIST OOMMF Field 2 (`136.68 ps`, norm RMS `0.047`); FEM `PG-BB` relaxes the S-state in `23.2 s` (`106` steps) vs. `55.0 s` for FDM `RK23`.
:::
::::

---

## 1. Benchmark Specification and Governing Continuum Model

NIST µMAG Standard Problem #4 evaluates dynamic magnetization reversal in a thin rectangular
Permalloy ($\mathrm{Ni}_{80}\mathrm{Fe}_{20}$) nanostrip of dimensions
$L_x \times L_y \times d = 500 \times 125 \times 3\;\mathrm{nm}^3$ ($V = 1.875 \times 10^{-22}\;\mathrm{m}^3$).
Because the film thickness $d = 3\;\mathrm{nm}$ is well below the magnetostatic exchange length
$\ell_{\mathrm{ex}} \approx 5.69\;\mathrm{nm}$, the equilibrium magnetization lies almost entirely
in the film plane ($xy$) with negligible vertical variation, while its large lateral aspect ratio
($L_x / L_y = 4$) and thin-film aspect ratio ($L_y / d \approx 41.7$) produce strong shape
anisotropy and sharp demagnetizing edge charges.

### 1.1 Governing equations

The unit magnetization field $\mathbf{m}(\mathbf{r}, t) = \mathbf{M}(\mathbf{r}, t) / M_s$
($\lVert \mathbf{m} \rVert_2 = 1$ in the magnetic domain $\Omega_{\mathrm{m}}$) evolves under the
damped Landau–Lifshitz–Gilbert equation in explicit Landau–Lifshitz form:

```{math}
:label: eq-sp4-llg
\frac{\partial \mathbf{m}}{\partial t}
= -\frac{\gamma_0}{1 + \alpha^2}
  \left[
    \mathbf{m} \times \mathbf{H}_{\mathrm{eff}}
    + \alpha\,\mathbf{m} \times \left(\mathbf{m} \times \mathbf{H}_{\mathrm{eff}}\right)
  \right],
\qquad \mathbf{r} \in \Omega_{\mathrm{m}},
```

subject to the homogeneous natural exchange boundary condition
$\partial_n \mathbf{m} = \mathbf{0}$ on $\partial\Omega_{\mathrm{m}}$. The total micromagnetic
Gibbs free energy combines symmetric Heisenberg exchange, magnetostatic self-energy, and external
Zeeman coupling (crystalline anisotropy is identically zero in SP4):

```{math}
:label: eq-sp4-energy
E[\mathbf{m}]
= \underbrace{\int_{\Omega_{\mathrm{m}}} A_{\mathrm{ex}} \lVert \nabla \mathbf{m} \rVert_F^2 \,\mathrm{d}V}_{E_{\mathrm{ex}}}
  \underbrace{-\frac{\mu_0 M_s}{2} \int_{\Omega_{\mathrm{m}}} \mathbf{m} \cdot \mathbf{H}_{\mathrm{d}}[\mathbf{m}] \,\mathrm{d}V}_{E_{\mathrm{demag}}}
  \underbrace{-\mu_0 M_s \int_{\Omega_{\mathrm{m}}} \mathbf{m} \cdot \mathbf{H}_{\mathrm{ext}} \,\mathrm{d}V}_{E_{\mathrm{Zeeman}}},
```

whose variational derivative yields the effective magnetic field:

```{math}
:label: eq-sp4-heff
\mathbf{H}_{\mathrm{eff}}[\mathbf{m}]
= -\frac{1}{\mu_0 M_s}\frac{\delta E}{\delta \mathbf{m}}
= \frac{2 A_{\mathrm{ex}}}{\mu_0 M_s}\,\nabla^2 \mathbf{m}
  + \mathbf{H}_{\mathrm{d}}[\mathbf{m}]
  + \frac{\mathbf{B}_{\mathrm{ext}}}{\mu_0}.
```

The stray/demagnetizing field $\mathbf{H}_{\mathrm{d}} = -\nabla\phi$ derives from the
magnetostatic scalar potential $\phi$ satisfying the open-boundary transmission problem on
$\mathbb{R}^3$:

```{math}
:label: eq-sp4-magnetostatics
-\nabla^2 \phi = -\nabla \cdot (M_s \mathbf{m}) \;\text{in } \Omega_{\mathrm{m}},
\qquad
-\nabla^2 \phi = 0 \;\text{in } \mathbb{R}^3 \setminus \overline{\Omega_{\mathrm{m}}},
\qquad
\llbracket \phi \rrbracket = 0,
\quad
\llbracket \partial_n \phi \rrbracket = M_s \mathbf{m}\cdot\mathbf{n} \;\text{on } \partial\Omega_{\mathrm{m}},
```

with decay $\phi(\mathbf{r}) = \mathcal{O}(\lVert\mathbf{r}\rVert^{-2})$ as
$\lVert\mathbf{r}\rVert \to \infty$. The characteristic magnetostatic exchange length that governs
domain-wall widths and spatial resolution requirements is:

```{math}
:label: eq-sp4-exchange-length
\ell_{\mathrm{ex}} = \sqrt{\frac{2 A_{\mathrm{ex}}}{\mu_0 M_s^2}}
= \sqrt{\frac{2 \times 13 \times 10^{-12}}{4\pi \times 10^{-7} \times (8.0 \times 10^5)^2}}
\approx 5.6858\;\mathrm{nm}.
```

### 1.2 Two-stage protocol and observables

SP4 proceeds in two sequential stages illustrated in {numref}`fig-sp4-geometry-and-protocol`:

1. **Stage 1 — Zero-field S-state relaxation ($\mathbf{B}_{\mathrm{ext}} = \mathbf{0}$):** Starting
   from a slightly canted uniform state $\mathbf{m}_0 = (1, 0.1, 0) / \sqrt{1.01}$ (which breaks
   $y \leftrightarrow -y$ symmetry deterministically so all solvers select the same S-state chirality
   rather than trapping in a metastable *flower* saddle), the system relaxes to static equilibrium
   ($\max\lVert \mathbf{m} \times \mathbf{B}_{\mathrm{eff}} \rVert_2 \le \tau_{\mathrm{tol}}$).
2. **Stage 2 — Dynamic reversal ($t \in [0, 1.0\;\mathrm{ns}]$):** At $t = 0$, a static uniform
   switching field is applied abruptly along one of two near-antiparallel directions:
   - **Field 1 (Case A, $\theta_1 = 170.08^\circ$):** $\mathbf{B}_1 = (-24.6, +4.3, 0)\;\mathrm{mT}$
     ($\lVert\mathbf{B}_1\rVert_2 = 24.973\;\mathrm{mT}$); reversal proceeds via relatively coherent
     S-state rotation coupled with symmetric end-domain buckling.
   - **Field 2 (Case B, $\theta_2 = 190.06^\circ$):** $\mathbf{B}_2 = (-35.5, -6.3, 0)\;\mathrm{mT}$
     ($\lVert\mathbf{B}_2\rVert_2 = 36.055\;\mathrm{mT}$); the negative $B_y$ opposes the initial
     S-state edge canting, triggering more strongly inhomogeneous domain-wall nucleation and higher
     sensitivity to edge magnetostatic accuracy.

The authoritative NIST observables are the volume-weighted average magnetization components
$\langle \mathbf{m} \rangle(t)$, the first zero-crossing time $t_0$ where
$\langle m_x \rangle(t_0) = 0$, the full time-domain trajectory envelope normalized to the
inter-code NIST reference spread $\sigma_{\mathrm{ref}, i}(t)$, and the 2D midplane spatial texture
at $t = t_0$:

```{math}
:label: eq-sp4-observables
\langle \mathbf{m} \rangle(t)
= \frac{1}{V} \int_{\Omega_{\mathrm{m}}} \mathbf{m}(\mathbf{r}, t)\,\mathrm{d}V,
\qquad
\mathrm{nRMS}_i
= \sqrt{\frac{1}{N_t}\sum_{k=1}^{N_t}
  \left(\frac{\langle m_i \rangle(t_k) - \mu_{\mathrm{ref}, i}(t_k)}{\sigma_{\mathrm{ref}, i}(t_k)}\right)^2}.
```

In FullMag FEM, $\langle \mathbf{m} \rangle(t)$ is computed using native lumped-volume
$M_s \times V_a$ quadrature weights (never unweighted nodal averages), matching the continuum
integral in {eq}`eq-sp4-observables` on graded unstructured meshes.

### 1.3 Material parameters, symbols, and SI units

| Symbol | Physical meaning | SP4 value | SI unit |
|---|---|---:|---|
| $L_x, L_y, d$ | Film length, width, and thickness | $500,\; 125,\; 3 \times 10^{-9}$ | $\mathrm{m}$ |
| $V$ | Magnetic strip volume ($L_x L_y d$) | $1.875 \times 10^{-22}$ | $\mathrm{m^3}$ |
| $M_s$ | Saturation magnetization (Permalloy) | $8.0 \times 10^5$ | $\mathrm{A\,m^{-1}}$ |
| $A_{\mathrm{ex}}$ | Symmetric exchange stiffness | $1.3 \times 10^{-11}$ | $\mathrm{J\,m^{-1}}$ |
| $K_u$ | Magnetocrystalline anisotropy constant | $0$ | $\mathrm{J\,m^{-3}}$ |
| $\alpha$ | Gilbert damping parameter (dynamics) | $0.02$ | $1$ |
| $\gamma_0 = \mu_0 \gamma$ | Reduced gyromagnetic ratio | $2.211 \times 10^5$ | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\mu_0$ | Vacuum magnetic permeability | $4\pi \times 10^{-7}$ | $\mathrm{T\,m\,A^{-1}}$ |
| $\ell_{\mathrm{ex}}$ | Magnetostatic exchange length | $5.6858 \times 10^{-9}$ | $\mathrm{m}$ |
| $\mathbf{m}(\mathbf{r}, t)$ | Reduced unit magnetization ($\lVert\mathbf{m}\rVert_2 = 1$) | — | $1$ |
| $\mathbf{H}_{\mathrm{eff}}, \mathbf{H}_{\mathrm{d}}$ | Effective and demagnetizing magnetic fields | — | $\mathrm{A\,m^{-1}}$ |
| $\mathbf{B}_1, \mathbf{B}_2$ | Switching fields (Field 1 / Field 2) | $(-24.6, 4.3, 0),\; (-35.5, -6.3, 0) \times 10^{-3}$ | $\mathrm{T}$ |
| $\phi(\mathbf{r})$ | Magnetostatic scalar potential ($\mathbf{H}_{\mathrm{d}} = -\nabla\phi$) | — | $\mathrm{A}$ |
| $E_{\mathrm{ex}}, E_{\mathrm{demag}}, E_{\mathrm{Zeeman}}, E_{\mathrm{total}}$ | Micromagnetic energy terms ($1\;\mathrm{aJ} = 10^{-18}\;\mathrm{J}$) | — | $\mathrm{J}$ |
| $\tau_{\mathrm{tol}}$ | Equilibrium stopping torque threshold ($\max\lVert\mathbf{m}\times\mathbf{B}_{\mathrm{eff}}\rVert_2$) | $10^{-5}\text{–}10^{-6}$ | $\mathrm{T}$ |

```{figure} /_static/diagrams/sp4-geometry-and-protocol.svg
:alt: Two-panel schematic of NIST µMAG Standard Problem 4 showing the 500 x 125 x 3 nm Permalloy nanostrip S-state, in-plane Field 1 and Field 2 switching vectors, two-stage protocol, and contrasting FDM Newell FFT versus FEM graded airbox P2 discretizations.
:name: fig-sp4-geometry-and-protocol
:figclass: fm-physics-figure
:width: 100%

**Benchmark geometry, two-stage NIST protocol, and contrasting FullMag GPU discretizations.**
(**a**) The $500 \times 125 \times 3\;\mathrm{nm}^3$ Permalloy nanostrip in its zero-field
equilibrium S-state ($\langle m_x \rangle \approx 0.967$, $\langle m_y \rangle \approx 0.126$),
in-plane Field 1 ($170.1^\circ$) and Field 2 ($190.1^\circ$) switching vectors, and the two-stage
relaxation-to-dynamics workflow. (**b**) Structural contrast between FullMag **FDM GPU**
(`cuda_fdm`, structured $200 \times 50 \times 1$ grid with exact Newell tensor and zero-padded
$2N$ `cuFFT` convolution, requiring no external air mesh) and **FEM GPU** (`fem_native_gpu`,
conforming `all_tet` magnetic mesh inside a geometrically graded open Robin airbox with quadratic
$P_2$ scalar potential solved via GPU `cuDSS` direct Cholesky).
```

---

## 2. Numerical Discretizations and Solver Realizations

Both FullMag backends lower the identical continuum model (`ProblemIR`) and physical constants, so
any residual discrepancy isolates purely spatial discretization, magnetostatic operator realization,
and time-integration choices. The table below summarizes every FullMag and external reference
configuration analyzed in Sections 3–6.

| Solver / Code | Spatial mesh / grid | Demagnetization operator | Precision & device | Relaxation stage | Dynamic integrator ($1.0\;\mathrm{ns}$) |
|---|---|---|---|---|---|
| **FullMag FDM GPU** (`cuda_fdm`) | $200 \times 50 \times 1$ cells ($2.5 \times 2.5 \times 3\;\mathrm{nm}$, $10\,000$ cells) | Exact 27-pt Newell tensor + $2N$ zero-padded Hermitian `cuFFT` | `FP64 Strict`, RTX 4080 SUPER | Overdamped LLG `RK23` ($\alpha_{\mathrm{rel}} = 1$, $\tau_{\mathrm{tol}} = 10^{-5}\;\mathrm{T}$) | Fixed-step `RK45` ($\Delta t = 0.2\;\mathrm{ps}$, $5\,000$ steps) |
| **FullMag FEM GPU `all_tet` $P_2$ (`coarse`)** | $h_{\max} = 3\;\mathrm{nm}$ (`138 301` tets, `26 170` nodes) + graded airbox $700 \times 250 \times 250\;\mathrm{nm}$ ($h_{\max,\mathrm{air}} = 20\;\mathrm{nm}$, $g = 1.7$) | Poisson–Robin $\phi \in P_2$ (`193 298` DOFs), GPU `cuDSS` direct Cholesky (`rtol = 1e-12`) | `FP64 Strict`, RTX 4080 SUPER | Direct `PG-BB` ($\tau_{\mathrm{tol}} = 10^{-6}\;\mathrm{T}$, `106` steps) | Adaptive `RK45` ($\Delta t_{\max} = 0.2\;\mathrm{ps}$, `max_err = 1e-7`, `25 664` steps) |
| **FullMag FEM GPU `all_tet` $P_2$ (`medium`, PR #690)** | $h_{\max} = 2\;\mathrm{nm}$ (`48 864` nodes) + `baseline` graded airbox | Poisson–Robin $\phi \in P_2$ (`360 450` DOFs, `1.29 GiB` VRAM), GPU `cuDSS` | `FP64 Strict`, RTX 4080 SUPER | Direct `PG-BB` (`76` steps) | Adaptive `RK45` (`38 401` steps) |
| **FullMag FEM GPU `mixed_p1` (diagnostic)** | $h_{\max} = 3\;\mathrm{nm}$, $1$ prism layer + pyramid/tet transition | Poisson–Robin $\phi \in P_1$ (`cuDSS` vs. `hypre_krylov` CG/AMG) | `FP64 Strict`, RTX 4080 SUPER | Direct `PG-BB` | Adaptive `RK45` (`5 701` / `5 732` steps) |
| **NIST OOMMF** (Donahue & Porter) | $500 \times 125 \times 3$ cells ($1 \times 1 \times 1\;\mathrm{nm}$, `stdprob4a/b.odt`) | Exact rectangular prism FFT convolution | `FP64` CPU (reference corpus) | Conjugate-gradient / damped relax | Runge–Kutta evolver |
| **NIST Albuquerque** (`SM` / `LM`) | $2\;\mathrm{nm}$ (`SM`) and $4\;\mathrm{nm}$ (`LM`) finite-difference meshes | FFT demagnetizing kernel | Reference corpus | Zero-field S-state | Fixed $\Delta t = 25\;\mathrm{fs}$ |
| **MuMax3 3.12** (reference) | $128 \times 32 \times 1$ cells ($3.90625 \times 3.90625 \times 3\;\mathrm{nm}$) | Quadrature-evaluated demag tensor | `FP32` GPU (reference) | `minimize()` | — |

### Key algorithmic notes

- **FEM quadratic $P_2$ scalar potential vs. $P_1$ magnetization:** FullMag represents the
  magnetization vector field $\mathbf{m}_h$ in continuous piecewise-linear $P_1(\Omega_{\mathrm{m}})$
  while solving the Poisson–Robin magnetostatic equation in quadratic $P_2(\Omega_{\mathrm{m}} \cup \Omega_{\mathrm{air}})$
  and projecting $-\nabla\phi_h$ back onto $P_1$ nodal degrees of freedom (`mumax3_sp4_v1` profile).
  Because the demagnetizing field is the gradient of $\phi$, $P_2$ yields piecewise-linear
  $\mathbf{H}_{\mathrm{d}}$ across every element rather than piecewise-constant jumps — critically
  improving flux closure across $3\;\mathrm{nm}$ pole faces without requiring sub-nanometer air
  tetrahedra.
- **Direct GPU Cholesky (`cuDSS`) vs. iterative `hypre` CG/AMG:** Since the Poisson–Robin stiffness
  matrix $\mathbf{K}$ depends solely on the fixed mesh geometry and never changes during LLG
  integration, FullMag factorizes $\mathbf{K} = \mathbf{L}\mathbf{L}^\top$ once on GPU via
  `cuDSS` and executes every RK stage RHS as a pure device-resident triangular back-substitution
  (`~8.8 ms` per `193 298`-DOF $P_2$ solve, zero host-device synchronization).
- **Explicit stability limit in FEM:** On an unstructured `3 nm` tetrahedral mesh, the shortest
  tetrahedral edges impose an explicit exchange CFL ceiling ($\Delta t_{\mathrm{stab}} \approx 20\;\mathrm{fs}$);
  FullMag's strict mode enforces this limit fail-closed rather than permitting unstable fixed
  $0.2\;\mathrm{ps}$ stepping, so adaptive `RK45` (`max_err = 1e-7`) automatically tracks the
  exchange stability envelope.

---

## 3. Equilibrium Zero-Field S-State Verification ($B = 0$)

### 3.1 Uniform-state magnetostatic energy check ($t = 0$)

Before relaxation begins, the uniform initial state $\mathbf{m}_0 = (1, 0.1, 0) / \sqrt{1.01}$
provides an exact magnetostatic oracle independent of exchange discretization or relaxation path
($E_{\mathrm{ex}}(0) = 0$):

- **FullMag FDM GPU (`200 × 50 × 1`, analytic Newell tensor):**
  $E_{\mathrm{demag}}(0) = 7.137771 \times 10^{-19}\;\mathrm{J}$ (matching the analytic Newell
  reference $7.137838 \times 10^{-19}\;\mathrm{J}$ to `0.0009%`).
- **FullMag FEM GPU (`3 nm` `all_tet` $P_2$, `baseline` airbox):**
  $E_{\mathrm{demag}}(0) = 6.967058 \times 10^{-19}\;\mathrm{J}$, a relative difference of
  **`−2.39%`** — comfortably inside the canonical `< 3%` thin-film FEM acceptance gate.

### 3.2 Relaxed zero-field S-state comparison

| Solver / Discretization | $\langle m_x \rangle$ | $\langle m_y \rangle$ | $E_{\mathrm{ex}}$ [$\mathrm{aJ}$] | $E_{\mathrm{demag}}$ [$\mathrm{aJ}$] | $E_{\mathrm{total}}$ [$\mathrm{aJ}$] | $\Delta E_{\mathrm{total}}$ vs. OOMMF | Midplane $r$ vs. OOMMF |
|---|---:|---:|---:|---:|---:|---:|---:|
| **NIST OOMMF** (`1 × 1 × 1 nm`) | `0.96658` | `0.12600` | `0.09117` | `0.53712` | `0.62830` | `0.00%` (ref.) | `1.00000` (ref.) |
| **MuMax3 3.12** (`3.91 nm`, ref. JSON) | `0.96697` | `0.12528` | — | — | `0.62613` | `−0.34%` | — |
| **FullMag FDM GPU** (`2.5 nm` Newell FFT) | `0.96675` | `0.12564` | `0.09034` | `0.53861` | `0.62895` | **`+0.10%`** | **`0.9999996`** |
| **FullMag FEM GPU `all_tet` $P_2$** (`3.0 nm`, `193k` DOF) | `0.96943` | `0.12061` | `0.08187` | `0.54120` | `0.62307` | **`−0.83%`** (`−0.93%` vs. FDM) | **`0.99987`** |
| **FullMag FEM GPU `all_tet` $P_2$** (`2.0 nm`, `360k` DOF) | — | — | `0.08265` | `0.54178` | `0.62443` | **`−0.62%`** (`−0.72%` vs. FDM) | **`0.999941`** |
| **FullMag FEM GPU `mixed_p1`** (`3.0 nm`, $P_1$ diag.) | — | — | — | — | `0.533–0.540` | `−14.6%` *(fails $P_2$ gate)* | — |

Three conclusions stand out immediately:

1. **Sub-percent FEM–FDM energy parity with $P_2$:** In the relaxed S-state, FullMag FEM GPU
   (`3 nm` $P_2$) agrees with FullMag FDM GPU to **`+0.48%`** on $E_{\mathrm{demag}}$ and
   **`−0.93%`** on $E_{\mathrm{total}}$ (`−0.49%` vs. MuMax3), while $E_{\mathrm{ex}}$ differs by
   `−9.37%` (within the `< 10%` thin-film tolerance; refining from `3 nm` to `2 nm` moves
   $E_{\mathrm{total}}$ monotonically by `+0.22%` toward FDM/OOMMF and raises midplane correlation
   from `0.99987` to `0.999941`).
2. **Exact CPU↔GPU parity:** On `coarse` (`3 nm` $P_2$), FullMag FEM CPU and FEM GPU `PG-BB`
   relaxation converge in the exact same `85` steps with relative $E_{\mathrm{total}}$ difference
   `1.24 × 10⁻⁹` (see {doc}`mumag-standard-problems` and {doc}`cpu-gpu-parity`).
3. **FDM GPU matches NIST OOMMF to `0.10%`:** FullMag FDM GPU (`2.5 nm`) reproduces NIST OOMMF
   (`1 nm`) to `0.00017` in $\langle m_x \rangle$, `0.00035` in $\langle m_y \rangle$, `0.10%` in
   total energy, and a midplane Pearson correlation of **`0.9999996`** (vector RMSE `0.00071`).

---

## 4. Field 1 (Case A) Reversal Dynamics and Energetics

Applying $\mathbf{B}_1 = (-24.6, +4.3, 0)\;\mathrm{mT}$ at $t = 0$ drives the strip through
complete longitudinal reversal ($\langle m_x \rangle: +0.967 \to -0.985$) followed by damped
gyromagnetic ringdown over $t \in [0.2, 1.0]\;\mathrm{ns}$. {numref}`fig-sp4-field1-trajectories-and-energies`
overlays FullMag FDM GPU, FullMag FEM GPU (`3 nm` $P_2$), NIST OOMMF (`1 nm`), and the shaded NIST
Albuquerque (`2 nm`–`4 nm`) reference band across the full $1.0\;\mathrm{ns}$ trajectory.

```{figure} /_static/diagrams/sp4-field1-trajectories-and-energies.svg
:alt: Four-panel quantitative plot of µMAG Standard Problem 4 Field 1 reversal from 0 to 1.0 ns comparing FullMag FDM GPU, FullMag FEM GPU P2, NIST OOMMF, and NIST Albuquerque across <mx>(t) with zero-crossing inset, <my>(t) and <mz>(t), micromagnetic energy decomposition, and pointwise residuals.
:name: fig-sp4-field1-trajectories-and-energies
:figclass: fm-physics-figure
:width: 100%

**µMAG Standard Problem #4 Field 1 ($\mathbf{B}_1 = (-24.6, +4.3, 0)\;\mathrm{mT}$) reversal dynamics and energetics (`0 → 1.0 ns`, `FP64 Strict`).**
(**a**) Longitudinal reversal $\langle m_x \rangle(t)$ with magnified inset over $t \in [135, 142]\;\mathrm{ps}$
showing FEM GPU `138.18 ps`, NIST OOMMF `138.42 ps`, and FDM GPU `138.50 ps`
($\Delta t_0(\mathrm{FEM}-\mathrm{FDM}) = -0.32\;\mathrm{ps}$) clustered tightly inside the shaded
NIST Albuquerque band (`137.97–139.90 ps`). (**b**) Transverse $\langle m_y \rangle(t)$ and
out-of-plane $\langle m_z \rangle(t)$ dynamics. (**c**) Time evolution of $E_{\mathrm{total}}$,
$E_{\mathrm{demag}}$, and $E_{\mathrm{ex}}$ in attojoules ($\mathrm{aJ} = 10^{-18}\;\mathrm{J}$).
(**d**) Pointwise magnetization residuals relative to NIST OOMMF plotted against the shaded
Albuquerque–OOMMF inter-code spread.
```

### Quantitative Field 1 comparison scorecard (`0 → 1.0 ns`)

| Metric | FullMag FDM GPU (`2.5 nm`) | FullMag FEM GPU `all_tet` $P_2$ (`3.0 nm`) | FullMag FEM GPU `all_tet` $P_2$ (`2.0 nm`) | NIST Reference / Gate |
|---|---:|---:|---:|---|
| Zero-crossing $t(\langle m_x \rangle = 0)$ [$\mathrm{ps}$] | **`138.50`** | **`138.18`** | **`138.10`** | OOMMF `138.42`; Albuq. `[137.97, 139.90]` (**PASS**) |
| Crossing offset vs. NIST OOMMF $\Delta t_0$ [$\mathrm{ps}$] | `+0.08` (`+0.06%`) | `−0.24` (`−0.17%`) | `−0.32` (`−0.23%`) | $\Delta t_0(\mathrm{FEM}_{3\mathrm{nm}} - \mathrm{FDM}) = -0.32\;\mathrm{ps}$ |
| Trajectory RMSE vs. OOMMF (`mx / my / mz`) | `0.0007 / 0.0024 / 0.0006` | `0.0142 / 0.0445 / 0.0103` | — | FEM `3 nm` vs. FDM: `0.0147 / 0.0467 / 0.0109` |
| Normalized NIST envelope RMS (`mx / my / mz`) | **`0.007 / 0.036 / 0.006`** | **`0.348 / 0.531 / 0.299`** | **`0.281 / 0.420 / 0.242`** | Gate $\le 1.000$ (**PASS** across all lanes) |
| Normalized NIST envelope P99 (`mx / my / mz`) | **`0.031 / 0.173 / 0.023`** | **`0.832 / 1.405 / 0.623`** | **`0.665 / 1.109 / 0.507`** | Gate $\le 3.000$ (**PASS** across all lanes) |
| Terminal state ($t = 1.0\;\mathrm{ns}$) $\langle m_x \rangle$ | `−0.98451` | `−0.98709` | — | OOMMF `−0.98485` ($\Delta = 0.0003 / -0.0022$) |
| Terminal energy ($t = 1.0\;\mathrm{ns}$) $E_{\mathrm{total}}$ [$\mathrm{aJ}$] | **`−2.71635`** | **`−2.69861`** | `0.009%` vs. `3 nm` | OOMMF `−2.71596` (`FDM: 0.014%`, `FEM: 0.65%`) |

### Physical interpretation of trajectory residuals

- **Exact early-time reversal physics:** Throughout the entire reversal window ($t \in [0, 0.45]\;\mathrm{ns}$),
  including the steep torque peak, domain-wall nucleation, zero-crossing at $138.4\;\mathrm{ps}$,
  and deep transverse trough $\langle m_y \rangle \approx -0.51$ at $t \approx 0.22\;\mathrm{ns}$,
  FullMag FDM GPU, FullMag FEM GPU $P_2$, and NIST OOMMF are virtually indistinguishable.
- **Late-time ringdown phase drift under mesh refinement:** In panel **(d)** of
  {numref}`fig-sp4-field1-trajectories-and-energies`, the `3 nm` coarse FEM residual $\Delta m_y$
  grows to $\pm 0.095$ during the high-frequency ringdown ($t > 0.5\;\mathrm{ns}$). This reflects a
  tiny $\sim 0.8\%$ shift in the post-switching spin-wave ringdown frequency (equivalent to
  $\sim 4\;\mathrm{ps}$ phase advance after 5 full oscillation cycles) originating from the `−0.9%`
  coarse-mesh exchange/demag stiffness offset — NOT an instability or amplitude error. Refining
  the FEM mesh from `3.0 nm` (`coarse`) to `2.0 nm` (`medium`) immediately reduces the maximum
  normalized envelope RMS by **`21%`** (`0.531 → 0.420`) and P99 by **`21%`** (`1.405 → 1.109`).

---

## 5. Midplane Spatial Magnetization Textures ($z = 0$)

Scalar averages $\langle \mathbf{m} \rangle(t)$ can in principle mask local spatial cancellations.
To verify true field-level equivalence, {numref}`fig-sp4-spatial-magnetization-maps` compares the
complete 2D midplane ($z = 0$) vector magnetization fields across all $500 \times 125\;\mathrm{nm}^2$
of the Permalloy strip at two canonical instants: the zero-field equilibrium **S-state** ($B = 0$)
and the **Field 1 zero-crossing** ($\langle m_x \rangle = 0$, $t \approx 138.4\;\mathrm{ps}$).
NIST OOMMF (`500 × 125 × 3` binary OVF2 snapshots `stdprob4-start.omf` and `stdprob4a-138ps.omf`)
and FullMag FEM GPU (`26 170` tetrahedral nodes, evaluated via piecewise-linear $P_1$ midplane
interpolation) are projected onto the common $200 \times 50$ Cartesian evaluation grid of FullMag
FDM GPU.

```{figure} /_static/images/validation/sp4-spatial-magnetization-maps.png
:alt: Nine-panel 300-DPI spatial magnetization comparison across the 500 x 125 nm Permalloy midplane showing S-state equilibrium my(x,y), Field 1 zero-crossing mx(x,y) for NIST OOMMF, FullMag FDM GPU, and FullMag FEM GPU P2, and pointwise vector difference heatmaps |m_A - m_B|.
:name: fig-sp4-spatial-magnetization-maps
:figclass: fm-physics-figure
:width: 100%

**Midplane ($z = 0$) 2D magnetization vector textures and pointwise error heatmaps across the $500 \times 125\;\mathrm{nm}^2$ Permalloy strip.**
**Top row (a–c):** Zero-field equilibrium S-state ($m_y$ colormap with in-plane vector glyphs)
showing symmetric $+y$ edge canting at both short ends ($x = \pm 250\;\mathrm{nm}$).
**Middle row (d–f):** Dynamic Field 1 switching snapshot at $\langle m_x \rangle = 0$
($m_x$ colormap with in-plane arrows) capturing the twin counter-propagating domain walls nucleated
from the strip ends. **Bottom row (g–i):** Pointwise vector norm difference
$\lVert \mathbf{m}_A - \mathbf{m}_B \rVert_2$ at the zero-crossing (color scale capped at `0.15`),
confirming localized sub-2% wall-position differences and global Pearson correlation $r \ge 0.99984$
across all solver pairs.
```

### Spatial field-to-field verification metrics (`200 × 50` midplane grid)

| Snapshot | Comparison pair | Pearson $r$ (all 3 comp.) | Vector RMSE $\sqrt{\langle\lVert\Delta\mathbf{m}\rVert_2^2\rangle}$ | Mean $\lVert\Delta\mathbf{m}\rVert_2$ | 95th-pct $\lVert\Delta\mathbf{m}\rVert_2$ | Component RMSE (`mx / my / mz`) |
|---|---|---:|---:|---:|---:|---|
| **S-state ($B = 0$)** | FDM GPU vs. NIST OOMMF | **`0.9999996`** | `0.00071` | `0.00042` | `0.00176` | `0.00040 / 0.00059 / <10⁻¹¹` |
| **S-state ($B = 0$)** | FEM GPU $P_2$ vs. NIST OOMMF | **`0.99987`** | `0.01275` | `0.00668` | `0.03246` | `0.00737 / 0.01040 / 0.00005` |
| **S-state ($B = 0$)** | FEM GPU $P_2$ vs. FDM GPU | **`0.99988`** | `0.01209` | `0.00626` | `0.03072` | `0.00700 / 0.00986 / 0.00005` |
| **Field 1 ($t = t_0$)** | FDM GPU vs. NIST OOMMF | **`0.99996`** | `0.00997` | `0.00852` | `0.01751` | `0.00841 / 0.00512 / 0.00156` |
| **Field 1 ($t = t_0$)** | FEM GPU $P_2$ vs. NIST OOMMF | **`0.99985`** | `0.01705` | `0.01576` | `0.02718` | `0.01223 / 0.01106 / 0.00435` |
| **Field 1 ($t = t_0$)** | FEM GPU $P_2$ vs. FDM GPU | **`0.99984`** | `0.01692` | `0.01450` | `0.03313` | `0.01383 / 0.00865 / 0.00450` |

Notice in panels **(g–i)** of {numref}`fig-sp4-spatial-magnetization-maps` that the pointwise
vector error vanishes almost identically inside both the central $+x$ core and the reversed $-x$
end domains, concentrating solely along the narrow $\sim 18\;\mathrm{nm}$ domain-wall transition
zones where a sub-picosecond snapshot offset ($\le 0.3\;\mathrm{ps}$) shifts the rapidly moving
wall front by $< 1\;\mathrm{nm}$ (less than half a finite-element edge!).

---

## 6. Field 2 (Case B), Thin-Film FEM Convergence, and GPU Performance

{numref}`fig-sp4-field2-and-fem-convergence` synthesizes three additional validation dimensions:
Field 2 (Case B) switching dynamics, systematic thin-film FEM discretization convergence from
$P_1$ to $P_2$, and measured RTX 4080 SUPER runtime scaling across algorithms.

```{figure} /_static/diagrams/sp4-field2-and-fem-convergence.svg
:alt: Four-panel validation synthesis showing (a) Field 2 longitudinal reversal <mx>(t) with zero-crossing inset, (b) Field 2 transverse <my>(t) and out-of-plane <mz>(t) traces, (c) thin-film FEM P1-to-P2 energy and crossing-time convergence relative to NIST OOMMF, and (d) log-scale RTX 4080 SUPER FP64 solver runtimes across relaxation and dynamic algorithms.
:name: fig-sp4-field2-and-fem-convergence
:figclass: fm-physics-figure
:width: 100%

**Field 2 reversal validation, thin-film FEM potential-order convergence, and RTX 4080 SUPER (`FP64 Strict`) performance scaling.**
(**a–b**) Field 2 ($\mathbf{B}_2 = (-35.5, -6.3, 0)\;\mathrm{mT}$) dynamics comparing FullMag FDM GPU
(`2.5 nm`) against NIST OOMMF (`1 nm`) and the NIST Albuquerque (`2 nm`–`4 nm`) envelope; inset
highlights FDM `136.85 ps`, OOMMF `136.68 ps`, and the recorded FEM `all_tet` $P_2$ (`3 nm`,
`baseline` airbox) crossing `136.10 ps`. (**c**) S-state total energy error $\Delta E_{\mathrm{total}}$
(bottom axis, red bars, green $\pm 3\%$ acceptance band) and Field 1 crossing shift $\Delta t_0$
(top axis, blue bars) demonstrating that upgrading FEM scalar potential order from $P_1$ to $P_2$
reduces energy error by $17\times$ (`−14.6% → −0.83% / −0.62%`) and timing error by $15\times$
(`−3.62 ps → −0.24 ps`). (**d**) Measured RTX 4080 SUPER (`FP64 Strict`) solver runtimes across
relaxation and `1.0 ns` dynamic pipelines.
```

### 6.1 Field 2 (Case B: $\mathbf{B}_2 = (-35.5, -6.3, 0)\;\mathrm{mT}$) verification

| Solver / Reference | Zero-crossing $t(\langle m_x \rangle = 0)$ [$\mathrm{ps}$] | Normalized NIST RMS (`mx / my / mz`) | Normalized NIST P99 (`mx / my / mz`) | Endpoint ($1.0\;\mathrm{ns}$) $\langle m_x \rangle$ / $E_{\mathrm{total}}$ | Status |
|---|---:|---|---|---:|---|
| **NIST OOMMF** (`1 nm`) | `136.68` | `0` (ref.) | `0` (ref.) | `−0.9662` / — | Authoritative ref. |
| **NIST Albuquerque** (`2 nm`–`4 nm`) | `136.22 – 138.24` | — | — | — | Reference envelope |
| **FullMag FDM GPU** (`2.5 nm`) | **`136.85`** (`+0.16 ps` vs. OOMMF) | **`0.047 / 0.014 / 0.013`** | **`0.281 / 0.064 / 0.080`** | `−0.9644` / `−3.7502 aJ` | **PASS** |
| **FullMag FEM GPU `all_tet` $P_2$** (`3.0 nm`, `baseline`) | `136.10` (`−0.125 ps` ahead of band) | `1.483 / 1.652 / 0.934` | `5.031 / 5.588 / 2.702` | Map corr. **`0.998315`** | **Spatial map PASS; timing open** |
| **FullMag FEM GPU `all_tet` $P_2$** (`2.0 nm`, `baseline`) | `136.02` (`−0.198 ps` ahead of band) | `1.261 / 1.370 / 0.796` (`−17%`) | `4.526 / 4.790 / 2.324` | — | **Envelope improved; expanded airbox open** |

FullMag **FDM GPU** passes **both Field 1 and Field 2** cleanly (`norm_rms <= 0.047`, more than
$20\times$ inside the NIST `1.0` threshold). On **FEM GPU**, Field 1 passes completely on both
`3 nm` and `2 nm` $P_2$ meshes, while Field 2 exhibits a small `0.13–0.20 ps` phase lead on the
compact `700 × 250 × 250 nm` `baseline` airbox; closing the full Field 2 timing gate with an
`expanded` $P_2$ airbox and `fine` (`1.5 nm`) mesh remains explicitly tracked as open on
{doc}`qualification-status`.

### 6.2 Diagnosing thin-film FEM vs. FDM discrepancies (practical guidance)

A recurring question in computational micromagnetics is why a first-attempt FEM simulation of a
thin film ($d \approx 3\text{–}5\;\mathrm{nm}$) can differ visibly from an FDM reference. Controlled
diagnostic runs on FullMag's GPU stack isolate two distinct mechanisms — neither indicating an error
in the underlying LLG physics:

1. **Scalar-potential order and near-field airbox resolution:** Across thin magnetic edges,
   $\mathbf{H}_{\mathrm{d}} = -\nabla\phi$ changes rapidly over distances comparable to $d$.
   - Using a **linear $P_1$ potential** (`mixed_p1`, piecewise-constant $\nabla\phi$ per element)
     causes a persistent `−14.6%` to `−19.4%` demagnetizing energy deficit, shifting SP4 Field 1
     switching `3.2–4.4 ps` early (`134.8 ps`).
   - Similarly, pairing a `5 nm` film (`300 × 300 × 5 nm` Permalloy) with an overly coarse outer
     airbox grading (`h_max,air = 80 nm`, `g = 1.4`) under-resolves dipole fringe fields and
     produces a `−16.2%` initial demag deficit (`3.881 aJ` vs. exact Aharoni `4.633 aJ`); refining
     the airbox mesh alone (`h_max,air = 25 nm`) cuts the error by `60%` (`−6.6%`), while switching
     to **quadratic $P_2$ potential** (`all_tet` $P_2$ with `h_max,air = 20 nm` or extruded
     `pure_prism_p2` `L = 2`) closes the gap to **`−0.93%`** (SP4) and **`−0.43%`** (`300×300×5 nm`,
     see {doc}`fem-fdm-comparison`).
2. **Symmetry-breaking bifurcations on perfectly symmetric initial states:** Starting a symmetric
   square film from exact $\mathbf{m}_0 = (1, 0, 0)$ preserves $y \leftrightarrow -y$ reflection
   symmetry to machine precision ($\sim 10^{-15}$) on a Cartesian FDM grid, trapping FDM at a
   metastable *flower* saddle point, whereas an unstructured tetrahedral FEM mesh introduces
   $\mathcal{O}(10^{-4})$ geometric asymmetry and naturally relaxes into the lower-energy *C-state*.
   Always include a small deterministic symmetry-breaking cant — exactly as NIST SP4 specifies via
   $\mathbf{m}_0 = (1, 0.1, 0)/\sqrt{1.01}$ — whenever comparing equilibrium states across
   structured and unstructured discretizations.

### 6.3 Computational performance on NVIDIA RTX 4080 SUPER (`FP64 Strict`)

| Workload (`FP64 Strict`, RTX 4080 SUPER) | Engine & linear/demag solver | Steps / DOFs | Solver time [$\mathrm{s}$] | Throughput / key insight |
|---|---|---:|---:|---|
| **Stage 1 — S-state relax** | **FEM GPU `all_tet` $P_2$ (`PG-BB`)** | `106` steps / `193 298` $P_2$ DOFs | **`23.2`** | **`2.37×` faster** than overdamped FDM `RK23` |
| **Stage 1 — S-state relax** | **FDM GPU (`llg_overdamped` `RK23`)** | `6 526` steps / `10 000` cells | `55.0` | `118.6` RK23 steps/s (`tolT = 1e-5 T`) |
| **Stage 2 — Field 1 (`1.0 ns`)** | **FDM GPU (`cuFFT` Newell, fixed `RK45`)** | `5 000` steps / `10 000` cells | **`37.5`** | `133.4` RK45 steps/s (`7.5 ms`/step, `99.3 s` total wall) |
| **Stage 2 — Field 1 (`1.0 ns`)** | **FEM GPU `mixed_p1` (`cuDSS` direct)** | `5 701` steps / $P_1$ | `111.0` | **`6.40×` faster** than `hypre_krylov` at `1.2e-14` energy parity |
| **Stage 2 — Field 1 (`1.0 ns`)** | **FEM GPU `mixed_p1` (`hypre_krylov`)** | `5 732` steps / $P_1$ | `710.0` | Iterative CG/AMG (`108 ms`/step vs. `6 ms`/step `cuDSS`) |
| **Stage 2 — Field 1 (`1.0 ns`)** | **FEM GPU `all_tet` $P_2$ (`3 nm`, `cuDSS`)** | `25 664` adaptive `RK45` / `193 298` DOFs | `1 351.9` | ~`154 000` $P_2$ back-solves (`~8.8 ms`/solve, `0.75 GiB` VRAM) |
| **Stage 2 — Field 1 (`1.0 ns`)** | **FEM GPU `all_tet` $P_2$ (`2 nm`, `cuDSS`)** | `38 401` adaptive `RK45` / `360 450` DOFs | `1 405.0` | `1.29 GiB` `cuDSS` VRAM (PR #690 verification receipt) |

---

## 7. Reproducible Stage-First FullMag Python Scripts

Both complete SP4 scripts below use FullMag's canonical stage-first Python API (`fm.study(...)`
and `study.stages.add_*`) and reproduce the exact Field 1 FDM GPU and FEM GPU $P_2$ runs presented
above.

::::{tab-set}

:::{tab-item} FDM GPU (200 × 50 × 1, Newell FFT)
```python
# %% [1] Study configuration — FullMag FDM GPU (FP64 Strict)
import math
import fullmag as fm

study = fm.study("mumag_sp4_fdm_gpu_field1")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.cell(2.5e-9, 2.5e-9, 3.0e-9)

# %% [2] Geometry, Permalloy material, and S-state seed magnetization
film = study.geometry(
    fm.Box(size=(500e-9, 125e-9, 3e-9), name="film"),
    name="film",
)
film.Ms = 8.0e5       # A/m
film.Aex = 1.3e-11    # J/m
film.alpha = 0.02
film.m = fm.init.UniformMagnetization(
    (1.0 / math.sqrt(1.01), 0.1 / math.sqrt(1.01), 0.0)
)

# %% [3] Physics and dynamic integrator
study.demag()
study.solver(integrator="rk45", fix_dt=2e-13, gamma=2.211e5)

quantities = [
    "step", "t", "dt", "mx", "my", "mz",
    "e_ex", "e_demag", "e_ext", "e_total", "max_torque_T",
]

# %% [4] Stage 1: zero-field S-state relaxation
study.stages.add_relax(
    stage_id="relax_s_state",
    algorithm="llg_overdamped",
    solver="rk23",
    dt_initial=1e-15,
    dt_min=1e-17,
    dt_max=5e-12,
    max_err=1e-7,
    relax_alpha=1.0,
    max_steps=100_000,
    tolT=1e-5,
).tableautosave(every_steps=100, quantities=quantities)

# %% [5] Stage 2: NIST SP4 Field 1 dynamic reversal (1.0 ns)
# Replace (-24.6e-3, 4.3e-3, 0.0) with (-35.5e-3, -6.3e-3, 0.0) for Field 2.
study.b_ext(-24.6e-3, 4.3e-3, 0.0)
study.tableautosave(1e-12, quantities=quantities)
study.stages.add_run(until=1.0e-9, stage_id="reversal_field1")
```
:::

:::{tab-item} FEM GPU (3 nm all_tet P2, cuDSS)
```python
# %% [1] Study configuration — FullMag FEM GPU P2 (FP64 Strict)
import math
import fullmag as fm

study = fm.study("mumag_sp4_fem_gpu_p2_field1")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")

# Enforce quadratic P2 scalar potential on all_tet (MuMax3/FDM parity profile)
study.runtime_metadata(
    "fem_demag_accuracy_contract",
    {
        "schema_version": "fullmag.fem.demag_accuracy.v1",
        "profile": "mumax3_sp4_v1",
        "required_potential_order": 2,
        "required_topology": "all_tet",
    },
)

# %% [2] Shared graded open airbox and Permalloy thin film
study.universe(
    mode="manual",
    size=(700e-9, 250e-9, 250e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(
    maximum_element_size=20e-9,
    maximum_element_growth_rate=1.7,
    grading="geometric",
)

film = study.geometry(
    fm.Box(size=(500e-9, 125e-9, 3e-9), name="film"),
    name="film",
)
film.Ms = 8.0e5       # A/m
film.Aex = 1.3e-11    # J/m
film.alpha = 0.02
film.m = fm.init.UniformMagnetization(
    (1.0 / math.sqrt(1.01), 0.1 / math.sqrt(1.01), 0.0)
)
film.mesh(
    maximum_element_size=3e-9,
    algorithm_2d=1,
    algorithm_3d=1,
    optimize="Netgen",
    optimize_iterations=1,
    order=1,
)

# %% [3] Open Robin Poisson demagnetization and adaptive RK45 integrator
study.demag(realization="poisson_robin")
study.fem_demag_solver(
    solver="CG",
    preconditioner="AMG",
    rtol=1e-12,
    max_iterations=500,
    gpu_strategy="auto",
)
study.solver(
    integrator="rk45",
    gamma=2.211e5,
    dt_initial=1e-15,
    dt_min=1e-17,
    dt_max=2e-13,
    max_err=1e-7,
)

quantities = [
    "step", "t", "dt", "mx", "my", "mz",
    "e_ex", "e_demag", "e_ext", "e_total", "max_torque_T",
]

# %% [4] Stage 1: Barzilai-Borwein projected-gradient S-state relaxation
study.stages.add_relax(
    stage_id="relax_s_state",
    algorithm="projected_gradient_bb",
    max_steps=10_000,
    tolT=1e-6,
).tableautosave(every_steps=10, quantities=quantities)

# %% [5] Stage 2: NIST SP4 Field 1 dynamic reversal (1.0 ns)
study.b_ext(-24.6e-3, 4.3e-3, 0.0)
study.tableautosave(1e-12, quantities=quantities)
study.stages.add_run(until=1.0e-9, stage_id="reversal_field1")
```
:::
::::

---

## 8. Provenance, Qualification Scope, and Source Index

### Explicit scope boundary

Under FullMag's fail-closed validation governance ({doc}`qualification-status`), the results
presented in this comparative study establish:

- **Executed & verified (`PASS`):** FullMag FDM GPU (`200 × 50 × 1`, `2.5 nm`) on S-state, Field 1
  (`1.0 ns`), and Field 2 (`1.0 ns`), and FullMag FEM GPU `all_tet` $P_2$ (`3.0 nm` and `2.0 nm`,
  `baseline` airbox) on S-state (including `coarse` CPU↔GPU parity `1.24e-9`) and Field 1 (`1.0 ns`
  envelope and midplane spatial textures) on RTX 4080 SUPER in `FP64 Strict` mode.
- **Explicitly still open:** Closing the full multi-resolution, multi-airbox `5.0 ns` qualifying
  matrix (`just verify-fem-standard-problem-4 --qualifying`), specifically `fine` ($1.5\;\mathrm{nm}$),
  `expanded` $P_2$ airbox for Field 2 phase-lead closure, `5.0 ns` equilibrium tails, and strict
  CPU↔GPU dynamic reversal parity.

### Repository source-code index

- **NIST SP4 immutable reference corpus & SHA-256 manifest:**
  [`tests/standard_problems/mumag/sp4/references/manifest.json`](https://github.com/MateuszZelent/fullmag/blob/daba0e03ff0e42f1074284e51b1a40a97cb3b38d/tests/standard_problems/mumag/sp4/references/manifest.json)
- **Reference corpus parsers & metric evaluators (`Trajectory`, `parse_oommf_odt`, `parse_ovf2_rectangular`, `reference_envelope_metrics`):**
  [`tests/standard_problems/mumag/sp4/common/references.py`](https://github.com/MateuszZelent/fullmag/blob/daba0e03ff0e42f1074284e51b1a40a97cb3b38d/tests/standard_problems/mumag/sp4/common/references.py),
  [`tests/standard_problems/mumag/sp4/common/metrics.py`](https://github.com/MateuszZelent/fullmag/blob/daba0e03ff0e42f1074284e51b1a40a97cb3b38d/tests/standard_problems/mumag/sp4/common/metrics.py)
- **Canonical SP4 contract & strict FEM study generator (`MUMAX3_DEMAG_ACCURACY_CONTRACT`, `build_study`):**
  [`tests/standard_problems/mumag/sp4/common/contract.py`](https://github.com/MateuszZelent/fullmag/blob/daba0e03ff0e42f1074284e51b1a40a97cb3b38d/tests/standard_problems/mumag/sp4/common/contract.py),
  [`tests/standard_problems/mumag/sp4/fem/problem.py`](https://github.com/MateuszZelent/fullmag/blob/daba0e03ff0e42f1074284e51b1a40a97cb3b38d/tests/standard_problems/mumag/sp4/fem/problem.py),
  [`tests/standard_problems/mumag/sp4/fem/mumax3_compatibility_reference.v1.json`](https://github.com/MateuszZelent/fullmag/blob/daba0e03ff0e42f1074284e51b1a40a97cb3b38d/tests/standard_problems/mumag/sp4/fem/mumax3_compatibility_reference.v1.json)
- **Related validation & performance pages:** {doc}`mumag-standard-problems`,
  {doc}`fem-fdm-comparison`, {doc}`cpu-gpu-parity`, {doc}`analytical-cases`, and
  {ref}`numerical-methods-performance-fem-gpu-demag`.

---

## 9. Bibliography

1. McMichael, R. D., Donahue, M. J., Porter, D. G., and Eicke, J., “Comparison of magnetostatic
   field calculation methods on two-dimensional square grids as applied to a micromagnetic standard
   problem,” *Journal of Applied Physics* **85**, 5816–5818 (1999),
   [doi:10.1063/1.369929](https://doi.org/10.1063/1.369929); and NIST µMAG Standard Problem #4
   specification and reference corpus (`stdprob4a/b`, OOMMF & Albuquerque submissions),
   [https://www.ctcms.nist.gov/~rdm/std4/spec4.html](https://www.ctcms.nist.gov/~rdm/std4/spec4.html).
2. Newell, A. J., Williams, W., and Dunlop, D. J., “A generalization of the demagnetizing tensor
   for nonuniform magnetization,” *Journal of Geophysical Research: Solid Earth* **98** (B6),
   9551–9555 (1993), [doi:10.1029/93JB00694](https://doi.org/10.1029/93JB00694).
3. Aharoni, A., “Demagnetizing factors for rectangular ferromagnetic prisms,” *Journal of Applied
   Physics* **83**, 3432–3434 (1998), [doi:10.1063/1.367113](https://doi.org/10.1063/1.367113).
4. Donahue, M. J., and Porter, D. G., *OOMMF User's Guide, Version 1.0*, Interagency Report
   NISTIR 6376, National Institute of Standards and Technology, Gaithersburg, MD (1999),
   [doi:10.6028/NIST.IR.6376](https://doi.org/10.6028/NIST.IR.6376).
5. Vansteenkiste, A., Leliaert, J., Dvornik, M., Helsen, M., Garcia-Sanchez, F., and Van
   Waeyenberge, B., “The design and verification of MuMax3,” *AIP Advances* **4**, 107133 (2014),
   [doi:10.1063/1.4899186](https://doi.org/10.1063/1.4899186).
6. Exl, L., Bance, S., Reichel, F., Schrefl, T., Peter Stimming, H., and Mauser, N. J.,
   “LaBonte's method revisited: An effective steepest descent method for micromagnetic energy
   minimization,” *Journal of Applied Physics* **115**, 17D118 (2014),
   [doi:10.1063/1.4862839](https://doi.org/10.1063/1.4862839).
7. Abert, C., “Micromagnetics and spintronics: models and numerical methods,” *European Physical
   Journal B* **92**, 120 (2019),
   [doi:10.1140/epjb/e2019-90599-6](https://doi.org/10.1140/epjb/e2019-90599-6).
