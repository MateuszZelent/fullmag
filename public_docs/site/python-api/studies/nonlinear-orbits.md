---
title: Nonlinear periodic-orbit studies
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: packages/fullmag-py/src/fullmag/world.py, packages/fullmag-py/src/fullmag/model/study.py, crates/fullmag-plan/src/lib.rs
---

(public-docs-python-api-studies-nonlinear-orbits)=
# Nonlinear periodic-orbit studies

Use `study.stages.add_nonlinear_dispersion(...)` to find a finite-amplitude conservative orbit. Use
`study.stages.add_nonlinear_frequency_response(...)` for a driven periodic response, including
frequency foldover. Add `study.stages.add_floquet_stability(...)` after either orbit stage to test
its linear stability. These stages solve periodic nonlinear LLG; they are separate from the linear
eigenmode and small-signal frequency-response stages in {doc}`eigenmodes` and
{doc}`frequency-response`.

(python-api-studies-nonlinear-orbits-problem-statement)=
## Physical models

### Conservative periodic orbit

For zero Gilbert damping and static conservative fields, the stage searches for a non-stationary,
periodic magnetization. The orbit may have a spatially uniform profile or, with the waveguide
request, a travelling-wave phase across a two-dimensional FEM cross-section.

(governing-equations)=

```{math}
:label: eq-nonlinear-orbit-llg
\omega\,\partial_\tau\mathbf m(\tau)
=-\gamma_0\,\mathbf m(\tau)\times\mathbf H_{\mathrm{eff}}[\mathbf m(\tau)],
\qquad |\mathbf m|=1,
\qquad \mathbf m(\tau+2\pi)=\mathbf m(\tau).
```

The amplitude is fixed by the spin action. If `action_target_j_s` is omitted, the stage takes the
action of the projected seed orbit.

```{math}
:label: eq-nonlinear-orbit-action
\mathcal I[\mathbf Q]=\frac{1}{4\pi}\sum_j s_j
\int_0^{2\pi}(Q_{j1}Q'_{j2}-Q_{j2}Q'_{j1})\,d\tau,
\qquad
\delta\bigl(\overline{\mathcal E}-\omega\mathcal I\bigr)=0.
```

The solver represents the orbit with a finite Fourier series and reconstructs unit magnetization
through a spherical chart. It checks the full LLG residual on an independent phase grid. A small
projected residual alone does not certify an orbit.

### Driven periodic response

The driven stage solves the full Gilbert equation with cosine and sine RF field components. The
field phase fixes the response phase, so the amplitude is not constrained by a separate action.

```{math}
:label: eq-nonlinear-driven-llg
\begin{aligned}
\partial_t\mathbf m &=-\frac{\gamma_0}{1+\alpha^2}
\left[\mathbf m\times\mathbf H_{\mathrm{eff}}
+\alpha\,\mathbf m\times(\mathbf m\times\mathbf H_{\mathrm{eff}})\right],\\
\mathbf H_{\mathrm{eff}}(t)&=\mathbf H_{\mathrm{stat}}[\mathbf m]
+\mathbf h_{\mathrm c}\cos(2\pi f t+\phi)
+\mathbf h_{\mathrm s}\sin(2\pi f t+\phi),\\
\mathbf m(t+1/f)&=\mathbf m(t),\qquad |\mathbf m|=1.
\end{aligned}
```

`add_nonlinear_frequency_response` follows the branch between `frequency_start_hz` and
`frequency_stop_hz` with pseudo-arclength continuation. The endpoints may be given in either order;
this lets the continuation follow a branch through a fold.

### Floquet stability

A Floquet stage reads one converged orbit from an earlier conservative or driven orbit stage. It linearizes LLG around
that time-periodic state and solves for its Floquet exponents and multipliers.

```{math}
:label: eq-nonlinear-floquet
\dot{\boldsymbol\eta}=A(t)\boldsymbol\eta,
\qquad
\boldsymbol\eta(t)=e^{\mu t}\sum_{h=-K_F}^{K_F}
\widehat{\boldsymbol\eta}_h e^{\mathrm i h\omega_p t},
\qquad
\rho=e^{\mu T},\quad T=2\pi/\omega_p.
```

