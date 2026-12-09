# MTJ Electrical Observables, RF Spin-Diode Demodulation, Sweeps, and Vortex Core Diagnostics

- **Status:** Draft — implementation-blocking normative physics and observables contract (`implemented_partial`)
- **Owners:** Fullmag core
- **Last updated:** 2026-12-05
- **Related Physics Notes:** `docs/physics/0600-fem-eigenmodes-linearized-llg.md`, `docs/physics/0930-hysteresis-sweep-semantics.md`, `docs/physics/0940-topological-charge-observable.md`, `docs/physics/0970-planar-monitor-sampling-and-projection.md`, `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md`, `docs/physics/1030-mtj-lumped-external-circuit-bias-tee-and-rectenna-coupling.md`, `docs/physics/1050-inl-vpw34-tj8562-vortex-mtj-validation-suite.md`
- **Related ADRs & Specs:** `docs/adr/0089-mtj-external-circuit-and-electrical-observables-contract.md`, `docs/specs/mtj-dynamics-runtime-contract-v1.md`
- **Formula & Operator Versions:** `mtj_electrical_observables.fullmag.v1`, `mtj_spin_diode_lockin.fullmag.v1`, `vortex_core_state.fullmag.v1`, `vortex_core_local_energy.fullmag.v1`, `spatial_fft_mode_map.fullmag.v1`

(problem-statement)=
## 1. Problem Statement

Experimental characterization of vortex-based Magnetic Tunnel Junctions—exemplified by the INL Braga `VPW34-TJ8562` characterization suite (`inl-jenkins-mtj-spec.md`)—does not directly measure raw 3D magnetization fields $\mathbf{m}(\mathbf{r}, t)$. Instead, experiments measure terminal electrical observables and derived dynamical signatures:

1. **DC transfer curves and hysteresis $R(H_y)$ / $\mathrm{TMR}(H_y)$ (INL Figs. 1, 18c, 30, 39, 41):** Require per-layer magnetization projections ($\langle\mathbf{m}_{\mathrm{PL}}\rangle, \langle\mathbf{m}_{\mathrm{RL}}\rangle, \langle\mathbf{m}_{\mathrm{FL}}\rangle$ to resolve SAF spin-flop vs free-layer vortex expulsion) alongside self-consistent terminal resistance $R_{\mathrm{MTJ}}(H_y)$, conductance $G_{\mathrm{MTJ}}(H_y)$, and optional concurrent DC bias current $I_{\mathrm{dc}}$.
2. **Bias-dependent $I(V)$ / $R(I)$ curves and dielectric breakdown monitoring (INL Fig. 20):** Require structured bias sweeps (`add_iv_sweep`, `add_bias_current_sweep`) tracking instantaneous $V_{\mathrm{junc}}$, $I_{\mathrm{MTJ}}$, Joule dissipation $P_J$, and peak barrier electric stress $\eta_{\mathrm{bd}} = \max|\Delta\Phi|/V_{\mathrm{bd}}$.
3. **RF spin-diode rectification and energy harvesting (INL Figs. 21–22, 25b, 28–29, 40–41):** Require exact integer-cycle time-domain averaging and lock-in demodulation (`add_rf_frequency_sweep`) producing rectified DC voltage $V_{\mathrm{rec}}$, in-phase/quadrature harmonics $(V_{\mathrm{in\text{-}phase}}, V_{\mathrm{quad}})$, zero-bias sensitivity $\mathcal{S} = |V_{\mathrm{rec}}|/P_{\mathrm{inc}}$, passive zero-DC-bias RF-to-DC harvesting efficiency $\eta_{\mathrm{RF\to DC}}$, and chirality parity separation $\Delta V_{\mathrm{chir}}(H_y) = V_{\mathrm{rec}}(+1) - V_{\mathrm{rec}}(-1)$.
4. **Vortex core topology, granular pinning landscape, and broadband GHz mode maps (INL Figs. 23–25, 26–29, 32–33):** Require an **online polarity-agnostic** 5-field vortex core tracker $(x_m, y_m, P, C, r_{\mathrm{core}})$ fixing the $+m_z$ preference bias in existing `analysis/vortex.py:track_vortex_core`, a moving-aperture core-local energy integral $E_{\mathrm{core}}(\mathbf{X}_c)$ ($r_{\mathrm{ap}} = 16\;\mathrm{nm}$, exposing granular pinning pockets buried beneath the smooth global energy), and pixelwise 2D spatial FFT amplitude and phase maps $|\tilde{m}_\alpha(x, y, f)|, \arg\tilde{m}_\alpha(x, y, f)$ separating gyrotropic, CCW/CW azimuthal, hybrid standing, and edge spin-wave eigenmodes.

This note defines the canonical equations, `QuantityId` wire names, stage builders, analysis helpers, `ProblemIR` serialization, and four-lane realization boundaries for all MTJ electrical, spin-diode, and vortex diagnostics.

(governing-equations)=
## 2. Governing Equations

(contract-1040-electrical-quantities)=
### 2.1 Terminal Electrical Observables, Joule Dissipation, and Breakdown Ratio

Given the instantaneous 3D charge-transport solution ($\Phi$, $\mathbf{E} = -\nabla\Phi$, $\mathbf{J}_c$) and MgO barrier normal flux $J_n(\mathbf{r}_s, t) = g(\theta, \Delta\Phi)\,\Delta\Phi$ across $\Gamma_{\mathrm{MgO}}$ (`1020`, with $\Delta\Phi = \Phi_{\mathrm{RL}} - \Phi_{\mathrm{FL}}$ and $\hat{\mathbf{n}}_{\mathrm{stack}}$ oriented RL $\to$ FL), the instantaneous intrinsic junction current, chord conductance, resistance, and effective tunnel magnetoresistance (referenced to the zero-bias parallel resistance $R_P$) are:

```{math}
:label: eq-1040-terminal-scalars
I_{\mathrm{MTJ}}(t) = \iint_{\Gamma_{\mathrm{MgO}}} J_n(\mathbf{r}_s, t)\,\mathrm{d}S, \qquad
G_{\mathrm{MTJ}}(t) = \frac{I_{\mathrm{MTJ}}(t)}{V_{\mathrm{junc}}(t)}, \qquad
R_{\mathrm{MTJ}}(t) = \frac{1}{G_{\mathrm{MTJ}}(t)}, \qquad
\mathrm{TMR}_{\mathrm{eff}}(t) = \frac{R_{\mathrm{MTJ}}(t) - R_P}{R_P}.
```

In the zero-bias static limit ($V_{\mathrm{junc}} \to 0$), $G_{\mathrm{MTJ}}$ is evaluated directly from the unit-bias linear solve ($V_{\mathrm{junc}} = 1\;\mathrm{V}$) so $R_{\mathrm{MTJ}}$ remains well-defined at zero current. Total instantaneous Joule heating power $P_J(t)$ across the conducting volume $\Omega_c$ and tunnel barrier $\Gamma_{\mathrm{MgO}}$, together with the dimensionless dielectric breakdown stress ratio $\eta_{\mathrm{bd}}(t)$ against critical rupture voltage $V_{\mathrm{bd}} > 0$, are:

```{math}
:label: eq-1040-joule-breakdown
P_J(t) = \int_{\Omega_c} \mathbf{J}_c(\mathbf{r}, t) \cdot \mathbf{E}(\mathbf{r}, t)\,\mathrm{d}V + \iint_{\Gamma_{\mathrm{MgO}}} J_n(\mathbf{r}_s, t)\,\Delta\Phi(\mathbf{r}_s, t)\,\mathrm{d}S, \qquad
\eta_{\mathrm{bd}}(t) = \frac{1}{V_{\mathrm{bd}}}\max_{\mathbf{r}_s \in \Gamma_{\mathrm{MgO}}} \left|\Delta\Phi(\mathbf{r}_s, t)\right|.
```

(contract-1040-spin-diode-lockin)=
### 2.2 Time-Domain Spin-Diode Rectification, Lock-In Demodulation, and Harvesting Efficiency

After discarding a transient interval $t_0 = N_{\mathrm{tr}} T$ ($T = 1/f_{\mathrm{rf}}$) under periodic RF excitation (`1030`), the exact nonlinear time-domain rectified DC voltage averaged over $N_c \ge 1$ integer RF periods is:

```{math}
:label: eq-1040-spin-diode-dc
V_{\mathrm{rec}} = \frac{1}{N_c T}\int_{t_0}^{t_0 + N_c T} V_{\mathrm{node}}(t)\,\mathrm{d}t,
```

which under passive open-circuit DC detection ($I_{\mathrm{dc}} = 0$, $R_{\mathrm{load}} \to \infty$, $R_p \to \infty$) with no applied DC bias or source equals $\langle I_{\mathrm{MTJ}}(t)\,R_{\mathrm{MTJ}}(t)\rangle_T$. For passive zero-DC-bias RF energy harvesting into a finite DC load $R_{\mathrm{load}}$ across the bias-tee DC port (assuming $R_p \gg R_0$, where $R_0 = \langle R_{\mathrm{MTJ}}\rangle_T$ and $\delta R_{\mathrm{MTJ}} = R_{\mathrm{MTJ}} - R_0$; for finite shunt leakage replace $R_0 \to R_0 \parallel R_p$), the harvested load voltage, DC output power, RF-to-DC efficiency, and zero-bias spin-diode sensitivity are:

