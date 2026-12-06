# MTJ Tunnel-Barrier Coupled 3D Charge and Spin Transport

- **Status:** Draft — implementation-blocking normative physics contract (Phase 2 MTJ specification)
- **Owners:** Fullmag core
- **Last updated:** 2026-12-04
- **Related physics notes:** `docs/physics/llg_conventions.md`, `docs/physics/0960-spin-torque-sign-units-and-prescribed-sot.md`, `docs/physics/0970-spin-hall-drift-diffusion-transport.md`, `docs/physics/0980-dynamic-current-and-oersted-coupling.md`, `docs/physics/0981-fem-oet0-sparse-kkt.md`, `docs/physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md`, `docs/physics/1030-mtj-lumped-external-circuit-bias-tee-and-rectenna-coupling.md`, `docs/physics/1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md`, `docs/physics/1050-inl-vpw34-tj8562-vortex-mtj-validation-suite.md`
- **Related ADRs and specs:** `docs/adr/0088-mtj-tunnel-barrier-and-multilayer-interface-architecture.md`, `docs/specs/mtj-dynamics-runtime-contract-v1.md`, `docs/specs/spin-transport-runtime-contract-v1.md`, `docs/architecture/backend-golden-masterplan.md`
- **Formula versions:** `tunnel_barrier_bdr_torkance.fullmag.v1`, `slonczewski_interface_flux.v1`, `mtj_drift_diffusion_tunnel.fullmag.v1`
- **Operator versions:** `fem_charge_tunnel_broken_h1_robin.v1`, `fem_charge_spin_broken_h1_mortar.v1`, `fdm_charge_multilayer_fv_tunnel.v1`, `fem_charge_tunnel_volumetric_sigma.v1`

(problem-statement)=
## 1. Problem Statement

Conventional single-body spin-transfer-torque solvers treat a Magnetic Tunnel Junction (MTJ) by injecting a spatially uniform current density $J_n$ and a fixed uniform polarizer vector $\hat{\mathbf{p}}$ uniformly across a single free layer. In real full-stack vortex-MTJs such as INL Braga `VPW34-TJ8562` ($d = 100\text{–}1000\;\mathrm{nm}$, $RA \approx 8\;\Omega\cdot\mu\mathrm{m}^2$, $\mathrm{TMR}_0 \approx 160\text{–}210\%$, composite `2.0 nm CoFe40B20 / 0.21 nm Ta / 80 nm CoFeSiB` free layer above an `IrMn / CoFe30 / Ru / CoFe40B20` SAF), that approximation fails for five physical reasons:

1. **Spatially non-uniform current crowding across magnetic vortices:** Because coherent $\Delta_1$ MgO tunneling yields $g_{\mathrm{P},0}/g_{\mathrm{AP},0} \approx 3$, the parallel lobe of a magnetic vortex draws $\sim 3\times$ higher local tunnel current density than the antiparallel lobe; in $d = 1000\;\mathrm{nm}$ pillars with high-resistivity amorphous `CoFeSiB` ($\rho \approx 130\;\mu\Omega\cdot\mathrm{cm}$), the lateral crowding number reaches $\Lambda_{\mathrm{crowd}} \approx 0.81$, producing coupled 3D potential gradients and asymmetric Oersted fields.
2. **Bias-dependent conductance and dielectric breakdown:** At finite barrier voltage $V = \Delta\Phi$, WKB barrier lowering increases conductance while inelastic magnon scattering rolls off TMR ($R_{\mathrm{AP}}: 1050\;\Omega \to 580\;\Omega$ before rupture near $|V_{\mathrm{BD}}| \approx 0.9\text{–}1.0\;\mathrm{V}$ in INL Fig. 20). Confusing Brinkman–Dynes–Rowell **differential** conductance $dJ_n/dV$ with **chord** conductance $J_n/V$ causes a $3\times$ error in quadratic $I(V)$ curvature.
3. **Bias-dependent DL and quadratic FL torkances absorbed at the MgO interface:** In MgO MTJs (Sankey et al. [8], Kubota et al. [9]), the field-like torque scales quadratically with $V$ ($b_2 V^2$) alongside linear/asymmetric DL torque ($a_1 V + a_2 V^2$), and transverse spin current is absorbed within $\lambda_J \sim 1\text{–}2\;\mathrm{nm}$ inside the **`2.0 nm CoFe40B20` interfacial layer**, not homogeneously across the `80 nm CoFeSiB` body. Furthermore, an angular-momentum-conserving reaction torque acts back on the dynamic SAF reference layer $\mathbf{m}_{\mathrm{RL}}(\mathbf{r}_s,t)$.
4. **Exact sign coherence between STT and Oersted chirality (`VPW34-TJ8562` Fig. 27):** Reconciling Fullmag `0960` (`slonczewski.fullmag.v2`) with INL Fig. 27 requires signed conventional charge current $\mathbf{J}_c$ along $\hat{\mathbf{n}}_{\mathrm{stack}} = +\hat{\mathbf{z}}$ ($\mathrm{RL} \to \mathrm{FL}$): $+I_{\mathrm{DC}}$ (electrons $\mathrm{FL} \to \mathrm{RL}$) gives $J_n > 0$, stabilizing the AP state via STT while generating Ampère Oersted field $\mathbf{H}_{\mathrm{oe}} = \frac{1}{2}J_z r\,\hat{\boldsymbol{\phi}}$ (CCW viewed from $+z$, CW viewed from bottom, nucleating chirality $C = +1$).
5. **Two-tier transport fidelity:** Tier 1 (self-consistent 3D electroquasistatic Ohm + sharp broken-$H^1$ Robin MgO jump $g(\theta,\Delta\Phi)$ + Sankey–Kubota interfacial STT + dynamic 3D Oersted) is the canonical production baseline for `VPW34-TJ8562`; Tier 2 upgrades metallic domains to full 3D Valet–Fert spin-charge drift-diffusion (`0970`) with Onsager-symmetric Brataas–Nazarov–Bauer $G^{\uparrow\downarrow}$ interfaces and tunnel-barrier spin-flux jump conditions.

This page is the canonical owner of FM/MgO/FM tunnel-barrier charge and spin transport, bias-dependent interfacial STT torkances, Tier-1/Tier-2 barrier discretizations, and self-consistent pillar Oersted coupling across all four Fullmag lanes. External lumped circuits belong to `1030`, electrical observables to `1040`, and bulk/metallic NM–FM drift-diffusion remains anchored in `0970`.

### Current Four-Lane Capability and Qualification Summary

| Solver Family | Device | Current Status | Evidence-Based Scope and Boundaries |
| :--- | :--- | :--- | :--- |
| **FDM** | **CPU** | `implemented_partial` | M1.2 multilayer variable-$dz$ FP64 FVM tunnel charge (`fdm_multilayer_fvm_robin_v1`), nonlinear BDR + $V_{1/2}$ chord conductance, dynamic-RL `InterfaceCppSTT`, and open-boundary pillar Oersted are implemented and verified (`mtj_m1_2_*`); Tier-2 drift-diffusion, FP32, and managed release receipts remain pending (`unvalidated`). |
| **FDM** | **GPU** | `implemented_partial` | M1.2 native CUDA FP64 multilayer FVM tunnel charge, `InterfaceCppSTT`, circuit DAE, and cuFFT open-boundary Oersted run device-resident with zero CPU fallback (`mtj_m1_2_*`); Tier-2 drift-diffusion, FP32, and managed release receipts remain pending (`unvalidated`). |
| **FEM** | **CPU** | `implemented_partial` | M2.2a standalone broken-$H^1$ Robin steady charge oracle (`fem_charge_tunnel_broken_h1_robin.v1`), M2.2c coupled FEM CPU FP64 `TimeEvolution` single `BrokenH1Robin` barrier on `split_coincident_pair` meshes (`TunnelBarrierRobinSession`, dynamic `BarrierVoltageView`, Dunavant-6 / DG0-$W_i$ `interface_stt`, RK45 transactional rollback), M2.2d-1 stage-coupled `ExternalCircuit` DAE (`MtjCircuitBridge`, dynamic 3D pillar + `AnalyticStrip` Oersted superposition, `mtj/electrical_final.v1.json`), and M2.2d-2 tie-reduced airbox Poisson demag (`fullmag_fem_backend_create_v6_with_mtj_ties_v1`, `PoissonRobin`/`PoissonDirichlet` on `touching_split_interface` v3 meshes), `matched_facet_pair` physical-gap Oersted closure, and persistent FEM CPU `Hysteresis`/`IvSweep`/`BiasCurrentSweep`/`RfFrequencySweep` are implemented and verified against FDM M1.2 CPU & FEM GPU. `SolvedAntennaDrive` field-line basis, `FredkinKoehler` on split interfaces, Tier-2 drift-diffusion, and managed release receipts remain fail-closed / pending (`unvalidated`). |
| **FEM** | **GPU** | `implemented_partial` | M2.2e native CUDA FP64 realization (`backends/fem/gpu/cuda/transport/{tunnel_barrier_robin_gpu.cu,interface_stt_gpu.cu,mtj_circuit_gpu_bridge.cu}`) with `cuDSS` direct + `HYPRE` BoomerAMG device Krylov, nonlinear BDR & $V_{1/2}$ damped Newton, device `BarrierVoltageView` VCMA, Dunavant-6 / DG0-$W_i$ `InterfaceCppSTT`, `MtjCircuitGpuBridge`, device Biot–Savart pillar + `AnalyticStrip` Oersted, tie-reduced split-interface airbox Poisson demag (`reduce_sparse_matrix_by_tie_classes_to_device_csr`), RK45 device rollback, and RTX 3080 parity (`mtj_m2_2e_fem_gpu_parity`) against FEM CPU with zero hot-loop compute transfers and zero silent CPU fallback; FP32, `SolvedAntennaDrive`, `FredkinKoehler` split-interface, Tier-2 drift-diffusion, and managed release receipts fail closed / remain pending (`unvalidated`). |

(governing-equations)=
## 2. Governing Equations

(mtj-1020-tunnel-charge-contract)=
### 2.1 Tier-1 Bulk Electroquasistatic Charge Transport and Sharp MgO Tunnel Jump

Inside all conducting metallic layers $\Omega_c \setminus \Gamma_{\mathrm{MgO}}$ (bottom contact, `IrMn`, `CoFe30`, `Ru`, `CoFe40B20`, `Ta`, `CoFeSiB`, cap, top contact), charge relaxation ($\tau_q \sim 10^{-18}\;\mathrm{s}$) and electromagnetic skin depth ($\delta \gtrsim 1\;\mu\mathrm{m}$ at $f \lesssim 20\;\mathrm{GHz}$) place transport strictly in the electroquasistatic regime:

```{math}
:label: eq-1020-bulk-ohm
\mathbf{E}(\mathbf{r}, t) = -\nabla \Phi(\mathbf{r}, t),
\qquad
\mathbf{J}_c(\mathbf{r}, t) = \boldsymbol{\sigma}(\mathbf{r}, \mathbf{m})\,\mathbf{E}(\mathbf{r}, t),
\qquad
\nabla \cdot \mathbf{J}_c(\mathbf{r}, t) = 0 \quad \text{in } \Omega_c \setminus \Gamma_{\mathrm{MgO}}.
```

Across the oriented MgO tunnel interface $\Gamma_{\mathrm{MgO}}$ with unit normal $\hat{\mathbf{n}} = \hat{\mathbf{n}}_{\mathrm{stack}}$ pointing from the bottom reference-layer side ($-$) to the top free-layer side ($+$), normal charge current is continuous while electrostatic potential jumps by $\Delta\Phi = \Phi^- - \Phi^+$:

```{math}
:label: eq-1020-tunnel-jump
\mathbf{J}_c^- \cdot \hat{\mathbf{n}} = \mathbf{J}_c^+ \cdot \hat{\mathbf{n}} = J_n(\mathbf{r}_s, t) = g\!\left(\theta(\mathbf{r}_s, t),\, \Delta\Phi(\mathbf{r}_s, t)\right)\,\Delta\Phi(\mathbf{r}_s, t),
\qquad
\Delta\Phi \equiv \Phi^- - \Phi^+,
\qquad
\cos\theta \equiv \mathbf{m}_{\mathrm{FL}}(\mathbf{r}_s^+, t) \cdot \mathbf{m}_{\mathrm{RL}}(\mathbf{r}_s^-, t).
```

