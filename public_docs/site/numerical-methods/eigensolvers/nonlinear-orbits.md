---
title: Finite-amplitude spin-wave modes
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/physics/0842-conservative-nonlinear-spin-wave-eigenmodes.md, docs/physics/0853-fem-gpu-nonlinear-orbits-and-floquet.md
---

(public-docs-numerical-methods-eigensolvers-nonlinear-orbits)=
(numerical-methods-eigensolvers-nonlinear-orbits)=
# Finite-amplitude spin-wave modes

(nonlinear-orbits-problem-statement)=
## Problem statement

The linear eigensolver in {doc}`linearized-llg` describes small oscillations around an equilibrium. At larger amplitudes, the orbit and its frequency can both change. Fullmag's conservative nonlinear study solves for a periodic orbit of the full Landau–Lifshitz–Gilbert (LLG) equation.

This study is called `nonlinear_dispersion` in the Python API and `StudyIR`. In a finite 3D sample it uses harmonic balance on the unit sphere (`hbm_s2`). A waveguide can instead use the travelling-wave method (`tw_bloch_s2`) at a specified wave vector. The action constraint selects the orbit amplitude. A separate {doc}`floquet-stability` stage can test whether that orbit is stable.

(nonlinear-orbits-governing-equations)=
## Governing equations and model

For the conservative case, the magnetization follows the undamped LLG equation and repeats after one phase cycle.

```{math}
:label: nonlinear-orbit-llg
\omega\,\partial_\tau \mathbf m(\tau)
=-\gamma_0\,\mathbf m(\tau)\times\mathbf H_{\mathrm{eff}}[\mathbf m(\tau)],
\qquad |\mathbf m|=1,
\qquad \mathbf m(\tau+2\pi)=\mathbf m(\tau).
```

The phase is $\tau=\omega t$ for a constant orbit frequency, so the time derivative becomes $\omega\partial_\tau$. The unit-length constraint keeps the magnetization on the sphere and the last condition closes the orbit after one cycle.

The solver represents the periodic orbit with a finite Fourier series and reconstructs unit-length magnetization before evaluating the full effective field. It checks the LLG residual on a separate, denser phase grid. A small projected Fourier residual alone does not establish an accurate orbit.