```{math}
:label: eq-1040-harvesting-sensitivity
V_{\mathrm{DC,load}} = \frac{R_{\mathrm{load}}}{R_{\mathrm{load}} + R_0 + R_s}\,\langle I_{\mathrm{rf}}(t)\,\delta R_{\mathrm{MTJ}}(t)\rangle_T, \qquad
P_{\mathrm{DC,load}} = \frac{V_{\mathrm{DC,load}}^2}{R_{\mathrm{load}}}, \qquad
\eta_{\mathrm{RF\to DC}} = \frac{P_{\mathrm{DC,load}}}{P_{\mathrm{inc}}}, \qquad
\mathcal{S} = \frac{|V_{\mathrm{rec}}|}{P_{\mathrm{inc}}}.
```

The RF-to-DC ratio is an efficiency only for passive zero-DC-bias operation with no DC source connected. For a non-zero DC bias, compare time-averaged load power from the RF-on run with a matched RF-off run at the same bias, load, temperature, and magnetic operating point. Report that incremental power separately from signed DC-source work and RF input at the same declared system boundary; without that energy accounting, do not label biased output as RF-to-DC efficiency.

To decompose the fundamental-harmonic RF response directly in the time domain without storing full high-rate voltage waveforms, the solver accumulates integer-cycle lock-in quadrature projections at carrier frequency $\omega = 2\pi f_{\mathrm{rf}}$:

```{math}
:label: eq-1040-lockin-quadrature
V_{\mathrm{in\text{-}phase}} = \frac{2}{N_c T}\int_{t_0}^{t_0 + N_c T} V_{\mathrm{node}}(t)\cos(\omega t)\,\mathrm{d}t, \qquad
V_{\mathrm{quad}} = \frac{2}{N_c T}\int_{t_0}^{t_0 + N_c T} V_{\mathrm{node}}(t)\sin(\omega t)\,\mathrm{d}t.
```

In the small-signal linear regime ($|\delta R_{\mathrm{MTJ}}| \ll R_0$, no resonant vortex expulsion or pinning jumps), $V_{\mathrm{rec}}(\omega)$ reduces analytically to a sum of symmetric Lorentzian (weight $S_k$, dominated by in-phase damping-like STT) and antisymmetric dispersive/anti-Lorentzian (weight $A_k$, dominated by field-like Oersted, field-line, and linear FL-STT) lineshapes around eigenmodes $\omega_k$ with half-width $\Delta\omega_k$:

```{math}
:label: eq-1040-small-signal-lineshape
V_{\mathrm{rec}}(\omega) = \frac{1}{2}|\tilde{I}_{\mathrm{rf}}|^2 \sum_k \left[ S_k\,\frac{\Delta\omega_k^2}{(\omega - \omega_k)^2 + \Delta\omega_k^2} + A_k\,\frac{\Delta\omega_k(\omega - \omega_k)}{(\omega - \omega_k)^2 + \Delta\omega_k^2} \right].
```

For vortex MTJs with opposite chiralities $C \in \{+1, -1\}$ displaced by an in-plane field $H_y$ along the reference axis (INL Figs. 28–29; Martins et al. 2021), the STT contribution is even in $C$ whereas the Oersted-field-torque (OFT) contribution is odd in $C$, giving the exact chirality symmetry-breaking diagnostic:

```{math}
:label: eq-1040-chirality-symmetry
V_{\mathrm{rec}}(C, H_y) = V_{\mathrm{STT}}(H_y) + C\,V_{\mathrm{OFT}}(H_y), \qquad
\Delta V_{\mathrm{chir}}(H_y) = V_{\mathrm{rec}}(+1, H_y) - V_{\mathrm{rec}}(-1, H_y) = 2\,V_{\mathrm{OFT}}(H_y),
```

which vanishes identically at zero equilibrium core displacement ($\mathbf{X}_0 = \mathbf{0}$) and rises monotonically with $|H_y|$.

(contract-1040-vortex-diagnostics)=
### 2.3 Online Polarity-Agnostic Vortex Core Tracker $(x_m, y_m, P, C, r_{\mathrm{core}})$ and Core-Local Energy $E_{\mathrm{core}}$

Existing `packages/fullmag-py/src/fullmag/analysis/vortex.py:track_vortex_core` computes weights `max(mz, 0)**p` first, biasing detection when a negative-polarity core ($P = -1$) coexists with small positive edge canting. The canonical online observable `VortexCoreState` emits a 5-field record `(x_m, y_m, P, C, core_radius_m)` (SI units $\mathrm{m}, \mathrm{m}, 1, 1, \mathrm{m}$): it first identifies the global peak out-of-plane magnetization $i^* = \arg\max_{i \in \Omega_{\mathrm{FL}}} |m_{z,i}|$ within the designated free-layer target $\Omega_{\mathrm{FL}}$, validates $|m_{z,i^*}| \ge m_{z,\mathrm{min}}$ (default $0.5$; if violated, the state is classified as expelled/non-vortex with `P = 0`), sets polarity $P = \operatorname{sgn}(m_{z,i^*}) \in \{+1, -1\}$, and computes both the volume-weighted polarity-matched centroid $\mathbf{X}_c = (x_m, y_m)$ and the fitted core radius $r_{\mathrm{core}}$ with exponent $q$ (default $q = 4$):

```{math}
:label: eq-1040-vortex-core-centroid
i^* = \arg\max_{i \in \Omega_{\mathrm{FL}}} |m_{z,i}|, \qquad
P = \operatorname{sgn}(m_{z,i^*}), \qquad
w_i = \max\!\left(P\,m_{z,i}, 0\right)^q, \qquad
\mathbf{X}_c = (x_m, y_m) = \frac{\sum_{i \in \Omega_{\mathrm{FL}}} w_i V_i\,\mathbf{r}_{\perp,i}}{\sum_{i \in \Omega_{\mathrm{FL}}} w_i V_i}, \qquad
r_{\mathrm{core}} = \sqrt{\frac{\sum_{i \in \Omega_{\mathrm{FL}}} w_i V_i\,|\mathbf{r}_{\perp,i} - \mathbf{X}_c|^2}{\sum_{i \in \Omega_{\mathrm{FL}}} w_i V_i}}.
```

Chirality $C \in \{+1, -1\}$ is evaluated from the normalized in-plane circulation around $\mathbf{X}_c$ excluding an inner core exclusion disk $\mathcal{B}(\mathbf{X}_c, r_{\mathrm{in}})$ (default $r_{\mathrm{in}} = 15\;\mathrm{nm}$), pinned strictly to the INL Fig. 27 convention where **$C = +1$ denotes CCW circulation viewed from $+z$ (= CW viewed from bottom $-z$, aligned with $+\hat{\boldsymbol{\varphi}}$ and $+I_{\mathrm{DC}}$ Oersted field)**:

```{math}
:label: eq-1040-vortex-chirality
\mathcal{C}_{\mathrm{raw}} = \frac{\int_{\Omega_{\mathrm{FL}} \setminus \mathcal{B}(\mathbf{X}_c, r_{\mathrm{in}})} \hat{\mathbf{z}}\cdot\left[(\mathbf{r}_\perp - \mathbf{X}_c)\times\mathbf{m}_\perp(\mathbf{r})\right]\,\mathrm{d}V}{\int_{\Omega_{\mathrm{FL}} \setminus \mathcal{B}(\mathbf{X}_c, r_{\mathrm{in}})} |\mathbf{r}_\perp - \mathbf{X}_c|\,|\mathbf{m}_\perp(\mathbf{r})|\,\mathrm{d}V}, \qquad
C = \operatorname{sgn}(\mathcal{C}_{\mathrm{raw}}).
```

To expose granular pinning pockets of depth $\sim 0.05\text{–}0.10\times 10^{-18}\;\mathrm{J}$ hidden beneath the smooth global parabolic energy ($\sim 10^{-18}\;\mathrm{J}$, INL Fig. 32; Jenkins et al. 2024), the moving-aperture core-local energy integrates total micromagnetic energy density $e_{\mathrm{total}}(\mathbf{r}, t)$ inside a cylinder of aperture radius $r_{\mathrm{ap}}$ (default $r_{\mathrm{ap}} = 16\;\mathrm{nm}$, distinct from the fitted core radius $r_{\mathrm{core}}$) centered on the live core position $\mathbf{X}_c(t)$:

```{math}
:label: eq-1040-core-local-energy
E_{\mathrm{core}}(\mathbf{X}_c, t) = \int_{\{\mathbf{r} \in \Omega_{\mathrm{FL}} : |\mathbf{r}_\perp - \mathbf{X}_c(t)| \le r_{\mathrm{ap}}\}} e_{\mathrm{total}}(\mathbf{r}, t)\,\mathrm{d}V.
```

(contract-1040-spatial-fft-sweeps)=
### 2.4 Pixelwise 2D Spatial FFT Amplitude & Phase Mode Maps (INL Figs. 23–25)

Given $N_t$ evenly spaced post-transient magnetization snapshots $m_\alpha(x_i, y_j, t_n)$ sampled at interval $\Delta t_s$ on a 2D slice $z_s$ (or $z$-averaged free-layer projection) with temporal mean $\bar{m}_\alpha(x_i, y_j)$ and normalized taper window $W_n$ (e.g. Hann), the discrete pixelwise Fourier transform at frequency bin $f_k = k / (N_t \Delta t_s)$ and its spatial amplitude and phase maps are:

