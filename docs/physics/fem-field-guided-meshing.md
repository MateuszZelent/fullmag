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
| $i,j$ | endpoint indices of one tetrahedral edge | $1$ |
| $\mathbf m_i,\mathbf m_j$ | magnetization directions at the endpoints | $1$ |
| $\mathbf x_i,\mathbf x_j$ | endpoint positions in world coordinates | $\mathrm m$ |
| $\theta_{ij}$ | angle between neighbouring magnetization directions | $\mathrm{rad}$ |
| $\ell_{ij}$ | length of the selected edge | $\mathrm m$ |
| $\operatorname{clip}$ | clamping a scalar to the stated interval | $1$ |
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
| $h_{\max}$ | nominal magnetic edge size used to screen narrow clearances | $\mathrm m$ |
| $N_a,N_m$ | target cell counts across an air clearance and magnetic thickness | $1$ |
| $h_*$ | magnetic chord target limited by thickness and curvature | $\mathrm m$ |
| $h_{\mathrm{air}},h_{\mathrm{mag}},h_{\mathrm{loc}}$ | initial air target, initial magnetic target and target for the current segment | $\mathrm m$ |
| $\ell,b$ | normal segment length and transverse footprint scale | $\mathrm m$ |
| $r_c,L_c$ | radius and full height of the cylindrical sizing region | $\mathrm m$ |
| $d_i$ | margin of an axis-aligned sizing box along axis $i$ | $\mathrm m$ |
| $i,n_i$ | Cartesian axis index and component of the unit segment direction along that axis | $1$ |
| $\ell_\mathrm{ex}$ | exchange length | $\mathrm m$ |
| $\Delta$ | uniaxial wall length scale | $\mathrm m$ |
| $A_\mathrm{ex}$ | exchange stiffness | $\mathrm{J\,m^{-1}}$ |
| $\mu_0$ | vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $K_{u1}$ | first uniaxial anisotropy constant | $\mathrm{J\,m^{-3}}$ |
| $E_{\mathrm{ex},K}$ | cell exchange energy | $\mathrm J$ |
| $u,v,d$ | two tangential source offsets and the signed normal probe offset at a charged rectangle | $\mathrm m$ |
| $r$ | Euclidean source to probe distance | $\mathrm m$ |
| $F(u,v,d)$ | corner primitive for the integral of the Coulomb kernel over a rectangle | $\mathrm m$ |

(fem-auto-assumptions-and-validity)=
## Assumptions and validity

| Solver | Device | Validity and evidence |
|---|---|---|
| FDM | CPU | Unsupported. The Cartesian discretization has no shared Poisson airbox mesh. |
| FDM | GPU | Unsupported for the same discretization. |
| FEM | CPU | Generated conforming OCC Tet4 meshes and isolated Poisson Dirichlet or constant dipole Robin. The qualification guide records native CPU steps for the unperforated bilayer and coaxial shells. Native execution of the perforated strip is unverified. |
| FEM | GPU | The same preparation pass on the host. The guide records native GPU execution and CPU–GPU field comparison for the unperforated bilayer and coaxial shells. Native execution of the perforated strip is unverified. |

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
    body.mesh(hmax=4 * nm, algorithm_3d=10, optimize="Relocate3D")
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
| `study.airbox.auto.force` | bool | False | $1$ | Boolean, true requires enabled=True | Recompute air size limits and grading | FEM CPU/GPU | `automatic.airbox.force` |
| `body.mesh.auto.force` | bool | False | $1$ | Boolean, true requires enabled=True | Recompute this body's size limits and grading | FEM CPU/GPU | `automatic.forced_body_object_ids` |
| `body.mesh.auto.enabled` | bool | required | $1$ | Boolean on a magnetic body in the active study context | Select the body for local sizing | FEM CPU/GPU | `automatic.body_object_ids` |

