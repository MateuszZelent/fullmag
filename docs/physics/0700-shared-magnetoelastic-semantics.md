# Shared magnetoelastic semantics

- Status: validated reference contract (v2.1 bidirectional phonon–magnetoelastic, Barnett/EdH, Nanson shape rotation, and near-incompressible continuum foundation)
- Owners: fullmag-core
- Last updated: 2026-12-15
- Related specs: `docs/specs/problem-ir-magnetoelastic-v1.md`, `docs/specs/mechanical-bc-policy-v0.md`, `docs/specs/output-naming-policy-magnetoelastic-v1.md`
- Related physics notes: `docs/physics/0710-fdm-magnetoelastic-small-strain.md`, `docs/physics/0720-fem-magnetoelastic-small-strain-mfem-gpu.md`, `docs/physics/0725-coupled-magnon-polaron-frequency-domain.md`

---

(shared-mel-problem-statement)=
## 1. Problem statement

Magnetoelastic and magnetorotational coupling governs the bidirectional exchange of energy and
angular momentum between magnetization dynamics $\mathbf{m}(\mathbf{x}, t)$ and mechanical lattice
deformation $(\mathbf{u}(\mathbf{x}, t), \mathbf{v}(\mathbf{x}, t))$ in ferromagnetic solids and
multilayer heterostructures. Fullmag treats magnetoelasticity as **one unified variational
interaction** spanning four execution modes across all four backend lanes (`FDM CPU`, `FDM GPU`,
`FEM CPU`, `FEM GPU`):

1. **Prescribed strain/stress (`prescribed_strain` / `prescribed_stress`):** one-way Villari
   effective field $\mathbf{H}_{\text{mel}}$ from an externally supplied strain or stress field.
2. **Quasistatic elasticity and coupled relaxation (`quasistatic` / `stages.add_relax`):**
   self-consistent static equilibrium $(\mathbf{m}_0, \mathbf{u}_0)$ solving
   $\mathbf{m}_0 \times \mathbf{H}_{\text{eff}}[\mathbf{m}_0, \mathbf{u}_0] = \mathbf{0}$ in
   $\Omega_{\text{FM}}$ and $\nabla\cdot\boldsymbol{\sigma}(\mathbf{m}_0, \mathbf{u}_0) + \mathbf{f}_{\text{ext}} = \mathbf{0}$
   in $\Omega_{\text{mech}}$ under a strict multi-component Fredholm compatibility contract.
3. **Full time-domain elastodynamics (`elastodynamics` / `stages.add_run`):** simultaneous
   evolution of $(\mathbf{m}, \mathbf{u}, \mathbf{v})$ with exact continuum power balance,
   surface acoustic waves (SAW), interdigital transducer (IDT) drives, picosecond Thomsen laser
   pulses, fluctuation–dissipation (FDT) Langevin thermal baths, and absorbing boundaries
   (`ABL` / displacement-form `ADE-CFS-PML`).
4. **Coupled frequency-domain analysis (`stages.add_eigenmodes` / `stages.add_frequency_response`):**
   congruently scaled $(k, \omega)$ magnon–polaron eigenmodes and driven responses around a
   certified equilibrium $(\mathbf{m}_0, \mathbf{u}_0)$ (detailed in `0725`).

### Support and qualification matrix

| Solver | Device | Status | Scope and evidence summary |
|---|---|---|---|
| FDM | CPU | `validated` | Mode 1 `prescribed_strain`, bidirectional Virieux / 4-grid Lebedev / `IMEX-z` elastodynamics, quasistatic RBM equilibrium, 1D-$z$ Floquet / 3D Harmonic Balance (`0710`, `0725`), and zero-magnet `elastic_only` mode verified in FP64 against gates `G1`–`G8`; v2.1 Barnett/EdH, Nanson shape rotation, and staggered mixed $u$–$p$ ($\nu_{\text{eff}} \ge 0.499$) gated by `G9`–`G11`. |
| FDM | GPU | `validated` | Device-resident CUDA 3.5D ping-pong Virieux `Verlet` / `IMEX-z`, `cuDSS` / `GMG` / `SpectralZThomasPCG` quasistatics, `cusolverDnXgeev` Floquet, complex `cuDSS` Harmonic Balance (`0710`, `0725`), and `elastic_only` mode verified on RTX 4080 SUPER against `G1`–`G8` (CPU/GPU parity $< 10^{-14}$); v2.1 Barnett/EdH, Nanson shape rotation, and `cuDSS` symmetric indefinite mixed $u$–$p$ gated by `G9`–`G11`. |
| FEM | CPU | `validated` | Mode 1 `prescribed_strain`, conforming `SubMesh`/`ParSubMesh` bidirectional FEM (`Generalized-alpha`, `Central Difference`, `PGBB`/`NCG`, `oneMKL PARDISO`, parallel `MUMPS`, `SLEPc EPS_GNHEP`, 3-weight `ParMETIS`, `0720`, `0725`), 4-rank MPI `G8`, and `elastic_only` mode verified against `G1`–`G8`; v2.1 Barnett/EdH, Nanson shape rotation, and Taylor–Hood `[P2]^3 x P1` mixed $u$–$p$ gated by `G9`–`G11`. |
| FEM | GPU | `validated` | Mode 1 CUDA kernels, `GpuElasticCudssSolver` Frozen-Factor PCG, `libCEED` PA + `Hypre 3.1.0` GPU `BoomerAMG`, complex `cuDSS` Block-Ritz and driven response (`0720`, `0725`), and `elastic_only` mode verified on RTX 4080 SUPER against `G1`–`G8` (CPU/GPU parity $< 10^{-14}$); v2.1 Barnett/EdH, Nanson shape rotation, and `cuDSS` symmetric indefinite Taylor–Hood `P2/P1` gated by `G9`–`G11`. |

---

(shared-mel-governing-equations)=
## 2. Governing equations

### 2.1 Multi-domain topology ($\Omega_{\text{FM}} \cup \Omega_{\text{NM}} \cup \Omega_{\text{air}}$)

The computational universe decomposes into three disjoint physical subdomains:

```{math}
:label: eq-mel-domain-decomposition
\overline{\Omega_{\text{universe}}} = \overline{\Omega_{\text{FM}}} \cup \overline{\Omega_{\text{NM}}} \cup \overline{\Omega_{\text{air}}},
\qquad
\Omega_{\text{mech}} := \operatorname{int}\!\left(\overline{\Omega_{\text{FM}}} \cup \overline{\Omega_{\text{NM}}}\right),
\qquad
\Omega_{\text{mech}} \cap \Omega_{\text{air}} = \emptyset.
```

- $\Omega_{\text{FM}}$ holds ferromagnetic bodies ($M_s > 0$: e.g., YIG, CoFeB, Ni, Py, Terfenol-D).
- $\Omega_{\text{NM}}$ holds non-magnetic elastic phonon media ($\rho > 0, \mathbf{C} \succ 0, M_s = 0$: e.g., GGG, $\text{LiNbO}_3$, $\text{LiTaO}_3$, $\text{SiO}_2$, Al, Pt).
- $\Omega_{\text{air}}$ serves solely to close the magnetostatic scalar potential $\phi$ and **never carries mechanical DOFs** $(\mathbf{u}, \mathbf{v})$.

### 2.2 Small-distortion kinematics, Voigt isometry, and Bond transformation

The displacement gradient decomposes into symmetric strain $\varepsilon_{ij}$ and antisymmetric
lattice rotation $\omega_{ij}$ (with rotation vector $\boldsymbol{\theta} := \frac{1}{2}\nabla\times\mathbf{u}$,
$\omega_{ij} = -\epsilon_{ijk}\theta_k$):

$$
\frac{\partial u_i}{\partial x_j} = \varepsilon_{ij} + \omega_{ij}, \qquad
\varepsilon_{ij} := \frac{1}{2}\left(\frac{\partial u_i}{\partial x_j} + \frac{\partial u_j}{\partial x_i}\right), \qquad
\omega_{ij} := \frac{1}{2}\left(\frac{\partial u_i}{\partial x_j} - \frac{\partial u_j}{\partial x_i}\right) = -\omega_{ji}.
$$

Across all Fullmag layers, Voigt indices `0..5` follow the canonical order `[11, 22, 33, 23, 13, 12]`.
Engineering shear strain $\boldsymbol{\varepsilon}_V = \mathbf{W}_V \boldsymbol{\varepsilon}_{\text{ten}}$
is used in internal Hooke operators $\boldsymbol{\sigma}^{\text{el}}_V = \mathbf{C}_V^{\text{lab}} \boldsymbol{\varepsilon}_V$,
FEM $\mathbf{B}_e$ matrices, and `PrescribedStrain` IR inputs, whereas exported `eps` fields store
tensor components $\boldsymbol{\varepsilon}_{\text{ten}}$ (no factor $2$). For any crystal
orientation $\mathbf{R}(\mathbf{x}) \in SO(3)$ whose columns are crystal axes in the lab frame,
the lab-frame stiffness obeys the exact Bond congruence transformation:

```{math}
:label: eq-mel-voigt-isometry
\boldsymbol{\varepsilon}_V := \mathbf{W}_V \boldsymbol{\varepsilon}_{\text{ten}}, \quad
\mathbf{W}_V := \operatorname{diag}(1, 1, 1, 2, 2, 2), \quad
\boldsymbol{\sigma}^{\text{sym}} : \boldsymbol{\varepsilon} = \boldsymbol{\sigma}_V^{\mathsf{T}} \boldsymbol{\varepsilon}_V, \quad
\mathbf{C}_V^{\text{lab}} = \mathbf{M}_\sigma(\mathbf{R})\,\mathbf{C}_V^{\text{cryst}}\,\mathbf{M}_\sigma^{\mathsf{T}}(\mathbf{R}),
```

where the $6\times 6$ stress Bond matrix $\mathbf{M}_\sigma(\mathbf{R})$ satisfies
$\boldsymbol{\sigma}_V^{\text{lab}} = \mathbf{M}_\sigma(\mathbf{R})\boldsymbol{\sigma}_V^{\text{cryst}}$
and $\boldsymbol{\varepsilon}_V^{\text{cryst}} = \mathbf{M}_\sigma^{\mathsf{T}}(\mathbf{R})\boldsymbol{\varepsilon}_V^{\text{lab}}$:

$$
\mathbf{M}_\sigma(\mathbf{R}) = \begin{pmatrix}
R_{11}^2 & R_{12}^2 & R_{13}^2 & 2 R_{12} R_{13} & 2 R_{11} R_{13} & 2 R_{11} R_{12} \\
R_{21}^2 & R_{22}^2 & R_{23}^2 & 2 R_{22} R_{23} & 2 R_{21} R_{23} & 2 R_{21} R_{22} \\
R_{31}^2 & R_{32}^2 & R_{33}^2 & 2 R_{32} R_{33} & 2 R_{31} R_{33} & 2 R_{31} R_{32} \\
R_{21} R_{31} & R_{22} R_{32} & R_{23} R_{33} & R_{22} R_{33} + R_{23} R_{32} & R_{21} R_{33} + R_{23} R_{31} & R_{21} R_{32} + R_{22} R_{31} \\
R_{11} R_{31} & R_{12} R_{32} & R_{13} R_{33} & R_{12} R_{33} + R_{13} R_{32} & R_{11} R_{33} + R_{13} R_{31} & R_{11} R_{32} + R_{12} R_{31} \\
R_{11} R_{21} & R_{12} R_{22} & R_{13} R_{23} & R_{12} R_{23} + R_{13} R_{22} & R_{11} R_{23} + R_{13} R_{21} & R_{11} R_{22} + R_{12} R_{21}
\end{pmatrix}.
$$

### 2.3 Symmetric magnetoelastic energy, consistent anisotropy pairs, and legacy Mode 1 offset

In cubic crystal axes $\langle 100 \rangle$, the canonical traceless symmetric magnetoelastic
energy density, coupling constants $(B_1, B_2)$, magnetostrictive eigenstrain
$\boldsymbol{\varepsilon}^{\text{mag}}(\mathbf{m})$, and exact anisotropy renormalization
$\Delta K_{c1}^{\text{ms}}$ linking `stress_free` and `clamped` references are:

```{math}
:label: eq-mel-cubic-eigenstrain
\begin{aligned}
e_{\text{mel}}^{\text{sym,cub}}(\mathbf{m}, \boldsymbol{\varepsilon}) &= B_1 \sum_{i=1}^3 \varepsilon_{ii}\!\left(m_i^2 - \frac{1}{3}\right) + 2 B_2 \left(\varepsilon_{23} m_2 m_3 + \varepsilon_{13} m_1 m_3 + \varepsilon_{12} m_1 m_2\right), \\
B_1 &= -\frac{3}{2}\lambda_{100}(C_{11} - C_{12}), \qquad B_2 = -3\lambda_{111} C_{44}, \qquad
\varepsilon^{\text{mag}}_{ii} = \frac{3}{2}\lambda_{100}\!\left(m_i^2 - \frac{1}{3}\right), \quad \varepsilon^{\text{mag}}_{ij} = \frac{3}{2}\lambda_{111} m_i m_j \;\; (i \neq j), \\
K_{c1}^{\text{clamped}} &= K_{c1}^{\text{free}} + \Delta K_{c1}^{\text{ms}}, \qquad
\Delta K_{c1}^{\text{ms}} := \frac{B_2^2}{2 C_{44}} - \frac{B_1^2}{C_{11} - C_{12}} = \frac{9}{2}\lambda_{111}^2 C_{44} - \frac{9}{4}\lambda_{100}^2(C_{11} - C_{12}).
\end{aligned}
```

- **Isotropic limit** ($\lambda_{100} = \lambda_{111} = \lambda_s$, $C_{11} - C_{12} = 2 C_{44} = 2\mu$):
  $B_1 = B_2 = B_{\text{iso}} = -3\lambda_s \mu$, $\Delta K_{c1}^{\text{ms}} \equiv 0$, and
  $e_{\text{mel}}^{\text{sym,iso}} = B_{\text{iso}}(\mathbf{m}^{\mathsf{T}}\boldsymbol{\varepsilon}\mathbf{m} - \frac{1}{3}\operatorname{tr}\boldsymbol{\varepsilon})$.
- **Isotropic coupling on a cubic elastic crystal.** For a scalar $\lambda_s$, both coupling
  constants equal $B=-3\lambda_s\mu_V$, where $\mu_V=(C_{11}-C_{12}+3C_{44})/5$ is the
  Voigt shear modulus. Eliminating the cubic elastic strain gives
  $\Delta K_{c1}^{\rm ms}=B^2[1/(2C_{44})-1/(C_{11}-C_{12})]$ in $\mathrm{J/m^3}$.
  With $(C_{11},C_{12},C_{44})=(200,100,80)\,\mathrm{GPa}$ and $\lambda_s=20\,\mathrm{ppm}$,
  the values are $\mu_V=68\,\mathrm{GPa}$, $B=-4.08\,\mathrm{MPa}$ and
  $\Delta K_{c1}^{\rm ms}=-62.424\,\mathrm{J/m^3}$.
- **Hexagonal symmetry** ($c \parallel \hat{\mathbf{c}}_3$, four independent Fullmag constants
  $B_1^{\text{hex}}, B_2^{\text{hex}}, B_3^{\text{hex}}, B_4^{\text{hex}}$):
  $$
  e_{\text{mel}}^{\text{sym,hex}} = B_1^{\text{hex}}\!\left(\tilde{\varepsilon}_{11}\tilde{m}_1^2 + 2\tilde{\varepsilon}_{12}\tilde{m}_1\tilde{m}_2 + \tilde{\varepsilon}_{22}\tilde{m}_2^2 - \tfrac{1}{3}(\tilde{\varepsilon}_{11}+\tilde{\varepsilon}_{22})\right)
  + B_2^{\text{hex}}(\tilde{\varepsilon}_{11}+\tilde{\varepsilon}_{22})\!\left(\tilde{m}_3^2-\tfrac{1}{3}\right)
  + B_3^{\text{hex}}\tilde{\varepsilon}_{33}\!\left(\tilde{m}_3^2-\tfrac{1}{3}\right)
  + 2 B_4^{\text{hex}}(\tilde{\varepsilon}_{13}\tilde{m}_1\tilde{m}_3 + \tilde{\varepsilon}_{23}\tilde{m}_2\tilde{m}_3).
  $$
- **Consistent anisotropy pairs (Kittel 1949):** Expanding the eigenstrain functional
  $U_{\text{eigen}}[\mathbf{m}, \mathbf{u}] := \frac{1}{2}\int_{\Omega_{\text{mech}}} (\boldsymbol{\varepsilon} - \boldsymbol{\varepsilon}^{\text{mag}}):\mathbf{C}:(\boldsymbol{\varepsilon} - \boldsymbol{\varepsilon}^{\text{mag}})\,dV$ [$\mathrm{J}$]
  yields the exact integrated-energy identity $E_{\text{ani}}(K_{c1}^{\text{clamped}}) + E_{\text{el}} + E_{\text{mel}}^{\text{sym}} = E_{\text{ani}}(K_{c1}^{\text{free}}) + U_{\text{eigen}} - E_0^{\text{const}}$
  (equivalently, in pointwise energy densities [$\mathrm{J\,m^{-3}}$]: $e_{\text{ani}}(K_{c1}^{\text{clamped}}) + e_{\text{el}} + e_{\text{mel}}^{\text{sym}} = e_{\text{ani}}(K_{c1}^{\text{free}}) + u_{\text{eigen}} - e_0^{\text{const}}$).
  Therefore the two physically consistent, double-counting-free pairs are
  $(K_{c1}^{\text{free}}, U_{\text{eigen}})$ (`anisotropy_reference = "stress_free"`, default in v2,
  implemented by adding $\Delta K_{c1}^{\text{ms}}$ internally to $K_{c1}^{\text{free}}$) and
  $(K_{c1}^{\text{clamped}}, E_{\text{el}} + E_{\text{mel}}^{\text{sym}})$ (`anisotropy_reference = "clamped"`).
- **Isotropic offset relative to legacy Mode 1 (`prescribed_strain`):** Existing one-way Mode 1
  kernels in `crates/fullmag-engine/src/magnetoelastic.rs` (`e_mel_density_single`, line 195) and
  `backends/fem/cpu/mfem/interactions/magnetoelastic_prescribed_strain.cpp` (`compute_magnetoelastic_field`, line 66)
  compute $e_{\text{mel}}^{\text{legacy}} = B_1\sum_i m_i^2\varepsilon_{ii} + 2B_2(\dots) = e_{\text{mel}}^{\text{sym,cub}} + \frac{1}{3}B_1\operatorname{tr}\boldsymbol{\varepsilon}$.
  For prescribed strain with $|\mathbf{m}|=1$, the isotropic offset $-\frac{1}{3}B_1\operatorname{tr}\boldsymbol{\varepsilon}$
  does not alter $\mathbf{H}_{\text{mel}}^{\text{sym}}$ or LLG trajectories, whereas for pure
  hydrostatic strain $\varepsilon_{ii}=a$ legacy Mode 1 reports $B_1 a$ while canonical traceless v2
  reports $0$ (mandatory in bidirectional mechanics to prevent an unphysical hydrostatic stress
  $+\frac{1}{3}B_1\mathbf{I}_3$ in demagnetized states).

#### Finite-strain boundary of the small-strain model

For a reference-volume energy depending on Green–Lagrange strain the chain rule gives

```{math}
:label: eq-mel-piola-pair
\mathbf F=\mathbf I+\nabla\mathbf u,\qquad
\mathbf E=\tfrac12(\mathbf F^{\mathsf T}\mathbf F-\mathbf I),\qquad
\mathbf S=\partial_{\mathbf E} W,\qquad
\mathbf P=\partial_{\mathbf F} W=\mathbf F\mathbf S .
```

Here the gradient is taken in the reference body, $\mathbf I$ is the identity and
$\mathbf S$ is symmetric. This follows by contracting $\mathbf S$ with the symmetric
part of $\mathbf F^{\mathsf T}\delta\mathbf F$. It applies separately to each energy
contribution. The finite-strain snapshots `pk1_stress` and `pk2_stress` refer to the
same **elastic** stored energy. They exclude viscous, imposed, magnetic and rotational
stresses. The balance of momentum uses the full force. In particular a separate
rotation term depending directly on the displacement gradient must be differentiated
separately. For linear stretch $F_{11}=1+a$ along a saturated cubic magnet,
$\partial_a e_{\mathrm{mel}}=2 B_1(1+a)/3$ for the symmetric coupling to $\mathbf E$.

At the public snapshot boundary, `gl_strain` stores the dimensionless components
of $\mathbf E$ in tensor order `xx, yy, zz, yz, xz, xy`. In FDM convert the three
engineering shear components once, by dividing them by two. The FEM tensor
values require no such conversion. `pk2_stress` stores the six elastic components
of $\mathbf S$ in this same order in Pa. `pk1_stress` stores all nine elastic
components of $\mathbf P$ in row-major order in Pa. A general $\mathbf P$ can
be nonsymmetric. These fields require Green–Lagrange kinematics. Interpret them
only on the finite-strain region when the mesh contains several materials.

The v2.2 FDM CPU and CUDA implementations assemble the symmetric magnetic stress
before the Piola transformation. FEM CPU and GPU must reject active magnetostriction
with Green–Lagrange mechanics until their magnetic load, energy, field and Newton
tangent use this same strain measure. The pure hyperelastic tests in G13.3 and
the small-strain coupling tests in G1 do not qualify their intersection.
This restriction concerns the combined model only. The material and stage
kinematics are both relevant to admission. No automatic change of device, model
or strain measure is allowed.

### 2.4 Melcher–Bonsall rotational coupling to consistent order $\mathcal{O}(\omega^2)$

Objectivity of magnetocrystalline anisotropy under rigid lattice rotation $\mathbf{R}_{\text{lat}} = \exp(\boldsymbol{\omega})$
replaces $\mathbf{m}$ by $\mathbf{m}_{\text{lat}} = \mathbf{R}_{\text{lat}}^{\mathsf{T}}\mathbf{m} = (\mathbf{I} - \boldsymbol{\omega} + \frac{1}{2}\boldsymbol{\omega}^2)\mathbf{m} + \mathcal{O}(\omega^3)$.
Truncating **consistently to $\mathcal{O}(\omega^2)$ across all three quantities**
$(E_{\text{mel}}^{\text{rot}}, \mathbf{H}_{\text{mel}}^{\text{rot}}, \boldsymbol{\sigma}^{\text{rot}})$
preserves the exact Goldstone zero mode $\omega_{\text{Goldstone}} = 0$ and linearized angular
momentum conservation:

```{math}
:label: eq-mel-rotational-melcher
\begin{aligned}
e_{\text{mel}}^{\text{rot}}(\mathbf{m}, \boldsymbol{\omega}) &= e_{\text{rot}}^{(1)}(\mathbf{m}, \boldsymbol{\omega}) + e_{\text{rot}}^{(2)}(\mathbf{m}, \boldsymbol{\omega}), \\
e_{\text{rot}}^{(1)}(\mathbf{m}, \boldsymbol{\omega}) &= -\frac{\partial e_{\text{ani}}(\mathbf{m})}{\partial m_i}\,\omega_{ij} m_j
= \mu_0 M_s\,H_{\text{ani},i}(\mathbf{m})\,\omega_{ij} m_j
\;\xrightarrow{K_{u1}}\; -2 K_{u1}(\mathbf{m}\cdot\hat{\mathbf{e}}_u)\,(m_i \omega_{ij} e_{u,j}), \\
e_{\text{rot}}^{(2)}(\mathbf{m}, \boldsymbol{\omega}) &= \frac{1}{2}\frac{\partial e_{\text{ani}}}{\partial m_i}\,\omega_{ik}\omega_{kj} m_j + \frac{1}{2}\frac{\partial^2 e_{\text{ani}}}{\partial m_i \partial m_k}\,\omega_{ij} m_j\,\omega_{kl} m_l, \\
\sigma^{\text{rot}}_{ij} &:= \frac{\partial e_{\text{mel}}^{\text{rot}}}{\partial(\partial_j u_i)} = -\sigma^{\text{rot}}_{ji}, \qquad
\sigma^{\text{rot},(1)}_{ij}(\mathbf{m}) = \frac{1}{2}\mu_0 M_s\left(H_{\text{ani},i} m_j - H_{\text{ani},j} m_i\right).
\end{aligned}
```