Sign check: $\Delta\Phi > 0 \iff \Phi_{\mathrm{RL}} > \Phi_{\mathrm{FL}} \implies J_n > 0$ (conventional current flows $\mathrm{RL} \to \mathrm{FL}$ along $+\hat{\mathbf{n}}$; electrons flow $\mathrm{FL} \to \mathrm{RL}$, matching INL Fig. 27 $+I_{\mathrm{DC}}$).

(mtj-1020-bdr-conductance-contract)=
### 2.2 Coherent $\Delta_1$ Angular Conductance and Brinkman–Dynes–Rowell Chord Conductance

At zero bias ($V = \Delta\Phi \to 0$), coherent $\Delta_1$ MgO tunneling (Butler et al. [1], Slonczewski [2, 3], Jullière [4]) gives a local areal conductance strictly **linear in $\cos\theta$** (never linear in resistance $r(\theta) = g(\theta)^{-1}$):

```{math}
:label: eq-1020-zero-bias-conductance
g(\theta, 0) = g_{\perp,0}\left(1 + P_t^2 \cos\theta\right) = \frac{g_{\mathrm{P},0} + g_{\mathrm{AP},0}}{2} + \frac{g_{\mathrm{P},0} - g_{\mathrm{AP},0}}{2}\cos\theta,
\qquad
\mathrm{TMR}_0 \equiv \frac{g_{\mathrm{P},0} - g_{\mathrm{AP},0}}{g_{\mathrm{AP},0}} = \frac{2 P_t^2}{1 - P_t^2}.
```

At finite barrier voltage $V = \Delta\Phi$, Brinkman–Dynes–Rowell (1970) [5] / Simmons (1963) [6] trapezoidal WKB theory yields the parabolic **differential** conductance $G_{\mathrm{diff,BDR}}(V) = dJ_n/dV$, whose integral $g_{\mathrm{chord,BDR}}(V) = V^{-1}\int_0^V G_{\mathrm{diff,BDR}}(v)\,dv$ is the **chord** conductance consumed by `eq-1020-tunnel-jump`, generalized to the positive-definite Tier-1 bias model with half-TMR roll-off voltage $V_{1/2}$:

```{math}
:label: eq-1020-bdr-chord-vs-diff
G_{\mathrm{diff,BDR}}(V) = g(0)\left[1 - \frac{A_0 \Delta\phi_B}{16\,\bar{\phi}_B^{3/2}} e V + \frac{9 A_0^2}{128\,\bar{\phi}_B}(e V)^2\right],
\qquad
g_{\mathrm{chord,BDR}}(V) = g(0)\left[1 - \frac{A_0 \Delta\phi_B}{32\,\bar{\phi}_B^{3/2}} e V + \frac{3 A_0^2}{128\,\bar{\phi}_B}(e V)^2\right],
\qquad
g(\theta, V) = g_{\mathrm{P}}(V)\,\frac{1 + \cos\theta}{2} + g_{\mathrm{AP}}(V)\,\frac{1 - \cos\theta}{2},
```

where $A_0 = \frac{4\sqrt{2 m_{\mathrm{eff}}}\,t_{\mathrm{MgO}}}{3\hbar}$, $g_{\mathrm{P}}(V) = g_{\mathrm{P},0}(1 + c_{\mathrm{P},1} V + c_{\mathrm{P},2} V^2)$, and $g_{\mathrm{AP}}(V) = g_{\mathrm{AP},0}(1 + c_{\mathrm{AP},1} V + c_{\mathrm{AP},2} V^2)$ with signed BDR chord coefficients $c_{s,1} \equiv \texttt{bdr\_c1\_}s = -\frac{A_0 \Delta\phi_B e}{32\,\bar{\phi}_B^{3/2}}$ and $c_{s,2} \equiv \texttt{bdr\_c2\_}s = \frac{3 A_0^2 e^2}{128\,\bar{\phi}_B}$ for $s \in \{\mathrm{p}, \mathrm{ap}\}$ (or equivalently $g(\theta,V) = g_{\mathrm{AP}}(V)[1 + \frac{\mathrm{TMR}_0}{1 + (V/V_{1/2})^2}\frac{1+\cos\theta}{2}]$ when $V_{1/2}$ is specified directly), subject to $g_{\mathrm{P}}(V) \ge g_{\mathrm{AP}}(V) > 0$ for $|V| < V_{\mathrm{BD}}$.

### 2.3 Voltage-Controlled vs Floating Equipotential Current-Controlled Terminals

On insulating sidewalls $\Gamma_{\mathrm{ins}}$, $\mathbf{J}_c\cdot\hat{\mathbf{n}} = 0$. On the top and bottom contact terminals ($\Gamma_{\mathrm{top}}, \Gamma_{\mathrm{bot}}$):
- **Voltage-controlled ($V_{\mathrm{app}}(t)$):** $\Phi|_{\Gamma_{\mathrm{top}}} = 0$, $\Phi|_{\Gamma_{\mathrm{bot}}} = V_{\mathrm{app}}(t)$.
- **Current-controlled ($I_{\mathrm{app}}(t)$):** Top contact $\Phi|_{\Gamma_{\mathrm{top}}} = 0$; bottom contact is a **floating equipotential surface** $\Phi|_{\Gamma_{\mathrm{bot}}} = V_{\mathrm{term}}(t)$ (scalar Lagrange multiplier unknown, never a forced uniform Neumann flux across MgO!) satisfying the integral current closure, with vortex current crowding governed by the dimensionless crowding number $\Lambda_{\mathrm{crowd}}$:

```{math}
:label: eq-1020-floating-terminal
\Phi|_{\Gamma_{\mathrm{bot}}} = V_{\mathrm{term}}(t),
\qquad
\iint_{\Gamma_{\mathrm{bot}}} (-\sigma \nabla\Phi)\cdot\hat{\mathbf{n}}_{\mathrm{in}}\,dS = I_{\mathrm{app}}(t),
\qquad
\Lambda_{\mathrm{crowd}} \equiv \frac{g_{\mathrm{P},0}\,R^2}{\sigma_{\mathrm{metal}}\,t_{\mathrm{metal}}}.
```

For `VPW34-TJ8562` at $d = 2R = 1000\;\mathrm{nm}$, $RA_{\mathrm{P}} \approx 5\;\Omega\cdot\mu\mathrm{m}^2$, and `80 nm CoFeSiB` ($\sigma \approx 7.7\times 10^5\;\mathrm{S\,m^{-1}}$), $\Lambda_{\mathrm{crowd}} \approx 0.81$, confirming that 3D lateral potential drop and vortex current crowding are first-order effects.

(mtj-1020-torkance-stt-contract)=
### 2.4 Interfacial Bias-Dependent Spin-Transfer Torque and Reference-Layer Reaction Torque

Following Slonczewski (2005) [3], Slonczewski & Sun (2007) [7], Sankey et al. (2008) [8], and Kubota et al. (2008) [9], the interfacial spin-transfer torque densities $\boldsymbol{\tau}_{\mathrm{surf}}^{\mathrm{FL}}$ (on $\Gamma_{\mathrm{MgO}}^+$) and conserving reaction torque $\boldsymbol{\tau}_{\mathrm{surf}}^{\mathrm{RL}}$ (on $\Gamma_{\mathrm{MgO}}^-$) are driven by the local barrier jump $V = \Delta\Phi(\mathbf{r}_s, t)$ and live dynamic layer magnetizations $\mathbf{m}_{\mathrm{FL}}(\mathbf{r}_s^+, t)$ and $\mathbf{m}_{\mathrm{RL}}(\mathbf{r}_s^-, t)$:

```{math}
:label: eq-1020-slonczewski-torkance
\boldsymbol{\tau}_{\mathrm{surf}}^{\mathrm{FL}} = \tilde{\tau}_{\mathrm{DL}}^{\mathrm{FL}}(V)\,\mathbf{m}_{\mathrm{FL}} \times (\mathbf{m}_{\mathrm{FL}} \times \mathbf{m}_{\mathrm{RL}}) + \tilde{\tau}_{\mathrm{FL}}(V)\,\mathbf{m}_{\mathrm{FL}} \times \mathbf{m}_{\mathrm{RL}},
\qquad
\boldsymbol{\tau}_{\mathrm{surf}}^{\mathrm{RL}} = -\tilde{\tau}_{\mathrm{DL}}^{\mathrm{RL}}(V)\,\mathbf{m}_{\mathrm{RL}} \times (\mathbf{m}_{\mathrm{RL}} \times \mathbf{m}_{\mathrm{FL}}) + \tilde{\tau}_{\mathrm{FL}}(V)\,\mathbf{m}_{\mathrm{RL}} \times \mathbf{m}_{\mathrm{FL}},
```

with polynomial bias torkances:
- $\tilde{\tau}_{\mathrm{DL}}^{\mathrm{FL}}(V) = a_1 V + a_2 V^2$ (linear elastic limit $a_1 = \frac{\hbar}{2e} g_{\perp,0} P_{\mathrm{RL}}$; equivalently $\tilde{\tau}_{\mathrm{DL}}^{\mathrm{lin}} = \frac{\hbar}{2e}\frac{P_{\mathrm{RL}}}{1 + P_{\mathrm{FL}} P_{\mathrm{RL}}\cos\theta} J_n$, matching Xiao–Zangwill–Stiles [10] and `0960` `slonczewski.fullmag.v2` with exact mapping $\Lambda_{\mathrm{MTJ}} = \sqrt{1 + \mathrm{TMR}_0}$ and $P_{\mathrm{eff}} = P_{\mathrm{RL}}/(1 + P_{\mathrm{FL}} P_{\mathrm{RL}})$),
- $\tilde{\tau}_{\mathrm{FL}}(V) = b_0 + b_1 V + b_2 V^2$, where $b_0 = -J_{\mathrm{IEC}}^{\mathrm{MgO}}$ is zero-bias MgO interlayer exchange and $b_2 V^2$ is the dominant quadratic MgO field-like torque [8, 9].
- **Out-of-plane conservation sign check:** Because $\mathbf{m}_{\mathrm{RL}}\times\mathbf{m}_{\mathrm{FL}} = -(\mathbf{m}_{\mathrm{FL}}\times\mathbf{m}_{\mathrm{RL}})$, the **$+$ sign** on $+\tilde{\tau}_{\mathrm{FL}}\,\mathbf{m}_{\mathrm{RL}}\times\mathbf{m}_{\mathrm{FL}}$ guarantees $\boldsymbol{\tau}_{\mathrm{FL}}^{\mathrm{FL}} + \boldsymbol{\tau}_{\mathrm{FL}}^{\mathrm{RL}} = \mathbf{0}$ and preserves symmetric equilibrium exchange $b_0$ on both layers.

### 2.5 Interface-Flux Weak Form and Single Gilbert Conversion (`0960` Compliance)

Converting interfacial torque density $\boldsymbol{\tau}_{\mathrm{surf}}$ ($\mathrm{J\,m^{-2}}$) into the LLG Gilbert source $\mathbf{T}_{\mathrm{SL},G}$ ($\mathrm{s^{-1}}$) and explicit RHS obeys Fullmag `0960` (`slonczewski_interface_flux.v1` in FEM; monolayer interfacial-cell thickness $t_F = h_{z,\mathrm{face}}$ in multilayer FDM, applied strictly to the `2.0 nm CoFe40B20` sublayer rather than homogenized over all `82 nm` of the composite FL):

```{math}
:label: eq-1020-interface-flux-llg
\int_{\Omega_{\mathrm{FL}}} \mathbf{v} \cdot \mathbf{T}_{\mathrm{SL},G}\,dV = \iint_{\Gamma_{\mathrm{MgO}}^+} \frac{\gamma_e}{M_s(\mathbf{r}_s^+)}\,\mathbf{v}(\mathbf{r}_s^+) \cdot \boldsymbol{\tau}_{\mathrm{surf}}^{\mathrm{FL}}(\mathbf{r}_s, t)\,dS,
\qquad
\boldsymbol{\tau}_{\mathrm{SL,explicit}} = \frac{\mathbf{T}_{\mathrm{SL},G} + \alpha\,\mathbf{m} \times \mathbf{T}_{\mathrm{SL},G}}{1 + \alpha^2}.
```

Every direct Gilbert source undergoes this Gilbert transformation **exactly once**; when multiple spin-torque modules are active, their Gilbert sources sum linearly before the single conversion.

(mtj-1020-broken-h1-mortar-contract)=
### 2.6 Canonical Tier-1 Broken-$H^1$ Robin Weak Form (`Formulation 2A`)

