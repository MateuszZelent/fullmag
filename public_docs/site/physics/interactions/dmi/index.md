---
title: Dzyaloshinskii–Moriya interaction
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-physics-interactions-dmi-root)=
# Dzyaloshinskii–Moriya interaction

Fullmag exposes three distinct Dzyaloshinskii–Moriya interaction (DMI) variants:
conventional interfacial DMI, isotropic bulk DMI, and rotated interfacial DMI. They have
different symmetry, field operators, natural boundary terms, and backend restrictions.
Boundary conditions and validation are cross-cutting pages, not additional DMI variants.

```{toctree}
:maxdepth: 1

interfacial
bulk
rotated-interfacial
boundary-conditions
validation
```

(physics-dmi-problem-statement)=
## Physical problem

The Dzyaloshinskii–Moriya interaction (DMI) is antisymmetric exchange. It can favour a particular sense of rotation between neighbouring magnetization directions. The allowed form depends on the symmetry of the crystal or interface. The three forms below have different fields and boundary conditions.

(physics-dmi-governing-equations)=
## Governing equations

For a constant oriented interface normal $\hat{\mathbf n}$, the interfacial density is

```{math}
:label: eq-public-dmi-dmi-interfacial-energy
w_{\mathrm i}
=
D_{\mathrm i}
\left[
(\hat{\mathbf n}\cdot\mathbf m)\nabla\cdot\mathbf m
-
\mathbf m\cdot\nabla(\hat{\mathbf n}\cdot\mathbf m)
\right].
```

For a fixed interface normal, the density couples the magnetization component along that normal to spatial changes in magnetization. The two derivative terms select the sense of rotation.

Its bulk field is

```{math}
:label: eq-public-dmi-dmi-interfacial-field
\mathbf H_{\mathrm i}
=
\frac{2D_{\mathrm i}}{\mu_0M_s}
\left[
\nabla(\hat{\mathbf n}\cdot\mathbf m)
-
\hat{\mathbf n}\,\nabla\cdot\mathbf m
\right].
```

For constant $D_{\mathrm i}$ and fixed $\hat{\mathbf n}$, varying this density gives the volume field shown. A varying coefficient or normal requires the full weak form, including its spatial dependence.

For the canonical $\hat{\mathbf n}=\hat{\mathbf z}$ thin-film case this gives
$(2D_{\mathrm i}/\mu_0M_s)(\partial_xm_z,\partial_ym_z,-\partial_xm_x-\partial_ym_y)$.

Bulk DMI uses

```{math}
:label: eq-public-dmi-dmi-bulk-energy
w_{\mathrm b}=D_{\mathrm b}\,\mathbf m\cdot(\nabla\times\mathbf m),
```

Bulk DMI couples the magnetization to its curl. The sign of $D_{\mathrm b}$ selects the preferred handedness of a helix.

```{math}
:label: eq-public-dmi-dmi-bulk-field
\mathbf H_{\mathrm b}
=
-\frac{2D_{\mathrm b}}{\mu_0M_s}\nabla\times\mathbf m .
```

For constant $D_{\mathrm b}$, the volume field is proportional to the curl of magnetization. The factor of two follows from varying both magnetization factors in the energy.

Rotated interfacial DMI (Göbel *et al.* 2019 in-plane bimeron symmetry) uses the distinct
Lifshitz invariant

```{math}
:label: eq-public-dmi-dmi-rotated-energy
w_{\mathrm{rot}}
=
D_{\mathrm{rot}}\left(
m_z\partial_x m_x - m_x\partial_x m_z
+ m_x\partial_y m_y - m_y\partial_y m_x
\right),
```

The rotated form uses different pairs of magnetization components and derivatives along $x$ and $y$. This choice supports the in-plane symmetry used for the bimeron model.

The corresponding volume effective field is

