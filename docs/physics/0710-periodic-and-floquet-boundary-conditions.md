# Periodic and Floquet Boundary Conditions

## Convention

Fullmag uses SI units and stores Bloch wavevectors in `rad_per_m`.

For static periodic fields and zero-phase dynamic studies, paired boundary
nodes satisfy:

```text
m_dst = m_src
```

For frequency-domain Floquet studies, the dynamic perturbation satisfies:

```text
delta_m_dst = delta_m_src * exp(-i k dot delta_r)
delta_r = r_dst - r_src
```

The canonical phase convention identifier is:

```text
exp_minus_i_k_dot_delta_r
```

When an explicit Floquet pair carries both `translation` and `phase_rad`, the
runtime must validate the metadata before it reaches an operator:

```text
phase_rad ~= -k dot translation  (mod 2*pi)
```

Inconsistent phase metadata is a validation error, not a valid unsupported
Floquet solve request.

For tangent-space FEM unknowns, the boundary condition applies to the
reconstructed vector `delta_m`, not automatically to raw local coordinates
`q`. If `delta_m = T q` with orthonormal tangent frames `T_src` and `T_dst`,
then a paired node must satisfy:

```text
T_dst q_dst = exp(-i k dot delta_r) * T_src q_src
q_dst = exp(-i k dot delta_r) * (T_dst^T T_src) q_src
```

The shortcut `q_dst = phase * q_src` is valid only when the paired tangent
frames are identical within tolerance. Production operators must either enforce
the full tangent-frame transport or reject the case with a diagnostic. Runtime
artifacts must state:

```text
basis_transport_policy = full_vector | tangent_frame_transport | tangent_frame_identity | rejected
static_periodic_frame_max_mismatch
floquet_tangent_transport_max_nonunitarity
```

## Capability Policy

If a mesh declares `periodic_node_pairs` and the selected backend does not
enforce them in the active operator, the planner or runtime must reject the
study. A warning is not sufficient because it would produce physically invalid
results.

FEM static and time-domain paths support only the limited k=0 static-reduction
slice where the active native operator enforces `periodic_node_pairs`. Requests
outside that slice, including unsupported GPU periodic demag reductions, must
reject. For `periodic_airbox_k0`, the public PBC contract accepts any one or two
periodic axes with at least one open axis. Python and the Rust scene validator
apply this condition before the FEM planner checks the selected mesh seams. Fully periodic 3D demag
remains unsupported. The axis-count rule is a topology constraint, not proof
that a particular solver/runtime lane is qualified. FEM eigen supports periodic and Floquet phase reduction for exchange,
anisotropy, external field, and DMI terms. The reference/MVP modal path supports
scalar tangent reduction only for identity-frame pairs, and supports
nonzero-k `Full2x2` tangent blocks by reducing each complex stiffness and mass
contribution with the selected Bloch phase and the local tangent-frame
transport matrix `T_node^T T_root`. This implements the reference/MVP CPU
`phase*(T_dst^T T_src)` modal transport for `Full2x2`. Source also contains
CPU Schur and GPU cuDSS shared-domain Floquet/airbox demagnetization modal
paths. Every nonzero sample emitted along the path requires at least one selected seam
with nontrivial wrapped phase `-k dot delta_r`. The exact Gamma point uses the k=0 route.
A nonzero vector transverse to
all selected translations or a reciprocal-lattice vector with zero seam phase
is rejected on both devices. These paths remain source-visible and are not
managed-runtime or physics-qualified selected-spectrum lanes. Promotion still
requires runtime, residual, and convergence evidence.

FEM driven frequency response is narrower still: the native production CPU lane
supports gamma/free response and k=0 static-periodic magnetic response without
dynamic demag. The native production GPU lane supports gamma/free response and
the k=0 static-periodic no-demag magnetic slice through its CUDA tangent
operator. It also has a narrowly gated no-demag Floquet development slice that
phase-projects the complex response block for supplied pair metadata with local
terms and a supplied exchange-edge tangent operator. The high-level driven
response planner may reach this slice only for explicitly requested GPU,
magnetic-body, no-demag/no-DMI requests with complete periodic boundary and node
pair metadata; the runner then treats `FrequencyExcitationIR.field_au_per_m` as
the reference-cell drive amplitude and applies the Bloch phase to paired
tangent-drive DOFs. Full periodic exchange graph assembly, DMI, dynamic demag,
and magnetostatic periodic constraints are still absent from that slice. Both
static-periodic lanes require complete periodic pair metadata for requested
`pair_ids`; full nonzero-k Floquet production response, shared-domain airbox
response, frequency-response demag, DMI on GPU, and GPU periodic demag remain
gated.