```{math}
:label: eq-1040-spatial-fft
\tilde{m}_\alpha(x_i, y_j, f_k) = \frac{1}{N_t}\sum_{n=0}^{N_t - 1} W_n\left(m_\alpha(x_i, y_j, t_n) - \bar{m}_\alpha(x_i, y_j)\right) e^{-i 2\pi k n / N_t}, \qquad
A_\alpha(x_i, y_j, f_k) = |\tilde{m}_\alpha(x_i, y_j, f_k)|, \qquad
\phi_\alpha(x_i, y_j, f_k) = \arg\tilde{m}_\alpha(x_i, y_j, f_k).
```

Evaluating $(A_\alpha, \phi_\alpha)$ at resonant frequencies directly distinguishes propagating CCW ($+2\pi$ azimuthal phase winding) vs CW ($-2\pi$ winding) azimuthal modes ($5.5, 6.3\;\mathrm{GHz}$), hybridized standing harmonics ($4, 6, 8$ antinodes, $5.3\text{–}8.3\;\mathrm{GHz}$), and $180^\circ$ out-of-phase localized edge modes ($4.95\;\mathrm{GHz}$, INL Fig. 24).

(contract-1040-trace-psd)=
### 2.5 Window-normalized PSD for uniformly sampled traces

For the retained $N$ samples $x_n$ after transient removal, define the
arithmetic mean $\bar{x}$, windowed Fourier coefficient $X_k$, sample rate
$f_s$, and one-sided factor $c_k$.

```{math}
:label: eq-1040-trace-psd
X_k = \sum_{n=0}^{N-1} W_n(x_n-\bar{x})e^{-\mathrm{i}2\pi kn/N},\qquad
P_{xx}(f_k) = \frac{c_k |X_k|^2}{f_s\sum_{n=0}^{N-1}W_n^2},\qquad
f_s = \frac{1}{\overline{\Delta t}},\quad f_k=\frac{k f_s}{N}.
```

The factor $c_k$ is one at DC and, for even $N$, Nyquist. It is two at all
other positive-frequency bins. Thus $\sum_k P_{xx}(f_k)\Delta f$ equals the
window-weighted mean-square of the demeaned trace. A trace is admitted only
when each interval $\Delta t_n=t_{n+1}-t_n$ differs from its mean by at most
the following floating-point-aware tolerance:

```{math}
:label: eq-1040-trace-sampling
|\Delta t_n-\overline{\Delta t}| \le
\max\!\left(10^{-6}\overline{\Delta t},\;8\,\operatorname{ulp}\!\left(\max_n|t_n|\right)\right),
\qquad 8\,\operatorname{ulp}\!\left(\max_n|t_n|\right)<\overline{\Delta t}.
```

For the normalized magnetization trace described here, $x_n$ is dimensionless
and the PSD unit is $\mathrm{Hz^{-1}}$. For a generic input signal with SI
unit $[x]$, the helper returns PSD in $[x]^2\,\mathrm{Hz^{-1}}$.
`fft_from_trace` and `psd_from_trace` require uniform sampling under the
tolerance above. For irregular data, select a resampling method or an
irregular-sampling spectral estimator explicitly. When absolute timestamps
exceed the required Float64 resolution, subtract the time origin before
conversion to Float64. The normalization uses the retained window energy
$\sum_n W_n^2$ and the one-sided bin factors defined above.

(symbols-and-si-units)=
## 3. Symbols and SI Units

| Symbol | Meaning | SI Unit |
|---|---|---|
| $t$ | Physical simulation time | $\mathrm{s}$ |
| $t_0$ | Post-transient integration start time $N_{\mathrm{tr}} T$ | $\mathrm{s}$ |
| $t_n$ | Uniform snapshot timestamp $t_0 + n \Delta t_s$ | $\mathrm{s}$ |
| $\Delta t_s$ | Uniform temporal sampling interval between snapshots | $\mathrm{s}$ |
| $T$ | RF carrier period $1 / f_{\mathrm{rf}}$ | $\mathrm{s}$ |
| $f_{\mathrm{rf}}$ | RF drive carrier frequency | $\mathrm{Hz}$ |
| $f_k$ | Discrete Fourier frequency bin $k / (N_t \Delta t_s)$ | $\mathrm{Hz}$ |
| $\omega$ | Angular RF frequency $2\pi f_{\mathrm{rf}}$ | $\mathrm{rad\,s^{-1}}$ |
| $\omega_k$ | Eigenmode angular resonance frequency | $\mathrm{rad\,s^{-1}}$ |
| $\Delta\omega_k$ | Eigenmode angular half-linewidth | $\mathrm{rad\,s^{-1}}$ |
| $N_c$ | Number of complete integer RF cycles in demodulation window | $1$ |
| $N_t$ | Total number of temporal snapshots in spatial FFT | $1$ |
| $W_n$ | Dimensionless temporal taper window sample | $1$ |
| $\Gamma_{\mathrm{MgO}}$ | MgO tunnel-barrier interface surface manifold | $\mathrm{m^2}$ |
| $\Omega_c$ | Conducting 3D domain of pillar and electrodes | $\mathrm{m^3}$ |
| $\Omega_{\mathrm{FL}}$ | Target free-layer magnetic domain for vortex tracking | $\mathrm{m^3}$ |
| $\mathbf{r}$ | Spatial 3D position vector | $\mathrm{m}$ |
| $\mathbf{r}_s$ | Surface coordinate on MgO barrier interface $\Gamma_{\mathrm{MgO}}$ | $\mathrm{m}$ |
| $\mathbf{r}_\perp$ | In-plane $(x, y)$ position vector | $\mathrm{m}$ |
| $V_i$ | Discrete cell or lumped nodal volume of element $i$ | $\mathrm{m^3}$ |
| $J_n$ | Normal tunneling charge current density along $+\hat{\mathbf{n}}_{\mathrm{stack}}$ | $\mathrm{A\,m^{-2}}$ |
| $\mathbf{J}_c$ | 3D conventional charge current density vector | $\mathrm{A\,m^{-2}}$ |
| $\mathbf{E}$ | Electric field vector $-\nabla\Phi$ | $\mathrm{V\,m^{-1}}$ |
| $\Delta\Phi$ | Local barrier potential drop $\Phi_{\mathrm{RL}} - \Phi_{\mathrm{FL}}$ | $\mathrm{V}$ |
| $V_{\mathrm{junc}}$ | Intrinsic junction voltage drop | $\mathrm{V}$ |
| $V_{\mathrm{node}}$ | External two-terminal port node voltage | $\mathrm{V}$ |
| $V_{\mathrm{bd}}$ | Critical MgO dielectric breakdown voltage threshold | $\mathrm{V}$ |
| $I_{\mathrm{MTJ}}$ | Total instantaneous tunneling current across MgO barrier | $\mathrm{A}$ |
| $I_{\mathrm{rf}}$ | Instantaneous RF branch current | $\mathrm{A}$ |
| $\tilde{I}_{\mathrm{rf}}$ | Small-signal complex peak RF current phasor | $\mathrm{A}$ |
| $G_{\mathrm{MTJ}}$ | Instantaneous MTJ chord conductance | $\mathrm{S}$ |
| $R_{\mathrm{MTJ}}$ | Instantaneous MTJ resistance $G_{\mathrm{MTJ}}^{-1}$ | $\Omega$ |
| $R_P$ | Zero-bias parallel-state reference resistance | $\Omega$ |
| $R_0$ | Cycle-averaged operating MTJ resistance | $\Omega$ |
| $\delta R_{\mathrm{MTJ}}$ | Dynamic resistance fluctuation $R_{\mathrm{MTJ}}(t) - R_0$ | $\Omega$ |
| $R_s$ | Series lead and contact resistance | $\Omega$ |
| $R_{\mathrm{load}}$ | DC port energy-harvesting or voltmeter load resistance | $\Omega$ |
| $\mathrm{TMR}_{\mathrm{eff}}$ | Instantaneous effective tunnel magnetoresistance ratio | $1$ |
| $P_J$ | Total instantaneous Joule heating power dissipation | $\mathrm{W}$ |
| $\eta_{\mathrm{bd}}$ | Dimensionless peak barrier breakdown stress ratio | $1$ |
| $V_{\mathrm{rec}}$ | Time-averaged spin-diode rectified DC voltage | $\mathrm{V}$ |
| $V_{\mathrm{DC,load}}$ | Harvested DC voltage across finite load resistor $R_{\mathrm{load}}$ | $\mathrm{V}$ |
| $P_{\mathrm{DC,load}}$ | Harvested DC power delivered to $R_{\mathrm{load}}$ | $\mathrm{W}$ |
| $P_{\mathrm{inc}}$ | Incident available RF power from generator | $\mathrm{W}$ |
| $\eta_{\mathrm{RF\to DC}}$ | Passive zero-DC-bias RF-to-DC power conversion efficiency | $1$ |
| $\mathcal{S}$ | Zero-bias spin-diode voltage sensitivity $\lvert V_{\mathrm{rec}}\rvert / P_{\mathrm{inc}}$ | $\mathrm{V\,W^{-1}}$ |
| $V_{\mathrm{in\text{-}phase}}$ | Fundamental-harmonic cosine lock-in demodulated voltage | $\mathrm{V}$ |
| $V_{\mathrm{quad}}$ | Fundamental-harmonic sine lock-in demodulated voltage | $\mathrm{V}$ |
| $S_k$ | Symmetric Lorentzian lineshape weight for mode $k$ | $\Omega\,\mathrm{A^{-1}}$ |
| $A_k$ | Antisymmetric dispersive lineshape weight for mode $k$ | $\Omega\,\mathrm{A^{-1}}$ |
| $H_y$ | Static in-plane bias magnetic field along reference axis $\hat{\mathbf{y}}$ | $\mathrm{A\,m^{-1}}$ |
| $V_{\mathrm{STT}}$ | Chirality-even STT contribution to rectified voltage | $\mathrm{V}$ |
| $V_{\mathrm{OFT}}$ | Chirality-odd Oersted-field-torque contribution to rectified voltage | $\mathrm{V}$ |
| $\Delta V_{\mathrm{chir}}$ | Chirality-difference rectified voltage $V_{\mathrm{rec}}(+1) - V_{\mathrm{rec}}(-1)$ | $\mathrm{V}$ |
| $m_{z,i}$ | Out-of-plane reduced magnetization component at cell or node $i$ | $1$ |
| $\mathbf{m}_\perp$ | In-plane reduced magnetization vector $(m_x, m_y, 0)$ | $1$ |
| $P$ | Vortex core polarity $\in \{+1, -1\}$ ($0$ when expelled) | $1$ |
| $C$ | Vortex chirality $\in \{+1, -1\}$ ($+1$ = CW from bottom = CCW from top) | $1$ |
| $\mathcal{C}_{\mathrm{raw}}$ | Normalized continuous vortex circulation index in $[-1, 1]$ | $1$ |
| $w_i$ | Polarity-matched centroid weighting factor | $1$ |
| $q$ | Centroid localization exponent | $1$ |
| $\mathbf{X}_c$ | Tracked vortex core in-plane position $(x_m, y_m)$ | $\mathrm{m}$ |
| $r_{\mathrm{core}}$ | Fitted vortex core radius reported in `VortexCoreState` | $\mathrm{m}$ |
| $r_{\mathrm{in}}$ | Inner core exclusion radius for circulation integral | $\mathrm{m}$ |
| $r_{\mathrm{ap}}$ | Moving-aperture integration radius for core-local energy | $\mathrm{m}$ |
| $e_{\mathrm{total}}$ | Spatial total micromagnetic energy density | $\mathrm{J\,m^{-3}}$ |
| $E_{\mathrm{core}}$ | Moving-aperture core-local micromagnetic energy | $\mathrm{J}$ |
| $m_\alpha$ | Cartesian magnetization component $\alpha \in \{x, y, z\}$ | $1$ |
| $\bar{m}_\alpha$ | Temporal mean of magnetization component $m_\alpha$ | $1$ |
| $\tilde{m}_\alpha$ | Complex discrete Fourier mode coefficient at pixel $(x_i, y_j)$ and frequency $f_k$ | $1$ |
| $A_\alpha$ | Spatial eigenmode amplitude map $\lvert\tilde{m}_\alpha\rvert$ | $1$ |
| $\phi_\alpha$ | Spatial eigenmode phase map $\arg\tilde{m}_\alpha$ | $\mathrm{rad}$ |
| $x_n$ | Scalar normalized-magnetization trace sample retained for PSD analysis | $1$ |
| $\bar{x}$ | Arithmetic mean of the retained normalized-magnetization trace | $1$ |
| $X_k$ | Complex windowed Fourier coefficient of the demeaned normalized-magnetization trace | $1$ |
| $P_{xx}(f_k)$ | One-sided PSD of the normalized-magnetization trace (a generic signal carries its input-unit squared per hertz) | $\mathrm{Hz^{-1}}$ |
| $f_s$ | Sampling frequency, $1/\overline{\Delta t}$ | $\mathrm{Hz}$ |
| $\Delta t_n$ | Time interval between retained samples $n$ and $n+1$ | $\mathrm{s}$ |
| $\overline{\Delta t}$ | Mean interval between retained samples | $\mathrm{s}$ |
| $c_k$ | One-sided PSD factor for bin $k$ | $1$ |
| $N$ | Number of retained time-trace samples | $1$ |
| $k$ | Non-negative discrete frequency-bin index | $1$ |
| $n$ | Retained time-sample index from $0$ through $N-1$ | $1$ |
| $\mathrm{i}$ | Imaginary unit, $\mathrm{i}^2=-1$ | $1$ |
| $\pi$ | Circle constant in the DFT phase | $1$ |
| $\operatorname{ulp}(\max_n|t_n|)$ | Float64 timestamp spacing at the largest retained-time magnitude | $\mathrm{s}$ |
| $\Delta f$ | Frequency-bin spacing $f_s/N$ | $\mathrm{Hz}$ |

