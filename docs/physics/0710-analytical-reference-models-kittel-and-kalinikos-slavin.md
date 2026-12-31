# Analytical Reference Models — Kittel, Smit–Beljers, and Kalinikos–Slavin

This scientific specification defines the analytical micromagnetic reference models implemented in Fullmag's independent `fullmag-analytical-models` library (`crates/fullmag-analytical-models`), exposed identically via Fullmag API v2 (`/v2/workspace/analytical-models`, `/v2/analysis/analytical-models/{model_id}/{evaluate,fit,validate}`) and the lightweight Python package `fm.analysis.models` (`fullmag[analytical]`).

(problem-statement)=
## 1. Problem Statement

Micromagnetic time-domain (LLG) and frequency-domain (eigenmode / linear response) simulations across all four Fullmag execution lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`) require quantitative comparison against closed-form and semi-analytical theories published in the micromagnetics and magnonics literature.

Rather than duplicating formulas across UI panels, scripts, and tests, each analytical theory is defined once as a versioned, composable scientific module declaring:

- exact SI governing equations and mathematical formulations;
- composable physical effects with fail-closed legality rules blocking unverified combinations;
- declared physical output quantities (`f_of_H`, `f0_scalar`, `ellipticity_of_H`, `f_of_k`, `f_of_kx_ky`, `v_g_of_k`, etc.) enabling automatic compatibility matching across all `Analyze` modules without publication-specific consumer branches;
- stable branch, mode, and sample identifiers (`branch_id`, `mode_id`, `sample_id`, `sample_ids`, `x_sample_ids`, `y_sample_ids`) for overlays, comparisons, fitting, validation, and pinned snapshots;
- three execution modes: **Evaluate** (curves, markers, 2D surfaces, parameter sweeps), **Fit** (bounded nonlinear least-squares with asymptotic parameter uncertainties), and **Validate** (quantitative residual analysis + assumption-based applicability grading);
- immutable scientific provenance (`contract_version`, `model_id`, `model_version`, `implementation_version`, `formulation_id`, `enabled_effects`, effective SI parameters, citations, and SHA-256 input fingerprint);
- fail-closed saved-record restoration (`assess_saved_model_record`): restoring legacy or external records never substitutes another model or default formulation, migrates only proven mathematically equivalent v1 configurations, and otherwise preserves original parameters and results read-only while blocking recomputation with an explicit reason (strictly separated from `ImplementationValidationStatus` and `ApplicabilityStatus`).

### Solver Lane Support and Qualification Matrix

Analytical models execute as a backend-neutral reference library consuming SI observables published by any simulation lane or operating standalone without a simulation.

| Solver | Device | Status | Scope and Provenance |
|---|---|---|---|
| `FDM` | `CPU` | documented | Consumes SI observables (`f_of_H`, `f0_scalar`, `f_of_k`, `f_of_kx_ky`, `v_g_of_k`) from FDM CPU runs and standalone `Analytical Study`. |
| `FDM` | `GPU` | documented | Consumes SI observables from FDM GPU runs; model evaluation itself executes in deterministic double-precision Rust/CPU and never substitutes for GPU solver parity. |
| `FEM` | `CPU` | documented | Consumes SI observables from FEM CPU runs (time-domain FFT and eigensolve) with explicit applicability checks. |
| `FEM` | `GPU` | documented | Consumes SI observables from FEM GPU runs; model evaluation remains backend-neutral and never claims GPU solver parity by itself. |

(governing-equations)=
## 2. Governing Equations

Both `fmr.kittel` and `dispersion.kalinikos_slavin` share a single right-handed thin-film coordinate frame: the film normal is $\hat{\mathbf{z}}$, the film occupies $z \in [-d/2, +d/2]$, in-plane wavevectors are $\mathbf{k} = (k_x, k_y, 0)$, and external magnetic induction $\mathbf{B}_{\mathrm{ext}} = B_{\mathrm{ext}}(\sin\theta_H\cos\phi_H, \sin\theta_H\sin\phi_H, \cos\theta_H)$ is parameterized by polar angle $\theta_H$ from $\hat{\mathbf{z}}$ ($90^\circ$ in-plane, $0^\circ$ out-of-plane) and azimuth $\phi_H$ from $\hat{\mathbf{x}}$.

### 2.1 Macrospin Free-Energy Density (`fmr.kittel`)

For a spatially uniform ellipsoid with unit magnetization vector $\mathbf{m} = (m_x, m_y, m_z) = (\sin\theta\cos\phi, \sin\theta\sin\phi, \cos\theta)$, ellipsoidal demagnetization factors $(N_x, N_y, N_z)$ ($N_x + N_y + N_z = 1$), in-plane uniaxial anisotropy $K_{u,\parallel}$ along $\hat{\mathbf{x}}$, and perpendicular uniaxial anisotropy (PMA) $K_{u,\perp}$ along the film normal $\hat{\mathbf{z}}$, the macrospin free-energy density is:

```{math}
:label: eq-kittel-free-energy
E(\mathbf{m}) = -M_s \mathbf{m}\cdot\mathbf{B}_{\mathrm{ext}} + \frac{1}{2}\mu_0 M_s^2\left(N_x m_x^2 + N_y m_y^2 + N_z m_z^2\right) - K_{u,\parallel} m_x^2 - K_{u,\perp} m_z^2
```

Defining diagonal stiffness coefficients $K_x = \mu_0 M_s^2 N_x - 2 K_{u,\parallel}$, $K_y = \mu_0 M_s^2 N_y$, and $K_z = \mu_0 M_s^2 N_z - 2 K_{u,\perp}$ places Equation {eq}`eq-kittel-free-energy` into compact diagonal quadratic form.

### 2.2 Uniform Saturated Kittel Formulation (`uniform_saturated`)

When $\mathbf{B}_{\mathrm{ext}}$ is applied along $+\hat{\mathbf{x}}$ ($\theta_H = \pi/2$, $\phi_H = 0$, $B_{\mathrm{ext}} \ge 0$) and saturates equilibrium $\mathbf{m}_0 = +\hat{\mathbf{x}}$, linearizing the undamped Landau–Lifshitz equation gives the Kittel (1948) resonance frequency:

```{math}
:label: eq-kittel-uniform-fmr
f_{\mathrm{Kittel}}(B_{\mathrm{ext}}) = \frac{\gamma}{2\pi}\sqrt{B_1 B_2}, \qquad B_1 = B_{\mathrm{ext}} + \mu_0(N_y - N_x)M_s + \frac{2K_{u,\parallel}}{M_s}, \qquad B_2 = B_{\mathrm{ext}} + \mu_0(N_z - N_x)M_s + \frac{2K_{u,\parallel} - 2K_{u,\perp}}{M_s}
```

Both `uniform_saturated` and `smit_beljers_equilibrium` publish the canonical Verba–Körber LLG precession ellipticity factor $\varepsilon \ge 1$ (consistent with `docs/physics/0700-frequency-domain-linearized-llg.md` and Gilbert linewidth $\Delta f = 2\alpha\varepsilon f$):

```{math}
:label: eq-kittel-ellipticity
\varepsilon(B_{\mathrm{ext}}) = \frac{B_1 + B_2}{2\sqrt{B_1 B_2}} = \frac{\operatorname{tr}\mathbf{H}_{\mathrm{tan}}}{2\sqrt{\det\mathbf{H}_{\mathrm{tan}}}} \ge 1
```

### 2.3 Smit–Beljers Equilibrium Formulation (`smit_beljers_equilibrium`)

For arbitrary oblique or reversed fields or strong PMA where $\mathbf{m}_0 = (\sin\theta_0\cos\phi_0, \sin\theta_0\sin\phi_0, \cos\theta_0)$ cants away from $\mathbf{B}_{\mathrm{ext}}$, static equilibrium minimizes Equation {eq}`eq-kittel-free-energy` on the unit sphere $S^2$. In spherical angles $(\theta_0, \phi_0)$, Smit and Beljers (1955) proved:

```{math}
:label: eq-smit-beljers-fmr
f_{\mathrm{SB}}(B_{\mathrm{ext}}) = \frac{\gamma}{2\pi M_s \sin\theta_0}\sqrt{E_{\theta\theta} E_{\phi\phi} - E_{\theta\phi}^2}
```

To eliminate the polar singularity at $\theta_0 \in \{0, \pi\}$, Fullmag evaluates the mathematically equivalent coordinate-free Riemannian tangent-plane Hessian $\mathbf{H}_{\mathrm{tan}}$ in an orthonormal tangent frame $\{\mathbf{e}_1, \mathbf{e}_2, \mathbf{m}_0\}$:

```{math}
:label: eq-smit-beljers-tangent
H_{ab} = \mathbf{e}_a^{\top}\left(\nabla_{\mathbf{m}}^2 E\right)\mathbf{e}_b - \left(\mathbf{m}_0\cdot\nabla_{\mathbf{m}} E\right)\delta_{ab}, \qquad f_{\mathrm{SB}} = \frac{\gamma}{2\pi M_s}\sqrt{\det \mathbf{H}_{\mathrm{tan}}}
```

### 2.4 Kalinikos–Slavin (1986) Diagonal Dipole–Exchange (`dispersion.kalinikos_slavin`)

For a laterally infinite thin film of thickness $d$ ($N_x = N_y = 0$, $N_z = 1$) with exchange stiffness $A_{\mathrm{ex}}$, equilibrium $\mathbf{m}_0$ and static tangent stiffnesses $B_{ab} = H_{ab}/M_s$ are solved from Equation {eq}`eq-smit-beljers-tangent`. Defining characteristic magnetization frequency $f_M = (\gamma/2\pi)\mu_0 M_s$, squared exchange length $\alpha_{\mathrm{ex}} = 2 A_{\mathrm{ex}} / (\mu_0 M_s^2)$, wavevector magnitude $k = \sqrt{k_x^2 + k_y^2}$, and unit in-plane direction $\hat{\mathbf{k}} = \mathbf{k}/k$, the coordinate-free diagonal dipole–exchange $2\times 2$ dynamic stiffness matrix for perpendicular standing spin-wave (PSSW) index $n \in \{0, 1, 2, \dots\}$ is:

```{math}
:label: eq-ks-diagonal-dispersion
F_{ab}(\mathbf{k}) = \frac{\gamma}{2\pi} B_{ab} + f_M \alpha_{\mathrm{ex}}\left(k^2 + \kappa_n^{\mathrm{sq}}\right)\delta_{ab} + f_M P_{nn}(kd)\left[(\mathbf{e}_a\cdot\hat{\mathbf{k}})(\mathbf{e}_b\cdot\hat{\mathbf{k}}) - (\mathbf{e}_a\cdot\hat{\mathbf{z}})(\mathbf{e}_b\cdot\hat{\mathbf{z}})\right], \qquad f_n(\mathbf{k}) = \sqrt{F_{11} F_{22} - F_{12}^2} + \Delta f_{\mathrm{DMI}}(\mathbf{k})
```

For in-plane magnetization $\mathbf{m}_0 = \hat{\mathbf{x}}$ ($\varphi_k = \operatorname{atan2}(k_y, k_x)$), Equation {eq}`eq-ks-diagonal-dispersion` reduces identically to Kalinikos & Slavin (1986) Eq. (45) covering Backward Volume ($\varphi_k = 0^\circ$, $\mathbf{k}\parallel\mathbf{m}_0$) and Damon–Eshbach / MSSW ($\varphi_k = 90^\circ$, $\mathbf{k}\perp\mathbf{m}_0$); for out-of-plane saturation $\mathbf{m}_0 = \hat{\mathbf{z}}$, it reduces identically to isotropic Forward Volume FVMSW $f_n(k) = \sqrt{\Omega_n(\Omega_n + f_M P_{nn}(kd))}$ (Eq. 48); and at $k = 0, n = 0$ (unpinned), it reduces identically to Equation {eq}`eq-smit-beljers-tangent`.

The diagonal dipolar matrix element $P_{nn}(kd) = \frac{k}{2}\int_{-d/2}^{d/2}\int_{-d/2}^{d/2}\Phi_n(z) e^{-k|z-z'|}\Phi_n(z')\,dz\,dz' \in [0, 1]$ is evaluated analytically for three surface-pinning formulations:

- **Totally unpinned (`diagonal_unpinned`, $\partial_z\mathbf{m}|_{\pm d/2} = 0$, $\kappa_n = n\pi/d$, $\kappa_n^{\mathrm{sq}} = +\kappa_n^2$):**

```{math}
:label: eq-ks-pnn-unpinned
P_{nn}^{\mathrm{unpinned}}(kd) = \frac{k^2}{k^2 + \kappa_n^2} - \frac{2}{1 + \delta_{n0}}\frac{k^4}{(k^2 + \kappa_n^2)^2\,kd}\left(1 - (-1)^n e^{-kd}\right)
```

- **Totally pinned (`diagonal_pinned`, $\mathbf{m}|_{\pm d/2} = 0$, $\kappa_n = (n+1)\pi/d$, $\kappa_n^{\mathrm{sq}} = +\kappa_n^2$):**

```{math}
:label: eq-ks-pnn-pinned
P_{nn}^{\mathrm{pinned}}(kd) = \frac{k^2}{k^2 + \kappa_n^2} + \frac{2 k \kappa_n^2}{d(k^2 + \kappa_n^2)^2}\left(1 - (-1)^{n+1} e^{-kd}\right)
```

- **Symmetric partial Rado–Weertman pinning (`diagonal_partial_pinning`, $\pm\partial_z\Phi_n + (K_s/A_{\mathrm{ex}})\Phi_n = 0$ at $z = \pm d/2$):** solves $u\tan u = \xi$ (even) or $-u\cot u = \xi$ (odd) with $\xi = K_s d / (2 A_{\mathrm{ex}})$ for bulk trigonometric modes ($\kappa_n = 2u/d$, $\kappa_n^{\mathrm{sq}} = +\kappa_n^2$), and $v\tanh v = -\xi$ ($n=0, \xi<0$) or $v\coth v = -\xi$ ($n=1, \xi<-1$) for surface-localized hyperbolic modes ($\kappa_n = 2v/d$, $\kappa_n^{\mathrm{sq}} = -\kappa_n^2$).

Under Fullmag's canonical plane wave $\exp(+i\omega t - i\mathbf{k}\cdot\mathbf{r})$ and DMI effective fields (`docs/physics/0404-interfacial-dmi.md`, `docs/physics/0405-bulk-dmi.md`), interfacial (Néel) $D_{\mathrm{ind}}$ and bulk (Bloch) $D_{\mathrm{bulk}}$ add the linear nonreciprocal shift:

```{math}
:label: eq-ks-dmi-shift
\Delta f_{\mathrm{DMI}}(\mathbf{k}) = \frac{\gamma}{2\pi}\frac{2 D_{\mathrm{ind}}}{M_s}\left(\hat{\mathbf{z}}\times\mathbf{m}_0\right)\cdot\mathbf{k} + \frac{\gamma}{2\pi}\frac{2 D_{\mathrm{bulk}}}{M_s}\left(\mathbf{m}_0\cdot\mathbf{k}\right)
```

The directional spin-wave group velocity along propagation angle $\varphi_k$ is:

```{math}
:label: eq-ks-group-velocity
v_g(k) = 2\pi\frac{\partial f_n(k\cos\varphi_k, k\sin\varphi_k)}{\partial k}
```

(symbols-and-si-units)=
## 3. Symbols and SI Units

| Symbol | Exact LaTeX Token | Scientific Meaning | SI Unit |
|---|---|---|---|
| $M_s$ | `M_s` | Saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $A_{\mathrm{ex}}$ | `A_{\mathrm{ex}}` | Isotropic exchange stiffness constant | $\mathrm{J\,m^{-1}}$ |
| $\gamma/(2\pi)$ | `\gamma/(2\pi)` | Reduced gyromagnetic ratio | $\mathrm{Hz\,T^{-1}}$ |
| $\mu_0$ | `\mu_0` | Vacuum magnetic permeability | $\mathrm{H\,m^{-1}}$ |
| $B_{\mathrm{ext}}$ | `B_{\mathrm{ext}}` | Static external magnetic induction magnitude | $\mathrm{T}$ |
| $\mathbf{B}_{\mathrm{ext}}$ | `\mathbf{B}_{\mathrm{ext}}` | Static external magnetic induction vector | $\mathrm{T}$ |
| $B_1$ | `B_1` | In-plane transverse stiffness field along y | $\mathrm{T}$ |
| $B_2$ | `B_2` | Out-of-plane transverse stiffness field along z | $\mathrm{T}$ |
| $B_{ab}$ | `B_{ab}` | Static tangent-plane stiffness field tensor component | $\mathrm{T}$ |
| $\mathbf{m}$ | `\mathbf{m}` | Unit magnetization direction vector | $1$ |
| $\mathbf{m}_0$ | `\mathbf{m}_0` | Static equilibrium unit magnetization vector | $1$ |
| $m_x$ | `m_x` | Magnetization x-component | $1$ |
| $m_y$ | `m_y` | Magnetization y-component | $1$ |
| $m_z$ | `m_z` | Magnetization z-component | $1$ |
| $\theta$ | `\theta` | Magnetization polar angle from film normal z | $\mathrm{rad}$ |
| $\phi$ | `\phi` | Magnetization in-plane azimuth angle from x | $\mathrm{rad}$ |
| $\theta_0$ | `\theta_0` | Equilibrium magnetization polar angle from z | $\mathrm{rad}$ |
| $\phi_0$ | `\phi_0` | Equilibrium magnetization azimuth angle from x | $\mathrm{rad}$ |
| $\theta_H$ | `\theta_H` | External field polar angle from film normal z | $\mathrm{deg}$ |
| $\phi_H$ | `\phi_H` | External field in-plane azimuth angle from x | $\mathrm{deg}$ |
| $N_x$ | `N_x` | Ellipsoidal demagnetization factor along x | $1$ |
| $N_y$ | `N_y` | Ellipsoidal demagnetization factor along y | $1$ |
| $N_z$ | `N_z` | Ellipsoidal demagnetization factor along z | $1$ |
| $K_{u,\parallel}$ | `K_{u,\parallel}` | In-plane uniaxial anisotropy energy density | $\mathrm{J\,m^{-3}}$ |
| $K_{u,\perp}$ | `K_{u,\perp}` | Perpendicular uniaxial anisotropy energy density | $\mathrm{J\,m^{-3}}$ |
| $E(\mathbf{m})$ | `E(\mathbf{m})` | Macrospin free-energy density | $\mathrm{J\,m^{-3}}$ |
| $E_{\theta\theta}$ | `E_{\theta\theta}` | Second polar derivative of free-energy density | $\mathrm{J\,m^{-3}}$ |
| $E_{\phi\phi}$ | `E_{\phi\phi}` | Second azimuthal derivative of free-energy density | $\mathrm{J\,m^{-3}}$ |
| $E_{\theta\phi}$ | `E_{\theta\phi}` | Mixed angular derivative of free-energy density | $\mathrm{J\,m^{-3}}$ |
| $\mathbf{e}_a$ | `\mathbf{e}_a` | Orthonormal tangent basis vector at equilibrium | $1$ |
| $\delta_{ab}$ | `\delta_{ab}` | Kronecker delta symbol | $1$ |
| $\mathbf{H}_{\mathrm{tan}}$ | `\mathbf{H}_{\mathrm{tan}}` | Riemannian tangent-plane energy Hessian | $\mathrm{J\,m^{-3}}$ |
| $f_{\mathrm{Kittel}}$ | `f_{\mathrm{Kittel}}` | Uniform saturated Kittel FMR frequency | $\mathrm{Hz}$ |
| $f_{\mathrm{SB}}$ | `f_{\mathrm{SB}}` | Smit-Beljers equilibrium FMR frequency | $\mathrm{Hz}$ |
| $\varepsilon$ | `\varepsilon` | Verba-Korber LLG precession ellipticity factor | $1$ |
| $d$ | `d` | Ferromagnetic film thickness along z | $\mathrm{m}$ |
| $\mathbf{k}$ | `\mathbf{k}` | In-plane spin-wave wavevector | $\mathrm{rad\,m^{-1}}$ |
| $k$ | `k` | In-plane spin-wave wavevector magnitude | $\mathrm{rad\,m^{-1}}$ |
| $\hat{\mathbf{k}}$ | `\hat{\mathbf{k}}` | Unit in-plane wavevector direction | $1$ |
| $\varphi_k$ | `\varphi_k` | In-plane wavevector propagation angle from x | $\mathrm{deg}$ |
| $n$ | `n` | Perpendicular standing spin-wave subband index | $1$ |
| $\kappa_n$ | `\kappa_n` | Quantized perpendicular spin-wave wavenumber | $\mathrm{rad\,m^{-1}}$ |
| $\kappa_n^{\mathrm{sq}}$ | `\kappa_n^{\mathrm{sq}}` | Signed squared perpendicular wavenumber | $\mathrm{rad^2\,m^{-2}}$ |
| $f_M$ | `f_M` | Characteristic magnetization frequency | $\mathrm{Hz}$ |
| $\alpha_{\mathrm{ex}}$ | `\alpha_{\mathrm{ex}}` | Squared exchange length | $\mathrm{m^2}$ |
| $P_{nn}(kd)$ | `P_{nn}(kd)` | Kalinikos-Slavin diagonal dipolar matrix element | $1$ |
| $F_{ab}$ | `F_{ab}` | Diagonal dipole-exchange dynamic stiffness matrix | $\mathrm{Hz}$ |
| $f_n(\mathbf{k})$ | `f_n(\mathbf{k})` | Spin-wave dispersion frequency of subband n | $\mathrm{Hz}$ |
| $D_{\mathrm{ind}}$ | `D_{\mathrm{ind}}` | Interfacial Dzyaloshinskii-Moriya interaction constant | $\mathrm{J\,m^{-2}}$ |
| $D_{\mathrm{bulk}}$ | `D_{\mathrm{bulk}}` | Bulk Dzyaloshinskii-Moriya interaction constant | $\mathrm{J\,m^{-2}}$ |
| $K_s$ | `K_s` | Symmetric surface pinning anisotropy constant | $\mathrm{J\,m^{-2}}$ |
| $\Delta f_{\mathrm{DMI}}$ | `\Delta f_{\mathrm{DMI}}` | Linear DMI nonreciprocal frequency shift | $\mathrm{Hz}$ |
| $v_g(k)$ | `v_g(k)` | Directional spin-wave group velocity | $\mathrm{m\,s^{-1}}$ |
| $\hat{\mathbf{z}}$ | `\hat{\mathbf{z}}` | Unit film normal vector | $1$ |

(assumptions-and-validity)=
## 4. Assumptions and Validity Domain

- **Macrospin ($k = 0$) uniformity (`fmr.kittel`):** Assumes spatially uniform magnetization equilibrium and excitation; non-uniform textures (vortices, skyrmions, domain walls) are classified as `incompatible`.
- **Ellipsoidal demagnetization (`fmr.kittel`):** $(N_x, N_y, N_z)$ is exact for ellipsoids and infinite thin films; finite non-ellipsoidal prisms are flagged as `approximation`.
- **Diagonal thin-film approximation (`dispersion.kalinikos_slavin`):** Assumes a laterally infinite film with uniform $(M_s, A_{\mathrm{ex}}, K_u, D)$ and neglects off-diagonal hybridization ($P_{nn'}, Q_{nn'}$ for $n \ne n'$). Thick films ($d > 80\,\mathrm{nm}$ with $k_{\max} d > 1$) where DE and PSSW subbands cross are flagged as `approximation`.
- **Low Gilbert damping:** Damping-induced frequency pull $\mathcal{O}(\alpha^2)$ is omitted; simulations with $\alpha > 0.1$ are flagged as `outside_validity_range`.
- **Fail-closed composition legality:**
  - In `fmr.kittel`, combining `uniform_saturated` with `oblique_field_tilt` or passing $B_{\mathrm{ext}} < 0$ is rejected; callers must select `smit_beljers_equilibrium`.
  - In `dispersion.kalinikos_slavin` v2.0.0 (`fullmag.analytical_model_contract.v2`), combining `surface_pinning_ks` with `diagonal_unpinned` or `diagonal_pinned` is rejected; callers must select `diagonal_partial_pinning`. Requesting `f0_scalar` evaluates the exact $k = 0$ fundamental standing mode frequency $f_0(0)$ (reducing identically to Equation {eq}`eq-smit-beljers-tangent` for unpinned spins), whereas incompatible output quantities such as `delta_f_of_f` or `core_orbit_xy_t` fail closed.

(python-api)=
## 5. Python API

The analytical model library is exposed under `fm.analysis.models` (backed by lightweight `_fullmag_analytical` via `pip install "fullmag[analytical]"` or via `api_base_url` against a running Fullmag API v2 server). Base wheel `fullmag-*-py3-none-any.whl` remains pure Python and raises `AnalyticalModelsUnavailableError` with installation instructions when `_fullmag_analytical` is absent and no `api_base_url` is supplied.

### Public Parameters

| Public Parameter | Type | Default | SI Unit | Validation Domain | Meaning | Backend Support | Provenance / IR Destination |
|---|---|---|---|---|---|---|---|
| `fmr.kittel.Ms` | `float` | `140000.0` | $\mathrm{A\,m^{-1}}$ | `1 <= Ms <= 3e6` | Saturation magnetization | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ms"]` |
| `fmr.kittel.gamma_over_2pi` | `float` | `28024951424.2` | $\mathrm{Hz\,T^{-1}}$ | `1e9 <= gamma_over_2pi <= 1e11` | Reduced gyromagnetic ratio | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["gamma_over_2pi"]` |
| `fmr.kittel.B_ext` | `float` | `0.1` | $\mathrm{T}$ | `-20 <= B_ext <= 20` | Static bias induction for f0_scalar | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["B_ext"]` |
| `fmr.kittel.Nx` | `float` | `0.0` | $1$ | `0 <= Nx <= 1` | Ellipsoidal demag factor Nx | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Nx"]` |
| `fmr.kittel.Ny` | `float` | `0.0` | $1$ | `0 <= Ny <= 1` | Ellipsoidal demag factor Ny | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ny"]` |
| `fmr.kittel.Nz` | `float` | `1.0` | $1$ | `0 <= Nz <= 1` | Ellipsoidal demag factor Nz | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Nz"]` |
| `fmr.kittel.Ku_in_plane` | `float` | `0.0` | $\mathrm{J\,m^{-3}}$ | `-5e6 <= Ku_in_plane <= 5e6` | In-plane uniaxial anisotropy along x | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ku_in_plane"]` |
| `fmr.kittel.Ku_perp` | `float` | `0.0` | $\mathrm{J\,m^{-3}}$ | `-5e6 <= Ku_perp <= 5e6` | Perpendicular uniaxial anisotropy along z | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ku_perp"]` |
| `fmr.kittel.field_polar_angle_deg` | `float` | `90.0` | $\mathrm{deg}$ | `0 <= field_polar_angle_deg <= 180` | External field polar angle from z | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["field_polar_angle_deg"]` |
| `fmr.kittel.field_azimuth_deg` | `float` | `0.0` | $\mathrm{deg}$ | `-180 <= field_azimuth_deg <= 180` | External field azimuth from x | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["field_azimuth_deg"]` |
| `dispersion.kalinikos_slavin.Ms` | `float` | `800000.0` | $\mathrm{A\,m^{-1}}$ | `1 <= Ms <= 3e6` | Film saturation magnetization | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ms"]` |
| `dispersion.kalinikos_slavin.Aex` | `float` | `1.3e-11` | $\mathrm{J\,m^{-1}}$ | `0 <= Aex <= 2e-10` | Exchange stiffness constant | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Aex"]` |
| `dispersion.kalinikos_slavin.gamma_over_2pi` | `float` | `28024951424.2` | $\mathrm{Hz\,T^{-1}}$ | `1e9 <= gamma_over_2pi <= 1e11` | Reduced gyromagnetic ratio | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["gamma_over_2pi"]` |
| `dispersion.kalinikos_slavin.B_ext` | `float` | `0.1` | $\mathrm{T}$ | `0 <= B_ext <= 20` | Static external bias induction magnitude | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["B_ext"]` |
| `dispersion.kalinikos_slavin.thickness_m` | `float` | `5e-08` | $\mathrm{m}$ | `2e-10 <= thickness_m <= 1e-3` | Ferromagnetic film thickness | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["thickness_m"]` |
| `dispersion.kalinikos_slavin.propagation_angle_deg` | `float` | `90.0` | $\mathrm{deg}$ | `-180 <= propagation_angle_deg <= 180` | In-plane propagation angle from x | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["propagation_angle_deg"]` |
| `dispersion.kalinikos_slavin.Ku_in_plane` | `float` | `0.0` | $\mathrm{J\,m^{-3}}$ | `-5e6 <= Ku_in_plane <= 5e6` | In-plane uniaxial anisotropy along x | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ku_in_plane"]` |
| `dispersion.kalinikos_slavin.Ku_perp` | `float` | `0.0` | $\mathrm{J\,m^{-3}}$ | `-5e6 <= Ku_perp <= 5e6` | Perpendicular uniaxial anisotropy along z | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ku_perp"]` |
| `dispersion.kalinikos_slavin.field_polar_angle_deg` | `float` | `90.0` | $\mathrm{deg}$ | `0 <= field_polar_angle_deg <= 180` | External field polar angle from z | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["field_polar_angle_deg"]` |
| `dispersion.kalinikos_slavin.field_azimuth_deg` | `float` | `0.0` | $\mathrm{deg}$ | `-180 <= field_azimuth_deg <= 180` | External field azimuth from x | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["field_azimuth_deg"]` |
| `dispersion.kalinikos_slavin.D_ind` | `float` | `0.0` | $\mathrm{J\,m^{-2}}$ | `-0.02 <= D_ind <= 0.02` | Interfacial DMI constant | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["D_ind"]` |
| `dispersion.kalinikos_slavin.D_bulk` | `float` | `0.0` | $\mathrm{J\,m^{-2}}$ | `-0.02 <= D_bulk <= 0.02` | Bulk DMI constant | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["D_bulk"]` |
| `dispersion.kalinikos_slavin.Ks_surf` | `float` | `0.0` | $\mathrm{J\,m^{-2}}$ | `-0.01 <= Ks_surf <= 0.01` | Surface pinning anisotropy constant | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ks_surf"]` |

