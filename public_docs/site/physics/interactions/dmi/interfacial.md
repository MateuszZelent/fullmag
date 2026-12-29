---
title: Interfacial Dzyaloshinskii–Moriya interaction
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/physics/0404-interfacial-dmi.md
---

(public-docs-physics-interactions-dmi-interfacial)=
# Interfacial Dzyaloshinskii–Moriya interaction

This is the canonical public physics reference for interfacial Dzyaloshinskii–Moriya
interaction (iDMI). It owns the energy convention, chirality sign, interface normal, effective
field, natural boundary contribution, Python/`ProblemIR` semantics, and all four solver/device
realizations. Bulk DMI and rotated interfacial DMI are documented separately.

The explicit `fullmag.InterfacialDMI` object remains an `energy_terms` entry. `Material.Dind` and
`Material.Dind_field` are material-owned coefficient routes used by FEM when no explicit scalar
term supplies the coefficient. They are not silently added to an explicit term.

(interfacial-dmi-problem-statement)=
## Physical problem

Let $\Omega_m$ be the magnetic domain, $\mathbf m=\mathbf M/M_s$ the reduced magnetization,
and $\hat{\mathbf n}$ the unit interface-symmetry normal. FullMag uses

```{math}
:label: eq-interfacial-dmi-density
w_{\mathrm i}(\mathbf m,\nabla\mathbf m;D,\hat{\mathbf n})
=D\left[(\mathbf m\cdot\hat{\mathbf n})\,\nabla\cdot\mathbf m
-\mathbf m\cdot\nabla(\mathbf m\cdot\hat{\mathbf n})\right].
```

The interface normal $\hat{\mathbf n}$ specifies the direction of broken inversion symmetry. The density couples the normal component of magnetization to spatial rotation. For a varying normal, use the Lifshitz form described below.

For the current FDM orientation $\hat{\mathbf n}=\hat{\mathbf z}$ this is

```{math}
:label: eq-interfacial-dmi-z-density
w_{\mathrm i}=D\left[m_z(\partial_xm_x+\partial_ym_y)
-m_x\partial_xm_z-m_y\partial_ym_z\right].
```

With the normal along $+z$, the $z$ derivatives cancel. The remaining terms describe rotation along the two in-plane directions.

The $z$-derivative terms cancel for a uniform $+\hat{\mathbf z}$ axis. For spatially varying
curvilinear normals $\hat{\mathbf n}(\mathbf r)$ on curved 3D shells ($\nabla\hat{\mathbf n}\neq\mathbf 0$),
FullMag evaluates canonical Lifshitz Form A
$w_{\mathrm i} = \mathbf d(\mathbf r)\cdot[\mathbf m(\nabla\cdot\mathbf m) - (\mathbf m\cdot\nabla)\mathbf m]$
with $\mathbf d(\mathbf r) = D(\mathbf r)\hat{\mathbf n}(\mathbf r)$ across all four execution
lanes (`FDM CPU`, `FDM GPU` FP64 Bond-Moriya, `FEM CPU`, and `FEM GPU` FP64 quadrature CSR),
preventing the spurious Weingarten anisotropy that arises from differentiating $\hat{\mathbf n}(\mathbf r)$
inside $\mathbf m\cdot\hat{\mathbf n}$; see {doc}`/physics/curvilinear-geometries`.

(interfacial-dmi-governing-equations)=
## Governing equations

```{math}
:label: eq-interfacial-dmi-energy
E_{\mathrm i}[\mathbf m]=\int_{\Omega_m}w_{\mathrm i}\,\mathrm dV.
```

The integral sums the local DMI density over the magnetic material.

Writing $G_{ab}=\partial_bm_a$ and $m_n=\mathbf m\cdot\hat{\mathbf n}$, the first variation
implemented by the FEM residual is

