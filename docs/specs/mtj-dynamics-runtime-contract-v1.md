# Multilayer MTJ Dynamics Runtime Contract v1

- **Status:** proposed; implementation-blocking until ADRs 0088–0089 and physics notes 1010–1050 are accepted
- **Date:** 2026-11-28
- **Repository Baseline:** `29fbab9b9ba422b4ca0da9083d4e4777a5674021`
- **Governing ADRs:** `docs/adr/0088-mtj-tunnel-barrier-and-multilayer-interface-architecture.md`, `docs/adr/0089-mtj-external-circuit-and-electrical-observables-contract.md`
- **Governing Physics:** `docs/physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md`, `docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md`, `docs/physics/1030-mtj-lumped-external-circuit-bias-tee-and-rectenna-coupling.md`, `docs/physics/1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md`, `docs/physics/1050-inl-vpw34-tj8562-vortex-mtj-validation-suite.md`
- **Complementary Contracts:** `docs/specs/spin-transport-runtime-contract-v1.md`, `docs/specs/resource-first-control-room-api-v2.md`, `docs/specs/capability-matrix-v0.md`, `docs/architecture/backend-golden-masterplan.md`

---

## 1. Purpose and Normative Language

This specification freezes the versioned `ProblemIR` schemas, normative identifier extensions, C11/C++ ABI structs, thin-`Context` ownership boundaries, stage-coupled circuit and transport execution rules, checkpoint/restart invariants, fail-closed planner error codes, `QuantityId` extensions, Control Room API v2 projections (`mtj-authoring-parameter-parity-v1.json`), and Milestone 1→2→3 qualification gates for Fullmag's multilayer magnetic tunnel junction (MTJ) dynamics solver.

