---
title: Nonlinear periodic-orbit studies
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: packages/fullmag-py/src/fullmag/world.py, packages/fullmag-py/src/fullmag/model/study.py, crates/fullmag-plan/src/lib.rs, docs/physics/0853-fem-gpu-nonlinear-orbits-and-floquet.md
---

(public-docs-python-api-studies-nonlinear-orbits)=
# Nonlinear periodic-orbit studies

Choose an orbit stage according to what fixes the motion.

| Physical problem | Python stage | What the solver finds |
| --- | --- | --- |
| Free precession at fixed spin action (2A) | `study.stages.add_nonlinear_dispersion` | Periodic magnetization and frequency |
| Forced response to a rotating or oscillating RF field (2B) | `study.stages.add_nonlinear_frequency_response` | Phase-locked orbits along a frequency-response curve |
| Self-sustained oscillation with a DC spin torque (2C) | `study.stages.add_nonlinear_auto_oscillator` | Periodic magnetization and frequency at one signed current density or along a current branch |

Each stage solves the full nonlinear equation of motion. Add
`study.stages.add_floquet_stability` to test how small perturbations evolve
around an accepted orbit. For small-signal problems near equilibrium see
{doc}`eigenmodes` and {doc}`frequency-response`.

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

The phase $\tau=\omega t$ runs through $2\pi$ over one period. With zero damping, the effective field drives precession. The unit-length and periodicity conditions constrain the magnetization throughout the orbit.

The amplitude is fixed by the spin action. If `action_target_j_s` is omitted, the stage takes the
action of the projected seed orbit.

```{math}
:label: eq-nonlinear-orbit-action
\mathcal I[\mathbf Q]=\frac{1}{4\pi}\sum_j s_j
\int_0^{2\pi}(Q_{j1}Q'_{j2}-Q_{j2}Q'_{j1})\,d\tau,
\qquad
\delta\bigl(\overline{\mathcal E}-\omega\mathcal I\bigr)=0.
```

The chart coordinates $Q_{j1}$ and $Q_{j2}$ describe the orbit at node $j$. A prime denotes differentiation with respect to $\tau$. The spin weight $s_j$ converts the enclosed chart area to action. The variation of period-averaged energy minus $\omega$ times the action gives the stationary-orbit condition.

The solver represents the orbit with a finite Fourier series and reconstructs unit magnetization in a spherical coordinate chart. It checks the full LLG residual on an independent phase grid because a small projected residual can conceal errors outside the retained harmonics.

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

The static field depends on the evolving magnetization. The cosine and sine amplitudes specify the applied RF field and $\phi$ fixes its phase. The period is $1/f$, so the solution repeats after each drive cycle.

`add_nonlinear_frequency_response` follows the branch between `frequency_start_hz` and
`frequency_stop_hz` with pseudo-arclength continuation. The endpoints may be given in either order;
this lets the continuation follow a branch through a fold.

### Self-sustained oscillation with a DC spin torque

A constant current can balance Gilbert damping. With a time-independent
applied field, the solver finds the angular frequency together with the
periodic magnetization. A phase condition fixes the time origin. The seed
angle and frequency initialize the iteration.

```{math}
:label: eq-nonlinear-dc-llgs
\omega\,\partial_\tau\mathbf m =
-\frac{\gamma_0}{1+\alpha^2}\left[
\mathbf m\times\mathbf H_{\mathrm{eff}}[\mathbf m]
+\alpha\,\mathbf m\times(\mathbf m\times\mathbf H_{\mathrm{eff}}[\mathbf m])
\right]
+\boldsymbol\tau_J(\mathbf m,J_{\mathrm{dc}}),
\qquad \mathbf m(\tau+2\pi)=\mathbf m(\tau),\quad |\mathbf m|=1.
```

The additional rate $\boldsymbol\tau_J$ represents the current-induced spin torque after Gilbert conversion. The angular frequency $\omega$ is unknown. A phase condition removes the freedom to shift the time origin.

The spin torque $\boldsymbol\tau_J$ already includes the Gilbert conversion.
The solver checks all three components of the
Landau–Lifshitz–Gilbert–Slonczewski (LLGS) equation on a separate phase grid.
The torque must be tangent to the unit sphere, the period must be fundamental,
and the positive power supplied by the current must balance the Gilbert loss.

### Floquet stability

A Floquet stage reads an accepted orbit at each selected point. It linearizes
the dynamics along the orbit, including the magnetization dependence of any
spin torque at the point's fixed current.

```{math}
:label: eq-nonlinear-floquet
\dot{\boldsymbol\eta}=A(t)\boldsymbol\eta,
\qquad
\boldsymbol\eta(t)=e^{\mu t}\sum_{h=-K_F}^{K_F}
\widehat{\boldsymbol\eta}_h e^{\mathrm i h\omega_p t},
\qquad
\rho=e^{\mu T},\quad T=2\pi/\omega_p.
```

The perturbation $\boldsymbol\eta$ evolves under the linearized, time-periodic operator $A(t)$. The truncated Fourier expansion describes its periodic part. The exponent $\mu$ gives growth and phase change per unit time, and the multiplier $\rho$ gives the change over one orbit period $T$.

A resolved multiplier with $|\rho|>1$ indicates a linearly growing perturbation. `modulation_q_grid` selects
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
| $J_{\mathrm{dc}}$ | Signed DC current density | $\mathrm{A\,m^{-2}}$ |
| $\boldsymbol\tau_J$ | Contribution of the spin torque to the magnetization rate after Gilbert conversion | $\mathrm{s^{-1}}$ |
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
| FEM | GPU | Implemented | Strict, single-GPU FP64. Finite HBM orbits, driven periodic cells and Floquet analysis of accepted points. |
| FDM | CPU | Unsupported | No native FDM periodic-orbit solver is registered. |
| FDM | GPU | Unsupported | No native FDM periodic-orbit solver is registered. |