### Complete Executable Example

```python
# %% [1] Import Fullmag analytical model library
import math
import fullmag as fm

# %% [2] Evaluate Kittel (1948) YIG thin-film FMR curve f(H) in SI units
kittel_preset = fm.analysis.models.load_preset("fmr.kittel", "kittel_1948_thin_film_in_plane")
kittel_res = fm.analysis.models.evaluate(
    "fmr.kittel",
    formulation=kittel_preset["formulation_id"],
    effects=kittel_preset["enabled_effects"],
    parameters=kittel_preset["parameters_si"],
    quantity="f_of_H",
    sampling={"axis_x": {"min": 0.01, "max": 0.5, "samples": 201}},
)

# %% [3] Evaluate Kalinikos-Slavin (1986) Permalloy 50 nm Damon-Eshbach f(k) & f(kx, ky)
ks_preset = fm.analysis.models.load_preset("dispersion.kalinikos_slavin", "ks_1986_py_50nm_de")
ks_1d = fm.analysis.models.evaluate(
    "dispersion.kalinikos_slavin",
    formulation=ks_preset["formulation_id"],
    effects=ks_preset["enabled_effects"],
    parameters=ks_preset["parameters_si"],
    quantity="f_of_k",
    sampling={
        "axis_x": {"min": -20e6, "max": 20e6, "samples": 201},
        "propagation_angle_rad": math.pi / 2.0,
        "max_modes": 2,
    },
)
ks_2d = fm.analysis.models.evaluate(
    "dispersion.kalinikos_slavin",
    formulation=ks_preset["formulation_id"],
    effects=ks_preset["enabled_effects"],
    parameters=ks_preset["parameters_si"],
    quantity="f_of_kx_ky",
    sampling={
        "axis_x": {"min": -20e6, "max": 20e6, "samples": 41},
        "axis_y": {"min": -20e6, "max": 20e6, "samples": 41},
    },
)

# %% [4] Inspect evaluated branches, stable IDs, and immutable provenance
b0 = ks_1d["payload"]["branches"][0]
print("Kittel:", kittel_res["provenance"]["model_id"], kittel_res["payload"]["branches"][0]["branch_id"])
print("KS:", ks_1d["provenance"]["model_id"], b0["branch_id"], b0["mode_id"], b0["sample_ids"][0])
print("KS 2D grid points:", len(ks_2d["payload"]["grids"][0]["z_si"]))
```