Both automatic handles accept `force=True`. The default keeps authored
size and grading limits. Forced sizing replaces the length and grading
targets in the selected air or magnetic partition before generating the
pilot. For a layered tetrahedral Box, forced sizing also selects the
normal layer count from the geometric criterion. A manually approved Universe, the requested field tolerances and
potential DOF cap, geometric topology, and the prescribed initial
magnetization still define the problem. Force regenerates partition-wide
targets from shared settings. Explicit local fields in
`per_geometry[].size_fields` and object recipes remain active when their
owner is forced. The shared `mesh_options.size_fields` filter still removes
fields of forced partitions. Switching a prepared body back to manual
editing preserves its authored local fields and regions.

### Object-owned local sizing

Ordinary Build, automatic preparation and Compute use the same local field
planner. For generated OCC Tet4 meshes, an enabled box, cylinder or sphere
with `realization_policy` of `inherit` or `project` may refine the magnetic
owner without changing its volume marker. The pilot and all candidates use
the same region policy. The most restrictive applicable upper target wins,
subject to the local lower bound. Requested sizes are targets. Local edge
lengths must be measured on the resulting mesh. This preparation runs on the
host for FEM CPU and FEM GPU. Device accuracy for these combined controls
remains unqualified. FDM CPU and GPU use a separate Cartesian discretization.

The optional arguments of `region.mesh(...)` default to `None` and map
unchanged to `object_regions[].mesh_policy` in ProblemIR. The positive
`maximum_element_size` and `minimum_element_size` are in $\mathrm m$ and
the minimum cannot exceed the maximum. A nonnegative `transition_distance`
in $\mathrm m$ grades the upper target toward the owner's background size.
Only `order=1` (dimensionless) is supported. The stable `owner_object` and
`region_id` bind the rule across renames. A disabled region contributes no
field. Automatic preparation rejects conformal subdivision and regional
material or texture changes before the pilot because the magnetic source
sampler currently identifies each material and texture by its body marker.
Ordinary Build retains its existing conformal box and cylinder support.
Verify owner identity, region ID, field target and marker membership in
addition to the global mesh counts.

The optional true flag is serialized as `automatic.airbox.force`; forced
body IDs are stored in `automatic.forced_body_object_ids`, a subset of
`automatic.body_object_ids`. An omitted flag or list preserves the
constrained behavior. The preparation report records both force selections
alongside effective size and grading settings.

### Static suggestion from neighbouring magnetization directions

For one selected magnetic Tet4 part, Control Room can scan all six edges of
each tetrahedron in a current full nodal magnetization field. It compares
the directions at the two endpoints using the normalized dot product.

```{math}
:label: eq-fem-neighbour-angle
\theta_{ij}=\arccos\!\left(\operatorname{clip}\left(
\frac{\mathbf m_i\cdot\mathbf m_j}{\lVert\mathbf m_i\rVert\lVert\mathbf m_j\rVert},-1,1
\right)\right), \qquad
\ell_{ij}=\lVert\mathbf x_i-\mathbf x_j\rVert .
```

The largest angle identifies a change in direction worth inspecting. Longer edges can produce larger angles even in a smooth field.
This heuristic gives neither an energy error bound nor a gradient per metre.
Scanning repeated shared edges leaves the maximum unchanged. The first
maximum in cell and local vertex order supplies the midpoint in world
coordinates. The proposed point radius and transition each equal the edge
length, with a target of half that length. All three are editable.

Only a complete three-component field with matching domain generation and
topology identity is eligible. A sampled or incomplete field, zero or
non-finite direction, invalid edge, unsupported cell or stale generation
cancels the proposal. A uniform direction has no preferred edge. Applying
the draft writes a static `LocalRule` in the owner's `size_fields`.
Its optional `field_origin` records `metric` equal to `max_neighbor_angle`,
`generation_id`, `part_id`, `field_revision`, `angle_rad` and `edge_length_m`.
The first four entries are strings, the angle is in radians between zero
and pi, and the length is positive in metres. Endpoints are not persistent
identifiers. The same geometry-only rule feeds FEM CPU and FEM GPU.
FDM uses a structured grid. No solver state is transferred. Inspect the
realized edges and compare the wall position and exchange energy in a new
solve before accepting a refinement.

