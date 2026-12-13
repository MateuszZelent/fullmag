---
title: Stability of periodic spin dynamics
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/physics/0844-fem-periodic-orbit-floquet-stability.md
---

(public-docs-numerical-methods-eigensolvers-floquet-stability)=
(numerical-methods-eigensolvers-floquet-stability)=
# Stability of periodic spin dynamics

(floquet-stability-problem-statement)=
## Problem statement

A periodic solution can satisfy the LLG equation and still be unstable. Floquet analysis tests how small perturbations change over one orbit period. In Fullmag, `study.stages.add_floquet_stability` consumes an earlier conservative orbit or driven periodic-response stage. It does not find that orbit itself.

(floquet-stability-governing-equations)=
## Governing equations and model

Linearizing the dynamics around a periodic magnetization gives a linear equation with periodic coefficients. Fullmag approximates its spectrum using a truncated Fourier, or Hill, expansion.

```{math}
:label: nonlinear-floquet-hill
\sum_{h'=-K_F}^{K_F} A_{h-h'}\eta_{h'} - \mathrm{i}h\omega_p\eta_h = \mu\eta_h,
\qquad
\rho=\exp\!\left(\frac{2\pi\mu}{\omega_p}\right).
```

Here $\omega_p$ is the orbit's angular frequency, $\mu$ is a Floquet exponent, and $\rho$ is its multiplier over one period. A multiplier with magnitude above one indicates linear growth. Fullmag uses the orbit's tangent-plane dynamics and certifies the spectrum with an increased harmonic truncation. For a travelling wave, the modulation wave vector labels the spatial sector being tested.