(problem-ir)=
## 6. ProblemIR and Scientific Provenance Contract

Analytical reference evaluations do not mutate solver `ProblemIR`; instead, every evaluation, fit, validation, and pinned `Analyze` reference emits a self-contained `ScientificModelProvenance` record together with stable `branch_id`, `mode_id`, and `sample_ids` stored in `ScenePostprocessingDefinition.analytical_refs[].pinned_snapshot`:

```json
{
  "contract_version": "fullmag.analytical_model_contract.v2",
  "model_id": "dispersion.kalinikos_slavin",
  "model_version": "2.0.0",
  "implementation_version": "fullmag-analytical-models/0.2.0",
  "formulation_id": "diagonal_unpinned",
  "enabled_effects": ["dipole_exchange"],
  "effective_parameters_si": {
    "Aex": 1.3e-11,
    "B_ext": 0.1,
    "D_bulk": 0.0,
    "D_ind": 0.0,
    "Ks_surf": 0.0,
    "Ku_in_plane": 0.0,
    "Ku_perp": 0.0,
    "Ms": 800000.0,
    "field_azimuth_deg": 0.0,
    "field_polar_angle_deg": 90.0,
    "gamma_over_2pi": 28024951424.2,
    "propagation_angle_deg": 90.0,
    "thickness_m": 5e-08
  },
  "implementation_validation_status": "verified_publication_reproduction",
  "applicability_status": "unknown",
  "input_sha256": "<64-hex-sha256>"
}
```

