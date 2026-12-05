# MTJ Lumped External Circuit, Bias Tee, RF Impedance Matching, and Series Rectenna Coupling

- **Status:** Draft — implementation-blocking normative physics and runtime contract (`implemented_partial`)
- **Owners:** Fullmag core
- **Last updated:** 2026-12-05
- **Related Physics Notes:** `docs/physics/0950-quasistatic-microwave-antenna-field-basis-and-k-selective-excitation.md`, `docs/physics/0960-spin-torque-sign-units-and-prescribed-sot.md`, `docs/physics/0970-spin-hall-drift-diffusion-transport.md`, `docs/physics/0980-dynamic-current-and-oersted-coupling.md`, `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md`, `docs/physics/1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md`
- **Related ADRs & Specs:** `docs/adr/0089-mtj-external-circuit-and-electrical-observables-contract.md`, `docs/specs/mtj-dynamics-runtime-contract-v1.md`
- **Formula & Operator Versions:** `mtj_circuit_lumped_dae.fullmag.v1`, `mtj_bias_tee_ideal.fullmag.v1`, `mtj_oersted_superposition.fullmag.v1`

(problem-statement)=
## 1. Problem Statement

Realistic Magnetic Tunnel Junction (MTJ) devices—anchored here on the INL Braga vortex-MTJ sample `VPW34-TJ8562` ($d = 100\text{–}1000\;\mathrm{nm}$, $R_{\mathrm{MTJ}} \in [35, 2650]\;\Omega$, $\mathrm{TMR} > 100\text{–}200\%$, elevated $600\;\mathrm{nm}$ integrated field line with $0.08\text{–}0.10\;\mathrm{mT\,mA^{-1}}$, low-resistivity Si substrate)—never operate under an idealized, stiffly prescribed constant current density $\mathbf{J}_c(t)$ inside the nanopillar. Instead, the 3D tunnel junction sits inside an external microwave and DC measurement network that couples bidirectionally to the time-varying junction conductance $G_{\mathrm{MTJ}}(\mathbf{m}(t), V_{\mathrm{junc}}(t))$:

1. **Impedance mismatch and dynamic loading ($Z_0 = 50\;\Omega$):** When $R_{\mathrm{MTJ}}(t)$ varies dynamically by $100\text{–}200\%$ during hysteresis or gyrotropic/GHz resonance across diameters spanning $R_{\mathrm{MTJ}} \sim 35\;\Omega$ ($d=1000\;\mathrm{nm}$) to $2650\;\Omega$ ($d=400\;\mathrm{nm}$), the RF reflection coefficient $\Gamma(\omega)$ modulates both the instantaneous RF current delivered to the pillar and the absorbed RF power $P_{\mathrm{abs}} = (1 - |\Gamma|^2) P_{\mathrm{inc}}$.
2. **Three physical device topologies (INL Fig. 16):**
   - `four_terminal` (4T Kelvin): separate current-injection and high-impedance voltage-sense terminals eliminate series lead/contact resistance $R_s$, isolating intrinsic nanopillar $R_{\mathrm{MTJ}}$ and $\mathrm{TMR}$.
   - `two_terminal_with_field_line` (2T + FL): the MTJ carries $I_{\mathrm{tot}}(t)$ through series contact resistance $R_s$, while the elevated integrated field line ($h \approx 600\text{–}750\;\mathrm{nm}$ above the free layer) carries an **independent** DC/RF current $I_{\mathrm{FL}}(t)$ producing a local in-plane magnetic field along the MTJ easy axis ($\hat{\mathbf{y}}$).
   - `series_rectenna` (Series FL + MTJ): the **identical** current $I_{\mathrm{FL}}(t) = I_{\mathrm{tot}}(t)$ passes sequentially through the MTJ pillar and the elevated integrated field line, coherently driving three torques at frequency $f_{\mathrm{rf}}$: (i) interfacial MgO spin-transfer torque, (ii) circular pillar Oersted field $\mathbf{H}_{\mathrm{oe}}^{\mathrm{pillar}}$, and (iii) uniform in-plane field-line RF field $\mathbf{H}_{\mathrm{FL}}(t) = I_{\mathrm{tot}}(t)\,\mathbf{h}_{\mathrm{FL}}(\mathbf{r})$.
3. **Bias tee and RF parasitics:** Microwave spin-diode detection separates the DC port (voltmeter / harvesting load $R_{\mathrm{load}}$ and optional DC bias $I_{\mathrm{bias}}$ or $V_{\mathrm{bias}}$ behind choke $L_{\mathrm{tee}}$) from the RF generator ($Z_0 = 50\;\Omega$, incident power $P_{\mathrm{dBm}}$ behind blocking capacitor $C_{\mathrm{tee}}$), while contact-pad capacitance $C_p$ and low-resistance Si substrate shunt resistance $R_p$ divert high-frequency current above $1\;\mathrm{GHz}$.

This note freezes the governing differential-algebraic equations (DAE), sign conventions, multi-source Oersted superposition rules, Python DSL (`ExternalCircuit`), `ProblemIR` contract, and stage-coupled C++/CUDA numerical realization across all four Fullmag execution lanes (FDM CPU, FDM GPU, FEM CPU, FEM GPU).

(governing-equations)=
## 2. Governing Equations

### 2.1 Terminal Orientation & Polarity Convention

Consistent with `docs/physics/0960-spin-torque-sign-units-and-prescribed-sot.md` (§2.3) and `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md`, the stack unit normal $\hat{\mathbf{n}}_{\mathrm{stack}}$ points from the fixed/reference layer (RL, bottom) to the free layer (FL, top) ($\hat{\mathbf{n}}_{\mathrm{stack}} = +\hat{\mathbf{z}}$ in bottom-pinned `VPW34-TJ8562`). Positive conventional terminal current $I_{\mathrm{tot}} > 0$ flows **along $+\hat{\mathbf{n}}_{\mathrm{stack}}$ (RL $\to$ FL)**, corresponding to **electrons flowing FL $\to$ RL** (matching $+I_{\mathrm{DC}}$ in INL Fig. 27 and right-hand-rule Oersted chirality $C = +1$, CW from bottom). The intrinsic junction potential drop is oriented consistently as $V_{\mathrm{junc}} \equiv \Phi_{\mathrm{RL}} - \Phi_{\mathrm{FL}}$, so $V_{\mathrm{junc}} > 0$ drives $I_{\mathrm{MTJ}} = G_{\mathrm{MTJ}}(\mathbf{m}, V_{\mathrm{junc}})\,V_{\mathrm{junc}} > 0$.

(contract-1030-rf-matching)=
### 2.2 Incident RF Source (Thévenin Equivalent at $Z_0$)

A microwave generator delivering incident power $P_{\mathrm{dBm}}$ into a matched transmission line of characteristic impedance $Z_0$ (canonically $50\;\Omega$) at carrier frequency $f_{\mathrm{rf}}$ and initial phase $\phi_{\mathrm{rf}}$ is represented by its exact Thévenin open-circuit voltage source $v_s(t)$ in series with $Z_0$:

```{math}
:label: eq-1030-rf-thevenin
P_{\mathrm{inc}} = 10^{(P_{\mathrm{dBm}} - 30)/10}, \qquad
V_{\mathrm{Th,peak}} = \sqrt{8 Z_0 P_{\mathrm{inc}}}, \qquad
v_s(t) = V_{\mathrm{Th,peak}}\cos(2\pi f_{\mathrm{rf}} t + \phi_{\mathrm{rf}}).
```

For $P_{\mathrm{dBm}} = -20\;\mathrm{dBm}$ ($P_{\mathrm{inc}} = 10\;\mu\mathrm{W}$, INL Fig. 40) and $Z_0 = 50\;\Omega$, $V_{\mathrm{Th,peak}} = 63.25\;\mathrm{mV}$.

(contract-1030-circuit-dae)=
### 2.3 Nonlinear Time-Domain Lumped Circuit & Bias-Tee DAE

Let $G_{\mathrm{MTJ}}(\mathbf{m}, V_{\mathrm{junc}}) \equiv I_{\mathrm{MTJ}} / V_{\mathrm{junc}} > 0$ denote the instantaneous chord conductance of the 3D nanopillar extracted from the coupled charge/tunnel-barrier solve (`1020`, Tier 1 or Tier 2). Kirchhoff's current law (KCL) at the intrinsic junction node (`junc`) with parallel pad capacitance $C_p \ge 0$ and substrate shunt resistance $R_p > 0$ (open circuit $R_p^{-1} = 0$ when omitted) reads:

```{math}
:label: eq-1030-junction-kcl
C_p \frac{\mathrm{d}V_{\mathrm{junc}}}{\mathrm{d}t} + \left(G_{\mathrm{MTJ}}(\mathbf{m}, V_{\mathrm{junc}}) + \frac{1}{R_p}\right)V_{\mathrm{junc}} = I_{\mathrm{tot}}(t).
```

Kirchhoff's voltage law (KVL) across the series lead/contact resistance $R_s \ge 0$ and (in `series_rectenna` topology) series field-line inductance $L_{\mathrm{FL}} \ge 0$ relates the external port voltage $V_{\mathrm{node}}(t)$ to $V_{\mathrm{junc}}(t)$:

