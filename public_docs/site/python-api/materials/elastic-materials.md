---
title: Elastic Materials
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-12-04
reviewed_revision: 8611d4a8d2a3dc621d78972768f767e5c9398648
---

# Elastic materials

(public-docs-python-api-materials-elastic-materials)=
(python-api-materials-elastic-materials-problem-statement)=
## Problem statement

An elastic material specifies how a solid responds to deformation. Assign `fm.ElasticMaterial` to a nonmagnetic solid, or attach `fm.Elasticity` to a magnetic or nonmagnetic body. The material supports crystal symmetry, orientation and damping. The built-in substrate entries can be assigned through `solid.material`.

- `fm.ElasticMaterial` is the first-class `elastic_solid` material class
  (`material_class == "elastic_solid"`). It preserves full v1 cubic positional/keyword signature
  compatibility (`name, C11, C12, C44, rho, eta_mech=None`) while supporting all seven v2 crystal
  symmetries, Young's modulus / Poisson's ratio (`E`, `nu`), crystal orientation, mechanical
  damping models, thermal-bath coupling, acoustic absorbing layers, or wrapping an existing
  `fm.Elasticity` module. Assign it directly via `solid.material = ...` or pass it to
  `fm.NonMagneticSolid(..., material=...)` and `fm.MagnetoelasticMaterial(..., elasticity=...)`.
- `fm.Elasticity` is the per-object elasticity module attached directly via `body.elasticity = ...`
  on either a `MagnetHandle` or a `SolidHandle`.
- Verified built-in `elastic_solid` substrates (`ggg`, `sio2`, `silicon`, `aluminum`, `yz_linbo3`)
  are available read-only under `fm.materials.<key>.v1` (see {doc}`index`) and assign directly to
  `solid.material`. For legacy Mode 1 prescribed-strain scripts, `fm.ElasticBody` remains supported.

(python-api-materials-elastic-materials-governing-equations)=
## Governing equations

Hooke's law relates stress and engineering-Voigt strain through the stiffness matrix $`mathbf C_V$. The elastic energy density is $w_{`mathrm{el}}=`tfrac12(`boldsymbol{`varepsilon}^{`mathrm{eng}})^`top `mathbf C_V`boldsymbol{`varepsilon}^{`mathrm{eng}}$. The factor of one half comes from the linear increase of stress with strain. If the crystal is rotated by $`mathbf R$, the Bond matrix transforms the stiffness into the laboratory frame as $`mathbf C_V^{`mathrm{lab}}=`mathbf M_`sigma(`mathbf R)`mathbf C_V^{`mathrm{cryst}}`mathbf M_`sigma^`top(`mathbf R)$. Density enters the equation of motion separately. See {doc}`../../physics/interactions/magnetoelastic/index` for the symmetry matrices, stability conditions and damping conventions.

(python-api-materials-elastic-materials-symbols-and-si-units)=
## Symbols and SI units

- Elastic stiffness entries (`C11`..`C66`, `E`, `voigt_21`) use pascals ($\mathrm{Pa}$).
- Mass density `rho` uses $\mathrm{kg}\,\mathrm{m}^{-3}$.
- Poisson's ratio `nu`, crystal rotation matrix entries, `symmetry`, `material_class`, and
  `thermal_bath` are dimensionless ($1$).
- Damping parameters use $\mathrm{s^{-1}}$ (`eta_mech`, `MassProportionalDamping.eta_m_per_s`,
  `RayleighDamping.alpha_r_per_s`), $\mathrm{s}$ (`RayleighDamping.beta_r_s`), $\mathrm{Pa\,s}$
  (`KelvinVoigtDamping.viscosity_voigt_pa_s`), or $\mathrm{Hz}$
  (`fQ_longitudinal`, `fQ_transverse`).

(python-api-materials-elastic-materials-assumptions-and-validity)=
## Assumptions and validity

- `symmetry` must be one of `"isotropic"`, `"cubic"`, `"hexagonal"`, `"trigonal_3m"`,
  `"tetragonal_4mmm"`, `"orthorhombic"`, or `"anisotropic"` (also accepted as
  `"general_anisotropic"` on `ElasticMaterial`). When omitted on `ElasticMaterial`, symmetry is
  inferred cleanly from the supplied constants (`E`/`nu` $\to$ `"isotropic"`, `C14` $\to$
  `"trigonal_3m"`, etc., defaulting to `"cubic"`).
