# INL Braga `VPW34-TJ8562` Vortex-MTJ End-to-End Scientific Qualification & Validation Suite

- **Status:** Draft — implementation-blocking scientific qualification benchmark suite (`implemented_partial`)
- **Owners:** Fullmag physics, numerical validation, and runtime qualification maintainers
- **Last updated:** 2026-12-06
- **Repository baseline audited:** `4423b38da24fb82982872c8296a461b4cf1e8485` (initial audit baseline `29fbab9b9ba422b4ca0da9083d4e4777a5674021`)
- **Governing physics contracts:** `docs/physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md`, `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md`, `docs/physics/1030-mtj-lumped-external-circuit-bias-tee-and-rectenna-coupling.md`, `docs/physics/1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md`, `docs/physics/0960-spin-torque-sign-units-and-prescribed-sot.md`, `docs/physics/0970-spin-hall-drift-diffusion-transport.md`, `docs/physics/0980-dynamic-current-and-oersted-coupling.md`, `docs/physics/0406-thermal-noise.md`
- **Governing ADRs & runtime specs:** `docs/adr/0088-mtj-tunnel-barrier-and-multilayer-interface-architecture.md`, `docs/adr/0089-mtj-external-circuit-and-electrical-observables-contract.md`, `docs/specs/mtj-dynamics-runtime-contract-v1.md`, `docs/specs/capability-matrix-v0.md`, `docs/architecture/backend-golden-masterplan.md`
- **Experimental anchor:** International Iberian Nanotechnology Laboratory (INL Braga, Alex Jenkins group) delivered vortex-MTJ wafer `VPW34-TJ8562`: `[5 Ta / 50 CuN]x2 / 5 Ta / 5 Ru / 6 IrMn / 2.0 CoFe30 / 0.825 Ru / 2.6 CoFe40B20 / MgO [8 Ohm·um^2] / 2.0 CoFe40B20 / 0.21 Ta / 80 CoFeSiB / 10 Ta / 7 Ru` (thicknesses in $\mathrm{nm}$), circular/tapered nanopillars $d \in \{100, 200, 250, 300, 350, 400, 600, 800, 1000\}\;\mathrm{nm}$, and `4T`, `2T + FL`, and `series_rectenna` topologies with a $600\;\mathrm{nm}$ elevated `15 TiWN / 300 AlSiCu / 30 TiWN` field line.

(problem-statement)=
## 1. Problem Statement

Unit tests of isolated micromagnetic operators (single-layer exchange, open-boundary demagnetization, or prescribed uniform spin-transfer torque) cannot qualify a full multilayer Magnetic Tunnel Junction (MTJ) dynamics solver. In real microwave spintronic devices such as the INL Braga vortex-MTJ wafer `VPW34-TJ8562`, six coupled physical regimes act simultaneously across four orders of magnitude in vertical-to-lateral aspect ratio ($0.21\;\mathrm{nm}$ Ta spacer vs $1000\;\mathrm{nm}$ pillar diameter) and two orders of magnitude in frequency ($200\;\mathrm{MHz}$ gyrotropic motion to $9\;\mathrm{GHz}$ spin-wave harmonics):

1. **B1 — SAF VSM Asymmetric Spin-Flop (`IrMn / 2.0 CoFe30 / 0.825 Ru / 2.6 CoFe40B20`, INL Fig. 1):** Validates interfacial exchange bias $J_{\mathrm{eb}}$ and antiferromagnetic bilinear/biquadratic RKKY ($J_1 < 0, J_2 \le 0$) reproducing asymmetric easy-axis spin-flop fields ($+100\text{–}150\;\mathrm{mT}$ vs $-450\;\mathrm{mT}$), hard-axis saturation ($\pm 800\;\mathrm{mT}$), dynamic reference-layer tilting, and uncompensated dipolar stray field onto the free layer.
2. **B2 — Vortex Transfer Curves $R(H_y)$, Expulsion Hysteresis & Diameter Scaling ($d = 100\text{–}1000\;\mathrm{nm}$, INL Figs. 18c, 39, 41):** Validates composite `2.0 CoFe40B20 / 0.21 Ta / 80 CoFeSiB` ferromagnetic interlayer coupling ($J_1 > 0$), cosine tunnel conductance $g(\theta, 0)$ (never linear $R(\theta)$), 3D lateral vortex current crowding ($\Lambda_{\mathrm{crowd}} \approx 0.81$ at $d = 1000\;\mathrm{nm}$), tapered conical sidewall etch narrowing $\Delta d_{\mathrm{etch}}$, and `four_terminal` vs `two_terminal_with_field_line` series resistance $R_s$ separation.
3. **B3 — Gyrotropic ($200\text{–}750\;\mathrm{MHz}$) & Multi-GHz Azimuthal, Hybrid, and Edge Eigenmodes (INL Figs. 23–25, 40–41):** Validates 3D finite-aspect-ratio magnetostatics across $\beta = L/R \in [0.16, 1.60]$ (where the thin-disk Thiele formula fails by $>3\times$ at $d = 200\;\mathrm{nm}$), pixelwise 2D spatial FFT amplitude and phase maps separating CCW ($+2\pi$) vs CW ($-2\pi$) azimuthal modes ($5.5, 6.3, 9.0\;\mathrm{GHz}$), hybrid standing harmonics ($5.3\text{–}8.3\;\mathrm{GHz}$), and $180^\circ$ out-of-phase edge modes ($4.95\;\mathrm{GHz}$), plus cross-verification against FEM `Full2x2` linearized eigenmodes.
4. **B4 — Non-Volatile 4-State $(C, P)$ Control, 3-Step Chirality Protocol & OFT/STT Spin-Diode Symmetry Breaking (INL Figs. 26–29):** Validates sign consistency between Fullmag `0960` (`slonczewski.fullmag.v2`) and INL Fig. 27 ($+I_{\mathrm{DC}} > 0$ = electrons FL $\to$ RL $\iff J_n > 0$ along $+\hat{\mathbf{z}}$ $\iff$ AP-favoring DL-STT and CW-from-bottom Oersted chirality $C = +1$), multi-source pillar + elevated field-line superposition, and exact parity cancellation $\Delta V_{\mathrm{chir}}(0) = 0$ rising monotonically to $>2\;\mathrm{mV}$ at $H_y = 39\;\mathrm{Oe}$ ($3.9\;\mathrm{mT}$).
5. **B5 — Granular Voronoi Pinning Staircases, Core-Local Energy $E_{\mathrm{core}}$ ($r_{\mathrm{ap}} = 16\;\mathrm{nm}$), and Threshold RF Power $P_{\mathrm{rf}}^t$ (`NiFe` vs `CoFeSiB`, INL Figs. 30–35):** Validates polycrystalline Voronoi grain disorder (`Ms`, `Ku1`, random easy axes, inter-grain `Aex`), moving-aperture core-local energy pockets ($\Delta E_{\mathrm{pin}} \sim 0.05\text{–}0.10\times 10^{-18}\;\mathrm{J}$) hidden beneath smooth global confinement ($\sim 10^{-18}\;\mathrm{J}$), sub-threshold Pinned Mode ($0.5\text{–}2.2\;\mathrm{GHz}$) to super-threshold Gyrotropic Mode transition, and the $\sim 10^3\times$ threshold power reduction as amorphous `CoFeSiB` thickness scales from $6\;\mathrm{nm}$ to $80\;\mathrm{nm}$ ($\le 100\;\mathrm{nW}$).
6. **B6 — Bias-Dependent $R(I)$ Roll-Off, Dielectric Breakdown Watch & Series Rectenna Spin-Diode Sensitivity (INL Figs. 20, 40):** Validates Brinkman–Dynes–Rowell (BDR) chord conductance $g_{\mathrm{chord,BDR}}(V)$ ($1/32, 3/128$ coefficients, never differential $1/16, 9/128$), fail-closed dielectric breakdown abort at $\eta_{\mathrm{bd}} = \max|\Delta\Phi|/V_{\mathrm{bd}} \ge 1$, and stage-coupled native `series_rectenna` DAE ($I_{\mathrm{FL}} = I_{\mathrm{MTJ}}$) anti-Lorentzian rectification at $P_{\mathrm{rf}} = -20\;\mathrm{dBm}$ ($10\;\mu\mathrm{W}$).

This page is the single canonical scientific qualification suite linking `docs/physics/1010`–`1040`, `docs/adr/0088`–`0089`, and `docs/specs/mtj-dynamics-runtime-contract-v1.md` to quantitative pass/fail acceptance gates across all four Fullmag execution lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`) over Milestones 1, 2, and 3.

### Current Four-Lane Qualification Status Summary

| Solver Family | Device | Current Status | Evidence-Based Qualification State (`4423b38da2` + M3.3) |
| :--- | :--- | :--- | :--- |
| **FDM** | **CPU** | `implemented_partial` | Milestone 1/3.1/3.2/3.3 reference FP64 variable-$dz$ multilayer B1–B4, B6, Tier-2 Valet–Fert, `Voronoi` granular disorder, `Sampled` spatial fields, moving-aperture $E_{\mathrm{core}}$ ($T=0$ & $T=300\;\mathrm{K}$), and Boltzmann equipartition FDT fixed-step Heun thermal sLLG verified in development tests; Control Room API v2 wiring (M3.4) and formal managed release qualification receipts await release qualification (`validation_state = "unvalidated"`). |
| **FDM** | **GPU** | `implemented_partial` | Milestone 1/3.1/3.2/3.3 CUDA FP64 B1–B4, B6, Tier-2 cuDSS, `Voronoi`/`Sampled` spatial fields, variable-$dz$ multilayer Philox fixed-step Heun thermal sLLG (`T=300\;\mathrm{K}$ Boltzmann FDT & B5 Voronoi vortex), and moving-aperture $E_{\mathrm{core}}$ verified on RTX 3080 with zero warm-step H2D/D2H transfers and zero CPU fallback; FP32/adaptive thermal fail closed and Control Room wiring / formal managed release qualification receipts await M3.4 / release qualification. |
| **FEM** | **CPU** | `implemented_partial` | Milestone 2/3.1/3.2/3.3 swept-prism (`mixed_certificate_v3`, frustum `Cone`), broken-$H^1$ Robin (`Formulation 2A`) + `VolumetricEffectiveSigma` (`Formulation 2B`), Tier-2 Valet–Fert, `SolvedAntennaDrive` (`0950`), `Voronoi`/`Sampled` spatial fields, moving-aperture $E_{\mathrm{core}}$, B1–B4, B5 ($T=0$ & $T=300\;\mathrm{K}$), Boltzmann FDT, and 2-layer Prism6 thermal MTJ contracts verified in development tests; formal managed release qualification receipts remain pending (`unvalidated`). |
| **FEM** | **GPU** | `implemented_partial` | Milestone 2.2e/3.1/3.2/3.3 native CUDA FP64 (`backends/fem/gpu/cuda/transport/`, cuDSS Hermitian/general eigenmodes, `Formulation 2B`, `SolvedAntennaDrive`, `Voronoi`/`Sampled` spatial fields, dynamic fixed-step Heun `CAP-THERM-GPU-001` thermal sLLG across Tet4 & `mixed_certificate_v3` Prism6 MTJ stacks with variational DG0 $W_i$, and moving-aperture $E_{\mathrm{core}}$) verified against FEM CPU and FDM CUDA on RTX 3080 with zero silent CPU fallback across B1–B6; GPU adaptive/`FP32` thermal fail closed, and Control Room API v2 wiring / formal managed release receipts remain pending. |

(governing-equations)=
## 2. Governing Qualification Equations and Analytical Oracles

All benchmark observables strictly enforce the frozen Fullmag SI conventions (`llg_conventions.md`, `0960` `slonczewski.fullmag.v2`, `0970`, `0980`, `0406`, `0104`, and `1010`–`1040`): stack normal $\hat{\mathbf{n}}_{\mathrm{stack}} = +\hat{\mathbf{z}}$ pointing **reference layer (RL, bottom) $\to$ free layer (FL, top)**, signed conventional current $J_n = \mathbf{J}_c \cdot \hat{\mathbf{n}}_{\mathrm{stack}}$, $+I_{\mathrm{DC}} > 0 \iff$ electrons $\mathrm{FL} \to \mathrm{RL} \iff C = +1$ (CCW from $+z$ = CW from bottom), $J_1 < 0$ AFM, $J_1 > 0$ FM, $J_2 < 0$ favoring $90^\circ$, and single Gilbert conversion applied once.

(mtj-1050-b1-saf-spinflop)=
### 2.1 Benchmark B1: Asymmetric Exchange-Biased SAF Spin-Flop Inversion

For the thin-film SAF (`2.0 nm CoFe30 / 0.825 nm Ru / 2.6 nm CoFe40B20`) pinned by `6.0 nm IrMn` in the compensated leading-order limit ($M_{s,1} t_1 \approx M_{s,2} t_2 \equiv m^{\mathrm{2D}}$, $K_{u,i} \to 0$, $J_2 = 0$), the easy-axis spin-flop stability roots $B_{\mathrm{SF},\pm}$ and exact parameter inversion for $B_{\mathrm{eb}}$ and $B_{\mathrm{ex}}$ (plus hard-axis saturation $B_{\mathrm{sat}}^{\mathrm{HA}}$) satisfy:

```{math}
:label: eq-1050-saf-spinflop-inversion
B^2 + B_{\mathrm{eb}}\,B - B_{\mathrm{eb}}\,B_{\mathrm{ex}} = 0,
\qquad
B_{\mathrm{SF},\pm} = \frac{-B_{\mathrm{eb}} \pm \sqrt{B_{\mathrm{eb}}^2 + 4 B_{\mathrm{eb}} B_{\mathrm{ex}}}}{2},
\qquad
B_{\mathrm{eb}} = -(B_{\mathrm{SF},+} + B_{\mathrm{SF},-}),
\qquad
B_{\mathrm{ex}} = \frac{|B_{\mathrm{SF},+} B_{\mathrm{SF},-}|}{B_{\mathrm{eb}}},
\qquad
B_{\mathrm{sat}}^{\mathrm{HA}} \approx 2 B_{\mathrm{ex}} + B_{\mathrm{eb}}.
```

Substituting INL Fig. 1's experimental markers ($B_{\mathrm{SF},+} \in [+100, +150]\;\mathrm{mT}$, midpoint $+125\;\mathrm{mT}$; $B_{\mathrm{SF},-} \approx -450\;\mathrm{mT}$; $B_{\mathrm{sat}}^{\mathrm{HA}} \approx \pm 800\;\mathrm{mT}$) pins $B_{\mathrm{eb}} \approx 300\text{–}350\;\mathrm{mT}$ ($J_{\mathrm{eb}} = B_{\mathrm{eb}} M_{s,1} t_1 \approx 0.75\text{–}0.88\;\mathrm{mJ\,m^{-2}}$) and $B_{\mathrm{ex}} \approx 130\text{–}225\;\mathrm{mT}$ ($J_1 \approx -0.33\text{ to }-0.90\;\mathrm{mJ\,m^{-2}}$ with moment mismatch and hard-axis refinement).