```{math}
:label: eq-1030-series-kvl
V_{\mathrm{node}}(t) = V_{\mathrm{junc}}(t) + R_s I_{\mathrm{tot}}(t) + L_{\mathrm{FL}}\frac{\mathrm{d}I_{\mathrm{tot}}}{\mathrm{d}t}.
```

In `four_terminal` topology, the Kelvin voltage sense reads $V_{\mathrm{sense}}(t) = V_{\mathrm{junc}}(t)$ directly, removing the $R_s I_{\mathrm{tot}}(t)$ drop while preserving $R_s$ in the outer current-injection loop.

At the bias-tee tee junction, total current splits into the DC port branch ($I_{\mathrm{dc}}$, passing through choke inductor $L_{\mathrm{tee}}$) and the RF port branch ($I_{\mathrm{rf}}$, passing through blocking capacitor $C_{\mathrm{tee}}$ with voltage $V_C$ oriented positive on the generator side):

```{math}
:label: eq-1030-bias-tee-dae
I_{\mathrm{tot}}(t) = I_{\mathrm{dc}}(t) + I_{\mathrm{rf}}(t), \qquad
v_s(t) - Z_0 I_{\mathrm{rf}}(t) - V_C(t) = V_{\mathrm{node}}(t), \qquad
C_{\mathrm{tee}}\frac{\mathrm{d}V_C}{\mathrm{d}t} = I_{\mathrm{rf}}(t), \qquad
L_{\mathrm{tee}}\frac{\mathrm{d}I_{\mathrm{dc}}}{\mathrm{d}t} = V_{\mathrm{dc,port}}(t) - V_{\mathrm{node}}(t).
```

The DC port terminal voltage $V_{\mathrm{dc,port}}(t)$ obeys either the Norton current-bias law (with parallel voltmeter/harvesting load $R_{\mathrm{load}}$) or the mutually exclusive Thévenin voltage-bias law:

```{math}
:label: eq-1030-dc-port-source
V_{\mathrm{dc,port}}(t) = \begin{cases}
R_{\mathrm{load}}\left(I_{\mathrm{bias}} - I_{\mathrm{dc}}(t)\right), & \text{current-biased DC port } (V_{\mathrm{bias}} = \text{None}), \\
V_{\mathrm{bias}} - R_{\mathrm{load}} I_{\mathrm{dc}}(t), & \text{voltage-biased DC port } (I_{\mathrm{bias}} = 0).
\end{cases}
```

In the ideal open-circuit voltmeter limit ($R_{\mathrm{load}} \to \infty$ under current bias), the DC branch enforces $I_{\mathrm{dc}}(t) = I_{\mathrm{bias}}$ identically (so passive spin-diode detection sets $I_{\mathrm{bias}} = 0 \implies I_{\mathrm{dc}} = 0$).

### 2.4 Ideal Bias-Tee Quasi-Steady Reduction ($C_{\mathrm{tee}} \to \infty$, $L_{\mathrm{tee}} \to \infty$)

Physical microwave bias tees use $C_{\mathrm{tee}} \sim 100\;\mathrm{nF}$ and $L_{\mathrm{tee}} \sim 10\;\mu\mathrm{H}$, whose charging time constants ($Z_0 C_{\mathrm{tee}} \sim 5\;\mu\mathrm{s}$, $L_{\mathrm{tee}}/R_{\mathrm{load}} \sim 0.1\text{–}10\;\mu\mathrm{s}$) exceed practical micromagnetic run durations ($10\text{–}200\;\mathrm{ns}$) by orders of magnitude. When `bias_tee_c=None` and `bias_tee_l=None` (the canonical default for RF spin-diode sweeps), Fullmag enforces the **ideal bias-tee separation constraint** over each RF period $T = 1/f_{\mathrm{rf}}$:

```{math}
:label: eq-1030-ideal-bias-tee
\langle I_{\mathrm{rf}} \rangle_T = 0, \qquad
V_C = -\langle V_{\mathrm{node}} \rangle_T = -V_{\mathrm{DC}}, \qquad
I_{\mathrm{dc}} = \begin{cases}
I_{\mathrm{bias}} - V_{\mathrm{DC}} / R_{\mathrm{load}}, & \text{current bias } (R_{\mathrm{load}} < \infty), \\
(V_{\mathrm{bias}} - V_{\mathrm{DC}}) / R_{\mathrm{load}}, & \text{voltage bias } (0 < R_{\mathrm{load}} < \infty),
\end{cases}
```

where the slow DC capacitor offset $V_C$ and choke current $I_{\mathrm{dc}}$ are updated by cycle-synchronous fixed-point relaxation at the end of each RF period $T$ (converging in $2\text{–}4$ cycles without slow $\mu\mathrm{s}$ startup transients).

### 2.5 Small-Signal Microwave Impedance, Reflection Coefficient, and Shunt Divider

Around an operating resistance $R_{\mathrm{MTJ}} = G_{\mathrm{MTJ}}^{-1}$ at angular frequency $\omega = 2\pi f_{\mathrm{rf}}$, the complex effective load impedance $Z_{\mathrm{MTJ,eff}}(\omega)$, reflection coefficient $\Gamma(\omega)$, and absorbed RF power $P_{\mathrm{abs}}$ are:

```{math}
:label: eq-1030-small-signal-impedance
Z_{\mathrm{MTJ,eff}}(\omega) = R_s + \left(G_{\mathrm{MTJ}} + \frac{1}{R_p} + i\omega C_p\right)^{-1} + i\omega L_{\mathrm{FL}}, \qquad
\Gamma(\omega) = \frac{Z_{\mathrm{MTJ,eff}}(\omega) - Z_0}{Z_{\mathrm{MTJ,eff}}(\omega) + Z_0}, \qquad
P_{\mathrm{abs}} = \left(1 - |\Gamma(\omega)|^2\right) P_{\mathrm{inc}}.
```

The complex peak RF current $\tilde{I}_L$ entering the load and the fraction $\tilde{I}_{\mathrm{MTJ}}$ actually traversing the intrinsic MgO barrier (attenuated by the shunt parasitics $(R_p, C_p)$ above $1\;\mathrm{GHz}$) satisfy:

```{math}
:label: eq-1030-shunt-divider
\tilde{I}_L = \frac{\sqrt{8 Z_0 P_{\mathrm{inc}}}}{Z_{\mathrm{MTJ,eff}}(\omega) + Z_0}, \qquad
\tilde{I}_{\mathrm{MTJ}} = \tilde{I}_L \left[1 + R_{\mathrm{MTJ}}\left(\frac{1}{R_p} + i\omega C_p\right)\right]^{-1}.
```

For two-terminal DC characterization across circular nanopillars of nominal diameter $d$ with etch sidewall narrowing $\Delta d_{\mathrm{etch}} \ge 0$ (INL Fig. 41), the measured 2T resistance combines $R_s$ with the areal resistance-area product $(RA)_{\mathrm{eff}}$:

```{math}
:label: eq-1030-2t-diameter-scaling
R_{\mathrm{2T}}(d) = R_s + \frac{4\,(RA)_{\mathrm{eff}}}{\pi\,(d - \Delta d_{\mathrm{etch}})^2}.
```

(contract-1030-rectenna-oersted)=
### 2.6 Multi-Source Dynamic Oersted & Elevated Field-Line Superposition

Extending `docs/physics/0980-dynamic-current-and-oersted-coupling.md` and `docs/physics/0950-quasistatic-microwave-antenna-field-basis-and-k-selective-excitation.md`, the total current-generated magnetic field acting on the multilayer stack is the linear superposition of the self-consistent 3D pillar Oersted field $\mathbf{H}_{\mathrm{oe}}^{\mathrm{pillar}}(\mathbf{r}, t)$ and the elevated integrated field-line antenna basis $\mathbf{h}_{\mathrm{FL}}(\mathbf{r})$ scaled by instantaneous field-line current $I_{\mathrm{FL}}(t)$:

```{math}
:label: eq-1030-oersted-superposition
\mathbf{H}_{\mathrm{oe,tot}}(\mathbf{r}, t) = \mathbf{H}_{\mathrm{oe}}^{\mathrm{pillar}}(\mathbf{r}, t) + I_{\mathrm{FL}}(t)\,\mathbf{h}_{\mathrm{FL}}(\mathbf{r}), \qquad
I_{\mathrm{FL}}(t) = \begin{cases}
0, & \text{topology} = \texttt{four\_terminal}, \\
I_{\mathrm{FL,ext}}(t), & \text{topology} = \texttt{two\_terminal\_with\_field\_line}, \\
I_{\mathrm{tot}}(t), & \text{topology} = \texttt{series\_rectenna}.
\end{cases}
```

Here $[\mathbf{h}_{\mathrm{FL}}] = \mathrm{m^{-1}} = (\mathrm{A\,m^{-1}})\,\mathrm{A}^{-1}$ is precomputed once via `0950` `AntennaFieldSolve` (or an analytic strip reference) without meshing the $600\;\mathrm{nm}$ `AlOx` insulation layer inside the micromagnetic LLG domain. For a flat field-line strip of width $w$ along $\hat{\mathbf{x}}$ centered at height $h$ above the free layer, the analytical Biot–Savart transfer factor along $\hat{\mathbf{y}}$ is:

```{math}
:label: eq-1030-field-line-strip
h_{\mathrm{FL},y} = \frac{H_{\mathrm{FL},y}}{I_{\mathrm{FL}}} = \frac{1}{\pi w}\arctan\!\left(\frac{w}{2 h}\right), \qquad
\frac{B_{\mathrm{FL},y}}{I_{\mathrm{FL}}} = \mu_0\,h_{\mathrm{FL},y}.
```

For INL `VPW34-TJ8562` ($w = 5\;\mu\mathrm{m}$, $h = 0.75\;\mu\mathrm{m}$ = $600\;\mathrm{nm}$ `AlOx` + half of $300\;\mathrm{nm}$ `AlSiCu`), Eq. {eq}`eq-1030-field-line-strip` yields $h_{\mathrm{FL},y} = 8.15\times 10^4\;\mathrm{m^{-1}}$ and $B_{\mathrm{FL},y}/I_{\mathrm{FL}} = 0.102\;\mathrm{mT\,mA^{-1}}$, matching the measured $0.08\text{–}0.10\;\mathrm{mT\,mA^{-1}}$ (INL §1.3, Fig. 27c). Per `0980` §2.3, when $I_{\mathrm{tot}}(t)$ depends on $\mathbf{m}(t)$ through $G_{\mathrm{MTJ}}(\mathbf{m}, V_{\mathrm{junc}})$, the resulting Oersted and series-rectenna fields are **non-variational** (`coupled_diagnostic_nonvariational`) and are excluded from conservative energy minimizers.

(contract-1030-stage-step)=
### 2.7 Stage-Coupled Implicit Circuit DAE Update Inside Every RK Substep

Because the electrical RC time constant $\tau_{RC} = R_{\mathrm{MTJ}} C_p \sim 1\text{–}50\;\mathrm{ps}$ (or $\tau_{RL} = L_{\mathrm{FL}}/R_s$) can be comparable to or much shorter than the magnetic RK step $\Delta t$, solving Eqs. {eq}`eq-1030-junction-kcl`–{eq}`eq-1030-bias-tee-dae` explicitly would impose severe stability limits. Inside every magnetic RK stage $s$ advancing from $t_n$ to $t_{n,s} = t_n + c_s \Delta t$ (stage increment $\delta t_s > 0$) with instantaneous trial magnetization $\mathbf{m}^{(s)}$, the circuit state vector $\mathbf{y} = [V_{\mathrm{junc}}, I_{\mathrm{tot}}, V_C, I_{\mathrm{dc}}]^T$ is advanced implicitly via the **A-stable implicit trapezoidal (Crank–Nicolson) residual** (falling back to BDF1/backward Euler on the first sub-step after a discontinuous drive event):

```{math}
:label: eq-1030-stage-implicit-update
\mathbf{M}_{\mathrm{ckt}}\,\frac{\mathbf{y}^{(s)} - \mathbf{y}^{(n)}}{\delta t_s} - \frac{1}{2}\left[\mathbf{F}_{\mathrm{ckt}}\!\left(\mathbf{y}^{(s)}, \mathbf{m}^{(s)}, t_{n,s}\right) + \mathbf{F}_{\mathrm{ckt}}\!\left(\mathbf{y}^{(n)}, \mathbf{m}^{(n)}, t_n\right)\right] = \mathbf{0},
```

where $\mathbf{M}_{\mathrm{ckt}} = \operatorname{diag}(C_p, L_{\mathrm{FL}}, C_{\mathrm{tee}}, L_{\mathrm{tee}})$ is the diagonal mass matrix (singular when reactive parasitics vanish, turning the corresponding rows into exact algebraic KCL/KVL constraints). At each RK stage, the $4\times 4$ (or $2\times 2$ in ideal-bias-tee mode) nonlinear system is solved to machine precision ($|\Delta V_{\mathrm{junc}}| \le 10^{-12}\;\mathrm{V}$) in $1\text{–}3$ damped Newton iterations coupled with the Tier-1/Tier-2 3D transport evaluation of $G_{\mathrm{MTJ}}(\mathbf{m}^{(s)}, V_{\mathrm{junc}}^{(s)})$.

(symbols-and-si-units)=
## 3. Symbols and SI Units

| Symbol | Meaning | SI Unit |
|---|---|---|
| $t$ | Physical simulation time | $\mathrm{s}$ |
| $t_n$ | Accepted magnetic step start time | $\mathrm{s}$ |
| $t_{n,s}$ | Runge-Kutta stage evaluation time $t_n + c_s \Delta t$ | $\mathrm{s}$ |
| $\delta t_s$ | Stage-local circuit integration increment | $\mathrm{s}$ |
| $\Delta t$ | Magnetic time-integrator step size | $\mathrm{s}$ |
| $c_s$ | Runge-Kutta stage abscissa | $1$ |
| $T$ | RF carrier period $1 / f_{\mathrm{rf}}$ | $\mathrm{s}$ |
| $f_{\mathrm{rf}}$ | RF generator carrier frequency | $\mathrm{Hz}$ |
| $\omega$ | Angular RF frequency $2\pi f_{\mathrm{rf}}$ | $\mathrm{rad\,s^{-1}}$ |
| $\phi_{\mathrm{rf}}$ | Initial RF generator phase | $\mathrm{rad}$ |
| $P_{\mathrm{dBm}}$ | Incident RF source power in dBm referenced to $1\;\mathrm{mW}$ | $1$ |
| $P_{\mathrm{inc}}$ | Incident RF available power | $\mathrm{W}$ |
| $P_{\mathrm{abs}}$ | Net RF power absorbed by effective MTJ load | $\mathrm{W}$ |
| $Z_0$ | RF transmission line and generator characteristic impedance | $\Omega$ |
| $V_{\mathrm{Th,peak}}$ | Thévenin open-circuit peak RF voltage amplitude | $\mathrm{V}$ |
| $v_s$ | Instantaneous Thévenin RF source voltage | $\mathrm{V}$ |
| $V_{\mathrm{junc}}$ | Intrinsic MTJ barrier voltage drop $\Phi_{\mathrm{RL}} - \Phi_{\mathrm{FL}}$ | $\mathrm{V}$ |
| $V_{\mathrm{node}}$ | External two-terminal port node voltage | $\mathrm{V}$ |
| $V_{\mathrm{sense}}$ | Four-terminal Kelvin voltage sense readout | $\mathrm{V}$ |
| $V_C$ | Bias-tee RF blocking capacitor voltage | $\mathrm{V}$ |
| $V_{\mathrm{dc,port}}$ | Voltage at DC port side of bias-tee choke | $\mathrm{V}$ |
| $V_{\mathrm{DC}}$ | Cycle-averaged DC node voltage | $\mathrm{V}$ |
| $V_{\mathrm{bias}}$ | Prescribed DC voltage-source bias | $\mathrm{V}$ |
| $I_{\mathrm{tot}}$ | Total conventional current entering the MTJ branch along $+\hat{\mathbf{n}}_{\mathrm{stack}}$ | $\mathrm{A}$ |
| $I_{\mathrm{MTJ}}$ | Intrinsic tunneling current traversing the MgO barrier | $\mathrm{A}$ |
| $I_{\mathrm{dc}}$ | Instantaneous current through bias-tee DC choke branch | $\mathrm{A}$ |
| $I_{\mathrm{rf}}$ | Instantaneous current through bias-tee RF blocking branch | $\mathrm{A}$ |
| $I_{\mathrm{bias}}$ | Prescribed DC bias current source | $\mathrm{A}$ |
| $I_{\mathrm{FL}}$ | Instantaneous current in the elevated integrated field line | $\mathrm{A}$ |
| $I_{\mathrm{FL,ext}}$ | Independent external field-line drive current in 2T+FL topology | $\mathrm{A}$ |
| $\tilde{I}_L$ | Small-signal complex peak RF load current phasor | $\mathrm{A}$ |
| $\tilde{I}_{\mathrm{MTJ}}$ | Small-signal complex peak RF current phasor through intrinsic MTJ | $\mathrm{A}$ |
| $G_{\mathrm{MTJ}}$ | Instantaneous 3D MTJ chord conductance | $\mathrm{S}$ |
| $R_{\mathrm{MTJ}}$ | Instantaneous 3D MTJ resistance $G_{\mathrm{MTJ}}^{-1}$ | $\Omega$ |
| $R_s$ | Series lead and contact resistance | $\Omega$ |
| $R_p$ | Parallel pad and Si-substrate shunt leakage resistance | $\Omega$ |
| $R_{\mathrm{load}}$ | DC port voltmeter or energy-harvesting load resistance | $\Omega$ |
| $R_{\mathrm{2T}}$ | Measured two-terminal DC device resistance | $\Omega$ |
| $(RA)_{\mathrm{eff}}$ | Effective resistance-area product of the MTJ barrier | $\Omega\,\mathrm{m^2}$ |
| $C_p$ | Shunt contact-pad and substrate capacitance | $\mathrm{F}$ |
| $L_{\mathrm{FL}}$ | Series integrated field-line inductance | $\mathrm{H}$ |
| $C_{\mathrm{tee}}$ | Bias-tee RF blocking capacitance | $\mathrm{F}$ |
| $L_{\mathrm{tee}}$ | Bias-tee RF choke inductance | $\mathrm{H}$ |
| $Z_{\mathrm{MTJ,eff}}$ | Small-signal complex effective load impedance | $\Omega$ |
| $\Gamma$ | Complex microwave reflection coefficient at $Z_0$ | $1$ |
| $d$ | Nominal circular nanopillar diameter | $\mathrm{m}$ |
| $\Delta d_{\mathrm{etch}}$ | Sidewall etch narrowing diameter offset | $\mathrm{m}$ |
| $w$ | Integrated field-line strip width | $\mathrm{m}$ |
| $h$ | Vertical center-to-center height of field line above free layer | $\mathrm{m}$ |
| $\mu_0$ | Vacuum magnetic permeability | $\mathrm{N\,A^{-2}}$ |
| $\mathbf{m}$ | Reduced unit magnetization vector field | $1$ |
| $\mathbf{r}$ | Spatial position vector | $\mathrm{m}$ |
| $\mathbf{H}_{\mathrm{oe,tot}}$ | Total superposed current-induced magnetic field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf{H}_{\mathrm{oe}}^{\mathrm{pillar}}$ | Self-consistent 3D nanopillar Oersted field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf{h}_{\mathrm{FL}}$ | Precomputed unit-current field-line magnetic transfer vector | $\mathrm{m^{-1}}$ |
| $h_{\mathrm{FL},y}$ | Analytical $y$-component unit-current transfer factor for flat strip | $\mathrm{m^{-1}}$ |
| $H_{\mathrm{FL},y}$ | In-plane $y$-component magnetic field from integrated field line | $\mathrm{A\,m^{-1}}$ |
| $B_{\mathrm{FL},y}$ | In-plane $y$-component magnetic flux density from integrated field line | $\mathrm{T}$ |
| $\mathbf{y}$ | Lumped circuit state vector $[V_{\mathrm{junc}}, I_{\mathrm{tot}}, V_C, I_{\mathrm{dc}}]^T$ | $\mathrm{V}$ |
| $\mathbf{M}_{\mathrm{ckt}}$ | Diagonal circuit mass matrix $\operatorname{diag}(C_p, L_{\mathrm{FL}}, C_{\mathrm{tee}}, L_{\mathrm{tee}})$ | $\mathrm{s}$ |
| $\mathbf{F}_{\mathrm{ckt}}$ | Nonlinear circuit DAE right-hand-side vector | $\mathrm{A}$ |