The Python function `mesh_diagnostics.suggest_magnetization_angle` takes
the current mesh, one part marker, full nodal vectors and identities for the
mesh and field. Both pairs of generation and topology identifiers must agree.
The caller supplies these identifiers from the same immutable snapshots.
Only nodes incident on the selected marker need a nonzero direction.
Pass the returned keyword arguments to `mesh.local_rule` after inspection.

For `mesh_diagnostics.suggest_quality`, use the global statistics of that
mesh. If the minimum gamma is below 0.08, choose the first gamma-ranked
element. Otherwise use the first SICN-ranked element if the fifth percentile
is below 0.1. Return no proposal when both thresholds pass. The world box has
side length four times the global mean edge length and a size target of
half that mean. All lengths are in metres. Require per-element statistics
and verify the centroid against the current cell before proposing a rule.

### Measurements of local selections

The shared-domain report stores a `measurement` and per-rule `coverage` on
each resolved hit of `size_fields_realized`. An applied Gmsh field gives
no guarantee that a cell lies in the target. For linear tetrahedra, select
cells by their centroid in the resolved world-space core, including its
boundary. Apply the requested volume restriction before computing statistics.
For unrestricted selections the air and magnetic counts explain the mix.
This is a census of selected centroids. It cannot certify wall thickness,
the exact CAD interface, a narrow gap or the error of the solution.
For a wall, identify triangular faces incident on only one tetrahedron of
the selected owner, combining its subregion markers before extracting faces.
Accept that owner's centroids within the requested distance of these triangles.
For two bodies use their shared triangular faces. Across a gap, require both
distances to the two owner surfaces to be within the specified thickness.
An optional spherical anchor intersects the distance test. This measures
distances to the realized piecewise planar boundary, which can differ from
the CAD distance used for sizing. Unresolved surfaces, empty selections,
unsupported cells and missing hits remain unmeasured. Exclusions count
separately. Never extrapolate coverage from a sample.

The per-cell length is the longest of the six edges. The median, 95th
percentile and maximum of those lengths use metres. For signed tetrahedron
volume $V$ in cubic metres and edge lengths $l_i$ in metres, the dimensionless
mean ratio is $12(3|V|)^{2/3}/\sum_{i=1}^{6}l_i^2$. A regular tetrahedron
scores one. Count every $V\leq 0$ separately even if its unsigned shape
score looks good. Group invalid cells and cells below a diagnostic mean
ratio of 0.1 by shared triangular faces. Report group bounds, counts and
minima. At most eight groups per selection are shown. Above 4096 weak cells,
omit connectivity analysis and set `weak_groups_truncated`. This threshold
is a display aid, not a solver acceptance test.

Use `fm.mesh_diagnostics.weak_clusters(mesh)` for the whole Tet4 mesh and
`fm.mesh_diagnostics.measure_hits(mesh, rows)` for resolved rules. For a
resolution study, pass ordered snapshots with the same `geometry_sha256`,
distinct `generation_id` values, `input_sha256` and `size_fields_realized`
to `fm.mesh_diagnostics.compare_resolutions(levels, tolerances=tolerances)`.
Optional named SI `observables` are compared between consecutive meshes.
Set the unit and nonnegative absolute and relative tolerances in advance.
An observable is within tolerance when its absolute change is at most
`atol + rtol * abs(finer_value)`. This test alone does not establish
convergence. Keep materials, forcing, solver tolerances and solution branch
fixed and check at least three resolutions. Save the returned summary with
`fm.mesh_diagnostics.save_convergence(summary, path)` to a new JSON file.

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
allowance. The preview screens the requested sizes against the work budget
before it coarsens the pilot. Its local targets are estimates.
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
surface facets can underestimate the aperture. If the pilot curvature
factor is unspecified or exceeds 0.60, preparation rebuilds the pilot at
0.60 and traces the normals again. It retains a tighter authored factor
in the first pilot. Interactive preview uses a single coarse pilot and skips
this second curvature pass. A narrow opening can therefore change the sizing
proposal during preparation.