(mtj-1050-b2-rh-transfer-curves)=
### 2.2 Benchmark B2: Linear Vortex Transfer Curve $R(H_y)$ and 2T Diameter Resistance Scaling

Under an in-plane magnetic field $H_y$ parallel to the SAF easy axis $\hat{\mathbf{y}}$, the equilibrium vortex core displaces transversely along $x$ while two-terminal device resistance across $d \in [100, 1000]\;\mathrm{nm}$ includes series contact resistance $R_s$ and ion-mill etch sidewall narrowing $\Delta d_{\mathrm{etch}}$:

```{math}
:label: eq-1050-rh-transfer-scaling
X_{\mathrm{eq}}(H_y) = -C\,\frac{\pi R L \xi_v M_s}{\kappa_{\mathrm{ms}}}\,\mu_0 H_y,
\qquad
\langle m_y \rangle = -C\,\xi_v\,\frac{X_{\mathrm{eq}}}{R},
\qquad
R_{\mathrm{2T}}(d) = R_s + \frac{4\,(RA)_{\mathrm{eff}}}{\pi\,(d - \Delta d_{\mathrm{etch}})^2}.
```

Because local MgO conductance $g(\theta, 0) = g_{\perp,0}(1 + P_t^2 \cos\theta)$ (`1020` `eq-1020-zero-bias-conductance`) is linear in $\cos\theta$ rather than resistance $r(\theta)$, evaluating $R(H_y)$ from the 3D broken-$H^1$ (`fem_charge_tunnel_broken_h1_robin.v1`) or variable-$dz$ multilayer FVM (`fdm_charge_multilayer_fv_tunnel.v1`) charge solve is mandatory to avoid $>25\%$ systematic distortion at $\mathrm{TMR}_0 \approx 160\text{–}210\%$.

(mtj-1050-b3-gyrotropic-ghz-eigenmodes)=
### 2.3 Benchmark B3: Gyrotropic Finite-Aspect-Ratio Scaling and 2D Spatial FFT Eigenmode Identification

For a vortex disk of radius $R = d/2$, free-layer thickness $L$, and aspect ratio $\beta = L/R$, the gyrovector magnitude $|G|$, thin-disk stiffness $\kappa_{\mathrm{ms}}^{\mathrm{thin}}$ (Dussaux et al. [3]), exact finite-$\beta$ gyrotropic frequency $f_0(\beta)$ (Guslienko et al. [2]), and pixelwise 2D spatial FFT mode amplitude/phase maps (`1040` `eq-1040-spatial-fft`) are:

```{math}
:label: eq-1050-thiele-finite-beta
G = \frac{2\pi p L M_s}{\gamma_e},
\qquad
\kappa_{\mathrm{ms}}^{\mathrm{thin}} = \frac{10}{9}\mu_0 M_s^2 \frac{L^2}{R},
\qquad
f_0(\beta) = \frac{1}{2\pi}\frac{\kappa_{\mathrm{ms}}(\beta)}{|G|},
\qquad
\beta = \frac{L}{R},
\qquad
A_\alpha(x_i, y_j, f_k) = \left|\tilde{m}_\alpha(x_i, y_j, f_k)\right|,
\qquad
\phi_\alpha(x_i, y_j, f_k) = \arg\tilde{m}_\alpha(x_i, y_j, f_k).
```

For `VPW34-TJ8562` ($L = 80\;\mathrm{nm}$), $\beta$ spans $0.16$ ($d = 1000\;\mathrm{nm}$) to $0.80$ ($d = 200\;\mathrm{nm}$, and $1.60$ at $d = 100\;\mathrm{nm}$): $f_0^{\mathrm{thin}}$ predicts $2.49\;\mathrm{GHz}$ at $d = 200\;\mathrm{nm}$ ($M_s = 500\;\mathrm{kA\,m^{-1}}$) versus INL's measured $730\;\mathrm{MHz}$, making full 3D micromagnetic magnetostatics essential.

(mtj-1050-b4-chirality-oft-stt-symmetry)=
### 2.4 Benchmark B4: Oersted Chirality Nucleation and OFT/STT Spin-Diode Parity Separation

During the 3-step chirality write protocol (INL Fig. 27), a positive conventional DC current $+I_{\mathrm{DC}}$ ($J_z > 0$ along $+\hat{\mathbf{z}}$) generates a circular Oersted field $\mathbf{H}_{\mathrm{oe}}$ aligned with $+\hat{\boldsymbol{\phi}}$ (CCW viewed from $+z$, CW viewed from bottom, nucleating $C = +1$). Under subsequent RF excitation, STT rectification is even in $C$ while Oersted-field-torque (OFT) rectification is odd in $C$ (`1040` `eq-1040-chirality-symmetry`), isolating pure OFT via the chirality difference:

```{math}
:label: eq-1050-chirality-oft-parity
\mathbf{H}_{\mathrm{oe}}(r) = \frac{J_z r}{2}\,\hat{\boldsymbol{\phi}},
\qquad
V_{\mathrm{rec}}(C, H_y) = V_{\mathrm{STT}}(H_y) + C\,V_{\mathrm{OFT}}(H_y),
\qquad
\Delta V_{\mathrm{chir}}(H_y) = V_{\mathrm{rec}}(+1, H_y) - V_{\mathrm{rec}}(-1, H_y) = 2\,V_{\mathrm{OFT}}(H_y).
```

(mtj-1050-b5-granular-pinning-threshold)=
### 2.5 Benchmark B5: Moving-Aperture Core-Local Energy and Sub-Threshold vs Super-Threshold Modes

Integrating the total micromagnetic energy density $e_{\mathrm{total}}(\mathbf{r})$ within a moving cylindrical aperture of radius $r_{\mathrm{ap}} = 16\;\mathrm{nm}$ (distinct from the fitted vortex core profile radius $r_{\mathrm{core}}$ in the 5-field `VortexCoreState` tuple `(x_m, y_m, P, C, core_radius_m)`) around the tracked core $\mathbf{X}_c$ exposes local granular pinning pockets of effective stiffness $\kappa_{\mathrm{pin}} \gg \kappa_{\mathrm{ms}}$ that shift the sub-threshold Pinned Mode frequency $f_{\mathrm{PM}}$ well above the global Gyrotropic Mode $f_{\mathrm{GM}}$ (Jenkins et al. 2024 [6], INL Figs. 30–35):

```{math}
:label: eq-1050-core-local-pinning
E_{\mathrm{core}}(\mathbf{X}_c) = \int_{|\mathbf{r}_\perp - \mathbf{X}_c| \le r_{\mathrm{ap}}} e_{\mathrm{total}}(\mathbf{r})\,\mathrm{d}V,
\qquad
f_{\mathrm{PM}} = \frac{1}{2\pi}\frac{\kappa_{\mathrm{ms}} + \kappa_{\mathrm{pin}}}{|G|},
\qquad
f_{\mathrm{GM}} = \frac{1}{2\pi}\frac{\kappa_{\mathrm{ms}}}{|G|}.
```

(mtj-1050-b6-iv-breakdown-rectenna)=
### 2.6 Benchmark B6: Nonlinear BDR Chord Conductance, Breakdown Guard, and Rectenna Sensitivity

Finite-bias $I(V)$ qualification and passive zero-DC-bias series-rectenna spin-diode qualification (`1020`, `1030`, `1040`, `mtj-dynamics-runtime-contract-v1.md`) are distinct operating cases. The RF-to-DC efficiency applies only to the latter without an applied DC bias or source, as defined in `1040`; biased rectification must be compared with a matched RF-off state and account separately for DC-source work and RF input at the declared system boundary. Together, these qualifications couple the authored BDR chord-conductance polynomial $g_{\mathrm{chord,BDR}}(V) = g(0)(1 + c_1 V + c_2 V^2)$ (where signed $c_1 \equiv -\frac{A_0 \Delta\phi_B e}{32\bar{\phi}_B^{3/2}}$ and $c_2 \equiv \frac{3 A_0^2 e^2}{128\bar{\phi}_B}$ map directly to `bdr_c1_*` and `bdr_c2_*`, carrying the exact $1/32$ and $3/128$ chord coefficients rather than differential $1/16$ and $9/128$), the dielectric breakdown stress ratio $\eta_{\mathrm{bd}}(t)$, the $50\;\Omega$ Thévenin peak RF source amplitude $V_{\mathrm{Th,peak}}$, zero-bias spin-diode sensitivity $\mathcal{S}$, and passive zero-DC-bias RF-to-DC power conversion efficiency $\eta_{\mathrm{RF\to DC}}$:

```{math}
:label: eq-1050-bias-rectenna-sensitivity
g_{\mathrm{chord,BDR}}(V) = g(0)\left(1 + c_1 V + c_2 V^2\right),
\qquad
\eta_{\mathrm{bd}}(t) = \frac{1}{V_{\mathrm{bd}}}\max_{\mathbf{r}_s \in \Gamma_{\mathrm{MgO}}} |\Delta\Phi(\mathbf{r}_s, t)|,
\qquad
V_{\mathrm{Th,peak}} = \sqrt{8 Z_0 P_{\mathrm{inc}}},
\qquad
\mathcal{S} = \frac{|V_{\mathrm{rec}}|}{P_{\mathrm{inc}}},
\qquad
\eta_{\mathrm{RF\to DC}} = \frac{P_{\mathrm{DC,load}}}{P_{\mathrm{inc}}}.
```

(mtj-1050-four-lane-parity-contract)=
### 2.7 Four-Lane Cross-Backend Parity and Continuum Convergence Metrics

For any scalar qualification observable $Q$ (spin-flop field, resistance plateau, eigenmode frequency, rectified voltage, or core-local barrier depth), CPU-versus-GPU determinism parity $\delta_{\mathrm{CG}}$ and FDM-versus-FEM continuum convergence parity $\delta_{\mathrm{CF}}$ are evaluated with a fixed non-zero noise floor $Q_{\mathrm{floor}} > 0$:

```{math}
:label: eq-1050-lane-parity-metrics
\delta_{\mathrm{CG}}(Q) = \frac{|Q_{\mathrm{GPU}} - Q_{\mathrm{CPU}}|}{\max(|Q_{\mathrm{CPU}}|, Q_{\mathrm{floor}})},
\qquad
\delta_{\mathrm{CF}}(Q) = \frac{|Q_{\mathrm{FEM}} - Q_{\mathrm{FDM}}|}{\max(|Q_{\mathrm{FEM}}|, Q_{\mathrm{floor}})}.
```

(symbols-and-si-units)=
## 3. Symbols and SI Units

