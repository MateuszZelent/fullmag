# Analytical Spin-Wave Dispersion & Coupled Bilayer Models (Stage 2)

This scientific specification defines the Stage 2 analytical spin-wave dispersion and coupled-layer reference models implemented in Fullmag's independent `fullmag-analytical-models` library (`crates/fullmag-analytical-models`): `dispersion.kalinikos_slavin_matrix`, `dispersion.damon_eshbach`, `dispersion.herring_kittel`, `dispersion.exchange_only`, and `coupled.saf_bilayer`. All five models share the exact thin-film coordinate frame ($\hat{\mathbf{z}}$ film normal, $\mathbf{k} = (k_x, k_y, 0)$ in-plane wavevector, $\exp(+\mathrm{i}\omega t - \mathrm{i}\mathbf{k}\cdot\mathbf{r})$ plane wave) established in `docs/physics/0710-analytical-reference-models-kittel-and-kalinikos-slavin.md`.

(problem-statement)=
## 1. Problem Statement

Whereas the diagonal Kalinikos–Slavin approximation (`dispersion.kalinikos_slavin`, `0710`) captures thin films ($d \lesssim 50\,\mathrm{nm}$) with well-separated perpendicular standing spin-wave (PSSW) subbands, quantitative micromagnetic analysis across Fullmag's four execution lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`) requires five complementary analytical dispersion theories covering distinct physical regimes:

1. **`dispersion.kalinikos_slavin_matrix`**: Full $2N\times 2N$ coupled dipole–exchange symplectic diagonalization retaining all off-diagonal dipolar couplings $P_{nn'}$ and $Q_{nn'}$, required for thick films ($d \ge 40\,\mathrm{nm}$) where DE/BV modes hybridize with PSSW subbands to open genuine avoided crossings.
2. **`dispersion.damon_eshbach`**: Pure magnetostatic ($A_{\mathrm{ex}} = 0$) exact Walker boundary-value dispersion for thick slabs ($k\lambda_{\mathrm{ex}} \ll 1$), resolving surface MSSW above critical angle $\varphi_c$, volume BVMSW, and out-of-plane FVMSW modes.
3. **`dispersion.herring_kittel`**: Unconfined 3D bulk dipole–exchange manifold ($kd \gg 1$) without finite-thickness quantization.
4. **`dispersion.exchange_only`**: Short-wavelength quadratic Kittel exchange dispersion ($k\lambda_{\mathrm{ex}} \gg 1$ or demag-off simulations).
5. **`coupled.saf_bilayer`**: Gallardo et al. (2019) / Grünberg (1985) $4\times 4$ symplectic coupled bilayer and synthetic antiferromagnet (SAF) model with bilinear $J_1$, biquadratic $J_2$, equilibrium canting $(\phi_1, \phi_2)$, acoustic/optical branches, and giant dipolar nonreciprocity $f(+\mathbf{k}) \ne f(-\mathbf{k})$.

### Solver Lane Support and Qualification Matrix

| Solver | Device | Status | Scope and Provenance |
|---|---|---|---|
| `FDM` | `CPU` | documented | Backend-neutral reference models compared against FDM CPU dispersion, FMR, and multilayer SAF runs. |
| `FDM` | `GPU` | documented | Consumes SI observables from FDM GPU runs; model evaluation runs in deterministic `f64` Rust/CPU and never substitutes for GPU solver parity. |
| `FEM` | `CPU` | documented | Consumes SI observables from FEM CPU eigenmode and time-domain runs with explicit applicability grading. |
| `FEM` | `GPU` | documented | Consumes SI observables from FEM GPU runs; model evaluation remains backend-neutral and never claims GPU solver parity by itself. |

(governing-equations)=
## 2. Governing Equations

### 2.1 Kalinikos–Slavin Multi-Mode Hybridization Matrix (`dispersion.kalinikos_slavin_matrix`)

Expanding the dynamic magnetization over $N$ orthonormal thickness basis modes $\Phi_n(z)$ on $z \in [-d/2, +d/2]$ ($\kappa_n = n\pi/d$ for `matrix_unpinned`; $\kappa_n = (n+1)\pi/d$ for `matrix_pinned`) in the right-handed Smit–Beljers equilibrium tangent frame $(\mathbf{e}_1, \mathbf{e}_2, \mathbf{m}_0)$ yields the $2N\times 2N$ Hermitian positive-definite dynamic stiffness matrix $\mathbf{H}_{2N}(\mathbf{k})$ and canonical Fullmag symplectic eigenvalue problem:

```{math}
:label: eq-ks-matrix-symplectic
\omega\,\mathbf{u} = \boldsymbol{\Sigma}\,\mathbf{H}_{2N}(\mathbf{k})\,\mathbf{u}, \qquad \boldsymbol{\Sigma} = \begin{pmatrix} \mathbf{0} & +\mathrm{i}\mathbf{I}_N \\ -\mathrm{i}\mathbf{I}_N & \mathbf{0} \end{pmatrix}
```

