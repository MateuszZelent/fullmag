---
title: Magnetoelastic dispersive eigenproblem
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/physics/0845-fem-dispersive-nep-omega.md
---

(public-docs-numerical-methods-frequency-domain-dispersive-nep)=
(numerical-methods-frequency-domain-dispersive-nep)=
# Magnetoelastic dispersive eigenproblem

(dispersive-nep-problem-statement)=
## Problem statement

The `add_dispersive_nep` stage computes small-amplitude modes in a magnet coupled to a passive elastic body. Eliminating the elastic displacement makes the magnetic operator depend on frequency. This is a nonlinear eigenvalue problem (NEP), even though the magnetization perturbation is small.

This path differs from the magnetoelastic time integrator and from the uncoupled magnetic eigensolver. It currently uses native FEM CPU with P1 elements and FP64. For the physical model and broader magnetoelastic solver stack, see {doc}`/physics/interactions/magnetoelastic/numerical-methods-and-libraries`.

(dispersive-nep-governing-equations)=
## Governing equations and model

Let $\psi$ be the tangent-plane magnetic perturbation and $u$ the elastic displacement. In the frequency domain, the coupled magnetic and mechanical equations are

```{math}
:label: magnetoelastic-nep-block-system
Z_m(\omega)\psi+K_{qu}u=0,
\qquad
K_{uq}\psi+Z_u(\omega)u=0.
```

$Z_m$ and $Z_u$ describe the magnetic and elastic responses. The off-diagonal blocks transfer displacement into the magnetic equation and magnetization into the elastic equation.

Where $Z_u(\omega)$ is invertible, eliminate $u$ to obtain the frequency-dependent magnetic operator

```{math}
:label: magnetoelastic-nep-schur
T(\omega)\psi=0,
\qquad
T(\omega)=Z_m(\omega)-K_{qu}Z_u(\omega)^{-1}K_{uq}.
```

Solving the second equation gives $u=-Z_u(\omega)^{-1}K_{uq}\psi$. Substitution into the first gives $T(\omega)$. At a singular elastic operator this elimination is undefined, so the original coupled system remains the reference.

The solver finds roots in a requested positive-frequency window, then checks the original coupled equations and the reduced operator. The elastic term retains its frequency dependence, so it captures hybridization near mechanical resonances.

