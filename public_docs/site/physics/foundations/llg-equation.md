---
title: Landau–Lifshitz–Gilbert equation
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-11-26
reviewed_revision: 752450f8d259ab97c76c36fe666d5474b02abe9a
source_of_truth: packages/fullmag-py/src/fullmag/model/dynamics.py and backends/fem/cpu/mfem/integrators/llg_rhs.cpp
---

(public-docs-physics-foundations-llg-equation)=
(foundation-llg-problem-statement)=
# Landau–Lifshitz–Gilbert equation

(physics-foundations-llg-equation-problem-statement)=
<!-- (problem-statement)= -->
## 1. Physical problem and overview

The Landau–Lifshitz–Gilbert (LLG) equation describes how the magnetization direction changes in a magnetic field. The field causes precession, and damping turns the magnetization toward the field. Optional spin torques also change the direction. At each magnetic point the reduced magnetization $\mathbf{m}(\mathbf{x},t)$ has unit length.

This document specifies:

1. the physical and mathematical formulation of the implicit Gilbert equation and the explicit Landau–Lifshitz–Gilbert ordinary differential equation solved by the runtime,
2. the H-field gyromagnetic convention $\gamma_0 > 0$, local Gilbert damping $\alpha(\mathbf{x}) \ge 0$, precession switch $s_{\mathrm{prec}} \in \{0, 1\}$, `FrozenSpins` right-hand-side projection, and direct torque extensions $\boldsymbol{\tau}_{\mathrm{direct}}$,
3. the discrete normalization invariant, conservative torque orthogonality, energy dissipation rate, and First-Same-As-Last (FSAL) stage-reuse rules,
4. the complete public Python DSL (`fm.LLG`, `fm.AdaptiveTimestep`, `fm.FieldRefreshPolicy`, and `study.solver(...)`), `ProblemIR` serialization, and verified source-code index across FEM/FDM CPU/GPU lanes.

(physics-foundations-llg-equation-governing-equations)=
<!-- (governing-equations)= -->
## 2. Governing equations

Let $\Omega_m \subset \mathbb{R}^3$ denote the ferromagnetic support where $M_s(\mathbf{x}) > 0$. The dimensional magnetization is parameterized by the saturation magnetization $M_s$ and the dimensionless unit-vector field $\mathbf{m}$:

```{math}
:label: eq-llg-reduced-magnetization
\mathbf{M}(\mathbf{x}, t) = M_s(\mathbf{x})\,\mathbf{m}(\mathbf{x}, t),
\qquad
\|\mathbf{m}(\mathbf{x}, t)\|_2 = 1.
```

The equation separates the fixed local magnitude $M_s$ from the direction $\mathbf{m}$. It applies in magnetic material, where $M_s>0$.

In implicit Gilbert form with H-field gyromagnetic constant $\gamma_0 > 0$ and dimensionless Gilbert damping $\alpha \ge 0$, the local magnetization evolves according to

```{math}
:label: eq-gilbert-implicit
\frac{\partial \mathbf{m}}{\partial t}
=
-\gamma_0\,\mathbf{m} \times \mathbf{H}_{\mathrm{eff}}
+
\alpha\,\mathbf{m} \times \frac{\partial \mathbf{m}}{\partial t}.
```

The first cross product turns the magnetization around the effective field. The second term is Gilbert damping, which depends on the magnetization rate itself. This dependence makes the equation implicit.

Taking the cross product of {eq}`eq-gilbert-implicit` with $\mathbf{m}$, using the vector triple product $\mathbf{m} \times (\mathbf{m} \times \mathbf{v}) = (\mathbf{m}\cdot\mathbf{v})\mathbf{m} - \|\mathbf{m}\|_2^2\mathbf{v}$, and enforcing $\mathbf{m}\cdot \partial_t \mathbf{m} = 0$ on the unit sphere yields the explicit Landau–Lifshitz–Gilbert right-hand side evaluated by Fullmag's time integrators:

```{math}
:label: eq-llg-explicit
\frac{\partial \mathbf{m}}{\partial t}
=
-\frac{\gamma_0}{1 + \alpha^2}
\left[
s_{\mathrm{prec}}\,\mathbf{m} \times \mathbf{H}_{\mathrm{eff}}
+
\alpha\,\mathbf{m} \times \left(\mathbf{m} \times \mathbf{H}_{\mathrm{eff}}\right)
\right]
+
\boldsymbol{\tau}_{\mathrm{direct}}(\mathbf{m}, \mathbf{x}, t).
```