(assumptions-and-validity)=
## 4. Assumptions and Validity Domain

1. **Integer-cycle lock-in windowing:** Eqs. {eq}`eq-1040-spin-diode-dc` and {eq}`eq-1040-lockin-quadrature` require exact quadrature over an integer number of RF cycles $N_c \ge 1$ using event-clipped step boundaries at $t_0$ and $t_0 + N_c T$ (reusing Fullmag's `0960` event-clipping clock) so spectral leakage from $V_{\mathrm{in\text{-}phase}}$ into $V_{\mathrm{rec}}$ is suppressed below $10^{-10}\;\mathrm{V}$.
2. **Linearized vs nonlinear spin-diode boundary:** Eq. {eq}`eq-1040-small-signal-lineshape` is strictly a small-signal diagnostic fit ($|\delta R_{\mathrm{MTJ}}| \ll R_0$); resonant core expulsion ($P_{\mathrm{rf}} \gtrsim -10\;\mathrm{dBm}$), granular depinning thresholds ($P_{\mathrm{rf}}^t$), and nonlinear foldover MUST be evaluated via the full time-domain integral Eq. {eq}`eq-1040-spin-diode-dc`.
3. **Single-vortex core tracking scope:** Eqs. {eq}`eq-1040-vortex-core-centroid`–{eq}`eq-1040-core-local-energy` assume at most one dominant magnetic vortex in $\Omega_{\mathrm{FL}}$ (multi-vortex/antivortex pair creation during polarity switching triggers a quality warning flag `multi_core_detected` when two disconnected $|m_z| > 0.5$ peaks exist).
4. **Uniform temporal sampling for 2D spatial FFT:** Adaptive RK45 integrators MUST interpolate or clip snapshot dumps onto uniform $\Delta t_s \le 1 / (4 f_{\max})$ timestamps (Nyquist margin $\ge 2\times$) before invoking `compute_spatial_fft_mode_map`.
5. **Uniform temporal sampling for 1D trace FFT/PSD:** `fft_from_trace` and `psd_from_trace` require strictly increasing, finite, uniformly sampled timestamps with the tolerance in Eq. {eq}`eq-1040-trace-sampling`; they reject irregular traces and do not resample.

(python-api)=
## 5. Public Python API

### 5.1 Canonical `QuantityId` Electrical & Vortex Observable Additions (`crates/fullmag-quantities/src/id.rs`)

| Rust `QuantityId` Variant | Wire / Table Key | Value Shape | SI Unit | Governing Definition |
|---|---|---|---|---|
| `MtjResistance` | `mtj_resistance` | Scalar | $\Omega$ | Eq. {eq}`eq-1040-terminal-scalars` ($R_{\mathrm{MTJ}}$) |
| `MtjConductance` | `mtj_conductance` | Scalar | $\mathrm{S}$ | Eq. {eq}`eq-1040-terminal-scalars` ($G_{\mathrm{MTJ}}$) |
| `MtjVoltage` | `mtj_voltage` | Scalar | $\mathrm{V}$ | $V_{\mathrm{junc}}$ (4T) or $V_{\mathrm{node}}$ (2T/rectenna) |
| `MtjCurrent` | `mtj_current` | Scalar | $\mathrm{A}$ | Eq. {eq}`eq-1040-terminal-scalars` ($I_{\mathrm{MTJ}}$) |
| `MtjTmr` | `mtj_tmr` | Scalar | $1$ | Eq. {eq}`eq-1040-terminal-scalars` ($\mathrm{TMR}_{\mathrm{eff}}$) |
| `MtjJoulePower` | `mtj_joule_power` | Scalar | $\mathrm{W}$ | Eq. {eq}`eq-1040-joule-breakdown` ($P_J$) |
| `MtjBreakdownRatio` | `mtj_breakdown_ratio` | Scalar | $1$ | Eq. {eq}`eq-1040-joule-breakdown` ($\eta_{\mathrm{bd}}$) |
| `SpinDiodeRectifiedVoltage` | `spin_diode_rectified_voltage` | Scalar | $\mathrm{V}$ | Eq. {eq}`eq-1040-spin-diode-dc` ($V_{\mathrm{rec}}$) |
| `SpinDiodeInPhase` | `spin_diode_in_phase` | Scalar | $\mathrm{V}$ | Eq. {eq}`eq-1040-lockin-quadrature` ($V_{\mathrm{in\text{-}phase}}$) |
| `SpinDiodeQuadrature` | `spin_diode_quadrature` | Scalar | $\mathrm{V}$ | Eq. {eq}`eq-1040-lockin-quadrature` ($V_{\mathrm{quad}}$) |
| `SpinDiodeSensitivity` | `spin_diode_sensitivity` | Scalar | $\mathrm{V\,W^{-1}}$ | Eq. {eq}`eq-1040-harvesting-sensitivity` ($\mathcal{S}$) |
| `VortexCoreState` | `vortex_core_state` | Record `(x_m, y_m, P, C, core_radius_m)` | $\mathrm{m}, \mathrm{m}, 1, 1, \mathrm{m}$ | Eqs. {eq}`eq-1040-vortex-core-centroid`–{eq}`eq-1040-vortex-chirality` |
| `VortexCoreLocalEnergy` | `vortex_core_local_energy` | Scalar | $\mathrm{J}$ | Eq. {eq}`eq-1040-core-local-energy` ($E_{\mathrm{core}}$) |

### 5.2 Exhaustive Sweep Builders & Analysis Helpers Parameter Contract

| Public Qualified Name | Type | Default | SI Unit | Validation Domain & Errors | Physical Meaning | Backend Support | `ProblemIR` Destination |
|---|---|---|---|---|---|---|---|
| `StudyStagesBuilder.add_iv_sweep.mode` | `str` | `"voltage"` | $1$ | Must be in `{"voltage", "current"}`; raises `ValueError` otherwise | Selects DC voltage-controlled or current-controlled bias sweep | FEM CPU/GPU (M2.2d-2/M2.2e) & FDM M1.2 CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].iv_sweep.mode` |
| `StudyStagesBuilder.add_iv_sweep.schedule` | `Sequence[float]` | `required` | $\mathrm{V}$ | Non-empty finite sequence (units $\mathrm{V}$ in voltage mode or $\mathrm{A}$ in current mode) | Ordered bias points for forward and return $I(V)$ / $R(I)$ branches | FEM CPU/GPU (M2.2d-2/M2.2e) & FDM M1.2 CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].iv_sweep.schedule` |
| `StudyStagesBuilder.add_iv_sweep.stop_on_breakdown_ratio` | `float` | `1.0` | $1$ | Finite and `> 0`; aborts sweep safely when $\eta_{\mathrm{bd}}$ exceeds threshold | Dielectric breakdown safety cutoff matching INL Fig. 20 rupture limit | FEM CPU/GPU (M2.2d-2/M2.2e) & FDM M1.2 CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].iv_sweep.stop_on_breakdown_ratio` |
| `StudyStagesBuilder.add_rf_frequency_sweep.frequencies_hz` | `Sequence[float]` | `required` | $\mathrm{Hz}$ | Non-empty finite strictly positive frequencies | Carrier frequency grid for time-domain spin-diode spectroscopy | FEM CPU/GPU (M2.2d-2/M2.2e) & FDM M1.2 CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].rf_frequency_sweep.frequencies_hz` |
| `StudyStagesBuilder.add_rf_frequency_sweep.rf_power_dbm` | `float` | `-20.0` | $1$ | Finite float in `[-120.0, 30.0]`; converted to $P_{\mathrm{inc}}$ in $\mathrm{W}$ | Incident microwave power per frequency point (INL Fig. 40 uses $-20\;\mathrm{dBm}$) | FEM CPU/GPU (M2.2d-2/M2.2e) & FDM M1.2 CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].rf_frequency_sweep.rf_power_dbm` |
| `StudyStagesBuilder.add_rf_frequency_sweep.transient_cycles` | `int` | `10` | $1$ | Integer `>= 1`; raises `ValueError` otherwise | Number of RF cycles discarded before lock-in accumulation | FEM CPU/GPU (M2.2d-2/M2.2e) & FDM M1.2 CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].rf_frequency_sweep.transient_cycles` |
| `StudyStagesBuilder.add_rf_frequency_sweep.average_cycles` | `int` | `10` | $1$ | Integer `>= 1`; raises `ValueError` otherwise | Number of complete integer RF cycles $N_c$ averaged for $V_{\mathrm{rec}}$ and quadrature | FEM CPU/GPU (M2.2d-2/M2.2e) & FDM M1.2 CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].rf_frequency_sweep.average_cycles` |
| `StudyStagesBuilder.add_bias_current_sweep.currents_a` | `Sequence[float]` | `required` | $\mathrm{A}$ | Non-empty finite DC currents oriented RL to FL | DC bias current points for STNO threshold and chirality sweeps | FEM CPU/GPU (M2.2d-2/M2.2e) & FDM M1.2 CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].bias_current_sweep.currents_a` |
| `StudyStagesBuilder.add_hysteresis_sweep.record_electrical` | `bool` | `False` | $1$ | Boolean; requires active `TunnelBarrierInterface` when `True` | Appends $R(H), G(H), V(H), I(H), \mathrm{TMR}(H)$ to `HysteresisPoint` | FEM CPU/GPU (M2.2d-2/M2.2e) & FDM M1.2 CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].hysteresis.record_electrical` |
| `StudyStagesBuilder.add_hysteresis_sweep.per_layer_magnetization` | `bool` | `False` | $1$ | Boolean; records per-layer $\langle\mathbf{m}_l\rangle(H)$ projections in Zarr | Separates SAF spin-flop from free-layer vortex expulsion (INL Fig. 1) | FEM CPU/GPU (M2.2d-2/M2.2e) & FDM M1.2 CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].hysteresis.per_layer_magnetization` |
| `StudyStagesBuilder.add_hysteresis_sweep.dc_bias_current` | `float` | `0.0` | $\mathrm{A}$ | Finite float; requires time-domain settle step when nonzero | Concurrent DC bias current during $R(H)$ field sweep | FEM CPU/GPU (M2.2d-2/M2.2e) & FDM M1.2 CPU/GPU FP64 (`SolvedAntennaDrive` & FP32 fail closed) | `stages[].hysteresis.dc_bias_current` |
| `fullmag.analysis.fft_from_trace.window` | `str` | "hann" | $1$ | One of `hann`, `hamming`, `blackman`, or `none`; raises `ValueError` otherwise | Selects the taper applied to a uniformly sampled trace | Offline Python analysis of traces from any execution lane | not applicable; post-processing helper |
| `fullmag.analysis.fft_from_trace.discard_transient` | `float` | `0.0` | $\mathrm{s}$ | Finite and non-negative; at least two finite retained samples required | Drops samples earlier than the specified time before checking uniformity and transforming | Offline Python analysis of traces from any execution lane | not applicable; post-processing helper |
| `fullmag.analysis.psd_from_trace.window` | `str` | "hann" | $1$ | One of `hann`, `hamming`, `blackman`, or `none`; raises `ValueError` otherwise | Selects the taper whose squared energy normalizes the one-sided PSD | Offline Python analysis of traces from any execution lane | not applicable; post-processing helper |
| `fullmag.analysis.psd_from_trace.discard_transient` | `float` | `0.0` | $\mathrm{s}$ | Finite and non-negative; at least two finite retained samples required | Drops samples earlier than the specified time before PSD sample-count and window-energy normalization | Offline Python analysis of traces from any execution lane | not applicable; post-processing helper |
| `fullmag.analysis.fft_from_trace` | `(t, signal, *, window="hann", discard_transient=0.0)` | Window `"hann"`; transient `0.0` | Frequency axis $\mathrm{Hz}$; FFT amplitude uses signal unit | Finite, equal-length 1D arrays; at least two retained samples; strictly increasing and uniform timestamps within Eq. {eq}`eq-1040-trace-sampling`; supported windows are `hann`, `hamming`, `blackman`, `none`; invalid input raises `ValueError` | One-sided discrete Fourier transform after mean removal, tapering, and optional transient discard | Offline Python analysis (traces from all lanes) | Not applicable; post-processing helper |
| `fullmag.analysis.psd_from_trace` | `(t, signal, *, window="hann", discard_transient=0.0)` | Window `"hann"`; transient `0.0` | $[x]^2\,\mathrm{Hz^{-1}}$ | Same trace/time/window validation as `fft_from_trace`; zero-energy short windows and irregular timestamps raise `ValueError` | One-sided PSD normalized by $f_s\sum_n W_n^2$, with DC/Nyquist bins not doubled | Offline Python analysis (traces from all lanes) | Not applicable; post-processing helper |
| `compute_spatial_fft_mode_map.window` | `str` | `"hann"` | $1$ | Must be in `{"hann", "hamming", "blackman", "rectangular"}` | Temporal taper window $W_n$ suppressing spectral leakage in 2D mode maps | Python offline analysis (operates on Zarr from all 4 lanes) | `analysis.spatial_fft.window` |
| `compute_core_local_energy.aperture_radius` | `float` | `16.0e-9` | $\mathrm{m}$ | Finite and `> 0`; default $16\;\mathrm{nm}$ matches INL Fig. 32 | Moving cylindrical integration radius $r_{\mathrm{ap}}$ centered on tracked core $\mathbf{X}_c$ | M1/M3.2 FDM CPU/GPU FP64 & M3.2c FEM CPU/GPU FP64 online + offline Python helper | `observables.vortex_core_local_energy.aperture_radius` |

