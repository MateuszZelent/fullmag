# Automatic FEM airbox and magnetic mesh sizing

Status: implementation contract. Runtime qualification is recorded per case and device.

## Model and scope

In an isolated system with prescribed magnetization and uniform permeability $\mu_0$, the open-space scalar potential is

$$
\phi_\infty(\mathbf x)=\frac{1}{4\pi}
\left[\int_{\Omega_m}\frac{-\nabla\cdot\mathbf M}{|\mathbf x-\mathbf y|}\,\mathrm dV+
\sum_f \int_f \frac{(\mathbf M^{-}-\mathbf M^{+})\cdot\mathbf n_f}{|\mathbf x-\mathbf y|}\,\mathrm dS\right],
\qquad \mathbf H_\infty=-\nabla\phi_\infty .
$$

$\phi$ has units $\mathrm A$. $\mathbf M=M_s\mathbf m$ and $\mathbf H$ have units $\mathrm{A\,m^{-1}}$. The unit normal $\mathbf n_f$ points from the minus side to the plus side. A piecewise P1 magnetic source has a constant cell divergence and a face charge linear on triangular facets. Magnetization on an exterior face has zero trace on its air side.

For a rectangular domain $B$ and frozen sources, $u=\phi_B-\phi_\infty$ is harmonic. Homogeneous Dirichlet gives $u=-\phi_\infty$ at the boundary. Homogeneous dipolar Robin gives $\partial_n u+\beta u=\mathbf H_\infty\cdot\mathbf n-\beta\phi_\infty$, with $\beta=2/R_\star$ in $\mathrm{m^{-1}}$ for the isolated native convention. $R_\star$, in $\mathrm m$, is half the largest domain extent. The cutoff error is $-\nabla u$ in $\mathrm{A\,m^{-1}}$. Use identical fixed probes in source bodies, significant gaps and requested observation regions. Account for the resolution of the auxiliary harmonic solution. [Native boundary convention](../../backends/fem/cpu/mfem/interactions/demag_poisson_boundary.cpp)

Estimate the local resolution of the potential with
$\eta_{H,K}=\big(|K|^{-1}\int_K\|\mathbf H+\nabla I_{p,K}\phi\|^2\,\mathrm dV\big)^{1/2}$ in $\mathrm{A\,m^{-1}}$. Interpolation order $p$ matches the intended solver stage. Native isolated tetrahedral Poisson uses P2. This indicator estimates representability of the field at prescribed magnetization. Full solve comparison establishes the error of the discrete solution. For initial calibration, the local scale is $S_H=a_H+r_H\,\mathrm{RMS}(\|\mathbf H\|)$, with $a_H=1000\ \mathrm{A\,m^{-1}}$ and $r_H=0.02$. Allocate an explicit share of this scale to source, boundary and interpolation errors. [Native order selection](../../backends/fem/cpu/mfem/interactions/demag_poisson_lifecycle.cpp)

## Geometric and magnetic limits

Normal clearance $w$ and thickness $t$ have units $\mathrm m$. Air gaps require at least four cells across $w$ and a maximum cell chord $w/4$ on a measured normal. A selected magnetic region requires at least three cells across $t$ and maximum chord $t/3$. Detect opposed patches from the same body as well as distinct bodies, using the material along the joining segment to classify it. A curved patch with curvature radius $R$ and sagitta error $\delta$ in $\mathrm m$ has tangent chord limit $2\sqrt{2R\delta-\delta^2}$. These limits apply at zero magnetization. Linear surface facets are validated separately from exact CAD geometry.

For magnetic bodies use local exchange length $\ell_\mathrm{ex}=\sqrt{2A_\mathrm{ex}/(\mu_0 M_s^2)}$ and, for positive uniaxial anisotropy, $\Delta=\sqrt{A_\mathrm{ex}/K_\mathrm{eff}}$ as initial scales in $\mathrm m$. $A_\mathrm{ex}$ is in $\mathrm{J\,m^{-1}}$ and $K_\mathrm{eff}$ in $\mathrm{J\,m^{-3}}$. Check texture interpolation and the exchange energy $\int_K A_\mathrm{ex}|\nabla\mathbf m|^2\,\mathrm dV$ against independently sampled texture. Material-interface limits apply to the shared triangulation. Apply the smallest active local upper bound and respect user floors. Propagate small sizes outward with a gradual transition and measure the final mesh. [Mesh acceptance](0105-fem-meshing-production-acceptance.md) · [Local geometry controls](0107-airbox-feature-refinement.md)

## API, canonical intent and preparation

