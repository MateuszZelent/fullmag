---
title: Frequency Response
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-11-26
reviewed_revision: 3987b8ef098c9b03602352f29e54af4aec5c55e1
---

(public-docs-python-api-studies-frequency-response)=
# Frequency Response

(python-api-studies-frequency-response-problem-statement)=
## 1. Physical problem and solver family

Use `study.stages.add_frequency_response(...)` to calculate the amplitude
and phase of the response to a small RF field. Supply the drive frequencies
in Hz. For a strong drive that changes the resonance, see
{doc}`nonlinear-orbits`.

Use `excitation_field_au_per_m` for field strength in A/m, or
`excitation_field_t` for flux density in tesla. If you give both, the
tesla value takes precedence. Fullmag divides it by $\mu_0$ when it
writes the field strength to `ProblemIR`. Use `excitation_spatial_profile`
when the drive varies across the sample.

See {doc}`the response solver <../../numerical-methods/frequency-domain/response-solver>`
for the linear system and {ref}`numerical-methods-performance-fem-spectral-multiphysics`
for CPU and GPU solver choices.

(python-api-studies-frequency-response-governing-equations)=
## 2. Governing equations

For a small harmonic field $\delta\mathbf h_{\mathrm{ext}}(\mathbf r,t)=\Re\{\widehat{\mathbf h}_{\mathrm{ext}}(\mathbf r)\mathrm e^{\mathrm i\omega t}\}$, the tangent-plane response $\widehat{\mathbf q}$ satisfies the forced linear system at $\omega=2\pi f$

```{math}
:label: eq-studies-frequency-response-system

\mathsf{A}(\omega)\,\widehat{\mathbf{q}}(\omega) = \widehat{\mathbf{b}}(\omega), \qquad \mathsf{A}(\omega) = \mathsf{K} + \mathrm{i}\omega\mathsf{G}, \qquad \widehat{\mathbf{b}}(\omega) = \mathsf{C}\,\widehat{\mathbf{h}}_{\mathrm{ext}}\,\mathrm{e}^{\mathrm{i}\phi_{\mathrm{drive}}}
```

The stiffness matrix $\mathsf K$ and the gyrotropic and damping matrix $\mathsf G$ describe the linearized dynamics. The projection $\mathsf C$ maps the applied field into the tangent-plane forcing. Solving the system at each frequency gives the complex response and hence its amplitude and phase.

(python-api-studies-frequency-response-symbols-and-si-units)=
## 3. Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $f$ | prescribed harmonic drive frequency (`frequencies_hz`) | $\mathrm{Hz}$ |
| $\omega$ | angular drive frequency $2\pi f$ | $\mathrm{rad\,s^{-1}}$ |
| $\widehat{\mathbf{h}}_{\mathrm{ext}}$ | transverse excitation field amplitude (`excitation_field_au_per_m`) | $\mathrm{A\,m^{-1}}$ |
| $\phi_{\mathrm{drive}}$ | global harmonic drive phase (`excitation_phase_rad`) | $\mathrm{rad}$ |
| $\mathsf{A}(\omega)$ | shifted complex tangent response operator | $\mathrm{rad\,s^{-1}}$ |
| $\mathsf{K}$ | linearized effective-field stiffness operator | $\mathrm{rad\,s^{-1}}$ |
| $\mathsf{G}$ | gyrotropic and Gilbert damping operator | $1$ |
| $\mathsf{C}$ | tangent-plane drive projection operator | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\widehat{\mathbf{q}}(\omega)$ | complex tangent-coordinate response vector | $1$ |
| $\widehat{\mathbf{b}}(\omega)$ | assembled harmonic right-hand side vector | $\mathrm{rad\,s^{-1}}$ |

(python-api-studies-frequency-response-assumptions-and-validity)=
## 4. Assumptions, boundary meaning, and validity limits

| Choice | Mathematical meaning | What it does not mean |
| --- | --- | --- |
| `frequencies_hz=[1e9, 2e9, ...]` | Solves the independent linear system $\mathsf{A}(2\pi f_j)\widehat{\mathbf{q}} = \widehat{\mathbf{b}}$ at each positive frequency $f_j > 0$. | Does not run a time-domain transient simulation or nonlinear harmonic-balance expansion. |
| `equilibrium_source="relax"` | Requires an accepted equilibrium $\mathbf{m}_0$ from relaxation before linearization. | Reaching the step limit alone does not qualify the state. |
| `solver_policy=FrequencyResponseSolverPolicy(...)` | Supplies requested solver method (`auto`, `gpu_sparse_direct`, `gpu_operator_host_krylov`, `schur_reduced`, etc.), preconditioner, relative tolerance, and Krylov iteration limits. | Does not bypass planner capability checks, VRAM preflight, or true-residual verification. |

