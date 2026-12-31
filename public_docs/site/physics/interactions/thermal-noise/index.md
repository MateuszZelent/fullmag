---
title: Thermal Brown noise
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-physics-interactions-thermal-noise-root)=
# Thermal Brown noise

Thermal Brown noise is a stochastic effective-field source used during fixed-step FP64 LLG
dynamics (`heun`). It is not a deterministic energy term and must be qualified statistically
rather than by trajectory equality alone.

(physics-thermal-noise-problem-statement)=
## Physical problem

Thermal fluctuations are represented by a Gaussian magnetic field. Its amplitude follows the fluctuation–dissipation relation. Equilibrium ensembles can then be checked against the Boltzmann distribution at temperature $T$.

```{figure} /_static/diagrams/thermal-brown-stochastic-llg.svg
:alt: Two-panel diagram of Brown thermal noise in Fullmag: Panel (a) shows the discrete stochastic field formula with bare gamma_{mu0}, accepted-interval raw-draw reuse across rejected adaptive RK retries, FSAL invalidation, and lane constraints; Panel (b) plots the exact Boltzmann equilibrium density P(theta) proportional to sin(theta) exp(xi cos(theta)) against ensemble 95% confidence intervals and contrasts statistical validation against invalid bitwise CPU/GPU comparison.
:width: 100%
:name: fig-thermal-brown-stochastic-llg
:figclass: fm-physics-figure

Discrete Brown stochastic field contract and Boltzmann equilibrium validation. Panel (a) shows the
fluctuation-dissipation standard deviation $\sigma_i^n$ using Fullmag's bare gyromagnetic ratio
$\gamma_{\mu 0}$ (so $1/(1+\alpha^2)$ is applied once by LLG), the accepted-interval raw Gaussian
draw reuse and $\Delta t^{-1/2}$ rescaling contract across rejected steps (Leliaert *et al.* 2017;
implemented in FEM CPU), FSAL invalidation, and recommended fixed-step Heun across all four lanes.
Panel (b) plots the analytical single-spin Boltzmann density
$P_{\mathrm{eq}}(\theta)\propto\sin\theta\exp(\xi\cos\theta)$ for $\xi=2.0$ alongside ensemble
95% confidence intervals (Brown 1963; Leliaert *et al.* 2017), highlighting why cross-device
qualification requires statistical moments rather than bitwise sample identity.
```

(physics-thermal-noise-governing-equations)=
## Governing equations

For magnetic degree of freedom $i$ and accepted stochastic interval $n$,

```{math}
:label: eq-public-thermal-noise-thermal-field
\mathbf H_{\mathrm{th},i}^{\,n}
=
\sigma_i^n\boldsymbol\xi_i^n,
\qquad
\boldsymbol\xi_i^n\sim\mathcal N(\mathbf 0,\mathbf I_3),
```

Each magnetic degree of freedom receives a Gaussian field sample for the stochastic interval. The three components of $\boldsymbol\xi_i^n$ have zero mean and unit variance.

The amplitude for one step is

```{math}
:label: eq-public-thermal-noise-thermal-amplitude
\sigma_i^n
=
\sqrt{
\frac{2\alpha_i k_{\mathrm B}T}
{\gamma_{\mu0}\mu_0M_{s,i}V_i\Delta t_n}
}.
```

The amplitude grows with temperature and damping. It decreases with magnetic moment and with the square root of the interval length. The resulting field variance scales as $1/\Delta t_n$.

The bare gyromagnetic input $\gamma_{\mu0}$ belongs in this denominator. The surrounding LLG
implementation applies its Gilbert convention once; the thermal module must not apply an
additional $1/(1+\alpha^2)$ reduction.

```{math}
:label: eq-public-thermal-noise-thermal-covariance
\left\langle
H_{\mathrm{th},i,a}^{\,n}H_{\mathrm{th},j,b}^{\,m}
\right\rangle
=
(\sigma_i^n)^2\delta_{ij}\delta_{ab}\delta_{nm}.
```

The Kronecker deltas express independence between different cells or nodes, components and intervals. For the same sample and component, the covariance equals its variance $\sigma_i^2$.

