---
title: FEM Ferromagnet Mesh API
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-meshing-fem-ferromagnet-root)=
# FEM Ferromagnet Mesh API

## 1. What it is and when to use it

Set defaults for the study, then use `film.mesh(...)` to refine a
particular object. Its `PerObjectMeshRecipe` overrides the defaults
for that object. FullMag combines these settings into a single
conforming mesh.

| Need | Page |
|---|---|
| ordinary unstructured mesh | {doc}`free-tetrahedral` |
| thin film, through-thickness target | {doc}`thin-film-tetrahedral` |
| exact prism layers (mixed P1 or `pure_prism_p2`) | {doc}`swept-prism` |
| swept hexes (non-production) | {doc}`swept-hex` |
| boundary-layer settings and their 3D limits | {doc}`boundary-layers` |
| external prebuilt shared-domain mesh | {doc}`imported-mesh` |

## 2. Choose a size for the magnetic elements

A domain wall or interface may need finer elements than the bulk.
The exchange length gives an initial size scale. Reduce the size and compare the observable to check convergence.

$$
l_{\mathrm{ex}} = \sqrt{\frac{2A}{\mu_0 M_s^2}},
$$

Here $A$ is the exchange stiffness, $M_s$ is the saturation magnetization and $\mu_0$ is the vacuum permeability. The length compares exchange and magnetostatic energy scales.

| Symbol | Meaning | SI unit |
|---|---|---|
| $l_{\mathrm{ex}}$ | exchange length | $\mathrm{m}$ |
| $A$ | exchange stiffness | $\mathrm{J\,m^{-1}}$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |

## 3. Example — complete Python script

```python
# %% Object-owned mesh policy overview
import fullmag as fm

nm = 1.0e-9

study = fm.study("ferromagnet_mesh_api_example")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")

study.universe(mode="manual", size=(800 * nm, 400 * nm, 300 * nm))
study.universe.mesh(
    minimum_element_size=8 * nm,
    maximum_element_size=80 * nm,
    maximum_element_growth_rate=1.5,
    grading="geometric",
)

film = study.geometry(fm.Box(300 * nm, 100 * nm, 5 * nm), name="film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)

film.mesh(minimum_element_size=2.5 * nm, maximum_element_size=5 * nm, order=1)

study.exchange()
study.demag(model="airbox", variant="robin")
study.build_domain_mesh()
study.stages.add_relax(stage_id="equilibrium", algorithm="projected_gradient_bb", tolT=1.0e-6)
```

## 4. Exact API

Three authoring levels:

1. **Ordinary** — `object.mesh(**kwargs)`: sizes, order, quality, boundary layers
   ({doc}`free-tetrahedral`).
2. **Topology helper** — `object.mesh.thin_film(...)`: tetrahedral or prismatic
   through the thickness ({doc}`thin-film-tetrahedral`, {doc}`swept-prism`).
3. **Advanced** — a direct `PerObjectMeshRecipe`: full control of strategy,
   ordered operations, size fields, and swept controls.

Every mode has its own command, required companion fields, and capability
boundary; disallowed combinations end in validation errors, never in silent
replacement.

`ProblemIR` mapping: the object recipe (`PerObjectMeshRecipe`) is the canonical
representation; the study supplies only lowest-precedence defaults.

## 5. How to set it in Control Room

```
Model Explorer
└── Objects
    └── <object>
        └── Mesh            → selection kind: object.mesh
```

Use **Object Mesh Policy** to set sizes, refine interfaces or choose
a thin-film mesh. Apply the changes and select **Build Mesh**.
See {doc}`/frontend/meshing/object-mesh` for the available controls.

```{image} /_static/images/ui/inspector-fem-mesh-and-airbox.png
:alt: Semantic Inspector Object Mesh Policy and Airbox Mesh controls for magnetic bodies
:width: 92%
```

```{image} /_static/images/ui/viewport-3d-fem-mesh-airbox.png
:alt: 3D Viewport rendering FEM tetrahedral body mesh inside exterior airbox
:width: 92%
```

## 6. Backend support

| Solver | Device | Status | Notes |
|---|---|---|---|
| FEM | CPU | implemented | Tetrahedra and supported prism meshes. The Gmsh boundary-layer field is limited to 2D. |
| FEM | GPU | capability-gated | identical content-addressed mesh |
| FDM | CPU/GPU | not applicable | per-magnet grids: {doc}`../../fdm/per-magnet-grids` |

## 7. Limitations and known pitfalls

- An object recipe does not create a separate mesh — the final solver mesh is one
  conforming mesh; cross-object conflicts are resolved by build policy.
- Study-level defaults have the lowest precedence against object recipes.

## 8. Scientific bibliography

1. C. Geuzaine and J.-F. Remacle, “Gmsh,” *Int. J. Numer. Methods Eng.* **79**, 1309–1331 (2009).

## 9. Source-code index

| Claim | Path | Symbol | Evidence |
|---|---|---|---|
| ordinary facade and helper | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L1681) | `GeometryMeshHandle.__call__`, `GeometryMeshHandle.thin_film`, `GeometryMeshHandle.swept` | method signatures |
| object recipe | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L694) | `PerObjectMeshRecipe` | validation tests |
| ordered operations | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L1272) | `_MeshOperationSpec` | class definition |
| typed swept controls | [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L413) | `SweptMeshControls` | validation tests |

```{toctree}
:maxdepth: 2

../../../discretization/per-object-meshing
free-tetrahedral
thin-film-tetrahedral
swept-prism
swept-hex
boundary-layers
imported-mesh
```