(python-api-studies-frequency-response-python-api)=
## 5. Python API and complete parameter reference

### Stage-first example: FEM driven susceptibility sweep

```python
# %% Stage-first FEM driven susceptibility sweep
import fullmag as fm

nm = 1.0e-9
study = fm.study("frequency_response_api_example")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(300 * nm, 120 * nm, 100 * nm))
study.objects.mesh.defaults(maximum_element_size=5 * nm)

# %%
film = study.geometry(fm.Box(size=(100 * nm, 20 * nm, 5 * nm)), name="film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)

study.exchange()
study.demag(model="airbox", variant="robin")

# %%
study.stages.add_relax(stage_id="relax_eq", dt=5.0e-13, max_steps=100)
study.stages.add_frequency_response(
    frequencies_hz=[5.0e9, 7.5e9, 10.0e9],
    excitation_field_au_per_m=(0.0, 100.0, 0.0),
    excitation_phase_rad=0.0,
    observable="susceptibility_tensor",
    include_demag=True,
    equilibrium_source="relax",
    damping_policy="include",
    magnetostatic_bc="open",
    solver_method="auto",
    solver_preconditioner="block_jacobi",
    solver_rtol=1.0e-8,
    solver_max_iterations=500,
    solver_restart_iterations=50,
)
```