For uniaxial anisotropy $K_{u1}[1 - (\mathbf{m}\cdot\hat{\mathbf{e}}_u)^2]$, the leading rotational
field and stress have the unambiguous signs
$H_{\text{mel},u,i}^{\text{rot},(1)} = +\frac{2 K_{u1}}{\mu_0 M_s}[(m_k\omega_{kl}e_{u,l})e_{u,i} + (\mathbf{m}\cdot\hat{\mathbf{e}}_u)\omega_{ij}e_{u,j}]$
and $\sigma^{\text{rot},(1)}_{u,ij} = -K_{u1}(\mathbf{m}\cdot\hat{\mathbf{e}}_u)(m_i e_{u,j} - m_j e_{u,i})$,
yielding Melcher's transverse-acoustic birefringence ratio $|B_2 - K_{u1}| / |B_2 + K_{u1}|$ for
single-polarization in-plane TA matrix elements (and $\sqrt{2}|B_2 - K_{u1}| / |B_2 + K_{u1}|$ for
the full 3D collinear doublet vs. perpendicular singlet). For cubic anisotropy $K_{c1}$,
$e_{\text{rot},\text{cub}}^{(1)} = 2 K_{c1}[m_1 m_2(m_1^2-m_2^2)\omega_{12} + m_2 m_3(m_2^2-m_3^2)\omega_{23} + m_1 m_3(m_1^2-m_3^2)\omega_{13}]$
together with $e_{\text{rot},\text{cub}}^{(2)}$ enters $\mathbf{K}_{uu}^{\text{rot}}$.

### 2.5 Barnett / Einstein–de Haas gyromagnetic–lattice angular momentum coupling (v2.1)

When `include_barnett_gyromagnetic = true` (Python `include_barnett_field=True` /
`include_barnett_gyromagnetic=True`), spin angular momentum
$\mathbf{S}_{\text{spin}} = \int_{\Omega_{\text{FM}}} \mathbf{s}_{\text{spin}}\,dV$ with density
$\mathbf{s}_{\text{spin}} = -\frac{\mu_0 M_s}{\gamma_0}\mathbf{m}$ ($\gamma_0 := \mu_0|\gamma_e| > 0$)
couples dynamically to the local lattice angular velocity
$\boldsymbol{\Omega}(\mathbf{x}, t) := \frac{1}{2}\nabla\times\mathbf{v}(\mathbf{x}, t) = \partial_t\boldsymbol{\theta}$.
In the co-moving lattice frame, magnetization experiences the exact SI Barnett field
$\mathbf{H}_{\text{Barnett}} = -\boldsymbol{\Omega}/\gamma_0$ while its time derivative transforms as
$(\partial_t\mathbf{m})_{\text{lat}} = \partial_t\mathbf{m} - \boldsymbol{\Omega}\times\mathbf{m}$.
Because $-\gamma_0\mathbf{m}\times(-\boldsymbol{\Omega}/\gamma_0) = +\mathbf{m}\times\boldsymbol{\Omega} = -\boldsymbol{\Omega}\times\mathbf{m}$,
the conservative precession term cancels $-\boldsymbol{\Omega}\times\mathbf{m}$ identically in the
inertial laboratory frame, leaving pure rotational Gilbert relaxation toward $\mathbf{H}_{\text{Barnett}}$
together with its thermodynamically reciprocal antisymmetric Einstein–de Haas (EdH) dissipative stress:

```{math}
:label: eq-mel-barnett-edh
\begin{aligned}
\partial_t\mathbf{m} &= -\gamma_0\,\mathbf{m}\times\mathbf{H}_{\text{eff}}
+ \alpha\,\mathbf{m}\times\left(\partial_t\mathbf{m} - \boldsymbol{\Omega}\times\mathbf{m}\right), \\
\boldsymbol{\tau}_{\text{Barnett}}(\mathbf{m}, \boldsymbol{\Omega}) &= \frac{1}{1+\alpha^2}\left[\alpha\,\mathbf{m}\times(\mathbf{m}\times\boldsymbol{\Omega}) - \alpha^2(\mathbf{m}\times\boldsymbol{\Omega})\right], \\
\sigma^{\text{EdH,diss}}_{ij} &= \frac{1}{2}\epsilon_{ijk}\tau^{\text{EdH}}_k, \qquad
\boldsymbol{\tau}^{\text{EdH}} = +\frac{\alpha\mu_0 M_s}{\gamma_0}\,\mathbf{m}\times\left(\partial_t\mathbf{m} - \boldsymbol{\Omega}\times\mathbf{m}\right), \\
P_{\text{Gilbert}}^{\text{rot}}(t) &= \int_{\Omega_{\text{FM}}} \frac{\alpha\mu_0 M_s}{\gamma_0}\left\|\partial_t\mathbf{m} - \boldsymbol{\Omega}\times\mathbf{m}\right\|^2 dV \ge 0.
\end{aligned}
```

- **Exact $\alpha = 0$ invariance:** For a lossless ferromagnet ($\alpha = 0$),
  $\boldsymbol{\tau}_{\text{Barnett}} \equiv \mathbf{0}$ and $\boldsymbol{\sigma}^{\text{EdH,diss}} \equiv \mathbf{0}$
  in the inertial laboratory frame; rotating the lattice produces zero spurious precession.
- **Exact quasistatic null:** In static equilibrium ($\mathbf{v} \equiv \mathbf{0}$, $\partial_t\mathbf{m} \equiv \mathbf{0}$),
  $\boldsymbol{\Omega} \equiv \mathbf{0}$ and $\boldsymbol{\sigma}^{\text{EdH,diss}} \equiv \mathbf{0}$.
- **Exact total angular momentum conservation:** The body torque density $\boldsymbol{\tau}_{\text{body}}^{\text{EdH}} = +\boldsymbol{\tau}^{\text{EdH}}$
  (since $\tau_{\text{body},k} = \epsilon_{kij}\sigma^{\text{EdH,diss}}_{ij} = +\tau^{\text{EdH}}_k$)
  equals $-\partial_t\mathbf{s}_{\text{spin}} + \mu_0 M_s(\mathbf{m}\times\mathbf{H}_{\text{eff}})$ pointwise,
  guaranteeing $\frac{d}{dt}(\mathbf{L}_{\text{lat}} + \mathbf{S}_{\text{spin}}) = \mathbf{0}$
  along any axis of rotational invariance of $\mathbf{H}_{\text{eff}}$ (such as $\hat{\mathbf{z}}$ under uniform $\mathbf{B}_{\text{ext}} = B_0\hat{\mathbf{z}}$).

### 2.6 Thin-film Nanson surface-tilt shape-rotation coupling (v2.1)

When `include_shape_rotation = true` with unit reference film normal $\hat{\mathbf{n}}_0$ ($\|\hat{\mathbf{n}}_0\| = 1$,
default $(0, 0, 1)$) and tangent projector $\mathbf{P}_\perp := \mathbf{I} - \hat{\mathbf{n}}_0\hat{\mathbf{n}}_0^{\mathsf{T}}$,
Nanson's formula gives the exact linearized surface-normal tilt $\mathbf{s}(\mathbf{G}) := -\mathbf{P}_\perp(\mathbf{G}^{\mathsf{T}}\hat{\mathbf{n}}_0)$
from the full displacement gradient $G_{ij} = \partial_j u_i = \varepsilon_{ij} + \omega_{ij}$.
For $\hat{\mathbf{n}}_0 = \hat{\mathbf{z}}$, $s_x = -\partial_x u_z = -(\varepsilon_{xz} - \omega_{xz})$ and
$s_y = -\partial_y u_z = -(\varepsilon_{yz} - \omega_{yz})$, so pure thickness shear $\mathbf{u} = (\gamma z, 0, 0)$
produces $\mathbf{s} \equiv \mathbf{0}$ identically (exact HBAR null test) while pure bending tilt
$\mathbf{u} = (0, 0, -\theta_0 x)$ produces $\mathbf{s} = (+\theta_0, 0, 0)$.
Expanding the thin-film shape-anisotropy energy $\frac{1}{2}\mu_0 M_s^2 (\mathbf{m}\cdot\hat{\mathbf{n}}_{\text{def}})^2$
with unit-normalized $\hat{\mathbf{n}}_{\text{def}} = (\hat{\mathbf{n}}_0 + \mathbf{s})/\sqrt{1+\|\mathbf{s}\|^2}$
consistently to $\mathcal{O}(\|\mathbf{s}\|^2)$ yields the deformation increment, exact variational field,
asymmetric first-Piola stress, and mechanical tangent stiffness:

```{math}
:label: eq-mel-shape-rotation-nanson
\begin{aligned}
\mathbf{s}(\mathbf{G}) &:= -\mathbf{P}_\perp\left(\mathbf{G}^{\mathsf{T}}\hat{\mathbf{n}}_0\right), \qquad m_n := \mathbf{m}\cdot\hat{\mathbf{n}}_0, \qquad \mathbf{m}_\perp := \mathbf{P}_\perp\mathbf{m}, \\
e_{\text{shape}}^{\text{def}}(\mathbf{m}, \mathbf{G}) &= \mu_0 M_s^2\left[m_n(\mathbf{m}\cdot\mathbf{s}) + \frac{1}{2}\left((\mathbf{m}\cdot\mathbf{s})^2 - m_n^2\|\mathbf{s}\|^2\right)\right], \\
\mathbf{H}_{\text{mel}}^{\text{shape}}(\mathbf{m}, \mathbf{G}) &= -M_s\left[\left(\mathbf{m}\cdot\mathbf{s} - m_n\|\mathbf{s}\|^2\right)\hat{\mathbf{n}}_0 + \left(m_n + \mathbf{m}\cdot\mathbf{s}\right)\mathbf{s}\right], \\
\sigma^{\text{shape}}_{ij}(\mathbf{m}, \mathbf{G}) &:= \frac{\partial e_{\text{shape}}^{\text{def}}}{\partial G_{ij}} = -n_{0,i}\,p^{\text{shape}}_j, \qquad
\mathbf{p}^{\text{shape}} := \mu_0 M_s^2\left[\left(m_n + \mathbf{m}\cdot\mathbf{s}\right)\mathbf{m}_\perp - m_n^2\mathbf{s}\right], \\
\mathbf{K}_{ss}^{\text{shape}}(\mathbf{m}) &:= \frac{\partial^2 e_{\text{shape}}^{\text{def}}}{\partial\mathbf{s}\,\partial\mathbf{s}^{\mathsf{T}}} = \mu_0 M_s^2\left(\mathbf{m}_\perp\mathbf{m}_\perp^{\mathsf{T}} - m_n^2\mathbf{P}_\perp\right).
\end{aligned}
```

Retaining the full $\mathcal{O}(\|\mathbf{s}\|^2)$ term ensures exact Goldstone rotational invariance:
for any joint rigid tilt $\mathbf{u} = \boldsymbol{\theta}\times\mathbf{x}$, $\mathbf{m}' = \exp(\boldsymbol{\omega})\mathbf{m}_0$,
the sum $e_{\text{shape}}^{\text{static}}(\mathbf{m}') + e_{\text{shape}}^{\text{def}}(\mathbf{m}', \mathbf{G})$ is invariant through $\mathcal{O}(\|\boldsymbol{\theta}\|^2)$.

### 2.7 Equations of motion, free surface, $\Gamma_{\text{FM/NM}}$ jump, and multi-component Fredholm contract

