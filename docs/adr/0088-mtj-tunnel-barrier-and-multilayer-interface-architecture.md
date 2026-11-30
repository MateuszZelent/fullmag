# ADR 0088: MTJ tunnel-barrier discretization, multilayer interface architecture, and four-lane native backend ownership

- Status: proposed for implementation
- Date: 2026-11-28
- Complements: [ADR 0019](0019-spin-transport-and-prescribed-sot-semantics.md), [ADR 0024](0024-compositional-physics-object-model.md), [ADR 0032](0032-fdm-cpu-reference-backend.md), [ADR 0086](0086-explicit-opt-in-material-physics-activation.md)
- Physics contracts: [`docs/physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md`](../physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md), [`docs/physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md`](../physics/1020-mtj-tunnel-barrier-coupled-charge-spin-transport.md), [`docs/physics/0104-material-regions-parameter-fields-and-interface-couplings.md`](../physics/0104-material-regions-parameter-fields-and-interface-couplings.md), [`docs/physics/0421-fdm-multilayer-convolution-demag.md`](../physics/0421-fdm-multilayer-convolution-demag.md), [`docs/physics/0960-spin-torque-sign-units-and-prescribed-sot.md`](../physics/0960-spin-torque-sign-units-and-prescribed-sot.md), [`docs/physics/0970-spin-hall-drift-diffusion-transport.md`](../physics/0970-spin-hall-drift-diffusion-transport.md)
- Runtime & capability contracts: [`docs/specs/mtj-dynamics-runtime-contract-v1.md`](../specs/mtj-dynamics-runtime-contract-v1.md), [`docs/specs/spin-transport-runtime-contract-v1.md`](../specs/spin-transport-runtime-contract-v1.md), [`docs/specs/capability-matrix-v0.md`](../specs/capability-matrix-v0.md), [`docs/architecture/backend-golden-masterplan.md`](../architecture/backend-golden-masterplan.md)

## Context

Fullmag's target multilayer magnetic tunnel junction (MTJ) workload—anchored on INL Braga sample `VPW34-TJ8562` (`[5 Ta / 50 CuN]x2 / 5 Ta / 5 Ru / 6 IrMn / 2.0 CoFe30 / 0.825 Ru / 2.6 CoFe40B20 / MgO [8 Ohm·um^2] / 2.0 CoFe40B20 / 0.21 Ta / 80 CoFeSiB / 10 Ta / 7 Ru`, circular and tapered pillars $d = 100\text{–}1000\text{ nm}$)—exposes five structural gaps in the current codebase (verified at commit `29fbab9b9ba422b4ca0da9083d4e4777a5674021`):

1. **No FM/MgO/FM tunnel-barrier operator:** `0970` and `SpinDriftDiffusion` model bulk ohmic transport and metallic NM/FM `MixingConductanceSpinInterface` only. On FEM CPU, `SteadyTransportOracle` rejects `SpinInterfaceModel::MixingBrokenH1` (`backends/fem/cpu/mfem/transport/steady_transport.cpp:50-52`); on FEM GPU, `backends/fem/gpu/cuda/transport/` does not exist (`crates/fullmag-plan/src/spin_transport.rs:1176-1181`). Bulk `SlonczewskiSTT` is limited to one active module with uniform fixed $\hat{\mathbf{p}}$, whereas `InterfaceCppSTT` (`slonczewski_interface_flux.v1`) fails closed on all four lanes.
2. **Extreme vertical aspect ratios and blocked multilayer FDM RHS:** Uniform single-grid FDM resolving $0.21\text{ nm}$ Ta / $0.825\text{ nm}$ Ru / $1\text{ nm}$ MgO across a $1000\text{ nm}$ pillar requires $>6.8\times 10^7$ cells and shrinks explicit exchange $\Delta t$ by $\sim 140\times$. Variable-$dz$ multilayer FDM demag (`0421`, `crates/fullmag-fdm-demag/src/shifted_kernel.rs::compute_shifted_kernel_pair`, `backends/fdm/gpu/cuda/demag/multilayer_convolution.cu`) solves magnetostatics, but `crates/fullmag-plan/src/fdm.rs::plan_fdm_multilayer` rejects all couplings, spin torques, Oersted fields, thermal noise, `StaticFieldMap`, and spatial material fields.
3. **Blocked multilayer couplings and granular pinning:** `CouplingKindIR::{Rkky, InterlayerExchange}` fail closed on all four lanes (`crates/fullmag-plan/src/validate.rs::region_coupling_is_executable_for_backend`); interfacial exchange bias (`IrMn/CoFe30`) and VCMA are absent; interfacial PMA (`surface_anisotropy_ks`) exists only as an FEM eigenmode config stub (`crates/fullmag-ir/src/execution.rs:537`); `MaterialParameterFieldIR::Sampled` (`crates/fullmag-plan/src/material.rs:273`) and non-`Ms/Aex/Alpha` spatial fields (`crates/fullmag-plan/src/validate.rs:78-100`) are rejected, blocking Voronoi polycrystalline `Ku1`/`AnisotropyAxis` pinning.
4. **FEM thin-film stacked meshing limits:** `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py::classify_sweepability` excludes frustum `Cone` geometries; `mixed_layer_topology_certificate.v1` and `pure_prism_p2` are restricted to a single uniform box; `mixed_layer_topology_certificate.v2` requires disconnected bodies (`contact_state="separated"`), rejecting touching multilayer stacks with sharp per-layer $M_s$ jumps (`0104` §3.2.1, `0106` §3.2.2).
5. **Architectural boundary discipline:** Adding multilayer MTJ physics must preserve Fullmag's core invariants: one Python DSL, one `ProblemIR`, one planner vocabulary, four explicitly separated execution lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`) with zero silent CPU fallback on forced GPU, thin `backends/fem/include/context.hpp::Context`, and zero numerical logic in `backends/fem/src/mfem_bridge.cpp` or `crates/fullmag-runner/`.