```{math}
:label: eq-interfacial-dmi-variation
\delta E_{\mathrm i}(\mathbf m;\mathbf v)
=\int_{\Omega_m}\left[
D\left(\hat{\mathbf n}\,\nabla\cdot\mathbf m-(\nabla\mathbf m)^T\hat{\mathbf n}\right)\cdot\mathbf v
+D\left(m_nI-\hat{\mathbf n}\otimes\mathbf m\right):\nabla\mathbf v
\right]\mathrm dV.
```

The first term varies the magnetization and the second varies its gradient. The colon sums products of corresponding tensor components.

For constant $D$ and a fixed interface normal, integration by parts gives the volume field

```{math}
:label: eq-interfacial-dmi-effective-field
\mathbf H_{\mathrm i}
=-\frac{1}{\mu_0M_s}\frac{\delta E_{\mathrm i}}{\delta\mathbf m}
=\frac{2D}{\mu_0M_s}\left[\nabla(\mathbf m\cdot\hat{\mathbf n})
-(\nabla\cdot\mathbf m)\hat{\mathbf n}\right].
```

For constant $D$ and a fixed interface normal, integration by parts gives this volume field. A spatially varying coefficient or normal must be treated through the full weak variation.

For $+\hat{\mathbf z}$:

```{math}
:label: eq-interfacial-dmi-z-effective-field
\mathbf H_{\mathrm i}=\frac{2D}{\mu_0M_s}
\begin{bmatrix}\partial_xm_z\\\partial_ym_z\\-(\partial_xm_x+\partial_ym_y)\end{bmatrix}.
```

For the $+z$ normal, the first two field components depend on in-plane changes in $m_z$. The last component depends on the in-plane divergence of magnetization.

The integrated variation also contains the natural boundary contribution

```{math}
:label: eq-interfacial-dmi-boundary-variation
\delta E_{\mathrm i}^{\partial\Omega}
=D\int_{\partial\Omega_m}
\left[(\hat{\mathbf n}\times\boldsymbol\nu)\times\mathbf m\right]\cdot\mathbf v\,\mathrm dS,
```

The surface term remains after integration by parts. The interface-symmetry normal and the outward normal of the magnetic sample can point in different directions.

Here $\boldsymbol\nu$ is the outward normal to the magnetic boundary.

With exchange present, free-boundary stationarity requires

```{math}
:label: eq-interfacial-dmi-exchange-boundary
2A\,\partial_{\boldsymbol\nu}\mathbf m
+D\left[(\hat{\mathbf n}\times\boldsymbol\nu)\times\mathbf m\right]=\mathbf0.
```

At an open magnetic surface, the exchange derivative balances the DMI surface term. This balance sets the edge tilt.

The native FEM weak residual contains the volume first variation and therefore carries the
natural boundary physics. Adding a separate identical DMI boundary term would double-count it.

```{figure} /_static/diagrams/dmi-boundary-canting-and-normals.svg
:alt: Two-panel diagram showing (a) the numerically solved Rohart-Thiaville chiral boundary canting profile m_z(x) under 2A d_nu m + D[(n_hat x nu) x m] = 0 across an open nanostrip, and (b) FDM fixed +z_hat interface normal with ghost boundary correction versus FEM general normalized interface normal n_hat carrying the natural boundary term weakly.
:width: 100%
:name: fig-interfacial-dmi-boundary-canting
:figclass: fm-physics-figure

Chiral edge canting profile solved from $2A\partial_{\boldsymbol\nu}\mathbf m + D[(\hat{\mathbf n}\times\boldsymbol\nu)\times\mathbf m]=\mathbf 0$ and comparison of FDM fixed $+\hat{\mathbf z}$ normal closure versus FEM general normalized interface normal $\hat{\mathbf n}$ (Rohart & Thiaville 2013).
```

