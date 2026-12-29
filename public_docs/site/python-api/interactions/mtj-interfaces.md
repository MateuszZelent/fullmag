---
title: MTJ Interfaces and External Circuits
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-12-09
reviewed_revision: ba7168104e292d17d91440e9896fcb6349f6f4d9
---

# MTJ interfaces and external circuits

(public-docs-python-api-interactions-mtj-interfaces)=
(python-api-interactions-mtj-interfaces-problem-statement)=
## Problem statement

The MTJ models describe a magnetic tunnel junction and its external circuit. `fm.ExchangeBiasInterface` sets pinning, `fm.InterfacialAnisotropy` sets surface anisotropy and voltage dependence, `fm.TunnelBarrierInterface` defines tunnelling and torque, and `fm.ExternalCircuit` connects the junction to a network. Select surfaces with `fm.SurfaceSelector` and register the records with `study.add(...)`.

Every constructor validates physical bounds, unit directions, mutually exclusive conductance or bias specifications, and topology constraints in Python before emitting versioned `ProblemIR` JSON (`mtj_exchange_bias.v1`, `mtj_interfacial_anisotropy.v1`, `mtj_tunnel_barrier.v1`, and `mtj_external_circuit.v1`).

(python-api-interactions-mtj-interfaces-governing-equations)=
## Governing equations

The pinned layer direction sets both the unidirectional and uniaxial exchange-bias terms. For the barrier voltage $V_b=\phi_{\mathrm{ref}}-\phi_{\mathrm{free}}$, positive $\xi_{\mathrm{VCMA}}$ increases perpendicular anisotropy. At fixed voltage the surface energy follows this convention. When the voltage depends on magnetization, the solver treats the field as nonconservative.

```{math}
:label: eq-mtj-exchange-bias
w_{\mathrm{eb}} = -J_{\mathrm{eb}}(\mathbf m\cdot\hat{\mathbf u})
                   -K_{\mathrm{rot}}(\mathbf m\cdot\hat{\mathbf u})^2 .
```

For a positive barrier drop $V_b=\phi_{\mathrm{ref}}-\phi_{\mathrm{free}}$, positive $\xi_{\mathrm{VCMA}}$ increases the perpendicular anisotropy coefficient. The following surface energy applies at a prescribed voltage. For magnetization-dependent voltage, the solver treats the resulting field as nonconservative.

```{math}
:label: eq-mtj-ipma-vcma
w_{\mathrm{PMA}} = -\left(K_s+\xi_{\mathrm{VCMA}}\frac{V_b}{t_{\mathrm{ox}}}\right)
                        (\mathbf m\cdot\hat{\mathbf n})^2 .
```

The Brinkman–Dynes–Rowell coefficients describe how chord conductance changes with voltage. The angle between the free and reference magnetizations obeys $\cos\theta=\mathbf m_{\mathrm{free}}\cdot\mathbf m_{\mathrm{ref}}$. For resistance–area input, $g_{\mathrm P,0}=1/(R A_{\mathrm P})$ and $g_{\mathrm{AP},0}=g_{\mathrm P,0}/(1+\mathrm{TMR}_0)$. These are the zero-bias conductances per area in the parallel and antiparallel states. The normal current density $J_n=gV_b$ follows from the local conductance per area $g$ and barrier drop $V_b$.

```{math}
:label: eq-mtj-bdr-conductance
\begin{aligned}
g_s(V_b)&=g_{s,0}(1+c_{1,s}V_b+c_{2,s}V_b^2),\quad s\in\{\mathrm P,\mathrm{AP}\},\\
g(\theta,V_b)&=g_{\mathrm{AP}}(V_b)
 + [g_{\mathrm P}(V_b)-g_{\mathrm{AP}}(V_b)]\,\frac{1+\cos\theta}{2}\,q(V_b),\\
q(V_b)&=\begin{cases}
1, & \text{without half-bias roll-off},\\
[1+(V_b/V_{1/2})^2]^{-1}, & \text{with half-bias roll-off}.
\end{cases}
\end{aligned}
```

At the junction terminals, charge conservation splits the branch current between the MTJ, the pad capacitance and the optional shunt. The circuit also solves for the external bias-tee and source variables using the selected topology. The terminal voltage $V_{\mathrm j}$ can differ from the local barrier drop $V_b$ when the electrodes have finite conductivity.

```{math}
:label: eq-mtj-external-circuit
I_{\mathrm{tot}} = I_{\mathrm{MTJ}} + G_{\mathrm{sh}} V_{\mathrm j}
 + C_{\mathrm{pad}} \frac{dV_{\mathrm j}}{dt}.
```