`MUST`, `MUST NOT`, `SHOULD`, and `MAY` are normative. Missing required data, unsupported physics, unavailable execution lanes, forced-GPU fallback attempts, incompatible ABI/checkpoint versions, and stale sources fail closed. This document specifies the target contract across all four lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`) and **does not** claim that unimplemented lanes are executable; `docs/specs/capability-matrix-v0.md` and resolved plans remain the sole source of execution truth.

---

## 2. Frozen Physical, Sign, and Dimensional Invariants

All implementations across FDM CPU, FDM GPU, FEM CPU, and FEM GPU MUST enforce the following invariants verified in `04-verification-report.md` §3 and aligned with `llg_conventions.md`, `0104`, `0406`, `0960`, `0970`, and `0980`:

| Invariant | Frozen Formula / Orientation | SI Unit / Sign Check |
|---|---|---|
| **LLG & single Gilbert conversion** | $\partial_t\mathbf{m} = -\frac{\gamma_0}{1+\alpha^2}[\mathbf{m}\times\mathbf{H}_{\mathrm{eff}} + \alpha\mathbf{m}\times(\mathbf{m}\times\mathbf{H}_{\mathrm{eff}})] + \boldsymbol{\tau}_{\mathrm{explicit}}$, $\boldsymbol{\tau}_{\mathrm{explicit}} = (\mathbf{T}_G + \alpha\mathbf{m}\times\mathbf{T}_G)/(1+\alpha^2)$ | $\gamma_e = 1.76085963023\times 10^{11}\,\mathrm{rad\,s^{-1}\,T^{-1}}$, $\gamma_0 = \mu_0\gamma_e\,\mathrm{m\,A^{-1}\,s^{-1}}$, $\mathbf{H}_{\mathrm{eff}}$ in $\mathrm{A/m}$, $\mathbf{T}_G$ in $\mathrm{s^{-1}}$; Gilbert conversion applied **exactly once**. |
| **Conventional current & stack normal** | $\mathbf{J}_c$ is signed conventional charge current (opposite electron drift); $\hat{\mathbf{n}}_{\mathrm{stack}}$ points **RL (`minus`) $\to$ FL (`plus`)** ($+\hat{\mathbf{z}}$ in bottom-pinned `VPW34-TJ8562`); $J_n = \mathbf{J}_c\cdot\hat{\mathbf{n}}_{\mathrm{stack}}$ | $+I_{\mathrm{DC}} > 0$ (INL Fig. 27 electrons FL $\to$ RL) $\iff \mathbf{J}_c$ flows RL $\to$ FL ($+\hat{\mathbf{z}}$) $\iff J_n > 0 \iff$ AP-favoring DL-STT + right-hand-rule CW-from-bottom Oersted ($C = +1$). |
| **Canonical Slonczewski `v2` & RL reaction** | $\epsilon(c) = \frac{P\Lambda^2}{(\Lambda^2+1)+(\Lambda^2-1)c}$, $\Omega_J = \frac{\gamma_e\hbar J_n}{eM_s t_F}$ (no redundant factor of `2`); interfacial RL reaction: $\boldsymbol{\tau}_{\mathrm{surf}}^{\mathrm{RL}} = -\tilde{\tau}_{\mathrm{DL}}^{\mathrm{RL}}\mathbf{m}_{\mathrm{RL}}\times(\mathbf{m}_{\mathrm{RL}}\times\mathbf{m}_{\mathrm{FL}}) + \tilde{\tau}_{\mathrm{FL}}\mathbf{m}_{\mathrm{RL}}\times\mathbf{m}_{\mathrm{FL}}$ | $\varepsilon'$ independent of $\epsilon(c)$; out-of-plane conservation $\boldsymbol{\tau}_{\mathrm{FL}}^{\mathrm{FL}} + \boldsymbol{\tau}_{\mathrm{FL}}^{\mathrm{RL}} = \mathbf{0}$ and symmetric equilibrium IEC $b_0 = -J_{\mathrm{IEC}}^{\mathrm{MgO}}$. |
| **Tunnel conductance & BDR chord vs diff** | $J_n = g(\theta,\Delta\Phi)\Delta\Phi$, $\Delta\Phi = \Phi^- - \Phi^+$; $g(\theta,0) = g_{\perp,0}(1 + P_t^2\cos\theta)$; physical BDR chord $g_{\mathrm{chord,BDR}}(V) = g(0)\!\left[1 - \frac{A_0\Delta\phi_B e}{32\bar{\phi}_B^{3/2}}V + \frac{3A_0^2 e^2}{128\bar{\phi}_B}V^2\right]$, authored in IR as $g_s(V) = g_{s,0}(1 + \texttt{bdr\_c1\_}s\,V + \texttt{bdr\_c2\_}s\,V^2)$ ($s\in\{\mathrm{p},\mathrm{ap}\}$) | Signed $\texttt{bdr\_c1\_}s \equiv -\frac{A_0\Delta\phi_B e}{32\bar{\phi}_B^{3/2}}$ ($1/32$, half of diff $1/16$); $\texttt{bdr\_c2\_}s \equiv \frac{3 A_0^2 e^2}{128\bar{\phi}_B}$ ($3/128$, one-third of diff $9/128$); Robin weak form is SPD for fixed $g > 0$. |
| **Interlayer exchange & exchange bias** | $E_{\mathrm{IEC}} = -\int_\Gamma[J_1(\mathbf{m}_1\cdot\mathbf{m}_2) + J_2(\mathbf{m}_1\cdot\mathbf{m}_2)^2]\,\mathrm{d}S$; $E_{\mathrm{eb}} = -\int_\Gamma[J_{\mathrm{eb}}(\mathbf{m}_1\cdot\hat{\mathbf{u}}_{\mathrm{eb}}) + K_{\mathrm{rot}}(\mathbf{m}_1\cdot\hat{\mathbf{u}}_{\mathrm{eb}})^2]\,\mathrm{d}S$ | $J_1 < 0$ AFM (`0.825 nm Ru`), $J_1 > 0$ FM (`0.21 nm Ta`), $J_2 < 0$ $90^\circ$ biquadratic, $J_2 > 0$ collinear; $J_{\mathrm{eb}} > 0$ aligns $\mathbf{m}_1\parallel\hat{\mathbf{u}}_{\mathrm{eb}}$. |
| **Interfacial PMA & VCMA** | $E_{\mathrm{iPMA}} = -\int_\Gamma \left(K_s + \xi_{\mathrm{VCMA}}\frac{\Delta\Phi}{t_{\mathrm{MgO}}}\right)(\mathbf{m}\cdot\hat{\mathbf{n}})^2\,\mathrm{d}S$ | $K_s$ in $\mathrm{J/m^2}$, $\xi_{\mathrm{VCMA}}$ in $\mathrm{J\,V^{-1}\,m^{-1}}$ (equivalently $\mathrm{fJ\,V^{-1}\,m^{-1}} = 10^{-15}\,\mathrm{J\,V^{-1}\,m^{-1}}$), $t_{\mathrm{MgO}}$ in $\mathrm{m}$. |
| **Oersted & antenna field** | $\mathbf{H}_{\mathrm{oe}}(\mathbf{x}) = \frac{1}{4\pi}\int \frac{\mathbf{J}_c(\mathbf{x}')\times(\mathbf{x}-\mathbf{x}')}{|\mathbf{x}-\mathbf{x}'|^3}\,\mathrm{d}V'$ (no $\mu_0$); $\mathbf{H}_{\mathrm{FL}}(\mathbf{r},t) = I_{\mathrm{FL}}(t)\mathbf{h}_{\mathrm{FL}}(\mathbf{r})$ | $[\mathbf{H}_{\mathrm{oe}}]=\mathrm{A/m}$, $[\mathbf{h}_{\mathrm{FL}}]=\mathrm{m^{-1}}$; $\mathbf{m}$-dependent Oersted/rectenna fields are `coupled_diagnostic_nonvariational` and excluded from `E_total`. |
| **Thermal noise (`0406`)** | $\langle H_i^{\mathrm{th}}(t) H_j^{\mathrm{th}}(t')\rangle = \frac{2\alpha k_B T}{\mu_0 \gamma_0 M_s V_i}\delta_{ij}\delta(t-t')$ | Uses exact $\mu_0 \gamma_0 = \mu_0^2 \gamma_e$ denominator matching active `docs/physics/0406-thermal-noise.md` (`eq-thermal-sigma`). |

---

## 3. Canonical Authored and `ProblemIR` JSON Schemas (`mtj_schema_version: "1.0.0"`)

All MTJ extensions are additive on `ProblemIR` `0.4.0` (`mtj_schema_version: "1.0.0"`). Every identifier MUST match the shared Phase 2 Python DSL / IR vocabulary verbatim. Unknown fields, missing version tags, or non-finite numbers fail closed during lowering.

### 3.1 Generalized Surface Selectors (`SurfaceSelectorIR`)

Extends box-face strings (`couplings.py:264`) to stacked circular/tapered pillars and oriented FEM facet sets without breaking existing box-face payloads:

```json
{
  "$defs": {
    "SurfaceSelectorIR": {
      "oneOf": [
        {
          "type": "object",
          "required": ["kind", "object_id", "face"],
          "properties": {
            "kind": { "const": "box_face" },
            "object_id": { "type": "string", "minLength": 1 },
            "face": { "enum": ["top", "bottom", "left", "right", "front", "back"] }
          }
        },
        {
          "type": "object",
          "required": ["kind", "object_id", "cap"],
          "properties": {
            "kind": { "const": "axial_cap" },
            "object_id": { "type": "string", "minLength": 1 },
            "cap": { "enum": ["top", "bottom"] }
          }
        },
        {
          "type": "object",
          "required": ["kind", "marker_name", "minus_object_id", "plus_object_id", "normal"],
          "properties": {
            "kind": { "const": "interface_marker" },
            "marker_name": { "type": "string", "minLength": 1 },
            "minus_object_id": { "type": "string", "minLength": 1 },
            "plus_object_id": { "type": "string", "minLength": 1 },
            "normal": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
          }
        },
        {
          "type": "object",
          "required": ["kind", "lower_object_id", "upper_object_id", "axis"],
          "properties": {
            "kind": { "const": "multilayer_face_pair" },
            "lower_object_id": { "type": "string", "minLength": 1 },
            "upper_object_id": { "type": "string", "minLength": 1 },
            "axis": { "enum": ["x", "y", "z"] }
          }
        }
      ]
    }
  }
}
```

### 3.2 Multilayer Stack Couplings, Exchange Bias, Interfacial PMA/VCMA, and Voronoi Fields (`1010`)

```json
{
  "InterlayerExchangeCouplingIR": {
    "type": "object",
    "required": ["id", "schema_version", "formula_version", "surface_selector", "J1", "J2", "enabled"],
    "properties": {
      "id": { "type": "string", "minLength": 1 },
      "schema_version": { "const": "mtj_interlayer_exchange.v1" },
      "formula_version": { "const": "interlayer_exchange_bilinear_biquadratic.fullmag.v1" },
      "surface_selector": { "$ref": "#/$defs/SurfaceSelectorIR" },
      "J1": { "type": "number", "description": "Bilinear interlayer exchange [J/m^2]; J1 < 0 AFM, J1 > 0 FM" },
      "J2": { "type": "number", "default": 0.0, "description": "Biquadratic exchange [J/m^2]; J2 < 0 favors 90 deg" },
      "enabled": { "type": "boolean" }
    }
  },
  "ExchangeBiasInterfaceIR": {
    "type": "object",
    "required": ["id", "schema_version", "formula_version", "surface_selector", "J_eb", "K_rot", "direction", "af_model", "enabled"],
    "properties": {
      "id": { "type": "string", "minLength": 1 },
      "schema_version": { "const": "mtj_exchange_bias.v1" },
      "formula_version": { "enum": ["exchange_bias_unidirectional.fullmag.v1", "exchange_bias_rotatable_af.fullmag.v1"] },
      "surface_selector": { "$ref": "#/$defs/SurfaceSelectorIR" },
      "J_eb": { "type": "number", "minimum": 0.0, "description": "Unidirectional interfacial pinning energy [J/m^2]" },
      "K_rot": { "type": "number", "minimum": 0.0, "default": 0.0, "description": "Rotatable interfacial uniaxial anisotropy [J/m^2]" },
      "direction": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
      "af_model": { "enum": ["static_unidirectional", "mauri_domain_wall", "granular_thermal_af"] },
      "af_thickness_m": { "type": ["number", "null"], "exclusiveMinimum": 0.0 },
      "af_anisotropy_Jpm3": { "type": ["number", "null"], "minimum": 0.0 },
      "af_grain_size_m": { "type": ["number", "null"], "exclusiveMinimum": 0.0 },
      "af_seed": { "type": ["integer", "null"], "minimum": 0 },
      "enabled": { "type": "boolean" }
    }
  },
  "InterfacialAnisotropyIR": {
    "type": "object",
    "required": ["id", "schema_version", "formula_version", "surface_selector", "K_s", "vcma_xi", "barrier_thickness", "normal", "enabled"],
    "properties": {
      "id": { "type": "string", "minLength": 1 },
      "schema_version": { "const": "mtj_interfacial_anisotropy.v1" },
      "formula_version": { "const": "interfacial_pma_vcma.fullmag.v1" },
      "surface_selector": { "$ref": "#/$defs/SurfaceSelectorIR" },
      "K_s": { "type": "number", "description": "Zero-bias interfacial PMA [J/m^2]" },
      "vcma_xi": { "type": "number", "default": 0.0, "description": "VCMA coefficient [J/(V m)]" },
      "barrier_thickness": { "type": ["number", "null"], "exclusiveMinimum": 0.0, "description": "t_MgO [m], required when vcma_xi != 0" },
      "normal": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
      "tunnel_barrier_id": { "type": ["string", "null"], "description": "Required binding when vcma_xi != 0" },
      "enabled": { "type": "boolean" }
    }
  },
  "VoronoiParameterFieldIR": {
    "type": "object",
    "required": ["kind", "schema_version", "object_id", "grain_size", "seed", "ms_std", "ku1_mean", "ku1_std", "axis_distribution", "gb_exchange_scale"],
    "properties": {
      "kind": { "const": "voronoi_granular" },
      "schema_version": { "const": "voronoi_granular_field.v1" },
      "object_id": { "type": "string", "minLength": 1 },
      "grain_size": { "type": "number", "exclusiveMinimum": 0.0, "description": "Mean lateral grain diameter [m]" },
      "seed": { "type": "integer", "minimum": 0 },
      "ms_std": { "type": "number", "minimum": 0.0, "description": "Relative fractional std of M_s [1]" },
      "ku1_mean": { "type": "number", "minimum": 0.0, "description": "Mean intragrain K_u1 [J/m^3]" },
      "ku1_std": { "type": "number", "minimum": 0.0, "description": "Std of intragrain K_u1 [J/m^3]" },
      "axis_distribution": { "enum": ["uniform_3d", "uniform_in_plane", "cone_around_axis"] },
      "gb_exchange_scale": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Inter-grain A_ex multiplier [1]" }
    }
  }
}
```

*Spatial Material Field Expansion Rule:* `crates/fullmag-plan/src/validate.rs` and `crates/fullmag-plan/src/material.rs` are extended under Milestone 3 to admit `MaterialParameterNameIR::{Ku1, AnisotropyAxis}` and `MaterialParameterFieldIR::Sampled` / `VoronoiParameterFieldIR` with a deterministic realization digest (`voronoi_realization_sha256`).

### 3.3 Tunnel-Barrier Interface & Interfacial Dynamic-RL STT (`1020`)

```json
{
  "TunnelBarrierInterfaceIR": {
    "type": "object",
    "required": [
      "id", "schema_version", "formula_version", "surface_selector",
      "barrier_formulation", "refresh_mode", "reaction_on_reference",
      "v_breakdown", "enabled"
    ],
    "properties": {
      "id": { "type": "string", "minLength": 1 },
      "schema_version": { "const": "mtj_tunnel_barrier.v1" },
      "formula_version": { "const": "tunnel_barrier_bdr_torkance.fullmag.v1" },
      "surface_selector": { "$ref": "#/$defs/SurfaceSelectorIR" },
      "ra_p": { "type": ["number", "null"], "exclusiveMinimum": 0.0, "description": "Parallel resistance-area product [Ohm m^2]" },
      "tmr_0": { "type": ["number", "null"], "minimum": 0.0, "description": "Zero-bias TMR ratio (R_AP - R_P)/R_P [1]" },
      "g_p": { "type": ["number", "null"], "exclusiveMinimum": 0.0, "description": "Parallel zero-bias areal conductance [S/m^2]" },
      "g_ap": { "type": ["number", "null"], "exclusiveMinimum": 0.0, "description": "Antiparallel zero-bias areal conductance [S/m^2]" },
      "v_half": { "type": ["number", "null"], "exclusiveMinimum": 0.0, "description": "Half-TMR bias voltage V_1/2 [V]; null disables roll-off" },
      "bdr_c1_p": { "type": "number", "default": 0.0, "description": "Signed parallel BDR chord linear coeff bdr_c1_p = -A_0 Delta_phi_B e / (32 phi_B^(3/2)) in g_p(V) = g_p(0)(1 + bdr_c1_p V + bdr_c2_p V^2) [V^-1]" },
      "bdr_c2_p": { "type": "number", "default": 0.0, "description": "Parallel BDR chord quadratic coeff bdr_c2_p = 3 A_0^2 e^2 / (128 phi_B) [V^-2]" },
      "bdr_c1_ap": { "type": "number", "default": 0.0, "description": "Signed AP BDR chord linear coeff bdr_c1_ap = -A_0 Delta_phi_B e / (32 phi_B^(3/2)) in g_ap(V) = g_ap(0)(1 + bdr_c1_ap V + bdr_c2_ap V^2) [V^-1]" },
      "bdr_c2_ap": { "type": "number", "default": 0.0, "description": "AP BDR chord quadratic coeff bdr_c2_ap = 3 A_0^2 e^2 / (128 phi_B) [V^-2]" },
      "torkance_dl_a1": { "type": "number", "default": 0.0, "description": "Linear DL torkance a_1 [J/(m^2 V)]" },
      "torkance_dl_a2": { "type": "number", "default": 0.0, "description": "Quadratic DL torkance a_2 [J/(m^2 V^2)]" },
      "torkance_fl_b0": { "type": "number", "default": 0.0, "description": "Equilibrium FL IEC offset b_0 = -J_IEC^MgO [J/m^2]" },
      "torkance_fl_b1": { "type": "number", "default": 0.0, "description": "Linear FL torkance b_1 [J/(m^2 V)]" },
      "torkance_fl_b2": { "type": "number", "default": 0.0, "description": "Quadratic FL torkance b_2 [J/(m^2 V^2)]" },
      "v_breakdown": { "type": "number", "exclusiveMinimum": 0.0, "description": "Dielectric breakdown voltage ceiling [V]" },
      "breakdown_policy": { "enum": ["abort_stage", "warn_and_record"], "default": "abort_stage" },
      "refresh_mode": { "enum": ["per_rk_stage", "unit_bias_linear_scaling", "magnetization_threshold"], "default": "per_rk_stage" },
      "refresh_epsilon_m": { "type": ["number", "null"], "exclusiveMinimum": 0.0, "description": "Required iff refresh_mode == magnetization_threshold" },
      "barrier_formulation": { "enum": ["broken_h1_robin", "volumetric_effective_sigma"], "default": "broken_h1_robin" },
      "barrier_thickness_m": { "type": ["number", "null"], "exclusiveMinimum": 0.0, "description": "Required for volumetric_effective_sigma" },
      "reaction_on_reference": { "type": "boolean", "default": true },
      "enabled": { "type": "boolean" }
    }
  }
}
```

*Normalization invariant:* Exactly one of `(ra_p, tmr_0)` or `(g_p, g_ap)` MUST be authored (`g_p = 1/ra_p`, `g_ap = g_p / (1 + tmr_0)`); supplying conflicting pairs fails closed with `mtj_tunnel_conductance_conflict`. `InterfaceCppSTT` (`realization = "slonczewski_interface_flux.v1"`) binds directly to `tunnel_barrier_id` so DL/FL torques consume the live interface jump $\Delta\Phi(\mathbf{r}, t)$ and dynamic $\mathbf{m}_{\mathrm{RL}}(\mathbf{r}, t)$ without bulk $1/t_F$ smearing across thick composite free layers (`2.0 CoFeB / 0.21 Ta / 80 CoFeSiB`).

### 3.4 External Circuit, Bias Tee, and Series Rectenna (`1030`)

```json
{
  "ExternalCircuitIR": {
    "type": "object",
    "required": ["id", "schema_version", "topology", "z0", "r_series", "c_pad", "l_field_line", "tunnel_barrier_id", "enabled"],
    "properties": {
      "id": { "type": "string", "minLength": 1 },
      "schema_version": { "const": "mtj_external_circuit.v1" },
      "topology": { "enum": ["four_terminal", "two_terminal_with_field_line", "series_rectenna"] },
      "tunnel_barrier_id": { "type": "string", "minLength": 1 },
      "top_terminal_id": { "type": "string", "minLength": 1 },
      "bottom_terminal_id": { "type": "string", "minLength": 1 },
      "z0": { "type": "number", "exclusiveMinimum": 0.0, "default": 50.0, "description": "Source/transmission-line impedance [Ohm]" },
      "r_series": { "type": "number", "minimum": 0.0, "default": 0.0, "description": "Series lead/contact resistance [Ohm] (0 for ideal 4T)" },
      "r_shunt": { "type": ["number", "null"], "exclusiveMinimum": 0.0, "default": null, "description": "Parallel Si-substrate/pad shunt resistance [Ohm]; null = open circuit" },
      "c_pad": { "type": "number", "minimum": 0.0, "default": 0.0, "description": "Parallel contact-pad capacitance [F]" },
      "l_field_line": { "type": "number", "minimum": 0.0, "default": 0.0, "description": "Integrated field-line self-inductance [H]" },
      "bias_tee_c": { "type": ["number", "null"], "exclusiveMinimum": 0.0, "description": "RF-branch blocking capacitance [F]" },
      "bias_tee_l": { "type": ["number", "null"], "exclusiveMinimum": 0.0, "description": "DC-branch RF choke inductance [H]" },
      "r_load": { "type": ["number", "null"], "exclusiveMinimum": 0.0, "description": "DC energy-harvesting load resistance [Ohm]; null = open-circuit voltmeter" },
      "dc_bias_current": { "type": "number", "default": 0.0, "description": "Signed DC current source [A] (mutually exclusive with non-null dc_bias_voltage)" },
      "dc_bias_voltage": { "type": ["number", "null"], "default": null, "description": "Signed DC voltage source [V]" },
      "dc_envelope": { "type": ["object", "null"], "description": "Optional canonical TimeEnvelope multiplying DC bias" },
      "rf_power_dbm": { "type": ["number", "null"], "description": "Available incident RF power P_inc [dBm]" },
      "rf_frequency_hz": { "type": ["number", "null"], "minimum": 0.0, "description": "RF carrier frequency [Hz]" },
      "rf_phase_rad": { "type": "number", "default": 0.0 },
      "field_line_drive": {
        "type": ["object", "null"],
        "description": "Reference to SolvedAntennaDrive ID + optional independent TimeEnvelope (forbidden to set independent envelope when topology == series_rectenna)"
      },
      "enabled": { "type": "boolean" }
    }
  }
}
```

### 3.5 Extended Sweep Stages (`1040`)

```json
{
  "IvSweepStageIR": {
    "type": "object",
    "required": ["kind", "schema_version", "circuit_id", "mode", "schedule", "settle_policy", "stop_on_breakdown_ratio", "record_per_layer_magnetization"],
    "properties": {
      "kind": { "const": "iv_sweep" },
      "schema_version": { "const": "mtj_iv_sweep_stage.v1" },
      "circuit_id": { "type": "string", "minLength": 1 },
      "mode": { "enum": ["voltage", "current"] },
      "schedule": { "type": "array", "items": { "type": "number" }, "minItems": 1, "description": "Ordered sweep points in V (voltage mode) or A (current mode)" },
      "settle_policy": { "const": "damped_llg_steady_state" },
      "stop_on_breakdown_ratio": { "type": "number", "exclusiveMinimum": 0.0, "default": 1.0, "description": "Abort sweep when |Delta_Phi|/V_bd >= stop_on_breakdown_ratio" },
      "record_per_layer_magnetization": { "type": "boolean", "default": true }
    }
  },
  "BiasCurrentSweepStageIR": {
    "type": "object",
    "required": ["kind", "schema_version", "circuit_id", "currents_a", "transient_discard_s", "window_duration_s", "record_psd", "record_vortex_core"],
    "properties": {
      "kind": { "const": "bias_current_sweep" },
      "schema_version": { "const": "mtj_bias_current_sweep_stage.v1" },
      "circuit_id": { "type": "string", "minLength": 1 },
      "currents_a": { "type": "array", "items": { "type": "number" }, "minItems": 1 },
      "transient_discard_s": { "type": "number", "minimum": 0.0 },
      "window_duration_s": { "type": "number", "exclusiveMinimum": 0.0 },
      "record_psd": { "type": "boolean", "default": true },
      "record_vortex_core": { "type": "boolean", "default": true }
    }
  },
  "RfFrequencySweepStageIR": {
    "type": "object",
    "required": ["kind", "schema_version", "circuit_id", "frequencies_hz", "rf_power_dbm", "transient_cycles", "average_cycles", "lockin_demodulation", "record_spatial_fft_snapshots"],
    "properties": {
      "kind": { "const": "rf_frequency_sweep" },
      "schema_version": { "const": "mtj_rf_frequency_sweep_stage.v1" },
      "circuit_id": { "type": "string", "minLength": 1 },
      "frequencies_hz": { "type": "array", "items": { "type": "number", "exclusiveMinimum": 0.0 }, "minItems": 1 },
      "rf_power_dbm": {
        "oneOf": [
          { "type": "number" },
          { "type": "array", "items": { "type": "number" }, "minItems": 1 }
        ],
        "description": "Single RF power [dBm] or ordered power-sweep list [dBm]"
      },
      "field_vector_T": { "type": ["array", "null"], "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Single bias field [T] (mutually exclusive with field_schedule_t)" },
      "field_schedule_t": { "type": ["array", "null"], "items": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }, "minItems": 1, "description": "Optional multi-field schedule [T]" },
      "dc_bias_current": { "type": "number", "default": 0.0, "description": "Optional concurrent DC bias current [A]" },
      "transient_cycles": { "type": "integer", "minimum": 1, "default": 10 },
      "average_cycles": { "type": "integer", "minimum": 1, "default": 10 },
      "lockin_demodulation": { "type": "boolean", "default": true },
      "record_spatial_fft_snapshots": { "type": "boolean", "default": false }
    }
  },
  "HysteresisSweepStageExtensionIR": {
    "type": "object",
    "properties": {
      "record_electrical": { "type": "boolean", "default": false },
      "per_layer_magnetization": { "type": "boolean", "default": false },
      "dc_bias_current": { "type": "number", "default": 0.0, "description": "Signed DC bias [A]; requires damped_llg settle when nonzero" },
      "circuit_id": { "type": ["string", "null"], "default": null, "description": "Required when record_electrical is true or dc_bias_current != 0" }
    }
  }
}
```

---

## 4. Normative Identifier Registry Extension (Extends `spin-transport-runtime-contract-v1.md` §8.1)

Every resolved MTJ plan MUST report all applicable identifiers by category without cross-category reuse:

| Category | New Canonical MTJ Identifiers |
|---|---|
| **formula** | `interlayer_exchange_bilinear_biquadratic.fullmag.v1`; `exchange_bias_unidirectional.fullmag.v1`; `exchange_bias_rotatable_af.fullmag.v1`; `interfacial_pma_vcma.fullmag.v1`; `tunnel_barrier_bdr_torkance.fullmag.v1`; `mtj_circuit_lumped_dae.fullmag.v1`; `mtj_spin_diode_lockin.fullmag.v1` |
| **operator** | `fdm_interlayer_face_pair.v1`; `fem_interlayer_interior_face.v1`; `fdm_charge_multilayer_fv_tunnel.v1`; `fem_charge_tunnel_broken_h1_robin.v1`; `fem_charge_tunnel_volumetric_sigma.v1`; `fdm_mtj_interface_stt_flux.v1`; `fem_mtj_interface_stt_flux.v1`; `mtj_multi_source_oersted_superposition.v1`; `mtj_lockin_cycle_demodulator.v1`; `vortex_core_subpixel_polarity_chirality.v1`; `vortex_core_local_energy_aperture.v1` |
| **realization** | `mtj_tier1_ohm_robin_tunnel.v1`; `mtj_tier2_valet_fert_broken_h1.v1`; `mtj_tier2_fiorentini_volumetric_sigma.v1`; `mtj_circuit_4t_kelvin.v1`; `mtj_circuit_2t_independent_fl.v1`; `mtj_circuit_series_rectenna.v1` |
| **engine** | `fdm_multilayer_charge_tunnel_cg_cpu_v1`; `fdm_multilayer_charge_tunnel_cg_cuda_v1`; `fem_charge_tunnel_robin_hypre_cpu_v1`; `fem_charge_tunnel_robin_hypre_cuda_v1`; `fem_charge_tunnel_robin_cudss_cuda_v1`; `mtj_circuit_stage_dae_cpu_v1`; `mtj_circuit_stage_dae_cuda_v1` |
| **residual** | `tunnel_interface_flux_balance_l2.v1`; `circuit_kcl_kvl_residual.v1` |
| **refresh_policy** | `mtj_refresh_per_rk_stage.v1`; `mtj_refresh_unit_bias_linear_scaling.v1`; `mtj_refresh_magnetization_threshold.v1` |

---

## 5. Native C/C++ ABI Structs and Thin-`Context` Ownership Boundaries

### 5.1 Common Self-Describing ABI Prefix & Opaque Handle Discipline

Every MTJ ABI record MUST begin with the exact 32-byte `alignas(8)` little-endian prefix frozen in `spin-transport-runtime-contract-v1.md` §13.4 (`abi_version=1`, `struct_version=1`, `struct_size >= MIN_SIZE_V1`, `reserved_flags=0`, `required_features`, `reserved0=0`) and use exact-width `stdint.h` integers and IEEE-754 `double` floats. Opaque handles (`fullmag_mtj_transport_handle_v1`, `fullmag_mtj_circuit_handle_v1`) are 4×`uint64_t` capability tokens (`registry_cookie, slot, generation, type_tag`) backed by a tombstoned process-local registry.

```c
#pragma once
#include <stdalign.h>
#include <stdint.h>

