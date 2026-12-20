---
title: Exchange & Spin-Wave Tests
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-validation-exchange-spin-waves-root)=
# Exchange & Spin-Wave Tests

Check the exchange field on a known texture first. For a spectrum, compare
frequencies at the same bias field and wave vector. The
{doc}`eigensolve tutorial <../../tutorials/eigensolve>` explains how to
save the profile needed to identify each mode.

## Exchange operator and discretization benchmarks

| Test / oracle | Governing check & discretization | Recorded result / boundary | Reference |
|---|---|---|---|
| **Sinusoidal helical exchange mode** | $\mathbf{m}(x) = (0, \cos kx, \sin kx)$ on $200 \times 20 \times 10\;\mathrm{nm}$ box ($\lambda = 100\;\mathrm{nm}$), checking $\mathbf{H}_{\mathrm{ex}} = -(2 A_{\mathrm{ex}} / \mu_0 M_s) k^2 \mathbf{m}$ and $E_{\mathrm{ex}} = A_{\mathrm{ex}} k^2 V$ | Scripted FEM mesh-refinement gate ($h_{\max} \in \{16, 12, 8\}\;\mathrm{nm}$); finest-mesh stage executes on managed `fem_cpu_native`, full PyO3 refinement CSV sweep remains runtime-open | {doc}`../analytical-cases` |
| **Thin-film Permalloy exchange parity ($300 \times 300 \times 5\;\mathrm{nm}$)** | Relaxed $E_{\mathrm{ex}}$ agreement between FDM 6-point central stencil (`2.5 nm`) and FEM `pure_prism_p2` (`5.0 nm`, $L=1, 2$) | **`-0.06%`** (`3.8930e-19 J` vs. `3.8954e-19 J` FDM at $L=2$); `-0.36%` at $L=1$; confirms $P_2$ magnetostatic closure also removes secondary exchange distortion seen in $P_1$ (`-30.3%`) | {doc}`../fem-fdm-comparison` |
| **µMAG SP4 dynamic exchange energetics** | Time-resolved $E_{\mathrm{ex}}(t)$ through twin-domain-wall nucleation and switching ($0 \to 1.0\;\mathrm{ns}$) | S-state $E_{\mathrm{ex}}$ within `+0.46%` (FDM) and `-1.9%` (FEM `all_tet` $P_2$) of NIST OOMMF, tracking domain-wall formation peaks throughout reversal | {doc}`../mumag-sp4-fem-fdm-study` |

## Spin-wave dispersion and modal validation

| Benchmark | Physical regime & analytical / external reference | Verified coverage | Reference |
|---|---|---|---|
| **Finite-width Permalloy waveguide dispersion (FDM GPU)** | Time-domain sinc-pulse excitation ($B_0 = 100\;\mathrm{mT}$, $2000 \times 200 \times 5\;\mathrm{nm}$ strip) with 2D $(k_x, f)$ FFT compared against finite-width Kalinikos–Slavin Damon–Eshbach ($\mathbf{k} \perp \mathbf{m}_0$) theory for the excited symmetric width modes $n_y = 0, 2, 4$ | Executed GPU FDM study with interactive 2D/3D dispersion maps and quantitative Kalinikos–Slavin overlay | {doc}`../../tutorials/control-room-spin-wave-dispersion` |
| **Linearized LLG modal eigensolver (Kittel & Kalinikos–Slavin)** | Coupled $(q, \phi)$ descriptor residual certification against $\mathbf{k} = \mathbf{0}$ Kittel bias sweeps ($f_{\mathrm{Larmor}}, f_{\mathrm{film}}, f_{\mathrm{demag}}$) and unpinned thin-film DE/BV slab dispersion ($n = 0$, $k \le 3 \times 10^6\;\mathrm{rad\,m^{-1}}$) | Typed FEM validation schemas (`K0KittelFieldSweepValidation`, `ThinFilmDEBVDispersionValidation`); bounded open-airbox `cuDSS` GPU & source-visible Floquet coverage | {doc}`../../numerical-methods/eigensolvers/modal-validation` |
| **COMSOL-aligned nonzero-$k$ antidot lattice harness** | Periodic magnonic crystal dispersion at nonzero Bloch wavevectors compared against external COMSOL FEM eigenfrequency benchmarks | Scripted comparative harness and lane boundaries documented in the µMAG / external-solver overview | {doc}`../mumag-standard-problems` |
| **Magnon–polaron anticrossing (`G5`) & YIG/GGG HBAR (`G6`)** | Coupled dipole–exchange–elastic dispersion around the $5\;\mathrm{GHz}$ YIG TA crossing ($79.6312\;\mathrm{MHz}$ 1-TA / $112.6155\;\mathrm{MHz}$ 3D doublet) and Mason HBAR overtones | Executed 4-lane FP64 PASS: spectral gap error **`0.003%`** (`0.251%` TD FFT), HBAR `f_peak` **`0.000%`**, GPU Sylvester inertia `9/9` (`7.03e-15`) | {doc}`../../examples/magnetoelastic/coupled-magnon-polarons/index` |

## Finite amplitudes and stability

These checks use FEM CPU in double precision. They address different
sources of error.

| Calculation | What to compare |
|---|---|
| Free orbit | Compare the computed period with Larmor precession in a uniform field. Inspect the full LLG residual on a separate phase grid. |
| Driven frequency response | Check the rotating-field macrospin against the rotating-frame solution. At a fold, identify the solution by continuation step as well as frequency. |
| Floquet stability | Follow perturbations of a converged orbit. For a free orbit at zero modulation, distinguish the neutral phase shift from a growing perturbation. |
| Dispersive slab | Check the residuals of the coupled magnetic and elastic problem and the magnetic participation of each candidate. |

Find the reference scripts in {doc}`../../tutorials/eigensolve`. The Python
checks in `packages/fullmag-py/tests/test_nonlinear_dispersion_stage.py`
and `test_floquet_dispersive_stages.py` cover stage construction and
validation. For numerical results, use the test cases described in
{doc}`../../numerical-methods/eigensolvers/index` and
{doc}`../../numerical-methods/frequency-domain/index`.
