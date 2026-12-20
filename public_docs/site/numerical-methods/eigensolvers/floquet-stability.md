---
title: Stability of periodic spin dynamics
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/physics/0844-fem-periodic-orbit-floquet-stability.md, docs/physics/0853-fem-gpu-nonlinear-orbits-and-floquet.md
---

(public-docs-numerical-methods-eigensolvers-floquet-stability)=
(numerical-methods-eigensolvers-floquet-stability)=
# Stability of periodic spin dynamics

(floquet-stability-problem-statement)=
## Problem statement

An orbit can satisfy the full nonlinear equation of motion and still be unstable.
`study.stages.add_floquet_stability` measures how a small perturbation changes over
one period of an orbit that Fullmag has already computed. Choose a conservative
orbit, an RF-driven response or a self-sustained oscillation at fixed DC current.

(floquet-stability-governing-equations)=
## Governing equations and model

For a conservative or RF-driven orbit, the solver linearizes the full LLG dynamics
along the stored trajectory. For a DC oscillator, it also differentiates the
spin torque with respect to magnetization while holding the selected current
fixed. The generator includes the time derivative of the moving tangent basis.
Its Fourier coefficients enter the truncated Hill equation.

```{math}
:label: nonlinear-floquet-hill
\sum_{h'=-K_F}^{K_F} A_{h-h'}\eta_{h'} - \mathrm{i}h\omega_p\eta_h = \mu\eta_h,
\qquad
\rho=\exp\!\left(\frac{2\pi\mu}{\omega_p}\right).
```

The Fourier coefficients of the periodic tangent operator couple harmonics with index difference $h-h^\prime$. The term $-\mathrm ih\omega_p$ comes from differentiating the harmonic factor. The multiplier advances a perturbation through the period $2\pi/\omega_p$.