*(Note: $\mathbf{y}$, $\mathbf{M}_{\mathrm{ckt}}$, and $\mathbf{F}_{\mathrm{ckt}}$ are heterogeneous block vectors/matrices whose component-wise SI units are $[\mathrm{V}, \mathrm{A}, \mathrm{V}, \mathrm{A}]^T$, $\operatorname{diag}(\mathrm{F}, \mathrm{H}, \mathrm{F}, \mathrm{H})$, and $[\mathrm{A}, \mathrm{V}, \mathrm{A}, \mathrm{V}]^T$ respectively; their table units list the leading row unit for compact representation.)*

(assumptions-and-validity)=
## 4. Assumptions and Validity Domain

1. **Lumped-element microwave regime:** Device lateral dimensions ($d \le 1\;\mu\mathrm{m}$, contact pads $\lesssim 200\;\mu\mathrm{m}$) are much smaller than the free-space and guided electromagnetic wavelength ($\lambda_{\mathrm{em}} \ge 15\;\mathrm{mm}$ at $f_{\mathrm{rf}} \le 20\;\mathrm{GHz}$), justifying a lumped circuit DAE coupled to electroquasistatic charge transport and magnetoquasistatic Oersted fields.
2. **Separable elevated field-line basis:** The elevated `TiWN / 300 nm AlSiCu / TiWN` strip at $h \approx 600\text{–}750\;\mathrm{nm}$ is non-magnetic and well below the skin-depth crossover ($\delta_{\mathrm{AlSiCu}} \approx 1.0\;\mu\mathrm{m} > t_{\mathrm{FL}} = 300\;\mathrm{nm}$ at $10\;\mathrm{GHz}$), making $\mathbf{H}_{\mathrm{FL}}(\mathbf{r}, t) = I_{\mathrm{FL}}(t)\,\mathbf{h}_{\mathrm{FL}}(\mathbf{r})$ accurate across $0\text{–}10\;\mathrm{GHz}$ without meshing the dielectric gap.
3. **Bias-tee separation accuracy:** The ideal bias-tee reduction Eq. {eq}`eq-1030-ideal-bias-tee` is exact for periodic steady-state single-tone RF drives when $\omega L_{\mathrm{tee}} \gg \max(R_{\mathrm{load}}, |Z_{\mathrm{MTJ,eff}}|)$ and $(\omega C_{\mathrm{tee}})^{-1} \ll Z_0$. For sub-MHz broadband pulses or explicit bias-tee ring-up studies, finite `bias_tee_c` and `bias_tee_l` must be specified.
4. **Exclusion from conservative relaxation:** Because $G_{\mathrm{MTJ}}(\mathbf{m}, V_{\mathrm{junc}})$ feeds back into both STT and Oersted fields, active circuit excitation is forbidden during conservative relaxation (`add_relax` / `add_minimize`); circuits execute strictly inside time-domain stages (`add_run`, `add_iv_sweep`, `add_rf_frequency_sweep`, `add_bias_current_sweep`) and DC-biased hysteresis settling (`1040`).

(python-api)=
## 5. Public Python API

### 5.1 Exhaustive `ExternalCircuit` Parameter Contract

| Public Qualified Name | Type | Default | SI Unit | Validation Domain & Errors | Physical Meaning | Backend Support | `ProblemIR` Destination |
|---|---|---|---|---|---|---|---|
| `ExternalCircuit.topology` | `str` | `required` | $1$ | Must be in `{"four_terminal", "two_terminal_with_field_line", "series_rectenna"}`; raises `ValueError` otherwise | Electrical measurement and field-line connection topology | FEM CPU/GPU FP64 (`TimeEvolution` & sweeps, M2.2d/M2.2e); FDM M1.2 CPU/GPU (`Relaxation` & FP32 fail closed) | `external_circuit.topology` |
| `ExternalCircuit.z0` | `float` | `50.0` | $\Omega$ | Finite and `z0 > 0`; raises `ValueError` otherwise | RF generator and transmission-line characteristic impedance | FEM CPU/GPU FP64 (`TimeEvolution` & sweeps, M2.2d/M2.2e); FDM M1.2 CPU/GPU (`Relaxation` & FP32 fail closed) | `external_circuit.z0` |
| `ExternalCircuit.r_series` | `float` | `0.0` | $\Omega$ | Finite and `r_series >= 0`; raises `ValueError` otherwise | Series lead, contact, and pad resistance $R_s$ | FEM CPU/GPU FP64 (`TimeEvolution` & sweeps, M2.2d/M2.2e); FDM M1.2 CPU/GPU (`Relaxation` & FP32 fail closed) | `external_circuit.r_series` |
| `ExternalCircuit.r_shunt` | `Optional[float]` | `None` | $\Omega$ | `None` (open circuit) or finite `r_shunt > 0`; raises `ValueError` otherwise | Parallel pad and Si-substrate shunt leakage resistance $R_p$ | FEM CPU/GPU FP64 (`TimeEvolution` & sweeps, M2.2d/M2.2e); FDM M1.2 CPU/GPU (`Relaxation` & FP32 fail closed) | `external_circuit.r_shunt` |
| `ExternalCircuit.c_pad` | `float` | `0.0` | $\mathrm{F}$ | Finite and `c_pad >= 0`; raises `ValueError` otherwise | Shunt pad and substrate parasitic capacitance $C_p$ | FEM CPU/GPU FP64 (`TimeEvolution` & sweeps, M2.2d/M2.2e); FDM M1.2 CPU/GPU (`Relaxation` & FP32 fail closed) | `external_circuit.c_pad` |
| `ExternalCircuit.l_field_line` | `float` | `0.0` | $\mathrm{H}$ | Finite and `l_field_line >= 0`; must be `0.0` unless `topology == "series_rectenna"` | Series inductance of the integrated field-line antenna $L_{\mathrm{FL}}$ | FEM CPU/GPU FP64 (`TimeEvolution` & sweeps, M2.2d/M2.2e); FDM M1.2 CPU/GPU (`Relaxation` & FP32 fail closed) | `external_circuit.l_field_line` |
| `ExternalCircuit.bias_tee_c` | `Optional[float]` | `None` | $\mathrm{F}$ | `None` (ideal blocking cap) or finite `bias_tee_c > 0`; must match `bias_tee_l` nullability | Bias-tee RF blocking capacitance $C_{\mathrm{tee}}$ | FEM CPU/GPU FP64 (`TimeEvolution` & sweeps, M2.2d/M2.2e); FDM M1.2 CPU/GPU (`Relaxation` & FP32 fail closed) | `external_circuit.bias_tee_c` |
| `ExternalCircuit.bias_tee_l` | `Optional[float]` | `None` | $\mathrm{H}$ | `None` (ideal choke) or finite `bias_tee_l > 0`; must match `bias_tee_c` nullability | Bias-tee RF choke inductance $L_{\mathrm{tee}}$ | FEM CPU/GPU FP64 (`TimeEvolution` & sweeps, M2.2d/M2.2e); FDM M1.2 CPU/GPU (`Relaxation` & FP32 fail closed) | `external_circuit.bias_tee_l` |
| `ExternalCircuit.r_load` | `Optional[float]` | `None` | $\Omega$ | `None` (ideal open voltmeter for current bias or zero-impedance source for voltage bias) or finite `r_load > 0` | DC port voltmeter or energy-harvesting load resistance $R_{\mathrm{load}}$ | FEM CPU/GPU FP64 (`TimeEvolution` & sweeps, M2.2d/M2.2e); FDM M1.2 CPU/GPU (`Relaxation` & FP32 fail closed) | `external_circuit.r_load` |
| `ExternalCircuit.dc_bias_current` | `float` | `0.0` | $\mathrm{A}$ | Finite float; mutually exclusive with non-`None` `dc_bias_voltage` | DC port bias current $I_{\mathrm{bias}}$ oriented RL to FL | FEM CPU/GPU FP64 (`TimeEvolution` & sweeps, M2.2d/M2.2e); FDM M1.2 CPU/GPU (`Relaxation` & FP32 fail closed) | `external_circuit.dc_bias_current` |
| `ExternalCircuit.dc_bias_voltage` | `Optional[float]` | `None` | $\mathrm{V}$ | `None` or finite float; requires `dc_bias_current == 0.0` | DC port bias voltage $V_{\mathrm{bias}}$ oriented RL minus FL | FEM CPU/GPU FP64 (`TimeEvolution` & sweeps, M2.2d/M2.2e); FDM M1.2 CPU/GPU (`Relaxation` & FP32 fail closed) | `external_circuit.dc_bias_voltage` |
| `ExternalCircuit.rf_power_dbm` | `Optional[float]` | `None` | $1$ | `None` (RF off) or finite float in `[-120.0, 30.0]`; converted to $P_{\mathrm{inc}}$ in $\mathrm{W}$ | Incident RF power $P_{\mathrm{dBm}}$ referenced to $1\;\mathrm{mW}$ | FEM CPU/GPU FP64 (`TimeEvolution` & sweeps, M2.2d/M2.2e); FDM M1.2 CPU/GPU (`Relaxation` & FP32 fail closed) | `external_circuit.rf_power_dbm` |
| `ExternalCircuit.rf_frequency_hz` | `float` | `0.0` | $\mathrm{Hz}$ | Finite and `>= 0`; must be `> 0` whenever `rf_power_dbm is not None` | RF generator carrier frequency $f_{\mathrm{rf}}$ | FEM CPU/GPU FP64 (`TimeEvolution` & sweeps, M2.2d/M2.2e); FDM M1.2 CPU/GPU (`Relaxation` & FP32 fail closed) | `external_circuit.rf_frequency_hz` |
| `ExternalCircuit.field_line_drive` | `Optional[SolvedAntennaDrive]` | `None` | $1$ | Required when `topology == "series_rectenna"`; forbidden when `topology == "four_terminal"` | Reference to precomputed `0950` unit-current field-line basis $\mathbf{h}_{\mathrm{FL}}(\mathbf{r})$ | FEM CPU/GPU & FDM CPU/GPU FP64 for `AnalyticStrip`; `SolvedAntennaDrive` (`0950`) fail-closed | `external_circuit.field_line_drive` |

