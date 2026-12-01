---
title: Examples
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-examples-root)=
# Examples

Worked, reproducible FullMag studies that combine complete stage-first Python scripts with
closed-form analytical theory, quantitative error tables, and multi-lane (`FDM CPU`, `FDM GPU`,
`FEM CPU`, `FEM GPU`) verification.

## Available example families

| Family | Scope | Highlights | Entry page |
|---|---|---|---|
| **Magnetoelastic & phonons** | Pure-phonon (`elastic_only`, 0 magnets) and coupled magnon–phonon workflows across FDM and FEM | Bulk LA/TA (4 lanes, 4 integrators), Lamb waves ($S_0, A_0, S_1, A_1$), isotropic & trigonal $3m$ Rayleigh SAW, slow-on-fast Love ($L_0, L_1$) & Sezawa ($M_{11}, M_{21}$) modes | {doc}`magnetoelastic/index` |

## Roadmap for upcoming magnetoelastic examples

- **Isolated phonons (`elastic_only`, available now):** {doc}`magnetoelastic/isolated-phonons/index`
- **Coupled YIG magnon–polaron anticrossing (`G4` / `G5`):** Turov–Shavrov gap (`stress_free` vs. `clamped`), 1D vs. 3D TA doublet anticrossing, and phonon hybridization index $\chi_{\mathrm{ph}}$.
- **YIG/GGG HBAR overtone combs (`G6`):** thick-substrate acoustic impedance transmission and lossless parallel MUMPS Sylvester inertia windowing.
- **Melcher rotational coupling & nonreciprocal SAW (`G7`):** $\mathrm{Ta}/\mathrm{CoFeB}/\mathrm{MgO}$ on $\mathrm{YZ\text{-}LiNbO}_3$ with $\pm k$ attenuation asymmetry and exact spin–lattice angular momentum conservation.
- **Thermal acoustic FDT equipartition (`G8`):** finite-temperature Langevin phonon bath across all four lanes and multi-rank MPI.

```{toctree}
:maxdepth: 2

magnetoelastic/index
```