During Prepare, each sampled same-body clearance is identified by its
physical segment and the positive material marker of its two walls.
After remeshing, the search extends the segment by one original width at
each end. The connected air interval on that line must contain the old
midpoint and meet the same material at both ends. Each wall may move by
up to half the old width, and at least half the old aperture must remain
open. These allowances accommodate changes in surface faceting. A second
opening elsewhere in the same body cannot satisfy this check.

If the refined pilot loses a clearance, preparation stops with its marker
and coordinates. If a candidate loses one, the geometry report records
the original endpoints and marker in `missing_clearances` and the candidate
fails the geometric check. Automatic air sizing measures the chords between
the retraced walls. Body-only sizing verifies the existence of the opening
while preserving the authored air controls.

The initial air target depends on the sampled width $w$. The magnetic
target uses $h_*$, the smaller of the thickness limit $\ell/N_m$ and the
applicable curvature limits at the two ends of the magnetic normal.
Here $N_a=4$ and $N_m=3$.

```{math}
:label: eq-fem-auto-normal-target
h_{\mathrm{air}}=\frac{0.59\,w}{N_a}
\begin{cases}
1/2 & \text{across a same-body air clearance with } w<h_{\max},\\
1 & \text{across other air clearances},
\end{cases}
\qquad h_{\mathrm{mag}}=0.59\,h_* .
```

For a normal of length $\ell$, let $h_{\mathrm{loc}}$ be $h_{\mathrm{air}}$
in air and $h_{\mathrm{mag}}$ in the magnet. Across a narrow same-body air
clearance, and along magnetic normals in a body with such a clearance, the
local target occupies a cylinder centred at the segment midpoint with its
axis parallel to the segment. Its radius $r_c$ and full height $L_c$ are

```{math}
:label: eq-fem-auto-normal-cylinder
b=\begin{cases}
N_a h_{\mathrm{air}} & \text{across a narrow same-body air clearance},\\
\min(\ell,N_m h_*) & \text{along a magnetic normal in the affected body},
\end{cases}
\quad r_c=1.5h_{\mathrm{loc}}+0.65b,
\quad L_c=\ell+3h_{\mathrm{loc}}.
```

For example, a 3 nm narrow air clearance gives $h_{\mathrm{air}}=0.22125$ nm.
A 10 nm magnetic normal with $h_*=1$ nm gives $h_{\mathrm{mag}}=0.59$ nm,
$r_c=2.835$ nm and $L_c=11.77$ nm. An oblique normal of the same length and
target receives a cylinder of the same dimensions, rotated with the segment.
Outside the cylinder, the field grades toward the far size using the growth
hint for its air or magnetic owner.

The other normal probes use an axis-aligned box enclosing the two endpoints.
For a unit direction with Cartesian components $n_i$, the box extends by
$d_i$ beyond each end of the segment's projection onto axis $i$,

```{math}
:label: eq-fem-auto-normal-box
d_i=1.5h_{\mathrm{loc}}+0.65\ell\sqrt{1-n_i^2}.
```