(round-trip-and-failure-semantics)=
## 7. Round-Trip and Failure Semantics

- **Requested intent vs. resolved execution:** Callers specify requested intent (`model_id`, `formulation_id`, `enabled_effects`, `parameters_si`, `quantity`, `sampling`); resolved execution records the exact normalized `enabled_effects`, effective SI parameters (with explicit defaults filled), `model_version`, `implementation_version`, and SHA-256 `input_sha256` inside `ScientificModelProvenance`.
- **Unsupported combinations:** Unknown formulations, unknown effects, mathematically forbidden combinations (`uniform_saturated` + `oblique_field_tilt`, `diagonal_unpinned`/`diagonal_pinned` + `surface_pinning_ks`), or unsupported output quantities (`delta_f_of_f` on `dispersion.kalinikos_slavin`) fail closed with HTTP `400 Bad Request` / Python `ValueError` and an explicit physical remediation message.
- **Fail-closed restoration and contract versioning (`fullmag.analytical_model_contract.v2`):** Both `fmr.kittel@2.0.0` (canonical Verba–Körber ellipticity $\varepsilon \ge 1$) and `dispersion.kalinikos_slavin@2.0.0` (SI schema `thickness_m`, `D_ind`, `Ks_surf`, plus $k = 0$ `f0_scalar`) carry `contract_version = "fullmag.analytical_model_contract.v2"`. Saved `1.0.0` records are inspected by `assess_saved_model_record` across SQLite `My Models`, project/scene files, `.fullmag-analysis.json` sidecars, and Python `fm.analysis.models.inspect_saved_record`: proven mathematically equivalent subsets migrate explicitly, whereas ambiguous legacy records (such as `fmr.kittel@1.0.0` `ellipticity_of_H` or legacy `3241` `dispersion.kalinikos_slavin@1.0.0` with `pinning_parameter` / `D_int`), unknown model IDs, or unrecognized contract versions are classified `blocked_read_only` (preserving original configuration and saved results read-only without substituting defaults or another model).
- **Validation errors:** Non-finite numbers, unknown parameter keys, out-of-range SI values, negative `B_ext` in `uniform_saturated`, mismatched `sample_ids` lengths, unknown `branch_id`/`mode_id` fit/validate selectors, or empty/mismatched `x_si`/`y_si` arrays fail closed with deterministic validation errors before evaluation or fitting.
- **Pinned result immutability:** Pinned analytical overlays preserve `model_version`, `implementation_version`, `effective_parameters_si`, `branch_id`, `mode_id`, `sample_ids`, and `input_sha256` so library updates never silently rewrite historical project results (ADR 0083 & ADR 0096).