### 5.3 Canonical Stage-First Authoring Example (Electrical $R(H)$ + RF Spin-Diode + 2D Spatial FFT — `SolvedAntennaDrive` Pending M3)

**Support state:** `implemented_partial` on M1.2/M3.2 FDM CPU/GPU FP64 and M2.2d-2/M2.2e/M3.1/M3.2 FEM CPU/GPU FP64 (`Hysteresis` with `record_electrical`, `IvSweep`, `RfFrequencySweep`, `BiasCurrentSweep`, polarity-agnostic `VortexCoreState`, and moving-aperture `VortexCoreLocalEnergy` at $r_{\mathrm{ap}} = 16\;\mathrm{nm}$ with `Voronoi`/`Sampled` spatial materials execute across all 4 lanes at $T = 0$; thermal sLLG $T > 0$, Control Room API v2 wiring, and formal managed release receipts remain pending).

```python
# %%
import fullmag as fm

study = fm.study("inl_vpw34_rh_spindiode_diagnostics_demo")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")

# %%
# Free-layer vortex disk (d = 600 nm, L = 80 nm CoFeSiB)
free_layer = study.geometry(
    fm.Cylinder(radius=300e-9, height=80e-9, name="free_layer_cofesib"),
    name="free_layer_cofesib",
)
free_layer.Ms = 5.5e5
free_layer.Aex = 1.0e-11
free_layer.alpha = 0.008
free_layer.m = fm.init.texture.vortex(
    circulation=1,
    core_polarity=1,
    core_radius=12e-9,
    plane="xy",
)

# %%
# Stage 1: Quasistatic R(H_y) transfer curve with per-layer projections & core tracking
study.stages.add_hysteresis_sweep(
    field_min_mT=-80.0,
    field_max_mT=80.0,
    field_step_mT=2.0,
    direction=(0.0, 1.0, 0.0),
    record_electrical=True,
    per_layer_magnetization=True,
    dc_bias_current=0.0,
)

# %%
# Stage 2: Bias-dependent I(V) curve with breakdown safety cutoff (INL Fig. 20)
study.stages.add_iv_sweep(
    stage_id="iv_breakdown_check",
    mode="voltage",
    schedule=[0.0, 0.1, 0.2, 0.4, 0.6, 0.8, 1.0],
    stop_on_breakdown_ratio=0.95,
)

# %%
# Stage 3: Broadband RF spin-diode frequency sweep (200-750 MHz, P_rf = -20 dBm)
study.stages.add_rf_frequency_sweep(
    stage_id="spin_diode_gyrotropic_sweep",
    frequencies_hz=[200e6, 300e6, 400e6, 470e6, 550e6, 650e6, 750e6],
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
                "mtj_tmr",
                "mtj_breakdown_ratio",
                "spin_diode_rectified_voltage",
                "spin_diode_in_phase",
                "spin_diode_quadrature",
                "spin_diode_sensitivity",
                "vortex_core_state",
                "vortex_core_local_energy",
            ],
        ),
        fields=["m", "eden_total"],
    )
)
```

