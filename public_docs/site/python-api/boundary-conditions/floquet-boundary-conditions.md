---
title: Floquet Boundary Conditions
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-11-26
reviewed_revision: 752450f8d259ab97c76c36fe666d5474b02abe9a
---

(public-docs-python-api-boundary-conditions-floquet-boundary-conditions)=
# Floquet boundary conditions

(python-api-boundary-conditions-floquet-boundary-conditions-problem-statement)=
## 1. Physical problem and solver family

Use `fm.FloquetBC` when a wave gains a phase as it crosses a periodic
cell. At $k=0$ the two faces have the same phase. At finite $k$ the phase
depends on the wave vector and the translation between the faces.

In {doc}`an eigenmode calculation <../studies/eigenmodes>` this phase
lets you follow a mode along a path in reciprocal space. For the
stability of a periodic orbit in **time**, see
{doc}`../studies/nonlinear-orbits`.

(python-api-boundary-conditions-floquet-boundary-conditions-governing-equations)=
## 2. Governing equations

Across any master/slave boundary pair $(\partial\Omega_-, \partial\Omega_+)$ separated by lattice translation vector $\Delta\mathbf{r} = \mathbf{r}_+ - \mathbf{r}_-$, the Bloch-periodic boundary condition under the canonical `exp_minus_i_k_dot_delta_r` convention enforces:

```{math}
:label: eq-floquet-bloch

\delta\mathbf{m}(\mathbf{r}_- + \Delta\mathbf{r}) = \mathrm{e}^{-\mathrm{i}\,\mathbf{k}\cdot\Delta\mathbf{r}}\,\delta\mathbf{m}(\mathbf{r}_-), \qquad \delta\phi(\mathbf{r}_- + \Delta\mathbf{r}) = \mathrm{e}^{-\mathrm{i}\,\mathbf{k}\cdot\Delta\mathbf{r}}\,\delta\phi(\mathbf{r}_-)
```

In the real-split two-component tangent-plane and Poisson-airbox representation $(\Re,\Im)$, the complex phase factor $\mathrm{e}^{-\mathrm{i}\theta}$ with $\theta = \mathbf{k}\cdot\Delta\mathbf{r}$ acts as an orthogonal $2\times 2$ rotation matrix mixing the real and imaginary sub-blocks (`real_imag_mixing = true`):

```{math}
:label: eq-floquet-real-split

\begin{bmatrix} \Re\,\delta u(\mathbf{r}_+) \\ \Im\,\delta u(\mathbf{r}_+) \end{bmatrix} = \begin{bmatrix} \cos(\mathbf{k}\cdot\Delta\mathbf{r}) & \sin(\mathbf{k}\cdot\Delta\mathbf{r}) \\ -\sin(\mathbf{k}\cdot\Delta\mathbf{r}) & \cos(\mathbf{k}\cdot\Delta\mathbf{r}) \end{bmatrix} \begin{bmatrix} \Re\,\delta u(\mathbf{r}_-) \\ \Im\,\delta u(\mathbf{r}_-) \end{bmatrix}
```

When the wave-vector norm satisfies the planner $\Gamma$-point threshold $\|\mathbf{k}\|_2 \le \varepsilon_\Gamma = 10^{-12}\,\mathrm{rad\,m^{-1}}$, the off-diagonal $\sin(\mathbf{k}\cdot\Delta\mathbf{r})$ terms vanish and the constraint reduces to zero-phase periodicity.