The total (generally asymmetric) stress is
$\sigma_{ij} = \sigma^{\text{el}}_{ij} + \sigma^{\text{mel}}_{ij} + \sigma^{\text{rot}}_{ij} + \sigma^{\text{shape}}_{ij} + \sigma^{\text{EdH,diss}}_{ij} + \sigma^{\text{visc}}_{ij} + \sigma^{\text{drive}}_{ij}$,
where $\sigma^{\text{visc}}_{ij} = \eta^{\text{lab}}_{ijkl}\varepsilon_{kl}(\mathbf{v}) = \eta^{\text{lab}}_{ijkl}\dot{\varepsilon}_{kl}(\mathbf{u})$
(equivalently $\boldsymbol{\sigma}^{\text{visc}} = \boldsymbol{\eta}^{\text{lab}}:\boldsymbol{\varepsilon}(\mathbf{v}) = \boldsymbol{\eta}^{\text{lab}}:\dot{\boldsymbol{\varepsilon}}(\mathbf{u})$, units $\mathrm{Pa}$).
A passive Kelvin–Voigt material satisfies $\dot\varepsilon_V^T\eta\dot\varepsilon_V\ge0$
for every engineering strain rate. The zero tensor and singular positive semidefinite tensors
are admitted. The numerical eigenvalue tolerance is $10^{-12}\|\eta\|_F$. Scaling by the largest
absolute entry before diagonalization preserves this test across viscosity magnitudes.
Elastodynamics evolves $\partial_t\mathbf{u} = \mathbf{v}$ and
$\rho\partial_t\mathbf{v} = \nabla\cdot\boldsymbol{\sigma} + \mathbf{f}_{\text{ext}} - \eta_M\rho\mathbf{v}$
on $\Omega_{\text{mech}}$ coupled with LLG (plus $\boldsymbol{\tau}_{\text{Barnett}}$ when active) on $\Omega_{\text{FM}}$ using
$\mathbf{H}_{\text{eff}} = \mathbf{H}_{\text{mag}} + \mathbf{H}_{\text{mel}}^{\text{sym}} + \mathbf{H}_{\text{mel}}^{\text{rot}} + \mathbf{H}_{\text{mel}}^{\text{shape}}$.

For a staggered FDM Verlet kick of duration `h = dt / 2`, discretize the
velocity-proportional Rayleigh and absorbing-layer damping rate `gamma`
(in inverse seconds) at the midpoint. With `c = gamma h / 2` and the
non-damping impulse per mass `q`, the update is
`v_new = ((1 - c) v_old + q) / (1 + c)`. Use the same rule for split
interface faces and on CUDA. A pulse followed by free decay checks the
CPU/GPU energy trace. Energy loss alone does not measure reflectivity.

Variation of the action $\delta\mathcal{S} = 0$ yields the exact free-surface traction condition on
$\partial\Omega_{\text{free}} \cap \partial\Omega_{\text{FM}}$ and jump condition across the
bonded heterostructure interface $\Gamma_{\text{FM/NM}}$ ($\mathbf{n} \equiv \mathbf{n}_{\text{FM}\to\text{NM}}$):

```{math}
:label: eq-mel-free-surface-traction
\left(\boldsymbol{\sigma}^{\text{el}} + \boldsymbol{\sigma}^{\text{visc}} + \boldsymbol{\sigma}^{\text{drive}}\right) \cdot \mathbf{n}
= -\left(\boldsymbol{\sigma}^{\text{mel}} + \boldsymbol{\sigma}^{\text{rot}} + \boldsymbol{\sigma}^{\text{shape}} + \boldsymbol{\sigma}^{\text{EdH,diss}}\right) \cdot \mathbf{n}
\qquad \text{on } \partial\Omega_{\text{free}} \cap \partial\Omega_{\text{FM}},
```
(so any interior drive stress $\boldsymbol{\sigma}^{\text{drive}}$ whose support reaches
$\partial\Omega_{\text{free}}$ contributes directly to the total zero-traction boundary condition
$\boldsymbol{\sigma}\cdot\mathbf{n} = \mathbf{0}$, and equivalently to the $\Gamma_{\text{FM/NM}}$
jump condition across internal interfaces).

```{math}
:label: eq-mel-fm-nm-jump
\llbracket \mathbf{u} \rrbracket_{\Gamma_{\text{FM/NM}}} = \mathbf{0}, \qquad
\llbracket \mathbf{v} \rrbracket_{\Gamma_{\text{FM/NM}}} = \mathbf{0}, \qquad
\left(\boldsymbol{\sigma}^{\text{el}}_{\text{NM}} + \boldsymbol{\sigma}^{\text{visc}}_{\text{NM}}
- \boldsymbol{\sigma}^{\text{el}}_{\text{FM}} - \boldsymbol{\sigma}^{\text{visc}}_{\text{FM}}\right) \cdot \mathbf{n}
+ \llbracket \boldsymbol{\sigma}^{\text{drive}} \cdot \mathbf{n} \rrbracket_{\Gamma_{\text{FM/NM}}}
= \left(\boldsymbol{\sigma}^{\text{mel}}_{\text{FM}} + \boldsymbol{\sigma}^{\text{rot}}_{\text{FM}} + \boldsymbol{\sigma}^{\text{shape}}_{\text{FM}} + \boldsymbol{\sigma}^{\text{EdH,diss}}_{\text{FM}}\right) \cdot \mathbf{n}.
```

**Multi-component Fredholm contract in quasistatics ($\Omega_{\text{mech}} = \bigsqcup_{s=1}^{N_{\text{comp}}} \Omega_{\text{mech}}^{(s)}$):**
Each unconstrained connected component $s$ contributes up to $6$ rigid-body modes
($d_{\text{null}} = \sum_s d_{\text{null}}^{(s)} \le 6 N_{\text{free\_comp}}$, reduced from $6$ to $4$
when $\mathbf{K}_{\text{rot,2}}(\mathbf{m}_0) \succ 0$ stiffens transverse rotations on an easy axis).
Symmetric $\boldsymbol{\sigma}^{\text{mel}}$ is automatically self-equilibrated on every component $s$.
For a prescribed displacement $u_D$, test the assembled load $b=f-K_{\rm stat}u_D$
on the free degrees of freedom of each component before choosing its rigid-body gauge.
Equal and opposite forces on two disconnected bodies still violate static equilibrium.
After restoring the gauge, certify $r=b-K_{\rm stat}u_{\rm free}$ on every physically
free degree of freedom, including degrees pinned solely for factorization.
For a zero right-hand side report the absolute residual. For nonzero load report
$\|r\|_2/\|b\|_2$, including solves that reuse an unchanged factorization.
When `include_lattice_rotation = true` or `include_shape_rotation = true`, admissibility of unconstrained rotations on component $s$
requires **both** zero net magnetic torque
$\boldsymbol{\tau}_{\text{mag}}^{(s)} := \int_{\Omega_{\text{FM}}\cap\Omega_{\text{mech}}^{(s)}} \mu_0 M_s (\mathbf{H}_{\text{ani}} \times \mathbf{m})\,dV = \mathbf{0}$
and positive semidefiniteness of the **full static Hessian**
$\mathbf{K}_{\text{stat}}(\mathbf{m}_0) = \mathbf{K} + \mathbf{K}_{\text{rot,2}}(\mathbf{m}_0) + \mathbf{K}_{\text{shape}}(\mathbf{m}_0) \succeq \mathbf{0}$.
Collinear equilibria ($\mathbf{m}_0 \parallel \mathbf{H}_{\text{ext}} \parallel \hat{\mathbf{e}}_{\text{easy}}$)
satisfy $\boldsymbol{\tau}_{\text{mag}}^{(s)} = \mathbf{0}$ and are admissible; nonzero net torque or
negative curvature on a free component fails closed and requires clamping ($\partial\Omega_{D,s} \neq \emptyset$)
or full `elastodynamics`.

### 2.8 Continuum power identity, acoustic drives (IDT / Thomsen), FDT thermal bath, and ADE-CFS-PML

With potential energy $E_{\text{pot}}[\mathbf{m}, \mathbf{u}, t] := E_{\text{mag}} + E_{\text{el}} + E_{\text{mel}}^{\text{sym}} + E_{\text{mel}}^{\text{rot}} + E_{\text{shape}}^{\text{def}}$
and total Hamiltonian $E_{\text{tot}}(t) \equiv \mathcal{H}_{\text{tot}}(t) := T[\mathbf{v}] + E_{\text{pot}}[\mathbf{m}, \mathbf{u}, t]$,
any smooth solution satisfies the exact power balance (counting internal drive stress power
$-\int_{\Omega_{\text{mech}}}\boldsymbol{\sigma}^{\text{drive}}:\nabla\mathbf{v}\,dV$ **exactly once**, with $P_{\text{Gilbert}}$ upgraded to $P_{\text{Gilbert}}^{\text{rot}} \ge 0$ when Barnett/EdH coupling is active):

```{math}
:label: eq-mel-power-identity
\begin{aligned}
\frac{d E_{\text{tot}}}{dt} &= P_{\text{drive}}(t) - P_{\text{Gilbert}}(t) - P_{\text{mech}}(t), \\
P_{\text{drive}}(t) &= -\mu_0 \int_{\Omega_{\text{FM}}} M_s\,\mathbf{m}\cdot\partial_t\mathbf{H}_{\text{ext}}\,dV
+ \int_{\Omega_{\text{mech}}} \mathbf{f}_{\text{ext}}\cdot\mathbf{v}\,dV
- \int_{\Omega_{\text{mech}}} \sigma^{\text{drive}}_{ij}\,\frac{\partial v_i}{\partial x_j}\,dV
+ \int_{\partial\Omega_N} \mathbf{t}_{\text{ext}}\cdot\mathbf{v}\,dS
+ \int_{\partial\Omega_D} (\boldsymbol{\sigma}\cdot\mathbf{n})\cdot\mathbf{v}_D\,dS, \\
P_{\text{mech}}(t) &= \int_{\Omega_{\text{mech}}} \left[\left(\eta_M + \Delta\eta_{\text{ABL}}(\mathbf{x})\right)\rho|\mathbf{v}|^2 + \dot{\varepsilon}_{ij}\eta^{\text{lab}}_{ijkl}\dot{\varepsilon}_{kl}\right] dV \ge 0.
\end{aligned}
```

**Uniform mechanical loads.** A body force density `f` acts in global axes
and has units of N/m³ of the reference body. In a displacement solve the work of a
uniform, prescribed external stress `T` (Pa) is positive for increasing
strain along the load. Its contribution to the potential is
$-\int_{\Omega_{\mathrm{mech}}}\mathbf T:\boldsymbol\varepsilon\,dV$ in
small strain. Add `−T` to the internal stress in the residual, without changing
the sign of independent drive stresses. For a free cubic body with axes aligned
to the lab and magnetization along x, use
$\mathbf T=a(C_{11}-C_{12})\operatorname{diag}(1,-1/2,-1/2)$.
The axial strain must be $\lambda_{100}+a$. Reversing the stress reverses the
increment. This is the signed-load test in `examples/validation/magnetoelastic_uniform_loads.py`.

With prescribed kinematics, a strain input is an engineering Voigt vector
`[xx, yy, zz, 2yz, 2xz, 2xy]`. A prescribed stress uses the six tensor
components in Pa with no shear factor. Conversion from stress to strain requires
the elastic compliance of the material. Body forces require a displacement
solve. Never silently omit a load when a mode cannot represent it.

For Green–Lagrange kinematics the material stress input is PK2. The potential
contains $-\mathbf T:\mathbf E$ per reference volume and contributes
$-\mathbf F\mathbf T$ to PK1. The FDM finite-strain operator applies this
transformation. The FEM constant linear load vector cannot represent it or its
tangent, so FEM rejects prescribed stress with this kinematics. One-way FEM
requires a single cubic coupling and one prescribed strain. One-way modular
FDM superposes strains and stresses using the local positive-definite stiffness.
The legacy coupling has a single strain slot.

For Run with FEM generalized-alpha elastodynamics, the dimensionless
`rho_inf` in [0, 1] sets the high-frequency spectral radius of the time
integrator. The default is 0.8. The limit 1 retains high-frequency response,
whereas 0 imposes maximum algorithmic damping. It is independent of material
losses, and is inapplicable to central differences. The planner consumes
`problem_meta.runtime_metadata.mechanical_policy.rho_inf`.

