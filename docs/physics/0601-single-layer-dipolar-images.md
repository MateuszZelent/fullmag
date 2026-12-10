# Stable FDM demagnetizing images for a single magnetic layer

- Status: numerical correction under validation
- Last updated: 2026-11-30
- Physical boundary contract: [Periodic boundary conditions](0600-periodic-boundary-conditions.md)

(single-layer-dipolar-problem-statement)=
## 1. Problem statement

A magnetic cell layer can be periodic along one or both in-plane axes
with an open thickness direction. Each periodic axis has a finite
dipolar replica count. Local exchange uses its own wrapping policy.
The Gruszecki Fig. 4b control has a 500 × 800 × 1 mesh, 20 nm cubic
cells and 32 images of the 10 µm period on each side. The Fig. 2a
dispersion control uses a 20 nm layer periodic in both in-plane axes.

(single-layer-dipolar-governing-equations)=
## 2. Physical model

For a grid lag r, normalize the Newell tensor N by the destination
cell volume. Use the nearest signed lag along each periodic axis.
Let the set of periodic in-plane axes be $\mathcal{P}$. For each
$p \in \mathcal{P}$, the period is $L_p=N_p h_p$ and the image count
per side is $I_p$.
```{math}
:label: eq-single-layer-images
N^{P}_{ij}(\mathbf{r}) =
\sum_{\substack{-I_p \le n_p \le I_p\\p\in\mathcal P}}
N_{ij}\!\left(\mathbf{r}+\sum_{p\in\mathcal P}n_p L_p\hat{\mathbf{e}}_p\right),
\qquad \mathbf{H}_d = -N^{P} * \mathbf{M}.
```

Use Cartesian cell pitches h in metres,
magnetization and field in A/m, and dimensionless tensor entries.
In a self interaction N_ij(r) = N_ij(−r). Diagonal components are
even in each coordinate, and N_xy is odd in both x and y. The two
in-plane-to-normal components vanish for a symmetric single layer.

(single-layer-dipolar-assumptions-and-validity)=
### Validity and numerical stability

The finite cell-volume Newell calculation uses differences of
functions scaling as r³. The physical residue scales as r⁻³.
At distant images, the binary64 subtraction loses the residue by
many orders of magnitude. For the Fig. 4b case the diagonal pair at
lag (16000, 0, 0) gave −3.2141e−4 for N_xx when replaying the old
arithmetic and −3.8856e−14 from independent cell-volume quadrature.
The folded diagonal tail error in sampled lags reached 1.438e−3
for the 500-cell period versus 7.986e−6 for the 100-cell control.

Evaluate near lags with the existing equal-cell Newell primitive
stencil. For distance at least 40 times the largest cell pitch,
use the point-dipole limit.

```{math}
:label: eq-single-layer-distant-tensor
N_{ij}(\mathbf{r}) \simeq \frac{V}{4\pi |\mathbf{r}|^3}\left(\delta_{ij}-\frac{3r_i r_j}{|\mathbf{r}|^2}\right).
```

The finite cell
size corrections decrease as O(h²/r²) relative to the tensor
scale. All requested images still participate. Validate the
threshold by cell-volume quadrature over representative aspect
ratios and keep finite replica truncation distinct from the
pair-approximation error. At the cutoff, independent tensor
quadrature over 19 in-plane directions gives relative Frobenius
errors up to 1.71e−7 for cubic cells and 6.24e−4 for the tested
anisotropic cells, including pitches in a 20:1 ratio. At the
self-conjugate Nyquist lag, use
the average of the equivalent nearest signed representatives. This sets
the $N_{xy}$ entry to zero on a self-reflected zero or Nyquist lag of
either lateral axis.


(single-layer-dipolar-symbols-and-si-units)=
### Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $N^{P}_{ij}$ | Periodically folded demagnetizing tensor component | $1$ |
| $N_{ij}$ | Open equal-cell demagnetizing tensor component | $1$ |
| $\mathbf{r}$ | Displacement between cell centers | $\mathrm{m}$ |
| $n_p$ | Signed image index along axis $p$ | $1$ |
| $I_p$ | Number of replicas per side along axis $p$ | $1$ |
| $p$ | Periodic Cartesian axis index | $1$ |
| $\mathcal{P}$ | Set of periodic in-plane axes | $1$ |
| $L_p$ | Physical period along the periodic axis | $\mathrm{m}$ |
| $\hat{\mathbf{e}}_p$ | Unit vector along the periodic axis | $1$ |
| $\mathbf{H}_d$ | Demagnetizing field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf{M}$ | Cell magnetization | $\mathrm{A\,m^{-1}}$ |
| $V$ | Volume of one cell | $\mathrm{m^3}$ |
| $\delta_{ij}$ | Kronecker delta | $1$ |
| $i,j$ | Cartesian tensor component indices | $1$ |
| $r_i,r_j$ | Cartesian displacement components | $\mathrm{m}$ |