### 5.2 Canonical Stage-First Authoring Example (Series Rectenna Spin-Diode — `SolvedAntennaDrive` Pending M3)

The example below follows Fullmag's canonical `fm.study(...)` stage-first grammar (`tests/standard_problems/mumag/sp4/fem/scenarios/relax_projected_gradient_bb.py`). **Support state:** `implemented_partial` (`ExternalCircuit` stage-coupled DAE and `AnalyticStrip` field-line superposition execute on M1.2 FDM CPU/GPU and M2.2d/M2.2e FEM CPU/GPU FP64; the `0950` `SolvedAntennaDrive` basis shown in `fl_basis.as_drive()` below remains fail-closed pending M3, and syntax is verified via `ast.parse`).

```python
# %%
import fullmag as fm

study = fm.study("inl_vpw34_series_rectenna_circuit_demo")
study.engine("fem")
study.device("auto", precision="double")
study.mode("strict")

# %%
# Geometry: 600 nm diameter circular MTJ pillar + 600 nm elevated field-line antenna
study.universe(
    mode="manual",
    size=(6000e-9, 6000e-9, 2400e-9),
    center=(0.0, 0.0, 300e-9),
    padding=(0.0, 0.0, 0.0),
)

pillar_fl = study.geometry(
    fm.Cylinder(radius=300e-9, height=80e-9, name="free_layer_cofesib"),
    name="free_layer_cofesib",
)
pillar_fl.Ms = 5.5e5
pillar_fl.Aex = 1.0e-11
pillar_fl.alpha = 0.008
pillar_fl.m = fm.init.texture.vortex(
    circulation=1,
    core_polarity=1,
    core_radius=12e-9,
    plane="xy",
)

# %%
# Stage 1: Precompute unit-current 3D field-line transfer basis h_FL(r) at z = +600 nm (0950)
field_line = fm.MicrostripAntenna(
    width=5.0e-6,
    thickness=300e-9,
    length=6.0e-6,
    elevation=600e-9,
    name="integrated_field_line",
)
fl_basis = study.stages.add_antenna_field_solve(
    id="solve_field_line_basis",
    definition=field_line,
)

# %%
# Register series rectenna ExternalCircuit coupling MTJ pillar + 600 nm field line
circuit = fm.ExternalCircuit(
    topology="series_rectenna",
    z0=50.0,
    r_series=22.0,
    r_shunt=1.2e3,
    c_pad=35.0e-15,
    l_field_line=0.45e-9,
    bias_tee_c=None,
    bias_tee_l=None,
    r_load=None,
    dc_bias_current=0.0,
    dc_bias_voltage=None,
    rf_power_dbm=-20.0,
    rf_frequency_hz=470.0e6,
    field_line_drive=fl_basis.as_drive(),
)
study.add(circuit)
study.solver(integrator="rk45", max_err=1.0e-6)

# %%
# Stage 2: Relax equilibrium without active circuit, then Stage 3: RF rectenna time-domain run
study.stages.add_relax(
    stage_id="relax_vortex_zero_bias",
    algorithm="projected_gradient_bb",
    max_steps=50_000,
    tolT=1.0e-7,
)
study.stages.add_run(
    until=40.0e-9,
    stage_id="rectenna_rf_drive_470mhz",
).autosave(
    fm.StageAutosave(
        table=fm.TableAutosave(
            every_steps=10,
            quantities=[
                "t",
                "mx",
                "my",
                "mz",
                "mtj_resistance",
                "mtj_voltage",
                "mtj_current",
                "spin_diode_rectified_voltage",
            ],
        ),
        fields=[],
    )
)
```

(problem-ir)=
## 6. Canonical `ProblemIR` Representation and Normalization

The Python authoring object `ExternalCircuit` lowers to a versioned additive `ProblemIR` block (`schema_version = "mtj_external_circuit.v1"`), keeping `requested` operator intent distinct from `resolved` backend realization:

```json
{
  "external_circuit": {
    "schema_version": "mtj_external_circuit.v1",
    "formula_version": "mtj_circuit_lumped_dae.fullmag.v1",
    "topology": "series_rectenna",
    "z0": 50.0,
    "r_series": 22.0,
    "r_shunt": 1200.0,
    "c_pad": 3.5e-14,
    "l_field_line": 4.5e-10,
    "bias_tee_mode": "ideal_quasi_steady",
    "bias_tee_c": null,
    "bias_tee_l": null,
    "r_load": null,
    "dc_bias_mode": "current",
    "dc_bias_current": 0.0,
    "dc_bias_voltage": null,
    "rf_power_dbm": -20.0,
    "rf_power_inc_w": 1.0e-5,
    "rf_frequency_hz": 4.7e8,
    "rf_phase_rad": 0.0,
    "field_line_drive": "solve_field_line_basis:unit_current_basis",
    "oersted_superposition_policy": "pillar_plus_field_line",
    "provenance": {
      "requested_coupling_boundary": "native_stage_dae",
      "resolved_coupling_boundary": "unsupported_planned_contract"
    }
  }
}
```

Normalization rules frozen in lowering:
1. `rf_power_dbm` is preserved verbatim for script round-trip AND normalized to `rf_power_inc_w = 10**((rf_power_dbm - 30.0) / 10.0)` so native backends consume pure SI watts exclusively.
2. When both `bias_tee_c` and `bias_tee_l` are `None`, `bias_tee_mode` normalizes to `"ideal_quasi_steady"`; when both are strictly positive finite values, it normalizes to `"finite_reactive_dae"`. Mixed `(None, float)` or `(float, None)` fails validation immediately.
3. `dc_bias_mode` normalizes to `"voltage"` when `dc_bias_voltage is not None` and `"current"` otherwise.

(round-trip-and-failure-semantics)=
## 7. Round-Trip, Provenance, and Failure Semantics