For 3D small-strain elasticity, the optional Run or Relax parameter
`mechanical_layout="lebedev_4grid"` requests four staggered grids on the
reference CPU FDM backend. It is carried in the same mechanical policy.
Only quasistatic and Verlet dynamics are eligible. A monolayer uses plane
stress and cannot implement that request. GPU and native HPC, finite strain,
slip interfaces, thermal noise, absorbing boundaries and piezoelectric
coupling are outside this layout's domain. Omitting the override preserves
the normal automatic grid choice. Validation must check both accepted
values (including a zero spectral radius) and incompatible schemes.

A nonlinear stage accepts a nonnegative absolute residual tolerance
`newton_atol` through the Run or Relax stage and
`problem_meta.runtime_metadata.mechanical_policy.newton_atol`. Omitting the
parameter selects the IR default of 1e-12. Zero means that only an exactly
zero norm satisfies the absolute test. The relative test remains active.
For FEM, the threshold is applied to the norm of the residual force on free
degrees of freedom in N. FDM uses a scaled residual criterion, multiplying
the specified tolerance by the smaller of one and the numerical minimum
cell face area in square metres (the in-plane cell area for plane stress).
This scaling tightens the force threshold on fine meshes. A positive value
does not impose the same absolute force cutoff in the two discretizations.
For a clamped, laterally constrained cube of side 4 nm, the prescribed
nominal traction of 50 kPa gives a total force of 8e-13 N. With zero
absolute tolerance, the measured axial PK1 must recover that traction,
including when the initial unbalanced force falls below the default.

Prescribed displacements are lengths. An imposed strain of 1 ppm over
40 nm corresponds to 4e-14 m. A convergence check against a reference
length of one metre would hide that entire increment. At each Newton
load step, compare the essential displacement mismatch with the scale
of the prescribed displacement. For a force-free interior with nonzero
boundary motion, the free equations have effective load
`b_f - K_fc u_c`. Normalize the residual of the original free equations
by this reduced right-hand side. Reactions at constrained DOFs are
excluded. Test positive imposed stretch against
`E_zz = delta/L + (delta/L)^2 / 2` and reject orientation reversal with
a deformation-Jacobian diagnostic. A generic linear solve error does not
demonstrate the latter check.

A displacement sample at step zero is an initial condition. In pure
elastodynamics the number of accepted advances excludes this observation.
The recorded endpoint can snap to the requested end within roundoff, but
the integration interval must stay at or below its nominal cap. Exceeding
the cap by one ulp can trigger a second subcycle through the ceiling rule.
A strict-device receipt counts control transfers per attempt and accumulates
each attempt once. Equal-work Verlet prefixes with no intermediate field
output should have linear control read counts and byte totals.

A positive duration in a pure elastic stage must advance the physical clock,
including durations below 1 fs. Clip the last step to the remaining interval
and account for floating-point roundoff relative to the physical time scale.
Output scheduling and termination of time integration are separate decisions.

In pure FEM GPU mechanics, a completed step must record the observed device
operators and any transfers or fallback through the native execution receipt.
The mechanical RHS is mandatory. A nonlinear step can satisfy its convergence
criterion at the first residual check. Such a step has no linear correction
and must not claim one. Retain the union of validated operators over accepted
steps. Label the actual mechanical scheme independently of the LLG integrator.
An initial sample without a step cannot certify device execution.

**Elastic absorbing layers.** The added mass-proportional damping rate is
$\Delta\eta_{\mathrm{ABL}}=\eta_{\max}p(s)$ in $\mathrm{s}^{-1}$ inside a band of
width $L$ (m). Let $d$ be the inward distance from the outer face, $0\leq d\leq L$.
For ramp width $0<r\leq L$, use $s=\min(1,(L-d)/r)$ and zero contribution outside
the band. Multiple selected faces of one layer use the maximum weight. The
normalized profile is dimensionless. For the hyperbolic tangent,
$p(s)=(1+\tanh(4s-2)/\tanh(2))/2$. A requested *amplitude* reflection
$0<R<1$ sets an engineering estimate based on two-way attenuation of a weakly
damped wave. Inside the layer, for the estimated maximum wave speed $v_{\max}$,

```{math}
:label: eq-mel-abl-profile
\Delta\eta_{\mathrm{ABL}}=\eta_{\max}p(s),\qquad
s=\min(1,(L-d)/r),\qquad
\eta_{\max}=\frac{-v_{\max}\log(R)}{L-r+r\int_0^1p(s)\,ds}.
```

The last equality applies only when a reflection target is supplied. This does not certify
the reflection of a discretized wave at arbitrary frequency and angle. Check
the returned pulse and energy balance independently. In particular a separate
ramp width, a user-specified profile and a region mask must retain their meaning.
Reject unsupported active geometry, frame or profile combinations before solving.
A bounding box cannot stand in for a user-defined distance or a region boundary.

- **Acoustic drives:** Surface interdigital transducers (`IDT`) apply $\mathbf{t}_{\text{drive}}(\mathbf{x}, t) = \mathbf{t}_0 \Phi_{\text{IDT}}(\mathbf{x}_\parallel) g_{\text{env}}(t)\cos(\omega_{\text{drive}} t + \phi_0)$
  on $\partial\Omega_N$ (or surrogate volume piezoelectric stress $\sigma^{\text{piezo}}_{ij} = -e^{\text{lab}}_{kij} E_k$).
  Ultrafast optical pump–probe excitation applies a Thomsen thermoelastic stress pulse
  $\sigma^{\text{laser}}_{ij}(\mathbf{x}, t) = -\beta^{\text{th,lab}}_{ij}\Delta T(\mathbf{x}, t)$,
  generating the exact 1D bipolar strain pulse
  $\varepsilon_{zz}(z, t) = \varepsilon_0[e^{-z/\zeta_{\text{opt}}} - \frac{1}{2}e^{-|z-c_L t|/\zeta_{\text{opt}}}\operatorname{sgn}(z-c_L t) - \frac{1}{2}e^{-(z+c_L t)/\zeta_{\text{opt}}}]$
  with phase inversion upon free-surface reflection.