Rotating an oblique segment can change these boxes' coverage. Preparation
checks the realized P2 cost against the DOF budget and measures the geometric
chord limits along the full segments. Finite sampling can miss a defect
absent from the first surface mesh or its sampled normals.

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
`retrace_same_body_clearances` locates each previously sampled same-body
opening on the physical line of its pilot probe.
The interpolation and exchange indicators request local size reductions.
`realize_automatic_mesh` combines those requests with authored floors.
`_select_grading` compares complete candidates and `air_neighbor_growth`
measures shared-face ratios. The existing shared-domain report returns
the evidence under `automatic_mesh`. When `study.automatic_mesh` is active,
live Build Mesh executes `_build_automatic_scene_mesh` through the same
`realize_automatic_mesh` pipeline without creating a `RunIntent`; scenes
without `automatic_mesh` keep the geometry-only authoring path. [Mesh policy](../adr/0027-canonical-fem-mesh-policy-and-quality-evidence.md) · [Geometry-only Mesh Build](../adr/0074-geometry-only-mesh-build.md)

(fem-auto-thin-film)=
## A layered tetrahedral film

For a single isolated Box authored as a tetrahedral thin film with the
thickness along $z$, the automatic body policy measures three or more
exact layer intervals along the normal. It uses the authored number of
layers as a lower bound. The normal chord criterion remains $t/N_m$,
where $t$ is the film thickness in metres and $N_m=3$. A requested
in-plane minimum remains a hard constraint. The material and texture
indicators set an independent in-plane target for the extruded plane mesh.
The provisional and final meshes use the same conforming layered Tet4 route
and preserve body and air markers.

For a uniform initial magnetization in the Box, the volume term in
{eq}`eq-fem-auto-open-field` vanishes. The reference integrates the Coulomb
kernel on the six rectangular faces with constant charge density
$\sigma=\mathbf M\cdot\mathbf n$, in $\mathrm{A\,m^{-1}}$. In local face
coordinates, $u,v$ are the in-plane source distances relative to the
evaluation point and $d$ is its signed normal distance. All three are in
metres. A primitive for the surface integral of $1/r$ is

```{math}
:label: eq-fem-auto-rectangular-face
r=\sqrt{u^2+v^2+d^2},\qquad
F(u,v,d)=u\,\operatorname{asinh}\frac{v}{\sqrt{u^2+d^2}}
+v\,\operatorname{asinh}\frac{u}{\sqrt{v^2+d^2}}
-|d|\operatorname{atan2}(uv,|d|r).
```

The rectangular integral is the alternating sum of the four corner
values of $F$, in metres. The code evaluates $\mathbf H_\infty$ using
the differentiated primitive and applies the same boundary and interpolation
tolerances as for a tetrahedral source. Face potentials are finite at edges
and vertices. The field indicator compares vectors at interior quadrature
points. The reference cost is independent of the number of magnetic
tetrahedra. Dimension-only estimation can evaluate bounds without a
tetrahedral pilot. The full mesh optimizer runs the unchanged field
interpolation check on air tetrahedra. It uses a linear distance ramp for
local air refinements and inserts interior air points from cells that fail
the interpolation check, preserving the magnetic layer planes. The grading
search measures the refined candidates at the pilot probe locations.
Read out the chosen Box, layer count, in-plane size and reference
method from the preparation report. Restarting from old node-ordered values
after re-meshing requires a new relaxation or a separately verified transfer
of magnetization to the new mesh. Native FEM CPU and FEM GPU consume the same
geometry preparation and keep their own solver execution contracts.

(fem-auto-validation)=
## Validation

Source tests compare analytic open-space fields and boundary behavior, verify
the P2 indicator on affine fields, measure true chords through Tet4 cells and
check canonical authoring round trips. The recorded native qualification at
`852390207f5a648d4bfa5ec87bbf70c57ce12033` covers the unperforated bilayer
and coaxial shells on CPU and GPU. Its field probes use a continuous
nodal P1 projection and need a matched observable close to interfaces.
[Measured geometry, field and device results](../guides/fem-airbox-auto-qualification.md)

