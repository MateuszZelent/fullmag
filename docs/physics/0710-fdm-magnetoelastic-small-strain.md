# FDM magnetoelastic small-strain

- Status: reference contract (v2.1 staggered Virieux + IMEX-$z$ HEVI + Barnett/EdH, Nanson shape rotation, and mixed $u$–$p$)
- Owners: fullmag-core
- Last updated: 2026-12-04
- Parent note: `docs/physics/0700-shared-magnetoelastic-semantics.md`
- Related specs: `docs/specs/problem-ir-magnetoelastic-v1.md`, `docs/specs/mechanical-bc-policy-v0.md`, `docs/specs/output-naming-policy-magnetoelastic-v1.md`

---

(fdm-mel-problem-statement)=
## 1. Problem statement

This note defines the finite-difference (FDM) spatial and temporal discretization of bidirectional
small-strain magnetoelasticity and elastodynamics on regular Cartesian grids across `FDM CPU` and
`FDM GPU`. Replacing the earlier V1 collocated draft (which suffers from 21 Nyquist checkerboard
zero modes and negative group velocities), the production FDM architecture uses a **staggered
Virieux grid** storing primary displacement and velocity variables $(\mathbf{u}, \mathbf{v})$ on
cell faces, coupled to cell-centered magnetization $\mathbf{m}$ through a strictly adjoint discrete
energy functional, an interface-only anisotropic stabilizer $\theta_c$, an L-stable viscoelastic
`BDF2` Schur ghost-cell closure on all 6 faces and 12 corner edges, a Kelvin–Mandel CFL bound, an
FSAL-preserving `Velocity-Verlet` + Hermite multirate integrator, and a vertically implicit viscous
`IMEX-z HEVI` (`PC2`) solver for thin films ($\Delta z \ll \Delta x, \Delta y$).

### Support and qualification matrix

| Solver | Device | Status | Scope and evidence summary |
|---|---|---|---|
| FDM | CPU | `implemented` | Mode 1 `prescribed_strain` (AoS + SoA), reference Rust `fdm_cpu_reference` Modes 2–3 engine (`crates/fullmag-engine/src/fdm/cpu/elastodynamics/`), and explicit ADR-0032 native CPU HPC `fdm_cpu_native_hpc` realization (`backends/fdm/cpu/elastodynamics/` + `crates/fullmag-runner/src/fdm/cpu/native_hpc.rs`: AVX-512F/DQ `64x8x8` brick-blocked Virieux stencils with runtime CPUID dispatch & portable fallback, OpenMP NUMA First-Touch + deterministic Kahan–Babuška tree reductions `< 1e-15` across thread counts, Intel oneMKL PARDISO `Fullmag::MklGnuThread` In-Core `mtype=2/13/-2` & NVMe OOC `iparm[59]=2` with multi-component 3-2-1 RBM pinning and live `/proc/self/maps` `libgomp.so`-only hygiene, and OpenMPI $(P_x \times P_y \times 1)$ column halo $g \in \{1, 2\}$ with 8-neighbor overlap parity `< 1e-13`). |
| FDM | GPU | `implemented` | Native CUDA `fdm_gpu_cuda` engine in `backends/fdm/gpu/cuda/elastodynamics/`: race-free 2-kernel 3.5D ping-pong FP64/FP32 Verlet (`verlet_3p5d_fp64.cu`, `verlet_3p5d_fp32.cu`), L-stable viscoelastic `BDF2` Schur ghost closure, adaptive `DP45`+Hermite+FSAL with CUDA graph rollback (`adaptive_graph.cu`) and `llg_checkpoint.cpp` persistence, 3-scalar batched `IMEX-z HEVI` (`PC2`) Thomas/cyclic-Thomas (`imex_z_thomas.cu`), matrix-free `ImplicitHht` PCG (`implicit_hht_gpu.cu`), `ADE-CFS-PML` / `SpongeAbl` / IDT / Thomsen / Philox FDT (`absorbers_drives_fdt.cu`), `cuDSS` SPD Cholesky (`elastic_cudss_solver.cu`), matrix-free `GeometricMG` and `SpectralZThomasPCG` (`geometric_mg_and_spectral_pcg.cu`), and single-layer/multilayer Danskin `PG-BB` (`single_layer_bb.cu`, `multilayer_bb.cu`) with zero step allocations (`step_device_allocation_count == 0`) and FP64 parity `< 1e-11` vs `fdm_cpu_reference`. |
| FEM | CPU | `not-applicable` | FEM small-strain magnetoelasticity is owned by `docs/physics/0720-fem-magnetoelastic-small-strain-mfem-gpu.md`. |
| FEM | GPU | `not-applicable` | FEM small-strain magnetoelasticity is owned by `docs/physics/0720-fem-magnetoelastic-small-strain-mfem-gpu.md`. |

---

(fdm-mel-governing-equations)=
## 2. Governing discrete equations

Shared continuum equations, Voigt index ordering `[11, 22, 33, 23, 13, 12]`, Bond crystal rotation,
and Melcher $\mathcal{O}(\omega^2)$ rotational coupling are owned by `0700-shared-magnetoelastic-semantics.md`.

### 2.1 Staggered Virieux layout, discrete adjointness, and interface-only stabilizer $\theta_c$

On an $N_x \times N_y \times N_z$ mechanical sub-box ($\Omega_{\text{mech}} = \Omega_{\text{FM}} \cup \Omega_{\text{NM}}$,
excluding $\Omega_{\text{air}}$ via 3-state `domain_mask` and Sub-Box embedding), variables reside on:

- **Cell centers $\mathcal{G}_c$:** $\mathbf{m}, \mathbf{H}_{\text{mel}}, \varepsilon_{xx}, \varepsilon_{yy}, \varepsilon_{zz}, \sigma^{\text{tot}}_{xx}, \sigma^{\text{tot}}_{yy}, \sigma^{\text{tot}}_{zz}$ and cell parameters.
- **Faces $\mathcal{G}_{fx}, \mathcal{G}_{fy}, \mathcal{G}_{fz}$:** $u_\alpha, v_\alpha, (\nabla_h \cdot \boldsymbol{\sigma}^{\text{tot}})_\alpha$, and arithmetic effective density $\rho^{\text{eff}}_\alpha$ (with SBP half-cell mass $M_{f,f} = \frac{1}{2}V_c \rho_{c_{\text{in}}}$ on outer free faces).
- **Edges $\mathcal{G}_{exy}, \mathcal{G}_{exz}, \mathcal{G}_{eyz}$:** collocated shear strain $\varepsilon_{ab}$ and lattice rotation $\omega_{ab}$, symmetric/antisymmetric shear stresses $\sigma_{(ab)}^{\text{tot}}, \sigma_{[ab]}^{\text{mel}}$, and harmonic shear moduli $C_{44,55,66}^{\text{eff}}$ (Moczo–Graves–Kristek).

Normal strains use forward differences $\varepsilon_{\alpha\alpha,c} = (D_\alpha^+ u_\alpha)_c$, while
interior edge shears and rotations use backward differences
$\varepsilon_{ab} = \frac{1}{2}(D_b^- u_a + D_a^- u_b)$ and
$\omega_{ab} = \frac{1}{2}(D_b^- u_a - D_a^- u_b)$.
3D Virieux strictly requires $N_\alpha^{\text{mech}} \ge 2$ on every non-periodic axis (eliminating
$N_x N_y + 3$ monolayer zero modes); monolayers with $N_z^{\text{mech}} = 1$ switch automatically to
the dedicated **`PLANE_STRESS_2D`** reduced membrane model enforcing the 3-equation traction-free
plane-stress closure $\sigma_{zz}^{\text{tot}} = \sigma_{yz}^{\text{tot}} = \sigma_{xz}^{\text{tot}} = 0$
via exact static Schur condensation of the out-of-plane engineering strains
$\mathbf{e}_b = (\varepsilon_{zz}, 2\varepsilon_{yz}, 2\varepsilon_{xz})^{\mathsf{T}}$ onto the
in-plane strains $\mathbf{e}_a = (\varepsilon_{xx}, \varepsilon_{yy}, 2\varepsilon_{xy})^{\mathsf{T}}$:
$\mathbf{e}_b = -\mathbf{C}_{bb}^{-1}(\mathbf{C}_{ba}\mathbf{e}_a + \mathbf{p}_b)$
with $\mathbf{p}_b=(p_{zz},p_{yz},p_{xz})^{\mathsf T}$ the sum of magnetic, imposed and drive eigenstresses
and condensed in-plane stiffness $\widetilde{\mathbf{C}}_{aa} = \mathbf{C}_{aa} - \mathbf{C}_{ab}\mathbf{C}_{bb}^{-1}\mathbf{C}_{ba}$
(which reduces in orthotropic/cubic symmetry where $\mathbf{C}_{ab}^{\text{shear}} = \mathbf{0}$ to
the scalar closure $\varepsilon_{zz}^* = -(C_{13}\varepsilon_{xx} + C_{23}\varepsilon_{yy} + \sigma_{zz}^{\text{mel}})/C_{33}$).

For dynamic Kelvin–Voigt response the out-of-plane equation and the residual
traction from instantaneous reconstruction, with $S=C_{bb}^{-1}C_{ba}$, are

```{math}
:label: eq-fdm-transient-plane-stress
\begin{aligned}
 C_{bb} e_b + \eta_{bb} \dot e_b &= -C_{ba}e_a-\eta_{ba}\dot e_a-p_b(t),\\
 r_b &= (\eta_{ba}-\eta_{bb}S)\dot e_a-\eta_{bb}C_{bb}^{-1}\dot p_b .
\end{aligned}
```

A time-domain membrane without an internal strain state therefore requires
$\eta_{ba}=\eta_{bb}S$ and $\eta_{bb}C_{bb}^{-1}\dot p_b=0$ on every variable
source direction of each material. Constant eigenstress contributes only to the
static recovery. Surface forces enter the in-plane balance; a Thomsen pulse produces
isotropic cell stress and can excite $p_{zz}$. The check uses each discretized pulse profile and sums signed co-timed pulses of identical shape per cell. Magnetostriction is tested in the
laboratory frame on the five independent variations of the unit-spin quadratic
tensor. Frozen moments supply constant eigenstress. Static relaxation and a
prescribed strain have no rate condition. A transient film that needs the omitted
state is rejected at setup. A 3D calculation with resolved thickness retains that
response. The 3D harmonic solver already requires a 3D layout.

For harmonic excitation the eliminated stiffness is the Schur complement of
$C+i\omega\eta$. For $C=\left(\begin{smallmatrix}2&1\\1&2\end{smallmatrix}\right)$ Pa,
$\eta=I$ Pa s and $\omega=1$ rad/s it equals $1.6+1.2i$ Pa. The static
projection gives $1.5+1.25i$ Pa and leaves traction $-0.5i$ Pa at unit in-plane strain.

Cell-center shear reconstruction $\overline{\varepsilon}_{ab,c} = (\mathcal{I}_{c \leftarrow e_{ab}} \varepsilon_{ab})_c$
and $\overline{\omega}_{ab,c} = (\mathcal{I}_{c \leftarrow e_{ab}} \omega_{ab})_c$ averages the 4
bounding edges, with boundary ghost shear derivatives $\boldsymbol{\gamma}_{\text{ghost}}$ eliminated
by stationarity $\partial E_{\text{pot},h} / \partial \boldsymbol{\gamma}_{\text{ghost}} = \mathbf{0}$
to form the reduced potential $\mathcal{U}_{\text{mech+mel},h}^{\text{elim}}(\mathbf{m}, \mathbf{u})$.
By Danskin's envelope theorem, exact discrete variational adjointness and power balance hold:

```{math}
:label: eq-fdm-virieux-adjoint
\begin{aligned}
\mathbf{H}_{\text{mel},c} &= -\frac{1}{\mu_0 M_{s,c} V_c}\frac{\partial \mathcal{U}_{\text{mech+mel},h}^{\text{elim}}}{\partial \mathbf{m}_c}, \qquad
f_{\text{tot},f} = -\frac{\partial \mathcal{U}_{\text{mech+mel},h}^{\text{elim}}}{\partial u_f}, \\
\sigma_{(ab), e_{ab}}^{\text{mel}} &= \frac{1}{4}\sum_{c \in \mathcal{C}(e_{ab}) \cap \Omega_{\text{FM}}} \sigma_{(ab),c}^{\text{mel}}, \qquad
\sigma_{[ab], e_{ab}}^{\text{mel}} = \frac{1}{4}\sum_{c \in \mathcal{C}(e_{ab}) \cap \Omega_{\text{FM}}} \left(1 + \delta_{\text{opp}}(c, e_{ab})\right)\sigma_{[ab],c}^{\text{mel}}, \\
-\sum_{c \in \Omega_{\text{FM}}} V_c \mu_0 M_{s,c}\,\mathbf{H}_{\text{mel},c}\cdot\dot{\mathbf{m}}_c &- \sum_{f \in \mathcal{G}_f^{\text{act}}} f_{\text{tot},f}\,\dot{u}_f = \frac{d \mathcal{U}_{\text{mech+mel},h}^{\text{elim}}(\mathbf{m}, \mathbf{u})}{dt}.
\end{aligned}
```