- `rho` must be strictly positive and finite. The assembled $6\times 6$ Voigt stiffness matrix is
  checked for strict positive definiteness (Born stability) via Cholesky factorization; incompatible
  or extra elastic constants raise `ValueError`.
- `crystal_axes` must be a `fm.CrystalOrientation` with $\lVert \mathbf{R}^\top \mathbf{R} - \mathbf{I} \rVert \le 10^{-12}$
  and $\det\mathbf{R} = +1$.
- Mechanical damping defaults to zero (`NoMechanicalDamping`). Supplying both `eta_mech` and
  `damping` on `ElasticMaterial`, or combining `elasticity=...` with raw stiffness kwargs, raises
  `ValueError`. Enabling `thermal_bath=True` requires nonzero mechanical damping at planning time.
- A `SolidHandle` returned by `study.solid(...)` accepts `.material` (`ElasticMaterial` or an
  `elastic_solid` `PublishedMaterialVersion`, which also populates `.elasticity`), `.elasticity`,
  `.mechanical_bc`, and `.mesh`, and rejects magnetic attributes (`Ms`, `Aex`, `m`,
  `magnetoelastic`) or non-`elastic_solid` materials fail-closed.
- `ElasticMaterial` is immutable after construction and provides `to_elasticity()`,
  `to_module_ir(object_id)`, `to_ir()`, `to_catalog_properties()`, and
  `ElasticMaterial.from_catalog_properties(name, properties)` (rejecting any non-elastic magnetic
  or magnetoelastic catalog keys).

(python-api-materials-elastic-materials-python-api)=
## Python API

### Constructors

- First-class `elastic_solid` material & solid objects:
  - `fm.ElasticMaterial(name, C11=None, C12=None, C44=None, rho=None, eta_mech=None, *, symmetry=None, E=None, nu=None, C13=None, C33=None, C14=None, C22=None, C23=None, C55=None, C66=None, voigt_21=None, crystal_axes=None, damping=None, thermal_bath=False, absorbing_boundary=None, elasticity=None)`
  - `study.solid(shape, *, name, object_id=None, geometry_name=None)` (returns `SolidHandle` with `.material` and `.elasticity`)
  - `fm.NonMagneticSolid(name, geometry, material=None, object_id=None, mesh=None)` (low-level $\Omega_{\mathrm{NM}}$ domain descriptor)
  - Built-in catalog substrates: `fm.materials.ggg.v1`, `fm.materials.sio2.v1`, `fm.materials.silicon.v1`, `fm.materials.aluminum.v1`, `fm.materials.yz_linbo3.v1`
- Elasticity module, orientation & damping:
  - `fm.Elasticity(*, symmetry, rho, C11=None, C12=None, C13=None, C14=None, C22=None, C23=None, C33=None, C44=None, C55=None, C66=None, E=None, nu=None, voigt_21=None, crystal_axes=None, damping=None, thermal_bath=False, absorbing_boundary=None)`
  - `fm.CrystalOrientation.miller(*, x, z)` / `fm.CrystalOrientation.from_matrix(matrix)`
  - Damping models: `fm.NoMechanicalDamping()`, `fm.MassProportionalDamping(eta_m_per_s)`,
    `fm.KelvinVoigtDamping(viscosity_voigt_pa_s)` / `fm.KelvinVoigtDamping.from_fQ(fQ_longitudinal=..., fQ_transverse=...)`,
    `fm.RayleighDamping(alpha_r_per_s=0.0, beta_r_s=0.0)` / `fm.RayleighDamping.from_Q_window(f1_hz=..., f2_hz=..., Q=...)`,
    `fm.CombinedMechanicalDamping(eta_m_per_s, viscosity_voigt_pa_s)`