Here $\omega_p$ is the orbit's angular frequency, $\mu$ is a Floquet exponent, and $\rho$ is its multiplier over one period. A multiplier whose magnitude exceeds one by more than the numerical uncertainty signals linear growth. Fullmag compares two successive harmonic truncations. The modulation wave vector labels the spatial sector being tested.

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
| $\eta_h$, $\eta_{h'}$ | Tangent perturbation at the indicated Fourier index | $1$ |
| $\mathrm{i}$ | Imaginary unit | $1$ |
| $\pi$ | Half a revolution in radians | $1$ |
| $\mu$ | Floquet exponent | $\mathrm{s^{-1}}$ |
| $\rho$ | Multiplier over one orbit period | $1$ |
| $\mathbf Q$ | Spatial modulation wave vector | $\mathrm{rad\,m^{-1}}$ |

(floquet-stability-assumptions-and-validity)=
## Assumptions and validity

| Source orbit | Allowed modulation vectors | Phase reference |
| --- | --- | --- |
| Finite conservative orbit (2A) | One zero vector | Time translation of the orbit |
| Travelling wave (2A) | Axial vectors along the waveguide with a nonzero carrier wave number | Time translation at zero modulation |
| RF-driven response (2B) | Zero or supported periodic directions in a periodic cell | External RF phase |
| DC oscillator (2C) | One zero vector for a finite sample | Time translation at fixed current |

For a periodic RF-driven cell the same Bloch vector applies to every temporal
harmonic. With the supported periodic demagnetizing field, each sector uses
its own Poisson solve in the magnetic region and surrounding air, with a
Dirichlet condition on the outer boundary. For a travelling wave the
Cartesian sidebands include the carrier wave number.

(floquet-stability-python-api)=
## Numerical controls in Python

Use `orbit_stage_id` to select a source in the same study. The
{doc}`Python reference </python-api/studies/nonlinear-orbits>` includes a
driven branch and a DC oscillator with spin-orbit torque.

| Parameter | Type | Default | SI unit | Allowed values | Purpose | Backend | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `stage_id` | `str \| None` | `None` | $1$ | Non-empty when supplied | Identifier for this analysis stage | FEM CPU and supported GPU cases in FP64 | `pipeline.stages[*].stage_id` |
| `orbit_stage_id` | `str` | required | $1$ | ID of an earlier conservative, RF-driven or autonomous current-driven orbit | Source of the accepted orbit samples | FEM CPU and supported GPU cases in FP64 | `study.orbit_stage_id` |
| `arc_step_selector` | `"last" \| "all" \| Sequence[int]` | `"last"` | $1$ | Use a named selection or a non-empty, strictly increasing list of valid zero-based u64 indices | Accepted points to analyze in branch order | FEM CPU and supported GPU cases in FP64 | `study.arc_step_selector` |
| `modulation_q_grid` | `Sequence[Sequence[float]]` | `((0.0, 0.0, 0.0),)` | $\mathrm{rad\,m^{-1}}$ | Distinct finite three-vectors, at least one. For a DC oscillator use only the zero vector | Spatial Bloch sectors | FEM CPU and supported GPU cases in FP64 | `study.modulation_q_grid` |
| `hill_harmonics` | `int \| None` | `None` | $1$ | Resolved order in $[1,31]$ covering the source harmonics and supported by its saved phases | Fourier order of the perturbation | FEM CPU and supported GPU cases in FP64 | `study.hill_harmonics` |
| `num_exponents` | `int` | `12` | $1$ | Integer in $[1,256]$, at most the active tangent dimension for the solve | Number of leading exponents to return | FEM CPU and supported GPU cases in FP64 | `study.num_exponents` |
| `goldstone_multiplier_tol` | `float` | `1e-6` | $1$ | Finite and $0<r\le10^{-2}$ | Tolerance for the autonomous phase multiplier at zero modulation | FEM CPU and supported GPU cases in FP64 | `study.goldstone_multiplier_tol` |

The source must save at least `2 * hill_harmonics + 1` phases and at most
128. When you omit `hill_harmonics`, the builder takes the larger of five
and the orbit order, then caps that value at `(output_phase_count - 1) // 2`.
For example, order five needs at least eleven samples. Setting
`phase_samples` only changes the orbit projection grid. Increase
`output_phase_count` to give the Floquet stage more samples.

### Example

In `examples/fem_floquet_larmor_stability.py` the first stage computes the orbit.
The second stage tests the growth of perturbations over one period.

```python
# %% Define a conservative FEM model.
import math
import fullmag as fm

study = fm.study("fem_floquet_larmor_stability")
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
body = study.geometry(fm.Box(8e-9, 8e-9, 8e-9), name="macrospin_cube")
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
    stage_id="larmor_orbit",
    seed_angle_rad=0.65,
    frequency_seed_rad_s=0.98 * frequency,
    harmonics=1,
    output_phase_count=24,
)
study.stages.add_floquet_stability(
    stage_id="larmor_stability",
    orbit_stage_id="larmor_orbit",
    hill_harmonics=3,
    num_exponents=2,
)
```

Save the example as a Python script and {doc}`open it in Control Room </getting-started/control-room>`.
Keep the stages in the order shown.

(floquet-stability-problem-ir)=
## ProblemIR

The Larmor example above produces this `study` payload for the second
stage. The pipeline stores `stage_id` separately. For a finite harmonic-balance
source at zero modulation, the serializer omits `orbit_method`. A travelling
wave or a request with nonzero modulation records it explicitly.

```json
{
  "kind": "floquet_stability",
  "dynamics": {"kind": "llg", "gyromagnetic_ratio": 221100.0, "integrator": "auto", "fixed_timestep": null},
  "orbit_stage_id": "larmor_orbit",
  "arc_step_selector": "last",
  "modulation_q_grid": [[0.0, 0.0, 0.0]],
  "hill_harmonics": 3,
  "num_exponents": 2,
  "goldstone_multiplier_tol": 1e-6,
  "sampling": {"outputs": []}
}
```

(floquet-stability-round-trip-and-failure-semantics)=
## Request and error handling

The requested intent names the source orbit, continuation points and modulation
vectors. The resolved execution uses the accepted orbit from that stage. A missing
or later source stage causes validation errors. Unsupported combinations include
modulation along a nonperiodic axis of a 3D sample. For a 2C source the
planner reuses the accepted FEM plan. The runner binds the spectrum to
the selected point's signed current, frequency and saved magnetization
samples. Check `source_point_index`, `source_current_density_a_per_m2` and
`source_phase_samples_sha256` in `artifacts/floquet_stability/spectra.jsonl`.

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
| FEM | GPU | implemented | P1, FP64. Finite HBM orbits at zero modulation and driven periodic cells at fixed signed modulation. |
| FDM | CPU | unsupported | This stage requires a finite-element mesh. |
| FDM | GPU | unsupported | This stage requires a finite-element mesh. |

Use `study.engine("fem")`, `study.mode("strict")` and
`study.device("gpu", precision="double")` for the orbit and its stability
stage. Selecting `auto` keeps the solve on the CPU. The GPU accepts
finite conservative and DC orbits at zero modulation. For a driven periodic
cell the [four-sector example](https://github.com/MateuszZelent/fullmag/blob/3797046b465f490a5e6ccfcfce18373c0d13b3f3/examples/validation/fem_forced_2b_bloch_demag_gpu.py) keeps the orbit at $\Gamma$
and uses the same signed $Q$ for every temporal harmonic of a perturbation.
The travelling-wave cross-section method requires the CPU.

For $P$ operator phases and $N$ independent spins, the GPU evaluates the
field and its two tangent actions per spin in batches, giving $P(1+2N)$
field evaluations. The CPU's centered differences give $P(1+4N)$ in the
corresponding finite HBM case. These counts describe the operator work,
not the number of kernels.

(floquet-stability-validation)=
## Checking the result

**Autonomous orbit at zero modulation.** Shifting the time origin gives
a neutral perturbation. The solver checks the phase tangent against the
variational equation. A multiplier close to one can belong to a different
mode, and a short output list can omit the phase mode. Identify the phase
direction before interpreting transverse growth. Near a turning point of
a DC branch, the phase and amplitude directions can coalesce. The solver
rejects an unresolved pair if the requested list would otherwise substitute
a more strongly damped mode.

**RF-driven orbit.** The pump fixes the phase. The solver makes no
Goldstone check for this source. In the rotating-field example in the
{doc}`Python reference </python-api/studies/nonlinear-orbits>`, the largest
multiplier magnitudes at points 32, 320 and 460 were approximately 0.9004,
1.0809 and 0.8897. The middle point has a growing perturbation.

Increase the orbit order and the Hill order independently. At a repeated
exponent, a change of basis within a degenerate subspace can change
individual eigenvectors. Compare multiplicities and the subspaces they span.
Both solvers compare polarizations between successive truncations in
a finite sample and in each Bloch sector. If the requested list cuts through
a multiplet, the comparison includes the entire eigenspace. Two modes with
the same multiplier can have distinct Fourier support and count as
independent directions.

(floquet-stability-limitations)=
## Limitations

A multiplier reliably outside the unit circle establishes linear instability
in its sector. A perturbation can also grow transiently while all multipliers
remain inside the unit circle. A finite list of decaying modes leaves other
modes and wave vectors untested.
The dense CPU solver limits the refined Hill matrix to 512 complex degrees
of freedom. It also checks the cost of the field evaluations before solving.
The GPU path instead checks memory before allocation. The
[full Larmor example](https://github.com/MateuszZelent/fullmag/blob/3797046b465f490a5e6ccfcfce18373c0d13b3f3/examples/validation/fem_floquet_larmor_full_gpu.py)
uses 14 independent spins and a refined order of 10, giving
$2\times14\times21=588$ complex degrees of freedom. The largest feasible
order depends on available memory. cuSOLVER's dense `Xgeev` uses both
the GPU and the host.
Its host workspace, the selected eigenvectors for each band and the
temporary data for comparing subspaces each have a separate 256 MiB budget.
These limits do not bound total process memory.

(floquet-stability-scientific-bibliography)=
## Scientific bibliography

- B. Deconinck and J. N. Kutz, “Computing spectra of linear operators using the Floquet–Fourier–Hill method,” *Journal of Computational Physics* **219** (2006), [doi:10.1016/j.jcp.2006.03.020](https://doi.org/10.1016/j.jcp.2006.03.020).

(floquet-stability-source-code-index)=
## Source-code index

| Repository path | Stable symbol | Responsibility |
| --- | --- | --- |
| `packages/fullmag-py/src/fullmag/world.py` | `add_floquet_stability` | Validates an earlier orbit stage and authors the public Floquet stage. |
| `crates/fullmag-plan/src/lib.rs` | `plan` | Checks FEM P1 execution requirements and periodic modulation axes. |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `solve_floquet_hill` | Assembles and solves the Floquet-Hill variational problem. |
| `packages/fullmag-py/src/fullmag/model/study.py` | `class FloquetStability` | Lowers the selected source, points and modulation vectors to ProblemIR. |
| `crates/fullmag-plan/src/lib.rs` | `plan_floquet_stability_from_auto_oscillator_source` | Checks the accepted finite DC plan and single zero sector. |
| `crates/fullmag-runner/src/floquet_orbit_source.rs` | `open_branch` | Validates the accepted points and loads the signed current and sample hash. |
| `backends/fem/shared/frequency_domain/nonlinear/floquet_hill_refinement.hpp` | `minimum_cost_spectrum_matching` | Matches leading modes and compares degenerate subspaces in finite samples and Bloch sectors. |
| `backends/fem/tests/frequency_domain/floquet_hill_contract.cpp` | `auto_oscillator_checks_full_llgs_before_linearizing` | Checks the DC torque derivative and the coalescence of phase and amplitude. |
| `backends/fem/tests/frequency_domain/floquet_hill_contract.cpp` | `bool refinement_preserves_polarization_under_time_rescaling` | Tests polarization matching for slow and fast driven orbits. |
| `examples/fem_floquet_frc_stability.py` | `study` | Selects the three points in the rotating-field example. |
| `examples/validation/check_fem_forced_2b_bloch_demag.py` | `check_bloch_demag` | Compares the four Bloch sectors with direct integration over one period. |
| `crates/fullmag-ir/src/study.rs` | `nonlinear_fem_gpu_stage` | Classifies the HBM and Floquet stages eligible for CUDA before mesh and source checks. |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu` | `__global__ void build_hill_matrix_kernel` | Assembles the dense Fourier–Hill matrix for a finite sample. |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill_operator.cu` | `__global__ void build_periodic_cell_hill_matrix_kernel` | Assembles the Fourier–Hill matrix with one Bloch vector shared by all temporal harmonics. |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill_eigensolver.cu` | `solve_fp64_hill_xgeev` | Computes complex right eigenpairs with cuSOLVER and bounds the host workspace. |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu` | `bool resolve_physical_phase` | Resolves the physical phase direction in the neutral eigenspace before transverse classification. |

## Related pages

- {doc}`nonlinear-orbits` describes the conservative orbit stage.
- {doc}`/numerical-methods/frequency-domain/nonlinear-frequency-response` describes the driven orbit stage.
- {doc}`/python-api/studies/nonlinear-orbits` shows how to set up a DC oscillator and inspect its output.