With $f_M = (\gamma/2\pi)\mu_0 M_s$, $\alpha_{\mathrm{ex}} = 2 A_{\mathrm{ex}} / (\mu_0 M_s^2)$, and static equilibrium tangent stiffnesses $B_{ab}$, each $N\times N$ block of $\mathbf{H}_{2N}$ combines Zeeman/anisotropy/exchange diagonal terms with the coordinate-free dynamic dipolar tensor:

```{math}
:label: eq-ks-matrix-dipolar
\Delta H^{\mathrm{dip}}_{(a,n),(b,m)} = f_M P_{nm}\left[(\mathbf{e}_a\cdot\hat{\mathbf{k}})(\mathbf{e}_b\cdot\hat{\mathbf{k}}) - (\mathbf{e}_a\cdot\hat{\mathbf{z}})(\mathbf{e}_b\cdot\hat{\mathbf{z}})\right] - \mathrm{i} f_M Q_{nm}\left[(\mathbf{e}_a\cdot\hat{\mathbf{z}})(\mathbf{e}_b\cdot\hat{\mathbf{k}}) + (\mathbf{e}_a\cdot\hat{\mathbf{k}})(\mathbf{e}_b\cdot\hat{\mathbf{z}})\right]
```

where the symmetric matrix $P_{nm} = P_{mn}$ (non-zero for $n+m$ even) and skew-symmetric matrix $Q_{nm} = -Q_{mn}$ (non-zero for $n+m$ odd) satisfy Kalinikos & Slavin (1986) Eqs. (20) & (27–28):

```{math}
:label: eq-ks-matrix-pq-integrals
P_{nm}(kd) = \int_{-d/2}^{d/2}\int_{-d/2}^{d/2} \Phi_n(z)\Phi_m(z')\,\frac{k}{2}e^{-k|z-z'|}\,\mathrm{d}z\,\mathrm{d}z', \qquad Q_{nm}(kd) = \int_{-d/2}^{d/2}\int_{-d/2}^{d/2} \Phi_n(z)\Phi_m(z')\,\frac{k}{2}\operatorname{sgn}(z-z')e^{-k|z-z'|}\,\mathrm{d}z\,\mathrm{d}z'
```

### 2.2 Damon–Eshbach Pure Magnetostatic Slab (`dispersion.damon_eshbach`)

Setting $A_{\mathrm{ex}} = 0$ and matching magnetostatic potential and normal induction at $z = \pm d/2$ with Polder permeability components $\mu(f) = (f_0^2 - f^2)/(f_H^2 - f^2)$, $\nu(f) = f f_M / (f_H^2 - f^2)$, and $f_0 = \sqrt{f_H(f_H + f_M)}$ gives the exact Walker boundary-value equations (Damon & Eshbach 1961):

- **In-plane surface MSSW** (`in_plane_walker`, existing strictly for $|\sin\varphi_k| > \sin\varphi_c = \sqrt{f_H/(f_H+f_M)}$):

```{math}
:label: eq-de-walker-surface
\left(1 - \nu^2\sin^2\varphi_k + \mu^2 p^2\right)\tanh(pkd) + 2\mu p = 0, \qquad p = \sqrt{\sin^2\varphi_k + \frac{\cos^2\varphi_k}{\mu}}
```

which reduces at $\varphi_k = \pm 90^\circ$ to closed-form $f_{\mathrm{MSSW}} = \sqrt{f_0^2 + \frac{1}{4}f_M^2(1 - e^{-2kd})}$.

- **In-plane volume BVMSW** (`in_plane_walker`, $\cos\varphi_k \ne 0$, order $n \ge 0$ on $(f_B(\varphi_k), f_0)$) and **out-of-plane saturated FVMSW** (`out_of_plane_fvmsw`, $B_{\mathrm{ext}} > \mu_0 M_{\mathrm{eff}}$):

```{math}
:label: eq-de-walker-volume
q kd - \operatorname{atan2}\!\left(-2\mu q,\; 1 - \nu^2\sin^2\varphi_k - \mu^2 q^2\right) = n\pi, \qquad \tan\!\left(\frac{kd\sqrt{-\mu}}{2} - \frac{n\pi}{2}\right) = \frac{1}{\sqrt{-\mu}}
```

### 2.3 Herring–Kittel Bulk 3D Manifold (`dispersion.herring_kittel`)

In an unconfined bulk ferromagnet (or thick film with $kd \gg 1$), the spin-wave dispersion depends only on the angle $\theta_k$ between $\mathbf{k}$ and $\mathbf{m}_0$ ($\sin^2\theta_k = 1 - (\hat{\mathbf{k}}\cdot\mathbf{m}_0)^2$):

```{math}
:label: eq-herring-kittel-bulk
f(\mathbf{k}) = \sqrt{\Omega(k)\left[\Omega(k) + f_M\sin^2\theta_k\right]} + \Delta f_{\mathrm{DMI}}(\mathbf{k}), \qquad \Omega(k) = \frac{\gamma}{2\pi}\left(B_{\mathrm{int}} + \frac{2 A_{\mathrm{ex}}}{M_s} k^2\right)
```

