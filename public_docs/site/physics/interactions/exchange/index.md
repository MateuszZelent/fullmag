---
title: Exchange interaction
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/physics/0400-fdm-exchange-demag-zeeman.md
---

(public-docs-physics-exchange)=
# Exchange interaction

:::{admonition} Qualification scope
:class: note

FullMag implements bulk exchange across FDM CPU, FDM CUDA, FEM CPU, and FEM CUDA. FEM GPU
exchange is qualified on RTX 4080 SUPER across `tet4`, `pure_prism_p2`, and `mixed` meshes
(including dual-path RK FMA vs relaxation compensated double-double kernels and default GPU
PGBB `bb_exchange_mass` preconditioning); current-revision executed-device qualification remains
open for FDM CUDA Exchange.
:::

## Solver and backend realizations

The four solver and device combinations use the same bulk model. Their discretization, precision, preconditioning and verification differ.

| Solver | Device | Status | Realization |
|---|---|---|---|
| FDM | CPU | reference | Double-precision six-neighbor SoA stencil (`fields/exchange.rs::exchange_field_add_into_soa`) and allocating heterogeneous link accessor (`cell_exchange_field`). |
| FDM | GPU | implemented | FP64/FP32 standard six-neighbor CUDA kernels (`exchange_fp64.cu`, `exchange_fp32.cu`) plus FP64-only T0/T1 sub-cell boundary corrections (`exchange_t0_fp64.cu`, `exchange_t1_fp64.cu`). |
| FEM | CPU | implemented | MFEM legacy sparse P1 $H^1$ stiffness assembly (`exchange_operator.cpp`) with lumped-mass default and optional CG consistent-mass projection (`exchange_mass_projection.cpp`). |
| FEM | GPU | implemented | FP64 CUDA CSR graph-Laplacian operator splitting explicit RK hardware FMA (`Compensated=false`, `8.02×` faster, parity `< 2e-15`) from relaxation compensated double-double (`Compensated=true`) + default GPU PGBB `bb_exchange_mass` preconditioning (`6.18×–10.52×` fewer steps, `2.82×–6.11×` faster); qualified on RTX 4080 SUPER. |

See {ref}`numerical-methods-performance-fem-gpu-kernels` for the FEM GPU dual-path exchange CSR
kernels, fused `H_eff` composition, and `bb_exchange_mass` PGBB preconditioning benchmarks.

(physics-interactions-exchange-index-problem-statement)=
## Physical problem

The exchange interaction penalizes spatial variation of the reduced magnetization
$\mathbf m=\mathbf M/M_s$. In the bulk model, positive exchange stiffness $A$ favours parallel magnetization in neighbouring regions. Exchange contributes an energy $E_{\mathrm{ex}}$ and a field $\mathbf H_{\mathrm{ex}}$. The field resists rapid changes in direction and helps determine how spin waves propagate.

This model applies to bulk exchange within conforming magnetic domains. Surface exchange, RKKY and interlayer coupling, atomistic exchange and nonconforming contacts require separate models.

(physics-interactions-exchange-index-governing-equations)=
## Governing equations

For magnetic domain $\Omega_m$, the implemented continuum energy is

```{math}
:label: eq-exchange-energy
E_{\mathrm{ex}}[\mathbf m]
=
\int_{\Omega_m} A(\mathbf x)\,\nabla\mathbf m:\nabla\mathbf m\,\mathrm dV
=
\int_{\Omega_m} A(\mathbf x)\sum_{q\in\{x,y,z\}}\lvert\nabla m_q\rvert^2\,\mathrm dV.
```

Exchange penalizes changes in magnetization direction between nearby points. The gradient measures those changes, and $A$ sets their energy cost. The integral gives the total exchange energy over the magnetic material.

The effective field follows the FullMag SI convention

```{math}
:label: eq-exchange-effective-field-definition
\mathbf H_{\mathrm{ex}}
=
-\frac{1}{\mu_0M_s}\frac{\delta E_{\mathrm{ex}}}{\delta\mathbf m}
=
\frac{2}{\mu_0M_s}\nabla\!\cdot\!\left(A\nabla\mathbf m\right).
```

The field is obtained by varying the energy. When $A$ varies in space, the divergence acts on $A$ as well as on the magnetization gradient. The expression applies inside a region where the fields are sufficiently smooth.

For constant $A$, this becomes

```{math}
:label: eq-exchange-constant-a
\mathbf H_{\mathrm{ex}}
=
\frac{2A}{\mu_0M_s}\nabla^2\mathbf m.
```

For uniform stiffness, the field is proportional to the Laplacian of $\mathbf m$. The Laplacian measures how the local magnetization differs from its surroundings.

The energy derivative and field must satisfy

```{math}
:label: eq-exchange-directional-derivative
\delta E_{\mathrm{ex}}[\mathbf m;\boldsymbol\eta]
=
-\mu_0\int_{\Omega_m}M_s\mathbf H_{\mathrm{ex}}\cdot\boldsymbol\eta\,\mathrm dV
=
2\int_{\Omega_m}A\nabla\mathbf m:\nabla\boldsymbol\eta\,\mathrm dV.
```

A small change $\boldsymbol\eta$ in magnetization gives the same energy variation whether calculated from the field or directly from the gradient energy. This identity provides a check on the sign and scale of the field.

The free-surface condition used by the implemented bulk operator is the natural zero-flux
condition

```{math}
:label: eq-exchange-neumann
A\,\partial_n\mathbf m
=
A(\nabla\mathbf m)\mathbf n
=
\mathbf 0
\qquad\text{on }\partial\Omega_m.
```

At a free surface, exchange has no flux through the boundary. The outward normal derivative of magnetization therefore vanishes when $A>0$. Other active surface interactions can change this condition.

