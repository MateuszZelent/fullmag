# MTJ Multilayer Stack, Interlayer Exchange, Exchange Bias, and Granular Pinning

- **Status:** Draft — implementation-blocking normative physics contract (Phase 2 MTJ specification; M1.1 FDM and M2.1/M2.2e FEM FP64 `implemented_partial`)
- **Owners:** Fullmag core
- **Last updated:** 2026-12-26
- **Related physics notes:** `docs/physics/llg_conventions.md`, `docs/physics/0101-swept-mesh-through-thickness.md`, `docs/physics/0104-material-regions-parameter-fields-and-interface-couplings.md`, `docs/physics/0106-fem-mixed-prism-pyramid-shared-domain.md`, `docs/physics/0406-thermal-noise.md`, `docs/physics/0421-fdm-multilayer-convolution-demag.md`, `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md`, `docs/physics/1050-inl-vpw34-tj8562-vortex-mtj-validation-suite.md`
- **Related ADRs and specs:** `docs/adr/0088-mtj-tunnel-barrier-and-multilayer-interface-architecture.md`, `docs/specs/mtj-dynamics-runtime-contract-v1.md`, `docs/architecture/backend-golden-masterplan.md`
- **Formula versions:** `interlayer_exchange_bilinear_biquadratic.fullmag.v1`, `exchange_bias_unidirectional.fullmag.v1`, `exchange_bias_rotatable_af.fullmag.v1`, `interfacial_pma_vcma.fullmag.v1`, `voronoi_granular_field.v1`
- **Anchor experimental stack:** INL Braga / Alex Jenkins vortex-MTJ sample `VPW34-TJ8562` (`[5 Ta / 50 CuN]x2 / 5 Ta / 5 Ru / 6 IrMn / 2.0 CoFe30 / 0.825 Ru / 2.6 CoFe40B20 / MgO [8 Ohm·um^2] / 2.0 CoFe40B20 / 0.21 Ta / 80 CoFeSiB / 10 Ta / 7 Ru`, thicknesses in $\mathrm{nm}$)

(problem-statement)=
## 1. Problem Statement

A realistic full-stack Magnetic Tunnel Junction (MTJ) nanopillar cannot be reduced to a single uniformly magnetized free layer above a frozen polarizer. In delivered vortex-MTJ devices such as INL Braga `VPW34-TJ8562`, four magnetic sublayers spanning more than two orders of magnitude in thickness are coupled simultaneously across sub-nanometer spacers and insulating barriers:

1. **Antiferromagnetic pinning and synthetic antiferromagnet (SAF) reference trilayer:** `6.0 nm IrMn / 2.0 nm CoFe30 / 0.825 nm Ru / 2.6 nm CoFe40B20`. Interfacial exchange bias from `IrMn` shifts the `CoFe30 / Ru / CoFe40B20` antiferromagnetic RKKY spin-flop transitions asymmetrically ($+100\text{–}150\;\mathrm{mT}$ vs $-450\;\mathrm{mT}$ in thin-film VSM, hard-axis saturation $\pm 800\;\mathrm{mT}$). Above spin-flop, the reference layer tilts dynamically; even at zero applied field, finite vertical layer separation and small moment mismatch generate an uncompensated dipolar stray field onto the free layer that shifts the vortex core equilibrium and breaks Oersted-field chirality symmetry.
2. **Composite free layer across a sub-nanometer texture breaker:** `2.0 nm CoFe40B20 / 0.21 nm Ta / 80 nm CoFeSiB`. The `2.0 nm CoFe40B20` interfacial layer preserves coherent $\Delta_1$ MgO tunneling (high TMR) and absorbs interfacial spin-transfer torque, while the `0.21 nm Ta` dusting layer blocks bcc(001) crystallization from propagating into the amorphous `80 nm CoFeSiB` vortex body while transmitting strong ferromagnetic interlayer exchange ($J_1 > 0$). Because the exchange length of amorphous `CoFeSiB` is $\ell_{\mathrm{ex}} \approx 6\text{–}9\;\mathrm{nm} \ll 80\;\mathrm{nm}$, the free layer exhibits full 3D through-thickness curling and perpendicular standing spin waves.
3. **Interfacial perpendicular magnetic anisotropy (iPMA) and VCMA at `CoFe40B20 / MgO`:** Surface-localized anisotropy $K_{s,0}$ partially offsets local demagnetization inside the `2.0 nm CoFe40B20` sublayers and is modulated linearly by the tunnel-barrier electric field $E_{\mathrm{MgO}}$ ($\xi_{\mathrm{VCMA}}$).
4. **Conical pillar geometry and microstructural pinning disorder:** Ion-milled pillars ($d = 100\text{–}1000\;\mathrm{nm}$) exhibit tapered/conical sidewalls (`Cone`) and—in polycrystalline reference stacks such as `NiFe`—Voronoi grain pinning potentials that create resistance staircases and sub-threshold pinned modes ($P_{\mathrm{rf}} < P_{\mathrm{rf}}^t$), in sharp contrast to pinning-free amorphous `CoFeSiB`.