Dynamic demagnetization for nonzero-k Floquet FEM is source-visible through the
CPU shared-domain `floquet_airbox` assembly boundary, but it is not yet
managed-runtime or physics-qualified. An explicitly planned CPU request may
reach this source path when its mesh, airbox, phase, and provider metadata pass
the execution guards; the resulting run remains unqualified until a managed
receipt and the residual/convergence evidence are present. Other lanes and
incomplete combinations with `include_demag=true` and
`spin_wave_bc.kind='floquet'` must fail closed with a capability diagnostic.

The canonical magnetostatic boundary request for that future path is
`magnetostatic_bc="floquet_airbox"`. This value means the shared-domain airbox
uses the same Bloch phase convention for the dynamic scalar potential
`delta_phi` that the magnetic domain uses for `delta_m`:

```text
delta_phi_dst = delta_phi_src * exp(-i k dot delta_r)
```

It is not equivalent to `periodic_airbox_k0`, which is restricted to
zero-phase `k=0` constraints. Its static periodic airbox topology can have one
or two periodic axes, with the remaining axes open. A nonzero-k Floquet frequency-response request
with demag enabled but without `floquet_airbox` must be rejected as an
incomplete physical model request. A request that does use `floquet_airbox`
must still be rejected until the real demag-k coupled operator exists; the
rejection must preserve the requested boundary model in IR/provenance rather
than silently falling back to `open`, `periodic_airbox_k0`, CPU Poisson, or
dense validation.

FDM uses axis-wise periodicity. The CPU reference path supports periodic
exchange/DMI stencils and truncated-image periodic demagnetization. The CUDA FDM
path supports periodic exchange/DMI wrapping and consumes the same
truncated-image Newell spectra for periodic demag; the native backend receives
explicit FFT dimensions because periodic axes use `N` instead of `2N`.

### FDM free faces

For a rectangular single-grid track, close the exchange and bulk DMI
stencils at each free surface by omitting the missing bond. For a face
with outward unit normal $\mathbf n$, variation of the exchange and
$D\mathbf m\cdot(\nabla\times\mathbf m)$ energies gives

```{math}
:label: fdm-bulk-free-surface
2A\partial_{\mathbf n}\mathbf m = D\mathbf n\times\mathbf m,
\qquad
\Delta\mathbf H = \frac{D}{\mu_0 M_s h}\mathbf n\times\mathbf m.
```

Here $A$ is the positive exchange stiffness in $\mathrm{J/m}$, $D$ the
bulk coupling in $\mathrm{J/m^2}$, $\mathbf m$ unit magnetization and
$\partial_{\mathbf n}$ the outward derivative in $\mathrm{m^{-1}}$.
$\Delta\mathbf H$ in $\mathrm{A/m}$ cancels the centre spin substituted
in the curl at a missing neighbour. $h$ is the normal cell spacing in
$\mathrm m$, $M_s$ saturation magnetization in $\mathrm{A/m}$ and
$\mu_0$ vacuum permeability in $\mathrm{H/m}$. The correction is
orthogonal to the centre spin, so the scalar DMI energy needs no extra
surface term. Wrapped faces have a real neighbour and no correction.

For a grid with at least one open axis, the planner scope is FP64, positive uniform isotropic exchange,
one fully magnetic grid and no subcell correction. The CPU
`bulk_dmi_boundary_correction` in
`crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs` and CUDA
`add_bulk_dmi_boundary_correction` in
`backends/fdm/gpu/cuda/interactions/dmi_boundary.cuh` implement the face
term. Check field versus energy by directional differences and verify
the periodic seam independently. This admission does not qualify multilayer
FDM or alter FEM boundary assembly.

## Mesh Metadata

`periodic_boundary_pairs.translation` is the authoritative source-to-destination
translation. If it is present, node pairs must satisfy:

```text
r_dst - r_src ~= translation
```

within the pair tolerance. Duplicate source or destination node mappings for the
same `pair_id` are invalid.

For frequency-domain linearization around an equilibrium texture, paired
magnetic nodes must also carry the same static direction `m0` within the mesh
certificate tolerance. A nonzero `m0` seam mismatch is a validation error with
reject reason `periodic_m0_seam_mismatch`; production operators must not
silently phase-project dynamic tangent variables across an inconsistent static
state.