Splitting the conducting potential space into subdomain-$H^1$ traces $\Phi \in H^1(\Omega^-) \times H^1(\Omega^+)$ across $\Gamma_{\mathrm{MgO}}$ yields a **strictly symmetric positive-definite (SPD)** bilinear form at fixed $g(\theta, \Delta\Phi) > 0$ (no aspect-ratio penalty for $1\;\mathrm{nm}$ MgO, admitting preconditioned conjugate gradient `PCG + hypre BoomerAMG` on CPU and GPU):

```{math}
:label: eq-1020-broken-h1-weak
\int_{\Omega^- \cup \Omega^+} \sigma\,\nabla\Phi \cdot \nabla v\,dV + \iint_{\Gamma_{\mathrm{MgO}}} g(\theta, \Delta\Phi)\,(\Phi^- - \Phi^+)(v^- - v^+)\,dS = \iint_{\Gamma_{\mathrm{bot}}} J_{\mathrm{in}}\,v\,dS,
```

where the boundary jump term carries a strictly positive sign because $-\sigma\nabla\Phi^\pm \cdot \hat{\mathbf{n}} = +\mathbf{J}_c^\pm \cdot \hat{\mathbf{n}} = +g(\Phi^- - \Phi^+)$. Nonlinear bias dependence $g(\theta, \Delta\Phi)$ is resolved by damped Newton–Raphson outer iterations whose tangent matrix replaces $g$ on $\Gamma_{\mathrm{MgO}}$ by $G_{\mathrm{diff}} = g + \Delta\Phi\,\partial g / \partial(\Delta\Phi) > 0$ (remaining SPD for $|V| < V_{\mathrm{BD}}$).

(mtj-1020-drift-diffusion-tier2-contract)=
### 2.7 Tier-2 Coupled 3D Valet–Fert Spin-Charge Drift-Diffusion and Interface Laws

Tier 2 extends Fullmag `0970` variables $(V = \Phi, \boldsymbol{\mu}_s)$ (full spin-channel potential splitting $V_{\uparrow,\downarrow} = V \pm \frac{1}{2}\mu_s$, electric field $\mathbf{E} = -\nabla V$, spin-voltage gradient $G_{ia} = -\frac{1}{2}\partial_i \mu_{s,a}$) across the full metallic stack (`CuN`, `Ta`, `Ru`, `IrMn`, `CoFe30`, `CoFe40B20`, `CoFeSiB`) using Valet–Fert [11], Zhang–Levy–Fert [12], Abert et al. [13–15], and Brataas–Nazarov–Bauer magnetoelectronic circuit theory [16, 17]:

```{math}
:label: eq-1020-tier2-valet-fert
\partial_i Q_{ia} = -\frac{\sigma_s}{2\lambda_{\mathrm{sf}}^2}\mu_{s,a} - \frac{\sigma_s}{2\lambda_J^2}(\boldsymbol{\mu}_s \times \mathbf{m})_a - \frac{\sigma_s}{2\lambda_\phi^2}\left[\mathbf{m}\times(\boldsymbol{\mu}_s\times\mathbf{m})\right]_a,
\qquad
\mathbf{T}_{\mathrm{tr},G} = -\frac{\gamma_e}{M_s}\frac{\hbar}{2e}\left(\mathbf{R}_J + \mathbf{R}_\phi\right),
\qquad
q_{s,\parallel} = (G_\uparrow - G_\downarrow)\Delta V + \frac{1}{2}(G_\uparrow + G_\downarrow)\,\mathbf{m}\cdot\Delta\boldsymbol{\mu}_s.
```

Notes on Tier-2 interface laws and comparative barrier formulation:
- **Onsager reciprocity at metallic `Ru`/`Ta`/`CuN` interfaces:** In `eq-1020-tier2-valet-fert`, $J_n = (G_\uparrow + G_\downarrow)\Delta V + \frac{1}{2}(G_\uparrow - G_\downarrow)\mathbf{m}\cdot\Delta\boldsymbol{\mu}_s$ and $q_{s,\parallel} = (G_\uparrow - G_\downarrow)\Delta V + \frac{1}{2}(G_\uparrow + G_\downarrow)\mathbf{m}\cdot\Delta\boldsymbol{\mu}_s$ form a strictly symmetric Onsager matrix in $(\Delta V, \frac{1}{2}\Delta\mu_{s,\parallel})$, matching Fullmag `0970` §2.5; transverse spin flux is $\mathbf{q}_{s,\perp} = \operatorname{Re}(G^{\uparrow\downarrow})\mathbf{m}\times(\Delta\boldsymbol{\mu}_s^\perp\times\mathbf{m}) + \operatorname{Im}(G^{\uparrow\downarrow})\Delta\boldsymbol{\mu}_s^\perp\times\mathbf{m}$. When comparing against Boris [18] or Abert [13–15] spin-accumulation magnetic moment density $\mathbf{s}$ ($\mathrm{A\,m^{-1}}$), note $\mathbf{s} = -\frac{\mu_B}{e} C_s \boldsymbol{\mu}_s$ (antiparallel to spin angular momentum).
- **MgO barrier in Tier 2 (`Formulation 2A` vs `Formulation 2B`):** Canonical `Formulation 2A` (`barrier_formulation="broken_h1_robin"`) pairs the sharp tunnel conductance `eq-1020-tunnel-jump` with interfacial spin-flux injection from `eq-1020-slonczewski-torkance`. Optional comparative `Formulation 2B` (`barrier_formulation="volumetric_effective_sigma"`, Fiorentini et al. [19]) retains a single continuous $H^1$ FEM space by assigning the meshed $t_{\mathrm{MgO}}$ slab an effective magnetization-dependent conductivity $\sigma_{\mathrm{MgO}}(\theta, V) = t_{\mathrm{MgO}}\,g(\theta, V)$ and calibrated effective spin diffusion.

(mtj-1020-multilayer-oersted-contract)=
### 2.8 Self-Consistent Dynamic Pillar Oersted Field and Dielectric Breakdown Guard

The conservative 3D pillar current $\mathbf{J}_c(\mathbf{r}, t)$ solved from `eq-1020-bulk-ohm`–`eq-1020-floating-terminal` (closed through the contacts per `0980` §2.2) generates the dynamic magnetoquasistatic Oersted field $\mathbf{H}_{\mathrm{oe}}(\mathbf{r}, t)$ (superposed additively with the $600\;\mathrm{nm}$ elevated field-line field `1030`), while barrier voltage is monitored against dielectric breakdown $V_{\mathrm{BD}}$ [20, 21]:

```{math}
:label: eq-1020-dynamic-oersted
\nabla \times \mathbf{H}_{\mathrm{oe}}(\mathbf{r}, t) = \mathbf{J}_c(\mathbf{r}, t),
\qquad
\mathbf{H}_{\mathrm{oe}}(\mathbf{r}, t) = \frac{1}{4\pi}\int_{\Omega_c} \frac{\mathbf{J}_c(\mathbf{r}', t)\times(\mathbf{r}-\mathbf{r}')}{|\mathbf{r}-\mathbf{r}'|^3}\,dV',
\qquad
\rho_{\mathrm{BD}}(t) \equiv \frac{\max_{\mathbf{r}_s \in \Gamma_{\mathrm{MgO}}} |\Delta\Phi(\mathbf{r}_s, t)|}{V_{\mathrm{BD}}}.
```

Per Fullmag `0980` §2.3, because $\mathbf{J}_c(\mathbf{m})$ depends on magnetization through $g(\theta, \Delta\Phi)$, the pillar Oersted interaction is tagged `coupled_diagnostic_nonvariational` and excluded from conservative `E_total` in energy-descent minimizers.

(symbols-and-si-units)=
## 3. Symbols and SI Units

| Symbol | Physical Meaning | SI Unit |
| :--- | :--- | :--- |
| $\Phi, \Phi^-, \Phi^+$ | Electrostatic scalar potential and its bottom (RL) and top (FL) traces on $\Gamma_{\mathrm{MgO}}$ | $\mathrm{V}$ |
| $\Delta\Phi, V$ | Local potential drop across the MgO tunnel barrier ($\Phi^- - \Phi^+$) | $\mathrm{V}$ |
| $\mathbf{E}$ | Electroquasistatic electric field $-\nabla\Phi$ | $\mathrm{V\,m^{-1}}$ |
| $\mathbf{J}_c, \mathbf{J}_c^\pm$ | Signed conventional charge-current density and its traces on $\Gamma_{\mathrm{MgO}}$ | $\mathrm{A\,m^{-2}}$ |
| $J_n, J_{\mathrm{in}}$ | Signed normal charge current density $\mathbf{J}_c\cdot\hat{\mathbf{n}}$ and terminal inlet flux | $\mathrm{A\,m^{-2}}$ |
| $\boldsymbol{\sigma}, \sigma, \sigma_{\mathrm{metal}}$ | Electrical conductivity tensor, isotropic scalar conductivity, and metallic layer conductivity | $\mathrm{S\,m^{-1}}$ |
| $\Omega_c, \Omega^-, \Omega^+$ | Conducting domain and lower (RL-side) / upper (FL-side) subdomains | $\mathrm{m^3}$ |
| $\Gamma_{\mathrm{MgO}}, \Gamma_{\mathrm{bot}}$ | Oriented MgO tunnel interface and bottom terminal electrode boundary | $\mathrm{m^2}$ |
| $\hat{\mathbf{n}}$ | Oriented stack unit normal pointing $\mathrm{RL} \to \mathrm{FL}$ ($+\hat{\mathbf{z}}$ in `VPW34-TJ8562`) | $1$ |
| $\mathbf{m}, \mathbf{m}_{\mathrm{FL}}, \mathbf{m}_{\mathrm{RL}}$ | Local, free-layer interface, and reference-layer interface unit magnetizations | $1$ |
| $\theta$ | Local relative angle between $\mathbf{m}_{\mathrm{FL}}$ and $\mathbf{m}_{\mathrm{RL}}$ ($\cos\theta = \mathbf{m}_{\mathrm{FL}}\cdot\mathbf{m}_{\mathrm{RL}}$) | $\mathrm{rad}$ |
| $g(\theta, V), g_{\mathrm{P}}, g_{\mathrm{AP}}, g_{\perp,0}$ | Local, parallel, antiparallel, and zero-bias midpoint areal chord tunnel conductances | $\mathrm{S\,m^{-2}}$ |
| $G_{\mathrm{diff,BDR}}, g_{\mathrm{chord,BDR}}$ | Brinkman–Dynes–Rowell differential ($dJ_n/dV$) and chord ($J_n/V$) tunnel conductances | $\mathrm{S\,m^{-2}}$ |
| $P_t, \mathrm{TMR}_0$ | Effective tunnel spin polarization and zero-bias tunneling magnetoresistance ratio | $1$ |
| $A_0$ | WKB tunneling barrier decay factor $4\sqrt{2 m_{\mathrm{eff}}} t_{\mathrm{MgO}}/(3\hbar)$ | $\mathrm{J^{-1/2}}$ |
| $\bar{\phi}_B, \Delta\phi_B$ | Mean tunnel barrier height and barrier energy asymmetry | $\mathrm{J}$ |
| $e$ | Elementary charge magnitude ($1.602\,176\,634\times 10^{-19}$) | $\mathrm{C}$ |
| $\hbar$ | Reduced Planck constant ($1.054\,571\,817\times 10^{-34}$) | $\mathrm{J\,s}$ |
| $V_{\mathrm{term}}, I_{\mathrm{app}}$ | Floating equipotential terminal voltage and prescribed total terminal current | $\mathrm{V}, \mathrm{A}$ |
| $\Lambda_{\mathrm{crowd}}$ | Dimensionless lateral vortex current-crowding parameter $g_{\mathrm{P},0} R^2/(\sigma_{\mathrm{metal}} t_{\mathrm{metal}})$ | $1$ |
| $R, t_{\mathrm{metal}}$ | Pillar radius and lateral metallic-shunt layer thickness | $\mathrm{m}$ |
| $\boldsymbol{\tau}_{\mathrm{surf}}^{\mathrm{FL}}, \boldsymbol{\tau}_{\mathrm{surf}}^{\mathrm{RL}}$ | Interfacial spin-transfer torque densities on free and reference MgO faces | $\mathrm{J\,m^{-2}}$ |
| $\tilde{\tau}_{\mathrm{DL}}^{\mathrm{FL}}, \tilde{\tau}_{\mathrm{DL}}^{\mathrm{RL}}, \tilde{\tau}_{\mathrm{FL}}$ | Damping-like and field-like interfacial torque amplitudes ($\tau/\sin\theta$) | $\mathrm{J\,m^{-2}}$ |
| $\gamma_e$ | Electron angular gyromagnetic ratio magnitude ($1.760\,859\,63\times 10^{11}$) | $\mathrm{s^{-1}\,T^{-1}}$ |
| $M_s, \alpha$ | Local saturation magnetization and Gilbert damping constant | $\mathrm{A\,m^{-1}}, 1$ |
| $\mathbf{T}_{\mathrm{SL},G}, \boldsymbol{\tau}_{\mathrm{SL,explicit}}$ | Slonczewski Gilbert-source torque and single-converted explicit LLG RHS torque | $\mathrm{s^{-1}}$ |
| $\mathbf{v}, v$ | Vector and scalar finite-element test functions | $1$ |
| $Q_{ia}, q_{s,\parallel}$ | Charge-equivalent spin-current tensor and longitudinal interfacial spin flux | $\mathrm{A\,m^{-2}}$ |
| $\boldsymbol{\mu}_s, \Delta\boldsymbol{\mu}_s$ | Full spin-channel potential splitting ($V_\uparrow - V_\downarrow$) and interface jump | $\mathrm{V}$ |
| $\sigma_s$ | Bulk spin conductivity in the Valet–Fert drift-diffusion model | $\mathrm{S\,m^{-1}}$ |
| $\lambda_{\mathrm{sf}}, \lambda_J, \lambda_\phi$ | Spin-diffusion, exchange precession, and transverse spin-dephasing lengths | $\mathrm{m}$ |
| $\mathbf{R}_J, \mathbf{R}_\phi$ | Exchange-precession and transverse-dephasing spin-current reaction densities | $\mathrm{A\,m^{-3}}$ |
| $\mathbf{T}_{\mathrm{tr},G}$ | Absorbed drift-diffusion Gilbert-source spin torque | $\mathrm{s^{-1}}$ |
| $G_\uparrow, G_\downarrow$ | Spin-up and spin-down metallic FM/NM interface conductances | $\mathrm{S\,m^{-2}}$ |
| $\mathbf{H}_{\mathrm{oe}}$ | Self-consistent magnetoquasistatic Oersted magnetic field | $\mathrm{A\,m^{-1}}$ |
| $V_{\mathrm{BD}}, \rho_{\mathrm{BD}}$ | MgO dielectric breakdown voltage threshold and dimensionless safety ratio | $\mathrm{V}, 1$ |
| $dS, dV$ | Surface area and volume integration measures | $\mathrm{m^2}, \mathrm{m^3}$ |

