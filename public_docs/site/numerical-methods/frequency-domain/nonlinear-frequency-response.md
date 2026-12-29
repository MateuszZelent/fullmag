---
title: Nonlinear driven frequency response
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/physics/0843-driven-nonlinear-frequency-response-frc.md, docs/physics/0853-fem-gpu-nonlinear-orbits-and-floquet.md
---

(public-docs-numerical-methods-frequency-domain-nonlinear-frequency-response)=
(numerical-methods-frequency-domain-nonlinear-response)=
# Nonlinear driven frequency response

(nonlinear-frequency-response-problem-statement)=
## Problem statement

`study.stages.add_nonlinear_frequency_response` computes a finite-amplitude periodic response to a sinusoidal magnetic field while following a frequency branch through foldover. It solves the full LLG equation with Gilbert damping. It is separate from the linear `add_frequency_response` stage, which solves for a small harmonic perturbation.

The native implementation runs on FEM CPU or GPU in FP64 with a P1 mesh. It uses harmonic balance on the unit sphere and pseudo-arclength continuation.

(nonlinear-frequency-response-governing-equations)=
## Governing equations and model

The applied RF field has cosine and sine quadratures. The solver seeks a periodic magnetization for each accepted point on the response branch.

```{math}
:label: nonlinear-frc-llg
\frac{\partial\mathbf m}{\partial t}
=-\frac{\gamma_0}{1+\alpha^2}
\left[\mathbf m\times\mathbf H_{\mathrm{eff}}
+\alpha\,\mathbf m\times(\mathbf m\times\mathbf H_{\mathrm{eff}})\right],
\qquad
\mathbf H_{\mathrm{eff}}=\mathbf H_{\mathrm{static}}+\mathbf h_c\cos(2\pi f t+\varphi)+\mathbf h_s\sin(2\pi f t+\varphi).
```

The first cross product describes precession and the second describes Gilbert damping. The cosine and sine amplitudes specify the applied RF field at frequency $f$ and phase $\varphi$.

The harmonic representation is corrected with pseudo-arclength continuation so the branch can pass a turning point where a direct frequency sweep would fail. Fullmag checks the reconstructed orbit against the full LLG residual on a separate phase grid.

(nonlinear-frequency-response-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $\mathbf m$ | Reduced magnetization | $1$ |
| $t$ | Time | $\mathrm{s}$ |
| $\gamma_0$ | Gyromagnetic factor for an effective field in A/m | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\alpha$ | Gilbert damping | $1$ |
| $\mathbf H_{\mathrm{eff}}$ | Effective field including the applied RF field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\mathrm{static}}$ | Static effective-field contribution | $\mathrm{A\,m^{-1}}$ |
| $\mathbf h_c$ | Cosine RF-field amplitude | $\mathrm{A\,m^{-1}}$ |
| $\mathbf h_s$ | Sine RF-field amplitude | $\mathrm{A\,m^{-1}}$ |
| $f$ | RF drive frequency | $\mathrm{Hz}$ |
| $\varphi$ | RF phase | $\mathrm{rad}$ |

(nonlinear-frequency-response-assumptions-and-validity)=
## Assumptions and validity

Apply a uniform sinusoidal RF field to a relaxed state. At least one magnetic region must have positive Gilbert damping.

(nonlinear-frequency-response-python-api)=
## Numerical controls in Python

Start from a relaxed state. Set the frequency endpoints in hertz and the two RF field
vectors in A/m. Use `continuation` to control the step size near a fold.

The table lists the main numerical controls for `study.stages.add_nonlinear_frequency_response`.
See the {doc}`Python reference </python-api/studies/nonlinear-orbits>` for all
arguments, defaults and their mapping to `ProblemIR`.

