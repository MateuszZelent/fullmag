# Design Spec: Hysteresis Supervisor (`HysteresisSupervisor`) — Zero-Overhead Native GPU/CPU Control Loop, Physics Contract, Python DSL & Control Room UI

- **Status:** Approved — Builder Check Finalized (Approach C)
- **Target Repo Path (on implementation start):** `docs/superpowers/specs/2026-12-19-hysteresis-supervisor-design.md`
- **Selected Approach:** **Approach C** (Native Rust + CUDA C++ Zero-Overhead Engine, delivered in two clean phases: Phase 1 Core/Python/Docs, Phase 2 API v2/Control Room UI + UI-Run gap closure)
- **Base Commit:** `master @ 5f8c3911ddd5e4bec1cd1a666764e8f35350f75e` (following PR #873)

---

## 1. Intent & Why

In deterministic $T = 0$ micromagnetic hysteresis sweeps — especially under periodic boundary conditions (**PBC**) or in high-symmetry thin films — three systematic failure modes hurt both accuracy and compute time:

1. **Saddle-point lock-in (artificially inflated $H_c$):** When $\mathbf{m}(\mathbf{r}) \parallel -\mathbf{H}_{\text{ext}}$ in an ideal symmetric film (no demagnetizing edge charges under PBC, uniform $M_s, K_u$), the Landau-Lifshitz torque $\boldsymbol{\tau} = -\mathbf{m} \times \mathbf{H}_{\text{eff}} \equiv \mathbf{0}$ identically even past the instability threshold ($\delta^2 E < 0$). Local minimizers (PG-BB) and overdamped LLG remain trapped on an unphysical branch until floating-point noise breaks symmetry, inflating $H_c$ dramatically.
2. **Coarse-step overshoot near switching / remanence:** A fixed coarse $\Delta H$ jumps over narrow nucleation / domain-wall / vortex-core transitions or lands in the wrong metastable basin. Fullmag's existing `AdaptiveRefinement` ([hysteresis.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/hysteresis.rs#L1499)) runs **post-hoc** after a branch completes and therefore cannot rewind a trajectory that already jumped to the wrong branch.
3. **Wasted compute on saturated plateaus:** Using a globally fine $\Delta H$ wastes 70–85% of wall-clock time on flat saturation tails where $\langle \mathbf{m} \rangle$ and energy components barely change.

Users historically worked around these issues manually in mumax3 by trial-and-error: adding a few percent polycrystalline Voronoi grain disorder, injecting finite temperature or a manual nucleation defect, and hand-tuning piecewise schedules. **Fullmag's `HysteresisSupervisor`** automates online verification, rollback, adaptive field stepping, and saddle-point escape **with zero measurable overhead on the compute hot path**, full scientific provenance, and transparent live decision logging in the Control Room UI.

---

## 2. Goals, Non-Goals & Anti-Goals

### Goals
- **G1 — Zero hot-path compute slowdown:**
  - When `supervisor = Off`: literally zero extra GPU allocations, zero extra kernels, zero host-device transfers, zero CPU overhead.
  - When `supervisor` is active on a normal (non-intervening) point: `< 0.05%` overhead (one async GPU D2D copy to a pre-allocated VRAM ring buffer + $O(1)$ scalar detector evaluation in Rust). Net wall time on a typical major loop is **faster** than fixed dense stepping due to plateau acceleration.
  - Strictly preserve Fullmag's **Zero-Rebuild** invariant across all 4 solver lanes (FDM CPU, FDM GPU single-grid & multilayer, FEM CPU, FEM GPU): `create_count = 1`, `step_device_allocation_count = 0`, `step_fft_plan_creation_count = 0`, `hot_loop_full_vector_h2d_count = 0`, `hot_loop_full_vector_d2h_count = 0`.
- **G2 — Strict Hamiltonian integrity (two-layer separation):**
  - **In-loop numerical interventions** (adaptive $\Delta H$, rollback $K \in \{1, 2\}$ points, solver escalation, deterministic transverse/mode saddle probe, `thermal_kick_quench` back to $T = 0$) **never permanently alter the sample's physical Hamiltonian**.
  - **Model-level sample realism** (`voronoi_grains`, `nucleation_spot`, `isothermal_temperature` $T > 0$) **never mutates mid-branch**; it applies strictly at preflight (before point 0) or via an explicit whole-loop restart from point 0, with deterministic seeds and full `ProblemIR` provenance.
- **G3 — Variational certification for $T = 0$ escape probes:**
  - Any in-loop perturbation or thermal-kick+quench escape at $T = 0$ is accepted **if and only if** the re-quenched state achieves strictly lower total energy $E_{\text{tot}}^{\text{probe}} < E_{\text{tot}}^{\text{base}} - \Delta E_{\text{accept}}$. Otherwise the exact saved state $\mathbf{m}_{\text{base}}$ is restored and certified locally stable.
- **G4 — Explicit user authority (`auto` or per-tool permissions):**
  - Users choose a preset (`"off"`, `"conservative"`, `"auto"`, `"pbc_realistic"`, `"custom"`) or toggle individual tools (`off | advise | auto`) in both Python DSL and Control Room UI.
- **G5 — Full observability & live decision transparency:**
  - Every observation, rollback, step resize, solver switch, saddle probe, and advisory proposal is emitted as a structured `HysteresisSupervisorEvent` with exact trigger metrics ($\Delta\langle\mathbf{m}\rangle$, $\Delta E_{\text{ex}}, \Delta E_{\text{demag}}, \Delta E_{\text{ani}}, \Delta E_{\text{DMI}}, \Delta E_{\text{Z}}, \Delta E_{\text{tot}}$), persisted in Zarr (`hysteresis_supervisor_log.json`, `hysteresis_supervisor_summary.json`), and streamed live to Control Room UI.

### Non-Goals
- Replacing full transition-state / NEB (Nudged Elastic Band) energy-barrier calculators.
- Performing full Hessian eigenspectrum solves at every sweep point (too expensive; we use targeted low-cost saddle probes only when cheap $O(1)$ detectors flag a suspect state).
- Silently falling back from explicit `GPU` to `CPU` (strict GPU lane contract remains inviolable).
- Allowing silent mid-loop material mutation.

### Anti-Goals (Failure Conditions Even If Tests Pass)
- Any CUDA allocation, cuFFT plan rebuild, MFEM/cuDSS re-factorization, or full-vector PCIe round-trip per normal sweep step.
- Any silent change to $M_s, A_{\text{ex}}, K_u$, grain distribution, or temperature without explicit user policy (`auto` / `preflight_auto` / `restart_auto`) and explicit provenance record.
- Unbounded rollback loops or infinite point explosion (must always terminate deterministically under hard per-branch budgets).
- Blocking GPU compute while waiting on UI/WebSocket consumption.

---

## 3. Physics & Mathematical Contract

### 3.1. Per-Point State & Energy Accounting

At each settled field point $i$ with applied field $\mathbf{H}_{\text{ext},i} = \mathbf{H}_{\text{bias}} + h_i \mathbf{u}_H$ ([0930-hysteresis-sweep-semantics.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/physics/0930-hysteresis-sweep-semantics.md#L25-L60)), the solver already computes and exposes:
- Moment-weighted average magnetization $\langle \mathbf{m} \rangle_i = (m_{x,i}, m_{y,i}, m_{z,i})$ and projected $m_{\parallel, i} = \langle \mathbf{m} \rangle_i \cdot \mathbf{u}_{\text{meas}}$,
- Per-term SI energies in Joules:
  $$\mathbf{E}_i = \left(E_{\text{ex},i},\ E_{\text{demag},i},\ E_{\text{ani},i},\ E_{\text{DMI},i},\ E_{\text{Z},i},\ E_{\text{tot},i}\right)$$
- Structural (internal) energy excluding the trivial linear Zeeman shift:
  $$E_{\text{struct},i} = E_{\text{ex},i} + E_{\text{demag},i} + E_{\text{ani},i} + E_{\text{DMI},i}$$
- Terminal max torque $\tau_{\max, i} = \max_{\mathbf{r}} |\mathbf{m}(\mathbf{r}) \times \mathbf{H}_{\text{eff}}(\mathbf{r})|$ [A/m], solver step count, and settle status.

**Important implementation note (exact energy availability):** Today, intermediate `PG-BB` / `LLG` settle steps on FDM GPU/CPU compute $E_{\text{tot}}$ and per-term energies on terminal convergence (when energy observation is requested). The supervisor requires **terminal-only** per-term scalar energies at the end of each candidate settle (6 scalars = 48 bytes once per point — **never** inside the inner time/BB loop!).

### 3.2. Characteristic Energy Scale & Detectors

Define the positive reference energy scale at point $i-1$:
$$E_{\text{scale}, i} = \max\!\left(|E_{\text{struct}, i-1}|,\ |E_{\text{tot}, i-1}|,\ \mu_0 M_{s,\text{eff}} V_{\text{mag}} \cdot 10^{-3}\text{ T}\right)$$
where $V_{\text{mag}} = \int_{\Omega_{\text{mag}}} dV$ and $M_{s,\text{eff}} = \frac{1}{V_{\text{mag}}}\int M_s(\mathbf{r})\,dV$. This avoids division-by-zero in zero-anisotropy / zero-field states.

After candidate point $h_{\text{cand}} = h_{i-1} + s \Delta H$ ($s \in \{-1, +1\}$ branch sign) finishes its authored settle pipeline, the 5 detectors evaluate in strict priority order:

| Priority | Detector | Trigger Condition (Default Thresholds) | Action |
| :---: | :--- | :--- | :--- |
| **1** | **Energy Monotonicity Guard** ($T = 0$ only) | $E_{\text{tot}}(\mathbf{m}_{\text{cand}}; h_{\text{cand}}) > E_{\text{tot}}(\mathbf{m}_{i-1}; h_{\text{cand}}) + \epsilon_{\text{mono}} E_{\text{scale}, i}$ ($\epsilon_{\text{mono}} = 10^{-6}$) | Reject candidate; restore $\mathbf{m}_{i-1}$ from ring buffer; escalate solver (`solver_escalation`: halve `dt` or switch PG-BB $\to$ overdamped LLG). If still rising, shrink $\Delta H \leftarrow \max(\Delta H_{\min}, \Delta H / 2)$. |
| **2** | **Stall / Non-Convergence Guard** | Authored settle pipeline terminated non-converged (`has_non_converged_steps == true`) | If `solver_escalation` allowed: escalate in-place on persistent handle (`PG-BB` $\to$ `LLG α=0.5` $\to$ `LLG α=0.1, dt/2`). If still non-converged and `adaptive_step_shrink` allowed with $\Delta H > \Delta H_{\min}$: rollback to $\mathbf{m}_{i-1}$, shrink $\Delta H \leftarrow \max(\Delta H_{\min}, \Delta H/2)$. |
| **3** | **Overshoot & Switching Jump Detector** | $\Delta m = \|\langle\mathbf{m}\rangle_{\text{cand}} - \langle\mathbf{m}\rangle_{i-1}\|_2 > \Delta m_{\max}$ (`0.06`) **OR** $|\Delta E_{\text{struct}}| / E_{\text{scale},i} > \epsilon_{E,\text{struct}}$ (`0.10`) **OR** $\arccos(\text{clamp}(\hat{\mathbf{m}}_{\text{cand}}\cdot\hat{\mathbf{m}}_{i-1})) > \theta_{\max}$ (`15°`), AND $\Delta H > \Delta H_{\min}$ | Reject coarse candidate; **rollback** to $\mathbf{m}_{i-1}$ (or $\mathbf{m}_{i-2}$ if two consecutive rollbacks occurred at the same locus and `rollback_depth == 2`); shrink $\Delta H \leftarrow \max(\Delta H_{\min}, \Delta H / 2)$; march forward densely through the transition. |
| **4** | **Saddle / PBC Lock-In Detector** | Anti-aligned metastable lock-in: $s \cdot h_{\text{cand}} > 0$ (sweeping into opposing polarity), $\langle \mathbf{m} \rangle_{\text{cand}} \cdot \hat{\mathbf{h}}_{\text{cand}} < -0.95$ (where $\hat{\mathbf{h}}_{\text{cand}} = \text{sign}(h_{\text{cand}})\mathbf{u}_H$), $\|\langle \mathbf{m} \rangle_{\text{cand}}\| > 0.97$ (nearly uniform state), $\tau_{\max,\text{cand}} \le \tau_{\text{tol}}$, AND probe cadence satisfied (first time $|h_{\text{cand}}| \ge H_{\text{probe,min}}$ or every `probe_every_n_steps` locked points; default `2`). | Run **Saddle Escape Probe** (§3.3). |
| **5** | **Flat Plateau Accelerator** (post-accept) | Last $N_{\text{flat}}$ (`3`) consecutive accepted points all had $\Delta m < \Delta m_{\text{flat}}$ (`0.004`), $|\Delta m_\parallel / \Delta H| < \chi_{\text{flat}}$ (`0.001 mT⁻¹`), $|\Delta E_{\text{struct}}|/E_{\text{scale}} < 0.005$, converged on Step 1 without intervention. | Grow next step $\Delta H_{\text{next}} = \min(\Delta H_{\max}, \gamma_{\text{grow}} \Delta H)$ (default $\gamma_{\text{grow}} = 1.6$), clamped so the cursor **never skips** any pinned milestone field (`0.0 mT`, branch endpoint, minor-loop reversal/return field, authored `FieldWindow` edge). |

### 3.3. Saddle Escape Probe & Variational Acceptance ($T = 0$) vs Isothermal ($T > 0$)

#### Mode 1: Variational $T = 0$ Probe (Default — Preserves Deterministic $T = 0$ Physics)
1. **Save base state** $\mathbf{m}_{\text{base}} \leftarrow \mathbf{m}_{\text{cand}}$ into reserved GPU scratch slot `ring[K]` (D2D, `~10 µs`) and record $E_{\text{base}} = E_{\text{tot}}(\mathbf{m}_{\text{base}}; h_{\text{cand}})$.
2. **Stage A — Deterministic Transverse + Low-$k$ Mode Perturbation** (if `perturbation_probe` is `auto`):
   - Apply fused in-place perturbation on GPU (or Rayon on CPU):
     $$\mathbf{m}'(\mathbf{r}_j) = \text{normalize}\!\left(\mathbf{m}_{\text{base}}(\mathbf{r}_j) + \theta_{\text{probe}} \left[\mathbf{e}_1(\mathbf{r}_j)\, \eta_1(j) + \mathbf{e}_2(\mathbf{r}_j)\, \eta_2(j)\right]\right)$$
     where $(\mathbf{e}_1, \mathbf{e}_2)$ is a deterministic orthonormal basis perpendicular to $\mathbf{m}_{\text{base}}(\mathbf{r}_j)$, and $\eta_{1,2}(j)$ combines:
     - counter-based **Philox-4x32-10** uniform/Gaussian noise (zero spatial mean over active cells), **and**
     - low-wavenumber PBC-compatible spatial modes $\cos(2\pi x/L_x), \sin(2\pi x/L_x), \cos(2\pi y/L_y), \sin(2\pi y/L_y)$ (so long-wavelength domain nucleation modes under PBC are directly excited, not just high-$k$ exchange-damped pixel noise!).
   - Strictly skip cells/nodes with `active_mask[j] == 0` or `frozen_spins[j] != 0`.
   - Re-run deterministic settle at $T = 0$ (`PG-BB` $\to$ `LLG` fallback).
   - **Variational acceptance test:**
     $$E_{\text{tot}}(\mathbf{m}_{\text{probe}}; h_{\text{cand}}) < E_{\text{base}} - \max\!\left(\epsilon_{\text{accept}} E_{\text{scale}},\ \Delta E_{\text{abs}}\right)$$
     (defaults: $\epsilon_{\text{accept}} = 10^{-6}$, $\Delta E_{\text{abs}} = 10^{-22}\text{ J}$).
3. **Stage B — Thermal Kick + Quench** (if Stage A did not escape AND `thermal_kick` is `auto`):
   - Restore $\mathbf{m}_{\text{base}}$ from GPU scratch slot `ring[K]`.
   - Flip backend thermal bath in-place: `set_thermal_v1(T_kick, derived_seed)` (default `T_kick = 150 K`, `duration_s = 50 ps`, fixed-step Heun `dt = 1e-13 s` $\Rightarrow$ 500 sLLG steps).
   - Flip thermal bath back to zero in-place: `set_thermal_v1(0.0, 0)` (zero allocations, zero rebuilds!).
   - Run full deterministic quench at $T = 0$ (`PG-BB` $\to$ `LLG`).
   - Apply the **exact same variational test** $E_{\text{tot}}(\mathbf{m}_{\text{quench}}; h_{\text{cand}}) < E_{\text{base}} - \Delta E_{\text{accept}}$.
4. **Post-Probe Decision:**
   - **Escaped ($E$ strictly lower):** Accept $\mathbf{m}_{\text{probe}}$, log `saddle_escaped` with exact $(E_{\text{base}}, E_{\text{probe}}, \Delta E_{\text{tot}}, \Delta\langle\mathbf{m}\rangle)$. If `adaptive_step_shrink` is enabled and $\Delta H > \Delta H_{\min}$ and $\|\langle\mathbf{m}_{\text{probe}}\rangle - \langle\mathbf{m}_{i-1}\rangle\| > \Delta m_{\max}$, **optional bisection rollback**: rewind to $\mathbf{m}_{i-1}$ and halve $\Delta H$ to locate the exact instability onset field $H_{\text{nuc}}$!
   - **Not escaped ($E_{\text{probe}} \ge E_{\text{base}} - \Delta E_{\text{accept}}$):** Restore exact $\mathbf{m}_{\text{base}}$ from `ring[K]` (zero drift!), log `minimum_certified`.

#### Mode 2: Explicit Isothermal Finite-Temperature Sweep (`isothermal_temperature`)
- Only enabled when explicitly requested by the user (`isothermal = fm.IsothermalPolicy(temperature_K=300.0, dwell_time_s=500e-12, average_window_s=100e-12, seed=42)`).
- Runs every field point at constant temperature $T$ with fixed-step Heun sLLG for `dwell_time_s`, averaging $\langle \mathbf{m} \rangle$ over `average_window_s`.
- Disables the $T = 0$ energy-monotonicity detector (since thermal fluctuations legitimately raise $E_{\text{tot}}$ by $\sim k_B T$) and records `regime = "finite_temperature_isothermal"` in provenance and metrics so $H_c(T)$ is never conflated with $H_c(0)$.

### 3.4. Preflight Symmetry Audit & Model-Level Realism (`voronoi_grains`, `nucleation_spot`)

Before point 0, when `supervisor != Off`, a fast ($< 1\text{ ms}$) **Preflight Symmetry Audit** inspects the planned `ProblemIR`:
- Checks: (a) any PBC axis active (`pbc.axes`), (b) spatially uniform $M_s$ and $K_u$ (no `voronoi_fields`, no spatially varying parameter fields), (c) `bias_field_mT` absent or parallel to $\mathbf{u}_H$, (d) no thermal noise, (e) $\mathbf{u}_H$ aligned within $0.5^\circ$ of easy anisotropy or box symmetry axis.
- **If symmetry risk score is high:**
  - If `grains_policy == "advise"` (default in `"auto"`): emits a structured `preflight` advisory event explaining why $H_c$ may be artificially elevated and recommending either `bias_field_mT`, `GrainsPreset`, or `NucleationSpot`.
  - If `grains_policy == "preflight_auto"` (default in `"pbc_realistic"`): lowers the configured `GrainsPreset` into a deterministic `VoronoiParameterField` (`fm.fields.voronoi`) **before session creation**, ensuring the entire loop runs on one physically consistent polycrystalline sample!
  - If `grains_policy == "restart_auto"` and an unescaped PBC lock-in persists past budget: cleanly finishes/tags the ideal attempt as `aborted_for_realism_restart` and starts a fresh, self-contained loop from point 0 with the configured `GrainsPreset` (capped at `max_restarts = 1`), preserving both provenance records.

---

## 4. Native Zero-Overhead Architecture (CUDA GPU & Rust/C++ CPU)

### 4.1. Backend Execution Split (Per User Mandate)

| Lane | Ring Buffer Storage | Perturbation Implementation | Thermal Kick Toggle | Slowdown on Normal Step |
| :--- | :--- | :--- | :--- | :--- |
| **FDM GPU (single-grid & multilayer)** | CUDA VRAM (`K+1` pre-allocated `DeviceVectorField` slots in `Context`, D2D `cudaMemcpyAsync`) | **Native CUDA kernel** (`supervisor_perturb_kernel` in `backends/fdm/kernels/supervisor_perturb.cu`) using Philox-4x32-10 + PBC-periodic low-$k$ modes directly on `d_m` | In-place `fullmag_fdm_backend_set_thermal_v1` / `set_multilayer_thermal_runtime_v1` (pre-allocated `thermal_noise` buffer, 0 kernel launches when `T == 0`) | `< 0.01%` (`~10 µs` D2D copy) |
| **FEM GPU** | CUDA VRAM (`K+1` pre-allocated device buffers in `FemGpuState`, D2D `cudaMemcpyAsync`) | **Native CUDA kernel** (`fem_supervisor_perturb_kernel` in `backends/fem/gpu/cuda/kernels/`) using Philox-4x32-10 + vertex coordinates `d_coords` for low-$k$ modes directly on `d_m` | In-place `fullmag_fem_backend_set_thermal_v1` (pre-allocated `thermal_brown` device buffer, 0 overhead when `T == 0`) | `< 0.01%` (`~15 µs` D2D copy) |
| **FDM CPU** | Pre-allocated Rust `Vec<Vec<f64>>` (`K+1` slots, zero loop allocations) | **Rust Rayon parallel** Philox-4x32-10 + low-$k$ modes (bit-identical RNG stream definition to CUDA!) | Direct in-place `temperature_k` & `thermal_seed` update on CPU solver workspace | `< 0.02%` (`memcpy`) |
| **FEM CPU** | Pre-allocated C++/Rust `Vec<Vec<f64>>` (`K+1` slots) | **C++/Rust** Philox-4x32-10 + vertex-coordinate low-$k$ modes via FEM handle | In-place `fullmag_fem_backend_set_thermal_v1` on CPU `Context` | `< 0.02%` (`memcpy`) |

### 4.2. New Stable C API Extensions (Additive, Zero Breaking Changes)

In [fullmag_fdm.h](file:///home/kkingstoun/git/fullmag/fullmag/native/include/fullmag_fdm.h) and [fullmag_fem.h](file:///home/kkingstoun/git/fullmag/fullmag/native/include/fullmag_fem.h), following the exact safety pattern of `fullmag_fdm_backend_set_uniform_damping_v1` (`GpuStepTransportAccess`, `reject_step_transaction_mutation`):

```c
/* Pre-allocate K+1 device ring-buffer slots ONCE during session setup (0 allocs in loop). */
int fullmag_fdm_backend_supervisor_alloc_ring_v1(
    fullmag_fdm_backend *handle, uint32_t slot_count);

/* Async D2D copy: d_m -> ring[slot] (and multilayer per-layer d_m -> ring[slot]). */
int fullmag_fdm_backend_supervisor_save_slot_v1(
    fullmag_fdm_backend *handle, uint32_t slot);

/* Async D2D copy: ring[slot] -> d_m + reset BB/integrator history + invalidate endpoint cache. */
int fullmag_fdm_backend_supervisor_restore_slot_v1(
    fullmag_fdm_backend *handle, uint32_t slot);

/* Fused CUDA kernel: zero-mean transverse Philox + optional low-k periodic mode kick on d_m. */
int fullmag_fdm_backend_supervisor_perturb_v1(
    fullmag_fdm_backend *handle,
    double angle_rad,
    uint32_t mode_flags,   /* bit 0: random_transverse, bit 1: low_k_periodic */
    uint64_t seed);

/* In-place thermal bath toggle (0.0 disables with 0 runtime cost; pre-allocated at setup). */
int fullmag_fdm_backend_set_thermal_v1(
    fullmag_fdm_backend *handle,
    double temperature_k,
    uint64_t thermal_seed);
```
Mirror signatures with `fullmag_fem_backend_*` in `native/include/fullmag_fem.h` + `crates/fullmag-fem-sys` and `crates/fullmag-fdm-sys`.

### 4.3. Precision & Planner Legality Rules
- **Single-grid FDM GPU (`FP32` and `FP64`):** ring buffer matches storage precision (`float` or `double`); `supervisor_perturb_v1` runs in matching precision; `set_thermal_v1` validates against the planner's existing thermal qualification rules (note: if an explicit lane rejects thermal noise — e.g. multilayer FP32 or an unsupported combination — `thermal_kick="auto"` either fails closed at planning if explicitly forced, or in `"auto"` preset gracefully downgrades to `perturbation_probe` only and records `thermal_kick_unavailable_reason` in `preflight` provenance! **Builder call:** default `"auto"` preset uses deterministic `perturbation_probe` everywhere and enables `thermal_kick_quench` whenever the resolved lane supports fixed-step Heun Brown thermal noise; explicit `ThermalKickPolicy(policy="auto")` on an unsupported lane fails closed at planning!).
- **VRAM budget guard:** `slot_count = rollback_depth + 1` (max `rollback_depth = 4`, default `2` $\Rightarrow$ 3 slots: `m_{i-2}`, `m_{i-1}`, plus 1 probe scratch slot `m_base`). Even for a huge 1,000,000-cell FP64 grid, 3 slots = `72 MiB` VRAM, counted inside `setup_device_allocation_bytes` so `step_device_allocation_bytes == 0` stays strictly valid!

---

## 5. `ProblemIR`, Python DSL & Zarr Artifacts

### 5.1. `ProblemIR` (`crates/fullmag-ir/src/study.rs` & `study_v04.rs`)
Add `pub supervisor: Option<HysteresisSupervisorIR>` to `StudyIR::Hysteresis` (`#[serde(default, skip_serializing_if = "Option::is_none")]`):
- `mode`: `Off | Conservative | Auto | PbcRealistic | Custom`
- `adaptive_step`: `Option<AdaptiveFieldStepIR>` (`enable_shrink`, `enable_grow`, `min_step_mT`, `max_step_mT`, `max_dm`, `max_angle_deg`, `max_structural_energy_jump_rel`, `flat_dm`, `flat_chi_per_mT`, `flat_streak`, `grow_factor`, `shrink_factor`, `rollback_depth`, `preserve_exact_fields_mT`)
- `solver_escalation`: `ToolPolicyIR` (`Off | Advise | Auto`)
- `perturbation_probe`: `Option<SaddleProbeIR>` (`policy`, `angle_rad`, `include_low_k_modes`, `min_energy_drop_rel`, `probe_every_n_locked`, `seed`)
- `thermal_kick`: `Option<ThermalKickPolicyIR>` (`policy`, `temperature_K`, `duration_s`, `timestep_s`, `quench_to_zero_K`, `seed`)
- `isothermal`: `Option<IsothermalPolicyIR>` (`temperature_K`, `dwell_time_s`, `average_window_s`, `timestep_s`, `seed`)
- `grains_policy`: `ModelRealismPolicyIR` (`Off | Advise | PreflightAuto | RestartAuto`) + optional `grains_preset: Option<GrainsPresetIR>`
- `nucleation_spot_policy`: `ModelRealismPolicyIR` + optional `nucleation_spot: Option<NucleationSpotIR>`
- `budget`: `SupervisorBudgetIR` (`max_rollbacks_per_branch = 40`, `max_probes_per_branch = 16`, `max_points_per_branch = 500`, `max_restarts = 1`)

### 5.2. Python DSL (`packages/fullmag-py`)
- `study.stages.add_hysteresis_sweep(..., supervisor: str | HysteresisSupervisor | None = None)` where string shortcuts `"off"`, `"conservative"`, `"auto"`, `"pbc_realistic"` expand cleanly to canonical `HysteresisSupervisor` instances.
- Companion dataclasses exported at top-level `fullmag`: `HysteresisSupervisor`, `AdaptiveFieldStep`, `SaddleProbe`, `ThermalKickPolicy`, `IsothermalPolicy`, `GrainsPreset`, `NucleationSpot`.
- `magnet.apply_realism(grains=..., nucleation_spot=...)` convenience helper lowering directly to existing `fm.fields.voronoi(...)` + regional `MaterialParameterField` (zero duplicate physics engines!).
- Full lossless round-trip in `script_builder/domains/stages.py`, `direct_problem.py`, and `extractors/extract_stages.py`.

### 5.3. Zarr Artifacts & Live Streaming
- `<stage_dir>/hysteresis_supervisor_log.json`: versioned array (`schema_version = "fullmag.hysteresis_supervisor_log.v1"`) of `HysteresisSupervisorEvent` records.
- `<stage_dir>/hysteresis_supervisor_summary.json`: aggregated counts (`rollbacks`, `step_shrinks`, `step_grows`, `solver_escalations`, `saddle_probes`, `saddle_escapes`, `minima_certified`, `thermal_kicks`, `advisories`, `estimated_points_saved`, `restarts`) + link from `hysteresis_execution_provenance.json`.
- Live streaming: the runner emits supervisor events through the existing `ProgressCallback` / `StepUpdate` channel (throttled to bounded frequency for UI WebSocket, never blocking CUDA!).

---

## 6. Control Room UI & Phase 2 Scope

### 6.1. Authoring (`HysteresisStageSpec.tsx` + `StudyStageAuthoringModel.ts`)
- New collapsible section **`Supervisor & Nucleation Control`** in `HysteresisStageSpec.tsx`:
  - Mode selector: `Off | Conservative | Auto | PBC Realistic | Custom`.
  - Per-tool switches (interactive in `Custom`, read-only summary badges in presets):
    - `Adaptive step & rollback` (with inline `ΔH min/max`, `max |Δm|`, `rollback depth 1–2`),
    - `Solver escalation (PG-BB → LLG)`,
    - `Saddle perturbation probe`,
    - `Thermal kick + quench (T=0)` (`T_kick [K]`, `duration [ps]`),
    - `Consider Voronoi grains` (`Off | Advise | Preflight Auto | Restart Auto`),
    - `Consider nucleation spot` (`Off | Advise | Preflight Auto`).
- Full round-trip with `Sync Script` (`Generated · In sync`).

### 6.2. Live Decision Log & `Analyze → Hysteresis` Integration
- New inspector **`HysteresisSupervisorInspector.tsx`** (under `apps/control-room/src/modules/inspector/panels/stages/hysteresis/`) + dedicated **`Supervisor`** tab in `Live & Results` and `Analyze → Hysteresis`:
  - **Live Decision Timeline:** color-coded cards streaming in real time as the sweep runs (Rollback/Refine, Plateau Accelerate, Solver Escalate, Saddle Escape, Minimum Certified, Preflight Advisory), each showing exact trigger metrics ($\Delta\mathbf{m}$, $\Delta E_{\text{ex}}, \Delta E_{\text{demag}}, \Delta E_{\text{ani}}, \Delta E_{\text{Z}}, \Delta E_{\text{tot}}$), before/after energy drop, and resulting $\Delta H$.
  - **Live $\Delta H(i)$ & Energy-Jump Sparkline:** visual proof of why the supervisor slowed down near $H_c$/remanence and accelerated on saturation plateaus.
  - **Interactive Advisory Cards:** when the supervisor emits an `advise` proposal (e.g. *"Ideal PBC symmetry detected — consider 3% Voronoi grains"*), the card offers a 1-click **`Run Comparison Variant`** button that spawns a comparison run and overlays both loops in `Analyze → Hysteresis` `A/B` mode!
  - **Chart Markers:** new **`Supervisor events`** toggle in `Analyze → Hysteresis` right panel (`Metric Markers`), pinning clickable icons onto the $M(H)$ curve at every rollback / saddle-escape field.

### 6.3. Closing Audited UI-Run Gaps (Bundled Cleanly into Phase 2)
Phase 2 also closes the exact blockers uncovered during our live click-through test of `Py 500×500×10 nm`:
1. Apply our 4 already-verified authoring/round-trip fixes (`torque_tolerance`/`hysteresis_torque_tolerance`, `SettleTree` + `step_id` + `FieldOrientation`, `storageEstimateAcknowledged`, `Constant bias field (mT)`).
2. Fix sibling `stages/stage_XX_*` artifact lookup in [hysteresis.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-api/src/router_v2/handlers/analysis/hysteresis.rs#L1784-L1825) and [fields.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-api/src/router_v2/handlers/data/fields.rs#L7877-L7896).
3. Clear `resources.gpu` when switching `Execution → Device` from `GPU` to `CPU`.
4. Wire `accepted_hysteresis_worker` into `crates/fullmag-api` (`live_accepted_execution.rs` + `accepted_study_worker.rs`) so 1-click UI `Build Grid & Run` executes hysteresis directly on GPU & CPU!

---

## 7. Approaches Considered & Decision

| Approach | Summary | Why Chosen / Rejected |
| :--- | :--- | :--- |
| **A (Single monolithic PR)** | Native Rust + CUDA + IR + Python + API v2 + UI + `accepted_hysteresis_worker` all at once. | Correct architecture, but excessive blast radius and long feedback loop before verifying physics on GPU. |
| **B (Python orchestrator)** | External Python loop re-invoking single-point settles. | **Rejected:** breaks Zero-Rebuild GPU, adds PCIe/serialization overhead on every step, cannot power native UI `fullmag-api`. |
| **C (Selected — Phased Native Architecture)** | **Phase 1:** Scientific docs (`0935-*.md` + public docs) + `ProblemIR` + CUDA/C++/Rust zero-overhead engine (VRAM ring buffer, CUDA Philox perturbation kernel, in-place `set_thermal_v1`, 5 live detectors, online rollback/shrink/grow, `supervisor_log.json`, Python DSL + realism helpers + GPU/CPU tests on PBC & Py).<br>**Phase 2:** API v2 + `accepted_hysteresis_worker` + audited UI-Run fixes + Control Room `Supervisor` authoring & live Decision Log + $M(H)$ event markers. | **Selected by user:** delivers zero-slowdown native CUDA/CPU performance from day one, proves the physics and PBC unsticking independently in Phase 1, then exposes full live UX and 1-click UI execution in Phase 2. |

---

## 8. Key Defaults & Engineering Calls Made

1. **Rollback ring buffer depth:** default `rollback_depth = 2` (allocates `3` VRAM slots: `m_{i-2}`, `m_{i-1}`, plus `m_base` probe scratch; max configurable `4`).
2. **Mandatory pinned fields:** `preserve_exact_fields_mT = (0.0,)` by default so remanence $M_r$ at $H = 0$ is always hit exactly even during step acceleration, alongside branch endpoints and minor-loop turnaround points.
3. **Interaction with post-hoc `AdaptiveRefinement`:** when online `adaptive_step.enable_shrink == true`, post-hoc `AdaptiveRefinement` is not auto-synthesized (preventing redundant double passes), though an explicitly authored post-hoc pass remains respected.
4. **Precision / thermal capability degradation in `"auto"` preset:** `"auto"` uses deterministic `perturbation_probe` across all 4 lanes and activates `thermal_kick_quench` whenever the resolved lane qualifies fixed-step Heun Brown thermal noise; explicit `ThermalKickPolicy(policy="auto")` on an unqualified lane fails closed at planning.
5. **Scientific documentation first:** Phase 1 begins by authoring `docs/physics/0935-hysteresis-supervisor-and-nucleation-control.md` (+ `.source-map.json`) under `scientific-documentation-contract` before writing implementation code.
6. **Test & qualification gates for Phase 1:**
   - **Unit/contract tests:** ring buffer save/restore bit-exactness on FDM CPU/GPU & FEM CPU/GPU; Philox perturbation respects `active_mask` and `frozen_spins`; hard budget termination guarantees; `ProblemIR` & Python canonical round-trip.
   - **Physics qualification tests (CPU + RTX 4080 SUPER GPU):**
     1. *Ideal PBC uniaxial Stoner-Wohlfarth film:* unsupervised sweep locks on saddle (artificially high $H_c$); `supervisor="auto"` detects lock-in, escapes via perturbation/thermal kick + quench with strict $\Delta E_{\text{tot}} < 0$, and recovers true switching field!
     2. *Permalloy 500×500×10 nm square:* `supervisor="auto"` shrinks $\Delta H$ automatically around $H_c \approx 6\text{ mT}$ and accelerates across $\pm 35\text{..}\pm 80\text{ mT}$ plateaus, matching our 89-point dense reference $H_c, M_r$ while executing in **fewer points and shorter wall time**, with `create_count = 1`, `step_device_allocation_count = 0`, `step_fft_plan_creation_count = 0`!
     3. *Strict GPU lane & zero silent fallback:* forced GPU + unsupported explicit `isothermal` fails closed without CPU fallback.

---

## 9. Finalized Builder-Check Decisions

The following six architecture and contract decisions are settled for Approach C and govern Phase 1 (`fullmag-ir`, `fullmag-plan`, native FDM/FEM CUDA/C++, `fullmag-runner`, `packages/fullmag-py`, `docs/physics/0935-*`) and Phase 2 (`fullmag-api`, `apps/control-room`):

### 9.1. Model-Level Realism Lowering (`GrainsPreset`, `NucleationSpot`) & `restart_auto` Boundary
- **`GrainsPreset` canonical defaults:**
  `GrainsPreset(grain_size_m=25e-9, seed=1337, ms_std_rel=0.03, ku1_std_rel=0.05, axis_distribution="cone", cone_angle_rad=0.05, gb_exchange_scale=1.0, object_ids=None)`.
  When `grains_policy == "preflight_auto"`, `fullmag-plan` lowers `GrainsPresetIR` **before `ExecutionPlanIR` is frozen** into one `VoronoiParameterFieldIR` (`kind="voronoi_granular"`, `schema_version="voronoi_granular_field.v1"`) per target magnetic `object_id` (or all active magnetic objects when `object_ids=None`).
- **`NucleationSpot` canonical defaults:**
  `NucleationSpot(position_frac=(0.25, 0.25, 0.5), radius_m=20e-9, parameter="auto", scale=0.85, object_id=None)`.
  When `nucleation_spot_policy == "preflight_auto"`, `fullmag-plan` lowers `NucleationSpotIR` before `ExecutionPlanIR` freeze into a radial `MaterialParameterField` on the target magnetic object, targeting `ku1` when the target material has $K_{u1} > 0$ and falling back to `ms` otherwise (`parameter="auto"`).
- **`restart_auto` execution scope:**
  `grains_policy == "restart_auto"` (or `nucleation_spot_policy == "restart_auto"`) is restricted to **standalone runner execution** (`max_restarts = 1`, performing a fresh `plan()` with the lowered realism field from point 0 and preserving both attempt provenance records). Under CAS-pinned API / Control Room runs, immutable session inputs cannot be mutated in place; the runtime instead emits a structured advisory card enabling the 1-click **`Run Comparison Variant`** workflow.

### 9.2. Zero-Rebuild Invariant Across All Persistent Solver Lanes
- All persistent GPU/CPU hysteresis lanes — **FDM GPU (single-grid FP32/FP64 and multilayer)**, **FEM CPU**, and **FEM GPU** (plus pre-allocated host buffers on **FDM CPU**) — MUST satisfy:
  - `create_count == 1`
  - `step_device_allocation_count == 0`
  - `step_fft_plan_creation_count == 0`
  - `hot_loop_full_vector_h2d_count == 0`
  - `hot_loop_full_vector_d2h_count == 0`
- Achieved by allocating `slot_count = rollback_depth + 1` VRAM/host ring-buffer slots ONCE during session setup (`supervisor_alloc_ring_v1`), pre-allocating `thermal_noise` (FDM) / `thermal_brown` (FEM) buffers ONCE at setup (`supervisor_prepare_thermal_v1`) when `needs_thermal_prealloc == true`, and toggling temperature (`set_thermal_v1`) and settle integrators (`PG-BB` / overdamped `LLG` / fixed-step Heun) strictly in place on the persistent session handle. Rejected candidates and saddle probes never trigger full-vector D2H `copy_m` transfers.

### 9.3. Composition Rules (`auto_field_schedule`, Explicit Schedules, Non-Conservative Sweeps, Budgets)
- **With `auto_field_schedule`:** the supervisor does **not** interfere with the initial Layer-B saturation bracketing probe; after `resolved_field_step_mT` ($\Delta H_0$) is established, unspecified adaptive bounds default to:
  $$\Delta H_{\min} = \max\!\left(0.05\,\text{mT},\ \frac{\Delta H_0}{16}\right), \qquad \Delta H_{\max} = \max\!\left(4\,\Delta H_0,\ 10.0\,\text{mT}\right)$$
  When `adaptive_step.enable_shrink == true`, post-hoc `AdaptiveRefinement` is not auto-synthesized (explicit user-authored `adaptive_refinement` remains respected).
- **With explicit `field_values_mT`:** `adaptive_step.enable_shrink` and `adaptive_step.enable_grow` default to `false` so authored point coordinates remain intact, while Detectors 1 (Energy Monotonicity), 2 (Stall/Non-Convergence), and 4 (Saddle/PBC Lock-In) remain active.
- **Under non-conservative STT / SOT / MTJ sweeps (`dc_bias_current != 0` or active non-conservative spin-torque drives):** total micromagnetic energy $E_{\text{tot}}$ is not a Lyapunov functional. Detector 1 (Energy Monotonicity) and Mode 1 variational $E_{\text{tot}}$ acceptance (Detector 4 probes) are **automatically disabled** with an explicit `energy_lyapunov_disabled_reason` provenance note, while Detectors 2 (Stall), 3 (Overshoot/Jump via $\Delta m$ and angle), and 5 (Plateau Acceleration) remain active. Explicitly forcing `perturbation_probe=Auto` or `thermal_kick=Auto` on a non-conservative sweep **fails closed** at planning.
- **Per-branch budgets & milestone pinning:** `max_rollbacks_per_branch` (`40`), `max_probes_per_branch` (`16`), and `max_points_per_branch` (`500`) reset independently per branch; `preserve_exact_fields_mT` (`[0.0]` default), branch endpoints, authored `FieldWindow` edges, and minor-loop turnaround/return fields are always pinned so adaptive step growth never skips them.

### 9.4. Preset Expansion Matrix, `isothermal` Conflicts & `solver_escalation` Precedence
| Preset (`mode`) | `shrink` | `grow` | `rollback_depth` | `solver_escalation` | `perturbation_probe` | `thermal_kick` | `grains_policy` | `nucleation_spot_policy` |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `off` | `false` | `false` | `0` | `Off` | `Off` | `Off` | `Off` | `Off` |
| `conservative` | `true` | `false` | `2` | `Auto` | `Advise` | `Off` | `Advise` | `Advise` |
| `auto` | `true` | `true` | `2` | `Auto` | `Auto` | `Auto` *(degrades gracefully to `Off` with provenance reason if resolved lane does not qualify thermal noise)* | `Advise` | `Advise` |
| `pbc_realistic` | `true` | `true` | `2` | `Auto` | `Auto` | `Auto` *(same lane-qualification degradation)* | `PreflightAuto` *(applies default `GrainsPreset` ONLY when PBC is active and no user spatial disorder is present)* | `Advise` |
| `custom` | explicit | explicit | explicit (`1..=4`) | explicit | explicit | explicit *(fails closed at planning if forced `Auto` on an unqualified lane)* | explicit | explicit |

- **`isothermal` fail-closed contract:** authoring `IsothermalPolicy(temperature_K=...)` fails closed at planning if (a) `problem.temperature` is explicitly positive and differs from `isothermal.temperature_K`, or (b) an explicit `MinimizeStep` is authored in `settle_pipeline` (direct energy minimization is incompatible with finite-$T$ stochastic dwell). When valid, `isothermal` disables Detectors 1 and 4 (plus structural-energy jump in Detector 3), runs fixed-step Heun sLLG for `dwell_time_s` averaging $\langle\mathbf{m}\rangle$ over `average_window_s`, and stamps `regime = "finite_temperature_isothermal"`.
- **`solver_escalation` precedence:** when `solver_escalation == Auto`, in-place solver escalation (`PG-BB` $\to$ `LLG α=0.5` $\to$ `LLG α=0.1, dt/2`) runs **before** honoring `on_non_convergence = "stop_stage"`.

### 9.5. Phase 2 Out-of-Process Live Event Transport
- Out-of-process worker runs (`accepted_hysteresis_worker`) append structured `HysteresisSupervisorEvent` JSON lines to `<stage_dir>/hysteresis_supervisor_live.jsonl` (non-blocking, never stalling GPU kernels) and write finalized `<stage_dir>/hysteresis_supervisor_log.json` and `<stage_dir>/hysteresis_supervisor_summary.json` on completion.
- Control Room polls the revision-driven endpoint `GET /v2/sessions/current/analysis/hysteresis/{stage_id}/supervisor-log`, which reads persisted JSON artifacts once complete or tails `hysteresis_supervisor_live.jsonl` while active.

### 9.6. Audited UI Authoring & Round-Trip Fixes
- The verified authoring and round-trip fixes captured during the `Py 500×500×10 nm` live audit live in `/home/kkingstoun/git/fullmag/storage/results/hysteresis-py-500x500x10nm-presentation-20261219/ui_hysteresis_authoring_fixes.patch`:
  - Python half (`packages/fullmag-py/**`): `torque_tolerance` / `hysteresis_torque_tolerance`, `SettleTree` + editor-key stripping (`step_id`, `branch_id`, `_rowId`), `FieldOrientation` (`theta`/`phi` & `global`/`global_vector`) round-trip fixes.
  - Frontend half (`apps/control-room/**`): `storageEstimateAcknowledged` hydration for `magnetization="every_step"` and `Constant bias field (mT)` (`biasFieldMt`) authoring in `HysteresisStageSpec.tsx` and `StudyStageAuthoringModel.ts`.
