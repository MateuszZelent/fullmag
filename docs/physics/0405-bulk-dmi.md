# Bulk Dzyaloshinskii–Moriya interaction

- Status: canonical physics note
- Owners: Fullmag core
- Last updated: 2026-12-23
- Related notes: `docs/physics/0404-interfacial-dmi.md`, `docs/physics/0460-fdm-bulk-dmi.md`, `docs/physics/0470-fem-bulk-dmi-mfem-gpu.md`, `docs/physics/units.md`
- Publication owners: `public_docs/site/physics/interactions/dmi/bulk.md` and `public_docs/site/python-api/interactions/bulk-dmi.md`

(physics-0405-problem-statement)=
## 1. Problem statement

This note is the canonical scientific owner for isotropic bulk
Dzyaloshinskii–Moriya interaction (bulk or Bloch DMI) in Fullmag. It owns the
energy convention, effective field, natural exchange-plus-DMI boundary term,
SI unit, Python and `ProblemIR` semantics, and all four numerical realization
lanes.

The public coefficient is $D_b$ in $\mathrm{J\,m^{-2}}$. It multiplies one
spatial derivative, so the resulting volume density has units
$\mathrm{J\,m^{-3}}$. Older planning notes are historical and are superseded
where they disagree with this unit or with the current implementation.

(physics-0405-governing-equations)=
## 2. Physical model

Let $\Omega_m$ be the magnetic domain, $\mathbf M=M_s\mathbf m$ the physical
magnetization, and $\lvert\mathbf m\rvert=1$ on magnetic degrees of freedom.
Fullmag uses

```{math}
:label: eq-0405-density
w_b(\mathbf m,\nabla\mathbf m)=D_b\,\mathbf m\cdot(\nabla\times\mathbf m).
```

```{math}
:label: eq-0405-energy
E_b[\mathbf m]=\int_{\Omega_m}w_b\,\mathrm dV.
```

In components,

```{math}
:label: eq-0405-cartesian
\mathbf m\cdot(\nabla\times\mathbf m)
=m_x(\partial_y m_z-\partial_zm_y)
+m_y(\partial_zm_x-\partial_xm_z)
+m_z(\partial_xm_y-\partial_ym_x).
```

For variation $\mathbf v$,

```{math}
:label: eq-0405-first-variation
\delta E_b
=D_b\int_{\Omega_m}\left[
\mathbf v\cdot(\nabla\times\mathbf m)
+\mathbf m\cdot(\nabla\times\mathbf v)\right]\mathrm dV.
```

The vector identity
$\nabla\cdot(\mathbf v\times\mathbf m)
=\mathbf m\cdot(\nabla\times\mathbf v)
-\mathbf v\cdot(\nabla\times\mathbf m)$ gives

```{math}
:label: eq-0405-variation-separated
\delta E_b
=2D_b\int_{\Omega_m}\mathbf v\cdot(\nabla\times\mathbf m)\,\mathrm dV
+D_b\int_{\partial\Omega_m}
(\mathbf v\times\mathbf m)\cdot\boldsymbol\nu\,\mathrm dS.
```

Therefore

```{math}
:label: eq-0405-effective-field
\mathbf H_b=-\frac{2D_b}{\mu_0M_s}\nabla\times\mathbf m.
```

The DMI boundary term is

```{math}
:label: eq-0405-boundary-term
D_b\int_{\partial\Omega_m}[\mathbf m\times\boldsymbol\nu]\cdot\mathbf v\,\mathrm dS.
```

With exchange stiffness $A$, the free boundary law is

```{math}
:label: eq-0405-exchange-boundary
2A\,\partial_{\boldsymbol\nu}\mathbf m
+D_b(\mathbf m\times\boldsymbol\nu)=\mathbf0.
```

This term is part of the variational problem. A zero-gradient stencil without
the DMI boundary contribution is not an equivalent free-surface realization.