(assumptions-and-validity)=
## 4. Assumptions and Validity Domain

1. **Electroquasistatic & magnetoquasistatic limits:** Valid for DC and RF frequencies up to $f \lesssim 20\;\mathrm{GHz}$ where nanopillar dimensions ($d \le 1\;\mu\mathrm{m}$) are orders of magnitude below electromagnetic wavelengths and skin depth ($\delta \gtrsim 1\;\mu\mathrm{m}$). For $RA \approx 8\;\Omega\cdot\mu\mathrm{m}^2$, intrinsic MgO capacitive susceptance $\omega c_{\mathrm{MgO}} / g \approx 0.044 \ll 1$ at $10\;\mathrm{GHz}$; pad and Si-substrate parasitics $(C_p, R_p)$ are modeled in the external circuit (`1030`).
2. **Tier-1 vs Tier-2 boundary:** Tier 1 (`barrier_formulation="broken_h1_robin"`, Formulation 2A) is accurate whenever metallic lead/spacer spin accumulation feedback across `Ru`/`Ta` is small compared to the tunnel resistance ($RA_{\mathrm{MgO}} \approx 8\;\Omega\cdot\mu\mathrm{m}^2 \gg \rho_{\mathrm{metal}} \lambda_{\mathrm{sf}} \sim 10^{-3}\;\Omega\cdot\mu\mathrm{m}^2$) — which holds by three orders of magnitude for `VPW34-TJ8562`. Tier 2 is required when modeling spin-Hall injection from `Ta`/`IrMn`, spin pumping damping enhancement $\Delta\alpha$, or ultra-low-$RA$ ($< 1\;\Omega\cdot\mu\mathrm{m}^2$) dual-barrier structures.
3. **Refresh cadence validity (`refresh_mode`, Locked Decision 4):**
   - `"per_rk_stage"` (**default**, `mtj_refresh_per_rk_stage.v1`, matching `0970`): the contract requires refreshing the coupled 3D transport + tunnel jump at **every Runge–Kutta substage**, avoiding reuse of stale stage data. This cadence alone does not establish the order or phase accuracy of the coupled magnetic–circuit evolution: `1030` advances the circuit through implicit trapezoidal substeps (BDF1 after a discontinuous drive event), so accuracy also depends on the integration pair, converged circuit and transport solves, and resolved RF phase. Check phase and rectification convergence under joint time-step refinement using the validation gates in `1030` and `1040`.
   - `"unit_bias_linear_scaling"` (opt-in, `mtj_refresh_unit_bias_linear_scaling.v1`): valid only for strictly linear zero-bias $g(\theta, 0)$ under scalar envelope drive $a(t)$ at fixed $\mathbf{m}$ (e.g., frozen-texture linear checks).
   - `"magnetization_threshold"` (opt-in, `mtj_refresh_magnetization_threshold.v1`): caches the charge factorization and refreshes whenever $\max_{\Gamma_{\mathrm{MgO}}} |\Delta\mathbf{m}| > \epsilon_m$ (default $\epsilon_m = 10^{-3}$), accelerating slow quasistatic $R(H)$ hysteresis sweeps while recording exact refresh counts in provenance.
4. **Dielectric breakdown validity:** Constitutive `eq-1020-bdr-chord-vs-diff` is physically valid strictly for $\rho_{\mathrm{BD}} < 1$ ($|\Delta\Phi| < V_{\mathrm{BD}} \approx 0.7\text{–}1.2\;\mathrm{V}$ [20, 21]). Exceeding $\rho_{\mathrm{BD}} \ge 1$ triggers a typed diagnostic warning or fail-closed halt (`v_breakdown` monitor).

(python-api)=
## 5. Python Authoring API

### Exhaustive Public Parameter Contract

| Public Parameter | Type | Default | SI Unit | Validation Domain and Errors | Physical Meaning | Backend Support | ProblemIR Mapping |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `TunnelBarrierInterface.ra_p` | `float \| None` | `None` | $\Omega\cdot\mathrm{m}^2$ | Strictly positive float; mutually exclusive with explicit `g_p` | Parallel-state zero-bias resistance-area product $(RA)_{\mathrm{P},0} = g_{\mathrm{P},0}^{-1}$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].ra_p` |
| `TunnelBarrierInterface.tmr_0` | `float \| None` | `None` | $1$ | Finite float $\ge 0$; mutually exclusive with explicit `g_ap` | Zero-bias tunneling magnetoresistance ratio $(g_{\mathrm{P},0}-g_{\mathrm{AP},0})/g_{\mathrm{AP},0}$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].tmr_0` |
| `TunnelBarrierInterface.g_p` | `float \| None` | `None` | $\mathrm{S\,m^{-2}}$ | Strictly positive float (or derived from `1/ra_p`); `ValueError` if $\le 0$ | Parallel-state zero-bias areal chord conductance $g_{\mathrm{P},0}$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].g_p` |
| `TunnelBarrierInterface.g_ap` | `float \| None` | `None` | $\mathrm{S\,m^{-2}}$ | Strictly positive float $\le g_{\mathrm{P},0}$ (or derived from `g_p/(1+tmr_0)`) | Antiparallel-state zero-bias areal chord conductance $g_{\mathrm{AP},0}$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].g_ap` |
| `TunnelBarrierInterface.v_half` | `float \| None` | `None` | $\mathrm{V}$ | Strictly positive float or `None`; `ValueError` if $\le 0$ | Half-TMR bias roll-off voltage $V_{1/2}$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].v_half` |
| `TunnelBarrierInterface.bdr_c1_p` | `float` | `0.0` | $\mathrm{V^{-1}}$ | Finite float; `ValueError` if NaN/Inf | Linear chord-conductance bias coefficient $c_{\mathrm{P},1}$ in P state | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].bdr_c1_p` |
| `TunnelBarrierInterface.bdr_c2_p` | `float` | `0.0` | $\mathrm{V^{-2}}$ | Finite float $\ge 0$; `ValueError` if $< 0$ | Quadratic chord-conductance bias coefficient $c_{\mathrm{P},2}$ in P state | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].bdr_c2_p` |
| `TunnelBarrierInterface.bdr_c1_ap` | `float` | `0.0` | $\mathrm{V^{-1}}$ | Finite float; `ValueError` if NaN/Inf | Linear chord-conductance bias coefficient $c_{\mathrm{AP},1}$ in AP state | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].bdr_c1_ap` |
| `TunnelBarrierInterface.bdr_c2_ap` | `float` | `0.0` | $\mathrm{V^{-2}}$ | Finite float $\ge 0$; `ValueError` if $< 0$ | Quadratic chord-conductance bias coefficient $c_{\mathrm{AP},2}$ in AP state | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].bdr_c2_ap` |
| `TunnelBarrierInterface.torkance_dl_a1` | `float` | `required` | $\mathrm{J\,m^{-2}\,V^{-1}}$ | Finite float; `ValueError` if NaN/Inf | Linear damping-like interfacial torkance $a_1$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].torkance_dl_a1` |
| `TunnelBarrierInterface.torkance_dl_a2` | `float` | `0.0` | $\mathrm{J\,m^{-2}\,V^{-2}}$ | Finite float; `ValueError` if NaN/Inf | Quadratic bias-asymmetry damping-like torque coefficient $a_2$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].torkance_dl_a2` |
| `TunnelBarrierInterface.torkance_fl_b0` | `float` | `0.0` | $\mathrm{J\,m^{-2}}$ | Finite float; `ValueError` if NaN/Inf | Zero-bias field-like / MgO interlayer exchange coefficient $b_0 = -J_{\mathrm{IEC}}^{\mathrm{MgO}}$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].torkance_fl_b0` |
| `TunnelBarrierInterface.torkance_fl_b1` | `float` | `0.0` | $\mathrm{J\,m^{-2}\,V^{-1}}$ | Finite float; `ValueError` if NaN/Inf | Linear field-like interfacial torkance $b_1$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].torkance_fl_b1` |
| `TunnelBarrierInterface.torkance_fl_b2` | `float` | `0.0` | $\mathrm{J\,m^{-2}\,V^{-2}}$ | Finite float; `ValueError` if NaN/Inf | Quadratic field-like interfacial torque coefficient $b_2$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].torkance_fl_b2` |
| `TunnelBarrierInterface.v_breakdown` | `float` | `1.0` | $\mathrm{V}$ | Strictly positive finite float; `ValueError` if $\le 0$ | Dielectric breakdown voltage limit $V_{\mathrm{BD}}$ for barrier monitoring | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].v_breakdown` |
| `TunnelBarrierInterface.refresh_mode` | `str` | `"per_rk_stage"` | $1$ | Enum in `{"per_rk_stage", "unit_bias_linear_scaling", "magnetization_threshold"}`; `ValueError` otherwise | Quasi-static transport refresh cadence inside RK time integration | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].refresh_mode` |
| `TunnelBarrierInterface.barrier_formulation` | `str` | `"broken_h1_robin"` | $1$ | Enum in `{"broken_h1_robin", "volumetric_effective_sigma"}`; `ValueError` otherwise | Selects canonical broken-$H^1$ Robin jump (Formulation 2A) or comparative volumetric $\sigma_{\mathrm{MgO}}$ (Formulation 2B) | implemented_partial M1 (FVM face jump), M2 (`broken_h1_robin` FEM CPU/GPU FP64); Planned M3 (`volumetric_effective_sigma`) | `transport.tunnel_barriers[].barrier_formulation` |
| `TunnelBarrierInterface.reaction_on_reference` | `bool` | `True` | $1$ | Boolean; `TypeError` if non-bool | Enables angular-momentum-conserving reaction torque $\boldsymbol{\tau}_{\mathrm{surf}}^{\mathrm{RL}}$ on RL | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `transport.tunnel_barriers[].reaction_on_reference` |
| `InterfaceCppSTT.realization` | `str` | `"slonczewski_interface_flux.v1"` | $1$ | Must equal `"slonczewski_interface_flux.v1"`; mutually exclusive with thin-layer homogenized STT on the same interface | Binds interfacial spin-transfer torque flux directly to $\Gamma_{\mathrm{MgO}}$ | implemented_partial M1 FDM CPU/GPU & M2 FEM CPU/GPU (FP64) | `spin_torques[].realization` |