### Parameter reference (`FrequencyResponse` and `FrequencyResponseSolverPolicy`)

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `FrequencyResponse.outputs` | `Sequence[FrequencyOutputSpec]` | `required` | $1$ | At least one | Response observables | FEM CPU/GPU; planner checks materialization | `sampling.outputs` |
| `FrequencyResponse.frequencies_hz` | `Sequence[float]` | `required` | $\mathrm{Hz}$ | Non-empty, finite, positive | Sweep frequencies | FEM CPU/GPU | `frequencies_hz.values_hz` |
| `FrequencyResponse.excitation_field_au_per_m` | `tuple[float, float, float]` | `(0.0, 0.0, 1.0)` | $\mathrm{A\,m^{-1}}$ | Length-3 finite vector | Small transverse excitation field | FEM CPU/GPU | `excitation.field_au_per_m` |
| `FrequencyResponse.excitation_field_t` | `tuple[float, float, float] \| None` | `None` | $\mathrm{T}$ | Three finite components | RF flux density converted to field strength | FEM CPU/GPU | `excitation.field_au_per_m` |
| `FrequencyResponse.excitation_spatial_profile` | `SpatialRfProfile \| Mapping[str, object] \| None` | `None` | $1$ | Profile or compatible mapping | Spatial variation of the drive | FEM | `excitation.spatial_profile` |
| `FrequencyResponse.excitation_phase_rad` | `float` | `0.0` | $\mathrm{rad}$ | Finite | Excitation phase | FEM CPU/GPU | `excitation.phase_rad` |
| `FrequencyResponse.operator` | `str` | `"linearized_llg"` | $1$ | `linearized_llg` or `full_2x2` | Linearized operator | FEM CPU/GPU | `operator.kind` |
| `FrequencyResponse.equilibrium_source` | `str` | `"provided"` | $1$ | `provided`, `relax`, or `artifact` | Equilibrium acquisition | FEM CPU/GPU | `equilibrium` |
| `FrequencyResponse.equilibrium_artifact` | `str \| None` | `None` | $1$ | Non-empty path/reference required when `equilibrium_source="artifact"` | Equilibrium checkpoint/artifact path | FEM CPU/GPU | `equilibrium.artifact` |
| `FrequencyResponse.include_demag` | `bool` | `True` | $1$ | Boolean | Include dynamic demagnetization | FEM CPU/GPU | `operator.include_demag` |
| `FrequencyResponse.k_sampling` | `object \| None` | `None` | $\mathrm{rad\,m^{-1}}$ | Valid wave-vector sampling (`KPoint`, `KPath`, or mapping) | Wave-vector sampling for periodic/Bloch response | FEM CPU/GPU | `k_sampling` |
| `FrequencyResponse.k_vector` | `tuple[float, float, float] \| None` | `None` | $\mathrm{rad\,m^{-1}}$ | Length-3 finite wave vector | Single Bloch wave vector | FEM CPU/GPU | `k_sampling` |
| `FrequencyResponse.normalization` | `str` | `"unit_l2"` | $1$ | `unit_l2` or `unit_max_amplitude` | Response vector normalization convention | FEM CPU/GPU | `normalization` |
| `FrequencyResponse.damping_policy` | `str` | `"ignore"` | $1$ | `ignore` or `include` | Damping treatment in the linearized operator | FEM CPU/GPU | `damping_policy` |
| `FrequencyResponse.spin_wave_bc` | `str \| mapping \| PeriodicBC \| FloquetBC` | `"free"` | $1$ | `free`, `pinned`, `periodic`, `floquet`, `surface_anisotropy` | Spin-wave boundary condition | FEM CPU/GPU | `spin_wave_bc` |
| `FrequencyResponse.magnetostatic_bc` | `str` | `"open"` | $1$ | `open`, `periodic_airbox_k0`, or `floquet_airbox` | Magnetostatic boundary condition | FEM CPU/GPU | `magnetostatic_bc` |
| `FrequencyResponse.solver_policy` | `FrequencyResponseSolverPolicy \| None` | `None` | mixed | Valid method/preconditioner/tolerance/iteration values | Solver method and preconditioner overrides | FEM CPU/GPU | `solver_policy` |
| `FrequencyResponse.include_mechanics` | `bool` | `False` | $1$ | Boolean | Include mechanical motion in the response | Coupled FEM | `include_mechanics` |
| `FrequencyResponse.equilibrium_mechanics` | `EquilibriumMechanicalState \| None` | `None` | $1$ | Requires `include_mechanics=True` | Mechanical equilibrium for linearization | Coupled FEM | `equilibrium_mechanics` |
| `FrequencyResponse.mechanical_damping_policy` | `str \| None` | `None` | $1$ | `ignore` or `include` with `include_mechanics=True` | Treatment of mechanical damping | Coupled FEM | `mechanical_damping_policy` |
| `FrequencyResponse.dynamics` | `LLG` | `LLG()` | mixed | Typed `LLG` dynamics contract | Gyromagnetic ratio and reference dynamics contract | FEM CPU/GPU | `dynamics` |
| `FrequencyResponseSolverPolicy.method` | `str \| None` | `None` | $1$ | One of `auto`, `dense_reference`, `schur_reduced`, `cpu_sparse_direct`, `gpu_sparse_direct`, `full_coupled_field_split`, `modal_reduced`, `gpu_operator_host_krylov`, `gpu_device_krylov` | Requested linear solver lane (`gpu_sparse_direct` selects factor-once GPU `cuDSS`) | FEM CPU/GPU | `solver_policy.method` |
| `FrequencyResponseSolverPolicy.preconditioner` | `str \| None` | `None` | $1$ | One of `auto`, `graph_demag_coarse`, `demag_coarse`, `block_jacobi`, `none`, `bernstein_two_level`, `bernstein_poisson`, `bernstein_poisson_ras`, `bernstein_poisson_fp32` (FEM CPU for Bernstein, oneMKL for RAS and FP32 factors) | Requested Krylov preconditioner | FEM CPU/GPU | `solver_policy.preconditioner` |
| `FrequencyResponseSolverPolicy.preconditioner_workspace_bytes` | `int \| None` | `None` | B | Integer 1 to 68719476736 bytes for a coupled Poisson correction | Additional correction memory limit, default 5 GiB | FEM CPU double | `solver_policy.preconditioner_workspace_bytes` |
| `FrequencyResponseSolverPolicy.rtol` | `float \| None` | `None` | $1$ | Finite and positive | Relative algebraic residual tolerance | FEM CPU/GPU | `solver_policy.rtol` |
| `FrequencyResponseSolverPolicy.max_iterations` | `int \| None` | `None` | $1$ | Positive integer | Maximum Krylov iterations per frequency | FEM CPU/GPU | `solver_policy.max_iterations` |
| `FrequencyResponseSolverPolicy.restart_iterations` | `int \| None` | `None` | $1$ | Positive integer $\le$ `max_iterations` | GMRES/FGMRES restart subspace dimension | FEM CPU/GPU | `solver_policy.restart_iterations` |

