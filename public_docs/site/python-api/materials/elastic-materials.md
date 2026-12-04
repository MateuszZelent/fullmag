---
title: Elastic Materials
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-12-03
reviewed_revision: 9a857a0afdce4c58b718f64f3a09eea3689b9b6a
---

# Elastic materials

(public-docs-python-api-materials-elastic-materials)=
(python-api-materials-elastic-materials-problem-statement)=
## Problem statement

FullMag models elastic solids on both ferromagnetic objects (`study.geometry(...)`) and
non-magnetic substrates (`study.solid(...)`). Use `fm.Elasticity` to attach linear elastic
constants, mass density, crystal orientation, mechanical damping, thermal-bath coupling, and
optional acoustic absorbing layers to any solid object. For legacy Mode 1 prescribed-strain
scripts, `fm.ElasticMaterial` and `fm.ElasticBody` remain supported.

(python-api-materials-elastic-materials-governing-equations)=
## Governing equations

Hooke's law links stress $\boldsymbol{\sigma}_V$ and engineering-Voigt strain
$\boldsymbol{\varepsilon}^{\mathrm{eng}}$ through the symmetric $6\times 6$ Voigt stiffness matrix
$\mathbf{C}_V$ with strain-energy density
$w_{\mathrm{el}} = \frac{1}{2}(\boldsymbol{\varepsilon}^{\mathrm{eng}})^\top \mathbf{C}_V \boldsymbol{\varepsilon}^{\mathrm{eng}}$
over mass density $\rho$. When a crystal orientation $\mathbf{R} \in SO(3)$ is given via
`crystal_axes`, FullMag rotates $\mathbf{C}_V$ into the laboratory frame with the $6\times 6$
Bond matrix $\mathbf{C}_V^{\mathrm{lab}} = \mathbf{M}_\sigma(\mathbf{R})\mathbf{C}_V^{\mathrm{cryst}}\mathbf{M}_\sigma^\top(\mathbf{R})$.
See {doc}`../../physics/interactions/magnetoelastic/index` for all seven symmetry matrices, Born
stability conditions, and damping definitions.

(python-api-materials-elastic-materials-symbols-and-si-units)=
## Symbols and SI units

- Elastic stiffness entries (`C11`..`C66`, `E`, `voigt_21`) use pascals ($\mathrm{Pa}$).
- Mass density `rho` uses $\mathrm{kg}\,\mathrm{m}^{-3}$.
- Poisson's ratio `nu`, crystal rotation matrix entries, `symmetry`, and `thermal_bath` are
  dimensionless ($1$).
- Damping parameters use $\mathrm{s^{-1}}$ (`MassProportionalDamping.eta_m_per_s`,
  `RayleighDamping.alpha_r_per_s`), $\mathrm{s}$ (`RayleighDamping.beta_r_s`), $\mathrm{Pa\,s}$
  (`KelvinVoigtDamping.viscosity_voigt_pa_s`), or $\mathrm{Hz}$
  (`fQ_longitudinal`, `fQ_transverse`).

(python-api-materials-elastic-materials-assumptions-and-validity)=
## Assumptions and validity

- `Elasticity.symmetry` must be one of `"isotropic"`, `"cubic"`, `"hexagonal"`, `"trigonal_3m"`,
  `"tetragonal_4mmm"`, `"orthorhombic"`, or `"anisotropic"`.
- `rho` must be strictly positive and finite. The assembled $6\times 6$ Voigt stiffness matrix is
  checked for strict positive definiteness (Born stability) via Cholesky factorization; incompatible
  or extra elastic constants raise `ValueError`.
- `crystal_axes` must be a `fm.CrystalOrientation` with $\lVert \mathbf{R}^\top \mathbf{R} - \mathbf{I} \rVert \le 10^{-12}$
  and $\det\mathbf{R} = +1$.
- Mechanical damping defaults to zero (`NoMechanicalDamping`). Enabling `thermal_bath=True`
  requires nonzero mechanical damping at planning time.
- A `SolidHandle` returned by `study.solid(...)` accepts `.elasticity`, `.mechanical_bc`, and
  `.mesh`, and rejects magnetic attributes (`Ms`, `Aex`, `m`, `magnetoelastic`).

(python-api-materials-elastic-materials-python-api)=
## Python API

### Constructors

