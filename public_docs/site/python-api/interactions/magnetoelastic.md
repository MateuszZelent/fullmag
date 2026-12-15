---
title: Magnetoelastic Python API
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-12-04
reviewed_revision: 8611d4a8d2a3dc621d78972768f767e5c9398648
---

# Magnetoelastic interaction

(magnetoelastic-api-problem-statement)=
## Problem statement

In stage-first FullMag studies, bidirectional magnetoelastic coupling is attached directly to
objects: attach `fm.Elasticity` to every ferromagnetic film (`study.geometry(...)`) and
non-magnetic elastic solid (`study.solid(...)`), attach `fm.MagnetoelasticCoupling` to each
ferromagnet, configure boundary conditions via `body.mechanical_bc.*` and optional drives via
`study.acoustic_drives.*`, and enable mechanics on stages (`mechanics="quasistatic" | "elastodynamics"`,
or `include_mechanics=True` for `add_eigenmodes` / `add_frequency_response`). For pure-phonon
(`elastic_only`) studies, omit `study.geometry(...)` and use only `study.solid(...)`.

Legacy Mode 1 prescribed-strain link objects (`fm.Magnetoelastic`, `fm.ElasticBody`,
`fm.PrescribedStrain`, `fm.QuasistaticElasticity`, `fm.Elastodynamics`) remain supported for
backward compatibility.

(python-api-interactions-magnetoelastic-governing-equations)=
## Governing equations

Bidirectional coupling adds the magnetoelastic, Melcher rotational, optional Nanson surface-tilt
shape-anisotropy (`include_shape_rotation=True`, `shape_normal`), and optional Barnett gyromagnetic
(`include_barnett_field=True` / `include_barnett_gyromagnetic=True`) effective fields and torques
to LLG inside $\Omega_{\mathrm{mag}}$, and adds the magnetostrictive, antisymmetric rotational,
shape-tilt, and reciprocal Einstein–de Haas stresses to the momentum equation
$\rho \ddot{\mathbf{u}} + \alpha_M \rho \dot{\mathbf{u}} = \nabla \cdot \boldsymbol{\sigma}^{\mathrm{tot}} + \mathbf{f}_{\mathrm{ext}}$
on $\Omega_{\mathrm{mech}} = \Omega_{\mathrm{mag}} \cup \Omega_{\mathrm{sub}}$ (automatically
using mixed displacement–pressure $u$–$p$ Taylor–Hood `P2/P1` on FEM and staggered mixed $u$–$p$ on
FDM when $\nu_{\mathrm{eff}} \ge 0.499$). For full continuum derivations, boundary conditions, and
solver details, see {doc}`../../physics/interactions/magnetoelastic/index`,
{doc}`../materials/elastic-materials`, {doc}`../materials/magnetostriction-laws`, and
{doc}`../boundary-conditions/mechanical-boundary-conditions`.

(python-api-interactions-magnetoelastic-symbols-and-si-units)=
## Symbols and SI units

- Stage controls (`mechanics`, `mechanical_scheme`, `mechanical_solver`, `include_mechanics`) and
  tolerances (`elastic_rtol`) are dimensionless ($1$).
- Mechanical step size `mechanical_dt` uses seconds ($\mathrm{s}$).
- Elastic moduli (`C11`..`C66`, `E`, `voigt_21`) and coupling constants (`B1`..`B4`) use pascals
  ($\mathrm{Pa}$); density `rho` uses $\mathrm{kg\,m^{-3}}$.
- Legacy link identifiers (`magnet`, `body`, `law`) are dimensionless strings ($1$).

(python-api-interactions-magnetoelastic-assumptions-and-validity)=
## Assumptions and validity

- Any ferromagnet with `film.magnetoelastic` set must also define `film.elasticity` for
  bidirectional `quasistatic`, `elastodynamics`, `eigenmodes`, or `frequency_response` stages.
- `study.stages.add_relax(..., mechanics=...)` accepts `"none"`, `"prescribed_strain"`, or
  `"quasistatic"`, with finite `elastic_rtol > 0` and `mechanical_solver` in
  `("auto", "direct", "iterative")`.
