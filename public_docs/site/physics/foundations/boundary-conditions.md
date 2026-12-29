---
title: Boundary conditions
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-12-12
reviewed_revision: eba164348cbbba34bd65b6484a5f83444b19bffc
source_of_truth: docs/physics/0600-periodic-boundary-conditions.md
---

(public-docs-physics-foundations-boundary-conditions)=
# Boundary conditions

(boundary-conditions-problem-statement)=
## Problem statement

Boundary conditions specify how magnetization or an auxiliary field behaves at the edge of a domain. A free magnetic surface, a periodic pair of faces and an outer airbox boundary require different conditions. Fullmag records the physical condition and how the selected solver represents its boundary markers.

(boundary-conditions-governing-equations)=
## Governing equations

The free exchange surface law, periodic identification, and airbox closure are represented by

```{math}
:label: eq-boundary-conditions-contract
2A\,\partial_{\boldsymbol{\nu}}\mathbf m + D\left[(\hat{\mathbf n}\times\boldsymbol{\nu})\times\mathbf m\right]=\mathbf 0,
\qquad \mathbf m(\mathbf r+L_d\hat{\mathbf e}_d)=\mathbf m(\mathbf r),
\qquad \partial_n u+\beta u=0\;\text{on }\partial\Omega_{\mathrm{air}}.
```

The three relations describe different boundaries. The first is a magnetic surface with interfacial DMI, the second identifies opposite periodic faces, and the third closes the potential problem at the outer airbox surface.

The DMI term is present only for the corresponding interfacial realization (with unit
interface-symmetry normal $\hat{\mathbf{n}}$ and outward boundary normal $\boldsymbol{\nu}$;
for bulk DMI the chiral term is $D\,\mathbf{m}\times\boldsymbol{\nu}$, and rotated interfacial
DMI replaces the interfacial axis by the rotated in-plane chiral vector; see
{doc}`../interactions/dmi/boundary-conditions`) and $\beta$ is the resolved Robin coefficient. A
Dirichlet airbox closure $u=0$ is a different discrete problem.

```{figure} /_static/diagrams/micromagnetic-boundary-conditions-overview.svg
:alt: Four-panel boundary-condition overview showing (a) free-surface Neumann A d_n m = 0 via FEM natural weak integral and FDM clamped ghost cells, (b) chiral DMI boundary condition 2A d_nu m + D[(n_hat x nu) x m] = 0 with numerically computed edge canting profile, (c) periodic boundary conditions via FDM wrapped neighbor indices vs FEM reduced P^T A P system, and (d) FEM Dirichlet vs Robin airbox demagnetization closures and mechanical boundary conditions.
:width: 100%
:name: fig-micromagnetic-boundary-conditions-overview
:figclass: fm-physics-figure

Summary of Fullmag boundary-condition contracts: **(a)** free-surface Neumann ($A\partial_n\mathbf{m}=\mathbf{0}$) in FEM natural weak form and FDM ghost clamping; **(b)** Rohart–Thiaville chiral DMI boundary canting with inverse boundary slope $\ell_{\mathrm{DMI}} = 2A/|D|$ and edge-canting decay length $\Delta = \sqrt{A/K_{\mathrm{eff}}}$ ([arXiv:1310.0666](https://arxiv.org/abs/1310.0666)); **(c)** periodic BCs via wrapped `neighbor_index` (FDM) vs. reduced $P^T A P$ DOF elimination (FEM); **(d)** outer airbox $\Gamma_a$ closures (Dirichlet $u=0$ vs. asymptotic Robin $\partial_n u + \beta u = 0$, cf. Fredkin & Koehler 1990) and mechanical displacement constraints.
```

Boundary conditions define how the magnetization and auxiliary fields (scalar potential,
displacement) behave at the edges of the computational domain. FullMag implements
several boundary-condition and edge-damping types, each owned by the relevant interaction or
solver module.

## Free-surface Neumann (natural exchange boundary)

The default magnetic boundary condition in bulk micromagnetics is the homogeneous Neumann
condition on the reduced magnetization:

```{math}
:label: eq-neumann-free-surface
A\,\partial_n\mathbf{m}
=
A\,(\nabla\mathbf{m})\mathbf{n}
=
\mathbf{0}
\qquad\text{on }\partial\Omega_m,
```

