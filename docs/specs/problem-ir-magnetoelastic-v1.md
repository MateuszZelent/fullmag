# ProblemIR Magnetoelastic Extension v1

- Status: reference contract (v1 backward-compatible + v2 bidirectional phonon-magnetoelastic extension)
- Last updated: 2026-11-26
- Parent spec: `docs/specs/problem-ir-v0.md`
- Related physics notes: `docs/physics/0700-shared-magnetoelastic-semantics.md`, `docs/physics/0710-fdm-magnetoelastic-small-strain.md`, `docs/physics/0720-fem-magnetoelastic-small-strain-mfem-gpu.md`, `docs/physics/0725-coupled-magnon-polaron-frequency-domain.md`

---

## 1. Purpose

This specification defines the canonical `ProblemIR` schema for magnetoelasticity and bidirectional
phonon–magnon coupling across `FDM CPU`, `FDM GPU`, `FEM CPU`, and `FEM GPU`. All v1 fields from
`crates/fullmag-ir/src/mechanics.rs` remain backward compatible via `#[serde(default)]`, while v2
adds multi-domain $\Omega_{\text{mech}} = \Omega_{\text{FM}} \cup \Omega_{\text{NM}}$ elasticity,
full crystal symmetry with Bond rotation $\mathbf{R} \in SO(3)$, Melcher lattice rotation
$\omega_{ij}$, explicit `anisotropy_reference`, acoustic drives, FDT thermal phonon baths, and
coupled frequency-domain $(k, \omega)$ descriptors.

---

## 2. Legacy v1 additive sections (preserved for backward compatibility)

Existing `crates/fullmag-ir/src/mechanics.rs` structures (`ElasticMaterialIR`, `ElasticBodyIR`,
`MagnetostrictionLawIR`, `MechanicalBoundaryConditionIR`, `MechanicalLoadIR`,
`EnergyTermIR::Magnetoelastic`, `MechanicsIR`) remain valid and continue to deserialize unchanged.

(mel-ir-elasticity-module)=
## 3. Multi-domain elasticity module (`ObjectElasticityModuleIR`)

The computational universe decomposes into $\overline{\Omega_{\text{universe}}} = \overline{\Omega_{\text{FM}}} \cup \overline{\Omega_{\text{NM}}} \cup \overline{\Omega_{\text{air}}}$
with $\Omega_{\text{mech}} := \operatorname{int}(\overline{\Omega_{\text{FM}}} \cup \overline{\Omega_{\text{NM}}})$.
Air/vacuum $\Omega_{\text{air}}$ never carries mechanical DOFs. Both ferromagnetic objects
($\Omega_{\text{FM}}$) and non-magnetic phonon solids ($\Omega_{\text{NM}}$, e.g. $\text{GGG}$,
$\text{LiNbO}_3$, $\text{SiO}_2$, $\text{Al}$) attach an explicit `ObjectElasticityModuleIR`:

```rust
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "symmetry", rename_all = "snake_case")]
pub enum StiffnessTensorIR {
    Isotropic { lambda_pa: f64, mu_pa: f64 },
    Cubic { c11_pa: f64, c12_pa: f64, c44_pa: f64 },
    Tetragonal4mmm { c11_pa: f64, c12_pa: f64, c13_pa: f64, c33_pa: f64, c44_pa: f64, c66_pa: f64 },
    Hexagonal { c11_pa: f64, c12_pa: f64, c13_pa: f64, c33_pa: f64, c44_pa: f64 },
    Trigonal3m { c11_pa: f64, c12_pa: f64, c13_pa: f64, c14_pa: f64, c33_pa: f64, c44_pa: f64 },
    Orthorhombic {
        c11_pa: f64, c12_pa: f64, c13_pa: f64,
        c22_pa: f64, c23_pa: f64, c33_pa: f64,
        c44_pa: f64, c55_pa: f64, c66_pa: f64,
    },
    /// Symmetric 6x6 Voigt matrix in [11, 22, 33, 23, 13, 12] order, upper triangle row-major.
    AnisotropicVoigt21 { upper_triangle_pa: [f64; 21] },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MechanicalDampingIR {
    None,
    MassProportional { eta_m_per_s: f64 },
    KelvinVoigt { viscosity_voigt_pa_s: [f64; 21] },
    Rayleigh { alpha_r_per_s: f64, beta_r_s: f64 },
    Combined { eta_m_per_s: f64, viscosity_voigt_pa_s: [f64; 21] },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObjectElasticityModuleIR {
    pub id: String,
    pub object_id: String,
    pub density_kg_m3: f64,
    pub stiffness: StiffnessTensorIR,
    pub crystal_rotation_so3: Option<[[f64; 3]; 3]>,
    pub damping: MechanicalDampingIR,
    pub absorbing_boundary: Option<crate::SpatialAbsorbingLayerIR>,
    pub thermal_bath_enabled: bool,
}
```