| Symbol | Physical Meaning | SI Unit |
| :--- | :--- | :--- |
| $B$ | Applied easy-axis magnetic flux density $\mu_0 H$ | $\mathrm{T}$ |
| $B_{\mathrm{eb}}$ | Characteristic SAF exchange-bias flux density $J_{\mathrm{eb}}/m^{\mathrm{2D}}$ | $\mathrm{T}$ |
| $B_{\mathrm{ex}}$ | Characteristic SAF antiferromagnetic RKKY flux density $|J_1|/m^{\mathrm{2D}}$ | $\mathrm{T}$ |
| $B_{\mathrm{SF},\pm}$ | Positive and negative easy-axis SAF spin-flop transition flux densities | $\mathrm{T}$ |
| $B_{\mathrm{SF},+}$ | Positive-branch easy-axis SAF spin-flop flux density | $\mathrm{T}$ |
| $B_{\mathrm{SF},-}$ | Negative-branch easy-axis SAF spin-flop flux density | $\mathrm{T}$ |
| $B_{\mathrm{sat}}^{\mathrm{HA}}$ | Hard-axis SAF saturation magnetic flux density | $\mathrm{T}$ |
| $X_{\mathrm{eq}}$ | Equilibrium in-plane vortex core $x$-displacement under $H_y$ | $\mathrm{m}$ |
| $H_y$ | Applied static in-plane magnetic field along easy axis $\hat{\mathbf{y}}$ | $\mathrm{A\,m^{-1}}$ |
| $C$ | Vortex chirality ($+1$ = CW from bottom = CCW from $+z$, $-1$ opposite) | $1$ |
| $R$ | Circular nanopillar radius $d/2$ | $\mathrm{m}$ |
| $L$ | Composite free-layer thickness | $\mathrm{m}$ |
| $\xi_v$ | Two-vortex / rigid-vortex geometric susceptibility factor ($\approx 2/3$) | $1$ |
| $M_s$ | Ferromagnetic saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\kappa_{\mathrm{ms}}$ | Magnetostatic vortex-core confinement stiffness | $\mathrm{N\,m^{-1}}$ |
| $\mu_0$ | Vacuum magnetic permeability ($4\pi\times 10^{-7}$) | $\mathrm{H\,m^{-1}}$ |
| $\langle m_y \rangle$ | Free-layer volume-averaged reduced magnetization along $\hat{\mathbf{y}}$ | $1$ |
| $R_{\mathrm{2T}}$ | Measured two-terminal DC MTJ device resistance | $\Omega$ |
| $d$ | Nominal circular nanopillar diameter $2R$ | $\mathrm{m}$ |
| $R_s$ | Series lead and contact pad resistance | $\Omega$ |
| $(RA)_{\mathrm{eff}}$ | Effective zero-bias resistance-area product of the tunnel junction | $\Omega\,\mathrm{m^2}$ |
| $\Delta d_{\mathrm{etch}}$ | Effective pillar diameter narrowing from ion-mill sidewall taper | $\mathrm{m}$ |
| $G$ | Thiele gyrovector $z$-component $2\pi p L M_s / \gamma_e$ | $\mathrm{N\,s\,m^{-1}}$ |
| $p$ | Vortex core out-of-plane polarity ($+1$ or $-1$) | $1$ |
| $\gamma_e$ | Electron angular gyromagnetic ratio magnitude ($1.760\,859\,63\times 10^{11}$) | $\mathrm{s^{-1}\,T^{-1}}$ |
| $\kappa_{\mathrm{ms}}^{\mathrm{thin}}$ | Thin-disk limit magnetostatic vortex stiffness $\frac{10}{9}\mu_0 M_s^2 L^2/R$ | $\mathrm{N\,m^{-1}}$ |
| $f_0$ | Unpinned gyrotropic vortex eigenfrequency | $\mathrm{Hz}$ |
| $\beta$ | Free-layer pillar aspect ratio $L/R$ | $1$ |
| $A_\alpha$ | Pixelwise 2D spatial FFT eigenmode amplitude map for component $\alpha$ | $1$ |
| $\phi_\alpha$ | Pixelwise 2D spatial FFT eigenmode phase map for component $\alpha$ | $\mathrm{rad}$ |
| $\tilde{m}_\alpha$ | Complex discrete temporal Fourier coefficient of magnetization component $\alpha$ | $1$ |
| $x_i$ | In-plane discrete grid coordinate along $x$ | $\mathrm{m}$ |
| $y_j$ | In-plane discrete grid coordinate along $y$ | $\mathrm{m}$ |
| $f_k$ | Discrete Fourier frequency bin index $k$ | $\mathrm{Hz}$ |
| $\mathbf{H}_{\mathrm{oe}}$ | Self-consistent pillar Oersted magnetic field | $\mathrm{A\,m^{-1}}$ |
| $J_z$ | Axial conventional charge-current density along $+\hat{\mathbf{z}}$ | $\mathrm{A\,m^{-2}}$ |
| $r$ | Radial cylindrical distance from pillar center | $\mathrm{m}$ |
| $\hat{\boldsymbol{\phi}}$ | Azimuthal unit vector (CCW viewed from $+z$, CW viewed from $-z$) | $1$ |
| $V_{\mathrm{rec}}$ | Cycle-averaged spin-diode rectified DC voltage | $\mathrm{V}$ |
| $V_{\mathrm{STT}}$ | Chirality-even spin-transfer-torque rectified voltage contribution | $\mathrm{V}$ |
| $V_{\mathrm{OFT}}$ | Chirality-odd Oersted-field-torque rectified voltage contribution | $\mathrm{V}$ |
| $\Delta V_{\mathrm{chir}}$ | Chirality-difference rectified voltage $V_{\mathrm{rec}}(+1) - V_{\mathrm{rec}}(-1)$ | $\mathrm{V}$ |
| $E_{\mathrm{core}}$ | Moving-aperture core-local micromagnetic energy | $\mathrm{J}$ |
| $\mathbf{X}_c$ | Tracked vortex core in-plane position $(x_c, y_c)$ | $\mathrm{m}$ |
| $\mathbf{r}_\perp$ | In-plane position vector $(x, y)$ | $\mathrm{m}$ |
| $r_{\mathrm{ap}}$ | Moving cylindrical aperture radius for `VortexCoreLocalEnergy` (canonically $16\;\mathrm{nm}$) | $\mathrm{m}$ |
| $r_{\mathrm{core}}$ | Fitted vortex core profile radius reported in 5-field `VortexCoreState` | $\mathrm{m}$ |
| $e_{\mathrm{total}}$ | Spatial total micromagnetic energy density | $\mathrm{J\,m^{-3}}$ |
| $\mathbf{r}$ | Three-dimensional spatial position vector | $\mathrm{m}$ |
| $\mathrm{d}V$ | Physical volume integration element | $\mathrm{m^3}$ |
| $f_{\mathrm{PM}}$ | Sub-threshold granular Pinned Mode frequency ($P_{\mathrm{rf}} < P_{\mathrm{rf}}^t$) | $\mathrm{Hz}$ |
| $f_{\mathrm{GM}}$ | Super-threshold global Gyrotropic Mode frequency ($P_{\mathrm{rf}} > P_{\mathrm{rf}}^t$) | $\mathrm{Hz}$ |
| $\kappa_{\mathrm{pin}}$ | Local granular pinning potential stiffness | $\mathrm{N\,m^{-1}}$ |
| $g_{\mathrm{chord,BDR}}$ | Brinkman–Dynes–Rowell areal chord tunnel conductance $J_n/V$ | $\mathrm{S\,m^{-2}}$ |
| $g(0)$ | Zero-bias areal tunnel conductance | $\mathrm{S\,m^{-2}}$ |
| $V$ | Local bias voltage across the MgO tunnel barrier | $\mathrm{V}$ |
| $c_1$ | Signed linear BDR chord-conductance coefficient $-A_0\Delta\phi_B e/(32\bar{\phi}_B^{3/2})$ | $\mathrm{V^{-1}}$ |
| $c_2$ | Quadratic BDR chord-conductance curvature coefficient $3 A_0^2 e^2/(128\bar{\phi}_B)$ | $\mathrm{V^{-2}}$ |
| $\eta_{\mathrm{bd}}$ | Dimensionless peak barrier dielectric breakdown stress ratio | $1$ |
| $t$ | Physical simulation time | $\mathrm{s}$ |
| $V_{\mathrm{bd}}$ | Critical MgO dielectric breakdown voltage threshold | $\mathrm{V}$ |
| $\mathbf{r}_s$ | Interface coordinate on the MgO barrier manifold $\Gamma_{\mathrm{MgO}}$ | $\mathrm{m}$ |
| $\Gamma_{\mathrm{MgO}}$ | Oriented MgO tunnel-barrier interface surface | $\mathrm{m^2}$ |
| $\Delta\Phi$ | Local electrostatic potential jump $\Phi_{\mathrm{RL}} - \Phi_{\mathrm{FL}}$ across MgO | $\mathrm{V}$ |
| $V_{\mathrm{Th,peak}}$ | Thévenin open-circuit peak RF generator voltage amplitude | $\mathrm{V}$ |
| $Z_0$ | Characteristic RF transmission-line and generator impedance ($50\;\Omega$) | $\Omega$ |
| $P_{\mathrm{inc}}$ | Incident available microwave generator power | $\mathrm{W}$ |
| $\mathcal{S}$ | Zero-bias spin-diode voltage sensitivity $|V_{\mathrm{rec}}| / P_{\mathrm{inc}}$ | $\mathrm{V\,W^{-1}}$ |
| $\eta_{\mathrm{RF\to DC}}$ | Passive zero-DC-bias RF-to-DC energy-harvesting power conversion efficiency | $1$ |
| $P_{\mathrm{DC,load}}$ | Harvested DC power delivered into load resistor $R_{\mathrm{load}}$ | $\mathrm{W}$ |
| $\delta_{\mathrm{CG}}$ | Relative CPU-versus-GPU parity discrepancy metric | $1$ |
| $\delta_{\mathrm{CF}}$ | Relative FDM-versus-FEM continuum convergence discrepancy metric | $1$ |
| $Q$ | Generic scalar qualification observable | $[Q]$ |
| $Q_{\mathrm{GPU}}$ | Scalar observable evaluated on the native GPU lane | $[Q]$ |
| $Q_{\mathrm{CPU}}$ | Scalar observable evaluated on the reference or native CPU lane | $[Q]$ |
| $Q_{\mathrm{FEM}}$ | Scalar observable evaluated on the swept-prism FEM lane | $[Q]$ |
| $Q_{\mathrm{FDM}}$ | Scalar observable evaluated on the variable-$dz$ multilayer FDM lane | $[Q]$ |
| $Q_{\mathrm{floor}}$ | Positive denominator noise floor preventing division by zero in parity metrics | $[Q]$ |

(assumptions-and-validity)=
## 4. Assumptions, Calibration Priors, and Validity Domain

1. **Calibration prior separation (verified physics vs wafer-to-wafer dispersion):** Material parameters for `VPW34-TJ8562` follow the verified room-temperature ranges in `1010` §3 (`CoFe30`: $M_s = 1250\;\mathrm{kA\,m^{-1}}$, `CoFe40B20`: $M_s = 1100\;\mathrm{kA\,m^{-1}}$, amorphous `CoFeSiB`: $M_s \in [480, 620]\;\mathrm{kA\,m^{-1}}$, $A_{\mathrm{ex}} \in [8, 13]\;\mathrm{pJ\,m^{-1}}$, $\alpha \in [0.005, 0.015]$). Qualification distinguishes **hard deterministic numerical/analytical gates** (exact spin-flop inversion, exact cosine conductance, zero-field $\Delta V_{\mathrm{chir}}(0) = 0$, CPU↔GPU FP64 parity, breakdown abort) from **calibrated experimental envelopes** (accounting for wafer-level $RA$/TMR spread in INL Fig. 19, unknown exact sidewall taper angle in TEM Fig. 15a, and Si-substrate RF parasitics above $1\;\mathrm{GHz}$).
2. **Mandatory 3D discretization of thick `80 nm CoFeSiB`:** Because $\ell_{\mathrm{ex}} \approx 6\text{–}9\;\mathrm{nm} \ll L = 80\;\mathrm{nm}$, all `VPW34-TJ8562` benchmarks MUST use through-thickness discretization $\Delta z \le 4\;\mathrm{nm}$ ($\ge 20$ vertical cells in FDM `three_d` multilayer or graded swept `prism6` layers in FEM). Using `two_d_stack` ($n_z = 1$) on the $80\;\mathrm{nm}$ free layer violates benchmark validity.
3. **Mandatory dynamic SAF above $|H| \sim 60\;\mathrm{mT}$:** Benchmarks B1, B2, and B4 MUST keep both `2.0 nm CoFe30` and `2.6 nm CoFe40B20` dynamically coupled via `InterlayerExchangeCoupling` and `ExchangeBiasInterface`; freezing the reference layer via `FrozenSpins` is valid **only** for zero-stray-field ablation checks (such as confirming exact $\Delta V_{\mathrm{chir}}(0) = 0$ in B4).
4. **Strict sign and vortex-chirality alignment:** Fullmag's existing vortex initializer `packages/fullmag-py/src/fullmag/init/preset_eval_v2.py::_vortex` evaluates $\psi = \varphi + \mathrm{circulation}\cdot\pi/2$, so `circulation=+1` yields $\mathbf{m}_\perp = +\hat{\boldsymbol{\phi}}$ (CCW viewed from $+z$ = **CW viewed from bottom**, matching INL Fig. 27 $C = +1$ and $+I_{\mathrm{DC}}$ right-hand-rule Oersted field without sign conversion).
5. **Conservative minimization boundary:** Any benchmark stage that drives nonzero DC or RF current (`add_iv_sweep`, `add_rf_frequency_sweep`, `add_hysteresis_sweep(dc_bias_current != 0)`, or B4's 3-step chirality protocol) MUST use damped time-domain LLG (`add_run` or time-domain settle), never conservative `add_relax` (`projected_gradient_bb`).

(python-api)=
## 5. Python Authoring API and Complete 6-Benchmark Qualification Suite

### 5.1 Suite-Critical Public API Parameter Binding Table

Each parameter below is owned canonically by `1010`–`1040` and `docs/specs/mtj-dynamics-runtime-contract-v1.md` §3–§10.2 and bound explicitly by Benchmarks B1–B6:

| Public Parameter | Type | Default | SI Unit | Validation Domain and Errors | Physical Meaning | Backend Support | ProblemIR Mapping |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `InterlayerExchangeCoupling.J1` | `float` | `required` | $\mathrm{J\,m^{-2}}$ | Finite float; `ValueError` if NaN/Inf | Bilinear interlayer exchange ($J_1 < 0$ AFM Ru, $J_1 > 0$ FM Ta) | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`Full2x2`, `Relaxation`, `TimeEvolution`) | `couplings[].parameters.J1` |
| `InterlayerExchangeCoupling.J2` | `Optional[float]` | `None` | $\mathrm{J\,m^{-2}}$ | Finite float or `None` (normalized to `0.0`) | Biquadratic interlayer exchange ($J_2 < 0$ favors $90^\circ$) | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`Full2x2`, `Relaxation`, `TimeEvolution`) | `couplings[].parameters.J2` |
| `ExchangeBiasInterface.J_eb` | `float` | `required` | $\mathrm{J\,m^{-2}}$ | Finite float $\ge 0$; `ValueError` if $< 0$ | Interfacial IrMn/CoFe30 unidirectional pinning energy density | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`Full2x2`, `Relaxation`, `TimeEvolution`) | `interactions[].exchange_bias.J_eb` |
| `TunnelBarrierInterface.ra_p` | `Optional[float]` | `None` | $\Omega\,\mathrm{m^2}$ | Strictly positive float; mutually exclusive with `g_p` | Parallel zero-bias resistance-area product $(RA)_{\mathrm{P},0}$ | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`TimeEvolution` & sweeps; `Relaxation` fails closed) | `transport.tunnel_barriers[].ra_p` |
| `TunnelBarrierInterface.tmr_0` | `Optional[float]` | `None` | $1$ | Finite float $\ge 0$; mutually exclusive with `g_ap` | Zero-bias tunneling magnetoresistance ratio $(g_{\mathrm{P},0}-g_{\mathrm{AP},0})/g_{\mathrm{AP},0}$ | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`TimeEvolution` & sweeps; `Relaxation` fails closed) | `transport.tunnel_barriers[].tmr_0` |
| `TunnelBarrierInterface.v_breakdown` | `float` | `1.0` | $\mathrm{V}$ | Strictly positive finite float; `ValueError` if $\le 0$ | Critical dielectric breakdown threshold $V_{\mathrm{bd}}$ across MgO | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`TimeEvolution` & sweeps; `Relaxation` fails closed) | `transport.tunnel_barriers[].v_breakdown` |
| `TunnelBarrierInterface.refresh_mode` | `str` | `"per_rk_stage"` | $1$ | Enum in `{"per_rk_stage", "unit_bias_linear_scaling", "magnetization_threshold"}` | Quasi-static transport solve cadence inside RK stages | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`TimeEvolution` & sweeps; `Relaxation` fails closed) | `transport.tunnel_barriers[].refresh_mode` |
| `TunnelBarrierInterface.barrier_formulation` | `str` | `"broken_h1_robin"` | $1$ | Enum in `{"broken_h1_robin", "volumetric_effective_sigma"}` | Selects broken-$H^1$ Robin jump (Formulation 2A) vs volumetric $\sigma_{\mathrm{MgO}}$ (Formulation 2B) | M1 FDM CPU/GPU & M2 FEM CPU/GPU (`broken_h1_robin` 2A); M3 (`volumetric_effective_sigma` 2B) | `transport.tunnel_barriers[].barrier_formulation` |
| `ExternalCircuit.topology` | `str` | `required` | $1$ | Enum in `{"four_terminal", "two_terminal_with_field_line", "series_rectenna"}` | Electrical terminal and integrated field-line coupling topology | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `external_circuit.topology` |
| `ExternalCircuit.r_series` | `float` | `0.0` | $\Omega$ | Finite float $\ge 0$; `ValueError` if $< 0$ | Two-terminal series lead and contact resistance $R_s$ | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `external_circuit.r_series` |
| `ExternalCircuit.rf_power_dbm` | `Optional[float]` | `None` | $1$ | `None` or finite float in `[-120.0, 30.0]` | Incident microwave generator power $P_{\mathrm{dBm}}$ into $Z_0$ | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `external_circuit.rf_power_dbm` |
| `StudyStagesBuilder.add_hysteresis_sweep.record_electrical` | `bool` | `False` | $1$ | Boolean; requires active `TunnelBarrierInterface` when `True` | Appends $R(H), G(H), V(H), I(H), \mathrm{TMR}(H)$ to `HysteresisPoint` | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].hysteresis.record_electrical` |
| `StudyStagesBuilder.add_hysteresis_sweep.per_layer_magnetization` | `bool` | `False` | $1$ | Boolean; records per-layer $\langle\mathbf{m}_l\rangle(H)$ columns | Separates SAF spin-flop from free-layer expulsion | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].hysteresis.per_layer_magnetization` |
| `StudyStagesBuilder.add_iv_sweep.stop_on_breakdown_ratio` | `float` | `1.0` | $1$ | Strictly positive finite float; aborts when $\eta_{\mathrm{bd}}$ exceeds cutoff | Dielectric breakdown safety stop ratio matching INL Fig. 20 | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].iv_sweep.stop_on_breakdown_ratio` |
| `StudyStagesBuilder.add_rf_frequency_sweep.frequencies_hz` | `Sequence[float]` | `required` | $\mathrm{Hz}$ | Non-empty sequence of strictly positive finite frequencies | Carrier frequency grid for spin-diode rectification sweeps | M1 FDM CPU/GPU & M2 FEM CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].rf_frequency_sweep.frequencies_hz` |
| `fm.fields.voronoi.grain_size` | `float` | `required` | $\mathrm{m}$ | Strictly positive finite float; `ValueError` if $\le 0$ | Mean lateral polycrystalline Voronoi grain diameter $D_g$ | M3.2 FDM/FEM CPU/GPU FP64 (`Voronoi`/`Sampled` $T=0$) | `material_parameter_fields[].voronoi.grain_size` |
| `compute_core_local_energy.aperture_radius` | `float` | `16.0e-9` | $\mathrm{m}$ | Strictly positive finite float; default $16\;\mathrm{nm}$ (INL Fig. 32) | Moving cylindrical aperture radius $r_{\mathrm{ap}}$ around tracked core $\mathbf{X}_c$ | M1/M3.2 FDM CPU/GPU FP64 & M3.2c FEM CPU/GPU FP64 online + offline Python helper | `observables.vortex_core_local_energy.aperture_radius` |
| `compute_spatial_fft_mode_map.window` | `str` | `"hann"` | $1$ | Enum in `{"hann", "hamming", "blackman", "rectangular"}` | Temporal taper window for 2D spatial FFT eigenmode maps | Offline Python analysis consuming Zarr from all 4 lanes | `analysis.spatial_fft.window` |