- **Requested intent vs resolved execution:** Every accepted run artifact records both the **requested intent** (`external_circuit` topology, finite vs ideal bias tee, requested engine/device `auto`/`cpu`/`gpu`, requested stage-coupled DAE) and the **resolved execution** (concrete native engine ID, linear/nonlinear Newton tolerance, bias-tee cycle convergence count, and resolved antenna basis transfer source). No silent fallback from GPU to CPU and no silent degradation from stage-coupled DAE to offline $\langle m_y J\rangle_t$ post-processing is permitted.
- **Validation errors (fail-closed at authoring and planning):**
  - Negative $R_s, C_p, L_{\mathrm{FL}}$ or non-positive $Z_0, R_p, R_{\mathrm{load}}, C_{\mathrm{tee}}, L_{\mathrm{tee}}$;
  - Simultaneously supplying `dc_bias_voltage is not None` and `dc_bias_current != 0.0`;
  - Supplying `rf_power_dbm is not None` with `rf_frequency_hz <= 0.0`;
  - Supplying `l_field_line > 0.0` outside `series_rectenna`;
  - Omitting `field_line_drive` in `series_rectenna`, or supplying `field_line_drive` in `four_terminal`;
  - Supplying only one of `(bias_tee_c, bias_tee_l)`.
- **Unsupported combinations (explicit planner rejections):**
  - Enabling an active `ExternalCircuit` during conservative minimization (`add_relax` / `add_minimize`) fails closed (`mtj_relaxation_nonconservative_stt_forbidden`);
  - Combining `ExternalCircuit` with a prescribed standalone `VoltageElectrode` or `EquipotentialCurrentTerminal` driving the same terminal pair fails closed (`mtj_circuit_duplicate_terminal_drive`);
  - Until Milestone 1 (FDM) and Milestone 2 (FEM) implementations land, all four lanes reject `ExternalCircuit` with typed `mtj_tunnel_barrier_unsupported_lane` while preserving round-trip Python $\leftrightarrow$ `ProblemIR` serialization.

(discrete-realization)=
## 8. Discrete Realization Across All Four Backend Lanes

Per locked Phase 2 Decision #3, the lumped circuit DAE lives as a **shared native C++/CUDA core module** (`backends/fdm/core/circuit_network.{hpp,cpp}` and `backends/fem/core/circuit_network.{hpp,cpp}`, or shared native header-only core under `native/`) invoked inside **every RK stage**—never as an outer Python/Rust loop.

### 8.1 FDM CPU (`backends/fdm/cpu/` + `crates/fullmag-engine/` Reference)
- **Status:** `implemented_partial` (Milestone 1.2 FP64 variable-$dz$ multilayer `TimeEvolution` and sweeps verified in development builds; `SolvedAntennaDrive` basis, conservative `Relaxation`, and FP32 fail closed).
- **Realization (M1.2):** Inside each FP64 RK stage on variable-$dz$ multilayer FDM (`0421` extension), the reference circuit/FVM transport bridge evaluates $G_{\mathrm{MTJ}}(\mathbf{m}^{(s)}, V_{\mathrm{junc}})$ and $\partial I_{\mathrm{MTJ}} / \partial V_{\mathrm{junc}}$, solves Eq. {eq}`eq-1030-stage-implicit-update` in FP64 with rollback across rejected RK45 substeps, evaluates open-boundary/pillar Oersted and analytical strip fields, and excludes Oersted/STT from conservative relaxation.

### 8.2 FDM GPU (`backends/fdm/gpu/cuda/`)
- **Status:** `implemented_partial` (Milestone 1.2 CUDA FP64 stage circuit DAE and cuFFT open-boundary Oersted verified on RTX 3080 in development builds with zero warm-step full-vector H2D/D2H transfers; `SolvedAntennaDrive` basis, conservative `Relaxation`, FP32, and formal managed release receipts remain unvalidated/fail-closed).
- **Realization (M1.2):** The $4\times 4$ implicit trapezoidal/BDF1 circuit update runs device-resident on CUDA consuming device-reduced barrier current $I_{\mathrm{MTJ}}$ and $\partial I_{\mathrm{MTJ}} / \partial V_{\mathrm{junc}}$ from `backends/fdm/gpu/cuda/transport/`. Pillar/field-line Oersted superposition stays device-resident at every RK substep, and forced GPU execution fails closed with zero CPU fallback.

### 8.3 FEM CPU (`backends/fem/cpu/mfem/`)
- **Status:** `implemented_partial` (M2.2d-1 FP64 `TimeEvolution` and M2.2d-2 persistent FEM CPU `Hysteresis`, `IvSweep`, `BiasCurrentSweep`, and `RfFrequencySweep` verified; `SolvedAntennaDrive` field-line basis and conservative `Relaxation` remain fail-closed).
- **Realization (M2.2d-1 & M2.2d-2):** Native C++ `MtjCircuitBridge` (`backends/fem/cpu/mfem/transport/mtj_circuit_bridge.cpp`, wrapping the shared implicit trapezoidal / BDF1 `circuit_network` solver) evaluates inside `TunnelBarrierRobinSession::evaluate_tunnel_transport_stage` inside every explicit RK stage (`fullmag_fem_mtj_configure_circuit_v1`), with atomic pre-step rollback across rejected RK45 steps and committed `commit_accepted_step` state updates. Exact broken-$H^1$ tangent conductance $G_{\mathrm{tan}}(V_{\mathrm{junc}})$ is computed from converged coupled $I(V)$ + $I(V+\delta V)$ Newton/linear evaluations around the stage operating point, driving `FourTerminal`, `TwoTerminalWithFieldLine`, and `SeriesRectenna` topologies (plus RF lock-in demodulation, dielectric breakdown guard, and `mtj/electrical_final.v1.json`). Multi-source dynamic Oersted superposition adds the 3D Biot–Savart pillar field with closed semi-infinite $\pm\hat{\mathbf{z}}$ leads (`compute_pillar_oersted`) and the analytical elevated strip basis (`AnalyticStrip`, Eq. {eq}`eq-1030-field-line-strip`) directly into the non-variational effective field (`add_tunnel_transport_oersted_field`), while excluding it from conservative `E_ext`/`E_total`. In M2.2d-2, persistent FEM CPU sweep/hysteresis orchestration reuses the coupled session across sweep points via `reconfigure_circuit_for_sweep` (preserving cached `AnalyticStrip` field-line bases) across `IvSweep`, `BiasCurrentSweep`, `RfFrequencySweep`, and electrical `Hysteresis` (including implicit 4T zero-bias probing and DC-biased `LlgOverdamped` settle), alongside `matched_facet_pair` physical-gap Oersted closure and tie-reduced split-interface airbox demag. Integration with `0950` `SolvedAntennaDrive` and conservative `Relaxation` remains fail-closed.

### 8.4 FEM GPU (`backends/fem/gpu/cuda/`)
- **Status:** `implemented_partial` (Milestone 2.2e native CUDA FP64 circuit DAE, broken-$H^1$ transport, and GPU Oersted superposition verified in development parity tests on RTX 3080; `SolvedAntennaDrive`, conservative `Relaxation`, FP32, and formal managed release receipts remain fail-closed/unvalidated).
- **Realization (M2.2e):** Native CUDA `MtjCircuitGpuBridge` (`backends/fem/gpu/cuda/transport/mtj_circuit_gpu_bridge.hpp`) and `tunnel_barrier_robin_gpu.hpp` (`gpu_tunnel_transport_configure_circuit`, `gpu_tunnel_transport_evaluate_stage`, `gpu_tunnel_transport_query_electrical_observables`) evaluate the implicit trapezoidal/BDF1 circuit DAE, broken-$H^1$ Robin transport, and dynamic pillar + `AnalyticStrip` Oersted superposition device-resident inside every CUDA RK stage with pre-step rollback across rejected RK45 steps. Forced GPU fails closed whenever CUDA kernels are unavailable, with zero silent CPU fallback.

(implementation-mapping)=
## 9. Implementation Mapping and Support Matrix

| Solver | Device | Current Status | Evidence-Based Reason & Target Milestone |
|---|---|---|---|
| **FDM** | **CPU** | `implemented_partial` | Milestone 1.2 reference FP64 variable-$dz$ multilayer `ExternalCircuit` DAE (`FourTerminal`, `TwoTerminalWithFieldLine`, `SeriesRectenna`), FVM tunnel transport, and Oersted superposition verified against FDM GPU; `SolvedAntennaDrive` basis, conservative `Relaxation`, and FP32 fail closed. |
| **FDM** | **GPU** | `implemented_partial` | Milestone 1.2 device-resident CUDA FP64 stage-coupled `ExternalCircuit` DAE, cuFFT open-boundary Oersted, and analytical strip superposition verified in development builds on RTX 3080 with zero warm-step full-vector H2D/D2H transfers; `SolvedAntennaDrive`, `Relaxation`, FP32, and managed release qualification receipts remain pending/fail-closed. |
| **FEM** | **CPU** | `implemented_partial` | M2.2d-1 FEM CPU FP64 `TimeEvolution` stage-coupled `ExternalCircuit` DAE (`FourTerminal`, `TwoTerminalWithFieldLine`, `SeriesRectenna`), broken-$H^1$ tangent conductance $G_{\mathrm{tan}}$, dynamic 3D pillar + `AnalyticStrip` Oersted superposition, RF lock-in observables, and `mtj/electrical_final.v1.json`, plus M2.2d-2 persistent FEM CPU sweep/hysteresis circuit reconfiguration (`reconfigure_circuit_for_sweep`, implicit 4T probe `Hysteresis`, `IvSweep`, `BiasCurrentSweep`, `RfFrequencySweep`), `matched_facet_pair` Oersted gap closure, and tie-reduced split-interface demag are implemented and verified against FDM M1.2 CPU; `SolvedAntennaDrive` basis and conservative `Relaxation` remain fail-closed. |
| **FEM** | **GPU** | `implemented_partial` | Milestone 2.2e native CUDA FP64 `MtjCircuitGpuBridge`, `tunnel_barrier_robin_gpu.hpp` transport/stage kernels, and dynamic pillar + `AnalyticStrip` Oersted superposition match FEM CPU across 4T/2T+FL/`SeriesRectenna` topologies, tapered-cone B4 chirality/rectenna parity, and electrical sweeps on RTX 3080 with zero silent CPU fallback; `SolvedAntennaDrive`, conservative `Relaxation`, FP32, and managed release receipts remain pending/fail-closed. |