```{figure} /_static/diagrams/exchange-fdm-stencil-vs-fem-weak.svg
:alt: Three-panel diagram comparing continuum exchange stiffness and natural Neumann boundary condition, the FDM six-neighbor stencil with inactive-neighbor clamping and FP64 T0/T1 sub-cell corrections, and the FEM P1 H1 weak form with lumped and consistent mass projections.
:width: 100%
:name: fig-exchange-fdm-stencil-vs-fem-weak
:figclass: fm-physics-figure

Continuum bulk exchange stiffness, six-neighbor FDM discretization with inactive-cell Neumann clamping and FP64 T0/T1 corrections, and conforming $H^1(\Omega_m)$ FEM stiffness assembly with lumped and consistent mass projections (Abert 2019; Vansteenkiste et al. 2014).
```

(physics-interactions-exchange-index-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Definition | SI unit |
|---|---|---:|
| $\mathbf M$ | magnetization | $\mathrm{A\,m^{-1}}$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mathbf m$ | reduced magnetization $\mathbf M/M_s$ | $1$ |
| $m_q$ | Cartesian component of $\mathbf m$ | $1$ |
| $A(\mathbf x)$ | bulk exchange stiffness | $\mathrm{J\,m^{-1}}$ |
| $\mu_0$ | vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $E_{\mathrm{ex}}$ | exchange energy | $\mathrm{J}$ |
| $\mathbf H_{\mathrm{ex}}$ | exchange effective field | $\mathrm{A\,m^{-1}}$ |
| $\Omega_m$ | magnetic integration domain | $\mathrm{m^3}$ |
| $\partial\Omega_m$ | magnetic integration boundary | $\mathrm{m^2}$ |
| $\mathbf n$ | outward unit normal | $1$ |
| $\boldsymbol\eta$ | admissible magnetization variation | $1$ |
| $i,j$ | discrete cell or node indices | $1$ |
| $N_6(i)$ | six Cartesian neighbors of FDM cell $i$ | $1$ |
| $r_i$ | material-region index of cell $i$ | $1$ |
| $A_{r_ir_j}$ | realized exchange coefficient of FDM link $i\!\leftrightarrow\!j$ | $\mathrm{J\,m^{-1}}$ |
| $\Delta_{ij}$ | center-to-center grid spacing along link $i\!\leftrightarrow\!j$ | $\mathrm{m}$ |
| $V_i$ | FDM cell volume | $\mathrm{m^3}$ |
| $\varphi_i$ | magnetic volume fraction of cell $i$ | $1$ |
| $f_{i\to j}$ | directed magnetic face fraction | $1$ |
| $\delta_{i,d}$ | T1 boundary distance correction on side $d$ | $\mathrm{m}$ |
| $\delta_{\min}$ | positive lower bound applied to T1 boundary distances | $\mathrm{m}$ |
| $\varphi_{\mathrm{floor}}$ | positive lower bound applied to magnetic volume fraction | $1$ |
| $\phi_i$ | scalar FEM basis function | $1$ |
| $K_A$ | exchange stiffness matrix | $\mathrm{J}$ |
| $M_V$ | geometric FEM mass matrix | $\mathrm{m^3}$ |
| $M_{M_s}$ | saturation-weighted FEM mass matrix | $\mathrm{A\,m^2}$ |
| $\mathbf q$ | consistent-mass projected exchange residual | $\mathrm{T}$ |
| $V_i^{\mathrm{lump}}$ | lumped nodal FEM volume | $\mathrm{m^3}$ |

(physics-interactions-exchange-index-assumptions-and-validity)=
## Assumptions and validity

- Continuum micromagnetics is assumed; the mesh must resolve the relevant exchange length and
  magnetization variation.
- Geometry coordinates are interpreted in metres. The Python authoring path emits SI geometry, but
  the native FEM mesh importer does not independently attach a unit tag to coordinates.
- The reduced magnetization is expected to remain normalized by the surrounding solver contract.
- The bulk free boundary is homogeneous Neumann. User-selected exchange Dirichlet data are not part
  of the current public `Exchange()` term.
- A conforming FEM H1 space makes $\mathbf m$ continuous across conforming material interfaces;
  the weak form implies normal flux continuity. This is not a model for discontinuous inter-body
  contact exchange.
- FDM sub-cell corrections T0 and T1 are separate FP64 CUDA realizations. They must not be inferred
  for the CPU reference lane or FP32 CUDA lane.

(python-authoring)=
(physics-interactions-exchange-index-python-api)=
## Python authoring and canonical ProblemIR

Exchange has no numerical parameter on `Exchange()` itself. The physical coefficient belongs to
the material: `Material.A` is the bulk exchange stiffness in
$\mathrm{J\,m^{-1}}$, while `Material.Ms` is the saturation magnetization in
$\mathrm{A\,m^{-1}}$. This separation is intentional: the energy-term list enables the
interaction, and each magnetic material supplies the coefficient used on its domain.

### Executable user workflow: study and stages

A user script declares one study and appends its stages in order. Each stage captures the physical model at the time it is added.

The following block is both a regular Python script and a Jupyter-compatible sequence of `# %%`
cells. It builds an exchange-only study with relaxation followed by a physical-time run.
Exchange is active by default. The material assignment `body.Aex = ...` supplies the stiffness;
it does not need a matching `study.exchange()`. An intentional exchange-free model must call
`study.disable_exchange()`.

```python
# %% Imports and SI constants
import fullmag as fm

nm = 1.0e-9

study = fm.study("exchange_only")
study.engine("fdm")
study.objects.mesh.defaults(cell_size=(2 * nm, 2 * nm, 1 * nm))

# %% Geometry and material
body = study.geometry(fm.Box(40 * nm, 20 * nm, 5 * nm), name="film")
body.Ms = 800.0e3       # A/m
body.Aex = 13.0e-12     # J/m
body.alpha = 0.01       # dimensionless
body.m = fm.texture.uniform(1.0, 0.0, 0.0)

# %% Ordered execution pipeline
study.stages.add_relax(
    stage_id="relax",
    tolT=1.0e-6,
    dt=1.0e-15,
    max_steps=50_000,
)
study.stages.add_run(stage_id="run", until=1.0e-9)
```

`study.stages` is the public execution pipeline. `relax` and `run` are separate stages with
different stopping variables and provenance. The selected solver, device, precision, mesh, and
resolved outputs are determined by the planner/runtime; the Python stage declarations preserve the
requested intent.

### Interaction and material lowering

The JSON below shows how the script represents exchange and material values after conversion to SI. The planner later resolves the requested backend policy against the installed capabilities and execution context.

### Object-level interaction fragment

Use this small fragment when inspecting the canonical interaction and material records without
constructing a second simulation workflow:

```python
# %% Inspect exchange and its material coefficients
import fullmag as fm

study = fm.study("exchange_object_inspection")
study.engine("fdm")
inspection_body = study.geometry(fm.Box(1.0e-9, 1.0e-9, 1.0e-9), name="inspection")
inspection_body.Ms = 800.0e3
inspection_body.Aex = 13.0e-12
study.stages.add_run(stage_id="inspection", until=1.0e-12)

exchange = fm.Exchange()
material = fm.Material(
    name="Permalloy",
    Ms=800.0e3,
    A=13.0e-12,
    alpha=0.01,
)
assert exchange.to_ir() == {"kind": "exchange"}
print(material.to_ir())
```

### Exchange-facing parameter reference

#### `Exchange()`

| Parameter | Type | Default | SI unit | Validation and meaning | Backend support |
|---|---|---|---|---|---|
| *(none)* | — | — | — | Enables bulk exchange and lowers exactly to `{"kind": "exchange"}`. Supplying any argument is a Python `TypeError`. | FDM CPU reference, FDM CUDA, FEM CPU, and FEM CUDA, subject to the lane qualifications below. |

#### `Material(...)` parameters relevant to Exchange

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `Material.Ms` | `float` | `required` | $\mathrm{A\,m^{-1}}$ | `finite and > 0` | Saturation magnetization; exchange field scales through $1/M_s$. | `all lanes; spatial realization differs` | `materials[].saturation_magnetisation` |
| `Material.A` | `float` | `required` | $\mathrm{J\,m^{-1}}$ | `finite and > 0; unusual-SI warning outside [1e-14, 1e-8]` | Bulk exchange stiffness; no silent unit conversion. | `all lanes; heterogeneous realization differs` | `materials[].exchange_stiffness` |
| `Material.Ms_field` | `list[float] \| None` | `None` | $\mathrm{A\,m^{-1}}$ | `mesh cardinality and lane legality validated downstream` | Optional spatial values overriding scalar `Ms`. | `FEM lanes and allocating FDM CPU reference; persistent FDM SoA/native CUDA do not realize it` | `materials[].ms_field` |
| `Material.A_field` | `list[float] \| None` | `None` | $\mathrm{J\,m^{-1}}$ | `mesh cardinality and lane legality validated downstream` | Optional spatial values overriding scalar `A`; not an FDM pair-coefficient LUT. | `FEM lanes and allocating FDM CPU reference; persistent FDM SoA/native CUDA do not realize it` | `materials[].a_field` |

### Exchange observables

| Observable | Kind | SI unit | Legality |
|---|---|---|---|
| `H_ex` | field | $\mathrm{A\,m^{-1}}$ | Requires `Exchange()` and an executable path that can materialize the field. |
| `E_ex` | scalar | $\mathrm{J}$ | Requires `Exchange()` and an executable path that can materialize the scalar. |

### FDM boundary controls relevant to Exchange

| Python | Type | Default | SI unit | Meaning and validation |
|---|---|---|---|---|
| `FDM.boundary_correction` | `str \| None` | `None` | $1$ | Optional `T0`/`T1`-family sub-cell policy. Support differs by precision and device as documented below. |
| `FDM.boundary_phi_floor` | `float \| None` | `None` | $1$ | Optional lower bound $\varphi_{\mathrm{floor}}$ with strict domain $0<\varphi_{\mathrm{floor}}<1$. |
| `FDM.boundary_delta_min` | `float \| None` | `None` | $\mathrm{m}$ | Optional T1 distance floor $\delta_{\min}\geq0$; zero is accepted. |

### Supporting Python API

The constructors used by the executable example are documented in their canonical owner pages:
{doc}`../../../python-api/materials/material`, {doc}`../../../python-api/geometry/primitives`,
{doc}`../../../python-api/magnets-and-textures/ferromagnet`,
{doc}`../../../python-api/magnets-and-textures/uniform-texture`,
{doc}`../../../python-api/studies/time-evolution`, {doc}`../../../python-api/dynamics/llg`,
{doc}`../../../python-api/outputs/fields-and-scalars`,
{doc}`../../../python-api/discretization/discretization-hints`,
{doc}`../../../python-api/discretization/fdm`, {doc}`../../../python-api/discretization/fem`, and
{doc}`../../../python-api/problem/problem`. General lowering and canonical-model framing live in
{doc}`../../../python-api/problem/problem-ir`.

(physics-interactions-exchange-index-problem-ir)=
### Canonical ProblemIR excerpt

The example lowers the Exchange-relevant sections exactly as follows (JSON numbers are SI):

```json
{
  "materials": [
    {
      "name": "Permalloy",
      "saturation_magnetisation": 800000.0,
      "exchange_stiffness": 1.3e-11,
      "damping": 0.01,
      "ms_field": null,
      "a_field": null
    }
  ],
  "energy_terms": [
    {"kind": "exchange"}
  ],
  "study": {
    "kind": "time_evolution",
    "dynamics": {
      "kind": "llg",
      "gyromagnetic_ratio": 221100.0,
      "integrator": "auto",
      "fixed_timestep": null
    },
    "sampling": {
      "outputs": [
        {"kind": "field", "name": "H_ex", "every_seconds": 1e-12},
        {"kind": "scalar", "name": "E_ex", "every_seconds": 1e-12}
      ]
    }
  },
  "backend_policy": {
    "requested_backend": "auto",
    "execution_precision": "double",
    "discretization_hints": {
      "fdm": {"cell": [2e-9, 2e-9, 1e-9], "default_cell": [2e-9, 2e-9, 1e-9]},
      "fem": {"order": 1, "hmax": 2e-9, "mesh": null},
      "hybrid": null
    }
  },
  "validation_profile": {"execution_mode": "strict"}
}
```

The excerpt intentionally omits unrelated `null` material fields and geometry detail; it is not a
replacement schema. The complete object printed by the Python block is the authoritative payload.

(physics-interactions-exchange-index-round-trip-and-failure-semantics)=
### Python-to-IR mapping and failure semantics

| Python authoring value | Canonical IR location | Planner/runtime consequence |
|---|---|---|
| `fm.Exchange()` | `energy_terms[].kind = "exchange"` | Lowering preserves every authored term; FDM and FEM planners reject a second Exchange declaration with `Exchange is declared more than once`. |
| `Material.A` | `materials[].exchange_stiffness` | Supplies $A$ in $\mathrm{J\,m^{-1}}$; no unit conversion or harmonic-mean promise is added by lowering. |
| `Material.Ms` | `materials[].saturation_magnetisation` | Supplies $M_s$ in $\mathrm{A\,m^{-1}}$. |
| `Material.A_field` | `materials[].a_field` | Requests spatial exchange stiffness; unsupported lane combinations fail capability/validation checks. |
| `Material.Ms_field` | `materials[].ms_field` | Requests spatial saturation magnetization; mesh cardinality and lane support remain explicit. |
| `SaveField("H_ex", ...)` | `study.sampling.outputs[]` field record | Rejected if Exchange is absent or the selected executable path cannot materialize the field. |
| `SaveScalar("E_ex", ...)` | `study.sampling.outputs[]` scalar record | Rejected if Exchange is absent or the selected executable path cannot materialize the scalar. |
| FDM/FEM hints | `backend_policy.discretization_hints` | Preserve both authored hints. They do not claim which backend actually ran. |

Python conversion preserves requested intent in `ProblemIR`. Planning records the resolved execution, including the backend, device, precision and exchange implementation. Validation errors in constructors or conversion are reported before planning. Unsupported combinations fail during capability validation. Setting `A` alone stores a material property. The exchange term is active when the study also declares `Exchange()`.

(physics-interactions-exchange-index-discrete-realization)=
## Discrete realization by solver and device

### FDM / CPU — double-precision reference lane

This lane is `CpuReference`; it is executable and useful as an oracle, but it is not FullMag's
production FDM backend. The persistent runtime path uses a structure-of-arrays, six-neighbor,
uniform-material stencil:

```{math}
:label: eq-fdm-cpu-exchange-field
\mathbf H_{\mathrm{ex},i}
=
\frac{2A}{\mu_0M_s}
\sum_{d\in\{x,y,z\}}
\frac{\mathbf m_{i+d}-2\mathbf m_i+\mathbf m_{i-d}}{\Delta d^2}.
```

The stencil compares the central cell with its two neighbours along each Cartesian axis. Each second difference is divided by the squared cell spacing along that axis.

Open or inactive neighbors are replaced by the center magnetization, which yields zero normal
exchange flux. Enabled periodic axes wrap the neighbor index. The hot runtime stencil uses `f64`.
The production reference path is
`crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs` —
`exchange_field_add_into_soa`; the richer allocating comparison path is the
same file — `cell_exchange_field`.

The allocating reference accessor also contains a heterogeneous link form

```{math}
:label: eq-fdm-cpu-heterogeneous-link
\mathbf H_{\mathrm{ex},i}
=
\sum_{j\in N_6(i)}
\frac{2A_{ij}}{\mu_0M_{s,i}\Delta_{ij}^{2}}
(\mathbf m_j-\mathbf m_i),
\qquad
A_{ij}=\begin{cases}
\dfrac{2A_iA_j}{A_i+A_j},&A_iA_j>0,\\[4pt]
0,&A_iA_j=0.
\end{cases}
```

The reference accessor weights each neighbour difference by the link stiffness $A_{ij}$. For positive stiffness on both sides, the harmonic mean represents the two materials along the link. A link with zero stiffness on either side contributes zero.

That accessor does **not** establish heterogeneous production stepping: the persistent SoA path
uses the scalar material values and does not consume explicit inter-region pair overrides. This is
a documented implementation limitation, not a promised fallback.

### FDM / GPU — native CUDA production implementation

The standard FP64 and FP32 kernels implement

```{math}
:label: eq-fdm-gpu-exchange-field
H_{\mathrm{ex},i}^{q}
=
\frac{2}{\mu_0M_s}
\sum_{j\in N_6(i)}
A_{r_ir_j}\frac{m_j^q-m_i^q}{\Delta_{ij}^{2}},
\qquad q\in\{x,y,z\}.
```

The CUDA stencil evaluates this difference for each component $q$. The coefficient $A_{r_ir_j}$ comes from the region-pair lookup table used by the kernel.

The realized pair coefficient comes from the native exchange lookup table. A caller-supplied table
is copied as supplied; FullMag does not infer a heterogeneous harmonic mean from per-region values
inside the CUDA kernel. Open boundaries clamp to the center; periodic axes wrap for the standard
stencil. FP64 uses double state and arithmetic. FP32 uses float state/field arithmetic while the
energy reduction accumulates in FP64.

Each positive Cartesian link is counted once in the standard discrete energy:

```{math}
:label: eq-fdm-gpu-exchange-energy
E_{\mathrm{ex},h}
=
\sum_i\sum_{d\in\{+x,+y,+z\}}
A_{r_ir_j}\,\varphi_iV_i
\frac{\lVert\mathbf m_j-\mathbf m_i\rVert^2}{\Delta d^2}.
```

The sum counts each positive-direction link once. The cell volume $V_i$ and magnetic fraction $\varphi_i$ weight the squared change in magnetization.

#### FDM GPU T0 sub-cell correction — FP64 only

```{math}
:label: eq-fdm-gpu-t0-field
\mathbf H_{\mathrm{ex},i}^{T0}
=
\frac{2}{\mu_0M_s\max(\varphi_i,\varphi_{\mathrm{floor}})}
\sum_j A_{ij}f_{i\to j}
\frac{\mathbf m_j-\mathbf m_i}{\Delta_{ij}^{2}}.
```

The T0 correction weights each neighbour contribution by the magnetic face fraction $f_{i\to j}$. The volume fraction in the denominator scales the result to the magnetic part of the cell and is bounded below by $\varphi_{\mathrm{floor}}$.

#### FDM GPU T1 sub-cell correction — FP64 only

For the positive-side link on axis $d$, the exact implemented contribution is

```{math}
:label: eq-fdm-gpu-t1-field
\mathbf H_{i\leftarrow j}^{T1}
=
\frac{2A_{ij}}{\mu_0M_s\max(\varphi_i,\varphi_{\mathrm{floor}})}
\frac{2(\mathbf m_j-\mathbf m_i)}
{\Delta d\,[\Delta d+\max(\delta_{i,-d},\delta_{\min})]}.
```

The T1 expression adjusts the distance used for the positive-side link. The lower bound $\delta_{\min}$ prevents the boundary-distance correction from falling below its configured value.

T0/T1 do not consume periodic flags. FP32 rejects sub-cell correction rather than silently using a
different model. The staged multilayer CUDA path is layer-local, supports FP64 and FP32 entry
points, and presently has no cross-layer exchange, region LUT, or periodic exchange.
The standard device kernels are
`backends/fdm/gpu/cuda/interactions/exchange_fp64.cu` —
`exchange_field_fp64_kernel` and
`backends/fdm/gpu/cuda/interactions/exchange_fp32.cu` —
`exchange_field_fp32_kernel`; T0 and T1 are separate symbols in `exchange_t0_fp64.cu` and
`exchange_t1_fp64.cu`.

### FEM / CPU — native MFEM implementation

FullMag uses one scalar continuous P1 H1 space for each Cartesian component and assembles the
positive-semidefinite diffusion operator

```{math}
:label: eq-fem-exchange-stiffness
(K_A)_{ij}
=
\int_{\Omega_m}A\nabla\phi_i\cdot\nabla\phi_j\,\mathrm dV.
```

The matrix entry couples two basis functions through their gradients. Its assembly integrates the exchange stiffness over magnetic elements.

Current production assembly is MFEM `AssemblyLevel::LEGACY`: a fully assembled sparse matrix, not
partial assembly and not a libCEED exchange operator. The default lumped projection is

```{math}
:label: eq-fem-cpu-lumped-field
H_{\mathrm{ex},i}^{q}
=
-\frac{2(K_Am_q)_i}
{\mu_0M_{s,i}(M_V\mathbf 1)_i}.
```

The matrix-vector product gives the discrete energy gradient for component $q$. The lumped nodal volume $(M_V\mathbf 1)_i$ and local saturation magnetization convert it to field strength.

The CPU-only consistent-mass option solves

```{math}
:label: eq-fem-cpu-consistent-field
M_{M_s}\mathbf q_q=K_A\mathbf m_q,
\qquad
\mathbf H_{\mathrm{ex},q}=-\frac{2}{\mu_0}\mathbf q_q,
\qquad
(M_{M_s})_{ij}=\int_{\Omega_m}M_s\phi_i\phi_j\,\mathrm dV.
```

The consistent projection uses a mass matrix weighted by $M_s$. Solving the matrix equation spreads the residual across the finite-element basis before converting it to the exchange field.

The consistent solve uses MFEM conjugate gradients with relative tolerance $10^{-10}$, zero
absolute tolerance, and at most 200 iterations. Forms are restricted to magnetic elements;
air-only nodes are zeroed. Periodicity is imposed by aggregating residual and mass over reduced-node
equivalence classes and lifting the field back to full nodes.
Assembly is implemented by
`backends/fem/cpu/mfem/interactions/exchange_operator.cpp` —
`initialize_exchange_operator_mfem`; field/energy evaluation is in `exchange_field.cpp` —
`compute_exchange_for_magnetization`, and the optional consistent projection is in
`exchange_mass_projection.cpp` — `apply_exchange_component_mass_projection`.

### FEM / GPU — MFEM assembly plus dual-path CUDA CSR kernels and `bb_exchange_mass`

FEM GPU Exchange is FP64. Setup assembles the legacy sparse operator through MFEM on the host,
canonicalizes it as a symmetric graph Laplacian ($\sum_j (K_A)_{ij} = 0$), and uploads CSR and
mass data once. Accepted stages apply the difference form with FullMag CUDA kernels:

```{math}
:label: eq-fem-gpu-lumped-field
H_{\mathrm{ex},i}^{q}
=
-\frac{2}{\mu_0M_{s,i}V_i^{\mathrm{lump}}}
\sum_{j\neq i}(K_A)_{ij}\left(m_j^q - m_i^q\right).
```

The GPU evaluates differences between neighbouring nodal values using the assembled stiffness matrix. The lumped volume and local $M_s$ set the field scale.

For element-wise $M_s$, the product $M_{s,i}V_i^{\mathrm{lump}}$ is the lumped magnetic moment of the node, integrated over its adjacent elements. With periodic boundary conditions, both FEM lanes sum this moment and the exchange residual over each class of periodic nodes before dividing. This keeps the field consistent with the energy at an interface between two materials.

The device energy is equivalent to the assembled quadratic form

```{math}
:label: eq-fem-gpu-exchange-energy
E_{\mathrm{ex},h}
=
\sum_{q\in\{x,y,z\}}\mathbf m_q^{\mathsf T}K_A\mathbf m_q.
```

The energy is the sum of the three componentwise quadratic forms. This is the finite-element version of the gradient energy above.

To combine throughput on consumer/workstation GPUs with strict variational precision during
relaxation, the sparse CSR kernels (`legacy_sparse_exchange_kernel<Compensated>`,
`fullmag_cuda_legacy_sparse_exchange_xyz`, and `fullmag_cuda_periodic_reduced_exchange_xyz`)
separate two accumulation regimes:

- **Explicit RK dynamics (`Compensated = false`, hardware FP64 FMA):** `gpu_rk_compute_rhs_for_magnetization`
  evaluates the difference form in hardware FP64 FMA (~6 FP64 operations/NNZ), producing exact
  zero on uniform magnetization via Sterbenz's lemma and delivering **`8.02×` kernel speedup**
  (`0.0517 ms` vs `0.4144 ms` on `33,150` nodes / `180,000` `tet4`, RTX 4080 SUPER) with field
  and trajectory parity $< 2 \times 10^{-15}$ against compensated double-double.
- **Direct-minimizer relaxation (`Compensated = true`, software double-double):** `gpu_rk_compute_effective_field_for_magnetization_fresh_demag`
  retains compensated double-double accumulation (`gpu_relax_dd`) and `ExchangeDoubleDouble`
  polarized energy differences so PGBB/NCG Armijo energy-derivative consistency holds to
  $10^{-15}$.
- **Default GPU PGBB `bb_exchange_mass` preconditioning:** When exchange is active, GPU PGBB
  `auto` resolves to `exchange_mass` (`bb_exchange_mass.cpp::gpu_bb_exchange_mass_solve`), cutting
  relaxation step counts by **`6.18×–10.52×`** (`39` vs `241` steps at $h = 3\,\mathrm{nm}$;
  `29` vs `305` steps at $h = 2\,\mathrm{nm}$) and wall time by **`2.82×–6.11×`** (`2.82×–3.79×`
  with `cuDSS`; `6.11×` with `CG+AMG`) with zero Armijo monotonicity violations and energy parity
  $\Delta E/\lvert E\rvert \in [2.0\times 10^{-14},\, 9.0\times 10^{-12}]$ vs CPU PGBB.

The stage path is device-resident after setup and records exchange-specific transfer counters.
Consistent-mass projection is not a GPU realization. libCEED can be present in the runtime bundle,
but it is not the Exchange hot path. See {ref}`numerical-methods-performance-fem-gpu-kernels` for
complete kernel and PGBB A/B benchmarks.

(physics-interactions-exchange-index-implementation-mapping)=
## Implementation mapping

The stable identity of each citation is repository path plus symbol. Links below are pinned to the
reviewed source revision `752450f8d259ab97c76c36fe666d5474b02abe9a`; displayed line numbers may
be regenerated from the symbol when the code moves.

| Lane | Responsibility | Source identity |
|---|---|---|
| Public API | canonical term | [`packages/fullmag-py/src/fullmag/model/energy.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L11) — [`class Exchange`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L11) |
| Public API | material-to-IR lowering | [`packages/fullmag-py/src/fullmag/model/structure.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L16) — [`class Material`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/structure.py#L16) |
| Public API | study entry point | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L7610) — [`study`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L7610) |
| Public API | study configuration facade | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L6437) — [`class StudyBuilder`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L6437) |
| Public API | ordered stage authoring | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L4347) — [`class StudyStagesBuilder`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L4347) |
| Runtime model | stage-local physical snapshot | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L2818) — [`class CapturedStage`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L2818) |
| Planner | fail-closed output validation | [`crates/fullmag-plan/src/validate.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/validate.rs#L675) — [`validate_executable_outputs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/validate.rs#L675) |
| ProblemIR | material coefficient | [`crates/fullmag-ir/src/model.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-ir/src/model.rs#L690) — [`MaterialIR`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-ir/src/model.rs#L690) |
| FDM CPU | runtime field stencil | [`crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs#L206) — [`exchange_field_add_into_soa`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs#L206) |
| FDM CPU | heterogeneous reference accessor | [`crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs#L16) — [`cell_exchange_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs#L16) |
| FDM GPU FP64 | standard field | [`backends/fdm/gpu/cuda/interactions/exchange_fp64.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/exchange_fp64.cu#L37) — [`exchange_field_fp64_kernel`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/exchange_fp64.cu#L37) |
| FDM GPU FP32 | standard field | [`backends/fdm/gpu/cuda/interactions/exchange_fp32.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/exchange_fp32.cu#L32) — [`exchange_field_fp32_kernel`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/exchange_fp32.cu#L32) |
| FDM GPU FP64 | T0 field | [`backends/fdm/gpu/cuda/interactions/exchange_t0_fp64.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/exchange_t0_fp64.cu#L23) — [`exchange_field_t0_fp64_kernel`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/exchange_t0_fp64.cu#L23) |
| FDM GPU FP64 | T1 field | [`backends/fdm/gpu/cuda/interactions/exchange_t1_fp64.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/exchange_t1_fp64.cu#L34) — [`exchange_field_t1_fp64_kernel`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/exchange_t1_fp64.cu#L34) |
| FDM GPU | energy reductions | [`backends/fdm/gpu/cuda/runtime/reductions_fp64.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/runtime/reductions_fp64.cu#L1258) — [`reduce_exchange_energy_dispatch`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/runtime/reductions_fp64.cu#L1258) |
| FEM CPU | MFEM operator assembly | [`backends/fem/cpu/mfem/interactions/exchange_operator.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/exchange_operator.cpp#L268) — [`initialize_exchange_operator_mfem`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/exchange_operator.cpp#L268) |
| FEM CPU | mass projection | [`backends/fem/cpu/mfem/interactions/exchange_mass_projection.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/exchange_mass_projection.cpp#L139) — [`apply_exchange_component_mass_projection`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/exchange_mass_projection.cpp#L139) |
| FEM CPU | field and energy | [`backends/fem/cpu/mfem/interactions/exchange_field.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/exchange_field.cpp#L30) — [`compute_exchange_for_magnetization`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/exchange_field.cpp#L30) |
| FEM GPU | dual-path CSR field kernel | [`backends/fem/gpu/cuda/exchange/exchange_kernels.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/exchange/exchange_kernels.cu#L114) — [`legacy_sparse_exchange_kernel`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/exchange/exchange_kernels.cu#L114) |
| FEM GPU | RK dispatch | [`backends/fem/gpu/cuda/integrators/rk/rk_exchange_dispatch.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_exchange_dispatch.cu#L41) — [`gpu_rk_compute_legacy_sparse_exchange`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_exchange_dispatch.cu#L41) |
| FEM GPU | RK fast FMA path | [`backends/fem/gpu/cuda/integrators/rk/rk_rhs_runtime.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_rhs_runtime.cu#L221) — [`gpu_rk_compute_rhs_for_magnetization`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_rhs_runtime.cu#L221) |
| FEM GPU | relaxation compensated DD path | [`backends/fem/gpu/cuda/integrators/rk/rk_rhs_runtime.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_rhs_runtime.cu#L208) — [`gpu_rk_compute_effective_field_for_magnetization_fresh_demag`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_rhs_runtime.cu#L208) |
| FEM GPU | PGBB `bb_exchange_mass` preconditioner | [`backends/fem/gpu/cuda/relaxation/bb_exchange_mass.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/relaxation/bb_exchange_mass.cpp#L259) — [`gpu_bb_exchange_mass_solve`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/relaxation/bb_exchange_mass.cpp#L259) |
| FEM GPU | execution plan | [`backends/fem/gpu/cuda/exchange/exchange_plan.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/exchange/exchange_plan.cpp#L15) — [`gpu_exchange_plan_stage_exchange`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/exchange/exchange_plan.cpp#L15) |

(physics-interactions-exchange-index-validation)=
## Validation status

| Lane | Evidence present in repository | Honest status for this revision |
|---|---|---|
| FDM CPU reference | zero-field, second-difference, inactive-neighbor, periodic stencil, energy decrease and refinement tests | Source and test contracts verified; heterogeneous allocating tests do not qualify heterogeneous SoA stepping. |
| FDM GPU CUDA | device-capable FP64 field/energy, CPU–GPU Tier A, FP64–FP32 Tier B and Heun parity tests | Implemented; current-revision executed-device result and device identity are open. Skip-success tests are not device proof. |
| FEM CPU MFEM | operator symmetry/PSD/nullspace, `tet4`/`prism6`/`mixed` P1 elements, magnetic-air masking, energy derivatives, spatial coefficients; managed sinusoidal energy-convergence CSV | Verified across `tet4`, `pure_prism_p2`, and `mixed` meshes; existing acceptance does not establish pointwise maximum-field convergence. |
| FEM GPU CUDA | `fem_cuda_shortrange_kernels_contract`, `fem_cuda_bb_exchange_mass_contract`, `fem_relaxation_energy_derivative_contract`, `fem_pure_prism_p2_gpu_contract`, and `compute-sanitizer --tool memcheck` (0 errors) on RTX 4080 SUPER (SM `89-real`) | Qualified on RTX 4080 SUPER: RK FMA `8.02×` faster (`parity < 2e-15`, `ΔE_ex = 0.0` over 50 RK4 steps); PGBB `bb_exchange_mass` `6.18×–10.52×` fewer steps / `2.82×–6.11×` faster (`ΔE/\|E\| <= 9.0e-12` vs CPU PGBB); `pure_prism_p2` $E_{\mathrm{ex}}$ within `-0.06%` of FDM on `300×300×5 nm` Permalloy. |

The authoritative FEM runtime gate is `just verify-fem-exchange-runtime`; inspect the
generated runtime receipt alongside target device identity and mesh topology when qualifying a run.

(physics-interactions-exchange-index-limitations)=
## Known limitations and unresolved qualification

- FDM CPU is a double-precision reference engine, not a native production backend.
- The FDM CPU persistent SoA path does not establish per-cell or explicit pair-coupled heterogeneous
  exchange, despite richer allocating helper functions.
- FDM GPU T0/T1 are FP64 and open-boundary only; FP32 fails closed for these corrections.
- FDM staged multilayer exchange is layer-local and has no cross-layer exchange or periodicity.
- FEM CPU currently uses legacy sparse MFEM assembly. It is not partial assembly, hypre, or libCEED
  exchange.
- FEM GPU uses lumped projection only and FP64 CUDA CSR kernels; setup includes host assembly and
  one-time upload. Fast FMA (`Compensated=false`) is intentionally restricted to explicit RK stages
  and never replaces compensated double-double in direct-minimizer relaxation.
- Bulk exchange does not implement RKKY, explicit surface exchange, pinned Dirichlet exchange, or
  nonconforming contact coupling.
- Current source-bound executed-device qualification remains open for FDM GPU Exchange; this page
  therefore separates implementation availability from scientific qualification.

(physics-interactions-exchange-index-scientific-bibliography)=
## Scientific bibliography

1. C. Abert, “Micromagnetics and spintronics: models and numerical methods,” *The European Physical Journal B* **92**(6), 120 (2019). [doi:10.1140/epjb/e2019-90599-6](https://doi.org/10.1140/epjb/e2019-90599-6) | [Open-access PDF (CC-BY)](https://link.springer.com/content/pdf/10.1140/epjb/e2019-90599-6.pdf) | [arXiv:1810.12365](https://arxiv.org/abs/1810.12365).
2. A. Vansteenkiste, J. Leliaert, M. Dvornik, F. Garcia-Sanchez, and B. Van Waeyenberge, “The design and verification of MuMax3,” *AIP Advances* **4**(10), 107133 (2014). [doi:10.1063/1.4899186](https://doi.org/10.1063/1.4899186) | [Open-access PDF (CC-BY)](https://pubs.aip.org/aip/adv/article-pdf/doi/10.1063/1.4899186/12878560/107133_1_online.pdf) | [arXiv:1406.7635](https://arxiv.org/abs/1406.7635).
3. M. J. Donahue and D. G. Porter, *OOMMF user's guide, version 1.0*, NISTIR 6376, National Institute of Standards and Technology (1999). [doi:10.6028/NIST.IR.6376](https://doi.org/10.6028/NIST.IR.6376) (public domain).
4. C. Kittel, “Physical Theory of Ferromagnetic Domains,” *Reviews of Modern Physics* **21**(4), 541–583 (1949). [doi:10.1103/RevModPhys.21.541](https://doi.org/10.1103/RevModPhys.21.541).
5. P. Heistracher, C. Abert, F. Bruckner, T. Schrefl, and D. Suess, “Proposal for a micromagnetic standard problem: Domain wall pinning at phase boundaries,” *Journal of Magnetism and Magnetic Materials* **548**, 168875 (2021). [doi:10.1016/j.jmmm.2021.168875](https://doi.org/10.1016/j.jmmm.2021.168875) | [Open-access PDF (CC-BY)](https://www.sciencedirect.com/science/article/pii/S0304885321010817/pdf) | [arXiv:2107.07855](https://arxiv.org/abs/2107.07855).
6. W. F. Brown Jr., *Micromagnetics*, Interscience Publishers / Wiley, New York (1963). [WorldCat record](https://search.worldcat.org/title/536451).
7. T. Schrefl, G. Hrkac, S. Bance, D. Suess, O. Ertl, and J. Fidler, “Numerical methods in micromagnetics (finite element method),” in *Handbook of Magnetism and Advanced Magnetic Materials*, Wiley (2007).

(physics-interactions-exchange-index-source-code-index)=
## Source-code and test index

| Topic | Implementation symbol | Test or evidence symbol | Status |
|---|---|---|---|
| FDM CPU standard field | [`crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs#L206) (`exchange_field_add_into_soa`) | `exchange_only_random_to_uniform`; periodic and energy guardrails | Test definitions present; not freshly executed here |
| FDM CPU general accessor | [`crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs#L16) (`cell_exchange_field`) | spatial $A,M_s$ Taylor consistency tests | Helper validated; runtime SoA equivalence not established |
| FDM GPU FP64 | [`backends/fdm/gpu/cuda/interactions/exchange_fp64.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/exchange_fp64.cu#L37) (`exchange_field_fp64_kernel`) | `fdm_exchange_fp64_parity`, `fdm_tier_a_compare` | Device-capable tests present; current device run absent |
| FDM GPU FP32 | [`backends/fdm/gpu/cuda/interactions/exchange_fp32.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/exchange_fp32.cu#L32) (`exchange_field_fp32_kernel`) | `fdm_tier_b_compare` | Device-capable parity test present; current device run absent |
| FDM GPU T0/T1 | [`backends/fdm/gpu/cuda/interactions/exchange_t0_fp64.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/exchange_t0_fp64.cu#L23) (`exchange_field_t0_fp64_kernel`), [`backends/fdm/gpu/cuda/interactions/exchange_t1_fp64.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/interactions/exchange_t1_fp64.cu#L34) (`exchange_field_t1_fp64_kernel`) | T0/T1 cases in `fdm_exchange_fp64_parity` | Field/energy smoke present; derivative and geometry qualification incomplete |
| FEM CPU | [`backends/fem/cpu/mfem/interactions/exchange_operator.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/exchange_operator.cpp#L268) (`initialize_exchange_operator_mfem`), [`backends/fem/cpu/mfem/interactions/exchange_mass_projection.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/exchange_mass_projection.cpp#L139) (`apply_exchange_component_mass_projection`) | `fem_exchange_contract`, `relaxation_energy_derivative_contract` | Broad native contracts plus managed convergence across `tet4`, `prism6`, and `mixed` |
| FEM GPU | [`backends/fem/gpu/cuda/exchange/exchange_kernels.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/exchange/exchange_kernels.cu#L114) (`legacy_sparse_exchange_kernel`), [`backends/fem/gpu/cuda/integrators/rk/rk_exchange_dispatch.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_exchange_dispatch.cu#L41) (`gpu_rk_compute_legacy_sparse_exchange`), [`backends/fem/gpu/cuda/relaxation/bb_exchange_mass.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/relaxation/bb_exchange_mass.cpp#L259) (`gpu_bb_exchange_mass_solve`) | `fem_cuda_shortrange_kernels_contract`, `fem_cuda_bb_exchange_mass_contract`, `fem_pure_prism_p2_gpu_contract` | Qualified on RTX 4080 SUPER (0 memcheck errors; dual-path FMA/DD + default `bb_exchange_mass` PGBB) |

The implementation table above indexes each exchange capability to its current repository path and stable
symbol; neither code-index traceability nor bibliography substitutes for an executed numerical qualification
artifact.