### Canonical Stage-First Authoring Example (Coupled 3D Tunnel-Barrier Transport + Dynamic Pillar Oersted)

> **Execution status note:** The `# %%` script below defines the **target normative contract** for Milestones 1–2 (`semantic_only` at HEAD `29fbab9b9b`; planner rejects unimplemented `TunnelBarrierInterface` and `InterfaceCppSTT` fail-closed until backend admission).

```python
# %%
"""Target-contract Tier-1 coupled 3D charge + MgO tunnel-barrier + STT + Oersted solve.

Status: planned_contract / semantic_only until Milestones 1-2 land.
"""

import fullmag as fm

# %%
study = fm.study("inl_vpw34_tj8562_d600_tunnel_transport")
study.engine("fem")
study.device("auto", precision="double")
study.mode("strict")
study.interactive(False)

study.universe(
    mode="manual",
    size=(1200e-9, 1200e-9, 450e-9),
    center=(0.0, 0.0, 45e-9),
    padding=(0.0, 0.0, 0.0),
)

# %%
# Minimal conducting + magnetic stack around MgO (d = 600 nm)
bot_contact = study.geometry(
    fm.Cylinder(radius=450e-9, height=55e-9, name="bottom_contact_cun_ta").translate((0.0, 0.0, -27.5e-9)),
    name="bottom_contact_cun_ta",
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

# %%
# Coupled 3D Ohm + MgO broken-H1 Robin tunnel barrier (Formulation 2A)
mgo_barrier = fm.TunnelBarrierInterface(
    reference_side=saf_rl,
    free_side=fl_cofeb,
    ra_p=5.2e-12,
    tmr_0=2.08,
    v_half=0.50,
    bdr_c1_p=0.0,
    bdr_c2_p=0.45,
    bdr_c1_ap=0.05,
    bdr_c2_ap=1.10,
    torkance_dl_a1=2.95e-5,
    torkance_dl_a2=0.0,
    torkance_fl_b0=-1.0e-5,
    torkance_fl_b1=2.5e-6,
    torkance_fl_b2=1.8e-5,
    v_breakdown=1.0,
    refresh_mode="per_rk_stage",
    barrier_formulation="broken_h1_robin",
    reaction_on_reference=True,
)
study.add(mgo_barrier)
study.spin_torque(
    fm.InterfaceCppSTT(
        interface=mgo_barrier,
        realization="slonczewski_interface_flux.v1",
    )
)
study.current_transport(
    fm.CurrentTransport(
        model="ohmic_poisson",
        coupling="bidirectional",
        materials={
            "bottom_contact_cun_ta": fm.ChargeTransportMaterial(sigma_Spm=5.0e6),
            "saf_ref_cofeb": fm.ChargeTransportMaterial(sigma_Spm=9.1e5),
            "fl_interface_cofeb": fm.ChargeTransportMaterial(sigma_Spm=9.1e5),
            "fl_body_cofesib": fm.ChargeTransportMaterial(sigma_Spm=7.7e5),
        },
        boundaries=[
            fm.EquipotentialCurrentTerminal(
                surface="bottom_contact_cun_ta:bottom",
                current_A=2.0e-3,
                envelope=fm.ConstantEnvelope(1.0),
            ),
            fm.VoltageElectrode(
                surface="fl_body_cofesib:top",
                voltage_V=0.0,
                envelope=fm.ConstantEnvelope(1.0),
            ),
        ],
    )
)

# %%
study.solver(integrator="rk45", max_err=1.0e-5)
study.stages.add_run(
    until=10.0e-9,
    stage_id="dc_current_vortex_dynamics",
).autosave(
    fm.StageAutosave(
        table=fm.TableAutosave(
            every_time_s=0.05e-9,
            quantities=["t", "mx", "my", "mz"],
        ),
        fields=[],
    )
)
```

(problem-ir)=
## 6. Canonical ProblemIR Representation

```json
{
  "mtj_schema_version": "1.0.0",
  "requested_intent": {
    "engine": "fem",
    "device": "auto",
    "precision": "double",
    "mode": "strict"
  },
  "transport": {
    "tunnel_barriers": [
      {
        "id": "mgo_tunnel_interface_0",
        "schema_version": "mtj_tunnel_barrier.v1",
        "formula_version": "tunnel_barrier_bdr_torkance.fullmag.v1",
        "reference_side": {"object_id": "saf_ref_cofeb", "selector": "top"},
        "free_side": {"object_id": "fl_interface_cofeb", "selector": "bottom"},
        "normal": [0.0, 0.0, 1.0],
        "ra_p": 5.2e-12,
        "tmr_0": 2.08,
        "g_p": 1.923076923076923e11,
        "g_ap": 6.243756243756244e10,
        "v_half": 0.5,
        "bdr_c1_p": 0.0,
        "bdr_c2_p": 0.45,
        "bdr_c1_ap": 0.05,
        "bdr_c2_ap": 1.1,
        "torkance_dl_a1": 2.95e-5,
        "torkance_dl_a2": 0.0,
        "torkance_fl_b0": -1.0e-5,
        "torkance_fl_b1": 2.5e-6,
        "torkance_fl_b2": 1.8e-5,
        "v_breakdown": 1.0,
        "refresh_mode": "per_rk_stage",
        "barrier_formulation": "broken_h1_robin",
        "reaction_on_reference": true,
        "enabled": true
      }
    ]
  },
  "spin_torques": [
    {
      "kind": "interface_cpp_stt",
      "interface_id": "mgo_tunnel_interface_0",
      "realization": "slonczewski_interface_flux.v1"
    }
  ],
  "provenance": {
    "resolved_execution": {
      "status": "rejected_semantic_only",
      "operator_version": "fem_charge_tunnel_broken_h1_robin.v1",
      "reason": "TunnelBarrierInterface and InterfaceCppSTT await Milestone 1/2 backend admission"
    }
  }
}
```

### Normalization Rules
- Authoring `(ra_p, tmr_0)` deterministically derives `g_p = 1.0 / ra_p` and `g_ap = g_p / (1.0 + tmr_0)`, storing both authored and derived values in `ProblemIR` for round-trip fidelity.
- Supplying both `(ra_p, g_p)` or both `(tmr_0, g_ap)` is rejected unless mutually consistent within $10^{-12}$ relative tolerance.
- All polynomial bias parameters (`bdr_c1_p`, `bdr_c2_p`, `bdr_c1_ap`, `bdr_c2_ap`) are explicitly **chord conductance** coefficients (`tunnel_barrier_bdr_torkance.fullmag.v1`), never differential conductance coefficients.

(round-trip-and-failure-semantics)=
## 7. Round-Trip and Failure Semantics

- **Requested intent vs resolved execution:** `ProblemIR` preserves `requested_intent` (`engine`, `device` including `"auto"`, `barrier_formulation`, `refresh_mode`) separately from `resolved_execution` (selected concrete operator `fem_charge_tunnel_broken_h1_robin.v1` vs `fdm_charge_multilayer_fv_tunnel.v1`, linear solver, refresh counts, and GPU device identity). Forced GPU runs fail closed if native CUDA transport kernels are unavailable; zero silent CPU fallback is permitted.
- **Validation errors:**
  - Non-positive `ra_p`, `g_p`, `g_ap`, `v_half`, or `v_breakdown`; `g_ap > g_p`; negative `tmr_0`, `bdr_c2_p`, or `bdr_c2_ap`; non-finite torkances.
  - Non-positive tangent conductance $G_{\mathrm{diff}}(V) \le 0$ within $|V| < V_{\mathrm{BD}}$ (checked analytically before launching time integration).
  - Combining `InterfaceCppSTT` (`slonczewski_interface_flux.v1`) and homogenized `SlonczewskiSTT` (`slonczewski_thin_layer_homogenized.v1`) on the same magnetic target interface (mutually exclusive per `0960` §2.3).
  - Unbounded charge gauge (missing ground/reference electrode) or direct uniform Neumann current injection across an inhomogeneous MgO interface instead of a floating equipotential contact.
- **Unsupported combinations:**
  - Currently (HEAD `29fbab9b9b`), all `TunnelBarrierInterface` blocks, `InterfaceCppSTT`, multilayer FDM transport/STT/Oersted, FEM `MixingBrokenH1` (`steady_transport.cpp:50-52`), and all FEM GPU transport (`spin_transport.rs:1176-1181`) fail closed with typed planner errors.
  - Even post-Milestone 2, `barrier_formulation="volumetric_effective_sigma"` is rejected on FDM (FEM comparative Tier-2 path only); `refresh_mode="unit_bias_linear_scaling"` is rejected whenever any nonlinear bias coefficient (`bdr_c1_*`, `bdr_c2_*`, `v_half`, `torkance_dl_a2`, `torkance_fl_b2`) is active or magnetization evolves dynamically; conservative `add_relax` rejects active non-conservative STT (`validate_conservative_relaxation`).

(discrete-realization)=
## 8. Discrete Realization Across All Four Lanes

### 8.1 Milestone 1: Variable-$dz$ Multilayer FVM Charge + Tunnel Jump (`FDM CPU` and `FDM GPU`)
- **Finite-Volume Charge Assembly (`fdm_charge_multilayer_fv_tunnel.v1`):** Each conducting layer $l$ uses its native grid $(N_x, N_y, N_{z,l})$ with harmonic-mean face conductivities inside metallic blocks and across metallic spacers (`Ru`, `Ta`). Across the MgO face pair $(i, j)$ between top of `2.6 nm CoFe40B20` and bottom of `2.0 nm CoFe40B20`, the harmonic transmissibility is replaced directly by the area-weighted nonlinear chord conductance $T_{ij}^{\mathrm{MgO}} = g(\theta_{ij}, \Delta\Phi_{ij})\,\Delta x\,\Delta y$.
- **Linear & Nonlinear Solver:** For fixed $g$, the matrix is SPD (augmented by a 1-DOF floating equipotential row/column for current control), solved via PCG + AMG / algebraic block preconditioner on CPU and `cuDSS` / `hypre BoomerAMG` / `AmgX` on CUDA GPU; nonlinear $g(\theta, \Delta\Phi)$ converges in 2–4 damped Newton iterations to relative residual $< 10^{-10}$.
- **Torque & Oersted Coupling:** `InterfaceCppSTT` injects $\mathbf{T}_{\mathrm{SL},G}$ exclusively into the `2.0 nm CoFe40B20` bottom-face cells (and optionally reaction torque into `2.6 nm CoFe40B20` top-face cells) before the single Gilbert conversion (`0960`). Dynamic pillar Oersted evaluates the open-boundary cell-integrated Biot–Savart FFT (`0980`, cuFFT on FDM GPU) from the conservative face-reconstructed $\mathbf{J}_c(\mathbf{r},t)$.

### 8.2 Milestone 2: Broken-$H^1$ Subdomain-$P_1$ Robin FEM (`FEM CPU` and `FEM GPU`)
- **Canonical Tier-1 Realization (`fem_charge_tunnel_broken_h1_robin.v1`, Locked Decision 1):** Duplicate potential DOFs solely along the tagged zero-thickness MgO interface $\Gamma_{\mathrm{MgO}}$ (`broken-H1` subdomain-$P_1$ space) so $\Phi^-$ and $\Phi^+$ live independently on adjacent swept `prism6` layers without meshing a $1\;\mathrm{nm}$ slab. Assembling `eq-1020-broken-h1-weak` yields an SPD matrix solved via `hypre PCG + BoomerAMG` on `FEM CPU` (`backends/fem/cpu/mfem/transport/`) and native device-resident CUDA `hypre BoomerAMG` / `cuDSS` inside the new `backends/fem/gpu/cuda/transport/` module on `FEM GPU` (zero CPU fallback).