(validation)=
## 10. Validation Gates

Before any lane transitions from `unsupported` / `planned_contract` to `reference_executable` or `production_executable`, it must pass seven mandatory gates:
1. **Analytical RLC / Bias-Tee Transfer Function Accuracy Gate:** For a static linear resistor $R_{\mathrm{MTJ}} = R_0 \in \{50, 300, 1500\}\;\Omega$ with nonzero $(R_s, R_p, C_p, L_{\mathrm{FL}})$ driven at $f_{\mathrm{rf}} \in [0.1, 10]\;\mathrm{GHz}$, compare the time-domain DAE steady-state complex phasors against Eqs. {eq}`eq-1030-small-signal-impedance`–{eq}`eq-1030-shunt-divider`, including the transfer function's generally nonzero physical phase. At each carrier frequency, refine the time step, reporting both $\Delta t / \tau_{RC}$ and $\omega\Delta t$, until the computed complex phasor converges to the analytical transfer function with relative error $< 10^{-4}$. Points with unresolved RF phase may count toward stability coverage, not phasor accuracy.
2. **Passive RC/RLC Stability Gate:** For nonzero initial states of passive stable linear RC/RLC circuits, sweep $\Delta t / \tau_{RC} \in [0.01, 100]$ and verify no growing response; exercise the BDF1 step after a discontinuous drive event separately. This checks the A-stability envelope, not transient decay or accuracy: trapezoidal integration is not L-stable, and A-stability does not ensure small RF phase error.
3. **Coupled Magnetic–Circuit Time-Step Convergence Gate:** Use a smooth periodic RF carrier with a differentiable turn-on envelope, evolving magnetization $\mathbf{m}$, and finite nonzero reactances, including $C_p$, $L_{\mathrm{FL}}$, $C_{\mathrm{tee}}$, and $L_{\mathrm{tee}}$. Hold the circuit and magnetic parameters, initial state, drive, and comparison interval fixed while refining magnetic $\Delta t$ and stage-local circuit increments $\delta t_s$ together. Compare $\mathbf{m}(t)$ and circuit state $\mathbf{y}(t)$ at common physical times using declared state norms, then compare lock-in quadratures $(V_{\mathrm{in\text{-}phase}}, V_{\mathrm{quad}})$ and rectified voltage $V_{\mathrm{rec}}$ over the same integer-cycle window. Use at least three successively refined temporal resolutions; report refinement differences and observed order where the sequence supports an estimate, without assuming nominal RK order or a fixed error threshold. At each resolution, report $\omega\Delta t$; tighten inner circuit, transport, and magnetic-solver tolerances (and adaptive-stepper error controls where used) until further tightening changes every reported quantity by less than the adjacent time-step refinement difference. Accuracy qualification requires a predeclared application-specific observable tolerance; if the sequence does not show convergence or solver error remains above time-discretization error, this gate is not passed.
4. **Ideal vs Finite Bias-Tee Equivalence Gate:** In the asymptotic limit $\omega L_{\mathrm{tee}} / R_{\mathrm{load}} \ge 10^3$ and $\omega Z_0 C_{\mathrm{tee}} \ge 10^3$, the ideal bias-tee quasi-steady solver Eq. {eq}`eq-1030-ideal-bias-tee` must agree with the long-time steady state of the full 4-state DAE Eq. {eq}`eq-1030-bias-tee-dae` to $< 10^{-5}$ relative error in both $V_{\mathrm{DC}}$ and $\tilde{I}_{\mathrm{MTJ}}$.
5. **4T vs 2T Kelvin Invariance Gate:** Adding $R_s = 30\;\Omega$ must shift $R_{\mathrm{2T}}$ by exactly $+30\;\Omega$ while leaving $V_{\mathrm{sense}} / I_{\mathrm{MTJ}}$ in `four_terminal` invariant to machine precision.
6. **Elevated Field-Line Biot–Savart Gate:** For $w = 5\;\mu\mathrm{m}, t_{\mathrm{FL}} = 300\;\mathrm{nm}, h = 750\;\mathrm{nm}$, `0950` `AntennaFieldSolve` + `1030` superposition must agree with Eq. {eq}`eq-1030-field-line-strip` ($0.102\;\mathrm{mT\,mA^{-1}}$) within $< 2\%$ (accounting for finite strip thickness $t_{\mathrm{FL}}$).
7. **Cross-Lane Parity & Checkpoint Resume Gate:** Restarting a mid-cycle RF rectenna run from a checkpoint must preserve $\mathbf{y} = [V_{\mathrm{junc}}, I_{\mathrm{tot}}, V_C, I_{\mathrm{dc}}]^T$ and RF phase to $< 10^{-11}$ relative difference, and CPU/GPU lanes must agree within FP64 tolerance ($< 10^{-10}$).

(limitations)=
## 11. Limitations

- **No full-wave electromagnetic radiation or transmission-line retardation:** Standing waves along external coplanar waveguide (CPW) feedlines beyond the probe tips and distributed pad transmission-line dispersion above $\sim 20\;\mathrm{GHz}$ are not modeled; users must supply de-embedded $(R_s, R_p, C_p)$ at the probe reference plane.
- **No dynamic electrothermal self-heating feedback loop in v1:** Instantaneous Joule power $P_J(t)$ is exported (`1040`), but temperature-dependent $R_s(T)$ and $R_p(T)$ thermal-network coupling is deferred beyond `mtj_circuit_lumped_dae.fullmag.v1`.
- **Single-tone RF excitation in ideal bias-tee mode:** Multi-tone intermodulation with arbitrarily low beat frequencies requires finite `(bias_tee_c, bias_tee_l)` rather than single-period averaging.

(scientific-bibliography)=
## 12. Scientific Bibliography