where $\mathbf{n}$ is the outward unit normal. This imposes zero normal exchange derivative at a free surface.

The normal derivative vanishes at a free exchange surface. A magnetization direction can then change along the surface while exchange imposes no normal derivative there.

In FEM implementations, this condition is the natural (variational) boundary condition
and requires no explicit enforcement. In FDM implementations, open or inactive neighbours
are replaced by the centre magnetization, yielding zero normal flux.

## DMI-modified boundary conditions

When Dzyaloshinskii–Moriya interaction (DMI) is active, the natural boundary condition on
$\partial\Omega_m$ is modified. The exchange-plus-DMI surface term becomes

```{math}
:label: eq-dmi-modified-bc
2A\,\partial_{\boldsymbol{\nu}}\mathbf{m} + D\left[(\hat{\mathbf{n}}\times\boldsymbol{\nu})\times\mathbf{m}\right] = \mathbf{0}
\qquad\text{(interfacial DMI)},
```

The surface term from DMI balances the exchange contribution. The resulting magnetization can tilt at the edge, with the sense of the tilt set by the sign of $D$.

$2A\,\partial_{\boldsymbol{\nu}}\mathbf{m} + D\,(\mathbf{m}\times\boldsymbol{\nu}) = \mathbf{0}$
for isotropic bulk DMI, and the corresponding rotated-axis chiral boundary law for Göbel rotated
interfacial DMI. This boundary condition arises naturally from the variational principle when the
DMI weak form is included (see {doc}`../interactions/dmi/boundary-conditions`). FullMag enforces it
through the FEM weak formulation; FDM implementations handle it through stencil-boundary
modifications (bulk DMI requires periodic BCs in the non-periodic FDM planner).

See {doc}`../interactions/dmi/index` for the full DMI boundary-condition documentation.

## Periodic and Floquet–Bloch boundary conditions

Periodic boundary conditions (PBC) impose translational symmetry along one or more Cartesian
axes. For the magnetization:

```{math}
:label: eq-pbc-magnetization
\mathbf{m}(\mathbf{r} + L_d\,\hat{\mathbf{e}}_d) = \mathbf{m}(\mathbf{r})
\qquad\text{for periodic axis } d,
```

where $L_d$ is the period length along direction $d$. For linear spin-wave eigenmodes and
frequency-domain dispersion studies with non-zero Bloch wavevector $\mathbf{k}$, `fm.FloquetBC`
generalizes the seam identification to the phase-twisted Bloch law
$\delta\mathbf{m}(\mathbf{r} + L_d\hat{\mathbf{e}}_d) = e^{-\mathrm{i} k_d L_d}\delta\mathbf{m}(\mathbf{r})$.

The two points separated by one period have the same magnetization. In the linear Floquet problem, a perturbation instead acquires a phase determined by the wavevector.

### Floquet eigenmodes on FEM GPU

For dynamic demagnetization, use strict FP64, first-order (P1) elements,
matched periodic faces, the full $2\times2$ spin-wave operator and a
Poisson airbox. Select the GPU explicitly or through a runtime override.

- Supply one nonzero wave vector or a `KPath` of finite vectors with
  at least one nonzero point.
- Target the mode nearest a positive frequency or choose a window with
  $0 \le f_{\min} < f_{\max}$. All target frequencies must be finite.
- Use conservative Hermitian interactions. Damping must be nonnegative
  when ignored. To include it, use first-order perturbation theory.

The {doc}`December 2026 test summary </validation/qualification-status>`
reports 60 of 60 modes across five points along $\Gamma\to Y$, with a
maximum residual of `9.31e-11` in `74.4 s` on an RTX 4080 SUPER. The
raw run files are unavailable for independent verification.

### PBC in FDM

The FDM grid wraps neighbour indices along periodic axes. Exchange stencils use wrapped
neighbours instead of open-boundary clamping. Demagnetization uses convolution with
periodically replicated sources (single-layer mixed dipolar-image kernels, multilayer convolution,
or periodic image summation; see {doc}`../interactions/demagnetization/periodic-demag`).

### PBC in FEM