Validation rules:
- Born mechanical stability: $\mathbf{C}_V^{\text{lab}} = \mathbf{M}_\sigma(\mathbf{R})\mathbf{C}_V^{\text{cryst}}\mathbf{M}_\sigma^{\mathsf{T}}(\mathbf{R}) \succ 0$ (all 6 eigenvalues strictly positive).
- `density_kg_m3 > 0`, `crystal_rotation_so3` orthonormal with $\det\mathbf{R} = +1$ (within $10^{-12}$).
- `MechanicalDampingIR` variants are mutually disjoint (no double-counting between `Rayleigh` and `Combined`), with $\eta_M \ge 0$ and $\boldsymbol{\eta}_V \succeq 0$; default damping is strictly `None` (`0.0`).
- Non-magnetic phonon solids ($\Omega_{\text{NM}}$) use `PhysicsObjectTypeIR::Solid` (`role = "solid"` in `SceneDocument`) and attach `ObjectElasticityModuleIR` without requiring magnetic material or magnetization assets; `PeriodicUnknownFamilyIR::DisplacementDynamic` carries Bloch-periodic displacement DOFs.

(mel-ir-magnetoelastic-module)=
## 4. Magnetoelastic coupling module (`ObjectMagnetoelasticModuleIR`)

Attached exclusively to ferromagnetic objects (`object_id` $\in \Omega_{\text{FM}}$):

```rust
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MagnetostrictionLawIR {
    Cubic { name: String, b1: f64, b2: f64 },
    Isotropic { name: String, lambda_s: f64 },
    Hexagonal { name: String, b1_pa: f64, b2_pa: f64, b3_pa: f64, b4_pa: f64 },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AnisotropyReferenceIR {
    #[default]
    StressFree,
    Clamped,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObjectMagnetoelasticModuleIR {
    pub id: String,
    pub object_id: String,
    pub law: MagnetostrictionLawIR,
    pub include_lattice_rotation: bool,
    pub include_shape_rotation: bool,
    pub include_barnett_gyromagnetic: bool,
    pub anisotropy_reference: AnisotropyReferenceIR,
}
```

Validation and semantic rules:
- Bidirectional modes create a `PhysicsGraphIR` dependency `elasticity_to_magnetoelastic` requiring an active `ObjectElasticityModuleIR` on the same `object_id`; missing elasticity fails closed (`magnetoelastic_requires_object_elasticity`).
- `AnisotropyReferenceIR::StressFree` (default) adds $\Delta K_{c1}^{\text{ms}} = \frac{B_2^2}{2 C_{44}} - \frac{B_1^2}{C_{11}-C_{12}}$ internally so $(K_{c1}^{\text{free}}, U_{\text{eigen}})$ and $(K_{c1}^{\text{clamped}}, E_{\text{el}} + E_{\text{mel}}^{\text{sym}})$ match up to an additive constant.
- `include_lattice_rotation = true` enables consistent $\mathcal{O}(\omega^2)$ Melcher–Bonsall coupling across $E_{\text{rot}}$, $\mathbf{H}_{\text{mel}}^{\text{rot}}$, and $\boldsymbol{\sigma}^{\text{rot}}$.
- `include_shape_rotation = true` (thin-film $kd \ll 1$ surface-tilt correction) and `include_barnett_gyromagnetic = true` (rotational Gilbert dissipation $\partial_t\mathbf{m} - \boldsymbol{\Omega}_{\text{lat}}\times\mathbf{m}$) are represented in IR and fail closed in the v2.0 planner until v2.1 qualification.
- **Hydrostatic isotropic energy offset between legacy Mode 1 and traceless Modes 2–3:** Legacy one-way `prescribed_strain` (`crates/fullmag-engine/src/magnetoelastic.rs:195`) evaluates $e_{\text{mel}}^{\text{legacy}} = B_1 \sum_i m_i^2 \varepsilon_{ii} + 2 B_2 (\varepsilon_{yz} m_y m_z + \varepsilon_{xz} m_x m_z + \varepsilon_{xy} m_x m_y)$, whereas the canonical traceless bidirectional v2 form subtracts the isotropic hydrostatic offset $-\frac{1}{3}B_1\operatorname{tr}\boldsymbol{\varepsilon}$: $e_{\text{mel}}^{\text{sym,cub}} = B_1 \sum_i \varepsilon_{ii}(m_i^2 - \frac{1}{3}) + 2 B_2 (\varepsilon_{yz} m_y m_z + \varepsilon_{xz} m_x m_z + \varepsilon_{xy} m_x m_y)$. Consequently, for hydrostatic strain $\varepsilon_{xx} = \varepsilon_{yy} = \varepsilon_{zz} = a$ with $|\mathbf{m}| = 1$, legacy Mode 1 yields $e_{\text{mel}}^{\text{legacy}} = B_1 a$ while traceless Modes 2–3 (`quasistatic` and `elastodynamics`) yield exactly $0$ (eliminating unphysical hydrostatic stress $-\frac{1}{3}B_1 \mathbf{I}$); for pure shear ($\operatorname{tr}\boldsymbol{\varepsilon} = 0$), both conventions produce the identical energy density and effective field, and for prescribed strain with $|\mathbf{m}| = 1$ the LLG torque $\mathbf{m}\times\mathbf{H}_{\text{mel}}$ is unchanged.