On interior/interface edges ($N_{\text{mech}}(e) = 4$), the denominator in $\mathcal{I}^*_{e \leftarrow c}$
is strictly $4$ (never $N_{\text{FM}}(e) = 2$), preserving transpose symmetry across $\Gamma_{\text{FM/NM}}$.
For rotated/anisotropic crystals ($\Delta\mathbf{C}^{\text{anis}}_c = \mathbf{C}'_c - \mathbf{C}^{\text{ortho}}_c \neq \mathbf{0}$),
the split Virieux elastic stress is
$\boldsymbol{\sigma}_h^{\text{el}} = \mathbf{C}^{\text{ortho,harm}}_{\text{native}}\boldsymbol{\varepsilon}_h + \mathcal{P}^*_{h \leftarrow c}(\theta_c \Delta\mathbf{C}^{\text{anis}}_c)\mathcal{P}_{c \leftarrow h}\boldsymbol{\varepsilon}_h$
with $\underline{C}_{aa,c}^{\text{harm}} := \min_{e \in \mathcal{E}_a(c)} C_{aa,e}^{\text{eff}}$ ($a \in \{4, 5, 6\}$):

- **Homogeneous cells and soft 1-cell layers** ($\forall a \in \{4,5,6\}:\; \underline{C}_{aa,c}^{\text{harm}} \ge C'_{aa,c} - \epsilon_{\text{tol}}$):
  **$\theta_c \equiv 1$ unconditionally** (no threshold clipping, leaving homogeneous constitutive
  laws intact even when $\lambda_{\min}(\mathbf{C}'_c) < 0.05$; coercivity follows from Jensen's
  inequality).
- **Heterogeneous interface cells** ($\exists a \in \{4,5,6\}:\; \underline{C}_{aa,c}^{\text{harm}} < C'_{aa,c} - \epsilon_{\text{tol}}$):
  $\theta_c \in (0, 1]$ is the largest scalar satisfying
  $\mathbf{C}_c^{\text{diag,harm}} + \theta_c \Delta\mathbf{C}_c^{\text{anis}} \succeq \mu_{\text{SPD},c}\mathbf{I}_6$
  with $\mu_{\text{SPD},c} = \min(\lambda_{\min}(\mathbf{C}'_c), \delta_{\text{SPD}}\lambda_{\min}(\mathbf{C}_c^{\text{diag,harm}}))$,
  $\delta_{\text{SPD}} = 0.05$, guaranteeing $\mathbf{K}_{\text{FDM}}^{\text{split}} \succeq 0$ for
  arbitrary stiffness contrast. When $\min_c \theta_c < 0.5$ and exact second-order interface
  anisotropy is requested, the planner recommends the 4-subgrid **`lebedev`** layout.

### 2.2 Viscoelastic L-stable `BDF2` Schur ghost closure (6 faces and 12 corner edges)

On a free or loaded boundary edge $e$ ($N_{\text{mech}}(e) = 2$, $V_e = \frac{1}{2}V_c$), full
viscoelastic tangential traction closure enforces
$2 C_{55,e}^{\text{eff}}\varepsilon_{xz,e} + 2 \eta_{55,e}^{\text{eff}}\dot{\varepsilon}_{xz,e} + \sigma_{(xz),e}^{\text{mel,in}} + \sigma_{[xz],e}^{\text{mel,in}} = t_{x,e}^{\text{ext}}$.
To avoid the undamped $(-1)^n$ oscillation of Crank–Nicolson at $\eta = 0$, the surface relaxation
ODE is discretized by the **L-stable `BDF2`** step (with a single **`BDF1`** startup step at
$n = 0$ or upon $\Delta t$ change):

$$
\varepsilon_{xz,e}^{n+1} = \frac{r_{xz,e}^{n+1} + \frac{\eta_{55,e}^{\text{eff}}}{\Delta t}(4\varepsilon_{xz,e}^n - \varepsilon_{xz,e}^{n-1})}{2 C_{55,e}^{\text{eff}} + \frac{3\eta_{55,e}^{\text{eff}}}{\Delta t}} \;\; (n \ge 1), \qquad
\varepsilon_{xz,e}^{1} = \frac{r_{xz,e}^{1} + \frac{2\eta_{55,e}^{\text{eff}}}{\Delta t}\varepsilon_{xz,e}^0}{2 C_{55,e}^{\text{eff}} + \frac{2\eta_{55,e}^{\text{eff}}}{\Delta t}} \;\; (\text{BDF1 startup}),
$$

where $r_{xz,e} = t_{x,e}^{\text{ext}} - \sigma_{(xz),e}^{\text{mel,in}} - \sigma_{[xz],e}^{\text{mel,in}}$.
For $\eta = 0$ this reduces identically to the static Schur formula $\varepsilon_{xz,e} = r_{xz,e}/(2 C_{55,e}^{\text{eff}})$
with zero $(-1)^n$ ringing. For rotated crystals ($\Delta\mathbf{C}^{\text{anis}} \neq \mathbf{0}$),
the coupled $3\times 3$ surface block (with Voigt–tensor scaling $\mathbf{D}_z = \operatorname{diag}(2, 2, 1)$)
or sparse boundary system $\widetilde{\mathbf{K}}_{gg}\boldsymbol{\gamma}^{n+1} = \tilde{\mathbf{r}}_g$
is iterated to an explicit a posteriori residual check
$\|\widetilde{\mathbf{K}}_{gg}\boldsymbol{\gamma}^{(r)} - \tilde{\mathbf{r}}_g\|_2 \le \varepsilon_{\text{ghost}}\|\tilde{\mathbf{r}}_g\|_2 + \text{atol}_g$.
On the 12 3D corner edges ($N_{\text{mech}}(e) = 1$, $V_e = \frac{1}{4}V_c$), no out-of-bounds indices
are accessed: $\varepsilon_{ab,e}^{\text{closure}}$ is closed from the single corner cell $c_0$ and
$\omega_{ab,e}^{\text{closure}}(\mathbf{u}) = \omega_{ab,e_{\text{opp}}(c_0)}(\mathbf{u})$ copies
the opposite interior edge (paired with the adjoint weight $1 + \delta_{\text{opp}}$). Normal
boundary faces use planar stress imaging with the asymmetric shear component
$\sigma_{zx,N_z}^{\text{tot,bdy}} = t_x^{\text{ext}} - 2\sigma_{[xz],N_z}^{\text{mel,in}}$, preserving
machine-precision stiffness symmetry and power balance.

### 2.3 Kelvin–Mandel CFL, `Velocity-Verlet` + Hermite multirate, and viscous `IMEX-z HEVI` (`PC2`)

Using the unnormalized Christoffel stiffness tensor $\Gamma_{ik,c}(\hat{\mathbf{n}}) := \sum_{j,l} C'_{ijkl,c} n_j n_l$ [$\mathrm{Pa}$],
maximum phase speed and diffusivity are strictly bounded via the orthonormal **Kelvin–Mandel basis**
$\mathbf{C}_{\text{KM},c} := \mathbf{S}_{\text{KM}}\mathbf{C}'_c\mathbf{S}_{\text{KM}}$ and
$\boldsymbol{\eta}_{\text{KM},c} := \mathbf{S}_{\text{KM}}\boldsymbol{\eta}'_{\text{KV},c}\mathbf{S}_{\text{KM}}$
with $\mathbf{S}_{\text{KM}} := \operatorname{diag}(1, 1, 1, \sqrt{2}, \sqrt{2}, \sqrt{2})$
(unlike the engineering Voigt matrix norm, which can underestimate $\lambda_{\max}(\boldsymbol{\Gamma}_c)$):

$$
v_{\max} = \max_c \max_{\|\hat{\mathbf{n}}\|_2 = 1} \sqrt{\frac{\lambda_{\max}(\boldsymbol{\Gamma}_c(\hat{\mathbf{n}}))}{\rho_c}} \le \max_c \sqrt{\frac{\|\mathbf{C}_{\text{KM},c}\|_2}{\rho_c}},
\qquad
\Delta t_{\text{explicit}} \le c_{\text{safety}}\,\Delta t_{\text{CFL}}^{\text{hyp}}\!\left(\sqrt{1 + \zeta_{\text{KV}}^2} - \zeta_{\text{KV}}\right),
$$

with $c_{\text{safety}} = 0.90$, $\Delta t_{\text{CFL}}^{\text{hyp}} = [v_{\max}(\Delta x^{-2} + \Delta y^{-2} + \Delta z^{-2})^{1/2}]^{-1}$,
$\Delta t_{\text{KV}}^{\text{parab}} = [2\nu_{\max}(\Delta x^{-2} + \Delta y^{-2} + \Delta z^{-2})]^{-1}$,
and $\zeta_{\text{KV}} = \Delta t_{\text{CFL}}^{\text{hyp}} / \Delta t_{\text{KV}}^{\text{parab}}$.

- **Symplectic `Velocity-Verlet` + `Stage-Synchronized Hermite Multirate` (FSAL-preserving):**
  Subcycles $(\mathbf{u}, \mathbf{v})$ across the RK tableau nodes $c_1 \dots c_6$, then runs a
  **mandatory cubic Hermite corrector** over $(\mathbf{m}^n, h_n\mathbf{K}_1^{(n)})$ and
  $(\mathbf{m}^{(6)}, h_n\mathbf{K}_6^{(n)})$ **before** evaluating the FSAL stage
  $\mathbf{K}_7^{(n)} = \mathbf{f}(\mathbf{m}_{n+1}, \mathbf{u}^{n+1,\text{corr}}, t_{n+1})$
  (`fsal_reused == 1`), controlling step acceptance via the coupled norm $\eta = \max(\eta_m, \eta_u)$.
  Global convergence is $\mathcal{O}(h_n^2 + \delta\tau^2)$ (order `2.0` at fixed $h_n/\delta\tau$),
  order `3.0` when $\delta\tau^2 \ll h_n^3$, and order `5.0` in the frozen-strain limit.
  During the linear stage predictor all substeps interpolate the same two RK samples.
  At fractional time $f$, the sample is $(1-f)\mathbf m_a+f\mathbf m_b$ normalized
  when its norm exceeds $10^{-30}$. For a uniform periodic cubic magnet with
  $\mathbf m_a=\hat{\mathbf x}$, $\mathbf m_b=\hat{\mathbf y}$ and zero initial
  displacement and velocity, the endpoint satisfies $\sigma_{yy}-\sigma_{xx}=B_1$
  after any number of substeps. The CUDA regression exercises two substeps and
  reads the force assembly's final stress before requesting a displacement snapshot.
- **Vertically implicit viscous `IMEX-z HEVI` ($\beta_z = 1/2$, `PC2`):**
  Splits $\mathbf{K}_{\text{FDM}} = \mathbf{K}_z^{\text{imp}} + \mathbf{K}_{\text{rem}}$ and
  $\mathbf{C}_{\text{KV}} = \mathbf{C}_{\text{KV},z}^{\text{imp}} + \mathbf{C}_{\text{KV,rem}}$
  using per-material diagonal stabilizers $\alpha_{z,c} \ge 1$ and adaptive viscous multiplier
  $\alpha_{\text{KV},z,c} \ge 2$ so every column decouples into **3 independent scalar tridiagonal
  Thomas systems** ($\mathbf{T}_z := \mathbf{M}_\rho + \frac{\Delta t}{2}\mathbf{C}_{\text{KV},z}^{\text{imp}} + \frac{\Delta t^2}{2}\mathbf{K}_z^{\text{imp}}$):

```{math}
:label: eq-fdm-imex-z-hevi
\begin{aligned}
\mathbf{C}_{z,c}^{\text{imp}} &= \alpha_{z,c}\operatorname{diag}(C'_{55,c}, C'_{44,c}, C'_{33,c}), \qquad
\boldsymbol{\eta}_{z,c}^{\text{imp}} = \alpha_{\text{KV},z,c}\operatorname{diag}(\eta'_{55,c}, \eta'_{44,c}, \eta'_{33,c}), \\
\alpha_{\text{KV},z,c} &:= \max\!\left(2,\; 2\lambda_{\max}\!\left((\boldsymbol{\eta}_{z,c}^{\text{diag}})^{-1}\boldsymbol{\eta}_{z,c}\right)\right), \\
\mathbf{T}_z\,\delta\mathbf{u}^{\text{pred}} &= \mathbf{b}_{\text{base}}^n - \Delta t\,\mathbf{C}_{\text{KV,rem}}(\mathbf{u}^n - \mathbf{u}^{n-1}), \qquad
\mathbf{T}_z\,\delta\mathbf{u}^{n+1} = \mathbf{b}_{\text{base}}^n - \frac{\Delta t}{2}\mathbf{C}_{\text{KV,rem}}\,\delta\mathbf{u}^{\text{pred}}, \\
\mathbf{u}^{n+1} &= \mathbf{u}^{n-1} + \delta\mathbf{u}^{n+1}, \qquad
\Delta t \le c_{\text{safety}}\,\Delta t_{\text{IMEX-}z}^{\text{hyp}}\!\left(\sqrt{1 + \zeta_{\text{KV},xy}^2} - \zeta_{\text{KV},xy}\right).
\end{aligned}
```

Here $\mathbf{b}_{\text{base}}^n := (2\mathbf{M}_\rho + \Delta t^2\mathbf{K}_z^{\text{imp}})(\mathbf{u}^n - \mathbf{u}^{n-1}) + \Delta t^2[\mathbf{f}^n - \mathbf{K}_{\text{FDM}}\mathbf{u}^n]$,
$\Delta t_{\text{KV},xy}^{\text{parab}} := [4\nu_{\max,xy}(\Delta x^{-2} + \Delta y^{-2})]^{-1}$,
and $v_{\text{IMEX}}$ maximizes $\sqrt{\rho_c^{-1}\lambda_{\max}^+(\boldsymbol{\Gamma}_c(\cos\varphi, \sin\varphi, \zeta) - 2\zeta^2\mathbf{C}_{z,c}^{\text{imp}})}$
over $\varphi \in [0, \pi)$ (explicitly including cardinal/diagonal angles $\{0, \pi/4, \pi/2, 3\pi/4\}$).
The 2-stage trapezoidal `PC2` step guarantees $\max|\xi| \le 1$ unconditionally as $\Delta z \to 0$
(eliminating the $|\xi| = 1.761$ vertical instability of fixed $\alpha_{\text{KV},z} = 2$), achieves
$\mathcal{O}(\Delta t^2)$ accuracy in the resolved viscous regime, and transitions cleanly to
unconditionally stable stiff $\mathcal{O}(\Delta t)$ convergence when $\Delta t\nu_{\text{KV}} s_z^2 \gg 1$.

---

#### Normal damping at a split mechanical face

A [linear-slip interface](https://www.math.purdue.edu/~santos/research/fracture_references/jasa_shoenberg_80.pdf)
transmits traction while permitting a displacement jump. For the normal component
Fullmag uses a spring in parallel with a viscous element. Its traction is
$K_N(u_+-u_-)+D_N(v_+-v_-)$. The spring belongs to the conservative force.
On an active, free internal face of area $A_f$ the two positive lumped masses
$m_-$ and $m_+$ carry distinct velocities. During the purely viscous part, equal
and opposite forces give $\dot w=-\lambda_N w$ for $w=v_+-v_-$.

```{math}
:label: eq-fdm-normal-slip
\begin{aligned}
 \lambda_N &= A_f D_N (1/m_- + 1/m_+),\qquad \tau=\Delta t/2,\\
 \Delta w &= -w\,\operatorname{expm1}(-\lambda_N \tau),\\
 v_-' &= v_- + \frac{m_+}{m_-+m_+}\Delta w,\qquad
 v_+' = v_+ - \frac{m_-}{m_-+m_+}\Delta w .
\end{aligned}
```

This update conserves the total normal momentum. Relative kinetic energy is
multiplied by $\exp(-2\lambda_N\tau)$. For $D_N=0$ the velocities are unchanged.
The form using `expm1` retains precision for weak damping. Strong damping
contracts the relative velocity without reversing it. The limit of the isolated
viscous update does not remove the bulk or interface spring CFL restriction.
Resolve the relaxation time $1/\lambda_N$ to measure fast transients.

In the v2.2 FDM Verlet path, apply the exact viscous update for $\tau$ before
the first mechanical half-kick and again after the second. Between them perform
the half-kick, full displacement drift and half-kick. Velocities at the start
of the drift therefore already include the first viscous update. This is a
[symmetric splitting](https://epubs.siam.org/doi/10.1137/0705041). For a smooth
elastic system with only normal interface damping the local time error is
$O(\Delta t^3)$. This order statement excludes nonsmooth drive corners,
viscous tangential slip and additional bulk damping. Tangential slip is a
separate auxiliary variable. Normal viscosity alone must leave the elastic
tangential equilibrium equations active.

#### Tangential slip and shear viscosity

In the small-strain, grid-aligned diagonal case, let $s$ be the tangential
jump at an edge, $h_f$ the grid spacing along the interface normal and
$\gamma_b$ the engineering shear strain across the edge before subtracting
the jump. The bulk shear strain is $\gamma_b-s/h_f$. With harmonic shear
modulus $\mu_e$ and Kelvin–Voigt viscosity $\eta_e$, equality of the bulk and
interface tractions gives the following local backward Euler update.

```{math}
:label: eq-fdm-tangential-slip
\begin{aligned}
 D_* &= D_T+\eta_e/h_f, & K_* &= K_T+\mu_e/h_f,\\
 \dot s^{n+1} &= \frac{\mu_e\gamma_b+\eta_e\dot\gamma_b-K_*s^n}
                       {D_*+\Delta t K_*}, &
 s^{n+1} &= s^n+\Delta t\,\dot s^{n+1}.
\end{aligned}
```

Here the strain comes from the updated displacement and the shear rate from
the drift velocity. For $D_*>0$ advance $s$ once after the drift. Re-evaluating
forces at the same time leaves that history intact. For $D_*=0$ the constraint
is algebraic. Solve it together with the ghost equations, keeping viscous jumps
in the force residual and projecting out only their corrections. An interface
with $D_T=0$ can still carry viscous history when $\eta_e>0$.
This scalar update does not give a second-order guarantee for mixed damping
or for finite strains.

For an acoustic surface traction with normal and tangential components, the
split-grid residual contains the tangential work on ghost edges. The subsequent
face load adds the normal component once. For a linear system driven about
rest, the sum of the three separate component responses must equal the response
to the vector load. Count each load once in quasistatic, Verlet and HHT assembly.

---

**Quasistatic relaxation under a fixed load.** The equilibrium displacement
$u^*(m)$ solves the mechanical problem with the same prescribed stress, body
forces and tractions for every magnetic trial. For conservative static loads,
compare the following reduced potential in joules during backtracking and
in the accepted-energy stopping window.

```{math}
:label: eq-fdm-loaded-relaxation
\begin{aligned}
 \Phi(m)&=E_{\mathrm{int}}(m,u^*)-W_{\mathrm{stat}}(u^*)+W_{\mathrm{charge}}(\phi^*),\\
 W_{\mathrm{stat}}(u)&=\sum_{c} V_c\,\mathbf{T}_c^{\mathsf T}\mathbf{e}_c(u)
             +\sum_{f}F_f\,u_f+\sum_{g}Q_g\,q_g.
\end{aligned}
```

Here $E_{\mathrm{int}}$ includes the magnetic, elastic and magnetoelastic
energies. With piezoelectricity replace the elastic term by the electric
enthalpy $H_{\mathrm{piezo}}=E_{\mathrm{el}}+E_{\mathrm{coup}}-E_{\mathrm{elec}}$,
where $E_{\mathrm{coup}}=-\int E_i e_{ij}\epsilon_j\,dV$ and
$E_{\mathrm{elec}}=\tfrac12\int E_i\kappa^S_{ij}E_j\,dV$. This is the
[stress-charge convention, Eq. 24](https://batra.me.vt.edu/content/dam/batra_me_vt_edu/publications/ieee2005%281079-1093%29.pdf#page=4).
For prescribed volume charge and floating-electrode charge add
$W_{\mathrm{charge}}=\sum_c \rho_{f,c} V_c \phi_c + \sum_b Q_b \phi_b$ to the potential
used for minimization, with the same positive source sign as the right
hand side of the discrete Gauss equation. This follows by varying
$H_{\mathrm{piezo}}$ with respect to the free potential degrees of freedom.
Prescribed voltages are held fixed and have no additional source term.
The charge work is zero for neutral floating electrodes with no volume
charge. Keep charge work separate from the reported enthalpy.

Check the resident trial subtotal against $E_{\mathrm{mel}}+H_{\mathrm{piezo}}$
with nonzero piezoelectric coupling and a prescribed voltage. In a charged
case compare the additional potential against the sum over the actual
electric degrees of freedom. The FDM finite-strain and slip-interface
kernels do not solve the coupled Gauss equation. Reject simultaneous
quasistatic piezoelectricity and those kernels before solving, on all
three FDM paths.

`E_total` keeps its energy-balance convention. It excludes the
work of the static mechanical loading. The stress vector contains tensor
shears in Pa, and the work-conjugate strain vector contains doubled shears
in the order `xx, yy, zz, yz, xz, xy`. A prescribed stress enters the residual
with a minus sign. Contract that signed stress directly with the strain when
adding the load potential. Use the full recovered strain for plane stress. For Green–Lagrange
kinematics use the reference volume, second Piola–Kirchhoff stress and
Green–Lagrange strain. A
static force in N acts on a free displacement degree of freedom in m. Count
body and normal loads at the faces and tangential tractions through the
same edge areas and neighboring degrees of freedom as in the force
operator. The face force on a split coordinate and the force on its
partner are conjugate to the two displacements separately. If a force
is distributed equally, it acts on their arithmetic mean.

In the four-grid Lebedev discretization on the reference CPU, evaluate
stress work on the same stress nodes as the internal energy. Use each
node's volume, the recovered strain after free-surface elimination and
the mean signed drive stress of its incident cells. A uniform prescribed
stress is subtracted at each node. Contract the assembled body forces
with the free displacements on all four grids. Check the derivative of
the resulting potential against the nodal force in a perturbed state.

For an interior face on a Schoenberg interface, let $f$ be the normal
component of the body force density in N/m³. The two half cells have
volume $V_c/2$ each. Assemble $f V_c/2$ on **each** displacement and
use $-f V_c (u^- + u^+)/2$ in the potential. The reference topology
stores the two half forces separately. Pass their sum across the native
interface because the native grid splits the original face again. The
boundary quadrature on an exterior face already uses its half volume
and has no second displacement.

Check this partition with two equally dense layers under uniform
acceleration, periodic in the interface plane and free at both ends.
With zero initial velocity and zero displacement, every cell must
follow $u(t)=f t^2/(2\rho)$. The jump and hence the spring force
remain zero for any positive interface stiffness. With
$\rho=2700$ kg/m³, $|f|=2.7\times 10^{16}$ N/m³ and a step of
$10^{-13}$ s, both cells next to the interface move 50 fm after one
step. Check both signs and a load with tangential components using
`magnetoelastic_uniform_loads.py --split-body` on CPU, native HPC and CUDA.

The last sum keeps the work on eliminated boundary coordinates. The
dimensionless shear coordinate $q_g$ has a work coefficient $Q_g$ in J.
In the linear closure the coordinate is the tensor shear. Write
$\gamma_1=\partial_q u_p$ and $\gamma_2=\partial_p u_q$. At a single
free q wall the physical gradient is $\gamma_1=2q_g-\gamma_2$,
where $\gamma_2$ is the known tangential derivative. The signed
traction $s_q t_p$ therefore contributes
$-V_e s_q t_p(2q_g-\gamma_2)$ to the potential in addition to
$-A_q t_p u_{p,\mathrm{in}}$, with $A_q=2V_e/h_q$. Keep the known
derivative in this expression. Its variation supplies the traction
term in the force on $u_q$ even when $q_g$ is fixed. Exchange p and q
at a free p wall. A check with nonzero known gradient distinguishes
this work from the partial derivative with respect to the ghost
coordinate alone. On the equilibrated wall $\sigma_{pq}=s_q t_p$.
The derivative of the internal energy at fixed tensor shear with respect
to $\gamma_2$ is $V_e(\sigma_{qp}-\sigma_{pq})$. Adding the derivative
of the load term gives $V_e\sigma_{qp}$. The usual face scatter already
contains this last quantity, so a separate traction scatter to the same
two faces would count it twice. At a corner with two free sides, multiply the sum
of the signed tractions by the edge volume.
In the formulation with an explicit boundary displacement gradient,
the coefficient is the edge volume times the signed traction on each
loaded side. For the shared corner coordinate add both contributions.
These factors follow from differentiating with respect to the same
coordinate as in the boundary residual. When an acoustic source is
present in a quasistatic solve, evaluate it at the fixed study time.
Use the same signed cell stresses, normal forces and tangential
tractions as in that solve. Do not integrate drive power over the
fictitious minimization steps or include dissipative stresses.

A separate check uses a linear elastic solid with no magnetic eigenstress
and homogeneous displacement constraints. At equilibrium $K u=f$, so
the applied work is $f^T u=2U_{\mathrm{el}}$. Use this equality for a
clamped body with a body force and for a free cube with balanced normal
and shear tractions. For an isotropic cube of volume $V$ and shear modulus
$\mu$, choose $T_{xx}=-T_{yy}=\sigma$ and $T_{xy}=T_{yx}=\tau$.
The strain energy must be $V(\sigma^2+\tau^2)/(2\mu)$ whether the stress
is uniform in the volume or applied through the corresponding tractions
on the four lateral walls. Include the acoustic traction at fixed phase.

The [minimum potential energy formulation](https://docs.fenicsproject.org/dolfinx/main/cpp/demos/demo_hyperelasticity.html)
uses stored energy less the applied work. The derivative of the loaded
functional with respect to displacement vanishes at equilibrium. Thus the
magnetic derivative uses the field at the equilibrated strain, without a
second explicit magnetic field from the same load. A change of internal
energy alone can have the opposite sign to the change of potential.

For the 40 nm cubic specimen of the signed-load test, set the initial
magnetization to $(0.8,0.6,0)$ and rotate it in the xy plane. Set the
applied stress to $\mathrm{diag}(a,-a/2,-a/2)$. At $a=-1.613$ MPa the
azimuthal derivatives per volume are $+18.228672$ for internal energy
and $-51.452928$ for the loaded potential, in J/m³ per radian. Reversing
the load gives $+87.910272$ for the latter. Verify both derivatives, the
initial torque and an actual accepted step in the direction of decreasing
potential. The axial equilibrium probe alone cannot exercise a line search.
Also use $(0.96,0.28,0)$ with negative stress. The larger initial step
selected by the CPU method then raises the internal energy and lowers
the potential. This distinguishes the two acceptance tests on the CPU.

### 2.4 Quasistatic rotational curvature on rigid motions

Let $Q_s$ contain the orthonormal, boundary-compatible translations and rotations of
component $s$. Let $S(m)$ and $S_0$ denote the discrete stiffnesses after homogeneous
ghost elimination with and without lattice rotation. On this geometric nullspace
$S_0 Q_s=0$ in exact arithmetic. Classify the eigenvalues of
$G_s=Q_s^T [S(m)-S_0]Q_s$ in N/m. Subtract the stiffness actions before
projecting so that floating-point elastic strain in a sampled rigid motion does
not set the scale of magnetic curvature. Use the same present spin, magnetic
intersection weights and anisotropy as the production stiffness. Scale each
component separately using the computed stiffness actions on its normalized
modes. Only the numerical kernel enters the Fredholm test. A positive eigenvalue
gives a physical restoring torque and negative rigid curvature excludes static
equilibrium. For a cube with $C_{11}=200$ GPa and $K_{u1}=1$ J/m$^3$, a
uniaxial easy-axis spin leaves four rigid modes and a hard-axis spin gives a
negative mode. At $K_{u1}=0$ all six modes remain.

### 2.5 v2.1 Barnett/EdH, Nanson shape rotation, and staggered mixed $u$–$p$ ($\nu_{\text{eff}} \ge 0.499$)

- **Barnett / Einstein–de Haas on staggered Virieux (`include_barnett_gyromagnetic = true`):**
  The cell-center lattice angular velocity $\boldsymbol{\Omega}_c := \mathcal{I}_{c \leftarrow e}(\frac{1}{2}\nabla_h \times \mathbf{v})$
  uses the exact discrete adjoint of the edge-to-cell shear/rotation average $\mathcal{I}^*_{e \leftarrow c}$
  (and vanishes identically in quasistatics). The direct Barnett torque
  $\boldsymbol{\tau}_{\text{Barnett}}(\mathbf{m}_c, \boldsymbol{\Omega}_c)$ (`0700` §2.5) is injected
  directly into the magnetic RK stage RHS (vanishing identically at $\alpha = 0$), while the
  reciprocal antisymmetric dissipative stress $\boldsymbol{\sigma}^{\text{EdH,diss}}_c$ is
  accumulated into `edge_sigma_rot` and the viscoelastic `BDF2` Schur ghost-cell closure. Explicit
  `Velocity-Verlet` and `IMEX-z` CFL bounds augment the Kelvin–Mandel parabolic diffusivity
  $\nu_{\max}$ with the rotational Gilbert kinematic viscosity
  $\nu_{\text{Barnett},c} := \frac{\alpha\mu_0 M_{s,c}}{4\rho_c\gamma_0}$ [$\mathrm{m^2\,s^{-1}}$].
- **Nanson shape rotation on staggered Virieux (`include_shape_rotation = true`):**
  The linearized surface tilt $\mathbf{s}_c = -\mathbf{P}_\perp(\overline{\mathbf{G}}_c^{\mathsf{T}}\hat{\mathbf{n}}_0)$
  (`0700` §2.6) is evaluated directly from the existing cell-averaged displacement gradient
  $\overline{\mathbf{G}}_c = \overline{\boldsymbol{\varepsilon}}_c + \overline{\boldsymbol{\omega}}_c$
  with zero additional field buffers. The asymmetric stress $\sigma^{\text{shape}}_{ij} = -n_{0,i}p^{\text{shape}}_j$
  decomposes into its symmetric part (normal cells + edge symmetric stress) and antisymmetric part
  (`edge_sigma_rot`), sharing the variational Schur ghost closure. Because `PlaneStress2D` ($N_z = 1$)
  eliminates out-of-plane displacement gradients, `include_shape_rotation = true` requires a 3D
  Virieux grid with mechanical thickness $\ge 2$ and fails closed on `PlaneStress2D`
  (`shape_rotation_requires_3d_virieux_thickness_ge_2`).
- **Staggered mixed $u$–$p$ formulation for near-incompressible solids ($\nu_{\text{eff}} \ge 0.499$):**
  When any active 3D mechanical material has $\nu_{\text{eff}} \ge 0.499$ (`layout != PlaneStress2D`),
  the planner activates `use_mixed_up_incompressible = true`, splitting each cell stiffness into a
  well-conditioned reduced tensor plus an exact isotropic bulk part,
  $\mathbf{C}_c = \mathbf{C}_{\text{red},c} + \lambda_{\text{split},c}\mathbf{m}_{\text{tr}}\mathbf{m}_{\text{tr}}^{\mathsf{T}}$
  with $\mathbf{m}_{\text{tr}} := (1, 1, 1, 0, 0, 0)^{\mathsf{T}}$ and
  $\lambda_{\text{split},c} = \max(0, K_{\text{eff},c} - \frac{2}{3}\mu_{\text{eff},c}) > 0$
  so $\mathbf{C}_{\text{red},c}$ remains strictly positive definite ($\kappa(\mathbf{C}_{\text{red}}) = \mathcal{O}(1)$).
  Introducing cell-centered pressure $p_c = -\lambda_{\text{split},c}\operatorname{tr}(\boldsymbol{\varepsilon}_c)$
  on $\mathcal{G}_c$ (naturally inf–sup stable with face-staggered displacements $\mathbf{u}_f$ via
  $\mathbf{B}_{c,f} = -V_c(D_\alpha^+)_{c,f}$) and diagonal congruence scaling
  $\alpha_p := \mu_{\text{ref}} / h_{\text{ref}}$ [$\mathrm{Pa\,m^{-1}}$] yields the scale-balanced
  symmetric indefinite saddle-point system:

```{math}
:label: eq-fdm-mixed-up-saddle
\begin{aligned}
\begin{pmatrix}
\mathbf{A}_{uu}^{\text{red}} & \alpha_p \mathbf{B}^{\mathsf{T}} \\
\alpha_p \mathbf{B} & -\alpha_p^2 \mathbf{C}_{pp}
\end{pmatrix}
\begin{pmatrix}
\mathbf{u} \\ \hat{\mathbf{p}}
\end{pmatrix}
&=
\begin{pmatrix}
\mathbf{f}_u \\ \mathbf{0}
\end{pmatrix}, \qquad
\mathbf{p} = \alpha_p \hat{\mathbf{p}}, \qquad
(\mathbf{C}_{pp})_{cc} = \frac{V_c}{\lambda_{\text{split},c}}, \\
\boldsymbol{\sigma}_{V,c}^{\text{el}} &= \mathbf{C}_{\text{red},c}\boldsymbol{\varepsilon}_{V,c} - p_c\mathbf{m}_{\text{tr}}, \qquad
e_{\text{el},c} = \frac{1}{2}\boldsymbol{\varepsilon}_{V,c}^{\mathsf{T}}\mathbf{C}_{\text{red},c}\boldsymbol{\varepsilon}_{V,c} + \frac{p_c^2}{2\lambda_{\text{split},c}}.
\end{aligned}
```

  Quasistatic mixed $u$–$p$ solves dispatch to `oneMKL PARDISO` (`mtype = -2`, symmetric indefinite)
  on `fdm_cpu_native_hpc`, `cuDSS` (`CUDSS_MTYPE_SYMMETRIC`, `CUDSS_PIVOT_EPSILON_ALG_SCALED`, 2-step
  iterative refinement) on `fdm_gpu_cuda`, and Augmented-Lagrangian Uzawa ($\gamma_{\text{AL}} = 10\mu_{\text{ref}}$)
  on `fdm_cpu_reference`. Displacement RBM pinning acts strictly on displacement DOFs (never on pressure
  DOFs). Requesting `GeometricMG` on $\nu_{\text{eff}} \ge 0.499$ fails closed with
  `fdm_gmg_unsupported_for_incompressible_nu_ge_0_499`.

(fdm-mel-symbols-and-si-units)=
## 3. Symbols and SI units

| Token | Meaning | SI unit |
|---|---|---|
| $t_n$ | time of the last accepted state | $\mathrm{s}$ |
| $T$ | requested stage end on the same clock | $\mathrm{s}$ |
| $h_n$ | positive proposed macro step before clipping | $\mathrm{s}$ |
| $d_n$ | duration supplied to the trial integrator | $\mathrm{s}$ |
| $b_n$ | maximum endpoint rounding allowance | $\mathrm{s}$ |
| $p$ | positive periodic observation interval | $\mathrm{s}$ |
| $\varepsilon_{64}$ | binary64 distance from one to the next greater number | $1$ |
| $e_a,e_b$ | retained and eliminated engineering strains | $1$ |
| $p_b$ | transverse eigenstress supplied by each cell source | $\mathrm{Pa}$ |
| $\eta$ | laboratory-frame Kelvin–Voigt viscosity tensor | $\mathrm{Pa\,s}$ |
| $\mathbf{u}_f$ | face-staggered mechanical displacement | $\mathrm{m}$ |
| $\mathbf{v}_f$ | face-staggered mechanical velocity | $\mathrm{m\,s^{-1}}$ |
| $\mathbf{m}_c$ | cell-centered reduced magnetization | $1$ |
| $\mathbf{H}_{\text{mel},c}$ | cell-centered magnetoelastic effective field | $\mathrm{A\,m^{-1}}$ |
| $\mathcal{U}_{\text{mech+mel},h}^{\text{elim}}$ | Schur-eliminated discrete mechanical and coupling potential | $\mathrm{J}$ |
| $\theta_c$ | interface-only anisotropic stiffness stabilizer | $1$ |
| $\mathbf{C}_{\text{KM},c}$ | Kelvin–Mandel orthonormal stiffness matrix | $\mathrm{Pa}$ |
| $\boldsymbol{\eta}_{\text{KM},c}$ | Kelvin–Mandel orthonormal viscosity matrix | $\mathrm{Pa\,s}$ |
| $\alpha_{z,c}$ | IMEX-$z$ vertical elastic stabilization factor | $1$ |
| $\alpha_{\text{KV},z,c}$ | IMEX-$z$ adaptive vertical viscous stabilization factor | $1$ |
| $\mathbf{T}_z$ | column scalar tridiagonal Thomas operator | $\mathrm{kg}$ |
| $\Delta t_{\text{IMEX-}z}^{\text{hyp}}$ | horizontal hyperbolic CFL limit for IMEX-$z$ | $\mathrm{s}$ |
| $\Phi$ | Reduced potential for a trial at fixed external loads | $\mathrm{J}$ |
| $W_{\mathrm{stat}}$ | Work of prescribed stress and static forces | $\mathrm{J}$ |
| $W_{\mathrm{charge}}$ | Prescribed charge times equilibrium electric potential | $\mathrm{J}$ |
| $\mathbf{T}_c$ | Prescribed tensor stress in Voigt order | $\mathrm{Pa}$ |
| $\mathbf{e}_c$ | Work-conjugate strain with engineering shears | $1$ |
| $q_g$ | Eliminated boundary shear or displacement gradient | $1$ |
| $Q_g$ | Static load conjugate to the boundary coordinate | $\mathrm{J}$ |
| $F_f$ | Static force conjugate to a free displacement degree of freedom | $\mathrm{N}$ |
| $V_c$ | FDM cell volume $\Delta x \Delta y \Delta z$ | $\mathrm{m^3}$ |
| $c_{\text{safety}}$ | CFL safety factor | $1$ |
| $\boldsymbol{\Omega}_c$ | cell-averaged lattice angular velocity $\mathcal{I}_{c\leftarrow e}(\frac{1}{2}\nabla_h\times\mathbf{v})$ | $\mathrm{rad\,s^{-1}}$ |
| $\nu_{\text{Barnett},c}$ | rotational Gilbert kinematic viscosity $\frac{\alpha\mu_0 M_{s,c}}{4\rho_c\gamma_0}$ | $\mathrm{m^2\,s^{-1}}$ |
| $\lambda_{\text{split},c}$ | volumetric bulk split modulus extracted into mixed pressure | $\mathrm{Pa}$ |
| $\alpha_p$ | diagonal congruence pressure scaling factor $\mu_{\text{ref}}/h_{\text{ref}}$ | $\mathrm{Pa\,m^{-1}}$ |
| $\mathbf{C}_{pp}$ | diagonal pressure compliance matrix $V_c / \lambda_{\text{split},c}$ | $\mathrm{m^3\,Pa^{-1}}$ |
| $K_N$ | normal interface stiffness per unit area | $\mathrm{Pa\,m^{-1}}$ |
| $D_N$ | passive normal interface viscosity per unit area | $\mathrm{Pa\,s\,m^{-1}}$ |
| $A_f$ | area of a split mechanical face | $\mathrm{m^2}$ |
| $m_-,m_+$ | lumped masses on the two sides of the face | $\mathrm{kg}$ |
| $w$ | normal velocity on the positive side minus that on the negative side | $\mathrm{m\,s^{-1}}$ |
| $\lambda_N$ | decay rate of the isolated normal velocity jump | $\mathrm{s^{-1}}$ |
| $\tau$ | half of one mechanical time step | $\mathrm{s}$ |
| $s$ | tangential displacement jump at the edge | $\mathrm{m}$ |
| $h_f$ | normal cell spacing of the edge | $\mathrm{m}$ |
| $\gamma_b$ | engineering shear strain before removing the jump | $1$ |
| $\mu_e$ | harmonic shear modulus at the edge | $\mathrm{Pa}$ |
| $\eta_e$ | effective shear viscosity at the edge | $\mathrm{Pa\,s}$ |
| $K_T,K_*$ | tangential interface and combined shear stiffness per unit area | $\mathrm{Pa\,m^{-1}}$ |
| $D_T,D_*$ | tangential interface and combined viscosity per unit area | $\mathrm{Pa\,s\,m^{-1}}$ |

---

(fdm-mel-assumptions-and-validity)=
## 4. Assumptions and validity

1. **Grid topology:** 3D staggered Virieux requires $N_\alpha^{\text{mech}} \ge 2$ on non-periodic
   axes and rejects unsupported 1-cell bridges in `domain_mask`; monolayers with $N_z^{\text{mech}} = 1$
   must use `PLANE_STRESS_2D`.
2. **Anisotropic interface accuracy:** $\theta_c \equiv 1$ in every homogeneous layer and soft
   1-cell layer; only stiff-to-soft heterogeneous interface cells reduce $\theta_c < 1$ to preserve
   global $\mathbf{K}_{\text{FDM}}^{\text{split}} \succeq 0$. If $\min_c \theta_c < 0.5$ and
   unmodified 2nd-order interface anisotropy is required, switch to `lebedev`.
3. In a finite-temperature material with Kelvin–Voigt viscosity $\eta$ or Rayleigh
   stiffness damping $\beta C$, fluctuation–dissipation also requires a stochastic
   material stress. Its engineering-Voigt covariance per cell and interval is
   $2k_BT\eta/(V_c\Delta t)$ in Pa². The native CPU HPC and CUDA lanes reject
   this combination during setup (`fdm_native_kelvin_voigt_thermal_noise_unsupported`).
   Zero temperature, an unthermostatted viscous material, and a bath confined to mass
   damping do not require this stochastic stress. The Rust Virieux reference
   admits cell-normal viscosity whose active tensor has no edge-shear channel.
   Verlet, IMEX-$z$ and HHT reuse one cell stress realization for each interval
   wherever the discrete force is evaluated. The native staggered shear damping
   acts on each edge. Averaging four cell stresses onto that edge eliminates the
   periodic alternating shear mode, even though its viscous power is positive.
   This bath raises `fdm_reference_thermal_shear_covariance_unsupported` in the
   reference until the edge covariance and boundary elimination are matched.

   **Zero hidden damping:** Default mechanical damping is strictly `0.0` (no implicit Rayleigh
   stabilization that would corrupt $Q > 10^4$ YIG/GGG resonators).
   At a staggered face shared by two materials, let $m_i=\rho_i V_i$ denote
   each adjacent half-cell mass, $\alpha_i$ its mass-damping rate and $b_i\in\{0,1\}$
   its thermostat selector. The drift uses $\gamma_f=\sum m_i\alpha_i/M_f$,
   whereas the variance of each independent velocity half-kick before the
   Crank–Nicolson denominator is $k_BT\Delta t\,\gamma_f^T/M_f$, with
   $\gamma_f^T=\sum b_i m_i\alpha_i/M_f$ and $M_f=\sum m_i$. A boundary face
   has one contributing material. Every substep and half-kick uses its own
   random stream. On CUDA, `implicit_hht` follows the key contract in
   `0406-thermal-noise.md`, section 2, while `verlet` and `imex_z` encode the
   substep and half-kick in the Philox subsequence. Impedance and numerical absorption dissipate
   energy through their own deterministic terms.
   Each axis-aligned ADE-CFS-PML face retains its authored width, reflection and CFS
   frequency. For a qualified face, $\xi=\max(0,1-s/w)$ uses inward distance $s$
   from that object's coordinate extremum. Its profile applies to cells of that
   object and incident staggered edges and faces. Where two profiles coincide on
   one derivative, the largest local $d$ selects the full pair $(d,\alpha)$, with
   larger $\alpha$ breaking ties. For opposing, disjoint layers the parameters
   are independent. At a fixed time the elastic energy map assigns each shear
   edge's $\tfrac12 V_e C_e\gamma_e^2$ to its incident active cells in equal
   shares. Each incident cell contributes $\rho_c V_c v_f^2/4$ to kinetic energy
   for each free face, so integrating either map gives its discrete energy.
4. **Mode 1 legacy compatibility:** Existing FDM CPU AoS/SoA prescribed-strain kernels evaluate
   the legacy $e_{\text{mel}}^{\text{legacy}}$ density (`0700` §2.3) and remain bitwise equivalent
   between AoS and SoA hot paths. For an object-declared v2 law, Mode 1 resolves the
   laboratory engineering strain in each assigned material, including $C^{-1}\sigma$
   for prescribed physical stress. Its fixed-deformation energy is
   $e_0+\mathbf m^T Q\mathbf m$ in J/m³ and its field is
   $-2Q\mathbf m/(\mu_0 M_s)$ in A/m. The constant $e_0$ includes the cubic trace
   offset. On independent magnetic grids each native coefficient is the sum of
   intersection coefficients times $V_{ci}/V_i$. CPU and CUDA magnetic stages
   evaluate this fixed form and its derivative without a displacement solve.

---

(fdm-mel-python-api)=
## 5. Python API

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `study.mechanical_interfaces.add_schoenberg.d_n` | `float` | `0.0` | $\mathrm{Pa\,s\,m^{-1}}$ | finite and nonnegative | normal viscous traction per unit jump in normal velocity | FDM CPU/GPU, FEM CPU/GPU | `mechanical_interfaces[].d_n_pa_s_per_m` |
| `study.mechanical_interfaces.add_schoenberg.d_t1` | `float` | `0.0` | $\mathrm{Pa\,s\,m^{-1}}$ | finite and nonnegative | viscous shear traction per unit jump rate in tangent 1 | FDM CPU/GPU, FEM CPU/GPU | `mechanical_interfaces[].d_t1_pa_s_per_m` |
| `study.mechanical_interfaces.add_schoenberg.d_t2` | `float` | `0.0` | $\mathrm{Pa\,s\,m^{-1}}$ | finite and nonnegative | viscous shear traction per unit jump rate in tangent 2 | FDM CPU/GPU, FEM CPU/GPU | `mechanical_interfaces[].d_t2_pa_s_per_m` |
| `study.solver.fix_dt` | `float \| None` | `None` | $\mathrm{s}$ | positive finite value for fixed stepping | proposed magnetic macro step | FDM CPU/GPU | `study.dynamics.fixed_timestep` |
| `study.stages.add_run.until` | `float` | `required` | $\mathrm{s}$ | positive finite duration | duration from the stage start | FDM CPU/GPU | stage duration passed separately to the direct runner |
| `study.stages.add_run.mechanics` | `str` | `"none"` | $1$ | `none, prescribed_strain, quasistatic, or elastodynamics` | mechanical execution mode for the FDM run stage | FDM CPU/GPU (validated) | `FdmPlanIR.elastodynamics.mode` |
| `study.stages.add_run.mechanical_scheme` | `str` | `"auto"` | $1$ | `auto, verlet, imex_z, or implicit_hht` | FDM elastodynamics time-integration scheme | FDM CPU/GPU (validated) | `FdmPlanIR.elastodynamics.mode` |
| `study.stages.add_run.mechanical_solver` | `str` | `"auto"` | $1$ | `auto, direct, or iterative` | requested mechanical linear solver policy for quasistatic/implicit FDM | FDM CPU/GPU (validated) | `FdmPlanIR.elastodynamics.requested_linear_solver` |
| `study.stages.add_relax.elastic_rtol` | `float` | `1e-10` | $1$ | `finite elastic_rtol > 0` | relative residual tolerance for quasistatic mechanical equilibrium | FDM CPU/GPU (validated) | `studies[].relax.elastic_rtol` |

```python
# %% FDM thin-film bilayer with IMEX-z HEVI elastodynamics
import fullmag as fm

study = fm.study("fdm_virieux_imex_z_contract")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(10.0e-9, 10.0e-9, 1.0e-9)

film = study.geometry(fm.Box(640.0e-9, 640.0e-9, 4.0e-9), name="YIG", object_id="yig-fdm")
sub = study.solid(
    fm.Box(640.0e-9, 640.0e-9, 4.0e-9).translate((0.0, 0.0, -4.0e-9)),
    name="GGG",
    object_id="ggg-fdm",
)
film.Ms = 140.0e3
film.Aex = 3.7e-12
film.alpha = 2.0e-4
film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
film.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
sub.elasticity = fm.Elasticity(symmetry="cubic", C11=285.7e9, C12=114.9e9, C44=90.2e9, rho=7080.0)
film.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=True)
sub.mechanical_bc.clamped(faces=("z-",))

study.exchange()
study.stages.add_relax(
    stage_id="relax_qs",
    mechanics="quasistatic",
    elastic_rtol=1.0e-10,
    mechanical_solver="auto",
)
study.stages.add_run(
    stage_id="run_hevi",
    until=2.0e-9,
    mechanics="elastodynamics",
    mechanical_scheme="imex_z",
    mechanical_solver="auto",
)
```

---

(fdm-mel-problem-ir)=
## 6. ProblemIR

The argument `d_n` in `study.mechanical_interfaces.add_schoenberg(...)` maps
to `mechanical_interfaces[].d_n_pa_s_per_m`. It must be finite and nonnegative
and defaults to zero. The normal stiffness `k_n` maps to `k_n_pa_per_m`
and must be positive. Projection onto a grid face uses the corresponding
diagonal entries of the viscosity and stiffness tensors in the laboratory frame.
Set `d_t` for equal tangential viscosities or set `d_t1` and `d_t2` independently.
The latter map to `d_t1_pa_s_per_m` and `d_t2_pa_s_per_m`. Unspecified tangential
viscosities default to zero. `KelvinVoigtDamping` supplies bulk viscosity via
`elasticity_modules[].damping.viscosity_voigt_pa_s` in Pa s.

`ProblemIR` remains identical to `0700`; FDM lowering populates `FdmPlanIR.elastodynamics` (and
`FdmMultilayerPlanIR.elastodynamics`) with `FdmElastodynamicsPlanIR` (`docs/specs/problem-ir-magnetoelastic-v1.md`),
carrying `mag_subgrid_offset`, `mech_grid`, `mech_cell_m`, resolved layout (`VirieuxSplitAnis`,
`PlaneStress2D`, or `Lebedev4Grid`), resolved mode (`PrescribedStrain`, `Quasistatic`,
`VerletSubcycled`, `ImexZHevi`, or `ImplicitHht`), requested vs. resolved linear solver
(`DirectCudssMkl`, `SpectralZThomasPcg`, or `GeometricMg`), Bond-rotated `materials_voigt_lab`
with per-cell stabilizer $\theta_c$, v2.1 flags (`include_barnett_gyromagnetic`,
`include_shape_rotation`, `shape_normal`, `use_mixed_up_incompressible`), Kelvin–Mandel CFL bounds
(`cfl_safety`, `dt_explicit_cfl_s`, `dt_imex_z_cfl_s`), and viscoelastic `BDF2` boundary closure
tolerances.

---

(fdm-mel-round-trip-and-failure-semantics)=
## 7. Round-trip and failure semantics

- On the FDM CPU reference and native CUDA lanes, a v2 magnetoelastic material in
  `prescribed_strain` mode exports `eden_mel` in J/m³ for each magnetic sample,
  in the same order as `H_mel`. A full-field request or an unqualified 3D snapshot
  needs only the imposed strain and the magnetization. The integral over the
  magnetic sample volumes contributes to `E_total` even if only fields are saved.
  Displacement, stress and elastic energy require a mechanical solve.
- For single-grid CPU reference and native CPU HPC field snapshots with
  bidirectional mechanics, `eden_total` on the magnetic
  grid includes the exchange, demagnetizing, Zeeman, anisotropy and DMI densities
  plus the magnetoelastic density transferred from the mechanical grid. Each
  active DMI or field source contributes once. `eden_el` and `eden_kin_el` are
  separate densities on the mechanical grid. Their integrals also enter the
  global `E_total` in joules. With rotated interfacial DMI alone, the signed
  `E_rotated_dmi` equals the aggregate `E_dmi`. Coupled CPU and CUDA scalar
  outputs add `E_dmi` once to the other magnetic and mechanical terms.
- For a bidirectional multilayer CPU reference solve, `eden_total` on each native
  magnetic cell uses its layer's magnetization and anisotropy in every intersecting
  mechanical cell. It sums the magnetoelastic energy densities weighted by the
  intersection volume divided by the native cell volume. The standalone saved
  `eden_mel` uses the mechanical cell volume and `scope=mech_grid`. Integrating the
  magnetoelastic contribution over either grid gives `E_mel`. The native-cell
  `eden_total` also includes the magnetic energy terms. A magnetic-only restart or idle snapshot
  needs the accepted mechanical state to recover the coupled energy. The terminal
  magnetic field and both energy partitions refer to the same accepted time and
  carry the actual length of the last magnetic step, including a shortened step.
- **Requested intent and resolved execution:** Requested `mechanical_scheme` (`auto`, `verlet`,
  `imex_z`, `implicit_hht`) and `mechanical_solver` (`auto`, `direct`, `iterative`) are preserved
  as requested intent while `FdmPlanIR.elastodynamics` and the execution receipt record the
  resolved mode, layout, `resolved_linear_solver`, `min_theta_c`, Kelvin–Mandel CFL limits, and
  `fsal_reused` counters.
- **Validation errors:** Rejects non-periodic 3D Virieux axes with $N_\alpha^{\text{mech}} = 1$
  unless `PlaneStress2D` applies, rejects non-positive `elastic_rtol` or invalid `cfl_safety`, and
  fails closed if `K_gg` boundary iterations fail the a posteriori residual bound.
- **Unsupported combinations:** Requesting FEM-only `mechanical_scheme` values
  (`generalized_alpha`, `central_difference`) on FDM, requesting `SpectralZThomasPcg` on non-periodic
  lateral boundaries or $\Omega_{\text{air}}$ voids, requesting `include_shape_rotation = true` on
  `PlaneStress2D` (`shape_rotation_requires_3d_virieux_thickness_ge_2`), requesting `GeometricMG`
  on near-incompressible solids $\nu_{\text{eff}} \ge 0.499$
  (`fdm_gmg_unsupported_for_incompressible_nu_ge_0_499`), or requesting collocated FDM for Modes 2–3
  returns an explicit capability diagnostic without silent fallback.

---

(fdm-mel-discrete-realization)=
## 8. Discrete realization

- **FDM CPU:** Reference Rust Virieux + Schur ghost solver and C++ AVX-512 (`64x8x8` tiles) +
  OpenMP NUMA kernels, `oneMKL PARDISO` for quasistatic/HHT solves, and columnar `OpenMPI`
  $(P_x \times P_y \times 1)$ preserving local $z$-columns for scalar Thomas `IMEX-z` solves.
- **FDM GPU:** 100% device-resident 3.5D ping-pong CUDA kernels (`elastodynamics_verlet_3p5d`)
  preserving `fsal_reused == 1`, per-column scalar Thomas CUDA kernels for `IMEX-z PC2`, and
  `cuDSS SPD` / matrix-free `GeometricMG` / `SpectralZThomasPCG` for quasistatics.

---

For a mechanical cell $c$ of volume $V_c$ and native magnetic cells $i$ with
intersection volumes $V_{ci}$, let $e_{ci}=e_{\rm sym}(m_i,\epsilon_c)+
e_{\rm rot}(m_i,\omega_c)$ in J/m³. The discrete coupling energy is
$E=\sum_{c,i}V_{ci}e_{ci}$. The stress in Pa uses
$\sum_i (V_{ci}/V_c)\partial e_{ci}/\partial\epsilon_c$. The field on
native cell $i$ in A/m uses
$H_i=-\sum_c V_{ci}\partial e_{ci}/\partial m_i /(\mu_0 M_{s,i} V_i)$.
Evaluate the constitutive law with each individual spin, the elastic material of
$c$, and the magnetic anisotropy of $i$. Empty intersections contribute zero.
For fixed deformation on a native magnetic layer, reduce the local quadratic energy
over its active cells with their native cell volume. Each layer contributes the
same energy in J to its reported `e_mel`, its `e_total` and the global total at
the accepted time, independent of the field-output cadence.
The native CPU and CUDA kernels evaluate the same second-order Melcher polynomial.
The partial-fill test uses two antiparallel spins occupying one quarter of a
mechanical cell each and differentiates the energy with respect to the six
native spin components.

### Timing a coupled FDM run

Quasistatic mechanics in a time-evolution stage equilibrates the lattice at magnetic
stage times. The magnetization still advances. A minimization may
already satisfy the equilibrium condition in its initial state.

```{math}
:label: eq-fdm-coupled-clock
\begin{aligned}
d_n &= \min(h_n,T-t_n), \qquad t_n<T,\\
b_n &= \min\left(64\varepsilon_{64}\max(|t_n|,|T|),10^{-9}h_n\right).
\end{aligned}
```

A positive final interval requires an integration step. When the remaining interval
exceeds the nominal step only by roundoff bounded by $b_n$, report the accepted
endpoint as $T$ and keep the integrator step at most $h_n$. This avoids a spurious
extra subcycle. Rejection leaves the clock unchanged. A retry can only shorten
the proposed interval. Failure to advance the floating-point clock is an error.
The cap limits endpoint adjustment to one billionth of a local step, even for
a resumed run with a large time origin. For solvers that return their own
time, check advancement before applying this bound. Use the accepted step
length, never a controller suggestion for the next step. A positive duration
much shorter than the initial step still needs a clipped first step.
For example, a fixed step of $10^{-13}$ s over $10^{-29}$ s must report one
advance. An end one floating-point spacing beyond $10^{-22}$ s rounds to
the requested endpoint after one nominal step. A further interval of
$10^{-32}$ s is resolvable at this time and needs a second step under
fixed stepping. The [adaptive LLG contract](0960-canonical-llg-time-domain-solver-and-qualification-contract.md)
still governs attempts below `dt_min`. A prescribed-strain RK23 run must
reject a remaining interval below that bound instead of extending the run.
With prescribed strain the RK45 reference CPU and single-grid CUDA
solvers can use one bounded terminal attempt. Both a static CUDA
batch and an interruptible CUDA step with a time-dependent magnetic
drive must preserve the same policy. When
the positive remainder $T-t_n$ falls below `dt_min`, evaluate it in its own
transaction. A failed attempt restores the preceding accepted state and
retains a single diagnostic record with the attempted interval, normalized
error, reason and next proposal. An error above one returns
`dt_min_exhausted`. The proposed next step stays within the original
bounds. The independent host decision uses the same bounded interval
only for the first RK45 attempt of this endpoint transaction. The final
GPU execution receipt must report zero decision divergences. A request
to sample earlier has no such privilege. The CUDA clock
is double precision. A single-precision state update uses the same rounded
FP32 timestep as an ordinary step and rejects a terminal interval outside
the normal FP32 range. Test the final state against an ordinary step of
the same length, including a failure after an accepted prefix.

A pulse ending at $0.75h$ and a study ending at $0.755h$ leave
$0.005h$ for the last step. If the controller minimum is $0.02h$,
only that last step may be shorter. Pass the original proposal and the
physical end separately to CUDA. Check that the endpoint crosses no
intermediate switch and that the accepted clock and state reach the
same instant. On rejection the committed prefix must remain readable.
Check that a later ordinary call still rejects a subminimum interval.

In a fixed-step prescribed-strain run, coalesce requests for intermediate
output onto accepted states. A sampling period does not create physical
substeps. Form the event list from physical forcing times, keeping distinct
pulse edges even below one attosecond. Advance periodic output deadlines
directly after each accepted step. This avoids allocating one event per
requested sample before integration begins.

The FDM CPU reference route accepts an analytic cylinder in a fixed-step
time evolution with one certified object and a uniform prescribed strain.
The engine evaluates the [Oersted field](0870-oersted-field.md) at cell
centres in local coordinates. Translate the axis point from world metres
by subtracting the lower grid corner. For a pulse, insert the two absolute
edges of the half-open interval into the physical event list. The field
is present at turn-on and absent at turn-off. For a time step ending on
an edge, evaluate the incoming right-hand side at the left limit. The
next step and snapshots at that instant use the right limit. The same
distinction is needed for regional rectangular pulses. With a single
undamped spin initially along $+x$, the solution for a pulse along $+y$
is $m_z=-\sin(\gamma_0 H_y(t_{\rm off}-t_{\rm on}))$. Check the spin
rotation as well as the field inside and outside the wire and after
translating the grid.
This admission does not cover CPU native HPC, a moving elastic lattice,
multiple objects, relaxation or adaptive stepping. The public FDM CUDA
planner rejects time-dependent cylinders for every integrator. A prescribed
regional magnetic pulse remains available on both devices.

For a fixed step on CUDA, use the incoming pulse value in Heun stage 2,
classical RK4 stage 4 and Dormand–Prince stage 6. The right endpoint
in Bogacki–Shampine stage 4 and Dormand–Prince stage 7 has zero weight
in the accepted state and keeps the outgoing value. This rule must
hold for precomputed multipliers and for drives evaluated on device.
Compare pulse boundaries in the same absolute clock used to split
the step. Subtracting a nonzero origin from a rounded endpoint can
otherwise move it to the opposite side of the discontinuity.
A clipped interval identifies the next edge by the exact rounded
difference between that edge and its start. When adding the interval
back would land one representable number before or after the edge,
use the selected edge for both the endpoint derivative and the
accepted state. A distinct representable interval must stay distinct.
On the CUDA lane, translate the absolute event once to the solver clock
by subtracting the stage start. Use that value for step selection and
both pulse evaluators. Restore the authored time when publishing an
accepted edge. Test a nonzero start and two internal switch times whose
floating-point differences do not round-trip by addition.

With adaptive RK23 or RK45 the embedded estimate also uses the last
stage. Evaluate that derivative on the incoming side of a pulse,
including stages 4 and 7 respectively. Recompute the instantaneous
field on the outgoing side only after acceptance at a switch. Discard
the incoming derivative before the next step. Otherwise a constant
field on the open interval can produce a spurious rejection at
$dt_\mathrm{min}$. For a pulse on $[h/4,3h/4)$ the required rotation
is $\gamma_0 H_y h/2$ radians. Using the outgoing value in the weighted
sixth stage of RK45 reduces it by the fraction $11/168$ in the
small-angle limit. Check intermediate angles as well as the final one.

The reference CPU, native CPU and CUDA paths for a moving lattice
must split the magnetic step at the same regional drive edges.
A fixed step resumes its nominal duration after each clip. Clear the
multirate FSAL derivative at a switch. Internal drive boundaries cannot
use the terminal RK45 exception. If the next switch requires a step
shorter than the authored minimum, stop before taking that step.
This is distinct from a request to record more samples than there
are accepted states. Report CUDA graph execution only when the device
actually launched a graph. A time-dependent drive requires host control
of the CUDA steps so its waveform can follow the changing stage time.

For single-grid coupled CPU dynamics evaluate the magnetic derivative
as the sum of the LLG term for the total field, the enabled direct
spin torques and the applicable lattice rotation term. Use the same
Gilbert conversion, masks and current conventions as
[the spin torque model](0960-spin-torque-sign-units-and-prescribed-sot.md).
STT and SOT are rates in $\mathrm{s}^{-1}$, so adding them only to a
diagnostic leaves the spin trajectory unchanged. Do not convert them
again as fields. Use the incoming and outgoing limits of a declared
current event for the last and first stages, respectively. A sample at
the exact event still uses the authored value. Pure damping relaxation
excludes these drives.

The side of a current event is selected only at the declared time.
For example, the RK45 interval from the immediate predecessor of
$t_\mathrm{on}$ to $t_\mathrm{on}$ has zero pulse area. All stages
must see zero current, including those whose rounded times land on
an endpoint. Project a CUDA event onto the local clock before
comparing stage times. Forming the absolute sum first can round a
distinct interior stage to the switch.

The RK45 paths with persistent or temporary
structure-of-arrays storage must evaluate the same current at all seven
stages. This includes prescribed strain with no moving lattice.

When comparing a driven sample with a control without mechanics,
count accepted time advances on both sides. A table containing only
the initial and final rows can describe one step or three. For a
single-grid time evolution use the accepted trace, or subtract the
resumed step index from the last accepted index when no trace exists.

An independent sign check fixes $\mathbf m(0)=\hat x$,
$\mathbf p=\hat y$, $\alpha=\epsilon'=0$, $\Lambda=1$,
$\mathbf H_\mathrm{eff}=0$ and positive normal current density $J$.
For Slonczewski v2 with polarization degree $P$ and free-layer
thickness $d$ in metres the solution after an active interval $T$ is

$$
a=\frac{\gamma_0}{\mu_0}\frac{\hbar JP}{2eM_s d},\qquad
\mathbf m(T)=(\operatorname{sech}(aT),-\tanh(aT),0).
$$

For prescribed SOT v1 with $\xi_\mathrm{DL}=P$,
$\xi_\mathrm{FL}=0$ and $\boldsymbol\sigma=\hat y$ the sign of $m_y$
is positive. The masked control remains at $\hat x$. A rectangular
current on $[h/4,3h/4)$ gives $T=h/2$. Require both the correct
trajectory and all three accepted subintervals.

The effective field belongs to a magnetic state and its deformation.
Changing mechanical coefficients, solving a static equilibrium or
restoring the lattice invalidates both cached fields and any saved
first derivative. The first field before a pulse switches on must
equal that of the same equilibrated sample without the drive.
For a prescribed energy density $a m_xm_y$ in $\mathrm{J/m^3}$
and $\mathbf m=\hat x$, changing $a$ at fixed time changes the
transverse field to $H_y=-a/(\mu_0 M_s)$ in $\mathrm{A/m}$.

The committed state of a single-grid coupled step includes the
magnetization, displacement, velocity, active mechanical history
variables and clock. If a magnetic endpoint refresh, diagnostic
or commit fails after the mechanical corrector, restore the matching
mechanical snapshot on the rollback stream before observing the old
state. Only a complete snapshot made in that transaction is eligible.
Test a fault after the corrector, compare $\mathbf m$, $\mathbf u$,
$\dot{\mathbf u}$ and the accepted time, then compare the retry with
a fresh step from the same initial conditions.

A time evolution must advance the absolute publication clock.
For example, a stage of $10^{-22}$ s starting at one second cannot
represent two distinct absolute times in binary64 and must be rejected.

For a prescribed strain in an adaptive CUDA batch, use the physical end
as the integration target. An observation can end a batch at the first
accepted state that reaches its deadline. It must not clip a proposed step.
Bound each batch to 64 advances and accumulate an upper bound on the time
from the current proposal, the controller growth limit and the maximum
step. End the batch as soon as the bound could reach a sample or leave
less than the minimum step before the physical end. If a smaller step
was accepted, continue from its native time. This also keeps any short
terminal attempt separate from previously accepted work. Use the sampling
period of each pending output to decide which snapshots are due. The last
accepted step can be much shorter than that period.

For output, use the same scale bound with the current time and period $p$.
Save the initial state, advance periodic deadlines only through the accepted
time plus that bound, and retain the terminal field even between deadlines.
This applies to a prescribed strain or stress as well. The magnetic field
can change while the externally imposed deformation stays fixed. At an
output period of two integration steps, a stage of two and a half steps
has regular field samples at steps 0, 2 and 3. Only 0 and 2 are periodic.
Freezing all magnetic degrees of freedom in a multilayer leaves the
mechanical equation of motion active. A constant magnetic state alone
cannot justify replacing a coupled time evolution by a sequence of
observations with zero accepted steps.
The terminal step index counts accepted advances even with sparse scalar output.
An initialized state at step zero contributes no advance. A periodic table can
end earlier than the terminal snapshot. When recovering an accepted clock, report
only advances after the checkpoint.

The G3 reflection calculation uses the periodic stage fields and the times
from the table of that same stage. The fields and table share one sampling
period. Require a complete, uniform grid starting at zero before taking
a discrete Fourier transform. At a period of 4.8 ps and a duration of 1020 ps,
the grid contains 213 samples through 1017.6 ps. The terminal 1020 ps field is
retained for state inspection. Including it as a 214th uniform sample would
move that observation by 2.4 ps. Apply the same sampling check to both
domains, the surface-wave velocity estimate and the Thomsen arrival times.

Each fixed mechanical segment starts at its first accepted time. Compute
subsequent endpoints from that origin, the integer update count and the
fixed time step. A clipped step at a drive edge keeps its own timestamp.
If the step changes, start a new segment. Resume a checkpoint at the
recorded time, retaining the output cursor where available. Do not repair
drift in stored past samples. Rejected trials cannot advance the grid.
Calculate
periodic deadlines from their own origin and sample period in seconds,
independently of the step number. Repeated floating-point addition can
otherwise delay a sample or introduce a very short extra update. Regression
cases use 850 steps at 1.2 ps and 2900 steps at 0.6 ps. The same timing
ratios at smaller scales exercise fixed mechanical steps across realizations.

The same clipping rule applies to pure elastic time evolution. Use the fixed
step or the selected mechanical step in seconds without an absolute lower
cutoff. A numerical floor could merge several requested steps into one.
The integration clock and the periodic sampling clock must both advance,
including for periods below a femtosecond. CUDA FDM keeps stage-local time
during integration and transforms published observations to the study clock.

The Python argument `study.solver(fix_dt=...)` supplies the positive step in seconds
to `study.dynamics.fixed_timestep` when fixed stepping is selected.
The required `study.stages.add_run(until=...)` supplies the stage duration in seconds.
In a direct ProblemIR replay the runner receives that duration separately via
`--until`. A reproducible replay therefore needs both the ProblemIR and the
requested duration. The clock correction introduces no new solver mode, material
parameter, backend selection, or fallback.

(fdm-mel-implementation-mapping)=
## 9. Implementation mapping

Mode 1 CPU AoS and SoA prescribed-strain kernels reside in
`crates/fullmag-engine/src/magnetoelastic.rs` and `crates/fullmag-engine/src/fdm/cpu/fields/magnetoelastic.rs`.
The complete reference Rust FDM CPU bidirectional elastodynamics engine resides in
`crates/fullmag-engine/src/fdm/cpu/elastodynamics/` (`staggered_grid.rs`, `boundary_closure.rs`,
`verlet_multirate.rs`, `imex_z_hevi.rs`, `implicit_hht.rs`, `quasistatic.rs`,
`absorbers_and_drives.rs`, `mod.rs`) and is wired into single-grid and multilayer CPU runners via
`crates/fullmag-runner/src/fdm/cpu/{elastodynamics_driver.rs,reference.rs,multilayer_reference.rs}`.
`materialize_coupled_magnetic_field_snapshot` adds the mapped mechanical coupling density to
the magnetic energy density on each magnetic sample.
The explicit ADR-0032 native CPU HPC realization (`fdm_cpu_native_hpc`, strictly separate from
`reference.rs`) resides in `backends/fdm/cpu/elastodynamics/` (`elastodynamics_cpu.hpp`,
`staggered_operators_avx512.cpp`, `imex_z_thomas_avx512.cpp`, `cpu_hpc_workspace.cpp`,
`mkl_pardiso_elastic_solver.cpp`, `mpi_halo_exchange.cpp`) and is wired into C ABI v1 (`c_api.cpp`)
and `crates/fullmag-runner/src/fdm/cpu/native_hpc.rs`.
The native CUDA FDM GPU engine (`fdm_gpu_cuda`) resides in
`backends/fdm/gpu/cuda/elastodynamics/` (`elastodynamics_gpu.hpp`, `workspace.cu`,
`verlet_3p5d_fp64.cu`, `verlet_3p5d_fp32.cu`, `imex_z_thomas.cu`, `implicit_hht_gpu.cu`,
`absorbers_drives_fdt.cu`, `elastic_cudss_solver.cu`, `geometric_mg_and_spectral_pcg.cu`) and is
wired into `demag_fp64.cu`, `demag_fp32.cu`, `single_layer_bb.cu`, `multilayer_bb.cu`,
`llg_dp45_fp64.cu`, `llg_dp45_fp32.cu`, `adaptive_graph.cu`, `llg_checkpoint.cpp`, `c_api.cpp`, and
`crates/fullmag-runner/src/fdm/gpu/cuda/{elastodynamics_binding.rs,native.rs,execute.rs,artifacts.rs,direct_minimizer.rs,multilayer_bb.rs}`.

---

(fdm-mel-validation)=
## 10. Validation

- **Split normal face.** Compare both the conservative and damped G13.2d
  pulse responses at every table time. Require the same sample count and
  matching clocks, then bound the maximum CPU/GPU difference in energy and
  displacement relative to the corresponding peak by $10^{-9}$. Resolve a
  separate one-dimensional chain with half-cell masses on each side of the
  interface. Compare against matrix exponentials for the linear parts of the
  drive and halve the time step to check convergence.
- **Tangential response.** With uniform shear excitation along a principal
  tangent, compare the response with damping only in the normal and unused
  tangent directions to the reference without interface damping. Excite the
  damped tangent separately and check the rate against continuity of traction.
  Repeat with nonzero bulk viscosity and verify that force refresh preserves slip.
  Check superposition of three orthogonal tractions on a periodic bilayer.

- **Coupled clock:** In G1, G2, G4, G7, G8 and G10 check the final step, time and Zarr fields for
  a fixed $10^{-22}\,\mathrm{s}$ Heun step of equal duration before interpreting
  the fields. Also check a partial final interval, an intervening sample deadline,
  and a rejected adaptive trial. A completed process alone cannot verify these.

- **Interface coercivity check:** On the 4-cell periodic A/B/A/B test ($C_{11}=1$, $(C_{66}, C_{16})_A=(100, 9)$,
  $(C_{66}, C_{16})_B=(1, 0)$), the interface stabilizer yields $\theta_A = 0.150460$ and strictly
  positive energy $E_h = +2.252121 > 0$, while a homogeneous SPD crystal with $C_V = \mathbf{I}, C_{16}=0.99$
  retains $\theta_c \equiv 1$ unchanged.
- **Viscous `IMEX-z HEVI` (`PC2`) spectral radius:** On the anisotropic vertical viscosity counterexample
  ($\rho=1, C_V = \mathbf{I}$, diagonal 1 and off-diagonal 0.9 in the $(xz, yz, zz)$ block, $\Delta z = 10^{-3}$),
  adaptive $\alpha_{\text{KV},z,c}$ + `PC2` achieves $\max|\xi| = 1.000000 \le 1$ (versus $|\xi| = 1.761$
  for fixed $\alpha_{\text{KV},z}=2$), $\mathcal{O}(\Delta t^2)$ convergence in the resolved viscous
  regime, and stable $\mathcal{O}(\Delta t)$ stiff convergence.
- **Discrete adjointness & `G1`–`G11` qualification gates:**
  FDM CPU (`fdm_cpu_reference`, `fdm_cpu_native_hpc`) and FDM GPU (`fdm_gpu_cuda`) satisfy `G1`–`G8`
  (discrete variational FD $< 10^{-9}$, free-cube excess strain energy $\sim 10^{-28}$, CPU/GPU
  parity $< 10^{-14}$), and v2.1 Barnett/EdH, Nanson shape rotation, and staggered mixed $u$–$p$
  ($\nu \in \{0.499, 0.4999, 0.49999\}$) are gated by `G9`–`G11`
  (`examples/validation/magnetoelastic_g{9,10,11}_*.py`).

---

(fdm-mel-limitations)=
## 11. Limitations

The quasistatic CUDA `auto` policy keeps the requested intent through native setup.
It uses the layered spectral solver on eligible laterally periodic grids, and can
use geometric multigrid on the same GPU when a small-body direct factor exceeds
its budget. A forced direct solve reports the failure. The post-analysis device
headroom is compared with the library peak estimate. The explicit solver cap
also includes the resident CSR, permutations and work vectors. An unsuccessful
factorization or an unreadable diagnostic terminates the solve.

On the native HPC CPU, quasistatics uses PARDISO and reports its actual storage mode.
Explicit Verlet has no linear solver, and IMEX-z reports the column Thomas solve.
A requested multigrid quasistatic solve on this CPU implementation is rejected.

- Staircased curved geometries on regular Cartesian grids incur $\mathcal{O}(h)$ geometric
  approximation unless subcell Backus–Schoenberg–Muir homogenization or FEM (`0720`) is selected.
- Strong anisotropic interface contrast with $\min_c \theta_c < 0.5$ incurs local interface
  constitutive softening on Virieux and requires the $4\times$-cost `lebedev` layout or FEM.
- Near-incompressible staggered mixed $u$–$p$ ($\nu_{\text{eff}} \ge 0.499$) requires a direct
  symmetric indefinite solver (`oneMKL PARDISO mtype=-2` / `cuDSS CUDSS_MTYPE_SYMMETRIC`) or
  Augmented-Lagrangian Uzawa and fails closed on `GeometricMG`.

---

(fdm-mel-scientific-bibliography)=
## 12. Scientific bibliography

1. J. Virieux, *P-SV wave propagation in heterogeneous media: Velocity-stress finite-difference method*, Geophysics **51**, 889–901 (1986).
2. A. R. Levander, *Fourth-order finite-difference P-SV seismograms*, Geophysics **53**, 1425–1436 (1988).
3. R. W. Graves, *Simulating seismic wave propagation in 3D elastic media using staggered-grid finite differences*, Bull. Seismol. Soc. Am. **86**, 1091–1106 (1996).
4. P. Moczo, J. Kristek, V. Vavryčuk, R. J. Archuleta, and L. Halada, *3D heterogeneous staggered-grid finite-difference modeling of seismic motion with volume harmonic and arithmetic averaging of elastic moduli and densities*, Bull. Seismol. Soc. Am. **92**, 3042–3066 (2002).
5. V. Lisitsa and D. Vishnevskiy, *Lebedev scheme for the numerical simulation of wave propagation in 3D anisotropic elasticity*, Geophys. Prospect. **58**, 619–635 (2010).
6. P. Flauger et al., *Modeling magnetoelastic wave interactions in magnetic films and heterostructures: A finite-difference approach*, Phys. Rev. Applied **25**, 034050 (2026).

---

(fdm-mel-source-code-index)=
## 13. Source-code index

| Path | Symbol | Responsibility | Evidence status |
|---|---|---|---|
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/v22_mechanics.rs` | `step_v22_verlet_substep` | Compose the split-face viscous steps around reference FDM Verlet. | `source` |
| `backends/fdm/cpu/elastodynamics/v22_mechanics_cpu.cpp` | `cpu_hpc_v22_verlet_substep` | Advance split faces and tangential jumps in the native CPU integrator. | `source` |
| `backends/fdm/gpu/cuda/elastodynamics/v22_mechanics_gpu.cu` | `elasto_v22_verlet_substep_gpu` | Apply the two normal damping steps on the CUDA stream. | `source` |
| `examples/validation/magnetoelastic_g13_v22_th_schoenberg_nl.py` | `run_g13_2` | Check lossless and damped interface dynamics on CPU and GPU. | `source` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/v22_mechanics.rs` | `update_viscous_edge_slips` | Advance viscous tangential jumps once per drift. | `source` |
| `backends/fdm/gpu/cuda/elastodynamics/v22_mechanics_gpu.cu` | `k_v22_verlet_viscous_edge_slip` | Include viscous bulk traction in the CUDA edge update. | `source` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/absorbers_and_drives.rs` | `AcousticDriveEvaluator` | Compile and evaluate acoustic surface loads on faces and ghost edges. | `source` |
| `crates/fullmag-runner/src/fdm/cpu/reference.rs` | `record_due_outputs_with_extra_fields_and_vortex` | Use the accepted magnetic time when sampling prescribed strain and stress. | `implemented` |
| `crates/fullmag-runner/src/fdm/cpu/multilayer_reference.rs` | `execute_reference_fdm_multilayer_with_checkpoint` | Schedule the reference multilayer magnetic and mechanical outputs. | `source` |
| `crates/fullmag-runner/src/fdm/cpu/reference.rs` | `execute_reference_fdm_with_terminal_context_and_vortex` | Split prescribed-strain steps at forcing events and enforce the accepted clock. | `source` |
| `native/include/fullmag_adaptive_step_decision.hpp` | `decide` | Validate the bounded RK45 interval against unchanged controller limits. | `source` |
| `backends/fdm/api/c_api.cpp` | `fullmag_fdm_backend_step_rk45_stage_end_v1` | Isolate a short physical RK45 endpoint from earlier accepted steps. | `source` |
| `backends/fdm/gpu/cuda/runtime/adaptive_controller.cuh` | `evaluate_adaptive_error_policy_loop_device` | Keep the error test and proposal bounds for a single physical endpoint. | `source` |
| `crates/fullmag-runner/src/fdm/gpu/cuda/execute.rs` | `mechanical_batch_limit` | Bound the number of advances before an observation or a terminal transaction. | `source` |
| `crates/fullmag-runner/src/time_events.rs` | `next_coupled_interval` | Clip a coupled interval at the next physical drive boundary. | `source` |
| `crates/fullmag-runner/src/schedules.rs` | `check_mechanical_interval` | Enforce the adaptive lower bound before an internal drive switch. | `source` |
| `crates/fullmag-engine/src/fdm/shared/terms.rs` | `incoming` | Sample a pulse on the approaching side of an endpoint. | `source` |
| `backends/fdm/gpu/cuda/integrators/fsal_policy.hpp` | `context_is_mechanical_pulse_edge` | Refresh the outgoing field at an accepted adaptive switch. | `source` |
| `backends/fdm/include/context.hpp` | `context_get_adaptive_execution_telemetry_v1` | Distinguish graph launches from host-controlled CUDA steps. | `source` |
| `crates/fullmag-runner/src/fdm/cpu/reference/coupled_clock_tests.rs` | `coupled_fdm_regional_pulse_delivers_the_full_spin_rotation` | Check the angular impulse with prescribed strain and a moving lattice. | `source` |
| `crates/fullmag-runner/src/fdm/gpu/cuda/native.rs` | `prescribed_pulse_commits_the_full_rotation_on_cuda` | Check rotation, edge fields and adaptive execution for both CUDA precisions. | `source` |
| `crates/fullmag-engine/src/fdm/shared/problem.rs` | `add_coupled_direct_torques` | Apply direct torques at the physical stage time with the final spin constraint. | `source` |
| `crates/fullmag-engine/src/fdm/cpu/integrators.rs` | `rk45_step_soa_state_buf_with_endpoint_policy` | Evaluate the current and field with the same Runge-Kutta stage times. | `source` |
| `crates/fullmag-runner/src/fdm/cpu/reference/coupled_clock_tests.rs` | `coupled_fdm_prescribed_strain_tracks_the_current_window` | Check the integrated current when the strain is prescribed. | `source` |
| `crates/fullmag-runner/src/fdm/cpu/reference/coupled_clock_tests.rs` | `coupled_fdm_direct_torques_advance_the_lattice_coupled_spin` | Check signed continuous and gated currents in a coupled CPU step. | `source` |
| `crates/fullmag-engine/src/fdm/shared/terms.rs` | `current_limits_do_not_move_a_stage_across_a_nearby_event` | Check time-expression samples on either side of a representable edge. | `source` |
| `crates/fullmag-engine/src/fdm/cpu/integrators.rs` | `rk45_interior_time` | Select the value inside the RK45 interval when a fractional stage rounds to an edge. | `source` |
| `backends/fdm/include/context.hpp` | `context_slonczewski_time_factor` | Compare current events and stages in the same local CUDA time frame. | `source` |
| `crates/fullmag-runner/src/fdm/gpu/cuda/native.rs` | `prescribed_cuda_does_not_apply_current_one_ulp_early` | Compare a step ending at a current switch with the next step. | `source` |
| `backends/fdm/api/c_api.cpp` | `fullmag_fdm_backend_step_rk45_single_stage_end_v1` | Run one interruptible subminimum RK45 endpoint without changing the configured policy. | `source` |
| `backends/fdm/api/c_api.cpp` | `valid_prescribed_rk45_endpoint` | Validate both CUDA endpoint paths against drive events and controller limits. | `source` |
| `backends/fdm/gpu/cuda/runtime/reductions_fp64.cu` | `adaptive_error_policy_kernel` | Pass the one-attempt exception to device decisions and host verification. | `source` |
| `backends/fdm/api/c_api.cpp` | `fullmag_fdm_backend_solve_mech_quasistatic_v1` | Invalidate field and derivative caches when solving mechanical equilibrium. | `source` |
| `backends/fdm/gpu/cuda/elastodynamics/workspace.cu` | `elasto_snapshot_state_to_pre_step` | Keep the completed mechanical backup associated with this step. | `source` |
| `backends/fdm/gpu/cuda/runtime/context.cu` | `context_rollback_pre_step_state` | Restore mechanics and magnetization on failure before refreshing observables. | `source` |
| `crates/fullmag-runner/src/fdm/gpu/cuda/native.rs` | `prescribed_cuda_replaces_an_already_observed_initial_field` | Check the initial field for opposite signs of a prescribed shear term. | `source` |
| `crates/fullmag-runner/src/fdm/gpu/cuda/native.rs` | `coupled_cuda_rolls_back_motion_when_final_statistics_fail` | Reject the tentative step after the mechanical corrector and compare a retry. | `source` |
| `backends/fdm/gpu/cuda/integrators/fsal_policy.hpp` | `context_uses_mechanical_grid` | Identify fixed mechanical steps that advance the committed grid. | `source` |
| `backends/fdm/gpu/cuda/runtime/context.cu` | `evaluate_regional_field_drive_host_multiplier` | Apply pulse limits to host-precomputed regional multipliers. | `source` |
| `backends/fdm/gpu/cuda/interactions/regional_field_drive.cuh` | `regional_field_drive_multiplier` | Apply the same limits beyond the precomputed drive capacity. | `source` |
| `crates/fullmag-engine/src/fdm/shared/problem.rs` | `step_end_time` | Restore the selected edge only for the matching accepted interval. | `source` |
| `crates/fullmag-runner/src/fdm/gpu/cuda/native.rs` | `native_regional_field_drive_payload` | Project absolute mechanical pulse edges into the native solver clock. | `source` |
| `crates/fullmag-runner/src/fdm/gpu/cuda/execute.rs` | `cap_cuda_step_to_drive_event` | Select a clipped CUDA step without reconstructing the absolute time. | `source` |
| `crates/fullmag-runner/src/fdm/gpu/cuda/mod.rs` | `canonical_fdm_time` | Restore the absolute clock and selected pulse boundary at publication. | `source` |
| `crates/fullmag-engine/src/fdm/shared/terms.rs` | `FieldTime` | Distinguish the two pulse limits at one physical instant. | `source` |
| `crates/fullmag-engine/src/fdm/cpu/integrators.rs` | `endpoint_field_time` | Evaluate incoming derivatives at the left limit in prescribed-strain integration. | `source` |
| `crates/fullmag-runner/src/fdm/cpu/reference.rs` | `accepted_fdm_step_checkpoint_resumes_exactly_after_process_death` | Verify accepted steps and the restored absolute sampling cursor after process loss. | `test` |
| `crates/fullmag-runner/src/solvers/fdm/interactions/capabilities.rs` | `supports_prescribed_strain_cylinder` | Admit a certified single-object analytic cylinder on fixed-step reference CPU. | `source` |
| `crates/fullmag-runner/src/fdm/cpu/reference.rs` | `build_oersted` | Translate the cylinder axis point to grid-local coordinates in metres. | `source` |
| `crates/fullmag-runner/src/time_events.rs` | `mechanical_cylinder_pulse` | Share the two absolute Oersted pulse boundaries across mechanical FDM paths. | `source` |
| `crates/fullmag-runner/src/fdm/gpu/cuda/execute.rs` | `execute_cuda_fdm_impl` | Check accepted CUDA times against the endpoint and advance sampling from the actual batch time. | `source` |
| `crates/fullmag-runner/src/fdm/gpu/cuda/artifacts.rs` | `record_cuda_due_outputs` | Sample coupled CUDA fields and scalars on the local solver clock. | `source` |
| `crates/fullmag-runner/src/fdm/cpu/elastodynamics_driver.rs` | `execute_pure_elastic_fdm_cpu` | Apply the declared mechanical step on FDM CPU. | `source` |
| `crates/fullmag-runner/src/fdm/gpu/cuda/execute.rs` | `execute_pure_elastic_fdm_gpu` | Apply the declared mechanical step on FDM GPU. | `source` |
| `crates/fullmag-runner/src/dispatch.rs` | `execute_pure_elastic_native_fem` | Use the same clipping rule for pure elastic native FEM. | `source` |
| `examples/validation/magnetoelastic_g3_rayleigh_saw_and_thomsen.py` | `load_periodic_frames` | Check the actual periodic sample grid for G3 wave measurements. | `source` |
| `examples/validation/_mechanical_run_evidence.py` | `require_single_coupled_step` | Check the accepted index and the times of the final scalar row and field frame. | `source` |
| `crates/fullmag-runner/src/schedules.rs` | `MechanicalGrid` | Anchor regular mechanical steps at the start of each fixed segment. | `source` |
| `backends/fdm/gpu/cuda/integrators/fsal_policy.hpp` | `context_step_end_time` | Align fixed mechanical RHS evaluations and FSAL identity on CUDA. | `source` |
| `crates/fullmag-runner/src/schedules.rs` | `next_elastic_step` | Clip a mechanical trial to the remaining stage duration and bound endpoint rounding. | `source` |
| `crates/fullmag-runner/src/schedules.rs` | `accepted_mechanical_time` | Check solver advancement before rounding an accepted endpoint. | `source` |
| `crates/fullmag-runner/src/schedules.rs` | `elastic_due_through` | Bound sampling tolerance by the period and current clock scale. | `source` |
| `crates/fullmag-runner/src/fdm/cpu/elastodynamics_driver.rs` | `execute_coupled_single_grid_fdm_cpu` | Advance coupled reference FDM CPU from accepted steps. | `source` |
| `crates/fullmag-runner/src/fdm/cpu/native_hpc.rs` | `execute_single_grid` | Advance coupled native CPU single-grid states. | `source` |
| `crates/fullmag-runner/src/fdm/cpu/native_hpc.rs` | `execute_multilayer` | Advance coupled native CPU multilayer states. | `source` |
| `packages/fullmag-py/src/fullmag/world.py` | `add_run` | Author the run duration in seconds. | `source` |
| `packages/fullmag-py/src/fullmag/world.py` | `class StudyBuilder` | `StudyBuilder.solver` selects fixed or adaptive dynamics. | `source` |
| `examples/validation/magnetoelastic_g1_variational_fd.py` | `_run_quasistatic_state` | Check the one-step coupled trajectory before evaluating energy derivatives. | `source` |
| `crates/fullmag-engine/src/magnetoelastic.rs` | `h_mel_single_with_ms` | Mode 1 prescribed-strain single-cell effective field evaluator (FDM CPU). | `implemented` |
| `crates/fullmag-engine/src/fdm/cpu/fields/magnetoelastic.rs` | `magnetoelastic_field_add_into_soa` | Mode 1 FDM CPU SoA hot-path field accumulator. | `implemented` |
| `crates/fullmag-ir/src/fdm_plane_stress.rs` | `validate_plane_stress_viscosity` | Tests the transverse viscous traction and time-dependent eigenstress directions in each active membrane material. | `implemented` |
| `backends/fdm/core/plane_stress_viscosity.hpp` | `plane_stress_traction_error` | Applies the dynamic membrane admission conditions to the native CPU and CUDA descriptors. | `implemented` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/staggered_grid.rs` | `StaggeredVirieuxGrid` | Staggered 3D Virieux grid, localized interface $\theta_c$ stabilizer, `PlaneStress2D` 3-equation Schur condensation, and exact Theorem 1.1 Melcher $\mathcal{O}(\omega^2)$ adjoint operators (FDM CPU). | `implemented` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/boundary_closure.rs` | `solve_boundary_ghost_closure` | Variational Schur ghost-cell elimination on 6 faces and 12 corner edges with L-stable viscoelastic `BDF2`/`BDF1` closure and Variant A $\to$ Variant B fallback (FDM CPU). | `implemented` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/verlet_multirate.rs` | `step_verlet_substep` | Symplectic Velocity-Verlet substep, Kelvin–Mandel explicit CFL bound, and FSAL-preserving Hermite multirate coupling (FDM CPU). | `implemented` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/imex_z_hevi.rs` | `step_imex_z_hevi` | Viscous `IMEX-z HEVI` ($\beta_z = 1/2$, `PC2`) integrator with adaptive $\alpha_z / \alpha_{\text{KV},z}$ and scalar per-column Thomas solves (FDM CPU). | `implemented` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/implicit_hht.rs` | `step_implicit_hht` | Unconditionally stable 3D Implicit `HHT-α` elastodynamics integrator via matrix-free Jacobi-PCG (FDM CPU). | `implemented` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/quasistatic.rs` | `solve_quasistatic_equilibrium` | Multi-component quasistatic PCG solver with per-component RBM nullspace projection, 3-2-1 pinning, and Fredholm compatibility check (FDM CPU). | `implemented` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/absorbers_and_drives.rs` | `AdeCfsPmlEngine` | Displacement-form `ADE-CFS-PML`, per-object `SpongeAbl`, IDT/Thomsen/Harmonic acoustic drives, and FDT Langevin thermal bath (FDM CPU). | `implemented` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/mod.rs` | `FdmCpuElastodynamicsEngine` | Reference Rust FDM CPU elastodynamics engine facade supporting single-grid and `VolumeWeightedTransfer` multilayer execution. | `implemented` |
| `backends/fdm/gpu/cuda/elastodynamics/workspace.cu` | `elasto_bind_workspace` | Setup-only CUDA `ElastodynamicsDeviceWorkspace` allocation with 128-byte guard bands, exact partial-fill multilayer Push/Pull maps, `H_mel`/energy kernels, non-mutating observable readback, and checkpoint serialization (FDM GPU). | `implemented` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/staggered_grid.rs` | `static_load_potential_j` | Contract the signed stress, free face forces and ghost tractions with their work coordinates. | `source` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/lebedev4.rs` | `evaluate_with_load_potential` | Evaluate the work of stress and body force on all four grids. | `source` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/piezo.rs` | `solve_for_strain` | Accumulate charge work using the Gauss degrees of freedom. | `source` |
| `backends/fdm/cpu/elastodynamics/cpu_hpc_workspace.cpp` | `cpu_hpc_quasistatic_load_potential_j` | Evaluate signed mechanical and charge loading for the current HPC equilibrium. | `source` |
| `backends/fdm/gpu/cuda/elastodynamics/workspace.cu` | `reduce_quasistatic_load_potential` | Reduce force, stress and charge work directly on the GPU. | `source` |
| `backends/fdm/api/c_api.cpp` | `fullmag_fdm_backend_last_quasistatic_load_potential_v1` | Read the matching CUDA trial potential without another device transfer. | `source` |
| `crates/fullmag-runner/src/fdm/gpu/cuda/native.rs` | `quasistatic_objective` | Form the loaded objective separately from stored energy. | `source` |
| `crates/fullmag-runner/src/fdm/gpu/cuda/native.rs` | `quasistatic_cuda_trial_uses_electric_enthalpy_and_separate_charge_work` | Compare the resident subtotal with the measured enthalpy and charge work. | `source` |
| `crates/fullmag-runner/src/fdm/cpu/reference/coupled_clock_tests.rs` | `coupled_fdm_loaded_relaxation_publishes_initial_and_accepted_fields_on_cpu` | Exercise both CPU line searches when the internal energy rises. | `source` |
| `backends/fdm/gpu/cuda/elastodynamics/workspace.cu` | `elasto_get_scalars` | Signed static virtual work on CUDA with the same strains and face loads as the residual. |
| `crates/fullmag-runner/src/fdm/gpu/cuda/direct_minimizer.rs` | `evaluate_resident_bb` | Loaded trial and accepted energies for PG-BB and nonlinear CG, preserving internal energy in the output. |
| `crates/fullmag-runner/src/fdm/gpu/cuda/multilayer_bb_resident.rs` | `evaluate` | One global load potential for multilayer PG-BB. |
| `examples/validation/magnetoelastic_uniform_loads.py` | `check_loaded_step` | Independent signed potential, initial torque and accepted step with a tilted magnetization. |
| `backends/fdm/gpu/cuda/elastodynamics/verlet_3p5d_fp64.cu` | `elasto_verlet_substep_fp64` | Race-free 2-kernel 3.5D ping-pong FP64 Velocity-Verlet, localized $\theta_c$, `PlaneStress2D`, Melcher $\mathcal{O}(\omega^2)$, L-stable viscoelastic `BDF2` ghost closure, and Cubic Hermite multirate corrector (FDM GPU). | `implemented` |
| `backends/fdm/gpu/cuda/elastodynamics/verlet_3p5d_fp32.cu` | `elasto_verlet_substep_fp32` | Incremental-perturbation (`u_ref_fp64 + du_fp32`) 3.5D ping-pong FP32 Velocity-Verlet kernel (FDM GPU). | `implemented` |
| `backends/fdm/gpu/cuda/elastodynamics/imex_z_thomas.cu` | `elasto_imex_z_substep_fp64` | 3-scalar batched Thomas and cyclic Sherman–Morrison Thomas along $z$ with adaptive $\alpha_{\text{KV},z,c}$ and 2-stage trapezoidal `PC2` + decoupled `BDF2` closure (FDM GPU). | `implemented` |
| `backends/fdm/gpu/cuda/elastodynamics/implicit_hht_gpu.cu` | `elasto_hht_substep_fp64` | Matrix-free GPU Jacobi-PCG solver for 3D `ImplicitHht` with rotational stiffness $\mathbf{K}_{\text{rot}}(\mathbf{m})$ and Kelvin–Voigt damping (FDM GPU). | `implemented` |
| `backends/fdm/gpu/cuda/elastodynamics/absorbers_drives_fdt.cu` | `elasto_apply_pml_strain_stretch` | Displacement-form `ADE-CFS-PML`, per-object `SpongeAbl`, `LysmerKuhlemeyer`, device-evaluated `AcousticDriveIR` (IDT/Thomsen/Harmonic/Tabulated), and deterministic Philox FDT Langevin thermostat (FDM GPU). | `implemented` |
| `backends/fdm/gpu/cuda/elastodynamics/elastic_cudss_solver.cu` | `elasto_cudss_solve` | `FdmElasticCudssSolver` (`CUDSS_MTYPE_SPD`, `CUDSS_MVIEW_LOWER`) with multi-component RBM nullspace projection, 3-2-1 pinning, Morton Z-order, and fail-closed VRAM budget guard (FDM GPU). | `implemented` |
| `backends/fdm/gpu/cuda/elastodynamics/geometric_mg_and_spectral_pcg.cu` | `elasto_solve_quasistatic` | Matrix-free SPD `GeometricMG` (with $\Omega_{\text{air}}$ voids), pre-allocated `cuFFT` + Z-Thomas `SpectralZThomasPCG` (`PBC` without voids), and unified quasistatic dispatcher (FDM GPU). | `implemented` |
| `backends/fdm/cpu/elastodynamics/staggered_operators_avx512.cpp` | `verlet_half_kick1_drift_brick_avx512` | Pure AVX-512F/DQ (`_mm512_alignr_epi64` + `+64 B` padding) `64x8x8` brick-blocked Virieux staggered strain and Velocity-Verlet kernels (FDM CPU HPC). | `implemented` |
| `backends/fdm/cpu/elastodynamics/imex_z_thomas_avx512.cpp` | `imex_z_solve_cyclic_tridiag_8cols_avx512` | Pure AVX-512 8-column vectorized vertical Thomas and Sherman–Morrison cyclic-Thomas solvers for viscous `IMEX-z HEVI` (`PC2`) (FDM CPU HPC). | `implemented` |
| `backends/fdm/cpu/elastodynamics/cpu_hpc_workspace.cpp` | `cpu_hpc_advance_hermite_corrector` | Runtime CPUID-dispatched CPU HPC elastodynamics workspace with OpenMP NUMA First-Touch, deterministic Kahan–Babuška tree reductions (`OMP_NUM_THREADS=1` vs `4` `< 1e-15`), `PlaneStress2D`, `BDF2` closure, `ADE-CFS-PML`, `AcousticDriveIR`, `Verlet`/Hermite, and `IMEX-z` (FDM CPU HPC). | `implemented` |
| `backends/fdm/cpu/elastodynamics/mkl_pardiso_elastic_solver.cpp` | `MklPardisoElasticSolver` | Intel oneMKL PARDISO (`Fullmag::MklGnuThread`, GNU `libgomp.so` only) sparse direct solver supporting SPD `mtype=2` (`iparm[23]=1, iparm[24]=2`), symmetric indefinite `mtype=-2/6/-4`, complex general `mtype=13` (`iparm[23]=10`), NVMe OOC `iparm[59]=2` (`iparm[23]=iparm[24]=0`), multi-component 3-2-1 RBM pinning, and live `/proc/self/maps` hygiene verification (FDM CPU HPC). | `implemented` |
| `backends/fdm/cpu/elastodynamics/mpi_halo_exchange.cpp` | `MpiCartesianColumnHalo` | OpenMPI 2D column decomposition $(P_x \times P_y \times 1)$ with halo width $g \in \{1, 2\}$, simultaneous 8-neighbor non-blocking `MPI_Isend`/`MPI_Irecv` overlapped with interior `[2g, n_loc - 2g)` stencils, and deterministic global reductions (FDM CPU HPC). | `implemented` |
| `crates/fullmag-runner/src/fdm/cpu/native_hpc.rs` | `execute_native_hpc_fdm` | Explicit ADR-0032 `fdm_cpu_native_hpc` runner realization (strictly separate from `reference.rs`), recording `resolved_realization`/`resolved_linear_solver` provenance, enforcing fail-closed capability guards and P0.1 save-list invariance, and executing single-grid/multilayer/MPI workloads (FDM CPU HPC). | `implemented` |
| `examples/validation/magnetoelastic_g9_barnett_edh.py` | `run_g9` | Gate `G9` Barnett/EdH time-domain and frequency-domain validation across FDM and FEM CPU/GPU lanes. | `implemented` |
| `examples/validation/magnetoelastic_g10_shape_rotation.py` | `run_g10` | Gate `G10` Nanson shape-rotation FD, HBAR null, Goldstone mode, and chiral SAW nonreciprocity validation. | `implemented` |
| `examples/validation/magnetoelastic_g11_taylor_hood.py` | `run_g11` | Gate `G11` near-incompressible staggered mixed $u$–$p$ (FDM) and Taylor–Hood `P2/P1` (FEM) validation. | `implemented` |