FEM periodicity reduces the finite-element space by identifying periodic boundary-node
pairs. The Poisson-demag operator uses the reduced $A_{\mathrm{red}} = P_{\mathrm{pbc}}^T A_{\mathrm{full}} P_{\mathrm{pbc}}$
system (supported on both CPU and GPU, including `cuDSS` direct Cholesky solves for 1D Robin and
2D pinned-Neumann periodic films; see {ref}`numerical-methods-performance-fem-gpu-demag`). Exchange
and DMI stiffness matrices (including unified CSR GPU DMI) are assembled on the reduced space and
lifted back to full nodes after each solve.

### Python API

```python
# %% Periodic boundary request through the stage-first study API
import fullmag as fm

nm = 1.0e-9
study = fm.study("periodic-boundary-example")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(hmax=4 * nm)
study.pbc(x=True, y=True, demag="open")
study.exchange()
body = study.geometry(fm.Box(40 * nm, 40 * nm, 2 * nm), name="film")
body.Ms = 800.0e3
body.Aex = 13.0e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
study.stages.add_relax(stage_id="relax", dt=1.0e-15, max_steps=10, tolT=1.0e-6)
study.stages.add_run(stage_id="run", until=1.0e-12)
```

`study.pbc(...)` is the public stage-first declaration of periodicity. It records the requested
axis pairs and demagnetization policy; it does not construct a second problem object in the
user script.

## Frozen-spin constraints and absorbing boundary layers

- **Frozen spins (`fm.FrozenSpins`)**: Fixes a selected subset of magnetic degrees of freedom
  ($\partial_t\mathbf{m}_i = \mathbf{0}$ after effective-field and spin-torque assembly) while
  keeping those spins active as exchange, DMI, and magnetostatic field sources. Frozen masks are
  stage-scoped, exported via the `frozen_spins` canonical quantity, and enforce zero velocity on
  both CPU and GPU steppers.
- **Absorbing boundary layers (`fm.AbsorbingBoundaryLayer`)**: Suppresses artificial spin-wave
  reflections at open waveguide ends by ramping local Gilbert damping $\alpha(\mathbf{x})$ smoothly
  (e.g., `smootherstep` or custom expression) up to `max_damping` across a boundary ramp zone of
  width `ramp_width_m` inside `total_width_m` on selected faces (`x-`, `x+`, `y-`, `y+`, `z-`,
  `z+`).

## Airbox boundary conditions (demagnetization)

The FEM Poisson-demag solver operates on a domain larger than the magnetic body. The airbox
boundary supports two modes:

1. **Dirichlet**: $u = 0$ on $\partial\Omega_{\mathrm{air}}$. Accuracy improves with
   airbox size, but large airboxes increase computational cost.

2. **Robin (asymptotic)**: $\partial_n u + u/r = 0$ on $\partial\Omega_{\mathrm{air}}$.
   This first-order asymptotic condition yields better accuracy at smaller airbox scales.

See {doc}`../interactions/demagnetization/boundary-conditions` for the full demagnetization
boundary-condition documentation.

## Mechanical boundary conditions

For magnetoelastic simulations, the elastic displacement field $\mathbf{u}$ requires its own
boundary conditions:

- **Free surface (traction-free)**: $\boldsymbol{\sigma}\cdot\mathbf{n} = \mathbf{0}$
- **Clamped (fixed)**: $\mathbf{u} = \mathbf{0}$
- **Prescribed traction**: $\boldsymbol{\sigma}\cdot\mathbf{n} = \mathbf{t}$

See {doc}`../interactions/magnetoelastic/index` for details.