### 5.2 Complete Stage-First Python Qualification Scripts (Benchmarks B1–B6)

> **Execution Status Notice:** Every `# %%` script below follows Fullmag's canonical stage-first `fm.study(...)` contract (`tests/standard_problems/mumag/sp4/fem/scenarios/relax_projected_gradient_bb.py`) and is verified syntactically via `ast.parse()`. In development builds through Milestone 1 (FDM), Milestone 2 (FEM), Milestone 3.1 (Tier-2 Valet–Fert, `Formulation 2B`, `SolvedAntennaDrive`), and Milestone 3.2 (`Voronoi` granular disorder, `Sampled` spatial fields, 4-lane moving-aperture $E_{\mathrm{core}}$), B1–B4, B5 ($T=0$ Voronoi pinning landscape & $E_{\mathrm{core}}$), and B6 execute across the implemented lanes, whereas B5 thermal sLLG ($T = 300\;\mathrm{K}$, `CAP-THERM-GPU-001`) and full thermal RF threshold sweeps ($P_{\mathrm{rf}}^t$) remain pending Milestone 3.3. Formal managed release qualification receipts remain pending (`validation_state = "unvalidated"`).

#### Benchmark B1: SAF VSM Asymmetric Spin-Flop ($+100\text{–}150\;\mathrm{mT}$ vs $-450\;\mathrm{mT}$, INL Fig. 1)

```python
# %%
"""B1: INL VPW34-TJ8562 SAF VSM asymmetric spin-flop qualification (INL Fig. 1).

Target contract (semantic_only): requires Milestone 1 (FDM) or Milestone 2 (FEM).
Expected pass criteria:
- Easy-axis spin-flop B_SF+ in [+100, +150] mT and B_SF- in [-470, -430] mT.
- Hard-axis saturation B_sat^HA in [750, 850] mT.
"""

import fullmag as fm

# %%
study = fm.study("inl_vpw34_b1_saf_vsm_spinflop")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")
study.interactive(False)

# Multilayer variable-dz thin-film coupon representing VSM blanket film
saf_pl = study.geometry(
    fm.Box(size=(200e-9, 200e-9, 2.0e-9), name="saf_pinned_cofe30").translate((0.0, 0.0, 1.0e-9)),
    name="saf_pinned_cofe30",
)
saf_pl.Ms = 1.25e6
saf_pl.Aex = 2.2e-11
saf_pl.alpha = 0.01
saf_pl.m = fm.init.UniformMagnetization((0.0, 1.0, 0.0))

saf_rl = study.geometry(
    fm.Box(size=(200e-9, 200e-9, 2.6e-9), name="saf_ref_cofeb").translate((0.0, 0.0, 4.125e-9)),
    name="saf_ref_cofeb",
)
saf_rl.Ms = 1.10e6
saf_rl.Aex = 1.6e-11
saf_rl.alpha = 0.008
saf_rl.m = fm.init.UniformMagnetization((0.0, -1.0, 0.0))

# %%
# Explicit AFM RKKY across 0.825 nm Ru and IrMn exchange bias on CoFe30 bottom
study.couplings.interlayer_exchange(
    saf_pl,
    saf_rl,
    J1=-0.65e-3,
    J2=-0.05e-3,
    surface_selector="auto_facing",
    coupling_id="saf_ru_0p825nm_rkky",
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

# %%
# Stage 1: Easy-axis (y) major loop spanning [-600, +600] mT with per-layer projections
study.stages.add_hysteresis_sweep(
    field_min_mT=-600.0,
    field_max_mT=600.0,
    field_step_mT=10.0,
    direction=(0.0, 1.0, 0.0),
    branch_mode="major_loop",
    record_electrical=False,
    per_layer_magnetization=True,
    dc_bias_current=0.0,
)

# Stage 2: Hard-axis (x) major loop spanning [-900, +900] mT for B_sat^HA verification
study.stages.add_hysteresis_sweep(
    field_min_mT=-900.0,
    field_max_mT=900.0,
    field_step_mT=20.0,
    direction=(1.0, 0.0, 0.0),
    branch_mode="major_loop",
    record_electrical=False,
    per_layer_magnetization=True,
    dc_bias_current=0.0,
)
```

#### Benchmark B2: Vortex Transfer Curves $R(H_y)$ & Hysteresis Across $d = 100\text{–}1000\;\mathrm{nm}$ (INL Figs. 18c, 39, 41)

```python
# %%
"""B2: INL VPW34-TJ8562 R(H_y) vortex transfer curve & diameter scaling (d = 600 nm anchor).

Target contract (semantic_only): requires Milestone 1 (FDM) or Milestone 2 (FEM).
Sweep diameter_nm across [100, 200, 250, 300, 350, 400, 600, 800, 1000] to cover
the complete INL wafer mask matrix (Figs. 36-41).
"""

import fullmag as fm

# %%
diameter_nm = 600.0
r_bot = 0.5 * diameter_nm * 1e-9
taper_drop = 12.0e-9  # Conical ion-mill taper across 88.6 nm stack (TEM Fig. 15a)

study = fm.study(f"inl_vpw34_b2_rh_transfer_d{int(diameter_nm)}nm")
study.engine("fem")
study.device("auto", precision="double")
study.mode("strict")
study.interactive(False)

study.universe(
    mode="manual",
    size=(1400e-9, 1400e-9, 500e-9),
    center=(0.0, 0.0, 45e-9),
    padding=(0.0, 0.0, 0.0),
)

# %%
# Full magnetic + conducting tapered pillar stack (authentic Cone.translate syntax)
saf_pl = study.geometry(
    fm.Cone(
        radius_bottom=r_bot,
        radius_top=r_bot - 0.3e-9,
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
        radius_bottom=r_bot - 0.4e-9,
        radius_top=r_bot - 0.8e-9,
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
        radius_bottom=r_bot - 1.0e-9,
        radius_top=r_bot - 1.3e-9,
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
        radius_bottom=r_bot - 1.4e-9,
        radius_top=r_bot - taper_drop,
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

# %%
# Interlayer couplings, MgO broken-H1 Robin barrier (Formulation 2A), and 2T circuit with R_s
study.couplings.interlayer_exchange(
    saf_pl, saf_rl, J1=-0.65e-3, J2=-0.05e-3, surface_selector="auto_facing", coupling_id="saf_ru_rkky"
)
study.couplings.interlayer_exchange(
    fl_cofeb, fl_cofesib, J1=1.5e-3, J2=0.0, surface_selector="auto_facing", coupling_id="fl_ta_fm"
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
mgo_barrier = fm.TunnelBarrierInterface(
    reference_side=saf_rl,
    free_side=fl_cofeb,
    ra_p=8.0e-12,
    tmr_0=1.80,
    v_half=0.50,
    torkance_dl_a1=2.95e-5,
    v_breakdown=1.0,
    refresh_mode="magnetization_threshold",
    barrier_formulation="broken_h1_robin",
    reaction_on_reference=True,
)
study.add(mgo_barrier)
study.add(
    fm.ExternalCircuit(
        topology="two_terminal_with_field_line",
        z0=50.0,
        r_series=25.0,
        dc_bias_current=0.0,
        rf_power_dbm=None,
    )
)

# %%
# Quasistatic transfer curve R(H_y) in [-80, +80] mT (INL Fig. 39)
study.stages.add_hysteresis_sweep(
    field_min_mT=-80.0,
    field_max_mT=80.0,
    field_step_mT=2.0,
    direction=(0.0, 1.0, 0.0),
    branch_mode="major_loop",
    record_electrical=True,
    per_layer_magnetization=True,
    dc_bias_current=0.0,
)
```

#### Benchmark B3: Gyrotropic ($200\text{–}750\;\mathrm{MHz}$) & Multi-GHz Azimuthal, Hybrid, and Edge Eigenmodes (INL Figs. 23–25, 40–41)

```python
# %%
"""B3: Gyrotropic (200-750 MHz) & GHz azimuthal/hybrid/edge eigenmode spectroscopy.

Target contract (semantic_only): time-domain 2D spatial FFT (Milestone 1 FDM / Milestone 2 FEM)
cross-verified against FEM Full2x2 linearized eigenmodes (Milestone 2).
"""

import fullmag as fm

# %%
study = fm.study("inl_vpw34_b3_gyrotropic_and_ghz_eigenmodes_d600nm")
study.engine("fem")
study.device("auto", precision="double")
study.mode("strict")
study.interactive(False)

study.universe(
    mode="manual",
    size=(1400e-9, 1400e-9, 500e-9),
    center=(0.0, 0.0, 45e-9),
    padding=(0.0, 0.0, 0.0),
)

fl_cofeb = study.geometry(
    fm.Cylinder(radius=300e-9, height=2.0e-9, name="fl_interface_cofeb").translate((0.0, 0.0, 7.425e-9)),
    name="fl_interface_cofeb",
)
fl_cofeb.Ms = 1.10e6
fl_cofeb.Aex = 1.6e-11
fl_cofeb.alpha = 0.007
fl_cofeb.m = fm.init.texture.vortex(circulation=1, core_polarity=1, core_radius=12e-9, plane="xy")

fl_cofesib = study.geometry(
    fm.Cylinder(radius=300e-9, height=80.0e-9, name="fl_body_cofesib").translate((0.0, 0.0, 48.635e-9)),
    name="fl_body_cofesib",
)
fl_cofesib.Ms = 5.4e5
fl_cofesib.Aex = 1.0e-11
fl_cofesib.alpha = 0.008
fl_cofesib.m = fm.init.texture.vortex(circulation=1, core_polarity=1, core_radius=12e-9, plane="xy")

study.couplings.interlayer_exchange(
    fl_cofeb, fl_cofesib, J1=1.5e-3, J2=0.0, surface_selector="auto_facing", coupling_id="fl_ta_fm"
)
study.demag(realization="poisson_robin")
study.solver(integrator="rk45", max_err=1.0e-6)

# %%
# Stage 1: Relax centered vortex ground state (H_y = 0 mT; repeat at 12 mT and 24 mT for hybrid/edge)
study.stages.add_relax(
    stage_id="relax_vortex_eq_hy0",
    algorithm="projected_gradient_bb",
    max_steps=50_000,
    tolT=1.0e-7,
)
study.stages.add_save_state(artifact_name="b3_vortex_eq_hy0.zarr", format="zarr", dataset="m")

# Stage 2: Direct FEM Full2x2 linearized LLG eigenmodes (gyrotropic + GHz spin waves)
study.stages.add_eigenmodes(
    stage_id="fem_full2x2_vortex_eigenmodes",
    count=12,
    target="lowest",
    frequency_min=100.0e6,
    frequency_max=10.5e9,
    operator="linearized_llg",
    include_demag=True,
    equilibrium_source="relax",
)

# Stage 3: Broadband 10 uT in-plane sinc pulse ringdown for 2D spatial FFT mode maps (INL Fig. 24)
study.stages.add_run(
    until=25.0e-9,
    stage_id="broadband_sinc_ringdown_2d_fft",
).autosave(
    fm.StageAutosave(
        table=fm.TableAutosave(
            every_steps=5,
            quantities=["mx", "my", "mz", "vortex_core_state"],
        ),
        fields=[],
    )
)
```

#### Benchmark B4: 3-Step Chirality Control & OFT/STT Spin-Diode Symmetry Breaking (INL Figs. 26–29)

