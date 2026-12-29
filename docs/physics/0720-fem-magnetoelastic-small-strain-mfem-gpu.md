# FEM magnetoelastic small-strain (MFEM CPU & GPU)

- Status: reference contract (`FEM CPU` HPC and `FEM GPU` v2.1 executable cores implemented)
- Owners: fullmag-core
- Last updated: 2026-12-04
- Parent note: `docs/physics/0700-shared-magnetoelastic-semantics.md`
- Related specs: `docs/specs/problem-ir-magnetoelastic-v1.md`, `docs/specs/mechanical-bc-policy-v0.md`, `docs/specs/output-naming-policy-magnetoelastic-v1.md`
- Related physics notes: `docs/physics/0410-fem-exchange-demag-zeeman-mfem-gpu.md`, `docs/physics/0725-coupled-magnon-polaron-frequency-domain.md`

---

(fem-mel-problem-statement)=
## 1. Problem statement

This note defines the finite-element (FEM) discretization and solver architecture for bidirectional
small-strain magnetoelasticity and elastodynamics on unstructured and layered mixed meshes in
Fullmag across `FEM CPU` (OpenMP + Intel oneMKL PARDISO + OpenMPI/ParMETIS/MUMPS) and `FEM GPU`
(NVIDIA `cuDSS`, `libCEED`, and dual-path `Hypre 3.1.0` GPU `BoomerAMG`). Building directly on
Fullmag's shared conformal mesh (`0106`), the mechanical subsystem extracts a vacuum-free
`mfem::SubMesh` / `mfem::ParSubMesh` over $\Omega_{\text{mech}} = \Omega_{\text{FM}} \cup \Omega_{\text{NM}}$
excluding $\Omega_{\text{air}}$ and all `Pyramid5` air-transition elements, reconstructs exposed
boundary attributes via `FaceKey`, prevents shear/thickness/volumetric locking, enforces
multi-component rigid-body Fredholm compatibility, integrates elastodynamics with Chung–Hulbert
`Generalized-α` + stiffness filter $\phi_{\text{stiff}}$ + Defect-Correction `RK45`, and supports
both direct GPU Cholesky (`GpuElasticCudssSolver` with Frozen-Factor PCG) and matrix-free
`libCEED` + `Hypre BoomerAMG` at scale.

### Support and qualification matrix

| Solver | Device | Status | Scope and evidence summary |
|---|---|---|---|
| FEM | CPU | `implemented` | Executable single-node & MPI `SubMesh` + `FaceKey`, 3-constraint `ParMETIS` (`ncon = 3`) + `ParSubMesh::CreateFromDomain`, `MITC6/ANS+EAS-1`, `Tet10` $\bar{\mathbf{B}}$, Intel `oneMKL PARDISO` (In-Core, NVMe OOC, Frozen-Factor PCG + `mkl_sparse_d_mv` Inspector-Executor), distributed `MUMPS` BLR & exact Sylvester inertia, distributed `HyprePCG+BoomerAMG(SetElasticityOptions)`, `Central Difference`, `Generalized-α`, `ADE-CFS-PML`, acoustic drives, and quadrature FDT implemented in `backends/fem/cpu/mfem/mechanics/*`. |
| FEM | GPU | `implemented` | Executable GPU-resident `GpuElasticCudssSolver` (cuDSS Cholesky + `CudssDeviceGraph` + sync-free Frozen-Factor PCG with explicit Euclidean residual), `CeedElasticOperator` (`libCEED` PA + `Hex27` LOR + `Tet10`/`Prism15` $p$-MG), dual-path `Hypre 3.1.0` GPU `BoomerAMG` (`coarse_relax_type = 18`, 6-RBM `GM-2` migration), `DeviceCsrTriple` (quadrature-point gradients and magnetic interpolation), GPU `ADE-CFS-PML`/drives/Philox FDT/Defect-Correction `RK45`, and primal-dual `PGBB`/`NCG` implemented in `backends/fem/gpu/cuda/mechanics/*` with device-resident field operations. The free-DOF residual certification reads two scalar norms and synchronizes the solve stream. |
| FDM | CPU | `not-applicable` | FDM small-strain magnetoelasticity is owned by `docs/physics/0710-fdm-magnetoelastic-small-strain.md`. |
| FDM | GPU | `not-applicable` | FDM small-strain magnetoelasticity is owned by `docs/physics/0710-fdm-magnetoelastic-small-strain.md`. |

---

(fem-mel-governing-equations)=

The conforming-contact check indexes boundary face boxes in a median-split
bounding-volume tree. Candidate faces undergo the same opposite-normal,
coplanarity and projected polygon-area tests. The 2D orientation test scales
its roundoff with the products of the projected coordinates (m²). Facets that
touch only along an edge or point have zero intersection area.

For disconnected mechanical components, let $n_c$ be the number of fine displacement DOFs on component $c$ and $r_c\leq 6$ the dimension of its geometrically admissible rigid motions. The GPU setup forms $R_c$ and $M_cR_c$ on component DOFs, with $R_c^T M_c R_c=I$. Essential constraints and roller rotations are applied in the solver coordinates. Local pivot rows give $r_c$ independent gauge constraints. The host stores $2\sum_c n_c r_c\leq12\sum_c n_c$ basis coefficients. Orthogonalization and pivot selection only compare modes on the same component. Hypre interpolation uses at most six coarse columns, obtained by combining the corresponding mode on each disconnected component after restriction to the coarse DOFs. The physical Fredholm test and the mass-orthogonal projection retain separate component coordinates.

Essential constraints act directly on the six normalized rigid coordinates of each solid. The
nullspace is computed from the constrained rows with pivoted, reorthogonalized Gram–Schmidt.
For two parallel roller planes the kernel contains two tangent translations and rotation about
the common normal. Tilting one plane by $10^{-7}$ rad leaves translation along their intersection.
The CPU and GPU basis builders are tested on both physical Hex8 geometries.

Components with fewer rigid motions share the same GM-2 column count as a free component.
Their restricted physical columns keep their signs and relative nodal values. Additional
columns are selected for independence on the local coarse rows. A fully fixed model supplies
zero rigid interpolation columns. The packing test includes a component with only axial
translation between cardinal roller faces and a fully fixed component in the same mesh.

## 2. Governing weak form and discrete operators

### 2.1 `SubMesh` / `ParSubMesh` extraction, `FaceKey` reconstruction, and Galerkin weak form

From the parent magnetostatic mesh $\mathcal{T}_D$ covering $D = \Omega_{\text{FM}} \cup \Omega_{\text{NM}} \cup \Omega_{\text{air}}$,
Fullmag extracts the conformal mechanical submesh `mfem::SubMesh::CreateFromDomain` (or
`mfem::ParSubMesh::CreateFromDomain` under MPI) restricted strictly to $\Omega_{\text{mech}} = \Omega_{\text{FM}} \cup \Omega_{\text{NM}}$.
Because `Pyramid5` transition elements exist solely in `transition_air` $\subset \Omega_{\text{air}}$,
the extracted mechanical submesh $\mathcal{T}_{\text{mech}}$ **contains zero `Pyramid5` elements**
and uses standard polynomial families (`Tet4`/`Tet10`, `Prism6`/`Prism15`/`Prism18`, `Hex8`/`Hex27`)
with `Ordering::byVDIM` ($3\times 3$ nodal supernodes). Immediately after extraction,
`reconstruct_submesh_boundary_attributes` maps every newly exposed $\partial\Omega_{\text{mech}} \cap \partial\Omega_{\text{air}}$
boundary facet through `GetParentVertexIDMap()` to a canonical sorted vertex tuple **`FaceKey`**,
restoring authored Dirichlet, IDT traction, and impedance tags stripped during parent airbox
assembly.

For an elastic-only solid, $\Omega_{\mathrm{FM}}=\varnothing$ and the magnetic
load integral in {eq}`eq-fem-submesh-weak-form` vanishes. Positive volume
markers select the elastic materials. The displacement space, the prescribed
displacements and the applied tractions are the same as for the coupled
problem. Mixed Tet4, Prism6 and Hex8 parent cells use double precision on
the selected CPU or CUDA device. A Pyramid5 belongs to the air region (marker
zero). Magnetic state, interactions or drives require the magnetic topology
and ownership checks.

Seeking $\mathbf{u}_h(t) \in \mathcal{U}_{h,D}(t) \subset [H^1(\Omega_{\text{mech}})]^3$ for all
test functions $\mathbf{w}_h \in \mathcal{U}_{h,0}$ with $\boldsymbol{\Sigma}^{\text{mag}}(\mathbf{m}_h) = \boldsymbol{\sigma}^{\text{mel}}(\mathbf{m}_h) + \boldsymbol{\sigma}^{\text{rot}}(\mathbf{m}_h)$,
the variational elastodynamic weak form is:

```{math}
:label: eq-fem-submesh-weak-form
\begin{aligned}
\int_{\Omega_{\text{mech}}} \rho\,\ddot{\mathbf{u}}_h\cdot\mathbf{w}_h\,dV
&+ \int_{\Omega_{\text{mech}}} \left[(\eta_M + \Delta\eta_{\text{ABL}})\rho\,\dot{\mathbf{u}}_h\cdot\mathbf{w}_h + \boldsymbol{\varepsilon}(\mathbf{w}_h):\boldsymbol{\eta}_{\text{KV}}^{\text{lab}}:\boldsymbol{\varepsilon}(\dot{\mathbf{u}}_h)\right] dV
+ \int_{\Gamma_{\text{imp}}} \mathbf{w}_h\cdot\mathbf{Z}_{\text{LK}}\dot{\mathbf{u}}_h\,dS \\
&+ \int_{\Omega_{\text{mech}}} \bar{\mathbf{B}}(\mathbf{w}_h)^{\mathsf{T}}\mathbf{C}_V^{\text{lab}}\bar{\mathbf{B}}(\mathbf{u}_h)\,dV
= -\int_{\Omega_{\text{FM}}} \boldsymbol{\Sigma}^{\text{mag}}(\mathbf{m}_h):\nabla\mathbf{w}_h\,dV + \mathcal{L}_{\text{ext}}(t; \mathbf{w}_h).
\end{aligned}
```

Integrating by parts over $\Omega_{\text{FM}}$ and $\Omega_{\text{NM}}$ shows that **without
differentiating $\mathbf{m}_h$ and without adding surface terms**, `eq-fem-submesh-weak-form`
automatically enforces both the inhomogeneous free-surface condition
$(\boldsymbol{\sigma}^{\text{el}} + \boldsymbol{\sigma}^{\text{visc}})\cdot\mathbf{n} = -\boldsymbol{\Sigma}^{\text{mag}}\cdot\mathbf{n}$
on $\partial\Omega_{\text{free}} \cap \partial\Omega_{\text{FM}}$ and the exact acoustic pumping
stress jump across the conformal interface $\Gamma_{\text{FM/NM}}$. To guarantee exact semi-discrete
energy conservation, the nodal magnetoelastic effective field is computed via the **Discrete
Variational Adjoint Pair** from the exact same discrete quadrature energy $E_{\text{mel},h}(\mathbf{m}_h, \mathbf{u}_h)$:
$\mathbf{g}_{\text{mel},a} = \partial E_{\text{mel},h} / \partial \mathbf{m}_a$, projected via
$\mathbf{H}_{\text{mel},a} = -(\mu_0 M_{s,a} w_a)^{-1}\mathbf{g}_{\text{mel},a}$ (Lumped-Adjoint)
or consistent weighted mass $\mathbf{M}_{M_s}$ (Consistent-Mass Adjoint).
The lumped field denominator at vertex $a$ includes every incident magnetic element,
including a ferromagnet with zero magnetoelastic constants. For cellwise saturation
magnetization it is $\mu_0\sum_{K\subset\Omega_{\mathrm{FM}}} M_{s,K}\int_K\psi_a\,dV$.
Nonmagnetic elastic elements and air contribute zero magnetic moment. At an interface
between equal-volume affine elements of saturation $M$ and $3M$, a field derivative
supported only in the first element is divided by four times that element's nodal moment.


At every integration point of element $K$, let $m_q=\sum_a\psi_a(q)m_a$ and
$F_q=\sum_j u_j\otimes\nabla N_j(q)$, with linear magnetic shapes and displacement
order one or two. CPU and CUDA evaluate the constitutive energy at these interpolated
arguments. Summing $w_q e(m_q,F_q)$ gives the scalar energy in J. The force contracts
the magnetic stress with $-w_q\nabla N_j$ and the field scatters
$-w_q\psi_a(q)\partial_m e$ before magnetic mass normalization. First-order Melcher
stress enters the force, and its displacement-dependent part enters the rotational
stiffness. The energy density at a mechanical vertex is
$\sum_{K,q} w_q\psi_a(q)e_q / \sum_{K,q} w_q\psi_a(q)$ in J/m³. Mechanical
elements with zero coupling contribute to the denominator. For an affine tetrahedron
of volume $V$, unit vertex moments $(e_x,e_y,e_y,e_y)$ and $u_x=\gamma y$ yield
$E=B_2\gamma V\langle\lambda_0(1-\lambda_0)\rangle=3 B_2\gamma V/20$.
The nodal projection adds one P1 test function to the integrand. On an affine
tetrahedron with P1 magnetization and displacement order $p_u$, the symmetric
magnetoelastic density therefore requires polynomial exactness through degree
$2+p_u$. The projected magnetostrictive shear stress divided by $B_2$ equals
$1/5$ at the parent vertex carrying $e_x$ and $2/15$ at the other three.
Mechanical snapshot arrays store these values in mechanical submesh vertex order.
The native CUDA regression checks these moments against both FEM realizations
and also checks the force work and magnetic field. Its P2 case adds a quadratic
displacement with zero contribution to the integrated coupling energy and a
nonzero contribution to the local density. Both FEM lanes
project the total symmetric stress in Pa at the same quadrature points. Its
viscous part is $(\eta_{\rm KV}^{\rm lab}+\beta_R C^{\rm lab}) B v$ with engineering
shear rates in $Bv$. On B-bar elements, the elastic energy, elastic stress and
material viscous stress use the same quadrature and mean dilatation as their
assembled stiffness and damping operators. At each point their deviatoric
strain is unchanged. The kinematic strain and magnetoelastic constitutive
law continue to use the physical displacement gradient. For a unit isotropic
Hex8 with $u_x=a x(y-1/2)$ and $u_y=u_z=0$, the projected elastic energy
is $2G a^2/9$ J, where $G$ is the shear modulus. The unprojected bulk term
would add $K a^2/24$ J for bulk modulus $K$.
Mass damping and boundary impedance contribute body and boundary forces.

Tabulated acoustic envelopes use the exact sample value at each listed time,
including the final point under previous-sample interpolation. Outside the table,
each drive obeys its declared zero, hold, or error policy at trial and accepted
times. An explicit laser envelope supplies the complete temporal amplitude.

A time-domain ADE-CFS-PML profile is a Cartesian slab of its selected mechanical
object or, for an unqualified face, the global mechanical domain. For each
material and face normal $n$, $c_n$ is the fastest Christoffel speed along $n$.
For inward distance $s<w$, $d=-2c_n\log(R)(1-s/w)^3/w$ and
$\alpha=2\pi f_0 s/w$ in s⁻¹. Each quadrature point stores its own displacement
memory $p$ in m, with $\dot p+\alpha p=v_h(q)$ and inertia restoration
$+\int \rho d\alpha N_a p\,dV$. CPU and CUDA integrate the same weak load for
both displacement orders. An overlap of distinct active profiles requires a
multi-pole inertia model and produces an explicit error. The Cartesian
realization requires planar cardinal facets for an exterior selector. Every selected
Cartesian face must contain an interior displacement-quadrature sample in its slab
on the selected object. For a global face, support is the union across mechanical
materials. An unresolved face raises `fem_ade_cfs_pml_unresolved_width` before time
integration, with its face and owner marker. Coverage is tested independently for
each face even when one boundary condition selects several.

### 2.2 Anti-locking elements (`MITC6/ANS + EAS-1`), split `Prism6` quadrature, and `Tet` incompressibility policy

1. **`Prism6` thin-film anti-locking (`MITC6/ANS + EAS-1`) and split quadrature:**
   Naive 1-point centroid reduced integration on `Prism6` drops element stiffness rank from $12$ to
   $11$ (creating a zero-energy hourglass twist mode $\mathbf{u}_{\text{hg}} = (-(y-y_c)z, (x-x_c)z, 0)^{\mathsf{T}}$).
   Fullmag uses edge-midpoint Assumed Natural Strain (`MITC6/ANS`) for transverse shear combined
   with static condensation of a linear-in-$\zeta$ Enhanced Assumed Strain thickness mode (`EAS-1`),
   preserving **full rank `12` on 18 DOFs** (exact torsion energy $1/36$) and SPD symmetry while
   eliminating shear and Poisson thickness locking. Crucially, quadrature rules are **strictly split**:
   - **Elastic stiffness / `MITC6-ANS + EAS-1` on `Prism6` ($p_u = 1$):** `mfem::IntRules.Get(PRISM, 2)` (**`3 × 2 = 6` points**).
   - **Nonlinear magnetoelastic load and energy ($m^2 \nabla w$) on `Prism6` ($p_m = p_u = 1$):**
     because $m^2 \partial_\zeta w_z \sim L_1(\xi, \eta)^3$ has degree **$2p_m + p_u = 3$** on the
     triangle (where the 6-point rule yields $11/216$ instead of exact $1/20$, a $1.852\%$ error),
     Fullmag mandates **`mfem::IntRules.Get(PRISM, 3)` (`6 × 2 = 12` points)** of directional order
     $2p_m + p_u$ for quadratic $e_{\text{mel}}^{\text{sym}}$ and uniaxial $K_{u1}$ rotational terms.
   - **Fourth-order anisotropy terms in $\boldsymbol{\sigma}^{\text{rot}}$ ($K_{c1}, K_{u2} \neq 0$):**
     because $m^4 \partial_\zeta w_z \sim L_1^5$ has degree **$4p_m + p_u$**, the magnetoelastic
     quadrature order is elevated to $4p_m + p_u$ on `Prism`/`Hex` ($4p_m + p_u - 1$ on `Tet`).