### Transfer a relaxed state into a driven study

For a two-stage magnetic FEM study in Control Room, put **Relax** with
**LLG Projected Gradient (BB)** immediately before **Frequency Response**.
Use the same magnetization order and geometry for both stages. Choose
`equilibrium_source="relax"` to require the completed state from that
run. The worker checks the source, convergence metric and threshold
before using its coefficients. P2 includes the edge coefficients.

On a curved mesh, RF additionally checks the material, DC bias field,
demagnetizing field model and the torque in its own operator. Even a
relaxation that passed the energy plateau test must satisfy the
0.003 A/m torque limit for this response. If the geometry or bias
changes, relax the new model first. A separate `provided` P1 input
retains its own source. A curved RF run also requires the matching
PG-BB state and cannot use an arbitrary field snapshot.

### Choose a correction for a P2 response

Choose **Study → Execution → Geometry order → Quadratic** and
**Magnetization order → P2**. Build a conforming magnetic mesh and
airbox. Relax the state on that same geometry. In **Frequency Response**
select **Preconditioner → Bernstein P2/P1 (FEM CPU)**. The equivalent
Python stage keyword is `solver_preconditioner="bernstein_two_level"`.
The request is stored in `solver_policy.preconditioner`. Omitting the
keyword preserves the existing policy.

This experimental option applies to a single positive frequency with
solver method **Auto**, CPU double precision, free exchange boundaries,
a constant bias field, uniform excitation and an open Poisson demagnetizing
field. Use one magnetic material. Periodicity, anisotropy, DMI, mechanical
coupling and GPU execution are outside this scope. Unsupported requests
stop before accepting a solution.

The right preconditioner combines a local correction with a correction
on the P1 tangent space. GMRES checks the residual of the full P2
operator. Keep the original residual target when comparing runs.
To include the dynamic scalar potential in the correction, select
**Bernstein P2/P1 + Poisson (FEM CPU)** or set
`solver_preconditioner="bernstein_poisson"` on the same stage.
This experimental variant solves overlapping local systems on each
magnetic vertex and its incident edges. The coarse correction also
includes the potential in air. The two options use the same physical
operator. The coupled variant needs additional memory for the sparse
matrices and local factors. It rejects a missing or inconsistent
Poisson operator and does not change the solver on failure.

### Use restricted additive Schwarz (RAS)

For the same single-frequency problem, choose
**Bernstein + Poisson RAS (FEM CPU, oneMKL)** or set
`solver_preconditioner="bernstein_poisson_ras"`. Keep the **solver method**
on **Auto**. Automatic preconditioner selection never enables RAS.
Use a single uniform magnetic body on the shared quadratic mesh.

This experimental option uses oneMKL for local solves in RAM. Each
core contains up to 400 magnetic coefficients and has one layer of
overlap. By default the correction has a 5 GiB budget including estimated factor
storage. When only some factors fit, the solver rebuilds the others
in RAM on every application. Check `bernstein_ras_cached_parts` and
`bernstein_ras_refactor_count` to assess the extra work. Missing oneMKL
or insufficient space for one local solve stops preparation. The
physical operator and GMRES bases need additional RAM.
See {doc}`/numerical-methods/frequency-domain/response-solver` for how
the overlap and the returned correction are defined.

### Factor the coupled system once

Select `solver_preconditioner="bernstein_poisson_fp32"` for one open
P2/Q2 point on FEM CPU double with one material and air. The stage must
use the automatic solver method. The right preconditioner factors the
entire scaled complex magnetic and potential system once in single
precision using oneMKL. The outer GMRES iteration, demagnetizing field
and final residual checks use double precision. This is an explicit
selection. Failure to factor the matrix stops the solve.

Set `solver_preconditioner_workspace_bytes` on
`study.stages.add_frequency_response` to change the additional memory
allowance for any of the three coupled Poisson corrections. For example,
`solver_preconditioner_workspace_bytes=8 * (1 << 30)` reserves 8 GiB
for the correction. Omitting it retains 5 GiB. Host and job limits
still apply. Account for the physical operator and GMRES separately.
An insufficient budget stops preparation. The solver checks the
oneMKL estimate after symbolic analysis and before numeric factorization.