When static demagnetization is part of the linearization handoff, paired
magnetic nodes must also pass the same-step `H_demag0` seam check in `A/m`.
The scalar-potential gauge is not inferred from smooth `phi` values: the
certificate must carry an explicit Poisson gauge policy such as `mean_zero`,
`pinned_dof`, `not_required`, or `provider_responsibility`.

Runtime artifacts expose the validated pair metadata as:

```text
mesh/periodic_pairs.v1.json
```

The v2 browser/API resource for the same contract is:

```text
/v2/sessions/current/meshing/mesh/periodic_pairs.v1
```

The payload uses `schema_version = "periodic_pairs.v1"` and includes each
`pair_id`, source/destination markers, expected translation, paired node count,
unpaired source/destination counts, residual diagnostics, and a validation
status. For frequency-domain tangent-space runs, it must also expose the
resolved basis transport policy and frame-transport residuals. The API prefers
the active FEM mesh snapshot and falls back to the artifact file after a
completed run.

The native frequency-domain mesh-symmetry certificate is a stricter
solver-adjacent contract with `schema_version =
"periodic_mesh_certificate.v5"`. The current certificate-level implementation
records deterministic, order-independent `fnv1a64:` fingerprints for the
magnetic and airbox pair maps so solver lanes can detect pair-map drift while
the data is still in native memory. Serialized long-lived artifacts should
still graduate to canonical `sha256:` hashes over the fully versioned pair-map
payload; the certificate fingerprint is not a substitute for that artifact
hash.

## Sign Test

For exchange-only dispersion without DMI or other nonreciprocal terms:

```text
f(k) = f(-k)
```

Tangent-frame transport must also pass:

```text
max_pair ||q_dst - phase * (T_dst^T T_src) q_src|| < eps_q
```

For identical periodic frames this residual should be zero within numerical
tolerance. For non-identical paired frames, production code must either use the
full transport matrix or reject the case; it must not silently assume identity
transport.

For `k = pi / L` and `delta_r = [L, 0, 0]`, the Floquet phase is:

```text
exp(-i pi) = -1
```


### Numerical Gamma classification in the FEM runner

The FEM planner and runner classify a finite wavevector as numerical Gamma when
all Cartesian components satisfy `abs(k_i) <= 1e-12 rad/m`. This is a routing
threshold, not an eigensolver residual or a field-phase validation tolerance.
The runner uses `GAMMA_K_TOLERANCE_RAD_PER_M` consistently in capability checks,
path routing and the real/complex reduction decision. Original sampled k values
remain in the output provenance. Non-finite components are never accepted as
Gamma. At this threshold, any physical comparison still uses the declared SI
wavevector and the independently validated boundary conditions.

## Static periodic class reduction in FEM

A static (k = 0) periodic FEM mesh keeps every periodic image node, but the
images of one node class $c$ are a single degree of freedom. Local operators
that are evaluated element by element and then divided by a lumped nodal
weight must therefore reduce over the class before the division. A seam node
sees only the elements on its own side of the seam, so its weak residual and
its lumped weight are both partial; dividing per node and then averaging or
copying a representative gives a wrong field at the seam unless both sides
carry equal weight. Summing first gives the value of the interior node that
the periodic image represents
({ref}`eq-0710-class-reduction`).

This applies to the interfacial and bulk DMI fields (weak residual
$\mathbf R_i$ over lumped mass $M_i$, divided by $\mu_0 M_s$) and to the
Poisson demag field recovery (weighted gradient $\mathbf G_i$ over recovery
weight $W_i$). The FEM CPU lane reduces both on the fly and fails closed on a
reduced-node map that does not cover every node. The FEM GPU lane uploads the
class members in CSR form, ascending node order, so every image sums the same
members in the same order and receives a bit-identical value at O(N) cost; its
demag recovery merges the recovery weights and sparse recovery rows per class
once at setup. Rotated interfacial DMI with periodic node pairs remains
rejected by the planner until it is validated against this reduction.

The Rust reference FEM (`crates/fullmag-engine/src/fem.rs`,
`project_residual_by_lumped_mass`) follows the same class reduction for its DMI
fields since 2026-11-02; before, it divided every node by its own mass and then
averaged the class, which is wrong whenever class members carry different
masses. Analytic check `periodic_dmi_class_field_divides_class_residual_by_class_mass`:
a class with masses 1 and 3 and residuals 2 and 3 must give
$-1.25/(\mu_0M_s)$ on both members, where the per-node average gives
$-1.5/(\mu_0M_s)$. The reference lane is not selectable for periodic DMI from
the DSL (the runner rejects periodic pairs with DMI there), so this corrects
the reference probe API, not a production path.