```{math}
:label: eq-public-dmi-dmi-rotated-field
\mathbf H_{\mathrm{rot}}
=
\frac{2D_{\mathrm{rot}}}{\mu_0 M_s}
\left(\partial_x m_z - \partial_y m_y,\; \partial_y m_x,\; -\partial_x m_x\right)^{\mathsf T}.
```

The three entries are the Cartesian components of the field obtained by varying the rotated energy. The signed coefficient determines the preferred chirality.

The sign of $D$, the interface-normal orientation, and the coordinate handedness jointly
determine chirality. None may be silently changed during normalization. For spatially varying
curvilinear normals $\hat{\mathbf n}(\mathbf r)$ on 3D curved shells (where canonical Lifshitz
Form A $w_{\mathrm i} = \mathbf d(\mathbf r)\cdot[\mathbf m(\nabla\cdot\mathbf m) - (\mathbf m\cdot\nabla)\mathbf m]$
must be used to avoid spurious Weingarten anisotropy), see {doc}`/physics/curvilinear-geometries`.

```{figure} /_static/diagrams/dmi-three-variants-chirality.svg
:alt: Three-panel comparison of Fullmag's three Dzyaloshinskii-Moriya interaction operators: interfacial DMI with Moriya vector perpendicular to bond and interface normal stabilizing a Néel cycloid and Néel skyrmion, isotropic bulk DMI with Moriya vector parallel to bond stabilizing a Bloch helix and Bloch skyrmion, and rotated interfacial DMI stabilizing an in-plane Göbel 2019 bimeron.
:width: 100%
:name: fig-dmi-three-variants-chirality
:figclass: fm-physics-figure

The bulk-DMI panel's 3D PBC label records the earlier FDM planner scope. Moriya symmetry vectors, energy/field conventions, and numerically evaluated chiral spin textures across Fullmag's three non-aliasing DMI variants (Dzyaloshinsky 1958; Moriya 1960; Fert, Cros & Sampaio 2013; Rohart & Thiaville 2013; Göbel et al. 2019).
```

(physics-dmi-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---:|
| $D_{\mathrm i}$ | interfacial DMI coefficient | $\mathrm{J\,m^{-2}}$ |
| $D_{\mathrm b}$ | bulk DMI coefficient | $\mathrm{J\,m^{-2}}$ |
| $D_{\mathrm{rot}}$ | rotated interfacial DMI coefficient | $\mathrm{J\,m^{-2}}$ |
| $\hat{\mathbf n}$ | oriented interface normal | $1$ |
| $\mathbf m$ | reduced magnetization | $1$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $w_{\mathrm i}$ | interfacial DMI energy density | $\mathrm{J\,m^{-3}}$ |
| $w_{\mathrm b}$ | bulk DMI energy density | $\mathrm{J\,m^{-3}}$ |
| $w_{\mathrm{rot}}$ | rotated interfacial DMI energy density | $\mathrm{J\,m^{-3}}$ |
| $\mathbf H_{\mathrm i}$ | interfacial DMI effective field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\mathrm b}$ | bulk DMI effective field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\mathrm{rot}}$ | rotated interfacial DMI effective field | $\mathrm{A\,m^{-1}}$ |

(physics-dmi-assumptions-and-validity)=
## Boundary conditions and validity

For an open boundary, exchange and DMI must be varied together; applying a pure Neumann
exchange condition while retaining DMI generally loses the chiral boundary twist. Periodic
boundaries remove that exterior surface term but require consistent periodic neighbor mapping.
See {doc}`boundary-conditions` for all three natural boundary laws.