(python-api-boundary-conditions-floquet-boundary-conditions-symbols-and-si-units)=
## 3. Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---|
| $\delta\mathbf{m}$ | complex dynamic magnetization amplitude | $\mathrm{1}$ |
| $\delta\phi$ | complex dynamic magnetostatic scalar potential amplitude | $\mathrm{A}$ |
| $\delta u$ | generic complex dynamic field component ($\delta\mathbf{m}$ or $\delta\phi$) | $\mathrm{1}$ |
| $\mathbf{r}_-$ | master boundary coordinate | $\mathrm{m}$ |
| $\mathbf{r}_+$ | slave boundary coordinate | $\mathrm{m}$ |
| $\Delta\mathbf{r}$ | periodic lattice translation vector $\mathbf{r}_+ - \mathbf{r}_-$ | $\mathrm{m}$ |
| $\mathbf{k}$ | Bloch wave vector | $\mathrm{rad\,m^{-1}}$ |
| $\theta$ | Bloch phase angle $\mathbf{k}\cdot\Delta\mathbf{r}$ across the boundary pair | $\mathrm{rad}$ |
| $\varepsilon_\Gamma$ | planner $\Gamma$-point classification threshold ($10^{-12}$) | $\mathrm{rad\,m^{-1}}$ |

(python-api-boundary-conditions-floquet-boundary-conditions-assumptions-and-validity)=
## 4. Assumptions, boundary meaning, and validity limits

| Choice | Mathematical meaning | What it does not mean |
|---|---|---|
| `fm.FloquetBC(pair_ids=("x_faces",))` | Enforces Bloch phase twist $\mathrm{e}^{-\mathrm{i}\,\mathbf{k}\cdot\Delta\mathbf{r}}$ on paired boundaries in the 3D unit-cell formulation (`PeriodicPhasePolicyIR::BlochPhase`). | Does not eliminate the propagation axis into a 2D cross-section mesh (use `waveguide_2p5d` for 2.5D translationally invariant waveguides). |
| `phase_convention="exp_minus_i_k_dot_delta_r"` | Uses $\psi(\mathbf{r}+\Delta\mathbf{r}) = \mathrm{e}^{-\mathrm{i}\,\mathbf{k}\cdot\Delta\mathbf{r}}\psi(\mathbf{r})$ consistent with $\mathrm{e}^{\mathrm{i}(\omega t - \mathbf{k}\cdot\mathbf{r})}$. | Does not flip the sign of $\omega$ without corresponding adjustment in the real-split operator. |
| `magnetostatic_bc="floquet_airbox"` | Applies the same Bloch phase constraint (`MagnetostaticPotentialDynamic`) on the shared magnetostatic airbox lateral faces. | Does not apply open Dirichlet or Robin truncation on the periodic lateral faces (whereas modal-only `magnetostatic_bc="open_airbox_k0"` requires `spin_wave_bc="free"`, $\mathbf{k}=\mathbf{0}$, and `damping_policy="ignore"`). |

(python-api-boundary-conditions-floquet-boundary-conditions-python-api)=
## 5. Python API and complete parameter reference

### Constructor signature

```text
fm.FloquetBC(
    pair_ids,
    phase_convention="exp_minus_i_k_dot_delta_r",
)
```

### Example with a periodic cell

This exchange-only example uses `x_faces`, the pair created by
`study.pbc(x=True)`. With a 50 nm period, the zone boundary is
$\pi/(50\,\mathrm{nm})$ along $x$. To include the dynamic demagnetizing
field, see the {doc}`periodic film example <../studies/eigenmodes>`.

```python
# %% Periodic cell
import math
import fullmag as fm

study = fm.study("unit_cell_floquet_dispersion")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="auto", size=(50e-9, 50e-9, 50e-9))
study.universe.mesh(maximum_element_size=25e-9)
cell = study.geometry(fm.Box(50e-9, 20e-9, 10e-9), name="strip")
cell.Ms = 800e3
cell.Aex = 13e-12
cell.alpha = 0.01
cell.m = fm.texture.uniform(1, 0, 0)
cell.mesh(maximum_element_size=5e-9, order=1)
study.pbc(x=True)
study.build_domain_mesh()
study.exchange()
study.b_ext(0.05, 0.0, 0.0)

# %% From the centre to the edge of the Brillouin zone
floquet_bc = fm.FloquetBC(["x_faces"])
study.save("spectrum")
study.save("dispersion")
study.stages.add_eigenmodes(
    stage_id="floquet_bands",
    equilibrium_source="provided",
    count=2,
    operator="full_2x2",
    include_demag=False,
    k_sampling=fm.KPath(
        points=[
            fm.KPoint("Gamma", (0.0, 0.0, 0.0)),
            fm.KPoint("X", (math.pi / 50e-9, 0.0, 0.0)),
        ],
        samples_per_segment=[8],
    ),
    bc=floquet_bc,
)
```