## Decision

### 1. Canonical Tier-1 FEM MgO Barrier Discretization: Broken-$H^1$ Subdomain-$P_1$ Robin Jump (`Formulation 2A`)
- **Primary Tier-1 FEM operator (`fem_charge_tunnel_broken_h1_robin.v1`):** The MgO tunnel barrier is represented as an oriented zero-thickness interior interface $\Gamma_{\mathrm{MgO}}$ with normal $\hat{\mathbf{n}}_{\mathrm{stack}}$ pointing **reference layer (RL, `minus`) $\to$ free layer (FL, `plus`)** ($+\hat{\mathbf{z}}$ in bottom-pinned `VPW34-TJ8562`). Electric potential $\Phi$ belongs to the broken-$H^1$ space of piecewise-continuous $P_1$ fields on each metallic subdomain, coupled across $\Gamma_{\mathrm{MgO}}$ by the Robin jump condition $\mathbf{J}_c\cdot\hat{\mathbf{n}}_{\mathrm{stack}} = g(\theta, \Delta\Phi)\,\Delta\Phi$ with $\Delta\Phi = \Phi^- - \Phi^+$.
- **Linear-algebraic invariant:** For fixed positive chord conductance $g(\theta, \Delta\Phi) > 0$, the assembled weak form is strictly symmetric positive-definite (SPD), eliminating the $10^5\text{–}10^8$ conductivity-jump and $1000:1$ aspect-ratio ill-conditioning of volumetric MgO elements and enabling hypre PCG + BoomerAMG (CPU) and device hypre PCG + BoomerAMG or cuDSS (GPU). Nonlinear bias dependence (Brinkman–Dynes–Rowell chord conductance $g_{\mathrm{chord,BDR}}$ and $V_{1/2}$ TMR roll-off) is solved via damped Newton / Picard iteration on the interface jump with exact physical flux-balance gates (`mtj_dynamics_runtime_contract_v1` §4, §6).
- **Comparative Tier-2 reference (`Formulation 2B`, `fem_charge_tunnel_volumetric_sigma.v1`):** Volumetric effective-conductivity barrier discretization (Fiorentini *Sci. Rep.* 2022 style, continuous $H^1$ across a meshed thin MgO slab) is permitted **only** as an explicit opt-in comparative formulation (`barrier_formulation="volumetric_effective_sigma"`) for Tier-2 validation and is never selected by `auto` in Tier-1 production workloads.

