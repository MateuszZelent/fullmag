# Automatic FEM airbox and magnetic mesh sizing

(fem-auto-problem-statement)=
## Problem statement

Prepare an isolated FEM domain by testing the effect of its outer boundary and
resolving narrow gaps, curved interfaces, and selected magnetic bodies. The
input is the initial magnetization, material parameters, CAD, and mesh policy
of one study revision. Preparation produces the mesh and a report tied to that
revision. The [measured qualification](../guides/fem-airbox-auto-qualification.md)
records separate evidence for both FEM devices.

(fem-auto-governing-equations)=
## Governing equations

For prescribed magnetization in uniform permeability, the open-space
reference combines volume divergence and the jump of normal magnetization at
each oriented facet. An exterior facet has zero magnetization on its air side.

```{math}
:label: eq-fem-auto-open-field
\phi_\infty(\mathbf x)=\frac{1}{4\pi}\left[
\int_{\Omega_m}\frac{-\nabla\cdot\mathbf M(\mathbf y)}{|\mathbf x-\mathbf y|}\,\mathrm dV+
\sum_f\int_f\frac{(\mathbf M^{-}-\mathbf M^{+})\cdot\mathbf n_f}{|\mathbf x-\mathbf y|}\,\mathrm dS
\right],\qquad \mathbf H_\infty=-\nabla\phi_\infty,\qquad \mathbf M=M_s\mathbf m .
```

For the same sources in a rectangular domain, the difference between the
bounded and open potentials is harmonic. The cutoff field is $-\nabla u$.
The supported constant dipole Robin coefficient uses half the largest box
extent as its reference radius. The auxiliary correction measures the cutoff
field at common probes inside the magnets and gaps.

```{math}
:label: eq-fem-auto-cutoff
u=\phi_B-\phi_\infty,\qquad \nabla^2 u=0\quad\text{in } B,\qquad
\begin{cases}
u=-\phi_\infty & \text{on } \partial B\text{ for Dirichlet},\\
\partial_n u+\beta u=\mathbf H_\infty\cdot\mathbf n-\beta\phi_\infty
& \text{on } \partial B\text{ for Robin},
\end{cases}\qquad \beta=\frac{2}{R_\star}.
```

The local sizing indicator uses four equally weighted interior points of a
Tet4 cell. Subtracting a cell-local constant before differentiating the
interpolant limits cancellation and leaves its gradient invariant. The
boundary budget uses 30% and the interpolation budget uses 50% of the
corresponding absolute-plus-relative tolerance. These are preparation criteria.

```{math}
:label: eq-fem-auto-interpolation
\eta_{H,K}=\sqrt{\frac{1}{4}\sum_{q=1}^4
\left\|\mathbf H_\infty(\mathbf x_q)+\nabla I_{2,K}\phi_\infty(\mathbf x_q)\right\|^2},\qquad
S_H=a_H+r_H\,\mathrm{RMS}_{q}\big(\|\mathbf H_\infty(\mathbf x_q)\|\big).
```

The independent geometric limits use four cells across an air clearance and
three across magnetic thickness. At a circular section of radius $R$ the
sagitta allowance leads to a tangential chord bound. The curvature detector
uses triangle adjacency, and measured normal chords come from intersections
of the final tetrahedra with the probe line.

```{math}
:label: eq-fem-auto-geometry
h_\perp\le\frac{w}{4}\quad\text{in the gap},\qquad
h_\perp\le\frac{t}{3}\quad\text{in a selected body},\qquad
h_\parallel\le 2\sqrt{2R\delta-\delta^2}\quad(0<\delta<R).
```

Local material scales can reduce the requested cell size before sampling the
texture. Direction error compares normalized P1 and prescribed magnetization.
Exchange energy uses the gradient of the P1 field and a finite-difference
reference at interior points of the same cell. The starting scales apply for
positive material parameters in the displayed expressions.

```{math}
:label: eq-fem-auto-material
\ell_\mathrm{ex}=\sqrt{\frac{2A_\mathrm{ex}}{\mu_0 M_s^2}},\qquad
\Delta=\sqrt{\frac{A_\mathrm{ex}}{K_{u1}}},\qquad
E_{\mathrm{ex},K}=\int_K A_\mathrm{ex}|\nabla\mathbf m|^2\,\mathrm dV.
```