(mel-ir-mechanics-modes-and-drives)=
## 5. Execution modes, acoustic drives, and equilibrium handoff

`mechanics` is optional on a time-evolution or relaxation stage. An omitted
field inherits the existing model default or a legacy LLG choice. The explicit
Python value `mechanics="none"` serializes as `{"kind":"none"}`. It disables
elastic motion, prescribed magnetostrictive fields, and the elastic thermal bath
on that stage. Later stages resolve against the same authored model. A purely
elastic stage with disabled mechanics has no degrees of freedom to evolve and
fails validation. The public builder defaults to elastodynamics for pure
elastic runs and quasistatic elasticity for pure elastic relaxation.

```rust
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MechanicsIR {
    #[serde(rename = "none")]
    Disabled,
    PrescribedStrain,
    QuasistaticElasticity {
        max_picard_iterations: u32,
        picard_tolerance: f64,
    },
    Elastodynamics {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mechanical_dt: Option<f64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AcousticDriveIR {
    IdtSurfaceTraction {
        drive_id: String,
        object_id: String,
        surface: String,
        center_m: [f64; 3],
        direction: [f64; 3],
        pitch_m: f64,
        finger_pairs: u32,
        metallization_ratio: f64,
        aperture_m: f64,
        traction_amplitude_pa: [f64; 3],
        frequency_hz: f64,
        phase_rad: f64,
        envelope: Option<crate::TimeEnvelopeIR>,
    },
    PicosecondLaserStrain {
        drive_id: String,
        object_id: String,
        surface: String,
        sigma_peak_pa: f64,
        absorption_depth_m: f64,
        spot_radius_m: Option<f64>,
        t0_s: f64,
        tau_rise_s: f64,
        tau_cool_s: f64,
    },
    HarmonicSurfaceTraction {
        drive_id: String,
        object_id: String,
        surface: String,
        traction_phasor_pa: [[f64; 2]; 3],
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EquilibriumMechanicalStateIR {
    pub u0_tensor_id: String,
    pub eps0_tensor_id: Option<String>,
    pub elastic_residual_norm: f64,
}
```

- **Equilibrium handoff (`EquilibriumMechanicalStateIR`):** A quasistatic relaxation stage (`add_relax(..., mechanics="quasistatic")`) publishes a certified `(m0, u0, eps0, H_mel0)` snapshot with `elastic_residual_norm <= 1e-10` and Fredholm balance verification per free component $s$, consumed by downstream `add_run`, `add_eigenmodes`, and `add_frequency_response` stages.
- **No silent fallback:** Requested execution lane, mechanics mode, and solver policy are preserved separately from resolved backend realization in provenance.

(mel-ir-fdm-virieux-imex-plan)=
## 6. FDM planner contract (`FdmElastodynamicsPlanIR`)

- `layout`: `"virieux_split_anis"` (production default, requiring $N_\alpha^{\text{mech}} \ge 2$ on non-periodic axes), `"plane_stress_2d"` (dedicated monolayer mode for $N_z^{\text{mech}} = 1$), or `"lebedev"` (4-subgrid layout recommended when interface stabilizer $\min_c \theta_c < 0.5$). Legacy collocated layouts are disallowed for production bidirectional FDM.
- Interface stabilizer $\theta_c \in (0, 1]$ applies **strictly on heterogeneous interface cells** where $\underline{C}_{aa,c}^{\text{harm}} < C'_{aa,c} - \epsilon_{\text{tol}}$, with $\theta_c \equiv 1$ unconditionally on homogeneous cells and soft single-cell layers.
- Time integrators: explicit symplectic `Velocity-Verlet` with Kelvin–Mandel CFL bound and `Stage-Synchronized Hermite Multirate` (mandatory Hermite corrector preserving FSAL, coupled error norm $\eta = \max(\eta_m, \eta_u)$); vertically implicit `IMEX-z HEVI` ($\beta_z = 1/2$, 3 scalar Thomas solves per column, adaptive viscous multiplier $\alpha_{\text{KV},z,c}$, 2-stage trapezoidal `PC2`); and 3D implicit `HHT-alpha`/`Newmark-beta`.

