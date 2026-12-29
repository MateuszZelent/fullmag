---
title: Analytical Cases
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-validation-analytical-cases)=
# Analytical Cases

Start with a case where you know the expected answer. Each comparison
gives the model assumptions, the reference value and the error or target
tolerance. Check the coverage table before applying a result to another
device.

## Aharoni (1998) exact rectangular prism demagnetization benchmark

For a uniformly magnetized rectangular ferromagnetic prism of dimensions $L_x \times L_y \times L_z$,
Aharoni's closed-form demagnetizing factors $(N_x, N_y, N_z)$ determine the exact magnetostatic
self-energy:

```{math}
:label: eq-validation-aharoni-energy
E_{\mathrm{demag}}^{\mathrm{Aharoni}}
= \frac{1}{2}\mu_0 M_s^2 V \bigl(N_x m_x^2 + N_y m_y^2 + N_z m_z^2\bigr),
\qquad
N_x + N_y + N_z = 1.
```

Here $V=L_xL_yL_z$ is the prism volume, $m_i$ is the component of the unit magnetization
along axis $i$, and $N_i$ is the dimensionless demagnetizing factor for that axis. The sum
of the three factors is one. The expression gives the total magnetostatic self-energy for
uniform magnetization.


FullMag benchmarks a $300 \times 300 \times 5\;\mathrm{nm}$ Permalloy thin film with
$M_s = 800\;\mathrm{kA\,m^{-1}}$, $A_{\mathrm{ex}} = 13\;\mathrm{pJ\,m^{-1}}$
(exchange length $\ell_{\mathrm{ex}} = \sqrt{2 A_{\mathrm{ex}} / (\mu_0 M_s^2)} \approx 5.69\;\mathrm{nm}$),
and uniform normalized initial magnetization
$\mathbf{m}_0 = (1, 0.1, 0)/\lVert (1, 0.1, 0) \rVert_2$. The exact Aharoni demagnetizing factors
are $N_x = N_y = 0.02560212$ and $N_z = 0.94879577$, yielding:

```{math}
:label: eq-validation-aharoni-reference-value
E_{\mathrm{demag}}^{\mathrm{Aharoni}} = 4.632850 \times 10^{-18}\;\mathrm{J}.
```