(fem-auto-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---|
| $\phi_\infty$ | open-space magnetostatic potential | $\mathrm A$ |
| $\phi_B$ | bounded-domain magnetostatic potential | $\mathrm A$ |
| $\mathbf H_\infty$ | open-space magnetic field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf M$ | magnetization density | $\mathrm{A\,m^{-1}}$ |
| $\mathbf M^{-},\mathbf M^{+}$ | magnetization traces on the two sides of a facet | $\mathrm{A\,m^{-1}}$ |
| $\mathbf m$ | unit magnetization direction | $1$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mathbf x,\mathbf y,\mathbf x_q$ | target, source and quadrature position | $\mathrm m$ |
| $\Omega_m$ | magnetic source volume | $\mathrm{m^3}$ |
| $f$ | oriented source facet indexed in the sum | $\mathrm{m^2}$ |
| $\mathrm dV$ | volume measure | $\mathrm{m^3}$ |
| $\mathrm dS$ | surface measure | $\mathrm{m^2}$ |
| $\mathbf n_f,\mathbf n$ | unit normal from minus to plus, and outward box normal | $1$ |
| $\nabla,\partial_n$ | gradient and outward normal derivative | $\mathrm{m^{-1}}$ |
| $\nabla^2$ | Laplacian | $\mathrm{m^{-2}}$ |
| $u$ | harmonic potential correction | $\mathrm A$ |
| $B$ | bounded rectangular domain | $\mathrm{m^3}$ |
| $\partial B$ | boundary of the rectangular domain | $\mathrm{m^2}$ |
| $\beta$ | Robin coefficient | $\mathrm{m^{-1}}$ |
| $R_\star$ | half the largest domain extent | $\mathrm m$ |
| $K$ | realized tetrahedral cell | $\mathrm{m^3}$ |
| $q$ | one of four equally weighted quadrature indices | $1$ |
| $I_{2,K}$ | quadratic nodal interpolation operator on a Tet4 geometry | $1$ |
| $\eta_{H,K}$ | local RMS field interpolation error | $\mathrm{A\,m^{-1}}$ |
| $S_H$ | absolute-plus-relative field scaling | $\mathrm{A\,m^{-1}}$ |
| $a_H$ | absolute field tolerance | $\mathrm{A\,m^{-1}}$ |
| $r_H$ | relative field tolerance | $1$ |
| $h_\perp,h_\parallel$ | normal and tangential element chords | $\mathrm m$ |
| $g$ | growth hint of a spatial size ramp | $1$ |
| $w,t,R,\delta$ | air clearance, magnetic thickness, curvature radius and sagitta allowance | $\mathrm m$ |
| $\ell_\mathrm{ex}$ | exchange length | $\mathrm m$ |
| $\Delta$ | uniaxial wall length scale | $\mathrm m$ |
| $A_\mathrm{ex}$ | exchange stiffness | $\mathrm{J\,m^{-1}}$ |
| $\mu_0$ | vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $K_{u1}$ | first uniaxial anisotropy constant | $\mathrm{J\,m^{-3}}$ |
| $E_{\mathrm{ex},K}$ | cell exchange energy | $\mathrm J$ |

(fem-auto-assumptions-and-validity)=
## Assumptions and validity

| Solver | Device | Validity and evidence |
|---|---|---|
| FDM | CPU | Unsupported. The Cartesian discretization has no shared Poisson airbox mesh. |
| FDM | GPU | Unsupported for the same discretization. |
| FEM | CPU | Generated conforming OCC Tet4 meshes and isolated Poisson Dirichlet or constant dipole Robin. Measured execution and geometry are recorded for two Robin fixtures. |
| FEM | GPU | The same preparation pass on the host. Native GPU execution and CPU–GPU field comparison are recorded for those Robin fixtures. |

The magnetostatic model uses uniform permeability and a prescribed P1
magnetization source. Its divergence is constant inside each tetrahedron and
its surface charge is linear over each triangular face. Gap, thickness, and
curvature constraints also apply when the source has zero magnetization.

(fem-auto-python-api)=
## Python API

The example prepares a bilayer and registers one relaxation step. The
qualification scripts also register field monitors and carry explicit solver
tolerances. [CPU and GPU qualification scripts](../../examples/airbox_auto_qualification)

```python
# %% Configure an isolated FEM study
import fullmag as fm

nm = 1e-9
study = fm.study("fem_automatic_bilayer")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="auto")

# %% Create two magnetic bodies with a 4 nm gap
for body_id, z, direction in (("lower", -4, 1), ("upper", 4, -1)):
    shape = fm.Box((24 * nm, 12 * nm, 4 * nm)).translate((0, 0, z * nm))
    body = study.geometry(shape, name=body_id, object_id=body_id)
    body.Ms = 800e3
    body.Aex = 13e-12
    body.alpha = 1.0
    body.m = fm.texture.uniform(direction, 0, 0)
    body.mesh(hmax=4 * nm, algorithm_3d=10, optimize="Netgen")
    body.mesh.auto(True)

# %% Register physics and the ordered solve stage
study.exchange()
study.demag(realization="poisson_robin")
study.airbox.auto(True, field_atol=3000.0, field_rtol=0.04, max_dofs=480000)
study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=1)
study.save("H_demag", every=1e-15)
study.wait_for_solve(True)
```

The two settings start disabled. `False` removes the corresponding request.
For the airbox, explicit `size` and `center` fix the domain. `padding` alone
sets a lower bound for candidate clearance.

| Parameter | Type | Default | SI unit | Validation | Meaning | Support | ProblemIR suffix |
|---|---|---|---|---|---|---|---|
| `study.airbox.auto.enabled` | bool | required | $1$ | Boolean from the active study context | Enable airbox extent and air sizing | FEM CPU/GPU | `automatic.airbox presence` |
| `study.airbox.auto.field_atol` | float or None | None (1000 A/m at Prepare) | $\mathrm{A\,m^{-1}}$ | Finite, strictly positive, enabled request | Set the absolute field tolerance | FEM CPU/GPU | `automatic.airbox.field_atol` |
| `study.airbox.auto.field_rtol` | float or None | None (0.02 at Prepare) | $1$ | Finite, nonnegative, enabled request | Set the relative field tolerance | FEM CPU/GPU | `automatic.airbox.field_rtol` |
| `study.airbox.auto.max_dofs` | int or None | None (no authored cap) | $1$ | Positive safe integer up to 2**53 - 1, enabled request | Limit FEM potential DOF | FEM CPU/GPU | `automatic.airbox.max_dofs` |
| `body.mesh.auto.enabled` | bool | required | $1$ | Boolean on a magnetic body in the active study context | Select the body for local sizing | FEM CPU/GPU | `automatic.body_object_ids` |

(fem-auto-problem-ir)=
## ProblemIR

The serialized v0.3 `runtime_metadata.mesh_workflow.automatic` value for the
example is as follows.

```json
{
  "airbox": {
    "field_atol": 3000.0,
    "field_rtol": 0.04,
    "max_dofs": 480000
  },
  "body_object_ids": [
    "lower",
    "upper"
  ]
}
```

The v0.4 mesh-policy representation uses the typed
`mesh_semantics.requested_policy.automatic` field and the same option and
object ID representation. An `airbox` member, including `{}`, enables that
request. `body_object_ids` is sorted and deduplicated in the Python adapter.
Manual v1 policies retain their existing representation. Computed dimensions,
local checks and cost belong to the shared-domain build report.

(fem-auto-round-trip-and-failure-semantics)=
## Round trip and failure semantics

Requested intent survives script and SceneDocument export and reload.
Resolved execution records the bounds, mesh report and native device. An edit
to the source geometry, material, texture, boundary model or options changes
the preparation input identity. The build report carries the same revision as the
published mesh.

Validation errors cover options with `False`, incompatible mesh size floors,
a DOF cap exceeded by every profile and unsupported combinations. Preparation fails
for a fixed box without positive clearance. An exceeded target on a
budget-compliant mesh returns status `tolerance_unmet` with its diagnostics.

(fem-auto-discrete-realization)=
## Discrete realization

Both devices use OCC Tet4 preparation on the host. The pilot supplies oriented
facets and the initial P1 magnetization. The reference evaluator cancels
interior faces with equal traces. Two finite-volume resolutions estimate the
harmonic cutoff correction. The preparation tests increasing clearances and
selects the first box meeting the reported cutoff budget. Its probe regions
are the sampled magnetic bodies and detected clearances. Planar monitors
sample the resulting domain and can include empty pixels outside it.

Every boundary face contributes its flux to the cell-centred system.
A cell at an edge receives two contributions and one at a corner receives
three, with the corresponding normal and face area in each term. An affine
reference potential checks the recovered correction gradient throughout
an anisotropic box for both boundary conditions.

The size decision minimizes volume within the ordered family of boxes.
Each axis starts at the larger of its requested clearance and one eighth of
the largest magnetic span. The trial multipliers are 1, 2, 4, 8 and 16.
All side lengths increase, so the first box passing every probe region has
the least volume among the passing trials. This argument requires no
monotonicity of the field error. The difference between the two grid
resolutions estimates discretization uncertainty. A certified error bound
on the continuum solution would require a separate estimate.

The authored `max_dofs` limits each candidate's P2 potential space and is
recorded as `max_potential_dofs`. The harmonic estimator has its own limit
of 100,000 finite-volume cells, recorded as `extent.max_dofs`. Each box
records the two grid resolutions and whether this internal limit required
coarser sampling. Tightening the FEM cap leaves both grids unchanged.

The Inspector evaluates the boundary correction on a temporary pilot of
the committed FEM scene. It retains the minimum padding and uses the scene's
tolerances or their defaults. **Estimate airbox size** stops at the cutoff
estimate. The editable draft receives only dimensions and centre, preserving
the mesh policy. The pilot skips explicit post-mesh optimization.

**Preview automatic mesh** also samples the initial field and traces normal
segments in air and in bodies selected for automatic sizing. It reports the
proposed far-field size, smallest local targets, gap and layer resolution,
candidate growth factors and worst sampled cutoff error relative to its
allowance. The preview uses the same initial sizing rules as preparation.
The complete candidate meshes, budget checks and selection of a growth
factor belong to FEM preparation. A preview alone cannot certify those checks.

The dialog compares the proposed dimensions and centre with the current
Universe. Applying a changed or previously unspecified extent requires
explicit approval for the current session and scene revision. Accepting the
automatic proposal records the approved box as fixed bounds and keeps local
meshing automatic. Preparation evaluates that box against the cutoff criterion.
A later change of geometry or sources may require a new proposal.

Before Gmsh starts, the interactive estimate screens the initial air box and
each magnetic bounding box at their requested partition sizes. For side
lengths $L_i$ and maximum edge target $h$ in metres, the nominal work is
$\prod_i \max(1, L_i/h)$ per box. A sum above one million stops the estimate
with a diagnostic. This conservative screen can overestimate sparse CSG
volumes. It bounds nominal pilot work independently of the final FEM DOF
budget and the cutoff tolerances.

With full sizing enabled, the preparation report supplies the selected
parameters and local target ranges for each owner, keyed by stable object ID.
The smallest local target and the user-imposed lower bound have distinct
meanings. Editing the scene invalidates the displayed preparation values.

The final mesh receives separate local limits for air and magnetic owners.
Shared facets receive the strictest incident field. The geometric checks trace
new normals after meshing so that the measurements follow the actual interfaces.
Field checks map the same pilot anchors to nearby air cells for every trial.
The initial size request uses 59% of the geometric chord limit to allow for
the spread of realized edge lengths and orientations. The measured chord
limits and field budgets above apply to every candidate.

For opposing air interfaces of the same magnetic body, the pilot retains the
wall marker separately from the air marker 0. If the sampled clearance $w$
is smaller than the study's nominal magnetic edge size $h_{\max}$, the
surface facets can substantially underestimate the aperture. In that case
one additional pilot limits the curvature factor to 0.60 or the tighter
authored value. All field sources, probes and normal segments are then
recomputed. Both pilots use the same screening rule during preview.
Every sampled subcell passage must have a new same-body air segment
whose midpoint lies within half its original width of the original
midpoint. This spatial check allows facet motion while rejecting a new
sample from a distant hole in the same strip. It runs on the refined
pilot and on each realized candidate. Missing pilot coverage stops
preparation. Missing candidate coverage fails its geometry check.
This locality rule is a sampling safeguard, not a count of connected
components.

For such a narrow air passage the initial target is $t=0.59 w/(2 N_a)$
with $N_a=4$. Its transverse footprint uses $b=N_a t$. In the affected
magnet, $b=\min(\ell, N_m h_*)$, where $\ell$ is the measured normal length,
$N_m=3$ and $h_*$ is the local thickness/curvature limit, all lengths in
metres. Elsewhere $b=\ell$. Each axis of the segment box receives a margin
$1.5 t + 0.65 b \sqrt{1-n_i^2}$ for unit normal $\mathbf n$ and local
size request $t$. This limits lateral propagation of a small curvature
target along a long strip. The full normal is still tested for coverage
and maximum chord. These are sizing heuristics. Finite sampling can miss
a small defect that the first surface mesh or its sampled normals omit.

When automatic air sizing is enabled, Prepare compares growth hints $g=1.50$
and $g=1.30$ on the same box, starting from identical local constraints.
Each profile receives up to two local corrections, independently. A gentler
$g=1.15$ is a rescue profile if neither passes and the preceding profiles fit
the budget. An explicit `study.universe.mesh(growth_rate=...)` fixes the
airbox hint. Body-only preparation preserves the authored air settings.
A profile stops at its first pass, at excessive P2 cost or when an authored
minimum size blocks a further correction. A conflict in the shared initial
size requirements is a validation error.

The selection order among passing meshes is the number of P2 vertices plus
edges, then three times the number of distinct magnetic P1 nodes, then trial
order. These counts precede solver constraints. The same mesh must meet both
geometric and interpolation criteria, and the chosen box must pass the cutoff
check for a final `measured` status. A shortage of acceptable meshes retains
the best in-budget trial with `tolerance_unmet`. If every mesh exceeds the
budget, preparation fails. The native FEM solver uses the selected topology
and its resolved CPU or GPU realization with a P2 Poisson potential.

For each evaluated mesh the report records the hint, costs and the median,
95th percentile and maximum ratio of longest edges of air tetrahedra sharing
a complete face. This diagnostic uses the `adjacent_size_growth.v1` size
definition. It describes the resulting grid independently of the ramp hint.

(fem-auto-implementation-mapping)=
## Implementation mapping

`MagnetostaticReference` evaluates the open-space potential and field.
`choose_airbox` computes and compares cutoff estimates. `discover_features`
and `measure_features` keep the geometric checks independent of field size.
The interpolation and exchange indicators request local size reductions.
`realize_automatic_mesh` combines those requests with authored floors.
`_select_grading` compares complete candidates and `air_neighbor_growth`
measures shared-face ratios. The existing shared-domain report returns
the evidence under `automatic_mesh`. Geometry-only Build Mesh uses its own
authoring path. [Mesh policy](../adr/0027-canonical-fem-mesh-policy-and-quality-evidence.md) · [Geometry-only Mesh Build](../adr/0074-geometry-only-mesh-build.md)

(fem-auto-validation)=
## Validation

Source tests compare analytic open-space fields and boundary behavior, verify
the P2 indicator on affine fields, measure true chords through Tet4 cells and
check canonical authoring round trips. The managed fixtures verify one native
step for each device and geometry. Reported field probes use a continuous
nodal P1 projection and need a matched observable close to interfaces.
[Measured geometry, field and device results](../guides/fem-airbox-auto-qualification.md)

| Planned case | Inputs | Measures |
|---|---|---|
| Bilayer | Films of $200\times100\times4$ nm, 4 nm gap, $M_s=800$ kA/m, parallel and antiparallel normal magnetization | Vector field in each magnet and gap, including near the edge. For both boundary types evaluate at least two extents and refine the reference. |
| Curved stack | Coaxial annuli of radii 40–44 nm, 44–48 nm (air) and 48–52 nm, length 8 nm | Normal cuts at 29°, 73° and 137°, positive Tet4 volumes, shared facets, field and energy. |
| Irregular magnetic body | One $240\times160\times20$ nm body with a 36 nm wide open slot and a separate circular notch of radius 30 nm | Paired walls inside the same body, maximum air chord on five normals and deviation from the curved CAD surface. |
| Magnetic texture | Bloch wall with $A_\mathrm{ex}=15$ pJ/m, $M_s=521$ kA/m, $K_{u1}=161.95$ kJ/m³ | Direction within 0.5° and each energy within 1% in the analytic 1D check. In 3D compare with independently refined reference. |

Compare errors and cost with independently refined reference meshes under
fixed boundary, material and probe settings. Record peak memory, preparation
and solve time, resolved solver and device, and deviations in field and energy.

(fem-auto-limitations)=
## Limitations

The indicators describe a sampled initial state. Later changes of magnetic
texture, induced magnetization, periodic boundaries, alternative demag
operators and imported or frozen meshes require their own preparation and
qualification. The measured normal span describes the realized tetrahedra.
Continuous CAD deviation certification and a strict bound on actual growth
across every element face require separate evidence. The growth parameter
controls the spatial size ramp. The search minimizes cost within the tested
set and the selected box. It does not certify a global optimum.

(fem-auto-scientific-bibliography)=
## Scientific bibliography

- Nielsen, K. K., Insinga, A. R., and Bjørk, R. The stray- and demagnetizing field from a homogeneously magnetized tetrahedron. *IEEE Magnetics Letters* 10, 2110205 (2019). [DOI](https://doi.org/10.1109/LMAG.2019.2956895)
- [FEM mesh acceptance](0105-fem-meshing-production-acceptance.md) and [geometric feature fields](0107-airbox-feature-refinement.md) give the project conventions for the geometry and quality reports.

(fem-auto-source-code-index)=
## Source-code index

| Repository path | Symbol | Responsibility | Evidence |
|---|---|---|---|
| `packages/fullmag-py/src/fullmag/world.py` | `class StudyAirboxHandle` | Airbox sizing authoring intent. | Source check |
| `packages/fullmag-py/src/fullmag/world.py` | `class GeometryMeshHandle` | Magnetic body sizing authoring intent. | Source check |
| `crates/fullmag-ir/src/mesh_policy.rs` | `FemAutomaticMeshIR` | Typed automatic intent and stable ordering. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_magnetostatic_reference.py` | `class MagnetostaticReference` | Potential and vector field of the prescribed magnetic source. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_airbox_extent.py` | `choose_airbox` | Boundary conditions and finite-volume fit. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_mesh_features.py` | `discover_features` | Probe surfaces, clearance and curvature. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_mesh_features.py` | `measure_features` | Material-aware tetrahedron intersections and coverage. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_field_mesh_size.py` | `field_error_on_tetrahedra` | Vector error of quadratic potential interpolation. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_field_mesh_size.py` | `texture_error_on_tetrahedra` | Magnetic texture and exchange indicators. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py` | `_select_grading` | Rank budget-compliant graded meshes and retain their measured errors. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_field_mesh_size.py` | `air_neighbor_growth` | Measure growth across shared air faces on the realized mesh. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py` | `realize_automatic_mesh` | Local controls, candidate selection and evidence. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py` | `estimate_automatic_airbox` | Estimate bounds and initial targets on the curvature-checked pilot. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py` | `_effective_settings` | Read realized local fields and resolved settings from the selected mesh. | Source check |
| `crates/fullmag-api/src/router_v2/handlers/meshing/mesh.rs` | `estimate_mesh_airbox` | Estimate bounds for the current committed scene revision. | Source check |
| `crates/fullmag-api/src/router_v2/handlers/meshing/mesh.rs` | `get_mesh_shared_domain_report` | Publish automatic sizing evidence with the mesh revision. | Source check |
| `packages/fullmag-py/tests/test_fem_automatic_mesh_authoring.py` | `test_managed_scene_preserves_automatic_mesh_intent` | Check the managed SceneDocument round trip. | Source check |