(mtj-1020-m2-2a-robin-charge-oracle)=
- **M2.2a CPU Steady Charge Oracle Specification (`fem_charge_tunnel_robin_hypre_cpu_v1`):**
  - **Mesh topology & space:** Requires a `split_coincident_pair` mesh (`MeshInterfacePairing.Mode = split_coincident_pair`) whose opposing $\Gamma_{\mathrm{MgO}}$ faces carry distinct DOF indices $(\Phi^-, \Phi^+)$ on subdomain $P_1$ while internal metallic layers remain $H^1$-continuous.
  - **Conductivity & variational residual:** Bulk conductance uses element-wise constant conductivity $\sigma_e > 0$ ($\int_{\Omega_c} \sigma_e \nabla\Phi\cdot\nabla v\,dV$). Across paired barrier facets $\Gamma_{\mathrm{MgO}}$, compute $\Delta\Phi = \Phi^- - \Phi^+$ and local cosine $\cos\theta = \mathbf{m}^- \cdot \mathbf{m}^+$ at surface quadrature points, evaluating the canonical Brinkman–Dynes–Rowell chord conductance $g_{\mathrm{BDR}}(\theta, \Delta\Phi)$ and differential conductance $G_{\mathrm{diff}}(\theta, \Delta\Phi) = g_{\mathrm{BDR}} + \Delta\Phi\,\partial g_{\mathrm{BDR}}/\partial\Delta\Phi$ (`eval_bdr_conductance`). The nonlinear barrier residual adds $\int_{\Gamma_{\mathrm{MgO}}} g_{\mathrm{BDR}}(\theta,\Delta\Phi)\,\Delta\Phi\,(v^- - v^+)\,dS$ and its exact Newton Jacobian term adds $\int_{\Gamma_{\mathrm{MgO}}} G_{\mathrm{diff}}(\theta,\Delta\Phi)\,(w^- - w^+)\,(v^- - v^+)\,dS$.
  - **Nonlinear solver & linear algebra:** Initialize from a linear Picard SPD solve using zero-bias chord $g_{\mathrm{BDR}}(\theta, 0) > 0$, then perform damped Newton-Raphson iterations with hypre `PCG + BoomerAMG` (using symmetric SPD chord fallback when local $G_{\mathrm{diff}} \le 0$ so the linear operator remains SPD). Apply Dirichlet electrode values $\Phi|_{\Gamma_{\mathrm{bot}}} = V_{\mathrm{bot}}$, $\Phi|_{\Gamma_{\mathrm{top}}} = V_{\mathrm{top}}$ by symmetric row/column elimination, and condense/constrain any floating metallic region marked equipotential to a single scalar terminal potential $V_I$ when requested.
  - **Diagnostics & outputs:** Report converged nodal potential $\Phi$, barrier voltage drop $\Delta\Phi_{\mathrm{mean}}$ and $|\Delta\Phi|_{\max}$ (for $V_{\mathrm{BD}}$ breakdown monitoring), integrated electrode/barrier current $I$, effective chord resistance $R_{\mathrm{eff}}$, Newton/linear iteration counts, and residual norms across the C ABI `native/include/fullmag_fem_mtj_transport.h`. Public coupled LLG/STT integration remains gated by `ERR_MTJ_BROKEN_H1_UNIMPLEMENTED` until Milestone 2.2c.
(mtj-1020-m2-2c-interface-stt)=
- **M2.2c Coupled FEM CPU Interface-STT & VCMA Stage Specification (`interface_stt` / `TunnelBarrierRobinSession`):**
  - **Pre-field stage transport evaluation:** Inside `rk_stage_rhs` and `rk_explicit_step`, before `compute_effective_fields_for_magnetization`, evaluate `TunnelBarrierRobinSession` with canonical sign $\Delta\Phi = \Phi^- - \Phi^+$, honoring the configured potential refresh policy (`per_stage`, `per_step`, or adaptive $\Delta\mathbf{m}$ threshold) and dielectric breakdown guard $|\Delta\Phi|_{\max} > V_{\mathrm{BD}}$. Publish the updated facet voltage array $\Delta\Phi_f$ into `BarrierVoltageView` directly in-place (preserving FSAL validity across accepted RK stages) prior to VCMA interfacial anisotropy evaluation.
  - **Lumped DG0 interface quadrature & angular-momentum normalization:** Assemble surface spin-transfer torque vectors onto paired $\Gamma_{\mathrm{MgO}}$ facets (`FL` and optionally `RL` when `reaction_on_reference` is enabled) using 6-point Dunavant triangle quadrature on `P1` magnetization traces, bias-dependent torkances $\tilde{\tau}_{\mathrm{DL}}(\Delta\Phi) = a_1 \Delta\Phi + a_2 \Delta\Phi^2$ and $\tilde{\tau}_{\mathrm{FL}}(\Delta\Phi) = b_0 + b_1 \Delta\Phi + b_2 \Delta\Phi^2$ (enforcing zero $b_0$ double counting when static `J1` interlayer exchange already carries the zero-bias field-like coupling), and DG0 $M_s$-weighted nodal mass $W_i = \sum_e M_{s,e}\int_e N_i\,dV$ (`compute_ms_weighted_nodal_mass`) so FL + RL torque sums match total surface angular-momentum exchange $\int_{\Gamma_{\mathrm{MgO}}} \boldsymbol{\tau}_{\mathrm{surf}}\,dS$ and agree with FDM M1.2 CPU transport.
  - **Single Gilbert conversion & transactional rollback:** Accumulate raw Gilbert-source spin torque $\mathbf{T}_{\mathrm{SL},G} = (\gamma_e / W_i)\,\boldsymbol{\tau}_{\mathrm{nodal},i}$ in `InterfaceSttWorkspace` and apply a single explicit LLG conversion $(\mathbf{T}_{\mathrm{SL},G} + \alpha_i (\mathbf{m}_i \times \mathbf{T}_{\mathrm{SL},G})) / (1 + \alpha_i^2)$ in `add_interface_stt_rhs_aos` after conservative effective-field and volume STT/SOT terms. `rk_step_transaction` snapshots and restores transport state and $\Delta\Phi_f$ views across rejected RK45 attempts.
(mtj-1020-m2-2d1-circuit-oersted)=
- **M2.2d-1 FEM CPU ExternalCircuit DAE & Dynamic Multi-Source Oersted (`MtjCircuitBridge`):**
  - **Stage-coupled circuit & tangent conductance:** When `ExternalCircuitIR` is admitted on FEM CPU FP64 `TimeEvolution`, `TunnelBarrierRobinSession::evaluate_tunnel_transport_stage` drives `MtjCircuitBridge::solve_stage` inside every RK substage using exact broken-$H^1$ chord and finite-difference tangent conductance $G_{\mathrm{tan}}(V_{\mathrm{junc}})$, exporting `mtj_*` / `spin_diode_*` scalars into `scalars.csv` and `mtj/electrical_final.v1.json`.
  - **Non-variational dynamic Oersted superposition:** `compute_pillar_oersted` evaluates Biot–Savart from $\mathbf{J}_c = -\sigma_e \nabla\Phi$ across conducting elements plus optional semi-infinite $\pm\hat{\mathbf{z}}$ lead closure, superposed with `AnalyticStrip` field-line basis (`1030`) inside `add_tunnel_transport_oersted_field` while leaving conservative `E_ext` and `E_total` invariant.
  - **M2.2d-2 split-interface airbox demag, physical-gap Oersted closure, and sweeps:** For `touching_split_interface` v3 meshes carrying `scalar_potential_tie_pairs`, `fullmag_fem_backend_create_v6_with_mtj_ties_v1` builds the Galerkin tie-reduced $H^1$ Poisson demag system (`PoissonRobin` / `PoissonDirichlet`), enforcing scalar-potential continuity across $\Gamma_{\mathrm{MgO}}$ while leaving $\mathbf{m}$, exchange, and nodal $\mathbf{H}_{\mathrm{demag}}$ split and matching conformal `E_demag` and `demag_phi` to $< 10^{-10}$; `matched_facet_pair` tunnel spacers close the Biot–Savart Oersted path across physical gaps, and persistent FEM CPU sessions execute `Hysteresis`, `IvSweep`, `BiasCurrentSweep`, and `RfFrequencySweep` (with `FredkinKoehler` on split interfaces and `SolvedAntennaDrive` remaining fail closed).
(mtj-1020-m2-2e-fem-gpu)=
- **M2.2e Native CUDA FEM GPU Broken-$H^1$ Transport, Circuit DAE, Interface-STT & Split-Demag Specification:**
  - **Device-resident linear & nonlinear broken-$H^1$ charge (`gpu_tunnel_transport_evaluate_stage`):** `backends/fem/gpu/cuda/transport/tunnel_barrier_robin_gpu.cu` builds the device CSR bulk Ohm + Robin interface system with `cuDSS` direct (`cudss_direct`) or `HYPRE` BoomerAMG device Krylov (`hypre_krylov`), solves nonlinear BDR & $V_{1/2}$ iterations via damped Newton on GPU, updates the device `BarrierVoltageView` $\Delta\Phi_f$ before VCMA evaluation, and invalidates cached transport state via `gpu_tunnel_transport_invalidate_solution` whenever `set_magnetization` mutates device $\mathbf{m}$.
  - **Device-resident Interface-STT, circuit DAE, Oersted & split-interface demag:** `backends/fem/gpu/cuda/transport/interface_stt_gpu.cu` (`gpu_rk_add_interface_stt_torque`) accumulates Dunavant-6 / DG0-$W_i$ interface STT + RL reaction torques on device prior to the single LLG Gilbert conversion; `backends/fem/gpu/cuda/transport/mtj_circuit_gpu_bridge.cu` (`MtjCircuitGpuBridge`) solves the implicit trapezoidal/BDF1 stage circuit DAE and 3D Biot–Savart pillar + `AnalyticStrip` Oersted superposition on device; `backends/fem/gpu/cuda/demag_poisson/operators.cpp` (`reduce_sparse_matrix_by_tie_classes_to_device_csr`) builds the tie-reduced split-interface airbox Poisson CSR operator on device; and RK45 device snapshots restore transport/circuit/$\Delta\Phi_f$ atomically across rejected steps with zero warm-step compute transfers (`hot_loop_compute_{h2d,d2h}_bytes == 0`).
  - **MFEM/HYPRE process-global policy & strict fail-closed bounds:** Because MFEM/HYPRE binds memory/execution policy (`host` vs `device`) process-globally per OS process, forced GPU tests isolate CPU and GPU phases across separate child processes (`mtj_m2_2e_fem_gpu_parity`). Forced `device="cuda"` accepts `"gpu" | "cuda"` in v3 meshing and `native_fem`, forbids silent CPU fallback (`ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN`), and keeps FP32, thermal noise ($T > 0$), `abm3`, `euler`, `SolvedAntennaDrive`, `FredkinKoehler` split-interface demag, and Tier-2 drift-diffusion fail-closed.
- **Conservative Current & Oersted (`0981`):** Reconstructs conservative $H(\mathrm{div})$ (`RT0`) current across the pillar and contacts for exact Biot–Savart (OE-F1) or $H(\mathrm{curl})$ vector-potential (OE-F2) Oersted evaluation.
- **Tier-2 Extension (`fem_charge_spin_broken_h1_mortar.v1` and `fem_charge_tunnel_volumetric_sigma.v1`, Milestone 3):** Upgrades the 1-component scalar system to the 4-component $(V, \boldsymbol{\mu}_s)$ non-symmetric coupled drift-diffusion operator (`GMRES/BiCGSTAB + BoomerAMG`) with Onsager-symmetric $G^{\uparrow\downarrow}$ jump conditions on `Ru`/`Ta` and either sharp tunnel-matrix jump (Formulation 2A) or comparative volumetric effective-$\sigma_{\mathrm{MgO}}(\theta)$ (Formulation 2B, [19]).

(implementation-mapping)=
## 9. Implementation Mapping (Backend Golden Masterplan Compliance)

All modules respect `docs/architecture/backend-golden-masterplan.md`: `backends/fem/include/context.hpp::Context` holds only an opaque typed `*RuntimeState` handle; zero transport or STT logic is placed in `backends/fem/src/mfem_bridge.cpp`.