(physics-0405-symbols-and-si-units)=
### 2.1 Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---:|
| $\mathbf M$ | physical magnetization $M_s\mathbf m$ | $\mathrm{A\,m^{-1}}$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mathbf m$ | reduced magnetization | $1$ |
| $\mathbf v$ | admissible variation or test field | $1$ |
| $D_b$ | bulk DMI coefficient | $\mathrm{J\,m^{-2}}$ |
| $A$ | exchange stiffness in the coupled boundary law | $\mathrm{J\,m^{-1}}$ |
| $\mu_0$ | vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $\Omega_m$ | magnetic integration domain | $\mathrm{m^3}$ |
| $\partial\Omega_m$ | magnetic boundary | $\mathrm{m^2}$ |
| $\boldsymbol\nu$ | outward unit normal | $1$ |
| $w_b$ | bulk DMI energy density | $\mathrm{J\,m^{-3}}$ |
| $E_b$ | total bulk DMI energy | $\mathrm{J}$ |
| $\mathbf H_b$ | bulk DMI effective field | $\mathrm{A\,m^{-1}}$ |
| $m_\alpha$ | Cartesian magnetization component | $1$ |
| $\partial_\alpha$ | spatial derivative | $\mathrm{m^{-1}}$ |
| $\delta_\alpha$ | centered FDM derivative | $\mathrm{m^{-1}}$ |
| $\nabla_h\times$ | centered discrete curl operator | $\mathrm{m^{-1}}$ |
| $\Delta x$ | FDM x cell dimension | $\mathrm{m}$ |
| $\Delta y$ | FDM y cell dimension | $\mathrm{m}$ |
| $\Delta z$ | FDM z cell dimension | $\mathrm{m}$ |
| $\Delta\mathbf H_{b,i}$ | bulk-DMI open-face field correction | $\mathrm{A\,m^{-1}}$ |
| $\mathcal F_i^{\mathrm{open}}$ | open faces of FDM cell $i$ | $1$ |
| $\boldsymbol\nu_f$ | outward unit normal of face $f$ | $1$ |
| $h_f$ | FDM cell spacing normal to face $f$ | $\mathrm{m}$ |
| $M_{s,i}$ | saturation magnetization of FDM cell $i$ | $\mathrm{A\,m^{-1}}$ |
| $f$ | open-face index | $1$ |
| $i$ | FDM cell index | $1$ |
| $\mathcal A$ | active FDM cell set | $1$ |
| $V_i$ | FDM cell volume | $\mathrm{m^3}$ |
| $\mathbf m_h$ | FEM finite-element magnetization | $1$ |
| $\mathbf v_h$ | FEM finite-element test field | $1$ |
| $\Omega_e$ | FEM element domain | $\mathrm{m^3}$ |
| $q$ | quadrature point index | $1$ |
| $D_{b,e}$ | element bulk DMI coefficient | $\mathrm{J\,m^{-2}}$ |
| $\mathbf m_q$ | quadrature-point magnetization | $1$ |
| $w_q$ | quadrature weight including element Jacobian | $\mathrm{m^3}$ |
| $g_{b,a}$ | assembled bulk-DMI residual at node a | $\mathrm{J}$ |
| $M_{s,a}$ | nodal saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $M_a^{\mathrm{lump}}$ | nodal lumped mass | $\mathrm{m^3}$ |
| $H_{b,a}$ | projected nodal bulk-DMI field | $\mathrm{A\,m^{-1}}$ |

(physics-0405-assumptions-and-validity)=
## 3. Assumptions and validity

The current contract is one scalar isotropic cubic/B20-type invariant. It does
not claim support for a general Lifshitz tensor, lower-symmetry crystals,
surface-only DMI, or an independently authored DMI boundary operator.

The FDM planner accepts a fully periodic grid. If a magnetic axis is
open, it requires FP64, enabled positive uniform isotropic exchange,
one fully magnetic grid and no subcell correction. Zero-Ms masking,
face-dependent exchange and anisotropic exchange are outside this open-face
scope. Multilayer FDM rejects Bulk DMI.

FEM uses a nodal vector field, quadrature weak residual, and lumped-mass field
projection. Its element coefficient is the arithmetic mean of nodal
`Dbulk_field` values.

(physics-0405-discrete-realization)=
## 4. Numerical realization

### 4.1 FDM CPU and GPU