| Parameter | Type | Default | SI unit | Allowed values | Purpose | Backend | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `frequency_start_hz` | `float` | required | $\mathrm{Hz}$ | Finite and positive. endpoints must differ after conversion to angular frequency | First frequency endpoint for continuation | FEM CPU and supported GPU cases in FP64 | `study.driven_response.frequency_start_hz` |
| `frequency_stop_hz` | `float` | required | $\mathrm{Hz}$ | Finite and positive. endpoints may descend | Last frequency endpoint for continuation | FEM CPU and supported GPU cases in FP64 | `study.driven_response.frequency_stop_hz` |
| `harmonics` | `int` | `5` | $1$ | Integer $\ge1$ | Fourier harmonics retained for the driven response | FEM CPU and supported GPU cases in FP64 | `study.harmonics` |
| `phase_samples` | `int \| None` | `None` | $1$ | If set, integer $\ge4K+1$ | Phase samples used to project the driven response | FEM CPU and supported GPU cases in FP64 | `study.phase_samples` |
| `validation_samples` | `int \| None` | `None` | $1$ | If set, at least twice the projection count plus one | Independent phase samples for residual validation | FEM CPU and supported GPU cases in FP64 | `study.validation_samples` |
| `llg_residual_rtol` | `float` | `1e-8` | $1$ | Finite and $0<r<1$ | Relative tolerance for the full LLG residual | FEM CPU and supported GPU cases in FP64 | `study.llg_residual_rtol` |

### Example

In `examples/fem_driven_frc_foldover.py` a rotating field drives a damped magnet.
The relaxation stage supplies the initial state for continuation.

```python
# %% Build a small FEM sample.
import fullmag as fm

mu0 = 4.0e-7 * 3.141592653589793
gamma0 = 2.211e5
h_ref = 1.0e5
h_bias = 6.0e4
h_k = 4.0e4
h_rf = 9.0e2

study = fm.study("driven_frc")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(
    mode="manual",
    size=(20e-9, 20e-9, 20e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=20e-9)
body = study.geometry(fm.Box(8e-9, 8e-9, 8e-9), name="sample")
body.Ms = 8.0e5
body.Aex = 1.3e-11
body.Ku1 = mu0 * body.Ms * h_k / 2.0
body.anisU = (0.0, 0.0, 1.0)
body.alpha = 0.018
body.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
body.mesh(maximum_element_size=8e-9, order=1)
study.disable_demag()
study.exchange()
study.b_ext(0.0, 0.0, mu0 * h_bias)
study.build_domain_mesh()

# %% Relax, then follow the driven response branch.
study.stages.add_relax(
    stage_id="seed",
    algorithm="projected_gradient_bb",
    max_steps=1000,
    tolT=1e-8,
)
omega_ref = gamma0 * h_ref
study.stages.add_nonlinear_frequency_response(
    stage_id="frc",
    frequency_start_hz=1.05 * omega_ref / (2.0 * 3.141592653589793),
    frequency_stop_hz=0.90 * omega_ref / (2.0 * 3.141592653589793),
    excitation_field_a_per_m=(h_rf, 0.0, 0.0),
    excitation_quadrature_field_a_per_m=(0.0, h_rf, 0.0),
    harmonics=1,
    phase_samples=9,
    validation_samples=19,
    output_phase_count=24,
)
```

Save the example as a Python script and {doc}`open it in Control Room </getting-started/control-room>`.
Keep the stages in the order shown.

(nonlinear-frequency-response-problem-ir)=
## ProblemIR

The stage is serialized as `StudyIR::NonlinearDispersion` with `kind="nonlinear_dispersion"`, `regime="driven_frc"`, and `method="hbm_s2"`. The `driven_response` object stores the frequency interval, RF vectors, phase and continuation policy. Harmonic and validation controls are stored alongside it.

| Python value | ProblemIR destination |
| --- | --- |
| frequency endpoints and RF vectors | `study.driven_response` |
| RF phase and PALC controls | `study.driven_response.excitation_phase_rad`, `study.driven_response.continuation` |
| `harmonics`, `phase_samples`, `validation_samples`, `output_phase_count` | Orbit discretization and output fields |
| `llg_residual_rtol` | Full-LLG residual acceptance threshold |
| geometry, materials, field, damping and interactions | Shared model fields used by the native orbit evaluator |

(nonlinear-frequency-response-round-trip-and-failure-semantics)=
## Request and error handling

Requested intent includes both frequency endpoints and the RF field.
The resolved execution follows the damped orbit with `hbm_s2`. Equal endpoints or an invalid
sampling grid cause validation errors. Unsupported combinations include frozen
spins, additional time-dependent drives, currents and torques.

(nonlinear-frequency-response-implementation-mapping)=
## How the solver computes the result

A frequency sweep can miss a branch that turns back on itself. The pseudo-arclength
corrector `correct_driven_orbit_palc` varies frequency and orbit together. Each
accepted point contains the phase-resolved magnetization. A failed correction
or an excessive LLG residual prevents acceptance.