2. **Tetrahedral incompressibility policy ($\nu \to 0.5$):**
   Pure displacement `Tet10` ($P_2/P_1^{\text{disc}}$) does not satisfy the 3D LBB condition on
   general meshes. Fullmag enforces a strict tiered policy in `v2.1`:
   - `Tet4`: fails closed for $0.48 \le \nu_{\text{eff}} < 0.499$ (requiring `Tet10`/`Hex8`/`Prism6`
     $\bar{\mathbf{B}}$); for $\nu_{\text{eff}} \ge 0.499$, the planner automatically elevates to
     mixed Taylor–Hood `P2/P1` (`displacement_order = 2`, magnetic `fe_order = 1`).
   - `Tet10`: applies **$\bar{\mathbf{B}}$ cell-averaged dilatation ($P_2/P_0$)** for
     $0.45 < \nu_{\text{eff}} < 0.499$ (preserving global DOF count and SPD Cholesky structure).
   - **Mixed Taylor–Hood $[H^1(\Omega_{\text{mech}}, P_2)]^3 \times H^1(\Omega_{\text{mech}}, P_1^{\text{cont}})$ (`v2.1`):**
     automatically activated (`use_taylor_hood_p2_p1 = true`, `use_b_bar_sri = false`) whenever
     $\nu_{\text{eff}} \ge 0.499$ on tetrahedral meshes, using continuous $P_1$ pressure and
     scale-balanced symmetric indefinite saddle-point solves (§2.5).
   - The variational force, field and rotational stiffness use the same local anisotropy law
     $-K_{u1}s^2-K_{u2}s^4+K_{c1}\sigma+K_{c2}\pi+K_{c3}\sigma^2$, with $s=m\cdot u$,
     $\sigma=x^2y^2+y^2z^2+z^2x^2$ and $\pi=x^2y^2z^2$ in magnetic crystal coordinates.
     Spatial coefficients use P1 interpolation and a spatial easy axis is normalized after interpolation.
     The magnetic crystal axes may differ from the elastic axes under `clamped` reference.
     Rotational terms of degree six and eight increase directional quadrature order to at least
     $6p_m+2p_u$ and $8p_m+2p_u$, respectively, with one additional degree for nodal data.
     For the central-difference curvature bound, a monomial of degree $p$ and coefficient $a$
     contributes at most $p^2|a|$ to $\|\nabla e\|+\|\nabla^2 e\|$ for $\|m\|\le1$.

The CUDA partial-assembly fine operator applies $c_M M+c_K K$ through libCEED.
Its sparse contribution $c_D D$ uses the assembled damping matrix from the
generalized-$\alpha$ right-hand side. $D$ includes the mass, Rayleigh and Kelvin–Voigt
terms, the spatial sponge and the Lysmer–Kuhlemeyer face impedance. The same
essential rows and columns are eliminated in both terms. The multigrid smoother
may use its volume approximation to the diagonal.

### 2.3 Multi-component RBM nullspace ($d_{\text{null}} \le 6 N_{\text{free\_comp}}$) and FDT quadrature noise

A bond between distinct three-dimensional elastic bodies requires a shared face.
When solids share only mesh vertices or an edge, displacement continuity permits
additional relative rotations. Quasistatic setup diagnoses this topology before
applying a six-mode rigid-body model. A face-bonded interface retains the common
displacement field.

For a quasistatic component, the admissible geometric rigid displacements form the
mass-orthonormal columns $R$. Both lanes diagonalize the symmetric restriction
$G=R^T K_{\rm rot}(m)R$, of order at most six. For $r_i=\max_a |R_{ia}|$
the absolute error scale is $128\epsilon_{64}\sum_{ij}r_i|(K_{\rm rot})_{ij}|r_j$.
The sum bounds cancellation in each entry of the restricted form, including
when differently oriented regions exert opposing torques. Negative curvature
outside this roundoff band precludes a stable free equilibrium. On a free cube
with $m=e_z$, uniaxial axis $e_x$ and cubic crystal axes aligned to the lab,
$H_{\theta\theta}=2\operatorname{diag}(K_{c1},K_{c1}-K_{u1},0)$ in Pa. With
$K_{c1}=5\times10^6$ J/m³, either sign of $K_{c1}-K_{u1}=\pm0.002$ J/m³ is
resolvable: the positive sign leaves four gauges and the negative sign is a saddle. Zero
eigenvectors must also satisfy the unpinned stiffness equations on unconstrained
rows. The surviving combinations define the load test, displacement gauge and
independent direct-solver pins. Positive-curvature rotations remain physical
unknowns. The mechanical inertia retains all admissible rigid motions in dynamics.

CUDA stores the rotational stiffness scatter once per active element. For an
element with $n$ vector degrees of freedom the full CSR map uses $n^2$ integer
indices and the symmetric lower map uses $n(n+1)/2$. The lower triangle follows
global displacement numbering even if adjacent elements have different local
orderings. The lab and constraint frames share the full index map whenever the
CSR row pointers and columns agree. Their stiffness values are accumulated in
the appropriate frame.

- **Multi-component RBM:** Connected components $\Omega_{\text{mech}} = \bigsqcup_{s=1}^{N_{\text{comp}}} \Omega_{\text{mech}}^{(s)}$
  are detected via BFS on shared vertices. Each unconstrained component $s$ yields an
  $\mathbf{M}_s$-orthonormal basis $\mathbf{R}_{M,s}$ of dimension $d_{\text{null}}^{(s)} \le 6$
  (total $d_{\text{null}} = \sum_s d_{\text{null}}^{(s)} \le 6 N_{\text{free\_comp}}$; for an easy-axis
  collinear equilibrium $\mathbf{m}_0 \parallel \hat{\mathbf{e}}_{\text{easy}}$ with
  `include_lattice_rotation = true`, $\mathbf{K}_{\text{rot,2}} \succ 0$ stiffens transverse
  rotations and reduces $d_{\text{null}}^{(s)}$ from **$6 \to 4$**). Component-wise Fredholm
  defects $\eta_{\text{rbm}}^{(s)} \le 10^{-11}$ (checking $\boldsymbol{\tau}_{\text{mag}}^{(s)}$
  and positive definiteness of $\mathbf{K}_{\text{stat}} = \mathbf{K} + \mathbf{K}_{\text{rot,2}}$
  on $\operatorname{Im}(\mathbf{R}_{M,s})^\perp$) are verified before multi-component 3-2-1
  isostatic pinning + $\mathbf{Q}$ rotation + $\mathbf{P}_{\perp M}$ post-projection (or saddle-point
  / deflated PCG when $1 \le d_{\text{null}}^{(s)} < 6$).
- **Quadrature-point FDT noise for consistent mass:** Independent nodal sampling violates FDT for
  off-diagonal entries of consistent $\mathbf{D}_{h,\text{mass}}$. Fullmag therefore draws
  independent $\boldsymbol{\xi}_q^{\text{mass}} \sim \mathcal{N}(\mathbf{0}, \mathbf{I}_3)$ at the
  exact quadrature points $(\mathbf{x}_q, w_q > 0)$ and assembles
  $(\Delta\mathbf{p}^{\text{th}})_a = \sum_q \psi_a(\mathbf{x}_q)\sqrt{2 k_B T \Delta t w_q \eta_M(\mathbf{x}_q)\rho(\mathbf{x}_q)}\,\boldsymbol{\xi}_q^{\text{mass}}$,
  reproducing $\mathbb{E}[\Delta\mathbf{p}^{\text{th}}(\Delta\mathbf{p}^{\text{th}})^{\mathsf{T}}] = 2 k_B T \mathbf{D}_{h,\text{mass}}\Delta t$
  identically alongside quadrature-point Kelvin–Voigt stress noise $\boldsymbol{\sigma}^{\text{th}}_{V,q}$.

### 2.4 `Generalized-α`, stiffness filter $\phi_{\text{stiff}}$, and Defect-Correction `RK45`

In mass-scaled incremental form ($\widetilde{\mathbf{K}}(\Delta t)\Delta\mathbf{U} = \widetilde{\mathbf{b}}^n$, units $[\mathrm{kg}]$):

$$
\widetilde{\mathbf{K}}(\Delta t) := c_M \mathbf{M} + c_D(\Delta t)\mathbf{D} + c_K(\Delta t)\mathbf{K}, \qquad
c_M = 1 - \alpha_m = \frac{2 - \rho_\infty}{1 + \rho_\infty} \in \left[\frac{1}{2}, 2\right], \qquad
\alpha_f = \frac{\rho_\infty}{1 + \rho_\infty},
$$