For canonical $+\hat{\mathbf z}$ thin films, FDM uses its centered-difference fast path (FP64 and
FP32); for tilted or spatially varying curvilinear normals (`fm.fields.surface_normal`,
`fm.fields.vector_function`, `fm.fields.sampled`), FDM executes the conservative FP64 Bond-Moriya
operator (rejecting FP32 fail-closed with `spatial_material_requires_fp64`), while FEM executes
quadrature-assembled skew-symmetric CSR across `tet4`, `prism6`, `pyramid5`, `hex8`, and `mixed`
meshes. Bulk DMI with open FDM faces requires FP64, positive uniform isotropic
exchange, one fully magnetic grid and no subcell correction. Multilayer FDM
rejects Bulk DMI. The figure's 3D PBC label records the earlier planner scope. Spatial coefficient fields (`Dind_field`, `Dbulk_field`) must match the realized FEM
mesh. See {doc}`/physics/curvilinear-geometries` for the full curvilinear formulation and benchmarks.

(physics-dmi-discrete-realization)=
## Backend capability matrix

| Solver | Device | Authoring / IR | Executable realization | Scientific qualification | Exact boundary |
|---|---|---|---|---|---|
| FDM | CPU | explicit/material coefficient + `interface_normal_field` | reference executable (`fields/dmi.rs`, $+\hat{\mathbf z}$ stencil and conservative Bond-Moriya + T0+ cut-cell) | bounded stencil & curvilinear arc BVP tests | supports $+\hat{\mathbf z}$, arbitrary uniform, and curvilinear normal fields; bulk DMI admits qualified FP64 open faces |
| FDM | GPU | same canonical intent | implemented FP64/FP32 $+\hat{\mathbf z}$ fused kernels + FP64 CUDA Bond-Moriya (`dmi_bond_moriya.cuh`) | RTX 4080 SUPER verified for FP64 Bond-Moriya (`0` memcheck errors); FP32 curvilinear fails closed | FP32 restricted to $+\hat{\mathbf z}$; bulk DMI open faces require FP64 and the single-grid restrictions; multilayer rejects bulk DMI |
| FEM | CPU | scalar/spatial material routes + `dmi_normal_field` | implemented MFEM weak residual + quadrature CSR (`order=2` `tet4`, `order=3` `prism6`/`pyramid5`/`hex8`) | weak-form, 964-node `prism6` spherical shell, and arc BVP convergence tests | arbitrary uniform and curvilinear normal fields; open and periodic boundaries |
| FEM | GPU | same resolved FEM IR | unified preassembled skew-symmetric CSR GPU DMI (`dmi_csr_*`) including curvilinear $\mathbf d_e(q)$ + `cub::BlockReduce` / `energy_out=nullptr` RK gating | RTX 4080 SUPER qualified (`h_rel <= 1.12e-15`, `E_rel <= 4.76e-14`; curvilinear CPU↔GPU parity `< 1e-12`, 0 memcheck errors) | strict device-resident FP64; no silent CPU fallback |

See {ref}`numerical-methods-performance-fem-gpu-demag` and
{ref}`numerical-methods-performance-fem-gpu-kernels` for the unified CSR GPU DMI operator,
`pure_prism_p2` compatibility, and short-range RK reduction gating benchmarks.

(physics-dmi-python-api)=
## Python API and stage-first example

```python
# %% Study, execution lane, and magnetic body
import fullmag as fm

nm = 1.0e-9
study = fm.study("interfacial_dmi_reference")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
body = study.geometry(fm.Box(40 * nm, 20 * nm, 4 * nm), name="film")
body.Ms = 8.0e5
body.Aex = 13.0e-12
body.alpha = 0.02
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
body.mesh(maximum_element_size=4 * nm, order=1)

# %% Anisotropy, interfacial DMI, demagnetization, and relaxation stage
body.Ku1 = 4.7e5
body.anisU = (0.0, 0.0, 1.0)
body.dind = 3.0e-3  # J/m^2
study.demag(realization="poisson_robin")
study.stages.add_relax(stage_id="relax", algorithm="llg_overdamped", dt=5.0e-13, max_steps=500, tolT=1.0e-6)
```