### 2. Variable-$dz$ Multilayer FDM Coupled Transport and Full RHS Parity
- **Stacked-grid architecture:** Multilayer FDM extends `0421` (`multilayer_convolution`) so each magnetic or conducting slab retains its native thickness $h_{z,l}$ and vertical subdivision $n_{z,l}$ (e.g., $2.0\text{ nm}$ CoFe30, $2.6\text{ nm}$ CoFeB, $2.0\text{ nm}$ CoFeB, $80\text{ nm}$ CoFeSiB with multi-cell $z$) without sub-nm uniform grid inflation. Non-magnetic ultrathin spacers (`0.825 nm Ru`, `1 nm MgO`, `0.21 nm Ta`) are represented as explicit oriented interface couplings and finite-volume face conductances between adjacent layer grids.
- **Lifting `plan_fdm_multilayer` fail-closed guards incrementally:** Planner gates in `crates/fullmag-plan/src/fdm.rs::plan_fdm_multilayer` remain strictly fail-closed for every unimplemented term and are unlocked individually only after the matching native operator and CPU↔GPU parity tests pass:
  1. face-pair bilinear+biquadratic interlayer exchange (`InterlayerExchangeCoupling`, $J_1, J_2$) and interfacial exchange bias (`ExchangeBiasInterface`, static + rotatable AF);
  2. interfacial PMA and voltage-coupled VCMA (`InterfacialAnisotropy`);
  3. variable-$dz$ finite-volume 3D charge solver (`fdm_charge_multilayer_fv_tunnel.v1`) with harmonic metallic bulk conductance and nonlinear MgO face conductance $g(\theta, \Delta\Phi)$;
  4. interface-localized dynamic-polarizer STT (`InterfaceCppSTT` / `slonczewski_interface_flux.v1` + bias-dependent $\tau_{\mathrm{DL}}(V), \tau_{\mathrm{FL}}(V)$ reading live $\mathbf{m}_{\mathrm{RL}}(\mathbf{r},t)$ and applying the conserving RL reaction torque $+\tilde{\tau}_{\mathrm{FL}}\,\mathbf{m}_{\mathrm{RL}}\times\mathbf{m}_{\mathrm{FL}}$ and $-\tilde{\tau}_{\mathrm{DL}}^{\mathrm{RL}}\,\mathbf{m}_{\mathrm{RL}}\times(\mathbf{m}_{\mathrm{RL}}\times\mathbf{m}_{\mathrm{FL}})$);
  5. multi-source dynamic Oersted superposition (3D pillar current + 600 nm elevated field-line antenna), granular `Sampled`/Voronoi fields (`Ms, Aex, Ku1, AnisotropyAxis`, inter-grain `Aex`), and multilayer thermal noise.

### 3. Conforming Swept-Prism FEM Multilayer Stacks (`mixed_certificate_v3`)
- Extend `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py::classify_sweepability` to classify tapered conical frustums (`Cone`) as through-thickness sweepable domains.
- Introduce `mixed_layer_topology_certificate.v3` (`crates/fullmag-ir/src/mixed_certificate_v3.rs`) admitting **touching** multi-layer swept `prism6` stacks with:
  - distinct elementwise material domains (sharp $M_s, A_{\mathrm{ex}}, \alpha, K_{u1}, \sigma$ jumps across layer interfaces without numerical smearing);
  - explicitly named, oriented zero-thickness interface facet sets (`surface_selector`) carrying interlayer exchange, exchange bias, interfacial PMA/VCMA, and broken-$H^1$ Robin tunnel jumps;
  - conforming pyramid-to-tetrahedron transition into surrounding passivation/airbox/field-line domains.
- Existing `mixed_layer_topology_certificate.v1` and `v2` remain intact and unmodified; v3 requests fail closed until native FEM mesh import and operator gates pass.

### 4. Four-Lane Native Code Ownership, Thin `Context`, and Zero-Fallback Rule
In strict compliance with `docs/architecture/backend-golden-masterplan.md` and `fem-native-backend-architecture`:

| Lane | Production Physics Owner | Forbidden Locations |
|---|---|---|
| **FDM CPU** | `backends/fdm/cpu/{interactions,transport}/` (native C++); `crates/fullmag-engine/src/` remains **CPU reference oracle only** | No production physics in `crates/fullmag-runner/` |
| **FDM GPU** | `backends/fdm/gpu/cuda/{demag,interactions,integrators,transport}/` (device-resident CUDA FP64; FP32 only after separate qualification) | Zero host fallback on forced GPU |
| **FEM CPU** | `backends/fem/cpu/mfem/{interactions,transport,mesh,frequency_domain}/` (MFEM + hypre/PETSc) | Zero physics in `mfem_bridge.cpp`; zero flat fields in `Context` |
| **FEM GPU** | `backends/fem/gpu/cuda/{interactions,integrators,mesh,frequency_domain}/` + **NEW** `backends/fem/gpu/cuda/transport/` (MFEM device + hypre-device / cuDSS / libCEED) | Zero host fallback or `hybrid_cpu_poisson` on forced GPU |