Check `bernstein_poisson_budget_bytes` against the requested allowance.
The global method reports `bernstein_fp32_factor_count` equal to one,
`bernstein_fp32_apply_count` equal to the number of right corrections,
and `bernstein_fp32_dofs` equal to twice the active magnetic count
plus the free potential count. The factor and peak estimates are
`bernstein_fp32_factor_bytes` and `bernstein_fp32_peak_estimate_bytes`.
Measure the resident memory of the process separately.

### Verify the selected correction

| Requested `solver_preconditioner` | Expected `resolved_solver_preconditioner` |
| --- | --- |
| `bernstein_two_level` | `bernstein_p2_p1_gs_right` |
| `bernstein_poisson` | `bernstein_poisson_right` |
| `bernstein_poisson_ras` | `bernstein_poisson_ras_right` |
| `bernstein_poisson_fp32` | `bernstein_poisson_fp32_right` |

Require a positive `right_preconditioner_apply_count` and a converged
residual. For mapped CPU solves inspect `moment_residual` in the
frequency point. Its `relative_residual_w_norm` weights each pair of
tangent components by the nodal magnetic moment. Its
`dynamic_poisson_apply_count` counts real operator calls, including
the final residual check. A rejected point provides diagnostics only.
Measure run time, memory and phase at the same frequency on the same
mesh before drawing conclusions about performance or accuracy.

(python-api-studies-frequency-response-problem-ir)=
## 6. ProblemIR, normalization, and provenance

`FrequencyResponse.to_ir()` emits `{"kind": "frequency_response", ...}` with `dynamics`, `operator`, `equilibrium`, `k_sampling`, `normalization`, `damping_policy`, `spin_wave_bc`, `magnetostatic_bc`, `excitation`, `frequencies_hz`, `sampling`, and optional `solver_policy`:

```json
{
  "kind": "frequency_response",
  "operator": {
    "kind": "linearized_llg",
    "include_demag": true
  },
  "equilibrium": {
    "kind": "relaxed_initial_state"
  },
  "k_sampling": null,
  "normalization": "unit_l2",
  "damping_policy": "include",
  "spin_wave_bc": "free",
  "magnetostatic_bc": "open",
  "excitation": {
    "field_au_per_m": [0.0, 100.0, 0.0],
    "phase_rad": 0.0
  },
  "frequencies_hz": {
    "values_hz": [5000000000.0, 7500000000.0, 10000000000.0]
  },
  "solver_policy": {
    "method": "gpu_sparse_direct",
    "rtol": 1e-8
  }
}
```

(python-api-studies-frequency-response-round-trip-and-failure-semantics)=
## 7. Round-trip and failure semantics

| Check | What to look for |
|---|---|
| Requested intent | Check the frequencies, RF field, phase and solver settings in `ProblemIR`. |
| Resolved execution | Look for the selected method and device in the run metadata. |
| Validation errors | Provide a nonempty list of positive frequencies. Keep `restart_iterations` at or below `max_iterations`. |
| Unsupported combinations | An explicit GPU request fails if the solver or memory budget cannot support it. |

(python-api-studies-frequency-response-discrete-realization)=
## 8. Discrete realization and execution sequence

### 8.1 Planner resolution

`plan_fem_frequency_response` validates the equilibrium source, boundary constraints, magnetostatic closure, and solver policy before lowering into `FemFrequencyResponsePlanIR`.

For a purely magnetic study with nonzero first-order uniaxial anisotropy,
Fullmag uses one saturation magnetization in A/m for all magnetic nodes.
A uniform nodal override supplies that value even when the material default
differs. Air nodes do not participate in the uniformity comparison. If
magnetic values differ, planning stops before the solve, even with exchange
disabled.

Mixed P1 v3 meshes do not support this study. Planning stops with
`v3_unsupported_study` before the conversion of a modal plan. The conversion
also checks that no elementwise (DG0) saturation magnetization or active
DG0 exchange would be lost at a conformal interface.

### 8.2 Backend and device support matrix

| Solver | Device | Status | Notes |
| --- | --- | --- | --- |
| FEM | CPU | `implemented` | Executes `production_cpu_host_gmres` or `schur_reduced` with true unpreconditioned residual verification. `dense_reference` is rejected because no dense LLG assembly exists. |
| FEM | GPU | `implemented` | Supports factor-once 2×2 block-prescaled Ruiz-equilibrated `gpu_sparse_direct` (`cuDSS`) and `gpu_operator_host_krylov` with VRAM preflight and unscaled residual certification; see {ref}`numerical-methods-performance-fem-spectral-multiphysics`. |
| FDM | CPU | `unsupported` | Native FDM frequency-response execution is rejected by the planner. |
| FDM | GPU | `unsupported` | Native FDM GPU frequency-response execution is rejected by the planner. |