(problem-ir)=
## 6. Canonical `ProblemIR` Representation and Zarr Artifact Schema

Electrical observables and MTJ sweeps serialize additively inside `StudyIR` without altering existing magnetic `HysteresisPoint` or `QuantityId` wire strings:

```json
{
  "stage_id": "spin_diode_gyrotropic_sweep",
  "kind": "rf_frequency_sweep",
  "schema_version": "mtj_rf_frequency_sweep_stage.v1",
  "formula_version": "mtj_spin_diode_lockin.fullmag.v1",
  "frequencies_hz": [2.0e8, 3.0e8, 4.0e8, 4.7e8, 5.5e8, 6.5e8, 7.5e8],
  "rf_power_dbm": -20.0,
  "rf_power_inc_w": 1.0e-5,
  "transient_cycles": 15,
  "average_cycles": 10,
  "dc_bias_current": 0.0,
  "observables": [
    "mtj_resistance",
    "mtj_tmr",
    "mtj_breakdown_ratio",
    "spin_diode_rectified_voltage",
    "spin_diode_in_phase",
    "spin_diode_quadrature",
    "spin_diode_sensitivity",
    "vortex_core_state",
    "vortex_core_local_energy"
  ],
  "vortex_diagnostics": {
    "target_object_id": "free_layer_cofesib",
    "centroid_exponent": 4.0,
    "min_abs_mz": 0.5,
    "chirality_inner_radius": 1.5e-8,
    "aperture_radius": 1.6e-8
  }
}
```

Bulk outputs follow Fullmag's resource-first binary data plane (`mtj_sweeps.zarr` / `hysteresis.zarr`), storing 1D curve arrays (`frequency_hz`, `V_rec_V`, `V_in_phase_V`, `V_quad_V`, `sensitivity_V_per_W`, `R_ohm`, `TMR`, `core_x_m`, `core_y_m`, `core_P`, `core_C`, `core_radius_m`, `E_core_J`) and 3D spatial FFT mode datasets (`mode_amplitude[f, y, x]`, `mode_phase_rad[f, y, x]`) as contiguous FP64 Zarr arrays consumed directly by Control Room charts and the single shared 3D viewport.

(round-trip-and-failure-semantics)=
## 7. Round-Trip, Provenance, and Failure Semantics

- **Requested intent vs resolved execution:** Every sweep artifact records **requested intent** (requested `frequencies_hz`, `rf_power_dbm`, `transient_cycles`, `average_cycles`, `aperture_radius`, requested engine/device) alongside **resolved execution** (exact step count per RF cycle, achieved lock-in convergence residual between consecutive cycle blocks, breakdown-abort flag, vortex expulsion indicator `P == 0`, and resolved `QuantityId` list).
- **Validation errors (fail-closed at authoring/planning):**
  - Requesting any `Mtj*` or `SpinDiode*` quantity without an active `TunnelBarrierInterface` (`1020`) or `ExternalCircuit` (`1030`) fails planning immediately;
  - Non-positive `frequencies_hz`, `transient_cycles < 1`, `average_cycles < 1`, `aperture_radius <= 0`, or `stop_on_breakdown_ratio <= 0` raises `ValueError`;
  - Requesting `VortexCoreState` or `VortexCoreLocalEnergy` without a valid magnetic `target_object_id` fails closed;
  - Invoking `compute_spatial_fft_mode_map` on non-uniformly sampled timestamps (jitter $> 10^{-6}\Delta t_s$) raises `ValueError` rather than silently corrupting phase maps.
- **Unsupported combinations (explicit planner rejections):**
  - `add_hysteresis_sweep(dc_bias_current != 0.0)` combined with a conservative `projected_gradient_bb` settle step fails closed (`mtj_hysteresis_nonconservative_bias`) and requires a time-domain LLG settle pipeline;
  - Until Milestone 1 (FDM) and Milestone 2 (FEM) implementations land, `add_iv_sweep`, `add_rf_frequency_sweep`, `add_bias_current_sweep`, and electrical `HysteresisPoint` extensions fail closed with typed `mtj_tunnel_barrier_unsupported_lane` while preserving canonical Python $\leftrightarrow$ `ProblemIR` round-trip.

(discrete-realization)=
## 8. Discrete Realization Across All Four Backend Lanes

### 8.1 FDM CPU (`backends/fdm/cpu/observables/` + `crates/fullmag-engine/`)
- **Status:** `implemented_partial` (Milestone 1.2 FP64 online electrical/vortex reductions and MTJ sweep orchestration verified in development builds; offline `vortex.py` and `spectrum.py` also handle post-processing).
- **Realization (M1.2):** Integrates `J_n` over barrier face pairs for Eq. {eq}`eq-1040-terminal-scalars`, accumulates trapezoidal integer-cycle integrals for Eqs. {eq}`eq-1040-spin-diode-dc` and {eq}`eq-1040-lockin-quadrature` at accepted RK step boundaries, and evaluates polarity-agnostic vortex core and core-local energy observables over active variable-$dz$ free-layer cells.

### 8.2 FDM GPU (`backends/fdm/gpu/cuda/observables/`)
- **Status:** `implemented_partial` (Milestone 1.2 device-resident CUDA FP64 segmented reductions and sweep orchestration verified in development builds on RTX 3080 with zero warm-step full-vector H2D/D2H transfers; formal managed release receipts pending).
- **Realization (M1.2):** Performs device-resident FP64 segmented reductions for $I_{\mathrm{MTJ}}$, $P_J$, $\max|\Delta\Phi|$, per-layer $\langle\mathbf{m}_l\rangle$, polarity-agnostic $\mathbf{X}_c$, circulation $\mathcal{C}_{\mathrm{raw}}$, and aperture-masked $E_{\mathrm{core}}$ with zero per-step full-field host transfers; lock-in accumulators update in device scalars and flush only at sweep/table checkpoints.

### 8.3 FEM CPU (`backends/fem/cpu/mfem/observables/`)
- **Status:** `implemented_partial` (M2.2d-2/M3.2c verified on FEM CPU FP64 for `Hysteresis`, `IvSweep`, `BiasCurrentSweep`, `RfFrequencySweep`, polarity-agnostic `compute_fem_vortex_core`, and moving-aperture $E_{\mathrm{core}}$ with `Voronoi`/`Sampled` fields at $T=0$; thermal sLLG $T>0$ and Control Room API v2 wiring remain pending).
- **Realization (M2.2d-2 / M3.2c):** Evaluates barrier surface integrals Eq. {eq}`eq-1040-terminal-scalars` via `TunnelBarrierRobinSession` across broken-$H^1$ facets in `PersistentFemMtjSession` (`crates/fullmag-runner/src/mtj_sweeps.rs`) and electrical `Hysteresis` (`hysteresis_points.json` + `hysteresis.zarr`, supporting both implicit 4T zero-bias probes and DC-biased `LlgOverdamped` settling with `per_layer_m_avg`), exports exact integer-cycle spin-diode lock-in observables alongside `[n_t, n_nodes, 3]` snapshot arrays and `node_positions_m` in `spin_diode_sweep.zarr`, and computes volume-weighted polarity-agnostic vortex core centroid $(x_m, y_m)$, chirality $C$, polarity $P$, core radius $r_{\mathrm{core}}$, and moving-aperture core-local energy $E_{\mathrm{core}}$ in `compute_fem_vortex_core` across `TimeEvolution`, `Relaxation`, `Hysteresis`, and sweeps (with `SolvedAntennaDrive` added in M3.1 while thermal sLLG $T>0$ awaits M3.3).