typedef struct fullmag_abi_prefix_v1 {
    alignas(8) uint32_t abi_version; /* 1 (enforces 8-byte alignment in C11 & C++17) */
    uint32_t struct_version;         /* 1 */
    uint32_t struct_size;            /* >= MIN_SIZE_V1 */
    uint32_t reserved_flags;         /* must be 0 */
    uint64_t required_features;      /* bitmask of FULLMAG_MTJ_FEAT_* */
    uint64_t reserved0;              /* must be 0 */
} fullmag_abi_prefix_v1;             /* 32 bytes, alignof == 8 */

typedef uint64_t fullmag_mtj_feature_bits_v1;
#define FULLMAG_MTJ_FEAT_STRICT_RESIDENCY     (1ULL << 0)
#define FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE  (1ULL << 1)
#define FULLMAG_MTJ_FEAT_EXCHANGE_BIAS        (1ULL << 2)
#define FULLMAG_MTJ_FEAT_IPMA_VCMA            (1ULL << 3)
#define FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN (1ULL << 4)
#define FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT       (1ULL << 5)
#define FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE (1ULL << 6)
#define FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER  (1ULL << 7)
#define FULLMAG_MTJ_FEAT_VORONOI_GRANULAR     (1ULL << 8)
#define FULLMAG_MTJ_FEAT_CHECKPOINT_V1        (1ULL << 9)
#define FULLMAG_MTJ_KNOWN_FEATURES_V1         ((1ULL << 10) - 1ULL)