(discrete-realization)=
## 8. Discrete Realization

- **`fmr.kittel` (`uniform_saturated` & `smit_beljers_equilibrium`):** IEEE-754 `f64` closed-form arithmetic in `evaluate_uniform_saturated`, or multi-start Riemannian Newton / steepest-descent minimization on $S^2$ (8 deterministic initial seeds, convergence $\|\nabla_{\mathrm{tan}} E\| \le 10^{-13}\cdot E_{\mathrm{scale}}$) followed by exact $2\times 2$ orthonormal tangent-plane Hessian determinant & Verba–Körber ellipticity in `evaluate_smit_beljers`.
- **`dispersion.kalinikos_slavin`:** Solves global thin-film macrospin equilibrium on $S^2$ in `solve_thin_film_equilibrium`; evaluates exact analytical `P_nn(kd)` in `kalinikos_slavin_p_nn` (using 5th-order Taylor expansion for $P_{00}(kd)$ when $kd < 10^{-4}$ and 56–64 step bisection for partial Rado–Weertman roots); evaluates Equation {eq}`eq-ks-diagonal-dispersion` in `evaluate_ks_diagonal_hz`; computes directional group velocity $v_g(k) = 2\pi\,\partial f/\partial k$ in `evaluate_ks_group_velocity_m_per_s` with one-sided differences near $k = 0$ to preserve the non-zero dipolar cusp slope.
- **Bounded Fitting (`run_model_fit`):** Damped Levenberg–Marquardt with central finite-difference scaled Jacobian, explicit `branch_id`/`mode_id` branch selection, 1:1 `sample_ids` preservation, box clamping to `[lower_bound_si, upper_bound_si]`, and asymptotic covariance standard errors $\sigma_j = \sqrt{[(J^\top J)^{-1}]_{jj} s^2}$.