(floquet-stability-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $\omega_p$ | Angular frequency of the source orbit | $\mathrm{rad\,s^{-1}}$ |
| $K_F$ | Maximum absolute Fourier index in the Hill truncation | $1$ |
| $h$ | Floquet Fourier index | $1$ |
| $h'$ | Summation index in the Hill operator | $1$ |
| $h-h'$ | Index difference for the Fourier coupling block | $1$ |
| $A_{h-h'}$ | Fourier coefficient of the linearized tangent operator | $\mathrm{s^{-1}}$ |
| $\eta_h$ | Tangent perturbation at Fourier index h | $1$ |
| $\mu$ | Floquet exponent | $\mathrm{s^{-1}}$ |
| $\rho$ | Multiplier over one orbit period | $1$ |
| $\mathbf Q$ | Spatial modulation wave vector | $\mathrm{rad\,m^{-1}}$ |

(floquet-stability-assumptions-and-validity)=
## Assumptions and validity

Floquet analysis needs an earlier accepted periodic orbit and covers only the computed part of its spectrum. Nonzero modulation vectors must follow periodic directions in the mesh or the axial waveguide direction. Increasing the Hill truncation is a convergence check, not a proof by itself.

(floquet-stability-python-api)=
## Numerical controls in Python

Set `orbit_stage_id` to an earlier conservative or driven orbit in the same study.
For a driven curve, `arc_step_selector` chooses the accepted points to test.

The table lists the main numerical controls for `study.stages.add_floquet_stability`.
See the {doc}`Python reference </python-api/studies/nonlinear-orbits>` for all
arguments, defaults and their mapping to `ProblemIR`.

| Parameter | Type | Default | SI unit | Allowed values | Purpose | Backend | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `arc_step_selector` | `"last" \| "all" \| Sequence[int]` | `"last"` | $1$ | Non-empty, distinct, ascending non-negative integer indices | Continuation point or points to analyze | FEM CPU FP64 | `study.arc_step_selector` |
| `modulation_q_grid` | `Sequence[Sequence[float]]` | `[(0, 0, 0)]` | $\mathrm{rad\,m^{-1}}$ | Non-empty list of finite three-vectors, in rad/m | Bloch modulation vectors for stability analysis | FEM CPU FP64 | `study.modulation_q_grid` |
| `hill_harmonics` | `int` | `5` | $1$ | Integer in $[1,31]$ | Fourier-Hill truncation order | FEM CPU FP64 | `study.hill_harmonics` |
| `num_exponents` | `int` | `12` | $1$ | Integer in $[1,256]$ | Number of Floquet exponents requested | FEM CPU FP64 | `study.num_exponents` |
| `goldstone_multiplier_tol` | `float` | `1e-6` | $1$ | Finite and $0<r\le10^{-2}$ | Tolerance for identifying neutral multipliers | FEM CPU FP64 | `study.goldstone_multiplier_tol` |

### Example

In `examples/fem_floquet_larmor_stability.py` the first stage computes the orbit.
The second stage tests the growth of perturbations over one period.

```python
# %% Define a conservative FEM model.
import math
import fullmag as fm

study = fm.study("larmor_stability")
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
body.alpha = 0.0
body.m = fm.texture.uniform(0.0, 0.0, 1.0)
body.mesh(maximum_element_size=8e-9, order=1)
study.disable_demag()
study.b_ext(0.0, 0.0, 0.018)
study.build_domain_mesh()

# %% Add the orbit and its Floquet stability analysis.
frequency = fm.LLG().gamma * 0.018 / (4.0e-7 * math.pi)
study.stages.add_nonlinear_dispersion(
    stage_id="orbit",
    seed_angle_rad=0.65,
    frequency_seed_rad_s=0.98 * frequency,
    harmonics=1,
    output_phase_count=24,
)
study.stages.add_floquet_stability(
    stage_id="stability",
    orbit_stage_id="orbit",
    hill_harmonics=3,
    num_exponents=2,
)
```

Save the example as a Python script and {doc}`open it in Control Room </getting-started/control-room>`.
Keep the stages in the order shown.

(floquet-stability-problem-ir)=
## ProblemIR

The stage lowers to `StudyIR::FloquetStability`. It stores the source stage ID, selected orbit method, arc-point selection, modulation vectors, and spectral controls.

| Python value | ProblemIR destination |
| --- | --- |
| `orbit_stage_id` | `study.orbit_stage_id` |
| `arc_step_selector` | `study.arc_step_selector` |
| `modulation_q_grid` | `study.modulation_q_grid` |
| `hill_harmonics`, `num_exponents` | Floquet truncation and output count |
| `goldstone_multiplier_tol` | Neutral-mode check for autonomous zero-$Q$ cases |

(floquet-stability-round-trip-and-failure-semantics)=
## Request and error handling

The requested intent names the source orbit, continuation points and modulation
vectors. The resolved execution uses the accepted orbit from that stage. A missing
or later source stage causes validation errors. Unsupported combinations include
modulation along a nonperiodic axis of a 3D sample.

(floquet-stability-implementation-mapping)=
## How the solver computes the result

`solve_floquet_hill` projects the linearized tangent dynamics onto Fourier harmonics
of the source orbit. Each modulation vector gives a separate spectrum. The result
pairs each exponent with the multiplier over one period.

(floquet-stability-discrete-realization)=
## Solver support

| Solver | Device | Status | Scope |
| --- | --- | --- | --- |
| FEM | CPU | implemented | P1 elements, FP64. Fourier–Hill analysis of an accepted orbit. |
| FEM | GPU | unsupported | This stage requires the FEM CPU solver. |
| FDM | CPU | unsupported | This stage requires a finite-element mesh. |
| FDM | GPU | unsupported | This stage requires a finite-element mesh. |

(floquet-stability-validation)=
## Checking the result

For an autonomous orbit at zero modulation, shifting the time origin gives a
neutral perturbation. Look for its multiplier near one. A driven orbit has a fixed
RF phase, so the same check does not apply. Increase `hill_harmonics` and refine
the orbit independently before interpreting a multiplier close to the unit circle.

(floquet-stability-limitations)=
## Limitations

A growing multiplier establishes instability in that sector. A finite list of
decaying multipliers leaves uncomputed modes and wave vectors untested.

(floquet-stability-scientific-bibliography)=
## Scientific bibliography

- B. Deconinck and J. N. Kutz, “Computing spectra of linear operators using the Floquet–Fourier–Hill method,” *Journal of Computational Physics* **219** (2006), [doi:10.1016/j.jcp.2006.03.020](https://doi.org/10.1016/j.jcp.2006.03.020).

(floquet-stability-source-code-index)=
## Source-code index

| Repository path | Stable symbol | Responsibility |
| --- | --- | --- |
| `packages/fullmag-py/src/fullmag/world.py` | `add_floquet_stability` | Validates an earlier orbit stage and authors the public Floquet stage. |
| `crates/fullmag-plan/src/lib.rs` | `plan` | Checks FEM CPU P1 execution requirements and periodic modulation axes. |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `solve_floquet_hill` | Assembles and solves the Floquet-Hill variational problem. |

## Related pages

- {doc}`nonlinear-orbits` describes the conservative orbit stage.
- {doc}`/numerical-methods/frequency-domain/nonlinear-frequency-response` describes the driven orbit stage.