| Subsystem | FDM CPU (Reference + Native) | FDM GPU (CUDA Native) | FEM CPU (MFEM Native) | FEM GPU (CUDA Native) |
| :--- | :--- | :--- | :--- | :--- |
| **3D Tunnel-Barrier Charge Solver** | `crates/fullmag-engine/src/fdm/cpu/transport/`, `backends/fdm/cpu/transport/` | `backends/fdm/gpu/cuda/transport/` | `backends/fem/cpu/mfem/transport/tunnel_barrier_robin.cpp` | `backends/fem/gpu/cuda/transport/tunnel_barrier_robin_gpu.cu` |
| **Interface-Flux STT & Torkances** | `crates/fullmag-engine/src/fdm/cpu/fields/direct_torques.rs`, `backends/fdm/cpu/interactions/mtj_stt/` | `backends/fdm/gpu/cuda/interactions/mtj_stt_kernels.cu` | `backends/fem/cpu/mfem/interactions/interface_stt.cpp` | `backends/fem/gpu/cuda/transport/interface_stt_gpu.cu` |
| **External Circuit & Pillar Oersted** | `backends/fdm/core/circuit_network.*`, `crates/fullmag-runner/src/fdm/cpu/multilayer_mtj_driver.rs` | `backends/fdm/gpu/cuda/` + `cufft` Oersted | `backends/fem/cpu/mfem/transport/mtj_circuit_bridge.cpp`, `tunnel_barrier_robin.cpp` | `backends/fem/gpu/cuda/transport/mtj_circuit_gpu_bridge.cu`, `tunnel_barrier_robin_gpu.cu` |
| **Tier-2 Spin-Diffusion & Mortar** | `crates/fullmag-engine/src/fdm/cpu/transport/coupled_charge_spin.rs` | `backends/fdm/gpu/cuda/transport/spin/` | `backends/fem/cpu/mfem/transport/` (`planned` M3) | `backends/fem/gpu/cuda/transport/` (`planned` M3) |
| **Planner / IR / DSL** | `packages/fullmag-py/src/fullmag/model/{mtj.py, spin_torque.py, current_transport.py}`, `crates/fullmag-plan/src/{mtj.rs, spin_torque.rs, spin_transport.rs}` | Same (forced GPU fail-closed) | Same | Same (forced GPU fail-closed) |

(validation)=
## 10. Validation and Qualification Gates

1. **1D Analytical Uniform-Texture Oracle:** Uniform P ($\theta = 0$), AP ($\theta = \pi$), and orthogonal ($\theta = \pi/2$) pillars must match closed-form series resistance $R = R_{\mathrm{metals}} + [A\,g(\theta, \Delta\Phi)]^{-1}$, Newton $I(V)$ curves, and exact Brinkman–Dynes–Rowell chord vs differential relation $d(V g_{\mathrm{chord}})/dV = G_{\mathrm{diff}}$ to $< 10^{-10}$ relative error (FP64).
2. **Angular Momentum Conservation & `0960` Sign Audit:** Verify $\iint_{\Gamma_{\mathrm{MgO}}} (\boldsymbol{\tau}_{\mathrm{FL}}^{\mathrm{FL}} + \boldsymbol{\tau}_{\mathrm{FL}}^{\mathrm{RL}})\,dS = \mathbf{0}$ to machine precision; verify $+I_{\mathrm{DC}}$ ($J_n > 0$, electrons $\mathrm{FL} \to \mathrm{RL}$) drives $\mathbf{m}_{\mathrm{FL}}$ toward AP while generating CW-from-bottom Oersted field ($C = +1$); verify $\Lambda_{\mathrm{MTJ}} = \sqrt{1+\mathrm{TMR}_0}$ reproduces Slonczewski (2005) current-normalized torque asymmetry.
3. **Vortex Current Crowding & Lateral Shunting:** On a $d = 1000\;\mathrm{nm}$, $RA_{\mathrm{P}} = 5\;\Omega\cdot\mu\mathrm{m}^2$, $\mathrm{TMR}_0 = 200\%$ vortex pillar with `80 nm CoFeSiB`, verify $\max J_n / \min J_n \approx 3$ across the vortex lobes, $\nabla\cdot\mathbf{J}_c = 0$ to solver tolerance, and FEM (`2A`) $\leftrightarrow$ FDM multilayer FVM agreement within $< 1\%$ on integrated $R(0)$ and spatial $\mathbf{J}_c(\mathbf{r})$.
4. **Tier-2 Onsager Reciprocity & `2A` vs `2B` Cross-Check:** Verify discrete Onsager symmetry of the metallic FM/NM $G_\uparrow, G_\downarrow, G^{\uparrow\downarrow}$ coupling matrix to $< 10^{-12}$, and cross-check Tier-2 `Formulation 2A` against comparative Fiorentini `Formulation 2B` in the linear bias regime on an ultra-scaled $d = 40\;\mathrm{nm}$ p-MTJ.
5. **Four-Lane Runtime & Parity Gate:** Managed CPU and real CUDA runtime tests verifying FDM CPU $\leftrightarrow$ FDM GPU and FEM CPU $\leftrightarrow$ FEM GPU parity ($< 10^{-7}$ relative error in FP64 on $\Phi, \mathbf{J}_c, \mathbf{T}_{\mathrm{SL},G}, \mathbf{H}_{\mathrm{oe}}$) and zero silent CPU fallback on forced GPU lanes (`1050` Benchmarks B2, B4, B6).

(limitations)=
## 11. Limitations

- **Ballistic quantum coherence inside MgO is parameterized, not *ab initio*:** Coherent $\Delta_1$ band filtering, inelastic magnon roll-off ($V_{1/2}$), and Sankey–Kubota bias torkances ($a_1, a_2, b_0, b_1, b_2$) are constitutive inputs calibrated against CIPT/ST-FMR data rather than computed via atomistic NEGF+DFT.
- **No dynamic pinhole dielectric breakdown evolution:** The breakdown guard $\rho_{\mathrm{BD}} = \max|\Delta\Phi|/V_{\mathrm{BD}}$ monitors soft/hard breakdown thresholds [20, 21] and halts or flags unphysical excursions, but does not dynamically nucleate stochastic oxygen-vacancy filaments inside the barrier.
- **No self-consistent 3D lattice heat transport yet:** Local Joule dissipation $p_J = \mathbf{J}_c\cdot\mathbf{E}$ and barrier heat flux $q_{\mathrm{MgO}} = J_n\Delta\Phi$ are exported as observables (`1040`), while dynamic Fourier thermal diffusion $T(\mathbf{r}, t)$ coupled back into $M_s(T)$ and sLLG thermal noise remains a post-Milestone 3 extension.

(scientific-bibliography)=
## 12. Scientific Bibliography