(implementation-mapping)=
## 9. Implementation Mapping

- Kittel / Smit–Beljers core: `crates/fullmag-analytical-models/src/models/fmr/kittel.rs` (`KittelModel`, `evaluate_uniform_saturated`, `evaluate_smit_beljers`, `free_energy_density`).
- Kalinikos–Slavin diagonal core: `crates/fullmag-analytical-models/src/models/dispersion/kalinikos_slavin.rs` (`KalinikosSlavinModel`, `solve_thin_film_equilibrium`, `kalinikos_slavin_p_nn`, `evaluate_ks_diagonal_hz`, `evaluate_ks_group_velocity_m_per_s`).
- Fitting & validation engine: `crates/fullmag-analytical-models/src/fitting.rs` (`run_model_fit`, `run_model_validate`).
- Registry, quantities, restoration & legality checks: `crates/fullmag-analytical-models/src/manifest.rs` (`AnalyticalModelManifest`), `crates/fullmag-analytical-models/src/quantities.rs` (`EvaluatedBranch`, `EvaluatedGrid2D`), `crates/fullmag-analytical-models/src/registry.rs` (`AnalyticalModelRegistry`), `crates/fullmag-analytical-models/src/restoration.rs` (`assess_saved_model_record`).
- Lightweight PyO3 & Python API: `crates/fullmag-analytical-py/src/lib.rs` (`evaluate_json`), `packages/fullmag-py/src/fullmag/analysis/models/__init__.py` (`evaluate`, `fit`, `validate`).
- HTTP API v2 & SQLite `My Models`: `crates/fullmag-api/src/router_v2/handlers/analytical_models.rs` (`evaluate_analytical_model`), `crates/fullmag-workspace/src/analytical_model_catalog.rs` (`AnalyticalModelLibraryStore`).