- `study.stages.add_run(..., mechanics=...)` accepts `"none"`, `"prescribed_strain"`,
  `"quasistatic"`, or `"elastodynamics"`, with `mechanical_scheme` in
  `("auto", "verlet", "imex_z", "implicit_hht", "generalized_alpha", "central_difference")`.
- `study.stages.add_eigenmodes(..., include_mechanics=True)` and
  `add_frequency_response(..., include_mechanics=True)` require FP64 (`precision="double"`).
- `fm.Magnetoelastic(magnet, body, law)` requires three non-empty strings.

(python-api-interactions-magnetoelastic-python-api)=
## Python API

### Stage and object authoring entry points

- Object properties: `film.elasticity = fm.Elasticity(...)`,
  `film.magnetoelastic = fm.MagnetoelasticCoupling(...)`, `sub = study.solid(...)`,
  `sub.elasticity = fm.Elasticity(...)`, `sub.piezoelectricity = fm.Piezoelectricity(...)` (or
  `sub.material = fm.PiezoelectricMaterial.yz_linbo3(...)` / `.preset(...)` for `YZ-LiNbO3`,
  `128YX-LiNbO3`, `YX-LiTaO3`, `AlN`, `ZnO`), `body.mechanical_bc.*`, `body.electric_bc.*`
  (`open_circuit`, `grounded`, `dirichlet`, `floating_electrode`, `idt_voltage`)
- Acoustic drives: `study.acoustic_drives.add_idt(...)`,
  `study.acoustic_drives.add_picosecond_strain(...)`,
  `study.acoustic_drives.add_harmonic_traction(...)`
- Stage options: `study.stages.add_relax(..., mechanics=..., elastic_rtol=..., mechanical_solver=...)`,
  `study.stages.add_run(..., mechanics=..., mechanical_scheme=..., mechanical_solver=..., mechanical_dt=...)`,
  `study.stages.add_eigenmodes(..., include_mechanics=True)`,
  `study.stages.add_frequency_response(..., include_mechanics=True)`
- Legacy Mode 1 constructor: `fm.Magnetoelastic(magnet, body, law)`

### Parameters

For Run and Relax, `mechanics=None` lets authoring resolve the stage mode from the study.
Pass `mechanics="none"` to disable mechanics explicitly.

| Python name | Type | Default | SI unit | Validation | Meaning | FEM/FDM CPU/GPU support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `study.stages.add_run.mechanics` | `str \| None` | `None` | $1$ | `"none"`, `"prescribed_strain"`, `"quasistatic"`, or `"elastodynamics"` | mechanical coupling mode for a run stage | FDM/FEM CPU/GPU: validated (FP64) | `study.mechanics` |
| `study.stages.add_run.mechanical_scheme` | `str` | `"auto"` | $1$ | `"auto"`, `"verlet"`, `"imex_z"`, `"implicit_hht"`, `"generalized_alpha"`, or `"central_difference"` | elastodynamics time integrator | FDM: `auto`, `verlet`, `imex_z`, `implicit_hht`. FEM: `auto`, `generalized_alpha`, `central_difference`. | `problem_meta.runtime_metadata.mechanical_policy.mechanical_scheme` |
| `study.stages.add_run.mechanical_dt` | `float \| None` | `None` | $\mathrm{s}$ | finite positive when supplied | explicit/implicit mechanical step override | FDM/FEM CPU/GPU: validated (FP64) | `study.mechanics.mechanical_dt` |
| `study.stages.add_run.mechanical_layout` | `str \| None` | `None` | $1$ | `lebedev_4grid` for 3D small strain | Four staggered grids for quasistatics or Verlet dynamics | FDM reference CPU | `problem_meta.runtime_metadata.mechanical_policy.mechanical_layout` |
| `study.stages.add_run.rho_inf` | `float \| None` | `None` | $1$ | Finite and between 0 and 1 inclusive | High-frequency spectral radius of generalized alpha, default 0.8 | FEM CPU and GPU | `problem_meta.runtime_metadata.mechanical_policy.rho_inf` |
| `study.stages.add_relax.mechanics` | `str \| None` | `None` | $1$ | `"none"`, `"prescribed_strain"`, or `"quasistatic"` | mechanical coupling mode for a relax stage | FDM/FEM CPU/GPU: validated (FP64) | `study.mechanics` |
| `study.stages.add_relax.elastic_rtol` | `float` | `1e-10` | $1$ | finite positive scalar | relative residual tolerance for quasistatic equilibrium | FDM/FEM CPU/GPU: validated (FP64) | `study.mechanics.picard_tolerance` |
| `study.stages.add_relax.mechanical_layout` | `str \| None` | `None` | $1$ | `lebedev_4grid` for 3D small strain | Four staggered grids for quasistatics or Verlet dynamics | FDM reference CPU | `problem_meta.runtime_metadata.mechanical_policy.mechanical_layout` |
| `study.stages.add_eigenmodes.include_mechanics` | `bool \| None` | `None` | $1$ | boolean requiring active elasticity | enable coupled magnon–polaron eigenproblem | FDM/FEM CPU/GPU: validated (FP64) | `study.include_mechanics` |
| `study.stages.add_frequency_response.include_mechanics` | `bool \| None` | `None` | $1$ | boolean requiring active elasticity | enable coupled driven harmonic response | FDM/FEM CPU/GPU: validated (FP64) | `study.include_mechanics` |
| `magnet` | `str` | `required` | $1$ | non-empty magnet link | legacy v1 magnetic object link | FDM/FEM CPU/GPU: legacy Mode 1 IR | `magnet` |
| `body` | `str` | `required` | $1$ | non-empty body link | legacy v1 mechanical body link | FDM/FEM CPU/GPU: legacy Mode 1 IR | `body` |
| `law` | `str` | `required` | $1$ | non-empty law link | legacy v1 magnetostriction law link | FDM/FEM CPU/GPU: legacy Mode 1 IR | `law` |

