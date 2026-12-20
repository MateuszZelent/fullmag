---
title: Materials
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-materials-root)=
# Materials

Choose the material by the role of the body. A YIG film on a nonmagnetic GGG substrate can use a magnetoelastic material for the film and an elastic material for the substrate. Use a magnetic material alone when the model does not include elastic coupling.

```{versionchanged} development
The material library now distinguishes `ferromagnet`, `magnetoelastic`
and `elastic_solid` records. Python and Control Room check the material
class when you assign it to an object.
```

```{toctree}
:maxdepth: 1

material
spatial-parameter-fields
elastic-materials
magnetostriction-laws
```

## Choose a material

- {doc}`material` sets uniform magnetic parameters such as `Ms`, `Aex` and
  damping. Use {doc}`spatial-parameter-fields` for gradients, sampled
  maps and local changes within a region.
- {doc}`elastic-materials` covers density, stiffness, crystal orientation
  and mechanical damping.
- {doc}`magnetostriction-laws` describes how magnetization couples to
  strain and lattice rotation, including the `stress_free` and `clamped`
  reference states.

| `MaterialClass` | Python class | Required SI domains | Forbidden fields | Valid scene targets |
|---|---|---|---|---|
| `ferromagnet` | `fm.Material` | Magnetic (`Ms`, `A`, `alpha`; optional anisotropy & DMI) | Elastic & magnetoelastic fields in catalog records | `study.geometry(...)` (`MagnetHandle`), `Ferromagnet` |
| `magnetoelastic` | `fm.MagnetoelasticMaterial` | Magnetic + Born-SPD elastic stiffness + `rho` + magnetostriction law | — | `study.geometry(...)` (`MagnetHandle`), `Ferromagnet` |
| `elastic_solid` | `fm.ElasticMaterial` | Born-SPD elastic stiffness + `rho` (optional mechanical damping) | Magnetic (`Ms`, `Aex`, `alpha`, DMI) & magnetostriction fields | `study.solid(...)` (`SolidHandle`), `NonMagneticSolid` |

Assigning `fm.materials.yig.v1` to a magnet sets its magnetic parameters,
elasticity and magnetoelastic coupling together. Assigning the same
material to a nonmagnetic solid, or `fm.materials.ggg.v1` to a magnet,
raises `TypeError` or `ValueError`.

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

### Relax a YIG film on a GGG substrate

```python
# %% YIG on GGG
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

## Resolve overlapping assignments

A local field replaces the base value on its selected region. When two
assignments overlap, set their priorities and conflict policy explicitly.
The order of the Python statements does not break ties. To couple two
layers, use {doc}`../interactions/inter-region-couplings`.

## Check the inputs

- Enter values in SI units. A field's `unit` string is metadata. It does
  not convert numbers or check their dimensions. A linear gradient has
  the unit of the parameter per metre.
- Check that the elastic stiffness matrix is positive definite.
- Check where a sampled field is defined. Cell values need a specified
  projection before a solver can use them at nodes or quadrature points.
- `ProblemIR` stores units, coordinate frames, object references and
  field definitions. The planner checks support for the requested
  parameter, sampling location and device. Check the resulting field
  on the mesh before interpreting a run.
