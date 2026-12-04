---
title: Materials
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-materials-root)=
# Materials

```{versionchanged} development
Added first-class material classes (`ferromagnet`, `magnetoelastic`, `elastic_solid`), the
verified 10-material SI catalog (`fm.materials`), `fm.MagnetoelasticMaterial`, upgraded v1+v2
`fm.ElasticMaterial`, `fm.NonMagneticSolid`, and role-checked `.material` assignment across
`MagnetHandle` and `SolidHandle`.
```

Materials assign constitutive parameters to magnetic, coupled magnetoelastic, and non-magnetic
elastic bodies. This family separates four contracts that should not be conflated:

- a **ferromagnetic material record** (`material_class="ferromagnet"`, `fm.Material`) supplies
  object-wide scalar magnetic constants and optional mesh-aligned compatibility arrays;
- a **spatial parameter field** (`fm.MaterialParameterField`, `fm.fields.*`) overrides one
  parameter over an object or an object-owned region;
- an **elastic material / module** (`material_class="elastic_solid"`, `fm.ElasticMaterial`,
  `fm.Elasticity`) supplies linear stiffness, mass density, crystal orientation, mechanical
  damping, thermal bath, and acoustic absorbing layers for both magnets and non-magnetic solids;
- a **magnetoelastic material / coupling law** (`material_class="magnetoelastic"`,
  `fm.MagnetoelasticMaterial`, `fm.MagnetoelasticCoupling`) couples magnetization, lattice strain,
  and Melcher lattice rotation.

```{toctree}
:maxdepth: 1

material
spatial-parameter-fields
elastic-materials
magnetostriction-laws
```

## Which page owns my input?

| Goal | Canonical page | Key boundary |
|---|---|---|
| Assign uniform `Ms`, `Aex`, damping, anisotropy, or DMI (`ferromagnet` class) | {doc}`material` | one base value per owned magnetic parameter before regional overrides |
| Define a gradient, radial profile, sampled map, or region-local override | {doc}`spatial-parameter-fields` | typed serializable field plus explicit ownership and conflict policy |
| Define a non-magnetic substrate or elastic constants (`elastic_solid` class, `fm.Elasticity`, `fm.ElasticMaterial`, `fm.NonMagneticSolid`) | {doc}`elastic-materials` | 7 crystal symmetries, Born positive-definiteness, density, damping, and crystal frame |
| Define a coupled magnetoelastic body or coupling law (`magnetoelastic` class, `fm.MagnetoelasticMaterial`, `fm.MagnetoelasticCoupling`) | {doc}`magnetostriction-laws` | cubic, isotropic, and hexagonal coupling laws, Melcher rotation, and `stress_free` vs. `clamped` convention |

## Material classes and role compatibility

FullMag enforces three explicit `MaterialClass` values across Python, the shared SQLite material
library (`MaterialLibraryStore`), OpenAPI v2, and the Control Room UI:

| `MaterialClass` | Python class | Required SI domains | Forbidden fields | Valid scene targets |
|---|---|---|---|---|
| `ferromagnet` | `fm.Material` | Magnetic (`Ms`, `A`, `alpha`; optional anisotropy & DMI) | Elastic & magnetoelastic fields in catalog records | `study.geometry(...)` (`MagnetHandle`), `Ferromagnet` |
| `magnetoelastic` | `fm.MagnetoelasticMaterial` | Magnetic + Born-SPD elastic stiffness + `rho` + magnetostriction law | — | `study.geometry(...)` (`MagnetHandle`), `Ferromagnet` |
| `elastic_solid` | `fm.ElasticMaterial` | Born-SPD elastic stiffness + `rho` (optional mechanical damping) | Magnetic (`Ms`, `Aex`, `alpha`, DMI) & magnetostriction fields | `study.solid(...)` (`SolidHandle`), `NonMagneticSolid` |

Role compatibility fails closed in both Python and Control Room:

- Assigning an `ElasticMaterial` or an `elastic_solid` catalog entry (such as `fm.materials.ggg.v1`)
  to a `MagnetHandle` raises `TypeError` / `ValueError`.
- Assigning a `Material`, `MagnetoelasticMaterial`, or magnetic catalog entry (such as
  `fm.materials.yig.v1`) to a `SolidHandle` or `NonMagneticSolid` raises `TypeError` / `ValueError`.
- Assigning a `MagnetoelasticMaterial` or `magnetoelastic` catalog entry to `magnet.material`
  atomically populates the magnet's magnetic parameters (`Ms`, `Aex`, `alpha`, optional anisotropy
  and DMI), `magnet.elasticity`, and `magnet.magnetoelastic`.