This page is the single canonical owner of the magnetic multilayer stack physics, interfacial magnetic couplings (bilinear + biquadratic interlayer exchange, exchange bias, interfacial PMA + VCMA), Voronoi polycrystalline disorder fields, and thin-film/tapered multilayer discretization contracts across all four Fullmag execution lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`). Tunnel-barrier charge and spin transport belong to `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md`.

### Current Four-Lane Capability and Qualification Summary

| Solver Family | Device | Current Status | Evidence-Based Scope and Boundaries |
| :--- | :--- | :--- | :--- |
| **FDM** | **CPU** | `implemented_partial` | Variable-$dz$ multilayer FDM FP64 (`mtj.multilayer_interfaces.fdm_m1.v1`, M1.1) supports shifted Newell demag (`0421`), bilinear/biquadratic `InterlayerExchangeCoupling` (`J1`/`J2`), static unidirectional `ExchangeBiasInterface` (EB-1), and `InterfacialAnisotropy` (iPMA + live VCMA); EB-2/EB-3, `fm.fields.voronoi`, FP32, and single-grid multilayer fallback fail closed, and no managed release qualification receipt exists yet (`unvalidated`). |
| **FDM** | **GPU** | `implemented_partial` | Device-resident CUDA FP64 multilayer kernels (`mtj.multilayer_interfaces.fdm_m1.v1`, M1.1) implement `J1`/`J2`, EB-1, and iPMA + live VCMA with shifted demag convolution and zero silent GPU-to-CPU fallback; `two_d_stack`, EB-2/EB-3, `fm.fields.voronoi`, FP32, and managed release receipts remain pending/fail-closed (`unvalidated`). |
| **FEM** | **CPU** | `implemented_partial` | Swept `prism6` `cylinder` and tapered `cone_frustum` (`_gmsh_swept.py`, `mixed_certificate_v3`, M2.1/M2.2e) with DG0-$W_i$ zero-thickness surface operators (`interlayer_exchange.cpp`, `exchange_bias.cpp`, `interfacial_anisotropy.cpp`), tie-reduced split-interface airbox Poisson demag (`demag_poisson_tie.cpp`), and `Full2x2` modal linearizations are verified on FP64 dev contracts (`mtj_m2_1_b1_fem_saf`, `mtj_m2_1_b3_fem_eigen`); EB-2/EB-3, `fm.fields.voronoi`, FP32, and managed release qualification receipts remain pending/fail-closed (`unvalidated`). |
| **FEM** | **GPU** | `implemented_partial` | Native CUDA FP64 kernels (`backends/fem/gpu/cuda/interactions/mtj/*_kernels.cu`), `mixed_certificate_v3` `cylinder`/`cone_frustum` lowering, tie-reduced split-interface airbox Poisson demag (`reduce_sparse_matrix_by_tie_classes_to_device_csr`), device `BarrierVoltageView` live VCMA (`M2.2e`), and `cuDSS` `Full2x2` eigenmodes pass RTX 3080 parity against FEM CPU with zero warm-step transfers and zero CPU fallback; EB-2/EB-3, `fm.fields.voronoi`, FP32, and managed release receipts remain pending (`unvalidated`). |

(governing-equations)=
## 2. Governing Equations

All magnetic sublayers evolve under Fullmag's canonical Landau–Lifshitz–Gilbert (LLG) equation (`docs/physics/llg_conventions.md`, `0960`) with unit magnetization $|\mathbf{m}| = 1$, reduced gyromagnetic ratio $\gamma_0 = \mu_0 \gamma_e > 0$, and variational effective field $\mathbf{H}_{\mathrm{eff}} = -\frac{1}{\mu_0 M_s}\frac{\delta \mathcal{E}}{\delta \mathbf{m}} + \mathbf{H}_{\mathrm{oe}} + \mathbf{H}_{\mathrm{th}}$.

(mtj-1010-interlayer-exchange-contract)=
### 2.1 Bilinear and Biquadratic Interlayer Exchange Coupling (RKKY and Ultrathin Spacers)

Across an oriented nonmagnetic spacer interface $\Gamma_{12}$ separating ferromagnetic layers $1$ and $2$ (such as `0.825 nm Ru` in the SAF or `0.21 nm Ta` in the composite free layer), the canonical areal interlayer exchange energy is:

```{math}
:label: eq-1010-iec-energy
E_{\mathrm{IEC}} = -\iint_{\Gamma_{12}} \left[ J_1\,(\mathbf{m}_1 \cdot \mathbf{m}_2) + J_2\,(\mathbf{m}_1 \cdot \mathbf{m}_2)^2 \right] dS.
```

Sign conventions frozen across Fullmag (`0104`, `1010`):
- **$J_1 < 0$:** Antiferromagnetic (AFM) bilinear coupling favoring $\mathbf{m}_1 \cdot \mathbf{m}_2 = -1$ (e.g., `2.0 nm CoFe30 / 0.825 nm Ru / 2.6 nm CoFe40B20` SAF).
- **$J_1 > 0$:** Ferromagnetic (FM) bilinear coupling favoring $\mathbf{m}_1 \cdot \mathbf{m}_2 = +1$ (e.g., `2.0 nm CoFe40B20 / 0.21 nm Ta / 80 nm CoFeSiB` composite free layer).
- **$J_2 < 0$:** Biquadratic coupling favoring $90^\circ$ orthogonal alignment ($\mathbf{m}_1 \cdot \mathbf{m}_2 = 0$, typical of spacer thickness fluctuations and Slonczewski loose-spin mechanisms); **$J_2 > 0$** favors collinear alignment.

Taking the functional derivative $\mathbf{H}_{\mathrm{IEC},i} = -\frac{1}{\mu_0 M_{s,i}}\frac{\delta E_{\mathrm{IEC}}}{\delta \mathbf{m}_i}$ yields the thickness-homogenized effective fields acting on the boundary cells of thickness $t_1, t_2$ adjacent to $\Gamma_{12}$:

```{math}
:label: eq-1010-iec-field
\mathbf{H}_{\mathrm{IEC},1} = \frac{J_1 + 2 J_2\,(\mathbf{m}_1 \cdot \mathbf{m}_2)}{\mu_0 M_{s,1} t_1}\,\mathbf{m}_2,
\qquad
\mathbf{H}_{\mathrm{IEC},2} = \frac{J_1 + 2 J_2\,(\mathbf{m}_1 \cdot \mathbf{m}_2)}{\mu_0 M_{s,2} t_2}\,\mathbf{m}_1.
```

(mtj-1010-exchange-bias-contract)=
### 2.2 Interfacial Exchange Bias (`IrMn / CoFe30`) and Asymmetric SAF Spin-Flop

Three fidelity models are contracted under `ExchangeBiasInterface.af_model`:

1. **Level EB-1 (`static_unidirectional`, canonical Tier-1 baseline):** Interfacial coupling on $\Gamma_{\mathrm{AF/FM}}$ between antiferromagnetic `6.0 nm IrMn` and pinned layer FM1 (`2.0 nm CoFe30`) combines unidirectional exchange bias $J_{\mathrm{eb}} \ge 0$ along unit pinning axis $\hat{\mathbf{u}}_{\mathrm{eb}}$ with rotatable/uniaxial coercivity enhancement $K_{\mathrm{rot}} \ge 0$ (Meiklejohn–Bean [1, 2]):

```{math}
:label: eq-1010-eb-energy
E_{\mathrm{eb}} = -\iint_{\Gamma_{\mathrm{AF/FM}}} \left[ J_{\mathrm{eb}}\,(\mathbf{m}_1 \cdot \hat{\mathbf{u}}_{\mathrm{eb}}) + K_{\mathrm{rot}}\,(\mathbf{m}_1 \cdot \hat{\mathbf{u}}_{\mathrm{eb}})^2 \right] dS.
```

The corresponding thickness-homogenized effective field on the boundary cell of FM1 (thickness $t_1$, saturation magnetization $M_{s,1}$) is:

```{math}
:label: eq-1010-eb-field
\mathbf{H}_{\mathrm{eb},1} = \frac{J_{\mathrm{eb}}}{\mu_0 M_{s,1} t_1}\,\hat{\mathbf{u}}_{\mathrm{eb}} + \frac{2 K_{\mathrm{rot}}}{\mu_0 M_{s,1} t_1}\,(\mathbf{m}_1 \cdot \hat{\mathbf{u}}_{\mathrm{eb}})\,\hat{\mathbf{u}}_{\mathrm{eb}}.
```

2. **Level EB-2 (`mauri_domain_wall`, Tier-3 extension):** Following Mauri et al. [4], reversing FM1 winds a partial planar domain wall of areal energy $\sigma_{\mathrm{DW}} = 2\sqrt{A_{\mathrm{AF}} K_{\mathrm{AF}}}$ inside `IrMn`, introducing an interfacial AF Néel angle $\beta_{\mathrm{AF}}$ coupled to FM1 angle $\theta_1$:

```{math}
:label: eq-1010-eb-mauri
e_{\mathrm{Mauri}}(\theta_1, \beta_{\mathrm{AF}}) = -J_{\mathrm{int}}\cos(\theta_1 - \beta_{\mathrm{AF}}) + \sigma_{\mathrm{DW}}\,(1 - \cos\beta_{\mathrm{AF}}),
```

which saturates effective pinning at $J_{\mathrm{eb}} \le \sigma_{\mathrm{DW}}$ and captures asymmetric reversal wings.

3. **Level EB-3 (`granular_thermal_af`, Tier-3 extension):** Polycrystalline `6 nm IrMn` is partitioned into columnar grains of volume $V_g$ with Néel–Arrhenius blocking temperatures $T_B(V_g) \propto K_{\mathrm{AF}} V_g / k_B$ (O'Grady et al. [5]): thermally stable grains ($T_B > T$) contribute fixed $J_{\mathrm{eb}}$, while thermally unstable grains ($T_B \lesssim T$) switch reversibly with FM1 and drive coercivity and training.

#### Analytical SAF Spin-Flop Condition (Benchmark Inversion for INL `VPW34` Fig. 1)

For a compensated thin-film SAF (`2.0 nm CoFe30 / 0.825 nm Ru / 2.6 nm CoFe40B20`) with areal moments $m_1^{\mathrm{2D}} = M_{s,1} t_1 \approx m_2^{\mathrm{2D}} = M_{s,2} t_2 \equiv m^{\mathrm{2D}}$, antiferromagnetic coupling $J_{\mathrm{AF}} = -J_1 > 0$, exchange-bias field $B_{\mathrm{eb}} = J_{\mathrm{eb}} / m^{\mathrm{2D}}$, and RKKY exchange field $B_{\mathrm{ex}} = J_{\mathrm{AF}} / m^{\mathrm{2D}}$ (neglecting $K_{u,i}, J_2$ in the leading analytical estimate), vanishing of the Hessian determinant around the zero-field antiparallel state $(\theta_1 = 0, \theta_2 = \pi)$ under an easy-axis induction $B = \mu_0 H$ yields the asymmetric spin-flop quadratic:

```{math}
:label: eq-1010-saf-spinflop
B^2 + B_{\mathrm{eb}}\,B - B_{\mathrm{eb}}\,B_{\mathrm{ex}} = 0,
\qquad
B_{\mathrm{SF},\pm} = \frac{-B_{\mathrm{eb}} \pm \sqrt{B_{\mathrm{eb}}^2 + 4 B_{\mathrm{eb}} B_{\mathrm{ex}}}}{2}.
```

Inverting INL `VPW34` Fig. 1 ($B_{\mathrm{SF},+} \approx +100\text{–}150\;\mathrm{mT}$, midpoint $+125\;\mathrm{mT}$; $B_{\mathrm{SF},-} \approx -450\;\mathrm{mT}$; hard-axis saturation $B_{\mathrm{sat}}^{\mathrm{HA}} \approx 2 B_{\mathrm{ex}} + B_{\mathrm{eb}} \approx \pm 800\;\mathrm{mT}$) gives $B_{\mathrm{eb}} = -(B_{\mathrm{SF},+} + B_{\mathrm{SF},-}) \approx 300\text{–}350\;\mathrm{mT}$ ($J_{\mathrm{eb}} \approx 0.75\text{–}0.88\;\mathrm{mJ\,m^{-2}}$) and $B_{\mathrm{ex}} = |B_{\mathrm{SF},+} B_{\mathrm{SF},-}|/B_{\mathrm{eb}} \approx 130\text{–}225\;\mathrm{mT}$ ($J_1 \approx -0.33\text{ to }-0.9\;\mathrm{mJ\,m^{-2}}$ including hard-axis and moment-imbalance refinement).

(mtj-1010-interfacial-pma-vcma-contract)=
### 2.3 Interfacial Perpendicular Magnetic Anisotropy (iPMA) and Linear VCMA

At each `CoFe40B20 / MgO` interface $\Gamma_{\mathrm{MgO}}$ with oriented normal $\hat{\mathbf{n}}$ ($\mathrm{RL} \to \mathrm{FL}$, $+\hat{\mathbf{z}}$ in `VPW34-TJ8562`), Fe $3d$–O $2p$ hybridization produces interfacial PMA $K_{s,0}$ modulated linearly by the normal electric field $E_{\mathrm{MgO}} = \mathbf{E}\cdot\hat{\mathbf{n}} = +\Delta\Phi / t_{\mathrm{MgO}}$ ($\Delta\Phi = \Phi^- - \Phi^+$, matching `1020`):

```{math}
:label: eq-1010-ipma-vcma
E_{\mathrm{iPMA+VCMA}} = -\iint_{\Gamma_{\mathrm{MgO}}} \left(K_{s,0} + \xi_{\mathrm{VCMA}}\,E_{\mathrm{MgO}}\right)(\mathbf{m} \cdot \hat{\mathbf{n}})^2\,dS,
\qquad
E_{\mathrm{MgO}} = \frac{\Delta\Phi}{t_{\mathrm{MgO}}},
\qquad
\mathbf{H}_{\mathrm{iPMA+VCMA}} = \frac{2\left(K_{s,0} + \xi_{\mathrm{VCMA}}\,E_{\mathrm{MgO}}\right)}{\mu_0 M_s t_F}\,(\mathbf{m}\cdot\hat{\mathbf{n}})\,\hat{\mathbf{n}}.
```

(mtj-1010-voronoi-granular-contract)=
### 2.4 Voronoi Polycrystalline Pinning Fields and Exchange Length

Polycrystalline free layers (such as fcc(111) `NiFe` with grain diameter $D_g \approx 10\text{–}25\;\mathrm{nm}$, compared against pinning-free amorphous `CoFeSiB` [12]) are modeled by partitioning the ferromagnetic volume into deterministic 2D columnar or 3D Voronoi grains $k \in \{1, \dots, N_g\}$ with per-grain saturation magnetization $M_{s,k}$, uniaxial anisotropy $K_{u1,k}$, random grain easy axis $\hat{\mathbf{u}}_k$, and intergranular exchange stiffness $A_{\mathrm{ex,gb}}$ across grain boundaries:

```{math}
:label: eq-1010-voronoi-fields
M_{s,k} = \bar{M}_s\,(1 + \delta_M \xi_k),
\qquad
A_{\mathrm{ex,gb}} = \eta_{\mathrm{gb}}\,A_{\mathrm{ex}},
\qquad
\ell_{\mathrm{ex}} = \sqrt{\frac{2 A_{\mathrm{ex}}}{\mu_0 M_s^2}}.
```

For amorphous $\text{Co}_{67}\text{Fe}_4\text{Si}_{14.5}\text{B}_{14.5}$ ($M_s \approx 480\text{–}620\;\mathrm{kA\,m^{-1}}$, $A_{\mathrm{ex}} \approx 8\text{–}12\;\mathrm{pJ\,m^{-1}}$), $\ell_{\mathrm{ex}} \approx 6\text{–}9\;\mathrm{nm}$, requiring through-thickness cell size $\Delta z \lesssim \ell_{\mathrm{ex}}/2 \approx 3\;\mathrm{nm}$ across the $80\;\mathrm{nm}$ body.

### 2.5 Finite-Element Variational Weak Form for Magnetic Interfaces

In finite-element discretization, interfacial magnetic couplings enter strictly as zero-thickness interior/exterior surface functionals without dividing by an artificial thickness $t_1$:

```{math}
:label: eq-1010-fem-weak-iec
\int_{\Omega_1} \mu_0 M_{s,1}\,\mathbf{v}\cdot\mathbf{H}_{\mathrm{surf},1}\,dV = \iint_{\Gamma_{12}} \left[J_1 + 2 J_2\,(\mathbf{m}_1\cdot\mathbf{m}_2)\right]\mathbf{v}\cdot\mathbf{m}_2\,dS + \iint_{\Gamma_{\mathrm{AF/FM}}} \left[J_{\mathrm{eb}} + 2 K_{\mathrm{rot}}\,(\mathbf{m}_1\cdot\hat{\mathbf{u}}_{\mathrm{eb}})\right]\mathbf{v}\cdot\hat{\mathbf{u}}_{\mathrm{eb}}\,dS + \iint_{\Gamma_{\mathrm{MgO}}} 2\left(K_{s,0} + \xi_{\mathrm{VCMA}} E_{\mathrm{MgO}}\right)(\mathbf{m}_1\cdot\hat{\mathbf{n}})(\mathbf{v}\cdot\hat{\mathbf{n}})\,dS.
```

(symbols-and-si-units)=
## 3. Symbols and SI Units

| Symbol | Physical Meaning | SI Unit |
| :--- | :--- | :--- |
| $\mathbf{m}_1, \mathbf{m}_2$ | Unit magnetization vectors in coupled ferromagnetic layers $1$ and $2$ | $1$ |
| $\mathbf{m}$ | Local unit magnetization vector $\mathbf{M}/M_s$ | $1$ |
| $M_s, M_{s,1}, M_{s,2}$ | Saturation magnetization in local, layer-$1$, and layer-$2$ ferromagnetic domains | $\mathrm{A\,m^{-1}}$ |
| $\bar{M}_s, M_{s,k}$ | Mean and grain-$k$ saturation magnetization in a Voronoi polycrystalline domain | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | Vacuum magnetic permeability ($4\pi \times 10^{-7}$) | $\mathrm{H\,m^{-1}}$ |
| $\gamma_0$ | Reduced gyromagnetic ratio $\mu_0 \gamma_e$ | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $d, d_k, d_{k+1}$ | Measured spacer thickness and neighbouring calibration knots | $\mathrm{m}$ |
| $u$ | Upper-knot weight in linear interpolation | $1$ |
| $E_{\mathrm{IEC}}$ | Interlayer exchange coupling energy across spacer interface $\Gamma_{12}$ | $\mathrm{J}$ |
| $J_1$ | Bilinear interlayer exchange coupling constant ($J_1 < 0$ AFM, $J_1 > 0$ FM) | $\mathrm{J\,m^{-2}}$ |
| $J_2$ | Biquadratic interlayer exchange coupling constant ($J_2 < 0$ favors $90^\circ$) | $\mathrm{J\,m^{-2}}$ |
| $\Gamma_{12}$ | Oriented spacer interface separating ferromagnetic layers $1$ and $2$ | $\mathrm{m^2}$ |
| $dS, dV$ | Surface area and volume integration measures | $\mathrm{m^2}, \mathrm{m^3}$ |
| $t_1, t_2, t_F$ | Homogenized adjacent ferromagnetic layer or boundary-cell thicknesses | $\mathrm{m}$ |
| $\mathbf{H}_{\mathrm{IEC},1}, \mathbf{H}_{\mathrm{IEC},2}$ | Interlayer exchange effective magnetic fields on layers $1$ and $2$ | $\mathrm{A\,m^{-1}}$ |
| $E_{\mathrm{eb}}$ | Interfacial exchange-bias energy on $\Gamma_{\mathrm{AF/FM}}$ | $\mathrm{J}$ |
| $J_{\mathrm{eb}}$ | Interfacial unidirectional exchange-bias energy density ($J_{\mathrm{eb}} \ge 0$) | $\mathrm{J\,m^{-2}}$ |
| $K_{\mathrm{rot}}$ | Interfacial rotatable/uniaxial anisotropy energy density ($K_{\mathrm{rot}} \ge 0$) | $\mathrm{J\,m^{-2}}$ |
| $\hat{\mathbf{u}}_{\mathrm{eb}}$ | Unit exchange-bias pinning direction vector | $1$ |
| $\Gamma_{\mathrm{AF/FM}}$ | Antiferromagnet/ferromagnet pinning interface | $\mathrm{m^2}$ |
| $\mathbf{H}_{\mathrm{eb},1}$ | Exchange-bias effective magnetic field acting on pinned layer FM1 | $\mathrm{A\,m^{-1}}$ |
| $e_{\mathrm{Mauri}}$ | Mauri partial AF domain-wall areal energy density | $\mathrm{J\,m^{-2}}$ |
| $J_{\mathrm{int}}$ | Direct AF/FM interfacial exchange coupling in the Mauri model | $\mathrm{J\,m^{-2}}$ |
| $\sigma_{\mathrm{DW}}$ | Antiferromagnetic domain-wall areal energy density $2\sqrt{A_{\mathrm{AF}} K_{\mathrm{AF}}}$ | $\mathrm{J\,m^{-2}}$ |
| $\theta_1, \beta_{\mathrm{AF}}$ | In-plane azimuth angles of FM1 magnetization and interfacial AF Néel vector | $\mathrm{rad}$ |
| $B, B_{\mathrm{SF},\pm}$ | Easy-axis magnetic flux density $\mu_0 H$ and positive/negative SAF spin-flop fields | $\mathrm{T}$ |
| $B_{\mathrm{eb}}, B_{\mathrm{ex}}$ | Characteristic SAF exchange-bias field $J_{\mathrm{eb}}/m^{\mathrm{2D}}$ and RKKY field $|J_1|/m^{\mathrm{2D}}$ | $\mathrm{T}$ |
| $E_{\mathrm{iPMA+VCMA}}$ | Interfacial perpendicular magnetic anisotropy plus VCMA energy | $\mathrm{J}$ |
| $K_{s,0}$ | Zero-field interfacial perpendicular magnetic anisotropy density | $\mathrm{J\,m^{-2}}$ |
| $\xi_{\mathrm{VCMA}}$ | Linear voltage-controlled magnetic anisotropy coefficient | $\mathrm{J\,V^{-1}\,m^{-1}}$ |
| $E_{\mathrm{MgO}}$ | Normal electric field across the MgO tunnel barrier ($\Delta\Phi / t_{\mathrm{MgO}}$) | $\mathrm{V\,m^{-1}}$ |
| $\Delta\Phi$ | Local electrostatic potential jump across MgO ($\Phi^- - \Phi^+$ along $\hat{\mathbf{n}}$) | $\mathrm{V}$ |
| $t_{\mathrm{MgO}}$ | Nominal MgO tunnel barrier thickness for VCMA electric-field conversion | $\mathrm{m}$ |
| $\hat{\mathbf{n}}$ | Oriented unit interface normal ($\mathrm{RL} \to \mathrm{FL}$, $+\hat{\mathbf{z}}$ in `VPW34-TJ8562`) | $1$ |
| $\Gamma_{\mathrm{MgO}}$ | Oriented tunnel-barrier interface | $\mathrm{m^2}$ |
| $\mathbf{H}_{\mathrm{iPMA+VCMA}}$ | Homogenized interfacial PMA and VCMA effective magnetic field | $\mathrm{A\,m^{-1}}$ |
| $\delta_M$ | Relative standard deviation of per-grain saturation magnetization | $1$ |
| $\xi_k$ | Standard normal zero-mean unit-variance per-grain random variate | $1$ |
| $A_{\mathrm{ex}}, A_{\mathrm{ex,gb}}$ | Intragranular and intergranular exchange stiffness constants | $\mathrm{J\,m^{-1}}$ |
| $\eta_{\mathrm{gb}}$ | Dimensionless intergranular exchange stiffness multiplier ($\eta_{\mathrm{gb}} \in [0, 1]$) | $1$ |
| $\ell_{\mathrm{ex}}$ | Magnetostatic exchange length $\sqrt{2 A_{\mathrm{ex}}/(\mu_0 M_s^2)}$ | $\mathrm{m}$ |
| $\Omega_1$ | Ferromagnetic subdomain volume of layer $1$ | $\mathrm{m^3}$ |
| $\mathbf{v}$ | Vector finite-element test function in $[H^1(\Omega_1)]^3$ | $1$ |
| $\mathbf{H}_{\mathrm{surf},1}$ | Combined interfacial effective field on layer $1$ in the FEM weak form | $\mathrm{A\,m^{-1}}$ |

### Verified Room-Temperature Material Parameter Baseline for INL `VPW34-TJ8562`

| Stack Layer (`nm`) | $M_s$ ($\mathrm{kA\,m^{-1}}$) | $A_{\mathrm{ex}}$ ($\mathrm{pJ\,m^{-1}}$) | $\alpha$ ($1$) | Key Interface / Coupling Parameters | Primary Sources |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `6.0 IrMn` (AF) | $0$ | AF $5\text{–}10$ | — | $T_N \approx 230^\circ\mathrm{C}$; $K_{\mathrm{AF}} \approx 0.3\text{–}1.5\;\mathrm{MJ\,m^{-3}}$ | [3, 5, 9] |
| `2.0 CoFe30` (FM1) | $1200\text{–}1450$ | $18\text{–}28$ | $0.008\text{–}0.015$ | $J_{\mathrm{eb}} \approx 0.75\text{–}0.88\;\mathrm{mJ\,m^{-2}}$ (INL Fig. 1 inversion) | [5, 9, 10] |
| `0.825 Ru` (spacer) | $0$ | — | — | RKKY $J_1 \approx -0.33\text{ to }-0.9\;\mathrm{mJ\,m^{-2}}$, $J_2 \approx 0\text{ to }-0.2\;\mathrm{mJ\,m^{-2}}$ | [6–10] |
| `2.6 CoFe40B20` (FM2, RL) | $1000\text{–}1250$ | $13\text{–}20$ | $0.004\text{–}0.010$ | $K_{s,0}(\mathrm{MgO}) \approx 0.9\text{–}1.4\;\mathrm{mJ\,m^{-2}}$; $\xi_{\mathrm{VCMA}} \approx 30\text{–}100\;\mathrm{fJ\,V^{-1}\,m^{-1}}$ | [11, 14–18] |
| `2.0 CoFe40B20` (FM3, FL-bot) | $1000\text{–}1250$ | $13\text{–}20$ | $0.004\text{–}0.010$ | $K_{s,0}(\mathrm{MgO}) \approx 0.9\text{–}1.4\;\mathrm{mJ\,m^{-2}}$; coupled across `0.21 Ta` | [11, 14–18] |
| `0.21 Ta` (dusting spacer) | $0$ | — | — | FM interlayer exchange $J_1 = J_{\mathrm{FM}} \approx +0.5\text{ to }+3.0\;\mathrm{mJ\,m^{-2}}$ | [12, 13, 19, 20] |
| `80 CoFeSiB` (FM4, FL-body) | $480\text{–}620$ | $8\text{–}13$ | $0.005\text{–}0.015$ | Amorphous $\text{Co}_{67}\text{Fe}_4\text{Si}_{14.5}\text{B}_{14.5}$; $\ell_{\mathrm{ex}} \approx 6\text{–}9\;\mathrm{nm}$; negligible $K_u$ | [12, 13, 21–23] |
| `NiFe` (polycrystalline control) | $760\text{–}860$ | $10\text{–}13$ | $0.008\text{–}0.012$ | fcc(111) Voronoi grains $D_g \approx 10\text{–}25\;\mathrm{nm}$; strong core pinning | [12, 13] |

(assumptions-and-validity)=
## 4. Assumptions and Validity Domain

**Uniform thickness law (RKKY C).** For a fixed, planar Ru spacer the
interfacial energy of §2.1 is evaluated with two signed coefficients. The
validated distance $d$ between facing FM surfaces, in metres, selects a
segment of a single, ordered series. With $d_k\le d\le d_{k+1}$,

```{math}
:label: eq-1010-iec-table
u = \frac{d-d_k}{d_{k+1}-d_k},\qquad
J_b(d) = (1-u)J_{b,k}+uJ_{b,k+1},\qquad b\in\{1,2\}.
```

Each endpoint has units of $\mathrm{J\,m^{-2}}$. No extrapolation or
superposition with constant coefficients is allowed. Only roundoff near
a knot may be snapped to it. The physical spacer must pass the same
geometry and FEM certificate checks as B. The planner records the bracket,
weight, effective constants and SHA-256 of the inline series. Both solvers
receive the ordinary constant pair for this fixed geometry. The energy,
field and Hessian therefore use identical coefficients on CPU and GPU.

**Spatial Ru thickness (C03).** The reference conductor still fills the measured
gap and must satisfy the B checks. A static map describes local effective
thickness for IEC only, in metres in the global XY frame. It does not move
the mesh, the dipolar sources or a transport boundary. No derivative with
respect to a moving boundary is included. A separate height-resolved geometry
would be needed for such effects. A material name alone never selects a series.

Use `ru_thickness_map.v1` with strictly increasing `x_m`, `y_m` and row-major
`values_m[y][x]`. For `piecewise_constant`, coordinates are bin edges, with
right ownership at an internal edge and the last edge included. For
`bilinear`, coordinates are the sample nodes. Interpolate the thickness
first, then apply Eq. {eq}`eq-1010-iec-table` to each coefficient. The
calibration must cover every supplied thickness. The map must cover the
entire active interface. Neither spatial nor thickness extrapolation is valid.

```{math}
:label: eq-1010-iec-map
E = -\sum_{p,q} A_p w_q [J_1(d_{pq})c_{pq}+J_2(d_{pq})c_{pq}^2],\quad
c_{pq}=\mathbf m^-_{pq}\cdot\mathbf m^+_{pq}.
```

For a piecewise-constant map, FDM intersects the overlap rectangle with
each covered bin and averages $J_1$ and $J_2$ separately with weights
$A_{\mathrm{bin}\cap p}/A_p$. This integrates an off-centre jump exactly
for cellwise constant spins. Averaging thickness before lookup would
change the result across a table knot. For bilinear thickness FDM uses
the midpoint rule on each overlap rectangle.
FEM uses six points of the degree-four [Dunavant rule](https://doi.org/10.1002/nme.1620210612)
per certified triangle pair. At the same barycentric coordinates on each
trace, project the midpoint of the two corresponding points into XY.
This is symmetric under exchange of the traces and includes tapered
spacers. The map must contain the projected vertices of both faces.
Keep the certified mean of the two triangle areas as the integration area.
The local field uses the same weighted $J_1+2J_2 c$ at each point on both
traces. Linearization also retains the local $2J_2\,\delta c$ term.
Quadrature with a spatial coefficient is an approximation. Align steps with
the mesh and check convergence on refinement. A symmetric sign-changing
map can cancel the total energy and layer torque while local fields remain
nonzero. Substituting spatial means would lose this response.

An example of a specific room-temperature reference is the sputtered
Ni81Fe19(30 nm)/Ru/Ni81Fe19(30 nm) series in
[Belmeguenai et al., Phys. Rev. B 76, 104414 (2007), Eq. (1) and Fig. 1](https://doi.org/10.1103/PhysRevB.76.104414).
Its sign convention agrees with §2.1. Do not transfer a fitted series
between different stacks, temperatures or preparation conditions.


**Minimization and checks on the material model.** Include the surface
energy once in both endpoints of a direct minimizer step. Changes to the
interface invalidate a reused evaluation. Reject magnetization-dependent
nonconservative voltage or transport torques. For FEM PG-BB, CPU and CUDA
bound the angle of the *actual* descent direction $\mathbf p$ on free nodes.
With $s=\max_i|\mathbf p_i|/|\mathbf m_i|$,
$b=\max_i(0,-\mathbf m_i\cdot\mathbf p_i/|\mathbf m_i|^2)$ and
$u=\tan(0.25\,\mathrm{rad})$ rounded conservatively, require
$\alpha(s+ub)\le u$ before backtracking, also after preconditioning.

Vanishing torque alone does not establish a minimum. In a planar layer
model the interface contributes $J_1\cos\Delta+2J_2\cos(2\Delta)$ to
the curvature in relative angle $\Delta$. A common rotation leaves that
angle fixed and can expose a saddle at zero field. A projected transverse
response at one time step checks the local operator. A resonance spectrum
requires a dynamical or eigenmode calculation with the stated thickness
resolution and field model.

**Constant IEC and a physical nonmagnetic spacer (RKKY A/B).** Both modes use
the same signed areal constants and the energy and variational fields of §2.
Count each physical interface once. Positive J1 favours parallel alignment.
There is no inverse spacer-thickness factor in the IEC. Thickness is measured
between the facing physical boundaries along z, independently of cell centres.
In A, split coincident faces are allowed. In B, a named nonmagnetic conductor
with relative permeability one fills a positive gap. It has no magnetic mass,
bulk exchange, magnetization source or LLG degree of freedom. Shifted FDM
kernels include its exact separation. FEM uses a certified volume and separate
magnetic traces, with potential continuity across the internal boundaries.
The binding identifies the material, without predicting its exchange constants.
The [verification plan](../validation/Fullmag-RKKY.md) gives independent
energy, torque, saturation and separation controls. Its audit refers to the
pre-implementation revision. Passing a geometry check alone does not qualify
a native solver.

1. **Zero-thickness magnetic spacer approximation:** Sub-nanometer metallic spacers (`0.825 nm Ru`, `0.21 nm Ta`) and the `1.0 nm MgO` barrier are treated magnetically as zero-thickness surface couplings while their physical vertical offsets $\Delta z_{\mathrm{spacer}}$ are preserved **exactly** in magnetostatic (demagnetizing/stray-field) geometry. This eliminates $4760:1$ aspect-ratio cell explosion while retaining exact SAF dipolar stray fields onto the free layer.
2. **Continuous vs granular exchange bias:** Level EB-1 (`static_unidirectional`) is valid at room temperature well below the IrMn blocking distribution ($T \ll T_N \approx 230^\circ\mathrm{C}$) for DC hysteresis and GHz RF dynamics. Reversible loop training, annealing relaxation, or elevated-temperature degradation require Level EB-2 (`mauri_domain_wall`) or Level EB-3 (`granular_thermal_af`).
3. **Homogenized boundary-cell coupling vs volumetric thickness:** Equation `eq-1010-iec-field` applies **only** to the monolayer of finite-difference cells immediately adjoining $\Gamma_{12}$ (with $t_i = h_{z,i}^{\mathrm{face}}$, never the full $80\;\mathrm{nm}$ thickness of `CoFeSiB`!) and in FEM enters directly through the exact surface functional `eq-1010-fem-weak-iec`.
4. **3D resolution of thick composite free layers:** Because $L_{\mathrm{FL}} = 80\;\mathrm{nm} \gg \ell_{\mathrm{ex}} \approx 6\text{–}9\;\mathrm{nm}$, 2D single-cell-in-$z$ discretization (`two_d_stack`) is invalid for `VPW34-TJ8562` `CoFeSiB` (valid only for ultra-thin layers $t \lesssim \ell_{\mathrm{ex}}$, such as `2.0 nm CoFe30`, `2.6 nm CoFe40B20`, and `2.0 nm CoFe40B20`).
5. **Conservative energy accounting:** Bilinear/biquadratic IEC, static/Mauri exchange bias, and zero-bias iPMA are strictly variational energies included in `E_total` for relaxation minimizers (`projected_gradient_bb`, `lbfgs`). Voltage-dependent VCMA with fixed external $\Delta\Phi$ is variational at constant voltage; when $\Delta\Phi(\mathbf{m})$ depends on magnetization through tunnel resistance (`1020`), the VCMA contribution is tagged non-variational for conservative minimizers.

(python-api)=
## 5. Python Authoring API

All magnetic stack interfaces and granular fields register explicitly on a stage-first `fm.study(...)` object (never activated implicitly from object names or presentation types).

### Exhaustive Public Parameter Contract

| Public Parameter | Type | Default | SI Unit | Validation Domain and Errors | Physical Meaning | Backend Support | ProblemIR Mapping |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `study.couplings.interlayer_exchange.law` | `dict \| None` | `None` | $1$ | One Ru series in m and J/m2, excludes constant coefficients | Inline, fixed-geometry thickness law for both signed coefficients | implemented_partial FDM CPU/GPU and FEM CPU/GPU (FP64) | `couplings[].parameters.law` |
| `InterlayerExchangeCoupling.J1` | `float` | `required` | $\mathrm{J\,m^{-2}}$ | Finite float; `ValueError` if NaN/Inf | Bilinear interlayer exchange constant ($J_1 < 0$ AFM, $J_1 > 0$ FM) | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `couplings[].parameters.J1` |
| `InterlayerExchangeCoupling.J2` | `float \| None` | `None` | $\mathrm{J\,m^{-2}}$ | Finite float or `None` (normalized to `0.0`); `ValueError` if NaN/Inf | Biquadratic interlayer exchange constant ($J_2 < 0$ favors $90^\circ$) | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `couplings[].parameters.J2` |
| `InterlayerExchangeCoupling.surface_selector` | `str` | `"auto_facing"` | $1$ | Non-empty canonical selector (`top`, `bottom`, `auto_facing`, or `marker:<name>`); `ValueError` if empty/unknown | Selects paired planar or curved/conical interface surfaces across a spacer | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `couplings[].{source,target}.selector` |
| `ExchangeBiasInterface.J_eb` | `float` | `required` | $\mathrm{J\,m^{-2}}$ | Finite float $\ge 0$; `ValueError` if $< 0$ or non-finite | Interfacial unidirectional exchange-bias energy density | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64, EB-1) | `interactions[].exchange_bias.J_eb` |
| `ExchangeBiasInterface.K_rot` | `float` | `0.0` | $\mathrm{J\,m^{-2}}$ | Finite float $\ge 0$; `ValueError` if $< 0$ or non-finite | Interfacial rotatable/uniaxial anisotropy energy density | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64, EB-1) | `interactions[].exchange_bias.K_rot` |
| `ExchangeBiasInterface.direction` | `tuple[float, float, float]` | `required` | $1$ | Finite 3-vector with norm $> 10^{-12}$; normalized to unit vector | Unit exchange-bias pinning axis $\hat{\mathbf{u}}_{\mathrm{eb}}$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64, EB-1) | `interactions[].exchange_bias.direction` |
| `ExchangeBiasInterface.af_model` | `str` | `"static_unidirectional"` | $1$ | Enum in `{"static_unidirectional", "mauri_domain_wall", "granular_thermal_af"}`; `ValueError` otherwise | Selects exchange-bias fidelity tier (EB-1, EB-2, or EB-3) | implemented_partial M1/M2 (`static_unidirectional` FP64); Planned M3 (`mauri_domain_wall`, `granular_thermal_af`) | `interactions[].exchange_bias.af_model` |
| `InterfacialAnisotropy.K_s` | `float` | `required` | $\mathrm{J\,m^{-2}}$ | Finite float; `ValueError` if NaN/Inf | Zero-field interfacial perpendicular magnetic anisotropy density $K_{s,0}$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `interactions[].interfacial_anisotropy.K_s` |
| `InterfacialAnisotropy.vcma_xi` | `float` | `0.0` | $\mathrm{J\,V^{-1}\,m^{-1}}$ | Finite float; `ValueError` if NaN/Inf | Linear voltage-controlled magnetic anisotropy coefficient $\xi_{\mathrm{VCMA}}$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64, live & prescribed $\Delta\Phi$) | `interactions[].interfacial_anisotropy.vcma_xi` |
| `InterfacialAnisotropy.barrier_thickness` | `float \| None` | `None` | $\mathrm{m}$ | Strictly positive float required whenever `vcma_xi != 0`; `ValueError` if $\le 0$ | Nominal barrier thickness $t_{\mathrm{MgO}}$ converting $\Delta\Phi$ to $E_{\mathrm{MgO}}$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `interactions[].interfacial_anisotropy.barrier_thickness` |
| `InterfacialAnisotropy.normal` | `tuple[float, float, float]` | `(0.0, 0.0, 1.0)` | $1$ | Finite 3-vector with norm $> 10^{-12}$; normalized to unit vector | Oriented interface normal $\hat{\mathbf{n}}$ ($\mathrm{RL} \to \mathrm{FL}$) | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `interactions[].interfacial_anisotropy.normal` |
| `fm.fields.voronoi.grain_size` | `float` | `required` | $\mathrm{m}$ | Strictly positive finite float; `ValueError` if $\le 0$ | Mean Voronoi grain diameter $D_g$ | Planned M3 FDM/FEM CPU/GPU (`unsupported` today) | `material_parameter_fields[].voronoi.grain_size` |
| `fm.fields.voronoi.seed` | `int` | `required` | $1$ | Non-negative 64-bit integer; `TypeError`/`ValueError` otherwise | Deterministic RNG seed for reproducible grain tessellation | Planned M3 FDM/FEM CPU/GPU (`unsupported` today) | `material_parameter_fields[].voronoi.seed` |
| `fm.fields.voronoi.ms_std` | `float` | `0.0` | $1$ | Finite float $\in [0, 0.5]$; `ValueError` if out of bounds | Relative standard deviation $\delta_M$ of per-grain $M_s$ | Planned M3 FDM/FEM CPU/GPU (`unsupported` today) | `material_parameter_fields[].voronoi.ms_std` |
| `fm.fields.voronoi.ku1_mean` | `float` | `0.0` | $\mathrm{J\,m^{-3}}$ | Finite float; `ValueError` if NaN/Inf | Mean per-grain uniaxial anisotropy constant $\bar{K}_{u1}$ | Planned M3 FDM/FEM CPU/GPU (`unsupported` today) | `material_parameter_fields[].voronoi.ku1_mean` |
| `fm.fields.voronoi.ku1_std` | `float` | `0.0` | $\mathrm{J\,m^{-3}}$ | Finite float $\ge 0$; `ValueError` if $< 0$ | Standard deviation $\sigma_{K_{u1}}$ of per-grain $K_{u1}$ | Planned M3 FDM/FEM CPU/GPU (`unsupported` today) | `material_parameter_fields[].voronoi.ku1_std` |
| `fm.fields.voronoi.axis_distribution` | `str` | `"uniform_3d"` | $1$ | Enum in `{"uniform_3d", "uniform_in_plane", "cone_around_axis"}`; `ValueError` otherwise | Statistical distribution of random per-grain easy axes $\hat{\mathbf{u}}_k$ | Planned M3 FDM/FEM CPU/GPU (`unsupported` today) | `material_parameter_fields[].voronoi.axis_distribution` |
| `fm.fields.voronoi.gb_exchange_scale` | `float` | `1.0` | $1$ | Finite float $\in [0.0, 1.0]$; `ValueError` if out of bounds | Intergranular exchange stiffness multiplier $\eta_{\mathrm{gb}}$ across grain walls | Planned M3 FDM/FEM CPU/GPU (`unsupported` today) | `material_parameter_fields[].voronoi.gb_exchange_scale` |

### Canonical Stage-First Authoring Example (`VPW34-TJ8562` Multilayer Magnetic Stack)

> **Execution status note:** The `# %%` script below defines the **target normative authoring contract** for Milestones 1–3 (`semantic_only` at HEAD `29fbab9b9b`; executing before Milestones 1–3 fails closed in `fullmag-plan` with typed unsupported-capability diagnostics).

```python
# %%
"""Target-contract multilayer magnetic stack for INL VPW34-TJ8562 (d = 400 nm).

Status: planned_contract / semantic_only until Milestones 1-3 land.
"""

from pathlib import Path
import fullmag as fm

# %%
study = fm.study("inl_vpw34_tj8562_d400_multilayer_stack")
study.engine("fem")
study.device("auto", precision="double")
study.mode("strict")
study.interactive(False)

study.universe(
    mode="manual",
    size=(900e-9, 900e-9, 400e-9),
    center=(0.0, 0.0, 45e-9),
    padding=(0.0, 0.0, 0.0),
)

# %%
# Tapered circular pillar layers (TEM Fig. 15a conical frustum radii)
# Stack z coordinates (nm): CoFe30 [0, 2.0], Ru [2.0, 2.825], CoFeB_RL [2.825, 5.425],
# MgO [5.425, 6.425], CoFeB_FL [6.425, 8.425], Ta [8.425, 8.635], CoFeSiB [8.635, 88.635].
saf_pl = study.geometry(
    fm.Cone(
        radius_bottom=205e-9,
        radius_top=204.7e-9,
        height=2.0e-9,
        axis=(0.0, 0.0, 1.0),
        name="saf_pinned_cofe30",
    ).translate((0.0, 0.0, 1.0e-9)),
    name="saf_pinned_cofe30",
)
saf_pl.Ms = 1.25e6
saf_pl.Aex = 2.2e-11
saf_pl.alpha = 0.01
saf_pl.m = fm.init.UniformMagnetization((0.0, 1.0, 0.0))

saf_rl = study.geometry(
    fm.Cone(
        radius_bottom=204.5e-9,
        radius_top=204.1e-9,
        height=2.6e-9,
        axis=(0.0, 0.0, 1.0),
        name="saf_ref_cofeb",
    ).translate((0.0, 0.0, 4.125e-9)),
    name="saf_ref_cofeb",
)
saf_rl.Ms = 1.10e6
saf_rl.Aex = 1.6e-11
saf_rl.alpha = 0.008
saf_rl.m = fm.init.UniformMagnetization((0.0, -1.0, 0.0))

fl_cofeb = study.geometry(
    fm.Cone(
        radius_bottom=203.9e-9,
        radius_top=203.6e-9,
        height=2.0e-9,
        axis=(0.0, 0.0, 1.0),
        name="fl_interface_cofeb",
    ).translate((0.0, 0.0, 7.425e-9)),
    name="fl_interface_cofeb",
)
fl_cofeb.Ms = 1.10e6
fl_cofeb.Aex = 1.6e-11
fl_cofeb.alpha = 0.007
fl_cofeb.m = fm.init.texture.vortex(circulation=1, core_polarity=1, core_radius=12e-9, plane="xy")

fl_cofesib = study.geometry(
    fm.Cone(
        radius_bottom=203.5e-9,
        radius_top=191.5e-9,
        height=80.0e-9,
        axis=(0.0, 0.0, 1.0),
        name="fl_body_cofesib",
    ).translate((0.0, 0.0, 48.635e-9)),
    name="fl_body_cofesib",
)
fl_cofesib.Ms = 5.4e5
fl_cofesib.Aex = 1.0e-11
fl_cofesib.alpha = 0.008
fl_cofesib.m = fm.init.texture.vortex(circulation=1, core_polarity=1, core_radius=12e-9, plane="xy")

# Optional polycrystalline NiFe control pinning field (disabled for amorphous CoFeSiB):
nife_grain_field = fm.fields.voronoi(
    grain_size=15e-9,
    seed=20261128,
    ms_std=0.03,
    ku1_mean=1.5e3,
    ku1_std=0.5e3,
    axis_distribution="uniform_in_plane",
    gb_exchange_scale=0.85,
)

# %%
# Explicit magnetic interface couplings (never inferred from object names)
study.couplings.interlayer_exchange(
    saf_pl,
    saf_rl,
    J1=-0.65e-3,
    J2=-0.05e-3,
    surface_selector="auto_facing",
    coupling_id="saf_ru_0p825nm_rkky",
)
study.couplings.interlayer_exchange(
    fl_cofeb,
    fl_cofesib,
    J1=1.5e-3,
    J2=0.0,
    surface_selector="auto_facing",
    coupling_id="fl_ta_0p21nm_fm",
)
study.add(
    fm.ExchangeBiasInterface(
        target=saf_pl,
        surface_selector="bottom",
        J_eb=0.81e-3,
        K_rot=0.05e-3,
        direction=(0.0, 1.0, 0.0),
        af_model="static_unidirectional",
    )
)
study.add(
    fm.InterfacialAnisotropy(
        target=fl_cofeb,
        surface_selector="bottom",
        K_s=1.1e-3,
        vcma_xi=50e-15,
        barrier_thickness=1.0e-9,
        normal=(0.0, 0.0, 1.0),
    )
)

# %%
study.demag(realization="poisson_robin")
study.stages.add_relax(
    stage_id="relax_vortex_ground_state",
    algorithm="projected_gradient_bb",
    max_steps=50_000,
    tolT=1.0e-7,
).autosave(
    fm.StageAutosave(
        table=fm.TableAutosave(
            every_steps=25,
            quantities=["step", "mx", "my", "mz", "e_ex", "e_demag", "e_total", "max_torque_T"],
        ),
        fields=[],
    )
)
study.stages.add_save_state(
    artifact_name=str(Path("vpw34_d400_vortex_eq.zarr")),
    format="zarr",
    dataset="m",
)
```

(problem-ir)=
## 6. Canonical ProblemIR Representation

Lowering the magnetic stack above emits additive versioned `ProblemIR` blocks preserving `requested_intent` separately from `resolved_execution` and full provenance:

```json
{
  "mtj_schema_version": "1.0.0",
  "requested_intent": {
    "engine": "fem",
    "device": "auto",
    "precision": "double",
    "mode": "strict"
  },
  "couplings": [
    {
      "coupling_id": "saf_ru_0p825nm_rkky",
      "schema_version": "mtj_interlayer_exchange.v1",
      "kind": "interlayer_exchange",
      "formula_version": "interlayer_exchange_bilinear_biquadratic.fullmag.v1",
      "source": {"kind": "surface", "object": "saf_pinned_cofe30", "selector": "auto_facing"},
      "target": {"kind": "surface", "object": "saf_ref_cofeb", "selector": "auto_facing"},
      "enabled": true,
      "capability_policy": "require_runtime",
      "parameters": {"kind": "interlayer_exchange", "J1": -0.00065, "J2": -0.00005}
    },
    {
      "coupling_id": "fl_ta_0p21nm_fm",
      "schema_version": "mtj_interlayer_exchange.v1",
      "kind": "interlayer_exchange",
      "formula_version": "interlayer_exchange_bilinear_biquadratic.fullmag.v1",
      "source": {"kind": "surface", "object": "fl_interface_cofeb", "selector": "auto_facing"},
      "target": {"kind": "surface", "object": "fl_body_cofesib", "selector": "auto_facing"},
      "enabled": true,
      "capability_policy": "require_runtime",
      "parameters": {"kind": "interlayer_exchange", "J1": 0.0015, "J2": 0.0}
    }
  ],
  "interactions": [
    {
      "kind": "exchange_bias_interface",
      "schema_version": "mtj_exchange_bias.v1",
      "formula_version": "exchange_bias_unidirectional.fullmag.v1",
      "target": {"kind": "surface", "object": "saf_pinned_cofe30", "selector": "bottom"},
      "exchange_bias": {
        "J_eb": 0.00081,
        "K_rot": 0.00005,
        "direction_authored": [0.0, 1.0, 0.0],
        "direction": [0.0, 1.0, 0.0],
        "af_model": "static_unidirectional"
      }
    },
    {
      "kind": "interfacial_anisotropy",
      "schema_version": "mtj_interfacial_anisotropy.v1",
      "formula_version": "interfacial_pma_vcma.fullmag.v1",
      "target": {"kind": "surface", "object": "fl_interface_cofeb", "selector": "bottom"},
      "interfacial_anisotropy": {
        "K_s": 0.0011,
        "vcma_xi": 5e-14,
        "barrier_thickness": 1e-9,
        "normal": [0.0, 0.0, 1.0]
      }
    }
  ],
  "provenance": {
    "resolved_execution": {
      "status": "rejected_semantic_only",
      "reason": "interlayer_exchange, exchange_bias_interface, and interfacial_anisotropy await Milestone 1/2 backend admission"
    }
  }
}
```

### Normalization Rules
- Omitted `J2` normalizes explicitly to `0.0` in `ProblemIR` (never dropped silently when comparing signatures).
- `direction` and `normal` retain normalized unit vectors (preserving authored unit vectors bit-for-bit if $|\mathbf{v}| = 1 \pm 10^{-15}$).
- `fm.fields.voronoi(...)` records the exact deterministic `seed`, schema version (`voronoi_granular_field.v1`), and resolved per-grain summary statistics in provenance so CPU and GPU lanes reconstruct identical grain tessellations.

(round-trip-and-failure-semantics)=
## 7. Round-Trip and Failure Semantics

An unversioned active `rkky` remains unsupported. Explicit
`study.couplings.rkky(..., execution="iec_v1")` requests the bilinear IEC
operator with zero J2. The canonical parameter block retains
`binding.version = constant_iec.v1` and `binding.requested_kind = rkky`.
For B, supply `spacer` (the stable conductor object ID), `spacer_material`
(material identity) and optionally `spacer_thickness_m` (nominal SI thickness)
to the versioned call or to `interlayer_exchange`. The binding's `spacer`
stores `object_id`, `material` and optional `thickness_m`. Geometry is owned by
`physics_objects[].geometry_id`. Resolve the lower and upper magnets by
position and check matching extent, positive thickness, unobstructed coverage
and the v3 certificate for FEM. Reject ambiguous identities, incompatible
selectors and duplicate pairs. Neither omission of the binding nor loading
an older model opts into B. No transport source is implied.

- **Requested intent vs resolved execution:** Every authored `engine`, `device` (including `"auto"`), `mode`, `af_model`, and `capability_policy` is stored verbatim under `requested_intent`; planner lowering writes the concrete backend lane, mesh certificate version (`mixed_certificate_v3` or `fdm_multilayer_v2`), and formula/operator versions into `resolved_execution`. `"auto"` never vanishes from provenance, and forced GPU requests never fall back silently to CPU.
- **Validation errors (fail-closed at Python construction and IR validation):**
  - Non-finite `J1`, `J2`, `J_eb`, `K_rot`, `K_s`, `vcma_xi`, `ku1_mean`; negative `J_eb`, `K_rot`, `ms_std`, `ku1_std`, or non-positive `grain_size` / `barrier_thickness`.
  - `vcma_xi != 0.0` without a strictly positive `barrier_thickness` or without an attached `TunnelBarrierInterface` / electric-field source.
  - Zero-norm `direction` or `normal` ($\|\mathbf{v}\| \le 10^{-12}$); `gb_exchange_scale` outside $[0, 1]$; `ms_std` outside $[0, 0.5]$.
  - Self-coupling (`source == target` on the same surface), non-magnetic endpoint in `interlayer_exchange`, or ambiguous `surface_selector` matching zero or multiple disjoint faces.
- **Unsupported combinations (fail-closed in `fullmag-plan`):**
  - Legacy active `Rkky` is blocked. A constant `InterlayerExchange` is supported on eligible multilayer FDM and FEM plans. In addition to coupled 3D demagnetization, FP64 PG-BB admits a single IEC pair on identical open FDM grids without demagnetization. All existing masks, precision, material and conservative-torque constraints still apply.
  - Even after Milestone 1/2 land, `two_d_stack` ($n_z = 1$) on a layer with $L > 4\,\ell_{\mathrm{ex}}$ emits a strict-mode error unless overridden in `extended` mode; `af_model="granular_thermal_af"` without `ThermalNoise` ($T > 0$) fails closed; forced `device="gpu"` rejects any lane lacking device-resident CUDA kernels (`no hybrid_cpu_poisson`, zero CPU fallback).
- **Script round-trip:** Every `SceneDocument` / `ProblemIR` containing these objects exports back to canonical `fm.study(...)` Python syntax preserving object IDs, coupling IDs, parameter values, and stage ordering.

(discrete-realization)=
## 8. Discrete Realization Across All Four Lanes

(mtj-1010-swept-frustum-mesh-contract)=
### 8.1 Milestone 1: Variable-$dz$ Multilayer FDM (`FDM CPU` and `FDM GPU`)
- **Geometry & Demag (`0421` extension):** Each magnetic sublayer $l \in \{\mathrm{FM1}, \mathrm{FM2}, \mathrm{FM3}, \mathrm{FM4}\}$ occupies its own structured native grid $(N_x, N_y, N_{z,l})$ with independent vertical cell thickness $h_{z,l}$ (`2.0 nm` for FM1/FM3, `2.6 nm` for FM2, `2.5–3.2 nm` across $N_{z,4} = 25\text{–}32$ cells for `80 nm CoFeSiB`) and exact physical $z$-offsets across the unmeshed spacers (`0.825 nm Ru`, `1.0 nm MgO`, `0.21 nm Ta`). Shifted Newell 2D/3D FFT convolution kernels (`compute_shifted_kernel_pair` on CPU; `multilayer_convolution.cu` on CUDA) compute exact all-to-all stray fields with zero aspect-ratio penalty. Sub-cell lateral area fractions (`0550` extension) capture tapered conical sidewall narrowing $R(z)$ across $z$-slices.
- **Interfacial magnetic operators:** Evaluated as direct $O(N_x N_y)$ face-pair loops on the adjacent $z$-boundary slices of layers $l$ and $l+1$ using `eq-1010-iec-field` with $t_i = h_{z,i}^{\mathrm{face}}$. On `FDM GPU`, dedicated CUDA kernels evaluate interlayer exchange, exchange bias, and interfacial PMA+VCMA fully device-resident inside the multilayer RHS without host-device transfers.
- **Granular Voronoi fields:** Generated deterministically from `seed` on the layer cell centers (and face-pair neighbor mask for `gb_exchange_scale` $\eta_{\mathrm{gb}}$), stored as per-cell material arrays (`Ms`, `Ku1`, `u_ani`, face `Aex`) on both CPU and GPU.

### 8.2 Milestone 2: Swept-Prism Conical FEM (`FEM CPU` and `FEM GPU`)
- **Swept conical frustum meshing (`mixed_certificate_v3`):** `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py::classify_sweepability` and `_gmsh_swept.py::attach_mixed_p1_certificate_v3` sweep stacked coaxial `Cylinder` and tapered frustum `Cone` layers into conforming `prism6` stacks with explicit zero-thickness tagged interior faces (`Gamma_Ru`, `Gamma_MgO`, `Gamma_Ta`, `Gamma_IrMn`) and sharp elementwise material discontinuities (`Ms`, `Aex`, `alpha`) across layer boundaries, transitioning through `pyramid5` elements to outer tetrahedral airbox (`0106`), plus `scalar_potential_tie_pairs` for split-interface airbox Poisson demagnetization (`M2.2d-2` CPU and `M2.2e` GPU).
- **Interface assembly (`eq-1010-fem-weak-iec`):** Assembled exclusively as surface quadrature over tagged 2D triangular interface faces paired across the zero-thickness marker with DG0 $M_s$-weighted nodal volume $W_i$ (no $1/t_i$ heuristic). On `FEM CPU`, operators live in `backends/fem/cpu/mfem/interactions/{interlayer_exchange,exchange_bias,interfacial_anisotropy}.cpp`; on `FEM GPU` (`M2.1`/`M2.2e`), persistent CUDA kernels in `backends/fem/gpu/cuda/interactions/mtj/{interlayer_exchange_kernels,exchange_bias_kernels,interfacial_anisotropy_kernels}.cu` evaluate nodal field contributions, energies, and live device `BarrierVoltageView` VCMA shifts completely device-resident with zero warm-step host transfers and zero silent CPU fallback.
- **Stiff time integration & `Full2x2` eigenmodes compatibility:** FEM surface-coupling terms integrate with both RK4/RK45 time integrators and `Full2x2` linearized eigenmode pencils (`0600`) across CPU (`SLEPc`) and GPU (`cuDSS`) paths (`mtj_m2_1_b3_fem_eigen`). Implicit BDF/SDIRK preconditioning [24] and Voronoi/EB-2/EB-3 extensions remain deferred to Milestone 3.

(implementation-mapping)=
## 9. Implementation Mapping (Backend Golden Masterplan Compliance)

All implementations strictly obey `docs/architecture/backend-golden-masterplan.md`: **no physics logic or flat subsystem fields may be added to `backends/fem/include/context.hpp::Context` or `backends/fem/src/mfem_bridge.cpp`** (only typed opaque `*RuntimeState` handles owned by dedicated interaction modules).

| Subsystem | FDM CPU (Reference + Native) | FDM GPU (CUDA Native) | FEM CPU (MFEM Native) | FEM GPU (CUDA Native) |
| :--- | :--- | :--- | :--- | :--- |
| **Multilayer grid / mesh** | `crates/fullmag-engine/src/multilayer.rs`, `crates/fullmag-fdm-demag/src/shifted_kernel.rs` | `backends/fdm/gpu/cuda/demag/multilayer_convolution.cu` | `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py`, `backends/fem/cpu/mfem/mesh/` | `backends/fem/gpu/cuda/mesh/` (`mixed_certificate_v3`) |
| **Interlayer exchange ($J_1, J_2$)** | `backends/fdm/cpu/interactions/interlayer_exchange/` | `backends/fdm/gpu/cuda/interactions/interlayer_exchange.cu` | `backends/fem/cpu/mfem/interactions/interlayer_exchange.cpp` | `backends/fem/gpu/cuda/interactions/interlayer_exchange_kernels.cu` |
| **Exchange bias (`IrMn`)** | `backends/fdm/cpu/interactions/exchange_bias/` | `backends/fdm/gpu/cuda/interactions/exchange_bias.cu` | `backends/fem/cpu/mfem/interactions/exchange_bias.cpp` | `backends/fem/gpu/cuda/interactions/exchange_bias_kernels.cu` |
| **Interfacial PMA + VCMA** | `backends/fdm/cpu/interactions/interfacial_anisotropy/` | `backends/fdm/gpu/cuda/interactions/interfacial_anisotropy.cu` | `backends/fem/cpu/mfem/interactions/interfacial_anisotropy.cpp` | `backends/fem/gpu/cuda/interactions/interfacial_anisotropy_kernels.cu` |
| **Voronoi granular fields** | `packages/fullmag-py/src/fullmag/fields.py`, `backends/fdm/cpu/materials/` | `backends/fdm/gpu/cuda/materials/` | `backends/fem/cpu/mfem/materials/` | `backends/fem/gpu/cuda/materials/` |
| **Planner / IR gates** | `crates/fullmag-ir/src/model.rs`, `crates/fullmag-plan/src/{validate.rs, fdm.rs, fem.rs, material.rs}` | Same (forced GPU fail-closed) | Same | Same (forced GPU fail-closed) |

(validation)=
## 10. Validation and Qualification Gates

1. **Analytical SAF Spin-Flop Oracle (`eq-1010-saf-spinflop`):** Macrospin and 3D thin-film `IrMn / 2.0 CoFe30 / 0.825 Ru / 2.6 CoFe40B20` easy-axis and hard-axis $M(H)$ sweeps must reproduce $B_{\mathrm{SF},+}$ and $B_{\mathrm{SF},-}$ to $< 1\%$ relative error against the analytical Hessian determinant and match INL `VPW34` Fig. 1 ($+100\text{–}150\;\mathrm{mT}$, $-450\;\mathrm{mT}$, $\pm 800\;\mathrm{mT}$ hard axis).
2. **Bilinear + Biquadratic Energy & Variational Consistency:** Finite-difference gradient check $|\mathbf{H}_{\mathrm{IEC},i} + \frac{1}{\mu_0 M_{s,i} V_i}\frac{\partial E_{\mathrm{IEC}}}{\partial \mathbf{m}_i}| < 10^{-11}$ (FP64) across arbitrary non-collinear angles $\theta \in [0, \pi]$ for both $J_1 < 0, J_2 < 0$ and $J_1 > 0, J_2 = 0$; strict monotonic energy descent under `projected_gradient_bb`.
3. **Composite FL Locking & 3D Curling Convergence:** Mesh refinement in $z$ ($\Delta z \in \{5, 2.5, 1.25\}\;\mathrm{nm}$) of `2.0 CoFe40B20 / 0.21 Ta / 80 CoFeSiB` circular disks ($d = 200\text{–}1000\;\mathrm{nm}$) verifying gyrotropic frequency convergence to $< 1\%$ and FDM $\leftrightarrow$ FEM continuum parity within $< 2\%$ (see `1050` Benchmarks B1, B2, B3).
4. **VCMA Shift Verification:** Linear shift of effective perpendicular anisotropy field $\Delta H_{k,\mathrm{eff}} = 2 \xi_{\mathrm{VCMA}} \Delta\Phi / (\mu_0 M_s t_F t_{\mathrm{MgO}})$ verified to $< 10^{-10}$ relative error against analytical Stoner–Wohlfarth switching / FMR frequency shift.
5. **Voronoi Determinism & Pinning Energy Landscape:** Identical `seed` produces bit-reproducible per-grain fields on CPU and GPU; core-local energy $E_{\mathrm{core}}(\mathbf{X})$ reproduces rugged pinning pockets ($\Delta E \sim 0.05\text{–}0.10\times 10^{-18}\;\mathrm{J}$) for polycrystalline `NiFe` vs smooth parabolic confinement for amorphous `CoFeSiB` (`1050` Benchmark B5).

(limitations)=
## 11. Limitations

- **Atomic-scale AF dynamics omitted in Tier 1:** Level EB-1 treats `6 nm IrMn` as a static interfacial boundary condition; spin-flop of the AF sublattice itself, exchange-bias training over repeated cycles, and thermal unblocking near $T_N \approx 230^\circ\mathrm{C}$ require Level EB-2/EB-3 (Milestone 3) or atomistic spin dynamics.
- **Orange-peel (Néel) correlated roughness:** Correlated interface waviness across `Ru` or `MgO` is approximated via an effective ferromagnetic offset in $J_1$ (and $J_2$) rather than explicitly resolving sub-nanometer geometric ripples in the mesh.
- **Milestone 3 granular & AF extensions still pending:** Level EB-2 (`mauri_domain_wall`), Level EB-3 (`granular_thermal_af`), `fm.fields.voronoi` / `Sampled` spatial `Ku1`/`AnisotropyAxis`, FP32 MTJ execution, and managed release qualification receipts remain fail-closed (`unvalidated`, `validated_workloads: []`) pending Milestone 3. Current evidence comprises M1.1 FDM CPU/GPU and M2.1/M2.2e FEM CPU/GPU development-container parity and contract tests rather than a formal managed release receipt.

(scientific-bibliography)=
## 12. Scientific Bibliography

1. W. H. Meiklejohn and C. P. Bean, *"New Magnetic Anisotropy"*, *Phys. Rev.* **102**, 1413 (1956). DOI: [`10.1103/PhysRev.102.1413`](https://doi.org/10.1103/PhysRev.102.1413)
2. W. H. Meiklejohn and C. P. Bean, *"New Magnetic Anisotropy"*, *Phys. Rev.* **105**, 904 (1957). DOI: [`10.1103/PhysRev.105.904`](https://doi.org/10.1103/PhysRev.105.904)
3. J. Nogués and I. K. Schuller, *"Exchange bias"*, *J. Magn. Magn. Mater.* **192**, 203–232 (1999). DOI: [`10.1016/S0304-8853(98)00266-2`](https://doi.org/10.1016/S0304-8853(98)00266-2)
4. D. Mauri, H. C. Siegmann, P. S. Bagus, and E. Kay, *"Simple model for thin ferromagnetic films exchange coupled to an antiferromagnetic substrate"*, *J. Appl. Phys.* **62**, 3047 (1987). DOI: [`10.1063/1.339208`](https://doi.org/10.1063/1.339208)
5. K. O'Grady, L. E. Fernandez-Outon, and G. Vallejo-Fernandez, *"A new paradigm for exchange bias in polycrystalline thin films"*, *J. Magn. Magn. Mater.* **322**, 883–899 (2010). DOI: [`10.1016/j.jmmm.2009.12.011`](https://doi.org/10.1016/j.jmmm.2009.12.011)
6. S. S. P. Parkin, N. More, and K. P. Roche, *"Oscillations in exchange coupling and magnetoresistance in metallic superlattice structures: Co/Ru, Co/Cr, and Fe/Cr"*, *Phys. Rev. Lett.* **64**, 2304 (1990). DOI: [`10.1103/PhysRevLett.64.2304`](https://doi.org/10.1103/PhysRevLett.64.2304)
7. S. S. P. Parkin, *"Systematic variation of the strength and oscillation period of indirect magnetic exchange coupling through the 3d, 4d, and 5d transition metals"*, *Phys. Rev. Lett.* **67**, 3598 (1991). DOI: [`10.1103/PhysRevLett.67.3598`](https://doi.org/10.1103/PhysRevLett.67.3598)
8. M. D. Stiles, *"Interlayer exchange coupling"*, *J. Magn. Magn. Mater.* **200**, 322–337 (1999). DOI: [`10.1016/S0304-8853(99)00337-8`](https://doi.org/10.1016/S0304-8853(99)00337-8)
9. E. Albisetti et al., *"Temperature Dependence of the Magnetic Properties of IrMn/CoFeB/Ru/CoFeB Exchange Biased Synthetic Antiferromagnets"*, *Materials* **13**(2), 387 (2020). DOI: [`10.3390/ma13020387`](https://doi.org/10.3390/ma13020387)
10. N. Wiese, T. Dimopoulos, M. Rührig, J. Wecker, H. Brückl, and G. Reiss, *"Antiferromagnetically coupled CoFeB/Ru/CoFeB trilayers"*, *Appl. Phys. Lett.* **85**, 2020–2022 (2004). DOI: [`10.1063/1.1792375`](https://doi.org/10.1063/1.1792375)
11. S. Ikeda, K. Miura, H. Yamamoto, K. Mizunuma, H. D. Gan, M. Endo, S. Kanai, J. Hayakawa, F. Matsukura, and H. Ohno, *"A perpendicular-anisotropy CoFeB–MgO magnetic tunnel junction"*, *Nature Materials* **9**, 721–724 (2010). DOI: [`10.1038/nmat2804`](https://doi.org/10.1038/nmat2804)
12. A. S. Jenkins, L. Martins, L. C. Benetti, A. Schulman, P. Anacleto, M. S. Claro, I. Caha, F. L. Deepak, E. Paz, and R. Ferreira, *"The impact of local pinning sites in magnetic tunnel junctions with non-homogeneous free layers"*, *Commun. Mater.* **5** (2024; arXiv:2304.08228). DOI: [`10.1038/s43246-023-00423-x`](https://doi.org/10.1038/s43246-023-00423-x)
13. T. S. Parvini, E. Paz, T. Böhnert, A. Schulman, L. Benetti, F. Oberbauer, J. Walowski, et al., *"Enhancing spin-transfer torque in magnetic tunnel junction devices: Exploring the influence of capping layer materials and thickness on device characteristics"*, *J. Appl. Phys.* (2023; arXiv:2303.12450). DOI: [`10.1063/5.0151480`](https://doi.org/10.1063/5.0151480)
14. T. Maruyama et al., *"Large voltage-induced magnetic anisotropy change in a few atomic layers of iron"*, *Nature Nanotechnology* **4**, 158–161 (2009). DOI: [`10.1038/nnano.2008.406`](https://doi.org/10.1038/nnano.2008.406)
15. M. Endo, S. Kanai, S. Ikeda, F. Matsukura, and H. Ohno, *"Electric-field effects on thickness dependent magnetic anisotropy of sputtered MgO/Co40Fe40B20/Ta structures"*, *Appl. Phys. Lett.* **96**, 212503 (2010). DOI: [`10.1063/1.3429592`](https://doi.org/10.1063/1.3429592)
16. T. Nozaki et al., *"Recent Progress in the Voltage-Controlled Magnetic Anisotropy Effect and the Challenges Faced in Developing Voltage-Torque MRAM"*, *Micromachines* **10**(5), 327 (2019). DOI: [`10.3390/mi10050327`](https://doi.org/10.3390/mi10050327)
17. C. Bilzer, T. Devolder, J.-V. Kim, G. Counil, C. Chappert, S. Cardoso, and P. P. Freitas, *"Study of the dynamic magnetic properties of soft CoFeB films"*, *J. Appl. Phys.* **100**, 053903 (2006). DOI: [`10.1063/1.2337165`](https://doi.org/10.1063/1.2337165)
18. T. Devolder, J.-V. Kim, L. Nistor, R. Sousa, B. Rodmacq, and B. Diény, *"Exchange stiffness in ultrathin perpendicularly magnetized CoFeB layers determined using the spectroscopy of electrically excited spin waves"*, *J. Appl. Phys.* **120**, 183902 (2016). DOI: [`10.1063/1.4967826`](https://doi.org/10.1063/1.4967826)
19. H. Sato, M. Yamanouchi, S. Ikeda, S. Fukami, F. Matsukura, and H. Ohno, *"Perpendicular-anisotropy CoFeB–MgO magnetic tunnel junctions with a MgO/CoFeB/Ta/CoFeB/MgO recording structure"*, *Appl. Phys. Lett.* **101**, 022414 (2012). DOI: [`10.1063/1.4736727`](https://doi.org/10.1063/1.4736727)
20. M. Cecot, Ł. Karwacki, W. Skowroński, J. Kanak, J. Wrona, A. Żywczak, L. Yao, S. van Dijken, J. Barnaś, and T. Stobiecki, *"Influence of intermixing at the Ta/CoFeB interface on spin Hall angle in Ta/CoFeB/MgO heterostructures"*, *Sci. Rep.* **7**, 968 (2017). DOI: [`10.1038/s41598-017-00994-z`](https://doi.org/10.1038/s41598-017-00994-z)
21. D. Kato, M. Oogane, K. Fujiwara, Y. Ando, et al., *"Fabrication of magnetic tunnel junctions with amorphous CoFeSiB ferromagnetic electrode for magnetic field sensor devices"*, *Appl. Phys. Express* **6**, 103004 (2013). DOI: [`10.7567/APEX.6.103004`](https://doi.org/10.7567/APEX.6.103004)
22. M. Coïsson, G. Barrera, F. Celegato, E. Enrico, A. Manzin, E. S. Olivetti, P. Tiberto, and F. Vinai, *"Local field loop measurements by magnetic force microscopy"*, *J. Phys. D: Appl. Phys.* **47**, 325003 (2014). DOI: [`10.1088/0022-3727/47/32/325003`](https://doi.org/10.1088/0022-3727/47/32/325003)
23. X. Lin, J. Li, and M. Tang, *"Magnetoinductance Effect in $\text{Co}_{67}\text{Fe}_4\text{Si}_{14.5}\text{B}_{14.5}$ Amorphous Ribbons Annealed With Different Orientation Magnetic Fields"*, *IEEE Trans. Magn.* **51**, 1–4 (2015). DOI: [`10.1109/TMAG.2015.2392080`](https://doi.org/10.1109/TMAG.2015.2392080)
24. S. Fu, R. Chang, I. Volvach, M. Kuteifan, M. Menarini, and V. Lomakin, *"Block Inverse Preconditioner for Implicit Time Integration in Finite Element Micromagnetic Solvers"*, *IEEE Trans. Magn.* **55**(12), 1–11 (2019). DOI: [`10.1109/TMAG.2019.2910496`](https://doi.org/10.1109/TMAG.2019.2910496)

(source-code-index)=
## 13. Source-Code Index

| Source ID | Repository-Relative Path | Symbol / Anchor | Responsibility | Lane Scope | Evidence Status |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `py-coupling-registry` | `packages/fullmag-py/src/fullmag/model/couplings.py` | `class CouplingRegistry` | Public registry exposing `rkky` and `interlayer_exchange` constructors | All 4 lanes (authoring) | `implemented_authoring_only` |
| `py-interlayer-exchange` | `packages/fullmag-py/src/fullmag/model/couplings.py` | `interlayer_exchange` | Python constructor for bilinear `J1` and biquadratic `J2` interlayer exchange | All 4 lanes (authoring) | `implemented_authoring_only` |
| `ir-coupling-kind` | `crates/fullmag-ir/src/model.rs` | `CouplingKindIR` | `ProblemIR` enum holding `Exchange`, `Rkky`, and `InterlayerExchange` | All 4 lanes (IR) | `implemented_ir_only` |
| `ir-material-field` | `crates/fullmag-ir/src/model.rs` | `MaterialParameterFieldIR` | `ProblemIR` enum for spatial material parameter fields (`Sampled` currently blocked) | All 4 lanes (IR) | `implemented_ir_only` |
| `iec-binding-v1` | `crates/fullmag-ir/src/model.rs` | `IecBindingIR` | Validate the alias and conductor identity | FDM and FEM, CPU and GPU | `implemented_ir_only` |
| `iec-spatial` | `crates/fullmag-ir/src/iec_map.rs` | `IecThicknessMapIR` | Validate the map and sample local Ru thickness in global XY | FDM and FEM, CPU and GPU | `implemented_partial` |
| `iec-sampling` | `crates/fullmag-plan/src/iec_spatial.rs` | `resolve_spatial` | Evaluate the table at overlap centres or six facet quadrature points | FDM and FEM, CPU and GPU | `implemented_partial` |
| `iec-table` | `crates/fullmag-ir/src/iec_table.rs` | `IecTableIR` | Validate a series, resolve the two coefficients and bound their signs | FDM and FEM, CPU and GPU | `implemented_partial` |
| `iec-table-test` | `crates/fullmag-plan/src/mtj/rkky_tests.rs` | `c01_table_knots_uncertainty_and_domain` | Verify piecewise-linear interpolation and bounds | All 4 lanes (planner) | `contract_test` |
| `iec-spacer-volume` | `crates/fullmag-plan/src/iec_spacer.rs` | `resolve` | Bind the physical gap, footprint and certified FEM volume | FDM and FEM, CPU and GPU | `implemented_partial` |
| `iec-ab-runtime` | `crates/fullmag-runner/tests/rkky_ab/qualify.rs` | `suite` | Numerical checks of energy, derivative and gap invariance | FDM and FEM, CPU and GPU | `contract_test` |
| `iec-ab-public` | `packages/fullmag-py/tests/test_rkky_ab.py` | `test_rkky_roundtrip` | Script and scene round-trip | FDM and FEM, CPU and GPU | `contract_test` |
| `plan-coupling-gate` | `crates/fullmag-plan/src/validate.rs` | `region_coupling_is_executable_for_backend` | Block legacy Rkky and validate executable InterlayerExchange | All 4 lanes (planner) | `verified_fail_closed` |
| `plan-fdm-multilayer` | `crates/fullmag-plan/src/fdm.rs` | `plan_fdm_multilayer` | Multilayer FDM operator admission and unsupported combinations | FDM CPU/GPU (planner) | `verified_fail_closed` |
| `fdm-shifted-kernel` | `crates/fullmag-fdm-demag/src/shifted_kernel.rs` | `compute_shifted_kernel_pair` | Exact shifted Newell demag kernel for variable-$dz$ stacked magnetic layers | FDM CPU/GPU (demag) | `implemented_partial` |
| `py-cone-geometry` | `packages/fullmag-py/src/fullmag/model/geometry.py` | `class Cone` | Tapered conical frustum geometry primitive for ion-milled MTJ pillars | All 4 lanes (geometry) | `implemented_partial` |
| `fem-swept-classifier` | `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py` | `classify_sweepability` | Thin-film swept-prism classifier to be extended to tapered `Cone` stacks | FEM CPU/GPU (meshing) | `implemented_partial` |
| `fem-cpu-iec` | `backends/fem/cpu/mfem/interactions/interlayer_exchange.cpp` | `assemble_interlayer_exchange` | FEM CPU zero-thickness bilinear + biquadratic IEC surface assembly | FEM CPU (M2.1) | `contract_test` |
| `fem-gpu-iec` | `backends/fem/gpu/cuda/interactions/mtj/interlayer_exchange_kernels.hpp` | `gpu_mtj_compute_fields` | Native CUDA FP64 device-resident MTJ interface field evaluation (`J1`/`J2`, EB, iPMA+VCMA) | FEM GPU (M2.1/M2.2e) | `contract_test` |
| `fem-gpu-eb` | `backends/fem/gpu/cuda/interactions/mtj/exchange_bias_kernels.hpp` | `fullmag_cuda_mtj_eb_field_kernel_launch` | Native CUDA kernel launching interfacial exchange bias (`J_eb`, `K_rot`) | FEM GPU (M2.1) | `contract_test` |
| `fem-gpu-ipma` | `backends/fem/gpu/cuda/interactions/mtj/interfacial_anisotropy_kernels.hpp` | `fullmag_cuda_mtj_ipma_field_kernel_launch` | Native CUDA kernel launching interfacial PMA + device VCMA modulation | FEM GPU (M2.1/M2.2e) | `contract_test` |
| `test-fem-b1-gpu-parity` | `crates/fullmag-runner/tests/mtj_m2_1_b1_fem_saf.rs` | `cuda_fem_b1_saf_rk4_and_pgbb_match_cpu_within_1e_8_with_zero_warm_transfers` | M2.1 FEM CPU vs CUDA RTX 3080 B1 SAF spin-flop RK4 + PG-BB parity gate | FEM CPU/GPU | `contract_test` |
| `contract-iec` | `docs/physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md` | `DOC-ANCHOR:mtj-1010-interlayer-exchange-contract` | Normative bilinear + biquadratic interlayer exchange runtime contract | All 4 lanes | `planned_contract` |
| `contract-eb` | `docs/physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md` | `DOC-ANCHOR:mtj-1010-exchange-bias-contract` | Normative IrMn exchange-bias (EB-1/2/3) and SAF spin-flop contract | All 4 lanes | `planned_contract` |
| `contract-ipma-vcma` | `docs/physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md` | `DOC-ANCHOR:mtj-1010-interfacial-pma-vcma-contract` | Normative interfacial PMA and linear VCMA surface operator contract | All 4 lanes | `planned_contract` |
| `contract-voronoi` | `docs/physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md` | `DOC-ANCHOR:mtj-1010-voronoi-granular-contract` | Normative deterministic Voronoi polycrystalline pinning field contract | All 4 lanes | `planned_contract` |
| `contract-swept-mesh` | `docs/physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md` | `DOC-ANCHOR:mtj-1010-swept-frustum-mesh-contract` | Normative `mixed_certificate_v3` swept conical `prism6` and variable-$dz$ FDM contract | All 4 lanes | `planned_contract` |