(validation)=
## 10. Validation

- **Kittel (1948) & Smit–Beljers (1955):** `kittel_1948_thin_film_matches_closed_form_to_machine_precision` ($< 10^{-12}$ rel. error), `smit_beljers_1955_preset_matches_independent_reference_points` ($< 10^{-9}$), `smit_beljers_matches_kittel_in_plane_and_perpendicular_limits` ($< 10^{-11}$), and `ellipticity_matches_between_kittel_and_smit_beljers_for_positive_and_negative_meff` ($< 10^{-11}$).
- **Kalinikos–Slavin (1986) & Moon et al. (2013):** `all_ks_publication_presets_match_expected_reference_points` (DE, BV, OOP FVMSW, and Pt/CoFeB iDMI to $< 10^{-10}$), `p_nn_matches_direct_2d_quadrature_for_unpinned_and_pinned` ($< 5\times 10^{-6}$ against 400-point 2D numerical quadrature + partial Rado–Weertman convergence to unpinned/pinned limits), `k_zero_limit_matches_kittel_fmr_to_machine_precision` ($< 10^{-11}$), `surface_2d_fvmsw_is_isotropic_and_inplane_shows_de_bv_anisotropy`, and `group_velocity_is_positive_for_de_and_negative_for_low_k_bv`.
- **Composition legality, branch-scoped fitting & applicability:** `forbidden_combination_uniform_saturated_plus_oblique_tilt_is_rejected`, `uniform_saturated_rejects_negative_b_ext_fail_closed`, `forbidden_surface_pinning_composition_and_unsupported_f0_are_rejected`, `bounded_fit_recovers_ms_and_pma_from_synthetic_fmr_data`, `bounded_fit_recovers_aex_and_dind_on_selected_branch_with_sample_ids`, and `applicability_flags_thick_film_hybridization_and_omitted_dmi`.
- **Contract restoration & legacy compatibility (`restoration.rs`):** `unknown_model_and_unknown_contract_are_blocked_without_substitution`, `kittel_v1_migrates_f_of_h_and_blocks_ambiguous_ellipticity`, `kalinikos_slavin_v1_distinguishes_3255_3241_proven_and_3241_ambiguous_records`, and `proven_3241_ks_migrations_match_closed_form_equations_to_1e_11` ($< 10^{-11}$ rel. error).
- **Python packaging, offline error & API v2 ↔ PyO3 parity:** `test_clear_actionable_error_when_native_extension_absent`, `test_kittel_f0_scalar_vs_f_of_h_units_and_composition_legality`, `test_kalinikos_slavin_presets_2d_surface_vg_and_python_reproduction`, `test_saved_record_inspection_and_fail_closed_restoration`, and `test_api_v2_and_pyo3_numerical_parity` (`rtol = 1e-12, atol = 1e-15`).

(limitations)=
## 11. Limitations