Solving for the rate separates precession from damping. The factor $s_{\mathrm{prec}}$ enables precession during physical time evolution. The final term adds any direct torque rates in the explicit form.

Here $s_{\mathrm{prec}} = 1$ for physical time-domain integration and $s_{\mathrm{prec}} = 0$ when pure-damping overdamped relaxation is selected (`llg_overdamped` with precession disabled), and $\boldsymbol{\tau}_{\mathrm{direct}}$ collects active spin-transfer, spin–orbit, and drift–diffusion transport torques after a single Gilbert-to-explicit conversion $(\mathbf{T}_G + \alpha\,\mathbf{m}\times\mathbf{T}_G)/(1+\alpha^2)$. When `fm.FrozenSpins` is active on a stage, the right-hand side is projected to zero ($\partial_t\mathbf{m}_i = \mathbf{0}$) on every frozen magnetic degree of freedom after torque assembly so frozen spins remain fixed while still participating in exchange, DMI, and demagnetizing interactions.

For any conservative micromagnetic free energy $E[\mathbf{m}]$, the deterministic effective field is the negative variational derivative with respect to $\mu_0 \mathbf{M}$:

```{math}
:label: eq-llg-effective-field
\mathbf{H}_{\mathrm{eff}}(\mathbf{x}, t)
=
-\frac{1}{\mu_0 M_s(\mathbf{x})}
\frac{\delta E[\mathbf{m}]}{\delta \mathbf{m}(\mathbf{x}, t)}.
```

The derivative measures how the energy changes when the local magnetization direction changes. The factor $\mu_0 M_s$ converts this energy derivative per unit volume to a magnetic field strength.

Because every term on the right-hand side of {eq}`eq-llg-explicit` is constructed as $\mathbf{m} \times (\cdots)$, the continuous dynamics strictly preserves the sphere constraint:

```{math}
:label: eq-llg-norm-invariant
\frac{1}{2}\frac{\partial}{\partial t}\|\mathbf{m}(\mathbf{x}, t)\|_2^2
=
\mathbf{m}(\mathbf{x}, t)\cdot \frac{\partial \mathbf{m}(\mathbf{x}, t)}{\partial t}
=
0.
```

The rate is perpendicular to $\mathbf{m}$, so the continuous equation preserves its length. A numerical time step can introduce small deviations, which the steppers control by normalization.

Under a stationary external field and zero direct current torque ($\boldsymbol{\tau}_{\mathrm{direct}} = \mathbf{0}$), the micromagnetic free energy decreases monotonically along solutions of {eq}`eq-llg-explicit`:

```{math}
:label: eq-llg-energy-dissipation
\frac{\mathrm{d}E}{\mathrm{d}t}
=
-\int_{\Omega_m} \mu_0 M_s(\mathbf{x})\,
\frac{\alpha(\mathbf{x})\,\gamma_0}{1 + \alpha(\mathbf{x})^2}
\left\|\mathbf{m}(\mathbf{x}, t) \times \mathbf{H}_{\mathrm{eff}}(\mathbf{x}, t)\right\|_2^2
\,\mathrm{d}V
\le 0.
```

For nonnegative damping and a positive gyromagnetic ratio, the integrand is nonnegative. The minus sign therefore makes the energy decrease or remain constant. This conclusion requires a time-independent energy and no direct drive.

