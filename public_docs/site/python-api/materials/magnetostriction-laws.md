---
title: Magnetostriction Laws
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-12-04
reviewed_revision: 8611d4a8d2a3dc621d78972768f767e5c9398648
---

# Magnetostriction laws

(public-docs-python-api-materials-magnetostriction-laws)=
(python-api-materials-magnetostriction-laws-problem-statement)=
## Problem statement

Magnetostriction couples the magnetization of a ferromagnet to lattice strain. Assign `fm.MagnetoelasticMaterial` to configure magnetic, elastic and coupling properties together. To add the coupling to an existing magnet, set `film.magnetoelastic = fm.MagnetoelasticCoupling(...)`. The coupling supports cubic, isotropic and hexagonal laws and distinguishes stress-free from clamped anisotropy. `fm.MagnetostrictionLaw` remains available for legacy prescribed-strain scripts.

- `fm.MagnetoelasticMaterial` is the first-class coupled material class
  (`material_class == "magnetoelastic"`), uniting magnetic (`Material`), elastic (`Elasticity` /
  `ElasticMaterial`), and magnetoelastic coupling (`MagnetoelasticCoupling`) parameters under one
  immutable, Born-validated value object. Assign it directly via `film.material = ...` (or assign a
  built-in `magnetoelastic` entry such as `fm.materials.yig.v1`, `fm.materials.nickel.v1`,
  `fm.materials.cofeb.v1`, `fm.materials.permalloy.v1`, or `fm.materials.iron.v1`) to atomically
  configure `Ms`, `Aex`, `alpha`, anisotropy/DMI, `.elasticity`, and `.magnetoelastic`.
- `fm.MagnetoelasticCoupling` attaches a standalone bidirectional coupling law directly to a
  ferromagnetic object (`film.magnetoelastic = fm.MagnetoelasticCoupling(...)`). It supports cubic,
  isotropic, and four-constant hexagonal symmetry, optional `(lambda_100, lambda_111)` conversion,
  Melcher rotational coupling, and explicit `stress_free` vs. `clamped` anisotropy conventions. For
  legacy Mode 1 prescribed-strain scripts, `fm.MagnetostrictionLaw` remains available.

(python-api-materials-magnetostriction-laws-governing-equations)=
## Governing equations

In bidirectional mode, the energy density $w_{\mathrm{mel}}(\tilde{\mathbf m},\tilde{\boldsymbol{\varepsilon}})$ depends on magnetization and strain in the crystal frame. The tilde marks quantities in that frame. The cubic law below removes the direction-independent part of the strain coupling.

- **Cubic (`"cubic"`):** $w_{\mathrm{mel}} = B_1\sum_i \tilde{\varepsilon}_{ii}(\tilde{m}_i^2 - \tfrac{1}{3}) + 2B_2(\tilde{\varepsilon}_{12}\tilde{m}_1\tilde{m}_2 + \tilde{\varepsilon}_{13}\tilde{m}_1\tilde{m}_3 + \tilde{\varepsilon}_{23}\tilde{m}_2\tilde{m}_3)$,
  with $B_1 = -\tfrac{3}{2}\lambda_{100}(C_{11} - C_{12})$ and $B_2 = -3\lambda_{111}C_{44}$.
- **Isotropic (`"isotropic"`):** $B_1 = B_2 = -3\lambda_s \mu$ (for isotropic elasticity).
- **Hexagonal (`"hexagonal"`):** four constants $(B_1, B_2, B_3, B_4)$ matching FullMag's
  basal/axial convention.

The diagonal strain terms couple to the squared components of magnetization. The off-diagonal terms couple to pairs of components. For cubic elasticity, the expressions for $B_1$ and $B_2$ convert the measured magnetostriction constants into energy-density coefficients. In the isotropic case, $\mu$ is the shear modulus.