### 8.4 FEM GPU (`backends/fem/gpu/cuda/observables/`)
- **Status:** `implemented_partial` (Milestone 2.2e/3.2c native CUDA FP64 electrical and vortex/moving-aperture $E_{\mathrm{core}}$ reductions and persistent sweep/hysteresis execution verified in development parity tests on RTX 3080; thermal sLLG $T>0$, FP32, Control Room API v2 wiring, and formal managed release receipts remain unvalidated/fail-closed).
- **Realization (M2.2e / M3.2c):** Mirrors FEM CPU electrical and vortex observability (including moving-aperture $E_{\mathrm{core}}$ and `Voronoi`/`Sampled` fields at $T=0$) inside `PersistentFemMtjSession`, `fem::relax`, and `hysteresis.rs`, executing electrical `Hysteresis`, `IvSweep` (with breakdown guardrail), `BiasCurrentSweep`, and `RfFrequencySweep` parity against FEM CPU and FDM CUDA on RTX 3080 with zero silent CPU fallback.

(implementation-mapping)=
## 9. Implementation Mapping and Support Matrix

| Solver | Device | Current Status | Evidence-Based Reason & Target Milestone |
|---|---|---|---|
| **FDM** | **CPU** | `implemented_partial` | Milestone 1.2/3.2c FP64 reference online electrical/spin-diode/vortex observables (`QuantityId` including moving-aperture `VortexCoreLocalEnergy` with `Voronoi`/`Sampled` fields across standalone, multilayer, and `Hysteresis`), `IvSweep`, `BiasCurrentSweep`, `RfFrequencySweep`, and offline `compute_spatial_fft_mode_map`/`compute_core_local_energy` match FDM GPU; thermal sLLG $T>0$ and Control Room API v2 wiring remain pending. |
| **FDM** | **GPU** | `implemented_partial` | Milestone 1.2/3.2c device-resident CUDA FP64 segmented reductions (including standalone + multilayer `VortexCoreState` and moving-aperture `VortexCoreLocalEnergy` with `Voronoi`/`Sampled` fields) and persistent MTJ sweep/`Hysteresis` orchestration match FDM CPU with zero warm-step full-vector H2D/D2H transfers; thermal sLLG $T>0$, formal managed release receipts, and Control Room wiring remain pending. |
| **FEM** | **CPU** | `implemented_partial` | M2.2d-2/M3.2c implements FEM CPU FP64 electrical `Hysteresis` (`hysteresis.zarr`, implicit 4T probe, DC bias, `per_layer_m_avg`), `IvSweep` (with breakdown guardrail), `BiasCurrentSweep` (volume-weighted `compute_fem_vortex_core`, moving-aperture $E_{\mathrm{core}}$, PSD Zarr), and `RfFrequencySweep` (`SeriesRectenna` lock-in + Zarr `[n_t, n_nodes, 3]` snapshots + `node_positions_m`) plus online vortex/$E_{\mathrm{core}}$ in `TimeEvolution`, `Relaxation`, and `Hysteresis` verified against FDM CPU; thermal sLLG $T>0$ and Control Room wiring remain pending. |
| **FEM** | **GPU** | `implemented_partial` | Milestone 2.2e/3.2c CUDA FP64 `PersistentFemMtjSession` and `compute_fem_vortex_core` match FEM CPU and FDM lanes across electrical/`VortexCoreLocalEnergy` $H(t)$/`Relaxation`/`Hysteresis` and `IvSweep`/`BiasCurrentSweep`/`RfFrequencySweep` on RTX 3080 with zero silent CPU fallback; thermal sLLG $T>0$, FP32, and managed release receipts remain pending/fail-closed. |

(validation)=
## 10. Validation Gates

1. **Synthetic Lock-In & Quadrature Accuracy Gate:** Feeding an analytic waveform $R(t) = R_0 + \delta R\cos(\omega t + \psi)$ and $I_{\mathrm{rf}}(t) = I_0\cos(\omega t)$ into the integer-cycle accumulator must recover $V_{\mathrm{rec}} = \frac{1}{2} I_0 \delta R \cos\psi$, $V_{\mathrm{in\text{-}phase}}$, and $V_{\mathrm{quad}}$ to $< 10^{-11}$ relative error across arbitrary non-integer RK45 step counts per cycle (verifying exact event clipping at $t_0$ and $t_0 + N_c T$).
2. **Polarity-Agnostic Core & Chirality Symmetry Gate:** Evaluating `VortexCoreState` across all four analytical vortex textures $(C, P) \in \{+1,-1\}^2$ displaced to known $\mathbf{X}_0 = (40\;\mathrm{nm}, -25\;\mathrm{nm})$ with superimposed $+0.05$ edge canting must recover $(x_m, y_m)$ within $< 0.2\;\mathrm{nm}$, fitted $r_{\mathrm{core}}$ within $< 2\%$, and exact $(P, C)$ with $100\%$ accuracy (explicitly regressing the legacy `vortex.py:57` negative-polarity bias).
3. **Core-Local Energy Recovery Gate:** On a synthetic parabolic background plus localized Gaussian pinning well of depth $\Delta E = 0.08\times 10^{-18}\;\mathrm{J}$ and width $15\;\mathrm{nm}$, `VortexCoreLocalEnergy` ($r_{\mathrm{ap}} = 16\;\mathrm{nm}$) must recover $\Delta E$ within $< 2\%$ while global energy shows smooth parabolic confinement (INL Fig. 32).
4. **2D Spatial FFT Winding & Phase Gate:** On a synthetic rotating azimuthal wave $m_z(r,\varphi,t) = J_1(k r)\cos(\varphi \mp \omega_0 t)$, `compute_spatial_fft_mode_map` must recover peak frequency $f_0 = \omega_0/(2\pi)$ and exact $\pm 2\pi$ azimuthal phase winding separating CCW ($m=+1$) from CW ($m=-1$) modes (INL Fig. 24).
5. **Breakdown Guardrail & 4-Lane Parity Gate:** An `add_iv_sweep` exceeding `stop_on_breakdown_ratio = 0.95` must halt cleanly with typed completion status `stopped_breakdown_guardrail`, and all four lanes must agree on every scalar observable within FP64 tolerances once implemented.

(limitations)=
## 11. Limitations

- **Single-vortex assumption in `VortexCoreState`:** During transient vortex–antivortex pair creation (core polarity reversal) or multi-domain breakdown at very large diameters, `VortexCoreState` tracks only the highest-$|m_z|$ core and emits a `multi_core_detected` diagnostic flag.
- **No automated nonlinear foldover branch-continuation:** `add_rf_frequency_sweep` sweeps frequencies sequentially (optionally warm-starting upward and downward branches to reveal nonlinear foldover hysteresis), rather than using pseudo-arclength continuation.
- **Offline vs online 2D FFT memory footprint:** Pixelwise 2D spatial FFT (`compute_spatial_fft_mode_map`) operates on uniformly sampled planar monitor snapshots stored in Zarr (`0970-planar-monitor-sampling-and-projection.md`); streaming online multi-frequency DFTs across full 3D volumetric meshes are deferred beyond v1.
- **Irregular 1D traces:** The trace FFT/PSD helpers reject timestamp jitter above the documented floating-point tolerance. They do not perform interpolation or claim a nonuniform DFT; the caller must explicitly resample or choose a method designed for irregular samples.

(scientific-bibliography)=
## 12. Scientific Bibliography