- Primary v2 API:
  - `fm.Elasticity(*, symmetry, rho, C11=None, C12=None, C13=None, C14=None, C22=None, C23=None, C33=None, C44=None, C55=None, C66=None, E=None, nu=None, voigt_21=None, crystal_axes=None, damping=None, thermal_bath=False, absorbing_boundary=None)`
  - `fm.CrystalOrientation.miller(*, x, z)` / `fm.CrystalOrientation.from_matrix(matrix)`
  - `study.solid(shape, *, name, object_id=None, geometry_name=None)` (non-magnetic solid $\Omega_{\mathrm{sub}}$)
  - Damping models: `fm.NoMechanicalDamping()`, `fm.MassProportionalDamping(eta_m_per_s)`,
    `fm.KelvinVoigtDamping(viscosity_voigt_pa_s)` / `fm.KelvinVoigtDamping.from_fQ(fQ_longitudinal=..., fQ_transverse=...)`,
    `fm.RayleighDamping(alpha_r_per_s=0.0, beta_r_s=0.0)` / `fm.RayleighDamping.from_Q_window(f1_hz=..., f2_hz=..., Q=...)`,
    `fm.CombinedMechanicalDamping(eta_m_per_s, viscosity_voigt_pa_s)`
- Legacy v1 Mode 1 API:
  - `fm.ElasticMaterial(name, C11, C12, C44, rho, eta_mech=None)`
  - `fm.ElasticBody(name, geometry, elastic_material)`

### Parameters

| Python name | Type | Default | SI unit | Validation | Meaning | FEM/FDM CPU/GPU support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `Elasticity.symmetry` | `str` | `required` | $1$ | one of 7 crystal symmetry classes | crystal symmetry class for stiffness assembly | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].stiffness.symmetry` |
| `Elasticity.rho` | `float` | `required` | $\mathrm{kg}\,\mathrm{m}^{-3}$ | finite and positive | mass density | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].density_kg_m3` |
| `Elasticity.C11` | `float \| None` | `None` | $\mathrm{Pa}$ | required for cubic/hex/trig/tet/ortho; Born SPD | Voigt stiffness $C_{11}$ | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].stiffness.c11_pa` |
| `Elasticity.C12` | `float \| None` | `None` | $\mathrm{Pa}$ | Born SPD with sibling constants | Voigt stiffness $C_{12}$ (or Lamé $\lambda$) | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].stiffness.c12_pa` |
| `Elasticity.C44` | `float \| None` | `None` | $\mathrm{Pa}$ | finite positive; Born SPD | Voigt shear stiffness $C_{44}$ (or Lamé $\mu$) | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].stiffness.c44_pa` |
| `Elasticity.E` | `float \| None` | `None` | $\mathrm{Pa}$ | positive when `symmetry="isotropic"` with `nu` | Young's modulus | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].stiffness` |
| `Elasticity.nu` | `float \| None` | `None` | $1$ | $-1 < \nu < 0.5$ when paired with `E` | Poisson's ratio | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].stiffness` |
| `Elasticity.voigt_21` | `Sequence[float] \| None` | `None` | $\mathrm{Pa}$ | 21 finite upper-triangular entries; Born SPD | general anisotropic stiffness matrix | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].stiffness.upper_triangle_pa` |
| `Elasticity.crystal_axes` | `CrystalOrientation \| None` | `None` | $1$ | proper rotation $R \in SO(3)$ | crystal-to-lab rotation matrix | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].crystal_rotation_so3` |
| `Elasticity.damping` | `MechanicalDampingSpec \| None` | `None` | $\mathrm{s}^{-1},\,\mathrm{s},\,\mathrm{Pa\,s},\,\mathrm{Hz}$ | non-negative scalar or PSD 21-entry viscosity | mechanical damping model (default zero) | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].damping` |
| `Elasticity.thermal_bath` | `bool` | `False` | $1$ | boolean; nonzero damping required when `True` | enable Langevin thermal phonon bath | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].thermal_bath_enabled` |
| `ElasticMaterial.name` | `str` | `required` | $1$ | non-empty | legacy v1 elastic material identifier | FDM/FEM CPU/GPU: legacy Mode 1 IR | `elastic_materials[].name` |
| `ElasticMaterial.C11` | `float` | `required` | $\mathrm{Pa}$ | finite and positive | legacy v1 cubic stiffness $C_{11}$ | FDM/FEM CPU/GPU: legacy Mode 1 IR | `elastic_materials[].c11` |
| `ElasticMaterial.C12` | `float` | `required` | $\mathrm{Pa}$ | finite and positive | legacy v1 cubic stiffness $C_{12}$ | FDM/FEM CPU/GPU: legacy Mode 1 IR | `elastic_materials[].c12` |
| `ElasticMaterial.C44` | `float` | `required` | $\mathrm{Pa}$ | finite and positive | legacy v1 cubic shear stiffness $C_{44}$ | FDM/FEM CPU/GPU: legacy Mode 1 IR | `elastic_materials[].c44` |
| `ElasticMaterial.rho` | `float` | `required` | $\mathrm{kg}\,\mathrm{m}^{-3}$ | finite and positive | legacy v1 mass density | FDM/FEM CPU/GPU: legacy Mode 1 IR | `elastic_materials[].density` |
| `ElasticMaterial.eta_mech` | `float \| None` | `None` | $\mathrm{s^{-1}}$ when lowered to v2 | finite and non-negative when supplied | legacy damping slot mapped to mass-proportional drag in v2 | FDM/FEM CPU/GPU: legacy Mode 1 IR | `elastic_materials[].mechanical_damping` |
| `ElasticBody.name` | `str` | `required` | $1$ | non-empty | legacy v1 elastic body identifier | FDM/FEM CPU/GPU: legacy Mode 1 IR | `elastic_bodies[].name` |
| `ElasticBody.geometry` | `Geometry` | `required` | $1$ | typed geometry object | legacy v1 solid geometry | FDM/FEM CPU/GPU: legacy Mode 1 IR | `elastic_bodies[].geometry` |
| `ElasticBody.elastic_material` | `ElasticMaterial` | `required` | $1$ | `ElasticMaterial` instance | legacy v1 elastic material link | FDM/FEM CPU/GPU: legacy Mode 1 IR | `elastic_bodies[].elastic_material` |

