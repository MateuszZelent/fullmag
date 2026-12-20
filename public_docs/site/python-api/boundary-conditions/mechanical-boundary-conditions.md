---
title: Mechanical Boundary Conditions
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-12-03
reviewed_revision: 9a857a0afdce4c58b718f64f3a09eea3689b9b6a
---

# Mechanical boundary conditions and loads

(public-docs-python-api-boundary-conditions-mechanical-boundary-conditions)=
(python-api-boundary-conditions-mechanical-boundary-conditions-problem-statement)=
## Problem statement

Mechanical boundary conditions define how elastic solids are constrained, driven, or truncated at
their boundaries. In stage-first scripts, attach boundary conditions directly to any magnetic or
non-magnetic object through `body.mechanical_bc.*` (`MechanicalBoundaryHandle`), or pass explicit
`fm.MechanicalBoundaryCondition` objects via `study.add_mechanical_bc(...)`. External volumetric
body forces and uniform strain or stress loads use `study.add(fm.MechanicalLoad(...))`.

(python-api-boundary-conditions-mechanical-boundary-conditions-governing-equations)=
## Governing equations

Each boundary condition acts on the total stress
$\boldsymbol{\sigma}^{\mathrm{tot}}=\boldsymbol{\sigma}^{\mathrm{el}}+\boldsymbol{\sigma}^{\mathrm{visc}}+\mathbf{1}_{\Omega_{\mathrm{mag}}}(\boldsymbol{\sigma}^{\mathrm{mel}}+\boldsymbol{\sigma}^{\mathrm{rot}})+\boldsymbol{\sigma}^{\mathrm{drive}}$.
The indicator restricts magnetic contributions to the magnetic domain. The surface traction is the total stress acting on the outward normal $\mathbf n$. The eight boundary conditions are listed below.

- `traction_free`: $\boldsymbol{\sigma}^{\mathrm{tot}}\mathbf{n} = \mathbf{0}$ (default on
  unspecified surfaces).
- `clamped`: $\mathbf{u} = \mathbf{0}$, $\dot{\mathbf{u}} = \mathbf{0}$.
- `prescribed_displacement`: $\mathbf{u} = \bar{\mathbf{u}}$.
- `prescribed_traction`: $\boldsymbol{\sigma}^{\mathrm{tot}}\mathbf{n} = \bar{\mathbf{t}}$.
- `roller_symmetry`: $\mathbf{u}\cdot\mathbf{n} = 0$, $\mathbf{P}_t(\boldsymbol{\sigma}^{\mathrm{tot}}\mathbf{n}) = \mathbf{0}$.
- `periodic`: periodic / Bloch–Floquet displacement and anti-periodic traction across `pair_id`.
- `lysmer_kuhlemeyer`: passive local viscous impedance $\boldsymbol{\sigma}^{\mathrm{tot}}\mathbf{n} = -\mathbf{Z}_{\mathrm{LK}}\dot{\mathbf{u}}$.
- `ade_cfs_pml`: displacement-form complex-frequency-shifted PML over `faces` with thickness
  `width_m`, reflection `target_reflection`, and frequency shift `f0_hz`.

`fm.MechanicalLoad` specifies a volumetric body force $\mathbf{f}$, prescribed engineering-Voigt
strain $\boldsymbol{\varepsilon}^{\mathrm{eng}} = (\varepsilon_{11}, \varepsilon_{22}, \varepsilon_{33}, \gamma_{23}, \gamma_{13}, \gamma_{12})$
($\gamma_{ij} = 2\varepsilon_{ij}$), or prescribed Voigt stress. See
{doc}`../../physics/interactions/magnetoelastic/boundary-conditions-and-meshing` for full boundary
and absorbing-layer equations.

(python-api-boundary-conditions-mechanical-boundary-conditions-symbols-and-si-units)=
## Symbols and SI units

- Displacements $\bar{\mathbf{u}}$ (`u`) and PML collar thickness `width_m` use metres ($\mathrm{m}$).
- Surface tractions $\bar{\mathbf{t}}$ (`t`) and Voigt stresses (`stress`) use pascals ($\mathrm{Pa}$).
- Volumetric body force `f` uses $\mathrm{N\,m^{-3}}$; PML shift frequency `f0_hz` uses $\mathrm{Hz}$.
- Strains (`strain`), `target_reflection`, `surface`, `pair_id`, `faces`, and `kind` are
  dimensionless ($1$).

(python-api-boundary-conditions-mechanical-boundary-conditions-assumptions-and-validity)=
## Assumptions and validity