(mel-ir-fem-submesh-solver-plan)=
## 7. FEM planner contract (`FemMechanicalPlanIR`)

- Extracts conformal `mfem::SubMesh` / `mfem::ParSubMesh` over $\Omega_{\text{mech}} = \Omega_{\text{FM}} \cup \Omega_{\text{NM}}$, discarding $\Omega_{\text{air}}$ and all `Pyramid5` transition elements, with `FaceKey` boundary-attribute reconstruction on $\partial\Omega_{\text{mech}} \cap \partial\Omega_{\text{air}}$.
- Element policy: `Prism6` uses `MITC6/ANS + EAS-1` with split quadrature (`3x2 = 6` pts for stiffness vs. `6x2 = 12` pts of order $2p_m + p_u$ for $m^2\nabla w$, elevated to $4p_m + p_u$ when fourth-order anisotropies $K_{c1}, K_{u2}$ enter $\boldsymbol{\sigma}^{\text{rot}}$); `Tet4` fails closed for $\nu_{\text{eff}} \ge 0.48$; `Tet10` applies $\bar{\mathbf{B}}$ ($P_2/P_0$) for $0.45 < \nu_{\text{eff}} < 0.499$ and fails closed for $\nu_{\text{eff}} \ge 0.499$ pending `v2.1` Taylor–Hood $P_2/P_1^{\text{cont}}$.
- Multi-component RBM nullspace handling ($d_{\text{null}} \le 6 N_{\text{free\_comp}}$, reduced $6 \to 4$ on easy-axis equilibria), quadrature-point FDT noise sampling for consistent mass matrices, `Generalized-alpha` ($c_M = 1 - \alpha_m = \frac{2-\rho_\infty}{1+\rho_\infty}$) with stiffness filter $\phi_{\text{stiff}}$ and 1-iteration Defect-Correction `RK45`.
- Linear solvers: `GpuElasticCudssSolver` (cuDSS SPD + Frozen-Factor PCG accepted strictly via explicit Euclidean residual $\|b - Ax\|_2 \le \tau_{\text{rel}}\|b\|_2 + \tau_{\text{abs}}$), dual-path `Hypre 3.1.0` GPU `BoomerAMG`, `oneMKL PARDISO` (upper CSR for symmetric/Hermitian, full CSR for `mtype = 13`), and 3-weight `ParMETIS` (`ncon = 3`, `adjwgt = 50` on $\Gamma_{\text{FM/NM}}$).

(mel-ir-coupled-frequency-domain)=
## 8. Coupled frequency-domain contract (`modal_eigen` and `driven_response`)

Extends `StudyIR` frequency-domain stages with `include_mechanics: bool`, `equilibrium_source: Option<String>`, and `mechanical_damping_policy`:
- Canonical phasor convention $\exp(+\mathrm{i}\omega t)$ with $\lambda = \mathrm{i}\omega = -\Gamma + \mathrm{i}\omega_r$ ($\Gamma = \operatorname{Im}\omega \ge 0$) and Floquet phase `exp_minus_i_k_dot_delta_r`.
- Mandatory diagonal congruence scaling $\widetilde{L}_{\text{mp}} = E_{\text{scale}}^{-1} S_L^{\mathsf{T}} L_{\text{mp}} S$, $\widetilde{B}_{\text{mp}} = \omega_{\text{ref}} E_{\text{scale}}^{-1} S_L^{\mathsf{T}} B_{\text{mp}} S$ reducing $\kappa \sim 10^{21}$ to $\mathcal{O}(1)$.
- Exact Schur elimination of $\delta\mathbf{v}$ inside shift-and-invert solves, lossless HBAR Sylvester inertia counting (`MUMPS ICNTL(13)=1, ICNTL(24)=1, ICNTL(35)=0`, `INFOG(1)==0, INFOG(28)==0`, checking the full static Hessian kernel $\mathcal{H}_{\text{stat}}$), two-matrix `SLEPc EPS_GNHEP` (`STSINVERT`, `STSetShift(st, omega_target)`, `EPS_TARGET_MAGNITUDE`) as default/fallback for `EPS_GHIEP`, and unscaled physical hybridization index $\chi_{\text{ph}}^{(n)}$ from $\Psi^{(n)} = S\widetilde{\Psi}^{(n)}$.