with $\gamma = \frac{1}{2} - \alpha_m + \alpha_f$ and $\beta = \frac{1}{4}(1 - \alpha_m + \alpha_f)^2$
($c_M \approx 0.5789 > 0$ at default $\rho_\infty = 0.90$, guaranteeing strict SPD $\widetilde{\mathbf{K}}(\Delta t) \succ 0$
even for unconstrained floating bodies!). Optional explicit `Central Difference` uses diagonal
lumped mass (positive HRZ scaling for `Tet10`) and the assembled damping matrix $D$ for both the
initial acceleration and the time step. Set $s=\Delta t/2$, $H=M_L+sD_L$ and $R=D-D_L$, where
$D_L$ is the nonnegative diagonal mass/absorber damping. After the displacement prediction, use

$$
p=H^{-1}(f^{n+1}-K u^{n+1}-D v^{n+1/2}),\qquad
a^{n+1}=p-s H^{-1}R p,\qquad v^{n+1}=v^{n+1/2}+s a^{n+1}.
$$

Each inverse is diagonal. This retains the Kelvin–Voigt and stiffness-proportional Rayleigh
terms, including their off-diagonal entries. The truncated inverse agrees with $(M_L+sD)^{-1}$
through first order in $s$, giving second-order accurate velocities. On the free space, when
$\|sH^{-1/2}RH^{-1/2}\|_2<1$, the numerical inverse is positive and bounded above by
$(M_L+sD)^{-1}$. The equivalent centered update thus has an effective mass at least $M_L$.
Both lanes limit the step to $0.95\min(2/\sqrt{b_K},2/b_R)$, using absolute row bounds for
$M_L^{-1}K$ and $M_L^{-1}R$. The stiffness bound includes the maximal rotational curvature
for unit magnetic moments, the element gradient and actual quadrature. A zero bound imposes
no restriction from that operator. This criterion applies to the discretized anisotropic tensor
and the actual element shapes. For a fixed step and frozen positive semidefinite stiffness
$K=K_{\mathrm{el}}+K_{\mathrm{rot}}$, set $P=H^{-1}-sH^{-1}RH^{-1}$ and
$M_* = P^{-1}-sD$. The discrete energy is
$E_{n+1/2}=\tfrac12 v_{n+1/2}^{T}M_*v_{n+1/2}+\tfrac12 u_n^T K u_{n+1}$.
The CFL bound gives $M_*-s^2K\succ0$. Subtracting consecutive energies yields
$E_{n+1/2}-E_{n-1/2}=-\Delta t\,\bar v_n^T D\bar v_n$, with
$\bar v_n=(v_{n+1/2}+v_{n-1/2})/2$. This identity holds for noncommuting
$K$ and $D$. A time-dependent $K_{\mathrm{rot}}(m)$ exchanges energy with the magnetic
subsystem. Adaptive RK applies the limit to each trial and restores the accepted state and
random-number counter before a retry. The fixed-step energy identity assumes constant $\Delta t$.

The thermal impulse samples the consistent damping operator of the thermalized material.
For B-bar elements CPU and GPU use the same projected divergence. For MITC6/EAS-1 the
Kelvin–Voigt noise uses $B_{\rm eff}=B_u-B_\alpha K_{\alpha u}/K_{\alpha\alpha}$ at the
quadrature points. This preserves $\mathrm{Cov}(\Delta p)=2k_BT D_{\mathrm{bath}}\Delta t$
after static condensation of the internal degree of freedom.

Within adaptive `RK45` (DP54) trials, the filtered kinematic predictor
$\widehat{\mathbf{U}}(t^n+\tau) = \mathbf{U}^n + \tau\mathbf{V}^n + \frac{1}{2}\phi_{\text{stiff}}(\Delta t / \Delta t_{\text{CFL}})\tau^2\mathbf{A}^n$
smoothly zeroes the $\tau^2\mathbf{A}^n$ term for $\Delta t \ge \Delta t_{\text{CFL}}$, preventing
super-CFL amplification and ensuring zero wasted mechanical solves on rejected RK45 trials. For
strong coupling ($\zeta_{\text{mel}} \ge 0.05$, e.g., Terfenol-D) or lossless runs, a **1-iteration
Defect-Correction `RK45`** re-integrates the 6 DP54 stages using cubic Hermite interpolation of
$(\mathbf{U}^n, \mathbf{V}^n) \to (\mathbf{U}^{n+1}, \mathbf{V}^{n+1})$ rather than degrading
magnetic accuracy to 2nd order.

### 2.5 v2.1 Mixed Taylor–Hood $P_2 / P_1^{\text{cont}}$, Barnett/EdH, and Nanson shape rotation

- **Mixed Taylor–Hood $P_2 / P_1^{\text{cont}}$ for near-incompressible elasticity ($\nu_{\text{eff}} \ge 0.499$):**
  For $\nu_{\text{eff}} \ge 0.499$, `use_taylor_hood_p2_p1 = true` decouples mechanical displacement
  order (`displacement_order = 2`, $[H^1(\Omega_{\text{mech}}, P_2)]^3$) from linear magnetic
  discretization (`fe_order = 1`) and introduces continuous nodal pressure
  $p_h \in H^1(\Omega_{\text{mech}}, P_1^{\text{cont}})$ (`use_b_bar_sri = false`).
  Each element's stiffness splits exactly into a well-conditioned reduced tensor plus isotropic bulk
  modulus, $\mathbf{C}_K = \mathbf{C}_{\text{red},K} + \lambda_{\text{split},K}\mathbf{m}_{\text{tr}}\mathbf{m}_{\text{tr}}^{\mathsf{T}}$
  with $\mathbf{m}_{\text{tr}} = (1, 1, 1, 0, 0, 0)^{\mathsf{T}}$ and $\mathbf{C}_{\text{red},K} \succ 0$
  ($\kappa(\mathbf{C}_{\text{red},K}) = \mathcal{O}(1)$).
  With weak divergence $\mathbf{B}_{a,J} := -\int_{\Omega_{\text{mech}}} q_a(\nabla\cdot\mathbf{N}_J^{(2)})\,dV$,
  pressure compliance $(\mathbf{C}_{pp})_{ab} := \int_{\Omega_{\text{mech}}} \lambda_{\text{split}}^{-1} q_a q_b\,dV$,
  and congruence scaling $\alpha_p = \mu_{\text{ref}}/h_{\text{ref}}$ (static) or
  $\alpha_{p,\text{dyn}}$ (dynamic), the symmetric indefinite saddle-point operators and exact
  oscillation-free quadrature stress/energy reconstructions are:

```{math}
:label: eq-fem-taylor-hood-saddle
\begin{aligned}
\widehat{\mathcal{K}}_{\text{stat}} &=
\begin{pmatrix}
\mathbf{A}_{uu}^{\text{red}} + \mathbf{K}_{\text{rot}} & \alpha_p \mathbf{B}^{\mathsf{T}} \\
\alpha_p \mathbf{B} & -\alpha_p^2 \mathbf{C}_{pp}
\end{pmatrix}, \qquad
\widehat{\mathcal{K}}_{\text{dyn}}(\Delta t) =
\begin{pmatrix}
c_M\mathbf{M} + c_D\mathbf{D} + c_K\!\left(\mathbf{A}_{uu}^{\text{red}} + \mathbf{K}_{\text{rot}}\right) & c_K\alpha_{p,\text{dyn}}\mathbf{B}^{\mathsf{T}} \\
c_K\alpha_{p,\text{dyn}}\mathbf{B} & -c_K\alpha_{p,\text{dyn}}^2 \mathbf{C}_{pp}
\end{pmatrix}, \\
\boldsymbol{\sigma}_V^{\text{el}}(q) &= \mathbf{C}_{\text{red},K}\boldsymbol{\varepsilon}_V(q) - p_h(q)\mathbf{m}_{\text{tr}}, \qquad
e_{\text{el}}(q) = \frac{1}{2}\boldsymbol{\varepsilon}_V(q)^{\mathsf{T}}\mathbf{C}_{\text{red},K}\boldsymbol{\varepsilon}_V(q) + \frac{p_h(q)^2}{2\lambda_{\text{split},K}}.
\end{aligned}
```

  Inhomogeneous Dirichlet displacement lifts $\mathbf{U}_D$ enter both blocks
  ($\mathbf{F}_u \leftarrow \mathbf{F}_u - (\mathbf{A}_{uu}^{\text{red}} + \mathbf{K}_{\text{rot}})\mathbf{U}_D$
  and $\mathbf{F}_p \leftarrow -\alpha_p\mathbf{B}\mathbf{U}_D$), while free-body RBM pinning acts
  exclusively on displacement DOFs (never on pressure DOFs). In `Generalized-α` with $\rho_\infty = 1$,
  the midpoint constraint $\mathbf{B}\mathbf{U}^{n+1} - \mathbf{C}_{pp}\mathbf{P}^{n+1} = \mathbf{0}$
  preserves total mechanical+magnetic energy to machine precision without numerical dissipation.
  Taylor–Hood requires a symmetric indefinite direct solver (`oneMKL PARDISO mtype = -2`,
  `MUMPS SYM = 2`, or `cuDSS CUDSS_MTYPE_SYMMETRIC` with `CUDSS_PIVOT_EPSILON_ALG_SCALED` + 2-step IR;
  SPD Frozen-Factor PCG is strictly disabled). Explicit `Central Difference`, `HypreBoomerAMG`, and
  coupled FEM spectral solves fail closed (`taylor_hood_incompatible_with_explicit_central_difference`,
  `taylor_hood_requires_symmetric_indefinite_direct_solver`, `fem_coupled_spectral_taylor_hood_unsupported`).