For `hexagonal`, `trigonal_3m`, `tetragonal_4mmm`, and `orthorhombic` symmetries, pass the
matching Voigt subset (`C13`, `C14`, `C22`, `C23`, `C33`, `C55`, `C66`); call
`elasticity.absorbing_boundary(total_width=..., ramp_width=..., target_reflection=...)` to attach a
volumetric acoustic sponge layer.

### Stage-first example

```python
# %% Stage-first elastic bilayer (YIG film on GGG substrate)
import fullmag as fm

study = fm.study("elastic_bilayer_api_example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(10e-9, 10e-9, 10e-9)

ggg = study.solid(
    fm.Box(200e-9, 40e-9, 80e-9).translate((0.0, 0.0, -40e-9)),
    name="GGG_substrate",
    object_id="ggg",
)
ggg.elasticity = fm.Elasticity(
    symmetry="cubic",
    rho=7080.0,
    C11=285.7e9,
    C12=114.9e9,
    C44=90.2e9,
    damping=fm.KelvinVoigtDamping.from_fQ(fQ_longitudinal=1.0e14, fQ_transverse=5.0e13),
)
ggg.mechanical_bc.clamped(faces=("z-",))

yig = study.geometry(
    fm.Box(200e-9, 40e-9, 40e-9).translate((0.0, 0.0, 20e-9)),
    name="YIG_film",
    object_id="yig",
)
yig.Ms = 140.0e3
yig.Aex = 3.7e-12
yig.alpha = 0.001
yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
yig.elasticity = fm.Elasticity(
    symmetry="cubic",
    rho=5170.0,
    C11=269.0e9,
    C12=107.7e9,
    C44=76.4e9,
    crystal_axes=fm.CrystalOrientation.miller(x=(1, -1, 0), z=(1, 1, 1)),
)
study.stages.add_relax(
    stage_id="eq",
    algorithm="projected_gradient_bb",
    mechanics="quasistatic",
    elastic_rtol=1.0e-10,
)

# %% Inspect lowered Elasticity module IR
mod_ir = yig.elasticity.to_module_ir("yig")
assert mod_ir["density_kg_m3"] == 5170.0
assert mod_ir["stiffness"]["symmetry"] == "cubic"
assert len(mod_ir["crystal_rotation_so3"]) == 3
```

(python-api-materials-elastic-materials-problem-ir)=
## ProblemIR

- `Elasticity.to_module_ir(object_id)` emits an `ObjectElasticityModuleIR` record under
  `elasticity_modules[]` containing `id`, `object_id`, `density_kg_m3`, `stiffness`, `damping`,
  `thermal_bath_enabled`, and optional `crystal_rotation_so3` and `absorbing_boundary`.
- Isotropic elasticity lowers to exact Lamé constants (`lambda_pa`, `mu_pa`) for bit-exact
  round-trips; `KelvinVoigtDamping.from_fQ(...)` materializes its 21-entry PSD viscosity tensor
  against the object's stiffness matrix.
- Legacy `ElasticMaterial.to_ir()` and `ElasticBody.to_ir()` emit `elastic_materials[]` and
  `elastic_bodies[]` records for Mode 1 compatibility.