(single-layer-dipolar-discrete-realization)=
## 3. Numerical interpretation

### 3.1 FDM

Use a circular grid of length $N_p$ along each periodic axis and
a doubled grid along a remaining open in-plane axis. Fold the
images directly into centred lags and fill the reflected lags by
tensor parity. Intermediate tensor storage has the shape of the
padded convolution and is independent of the number of replicas.
The doubly periodic XY workspace has shape $(N_x,N_y,2)$.
For a single cell through open Z and exactly one periodic lateral
axis, the only physical Z lag is zero. The former doubled kernel and
padded magnetization both have a zero-valued second plane. Using one
plane preserves the convolution on the film, the finite replica sum,
the near-field integrals, the distant-pair approximation, and the SI
field units. The resolved FFT shape and the byte estimate record one
Z plane for this case. Replan a stored resolved two-plane execution
plan for this geometry before replaying it on the new runtime.

(single-layer-dipolar-implementation-mapping)=
#### CPU and CUDA

The CPU reference and native single-grid CUDA FDM use the same
host tensor sums. The dedicated centred XY CUDA path and the CPU
workspace both use two planes for the doubly periodic layout. In the
mixed lateral case, the explicit single Z plane selects the existing
two-dimensional CUDA transform. CPU checks compare the convolution
against the doubled layout for both orientations. The CUDA parity
check verifies the device FFT shape, field and energy. The CUDA
precision and admission policies still apply. The shared XY builder
reports unsupported cell geometry before FFT planning.

### 3.2 FEM and hybrid

The changed method realizes the Cartesian FDM quadrature only.
FEM periodic demagnetization follows the linked physical boundary
contract. Hybrid does not add a boundary realization in this change.

(single-layer-dipolar-python-api)=
## 4. API, IR, planner, runtime and artifacts

The object-level example inspects the boundary input independently of a simulation.

```python
# %%
import fullmag as fm

periodicity = fm.FdmPbc((True, False, False), demag="truncated_images", image_counts=(32, 0, 0))

# %%
print(periodicity.to_ir())
```

(single-layer-dipolar-problem-ir)=
### ProblemIR mapping

| Python parameter | Type | Default | SI unit | Validation | Meaning | Backend | IR destination |
| --- | --- | --- | --- | --- | --- | --- | --- |
| FdmPbc.axes | tuple[bool, bool, bool] | required | 1 | Three Cartesian flags with one or both lateral axes periodic and open z for this kernel | Periodic axes | FDM CPU/GPU | backend_policy.pbc.axes |
| FdmPbc.demag | str | open | 1 | truncated_images selects this kernel for a supported mesh | Dipolar boundary policy | FDM CPU/GPU | backend_policy.pbc.demag |
| FdmPbc.image_counts | tuple[int, int, int] or None | None | 1 | Three nonnegative counts for truncated_images or None | Replicas per side by axis | FDM CPU/GPU | backend_policy.pbc.image_counts |

(single-layer-dipolar-round-trip-and-failure-semantics)=
### Round-trip and failure semantics

The requested intent records the axis flags, policy and image counts.
Resolved execution records the effective kernel and replica count. The
canonical boundary policy carries through Python and workspace export.
Malformed counts produce validation errors. Unsupported combinations
follow the planner and geometry checks in the periodic boundary contract.

The Python and workspace authoring intent stays the finite
truncated-images policy. The existing image count, cell sizes, and
boundary conditions lower through the same ProblemIR and planner
representations. The same solver stage lifecycle and capability
matrix apply. The actual package build identity in runtime field
and Zarr provenance distinguishes corrected artifacts from earlier
ones. The field units, resource shape, transport and source-owner
contract follow the existing interfaces.

(single-layer-dipolar-validation)=
## 5. Validation strategy