Setting `include_rotation=True` adds Melcher's $\mathcal{O}(\omega^2)$ rotational energy and
antisymmetric rotational stress $\boldsymbol{\sigma}^{\mathrm{rot}}$. Setting
`include_barnett_field=True` (alias `include_barnett_gyromagnetic=True`) enables inertial-frame
Barnett / Einstein–de Haas gyromagnetic coupling via rotationally invariant Gilbert dissipation
$\mathcal{R}_{\mathrm{Gilbert}}^{\mathrm{rot}}$ ($\mathbf{H}_{\mathrm{Barnett}} = -\boldsymbol{\Omega}/\gamma_0$,
$\boldsymbol{\Omega} = \frac{1}{2}\nabla\times\dot{\mathbf{u}}$) and the reciprocal antisymmetric
stress $\boldsymbol{\sigma}^{\mathrm{EdH,diss}}$, conserving total angular momentum
$\mathbf{L}_{\mathrm{lat}} + \mathbf{S}_{\mathrm{spin}}$. Setting `include_shape_rotation=True`
with unit film normal `shape_normal` (default `(0.0, 0.0, 1.0)`) enables Nanson $\mathcal{O}(\lVert\mathbf{s}\rVert^2)$
surface-tilt shape-anisotropy coupling. Full derivations and anisotropy renormalization
$\Delta K_{c1}^{\mathrm{ms}}$ are documented in {doc}`../../physics/interactions/magnetoelastic/index`.

(python-api-materials-magnetostriction-laws-symbols-and-si-units)=
## Symbols and SI units

- Coupling constants `B1`, `B2`, `B3`, `B4` use pascals ($\mathrm{Pa} = \mathrm{J\,m^{-3}}$).
- Saturation magnetostrictions `lambda_100`, `lambda_111`, and `lambda_s` are dimensionless ($1$).
- On `MagnetoelasticMaterial`, magnetic constants use $\mathrm{A\,m^{-1}}$ (`Ms`),
  $\mathrm{J\,m^{-1}}$ (`A` / `Aex`), $\mathrm{J\,m^{-3}}$ (`Ku1`..`Kc3`), $\mathrm{J\,m^{-2}}$
  (`Dind`, `Dbulk`), and dimensionless Gilbert damping `alpha` ($1$); elastic constants use
  $\mathrm{kg\,m^{-3}}$ (`rho`), $\mathrm{Pa}$ (`E`, `C11`..`C66`, `voigt_21`), and
  $\mathrm{s}^{-1}$ (`eta_mech`).
- `name`, `kind`, `magnetoelastic_kind`, `anisotropy_reference`, `material_class`, and boolean
  flags are dimensionless ($1$).

(python-api-materials-magnetostriction-laws-assumptions-and-validity)=
## Assumptions and validity

- `kind` / `magnetoelastic_kind` must be `"cubic"`, `"isotropic"`, or `"hexagonal"`.
- `"cubic"` requires `(B1, B2)` or `(lambda_100, lambda_111)` (or one from each pair, never both
  `B1` and `lambda_100`). Supplying `lambda_100` or `lambda_111` requires an attached cubic or
  isotropic `.elasticity` module on the same ferromagnet during IR lowering.
- `"isotropic"` accepts only `lambda_s`; `"hexagonal"` requires all four of `B1`, `B2`, `B3`, `B4`.
- `anisotropy_reference` must be `"stress_free"` (default) or `"clamped"`.
- `MagnetoelasticMaterial` supports either structured composition `(magnetic, elasticity, coupling)`
  or flat SI keyword arguments—never mixed in one call. It eagerly validates Born
  positive-definiteness of the stiffness tensor and cross-domain elastic/coupling compatibility
  (for example, isotropic `lambda_s` paired with isotropic/cubic elasticity or `(lambda_100, lambda_111)`
  with cubic/isotropic elasticity) at construction time.
- `include_barnett_field` and `include_barnett_gyromagnetic` are exact boolean aliases (defaulting
  to `False` when both are `None`); passing conflicting values raises `ValueError`. Barnett /
  Einstein–de Haas coupling vanishes identically in quasistatics ($\dot{\mathbf{u}} = \mathbf{0}$)
  and is validated across time-domain and frequency-domain $(k,\omega)$ stages on all four lanes.