```{figure} /_static/diagrams/llg-precession-damping-sphere.svg
:alt: Three-panel numerically computed diagram of LLG dynamics on the unit sphere S^2: (a) 3D helical precession trajectory (s_prec = 1) vs geodesic overdamped trajectory (s_prec = 0) and tangent precession/damping torque vectors; (b) monotonic free-energy decay and Larmor oscillation curves; and (c) discrete Runge-Kutta radial drift and renormalization back onto S^2.
:width: 100%
:name: fig-llg-precession-damping-sphere
:figclass: fm-physics-figure

Numerically integrated LLG dynamics ($\alpha = 0.28$, $\mathbf{H}_{\mathrm{eff}} \parallel +\hat{\mathbf{z}}$): **(a)** 3D orthographic projection on $\mathbb{S}^2$ comparing physical helical damped precession ($s_{\mathrm{prec}} = 1$) with pure-damping geodesic relaxation ($s_{\mathrm{prec}} = 0$, `llg_overdamped`) and tangent torque vectors in $T_{\mathbf{m}}\mathbb{S}^2$; **(b)** monotonic normalized energy dissipation $E(t)/E_0$, axial relaxation $m_z(t)$, and Larmor oscillation envelope $m_x(t)^2$; **(c)** $\mathcal{O}(\Delta t^{p+1})$ explicit RK radial drift and renormalization back onto $\mathbb{S}^2$ (`normalize_aos_field`, `norm_tolerance`, `max_spin_rotation`; see Landau & Lifshitz 1935, Gilbert 2004, and Abert 2019, [arXiv:1810.12365](https://arxiv.org/abs/1810.12365)).
```

(physics-foundations-llg-equation-symbols-and-si-units)=
<!-- (symbols-and-si-units)= -->
## 3. Symbols and SI units

| Symbol | Meaning | SI unit | Notes |
| --- | --- | --- | --- |
| $\mathbf{m}$ | Reduced magnetization vector | $1$ | Unit vector in magnetic cells/nodes, $\mathbf{0}$ in vacuum |
| $\mathbf{M}$ | Dimensional magnetization vector | $\mathrm{A\,m^{-1}}$ | $\mathbf{M} = M_s \mathbf{m}$ |
| $M_s$ | Saturation magnetization | $\mathrm{A\,m^{-1}}$ | Region-owned positive material property |
| $\mathbf{H}_{\mathrm{eff}}$ | Total effective magnetic field | $\mathrm{A\,m^{-1}}$ | Sum of active interaction fields |
| $\gamma_0$ | Reduced gyromagnetic ratio (`gamma`) | $\mathrm{m\,A^{-1}\,s^{-1}}$ | Default $2.211\times 10^{5}\,\mathrm{m\,A^{-1}\,s^{-1}} \approx \mu_0 \lvert\gamma_e\rvert$ |
| $\alpha$ | Gilbert damping parameter | $1$ | Non-negative material scalar or spatial field (including absorbing layers) |
| $s_{\mathrm{prec}}$ | Precession factor | $1$ | $1$ in physical time evolution; $0$ in pure-damping relaxation |
| $\boldsymbol{\tau}_{\mathrm{direct}}$ | Direct current-induced spin-torque rate | $\mathrm{s^{-1}}$ | Optional Slonczewski, Zhang–Li, SOT, and drift–diffusion contributions |
| $E$ | Total micromagnetic free energy | $\mathrm{J}$ | Volume integral of active energy densities |
| $\mu_0$ | Vacuum permeability | $\mathrm{N\,A^{-2}}$ | $4\pi \times 10^{-7}\,\mathrm{N\,A^{-2}}$ |
| $t$ | Physical simulation time | $\mathrm{s}$ | Independent time variable |

(physics-foundations-llg-equation-assumptions-and-validity)=
<!-- (assumptions-and-validity)= -->
## 4. Assumptions and limits of validity

- **Constant local saturation magnitude**: The LLG equation assumes $\|\mathbf{M}(\mathbf{x}, t)\|_2 = M_s(\mathbf{x})$ at temperatures well below the Curie temperature $T_C$. Longitudinal magnitude fluctuations require Landau–Lifshitz–Bloch (LLB) extensions not modeled by {eq}`eq-llg-explicit`.
- **Local isotropic damping**: The Gilbert parameter $\alpha(\mathbf{x}) \ge 0$ enters as a scalar factor per cell or node (which may vary spatially via `Material.alpha_field` or `fm.AbsorbingBoundaryLayer`) rather than a full anisotropic damping tensor.
- **Discrete sphere renormalization**: Explicit Runge–Kutta stages accumulate $\mathcal{O}(\Delta t^{p+1})$ radial drift off $\mathbb{S}^2$. Both CPU and GPU steppers re-normalize active spins to $\|\mathbf{m}_i\|_2 = 1$ at stage/step boundaries and enforce the optional `norm_tolerance` and `max_spin_rotation` guards during adaptive stepping (`LLG-TD-MAX-ERR-V1`).
- **Precession switch provenance**: Disabling precession ($s_{\mathrm{prec}} = 0$) accelerates convergence toward a local energy minimum in `llg_overdamped` relaxation but alters the transient trajectory and saddle-basin capture relative to physical damped precession ($s_{\mathrm{prec}} = 1$).
- **Frozen-spin projection**: `fm.FrozenSpins` zeros the post-torque RHS on frozen degrees of freedom while preserving their magnetostatic, exchange, and chiral fields acting on neighboring free spins.