### 2.4 Exchange-Only Quadratic Kittel (`dispersion.exchange_only`)

In the short-wavelength exchange-dominated limit ($k\lambda_{\mathrm{ex}} \gg 1$), neglecting finite-$k$ dipolar variations yields the quadratic dispersion:

```{math}
:label: eq-exchange-only-quadratic
f_n(\mathbf{k}) = f_0 + \frac{\gamma}{2\pi}\frac{2 A_{\mathrm{ex}}}{M_s}\left(k^2 + \kappa_n^2\right) + \Delta f_{\mathrm{DMI}}(\mathbf{k})
```

### 2.5 Gallardo Coupled Bilayer & Synthetic Antiferromagnet (`coupled.saf_bilayer`)

For two ferromagnetic layers (layer 1 bottom $d_1$, layer 2 top $d_2$) separated by spacer thickness $t_s$ with bilinear coupling $J_1$ and biquadratic coupling $J_2$, the static in-plane angles $(\phi_1, \phi_2)$ minimize the areal energy density:

```{math}
:label: eq-saf-energy
E_{\mathrm{SAF}}(\phi_1, \phi_2) = -B_{\mathrm{ext}}\left(M_{s1} d_1\cos\phi_1 + M_{s2} d_2\cos\phi_2\right) - \frac{1}{2}B_{k1} M_{s1} d_1\cos^2\phi_1 - \frac{1}{2}B_{k2} M_{s2} d_2\cos^2\phi_2 - J_1\cos(\phi_1 - \phi_2) - J_2\cos^2(\phi_1 - \phi_2)
```

Linearizing LLG around $(\phi_1, \phi_2)$ with interlayer dipolar kernel $G_{12}(k) = \frac{(1 - e^{-kd_1})(1 - e^{-kd_2})}{2k}e^{-k t_s}$ produces the $4\times 4$ real symplectic dynamic matrix whose positive eigenvalues are the acoustic ($f_{\mathrm{ac}}$) and optical ($f_{\mathrm{op}}$) branches:

```{math}
:label: eq-saf-symplectic
\omega\,\mathbf{u} = \mathbf{J}_2\,\mathbf{H}_{\mathrm{SAF}}(J_1, J_2, P_1, P_2, G_{12})\,\mathbf{u}, \qquad G_{12}(k) = \frac{(1 - e^{-kd_1})(1 - e^{-kd_2})}{2k}\,e^{-k t_s}
```

Under Fullmag's canonical plane wave $\exp(+\mathrm{i}\omega t - \mathrm{i}\mathbf{k}\cdot\mathbf{r})$, asymmetric cross-layer dipolar entries $\mp \omega_{\mathrm{dip},12}\sin(\varphi_k - \phi_j)$ break $f(+\mathbf{k}) = f(-\mathbf{k})$ whenever $\mathbf{k}$ has a component perpendicular to the Néel vector $\mathbf{m}_1 - \mathbf{m}_2$, generating giant dipolar nonreciprocity even at $D_{\mathrm{ind}} = 0$.

(symbols-and-si-units)=
## 3. Symbols and SI Units