```python
# %%
"""B4: Deterministic 3-step chirality control (C=+1/-1) and OFT/STT parity Delta V(H_y).

Target contract (semantic_only): requires Milestone 1 (FDM) or Milestone 2 (FEM).
Sign alignment: +I_DC = +5.0 mA (electrons FL -> RL, J_n > 0 along +z) nucleates
C = +1 (CW viewed from bottom, CCW viewed from +z) per INL Fig. 27 and 0960 v2.
"""

import fullmag as fm

# %%
write_current_a = 5.0e-3  # +5.0 mA -> C = +1; repeat with -5.0 mA -> C = -1
read_hy_t = 3.9e-3        # 39 Oe = 3.9 mT displaced-core readout (repeat at 0.0 mT -> Delta V = 0)

study = fm.study("inl_vpw34_b4_chirality_write_and_oft_stt_parity")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")
study.interactive(False)

saf_rl = study.geometry(
    fm.Cylinder(radius=500e-9, height=2.6e-9, name="saf_ref_cofeb").translate((0.0, 0.0, 4.125e-9)),
    name="saf_ref_cofeb",
)
saf_rl.Ms = 1.10e6
saf_rl.Aex = 1.6e-11
saf_rl.alpha = 0.008
saf_rl.m = fm.init.UniformMagnetization((0.0, -1.0, 0.0))

fl_nife = study.geometry(
    fm.Cylinder(radius=500e-9, height=15.0e-9, name="fl_nife_d1000nm").translate((0.0, 0.0, 14.0e-9)),
    name="fl_nife_d1000nm",
)
fl_nife.Ms = 8.0e5
fl_nife.Aex = 1.15e-11
fl_nife.alpha = 0.01
fl_nife.m = fm.init.UniformMagnetization((0.0, 1.0, 0.0))

# %%
# Precompute 600 nm elevated field-line basis h_FL(r) (~0.08-0.10 mT/mA along y)
field_line = fm.MicrostripAntenna(
    width=5.0e-6,
    thickness=300e-9,
    length=6.0e-6,
    elevation=600e-9,
    name="integrated_field_line",
)
fl_basis = study.stages.add_antenna_field_solve(
    id="solve_fl_antenna_basis",
    definition=field_line,
)

mgo_barrier = fm.TunnelBarrierInterface(
    reference_side=saf_rl,
    free_side=fl_nife,
    ra_p=8.0e-12,
    tmr_0=1.60,
    torkance_dl_a1=2.60e-5,
    v_breakdown=1.0,
    refresh_mode="per_rk_stage",
    barrier_formulation="broken_h1_robin",
    reaction_on_reference=True,
)
study.add(mgo_barrier)
study.spin_torque(fm.InterfaceCppSTT(interface=mgo_barrier, realization="slonczewski_interface_flux.v1"))
study.add(
    fm.ExternalCircuit(
        topology="two_terminal_with_field_line",
        z0=50.0,
        r_series=18.0,
        dc_bias_current=write_current_a,
        rf_power_dbm=None,
        field_line_drive=fl_basis.as_drive(),
    )
)
study.solver(integrator="rk45", max_err=1.0e-6)

# %%
# 3-step deterministic chirality write protocol (INL Fig. 27)
# Step 1: Saturate with H_FL = 104 Oe (10.4 mT, I_FL = 120 mA) + I_DC = +-5.0 mA
study.stages.add_run(until=5.0e-9, stage_id="step1_saturate_hfl_plus_idc")
# Step 2: Ramp H_FL -> 0 while holding I_DC -> pillar Oersted nucleates C = sgn(I_DC)
study.stages.add_run(until=10.0e-9, stage_id="step2_ramp_hfl_zero_nucleate")
# Step 3: Ramp I_DC -> 0 to settle remanent non-volatile state (C, P)
study.stages.add_run(until=15.0e-9, stage_id="step3_ramp_idc_zero_remanence")
study.stages.add_save_state(artifact_name="b4_written_chirality_state.zarr", format="zarr", dataset="m")

# Step 4: Spin-diode readout sweep around gyrotropic peak (60-75 MHz) at H_y = read_hy_t
study.stages.add_rf_frequency_sweep(
    stage_id="step4_spindiode_parity_readout",
    frequencies_hz=[55e6, 60e6, 65e6, 70e6, 75e6, 80e6],
    rf_power_dbm=-20.0,
    transient_cycles=10,
    average_cycles=10,
    field_vector_T=(0.0, read_hy_t, 0.0),
    dc_bias_current=0.0,
).autosave(
    fm.StageAutosave(
        table=fm.TableAutosave(
            every_steps=1,
            quantities=[
                "mtj_resistance",
                "spin_diode_rectified_voltage",
                "vortex_core_state",
            ],
        ),
        fields=[],
    )
)
```

#### Benchmark B5: Granular Voronoi Pinning Staircases, Core-Local $E_{\mathrm{core}}$ & Threshold $P_{\mathrm{rf}}^t$ (`NiFe` vs `CoFeSiB`, INL Figs. 30–35)

```python
# %%
"""B5: Polycrystalline NiFe granular Voronoi pinning vs amorphous CoFeSiB threshold P_rf^t.

Target contract (semantic_only): requires Milestone 3 (Voronoi fields, Sampled Ku1/axis,
online VortexCoreLocalEnergy aperture r_ap = 16 nm, and thermal sLLG).
"""

import fullmag as fm

# %%
study = fm.study("inl_vpw34_b5_granular_pinning_nife_control")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")
study.interactive(False)

# Polycrystalline 7 nm NiFe control stack (INL Fig. 21c, Figs. 30-33)
fl_nife = study.geometry(
    fm.Cylinder(radius=300e-9, height=7.0e-9, name="fl_poly_nife").translate((0.0, 0.0, 12.125e-9)),
    name="fl_poly_nife",
)
fl_nife.Ms = 8.0e5
fl_nife.Aex = 1.15e-11
fl_nife.alpha = 0.01
fl_nife.m = fm.init.texture.vortex(circulation=1, core_polarity=1, core_radius=12e-9, plane="xy")

# Deterministic Voronoi grain field (15 nm grains, uniform_in_plane Ku1, reduced inter-grain Aex)
grain_field = fm.fields.voronoi(
    grain_size=15.0e-9,
    seed=20261128,
    ms_std=0.04,
    ku1_mean=2.0e3,
    ku1_std=0.8e3,
    axis_distribution="uniform_in_plane",
    gb_exchange_scale=0.85,
)
fl_nife.material_fields.add(grain_field)

# %%
# Stage 1: Fine-step R(H_y) sweep in [-8, +8] mT to capture Barkhausen staircases & E_core(X_c)
study.stages.add_hysteresis_sweep(
    field_min_mT=-8.0,
    field_max_mT=8.0,
    field_step_mT=0.2,
    direction=(0.0, 1.0, 0.0),
    branch_mode="major_loop",
    record_electrical=True,
    per_layer_magnetization=True,
    dc_bias_current=0.0,
)

# Stage 2: Sub-threshold Pinned Mode (0.5-2.2 GHz) at P_rf = -40 dBm (100 nW)
study.stages.add_rf_frequency_sweep(
    stage_id="sub_threshold_pinned_mode_sweep",
    frequencies_hz=[0.5e9, 0.9e9, 1.3e9, 1.7e9, 2.1e9],
    rf_power_dbm=-40.0,
    transient_cycles=15,
    average_cycles=10,
    field_vector_T=(0.0, 0.0, 0.0),
    dc_bias_current=0.0,
).autosave(
    fm.StageAutosave(
        table=fm.TableAutosave(
            every_steps=1,
            quantities=[
                "mtj_resistance",
                "spin_diode_rectified_voltage",
                "vortex_core_state",
                "vortex_core_local_energy",
            ],
        ),
        fields=[],
    )
)

# Stage 3: Super-threshold Gyrotropic Mode (100-200 MHz) at P_rf = -15 dBm (31.6 uW)
study.stages.add_rf_frequency_sweep(
    stage_id="super_threshold_gyrotropic_mode_sweep",
    frequencies_hz=[100e6, 120e6, 135e6, 150e6, 180e6],
    rf_power_dbm=-15.0,
    transient_cycles=15,
    average_cycles=10,
    field_vector_T=(0.0, 0.0, 0.0),
    dc_bias_current=0.0,
)
```

#### Benchmark B6: Bias-Dependent $R(I)$ Breakdown Watch & Series Rectenna Spin-Diode Sensitivity (INL Figs. 20, 40)

```python
# %%
"""B6: Bias-dependent R(I) roll-off, breakdown guard, and series rectenna spin-diode sensitivity.

Target contract (semantic_only): requires Milestone 1 (FDM) or Milestone 2 (FEM).
Verifies BDR chord conductance (1/32, 3/128), breakdown abort at eta_bd >= 0.95, and
series rectenna (I_FL = I_MTJ) anti-Lorentzian V_rec(f) at P_rf = -20 dBm (10 uW).
"""

import fullmag as fm

# %%
study = fm.study("inl_vpw34_b6_iv_breakdown_and_series_rectenna_d600nm")
study.engine("fem")
study.device("auto", precision="double")
study.mode("strict")
study.interactive(False)

study.universe(
    mode="manual",
    size=(6000e-9, 6000e-9, 2400e-9),
    center=(0.0, 0.0, 300e-9),
    padding=(0.0, 0.0, 0.0),
)

saf_rl = study.geometry(
    fm.Cylinder(radius=300e-9, height=2.6e-9, name="saf_ref_cofeb").translate((0.0, 0.0, 4.125e-9)),
    name="saf_ref_cofeb",
)
saf_rl.Ms = 1.10e6
saf_rl.Aex = 1.6e-11
saf_rl.alpha = 0.008
saf_rl.m = fm.init.UniformMagnetization((0.0, -1.0, 0.0))

fl_cofeb = study.geometry(
    fm.Cylinder(radius=300e-9, height=2.0e-9, name="fl_interface_cofeb").translate((0.0, 0.0, 7.425e-9)),
    name="fl_interface_cofeb",
)
fl_cofeb.Ms = 1.10e6
fl_cofeb.Aex = 1.6e-11
fl_cofeb.alpha = 0.007
fl_cofeb.m = fm.init.texture.vortex(circulation=1, core_polarity=1, core_radius=12e-9, plane="xy")

fl_cofesib = study.geometry(
    fm.Cylinder(radius=300e-9, height=80.0e-9, name="fl_body_cofesib").translate((0.0, 0.0, 48.635e-9)),
    name="fl_body_cofesib",
)
fl_cofesib.Ms = 5.4e5
fl_cofesib.Aex = 1.0e-11
fl_cofesib.alpha = 0.008
fl_cofesib.m = fm.init.texture.vortex(circulation=1, core_polarity=1, core_radius=12e-9, plane="xy")

study.couplings.interlayer_exchange(
    fl_cofeb, fl_cofesib, J1=1.5e-3, J2=0.0, surface_selector="auto_facing", coupling_id="fl_ta_fm"
)

# %%
# Stage 1: Elevated 600 nm field-line basis for series rectenna coupling (0950)
field_line = fm.MicrostripAntenna(
    width=5.0e-6,
    thickness=300e-9,
    length=6.0e-6,
    elevation=600e-9,
    name="integrated_field_line",
)
fl_basis = study.stages.add_antenna_field_solve(
    id="solve_rectenna_field_line",
    definition=field_line,
)

# Nonlinear BDR MgO tunnel barrier with breakdown ceiling V_bd = 1.0 V
mgo_barrier = fm.TunnelBarrierInterface(
    reference_side=saf_rl,
    free_side=fl_cofeb,
    ra_p=8.0e-12,
    tmr_0=1.80,
    v_half=0.50,
    bdr_c1_p=0.0,
    bdr_c2_p=0.45,
    bdr_c1_ap=0.05,
    bdr_c2_ap=1.10,
    torkance_dl_a1=2.95e-5,
    torkance_fl_b1=2.5e-6,
    torkance_fl_b2=1.8e-5,
    v_breakdown=1.0,
    refresh_mode="per_rk_stage",
    barrier_formulation="broken_h1_robin",
    reaction_on_reference=True,
)
study.add(mgo_barrier)
study.spin_torque(fm.InterfaceCppSTT(interface=mgo_barrier, realization="slonczewski_interface_flux.v1"))
study.add(
    fm.ExternalCircuit(
        topology="series_rectenna",
        z0=50.0,
        r_series=22.0,
        r_shunt=1.2e3,
        c_pad=35.0e-15,
        l_field_line=0.45e-9,
        r_load=None,
        dc_bias_current=0.0,
        rf_power_dbm=-20.0,
        rf_frequency_hz=470.0e6,
        field_line_drive=fl_basis.as_drive(),
    )
)
study.solver(integrator="rk45", max_err=1.0e-6)

# %%
# Stage 2: Bias-dependent R(I) sweep with dielectric breakdown safety cutoff (INL Fig. 20)
study.stages.add_iv_sweep(
    stage_id="iv_bdr_breakdown_watch",
    mode="current",
    schedule=[0.0, -0.5e-3, -1.0e-3, -1.5e-3, -2.0e-3, -3.0e-3, -5.0e-3, -6.5e-3],
    stop_on_breakdown_ratio=0.95,
)

# Stage 3: Series rectenna gyrotropic spin-diode sweep at P_rf = -20 dBm (INL Fig. 40)
study.stages.add_rf_frequency_sweep(
    stage_id="rectenna_gyrotropic_sensitivity_sweep",
    frequencies_hz=[300e6, 380e6, 430e6, 470e6, 510e6, 560e6, 650e6],
    rf_power_dbm=-20.0,
    transient_cycles=15,
    average_cycles=10,
    field_vector_T=(0.0, 0.0, 0.0),
    dc_bias_current=0.0,
).autosave(
    fm.StageAutosave(
        table=fm.TableAutosave(
            every_steps=1,
            quantities=[
                "mtj_resistance",
                "mtj_voltage",
                "mtj_current",
                "mtj_joule_power",
                "mtj_breakdown_ratio",
                "spin_diode_rectified_voltage",
                "spin_diode_in_phase",
                "spin_diode_quadrature",
                "spin_diode_sensitivity",
            ],
        ),
        fields=[],
    )
)
```

(problem-ir)=
## 6. Canonical Qualification Manifest and `ProblemIR` Provenance Structure

Every qualification benchmark execution emits a versioned `mtj_qualification_manifest.v1` linked to the additive `ProblemIR` `0.4.0` (`mtj_schema_version: "1.0.0"`) payload defined in `docs/specs/mtj-dynamics-runtime-contract-v1.md`:

```json
{
  "schema_version": "mtj_qualification_manifest.v1",
  "mtj_schema_version": "1.0.0",
  "benchmark_id": "inl_vpw34_b6_iv_breakdown_and_series_rectenna_d600nm",
  "sample_anchor": "INL-Braga/VPW34-TJ8562",
  "requested_intent": {
    "engine": "fem",
    "device": "auto",
    "precision": "double",
    "mode": "strict",
    "barrier_formulation": "broken_h1_robin",
    "refresh_mode": "per_rk_stage",
    "circuit_topology": "series_rectenna"
  },
  "resolved_execution": {
    "status": "rejected_semantic_only",
    "engine": null,
    "device": null,
    "precision": null,
    "formula_versions": [
      "tunnel_barrier_bdr_torkance.fullmag.v1",
      "mtj_circuit_lumped_dae.fullmag.v1",
      "mtj_spin_diode_lockin.fullmag.v1"
    ],
    "operator_versions": [],
    "reason": "Example provenance payload showing explicit fail-closed status when requesting unimplemented M3 features (such as SolvedAntennaDrive or Voronoi spatial fields) under strict lane gating"
  },
  "parity_checks": {
    "cpu_gpu_max_rel_diff": null,
    "fdm_fem_max_rel_diff": null,
    "breakdown_guard_triggered": null
  },
  "artifact_digests": {
    "problem_ir_sha256": "computed_at_lowering",
    "zarr_store_sha256": "computed_at_completion"
  }
}
```

