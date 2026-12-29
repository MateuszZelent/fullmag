---
title: Frequency-domain methods
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: response-solver, floquet-response, nonlinear-frequency-response, dispersive-nep
---

(public-docs-numerical-methods-frequency-domain-root)=
(numerical-methods-frequency-domain-index)=
# Frequency-domain methods

Frequency-domain methods solve for oscillations at selected frequencies. The choice depends on the amplitude of the response, whether an external field drives it, and whether elastic motion couples to it.

| Method | Use it to |
| --- | --- |
| {doc}`response-solver` | Find a small-signal response to an RF field. |
| {doc}`floquet-response` | Apply Bloch–Floquet boundary phases to a linear driven response. |
| {doc}`nonlinear-frequency-response` | Follow finite-amplitude periodic response through a resonance foldover. |
| {doc}`dispersive-nep` | Find magnetic and elastic modes coupled through a frequency-dependent operator. |

The linear modal eigenproblem is described under {doc}`/numerical-methods/eigensolvers/index`. Periodic-orbit stability has its own {doc}`/numerical-methods/eigensolvers/floquet-stability` page.

## Linear driven response

The linear solver evaluates a complex response around an equilibrium. The FEM CPU path uses iterative methods. FEM GPU supports selected direct and iterative methods, subject to the boundary and solver policy. FDM frequency response is not a general production lane.

## Nonlinear and coupled eigenproblems

The nonlinear response solver evaluates the full LLG equation with damping and an RF field. The magnetoelastic NEP couples magnetic perturbations to elastic displacement. The dispersive eigenproblem uses FEM CPU in FP64. Selected nonlinear driven cases also support FEM GPU in FP64. The individual pages describe the supported scopes.

## Related pages

- {doc}`/python-api/studies/frequency-response`
- {doc}`/python-api/outputs/dispersion-and-response`
- {ref}`numerical-methods-performance-fem-spectral-multiphysics`

```{toctree}
:hidden:
:maxdepth: 1

response-solver
floquet-response
nonlinear-frequency-response
dispersive-nep
```