The planner also checks the physical model before execution:

- **Conservative orbits** require zero Gilbert damping, no current or torque drive, and static conservative fields. The
  full-geometry carrier must not contain periodic node constraints. Use `waveguide=...` for the
  CPU travelling-wave cross-section formulation.
- **Driven responses** require finite, nonnegative damping with at least one positive value. The RF vectors must
  each have three finite components, and at least one of the cosine or quadrature vectors must be
  nonzero. Current-driven, torque-driven, and other time-dependent field drives are not supported.
- **DC oscillators** require a finite, nonperiodic sample with lumped mass and
  positive damping at every active magnetic node. Register exactly one
  {doc}`Slonczewski CPP torque <../interactions/spin-transfer-torque>` (v2, thin layer)
  or one {doc}`prescribed spin-orbit torque <../interactions/spin-orbit-torque>`
  (v1, signed scalar drive). For CPP the current vector must equal the first
  signed current density times the normalized stack normal. For SOT the
  signed scalar must equal that same first current density. The model
  excludes RF and time-dependent drives, transport, thermal noise, Oersted
  fields and magnetoelastic coupling.
- **Floquet stability** accepts all three orbit stages. A finite conservative
  orbit or DC oscillator accepts exactly one zero modulation vector. A
  travelling wave requires a nonzero carrier and axial modulation. For an
  RF-driven orbit, nonzero modulation requires a compatible periodic mesh.
- All four stages use FEM P1 in double precision. For these stages the
  `auto` device selects the CPU. The planner rejects unsupported stage and
  device combinations.

### Running on one GPU

Choose `study.engine("fem")`, `study.mode("strict")` and
`study.device("gpu", precision="double")` before adding the orbit and
stability stages. The method is `hbm_s2`. Start with a complete script
that matches the type of drive.