(dispersive-nep-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $\omega$ | Complex angular frequency | $\mathrm{s^{-1}}$ |
| $Z_m$ | Magnetic dynamic operator | $\mathrm{J}$ |
| $Z_u$ | Mechanical dynamic operator | $\mathrm{N\,m^{-1}}$ |
| $\psi$ | Tangent-plane magnetic perturbation | $1$ |
| $u$ | Elastic displacement | $\mathrm{m}$ |
| $K_{qu}$ | Elastic-to-magnetic coupling block | $\mathrm{J\,m^{-1}}$ |
| $K_{uq}$ | Magnetic-to-elastic coupling block | $\mathrm{N}$ |
| $T(\omega)$ | Frequency-dependent magnetic Schur operator | $\mathrm{J}$ |

(dispersive-nep-assumptions-and-validity)=
## Assumptions and validity

Use a finite elastic slab and small perturbations about a coupled magnetic and mechanical equilibrium. For nonzero Bloch wave vectors, pair the faces along each periodic axis.

(dispersive-nep-python-api)=
## Numerical controls in Python

Choose a positive frequency window and specify the mechanical equilibrium. The
candidate count bounds the search. The two thresholds below determine which
computed roots can be reported as magnetic modes.

The table lists the main numerical controls for `study.stages.add_dispersive_nep`.
See the {doc}`Python reference </python-api/studies/dispersive-nep>` for all
arguments, defaults and their mapping to `ProblemIR`.

| Parameter | Type | Default | SI unit | Allowed values | Purpose | Backend | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `k_vector` | `Sequence[float]` | `(0, 0, 0)` | $\mathrm{rad\,m^{-1}}$ | Three finite values in rad/m. nonzero values require matching periodic seams | Bloch wave vector applied to dynamic perturbations | FEM CPU FP64 | `study.k_vector` |
| `engine` | `Literal["auto", "slepc_real_eps_rational"]` | `"auto"` | $1$ | Other engines raise `ValueError` | Requested nonlinear eigensolver | FEM CPU FP64 | `study.engine` |
| `max_candidates` | `int` | `24` | $1$ | Integer in `[1,256]` | Maximum candidate eigenpairs requested from the solver | FEM CPU FP64 | `study.max_candidates` |
| `backward_error_tol` | `float` | `1e-8` | $1$ | Finite and in `(0,1e-3]` | Maximum accepted relative backward error | FEM CPU FP64 | `study.backward_error_tol` |
| `min_magnetic_participation` | `float` | `1e-8` | $1$ | Finite and in `(0,1]` | Minimum magnetic fraction for a published mode | FEM CPU FP64 | `study.min_magnetic_participation` |

### Example

In `examples/fem_dispersive_nep_slab.py` a YIG film sits on a GGG substrate.
The first stage relaxes the coupled system. The second looks for modes from 3 to 7 GHz.

```python
# %% Configure an elastic substrate and a magnetic film.
import math
import fullmag as fm

study = fm.study("dispersive_nep")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(hmax=28e-9, order=1)
study.disable_demag()
study.exchange()

width = 45e-9
substrate_thickness = 160e-9
film_thickness = 16e-9
margin = 12e-9
study.universe(
    mode="manual",
    size=(width + 2 * margin, width + 2 * margin, substrate_thickness + film_thickness + 2 * margin),
    center=(0.0, 0.0, 0.5 * (film_thickness - substrate_thickness)),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=40e-9)
damping = fm.MassProportionalDamping(eta_m_per_s=2e7)
ggg = study.solid(fm.Box(width, width, substrate_thickness).translate((0, 0, -0.5 * substrate_thickness)), name="ggg", object_id="ggg-slab")
yig = study.geometry(fm.Box(width, width, film_thickness).translate((0, 0, 0.5 * film_thickness)), name="yig", object_id="yig-film")
ggg.elasticity = fm.Elasticity(symmetry="cubic", C11=285.7e9, C12=114.9e9, C44=90.2e9, rho=7080.0, damping=damping)
ggg.mechanical_bc.clamped(faces=("z-",))
yig.Ms = 140e3
yig.Aex = 3.7e-12
yig.alpha = 0.001
yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
yig.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0, damping=damping)
yig.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.348e6, B2=0.696e6, include_rotation=False, anisotropy_reference="clamped")
study.b_ext(0.0, 0.0, 4e-7 * math.pi * (2 * math.pi * 5e9 / 2.211e5))
study.build_domain_mesh()

# %% Find the equilibrium, then solve the frequency-dependent eigenproblem.
study.stages.add_relax(
    stage_id="equilibrium",
    algorithm="projected_gradient_bb",
    mechanics="quasistatic",
    mechanical_solver="direct",
    max_steps=2000,
    tolT=1e-8,
)
study.stages.add_dispersive_nep(
    stage_id="spectrum",
    equilibrium_source="relax",
    engine="slepc_real_eps_rational",
    provider="finite_elastic_slab",
    frequency_min_hz=3e9,
    frequency_max_hz=7e9,
    max_candidates=24,
)
```

Save the example as a Python script and {doc}`open it in Control Room </getting-started/control-room>`.
Keep the stages in the order shown.

(dispersive-nep-problem-ir)=
## ProblemIR

The stage lowers to `StudyIR::DispersiveNep` with `provider="finite_elastic_slab"`, an explicit frequency window and the equilibrium source.

| Python value | ProblemIR destination |
| --- | --- |
| frequency window, `k_vector`, `provider`, `engine` | Dispersive-NEP study fields |
| `max_candidates`, `backward_error_tol`, `min_magnetic_participation` | Candidate search and acceptance fields |
| `equilibrium_source`, `equilibrium_mechanics` | Source and certificate for the static state |
| materials, mechanics, interactions and boundary conditions | Shared `ProblemIR` used to assemble the coupled operators |

(dispersive-nep-round-trip-and-failure-semantics)=
## Request and error handling

Requested intent preserves the engine choice, including `auto`. Resolved execution
records the selected eigensolver. An inverted frequency window or missing equilibrium
data causes validation errors. Unsupported combinations include a nonzero component
of `k_vector` along an axis without matching periodic faces.

(dispersive-nep-implementation-mapping)=
## How the solver computes the result

`plan_fem_dispersive_nep` checks the equilibrium and selects the solver.
For each candidate, `certify_original_schur_operator` checks the reduced operator
against the original coupled system. Both the backward error and the magnetic
participation must meet the chosen thresholds.

(dispersive-nep-discrete-realization)=
## Solver support

| Solver | Device | Status | Scope |
| --- | --- | --- | --- |
| FEM | CPU | implemented | P1 elements, FP64. Coupled magnetic and elastic modes of a finite slab. |
| FEM | GPU | unsupported | This stage requires the FEM CPU solver. |
| FDM | CPU | unsupported | This stage requires a finite-element mesh. |
| FDM | GPU | unsupported | This stage requires a finite-element mesh. |

(dispersive-nep-validation)=
## Checking the result

Check the residuals of the magnetic and elastic equations separately. Refine the
film and substrate meshes, then repeat with a wider window and more candidates.
A mode near an elastic resonance can have a small magnetic component. Check its
participation before attributing a missing peak to the mesh.

(dispersive-nep-limitations)=
## Limitations

The provider models a finite slab. The static equilibrium uses zero wave vector.
The value of `k_vector` applies to the small dynamic perturbation.

(dispersive-nep-scientific-bibliography)=
## Scientific bibliography

- S. Güttel and F. Tisseur, “The nonlinear eigenvalue problem,” *Acta Numerica* **26** (2017), [doi:10.1017/S0962492917000034](https://doi.org/10.1017/S0962492917000034).
- L. Körber et al., “Finite-element dynamic-matrix approach for propagating spin waves: Extension to mono- and multi-layers of arbitrary spacing and thickness,” *AIP Advances* **12**, 115206 (2022), [doi:10.1063/5.0107457](https://doi.org/10.1063/5.0107457).

(dispersive-nep-source-code-index)=
## Source-code index

| Repository path | Stable symbol | Responsibility |
| --- | --- | --- |
| `packages/fullmag-py/src/fullmag/world.py` | `add_dispersive_nep` | Builds the public dispersive eigenproblem stage. |
| `crates/fullmag-plan/src/dispersive_nep.rs` | `plan_fem_dispersive_nep` | Validates and plans FEM CPU execution. |
| `backends/fem/cpu/frequency_domain/dispersive_nep/dispersive_nep.cpp` | `certify_original_schur_operator` | Certifies the reduced NEP and original coupled equations. |

## Related pages

- {doc}`response-solver` covers linear forced response.
- {doc}`/numerical-methods/eigensolvers/linearized-llg` covers the uncoupled linear magnetic eigensolver.
- {doc}`/physics/interactions/magnetoelastic/numerical-methods-and-libraries` describes magnetoelastic solver methods.