## Contract index for this page

(problem-statement)=
Periodic and Floquet conditions constrain paired source and destination traces.
For a nonzero wave vector the phase belongs to the physical reconstructed
perturbation and must be transported through the local tangent frames before a
modal operator is assembled.

(governing-equations)=
```{math}
:label: eq-0710-phase
p(k)=\exp(-\mathrm{i}\,k\cdot\Delta\mathbf r).
```

```{math}
:label: eq-0710-tangent-transport
q_{\mathrm{dst}}=p(k)\,(T_{\mathrm{dst}}^\mathsf{T}T_{\mathrm{src}})q_{\mathrm{src}}.
```

```{math}
:label: eq-0710-class-reduction
\mathbf H_{\mathrm{DMI},i} = -\frac{\sum_{j\in c(i)}\mathbf R_j}{\mu_0 M_s\sum_{j\in c(i)} M_j},
\qquad
\mathbf H_{\mathrm{d},i} = \frac{\sum_{j\in c(i)}\mathbf G_j}{\sum_{j\in c(i)} W_j}.
```

```{math}
:label: eq-0710-gamma-classification
\max_i|k_i|\leq 10^{-12}\,\mathrm{rad\,m^{-1}}
\quad\Longrightarrow\quad \text{numerical Gamma routing}.
```

(symbols-and-si-units)=
| Token | Meaning | SI unit |
|---|---|---|
| $A$ | exchange stiffness | $\mathrm{J/m}$ |
| $D$ | bulk DMI constant | $\mathrm{J/m^2}$ |
| $\mathbf n$ | outward face normal | $1$ |
| $\mathbf m$ | unit magnetization | $1$ |
| $h$ | normal cell spacing | $\mathrm m$ |
| $\partial_{\mathbf n}$ | outward derivative | $\mathrm{m^{-1}}$ |
| $\Delta\mathbf H$ | missing-bond field correction | $\mathrm{A/m}$ |
| $k$ | Bloch wave vector | $\mathrm{rad\,m^{-1}}$ |
| $\Delta\mathbf r$ | source-to-destination translation | $\mathrm{m}$ |
| $p$ | Floquet phase | $1$ |
| $q$ | tangent coefficients | $1$ |
| $T_{\mathrm{dst}}^\mathsf{T}T_{\mathrm{src}}$ | tangent transport | $1$ |
| $c(i)$ | static periodic node class of node $i$ | $1$ |
| $\mathbf R_j$ | DMI weak residual at node $j$ | $\mathrm{J\,m^{-3}}\cdot\mathrm{m^{3}}$ |
| $M_j$ | lumped nodal mass at node $j$ | $\mathrm{m^{3}}$ |
| $\mu_0$ | vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\mathrm{DMI},i}$ | nodal DMI field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf G_j$ | weighted demag-gradient sum at node $j$ | $\mathrm{A\,m^{-1}}\cdot\mathrm{m^{3}}$ |
| $W_j$ | demag recovery weight at node $j$ | $\mathrm{m^{3}}$ |
| $\mathbf H_{\mathrm{d},i}$ | recovered nodal demag field | $\mathrm{A\,m^{-1}}$ |

(assumptions-and-validity)=
Pair metadata must provide a unique source and destination map, a translation,
and a compatible equilibrium seam. The phase is checked modulo $2\pi$ against
the translation. Identity-frame transport is valid only when the certificate
proves matching frames; otherwise the full transport matrix is required.

(python-api)=
| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `study.pbc(x, y, z)` | `tuple[bool, bool, bool]` | `(False, False, False)` | $1$ | boolean axes and matching pair metadata; `periodic_airbox_k0` requires one or two periodic axes and at least one open axis | periodic cell topology | FEM/FDM authoring; execution lane gated | `study.periodic_boundary_conditions.axes` |

```python
# %%
import fullmag as fm

study = fm.study("floquet_contract")
study.engine("fem")
study.pbc(x=True, y=True, z=False)
study.stages.add_eigenmodes(count=4, include_demag=True)
```

(problem-ir)=
The Python periodic declaration becomes axis metadata and pair identities in
the ProblemIR. A Floquet eigen or response request adds the sampled $k$ vector
and phase convention; the planner retains both the requested wave vector and
the resolved Gamma/non-Gamma routing decision.

(round-trip-and-failure-semantics)=
Round-trip serialization preserves requested intent and resolved execution,
including pair maps, translations, phase convention, and transport policy.
Validation errors reject duplicate mappings, seam mismatches, inconsistent
phase metadata, non-finite wave vectors, and missing operator enforcement.
Unsupported combinations fail with a capability error rather than changing
the request to open boundaries, K0 periodicity, or a CPU fallback.