- **Langevin thermal bath (FDT):** For fixed temperature $T > 0$ and an **autonomous static
  potential** $E_{\text{pot},0}[\mathbf{m}, \mathbf{u}]$ (Hamiltonian $\mathcal{H}_0 = T[\mathbf{v}] + E_{\text{pot},0}[\mathbf{m}, \mathbf{u}]$,
  stationary Gibbs–Boltzmann distribution $\propto \exp(-\mathcal{H}_0 / (k_B T))$), three
  independent Gaussian white noises satisfy
  $\langle f^{\text{th}}_i(\mathbf{x}, t) f^{\text{th}}_j(\mathbf{x}', t')\rangle = 2 k_B T \eta_M\rho\delta_{ij}\delta(\mathbf{x}-\mathbf{x}')\delta(t-t')$
  and $\langle \boldsymbol{\sigma}^{\text{th}}_V(\mathbf{x}, t) (\boldsymbol{\sigma}^{\text{th}}_V(\mathbf{x}', t'))^{\mathsf{T}}\rangle = 2 k_B T \boldsymbol{\eta}_V^{\text{lab}}\delta(\mathbf{x}-\mathbf{x}')\delta(t-t')$
  (alongside Brown's magnetic thermal field). Excluding zero RBM modes, every real harmonic eigenmode
  $\omega_n > 0$ equilibrates to $\langle E_{\text{kin},n}\rangle = \frac{1}{2}k_B T$ and
  $\langle E_{\text{pot},n}\rangle = \frac{1}{2}k_B T$, i.e. **$\langle E_{\text{tot},n}\rangle = k_B T$
  total energy per mode**.
- **Displacement-form `ADE-CFS-PML` (no time integral):** Under $\exp(+\mathrm{i}\omega t)$ with
  complex stretch $s_j(x_j, \omega) = \kappa_{\text{PML},j} + d_{\text{PML},j}/(\alpha_{\text{CFS},j} + \mathrm{i}\omega)$,
  exact partial fractions yield a local first-order memory ODE for $\psi_{ij}(\mathbf{x}, t)$:

```{math}
:label: eq-mel-ade-cfs-pml
\frac{1}{s_j(\omega)} = \frac{1}{\kappa_{\text{PML},j}} - \frac{d_{\text{PML},j} / \kappa_{\text{PML},j}^2}{\left(\alpha_{\text{CFS},j} + d_{\text{PML},j} / \kappa_{\text{PML},j}\right) + \mathrm{i}\omega}, \qquad
\frac{\partial \psi_{ij}}{\partial t} + \left(\alpha_{\text{CFS},j} + \frac{d_{\text{PML},j}}{\kappa_{\text{PML},j}}\right)\psi_{ij} = -\frac{d_{\text{PML},j}}{\kappa_{\text{PML},j}^2}\frac{\partial u_i}{\partial x_j}, \qquad
\widetilde{\frac{\partial u_i}{\partial x_j}} = \frac{1}{\kappa_{\text{PML},j}}\frac{\partial u_i}{\partial x_j} + \psi_{ij}.
```

---

(shared-mel-symbols-and-si-units)=
## 3. Symbols and SI units

| Token | Meaning | SI unit |
|---|---|---|
| $\mathbf{m}$ | reduced magnetization $\mathbf{M}/M_s$ | $1$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | vacuum permeability | $\mathrm{T\,m\,A^{-1}}$ |
| $\mathbf{u}$ | mechanical displacement vector | $\mathrm{m}$ |
| $\mathbf{v}$ | mechanical velocity $\partial_t \mathbf{u}$ | $\mathrm{m\,s^{-1}}$ |
| $\boldsymbol{\varepsilon}$ | symmetric small-strain tensor | $1$ |
| $\boldsymbol{\varepsilon}_V$ | engineering Voigt strain vector | $1$ |
| $\boldsymbol{\varepsilon}_{\text{ten}}$ | tensor-shear Voigt strain vector | $1$ |
| $\mathbf F$ | deformation gradient in the reference configuration | $1$ |
| $\mathbf E$ | Green–Lagrange strain tensor | $1$ |
| $W$ | stored energy per reference volume for the selected contribution | $\mathrm{J\,m^{-3}}$ |
| $\mathbf S$ | second Piola–Kirchhoff stress conjugate to Green–Lagrange strain | $\mathrm{Pa}$ |
| $\mathbf P$ | first Piola–Kirchhoff stress conjugate to the deformation gradient | $\mathrm{Pa}$ |
| $\mathbf I$ | identity tensor | $1$ |
| $a$ | uniaxial engineering extension | $1$ |
| $\boldsymbol{\varepsilon}^{\text{mag}}$ | magnetostrictive eigenstrain tensor | $1$ |
| $\boldsymbol{\omega}$ | antisymmetric lattice rotation tensor | $1$ |
| $\boldsymbol{\sigma}$ | total first-order stress tensor | $\mathrm{Pa}$ |
| $\boldsymbol{\sigma}^{\text{rot}}$ | antisymmetric Melcher rotational stress tensor | $\mathrm{Pa}$ |
| $\mathbf{C}_V^{\text{lab}}$ | lab-frame Voigt elastic stiffness matrix | $\mathrm{Pa}$ |
| $\mathbf{M}_\sigma$ | stress Bond rotation matrix | $1$ |
| $\mathbf{R}$ | crystal-to-lab rotation matrix in $SO(3)$ | $1$ |
| $\rho$ | mass density | $\mathrm{kg\,m^{-3}}$ |
| $B_1, B_2$ | cubic magnetoelastic coupling constants | $\mathrm{Pa}$ |
| $\lambda_{100}, \lambda_{111}$ | cubic saturation magnetostriction constants | $1$ |
| $\Delta K_{c1}^{\text{ms}}$ | magnetostrictive cubic anisotropy renormalization | $\mathrm{J\,m^{-3}}$ |
| $K_{u1}$ | first-order uniaxial anisotropy constant | $\mathrm{J\,m^{-3}}$ |
| $\Delta\eta_{\mathrm{ABL}}, \eta_{\max}$ | local and peak mechanical damping rates in the layer | $\mathrm{s^{-1}}$ |
| $L, r, d$ | total width, ramp width and inward distance from the outer face | $\mathrm{m}$ |
| $s, p(s), R$ | normalized position, profile weight and target amplitude reflection | $1$ |
| $v_{\max}$ | upper estimate of wave speed in the layer | $\mathrm{m\,s^{-1}}$ |
| $\eta_M$ | mass-proportional mechanical damping rate | $\mathrm{s^{-1}}$ |
| $\boldsymbol{\eta}^{\text{lab}}$ | Kelvin–Voigt phonon viscosity tensor | $\mathrm{Pa\,s}$ |
| $\mathbf{H}_{\text{mel}}$ | total magnetoelastic and rotational effective field | $\mathrm{A\,m^{-1}}$ |
| $E_{\text{tot}}$ | total coupled Hamiltonian $T + E_{\text{pot}}$ | $\mathrm{J}$ |
| $\psi_{ij}$ | ADE-CFS-PML displacement-gradient memory field | $1$ |
| $\kappa_{\text{PML},j}$ | CFS-PML real coordinate stretch factor | $1$ |
| $d_{\text{PML},j}$ | CFS-PML wave-attenuation profile | $\mathrm{s^{-1}}$ |
| $\alpha_{\text{CFS},j}$ | CFS-PML complex frequency shift | $\mathrm{rad\,s^{-1}}$ |
| $\Omega_{\text{FM}}, \Omega_{\text{NM}}, \Omega_{\text{air}}$ | ferromagnetic, non-magnetic elastic, and air subdomains | $\mathrm{m^3}$ |
| $\Gamma_{\text{FM/NM}}$ | bonded internal interface between $\Omega_{\text{FM}}$ and $\Omega_{\text{NM}}$ | $\mathrm{m^2}$ |
| $\boldsymbol{\Omega}$ | local lattice angular velocity $\frac{1}{2}\nabla\times\mathbf{v}$ | $\mathrm{rad\,s^{-1}}$ |
| $\gamma_0$ | SI gyromagnetic ratio $\mu_0|\gamma_e|$ | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\alpha$ | dimensionless Gilbert damping constant | $1$ |
| $\boldsymbol{\tau}_{\text{Barnett}}$ | direct Barnett rotational Gilbert torque on $\mathbf{m}$ | $\mathrm{s^{-1}}$ |
| $\boldsymbol{\sigma}^{\text{EdH,diss}}$ | antisymmetric Einstein–de Haas dissipative stress tensor | $\mathrm{Pa}$ |
| $\hat{\mathbf{n}}_0$ | unit reference film normal for Nanson shape rotation | $1$ |
| $\mathbf{s}$ | linearized Nanson surface-normal tilt $-\mathbf{P}_\perp(\mathbf{G}^{\mathsf{T}}\hat{\mathbf{n}}_0)$ | $1$ |
| $\boldsymbol{\sigma}^{\text{shape}}$ | asymmetric Nanson shape-rotation first-Piola stress tensor | $\mathrm{Pa}$ |

---

(shared-mel-assumptions-and-validity)=
## 4. Assumptions and validity

1. **Small displacement gradient:** $\|\nabla\mathbf{u}\| \ll 1$, so reference and deformed domains
   coincide, Hooke's law is linear, and Melcher rotational invariance is expanded consistently to
   $\mathcal{O}(\omega^2)$ (or exact Rodrigues $\exp(\boldsymbol{\omega})$).
2. **Saturated micromagnetism:** $|\mathbf{m}| = 1$ in $\Omega_{\text{FM}}$; LLB dynamics near
   $T_C$ and finite-strain Mooney–Rivlin/Murnaghan anharmonicity are outside v2 scope.
3. **Angular momentum balance scope:** Linearized total angular momentum
   $\mathbf{J}_{\text{tot}} = \mathbf{L}_{\text{lat}} + \mathbf{S}_{\text{spin}}$
   ($\mathbf{L}_{\text{lat}} = \int_{\Omega_{\text{mech}}} \mathbf{x}\times\rho\mathbf{v}\,dV$)
   is conserved exactly for rotationally invariant internal interactions included in the model
   (exchange + magnetocrystalline anisotropy with Melcher $\boldsymbol{\sigma}^{\text{rot}}$,
   with `demag = False` or a uniformly magnetized sphere and $B_{1,2} = 0$); fixed-domain dipole
   fields on non-spherical bodies and neglected $\mathcal{O}(\varepsilon\omega)$ finite-strain terms
   introduce controlled $\mathcal{O}(\|\nabla\mathbf{u}\|)$ corrections.
4. **v2.1 thin-film shape-rotation and gyromagnetic scope:** `include_shape_rotation = True`
   models Xu et al. thin-film Nanson surface-tilt shape anisotropy valid in the thin-film regime
   $kd \ll 1$ using the exact displacement-gradient tilt $\mathbf{s} = -\mathbf{P}_\perp(\mathbf{G}^{\mathsf{T}}\hat{\mathbf{n}}_0)$
   (never $\boldsymbol{\omega}$ alone, preserving the exact HBAR thickness-shear null); on FDM it
   requires a 3D Virieux grid with mechanical thickness $\ge 2$ along the normal (`PlaneStress2D`
   fails closed). `include_barnett_gyromagnetic = True` enforces inertial-frame rotational Gilbert
   dissipation on $\partial_t\mathbf{m} - \boldsymbol{\Omega}\times\mathbf{m}$ with reciprocal
   antisymmetric stress $\boldsymbol{\sigma}^{\text{EdH,diss}}$ and vanishes identically in
   quasistatics or at $\alpha = 0$.
5. **Anisotropic PML stability:** When a crystal slowness surface violates the
   Bécache–Fauqueux–Joly criterion ($v_{g,j} k_j < 0$ for $\omega > 0$), uniaxial PML is unstable
   and the planner enforces multi-axial M-PML or unconditionally dissipative acoustic ABL.

---

(shared-mel-python-api)=
## 5. Python API

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `fm.Elasticity.symmetry` | `str` | `required` | $1$ | `isotropic, cubic, hexagonal, trigonal_3m, tetragonal_4mmm, orthorhombic, or anisotropic` | crystal symmetry class selecting stiffness parameterization | FDM/FEM CPU/GPU (validated) | `elasticity_modules[].stiffness.symmetry` |
| `fm.Elasticity.C11` | `float \| None` | `None` | $\mathrm{Pa}$ | Born SPD with sibling elastic constants | longitudinal elastic stiffness constant $C_{11}$ | FDM/FEM CPU/GPU (validated) | `elasticity_modules[].stiffness.c11_pa` |
| `fm.Elasticity.C12` | `float \| None` | `None` | $\mathrm{Pa}$ | Born SPD with sibling elastic constants | off-diagonal elastic stiffness constant $C_{12}$ | FDM/FEM CPU/GPU (validated) | `elasticity_modules[].stiffness.c12_pa` |
| `fm.Elasticity.C44` | `float \| None` | `None` | $\mathrm{Pa}$ | finite $C_{44} > 0$ and Born SPD | shear elastic stiffness constant $C_{44}$ | FDM/FEM CPU/GPU (validated) | `elasticity_modules[].stiffness.c44_pa` |
| `fm.Elasticity.voigt_21` | `Sequence[float] \| None` | `None` | $\mathrm{Pa}$ | 21 finite entries forming Born SPD 6x6 matrix | full upper-triangle Voigt stiffness for `symmetry="anisotropic"` | FDM/FEM CPU/GPU (validated) | `elasticity_modules[].stiffness.upper_triangle_pa` |
| `fm.Elasticity.absorbing_boundary.total_width` | `float \| None` | `None` | $\mathrm{m}$ | positive finite width | total width including the flat part | FDM and FEM CPU/GPU for face layers | `elasticity_modules[].absorbing_boundary.total_width_m` |
| `fm.Elasticity.absorbing_boundary.ramp_width` | `float \| None` | `None` | $\mathrm{m}$ | positive and at most total width | width of the rising part | FDM and FEM CPU/GPU for face layers | `elasticity_modules[].absorbing_boundary.ramp_width_m` |
| `fm.Elasticity.absorbing_boundary.max_damping` | `float \| None` | `None` | $\mathrm{s^{-1}}$ | nonnegative, exclusive with a reflection target when positive | peak mass damping rate | FDM and FEM CPU/GPU for face layers | `elasticity_modules[].absorbing_boundary.max_damping` |
| `fm.Elasticity.absorbing_boundary.target_reflection` | `float \| None` | `None` | $1$ | strictly between zero and one for built-in profiles | estimated amplitude reflection | FDM and FEM CPU/GPU for face layers | `elasticity_modules[].absorbing_boundary.target_reflection` |
| `fm.Elasticity.rho` | `float` | `required` | $\mathrm{kg\,m^{-3}}$ | finite $\rho > 0$ | mechanical mass density | FDM/FEM CPU/GPU (validated) | `elasticity_modules[].density_kg_m3` |
| `fm.MagnetoelasticCoupling.B1` | `float \| None` | `None` | $\mathrm{Pa}$ | finite real scalar (or derived from lambda_100) | cubic normal magnetoelastic constant | FDM/FEM CPU/GPU (validated) | `magnetoelastic_modules[].law.b1` |
| `fm.MagnetoelasticCoupling.B2` | `float \| None` | `None` | $\mathrm{Pa}$ | finite real scalar (or derived from lambda_111) | cubic shear magnetoelastic constant | FDM/FEM CPU/GPU (validated) | `magnetoelastic_modules[].law.b2` |
| `fm.MagnetoelasticCoupling.include_rotation` | `bool` | `True` | $1$ | boolean | enable Melcher $\mathcal{O}(\omega^2)$ lattice-rotation coupling | FDM/FEM CPU/GPU (validated) | `magnetoelastic_modules[].include_lattice_rotation` |
| `fm.MagnetoelasticCoupling.anisotropy_reference` | `str` | `"stress_free"` | $1$ | `"stress_free" or "clamped"` | reference state for cubic anisotropy $K_{c1}$ | FDM/FEM CPU/GPU (validated) | `magnetoelastic_modules[].anisotropy_reference` |
| `fm.MagnetoelasticCoupling.include_shape_rotation` | `bool` | `False` | $1$ | boolean | enable Nanson $\mathcal{O}(\lVert\mathbf{s}\rVert^2)$ thin-film shape-rotation coupling | FDM/FEM CPU/GPU (implemented) | `magnetoelastic_modules[].include_shape_rotation` |
| `fm.MagnetoelasticCoupling.shape_normal` | `Sequence[float]` | `(0.0, 0.0, 1.0)` | $1$ | finite 3D vector with Euclidean norm $> 10^{-12}$, unit-normalized | reference surface normal $\hat{\mathbf{n}}_0$ for Nanson shape rotation | FDM/FEM CPU/GPU (implemented) | `magnetoelastic_modules[].shape_normal` |
| `fm.MagnetoelasticCoupling.include_barnett_field` | `bool \| None` | `False` | $1$ | boolean (alias `include_barnett_gyromagnetic`) | enable Barnett / Einstein–de Haas gyromagnetic lattice-rotation coupling | FDM/FEM CPU/GPU (implemented) | `magnetoelastic_modules[].include_barnett_gyromagnetic` |

```python
# %% Stage-first bilayer YIG/GGG authoring (shared continuum contract)
import fullmag as fm

study = fm.study("yig_ggg_bidirectional_contract")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")

# %% Declare ferromagnetic film (Omega_FM) and non-magnetic substrate (Omega_NM)
ggg = study.solid(
    fm.Box(8.0e-6, 1.0e-6, 1.5e-6).translate((0.0, 0.0, -0.75e-6)),
    name="GGG_substrate",
    object_id="ggg-id",
)
yig = study.geometry(
    fm.Box(6.0e-6, 1.0e-6, 100.0e-9).translate((0.0, 0.0, 50.0e-9)),
    name="YIG_film",
    object_id="yig-id",
)
yig.Ms = 140.0e3
yig.Aex = 3.7e-12
yig.alpha = 2.0e-4
yig.m = fm.init.UniformMagnetization((0.70710678, 0.70710678, 0.0))

# %% Attach elasticity (Omega_mech = Omega_FM union Omega_NM) and magnetoelastic coupling
yig.elasticity = fm.Elasticity(
    symmetry="cubic",
    C11=269.0e9,
    C12=107.7e9,
    C44=76.4e9,
    rho=5170.0,
)
ggg.elasticity = fm.Elasticity(
    symmetry="cubic",
    C11=285.7e9,
    C12=114.9e9,
    C44=90.2e9,
    rho=7080.0,
)
yig.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic",
    B1=3.48e5,
    B2=6.96e5,
    include_rotation=True,
    anisotropy_reference="stress_free",
)
ggg.mechanical_bc.clamped(faces=("z-",))

# %% Coupled quasistatic relaxation followed by elastodynamics
study.exchange()
study.b_ext(0.085, theta=90.0, phi=45.0)
study.stages.add_relax(
    stage_id="relax_eq",
    algorithm="projected_gradient_bb",
    mechanics="quasistatic",
    elastic_rtol=1.0e-10,
)
study.stages.add_run(stage_id="phonon_dynamics", until=5.0e-9, mechanics="elastodynamics")
```

---

(shared-mel-problem-ir)=
## 6. ProblemIR

All magnetoelastic authoring lowers into `ProblemIR` + `PhysicsGraphIR` as specified in
`docs/specs/problem-ir-magnetoelastic-v1.md`:

- `elasticity_modules: Vec<ObjectElasticityModuleIR>` defines $\Omega_{\text{mech}}$ across both
  ferromagnetic and non-magnetic objects, preserving `StiffnessTensorIR`, `crystal_rotation_so3`,
  disjoint `MechanicalDampingIR`, `absorbing_boundary`, and `thermal_bath_enabled`.
- `magnetoelastic_modules: Vec<ObjectMagnetoelasticModuleIR>` attaches exclusively to objects in
  $\Omega_{\text{FM}}$, carrying `MagnetostrictionLawIR` (`Cubic`, `Isotropic`, `Hexagonal` with
  $B_1^{\text{hex}}..B_4^{\text{hex}}$), `include_lattice_rotation`, `include_shape_rotation`,
  `shape_normal` (unit vector $\hat{\mathbf{n}}_0$, default `[0, 0, 1]`),
  `include_barnett_gyromagnetic`, and `anisotropy_reference`.
- `mechanical_bcs: Vec<MechanicalBoundaryConditionIR>` carries `TractionFree`, `Clamped`,
  `PrescribedDisplacement`, `PrescribedTraction`, `Periodic`, `LysmerKuhlemeyer`, and `AdeCfsPml`.
- `acoustic_drives: Vec<AcousticDriveIR>` encodes `IdtTraction`, `PiezoVolumeStress`, and
  `ThomsenLaserPulse` drives.
- Legacy v1 records (`ElasticMaterialIR`, `ElasticBodyIR`, `MagnetostrictionLawIR`, `MechanicsIR`)
  remain backward-compatible for Mode 1 `prescribed_strain`.

---

(shared-mel-round-trip-and-failure-semantics)=
## 7. Round-trip and failure semantics

The CLI preflight does not solve the mechanical equilibrium. Its simplified
magnetic evaluator omits the strain contribution to the effective field.
For FDM and FEM plans with a prescribed strain or a mechanical state, leave
the preflight field and torque estimates unavailable. In particular, uniform
magnetization with no demagnetizing or applied field does not imply zero
magnetoelastic field. Use the solver's initialized observables to check the
field in A/m. Damping and mesh consistency checks remain independent.

- **Requested intent vs. resolved execution:** `ProblemIR` preserves user requested intent
  (requested engine, device, mechanics mode, `anisotropy_reference`, `include_lattice_rotation`,
  solver policy) separately from resolved execution recorded in planner outputs and
  `ExecutionReceipt` provenance. Silent fallback across lanes, devices, or physical models is
  forbidden.
- **Validation errors:** The validator rejects non-positive density, non-SPD stiffness tensors
  (violating Born stability), non-$SO(3)$ crystal rotation matrices, missing `ObjectElasticityModuleIR`
  on a ferromagnet with bidirectional `Magnetoelastic`, unknown output names, and double-specified
  damping (`Rayleigh` combined with `KelvinVoigt`/`MassProportional`).
- **Unsupported combinations:** Quasistatic free components with nonzero net magnetic torque
  $\boldsymbol{\tau}_{\text{mag}}^{(s)} \neq \mathbf{0}$ or indefinite $\mathbf{K}_{\text{stat}}$,
  `include_shape_rotation=True` on FDM `PlaneStress2D` ($N_z = 1$), incompatible solver selections
  for near-incompressible mixed $u$–$p$ ($\nu_{\text{eff}} \ge 0.499$: `CentralDifference`,
  `HypreBoomerAmg`, `GeometricMG`, or coupled FEM spectral mode), and not-yet-qualified runtime
  lanes return explicit capability diagnostics rather than degrading.

---

(shared-mel-discrete-realization)=
## 8. Discrete realization

Shared continuum physics is realized through two distinct spatial discretizations and one shared
spectral contract:

- **FDM (`0710-fdm-magnetoelastic-small-strain.md`):** Staggered Virieux grid ($N_\alpha^{\text{mech}} \ge 2$,
  plus dedicated `PLANE_STRESS_2D` for $N_z = 1$), interface-only anisotropic stabilizer $\theta_c$,
  viscoelastic L-stable `BDF2` Schur ghost-cell closure on 6 faces and 12 corner edges, Kelvin–Mandel
  CFL, `Velocity-Verlet` + Hermite multirate corrector, and viscous `IMEX-z HEVI` (`PC2`).
- **FEM (`0720-fem-magnetoelastic-small-strain-mfem-gpu.md`):** Conformal `SubMesh`/`ParSubMesh`
  excluding $\Omega_{\text{air}}$ and `Pyramid5` with `FaceKey` boundary reconstruction,
  `MITC6/ANS + EAS-1` + split `Prism6` quadrature (`6` vs. `12` pts), `Generalized-alpha` +
  `GpuElasticCudssSolver` / `Hypre 3.1.0` / `oneMKL PARDISO` / 3-weight `ParMETIS`.
- **Frequency-domain $(k, \omega)$ (`0725-coupled-magnon-polaron-frequency-domain.md`):**
  Congruently scaled coupled pencil, Schur $\delta\mathbf{v}$ elimination, lossless HBAR Sylvester
  inertia, and physical hybridization index $\chi_{\text{ph}}^{(n)}$.

---

(shared-mel-implementation-mapping)=
## 9. Implementation mapping

For a time-evolution or relaxation stage, `mechanics="none"` omits the
mechanical energy, magnetostrictive field and force, and elastic thermal bath
from that stage's equations. The authored elastic model is available to later
stages. Leaving `mechanics` unspecified preserves the established model default.

Existing Mode 1 prescribed-strain symbols live in `crates/fullmag-ir/src/mechanics.rs`,
`crates/fullmag-engine/src/magnetoelastic.rs`, `backends/fem/cpu/mfem/interactions/magnetoelastic_prescribed_strain.cpp`,
`backends/fem/gpu/cuda/interactions/magnetoelastic/magnetoelastic_kernels.cu`, and
`packages/fullmag-py/src/fullmag/model/{mechanics,energy}.py`. Bidirectional v2 authoring, IR,
planning, and runtime modules live in `packages/fullmag-py/src/fullmag/model/mechanics.py`
(`Elasticity`, `MagnetoelasticCoupling`, damping and acoustic-drive types),
`crates/fullmag-ir/src/mechanics.rs` (`ObjectElasticityModuleIR`, `ObjectMagnetoelasticModuleIR`,
`MechanicalBoundaryConditionIR`, `AcousticDriveIR`), `crates/fullmag-plan/src/mechanics.rs`
(`lower_fdm_mechanics`, `lower_fem_v2_mechanics`, Fredholm and Born checks),
`crates/fullmag-plan/src/quantities.rs` (`validate_quantity_requests`), and the FDM/FEM solvers
indexed in `0710`, `0720`, and `0725`.

---

(shared-mel-validation)=
## 10. Validation

Every execution lane must pass the eight v2.0 physics gates `G1`–`G8` and the three v2.1 physics gates `G9`–`G11`:

1. **G1 Variational FD & free cube:** Central-difference check of $\mathbf{H}_{\text{mel}}$ and
   $\boldsymbol{\sigma}$ to $< 10^{-9}$ across cubic, hexagonal ($B_4^{\text{hex}}$), trigonal $3m$,
   Bond rotation $\mathbf{R}$, and $\mathcal{O}(\omega^2)$ rotation; free cube relaxes to
   $\varepsilon_{xx} = +\lambda_{100}$ in direct norm $\frac{1}{2}\|\boldsymbol{\varepsilon}-\boldsymbol{\varepsilon}^{\text{mag}}\|_{\mathbf{C}}^2$,
   plus verification of the $\frac{1}{3}B_1\operatorname{tr}\boldsymbol{\varepsilon}$ offset vs. legacy Mode 1.
2. **G2 Flauger 1D Ni/Al bilayer & cantilever:** For 1D Ni/Al ($C_{11} = 254\,\mathrm{GPa}$,
   $C_{12} = 155\,\mathrm{GPa}$, $\lambda_{100} = -46\times 10^{-6}$, $\mathbf{m} = (1,1,0)/\sqrt{2}$,
   $\varepsilon_{yy} = \varepsilon_{zz} = 0$, free end $\sigma^{\text{tot}}_{ix} = 0$), exact gradient
   $\partial_x u_x = -4.48228\times 10^{-6}$ and exact total normal stress vector in Ni:
   $(\sigma^{\text{tot}}_{xx}, \sigma^{\text{tot}}_{yy}, \sigma^{\text{tot}}_{zz}) = (0,\; +0.443746,\; -2.971754)\,\mathrm{MPa}$,
   plus exact elastic stress jump across $\Gamma_{\text{FM/NM}}$.
3. **G3 Rayleigh SAW, Thomsen pulse, and ADE-CFS-PML:** Isotropic and trigonal $\text{YZ-LiNbO}_3$
   Rayleigh phase velocity ($< 0.5\%$), bipolar Thomsen free-surface inversion, exact ADE-CFS-PML
   transfer function $s^{-1} = 0.466667 + 0.066667\mathrm{i}$ at $\kappa=2, \alpha=d=1, \omega=3$,
   and reflection $R(\omega) < 10^{-3}$.
4. **G4 Turov–Shavrov frozen-lattice gap ($\mathbf{k}=\mathbf{0}$):** For YIG ($B_1 = 0.348\,\mathrm{MPa}$,
   $B_2 = 0.696\,\mathrm{MPa}$, $C_{11}-C_{12} = 161.3\,\mathrm{GPa}$, $C_{44} = 76.4\,\mathrm{GPa}$,
   $M_s = 140\,\mathrm{kA/m}$), `stress_free` shifts are **$36.040\,\mathrm{A/m}$** ($[001]$) and
   **$17.704\,\mathrm{A/m}$** ($[111]$), while `clamped` shifts are **$8.535\,\mathrm{A/m}$** ($[001]$)
   and **$36.040\,\mathrm{A/m}$** ($[111]$).
5. **G5–G8:** YIG anticrossing split (isolated TA vs. 3D doublet, `0725`), passive YIG/GGG
   transmission ($T_{u,v} = 0.8805, T_\sigma = 1.1195, T_P = 0.9857$) + active HBAR pumping,
   Melcher birefringence + power balance + angular momentum conservation, and 4-lane/MPI parity +
   FDT equipartition $\langle E_{\text{tot},n}\rangle = k_B T$ per harmonic mode ($< 3\%$).
6. **G9 Barnett & Einstein–de Haas (`examples/validation/magnetoelastic_g9_barnett_edh.py`):**
   (`G9a`) uniform rotating FM cube matching exact Barnett ODE $m_x(T) = -\tanh(\frac{\alpha}{1+\alpha^2}\Theta_x)$
   and exact $\alpha = 0$ invariance ($< 10^{-13}$); (`G9b`) free-body Einstein–de Haas spin-reversal
   impulse conserving $J_z = L_{\text{lat},z} + S_{\text{spin},z}$ ($< 10^{-4}$), rotational power
   balance, and quasistatic null ($< 10^{-14}$); (`G9c`) frequency-domain cross-susceptibility
   $m_+/\theta_+ = \alpha\omega/(\omega_0 - \omega + \mathrm{i}\alpha\omega)$ ($< 10^{-6}$).
7. **G10 Nanson shape rotation (`examples/validation/magnetoelastic_g10_shape_rotation.py`):**
   (`G10a`) central-FD variational consistency $< 10^{-9}$ for canonical $\hat{\mathbf{n}}_0 = \hat{\mathbf{z}}$
   and oblique $\hat{\mathbf{n}}_0 = (1,2,3)/\sqrt{14}$; (`G10b`) HBAR thickness-shear exact null
   ($< 10^{-14}$), pure bending tilt exact analytic stress/field ($< 10^{-11}$), and exact Goldstone
   tilt invariance; (`G10c`) Xu et al. chiral SAW drive and nonreciprocal rectification $P(+k)/P(-k)$.
8. **G11 Near-incompressible mixed $u$–$p$ & Taylor–Hood (`examples/validation/magnetoelastic_g11_taylor_hood.py`):**
   (`G11a`) 3D quadratic patch test at $\nu \in \{0.499, 0.4999, 0.49999\}$ (FEM `P2/P1` exact to
   $< 10^{-11}$, FDM $\mathcal{O}(h^2)$ with exact cell pressure); (`G11b`) 3D cantilever bending
   locking-immunity sweep against Timoshenko theory ($< 10\%$ at $L/H = 4$ with 3D clamped-root restraint, locking drift $< 2\times 10^{-3}$); (`G11c`) coupled magnetoelastic
   elastomer free cube pressure null ($< 10^{-10}$) and lossless `Generalized-alpha` ($\rho_\infty = 1$)
   energy conservation ($< 10^{-11}$).

---

(shared-mel-limitations)=
## 11. Limitations

- Finite-strain hyperelasticity, third-order Murnaghan anharmonicity, LLB temperature-dependent
  $M_s(T)$, and fully self-consistent electrostatic–piezoelectric Maxwell–Poisson coupling remain
  outside v2.1 scope.
- `include_shape_rotation` applies to thin films ($kd \ll 1$) on 3D discretizations (failing closed
  on FDM `PlaneStress2D`), and mixed Taylor–Hood `P2/P1` ($\nu_{\text{eff}} \ge 0.499$) is supported
  in quasistatics and implicit `Generalized-alpha` elastodynamics (failing closed in explicit
  `CentralDifference`, AMG-only solves, and coupled FEM frequency-domain spectral analysis).
- Bidirectional magnetoelasticity, coupled `(k, ω)` spectral runs, and FEM mechanics require FP64
  (`double`); `Float32` coupled/spectral/FEM mechanics and `Hybrid` backend coupling fail closed.
- Full qualification results across `G1`–`G8`, 4-rank MPI `G8`, and zero-magnet `elastic_only`
  benchmarks are recorded in `docs/reports/2026-11-26-magnetoelastic-phonon-qualification-report.md`.

---

(shared-mel-scientific-bibliography)=
## 12. Scientific bibliography

1. C. Kittel, *Physical Theory of Ferromagnetic Domains*, Rev. Mod. Phys. **21**, 541 (1949); C. Kittel, *Interaction of Spin Waves and Ultrasonic Waves in Ferromagnetic Crystals*, Phys. Rev. **110**, 836 (1958).
2. R. L. Melcher, *Experimental Verification of First-Order Rotational Effects in the Magnetoelastic Properties of an Antiferromagnet*, Phys. Rev. Lett. **25**, 1201 (1970); R. L. Melcher, *Elastic Properties of $\text{MnF}_2$*, Phys. Rev. B **2**, 733 (1970); R. L. Melcher, *Rotationally Invariant Theory of Spin-Phonon Interactions in Paramagnets*, Phys. Rev. Lett. **28**, 165 (1972).
3. L. Bonsall and R. L. Melcher, *Rotational invariance, finite strain theory, and spin-lattice interactions in paramagnets; application to the rare-earth vanadates*, Phys. Rev. B **14**, 1128 (1976).
4. E. A. Turov and V. G. Shavrov, *Broken symmetry and magnetoacoustic effects in ferro- and antiferromagnetics*, Sov. Phys. Usp. **26**, 593 (1983).
5. C. Thomsen, H. T. Grahn, H. J. Maris, and J. Tauc, *Surface generation and detection of phonons by picosecond light pulses*, Phys. Rev. B **34**, 4129 (1986).
6. E. Bécache, S. Fauqueux, and P. Joly, *Stability of perfectly matched layers, group velocities and anisotropic waves*, J. Comput. Phys. **188**, 399 (2003).
7. Y. C. Shu, M. P. Lin, and K. C. Wu, *Micromagnetic modeling of magnetostrictive materials under intrinsic stress*, Mech. Mater. **36**, 975 (2004).
8. C.-Y. Liang, S. M. Keller, A. E. Sepulveda, A. Bur, W.-Y. Sun, K. Wetzlar, and G. P. Carman, *Modeling of magnetoelastic nanostructures with a fully coupled mechanical-micromagnetic model*, Nanotechnology **25**, 435701 (2014); J. Appl. Phys. **118**, 174101 (2015).
9. M. Xu, K. Yamamoto, J. Puebla, K. Baumgaertl, B. Rana, K. Miura, H. Takahashi, D. Grundler, S. Maekawa, and Y. Otani, *Nonreciprocal surface acoustic wave propagation via magneto-rotation coupling* ($\text{Ta}/\text{CoFeB}(1.6\,\text{nm})/\text{MgO}$ heterostructure and SAW attenuation rectification), Sci. Adv. **6**, eabb1724 (2020), `arXiv:2001.05135`.
10. F. Vanderveken, J. Mulkers, J. Leliaert, B. Van Waeyenberge, B. Sorée, O. Zografos, F. Ciubotaru, and C. Adelmann, *Finite difference magnetoelastic simulator*, Open Res. Europe **1**, 35 (2021).
11. H. Normington and M. Ruggeri, *A decoupled, convergent and fully linear algorithm for the Landau–Lifshitz–Gilbert equation with magnetoelastic effects* (tangent-plane LLG coupled with **implicit Euler BDF1** for mechanics), Comput. Math. Appl. **187**, 1–29 (2025), `arXiv:2309.00605`.
12. P. Flauger, M. Küß, M. K. Steinbauer, F. Bruckner, B. Emhofer, E. Nysten, M. Weiß, D. Suess, H. J. Krenner, M. Albrecht, and C. Abert, *Modeling magnetoelastic wave interactions in magnetic films and heterostructures: A finite-difference approach*, Phys. Rev. Applied **25**, 034050 (2026).
13. S. J. Barnett, *Magnetization by Rotation*, Phys. Rev. **6**, 239 (1915).
14. A. Einstein and W. J. de Haas, *Experimenteller Nachweis der Ampèreschen Molekularströme*, Verh. Dtsch. Phys. Ges. **17**, 152 (1915).

---

(shared-mel-source-code-index)=
## 13. Source-code index

| Path | Symbol | Responsibility | Evidence status |
|---|---|---|---|
| `crates/fullmag-cli/src/diagnostics.rs` | `diagnose_initial_backend_plan` | Defer coupled and prescribed-strain field estimates to the initialized solver. | `source` |
| `crates/fullmag-cli/src/main.rs` | `magnetoelastic_preflight_defers_field_and_torque_to_the_solver` | Verify FDM and FEM preflight behavior and the independent damping warning. | `source` |
| `crates/fullmag-plan/src/mechanics.rs` | `resolve_absorbing_layers` | Resolve target amplitude reflection and enforce support limits. | `implemented` |
| `crates/fullmag-engine/src/fdm/cpu/elastodynamics/absorbers_and_drives.rs` | `PerObjectAblDamping` | Sample face damping rates for the two FDM devices. | `implemented` |
| `backends/fem/cpu/mfem/mechanics/elastic_operators.cpp` | `evaluate_sponge_abl_eta` | Apply the normalized ramp at FEM quadrature points. | `implemented` |
| `crates/fullmag-ir/src/absorbing_boundary.rs` | `ResolvedAbsorbingBoundaryProfile` | Define the normalized profile and custom expression contract. | `implemented` |
| `backends/fdm/cpu/elastodynamics/v22_mechanics_cpu.cpp` | `evaluate_v22_forces_and_residuals_cpu` | Total-Lagrangian force assembly and elastic Piola stress output in FDM. | `implemented` |
| `backends/fem/gpu/cuda/mechanics/mechanics_kernels.cu` | `quadrature_response_kernel` | Elastic Piola stresses in FEM. The finite-strain magnetostrictive force is outside the admitted domain. | `implemented` |
| `crates/fullmag-ir/src/mechanics.rs` | `MagnetostrictionLawIR` | Cubic, isotropic, and hexagonal magnetostriction IR enum. | `validated` |
| `crates/fullmag-ir/src/mechanics.rs` | `ObjectElasticityModuleIR` | Multi-domain elasticity IR with 7-class stiffness, $SO(3)$ rotation, damping, and absorbing layer. | `validated` |
| `crates/fullmag-ir/src/mechanics.rs` | `ObjectMagnetoelasticModuleIR` | Magnetoelastic coupling IR with Melcher $\mathcal{O}(\omega^2)$ rotation and `anisotropy_reference`. | `validated` |
| `crates/fullmag-ir/src/mechanics.rs` | `MechanicalBoundaryConditionIR` | Eight mechanical BC kinds (`traction_free` through `ade_cfs_pml`). | `validated` |
| `crates/fullmag-ir/src/mechanics.rs` | `AcousticDriveIR` | IDT surface traction, picosecond laser strain, and harmonic surface traction IR. | `validated` |
| `crates/fullmag-plan/src/mechanics.rs` | `lower_fdm_mechanics` | FDM mechanics lowering, Born/Kelvin–Mandel checks, and multi-component Fredholm RBM analysis. | `validated` |
| `crates/fullmag-plan/src/mechanics.rs` | `lower_fem_v2_mechanics` | FEM v2 mechanics lowering, locking checks, and multi-component Fredholm RBM analysis. | `validated` |
| `crates/fullmag-plan/src/quantities.rs` | `validate_quantity_requests` | Canonical validation of mechanical and magnetoelastic fields/scalars (`u_dot`, `eden_*`, `omega_rot`, `sigma_rot`). | `validated` |
| `crates/fullmag-engine/src/magnetoelastic.rs` | `e_mel_density_single` | Legacy Mode 1 prescribed-strain cubic energy density (documenting $+\frac{1}{3}B_1\operatorname{tr}\boldsymbol{\varepsilon}$ offset). | `validated` |
| `backends/fem/cpu/mfem/interactions/magnetoelastic_prescribed_strain.cpp` | `compute_magnetoelastic_field` | Legacy Mode 1 FEM CPU prescribed-strain field and energy evaluator. | `validated` |
| `packages/fullmag-py/src/fullmag/model/energy.py` | `class Magnetoelastic` | Backward-compatible Python Mode 1 magnetoelastic link constructor and IR lowering. | `validated` |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class Elasticity` | Python v2 7-class Born-validated elasticity module constructor and IR lowering. | `validated` |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class MagnetoelasticCoupling` | Python v2.1 bidirectional magnetoelastic coupling constructor (symmetric, Melcher, Nanson shape rotation, Barnett/EdH) and IR lowering. | `validated` |
| `examples/validation/magnetoelastic_g9_barnett_edh.py` | `run_g9` | Gate `G9` Barnett ODE, Einstein–de Haas angular momentum/power balance, and $(k,\omega)$ cross-susceptibility benchmark across all 4 lanes. | `implemented` |
| `examples/validation/magnetoelastic_g10_shape_rotation.py` | `run_g10` | Gate `G10` Nanson shape-rotation FD consistency, HBAR null, Goldstone mode, and Xu et al. chiral SAW nonreciprocity benchmark across all 4 lanes. | `implemented` |
| `examples/validation/magnetoelastic_g11_taylor_hood.py` | `run_g11` | Gate `G11` near-incompressible mixed $u$–$p$ / Taylor–Hood `P2/P1` quadratic patch test, cantilever locking sweep, and coupled elastomer benchmark across all 4 lanes. | `implemented` |
