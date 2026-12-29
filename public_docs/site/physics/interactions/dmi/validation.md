---
title: DMI validation
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/physics/0404-interfacial-dmi.md
---

(public-docs-physics-interactions-dmi-validation)=
# DMI validation

This page summarises the validation strategy and current evidence for the Dzyaloshinskii–
Moriya interaction implementation across all solver/device lanes.

(dmi-validation-problem-statement)=
## Physical problem

Validation must test the implemented energy, effective field, natural boundary behavior,
and planner legality separately. A green constructor test is not a numerical qualification.

(dmi-validation-governing-equations)=
## Governing equations used by validation

The interfacial and bulk energy densities are evaluated with the same sign conventions as
their canonical owners:

```{math}
:label: eq-dmi-validation-interfacial-energy
w_{\mathrm i}=D\left[m_n\nabla\cdot\mathbf m-\mathbf m\cdot\nabla m_n\right],
\qquad
m_n=\mathbf m\cdot\hat{\mathbf n}.
```

For the fixed interface normal, $m_n$ is the magnetization component along that normal. The density changes sign when the chirality or $D$ is reversed.

```{math}
:label: eq-dmi-validation-bulk-energy
w_{\mathrm b}=D\,\mathbf m\cdot(\nabla\times\mathbf m).
```

The bulk density measures the component of the magnetization along its curl. Tests must use the same sign convention as the bulk DMI model.

```{figure} /_static/diagrams/dmi-three-variants-chirality.svg
:alt: Three-panel DMI comparison across interfacial DMI, isotropic bulk DMI, and rotated interfacial DMI, summarizing the chiral textures, signs, and planner gates validated across Fullmag lanes.
:width: 100%
:name: fig-dmi-validation-variants-overview
:figclass: fm-physics-figure

The figure's bulk-DMI label records the earlier all-axis periodic FDM restriction.
The current open-face single-grid FP64 scope is described on {doc}`bulk`.
Overview of Fullmag's three DMI variants and their target chiral textures—1D Néel cycloid and 2D Néel skyrmion (a), 1D Bloch helix and 2D Bloch skyrmion (b), and Göbel 2019 in-plane bimeron (c)—used to structure sign-reversal, derivative, and benchmark validation gates (Rohart & Thiaville 2013; Cortés-Ortuño et al. 2018; Göbel et al. 2019).
```