- **Barnett / Einstein–de Haas on FEM (`include_barnett_gyromagnetic = true`):**
  Quadrature-point lattice angular velocity $\boldsymbol{\Omega}_q = \frac{1}{2}\nabla\times\mathbf{v}_h(q)$
  projects onto parent FM vertices to evaluate the direct RK torque $\boldsymbol{\tau}_{\text{Barnett}}$
  (`0700` §2.5, vanishing identically at $\alpha = 0$ and in quasistatics). In elastodynamics, the
  symmetric PSD rotational Gilbert damping operator
  $\mathbf{D}_{\text{Barnett}} = \int_{\Omega_{\text{FM}}} \frac{\alpha\mu_0 M_s}{\gamma_0}\mathbf{B}_\theta^{\mathsf{T}}\mathbf{B}_\theta\,dV$
  is assembled into $\mathbf{D}$ alongside the reciprocal Einstein–de Haas spin-torque RHS, ensuring
  unconditional stability in `Generalized-α` and exact angular momentum balance.
- **Nanson shape rotation on FEM (`include_shape_rotation = true`):**
  Quadrature-point surface tilt $\mathbf{s}_q = -\mathbf{P}_\perp(\mathbf{G}_q^{\mathsf{T}}\hat{\mathbf{n}}_0)$
  (`0700` §2.6) contributes directly to $\boldsymbol{\Sigma}^{\text{mag}}$ (variational force,
  adjoint field $\mathbf{H}_{\text{mel}}^{\text{shape}}$, energy, and stress projections) and adds
  $\mathbf{B}_s^{\mathsf{T}}\mathbf{K}_{ss}^{\text{shape}}(\mathbf{m}_q)\mathbf{B}_s$ into the
  existing `k_rot_mat_` / `DeviceKrotTable` CSR sparsity pattern with zero extra allocations.

---

(fem-mel-symbols-and-si-units)=
## 3. Symbols and SI units

| Token | Meaning | SI unit |
|---|---|---|
| $\mathbf{u}_h, \mathbf{w}_h$ | finite-element displacement and test fields in $\mathcal{U}_h$ | $\mathrm{m}$ |
| $\mathbf{M}, \mathbf{D}, \mathbf{K}$ | consistent mass, damping, and elastic stiffness matrices | $\mathrm{kg}, \mathrm{N\,s\,m^{-1}}, \mathrm{N\,m^{-1}}$ |
| $\widetilde{\mathbf{K}}(\Delta t)$ | mass-scaled Generalized-$\alpha$ dynamic matrix | $\mathrm{kg}$ |
| $\rho_\infty$ | Generalized-$\alpha$ high-frequency spectral radius | $1$ |
| $c_M$ | Chung–Hulbert mass coefficient $1 - \alpha_m = (2-\rho_\infty)/(1+\rho_\infty)$ | $1$ |
| $\phi_{\text{stiff}}$ | super-CFL kinematic predictor stiffness filter | $1$ |
| $\boldsymbol{\Sigma}^{\text{mag}}$ | combined asymmetric magnetic stress $\boldsymbol{\sigma}^{\text{mel}} + \boldsymbol{\sigma}^{\text{rot}}$ | $\mathrm{Pa}$ |
| $\bar{\mathbf{B}}$ | anti-locking projected strain-displacement matrix | $\mathrm{m^{-1}}$ |
| $\mathbf{Z}_{\text{LK}}$ | Lysmer–Kuhlemeyer boundary impedance tensor | $\mathrm{kg\,m^{-2}\,s^{-1}}$ |
| $d_{\text{null}}$ | total multi-component rigid-body nullspace dimension | $1$ |
| $\zeta_{\text{mel}}$ | dimensionless magnetoelastic coupling strength parameter | $1$ |
| $\tau_{\text{rel}}, \tau_{\text{abs}}$ | explicit Euclidean residual acceptance tolerances | $1, \mathrm{kg\,m}$ |
| $p_h$ | continuous $P_1$ Taylor–Hood mixed pressure field | $\mathrm{Pa}$ |
| $\lambda_{\text{split},K}$ | element volumetric bulk split modulus extracted into $p_h$ | $\mathrm{Pa}$ |
| $\alpha_p, \alpha_{p,\text{dyn}}$ | static and dynamic saddle-point congruence pressure scales | $\mathrm{Pa\,m^{-1}}, \mathrm{Pa\,m^{-1}}$ |
| $\mathbf{B}, \mathbf{C}_{pp}$ | weak divergence coupling and pressure compliance matrices | $\mathrm{m^2}, \mathrm{m^3\,Pa^{-1}}$ |
| $\widehat{\mathcal{K}}_{\text{stat}}, \widehat{\mathcal{K}}_{\text{dyn}}$ | scale-balanced symmetric indefinite Taylor–Hood saddle operators | $\mathrm{N\,m^{-1}}, \mathrm{kg}$ |

---

(fem-mel-assumptions-and-validity)=
## 4. Assumptions and validity

1. **Conformal shared mesh in `strict` mode:** $\Omega_{\text{FM}}$ and $\Omega_{\text{NM}}$
   share conformal interface vertices on $\Gamma_{\text{FM/NM}}$; non-conformal
   `mechanical_mesh_asset` transfers require conservative `mfem::MortarAssembler` projections in
   `extended` mode.
2. **Normington–Ruggeri tangent-plane note:** Linearly decoupled tangent-plane LLG with
   **implicit Euler (BDF1)** mechanics inherits the discrete energy inequality of Normington &
   Ruggeri (2025); second-order `Generalized-α` / trapezoidal Newmark schemes are distinct
   discretizations verified independently by 2nd-order temporal convergence and energy gates.
3. **Mode 1 Voigt input conversion:** Existing FEM CPU/GPU prescribed-strain paths receive
   engineering Voigt inputs `[e11, e22, e33, 2e23, 2e13, 2e12]` and multiply the last three entries
   by `0.5` before applying the tensor-strain `2 B2` formula.

---

(fem-mel-python-api)=
## 5. Python API

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `study.stages.add_run.mechanics` | `str` | `"none"` | $1$ | `none, prescribed_strain, quasistatic, or elastodynamics` | mechanical execution mode for the FEM run stage | FEM CPU (implemented), FEM GPU (implemented) | `studies[].run.mechanics` |
| `study.stages.add_run.mechanical_scheme` | `str` | `"auto"` | $1$ | `auto, generalized_alpha, or central_difference` | FEM elastodynamics time-integration scheme | FEM CPU (implemented), FEM GPU (implemented) | `FemPlanIR.mechanical_plan.time_scheme` |
| `study.stages.add_run.mechanical_solver` | `str` | `"auto"` | $1$ | `auto, direct, or iterative` | requested mechanical linear solver policy (`direct` = cuDSS/PARDISO, `iterative` = libCEED+Hypre BoomerAMG) | FEM CPU (implemented), FEM GPU (implemented) | `FemPlanIR.mechanical_plan.requested_linear_solver` |
| `study.stages.add_relax.elastic_rtol` | `float` | `1e-10` | $1$ | `finite elastic_rtol > 0` | relative residual tolerance for quasistatic mechanical equilibrium | FEM CPU (implemented), FEM GPU (implemented) | `studies[].relax.elastic_rtol` |

```python
# %% FEM multilayer prism mesh with Generalized-alpha and auto direct/AMG policy
import fullmag as fm

study = fm.study("fem_submesh_elastodynamics_contract")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")

sub = study.solid(fm.Box(2.0e-6, 0.5e-6, 0.5e-6).translate((0.0, 0.0, -0.25e-6)), name="GGG", object_id="ggg-fem")
film = study.geometry(fm.Box(2.0e-6, 0.5e-6, 50.0e-9).translate((0.0, 0.0, 25.0e-9)), name="YIG", object_id="yig-fem")
film.Ms = 140.0e3
film.Aex = 3.7e-12
film.alpha = 2.0e-4
film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
film.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
sub.elasticity = fm.Elasticity(symmetry="cubic", C11=285.7e9, C12=114.9e9, C44=90.2e9, rho=7080.0)
film.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=True)
sub.mechanical_bc.clamped(faces=("z-",))

study.exchange()
study.demag(realization="poisson_robin")
study.stages.add_relax(
    stage_id="relax_fem",
    mechanics="quasistatic",
    elastic_rtol=1.0e-10,
    mechanical_solver="auto",
)
study.stages.add_run(
    stage_id="run_fem",
    until=2.0e-9,
    mechanics="elastodynamics",
    mechanical_scheme="generalized_alpha",
    mechanical_solver="auto",
)
```