| Symbol | Exact LaTeX Token | Scientific Meaning | SI Unit |
|---|---|---|---|
| $M_s$ | `M_s` | Saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $M_{s1}$ | `M_{s1}` | Bottom layer saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $M_{s2}$ | `M_{s2}` | Top layer saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $A_{\mathrm{ex}}$ | `A_{\mathrm{ex}}` | Isotropic exchange stiffness constant | $\mathrm{J\,m^{-1}}$ |
| $\gamma/(2\pi)$ | `\gamma/(2\pi)` | Reduced gyromagnetic ratio | $\mathrm{Hz\,T^{-1}}$ |
| $\mu_0$ | `\mu_0` | Vacuum magnetic permeability | $\mathrm{H\,m^{-1}}$ |
| $B_{\mathrm{ext}}$ | `B_{\mathrm{ext}}` | Static external magnetic induction | $\mathrm{T}$ |
| $B_{\mathrm{int}}$ | `B_{\mathrm{int}}` | Internal static magnetic induction | $\mathrm{T}$ |
| $B_{k1}$ | `B_{k1}` | Layer 1 in-plane uniaxial anisotropy field | $\mathrm{T}$ |
| $B_{k2}$ | `B_{k2}` | Layer 2 in-plane uniaxial anisotropy field | $\mathrm{T}$ |
| $d$ | `d` | Single-layer ferromagnetic film thickness | $\mathrm{m}$ |
| $d_1$ | `d_1` | Bottom SAF layer thickness | $\mathrm{m}$ |
| $d_2$ | `d_2` | Top SAF layer thickness | $\mathrm{m}$ |
| $t_s$ | `t_s` | Non-magnetic spacer thickness between layers | $\mathrm{m}$ |
| $J_1$ | `J_1` | Bilinear interlayer exchange coupling constant | $\mathrm{J\,m^{-2}}$ |
| $J_2$ | `J_2` | Biquadratic interlayer exchange coupling constant | $\mathrm{J\,m^{-2}}$ |
| $\mathbf{k}$ | `\mathbf{k}` | In-plane spin-wave wavevector | $\mathrm{rad\,m^{-1}}$ |
| $k$ | `k` | In-plane wavevector magnitude | $\mathrm{rad\,m^{-1}}$ |
| $\hat{\mathbf{k}}$ | `\hat{\mathbf{k}}` | Unit in-plane wavevector direction | $1$ |
| $\varphi_k$ | `\varphi_k` | In-plane wavevector propagation angle from x | $\mathrm{rad}$ |
| $\theta_k$ | `\theta_k` | Angle between wavevector and equilibrium magnetization | $\mathrm{rad}$ |
| $\kappa_n$ | `\kappa_n` | Quantized perpendicular spin-wave wavenumber | $\mathrm{rad\,m^{-1}}$ |
| $n$ | `n` | Standing spin-wave or volume mode index | $1$ |
| $N$ | `N` | Coupled PSSW basis size in matrix solver | $1$ |
| $f_M$ | `f_M` | Characteristic magnetization frequency | $\mathrm{Hz}$ |
| $f_H$ | `f_H` | Internal Larmor frequency | $\mathrm{Hz}$ |
| $f_0$ | `f_0` | Uniform k = 0 FMR frequency | $\mathrm{Hz}$ |
| $\Omega(k)$ | `\Omega(k)` | Bulk internal plus exchange frequency | $\mathrm{Hz}$ |
| $\omega$ | `\omega` | Spin-wave eigenfrequency in Hz representation | $\mathrm{Hz}$ |
| $\mathbf{u}$ | `\mathbf{u}` | Symplectic tangent-space mode eigenvector | $1$ |
| $\boldsymbol{\Sigma}$ | `\boldsymbol{\Sigma}` | Canonical Hermitian symplectic metric matrix | $1$ |
| $\mathbf{J}_2$ | `\mathbf{J}_2` | Real symplectic exchange metric matrix | $1$ |
| $\mathbf{H}_{2N}$ | `\mathbf{H}_{2N}` | Coupled 2N by 2N dipole-exchange stiffness matrix | $\mathrm{Hz}$ |
| $\mathbf{H}_{\mathrm{SAF}}$ | `\mathbf{H}_{\mathrm{SAF}}` | Coupled 4 by 4 bilayer dynamic stiffness matrix | $\mathrm{Hz}$ |
| $P_{nm}$ | `P_{nm}` | Symmetric dipole-exchange thickness coupling matrix element | $1$ |
| $Q_{nm}$ | `Q_{nm}` | Skew-symmetric dipole-exchange cross coupling matrix element | $1$ |
| $\Phi_n(z)$ | `\Phi_n(z)` | Normalized perpendicular thickness basis function | $\mathrm{m^{-1/2}}$ |
| $\mathbf{e}_a$ | `\mathbf{e}_a` | Orthonormal tangent basis vector at equilibrium | $1$ |
| $\hat{\mathbf{z}}$ | `\hat{\mathbf{z}}` | Unit film normal vector | $1$ |
| $\mu$ | `\mu` | Diagonal Polder magnetostatic permeability component | $1$ |
| $\nu$ | `\nu` | Off-diagonal Polder gyrotropic permeability component | $1$ |
| $p$ | `p` | Surface magnetostatic decay ratio | $1$ |
| $q$ | `q` | Volume magnetostatic perpendicular wavenumber ratio | $1$ |
| $G_{12}(k)$ | `G_{12}(k)` | Interlayer magnetostatic dipolar coupling factor | $\mathrm{m}$ |
| $\phi_1$ | `\phi_1` | Layer 1 equilibrium in-plane magnetization angle | $\mathrm{rad}$ |
| $\phi_2$ | `\phi_2` | Layer 2 equilibrium in-plane magnetization angle | $\mathrm{rad}$ |
| $E_{\mathrm{SAF}}$ | `E_{\mathrm{SAF}}` | Bilayer static areal free-energy density | $\mathrm{J\,m^{-2}}$ |
| $\Delta f_{\mathrm{DMI}}$ | `\Delta f_{\mathrm{DMI}}` | Linear DMI nonreciprocal frequency shift | $\mathrm{Hz}$ |
| $f(\mathbf{k})$ | `f(\mathbf{k})` | Spin-wave dispersion frequency | $\mathrm{Hz}$ |
| $f_n(\mathbf{k})$ | `f_n(\mathbf{k})` | Subband spin-wave dispersion frequency | $\mathrm{Hz}$ |

(assumptions-and-validity)=
## 4. Assumptions and Validity Domain