(dmi-validation-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Definition | SI unit |
|---|---|---:|
| $D$ | DMI coefficient | $\mathrm{J\,m^{-2}}$ |
| $w_{\mathrm i}$ | interfacial DMI energy density | $\mathrm{J\,m^{-3}}$ |
| $w_{\mathrm b}$ | bulk DMI energy density | $\mathrm{J\,m^{-3}}$ |
| $\mathbf m$ | reduced magnetization | $1$ |
| $m_n$ | normal magnetization component | $1$ |
| $\hat{\mathbf n}$ | interface-symmetry normal | $1$ |
| $\nabla$ | spatial differential operator | $\mathrm{m^{-1}}$ |
| $k$ | helical wave number | $\mathrm{m^{-1}}$ |
| $\varepsilon$ | finite-difference perturbation amplitude | $1$ |

(dmi-validation-assumptions-and-validity)=
## Assumptions and validity

Each test must state DMI variant, coefficient sign, normal convention, geometry, mesh/grid,
boundary policy, precision, and solver tolerance. A uniform-state test cannot validate
boundary twist; a sign test cannot validate the absolute energy scale. Device-capable tests
without executed-device identity remain capability evidence, not GPU qualification.

(dmi-validation-python-api)=
## Python API test request

This stage-first example requests an interfacial-DMI calculation from a uniform state. The continuum volume derivatives vanish in the interior. The FDM implementation also applies a chiral correction at open faces, so the example does not establish a zero field there. To test a zero field throughout the grid, use a periodic configuration and check the recorded boundary policy. The Python example alone does not qualify a solver lane.

```python
# %% Imports and units
import fullmag as fm

nm = 1.0e-9

# %% Deterministic FDM reference study
study = fm.study("interfacial_dmi_uniform_zero_test")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(cell_size=(2 * nm, 2 * nm, 2 * nm))

# %% Geometry, material, uniform state, and isolated DMI term
film = study.geometry(
    fm.Box(size=(40 * nm, 40 * nm, 2 * nm), name="film"),
    name="film",
)
film.Ms = 5.8e5
film.Aex = 15.0e-12
film.Dind = 3.0e-3
film.alpha = 0.02
film.m = fm.texture.uniform(0.0, 0.0, 1.0)
study.exchange(enabled=False)
study.demag(enabled=False)
study.solver(integrator="rk4", fix_dt=1.0e-14)

# %% Ordered measurement stage
study.stages.add_run(stage_id="measure_zero_field", until=1.0e-13).autosave(
    fm.StageAutosave(
        table=fm.TableAutosave(
            t_sampl=1.0e-14,
            quantities=["t", "mx", "my", "mz", "e_dmi", "e_total"],
        ),
        fields=[fm.FieldAutosave("H_dmi", every=1.0e-14)],
    )
)
```

The stage-first solver scenarios that execute these terms must use the repository-owned
study/stages pattern. The lowering fixture verifies only canonical normalization, not field output.

(dmi-validation-problem-ir)=
## ProblemIR and provenance

The validation record stores the authored term kind, signed coefficient, and optional normal
before planning. The resolved record stores solver/device/precision, normalized normal,
boundary realization, output quantity, mesh identity, and test artifact identity. The same
test name is not evidence when these resolved values differ.

(dmi-validation-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

Round-trip must preserve interfacial versus bulk DMI and must not erase the sign of $D$.
Validation errors include malformed normals, non-finite coefficients, unsupported FDM
orientation, missing matching output terms, and invalid boundary policies. Unsupported
combinations are rejected before execution; a fallback to another DMI variant invalidates
the test.
Requested intent is recorded before planning. Resolved execution is recorded after planning.
Unsupported combinations are rejected before execution.

(dmi-validation-discrete-realization)=
## Discrete realization

FDM validation compares cell-centered finite differences and boundary stencils. FEM
validation compares weak residuals, surface traces, quadrature energy, and recovered fields.
CPU/GPU comparisons must use equal precision, equal coefficient, equal normal, equal mesh/grid,
and equivalent output location before a tolerance is interpreted.

(dmi-validation-implementation-mapping)=
## Implementation mapping

Python term classes own input lowering, FDM and FEM variants provide separate field paths, and the planner owns output legality and normal restrictions. On FEM GPU, production RK and relaxation stages use the unified preassembled skew-symmetric CSR DMI operator (`dmi_csr_operator.cpp` / `dmi_csr_kernels.cu`) with deadlock-free predicated `cub::BlockReduce` and intermediate RK `energy_out=nullptr` reduction gating; see {ref}`numerical-methods-performance-fem-gpu-demag` and {ref}`numerical-methods-performance-fem-gpu-kernels`. The source-code index below lists the corresponding implementation symbols and test suites.

(dmi-validation-validation)=
## Validation strategy

DMI validation relies on analytic checks, cross-backend comparison, and sign/symmetry
tests. While NIST $\mu\mathrm{MAG}$ does not host an official numbered DMI standard problem,
Cortés-Ortuño *et al.* (2018) established a community standard problem for chiral DMI media,
complemented in Fullmag by the Göbel *et al.* (2019) bimeron reproduction, machine-precision
FEM GPU CSR parity tests, and analytic operator checks:

1. **Zero-field test**: uniform magnetization produces zero DMI field and zero DMI energy.
2. **Sign reversal**: $D \to -D$ reverses the field and energy sign.
3. **Linear profile**: a linear $m_z(x,y)$ profile produces known field values that can
   be verified analytically.
4. **Chiral wall reflection**: reflecting a chiral domain wall changes the DMI energy sign.
5. **Variational consistency**: FEM residual matches the energy finite-difference derivative.
6. **Cross-backend parity**: FDM CPU vs FDM GPU, FEM CPU vs FEM GPU.
7. **Tilted normal**: FEM accepts arbitrary normalised normals; non-$+z$ FDM normals are
   rejected.

## Validation status by lane

| Lane | Evidence class | Current status |
|---|---|---|
| FDM CPU reference | Analytic stencil checks: zero-field, sign reversal, linear profile | Implemented and tested; not freshly executed for this revision |
| FDM GPU FP64 | Fused-kernel parity with CPU reference | Device-capable tests present |
| FDM GPU FP32 | FP64–FP32 Tier B parity | Device-capable tests present |
| FEM CPU MFEM | Residual consistency, energy derivative, tilted normal, `Dind_field` | Source contracts pass; managed runtime tests verified across `tet4`, `prism6`, and `mixed` meshes |
| FEM GPU CUDA | Unified CSR GPU DMI parity (`tet4`, 2D periodic `tet4`, `prism6`, `mixed`) and short-range RK kernel contracts | Qualified on RTX 4080 SUPER (SM `89-real`): `h_rel <= 1.12e-15`, `E_rel <= 4.76e-14` across 15 configs; `compute-sanitizer --tool memcheck` 0 errors |

## Unified CSR GPU DMI and short-range kernel validation (FEM GPU)

On an NVIDIA GeForce RTX 4080 SUPER (SM `89-real`, FP64), the unified preassembled CSR GPU DMI
operator (`build_gpu_dmi_csr_from_mfem` and `fullmag_cuda_dmi_csr_field_energy`, verified by
`fem_cuda_csr_dmi_prism_contract` with `compute-sanitizer --tool memcheck` reporting 0 errors)
achieves machine-precision parity against CPU MFEM across all 15 tested mesh/variant
configurations—`tet4`, 2D periodic `tet4` ($P^{\mathsf T} D P$), `prism6` ($60\times 60\times 2$
and $120\times 120\times 2$), and `mixed` (`prism6 + pyramid5 + tet4`, $30\times 30\times 2$)
for oblique-normal interfacial, rotated interfacial (Göbel), and bulk DMI:

- **Numerical parity vs CPU MFEM**: $h_{\mathrm{rel}} \le 1.12 \times 10^{-15}$ for effective
  fields and $E_{\mathrm{rel}} \le 4.76 \times 10^{-14}$ for integrated energies across all 15
  configurations (including compensated double-double Armijo energy differences `m1 - m0`).
- **Throughput vs CPU MFEM and legacy `tet4` GPU**: `780×–4,812×` faster than CPU MFEM on
  `tet4_32x32x4` (`780×–2,787×`) and `prism6_120x120x2` (`1,953×–4,812×`), and `1.67×–4.80×`
  faster than legacy `tet4` GPU DMI (`1.67×–2.51×` with energy; `3.33×–4.80×` field-only on
  intermediate RK stages).
- **Short-range RK reduction gating and `cub::BlockReduce`**: gating unused intermediate RK
  energy reductions (`energy_out=nullptr`) delivers a `2.54×` speedup (`0.3095 ms` vs `0.7873 ms`)
  and predicated `cub::BlockReduce` yields `2.17×` (`0.3632 ms` vs `0.7873 ms`) on `33,150`
  nodes / `180,000` `tet4`, with 50-step RK4 end-to-end DMI energy parity
  $\Delta E_{\mathrm{dmi}} = 1.62 \times 10^{-15}$.

See {ref}`numerical-methods-performance-fem-gpu-demag` and
{ref}`numerical-methods-performance-fem-gpu-kernels` for the full benchmark tables and
memory-safety gates.

## Rotated interfacial DMI: Göbel 2019 bimeron

The dedicated {doc}`rotated-interfacial` page records a paper-based thin-film
reproduction with $D=3\,\mathrm{mJ\,m^{-2}}$. The stored strict FDM CUDA FP64
report was produced before the verifier gained its current 19 gates: it
historically passed 15/15, preserved $\lvert Q\rvert>0.999$ through a 100 ps zero-current
hold, retained two opposite-sign $m_z$ cores, and decreased the total energy.
Until the run is repeated with the current verifier, this historical evidence
is **NOT VERIFIED** for the current 19-gate contract, including the minimum
20 ps relaxation duration. Its execution receipt
identifies an NVIDIA GeForce RTX 4080 SUPER, device operator mask 159/159, and
zero fallback; those fields do not replace a fresh verification. The
corresponding FDM CPU and FEM bimeron runtimes remain **not verified**.

## Interfacial DMI tests

The key analytic checks for interfacial DMI:

1. **Uniform $\mathbf{m}$**: for any constant $\mathbf{m}$, all spatial derivatives vanish,
   so $\mathbf{H}_{\mathrm{DMI}}=\mathbf{0}$ and $E_{\mathrm{DMI}}=0$. Violations indicate
   stencil boundary errors or quadrature contamination.

2. **Sign of $D$**: reversing $D$ must reverse the effective field direction and the energy
   sign for any non-uniform state.

3. **Linear $m_z$ gradient**: for $\mathbf{m}=(0,0,1)$ with a small $m_z(x)$ perturbation,
   the FDM and FEM fields must agree in sign and magnitude (up to discretization error).

4. **FEM residual derivative**: the FEM weak residual $R_{\mathrm{DMI}}(\mathbf{m};\mathbf{v})$
   must agree with the finite-difference approximation
   $[E(\mathbf{m}+\varepsilon\mathbf{v})-E(\mathbf{m}-\varepsilon\mathbf{v})]/(2\varepsilon)$
   to within quadrature tolerance.

## Bulk DMI tests

Bulk DMI tests follow the same structure with the appropriate energy density
$w_{\mathrm b} = D\,\mathbf{m}\cdot(\nabla\times\mathbf{m})$:

1. **Uniform $\mathbf{m}$**: zero curl and energy. The field vanishes on a periodic grid;
   open faces retain the exchange-coupled DMI correction.
2. **Transverse Bloch helix**: for the transverse Bloch helix propagating along $x$,
   $\mathbf{m}(x)=(0,\sin kx,\cos kx)$, the curl satisfies
   $\nabla\times\mathbf{m}=(0,+k\sin kx,+k\cos kx)=+k\mathbf{m}$, giving uniform bulk DMI energy
   density $w_{\mathrm b}=+Dk$ and analytic effective field
   $\mathbf{H}_{\mathrm b}=-\frac{2Dk}{\mu_0 M_s}\mathbf{m}$ in the bulk or on a
   compatible periodic grid. (By contrast, a cycloidal texture
   with $\mathbf{m}$ rotating in the plane containing the propagation vector, such as
   $(\cos kx,\sin kx,0)$, has $\nabla\times\mathbf{m}=(0,0,k\cos kx)\perp\mathbf{m}$ and zero
   bulk DMI density.)
3. **Sign reversal**: $D\to -D$ reverses chirality preference.

(dmi-validation-limitations)=
## Limitations and known gaps

- No µMAG-style standard problem exists for DMI validation; the Göbel case is
  a paper reproduction with an explicit Fullmag acceptance contract.
- Executed-device identity is captured for the FEM GPU unified CSR DMI suite (`tet4`, 2D periodic
  `tet4`, `prism6`, `mixed`) and the historical rotated-DMI Göbel FDM FP64 case, but not
  retroactively for every conventional FDM interfacial or bulk DMI test.
- Cross-solver (FDM vs FEM) quantitative convergence comparison for chiral domain walls and
  skyrmions has not been published.

(dmi-validation-scientific-bibliography)=
## Scientific bibliography

1. S. Rohart and A. Thiaville, “Skyrmion confinement in ultrathin film nanostructures in the presence of Dzyaloshinskii-Moriya interaction,” *Physical Review B* **88**(18), 184422 (2013). [doi:10.1103/PhysRevB.88.184422](https://doi.org/10.1103/PhysRevB.88.184422) | [arXiv:1310.0666](https://arxiv.org/abs/1310.0666).
2. D. Cortés-Ortuño, M. Beg, V. Nehruji, L. Breth, R. Pepper, T. Kluyver, G. Downing, T. Hesjedal, P. Hatton, T. Lancaster, R. Hertel, O. Hovorka, and H. Fangohr, “Proposal for a micromagnetic standard problem for materials with Dzyaloshinskii–Moriya interaction,” *New Journal of Physics* **20**(11), 113015 (2018). [doi:10.1088/1367-2630/aaea1c](https://doi.org/10.1088/1367-2630/aaea1c) | [Open-access PDF (CC-BY)](https://iopscience.iop.org/article/10.1088/1367-2630/aaea1c/pdf) | [arXiv:1803.11174](https://arxiv.org/abs/1803.11174).
3. B. Göbel, A. Mook, J. Henk, I. Mertig, and O. A. Tretiakov, “Magnetic bimerons as skyrmion analogues in in-plane magnets,” *Physical Review B* **99**(6), 060407(R) (2019). [doi:10.1103/PhysRevB.99.060407](https://doi.org/10.1103/PhysRevB.99.060407) | [arXiv:1811.07068](https://arxiv.org/abs/1811.07068).

(dmi-validation-source-code-index)=
## Source-code index

| Claim | Repository path | Stable symbol | Responsibility | Lane |
|---|---|---|---|---|
| Interfacial API | [`packages/fullmag-py/src/fullmag/model/energy.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L128) | [`class InterfacialDMI`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L128) | coefficient and normal lowering | Python |
| Bulk API | [`packages/fullmag-py/src/fullmag/model/energy.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L187) | [`class BulkDMI`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L187) | coefficient lowering | Python |
| Rotated API | [`packages/fullmag-py/src/fullmag/model/energy.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L150) | [`class RotatedInterfacialDMI`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L150) | coefficient lowering | Python |
| Interfacial FEM field | [`backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp#L30) | [`compute_interfacial_dmi_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp#L30) | FEM residual/field | FEM CPU |
| Bulk FEM field | [`backends/fem/cpu/mfem/interactions/dmi_bulk.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/dmi_bulk.cpp#L28) | [`compute_bulk_dmi_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/dmi_bulk.cpp#L28) | FEM residual/field | FEM CPU |
| Unified CSR DMI assembler | [`backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp#L138) | [`build_gpu_dmi_csr_from_mfem`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp#L138) | skew-symmetric edge-vector CSR assembly across `tet4`/`prism6`/`mixed`/periodic | FEM GPU |
| Unified CSR DMI CUDA kernel | [`backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu#L331) | [`fullmag_cuda_dmi_csr_field_energy`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu#L331) | row-wise SpMV, `cub::BlockReduce`, and `energy_out=nullptr` RK gating | FEM GPU |
| Legacy `tet4` GPU oracle | [`backends/fem/gpu/cuda/interactions/dmi/dmi_kernels.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_kernels.cu#L502) | [`fullmag_cuda_dmi_field_energy`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/interactions/dmi/dmi_kernels.cu#L502) | standalone `tet4` oracle CUDA field and predicated `cub::BlockReduce` energy | FEM GPU |
| CSR GPU DMI contract suite | [`backends/fem/tests/cuda_csr_dmi_prism_contract.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/tests/cuda_csr_dmi_prism_contract.cpp#L181) | [`make_multilayer_prism6_mesh`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/tests/cuda_csr_dmi_prism_contract.cpp#L181) | 15-config `tet4`/`prism6`/`mixed`/periodic CPU-vs-GPU parity contract | FEM GPU |
| Göbel scenario | [`tests/standard_problems/bimeron/goebel_2019/scenario_fdm.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/standard_problems/bimeron/goebel_2019/scenario_fdm.py#L29) | [`study`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/standard_problems/bimeron/goebel_2019/scenario_fdm.py#L29) | canonical thin-film reproduction | FDM GPU |
| Göbel verifier | [`tests/standard_problems/bimeron/goebel_2019/verify.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/standard_problems/bimeron/goebel_2019/verify.py#L344) | [`verify_bundle`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/tests/standard_problems/bimeron/goebel_2019/verify.py#L344) | topology, energy, and device-receipt gates | FDM GPU |