---

(fem-mel-problem-ir)=
## 6. ProblemIR

Lowers shared `ProblemIR` magnetoelastic modules into `FemPlanIR.mechanical_plan`
(`FemMechanicalPlanIR`, `docs/specs/problem-ir-magnetoelastic-v1.md`), recording `mech_object_ids`,
`exclude_air_elements: true`, `use_mitc6_ans_eas`, `use_b_bar_sri`, `use_taylor_hood_p2_p1`,
`displacement_order` (decoupled from magnetic `fe_order`), v2.1 coupling flags
(`include_barnett_gyromagnetic`, `include_shape_rotation`, `shape_normal`), split quadrature orders,
`time_scheme`, `requested_linear_solver`, `resolved_linear_solver`, `acoustic_drives`,
`absorbing_boundaries`, multi-component RBM pinning metadata, and 3-weight `ParMETIS` partitioning
flags (`ncon = 3`).

---

(fem-mel-round-trip-and-failure-semantics)=
## 7. Round-trip and failure semantics

During overdamped LLG relaxation, `SaveField` samples a field at its requested
physical times in seconds. A stage field autosave with `every_steps=k` samples
at accepted steps divisible by $k$ (including step zero of a fresh run) and at termination. For
example, an autosave interval of two steps ending at step five records
$0,2,4,5$. Both streams use the same compact mechanical node map for displacement.

For magnetoelastic time evolution the period is measured on the accepted
physical clock. This includes prescribed deformation and quasistatic mechanics.
The absolute tolerance for output cannot exceed one billionth of the period
and is further limited to 64 times the FP64 machine epsilon times the clock
scale, as in {eq}`eq-fdm-coupled-clock`. A partial final step records the
terminal field without advancing an unreached periodic deadline. The regular
field series and periodic stage autosave can therefore have different lengths.
When a frame mixes native Zarr arrays with JSON snapshots, publish the sample
index and Zarr shapes before making the frame visible.

- **Requested intent and resolved execution:** Explicit `mechanical_solver = "direct"` fails closed
  when `cuDSS` VRAM preflight exceeds $B = \min(M_{\text{free}} - \max(512\,\text{MiB}, M_{\text{total}}/20), B_{\text{cap}})$,
  whereas `mechanical_solver = "auto"` resolves either `cudss_direct` or `ceed_hypre_pcg_amg` and
  records `requested_linear_solver`, `resolved_linear_solver`, and exact operator bits in
  `ExecutionReceipt` provenance.
- **Validation errors:** Rejects non-positive `elastic_rtol`, `rho_inf` outside `[0, 1]`, and
  `Tet4` with $0.48 \le \nu_{\text{eff}} < 0.499$ (for $\nu_{\text{eff}} \ge 0.499$, `Tet4`/`Tet10`
  automatically elevates to mixed Taylor–Hood `P2/P1`).
- **Unsupported combinations:** Requesting FDM-only `mechanical_scheme` values (`verlet`, `imex_z`,
  `implicit_hht`) on FEM, requesting single-precision `FEM GPU` bidirectional mechanics, requesting
  `ABM3` / `TangentPlaneImex` on `FEM`, or combining mixed Taylor–Hood `P2/P1` ($\nu_{\text{eff}} \ge 0.499$)
  with explicit `CentralDifference` (`taylor_hood_incompatible_with_explicit_central_difference`),
  `HypreBoomerAMG` (`taylor_hood_requires_symmetric_indefinite_direct_solver`), or coupled FEM
  spectral mode (`fem_coupled_spectral_taylor_hood_unsupported`) returns explicit capability errors
  without silent CPU fallback.

---

(fem-mel-discrete-realization)=
## 8. Discrete realization (`cuDSS`, `Hypre 3.1.0`, `oneMKL PARDISO`, 3-weight `ParMETIS`)

- **GPU Direct (`GpuElasticCudssSolver`):** Uses `cuDSS 0.8.0.10` (`CUDSS_MTYPE_SPD`,
  `CUDSS_MVIEW_LOWER` for primal elasticity; `CUDSS_MTYPE_SYMMETRIC` with
  `CUDSS_PIVOT_EPSILON_ALG_SCALED` and 2-step iterative refinement for symmetric indefinite
  Taylor–Hood `P2/P1`, where SPD Frozen-Factor PCG is disabled), `CudssDeviceGraph` H2D$\to$D2D
  capture rewrite, and **Frozen-Factor PCG** (primal SPD mode only,
  $\kappa \le \max(\tau^2, \tau^{-2})$, performance target 5–6 iters in $[0.80, 1.25]$ and 11–14
  iters in $[0.50, 2.00]$). Because Chebyshev bounds control energy error rather than Euclidean
  residual, the **sole acceptance criterion** is explicit Euclidean residual verification
  $\|\widetilde{\mathbf{b}}^n - \widetilde{\mathbf{K}}(\Delta t)\Delta\mathbf{U}_k\|_2 \le \tau_{\text{rel}}\|\widetilde{\mathbf{b}}^n\|_2 + \tau_{\text{abs}}$
  (default $\tau_{\text{rel}} = 10^{-11}$, $\tau_{\text{abs}} = 10^{-22}\,\mathrm{kg\,m}$), triggering
  immediate `CUDSS_PHASE_REFACTORIZATION` and graph rebuild if the budget is exhausted.
- **GPU Large-Scale (`libCEED` + dual-path `Hypre 3.1.0` GPU `BoomerAMG`):**
  - *Path I (elastodynamics):* 100% GPU-native `HYPRE_MEMORY_DEVICE` setup and solve using
    `SetNumFunctions(3)` + PMIS (`8`) + Extended+i (`6`) regularized by $c_M \mathbf{M} \succ 0$.
  - *Path II (large-scale quasistatics):* `SetNodal(1)` (Frobenius block norm) + `GM-2`
    (`SetInterpVecVariant(2)`) + 6 RBM vectors via `--enable-unified-memory` (`cudaMemPrefetchAsync`)
    or isolated RAII `hypre_ParAMGData` migration (`hypre_amg_internal_migrate.cpp`).
  Both paths enforce GPU coarse-grid $\ell_1$-Jacobi `type 18` (`max_coarse_size = 96`, 4 sweeps)
  with device-resident preconditioner application. Convergence checks may transfer scalar norms to the host.
- **CPU HPC (`oneMKL PARDISO`, 3-weight `ParMETIS`, `MUMPS` BLR, distributed `HypreBoomerAMG`):**
  `oneMKL PARDISO` uses `upper_triangle_csr_with_diagonal` for symmetric/Hermitian types
  (`mtype = 2`: `iparm[7]=0, iparm[23]=1, iparm[24]=2` In-Core; `mtype in {-2, 6, -4}` or OOC:
  `iparm[23]=0, iparm[24]=0`) and `full_csr_with_diagonal` with `iparm[23]=10` for `mtype = 13`
  In-Core. Distributed multi-domain partitioning (`partition_multidomain_mesh_parmetis_ncon3`)
  builds a **3-weight `ParMETIS`** decomposition (`ncon = 3` balancing $\Omega_{\text{FM}}$,
  $\Omega_{\text{mech}}$, and $D$, with `adjwgt = 50` on $\Gamma_{\text{FM/NM}}$) and extracts
  `mfem::ParSubMesh::CreateFromDomain` with distributed `FaceKey` reconstruction so every rank
  owns $1/P \pm 5\%$ of FM and mechanical elements, paired directly with distributed
  `MpiMumpsElasticSolver` (`HypreParMatrix` / `dmumps_c` BLR + exact Sylvester inertia) and
  `MpiHypreElasticAmgSolver` (`SetElasticityOptions` on `ParFiniteElementSpace` with scale-invariant
  6-RBM normalization). In current E2E time-domain / relaxation runs driven by the single-mesh
  `FemMeshRuntimeState` context under `mpirun -np > 1`, `mechanical_solver = "direct"` / `"auto"`
  uses replicated element assembly coupled to distributed `MpiMumpsElasticSolver` BLR over
  `MPI_COMM_WORLD` (`resolved_linear_solver = "mumps_blr"`), whereas explicitly requesting
  `HypreBoomerAMG` under multi-rank E2E fails closed (`fem_mpi_hypre_e2e_requires_distributed_parmesh`)
  until full distributed `ParMesh` E2E magnetic/mechanical state migration lands.

---

(fem-mel-implementation-mapping)=
## 9. Implementation mapping