Measured November 2026 results (`double` FP64 in FullMag, `float32` in MuMax3 3.12) across FDM and
FEM discretizations using
[`scripts/benchmarks/relax_film_compare_case.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/scripts/benchmarks/relax_film_compare_case.py):

| Code / discretization | Mesh / grid | Demag potential DOFs | Uniform $E_{\mathrm{demag}}$ [$\mathrm{J}$] | Relative error vs Aharoni |
|---|---|---:|---:|---:|
| **Analytical Aharoni (1998)** | Exact $300\times 300\times 5\;\mathrm{nm}$ prism | — | $4.632850 \times 10^{-18}$ | $0.00\%$ |
| **FullMag FDM GPU** (FP64 Newell FFT) | $120 \times 120 \times 2$ ($2.5\;\mathrm{nm}$) | $28\,800$ cells | $4.632850 \times 10^{-18}$ | $-6 \times 10^{-7}\%$ ($-6 \times 10^{-9}$) |
| **MuMax3 3.12** (`DemagAccuracy = 6`, default) | $120 \times 120 \times 2$ ($2.5\;\mathrm{nm}$) | $28\,800$ cells | $4.610057 \times 10^{-18}$ | $-0.49\%$ (`-0.33%` / `-0.25%` / `-0.18%` at acc `8` / `10` / `12`) |
| **FullMag FEM `pure_prism_p2` `L=2`** ($h = 5.0\;\mathrm{nm}$) | $91\,238$ nodes, $172\,188$ `prism6` | $709\,253$ ($P_2$) | $4.605080 \times 10^{-18}$ | $-0.60\%$ |
| **FullMag FEM `tet P2`** ($h = 2.5\;\mathrm{nm}$) | $487\,736$ nodes, $3.1\times 10^6$ `tet4` | $4\,082\,076$ ($P_2$) | $4.603813 \times 10^{-18}$ | $-0.63\%$ |
| **FullMag FEM `pure_prism_p2` `L=1`** ($h = 5.0\;\mathrm{nm}$) | $76\,832$ nodes, $143\,490$ `prism6` | $594\,239$ ($P_2$) | $4.595727 \times 10^{-18}$ | $-0.80\%$ |
| **FullMag FEM `mixed prism P1` `L=2`** ($h = 2.5\;\mathrm{nm}$) | $54\,016$ nodes, $159\,714$ mixed cells | $54\,016$ ($P_1$) | $3.429791 \times 10^{-18}$ | $-25.97\%$ |
| **FullMag FEM `mixed prism P1` `L=1`** ($h = 2.5\;\mathrm{nm}$) | $36\,576$ nodes, $123\,796$ mixed cells | $36\,576$ ($P_1$) | $3.237685 \times 10^{-18}$ | $-30.11\%$ |
| **FullMag FEM `mixed prism P1` `L=1`** ($h = 5.0\;\mathrm{nm}$) | $10\,896$ nodes | $10\,896$ ($P_1$) | $3.116337 \times 10^{-18}$ | $-32.73\%$ |

The Aharoni benchmark demonstrates two key discretization facts:

1. FullMag's analytic Newell demagnetizing tensor on FDM reproduces the exact rectangular prism
   energy to $-6 \times 10^{-7}\%$ (a relative difference of about $6 \times 10^{-9}$), whereas MuMax3's numerical quadrature
   converges monotonically toward Aharoni as `DemagAccuracy` increases.
2. On thin films ($L_z \ll L_x, L_y$), first-order scalar-potential FEM (`mixed prism P1`)
   underestimates $E_{\mathrm{demag}}$ by $26\%\text{–}33\%$, whereas pure extruded prismatic meshes
   with quadratic scalar potential (`pure_prism_p2`, $H^1$ wedge order 2) reach $-0.60\%$ at
   $L = 2$, $h = 5.0\;\mathrm{nm}$ — slightly closer to Aharoni than tetrahedral $P_2$ (`-0.63%`)
   with $5.76\times$ fewer potential DOFs. See {doc}`fem-fdm-comparison` for the corresponding
   relaxed-state cross-backend energies.

## Exchange sinusoidal mode

A helical sinusoidal magnetization $\mathbf{m}(x) = (0, \cos(kx), \sin(kx))$ with wave number
$k = 2\pi / \lambda$ has a closed-form exchange effective field and total exchange energy:

```{math}
:label: eq-validation-exchange-sinusoidal
\mathbf{H}_{\mathrm{ex}} = \frac{2 A_{\mathrm{ex}}}{\mu_0 M_s} \nabla^2 \mathbf{m}
= -\frac{2 A_{\mathrm{ex}}}{\mu_0 M_s} k^2 \mathbf{m},
\qquad
E_{\mathrm{ex}} = A_{\mathrm{ex}} k^2 V.
```

The spatial Laplacian of this helix is $-k^2\mathbf{m}$, so the exchange field points
opposite to the local magnetization. The energy increases with $k^2$ and with the magnetic
volume $V$. Here $\lambda$ is the helix wavelength.


The FEM acceptance gate is scripted in
[`tests/fem_exchange_validation/sinusoidal_mode.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/fem_exchange_validation/sinusoidal_mode.py)
($200 \times 20 \times 10\;\mathrm{nm}$ box, $\lambda = 100\;\mathrm{nm}$, $h_{\max} \in \{16, 12, 8\}\;\mathrm{nm}$).

- **Criterion** — recovered $\max\lVert \mathbf{H}_{\mathrm{ex}} \rVert$ agrees with the analytic
  Laplacian within $25\%$ on the finest mesh, and $E_{\mathrm{ex}}$ converges to
  $A_{\mathrm{ex}} k^2 V$ within $8\%$ under mesh refinement.
- **Status** — scripted; the representative finest-mesh stage materializes and runs on the managed
  FEM CPU path (`fem_cpu_native`), while the full Python CSV refinement sweep requires a PyO3
  `_fullmag_core` built with MFEM/libCEED and remains unverified.

## Uniformly magnetized sphere