### Parameter reference

| Python name | Type | Default | SI unit | Validation | Meaning | FEM/FDM CPU/GPU support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `pair_ids` | `Sequence[str]` | `required` | $1$ | non-empty sequence; IDs non-empty | boundary pairs carrying the Bloch phase | FEM CPU/GPU: implemented/partial; FDM CPU/GPU: IR only (fails closed at planning) | `pair_ids` |
| `phase_convention` | `str` | `exp_minus_i_k_dot_delta_r` | $1$ | non-empty string | phase sign convention | FEM CPU/GPU: implemented/partial; FDM CPU/GPU: IR only (fails closed at planning) | `phase_convention` |

(python-api-boundary-conditions-floquet-boundary-conditions-problem-ir)=
## 6. ProblemIR, normalization, and provenance

`floquet_bc.to_ir()` gives the `spin_wave_bc` block. The FEM planner
uses it to assemble constraints for each wave vector. The excerpt below
shows the magnetic constraint at X. With `floquet_airbox`, the dynamic
scalar potential has a matching phase constraint.

```json
{
  "spin_wave_bc": {
    "kind": "floquet",
    "pair_ids": ["x_faces"],
    "phase_convention": "exp_minus_i_k_dot_delta_r"
  },
  "periodic_constraint_sets": [
    {
      "unknown_family": "magnetization_dynamic",
      "domain_scope": "magnetic_domain",
      "pair_ids": ["x_faces"],
      "phase_policy": {
        "kind": "bloch_phase",
        "phase_convention": "exp_minus_i_k_dot_delta_r",
        "k_vector_rad_per_m": [62831853.07, 0.0, 0.0],
        "real_imag_mixing": true
      }
    }
  ]
}
```

(python-api-boundary-conditions-floquet-boundary-conditions-round-trip-and-failure-semantics)=
## 7. Round-trip and failure semantics

| Check | What to look for |
|---|---|
| Requested intent | Check `pair_ids` and the phase convention in `spin_wave_bc`. |
| Resolved execution | The plan pairs mesh nodes and applies the phase for each wave vector. |
| Validation errors | Provide at least one pair ID and a nonempty phase convention. |
| Unsupported combinations | Use FEM for Bloch eigenmodes or frequency response. FDM cannot apply these complex constraints. |

With several periodic directions, a closed loop across face pairs must
return to the starting phase. The frequency-response planner checks these
loops in `frequency_response_phase_loop_diagnostics`.

(python-api-boundary-conditions-floquet-boundary-conditions-discrete-realization)=
## 8. Discrete realization and execution sequence

### 8.1 Constraint assembly

For each paired master/slave node set on `pair_ids`, the backend constructs the complex Bloch phase constraint $\mathrm{e}^{-\mathrm{i}\,\mathbf{k}\cdot\Delta\mathbf{r}}$ and eliminates slave degrees of freedom into master degrees of freedom via the $2\times 2$ real-split orthogonal rotation block.

### 8.2 FEM CPU

FEM CPU applies the real-split Bloch constraint to both the tangent-plane magnetic subspace and (when `magnetostatic_bc="floquet_airbox"`) the $H^1(\Omega_{\mathrm{ms}})$ scalar potential space for modal and frequency-response stages.

### 8.3 Device support

| Solver | Device | What you can calculate |
|---|---|---|
| FEM | CPU | Bloch eigenmodes and frequency response with matched periodic faces. |
| FEM | GPU | `cuDSS` eigensolves with `floquet_airbox` at one nonzero vector or on a path containing a nonzero vector. Use strict mode, P1 elements, double precision, `full_2x2` and a nearest-frequency or window target. |
| FDM | CPU | Complex Bloch constraints are unavailable. |
| FDM | GPU | Complex Bloch constraints are unavailable. |