1. Compare selected legacy and corrected tensor coefficients with
   independent cell-volume quadrature through the far replica range.
2. Check padding, diagonal parity and $N_{xy}$ reflection, including
   Nyquist lags, for each supported periodic plane configuration.
3. For periodic XY, compare the uniform-film $N_{zz}$ coefficient with
   an independent cell-averaged solid-angle integral. Verify that
   unrepresentable cell geometry returns an engine error.
4. Compare native Fig. 2a free-wave trajectories against the discrete
   dispersion and the publication. Compare CPU and CUDA on the same
   physical inputs to qualify backend parity.
5. Verify perpendicular saturation in the 500 × 800 × 1 control
   through the propagation window used for the published Fig. 4b
   beam. Save stage status, settings, runtime build, field metrics
   and data checksums beside the numerical comparison.

## 6. Completeness checklist

- [x] Physical boundary intent, SI units and numerical approximation
- [x] Python, IR, planner and UI contract mapping
- [x] FDM CPU/CUDA realization and FEM limits
- [x] Reproducibility and verification design
- [x] Kernel regression in the CPU engine
- [ ] Native Fig. 2a free-wave validation with the centred one-layer XY operator
- [ ] Cross-backend validation of the corrected full-grid result
- [x] Full-grid 3.2 ns CUDA replay with corrected build
- [ ] Published 24 ns beam comparison

(single-layer-dipolar-limitations)=
## 7. Deferred work

Qualify this realization in the larger Fig. 5 and 6 domains after
the Fig. 4b regression is verified. Multi-layer and general 3D
truncated-image realizations require a separate geometry audit.

(single-layer-dipolar-scientific-bibliography)=
## 8. References

- [Periodic boundary conditions](0600-periodic-boundary-conditions.md)
- [Gruszecki et al., Scientific Reports 6, 22367](https://doi.org/10.1038/srep22367)

(0601-single-layer-dipolar-images-source-code-index)=
## Source-code index

| Repository path | Symbol | Role |
| --- | --- | --- |
| crates/fullmag-fdm-demag/src/newell/mixed_single_layer.rs | compute_single_layer_mixed_newell_kernels | Fold the requested finite replica range into the mixed-boundary tensor. |
| crates/fullmag-fdm-demag/src/newell.rs | try_compute_periodic_xy_newell_kernels | Fold the centred rectangular image sum into the standard padded XY grid. |
| crates/fullmag-engine/src/fdm/cpu/fft.rs | one_layer_xy_periodic_images_preserve_tensor_reciprocity | Check one-layer XY padding, tensor parity and Nyquist lags. |
| crates/fullmag-engine/src/fdm/cpu/fft.rs | one_layer_xy_periodic_images_match_uniform_film_cell_average | Check the folded normal field against an independent cell-volume average. |
| crates/fullmag-engine/src/fdm/cpu/fft.rs | one_layer_xy_periodic_images_report_unsupported_cpu_geometry | Check that invalid geometry returns an error from a CPU field observation. |
| crates/fullmag-fdm-demag/src/newell.rs | point_dipole_pair_tensor | Evaluate the distant equal-cell tensor with its point-dipole limit. |
| crates/fullmag-engine/src/fdm/cpu/fft.rs | one_layer_periodic_images_preserve_demag_tensor_at_long_lags | Check the distant diagonal and off-diagonal tensor terms. |
| crates/fullmag-ir/src/execution.rs | mixed_lateral_periodic_workspace_uses_one_open_z_plane | Check the resolved one-plane layout and workspace bytes for a single periodic lateral axis. |
| crates/fullmag-engine/src/fdm/cpu/fft.rs | mixed_single_layer_convolution_matches_legacy_zero_padding | Compare CPU demagnetization from the one-plane and doubled layouts for both lateral orientations. |
| crates/fullmag-runner/src/fdm/gpu/cuda/native.rs | native_fdm_periodic_truncated_demag_matches_cpu_reference_when_cuda_is_available | Require device FFT shape, field and energy parity with CPU for the supported lateral layouts. |
| packages/fullmag-py/src/fullmag/model/problem.py | class FdmPbc | Normalize axes and author the finite truncated image count. |
| crates/fullmag-ir/src/execution.rs | resolve_periodic_images | Resolve explicit/default replica counts for the solver. |