- **`dispersion.kalinikos_slavin_matrix`**: Laterally unbounded homogeneous thin film with unpinned or totally pinned exchange boundaries and uniform static equilibrium. Captures DE–PSSW avoided crossings accurately when `basis_modes >= 4`; laterally confined waveguides or multilayers are flagged `incompatible`.
- **`dispersion.damon_eshbach`**: Pure magnetostatic limit ($A_{\mathrm{ex}} = 0$, $D = 0$). Simulations with $k_{\max}\lambda_{\mathrm{ex}} > 0.25$ are flagged `outside_validity_range`, and nonzero DMI is flagged `incompatible`. `out_of_plane_fvmsw` fails closed if $B_{\mathrm{ext}} \le \mu_0 M_{\mathrm{eff}}$.
- **`dispersion.herring_kittel`**: Bulk 3D limit ($kd \gg 1$); thin films with $k_{\max} d < 3$ are flagged `outside_validity_range`. Interfacial DMI is rejected fail-closed on `bulk_3d_unconfined`.
- **`dispersion.exchange_only`**: Short-wavelength exchange limit ($k\lambda_{\mathrm{ex}} \gg 1$); demag-enabled simulations with $k_{\max}\lambda_{\mathrm{ex}} < 1.5$ are flagged `outside_validity_range`.
- **`coupled.saf_bilayer`**: Two laterally infinite in-plane magnetized layers with uniform intralayer thickness profiles ($k d_j \lesssim 1$). Single-layer simulations are flagged `incompatible` and oblique fields ($|\theta_H - 90^\circ| > 10^\circ$) are flagged `outside_validity_range`.

(python-api)=
## 5. Python API

All five Stage 2 dispersion and SAF models use the exact same manifest-driven `fm.analysis.models` interface (`list_models`, `get_manifest`, `load_preset`, `evaluate`, `fit`, `validate`) without any model-specific Python or HTTP routes.

### Public Parameters

| Public Parameter | Type | Default | SI Unit | Validation Domain | Meaning | Backend Support | Provenance / IR Destination |
|---|---|---|---|---|---|---|---|
| `dispersion.kalinikos_slavin_matrix.Ms` | `float` | `800000.0` | $\mathrm{A\,m^{-1}}$ | `1 <= Ms <= 5e6` | Film saturation magnetization | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ms"]` |
| `dispersion.kalinikos_slavin_matrix.Aex` | `float` | `1.3e-11` | $\mathrm{J\,m^{-1}}$ | `0 <= Aex <= 1e-9` | Exchange stiffness constant | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Aex"]` |
| `dispersion.kalinikos_slavin_matrix.thickness_m` | `float` | `1e-07` | $\mathrm{m}$ | `5e-10 <= thickness_m <= 1e-3` | Film thickness for matrix basis | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["thickness_m"]` |
| `dispersion.kalinikos_slavin_matrix.basis_modes` | `float` | `6.0` | $1$ | `2 <= basis_modes <= 16` | Coupled PSSW basis dimension | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["basis_modes"]` |
| `dispersion.damon_eshbach.Ms` | `float` | `140000.0` | $\mathrm{A\,m^{-1}}$ | `1 <= Ms <= 5e6` | Slab saturation magnetization | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ms"]` |
| `dispersion.damon_eshbach.thickness_m` | `float` | `1e-06` | $\mathrm{m}$ | `1e-9 <= thickness_m <= 1e-2` | Magnetostatic slab thickness | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["thickness_m"]` |
| `dispersion.herring_kittel.Ms` | `float` | `140000.0` | $\mathrm{A\,m^{-1}}$ | `1 <= Ms <= 5e6` | Bulk saturation magnetization | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ms"]` |
| `dispersion.herring_kittel.Aex` | `float` | `3.7e-12` | $\mathrm{J\,m^{-1}}$ | `0 <= Aex <= 1e-9` | Bulk exchange stiffness | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Aex"]` |
| `dispersion.exchange_only.Aex` | `float` | `1.3e-11` | $\mathrm{J\,m^{-1}}$ | `0 <= Aex <= 1e-9` | Quadratic exchange stiffness | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Aex"]` |
| `coupled.saf_bilayer.Ms1` | `float` | `1200000.0` | $\mathrm{A\,m^{-1}}$ | `1 <= Ms1 <= 5e6` | Bottom SAF layer magnetization | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ms1"]` |
| `coupled.saf_bilayer.Ms2` | `float` | `1200000.0` | $\mathrm{A\,m^{-1}}$ | `1 <= Ms2 <= 5e6` | Top SAF layer magnetization | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["Ms2"]` |
| `coupled.saf_bilayer.J1_j_per_m2` | `float` | `-0.0015` | $\mathrm{J\,m^{-2}}$ | `-0.05 <= J1_j_per_m2 <= 0.05` | Bilinear interlayer exchange coupling | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["J1_j_per_m2"]` |
| `coupled.saf_bilayer.spacer_thickness_m` | `float` | `1e-09` | $\mathrm{m}$ | `5e-11 <= spacer_thickness_m <= 1e-5` | Non-magnetic spacer thickness | FEM/FDM CPU/GPU (reference) | `provenance.effective_parameters_si["spacer_thickness_m"]` |

### Complete Executable Example