- `backends/fem/include/context.hpp::Context` MAY add only typed subsystem state handles (`InterlayerExchangeRuntimeState`, `ExchangeBiasRuntimeState`, `InterfacialAnisotropyRuntimeState`, `TunnelTransportRuntimeState`, `ExternalCircuitRuntimeState`). All assembly, solver workspaces, and operator logic live inside their owning subsystem headers/sources.
- `backends/fem/src/mfem_bridge.cpp` MUST remain a thin ABI forwarding facade with zero physics or solver state.
- `requested` vs `resolved` execution (discretization, device, precision, mode, barrier formulation, refresh mode) and `auto` MUST survive planning into run manifests and checkpoints. Forced GPU execution fails closed with `mtj_forced_gpu_fallback_forbidden` or `mtj_strict_gpu_residency_violation` rather than silently executing on CPU.

### 5. Tier-1 Quasi-Static Transport Refresh Cadence
- **Normative default (`refresh_mode="per_rk_stage"`):** Re-evaluates the coupled charge/tunnel/circuit state at every RK stage, matching `0970` stage-consistency and preserving nominal temporal order and RF spin-diode phase accuracy.
- **Explicit opt-in acceleration modes (never selected by `auto` on nonlinear/RF stages):**
  - `refresh_mode="unit_bias_linear_scaling"`: Solves the linear unit-bias problem once per accepted magnetization geometry change and scales linearly with drive $a(t)$. **Fail-closed rejected** if any nonlinear barrier coefficient ($c_1, c_2 \ne 0$, $V_{1/2}$ finite) or nonlinear circuit element is active (`mtj_unit_bias_scaling_nonlinear_forbidden`).
  - `refresh_mode="magnetization_threshold"`: Re-solves transport when $\max_{\mathbf{r}}|\mathbf{m}(\mathbf{r},t)-\mathbf{m}_{\mathrm{ref}}(\mathbf{r})| > \epsilon_m$ (user-supplied positive $\epsilon_m$), intended for quasi-static hysteresis sweeps; records exact solve count, stale-evaluation count, and max angular drift in provenance.

### 6. Staged Implementation Roadmap (Milestones 1 -> 2 -> 3)
All four lanes are specified symmetrically from day one, while implementation proceeds in three ordered milestones:
- **Milestone 1 (Primary First-Executable Lane):** Variable-$dz$ Multilayer FDM GPU & CPU (`0421` extension + interlayer exchange/exchange bias/iPMA/VCMA + variable-$dz$ FVM tunnel charge + interfacial dynamic-RL STT + native circuit DAE + multi-source Oersted).
- **Milestone 2 (Full-Geometry & Modal Parity Lane):** Swept-Prism FEM CPU & GPU (`Cone` frustum sweeping + `mixed_certificate_v3` + broken-$H^1$ Robin tunnel charge on CPU & new `backends/fem/gpu/cuda/transport/` + FEM GPU Oersted + `0950` field-line antenna coupling + `Full2x2` linearized eigenmodes with RKKY/EB/VCMA/STT).
- **Milestone 3 (Tier-2 Transport & Tier-3 Disorder/Thermal):** Full 3D coupled $(\Phi, \boldsymbol{\mu}_s)$ Valet–Fert drift-diffusion + $G^{\uparrow\downarrow}$ across broken-$H^1$ mortar (CPU/GPU) + optional Fiorentini `Formulation 2B` reference + Voronoi polycrystalline pinning (`Sampled` `Ku1`/`AnisotropyAxis`) + thermal sLLG (`CAP-THERM-GPU-001` closure & multilayer FDM thermal) + dielectric breakdown dynamics.

## Consequences

