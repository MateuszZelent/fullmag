# Output Naming Policy — Magnetoelastic Extension v1

- Status: reference contract (v2 bidirectional extension)
- Last updated: 2026-11-26
- Parent spec: `docs/specs/output-naming-policy-v0.md`
- Related physics notes: `docs/physics/0700-shared-magnetoelastic-semantics.md`, `docs/physics/0725-coupled-magnon-polaron-frequency-domain.md`

---

## 1. Purpose

This document extends the canonical observable dictionary from `output-naming-policy-v0.md` with all
time-domain, quasistatic, elastodynamic, and coupled frequency-domain magnetoelastic quantities. All
four execution lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`), Zarr writers, CAS tensor records,
and FMVP v5 visualizers must publish these exact canonical names and SI units.

(mel-output-canonical-fields-and-scalars)=
## 2. Canonical observables

### 2.1 Fields

| Name | Kind | Type | SI unit | Domain | Description |
|------|------|------|---------|--------|-------------|
| `H_mel` | vector field | `[f64; 3]` per cell/node | $\mathrm{A\,m^{-1}}$ | $\Omega_{\text{FM}}$ | total magnetoelastic + magnetorotational effective field $\mathbf{H}_{\text{mel}}^{\text{sym}} + \mathbf{H}_{\text{mel}}^{\text{rot}}$ |
| `u` | vector field | `[f64; 3]` per cell/node | $\mathrm{m}$ | $\Omega_{\text{mech}}$ | mechanical displacement vector $\mathbf{u}$ |
| `u_dot` | vector field | `[f64; 3]` per cell/node | $\mathrm{m\,s^{-1}}$ | $\Omega_{\text{mech}}$ | mechanical velocity $\mathbf{v} = \partial_t\mathbf{u}$ (elastodynamics only) |
| `eps` | tensor field | `[f64; 6]` per cell/node | $1$ | $\Omega_{\text{mech}}$ | symmetric **tensor** strain $[\varepsilon_{11}, \varepsilon_{22}, \varepsilon_{33}, \varepsilon_{23}, \varepsilon_{13}, \varepsilon_{12}]$ (no shear factor $2$) |
| `gl_strain` | tensor field | `[f64; 6]` per cell/node | $1$ | Green–Lagrange region | Green–Lagrange strain in the same tensor convention as `eps` |
| `pk2_stress` | tensor field | `[f64; 6]` per cell/node | Pa | Green–Lagrange region | elastic second Piola–Kirchhoff stress in the same component order as `eps` |
| `pk1_stress` | tensor field | `[f64; 9]` per cell/node | Pa | Green–Lagrange region | elastic first Piola–Kirchhoff stress, all nine components in row-major order |
| `sigma` | tensor field | `[f64; 6]` per cell/node | $\mathrm{Pa}$ | $\Omega_{\text{mech}}$ | symmetric total stress $[\sigma^{\text{sym}}_{11}, \sigma^{\text{sym}}_{22}, \sigma^{\text{sym}}_{33}, \sigma^{\text{sym}}_{23}, \sigma^{\text{sym}}_{13}, \sigma^{\text{sym}}_{12}]$ ($\boldsymbol{\sigma}^{\text{el}} + \boldsymbol{\sigma}^{\text{mel}} + \boldsymbol{\sigma}^{\text{visc}}$) |
| `omega_rot` | axial/antisym field | `[f64; 3]` per cell/node | $1$ | $\Omega_{\text{mech}}$ | antisymmetric local lattice rotation components $[\omega_{23}, \omega_{13}, \omega_{12}]$ where $\omega_{ij} = \frac{1}{2}(\partial_j u_i - \partial_i u_j)$ |
| `sigma_rot` | antisym stress field | `[f64; 3]` per cell/node | $\mathrm{Pa}$ | $\Omega_{\text{FM}}$ | antisymmetric Melcher magnetorotational stress $[\sigma^{\text{rot}}_{23}, \sigma^{\text{rot}}_{13}, \sigma^{\text{rot}}_{12}]$ ($\sigma^{\text{rot}}_{ij} = -\sigma^{\text{rot}}_{ji}$) |
| `eden_el` | scalar field | `f64` per cell/node | $\mathrm{J\,m^{-3}}$ | $\Omega_{\text{mech}}$ | elastic strain energy density $e_{\text{el}} = \frac{1}{2}\boldsymbol{\varepsilon} : \mathbf{C}^{\text{lab}} : \boldsymbol{\varepsilon}$ |
| `eden_mel` | scalar field | `f64` per cell/node | $\mathrm{J\,m^{-3}}$ | $\Omega_{\text{FM}}$ | canonical traceless magnetoelastic + magnetorotational energy density $e_{\text{mel}}^{\text{sym}} + e_{\text{mel}}^{\text{rot}}$ |
| `eden_kin_el` | scalar field | `f64` per cell/node | $\mathrm{J\,m^{-3}}$ | $\Omega_{\text{mech}}$ | mechanical kinetic energy density $\frac{1}{2}\rho|\mathbf{v}|^2$ (elastodynamics only) |

### 2.2 Scalars and spectral mode diagnostics

| Name | Kind | Type | SI unit | Description |
|------|------|------|---------|-------------|
| `E_mel` | scalar | `f64` | $\mathrm{J}$ | total magnetoelastic + magnetorotational coupling energy $\int_{\Omega_{\text{FM}}} (e_{\text{mel}}^{\text{sym}} + e_{\text{mel}}^{\text{rot}})\,dV$ |
| `E_el` | scalar | `f64` | $\mathrm{J}$ | total elastic strain energy $\frac{1}{2}\int_{\Omega_{\text{mech}}} \boldsymbol{\varepsilon} : \mathbf{C}^{\text{lab}} : \boldsymbol{\varepsilon}\,dV$ |
| `E_kin_el` | scalar | `f64` | $\mathrm{J}$ | total mechanical kinetic energy $\frac{1}{2}\int_{\Omega_{\text{mech}}} \rho|\mathbf{v}|^2\,dV$ (elastodynamics only) |
| `max_u` | scalar | `f64` | $\mathrm{m}$ | maximum $\|\mathbf{u}\|_2$ across $\Omega_{\text{mech}}$ |
| `max_sigma_vm` | scalar | `f64` | $\mathrm{Pa}$ | maximum von Mises equivalent stress across $\Omega_{\text{mech}}$ |
| `elastic_residual_norm` | scalar | `f64` | $1$ | relative Euclidean residual norm of the mechanical linear/quasistatic solve |
| `mode_hybridization_index` | modal scalar | `f64` per eigenmode | $1$ | dimensionless phonon participation index $\chi_{\text{ph}}^{(n)} = \overline{\mathcal{E}}_{\text{ph}}^{(n)} / (\overline{\mathcal{E}}_{\text{mag}}^{(n)} + \overline{\mathcal{E}}_{\text{ph}}^{(n)}) \in [0, 1]$ computed strictly after unscaling $\Psi^{(n)} = S\widetilde{\Psi}^{(n)}$ |

### 2.3 Naming convention

Follows `output-naming-policy-v0.md` §2.3:

- Field names: lowercase with underscores (`u`, `u_dot`, `eps`, `sigma`, `omega_rot`, `sigma_rot`).
- Energy densities: `eden_` prefix (`eden_el`, `eden_mel`, `eden_kin_el`).
- Total energy terms: `E_` prefix (`E_mel`, `E_el`, `E_kin_el`).
- Effective field: `H_` prefix (`H_mel`).
- Symmetric 6-component tensor fields use Voigt index order `[11, 22, 33, 23, 13, 12]`.
- Antisymmetric 3-component fields (`omega_rot`, `sigma_rot`) use the matching shear-pair order `[23, 13, 12]`.

---

## 3. Integration with `E_total`, `H_eff`, and Mode 1 legacy energy offset

When magnetoelastic coupling is active:

- `E_total` ($E_{\text{tot}} \equiv \mathcal{H}_{\text{tot}} = T[\mathbf{v}] + E_{\text{pot}}[\mathbf{m}, \mathbf{u}, t]$) includes `E_mel` and `E_el` (and `E_kin_el` in elastodynamics).
- `H_eff` includes `H_mel` (both $\mathbf{H}_{\text{mel}}^{\text{sym}}$ and $\mathbf{H}_{\text{mel}}^{\text{rot}}$ when `include_lattice_rotation = true`).
- **Traceless v2 `E_mel` / `eden_mel` vs. legacy Mode 1 (`prescribed_strain`):**
  Existing one-way Mode 1 kernels (`crates/fullmag-engine/src/magnetoelastic.rs::e_mel_density_single`
  and `backends/fem/cpu/mfem/interactions/magnetoelastic_prescribed_strain.cpp::compute_magnetoelastic_field`)
  evaluate $e_{\text{mel}}^{\text{legacy}} = B_1 \sum_i m_i^2 \varepsilon_{ii} + 2 B_2 (\varepsilon_{23} m_2 m_3 + \varepsilon_{13} m_1 m_3 + \varepsilon_{12} m_1 m_2)$,
  which differs from the canonical traceless v2 density $e_{\text{mel}}^{\text{sym,cub}}$ by the
  isotropic offset $+\frac{1}{3}B_1 \operatorname{tr}\boldsymbol{\varepsilon}$. For prescribed strain
  with $|\mathbf{m}| = 1$, $\mathbf{H}_{\text{mel}}$ and LLG trajectories are identical under both
  conventions, whereas bidirectional coupling requires the traceless v2 form $(m_i^2 - \frac{1}{3})$
  to avoid an unphysical hydrostatic pressure $+\frac{1}{3}B_1 \mathbf{I}_3$ in demagnetized states.

---

## 4. Tensor field layout

Symmetric 6-component fields (`eps`, `sigma`) are stored as contiguous `[f64; 6]` arrays:

```text
index 0: xx (11)
index 1: yy (22)
index 2: zz (33)
index 3: yz (23)
index 4: xz (13)
index 5: xy (12)
```

Engineering shear strains ($\gamma_{ij} = 2\varepsilon_{ij}$ for $i \neq j$) are **never** written
to `eps`; exported `eps` always stores tensor strain components $\varepsilon_{ij}$, even though
internal FEM strain matrices $\mathbf{B}_e$, stiffness Hooke matrices $\mathbf{C}_V^{\text{lab}}$,
and `PrescribedStrain` IR inputs use engineering Voigt vectors $\boldsymbol{\varepsilon}_V = \mathbf{W}_V \boldsymbol{\varepsilon}_{\text{ten}}$.

---

## 5. Validation rules

- Output names must match this dictionary; unknown names are rejected at validation time.
- `gl_strain`, `pk1_stress` and `pk2_stress` require Green–Lagrange kinematics. Both stresses are derivatives of the same elastic energy.
- `u_dot`, `E_kin_el`, and `eden_kin_el` are legal only when `mechanics = Elastodynamics`.
- `elastic_residual_norm` is legal for `QuasistaticElasticity` and implicit `Elastodynamics`.
- `sigma_rot` is populated when `include_lattice_rotation = true` (and zero otherwise).
- `mode_hybridization_index` is emitted on every eigenpair of coupled `modal_eigen` stages
  (`include_mechanics = true`), strictly constrained to $[0, 1]$ and evaluated in physical SI units
  after unscaling $\Psi^{(n)} = S\widetilde{\Psi}^{(n)}$.

---

## 6. Reserved future names

| Name | Kind | SI unit | Notes |
|------|------|---------|-------|
| `eps_mag` | tensor field | $1$ | magnetostrictive eigenstrain $\boldsymbol{\varepsilon}^{\text{mag}}(\mathbf{m})$ |
| `eps_el` | tensor field | $1$ | elastic strain $\boldsymbol{\varepsilon} - \boldsymbol{\varepsilon}^{\text{mag}}(\mathbf{m})$ |
| `u_boundary` | vector field | $\mathrm{m}$ | displacement on $\partial\Omega_{\text{mech}}$ |
