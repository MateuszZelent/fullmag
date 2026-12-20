---
title: Studies
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-studies-root)=
# Studies

Add stages with `study.stages`. For example, use `add_relax(...)` to find an equilibrium, then `add_eigenmodes(...)` to calculate its resonances.

| Question | Stage | Reference |
|---|---|---|
| How does magnetization change over time? | `add_run(...)` | {doc}`time-evolution` |
| What equilibrium does the model reach? | `add_relax(...)` or `add_minimize(...)` | {doc}`relaxation` |
| How does the state change as the field is swept? | `add_hysteresis_sweep(...)` or `add_hysteresis_branch(...)` | {doc}`hysteresis` |
| What are the mode frequencies and profiles? | `add_eigenmodes(...)` | {doc}`eigenmodes` |
| How does the magnet respond to a weak RF field? | `add_frequency_response(...)` | {doc}`frequency-response` |
| Which periodic orbits exist and are they stable? | `add_nonlinear_dispersion(...)`, `add_nonlinear_frequency_response(...)`, and `add_floquet_stability(...)` | {doc}`nonlinear-orbits` |
| How do magnetic and elastic modes couple? | `add_dispersive_nep(...)` | {doc}`dispersive-nep` |

Stages can also save or load states, solve antenna fields, update field drives, and change current or
spin-torque settings. Live helpers such as `fm.relax`, `fm.minimize`, and `fm.run` are described in
{doc}`../runtime/live-session`.

```{toctree}
:maxdepth: 1

time-evolution
relaxation
hysteresis
eigenmodes
frequency-response
nonlinear-orbits
dispersive-nep
```