- Legacy v1 Mode 1 wrapper:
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
| `ElasticMaterial.name` | `str` | `required` | $1$ | non-empty | `elastic_solid` material identifier | FDM/FEM CPU/GPU: validated (FP64) + legacy v1 IR | `elastic_materials[].name` |
| `ElasticMaterial.C11` | `float \| None` | `None` | $\mathrm{Pa}$ | finite positive; Born SPD when applicable | Voigt stiffness $C_{11}$ | FDM/FEM CPU/GPU: validated (FP64) + legacy v1 IR | `elasticity_modules[].stiffness.c11_pa` / `elastic_materials[].c11` |
| `ElasticMaterial.C12` | `float \| None` | `None` | $\mathrm{Pa}$ | Born SPD with sibling constants | Voigt stiffness $C_{12}$ | FDM/FEM CPU/GPU: validated (FP64) + legacy v1 IR | `elasticity_modules[].stiffness.c12_pa` / `elastic_materials[].c12` |
| `ElasticMaterial.C44` | `float \| None` | `None` | $\mathrm{Pa}$ | finite positive; Born SPD | Voigt shear stiffness $C_{44}$ | FDM/FEM CPU/GPU: validated (FP64) + legacy v1 IR | `elasticity_modules[].stiffness.c44_pa` / `elastic_materials[].c44` |
| `ElasticMaterial.rho` | `float \| None` | `None` | $\mathrm{kg}\,\mathrm{m}^{-3}$ | finite positive (unless `elasticity` supplied) | mass density | FDM/FEM CPU/GPU: validated (FP64) + legacy v1 IR | `elasticity_modules[].density_kg_m3` / `elastic_materials[].density` |
| `ElasticMaterial.eta_mech` | `float \| None` | `None` | $\mathrm{s}^{-1}$ | finite non-negative; mutually exclusive with `damping` | mass-proportional mechanical drag | FDM/FEM CPU/GPU: validated (FP64) + legacy v1 IR | `elasticity_modules[].damping` / `elastic_materials[].mechanical_damping` |
| `ElasticMaterial.symmetry` | `str \| None` | `None` | $1$ | one of 7 symmetries or inferred from constants | crystal symmetry class (`elastic_solid`) | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].stiffness.symmetry` |
| `ElasticMaterial.E` | `float \| None` | `None` | $\mathrm{Pa}$ | positive when isotropic with `nu` | Young's modulus | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].stiffness` |
| `ElasticMaterial.nu` | `float \| None` | `None` | $1$ | $-1 < \nu < 0.5$ when paired with `E` | Poisson's ratio | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].stiffness` |
| `ElasticMaterial.crystal_axes` | `CrystalOrientation \| None` | `None` | $1$ | proper rotation $R \in SO(3)$ | crystal-to-lab rotation matrix | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].crystal_rotation_so3` |
| `ElasticMaterial.damping` | `MechanicalDampingSpec \| None` | `None` | $\mathrm{s}^{-1},\,\mathrm{s},\,\mathrm{Pa\,s},\,\mathrm{Hz}$ | non-negative scalar or PSD viscosity; mutually exclusive with `eta_mech` | v2 mechanical damping model | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].damping` |
| `ElasticMaterial.thermal_bath` | `bool` | `False` | $1$ | boolean; nonzero damping required when `True` | enable Langevin thermal phonon bath | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].thermal_bath_enabled` |
| `ElasticMaterial.elasticity` | `Elasticity \| None` | `None` | $1$ | `Elasticity` instance; exclusive with raw kwargs | wrap existing validated `Elasticity` module | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[]` |
| `NonMagneticSolid.name` | `str` | `required` | $1$ | non-empty | non-magnetic solid domain identifier | FDM/FEM CPU/GPU: validated (FP64) | `solids[].name` |
| `NonMagneticSolid.geometry` | `Geometry` | `required` | $1$ | typed geometry object | solid domain geometry ($\Omega_{\mathrm{NM}}$) | FDM/FEM CPU/GPU: validated (FP64) | `solids[].geometry` |
| `NonMagneticSolid.material` | `ElasticMaterial \| None` | `None` | $1$ | `ElasticMaterial` or `None` (rejects magnetic materials) | attached `elastic_solid` material | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[]` |
| `ElasticBody.name` | `str` | `required` | $1$ | non-empty | legacy v1 elastic body identifier | FDM/FEM CPU/GPU: legacy Mode 1 IR | `elastic_bodies[].name` |
| `ElasticBody.geometry` | `Geometry` | `required` | $1$ | typed geometry object | legacy v1 solid geometry | FDM/FEM CPU/GPU: legacy Mode 1 IR | `elastic_bodies[].geometry` |
| `ElasticBody.elastic_material` | `ElasticMaterial` | `required` | $1$ | `ElasticMaterial` instance | legacy v1 elastic material link | FDM/FEM CPU/GPU: legacy Mode 1 IR | `elastic_bodies[].elastic_material` |

For `hexagonal`, `trigonal_3m`, `tetragonal_4mmm`, and `orthorhombic` symmetries, pass the
matching Voigt subset (`C13`, `C14`, `C22`, `C23`, `C33`, `C55`, `C66`); call
`elasticity.absorbing_boundary(total_width=..., ramp_width=..., target_reflection=...)` to attach a
volumetric acoustic sponge layer.

### Stage-first example

```python
# %% Stage-first elastic_solid assignment (built-in catalog + trigonal 3m ElasticMaterial)
import fullmag as fm