- `study.airbox.auto(enabled: bool, *, field_atol=None, field_rtol=None, max_dofs=None)` requests automatic extent and air sizing when enabled. Field tolerance and relative tolerance must be finite, with `field_atol > 0` in $\mathrm{A\,m^{-1}}$ and `field_rtol >= 0` dimensionless. `max_dofs` is a positive integer when provided. An explicit `size` and `center` fix the domain. `padding` by itself bounds the candidate from below.
- `body.mesh.auto(enabled: bool)` requests local optimization for a selected magnetic body and its shared interface. The object ID identifies the selection. `False` clears that option and retains the manually requested mesh settings.
- Both settings default to disabled. The v0.3 Python adapter carries the intent in `runtime_metadata.mesh_workflow.automatic`. The v0.4 mesh-policy contract carries automatic intent in `mesh_semantics.requested_policy.automatic` and retains legacy v1 manual policies. The completed preparation reports the tested extent, error estimates, constraints, element counts and chosen settings, together with the actual mesh.
- Python script and SceneDocument materialization use preparation once material and texture are available. Geometry-only Build Mesh follows ADR 0074. Preparation rejects unsupported routes and conflicts with exact, frozen or imported mesh constraints with a diagnostic.
- FDM CPU and GPU cannot execute this feature. FEM CPU and GPU use the same host preparation for isolated conforming Tet4 meshes. Native FEM still executes with the requested device and its normal physics operators. Paired periodic boundaries, modes with a different operator, induced magnetization and imported/source-locked meshes need separate qualification.

## Preparation evidence

The first automatic realization uses OCC-generated shared Tet4 domains. The
pilot supplies oriented interface facets and a frozen P1 magnetization source.
For uniform magnetization the evaluator removes canceling interior faces before
sampling the open potential. The auxiliary boundary calculation tests two
finite-volume resolutions with the native boundary coefficient. The preparation
samples both gap and material regions, with finite limits on source work and
auxiliary unknowns. It tests increasing clearances from the CAD envelope and
selects the first box that meets the reported cutoff budget. The field indicator
tracks fixed probe locations from the pilot to the nearest air cells in each
candidate. The report retains individual boundary errors and interpolation errors.

The CAD stage traces normals from a triangulated pilot interface and measures
new normal traces on the realized interface. The curvature restriction inside a
magnet comes from a bounded angle between adjacent facets. The reported normal
span is a mesh measurement. A continuous CAD deviation certificate is a
qualification step. Shared facets receive the strictest incident owner field.
A requested imported or frozen discretization requires its own preparation
path. An unpinned material can receive smaller cells at a shared interface
when air sizing applies, while its manual limits and material owner are retained.

The preparation uses at most three realized candidates for a selected box. Each
candidate records geometry checks, potential DOF before essential constraints,
and the estimated field error. The result carries `tolerance_unmet` when the
test samples exceed a target. If a later candidate exceeds an explicit potential
DOF cap, preparation retains the best earlier budget-compliant candidate. If the
first candidate exceeds the cap, preparation stops. The physical result remains bound
to the authored texture, geometry, material, boundary model and algorithm
version when restored from the mesh cache. The existing shared-domain report
resource exposes the evidence under `automatic_mesh` and the mesh resource
retains its snapshot revision.

A workflow with a new magnetization in a later stage requires corresponding
field coverage. Phase and modal qualification use their own reference cases.
Interpret the current indicator for the recorded prescribed initial state.

## Acceptance cases

| Case | Fixed inputs | Measures |
|---|---|---|
| Bilayer | Two $200\times100\times4$ nm rectangular films, 4 nm gap, $M_s=800$ kA/m, parallel and antiparallel normal magnetization | Vector field in each magnet and gap, including near the edge. For both boundary types evaluate at least two extents and refine the reference. |
| Curved stack | Coaxial annuli of radii 40–44 nm, 44–48 nm (air) and 48–52 nm, length 8 nm | Normal cuts at 29°, 73° and 137°, positive Tet4 volumes, shared facets, field and energy. |
| Irregular magnetic body | One $240\times160\times20$ nm body with a 36 nm wide open slot and a separate circular notch of radius 30 nm | Find paired walls inside the same body. Measure maximum air chord on five normals and deviation from the curved CAD surface. |
| Magnetic texture | Bloch wall with $A_\mathrm{ex}=15$ pJ/m, $M_s=521$ kA/m, $K=161.95$ kJ/m³ | Direction within 0.5° and each energy within 1% in the analytic 1D check. In 3D compare with independently refined reference. |

A runtime qualification records the reference and candidate meshes, resolved solver and device, actual device execution, field and energy discrepancies, time and peak memory. Qualification applies to the measured geometries and profiles.

## References

- [ADR 0027, mesh policy and quality evidence](../adr/0027-canonical-fem-mesh-policy-and-quality-evidence.md)
- [ADR 0074, geometry-only Mesh Build](../adr/0074-geometry-only-mesh-build.md)
- [Analytical magnetostatic fields of triangular and tetrahedral sources](https://arxiv.org/abs/2004.11700)