typedef struct fullmag_mtj_interlayer_exchange_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t pair_count;
    uint32_t pointer_space;     /* host_read_only | device_read_only */
    uint64_t reserved1;         /* must be 0 */
    const uint32_t *lower_cell_or_node_ids;
    const uint32_t *upper_cell_or_node_ids;
    const double   *face_area_m2;
    double          j1_j_per_m2; /* J1 < 0 AFM, J1 > 0 FM */
    double          j2_j_per_m2; /* J2 < 0 favors 90 deg */
} fullmag_mtj_interlayer_exchange_desc_v1; /* MIN_SIZE_V1 = 88 */

typedef struct fullmag_mtj_exchange_bias_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t af_model;          /* 0=static_unidirectional, 1=mauri_domain_wall, 2=granular_thermal_af */
    uint32_t face_count;
    uint32_t pointer_space;     /* host_read_only | device_read_only */
    uint32_t reserved1;         /* must be 0 */
    double   j_eb_j_per_m2;
    double   k_rot_j_per_m2;
    double   direction_unit[3];
    double   af_thickness_m;
    double   af_anisotropy_j_per_m3;
    const uint32_t *target_cell_or_node_ids;
    const double   *face_area_m2;
} fullmag_mtj_exchange_bias_desc_v1; /* MIN_SIZE_V1 = 120 */