- `include_shape_rotation=True` uses unit-normalized `shape_normal` (must be a finite non-zero
  3-vector with $\lVert\mathbf{n}_0\rVert_2 > 10^{-12}$, default `(0.0, 0.0, 1.0)`). On FDM grids,
  requesting a non-in-plane `shape_normal` ($|n_{0,z}| > 10^{-12}$) requires 3D vertical thickness
  $N_z \ge 2$ (`PlaneStress2D` monolayer layouts fail closed).

(python-api-materials-magnetostriction-laws-python-api)=
## Python API

### Constructors

- First-class coupled material (`material_class == "magnetoelastic"`):
  - Composed form: `fm.MagnetoelasticMaterial(name, *, magnetic, elasticity, coupling)`
  - Flat SI form: `fm.MagnetoelasticMaterial(name, *, Ms, A=None, Aex=None, alpha, symmetry=None, rho, E=None, nu=None, C11=None, C12=None, C44=None, ..., magnetoelastic_kind=None, B1=None, B2=None, B3=None, B4=None, lambda_s=None, lambda_100=None, lambda_111=None, anisotropy_reference=None, include_rotation=None, include_shape_rotation=None, include_barnett_field=None, include_barnett_gyromagnetic=None, shape_normal=None)`
  - Accessors & converters: `.magnetic`, `.elasticity`, `.coupling`, `.to_magnetic_material()`,
    `.to_elasticity()`, `.to_coupling()`, `.to_ir()`, `.to_catalog_properties()`,
    `MagnetoelasticMaterial.from_catalog_properties(name, properties)`
  - Verified built-in catalog entries: `fm.materials.yig.v1`, `fm.materials.nickel.v1`,
    `fm.materials.cofeb.v1`, `fm.materials.permalloy.v1`, `fm.materials.iron.v1` (see {doc}`index`)
- Standalone coupling law:
  - Primary v2 API:
    `fm.MagnetoelasticCoupling(*, kind="cubic", name=None, B1=None, B2=None, B3=None, B4=None, lambda_100=None, lambda_111=None, lambda_s=None, include_rotation=True, include_shape_rotation=False, include_barnett_field=None, include_barnett_gyromagnetic=None, shape_normal=(0.0, 0.0, 1.0), anisotropy_reference="stress_free")`
  - Legacy v1 API:
    `fm.MagnetostrictionLaw(name, kind="cubic", B1=None, B2=None, B3=None, B4=None, lambda_s=None)`

### Parameters