The study facade supports material-owned interfacial and bulk DMI directly (`body.Dind` /
`body.dind`, `body.Dbulk` / `body.dbulk`, `body.dmi_interface_normal`). Explicit energy-term
constructors (`fm.InterfacialDMI`, `fm.BulkDMI`, `fm.RotatedInterfacialDMI`) remain canonical
for explicit term registration and `ProblemIR` serialization:

| Python parameter | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `InterfacialDMI.D` | `float` | `required` | $\mathrm{J\,m^{-2}}$ | finite; signed | scalar interfacial DMI coefficient | FDM/FEM CPU/GPU | `energy_terms[].D` |
| `InterfacialDMI.interface_normal` | `Sequence[float] \| None` | `None` | $1$ | length 3; finite; FEM non-zero; FDM canonical +z only | interface-symmetry normal | FDM +z; FEM arbitrary non-zero | `energy_terms[].interface_normal` |
| `BulkDMI.D` | `float` | `required` | $\mathrm{J\,m^{-2}}$ | finite; signed | scalar isotropic bulk DMI coefficient | FDM single-grid PBC or qualified FP64 open faces / FEM CPU/GPU | `energy_terms[].D` |
| `RotatedInterfacialDMI.D` | `float` | `required` | $\mathrm{J\,m^{-2}}$ | finite; signed | rotated interfacial (Göbel) DMI coefficient | FDM/FEM CPU/GPU | `energy_terms[].D` |
| `Material.Dind` | `float \| None` | `None` | $\mathrm{J\,m^{-2}}$ | finite when supplied | material-owned scalar interfacial DMI coefficient | FEM CPU/GPU | `materials[].interfacial_dmi` |
| `Material.Dbulk` | `float \| None` | `None` | $\mathrm{J\,m^{-2}}$ | finite when supplied | material-owned scalar bulk DMI coefficient | FEM CPU/GPU; FDM planner-dependent | `materials[].bulk_dmi` |

(physics-dmi-problem-ir)=
## ProblemIR and coefficient ownership

```json
{
  "kind": "interfacial_dmi",
  "D": 0.003,
  "interface_normal": [0.0, 0.0, 1.0]
}
```

Material-owned and explicit routes are alternative coefficient sources; they must not be
silently added. Resolved execution records normalized normal, scalar versus spatial coefficient,
mesh, boundary policy, solver, device, and precision.

(physics-dmi-validation)=
## Validation boundary

`InterfacialDMI.__init__` validates vector length and numeric conversion, while finite-value and non-zero-norm checks on the interface normal are enforced later during lowering and planning. Both the `Material.Dbulk` deprecation warning and the public DMI coefficient contract use $\mathrm{J\,m^{-2}}$.

## Required numerical validation

- one-dimensional cycloid/helix with the expected wave vector and chirality;
- sign reversal under $D\to-D$;
- interfacial normal reversal with an explicitly defined convention;
- exchange+DMI natural-boundary twist across all three variants;
- finite-difference energy/field consistency;
- periodic translation invariance for bulk DMI;
- mesh refinement and matched CPU/GPU comparisons across `tet4`, `prism6`, and `mixed` meshes;
- skyrmion/domain-wall/bimeron benchmarks that state all sign conventions.

(physics-dmi-limitations)=
## Limitations and recommended extensions

The FP64 interfacial paths support tilted and spatially varying normals as described above. FP32 FDM is restricted to the canonical $+\hat{\mathbf z}$ stencil. Interface-local and general tensor DMI require separate models.

(physics-dmi-scientific-bibliography)=
## Scientific bibliography