typedef struct fullmag_mtj_interfacial_anisotropy_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t face_count;
    uint32_t vcma_enabled;      /* 0 or 1 */
    uint32_t pointer_space;     /* host_read_only | device_read_only */
    uint32_t reserved1;         /* must be 0 */
    double   k_s_j_per_m2;
    double   vcma_xi_j_per_v_m;
    double   barrier_thickness_m;
    double   normal_unit[3];
    const uint32_t *target_cell_or_node_ids;
    const double   *face_area_m2;
} fullmag_mtj_interfacial_anisotropy_desc_v1; /* MIN_SIZE_V1 = 112 */

typedef struct fullmag_mtj_tunnel_barrier_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t barrier_formulation; /* 0=broken_h1_robin (2A), 1=volumetric_effective_sigma (2B) */
    uint32_t refresh_mode;        /* 0=per_rk_stage, 1=unit_bias_linear, 2=mag_threshold */
    uint32_t reaction_on_reference; /* 0 or 1 */
    uint32_t breakdown_policy;    /* 0=abort_stage, 1=warn_and_record */
    double   g_p_s_per_m2;
    double   g_ap_s_per_m2;
    double   v_half_v;            /* 0.0 => disabled */
    double   bdr_c1_p_per_v;
    double   bdr_c2_p_per_v2;
    double   bdr_c1_ap_per_v;
    double   bdr_c2_ap_per_v2;
    double   torkance_dl_a1;
    double   torkance_dl_a2;
    double   torkance_fl_b0;
    double   torkance_fl_b1;
    double   torkance_fl_b2;
    double   v_breakdown_v;
    double   refresh_epsilon_m;
    double   stack_normal_unit[3]; /* RL (minus) -> FL (plus) */
} fullmag_mtj_tunnel_barrier_desc_v1; /* MIN_SIZE_V1 = 184 */

typedef struct fullmag_mtj_circuit_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t topology;            /* 0=four_terminal, 1=two_terminal_with_fl, 2=series_rectenna */
    uint32_t dc_source_kind;      /* 0=none, 1=current, 2=voltage */
    uint32_t rf_enabled;          /* 0 or 1 */
    uint32_t has_r_load;          /* 0=open voltmeter, 1=finite R_load */
    double   z0_ohm;
    double   r_series_ohm;
    double   r_shunt_ohm;         /* 0.0 => open circuit (null in IR) */
    double   c_pad_f;
    double   l_field_line_h;
    double   bias_tee_c_f;        /* 0.0 => ideal DC/RF split */
    double   bias_tee_l_h;
    double   r_load_ohm;
    double   dc_bias_si;          /* A or V per dc_source_kind */
    double   rf_v_th_peak_v;      /* sqrt(8 * Z0 * P_inc) */
    double   rf_frequency_hz;
    double   rf_phase_rad;
} fullmag_mtj_circuit_desc_v1; /* MIN_SIZE_V1 = 144 */

typedef struct fullmag_mtj_circuit_stage_state_v1 {
    fullmag_abi_prefix_v1 prefix;
    double time_s;
    double v_c_pad_v;
    double v_c_bias_tee_v;
    double i_l_bias_tee_a;
    double i_l_field_line_a;
    double v_mtj_v;
    double i_mtj_a;
    double i_field_line_a;
    double r_mtj_ohm;
    double g_mtj_s;
    double max_barrier_voltage_v;
    double lockin_v_dc_acc;
    double lockin_in_phase_acc;
    double lockin_quad_acc;
    double lockin_weight_s;
} fullmag_mtj_circuit_stage_state_v1; /* MIN_SIZE_V1 = 152 */

typedef struct fullmag_mtj_electrical_observables_v1 {
    fullmag_abi_prefix_v1 prefix;
    double time_s;
    double mtj_resistance_ohm;
    double mtj_conductance_s;
    double mtj_voltage_v;
    double mtj_current_a;
    double mtj_tmr_ratio;
    double mtj_joule_power_w;
    double mtj_breakdown_ratio;
    double spin_diode_rectified_voltage_v;
    double spin_diode_in_phase_v;
    double spin_diode_quadrature_v;
    double spin_diode_sensitivity_v_per_w;
} fullmag_mtj_electrical_observables_v1; /* MIN_SIZE_V1 = 128 */