1. W. H. Butler, X.-G. Zhang, T. C. Schulthess, and J. M. MacLaren, *"Spin-dependent tunneling conductance of Fe|MgO|Fe sandwiches"*, *Phys. Rev. B* **63**, 054416 (2001). DOI: [`10.1103/PhysRevB.63.054416`](https://doi.org/10.1103/PhysRevB.63.054416)
2. J. C. Slonczewski, *"Conductance and exchange coupling of two ferromagnets separated by a tunneling barrier"*, *Phys. Rev. B* **39**, 6995 (1989). DOI: [`10.1103/PhysRevB.39.6995`](https://doi.org/10.1103/PhysRevB.39.6995)
3. J. C. Slonczewski, *"Currents, torques, and polarization factors in magnetic tunnel junctions"*, *Phys. Rev. B* **71**, 024411 (2005). DOI: [`10.1103/PhysRevB.71.024411`](https://doi.org/10.1103/PhysRevB.71.024411)
4. M. Jullière, *"Tunneling between ferromagnetic films"*, *Phys. Lett. A* **54**, 225–226 (1975). DOI: [`10.1016/0375-9601(75)90174-7`](https://doi.org/10.1016/0375-9601(75)90174-7)
5. W. F. Brinkman, R. C. Dynes, and J. M. Rowell, *"Tunneling Conductance of Asymmetrical Barriers"*, *J. Appl. Phys.* **41**, 1915 (1970). DOI: [`10.1063/1.1659141`](https://doi.org/10.1063/1.1659141)
6. J. G. Simmons, *"Generalized Formula for the Electric Tunnel Effect between Similar Electrodes Separated by a Thin Insulating Film"*, *J. Appl. Phys.* **34**, 1793 (1963). DOI: [`10.1063/1.1702682`](https://doi.org/10.1063/1.1702682)
7. J. C. Slonczewski and J. Z. Sun, *"Theory of voltage-driven current and torque in magnetic tunnel junctions"*, *J. Magn. Magn. Mater.* **310**, 169–175 (2007). DOI: [`10.1016/j.jmmm.2006.10.507`](https://doi.org/10.1016/j.jmmm.2006.10.507)
8. J. C. Sankey, Y.-T. Cui, J. Z. Sun, J. C. Slonczewski, R. A. Buhrman, and D. C. Ralph, *"Measurement of the spin-transfer-torque vector in magnetic tunnel junctions"*, *Nature Physics* **4**, 67–71 (2008). DOI: [`10.1038/nphys783`](https://doi.org/10.1038/nphys783)
9. H. Kubota et al., *"Quantitative measurement of voltage dependence of spin-transfer torque in MgO-based magnetic tunnel junctions"*, *Nature Physics* **4**, 37–41 (2008). DOI: [`10.1038/nphys784`](https://doi.org/10.1038/nphys784)
10. J. Xiao, A. Zangwill, and M. D. Stiles, *"Boltzmann test of Slonczewski's theory of spin-transfer torque"*, *Phys. Rev. B* **70**, 172405 (2004). DOI: [`10.1103/PhysRevB.70.172405`](https://doi.org/10.1103/PhysRevB.70.172405)
11. T. Valet and A. Fert, *"Theory of the perpendicular magnetoresistance in magnetic multilayers"*, *Phys. Rev. B* **48**, 7099 (1993). DOI: [`10.1103/PhysRevB.48.7099`](https://doi.org/10.1103/PhysRevB.48.7099)
12. S. Zhang, P. M. Levy, and A. Fert, *"Mechanisms of Spin-Polarized Current-Driven Magnetization Switching"*, *Phys. Rev. Lett.* **88**, 236601 (2002). DOI: [`10.1103/PhysRevLett.88.236601`](https://doi.org/10.1103/PhysRevLett.88.236601)
13. C. Abert, M. Ruggeri, F. Bruckner, C. Vogler, G. Hrkac, D. Praetorius, and D. Suess, *"A three-dimensional spin-diffusion model for micromagnetics"*, *Sci. Rep.* **5**, 14855 (2015). DOI: [`10.1038/srep14855`](https://doi.org/10.1038/srep14855)
14. C. Abert, M. Ruggeri, F. Bruckner, C. Vogler, A. Manchon, D. Praetorius, and D. Suess, *"A self-consistent spin-diffusion model for micromagnetics"*, *Sci. Rep.* **6** (2016). DOI: [`10.1038/s41598-016-0019-y`](https://doi.org/10.1038/s41598-016-0019-y)
15. C. Abert, *"Micromagnetics and spintronics: models and numerical methods"*, *Eur. Phys. J. B* **92**, 120 (2019). DOI: [`10.1140/epjb/e2019-90599-6`](https://doi.org/10.1140/epjb/e2019-90599-6)
16. A. Brataas, Yu. V. Nazarov, and G. E. W. Bauer, *"Finite-Element Theory of Transport in Ferromagnet–Normal Metal Systems"*, *Phys. Rev. Lett.* **84**, 2481 (2000). DOI: [`10.1103/PhysRevLett.84.2481`](https://doi.org/10.1103/PhysRevLett.84.2481)
17. A. Brataas, G. E. W. Bauer, and P. J. Kelly, *"Non-collinear magnetoelectronics"*, *Phys. Rep.* **427**, 157–255 (2006). DOI: [`10.1016/j.physrep.2006.01.001`](https://doi.org/10.1016/j.physrep.2006.01.001)
18. S. Lepadatu, *"Boris computational spintronics—High performance multi-mesh magnetic and spin transport modeling software"*, *J. Appl. Phys.* **128**, 243902 (2020). DOI: [`10.1063/5.0024382`](https://doi.org/10.1063/5.0024382)
19. S. Fiorentini, M. Bendra, J. Ender, R. L. de Orio, W. Goes, S. Selberherr, and V. Sverdlov, *"Spin and charge drift-diffusion in ultra-scaled MRAM cells"*, *Sci. Rep.* **12**, 20958 (2022). DOI: [`10.1038/s41598-022-25586-4`](https://doi.org/10.1038/s41598-022-25586-4)
20. S. Amara-Dababi et al., *"Charge trapping-detrapping mechanism of barrier breakdown in MgO magnetic tunnel junctions"*, *Appl. Phys. Lett.* **99**, 083501 (2011). DOI: [`10.1063/1.3615654`](https://doi.org/10.1063/1.3615654)
21. S. Amara-Dababi, H. Béa, R. C. Sousa, K. Mackay, and B. Dieny, *"Modelling of time-dependent dielectric barrier breakdown mechanisms in MgO-based magnetic tunnel junctions"*, *J. Phys. D: Appl. Phys.* **45**, 295002 (2012). DOI: [`10.1088/0022-3727/45/29/295002`](https://doi.org/10.1088/0022-3727/45/29/295002)
22. R. Chang, S. Li, M. V. Lubarda, B. Livshitz, and V. Lomakin, *"FastMag: Fast micromagnetic simulator for complex magnetic structures (invited)"*, *J. Appl. Phys.* **109**, 07D358 (2011). DOI: [`10.1063/1.3563081`](https://doi.org/10.1063/1.3563081)

(source-code-index)=
## 13. Source-Code Index

| Source ID | Repository-Relative Path | Symbol / Anchor | Responsibility | Lane Scope | Evidence Status |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `py-current-transport` | `packages/fullmag-py/src/fullmag/model/current_transport.py` | `class CurrentTransport` | Public 3D charge transport model definition | All 4 lanes (authoring) | `implemented_partial` |
| `py-equipotential-terminal` | `packages/fullmag-py/src/fullmag/model/current_transport.py` | `class EquipotentialCurrentTerminal` | Floating equipotential total-current boundary condition | All 4 lanes (authoring) | `implemented_partial` |
| `py-interface-cpp-stt` | `packages/fullmag-py/src/fullmag/model/spin_torque.py` | `class InterfaceCppSTT` | Semantic-only public placeholder for interface-flux CPP STT | All 4 lanes (authoring) | `semantic_only` |
| `py-spin-drift-diffusion` | `packages/fullmag-py/src/fullmag/model/spin_transport.py` | `class SpinDriftDiffusion` | Public 3D Valet–Fert spin-charge drift-diffusion model | All 4 lanes (authoring) | `implemented_partial` |
| `py-mixing-interface` | `packages/fullmag-py/src/fullmag/model/spin_transport.py` | `class MixingConductanceSpinInterface` | Public metallic FM/NM Brataas–Nazarov–Bauer $G^{\uparrow\downarrow}$ interface | All 4 lanes (authoring) | `implemented_partial` |
| `fdm-cpu-slonc` | `crates/fullmag-engine/src/fdm/cpu/fields/direct_torques.rs` | `slonczewski_prefactor` | Canonical `slonczewski.fullmag.v2` prefactor on FDM CPU reference | FDM CPU | `implemented_partial` |
| `fdm-gpu-slonc` | `backends/fdm/gpu/cuda/integrators/prescribed_spin_torques_fp64.cuh` | `add_prescribed_spin_torques_fp64` | Canonical `slonczewski.fullmag.v2` direct-torque kernel on FDM GPU | FDM GPU | `implemented_partial` |
| `fem-cpu-slonc` | `backends/fem/cpu/mfem/interactions/stt_slonczewski.cpp` | `add_slonczewski_stt_rhs_aos` | Canonical `slonczewski.fullmag.v2` direct-torque kernel on FEM CPU | FEM CPU | `implemented_partial` |
| `fem-gpu-slonc` | `backends/fem/gpu/cuda/interactions/stt/stt_kernels.cu` | `slonczewski_stt_rhs_kernel` | Canonical `slonczewski.fullmag.v2` CUDA direct-torque kernel on FEM GPU | FEM GPU | `implemented_partial` |
| `fdm-cpu-coupled-transport` | `crates/fullmag-engine/src/fdm/cpu/transport/coupled_charge_spin.rs` | `CoupledChargeSpinProblem` | Single-grid reference 3D Valet–Fert charge+spin solver | FDM CPU | `implemented_partial` |
| `fem-cpu-rt0-oersted` | `backends/fem/cpu/mfem/transport/conservative_current_view.cpp` | `solve_weighted_rt0_projection` | Sparse KKT conservative $H(\mathrm{div})$ RT0 current projection for Oersted | FEM CPU | `implemented_partial` |
| `plan-spin-torque-gate` | `crates/fullmag-plan/src/spin_torque.rs` | `resolve_legacy_spin_torque` | Planner gate enforcing `slonczewski.fullmag.v2` and fail-closing `InterfaceCppSTT` | All 4 lanes (planner) | `verified_fail_closed` |
| `plan-fem-transport-gate` | `crates/fullmag-plan/src/spin_transport.rs` | `resolve_m1_fem_spin_transport` | Planner gate admitting bounded FEM CPU M1 and fail-closing FEM GPU / broken-$H^1$ | FEM CPU/GPU (planner) | `verified_fail_closed` |
| `contract-tunnel-charge` | `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md` | `DOC-ANCHOR:mtj-1020-tunnel-charge-contract` | Normative Tier-1 3D Ohm + sharp MgO jump condition contract | All 4 lanes | `planned_contract` |
| `contract-bdr-conductance` | `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md` | `DOC-ANCHOR:mtj-1020-bdr-conductance-contract` | Normative coherent $\Delta_1$ and Brinkman–Dynes–Rowell chord conductance contract | All 4 lanes | `planned_contract` |
| `contract-torkance-stt` | `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md` | `DOC-ANCHOR:mtj-1020-torkance-stt-contract` | Normative Sankey–Kubota bias-dependent DL/FL torkance and RL reaction contract | All 4 lanes | `planned_contract` |
| `contract-broken-h1` | `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md` | `DOC-ANCHOR:mtj-1020-broken-h1-mortar-contract` | Normative Tier-1 broken-$H^1$ subdomain-$P_1$ SPD Robin weak form (`Formulation 2A`) | FEM CPU/GPU | `planned_contract` |
| `contract-m2-2a-robin-oracle` | `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md` | `DOC-ANCHOR:mtj-1020-m2-2a-robin-charge-oracle` | M2.2a CPU standalone broken-$H^1$ Robin steady charge oracle specification (`fem_charge_tunnel_broken_h1_robin.v1`) | FEM CPU | `planned_contract` |
| `plan-fem-tunnel-transport` | `crates/fullmag-plan/src/mtj.rs` | `resolve_fem_mtj_tunnel_transport` | M2.2a FEM broken-$H^1$ Robin tunnel transport descriptor and split-DOF/terminal resolution | FEM CPU | `contract_test` |
| `fem-cpu-tunnel-robin-c-api` | `backends/fem/cpu/mfem/transport/tunnel_barrier_robin_c_api.cpp` | `fullmag_fem_mtj_tunnel_robin_solve_cpu_v1` | M2.2a standalone MFEM CPU broken-$H^1$ Robin steady charge oracle C ABI (`fem_charge_tunnel_robin_hypre_cpu_v1`) | FEM CPU | `contract_test` |
| `fem-cpu-tunnel-transport-config` | `backends/fem/cpu/mfem/transport/tunnel_barrier_robin_c_api.cpp` | `fullmag_fem_mtj_configure_tunnel_transport_v1` | M2.2c persistent coupled broken-$H^1$ Robin tunnel transport configuration C ABI | FEM CPU | `contract_test` |
| `fem-cpu-interface-stt` | `backends/fem/cpu/mfem/interactions/interface_stt.cpp` | `assemble_interface_stt_gilbert_source` | M2.2c Dunavant-6 / DG0-$W_i$ interfacial spin-transfer torque and reaction torque assembly | FEM CPU | `contract_test` |
| `runner-fem-tunnel-transport` | `crates/fullmag-runner/src/native_fem/mtj_transport.rs` | `configure_from_plan` | M2.2c/M2.2d-1 Rust runner lowering for coupled FEM CPU broken-$H^1$ tunnel transport, `ExternalCircuit`, and Oersted | FEM CPU | `contract_test` |
| `fem-cpu-configure-circuit-api` | `backends/fem/cpu/mfem/transport/tunnel_barrier_robin_c_api.cpp` | `fullmag_fem_mtj_configure_circuit_v1` | M2.2d-1 C ABI configuration for FEM CPU `ExternalCircuit` DAE and dynamic Oersted | FEM CPU | `contract_test` |
| `fem-cpu-circuit-bridge` | `backends/fem/cpu/mfem/transport/mtj_circuit_bridge.cpp` | `MtjCircuitBridge::solve_stage` | M2.2d-1 FEM CPU implicit trapezoidal/BDF1 stage-coupled circuit DAE bridge | FEM CPU | `contract_test` |
| `fem-cpu-pillar-oersted` | `backends/fem/cpu/mfem/transport/tunnel_barrier_robin.cpp` | `compute_pillar_oersted` | M2.2d-1 3D Biot–Savart pillar Oersted evaluation with semi-infinite lead closure | FEM CPU | `contract_test` |
| `test-fem-m22d1-oersted` | `crates/fullmag-runner/tests/mtj_m2_2d_fem_circuit_oersted.rs` | `fem_m22d1_pillar_oersted_is_nonvariational_and_reverses_with_polarity` | M2.2d-1 non-variational energy invariance and polarity-reversal gate for FEM pillar Oersted | FEM CPU | `contract_test` |
| `fem-cpu-tie-demag` | `backends/fem/src/api.cpp` | `fullmag_fem_backend_create_v6_with_mtj_ties_v1` | M2.2d-2 C ABI backend creation passing `scalar_potential_tie_pairs` for split-interface airbox Poisson demag | FEM CPU | `contract_test` |
| `test-fem-m22d2-demag-sweeps` | `crates/fullmag-runner/tests/mtj_m2_2d2_fem_demag_sweeps.rs` | `fem_m22d2_split_interface_airbox_demag_continuity_and_conformal_parity` | M2.2d-2 split-interface airbox `PoissonRobin`/`PoissonDirichlet` continuity and conformal parity gate | FEM CPU | `contract_test` |
| `fem-gpu-tunnel-eval` | `backends/fem/gpu/cuda/transport/tunnel_barrier_robin_gpu.cu` | `facet_robin_assemble_kernel` | M2.2e CUDA broken-$H^1$ Robin linear/nonlinear barrier charge and BDR conductance assembly kernel | FEM GPU | `contract_test` |
| `fem-gpu-interface-stt` | `backends/fem/gpu/cuda/transport/interface_stt_gpu.hpp` | `gpu_rk_add_interface_stt_torque` | M2.2e CUDA Dunavant-6 / DG0-$W_i$ interface STT and reaction torque assembly prior to Gilbert conversion | FEM GPU | `contract_test` |
| `fem-gpu-tie-csr` | `backends/fem/gpu/cuda/demag_poisson/operators.cpp` | `reduce_sparse_matrix_by_tie_classes_to_device_csr` | M2.2e device CSR tie-class reduction for split-interface airbox Poisson demagnetization | FEM GPU | `contract_test` |
| `test-fem-m22e-time-evo` | `crates/fullmag-runner/tests/mtj_m2_2e_fem_gpu_parity.rs` | `fem_gpu_time_evolution_linear_and_nonlinear_bdr_vcma_stt_split_demag_parity` | M2.2e RTX 3080 FEM CPU↔GPU parity gate (`cudss_direct`, `hypre_krylov`, BDR, VCMA, STT, split-interface demag) | FEM CPU/GPU | `contract_test` |
| `test-fem-m22e-cone-b4` | `crates/fullmag-runner/tests/mtj_m2_2e_fem_gpu_parity.rs` | `fem_gpu_tapered_cone_vortex_b4_chirality_and_rectenna_parity` | M2.2e tapered `cone_frustum` B4 vortex chirality ($C=\pm 1$) and `SeriesRectenna` FEM CPU↔GPU parity gate | FEM CPU/GPU | `contract_test` |
| `contract-m2-2c-interface-stt` | `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md` | `DOC-ANCHOR:mtj-1020-m2-2c-interface-stt` | M2.2c coupled FEM CPU broken-$H^1$ Robin stage transport, VCMA view update, and Dunavant-6 / DG0-$W_i$ interface STT specification | FEM CPU | `planned_contract` |
| `contract-m2-2e-fem-gpu` | `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md` | `DOC-ANCHOR:mtj-1020-m2-2e-fem-gpu` | M2.2e native CUDA FEM GPU broken-$H^1$ Robin transport, circuit DAE, interface STT, split demag, and process-isolation rules | FEM GPU | `planned_contract` |
| `contract-tier2-dd` | `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md` | `DOC-ANCHOR:mtj-1020-drift-diffusion-tier2-contract` | Normative Tier-2 3D Valet–Fert + Onsager $G^{\uparrow\downarrow}$ + `2A`/`2B` barrier contract | All 4 lanes | `planned_contract` |
| `contract-pillar-oersted` | `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md` | `DOC-ANCHOR:mtj-1020-multilayer-oersted-contract` | Normative dynamic non-uniform pillar Oersted and breakdown watch contract | All 4 lanes | `planned_contract` |