(discrete-realization)=
FEM operators apply phase constraints to reconstructed tangent vectors and
publish pair residuals and mesh fingerprints. FDM uses axis-wise periodic
stencils and its own truncated-image demagnetization contract. These lanes
share metadata semantics but not a discretization or qualification result.

(implementation-mapping)=
The source index below covers public boundary objects, phase serialization,
k-path expansion, and the numerical Gamma threshold used by the FEM runner.

(validation)=
Acceptance requires phase round-trip tests, duplicate-node rejection,
translation residuals, static-field and demag seam checks, and
`Floquet(k=0) == Periodic`. Exchange-only reciprocal dispersion must satisfy
`f(k)=f(-k)` before a nonreciprocal interaction is enabled.

(limitations)=
The current snapshot exposes CPU Schur and GPU cuDSS shared-domain
`floquet_airbox` modal paths as source-visible but unqualified. Their matching
seam-phase admission is a plan/runtime guard, not a qualification result. GPU
periodic demagnetization and full nonzero-k coupled response remain gated. A
numerical Gamma classification is a routing policy and does not certify an
open-boundary physical limit.

(scientific-bibliography)=
Kalinikos and Slavin, *Theory of dipole-exchange spin wave spectrum for
ferromagnetic films*, J. Phys. C 19 (1986), DOI:10.1088/0022-3719/19/35/7013.

(source-code-index)=
| Path | Symbol | Responsibility |
|---|---|---|
| `crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs` | `bulk_dmi_boundary_correction` | Correct the clamped CPU curl at free faces. |
| `backends/fdm/gpu/cuda/interactions/dmi_boundary.cuh` | `add_bulk_dmi_boundary_correction` | Apply the CUDA free-face correction. |
| `crates/fullmag-plan/src/fdm.rs` | `plan_fdm` | Check precision, geometry and exchange on open axes. |
| `crates/fullmag-engine/src/lib.rs` | `fdm_dmi_face_energy_matches_field_directional_derivative_on_open_and_mask_boundaries` | Check the energy derivative with an x-periodic seam. |
| `packages/fullmag-py/src/fullmag/model/problem.py` | `class FdmPbc` | Validate that `periodic_airbox_k0` uses one or two periodic axes and leaves an open axis. |
| `crates/fullmag-authoring/src/validation.rs` | `validate_scene_document_with_mode` | Check the same axis constraint during scene authoring and execution admission. |
| `packages/fullmag-py/src/fullmag/model/study.py` | `class PeriodicBC` | Validate explicit periodic pair identities. |
| `packages/fullmag-py/src/fullmag/model/study.py` | `class FloquetBC` | Preserve the Floquet phase convention and pair identities. |
| `crates/fullmag-ir/src/eigen_contract.rs` | `PhaseConventionIR` | Serialize the canonical phase convention. |
| `crates/fullmag-plan/src/fem.rs` | `eigen_policy_floquet_phase_is_nontrivial` | Require a nonzero wrapped phase on a selected seam for CPU and GPU dynamic-demag admission. |
| `crates/fullmag-runner/src/fem/eigen_capability.rs` | `native_cpu_modal_window_has_floquet_dynamic_demag_path` | Apply the same phase-based sampling predicate to CPU and GPU runner capability selection. |
| `crates/fullmag-runner/src/eigen/path.rs` | `expand_k_sampling` | Expand open and closed k paths deterministically. |
| `crates/fullmag-runner/src/fem/eigen_constants.rs` | `GAMMA_K_TOLERANCE_RAD_PER_M` | Define the numerical Gamma routing threshold. |
| `backends/fem/cpu/mfem/interactions/dmi_workspace.cpp` | `accumulate_dmi_periodic_residual_and_mass` | Sum DMI residual and lumped mass per static periodic class on FEM CPU. |
| `backends/fem/gpu/cuda/interactions/dmi/dmi_kernels.cu` | `dmi_project_field_kernel` | Project the class-reduced DMI field on FEM GPU over the class-member CSR. |
| `backends/fem/gpu/cuda/state/runtime_coefficients_upload.cpp` | `gpu_runtime_coefficients_upload` | Build and upload the periodic class-member CSR in ascending node order. |
| `backends/fem/cpu/mfem/interactions/demag_poisson_recovery.cpp` | `recover_demag_poisson_field` | Reduce the demag recovery gradient and weight per static periodic class on FEM CPU. |