For single-grid FDM and variable-$\Delta z_l$ multilayer FDM stacks,
$V_i=\Delta x\Delta y\Delta z_l$ with per-cell $M_{s,i}$ and $\alpha_i$. For FEM P1, $V_i$ is the
nodal lumped-mass volume (and for sharp element-DG0 MTJ stacks, $M_{s,i}V_i$ is replaced by the
variational DG0 nodal magnetic moment $W_i = \sum_e M_{s,e}\int_e N_i\,\mathrm dV$), with
nonmagnetic nodes zeroed. There is no standalone $E_{\mathrm{th}}$.

(physics-thermal-noise-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---:|
| $T$ | temperature | $\mathrm{K}$ |
| $\alpha$ | Gilbert damping | $1$ |
| $k_{\mathrm B}$ | Boltzmann constant | $\mathrm{J\,K^{-1}}$ |
| $\gamma_{\mu0}$ | bare gyromagnetic input used by Fullmag | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $V_i$ | cell or nodal volume | $\mathrm{m^3}$ |
| $\Delta t_n$ | stochastic interval | $\mathrm{s}$ |
| $\mathbf H_{\mathrm{th}}$ | sampled thermal field | $\mathrm{A\,m^{-1}}$ |

(physics-thermal-noise-assumptions-and-validity)=
## Stochastic integration contract

A fixed seed defines requested replay policy within a single lane, not universal cross-device
bitwise identity, while omitted seeds (`seed=None`) request `system_entropy` and resolve a nonzero
64-bit runtime seed recorded in provenance:

- **FDM CPU** uses a counter-based `splitmix64` + Box–Muller stream keyed by
  `(seed, step, cell, stream)` (`thermal_field_add_into_step`, `thermal_field_add_into_soa`),
  supporting single-grid and variable-$\Delta z_l$ multilayer FP64 fixed-step Heun regardless of
  thread count.
- **FDM GPU** uses cuRAND `Philox4x32-10` with a separate SplitMix64 key for every accepted
  interval (`thermal_interval_key`), in both single-grid (`generate_thermal_noise_fp64_kernel`
  / `fp32`) and variable-$\Delta z_l$ multilayer FP64 Stratonovich Heun
  (`generate_multilayer_thermal_noise_fp64_kernel`) with SplitMix64 per-layer/step seed keys,
  per-cell `ms_field`/`alpha_field`, and zero warm-step H2D/D2H transfers.
- **FEM CPU** uses `std::mt19937_64` seeded per accepted interval via
  `splitmix64(seed) ^ splitmix64(step_count)` (`refresh_thermal_brown_field`,
  `thermal_brown_sigma`), consuming lumped nodal volumes and variational DG0
  `ms_weighted_nodal_mass` across Tet4 and `mixed_certificate_v3` Prism6 MTJ meshes.
- **FEM GPU** executes a deterministic `splitmix64` + Box–Muller CUDA kernel
  (`fullmag_cuda_thermal_field_blocks`) via `gpu_rk_compute_thermal_field_contribution` and fused
  `H_eff` combination (`fullmag_cuda_accumulate_heff_fused_xyz`) for **dynamic FP64 fixed-step
  Heun** on Tet4 and `mixed_certificate_v3` Prism6 MTJ meshes (resolving `CAP-THERM-GPU-001` for
  fixed-step FP64 dynamics with zero CPU fallback), while `FP32`, GPU adaptive stepping, and
  `Relaxation`/`Eigenmodes` reject fail-closed.

A deterministic ODE convergence test does not qualify an SDE implementation.

At weak damping the largest stable step of `heun` is short. On a FEM mesh, strict mode refuses a
longer fixed step. See
{ref}`numerical-methods-time-integration-explicit-runge-kutta-round-trip-and-failure-semantics`.

(physics-thermal-noise-discrete-realization)=
## Backend capability matrix

| Solver | Device | Authoring / IR | Executable realization | Scientific qualification | Exact boundary |
|---|---|---|---|---|---|
| FDM | CPU | `ThermalNoise(T, seed)` | partial (`splitmix64` Box–Muller) | 4-lane Boltzmann equipartition FDT and B5 300 K Voronoi development tests | fixed-step FP64 Heun on single-grid & multilayer stacks (`ABM3`, `adaptive_timestep`, multilayer `RK4`/`Relaxation`, and `H_therm` rejected); observe via `H_eff` |
| FDM | GPU | same canonical IR | partial (`cuRAND Philox4x32-10` FP64 multilayer & single-grid) | executed-device FDT variance, checkpoint RNG provenance, zero warm-step H2D/D2H, and B5 300 K tests | fixed-step FP64 Heun on multilayer/MTJ stacks (`FP32`, `RK4`, `ABM3`, adaptive, `Relaxation`, and `H_therm` rejected without CPU fallback) |
| FEM | CPU | same canonical IR | partial (`mt19937_64` nodal + variational DG0 $W_i$) | 4-lane Boltzmann FDT and B5 300 K Voronoi + Prism6 MTJ development tests | dynamic FP64 Tet4 & `mixed_certificate_v3` Prism6 admitted; `Relaxation`/`Eigenmodes` rejected; materializes canonical `H_therm` |
| FEM | GPU | same canonical IR | partial (`splitmix64` Box–Muller CUDA + DG0 `ms_weighted_node_volumes`) | 4-lane Boltzmann FDT and B5 300 K Voronoi + Prism6 MTJ development tests (`CAP-THERM-GPU-001` closed for dynamic FP64 Heun) | fixed-step FP64 dynamic Tet4 & `mixed_certificate_v3` Prism6 only; `FP32`, GPU adaptive stepping, and `Relaxation`/`Eigenmodes` fail closed without CPU fallback |

(physics-thermal-noise-python-api)=
## Python API and stage-first example

### Public API parameters

| Python API | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR field |
|---|---|---|---|---|---|---|---|
| `fm.ThermalNoise.temperature` | `float` | required | $\mathrm{K}$ | finite strictly positive float ($T > 0$) | thermal bath temperature $T$ | FDM CPU/GPU (FP64) & FEM CPU/GPU (FP64 dynamic Heun) | `energy_terms[].temperature` |
| `fm.ThermalNoise.seed` | `int \| None` | `None` | $1$ | `None` (`system_entropy`, resolved to nonzero `resolved_seed`) or positive integer (`seed <= 0` rejected) | replay seed for per-lane RNG stream | FDM CPU/GPU & FEM CPU/GPU | `energy_terms[].seed` |
| `study.thermal_noise` | `(float, *, seed)` | required `temperature`, `seed=None` | $\mathrm{K}$ | delegates to `fm.ThermalNoise(temperature, seed=seed)` | stage-first thermal-noise authoring helper | FDM CPU/GPU & FEM CPU/GPU (FP64 dynamic Heun) | `energy_terms[]` |

### Stage-first example

```python
# %% Study, execution lane, and magnetic body
import fullmag as fm

nm = 1.0e-9
study = fm.study("thermal_noise_reference")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(cell_size=(2 * nm, 2 * nm, 2 * nm))
body = study.geometry(fm.Box(40 * nm, 20 * nm, 4 * nm), name="film")
body.Ms = 8.0e5
body.Aex = 13.0e-12
body.alpha = 0.02
body.m = fm.texture.uniform(1.0, 0.0, 0.0)

# %% Brown thermal field and fixed-step Heun physical-time stage
study.exchange()
study.thermal_noise(temperature=300.0, seed=123)
study.solver(integrator="heun", fix_dt=1.0e-15)
study.stages.add_run(stage_id="thermalize", until=1.0e-12)
```

Use a physical-time stage (`study.stages.add_run`), not deterministic energy minimization
(`add_relax`). A direct `H_therm` field output is materialized on FEM CPU and explicitly rejected
on FDM CPU/GPU (`crates/fullmag-plan/src/fdm.rs`); `H_eff` is the portable field observable across
lanes. For exact constructor arguments on `fm.ThermalNoise`, see
{doc}`/python-api/interactions/thermal-noise`.

(physics-thermal-noise-problem-ir)=
## ProblemIR

```json
{"kind": "thermal_noise", "temperature": 300.0, "seed": 123}
```

Omitting `seed` requests system entropy (`requested_seed_policy = "system_entropy"`), and the
runtime resolves a nonzero 64-bit `resolved_seed` recorded in execution provenance. `seed=0` is not
the same state and is rejected.

(physics-thermal-noise-validation)=
## Validation boundary

`ThermalNoise.temperature` must be finite and strictly positive. `ThermalNoise.seed` accepts
`None` or a positive integer (`seed <= 0` is rejected). Planner, runner, and native C++/CUDA checks
additionally validate lane support, cell/nodal volumes (and variational DG0 moments), fixed
timestep compatibility, observable legality (`H_therm` on FEM CPU only), and nonzero seed
availability. Development-build tests pass Boltzmann equipartition FDT across all four lanes and
B5 300 K Voronoi + Prism6 MTJ checks, while formal managed release qualification receipts remain
pending (`unvalidated`).

## Required numerical validation

- component mean compatible with zero;
- variance proportional to $T$, $\alpha$, $1/V$ (or $1/W_i$), and $1/\Delta t$;
- vanishing cross-component and cross-cell covariance;
- fixed-seed replay within one explicitly defined lane;
- rejected-step raw-draw reuse tests;
- macrospin equilibrium distribution and Boltzmann equipartition checks across all four lanes;
- timestep refinement under the selected stochastic interpretation;
- CPU/GPU statistical equivalence using confidence intervals, not sample equality.

(physics-thermal-noise-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

Requested intent preserves the authored `temperature` in kelvin, optional positive `seed` (or
`system_entropy` policy when omitted), and execution request. Resolved execution records the
selected solver, device, precision, integrator, resolved nonzero RNG seed, and capability decision.
Validation errors reject non-positive or non-finite temperatures, `seed=0`, conflicting temperature
declarations, and duplicate `ThermalNoise` terms before runtime. Unsupported combinations (such as
multilayer FDM or FEM GPU with `FP32`, GPU adaptive stepping with thermal noise, multilayer `RK4`
or `ABM3`, `H_therm` field exports on FDM, or thermal `Relaxation`/`Eigenmodes`) fail closed and are
never silently omitted or downgraded to CPU.

(physics-thermal-noise-implementation-mapping)=
## Implementation mapping

Python owns authoring and serialization (`packages/fullmag-py/src/fullmag/model/energy.py`,
`packages/fullmag-py/src/fullmag/world.py`), `ProblemIR` owns canonical intent, planners
(`crates/fullmag-plan/src/fdm.rs`, `crates/fullmag-plan/src/fem.rs`,
`crates/fullmag-plan/src/mesh.rs`, `crates/fullmag-plan/src/validate.rs`), runner checks
(`crates/fullmag-runner/src/lib.rs`, `crates/fullmag-runner/src/artifacts.rs`), and native topology
gates (`backends/fem/core/fem_mesh.cpp`) enforce temperature/seed consistency, `system_entropy`
provenance, integrator legality, and fail-closed lane boundaries, while backend solvers own
stochastic field sampling and variational DG0 moment scaling. Control Room parameter exposure is
tracked in {doc}`/frontend/capability-register`; parameters without a matching UI control are
configured in Python.

(physics-thermal-noise-limitations)=
## Limitations

Single-grid FDM GPU results at $T>0$ computed before 2026-12-22 used overlapping random words in
consecutive intervals. They violate the covariance above, contain a spurious drift of the
magnetization, and must be recomputed.

Formal managed release qualification receipts remain pending (`validation_state = "unvalidated"`),
and FEM GPU thermal support excludes `FP32`, adaptive stepping, and `Relaxation`/`Eigenmodes`. The
model does not provide longitudinal thermal fluctuations, temperature-dependent material laws, heat
transport, or LLB dynamics near $T_C$. These require separate coupled physics contracts.

(physics-thermal-noise-scientific-bibliography)=
## Scientific bibliography

1. W. F. Brown Jr., "Thermal Fluctuations of a Single-Domain Particle," *Physical Review*
   **130**(5), 1677–1686 (1963),
   [doi:10.1103/PhysRev.130.1677](https://doi.org/10.1103/PhysRev.130.1677).
2. J. L. García-Palacios and F. J. Lázaro, "Langevin-dynamics study of the dynamical properties
   of small magnetic particles," *Physical Review B* **58**(22), 14937–14958 (1998),
   [doi:10.1103/PhysRevB.58.14937](https://doi.org/10.1103/PhysRevB.58.14937).
3. J. Leliaert, J. Mulkers, J. De Clercq, A. Coene, M. Dvornik, and B. Van Waeyenberge,
   "Adaptively time stepping the stochastic Landau-Lifshitz-Gilbert equation at nonzero
   temperature: Implementation and validation in MuMax3," *AIP Advances* **7**(12) (2017),
   [doi:10.1063/1.5003957](https://doi.org/10.1063/1.5003957)
   (CC-BY OA, [arXiv:1709.01682](https://arxiv.org/abs/1709.01682)).
4. J. Leliaert, M. Dvornik, J. Mulkers, J. De Clercq, M. V. Milošević, and B. Van Waeyenberge,
   "Fast micromagnetic simulations on GPU—recent advances made with MuMax3," *Journal of Physics D:
   Applied Physics* **51**(12), 123002 (2018),
   [doi:10.1088/1361-6463/aaab1c](https://doi.org/10.1088/1361-6463/aaab1c)
   (CC-BY OA).

(physics-thermal-noise-source-code-index)=
## Source-code index

| Repository path | Stable symbol / area | Responsibility |
|---|---|---|
| [`packages/fullmag-py/src/fullmag/model/energy.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L611) | `class ThermalNoise` | public temperature and seed contract with canonical IR lowering |
| [`crates/fullmag-engine/src/fdm/cpu/fields.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields.rs#L390) | `thermal_field_add_into_soa` | FDM CPU SoA counter-based `splitmix64` Box–Muller thermal field |
| [`crates/fullmag-engine/src/fdm/cpu/fields.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields.rs#L709) | `thermal_field_add_into_step` | FDM CPU AoS step-indexed `splitmix64` Box–Muller thermal field |
| [`backends/fdm/gpu/cuda/interactions/demag_fp64.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/demag_fp64.cu#L246) | `combine_effective_field_fp64_kernel` | FDM GPU single-grid FP64 `cuRAND Philox4x32-10` thermal field combination |
| [`backends/fdm/gpu/cuda/interactions/demag_fp32.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/demag_fp32.cu#L231) | `combine_effective_field_fp32_kernel` | FDM GPU single-grid FP32 `cuRAND Philox4x32-10` thermal field combination |
| `backends/fdm/gpu/cuda/integrators/multilayer_heun.cu` | `generate_multilayer_thermal_noise_fp64_kernel` | variable-$\Delta z_l$ multilayer CUDA FP64 Philox thermal kernel with SplitMix64 layer/step keys |
| [`backends/fem/cpu/mfem/interactions/thermal_brown_sigma.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/thermal_brown_sigma.cpp#L21) | `thermal_brown_sigma` | fluctuation–dissipation standard deviation using bare $\gamma_{\mu0}$ |
| [`backends/fem/cpu/mfem/interactions/thermal_brown_sampler.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/thermal_brown_sampler.cpp#L107) | `refresh_thermal_brown_field` | FEM CPU `mt19937_64` nodal sampler with retry raw-draw reuse, variational DG0 weights, and `H_therm` output |
| [`backends/fem/gpu/cuda/interactions/thermal/thermal_kernels.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/thermal/thermal_kernels.cu#L104) | `fullmag_cuda_thermal_field_blocks` | FEM GPU `splitmix64` kernel with `ms_weighted_node_volumes` for dynamic FP64 Heun |
| [`backends/fem/gpu/cuda/fields/vector_field_kernels.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/fields/vector_field_kernels.cu#L248) | `fullmag_cuda_accumulate_heff_fused_xyz` | FEM GPU single-launch fused `H_eff` combiner |
| `backends/fem/gpu/cuda/integrators/rk/rk_thermal_field.cu` | `gpu_rk_compute_thermal_field_contribution` | FEM GPU RK device-resident thermal cache, validation, and kernel dispatch |