(physics-foundations-llg-equation-python-api)=
<!-- (python-api)= -->
## 5. Python API and parameter contract

### Canonical stage-workflow configuration (`study.solver(...)`)

```text
study.solver(
    *,
    fix_dt: float | None = None,
    dt_initial: float | None = None,
    dt_max: float | None = None,
    max_err: float | None = None,
    adaptive_timestep: AdaptiveTimestep | None = None,
    dt: float | None = None,
    max_error: float | None = None,
    dt_min: float | None = None,
    integrator: str | None = None,
    gamma: float | None = None,
    g: float | None = None,
    demag_interval_s: float | None = None,
) -> StudyBuilder
```

### Explicit dynamics objects (`fm.LLG`, `fm.AdaptiveTimestep`, `fm.FieldRefreshPolicy`)

```text
fm.LLG(
    *,
    gamma: float = 2.211e5,
    integrator: str = "auto",
    fixed_timestep: float | None = None,
    adaptive_timestep: AdaptiveTimestep | None = None,
    field_refresh: FieldRefreshPolicy | None = None,
)
```

| Python parameter | Type | Default | SI unit | Validation / constraints | Physical / numerical meaning | Backend support | `ProblemIR` mapping |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `LLG.gamma` | `float` | `2.211e5` | $\mathrm{m\,A^{-1}\,s^{-1}}$ | finite and $> 0$ | reduced gyromagnetic ratio $\gamma_0$ in H-field convention | FEM/FDM CPU/GPU | `study.dynamics.gyromagnetic_ratio` |
| `LLG.integrator` | `str` | `"auto"` | $1$ | `"heun"`, `"rk4"`, `"rk23"`, `"rk45"`, `"abm3"`, `"coupled_imex_ark2"`, `"auto"` (aliases `"dp54"` $\to$ `"rk45"`, `"bs23"`/`"rk32"` $\to$ `"rk23"`) | time-integration scheme request | FEM: `heun`/`rk4`/`rk23`/`rk45`/`auto`; FDM adds `abm3` and `coupled_imex_ark2` (transient M3 spin transport) | `study.dynamics.integrator` |
| `LLG.fixed_timestep` | `float \| None` | `None` | $\mathrm{s}$ | finite and $> 0$; mutually exclusive with `adaptive_timestep`; planner enforces integrator compatibility | constant integration step $\Delta t$ for fixed-step methods | FEM/FDM CPU/GPU on fixed-step methods | `study.dynamics.fixed_timestep` |
| `LLG.adaptive_timestep` | `AdaptiveTimestep \| None` | `None` | $1$ | valid `AdaptiveTimestep`; allowed on `"rk23"`, `"rk45"`, `"coupled_imex_ark2"`, and `"auto"`, rejected on `"heun"`, `"rk4"`, `"abm3"` | embedded RK or coupled ARS step-doubling adaptive step-size controller contract | FEM/FDM CPU/GPU on `rk23`/`rk45`/`auto`; FDM CPU on `coupled_imex_ark2` | `study.dynamics.adaptive_timestep` |
| `AdaptiveTimestep.max_spin_rotation` | `float \| None` | `None` | $\mathrm{rad}$ | finite and $> 0$ when set | maximum allowed per-step spin rotation angle guard | FEM/FDM adaptive lanes supporting step guards | `study.dynamics.adaptive_timestep.max_spin_rotation` |
| `AdaptiveTimestep.norm_tolerance` | `float \| None` | `None` | $1$ | finite and $> 0$ when set | maximum allowed pre-renormalization $\lVert\mathbf{m}\rVert_2 - 1$ drift guard | FEM/FDM adaptive lanes supporting step guards | `study.dynamics.adaptive_timestep.norm_tolerance` |
| `LLG.field_refresh` | `FieldRefreshPolicy \| None` | `None` | $1$ | valid `FieldRefreshPolicy` with positive `demag_interval_s` | optional demagnetization field refresh cadence | FEM CPU; refused on the FEM GPU; subject to planner checks | `study.dynamics.field_refresh` |
| `Material.alpha` | `float \| FieldSpec` | material-dependent | $1$ | finite and $\ge 0$ | dimensionless Gilbert damping $\alpha(\mathbf{x})$ | FEM/FDM CPU/GPU | `materials[].alpha` |
| `Material.Ms` | `float \| FieldSpec` | material-dependent | $\mathrm{A\,m^{-1}}$ | finite and $> 0$ | saturation magnetization $M_s(\mathbf{x})$ | FEM/FDM CPU/GPU | `materials[].ms` |