(python-api-materials-elastic-materials-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

- **Requested intent** preserves crystal symmetry, stiffness constants, density, crystal rotation,
  damping model, and absorbing-layer settings in `ProblemIR` independently of **resolved execution**.
- **Validation errors** reject non-Born-SPD stiffness matrices, invalid `SO(3)` rotation matrices,
  indefinite viscosity tensors, incompatible constant sets, or negative density before planning.
- **Unsupported combinations** (such as `thermal_bath=True` with zero damping, `Tet4` with
  $\nu_{\mathrm{eff}} \ge 0.48$, $\nu_{\mathrm{eff}} \ge 0.499$, or `Float32` FEM/spectral
  mechanics) fail closed at planning without silent substitution.

(python-api-materials-elastic-materials-discrete-realization)=
## Discrete realization

| Solver | Device | Elastic material & solid support | Qualification boundary |
|---|---|---|---|
| FDM | CPU | Full 7-class `Elasticity`, Bond rotation, Virieux / 4-grid Lebedev / `IMEX-z`, `elastic_only` | Validated in FP64 (`G1`–`G8` + pure-phonon suite) |
| FDM | GPU | CUDA 3.5D ping-pong Virieux / `IMEX-z`, `cuDSS` / `GMG` / `SpectralZThomasPCG`, `elastic_only` | Validated in FP64 on RTX 4080 SUPER (parity $< 10^{-14}$) |
| FEM | CPU | Conforming `SubMesh`/`ParSubMesh`, `Tet4` / `Prism6` (`MITC6+EAS-1`) / `Tet10` ($\bar{\mathbf{B}}$), `elastic_only` | Validated in FP64 (`G1`–`G8` + 4-rank MPI `G8`) |
| FEM | GPU | `GpuElasticCudssSolver` Frozen-Factor PCG, `libCEED` PA + `Hypre 3.1.0` `BoomerAMG`, `elastic_only` | Validated in FP64 on RTX 4080 SUPER (parity $< 10^{-14}$) |

(python-api-materials-elastic-materials-implementation-mapping)=
## Implementation mapping

Python authoring and IR lowering live in `packages/fullmag-py/src/fullmag/model/mechanics.py`
(`class Elasticity`, `class CrystalOrientation`, damping classes, `class ElasticMaterial`,
`class ElasticBody`) and `packages/fullmag-py/src/fullmag/world.py` (`class SolidHandle`).
Rust IR records live in `crates/fullmag-ir/src/mechanics.rs` (`ObjectElasticityModuleIR`,
`StiffnessTensorIR`).

(python-api-materials-elastic-materials-validation)=
## Validation

Authoring and Born/Bond round-trip checks are verified in `packages/fullmag-py/tests/` alongside
end-to-end physics verification in `examples/validation/magnetoelastic_g1_variational_fd.py`
through `magnetoelastic_g8_four_lane_parity.py` and
`examples/validation/test_task15b_pure_phonon_elastic_only.py`.

(python-api-materials-elastic-materials-limitations)=
## Limitations and Control Room

Elastic constants are temperature-independent and linear (small strain). Check
{doc}`/frontend/capability-register` for current Control Room inspector coverage; all 7 symmetry
classes and crystal rotations can always be authored directly in Python.

(python-api-materials-elastic-materials-scientific-bibliography)=
## Scientific bibliography

- M. Born and K. Huang, *Dynamical Theory of Crystal Lattices*, Oxford University Press (1954).
- B. A. Auld, *Acoustic Fields and Waves in Solids*, Vols. 1–2, Wiley-Interscience (1973).
- L. D. Landau and E. M. Lifshitz, *Theory of Elasticity*, 3rd ed., Pergamon / Elsevier,
  [doi:10.1016/C2013-0-03754-0](https://doi.org/10.1016/C2013-0-03754-0).

(python-api-materials-elastic-materials-source-code-index)=
## Source code index

| Source path | Symbol | Responsibility |
|---|---|---|
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class Elasticity` | 7-class Born-validated elasticity module constructor and IR lowering |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class CrystalOrientation` | $SO(3)$ crystal orientation and Miller-index constructor |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class KelvinVoigtDamping` | anisotropic viscosity and congruent SPD `from_fQ` damping model |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class ElasticMaterial` | legacy v1 cubic elastic material constructor and IR lowering |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class ElasticBody` | legacy v1 elastic body binding geometry and `ElasticMaterial` |
| `packages/fullmag-py/src/fullmag/world.py` | `class SolidHandle` | non-magnetic solid handle (`study.solid(...)`) |
| `crates/fullmag-ir/src/mechanics.rs` | `ObjectElasticityModuleIR` | canonical Rust IR record for per-object elasticity |