A uniformly magnetized sphere of radius $R$ has isotropic demagnetizing factor $N = 1/3$, uniform
interior field $\mathbf{H}_{\mathrm{demag}} = -(M_s / 3)\mathbf{m}$, and exact demagnetizing energy
$E_{\mathrm{demag}} = \frac{1}{6}\mu_0 M_s^2 V$ ($V = \frac{4}{3}\pi R^3$). The FEM Poisson gate is
[`tests/fem_demag_validation/sphere_validation.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/fem_demag_validation/sphere_validation.py)
($R = 50\;\mathrm{nm}$, $h_{\max} \in \{12, 8, 6, 4\}\;\mathrm{nm}$, comparing `poisson_robin` and
`poisson_dirichlet`), and the body-only Fredkin–Koehler FEM/BEM counterpart is scripted in
[`tests/fem_demag_validation/fem_bem_body_validation.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/fem_demag_validation/fem_bem_body_validation.py).

- **Criterion** — interior $\mathbf{H}_{\mathrm{demag}} \approx -(M_s/3)\mathbf{m}$ and effective
  $N = 2 E_{\mathrm{demag}} / (\mu_0 M_s^2 V)$ converges to $1/3$ under refinement.
- **Status** — scripted; requires the MFEM/libCEED/hypre runtime for the full refinement CSV sweep.

## Osborn ellipsoid demagnetization factors