## Built-in 10-material SI catalog (`fm.materials`)

`fm.materials` provides read-only access to published materials as `PublishedMaterialVersion`
objects. Lookup via `fm.materials.<family>.<version>` checks user-published SQLite catalog
versions first and falls back to the verified built-in SI catalog for `.v1`. Direct built-in
access is also available via `fm.materials.builtins.<family>`.

Every `PublishedMaterialVersion` exposes `.material_class`, `.properties`, `.Ms`, `.Aex`,
`.alpha`, `.Dind`, `.Dbulk`, `.rho`, `.elastic_symmetry`, and explicit converters
`.to_magnetic_material()`, `.to_elasticity()`, `.to_coupling()`, and `.to_material()`.

### Built-in `magnetoelastic` materials

| Key (`fm.materials.<key>.v1`) | Material | $M_s$ ($\mathrm{A\,m^{-1}}$) | $A_{\mathrm{ex}}$ ($\mathrm{J\,m^{-1}}$) | $\alpha$ ($1$) | $\rho$ ($\mathrm{kg\,m^{-3}}$) | Elastic constants (SI) | Magnetoelastic coupling | Primary references |
|---|---|---|---|---|---|---|---|---|
| `permalloy` | Permalloy $\mathrm{Ni}_{80}\mathrm{Fe}_{20}$ | $8.0\times 10^{5}$ | $1.3\times 10^{-11}$ | $0.01$ | $8700$ | Isotropic: $E = 200\,\mathrm{GPa}$, $\nu = 0.30$ | Isotropic: $\lambda_s = 1.0\times 10^{-6}$ | [10.1063/1.3072096](https://doi.org/10.1063/1.3072096), [10.1063/1.328971](https://doi.org/10.1063/1.328971) |
| `cofeb` | CoFeB | $1.0\times 10^{6}$ | $1.5\times 10^{-11}$ | $0.008$ | $7700$ | Isotropic: $E = 160\,\mathrm{GPa}$, $\nu = 0.30$ | Isotropic: $\lambda_s = 30.0\times 10^{-6}$ | [10.1063/1.2711781](https://doi.org/10.1063/1.2711781), [10.1063/1.4893157](https://doi.org/10.1063/1.4893157) |
| `yig` | YIG | $1.4\times 10^{5}$ | $3.7\times 10^{-12}$ | $1.0\times 10^{-4}$ | $5170$ | Cubic: $C_{11}=269.0$, $C_{12}=107.7$, $C_{44}=76.4\,\mathrm{GPa}$ | Cubic: $B_1 = 0.348$, $B_2 = 0.696\,\mathrm{MPa}$ | [10.1109/TMAG.1988.194098](https://doi.org/10.1109/TMAG.1988.194098), [10.1063/1.1736184](https://doi.org/10.1063/1.1736184) |
| `nickel` | Ni | $4.85\times 10^{5}$ | $8.0\times 10^{-12}$ | $0.03$ | $8908$ | Cubic: $C_{11}=254.0$, $C_{12}=155.0$, $C_{44}=122.0\,\mathrm{GPa}$ | Cubic: $B_1 = 6.831$, $B_2 = 8.784\,\mathrm{MPa}$ | [10.1103/RevModPhys.17.15](https://doi.org/10.1103/RevModPhys.17.15), [10.1016/0022-3697(60)90125-6](https://doi.org/10.1016/0022-3697(60)90125-6), [10.1088/0034-4885/18/1/305](https://doi.org/10.1088/0034-4885/18/1/305) |
| `iron` | Fe | $1.7\times 10^{6}$ | $2.1\times 10^{-11}$ | $0.002$ | $7874$ | Cubic: $C_{11}=231.4$, $C_{12}=134.7$, $C_{44}=116.4\,\mathrm{GPa}$ | Cubic: $B_1 = -3.43$, $B_2 = 7.83\,\mathrm{MPa}$ | [10.1063/1.1724669](https://doi.org/10.1063/1.1724669), [10.1103/PhysRev.122.1714](https://doi.org/10.1103/PhysRev.122.1714), [10.1088/0034-4885/62/5/204](https://doi.org/10.1088/0034-4885/62/5/204) |

All five built-in `magnetoelastic` entries use `anisotropy_reference="stress_free"` and
`include_lattice_rotation=True`.

### Built-in `elastic_solid` substrates

| Key (`fm.materials.<key>.v1`) | Material | Symmetry | $\rho$ ($\mathrm{kg\,m^{-3}}$) | Elastic constants (SI) | Primary reference |
|---|---|---|---|---|---|
| `ggg` | GGG ($\mathrm{Gd}_3\mathrm{Ga}_5\mathrm{O}_{12}$) | `cubic` | $7080$ | $C_{11}=285.7$, $C_{12}=114.9$, $C_{44}=90.2\,\mathrm{GPa}$ | [10.1063/1.1659195](https://doi.org/10.1063/1.1659195) |
| `sio2` | Fused Silica ($\mathrm{SiO}_2$) | `isotropic` | $2200$ | $E = 73.0\,\mathrm{GPa}$, $\nu = 0.17$ | [10.1007/978-3-662-06938-7](https://doi.org/10.1007/978-3-662-06938-7) |
| `silicon` | Silicon ($\mathrm{Si}$) | `cubic` | $2329$ | $C_{11}=165.7$, $C_{12}=63.9$, $C_{44}=79.6\,\mathrm{GPa}$ | [10.1109/JMEMS.2009.2039697](https://doi.org/10.1109/JMEMS.2009.2039697) |
| `aluminum` | Aluminum ($\mathrm{Al}$) | `isotropic` | $2700$ | $E = 70.0\,\mathrm{GPa}$, $\nu = 0.35$ | [10.1063/1.3253150](https://doi.org/10.1063/1.3253150) |
| `yz_linbo3` | Lithium Niobate ($\mathrm{YZ\text{-}LiNbO}_3$) | `trigonal_3m` | $4647$ | $C_{11}=203$, $C_{12}=53$, $C_{13}=75$, $C_{14}=9$, $C_{33}=245$, $C_{44}=60\,\mathrm{GPa}$ | [10.1121/1.1910709](https://doi.org/10.1121/1.1910709) |

### Built-in catalog stage-first example

```python
# %% Assign verified built-in magnetoelastic and elastic_solid materials
import fullmag as fm

study = fm.study("yig_on_ggg_builtin_catalog")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(10e-9, 10e-9, 10e-9)

ggg = study.solid(
    fm.Box(200e-9, 40e-9, 80e-9).translate((0.0, 0.0, -40e-9)),
    name="GGG_substrate",
    object_id="ggg",
)
ggg.material = fm.materials.ggg.v1
ggg.mechanical_bc.clamped(faces=("z-",))

yig = study.geometry(
    fm.Box(200e-9, 40e-9, 40e-9).translate((0.0, 0.0, 20e-9)),
    name="YIG_film",
    object_id="yig",
)
yig.material = fm.materials.yig.v1
yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
study.exchange()
study.stages.add_relax(
    stage_id="eq",
    algorithm="projected_gradient_bb",
    mechanics="quasistatic",
    elastic_rtol=1.0e-10,
)

assert ggg.material.material_class == "elastic_solid"
assert yig.material.material_class == "magnetoelastic"
assert yig.elasticity is not None and yig.magnetoelastic is not None
```

## Precedence model

A spatial field or region override replaces the corresponding base value only on its declared
support. It is not added to the base scalar. Overlap is resolved by explicit priority and conflict
policy, not authoring order. The planner then materializes the requested value onto the selected
FDM or FEM representation and records the realized array or coefficient field in provenance.

Material authoring, numerical materialization, and scientific qualification are distinct:

1. Python validates typed values, material class boundaries, Born positive-definiteness, and
   serializable identities.
2. `ProblemIR` preserves units, frames, object/region references, elasticity/magnetoelastic modules,
   and field definitions.
3. The planner checks parameter/location/device capability.
4. The runtime builds or uploads the mesh-aligned representation.
5. Interaction-specific validation establishes whether the resolved field is scientifically
   adequate for the requested observable.

## Common failure modes

- assigning an `elastic_solid` material to a magnetic body or a magnetic/magnetoelastic material
  to a `SolidHandle` / `NonMagneticSolid` (rejected fail-closed with `TypeError` or `ValueError`);
- supplying non-Born-SPD elastic stiffness constants or non-SI values to constructors;
- supplying non-SI values to spatial fields: their constructors preserve a non-empty `unit` string
  as metadata but do not validate parameter dimensions or convert units, so authors must provide
  SI-valued numbers;
- interpreting a linear gradient as having the same unit as its value rather than value per metre;
- using a region override to model an interlayer coupling;
- assuming a sampled cell field can be consumed as a nodal or quadrature field without an explicit
  projection contract;
- treating successful serialization as proof of GPU support;
- leaving equal-priority overlapping assignments to insertion order.