Normalization and provenance guarantees:
- All six benchmark manifests preserve `requested_intent` (including `"auto"` device, requested `barrier_formulation`, `refresh_mode`, and `circuit_topology`) separately from `resolved_execution` (actual executed backend, GPU device identity, linear solver iteration statistics, and refresh counts).
- Parameter sets calibrated to `VPW34-TJ8562` MUST be serialized in full SI units using the canonical unsuffixed `ProblemIR` keys of `docs/specs/mtj-dynamics-runtime-contract-v1.md` §3 alongside deterministic Voronoi and thermal RNG seeds so every benchmark run is independently reproducible across lanes.

(round-trip-and-failure-semantics)=
## 7. Round-Trip, Provenance, and Failure Semantics

- **Requested intent vs resolved execution:** Qualification runners NEVER overwrite `requested_intent` with `resolved_execution`, NEVER strip `"auto"` from provenance, and NEVER silently downgrade a forced GPU qualification run (`device="gpu"`) to CPU (`mtj_forced_gpu_fallback_forbidden`). A qualification receipt is valid only when `requested`, `resolved`, and `executed` lane identities match the declared milestone scope.
- **Validation errors (fail-closed before execution):**
  - Any benchmark script containing non-finite material parameters, conflicting conductance pairs `(ra_p, g_p)` (`mtj_tunnel_conductance_conflict`), missing `barrier_thickness` when `vcma_xi != 0`, non-positive `v_breakdown` or `frequencies_hz`, invalid `topology` (`mtj_circuit_topology_mismatch`), duplicate terminal drives (`mtj_circuit_duplicate_terminal_drive`), or mismatched `series_rectenna` field-line bindings fails closed at Python construction and IR lowering.
  - Attempting to run `refresh_mode="unit_bias_linear_scaling"` on B6's nonlinear BDR barrier or active dynamic-core sweep fails closed (`mtj_unit_bias_scaling_nonlinear_forbidden`).
  - Attempting to run `add_relax` with nonzero DC/RF circuit excitation (e.g., inside B4's write protocol) fails closed (`mtj_relaxation_nonconservative_stt_forbidden`), and combining `add_hysteresis_sweep(dc_bias_current != 0.0)` with conservative `projected_gradient_bb` fails closed (`mtj_hysteresis_nonconservative_bias`).
- **Unsupported combinations (explicit planner gating prior to Milestone exit):**
  - While M1 (multilayer FDM), M2 (swept-prism FEM), M3.1 (Tier-2 Valet–Fert, `Formulation 2B`, `SolvedAntennaDrive`), M3.2 ($T=0$ `Voronoi`/`Sampled` fields and 4-lane moving-aperture $E_{\mathrm{core}}$), and M3.3 (4-lane FP64 fixed-step Heun thermal sLLG, `CAP-THERM-GPU-001` dynamic fixed-step resolution, Boltzmann equipartition FDT, and B5 300 K Voronoi + Prism6 MTJ checks) gates pass in development builds, unsupported combinations still fail closed in `crates/fullmag-plan/` and `backends/fem/core/fem_mesh.cpp` with typed capability errors (`ERR_MTJ_BROKEN_H1_UNIMPLEMENTED` on conservative `Relaxation`, FP32/adaptive-GPU/Relaxation thermal rejections, and non-Heun multilayer thermal rejections) while preserving 100% lossless Python $\leftrightarrow$ `ProblemIR` round-trip serialization.
  - Attempting to qualify B2, B3, or B6 on `VPW34-TJ8562` (`80 nm CoFeSiB`) with `two_d_stack` ($n_z = 1$) fails strict-mode discretization validation ($L > 4\ell_{\mathrm{ex}}$).
- **Script round-trip:** Exporting any benchmark's `SceneDocument` / `ProblemIR` back to Python MUST regenerate an equivalent stage-first `fm.study(...)` script with identical object IDs, coupling IDs, barrier/circuit parameters, and stage order.

(discrete-realization)=
## 8. Discrete Realization and Milestone Execution Matrix Across All Four Lanes

| Benchmark | Primary Physical Stress Test | Milestone 1: FDM CPU & GPU (`0421` variable-$dz$ ext.) | Milestone 2: FEM CPU & GPU (swept `prism6` + `Formulation 2A`) | Milestone 3: Tier-2 Valet–Fert & Tier-3 Disorder/Thermal |
| :--- | :--- | :--- | :--- | :--- |
| **B1** (`SAF VSM`) | `IrMn / CoFe30 / Ru / CoFeB` asymmetric spin-flop $+125/-450\;\mathrm{mT}$ | Variable-$dz$ shifted Newell demag + face-pair $J_1, J_2$ + `ExchangeBiasInterface` | Swept `prism6` (`mixed_certificate_v3`) + interior-face $J_1, J_2$ & EB | Optional EB-2 Mauri / EB-3 granular AF thermal training check |
| **B2** (`R(H_y)` $100\text{–}1000\;\mathrm{nm}$) | Composite FL (`2.0 CoFeB / 0.21 Ta / 80 CoFeSiB`), $g(\theta)$, current crowding, 4T vs 2T $R_s$ | Variable-$dz$ FVM tunnel charge (`fdm_charge_multilayer_fv_tunnel.v1`, $20\text{–}32$ $z$-cells in CoFeSiB) + sub-cell taper check | Exact conical frustum `Cone` `prism6` + SPD broken-$H^1$ Robin (`fem_charge_tunnel_broken_h1_robin.v1`) | Tier-2 `Formulation 2A` vs `Formulation 2B` (`fem_charge_tunnel_volumetric_sigma.v1`) comparative check & lateral spin-diffusion delta |
| **B3** (`Gyro + GHz modes`) | Finite-$\beta$ $f_0(d)$ ($355\text{–}730\;\mathrm{MHz}$) + 10 GHz azimuthal/hybrid/edge modes | Broadband sinc ringdown + `compute_spatial_fft_mode_map` on 2D slice | Same 2D FFT **plus** direct FEM `Full2x2` linearized LLG eigenmodes (CPU/cuDSS GPU) | Spin-pumping linewidth broadening $\Delta\alpha$ under Tier-2 Valet–Fert |
| **B4** (`Chirality & OFT/STT`) | 3-step $+I_{\mathrm{DC}}/H_{\mathrm{FL}}$ write + $\Delta V_{\mathrm{chir}}(H_y) = 2 V_{\mathrm{OFT}}(H_y)$ | Multilayer FVM charge + dynamic-RL `InterfaceCppSTT` + cuFFT pillar Oersted + projected `0950` FL | Exact RT0/OE-F1/OE-F2 pillar Oersted + `0950` `SolvedAntennaDrive` + broken-$H^1$ Robin transport | Thermal core-reversal reliability margin check ($T = 300\;\mathrm{K}$) |
| **B5** (`Granular pinning`) | Voronoi `NiFe` vs amorphous `CoFeSiB`, $E_{\mathrm{core}}(r_{\mathrm{ap}}=16\;\mathrm{nm})$, $P_{\mathrm{rf}}^t$ | M3.2 + M3.3 (`Voronoi`/`Sampled`, moving-aperture $E_{\mathrm{core}}$ at $T=0$ & $300\;\mathrm{K}$, fixed-step Heun FDT) | M3.2 + M3.3 (`Voronoi`/`Sampled` `Ku1`/`AnisotropyAxis`, variational DG0 $W_i$, moving-aperture $E_{\mathrm{core}}$ at $T=0$ & $300\;\mathrm{K}$) | **M3.2 ($T=0$) + M3.3 ($T=300\;\mathrm{K}$):** Boltzmann FDT ($R \in [0.9987, 1.0206]$), Voronoi pinning & Prism6 MTJ thermal parity across all 4 lanes (M3.4 UI sweeps & release receipts pending) |
| **B6** (`R(I)` & Rectenna) | BDR $g_{\mathrm{chord}}(V)$, breakdown abort $\eta_{\mathrm{bd}} \ge 1$, `series_rectenna` $V_{\mathrm{rec}}(f)$ | Native stage-coupled C++/CUDA `circuit_network` DAE + nonlinear Newton FVM tunnel solve | Native stage-coupled FEM CPU/GPU `circuit_network` DAE + Newton broken-$H^1$ Robin solve | Full Control Room API v2 `iv-sweep` & `rf-frequency-sweep` interactive parity |

### Material Lane-Specific Discretization Differences
- **FDM CPU vs FDM GPU:** Identical variable-$dz$ finite-volume stencils (`fdm_charge_multilayer_fv_tunnel.v1`) and shifted Newell demag kernels (`crates/fullmag-fdm-demag` vs `backends/fdm/gpu/cuda/demag/multilayer_convolution.cu`); GPU executes the $4\times 4$ circuit DAE and segmented electrical/vortex reductions strictly device-resident with zero per-stage host transfers.
- **FEM CPU vs FEM GPU:** Identical swept conical `prism6` meshes (`mixed_certificate_v3`) and broken-$H^1$ Robin SPD weak forms (`fem_charge_tunnel_broken_h1_robin.v1`); FEM CPU solves with hypre PCG+BoomerAMG (`backends/fem/cpu/mfem/transport/`), while FEM GPU solves strictly device-resident in the new `backends/fem/gpu/cuda/transport/` tree using device hypre PCG+BoomerAMG or cuDSS with zero silent CPU fallback.
- **FDM vs FEM Continuum Convergence:** On straight circular cylinders, variable-$dz$ multilayer FDM and swept-prism FEM must converge to identical observables under lateral refinement ($\Delta x, h \to 0$). On tapered conical pillars (`TEM Fig. 15a`), FEM frustum geometry serves as the geometric reference oracle for validating FDM staircase/sub-cell boundary error.

(implementation-mapping)=
## 9. Implementation Mapping and Qualification Infrastructure

Existing repository components form the baseline onto which Milestones 1–3 build (per `docs/architecture/backend-golden-masterplan.md`, all production physics stays in `backends/fdm/` and `backends/fem/`, leaving `crates/fullmag-engine/` strictly as CPU reference oracle and `crates/fullmag-runner/` as orchestration/artifact/provenance owner):

| Qualification Component | Existing Repository Anchor (`HEAD 29fbab9b9b`) | Required Milestone Extension |
| :--- | :--- | :--- |
| **Stage-first scenario DSL** | `packages/fullmag-py/src/fullmag/world.py::class StudyStagesBuilder` | Add `add_iv_sweep`, `add_rf_frequency_sweep`, `add_bias_current_sweep`, and electrical hysteresis flags (M1) |
| **Interlayer exchange registry** | `packages/fullmag-py/src/fullmag/model/couplings.py::class CouplingRegistry` | Generalize `surface_selector` beyond box faces and unlock planner admission (M1/M2) |
| **Vortex preset sign alignment** | `packages/fullmag-py/src/fullmag/init/preset_eval_v2.py::_vortex` | Already matches INL $C = +1$ (CW from bottom); preserve unchanged |
| **Hysteresis runner record** | `crates/fullmag-runner/src/hysteresis.rs::HysteresisPoint` | Add optional electrical $(R, G, V, I, \mathrm{TMR})$ and per-layer $\langle\mathbf{m}_l\rangle$ fields (M1) |
| **Quantity registry** | `crates/fullmag-quantities/src/id.rs::QuantityId` | Add 13 MTJ electrical, spin-diode, and online vortex `QuantityId` variants (M1) |
| **Offline vortex & spectral helpers** | `packages/fullmag-py/src/fullmag/analysis/{vortex.py, vortex_fit.py, spectrum.py, fitting.py, stno_report.py}` | Fix $+m_z$ polarity bias in `track_vortex_core`; add `compute_spatial_fft_mode_map` & `compute_core_local_energy` (M1/M3) |
| **Planner legality gates** | `crates/fullmag-plan/src/{fdm.rs, validate.rs, spin_transport.rs}` | Lift fail-closed guards strictly per-lane as native M1/M2/M3 gates pass |
| **Multilayer demag & swept mesh** | `crates/fullmag-fdm-demag/src/shifted_kernel.rs::compute_shifted_kernel_pair`, `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py::classify_sweepability` | Pair shifted Newell demag with full multilayer RHS (M1); add frustum `Cone` sweeping + `mixed_certificate_v3` (M2) |

(validation)=
## 10. Quantitative Qualification Tables and Pass/Fail Acceptance Criteria

### 10.1 Master Pass/Fail Tolerance Matrix (Benchmarks B1–B6)

| Benchmark | Experimental INL `VPW34-TJ8562` Anchor | Analytical / Oracle Gate | CPU↔GPU Parity $\delta_{\mathrm{CG}}$ | FDM↔FEM Parity $\delta_{\mathrm{CF}}$ | Experimental Calibration Envelope | Milestone Gate |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **B1: SAF VSM Spin-Flop** | $B_{\mathrm{SF},+} \in [+100, +150]\;\mathrm{mT}$; $B_{\mathrm{SF},-} \approx -450\;\mathrm{mT}$; $B_{\mathrm{sat}}^{\mathrm{HA}} \approx \pm 800\;\mathrm{mT}$ (Fig. 1) | Matches `eq-1050-saf-spinflop-inversion` within $\le 1.0\%$ in macrospin thin-film limit; zero-field SAF moment compensation check | $\le 10^{-8}$ (FP64) | $\le 2.0\%$ on $B_{\mathrm{SF},\pm}, B_{\mathrm{sat}}^{\mathrm{HA}}$ | Reproduces $B_{\mathrm{SF},+} \in [100, 150]\;\mathrm{mT}$, $B_{\mathrm{SF},-} \in [-470, -430]\;\mathrm{mT}$, $B_{\mathrm{sat}}^{\mathrm{HA}} \in [750, 850]\;\mathrm{mT}$ | M1 (FDM), M2 (FEM) |
| **B2: $R(H_y)$ & $d$-Scaling** | $d = 400\text{–}1000\;\mathrm{nm}$ $R_P, R_{AP}, H_{\mathrm{exp}} \approx 50\text{–}60\;\mathrm{mT}$ (Fig. 39); statistical $R(0)$ $d = 200\text{–}1000\;\mathrm{nm}$ (Fig. 41); $>100\%$ TMR | Exact $g(\theta)$ linear-in-$\cos\theta$ check (catches $>25\%$ $R(\theta)$ error); 4T $V_{\mathrm{sense}}/I$ invariant to $R_s$ within $10^{-12}$; flux balance $\le 10^{-10}$ | $\le 10^{-8}$ on $R(0), R_P, R_{AP}, H_{\mathrm{exp}}$ | $\le 3.0\%$ on straight cylinders; tapered `Cone` FEM oracle bounds FDM voxelization | Matches Fig. 41 $R_{\mathrm{2T}}(d)$ curve with single $(RA)_{\mathrm{eff}}, R_s, \Delta d_{\mathrm{etch}}$ fit ($\le 15\%$ across $d = 200\text{–}1000\;\mathrm{nm}$) and $H_{\mathrm{exp}} \in [45, 65]\;\mathrm{mT}$ | M1 (FDM), M2 (FEM) |
| **B3: Gyrotropic & GHz Modes** | $f_0(d)$: $730\;\mathrm{MHz}$ ($200\;\mathrm{nm}$) $\to 355\;\mathrm{MHz}$ ($1000\;\mathrm{nm}$) (Fig. 41); 10 GHz modes $4.95\text{–}9.0\;\mathrm{GHz}$ (Fig. 24) | FEM `Full2x2` modal eigenvalues match time-domain 2D spatial FFT peak frequencies within $\le 2.0\%$; exact $\pm 2\pi$ azimuthal phase winding (CCW vs CW) and $180^\circ$ edge phase | $\le 10^{-6}$ on $f_0, f_k$ | $\le 3.0\%$ on $f_0(d)$ across $d = 200\text{–}1000\;\mathrm{nm}$ | Matches monotonic $f_0(d)$ curve across all 8 delivered diameters within $\le 10\%$ for one shared calibrated $(M_s, A_{\mathrm{ex}})$ pair | M1 (FDM FFT), M2 (FEM `Full2x2`+FFT) |
| **B4: Chirality & OFT/STT Parity** | 3-step $I_{\mathrm{DC}} = \pm 5\;\mathrm{mA}, H_{\mathrm{FL}} = 104\;\mathrm{Oe} \to C = \pm 1$ (Fig. 27); $\Delta V_{\mathrm{chir}}(0) = 0 \to >2\;\mathrm{mV}$ at $39\;\mathrm{Oe}$ (Fig. 29); $|H_\perp| \approx 200\;\mathrm{mT}$ switch (Fig. 26) | $100\%$ deterministic $C = \mathrm{sgn}(I_{\mathrm{DC}})$ ($C=+1$ CW from bottom); zero-stray-field centered-core $|\Delta V_{\mathrm{chir}}(0)| < 1\;\mu\mathrm{V}$; linear scaling with $J_{\mathrm{RF}}$ ($R^2 \ge 0.99$) | $\le 10^{-7}$ on $V_{\mathrm{rec}}$; identical discrete $(P, C)$ | $\le 4.0\%$ on $\Delta V_{\mathrm{chir}}(H_y)$ slope | Reproduces sign inversion $V_{\mathrm{rec}}(+1) \leftrightarrow V_{\mathrm{rec}}(-1)$ and monotonic $\Delta V_{\mathrm{chir}}(H_y)$ from $0$ to $\ge 2\;\mathrm{mV}$ at $3.9\;\mathrm{mT}$ | M1 (FDM), M2 (FEM) |
| **B5: Granular Pinning & $P_{\mathrm{rf}}^t$** | Staircase $R(H_y)$ in $[-8, +8]\;\mathrm{mT}$ (Fig. 30); $E_{\mathrm{core}}$ wells $0.05\text{–}0.10\;\mathrm{aJ}$ ($r_{\mathrm{ap}}=16\;\mathrm{nm}$, Fig. 32); PM $0.5\text{–}2.2\;\mathrm{GHz}$ vs GM $120\text{–}150\;\mathrm{MHz}$ (Fig. 31); `CoFeSiB` $X=6\to 80\;\mathrm{nm}$ lowers $P_{\mathrm{rf}}^t$ by $\sim 10^3\times$ to $\le 100\;\mathrm{nW}$ (Fig. 35) | Synthetic Gaussian pinning well recovery $\Delta E_{\mathrm{pin}}$ within $\le 2.0\%$; identical deterministic Voronoi realization digest (`voronoi_realization_sha256`) across lanes; fluctuation-dissipation variance check ($T=300\;\mathrm{K}$) | $\le 10^{-6}$ deterministic $T=0$; statistically equivalent ensemble at $T=300\;\mathrm{K}$ | $\le 5.0\%$ on $E_{\mathrm{core}}$ barrier depth & mean $f_{\mathrm{PM}}$ | Reproduces Barkhausen steps in `NiFe`, PM$\to$GM jump across $P_{\mathrm{rf}}^t$, and $\ge 10^2\text{–}10^3\times$ lower $P_{\mathrm{rf}}^t$ in $80\;\mathrm{nm}$ amorphous `CoFeSiB` | M3 (all 4 lanes) |
| **B6: $R(I)$, Breakdown & Rectenna** | Thin MgO ($62\;\Omega$, drop $-4.75\;\mathrm{mA}$, rupture $-6\;\mathrm{mA}$); intermediate MgO ($1050\to 580\;\Omega$, rupture $-1.6\;\mathrm{mA}$, $|V_{\mathrm{BD}}| \sim 1\;\mathrm{V}$, Fig. 20); rectenna $P_{\mathrm{rf}} = -20\;\mathrm{dBm}$ anti-Lorentzian $V_{\mathrm{rec}}(f)$ (Fig. 40) | BDR chord vs diff regression ($1/32, 3/128$ exact); RLC bias-tee $\Gamma(\omega)$ match $\le 10^{-4}$; lock-in quadrature error $\le 10^{-11}$; clean fail-closed abort when $\eta_{\mathrm{bd}} \ge 0.95$; series rectenna boost vs isolated 2T | $\le 10^{-8}$ on $R(I), V_{\mathrm{rec}}, \mathcal{S}$; identical breakdown stop step | $\le 3.0\%$ on $V_{\mathrm{rec}}(f)$ peak & $\mathcal{S}$ | Reproduces $R(I)$ roll-off slope, $|V_{\mathrm{BD}}| \approx 0.9\text{–}1.0\;\mathrm{V}$ rupture cutoff, and anti-Lorentzian gyrotropic peak at $P_{\mathrm{rf}} = -20\;\mathrm{dBm}$ | M1 (FDM), M2 (FEM), M3 (UI parity) |

### 10.2 Experimental Diameter-Sweep Reference Anchors (INL `VPW34-TJ8562` Figs. 39 & 41)

| Mask Pattern | Diameter $d$ ($\mathrm{nm}$) | Aspect Ratio $\beta = L/R$ ($L = 80\;\mathrm{nm}$) | Statistical $R(0)$ Fig. 41 ($\Omega$) | Single-Device Fig. 39 $(R_P, R_{AP}, H_{\mathrm{exp}})$ | Measured Gyrotropic $f_0$ Fig. 41 ($\mathrm{MHz}$) | Thin-Disk $f_0^{\mathrm{thin}}$ ($M_s = 500\;\mathrm{kA\,m^{-1}}$, $\mathrm{MHz}$) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `P1` | $100$ | $1.60$ | Vortex/C-state bistable | Bistable hysteresis regime | Bistable / high-$f$ check | $4980$ (invalid) |
| `P2` | $200$ | $0.80$ | $\approx 1430$ | Strong hysteresis wings | $\approx 730$ | $2490$ ($3.4\times$ error) |
| `P3` | $250$ | $0.64$ | $\approx 870$ | Intermediate hysteresis | $\approx 675$ | $1992$ |
| `P4/P5` | $300$ | $0.53$ | $\approx 560$ | Intermediate hysteresis | $\approx 670$ | $1660$ |
| `P6` | $350$ | $0.46$ | $\approx 410$ | Intermediate hysteresis | $\approx 685$ | $1423$ |
| `P7` | $400$ | $0.40$ | $\approx 290$ | $(1200, 2650\;\Omega, \pm 60\;\mathrm{mT})$\* | $\approx 615$ | $1245$ |
| `P8` | $600$ | $0.27$ | $\approx 145$ | $(155, 415\;\Omega, \pm 55\;\mathrm{mT})$ | $\approx 470$ | $830$ |
| `P9` | $800$ | $0.20$ | $\approx 100$ | $(68, 155\;\Omega, \pm 50\;\mathrm{mT})$ | $\approx 405$ | $623$ |
| `P10` | $1000$ | $0.16$ | $\approx 80$ | $(35, 82\;\Omega, \pm 50\;\mathrm{mT})$ | $\approx 355$ | $498$ ($\to 354$ w/ $F_1(\beta)$) |

*\*Note: Individual `d = 400 nm` device in INL Fig. 39 exhibits elevated resistance relative to the wafer statistical median in Fig. 41 ($290\;\Omega$), illustrating device-to-device etch narrowing and barrier-area variance; B2 calibrates against the Fig. 41 median curve while validating individual-device TMR ($>100\text{–}180\%$) and expulsion fields.*

### 10.3 High-Frequency GHz Eigenmode Reference Anchors (Benchmark B3, INL Fig. 24)

| Regime | Static Bias $H_y$ ($\mathrm{mT}$) | Mode Index & Character (INL Fig. 24) | Reference Frequency ($\mathrm{GHz}$) | Mandatory 2D Spatial FFT Phase Signature |
| :--- | :--- | :--- | :--- | :--- |
| **Azimuthal (centered)** | $0$ | Mode 1 (CCW, $m=+1$), Mode 2 (CW, $m=-1$), Mode 3 (radial+azimuthal) | $5.5$, $6.3$, $9.0$ | $+2\pi$ CCW winding (Mode 1) vs $-2\pi$ CW winding (Mode 2); radial node ring (Mode 3) |
| **Hybrid (displaced)** | $12$ | Mode 4 (CCW), Mode 5 (CW), Modes 6–8 (4/6/8 standing antinodes), Mode 9 (hybrid radial) | $5.3, 5.6, 6.1, 6.8, 7.5, 8.3$ | Distinct $4, 6, 8$ spatial antinodes along compressed/expanded disk sectors |
| **Edge (near expulsion)** | $24$ | Mode 10 (localized standing edge mode) | $4.95$ | Amplitude confined to upper/lower edges oscillating $180^\circ$ ($\pi\;\mathrm{rad}$) out of phase |

(limitations)=
## 11. Limitations

- **Milestone 1, 2 & Milestone 3.1/3.2/3.3 development-build verification vs managed release receipts:** Milestone 1 (FDM CPU/GPU B1–B4, B6), Milestone 2 (FEM CPU/GPU B1 SAF, B2 broken-$H^1$ transport, B3 cylinder/cone `Full2x2` & cuDSS eigenmodes, B4 tapered-cone chirality/rectenna parity, and B6 BDR breakdown/sweeps on RTX 3080), Milestone 3.1 (`SolvedAntennaDrive`, `Formulation 2B`, Tier-2 Valet–Fert), Milestone 3.2 (`Voronoi`/`Sampled` spatial materials and 4-lane moving-aperture $E_{\mathrm{core}}$ at $T=0$ in `mtj_m3_2*`), and Milestone 3.3 (4-lane FP64 fixed-step Heun thermal sLLG, `CAP-THERM-GPU-001` dynamic fixed-step resolution, Boltzmann equipartition FDT, and B5 300 K Voronoi + Prism6 MTJ parity in `mtj_m3_3*` on RTX 3080) pass development-build contract suites. However, Control Room API v2 wiring (`mtj-authoring-parameter-parity-v1.json`, full interactive `iv-sweep`/`rf-frequency-sweep`/2D FFT overlays, Milestone 3.4) and **formal source-bound managed release qualification receipts** remain pending (all capability rows stay `validation_state = "unvalidated"` until managed release receipts are recorded).
- **Uncharacterized experimental wafer unknowns:** The INL report does not specify the exact ion-mill sidewall angle in TEM Fig. 15a, the exact de-embedded pad/Si-substrate parasitic network $(C_p, R_p)$ above $1\;\mathrm{GHz}$, or an independent room-temperature $A_{\mathrm{ex}}$ measurement for `VPW34` amorphous `CoFeSiB`. Accordingly, experimental envelope comparisons in B2, B3, and B6 allow one shared global parameter calibration across all 8 diameters rather than per-diameter retuning.
- **Single-vortex core-tracking boundary in B4/B5:** During high-field polarity reversal ($|H_\perp| \approx 200\;\mathrm{mT}$) involving transient vortex–antivortex pair creation, `VortexCoreState` flags `multi_core_detected` until the final single-vortex state settles.
- **Dielectric breakdown modeling scope in B6:** `mtj_tunnel_barrier.v1` enforces deterministic voltage/field rupture guardrails ($\eta_{\mathrm{bd}} \ge 1$) and static pinhole overlays, rather than stochastic time-dependent dielectric breakdown (TDDB) defect-percolation kinetics or coupled 3D transient heat diffusion.

(scientific-bibliography)=
## 12. Scientific Bibliography

1. A. A. Thiele, *"Steady-State Motion of Magnetic Domains"*, *Phys. Rev. Lett.* **30**, 230–233 (1973). DOI: [`10.1103/PhysRevLett.30.230`](https://doi.org/10.1103/PhysRevLett.30.230)
2. K. Yu. Guslienko, B. A. Ivanov, V. Novosad, Y. Otani, H. Shima, and K. Fukamichi, *"Eigenfrequencies of vortex state excitations in magnetic submicron-size disks"*, *J. Appl. Phys.* **91**, 8037 (2002). DOI: [`10.1063/1.1450816`](https://doi.org/10.1063/1.1450816)
3. A. Dussaux, A. V. Khvalkovskiy, P. Bortolotti, J. Grollier, V. Cros, and A. Fert, *"Field dependence of spin-transfer-induced vortex dynamics in the nonlinear regime"*, *Phys. Rev. B* **86**, 014402 (2012). DOI: [`10.1103/PhysRevB.86.014402`](https://doi.org/10.1103/PhysRevB.86.014402)
4. K. Yu. Guslienko, A. N. Slavin, V. Tiberkevich, and S.-K. Kim, *"Dynamic Origin of Azimuthal Modes Splitting in Vortex-State Magnetic Dots"*, *Phys. Rev. Lett.* **101**, 247203 (2008). DOI: [`10.1103/PhysRevLett.101.247203`](https://doi.org/10.1103/PhysRevLett.101.247203)
5. A. S. Jenkins, L. San Emeterio Alvarez, S. Menshawy, P. Bortolotti, V. Cros, P. P. Freitas, and R. Ferreira, *"Electrical characterisation of higher order spin wave modes in vortex-based magnetic tunnel junctions"*, *Commun. Phys.* **4**, 107 (2021). DOI: [`10.1038/s42005-021-00614-3`](https://doi.org/10.1038/s42005-021-00614-3)
6. A. S. Jenkins, L. Martins, L. C. Benetti, A. Schulman, P. Anacleto, M. S. Claro, I. Caha, F. L. Deepak, E. Paz, and R. Ferreira, *"The impact of local pinning sites in magnetic tunnel junctions with non-homogeneous free layers"*, *Commun. Mater.* **5** (2024). DOI: [`10.1038/s43246-023-00423-x`](https://doi.org/10.1038/s43246-023-00423-x)
7. L. Martins, A. S. Jenkins, L. S. E. Alvarez, J. Borme, T. Böhnert, J. Ventura, P. P. Freitas, and R. Ferreira, *"Non-volatile artificial synapse based on a vortex nano-oscillator"*, *Sci. Rep.* **11**, 16094 (2021). DOI: [`10.1038/s41598-021-95569-4`](https://doi.org/10.1038/s41598-021-95569-4)
8. A. S. Jenkins, R. Lebrun, E. Grimaldi, S. Tsunegi, P. Bortolotti, H. Kubota, K. Yakushiji, A. Fukushima, G. de Loubens, O. Klein, S. Yuasa, and V. Cros, *"Spin-torque resonant expulsion of the vortex core for an efficient radiofrequency detection scheme"*, *Nature Nanotechnology* **11**, 360–364 (2016). DOI: [`10.1038/nnano.2015.295`](https://doi.org/10.1038/nnano.2015.295)
9. W. F. Brinkman, R. C. Dynes, and J. M. Rowell, *"Tunneling Conductance of Asymmetrical Barriers"*, *J. Appl. Phys.* **41**, 1915 (1970). DOI: [`10.1063/1.1659141`](https://doi.org/10.1063/1.1659141)
10. S. Amara-Dababi, R. C. Sousa, M. Chshiev, H. Béa, J. Alvarez-Hérault, L. Lombard, I. L. Prejbeanu, K. Mackay, and B. Dieny, *"Charge trapping-detrapping mechanism of barrier breakdown in MgO magnetic tunnel junctions"*, *Appl. Phys. Lett.* **99**, 083501 (2011). DOI: [`10.1063/1.3615654`](https://doi.org/10.1063/1.3615654)
11. J. C. Sankey, Y.-T. Cui, J. Z. Sun, J. C. Slonczewski, R. A. Buhrman, and D. C. Ralph, *"Measurement of the spin-transfer-torque vector in magnetic tunnel junctions"*, *Nature Physics* **4**, 67–71 (2008). DOI: [`10.1038/nphys783`](https://doi.org/10.1038/nphys783)
12. H. Kubota, A. Fukushima, K. Yakushiji, T. Nagahama, S. Yuasa, K. Ando, H. Maehara, Y. Nagamine, K. Tsunekawa, D. D. Djayaprawira, N. Watanabe, and Y. Suzuki, *"Quantitative measurement of voltage dependence of spin-transfer torque in MgO-based magnetic tunnel junctions"*, *Nature Physics* **4**, 37–41 (2008). DOI: [`10.1038/nphys784`](https://doi.org/10.1038/nphys784)
13. E. Albisetti et al., *"Temperature Dependence of the Magnetic Properties of IrMn/CoFeB/Ru/CoFeB Exchange Biased Synthetic Antiferromagnets"*, *Materials* **13**(2), 387 (2020). DOI: [`10.3390/ma13020387`](https://doi.org/10.3390/ma13020387)
14. A. A. Tulapurkar, Y. Suzuki, A. Fukushima, H. Kubota, H. Maehara, K. Tsunekawa, D. D. Djayaprawira, N. Watanabe, and S. Yuasa, *"Spin-torque diode effect in magnetic tunnel junctions"*, *Nature* **438**, 339–342 (2005). DOI: [`10.1038/nature04207`](https://doi.org/10.1038/nature04207)
15. M. Stebliy, A. S. Jenkins, L. Benetti, E. Paz, and R. Ferreira, *"Non-Volatile Analog Control and Reconfiguration of a Vortex Nano-Oscillator Frequency"*, *Adv. Funct. Mater.* **34**(40), 2405776 (2024). DOI: [`10.1002/adfm.202405776`](https://doi.org/10.1002/adfm.202405776)

(source-code-index)=
## 13. Source-Code and Contract Anchor Index

| Source ID | Repository Path | Symbol / Anchor | Responsibility | Lane | Evidence Status |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `src-b1-contract` | `docs/physics/1050-inl-vpw34-tj8562-vortex-mtj-validation-suite.md` | `DOC-ANCHOR:mtj-1050-b1-saf-spinflop` | Normative B1 SAF VSM asymmetric spin-flop inversion and pass/fail gate | All 4 lanes | `planned_contract` |
| `src-b2-contract` | `docs/physics/1050-inl-vpw34-tj8562-vortex-mtj-validation-suite.md` | `DOC-ANCHOR:mtj-1050-b2-rh-transfer-curves` | Normative B2 $R(H_y)$ transfer curve and diameter scaling gate | All 4 lanes | `planned_contract` |
| `src-b3-contract` | `docs/physics/1050-inl-vpw34-tj8562-vortex-mtj-validation-suite.md` | `DOC-ANCHOR:mtj-1050-b3-gyrotropic-ghz-eigenmodes` | Normative B3 gyrotropic finite-$\beta$ and GHz eigenmode spectroscopy gate | All 4 lanes | `planned_contract` |
| `src-b4-contract` | `docs/physics/1050-inl-vpw34-tj8562-vortex-mtj-validation-suite.md` | `DOC-ANCHOR:mtj-1050-b4-chirality-oft-stt-symmetry` | Normative B4 3-step chirality control and OFT/STT parity gate | All 4 lanes | `planned_contract` |
| `src-b5-contract` | `docs/physics/1050-inl-vpw34-tj8562-vortex-mtj-validation-suite.md` | `DOC-ANCHOR:mtj-1050-b5-granular-pinning-threshold` | Normative B5 Voronoi pinning staircases, $E_{\mathrm{core}}$, and $P_{\mathrm{rf}}^t$ gate | All 4 lanes | `planned_contract` |
| `src-b6-contract` | `docs/physics/1050-inl-vpw34-tj8562-vortex-mtj-validation-suite.md` | `DOC-ANCHOR:mtj-1050-b6-iv-breakdown-rectenna` | Normative B6 BDR $R(I)$, breakdown abort, and series rectenna gate | All 4 lanes | `planned_contract` |
| `src-parity-contract` | `docs/physics/1050-inl-vpw34-tj8562-vortex-mtj-validation-suite.md` | `DOC-ANCHOR:mtj-1050-four-lane-parity-contract` | Normative CPU↔GPU and FDM↔FEM relative parity definitions | All 4 lanes | `planned_contract` |
| `src-vortex-track` | `packages/fullmag-py/src/fullmag/analysis/vortex.py` | `track_vortex_core` | Existing offline vortex core tracker (baseline to fix $+m_z$-first bias) | Offline Python | `source_implemented` |
| `src-vortex-subpixel` | `packages/fullmag-py/src/fullmag/analysis/vortex_fit.py` | `track_vortex_core_subpixel` | Existing subpixel vortex core position refinement | Offline Python | `source_implemented` |
| `src-orbit-metrics` | `packages/fullmag-py/src/fullmag/analysis/vortex_fit.py` | `compute_orbit_metrics` | Existing orbital radius, ellipticity, and gyrotropic frequency analyzer | Offline Python | `source_implemented` |
| `src-fft-trace` | `packages/fullmag-py/src/fullmag/analysis/spectrum.py` | `fft_from_trace` | Existing 1D trace FFT utility (baseline for 2D spatial FFT extension) | Offline Python | `source_implemented` |
| `src-psd-trace` | `packages/fullmag-py/src/fullmag/analysis/spectrum.py` | `psd_from_trace` | Existing one-sided power spectral density estimator | Offline Python | `source_implemented` |
| `src-fit-lorentzian` | `packages/fullmag-py/src/fullmag/analysis/fitting.py` | `fit_lorentzian_linewidth` | Existing least-squares Lorentzian linewidth fitter for spectral peaks | Offline Python | `source_implemented` |
| `src-stno-report` | `packages/fullmag-py/src/fullmag/analysis/stno_report.py` | `analyze_stno_artifacts` | Existing STNO artifact report pipeline | Offline Python | `source_implemented` |
| `src-vortex-preset` | `packages/fullmag-py/src/fullmag/init/preset_eval_v2.py` | `_vortex` | Canonical vortex texture preset verifying `circulation=+1` = CW from bottom | Shared Python | `source_implemented` |
| `src-stages-builder` | `packages/fullmag-py/src/fullmag/world.py` | `class StudyStagesBuilder` | Stage-first Python study builder (`add_relax`, `add_run`, `add_hysteresis_sweep`, `add_eigenmodes`) | Shared Python | `source_implemented` |
| `src-coupling-registry` | `packages/fullmag-py/src/fullmag/model/couplings.py` | `class CouplingRegistry` | Existing Python interlayer/RKKY coupling registry (`J1`, `J2`) | Shared Python | `source_implemented` |
| `src-hysteresis-point` | `crates/fullmag-runner/src/hysteresis.rs` | `HysteresisPoint` | Existing magnetic hysteresis output record (target for electrical/per-layer fields) | Shared Runner | `source_implemented` |
| `src-quantity-id` | `crates/fullmag-quantities/src/id.rs` | `QuantityId` | Frozen observable wire-ID registry (target for 13 MTJ/vortex additions) | Shared IR/API | `source_implemented` |
| `src-fdm-multilayer-plan` | `crates/fullmag-plan/src/fdm.rs` | `plan_fdm_multilayer` | Existing multilayer FDM planner fail-closed guard (M1 unlock point) | FDM CPU/GPU | `source_implemented` |
| `src-validate-coupling` | `crates/fullmag-plan/src/validate.rs` | `region_coupling_is_executable_for_backend` | Existing fail-closed guard rejecting `Rkky`/`InterlayerExchange` on all 4 lanes | Shared Planner | `source_implemented` |
| `src-fem-transport-plan` | `crates/fullmag-plan/src/spin_transport.rs` | `resolve_m1_fem_spin_transport` | Existing FEM transport planner rejecting broken-$H^1$ and FEM GPU | FEM CPU/GPU | `source_implemented` |
| `src-shifted-kernel` | `crates/fullmag-fdm-demag/src/shifted_kernel.rs` | `compute_shifted_kernel_pair` | Variable-$dz$ multilayer FDM shifted Newell demagnetization kernel (`0421`) | FDM CPU/GPU | `source_implemented` |
| `src-gmsh-swept` | `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py` | `classify_sweepability` | FEM swept-prism classifier supporting straight and conical frustum `Cone` meshes (`mixed_certificate_v3`) | FEM CPU/GPU | `source_implemented` |
| `test-fem-m21-b1-saf` | `crates/fullmag-runner/tests/mtj_m2_1_b1_fem_saf.rs` | `cuda_fem_b1_saf_rk4_and_pgbb_match_cpu_within_1e_8_with_zero_warm_transfers` | M2.1 FEM CPU/GPU SAF B1 asymmetric spin-flop and zero warm-step H2D/D2H parity gate | FEM CPU/GPU | `contract_test` |
| `test-fem-m21-b3-eigen` | `crates/fullmag-runner/tests/mtj_m2_1_b3_fem_eigen.rs` | `b3_gpu_cudss_hermitian_vs_general_cpu_parity_and_non_hermitian_stt_polarity` | M2.1/M2.2e B3 FEM CUDA cuDSS Hermitian/general vs CPU eigenmode parity gate | FEM CPU/GPU | `contract_test` |
| `test-fem-m22e-b2` | `crates/fullmag-runner/tests/mtj_m2_2e_fem_gpu_parity.rs` | `fem_gpu_time_evolution_linear_and_nonlinear_bdr_vcma_stt_split_demag_parity` | M2.2e B2/B6 linear & nonlinear BDR, VCMA, STT, and split-interface demag CPU/GPU parity gate | FEM GPU | `contract_test` |
| `test-fem-m22e-b4` | `crates/fullmag-runner/tests/mtj_m2_2e_fem_gpu_parity.rs` | `fem_gpu_tapered_cone_vortex_b4_chirality_and_rectenna_parity` | M2.2e B4 tapered-cone `C = +1/-1` chirality and `SeriesRectenna` CPU/GPU parity gate | FEM GPU | `contract_test` |
| `test-fem-m22e-b6` | `crates/fullmag-runner/tests/mtj_m2_2e_fem_gpu_parity.rs` | `fem_gpu_iv_bias_rf_sweeps_parity` | M2.2e B6 `IvSweep`, `BiasCurrentSweep`, `RfFrequencySweep`, and breakdown CPU/GPU parity gate | FEM GPU | `contract_test` |
| `test-b5-m32a-fem-voronoi` | `crates/fullmag-runner/tests/mtj_m3_2a_voronoi_fem_smoke.rs` | `fem_voronoi_granular_cpu_gpu_parity_and_provenance` | M3.2a FEM CPU/GPU `Voronoi` granular spatial-field parity and provenance gate | FEM CPU/GPU | `contract_test` |
| `test-b5-m32b-fdm-voronoi` | `crates/fullmag-runner/tests/mtj_m3_2b_fdm_voronoi_parity.rs` | `fdm_multilayer_mtj_voronoi_and_sampled_fp64_cpu_cuda_parity` | M3.2b variable-$dz$ multilayer FDM CPU/CUDA `Voronoi` and `Sampled` FP64 parity gate | FDM CPU/GPU | `contract_test` |
| `test-b5-m32c-vortex-energy` | `crates/fullmag-runner/tests/mtj_m3_2c_b5_voronoi_vortex_energy.rs` | `b5_t0_standalone_voronoi_vortex_4lane_core_energy_parity` | M3.2c B5 ($T=0$) 4-lane `Voronoi` moving-aperture $E_{\mathrm{core}}$ parity gate | All 4 lanes | `contract_test` |
| `test-b5-m33b-fdm-thermal` | `crates/fullmag-runner/tests/mtj_m3_3b_multilayer_fdm_thermal.rs` | `m3_3b_multilayer_fdt_variance_scaling_across_dz_and_heterogeneity_cpu_and_gpu` | M3.3b variable-$\Delta z_l$ and heterogeneous $(M_s,\alpha)$ multilayer FDM FDT variance gate | FDM CPU/GPU | `contract_test` |
| `test-b5-m33c-4lane-fdt` | `crates/fullmag-runner/tests/mtj_m3_3c_four_lane_thermal_fdt_b5.rs` | `four_lane_boltzmann_equipartition_fdt_replay_and_system_entropy` | M3.3c 4-lane Boltzmann equipartition FDT, fixed-seed replay, and `SystemEntropy` provenance gate | All 4 lanes | `contract_test` |
| `test-b5-m33c-b5-300k` | `crates/fullmag-runner/tests/mtj_m3_3c_four_lane_thermal_fdt_b5.rs` | `four_lane_b5_voronoi_vortex_thermal_300k_and_prism6_mtj_parity` | M3.3c B5 ($300\;\mathrm{K}$) 4-lane `Voronoi` vortex + Prism6 MTJ thermal parity gate | All 4 lanes | `contract_test` |