```python
# %% [1] Import Fullmag analytical model library
import math
import fullmag as fm

# %% [2] Evaluate Kalinikos-Slavin Matrix DE-PSSW avoided crossing in 100 nm Permalloy
ks_mat = fm.analysis.models.evaluate(
    "dispersion.kalinikos_slavin_matrix",
    formulation="matrix_unpinned",
    effects=[],
    parameters={"Ms": 800e3, "Aex": 13e-12, "B_ext": 0.10, "thickness_m": 100e-9, "basis_modes": 6},
    quantity="f_of_k",
    sampling={
        "axis_x": {"min": 0.0, "max": 10e6, "samples": 101},
        "propagation_angle_rad": math.pi / 2.0,
        "max_modes": 2,
    },
)

# %% [3] Evaluate Damon-Eshbach MSSW, Herring-Kittel bulk, and Gallardo SAF nonreciprocity
de_res = fm.analysis.models.evaluate(
    "dispersion.damon_eshbach",
    formulation="in_plane_walker",
    effects=[],
    parameters={"Ms": 140e3, "B_ext": 0.10, "thickness_m": 1e-6},
    quantity="f_of_k",
    sampling={"axis_x": {"min": 0.0, "max": 3e6, "samples": 61}, "propagation_angle_rad": math.pi / 2.0},
)
saf_res = fm.analysis.models.evaluate(
    "coupled.saf_bilayer",
    formulation="gallardo_2019_symplectic",
    effects=["uniaxial_in_plane_anisotropy"],
    parameters={"Ms1": 1200e3, "Ms2": 1200e3, "d1_m": 15e-9, "d2_m": 15e-9, "J1_j_per_m2": -1.5e-3, "B_ext": 0.08},
    quantity="f_of_k",
    sampling={"axis_x": {"min": -15e6, "max": 15e6, "samples": 31}, "propagation_angle_rad": 0.0},
)

# %% [4] Inspect stable branch/mode identities and provenance hashes
print("KS Matrix branches:", [b["branch_id"] for b in ks_mat["payload"]["branches"]])
print("DE branch:", de_res["payload"]["branches"][0]["branch_id"])
print("SAF branches:", [b["branch_id"] for b in saf_res["payload"]["branches"]])
```

(problem-ir)=
## 6. ProblemIR and Scientific Provenance Contract

Every evaluation returns an immutable `ScientificModelProvenance` payload with `model_id`, `model_version`, `implementation_version`, `formulation_id`, `enabled_effects`, `effective_parameters_si`, `implementation_validation_status`, `applicability_status`, and SHA-256 `input_sha256`, together with Carbon #2 stable `branch_id`, `mode_id`, and `sample_ids` / `x_sample_ids` / `y_sample_ids`:

```json
{
  "model_id": "coupled.saf_bilayer",
  "model_version": "1.0.0",
  "implementation_version": "fullmag-analytical-models/0.1.0",
  "formulation_id": "gallardo_2019_symplectic",
  "enabled_effects": ["uniaxial_in_plane_anisotropy"],
  "effective_parameters_si": {
    "B_ext": 0.08,
    "J1_j_per_m2": -0.0015,
    "Ms1": 1200000.0,
    "Ms2": 1200000.0,
    "d1_m": 1.5e-08,
    "d2_m": 1.5e-08,
    "spacer_thickness_m": 1e-09
  },
  "implementation_validation_status": "verified_publication_reproduction",
  "applicability_status": "unknown",
  "input_sha256": "<64-hex-sha256>"
}
```

(round-trip-and-failure-semantics)=
## 7. Round-Trip and Failure Semantics

- **Requested intent vs. resolved execution:** Requested intent (`model_id`, `formulation_id`, `enabled_effects`, `parameters_si`, `quantity`, `sampling`) is resolved deterministically into sorted `enabled_effects`, complete `effective_parameters_si`, and `input_sha256` without mutating simulation `ProblemIR`.
- **Unsupported combinations:** Illegal compositions (e.g. `uniaxial_in_plane_anisotropy` on `out_of_plane_fvmsw`, `interfacial_dmi` on `bulk_3d_unconfined` or `pure_zeeman_quadratic`) and unsupported quantities (`f0_scalar` on wavevector-only dispersion models) fail closed with HTTP `400` / Python `ValueError`.
- **Validation errors:** Out-of-bounds SI parameters, unsaturated OOP field $B_{\mathrm{ext}} \le \mu_0 M_{\mathrm{eff}}$ in `out_of_plane_fvmsw`, negative `B_ext` in `coupled.saf_bilayer`, or `max_modes > basis_modes` in `dispersion.kalinikos_slavin_matrix` return deterministic validation errors before evaluation.

(discrete-realization)=
## 8. Discrete Realization