1. A. A. Tulapurkar, Y. Suzuki, A. Fukushima, H. Kubota, H. Maehara, K. Tsunekawa, D. D. Djayaprawira, N. Watanabe, and S. Yuasa, *"Spin-torque diode effect in magnetic tunnel junctions"*, *Nature* **438**, 339–342 (2005). DOI: [`10.1038/nature04207`](https://doi.org/10.1038/nature04207)
2. J. C. Sankey, Y.-T. Cui, J. Z. Sun, J. C. Slonczewski, R. A. Buhrman, and D. C. Ralph, *"Measurement of the spin-transfer-torque vector in magnetic tunnel junctions"*, *Nature Physics* **4**, 67–71 (2008). DOI: [`10.1038/nphys783`](https://doi.org/10.1038/nphys783)
3. H. Kubota, A. Fukushima, K. Yakushiji, T. Nagahama, S. Yuasa, K. Ando, H. Maehara, Y. Nagamine, K. Tsunekawa, D. D. Djayaprawira, N. Watanabe, and Y. Suzuki, *"Quantitative measurement of voltage dependence of spin-transfer torque in MgO-based magnetic tunnel junctions"*, *Nature Physics* **4**, 37–41 (2008). DOI: [`10.1038/nphys784`](https://doi.org/10.1038/nphys784)
4. A. S. Jenkins, L. San Emeterio Alvarez, S. Menshawy, P. Bortolotti, V. Cros, P. P. Freitas, and R. Ferreira, *"Electrical characterisation of higher order spin wave modes in vortex-based magnetic tunnel junctions"*, *Commun. Phys.* **4**, 107 (2021). DOI: [`10.1038/s42005-021-00614-3`](https://doi.org/10.1038/s42005-021-00614-3)
5. L. Martins, A. S. Jenkins, L. S. E. Alvarez, J. Borme, T. Böhnert, J. Ventura, P. P. Freitas, and R. Ferreira, *"Non-volatile artificial synapse based on a vortex nano-oscillator"*, *Sci. Rep.* **11**, 16094 (2021). DOI: [`10.1038/s41598-021-95569-4`](https://doi.org/10.1038/s41598-021-95569-4)
6. A. S. Jenkins, L. Martins, L. C. Benetti, A. Schulman, P. Anacleto, M. S. Claro, I. Caha, F. L. Deepak, E. Paz, and R. Ferreira, *"The impact of local pinning sites in magnetic tunnel junctions with non-homogeneous free layers"*, *Commun. Mater.* **5** (2024). DOI: [`10.1038/s43246-023-00423-x`](https://doi.org/10.1038/s43246-023-00423-x)
7. K. Yu. Guslienko, A. N. Slavin, V. Tiberkevich, and S.-K. Kim, *"Dynamic Origin of Azimuthal Modes Splitting in Vortex-State Magnetic Dots"*, *Phys. Rev. Lett.* **101**, 247203 (2008). DOI: [`10.1103/PhysRevLett.101.247203`](https://doi.org/10.1103/PhysRevLett.101.247203)
8. S. Amara-Dababi, R. C. Sousa, M. Chshiev, H. Béa, J. Alvarez-Hérault, L. Lombard, I. L. Prejbeanu, K. Mackay, and B. Dieny, *"Charge trapping-detrapping mechanism of barrier breakdown in MgO magnetic tunnel junctions"*, *Appl. Phys. Lett.* **99**, 083501 (2011). DOI: [`10.1063/1.3615654`](https://doi.org/10.1063/1.3615654)
9. C. Chopin, L. Martins, L. Benetti, S. de Wergifosse, A. S. Jenkins, R. Ferreira, and F. Abreu Araujo, *"A semi-analytical model to simulate the spin-diode effect and accelerate its use in neuromorphic computing"*, arXiv:2301.11980 (2023). DOI: [`10.48550/arXiv.2301.11980`](https://doi.org/10.48550/arXiv.2301.11980)

(source-code-index)=
## 13. Source-Code and Contract Anchor Index

| Source ID | Repository Path | Symbol / Anchor | Responsibility | Lane | Evidence Status |
|---|---|---|---|---|---|
| `src-quantity-id` | `crates/fullmag-quantities/src/id.rs` | `QuantityId` | Frozen wire-format quantity registry (target for `Mtj*`, `SpinDiode*`, `VortexCore*`) | Shared IR/API | `source_implemented` |
| `src-hysteresis-point` | `crates/fullmag-runner/src/hysteresis.rs` | `HysteresisPoint` | Settled hysteresis output record (target for electrical $R(H)$ and per-layer fields) | Shared Runner | `source_implemented` |
| `src-stages-builder` | `packages/fullmag-py/src/fullmag/world.py` | `class StudyStagesBuilder` | Stage-first Python study builder (target for `add_iv_sweep`, `add_rf_frequency_sweep`, `add_bias_current_sweep`) | Python DSL | `source_implemented` |
| `src-vortex-track` | `packages/fullmag-py/src/fullmag/analysis/vortex.py` | `track_vortex_core` | Existing offline vortex core centroid tracker (baseline to fix $+m_z$ polarity bias) | Offline Python | `source_implemented` |
| `src-vortex-subpixel` | `packages/fullmag-py/src/fullmag/analysis/vortex_fit.py` | `track_vortex_core_subpixel` | Existing subpixel vortex core position refinement | Offline Python | `source_implemented` |
| `src-orbit-metrics` | `packages/fullmag-py/src/fullmag/analysis/vortex_fit.py` | `compute_orbit_metrics` | Existing gyrotropic orbit radius and frequency analyzer | Offline Python | `source_implemented` |
| `src-fft-trace` | `packages/fullmag-py/src/fullmag/analysis/spectrum.py` | `fft_from_trace` | Existing 1D trace FFT utility (baseline for 2D pixelwise mode-map extension) | Offline Python | `source_implemented` |
| `src-psd-trace` | `packages/fullmag-py/src/fullmag/analysis/spectrum.py` | `psd_from_trace` | Existing 1D trace PSD utility for STNO/bias-current sweeps | Offline Python | `source_implemented` |
| `test-trace-psd` | `packages/fullmag-py/tests/test_spectrum_trace_psd.py` | `test_windowed_psd_integrates_bin_centered_sinusoid_variance` | Verify window-energy normalization, transient slicing, roundoff tolerance, and rejection of jittered or under-resolved timestamps | Offline Python | `source_test` |
| `src-fit-lorentzian` | `packages/fullmag-py/src/fullmag/analysis/fitting.py` | `fit_lorentzian_linewidth` | Existing Lorentzian linewidth fitting utility | Offline Python | `source_implemented` |
| `src-stno-report` | `packages/fullmag-py/src/fullmag/analysis/stno_report.py` | `analyze_stno_artifacts` | Existing STNO artifact summary helper | Offline Python | `source_implemented` |
| `runner-fem-mtj-sweeps` | `crates/fullmag-runner/src/mtj_sweeps.rs` | `PersistentFemMtjSession` | Persistent FEM CPU/GPU MTJ session driving `IvSweep`, `BiasCurrentSweep`, `RfFrequencySweep`, Zarr traces/PSDs, and `[n_t, n_nodes, 3]` snapshots | FEM CPU/GPU | `contract_test` |
| `runner-fem-vortex-core` | `crates/fullmag-runner/src/native_fem/mtj_transport.rs` | `compute_fem_vortex_core` | Volume-weighted FEM CPU/GPU polarity-agnostic vortex core position, chirality, polarity, radius, and moving-aperture core-local energy evaluator | FEM CPU/GPU | `contract_test` |
| `engine-fdm-vortex-core` | `crates/fullmag-engine/src/mtj_observables.rs` | `evaluate_vortex_core_observables` | Reference FDM CPU polarity-agnostic vortex core tracker and moving-aperture core-local energy integrator supporting Voronoi/Sampled spatial fields | FDM CPU | `contract_test` |
| `fdm-cuda-vortex-core` | `backends/fdm/api/c_api.cpp` | `fullmag_fdm_backend_configure_mtj_observables_v1` | C API entry configuring device-resident CUDA vortex core tracking and moving-aperture local energy reductions | FDM GPU | `contract_test` |
| `test-b5-m32c-vortex-energy` | `crates/fullmag-runner/tests/mtj_m3_2c_b5_voronoi_vortex_energy.rs` | `b5_t0_standalone_voronoi_vortex_4lane_core_energy_parity` | M3.2c B5 ($T=0$) 4-lane (FDM/FEM CPU/GPU) Voronoi moving-aperture `VortexCoreLocalEnergy` parity contract gate | All 4 lanes | `contract_test` |
| `test-fem-m22d2-sweeps` | `crates/fullmag-runner/tests/mtj_m2_2d2_fem_demag_sweeps.rs` | `fem_m22d2_bias_current_sweep_vortex_polarity_symmetry_and_psd` | M2.2d-2 FEM CPU `BiasCurrentSweep` vortex polarity symmetry, core tracking, and PSD Zarr contract gate | FEM CPU | `contract_test` |
| `test-fem-m22d2-hysteresis` | `crates/fullmag-runner/tests/mtj_m2_2d2_fem_demag_sweeps.rs` | `fem_m22d2_electrical_hysteresis_implicit_4t_probe_and_fdm_parity` | M2.2d-2 FEM CPU vs FDM M1.2 electrical `Hysteresis` (`hysteresis.zarr`, implicit 4T probe, DC bias) parity gate | FEM CPU | `contract_test` |
| `fem-gpu-query-electrical-api` | `backends/fem/gpu/cuda/transport/tunnel_barrier_robin_gpu.cu` | `finalize_nonlinear_stage_scalars_kernel` | CUDA device kernel reducing barrier current, breakdown ratio, and stage electrical scalars | FEM GPU | `contract_test` |
| `test-fem-m22e-hysteresis` | `crates/fullmag-runner/tests/mtj_m2_2e_fem_gpu_parity.rs` | `fem_gpu_electrical_hysteresis_with_split_demag_parity` | M2.2e RTX 3080 vs FEM CPU parity gate for electrical `Hysteresis` with split-interface airbox demag | FEM GPU | `contract_test` |
| `test-fem-m22e-sweeps` | `crates/fullmag-runner/tests/mtj_m2_2e_fem_gpu_parity.rs` | `fem_gpu_iv_bias_rf_sweeps_parity` | M2.2e RTX 3080 vs FEM CPU parity gate across `IvSweep`, `BiasCurrentSweep`, and `RfFrequencySweep` | FEM GPU | `contract_test` |
| `plan-electrical-quantities` | `docs/physics/1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md` | `DOC-ANCHOR:contract-1040-electrical-quantities` | Normative terminal resistance, conductance, TMR, Joule power, and breakdown ratio definitions | All 4 lanes | `planned_contract` |
| `plan-spin-diode-lockin` | `docs/physics/1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md` | `DOC-ANCHOR:contract-1040-spin-diode-lockin` | Normative time-domain rectified voltage, lock-in quadrature, passive zero-DC-bias harvesting efficiency, biased incremental power comparison and energy-accounting requirements, and chirality symmetry breaking | All 4 lanes | `planned_contract` |
| `plan-vortex-diagnostics` | `docs/physics/1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md` | `DOC-ANCHOR:contract-1040-vortex-diagnostics` | Normative polarity-agnostic 5-field online core tracker $(x_m, y_m, P, C, r_{\mathrm{core}})$ and moving-aperture $E_{\mathrm{core}}$ | All 4 lanes | `planned_contract` |
| `plan-spatial-fft-sweeps` | `docs/physics/1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md` | `DOC-ANCHOR:contract-1040-spatial-fft-sweeps` | Normative 2D pixelwise spatial FFT mode maps and MTJ sweep stage contracts | All 4 lanes | `planned_contract` |