- `fmr.kittel` v2.0.0 omits cubic magnetocrystalline anisotropy, higher-order uniaxial $K_{u2}$, and $\mathcal{O}(\alpha^2)$ Gilbert frequency pull.
- `dispersion.kalinikos_slavin` v2.0.0 implements the diagonal approximation; off-diagonal DE–PSSW mode hybridization ($P_{nn'}, Q_{nn'}$ avoided crossings in thick films) requires `dispersion.kalinikos_slavin_matrix`.
- Both models neglect finite lateral confinement (waveguide width quantization) and bulk-DMI top/bottom boundary twist.

(scientific-bibliography)=
## 12. Scientific Bibliography

1. C. Kittel, *On the Theory of Ferromagnetic Resonance Absorption*, Physical Review **73**, 155–161 (1948). DOI: [10.1103/PhysRev.73.155](https://doi.org/10.1103/PhysRev.73.155).
2. J. Smit and H. G. Beljers, *Ferromagnetic resonance absorption in $\mathrm{BaFe_{12}O_{19}}$, a highly anisotropic crystal*, Philips Research Reports **10**, 113–130 (1955).
3. B. A. Kalinikos and A. N. Slavin, *Theory of dipole-exchange spin wave spectrum for ferromagnetic films with mixed exchange boundary conditions*, Journal of Physics C: Solid State Physics **19**, 7013–7033 (1986). DOI: [10.1088/0022-3719/19/35/014](https://doi.org/10.1088/0022-3719/19/35/014).
4. J.-H. Moon, S.-M. Seo, K.-J. Lee, K.-W. Kim, J. Ryu, H.-W. Lee, R. D. McMichael, and M. D. Stiles, *Spin-wave propagation in the presence of interfacial Dzyaloshinskii–Moriya interaction*, Physical Review B **88**, 184404 (2013). DOI: [10.1103/PhysRevB.88.184404](https://doi.org/10.1103/PhysRevB.88.184404).
5. R. Verba, V. Tiberkevich, and A. Slavin, *Damping of linear spin-wave modes in magnetic nanostructures: Local, nonlocal, and coordinate-dependent damping*, Physical Review B **98**, 104408 (2018). DOI: [10.1103/PhysRevB.98.104408](https://doi.org/10.1103/PhysRevB.98.104408).

(source-code-index)=
## 13. Source-Code Index

| Claim / Equation | Repository Path | Stable Symbol | Responsibility | Lane | Tests | Status |
|---|---|---|---|---|---|---|
| `eq-kittel-free-energy` | `crates/fullmag-analytical-models/src/models/fmr/kittel.rs` | `free_energy_density` | Macrospin Zeeman + demag + uniaxial free energy | Reference (all lanes) | `free_energy_helper_is_consistent_with_equilibrium` | verified |
| `eq-kittel-uniform-fmr`, `eq-kittel-ellipticity` | `crates/fullmag-analytical-models/src/models/fmr/kittel.rs` | `evaluate_uniform_saturated` | Closed-form Kittel FMR and Verba–Körber ellipticity | Reference (all lanes) | `kittel_1948_thin_film_matches_closed_form_to_machine_precision` | verified |
| `eq-smit-beljers-fmr`, `eq-smit-beljers-tangent` | `crates/fullmag-analytical-models/src/models/fmr/kittel.rs` | `evaluate_smit_beljers` | Riemannian $S^2$ minimization & tangent Hessian FMR | Reference (all lanes) | `smit_beljers_1955_preset_matches_independent_reference_points` | verified |
| Thin-film equilibrium | `crates/fullmag-analytical-models/src/models/dispersion/kalinikos_slavin.rs` | `solve_thin_film_equilibrium` | Coordinate-free Smit–Beljers equilibrium for arbitrary tilt | Reference (all lanes) | `k_zero_limit_matches_kittel_fmr_to_machine_precision` | verified |
| `eq-ks-pnn-unpinned`, `eq-ks-pnn-pinned` | `crates/fullmag-analytical-models/src/models/dispersion/kalinikos_slavin.rs` | `kalinikos_slavin_p_nn` | Exact diagonal dipolar matrix element $P_{nn}(kd)$ & Rado–Weertman roots | Reference (all lanes) | `p_nn_matches_direct_2d_quadrature_for_unpinned_and_pinned` | verified |
| `eq-ks-diagonal-dispersion`, `eq-ks-dmi-shift` | `crates/fullmag-analytical-models/src/models/dispersion/kalinikos_slavin.rs` | `evaluate_ks_diagonal_hz` | Diagonal dipole–exchange frequency $f_n(\mathbf{k})$ with iDMI/bDMI | Reference (all lanes) | `all_ks_publication_presets_match_expected_reference_points` | verified |
| `eq-ks-group-velocity` | `crates/fullmag-analytical-models/src/models/dispersion/kalinikos_slavin.rs` | `evaluate_ks_group_velocity_m_per_s` | Directional spin-wave group velocity $v_g(k)$ | Reference (all lanes) | `group_velocity_is_positive_for_de_and_negative_for_low_k_bv` | verified |
| Bounded Fit & Validate | `crates/fullmag-analytical-models/src/fitting.rs` | `run_model_fit` | Branch-scoped bounded Levenberg–Marquardt fitting | Reference (all lanes) | `bounded_fit_recovers_aex_and_dind_on_selected_branch_with_sample_ids` | verified |
| Python `fm.analysis.models` | `packages/fullmag-py/src/fullmag/analysis/models/__init__.py` | `evaluate` | Public Python entry point backed by `_fullmag_analytical` or API v2 | Reference (all lanes) | `test_kalinikos_slavin_presets_2d_surface_vg_and_python_reproduction` | verified |
| API v2 Evaluate Route | `crates/fullmag-api/src/router_v2/handlers/analytical_models.rs` | `evaluate_analytical_model` | Sessionless HTTP v2 evaluation endpoint | Reference (all lanes) | `analytical_model_evaluate_fit_validate_routes_work_without_live_session` | verified |
| Contract Restoration | `crates/fullmag-analytical-models/src/restoration.rs` | `assess_saved_model_record` | Fail-closed saved model compatibility assessment and proven v1 migration | Reference (all lanes) | `proven_3241_ks_migrations_match_closed_form_equations_to_1e_11` | verified |