- **Symplectic eigensolvers (`symplectic.rs`)**: `solve_symplectic_real` computes Cholesky $\mathbf{H} = \mathbf{L}\mathbf{L}^\top$ and diagonalizes $\mathbf{L}^\top \mathbf{J}_2 \mathbf{L}$ via `nalgebra::SymmetricEigen`; `solve_symplectic_hermitian` computes Hermitian Cholesky $\mathbf{H} = \mathbf{L}\mathbf{L}^H$ and diagonalizes the $4N\times 4N$ real symmetric embedding of $\mathbf{L}^H \boldsymbol{\Sigma}\mathbf{L}$ with exact Verba–Körber eigenvector ellipticity.
- **Walker root finding (`damon_eshbach.rs`)**: 70-iteration bracketed bisection on monotonic surface residual and volume phase equations achieves $< 10^{-11}$ boundary residual with exact closed-form $\varphi_k = \pm 90^\circ$ MSSW shortcut.
- **SAF equilibrium (`saf_bilayer.rs`)**: 8-seed adaptive gradient descent on $(\phi_1, \phi_2)$ to $\|\nabla E\| < 10^{-14} E_{\mathrm{scale}}$ plus exact quadratic parallel-saturation threshold from $E_J''(0) = J_1 + 2 J_2$.

(implementation-mapping)=
## 9. Implementation Mapping

- Symplectic eigensolvers: `crates/fullmag-analytical-models/src/models/dispersion/symplectic.rs` (`solve_symplectic_real`, `solve_symplectic_hermitian`).
- KS Matrix: `crates/fullmag-analytical-models/src/models/dispersion/kalinikos_slavin_matrix.rs` (`kalinikos_slavin_pq_matrices`, `evaluate_ks_matrix_branches_hz`).
- Damon–Eshbach: `crates/fullmag-analytical-models/src/models/dispersion/damon_eshbach.rs` (`damon_eshbach_in_plane_walker_residual`, `solve_in_plane_surface_mssw_hz`, `solve_in_plane_volume_bvmsw_hz`, `solve_oop_fvmsw_hz`).
- Herring–Kittel & Exchange-Only: `crates/fullmag-analytical-models/src/models/dispersion/herring_kittel.rs` (`HerringKittelModel`), `crates/fullmag-analytical-models/src/models/dispersion/exchange_only.rs` (`ExchangeOnlyModel`).
- SAF Bilayer: `crates/fullmag-analytical-models/src/models/coupled/saf_bilayer.rs` (`solve_saf_equilibrium`, `evaluate_saf_branches_hz`).

(validation)=
## 10. Validation

- **KS Matrix**: `pq_matrices_satisfy_symmetry_and_skew_symmetry`, `ks_matrix_k0_matches_diagonal_and_opens_de_pssw_gap`, and `ks_matrix_reproduces_avoided_crossing_and_all_presets` (2D quadrature verified $P_{nm}, Q_{nm}$ to $< 2\times 10^{-5}$; genuine $0.226\,\mathrm{GHz}$ DE–PSSW avoided crossing in 100 nm Permalloy; Hermitian oblique 45° YIG preset).
- **Damon–Eshbach**: `damon_eshbach_presets_and_walker_residual_pass` (Walker residual $< 10^{-11}$, exact $\varphi=90^\circ$ MSSW, BVMSW, oblique $60^\circ$, and OOP FVMSW) and `damon_eshbach_rejects_in_plane_anisotropy_on_oop_and_unsaturated_oop`.
- **Herring–Kittel & Exchange-Only**: `herring_kittel_presets_and_thin_film_applicability` and `exchange_only_presets_and_dipolar_applicability` (machine-precision preset checks + thin-film / dipolar applicability grading).
- **SAF Bilayer**: `saf_bilayer_reproduces_all_presets_and_giant_nonreciprocity` (verified against direct 3D linearized LLG eigenvalue problem under $\exp(+\mathrm{i}\omega t - \mathrm{i}\mathbf{k}\cdot\mathbf{r})$ to $< 10^{-6}$, reproducing $6.53\,\mathrm{GHz}$ canted nonreciprocity and $7.46\,\mathrm{GHz}$ antiparallel nonreciprocity) and `saf_saturation_field_matches_exact_hessian_threshold`.

(limitations)=
## 11. Limitations

- `dispersion.kalinikos_slavin_matrix` supports totally unpinned and totally pinned surface BCs; partial asymmetric pinning matrix elements are deferred.
- `coupled.saf_bilayer` treats each ferromagnetic layer as uniform across its own thickness ($n = 0$ intralayer profile) and assumes in-plane magnetization ($\theta_H \approx 90^\circ$).
- `dispersion.damon_eshbach` assumes zero exchange stiffness and zero DMI by definition.

(scientific-bibliography)=
## 12. Scientific Bibliography

