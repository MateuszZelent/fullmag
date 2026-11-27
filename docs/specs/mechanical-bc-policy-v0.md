# Mechanical Boundary Condition Policy v0

- Status: reference contract (v2 bidirectional extension)
- Last updated: 2026-11-26
- Parent spec: `docs/specs/problem-ir-magnetoelastic-v1.md`
- Related physics notes: `docs/physics/0700-shared-magnetoelastic-semantics.md`, `docs/physics/0710-fdm-magnetoelastic-small-strain.md`, `docs/physics/0720-fem-magnetoelastic-small-strain-mfem-gpu.md`, `docs/physics/0725-coupled-magnon-polaron-frequency-domain.md`
- Follows pattern of: `docs/specs/exchange-bc-policy-v0.md`

---

## 1. Purpose

This document defines the canonical boundary and internal-interface condition semantics for the
mechanical (elasticity and elastodynamics) subsystem in Fullmag. Mechanical boundary conditions
belong to the **shared `ProblemIR`** and define the physical problem uniformly across all four
execution lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`).

---

## 2. Physical semantics

The mechanical computational domain is $\Omega_{\text{mech}} = \operatorname{int}(\overline{\Omega_{\text{FM}}} \cup \overline{\Omega_{\text{NM}}})$,
strictly excluding surrounding vacuum/air $\Omega_{\text{air}}$. The total first-order stress tensor
is generally **asymmetric** whenever Melcher lattice-rotation coupling is active:

$$
\sigma_{ij} = \sigma^{\text{el}}_{ij} + \sigma^{\text{visc}}_{ij} + \sigma^{\text{mel}}_{ij} + \sigma^{\text{rot}}_{ij} + \sigma^{\text{drive}}_{ij},
$$

with divergence $(\nabla \cdot \boldsymbol{\sigma})_i := \sum_{j=1}^3 \partial_j \sigma_{ij}$ and
outward traction vector $(\boldsymbol{\sigma} \cdot \mathbf{n})_i := \sum_{j=1}^3 \sigma_{ij} n_j$.

(mel-bc-free-surface-and-interface)=
### 2.1 Default: traction-free free surface (Neumann)

On every unconstrained outer mechanical boundary $\partial\Omega_{\text{free}}$ (including
$\partial\Omega_{\text{FM}} \cap \partial\Omega_{\text{air}}$ and
$\partial\Omega_{\text{NM}} \cap \partial\Omega_{\text{air}}$), the **total** traction vanishes:

$$
\boldsymbol{\sigma} \cdot \mathbf{n}\big|_{\partial\Omega_{\text{free}}} = \mathbf{0}
\quad \Longleftrightarrow \quad
\left(\boldsymbol{\sigma}^{\text{el}} + \boldsymbol{\sigma}^{\text{visc}}\right) \cdot \mathbf{n}
= -\left(\boldsymbol{\sigma}^{\text{mel}} + \boldsymbol{\sigma}^{\text{rot}}\right) \cdot \mathbf{n}
\qquad \text{on } \partial\Omega_{\text{free}} \cap \partial\Omega_{\text{FM}},
$$

and $(\boldsymbol{\sigma}^{\text{el}} + \boldsymbol{\sigma}^{\text{visc}}) \cdot \mathbf{n} = \mathbf{0}$
on $\partial\Omega_{\text{free}} \cap \partial\Omega_{\text{NM}}$ (where
$\boldsymbol{\sigma}^{\text{mel}} = \boldsymbol{\sigma}^{\text{rot}} = \mathbf{0}$). If a volumetric
drive stress $\boldsymbol{\sigma}^{\text{drive}}$ (such as a Thomsen laser or piezoelectric drive) is
present, $-\boldsymbol{\sigma}^{\text{drive}}\cdot\mathbf{n}$ enters the right-hand side identically.

> **Forbidden approximation:** Zero-normal-derivative extrapolation ($\partial_n \mathbf{u} = \mathbf{0}$)
> or enforcing $\boldsymbol{\sigma}^{\text{el}} \cdot \mathbf{n} = \mathbf{0}$ without
> $-(\boldsymbol{\sigma}^{\text{mel}} + \boldsymbol{\sigma}^{\text{rot}})\cdot\mathbf{n}$ is
> **forbidden**. For a uniformly magnetized free ferromagnet ($\nabla\mathbf{m}=\mathbf{0}$), the
> volumetric force $\nabla\cdot\boldsymbol{\sigma}^{\text{mel}}$ vanishes identically; omitting the
> boundary traction jump yields the unphysical solution $\mathbf{u} \equiv \mathbf{0}$, breaks energy
> and momentum conservation, and destroys Rayleigh surface acoustic waves (SAW) as well as FMR-driven
> thickness standing waves (HBAR/PSSW).

### 2.2 Internal heterostructure interface $\Gamma_{\text{FM/NM}}$

Across a bonded internal interface $\Gamma_{\text{FM/NM}} = \partial\Omega_{\text{FM}} \cap \partial\Omega_{\text{NM}}$
with unit normal $\mathbf{n} \equiv \mathbf{n}_{\text{FM}\to\text{NM}}$ and jump
$\llbracket \Psi \rrbracket := \Psi|_{\text{NM}} - \Psi|_{\text{FM}}$:

$$
\llbracket \mathbf{u} \rrbracket_{\Gamma_{\text{FM/NM}}} = \mathbf{0}, \qquad
\llbracket \mathbf{v} \rrbracket_{\Gamma_{\text{FM/NM}}} = \mathbf{0}, \qquad
\left(\boldsymbol{\sigma}^{\text{el}}_{\text{NM}} + \boldsymbol{\sigma}^{\text{visc}}_{\text{NM}}
- \boldsymbol{\sigma}^{\text{el}}_{\text{FM}} - \boldsymbol{\sigma}^{\text{visc}}_{\text{FM}}\right) \cdot \mathbf{n}
+ \llbracket \boldsymbol{\sigma}^{\text{drive}} \cdot \mathbf{n} \rrbracket_{\Gamma_{\text{FM/NM}}}
= \left(\boldsymbol{\sigma}^{\text{mel}}_{\text{FM}} + \boldsymbol{\sigma}^{\text{rot}}_{\text{FM}}\right) \cdot \mathbf{n}.
$$

This traction jump acts as the physical acoustic phonon-pumping transducer from $\Omega_{\text{FM}}$
into $\Omega_{\text{NM}}$ during uniform FMR.

### 2.3 Clamped (Dirichlet) and prescribed displacement

$$
\mathbf{u}\big|_{\partial\Omega_D} = \mathbf{0} \quad (\text{Clamped}), \qquad
\mathbf{u}\big|_{\partial\Omega_D} = \mathbf{u}_D(\mathbf{x}, t) \quad (\text{PrescribedDisplacement}).
$$

### 2.4 Prescribed traction

$$
\boldsymbol{\sigma} \cdot \mathbf{n}\big|_{\partial\Omega_N} = \mathbf{t}_{\text{ext}}(\mathbf{x}, t)
\quad \Longleftrightarrow \quad
\left(\boldsymbol{\sigma}^{\text{el}} + \boldsymbol{\sigma}^{\text{visc}}\right) \cdot \mathbf{n}
= \mathbf{t}_{\text{ext}}(\mathbf{x}, t) - \left(\boldsymbol{\sigma}^{\text{mel}} + \boldsymbol{\sigma}^{\text{rot}}\right) \cdot \mathbf{n}.
$$

Used for external mechanical loads and surface interdigital transducer (IDT) SAW excitation.

(mel-bc-periodic-absorbing-pml)=
### 2.5 Periodic and Bloch–Floquet boundary conditions (`Periodic`)

On periodic boundary pairs $(\Gamma_{\text{src}}^{(\alpha)}, \Gamma_{\text{dst}}^{(\alpha)})$ with
pair translation $\Delta\mathbf{r}_\alpha = \mathbf{x}_{\text{dst}} - \mathbf{x}_{\text{src}}$ and
opposite outward normals $\mathbf{n}_{\text{dst}} = -\mathbf{n}_{\text{src}}$:

- **Time-domain and static periodicity ($\mathbf{k} = \mathbf{0}$):**
  $\mathbf{u}(\mathbf{x}_{\text{dst}}, t) = \mathbf{u}(\mathbf{x}_{\text{src}}, t) + \overline{\mathbf{E}}_\parallel \Delta\mathbf{r}_\alpha$
  (with $\overline{\mathbf{E}}_\parallel = \mathbf{0}$ for clamped-cell periodicity, or affine
  macroscopic strain for stress-free unit-cell relaxation) and
  $(\boldsymbol{\sigma}\cdot\mathbf{n}_{\text{dst}})|_{\mathbf{x}_{\text{dst}}} = -(\boldsymbol{\sigma}\cdot\mathbf{n}_{\text{src}})|_{\mathbf{x}_{\text{src}}}$.
- **Frequency-domain Bloch–Floquet ($\mathbf{k} \neq \mathbf{0}$, canonical Fullmag `exp_minus_i_k_dot_delta_r`):**
  With $p_\alpha(\mathbf{k}) = \exp(-\mathrm{i}\mathbf{k}\cdot\Delta\mathbf{r}_\alpha)$,
  $\delta\mathbf{u}(\mathbf{x}_{\text{dst}}) = p_\alpha(\mathbf{k})\,\delta\mathbf{u}(\mathbf{x}_{\text{src}})$,
  $\delta\mathbf{v}(\mathbf{x}_{\text{dst}}) = p_\alpha(\mathbf{k})\,\delta\mathbf{v}(\mathbf{x}_{\text{src}})$,
  and $(\delta\boldsymbol{\sigma}\cdot\mathbf{n}_{\text{dst}})|_{\mathbf{x}_{\text{dst}}} = -p_\alpha(\mathbf{k})(\delta\boldsymbol{\sigma}\cdot\mathbf{n}_{\text{src}})|_{\mathbf{x}_{\text{src}}}$.

### 2.6 Local Lysmer–Kuhlemeyer impedance BC (`LysmerKuhlemeyer`)

On truncated substrate boundaries $\Gamma_{\text{imp}}$, the first-order passive non-reflecting
impedance condition sets $\mathbf{t} = \boldsymbol{\sigma} \cdot \mathbf{n}\big|_{\Gamma_{\text{imp}}} = -\mathbf{Z}(\mathbf{x})\,\mathbf{v}$,
with the isotropic Lysmer–Kuhlemeyer impedance tensor:

$$
\boldsymbol{\sigma} \cdot \mathbf{n}\big|_{\Gamma_{\text{imp}}} = -\mathbf{Z}_{\text{LK}}(\mathbf{x})\,\mathbf{v},
\qquad
\mathbf{Z}_{\text{LK}} = \rho\left[c_P\,\mathbf{n}\mathbf{n}^{\mathsf{T}} + c_S(\mathbf{I}_3 - \mathbf{n}\mathbf{n}^{\mathsf{T}})\right]
$$

(where $c_P \equiv c_L$ and $c_S \equiv c_T$ are the longitudinal and shear wave speeds).

- **Passivity vs. weak-form / dynamic-stiffness structure:** For any passive impedance
  $\mathbf{t} = -\mathbf{Z}\mathbf{v}$ ($\frac{1}{2}(\mathbf{Z} + \mathbf{Z}^{\mathsf{T}}) \succeq \mathbf{0}$),
  the outgoing boundary power is strictly nonnegative,
  $$
  P_{\text{imp}}(t) = -\int_{\Gamma_{\text{imp}}} \mathbf{v}^{\mathsf{T}} \mathbf{t}\,dS
  = \int_{\Gamma_{\text{imp}}} \mathbf{v}^{\mathsf{T}} \mathbf{Z}\mathbf{v}\,dS \ge 0.
  $$
  However, the boundary bilinear form $b_{\text{imp}}(\mathbf{w}, \mathbf{v}) = \int_{\Gamma_{\text{imp}}} \mathbf{w}^{\mathsf{T}} \mathbf{Z}\mathbf{v}\,dS$
  is **not** nonnegative for distinct test and velocity fields ($\mathbf{w} \neq \mathbf{v}$),
  is **not** symmetric in general when $\mathbf{Z} \neq \mathbf{Z}^{\mathsf{T}}$ (for general passive $\mathbf{Z}$),
  and in the frequency domain the assembled dynamic stiffness
  $\mathbf{K} - \omega^2\mathbf{M} + \mathrm{i}\omega\mathbf{D}$ is complex (not a real SPD matrix).
  (In implicit time stepping such as Generalized-$\alpha$, a symmetric $\mathbf{Z} = \mathbf{Z}^{\mathsf{T}} \succ \mathbf{0}$
  adds a symmetric positive-semidefinite real damping matrix $\mathbf{D}_{\text{imp}} \succeq \mathbf{0}$
  to the effective real tangent $\alpha_m\mathbf{M} + \alpha_f\gamma\Delta t\,\mathbf{D} + \alpha_f\beta\Delta t^2\mathbf{K}$.)
- **Incidence accuracy and anisotropic generalization:** The isotropic impedance
  $\mathbf{Z}_{\text{LK}} = \rho[c_P\mathbf{n}\mathbf{n}^{\mathsf{T}} + c_S(\mathbf{I}_3 - \mathbf{n}\mathbf{n}^{\mathsf{T}})]$
  is **exact at normal incidence** ($\theta = 0$), whereas at oblique incidence angle $\theta$ a plane
  SH wave suffers power reflection
  $R(\theta) = \left(\frac{1 - \cos\theta}{1 + \cos\theta}\right)^2$, yielding
  $R(60^\circ) = 1/9$ ($11.1\%$ reflected power) at $\theta = 60^\circ$; broadband oblique-incidence
  absorption ($R < 10^{-3}$) therefore requires `AdeCfsPml` or acoustic `ABL`. In general anisotropic
  crystals, the exact normal-incidence impedance generalizes to the Christoffel impedance matrix
  $\mathbf{Z}(\mathbf{n}) = \sqrt{\rho\,\mathbf{Q}(\mathbf{n})}$, where $Q_{ik}(\mathbf{n}) = C^{\text{lab}}_{ijkl} n_j n_l$.

### 2.7 Displacement-form ADE-CFS-PML (`AdeCfsPml`) and acoustic ABL

For reflection suppression $R(\omega) < 10^{-3}$ in finite waveguides, Fullmag supports both a
spatial mass-damping acoustic absorbing boundary layer (`ABL`, harmonized with magnetic $\alpha$
ramps in `CoupledAbsorbingBoundary`) and a **Complex-Frequency-Shifted Perfectly Matched Layer**
(`AdeCfsPml`) formulated in displacement variables without time integrals. Under the canonical
$\exp(+\mathrm{i}\omega t)$ convention with complex coordinate stretch
$s_j(x_j, \omega) = \kappa_{\text{PML},j}(\tilde{x}_j) + \frac{d_{\text{PML},j}(\tilde{x}_j)}{\alpha_{\text{CFS},j}(\tilde{x}_j) + \mathrm{i}\omega}$,
exact partial-fraction inversion yields:

$$
\frac{1}{s_j(\omega)} = \frac{1}{\kappa_{\text{PML},j}} - \frac{d_{\text{PML},j} / \kappa_{\text{PML},j}^2}{\left(\alpha_{\text{CFS},j} + d_{\text{PML},j} / \kappa_{\text{PML},j}\right) + \mathrm{i}\omega},
$$

and the local first-order auxiliary differential equation (ADE) for memory field $\psi_{ij}(\mathbf{x}, t)$:

$$
\frac{\partial \psi_{ij}}{\partial t} + \left(\alpha_{\text{CFS},j} + \frac{d_{\text{PML},j}}{\kappa_{\text{PML},j}}\right)\psi_{ij}
= -\frac{d_{\text{PML},j}}{\kappa_{\text{PML},j}^2}\frac{\partial u_i}{\partial x_j},
\qquad
\widetilde{\frac{\partial u_i}{\partial x_j}} = \frac{1}{\kappa_{\text{PML},j}}\frac{\partial u_i}{\partial x_j} + \psi_{ij}.
$$

For strongly anisotropic crystals violating the Bécache–Fauqueux–Joly slowness stability criterion
($v_{g,j} k_j < 0$ for $\omega > 0$), the planner mandates multi-axial M-PML stabilization
($d_{\text{PML},\perp} = \chi_{\text{MPML}} d_{\text{PML},n}$, $\chi_{\text{MPML}} \in [0.1, 0.25]$)
or unconditionally dissipative acoustic ABL.

---

## 3. FDM realization (staggered Virieux grid)

1. **Free surface and prescribed traction (Schur ghost-variable closure on 6 faces and 12 corner edges):**
   On the staggered Virieux grid (`0710`), missing out-of-domain shear derivatives on boundary edges
   ($1 \le N_{\text{mech}}(e) < 4$) are treated as auxiliary ghost variables $\boldsymbol{\gamma}_{\text{ghost}}$
   eliminated via the discrete stationary/viscoelastic traction balance:
   $$
   2 C_{55,e}^{\text{eff}}\,\varepsilon_{xz,e} + 2 \eta_{55,e}^{\text{eff}}\,\dot{\varepsilon}_{xz,e}
   = t_{x,e}^{\text{ext}} - \sigma_{(xz),e}^{\text{mel,in}} - \sigma_{[xz],e}^{\text{mel,in}},
   $$
   discretized with the **L-stable `BDF2`** scheme (and single `BDF1` startup step at $n=0$ or
   timestep change), which reduces identically to the exact static Schur formula for $\eta = 0$
   without $(-1)^n$ oscillations. For rotated anisotropic crystals ($\Delta\mathbf{C}^{\text{anis}} \neq \mathbf{0}$),
   the boundary system $\mathbf{K}_{gg}$ is solved to an explicit a posteriori residual tolerance.
   On the 12 3D corner edges ($N_{\text{mech}}(e) = 1$), no out-of-bounds indices are read;
   $\varepsilon_{ab,e}^{\text{closure}}$ is closed from the single corner cell $c_0$ and
   $\omega_{ab,e}^{\text{closure}}$ copies the opposite interior edge with exact adjoint weight
   $(1 + \delta_{\text{opp}})$. Normal components use planar stress imaging with half-cell SBP
   mass $\frac{1}{2}V_c\rho$ and asymmetric shear stress
   $\sigma_{zx,N_z}^{\text{tot,bdy}} = t_x^{\text{ext}} - 2\sigma_{[xz],N_z}^{\text{mel,in}}$.
2. **Internal $\Gamma_{\text{FM/NM}}$ interface:** Arithmetic mass averaging $\rho^{\text{eff}}$ on
   faces and harmonic shear-modulus averaging $C_{44,55,66}^{\text{eff}}$ on edges (Moczo–Graves–Kristek),
   with fixed denominator $4$ in $\mathcal{I}^*_{e \leftarrow c}$ so discrete adjointness holds to
   machine precision.
3. **Clamped / PrescribedDisplacement:** Directly imposed on boundary face DOFs $\mathcal{G}_{f\alpha}$
   and eliminated symmetrically from implicit/quasistatic systems.
4. **Periodic / LysmerKuhlemeyer / AdeCfsPml:** Implemented via wrapped face/edge indexing (or Bloch
   phase factors in 1D-in-$z$ frequency-domain FDM), boundary face damper $-\mathbf{Z}_{\text{LK}}\mathbf{v}$,
   and auxiliary ADE-CFS-PML memory variables $\psi_{\alpha,\Phi}$ (`0710`, Eq. `eq-fdm-ade-cfs-pml`)
   allocated strictly inside the PML padding layers.

---

## 4. FEM realization (`SubMesh` / `ParSubMesh`)

1. **TractionFree (default) and $\Gamma_{\text{FM/NM}}$ jump:** Both are **natural variational
   conditions** enforced automatically without explicit surface integrals when the full asymmetric
   magnetic stress $\boldsymbol{\Sigma}^{\text{mag}} = \boldsymbol{\sigma}^{\text{mel}} + \boldsymbol{\sigma}^{\text{rot}}$
   is assembled inside $-\int_{\Omega_{\text{FM}}} \boldsymbol{\Sigma}^{\text{mag}} : \nabla\mathbf{w}_h\,dV$
   over conformal `SubMesh`/`ParSubMesh` elements (`0720`). Boundary attributes on newly exposed
   $\partial\Omega_{\text{mech}} \cap \partial\Omega_{\text{air}}$ facets are reconstructed via
   sorted vertex `FaceKey` lookup so authored IDT, Dirichlet, and impedance tags survive submesh extraction.
2. **Clamped / PrescribedDisplacement:** Essential BCs imposed via MFEM essential true-DOF lists
   (`ess_tdof_list`) mapped from reconstructed boundary attributes.
3. **PrescribedTraction:** Adds $+\int_{\partial\Omega_N} \mathbf{t}_{\text{ext}} \cdot \mathbf{w}_h\,dS$
   to the linear form.
4. **Periodic / LysmerKuhlemeyer / AdeCfsPml:** Enforced respectively via periodic/Bloch prolongation
   $C_u(\mathbf{k})$, boundary bilinear form $\int_{\Gamma_{\text{imp}}} \mathbf{w}_h \cdot \mathbf{Z}_{\text{LK}}\mathbf{v}_h\,dS$,
   and element-level ADE memory variables (time domain) or un-conjugated stretched Jacobians
   $s_1 s_2 s_3\,dV$ and $s_j^{-1}\partial_j$ (driven frequency domain).

---

## 5. ProblemIR representation

```rust
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MechanicalBoundaryConditionIR {
    TractionFree { surface: String },
    Clamped { surface: String },
    PrescribedDisplacement { surface: String, u: [f64; 3] },
    PrescribedTraction { surface: String, t: [f64; 3] },
    Periodic {
        axis: String,
        #[serde(default)]
        allow_affine_macrostrain: bool,
    },
    LysmerKuhlemeyer {
        surface: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        c_l_override_m_s: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        c_t_override_m_s: Option<f64>,
    },
    AdeCfsPml {
        faces: Vec<String>,
        thickness_m: f64,
        target_reflection: f64,
        polynomial_order: u32,
        kappa_max: f64,
        alpha_cfs_max_rad_s: f64,
        #[serde(default)]
        mpml_transverse_ratio: f64,
    },
}
```

### 5.1 Default and multi-component Fredholm compatibility

When no `MechanicalBoundaryConditionIR` entries target a mechanical surface, that surface defaults
to `TractionFree`. In quasistatic equilibrium (`QuasistaticElasticity`), every free connected
component $\Omega_{\text{mech}}^{(s)}$ without sufficient Dirichlet support carries up to $6$ rigid-body
nullspace modes ($d_{\text{null}} = \sum_s d_{\text{null}}^{(s)} \le 6 N_{\text{free\_comp}}$, reduced
from $6$ to $4$ on an easy axis when $\mathbf{K}_{\text{rot,2}} \succ 0$ stiffens transverse rotations).
If `include_lattice_rotation = true` produces a non-zero net magnetic torque $\boldsymbol{\tau}_{\text{mag}}^{(s)} \neq \mathbf{0}$
or if the full static Hessian $\mathbf{K}_{\text{stat}}(\mathbf{m}_0) = \mathbf{K} + \mathbf{K}_{\text{rot,2}}(\mathbf{m}_0)$
is not positive semidefinite on the free subspace, quasistatics fails closed and requires either
`Clamped` support or full `Elastodynamics`.

---

## 6. Validation

- **G1 free magnetostrictive cube:** Uniform $\mathbf{m} = (1, 0, 0)$ yields exact eigenstrain
  $\varepsilon_{xx} = +\lambda_{100}$, $\varepsilon_{yy} = \varepsilon_{zz} = -\frac{1}{2}\lambda_{100}$
  and zero excess strain energy $\frac{1}{2}\|\boldsymbol{\varepsilon} - \boldsymbol{\varepsilon}^{\text{mag}}\|_{\mathbf{C}}^2 \to 0$.
- **G2 Flauger 1D Ni/Al bilayer:** Verifies the free end $\sigma^{\text{tot}}_{xx} = 0$, nonzero
  transverse stresses $(\sigma^{\text{tot}}_{yy}, \sigma^{\text{tot}}_{zz}) = (+0.443746, -2.971754)\,\mathrm{MPa}$,
  and exact elastic stress jump across $\Gamma_{\text{FM/NM}}$.
- **G3 Rayleigh SAW, Thomsen pulse, and ADE-CFS-PML:** Verifies bipolar phase-inverting reflection at
  a free surface, exact Rayleigh phase speed on isotropic and $\text{YZ-LiNbO}_3$ substrates, exact
  ADE-CFS-PML transfer function identity at $\kappa=2, \alpha=d=1, \omega=3$, and broadband reflection
  $R(\omega) < 10^{-3}$.