(python-api-interactions-mtj-interfaces-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---|
| $J_{\mathrm{eb}}$ | Unidirectional exchange-bias areal coupling constant | $\mathrm{J/m^2}$ |
| $K_{\mathrm{rot}}$ | Uniaxial areal energy coefficient along the fixed pinning direction | $\mathrm{J/m^2}$ |
| $K_s$ | Interfacial perpendicular magnetic anisotropy energy density | $\mathrm{J/m^2}$ |
| $\xi_{\mathrm{VCMA}}$ | Linear voltage-controlled magnetic anisotropy coefficient | $\mathrm{J\,V^{-1}\,m^{-1}}$ |
| $R A_{\mathrm{P}}$ | Parallel-state tunnel barrier resistance-area product | $\Omega\,\mathrm{m}^2$ |
| $\mathrm{TMR}_0$ | Zero-bias tunnel magnetoresistance ratio | $1$ |
| $V_{1/2}$ | Half-maximum TMR bias roll-off voltage | $\mathrm{V}$ |
| $V_b$ | Instantaneous local bias voltage across the tunnel barrier | $\mathrm{V}$ |
| $C_{\mathrm{pad}}$ | Parasitic bond-pad shunt capacitance | $\mathrm{F}$ |
| $w_{\mathrm{eb}}$ | Exchange-bias surface energy density | $\mathrm{J/m^2}$ |
| $w_{\mathrm{PMA}}$ | Anisotropy surface energy density at fixed voltage | $\mathrm{J/m^2}$ |
| $\mathbf m$ | Unit magnetization on the selected face | $1$ |
| $\mathbf m_{\mathrm{free}}$ | Unit magnetization on the free side | $1$ |
| $\mathbf m_{\mathrm{ref}}$ | Unit magnetization on the reference side | $1$ |
| $\hat{\mathbf u}$ | Unit pinning direction | $1$ |
| $\hat{\mathbf n}$ | Unit easy axis for surface anisotropy | $1$ |
| $t_{\mathrm{ox}}$ | Electrical barrier thickness | $\mathrm m$ |
| $\phi_{\mathrm{ref}}$ | Reference-side local potential | $\mathrm V$ |
| $\phi_{\mathrm{free}}$ | Free-side local potential | $\mathrm V$ |
| $\theta$ | Angle between the two interface magnetizations | $\mathrm{rad}$ |
| $s$ | Parallel or antiparallel state index | $1$ |
| $g_{s,0}$ | Zero-bias areal conductance in state s | $\mathrm{S/m^2}$ |
| $g_s$ | Bias-dependent areal conductance in state s | $\mathrm{S/m^2}$ |
| $g$ | Local chord conductance per unit interface area | $\mathrm{S/m^2}$ |
| $c_{1,s}$ | Linear chord-conductance coefficient | $\mathrm{V}^{-1}$ |
| $c_{2,s}$ | Quadratic chord-conductance coefficient | $\mathrm{V}^{-2}$ |
| $q$ | Magnetoconductance roll-off factor | $1$ |
| $J_n$ | Conventional current density from reference to free layer | $\mathrm{A/m^2}$ |
| $I_{\mathrm{tot}}$ | Total current into the junction branches | $\mathrm A$ |
| $I_{\mathrm{MTJ}}$ | Current through the MTJ | $\mathrm A$ |
| $G_{\mathrm{sh}}$ | Reciprocal shunt resistance, zero for an open shunt | $\mathrm S$ |
| $V_{\mathrm j}$ | Voltage at the junction terminals | $\mathrm V$ |
| $t$ | Time | $\mathrm s$ |

(python-api-interactions-mtj-interfaces-assumptions-and-validity)=
## Assumptions and validity

- `ExchangeBiasInterface`: `J_eb >= 0.0` and `K_rot >= 0.0`; `direction` must have finite Euclidean norm `> 1e-12` and is normalized to a unit vector; `af_model` must be one of `"static_unidirectional"`, `"mauri_domain_wall"`, or `"granular_thermal_af"`.
- `InterfacialAnisotropy`: `K_s` and `vcma_xi` must be finite; `normal` must have norm `> 1e-12`; whenever `vcma_xi != 0.0`, positive `barrier_thickness` is mandatory in Python, and dynamic coupled IR also requires a non-empty `tunnel_barrier_id` unless driven by a prescribed-voltage stage.
- `TunnelBarrierInterface`: specify **either** `(ra_p, tmr_0)` **or** `(g_p, g_ap)` cleanly—providing neither or mixing both raises `ValueError("mtj_tunnel_conductance_conflict: ...")`; when `g_p` and `g_ap` are supplied directly, `0 < g_ap <= g_p`; `"volumetric_effective_sigma"` requires positive `barrier_thickness_m`.
- `ExternalCircuit`: `topology` must be `"four_terminal"`, `"two_terminal_with_field_line"`, or `"series_rectenna"`; `bias_tee_c` and `bias_tee_l` must both be provided or both be `None`; `dc_bias_voltage` is mutually exclusive with non-zero `dc_bias_current`; `rf_power_dbm` in `[-120.0, 30.0]` requires `rf_frequency_hz > 0.0`; `l_field_line` is forbidden unless `topology == "series_rectenna"`; `field_line_drive` is forbidden for `"four_terminal"` and required without an independent `TimeEnvelope` for `"series_rectenna"`.

(python-api-interactions-mtj-interfaces-python-api)=
## Python API

### `ExchangeBiasInterface` parameters

| Python name | Type | Default | SI unit | Validation | Meaning | FEM/FDM CPU/GPU support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `ExchangeBiasInterface.target` | `object` | `required` | $1$ | geometry/magnet handle with `object_id`/`_name`/`name`, or non-empty string | pinned magnetic body | FEM/FDM CPU/GPU: IR; planner resolves pinned surface | `surface_selector` |
| `ExchangeBiasInterface.J_eb` | `float` | `required` | $\mathrm{J/m^2}$ | finite float `>= 0.0` | unidirectional exchange-bias areal coupling constant | FEM/FDM CPU/GPU: IR & Robin/interface term | `J_eb` |
| `ExchangeBiasInterface.direction` | `Sequence[float]` | `required` | $1$ | 3 finite components with norm `> 1e-12`; normalized to unit vector | pinned unidirectional exchange-bias axis | FEM/FDM CPU/GPU: IR & normalized unit vector | `direction` |
| `ExchangeBiasInterface.K_rot` | `float` | `0.0` | $\mathrm{J/m^2}$ | finite float `>= 0.0` | uniaxial areal energy coefficient along the pinning direction | FP64 static uniaxial pinning on FDM/FEM CPU/GPU | `K_rot` |
| `ExchangeBiasInterface.surface_selector` | `SurfaceSelector \| str` | `"bottom"` | $1$ | `SurfaceSelector`, box face, `axial_cap:<top\|bottom>`, or `marker:<name>` | pinned interface face selector | FEM/FDM CPU/GPU: resolves surface facet/cell set | `surface_selector` |
| `ExchangeBiasInterface.af_model` | `str` | `"static_unidirectional"` | $1$ | `"static_unidirectional"`, `"mauri_domain_wall"`, or `"granular_thermal_af"` | antiferromagnetic pinning constitutive model | FEM/FDM CPU/GPU: IR; dynamic AF requires rotatable model | `af_model` |
| `ExchangeBiasInterface.af_thickness_m` | `float \| None` | `None` | $\mathrm{m}$ | finite float `> 0.0` when provided | antiferromagnetic pinning layer thickness | FEM/FDM CPU/GPU: IR & Mauri/thermal AF models | `af_thickness_m` |
| `ExchangeBiasInterface.af_anisotropy_Jpm3` | `float \| None` | `None` | $\mathrm{J/m^3}$ | finite float `>= 0.0` when provided | antiferromagnetic uniaxial anisotropy constant | FEM/FDM CPU/GPU: IR & rotatable AF models | `af_anisotropy_Jpm3` |
| `ExchangeBiasInterface.af_grain_size_m` | `float \| None` | `None` | $\mathrm{m}$ | finite float `> 0.0` when provided | antiferromagnetic grain diameter for thermal AF | FEM/FDM CPU/GPU: IR & `granular_thermal_af` | `af_grain_size_m` |
| `ExchangeBiasInterface.af_seed` | `int \| None` | `None` | $1$ | non-negative integer (`int` and not `bool`) when provided | deterministic PRNG seed for granular AF grains | FEM/FDM CPU/GPU: IR & `granular_thermal_af` | `af_seed` |
| `ExchangeBiasInterface.id` | `str \| None` | `None` | $1$ | non-empty string when provided; defaults to `eb:<target_id>` | stable exchange-bias module identifier | FEM/FDM CPU/GPU: IR & scene resource ID | `id` |
| `ExchangeBiasInterface.enabled` | `bool` | `True` | $1$ | boolean (`bool`) | interface activation flag | FEM/FDM CPU/GPU: IR & runtime enable switch | `enabled` |

### `InterfacialAnisotropy` parameters

| Python name | Type | Default | SI unit | Validation | Meaning | FEM/FDM CPU/GPU support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `InterfacialAnisotropy.target` | `object` | `required` | $1$ | geometry/magnet handle with `object_id`/`_name`/`name`, or non-empty string | magnetic body owning the interface | FEM/FDM CPU/GPU: IR; planner resolves surface | `surface_selector` |
| `InterfacialAnisotropy.K_s` | `float` | `required` | $\mathrm{J/m^2}$ | finite float (positive prefers out-of-plane `normal`) | interfacial perpendicular magnetic anisotropy energy density | FEM/FDM CPU/GPU: IR & interfacial surface anisotropy | `K_s` |
| `InterfacialAnisotropy.normal` | `Sequence[float]` | `(0.0, 0.0, 1.0)` | $1$ | 3 finite components with norm `> 1e-12`; normalized to unit vector | interface easy-axis normal vector | FEM/FDM CPU/GPU: IR & unit vector normalization | `normal` |
| `InterfacialAnisotropy.surface_selector` | `SurfaceSelector \| str` | `"bottom"` | $1$ | `SurfaceSelector`, box face, `axial_cap:<top\|bottom>`, or `marker:<name>` | interface surface selector on `target` | FEM/FDM CPU/GPU: resolves interface facets/cells | `surface_selector` |
| `InterfacialAnisotropy.vcma_xi` | `float` | `0.0` | $\mathrm{J\,V^{-1}\,m^{-1}}$ | finite float; non-zero requires positive `barrier_thickness` | linear VCMA coefficient modulating surface anisotropy under electric field | FEM/FDM CPU/GPU: IR & bias-coupled VCMA torque | `vcma_xi` |
| `InterfacialAnisotropy.barrier_thickness` | `float \| None` | `None` | $\mathrm{m}$ | finite float `> 0.0`; required whenever `vcma_xi != 0.0` | dielectric barrier thickness $t_{\mathrm{ox}}$ entering $E = V_b / t_{\mathrm{ox}}$ | FEM/FDM CPU/GPU: IR & VCMA field conversion | `barrier_thickness` |
| `InterfacialAnisotropy.tunnel_barrier_id` | `str \| None` | `None` | $1$ | non-empty string when provided; required in dynamic barrier IR when `vcma_xi != 0.0` | coupled `TunnelBarrierInterface` ID supplying instantaneous $V_b$ | FEM/FDM CPU/GPU: binds barrier voltage unless prescribed voltage | `tunnel_barrier_id` |
| `InterfacialAnisotropy.id` | `str \| None` | `None` | $1$ | non-empty string when provided; defaults to `ipma:<target_id>` | stable interfacial anisotropy module identifier | FEM/FDM CPU/GPU: IR & scene resource ID | `id` |
| `InterfacialAnisotropy.enabled` | `bool` | `True` | $1$ | boolean (`bool`) | interfacial PMA/VCMA activation flag | FEM/FDM CPU/GPU: IR & runtime enable switch | `enabled` |

### `TunnelBarrierInterface` parameters

| Python name | Type | Default | SI unit | Validation | Meaning | FEM/FDM CPU/GPU support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `TunnelBarrierInterface.reference_side` | `object` | `required` | $1$ | geometry/magnet handle or non-empty object name | reference/polarizer magnetic layer adjacent to barrier | FEM/FDM CPU/GPU: resolves reference-side contact | `surface_selector` |
| `TunnelBarrierInterface.free_side` | `object` | `required` | $1$ | geometry/magnet handle or non-empty object name | free magnetic layer adjacent to barrier | FEM/FDM CPU/GPU: resolves free-side contact | `surface_selector` |
| `TunnelBarrierInterface.ra_p` | `float \| None` | `None` | $\Omega\,\mathrm{m}^2$ | finite `> 0.0`; must pair with `tmr_0` and is mutually exclusive with `(g_p, g_ap)` | parallel-state resistance-area product $RA_{\mathrm{P}} = 1/G_{\mathrm{P}}$ | FEM/FDM CPU/GPU: IR & conductance derivation | `ra_p` |
| `TunnelBarrierInterface.tmr_0` | `float \| None` | `None` | $1$ | finite `>= 0.0`; must pair with `ra_p` and is mutually exclusive with `(g_p, g_ap)` | zero-bias tunnel magnetoresistance ratio $(G_{\mathrm{P}}-G_{\mathrm{AP}})/G_{\mathrm{AP}}$ | FEM/FDM CPU/GPU: IR & conductance/TMR roll-off | `tmr_0` |
| `TunnelBarrierInterface.g_p` | `float \| None` | `None` | $\mathrm{S/m^2}$ | finite `> 0.0`; must pair with `g_ap` and is mutually exclusive with `(ra_p, tmr_0)` | parallel-state areal tunnel conductance $G_{\mathrm{P}}$ | FEM/FDM CPU/GPU: IR & transport conductance | `g_p` |
| `TunnelBarrierInterface.g_ap` | `float \| None` | `None` | $\mathrm{S/m^2}$ | finite `> 0.0` and `<= g_p`; pairs with `g_p` | antiparallel-state areal tunnel conductance $G_{\mathrm{AP}}$ | FEM/FDM CPU/GPU: IR & transport conductance | `g_ap` |
| `TunnelBarrierInterface.v_half` | `float \| None` | `None` | $\mathrm{V}$ | finite float `> 0.0` when provided | bias voltage at which effective TMR halves | FEM/FDM CPU/GPU: IR & bias-dependent TMR roll-off | `v_half` |
| `TunnelBarrierInterface.bdr_c1_p` | `float` | `0.0` | $\mathrm{V}^{-1}$ | finite float | linear BDR barrier-asymmetry conductance coefficient in P state | FEM/FDM CPU/GPU: IR & nonlinear I(V) curve | `bdr_c1_p` |
| `TunnelBarrierInterface.bdr_c2_p` | `float` | `0.0` | $\mathrm{V}^{-2}$ | finite float `>= 0.0` | quadratic BDR conductance nonlinearity in P state | FEM/FDM CPU/GPU: IR & nonlinear I(V) curve | `bdr_c2_p` |
| `TunnelBarrierInterface.bdr_c1_ap` | `float` | `0.0` | $\mathrm{V}^{-1}$ | finite float | linear BDR barrier-asymmetry conductance coefficient in AP state | FEM/FDM CPU/GPU: IR & nonlinear I(V) curve | `bdr_c1_ap` |
| `TunnelBarrierInterface.bdr_c2_ap` | `float` | `0.0` | $\mathrm{V}^{-2}$ | finite float `>= 0.0` | quadratic BDR conductance nonlinearity in AP state | FEM/FDM CPU/GPU: IR & nonlinear I(V) curve | `bdr_c2_ap` |
| `TunnelBarrierInterface.torkance_dl_a1` | `float` | `0.0` | $\mathrm{J\,m^{-2}\,V^{-1}}$ | finite float | linear-in-$V_b$ damping-like torkance coefficient (scaled to $\tau_{\mathrm{DL}}$) | FEM/FDM CPU/GPU: IR & voltage-driven STT | `torkance_dl_a1` |
| `TunnelBarrierInterface.torkance_dl_a2` | `float` | `0.0` | $\mathrm{J\,m^{-2}\,V^{-2}}$ | finite float | quadratic-in-$V_b$ damping-like torkance coefficient | FEM/FDM CPU/GPU: IR & voltage-driven STT | `torkance_dl_a2` |
| `TunnelBarrierInterface.torkance_fl_b0` | `float` | `0.0` | $\mathrm{J\,m^{-2}}$ | finite float | zero-bias equilibrium interlayer-coupling / field-like offset | FEM/FDM CPU/GPU: IR & field-like tunnel torque | `torkance_fl_b0` |
| `TunnelBarrierInterface.torkance_fl_b1` | `float` | `0.0` | $\mathrm{J\,m^{-2}\,V^{-1}}$ | finite float | linear-in-$V_b$ field-like torkance coefficient | FEM/FDM CPU/GPU: IR & field-like tunnel torque | `torkance_fl_b1` |
| `TunnelBarrierInterface.torkance_fl_b2` | `float` | `0.0` | $\mathrm{J\,m^{-2}\,V^{-2}}$ | finite float | quadratic-in-$V_b$ field-like torkance coefficient (spin-diode rectifier term) | FEM/FDM CPU/GPU: IR & field-like tunnel torque | `torkance_fl_b2` |
| `TunnelBarrierInterface.v_breakdown` | `float` | `1.5` | $\mathrm{V}$ | finite float `> 0.0` | dielectric barrier breakdown voltage threshold | FEM/FDM CPU/GPU: IR & stage breakdown guard | `v_breakdown` |
| `TunnelBarrierInterface.breakdown_policy` | `str` | `"abort_stage"` | $1$ | `"abort_stage"` or `"warn_and_record"` | runtime action when $\|V_b\| >= V_{\mathrm{breakdown}}$ | FEM/FDM CPU/GPU: fail-closed abort or diagnostic record | `breakdown_policy` |
| `TunnelBarrierInterface.refresh_mode` | `str` | `"per_rk_stage"` | $1$ | `"per_rk_stage"`, `"unit_bias_linear_scaling"`, or `"magnetization_threshold"` | electrostatic/transport operator refresh cadence during time stepping | FEM/FDM CPU/GPU: IR & transport coupling refresh | `refresh_mode` |
| `TunnelBarrierInterface.refresh_epsilon_m` | `float \| None` | `None` | $1$ | finite float `> 0.0` when provided | magnetization change threshold triggering barrier transport re-solve | FEM/FDM CPU/GPU: used when `refresh_mode="magnetization_threshold"` | `refresh_epsilon_m` |
| `TunnelBarrierInterface.barrier_formulation` | `str` | `"broken_h1_robin"` | $1$ | `"broken_h1_robin"` or `"volumetric_effective_sigma"` | barrier potential discretization (`broken_h1_robin` discontinuous jump vs volumetric spacer) | FEM CPU/GPU for both formulations with a matching mesh; FDM CPU/GPU for broken_h1_robin | `barrier_formulation` |
| `TunnelBarrierInterface.barrier_thickness_m` | `float \| None` | `None` | $\mathrm{m}$ | finite float `> 0.0`; required for `"volumetric_effective_sigma"` | physical tunnel barrier oxide thickness | FEM/FDM CPU/GPU: required for volumetric sigma | `barrier_thickness_m` |
| `TunnelBarrierInterface.reaction_on_reference` | `bool` | `True` | $1$ | boolean (`bool`) | apply equal-and-opposite spin-transfer reaction torque onto `reference_side` | FEM/FDM CPU/GPU: IR & bidirectional STT flag | `reaction_on_reference` |
| `TunnelBarrierInterface.surface_selector` | `SurfaceSelector \| str \| None` | `None` | $1$ | `SurfaceSelector`, `'auto'`, `'marker:<name>'`, or `None` (`multilayer_face_pair` axis `z`) | explicit interface pairing across `reference_side` and `free_side` | FEM/FDM CPU/GPU: resolves opposing contact facets/cells | `surface_selector` |
| `TunnelBarrierInterface.id` | `str \| None` | `None` | $1$ | non-empty string when provided; defaults to `mgo:<ref>-><free>` | stable tunnel barrier module identifier referenced by circuits and VCMA | FEM/FDM CPU/GPU: IR & scene resource ID | `id` |
| `TunnelBarrierInterface.enabled` | `bool` | `True` | $1$ | boolean (`bool`) | tunnel barrier activation flag | FEM/FDM CPU/GPU: IR & runtime enable switch | `enabled` |

### `ExternalCircuit` parameters

| Python name | Type | Default | SI unit | Validation | Meaning | FEM/FDM CPU/GPU support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `ExternalCircuit.topology` | `str` | `required` | $1$ | `"four_terminal"`, `"two_terminal_with_field_line"`, or `"series_rectenna"` | external circuit network topology coupled to the MTJ | FEM/FDM CPU/GPU: IR & coupled circuit DAE | `topology` |
| `ExternalCircuit.tunnel_barrier_id` | `str \| None` | `None` | $1$ | non-empty string; must match `tunnel_barrier.id` if both provided | target `TunnelBarrierInterface` identifier | FEM/FDM CPU/GPU: binds circuit node current to barrier | `tunnel_barrier_id` |
| `ExternalCircuit.tunnel_barrier` | `object \| None` | `None` | $1$ | `TunnelBarrierInterface` handle with non-empty `id` | convenience object reference resolving `tunnel_barrier_id` at init | Python authoring helper lowering to `tunnel_barrier_id` | `tunnel_barrier_id` |
| `ExternalCircuit.top_terminal_id` | `str` | `"top"` | $1$ | non-empty terminal identifier | top electrode terminal label in KCL network | FEM/FDM CPU/GPU: IR & terminal charge conservation | `top_terminal_id` |
| `ExternalCircuit.bottom_terminal_id` | `str` | `"bottom"` | $1$ | non-empty terminal identifier | bottom reference electrode terminal label | FEM/FDM CPU/GPU: IR & terminal ground reference | `bottom_terminal_id` |
| `ExternalCircuit.z0` | `float` | `50.0` | $\Omega$ | finite float `> 0.0` | RF source/measurement transmission-line characteristic impedance | FEM/FDM CPU/GPU: IR & RF reflection/matching port | `z0` |
| `ExternalCircuit.r_series` | `float` | `0.0` | $\Omega$ | finite float `>= 0.0` | lumped series lead/contact resistance | FEM/FDM CPU/GPU: IR & circuit DAE voltage drop | `r_series` |
| `ExternalCircuit.r_shunt` | `float \| None` | `None` | $\Omega$ | finite float `> 0.0` when provided | optional parallel shunt leakage/termination resistance | FEM/FDM CPU/GPU: IR & circuit DAE shunt branch | `r_shunt` |
| `ExternalCircuit.c_pad` | `float` | `0.0` | $\mathrm{F}$ | finite float `>= 0.0` | parasitic bond-pad capacitance shunting the MTJ node | FEM/FDM CPU/GPU: IR & capacitive DAE state | `c_pad` |
| `ExternalCircuit.l_field_line` | `float` | `0.0` | $\mathrm{H}$ | finite `>= 0.0`; must be `0.0` unless `topology == "series_rectenna"` | series rectenna / RF field-line inductance | FEM/FDM CPU/GPU: IR & `series_rectenna` DAE state | `l_field_line` |
| `ExternalCircuit.bias_tee_c` | `float \| None` | `None` | $\mathrm{F}$ | finite `> 0.0`; must be set iff `bias_tee_l` is set | bias-tee DC-blocking RF branch capacitance | FEM/FDM CPU/GPU: IR & bias-tee AC-coupling state | `bias_tee_c` |
| `ExternalCircuit.bias_tee_l` | `float \| None` | `None` | $\mathrm{H}$ | finite `> 0.0`; must be set iff `bias_tee_c` is set | bias-tee RF-choke DC branch inductance | FEM/FDM CPU/GPU: IR & bias-tee inductive state | `bias_tee_l` |
| `ExternalCircuit.r_load` | `float \| None` | `None` | $\Omega$ | finite float `> 0.0` when provided | DC load / spin-diode detection resistance | FEM/FDM CPU/GPU: IR & DC rectification readout | `r_load` |
| `ExternalCircuit.dc_bias_current` | `float` | `0.0` | $\mathrm{A}$ | finite float; non-zero value is mutually exclusive with `dc_bias_voltage` | applied DC bias current source | FEM/FDM CPU/GPU: IR & current-biased circuit/STT | `dc_bias_current` |
| `ExternalCircuit.dc_bias_voltage` | `float \| None` | `None` | $\mathrm{V}$ | finite float; mutually exclusive with non-zero `dc_bias_current` | applied DC voltage source | FEM/FDM CPU/GPU: IR & voltage-biased circuit/VCMA | `dc_bias_voltage` |
| `ExternalCircuit.dc_envelope` | `object \| None` | `None` | $1$ | `TimeEnvelope` with `.to_ir()`, `Mapping`, `drive_id` `str`, or `None` | optional time-varying envelope multiplying DC bias | FEM/FDM CPU/GPU: IR & dynamic waveform modulation | `dc_envelope` |
| `ExternalCircuit.rf_power_dbm` | `float \| None` | `None` | $\mathrm{dBm}$ | finite float in `[-120.0, 30.0]`; requires `rf_frequency_hz > 0.0` | incident RF available power $P_{\mathrm{RF}}$ | FEM/FDM CPU/GPU: IR & RF spin-diode/injection drive | `rf_power_dbm` |
| `ExternalCircuit.rf_frequency_hz` | `float \| None` | `None` | $\mathrm{Hz}$ | finite float `>= 0.0` (`> 0.0` when `rf_power_dbm` is set) | RF carrier excitation frequency | FEM/FDM CPU/GPU: IR & harmonic RF drive | `rf_frequency_hz` |
| `ExternalCircuit.rf_phase_rad` | `float` | `0.0` | $\mathrm{rad}$ | finite float | initial RF excitation carrier phase offset | FEM/FDM CPU/GPU: IR & RF carrier phase | `rf_phase_rad` |
| `ExternalCircuit.field_line_drive` | `object \| None` | `None` | $1$ | forbidden for `"four_terminal"`, required for `"series_rectenna"` without independent envelope | coupled RF Oersted field-line excitation descriptor | FEM/FDM CPU/GPU: IR & rectenna/two-terminal Oersted drive | `field_line_drive` |
| `ExternalCircuit.id` | `str \| None` | `None` | $1$ | non-empty string when provided; defaults to `circuit:<topology>` | stable external circuit module identifier | FEM/FDM CPU/GPU: IR & scene resource ID | `id` |
| `ExternalCircuit.enabled` | `bool` | `True` | $1$ | boolean (`bool`) | external circuit activation flag | FEM/FDM CPU/GPU: IR & runtime enable switch | `enabled` |

### Surface selector factories (`fm.SurfaceSelector`)

| Factory method | Signature | Output `SurfaceSelectorIR` |
|---|---|---|
| `SurfaceSelector.box_face` | `(target: object, face: str)` | `{"kind": "box_face", "object_id": ..., "face": ...}` |
| `SurfaceSelector.axial_cap` | `(target: object, cap: str)` | `{"kind": "axial_cap", "object_id": ..., "cap": ...}` |
| `SurfaceSelector.interface_marker` | `(marker_name: str, minus_side: object, plus_side: object, normal=(0,0,1))` | `{"kind": "interface_marker", "marker_name": ..., "minus_object_id": ..., "plus_object_id": ..., "normal": ...}` |
| `SurfaceSelector.multilayer_face_pair` | `(lower: object, upper: object, axis: str = "z")` | `{"kind": "multilayer_face_pair", "lower_object_id": ..., "upper_object_id": ..., "axis": ...}` |

### Stage-first example

```python
# %% Stage-first MTJ interface, barrier, VCMA, and external circuit authoring
import fullmag as fm

study = fm.study("mtj_interfaces_authoring_reference")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")

saf_rl = study.geometry(fm.Translate(fm.Cylinder(radius=150e-9, height=2.5e-9), (0.0, 0.0, 1.25e-9)), name="saf_rl")
free = study.geometry(fm.Translate(fm.Cylinder(radius=150e-9, height=1.8e-9), (0.0, 0.0, 4.4e-9)), name="free_cofeb")
for layer, mz in ((saf_rl, -1.0), (free, 1.0)):
    layer.Ms = 1.05e6
    layer.Aex = 1.5e-11
    layer.alpha = 0.01
    layer.m = fm.texture.uniform(0.0, 0.0, mz)

# %% Attach pinning, interfacial PMA+VCMA, MgO barrier, and four-terminal bias circuit
eb = fm.ExchangeBiasInterface(
    target=saf_rl,
    J_eb=0.35e-3,
    direction=(1.0, 0.0, 0.0),
    surface_selector=fm.SurfaceSelector.axial_cap(saf_rl, "bottom"),
    id="eb_saf_rl",
)
barrier = fm.TunnelBarrierInterface(
    reference_side=saf_rl,
    free_side=free,
    ra_p=8.0e-12,
    tmr_0=1.6,
    v_half=0.45,
    bdr_c2_p=0.35,
    torkance_dl_a1=2.8e-5,
    torkance_fl_b2=6.0e-6,
    barrier_thickness_m=1.0e-9,
    id="mgo_main",
)
ipma = fm.InterfacialAnisotropy(
    target=free,
    K_s=1.25e-3,
    vcma_xi=35.0e-15,
    barrier_thickness=1.0e-9,
    tunnel_barrier_id=barrier.id,
    surface_selector=fm.SurfaceSelector.axial_cap(free, "bottom"),
    id="ipma_free",
)
circuit = fm.ExternalCircuit(
    topology="four_terminal",
    tunnel_barrier=barrier,
    z0=50.0,
    r_series=5.0,
    c_pad=45.0e-15,
    bias_tee_c=100.0e-12,
    bias_tee_l=1.0e-6,
    dc_bias_current=1.0e-3,
    rf_power_dbm=-15.0,
    rf_frequency_hz=450.0e6,
    id="rf_bias_circuit",
)
study.add(eb)
study.add(barrier)
study.add(ipma)
study.add(circuit)
study.stages.add_run(stage_id="biased_dynamics", until=1e-10)

# Inspect frozen MTJ records in ProblemIR
assert eb.to_ir()["schema_version"] == "mtj_exchange_bias.v1"
assert ipma.to_ir()["schema_version"] == "mtj_interfacial_anisotropy.v1"
assert barrier.to_ir()["schema_version"] == "mtj_tunnel_barrier.v1"
assert circuit.to_ir()["schema_version"] == "mtj_external_circuit.v1"
```

(python-api-interactions-mtj-interfaces-problem-ir)=
## ProblemIR

Calling `.to_ir()` (or lowering through `study.add(...)`) freezes four typed versioned JSON contracts validated by Rust `fullmag-ir` (`crates/fullmag-ir/src/mtj.rs`):
- `ExchangeBiasInterfaceIR` (`"schema_version": "mtj_exchange_bias.v1"`, `formula_version`, `surface_selector`, `J_eb`, `K_rot`, `direction`, `af_model`, optional `af_*` fields, `enabled`).
- `InterfacialAnisotropyIR` (`"schema_version": "mtj_interfacial_anisotropy.v1"`, `formula_version`, `surface_selector`, `K_s`, `vcma_xi`, `barrier_thickness`, `normal`, `tunnel_barrier_id`, `enabled`).
- `TunnelBarrierInterfaceIR` (`"schema_version": "mtj_tunnel_barrier.v1"`, `formula_version`, `surface_selector`, conductance pair, BDR & torkance coefficients, `v_breakdown`, `breakdown_policy`, `refresh_mode`, `barrier_formulation`, `barrier_thickness_m`, `reaction_on_reference`, `enabled`).
- `ExternalCircuitIR` (`"schema_version": "mtj_external_circuit.v1"`, `topology`, `tunnel_barrier_id`, terminals, lumped RLC/bias-tee elements, DC/RF excitation fields, `field_line_drive`, `enabled`).

In the example, `study.to_ir(stage_index=0)["exchange_bias_interfaces"][0]` produces this record. The normalized direction and the ID of the selected body are part of the serialized input.

```json
{
  "id": "eb_saf_rl",
  "schema_version": "mtj_exchange_bias.v1",
  "formula_version": "exchange_bias_unidirectional.fullmag.v1",
  "surface_selector": {
    "kind": "axial_cap",
    "object_id": "saf_rl",
    "cap": "bottom"
  },
  "J_eb": 0.00035,
  "K_rot": 0.0,
  "direction": [
    1.0,
    0.0,
    0.0
  ],
  "af_model": "static_unidirectional",
  "af_thickness_m": null,
  "af_anisotropy_Jpm3": null,
  "af_grain_size_m": null,
  "af_seed": null,
  "enabled": true
}
```

(python-api-interactions-mtj-interfaces-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

`requested intent` preserves user-supplied MTJ selectors, `(ra_p, tmr_0)` vs `(g_p, g_ap)` choice, BDR/torkance coefficients, and circuit network parameters intact inside `ProblemIR` and `SceneDocument` before planning, cleanly separated from `resolved execution`. `Validation errors` fire eagerly in Python and Rust `fullmag-ir` on invalid norms, negative resistances/thicknesses, missing `barrier_thickness` under non-zero `vcma_xi`, mixed conductance parameterizations (`mtj_tunnel_conductance_conflict`), missing thickness under `"volumetric_effective_sigma"` (`mtj_volumetric_sigma_missing_thickness`), mismatched `bias_tee_c`/`bias_tee_l`, conflicting `dc_bias_current`/`dc_bias_voltage`, or out-of-range RF power/frequency. `Unsupported combinations` (such as requesting unimplemented dynamic modes or incompatible circuit/barrier pairings on a lane without kernel support) are rejected by the planner. In particular, `mauri_domain_wall` and `granular_thermal_af` have authoring records but no enabled solver route. A relaxation stage also rejects voltage-driven STT or an applied circuit bias.

(python-api-interactions-mtj-interfaces-discrete-realization)=
## Discrete realization

| Backend lane | Authoring & IR | Runtime status & discretization notes |
|---|---|---|
| FEM CPU | Supported | `broken_h1_robin` and `volumetric_effective_sigma` barrier operators, Robin exchange-bias/PMA surfaces, and index-1 `ExternalCircuitDae` circuit coupling are executed on CPU shared-domain meshes. |
| FEM GPU | Supported | Full IR and scene round-trip supported; GPU kernels execute coupled barrier/exchange/anisotropy/circuit dynamics where qualified and fail closed otherwise. |
| FDM CPU | Supported | Multilayer face-pair interface pinning, effective areal barrier conductance/torkance, and `ExternalCircuitDae` network coupling execute on structured CPU grids. |
| FDM GPU | Supported | Full IR and scene round-trip supported; GPU execution uses structured multilayer interface kernels under explicit planner gating. |

The FP64 device evidence and its hardware, scope and commit are recorded under {doc}`../../validation/qualification-status`. The four-terminal example above exercises authoring and serialization. Its particular geometry and bias do not have a dedicated qualification receipt.

(python-api-interactions-mtj-interfaces-implementation-mapping)=
## Implementation mapping

Authoritative Python models live in `packages/fullmag-py/src/fullmag/model/mtj.py` and `packages/fullmag-py/src/fullmag/model/circuit.py`; scene and stage attachment lives on `StudyBuilder.add(...)` and stage helpers in `packages/fullmag-py/src/fullmag/world.py`. Canonical Rust IR structs live in `crates/fullmag-ir/src/mtj.rs`, REST v2 HTTP/scene mutation schemas live in `crates/fullmag-api/src/schemas/mtj.rs`, and the coupled circuit DAE integrator is `ExternalCircuitDae` in `crates/fullmag-engine/src/circuit/mod.rs`.

(python-api-interactions-mtj-interfaces-validation)=
## Validation

Authoring validation, IR parity, SceneDocument round-trip, and Control Room contract parity are guarded by `packages/fullmag-py/tests/test_mtj_api.py`, `packages/fullmag-py/tests/test_mtj_authoring_parameter_parity.py`, `packages/fullmag-py/tests/test_mtj_observables.py`, `scripts/verify_mtj_authoring_parameter_parity.py`, and headless Chromium CDP fixture tests (`smoke-mtj-authoring-ui-cdp.mjs`).

(python-api-interactions-mtj-interfaces-limitations)=
## Limitations and Control Room

The public constructor parameters across `ExchangeBiasInterface`, `InterfacialAnisotropy`, `TunnelBarrierInterface`, and `ExternalCircuit` are part of the canonical Python DSL and REST v2/SceneDocument parity manifest. In Control Room (`MtjAuthoringInspectorModel`), typed scene inspection and clone/CRUD resource endpoints are parity-tested across FEM and FDM workspaces, while full standalone UI form authoring for custom `TimeEnvelope`/`field_line_drive` expressions remains `Python-only`.

(python-api-interactions-mtj-interfaces-scientific-bibliography)=
## Scientific bibliography

- J. Slonczewski, “Current-driven excitation of magnetic multilayers,” *Journal of Magnetism and Magnetic Materials* **159**(1–2), L1–L7 (1996), [doi:10.1016/0304-8853(96)00062-5](https://doi.org/10.1016/0304-8853(96)00062-5).
- W. F. Brinkman, R. C. Dynes, and J. M. Rowell, “Tunneling Conductance of Asymmetrical Barriers,” *Journal of Applied Physics* **41**(5), 1915–1921 (1970), [doi:10.1063/1.1659141](https://doi.org/10.1063/1.1659141).
- I. Theodonis, N. Kioussis, A. Kalitsov, M. Chshiev, and W. H. Butler, “Anomalous Bias Dependence of Spin Torque in Magnetic Tunnel Junctions,” *Physical Review Letters* **97**(23), 237205 (2006), [doi:10.1103/PhysRevLett.97.237205](https://doi.org/10.1103/PhysRevLett.97.237205).
- A. S. Jenkins, R. Lebrun, E. Grimaldi, et al., “Spin-torque resonant expulsion of the vortex core for an efficient radiofrequency detection scheme,” *Nature Nanotechnology* **11**, 360–364 (2016), [doi:10.1038/nnano.2015.295](https://doi.org/10.1038/nnano.2015.295).

(python-api-interactions-mtj-interfaces-source-code-index)=
## Source code index

| Source path | Symbol | Responsibility |
|---|---|---|
| `packages/fullmag-py/src/fullmag/model/mtj.py` | `class SurfaceSelector` | generalized interface surface selector (box_face, axial_cap, interface_marker, multilayer_face_pair) |
| `packages/fullmag-py/src/fullmag/model/mtj.py` | `class ExchangeBiasInterface` | interfacial exchange-bias pinning contract and mtj_exchange_bias.v1 IR lowering |
| `packages/fullmag-py/src/fullmag/model/mtj.py` | `class InterfacialAnisotropy` | interfacial PMA and linear VCMA authoring model and mtj_interfacial_anisotropy.v1 IR lowering |
| `packages/fullmag-py/src/fullmag/model/mtj.py` | `class TunnelBarrierInterface` | tunnel barrier conductance, BDR bias roll-off, torkance, breakdown policy, and IR lowering |
| `packages/fullmag-py/src/fullmag/model/circuit.py` | `class ExternalCircuit` | lumped external circuit, bias-tee, RF port, and series-rectenna model and IR lowering |
| `crates/fullmag-ir/src/mtj.rs` | `ExchangeBiasInterfaceIR` | Rust ProblemIR schema and validation for ExchangeBiasInterface |
| `crates/fullmag-ir/src/mtj.rs` | `InterfacialAnisotropyIR` | Rust ProblemIR schema and validation for InterfacialAnisotropy |
| `crates/fullmag-ir/src/mtj.rs` | `TunnelBarrierInterfaceIR` | Rust ProblemIR schema and validation for TunnelBarrierInterface |
| `crates/fullmag-ir/src/mtj.rs` | `ExternalCircuitIR` | Rust ProblemIR schema and validation for ExternalCircuit |
| `crates/fullmag-api/src/schemas/mtj.rs` | `ExchangeBiasMutationRequest` | REST v2 scene mutation schema for exchange-bias interfaces |
| `crates/fullmag-api/src/schemas/mtj.rs` | `InterfacialAnisotropyMutationRequest` | REST v2 scene mutation schema for interfacial PMA/VCMA |
| `crates/fullmag-api/src/schemas/mtj.rs` | `TunnelBarrierMutationRequest` | REST v2 scene mutation schema for tunnel barrier interfaces |
| `crates/fullmag-api/src/schemas/mtj.rs` | `ExternalCircuitMutationRequest` | REST v2 scene mutation schema for external circuits |
| `crates/fullmag-engine/src/circuit/mod.rs` | `ExternalCircuitDae` | stage-coupled index-1 DAE solver for MTJ external circuit dynamics |
| `crates/fullmag-engine/src/multilayer_mtj.rs` | `visit_multilayer_mtj_face_energies` | static exchange bias and voltage-dependent surface anisotropy |
| `crates/fullmag-engine/src/multilayer_mtj_transport.rs` | `conductance_and_diff` | parallel and antiparallel BDR chord laws, roll-off and tangent |
| `crates/fullmag-engine/src/circuit/mod.rs` | `eval_system` | terminal current balance and topology-specific circuit equations |
| `crates/fullmag-engine/src/multilayer_mtj.rs` | `mtj_multilayer_vcma_energy_gradient_and_zero_ks_modulation` | regression for signed voltage response in the anisotropy energy gradient |
| `crates/fullmag-engine/tests/mtj_m12_transport_circuit.rs` | `bdr_chord_conductance_matches_integral_of_g_diff_and_guards_monotonicity` | integral consistency of the chord conductance and guard against nonmonotone response |