A multiplier with $|\rho|>1$ indicates a linearly growing perturbation. `modulation_q_grid` selects
spatial Bloch sectors. For a travelling-wave orbit, the carrier wave number and modulation wave
number are separate inputs.

(python-api-studies-nonlinear-orbits-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $\mathbf m$ | Unit magnetization field | $1$ |
| $\mathbf H_{\mathrm{eff}}$, $\mathbf H_{\mathrm{stat}}$ | Effective and static magnetic field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf h_{\mathrm c}$, $\mathbf h_{\mathrm s}$ | Cosine and sine RF-field amplitudes | $\mathrm{A\,m^{-1}}$ |
| $\gamma_0$ | Positive gyromagnetic ratio for fields in A/m | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\alpha$ | Gilbert damping | $1$ |
| $t$, $T$ | Time and orbit period | $\mathrm{s}$ |
| $\tau$, $\phi$ | Orbit phase and RF phase | $\mathrm{rad}$ |
| $f$, $f_{\mathrm{start}}$, $f_{\mathrm{stop}}$ | Drive frequency and continuation endpoints | $\mathrm{Hz}$ |
| $\omega$, $\omega_p$ | Orbit angular frequency | $\mathrm{rad\,s^{-1}}$ |
| $\mathbf Q$ | Two tangent coordinates in the spherical chart | $1$ |
| $s_j$ | Spin-action weight for node $j$ | $\mathrm{J\,s}$ |
| $j$, $h$, $K$, $K_F$ | Spatial index, harmonic index, and Fourier truncations | $1$ |
| $\overline{\mathcal E}$ | Period-averaged energy | $\mathrm{J}$ |
| $\mathcal I$ | Orbit action | $\mathrm{J\,s}$ |
| $\boldsymbol\eta$ | Floquet perturbation coordinates | $1$ |
| $A(t)$ | Linearized tangent-plane generator | $\mathrm{s^{-1}}$ |
| $\mu$ | Complex Floquet exponent | $\mathrm{s^{-1}}$ |
| $\rho$ | Floquet multiplier | $1$ |
| $\mathbf k$, $\mathbf q$ | Travelling-wave carrier and modulation wave vectors | $\mathrm{rad\,m^{-1}}$ |

(python-api-studies-nonlinear-orbits-assumptions-and-validity)=
## Supported configurations

| Solver | Device | Status | Scope |
| --- | --- | --- | --- |
| FEM | CPU | Implemented | P1 finite elements, FP64. Conservative orbits also accept the documented transverse waveguide request. Floquet stability reads an earlier orbit stage. |
| FEM | GPU | Unsupported | Planner rejects the stage; it does not fall back from GPU to CPU. |
| FDM | CPU | Unsupported | No native FDM periodic-orbit solver is registered. |
| FDM | GPU | Unsupported | No native FDM periodic-orbit solver is registered. |

The planner also checks the physical model before execution:

- **Conservative orbits** require zero Gilbert damping, no current or torque drive, and static conservative fields. The
  full-geometry carrier must not contain periodic node constraints. Use `waveguide=...` for the
  supported travelling-wave cross-section formulation.
- **Driven responses** require finite, nonnegative damping with at least one positive value. The RF vectors must
  each have three finite components, and at least one of the cosine or quadrature vectors must be
  nonzero. Current-driven, torque-driven, and other time-dependent field drives are not supported.
- **Floquet** requires `orbit_stage_id` to name an earlier conservative or driven orbit stage. A nonzero modulation vector
  is supported only for a travelling-wave conservative orbit or driven orbit. For a waveguide, every
  modulation vector must be parallel to its axis and the carrier wave number must be nonzero.
- All three stages require FEM P1 and FP64. An unsupported combination fails during planning with its
  reason; `auto` may select FEM, but an explicit unsupported device is never substituted.

(python-api-studies-nonlinear-orbits-python-api)=
## Python API

### Conservative orbit

This standalone FEM CPU example creates a finite cone seed, then finds its conservative orbit.

```python
# %% Conservative nonlinear orbit
import math
import fullmag as fm

study = fm.study("conservative_orbit")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(120e-9, 120e-9, 120e-9), padding=(0.0, 0.0, 0.0))
study.universe.mesh(maximum_element_size=45e-9)

magnet = study.geometry(fm.Box(60e-9, 60e-9, 60e-9), name="magnet")
magnet.Ms = 800e3
magnet.Aex = 13e-12
magnet.alpha = 0.0
magnet.m = fm.texture.uniform(0.0, 0.0, 1.0)
magnet.mesh(maximum_element_size=30e-9, order=1)
study.build_domain_mesh()
study.disable_demag()
study.b_ext(0.0, 0.0, 0.018)

study.stages.add_nonlinear_dispersion(
    stage_id="orbit",
    seed_angle_rad=math.radians(65.0),
    frequency_seed_rad_s=3.0e9,
    harmonics=3,
    output_phase_count=24,
)
```

`frequency_seed_rad_s` is an initial guess, not a result constraint. `seed_angle_rad` defines the
initial cone and may differ from the converged orbit amplitude.

### Driven response and its stability

```python
# %% Damped, driven FEM orbit followed by a Floquet calculation
import math
import fullmag as fm

study = fm.study("driven_orbit")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(20e-9, 20e-9, 20e-9), padding=(0.0, 0.0, 0.0))
study.universe.mesh(maximum_element_size=20e-9)

magnet = study.geometry(fm.Box(8e-9, 8e-9, 8e-9), name="magnet")
magnet.Ms = 800e3
magnet.Aex = 13e-12
magnet.Ku1 = 0.5 * (4.0e-7 * math.pi) * magnet.Ms * 4.0e4
magnet.anisU = (0.0, 0.0, 1.0)
magnet.alpha = 0.018
magnet.m = fm.texture.uniform(0.0, 0.0, 1.0)
magnet.mesh(maximum_element_size=8e-9, order=1)
study.exchange()
study.disable_demag()
study.b_ext(0.0, 0.0, 4.0e-7 * math.pi * 6.0e4)
study.build_domain_mesh()
study.stages.add_relax(stage_id="static_seed", algorithm="projected_gradient_bb", max_steps=1000, tolT=1e-8)

study.stages.add_nonlinear_frequency_response(
    stage_id="frc",
    frequency_start_hz=4.4e9,
    frequency_stop_hz=3.6e9,
    excitation_field_a_per_m=(900.0, 0.0, 0.0),
    excitation_quadrature_field_a_per_m=(0.0, 900.0, 0.0),
    excitation_phase_rad=0.0,
    continuation=fm.PalcContinuationPolicy(max_steps=160),
    harmonics=1,
    output_phase_count=8,
)
study.stages.add_floquet_stability(
    stage_id="stability",
    orbit_stage_id="frc",
    arc_step_selector="last",
    modulation_q_grid=[(0.0, 0.0, 0.0)],
    hill_harmonics=5,
    num_exponents=6,
)
```

### Stage parameters

`stage_id` is optional; when omitted, Fullmag assigns a stage ID. Units are SI.

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `add_nonlinear_dispersion.stage_id` | `str \| None` | `None` | $1$ | Non-empty when supplied; otherwise Fullmag assigns a stage ID | Optional identifier for the conservative orbit stage | FEM CPU FP64; no GPU or FDM implementation | `pipeline.stages[*].stage_id` |
| `add_nonlinear_frequency_response.stage_id` | `str \| None` | `None` | $1$ | Non-empty when supplied; otherwise Fullmag assigns a stage ID | Optional identifier for the driven-response stage | FEM CPU FP64; no GPU or FDM implementation | `pipeline.stages[*].stage_id` |
| `add_floquet_stability.stage_id` | `str \| None` | `None` | $1$ | Non-empty when supplied; otherwise Fullmag assigns a stage ID | Optional identifier for the Floquet stage | FEM CPU FP64; no GPU or FDM implementation | `pipeline.stages[*].stage_id` |
| `add_nonlinear_dispersion.seed_angle_rad` | `float` | required | $\mathrm{rad}$ | Finite and $0<\theta<\pi$ | Initial cone angle around the reference magnetization | FEM CPU FP64; no GPU or FDM implementation | `study.seed_angle_rad` |
| `add_nonlinear_dispersion.frequency_seed_rad_s` | `float` | required | $\mathrm{rad\,s^{-1}}$ | Finite and positive | Initial angular-frequency guess for the conservative orbit | FEM CPU FP64; no GPU or FDM implementation | `study.frequency_seed_rad_s` |
| `add_nonlinear_dispersion.action_target_j_s` | `float \| None` | `None` | $\mathrm{J\,s}$ | Finite and positive; use the per-length target in `waveguide` instead | Optional total spin-action target for the orbit | FEM CPU FP64; no GPU or FDM implementation | `study.action_target_j_s` |
| `add_nonlinear_dispersion.harmonics` | `int` | `8` | $1$ | Integer $\ge1$ | Fourier harmonics retained for the orbit | FEM CPU FP64; no GPU or FDM implementation | `study.harmonics` |
| `add_nonlinear_dispersion.phase_samples` | `int \| None` | `None` | $1$ | If set, integer $\ge4K+1$ | Phase samples used to project the orbit | FEM CPU FP64; no GPU or FDM implementation | `study.phase_samples` |
| `add_nonlinear_dispersion.validation_samples` | `int \| None` | `None` | $1$ | If set, at least twice the projection count plus one | Independent phase samples used for residual validation | FEM CPU FP64; no GPU or FDM implementation | `study.validation_samples` |
| `add_nonlinear_dispersion.output_phase_count` | `int` | `64` | $1$ | Integer $\ge2K+1$ | Number of phase samples written to the result | FEM CPU FP64; no GPU or FDM implementation | `study.output_phase_count` |
| `add_nonlinear_dispersion.llg_residual_rtol` | `float` | `1\times10^{-8}` | $1$ | Finite and $0<r<1$ | Relative tolerance for the full LLG residual | FEM CPU FP64; no GPU or FDM implementation | `study.llg_residual_rtol` |
| `add_nonlinear_dispersion.waveguide` | `WaveguideOrbit \| Mapping \| None` | `None` | $1$ | Strict v1 cross-section, frame, wave vector, and reference magnetization schema | Optional cross-section model for a travelling-wave orbit | FEM CPU FP64; no GPU or FDM implementation | `study.waveguide` |
| `add_nonlinear_frequency_response.method` | `Literal["hbm_s2"]` | `"hbm_s2"` | $1$ | Any other method raises `ValueError` | Harmonic-balance method used for the driven branch | FEM CPU FP64; no GPU or FDM implementation | `study.method` |
| `add_nonlinear_frequency_response.frequency_start_hz` | `float` | required | $\mathrm{Hz}$ | Finite and positive; endpoints must differ after conversion to angular frequency | First frequency endpoint for continuation | FEM CPU FP64; no GPU or FDM implementation | `study.driven_response.frequency_start_hz` |
| `add_nonlinear_frequency_response.frequency_stop_hz` | `float` | required | $\mathrm{Hz}$ | Finite and positive; endpoints may descend | Last frequency endpoint for continuation | FEM CPU FP64; no GPU or FDM implementation | `study.driven_response.frequency_stop_hz` |
| `add_nonlinear_frequency_response.excitation_field_a_per_m` | `tuple[float, float, float]` | required | $\mathrm{A\,m^{-1}}$ | Three finite values | Cosine RF-field amplitude | FEM CPU FP64; no GPU or FDM implementation | `study.driven_response.excitation_field_a_per_m` |
| `add_nonlinear_frequency_response.excitation_quadrature_field_a_per_m` | `tuple[float, float, float] \| None` | `None` (normalized to zero) | $\mathrm{A\,m^{-1}}$ | If set, three finite values; cosine and sine fields cannot both be zero | Sine-quadrature RF-field amplitude | FEM CPU FP64; no GPU or FDM implementation | `study.driven_response.excitation_quadrature_field_a_per_m` |
| `add_nonlinear_frequency_response.excitation_phase_rad` | `float` | `0` | $\mathrm{rad}$ | Finite | Shared phase offset of the RF field | FEM CPU FP64; no GPU or FDM implementation | `study.driven_response.excitation_phase_rad` |
| `add_nonlinear_frequency_response.continuation` | `PalcContinuationPolicy \| Mapping \| None` | `None` (default policy) | $1$ | Allowed fields only; see next table | Pseudo-arclength continuation controls | FEM CPU FP64; no GPU or FDM implementation | `study.driven_response.continuation` |
| `add_nonlinear_frequency_response.harmonics` | `int` | `5` | $1$ | Integer $\ge1$ | Fourier harmonics retained for the driven response | FEM CPU FP64; no GPU or FDM implementation | `study.harmonics` |
| `add_nonlinear_frequency_response.phase_samples` | `int \| None` | `None` | $1$ | If set, integer $\ge4K+1$ | Phase samples used to project the driven response | FEM CPU FP64; no GPU or FDM implementation | `study.phase_samples` |
| `add_nonlinear_frequency_response.validation_samples` | `int \| None` | `None` | $1$ | If set, at least twice the projection count plus one | Independent phase samples for residual validation | FEM CPU FP64; no GPU or FDM implementation | `study.validation_samples` |
| `add_nonlinear_frequency_response.output_phase_count` | `int` | `64` | $1$ | Integer $\ge2K+1$ | Number of phase samples written to the result | FEM CPU FP64; no GPU or FDM implementation | `study.output_phase_count` |
| `add_nonlinear_frequency_response.llg_residual_rtol` | `float` | `1\times10^{-8}` | $1$ | Finite and $0<r<1$ | Relative tolerance for the full LLG residual | FEM CPU FP64; no GPU or FDM implementation | `study.llg_residual_rtol` |
| `add_floquet_stability.orbit_stage_id` | `str` | required | $1$ | Non-empty ID of an earlier conservative or driven orbit stage | Earlier conservative or driven orbit to analyze | FEM CPU FP64; no GPU or FDM implementation | `study.orbit_stage_id` |
| `add_floquet_stability.arc_step_selector` | `"last" \| "all" \| Sequence[int]` | `"last"` | $1$ | Non-empty, distinct, ascending non-negative integer indices | Continuation point or points to analyze | FEM CPU FP64; no GPU or FDM implementation | `study.arc_step_selector` |
| `add_floquet_stability.modulation_q_grid` | `Sequence[Sequence[float]]` | `[(0, 0, 0)]` | $\mathrm{rad\,m^{-1}}$ | Non-empty list of finite three-vectors, in rad/m | Bloch modulation vectors for stability analysis | FEM CPU FP64; no GPU or FDM implementation | `study.modulation_q_grid` |
| `add_floquet_stability.hill_harmonics` | `int` | `5` | $1$ | Integer in $[1,31]$ | Fourier-Hill truncation order | FEM CPU FP64; no GPU or FDM implementation | `study.hill_harmonics` |
| `add_floquet_stability.num_exponents` | `int` | `12` | $1$ | Integer in $[1,256]$ | Number of Floquet exponents requested | FEM CPU FP64; no GPU or FDM implementation | `study.num_exponents` |
| `add_floquet_stability.goldstone_multiplier_tol` | `float` | `1\times10^{-6}` | $1$ | Finite and $0<r\le10^{-2}$ | Tolerance for identifying neutral multipliers | FEM CPU FP64; no GPU or FDM implementation | `study.goldstone_multiplier_tol` |

All lengths and coordinates in `waveguide` are in metres; its carrier vector is in rad/m and its
optional action target is in J s/m. The waveguide schema rejects unknown keys, invalid node indices,
non-unit reference magnetization on magnetic nodes, and nonzero reference magnetization on air nodes.

`PalcContinuationPolicy` controls the driven-response branch corrector:

Continuation-policy fields:

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `PalcContinuationPolicy.initial_arc_step` | `float` | `0.01` | $1$ | $0<\text{min}\le\text{initial}\le\text{max}\le2$ | First pseudo-arclength step along the response branch | FEM CPU FP64; no GPU or FDM implementation | `study.driven_response.continuation.initial_arc_step` |
| `PalcContinuationPolicy.min_arc_step` | `float` | `1\times10^{-5}` | $1$ | Same ordering constraint | Smallest allowed pseudo-arclength step | FEM CPU FP64; no GPU or FDM implementation | `study.driven_response.continuation.min_arc_step` |
| `PalcContinuationPolicy.max_arc_step` | `float` | `0.05` | $1$ | Same ordering constraint | Largest allowed pseudo-arclength step | FEM CPU FP64; no GPU or FDM implementation | `study.driven_response.continuation.max_arc_step` |
| `PalcContinuationPolicy.max_steps` | `int` | `160` | $1$ | Integer in `[1,10000]` | Maximum continuation steps | FEM CPU FP64; no GPU or FDM implementation | `study.driven_response.continuation.max_steps` |
| `PalcContinuationPolicy.newton_rtol` | `float` | `1\times10^{-10}` | $1$ | Finite and in $(0,1)$ | Newton corrector relative tolerance | FEM CPU FP64; no GPU or FDM implementation | `study.driven_response.continuation.newton_rtol` |
| `PalcContinuationPolicy.max_newton_iterations` | `int` | `20` | $1$ | Integer in `[1,200]` | Maximum Newton corrector iterations per step | FEM CPU FP64; no GPU or FDM implementation | `study.driven_response.continuation.max_newton_iterations` |

(python-api-studies-nonlinear-orbits-problem-ir)=
## ProblemIR

`study.stages.add_*` lowers each stage to one `StudyIR` variant. Stage IDs and ordering live in the
study pipeline; each study payload records its physical inputs. For example, the following is the
serialized `study` fragment for the conservative code example above, with its requested method and
regime retained:

```json
{
  "kind": "nonlinear_dispersion",
  "dynamics": {"kind": "llg", "gyromagnetic_ratio": 221100.0, "integrator": "auto", "fixed_timestep": null},
  "method": "hbm_s2",
  "regime": "conservative_nnm",
  "seed_angle_rad": 1.1344640137963142,
  "frequency_seed_rad_s": 3000000000.0,
  "harmonics": 3,
  "output_phase_count": 24,
  "llg_residual_rtol": 1e-8,
  "sampling": {"outputs": []}
}
```

For the driven stage, the serializer sets `regime` to `driven_frc` and stores both RF vectors,
phase, endpoints, and continuation policy under `driven_response`. It does not add the conservative seed angle
or action target. Floquet IR stores the source stage ID, selected arc points, modulation vectors,
truncation, and requested exponent count.

(python-api-studies-nonlinear-orbits-round-trip-and-failure-semantics)=
## Round-trip and failure behavior

Script loading, `SceneDocument` export, and script rendering preserve the study kind, stage ID,
parameters, and orbit reference. Requested intent remains in the study payload; resolved execution
records the selected FEM CPU FP64 plan separately. Validation errors identify invalid values, and
unsupported combinations fail during planning. The solver never moves a request to another backend.

An orbit that fails its full-vector LLG certificate does not produce a completed stage. Floquet
analysis also stops if its source stage is missing, is not a periodic orbit, or lacks the requested
continuation point.

(python-api-studies-nonlinear-orbits-discrete-realization)=
## FEM CPU realization

The native solver uses a P1 magnetization field in FP64. The conservative HBM solver reconstructs
magnetization on the unit sphere, enforces an action constraint, and independently checks the full
LLG residual. The driven-response solver uses the same spherical chart with RF drive and pseudo-arclength
continuation; its external drive fixes the orbit phase. Floquet analysis assembles a truncated
Fourier–Hill problem around stored orbit samples and reports backward-error certificates.

The supported full-geometry conservative stage is $k=0$ without periodic-node constraints. The separate
travelling-wave method works on a cross-section FEM mesh. For Floquet stability, nonzero-$q$ sectors
use the source-specific rules in the support section; they do not imply general Bloch support for
other operators.

(python-api-studies-nonlinear-orbits-implementation-mapping)=
## Implementation mapping

| Claim | Repository path + symbol | Evidence |
| --- | --- | --- |
| Public stage arguments and validation | `packages/fullmag-py/src/fullmag/world.py` + `StudyStagesBuilder.add_nonlinear_dispersion`, `add_nonlinear_frequency_response`, `add_floquet_stability` | Python stage contract tests |
| Typed models and IR serialization | `packages/fullmag-py/src/fullmag/model/study.py` + `class NonlinearDispersion`, `NonlinearFrequencyResponse`, `FloquetStability`, `PalcContinuationPolicy` | Python lowering and round-trip tests |
| FEM CPU-only lane and rejection rules | `crates/fullmag-plan/src/lib.rs` + `plan` | Planner contract checks |
| Orbit artifact publication | `crates/fullmag-runner/src/nonlinear_orbit.rs` + `publish_orbit` | Native orbit output tests |
| Floquet manifest writer | `crates/fullmag-runner/src/autosave_zarr.rs` + `write_json_atomic` | Atomic JSON artifact tests |
| Equations and operator realization | `backends/fem/cpu/frequency_domain/nonlinear/conservative_orbit.cpp` + `solve_conservative_orbit`; `driven_orbit.cpp` + `correct_driven_orbit_palc`; `floquet_hill.cpp` + `solve_floquet_hill` | Native numerical tests |

(python-api-studies-nonlinear-orbits-validation)=
## Validation and outputs

The Python tests cover input validation, lowering, and script round trips in
`packages/fullmag-py/tests/test_nonlinear_dispersion_stage.py` and
`packages/fullmag-py/tests/test_floquet_dispersive_stages.py`. Native tests cover orbit, RF response,
and Floquet operators under `backends/fem/tests/frequency_domain/`. These tests establish contracts;
they do not qualify every mesh, material, or device configuration.

The orbit writes phase samples of magnetization and descriptors beneath `Result.output_dir` in the
`nonlinear_orbit` target. Floquet output is stored under `floquet_stability/manifest.json` and
`spectra.jsonl`. These are files in the result directory, not extra `Result` attributes; see
{doc}`../runtime/results` and {doc}`../outputs/modes-and-spectra`.

(python-api-studies-nonlinear-orbits-limitations)=
## Limitations

The native nonlinear orbit and Floquet solvers are FEM CPU FP64 only. Their supported material,
mesh, and boundary combinations are checked by the planner. The built-in public nonlinear reference
helpers under `fullmag.analysis.nonlinear_eigenmodes` and
`fullmag.analysis.nonlinear_spin_wave_film` are CPU-oriented small-problem tools; they are not native
study stages and are not re-exported by `fullmag.analysis`.

## Control Room support

Stage creation is currently Python-only. Use the `Result.output_dir` artifacts to inspect orbit and
Floquet data; they are not exposed as direct attributes on the `Result` object.

(python-api-studies-nonlinear-orbits-scientific-bibliography)=
## Scientific bibliography

- F. J. Muñoz-Almaraz et al., “Continuation of periodic orbits in conservative and Hamiltonian systems,” *Physica D* **181**, 1–38 (2003), [doi:10.1016/S0167-2789(03)00097-6](https://doi.org/10.1016/S0167-2789(03)00097-6).
- K. Deconinck and J. N. Kutz, “Computing spectra of linear operators using the Floquet–Fourier–Hill method,” *Journal of Computational Physics* **219**, 296–321 (2006), [doi:10.1016/j.jcp.2006.03.020](https://doi.org/10.1016/j.jcp.2006.03.020).
- K. I. Dickson et al., “Condition estimates for pseudo-arclength continuation,” [arXiv:math/0603716](https://arxiv.org/abs/math/0603716).

(python-api-studies-nonlinear-orbits-source-code-index)=
## Source-code index

| Equation or claim | Path + symbol | Responsibility | Evidence |
| --- | --- | --- | --- |
| Conservative LLG and action | `backends/fem/cpu/frequency_domain/nonlinear/conservative_orbit.cpp` + `solve_conservative_orbit` | HBM orbit correction and full-LLG certification | Native tests |
| Driven LLG response | `backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.cpp` + `correct_driven_orbit_palc` | Driven harmonic balance and branch continuation | Native tests |
| Floquet equation | `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.hpp` + `solve_floquet_hill` | Fourier–Hill stability spectrum | Native tests |
| Waveguide field | `backends/fem/cpu/frequency_domain/nonlinear/waveguide_orbit_field.cpp` + `WaveguideOrbitField::evaluate_batch` | Cross-section travelling-wave field | Source and operator tests |
| Public stages | `packages/fullmag-py/src/fullmag/world.py` + `StudyStagesBuilder.add_nonlinear_dispersion` | Stage parameters and validation | Python lowering tests |
| Floquet authoring | `packages/fullmag-py/src/fullmag/world.py` + `StudyStagesBuilder.add_floquet_stability` | Validates the referenced earlier orbit and q sectors | Python stage tests |
| Orbit output files | `crates/fullmag-runner/src/nonlinear_orbit.rs` + `publish_orbit` | Writes phase-resolved magnetization samples | Native output tests |
| Floquet manifest | `crates/fullmag-runner/src/autosave_zarr.rs` + `write_json_atomic` | Publishes manifest metadata atomically | Output tests |