The perforated examples request the same two $24\times12\times4$ nm strips,
a 4 nm gap and a 3 nm diameter through-hole centred at $x=4$ nm in the upper
strip. Both request one overdamped RK23 relaxation step in FP64 with a Robin
airbox. The author reported that `3723e8dc236624b75b8ddcdae19a25c8c1c99bbe`
produced matching node coordinates, Tet4 connectivity and material markers
for the two device requests. That mesh used axis-aligned sizing boxes for
the normal probes and had 286,834 tetrahedra, 387,178 P2 potential DOF and
130 passing geometry probes. The CPU attempt ended before its first accepted
native step. [Perforated-strip preparation report](../guides/fem-airbox-auto-qualification.md)

Qualification with the normal-aligned cylinders requires fresh preparation
reports for both device requests, including the realized topology, geometry
and field checks, and P2 cost. Native CPU–GPU comparison then requires an
accepted step and resolved-device evidence on each device, followed by
comparison of the stored `H_demag` vectors at matching physical points,
including points inside the hole.

The [finite CoFeB example](../../examples/airbox_auto_qualification/cofeb_thin_film_gpu.py)
uses $2300\times700\times1.7$ nm, uniform magnetization along $y$, and an
in-plane minimum of 6 nm. With Gmsh 4.15.2, preparation selects a
$2875\times1275\times576.7$ nm Robin domain and a 9.38 nm in-plane target
with three thickness intervals. All nine normal chords met the geometry
criterion. The 615,072-element candidate has 828,765 P2 potential degrees of
freedom, with a maximum sampled air interpolation error-to-tolerance ratio
of 0.950. The estimated RMS boundary truncation error is 92.1 A/m at a limit
of 326.4 A/m. These measurements cover mesh preparation for the prescribed
texture.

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
| `packages/fullmag-py/src/fullmag/meshing/_suggestions.py` | `suggest_magnetization_angle`, `suggest_quality` | Create static Python rule proposals from nodal vectors and current quality statistics. | Source check |
| `apps/control-room/src/modules/viewport-3d/model/localMagnetizationAngle.ts` | `suggestMagnetizationAngle` | Scan current Tet4 edges and stage a static sizing proposal. | Source check |
| `apps/control-room/src/modules/viewport-3d/model/localMagnetizationAngle.test.ts` | `magnetizationAngleFixture` | Check angle, SI midpoint, incomplete samples and cancellation. | Source check |
| `packages/fullmag-py/src/fullmag/mesh_diagnostics.py` | `measure_hits` | Local Tet4 centroid census and bounded face-connected diagnostics. | Source check |
| `packages/fullmag-py/src/fullmag/mesh_diagnostics.py` | `compare_resolutions` | Compare ordered mesh observations at fixed geometry in SI units. | Source check |
| `packages/fullmag-py/tests/test_mesh_diagnostics.py` | `test_quality_uses_signed_volume_and_face_connected_groups` | Check orientation, shape, centroid coverage and adjacent weak cells. | Source check |
| `packages/fullmag-py/src/fullmag/world.py` | `class StudyAirboxHandle` | Airbox sizing authoring intent. | Source check |
| `packages/fullmag-py/src/fullmag/world.py` | `class GeometryMeshHandle` | Magnetic body sizing authoring intent. | Source check |
| `crates/fullmag-ir/src/mesh_policy.rs` | `FemAutomaticMeshIR` | Typed automatic intent and stable ordering. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_magnetostatic_reference.py` | `class MagnetostaticReference` | Potential and vector field of the prescribed magnetic source. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_box_reference.py` | `class UniformBoxReference` | Rectangular surface reference for a uniform film. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py` | `_layered_box_workflow` | In-plane and thickness policy for an isolated Box. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_airbox_extent.py` | `choose_airbox` | Boundary conditions and finite-volume fit. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_airbox_extent.py` | `_solve_harmonic` | Assemble all outer face contributions in the harmonic correction. | Source check |
| `packages/fullmag-py/tests/test_fem_automatic_airbox_kernel.py` | `test_all_boundary_faces_contribute_at_edges_and_corners` | Compare the correction with the affine solution for both boundary conditions. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_mesh_features.py` | `discover_features` | Probe surfaces, clearance and curvature. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_mesh_features.py` | `measure_features` | Material-aware tetrahedron intersections and coverage. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_mesh_features.py` | `retrace_same_body_clearances` | Retrace the same opening on its original probe line and check both wall markers. | Source check |
| `packages/fullmag-py/tests/test_fem_automatic_mesh_features.py` | `test_retrace_distinguishes_two_bores_on_one_body_and_detects_a_foreign_wall` | Detect a lost opening among two in the same body and a change of wall material. | Source check |
| `packages/fullmag-py/tests/test_fem_automatic_mesh_features.py` | `test_body_automatic_sizing_checks_bores_without_refining_or_measuring_manual_air` | Check clearance identity during body-only sizing with manual air controls. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_field_mesh_size.py` | `field_error_on_tetrahedra` | Vector error of quadratic potential interpolation. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_field_mesh_size.py` | `texture_error_on_tetrahedra` | Magnetic texture and exchange indicators. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py` | `_select_grading` | Rank budget-compliant graded meshes and retain their measured errors. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py` | `_size_for_normal` | Convert a measured normal chord into the local size and refinement dimensions. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py` | `_local_descriptors` | Set the field shape and growth hint for its owner. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py` | `_configure_mesh_size_fields` | Apply the graded cylinder and box profiles to their Gmsh volumes. | Source check |
| `packages/fullmag-py/tests/test_fem_automatic_mesh_features.py` | `test_confined_bore_sizing_preserves_radius_for_a_rotated_magnetic_normal` | Check the cylinder axis, dimensions and growth hint after rotating a magnetic normal. | Source check |
| `packages/fullmag-py/tests/test_fem_automatic_airbox_estimate.py` | `test_bore_normal_retains_its_full_length_but_localizes_the_curvature_limit` | Check the magnetic target and transverse extent along a bore normal. | Source check |
| `packages/fullmag-py/tests/test_fem_automatic_airbox_estimate.py` | `test_mesh_proposal_uses_one_coarsened_pilot_and_preserves_local_limits` | Check that preview uses one coarse pilot and preserves the local size limits. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_field_mesh_size.py` | `air_neighbor_growth` | Measure growth across shared air faces on the realized mesh. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py` | `realize_automatic_mesh` | Local controls, candidate selection and evidence. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py` | `estimate_automatic_airbox` | Estimate bounds and initial targets before candidate refinement. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py` | `_effective_settings` | Read realized local fields and resolved settings from the selected mesh. | Source check |
| `packages/fullmag-py/src/fullmag/model/problem.py` | `build_geometry_assets_for_request` | Validate region eligibility and forward regions to pilot and candidate builds. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_size_field_plan.py` | `_build_field_stack` | Resolve region fields and owner-specific targets. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/_automatic_mesh.py` | `_resolve_forced_sizing` | Preserve local fields while replacing forced body targets. | Source check |
| `packages/fullmag-py/tests/test_geometry_mesh_build.py` | `test_automatic_preparation_keeps_region_and_forced_owner_fields` | Compare automatic pilot input against the authored region and local field. | Source check |
| `crates/fullmag-api/src/router_v2/handlers/meshing/mesh.rs` | `estimate_mesh_airbox` | Estimate bounds for the current committed scene revision. | Source check |
| `crates/fullmag-api/src/router_v2/handlers/meshing/mesh.rs` | `get_mesh_shared_domain_report` | Publish automatic sizing evidence with the mesh revision. | Source check |
| `packages/fullmag-py/src/fullmag/meshing/geometry_mesh_build.py` | `_build_automatic_scene_mesh` | Realize automatic FEM sizing during live shared-domain mesh builds without a RunIntent. | Source check |
| `packages/fullmag-py/tests/test_fem_automatic_mesh_authoring.py` | `test_managed_scene_preserves_automatic_mesh_intent` | Check the managed SceneDocument round trip. | Source check |