| Python name | Type | Default | SI unit | Validation | Meaning | FEM/FDM CPU/GPU support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `MagnetoelasticMaterial.name` | `str` | `required` | $1$ | non-empty | `magnetoelastic` material identifier | FDM/FEM CPU/GPU: validated (FP64) | `materials[].name` |
| `MagnetoelasticMaterial.magnetic` | `Material \| None` | `None` | $1$ | required in composed form; exclusive with flat kwargs | ferromagnetic constitutive record | FDM/FEM CPU/GPU: validated (FP64) | `materials[]` |
| `MagnetoelasticMaterial.elasticity` | `Elasticity \| ElasticMaterial \| None` | `None` | $1$ | required in composed form; Born SPD | elastic constitutive record | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[]` |
| `MagnetoelasticMaterial.coupling` | `MagnetoelasticCoupling \| None` | `None` | $1$ | required in composed form; symmetry-compatible with `elasticity` | magnetoelastic coupling law | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[]` |
| `MagnetoelasticMaterial.Ms` | `float \| None` | `None` | $\mathrm{A\,m^{-1}}$ | positive finite in flat form | saturation magnetization $M_s$ | FDM/FEM CPU/GPU: validated (FP64) | `materials[].saturation_magnetisation` |
| `MagnetoelasticMaterial.A` | `float \| None` | `None` | $\mathrm{J\,m^{-1}}$ | positive finite (or via `Aex`, never conflicting) | exchange stiffness $A_{\mathrm{ex}}$ | FDM/FEM CPU/GPU: validated (FP64) | `materials[].exchange_stiffness` |
| `MagnetoelasticMaterial.alpha` | `float \| None` | `None` | $1$ | finite non-negative in flat form | Gilbert damping $\alpha$ | FDM/FEM CPU/GPU: validated (FP64) | `materials[].damping` |
| `MagnetoelasticMaterial.symmetry` | `str \| None` | `None` | $1$ | one of 7 symmetries or inferred from elastic constants | elastic crystal symmetry | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].stiffness.symmetry` |
| `MagnetoelasticMaterial.rho` | `float \| None` | `None` | $\mathrm{kg\,m^{-3}}$ | positive finite in flat form | mass density $\rho$ | FDM/FEM CPU/GPU: validated (FP64) | `elasticity_modules[].density_kg_m3` |
| `MagnetoelasticMaterial.magnetoelastic_kind` | `str \| None` | `None` | $1$ | `"cubic"`, `"isotropic"`, `"hexagonal"`, or inferred | magnetostriction symmetry family | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.kind` |
| `MagnetoelasticMaterial.B1` | `float \| None` | `None` | $\mathrm{Pa}$ | finite; cubic/hexagonal | first magnetoelastic constant $B_1$ | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b1` |
| `MagnetoelasticMaterial.B2` | `float \| None` | `None` | $\mathrm{Pa}$ | finite; cubic/hexagonal | second magnetoelastic constant $B_2$ | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b2` |
| `MagnetoelasticMaterial.lambda_s` | `float \| None` | `None` | $1$ | finite; isotropic coupling | isotropic saturation magnetostriction $\lambda_s$ | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.lambda_s` |
| `MagnetoelasticMaterial.anisotropy_reference` | `str \| None` | `"stress_free"` | $1$ | `"stress_free"` or `"clamped"` | reference state for $K_{c1}$ renormalization | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].anisotropy_reference` |
| `MagnetoelasticMaterial.include_rotation` | `bool \| None` | `True` | $1$ | boolean | enable Melcher $\mathcal{O}(\omega^2)$ rotational coupling | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].include_lattice_rotation` |
| `MagnetoelasticMaterial.include_shape_rotation` | `bool \| None` | `None` | $1$ | boolean (defaults `False`) | enable Nanson $\mathcal{O}(\lVert\mathbf{s}\rVert^2)$ surface-tilt shape-anisotropy coupling | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].include_shape_rotation` |
| `MagnetoelasticMaterial.include_barnett_field` | `bool \| None` | `None` | $1$ | boolean alias for `include_barnett_gyromagnetic` (defaults `False`) | enable Barnett gyromagnetic & Einstein–de Haas coupling | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].include_barnett_gyromagnetic` |
| `MagnetoelasticMaterial.include_barnett_gyromagnetic` | `bool \| None` | `None` | $1$ | boolean alias for `include_barnett_field` (defaults `False`) | enable Barnett gyromagnetic & Einstein–de Haas coupling | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].include_barnett_gyromagnetic` |
| `MagnetoelasticMaterial.shape_normal` | `Sequence[float] \| None` | `None` | $1$ | finite non-zero 3-vector ($\lVert\mathbf{n}_0\rVert_2 > 10^{-12}$, unit-normalized) | reference thin-film surface normal $\hat{\mathbf{n}}_0$ for Nanson shape rotation | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].shape_normal` |
| `MagnetoelasticCoupling.kind` | `str` | `"cubic"` | $1$ | `"cubic"`, `"isotropic"`, or `"hexagonal"` | magnetostriction symmetry family | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.kind` |
| `MagnetoelasticCoupling.B1` | `float \| None` | `None` | $\mathrm{Pa}$ | finite; cubic (or via `lambda_100`) and hexagonal | first magnetoelastic constant $B_1$ | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b1` (cubic), `magnetoelastic_modules[].law.b1_pa` (hexagonal) |
| `MagnetoelasticCoupling.B2` | `float \| None` | `None` | $\mathrm{Pa}$ | finite; cubic (or via `lambda_111`) and hexagonal | second magnetoelastic constant $B_2$ | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b2` (cubic), `magnetoelastic_modules[].law.b2_pa` (hexagonal) |
| `MagnetoelasticCoupling.B3` | `float \| None` | `None` | $\mathrm{Pa}$ | finite; required for `"hexagonal"` | third hexagonal constant $B_3$ | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b3_pa` |
| `MagnetoelasticCoupling.B4` | `float \| None` | `None` | $\mathrm{Pa}$ | finite; required for `"hexagonal"` | fourth hexagonal shear constant $B_4$ | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b4_pa` |
| `MagnetoelasticCoupling.lambda_100` | `float \| None` | `None` | $1$ | finite; converted to `b1` via `.elasticity` | cubic $[100]$ saturation magnetostriction | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b1` |
| `MagnetoelasticCoupling.lambda_111` | `float \| None` | `None` | $1$ | finite; converted to `b2` via `.elasticity` | cubic $[111]$ saturation magnetostriction | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b2` |
| `MagnetoelasticCoupling.lambda_s` | `float \| None` | `None` | $1$ | finite; required for `"isotropic"` | isotropic saturation magnetostriction | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.lambda_s` |
| `MagnetoelasticCoupling.include_rotation` | `bool` | `True` | $1$ | boolean | enable Melcher $\mathcal{O}(\omega^2)$ rotational coupling | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].include_lattice_rotation` |
| `MagnetoelasticCoupling.include_shape_rotation` | `bool` | `False` | $1$ | boolean | enable Nanson $\mathcal{O}(\lVert\mathbf{s}\rVert^2)$ surface-tilt shape-anisotropy coupling | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].include_shape_rotation` |
| `MagnetoelasticCoupling.include_barnett_field` | `bool \| None` | `None` | $1$ | boolean alias for `include_barnett_gyromagnetic` (defaults `False`) | enable Barnett gyromagnetic & Einstein–de Haas coupling | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].include_barnett_gyromagnetic` |
| `MagnetoelasticCoupling.include_barnett_gyromagnetic` | `bool \| None` | `None` | $1$ | boolean alias for `include_barnett_field` (defaults `False`) | enable Barnett gyromagnetic & Einstein–de Haas coupling | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].include_barnett_gyromagnetic` |
| `MagnetoelasticCoupling.shape_normal` | `Sequence[float]` | `(0.0, 0.0, 1.0)` | $1$ | finite non-zero 3-vector ($\lVert\mathbf{n}_0\rVert_2 > 10^{-12}$, unit-normalized) | reference thin-film surface normal $\hat{\mathbf{n}}_0$ for Nanson shape rotation | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].shape_normal` |
| `MagnetoelasticCoupling.anisotropy_reference` | `str` | `"stress_free"` | $1$ | `"stress_free"` or `"clamped"` | reference state for $K_{c1}$ renormalization | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].anisotropy_reference` |
| `MagnetostrictionLaw.name` | `str` | `required` | $1$ | non-empty | legacy law identifier | FDM/FEM CPU/GPU: legacy Mode 1 IR | `name` |
| `MagnetostrictionLaw.kind` | `str` | `"cubic"` | $1$ | `"cubic"`, `"isotropic"`, or `"hexagonal"` | legacy law family | FDM/FEM CPU/GPU: legacy Mode 1 IR | `kind` |
| `MagnetostrictionLaw.B1` | `float \| None` | `None` | $\mathrm{Pa}$ | required finite for `"cubic"` and `"hexagonal"` | first magnetoelastic coefficient | FDM/FEM CPU/GPU: legacy Mode 1 IR | `b1` (cubic), `b1_pa` (hexagonal) |
| `MagnetostrictionLaw.B2` | `float \| None` | `None` | $\mathrm{Pa}$ | required finite for `"cubic"` and `"hexagonal"` | second magnetoelastic coefficient | FDM/FEM CPU/GPU: legacy Mode 1 IR | `b2` (cubic), `b2_pa` (hexagonal) |
| `MagnetostrictionLaw.lambda_s` | `float \| None` | `None` | $1$ | required finite for `"isotropic"` | isotropic saturation magnetostriction | FDM/FEM CPU/GPU: legacy Mode 1 IR | `lambda_s` |

### Stage-first example

```python
# %% Stage-first MagnetoelasticMaterial (flat SI form) and MagnetoelasticCoupling
import fullmag as fm