| Model | GPU example | Scope |
| --- | --- | --- |
| Free precession | [Larmor orbit and all 28 multipliers](https://github.com/MateuszZelent/fullmag/blob/3797046b465f490a5e6ccfcfce18373c0d13b3f3/examples/validation/fem_floquet_larmor_full_gpu.py) | Finite sample, exchange, static field and optional local anisotropy. Disable damping and demagnetization. |
| RF drive | [Finite branch](https://github.com/MateuszZelent/fullmag/blob/3797046b465f490a5e6ccfcfce18373c0d13b3f3/examples/fem_floquet_frc_stability_gpu.py) or [periodic cell with a P2 potential](https://github.com/MateuszZelent/fullmag/blob/3797046b465f490a5e6ccfcfce18373c0d13b3f3/examples/validation/fem_forced_2b_bloch_demag_gpu.py) | Specify the cosine and sine fields. The pump fixes the phase. Only the perturbation carries the signed Bloch vector. |
| DC drive | [CPP turning point](https://github.com/MateuszZelent/fullmag/blob/3797046b465f490a5e6ccfcfce18373c0d13b3f3/examples/validation/fem_autonomous_2c_cpp_fold_gpu.py), [CPP with demagnetization](https://github.com/MateuszZelent/fullmag/blob/3797046b465f490a5e6ccfcfce18373c0d13b3f3/examples/validation/fem_autonomous_2c_cpp_demag_gpu.py) or [SOT](https://github.com/MateuszZelent/fullmag/blob/3797046b465f490a5e6ccfcfce18373c0d13b3f3/examples/validation/fem_autonomous_2c_sot_gpu.py) | Finite sample, lumped mass, one torque and zero modulation. Follow the signed current in branch order. |

Check the resolved device, precision, executor and source point in the
result. The GPU solver batches the field evaluations and tangent actions.
Host code prepares the FEM operators, controls continuation and checks the
selected eigenspaces. The dense cuSOLVER eigensolve uses both host and
device workspaces. An explicit GPU request cannot fall back to a CPU solve.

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

This rotating-field example follows a frequency-response curve through two
folds. The Floquet stage reads three accepted points in the order they were
computed. Their indices are zero-based. The solver saves 24 phases per
orbit, enough for five Hill harmonics.

```python
# %% Define the magnetic cube and relax the initial magnetization.
import math
import fullmag as fm

study = fm.study("fem_driven_frc_exact_rotating_macrospin")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(20e-9, 20e-9, 20e-9), padding=(0.0, 0.0, 0.0))
study.universe.mesh(maximum_element_size=20e-9)

magnet = study.geometry(
    fm.Box(size=(8e-9, 8e-9, 8e-9), name="macrospin_cube"), name="macrospin_cube"
)
magnet.Ms = 800e3
magnet.Aex = 13e-12
magnet.Ku1 = 0.5 * (4.0e-7 * math.pi) * magnet.Ms * 4.0e4
magnet.anisU = (0.0, 0.0, 1.0)
magnet.alpha = 0.018
magnet.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
magnet.mesh(maximum_element_size=8e-9, order=1)
study.disable_demag()
study.exchange()
study.b_ext(0.0, 0.0, 4.0e-7 * math.pi * 6.0e4)
study.build_domain_mesh()
study.stages.add_relax(
    stage_id="static_seed", algorithm="projected_gradient_bb", max_steps=1000, tolT=1e-8
)

# %% Follow the frequency-response curve with pseudo-arclength continuation.
omega_ref = fm.LLG().gamma * 1.0e5  # Reference field in A/m.
study.stages.add_nonlinear_frequency_response(
    stage_id="frc_foldover",
    frequency_start_hz=1.05 * omega_ref / (2.0 * math.pi),
    frequency_stop_hz=0.90 * omega_ref / (2.0 * math.pi),
    excitation_field_a_per_m=(900.0, 0.0, 0.0),
    excitation_quadrature_field_a_per_m=(0.0, 900.0, 0.0),
    continuation=fm.PalcContinuationPolicy(
        initial_arc_step=0.003, max_arc_step=0.003, max_steps=650
    ),
    harmonics=1,
    phase_samples=9,
    validation_samples=19,
    output_phase_count=24,
)

# %% Test the outer branches and the segment between the folds.
study.stages.add_floquet_stability(
    stage_id="frc_stability",
    orbit_stage_id="frc_foldover",
    arc_step_selector=[32, 320, 460],
    modulation_q_grid=[(0.0, 0.0, 0.0)],
    hill_harmonics=5,
    num_exponents=6,
)
```

For the [FEM CPU reference case](https://github.com/MateuszZelent/fullmag/blob/695383ba8ed6d9fa14241ac883ab62de183eb9c0/examples/fem_floquet_frc_stability.py)
the largest multiplier magnitude exceeds one at point 320. See
{doc}`the stability calculation </numerical-methods/eigensolvers/floquet-stability>`
for the values at all three points.

### DC oscillator and its stability

This spin Hall oscillator has an easy plane and a static perpendicular
field. The uniform solution at a cone angle of 40 degrees sets
the test current. The initial guess is deliberately offset so the solver
has to correct both the shape and the frequency. Use the same signed
current density in the torque and the orbit stage.

```python
# %% Set up a thin film with easy-plane anisotropy.
import math

import fullmag as fm

MU0 = 4.0e-7 * math.pi
HBAR = 1.054571817e-34
CHARGE = 1.602176634e-19
GAMMA = 2.211e5
MS = 8.0e5
THICKNESS = 2.0e-9
ALPHA = 0.018
H_BIAS = 6.0e4
H_K = -4.0e4

study = fm.study("fem_autonomous_2c_sot")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)
study.universe(
    mode="manual",
    size=(20e-9, 20e-9, 10e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=20e-9)
film = study.geometry(
    fm.Box(8e-9, 8e-9, THICKNESS), name="free layer", object_id="free"
)
film.mesh(maximum_element_size=8e-9, order=1)
film.Ms = MS
film.Aex = 1.3e-11
film.Ku1 = MU0 * MS * H_K / 2.0
film.anisU = (0.0, 0.0, 1.0)
film.alpha = ALPHA
film.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
study.solver(gamma=GAMMA)
study.disable_demag()
study.exchange()
study.b_ext(0.0, 0.0, MU0 * H_BIAS)

# %% Choose the signed current for a 40 degree cone in the uniform model.
xi_dl, xi_fl = 0.18, 0.07
h_z = H_BIAS + H_K * math.cos(math.radians(40.0))
j0 = (-2.0 * ALPHA * CHARGE * MU0 * MS * THICKNESS * h_z
      / (HBAR * (xi_dl - ALPHA * xi_fl)))
study.spin_torque(
    fm.PrescribedSpinOrbitTorque(
        name="spin_hall",
        target=fm.RegionRef("free"),
        drive=fm.SignedScalarDrive(current_density_Apm2=j0, sigma=(0.0, 0.0, 1.0)),
        xi_dl=xi_dl,
        xi_fl=xi_fl,
        free_layer_thickness_m=THICKNESS,
    )
)
study.build_domain_mesh()

# %% Start the full LLGS solve from a 43 degree cone.
study.stages.add_nonlinear_auto_oscillator(
    stage_id="sot_anchor",
    current_density_a_per_m2=j0,
    seed_angle_rad=math.radians(43.0),
    frequency_seed_rad_s=0.97 * GAMMA * h_z,
    harmonics=1,
    phase_samples=9,
    validation_samples=19,
    output_phase_count=32,
    llg_residual_rtol=1.0e-8,
    power_balance_rtol=1.0e-10,
)

# %% Perturb the accepted LLGS orbit at the current of each point.
study.stages.add_floquet_stability(
    stage_id="dc_stability",
    orbit_stage_id="sot_anchor",
    arc_step_selector="all",
    hill_harmonics=3,
    num_exponents=8,
)
```

For this example the current density is about $-1.80624\times10^{10}\,\mathrm{A\,m^{-2}}$. In the [FEM CPU reference run](https://github.com/MateuszZelent/fullmag/blob/695383ba8ed6d9fa14241ac883ab62de183eb9c0/examples/validation/fem_autonomous_2c_sot.py) the frequency
converged to about $1.04037\,\mathrm{GHz}$. The phase multiplier was near
one. The largest of the other seven returned multipliers had magnitude
about 0.93875.

**Continuing in current.** With only the first seed, the stage solves one
orbit at fixed current. For a branch, supply all three `second_*` parameters
and `continuation` together. A completed branch contains the two fixed-current orbits
and exactly `continuation.max_steps` accepted pseudo-arclength corrections. Current can turn along the branch, so use the saved index order when
selecting points. The
[CPP example](https://github.com/MateuszZelent/fullmag/blob/4d5fa4d8ae6adf735edb1e669946637df69415d6/examples/validation/fem_autonomous_2c_cpp_fold.py)
uses 16 corrections and produces 18 points.

### Stage parameters

Fullmag assigns `stage_id` when you omit it. Units are SI.

#### Conservative and RF-driven orbits

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `add_nonlinear_dispersion.stage_id` | `str \| None` | `None` | $1$ | Non-empty when supplied; otherwise Fullmag assigns a stage ID | Optional identifier for the conservative orbit stage | FEM CPU and supported GPU cases in FP64 | `pipeline.stages[*].stage_id` |
| `add_nonlinear_frequency_response.stage_id` | `str \| None` | `None` | $1$ | Non-empty when supplied; otherwise Fullmag assigns a stage ID | Optional identifier for the driven-response stage | FEM CPU and supported GPU cases in FP64 | `pipeline.stages[*].stage_id` |
| `add_nonlinear_dispersion.seed_angle_rad` | `float` | required | $\mathrm{rad}$ | Finite and $0<\theta<\pi$ | Initial cone angle around the reference magnetization | FEM CPU and supported GPU cases in FP64 | `study.seed_angle_rad` |
| `add_nonlinear_dispersion.frequency_seed_rad_s` | `float` | required | $\mathrm{rad\,s^{-1}}$ | Finite and positive | Initial angular-frequency guess for the conservative orbit | FEM CPU and supported GPU cases in FP64 | `study.frequency_seed_rad_s` |
| `add_nonlinear_dispersion.action_target_j_s` | `float \| None` | `None` | $\mathrm{J\,s}$ | Finite and positive; use the per-length target in `waveguide` instead | Optional total spin-action target for the orbit | FEM CPU and supported GPU cases in FP64 | `study.action_target_j_s` |
| `add_nonlinear_dispersion.harmonics` | `int` | `8` | $1$ | Integer $\ge1$ | Fourier harmonics retained for the orbit | FEM CPU and supported GPU cases in FP64 | `study.harmonics` |
| `add_nonlinear_dispersion.phase_samples` | `int \| None` | `None` | $1$ | If set, integer $\ge4K+1$ | Phase samples used to project the orbit | FEM CPU and supported GPU cases in FP64 | `study.phase_samples` |
| `add_nonlinear_dispersion.validation_samples` | `int \| None` | `None` | $1$ | If set, at least twice the projection count plus one | Independent phase samples used for residual validation | FEM CPU and supported GPU cases in FP64 | `study.validation_samples` |
| `add_nonlinear_dispersion.output_phase_count` | `int` | `64` | $1$ | Integer $\ge2K+1$ | Number of phase samples written to the result | FEM CPU and supported GPU cases in FP64 | `study.output_phase_count` |
| `add_nonlinear_dispersion.llg_residual_rtol` | `float` | `1\times10^{-8}` | $1$ | Finite and $0<r<1$ | Relative tolerance for the full LLG residual | FEM CPU and supported GPU cases in FP64 | `study.llg_residual_rtol` |
| `add_nonlinear_dispersion.waveguide` | `WaveguideOrbit \| Mapping \| None` | `None` | $1$ | Strict v1 cross-section, frame, wave vector, and reference magnetization schema | Optional cross-section model for a travelling-wave orbit | FEM CPU FP64; no GPU or FDM implementation | `study.waveguide` |
| `add_nonlinear_frequency_response.method` | `Literal["hbm_s2"]` | `"hbm_s2"` | $1$ | Any other method raises `ValueError` | Harmonic-balance method used for the driven branch | FEM CPU and supported GPU cases in FP64 | `study.method` |
| `add_nonlinear_frequency_response.frequency_start_hz` | `float` | required | $\mathrm{Hz}$ | Finite and positive; endpoints must differ after conversion to angular frequency | First frequency endpoint for continuation | FEM CPU and supported GPU cases in FP64 | `study.driven_response.frequency_start_hz` |
| `add_nonlinear_frequency_response.frequency_stop_hz` | `float` | required | $\mathrm{Hz}$ | Finite and positive; endpoints may descend | Last frequency endpoint for continuation | FEM CPU and supported GPU cases in FP64 | `study.driven_response.frequency_stop_hz` |
| `add_nonlinear_frequency_response.excitation_field_a_per_m` | `tuple[float, float, float]` | required | $\mathrm{A\,m^{-1}}$ | Three finite values | Cosine RF-field amplitude | FEM CPU and supported GPU cases in FP64 | `study.driven_response.excitation_field_a_per_m` |
| `add_nonlinear_frequency_response.excitation_quadrature_field_a_per_m` | `tuple[float, float, float] \| None` | `None` (normalized to zero) | $\mathrm{A\,m^{-1}}$ | If set, three finite values; cosine and sine fields cannot both be zero | Sine-quadrature RF-field amplitude | FEM CPU and supported GPU cases in FP64 | `study.driven_response.excitation_quadrature_field_a_per_m` |
| `add_nonlinear_frequency_response.excitation_phase_rad` | `float` | `0` | $\mathrm{rad}$ | Finite | Shared phase offset of the RF field | FEM CPU and supported GPU cases in FP64 | `study.driven_response.excitation_phase_rad` |
| `add_nonlinear_frequency_response.continuation` | `PalcContinuationPolicy \| Mapping \| None` | `None` (default policy) | $1$ | Allowed fields only; see next table | Pseudo-arclength continuation controls | FEM CPU and supported GPU cases in FP64 | `study.driven_response.continuation` |
| `add_nonlinear_frequency_response.harmonics` | `int` | `5` | $1$ | Integer $\ge1$ | Fourier harmonics retained for the driven response | FEM CPU and supported GPU cases in FP64 | `study.harmonics` |
| `add_nonlinear_frequency_response.phase_samples` | `int \| None` | `None` | $1$ | If set, integer $\ge4K+1$ | Phase samples used to project the driven response | FEM CPU and supported GPU cases in FP64 | `study.phase_samples` |
| `add_nonlinear_frequency_response.validation_samples` | `int \| None` | `None` | $1$ | If set, at least twice the projection count plus one | Independent phase samples for residual validation | FEM CPU and supported GPU cases in FP64 | `study.validation_samples` |
| `add_nonlinear_frequency_response.output_phase_count` | `int` | `64` | $1$ | Integer $\ge2K+1$ | Number of phase samples written to the result | FEM CPU and supported GPU cases in FP64 | `study.output_phase_count` |
| `add_nonlinear_frequency_response.llg_residual_rtol` | `float` | `1\times10^{-8}` | $1$ | Finite and $0<r<1$ | Relative tolerance for the full LLG residual | FEM CPU and supported GPU cases in FP64 | `study.llg_residual_rtol` |

#### Autonomous current-driven orbit

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `add_nonlinear_auto_oscillator.stage_id` | `str \| None` | `None` | $1$ | Non-empty when supplied | Identifier for the DC orbit stage | FEM CPU and supported GPU cases in FP64 | `pipeline.stages[*].stage_id` |
| `add_nonlinear_auto_oscillator.current_density_a_per_m2` | `float` | required | $\mathrm{A\,m^{-2}}$ | Finite, nonzero and consistent with the DC torque | Signed current density of the first orbit | FEM CPU and supported GPU cases in FP64 | `study.auto_oscillator.current_density_a_per_m2` |
| `add_nonlinear_auto_oscillator.seed_angle_rad` | `float` | required | $\mathrm{rad}$ | Finite and strictly between zero and $\pi$ | Initial cone angle of the first orbit | FEM CPU and supported GPU cases in FP64 | `study.seed_angle_rad` |
| `add_nonlinear_auto_oscillator.frequency_seed_rad_s` | `float` | required | $\mathrm{rad\,s^{-1}}$ | Finite and positive | First angular-frequency guess | FEM CPU and supported GPU cases in FP64 | `study.frequency_seed_rad_s` |
| `add_nonlinear_auto_oscillator.second_current_density_a_per_m2` | `float \| None` | `None` | $\mathrm{A\,m^{-2}}$ | Finite, nonzero and distinct from the first value with the same sign | Current density at the second anchor | FEM CPU and supported GPU cases in FP64 | `study.auto_oscillator.second_current_density_a_per_m2` |
| `add_nonlinear_auto_oscillator.second_seed_angle_rad` | `float \| None` | `None` | $\mathrm{rad}$ | Finite and strictly between zero and $\pi$ | Initial cone angle for the second anchor | FEM CPU and supported GPU cases in FP64 | `study.auto_oscillator.second_seed_angle_rad` |
| `add_nonlinear_auto_oscillator.second_frequency_seed_rad_s` | `float \| None` | `None` | $\mathrm{rad\,s^{-1}}$ | Finite and positive | Second angular-frequency guess | FEM CPU and supported GPU cases in FP64 | `study.auto_oscillator.second_frequency_seed_rad_s` |
| `add_nonlinear_auto_oscillator.continuation` | `PalcContinuationPolicy \| Mapping \| None` | `None` | $1$ | Supply with all three second-anchor inputs or omit all four | Policy for continuation after the two anchors | FEM CPU and supported GPU cases in FP64 | `study.auto_oscillator.continuation` |
| `add_nonlinear_auto_oscillator.harmonics` | `int` | `8` | $1$ | Positive integer within the grid limits | Orbit Fourier order $K$ | FEM CPU and supported GPU cases in FP64 | `study.harmonics` |
| `add_nonlinear_auto_oscillator.phase_samples` | `int \| None` | `None` | $1$ | Integer at least $4K+1$ when supplied | Projection grid size | FEM CPU and supported GPU cases in FP64 | `study.phase_samples` |
| `add_nonlinear_auto_oscillator.validation_samples` | `int \| None` | `None` | $1$ | Integer at least twice the projection count plus one | Independent grid size for the LLGS and power checks | FEM CPU and supported GPU cases in FP64 | `study.validation_samples` |
| `add_nonlinear_auto_oscillator.output_phase_count` | `int` | `64` | $1$ | Integer at least $2K+1$ | Number of saved magnetization samples per period | FEM CPU and supported GPU cases in FP64 | `study.output_phase_count` |
| `add_nonlinear_auto_oscillator.llg_residual_rtol` | `float` | `1e-8` | $1$ | Finite and strictly between zero and one | Relative tolerance on the full LLGS residual | FEM CPU and supported GPU cases in FP64 | `study.llg_residual_rtol` |
| `add_nonlinear_auto_oscillator.power_balance_rtol` | `float` | `1e-6` | $1$ | Finite and strictly between zero and one | Relative tolerance on the period-averaged power imbalance | FEM CPU and supported GPU cases in FP64 | `study.auto_oscillator.power_balance_rtol` |

#### Floquet stability

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `add_floquet_stability.stage_id` | `str \| None` | `None` | $1$ | Non-empty when supplied; otherwise Fullmag assigns a stage ID | Optional identifier for the Floquet stage | FEM CPU and supported GPU cases in FP64 | `pipeline.stages[*].stage_id` |
| `add_floquet_stability.orbit_stage_id` | `str` | required | $1$ | ID of an earlier conservative, RF-driven or autonomous current-driven orbit | Source of the accepted orbit samples | FEM CPU and supported GPU cases in FP64 | `study.orbit_stage_id` |
| `add_floquet_stability.arc_step_selector` | `"last" \| "all" \| Sequence[int]` | `"last"` | $1$ | Use a named selection or a non-empty, strictly increasing list of valid zero-based u64 indices | Accepted points to analyze in branch order | FEM CPU and supported GPU cases in FP64 | `study.arc_step_selector` |
| `add_floquet_stability.modulation_q_grid` | `Sequence[Sequence[float]]` | `((0.0, 0.0, 0.0),)` | $\mathrm{rad\,m^{-1}}$ | Distinct finite three-vectors, at least one. For a DC oscillator use only the zero vector | Spatial Bloch sectors | FEM CPU and supported GPU cases in FP64 | `study.modulation_q_grid` |
| `add_floquet_stability.hill_harmonics` | `int \| None` | `None` | $1$ | Resolved order in $[1,31]$ covering the source harmonics and supported by its saved phases | Fourier order of the perturbation | FEM CPU and supported GPU cases in FP64 | `study.hill_harmonics` |
| `add_floquet_stability.num_exponents` | `int` | `12` | $1$ | Integer in $[1,256]$, at most the active tangent dimension for the solve | Number of leading exponents to return | FEM CPU and supported GPU cases in FP64 | `study.num_exponents` |
| `add_floquet_stability.goldstone_multiplier_tol` | `float` | `1e-6` | $1$ | Finite and $0<r\le10^{-2}$ | Tolerance for the autonomous phase multiplier at zero modulation | FEM CPU and supported GPU cases in FP64 | `study.goldstone_multiplier_tol` |

**Choosing the phase grids.** All sampling counts must fit in unsigned 32-bit
integers. With `phase_samples=None` the projection count is the larger of
`8 * harmonics + 1` and 64. The minimum validation count is twice the
resolved projection count plus one, even when both inputs are omitted.

The saved grid has a separate role. For Floquet analysis, set
`output_phase_count` between `2 * hill_harmonics + 1` and 128, inclusive.
The Hill order must cover the source orbit harmonics. When omitted, it is
`min(max(5, harmonics), (output_phase_count - 1) // 2)`. The native
{doc}`Hill solver </numerical-methods/eigensolvers/floquet-stability>` also
checks matrix size and field evaluation limits.

All lengths and coordinates in `waveguide` are in metres; its carrier vector is in rad/m and its
optional action target is in J s/m. The waveguide schema rejects unknown keys, invalid node indices,
non-unit reference magnetization on magnetic nodes, and nonzero reference magnetization on air nodes.

#### Continuation policy

`PalcContinuationPolicy` controls both branch correctors. The table shows
the RF path. For a DC branch the same six field names are stored under
`study.auto_oscillator.continuation`. With DC drive `max_steps` counts
accepted corrections beyond the two anchors.

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `PalcContinuationPolicy.initial_arc_step` | `float` | `0.01` | $1$ | $0<\text{min}\le\text{initial}\le\text{max}\le2$ | First pseudo-arclength step along the response branch | FEM CPU and supported GPU cases in FP64 | `study.driven_response.continuation.initial_arc_step` |
| `PalcContinuationPolicy.min_arc_step` | `float` | `1\times10^{-5}` | $1$ | Same ordering constraint | Smallest allowed pseudo-arclength step | FEM CPU and supported GPU cases in FP64 | `study.driven_response.continuation.min_arc_step` |
| `PalcContinuationPolicy.max_arc_step` | `float` | `0.05` | $1$ | Same ordering constraint | Largest allowed pseudo-arclength step | FEM CPU and supported GPU cases in FP64 | `study.driven_response.continuation.max_arc_step` |
| `PalcContinuationPolicy.max_steps` | `int` | `160` | $1$ | Integer in `[1,10000]` | Maximum RF steps or required DC corrections | FEM CPU and supported GPU cases in FP64 | `study.driven_response.continuation.max_steps` |
| `PalcContinuationPolicy.newton_rtol` | `float` | `1\times10^{-10}` | $1$ | Finite and in $(0,1)$ | Tolerance for the normalized Newton residual | FEM CPU and supported GPU cases in FP64 | `study.driven_response.continuation.newton_rtol` |
| `PalcContinuationPolicy.max_newton_iterations` | `int` | `20` | $1$ | Integer in `[1,200]` | Maximum Newton corrector iterations per step | FEM CPU and supported GPU cases in FP64 | `study.driven_response.continuation.max_newton_iterations` |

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

For the driven stage, the serializer sets `regime` to `driven_frc` and stores both RF
vectors, phase, endpoints and continuation policy under `driven_response`.
The DC example produces the following `study` payload. The signed current
also appears in `spin_torque_modules[0].drive.current_density_Apm2` for
this SOT source. Reuse the same value in both places to preserve its sign
and magnitude.

```json
{
  "kind": "nonlinear_dispersion",
  "dynamics": {"kind": "llg", "gyromagnetic_ratio": 221100.0, "integrator": "auto", "fixed_timestep": null},
  "method": "hbm_s2",
  "regime": "auto_oscillator",
  "seed_angle_rad": 0.7504915783575618,
  "frequency_seed_rad_s": 6296369856.704085,
  "harmonics": 1,
  "output_phase_count": 32,
  "llg_residual_rtol": 1e-8,
  "auto_oscillator": {
    "current_density_a_per_m2": -18062363622.683605,
    "power_balance_rtol": 1e-10
  },
  "sampling": {"outputs": []},
  "phase_samples": 9,
  "validation_samples": 19
}
```

A single-point request omits the second anchor and continuation fields.
A Floquet request references the earlier stage by ID and records the
resolved Hill order, selected points, modulation vectors and number of
exponents.

(python-api-studies-nonlinear-orbits-round-trip-and-failure-semantics)=
## Round-trip and failure behavior

Script loading, `SceneDocument` export, and script rendering preserve the study kind, stage ID,
parameters, and orbit reference. Requested intent remains in the study payload; resolved execution
records the selected FEM device and FP64 precision separately. Validation errors identify invalid values, and
unsupported combinations fail during planning. The solver never moves a request to another backend.

The builder rejects an incomplete second anchor, a change of current sign
between anchors, and a DC request with nonzero modulation. The planner
checks the target, torque and current. If the full vector residual or the
DC power balance fails, the orbit stage cannot complete. A Floquet stage
can analyze only accepted source points.

(python-api-studies-nonlinear-orbits-discrete-realization)=
## FEM realization

The native solver uses a P1 magnetization field in FP64. The conservative HBM solver reconstructs
magnetization on the unit sphere, enforces an action constraint, and independently checks the full
LLG residual. The driven-response solver uses the same spherical chart with RF drive and pseudo-arclength
continuation. Its external drive fixes the orbit phase. The autonomous
current-driven solver uses a phase condition, evaluates the torque at
the current of each point, and tests the power balance away from the
projection grid. Floquet analysis assembles a truncated Fourier–Hill
problem around the stored orbit samples.

For a GPU correction, `newton_rtol` bounds the largest absolute component
of the normalized, projected residual. The CPU solver also uses a relative
SNES tolerance. Check `llg_residual_rtol` on the independent phase grid
even after Newton convergence.

The supported full-geometry conservative stage is $k=0$ without periodic-node constraints. The separate
travelling-wave method works on a cross-section FEM mesh. For Floquet stability, nonzero-$q$ sectors
use the source-specific rules in the support section; they do not imply general Bloch support for
other operators.

(python-api-studies-nonlinear-orbits-implementation-mapping)=
## Implementation mapping

| Claim | Repository path + symbol | Evidence |
| --- | --- | --- |
| Public stage arguments and validation | `packages/fullmag-py/src/fullmag/world.py` + `StudyStagesBuilder.add_nonlinear_dispersion`, `add_nonlinear_frequency_response`, `add_nonlinear_auto_oscillator`, `add_floquet_stability` | Python stage contract tests |
| Typed models and IR serialization | `packages/fullmag-py/src/fullmag/model/study.py` + `class NonlinearDispersion`, `NonlinearFrequencyResponse`, `NonlinearAutoOscillator`, `FloquetStability`, `PalcContinuationPolicy` | Python lowering and round-trip tests |
| FEM device selection and rejection rules | `crates/fullmag-plan/src/lib.rs` + `plan` | Planner contract checks |
| Orbit artifact publication | `crates/fullmag-runner/src/nonlinear_orbit.rs` + `publish_orbit` | Native orbit output tests |
| DC plan and torque checks | `crates/fullmag-plan/src/spin_torque.rs` + `validate_auto_oscillator_torque_source` | Signed-current and source validation |
| DC stability | `crates/fullmag-plan/src/lib.rs` + `plan_floquet_stability_from_auto_oscillator_source` | Reuse of the accepted finite FEM plan |
| Floquet manifest writer | `crates/fullmag-runner/src/autosave_zarr.rs` + `write_json_atomic` | Atomic JSON artifact tests |
| Equations and operator realization | `backends/fem/cpu/frequency_domain/nonlinear/conservative_orbit.cpp` + `solve_conservative_orbit`; `driven_orbit.cpp` + `correct_driven_orbit_palc`; `floquet_hill.cpp` + `solve_floquet_hill` | Native numerical tests |

(python-api-studies-nonlinear-orbits-validation)=
## Validation and outputs

The public API test in `packages/fullmag-py/tests/test_public_python_api_documentation.py`
loads the Larmor, rotating-field and spin Hall examples and compares the
stage inputs with their standalone scripts. See the input validation and
round-trip tests in
`packages/fullmag-py/tests/test_nonlinear_dispersion_stage.py` and
`packages/fullmag-py/tests/test_floquet_dispersive_stages.py`. Native tests
under `backends/fem/tests/frequency_domain/` cover periodic orbits, power
balance and the Floquet operator. Refine the mesh and the harmonic order
for your own system.

Under `Result.output_dir`, open the source stage directory to inspect its orbit.
The DC stage writes a `nonlinear_auto_oscillator.zarr` group.

| File in the DC group | What to check |
| --- | --- |
| `auto_oscillator_manifest.json` | Completion, accepted point count, execution details and brackets of current extrema |
| `points.jsonl` | One record per accepted point, including signed current, frequency, LLGS residual, power imbalance, field array path and sample hash |
| `resolved_fem_orbit_plan.json` | The FEM plan used for the source orbit |

The solved frequency is available as `frequency_hz` in `points.jsonl`.
For the driven and DC examples, inspect `manifest.json` and `spectra.jsonl`
under `artifacts/floquet_stability`. Match each spectrum to its
`source_point_index`. In a DC calculation, check that the signed current
and the phase-sample hash match that point. See {doc}`../runtime/results`
and {doc}`../outputs/modes-and-spectra` for result access.

(python-api-studies-nonlinear-orbits-limitations)=
## Limitations

Native nonlinear orbit and Floquet stages require FP64 on FEM. The planner checks the material,
mesh and boundary conditions. GPU memory and dense solver workspace can also limit a run.
The built-in public nonlinear reference
helpers under `fullmag.analysis.nonlinear_eigenmodes` and
`fullmag.analysis.nonlinear_spin_wave_film` are CPU-oriented small-problem tools; they are not native
study stages and are not re-exported by `fullmag.analysis`.

## Control Room support

Stage creation is currently Python-only. Use the `Result.output_dir` artifacts to inspect orbit and
Floquet data; they are not exposed as direct attributes on the `Result` object.

(python-api-studies-nonlinear-orbits-scientific-bibliography)=
## Scientific bibliography

- F. J. Muñoz-Almaraz et al., “Continuation of periodic orbits in conservative and Hamiltonian systems,” *Physica D* **181**, 1–38 (2003), [doi:10.1016/S0167-2789(03)00097-6](https://doi.org/10.1016/S0167-2789(03)00097-6).
- B. Deconinck and J. N. Kutz, “Computing spectra of linear operators using the Floquet–Fourier–Hill method,” *Journal of Computational Physics* **219**, 296–321 (2006), [doi:10.1016/j.jcp.2006.03.020](https://doi.org/10.1016/j.jcp.2006.03.020).
- J. C. Slonczewski, “Current-driven excitation of magnetic multilayers,” *Journal of Magnetism and Magnetic Materials* **159**, L1–L7 (1996), [doi:10.1016/0304-8853(96)00062-5](https://doi.org/10.1016/0304-8853(96)00062-5).
- A. Slavin and V. Tiberkevich, “Nonlinear auto-oscillator theory of microwave generation by spin-polarized current,” *IEEE Transactions on Magnetics* **45**, 1875–1918 (2009), [doi:10.1109/TMAG.2008.2009935](https://doi.org/10.1109/TMAG.2008.2009935).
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
| DC stage | `packages/fullmag-py/src/fullmag/world.py` + `add_nonlinear_auto_oscillator` | Authors a single current or a two-anchor branch | Python stage tests |
| DC parameters | `packages/fullmag-py/src/fullmag/model/study.py` + `class NonlinearAutoOscillator` | Validates signed anchors and serializes the DC regime | Python lowering tests |
| DC torque source | `crates/fullmag-plan/src/spin_torque.rs` + `validate_auto_oscillator_torque_source` | Binds the first signed current to one CPP or SOT module | Planner tests |
| DC solver | `backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp` + `solve_autonomous_orbit_at_current` | Solves for the periodic orbit and frequency at fixed current | Native FEM CPU tests |
| LLGS and power | `backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp` + `materialize_and_certify` | Checks the full LLGS residual, tangency, fundamental period and power balance | Native FEM CPU tests |
| Current torque | `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp` + `evaluate_current_torque_batch` | Evaluates the signed CPP or SOT contribution for each phase | Native FEM CPU tests |
| DC orbit output | `crates/fullmag-runner/src/autonomous_orbit.rs` + `publish_point` | Writes accepted points and phase-sample hashes | Runner tests |
| DC stability | `crates/fullmag-plan/src/lib.rs` + `plan_floquet_stability_from_auto_oscillator_source` | Reuses the source plan for one zero modulation vector | Planner tests |
| Floquet source | `crates/fullmag-runner/src/floquet_orbit_source.rs` + `open_branch` | Loads each selected orbit with its signed current and sample hash | Runner tests |
| SOT example | `examples/validation/fem_autonomous_2c_sot.py` + `study` | Sets the signed current and a detuned initial frequency | FEM CPU example |
| Independent spectrum | `examples/validation/check_fem_autonomous_2c_floquet.py` + `check_2c_floquet` | Compares the multipliers against an independent period calculation | CPP and SOT examples |
| DC stage selection | `packages/fullmag-py/tests/test_nonlinear_dispersion_stage.py` + `test_auto_oscillator_can_be_a_single_q_zero_floquet_source` | Checks the Floquet source method and zero modulation for a DC oscillator | Python API test |
| GPU stage selection | `crates/fullmag-ir/src/study.rs` + `nonlinear_fem_gpu_stage` | Classifies the HBM and Floquet stages eligible for CUDA before mesh and source checks. | Planning tests |
| Conservative GPU orbit | `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_conservative.cuh` + `void conservative_residual` | Projects the three-component dynamics onto the moving tangent frame and imposes the phase and action constraints. | Native GPU tests |
| Full LLG check | `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_conservative.cuh` + `void conservative_certificate` | Checks the conservative orbit on a separate phase grid. | Native GPU tests |
| RF on GPU | `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_driven_kernels.cuh` + `driven_residual` | Evaluates the driven residual with both RF quadratures at the current frequency. | Native GPU tests |
| RF continuation | `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_driven.cuh` + `DrivenSystem` | Corrects the driven orbit at fixed frequency or with a pseudo-arclength constraint. | Native GPU tests |
| Periodic perturbations | `backends/fem/gpu/frequency_domain/nonlinear/orbit_field_linear.cpp` + `OrbitFieldLinearOps::prepare_periodic_bloch` | Prepares the mass, exchange and optional P2 potential operators at the signed Bloch vector. | Native GPU tests |
| DC on GPU | `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_autonomous_kernels.cuh` + `void autonomous_residual` | Projects the full current-driven LLGS velocity onto the sphere chart. | Native GPU tests |
| DC acceptance | `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_autonomous_certificate.cuh` + `void autonomous_certificate` | Checks the LLGS residual and power balance on an independent grid. | Native GPU tests |
| DC continuation | `backends/fem/gpu/cuda/frequency_domain/nonlinear/autonomous_orbit.cu` + `continue_autonomous_current_branch` | Follows a branch in signed current and frequency using two accepted anchors. | Native GPU tests |
| Finite GPU spectrum | `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu` + `__global__ void build_hill_matrix_kernel` | Assembles the dense Fourier–Hill matrix for a finite sample. | Native GPU tests |
| Bloch GPU spectrum | `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill_operator.cu` + `__global__ void build_periodic_cell_hill_matrix_kernel` | Assembles the Fourier–Hill matrix with one Bloch vector shared by all temporal harmonics. | Native GPU tests |
| GPU eigenpairs | `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill_eigensolver.cu` + `solve_fp64_hill_xgeev` | Computes complex right eigenpairs with cuSOLVER and bounds the host workspace. | Native GPU tests |
| Neutral direction | `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu` + `bool resolve_physical_phase` | Resolves the physical phase direction in the neutral eigenspace before transverse classification. | Native GPU tests |