(interfacial-dmi-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Definition | SI unit |
|---|---|---:|
| $\mathbf M$ | physical magnetization $M_s\mathbf m$ | $\mathrm{A\,m^{-1}}$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mathbf m$ | reduced magnetization | $1$ |
| $\mathbf v$ | admissible variation/test field | $1$ |
| $\hat{\mathbf n}$ | normalized interface normal | $1$ |
| $\boldsymbol\nu$ | outward magnetic-boundary normal | $1$ |
| $D$ | interfacial DMI coefficient | $\mathrm{J\,m^{-2}}$ |
| $A$ | exchange stiffness in the coupled boundary law | $\mathrm{J\,m^{-1}}$ |
| $\mu_0$ | vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $G_{ab}$ | gradient component $\partial_bm_a$ | $\mathrm{m^{-1}}$ |
| $m_n$ | projection $\mathbf m\cdot\hat{\mathbf n}$ | $1$ |
| $w_{\mathrm i}$ | local iDMI energy density | $\mathrm{J\,m^{-3}}$ |
| $E_{\mathrm i}$ | total iDMI energy | $\mathrm{J}$ |
| $\mathbf H_{\mathrm i}$ | iDMI effective field | $\mathrm{A\,m^{-1}}$ |
| $\Omega_m$ | magnetic integration domain | $\mathrm{m^3}$ |
| $V_i$ | FDM cell volume | $\mathrm{m^3}$ |
| $w_i^{\mathrm{lump}}$ | FEM lumped nodal integration weight | $\mathrm{m^3}$ |
| $g_i$ | assembled FEM residual at node $i$ | $\mathrm{J}$ |
| $i$ | discrete cell or node index | $1$ |
| $\Delta x,\Delta y,\Delta z$ | FDM cell sizes | $\mathrm{m}$ |
| $\partial_a$ | derivative with respect to coordinate $x_a$ | $\mathrm{m^{-1}}$ |
| $I$ | three-dimensional identity tensor | $1$ |

(interfacial-dmi-assumptions-and-validity)=
## Assumptions and validity

- The continuum coefficient `D` has units of $\mathrm{J\,m^{-2}}$. Multiplication by a spatial derivative gives the volume energy density.
- `M_s` is finite and positive; the field scales as $1/M_s$ and the energy has no hidden $\mu_0$.
- The public normal is either a finite non-zero 3-vector or a 3-component vector
  `MaterialParameterField` (`fm.fields.surface_normal`, `fm.fields.vector_function`,
  `fm.fields.sampled`). Both FEM and FP64 FDM normalize non-zero normals and reject degenerate
  vectors ($\|\mathbf n\| \le 10^{-8}$) fail-closed with `degenerate_normal_field`. On `FDM GPU`,
  `precision="single"` (`FP32`) accepts only the canonical $+\hat{\mathbf z}$ fast path and rejects
  tilted or curvilinear normals fail-closed with `spatial_material_requires_fp64`.
- A missing normal resolves to $(0,0,1)$ across both FDM and FEM.
- FDM uses centered differences and substitutes the center value for inactive/non-periodic missing
  neighbors. This is an implemented stencil closure, not a general continuum boundary proof.
- FEM evaluates the weak residual at quadrature points and projects the field with lumped mass.
- FEM `Dind_field` length and finite values are validated against the resolved mesh; it is not an
  arbitrary-length Python interpolation array.

(interfacial-dmi-python-api)=
## Python API

The constructor and IR contract are in
{doc}`../../../python-api/interactions/interfacial-dmi`. In the stage-first body API, assigning
`Dind` activates the interfacial-DMI term. This complete thin-film scenario starts from a Néel
skyrmion texture, declares the canonical FDM interface orientation implicitly as $+\hat{\mathbf z}$,
and records the realized DMI field and energy during relaxation.

```python
# %% Imports and units
import fullmag as fm

nm = 1.0e-9

# %% Thin-film FDM study
study = fm.study("interfacial_dmi_neel_skyrmion")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(cell_size=(2 * nm, 2 * nm, 1 * nm))

# %% Geometry, material, initial texture, and interactions
film = study.geometry(
    fm.Box(size=(128 * nm, 128 * nm, 1 * nm), name="film"),
    name="film",
)
film.Ms = 5.8e5
film.Aex = 15.0e-12
film.Dind = 3.0e-3
film.alpha = 0.3
film.m = fm.texture.neel_skyrmion(
    radius=24 * nm,
    wall_width=8 * nm,
    chirality=1,
    core_polarity=-1,
)
study.exchange()
study.demag()

# %% Ordered relaxation stage and DMI observables
study.stages.add_relax(
    stage_id="relax_skyrmion",
    algorithm="projected_gradient_bb",
    max_steps=2_000,
    tolT=1.0e-6,
).autosave(
    fm.StageAutosave(
        table=fm.TableAutosave(
            every_steps=20,
            quantities=[
                "step",
                "mx",
                "my",
                "mz",
                "e_ex",
                "e_demag",
                "e_dmi",
                "e_total",
                "max_torque_T",
            ],
        ),
        fields=[fm.FieldAutosave("H_dmi", every_steps=50)],
    )
)
```

The public interaction matrix is:

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `InterfacialDMI.D` | `float` | `required` | $\mathrm{J\,m^{-2}}$ | finite | scalar interfacial DMI coefficient and chirality sign | FDM/FEM CPU/GPU | `energy_terms[].D` for `kind=interfacial_dmi` |
| `InterfacialDMI.interface_normal` | `Sequence[float] \| MaterialParameterField \| None` | `None` | $1$ | length 3 finite non-zero or 3-component vector field (`surface_normal`, `vector_function`, `sampled`); FDM GPU FP32 $+\hat{\mathbf z}$ only | interface symmetry axis or curvilinear normal field | FDM CPU/GPU (FP64) & FEM CPU/GPU (FP64) arbitrary/curvilinear; FDM GPU FP32 $+\hat{\mathbf z}$ | `energy_terms[].interface_normal` or `interface_normal_field` |
| `Material.Dind` | `float \| None` | `None` | $\mathrm{J\,m^{-2}}$ | finite when supplied; FEM planner resolves active value | material-owned scalar iDMI coefficient | FEM CPU/GPU; not a native FDM scalar route | `materials[].interfacial_dmi` |
| `Material.Dind_field` | `list[float] \| None` | `None` | $\mathrm{J\,m^{-2}}$ | FEM node cardinality and finite values validated downstream | spatial nodal iDMI coefficient | FEM CPU/GPU | `materials[].dind_field` |

(interfacial-dmi-problem-ir)=
## ProblemIR

An explicit term lowers to:

```json
{"kind": "interfacial_dmi", "D": 0.003, "interface_normal": [0.0, 0.0, 1.0]}
```

If the normal is omitted, the key is absent in Python IR and the FEM planner resolves the
normalized default. A material-owned route is separate:

```json
{"interfacial_dmi": 0.003, "dind_field": null}
```

The explicit term and material fallback are alternative resolution inputs, not summed energy
terms. Requested intent, normalized normal, coefficient location, solver, device, precision, and
output decisions belong in resolved provenance.

(interfacial-dmi-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

Canonical script export preserves whether the user authored an explicit `InterfacialDMI` term,
a curvilinear `interface_normal_field` (`surface_normal`, `vector_function`, `sampled`), or
material-owned `Dind`/`Dind_field`. Resolved execution records the backend-selected coefficient
route, normalized normal or normal-buffer SHA-256, and operator variant (`+z` stencil vs.
Bond-Moriya on FDM; quadrature CSR on FEM).

Validation errors include non-finite coefficients, malformed or degenerate normals
(`degenerate_normal_field`), `FDM GPU` FP32 curvilinear requests (`spatial_material_requires_fp64`),
duplicate iDMI terms, invalid `Dind_field` cardinality or values, missing FEM mesh/context, and
missing GPU-resident buffers. Unsupported combinations are planner/runtime errors, not silent
fallbacks.

(interfacial-dmi-discrete-realization)=
## Discrete realization

### FDM CPU

For active cell $i$ the double-precision reference (`crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs`) uses

```{math}
:label: eq-interfacial-dmi-fdm-field
\mathbf H_{\mathrm i,i}=\frac{2D}{\mu_0M_{s,i}}
\begin{bmatrix}\delta_xm_z\\\delta_ym_z\\-(\delta_xm_x+\delta_ym_y)\end{bmatrix}_i,
\qquad
E_{\mathrm i}^{\mathrm{FDM}}=\sum_{i\in\mathcal A}D
\left[m_z(\delta_xm_x+\delta_ym_y)-m_x\delta_xm_z-m_y\delta_ym_z\right]_iV_i.
```

The FDM stencil estimates the in-plane derivatives in each active cell. Open faces also receive the boundary correction described below.

$\delta_x$ and $\delta_y$ use $1/(2\Delta x)$ and $1/(2\Delta y)$. Periodic axes wrap;
inactive or non-periodic missing neighbors are replaced by the center cell. Inactive cells have
zero field and energy. For general tilted or spatially varying curvilinear normals
$\mathbf d_i = D_i\hat{\mathbf n}_i$, `interfacial_dmi_field` executes the conservative arithmetic-averaged
**Bond-Moriya** operator (with optional T0+ cut-cell apertures $f_{i\to j}$ and vacuum isolation),
which agrees with Eq. {eq}`eq-interfacial-dmi-fdm-field` to $<10^{-14}$ when
$\mathbf d_i = (0, 0, D)^{\mathsf T}$; see {doc}`/physics/curvilinear-geometries`.

### FDM GPU

FP64 and FP32 CUDA `combine_effective_field` kernels compute the canonical $+\hat{\mathbf z}$
stencil, periodic neighbor indices, inactive-neighbor clamping, and $2/(\mu_0M_s)$ scaling in the
fused effective field, while `dmi_energy_blocks_kernel` computes the density and volume reduction.
For arbitrary tilted or curvilinear normal fields $\mathbf d_i = D_i\hat{\mathbf n}_i$, FP64 CUDA
executes the conservative Bond-Moriya device kernel (`dmi_bond_moriya.cuh`, SoA `dmi_d{x,y,z}`)
across single-grid, multilayer, `EDEN_DMI`, and PGBB relaxation paths (verified on RTX 4080 SUPER
with `compute-sanitizer`: `0 errors`); requesting FP32 for non-$+\hat{\mathbf z}$ or curvilinear
DMI fails closed with `spatial_material_requires_fp64`.

### FEM CPU

The MFEM path interpolates $\mathbf m_q$ and $\nabla\mathbf m_q$, averages nodal `Dind_field` when
present, and accumulates

```{math}
:label: eq-interfacial-dmi-fem-residual
R_{\mathrm i,h}(\mathbf m_h;\mathbf v_h)=\sum_{e,q}w_{e,q}
\left[\frac{\partial w_{\mathrm i}}{\partial\mathbf m}\cdot\mathbf v_h
+\frac{\partial w_{\mathrm i}}{\partial\nabla\mathbf m}:\nabla\mathbf v_h\right]_{e,q}.
```

The FEM residual sums the variation at quadrature points. Each weight $w_{e,q}$ includes the element integration weight.

The effective field is recovered from the residual by

```{math}
:label: eq-interfacial-dmi-fem-projection
\mathbf H_{\mathrm i,h,i}=-\frac{\mathbf g_{\mathrm i,h,i}}
{\mu_0M_{s,i}w_i^{\mathrm{lump}}}.
```

The nodal residual $\mathbf g_{\mathrm i,h,i}$ is converted to a field using the local saturation magnetization and lumped mass.

The energy is the direct quadrature sum of $w_{\mathrm i}$, not a second reduction of the
projected field. Missing MFEM context, FE space, mesh, or lumped mass is a fail-closed error.

### FEM GPU

Production FEM GPU dynamics and relaxation execute the **unified preassembled skew-symmetric CSR
GPU DMI operator** (`dmi_csr_operator.cpp::build_gpu_dmi_csr_from_mfem` and
`dmi_csr_kernels.cu::fullmag_cuda_dmi_csr_field_energy`). At setup, `build_gpu_dmi_csr_from_mfem`
reduces the exact MFEM weak residual into skew-symmetric edge vectors
$\mathbf d_{ij}^{\mathrm{int}} = \mathbf g_{ij}^{\mathrm{int}} \times \hat{\mathbf n}$ across
`tet4`, 2D periodic `tet4` ($P^{\mathsf T} D P$), `prism6` (including `pure_prism_p2`), and
`mixed` (`prism6 + pyramid5 + tet4`) meshes—supporting arbitrary normalized $\hat{\mathbf n}$ and
spatially varying `Dind_field`. Each RK stage launches row-wise SpMV (`1 thread = 1 row`, zero
global `atomicAdd` contention) with `energy_block_sums = nullptr` on intermediate RK stages
(`2.54×` faster on short-range RK benchmarks), deadlock-free predicated `cub::BlockReduce`
(`2.17×`) for accepted-step energies, compensated double-double (`gpu_relax_dd`) chord
differences for PGBB/NCG Armijo line searches, and single-launch fused `H_eff` composition. The
legacy `tet4`-only `dmi_element_residual_kernel` remains intact solely for standalone oracle
unit tests. Missing resources are fail-closed errors; no CPU fallback is implied. See
{ref}`numerical-methods-performance-fem-gpu-demag` and
{ref}`numerical-methods-performance-fem-gpu-kernels`.

### Backend matrix

| Solver | Device | Status | Realization |
|---|---|---|---|
| FDM | CPU | reference | Centered differences (`+z` fast path) and conservative Bond-Moriya + T0+ cut-cell for arbitrary/curvilinear $\mathbf d_i$. |
| FDM | GPU | implemented | FP64/FP32 $+\hat{\mathbf z}$ fused kernels + FP64 CUDA Bond-Moriya (`dmi_bond_moriya.cuh`, RTX 4080 SUPER verified, 0 memcheck errors; FP32 curvilinear fail-closed). |
| FEM | CPU | implemented | MFEM weak residual and quadrature CSR (`order=2` `tet4`, `order=3` `prism6`/`pyramid5`/`hex8`) supporting arbitrary and curvilinear `dmi_normal_field`. |
| FEM | GPU | implemented | Unified CSR GPU DMI (`dmi_csr_*`) across `tet4`/`prism6`/`mixed`/2D periodic + curvilinear $\mathbf d_e(q)$ quadrature assembly; RTX 4080 SUPER parity `h_rel <= 6.59e-16` (uniform) and `< 1e-12` (curvilinear `prism6` shell). |

### Observables

| Observable | Kind | SI unit | Meaning |
|---|---|---|---|
| `H_dmi` | vector field | $\mathrm{A\,m^{-1}}$ | total DMI field, potentially combining bulk and interfacial terms |
| `H_DMI` | vector field | $\mathrm{A\,m^{-1}}$ | FEM interfacial field |
| `E_dmi` | scalar | $\mathrm{J}$ | iDMI energy contribution |
| `eden_dmi` | spatial scalar | $\mathrm{J\,m^{-3}}$ | local iDMI density |

(interfacial-dmi-implementation-mapping)=
## Implementation mapping

Responsibilities are split across the stack: `InterfacialDMI` and `Material` own authoring,
`plan_fdm` owns strict $+\hat{\mathbf z}$ legality, `plan_fem` owns normal and material-field
resolution, FDM CPU/CUDA own stencil evaluation and reductions, and FEM CPU/CUDA own weak
residuals, unified CSR operator assembly, device SpMV/CUB reductions, and lumped projection.

(interfacial-dmi-validation)=
## Validation

Verify uniform magnetization gives zero volume field and density; $D\to-D$ reverses field and
energy; linear $m_z(x,y)$ reproduces field signs; chiral wall reflection changes energy sign;
FEM satisfies $-\mu_0\sum_iM_{s,i}w_i^{\mathrm{lump}}\mathbf H_i\cdot\mathbf v_i=R_{\mathrm i,h}$;
finite differences of FEM energy match the residual; tilted FEM normals are normalized; and
non-`+z` FDM normals are rejected. On FEM GPU (NVIDIA GeForce RTX 4080 SUPER, SM `89-real`),
`fem_cuda_csr_dmi_prism_contract` (`compute-sanitizer --tool memcheck`: 0 errors) verifies
oblique-normal interfacial DMI parity $h_{\mathrm{rel}} \le 6.59 \times 10^{-16}$ and
$E_{\mathrm{rel}} \le 4.76 \times 10^{-14}$ vs CPU MFEM across `tet4`, 2D periodic `tet4`,
`prism6`, and `mixed` meshes (`2,097×` faster than CPU MFEM on `prism6_120x120x2`; `1.67×–3.33×`
faster than legacy `tet4` GPU).

(interfacial-dmi-limitations)=
## Limitations

- On `FDM GPU`, `precision="single"` (`FP32`) supports only the canonical $+\hat{\mathbf z}$
  interface normal; arbitrary or curvilinear normal fields require `precision="double"` (`FP64`)
  and fail closed otherwise (`spatial_material_requires_fp64`).
- General 9-component Lifshitz tensors and curvilinear $D_{2d}$ symmetries remain deferred (see
  {doc}`/physics/curvilinear-geometries` for full curvilinear $C_{nv}$ support and limits).
- `Dind_field` is currently a FEM material realization, whereas FDM curvilinear DMI consumes
  resolved per-cell `dmi_vector_field` ($\mathbf d_i = D_i\hat{\mathbf n}_i$).
- Explicit user-selectable non-natural DMI boundary operators are not implemented here.

(interfacial-dmi-scientific-bibliography)=
## Scientific bibliography

1. S. Rohart and A. Thiaville, “Skyrmion confinement in ultrathin film nanostructures in the presence of Dzyaloshinskii-Moriya interaction,” *Physical Review B* **88**(18), 184422 (2013). [doi:10.1103/PhysRevB.88.184422](https://doi.org/10.1103/PhysRevB.88.184422) | [arXiv:1310.0666](https://arxiv.org/abs/1310.0666).
2. A. Fert, V. Cros, and J. Sampaio, “Skyrmions on the track,” *Nature Nanotechnology* **8**(3), 152–156 (2013). [doi:10.1038/nnano.2013.29](https://doi.org/10.1038/nnano.2013.29).
3. A. N. Bogdanov and U. Rößler, “Chiral Symmetry Breaking in Magnetic Thin Films and Multilayers,” *Physical Review Letters* **87**(3), 037203 (2001). [doi:10.1103/PhysRevLett.87.037203](https://doi.org/10.1103/PhysRevLett.87.037203) | [Open-access repository](https://doi.org/10.17877/de290r-6428).

(interfacial-dmi-source-code-index)=
## Source-code index

| Claim/equation | Repository path | Stable symbol | Responsibility | Lane |
|---|---|---|---|---|
| Python term | [`packages/fullmag-py/src/fullmag/model/energy.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L128) | [`class InterfacialDMI`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L128) | constructor and term IR | Python |
| Material route | [`packages/fullmag-py/src/fullmag/model/structure.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L16) | [`class Material`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L16) | `Dind`/`Dind_field` IR | Python/FEM |
| Vector validation | [`packages/fullmag-py/src/fullmag/_validation.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/_validation.py#L292) | [`as_vector3`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/_validation.py#L292) | vector validation | Python |
| FDM plan | [`crates/fullmag-plan/src/fdm.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fdm.rs#L2512) | [`plan_fdm`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fdm.rs#L2512) | scalar resolution and legality | FDM |
| FDM normal | [`crates/fullmag-plan/src/fdm.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fdm.rs#L4221) | [`fdm_supports_interfacial_dmi_normal`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fdm.rs#L4221) | `+z` predicate | FDM |
| FEM plan | [`crates/fullmag-plan/src/fem.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fem.rs#L4287) | [`plan_fem`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fem.rs#L4287) | normal/material resolution | FEM |
| FEM normal | [`crates/fullmag-plan/src/fem.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fem.rs#L3730) | [`resolve_interfacial_dmi_normal`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fem.rs#L3730) | FEM default and normalization of interface normal | FEM |
| FEM material promotion | [`crates/fullmag-plan/src/fem.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fem.rs#L3783) | [`build_region_material_fields`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fem.rs#L3783) | FEM material `Dind` field promotion | FEM |
| FEM material checks | [`backends/fem/core/fem_material_fields.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/core/fem_material_fields.cpp#L238) | [`validate_material_fields`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/core/fem_material_fields.cpp#L238) | field length/value checks | FEM |
| FDM CPU field | [`crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs#L461) | [`interfacial_dmi_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs#L461) | centered-difference field | FDM CPU |
| FDM CPU energy | [`crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs#L86) | [`dmi_energy_from_soa`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs#L86) | cell-volume energy | FDM CPU |
| FDM FP64 | [`backends/fdm/gpu/cuda/interactions/demag_fp64.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/demag_fp64.cu#L244) | [`combine_effective_field_fp64_kernel`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/demag_fp64.cu#L244) | fused field | FDM GPU |
| FDM FP32 | [`backends/fdm/gpu/cuda/interactions/demag_fp32.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/demag_fp32.cu#L230) | [`combine_effective_field_fp32_kernel`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/demag_fp32.cu#L230) | fused field | FDM GPU |
| FDM energy | [`backends/fdm/gpu/cuda/runtime/reductions_fp64.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/runtime/reductions_fp64.cu#L1799) | [`reduce_dmi_energy_fp64`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/runtime/reductions_fp64.cu#L1799) | energy reduction | FDM GPU |
| FEM CPU | [`backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp#L30) | [`compute_interfacial_dmi_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp#L30) | residual/projection/energy | FEM CPU |
| FEM residual | [`backends/fem/src/dmi_weak_residual.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/src/dmi_weak_residual.cpp#L22) | [`dmi_accumulate_interfacial_residual`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/src/dmi_weak_residual.cpp#L22) | residual action | FEM CPU/GPU contract |
| FEM projection | [`backends/fem/src/dmi_weak_residual.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/src/dmi_weak_residual.cpp#L114) | [`dmi_project_lumped_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/src/dmi_weak_residual.cpp#L114) | field projection | FEM CPU |
| FEM CUDA CSR operator | [`backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp#L138) | [`build_gpu_dmi_csr_from_mfem`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp#L138) | unified CSR edge-vector assembly across `tet4`/`prism6`/`mixed`/periodic | FEM GPU |
| FEM CUDA CSR kernel | [`backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu#L331) | [`fullmag_cuda_dmi_csr_field_energy`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu#L331) | zero-atomic CSR SpMV, CUB block energy, and `energy_out=nullptr` RK gating | FEM GPU |
| FEM CUDA `tet4` oracle | [`backends/fem/gpu/cuda/interactions/dmi/dmi_kernels.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_kernels.cu#L116) | [`dmi_element_residual_kernel`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_kernels.cu#L116) | standalone `tet4` oracle residual and predicated CUB energy | FEM GPU |
| FEM CUDA field | [`backends/fem/gpu/cuda/integrators/rk/rk_dmi_fields.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_dmi_fields.cu#L173) | [`gpu_rk_compute_dmi_field_contributions`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_dmi_fields.cu#L173) | intermediate RK CSR field dispatch (`energy_block_sums=nullptr`) | FEM GPU |
| FEM CUDA energy | [`backends/fem/gpu/cuda/integrators/rk/rk_dmi_energy_reductions.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_dmi_energy_reductions.cu#L67) | [`gpu_rk_reduce_final_dmi_energy_terms`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_dmi_energy_reductions.cu#L67) | final accepted-step CSR DMI energy reduction | FEM GPU |
