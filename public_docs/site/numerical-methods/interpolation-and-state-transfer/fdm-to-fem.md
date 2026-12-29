---
title: FDM To FEM
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-11-26
reviewed_revision: 752450f8d259ab97c76c36fe666d5474b02abe9a
---

(public-docs-numerical-methods-interpolation-and-state-transfer-fdm-to-fem)=
# FDM → FEM state transfer

(numerical-methods-fdm-to-fem-problem-statement)=
## Scope and purpose

This page describes how to sample cell-centred FDM magnetization at FEM nodes using trilinear interpolation. The CLI currently rejects FDM-to-FEM continuation. The interpolation formula describes the mathematical method; it does not establish a working runtime path.

(numerical-methods-fdm-to-fem-governing-equations)=
## Scientific and numerical model

For a target FEM interpolation point $\mathbf x$ with local fractional cell coordinates
$(\xi, \eta, \zeta) \in [0, 1]^3$ relative to the surrounding eight source cell centres, trilinear
interpolation with weights $w_{abc}$ evaluates

```{math}
:label: eq-numerical-fdm-to-fem-trilinear
\mathbf m_{\mathrm{FEM}}(\mathbf x)=
\sum_{a,b,c\in\{0,1\}}w_{abc}(\mathbf x)\mathbf m_{abc},
\qquad
\sum_{a,b,c}w_{abc}=1.
```

The indices $a,b,c$ select one of the eight surrounding cell centres. The weights give a weighted average, so they reproduce a constant field. A nonzero interpolated vector can be divided by its length to put it on the unit sphere $\mathbb{S}^2$. This changes the average and becomes sensitive to roundoff when the vector is nearly zero.

(numerical-methods-fdm-to-fem-symbols-and-si-units)=
### Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---|
| $\mathbf x$ | target FEM point | $\mathrm{m}$ |
| $\mathbf m_{abc}$ | source FDM corner-cell magnetization | $1$ |
| $w_{abc}$ | trilinear interpolation weight | $1$ |
| $\mathbf m_{\mathrm{FEM}}$ | transferred FEM magnetization | $1$ |

(numerical-methods-fdm-to-fem-assumptions-and-validity)=
### Assumptions and validity

- The source FDM grid origin, cell size, and dimensions are mandatory provenance metadata; omitting
  them fails validation.
- Target FEM points outside the source grid coverage require an explicit fallback or failure policy;
  extrapolation is never substituted silently for interpolation.
- This operation transfers only magnetization state, never FEM scalar potentials, stiffness
  matrices, or effective-field snapshots; all derived fields are rebuilt on the target backend.

(numerical-methods-fdm-to-fem-discrete-realization)=
### Discrete realization by lane

| Solver | Device | Status | Realization |
|---|---|---|---|
| FDM | CPU | `unsupported` | The CLI rejects FDM-to-FEM continuation. |
| FDM | GPU | `unsupported` | The same rejection applies to an FDM source state. |
| FEM | CPU | `unsupported` | No CLI route initializes the FEM target from an FDM state. |
| FEM | GPU | `unsupported` | No CLI route initializes the FEM target from an FDM state. |

(numerical-methods-fdm-to-fem-implementation-mapping)=
### Implementation mapping

The CLI dispatcher `resample_continuation_if_cross_backend` rejects this direction. The engine function `transfer_vector_field` interpolates between two FEM meshes and does not implement FDM-to-FEM transfer. The source-code index lists both boundaries.

(numerical-methods-fdm-to-fem-problem-ir)=
## Parameters

There is no public constructor for this transfer. A future implementation would need the source grid metadata, target mesh identity, coverage policy, and normalization policy. The current CLI rejects the transition before it can record transfer results.

| Python parameter | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `FDM → FEM continuation` | unsupported runtime operation | unavailable | $1$ | CLI rejects this direction | would evaluate FDM state on FEM target | unsupported | no transfer result |

(numerical-methods-fdm-to-fem-python-api)=
## Python API

This example configures a target FEM study. It does not transfer an FDM state.

```python
# %% Stage-first target FEM continuation
import fullmag as fm

nm = 1.0e-9
study = fm.study("fem_continuation_target")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(700 * nm, 250 * nm, 250 * nm))
film = study.geometry(fm.Box(size=(500 * nm, 125 * nm, 3 * nm), name="film"), name="film")
film.Ms = 8.0e5
film.Aex = 1.3e-11
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
study.exchange()
study.stages.add_relax(stage_id="continue", algorithm="projected_gradient_bb", tolT=1.0e-6, max_steps=100)
```

### Provenance and `ProblemIR` boundary

The target study’s `ProblemIR` describes its requested physics. A working transfer would also need to record source and target identities, coverage, and normalization statistics. The CLI does not currently produce that FDM-to-FEM record.

## Control Room workflow

The target FEM stage can be authored in Control Room. FDM-to-FEM continuation remains unavailable through the CLI. A target-stage configuration therefore does not produce a transferred state.

(numerical-methods-fdm-to-fem-round-trip-and-failure-semantics)=
## Diagnostics and failure semantics

- **Requested intent and resolved execution**: The stage can request a change of backend. The CLI rejects FDM-to-FEM continuation before transfer.
- **Validation errors and unsupported combinations**: A transfer implementation would need explicit handling for missing grid metadata, uncovered targets, and nearly zero interpolated vectors.

(numerical-methods-fdm-to-fem-validation)=
## Validation

The existing CLI test `test_resample_fdm_to_fem_fails_closed` checks rejection. To qualify an implementation, test constant and affine fields, target coverage, vector lengths before and after normalization, and the initial target energy and torque.

(numerical-methods-fdm-to-fem-limitations)=
## Limitations

- Pointwise trilinear interpolation is not a conservative $L^2$ projection and does not preserve
  discrete energy, topological charge, or auxiliary fields across discretizations.
- The FEM-to-FEM primitive `transfer_vector_field` uses tetrahedral (`tet4`) topology. It does not provide an FDM-to-FEM route.

(numerical-methods-fdm-to-fem-scientific-bibliography)=
## Scientific bibliography

1. S. C. Brenner and L. R. Scott, *The Mathematical Theory of Finite Element Methods*, 3rd ed., Springer (2008), DOI: [10.1007/978-0-387-75934-0](https://doi.org/10.1007/978-0-387-75934-0).
2. W. H. Press, S. A. Teukolsky, W. T. Vetterling, and B. P. Flannery, *Numerical Recipes: The Art of Scientific Computing*, 3rd ed., Cambridge University Press (2007), Ch. 3 (Multidimensional Trilinear Interpolation).

(numerical-methods-fdm-to-fem-source-code-index)=
## Where this is implemented

| Claim | Repository path | Stable symbol | Responsibility | Evidence |
|---|---|---|---|---|
| Runtime routing | [`crates/fullmag-cli/src/step_utils.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-cli/src/step_utils.rs#L1445) | [`resample_continuation_if_cross_backend`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-cli/src/step_utils.rs#L1445) | Rejects FDM-to-FEM continuation | `test_resample_fdm_to_fem_fails_closed` |
| FEM-to-FEM transfer | [`crates/fullmag-engine/src/fem_solution_transfer.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fem_solution_transfer.rs#L284) | [`transfer_vector_field`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/fem_solution_transfer.rs#L284) | Interpolates between FEM meshes | `transfer_vector_field_preserves_linear` |