(boundary-conditions-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Definition | SI unit |
|---|---|---:|
| $\mathbf{n}$ | outward unit normal | $1$ |
| $\partial_n$ | normal derivative | $\mathrm{m^{-1}}$ |
| $A$ | exchange stiffness | $\mathrm{J\,m^{-1}}$ |
| $D$ | DMI constant | $\mathrm{J\,m^{-2}}$ |
| $L_d$ | periodic cell size along axis $d$ | $\mathrm{m}$ |
| $u$ | magnetic scalar potential (demag) | $\mathrm{A}$ |
| $r$ | distance from magnetic body centre | $\mathrm{m}$ |
| $\mathbf{u}$ | elastic displacement | $\mathrm{m}$ |
| $\boldsymbol{\sigma}$ | stress tensor | $\mathrm{Pa}$ |
| $\mathbf{m}$ | reduced magnetization | $1$ |
| $\beta$ | Robin boundary coefficient | $\mathrm{m^{-1}}$ |
| $\hat{\mathbf{n}}$ | unit interface-symmetry normal (interfacial DMI) | $1$ |
| $\boldsymbol{\nu}$ | outward boundary unit normal in chiral DMI law | $1$ |

(boundary-conditions-scientific-bibliography)=
## Scientific bibliography

1. W. F. Brown Jr., *Micromagnetics*, Interscience Publishers (Wiley), New York, 1963. [WorldCat record](https://search.worldcat.org/title/536451).
2. D. R. Fredkin and T. R. Koehler, "Hybrid method for computing demagnetizing fields," *IEEE Transactions on Magnetics* **26**(2), 415–417 (1990). [doi:10.1109/20.106342](https://doi.org/10.1109/20.106342).
3. S. Rohart and A. Thiaville, "Skyrmion confinement in ultrathin film nanostructures in the presence of Dzyaloshinskii-Moriya interaction," *Physical Review B* **88**(18), 184422 (2013). [doi:10.1103/PhysRevB.88.184422](https://doi.org/10.1103/PhysRevB.88.184422) · [arXiv:1310.0666 (OA)](https://arxiv.org/abs/1310.0666).

(boundary-conditions-assumptions-and-validity)=
## Assumptions and validity

- Normals are outward normals of the resolved physical boundary marker, not of an arbitrary mesh
  face selected after meshing.
- PBC and Floquet pairs must be complete, orientation-consistent, and compatible with the selected
  mesh.
- Natural FEM conditions arise from the weak form; they are not interchangeable with strong nodal
  clamps.
- Dirichlet and Robin demagnetization closures require separate convergence studies.

(boundary-conditions-python-api)=
## Python API

The stage-first declaration records periodic axes, Floquet wavevectors, frozen-spin constraints,
absorbing boundary layers, and demagnetization boundary policies. Interaction-specific pages own
their detailed parameter contracts.

| Python parameter | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `PeriodicBC.axes` | `tuple[bool, bool, bool]` | required | $1$ | exactly three boolean axes | periodic directions | FDM and FEM planners subject to mesh support | `pbc.axes` |
| `PeriodicBC.demag` | `str` | `open` | $1$ | supported demagnetization policy | closure for periodic demag | FDM/FEM lane-dependent | `pbc.demag` |
| `study.pbc(...)` | callable | — | $1$ | rejects incomplete or incompatible pairs | stage-first periodicity request | public authoring surface | `pbc` |
| `FrozenSpins.selector` | `Selection` | required | $1$ | non-empty selection unless policy overrides | region/selection frozen to $\partial_t\mathbf{m}=\mathbf{0}$ | FDM/FEM CPU/GPU | `constraints.frozen_spins[].selector` |
| `AbsorbingBoundaryLayer.max_damping` | `float` | required | $1$ | finite and $> 0$ | peak Gilbert damping in absorbing ramp zone | FDM/FEM CPU/GPU | `materials[].alpha_field` |

(boundary-conditions-problem-ir)=
## Canonical ProblemIR

```json
{
  "pbc": {
    "axes": ["periodic", "periodic", "open"],
    "demag": "open"
  }
}
```

The request is distinct from resolved periodic node pairs, boundary markers, gauge constraints,
and the backend-specific operator. Those are recorded in the resolved plan and provenance.

(boundary-conditions-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

Requested intent includes axis policy, Floquet wavevector, frozen-spin mask, absorbing ramp,
demag closure, and mechanical boundary choice. Resolved execution includes paired nodes/faces,
operator reduction, boundary marker, solver, device, and precision. Validation errors cover
malformed axes, incomplete pairs, incompatible periodic mesh topology, and conflicting
strong/natural conditions. Unsupported combinations fail closed; no periodicity or boundary law
is silently dropped.

(boundary-conditions-discrete-realization)=
## Discrete realization

| Solver | Device | Boundary realization |
|---|---|---|
| FDM | CPU | Wrapped `neighbor_index` along periodic axes, open-face clamping/DMI stencil closures, frozen-spin RHS projection, and spatial $\alpha$ absorbing ramps. |
| FDM | GPU | CUDA kernels consume the resolved periodic neighbor policy, frozen-spin mask (applied after fused torque assembly), and absorbing $\alpha$ array; FP32+PBC demag is intentionally rejected by the qualification gate. |
| FEM | CPU | Periodic and Floquet reductions via explicit node/face pairing (`P^T A P`), weak-form natural exchange/DMI boundary terms, and essential airbox/mechanical constraints on the reduced space. |
| FEM | GPU | Device-resident reduced-space operators; PBC-reduced Robin/Neumann `cuDSS` solves; CSR periodic GPU DMI; bounded Poisson-airbox Floquet eigensolves for a single non-zero $k$ or `KPath` under the conditions above. |

(boundary-conditions-implementation-mapping)=
## Implementation mapping

Python owns the requested policy (`PeriodicBC`, `FloquetBC`, `FrozenSpins`,
`AbsorbingBoundaryLayer`), the planner resolves legality and pairs, FDM owns wrapped neighbors,
and FEM owns weak-form/constraint realization. Demagnetization-specific closures remain under the
demagnetization subtree. No dedicated Control Room equation editor exists for boundary laws; use
the applicable Geometry, Absorbing Boundaries, Physics, or Study panel where exposed in
{doc}`/frontend/capability-register`.

(boundary-conditions-validation)=
## Validation

Validate pair completeness and residuals, zero exchange flux on free surfaces, DMI boundary
variation, periodic seam equality, gauge/airbox convergence, frozen-spin invariance, absorbing
layer reflection suppression, FEM reduced-system consistency, FDM CPU/GPU parity, and CPU/GPU
device identity. Compare Dirichlet and Robin demag only as separate qualification cases.

(boundary-conditions-limitations)=
## Limitations

Not every combination of periodicity, Floquet wavevector, FEM airbox, DMI, and mechanical
constraints is executable (for example, unpinned pure-Neumann periodic potentials remain excluded
from SPD Cholesky factorization and FDM CUDA rejects FP32+PBC). The planner status is
authoritative for a concrete request; this shared page does not promote a planned combination to
implemented status.

(boundary-conditions-source-code-index)=
## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Periodic Python contract | [`packages/fullmag-py/src/fullmag/model/study.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/study.py#L659) | [`class PeriodicBC`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/study.py#L659) |
| Floquet–Bloch contract | [`packages/fullmag-py/src/fullmag/model/study.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/study.py#L676) | [`class FloquetBC`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/study.py#L676) |
| Frozen-spin constraint | [`packages/fullmag-py/src/fullmag/model/constraints.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/constraints.py#L137) | [`class FrozenSpins`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/constraints.py#L137) |
| Absorbing boundary layer | [`packages/fullmag-py/src/fullmag/model/absorbing_boundary.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/absorbing_boundary.py#L149) | [`class AbsorbingBoundaryLayer`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/absorbing_boundary.py#L149) |
| Stage-first declaration | [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L7612) | [`study`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L7612) |
| FDM neighbor policy | [`crates/fullmag-engine/src/fdm/shared/types.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/shared/types.rs#L267) | [`neighbor_index`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fdm/shared/types.rs#L267) |
| FEM periodic reduction | [`backends/fem/cpu/mfem/interactions/exchange_mass_projection.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/exchange_mass_projection.cpp#L39) | [`apply_periodic_consistent_mass_component`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/exchange_mass_projection.cpp#L39) |
| FEM interfacial DMI boundary field | [`backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp#L31) | [`compute_interfacial_dmi_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp#L31) |
| FEM demag closure | [`backends/fem/cpu/mfem/interactions/demag.hpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/demag.hpp#L135) | [`compute_demag_field_for_magnetization`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/demag.hpp#L135) |
| FEM GPU Floquet planner | `crates/fullmag-plan/src/fem.rs` | `floquet_airbox_dynamic_demag_gpu_plan_supported` |