study = fm.study("magnetostriction_v2_example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(10e-9, 10e-9, 10e-9)

ni_mat = fm.MagnetoelasticMaterial(
    "Ni_custom",
    Ms=485.0e3,
    Aex=8.0e-12,
    alpha=0.03,
    symmetry="cubic",
    rho=8908.0,
    C11=254.0e9,
    C12=155.0e9,
    C44=122.0e9,
    lambda_100=-46.0e-6,
    lambda_111=-24.0e-6,
    include_rotation=True,
    anisotropy_reference="stress_free",
)

film = study.geometry(fm.Box(100e-9, 40e-9, 20e-9), name="Ni_film", object_id="ni")
film.material = ni_mat
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
study.stages.add_relax(
    stage_id="eq",
    algorithm="projected_gradient_bb",
    mechanics="quasistatic",
    elastic_rtol=1.0e-10,
)

# %% Verify lazy lambda -> (B1, B2) conversion, catalog round-trip, and hexagonal IR
cubic_ir = film.magnetoelastic.to_module_ir("ni", elasticity=film.elasticity)
hex_coupling = fm.MagnetoelasticCoupling(
    kind="hexagonal", B1=2.0e6, B2=-1.5e6, B3=3.0e6, B4=1.2e6
)
hex_ir = hex_coupling.to_module_ir("co")
assert ni_mat.material_class == "magnetoelastic"
assert abs(cubic_ir["law"]["b1"] - 6.831e6) < 1.0
assert hex_ir["law"]["b4_pa"] == 1.2e6
assert fm.MagnetoelasticMaterial.from_catalog_properties(
    "Ni_custom", ni_mat.to_catalog_properties()
).material_class == "magnetoelastic"
```

(python-api-materials-magnetostriction-laws-problem-ir)=
## ProblemIR

- Assigning a `MagnetoelasticMaterial` (or a `magnetoelastic` `PublishedMaterialVersion`) to a
  ferromagnet lowers its magnetic record into `materials[]`, its stiffness/density record into
  `elasticity_modules[]`, and its coupling law into `magnetoelastic_modules[]` atomically.
- `MagnetoelasticCoupling.to_module_ir(object_id, elasticity=...)` emits an
  `ObjectMagnetoelasticModuleIR` record under `magnetoelastic_modules[]` with `law`
  (`{"kind": "cubic", "name", "b1", "b2"}`, `{"kind": "isotropic", "name", "lambda_s"}`, or
  `{"kind": "hexagonal", "name", "b1_pa", "b2_pa", "b3_pa", "b4_pa"}`), `include_lattice_rotation`,
  `include_shape_rotation`, `include_barnett_gyromagnetic`, `shape_normal` (unit 3-vector), and
  `anisotropy_reference`.
- When Barnett/EdH coupling is active, snapshot schedules can additionally export the lattice
  vorticity rate `"omega_lat_dot"` ($\mathrm{rad\,s^{-1}}$) and the reciprocal antisymmetric
  Einstein–de Haas stress `"sigma_edh"` ($\mathrm{Pa}$).
- `MagnetoelasticMaterial.to_catalog_properties()` exports the combined SI magnetic, elastic, and
  magnetoelastic `SceneMaterialSourceProperties` record compatible with the Material Library and
  Control Room UI.
- Legacy `MagnetostrictionLaw.to_ir()` emits the standalone `law` dictionary directly.

(python-api-materials-magnetostriction-laws-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

- **Requested intent** preserves material class (`magnetoelastic`), symmetry kind, coupling
  constants, rotational, Barnett, and shape-rotation flags, unit `shape_normal`, and
  `anisotropy_reference` in `ProblemIR` and `SceneMaterialSource` independently of
  **resolved execution**.
- **Validation errors** reject unknown `kind` values, mixing composed and flat kwargs on
  `MagnetoelasticMaterial`, missing or conflicting parameters (such as setting both `B1` and
  `lambda_100`, conflicting `A` and `Aex`, or conflicting `include_barnett_field` and
  `include_barnett_gyromagnetic`), zero or non-finite `shape_normal`, non-Born-SPD stiffness
  matrices, non-finite numbers, or `(lambda_100, lambda_111)` without cubic/isotropic `.elasticity`.
- **Unsupported combinations** (such as `include_shape_rotation=True` with non-in-plane
  `shape_normal` on an FDM `PlaneStress2D` monolayer $N_z = 1$, assigning a
  `MagnetoelasticMaterial` to a non-magnetic `SolidHandle` / `NonMagneticSolid`, or attaching
  `.magnetoelastic` to a `SolidHandle`) fail closed at construction or planning.

(python-api-materials-magnetostriction-laws-discrete-realization)=
## Discrete realization

| Solver | Device | Magnetostriction law support | Qualification boundary |
|---|---|---|---|
| FDM | CPU | Cubic in legacy Mode 1. Cubic, isotropic, and hexagonal (`B1..B4`) with Melcher rotation, Barnett/EdH (`omega_lat_dot`, `sigma_edh`), and Nanson shape rotation in Mode 2 | Validated in FP64 (`G1`–`G11`) |
| FDM | GPU | Cubic in legacy Mode 1. Cubic, isotropic, and hexagonal (`B1..B4`) with Melcher rotation, Barnett/EdH (`omega_lat_dot`, `sigma_edh`), and Nanson shape rotation in Mode 2 | Validated in FP64 on RTX 4080 SUPER (`G1`–`G11`, parity $< 10^{-14}$) |
| FEM | CPU | Cubic in legacy Mode 1. Cubic, isotropic, and hexagonal (`B1..B4`) with Melcher rotation, Barnett/EdH (`omega_lat_dot`, `sigma_edh`), and Nanson shape rotation in Mode 2 | Validated in FP64 (`G1`–`G11` + 4-rank MPI `G8`) |
| FEM | GPU | Cubic in legacy Mode 1. Cubic, isotropic, and hexagonal (`B1..B4`) with Melcher rotation, Barnett/EdH (`omega_lat_dot`, `sigma_edh`), and Nanson shape rotation in Mode 2 | Validated in FP64 on RTX 4080 SUPER (`G1`–`G11`, parity $< 10^{-12}$) |

(python-api-materials-magnetostriction-laws-implementation-mapping)=
## Implementation mapping

Authoritative Python classes live in `packages/fullmag-py/src/fullmag/model/mechanics.py`
(`class MagnetoelasticMaterial`, `class MagnetoelasticCoupling`, `class MagnetostrictionLaw`) and
`packages/fullmag-py/src/fullmag/_material_versions.py` (`class PublishedMaterialVersion`),
lowering to `crates/fullmag-ir/src/mechanics.rs` (`ObjectMagnetoelasticModuleIR`,
`MagnetostrictionLawIR`) and validated against `MaterialClass` in
`crates/fullmag-authoring/src/material_source.rs`.

(python-api-materials-magnetostriction-laws-validation)=
## Validation

Unit tests cover `MagnetoelasticMaterial` composed/flat constructors, catalog round-trips,
cubic/isotropic/hexagonal validation, and lazy `lambda_100`/`lambda_111` lowering; variational
finite-difference derivatives across all symmetries (including `B4`-only perturbation and Melcher
rotation) are verified to $< 10^{-9}$ in
`examples/validation/magnetoelastic_g1_variational_fd.py`, `stress_free` vs. `clamped`
renormalization is verified in `examples/validation/magnetoelastic_g4_turov_shavrov_gap.py`,
Barnett/Einstein–de Haas conservation and $(k,\omega)$ cross-susceptibility are verified in
`examples/validation/magnetoelastic_g9_barnett_edh.py` (`20/20` PASS), and Nanson surface-tilt
shape-anisotropy variational consistency, Goldstone invariance, and chiral SAW rectification are
verified in `examples/validation/magnetoelastic_g10_shape_rotation.py` (`24/24` PASS).

(python-api-materials-magnetostriction-laws-limitations)=
## Limitations and Control Room

- **Control Room support:** `MaterialLibraryDialog` and `ObjectMaterialInspectorPanel` support
  `magnetoelastic` material authoring and assignment, including the five verified built-in entries
  (`Permalloy Ni80Fe20`, `CoFeB`, `YIG`, `Ni`, `Fe`), cubic/isotropic/hexagonal coupling laws,
  Melcher lattice rotation toggle, `stress_free` / `clamped` anisotropy reference, live Born
  stability checks, and atomic persistence of material, `elasticity_modules`,
  `magnetoelastic_modules`, and `physics_stack`. See
  {doc}`/frontend/inspectors/objects-and-materials` and {doc}`/frontend/capability-register`.
- **Physics scope:** Higher-order nonlinear strain terms beyond linear-in-strain /
  quadratic-in-$\mathbf{m}$ coupling are outside v2.0 scope.

(python-api-materials-magnetostriction-laws-scientific-bibliography)=
## Scientific bibliography

- C. Kittel, “Physical Theory of Ferromagnetic Domains,” *Reviews of Modern Physics* **21**(4),
  541–583 (1949), [doi:10.1103/RevModPhys.21.541](https://doi.org/10.1103/RevModPhys.21.541).
- W. P. Mason, “Derivation of Magnetostriction and Anisotropic Energies for Hexagonal, Tetragonal,
  and Orthorhombic Crystals,” *Physical Review* **96**(2), 302–310 (1954),
  [doi:10.1103/PhysRev.96.302](https://doi.org/10.1103/PhysRev.96.302).
- R. L. Melcher, “Rotationally Invariant Theory of Spin–Phonon Interactions in Paramagnets,”
  *Physical Review Letters* **28**(3), 165–168 (1972),
  [doi:10.1103/PhysRevLett.28.165](https://doi.org/10.1103/PhysRevLett.28.165).

(python-api-materials-magnetostriction-laws-source-code-index)=
## Source code index

| Source path | Symbol | Responsibility |
|---|---|---|
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class MagnetoelasticMaterial` | first-class `magnetoelastic` material combining magnetic, elastic, and coupling parameters |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class MagnetoelasticCoupling` | v2 cubic, isotropic, and hexagonal coupling constructor, energy check, and IR lowering |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class MagnetostrictionLaw` | legacy v1/v2 magnetostriction law constructor and IR lowering |
| `packages/fullmag-py/src/fullmag/_material_versions.py` | `class PublishedMaterialVersion` | read-only catalog material version and built-in 10-material SI library |
| `crates/fullmag-ir/src/mechanics.rs` | `ObjectMagnetoelasticModuleIR` | canonical Rust IR record for per-object magnetoelastic coupling |
| `crates/fullmag-ir/src/mechanics.rs` | `MagnetostrictionLawIR` | canonical Rust IR enum for cubic, isotropic, and hexagonal laws |
| `crates/fullmag-authoring/src/material_source.rs` | `MaterialClass` | canonical material-class enum and cross-domain validation across Rust and API v2 |