1. A. A. Tulapurkar, Y. Suzuki, A. Fukushima, H. Kubota, H. Maehara, K. Tsunekawa, D. D. Djayaprawira, N. Watanabe, and S. Yuasa, *"Spin-torque diode effect in magnetic tunnel junctions"*, *Nature* **438**, 339–342 (2005). DOI: [`10.1038/nature04207`](https://doi.org/10.1038/nature04207)
2. S. Miwa, S. Ishibashi, H. Tomita, T. Nozaki, E. Tamura, K. Ando, N. Mizuochi, T. Saruya, H. Kubota, K. Yakushiji, T. Taniguchi, H. Imamura, A. Fukushima, S. Yuasa, and Y. Suzuki, *"Highly sensitive nanoscale spin-torque diode"*, *Nature Materials* **13**, 50–56 (2014). DOI: [`10.1038/nmat3778`](https://doi.org/10.1038/nmat3778)
3. B. Fang, M. Carpentieri, X. Hao, H. Jiang, J. A. Katine, I. N. Krivorotov, B. Ocker, J. Langer, K. L. Wang, B. Zhang, B. Azzerboni, P. K. Amiri, G. Finocchio, and Z. Zeng, *"Giant spin-torque diode sensitivity in the absence of bias magnetic field"*, *Nature Communications* **7**, 11259 (2016). DOI: [`10.1038/ncomms11259`](https://doi.org/10.1038/ncomms11259)
4. A. S. Jenkins, R. Lebrun, E. Grimaldi, S. Tsunegi, P. Bortolotti, H. Kubota, K. Yakushiji, A. Fukushima, G. de Loubens, O. Klein, S. Yuasa, and V. Cros, *"Spin-torque resonant expulsion of the vortex core for an efficient radiofrequency detection scheme"*, *Nature Nanotechnology* **11**, 360–364 (2016). DOI: [`10.1038/nnano.2015.295`](https://doi.org/10.1038/nnano.2015.295)
5. D. Marković, N. Leroux, A. Mizrahi, J. Trastoy, V. Cros, P. Bortolotti, L. Martins, A. Jenkins, R. Ferreira, and J. Grollier, *"Detection of the Microwave Emission from a Spin-Torque Oscillator by a Spin Diode"*, *Phys. Rev. Applied* **13**, 044050 (2020). DOI: [`10.1103/PhysRevApplied.13.044050`](https://doi.org/10.1103/PhysRevApplied.13.044050)
6. K. Y. Camsari, S. Ganguly, and S. Datta, *"Modular Approach to Spintronics"*, *Sci. Rep.* **5**, 10571 (2015). DOI: [`10.1038/srep10571`](https://doi.org/10.1038/srep10571)
7. Y. Zhang, W. Zhao, Y. Lakys, J.-O. Klein, D. Ravelosona, and C. Chappert, *"Compact Modeling of Perpendicular-Anisotropy CoFeB/MgO Magnetic Tunnel Junctions"*, *IEEE Trans. Electron Devices* **59**(3), 819–826 (2012). DOI: [`10.1109/TED.2011.2178416`](https://doi.org/10.1109/TED.2011.2178416)
8. L. Martins, A. S. Jenkins, L. S. E. Alvarez, J. Borme, T. Böhnert, J. Ventura, P. P. Freitas, and R. Ferreira, *"Non-volatile artificial synapse based on a vortex nano-oscillator"*, *Sci. Rep.* **11**, 16094 (2021). DOI: [`10.1038/s41598-021-95569-4`](https://doi.org/10.1038/s41598-021-95569-4)

(source-code-index)=
## 13. Source-Code and Contract Anchor Index

| Source ID | Repository Path | Symbol / Anchor | Responsibility | Lane | Evidence Status |
|---|---|---|---|---|---|
| `src-solved-antenna-drive` | `packages/fullmag-py/src/fullmag/model/antenna.py` | `class SolvedAntennaDrive` | Separable unit-current antenna field drive reference (`0950`) | FEM CPU (planned 4-lane) | `source_implemented` |
| `src-antenna-stage` | `packages/fullmag-py/src/fullmag/model/antenna.py` | `class AntennaFieldSolveStage` | Precompute 3D unit-current conductor field basis $\mathbf{h}_{\mathrm{FL}}(\mathbf{r})$ | FEM CPU | `source_implemented` |
| `src-microstrip-antenna` | `packages/fullmag-py/src/fullmag/model/antenna.py` | `class MicrostripAntenna` | Planar strip conductor geometry for elevated field line | FEM CPU | `source_implemented` |
| `src-equipotential-terminal` | `packages/fullmag-py/src/fullmag/model/current_transport.py` | `class EquipotentialCurrentTerminal` | Floating equipotential total-current boundary condition | FDM CPU (planned 4-lane) | `source_implemented` |
| `src-voltage-electrode` | `packages/fullmag-py/src/fullmag/model/current_transport.py` | `class VoltageElectrode` | Fixed-potential Dirichlet terminal boundary condition | FDM/FEM CPU | `source_implemented` |
| `src-oersted-cylinder` | `packages/fullmag-py/src/fullmag/model/energy.py` | `class OerstedCylinder` | Analytic uniform-cylinder Oersted reference baseline | All 4 lanes (single-grid) | `source_implemented` |
| `src-stage-oersted` | `crates/fullmag-runner/src/native_fem/stage_oersted.rs` | `StageOerstedProvider` | FEM stage-level Oersted orchestration hook | FEM CPU | `source_implemented` |
| `src-rt0-projection` | `backends/fem/cpu/mfem/transport/conservative_current_view.cpp` | `solve_weighted_rt0_projection` | Conservative divergence-free $H(\mathrm{div})$ current reconstruction for Oersted | FEM CPU | `source_implemented` |
| `fem-cpu-circuit-bridge` | `backends/fem/cpu/mfem/transport/mtj_circuit_bridge.cpp` | `MtjCircuitBridge::solve_stage` | FEM CPU implicit trapezoidal/BDF1 stage-coupled circuit DAE bridge | FEM CPU | `contract_test` |
| `fem-cpu-configure-circuit-api` | `backends/fem/cpu/mfem/transport/tunnel_barrier_robin_c_api.cpp` | `fullmag_fem_mtj_configure_circuit_v1` | C ABI entrypoint configuring FEM CPU `ExternalCircuit` DAE and dynamic Oersted superposition | FEM CPU | `contract_test` |
| `fem-cpu-query-electrical-api` | `backends/fem/cpu/mfem/transport/tunnel_barrier_robin_c_api.cpp` | `fullmag_fem_mtj_query_electrical_observables_v1` | C ABI query for FEM CPU circuit stage state, electrical scalars, and spin-diode lock-in | FEM CPU | `contract_test` |
| `fem-cpu-pillar-oersted` | `backends/fem/cpu/mfem/transport/tunnel_barrier_robin.cpp` | `compute_pillar_oersted` | 3D Biot-Savart pillar Oersted evaluation with optional semi-infinite $\pm\hat{\mathbf{z}}$ lead closure | FEM CPU | `contract_test` |
| `fem-sys-circuit-config` | `crates/fullmag-fem-sys/src/mtj_transport.rs` | `fullmag_fem_mtj_circuit_config_v1` | C ABI FFI layout for FEM MTJ external circuit and Oersted configuration | FEM CPU (Rust FFI) | `contract_test` |
| `runner-fem-circuit-config` | `crates/fullmag-runner/src/native_fem/mtj_transport.rs` | `configure_from_plan` | FEM runner lowering for `ExternalCircuit`, `AnalyticStrip` field line, and dynamic Oersted | FEM CPU | `contract_test` |
| `test-fem-m22d1-parity` | `crates/fullmag-runner/tests/mtj_m2_2d_fem_circuit_oersted.rs` | `fem_m22d1_external_circuit_topologies_match_fdm_m12_cpu_parity` | FEM CPU vs FDM M1.2 CPU parity gate across 4T, 2T+FL, and `SeriesRectenna` topologies | FEM CPU | `contract_test` |
| `runner-fem-sweep-reconfigure` | `crates/fullmag-runner/src/native_fem/mtj_transport.rs` | `reconfigure_circuit_for_sweep` | M2.2d-2 in-place FEM CPU circuit reconfiguration across sweep and hysteresis points preserving `AnalyticStrip` basis | FEM CPU | `contract_test` |
| `test-fem-m22d2-rf-sweep` | `crates/fullmag-runner/tests/mtj_m2_2d2_fem_demag_sweeps.rs` | `fem_m22d2_rf_frequency_sweep_series_rectenna_snapshots_and_fdm_parity` | M2.2d-2 FEM CPU vs FDM M1.2 `SeriesRectenna` `RfFrequencySweep`, lock-in, and Zarr snapshot parity gate | FEM CPU | `contract_test` |
| `fem-gpu-circuit-bridge` | `backends/fem/gpu/cuda/transport/mtj_circuit_gpu_bridge.hpp` | `class MtjCircuitGpuBridge` | M2.2e native CUDA FP64 stage-coupled `ExternalCircuit` DAE bridge | FEM GPU | `contract_test` |
| `fem-gpu-gtan-kernel` | `backends/fem/gpu/cuda/transport/tunnel_barrier_robin_gpu.cu` | `facet_gtan_assemble_kernel` | CUDA broken-$H^1$ tangent conductance $G_{\mathrm{tan}}$ assembly kernel for nonlinear circuit stage coupling | FEM GPU | `contract_test` |
| `fem-gpu-oersted-kernel` | `backends/fem/gpu/cuda/transport/tunnel_barrier_robin_gpu.cu` | `oersted_biot_savart_nodes_kernel` | CUDA 3D Biot–Savart pillar, gap-closure, and semi-infinite lead Oersted field kernel | FEM GPU | `contract_test` |
| `test-fem-m22e-topologies` | `crates/fullmag-runner/tests/mtj_m2_2e_fem_gpu_parity.rs` | `fem_gpu_external_circuit_and_oersted_topologies_parity` | M2.2e RTX 3080 vs FEM CPU parity gate across 4T, 2T+FL, `SeriesRectenna`, and dynamic Oersted | FEM GPU | `contract_test` |
| `test-fem-m22e-cone-b4` | `crates/fullmag-runner/tests/mtj_m2_2e_fem_gpu_parity.rs` | `fem_gpu_tapered_cone_vortex_b4_chirality_and_rectenna_parity` | M2.2e tapered conical frustum B4 `C = +1/-1` chirality and `SeriesRectenna` CPU vs GPU parity gate | FEM GPU | `contract_test` |
| `plan-rf-matching` | `docs/physics/1030-mtj-lumped-external-circuit-bias-tee-and-rectenna-coupling.md` | `DOC-ANCHOR:contract-1030-rf-matching` | Normative $Z_0$ Thévenin RF source, $\Gamma(\omega)$, shunt divider, and 2T diameter scaling | All 4 lanes | `planned_contract` |
| `plan-circuit-dae` | `docs/physics/1030-mtj-lumped-external-circuit-bias-tee-and-rectenna-coupling.md` | `DOC-ANCHOR:contract-1030-circuit-dae` | Normative lumped circuit and finite/ideal bias-tee DAE contract | All 4 lanes | `planned_contract` |
| `plan-rectenna-oersted` | `docs/physics/1030-mtj-lumped-external-circuit-bias-tee-and-rectenna-coupling.md` | `DOC-ANCHOR:contract-1030-rectenna-oersted` | Normative multi-source pillar Oersted plus elevated field-line superposition contract | All 4 lanes | `planned_contract` |
| `plan-circuit-stage-step` | `docs/physics/1030-mtj-lumped-external-circuit-bias-tee-and-rectenna-coupling.md` | `DOC-ANCHOR:contract-1030-stage-step` | Normative implicit trapezoidal stage-coupled RK circuit DAE update | All 4 lanes | `planned_contract` |
| `plan-coupled-convergence` | `docs/physics/1030-mtj-lumped-external-circuit-bias-tee-and-rectenna-coupling.md` | `DOC-ANCHOR:validation` | Normative coupled magnetic–circuit temporal convergence gate with common-time state and rectification comparisons and solver-tolerance controls | All 4 lanes | `planned_contract` |