(nonlinear-frequency-response-discrete-realization)=
## Solver support

| Solver | Device | Status | Scope |
| --- | --- | --- | --- |
| FEM | CPU | implemented | P1 elements, FP64. Damped periodic response with pseudo-arclength continuation. |
| FEM | GPU | implemented | P1, FP64, finite samples or periodic cells driven by a uniform RF field. Both quadratures are supported. |
| FDM | CPU | unsupported | This stage requires a finite-element mesh. |
| FDM | GPU | unsupported | This stage requires a finite-element mesh. |

To run the [finite RF example](https://github.com/MateuszZelent/fullmag/blob/3797046b465f490a5e6ccfcfce18373c0d13b3f3/examples/fem_floquet_frc_stability_gpu.py) on a GPU, set
`study.engine("fem")`, `study.mode("strict")` and
`study.device("gpu", precision="double")`. The `auto` setting selects
the CPU. The GPU follows the branch in frequency with the cosine and sine
components of the pump. The drive fixes the time origin, so this orbit
does not require a neutral phase multiplier.

In the [periodic example with demagnetization](https://github.com/MateuszZelent/fullmag/blob/3797046b465f490a5e6ccfcfce18373c0d13b3f3/examples/validation/fem_forced_2b_bloch_demag_gpu.py), the orbit
is periodic across the cell. The signed Bloch vector enters the stability
calculation. The GPU uses a P2 potential in the sample and air, with an
outer Dirichlet boundary, uniform saturation magnetization in the magnetic
region and at most 1,024 free potential classes after periodic identification.
The execution record distinguishes the requested CG/AMG settings from the
dense LU factorization used for this solve. Check the reported residual
and tolerance when comparing runs.

(nonlinear-frequency-response-validation)=
## Checking the result

Plot amplitude against frequency in continuation order. Sorting by frequency
can connect different branches at a fold. Reduce the continuation step and
increase the harmonic order to check whether the turning points move.
Use {doc}`../eigensolvers/floquet-stability` to check the stability of each branch.

(nonlinear-frequency-response-limitations)=
## Limitations

The RF field is uniform in space and periodic in time. The resulting branch describes
that particular drive amplitude and polarization.

(nonlinear-frequency-response-scientific-bibliography)=
## Scientific bibliography

- Y. Li et al., “Nutation spectroscopy of a nanomagnet driven into deeply nonlinear ferromagnetic resonance,” *Physical Review X* **9**, 041036 (2019), [doi:10.1103/PhysRevX.9.041036](https://doi.org/10.1103/PhysRevX.9.041036). This paper gives experimental context; it is not validation evidence for Fullmag.

(nonlinear-frequency-response-source-code-index)=
## Source-code index

| Repository path | Stable symbol | Responsibility |
| --- | --- | --- |
| `packages/fullmag-py/src/fullmag/world.py` | `add_nonlinear_frequency_response` | Builds the public driven-orbit study stage. |
| `packages/fullmag-py/src/fullmag/model/study.py` | `class NonlinearFrequencyResponse` | Validates and serializes the driven orbit parameters. |
| `backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.cpp` | `correct_driven_orbit_palc` | Corrects the periodic response orbit using the native FEM field evaluator. |
| `crates/fullmag-ir/src/study.rs` | `nonlinear_fem_gpu_stage` | Classifies the HBM and Floquet stages eligible for CUDA before mesh and source checks. |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_driven_kernels.cuh` | `driven_residual` | Evaluates the driven residual with both RF quadratures at the current frequency. |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_driven.cuh` | `DrivenSystem` | Corrects the driven orbit at fixed frequency or with a pseudo-arclength constraint. |
| `backends/fem/gpu/frequency_domain/nonlinear/orbit_field_linear.cpp` | `OrbitFieldLinearOps::prepare_periodic_bloch` | Prepares the mass, exchange and optional P2 potential operators at the signed Bloch vector. |

## Related pages

- {doc}`response-solver` covers the small-signal harmonic response solver.
- {doc}`/numerical-methods/eigensolvers/nonlinear-orbits` covers conservative finite-amplitude modes.
- {doc}`/numerical-methods/eigensolvers/floquet-stability` analyzes periodic orbit stability.