Executable `FEM CPU` bidirectional mechanics and HPC scaling reside in
`backends/fem/core/fem_mechanical_mesh.{hpp,cpp}` (including 3-constraint `ParMETIS` `ncon = 3` and
`mfem::ParSubMesh::CreateFromDomain`), `backends/fem/core/fem_elastic_material_bond.{hpp,cpp}`,
`backends/fem/core/fem_mechanical_solver_policy.{hpp,cpp}`, and
`backends/fem/cpu/mfem/mechanics/{elastic_operators,absorbers_drives_fdt,quasistatic_mechanics,generalized_alpha_stepper,mkl_pardiso_solver,mumps_elastic_solver,hypre_elastic_amg_solver,mechanics_runtime}.{hpp,cpp}`.
Executable `FEM GPU` bidirectional mechanics resides in `backends/fem/gpu/cuda/mechanics/{mechanical_state,cudss_elastic_solver,hypre_elastic_device_solver}.{hpp,cpp}`,
`backends/fem/gpu/cuda/mechanics/ceed_elastic_operator.{hpp,cu}`, and `backends/fem/gpu/cuda/mechanics/mechanics_kernels.cu`,
wired through `backends/fem/src/api.cpp`, GPU RK integrators (`rk_magnetoelastic_field.cu`, `rk_attempt_loop.cu`),
GPU direct minimizers (`pgbb.cpp`, `nonlinear_cg.cpp`, `direct_energy_increment.cpp`), and
`crates/fullmag-runner/src/{native_fem.rs,dispatch.rs,fem/relax/*}`.
Existing Mode 1 prescribed-strain code remains in `backends/fem/cpu/mfem/interactions/magnetoelastic_prescribed_strain.cpp`
and `backends/fem/gpu/cuda/interactions/magnetoelastic/magnetoelastic_kernels.cu`.
Shared specification contracts (`docs/specs/*.md`) remain cross-referenced via `DOC-ANCHOR` entries.

---

(fem-mel-validation)=
## 10. Validation

- **Short-step sampling check.** Use a fixed Heun step of $10^{-22}$ s
  and a sampling period twice as long. At $2.5$ steps the accepted count
  is three. The regular field series contains the initial, second and final
  samples. The periodic table and stage field arrays end at step two.
  Read the field array shape and timestamps as well as the payload.
- **Prism6 rank & quadrature check:** Single affine `Prism6` with `MITC6/ANS + EAS-1` has exact
  stiffness rank `12` (nullity `6`) and torsion energy `1/36`; `6 × 2 = 12`-point quadrature
  integrates $L_1^3$ to `0.05` within $10^{-15}$ (eliminating the $11/216$ error).
- **Multi-component RBM & Frozen-Factor PCG:** Two disjoint floating bodies verify 12 RBM modes
  (and 6 when one body is clamped); Frozen-Factor PCG enforces explicit Euclidean residual
  $\|b - Ax\|_2 \le \tau_{\text{rel}}\|b\|_2 + \tau_{\text{abs}}$ even on skewed scales.
- **Temporal convergence & `G1`–`G11`:** Damped Central Difference and `Generalized-α` verify
  2nd-order convergence (error ratio $\approx 4.0$ under halving $\Delta t$), plus full `G1`–`G8`,
  MPI rank invariance at $N=1,2,4$, and v2.1 qualification gates `G9` (Barnett/EdH), `G10` (Nanson
  shape rotation), and `G11` (3D `Tet10/P1` Taylor–Hood quadratic patch test, cantilever bending
  locking immunity across $\nu \in \{0.499, 0.4999, 0.49999\}$, and lossless `Generalized-α`
  elastomer dynamics) in `examples/validation/magnetoelastic_g{9,10,11}_*.py`.
- G8 compares the signed clamped MUMPS displacement (m) in global parent-vertex order
  with $x,y,z$ components per P1 vertex. Each component has exactly one true-DOF owner.
  Both $\|u_N-u_1\|_2/\|u_1\|_2$ and the maximum componentwise discrepancy scaled by
  $\|u_1\|_\infty$ must be below $10^{-9}$. The FDM column-halo probe supplies native
  serial-reference errors for displacement, velocity and elastic, kinetic and magnetoelastic
  energies below $10^{-12}$. The dedicated measurement archive binds these six runs and the
  four-rank ParMETIS partition telemetry to their native rank counts and payload hashes.
  Historical scalar norms and three sampled FEM vertices alone cannot qualify this field gate.
  The executable check lives in `examples/validation/magnetoelastic_g8_four_lane_parity.py`.

---

(fem-mel-limitations)=
## 11. Limitations

- Mixed Taylor–Hood $P_2 / P_1^{\text{cont}}$ ($\nu_{\text{eff}} \ge 0.499$) requires a symmetric
  indefinite direct solver (`oneMKL PARDISO mtype=-2`, `MUMPS SYM=2`, or `cuDSS CUDSS_MTYPE_SYMMETRIC`)
  and implicit `Generalized-α` or quasistatic execution; explicit `CentralDifference`, AMG-only
  solves, and coupled FEM spectral analysis fail closed on Taylor–Hood.
- Non-conformal `mechanical_mesh_asset` mortar transfers are restricted to `extended` mode; touching
  non-conforming mechanical solid interfaces fail closed during `SubMesh` validation.
- `TangentPlaneImex` and single-precision / live-preview `FEM` bidirectional mechanics remain
  strictly fail-closed.

---

(fem-mel-scientific-bibliography)=
## 12. Scientific bibliography

1. J. Chung and G. M. Hulbert, *A Time Integration Algorithm for Structural Dynamics With Improved Numerical Dissipation: The Generalized-$\alpha$ Method*, J. Appl. Mech. **60**, 371–375 (1993), DOI: `10.1115/1.2900803`.
2. T. J. R. Hughes, *Generalization of selective integration procedures to anisotropic and nonlinear media*, Int. J. Numer. Methods Eng. **15**, 1413–1418 (1980).
3. K.-J. Bathe and E. N. Dvorkin, *A formulation of general shell elements—the use of mixed interpolation of tensorial components*, Int. J. Numer. Methods Eng. **22**, 697–722 (1986).
4. R. Anderson et al., *MFEM: A modular finite element methods library*, Comput. Math. Appl. **81**, 42–74 (2021).
5. H. Normington and M. Ruggeri, *A decoupled, convergent and fully linear algorithm for the Landau–Lifshitz–Gilbert equation with magnetoelastic effects* (tangent-plane LLG with **implicit Euler BDF1** for mechanics), Comput. Math. Appl. **187**, 1–29 (2025), `arXiv:2309.00605`.
6. A. H. Baker, T. V. Kolev, and U. M. Yang, *Improving algebraic multigrid interpolation operators for linear elasticity problems*, Numer. Linear Algebra Appl. **17**, 495–517 (2010).
7. C. Taylor and P. Hood, *A numerical solution of the Navier–Stokes equations using the finite element technique*, Comput. Fluids **1**, 73–100 (1973).
8. D. Boffi, F. Brezzi, and M. Fortin, *Mixed Finite Element Methods and Applications*, Springer Series in Computational Mathematics **44** (2013).

---

(fem-mel-source-code-index)=
## 13. Source-code index