For a uniformly magnetized ellipsoid with semi-axes $(a, b, c)$ magnetized along each principal
axis $i \in \{x, y, z\}$, the interior demagnetizing field follows $H_{\mathrm{demag}, i} = -N_i M_s$
where $(N_x, N_y, N_z)$ are Osborn's closed-form demagnetizing factors ($N_x + N_y + N_z = 1$). The
gate is
[`tests/fem_demag_validation/ellipsoid_validation.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/fem_demag_validation/ellipsoid_validation.py)
(sphere, prolate, oblate, and general triaxial shapes at $h_{\max} = 6\;\mathrm{nm}$).

- **Criterion** — per-axis effective demagnetization factors agree with Osborn within $10\%$ and
  sum to $1$ within $0.15$ per shape.
- **Status** — scripted; requires the MFEM/libCEED/hypre runtime.

## Macrospin LLG, STT, DMI, and thermal checkpoints

Local native C++ contract executables constrain the discrete field, torque, and energy-derivative
signs independently of full mesh sweeps:

- **Damping-only macrospin LLG** (`fem_llg_rhs_contract`): verifies Gilbert-form RHS ownership,
  nodewise damping, and monotonic energy decrease under damping-only relaxation.
- **Directed CPP spin-transfer torque** (`fem_stt_contract`): verifies Slonczewski macrospin
  precession sign and Zhang–Li additive-RHS normalization.
- **Interfacial and bulk DMI weak-residual derivative** (`fem_dmi_weak_residual`, `fem_dmi_contract`):
  verifies finite-difference directional energy derivative agreement, chirality, spiral-pitch sign,
  natural-boundary tilt, and oblique interface normals (supplemented on GPU by the 15-configuration
  CSR DMI parity benchmark on {doc}`cpu-gpu-parity`).
- **Brown thermal variance scaling** (`fem_thermal_brown_contract`): verifies $\sigma_{\mathrm{th}} \propto (V_i \Delta t)^{-1/2}$
  scaling, deterministic seeded replay at accepted $(t, \Delta t)$, and nonmagnetic zeroing, while
  full long-run Boltzmann macrospin equilibrium statistics remain unverified.

## Modal Kittel and Kalinikos–Slavin analytical validation

Check both the residual of the coupled magnetic and potential equations
and the difference between the computed frequency and the analytical
prediction. A small residual alone cannot detect an unsuitable physical
model.

- **Uniform-mode ($\mathbf{k} = \mathbf{0}$) Kittel bias-field sweeps** (`K0KittelFieldSweepValidation`):
  validates computed FMR eigenfrequencies across $\ge 3$ static bias fields against the isotropic
  Larmor ($f_{\mathrm{Larmor}}$), laterally periodic thin-film ($f_{\mathrm{film}}$), or triaxial
  ellipsoidal ($f_{\mathrm{demag}}$) Kittel formulas.
- **Dipole-exchange thin-film dispersion ($n = 0$)** (`ThinFilmDEBVDispersionValidation`,
  `analytic_model="kalinikos_slab_n0"`): validates tracked Damon–Eshbach ($\mathbf{k} \perp \mathbf{m}_0$,
  positive initial slope) and backward-volume ($\mathbf{k} \parallel \mathbf{m}_0$, negative initial
  slope) branches against the unpinned Kalinikos–Slavin slab dispersion up to
  $k \le 3 \times 10^6\;\mathrm{rad\,m^{-1}}$ and $f \le 5\;\mathrm{GHz}$.

Full governing equations, parameter tables, coupled $(q, \phi)$ residual formulas, and Python
examples are documented on {doc}`../numerical-methods/eigensolvers/modal-validation`.

## Quasistatic and full-wave FIT antenna and surface gap-port contracts

For microwave-antenna excitation studies, FullMag maintains a **research-only CPU double**
orthogonal Finite Integration Technique (FIT) electromagnetic reference with resistive surface
gap-port excitation (peak phasors with time convention $e^{i\omega t}$):

```{math}
:label: eq-validation-fit-gap-port
\mathbf{n} \times \mathbf{H} = -Y_s \mathbf{E}_t + 2 Y_s E_{\mathrm{inc}}\mathbf{d},
\qquad
R_s = \frac{N R w}{\ell},
\qquad
Y_s = R_s^{-1},
\qquad
E_{\mathrm{inc}} = \frac{\sqrt{2 R P_{\mathrm{inc}}}}{\ell} e^{i\phi},
```

where $N$ rectangular patches of length $\ell$ along drive direction $\mathbf{d}$ and transverse
width $w$ form a port of total resistance $R$ driven with incident time-average power
$P_{\mathrm{inc}}$. On a rectangular face with grid spacings $(\Delta y, \Delta z)$, exact
piecewise-linear edge integration yields the symmetric positive-definite surface conductance block:

```{math}
:label: eq-validation-fit-gap-discrete
M_y = \frac{Y_s \Delta z}{6 \Delta y}
\begin{pmatrix}
2 & 1 \\
1 & 2
\end{pmatrix},
\qquad
b_y = Y_s E_{\mathrm{inc}} d_y \Delta z.
```

In the surface condition, $\mathbf{n}$ is the outward unit normal, $\mathbf{E}_t$ is
the tangential electric field, and $\mathbf{H}$ is the magnetic field. The incident
electric-field phasor $E_{\mathrm{inc}}$ has phase $\phi$, and $Y_s$ is the sheet
admittance. In the discrete block, $M_y$ contributes to the surface conductance matrix
and $b_y$ is the drive contribution along $y$, with $d_y$ the corresponding component
of the unit drive direction.


Analytical validation gates implemented in
[`scripts/test_rf_fit_surface_gap_port.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/scripts/test_rf_fit_surface_gap_port.py)
against
[`scripts/rf_fit_surface_gap_port.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/scripts/rf_fit_surface_gap_port.py#L40)
and
[`scripts/rf_fit_reference.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/scripts/rf_fit_reference.py#L212):

- **Nonuniform patch normalization and polarity**: verifies sheet admittance, resistance split
  across branches, symmetric positive semidefiniteness, zero-drive passivity, and exact sign
  reversal under opposite patch orientations.
- **Matched and mismatched analytical TEM waveguide ($1\;\mathrm{GHz}$ vacuum)**: verifies complex
  voltage phase, spatial profile, algebraic relative residual $< 10^{-11}$, and exact power
  conservation (`power_source_w == power_surface_w` within relative tolerance $10^{-11}$).

The full-wave FIT surface gap-port solver is a CPU FP64 research script.
It has no public study stage or GPU implementation. Comparison with Palace
or CST and mesh refinement are still open. The separate quasistatic
`antenna_source_k_spectrum` calculation has an FEM CPU reference implementation.

## Magnetoelastic and pure-phonon analytical benchmarks (`G1`–`G8` and `elastic_only`)

FullMag checks its bidirectional magnetoelastic solver and zero-magnet pure-phonon (`elastic_only`)
mode against closed-form continuum oracles across all four FP64 execution lanes (`FDM CPU`,
`FDM GPU`, `FEM CPU`, `FEM GPU`, RTX 4080 SUPER `sm_89`):

| Benchmark | Closed-form analytical oracle | Worst measured error across verified lanes |
|---|---|---|
| **G1** Variational FD & free cube | Exact derivatives across cubic, hexagonal ($B_4$), trigonal $3m$, Bond $SO(3)$, Melcher $\mathcal{O}(\omega^2)$; free cube $\varepsilon_{xx} = +\lambda_{100}$ | FD `5.91e-10` ($< 10^{-9}$); cube excess $\le 8.92\times 10^{-30}$ |
| **G2** Flauger $\mathrm{Ni}/\mathrm{Al}$ bilayer & cantilever | $\partial_x u_x = -4.48228\times 10^{-6}$, $\boldsymbol{\sigma}^{\mathrm{tot}}_{\mathrm{Ni}} = (0, +0.443746, -2.971754)\,\mathrm{MPa}$; $L/t = 33$ bimorph cantilever | Ni/Al $< 9.10\times 10^{-14}$ on all 4 lanes; `Prism6` rank `12`, deflection `0.850%` |
| **G3** Rayleigh SAW, Thomsen pulse & oblique PML/ABL | $\mathrm{SiO}_2$ $v_R = 3410.84\,\mathrm{m\,s^{-1}}$, trigonal $3m$ $\mathrm{YZ\text{-}LiNbO}_3$ $v_R = 3389.88\,\mathrm{m\,s^{-1}}$; bipolar inversion; $R < 10^{-3}$ at $0^\circ, 30^\circ, 60^\circ$ | SAW `0.131%` / `0.013%` (IDT TD `0.466%`); PML `1.62e-5` (FDM), `2.41e-4`–`5.45e-4` (FEM) |
| **G4** YIG Turov–Shavrov gap | `stress_free`: $36.040 / 17.704\,\mathrm{A\,m^{-1}}$ ($[001]$/$[111]$); `clamped`: $8.535 / 36.040\,\mathrm{A\,m^{-1}}$ | Static $< 2.27\times 10^{-8}$; TD FMR `1.99e-6`; 5-lane $1\times \Delta K_{c1}^{\mathrm{ms}}$ $< 1.14\times 10^{-12}$ |
| **G5** YIG $5\,\mathrm{GHz}$ magnon–polaron anticrossing | 1-TA $\Delta f = 79.6312\,\mathrm{MHz}$, 3D doublet $112.6155\,\mathrm{MHz}$ + dark $\mathrm{TA}_-$ $5.000\,\mathrm{GHz}$; LA $\sin(2\varphi)$, SH $\cos(2\varphi)$ | Eigen `0.003%`; TD FFT `0.251%`; $\lvert\chi_{\mathrm{ph}} - 0.5\rvert = 1.41\times 10^{-3}$ |
| **G6** $\mathrm{YIG}/\mathrm{GGG}$ Fresnel & HBAR resonator | $T_{u,v} = 0.8805$, $T_\sigma = 1.1195$, $T_P = 0.9857$; Mason overtones; GPU Sylvester `9/9`, `NPIVOTS=0` | Fresnel `0.028%`; Mason `0.043%`–`0.161%`; Sylvester `4.45e-15`; FR `f_peak` `0.000%` |
| **G7** Melcher birefringence & angular momentum | Matrix ratio `0.500000`, 3D ratio `0.707107`; exact $B_2=K_{u1}$ cancellation; $\mathcal{O}(\Delta t^2)$ power balance; $\mathbf{L}_{\mathrm{lat}}+\mathbf{S}_{\mathrm{spin}}$ | 3D `1.55e-6`; cancellation $k_z = 0.00978\,\mathrm{MHz}$; $\lvert\Delta J\rvert/\lvert\Delta S\rvert = 3.29\times 10^{-4}$ |
| **G8** Langevin FDT & 4-lane / MPI parity | $\langle E_{\mathrm{tot},n}\rangle = k_B T$ ($< 3\%$); FDM/FEM CPU$\leftrightarrow$GPU & FDM$\leftrightarrow$FEM parity | FDT `1.0156 k_B T`; FDM `5.51e-16`; FEM `4.04e-15`; FDM$\leftrightarrow$FEM `3.69e-5`; MPI 4-rank PASS |
| **`elastic_only`** Bulk, Lamb, Rayleigh, Love, Sezawa | Exact Rayleigh–Lamb, Stroh, Love, and $6\times 6$ Farnell–Adler secular equations (0 magnets) | Bulk FEM `3.63e-14`; Lamb `0.004%`–`0.434%`; Love `0.022%`–`0.561%`; Sezawa `0.026%`–`0.819%` |

Worked scripts and per-mode tables are documented in
{doc}`../examples/magnetoelastic/isolated-phonons/index` and
{doc}`../examples/magnetoelastic/coupled-magnon-polarons/index`.

## Stoner–Wohlfarth 2D-PBC uniaxial easy- and hard-axis hysteresis

In an infinitely extended uniaxial thin film ($160 \times 160 \times 5\;\mathrm{nm}$ periodic unit
cell, $40 \times 40 \times 1$ cells, 2D PBC with `truncated_images=(8, 8, 0)`,
$M_s = 800\;\mathrm{kA\,m^{-1}}$, $A_{\mathrm{ex}} = 13\;\mathrm{pJ\,m^{-1}}$,
$K_{u1} = 40\;\mathrm{kJ\,m^{-3}}$, $\hat{\mathbf{u}}_K = +\hat{\mathbf{x}}$), exact coherent
rotation predicts $\mu_0 H_K = 2 K_{u1}/M_s = 100.0\;\mathrm{mT}$: a square easy-axis loop
($H_c^{\pm} = \pm 100.0\;\mathrm{mT}$, $|M_r| = 1$, area $400.0\;\mathrm{mT}$) and a reversible
linear hard-axis ramp $m_y = \operatorname{clip}(H_y / H_K, -1, +1)$ ($H_c = 0$, $M_r = 0$,
area $0\;\mathrm{mT}$).

Measured December 2026 FDM CUDA FP64 results (`NVIDIA GeForce RTX 4080 SUPER`, `fallback_count = 0`,
zero hot-loop H2D/D2H transfers):

| Sweep axis & mode | Analytical oracle | Measured $\lvert H_c\rvert$ [$\mathrm{mT}$] | Measured $\lvert M_r\rvert$ | Measured area [$\mathrm{mT}$] | Notes |
|---|---|---:|---:|---:|---|
| **Easy axis, `supervisor="off"`** | $100.0\;\mathrm{mT}$, area $400.0\;\mathrm{mT}$ | locked | `1.0000` | `0.00` | Trapped on zero-torque saddle ($E_{\mathrm{tot}}(-160) = +11.31\;\mathrm{aJ}$) |
| **Easy axis, `supervisor="auto"`** | $100.0\;\mathrm{mT}$, area $400.0\;\mathrm{mT}$ | `98.44` (`-1.56%`) | `1.0000` | `393.75` | Recorded before the $\lambda_{\min}$ test; the $150\;\mathrm{K}$ kick crossed a true barrier |
| **Easy axis, `supervisor="auto"`, with $\lambda_{\min}$ test** | $100.0\;\mathrm{mT}$ | $99.375$–$100.0$ (last field step), same on both branches and for three seeds | `1.0000` | not recorded | `examples/validation/hysteresis_stability_certificate.py`; no thermal kick |
| **Easy axis, `supervisor="pbc_realistic"`** | Polycrystalline Voronoi ($25\;\mathrm{nm}$) | `96.56` | `1.0000` | `386.22` | Physical grain softening (`-3.44%`), seed asymmetry $+0.625\;\mathrm{mT}$ |
| **Hard axis, `supervisor="off"`** | $0.0\;\mathrm{mT}$, linear $m_y = H_y/H_K$ | locked | `1.0000` | `0.00` | Trapped on co-aligned pitchfork saddle for $\lvert H_y\rvert < H_K$ |
| **Hard axis, `supervisor="auto"`** | $0.0\;\mathrm{mT}$, linear $m_y = H_y/H_K$ | `0.0170` | `0.0002` | `0.228` | Detector 4b escapes unloading saddle; $< 0.4\%$ error vs $H_y/H_K$ across $[-95, +95]\;\mathrm{mT}$ |
| **Hard axis, `supervisor="pbc_realistic"`** | Polycrystalline linear ramp | `0.2532` | `0.0025` | `0.283` | Smooth grain-induced tilt (`0` saddle escapes needed) |

Full derivation, Control Room setup, interactive plots, and reproducible Python scripts are
documented in {doc}`../tutorials/control-room-pbc-hysteresis-supervisor`.

## Four-lane analytical validation coverage

| Analytical case | FDM CPU | FDM GPU | FEM CPU | FEM GPU | Notes |
|---|---|---|---|---|---|
| **Aharoni (1998) prism demag ($300\times 300\times 5\;\mathrm{nm}$)** | reference Newell kernel | executed (`-6e-7%`, FP64) | scripted / `tet P2` & `pure_prism_p2` | executed (`-0.60%` `pure_prism_p2` `L=2`, `-0.80%` `L=1`, `-0.63%` `tet P2`) | `mixed prism P1` shows `-25.97%` to `-32.73%` bias; use $P_2$ on thin films |
| **Exchange sinusoidal mode** | unit/source coverage | unit/source coverage | representative stage executed; full CSV sweep runtime-open | runtime-open | `tests/fem_exchange_validation/sinusoidal_mode.py` |
| **Uniformly magnetized sphere** | analytical Newell box geometry | analytical Newell box geometry | scripted (Poisson & FEM/BEM) | scripted (Poisson & FEM/BEM) | requires MFEM/libCEED/hypre PyO3 core for CSV sweep |
| **Osborn ellipsoid factors** | staircase-limited | staircase-limited | scripted (`<= 10%` per axis) | scripted | `tests/fem_demag_validation/ellipsoid_validation.py` |
| **Macrospin LLG / STT / DMI / thermal** | unit/reference oracles | CUDA FP64/FP32 precision-policy oracles | local C++ contracts PASS | local C++ contracts + CSR DMI 15-config parity (`<= 1.12e-15`) | Boltzmann macrospin statistics remain unverified |
| **Modal Kittel & Kalinikos–Slavin** | unsupported (`semantic_only`) | unsupported (`semantic_only`) | source-visible / bounded fixtures | bounded open-airbox `cuDSS` (PR #539) / source-visible Floquet (PR #558) | see {doc}`../numerical-methods/eigensolvers/modal-validation` |
| **Magnetoelastic (`G1`–`G8`) & pure-phonon (`elastic_only`)** | executed PASS (FP64) | executed PASS (RTX 4080 SUPER, parity `< 1e-14`) | executed PASS (FP64 + 4-rank MPI `G8`) | executed PASS (RTX 4080 SUPER, parity `< 1e-14`) | see {doc}`../examples/magnetoelastic/index` and {doc}`qualification-status` |
| **Stoner–Wohlfarth 2D-PBC uniaxial hysteresis** | unit/parity coverage | executed PASS (FP64, RTX 4080 SUPER: easy `99.375`–`100.0 mT`, hard `< 0.5%`, `fallback=0`) | unit/parity coverage | unit/parity coverage | see {doc}`../tutorials/control-room-pbc-hysteresis-supervisor` |
| **Full-wave FIT surface gap-port TEM** | research-only CPU script | unsupported | research-only (Palace external reference) | unsupported | not promoted to public `ProblemIR` or GPU |

## Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---:|
| $M_s$ | Saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $A_{\mathrm{ex}}$ | Exchange stiffness | $\mathrm{J\,m^{-1}}$ |
| $\ell_{\mathrm{ex}}$ | Exchange length $\sqrt{2 A_{\mathrm{ex}} / (\mu_0 M_s^2)}$ | $\mathrm{m}$ |
| $\mu_0$ | Vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $\mathbf{m}$ | Reduced unit magnetization | $1$ |
| $\mathbf{H}_{\mathrm{ex}}$, $\mathbf{H}_{\mathrm{demag}}$ | Exchange and demagnetizing effective fields | $\mathrm{A\,m^{-1}}$ |
| $E_{\mathrm{ex}}$, $E_{\mathrm{demag}}$ | Exchange and demagnetizing energies | $\mathrm{J}$ |
| $N_x, N_y, N_z$ | Macroscopic demagnetizing factors ($N_x + N_y + N_z = 1$) | $1$ |
| $k$, $\lambda$ | Wave number and wavelength | $\mathrm{rad\,m^{-1}}$, $\mathrm{m}$ |
| $V$, $h$ | Magnetic volume and characteristic mesh element size | $\mathrm{m^3}$, $\mathrm{m}$ |
| $f_{\mathrm{Larmor}}, f_{\mathrm{film}}, f_{\mathrm{demag}}, f_{\mathrm{KS}}$ | Analytical Kittel and Kalinikos–Slavin frequencies | $\mathrm{Hz}$ |
| $\mathbf{E}_t$, $E_{\mathrm{inc}}$ | Tangential electric field phasor and incident gap electric amplitude | $\mathrm{V\,m^{-1}}$ |
| $R$, $R_s$, $Y_s$ | Total port resistance, sheet resistance, and sheet admittance | $\Omega$, $\Omega$, $\mathrm{S}$ |
| $P_{\mathrm{inc}}$ | Incident time-average port power | $\mathrm{W}$ |
| $\ell$, $w$, $\Delta y$, $\Delta z$ | Patch length/width and orthogonal FIT face spacings | $\mathrm{m}$ |
| $M_y$, $b_y$ | Discrete FIT edge-conductance block and drive entry | $\mathrm{S}$, $\mathrm{A}$ |

## Evidence boundary

Local no-MFEM contract executables are valid source, unit, and sign regression gates, but they are
not runtime qualification. A benchmark row advances to qualified status only when its executable
runtime case passes in the matching MFEM/CUDA managed environment with source- and device-bound
provenance; see {doc}`qualification-status` for the authoritative release-readiness ledger.

## Code references

- [`scripts/benchmarks/relax_film_compare_case.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/scripts/benchmarks/relax_film_compare_case.py) — $300\times 300\times 5\;\mathrm{nm}$ Aharoni and relaxation benchmark driver.
- [`tests/fem_exchange_validation/sinusoidal_mode.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/fem_exchange_validation/sinusoidal_mode.py) — helical sinusoidal exchange convergence gate.
- [`tests/fem_demag_validation/sphere_validation.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/fem_demag_validation/sphere_validation.py) — uniformly magnetized sphere Poisson gate.
- [`tests/fem_demag_validation/ellipsoid_validation.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/fem_demag_validation/ellipsoid_validation.py) — Osborn ellipsoid demagnetizing-factor gate.
- [`scripts/rf_fit_surface_gap_port.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/scripts/rf_fit_surface_gap_port.py#L40) (`assemble_gap_ports`, [`solve_gap_ports`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/scripts/rf_fit_surface_gap_port.py#L94)) — research CPU double FIT surface gap-port reference.
- [`scripts/rf_fit_reference.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/scripts/rf_fit_reference.py#L212) (`assemble`) and [`scripts/test_rf_fit_surface_gap_port.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/scripts/test_rf_fit_surface_gap_port.py) — FIT volume assembly and analytical TEM guide fixtures.
- `examples/validation/magnetoelastic_g1_variational_fd.py` through `magnetoelastic_g8_four_lane_parity.py` and `examples/validation/test_task15b_pure_phonon_elastic_only.py` — bidirectional magnetoelastic (`G1`–`G8`, 4-rank MPI) and pure-phonon (`elastic_only`) verification suite.

## Bibliography

- Aharoni, A. “Demagnetizing factors for rectangular ferromagnetic prisms,” *Journal of Applied Physics* **83**, 3432–3434 (1998), [doi:10.1063/1.367113](https://doi.org/10.1063/1.367113).
- Osborn, J. A. “Demagnetizing factors of the general ellipsoid,” *Physical Review* **67**, 351–357 (1945), [doi:10.1103/PhysRev.67.351](https://doi.org/10.1103/PhysRev.67.351).
- Kittel, C. “On the theory of ferromagnetic resonance absorption,” *Physical Review* **73**, 155–161 (1948); “Interaction of spin waves and ultrasonic waves in ferromagnetic crystals,” *Physical Review* **110**, 836–841 (1958), [doi:10.1103/PhysRev.110.836](https://doi.org/10.1103/PhysRev.110.836).
- Kalinikos, B. A., and Slavin, A. N. “Theory of dipole-exchange spin wave spectrum for ferromagnetic films with mixed exchange boundary conditions,” *Journal of Physics C: Solid State Physics* **19**, 7013–7033 (1986).
- Melcher, R. L. “Rotationally invariant theory of spin–phonon interactions in paramagnets,” *Physical Review Letters* **28**, 165–168 (1972), [doi:10.1103/PhysRevLett.28.165](https://doi.org/10.1103/PhysRevLett.28.165).
- Turov, E. A., and Shavrov, V. G. “Broken symmetry and magnetoacoustic effects in ferro- and antiferromagnetics,” *Soviet Physics Uspekhi* **26**, 593–611 (1983), [doi:10.1070/PU1983v026n07ABEH004449](https://doi.org/10.1070/PU1983v026n07ABEH004449).
- Flauger, P., *et al.* “Modeling magnetoelastic wave interactions in magnetic films and heterostructures: A finite-difference approach,” *Physical Review Applied* **25**, 034050 (2026), [doi:10.1103/9txq-sc8f](https://doi.org/10.1103/9txq-sc8f).