For a missing neighbour, clamp the spin in the difference and then apply
the face correction. Wrap periodic axes before identifying missing bonds.

```{math}
:label: eq-0405-fdm-derivative
(\delta_xm_\alpha)_i=\frac{m_{\alpha,i+\hat x}-m_{\alpha,i-\hat x}}{2\Delta x},
\quad
(\delta_ym_\alpha)_i=\frac{m_{\alpha,i+\hat y}-m_{\alpha,i-\hat y}}{2\Delta y},
\quad
(\delta_zm_\alpha)_i=\frac{m_{\alpha,i+\hat z}-m_{\alpha,i-\hat z}}{2\Delta z}.
```

Each centred difference estimates a derivative from the two cells on opposite sides of the active cell.

```{math}
:label: eq-0405-fdm-field
(\nabla_h\times\mathbf m)_i=
\begin{bmatrix}\delta_ym_z-\delta_zm_y\\
\delta_zm_x-\delta_xm_z\\
\delta_xm_y-\delta_ym_x\end{bmatrix}_i,
\qquad
\mathbf H_{b,i}^{\mathrm{FDM}}=
-\frac{2D_b}{\mu_0M_{s,i}}(\nabla_h\times\mathbf m)_i
+\Delta\mathbf H_{b,i},\qquad
\Delta\mathbf H_{b,i}=\frac{D_b}{\mu_0 M_{s,i}}
\sum_{f\in\mathcal F_i^{\mathrm{open}}}
\frac{\boldsymbol\nu_f\times\mathbf m_i}{h_f}.
```

The stencil combines these differences into the discrete curl. At each open
face, the correction cancels the centre-spin contribution introduced by
the missing neighbour. The correction is perpendicular to the centre spin.
Periodic faces have no correction.

```{math}
:label: eq-0405-fdm-energy
E_b^{\mathrm{FDM}}=\sum_{i\in\mathcal A}
D_b\left[\mathbf m_i\cdot(\nabla_h\times\mathbf m)_i\right]V_i.
```

Each active cell contributes its volume times the local bulk DMI density.