1. I. Dzyaloshinsky, “A thermodynamic theory of ‘weak’ ferromagnetism of antiferromagnetics,” *Journal of Physics and Chemistry of Solids* **4**(4), 241–255 (1958). [doi:10.1016/0022-3697(58)90076-3](https://doi.org/10.1016/0022-3697(58)90076-3).
2. T. Moriya, “Anisotropic Superexchange Interaction and Weak Ferromagnetism,” *Physical Review* **120**(1), 91–98 (1960). [doi:10.1103/PhysRev.120.91](https://doi.org/10.1103/PhysRev.120.91).
3. A. N. Bogdanov and D. A. Yablonskii, “Thermodynamically stable ‘vortices’ in magnetically ordered crystals. The mixed state of magnets,” *Soviet Physics JETP (Zh. Eksp. Teor. Fiz.)* **68**(1), 101 (1989).
4. A. Fert, V. Cros, and J. Sampaio, “Skyrmions on the track,” *Nature Nanotechnology* **8**(3), 152–156 (2013). [doi:10.1038/nnano.2013.29](https://doi.org/10.1038/nnano.2013.29).
5. S. Rohart and A. Thiaville, “Skyrmion confinement in ultrathin film nanostructures in the presence of Dzyaloshinskii-Moriya interaction,” *Physical Review B* **88**(18), 184422 (2013). [doi:10.1103/PhysRevB.88.184422](https://doi.org/10.1103/PhysRevB.88.184422) | [arXiv:1310.0666](https://arxiv.org/abs/1310.0666).
6. A. O. Leonov, T. L. Monchesky, N. Romming, A. Kubetzka, A. N. Bogdanov, and R. Wiesendanger, “The properties of isolated chiral skyrmions in thin magnetic films,” *New Journal of Physics* **18**(6), 065003 (2016). [doi:10.1088/1367-2630/18/6/065003](https://doi.org/10.1088/1367-2630/18/6/065003) | [Open-access PDF (CC-BY)](https://iopscience.iop.org/article/10.1088/1367-2630/18/6/065003/pdf) | [arXiv:1508.02155](https://arxiv.org/abs/1508.02155).
7. D. Cortés-Ortuño et al., “Proposal for a micromagnetic standard problem for materials with Dzyaloshinskii–Moriya interaction,” *New Journal of Physics* **20**(11), 113015 (2018). [doi:10.1088/1367-2630/aaea1c](https://doi.org/10.1088/1367-2630/aaea1c) | [Open-access PDF (CC-BY)](https://iopscience.iop.org/article/10.1088/1367-2630/aaea1c/pdf) | [arXiv:1803.11174](https://arxiv.org/abs/1803.11174).
8. B. Göbel, A. Mook, J. Henk, I. Mertig, and O. A. Tretiakov, “Magnetic bimerons as skyrmion analogues in in-plane magnets,” *Physical Review B* **99**(6), 060407(R) (2019). [doi:10.1103/PhysRevB.99.060407](https://doi.org/10.1103/PhysRevB.99.060407) | [arXiv:1811.07068](https://arxiv.org/abs/1811.07068).
9. C. H. Back et al., “The 2020 skyrmionics roadmap,” *Journal of Physics D: Applied Physics* **53**(36), 363001 (2020). [doi:10.1088/1361-6463/ab8418](https://doi.org/10.1088/1361-6463/ab8418) | [Open-access PDF (CC-BY)](https://iopscience.iop.org/article/10.1088/1361-6463/ab8418/pdf) | [arXiv:2001.00026](https://arxiv.org/abs/2001.00026).
10. J. Joos, P. Bassirian, P. Gypens, J. Mulkers, K. Litzius, B. Van Waeyenberge, and J. Leliaert, “Tutorial: Simulating modern magnetic material systems in mumax3,” *Journal of Applied Physics* **134**(17), 171101 (2023). [doi:10.1063/5.0160988](https://doi.org/10.1063/5.0160988) | [Open-access PDF (CC-BY)](https://pubs.aip.org/aip/jap/article-pdf/doi/10.1063/5.0160988/18193198/171101_1_5.0160988.pdf).

(physics-dmi-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

Requested intent preserves the authored DMI variant (`interfacial_dmi`, `bulk_dmi`, or
`rotated_interfacial_dmi`), signed coefficients, interface-normal orientation, and execution
request. Resolved execution records the selected solver, device, precision, discretization,
CSR or stencil realization, and capability decision. Validation errors reject malformed normals,
duplicate or conflicting DMI variants, and non-finite coefficients before runtime.
Unsupported combinations fail closed and are not silently omitted or converted to another DMI variant.

(physics-dmi-implementation-mapping)=
## Implementation mapping

Python owns authoring and serialization (`InterfacialDMI`, `BulkDMI`, `RotatedInterfacialDMI`,
`Material`, `MagnetHandle`), `ProblemIR` owns canonical intent, `plan_fdm` and `plan_fem` own
legality and normal/periodicity resolution, FDM CPU/CUDA own centered-difference stencils and
boundary ghost corrections, and FEM CPU/CUDA own weak-residual assembly (`dmi_weak_residual.cpp`)
and unified preassembled CSR GPU DMI (`dmi_csr_operator.cpp` / `dmi_csr_kernels.cu`).

(physics-dmi-source-code-index)=
## Source-code index

| Repository path | Stable symbol | Responsibility | Lane |
|---|---|---|---|
| [`packages/fullmag-py/src/fullmag/model/energy.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L128) | [`class InterfacialDMI`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L128) | explicit interfacial DMI authoring and IR lowering | Python |
| [`packages/fullmag-py/src/fullmag/model/energy.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L187) | [`class BulkDMI`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L187) | explicit bulk DMI authoring and IR lowering | Python |
| [`packages/fullmag-py/src/fullmag/model/energy.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L150) | [`class RotatedInterfacialDMI`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L150) | explicit rotated interfacial DMI authoring and IR lowering | Python |
| [`packages/fullmag-py/src/fullmag/model/structure.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L16) | [`class Material`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L16) | canonical `Dind`/`Dbulk` material coefficients and spatial fields | Python |
| [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L568) | [`class MagnetHandle`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L568) | stage-first `Dind`/`dind`, `Dbulk`/`dbulk`, and `dmi_interface_normal` authoring | Python |
| [`crates/fullmag-plan/src/fdm.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fdm.rs#L2512) | [`plan_fdm`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fdm.rs#L2512) | FDM normal, periodicity, and field resolution | FDM |
| [`crates/fullmag-plan/src/fem.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fem.rs#L4287) | [`plan_fem`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fem.rs#L4287) | FEM coefficient/normal resolution | FEM |
| [`crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs#L461) | [`interfacial_dmi_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs#L461) | FDM CPU interfacial stencil field | FDM CPU |
| [`crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs#L565) | [`bulk_dmi_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs#L565) | FDM CPU bulk curl stencil field | FDM CPU |
| [`crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs#L513) | [`rotated_interfacial_dmi_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs#L513) | FDM CPU rotated interfacial stencil field | FDM CPU |
| [`backends/fdm/gpu/cuda/interactions/demag_fp64.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/demag_fp64.cu#L244) | [`combine_effective_field_fp64_kernel`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/demag_fp64.cu#L244) | FDM GPU FP64 fused DMI field kernels | FDM GPU |
| [`backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp#L30) | [`compute_interfacial_dmi_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp#L30) | FEM CPU interfacial and rotated weak residual | FEM CPU |
| [`backends/fem/cpu/mfem/interactions/dmi_bulk.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/dmi_bulk.cpp#L28) | [`compute_bulk_dmi_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/dmi_bulk.cpp#L28) | FEM CPU bulk DMI weak residual | FEM CPU |
| [`backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp#L138) | [`build_gpu_dmi_csr_from_mfem`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp#L138) | unified CSR GPU DMI operator across `tet4`/`prism6`/`mixed`/periodic | FEM GPU |
| [`backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu#L331) | [`fullmag_cuda_dmi_csr_field_energy`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu#L331) | unified CSR GPU DMI SpMV and CUB block energy reduction | FEM GPU |