| Path | Symbol | Responsibility | Evidence status |
|---|---|---|---|
| `crates/fullmag-runner/src/dispatch.rs` | `record_native_fem_initial_field_snapshots` | Consume only the initial field deadline at stage start. | `implemented` |
| `crates/fullmag-runner/src/fem/relax/llg_overdamped.rs` | `execute_llg_overdamped_with_vortex` | Sample magnetoelastic LLG fields at accepted times. | `implemented` |
| `crates/fullmag-runner/src/artifact_pipeline.rs` | `flush_if_due` | Publish native array metadata before the frame index. | `implemented` |
| `backends/fem/cpu/mfem/interactions/magnetoelastic_prescribed_strain.cpp` | `compute_magnetoelastic_field` | Mode 1 FEM CPU prescribed-strain evaluator with Voigt engineering-shear conversion. | `implemented` |
| `backends/fem/gpu/cuda/interactions/magnetoelastic/magnetoelastic_kernels.cu` | `fullmag_cuda_magnetoelastic_field_energy_blocks` | Mode 1 FEM GPU prescribed-strain CUDA kernel launcher. | `implemented` |
| `backends/fem/core/fem_mesh.cpp` | `validate_supported_physics_topology` | Distinguishes elastic material markers from magnetic body ownership when the magnetic subdomain is empty. | `implemented` |
| `crates/fullmag-runner/src/fem/relax/snapshots.rs` | `field_sample_targets` | Selects each relaxation field for the time-based output, the accepted-step autosave, or both. | `implemented` |
| `backends/fem/core/fem_mechanical_mesh.cpp` | `build_from_parent` | Vacuum-free `mfem::SubMesh` extraction (zero `Pyramid5`), `FaceKey` boundary reconstruction, non-conforming touching-interface rejection, and multi-component RBM / 3-2-1 isostatic pin builder. | `implemented` |
| `backends/fem/core/fem_elastic_material_bond.cpp` | `compute_bond_m_sigma` | Lab-frame Bond $M_\sigma(\mathbf{R})$ congruence rotation, traceless v2 magnetoelastic stress/energy, and Melcher $\mathcal{O}(\omega^2)$ rotational stress & stiffness $\mathbf{K}_{\text{rot}}(\mathbf{m})$. | `implemented` |
| `backends/fem/core/fem_elastic_material_bond.cpp` | `compute_volumetric_deviatoric_split` | Exact v2.1 volumetric–deviatoric stiffness split $\mathbf{C}_K = \mathbf{C}_{\text{red},K} + \lambda_{\text{split},K}\mathbf{m}_{\text{tr}}\mathbf{m}_{\text{tr}}^{\mathsf{T}}$ for Taylor–Hood `P2/P1` mixed $u$–$p$. | `implemented` |
| `backends/fem/core/fem_mechanical_solver_policy.cpp` | `resolve_fem_mechanical_cpu_solver_policy` | FEM CPU linear solver selection policy (`oneMKL PARDISO` In-Core/OOC, distributed `MUMPS` BLR, `HyprePCG + HypreBoomerAMG`, explicit lumped mass, dense direct fallback) with fail-closed `TangentPlaneImex` & GPU-on-CPU guards. | `implemented` |
| `backends/fem/cpu/mfem/mechanics/elastic_operators.cpp` | `compute_prism6_mitc6_eas1_element_stiffness` | `MITC6/ANS + EAS-1` anti-locking `Prism6` stiffness (rank 12, torsion 1/36), `Tet10`/`Hex8` $\bar{\mathbf{B}}$ ($P_2/P_0$), split `12`-pt magnetoelastic RHS quadrature, and exact discrete variational adjoint $\mathbf{H}_{\text{mel}}$. | `implemented` |
| `backends/fem/cpu/mfem/mechanics/elastic_operators.cpp` | `FemElasticOperators::coupling_quadrature_order` | Shared CPU/CUDA tetrahedral rule for projected nodal magnetoelastic stress and energy density. | `implemented` |
| `backends/fem/cpu/mfem/mechanics/absorbers_drives_fdt.cpp` | `resolve_ade_cfs_pml` | Per-material Cartesian stretch and local inertia-memory quadrature for both FEM lanes. | `implemented` |
| `backends/fem/cpu/mfem/mechanics/absorbers_drives_fdt.cpp` | `sample_thermal_force` | Displacement-form `ADE-CFS-PML`, `SpongeAbl`, `LysmerKuhlemeyer`, IDT/Thomsen/Harmonic/Tabulated acoustic drives, and quadrature-sampled FDT Langevin noise matching $2k_B T \mathbf{D}_h \Delta t$. | `implemented` |
| `backends/fem/cpu/mfem/mechanics/quasistatic_mechanics.cpp` | `solve_equilibrium` | Baseline CPU `HyprePCG + HypreBoomerAMG` (`SetElasticityOptions`) quasistatic elasticity solver with Fredholm check, RBM orthogonal projection, and primal-dual energy increment $\Delta\mathcal{E}_{\text{mech}}^*$ for `PGBB`/`NCG`. | `implemented` |
| `backends/fem/cpu/mfem/mechanics/generalized_alpha_stepper.cpp` | `advance_step` | Explicit `Central Difference` with full damping, a diagonal-centered correction and operator-based time-step bounds and mass-scaled Chung–Hulbert `Generalized-α` with stiffness filter $\phi_{\text{stiff}}$ and cubic Hermite Defect Correction. | `implemented` |
| `backends/fem/cpu/mfem/mechanics/mechanics_runtime.cpp` | `configure_cpu_mechanics_from_abi` | `FEM CPU` mechanics runtime lifecycle controller wired into `Context`, `api.cpp`, effective field, RK explicit stepping, and nodal observable export. | `implemented` |
| `backends/fem/cpu/mfem/mechanics/mkl_pardiso_solver.cpp` | `solve_dynamic_frozen_pcg` | Intel `oneMKL PARDISO` (`pardiso_64`, GNU `libgomp` only) direct solver with upper/full CSR, NVMe OOC `iparm[59] in {1,2}`, Inspector-Executor `mkl_sparse_d_mv`, and Frozen-Factor PCG with explicit Euclidean residual acceptance. | `implemented` |
| `backends/fem/core/fem_mechanical_mesh.cpp` | `partition_multidomain_mesh_parmetis_ncon3` | 3-constraint `ParMETIS` (`ncon = 3`, `adjwgt = 50` on $\Gamma_{\text{FM/NM}}$, `ubvec = {1.03, 1.03, 1.05}`) multi-domain mesh partitioning and `mfem::ParSubMesh::CreateFromDomain` extraction with distributed `FaceKey` reconstruction. | `implemented` |
| `backends/fem/cpu/mfem/mechanics/mumps_elastic_solver.cpp` | `factorize_hypre_par_matrix` | Distributed MPI `MUMPS` (`dmumps_c`) direct solver with `ParMETIS` ordering (`ICNTL(28)=2, ICNTL(29)=2`), BLR compression (`ICNTL(35)=1, CNTL(7)=1e-9`), and exact lossless Sylvester inertia (`ICNTL(13)=1, ICNTL(24)=1, ICNTL(35)=0`). | `implemented` |
| `backends/fem/cpu/mfem/mechanics/hypre_elastic_amg_solver.cpp` | `solve_free_body_quasistatic` | Distributed MPI `HyprePCG + HypreBoomerAMG` (`SetElasticityOptions` on `ParFiniteElementSpace`) elastic solver for elastodynamics and free-body distributed quasistatics. | `implemented` |
| `backends/fem/gpu/cuda/mechanics/mechanical_state.cpp` | `configure_gpu_mechanics_from_abi` | `FEM GPU` device-resident mechanics state, transactional GPU D2D snapshot/rollback, stiffness filter $\phi_{\text{stiff}}$, primal-dual $\Delta\mathcal{E}_{\text{mech}}^*$, and submesh export. | `implemented` |
| `backends/fem/gpu/cuda/mechanics/cudss_elastic_solver.cpp` | `run_frozen_pcg_device` | GPU `cuDSS` SPD Cholesky solver (`GpuElasticCudssSolver`) with VRAM preflight, `CudssElasticDeviceGraph` capture, and sync-free `CUBLAS_POINTER_MODE_DEVICE` Frozen-Factor PCG with explicit Euclidean residual check. | `implemented` |
| `backends/fem/gpu/cuda/mechanics/ceed_elastic_operator.cu` | `build_coarse_sparse_matrix` | `libCEED` partial-assembly elastic operator (`CeedElasticOperator`) with `Hex27` `LORDiscretization` and `Tet10`/`Prism15` $P_2 \to P_1$ $p$-MG coarse operator. | `implemented` |
| `backends/fem/gpu/cuda/mechanics/hypre_elastic_device_solver.cpp` | `setup_amg_path2_host_gm2_and_migrate` | Dual-path `Hypre 3.1.0` GPU `BoomerAMG` (`HypreElasticDeviceSolver`: Path I GPU-native elastodynamics PMIS `NumFunctions=3`; Path II `GM-2` $6 N_{\text{free\_comp}}$-RBM migration) with mandatory `coarse_relax_type = 18` and zero hot-loop host transfers. | `implemented` |
| `backends/fem/gpu/cuda/mechanics/mechanics_kernels.cu` | `launch_device_csr_triple_f_mel_kernel` | `DeviceCsrTriple` quadrature-point force, adjoint and projected energy kernels, GPU `ADE-CFS-PML`, drives, Philox `cuRAND` FDT noise, `Central Difference`, `Generalized-α`, and nodal field reconstruction. | `implemented` |
| `docs/specs/problem-ir-magnetoelastic-v1.md` | `DOC-ANCHOR:mel-ir-fem-submesh-solver-plan` | Planned v2 MPI HPC (`oneMKL PARDISO`, 3-weight `ParMETIS`) contract. | `planned_contract` |
| `docs/specs/mechanical-bc-policy-v0.md` | `DOC-ANCHOR:mel-bc-free-surface-and-interface` | Planned v2 MPI natural free-surface and $\Gamma_{\text{FM/NM}}$ variational BC contract. | `planned_contract` |
| `docs/specs/output-naming-policy-magnetoelastic-v1.md` | `DOC-ANCHOR:mel-output-canonical-fields-and-scalars` | Planned v2 MPI mechanical observable export contract. | `planned_contract` |
| `examples/validation/magnetoelastic_g9_barnett_edh.py` | `run_g9` | Gate `G9` Barnett/EdH time-domain and frequency-domain validation across FDM and FEM CPU/GPU lanes. | `implemented` |
| `examples/validation/magnetoelastic_g10_shape_rotation.py` | `run_g10` | Gate `G10` Nanson shape-rotation FD, HBAR null, Goldstone mode, and chiral SAW validation. | `implemented` |
| `examples/validation/magnetoelastic_g11_taylor_hood.py` | `run_g11` | Gate `G11` 3D `Tet10/P1` Taylor–Hood quadratic patch test, cantilever locking sweep, and lossless elastomer dynamics validation. | `implemented` |
