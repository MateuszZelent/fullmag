---
title: Effective field
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-11-26
reviewed_revision: 752450f8d259ab97c76c36fe666d5474b02abe9a
source_of_truth: backends/fem/cpu/mfem/interactions/effective_field.cpp and backends/fem/gpu/cuda/integrators/rk/rk_effective_field.cu
---

(public-docs-physics-foundations-effective-field)=
(foundation-effective-field-problem-statement)=
# Effective field

The effective field $\mathbf{H}_{\mathrm{eff}}$ combines the field contributions active at a given stage. Its unit is $\mathrm{A\,m^{-1}}$. The physics graph records where each module applies and when it is active. The LLG equation also accepts direct torque rates, which retain their own units and enter the magnetization rate separately.

(foundation-effective-field-governing-equations)=
## Governing equations

```{math}
:label: eq-foundation-effective-field-sum
\mathbf{H}_{\mathrm{eff}}=\sum_{k\in\mathcal{K}_{\mathrm{field}}}\mathbf{H}_k.
```

Each enabled field contribution $\mathbf{H}_k$ adds to the effective field. The set $\mathcal{K}_{\mathrm{field}}$ identifies those contributions at the current stage.

```{math}
:label: eq-foundation-effective-field-variation
\delta E_k[\mathbf{m};\boldsymbol{\eta}]
=-\mu_0\int_{\Omega_m}M_s\,\mathbf{H}_k\cdot\boldsymbol{\eta}\,\mathrm{d}V.
```

The variation $\boldsymbol{\eta}$ is perpendicular to the local magnetization. For a conservative term, the field is defined by the energy change produced by that variation.

```{math}
:label: eq-foundation-effective-field-direct-torque
\left.\frac{\mathrm{d}\mathbf{m}}{\mathrm{d}t}\right|_{\mathrm{total}}
=\left.\frac{\mathrm{d}\mathbf{m}}{\mathrm{d}t}\right|_{\mathrm{LLG}(\mathbf{H}_{\mathrm{eff}})}
+\boldsymbol{\tau}_{\mathrm{direct}}.
```

The first term is the LLG rate due to the effective field. The second is the sum of direct torque rates after conversion to the explicit LLG form. Both terms change the direction of $\mathbf{m}$.

```{figure} /_static/diagrams/effective-field-and-direct-torque-composition.svg
:alt: Three-panel diagram comparing (a) conservative variational derivation from micromagnetic energy functional E_k[m] to H_k and H_eff, (b) non-conservative direct spin torques T_G converted once into tau_direct without pseudo-field injection, and (c) geometric composition on the tangent plane T_m S^2 yielding the total explicit LLG right-hand side.
:width: 100%
:name: fig-effective-field-and-direct-torque-composition
:figclass: fm-physics-figure

Variational effective-field composition versus additive direct spin-torque assembly: **(a)** conservative energy functionals $E_k[\mathbf{m}]$ yield field contributions $\mathbf{H}_k$ summed into $\mathbf{H}_{\mathrm{eff}}$ (`compute_effective_fields_for_magnetization` on FEM CPU; `gpu_rk_accumulate_effective_field` on FEM GPU); **(b)** current-driven spin torques enter solely via a single Gilbert-to-explicit transform $\boldsymbol{\tau}_{\mathrm{direct}} = (\mathbf{T}_G + \alpha\,\mathbf{m}\times\mathbf{T}_G)/(1+\alpha^2)$; **(c)** both vectors compose additively in the tangent plane $T_{\mathbf{m}}\mathbb{S}^2$ (`llg_rhs_aos` / `fullmag_cuda_llg_rhs_fused`) so $\mathbf{m}\cdot\partial_t\mathbf{m}=0$ (Brown 1963; Abert 2019, [arXiv:1810.12365](https://arxiv.org/abs/1810.12365)).
```

