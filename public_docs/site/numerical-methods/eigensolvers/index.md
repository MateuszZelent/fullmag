---
title: Eigensolvers
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: linearized-llg, bloch-dynamic-matrix, modal-validation, nonlinear-orbits
---

(public-docs-numerical-methods-eigensolvers-root)=
(numerical-methods-eigensolvers-index)=
# Eigensolvers and periodic modes

Use an eigensolver to find the system's natural frequencies and mode shapes. Choose the method by amplitude and physics.

| Method | Question | Page |
| --- | --- | --- |
| Linearized LLG | What are the small oscillations around a static equilibrium? | {doc}`linearized-llg` |
| Bloch dynamic matrix | How do free spin-wave frequencies vary across a periodic cell? | {doc}`bloch-dynamic-matrix` |
| Conservative nonlinear orbit | How does a free mode change at finite amplitude? | {doc}`nonlinear-orbits` |
| Floquet stability | Does a computed periodic orbit amplify small perturbations? | {doc}`floquet-stability` |
| Magnetoelastic dispersive NEP | How do magnetic modes hybridize with elastic resonances? | {doc}`/numerical-methods/frequency-domain/dispersive-nep` |

For a runnable FEM example, see {doc}`/tutorials/eigensolve`.

Driven finite-amplitude response is covered in {doc}`/numerical-methods/frequency-domain/nonlinear-frequency-response`. It follows a response branch under an RF field. It is not a free-mode eigensolve.

## Linearized LLG

The linear solver starts from a certified equilibrium and computes small perturbations in the magnetization tangent plane. FEM CPU supports 3D Floquet and 2.5D waveguide cases. For FEM GPU, see the {doc}`tested open-airbox and Floquet cases </validation/qualification-status>`, including the five-point dispersion run. The {doc}`Bloch dynamic matrix method <bloch-dynamic-matrix>` also provides a CPU FDM reference for layered periodic films.

See {doc}`linearized-llg` for the equations, solver details, and execution evidence. See {doc}`modal-validation` for analytical reference cases and solver checks.

## Finite-amplitude methods

The nonlinear orbit stage solves the full LLG equation over one period. The driven stage adds RF excitation and follows a response branch. A Floquet stage can analyze an earlier accepted orbit. FEM CPU supports these stages in FP64. Selected finite-orbit, driven-response and Floquet cases also have FEM GPU implementations. Their individual pages describe the restrictions and evidence.

## Related pages

- {doc}`/python-api/studies/eigenmodes`
- {doc}`/python-api/outputs/modes-and-spectra`
- {doc}`/python-api/outputs/dispersion-and-response`
- {doc}`/validation/exchange-spin-waves/index`

```{toctree}
:hidden:
:maxdepth: 1

linearized-llg
bloch-dynamic-matrix
nonlinear-orbits
floquet-stability
modal-validation
```