See the {doc}`tested GPU cases <../../validation/qualification-status>`.
The driven {doc}`Floquet response <../../numerical-methods/frequency-domain/floquet-response>`
has its own device limits.

(python-api-boundary-conditions-floquet-boundary-conditions-implementation-mapping)=
## 9. Implementation mapping

- Python DSL class: `packages/fullmag-py/src/fullmag/model/study.py` (`class FloquetBC`).
- IR types: `crates/fullmag-ir/src/execution.rs` (`SpinWaveBoundaryConditionIR`), `crates/fullmag-ir/src/plan.rs` (`PeriodicPhasePolicyIR`, `PeriodicConstraintSetIR`).
- Planner constraint lowering: `crates/fullmag-plan/src/fem.rs` (`frequency_response_periodic_constraint_sets`).

(python-api-boundary-conditions-floquet-boundary-conditions-validation)=
## 10. Validation and qualification

| Validation layer | Required check | Evidence required |
|---|---|---|
| Python $\to$ IR serialization | `test_eigenmodes_serializes_floquet_pair_ids` | Verifies `fm.FloquetBC` lowers to `kind="floquet"` with `pair_ids` and `phase_convention`. |
| Planner constraint lowering | `PeriodicConstraintSetIR` verification | Confirms `BlochPhase` with `real_imag_mixing = true` is emitted for both magnetic and magnetostatic domains. |

(python-api-boundary-conditions-floquet-boundary-conditions-limitations)=
## 11. Limitations and failure modes

- Requiring `fm.FloquetBC` without paired periodic mesh faces on the specified `pair_ids` fails during mesh/planner constraint validation.
- Using `fm.FloquetBC` without a wave-vector specification (`k_sampling` or `k_vector`) leaves the Bloch phase vector unresolved in frequency-response or modal stages.
- FDM CPU and FDM GPU lanes do not implement Bloch/Floquet modal or frequency-response operators and fail closed at planning.

(python-api-boundary-conditions-floquet-boundary-conditions-scientific-bibliography)=
## 12. Scientific bibliography

- F. Bloch, *Über die Quantenmechanik der Elektronen in Kristallgittern*, Z. Physik **52**, 555–600 (1929), DOI: [10.1007/BF01339455](https://doi.org/10.1007/BF01339455).
- M. Krawczyk and D. Grundler, *Review and prospects of magnonic crystals and devices with reprogrammable band structure*, J. Phys.: Condens. Matter **26**, 123202 (2014), DOI: [10.1088/0953-8984/26/12/123202](https://doi.org/10.1088/0953-8984/26/12/123202).

(python-api-boundary-conditions-floquet-boundary-conditions-source-code-index)=
## 13. Source-code index

| Source path | Symbol | Responsibility |
|---|---|---|
| [`packages/fullmag-py/src/fullmag/model/study.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/study.py#L675) | `class FloquetBC` | public constructor and IR lowering for Bloch/Floquet boundary pairs |
| [`crates/fullmag-ir/src/execution.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-ir/src/execution.rs#L544) | `SpinWaveBoundaryConditionIR` | canonical IR enum for spin-wave boundary conditions |
| [`crates/fullmag-ir/src/plan.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-ir/src/plan.rs#L2139) | `PeriodicPhasePolicyIR` | planner IR representation of zero-phase vs Bloch-phase boundary policies |
| [`crates/fullmag-ir/src/plan.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-ir/src/plan.rs#L2155) | `PeriodicConstraintSetIR` | resolved periodic/Floquet constraint set for magnetic and magnetostatic domains |
| [`crates/fullmag-plan/src/fem.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fem.rs#L7542) | `frequency_response_periodic_constraint_sets` | lowers Floquet and periodic boundary conditions into planner constraint sets |