Note: `fullmag.model.dynamics.INTEGRATOR_ALIASES` normalizes `"dp54"` to `"rk45"`, and `"bs23"` or `"rk32"` to `"rk23"`. `ADAPTIVE_INTEGRATORS` is `{"rk23", "rk45", "coupled_imex_ark2"}`: `rk23` and `rk45` use embedded Runge–Kutta error estimation, while `coupled_imex_ark2` uses ARS(2,3,2) step-doubling (comparing one full coupled step against two half steps scaled by $1/3$) for transient M3 spin drift–diffusion coupling on FDM CPU.

```python
# %%
import fullmag as fm

nm = 1.0e-9
study = fm.study("llg_precession_reference")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(cell_size=(5 * nm, 5 * nm, 5 * nm))
film = study.geometry(fm.Box(size=(100 * nm, 25 * nm, 5 * nm)), name="permalloy")
film.Ms = 8.0e5
film.Aex = 1.3e-11
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.1, 0.0)

study.demag()
study.exchange()
study.b_ext(20e-3, 2e-3, 0.0)
adaptive_policy = fm.AdaptiveTimestep(
    atol=1e-6,
    rtol=1e-4,
    dt_initial=1e-13,
    dt_min=1e-15,
    dt_max=5e-12,
    safety=0.9,
    growth_limit=2.0,
    shrink_limit=0.2,
    max_spin_rotation=0.25,
    norm_tolerance=1e-3,
)
study.solver(
    integrator="rk45",
    gamma=2.211e5,
    adaptive_timestep=adaptive_policy,
)
study.stages.add_run(
    until=0.5e-9,
    stage_id="precession",
).autosave(
    fm.StageAutosave(fields=[fm.FieldAutosave("m", every=50e-12)])
)

llg_ir = fm.LLG(
    gamma=2.211e5,
    integrator="rk45",
    adaptive_timestep=adaptive_policy,
).to_ir()
assert llg_ir["kind"] == "llg"
assert llg_ir["integrator"] == "rk45"
assert llg_ir["gyromagnetic_ratio"] == 2.211e5
```

(physics-foundations-llg-equation-problem-ir)=
<!-- (problem-ir)= -->
## 6. `ProblemIR` and canonical script representation

The `LLG` policy serializes into `study.dynamics` inside `ProblemIR`:

```json
{
  "kind": "llg",
  "gyromagnetic_ratio": 221100.0,
  "integrator": "rk45",
  "fixed_timestep": null,
  "adaptive_timestep": {
    "tolerance_mode": "advanced",
    "atol": 1e-06,
    "rtol": 0.0001,
    "dt_initial": 1e-13,
    "dt_min": 1e-15,
    "safety": 0.9,
    "growth_limit": 2.0,
    "shrink_limit": 0.2,
    "dt_max": 5e-12,
    "max_spin_rotation": 0.25,
    "norm_tolerance": 0.001
  }
}
```

(physics-foundations-llg-equation-round-trip-and-failure-semantics)=
<!-- (round-trip-and-failure-semantics)= -->
## 7. Round-trip, provenance, and failure semantics

- **Requested intent vs. resolved execution**: Setting `integrator="auto"` preserves `"auto"` in `ProblemIR` (`requested intent`) while the planner records the concrete resolved integrator (`rk45` on adaptive time evolution) and execution lane in the runtime receipt (`resolved execution`).
- **Validation errors**: Non-positive `gamma`, non-positive `Ms`, negative `alpha`, simultaneous `fixed_timestep` and `adaptive_timestep`, or passing `adaptive_timestep` to non-adaptive fixed-step methods (`heun`, `rk4`, `abm3`) raise immediate `ValueError` validation errors in Python, while incompatible `fixed_timestep` and adaptive-integrator combinations are rejected downstream by the Rust planner.
- **Unsupported combinations**: Requesting FDM-only integrators (`abm3`, `coupled_imex_ark2`) on `target="fem"` or forcing GPU execution without a qualified native kernel fails closed without silent CPU fallback.