(nonlinear-orbits-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $\mathbf m$ | Reduced magnetization with unit norm | $1$ |
| $\tau$ | Dimensionless phase around the periodic orbit | $\mathrm{rad}$ |
| $\omega$ | Angular frequency of the periodic orbit | $\mathrm{rad\,s^{-1}}$ |
| $\gamma_0$ | Gyromagnetic factor for an effective field in A/m | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\mathbf H_{\mathrm{eff}}$ | Effective magnetic field | $\mathrm{A\,m^{-1}}$ |

(nonlinear-orbits-assumptions-and-validity)=
## Assumptions and validity

This page covers P1 FEM in FP64. The 3D conservative method requires zero Gilbert damping and does not use periodic node constraints. The separate waveguide method uses a travelling-wave cross section and a per-length action target.

(nonlinear-orbits-python-api)=
## Numerical controls in Python

Choose an initial cone angle and estimate the angular frequency. Without an explicit action
target, the solver uses the seed orbit to set the amplitude. In a waveguide, specify
the action per unit length instead.

The table lists the main numerical controls for `study.stages.add_nonlinear_dispersion`.
See the {doc}`Python reference </python-api/studies/nonlinear-orbits>` for all
arguments, defaults and their mapping to `ProblemIR`.

| Parameter | Type | Default | SI unit | Allowed values | Purpose | Backend | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `seed_angle_rad` | `float` | required | $\mathrm{rad}$ | Finite and $0<\theta<\pi$ | Initial cone angle around the reference magnetization | FEM CPU and supported GPU cases in FP64 | `study.seed_angle_rad` |
| `action_target_j_s` | `float \| None` | `None` | $\mathrm{J\,s}$ | Finite and positive. use the per-length target in `waveguide` instead | Optional total spin-action target for the orbit | FEM CPU and supported GPU cases in FP64 | `study.action_target_j_s` |
| `harmonics` | `int` | `8` | $1$ | Integer $\ge1$ | Fourier harmonics retained for the orbit | FEM CPU and supported GPU cases in FP64 | `study.harmonics` |
| `phase_samples` | `int \| None` | `None` | $1$ | If set, integer $\ge4K+1$ | Phase samples used to project the orbit | FEM CPU and supported GPU cases in FP64 | `study.phase_samples` |
| `validation_samples` | `int \| None` | `None` | $1$ | If set, at least twice the projection count plus one | Independent phase samples used for residual validation | FEM CPU and supported GPU cases in FP64 | `study.validation_samples` |
| `llg_residual_rtol` | `float` | `1e-8` | $1$ | Finite and $0<r<1$ | Relative tolerance for the full LLG residual | FEM CPU and supported GPU cases in FP64 | `study.llg_residual_rtol` |

### Example

The sample precesses in a uniform 18 mT field. The initial frequency is deliberately
4% below the Larmor value. See `examples/fem_conservative_larmor_orbit.py`.

```python
# %% Set up a small conservative FEM sample.
import math
import fullmag as fm

study = fm.study("conservative_orbit")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(
    mode="auto",
    size=(120e-9, 120e-9, 120e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=45e-9)
magnet = study.geometry(fm.Box(60e-9, 60e-9, 60e-9), name="magnet")
magnet.Ms = 800e3
magnet.Aex = 13e-12
magnet.alpha = 0.0
magnet.m = fm.texture.uniform(0, 0, 1)
magnet.mesh(maximum_element_size=30e-9, order=1)
study.build_domain_mesh()

# %% Add the conservative periodic-orbit solve.
study.disable_demag()
study.b_ext(0.0, 0.0, 0.018)
larmor = fm.LLG().gamma * 0.018 / (4e-7 * math.pi)
study.stages.add_nonlinear_dispersion(
    stage_id="orbit",
    seed_angle_rad=math.radians(65),
    frequency_seed_rad_s=0.96 * larmor,
    harmonics=3,
    output_phase_count=24,
)
```

Save the example as a Python script and {doc}`open it in Control Room </getting-started/control-room>`.
Keep the stages in the order shown.

(nonlinear-orbits-problem-ir)=
## ProblemIR

The stage serializes to `StudyIR::NonlinearDispersion` with `kind="nonlinear_dispersion"`, `regime="conservative_nnm"`, and `method="hbm_s2"`. Supplying `waveguide` selects `method="tw_bloch_s2"`. Optional fields are omitted when unset.

| Python value | ProblemIR destination |
| --- | --- |
| `seed_angle_rad`, `frequency_seed_rad_s` | Orbit seed fields under `study` |
| `action_target_j_s` | `study.action_target_j_s` when provided |
| `harmonics`, `phase_samples`, `validation_samples`, `output_phase_count` | Fourier, projection, validation, and output sampling fields |
| `llg_residual_rtol` | Full-LLG residual acceptance threshold |
| `waveguide` | `study.waveguide`, which selects `tw_bloch_s2` |
| geometry, materials, interactions, and dynamics | Shared `ProblemIR` fields used to build the orbit field |

(nonlinear-orbits-round-trip-and-failure-semantics)=
## Request and error handling

The requested intent includes the seed, action constraint and harmonic order.
The resolved execution uses `hbm_s2` for a 3D sample or `tw_bloch_s2` for a waveguide.
An invalid cone angle or too few phase samples cause validation errors.
Unsupported combinations include frozen spins and periodic node pairs in the 3D solver.

(nonlinear-orbits-implementation-mapping)=
## How the solver computes the result

For a 3D sample, `solve_conservative_orbit` adjusts the Fourier coefficients and frequency
together. The solver rejects a correction outside the sphere chart or one whose full LLG
residual exceeds `llg_residual_rtol`. An accepted orbit includes magnetization at each
output phase and a residual certificate.

(nonlinear-orbits-discrete-realization)=
## Solver support

| Solver | Device | Status | Scope |
| --- | --- | --- | --- |
| FEM | CPU | implemented | P1 elements, FP64. Harmonic balance for a conservative 3D orbit or a travelling wave. |
| FEM | GPU | implemented | Finite P1, FP64, zero damping, static field, exchange and local anisotropy. No demagnetizing field. |
| FDM | CPU | unsupported | This stage requires a finite-element mesh. |
| FDM | GPU | unsupported | This stage requires a finite-element mesh. |

For a finite sample use `study.engine("fem")`, `study.mode("strict")`
and `study.device("gpu", precision="double")` in the same script. The
[GPU Larmor example](https://github.com/MateuszZelent/fullmag/blob/3797046b465f490a5e6ccfcfce18373c0d13b3f3/examples/fem_floquet_larmor_stability_gpu.py) starts with 98% of the expected
angular frequency. The solver corrects the orbit and frequency together
at fixed action and phase. A second grid checks the full LLG residual.
The analytic frequency is a check on the result.

The travelling-wave cross-section method requires the CPU. With
`device("auto")`, the planner also selects the CPU for finite orbits.

(nonlinear-orbits-validation)=
## Checking the result

In the example, compare the fitted angular frequency with `larmor`. With no damping or
demagnetization, uniform precession in the bias field gives the same Larmor frequency
at every cone angle. Increase `harmonics` and both sampling counts independently.
Check the frequency and the LLG residual on the finer validation grid.

(nonlinear-orbits-limitations)=
## Limitations

A periodic solution may be unstable. Pass the accepted orbit to
{doc}`floquet-stability` to check whether perturbations grow.

(nonlinear-orbits-scientific-bibliography)=
## Scientific bibliography

- F. J. Muñoz-Almaraz et al., “Continuation of periodic orbits in conservative and Hamiltonian systems,” *Physica D* **181**, 1–38 (2003), [doi:10.1016/S0167-2789(03)00097-6](https://doi.org/10.1016/S0167-2789(03)00097-6).

(nonlinear-orbits-source-code-index)=
## Source-code index

| Repository path | Stable symbol | Responsibility |
| --- | --- | --- |
| `packages/fullmag-py/src/fullmag/world.py` | `add_nonlinear_dispersion` | Builds the public nonlinear-orbit stage and serializes its study model. |
| `packages/fullmag-py/src/fullmag/model/study.py` | `class NonlinearDispersion` | Validates and serializes conservative nonlinear-orbit parameters. |
| `crates/fullmag-plan/src/lib.rs` | `plan` | Checks the orbit method and records the selected FEM device. |
| `backends/fem/cpu/frequency_domain/nonlinear/conservative_orbit.cpp` | `solve_conservative_orbit` | Solves the conservative 3D orbit and checks the LLG residual. |
| `crates/fullmag-ir/src/study.rs` | `nonlinear_fem_gpu_stage` | Classifies the HBM and Floquet stages eligible for CUDA before mesh and source checks. |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_conservative.cuh` | `void conservative_residual` | Projects the three-component dynamics onto the moving tangent frame and imposes the phase and action constraints. |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_conservative.cuh` | `void conservative_certificate` | Checks the conservative orbit on a separate phase grid. |

## Related pages

- {doc}`linearized-llg` covers small-amplitude modes around an equilibrium.
- {doc}`floquet-stability` analyzes perturbations around a periodic orbit.
- {doc}`/numerical-methods/frequency-domain/nonlinear-frequency-response` covers driven finite-amplitude response.