- **Positive:** Resolves the $4760:1$ vertical-to-lateral aspect-ratio bottleneck on both FDM (variable-$dz$ multilayer stacks) and FEM (zero-thickness broken-$H^1$ Robin jump + swept prisms), guarantees SPD linear solves for Tier-1 charge transport, enforces identical physics signs (`0960` `slonczewski.fullmag.v2` and INL Fig. 27) across all four lanes, and keeps `Context` / `mfem_bridge.cpp` / `fullmag-runner` cleanly separated.
- **Trade-offs:** Broken-$H^1$ subdomain-$P_1$ spaces duplicate interface degrees of freedom along $\Gamma_{\mathrm{MgO}}$ and require dedicated interface-facet bookkeeping in `mixed_certificate_v3` and `backends/fem/gpu/cuda/transport/`. Variable-$dz$ multilayer FDM still voxelizes conical sidewalls laterally unless paired with sub-cell boundary correction (`0550` extension) or verified against Milestone-2 FEM.
- **Capability truthfulness:** Until each milestone's managed container-backed qualification gate passes, every unimplemented MTJ capability tuple MUST remain `semantic_only` or `unsupported` in `docs/specs/capability-matrix-v0.md` and planner responses.

## Implementation Obligations

- **Python DSL (`packages/fullmag-py/`):** Add `InterlayerExchangeCoupling` (surface selector upgrade), `ExchangeBiasInterface`, `InterfacialAnisotropy`, `TunnelBarrierInterface`, `fm.fields.voronoi`, and frustum `Cone` support in `meshing/_gmsh_swept.py`.
- **`ProblemIR` & Planner (`crates/fullmag-ir/`, `crates/fullmag-plan/`):** Add versioned IR schemas (`mtj-dynamics-runtime-contract-v1.md` §3), `mixed_certificate_v3`, enable `MaterialParameterFieldIR::Sampled` + spatial `Ku1`/`AnisotropyAxis`, and wire per-lane fail-closed legality checks without weakening existing single-grid or v1/v2 guards.
- **Native Backends (`backends/fdm/`, `backends/fem/`):** Implement Milestone 1–3 native operators and C ABI descriptors (`mtj-dynamics-runtime-contract-v1.md` §5), creating `backends/fem/gpu/cuda/transport/` for FEM GPU parity.
- **Documentation & Governance:** Apply surgical cross-references in `existing-doc-updates.md` (`0104`, `0421`, `0960`, `0970`, `0980`, `stt_sign_conventions.md`, `0820:69`, `capability-matrix-v0.md`, `backend-golden-masterplan.md`).

## Migration and Rollback Plan

- **Additive schema evolution:** All new MTJ IR fields are optional and additive (`mtj_schema_version: "1.0.0"` on `ProblemIR` `0.4.0`). Existing `0.3.0` scenes without MTJ blocks deserialize, plan, and execute identically.
- **Unsafe states & fail-closed rollback:** Any partial implementation lacking CPU↔GPU parity, physical flux balance, or checkpoint identity MUST remain behind planner fail-closed gates (`mtj_*_unsupported_lane`). Rolling back a milestone feature disables only its planner admission gate while preserving lossless IR round-trip and existing single-grid / `0421` demag paths.
- **Transitional paths:** Legacy `docs/physics/stt_sign_conventions.md` and `slonczewski.fullmag.v1` remain read-only provenance only (explicitly deprecated per `existing-doc-updates.md`; removal requires a separate deprecation ADR after legacy telemetry reaches zero).

## Tests and Validation

- **Unit & contract gates:** Python↔IR round-trip tests (`packages/fullmag-py/tests/`), planner fail-closed matrix tests across all 4 lanes (`crates/fullmag-plan/`), and ABI self-description / tombstone tests (`backends/{fdm,fem}/tests/`).
- **Physical & numerical verification (`1050` Benchmarks B1–B6):**
  - B1: SAF asymmetric spin-flop ($+100\text{–}150\text{ mT}$ / $-450\text{ mT}$) analytical inversion and hysteresis parity;
  - B2: $R(H_y)$ vortex transfer curves across $d = 100\text{–}1000\text{ nm}$ verifying cosine conductance $g(\theta)$ and current crowding;
  - B3–B6: Gyrotropic ($200\text{–}750\text{ MHz}$) & GHz eigenmodes, 3-step chirality control & OFT/STT symmetry breaking, Voronoi granular pinning & $P_{\mathrm{rf}}^t$, and nonlinear $R(I)$ / breakdown watch.
- **Managed runtime qualification:** Native FEM/MFEM/CUDA/hypre/libCEED and FDM CUDA status promotions require container-backed `just` qualification recipes with explicit device identity and CPU↔GPU + FDM↔FEM continuum convergence evidence (`capability-matrix-check`).