(physics-foundations-llg-equation-discrete-realization)=
<!-- (discrete-realization)= -->
## 8. Discrete realization and numerical operators

After spatial discretization of $\mathbf{H}_{\mathrm{eff}}$ on either an unstructured finite-element mesh (FEM) or a uniform Cartesian grid (FDM), {eq}`eq-llg-explicit` becomes a coupled system of ordinary differential equations $\dot{\mathbf{m}}_i = \mathbf{f}_i(\mathbf{m}, t)$ over all active magnetic degrees of freedom $i \in \mathcal{A}$:

- **FEM CPU (`backends/fem/cpu/mfem/integrators/llg_rhs.cpp`)**: Evaluates the nodewise LLG right-hand side `llg_rhs_aos` on active magnetic nodes using the assembled nodal effective field $\mathbf{H}_{\mathrm{eff},i}$ and optional stage transport torques (`add_transport_stage_rhs`, with `FrozenSpins` masking).
- **FEM GPU (`backends/fem/gpu/cuda/integrators/llg/llg_rhs_kernels.cu`)**: Evaluates the fused device kernel `fullmag_cuda_llg_rhs_fused` directly on device-resident SoA/AoS buffers without host readback during explicit RK stage execution. On autonomous/deterministic stages (`gpu_rk_rhs_allows_fsal_reuse`), Heun, RK4, and PBC-reduced GPU steppers reuse the accepted final stage evaluation as $k_0$ of the next step (FSAL, reducing RHS evaluations per step from $3\to 2$ for Heun and $5\to 4$ for RK4) alongside a two-step linear magnetostatic potential predictor and fused short-range effective-field evaluation (see {ref}`numerical-methods-performance-fem-gpu-demag` and {ref}`numerical-methods-performance-fem-gpu-kernels`).
- **FDM CPU (`crates/fullmag-engine/src/fdm/cpu/integrators.rs`)**: Evaluates the cell-centered LLG right-hand side across active cells $M_{s,i} > 0$, supporting explicit `heun`, `rk4`, `rk23`, `rk45`, fixed-step `abm3`, and adaptive ARS(2,3,2) `coupled_imex_ark2` (for transient M3 spin drift–diffusion; coupled magnetoelastic elastodynamics remains planner-rejected).
- **FDM GPU (`backends/fdm/gpu/cuda/`)**: Evaluates device-resident FP64/FP32 CUDA LLG steppers (`heun`, `rk4`, `rk23`, `rk45`, `abm3`). On FP64 RK45, local prescribed spin torques (`SlonczewskiSTT` and `PrescribedSpinOrbitTorque`) are fused directly into the CUDA field/RHS stage kernel (`add_prescribed_spin_torques_fp64` in `backends/fdm/gpu/cuda/integrators/prescribed_spin_torques_fp64.cuh`), while `ZhangLiSTT` uses its separate gradient stencil kernel and `FrozenSpins` projection runs after torque assembly (see {ref}`numerical-methods-performance-fdm-core` and {ref}`numerical-methods-performance-fdm-transport`).

(physics-foundations-llg-equation-implementation-mapping)=
<!-- (implementation-mapping)= -->
## 9. Backend and device implementation mapping

| Solver | Device | Support status | Implementation notes |
| --- | --- | --- | --- |
| FEM | CPU | `documented` | Native MFEM nodewise `llg_rhs_aos` and explicit RK (`heun`, `rk4`, `rk23`, `rk45`) in `backends/fem/cpu/mfem/integrators/`. |
| FEM | GPU | `source-backed` | Device-resident CUDA kernel `fullmag_cuda_llg_rhs_fused`, adaptive RK attempt loop, Heun/RK4/PBC FSAL `k0` reuse, and fused short-range `H_eff`; executed-device qualification is reported per run. |
| FDM | CPU | `documented` | Reference Cartesian SoA LLG evaluator with `heun`, `rk4`, `rk23`, `rk45`, `abm3`, and adaptive `coupled_imex_ark2` (transient M3 spin transport). |
| FDM | GPU | `source-backed` | CUDA LLG steppers (`heun`, `rk4`, `rk23`, `rk45`, `abm3`) with fused FP64 RK45 prescribed spin torques (`add_prescribed_spin_torques_fp64`); parity and device qualification depend on precision and active interactions. |