1. B. A. Kalinikos and A. N. Slavin, *Theory of dipole-exchange spin wave spectrum for ferromagnetic films with mixed exchange boundary conditions*, J. Phys. C: Solid State Phys. **19**, 7013–7033 (1986). DOI: [10.1088/0022-3719/19/35/014](https://doi.org/10.1088/0022-3719/19/35/014).
2. R. W. Damon and J. R. Eshbach, *Magnetostatic modes of a ferromagnet slab*, J. Phys. Chem. Solids **19**, 308–320 (1961). DOI: [10.1016/0022-3697(61)90041-5](https://doi.org/10.1016/0022-3697(61)90041-5).
3. C. Herring and C. Kittel, *On the Theory of Spin Waves in Ferromagnetic Media*, Phys. Rev. **81**, 869–880 (1951). DOI: [10.1103/PhysRev.81.869](https://doi.org/10.1103/PhysRev.81.869).
4. C. Kittel, *Excitation of Spin Waves in a Ferromagnet by a Uniform rf Field*, Phys. Rev. **110**, 1295–1297 (1958). DOI: [10.1103/PhysRev.110.1295](https://doi.org/10.1103/PhysRev.110.1295).
5. R. A. Gallardo et al., *Reconfigurable Spin-Wave Nonreciprocity Induced by Dipolar Interaction in a Coupled Ferromagnetic Bilayer*, Phys. Rev. Applied **12**, 034012 (2019). DOI: [10.1103/PhysRevApplied.12.034012](https://doi.org/10.1103/PhysRevApplied.12.034012).
6. P. Grünberg, *Layered magnetic structures: Evidence for antiferromagnetic coupling of Fe layers across Cr interlayers*, J. Appl. Phys. **57**, 3673 (1985). DOI: [10.1063/1.334985](https://doi.org/10.1063/1.334985).

(source-code-index)=
## 13. Source-Code Index

| Claim / Equation | Repository Path | Stable Symbol | Responsibility | Lane | Tests | Status |
|---|---|---|---|---|---|---|
| `eq-ks-matrix-symplectic` | `crates/fullmag-analytical-models/src/models/dispersion/symplectic.rs` | `solve_symplectic_hermitian` | Hermitian Cholesky symplectic eigensolver for $\boldsymbol{\Sigma}\mathbf{H}$ | Reference (all lanes) | `real_and_hermitian_symplectic_solvers_preserve_identical_nonreciprocity_sign` | verified |
| `eq-ks-matrix-pq-integrals` | `crates/fullmag-analytical-models/src/models/dispersion/kalinikos_slavin_matrix.rs` | `kalinikos_slavin_pq_matrices` | Exact symmetric $P_{nm}$ and skew-symmetric $Q_{nm}$ matrices | Reference (all lanes) | `pq_matrices_satisfy_symmetry_and_skew_symmetry` | verified |
| `eq-ks-matrix-dipolar` | `crates/fullmag-analytical-models/src/models/dispersion/kalinikos_slavin_matrix.rs` | `evaluate_ks_matrix_branches_hz` | Full $2N\times 2N$ hybridized spin-wave branches | Reference (all lanes) | `ks_matrix_reproduces_avoided_crossing_and_all_presets` | verified |
| `eq-de-walker-surface` | `crates/fullmag-analytical-models/src/models/dispersion/damon_eshbach.rs` | `solve_in_plane_surface_mssw_hz` | Exact Damon–Eshbach surface MSSW solver | Reference (all lanes) | `damon_eshbach_presets_and_walker_residual_pass` | verified |
| `eq-de-walker-volume` | `crates/fullmag-analytical-models/src/models/dispersion/damon_eshbach.rs` | `solve_in_plane_volume_bvmsw_hz` | Exact Walker BVMSW volume branch solver | Reference (all lanes) | `damon_eshbach_presets_and_walker_residual_pass` | verified |
| `eq-de-walker-volume` (FVMSW) | `crates/fullmag-analytical-models/src/models/dispersion/damon_eshbach.rs` | `solve_oop_fvmsw_hz` | Exact Walker out-of-plane FVMSW solver | Reference (all lanes) | `damon_eshbach_presets_and_walker_residual_pass` | verified |
| `eq-herring-kittel-bulk` | `crates/fullmag-analytical-models/src/models/dispersion/herring_kittel.rs` | `HerringKittelModel` | Unconfined 3D bulk dipole-exchange manifold | Reference (all lanes) | `herring_kittel_presets_and_thin_film_applicability` | verified |
| `eq-exchange-only-quadratic` | `crates/fullmag-analytical-models/src/models/dispersion/exchange_only.rs` | `ExchangeOnlyModel` | Quadratic Kittel exchange-only dispersion | Reference (all lanes) | `exchange_only_presets_and_dipolar_applicability` | verified |
| `eq-saf-energy` | `crates/fullmag-analytical-models/src/models/coupled/saf_bilayer.rs` | `solve_saf_equilibrium` | Multi-seed SAF bilayer canting equilibrium & saturation threshold | Reference (all lanes) | `saf_saturation_field_matches_exact_hessian_threshold` | verified |
| `eq-saf-symplectic` | `crates/fullmag-analytical-models/src/models/coupled/saf_bilayer.rs` | `evaluate_saf_branches_hz` | 4×4 symplectic SAF acoustic/optical branches & dipolar nonreciprocity | Reference (all lanes) | `saf_bilayer_reproduces_all_presets_and_giant_nonreciprocity` | verified |