(foundation-effective-field-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---:|
| $\mathbf{H}_{\mathrm{eff}}$ | composed field-form effective field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf{H}_k$ | field contribution of interaction k | $\mathrm{A\,m^{-1}}$ |
| $\mathcal{K}_{\mathrm{field}}$ | enabled field-form interaction set | $1$ |
| $\boldsymbol{\tau}_{\mathrm{direct}}$ | direct RHS torque | $\mathrm{s^{-1}}$ |
| $\mathbf{m}$ | reduced magnetization | $1$ |
| $\mu_0$ | vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\boldsymbol{\eta}$ | tangent variation | $1$ |
| $\Omega_m$ | magnetic domain | $\mathrm{m^3}$ |

(foundation-effective-field-assumptions-and-validity)=
## Assumptions and validity

Each interaction owns its sign, target scope (`PhysicsScope`), stage activation
(`PhysicsActivation`), and energy convention. The variational identity is evaluated on magnetic
degrees of freedom. FEM and FDM can differ in quadrature, mass projection, boundary treatment,
precision, and memory placement.

(foundation-effective-field-python-api)=
## Python API

Canonical interaction pages own term constructors. This stage-first capture shows the public
execution boundary without inventing a top-level problem constructor.

```python
# %%
import fullmag as fm
from fullmag.model.energy import Exchange, Zeeman

nm = 1.0e-9
study = fm.study("effective_field_reference")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(cell_size=(2 * nm, 2 * nm, 2 * nm))
body = study.geometry(fm.Box(40 * nm, 20 * nm, 4 * nm), name="film")
body.Ms = 800.0e3
body.Aex = 13.0e-12
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
exchange_ir = Exchange().to_ir()
zeeman_ir = Zeeman(B=(0.0, 0.0, 1.0e-3)).to_ir()
study.stages.add_relax(stage_id="equilibrium", dt=5.0e-13, max_steps=1)
```

`Exchange` has no constructor parameters. `Zeeman.B` is a three-component finite induction
vector at the Python boundary.

| Python entry point | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `Zeeman.B` | `Sequence[float]` | required | $\mathrm{T}$ | exactly three finite components | external induction vector | FDM/FEM authoring; executable lane is planner-gated | `energy_terms[].B` |

(foundation-effective-field-problem-ir)=
## ProblemIR

`Exchange.to_ir()` and `Zeeman.to_ir()` produce typed energy-term fragments. A complete
`ProblemIR` additionally contains geometry, materials, magnets, `PhysicsGraph` scope/activation
records, study stages, and backend policy; lowering creates that complete object.

(foundation-effective-field-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

Requested intent preserves field source, module scope, activation schedule, and target. Resolved execution records realization, precision, and device. Validation errors reject malformed vectors or incompatible terms. Unsupported combinations fail closed and are not converted to another field path.

(foundation-effective-field-discrete-realization)=
## Discrete realization

| Solver | Device | Composition owner | Status and acceleration notes |
|---|---|---|---|
| FDM | CPU | cell fields and CPU dispatch | partial; numerical qualification is interaction-specific |
| FDM | GPU | device buffers and CUDA dispatch | partial; FP64 RK45 fuses local prescribed spin torques into the stage kernel (see {ref}`numerical-methods-performance-fdm-core` and {ref}`numerical-methods-performance-fdm-transport`) |
| FEM | CPU | `compute_effective_fields_for_magnetization` | partial; weak/discrete details are interaction-specific |
| FEM | GPU | `gpu_rk_accumulate_effective_field` | partial; fuses up to 9 active field contributions into a single device launch (`fullmag_cuda_accumulate_heff_fused_xyz`, collapsing up to $28\to 1$ kernel launches for $17.5\times$ micro-speedup with `max_rel(H_eff) = 1.65e-15`; see {ref}`numerical-methods-performance-fem-gpu-kernels`) |

(foundation-effective-field-implementation-mapping)=
## Implementation mapping

Python energy objects and `PhysicsGraph` own authoring, module scope/activation, and `to_ir()`
serialization. FEM CPU and FEM GPU have separate effective-field composition functions; LLG
kernels consume the composed field.

(foundation-effective-field-validation)=
## Validation

The stage-first Python example is verified against the repository authoring API. On FEM GPU, the
fused short-range effective-field path is validated on RTX 4080 SUPER across 50 RK4 steps with
all local terms enabled simultaneously (`max_rel(H_eff) = 1.65e-15`, `max_rel(m) = 4.53e-16` vs.
the unfused baseline). Field-energy derivative consistency tests and executed GPU parity remain
interaction-specific.

(foundation-effective-field-limitations)=
## Limitations

This overview does not claim every interaction is executable on every lane. Direct torque
equations and qualification evidence remain on canonical interaction pages.

(foundation-effective-field-scientific-bibliography)=
## Scientific bibliography

1. W. F. Brown Jr., *Micromagnetics*, Interscience Publishers (Wiley), New York, 1963. [WorldCat record](https://search.worldcat.org/title/536451).
2. C. Abert, "Micromagnetics and spintronics: models and numerical methods," *The European Physical Journal B* **92**(6), 120 (2019). [doi:10.1140/epjb/e2019-90599-6](https://doi.org/10.1140/epjb/e2019-90599-6) · [Open Access (CC-BY PDF)](https://link.springer.com/content/pdf/10.1140/epjb/e2019-90599-6.pdf) · [arXiv:1810.12365](https://arxiv.org/abs/1810.12365).
3. C. Abert, F. Bruckner, A. Voronov, M. Lang, S. A. Pathak, S. Holt, R. Kraft, R. Allayarov, P. Flauger, S. Koraltan, T. Schrefl, A. Chumak, H. Fangohr, and D. Suess, "NeuralMag: an open-source nodal finite-difference code for inverse micromagnetics," *npj Computational Materials* **11**(1), 193 (2025). [doi:10.1038/s41524-025-01688-1](https://doi.org/10.1038/s41524-025-01688-1) · [Open Access (CC-BY PDF)](https://www.nature.com/articles/s41524-025-01688-1.pdf) · [arXiv:2411.11725](https://arxiv.org/abs/2411.11725).

(foundation-effective-field-source-code-index)=
## Source-code index

| Claim | Repository path | Stable symbol | Responsibility | Lane | Evidence status |
|---|---|---|---|---|---|
| Python exchange authoring | [`packages/fullmag-py/src/fullmag/model/energy.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L11) | [`class Exchange`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L11) | serializes exchange term | all authoring lanes | source-backed |
| Python Zeeman authoring | [`packages/fullmag-py/src/fullmag/model/energy.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L198) | [`class Zeeman`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/energy.py#L198) | validates and serializes B | all authoring lanes | source-backed |
| module scope and activation | [`packages/fullmag-py/src/fullmag/model/physics_scope.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/physics_scope.py#L99) | [`class PhysicsGraph`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/physics_scope.py#L99) | owns module scope, activation, and coupling edges | all authoring lanes | source-backed |
| canonical container | [`crates/fullmag-ir/src/lib.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-ir/src/lib.rs#L429) | [`ProblemIR`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-ir/src/lib.rs#L429) | stores energy terms | all lanes | source-backed |
| FEM CPU composition | [`backends/fem/cpu/mfem/interactions/effective_field.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/effective_field.cpp#L68) | [`compute_effective_fields_for_magnetization`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/effective_field.cpp#L68) | composes CPU fields | FEM CPU | source-backed |
| FEM GPU composition | [`backends/fem/gpu/cuda/integrators/rk/rk_effective_field.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_effective_field.cu#L43) | [`gpu_rk_accumulate_effective_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/rk/rk_effective_field.cu#L43) | fused GPU effective-field accumulation | FEM GPU | source-backed |
| FEM CPU RHS | [`backends/fem/cpu/mfem/integrators/llg_rhs.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/integrators/llg_rhs.cpp#L31) | [`llg_rhs_aos`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/integrators/llg_rhs.cpp#L31) | consumes composed field | FEM CPU | source-backed |
| FEM GPU RHS | [`backends/fem/gpu/cuda/integrators/llg/llg_rhs_kernels.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/llg/llg_rhs_kernels.cu#L84) | [`fullmag_cuda_llg_rhs_fused`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/gpu/cuda/integrators/llg/llg_rhs_kernels.cu#L84) | consumes composed field | FEM GPU | source-backed |