(python-api-studies-frequency-response-implementation-mapping)=
## 9. Implementation mapping

- Stage builder and spec: `packages/fullmag-py/src/fullmag/world.py` (`class FrequencyResponseStageSpec`, `frequency_response_stage`, `add_frequency_response`).
- Study and solver policy models: `packages/fullmag-py/src/fullmag/model/study.py` (`class FrequencyResponse`, `class FrequencyResponseSolverPolicy`).
- Rust planner: `crates/fullmag-plan/src/fem.rs` (`plan_fem_frequency_response`).
- Native FEM solver: `backends/fem/src/frequency_domain/driven_response_solver.cpp` (`solve_driven_frequency_response`) and `backends/fem/gpu/frequency_domain/driven_response_cudss.cpp`.

(python-api-studies-frequency-response-validation)=
## 10. Validation and qualification

A small algebraic residual establishes convergence for the supplied matrix.
To check the physical response, compare the complex Cartesian field of one
spin with the Gilbert solution for both phase conventions. On nonuniform
meshes, reconstruct the full linearized equation and report both nodal and
volume-weighted residuals. For a passive sample with positive damping and
a nonzero response, absorbed power must be positive with the declared
phasor convention. The open P1 CPU operator checks do not establish phase
or field accuracy for GPU, periodic, Floquet or DMI calculations.

| Validation layer | Required check | Evidence required |
| --- | --- | --- |
| Python $\to$ IR serialization | `FrequencyResponse.to_ir()` & `FrequencyResponseSolverPolicy.to_ir()` | Verifies frequency list, excitation vector/phase, and solver policy (`gpu_sparse_direct`) round-trip. |
| Algebraic residual gate | True residual verification | Recomputes unscaled $\|\widehat{\mathbf{b}} - \mathsf{A}(\omega)\widehat{\mathbf{q}}\|_2$ per frequency sample. |

(python-api-studies-frequency-response-limitations)=
## 11. Limitations and failure modes

- Native FDM frequency-response execution is unsupported and rejected at the planner boundary.
- Several target solver-tree methods (`cpu_sparse_direct`, `full_coupled_field_split`, `modal_reduced`, `gpu_device_krylov`) remain gated by `frequency_response_solver_method_rejection_reason` in the current runtime.

(python-api-studies-frequency-response-scientific-bibliography)=
## 12. Scientific bibliography