study = fm.study("elastic_bilayer_api_example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(10e-9, 10e-9, 10e-9)

# Option A: assign verified built-in elastic_solid substrate from fm.materials
ggg = study.solid(
    fm.Box(200e-9, 40e-9, 80e-9).translate((0.0, 0.0, -40e-9)),
    name="GGG_substrate",
    object_id="ggg",
)
ggg.material = fm.materials.ggg.v1
ggg.mechanical_bc.clamped(faces=("z-",))

# Option B: author a custom trigonal 3m ElasticMaterial (YZ-LiNbO3 constants)
linbo3 = fm.ElasticMaterial(
    "Custom_LiNbO3",
    symmetry="trigonal_3m",
    rho=4647.0,
    C11=203.0e9,
    C12=53.0e9,
    C13=75.0e9,
    C14=9.0e9,
    C33=245.0e9,
    C44=60.0e9,
    eta_mech=1.0e6,
)
spacer = study.solid(
    fm.Box(200e-9, 40e-9, 20e-9).translate((0.0, 0.0, 10e-9)),
    name="LiNbO3_spacer",
    object_id="spacer",
)
spacer.material = linbo3

yig = study.geometry(
    fm.Box(200e-9, 40e-9, 40e-9).translate((0.0, 0.0, 40e-9)),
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

# %% Inspect lowered Elasticity module IR and full catalog round-trip
mod_ir = spacer.elasticity.to_module_ir("spacer")
assert linbo3.material_class == "elastic_solid"
assert mod_ir["density_kg_m3"] == 4647.0
assert mod_ir["stiffness"]["symmetry"] == "trigonal3m"
reconstructed = fm.ElasticMaterial.from_catalog_properties(
    "Custom_LiNbO3", linbo3.to_catalog_properties()
)
assert reconstructed == linbo3

# Full v2 catalog round-trip: rotated orthorhombic solid with Akhiezer f*Q Kelvin-Voigt damping
ortho = fm.ElasticMaterial(
    "Rotated_Ortho",
    symmetry="orthorhombic",
    rho=4000.0,
    C11=220.0e9,
    C12=80.0e9,
    C13=70.0e9,
    C22=210.0e9,
    C23=75.0e9,
    C33=240.0e9,
    C44=65.0e9,
    C55=70.0e9,
    C66=68.0e9,
    crystal_axes=fm.CrystalOrientation.miller(x=(1, -1, 0), z=(1, 1, 1)),
    damping=fm.KelvinVoigtDamping.from_fQ(fQ_longitudinal=1.0e13, fQ_transverse=5.0e12),
)
assert fm.ElasticMaterial.from_catalog_properties(
    "Rotated_Ortho", ortho.to_catalog_properties()
) == ortho
```

(python-api-materials-elastic-materials-problem-ir)=
## ProblemIR

- `Elasticity.to_module_ir(object_id)` and `ElasticMaterial.to_module_ir(object_id)` emit an
  `ObjectElasticityModuleIR` record under `elasticity_modules[]` containing `id`, `object_id`,
  `density_kg_m3`, `stiffness`, `damping`, `thermal_bath_enabled`, and optional
  `crystal_rotation_so3` and `absorbing_boundary`.
- Isotropic elasticity lowers to exact Lamé constants (`lambda_pa`, `mu_pa`) for bit-exact
  round-trips; `KelvinVoigtDamping.from_fQ(...)` materializes its 21-entry PSD viscosity tensor
  against the object's stiffness matrix.
- `ElasticMaterial.to_catalog_properties()` emits the canonical `SceneMaterialSourceProperties`
  payload (`material_class="elastic_solid"`, null magnetic slots, SI density, all seven crystal
  symmetries including `c22_pa`/`c23_pa`/`c55_pa`/`c66_pa` and 21-constant `voigt_21_pa`,
  optional `crystal_rotation_so3`, and all five mechanical damping models via backward-compatible
  scalar `mechanical_damping_eta_m_per_s` or structured `mechanical_damping`) for lossless Material
  Library, OpenAPI v2, and Control Room interoperability.
- `ElasticMaterial.to_ir()` and `ElasticBody.to_ir()` remain available for legacy v1
  `elastic_materials[]` and `elastic_bodies[]` records.

(python-api-materials-elastic-materials-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

- **Requested intent** preserves material class (`elastic_solid`), crystal symmetry, stiffness
  constants, density, crystal rotation, damping model, and absorbing-layer settings in `ProblemIR`
  and `SceneMaterialSource` independently of **resolved execution**.
- **Validation errors** reject non-Born-SPD stiffness matrices, invalid `SO(3)` rotation matrices,
  indefinite viscosity tensors, incompatible constant sets, negative density, magnetic/coupling
  keys inside `ElasticMaterial.from_catalog_properties(...)`, or assigning magnetic materials to a
  `SolidHandle` / `NonMagneticSolid` before planning.
- **Near-incompressible elasticity ($\nu_{\mathrm{eff}} \ge 0.499$):** automatically activates
  mixed displacement–pressure ($u$–$p$) saddle-point formulations across all four lanes—Taylor–Hood
  $[H^1(P_2)]^3 \times H^1(P_1^{\mathrm{cont}})$ on FEM (`oneMKL PARDISO mtype=-2` / `MUMPS SYM=2`
  on CPU, `cuDSS` symmetric indefinite + 2-step iterative refinement on GPU) and staggered mixed
  $u$–$p$ on 3D Virieux FDM (`AL-Uzawa` / `PARDISO mtype=-2` / `cuDSS`), with native `"pressure"`
  ($\mathrm{Pa}$) snapshot export.
- **Unsupported combinations** (such as `thermal_bath=True` with zero damping, `Tet4` with
  $\nu_{\mathrm{eff}} \ge 0.48$, FDM `GeometricMg` or `SpectralZThomasPcg` at
  $\nu_{\mathrm{eff}} \ge 0.499$, FEM Taylor–Hood `P2/P1` paired with explicit `CentralDifference`,
  SPD `HypreBoomerAMG`, or coupled FEM frequency-domain spectral stages, or `Float32` FEM/spectral
  mechanics) fail closed at planning without silent substitution.

(python-api-materials-elastic-materials-discrete-realization)=
## Discrete realization

| Solver | Device | Elastic material & solid support | Qualification boundary |
|---|---|---|---|
| FDM | CPU | Full 7-class `Elasticity`/`ElasticMaterial`, Bond rotation, Virieux / 4-grid Lebedev / `IMEX-z`, staggered mixed $u$–$p$ ($\nu_{\mathrm{eff}} \ge 0.499$), `elastic_only` | Validated in FP64 (`G1`–`G11` + pure-phonon suite) |
| FDM | GPU | CUDA 3.5D ping-pong Virieux / `IMEX-z`, `cuDSS` / `GMG` / `SpectralZThomasPCG`, staggered mixed $u$–$p$ `cuDSS` ($\nu_{\mathrm{eff}} \ge 0.499$), `elastic_only` | Validated in FP64 on RTX 4080 SUPER (`G1`–`G11`, parity $< 10^{-14}$) |
| FEM | CPU | Conforming `SubMesh`/`ParSubMesh`, `Tet4` / `Prism6` (`MITC6+EAS-1`) / `Tet10` ($\bar{\mathbf{B}}$) / Taylor–Hood `P2/P1` ($\nu_{\mathrm{eff}} \ge 0.499$), `elastic_only` | Validated in FP64 (`G1`–`G11` + 4-rank MPI `G8`) |
| FEM | GPU | `GpuElasticCudssSolver` Frozen-Factor PCG & symmetric indefinite Taylor–Hood `P2/P1` ($\nu_{\mathrm{eff}} \ge 0.499$, 2-step IR), `libCEED` PA + `Hypre 3.1.0` `BoomerAMG`, `elastic_only` | Validated in FP64 on RTX 4080 SUPER (`G1`–`G11`, parity $< 10^{-12}$) |

(python-api-materials-elastic-materials-implementation-mapping)=
## Implementation mapping

Python authoring and IR lowering live in `packages/fullmag-py/src/fullmag/model/mechanics.py`
(`class Elasticity`, `class CrystalOrientation`, damping classes, `class ElasticMaterial`,
`class ElasticBody`), `packages/fullmag-py/src/fullmag/model/structure.py`
(`class NonMagneticSolid`), `packages/fullmag-py/src/fullmag/_material_versions.py`
(`class PublishedMaterialVersion`), and `packages/fullmag-py/src/fullmag/world.py`
(`class SolidHandle`). Rust IR and material-class validation live in
`crates/fullmag-ir/src/mechanics.rs` (`ObjectElasticityModuleIR`) and
`crates/fullmag-authoring/src/material_source.rs` (`MaterialClass`).

(python-api-materials-elastic-materials-validation)=
## Validation

Authoring, material-class enforcement, catalog round-trip, and Born/Bond checks are verified in
`packages/fullmag-py/tests/` alongside end-to-end physics verification in
`examples/validation/magnetoelastic_g1_variational_fd.py` through
`magnetoelastic_g11_taylor_hood.py` (including near-incompressible $\nu \in [0.499, 0.49999]$
Taylor–Hood `P2/P1` and staggered FDM mixed $u$–$p$ locking immunity in `G11`, `30/30` PASS) and
`examples/validation/test_task15b_pure_phonon_elastic_only.py`.

(python-api-materials-elastic-materials-limitations)=
## Limitations and Control Room

- **Control Room support:** `MaterialLibraryDialog` and `ObjectMaterialInspectorPanel` support
  `elastic_solid` (and `magnetoelastic`) authoring for non-magnetic solid (`role == "solid"`) and
  magnetic objects across **all seven elastic crystal symmetries** (`isotropic`, `cubic`,
  `hexagonal`, `trigonal_3m`, `tetragonal_4mmm`, `orthorhombic`, and general 21-constant
  `anisotropic` via `Voigt21MatrixEditor`), **crystal orientation rotations**
  (`CrystalOrientationEditor` with Miller-index `(x, z)` constructor, standard crystal presets,
  Gram–Schmidt orthonormalization, and live $\lVert \mathbf{R}^\top\mathbf{R} - \mathbf{I} \rVert_{\max} \le 10^{-12}$ /
  $\det\mathbf{R} = +1$ verification), and **all five v2 mechanical damping models**
  (`MechanicalDampingEditor` covering `none`, `mass_proportional` $\eta_m$ in $\mathrm{s^{-1}}$,
  `kelvin_voigt` direct 21-entry viscosity tensor or Akhiezer `from_fQ` $fQ_L, fQ_T$, `rayleigh`
  $\alpha_R, \beta_R$ with inline `from_Q_window` calculator, and `combined` $\eta_m$ + Voigt-21
  viscosity), backed by exact $6\times 6$ FP64 Cholesky Born positive-definiteness checks,
  $6\times 6$ cyclic Jacobi viscosity PSD verification, the five verified built-in substrates
  (`GGG`, `SiO2`, `Silicon`, `Aluminum`, `YZ-LiNbO3`), mechanical header facts ($\rho$, symmetry,
  $E$ / $C_{11}$, $v_L$), and role-filtered assignment. See
  {doc}`/frontend/inspectors/objects-and-materials` and {doc}`/frontend/capability-register`.
- **Python-only surfaces:** Volumetric acoustic absorbing layers
  (`elasticity.absorbing_boundary(...)`) and Langevin phonon `thermal_bath` remain `Python-only`.
  Elastic constants are temperature-independent and linear (small strain).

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
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class RayleighDamping` | proportional Rayleigh damping (`alpha_r_per_s`, `beta_r_s`) and `from_Q_window` constructor |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class CombinedMechanicalDamping` | combined mass-proportional and Kelvin–Voigt viscous damping model |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class ElasticMaterial` | first-class v1+v2 `elastic_solid` material constructor, catalog round-trip, and IR lowering |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class ElasticBody` | legacy v1 elastic body binding geometry and `ElasticMaterial` |
| `packages/fullmag-py/src/fullmag/model/structure.py` | `class NonMagneticSolid` | non-magnetic elastic solid domain descriptor ($\Omega_{\mathrm{NM}}$) |
| `packages/fullmag-py/src/fullmag/_material_versions.py` | `class PublishedMaterialVersion` | read-only catalog material version and built-in 10-material SI library |
| `packages/fullmag-py/src/fullmag/world.py` | `class SolidHandle` | non-magnetic solid handle (`study.solid(...)`) with role-checked `.material` |
| `crates/fullmag-ir/src/mechanics.rs` | `ObjectElasticityModuleIR` | canonical Rust IR record for per-object elasticity |
| `crates/fullmag-authoring/src/material_source.rs` | `MaterialClass` | canonical material-class enum and Born/domain validation across Rust and API v2 |
| `crates/fullmag-authoring/src/material_source.rs` | `MaterialElasticSymmetry` | 7-symmetry catalog elastic enum with Cholesky Born SPD and IR lowering |