### Companion acoustic drives and legacy mode descriptors

| Type / method | Parameters & defaults | Validation & SI units | ProblemIR output |
|---|---|---|---|
| `study.acoustic_drives.add_idt(...)` | `drive_id`, `target`, `surface`, `center_m`, `direction`, `pitch_m`, `finger_pairs`, `aperture_m`, `traction_amplitude_pa`, `frequency_hz`, `metallization_ratio=0.5`, `phase_rad=0.0`, `envelope=None` | `pitch_m`, `aperture_m` ($\mathrm{m}$), traction ($\mathrm{Pa}$), `frequency_hz` ($\mathrm{Hz}$) | `acoustic_drives[]` (`kind="idt_surface_traction"`) |
| `study.acoustic_drives.add_picosecond_strain(...)` | `drive_id`, `target`, `surface`, `sigma_peak_pa`, `absorption_depth_m`, `t0_s`, `tau_rise_s`, `tau_cool_s`, `spot_radius_m=None` | peak stress ($\mathrm{Pa}$), depth ($\mathrm{m}$), times ($\mathrm{s}$) | `acoustic_drives[]` (`kind="picosecond_laser_strain"`) |
| `study.acoustic_drives.add_harmonic_traction(...)` | `drive_id`, `target`, `surface`, `traction_phasor_pa` | `(3, 2)` `[re, im]` pairs ($\mathrm{Pa}$) | `acoustic_drives[]` (`kind="harmonic_surface_traction"`) |
| `fm.PrescribedStrain` | *(no parameters)* | legacy Mode 1 prescribed-strain descriptor | `{"kind": "prescribed_strain"}` |
| `fm.QuasistaticElasticity` | `max_picard_iterations=3`, `picard_tolerance=1e-6` | legacy Mode 2 descriptor | `{"kind": "quasistatic_elasticity", ...}` |
| `fm.Elastodynamics` | `mechanical_dt=None` | legacy Mode 2 descriptor ($\mathrm{s}$) | `{"kind": "elastodynamics", ...}` |

### Stage-first example