- **Control Room Dynamics & Solver Inspector**: Exposes `gamma`, `integrator`, fixed vs. adaptive timestep mode, and `AdaptiveTimestep` tolerances (`atol`, `rtol`, `dt_initial`, `dt_min`, `dt_max`, `safety`, `growth_limit`, `shrink_limit`).
- **Control Room Material Inspector**: Exposes region-level `Ms` ($\mathrm{A\,m^{-1}}$) and Gilbert damping `alpha` ($1$).

(physics-foundations-llg-equation-validation)=
<!-- (validation)= -->
## 10. Validation and benchmark gates

- **Analytical macrospin precession**: Verified against exact Larmor frequency $f_0 = \gamma_0 H_0 / [2\pi(1+\alpha^2)]$ and exponential relaxation envelope in `packages/fullmag-py/tests/test_llg_solver_contract.py` and `backends/fem/tests/llg_rhs_contract.cpp`.
- **Standard Problem #4 & #5**: Validated across FEM and FDM lanes in `packages/fullmag-py/tests/test_standard_problem_4_fem.py`, `test_standard_problem_5_fdm.py`, and `test_standard_problem_5_fem.py`.
- **FEM GPU FSAL and short-range parity**: Verified on RTX 4080 SUPER (Heun/RK4 FSAL `k0` reuse with `max|Δm| <= 2.85e-11` vs baseline; 50-step RK4 fused `H_eff` + FMA exchange + BlockReduce DMI with `max_rel(m) = 4.53e-16` and `max_rel(H_eff) = 1.65e-15`).

(physics-foundations-llg-equation-limitations)=
<!-- (limitations)= -->
## 11. Known limitations and operational constraints

- **Zero-saturation vacuum regions**: Cells or nodes outside the magnetic domain ($M_{s,i} = 0$) are excluded from the active set $\mathcal{A}$ and maintain $\dot{\mathbf{m}}_i = \mathbf{0}$. Authored `fm.Material.Ms` must be strictly positive ($> 0$).
- **Explicit exchange stiffness**: On fine meshes or grids, the exchange operator eigenvalues scale as $\mathcal{O}(h^{-2})$, bounding the maximum stable explicit Runge–Kutta timestep (`LLG-TD-STIFF-V1`).
- **Stochastic thermal and callback fields**: When stochastic Brown thermal fluctuations, time-dependent external/antenna drives that change across step boundaries, or callback-driven stage currents are active, First-Same-As-Last (FSAL) stage reuse is automatically disabled (`gpu_rk_rhs_allows_fsal_reuse`).

(physics-foundations-llg-equation-scientific-bibliography)=
<!-- (scientific-bibliography)= -->
## 12. Scientific bibliography