- `MechanicalBoundaryCondition.kind` must be one of `"traction_free"`, `"clamped"`,
  `"prescribed_displacement"`, `"prescribed_traction"`, `"roller_symmetry"`, `"periodic"`,
  `"lysmer_kuhlemeyer"`, or `"ade_cfs_pml"`.
- `"prescribed_displacement"` requires 3-vector `u`; `"prescribed_traction"` requires 3-vector `t`;
  `"periodic"` requires `pair_id`; `"ade_cfs_pml"` requires non-empty `faces`, `width_m > 0`,
  `0 < target_reflection < 1`, and `f0_hz > 0`.
- `body.mechanical_bc.<method>(faces=...)` automatically qualifies bare face names such as `"z-"`
  with the owner's `object_id` (`"<object_id>:z-"`).
- `MechanicalLoad.kind` must be `"body_force"`, `"prescribed_strain"`, or `"prescribed_stress"`,
  with 3-component `f` or 6-component Voigt `strain` / `stress`.
- On anisotropic crystals that violate the Bécache–Fauqueux–Joly slowness condition, `"ade_cfs_pml"`
  fails closed in strict mode unless stabilized or replaced by volumetric acoustic ABL
  (`elasticity.absorbing_boundary(...)`).

(python-api-boundary-conditions-mechanical-boundary-conditions-python-api)=
## Python API

### Constructors and object handle

- Object handle (`body.mechanical_bc.*` on any `MagnetHandle` or `SolidHandle`):
  - `.clamped(faces)`
  - `.traction_free(faces)`
  - `.prescribed_displacement(faces, *, u)`
  - `.prescribed_traction(faces, *, t)`
  - `.roller_symmetry(faces)`
  - `.lysmer_kuhlemeyer(faces)`
  - `.periodic(*, pair_id)`
  - `.ade_cfs_pml(*, faces, width_m, target_reflection, f0_hz)`
- Direct classes:
  - `fm.MechanicalBoundaryCondition(kind, surface=None, u=None, t=None, *, pair_id=None, faces=None, width_m=None, target_reflection=None, f0_hz=None)`
  - `fm.MechanicalLoad(kind, f=None, strain=None, stress=None)`

### Parameters

| Python name | Type | Default | SI unit | Validation | Meaning | FEM/FDM CPU/GPU support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `MechanicalBoundaryCondition.kind` | `str` | `required` | $1$ | one of the 8 BC kinds listed above | boundary condition family | FDM/FEM CPU/GPU: validated (FP64) | `kind` |
| `MechanicalBoundaryCondition.surface` | `str \| None` | `None` | $1$ | non-empty for surface-scoped kinds | boundary surface selector (`"obj:z-"` or face name) | FDM/FEM CPU/GPU: validated (FP64) | `surface` |
| `MechanicalBoundaryCondition.u` | `Sequence[float] \| None` | `None` | $\mathrm{m}$ | 3-vector; required for `"prescribed_displacement"` | prescribed Dirichlet displacement | FDM/FEM CPU/GPU: validated (FP64) | `u` |
| `MechanicalBoundaryCondition.t` | `Sequence[float] \| None` | `None` | $\mathrm{Pa}$ | 3-vector; required for `"prescribed_traction"` | prescribed Neumann surface traction | FDM/FEM CPU/GPU: validated (FP64) | `t` |
| `MechanicalBoundaryCondition.pair_id` | `str \| None` | `None` | $1$ | non-empty; required for `"periodic"` | periodic boundary pair identifier | FDM/FEM CPU/GPU: validated (FP64) | `pair_id` |
| `MechanicalBoundaryCondition.faces` | `Sequence[str] \| None` | `None` | $1$ | non-empty sequence; required for `"ade_cfs_pml"` | faces carrying ADE-CFS-PML collars | FDM/FEM CPU/GPU: validated (FP64) | `faces` |
| `MechanicalBoundaryCondition.width_m` | `float \| None` | `None` | $\mathrm{m}$ | positive; required for `"ade_cfs_pml"` | PML collar thickness | FDM/FEM CPU/GPU: validated (FP64) | `width_m` |
| `MechanicalBoundaryCondition.target_reflection` | `float \| None` | `None` | $1$ | strictly in `(0, 1)`; required for `"ade_cfs_pml"` | target normal-incidence amplitude reflection | FDM/FEM CPU/GPU: validated (FP64) | `target_reflection` |
| `MechanicalBoundaryCondition.f0_hz` | `float \| None` | `None` | $\mathrm{Hz}$ | positive; required for `"ade_cfs_pml"` | CFS-PML complex frequency shift $f_0$ | FDM/FEM CPU/GPU: validated (FP64) | `f0_hz` |
| `MechanicalLoad.kind` | `str` | `required` | $1$ | `"body_force"`, `"prescribed_strain"`, or `"prescribed_stress"` | volume load or prescribed deformation family | FDM/FEM CPU/GPU: validated (FP64) | `kind` |
| `MechanicalLoad.f` | `Sequence[float] \| None` | `None` | $\mathrm{N\,m^{-3}}$ | required for `"body_force"` | volumetric body force density | FDM/FEM CPU/GPU: validated (FP64) | `f` |
| `MechanicalLoad.strain` | `Sequence[float] \| None` | `None` | $1$ | required for `"prescribed_strain"`; length 6 (Voigt) | prescribed engineering-Voigt strain tensor | FDM/FEM CPU/GPU: validated (FP64) | `strain` |
| `MechanicalLoad.stress` | `Sequence[float] \| None` | `None` | $\mathrm{Pa}$ | required for `"prescribed_stress"`; length 6 (Voigt) | prescribed Voigt stress tensor | FDM/FEM CPU/GPU: validated (FP64) | `stress` |