- C. Kittel, *On the theory of ferromagnetic resonance absorption*, Phys. Rev. **73**, 155–161 (1948), DOI: [10.1103/PhysRev.73.155](https://doi.org/10.1103/PhysRev.73.155).
- Y. Saad and M. H. Schultz, *GMRES: A generalized minimal residual algorithm for solving nonsymmetric linear systems*, SIAM J. Sci. Stat. Comput. **7**, 856–869 (1986), DOI: [10.1137/0907058](https://doi.org/10.1137/0907058).

## Control Room support

Status: Frequency-response stage authoring, FMR susceptibility sweeps, peak extraction, and 3D driven response playback are `partial`; specialized `FrequencyResponseSolverPolicy` linear-system tuning fields without UI controls remain Python-only.

| Python/API surface | Control Room path | Status | Transaction |
| --- | --- | --- | --- |
| Driven frequency bounds, step schedule, & excitation binding | `Model Explorer -> Stages -> Add stage -> Frequency Response` (`FrequencyResponseStageSpec`, `StudyStagesSpec`) | `partial` | Submit stage draft and trigger stage compute; downstream result resources are invalidated |
| Swept FMR curve, resonance peaks, & complex susceptibility detail | `Analysis Plots` (`FmrResponseSweepInspectorPanel`, `FmrPeakInspector`, `FrequencyDomainResponseChart`) | `inspection-only` | Readback from `/v2/sessions/current/analysis/frequency-response/*` and `SolutionSet` artifacts |
| Driven spatial response field & harmonic phase playback in 3D | `3D Viewport` (`ModeVisualizationInspectorPanel`) | `inspection-only` | `analysis.frequency-response.plot-response-field-3d` and `analysis.frequency-domain.set-3d-phase` |
| `solver_preconditioner` | `Stages → Frequency Response → Preconditioner` | `partial` | Apply the draft and verify the resolved method in the solver diagnostics |
| `solver_preconditioner_workspace_bytes` | `Stages → Frequency Response → Linear System Solver & Outputs → Workspace limit (bytes)` | `partial` | Select a coupled Poisson correction, enter whole bytes and apply. Clear the field to restore 5 GiB. |
| Solver policy parameters without a named UI field | `Model Explorer -> Stages -> Add stage -> Frequency Response` | `Python-only` | Authored in Python |

```{image} /_static/images/ui/charts-dispersion-and-fmr-spectrum.png
:alt: Control Room FMR frequency-response curve, extracted peaks, and frequency-domain inspection view
:align: center
:width: 100%
```

```{image} /_static/images/ui/inspector-study-stages-and-rerun.png
:alt: Study and Stage Inspectors displaying frequency-response stage sequencing and re-run controls
:align: center
:width: 100%
```

See {doc}`/frontend/capability-register`, {doc}`/frontend/inspectors/analysis-and-frequency-domain`, and {doc}`/frontend/inspectors/studies-and-stages`.
Frontend source owners: `apps/control-room/src/modules/inspector/inspectors/study/stages/FrequencyResponseStageSpec.tsx`, `apps/control-room/src/modules/inspector/inspectors/study/StudyStagesSpec.tsx`, `FmrResponseSweepInspectorPanel`, and `ModeVisualizationInspectorPanel`.

(python-api-studies-frequency-response-source-code-index)=
## 13. Source-code index

| Claim | Path | Stable symbol | Responsibility | Evidence |
| --- | --- | --- | --- | --- |
| RAS request | `crates/fullmag-ir/src/study.rs` | `FrequencyResponsePreconditionerIR` | Preserve the explicit RAS choice independently of the solver method. | IR round trip |
| Plan preservation | `crates/fullmag-plan/src/tests.rs` | `mapped_magnetic_cpu_scope_distinguishes_the_driven_proxy_from_an_eigensolve` | Check the requested correction on a shared P2 airbox. | Planner contract test |
| Frequency-response study parameters and IR lowering | [`packages/fullmag-py/src/fullmag/model/study.py`](https://github.com/MateuszZelent/fullmag/blob/3987b8ef098c9b03602352f29e54af4aec5c55e1/packages/fullmag-py/src/fullmag/model/study.py#L3108) | `class FrequencyResponse` | Frequency-response study parameters and IR lowering | API contract and lowering tests |
| Frequency-response solver policy validation and lowering | [`packages/fullmag-py/src/fullmag/model/study.py`](https://github.com/MateuszZelent/fullmag/blob/3987b8ef098c9b03602352f29e54af4aec5c55e1/packages/fullmag-py/src/fullmag/model/study.py#L277) | `class FrequencyResponseSolverPolicy` | Frequency-response solver policy validation and lowering | API contract and lowering tests |
| Stage specification and builder | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/3987b8ef098c9b03602352f29e54af4aec5c55e1/packages/fullmag-py/src/fullmag/world.py#L5090) | `class FrequencyResponseStageSpec` | Stage-first frequency-response specification | API contract and lowering tests |
| Stage authoring entrypoint | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/3987b8ef098c9b03602352f29e54af4aec5c55e1/packages/fullmag-py/src/fullmag/world.py#L8217) | `add_frequency_response` | Stage-first authoring entrypoint on `StudyStagesBuilder` | API contract and lowering tests |
| Planner frequency-response lowering | [`crates/fullmag-plan/src/fem.rs`](https://github.com/MateuszZelent/fullmag/blob/3987b8ef098c9b03602352f29e54af4aec5c55e1/crates/fullmag-plan/src/fem.rs#L9403) | `plan_fem_frequency_response` | Lowers `FrequencyResponse` IR into `FemFrequencyResponsePlanIR` | Planner contract tests |
| Native FEM driven response solver | [`backends/fem/src/frequency_domain/driven_response_solver.cpp`](https://github.com/MateuszZelent/fullmag/blob/3987b8ef098c9b03602352f29e54af4aec5c55e1/backends/fem/src/frequency_domain/driven_response_solver.cpp#L18830) | `solve_driven_frequency_response` | Executes FEM harmonic response sweep and residual verification | Native frequency-domain tests |