The CPU reference assembles oriented active-face energies. Their directional
derivative gives the corrected field above. CUDA uses the same FP64 face
correction. Its orthogonality to the centre spin leaves the scalar energy
unchanged. See [the missing-bond derivation](0710-periodic-and-floquet-boundary-conditions.md#fdm-free-faces).
FP32 execution remains restricted to periodic axes.

### 4.2 FEM CPU and GPU

For element $e$, the native weak residual is

```{math}
:label: eq-0405-fem-weak-residual
R_{b,e}(\mathbf m_h;\mathbf v_h)
=D_{b,e}\int_{\Omega_e}\left[
\mathbf v_h\cdot(\nabla\times\mathbf m_h)
+\mathbf m_h\cdot(\nabla\times\mathbf v_h)\right]\mathrm dV.
```

The quadrature energy is

```{math}
:label: eq-0405-fem-energy
D_{b,e}[\mathbf m_q\cdot(\nabla\times\mathbf m_q)]w_q.
```

The field projection is

```{math}
:label: eq-0405-fem-projection
H_{b,a}=-\frac{g_{b,a}}{\mu_0M_{s,a}M_a^{\mathrm{lump}}}.
```

The CPU element loop owns the MFEM quadrature, weak residual, periodic input
projection, lumped projection, and joule energy. The GPU kernel evaluates the
same weak algebra with $bulk_mode$, atomic residual/energy blocks, resident RK
buffers, and a separate final Bulk DMI energy slot. CPU/GPU differ in
residency, atomics, reduction order, and round-off.

(physics-0405-implementation-mapping)=
### 4.3 Implementation mapping

| Solver | Device | Status and evidence boundary |
|---|---|---|
| FDM | CPU | oriented-face reference with FP64 open faces under §3 |
| FDM | GPU | FP64 open faces under §3, FP32 periodic only. Device parity requires separate checks |
| FEM | CPU | native MFEM weak-residual and lumped-projection lane |
| FEM | GPU | source-visible CUDA element/RK lane; executed-device qualification still required |

## 5. API, IR, planner, and provenance

(physics-0405-python-api)=
### 5.1 Python API

```python
# %% Explicit coefficient in J/m²
import fullmag as fm

bulk = fm.BulkDMI(D=0.583e-3)
```

| Python parameter | Type | Default | SI unit | Validation domain | Meaning | Backend support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `BulkDMI.D` | `float` | required | $\mathrm{J\,m^{-2}}$ | finite; either sign | explicit bulk-DMI coefficient and chirality sign | FDM/FEM CPU/GPU subject to planner and qualification gates | `energy_terms[].D` for `kind=bulk_dmi` |
| `Material.Dbulk` | `float \| None` | `None` | $\mathrm{J\,m^{-2}}$ | finite when supplied | material-owned scalar bulk-DMI coefficient | FEM CPU/GPU; FDM planner-dependent | `materials[].bulk_dmi` |
| `Material.Dbulk_field` | `list[float] \| None` | `None` | $\mathrm{J\,m^{-2}}$ | finite values; resolved mesh cardinality | spatial nodal bulk-DMI coefficient | FEM CPU/GPU | `materials[].dbulk_field` |
| `FdmPbc.axes` | `tuple[bool,bool,bool]` | required | $1$ | exactly three values | periodic/open axes | FDM CPU/GPU | `pbc.axes` |
| `FdmPbc.demag` | `str` | `"open"` | $1$ | three declared demag strings | FDM demag policy | FDM | `pbc.demag` |
| `FdmPbc.image_counts` | `tuple[int,int,int] \| None` | `None` | $1$ | non-negative; truncated images only | image counts | FDM | `pbc.image_counts` |

(physics-0405-problem-ir)=
### 5.2 ProblemIR

`fullmag.BulkDMI(D)` lowers to

```json
{"kind": "bulk_dmi", "D": 0.003}
```

`Material.Dbulk` and `Material.Dbulk_field` lower to material keys
`bulk_dmi` and `dbulk_field`. Explicit and material routes are alternative
coefficient sources and are not silently summed. The Python constructor and IR
validator require finite values. FEM field cardinality is checked against the
resolved mesh.

(physics-0405-round-trip-and-failure-semantics)=
### 5.3 Round-trip and failure semantics

Record requested intent separately from resolved execution. Solver, device,
precision, coefficient route, boundary policy, field projection, and
qualification evidence belong to provenance.
Validation errors reject nonfinite coefficients. Unsupported combinations,
including multilayer FDM and violations of §3, stop planning. Check that export preserves
the PBC axes and coefficient route. A requested GPU must remain on GPU.

(physics-0405-validation)=
## 6. Validation and completeness

Required checks are constant-magnetization zero response on a periodic grid, analytic linear-field
curl components, sign reversal under $D_b\mapsto-D_b$, FDM CPU/GPU same-periodic
grid comparison, FEM weak-residual tetrahedral integration, FEM CPU/GPU field
and energy comparison, Python/IR round-trip, and fail-closed planner tests.
At a free face check the energy derivative with the missing bond and
verify the periodic seam independently. An initially uniform spin field can
have an edge torque. The FeGe calculation exercises CUDA FP64 with periodic
x and open y and z. It provides no CPU/GPU parity measurement.

(physics-0405-limitations)=
### 6.1 Limitations

Open magnetic boundaries are limited to §3. Multilayer FDM Bulk DMI and
lower-symmetry DMI tensors are unsupported.

(physics-0405-scientific-bibliography)=
## 7. Scientific bibliography

1. I. Dzyaloshinsky, “A thermodynamic theory of ‘weak’ ferromagnetism of antiferromagnetics,” *Journal of Physics and Chemistry of Solids* **4**(4), 241–255 (1958). [doi:10.1016/0022-3697(58)90076-3](https://doi.org/10.1016/0022-3697(58)90076-3).
2. T. Moriya, “Anisotropic Superexchange Interaction and Weak Ferromagnetism,” *Physical Review* **120**(1), 91–98 (1960). [doi:10.1103/PhysRev.120.91](https://doi.org/10.1103/PhysRev.120.91).
3. A. N. Bogdanov and D. A. Yablonskii, “Thermodynamically stable ‘vortices’ in magnetically ordered crystals. The mixed state of magnets,” *Soviet Physics JETP (Zh. Eksp. Teor. Fiz.)* **68**(1), 101 (1989).
4. A. N. Bogdanov and U. Rößler, “Chiral Symmetry Breaking in Magnetic Thin Films and Multilayers,” *Physical Review Letters* **87**(3), 037203 (2001). [doi:10.1103/PhysRevLett.87.037203](https://doi.org/10.1103/PhysRevLett.87.037203) | [Open-access repository](https://doi.org/10.17877/de290r-6428).

(physics-0405-source-code-index)=
## 8. Source index

| Path | Symbol | Responsibility |
|---|---|---|
| `crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs` | `bulk_dmi_boundary_correction` | FDM CPU bulk-DMI missing-face field correction. |
| `backends/fdm/gpu/cuda/interactions/dmi_boundary.cuh` | `add_bulk_dmi_boundary_correction` | FDM CUDA bulk-DMI missing-face field correction. |
| `packages/fullmag-py/src/fullmag/model/energy.py` | `class BulkDMI` | Explicit finite bulk-DMI constructor and bulk_dmi IR serialization. |
| `packages/fullmag-py/src/fullmag/model/structure.py` | `class Material` | Dbulk and Dbulk_field validation and material IR serialization. |
| `packages/fullmag-py/src/fullmag/model/problem.py` | `class FdmPbc` | FDM periodic-axis and demagnetization-policy validation. |
| `crates/fullmag-ir/src/validation.rs` | `validate_dmi_energy_terms` | Explicit DMI finite-value validation. |
| `crates/fullmag-ir/src/validation.rs` | `validate_material_dmi_values` | Material bulk-DMI scalar and field validation. |
| `crates/fullmag-plan/src/fdm.rs` | `plan_fdm` | FDM Bulk DMI lowering and FP64 open-face exchange, mask and subcell legality gate. |
| `crates/fullmag-plan/src/fem.rs` | `plan_fem` | FEM explicit/material bulk-DMI coefficient resolution. |
| `crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs` | `dmi_energy_density_from_vectors` | Centered bulk curl energy density. |
| `crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs` | `bulk_dmi_field` | Centered negative-curl FDM CPU field. |
| `crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs` | `dmi_energy_from_soa` | FDM structure-of-arrays energy reduction. |
| `backends/fdm/gpu/cuda/interactions/demag_fp64.cu` | `combine_effective_field_fp64_kernel` | FDM CUDA FP64 effective-field bulk-curl contribution. |
| `backends/fem/cpu/mfem/interactions/dmi_bulk.cpp` | `compute_bulk_dmi_field` | MFEM quadrature residual, projection, periodic input, and energy. |
| `backends/fem/src/dmi_weak_residual.cpp` | `dmi_accumulate_bulk_residual` | Bulk weak-residual component algebra. |
| `backends/fem/src/dmi_weak_residual.cpp` | `dmi_project_lumped_field` | Residual-to-field lumped projection and positivity checks. |
| `backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp` | `build_gpu_dmi_csr_from_mfem` | Unified CSR GPU DMI operator assembly across tet4, prism6, mixed, and 2D periodic meshes. |
| `backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu` | `fullmag_cuda_dmi_csr_field_energy` | Unified CSR GPU bulk DMI SpMV, CUB block energy, and RK null-energy gating. |
| `backends/fem/gpu/cuda/interactions/dmi/dmi_kernels.cu` | `dmi_element_residual_kernel` | Standalone tet4 oracle bulk residual and predicated CUB energy kernel. |
| `backends/fem/gpu/cuda/integrators/rk/rk_dmi_fields.cu` | `gpu_rk_compute_dmi_field_contributions` | FEM CUDA intermediate RK CSR field dispatch. |
| `backends/fem/gpu/cuda/integrators/rk/rk_dmi_energy_reductions.cu` | `gpu_rk_reduce_final_dmi_energy_terms` | FEM CUDA final accepted-step Bulk DMI energy slot reduction. |