```python
# %% Stage-first bidirectional YIG/GGG coupled study (relax -> elastodynamics)
import fullmag as fm

study = fm.study("yig_ggg_coupled_api_example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(20e-9, 20e-9, 10e-9)
study.pbc(x=1, y=1, z=0)

ggg = study.solid(
    fm.Box(40e-9, 40e-9, 100e-9).translate((0.0, 0.0, -50e-9)),
    name="GGG",
    object_id="ggg",
)
ggg.elasticity = fm.Elasticity(
    symmetry="cubic", rho=7080.0, C11=285.7e9, C12=114.9e9, C44=90.2e9
)
ggg.mechanical_bc.clamped(faces=("z-",))

yig = study.geometry(
    fm.Box(40e-9, 40e-9, 40e-9).translate((0.0, 0.0, 20e-9)),
    name="YIG",
    object_id="yig",
)
yig.Ms = 140.0e3
yig.Aex = 3.7e-12
yig.alpha = 1.0e-3
yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
yig.elasticity = fm.Elasticity(
    symmetry="cubic", rho=5170.0, C11=269.0e9, C12=107.7e9, C44=76.4e9
)
yig.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic",
    B1=3.48e5,
    B2=6.96e5,
    include_rotation=True,
    anisotropy_reference="stress_free",
)
yig.mechanical_bc.traction_free(faces=("z+",))

study.exchange()
study.b_ext(0.18, theta=0.0, phi=0.0)
study.stages.add_relax(
    stage_id="eq",
    algorithm="projected_gradient_bb",
    mechanics="quasistatic",
    elastic_rtol=1.0e-10,
)
study.stages.add_run(
    5.0e-12,
    stage_id="td",
    mechanics="elastodynamics",
    mechanical_scheme="verlet",
)
# %% Verify lowered ProblemIR contains both elasticity and magnetoelastic modules
ir = study.to_ir(stage_index=1)
assert len(ir["elasticity_modules"]) == 2
assert len(ir["magnetoelastic_modules"]) == 1
assert ir["study"]["mechanics"]["kind"] == "elastodynamics"
```

A coupled magnetic spectral stage needs a mechanical equilibrium binding. For FDM
`Eigenmodes` at nonzero $k_z$, the grid also needs periodicity along `z`. The bilayer
above is open along `z` and demonstrates time evolution after quasistatic relaxation.

(python-api-interactions-magnetoelastic-problem-ir)=
## ProblemIR

Calling `study.to_ir()` lowers per-object mechanics into top-level `elasticity_modules[]`,
`magnetoelastic_modules[]`, `mechanical_bcs[]`, and `acoustic_drives[]` arrays alongside stage
mechanics fields under `study`. The mode and its numerical parameters live in `study.mechanics`.
A requested scheme or linear solver is recorded in `problem_meta.runtime_metadata.mechanical_policy`. Legacy `fm.Magnetoelastic.to_ir()` emits
`{"kind": "magnetoelastic", "magnet": ..., "body": ..., "law": ...}`.