typedef struct fullmag_vortex_core_state_v1 {
    fullmag_abi_prefix_v1 prefix;
    double  time_s;
    double  x_core_m;
    double  y_core_m;
    double  core_radius_m;        /* fitted core radius r_core [m] */
    double  core_local_energy_j;  /* moving-aperture E_core over r_ap [J] */
    int32_t polarity;             /* +1 or -1, 0 if no vortex */
    int32_t chirality;            /* +1 (CW from bottom) or -1, 0 if no vortex */
} fullmag_vortex_core_state_v1; /* MIN_SIZE_V1 = 80 */
```

### 5.2 Strict Thin-`Context` & Native Module Ownership Table

Per `docs/architecture/backend-golden-masterplan.md` and `fem-native-backend-architecture`:
- **`backends/fem/include/context.hpp::Context`:** MAY add **only** the following five typed opaque runtime-state handles:
  - `InterlayerExchangeRuntimeState interlayer_exchange{};`
  - `ExchangeBiasRuntimeState exchange_bias{};`
  - `InterfacialAnisotropyRuntimeState interfacial_anisotropy{};`
  - `TunnelTransportRuntimeState tunnel_transport{};`
  - `ExternalCircuitRuntimeState external_circuit{};`
  Flat arrays, solver matrices, or physics formulas MUST NEVER be placed directly inside `Context`.
- **`backends/fem/src/mfem_bridge.cpp`:** MUST contain **zero** MTJ physics, assembly, or circuit logic.
- **Exact Native Ownership Map:**

| Subsystem | FDM CPU | FDM GPU | FEM CPU | FEM GPU |
|---|---|---|---|---|
| Interlayer Exchange ($J_1, J_2$) | `backends/fdm/cpu/interactions/interlayer_exchange.*` | `backends/fdm/gpu/cuda/interactions/interlayer_exchange.cu` | `backends/fem/cpu/mfem/interactions/interlayer_exchange.*` | `backends/fem/gpu/cuda/interactions/interlayer_exchange_kernels.cu` |
| Exchange Bias (Static + AF) | `backends/fdm/cpu/interactions/exchange_bias.*` | `backends/fdm/gpu/cuda/interactions/exchange_bias.cu` | `backends/fem/cpu/mfem/interactions/exchange_bias.*` | `backends/fem/gpu/cuda/interactions/exchange_bias_kernels.cu` |
| Interfacial PMA + VCMA | `backends/fdm/cpu/interactions/interfacial_anisotropy.*` | `backends/fdm/gpu/cuda/interactions/interfacial_anisotropy.cu` | `backends/fem/cpu/mfem/interactions/interfacial_anisotropy.*` | `backends/fem/gpu/cuda/interactions/interfacial_anisotropy_kernels.cu` |
| Tunnel Charge + Interfacial STT | `backends/fdm/cpu/transport/multilayer_tunnel_charge.*` | `backends/fdm/gpu/cuda/transport/charge/multilayer_tunnel_solver.cu` | `backends/fem/cpu/mfem/transport/tunnel_barrier_robin.*` | **NEW** `backends/fem/gpu/cuda/transport/tunnel_barrier_robin.cu` |
| External Circuit Stage DAE | `backends/fdm/core/circuit_network.*` (+ Rust ref `crates/fullmag-engine/src/circuit/`) | `backends/fdm/core/circuit_network_cuda.cuh` | `backends/fem/core/circuit_network.*` | `backends/fem/core/circuit_network_cuda.cuh` |
| Online MTJ & Vortex Observables | `backends/fdm/core/mtj_observables.*` | `backends/fdm/gpu/cuda/observables/mtj_observables.cu` | `backends/fem/cpu/mfem/observables/mtj_observables.*` | `backends/fem/gpu/cuda/observables/mtj_observables.cu` |

---

## 6. Stage Coupling, Refresh Policy, Acceptance, Breakdown, and Atomic Rollback

1. **Per-RK-Stage Evaluation Order (default `refresh_mode = "per_rk_stage"`):**
   - At RK stage $k$ with provisional magnetization $\mathbf{m}^{(k)}$ and stage time $t_k$:
     1. Compute local interface angles $\cos\theta_f = \mathbf{m}_{\mathrm{FL},f}^{(k)}\cdot\mathbf{m}_{\mathrm{RL},f}^{(k)}$ on every MgO barrier face $f$.
     2. Solve the coupled barrier charge + native circuit DAE system (`circuit_network`) to obtain exact stage terminal quantities $(V_{\mathrm{mtj}}^{(k)}, I_{\mathrm{mtj}}^{(k)}, I_{\mathrm{FL}}^{(k)})$, barrier drops $\Delta\Phi_f^{(k)}$, and 3D pillar current $\mathbf{J}_c^{(k)}(\mathbf{r})$ satisfying both algebraic and physical residual gates (`tunnel_interface_flux_balance_l2.v1 <= 1e-10` FP64, `circuit_kcl_kvl_residual.v1 <= 1e-12`).
     3. Check dielectric breakdown: compute $\rho_{\mathrm{bd}}^{(k)} = \max_f |\Delta\Phi_f^{(k)}| / V_{\mathrm{bd}}$. If $\rho_{\mathrm{bd}}^{(k)} \ge 1.0$ and `breakdown_policy == "abort_stage"`, reject the step, roll back state atomically, emit terminal diagnostic `mtj_barrier_breakdown_exceeded`, and record exact peak location and time in provenance.
     4. Evaluate interfacial VCMA $\Delta K_s(\Delta\Phi_f^{(k)})$, interfacial DL/FL STT Gilbert sources $\mathbf{T}_{\mathrm{FL},G}^{(k)}$ and (if `reaction_on_reference=true`) $\mathbf{T}_{\mathrm{RL},G}^{(k)}$, pillar Oersted $\mathbf{H}_{\mathrm{oe}}[\mathbf{J}_c^{(k)}]$, and elevated field-line $\mathbf{H}_{\mathrm{FL}}^{(k)} = I_{\mathrm{FL}}^{(k)}\mathbf{h}_{\mathrm{FL}}(\mathbf{r})$.
     5. Combine all effective fields $\mathbf{H}_{\mathrm{eff}}^{(k)}$ and apply the single Gilbert conversion to all direct torque sources to form $\dot{\mathbf{m}}^{(k)}$.
2. **Atomic Rollback:** Before each trial step, the integrator snapshots `(m, m_AF, Phi, J_c, mu_s, H_oe, H_FL, circuit_stage_state, lockin_acc, refresh_ref_m, rng_state, cache_keys, revisions)`. Any adaptive step rejection, linear/nonlinear solve failure, non-finite value, residency violation, or breakdown abort reverts the entire tuple atomically; provisional scratch buffers MUST NEVER become observable accepted state.
3. **Strict GPU Residency Invariant:** On forced GPU lanes (`FDM GPU`, `FEM GPU`), all vectors (`m`, `Phi`, `J_c`, `H_oe`, `H_FL`, interface pairs, Voronoi fields) and the circuit stage DAE execute on device. Per-stage vector H2D/D2H copies or CPU solves abort immediately with `mtj_strict_gpu_residency_violation`. Allowed host readbacks are bounded scalar convergence/breakdown flags and configured table/checkpoint cadences only.

---

## 7. Checkpoint and Restart Contract

An accepted MTJ checkpoint (`mtj_checkpoint.v1`) MUST store:
- committed magnetization $\mathbf{m}$ across all magnetic layers/subdomains and optional rotatable AF sublattice state $\mathbf{m}_{\mathrm{AF}}$;
- simulation time $t$, outer step counter, adaptive $\Delta t$, and RK/IMEX history vectors;
- exact `fullmag_mtj_circuit_stage_state_v1` reactive states $(V_{C_p}, V_{C_{\mathrm{bt}}}, I_{L_{\mathrm{bt}}}, I_{L_{\mathrm{FL}}})$ and active lock-in accumulators (`lockin_v_dc_acc`, `lockin_in_phase_acc`, `lockin_quad_acc`, `lockin_weight_s`);
- last accepted barrier potential $\Phi$, current $\mathbf{J}_c$, optional Tier-2 $\boldsymbol{\mu}_s$, and `refresh_ref_m` reference state when `refresh_mode == "magnetization_threshold"`;
- Voronoi realization digest (`voronoi_realization_sha256`), thermal RNG counter/seed state, and all formula/operator/realization/engine IDs;
- complete `requested` vs `resolved` execution provenance (discretization, device, precision, execution mode, barrier formulation, refresh mode).

Restore validates schema, `ProblemIR`/ABI digest, mesh/layer topology (`mixed_certificate_v3` or multilayer grid digest), formula versions, precision, and lane identity **before** allocating mutable state. Any mismatch fails closed with `checkpoint_incompatible`. Restart MUST reproduce an uninterrupted run bitwise on deterministic CPU/GPU lanes (and within documented stochastic/reduction tolerances otherwise).

---

## 8. Planner Legality and Fail-Closed Error Code Registry

Every unsupported combination MUST fail closed in `crates/fullmag-plan/` with a stable machine-readable code and preserved `requested` intent:

| Error Code | Trigger Condition |
|---|---|
| `mtj_tunnel_barrier_unsupported_lane` | `TunnelBarrierInterface` requested on a lane/precision not yet qualified in `capability-matrix-v0.md`. |
| `mtj_broken_h1_unimplemented` | FEM `barrier_formulation="broken_h1_robin"` or Tier-2 mixing/SML requested before Milestone 2/3 broken-$H^1$ realization lands. |
| `mtj_volumetric_sigma_missing_thickness` | `barrier_formulation="volumetric_effective_sigma"` authored without `barrier_thickness_m > 0` or without a meshed barrier subdomain. |
| `mtj_tunnel_conductance_conflict` | Both `(ra_p, tmr_0)` and `(g_p, g_ap)` specified with inconsistent values, or neither pair supplied. |
| `mtj_multilayer_fdm_feature_unqualified` | Multilayer FDM requests an interaction (couplings, STT, Oersted, thermal, Voronoi) not yet unlocked on the requested CPU/GPU lane. |
| `mtj_mixed_certificate_v3_required` | FEM touching multi-layer stack with sharp $M_s$ jumps or zero-thickness interface markers lacks a valid `mixed_layer_topology_certificate.v3`. |
| `mtj_circuit_topology_mismatch` | `series_rectenna` authored without a bound `SolvedAntennaDrive`, or with an independent field-line `TimeEnvelope`, or `four_terminal` with nonzero `r_series` conflict. |
| `mtj_circuit_duplicate_terminal_drive` | `ExternalCircuit` authored concurrently with conflicting standalone `VoltageElectrode` / `NormalCurrentElectrode` or simultaneous nonzero `dc_bias_current` and non-null `dc_bias_voltage`. |
| `mtj_unit_bias_scaling_nonlinear_forbidden` | `refresh_mode="unit_bias_linear_scaling"` combined with nonzero BDR coefficients (`c1, c2 != 0`), finite `v_half`, or nonlinear circuit elements. |
| `mtj_refresh_epsilon_missing` | `refresh_mode="magnetization_threshold"` authored without `refresh_epsilon_m > 0`. |
| `mtj_voronoi_sampled_field_unsupported` | `fm.fields.voronoi` or `Sampled` `Ku1`/`AnisotropyAxis` requested on a lane prior to Milestone 3 qualification. |
| `mtj_relaxation_nonconservative_stt_forbidden` | Non-conservative STT or nonzero DC bias current active inside `add_relax` / `add_minimize` (`validate_conservative_relaxation`). |
| `mtj_hysteresis_nonconservative_bias` | Nonzero `dc_bias_current` in `add_hysteresis_sweep` paired with a conservative energy-minimizer settle policy instead of `damped_llg`. |
| `mtj_forced_gpu_fallback_forbidden` | Forced `device="gpu"` requested for an MTJ capability whose CUDA realization is absent or unavailable; CPU fallback is strictly forbidden. |
| `mtj_strict_gpu_residency_violation` | Runtime detects prohibited per-stage H2D/D2H vector copy or host solve during strict GPU execution. |
| `mtj_barrier_breakdown_exceeded` | Runtime stage detects $\max_f |\Delta\Phi_f| / V_{\mathrm{bd}} \ge 1.0$ under `breakdown_policy="abort_stage"`. |
| `mtj_incompatible_abi` | Native C ABI prefix fails version, `MIN_SIZE_V1`, endianness, reserved-zero, or unknown `required_features` validation. |

---

## 9. Canonical `QuantityId` Extensions, Binary Codecs, and Artifact Manifests

### 9.1 Stable `QuantityId` Additions (`crates/fullmag-quantities/src/id.rs`)

| Rust `QuantityId` Variant | Canonical String ID | Shape | SI Unit | Storage Carrier |
|---|---|---|---|---|
| `MtjResistance` | `mtj_resistance` | scalar | $\Omega$ | `scalars.csv` / Zarr |
| `MtjConductance` | `mtj_conductance` | scalar | $\mathrm{S}$ | `scalars.csv` / Zarr |
| `MtjVoltage` | `mtj_voltage` | scalar | $\mathrm{V}$ | `scalars.csv` / Zarr |
| `MtjCurrent` | `mtj_current` | scalar | $\mathrm{A}$ | `scalars.csv` / Zarr |
| `MtjTmr` | `mtj_tmr` | scalar | $1$ | `scalars.csv` / Zarr |
| `MtjJoulePower` | `mtj_joule_power` | scalar | $\mathrm{W}$ | `scalars.csv` / Zarr |
| `MtjBreakdownRatio` | `mtj_breakdown_ratio` | scalar | $1$ | `scalars.csv` / Zarr |
| `SpinDiodeRectifiedVoltage` | `spin_diode_rectified_voltage` | scalar | $\mathrm{V}$ | sweep Zarr / `scalars.csv` |
| `SpinDiodeInPhase` | `spin_diode_in_phase` | scalar | $\mathrm{V}$ | sweep Zarr / `scalars.csv` |
| `SpinDiodeQuadrature` | `spin_diode_quadrature` | scalar | $\mathrm{V}$ | sweep Zarr / `scalars.csv` |
| `SpinDiodeSensitivity` | `spin_diode_sensitivity` | scalar | $\mathrm{V\,W^{-1}}$ | sweep Zarr / `scalars.csv` |
| `VortexCoreState` | `vortex_core_state` | 5-tuple `(x_m, y_m, P, C, core_radius_m)` (fitted core radius $r_{\mathrm{core}}$) | `m, m, 1, 1, m` | `scalars.csv` / Zarr |
| `VortexCoreLocalEnergy` | `vortex_core_local_energy` | scalar (moving-aperture integral over $|\mathbf{r}_\perp-\mathbf{r}_c|\le r_{\mathrm{ap}}$, default `aperture_radius` $r_{\mathrm{ap}} = 16\;\mathrm{nm}$) | $\mathrm{J}$ | `scalars.csv` / Zarr |

### 9.2 Artifact Manifests and Zarr / FMVP Data Plane

- **`mtj_sweep_manifest.v1`:** Thin JSON manifest referencing Zarr/FMVP bulk children (`hysteresis.zarr`, `iv_sweep.zarr`, `spin_diode_sweep.zarr`, `spatial_fft_modes.fmvp`). Records `requested` vs `resolved` execution, `mtj_schema_version`, all §4 identifier categories, circuit topology, barrier formulation, refresh cadence statistics, peak `mtj_breakdown_ratio`, transfer audit, and SHA-256 digests of child artifacts.
- **Spatial FFT mode maps (`compute_spatial_fft_mode_map`):** Published on the FMVP binary data plane (`n_comp=2` per target frequency bin: `[amplitude_rad_or_1, phase_rad]`, with metadata `frequency_hz`, `window_function`, `source_component`, `layer_object_id`). Thin JSON manifests MUST NEVER inline heavy 2D/3D arrays.

---

## 10. Control Room Resource-First API v2 and `mtj-authoring-parameter-parity-v1.json`

### 10.1 Resource Routes and Revision Discipline

Following `docs/specs/resource-first-control-room-api-v2.md` and `resource-first-api-check`:

```text
GET/POST          /v2/sessions/current/model/tunnel-barriers
GET/PATCH/DELETE  /v2/sessions/current/model/tunnel-barriers/{id}
GET/POST          /v2/sessions/current/model/exchange-bias-interfaces
GET/PATCH/DELETE  /v2/sessions/current/model/exchange-bias-interfaces/{id}
GET/POST          /v2/sessions/current/model/interfacial-anisotropies
GET/PATCH/DELETE  /v2/sessions/current/model/interfacial-anisotropies/{id}
GET/POST          /v2/sessions/current/model/external-circuits
GET/PATCH/DELETE  /v2/sessions/current/model/external-circuits/{id}
POST              /v2/sessions/current/model/mtj-validation
GET               /v2/sessions/current/analysis/iv-sweep/{stage_id}
GET               /v2/sessions/current/analysis/rf-frequency-sweep/{stage_id}
```

- All mutations require `base_revision` and return `409 revision_conflict` on stale drafts.
- `POST /v2/sessions/current/model/mtj-validation` clones `SceneDocument` without mutating any revision and invokes Rust `validate_scene_document` + planner legality to return `{valid, issues, capability_status, requested_lane, resolved_lane}`.
- `status.capabilities.mtj_authoring` is the sole active-session UI gating source; `/v2/sessions/current/events/ws` emits lightweight revision/completion invalidations only.
- Generated client artifacts live exclusively in `apps/control-room/src/kernel/api/generated/` via `pnpm --dir apps/control-room generate:api`; React components never call `fetch()` directly and render all MTJ controls inside the unified Inspector and single shared viewport.

### 10.2 Normative Parity Specification (`docs/specs/mtj-authoring-parameter-parity-v1.json`)

Mirrors `docs/specs/spin-transport-authoring-parameter-parity-v1.json` with `schema_version: "mtj_authoring_parameter_parity.v1"`. All entries begin as `"status": "declared_unsupported"`, `"round_trip": "preserve_and_reject"` until their milestone lands and passes browser CDP + managed runtime gates:

```json
{
  "schema_version": "mtj_authoring_parameter_parity.v1",
  "families": [
    "interlayer_exchange",
    "exchange_bias",
    "interfacial_anisotropy",
    "voronoi_granular",
    "tunnel_barrier",
    "external_circuit",
    "mtj_sweeps"
  ],
  "parameters": [
    {"id":"iec.j1","family":"interlayer_exchange","variant":"bilinear_biquadratic","python_path":"InterlayerExchangeCoupling.J1","ir_path":"J1","ui_field":"j1","unit":"J/m^2","kind":"signed_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_multilayer_fdm_feature_unqualified"},
    {"id":"iec.j2","family":"interlayer_exchange","variant":"bilinear_biquadratic","python_path":"InterlayerExchangeCoupling.J2","ir_path":"J2","ui_field":"j2","unit":"J/m^2","kind":"signed_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_multilayer_fdm_feature_unqualified"},
    {"id":"iec.surface_selector","family":"interlayer_exchange","variant":"bilinear_biquadratic","python_path":"InterlayerExchangeCoupling.surface_selector","ir_path":"surface_selector","ui_field":"surfaceSelector","unit":"1","kind":"surface_selector","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_multilayer_fdm_feature_unqualified"},
    {"id":"eb.j_eb","family":"exchange_bias","variant":"interfacial","python_path":"ExchangeBiasInterface.J_eb","ir_path":"J_eb","ui_field":"jEb","unit":"J/m^2","kind":"nonnegative_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_multilayer_fdm_feature_unqualified"},
    {"id":"eb.k_rot","family":"exchange_bias","variant":"interfacial","python_path":"ExchangeBiasInterface.K_rot","ir_path":"K_rot","ui_field":"kRot","unit":"J/m^2","kind":"nonnegative_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_multilayer_fdm_feature_unqualified"},
    {"id":"eb.af_model","family":"exchange_bias","variant":"interfacial","python_path":"ExchangeBiasInterface.af_model","ir_path":"af_model","ui_field":"afModel","unit":"1","kind":"enum","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_multilayer_fdm_feature_unqualified"},
    {"id":"ipma.k_s","family":"interfacial_anisotropy","variant":"pma_vcma","python_path":"InterfacialAnisotropy.K_s","ir_path":"K_s","ui_field":"kS","unit":"J/m^2","kind":"signed_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_multilayer_fdm_feature_unqualified"},
    {"id":"ipma.vcma_xi","family":"interfacial_anisotropy","variant":"pma_vcma","python_path":"InterfacialAnisotropy.vcma_xi","ir_path":"vcma_xi","ui_field":"vcmaXi","unit":"J/(V m)","kind":"signed_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_multilayer_fdm_feature_unqualified"},
    {"id":"voronoi.grain_size","family":"voronoi_granular","variant":"voronoi","python_path":"fm.fields.voronoi.grain_size","ir_path":"grain_size","ui_field":"grainSize","unit":"m","kind":"positive_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_voronoi_sampled_field_unsupported"},
    {"id":"voronoi.gb_exchange_scale","family":"voronoi_granular","variant":"voronoi","python_path":"fm.fields.voronoi.gb_exchange_scale","ir_path":"gb_exchange_scale","ui_field":"gbExchangeScale","unit":"1","kind":"bounded_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_voronoi_sampled_field_unsupported"},
    {"id":"tunnel.ra_p","family":"tunnel_barrier","variant":"bdr_torkance","python_path":"TunnelBarrierInterface.ra_p","ir_path":"ra_p","ui_field":"raP","unit":"Ohm m^2","kind":"positive_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_tunnel_barrier_unsupported_lane"},
    {"id":"tunnel.tmr_0","family":"tunnel_barrier","variant":"bdr_torkance","python_path":"TunnelBarrierInterface.tmr_0","ir_path":"tmr_0","ui_field":"tmr0","unit":"1","kind":"nonnegative_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_tunnel_barrier_unsupported_lane"},
    {"id":"tunnel.v_half","family":"tunnel_barrier","variant":"bdr_torkance","python_path":"TunnelBarrierInterface.v_half","ir_path":"v_half","ui_field":"vHalf","unit":"V","kind":"optional_positive_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_tunnel_barrier_unsupported_lane"},
    {"id":"tunnel.v_breakdown","family":"tunnel_barrier","variant":"bdr_torkance","python_path":"TunnelBarrierInterface.v_breakdown","ir_path":"v_breakdown","ui_field":"vBreakdown","unit":"V","kind":"positive_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_tunnel_barrier_unsupported_lane"},
    {"id":"tunnel.refresh_mode","family":"tunnel_barrier","variant":"bdr_torkance","python_path":"TunnelBarrierInterface.refresh_mode","ir_path":"refresh_mode","ui_field":"refreshMode","unit":"1","kind":"enum","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_tunnel_barrier_unsupported_lane"},
    {"id":"tunnel.barrier_formulation","family":"tunnel_barrier","variant":"bdr_torkance","python_path":"TunnelBarrierInterface.barrier_formulation","ir_path":"barrier_formulation","ui_field":"barrierFormulation","unit":"1","kind":"enum","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_broken_h1_unimplemented"},
    {"id":"tunnel.reaction_on_reference","family":"tunnel_barrier","variant":"bdr_torkance","python_path":"TunnelBarrierInterface.reaction_on_reference","ir_path":"reaction_on_reference","ui_field":"reactionOnReference","unit":"1","kind":"bool","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_tunnel_barrier_unsupported_lane"},
    {"id":"circuit.topology","family":"external_circuit","variant":"lumped_dae","python_path":"ExternalCircuit.topology","ir_path":"topology","ui_field":"topology","unit":"1","kind":"enum","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_circuit_topology_mismatch"},
    {"id":"circuit.z0","family":"external_circuit","variant":"lumped_dae","python_path":"ExternalCircuit.z0","ir_path":"z0","ui_field":"z0","unit":"Ohm","kind":"positive_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_tunnel_barrier_unsupported_lane"},
    {"id":"circuit.r_series","family":"external_circuit","variant":"lumped_dae","python_path":"ExternalCircuit.r_series","ir_path":"r_series","ui_field":"rSeries","unit":"Ohm","kind":"nonnegative_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_tunnel_barrier_unsupported_lane"},
    {"id":"circuit.rf_power_dbm","family":"external_circuit","variant":"lumped_dae","python_path":"ExternalCircuit.rf_power_dbm","ir_path":"rf_power_dbm","ui_field":"rfPowerDbm","unit":"dBm","kind":"optional_scalar","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_tunnel_barrier_unsupported_lane"},
    {"id":"sweep.hysteresis.record_electrical","family":"mtj_sweeps","variant":"hysteresis","python_path":"add_hysteresis_sweep.record_electrical","ir_path":"record_electrical","ui_field":"recordElectrical","unit":"1","kind":"bool","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_tunnel_barrier_unsupported_lane"},
    {"id":"sweep.iv","family":"mtj_sweeps","variant":"iv_sweep","python_path":"StudyStagesBuilder.add_iv_sweep","ir_path":"stages[*].iv_sweep","ui_field":"ivSweep","unit":"SI","kind":"stage","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_tunnel_barrier_unsupported_lane"},
    {"id":"sweep.rf_frequency","family":"mtj_sweeps","variant":"rf_frequency_sweep","python_path":"StudyStagesBuilder.add_rf_frequency_sweep","ir_path":"stages[*].rf_frequency_sweep","ui_field":"rfFrequencySweep","unit":"SI","kind":"stage","status":"declared_unsupported","round_trip":"preserve_and_reject","planner_error_class":"mtj_tunnel_barrier_unsupported_lane"}
  ]
}
```

---

## 11. Milestone 1 → Milestone 2 → Milestone 3 Implementation and Qualification Schedule

| Milestone | Target Lanes & Scope | Concrete Deliverables | Mandatory Exit Gates (INL `1050` Benchmarks & Managed Recipes) |
|---|---|---|---|
| **Milestone 1** | **Variable-$dz$ Multilayer FDM GPU & CPU** (extending `0421`) | Interlayer exchange ($J_1, J_2$), static/rotatable exchange bias, interfacial PMA/VCMA; variable-$dz$ FVM charge + MgO Robin $g(\theta, \Delta\Phi)$; interfacial dynamic-RL DL/FL STT + RL reaction; native stage-coupled `ExternalCircuit` DAE (`4T`, `2T+FL`, `series_rectenna`); multi-source Oersted (pillar + projected `0950` elevated field line); 13 `QuantityId` observables; electrical $R(H)$, `add_iv_sweep`, `add_rf_frequency_sweep`, `add_bias_current_sweep`, `compute_spatial_fft_mode_map`, `compute_core_local_energy`. | Managed Docker CUDA + CPU parity gates: `1050` **B1** (SAF spin-flop $+100\text{–}150$ / $-450\text{ mT}$), **B2** ($R(H_y)$ across $d = 200\text{–}1000\text{ nm}$), **B3** (gyrotropic $355\text{–}730\text{ MHz}$ + GHz 2D spatial FFT mode maps), **B4** (3-step chirality protocol + $\Delta V(H_y)=2V_{\mathrm{OFT}}$), **B6** (nonlinear $R(I)$, breakdown abort, series rectenna $V_{\mathrm{rec}}(f)$). Zero CPU fallback on GPU. |
| **Milestone 2** | **Swept-Prism FEM CPU & GPU** (full tapered geometry & modal parity) | Frustum `Cone` support in `_gmsh_swept.py`; `mixed_layer_topology_certificate.v3` (touching thin layers + sharp $M_s$ + zero-thickness markers); broken-$H^1$ subdomain-$P_1$ Robin charge solver (`Formulation 2A`) on FEM CPU (`backends/fem/cpu/mfem/transport/`) and **NEW** FEM GPU (`backends/fem/gpu/cuda/transport/`); FEM GPU Oersted + circuit-coupled `0950` field-line antenna; `Full2x2` linearized eigenmodes extended with RKKY, exchange bias, iPMA/VCMA, and linearized STT. | Managed container-backed MFEM CPU + CUDA/hypre-device/cuDSS gates: **B1–B4, B6** FEM CPU↔GPU parity AND **FDM↔FEM continuum convergence** on cylindrical and tapered `Cone` pillars; `Full2x2` modal frequencies match time-domain 2D spatial FFT peaks within $2\%$. |
| **Milestone 3** | **Tier-2 3D Valet–Fert + Tier-3 Disorder, Thermal & Control Room Parity** | Broken-$H^1$ mortar for full 3D $(\Phi, \boldsymbol{\mu}_s)$ Valet–Fert + $G^{\uparrow\downarrow}$ + SML (`0970`) on FEM CPU/GPU & multilayer FDM; optional Fiorentini `Formulation 2B` comparative reference; Voronoi granular generator (`fm.fields.voronoi`, `Sampled` `Ku1`/`AnisotropyAxis`, inter-grain `Aex`); close `CAP-THERM-GPU-001` + multilayer FDM thermal sLLG; full Control Room API v2 (`mtj-authoring-parameter-parity-v1.json`) + unified Inspector/charts/2D FFT overlays. | Managed gates: `1050` **B5** (granular pinning staircases, core-local $E_{\mathrm{core}}(r_{\mathrm{ap}}=16\;\mathrm{nm})$, $P_{\mathrm{rf}}^t$ scaling `NiFe` vs amorphous `CoFeSiB`); fluctuation-dissipation statistical thermal gate across all 4 lanes; `2A` vs `2B` tunnel-barrier benchmark parity; `pnpm --dir apps/control-room check:api-hygiene` + `typecheck` + `cargo test -p fullmag-api router_v2` + CDP contract smoke. |