1. L. D. Landau and E. M. Lifshitz, "On the theory of the dispersion of magnetic permeability in ferromagnetic bodies," *Phys. Z. Sowjetunion* **8**, 153–169 (1935); reprinted in *Perspectives in Theoretical Physics*, 51–65 (1992), [doi:10.1016/B978-0-08-036364-6.50008-9](https://doi.org/10.1016/B978-0-08-036364-6.50008-9).
2. T. L. Gilbert, "A Phenomenological Theory of Damping in Ferromagnetic Materials," *IEEE Transactions on Magnetics* **40**(6), 3443–3449 (2004). [doi:10.1109/TMAG.2004.836740](https://doi.org/10.1109/TMAG.2004.836740).
3. W. F. Brown Jr., *Micromagnetics*, Interscience Publishers (Wiley), New York, 1963. [WorldCat record](https://search.worldcat.org/title/536451).
4. A. Baker, M. Beg, G. Ashton, M. Albert, D. Chernyshenko, W. Wang, S. Zhang, M.-A. Bisotti, M. Franchin, C. L. Hu, R. Stamps, T. Hesjedal, and H. Fangohr, "Proposal of a micromagnetic standard problem for ferromagnetic resonance simulations," *Journal of Magnetism and Magnetic Materials* **421**, 428–439 (2017). [doi:10.1016/j.jmmm.2016.08.009](https://doi.org/10.1016/j.jmmm.2016.08.009) · [arXiv:1603.05419 (OA)](https://arxiv.org/abs/1603.05419).
5. J. Leliaert, J. Mulkers, J. De Clercq, A. Coene, M. Dvornik, and B. Van Waeyenberge, "Adaptively time stepping the stochastic Landau-Lifshitz-Gilbert equation at nonzero temperature: Implementation and validation in MuMax3," *AIP Advances* **7**(12) (2017). [doi:10.1063/1.5003957](https://doi.org/10.1063/1.5003957) · [Open Access (CC-BY PDF)](https://aip.scitation.org/doi/pdf/10.1063/1.5003957) · [arXiv:1709.01682](https://arxiv.org/abs/1709.01682).
6. C. Abert, "Micromagnetics and spintronics: models and numerical methods," *The European Physical Journal B* **92**(6), 120 (2019). [doi:10.1140/epjb/e2019-90599-6](https://doi.org/10.1140/epjb/e2019-90599-6) · [Open Access (CC-BY PDF)](https://link.springer.com/content/pdf/10.1140/epjb/e2019-90599-6.pdf) · [arXiv:1810.12365](https://arxiv.org/abs/1810.12365).
7. N. J. Mauser, C.-M. Pfeiler, D. Praetorius, and M. Ruggeri, "Unconditional well-posedness and IMEX improvement of a family of predictor-corrector methods in micromagnetics," *Applied Numerical Mathematics* **180**, 33–54 (2022). [doi:10.1016/j.apnum.2022.05.008](https://doi.org/10.1016/j.apnum.2022.05.008) · [Open Access (CC-BY PDF)](https://www.sciencedirect.com/science/article/pii/S0168927422001313/pdf) · [arXiv:2112.00451](https://arxiv.org/abs/2112.00451).

(physics-foundations-llg-equation-source-code-index)=
<!-- (source-code-index)= -->
## 13. Source-code index

| Layer | File | Symbol / entrypoint | Responsibility |
| --- | --- | --- | --- |
| Python DSL | [`packages/fullmag-py/src/fullmag/model/dynamics.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/dynamics.py#L159) | [`class LLG`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/dynamics.py#L159) | Public LLG contract, integrator normalization, and `ProblemIR` serialization |
| Python DSL | [`packages/fullmag-py/src/fullmag/model/dynamics.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/dynamics.py#L45) | [`class AdaptiveTimestep`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/dynamics.py#L45) | Embedded RK and coupled ARS step-doubling tolerances, rotation and norm guards |
| Python DSL | [`packages/fullmag-py/src/fullmag/model/dynamics.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/dynamics.py#L142) | [`class FieldRefreshPolicy`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/dynamics.py#L142) | Demagnetization field-refresh cadence policy |
| Python DSL | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L6439) | [`class StudyBuilder`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L6439) | Stage-workflow `.solver(...)` configuration and `ProblemIR` compilation |
| Native FEM CPU | [`backends/fem/cpu/mfem/integrators/llg_rhs.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/integrators/llg_rhs.cpp#L31) | [`llg_rhs_aos`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/integrators/llg_rhs.cpp#L31) | Native FEM CPU nodewise LLG right-hand-side kernel |
| Native FEM GPU | [`backends/fem/gpu/cuda/integrators/llg/llg_rhs_kernels.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/llg/llg_rhs_kernels.cu#L84) | [`fullmag_cuda_llg_rhs_fused`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/llg/llg_rhs_kernels.cu#L84) | Native FEM CUDA fused LLG right-hand-side kernel |
| Native FEM GPU | [`backends/fem/gpu/cuda/integrators/rk/rk_fsal_policy.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_fsal_policy.cpp#L98) | [`gpu_rk_rhs_allows_fsal_reuse`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_fsal_policy.cpp#L98) | FEM GPU FSAL stage-reuse eligibility guard |
| Native FDM GPU | [`backends/fdm/gpu/cuda/integrators/prescribed_spin_torques_fp64.cuh`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/integrators/prescribed_spin_torques_fp64.cuh#L7) | [`add_prescribed_spin_torques_fp64`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/integrators/prescribed_spin_torques_fp64.cuh#L7) | Fused FP64 CUDA RK45 prescribed Slonczewski and SOT torque accumulation |