(python-api-interactions-magnetoelastic-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

- **Requested intent** stores all elastic and magnetoelastic modules, boundary conditions, acoustic
  drives, and stage policies verbatim in `ProblemIR` independently of **resolved execution**.
- **Validation errors** reject missing `.elasticity` on coupled ferromagnets, unknown drive target
  object IDs, invalid stage modes or tolerances, and empty legacy link strings before planning.
- **Unsupported combinations** (such as `Float32` coupled/spectral/FEM/piezoelectric/finite-strain
  mechanics, `Hybrid` coupling, anisotropic Neo-Hookean, Green–Lagrange in linear spectral stages,
  `include_shape_rotation=True` with non-in-plane `shape_normal` on an FDM `PlaneStress2D` monolayer
  $N_z = 1$, FDM `GeometricMg` / `SpectralZThomasPcg` at $\nu_{\mathrm{eff}} \ge 0.499$, FEM
  Taylor–Hood `P2/P1` paired with `CentralDifference` or `HypreBoomerAMG`, or magnetic terms in a
  zero-magnet `elastic_only` study) fail closed at planning without silent fallback.

(python-api-interactions-magnetoelastic-discrete-realization)=
## Discrete realization

| Backend lane | Authoring & IR | Runtime status & discretization notes |
|---|---|---|
| FEM CPU | Supported | Validated (`G1`–`G13`, 4-rank MPI `G8`, `elastic_only`): `SubMesh`, `Tet10` $\bar{\mathbf{B}}$ & Taylor–Hood `P2/P1` ($\nu_{\mathrm{eff}} \ge 0.499$, static, dynamics & coupled spectral `Eigenmodes`/`FrequencyResponse`), Barnett/EdH, Nanson shape rotation, coupled 2D/3D piezoelectric Gauss-law PDE & IDT SAW-FMR, split-facet Schoenberg interfaces (`fm.SchoenbergInterface`), Total-Lagrangian Green–Lagrange SVK/Neo-Hookean (`kinematics="green_lagrange"`), `Generalized-alpha`, `Central Difference`, `PGBB`/`NCG`, `oneMKL PARDISO` (`mtype=2/-2/13`), `MUMPS`, `SLEPc EPS_GNHEP`. |
| FEM GPU | Supported | Validated (`G1`–`G13`, `elastic_only`, RTX 4080 SUPER): `GpuElasticCudssSolver` Frozen-Factor PCG, symmetric indefinite Taylor–Hood `P2/P1` ($\nu_{\mathrm{eff}} \ge 0.499$) & coupled piezoelectric saddle-point, split-facet Schoenberg interfaces, Total-Lagrangian Green–Lagrange SVK/Neo-Hookean Newton–Raphson + dynamics, Barnett/EdH, Nanson shape rotation, `libCEED` PA + `Hypre 3.1.0` `BoomerAMG`, complex `cuDSS` (`CUDSS_C_64F`) Block-Ritz & coupled `FrequencyResponse`. |
| FDM CPU | Supported | Validated (`G1`–`G13`, `elastic_only`): Virieux, 4-grid Lebedev, `HEVI IMEX-z`, `SpectralZThomasPCG`, `oneMKL PARDISO`, staggered mixed $u$–$p$ (`AL-Uzawa`/`PARDISO mtype=-2` for $\nu_{\mathrm{eff}} \ge 0.499$), coupled piezoelectric Gauss-law PDE & vacuum DtN Floquet SAW, split-face Schoenberg linear-slip interfaces (`K_if`, `D_if`), Total-Lagrangian Green–Lagrange SVK/Neo-Hookean Newton–Raphson + Verlet/HHT, Barnett/EdH, Nanson shape rotation, 1D-$z$ Floquet `zgeev`, 3D Harmonic Balance. |
| FDM GPU | Supported | Validated (`G1`–`G13`, `elastic_only`, RTX 4080 SUPER): 3.5D ping-pong CUDA `Verlet`/`IMEX-z`, `cuDSS`/`GMG`, staggered mixed $u$–$p$ & piezoelectric saddle-point `cuDSS`, split-face Schoenberg interfaces, Total-Lagrangian Green–Lagrange SVK/Neo-Hookean CUDA Newton–Raphson + Verlet (0 hot-loop H2D transfers), Barnett/EdH, Nanson shape rotation, `cusolverDnXgeev` Floquet, complex `cuDSS` Harmonic Balance. |

(python-api-interactions-magnetoelastic-implementation-mapping)=
## Implementation mapping

Python authoring lives in `packages/fullmag-py/src/fullmag/world.py` (`class SolidHandle`,
`class MechanicalBoundaryHandle`, `class StudyAcousticDriveRegistry`, `add_relax`, `add_run`,
`add_eigenmodes`, `add_frequency_response`), `packages/fullmag-py/src/fullmag/model/mechanics.py`
(`class Elasticity`, `class MagnetoelasticCoupling`, drive classes, `class ElasticBody`),
`packages/fullmag-py/src/fullmag/model/energy.py` (`class Magnetoelastic`), and
`packages/fullmag-py/src/fullmag/model/dynamics.py` (`class PrescribedStrain`,
`class QuasistaticElasticity`, `class Elastodynamics`).

(python-api-interactions-magnetoelastic-validation)=
## Validation

All four lanes are verified end-to-end by `examples/validation/magnetoelastic_g1_variational_fd.py`
through `magnetoelastic_g13_v22_th_schoenberg_nl.py` (including 4-rank MPI `G8`, Barnett/EdH `G9`,
Nanson shape rotation `G10`, near-incompressible Taylor–Hood/mixed $u$–$p$ `G11`, coupled 2D/3D
piezoelectricity & SAW-FMR `G12`, and FEM Taylor–Hood spectral, Schoenberg linear-slip interfaces &
finite-strain Green–Lagrange elasticity `G13`) and
`examples/validation/test_task15b_pure_phonon_elastic_only.py`.
See {doc}`../../examples/magnetoelastic/index`,
{doc}`../../examples/magnetoelastic/v21-advanced-physics/index`, and
{doc}`../../examples/magnetoelastic/v22-piezo-nonlinear/index` for worked scripts and measured results.

(python-api-interactions-magnetoelastic-limitations)=
## Limitations and Control Room

For coupled FEM with nonzero magnetostriction, use small strain.
Green–Lagrange FEM can solve the elastic problem without this coupling.
A nominal traction applied to a surface differs from a uniform prescribed
stress throughout the volume. The latter is unavailable in finite-strain FEM.
The exported `pk1_stress` is the elastic first Piola tensor, with all nine
components in row-major order. Applied stress and other forcing terms must
be included separately when checking the total traction.

Coupled elastodynamics, spectral magnon–polarons, piezoelectric Gauss-law solves, compliant
Schoenberg interfaces (`fm.SchoenbergInterface` via `study.mechanical_interfaces`), finite-strain
Green–Lagrange elasticity (`kinematics="green_lagrange"`, `constitutive_model="svk" | "neo_hookean"`),
and FEM mechanics require FP64 (`double`). Snapshot schedules support `"u"`, `"u_dot"`, `"eps"`,
`"sigma"`, `"eden_el"`, `"eden_mel"`, `"eden_kin_el"`, `"omega_rot"`, `"sigma_rot"`, the v2.1 fields
`"pressure"` ($\mathrm{Pa}$), `"omega_lat_dot"` ($\mathrm{rad\,s^{-1}}$), and `"sigma_edh"`
($\mathrm{Pa}$), the v2.2 piezoelectric fields `"phi_e"` ($\mathrm{V}$), `"e_field"`
($\mathrm{V\,m^{-1}}$), and `"d_field"` ($\mathrm{C\,m^{-2}}$) alongside scalars `E_elec`,
`H_piezo`, and `gauss_residual_norm`, and the v2.2 finite-strain fields `"gl_strain"`, `"pk2_stress"`
($\mathrm{Pa}$), and `"pk1_stress"` ($\mathrm{Pa}$) alongside Schoenberg interface energy `E_if`.
Check {doc}`/frontend/capability-register` for Control Room coverage of magnetoelastic inspectors
and `FMVP v5` mechanical field streaming (`u`, `u_dot`, `eps`, `sigma:von_mises`).

(python-api-interactions-magnetoelastic-scientific-bibliography)=
## Scientific bibliography

- C. Kittel, “Interaction of Spin Waves and Ultrasonic Waves in Ferromagnetic Crystals,”
  *Physical Review* **110**(4), 836–841 (1958),
  [doi:10.1103/PhysRev.110.836](https://doi.org/10.1103/PhysRev.110.836).
- F. Vanderveken *et al.*, “Finite difference magnetoelastic simulator,” *Open Research Europe*
  **1**, 35 (2021), [doi:10.12688/openreseurope.13302.1](https://doi.org/10.12688/openreseurope.13302.1).
- P. Flauger *et al.*, “Modeling magnetoelastic wave interactions in magnetic films and
  heterostructures: A finite-difference approach,” *Physical Review Applied* **25**(3) (2026),
  [doi:10.1103/9txq-sc8f](https://doi.org/10.1103/9txq-sc8f).

(python-api-interactions-magnetoelastic-source-code-index)=
## Source code index

| Source path | Symbol | Responsibility |
|---|---|---|
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class Elasticity` | per-object 7-class linear elasticity module |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class MagnetoelasticCoupling` | per-object bidirectional magnetoelastic coupling |
| `packages/fullmag-py/src/fullmag/world.py` | `class StudyAcousticDriveRegistry` | study-scoped IDT, picosecond laser, and harmonic traction drive registry |
| `packages/fullmag-py/src/fullmag/model/energy.py` | `class Magnetoelastic` | legacy Mode 1 magnetoelastic link constructor and IR lowering |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class ElasticBody` | legacy Mode 1 elastic domain binding |
| `packages/fullmag-py/src/fullmag/model/dynamics.py` | `class PrescribedStrain` | legacy prescribed-strain descriptor |
| `packages/fullmag-py/src/fullmag/model/dynamics.py` | `class QuasistaticElasticity` | legacy quasistatic elasticity descriptor |
| `packages/fullmag-py/src/fullmag/model/dynamics.py` | `class Elastodynamics` | legacy elastodynamics descriptor |