### Stage-first example

```python
# %% Stage-first boundary conditions (clamped, traction-free, roller, ADE-CFS-PML)
import fullmag as fm

study = fm.study("mechanical_bc_v2_example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(10e-9, 10e-9, 10e-9)

bar = study.solid(fm.Box(200e-9, 40e-9, 100e-9), name="SiO2_bar", object_id="sio2")
bar.elasticity = fm.Elasticity(symmetry="isotropic", rho=2200.0, E=73.0e9, nu=0.17)
bar.mechanical_bc.clamped(faces=("z-",))
bar.mechanical_bc.traction_free(faces=("z+",))
bar.mechanical_bc.roller_symmetry(faces=("y-", "y+"))
pml = bar.mechanical_bc.ade_cfs_pml(
    faces=("x-", "x+"),
    width_m=40e-9,
    target_reflection=1.0e-5,
    f0_hz=1.0e9,
)

study.stages.add_run(
    2.0e-12,
    stage_id="wave",
    mechanics="elastodynamics",
    mechanical_scheme="verlet",
)

# %% Verify lowered BC and Mode 1 MechanicalLoad IR
assert pml.to_ir()["kind"] == "ade_cfs_pml"
assert pml.to_ir()["faces"] == ["sio2:x-", "sio2:x+"]
strain_load = fm.MechanicalLoad(
    "prescribed_strain",
    strain=(1.0e-4, 0.0, 0.0, 0.0, 0.0, 0.0),
)
assert len(strain_load.to_ir()["strain"]) == 6

# The wave stage solves for displacement, so apply a force instead of a strain.
study.add(fm.MechanicalLoad("body_force", f=(0.0, 0.0, -1.0e8)))
```

(python-api-boundary-conditions-mechanical-boundary-conditions-problem-ir)=
## ProblemIR

- Surface-scoped BCs emit `{"kind": ..., "surface": ...}` plus `"u"` or `"t"` when applicable under
  `mechanical_bcs[]`.
- `"periodic"` emits `{"kind": "periodic", "pair_id": ...}`; `"ade_cfs_pml"` emits
  `{"kind": "ade_cfs_pml", "faces": [...], "width_m": ..., "target_reflection": ..., "f0_hz": ...}`.
- `study.add(load)` appends to `mechanical_loads[]`. `MechanicalLoad.to_ir()` emits `{"kind": ...}` plus `"f"`, `"strain"`, or `"stress"`.

(python-api-boundary-conditions-mechanical-boundary-conditions-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

- **Requested intent** preserves every BC kind, qualified face selector, vector payload, and PML
  parameter in `ProblemIR` independently of **resolved execution**.
- **Validation errors** reject unknown `kind` names, empty surface/face lists, out-of-range
  `target_reflection`, non-positive `width_m` or `f0_hz`, wrong 3-vector lengths, or non-6-component
  Voigt loads before planning.
- **Unsupported combinations** (such as unbalanced external loads or nonzero magnetic rotational
  torque on a free component in quasistatic mode, or slowness-unstable anisotropic `ade_cfs_pml`)
  fail closed at planning.

(python-api-boundary-conditions-mechanical-boundary-conditions-discrete-realization)=
## Discrete realization

| Backend lane | Authoring & IR | Runtime status & discretization notes |
|---|---|---|
| FEM CPU | Supported | Validated (`G1`–`G8`, `elastic_only`): `FaceKey` BC tags on `SubMesh`, all 8 BC kinds, multi-component Fredholm RBM checks, PML reflection $R = 5.45\times 10^{-4}$. |
| FEM GPU | Supported | Validated (`G1`–`G8`, `elastic_only`, RTX 4080 SUPER): GPU essential BC elimination, absorbing collars, Central Difference ($R = 4.45\times 10^{-4}$) & Generalized-$\alpha$ ($R = 2.41\times 10^{-4}$) PML. |
| FDM CPU | Supported | Validated (`G1`–`G8`, `elastic_only`): Schur/BDF2 free-surface closure, all 8 BC kinds, oblique PML ($R = 1.55\times 10^{-7}$). |
| FDM GPU | Supported | Validated (`G1`–`G8`, `elastic_only`, RTX 4080 SUPER): GPU-resident BC/halo/ABL/LK/PML kernels, oblique $0^\circ$–$60^\circ$ PML $R \le 1.62\times 10^{-5}$, ABL $R \le 5.08\times 10^{-4}$. |

(python-api-boundary-conditions-mechanical-boundary-conditions-implementation-mapping)=
## Implementation mapping

Authoritative Python implementations live in `packages/fullmag-py/src/fullmag/model/mechanics.py`
(`class MechanicalBoundaryCondition`, `class MechanicalLoad`) and
`packages/fullmag-py/src/fullmag/world.py` (`class MechanicalBoundaryHandle`), lowering to
`crates/fullmag-ir/src/mechanics.rs` (`MechanicalBoundaryConditionIR`, `MechanicalLoadIR`).

(python-api-boundary-conditions-mechanical-boundary-conditions-validation)=
## Validation

Unit tests cover all 8 BC kinds and load validation. Oblique `ABL` and `ADE-CFS-PML` reflection
($R < 10^{-3}$ across $0^\circ, 30^\circ, 60^\circ$ on FDM and FEM CPU/GPU) is verified in
`examples/validation/magnetoelastic_g3_rayleigh_saw_and_thomsen.py`, and free/clamped RBM checks
are verified in `magnetoelastic_g1_variational_fd.py` and `magnetoelastic_g2_bilayer_ni_al_and_cantilever.py`.

(python-api-boundary-conditions-mechanical-boundary-conditions-limitations)=
## Limitations and Control Room

Control Room places uniform loads under Global Physics. A body force acts
on every mechanical domain and needs a displacement solve. Engineering
strain uses `[xx, yy, zz, 2yz, 2xz, 2xy]` and is a one-way input. Stress uses
`[xx, yy, zz, yz, xz, xy]` in Pa. In one-way mode, FDM with elasticity modules
also supports a stress input through the local compliance. One-way FEM
requires one strain tensor and a single cubic coupling.

With finite strain, FDM interprets the uniform stress as PK2. FEM rejects
this combination. Interfaces are bonded by default. A Schoenberg interface
permits a displacement jump controlled by its normal and tangential
stiffnesses and damping coefficients.

(python-api-boundary-conditions-mechanical-boundary-conditions-scientific-bibliography)=
## Scientific bibliography

- L. D. Landau and E. M. Lifshitz, *Theory of Elasticity*, 3rd ed., Butterworth-Heinemann (1986),
  [doi:10.1016/C2013-0-03754-0](https://doi.org/10.1016/C2013-0-03754-0).
- D. Komatitsch and R. Martin, “An unsplit convolutional perfectly matched layer improved at
  grazing incidence for the seismic wave equation,” *Geophysics* **72**(5), SM155–SM167 (2007),
  [doi:10.1190/1.2757586](https://doi.org/10.1190/1.2757586).

(python-api-boundary-conditions-mechanical-boundary-conditions-source-code-index)=
## Source code index

| Source path | Symbol | Responsibility |
|---|---|---|
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class MechanicalBoundaryCondition` | 8-kind mechanical boundary condition constructor and IR lowering |
| `packages/fullmag-py/src/fullmag/world.py` | `class MechanicalBoundaryHandle` | object-scoped `body.mechanical_bc.*` authoring handle |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class MechanicalLoad` | volumetric body-force, prescribed-strain, and prescribed-stress load constructor |
| `crates/fullmag-ir/src/mechanics.rs` | `MechanicalBoundaryConditionIR` | canonical Rust IR enum for mechanical boundary conditions |
